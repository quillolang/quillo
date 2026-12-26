//! `crypto`: hashes, signatures, tokens and passwords.
//!
//! ```text
//! crypto.sha256("text")                    // hex
//! crypto.hmac(env("SECRET"), "message")    // hex, HMAC-SHA256
//! crypto.token()                           // 32 random bytes, base64url (43 characters)
//! let h = crypto.hash_password(password)   // Argon2id, salted: store this
//! crypto.verify_password(password, h)      // true or false
//! crypto.equal(a, b)                       // compares in constant time
//! ```
//!
//! Password hashing takes tens of milliseconds and some memory on purpose
//! (that is what makes guessing slow), so it runs off the event loop.

use crate::interp::{fail, Ctrl, Interp};
use crate::value::*;
use sha2::{Digest, Sha256};

type R = Result<Value, Ctrl>;

pub fn install(m: &mut Map) {
    let fns: &[(&'static str, BuiltinFn)] = &[
        ("crypto.sha256", sha256),
        ("crypto.hmac", hmac),
        ("crypto.token", token),
        ("crypto.hash_password", hash_password),
        ("crypto.verify_password", verify_password),
        ("crypto.equal", equal),
    ];
    for d @ &(name, _) in fns {
        m.insert(name.trim_start_matches("crypto.").into(), Value::Builtin(d));
    }
}

fn text(args: &[Value], i: usize, f: &str, line: u32) -> Result<crate::thin::ThinStr, Ctrl> {
    match args.get(i) {
        Some(Value::Str(s) | Value::Css(s)) => Ok(s.clone()),
        // In `quillo check`'s words, with the value (FEEDBACK108.md, Q-1653; branch feedback107-109).
        other => fail(line, crate::builtins::arg_refused(&format!("crypto.{}", f), i, "a str", other)),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}

/// Base64 with `-` and `_`, unpadded: safe in URLs and cookies.
pub fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s
}

pub fn unb64url(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    };
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, &b) in c.iter().enumerate() {
            n |= (val(b)? as u32) << (18 - 6 * i);
        }
        for i in 0..c.len() - 1 {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |x: u8| k.map(|b| b ^ x);
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

/// Equal bytes, taking the same time wherever they differ.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Random bytes for a secret of this process's (a signing key, a token).
/// Without them nothing it signs could be trusted, so it stops.
pub fn secret_bytes(n: usize) -> Vec<u8> {
    random_bytes(n).unwrap_or_else(|| {
        eprintln!("quillo: the operating system gave no random bytes; stopping");
        std::process::exit(1)
    })
}

/// The shortest signing secret not warned about, in characters: 32 random bytes are 43
/// characters as base64url and 64 as hex. It was 32, which counted characters and asked for
/// "32 random bytes": 32 hex characters, 16 bytes, passed with no word (FEEDBACK117.md,
/// Q-1877; branch feedback117).
pub const MIN_SECRET: usize = 43;

/// What is wrong with the secrets in the environment (read through `var`),
/// for a server about to start: a warning for each signing secret shorter
/// than `MIN_SECRET` (one signed cookie or call is enough to guess a short
/// one offline).
pub fn secret_problems(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut warnings = Vec::new();
    for name in ["QUILLO_SECRET", "QUILLO_SERVICE_SECRET", "LIMER_ADMIN_SECRET"] {
        if let Some(s) = var(name).filter(|s| !s.is_empty()) {
            let n = s.chars().count();
            if n < MIN_SECRET {
                // "1 character", not "1 characters" (FEEDBACK108.md, Q-1687; branch
                // feedback107-109); and characters, which is what is counted (Q-1877).
                warnings.push(format!(
                    "{} is {} character{}; a signing secret should be at least 32 random bytes, which is {} characters or more (`openssl rand -hex 32` makes one of 64)",
                    name,
                    n,
                    if n == 1 { "" } else { "s" },
                    MIN_SECRET
                ));
            }
        }
    }
    warnings
}

/// Random bytes for an id (a request's, a call's): the operating system's, as `random_bytes`
/// gives, taken 4 KiB at a time and kept by each thread, so that a request makes no system call
/// for its id; each byte is given once and wiped. Not for a secret: that is `secret_bytes`
/// (2026-11-09, the server benchmark: `getentropy` was 4% of a page's time). Quillo forks no
/// process that does not exec, which would give one id twice.
pub fn id_bytes(n: usize) -> Option<Vec<u8>> {
    if n > ID_POOL / 16 {
        return random_bytes(n);
    }
    let mut out = vec![0u8; n];
    id_bytes_into(&mut out).then_some(out)
}

const ID_POOL: usize = 4096;

/// `id_bytes` into `out` (no more than 256 bytes), with no allocation: a request's id is made
/// on the stack (branch speed-fortunes). False when the system gives no random bytes.
pub fn id_bytes_into(out: &mut [u8]) -> bool {
    thread_local! {
        static KEPT: std::cell::RefCell<(Vec<u8>, usize)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
    }
    let n = out.len();
    debug_assert!(n <= ID_POOL / 16);
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        if k.1 + n > k.0.len() {
            let mut fresh = vec![0u8; ID_POOL];
            if !pool_fill(&mut fresh) {
                return false;
            }
            *k = (fresh, 0);
        }
        let at = k.1;
        out.copy_from_slice(&k.0[at..at + n]);
        k.0[at..at + n].fill(0);
        k.1 += n;
        true
    })
}

