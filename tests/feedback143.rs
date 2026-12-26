//! HTTP/2 and HTTP/3 beside HTTP/1.1 (FEEDBACK143.md; branch h2-waits): an answer made no faster
//! than its client takes it (Q-2304), a request whose client left before its turn (Q-2305), many
//! waiting at once (Q-2306), a silent connection (Q-2307), and a stop with requests in progress
//! (Q-2308). Each is asked over both. `QUILLO_TEST_BIN` runs another build's `quillo`.
#![cfg(feature = "realtime")]
#![allow(deprecated)]

mod support;

use bytes::{Buf, Bytes};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_rustls::rustls;

const PROGRAM: &str = r#"
db.open("app.db")
db.exec("create table if not exists notes (t text)")
let made = 0
let ran = 0
let kept = crypto.hash_password("right")
route GET / = "home"
route GET /big = file("big.bin")
route GET /page/n:int = repeat("0123456789", n)
route writes GET /made-of/n:int = stream((send) => {
    made = 0
    for i in range(n) {
        send(repeat(str(i % 10), 65536))
        made = made + 1
    }
})
route GET /made = str(made)
route GET /small = stream((send) => { for i in range(20000) { send(`${i},`) } })
route writes GET /held = stream((send) => {
    db.transaction(() => {
        db.exec("insert into notes (t) values ('held')")
        for i in range(600) { send(repeat("h", 65536)) }
    })
})
route GET /ticks = events((send) => {
    for i in range(600) {
        send(i)
        sleep(500)
    }
})
route GET /wait/ms:int/n:int {
    sleep(ms)
    `waited ${n}`
}
route GET /both/n:int {
    let r = parallel(() => { sleep(50)
        n }, () => { sleep(50)
        n + 1 })
    `both ${r[0]} ${r[1]}`
}
route GET /parts/n:int = stream((send) => {
    send(`a${n} `)
    sleep(50)
    send(`b${n}`)
})
route POST /note/n:int {
    db.exec("insert into notes (t) values (?)", str(n))
    `noted ${n}`
}
route GET /notes = str(db.one("select count(*) as n from notes").n)
route GET /check/p:str = crypto.verify_password(p, kept) ? "yes" : "no"
fn work() {
    let t = 0
    for i in range(3000000) { t = (t * 31 + i) % 1000003 }
    ran = ran + 1
    str(t)
}
route writes GET /busy = work()
route GET /long {
    let t = 0
    for i in range(120000000) { t = (t * 31 + i) % 1000003 }
    return str(t)
}
route POST /busy = work()
route GET /ran = str(ran)
"#;

fn folder(name: &str) -> PathBuf {
    let d = support::temp_dir(&format!("feedback143-{}", name));
    std::fs::write(d.join("main.qwe"), PROGRAM).unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
    d
}

fn start(d: &Path, env: &[(&str, &str)], extra: &[&str]) -> (support::Guard, u16) {
    let log = std::fs::File::create(d.join("log")).unwrap();
    let mut child: Child = Command::new(std::env::var_os("QUILLO_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into()))
        .current_dir(d)
        .args(["run", "--port", "0", "--https", "--tls-cert", "cert.pem", "--tls-key", "key.pem"])
        .args(extra)
        .arg("main.qwe")
        .env("QUILLO_SECRET", "a secret for the tests, long enough")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .expect("start quillo");
    let port = support::port_in_log(&mut child, &d.join("log"), Duration::from_secs(60));
    (support::Guard(child), port)
}

#[derive(Debug)]
struct NoVerify;

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

fn tls(alpn: &[u8]) -> rustls::ClientConfig {
    let mut cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify))
        .with_no_client_auth();
    cfg.alpn_protocols = vec![alpn.to_vec()];
    cfg
}

fn endpoint() -> quinn::Endpoint {
    let cfg = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(tls(b"h3")).unwrap()));
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(cfg);
    ep
}

