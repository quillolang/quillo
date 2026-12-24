//! A program inside an app, with no HTTP server (FEEDBACK39.md, Q-465 to Q-470; branch
//! feedback36-39).
//!
//! A phone app and `quillo app` served the program on 127.0.0.1 and pointed a web view at it:
//! the window's origin changed with the port (and the page's storage with it), iOS may take a
//! suspended app's socket back, and any other app on the phone could reach the port. Here the
//! program runs in the app's process and nothing listens: the app's web view asks for its pages
//! through a scheme of its own (`quillo://app/`), and the app hands each request to `request`.
//! What a scheme cannot carry goes through the app's message bridge: a connection that stays
//! (live data, channels) is `connect`, a numbered stream of messages each way.
//!
//! The program sees nothing new: its requests are answered by the same code that answers a
//! server's (`server::Worker::answer`), on threads of the program's own. A long-lived answer
//! (a long poll, a WebSocket, a large file sent from disk) that a server hands its socket to is
//! handed one end of a pair of local sockets, and the other end is read here. The web view keeps
//! no cookies for a custom scheme, so the cookie jar is kept here, in the app's folder, and a
//! session lasts from one launch to the next. Jobs, ticks and calls made `later` reach the
//! program without a connection to itself.

use crate::server::{Answer, App, HttpRequest, HttpResponse, Loaded, Worker};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Where an answer goes: its head, then its body (in parts when it is made as it goes), then
/// its end. `body` gives false when the page has gone, and nothing more is made.
pub trait Reply: Send {
    fn head(&mut self, status: u16, headers: &[(String, String)]);
    fn body(&mut self, part: &[u8]) -> bool;
    fn end(&mut self);

    /// Said before the head of an answer that is made as it goes and has no known length: a
    /// `stream`, `events`, a page with waiting parts.
    fn as_it_goes(&mut self) {}

    /// How many bytes `body` was given that the page has not taken yet: none, for a reply that
    /// takes all at once (FEEDBACK111.md, Q-1751; branch phone-stream).
    fn waiting(&self) -> usize {
        0
    }

    /// Waits until no more than `most` bytes are waiting, for as long as `within` says (with no
    /// limit for None); false when the page has gone, or has not taken enough by then.
    fn drain(&mut self, _most: usize, _within: Option<Duration>) -> bool {
        true
    }

    /// What to do once the page has gone, for an answer with nothing to send just then: `body`
    /// tells it only when there is a part to give. Done at once when it has gone already; the
    /// last one given counts.
    fn on_gone(&mut self, _then: Box<dyn FnOnce() + Send>) {}
}

/// A message on a connection: text, bytes, or its end.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    Text(String),
    Binary(Vec<u8>),
    Close,
}

/// A program running in this process, answering an app's requests.
#[derive(Clone)]
pub struct Program {
    inner: Arc<Inner>,
}

struct Inner {
    app: Arc<App>,
    queue: Mutex<VecDeque<(HttpRequest, Box<dyn Reply>)>>,
    ready: Condvar,
    jar: Mutex<Jar>,
    /// Where the jar is kept.
    jar_file: Option<PathBuf>,
    conns: Mutex<HashMap<u64, Pipe>>,
    next: AtomicU64,
    stopping: AtomicBool,
    /// Answers kept for `/_quillo/posted/<id>`: a form's answers, the last few, for a while.
    posted: Mutex<Posted>,
    idle_workers: AtomicUsize,
    total_workers: AtomicUsize,
    /// The policy's `max_body`: an app has no `--max-body`, and no limit of its own, as what it is
    /// sent is its one person's (FEEDBACK111.md, Q-1750; branch phone-finish).
    max_body: Option<usize>,
}

/// How many of a form's answers are kept for the page to show again, and for how many seconds.
const POSTED_KEPT: usize = 16;
const POSTED_FOR: i64 = 60 * 60;

/// A form's answers that are pages (see `Program::post`), each with its id and when it was
/// given, oldest first. An answer was given once and then forgotten, and two ordinary things
/// ask for it again: Back to the page, and a web view restoring its history after the system
/// ended the app. Both got a bare 404, "this answer was shown already". The last `POSTED_KEPT`
/// are kept now, each for `POSTED_FOR` seconds, and shown as they were, as a browser's cache
/// shows the page of a post again without sending the post (FEEDBACK123.md, Q-1990; the user's
/// decision of 2026-12-15; branch feedback123-130).
#[derive(Default)]
struct Posted(VecDeque<(String, i64, HttpResponse)>);

impl Posted {
    fn keep(&mut self, id: String, resp: HttpResponse, now: i64) {
        self.0.retain(|(_, at, _)| now - *at < POSTED_FOR);
        while self.0.len() >= POSTED_KEPT {
            self.0.pop_front();
        }
        self.0.push_back((id, now, resp));
    }

    fn shown(&mut self, id: &str, now: i64) -> Option<HttpResponse> {
        self.0.retain(|(_, at, _)| now - *at < POSTED_FOR);
        self.0.iter().find(|(kept, _, _)| kept == id).map(|(_, _, resp)| resp.clone())
    }
}

/// The answer for a form's answer that is not kept: a 303 to the page the form was sent from,
/// which the address carries (`?from=`, written by `SHELL_JS`), so the person is at the form
/// again, in the app's own look. Only to a page of the program's own (`own_page`); else, or
/// with none named, to its first page.
fn posted_gone(query: &str) -> HttpResponse {
    let from = query.split('&').find_map(|pair| pair.strip_prefix("from=")).map(|v| crate::server::percent_decode(v, false));
    let to = from.filter(|p| own_page(p)).unwrap_or_else(|| "/".to_string());
    let mut resp = crate::server::plain_response(303, "");
    resp.headers.push(("location".into(), to));
    resp.headers.push(("cache-control".into(), "no-store".into()));
    resp
}

/// Whether `p` is a path of the program's own that a kept answer's address may send the page
/// to: one that starts with a single `/`, written in visible ASCII as a page's address is
/// (`location.pathname` and `location.search`), with no `\` (which a web view reads as `/`,
/// so `/\host` is another site), and not a kept answer's own address (no going round).
fn own_page(p: &str) -> bool {
    p.starts_with('/') && !p.starts_with("//") && !p.starts_with("/_quillo/posted/") && p.bytes().all(|b| (0x21..=0x7e).contains(&b) && b != b'\\')
}

/// How many persistent threads answer requests; extra workers spawn on demand up to `MAX_WORKERS`
/// so long-lived streamed routes (`stream(...)`) cannot starve the WebView (FEEDBACK92.md, Q-1421).
const WORKERS: usize = 4;
const MAX_WORKERS: usize = 64;
const EXTRA_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

impl Program {
    /// Copies the program bundled at `bundle` into `<data>/app` (see `mobile::sync`), loads
    /// `main` ("main.qwe" when empty) and starts it, with no socket. `device` is what the app
    /// knows of the device, as JSON, for `platform()`; `runtime` is `"mobile"` or `"app"`.
    pub fn open(bundle: &Path, data: &Path, main: &str, device: &str, runtime: &'static str) -> Result<Program, String> {
        crate::platform::set_runtime(runtime);
        crate::platform::set_launcher(device);
        let app_dir = data.join("app");
        std::fs::create_dir_all(&app_dir).map_err(|e| format!("{}: {}", app_dir.display(), e))?;
        crate::mobile::sync(bundle, &app_dir)?;
        crate::mobile::keep_secret(data)?;
        let main = if main.is_empty() { "main.qwe" } else { main };
        let path = app_dir.join(main);
        if !path.exists() {
            return Err(format!("no {} in the app's program", main));
        }
        crate::mobile::hold_policy(&path)?;
        let (tx, rx) = std::sync::mpsc::channel::<Result<App, String>>();
        // Loaded on a thread with a server's stack.
        let loader = std::thread::Builder::new().name("quillo-load".into()).stack_size(crate::server::WORKER_STACK).spawn(move || {
            let base = path.parent().map_or_else(|| app_dir.clone(), Path::to_path_buf);
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            crate::service::serve_as(&stem);
            let mut interp = crate::Interp::new(&base);
            interp.env_file = Arc::new(crate::mobile::app_env(&app_dir.join("app.toml")));
            let shared = interp.shared.clone();
            if let Err(e) = interp.load_file(&path) {
                let _ = tx.send(Err(e.to_string()));
                return;
            }
            if interp.routes.is_empty() && interp.mounts.is_empty() {
                let _ = tx.send(Err(format!("{} declares no routes, so there is nothing to show", path.display())));
                return;
            }
            let app = App::new(Loaded::Ready(interp), shared, &path, &base, false);
            // Loaded: the lock goes with it to the threads that answer.
            app.shared().gil.release();
            let _ = tx.send(Ok(app));
        });
        loader.map_err(|e| format!("cannot start the program's thread: {}", e))?;
        let app = rx.recv().map_err(|_| "the program stopped as it loaded".to_string())??;
        Ok(Program::of(app, Some(data.join(".quillo").join("cookies.json"))))
    }

    /// A program already loaded (`quillo app`), its lock given up; the jar kept in `jar_file`.
    pub fn of(app: App, jar_file: Option<PathBuf>) -> Program {
        crate::value::SERVING.store(true, SeqCst);
        crate::statics::IN_APP.store(true, SeqCst);
        crate::value::HIDING.store(!app.watch, SeqCst);
        crate::server::SHOW_ERRORS.store(app.watch, SeqCst);
        let jar = jar_file.as_deref().map(Jar::read).unwrap_or_default();
        if let Some(f) = jar_file.as_deref() {
            own_jar(f);
        }
        let inner = Arc::new(Inner {
            app: Arc::new(app),
            queue: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
            jar: Mutex::new(jar),
            jar_file,
            conns: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            stopping: AtomicBool::new(false),
            posted: Mutex::new(Posted::default()),
            idle_workers: AtomicUsize::new(0),
            total_workers: AtomicUsize::new(WORKERS),
            max_body: crate::policy::get().max_body,
        });
        for i in 0..WORKERS {
            let inner = inner.clone();
            let _ = std::thread::Builder::new().name(format!("quillo-embed-{}", i)).stack_size(crate::server::WORKER_STACK).spawn(move || work(inner, false));
        }
        // Jobs, ticks and calls made later, with no connection to the program (Q-468).
        let local = inner.clone();
        crate::jobs::answer_here(Box::new(move |req| answer_now(&local, req)));
        crate::server::start_embedded(&inner.app);
        Program { inner }
    }

    /// One request: its answer comes on `reply`, on one of the program's threads.
    pub fn request(&self, req: HttpRequest, reply: Box<dyn Reply>) {
        self.ask(req, reply, 0)
    }