/// The id pool's random bytes. On Apple systems `arc4random_buf`, the system's own generator in
/// the process (ChaCha20, seeded and reseeded by the kernel), at once: `getentropy`, which the
/// getrandom crate calls there, gives 256 bytes a call, sixteen system calls a refill (branch
/// speed-fortunes: 0.4% of the Fortunes page's time). Elsewhere the getrandom crate's one call.
fn pool_fill(buf: &mut [u8]) -> bool {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // SAFETY: `buf` is valid for writes of its length.
        unsafe { libc::arc4random_buf(buf.as_mut_ptr().cast(), buf.len()) };
        true
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        getrandom::getrandom(buf).is_ok()
    }
}

pub fn random_bytes(n: usize) -> Option<Vec<u8>> {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).ok()?;
    Some(b)
}

fn sha256(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let t = text(&args, 0, "sha256", line)?;
    Ok(Value::str(hex(&Sha256::digest(t.as_bytes()))))
}

fn hmac(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let key = text(&args, 0, "hmac", line)?;
    let msg = text(&args, 1, "hmac", line)?;
    Ok(Value::str(hex(&hmac_sha256(key.as_bytes(), msg.as_bytes()))))
}

/// `crypto.token(bytes = 32)`: random from the operating system, for session
/// ids, reset links and API keys.
fn token(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let n = match args.first() {
        None | Some(Value::Nil) => 32,
        Some(Value::Int(n)) if (1..=1024).contains(n) => *n as usize,
        Some(v) => return fail(line, format!("`crypto.token` takes a number of bytes from 1 to 1024, got {}", v.repr())),
    };
    match random_bytes(n) {
        Some(b) => Ok(Value::str(b64url(&b))),
        None => fail(line, "`crypto.token`: the operating system gave no random bytes"),
    }
}

/// Hashes run at most one per core at a time (each takes 19 MiB), so a
/// flood of logins cannot take the server's memory; past `MOST_WAITING`
/// waiting their turn, more are refused. In the server they wait without
/// holding a thread (queries and `http` calls need those), then run on
/// threads of their own.
const MOST_WAITING: usize = 1024;

fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

pub(crate) fn hashing<T: Send + 'static>(it: &mut Interp, work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    static WAITING: AtomicUsize = AtomicUsize::new(0);
    if WAITING.fetch_add(1, SeqCst) >= MOST_WAITING {
        WAITING.fetch_sub(1, SeqCst);
        return Err("too many passwords are being checked at once; try again shortly".into());
    }
    struct Left;
    impl Drop for Left {
        fn drop(&mut self) {
            WAITING.fetch_sub(1, SeqCst);
        }
    }
    let _left = Left;
    // Inside a SQLite transaction (which no other request may run in meanwhile): here, in turn.
    if it.sqlite_tx > 0 || crate::httpd::held() {
        return Ok(in_turn(work));
    }
    static TURNS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    let turns = || TURNS.get_or_init(|| tokio::sync::Semaphore::new(cores()));
    // Outside a request's coroutine: here too. A request over HTTP/2 or HTTP/3 may run on a
    // thread of the runtime (`h2srv::run_direct`): the others go on meanwhile. It held them all
    // up: with 16 passwords checked at once, another visitor's page took 472 ms, and 14 over
    // HTTP/1.1 (FEEDBACK143.md, Q-2306; branch h2-waits).
    if !crate::httpd::in_task() {
        if tokio::runtime::Handle::try_current().is_err() {
            return Ok(in_turn(work));
        }
        return Ok(it.unlocked(move || {
            let _turn = crate::h2srv::wait_here(turns().acquire());
            work()
        }));
    }
    let fut = Box::pin(async move {
        let _turn = turns().acquire().await;
        tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string())
    });
    match crate::httpd::await_elsewhere(fut) {
        Some(Ok(r)) => r,
        Some(Err(e)) => Err(e),
        None => Err("password hashing failed unexpectedly".into()),
    }
}

/// `f` once fewer than one hash per core is running.
fn in_turn<T>(f: impl FnOnce() -> T) -> T {
    use std::sync::{Condvar, Mutex};
    static RUNNING: Mutex<usize> = Mutex::new(0);
    static FREED: Condvar = Condvar::new();
    let mut n = RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    while *n >= cores() {
        n = FREED.wait(n).unwrap_or_else(std::sync::PoisonError::into_inner);
    }
    *n += 1;
    drop(n);
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            *RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner) -= 1;
            FREED.notify_one();
        }
    }
    let _done = Done;
    f()
}

