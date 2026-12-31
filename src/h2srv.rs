//! Native HTTPS/TLS and HTTP/2 (`h2` over ALPN and plain `h2c` prior knowledge) server.

use crate::server::{App, Answer, HttpRequest, HttpResponse, Worker, TRAILER_PREFIX};
use bytes::Bytes;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_rustls::rustls;
use tokio_rustls::TlsAcceptor;

pub(crate) const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// Messages streamed from a Quillo worker coroutine back to an HTTP/2 or HTTP/3 responder task.
pub(crate) enum OutMsg {
    Complete {
        status: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
        trailers: Vec<(String, String)>,
    },
    Head {
        status: u16,
        headers: Vec<(String, String)>,
        end: bool,
    },
    /// First, where another thread makes the answer when it will: a stop waits for it only once it
    /// has begun, not for a page that waits up to 25 s for a change (`/_quillo/live`).
    Waits,
    Data(Bytes),
    Trailers(Vec<(String, String)>),
    Abort,
}

pub(crate) enum DirectResult<S> {
    Complete { stream: S, msg: OutMsg },
    Streamed,
}

/// How much of a streamed answer or a file may be made and wait for its client to take it. With no
/// limit, a client that read nothing had a 400 MB file read into memory whole, and a stream run to
/// its end there (FEEDBACK143.md, Q-2304; branch h2-waits).
const AHEAD: usize = 256 << 10;

/// Counted for a message beside its bytes: many small ones are held to `AHEAD` too.
const MESSAGE: usize = 64;

/// What waits between an answer being made and the task that sends it.
struct Room {
    used: AtomicUsize,
    /// The sending task has ended: its client went away, or takes nothing.
    closed: std::sync::atomic::AtomicBool,
    freed: tokio::sync::Notify,
}

impl Room {
    /// Whether `n` more bytes may wait, with `most` in all: one message of any size may alone.
    fn fits(&self, n: usize, most: usize) -> bool {
        let used = self.used.load(Ordering::Acquire);
        used == 0 || used + n <= most
    }

    fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Waits until `n` more may wait; false once nothing takes them. For the one side that adds.
    async fn wait(&self, n: usize, most: usize) -> bool {
        loop {
            if self.closed() {
                return false;
            }
            if self.fits(n, most) {
                return true;
            }
            self.freed.notified().await;
        }
    }
}

/// An answer's way to the task that sends it, held to `AHEAD`.
pub(crate) struct OutTx {
    tx: mpsc::UnboundedSender<OutMsg>,
    room: Arc<Room>,
}

pub(crate) struct OutRx {
    rx: mpsc::UnboundedReceiver<OutMsg>,
    room: Arc<Room>,
}

fn out_queue() -> (OutTx, OutRx) {
    let (tx, rx) = mpsc::unbounded_channel();
    let room = Arc::new(Room { used: AtomicUsize::new(0), closed: Default::default(), freed: tokio::sync::Notify::new() });
    (OutTx { tx, room: room.clone() }, OutRx { rx, room })
}

impl OutTx {
    /// Counted, whether or not there was room: who sends waits first (`Room::wait`).
    fn send(&self, m: OutMsg) -> bool {
        if let OutMsg::Data(b) = &m {
            self.room.used.fetch_add(b.len() + MESSAGE, Ordering::AcqRel);
        }
        self.tx.send(m).is_ok()
    }

    async fn data(&self, b: Bytes) -> bool {
        self.room.wait(b.len() + MESSAGE, AHEAD).await && self.send(OutMsg::Data(b))
    }
}

impl OutRx {
    #[inline]
    fn taken(&self, m: &OutMsg) {
        if let OutMsg::Data(b) = m {
            let n = b.len() + MESSAGE;
            // Half of it free first: told of each piece, who sends and who takes went turn by turn,
            // and small pieces went out in a frame each. All of it, for a piece over that half.
            let used = self.room.used.fetch_sub(n, Ordering::AcqRel);
            if used == n || (used > AHEAD / 2 && used - n <= AHEAD / 2) {
                self.room.freed.notify_one();
            }
        }
    }

    /// The bytes that wait, about: room for them is made once, not as they are joined.
    pub(crate) fn waiting(&self) -> usize {
        self.room.used.load(Ordering::Relaxed)
    }

    pub(crate) async fn recv(&mut self) -> Option<OutMsg> {
        let m = self.rx.recv().await?;
        self.taken(&m);
        Some(m)
    }

    pub(crate) fn try_recv(&mut self) -> Result<OutMsg, mpsc::error::TryRecvError> {
        let m = self.rx.try_recv()?;
        self.taken(&m);
        Ok(m)
    }
}

/// What waited in an answer's queue as it began (`OutRx::queued`).
pub(crate) struct Queued {
    pub(crate) buf: Vec<u8>,
    pub(crate) trailers: Option<Vec<(String, String)>>,
    pub(crate) aborted: bool,
    /// The answer ends with it.
    pub(crate) done: bool,
}

/// The most joined into one write of an answer.
const JOINED: usize = 64 << 10;

impl OutRx {
    /// What waits already, joined to go out with the answer's head: `JOINED` and the piece that
    /// reaches it, at most. With no end to it, each piece taken made room for one more, and a
    /// program that kept up was run on for a client that read nothing: 520 pieces of 64 KB, seen in
    /// CI (FEEDBACK144.md, Q-2312; branch half-saved).
    pub(crate) fn queued(&mut self) -> Queued {
        let mut q = Queued { buf: Vec::new(), trailers: None, aborted: false, done: false };
        while q.buf.len() < JOINED {
            match self.try_recv() {
                Ok(OutMsg::Data(more)) => q.buf.extend_from_slice(&more),
                Ok(OutMsg::Trailers(ts)) => {
                    q.trailers = Some(ts);
                    q.done = true;
                    break;
                }
                Ok(OutMsg::Abort) => {
                    q.aborted = true;
                    break;
                }
                Ok(_) => {}
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    q.done = true;
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
            }
        }
        q
    }
}

impl Drop for OutRx {
    fn drop(&mut self) {
        self.room.closed.store(true, Ordering::Release);
        self.room.freed.notify_one();
    }
}

/// Waits for `fut` on this thread, out of an event loop's coroutine or on a runtime's own thread,
/// whose other tasks go to another meanwhile.
pub(crate) fn wait_here<T>(fut: impl std::future::Future<Output = T>) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(h) => tokio::task::block_in_place(|| h.block_on(fut)),
        Err(_) => crate::driver::runtime().block_on(fut),
    }
}

struct LazySink<'a, S> {
    tx: Option<OutTx>,
    stream: Option<S>,
    starter: fn(S, OutRx),
    /// The instance whose lock is let go while this waits for the client; None in an event loop's
    /// task, which pauses instead, and sends each piece as it comes.
    lock: Option<&'a crate::shared::Shared>,
    /// The connection's runtime, where this runs on another thread than one of its own.
    rt: Option<tokio::runtime::Handle>,
    /// How long it has waited in place inside a SQLite transaction (`httpd::HELD_WAIT`).
    held: Duration,
    head: Option<(u16, Vec<(String, String)>)>,
    buf: Vec<u8>,
    started: bool,
    promoted: bool,
    aborted: bool,
    trailers: Vec<(String, String)>,
}

thread_local! {
    static ACTIVE_SINK: RefCell<Option<(*mut (), fn(*mut ()))>> = const { RefCell::new(None) };
}

struct ActiveSinkGuard;
impl Drop for ActiveSinkGuard {
    fn drop(&mut self) {
        ACTIVE_SINK.with(|s| {
            *s.borrow_mut() = None;
        });
    }
}

/// Promotes any buffered synchronous stream to a live channel right before `Interp` unlocks for `sleep`/`db`/`http`.
pub(crate) fn flush_active_sink() {
    let active = ACTIVE_SINK.with(|s| *s.borrow());
    if let Some((ptr, promote)) = active {
        promote(ptr);
    }
}

impl<'a, S> LazySink<'a, S> {
    fn new(stream: S, starter: fn(S, OutRx), lock: Option<&'a crate::shared::Shared>, rt: Option<tokio::runtime::Handle>) -> Self {
        Self {
            tx: None,
            stream: Some(stream),
            starter,
            lock,
            rt,
            held: Duration::ZERO,
            head: None,
            buf: Vec::new(),
            started: false,
            promoted: false,
            aborted: false,
            trailers: Vec::new(),
        }
    }

    fn promote_erased(ptr: *mut ()) {
        // SAFETY: `ACTIVE_SINK` is only set for the stack lifetime of `LazySink` inside `run_direct` on this thread.
        unsafe { &mut *(ptr as *mut Self) }.promote();
    }

    fn promote(&mut self) {
        if self.promoted || !self.started {
            return;
        }
        self.promoted = true;
        let (tx, rx) = out_queue();
        if let Some(stream) = self.stream.take() {
            let _in = self.rt.as_ref().map(|h| h.enter());
            (self.starter)(stream, rx);
        }
        if let Some((status, headers)) = self.head.take() {
            let _ = tx.send(OutMsg::Head { status, headers, end: false });
        }
        if !self.buf.is_empty() {
            let data = std::mem::take(&mut self.buf);
            let _ = tx.send(OutMsg::Data(Bytes::from(data)));
        }
        self.tx = Some(tx);
    }