    /// `request`, after `hops` redirects (see `Carried`'s `next`).
    fn ask(&self, req: HttpRequest, reply: Box<dyn Reply>, hops: u8) {
        let mut req = req;
        // Asked for whole, whatever copy the page holds: a web view revalidates a file (`files`
        // answers with an ETag and `no-cache`) with `If-None-Match`, the program answered 304,
        // and an answer an Android app hands its web view cannot be a 3xx, so the app stopped on
        // the second page linking a stylesheet. Nothing is on a network here for a 304 to save,
        // so no shell is given one (FEEDBACK122.md, Q-1970; branch feedback122).
        req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("if-none-match") && !k.eq_ignore_ascii_case("if-modified-since"));
        // A page's own `fetch`, sent by the shell's script (`SHELL_JS`), which follows a redirect
        // itself: it asks with this header, which is the script's word to this side and not the
        // program's to read (FEEDBACK123.md, Q-1992; branch feedback123-130).
        let mut follows = false;
        req.headers.retain(|(k, v)| {
            let asks = k.eq_ignore_ascii_case("x-quillo-fetch");
            follows |= asks && v == "follow";
            !asks
        });
        // A page asked for, as a web view asks for one (a link, a form, an address gone to): its
        // `Accept` starts with `text/html`, which a script's `fetch`, an image or a style sheet
        // does not say (measured in WebKit on the iOS simulator and in Android's WebView on
        // the emulator: neither sends `Sec-Fetch-Dest` to an app's own address).
        let page = req.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("accept") && page_first(v));
        // What a page shows or runs, an image or a script, says another `Accept` (see `next`).
        let part = !follows && !page && (req.method == "GET" || req.method == "HEAD") && req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("accept"));
        let next = (part && hops < MOST_HOPS).then(|| (self.clone(), hops + 1));
        let asked = Asked::of(&req, next.is_some());
        // A HEAD is answered with no body, as a server answers it: the shells were handed the body
        // (found with FEEDBACK111.md, Q-1751; branch after-099). Inside what follows a redirect or
        // writes a page of its own for one, and before the answers given here, so that none of
        // them gives it one either.
        let head = req.method == "HEAD";
        let reply: Box<dyn Reply> = if head { Box::new(Headless { to: reply, headed: false, ended: false }) } else { reply };
        let reply: Box<dyn Reply> = Box::new(Carried { to: reply, replaced: false, follows, page, next, asked });
        // A form's answer, kept for the page to show (see `post`).
        if let Some(rest) = req.url.strip_prefix("/_quillo/posted/") {
            let (id, query) = rest.split_once('?').unwrap_or((rest, ""));
            let kept = self.inner.posted.lock().unwrap_or_else(std::sync::PoisonError::into_inner).shown(id, now());
            let mut reply = reply;
            // One no longer kept (the app was ended and started again, or seventeen forms and an
            // hour later): on to the form's own page, not a bare "this answer was shown already"
            // (FEEDBACK123.md, Q-1990; branch feedback123-130).
            let mut resp = kept.unwrap_or_else(|| posted_gone(query));
            if head {
                let len = resp.body.len() as u64;
                head_length(&mut resp, len);
            }
            send_whole(&mut *reply, &resp);
            return;
        }
        if let Some(most) = self.inner.max_body.filter(|&most| req.body.len() > most) {
            crate::httpd::log_refused_stream(&req.method, &req.url, "app", 413, &crate::httpd::body_over(Some(req.body.len()), most, ""));
            let mut reply = reply;
            let mut resp = crate::server::plain_response(413, "request body too large\n");
            if head {
                let len = resp.body.len() as u64;
                head_length(&mut resp, len);
            }
            send_whole(&mut *reply, &resp);
            return;
        }
        self.inner.jar.lock().unwrap_or_else(std::sync::PoisonError::into_inner).add_to(&mut req);
        // One more thread when the idle ones are fewer than the requests waiting for one, both
        // counted under the queue's lock: each of several requests at once saw the same idle
        // thread and left it to that, so the ones past the idle threads waited until an answer
        // ended, for good behind streams whose page did not read (found by its test;
        // FEEDBACK111.md, Q-1751; branch phone-stream).
        let more = {
            let mut q = self.inner.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            q.push_back((req, reply));
            q.len() > self.inner.idle_workers.load(SeqCst)
        };
        if more && !self.inner.stopping.load(SeqCst) {
            let mut cur = self.inner.total_workers.load(SeqCst);
            while cur < MAX_WORKERS {
                match self.inner.total_workers.compare_exchange_weak(cur, cur + 1, SeqCst, SeqCst) {
                    Ok(_) => {
                        let inner = self.inner.clone();
                        if std::thread::Builder::new()
                            .name("quillo-embed-extra".into())
                            .stack_size(crate::server::WORKER_STACK)
                            .spawn(move || work(inner, true))
                            .is_err()
                        {
                            self.inner.total_workers.fetch_sub(1, SeqCst);
                        }
                        break;
                    }
                    Err(n) => cur = n,
                }
            }
        }
        self.inner.ready.notify_one();
    }

    /// `request`, waiting for the whole answer.
    pub fn request_whole(&self, req: HttpRequest) -> HttpResponse {
        let (tx, rx) = std::sync::mpsc::channel();
        self.request(req, Box::new(Whole { status: 0, headers: Vec::new(), body: Vec::new(), done: Some(tx) }));
        rx.recv().unwrap_or_else(|_| crate::server::plain_response(500, "the program stopped\n"))
    }

    /// `request`, its answer taken in parts as they are made, by a shell that hands them to its
    /// web view.
    pub fn request_parts(&self, req: HttpRequest) -> Parts {
        let flow = Arc::new(Flow::default());
        self.request(req, Box::new(Given(flow.clone())));
        Parts(flow)
    }

    /// A form the scheme cannot carry, sent through the bridge: answered now and kept, so that
    /// the page can go to `/_quillo/posted/<id>` to show it, as after an ordinary post, and again
    /// on Back (`Posted`). The id, or the answer itself when it is a redirect (the page follows
    /// it).
    pub fn post(&self, req: HttpRequest) -> (Option<String>, HttpResponse) {
        let resp = self.request_whole(req);
        if (300..400).contains(&resp.status) {
            return (None, resp);
        }
        let id = crate::service::new_id(16);
        self.inner.posted.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keep(id.clone(), resp.clone(), now());
        (Some(id), resp)
    }

    /// A connection the page keeps (live data, channels), through the bridge: `req` is the
    /// request a page would upgrade to a WebSocket. What the program sends comes on `to_page`
    /// until it gives false or the connection ends. Its number, for `send` and `close`.
    pub fn connect(&self, req: HttpRequest, to_page: Box<dyn FnMut(Frame) -> bool + Send>) -> Result<u64, String> {
        let mut req = req;
        self.inner.jar.lock().unwrap_or_else(std::sync::PoisonError::into_inner).add_to(&mut req);
        let key = crate::service::new_id(16);
        for (k, v) in [("upgrade", "websocket"), ("connection", "Upgrade"), ("sec-websocket-version", "13")] {
            req.headers.push((k.into(), v.into()));
        }
        req.headers.push(("sec-websocket-key".into(), key));
        let (ours, theirs) = pair().map_err(|e| e.to_string())?;
        let answered = answer_now_with(&self.inner, req, Some(theirs));
        if answered.status != 101 {
            return Err(format!("the program answered {} where a connection was asked for", answered.status));
        }
        let id = self.inner.next.fetch_add(1, SeqCst);
        let reader = ours.try_clone().map_err(|e| e.to_string())?;
        self.inner.conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, ours);
        let inner = self.inner.clone();
        let _ = std::thread::Builder::new().name("quillo-embed-conn".into()).spawn(move || {
            read_frames(reader, to_page);
            inner.conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        });
        Ok(id)
    }

    /// Sends a message from the page on connection `id`.
    pub fn send(&self, id: u64, frame: Frame) -> bool {
        let mut conns = self.inner.conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(s) = conns.get_mut(&id) else { return false };
        let (op, data): (u8, &[u8]) = match &frame {
            Frame::Text(t) => (0x1, t.as_bytes()),
            Frame::Binary(b) => (0x2, b),
            Frame::Close => (0x8, &[]),
        };
        s.write_all(&client_frame(op, data)).is_ok()
    }

    /// Ends connection `id`, as the page leaving does.
    pub fn close(&self, id: u64) {
        if let Some(s) = self.inner.conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id) {
            let mut s = s;
            let _ = s.write_all(&client_frame(0x8, &[]));
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Loads the program again when its files change (`quillo app --watch`), as a server does.
    pub fn watch(&self) {
        crate::statics::WATCH_SERVED.store(true, SeqCst);
        let _ = std::thread::Builder::new().name("quillo-watch".into()).stack_size(crate::server::WORKER_STACK).spawn(crate::server::watcher(self.inner.app.clone()));
    }

    /// The app goes behind the home screen: its cookies are kept now, as it may not come back.
    pub fn suspend(&self) {
        self.inner.jar.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keep(self.inner.jar_file.as_deref());
    }

    pub fn resume(&self) {}

    /// Stops answering: the threads end once what they answer is answered.
    pub fn stop(&self) {
        self.suspend();
        self.inner.stopping.store(true, SeqCst);
        self.inner.ready.notify_all();
        for (_, s) in self.inner.conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).drain() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// A jar written before 0.9.5, readable by others, is its owner's alone from now on: a plain file
/// only, not what a link points to (FEEDBACK131.md, Q-2155; branch feedback131).
fn own_jar(f: &Path) {
    #[cfg(unix)]
    if std::fs::symlink_metadata(f).is_ok_and(|m| m.is_file()) {
        let _ = std::fs::set_permissions(f, std::os::unix::fs::PermissionsExt::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = f;
}

/// A key for signing sessions kept in `dir`, made once, unless `QUILLO_SECRET` is set: an app is
/// one person's, and their session lasts from one launch to the next.
pub fn keep_secret(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    crate::mobile::keep_secret(dir)
}

/// A request in the form an app gives it: the method, the URL (`quillo://app/notes?x=1`,
/// `https://quillo.localhost/notes`, or a path), headers and body. Its host is the URL's (`app`
/// for a path), so the page's own origin is the program's.
pub fn request_of(method: &str, url: &str, headers: Vec<(String, String)>, body: Vec<u8>) -> HttpRequest {
    let (host, path) = match url.find("://") {
        Some(i) => {
            let rest = &url[i + 3..];
            let at = rest.find(['/', '?']).unwrap_or(rest.len());
            let path = &rest[at..];
            (rest[..at].to_string(), if path.starts_with('/') { path.to_string() } else { format!("/{}", path) })
        }
        None if url.starts_with('/') => ("app".to_string(), url.to_string()),
        None => ("app".to_string(), format!("/{}", url)),
    };
    let path = path.split('#').next().unwrap_or("/").to_string();
    let mut headers: Vec<(String, String)> = headers.into_iter().filter(|(k, _)| !k.eq_ignore_ascii_case("host") && !k.eq_ignore_ascii_case("cookie")).collect();
    headers.push(("host".into(), host));
    HttpRequest { method: method.to_ascii_uppercase(), url: path, headers, body, remote: "app".into() }
}

/// What the threads do: take a request, answer it, and wait for the next.
fn work(inner: Arc<Inner>, temporary: bool) {
    struct WorkerGuard(Arc<Inner>);
    impl Drop for WorkerGuard {
        fn drop(&mut self) {
            self.0.total_workers.fetch_sub(1, SeqCst);
        }
    }
    let _guard = WorkerGuard(inner.clone());
    let mut worker = Worker::new(&inner.app);
    loop {
        let job = {
            let mut q = inner.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.idle_workers.fetch_add(1, SeqCst);
            let popped = loop {
                if inner.stopping.load(SeqCst) {
                    break None;
                }
                if let Some(j) = q.pop_front() {
                    break Some(j);
                }
                if temporary {
                    let (next_q, timed) = inner.ready.wait_timeout(q, EXTRA_IDLE_TIMEOUT).unwrap_or_else(std::sync::PoisonError::into_inner);
                    q = next_q;
                    if timed.timed_out() && q.is_empty() {
                        break None;
                    }
                } else {
                    q = inner.ready.wait(q).unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            };
            inner.idle_workers.fetch_sub(1, SeqCst);
            match popped {
                Some(j) => j,
                None => return,
            }
        };
        let (req, reply) = job;
        if worker.outdated(&inner.app) {
            worker = Worker::new(&inner.app);
        }
        answer(&inner, &mut worker, req, reply);
    }
}

/// Where a streamed answer goes: the reply's head when it starts, its parts as they come.
struct ReplySink<'a> {
    reply: &'a mut dyn Reply,
    inner: &'a Inner,
    gone: bool,
    /// The request's path, whose folder a cookie with no `Path` is for.
    asked: &'a str,
    /// How long it has waited for its page in place, holding the program (`room`).
    waited: Duration,
}

impl ReplySink<'_> {
    /// Waits for a page that reads slower than its answer is made. The program's lock is given
    /// up meanwhile, as a server's stream gives up its turn: held, one page that stopped reading
    /// would have stopped every other request of the app (FEEDBACK111.md, Q-1751; branch
    /// phone-stream). Inside a SQLite transaction it cannot be given up, as another request would
    /// run its SQL in it: there the server's bounds hold (`httpd::HELD_OUTPUT`, `HELD_WAIT`).
    fn room(&mut self) -> bool {
        if crate::httpd::held() {
            let most = (crate::httpd::HELD_OUTPUT as u64).min(crate::httpd::value_most()) as usize;
            if self.reply.waiting() <= most {
                return true;
            }
            let began = Instant::now();
            let taken = self.reply.drain(most, Some(crate::httpd::HELD_WAIT.saturating_sub(self.waited)));
            self.waited += began.elapsed();
            return taken;
        }
        if self.reply.waiting() <= PARTS_WAITING {
            return true;
        }
        // Takes the lock back even if the wait panics: the worker gives back a lock it holds.
        struct Relock<'a>(&'a crate::shared::Gil);
        impl Drop for Relock<'_> {
            fn drop(&mut self) {
                self.0.acquire();
            }
        }
        // Not counted as the program computing (`--max-compute`, the watchdog).
        let _paused = crate::httpd::pause_watched();
        self.inner.app.shared().gil.release();
        let _relock = Relock(&self.inner.app.shared().gil);
        self.reply.drain(PARTS_WAITING, None)
    }
}

impl crate::stream::Sink for ReplySink<'_> {
    fn chunked(&self) -> bool {
        false
    }

    fn start(&mut self, resp: &HttpResponse, _: bool) -> bool {
        self.inner.jar.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take_from(resp, self.asked, self.inner.jar_file.as_deref());
        // Not those the program sent none of (FEEDBACK55.md, Q-710; branch feedback55), nor a
        // length or framing it set: what is made as it goes has none, and a server's head of it
        // writes its own (found in review; FEEDBACK111.md, Q-1751; branch after-099).
        let framing = |k: &str| k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding");
        let headers: Vec<(String, String)> = resp.headers.iter().filter(|(k, v)| v != crate::server::DROPPED && !framing(k)).cloned().collect();
        self.reply.as_it_goes();
        self.reply.head(resp.status, &headers);
        true
    }

    fn write(&mut self, data: &[u8]) -> bool {
        if self.gone {
            return false;
        }
        self.gone = !self.reply.body(data) || !self.room();
        !self.gone
    }
}

thread_local! {
    /// This thread's requests, seen by the watchdog and held to the policy's `max_compute`, as an
    /// event loop's are: an app's were seen by nothing, so a handler that never ended froze the
    /// app with no word of which (FEEDBACK111.md, Q-1759; branch phone-finish).
    static WATCHED: crate::httpd::Watched = crate::httpd::watched();
}

/// `worker`'s answer, watched from when it has the program's lock: waiting for it is another's
/// doing.
fn watched_answer(inner: &Inner, worker: &mut Worker, req: HttpRequest, sink: Option<&mut dyn crate::stream::Sink>) -> Answer {
    WATCHED.with(|w| {
        let _busy = w.guard();
        worker.answer(&inner.app, req, sink)
    })
}

fn answer(inner: &Arc<Inner>, worker: &mut Worker, req: HttpRequest, mut reply: Box<dyn Reply>) {
    // Its body is left out by `Headless` (see `ask`); its length is the body's, as a server's
    // head says it.
    let head = req.method == "HEAD";
    inner.app.shared().gil.acquire();
    let asked = req.url.clone();
    let mut sink = ReplySink { reply: &mut *reply, inner, gone: false, asked: &asked, waited: Duration::ZERO };
    let got = watched_answer(inner, worker, req, Some(&mut sink));
    drop(sink);
    inner.app.shared().gil.release();
    match got {
        Answer::Respond(mut resp) => {
            inner.jar.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take_from(&resp, &asked, inner.jar_file.as_deref());
            if head {
                let len = resp.body.len() as u64;
                head_length(&mut resp, len);
            }
            send_whole(&mut *reply, &resp);
        }
        // A HEAD of a large file says the length a GET would send (FEEDBACK55.md, Q-725; branch
        // feedback55).
        Answer::Head(mut resp, len) => {
            inner.jar.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take_from(&resp, &asked, inner.jar_file.as_deref());
            head_length(&mut resp, len);
            send_whole(&mut *reply, &resp);
        }
        Answer::Streamed { .. } => reply.end(),
        // A long poll, a stream of events, a file sent from disk: relay off the request pool on
        // a dedicated thread so long-lived detached answers never starve the WebView (Q-1421).
        Answer::Detach(f) | Answer::DetachTls { plain: f, .. } => {
            let Ok((ours, theirs)) = pair() else {
                let mut resp = crate::server::plain_response(500, "no pipe for the answer\n");
                if head {
                    let len = resp.body.len() as u64;
                    head_length(&mut resp, len);
                }
                send_whole(&mut *reply, &resp);
                return;
            };
            f(as_tcp(theirs), Vec::new());
            let inner = inner.clone();
            let _ = std::thread::Builder::new()
                .name("quillo-embed-relay".into())
                .spawn(move || relay(ours, &mut *reply, &inner, &asked));
        }
    }
}

