//! The Quillo runtime for phone apps: one call to start a program, for the
//! launcher in mobile/ios (Swift, through C) and mobile/android (Kotlin,
//! through JNI). See `quillo::mobile` for what it does.

use std::ffi::{c_char, CStr};
use std::path::Path;

fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// Copies the program bundled at `bundle` into `<data>/app`, starts it, and
/// writes the URL the web view opens into `out` (at most `len` bytes, with a
/// NUL). `device` is a JSON object of what the app knows of the device, for
/// `platform()`. Returns 0; on failure, 1 with the reason in `out`.
///
/// # Safety
/// `bundle`, `data`, `main` and `device` are NUL-terminated strings or null;
/// `out` points to `len` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn quillo_start(bundle: *const c_char, data: *const c_char, main: *const c_char, device: *const c_char, out: *mut c_char, len: usize) -> i32 {
    let (code, said) = match quillo::mobile::start(Path::new(&text(bundle)), Path::new(&text(data)), &text(main), &text(device)) {
        Ok(s) => (0, s.url),
        Err(e) => (1, e),
    };
    if !out.is_null() && len > 0 {
        let bytes = said.as_bytes();
        let n = bytes.len().min(len - 1);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out as *mut u8, n);
        *out.add(n) = 0;
    }
    code
}