    /// Sends a piece once there is room for it; false when the client is gone, or has not made room
    /// in the time it has: its stream is then cut off, as an HTTP/1.1 connection's is.
    fn piece(&mut self, data: &[u8]) -> bool {
        let Some(tx) = &self.tx else { return false };
        let n = data.len() + MESSAGE;
        if tx.room.closed() || (!tx.room.fits(n, AHEAD) && !self.wait(n)) {
            if let Some(tx) = self.tx.take() {
                tx.send(OutMsg::Abort);
            }
            return false;
        }
        self.tx.as_ref().is_some_and(|tx| tx.send(OutMsg::Data(Bytes::copy_from_slice(data))))
    }

    /// Waits for the client to take what was sent, while other requests run. Inside a SQLite
    /// transaction they cannot: more is kept there, and the wait is short (`httpd::held_write`,
    /// for HTTP/1.1).
    #[cold]
    #[inline(never)]
    fn wait(&mut self, n: usize) -> bool {
        let Some(room) = self.tx.as_ref().map(|t| t.room.clone()) else { return false };
        if crate::httpd::held() {
            let most = (crate::httpd::HELD_OUTPUT as u64).min(crate::httpd::value_most()) as usize;
            let left = crate::httpd::HELD_WAIT.saturating_sub(self.held);
            if room.fits(n, most) || left.is_zero() {
                return room.fits(n, most);
            }
            let from = std::time::Instant::now();
            let ok = wait_here(async { tokio::time::timeout(left, room.wait(n, most)).await == Ok(true) });
            self.held += from.elapsed();
            return ok;
        }
        let Some(shared) = self.lock else {
            return matches!(crate::httpd::await_elsewhere(Box::pin(async move { room.wait(n, AHEAD).await })), Some(Ok(true)));
        };
        struct Relock<'a>(&'a crate::shared::Shared);
        impl Drop for Relock<'_> {
            fn drop(&mut self) {
                self.0.gil.acquire();
            }
        }
        // Dropped after the lock is back, as in `Interp::unlocked`.
        let _pause = crate::httpd::pause_watched();
        shared.gil.release();
        let _relock = Relock(shared);
        wait_here(room.wait(n, AHEAD))
    }

    fn finish_stream(&mut self) -> Option<DirectResult<S>> {
        if self.aborted {
            self.tx.take();
            return Some(DirectResult::Streamed);
        }
        if let Some(tx) = self.tx.take() {
            if !self.trailers.is_empty() {
                let _ = tx.send(OutMsg::Trailers(std::mem::take(&mut self.trailers)));
            }
            return Some(DirectResult::Streamed);
        }
        let stream = self.stream.take()?;
        let (status, headers) = self.head.take()?;
        let body = Bytes::from(std::mem::take(&mut self.buf));
        let trailers = std::mem::take(&mut self.trailers);
        Some(DirectResult::Complete {
            stream,
            msg: OutMsg::Complete {
                status,
                headers,
                body,
                trailers,
            },
        })
    }
}

impl<S> crate::stream::Sink for LazySink<'_, S> {
    fn start(&mut self, resp: &HttpResponse, _chunked: bool) -> bool {
        let mut resp = resp.clone();
        let trailers = take_trailers(&mut resp);
        let mut headers = clean_h2_headers_owned(resp.headers, None);
        if resp.status == 204 {
            headers.retain(|(k, _)| k != "content-type");
        }
        self.trailers.extend(trailers);
        self.started = true;
        self.head = Some((resp.status, headers));
        if self.lock.is_none() {
            self.promote();
            return true;
        }
        let ptr = (self as *mut Self) as *mut ();
        ACTIVE_SINK.with(|s| {
            *s.borrow_mut() = Some((ptr, Self::promote_erased));
        });
        true
    }

    fn write(&mut self, data: &[u8]) -> bool {
        if data.is_empty() {
            return true;
        }
        if self.promoted {
            return self.piece(data);
        }
        self.buf.extend_from_slice(data);
        if self.buf.len() >= 16 * 1024 {
            self.promote();
        }
        true
    }

    fn chunked(&self) -> bool {
        false
    }

    fn trailers(&mut self, t: &[(String, String)]) {
        self.trailers.extend(t.iter().cloned());
    }

    fn abort(&mut self) {
        self.aborted = true;
        self.promote();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(OutMsg::Abort);
        }
    }
}

#[derive(Debug)]
struct StaticCert(Arc<rustls::sign::CertifiedKey>);

impl rustls::server::ResolvesServerCert for StaticCert {
    fn resolve(&self, _client_hello: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// Loads `--tls-cert` and `--tls-key` (or generates a local self-signed certificate under `--watch`).
pub fn load_certified_key(cert: Option<&Path>, key: Option<&Path>, dev_self_signed: bool) -> Result<Arc<rustls::sign::CertifiedKey>, String> {
    use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
    let (chain, private): (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) = match (cert, key) {
        (Some(c), Some(k)) => {
            // What is wrong with the file in words, never the PEM library's own text, which gave a
            // marker as a list of bytes (FEEDBACK108.md, Q-1675; branch feedback107-109).
            let said = |flag: &str, f: &Path, e: &dyn std::fmt::Display| pem_problem(flag, f).unwrap_or_else(|| format!("cannot read {} {}: {}", flag, f.display(), e));
            let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(c)
                .map_err(|e| said("--tls-cert", c, &e))?
                .collect::<Result<_, _>>()
                .map_err(|e| said("--tls-cert", c, &e))?;
            if chain.is_empty() {
                return Err(pem_problem("--tls-cert", c).unwrap_or_else(|| format!("--tls-cert {} holds no certificate", c.display())));
            }
            let private = PrivateKeyDer::from_pem_file(k).map_err(|e| said("--tls-key", k, &e))?;
            (chain, private)
        }
        (None, None) if dev_self_signed => {
            let gen = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into(), "::1".into()])
                .map_err(|e| format!("cannot make a local certificate: {}", e))?;
            let cert_der = CertificateDer::from(gen.cert.der().to_vec());
            let key_der = PrivateKeyDer::Pkcs8(gen.signing_key.serialize_der().into());
            (vec![cert_der], key_der)
        }
        _ => return Err("--https needs --tls-cert and --tls-key (or --watch for a local certificate)".into()),
    };
    let provider = crate::tls::provider();
    // Both files named (FEEDBACK108.md, Q-1675; branch feedback107-109).
    let ck = rustls::sign::CertifiedKey::from_der(chain, private, &provider).map_err(|e| match (cert, key, &e) {
        (Some(c), Some(k), rustls::Error::InconsistentKeys(_)) => format!("--tls-cert {} and --tls-key {} are no pair: the key is not the certificate's", c.display(), k.display()),
        (Some(c), Some(k), _) => format!("--tls-cert {} and --tls-key {} cannot be used together: {}", c.display(), k.display(), e),
        _ => format!("TLS certificate and key failed: {}", e),
    })?;
    Ok(Arc::new(ck))
}

/// What is wrong with `--tls-cert` or `--tls-key` (`flag`) `f`, in words, read from its PEM
/// sections: a section cut short (`its -----BEGIN CERTIFICATE----- has no -----END
/// CERTIFICATE-----`), or none of the kind the option takes and what it holds instead (a
/// certificate given as the key). None where its sections are whole and of that kind, which
/// leaves what rustls said (FEEDBACK108.md, Q-1675 and Q-1676; branch feedback107-109).
#[cold]
pub fn pem_problem(flag: &str, f: &Path) -> Option<String> {
    let bytes = match std::fs::read(f) {
        Ok(b) => b,
        Err(e) => return Some(format!("cannot read {} {}: {}", flag, f.display(), crate::builtins::io_words(&e))),
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut kinds: Vec<String> = Vec::new();
    let mut rest: &str = &text;
    while let Some(i) = rest.find("-----BEGIN ") {
        let after = &rest[i + "-----BEGIN ".len()..];
        let Some(j) = after.find("-----") else { break };
        let kind = after[..j].to_string();
        let end = format!("-----END {}-----", kind);
        match after[j..].find(&end) {
            Some(k) => {
                rest = &after[j + k + end.len()..];
                kinds.push(kind);
            }
            None => return Some(format!("{} {} is cut short: its -----BEGIN {}----- has no {}", flag, f.display(), kind, end)),
        }
    }
    let is_key = |k: &str| k.ends_with("PRIVATE KEY");
    let holds = || -> String {
        if kinds.is_empty() {
            return "it holds no PEM section".to_string();
        }
        if kinds.iter().any(|k| k == "CERTIFICATE") {
            return "it holds a certificate".to_string();
        }
        if kinds.iter().any(|k| is_key(k)) {
            return "it holds a private key".to_string();
        }
        format!("it holds a {}", kinds[0].to_ascii_lowercase())
    };
    if flag == "--tls-key" {
        if kinds.iter().any(|k| k == "ENCRYPTED PRIVATE KEY") && !kinds.iter().any(|k| is_key(k) && k != "ENCRYPTED PRIVATE KEY") {
            return Some(format!("{} {} holds an encrypted private key, which is read without a password only: write it out unencrypted (`openssl pkey -in {} -out key.pem`)", flag, f.display(), f.display()));
        }
        if !kinds.iter().any(|k| is_key(k)) {
            let why = if kinds.iter().any(|k| k == "CERTIFICATE") { "it holds a certificate: was the certificate given twice?".to_string() } else { holds() };
            return Some(format!("{} {} holds no private key ({})", flag, f.display(), why));
        }
    } else if !kinds.iter().any(|k| k == "CERTIFICATE") {
        let why = if kinds.iter().any(|k| is_key(k)) { "it holds a private key: were the certificate and the key swapped?".to_string() } else { holds() };
        return Some(format!("{} {} holds no certificate ({})", flag, f.display(), why));
    }
    None
}

/// Builds a `rustls::ServerConfig` for `cert_key` advertising `alpn`, with TLS session
/// resumption enabled for fast repeat handshakes while keeping TLS 1.2/1.3 safe defaults.
pub fn server_config_with_alpn(cert_key: &Arc<rustls::sign::CertifiedKey>, alpn: &[&[u8]]) -> Result<Arc<rustls::ServerConfig>, String> {
    // `--tls-min 1.3`, `--post-quantum require` and `--secure` narrow what a handshake may end
    // on (FEEDBACK117.md, Q-1872; branch feedback117), and so does a policy's `tls_groups`
    // (FEEDBACK125.md, Q-2037; branch feedback123-130).
    let provider = crate::tls::server_provider()?;
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(crate::tls::server_versions())
        .map_err(|e| format!("TLS setup failed: {}", e))?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(StaticCert(cert_key.clone())));
    cfg.session_storage = rustls::server::ServerSessionMemoryCache::new(1024);
    if let Ok(ticketer) = rustls::crypto::aws_lc_rs::Ticketer::new() {
        cfg.ticketer = ticketer;
    }
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(Arc::new(cfg))
}