/// An answer at once, with no reply to stream to: for jobs and ticks, a form kept for the page,
/// and the handshake of a connection (`stream`: the socket end a detached answer gets).
fn answer_now_with(inner: &Arc<Inner>, req: HttpRequest, stream: Option<Pipe>) -> HttpResponse {
    let mut worker = Worker::new(&inner.app);
    let asked = req.url.clone();
    inner.app.shared().gil.acquire();
    let got = watched_answer(inner, &mut worker, req, None);
    inner.app.shared().gil.release();
    match got {
        Answer::Respond(resp) | Answer::Head(resp, _) => resp,
        Answer::Streamed { .. } => crate::server::plain_response(200, ""),
        Answer::Detach(f) | Answer::DetachTls { plain: f, .. } => match stream {
            Some(s) => {
                f(as_tcp(s), Vec::new());
                HttpResponse { status: 101, headers: Vec::new(), body: Vec::new() }
            }
            None => {
                let Ok((ours, theirs)) = pair() else { return crate::server::plain_response(500, "no pipe\n") };
                f(as_tcp(theirs), Vec::new());
                let mut w = Whole { status: 0, headers: Vec::new(), body: Vec::new(), done: None };
                relay(ours, &mut w, inner, &asked);
                HttpResponse { status: w.status, headers: w.headers, body: w.body }
            }
        },
    }
}

fn answer_now(inner: &Arc<Inner>, req: HttpRequest) -> HttpResponse {
    answer_now_with(inner, req, None)
}

/// Two connected ends: what a detached answer writes to, and where it is read from here. On
/// Unix a pair of local sockets, which nothing else can reach.
#[cfg(unix)]
type Pipe = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
type Pipe = std::net::TcpStream;

#[cfg(unix)]
fn pair() -> std::io::Result<(Pipe, Pipe)> {
    let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
    no_sigpipe(&ours)?;
    no_sigpipe(&theirs)?;
    Ok((ours, theirs))
}

/// A write to an end whose other end is gone is an error, not SIGPIPE. Rust's own `main` ignores
/// the signal, but in an iPhone app there is none, and Apple has no `MSG_NOSIGNAL`: an answer
/// still writing when its reader let go (a page that left, a HEAD that wants no body) ended the
/// app (found in review; FEEDBACK111.md, Q-1751; branch after-099). Elsewhere std sends with
/// `MSG_NOSIGNAL`.
#[cfg(unix)]
fn no_sigpipe(_s: &Pipe) -> std::io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        use std::os::fd::AsRawFd;
        let one: libc::c_int = 1;
        // SAFETY: a valid descriptor, and an option of an int's size read from a live int.
        let r = unsafe { libc::setsockopt(_s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_NOSIGPIPE, (&one as *const libc::c_int).cast(), std::mem::size_of::<libc::c_int>() as libc::socklen_t) };
        if r != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Elsewhere (Windows), two ends of a loopback connection, the listener taking only the
/// connection made from here, and gone once it has.
#[cfg(not(unix))]
fn pair() -> std::io::Result<(Pipe, Pipe)> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")?;
    let ours = std::net::TcpStream::connect(l.local_addr()?)?;
    loop {
        let (theirs, from) = l.accept()?;
        if from == ours.local_addr()? {
            return Ok((ours, theirs));
        }
    }
}

/// A local socket as the `TcpStream` a detached answer takes: it reads and writes as one.
#[cfg(unix)]
fn as_tcp(s: Pipe) -> std::net::TcpStream {
    use std::os::fd::{FromRawFd, IntoRawFd};
    // SAFETY: the descriptor is given up by `s`; reads, writes, shutting down and timeouts are
    // the same calls on a local socket as on a TCP one.
    unsafe { std::net::TcpStream::from_raw_fd(s.into_raw_fd()) }
}

#[cfg(not(unix))]
fn as_tcp(s: Pipe) -> std::net::TcpStream {
    s
}

/// A HEAD's `content-length`: the length a GET would send, as the server's head writes it, in the
/// place of one the program set itself (or none, with `null`), and none for a status that has no
/// body (found with FEEDBACK111.md, Q-1751, in review; branch after-099). A 205's is 0, as
/// `httpd::write_head` writes it.
fn head_length(resp: &mut HttpResponse, len: u64) {
    resp.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-length"));
    match resp.status {
        205 => resp.headers.push(("content-length".into(), "0".into())),
        s if s < 200 || s == 204 || s == 304 => {}
        _ => resp.headers.push(("content-length".into(), len.to_string())),
    }
}

fn send_whole(reply: &mut dyn Reply, resp: &HttpResponse) {
    let mut headers = resp.headers.clone();
    // Nor those the program sent none of (FEEDBACK55.md, Q-710; branch feedback55).
    headers.retain(|(k, v)| !k.eq_ignore_ascii_case(crate::statics::SEND_HEADER) && v != crate::server::DROPPED);
    reply.head(resp.status, &headers);
    if !resp.body.is_empty() {
        reply.body(&resp.body);
    }
    reply.end();
}