/// An Argon2id hash of `pw`, salted.
pub(crate) fn argon_hash(pw: &[u8]) -> Result<String, String> {
    use argon2::password_hash::{PasswordHasher, SaltString};
    let salt = random_bytes(16).ok_or("the operating system gave no random bytes")?;
    let salt = SaltString::encode_b64(&salt).map_err(|e| e.to_string())?;
    argon2::Argon2::default().hash_password(pw, &salt).map(|h| h.to_string()).map_err(|e| e.to_string())
}

/// Whether `pw` is what `hash` was made from. Anything that is not such a
/// hash is checked against a stand-in, taking as long, and is false.
pub(crate) fn argon_check(pw: &[u8], hash: Option<&str>) -> bool {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    let check = |h: &PasswordHash| argon2::Argon2::default().verify_password(pw, h);
    let stand_in = || {
        let _ = check(&PasswordHash::new(STAND_IN).expect("the stand-in hash parses"));
        false
    };
    match hash.map(PasswordHash::new) {
        // Argon2 hashes only when the text has a salt and a hash, and then gives `Password` for a
        // wrong one; anything else it refuses at once: a PHC text of another algorithm
        // (`$scrypt$...`, a migrated account's), or one whose parameters it cannot take, answered
        // in no time where a real hash took 10 ms, and told an attacker such an account is there.
        // Those take the stand-in's work too (FEEDBACK80.md, Q-1264; branch feedback72-81).
        Some(Ok(h)) if hash != Some(STAND_IN) && h.salt.is_some() && h.hash.is_some() => match check(&h) {
            Ok(()) => true,
            Err(argon2::password_hash::Error::Password) => false,
            Err(_) => stand_in(),
        },
        _ => stand_in(),
    }
}

fn hash_password(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let pw = text(&args, 0, "hash_password", line)?;
    match hashing(it, move || argon_hash(pw.as_bytes())).and_then(|r| r) {
        Ok(h) => Ok(Value::str(h)),
        Err(e) => fail(line, format!("`crypto.hash_password`: {}", e)),
    }
}

/// A hash of nothing in particular, checked against when there is none.
const STAND_IN: &str = "$argon2id$v=19$m=19456,t=2,p=1$c3RhbmQtaW4tc2FsdA$DhLSbtFH5pnvXR6WmcnVCvnVK8wTrW0J5FPGMXBhEMk";

/// False for a wrong password, and for anything that is not a hash made by
/// `hash_password` (so a missing hash never lets anyone in). Taking as long
/// either way: an unknown user's login answers no sooner than a known one's,
/// which would tell who has an account.
fn verify_password(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let pw = text(&args, 0, "verify_password", line)?;
    let hash = match args.get(1) {
        Some(Value::Str(h) | Value::Css(h)) => Some(h.clone()),
        _ => None,
    };
    match hashing(it, move || argon_check(pw.as_bytes(), hash.as_deref())) {
        Ok(ok) => Ok(Value::Bool(ok)),
        Err(e) => fail(line, format!("`crypto.verify_password`: {}", e)),
    }
}

fn equal(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let a = text(&args, 0, "equal", line)?;
    let b = text(&args, 1, "equal", line)?;
    Ok(Value::Bool(same(a.as_bytes(), b.as_bytes())))
}

#[cfg(test)]
mod tests {

    /// Ids' bytes from the kept pool: as many as asked, never the same twice, past the pool's
    /// end too, and the large ask from the system itself (2026-11-09).
    #[test]
    fn id_bytes_are_given_once() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..2000 {
            let b = id_bytes(8).unwrap();
            assert_eq!(b.len(), 8);
            assert!(seen.insert(b));
        }
        assert_eq!(id_bytes(0).unwrap().len(), 0);
        assert_eq!(id_bytes(256).unwrap().len(), 256);
        assert_eq!(id_bytes(257).unwrap().len(), 257);
        assert_eq!(id_bytes(4000).unwrap().len(), 4000);
        // Threads have pools of their own.
        let other = std::thread::spawn(|| id_bytes(8).unwrap()).join().unwrap();
        assert!(!seen.contains(&other));
    }

    use super::*;

    #[test]
    fn known_answers() {
        // RFC 4231, test case 2.
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // A key longer than a block is hashed first (RFC 4231, test case 6).
        assert_eq!(
            hex(&hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            assert_eq!(unb64url(&b64url(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(b64url(b"\xfb\xff"), "-_8");
        assert_eq!(unb64url("a"), None);
        assert_eq!(unb64url("a=bc"), None);
        assert!(argon2::password_hash::PasswordHash::new(STAND_IN).is_ok());
    }
}