fn configured_h2_server() -> h2::server::Builder {
    let mut b = h2::server::Builder::new();
    // Security bounds (HPACK size, concurrent streams, CVE-2023-44487 rapid-reset cap)
    // paired with wider flow-control windows and 32 KiB frames for high throughput.
    // 128 streams, as nginx: 256 each read a body whole (FEEDBACK110.md, Q-1730; branch feedback110).
    b.max_concurrent_streams(128)
        .max_header_list_size(64 * 1024)
        .max_concurrent_reset_streams(64)
        .initial_window_size(256 * 1024)
        .initial_connection_window_size(1024 * 1024)
        .max_frame_size(32 * 1024)
        .max_send_buffer_size(512 * 1024);
    b
}

/// Loads `--tls-cert` and `--tls-key` (or generates a local self-signed certificate under `--watch`)
/// into a `rustls::ServerConfig` advertising `h2` and `http/1.1` ALPN.
pub fn load_tls_config(cert: Option<&Path>, key: Option<&Path>, dev_self_signed: bool) -> Result<Arc<rustls::ServerConfig>, String> {
    let ck = load_certified_key(cert, key, dev_self_signed)?;
    server_config_with_alpn(&ck, &[b"h2", b"http/1.1"])
}

/// Extracts `TRAILER_PREFIX` markers from `resp.headers`, leaving ordinary headers intact.
pub(crate) fn take_trailers(resp: &mut HttpResponse) -> Vec<(String, String)> {
    let mut trailers = Vec::new();
    resp.headers.retain(|(k, v)| {
        if let Some(name) = k.strip_prefix(TRAILER_PREFIX) {
            if !name.is_empty() && crate::server::valid_header(name, v) && v != crate::server::DROPPED {
                trailers.push((name.to_ascii_lowercase(), v.clone()));
            }
            false
        } else {
            true
        }
    });
    trailers
}

/// Filters hop-by-hop headers forbidden by HTTP/2 and HTTP/3 (RFC 9113 §8.2.2) and internal markers.
pub(crate) fn clean_h2_headers(headers: &[(String, String)], len: Option<u64>) -> Vec<(String, String)> {
    clean_h2_headers_owned(headers.to_vec(), len)
}

pub(crate) fn clean_h2_headers_owned(headers: Vec<(String, String)>, len: Option<u64>) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(headers.len() + 3);
    let mut has_server = false;
    let mut has_date = false;
    for (k, v) in headers {
        if v == crate::server::DROPPED || k.starts_with(TRAILER_PREFIX) {
            continue;
        }
        let lower = if k.bytes().all(|b| !b.is_ascii_uppercase()) { k } else { k.to_ascii_lowercase() };
        if matches!(
            lower.as_str(),
            "connection" | "keep-alive" | "transfer-encoding" | "upgrade" | "proxy-connection" | "te"
        ) {
            continue;
        }
        if !crate::server::valid_header(&lower, &v) {
            continue;
        }
        if lower == "server" {
            has_server = true;
        } else if lower == "date" {
            has_date = true;
        }
        if len.is_some() && lower == "content-length" {
            continue;
        }
        out.push((lower, v));
    }
    if let Some(len) = len {
        out.push(("content-length".into(), len.to_string()));
    }
    if !has_server {
        out.push(("server".into(), "Quillo".into()));
    }
    if !has_date {
        out.push(("date".into(), crate::httpd::current_date_string()));
    }
    out
}

struct GilGuard<'a>(&'a crate::shared::Shared);
impl Drop for GilGuard<'_> {
    fn drop(&mut self) {
        self.0.gil.release();
    }
}

thread_local! {
    static TL_LAST_WORKER: RefCell<Option<(usize, Worker)>> = const { RefCell::new(None) };
    static TL_WORKERS: RefCell<HashMap<usize, Worker>> = RefCell::new(HashMap::new());
}

fn take_tl_worker(app: &Arc<App>) -> Worker {
    let key = Arc::as_ptr(app) as usize;
    if let Some(w) = TL_LAST_WORKER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.as_ref().is_some_and(|(k, _)| *k == key) {
            slot.take().map(|(_, w)| w)
        } else {
            None
        }
    }) {
        if !w.outdated(app) {
            return w;
        }
    }
    TL_WORKERS.with(|cell| {
        if let Some(w) = cell.borrow_mut().remove(&key) {
            if !w.outdated(app) {
                return w;
            }
        }
        Worker::new(app)
    })
}

fn put_tl_worker(app: &Arc<App>, w: Worker) {
    if w.outdated(app) {
        return;
    }
    let key = Arc::as_ptr(app) as usize;
    let prev = TL_LAST_WORKER.with(|cell| cell.borrow_mut().replace((key, w)));
    if let Some((pk, pw)) = prev {
        if pk != key && !pw.outdated(app) {
            TL_WORKERS.with(|cell| {
                let mut map = cell.borrow_mut();
                if map.len() >= 32 {
                    map.clear();
                }
                map.insert(pk, pw);
            });
        }
    }
}

/// Requests over HTTP/2 and HTTP/3 that may wait at once (for a `sleep`, a database, a slow
/// client) where they run, each holding a thread of the runtime; with more, new ones go to the
/// instances' event loops, where a wait holds none. Without this limit 512 of them held every thread
/// the runtime may have: 600 event streams, over 5 connections, and no HTTP/2 request was answered
/// again (FEEDBACK143.md, Q-2306; branch h2-waits).
const IN_PLACE: usize = 32;

/// A request running, or waiting where it runs.
struct InPlace;
static IN_PLACE_NOW: AtomicUsize = AtomicUsize::new(0);

impl InPlace {
    fn take(instances: usize) -> Option<InPlace> {
        let taken = InPlace;
        (IN_PLACE_NOW.fetch_add(1, Ordering::Relaxed) < IN_PLACE + instances).then_some(taken)
    }
}