/// An HTTP answer read from a socket, to `reply`: its head, then its body by its length, in
/// chunks, or until the end.
fn relay(mut from: Pipe, reply: &mut dyn Reply, inner: &Inner, asked: &str) {
    // A page that leaves ends what is read for it, also while nothing comes: an answer that is
    // quiet for long kept its thread and the program's end of it until it spoke again
    // (FEEDBACK111.md, Q-1751; branch phone-stream).
    if let Ok(end) = from.try_clone() {
        reply.on_gone(Box::new(move || {
            let _ = end.shutdown(std::net::Shutdown::Both);
        }));
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 << 10];
    let (head_len, status, headers) = loop {
        let mut hs = [httparse::EMPTY_HEADER; 64];
        let mut r = httparse::Response::new(&mut hs);
        if let Ok(httparse::Status::Complete(n)) = r.parse(&buf) {
            let headers: Vec<(String, String)> = r.headers.iter().map(|h| (h.name.to_ascii_lowercase(), String::from_utf8_lossy(h.value).into_owned())).collect();
            break (n, r.code.unwrap_or(500), headers);
        }
        match from.read(&mut chunk) {
            Ok(0) | Err(_) => {
                reply.head(502, &[]);
                reply.end();
                return;
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let resp = HttpResponse { status, headers: headers.clone(), body: Vec::new() };
    inner.jar.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take_from(&resp, asked, inner.jar_file.as_deref());
    let shown: Vec<(String, String)> = headers.iter().filter(|(k, _)| k != "transfer-encoding" && k != "connection").cloned().collect();
    let header = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    if header("content-length").is_none() {
        reply.as_it_goes();
    }
    reply.head(status, &shown);
    let mut rest = buf.split_off(head_len);
    let chunked = header("transfer-encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked"));
    let mut left = header("content-length").and_then(|l| l.trim().parse::<usize>().ok());
    if matches!(status, 101 | 204 | 304) {
        reply.end();
        return;
    }
    loop {
        if chunked {
            // Whole chunks out of what came; the last is empty.
            loop {
                let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") else { break };
                let size = usize::from_str_radix(String::from_utf8_lossy(&rest[..eol]).split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
                if size == 0 {
                    reply.end();
                    return;
                }
                if rest.len() < eol + 2 + size + 2 {
                    break;
                }
                if !reply.body(&rest[eol + 2..eol + 2 + size]) || !reply.drain(PARTS_WAITING, None) {
                    let _ = from.shutdown(std::net::Shutdown::Both);
                    return;
                }
                rest.drain(..eol + 2 + size + 2);
            }
        } else if !rest.is_empty() {
            let take = left.map_or(rest.len(), |l| l.min(rest.len()));
            if !reply.body(&rest[..take]) || !reply.drain(PARTS_WAITING, None) {
                let _ = from.shutdown(std::net::Shutdown::Both);
                return;
            }
            left = left.map(|l| l - take);
            rest.clear();
        }
        if left == Some(0) {
            break;
        }
        match from.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => rest.extend_from_slice(&chunk[..n]),
        }
    }
    reply.end();
}

/// A reply that is given no 3xx without a `Location`: the program's own `respond(304, ...)` or
/// `respond(300, ...)` is nothing a web view can be handed (Android's refuses any 3xx, and one
/// with a `Location` is followed by the shell's page), so it is answered as an error, the reason
/// said in the log and, in development, on the page (FEEDBACK122.md, Q-1970; branch feedback122).
///
/// For a page's own `fetch` (`follows`), a redirect is answered as a 200 that names it, in
/// `x-quillo-redirect` (the status) and `x-quillo-location`, with no body: no web view gives a
/// script a redirect to follow (Android's takes no 3xx from an app and the shell writes a page
/// in its place, WebKit hands the 3xx over unfollowed), so the script was given the 303 itself
/// or a page that is not the answer, where a browser gives the page the redirect led to. The
/// shell's script reads the two headers and goes on, as `fetch` does
/// (FEEDBACK123.md, Q-1992; the user's decision of 2026-12-15; branch feedback123-130).
///
/// For a page asked for (`page`), a redirect is answered with a small page that goes on to its
/// address, under the redirect's own status and `Location`: WebKit does not follow a redirect
/// that an app's scheme answers with, so on iOS a form answered by `redirect(...)` was saved
/// and the old page stayed on screen, as if the tap had done nothing. Android's shell writes
/// such a page itself (and still does, from the status and the `Location`); written here, every
/// shell has it. It goes on with a GET, also after a 307 or a 308
/// (FEEDBACK126.md, Q-2052; branch feedback123-130).
struct Carried {
    to: Box<dyn Reply>,
    /// Something else went in the answer's place: nothing more of the answer is taken.
    replaced: bool,
    /// Asked by the shell's script for a page's `fetch`: a redirect is named, not sent.
    follows: bool,
    /// A page was asked for: a redirect is a page that goes on.
    page: bool,
    /// Who to ask again, for a part of a page (an image, a style sheet, a script, a video): the
    /// program is asked for the address a redirect gives, when it is its own, and that is the
    /// answer, as no web view follows one here. A file behind a redirect was broken in an app and
    /// not in a browser: Android's shell showed its page for a redirect as the image, under a 200
    /// (FEEDBACK111.md, Q-1755; branch phone-finish). Not one to another site, which only the web
    /// view could ask for.
    next: Option<(Program, u8)>,
    /// What was asked, for the log and for `next`.
    asked: Asked,
}

/// A request as it is kept beside its answer: its method, address and sender, and the headers
/// where it may be asked again, one after another in one text. Every request has one and few are
/// read, so it costs no more than the line for the log did (FEEDBACK111.md, Q-1755; branch
/// phone-finish).
struct Asked {
    text: String,
    /// Where each piece of `text` ends.
    ends: Vec<usize>,
}

impl Asked {
    fn of(req: &HttpRequest, again: bool) -> Asked {
        let headers: &[(String, String)] = if again { &req.headers } else { &[] };
        let size = headers.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>();
        let mut kept = Asked { text: String::with_capacity(req.method.len() + req.url.len() + req.remote.len() + size), ends: Vec::with_capacity(3 + 2 * headers.len()) };
        for piece in [&req.method, &req.url, &req.remote].into_iter().chain(headers.iter().flat_map(|(k, v)| [k, v])) {
            kept.text.push_str(piece);
            kept.ends.push(kept.text.len());
        }
        kept
    }

    fn piece(&self, i: usize) -> &str {
        &self.text[if i == 0 { 0 } else { self.ends[i - 1] }..self.ends[i]]
    }

    /// The method and path, for the log.
    fn line(&self) -> String {
        format!("{} {}", self.piece(0), self.piece(1).split('?').next().unwrap_or("/"))
    }

    /// The request again, one with no body.
    fn request(&self) -> HttpRequest {
        let headers = (3..self.ends.len()).step_by(2).map(|i| (self.piece(i).to_string(), self.piece(i + 1).to_string())).collect();
        HttpRequest { method: self.piece(0).to_string(), url: self.piece(1).to_string(), headers, body: Vec::new(), remote: self.piece(2).to_string() }
    }
}

/// How many redirects are followed for a part of a page, as `fetch` has it.
const MOST_HOPS: u8 = 20;

/// Where `to`, a redirect's address, is in the program `req` asked: the path and query; None for
/// another site's, or one that is no address.
fn own_address(req: &HttpRequest, to: &str) -> Option<String> {
    let host = req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("host")).map_or("app", |(_, v)| v.as_str());
    let base = url::Url::parse(&format!("{}://{}{}", if host == "app" { "quillo" } else { "https" }, host, req.url)).ok()?;
    let u = base.join(to).ok()?;
    let same = (u.scheme(), u.host_str(), u.port()) == (base.scheme(), base.host_str(), base.port());
    same.then(|| format!("{}{}{}", u.path(), if u.query().is_some() { "?" } else { "" }, u.query().unwrap_or("")))
}

/// Where the rest of an answer goes that another took the place of.
struct Nowhere;

impl Reply for Nowhere {
    fn head(&mut self, _: u16, _: &[(String, String)]) {}
    fn body(&mut self, _: &[u8]) -> bool {
        false
    }
    fn end(&mut self) {}
}

impl Reply for Carried {
    fn head(&mut self, status: u16, headers: &[(String, String)]) {
        let to = headers.iter().find(|(k, v)| k.eq_ignore_ascii_case("location") && !v.trim().is_empty()).map(|(_, v)| v.trim());
        if let (true, Some(to), 301 | 302 | 303 | 307 | 308) = (self.follows, to, status) {
            self.replaced = true;
            let named = [("x-quillo-redirect".to_string(), status.to_string()), ("x-quillo-location".to_string(), to.to_string()), ("cache-control".to_string(), "no-store".to_string()), ("content-length".to_string(), "0".to_string())];
            self.to.head(200, &named);
            self.to.end();
            return;
        }
        if let (true, Some(to), 301 | 302 | 303 | 307 | 308) = (self.page, to, status) {
            // Not to an address that would run as script in the page that goes on.
            if !crate::builtins::runs_or_carries(to) {
                self.replaced = true;
                let body = goes_on(to);
                let mut shown: Vec<(String, String)> = headers.iter().filter(|(k, _)| !["content-type", "content-length", "transfer-encoding", "content-encoding"].iter().any(|n| k.eq_ignore_ascii_case(n))).cloned().collect();
                shown.push(("content-type".to_string(), "text/html; charset=utf-8".to_string()));
                shown.push(("content-length".to_string(), body.len().to_string()));
                self.to.head(status, &shown);
                self.to.body(body.as_bytes());
                self.to.end();
                return;
            }
        }
        if let (Some(to), 301 | 302 | 303 | 307 | 308) = (to, status) {
            if let Some((p, hops)) = self.next.take() {
                let mut req = self.asked.request();
                if let Some(at) = own_address(&req, to) {
                    self.replaced = true;
                    req.url = at;
                    p.ask(req, std::mem::replace(&mut self.to, Box::new(Nowhere)), hops);
                    return;
                }
            }
        }
        if !(300..400).contains(&status) || to.is_some() {
            self.to.head(status, headers);
            return;
        }
        self.replaced = true;
        let why = format!("{} answered {} with no Location, which an app's page cannot be given: answer whole, or redirect with a Location", self.asked.line(), status);
        eprintln!("quillo: {}", why);
        let shown = if crate::server::SHOW_ERRORS.load(SeqCst) { format!("{}\n", why) } else { "internal error\n".to_string() };
        let mut resp = crate::server::plain_response(500, &shown);
        // Its length, as the other answers made here say theirs (found in review;
        // FEEDBACK111.md, Q-1751; branch after-099).
        resp.headers.push(("content-length".into(), resp.body.len().to_string()));
        self.to.head(resp.status, &resp.headers);
        self.to.body(&resp.body);
        // Ended here: an answer read from a socket stops at the first part not taken.
        self.to.end();
    }

    fn body(&mut self, part: &[u8]) -> bool {
        !self.replaced && self.to.body(part)
    }

    fn end(&mut self) {
        if !self.replaced {
            self.to.end();
        }
    }

    fn as_it_goes(&mut self) {
        self.to.as_it_goes()
    }

    fn waiting(&self) -> usize {
        self.to.waiting()
    }

    fn drain(&mut self, most: usize, within: Option<Duration>) -> bool {
        self.to.drain(most, within)
    }

    fn on_gone(&mut self, then: Box<dyn FnOnce() + Send>) {
        self.to.on_gone(then)
    }
}

/// Whether an `Accept` header names a page first: `text/html`, then the end, a comma, a
/// parameter or a space (`text/html5` is no page's type).
fn page_first(accept: &str) -> bool {
    let v = accept.trim_start();
    v.get(..9).is_some_and(|t| t.eq_ignore_ascii_case("text/html")) && v[9..].chars().next().is_none_or(|c| matches!(c, ',' | ';' | ' ' | '\t'))
}

/// The page that goes on to `to`, a redirect's address, in a web view that follows none: by
/// script, which leaves no entry for itself in the history (Back goes to the page before the
/// form, as after a redirect), and by a refresh where no script runs. The address is written
/// as text in both places, whatever it holds.
fn goes_on(to: &str) -> String {
    let attr = to.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
    let text = serde_json::Value::from(to).to_string().replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026");
    format!("<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0;url={}\"><script>location.replace({})</script>", attr, text)
}

/// A whole answer, for `request_whole` and jobs.
struct Whole {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    done: Option<std::sync::mpsc::Sender<HttpResponse>>,
}

impl Reply for Whole {
    fn head(&mut self, status: u16, headers: &[(String, String)]) {
        self.status = status;
        self.headers = headers.to_vec();
    }

    fn body(&mut self, part: &[u8]) -> bool {
        self.body.extend_from_slice(part);
        true
    }

    fn end(&mut self) {
        if let Some(tx) = self.done.take() {
            let _ = tx.send(HttpResponse { status: self.status, headers: std::mem::take(&mut self.headers), body: std::mem::take(&mut self.body) });
        }
    }
}

/// The reply to a HEAD: its head and its end, and no part of a body. A part tells what makes it
/// that nothing more is wanted, which ends a detached answer at once.
struct Headless {
    to: Box<dyn Reply>,
    headed: bool,
    ended: bool,
}

impl Reply for Headless {
    fn head(&mut self, status: u16, headers: &[(String, String)]) {
        self.headed = true;
        self.to.head(status, headers);
    }

    fn body(&mut self, _part: &[u8]) -> bool {
        false
    }

    fn end(&mut self) {
        if !std::mem::replace(&mut self.ended, true) {
            self.to.end();
        }
    }

    fn on_gone(&mut self, then: Box<dyn FnOnce() + Send>) {
        self.to.on_gone(then)
    }
}

/// What gave up at its first part (`relay`) has still ended the answer. One with no head yet is
/// let go as it is, and its reply says what it says for an answer that never came (a 500): ended
/// here, a whole answer was a status of 0 (found in review; FEEDBACK111.md, Q-1751; branch
/// after-099).
impl Drop for Headless {
    fn drop(&mut self) {
        if self.headed {
            self.end();
        }
    }
}

// ---- an answer taken in parts ---------------------------------------------------------------
//
// Every shell took an answer whole: a `stream` route showed nothing until it ended, one that
// never ends never answered, and a large file was in memory two or three times. A shell takes
// the parts now as the program makes them, and the program waits for a page that is slower
// (FEEDBACK111.md, Q-1751; branch phone-stream).

/// How many bytes of an answer may wait for the page before the program waits too. A part goes
/// in whatever its size, so an answer made whole never waits.
const PARTS_WAITING: usize = 256 << 10;

/// An answer on its way from the program to a page.
#[derive(Default)]
struct Flow {
    now: Mutex<Flowing>,
    /// Something came: the head, a part, the end.
    came: Condvar,
    /// Something was taken, or the page has gone.
    taken: Condvar,
}

#[derive(Default)]
struct Flowing {
    head: Option<(u16, Vec<(String, String)>)>,
    as_it_goes: bool,
    parts: VecDeque<Vec<u8>>,
    /// How much of the first part was taken.
    at: usize,
    /// How many bytes wait in `parts`.
    waiting: usize,
    ended: bool,
    gone: bool,
    then: Option<Box<dyn FnOnce() + Send>>,
}

impl Flow {
    fn now(&self) -> std::sync::MutexGuard<'_, Flowing> {
        self.now.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The answer is over, said once; one that never had a head is an error.
    fn over(&self) {
        let mut f = self.now();
        f.head.get_or_insert_with(|| (500, Vec::new()));
        f.ended = true;
        f.then = None;
        drop(f);
        self.came.notify_all();
    }
}

/// The program's end of a `Flow`.
struct Given(Arc<Flow>);

impl Reply for Given {
    fn head(&mut self, status: u16, headers: &[(String, String)]) {
        self.0.now().head = Some((status, headers.to_vec()));
        self.0.came.notify_all();
    }

    fn body(&mut self, part: &[u8]) -> bool {
        let mut f = self.0.now();
        if f.gone {
            return false;
        }
        if !part.is_empty() {
            f.waiting += part.len();
            f.parts.push_back(part.to_vec());
            drop(f);
            self.0.came.notify_all();
        }
        true
    }

    fn end(&mut self) {
        self.0.over();
    }

    fn as_it_goes(&mut self) {
        self.0.now().as_it_goes = true;
    }

    fn waiting(&self) -> usize {
        self.0.now().waiting
    }

    fn drain(&mut self, most: usize, within: Option<Duration>) -> bool {
        let full = |f: &mut Flowing| !f.gone && f.waiting > most;
        let f = self.0.now();
        let f = match within {
            None => self.0.taken.wait_while(f, full).unwrap_or_else(std::sync::PoisonError::into_inner),
            Some(t) => self.0.taken.wait_timeout_while(f, t, full).unwrap_or_else(std::sync::PoisonError::into_inner).0,
        };
        !f.gone && f.waiting <= most
    }

    fn on_gone(&mut self, then: Box<dyn FnOnce() + Send>) {
        let mut f = self.0.now();
        if f.gone {
            drop(f);
            return then();
        }
        f.then = Some(then);
    }
}

/// An answer dropped before its end (its thread failed) ends here, and its page does not wait
/// for good.
impl Drop for Given {
    fn drop(&mut self) {
        self.0.over();
    }
}

/// An answer as a shell takes it, from any of its threads: the head once there is one, then the
/// parts. Dropping it is leaving it.
pub struct Parts(Arc<Flow>);

impl Parts {
    /// An answer already whole.
    pub fn whole(resp: &HttpResponse) -> Parts {
        let flow = Arc::new(Flow::default());
        send_whole(&mut Given(flow.clone()), resp);
        Parts(flow)
    }

    /// The status and headers, waiting for them; None once the page has left.
    pub fn head(&self) -> Option<(u16, Vec<(String, String)>)> {
        let f = self.0.came.wait_while(self.0.now(), |f| f.head.is_none() && !f.gone).unwrap_or_else(std::sync::PoisonError::into_inner);
        if f.gone { None } else { f.head.clone() }
    }

    /// Whether the answer is made as it goes, with no known length: known once it has a head.
    pub fn as_it_goes(&self) -> bool {
        self.0.now().as_it_goes
    }

    /// The next bytes of the body into `to`, as many as are there, and how many; 0 at the end and
    /// once the page has left. With none there yet, it waits for some, or with no `wait` it
    /// gives None.
    pub fn read(&self, to: &mut [u8], wait: bool) -> Option<usize> {
        let mut f = self.0.now();
        if wait {
            f = self.0.came.wait_while(f, |f| f.parts.is_empty() && !f.ended && !f.gone).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        if f.parts.is_empty() && !f.ended && !f.gone {
            return None;
        }
        let mut n = 0;
        while n < to.len() {
            let at = f.at;
            let Some(part) = f.parts.front() else { break };
            let take = (part.len() - at).min(to.len() - n);
            to[n..n + take].copy_from_slice(&part[at..at + take]);
            n += take;
            if at + take == part.len() {
                f.parts.pop_front();
                f.at = 0;
            } else {
                f.at += take;
            }
        }
        f.waiting -= n;
        drop(f);
        if n > 0 {
            self.0.taken.notify_all();
        }
        Some(n)
    }

    /// The page has left: nothing more is made for it, and whoever waits for a part of it is
    /// told there is none.
    pub fn stop(&self) {
        let mut f = self.0.now();
        f.gone = true;
        f.parts.clear();
        (f.at, f.waiting) = (0, 0);
        let then = f.then.take();
        drop(f);
        self.0.came.notify_all();
        self.0.taken.notify_all();
        if let Some(then) = then {
            then();
        }
    }
}

impl Drop for Parts {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---- the WebSocket, as a page's end of it --------------------------------------------------

/// A frame as a client sends it: masked (RFC 6455 §5.3).
fn client_frame(op: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80 | op];
    match data.len() {
        n if n < 126 => out.push(0x80 | n as u8),
        n if n <= 0xffff => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    let mask: [u8; 4] = fastrand::u32(..).to_be_bytes();
    out.extend_from_slice(&mask);
    out.extend(data.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

/// What the program sends on a connection, after its handshake, as messages to the page.
fn read_frames(mut from: Pipe, mut to_page: Box<dyn FnMut(Frame) -> bool + Send>) {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 16 << 10];
    let mut handshake = true;
    let mut message: Vec<u8> = Vec::new();
    let mut message_op = 0u8;
    loop {
        if handshake {
            if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                buf.drain(..end + 4);
                handshake = false;
            }
        }
        while !handshake && buf.len() >= 2 {
            let (fin, op) = (buf[0] & 0x80 != 0, buf[0] & 0x0f);
            let mut len = (buf[1] & 0x7f) as usize;
            let mut at = 2;
            if len == 126 {
                if buf.len() < 4 {
                    break;
                }
                len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
                at = 4;
            } else if len == 127 {
                if buf.len() < 10 {
                    break;
                }
                len = u64::from_be_bytes(buf[2..10].try_into().unwrap_or([0; 8])) as usize;
                at = 10;
            }
            if buf.len() < at + len {
                break;
            }
            let payload: Vec<u8> = buf[at..at + len].to_vec();
            buf.drain(..at + len);
            match op {
                0x8 => {
                    to_page(Frame::Close);
                    return;
                }
                0x9 => {
                    let _ = from.write_all(&client_frame(0xA, &payload));
                }
                0xA => {}
                _ => {
                    if op != 0 {
                        message_op = op;
                    }
                    message.extend_from_slice(&payload);
                    if fin {
                        let frame = if message_op == 0x1 { Frame::Text(String::from_utf8_lossy(&message).into_owned()) } else { Frame::Binary(std::mem::take(&mut message)) };
                        message.clear();
                        if !to_page(frame) {
                            let _ = from.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                    }
                }
            }
        }
        match from.read(&mut chunk) {
            Ok(0) | Err(_) => {
                to_page(Frame::Close);
                return;
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

// ---- the cookie jar ------------------------------------------------------------------------

/// The program's cookies, for an app of one person: by name, path and domain, as a browser keeps
/// them, where a second path's or a deletion at another path replaced the first (FEEDBACK55.md,
/// Q-714; branch feedback55); each with its value and when it ends.
#[derive(Default)]
pub struct Jar {
    cookies: HashMap<(String, String, String), (String, Option<i64>)>,
}

/// RFC 6265's default-path of a request's path (§5.1.4): its folder, `/` for one at the root.
fn default_path(asked: &str) -> String {
    let path = asked.split(['?', '#']).next().unwrap_or("");
    match path.rfind('/') {
        Some(i) if i > 0 && path.starts_with('/') => path[..i].to_string(),
        _ => "/".to_string(),
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Jar {
    /// The jar kept on disk: a map of records by a name of their own (the cookie's name for one at
    /// `/` of no domain, as jars before were), each with its `name` (else the record's), `value`,
    /// `path`, `domain` and `until`.
    fn read(file: &Path) -> Jar {
        let mut jar = Jar::default();
        // Read as Quillo's own where it is kept in `.quillo` (`statics::open_below`): no link below
        // it, of one name only (FEEDBACK85.md, Q-1340, found by the review of 9da2632; branch
        // feedback82-85).
        let read = match crate::statics::quillo_split(file) {
            Some((root, rel)) => crate::statics::read_below(&root, &rel).ok().and_then(|b| String::from_utf8(b).ok()),
            None => std::fs::read_to_string(file).ok(),
        };
        let Some(text) = read else { return jar };
        let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(&text) else { return jar };
        for (key, c) in m {
            let (Some(v), Some(p)) = (c["value"].as_str(), c["path"].as_str()) else { continue };
            let name = c["name"].as_str().map_or(key, str::to_string);
            let domain = c["domain"].as_str().unwrap_or("").to_string();
            let until = c["until"].as_i64();
            if until.map_or(true, |u| u > now()) {
                jar.cookies.insert((name, p.to_string(), domain), (v.to_string(), until));
            }
        }
        jar
    }

    fn keep(&self, file: Option<&Path>) {
        let Some(file) = file else { return };
        let m: serde_json::Map<String, serde_json::Value> = self
            .cookies
            .iter()
            .map(|((n, p, d), (v, u))| {
                let key = if p == "/" && d.is_empty() { n.clone() } else { format!("{}; Path={}; Domain={}", n, p, d) };
                (key, serde_json::json!({ "name": n, "value": v, "path": p, "domain": d, "until": u }))
            })
            .collect();
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Read by its owner alone, as the session key beside it: it holds the session cookie, and
        // was written with the default mode, readable by every user of the system where the
        // program's folder is shared, or backed up (FEEDBACK131.md, Q-2155, decided 2026-12-18;
        // branch feedback131). Made anew, so a file or a link left there takes nothing.
        let tmp = file.with_extension("tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let written = open.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, serde_json::Value::Object(m).to_string().as_bytes()));
        if written.is_ok() {
            let _ = std::fs::rename(&tmp, file);
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// The `Set-Cookie`s of the answer to a request for `asked`, taken in (and kept, when they
    /// changed). One with no `Path` is for the folder of the path asked for, RFC 6265's
    /// default-path (§5.1.4), where it was kept at `/` (FEEDBACK55.md, Q-714; branch feedback55;
    /// found in review).
    pub fn take_from(&mut self, resp: &HttpResponse, asked: &str, file: Option<&Path>) {
        let mut changed = false;
        for (_, v) in resp.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")) {
            let mut parts = v.split(';');
            let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else { continue };
            let (name, value) = (name.trim().to_string(), value.trim().to_string());
            let mut path = default_path(asked);
            let mut domain = String::new();
            let mut until = None;
            for a in parts {
                let (k, val) = a.split_once('=').map_or((a.trim(), ""), |(k, v)| (k.trim(), v.trim()));
                match k.to_ascii_lowercase().as_str() {
                    "path" if val.starts_with('/') => path = val.to_string(),
                    "domain" => domain = val.trim_start_matches('.').to_ascii_lowercase(),
                    "max-age" => until = val.parse::<i64>().ok().map(|s| now() + s),
                    "expires" if until.is_none() => until = crate::dates::http_seconds(val),
                    _ => {}
                }
            }
            let key = (name, path, domain);
            if until.is_some_and(|u| u <= now()) || value.is_empty() && until.is_some() {
                changed |= self.cookies.remove(&key).is_some();
            } else {
                self.cookies.insert(key, (value, until));
                changed = true;
            }
        }
        if changed {
            self.keep(file);
        }
    }

    /// `Cookie` on a request, for its path: a longer path's first, as browsers send them, so that
    /// `request.cookies` keeps it (FEEDBACK55.md, Q-714 and Q-718; branch feedback55).
    pub fn add_to(&self, req: &mut HttpRequest) {
        let path = req.url.split('?').next().unwrap_or("/");
        let t = now();
        let mut pairs: Vec<(&str, &str, &str)> = self
            .cookies
            .iter()
            .filter(|((_, p, _), (_, u))| u.map_or(true, |u| u > t) && (path == p || path.starts_with(&format!("{}/", p.trim_end_matches('/'))) || p == "/"))
            .map(|((n, p, _), (v, _))| (n.as_str(), p.as_str(), v.as_str()))
            .collect();
        if pairs.is_empty() {
            return;
        }
        pairs.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)).then(a.2.cmp(b.2)));
        let line: Vec<String> = pairs.iter().map(|(n, _, v)| format!("{}={}", n, v)).collect();
        req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("cookie"));
        req.headers.push(("cookie".into(), line.join("; ")));
    }
}

// ---- the bridge: what the page sends that the scheme cannot carry -------------------------

/// The script an app's shell runs before every page: the runtime's way out, over the app's
/// bridge, handed to the runtime when it asks with a `quillo-wire` event (no name on `window`). `__QUILLO_POST__` is the shell's own way to send the native side
/// a string, a function's name (each system has one: `window.ipc.postMessage`, ...), called with
/// the message; the native side answers with `deliver_js`'s event.
/// `__QUILLO_BODIES__` is `"bridge"` where the scheme carries no body (Android), else
/// `"bytes"`, where it carries bytes but not a `Blob` or a `FormData` (WebKit).
pub const SHELL_JS: &str = r#"(() => {
  const post = (m) => { __QUILLO_POST__(JSON.stringify(m)); };
  const bodies = "__QUILLO_BODIES__";
  const waiting = new Map(), sockets = new Map();
  const base = ((typeof crypto !== "undefined" && crypto.getRandomValues ? crypto.getRandomValues(new Uint32Array(1))[0] : Math.floor(Math.random() * 0x100000000)) & 0x7fffffff) * 0x100000;
  let next = base + 1;
  // Which page the window has now, by the part of its numbers no other page's have: what the page
  // before it left open is closed, where that page ended with no `pagehide` (its process ended by
  // the system). Said again by a page shown again as it was (Back). Not by a frame, which is
  // beside its page and not after it (FEEDBACK111.md, Q-1754; branch phone-finish).
  const here = () => { try { if (window.top === window) post({ op: "page", id: base }); } catch (_) {} };
  here();
  window.addEventListener("pageshow", (e) => { if (e.persisted) here(); });
  window.addEventListener("pagehide", () => {
    for (const [id, s] of sockets) {
      if (s.readyState <= 1) { s.readyState = 2; post({ op: "close", id }); }
    }
    sockets.clear();
  });
  const b64 = (buf) => { let s = ""; const u = new Uint8Array(buf); for (let i = 0; i < u.length; i += 0x8000) s += String.fromCharCode.apply(null, u.subarray(i, i + 0x8000)); return btoa(s); };
  const unb64 = (t) => Uint8Array.from(atob(t || ""), (c) => c.charCodeAt(0));
  const ours = (u) => { try { return new URL(u, location.href).origin === location.origin; } catch (_) { return false; } };
  // A body as bytes, and its type: a FormData's multipart, with its boundary.
  const bytes = async (body, headers) => {
    if (body === undefined || body === null) return null;
    const r = new Response(body);
    const t = r.headers.get("content-type");
    if (t && !Object.keys(headers).some((k) => k.toLowerCase() === "content-type")) headers["content-type"] = t;
    return r.arrayBuffer();
  };
  const plain = (h) => { const o = {}; if (h instanceof Headers) h.forEach((v, k) => { o[k] = v; }); else if (Array.isArray(h)) for (const [k, v] of h) o[k] = v; else Object.assign(o, h || {}); return o; };
  const realFetch = window.fetch.bind(window);
  // An answer with the address it came from, and whether a redirect led to it: what `fetch`
  // says of an answer, which one made here (the bridge's, a redirect's end) would not say.
  const from = (r, url, redirected) => {
    if (url) Object.defineProperty(r, "url", { value: url, configurable: true });
    Object.defineProperty(r, "redirected", { value: redirected, configurable: true });
    return r;
  };
  // What a signal that has aborted ends a `fetch` with: its own reason (a `TimeoutError` for
  // `AbortSignal.timeout`, which the runtime's `timeout:` reads), as the web view's `fetch` does.
  const gave = (signal) => signal.reason || new DOMException("aborted", "AbortError");
  // An answer made as it goes, where the web view keeps a small part from a script until 2 KB
  // have come or the end (Android's does): the app's side answers with the head and a key, and each
  // part is asked for by that key as the script reads it, which waits for one to be made. Left
  // when the script cancels it, or its signal aborts (FEEDBACK111.md, Q-1751; branch
  // phone-stream).
  const inParts = (r, signal) => {
    const key = r.headers.get("x-quillo-parts");
    if (!key) return r;
    const at = location.origin + "/_quillo/part/" + key;
    let over = false;
    const stop = () => { over = true; realFetch(at + "?stop").catch(() => {}); };
    const headers = new Headers(r.headers);
    headers.delete("x-quillo-parts");
    const made = (body) => from(new Response(body, { status: r.status, statusText: r.statusText, headers }), r.url, r.redirected);
    if (r.status === 204 || r.status === 205 || r.status === 304) { stop(); return made(null); }
    return made(new ReadableStream({
      start(to) {
        if (!signal) return;
        const left = () => { if (over) return; stop(); to.error(gave(signal)); };
        if (signal.aborted) left(); else signal.addEventListener("abort", left, { once: true });
      },
      async pull(to) {
        const p = await realFetch(at);
        const part = p.status === 200 ? new Uint8Array(await p.arrayBuffer()) : null;
        if (over) return;
        if (part && part.length) to.enqueue(part); else { over = true; to.close(); }
      },
      cancel: stop,
    }, { highWaterMark: 0 }));
  };
  // One request to the program: over the bridge where the scheme carries no body and there is
  // one, else by the scheme. `x-quillo-fetch` asks for a redirect by name (`x-quillo-redirect`,
  // see `Carried`), since no web view gives a script one to follow.
  const once = (url, method, headers, buf, init) => {
    headers = Object.assign({}, headers, { "x-quillo-fetch": "follow" });
    if (buf === null || bodies === "bytes") return realFetch(url, Object.assign({}, init, { method, headers, body: buf === null ? undefined : buf })).then((r) => inParts(r, init.signal));
    const id = next++;
    return new Promise((ok, no) => {
      waiting.set(id, { ok, no, url });
      post({ op: "fetch", id, method, url, headers, body: b64(buf) });
      if (init.signal) init.signal.addEventListener("abort", () => { waiting.delete(id); no(gave(init.signal)); });
    });
  };
  const wire = {
    // `fetch` for the program's own addresses, a redirect followed as a browser follows one
    // (the Fetch standard's rules): at most 20, a 303 as a GET with no body, and so a 301 or
    // 302 after a POST, a 307 or 308 with the method and body kept; `redirect: "manual"` gives
    // a browser's answer to that (`type` "opaqueredirect") and `"error"` fails. The answer says
    // `redirected` and the `url` it ended at. A script was given the 303 itself, or on Android
    // the page the shell writes for a redirect (FEEDBACK123.md, Q-1992; branch feedback123-130).
    async fetch(u, init) {
      init = init || {};
      if (typeof Request !== "undefined" && u instanceof Request) {
        if (!ours(u.url)) return realFetch(u, init);
        // A Request is read apart, with what `init` changes of it, so that it goes the same way.
        const q = new Request(u, init);
        const none = q.method === "GET" || q.method === "HEAD";
        init = Object.assign({}, init, { method: q.method, headers: q.headers, redirect: q.redirect, signal: q.signal, body: none ? undefined : await q.arrayBuffer() });
        u = q.url;
      }
      let url;
      try { url = new URL(u, document.baseURI || location.href).href; } catch (_) { return realFetch(u, init); }
      if (!ours(url)) return realFetch(u, init);
      let method = (init.method || "GET").toUpperCase();
      const headers = plain(init.headers);
      let buf = init.body === undefined || init.body === null ? null : await bytes(init.body, headers);
      const mode = init.redirect || "follow";
      for (let hops = 0; ; hops++) {
        if (init.signal && init.signal.aborted) throw gave(init.signal);
        const r = await once(url, method, headers, buf, init);
        const status = +(r.headers.get("x-quillo-redirect") || 0);
        if (!status) return hops ? from(r, r.url ? "" : url, true) : r;
        const to = r.headers.get("x-quillo-location") || "";
        // What a browser gives a script that asked not to follow: an answer that says only that
        // it is a redirect (status 0, no headers), which the runtime's `redirects: 0` reads.
        if (mode === "manual") return from(Object.defineProperty(Response.error(), "type", { value: "opaqueredirect", configurable: true }), url, false);
        if (mode === "error") throw new TypeError("fetch: " + url + " answered with a redirect, and `redirect` is \"error\"");
        if (hops >= 20) throw new TypeError("fetch: more than 20 redirects, the last from " + url);
        try { url = new URL(to, url).href; } catch (_) { throw new TypeError("fetch: a redirect to " + to + ", which is no address"); }
        if (status === 303 ? method !== "GET" && method !== "HEAD" : status < 303 && method === "POST") {
          method = "GET";
          buf = null;
          for (const k of Object.keys(headers)) if (/^content-(type|length|encoding|language|location)$/i.test(k)) delete headers[k];
        }
        // On to another site: the web view's own `fetch` from here, which follows the rest;
        // without what the script said of who it is, which is for the program alone.
        if (!ours(url)) for (const k of Object.keys(headers)) if (/^authorization$/i.test(k)) delete headers[k];
        if (!ours(url)) return from(await realFetch(url, Object.assign({}, init, { method, headers, body: buf === null ? undefined : buf })), "", true);
      }
    },
    socket(path) {
      const id = next++;
      const s = { readyState: 0, binaryType: "blob", onopen: null, onmessage: null, onclose: null, onerror: null,
        send(d) { if (s.readyState !== 1) return; if (typeof d === "string") post({ op: "send", id, text: d }); else post({ op: "send", id, bin: b64(d instanceof ArrayBuffer ? d : d.buffer) }); },
        close() { if (s.readyState > 1) return; s.readyState = 2; post({ op: "close", id }); },
        addEventListener(k, f) { const o = s["on" + k]; s["on" + k] = (e) => { if (o) o(e); f(e); }; } };
      sockets.set(id, s);
      post({ op: "open", id, url: new URL(path, location.href).href });
      return s;
    },
    receive(m) {
      if (typeof m === "string") m = JSON.parse(m);
      if (m.op === "answer") {
        const w = waiting.get(m.id); if (!w) return; waiting.delete(m.id);
        w.ok(from(new Response(m.status === 204 || m.status === 304 ? null : unb64(m.body), { status: m.status, headers: m.headers }), w.url, false));
      } else if (m.op === "failed") {
        const w = waiting.get(m.id); if (w) { waiting.delete(m.id); w.no(new TypeError(m.error)); }
        const s = sockets.get(m.id); if (s) { sockets.delete(m.id); s.readyState = 3; if (s.onerror) s.onerror({}); if (s.onclose) s.onclose({ code: 1006 }); }
      } else if (m.op === "opened") {
        const s = sockets.get(m.id); if (s) { s.readyState = 1; if (s.onopen) s.onopen({}); }
      } else if (m.op === "frame") {
        const s = sockets.get(m.id); if (!s || !s.onmessage) return;
        const data = m.text !== undefined ? m.text : (s.binaryType === "arraybuffer" ? unb64(m.bin).buffer : new Blob([unb64(m.bin)]));
        s.onmessage({ data });
      } else if (m.op === "closed") {
        const s = sockets.get(m.id); if (s) { sockets.delete(m.id); s.readyState = 3; if (s.onclose) s.onclose({ code: 1000 }); }
      } else if (m.op === "posted") {
        // Only to the web or the app's own pages (FEEDBACK55.md, Q-719; branch feedback55).
        const goes = (u) => { try { const p = new URL(u, location.href).protocol; return p === "http:" || p === "https:" || p === location.protocol; } catch (_) { return false; } };
        if (m.location && goes(m.location)) location.href = m.location;
        // The address says where the form was, for an answer no longer kept to send the page
        // back to; a form sent from a kept answer (a form shown again with its problem) hands
        // on the address it was given (FEEDBACK123.md, Q-1990; branch feedback123-130).
        else if (m.page) {
          const kept = location.pathname.startsWith("/_quillo/posted/");
          const from = kept ? new URLSearchParams(location.search).get("from") || "/" : location.pathname + location.search;
          location.href = "/_quillo/posted/" + m.page + "?from=" + encodeURIComponent(from);
        }
      }
    },
  };
  // No name on `window`: the runtime asks for the wire with an event, and the app's native side
  // answers with one.
  document.addEventListener("quillo-wire", (e) => { if (typeof e.detail === "function") e.detail(wire); });
  document.addEventListener("quillo-wire-receive", (e) => wire.receive(e.detail));
  // The page's own scripts' `fetch` goes the same way: where the scheme carries no body
  // (Android) its bodies would arrive empty, and in every app a redirect would not be followed
  // (FEEDBACK123.md, Q-1992; branch feedback123-130). This and `EventSource` below are all it changes on `window`.
  window.fetch = (u, init) => wire.fetch(u, init);
  // And its `EventSource`, for the program's own addresses, where the web view would keep the
  // events from it until the answer ended (`inParts`): the same made of `fetch`, as the HTML
  // standard has it: an answer that ends is asked for again, after the stream's `retry` or 3 s,
  // with the last event's id; one that is no event stream closes it (FEEDBACK111.md, Q-1751;
  // branch phone-stream).
  if (bodies === "bridge" && typeof EventSource === "function") {
    const Real = EventSource;
    class Events extends EventTarget {
      constructor(u, init) {
        super();
        const at = new URL(u, document.baseURI || location.href).href;
        if (!ours(at)) return new Real(u, init);
        let state = 0, retry = 3000, last = "", gone = new AbortController(), timer = 0;
        const say = (e) => { const f = this["on" + e.type]; this.dispatchEvent(e); if (typeof f === "function") f.call(this, e); };
        const read = async () => {
          const headers = { accept: "text/event-stream" };
          if (last) headers["last-event-id"] = last;
          const r = await wire.fetch(at, { headers, cache: "no-store", signal: gone.signal });
          if (r.status !== 200 || !/^text\/event-stream *(;|$)/i.test(r.headers.get("content-type") || "")) {
            if (r.body) r.body.cancel().catch(() => {});
            state = 2;
            return;
          }
          state = 1;
          say(new Event("open"));
          const from = r.body.getReader(), text = new TextDecoder();
          let rest = "", data = [], type = "", id = last;
          for (;;) {
            const { done, value } = await from.read();
            if (done || state === 2) return;
            rest += text.decode(value, { stream: true });
            // Whole lines, each ended by a CR LF, an LF or a CR: one CR at the end may be half
            // of the first, and waits for what follows.
            for (let m; (m = /\r\n|\n|\r(?!$)/.exec(rest)); ) {
              const line = rest.slice(0, m.index);
              rest = rest.slice(m.index + m[0].length);
              if (line === "") {
                last = id;
                if (data.length) say(new MessageEvent(type || "message", { data: data.join("\n"), origin: location.origin, lastEventId: last }));
                data = []; type = "";
                if (state === 2) return;
                continue;
              }
              const i = line.indexOf(":");
              if (i === 0) continue;
              const name = i < 0 ? line : line.slice(0, i), value = i < 0 ? "" : line.slice(i + 1).replace(/^ /, "");
              if (name === "data") data.push(value);
              else if (name === "event") type = value;
              else if (name === "id") { if (!value.includes("\0")) id = value; }
              else if (name === "retry" && /^\d+$/.test(value)) retry = +value;
            }
          }
        };
        const run = () => read().catch(() => {}).then(() => {
          if (gone.signal.aborted) return;
          if (state !== 2) { state = 0; timer = setTimeout(run, retry); }
          say(new Event("error"));
        });
        this.onopen = this.onmessage = this.onerror = null;
        Object.defineProperties(this, { url: { value: at }, withCredentials: { value: !!(init && init.withCredentials) }, readyState: { get: () => state } });
        this.close = () => { state = 2; clearTimeout(timer); gone.abort(); };
        run();
      }
    }
    for (const [k, v] of [["CONNECTING", 0], ["OPEN", 1], ["CLOSED", 2]]) { Events[k] = v; Events.prototype[k] = v; }
    window.EventSource = Events;
  }
  // A form the scheme cannot carry (every post on Android, one with a file on WebKit): sent
  // through the bridge, its answer kept for the page to go to, as after a post and redirect.
  // Last, once the page's own handlers have run: a form whose `@submit` prevented it was sent
  // all the same, as this listened on the document's way down, before them, where nothing is
  // prevented yet (FEEDBACK111.md, Q-1753; branch phone-finish). A handler that stops the event
  // on its way, at the form or above it, keeps it from the window, but not the form from being
  // sent: it is read again at each element on the way, after the handlers of that element (put
  // there again for each submit, so as to be last).
  const stopped = (e) => { if (e.cancelBubble) sendForm(e); };
  window.addEventListener("submit", (e) => {
    for (const n of e.composedPath()) if (n !== window) { n.removeEventListener("submit", stopped); n.addEventListener("submit", stopped); }
  }, true);
  window.addEventListener("submit", (e) => sendForm(e));
  const sendForm = (e) => {
    const f = e.target;
    if (e.defaultPrevented || !(f instanceof HTMLFormElement)) return;
    // Where it goes, how and in what form are read by attribute, the submit button's own first
    // (`formaction`, `formmethod`, `formenctype`), as a browser sends a form and as the runtime
    // reads one: `f.action` is the field of a form that has one named `action`, and so are
    // `f.method` and `f.enctype`, so such a form was posted to `/[object HTMLInputElement]` or
    // with no fields, and a button's `formaction` was never read
    // (FEEDBACK123.md, Q-1993; branch feedback123-130).
    const by = e.submitter || null;
    const said = (own, forms) => (by && by.hasAttribute(own) ? by.getAttribute(own) : f.getAttribute(forms)) || "";
    if (said("formmethod", "method").toLowerCase() !== "post") return;
    let action;
    try { action = new URL(said("formaction", "action") || location.href, document.baseURI || location.href).href; } catch (_) { return; }
    if (!ours(action)) return;
    const file = !!f.querySelector("input[type=file]");
    if (bodies === "bytes" && !file) return;
    e.preventDefault();
    const fd = new FormData(f, by || undefined);
    const plainForm = said("formenctype", "enctype").toLowerCase() !== "multipart/form-data";
    const body = plainForm ? new URLSearchParams(fd) : fd;
    const headers = {};
    bytes(body, headers).then((buf) => post({ op: "post", id: next++, method: "POST", url: action, headers, body: b64(buf) }));
  };
})();"#;

/// What the page sent through the bridge (`SHELL_JS`'s messages, JSON), carried out; what goes
/// back to the page goes to `to_page` as JSON, for the shell to hand the page with `deliver_js`.
pub fn bridge_message(p: &Program, message: &str, to_page: Arc<dyn Fn(String) + Send + Sync>) {
    let Ok(m) = serde_json::from_str::<serde_json::Value>(message) else { return };
    let id = m["id"].as_u64().unwrap_or(0);
    let headers = |m: &serde_json::Value| -> Vec<(String, String)> {
        m["headers"].as_object().map(|o| o.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default()
    };
    let body = |m: &serde_json::Value| m["body"].as_str().and_then(|b| b64_decode(b)).unwrap_or_default();
    match m["op"].as_str().unwrap_or("") {
        "fetch" | "post" => {
            let mut hs = headers(&m);
            hs.retain(|(k, _)| k != "origin");
            hs.push(("origin".into(), origin_of(m["url"].as_str().unwrap_or(""))));
            let req = request_of(m["method"].as_str().unwrap_or("POST"), m["url"].as_str().unwrap_or("/"), hs, body(&m));
            let (p, posting) = (p.clone(), m["op"] == "post");
            std::thread::spawn(move || {
                if posting {
                    let (page, resp) = p.post(req);
                    // Not one that runs code or carries a page, which the page would go to
                    // (FEEDBACK55.md, Q-719; branch feedback55; found in review).
                    let location = resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v.clone()).filter(|l| !crate::builtins::runs_or_carries(l));
                    to_page(serde_json::json!({ "op": "posted", "id": id, "page": page, "location": location }).to_string());
                    return;
                }
                let r = p.request_whole(req);
                let hs: serde_json::Map<String, serde_json::Value> = r.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie")).map(|(k, v)| (k.clone(), v.clone().into())).collect();
                to_page(serde_json::json!({ "op": "answer", "id": id, "status": r.status, "headers": hs, "body": crate::crypto_b64(&r.body) }).to_string());
            });
        }
        "open" => {
            let url = m["url"].as_str().unwrap_or("/").to_string();
            let (p, page) = (p.clone(), to_page.clone());
            std::thread::spawn(move || {
                let tag = BRIDGED_TAG.fetch_add(1, SeqCst);
                let req = request_of("GET", &url, vec![("origin".into(), origin_of(&url))], Vec::new());
                let out = page.clone();
                let give = move |f: Frame| {
                    let is_close = matches!(f, Frame::Close);
                    if is_close {
                        let mut map = BRIDGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        if map.get(&id).is_some_and(|e| e.tag == tag) {
                            map.remove(&id);
                        }
                    }
                    let msg = match f {
                        Frame::Text(t) => serde_json::json!({ "op": "frame", "id": id, "text": t }),
                        Frame::Binary(b) => serde_json::json!({ "op": "frame", "id": id, "bin": crate::crypto_b64(&b) }),
                        Frame::Close => serde_json::json!({ "op": "closed", "id": id }),
                    };
                    out(msg.to_string());
                };
                // What the program says before the page is told the connection is open waits for it, its
                // end too: the thread that reads them was first at times, so a page heard a connection
                // speak that was not open, and one that ended so was kept, with its thread, until the
                // page went (FEEDBACK43.md, Q-2213; branch feedback43-drivers).
                let early = Arc::new(Mutex::new((Some(Vec::new()), give)));
                let frames = early.clone();
                let connected = p.connect(
                    req,
                    Box::new(move |f| {
                        let mut e = frames.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        match &mut *e {
                            (Some(waiting), _) => waiting.push(f),
                            (None, give) => give(f),
                        }
                        true
                    }),
                );
                match connected {
                    Ok(conn) => {
                        let (wtx, wrx) = std::sync::mpsc::sync_channel::<BridgeWrite>(512);
                        let p_tx = p.clone();
                        let _ = std::thread::Builder::new().name("quillo-bridge-tx".into()).spawn(move || {
                            while let Ok(op) = wrx.recv() {
                                match op {
                                    BridgeWrite::Frame(frame) => {
                                        if !p_tx.send(conn, frame) {
                                            break;
                                        }
                                    }
                                    BridgeWrite::Close => {
                                        p_tx.close(conn);
                                        break;
                                    }
                                }
                            }
                        });
                        let entry = BridgedConn { conn, tx: wtx, tag };
                        let prev = {
                            let mut map = BRIDGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            // Its page ended while it was being made (Q-1754).
                            if PAGES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1 == Some(page_of(id)) {
                                Some(entry)
                            } else {
                                map.insert(id, entry)
                            }
                        };
                        if let Some(old) = prev {
                            close_bridged(&p, old);
                        }
                        let mut e = early.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        page(serde_json::json!({ "op": "opened", "id": id }).to_string());
                        for f in e.0.take().into_iter().flatten() {
                            (e.1)(f);
                        }
                    }
                    Err(e) => page(serde_json::json!({ "op": "failed", "id": id, "error": e }).to_string()),
                }
            });
        }
        "send" => {
            let tx = BRIDGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).map(|e| e.tx.clone());
            let Some(tx) = tx else { return };
            let frame = match (m["text"].as_str(), m["bin"].as_str()) {
                (Some(t), _) => Frame::Text(t.to_string()),
                (None, Some(b)) => Frame::Binary(b64_decode(b).unwrap_or_default()),
                _ => return,
            };
            if let Err(std::sync::mpsc::TrySendError::Full(_)) = tx.try_send(BridgeWrite::Frame(frame)) {
                if let Some(removed) = BRIDGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id) {
                    close_bridged(&p, removed);
                }
            }
        }
        "page" => page_is_here(p, id),
        "close" => {
            if let Some(removed) = BRIDGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id) {
                close_bridged(&p, removed);
            }
        }
        _ => {}
    }
}

/// `scheme://host` of the page's URL: the origin its requests come from.
fn origin_of(url: &str) -> String {
    match url.find("://") {
        Some(i) => {
            let rest = &url[i + 3..];
            format!("{}://{}", &url[..i], &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())])
        }
        None => "quillo://app".into(),
    }
}

enum BridgeWrite {
    Frame(Frame),
    Close,
}

struct BridgedConn {
    conn: u64,
    tx: std::sync::mpsc::SyncSender<BridgeWrite>,
    tag: u64,
}

static BRIDGED_TAG: AtomicU64 = AtomicU64::new(1);

/// The page in the window, and the one before it, each by its part of its connections' numbers
/// (`SHELL_JS`'s `base`).
static PAGES: Mutex<(Option<u64>, Option<u64>)> = Mutex::new((None, None));

/// The page a connection's number is of.
fn page_of(id: u64) -> u64 {
    id >> 20
}

/// A page begins in the window: every connection of another is closed, as its page's `pagehide`
/// closes them. One whose process the system ended ran none, so its connections stayed until the
/// app ended, each with two threads, and the program went on counting it in a channel and making
/// live data for it (FEEDBACK111.md, Q-1754; branch phone-finish).
fn page_is_here(p: &Program, id: u64) {
    let page = page_of(id);
    let gone: Vec<BridgedConn> = {
        let mut map = BRIDGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut pages = PAGES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if pages.0 == Some(page) {
            return;
        }
        *pages = (Some(page), pages.0);
        let of_others: Vec<u64> = map.keys().copied().filter(|k| page_of(*k) != page).collect();
        of_others.into_iter().filter_map(|k| map.remove(&k)).collect()
    };
    for c in gone {
        close_bridged(p, c);
    }
}

/// What waits to go to the page, for a shell that takes it a message at a time. Held to so many
/// messages and bytes: one more waits for room on the thread that has it, so a connection whose
/// page takes nothing stops being read, and is ended as any slow reader's is, where the queue grew
/// for as long as the program had something to say (FEEDBACK111.md, Q-1757; branch phone-finish).
#[derive(Default)]
pub struct Outbox {
    waiting: Mutex<(VecDeque<String>, usize)>,
    arrived: Condvar,
    room: Condvar,
}

/// An `Outbox`'s most messages, and bytes; one message larger than that goes alone.
const OUTBOX_MESSAGES: usize = 1024;
const OUTBOX_BYTES: usize = 16 << 20;

impl Outbox {
    pub const fn new() -> Outbox {
        Outbox { waiting: Mutex::new((VecDeque::new(), 0)), arrived: Condvar::new(), room: Condvar::new() }
    }

    /// Puts a message last, once there is room for it.
    pub fn put(&self, message: String) {
        let full = |w: &mut (VecDeque<String>, usize)| !w.0.is_empty() && (w.0.len() >= OUTBOX_MESSAGES || w.1 + message.len() > OUTBOX_BYTES);
        let mut w = self.room.wait_while(self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner), full).unwrap_or_else(std::sync::PoisonError::into_inner);
        w.1 += message.len();
        w.0.push_back(message);
        drop(w);
        self.arrived.notify_one();
    }

    /// The first message, waiting up to `within` for one.
    pub fn take(&self, within: Duration) -> Option<String> {
        let w = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut w = self.arrived.wait_timeout_while(w, within, |w| w.0.is_empty()).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        let m = w.0.pop_front()?;
        w.1 -= m.len();
        drop(w);
        // Each that waits looks for itself: they wait for rooms of different sizes.
        self.room.notify_all();
        Some(m)
    }
}