async fn quic(ep: &quinn::Endpoint, port: u16) -> quinn::Connection {
    // The UDP port is said after the TCP one: tried until it answers.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let c = ep.connect(format!("127.0.0.1:{}", port).parse().unwrap(), "localhost").unwrap();
        match tokio::time::timeout(Duration::from_secs(5), c).await {
            Ok(Ok(c)) => return c,
            e => assert!(Instant::now() < deadline, "no HTTP/3 connection: {:?}", e.map(|r| r.map(|_| ()))),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    H2,
    H3,
}
const BOTH: [Over; 2] = [Over::H2, Over::H3];

/// A client's connection; dropped, it is closed.
enum Client {
    H2 { send: h2::client::SendRequest<Bytes>, conn: tokio::task::JoinHandle<()> },
    H3 { send: h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>, conn: quinn::Connection, _ep: quinn::Endpoint },
}

impl Drop for Client {
    fn drop(&mut self) {
        match self {
            Client::H2 { conn, .. } => conn.abort(),
            Client::H3 { conn, .. } => conn.close(0x100u32.into(), b""),
        }
    }
}

/// An answer whose head may not have come, and whose body is not read until it is asked for.
enum Asked {
    H2 { answer: Option<h2::client::ResponseFuture>, body: Option<h2::RecvStream>, send: h2::SendStream<Bytes> },
    H3(h3::client::RequestStream<h3_quinn::BidiStream<Bytes>, Bytes>),
}

impl Client {
    async fn open(over: Over, port: u16) -> Client {
        match over {
            Over::H2 => {
                let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
                let tls = tokio_rustls::TlsConnector::from(Arc::new(tls(b"h2"))).connect(name, tcp).await.unwrap();
                let (send, conn) = h2::client::handshake(tls).await.unwrap();
                Client::H2 { send, conn: tokio::spawn(async move { let _ = conn.await; }) }
            }
            Over::H3 => {
                let ep = endpoint();
                let conn = quic(&ep, port).await;
                let (mut driver, send) = h3::client::new(h3_quinn::Connection::new(conn.clone())).await.unwrap();
                tokio::spawn(async move { let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await; });
                Client::H3 { send, conn, _ep: ep }
            }
        }
    }

    async fn ask(&self, method: &str, path: &str) -> Asked {
        let req = http::Request::builder().method(method).uri(format!("https://localhost{}", path)).header("origin", "https://localhost").body(()).unwrap();
        match self {
            Client::H2 { send, .. } => {
                let mut send = send.clone().ready().await.unwrap();
                let (answer, send) = send.send_request(req, true).unwrap();
                Asked::H2 { answer: Some(answer), body: None, send }
            }
            Client::H3 { send, .. } => {
                let mut s = send.clone().send_request(req).await.unwrap();
                // Answered already, a server may want no more of the request, by H3_NO_ERROR.
                let _ = s.finish().await;
                Asked::H3(s)
            }
        }
    }

    /// The whole answer, 60 s at most.
    async fn get(&self, path: &str) -> String {
        let go = async {
            let mut a = self.ask("GET", path).await;
            assert_eq!(a.head().await, Ok(200), "{}", path);
            String::from_utf8(a.rest().await.expect(path)).unwrap()
        };
        tokio::time::timeout(Duration::from_secs(60), go).await.unwrap_or_else(|_| panic!("no answer to {} in 60 s", path))
    }

    /// Closes it, its requests as they are.
    async fn lost(mut self) {
        if let Client::H2 { conn, .. } = &mut self {
            conn.abort();
            let _ = conn.await;
        }
    }

    /// Done when the server has closed the connection.
    async fn closed(&mut self) {
        match self {
            Client::H2 { conn, .. } => {
                let _ = conn.await;
            }
            Client::H3 { conn, .. } => {
                conn.closed().await;
            }
        }
    }
}

impl Asked {
    async fn head(&mut self) -> Result<u16, String> {
        match self {
            Asked::H2 { answer, body, .. } => {
                let r = answer.take().expect("asked once").await.map_err(|e| e.to_string())?;
                let status = r.status().as_u16();
                *body = Some(r.into_body());
                Ok(status)
            }
            Asked::H3(s) => Ok(s.recv_response().await.map_err(|e| e.to_string())?.status().as_u16()),
        }
    }

    /// The next piece of the body; None at its end.
    async fn piece(&mut self) -> Result<Option<Vec<u8>>, String> {
        match self {
            Asked::H2 { body, .. } => {
                let b = body.as_mut().expect("its head came");
                match b.data().await {
                    None => Ok(None),
                    Some(Err(e)) => Err(e.to_string()),
                    Some(Ok(p)) => {
                        let _ = b.flow_control().release_capacity(p.len());
                        Ok(Some(p.to_vec()))
                    }
                }
            }
            Asked::H3(s) => match s.recv_data().await {
                Ok(Some(mut p)) => Ok(Some(p.copy_to_bytes(p.remaining()).to_vec())),
                Ok(None) => Ok(None),
                Err(e) => Err(e.to_string()),
            },
        }
    }

    async fn rest(&mut self) -> Result<Vec<u8>, String> {
        let mut all = Vec::new();
        while let Some(p) = self.piece().await? {
            all.extend_from_slice(&p);
        }
        Ok(all)
    }

    /// The client wants no more of it.
    fn take_back(&mut self) {
        match self {
            Asked::H2 { send, .. } => send.send_reset(h2::Reason::CANCEL),
            Asked::H3(s) => {
                s.stop_sending(h3::error::Code::H3_REQUEST_CANCELLED);
            }
        }
    }
}

fn on<F: std::future::Future<Output = ()>>(f: F) {
    tokio::runtime::Runtime::new().unwrap().block_on(f)
}

/// What `path` counts, once it has not changed for a second and a half.
async fn settled(c: &Client, path: &str) -> usize {
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut last = (c.get(path).await, Instant::now());
    while last.1.elapsed() < Duration::from_millis(1500) {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let now = c.get(path).await;
        if now != last.0 {
            last = (now, Instant::now());
        }
        assert!(Instant::now() < deadline, "{} goes on changing", path);
    }
    last.0.parse().unwrap()
}

/// The text `/made-of/n` sends.
fn made_of(n: usize) -> Vec<u8> {
    (0..n).flat_map(|i| std::iter::repeat_n(b'0' + (i % 10) as u8, 65536)).collect()
}

/// Q-2304: a stream runs no further ahead of its client than its buffers hold, a few MB of 39, and
/// the client that then reads has every byte of it.
#[test]
fn a_stream_waits_for_its_client() {
    for over in BOTH {
        let d = folder(&format!("unread-{:?}", over));
        let (_g, port) = start(&d, &[], &[]);
        on(async {
            let (a, b) = (Client::open(over, port).await, Client::open(over, port).await);
            let mut unread = a.ask("GET", "/made-of/600").await;
            assert_eq!(unread.head().await, Ok(200));
            let ahead = settled(&b, "/made").await;
            assert!((1..200).contains(&ahead), "{:?}: {} of 600 pieces made for a client that read none", over, ahead);
            let all = unread.rest().await.unwrap();
            assert!(all == made_of(600), "{:?}: {} bytes came", over, all.len());
            assert_eq!(b.get("/made").await, "600");
        });
    }
}

/// Q-2304: the same stream, its client gone: it ends there.
#[test]
fn a_stream_ends_as_its_client_leaves() {
    for over in BOTH {
        let d = folder(&format!("left-{:?}", over));
        let (_g, port) = start(&d, &[], &[]);
        on(async {
            let (a, b) = (Client::open(over, port).await, Client::open(over, port).await);
            let mut unread = a.ask("GET", "/made-of/600").await;
            assert_eq!(unread.head().await, Ok(200));
            settled(&b, "/made").await;
            unread.take_back();
            // What came unread is let go, and with it the connection's room.
            drop(unread);
            let left = settled(&b, "/made").await;
            assert!(left < 300, "{:?}: {} of 600 pieces made", over, left);
            // Its connection goes on.
            assert_eq!(a.get("/").await, "home");
        });
    }
}

/// Q-2304: pieces of every size come whole and in order: 20,000 small ones, one, none.
#[test]
fn streams_of_small_pieces_and_none_come_whole() {
    for over in BOTH {
        let d = folder(&format!("small-{:?}", over));
        let (_g, port) = start(&d, &[], &[]);
        on(async {
            let a = Client::open(over, port).await;
            let small: String = (0..20000).map(|i| format!("{},", i)).collect();
            assert!(a.get("/small").await == small);
            assert!(a.get("/made-of/1").await.into_bytes() == made_of(1));
            assert_eq!(a.get("/made-of/0").await, "");
            assert!(a.get("/made-of/4").await.into_bytes() == made_of(4));
        });
    }
}

/// The server's memory in KB.
#[cfg(unix)]
fn rss(pid: u32) -> i64 {
    let out = Command::new("ps").args(["-o", "rss=", "-p", &pid.to_string()]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

/// Q-2304: a file is read as its client takes it, not whole into memory; then every byte comes.
#[cfg(unix)]
#[test]
fn a_file_waits_for_its_client() {
    for over in BOTH {
        let d = folder(&format!("file-{:?}", over));
        let bytes: Vec<u8> = (0..(64usize << 20) / 4).flat_map(|i| (i as u32).wrapping_mul(2_654_435_761).to_le_bytes()).collect();
        std::fs::write(d.join("big.bin"), &bytes).unwrap();
        let (g, port) = start(&d, &[], &[]);
        on(async {
            let (a, b) = (Client::open(over, port).await, Client::open(over, port).await);
            assert_eq!(b.get("/").await, "home");
            let before = rss(g.0.id());
            let mut unread = a.ask("GET", "/big").await;
            assert_eq!(unread.head().await, Ok(200));
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert_eq!(b.get("/").await, "home");
            let grew = rss(g.0.id()) - before;
            assert!(grew < 32 << 10, "{:?}: {} KB more for a file of 65,536 KB that no one reads", over, grew);
            assert!(unread.rest().await.unwrap() == bytes, "{:?}: the file came otherwise", over);
        });
    }
}

/// Q-2304: inside a SQLite transaction, which holds every request up, the wait for a client is
/// short, and the transaction is rolled back.
#[test]
fn an_unread_stream_in_a_sqlite_transaction_lets_go() {
    for over in BOTH {
        let d = folder(&format!("held-{:?}", over));
        let (_g, port) = start(&d, &[], &[]);
        on(async {
            let (a, b) = (Client::open(over, port).await, Client::open(over, port).await);
            let mut unread = a.ask("GET", "/held").await;
            let _ = unread.head().await;
            assert_eq!(b.get("/notes").await, "0", "{:?}", over);
            let cut = unread.rest().await;
            assert!(cut.as_ref().map_or(true, |b| b.len() < 600 * 65536), "{:?}: cut off, as over HTTP/1.1", over);
            assert_eq!(b.get("/notes").await, "0", "{:?}", over);
        });
    }
}

/// Q-2305: requests that wait their turn are let go when their client leaves (one that may change
/// something runs all the same) or takes them back (that one too).
#[test]
fn requests_whose_client_left_do_not_run() {
    for over in BOTH {
        for (method, back, runs) in [("GET", false, false), ("GET", true, false), ("POST", true, false), ("POST", false, true)] {
            let d = folder(&format!("gone-{:?}-{}-{}", over, method, back));
            let (_g, port) = start(&d, &[], &[]);
            on(async {
                let (a, b) = (Client::open(over, port).await, Client::open(over, port).await);
                assert_eq!(b.get("/ran").await, "0");
                // The one before them computes for as long as 40 of them.
                let mut long = a.ask("GET", "/long").await;
                let mut asked = Vec::new();
                for _ in 0..16 {
                    asked.push(a.ask(method, "/busy").await);
                }
                if runs {
                    // All are there: they were sent before its answer came.
                    long.head().await.unwrap();
                } else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                if back {
                    asked.iter_mut().for_each(Asked::take_back);
                } else {
                    // The connection first: a request dropped on an open one is taken back.
                    a.lost().await;
                }
                let ran = settled(&b, "/ran").await;
                let said = format!("{:?} {}, taken back {}: {} of 16 ran", over, method, back, ran);
                assert!(if runs { ran == 16 } else { ran < 6 }, "{}", said);
            });
        }
    }
}

/// Q-2306: 600 event streams open, over 5 connections: every other request is answered still, those
/// that wait too, and each gets its own answer.
#[test]
fn many_waiting_requests_hold_up_no_other() {
    for over in BOTH {
        let d = folder(&format!("many-{:?}", over));
        let (_g, port) = start(&d, &[], &["--max-connections", "1000"]);
        on(async {
            let mut held = Vec::new();
            for _ in 0..5 {
                let c = Client::open(over, port).await;
                let mut streams = Vec::new();
                for _ in 0..120 {
                    streams.push(c.ask("GET", "/ticks").await);
                }
                held.push((c, streams));
            }
            for (_, streams) in &mut held {
                for s in streams {
                    // Its first event may come in two pieces: a QUIC packet ends where it is full.
                    let first = tokio::time::timeout(Duration::from_secs(60), async {
                        assert_eq!(s.head().await, Ok(200));
                        let mut got = Vec::new();
                        while got.len() < 9 {
                            got.extend(s.piece().await.unwrap().unwrap());
                        }
                        got
                    });
                    assert_eq!(first.await.expect("a stream did not begin")[..9], *b"data: 0\n\n");
                }
            }
            let c = Arc::new(Client::open(over, port).await);
            assert_eq!(c.get("/").await, "home");
            let mut tasks = Vec::new();
            for n in 0..100 {
                let c = c.clone();
                tasks.push(tokio::spawn(async move {
                    match n % 5 {
                        0 => assert_eq!(c.get(&format!("/wait/50/{}", n)).await, format!("waited {}", n)),
                        1 => assert_eq!(c.get(&format!("/both/{}", n)).await, format!("both {} {}", n, n + 1)),
                        2 => assert_eq!(c.get(&format!("/parts/{}", n)).await, format!("a{} b{}", n, n)),
                        3 => assert_eq!(c.get(&format!("/check/{}", if n % 2 == 0 { "right" } else { "wrong" })).await, if n % 2 == 0 { "yes" } else { "no" }),
                        _ => {
                            let mut a = c.ask("POST", &format!("/note/{}", n)).await;
                            assert_eq!(a.head().await, Ok(200));
                            assert_eq!(a.rest().await.unwrap(), format!("noted {}", n).into_bytes());
                        }
                    }
                }));
            }
            for t in tasks {
                t.await.unwrap();
            }
            assert_eq!(c.get("/notes").await, "20");
            // A stream longer than its buffers, on an event loop: waited for there too.
            assert!(c.get("/made-of/100").await.into_bytes() == made_of(100));
            // On a connection of its own: unread, it takes all the room its connection has.
            let u = Client::open(over, port).await;
            let mut unread = u.ask("GET", "/made-of/600").await;
            assert_eq!(unread.head().await, Ok(200));
            let ahead = settled(&c, "/made").await;
            assert!((1..200).contains(&ahead), "{:?}: {} of 600 pieces made", over, ahead);
        });
    }
}

/// Q-2306: more at once than a loop takes (2,048): the rest wait their turn, and each is answered.
#[test]
fn more_waiting_requests_than_a_loop_takes_are_all_answered() {
    let d = folder("handed");
    let (_g, port) = start(&d, &[], &[]);
    on(async {
        let mut clients = Vec::new();
        for _ in 0..18 {
            clients.push(Arc::new(Client::open(Over::H2, port).await));
        }
        let mut tasks = Vec::new();
        for n in 0..18 * 125 {
            let c = clients[n % 18].clone();
            tasks.push(tokio::spawn(async move { assert_eq!(c.get(&format!("/wait/2000/{}", n)).await, format!("waited {}", n)) }));
        }
        for t in tasks {
            t.await.unwrap();
        }
    });
}

/// Q-2306: passwords checked at once leave the server to its other visitors: a page asked for
/// after 16 of them comes before most of theirs.
#[test]
fn password_checks_hold_up_no_other() {
    for over in BOTH {
        let d = folder(&format!("hash-{:?}", over));
        let (_g, port) = start(&d, &[], &[]);
        on(async {
            let c = Arc::new(Client::open(over, port).await);
            let v = Client::open(over, port).await;
            assert_eq!(v.get("/").await, "home");
            let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let checks: Vec<_> = (0..64)
                .map(|n| {
                    let (c, done) = (c.clone(), done.clone());
                    tokio::spawn(async move {
                        let (p, says) = if n % 2 == 0 { ("right", "yes") } else { ("Right", "no") };
                        assert_eq!(c.get(&format!("/check/{}", p)).await, says);
                        done.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    })
                })
                .collect();
            while done.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let before = done.load(std::sync::atomic::Ordering::SeqCst);
            assert_eq!(v.get("/").await, "home");
            let meanwhile = done.load(std::sync::atomic::Ordering::SeqCst) - before;
            assert!(meanwhile < 32, "{:?}: a page waited for {} password checks", over, meanwhile);
            for t in checks {
                t.await.unwrap();
            }
        });
    }
}

/// Q-2307: a connection with nothing to answer is closed after the idle time, one that has asked
/// before too; one that asks now and then, or that an answer is still sent on, is kept.
#[test]
fn an_idle_connection_is_closed_and_a_used_one_kept() {
    for over in BOTH {
        let d = folder(&format!("idle-{:?}", over));
        let (_g, port) = start(&d, &[("QUILLO_IDLE_MS_FOR_TESTS", "1500")], &[]);
        on(async {
            let mut once = Client::open(over, port).await;
            assert_eq!(once.get("/").await, "home");
            let mut never = Client::open(over, port).await;
            let streaming = Client::open(over, port).await;
            let mut ticks = streaming.ask("GET", "/ticks").await;
            assert_eq!(ticks.head().await, Ok(200));
            // An answer the server is done with, that its client takes slowly.
            let slow = Client::open(over, port).await;
            let mut slowly = slow.ask("GET", "/made-of/30").await;
            assert_eq!(slowly.head().await, Ok(200));
            let used = Client::open(over, port).await;
            let kept = async {
                for _ in 0..14 {
                    assert_eq!(used.get("/").await, "home");
                    assert!(ticks.piece().await.unwrap().is_some());
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            };
            let closed = async {
                let both = async { tokio::join!(once.closed(), never.closed()) };
                tokio::time::timeout(Duration::from_secs(30), both).await.expect("an idle connection is still open after 30 s");
            };
            tokio::join!(kept, closed);
            assert!(slowly.rest().await.unwrap() == made_of(30), "{:?}: an answer was cut off", over);
        });
    }
}

/// Q-2307: over HTTP/3, a request whose head never ends is given up after 30 s, as HTTP/1.1's.
#[test]
fn an_http3_head_that_never_ends_is_given_up() {
    let d = folder("head");
    let (_g, port) = start(&d, &[], &[]);
    on(async {
        let ep = endpoint();
        let conn = quic(&ep, port).await;
        let mut control = conn.open_uni().await.unwrap();
        control.write_all(&[0x00, 0x04, 0x00]).await.unwrap();
        // A HEADERS frame said to be of 40 bytes, two of them sent.
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        send.write_all(&[0x01, 40, 0, 0]).await.unwrap();
        let from = Instant::now();
        let ended = tokio::time::timeout(Duration::from_secs(90), recv.read_to_end(1 << 16)).await;
        assert!(ended.is_ok(), "the server still waits for the head after 90 s");
        assert!(from.elapsed() > Duration::from_secs(20), "given up after {:?}", from.elapsed());
        assert!(conn.close_reason().is_none(), "its connection goes on");
    });
}

/// Q-2308: a stop waits for a request in progress, which is answered whole, and not for an event
/// stream or an open connection.
#[cfg(unix)]
#[test]
fn a_stop_waits_for_requests_in_progress() {
    for over in BOTH {
        let d = folder(&format!("stop-{:?}", over));
        let (mut g, port) = start(&d, &[], &[]);
        on(async {
            let (a, b, idle) = (Client::open(over, port).await, Client::open(over, port).await, Client::open(over, port).await);
            assert_eq!(idle.get("/").await, "home");
            let mut ticks = b.ask("GET", "/ticks").await;
            assert_eq!(ticks.head().await, Ok(200));
            let mut waits = a.ask("GET", "/wait/2000/7").await;
            let u = Client::open(over, port).await;
            let mut large = u.ask("GET", "/made-of/60").await;
            assert_eq!(large.head().await, Ok(200));
            tokio::time::sleep(Duration::from_millis(500)).await;
            // SAFETY: a signal to the server this test started.
            unsafe { libc::kill(g.0.id() as i32, libc::SIGTERM) };
            let answered = tokio::time::timeout(Duration::from_secs(30), async {
                assert_eq!(waits.head().await, Ok(200), "{:?}: cut off by the stop", over);
                waits.rest().await
            });
            assert_eq!(answered.await.expect("no answer"), Ok(b"waited 7".to_vec()), "{:?}", over);
            let _ = large.rest().await;
            let deadline = Instant::now() + Duration::from_secs(30);
            while g.0.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline, "{:?}: the server did not stop", over);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }
}

/// Q-2308: a page that waits for a change (up to 25 s, where its browser has no WebSocket) holds up
/// no stop, as over HTTP/1.1; found in review, where a stop took 23.6 s.
#[cfg(unix)]
#[test]
fn a_page_waiting_for_a_change_holds_up_no_stop() {
    for over in BOTH {
        let d = folder(&format!("stop-live-{:?}", over));
        let (mut g, port) = start(&d, &[], &[]);
        on(async {
            let c = Client::open(over, port).await;
            let now: serde_json::Value = serde_json::from_str(&c.get("/_quillo/live?since=0").await).unwrap();
            let mut waits = c.ask("GET", &format!("/_quillo/live?since={}&s={}", now["seq"], now["server"].as_str().unwrap())).await;
            tokio::time::timeout(Duration::from_millis(700), waits.head()).await.expect_err("it did not wait");
            // SAFETY: a signal to the server this test started.
            unsafe { libc::kill(g.0.id() as i32, libc::SIGTERM) };
            let from = Instant::now();
            while g.0.try_wait().unwrap().is_none() {
                assert!(from.elapsed() < Duration::from_secs(15), "{:?}: the stop waits for the page", over);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }
}

/// Q-2308: and one whose client leaves as it waits is let go of, others being answered.
#[test]
fn a_page_that_leaves_while_it_waits_is_let_go() {
    for over in BOTH {
        let d = folder(&format!("live-gone-{:?}", over));
        let (_g, port) = start(&d, &[], &[]);
        on(async {
            let c = Client::open(over, port).await;
            let now: serde_json::Value = serde_json::from_str(&c.get("/_quillo/live?since=0").await).unwrap();
            let mut waits = c.ask("GET", &format!("/_quillo/live?since={}&s={}", now["seq"], now["server"].as_str().unwrap())).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            waits.take_back();
            assert_eq!(c.get("/").await, "home");
            drop(waits);
            assert_eq!(c.get("/wait/200/3").await, "waited 3");
        });
    }
}

/// Q-2304: a whole answer of every size comes whole: at 16 KB HTTP/3 sends in another way, and in
/// pieces of 32 KB past it. One more or less, none, and one of several MB.
#[test]
fn whole_answers_of_every_size() {
    for over in BOTH {
        let d = folder(&format!("sizes-{:?}", over));
        let (_g, port) = start(&d, &[], &[]);
        on(async {
            let c = Client::open(over, port).await;
            for n in [0, 1, 1638, 1639, 3276, 3277, 6553, 6554, 400_000] {
                assert!(c.get(&format!("/page/{}", n)).await == "0123456789".repeat(n), "{:?}: {} bytes", over, n * 10);
            }
        });
    }
}

/// Q-2304: a client that takes nothing for 30 s is cut off, and what was made for it stops.
#[test]
fn a_client_that_takes_nothing_is_cut_off() {
    let waits: Vec<_> = BOTH
        .into_iter()
        .map(|over| {
            std::thread::spawn(move || {
                let d = folder(&format!("nothing-{:?}", over));
                let (_g, port) = start(&d, &[], &[]);
                on(async {
                    let (a, b) = (Client::open(over, port).await, Client::open(over, port).await);
                    // A stream, and a page made whole: each on a connection of its own.
                    let mut stream = a.ask("GET", "/made-of/600").await;
                    let mut page = b.ask("GET", "/page/2000000").await;
                    assert_eq!(stream.head().await, Ok(200));
                    assert_eq!(page.head().await, Ok(200));
                    tokio::time::sleep(Duration::from_secs(36)).await;
                    let c = Client::open(over, port).await;
                    assert!(c.get("/made").await.parse::<usize>().unwrap() < 200);
                    for (which, s) in [("stream", &mut stream), ("page", &mut page)] {
                        let got = tokio::time::timeout(Duration::from_secs(30), s.rest()).await.expect("neither more nor an end");
                        assert!(got.is_err(), "{:?}: the {} went on after 36 s: {} bytes", over, which, got.unwrap().len());
                    }
                });
            })
        })
        .collect();
    for w in waits {
        w.join().unwrap();
    }
}

/// Q-2307: an idle HTTP/2 client that does not even answer the server's GOAWAY is closed too.
#[test]
fn an_idle_client_that_answers_nothing_is_closed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let d = folder("mute");
    let (_g, port) = start(&d, &[("QUILLO_IDLE_MS_FOR_TESTS", "1000")], &[]);
    on(async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let mut t = tokio_rustls::TlsConnector::from(Arc::new(tls(b"h2"))).connect(name, tcp).await.unwrap();
        // The preface and empty settings, and never a word more, the PING after a GOAWAY included.
        t.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\x00\x00\x00\x04\x00\x00\x00\x00\x00").await.unwrap();
        let mut all = Vec::new();
        let end = tokio::time::timeout(Duration::from_secs(90), t.read_to_end(&mut all)).await;
        assert!(end.is_ok(), "still open after 90 s");
        // A GOAWAY (type 7) came first.
        let (mut at, mut types) = (0, Vec::new());
        while at + 9 <= all.len() {
            types.push(all[at + 3]);
            at += 9 + ((all[at] as usize) << 16 | (all[at + 1] as usize) << 8 | all[at + 2] as usize);
        }
        assert!(types.contains(&7), "{:?}", types);
    });
}