impl Drop for InPlace {
    fn drop(&mut self) {
        IN_PLACE_NOW.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A request that kept its thread this long, in milliseconds: others may have come meanwhile, or
/// their clients gone.
pub(crate) const LONG: u64 = 3;

/// When one last ended (`httpd::clock`), and the one after which the network has been read since.
static LONG_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static READ_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The long run after which the network has not been read yet, if there is one.
#[inline]
fn unread_since() -> Option<u64> {
    let at = LONG_AT.load(Ordering::Relaxed);
    (at != READ_AT.load(Ordering::Relaxed)).then_some(at)
}

/// Whether a request's client has gone, asked while the request waits for its turn: true when it
/// took the request back, false when the connection is lost.
pub(crate) type Gone<S> = fn(&mut S, &mut Context<'_>) -> Poll<bool>;

/// Whether a request whose client has gone need not run: one it took back, or one that only reads.
/// One that may change something runs though its connection is lost, as over HTTP/1.1: its client
/// may have sent it and left (FEEDBACK143.md, Q-2305; branch h2-waits).
fn let_go(taken_back: bool, req: &HttpRequest) -> bool {
    taken_back || matches!(req.method.as_str(), "GET" | "HEAD")
}

/// Runs a request with thread-local warm `Worker`, acquiring an idle `App` instance cooperatively
/// across `apps` via `acquire_any_app` and avoiding `Arc`/`Mutex`/`mpsc`/`spawn`; or, with many
/// waiting already, on an instance's event loop (`IN_PLACE`). None: sent already, or its client has
/// gone.
pub(crate) async fn run_direct<S: Send + 'static>(
    apps: &[Arc<App>],
    start: usize,
    req: HttpRequest,
    mut stream: S,
    starter: fn(S, OutRx),
    gone: Gone<S>,
) -> Option<DirectResult<S>> {
    if apps.is_empty() {
        return None;
    }
    // Its turn, unless its client goes first: 40 of 40 requests to a page that computes ran after
    // their connection was closed (FEEDBACK143.md, Q-2305; branch h2-waits). Looked at only once
    // it has to wait.
    let (app, shared) = {
        let turn = crate::server::acquire_any_app(apps, start);
        tokio::pin!(turn);
        let (mut waited, mut left) = (false, false);
        let mut client_gone = |cx: &mut Context<'_>| {
            if left {
                return false;
            }
            let Poll::Ready(taken_back) = gone(&mut stream, cx) else { return false };
            left = true;
            let_go(taken_back, &req)
        };
        // A request that computed for long kept its thread from the network, HTTP/3's only one:
        // what has come meanwhile is read first, or a client's leaving is not known. Once for each
        // such request, not for each that comes after it, and again after the next one, which this
        // one may have waited behind. What came is with its request after four turns: the socket's,
        // the connection's, its stream's.
        while let Some(at) = unread_since() {
            for _ in 0..4 {
                tokio::task::yield_now().await;
                if std::future::poll_fn(|cx| Poll::Ready(client_gone(cx))).await {
                    return None;
                }
                if unread_since() != Some(at) {
                    break;
                }
            }
            if LONG_AT.load(Ordering::Relaxed) == at {
                READ_AT.store(at, Ordering::Relaxed);
            }
        }
        std::future::poll_fn(|cx| {
            if waited && client_gone(cx) {
                return Poll::Ready(None);
            }
            if let Poll::Ready(t) = std::future::Future::poll(turn.as_mut(), cx) {
                return Poll::Ready(Some(t));
            }
            if !std::mem::replace(&mut waited, true) && client_gone(cx) {
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await?
    };
    let guard = GilGuard(&shared);
    let Some(_in_place) = InPlace::take(apps.len()) else {
        drop(guard);
        return Box::pin(run_on_loop(apps, start, req, stream, starter, gone)).await;
    };
    let head_req = req.method == "HEAD";
    let mut sink = LazySink::new(stream, starter, Some(&shared), None);
    let _active_guard = ActiveSinkGuard;
    thread_local! {
        static H2_WATCH: crate::httpd::Watched = crate::httpd::watched();
    }
    let mut worker = take_tl_worker(app);
    let answer = H2_WATCH.with(|w| {
        let _watch = w.guard();
        let answer = worker.answer(app, req, Some(&mut sink));
        if let Some(now) = w.long() {
            LONG_AT.store(now, Ordering::Relaxed);
        }
        answer
    });
    drop(guard);
    put_tl_worker(app, worker);
    answered(answer, &mut sink, head_req)
}

/// `run_direct` on an event loop (`IN_PLACE`), as a task there; where none runs these apps, here.
#[cold]
async fn run_on_loop<S: Send + 'static>(
    apps: &[Arc<App>],
    start: usize,
    req: HttpRequest,
    mut stream: S,
    starter: fn(S, OutRx),
    gone: Gone<S>,
) -> Option<DirectResult<S>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let rt = tokio::runtime::Handle::current();
    let run: crate::httpd::Handed = Box::new(move |app, worker| {
        let mut cx = Context::from_waker(std::task::Waker::noop());
        if let Poll::Ready(taken_back) = gone(&mut stream, &mut cx) {
            if let_go(taken_back, &req) {
                return;
            }
        }
        let head_req = req.method == "HEAD";
        let shared = app.shared();
        let lock = (!crate::httpd::in_task()).then_some(&*shared);
        let mut sink = LazySink::new(stream, starter, lock, Some(rt));
        let _active_guard = ActiveSinkGuard;
        let answer = worker.answer(app, req, Some(&mut sink));
        let _ = tx.send(answered(answer, &mut sink, head_req));
    });
    if let Err(run) = crate::httpd::hand_request(apps, start, run) {
        let (app, shared) = crate::server::acquire_any_app(apps, start).await;
        let _guard = GilGuard(&shared);
        let mut worker = take_tl_worker(app);
        run(app, &mut worker);
        put_tl_worker(app, worker);
    }
    rx.await.ok().flatten()
}

/// What is sent of a request's answer, or None where its sending has begun.
fn answered<S>(answer: Answer, sink: &mut LazySink<'_, S>, head_req: bool) -> Option<DirectResult<S>> {
    match answer {
        Answer::Respond(mut resp) => {
            let stream = sink.stream.take()?;
            let mut trailers = take_trailers(&mut resp);
            let bodyless = resp.status < 200 || resp.status == 204 || resp.status == 205 || resp.status == 304;
            if bodyless {
                trailers.clear();
            }
            let send_body = !head_req && !bodyless && !resp.body.is_empty();
            let mut headers = clean_h2_headers_owned(resp.headers, if bodyless && resp.status != 205 { None } else { Some(resp.body.len() as u64) });
            if resp.status == 204 {
                headers.retain(|(k, _)| k != "content-type");
            }
            let body = if send_body { Bytes::from(resp.body) } else { Bytes::new() };
            Some(DirectResult::Complete {
                stream,
                msg: OutMsg::Complete {
                    status: resp.status,
                    headers,
                    body,
                    trailers,
                },
            })
        }
        Answer::Head(mut resp, len) => {
            let stream = sink.stream.take()?;
            let _ = take_trailers(&mut resp);
            let mut headers = clean_h2_headers_owned(resp.headers, Some(len));
            if resp.status == 204 {
                headers.retain(|(k, _)| k != "content-type");
            }
            Some(DirectResult::Complete {
                stream,
                msg: OutMsg::Complete {
                    status: resp.status,
                    headers,
                    body: Bytes::new(),
                    trailers: Vec::new(),
                },
            })
        }
        Answer::Streamed { .. } => sink.finish_stream(),
        Answer::Detach(f) | Answer::DetachTls { plain: f, .. } => {
            let stream = sink.stream.take()?;
            let (tx, rx) = out_queue();
            let _in = sink.rt.as_ref().map(|h| h.enter());
            (sink.starter)(stream, rx);
            tx.send(OutMsg::Waits);
            let Ok((ours, theirs)) = local_pair() else {
                tx.send(OutMsg::Head {
                    status: 500,
                    headers: vec![("content-type".into(), "text/plain; charset=utf-8".into())],
                    end: false,
                });
                tx.send(OutMsg::Data(Bytes::from_static(b"no pipe for the answer\n")));
                return None;
            };
            f(ours_to_tcp(theirs), Vec::new());
            tokio::spawn(relay_detached(ours, tx, head_req));
            None
        }
    }
}

/// What a connection's thread writes on its pipe (a large file, a channel's events), sent on as the
/// client takes it. A task: on a thread of the runtime's, as it was, each open one held it for as
/// long as it lasted (FEEDBACK143.md, Q-2304 and Q-2306; branch h2-waits).
async fn relay_detached(pipe: Pipe, tx: OutTx, head_req: bool) {
    use tokio::io::AsyncReadExt;
    #[cfg(unix)]
    use tokio::net::UnixStream as Ours;
    #[cfg(not(unix))]
    use tokio::net::TcpStream as Ours;
    let Ok(mut pipe) = pipe.set_nonblocking(true).and_then(|()| Ours::from_std(pipe)) else { return };
    let mut buf = Vec::with_capacity(PIPED);
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 64 << 10 || !matches!(pipe.read_buf(&mut buf).await, Ok(1..)) {
            return;
        }
    };
    let mut parsed_headers = [httparse::EMPTY_HEADER; 100];
    let mut resp = httparse::Response::new(&mut parsed_headers);
    let Ok(httparse::Status::Complete(_)) = resp.parse(&buf[..head_end]) else {
        return;
    };
    let status = resp.code.unwrap_or(200);
    let mut raw_headers = Vec::new();
    for h in resp.headers.iter() {
        let name = h.name.to_ascii_lowercase();
        let val = String::from_utf8_lossy(h.value).into_owned();
        raw_headers.push((name, val));
    }
    let headers = clean_h2_headers(&raw_headers, None);
    let bodyless = head_req || status < 200 || status == 204 || status == 205 || status == 304;
    if !tx.send(OutMsg::Head { status, headers, end: bodyless }) || bodyless {
        return;
    }
    buf.drain(..head_end);
    loop {
        // Its length is known, or its end is the pipe's: nothing here is sent in chunks.
        if !buf.is_empty() && !tx.data(Bytes::from(std::mem::replace(&mut buf, Vec::with_capacity(PIPED)))).await {
            return;
        }
        // Its client gone, the pipe is closed, which ends what writes on it.
        let got = tokio::select! {
            got = pipe.read_buf(&mut buf) => got,
            _ = tx.tx.closed() => return,
        };
        if !matches!(got, Ok(1..)) {
            return;
        }
    }
}

/// Read from a pipe at once.
const PIPED: usize = 64 << 10;

/// Serves an HTTPS listener: TLS handshake + ALPN dispatch (`h2` natively, `http/1.1` handed directly to `httpd`).
pub(crate) fn https_connections(
    listener: std::net::TcpListener,
    tls: Arc<rustls::ServerConfig>,
    apps: Vec<Arc<App>>,
) -> Box<dyn FnOnce(crate::httpd::Hand) + Send> {
    Box::new(move |hand: crate::httpd::Hand| {
        if apps.is_empty() {
            return;
        }
        let rt = crate::driver::runtime();
        let _ = listener.set_nonblocking(true);
        let acceptor = TlsAcceptor::from(tls);
        let apps = Arc::new(apps);
        let turn = Arc::new(AtomicUsize::new(0));
        rt.block_on(async move {
            let listener = match TcpListener::from_std(listener) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("quillo: cannot listen for TLS: {}", e);
                    return;
                }
            };
            loop {
                tokio::select! {
                    _ = crate::httpd::stop_notice().notified() => break,
                    res = listener.accept() => {
                        let (tcp, peer) = match res {
                            Ok(x) => x,
                            Err(_) if crate::httpd::stopping() => break,
                            Err(e) => {
                                eprintln!("quillo: cannot accept a TLS connection: {}", e);
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                continue;
                            }
                        };
                        // Held to the limits from here: through its handshake, and over h2 for as
                        // long as it lasts; an http/1.1 one takes its place on into the loop. Silent
                        // connections waiting out the handshake's 10 s, and every h2 one, were
                        // counted nowhere (FEEDBACK110.md, Q-1730 and Q-1731; branch feedback110).
                        let Some(held) = crate::httpd::hold(&peer) else { continue };
                        let _ = tcp.set_nodelay(true);
                        let acceptor = acceptor.clone();
                        let apps = apps.clone();
                        let turn = turn.clone();
                        let hand = hand.clone();
                        tokio::spawn(async move {
                            let Ok(Ok(tls_stream)) = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await else {
                                return;
                            };
                            let is_h2 = tls_stream.get_ref().1.alpn_protocol() == Some(b"h2");
                            let mark = crate::server::tls_said(tls_stream.get_ref().1);
                            crate::metrics::tls_handshake(mark);
                            if is_h2 {
                                serve_h2_io(tls_stream, apps, turn, peer.ip().to_string(), Some(mark)).await;
                                drop(held);
                            } else {
                                let (tokio_tcp, tls_conn) = tls_stream.into_inner();
                                if let Ok(std_tcp) = tokio_tcp.into_std() {
                                    hand.give_tls(std_tcp, tls_conn, peer, held);
                                }
                            }
                        });
                    }
                }
            }
        });
    })
}