/// Closes a bridged connection without blocking the caller if its writer queue is full.
fn close_bridged(p: &Program, entry: BridgedConn) {
    if entry.tx.try_send(BridgeWrite::Close).is_err() {
        let p = p.clone();
        std::thread::spawn(move || p.close(entry.conn));
    }
}

/// The page's connection numbers, to the program's.
static BRIDGED: std::sync::LazyLock<Mutex<HashMap<u64, BridgedConn>>> = std::sync::LazyLock::new(Default::default);

/// Standard base64, padded, as `atob` reads it.
fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let url: String = s.trim_end_matches('=').chars().map(|c| match c { '+' => '-', '/' => '_', c => c }).collect();
    crate::crypto::unb64url(&url)
}

/// The script that hands the page a message from the program (JSON), for a shell that runs
/// script in the page: an event, as `SHELL_JS` listens for.
pub fn deliver_js(json: &str) -> String {
    format!("document.dispatchEvent(new CustomEvent(\"quillo-wire-receive\", {{ detail: {} }}))", json)
}

/// The shell script for a system: `post` is its way to send a string, `bodies` "bridge" or
/// "bytes" (see `SHELL_JS`).
pub fn shell_js(post: &str, bodies: &str) -> String {
    SHELL_JS.replace("__QUILLO_POST__", post).replace("__QUILLO_BODIES__", bodies)
}