/// `org.quillolang.app.Quillo.start(bundle, data, main, device)`: the URL to open,
/// or "error: ..." (Android).
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_org_quillolang_app_Quillo_start<'l>(
    mut env: jni::JNIEnv<'l>,
    _this: jni::objects::JObject<'l>,
    bundle: jni::objects::JString<'l>,
    data: jni::objects::JString<'l>,
    main: jni::objects::JString<'l>,
    device: jni::objects::JString<'l>,
) -> jni::sys::jstring {
    let get = |env: &mut jni::JNIEnv<'l>, s: &jni::objects::JString<'l>| -> String { env.get_string(s).map(|s| s.into()).unwrap_or_default() };
    let (b, d, m, dev) = (get(&mut env, &bundle), get(&mut env, &data), get(&mut env, &main), get(&mut env, &device));
    let said = match quillo::mobile::start(Path::new(&b), Path::new(&d), &m, &dev) {
        Ok(s) => s.url,
        Err(e) => format!("error: {}", e),
    };
    env.new_string(said).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

// ---- the program with no socket (FEEDBACK39.md, Q-465 to Q-470; branch feedback36-39) ----
//
// `quillo_open` starts the program in the app's process, and nothing listens: the web view's
// scheme handler gives each request to `quillo_request`, and the page's bridge messages (for
// connections, and bodies the scheme cannot carry) to `quillo_bridge`; what the program sends
// back through the bridge is taken, one message at a time, with `quillo_bridge_next`.

use std::sync::{Arc, OnceLock};

static PROGRAM: OnceLock<quillo::embed::Program> = OnceLock::new();
static OUTBOX: quillo::embed::Outbox = quillo::embed::Outbox::new();

fn open(bundle: &str, data: &str, main: &str, device: &str) -> Result<(), String> {
    if PROGRAM.get().is_some() {
        return Ok(());
    }
    let p = quillo::embed::Program::open(Path::new(bundle), Path::new(data), main, device, "mobile")?;
    let _ = PROGRAM.set(p);
    Ok(())
}

fn to_page() -> Arc<dyn Fn(String) + Send + Sync> {
    Arc::new(|json: String| OUTBOX.put(json))
}

fn next_message(timeout_ms: u64) -> Option<String> {
    OUTBOX.take(std::time::Duration::from_millis(timeout_ms))
}

fn headers_of(json: &str) -> Vec<(String, String)> {
    serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(json).map(|m| m.into_iter().map(|(k, v)| (k, v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default()
}

/// An answer's headers as a JSON object, with no `Set-Cookie`: the jar keeps those.
fn json_of(headers: &[(String, String)]) -> String {
    let hs: serde_json::Map<String, serde_json::Value> = headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie")).map(|(k, v)| (k.clone(), v.clone().into())).collect();
    serde_json::Value::Object(hs).to_string()
}

/// An answer whole: its status, its headers as a JSON object (no `Set-Cookie`: the jar keeps
/// those), and its body.
#[repr(C)]
pub struct QuilloAnswer {
    pub status: i32,
    pub headers: *mut c_char,
    pub body: *mut u8,
    pub len: usize,
}

fn answer(method: &str, url: &str, headers: &str, body: Vec<u8>) -> QuilloAnswer {
    let r = match PROGRAM.get() {
        Some(p) => p.request_whole(quillo::embed::request_of(method, url, headers_of(headers), body)),
        None => quillo::server::HttpResponse { status: 503, headers: Vec::new(), body: b"the program is not open\n".to_vec() },
    };
    let headers = std::ffi::CString::new(json_of(&r.headers)).unwrap_or_default().into_raw();
    let mut body = r.body.into_boxed_slice();
    let (ptr, len) = (body.as_mut_ptr(), body.len());
    std::mem::forget(body);
    QuilloAnswer { status: r.status as i32, headers, body: ptr, len }
}

// An answer in parts, as the program makes them (FEEDBACK111.md, Q-1751; branch phone-stream):
// the app asks and gets a number at once, then, on a thread of its own, the head and the parts
// by that number, and stops it when it has the end or the page has left. By number, not by
// address, so that a page leaving on one thread while another reads is no use of what is freed.

/// The answers being taken, by number.
static TAKEN: std::sync::Mutex<std::collections::BTreeMap<u64, Arc<quillo::embed::Parts>>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn taken() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<u64, Arc<quillo::embed::Parts>>> {
    TAKEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn ask(method: &str, url: &str, headers: &str, body: Vec<u8>) -> u64 {
    let parts = match PROGRAM.get() {
        Some(p) => p.request_parts(quillo::embed::request_of(method, url, headers_of(headers), body)),
        None => quillo::embed::Parts::whole(&quillo::server::HttpResponse { status: 503, headers: Vec::new(), body: b"the program is not open\n".to_vec() }),
    };
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    taken().insert(id, Arc::new(parts));
    id
}

/// The answer's status and headers (JSON), and whether it is made as it goes, waiting for them;
/// None when it was stopped.
fn head(id: u64) -> Option<(i32, String, bool)> {
    // The map is let go before the wait.
    let parts = taken().get(&id).cloned()?;
    let (status, headers) = parts.head()?;
    Some((status as i32, json_of(&headers), parts.as_it_goes()))
}

/// The next bytes of the answer's body: how many, 0 at its end and once it was stopped, -1 for
/// none yet with no `wait`.
fn read(id: u64, to: &mut [u8], wait: bool) -> i64 {
    let Some(parts) = taken().get(&id).cloned() else { return 0 };
    parts.read(to, wait).map_or(-1, |n| n as i64)
}

fn stop(id: u64) {
    // Taken out of the map before it is stopped, as what stops it may wait.
    let parts = taken().remove(&id);
    if let Some(p) = parts {
        p.stop();
    }
}

fn put(out: *mut c_char, len: usize, said: &str) {
    if out.is_null() || len == 0 {
        return;
    }
    let bytes = said.as_bytes();
    let n = bytes.len().min(len - 1);
    // SAFETY: the caller gives `len` writable bytes at `out`.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out as *mut u8, n);
        *out.add(n) = 0;
    }
}

/// Opens the program bundled at `bundle` (copied into `<data>/app`), with no socket. Returns 0;
/// on failure, 1 with the reason in `err`.
///
/// # Safety
/// The strings are NUL-terminated or null; `err` points to `len` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn quillo_open(bundle: *const c_char, data: *const c_char, main: *const c_char, device: *const c_char, err: *mut c_char, len: usize) -> i32 {
    match open(&text(bundle), &text(data), &text(main), &text(device)) {
        Ok(()) => 0,
        Err(e) => {
            put(err, len, &e);
            1
        }
    }
}

/// One request of the web view's, answered whole. Free the answer with `quillo_free_answer`.
///
/// # Safety
/// The strings are NUL-terminated or null; `body` points to `len` bytes or is null.
#[no_mangle]
pub unsafe extern "C" fn quillo_request(method: *const c_char, url: *const c_char, headers_json: *const c_char, body: *const u8, len: usize) -> *mut QuilloAnswer {
    let body = if body.is_null() || len == 0 { Vec::new() } else { std::slice::from_raw_parts(body, len).to_vec() };
    Box::into_raw(Box::new(answer(&text(method), &text(url), &text(headers_json), body)))
}

/// # Safety
/// `a` came from `quillo_request`, once.
#[no_mangle]
pub unsafe extern "C" fn quillo_free_answer(a: *mut QuilloAnswer) {
    if a.is_null() {
        return;
    }
    let a = Box::from_raw(a);
    if !a.headers.is_null() {
        drop(std::ffi::CString::from_raw(a.headers));
    }
    if !a.body.is_null() {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(a.body, a.len)));
    }
}

/// One request of the web view's, its answer taken in parts: its number, given at once. Stop it
/// with `quillo_answer_stop`, whether or not it was read to the end.
///
/// # Safety
/// The strings are NUL-terminated or null; `body` points to `len` bytes or is null.
#[no_mangle]
pub unsafe extern "C" fn quillo_ask(method: *const c_char, url: *const c_char, headers_json: *const c_char, body: *const u8, len: usize) -> u64 {
    let body = if body.is_null() || len == 0 { Vec::new() } else { std::slice::from_raw_parts(body, len).to_vec() };
    ask(&text(method), &text(url), &text(headers_json), body)
}

/// The answer's headers, a JSON object to free with `quillo_free_text`, and its status, waiting
/// for them; null once it was stopped.
///
/// # Safety
/// `status` points to an `int32_t` or is null.
#[no_mangle]
pub unsafe extern "C" fn quillo_answer_head(id: u64, status: *mut i32) -> *mut c_char {
    let Some((code, headers, _)) = head(id) else { return std::ptr::null_mut() };
    if !status.is_null() {
        *status = code;
    }
    std::ffi::CString::new(headers).unwrap_or_default().into_raw()
}

/// The next bytes of the answer's body into `to`, at most `len`, as many as are there: how many,
/// or 0 at the end and once it was stopped. With none there yet it waits for some, or, when
/// `wait` is 0, gives -1.
///
/// # Safety
/// `to` points to `len` writable bytes that were written once before, or is null.
#[no_mangle]
pub unsafe extern "C" fn quillo_answer_read(id: u64, to: *mut u8, len: usize, wait: i32) -> i64 {
    let to = if to.is_null() { &mut [] } else { std::slice::from_raw_parts_mut(to, len) };
    read(id, to, wait != 0)
}

/// The answer is done with: at its end, or because its page has left, from any thread. Whoever
/// waits in `quillo_answer_head` or `quillo_answer_read` for it is let go, and the program makes
/// no more of it.
#[no_mangle]
pub extern "C" fn quillo_answer_stop(id: u64) {
    stop(id);
}

/// A message from the page's bridge (the shell script's).
///
/// # Safety
/// `message` is NUL-terminated or null.
#[no_mangle]
pub unsafe extern "C" fn quillo_bridge(message: *const c_char) {
    if let Some(p) = PROGRAM.get() {
        quillo::embed::bridge_message(p, &text(message), to_page());
    }
}

/// The next message for the page (JSON, for `window.__quilloWire.receive`), waiting up to
/// `timeout_ms`; null when none came. Free it with `quillo_free_text`.
#[no_mangle]
pub extern "C" fn quillo_bridge_next(timeout_ms: u32) -> *mut c_char {
    match next_message(timeout_ms as u64) {
        Some(m) => std::ffi::CString::new(m).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

/// # Safety
/// `t` came from `quillo_bridge_next`, once.
#[no_mangle]
pub unsafe extern "C" fn quillo_free_text(t: *mut c_char) {
    if !t.is_null() {
        drop(std::ffi::CString::from_raw(t));
    }
}

/// The script to run before every page; `bridge` is the page's way to post a string to the app.
/// Free it with `quillo_free_text`.
///
/// # Safety
/// `post` and `bodies` are NUL-terminated or null.
#[no_mangle]
pub unsafe extern "C" fn quillo_shell_js(post: *const c_char, bodies: *const c_char) -> *mut c_char {
    std::ffi::CString::new(quillo::embed::shell_js(&text(post), &text(bodies))).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// The app went behind the home screen, or came back.
#[no_mangle]
pub extern "C" fn quillo_suspend() {
    if let Some(p) = PROGRAM.get() {
        p.suspend();
    }
}

#[no_mangle]
pub extern "C" fn quillo_resume() {
    if let Some(p) = PROGRAM.get() {
        p.resume();
    }
}

// Android: the same calls, through JNI.

#[cfg(target_os = "android")]
mod android {
    use jni::objects::{JByteArray, JObject, JString};
    use jni::sys::{jbyteArray, jint, jlong, jstring};
    use jni::JNIEnv;

    fn get(env: &mut JNIEnv, s: &JString) -> String {
        if s.is_null() {
            return String::new();
        }
        env.get_string(s).map(|s| s.into()).unwrap_or_default()
    }

    /// `Quillo.open(bundle, data, main, device)`: "" when it opened, else why not.
    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_open<'l>(mut env: JNIEnv<'l>, _: JObject<'l>, bundle: JString<'l>, data: JString<'l>, main: JString<'l>, device: JString<'l>) -> jstring {
        let (b, d, m, dev) = (get(&mut env, &bundle), get(&mut env, &data), get(&mut env, &main), get(&mut env, &device));
        let said = super::open(&b, &d, &m, &dev).err().unwrap_or_default();
        env.new_string(said).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    /// `Quillo.request(method, url, headersJson, body)`: the answer as bytes: its status (4 bytes,
    /// big-endian), the length of its headers' JSON (4 bytes), the JSON, then the body.
    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_request<'l>(mut env: JNIEnv<'l>, _: JObject<'l>, method: JString<'l>, url: JString<'l>, headers: JString<'l>, body: JByteArray<'l>) -> jbyteArray {
        let (m, u, h) = (get(&mut env, &method), get(&mut env, &url), get(&mut env, &headers));
        let b = if body.is_null() { Vec::new() } else { env.convert_byte_array(&body).unwrap_or_default() };
        let a = super::answer(&m, &u, &h, b);
        // SAFETY: made by `answer` just now, and given up here.
        let (hs, bytes) = unsafe {
            let hs = std::ffi::CString::from_raw(a.headers).into_string().unwrap_or_default();
            (hs, Box::from_raw(std::ptr::slice_from_raw_parts_mut(a.body, a.len)))
        };
        let mut out = Vec::with_capacity(8 + hs.len() + bytes.len());
        out.extend_from_slice(&(a.status as u32).to_be_bytes());
        out.extend_from_slice(&(hs.len() as u32).to_be_bytes());
        out.extend_from_slice(hs.as_bytes());
        out.extend_from_slice(&bytes);
        env.byte_array_from_slice(&out).map(|a| a.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    /// `Quillo.ask(method, url, headersJson, body)`: the number of an answer taken in parts.
    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_ask<'l>(mut env: JNIEnv<'l>, _: JObject<'l>, method: JString<'l>, url: JString<'l>, headers: JString<'l>, body: JByteArray<'l>) -> jlong {
        let (m, u, h) = (get(&mut env, &method), get(&mut env, &url), get(&mut env, &headers));
        let b = if body.is_null() { Vec::new() } else { env.convert_byte_array(&body).unwrap_or_default() };
        super::ask(&m, &u, &h, b) as jlong
    }

    /// `Quillo.answerHead(id)`: the status (4 bytes, big-endian), 1 for an answer made as it
    /// goes or 0 (a byte), then the headers' JSON; null once the answer was stopped.
    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_answerHead<'l>(env: JNIEnv<'l>, _: JObject<'l>, id: jlong) -> jbyteArray {
        let Some((status, headers, as_it_goes)) = super::head(id as u64) else { return std::ptr::null_mut() };
        let mut out = Vec::with_capacity(5 + headers.len());
        out.extend_from_slice(&status.to_be_bytes());
        out.push(as_it_goes as u8);
        out.extend_from_slice(headers.as_bytes());
        env.byte_array_from_slice(&out).map(|a| a.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    /// `Quillo.answerRead(id, into, at, most)`: the next bytes, as `InputStream.read` gives them:
    /// how many, or -1 at the end.
    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_answerRead<'l>(env: JNIEnv<'l>, _: JObject<'l>, id: jlong, into: JByteArray<'l>, at: jint, most: jint) -> jint {
        let mut buf = vec![0u8; most.clamp(0, 64 << 10) as usize];
        if buf.is_empty() {
            return 0;
        }
        let n = super::read(id as u64, &mut buf, true);
        if n <= 0 {
            return -1;
        }
        // SAFETY: a byte is a byte, signed or not.
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const i8, n as usize) };
        match env.set_byte_array_region(&into, at, bytes) {
            Ok(()) => n as jint,
            // The exception (a range outside the array) is thrown in the caller.
            Err(_) => -1,
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_answerStop<'l>(_: JNIEnv<'l>, _: JObject<'l>, id: jlong) {
        super::stop(id as u64);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_bridge<'l>(mut env: JNIEnv<'l>, _: JObject<'l>, message: JString<'l>) {
        let m = get(&mut env, &message);
        if let Some(p) = super::PROGRAM.get() {
            quillo::embed::bridge_message(p, &m, super::to_page());
        }
    }

    /// `Quillo.bridgeNext(timeoutMs)`: the next message for the page, or null.
    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_bridgeNext<'l>(env: JNIEnv<'l>, _: JObject<'l>, timeout: jint) -> jstring {
        match super::next_message(timeout.max(0) as u64) {
            Some(m) => env.new_string(m).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
            None => std::ptr::null_mut(),
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_shellJs<'l>(mut env: JNIEnv<'l>, _: JObject<'l>, post: JString<'l>, bodies: JString<'l>) -> jstring {
        let (p, b) = (get(&mut env, &post), get(&mut env, &bodies));
        env.new_string(quillo::embed::shell_js(&p, &b)).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_suspend<'l>(_: JNIEnv<'l>, _: JObject<'l>) {
        super::quillo_suspend();
    }

    #[no_mangle]
    pub extern "system" fn Java_org_quillolang_app_Quillo_resume<'l>(_: JNIEnv<'l>, _: JObject<'l>) {
        super::quillo_resume();
    }
}