pub(crate) struct TokioTlsAdapter {
    pub(crate) tcp: tokio::net::TcpStream,
    pub(crate) tls: rustls::ServerConnection,
}

impl TokioTlsAdapter {
    fn drain_plain(&mut self, buf: &mut ReadBuf<'_>) -> std::io::Result<usize> {
        let mut tmp = [0u8; 8192];
        let want = buf.remaining().min(tmp.len());
        match self.tls.reader().read(&mut tmp[..want]) {
            Ok(n) => {
                buf.put_slice(&tmp[..n]);
                Ok(n)
            }
            Err(e) => Err(e),
        }
    }
}

struct TokioReadSync<'a, 'b>(&'a mut tokio::net::TcpStream, &'a mut Context<'b>, bool);

impl<'a, 'b> Read for TokioReadSync<'a, 'b> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut rb = ReadBuf::new(buf);
        match Pin::new(&mut *self.0).poll_read(self.1, &mut rb) {
            Poll::Ready(Ok(())) => Ok(rb.filled().len()),
            Poll::Ready(Err(e)) => Err(e),
            Poll::Pending => {
                self.2 = true;
                Err(std::io::ErrorKind::WouldBlock.into())
            }
        }
    }
}

struct TokioWriteSync<'a, 'b>(&'a mut tokio::net::TcpStream, &'a mut Context<'b>, bool);

impl<'a, 'b> std::io::Write for TokioWriteSync<'a, 'b> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match Pin::new(&mut *self.0).poll_write(self.1, buf) {
            Poll::Ready(res) => res,
            Poll::Pending => {
                self.2 = true;
                Err(std::io::ErrorKind::WouldBlock.into())
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match Pin::new(&mut *self.0).poll_flush(self.1) {
            Poll::Ready(res) => res,
            Poll::Pending => {
                self.2 = true;
                Err(std::io::ErrorKind::WouldBlock.into())
            }
        }
    }
}

impl AsyncRead for TokioTlsAdapter {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            match this.drain_plain(buf) {
                Ok(0) => {}
                Ok(_) => return Poll::Ready(Ok(())),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Poll::Ready(Err(e)),
            }
            let mut r = TokioReadSync(&mut this.tcp, cx, false);
            match this.tls.read_tls(&mut r) {
                Ok(0) => return Poll::Ready(Ok(())),
                Ok(_) => {
                    let state = match this.tls.process_new_packets() {
                        Ok(s) => s,
                        Err(e) => return Poll::Ready(Err(std::io::Error::new(std::io::ErrorKind::InvalidData, e))),
                    };
                    if state.tls_bytes_to_write() > 0 {
                        let mut w = TokioWriteSync(&mut this.tcp, cx, false);
                        while this.tls.wants_write() {
                            if this.tls.write_tls(&mut w).is_err() {
                                break;
                            }
                        }
                    }
                    if let Ok(n) = this.drain_plain(buf) {
                        if n > 0 {
                            return Poll::Ready(Ok(()));
                        }
                    }
                    if state.peer_has_closed() {
                        return Poll::Ready(Ok(()));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if r.2 {
                        return Poll::Pending;
                    }
                    return Poll::Pending;
                }
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
    }
}

impl AsyncWrite for TokioTlsAdapter {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        use std::io::Write;
        let this = &mut *self;
        let n = this.tls.writer().write(buf)?;
        while this.tls.wants_write() {
            let mut w = TokioWriteSync(&mut this.tcp, cx, false);
            match this.tls.write_tls(&mut w) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        while this.tls.wants_write() {
            let mut w = TokioWriteSync(&mut this.tcp, cx, false);
            match this.tls.write_tls(&mut w) {
                Ok(0) => return Poll::Ready(Err(std::io::ErrorKind::WriteZero.into())),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Poll::Pending,
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
        Pin::new(&mut this.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        this.tls.send_close_notify();
        while this.tls.wants_write() {
            let mut w = TokioWriteSync(&mut this.tcp, cx, false);
            match this.tls.write_tls(&mut w) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        Pin::new(&mut this.tcp).poll_shutdown(cx)
    }
}

/// Bridges a detached TLS HTTP/1.1 connection (for WebSocket/channel upgrades) cleanly.
pub(crate) fn bridge_detached_tls(
    stream: std::net::TcpStream,
    tls: rustls::ServerConnection,
    f: crate::httpd::Detached,
    before: Vec<u8>,
) {
    let Ok((ours, theirs)) = local_pair() else { return };
    let rt = crate::driver::runtime();
    let _ = stream.set_nonblocking(true);
    let _ = ours.set_nonblocking(true);
    if theirs.set_nonblocking(false).is_err() {
        return;
    }
    f(ours_to_tcp(theirs), before);
    rt.spawn(async move {
        let Ok(tcp) = tokio::net::TcpStream::from_std(stream) else { return };
        let mut tls_io = TokioTlsAdapter { tcp, tls };
        #[cfg(unix)]
        let Ok(mut async_ours) = tokio::net::UnixStream::from_std(ours) else { return };
        #[cfg(not(unix))]
        let Ok(mut async_ours) = tokio::net::TcpStream::from_std(ours) else { return };
        let _ = tokio::io::copy_bidirectional(&mut tls_io, &mut async_ours).await;
    });
}

/// Spawns a plain-TCP `h2c` prior-knowledge connection detached from `httpd::Loop`, with the place
/// it took there (`held`), given back when it ends (FEEDBACK110.md, Q-1730; branch feedback110).
pub(crate) fn spawn_plain(stream: std::net::TcpStream, prefix: Vec<u8>, apps: Arc<Vec<Arc<App>>>, turn: Arc<AtomicUsize>, peer: String, https: bool, held: crate::httpd::Held) {
    let rt = crate::driver::runtime();
    let _ = stream.set_nonblocking(true);
    rt.spawn(async move {
        let _held = held;
        let Ok(tcp) = tokio::net::TcpStream::from_std(stream) else { return };
        let _ = tcp.set_nodelay(true);
        let io = PrefixedIo { prefix, pos: 0, inner: tcp };
        serve_h2_io(io, apps, turn, peer, https.then_some("https")).await;
    });
}

struct PrefixedIo<T> {
    prefix: Vec<u8>,
    pos: usize,
    inner: T,
}

impl<T: AsyncRead + Unpin> AsyncRead for PrefixedIo<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        if self.pos < self.prefix.len() {
            let n = buf.remaining().min(self.prefix.len() - self.pos);
            buf.put_slice(&self.prefix[self.pos..self.pos + n]);
            self.pos += n;
            if self.pos == self.prefix.len() {
                self.prefix = Vec::new();
                self.pos = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for PrefixedIo<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Most streams of one connection whose bodies wait for room in --max-bodies: each may hold its
/// window (256 KB) of the connection's (1 MB) unread, and three leave room for the streams let in
/// (FEEDBACK110.md, Q-1730; branch feedback110).
const H2_WAITING: usize = 3;

/// A stream counted among its connection's waiting ones until it is let in or given up.
struct WaitingGuard(Arc<AtomicUsize>);
impl Drop for WaitingGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
const H2_SLOW: Duration = Duration::from_secs(30);

/// The requests over HTTP/2 and HTTP/3 a stop waits for: those taken and not yet answered whole
/// (FEEDBACK143.md, Q-2308; branch h2-waits).
static OWED: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn owed() -> usize {
    OWED.load(Ordering::SeqCst)
}

/// HTTP/2 connections open: a stop gives each a moment to take what was just sent on it.
static OPEN: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn open() -> usize {
    OPEN.load(Ordering::SeqCst)
}

struct OpenGuard;
impl Drop for OpenGuard {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Done once the server stops, and an answer about to begin (a file's) has had time to.
pub(crate) async fn stopped() {
    let stop = crate::httpd::stop_notice().notified();
    tokio::pin!(stop);
    stop.as_mut().enable();
    if !crate::httpd::stopping() {
        stop.await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// A request counted among its connection's until its answer is sent, and among those a stop
/// waits for (`OWED`), unless it is let go of.
pub(crate) struct ActiveStreamGuard(Arc<AtomicUsize>, bool);

impl ActiveStreamGuard {
    pub(crate) fn new(active: &Arc<AtomicUsize>) -> Self {
        active.fetch_add(1, Ordering::Relaxed);
        OWED.fetch_add(1, Ordering::SeqCst);
        ActiveStreamGuard(active.clone(), true)
    }

    /// Whether a stop waits for this one (`OutMsg::Waits`).
    pub(crate) fn owe(&mut self, owed: bool) {
        match (std::mem::replace(&mut self.1, owed), owed) {
            (false, true) => OWED.fetch_add(1, Ordering::SeqCst),
            (true, false) => OWED.fetch_sub(1, Ordering::SeqCst),
            _ => 0,
        };
    }
}

impl Drop for ActiveStreamGuard {
    fn drop(&mut self) {
        self.owe(false);
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Validates and normalizes HTTP/2 and HTTP/3 request method, `:authority`/`host`, header count, and `cookie` fields.
pub(crate) fn normalize_h2_h3_request(
    parts: &http::request::Parts,
) -> Result<(String, String, Vec<(String, String)>, bool), (u16, &'static str)> {
    if parts.headers.len() > 100 {
        return Err((431, "request headers too large"));
    }
    let method = parts.method.as_str().to_string();
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase() || b == b'-' || b == b'_') {
        return Err((501, "unknown method (methods are written in capitals)"));
    }
    let url = parts
        .uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".into());
    let mut hs = Vec::with_capacity(parts.headers.len() + 4);
    let mut host_val: Option<String> = None;
    let mut cookies = Vec::new();
    let mut has_ce = false;
    for (k, v) in parts.headers.iter() {
        let ks = k.as_str();
        let Ok(val) = v.to_str() else { continue };
        if ks == "host" {
            if host_val.is_some() {
                return Err((400, "multiple host headers"));
            }
            host_val = Some(val.to_string());
            hs.push(("host".into(), val.to_string()));
        } else if ks == "cookie" {
            cookies.push(val);
        } else {
            if ks == "content-encoding" {
                has_ce = true;
            }
            hs.push((ks.to_string(), val.to_string()));
        }
    }
    if !cookies.is_empty() {
        hs.push(("cookie".into(), cookies.join("; ")));
    }
    let auth = parts.uri.authority().map(|a| a.as_str());
    match (auth, host_val.as_deref()) {
        (Some(a), Some(h)) => {
            if a.is_empty() || h.is_empty() || !a.eq_ignore_ascii_case(h) {
                return Err((400, "mismatched host and :authority"));
            }
        }
        (None, None) => return Err((400, "missing host")),
        (Some(a), None) => {
            if a.is_empty() {
                return Err((400, "missing host"));
            }
            hs.push(("host".into(), a.to_string()));
        }
        (None, Some(h)) => {
            if h.is_empty() {
                return Err((400, "missing host"));
            }
        }
    }
    Ok((method, url, hs, has_ce))
}

/// How long a connection has had nothing to answer, looked at now and then.
#[derive(Default)]
pub(crate) struct Quiet {
    came: bool,
    told: bool,
}

pub(crate) enum Look {
    /// A request came since the last look, or is being answered.
    Busy,
    /// None since: the client is told it will be closed.
    Idle,
    /// Told at the last look, and none since.
    Over,
}

impl Quiet {
    #[inline]
    pub(crate) fn came(&mut self) {
        self.came = true;
    }

    pub(crate) fn look(&mut self, active: usize) -> Look {
        // One being answered counts as having come since, at the next look too: it may end just
        // before that.
        if std::mem::replace(&mut self.came, active > 0) || active > 0 {
            return Look::Busy;
        }
        if std::mem::replace(&mut self.told, true) {
            return Look::Over;
        }
        Look::Idle
    }
}

async fn serve_h2_io<IO>(io: IO, apps: Arc<Vec<Arc<App>>>, turn: Arc<AtomicUsize>, peer_ip: String, tls: Option<&'static str>)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Ok(Ok(mut h2)) = tokio::time::timeout(Duration::from_secs(10), configured_h2_server().handshake(io)).await else {
        return;
    };
    OPEN.fetch_add(1, Ordering::SeqCst);
    let _open = OpenGuard;
    let active_streams = Arc::new(AtomicUsize::new(0));
    // Its streams whose bodies wait for room in --max-bodies (see `handle_h2_stream`).
    let waiting = Arc::new(AtomicUsize::new(0));
    let mut shutdown_sent = false;
    let stop = crate::httpd::stop_notice().notified();
    tokio::pin!(stop);
    // Closed once it has had nothing to answer for `idle`, as one over HTTP/1.1 is. Looked at every
    // `idle`, by whether a request came since: only one that never asked was closed, and one that
    // had asked once was kept for good (FEEDBACK143.md, Q-2307; branch h2-waits).
    let idle = crate::httpd::idle();
    let mut quiet = Quiet::default();
    let look = tokio::time::sleep(idle);
    tokio::pin!(look);
    loop {
        if crate::httpd::stopping() && !shutdown_sent {
            h2.graceful_shutdown();
            shutdown_sent = true;
        }
        let next = tokio::select! {
            biased;
            item = h2.accept() => item,
            _ = &mut stop, if !shutdown_sent => {
                h2.graceful_shutdown();
                shutdown_sent = true;
                continue;
            }
            _ = &mut look => {
                let now = tokio::time::Instant::now();
                match quiet.look(active_streams.load(Ordering::Relaxed)) {
                    Look::Busy => look.as_mut().reset(now + idle),
                    // Told; it ends once what it is still sent is taken, at the latest at the next look.
                    Look::Idle => {
                        h2.graceful_shutdown();
                        shutdown_sent = true;
                        look.as_mut().reset(now + H2_SLOW);
                    }
                    Look::Over => break,
                }
                continue;
            }
        };
        quiet.came();
        let Some(res) = next else { break };
        let Ok((request, respond)) = res else { break };
        let apps = apps.clone();
        let start = if apps.len() == 1 { 0 } else { turn.fetch_add(1, Ordering::Relaxed) };
        let peer_ip = peer_ip.clone();
        let waiting = waiting.clone();
        let guard = ActiveStreamGuard::new(&active_streams);
        tokio::spawn(handle_h2_stream(request, respond, apps, start, peer_ip, tls, waiting, guard));
    }
}

fn cached_alt_svc(port: u16) -> &'static str {
    static VAL: std::sync::OnceLock<(u16, String)> = std::sync::OnceLock::new();
    let v = VAL.get_or_init(|| (port, format!("h3=\":{}\"; ma=86400", port)));
    if v.0 == port {
        &v.1
    } else {
        Box::leak(format!("h3=\":{}\"; ma=86400", port).into_boxed_str())
    }
}

fn build_h2_response(status: u16, headers: Vec<(String, String)>, is_tls: bool) -> Option<http::Response<()>> {
    let mut builder = http::Response::builder().status(status);
    let mut has_alt_svc = false;
    for (k, v) in &headers {
        if k.eq_ignore_ascii_case("alt-svc") {
            has_alt_svc = true;
        }
        builder = builder.header(k.as_str(), v.as_str());
    }
    if is_tls && !has_alt_svc {
        let h3p = crate::h3srv::port();
        if h3p != 0 {
            builder = builder.header("alt-svc", cached_alt_svc(h3p));
        }
    }
    builder.body(()).ok()
}

pub(crate) fn to_trailer_map(ts: Vec<(String, String)>) -> http::HeaderMap {
    let mut map = http::HeaderMap::new();
    for (k, v) in ts {
        if let (Ok(hn), Ok(hv)) = (http::header::HeaderName::from_bytes(k.as_bytes()), http::header::HeaderValue::from_str(&v)) {
            map.append(hn, hv);
        }
    }
    map
}

async fn handle_h2_stream(
    request: http::Request<h2::RecvStream>,
    mut respond: h2::server::SendResponse<Bytes>,
    apps: Arc<Vec<Arc<App>>>,
    start: usize,
    peer_ip: String,
    tls: Option<&'static str>,
    waiting: Arc<AtomicUsize>,
    active: ActiveStreamGuard,
) {
    let is_tls = tls.is_some();
    let (parts, mut recv_body) = request.into_parts();
    let (method, url, mut hs, has_ce) = match normalize_h2_h3_request(&parts) {
        Ok(v) => v,
        Err((status, msg)) => {
            let _ = send_simple(&mut respond, status, &format!("{}\n", msg));
            return;
        }
    };
    let max_body = apps[start % apps.len()].max_body;
    let mut body = Vec::new();
    // Its size set aside of --max-bodies before any of it is read, until the request ends: while
    // it does not fit, its data stays with the connection, unread, and the client is given no more
    // room to send; a stream the client resets meanwhile is given up. One connection held 326 MB of
    // bodies under --max-memory 64MB (FEEDBACK110.md, Q-1730; the user's decision A; branch
    // feedback110).
    let has_body = !recv_body.is_end_stream();
    let mut held = if has_body {
        let n = crate::httpd::body_set_aside(&hs, max_body);
        match crate::httpd::take_body(n, &peer_ip, false) {
            Some(h) => h,
            None => {
                // What a waiting stream has been sent stays unread, in the connection's window,
                // shared by its streams (1 MB): past H2_WAITING of them, the streams let in would be
                // sent nothing more, and wait for good. One more is refused as not taken
                // (REFUSED_STREAM), which a browser sends again by itself.
                if waiting.fetch_add(1, Ordering::SeqCst) >= H2_WAITING {
                    waiting.fetch_sub(1, Ordering::SeqCst);
                    respond.send_reset(h2::Reason::REFUSED_STREAM);
                    return;
                }
                let _waits = WaitingGuard(waiting);
                tokio::select! {
                    h = crate::httpd::wait_body(n, &peer_ip) => h,
                    _ = std::future::poll_fn(|cx| respond.poll_reset(cx)) => return,
                }
            }
        }
    } else {
        crate::httpd::BodyHeld::none()
    };
    if has_body {
        let body_started = std::time::Instant::now();
        loop {
            let next = match tokio::time::timeout(H2_SLOW, recv_body.data()).await {
                Ok(Some(item)) => item,
                Ok(None) => break,
                Err(_) => {
                    let _ = send_simple(&mut respond, 408, "request took too long\n");
                    return;
                }
            };
            let Ok(chunk) = next else {
                let _ = send_simple(&mut respond, 400, "bad request stream\n");
                return;
            };
            if body.len().saturating_add(chunk.len()) > max_body {
                // The limit as it was set, in the log; the client is told as before
                // (FEEDBACK108.md, Q-1685, and its review; branch feedback107-109).
                crate::httpd::log_refused_stream(&method, &url, "HTTP/2.0", 413, &crate::httpd::body_over(None, max_body, ""));
                let _ = send_simple(&mut respond, 413, "request body too large\n");
                return;
            }
            if body.is_empty() && recv_body.is_end_stream() {
                body = chunk.to_vec();
                break;
            }
            body.extend_from_slice(&chunk);
            let elapsed = body_started.elapsed();
            if elapsed > H2_SLOW && body.len() < (elapsed.as_secs_f64() * 1024.0) as usize {
                let _ = send_simple(&mut respond, 408, "request took too long\n");
                return;
            }
            if recv_body.is_end_stream() {
                break;
            }
            let _ = recv_body.flow_control().release_capacity(chunk.len());
        }
        held.fit(body.len());
    }
    let body = if body.is_empty() || !has_ce {
        body
    } else {
        match crate::httpd::decode_gzip_body(&mut hs, body, max_body) {
            Ok(b) => b,
            Err((status, msg)) => {
                if msg == crate::httpd::DECOMPRESSED_TOO_LARGE {
                    crate::httpd::log_refused_stream(&method, &url, "HTTP/2.0", status, &crate::httpd::body_over(None, max_body, " once decompressed"));
                }
                let _ = send_simple(&mut respond, status, &format!("{}\n", msg));
                return;
            }
        }
    };
    let req = crate::httpd::finish_request(method, url, hs, body, &peer_ip, "HTTP/2.0", tls);
    let direct = run_direct(
        &apps,
        start,
        req,
        // Counted among its connection's until its answer has been sent, streamed ones too.
        (respond, is_tls, active),
        |(mut respond, is_tls, active), rx| {
            tokio::spawn(async move {
                pump_h2_stream(&mut respond, rx, is_tls, active).await;
            });
        },
        |(respond, _, _), cx| respond.poll_reset(cx).map(|r| r.is_ok()),
    )
    .await;
    if let Some(DirectResult::Complete {
        stream: (mut respond, is_tls, _active),
        msg: OutMsg::Complete { status, headers, body, trailers },
    }) = direct
    {
        let Some(h2_resp) = build_h2_response(status, headers, is_tls) else {
            let _ = send_simple(&mut respond, 500, "invalid headers\n");
            return;
        };
        let end = body.is_empty() && trailers.is_empty();
        let Ok(mut send) = respond.send_response(h2_resp, end) else { return };
        if end {
            return;
        }
        if !body.is_empty() && !send_h2_body(&mut send, body, trailers.is_empty()).await {
            return;
        }
        if !trailers.is_empty() {
            let _ = send.send_trailers(to_trailer_map(trailers));
        }
    }
}

async fn send_h2_body(send: &mut h2::SendStream<Bytes>, mut data: Bytes, end: bool) -> bool {
    if data.is_empty() {
        return !end || send.send_data(Bytes::new(), true).is_ok();
    }
    while !data.is_empty() {
        let mut avail = send.capacity();
        if avail == 0 {
            send.reserve_capacity(data.len().min(64 * 1024));
            let got = tokio::time::timeout(H2_SLOW, std::future::poll_fn(|cx| send.poll_capacity(cx))).await;
            match got {
                Ok(Some(Ok(n))) if n > 0 => {
                    avail = n;
                }
                _ => {
                    send.send_reset(h2::Reason::CANCEL);
                    return false;
                }
            }
        }
        let take = data.len().min(avail).min(64 * 1024);
        let piece = data.split_to(take);
        if send.send_data(piece, end && data.is_empty()).is_err() {
            return false;
        }
    }
    true
}

/// Small frames of a stream sent one after another. Clients count those they have not read yet, and
/// some (Rust's `h2`) end the connection past a hundred:
/// taken as fast as a program sends them, pieces of six bytes went out in a frame each
/// (FEEDBACK143.md, Q-2304; branch h2-waits).
#[derive(Default)]
struct Tiny {
    last: Option<std::time::Instant>,
    run: u32,
}

impl Tiny {
    /// Whether a frame of `n` bytes is to wait a moment for more: it is small, and more than a few
    /// such have just gone, each within a millisecond of the one before.
    fn wait(&mut self, n: usize) -> bool {
        const SMALL: usize = 256;
        const FEW: u32 = 16;
        if n >= SMALL {
            self.run = 0;
            return false;
        }
        let now = std::time::Instant::now();
        let quick = self.last.replace(now).is_some_and(|l| now - l < Duration::from_millis(1));
        self.run = if quick { (self.run + 1).min(FEW) } else { 0 };
        self.run == FEW
    }
}

async fn pump_h2_stream(
    respond: &mut h2::server::SendResponse<Bytes>,
    mut rx: OutRx,
    is_tls: bool,
    mut active: ActiveStreamGuard,
) {
    let mut first = rx.recv().await;
    if let Some(OutMsg::Waits) = first {
        active.owe(false);
        first = tokio::select! {
            m = rx.recv() => m,
            _ = std::future::poll_fn(|cx| respond.poll_reset(cx)) => return,
            _ = stopped() => return,
        };
        active.owe(true);
    }
    match first {
        Some(OutMsg::Complete { status, headers, body, trailers }) => {
            let Some(h2_resp) = build_h2_response(status, headers, is_tls) else {
                let _ = send_simple(respond, 500, "invalid headers\n");
                return;
            };
            let end = body.is_empty() && trailers.is_empty();
            let Ok(mut send) = respond.send_response(h2_resp, end) else { return };
            if end {
                return;
            }
            if !body.is_empty() && !send_h2_body(&mut send, body, trailers.is_empty()).await {
                return;
            }
            if !trailers.is_empty() {
                let _ = send.send_trailers(to_trailer_map(trailers));
            }
        }
        Some(OutMsg::Head { status, headers, end }) => {
            let Some(h2_resp) = build_h2_response(status, headers, is_tls) else {
                let _ = send_simple(respond, 500, "invalid headers\n");
                return;
            };
            let Ok(mut send) = respond.send_response(h2_resp, end) else { return };
            if end {
                return;
            }
            let mut sent_end = false;
            let mut tiny = Tiny::default();
            loop {
                // A client that goes while nothing is sent (an event stream) is seen at once, not at
                // the next piece (FEEDBACK143.md, Q-2305; branch h2-waits).
                let next = tokio::select! {
                    biased;
                    next = rx.recv() => next,
                    _ = std::future::poll_fn(|cx| send.poll_reset(cx)) => return,
                };
                let Some(msg) = next else { break };
                match msg {
                    OutMsg::Abort => {
                        send.send_reset(h2::Reason::INTERNAL_ERROR);
                        return;
                    }
                    OutMsg::Data(bytes) => {
                        let mut buf: Vec<u8> = Vec::from(bytes);
                        buf.reserve(rx.waiting().min(64 << 10));
                        let mut pending_trailers = None;
                        let mut aborted = false;
                        let mut disconnected = false;
                        let mut waited = false;
                        while buf.len() < 64 * 1024 {
                            match rx.try_recv() {
                                Ok(OutMsg::Data(more)) => {
                                    if !more.is_empty() {
                                        buf.extend_from_slice(&more);
                                    }
                                }
                                Ok(OutMsg::Trailers(ts)) => {
                                    pending_trailers = Some(ts);
                                    break;
                                }
                                Ok(OutMsg::Abort) => {
                                    aborted = true;
                                    break;
                                }
                                Ok(_) => {}
                                Err(mpsc::error::TryRecvError::Disconnected) => {
                                    disconnected = true;
                                    break;
                                }
                                Err(mpsc::error::TryRecvError::Empty) => {
                                    if waited || !tiny.wait(buf.len()) {
                                        break;
                                    }
                                    waited = true;
                                    tokio::time::sleep(Duration::from_millis(1)).await;
                                    // The next one is quick when it comes soon after this has gone.
                                    tiny.last = Some(std::time::Instant::now());
                                }
                            }
                        }
                        if aborted {
                            if !buf.is_empty() {
                                let _ = send_h2_body(&mut send, Bytes::from(buf), false).await;
                            }
                            send.send_reset(h2::Reason::INTERNAL_ERROR);
                            return;
                        }
                        if !buf.is_empty() {
                            let finish = pending_trailers.is_none() && disconnected;
                            if !send_h2_body(&mut send, Bytes::from(buf), finish).await {
                                return;
                            }
                            if finish {
                                sent_end = true;
                                break;
                            }
                        }
                        if let Some(ts) = pending_trailers {
                            let _ = send.send_trailers(to_trailer_map(ts));
                            sent_end = true;
                            break;
                        }
                        if disconnected {
                            break;
                        }
                    }
                    OutMsg::Trailers(ts) => {
                        let _ = send.send_trailers(to_trailer_map(ts));
                        sent_end = true;
                        break;
                    }
                    OutMsg::Head { .. } | OutMsg::Complete { .. } | OutMsg::Waits => {}
                }
            }
            if !sent_end {
                let _ = send.send_data(Bytes::new(), true);
            }
        }
        Some(OutMsg::Abort) => {
            respond.send_reset(h2::Reason::INTERNAL_ERROR);
        }
        _ => {
            let _ = send_simple(respond, 500, "internal error\n");
        }
    }
}

fn send_simple(respond: &mut h2::server::SendResponse<Bytes>, status: u16, body: &str) -> Result<(), h2::Error> {
    let resp = http::Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .header("content-length", body.len().to_string())
        .body(())
        .unwrap();
    let mut send = respond.send_response(resp, body.is_empty())?;
    if !body.is_empty() {
        send.send_data(Bytes::copy_from_slice(body.as_bytes()), true)?;
    }
    Ok(())
}

#[cfg(unix)]
type Pipe = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
type Pipe = std::net::TcpStream;

#[cfg(unix)]
fn local_pair() -> std::io::Result<(Pipe, Pipe)> {
    use std::os::fd::AsRawFd;
    let pair = std::os::unix::net::UnixStream::pair()?;
    // macOS gives 8 KB, and a large file went through in as many turns: a quarter slower than
    // read whole into memory, as it was (FEEDBACK143.md, Q-2304; branch h2-waits).
    let size: libc::c_int = 256 << 10;
    for s in [&pair.0, &pair.1] {
        for opt in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
            // SAFETY: an open socket and an int of the size said. Refused, it works as it did.
            unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, opt, (&raw const size).cast(), std::mem::size_of::<libc::c_int>() as libc::socklen_t) };
        }
    }
    Ok(pair)
}

#[cfg(not(unix))]
fn local_pair() -> std::io::Result<(Pipe, Pipe)> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")?;
    let ours = std::net::TcpStream::connect(l.local_addr()?)?;
    loop {
        let (theirs, from) = l.accept()?;
        if from == ours.local_addr()? {
            return Ok((ours, theirs));
        }
    }
}

#[cfg(unix)]
fn ours_to_tcp(s: Pipe) -> std::net::TcpStream {
    crate::httpd::local_as_tcp(s)
}

#[cfg(not(unix))]
fn ours_to_tcp(s: Pipe) -> std::net::TcpStream {
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    // Q-2306 (FEEDBACK143.md; branch h2-waits): with no event loop to give a request to, as when the
    // server is stopping and they have ended, it is answered where it is; and one whose client went
    // as it waited to be given does not run.
    #[test]
    fn a_request_given_to_no_loop_is_answered_here() {
        let run = || {
            let d = std::env::temp_dir().join(format!("quillo-h2srv-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            let path = d.join("main.qwe");
            std::fs::write(&path, "let ran = 0\nroute writes GET /n {\n    ran = ran + 1\n    return str(ran)\n}\nroute GET /s = stream((send) => { for i in range(3) { send(repeat(str(i), 9000)) } })\n").unwrap();
            let mut interp = crate::Interp::new(&d);
            let shared = interp.shared.clone();
            interp.load_file(&path).map_err(|e| e.to_string()).unwrap();
            let app = App::new(crate::server::Loaded::Ready(interp), shared, &path, &d, false);
            app.shared().gil.release();
            let apps = [Arc::new(app)];
            let ask = |url: &str, method: &str| HttpRequest { method: method.into(), url: url.into(), headers: Vec::new(), body: Vec::new(), remote: "127.0.0.1".into() };
            static SENT: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
            let sends: fn((), OutRx) = |(), mut rx| {
                tokio::spawn(async move {
                    while let Some(m) = rx.recv().await {
                        if let OutMsg::Data(b) = m {
                            SENT.lock().unwrap().extend_from_slice(&b);
                        }
                    }
                });
            };
            let (here, back, lost): (Gone<()>, Gone<()>, Gone<()>) = (|_, _| Poll::Pending, |_, _| Poll::Ready(true), |_, _| Poll::Ready(false));
            let body = |r: Option<DirectResult<()>>| match r {
                Some(DirectResult::Complete { msg: OutMsg::Complete { status, body, .. }, .. }) => Some((status, String::from_utf8(body.to_vec()).unwrap())),
                _ => None,
            };
            crate::driver::runtime().block_on(async {
                assert_eq!(body(run_on_loop(&apps, 0, ask("/n", "GET"), (), sends, here).await), Some((200, "1".into())));
                assert_eq!(body(run_on_loop(&apps, 0, ask("/n", "GET"), (), sends, back).await), None);
                assert_eq!(body(run_on_loop(&apps, 0, ask("/n", "GET"), (), sends, lost).await), None);
                assert_eq!(body(run_on_loop(&apps, 0, ask("/n", "GET"), (), sends, here).await), Some((200, "2".into())));
                assert!(matches!(run_on_loop(&apps, 0, ask("/s", "GET"), (), sends, here).await, Some(DirectResult::Streamed)));
                for _ in 0..500 {
                    if SENT.lock().unwrap().len() == 27_000 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert_eq!(*SENT.lock().unwrap(), [vec![b'0'; 9000], vec![b'1'; 9000], vec![b'2'; 9000]].concat());
            });
            // A wait with no runtime of this thread's: on the drivers'.
            assert_eq!(wait_here(async { 7 }), 7);
            let _ = std::fs::remove_dir_all(&d);
        };
        std::thread::Builder::new().stack_size(crate::server::WORKER_STACK).spawn(run).unwrap().join().unwrap();
    }

    // Q-2312 (FEEDBACK144.md; branch half-saved): what an answer begins with has an end, also while
    // the program goes on making more, and the rest stays in order.
    #[test]
    fn what_an_answer_begins_with_has_an_end() {
        let data = |n: usize| OutMsg::Data(Bytes::from(vec![b'x'; n]));
        let got = |ms: Vec<OutMsg>, end: bool| {
            let (tx, mut rx) = out_queue();
            for m in ms {
                assert!(tx.send(m));
            }
            let tx = (!end).then_some(tx);
            let q = rx.queued();
            let mut left = 0;
            while let Ok(m) = rx.try_recv() {
                left += if let OutMsg::Data(b) = m { b.len() } else { 0 };
            }
            drop(tx);
            (q.buf.len(), q.trailers.map(|t| t.len()), q.aborted, q.done, left)
        };
        assert_eq!(got(vec![], false), (0, None, false, false, 0));
        assert_eq!(got(vec![], true), (0, None, false, true, 0));
        assert_eq!(got(vec![data(0), data(5)], true), (5, None, false, true, 0));
        assert_eq!(got(vec![data(JOINED - 1)], true), (JOINED - 1, None, false, true, 0));
        assert_eq!(got(vec![data(JOINED - 1), data(9)], false), (JOINED + 8, None, false, false, 0));
        // Full: its end is read after it.
        assert_eq!(got(vec![data(JOINED)], true), (JOINED, None, false, false, 0));
        assert_eq!(got(vec![data(JOINED), data(7)], true), (JOINED, None, false, false, 7));
        assert_eq!(got(vec![data(JOINED + 1), data(7)], false), (JOINED + 1, None, false, false, 7));
        assert_eq!(got((0..100).map(|_| data(1000)).collect(), true), (66_000, None, false, false, 34_000));
        assert_eq!(got(vec![data(3), OutMsg::Trailers(vec![("a".into(), "b".into())])], true), (3, Some(1), false, true, 0));
        assert_eq!(got(vec![data(3), OutMsg::Waits, data(4), OutMsg::Abort], true), (7, None, true, false, 0));
        // A program that makes a piece for each one taken.
        let (tx, mut rx) = out_queue();
        let made = std::thread::spawn(move || {
            let mut n = 0;
            while n < 2000 && !tx.room.closed() {
                if tx.room.fits(65536 + MESSAGE, AHEAD) {
                    tx.send(OutMsg::Data(Bytes::from(vec![b'x'; 65536])));
                    n += 1;
                }
            }
            n
        });
        while rx.rx.is_empty() {
            std::thread::yield_now();
        }
        assert_eq!(rx.queued().buf.len(), 65536);
        drop(rx);
        assert!(made.join().unwrap() < 2000);
    }
}