/// The page a desktop window's program takes messages from: its own, and no other.
///
/// The window handed `bridge_message` whatever reached its message handler, and each message is
/// answered as the program's own page: with the person's cookies, past the cross-site gate. The
/// window goes to no other site, but a page may hold frames, and WebKit gives every frame the
/// handler: what a program shows in an `<iframe sandbox src="/shown">`, to keep it from the page,
/// could ask for any route of the program and post to it (seen in a window on macOS;
/// FEEDBACK111.md, Q-1752, decided by the user 2026-12-25; branch app-doors). iOS and Android are told which frame a message is from
/// (mobile/ios/Quillo/App.swift, `Wire`; Bridge.kt). Here the web view says only an address: the
/// frame's on macOS, the window's on Linux and Windows. So a message must come from an address of
/// the program's, and carry a key, new at each start, that is in the shell's script alone: the
/// script is run in the page and not in its frames (on Windows in those too, whose messages go
/// elsewhere; there it does nothing in another site's).
pub struct PageDoor {
    origin: &'static str,
    key: String,
    refused: AtomicBool,
}

impl PageDoor {
    pub fn new(origin: &'static str) -> Result<PageDoor, String> {
        Ok(PageDoor { origin, key: crate::server::new_secret()?, refused: AtomicBool::new(false) })
    }

    /// The shell's script (see `shell_js`), which sends the key with each message.
    pub fn script(&self, post: &str, bodies: &str) -> String {
        let send = format!("((m) => {}(\"{}\" + m))", post, self.key);
        format!("if (location.protocol + \"//\" + location.host === \"{}\") {}", self.origin, shell_js(&send, bodies))
    }

    /// What was said, if the program's own page said it: `from` is the address the web view gives.
    /// The first that is refused is said on stderr.
    pub fn takes<'a>(&self, from: &str, said: &'a str) -> Option<&'a str> {
        let taken = said.split_at_checked(self.key.len()).filter(|(key, _)| is_own(from, self.origin) && crate::server::same_secret(key, &self.key)).map(|(_, m)| m);
        if taken.is_none() && !self.refused.swap(true, SeqCst) {
            eprintln!("quillo: a message to the window was not taken: only Quillo's script in the program's own page talks to the program, not a frame in it nor a script of the page's own");
        }
        taken
    }
}

/// Whether `url` is an address of the program's own pages, which are at `origin`.
pub fn is_own(url: &str, origin: &str) -> bool {
    url.strip_prefix(origin).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_pages() {
        for o in ["quillo://app", "https://quillo.localhost"] {
            for (rest, own) in [("", true), ("/", true), ("/notes?x=1", true), ("?x", true), ("#a", true), ("1/", false), (".evil.example/", false), ("@evil.example/", false), (":1/", false), ("\\x", false)] {
                assert_eq!(is_own(&format!("{}{}", o, rest), o), own, "{}{}", o, rest);
            }
            for other in ["", "about:blank", "about:srcdoc", "null", "https://example.com/", "data:text/html,hi", "blob:quillo://app/1", "Quillo://app/"] {
                assert!(!is_own(other, o), "{}", other);
            }
        }
    }

    /// FEEDBACK111.md, Q-1752: a message is the page's when it has the key and an address of the
    /// program's; without either it is no one's, whatever it is made of.
    #[test]
    fn a_window_takes_messages_from_its_page_alone() {
        let d = PageDoor::new("quillo://app").unwrap();
        assert_eq!(d.key.len(), 64);
        assert_ne!(d.key, PageDoor::new("quillo://app").unwrap().key, "new at each start");
        let from = |m: &str| format!("{}{}", d.key, m);
        for m in ["{}", "", "{\"op\":\"fetch\",\"url\":\"/caf\u{e9}\u{5c71}\"}"] {
            assert_eq!(d.takes("quillo://app/notes?x=1", &from(m)), Some(m));
            for other in ["about:blank", "about:srcdoc", "", "https://example.com/", "quillo://app.evil/"] {
                assert_eq!(d.takes(other, &from(m)), None, "{}", other);
            }
            assert_eq!(d.takes("quillo://app/", m), None, "no key");
        }
        let short = &d.key[..63];
        for said in [short.to_string(), format!("{}{{}}", short), format!(" {}", from("{}")), from("{}").to_uppercase(), format!("{}\u{e9}{{}}", short), "\u{5c71}".repeat(30)] {
            assert_eq!(d.takes("quillo://app/", &said), None, "{:?}", said);
        }
        let js = d.script("window.ipc.postMessage", "bytes");
        assert!(js.starts_with("if (location.protocol + \"//\" + location.host === \"quillo://app\") (() => {"), "{}", &js[..120]);
        assert!(js.contains(&format!("const post = (m) => {{ ((m) => window.ipc.postMessage(\"{}\" + m))(JSON.stringify(m)); }};", d.key)));
        assert_eq!(js.matches(&d.key).count(), 1, "in the one function no page is handed");
        assert!(js.contains("const bodies = \"bytes\""));
    }

    /// The reply to a HEAD let go before any head leaves the answer to what it wraps, which says
    /// what it says for an answer that never came (a 500), not a status of 0; after its head it
    /// ends the answer, once, with none of the body (found in review; FEEDBACK111.md, Q-1751;
    /// branch after-099).
    #[cfg(target_vendor = "apple")]
    #[test]
    fn an_answers_pipe_raises_no_sigpipe() {
        use std::io::Write;
        use std::os::fd::AsRawFd;
        let (ours, theirs) = pair().unwrap();
        for s in [&ours, &theirs] {
            let (mut v, mut n): (libc::c_int, libc::socklen_t) = (0, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
            // SAFETY: a valid descriptor, read into a live int of the size given.
            assert_eq!(unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_NOSIGPIPE, (&mut v as *mut libc::c_int).cast(), &mut n) }, 0);
            assert_eq!(v, 1);
        }
        // Writing once the reader is gone is an error.
        drop(theirs);
        let e = (&ours).write_all(&[0u8; 1 << 16]).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn a_head_let_go_is_ended_as_its_answer_would_be() {
        let whole = || {
            let (tx, rx) = std::sync::mpsc::channel();
            (Headless { to: Box::new(Whole { status: 0, headers: Vec::new(), body: Vec::new(), done: Some(tx) }), headed: false, ended: false }, rx)
        };
        let (h, rx) = whole();
        drop(h);
        assert!(rx.recv().is_err(), "nothing sent: `request_whole` answers a 500");
        let (mut h, rx) = whole();
        h.head(200, &[("content-length".into(), "3".into())]);
        assert!(!h.body(b"abc"), "no part is wanted");
        h.end();
        h.end();
        drop(h);
        let r = rx.recv().unwrap();
        assert_eq!((r.status, r.headers.len(), r.body.len()), (200, 1, 0));
        assert!(rx.recv().is_err(), "ended once");
        // In parts: a 500 with no head, and the head given with nothing after it.
        let flow = Arc::new(Flow::default());
        drop(Headless { to: Box::new(Given(flow.clone())), headed: false, ended: false });
        let p = Parts(flow);
        assert_eq!(p.head().map(|h| h.0), Some(500));
        let flow = Arc::new(Flow::default());
        let mut h = Headless { to: Box::new(Given(flow.clone())), headed: false, ended: false };
        h.head(204, &[]);
        assert!(!h.body(b"x"));
        drop(h);
        let p = Parts(flow);
        assert_eq!(p.head().map(|h| h.0), Some(204));
        let mut buf = [0u8; 8];
        assert_eq!(p.read(&mut buf, true), Some(0));
    }

    /// What reads a detached answer ends when its page leaves, also before its head and while
    /// nothing comes, and lets go of the program's end of it (FEEDBACK111.md, Q-1751; branch
    /// phone-stream).
    #[test]
    fn a_page_that_leaves_ends_what_reads_a_quiet_answer() {
        // In a process of its own, as the test of a connection below is.
        const ALONE: &str = "QUILLO_TEST_LEFT_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let name = "embed::tests::a_page_that_leaves_ends_what_reads_a_quiet_answer";
            let o = std::process::Command::new(std::env::current_exe().unwrap()).args([name, "--exact", "--nocapture"]).env(ALONE, "1").output().unwrap();
            let said = String::from_utf8_lossy(&o.stdout);
            assert!(o.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&o.stderr));
            return;
        }
        let root = std::env::temp_dir().join(format!("quillo-embed-relay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("bundle")).unwrap();
        std::fs::write(root.join("bundle/main.qwe"), "route GET / = \"hi\"\n").unwrap();
        let p = Program::open(&root.join("bundle"), &root.join("data"), "", "{}", "mobile").unwrap();
        let begun = ["", "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\n\r\nfirst", "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\nfirst\r\n"];
        for said in begun {
            let (ours, mut theirs) = pair().unwrap();
            theirs.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
            theirs.write_all(said.as_bytes()).unwrap();
            let flow = Arc::new(Flow::default());
            let page = Parts(flow.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            let inner = p.inner.clone();
            std::thread::spawn(move || {
                relay(ours, &mut Given(flow), &inner, "/");
                let _ = tx.send(());
            });
            if !said.is_empty() {
                let mut buf = [0u8; 16];
                assert_eq!((page.head().unwrap().0, page.read(&mut buf, true)), (200, Some(5)));
            }
            assert!(rx.recv_timeout(Duration::from_millis(50)).is_err(), "it waits for more");
            page.stop();
            rx.recv_timeout(Duration::from_secs(30)).expect("it ends with its page");
            assert_eq!(theirs.read(&mut [0u8; 8]).unwrap(), 0, "the program's end hears of it");
        }
        // Told to one that is gone already, it is done at once.
        let flow = Arc::new(Flow::default());
        Parts(flow.clone()).stop();
        let (tx, rx) = std::sync::mpsc::channel();
        Given(flow).on_gone(Box::new(move || tx.send(()).unwrap()));
        rx.try_recv().unwrap();
        p.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn page(text: &str) -> HttpResponse {
        crate::server::plain_response(422, text)
    }

    fn body(r: Option<HttpResponse>) -> Option<String> {
        r.map(|r| String::from_utf8(r.body).unwrap())
    }

    /// A connection opens before it says anything or ends, as a WebSocket does, whichever thread is
    /// first: the one that says it is open is held here until the program has spoken, and for the
    /// second connection until it has ended too (FEEDBACK43.md, Q-2213; branch feedback43-drivers;
    /// found by tests/feedback92.rs on CI).
    #[test]
    fn a_connection_is_opened_before_it_speaks_or_ends() {
        // In a process of its own: the bridge's list is the process's, and a program opened in an app
        // sets the process's session key, which the tests of src/mobile.rs make for themselves.
        const ALONE: &str = "QUILLO_TEST_OPENED_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let name = "embed::tests::a_connection_is_opened_before_it_speaks_or_ends";
            let o = std::process::Command::new(std::env::current_exe().unwrap()).args([name, "--exact", "--nocapture"]).env(ALONE, "1").output().unwrap();
            let said = String::from_utf8_lossy(&o.stdout);
            assert!(o.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&o.stderr));
            return;
        }
        let d = std::env::temp_dir().join(format!("quillo-embed-opened-{}", std::process::id()));
        std::fs::create_dir_all(d.join("bundle")).unwrap();
        std::fs::write(d.join("bundle/main.qwe"), "route GET / = \"hi\"\n").unwrap();
        let p = Program::open(&d.join("bundle"), &d.join("data"), "", "{}", "mobile").unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<serde_json::Value>();
        let to: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |m| tx.send(serde_json::from_str(&m).unwrap()).unwrap_or(()));
        let (wait, quiet) = (Duration::from_secs(30), Duration::from_millis(300));
        let conns = || p.inner.conns.lock().unwrap().len();
        for (id, ends) in [(9_000_001u64, false), (9_000_002, true)] {
            let held = BRIDGED.lock().unwrap();
            // `tk=1`: the server speaks as the connection opens.
            bridge_message(&p, &serde_json::json!({ "op": "open", "id": id, "url": "quillo://app/_quillo/live?since=0&tk=1&t=notes" }).to_string(), to.clone());
            let by = std::time::Instant::now() + wait;
            while conns() == 0 {
                assert!(std::time::Instant::now() < by, "never connected");
                std::thread::sleep(Duration::from_millis(2));
            }
            if ends {
                std::thread::sleep(quiet);
                for (_, s) in p.inner.conns.lock().unwrap().iter() {
                    s.shutdown(std::net::Shutdown::Both).unwrap();
                }
                while conns() != 0 && std::time::Instant::now() < by {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            let early = rx.recv_timeout(quiet).ok();
            drop(held);
            assert_eq!(early, None, "said before it was opened");
            let ops: Vec<String> = (0..if ends { 3 } else { 2 })
                .map(|_| rx.recv_timeout(wait).unwrap())
                .inspect(|m| assert_eq!(m["id"], id))
                .map(|m| m["op"].as_str().unwrap().to_string())
                .collect();
            assert_eq!(ops, if ends { vec!["opened", "frame", "closed"] } else { vec!["opened", "frame"] });
            assert_eq!(BRIDGED.lock().unwrap().contains_key(&id), !ends, "one that ended is forgotten");
            if !ends {
                bridge_message(&p, &serde_json::json!({ "op": "close", "id": id }).to_string(), to.clone());
                assert_eq!(rx.recv_timeout(wait).unwrap()["op"], "closed");
                while conns() != 0 {
                    assert!(std::time::Instant::now() < by, "never left");
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
        p.stop();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// FEEDBACK123.md, Q-1990: an answer is shown as often as it is asked for, not once.
    /// What is kept beside an answer is the request again, without its body; without its headers
    /// where it is not asked again (FEEDBACK111.md, Q-1755; branch phone-finish).
    #[test]
    fn what_was_asked_is_the_request_again() {
        let headers = [("accept", "image/*"), ("x-none", ""), ("", "no name"), ("x-é", "ünï 山\n:")].map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
        for headers in [headers, vec![]] {
            let mut req = request_of("get", "quillo://app/pic/山?a=1&b=é", headers, b"left out".to_vec());
            req.remote = String::new();
            let kept = Asked::of(&req, true);
            assert_eq!(kept.line(), "GET /pic/山", "no query in the log");
            let again = kept.request();
            assert_eq!((again.method, again.url, again.remote, again.body), (req.method.clone(), req.url.clone(), req.remote.clone(), vec![]));
            assert_eq!(again.headers, req.headers);
            let bare = Asked::of(&req, false);
            assert_eq!((bare.line(), bare.request().headers), ("GET /pic/山".to_string(), vec![]));
        }
    }

    /// What is left of an answer another took the place of goes nowhere, and its sender is told to
    /// stop (FEEDBACK111.md, Q-1755; branch phone-finish).
    #[test]
    fn the_rest_of_a_replaced_answer_is_not_taken() {
        let mut to: Box<dyn Reply> = Box::new(Nowhere);
        to.head(200, &[("content-type".to_string(), "text/plain".to_string())]);
        assert!(!to.body(b"more"));
        to.end();
    }

    #[test]
    fn q1990_a_kept_answer_is_shown_again_and_again() {
        let mut p = Posted::default();
        assert_eq!(body(p.shown("a", 0)), None, "nothing kept yet");
        p.keep("a".into(), page("first"), 100);
        for _ in 0..5 {
            assert_eq!(body(p.shown("a", 100)).as_deref(), Some("first"));
        }
        assert_eq!(body(p.shown("b", 100)), None, "another id is not this one");
        assert_eq!(body(p.shown("", 100)), None);
        assert_eq!(p.shown("a", 100).unwrap().status, 422, "as it was, its status too");
    }

    /// The last sixteen: the sixteenth leaves the first where it is, the seventeenth drops it,
    /// oldest first.
    #[test]
    fn q1990_the_last_sixteen_are_kept_oldest_dropped_first() {
        let mut p = Posted::default();
        for i in 0..POSTED_KEPT - 1 {
            p.keep(format!("id{}", i), page(&format!("page {}", i)), 100);
        }
        assert_eq!(p.0.len(), 15);
        p.keep("id15".into(), page("page 15"), 100);
        assert_eq!(p.0.len(), 16);
        assert_eq!(body(p.shown("id0", 100)).as_deref(), Some("page 0"), "sixteen: all kept");
        p.keep("id16".into(), page("page 16"), 100);
        assert_eq!(p.0.len(), 16);
        assert_eq!(body(p.shown("id0", 100)), None, "seventeen: the oldest went");
        assert_eq!(body(p.shown("id1", 100)).as_deref(), Some("page 1"));
        assert_eq!(body(p.shown("id16", 100)).as_deref(), Some("page 16"));
        // Showing one does not make it newer: the next still drops the oldest.
        p.keep("id17".into(), page("page 17"), 100);
        assert_eq!(body(p.shown("id1", 100)), None);
        assert_eq!(body(p.shown("id2", 100)).as_deref(), Some("page 2"));
    }

    /// For an hour: a second before it, shown; at the hour and after, gone, and not kept in
    /// memory either.
    #[test]
    fn q1990_an_answer_is_kept_for_an_hour() {
        let mut p = Posted::default();
        p.keep("old".into(), page("old"), 1_000);
        p.keep("new".into(), page("new"), 1_000 + 1_800);
        assert_eq!(body(p.shown("old", 1_000 + POSTED_FOR - 1)).as_deref(), Some("old"));
        assert_eq!(body(p.shown("old", 1_000 + POSTED_FOR)), None, "at the hour");
        assert_eq!(p.0.len(), 1, "and dropped");
        assert_eq!(body(p.shown("new", 1_000 + POSTED_FOR + 1)).as_deref(), Some("new"));
        // A new one drops what is past its hour too, however few are kept.
        p.keep("newer".into(), page("newer"), 1_000 + 1_800 + POSTED_FOR);
        assert_eq!(p.0.iter().map(|(id, _, _)| id.as_str()).collect::<Vec<_>>(), ["newer"]);
        // A clock set back keeps what it has (it is not older than an hour).
        assert_eq!(body(p.shown("newer", 0)).as_deref(), Some("newer"));
    }

    fn sent_to(query: &str) -> String {
        let r = posted_gone(query);
        assert_eq!(r.status, 303);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        r.header("location").unwrap().to_string()
    }

    /// One that is gone sends the page to the form it came from, as `SHELL_JS` wrote it in the
    /// address (`encodeURIComponent` of the page's path and query).
    #[test]
    fn q1990_a_missing_answer_sends_the_page_to_the_form() {
        assert_eq!(sent_to("from=%2Fadd"), "/add");
        assert_eq!(sent_to("from=%2Fa%2F1%2Fedit%3Fday%3D2026-12-13%26n%3D2"), "/a/1/edit?day=2026-12-13&n=2");
        // A path with other letters is a page's address as the page has it: percent-encoded.
        assert_eq!(sent_to("from=%2Fcaf%25C3%25A9%3Fq%3Da%2520b%2Bc"), "/caf%C3%A9?q=a%20b+c");
        assert_eq!(sent_to("x=1&from=%2Fadd&y=2"), "/add");
        assert_eq!(sent_to("from=%2F"), "/");
        // None named, or an address written before the app had this: the first page.
        for none in ["", "from=", "from", "x=1", "froms=%2Fadd"] {
            assert_eq!(sent_to(none), "/", "{:?}", none);
        }
    }

    /// Nowhere but a page of the program's own: another site however it is written, a script,
    /// a kept answer's own address, and anything that is not a page's address go to the first
    /// page.
    #[test]
    fn q1990_a_missing_answer_sends_the_page_nowhere_else() {
        for hostile in [
            "from=%2F%2Fevil.example%2Fx",
            "from=%2F%5Cevil.example",
            "from=%2Fa%5Cb",
            "from=https%3A%2F%2Fevil.example%2F",
            "from=javascript%3Aalert(1)",
            "from=data%3Atext%2Fhtml%2Chi",
            "from=add",
            "from=%2F_quillo%2Fposted%2Fabc",
            "from=%2F_quillo%2Fposted%2Fabc%3Ffrom%3D%252Fadd",
            "from=%2Fa%0D%0Aset-cookie%3A%20x%3D1",
            "from=%2Fa%09b",
            "from=%2Fa%20b",
            "from=%2Fa%00",
            "from=%2Fcaf%C3%A9",
            "from=%2F%7F",
            "from=%20%2Fadd",
        ] {
            assert_eq!(sent_to(hostile), "/", "{}", hostile);
        }
        assert!(own_page("/~a!$&'()*+,;=:@-._%7E"), "what a path may hold");
        assert!(!own_page(""));
    }
    /// What a redirect handed to `Carried` becomes, read whole.
    fn carried(page: bool, follows: bool, status: u16, headers: &[(&str, &str)], body: &str) -> HttpResponse {
        let (tx, rx) = std::sync::mpsc::channel();
        let whole = Whole { status: 0, headers: Vec::new(), body: Vec::new(), done: Some(tx) };
        let mut c = Carried { to: Box::new(whole), replaced: false, follows, page, next: None, asked: Asked::of(&request_of("GET", "/x?a=1", vec![], vec![]), false) };
        let headers: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        c.head(status, &headers);
        c.body(body.as_bytes());
        c.end();
        rx.recv().unwrap()
    }

    /// FEEDBACK126.md, Q-2052: the page that goes on is not written for an address that would
    /// run as script in it. `redirect`, `respond` and `site_headers` refuse such a `location`
    /// themselves (FEEDBACK55.md, Q-719), so no program's answer says one: this is the answer
    /// of anything else that reaches here, held to the same rule.
    #[test]
    fn q2052_no_page_goes_on_to_an_address_that_runs_as_script() {
        for to in ["javascript:alert(1)", " JaVaScRiPt:alert(1)", "java\tscript:alert(1)", "data:text/html,<script>alert(1)</script>", "vbscript:x"] {
            let r = carried(true, false, 302, &[("location", to), ("content-type", "text/plain")], "moved");
            assert_eq!((r.status, String::from_utf8(r.body).unwrap().as_str()), (302, "moved"), "{:?}", to);
            assert_eq!(r.headers, vec![("location".to_string(), to.to_string()), ("content-type".to_string(), "text/plain".to_string())], "{:?}", to);
        }
        // One that does not is gone on to, in any case of the header's name.
        let r = carried(true, false, 302, &[("Location", "/javascript:x"), ("Content-Type", "text/plain"), ("Content-Length", "5"), ("x-kept", "1")], "moved");
        assert_eq!(String::from_utf8(r.body.clone()).unwrap(), goes_on("/javascript:x"));
        assert_eq!(r.headers, vec![
            ("Location".to_string(), "/javascript:x".to_string()),
            ("x-kept".to_string(), "1".to_string()),
            ("content-type".to_string(), "text/html; charset=utf-8".to_string()),
            ("content-length".to_string(), r.body.len().to_string()),
        ]);
        // Not asked for as a page: as it was. Asked by the shell's script: named, not a page.
        let r = carried(false, false, 302, &[("location", "/there")], "moved");
        assert_eq!((r.status, String::from_utf8(r.body).unwrap().as_str()), (302, "moved"));
        let r = carried(true, true, 302, &[("location", "/there")], "moved");
        assert_eq!((r.status, r.body.len()), (200, 0));
    }

    /// The page itself: the address as an attribute's text and as a script's text.
    #[test]
    fn q2052_the_page_that_goes_on_holds_the_address_as_text() {
        let esc = |c: &str| format!("{}u00{}", '\\', c);
        assert_eq!(goes_on("/"), "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0;url=/\"><script>location.replace(\"/\")</script>");
        let page = goes_on("/a?b=\"1\"&c=<d>&e='f'");
        assert!(page.contains("content=\"0;url=/a?b=&quot;1&quot;&amp;c=&lt;d&gt;&amp;e='f'\">"), "{}", page);
        assert!(page.contains(&format!("location.replace(\"/a?b={b}\"1{b}\"{amp}c={lt}d{gt}{amp}e='f'\")", b = '\\', amp = esc("26"), lt = esc("3c"), gt = esc("3e"))), "{}", page);
        // What would end a line or a string in a script: JSON's escapes.
        let page = goes_on("/a\nb\u{2028}c\\d");
        let script = page.split("<script>").nth(1).unwrap();
        assert!(!script.contains('\n') && script.contains("/a\\nb"), "{}", page);
        assert!(page.contains("c\\\\d"), "{}", page);
        assert_eq!(goes_on("").matches("location.replace(\"\")").count(), 1, "an empty address is an empty text");
        // Unicode stays as it is.
        assert!(goes_on("/caf\u{e9}/\u{5c71}").contains("location.replace(\"/caf\u{e9}/\u{5c71}\")"));
    }

    /// What says a page is asked for: `text/html` first in `Accept`.
    #[test]
    fn q2052_a_page_is_asked_for_when_accept_names_one_first() {
        for yes in ["text/html", "TEXT/HTML", " text/html", "text/html,application/xhtml+xml,*/*;q=0.8", "text/html;q=0.9", "text/html ", "text/html\t, */*"] {
            assert!(page_first(yes), "{:?}", yes);
        }
        for no in ["", " ", "text/htm", "text/html5", "text/html+xml", "text/html/", "text/html\u{e9}", "*/*", "*/*, text/html", "application/xhtml+xml", "image/png", "text", "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", "text/htm\u{e9}"] {
            assert!(!page_first(no), "{:?}", no);
        }
    }
}

#[cfg(all(test, unix))]
mod jar_mode_tests {
    use super::Jar;
    use std::os::unix::fs::PermissionsExt;

    fn mode(p: &std::path::Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    // FEEDBACK131.md, Q-2155: the jar is its owner's alone, written anew each time, and one left
    // readable by others is made so too; a file or a link where the jar is made takes nothing.
    #[test]
    fn the_jar_is_written_for_its_owner_alone() {
        let d = std::env::temp_dir().join(format!("quillo-jar-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".quillo")).unwrap();
        let file = d.join(".quillo").join("cookies.json");
        let mut jar = Jar::default();
        jar.cookies.insert(("s".into(), "/".into(), String::new()), ("v".into(), None));
        jar.keep(Some(&file));
        assert_eq!(mode(&file), 0o600);
        assert!(Jar::read(&file).cookies.len() == 1);
        // A link where the jar is made, to a file of someone else's: left as it is.
        let other = d.join("other");
        std::fs::write(&other, "theirs").unwrap();
        std::os::unix::fs::symlink(&other, file.with_extension("tmp")).unwrap();
        jar.keep(Some(&file));
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "theirs");
        assert_eq!(mode(&file), 0o600);
        assert!(!file.with_extension("tmp").exists());
        // One written by an older Quillo: its owner's alone once the program starts.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        super::own_jar(&file);
        assert_eq!(mode(&file), 0o600);
        // Not through a link.
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o644)).unwrap();
        let link = d.join("link.json");
        std::os::unix::fs::symlink(&other, &link).unwrap();
        super::own_jar(&link);
        assert_eq!(mode(&other), 0o644);
        super::own_jar(&d.join("none.json"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
