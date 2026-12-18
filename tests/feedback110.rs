//! FEEDBACK110.md: the entry and exit points of 0.8.24 (branch feedback110).
//!
//! Q-1730 and Q-1731: HTTP/2 connections, h2c on a plain port and h2 over TLS, and TLS handshakes
//! in progress, are held to `--max-connections` (and `--connections-per-client`, the same place)
//! for as long as they last, and give their places back when they end. h2c gave its place back as
//! its preface was read, h2 over TLS and the handshakes never took one: 20 of 20 h2c and h2
//! connections, and 2,000 of 2,000 silent TLS ones, under `--max-connections 4`.
//!
//! Q-1732: HTTP/3 connections the same, from the end of their handshake, when their address is
//! proven (20 of 20 under `--max-connections 4`).

mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HOME: &str = "route GET / { return \"home\" }\nroute POST /up { sleep(1000)\n return `${len(request.body)}` }\nroute POST /echo { return request.body }\n";

fn folder(name: &str) -> PathBuf {
    let d = support::temp_dir(&format!("feedback110-{}", name));
    std::fs::write(d.join("main.qwe"), HOME).unwrap();
    d
}

/// `quillo run` on `d`'s main.qwe with `extra`, its log in `d/log`; its guard and port.
fn start(d: &Path, extra: &[&str]) -> (support::Guard, u16) {
    let log = std::fs::File::create(d.join("log")).unwrap();
    let mut child: Child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--no-wt", "--port", "0"])
        .args(extra)
        .arg(d.join("main.qwe"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .expect("start quillo");
    let port = support::port_in_log(&mut child, &d.join("log"), Duration::from_secs(60));
    (support::Guard(child), port)
}

/// `d/log` once it holds `said` (the log is written within about a second), 30 s at most.
fn log_says(d: &Path, said: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let log = std::fs::read_to_string(d.join("log")).unwrap_or_default();
        if log.contains(said) || Instant::now() > deadline {
            return log;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn tls_files(d: &Path) -> (String, String) {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
    (d.join("cert.pem").display().to_string(), d.join("key.pem").display().to_string())
}

#[derive(Debug)]
struct NoVerify;

impl tokio_rustls::rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        _: &[tokio_rustls::rustls::pki_types::CertificateDer<'_>],
        _: &tokio_rustls::rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: tokio_rustls::rustls::pki_types::UnixTime,
    ) -> Result<tokio_rustls::rustls::client::danger::ServerCertVerified, tokio_rustls::rustls::Error> {
        Ok(tokio_rustls::rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        _: &tokio_rustls::rustls::DigitallySignedStruct,
    ) -> Result<tokio_rustls::rustls::client::danger::HandshakeSignatureValid, tokio_rustls::rustls::Error> {
        Ok(tokio_rustls::rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        _: &tokio_rustls::rustls::DigitallySignedStruct,
    ) -> Result<tokio_rustls::rustls::client::danger::HandshakeSignatureValid, tokio_rustls::rustls::Error> {
        Ok(tokio_rustls::rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<tokio_rustls::rustls::SignatureScheme> {
        tokio_rustls::rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

fn tls_connector(alpn: &[u8]) -> tokio_rustls::TlsConnector {
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let mut cfg = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify))
        .with_no_client_auth();
    cfg.alpn_protocols = vec![alpn.to_vec()];
    tokio_rustls::TlsConnector::from(Arc::new(cfg))
}

/// An open connection, answered once and held: dropped, it ends.
enum Open {
    H2 { _send: h2::client::SendRequest<bytes::Bytes>, conn: tokio::task::JoinHandle<()> },
    Tls1 { _tls: Box<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> },
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Open::H2 { conn, .. } = self {
            conn.abort();
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    H2c,
    TlsH2,
    TlsH1,
}

/// A connection of `kind` that `GET /` is answered on ("home"), held open; None if the server
/// closed it as it came. Within 10 s either way.
async fn open(port: u16, kind: Kind) -> Option<Open> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let go = async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let (mut send, conn) = match kind {
            Kind::TlsH1 => {
                let mut tls = tls_connector(b"http/1.1").connect(name, tcp).await.ok()?;
                tls.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").await.ok()?;
                let mut got = Vec::new();
                let mut buf = [0u8; 512];
                while !got.ends_with(b"home") {
                    let n = tls.read(&mut buf).await.ok()?;
                    if n == 0 {
                        return None;
                    }
                    got.extend_from_slice(&buf[..n]);
                }
                return Some(Open::Tls1 { _tls: Box::new(tls) });
            }
            Kind::TlsH2 => {
                let tls = tls_connector(b"h2").connect(name, tcp).await.ok()?;
                let (send, conn) = h2::client::handshake(tls).await.ok()?;
                (send, tokio::spawn(async move { let _ = conn.await; }))
            }
            Kind::H2c => {
                let (send, conn) = h2::client::handshake(tcp).await.ok()?;
                (send, tokio::spawn(async move { let _ = conn.await; }))
            }
        };
        let req = http::Request::builder().method("GET").uri("http://localhost/").body(()).unwrap();
        let (answer, _) = send.send_request(req, true).ok()?;
        let answer = answer.await.ok()?;
        let mut body = answer.into_body();
        let mut got = Vec::new();
        while let Some(chunk) = body.data().await {
            let chunk = chunk.ok()?;
            got.extend_from_slice(&chunk);
            let _ = body.flow_control().release_capacity(chunk.len());
        }
        send = send.ready().await.ok()?;
        (got == b"home").then_some(Open::H2 { _send: send, conn })
    };
    tokio::time::timeout(Duration::from_secs(10), go).await.ok().flatten()
}

/// One of `kind` let in again once places were given back: tried until it is, 30 s at most.
async fn let_in_again(port: u16, kind: Kind) -> Open {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(o) = open(port, kind).await {
            return o;
        }
        assert!(Instant::now() < deadline, "{:?}: no place given back", kind);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `held` connections of `kind` take every place: one more of each kind is closed as it comes,
/// and once they end, their places are given back.
async fn held_to_the_limit(port: u16, kind: Kind, held: usize, others: &[Kind]) {
    // Tried until each is let in: the server may not have seen the end of a connection just ended
    // yet (as `support::listening`'s, which looks for the port), which holds its place till then.
    let mut open_now = Vec::new();
    for _ in 0..held {
        open_now.push(let_in_again(port, kind).await);
    }
    assert!(open(port, kind).await.is_none(), "{:?}: one more than {} let in", kind, held);
    for other in others {
        assert!(open(port, *other).await.is_none(), "{:?} let in while {} {:?} hold every place", other, held, kind);
    }
    drop(open_now);
    let back: Vec<Open> = {
        let mut v = Vec::new();
        for _ in 0..held {
            v.push(let_in_again(port, kind).await);
        }
        v
    };
    drop(back);
}

/// Q-1730, h2c: held for as long as they last, on a plain port, where an HTTP/1.1 connection is
/// then refused too; given back as they end.
#[test]
fn h2c_connections_are_held_to_the_limit_while_they_last() {
    let d = folder("h2c");
    let (_g, port) = start(&d, &["--max-connections", "3"]);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        held_to_the_limit(port, Kind::H2c, 3, &[]).await;
    });
    // And HTTP/1.1 with them: three h2c connections leave it no place.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let open_now: Vec<Open> = rt.block_on(async {
        let mut v = Vec::new();
        for _ in 0..3 {
            v.push(let_in_again(port, Kind::H2c).await);
        }
        v
    });
    let a = support::send_raw(port, "GET", "/", &[], "");
    assert_ne!(a.body, "home", "HTTP/1.1 let in past three h2c connections");
    drop(open_now);
    let deadline = Instant::now() + Duration::from_secs(30);
    while support::send_raw(port, "GET", "/", &[], "").body != "home" {
        assert!(Instant::now() < deadline, "HTTP/1.1 never let in again");
        std::thread::sleep(Duration::from_millis(100));
    }
    let said = "a connection is closed as it comes: 3 connections are open, the most --max-connections allows";
    let log = log_says(&d, said);
    assert!(log.contains(said), "{}", log);
}

/// Q-1730 and Q-1731 over TLS: h2 connections held for as long as they last; http/1.1 ones held
/// once, from before their handshake into the loop (three let in under a limit of three: not two);
/// each given back as it ends, and each kind leaves the other none.
#[test]
fn tls_connections_are_held_to_the_limit_from_their_handshake() {
    let d = folder("tls");
    let (cert, key) = tls_files(&d);
    let (_g, port) = start(&d, &["--https", "--no-http3", "--tls-cert", &cert, "--tls-key", &key, "--max-connections", "3"]);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        held_to_the_limit(port, Kind::TlsH2, 3, &[Kind::TlsH1]).await;
        held_to_the_limit(port, Kind::TlsH1, 3, &[Kind::TlsH2]).await;
        held_to_the_limit(port, Kind::TlsH2, 3, &[]).await;
    });
}

/// Q-1731: connections that never send a ClientHello hold their places through the handshake's
/// wait, and give them back when it ends (10 s) even while the client keeps them open.
#[test]
fn silent_tls_connections_are_held_to_the_limit_until_their_handshake_ends() {
    let d = folder("silent");
    let (cert, key) = tls_files(&d);
    let (_g, port) = start(&d, &["--https", "--no-http3", "--tls-cert", &cert, "--tls-key", &key, "--max-connections", "3"]);
    // Three the server holds: made again while it closed one, as the connection with which
    // `support::listening` looked for the port may hold its place a moment longer.
    let still_open = |s: &std::net::TcpStream| {
        use std::io::Read;
        s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        matches!((&*s).read(&mut [0u8; 8]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut)
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let silent = loop {
        let silent: Vec<std::net::TcpStream> = (0..3).map(|_| std::net::TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(200));
        if silent.iter().all(still_open) {
            break silent;
        }
        assert!(Instant::now() < deadline, "three silent connections never held");
        drop(silent);
        std::thread::sleep(Duration::from_millis(200));
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let began = Instant::now();
    // Until the server has taken the three in, one more may still be let in: tried until it is not,
    // a tenth of a second apart (back to back, thousands let in ran the client out of sockets).
    rt.block_on(async {
        let deadline = Instant::now() + Duration::from_secs(8);
        while open(port, Kind::TlsH2).await.is_some() {
            assert!(Instant::now() < deadline, "let in past three silent connections");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    assert!(began.elapsed() < Duration::from_secs(9), "the silent connections' handshakes may have ended: the machine too slow to tell");
    let o = rt.block_on(let_in_again(port, Kind::TlsH2));
    assert!(began.elapsed() >= Duration::from_secs(5), "let in before the silent connections' handshakes could end");
    drop(o);
    drop(silent);
    let log = log_says(&d, "a connection is closed as it comes: 3 connections are open");
    assert!(log.contains("a connection is closed as it comes: 3 connections are open"), "{}", log);
}

/// An HTTP/3 connection, answered once ("home") and held: dropped, it ends.
struct H3Open {
    _conn: quinn::Connection,
    _send: h3::client::SendRequest<h3_quinn::OpenStreams, bytes::Bytes>,
}

fn h3_endpoint() -> quinn::Endpoint {
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let mut tls = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&tokio_rustls::rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify))
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let cfg = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap()));
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(cfg);
    ep
}

/// An HTTP/3 connection that `GET /` is answered on, held open; None if the server closed it as it
/// came. Within 10 s either way.
async fn h3_open(ep: &quinn::Endpoint, port: u16) -> Option<H3Open> {
    let go = async {
        let conn = ep.connect(format!("127.0.0.1:{}", port).parse().unwrap(), "localhost").ok()?.await.ok()?;
        let (mut driver, mut send) = h3::client::new(h3_quinn::Connection::new(conn.clone())).await.ok()?;
        tokio::spawn(async move {
            let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await;
        });
        let req = http::Request::get(format!("https://localhost:{}/", port)).body(()).unwrap();
        let mut s = send.send_request(req).await.ok()?;
        s.finish().await.ok()?;
        let answer = s.recv_response().await.ok()?;
        let mut got = Vec::new();
        while let Some(mut chunk) = s.recv_data().await.ok()? {
            use bytes::Buf;
            got.extend_from_slice(&chunk.copy_to_bytes(chunk.remaining()));
        }
        (answer.status() == 200 && got == b"home").then_some(H3Open { _conn: conn, _send: send })
    };
    tokio::time::timeout(Duration::from_secs(10), go).await.ok().flatten()
}

async fn h3_let_in_again(ep: &quinn::Endpoint, port: u16) -> H3Open {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(o) = h3_open(ep, port).await {
            return o;
        }
        assert!(Instant::now() < deadline, "HTTP/3: no place given back");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Q-1732: HTTP/3 connections held for as long as they last, beside the TCP port's: three leave
/// no place for a fourth, nor for an h2 one; given back as they end.
#[test]
fn http3_connections_are_held_to_the_limit_while_they_last() {
    let d = folder("h3");
    let (cert, key) = tls_files(&d);
    let (_g, port) = start(&d, &["--https", "--tls-cert", &cert, "--tls-key", &key, "--max-connections", "3"]);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let ep = h3_endpoint();
        // The UDP port is said after the TCP one: tried until it answers.
        let mut held = Vec::new();
        for _ in 0..3 {
            held.push(h3_let_in_again(&ep, port).await);
        }
        assert!(h3_open(&ep, port).await.is_none(), "HTTP/3: one more than 3 let in");
        assert!(open(port, Kind::TlsH2).await.is_none(), "h2 let in while 3 HTTP/3 connections hold every place");
        drop(held);
        let mut back = Vec::new();
        for _ in 0..3 {
            back.push(h3_let_in_again(&ep, port).await);
        }
        drop(back);
        // And the other way: three h2 connections leave HTTP/3 no place.
        let mut h2 = Vec::new();
        for _ in 0..3 {
            h2.push(let_in_again(port, Kind::TlsH2).await);
        }
        assert!(h3_open(&ep, port).await.is_none(), "HTTP/3 let in while 3 h2 connections hold every place");
    });
    let log = log_says(&d, "a connection is closed as it comes: 3 connections are open");
    assert!(log.contains("a connection is closed as it comes: 3 connections are open"), "{}", log);
}

/// HTTP/3 `POST /up` with a body of `n` bytes, its length said; the answer's status and text, and
/// when it came. Within 60 s.
async fn h3_post(ep: &quinn::Endpoint, port: u16, n: usize) -> Option<(u16, String, Instant)> {
    let go = async {
        let conn = ep.connect(format!("127.0.0.1:{}", port).parse().unwrap(), "localhost").ok()?.await.ok()?;
        let (mut driver, mut send) = h3::client::new(h3_quinn::Connection::new(conn.clone())).await.ok()?;
        tokio::spawn(async move {
            let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await;
        });
        let req = http::Request::post(format!("https://localhost:{}/up", port)).header("content-length", n.to_string()).body(()).unwrap();
        let mut s = send.send_request(req).await.ok()?;
        s.send_data(bytes::Bytes::from(vec![b'x'; n])).await.ok()?;
        s.finish().await.ok()?;
        let answer = s.recv_response().await.ok()?;
        let mut got = Vec::new();
        while let Some(mut chunk) = s.recv_data().await.ok()? {
            use bytes::Buf;
            got.extend_from_slice(&chunk.copy_to_bytes(chunk.remaining()));
        }
        let _keep = conn;
        Some((answer.status().as_u16(), String::from_utf8_lossy(&got).into_owned(), Instant::now()))
    };
    tokio::time::timeout(Duration::from_secs(60), go).await.ok().flatten()
}

/// Q-1732's bodies, under `--max-bodies 3MB`: four bodies of 1 MiB at once, each held until its
/// request ends (a second): three are read at once, the fourth waits for one of them to end, and
/// none fails.
#[test]
fn http3_bodies_past_the_budget_wait_and_are_all_answered() {
    let d = folder("h3-bodies");
    let (cert, key) = tls_files(&d);
    let (_g, port) = start(&d, &["--https", "--tls-cert", &cert, "--tls-key", &key, "--max-bodies", "3MB"]);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let ep = h3_endpoint();
        // The UDP port is said after the TCP one: tried until it answers.
        drop(h3_let_in_again(&ep, port).await);
        let began = Instant::now();
        let all: Vec<_> = (0..4).map(|_| { let ep = ep.clone(); tokio::spawn(async move { h3_post(&ep, port, 1 << 20).await }) }).collect();
        let mut done = Vec::new();
        for t in all {
            done.push(t.await.unwrap().expect("an answer within 60 s"));
        }
        for (status, text, _) in &done {
            assert_eq!((*status, text.as_str()), (200, "1048576"));
        }
        let mut at: Vec<Duration> = done.iter().map(|(_, _, t)| t.duration_since(began)).collect();
        at.sort();
        // Three ended after their second; the fourth was read only then, and ended a second later.
        assert!(at[3] >= at[0] + Duration::from_millis(900), "the fourth body did not wait: {:?}", at);
    });
}

/// One HTTP/3 connection's twelve bodies of 1 MiB under `--max-bodies 3MB`: three read at once,
/// seven wait (the most one connection may: their unread data fills its window), and the other two
/// are refused as not taken (H3_REQUEST_REJECTED), to be sent again; every one that waited is
/// answered.
#[test]
fn one_http3_connections_bodies_wait_up_to_seven_and_the_rest_are_refused() {
    let d = folder("h3-one");
    let (cert, key) = tls_files(&d);
    let (_g, port) = start(&d, &["--https", "--tls-cert", &cert, "--tls-key", &key, "--max-bodies", "3MB"]);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let ep = h3_endpoint();
        drop(h3_let_in_again(&ep, port).await);
        let conn = ep.connect(format!("127.0.0.1:{}", port).parse().unwrap(), "localhost").unwrap().await.unwrap();
        let (mut driver, send) = h3::client::new(h3_quinn::Connection::new(conn.clone())).await.unwrap();
        tokio::spawn(async move {
            let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await;
        });
        let began = Instant::now();
        let all: Vec<_> = (0..12)
            .map(|i| {
                let mut send = send.clone();
                tokio::spawn(async move {
                    let go = async {
                        let req = http::Request::post(format!("https://localhost:{}/up", port)).header("content-length", (1usize << 20).to_string()).body(()).unwrap();
                        let mut s = send.send_request(req).await.map_err(|e| format!("send_request: {}", e))?;
                        s.send_data(bytes::Bytes::from(vec![b'x'; 1 << 20])).await.map_err(|e| format!("send_data: {}", e))?;
                        s.finish().await.map_err(|e| format!("finish: {}", e))?;
                        let answer = s.recv_response().await.map_err(|e| format!("recv_response: {}", e))?;
                        Ok::<_, String>((answer.status().as_u16(), began.elapsed()))
                    };
                    let r = tokio::time::timeout(Duration::from_secs(60), go).await.unwrap_or_else(|_| Err("no answer in 60 s".into()));
                    eprintln!("stream {}: {:?}", i, r);
                    r
                })
            })
            .collect();
        let mut answered = 0;
        let mut refused = 0;
        for t in all {
            match t.await.unwrap() {
                Ok((200, _)) => answered += 1,
                Err(e) if e.contains("no answer") => panic!("a stream was never answered"),
                _ => refused += 1,
            }
        }
        assert_eq!((answered, refused), (10, 2));
        let _keep = conn;
    });
}

/// Q-1730's bodies on one h2c connection under `--max-bodies 3MB`: twelve of 1 MiB, each held until
/// its request ends (a second). Three are read at once, three wait (the most one connection may:
/// their unread data fills its window), the other six are refused as not taken (REFUSED_STREAM), to
/// be sent again; every one that waited is answered. And on bodies of their own connections, the
/// fourth waits for one of the first three to end.
#[test]
fn http2_bodies_past_the_budget_wait_up_to_three_a_connection() {
    let d = folder("h2-bodies");
    let (_g, port) = start(&d, &["--max-bodies", "3MB"]);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let post = |send: h2::client::SendRequest<bytes::Bytes>, began: Instant| async move {
            let go = async {
                let mut send = send.ready().await.map_err(|e| format!("ready: {}", e))?;
                let req = http::Request::post("http://localhost/up").header("content-length", (1usize << 20).to_string()).body(()).unwrap();
                let (answer, mut body) = send.send_request(req, false).map_err(|e| format!("send_request: {}", e))?;
                let mut left = bytes::Bytes::from(vec![b'x'; 1 << 20]);
                while !left.is_empty() {
                    body.reserve_capacity(left.len());
                    // None: the stream was reset; the answer says why.
                    let Some(room) = std::future::poll_fn(|cx| body.poll_capacity(cx)).await else { break };
                    let room = room.map_err(|e| format!("capacity: {}", e))?;
                    let part = left.split_to(room.min(left.len()));
                    // The reset may come between the room given and this (CI, 2026-12-18: "inactive
                    // stream"): the answer says why here too.
                    if body.send_data(part, left.is_empty()).is_err() {
                        break;
                    }
                }
                let answer = answer.await.map_err(|e| format!("answer: {}", e))?;
                let mut got = Vec::new();
                let mut rb = answer.into_body();
                while let Some(c) = rb.data().await {
                    let c = c.map_err(|e| format!("data: {}", e))?;
                    got.extend_from_slice(&c);
                    let _ = rb.flow_control().release_capacity(c.len());
                }
                Ok::<_, String>((String::from_utf8_lossy(&got).into_owned(), began.elapsed()))
            };
            tokio::time::timeout(Duration::from_secs(60), go).await.unwrap_or_else(|_| Err("no answer in 60 s".into()))
        };
        // One connection, twelve bodies.
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (send, conn) = h2::client::handshake(tcp).await.unwrap();
        let driver = tokio::spawn(async move { let _ = conn.await; });
        let began = Instant::now();
        let all: Vec<_> = (0..12).map(|_| tokio::spawn(post(send.clone(), began))).collect();
        let (mut answered, mut refused) = (0, 0);
        for t in all {
            match t.await.unwrap() {
                Ok((text, _)) => {
                    assert_eq!(text, "1048576");
                    answered += 1;
                }
                Err(e) if e.contains("no answer") => panic!("a stream was never answered"),
                Err(e) => {
                    assert!(e.contains("REFUSED_STREAM") || e.contains("refused"), "{}", e);
                    refused += 1;
                }
            }
        }
        assert_eq!((answered, refused), (6, 6));
        driver.abort();
        // Four connections, a body each: the fourth waits for one of the first three to end.
        let mut sends = Vec::new();
        for _ in 0..4 {
            let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let (send, conn) = h2::client::handshake(tcp).await.unwrap();
            tokio::spawn(async move { let _ = conn.await; });
            sends.push(send);
        }
        let began = Instant::now();
        let all: Vec<_> = sends.into_iter().map(|s| tokio::spawn(post(s, began))).collect();
        let mut at = Vec::new();
        for t in all {
            let (text, t) = t.await.unwrap().expect("answered");
            assert_eq!(text, "1048576");
            at.push(t);
        }
        at.sort();
        assert!(at[3] >= at[0] + Duration::from_millis(900), "the fourth body did not wait: {:?}", at);
    });
}

/// `quillo_request_body_bytes` on `/_quillo/metrics` (served with `--metrics`), once it reads `want`,
/// within 30 s; what it last read.
fn body_bytes_come_to(port: u16, want: i64) -> i64 {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let n = support::send(port, "GET", "/_quillo/metrics", &[], "").body.lines().find_map(|l| l.strip_prefix("quillo_request_body_bytes ")).and_then(|n| n.parse().ok()).unwrap_or(-1);
        if n == want || Instant::now() > deadline {
            return n;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// HTTP/1.1 `POST /up` with `n` bytes, its length said, or in chunks; the answer's text and when it
/// came.
fn h1_post(port: u16, n: usize, chunked: bool) -> (String, Instant) {
    h1_post_to("127.0.0.1", port, n, chunked)
}

fn h1_post_to(ip: &str, port: u16, n: usize, chunked: bool) -> (String, Instant) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect((ip, port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    if chunked {
        write!(s, "POST /up HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
        for _ in 0..n / (64 << 10) {
            write!(s, "{:x}\r\n", 64 << 10).unwrap();
            s.write_all(&vec![b'x'; 64 << 10]).unwrap();
            s.write_all(b"\r\n").unwrap();
        }
        s.write_all(b"0\r\n\r\n").unwrap();
    } else {
        write!(s, "POST /up HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", n).unwrap();
        s.write_all(&vec![b'x'; n]).unwrap();
    }
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let out = String::from_utf8_lossy(&out).into_owned();
    (out.split_once("\r\n\r\n").map_or(out.clone(), |(_, b)| b.to_string()), Instant::now())
}

/// Q-1733 on HTTP/1.1, under `--max-bodies 3MB`: four uploads of 1 MiB at once, each held until its
/// request ends (a second): the fourth waits for one of the first three to end, and none fails. A
/// body in chunks sets aside `--max-body` and gives back the rest; one cut off halfway gives back
/// what it held; and nothing is left held after them.
#[test]
fn http1_bodies_past_the_budget_wait_and_nothing_is_left_held() {
    let d = folder("h1-bodies");
    let (_g, port) = start(&d, &["--max-bodies", "3MB", "--metrics"]);
    let began = Instant::now();
    let all: Vec<_> = (0..4).map(|_| std::thread::spawn(move || h1_post(port, 1 << 20, false))).collect();
    let mut at = Vec::new();
    for t in all {
        let (text, t) = t.join().unwrap();
        assert_eq!(text, "1048576");
        at.push(t.duration_since(began));
    }
    at.sort();
    assert!(at[3] >= at[0] + Duration::from_millis(900), "the fourth body did not wait: {:?}", at);
    assert_eq!(body_bytes_come_to(port, 0), 0, "held after four uploads");
    // In chunks: --max-body (10 MiB) set aside, which leaves the 3 MB budget none for another.
    assert_eq!(h1_post(port, 1 << 20, true).0, "1048576");
    assert_eq!(body_bytes_come_to(port, 0), 0, "held after a body in chunks");
    // Cut off halfway: given back when the server sees the connection end.
    {
        use std::io::Write;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "POST /up HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n", 2 << 20).unwrap();
        s.write_all(&vec![b'x'; 1 << 20]).unwrap();
        assert_eq!(body_bytes_come_to(port, 2 << 20), 2 << 20, "a body under way not counted");
    }
    assert_eq!(body_bytes_come_to(port, 0), 0, "held after a body cut off");
    // Over --max-body: 413, and what it set aside given back.
    {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        write!(s, "POST /up HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n", 20 << 20).unwrap();
        let _ = s.write_all(&vec![b'x'; 256 << 10]);
        let mut out = vec![0u8; 64];
        let n = s.read(&mut out).unwrap_or(0);
        assert!(String::from_utf8_lossy(&out[..n]).starts_with("HTTP/1.1 413"), "{}", String::from_utf8_lossy(&out[..n]));
    }
    assert_eq!(body_bytes_come_to(port, 0), 0, "held after a body over --max-body");
}

/// One answer read off a kept-alive HTTP/1.1 connection: its body, by its Content-Length.
fn h1_answer(s: &mut std::net::TcpStream) -> String {
    use std::io::Read;
    let mut got = Vec::new();
    let mut one = [0u8; 1];
    while !got.ends_with(b"\r\n\r\n") {
        assert_eq!(s.read(&mut one).unwrap(), 1, "the connection ended: {}", String::from_utf8_lossy(&got));
        got.push(one[0]);
    }
    let head = String::from_utf8_lossy(&got).to_lowercase();
    let n: usize = head.split("content-length:").nth(1).and_then(|r| r.split("\r\n").next()).map(|v| v.trim().parse().unwrap()).unwrap();
    let mut body = vec![0u8; n];
    s.read_exact(&mut body).unwrap();
    String::from_utf8(body).unwrap()
}

/// Q-1733: past half of `--max-bodies` a large body is taken out of its connection's input, not
/// copied: whole and as sent when it ends the input, and when the next requests came with it (then
/// copied out); below half, copied as before. The connection goes on after each.
#[test]
fn a_connection_goes_on_after_a_large_body() {
    use std::io::Write;
    let d = folder("h1-after");
    for budget in ["4MB", "1GB"] {
        let (_g, port) = start(&d, &["--metrics", "--max-bodies", budget]);
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let body = |n: usize, k: u8| (0..n).map(|i| b'a' + ((i * 7 + k as usize) % 26) as u8).collect::<Vec<u8>>();
        let post = |b: &[u8]| {
            let mut r = format!("POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n", b.len()).into_bytes();
            r.extend_from_slice(b);
            r
        };
        let get = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
        for k in 0..2 {
            let b = body(3 << 20, k);
            s.write_all(&post(&b)).unwrap();
            assert!(h1_answer(&mut s).as_bytes() == &b[..], "{}: body {} not as sent", budget, k);
            s.write_all(get).unwrap();
            assert_eq!(h1_answer(&mut s), "home");
        }
        let (b, small) = (body(3 << 20, 5), body(5, 9));
        let mut both = post(&b);
        both.extend_from_slice(get);
        both.extend(post(&small));
        s.write_all(&both).unwrap();
        assert!(h1_answer(&mut s).as_bytes() == &b[..], "{}: a body sent with the next requests not as sent", budget);
        assert_eq!(h1_answer(&mut s), "home");
        assert_eq!(h1_answer(&mut s).as_bytes(), &small[..]);
        assert_eq!(body_bytes_come_to(port, 0), 0, "{}: held after the connection's bodies", budget);
    }
}

/// This machine's address on its network, if it has one: a client the limits by client hold.
fn own_address() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
}

/// Q-1733: one client holds at most an eighth of `--max-bodies` (8 MB: 1 MB), so one sending slowly
/// cannot hold it all. From this machine's network address, two bodies of 1 MiB go one after the
/// other; from 127.0.0.1, which is not held to it, at once.
#[test]
fn one_client_holds_at_most_an_eighth_of_the_budget() {
    let Some(ip) = own_address() else {
        eprintln!("skipping: no network address");
        return;
    };
    let d = folder("share");
    let (_g, port) = start(&d, &["--host", "0.0.0.0", "--max-bodies", "8MB"]);
    let two = |ip: String| {
        let began = Instant::now();
        let all: Vec<_> = (0..2).map(|_| { let ip = ip.clone(); std::thread::spawn(move || h1_post_to(&ip, port, 1 << 20, false)) }).collect();
        let mut at: Vec<Duration> = all.into_iter().map(|t| { let (text, t) = t.join().unwrap(); assert_eq!(text, "1048576"); t.duration_since(began) }).collect();
        at.sort();
        at
    };
    let at = two(ip.clone());
    assert!(at[1] >= at[0] + Duration::from_millis(900), "{}: the second body did not wait: {:?}", ip, at);
    let at = two("127.0.0.1".into());
    assert!(at[1] < at[0] + Duration::from_millis(900), "127.0.0.1: the second body waited: {:?}", at);
}

/// Q-1733: two bodies that fit one client's share together go at once, and the first to end gives
/// back its part while the other is held (8 MB: a share of 1 MB, two of 256 KiB).
#[test]
fn two_bodies_within_a_clients_share_go_at_once() {
    let Some(ip) = own_address() else {
        eprintln!("skipping: no network address");
        return;
    };
    let d = folder("share-two");
    let (_g, port) = start(&d, &["--host", "0.0.0.0", "--max-bodies", "8MB", "--metrics"]);
    let began = Instant::now();
    let all: Vec<_> = [256 << 10, 300 << 10].into_iter().map(|n| { let ip = ip.clone(); std::thread::spawn(move || (n, h1_post_to(&ip, port, n, false))) }).collect();
    let mut at = Vec::new();
    for t in all {
        let (n, (text, t)) = t.join().unwrap();
        assert_eq!(text, n.to_string());
        at.push(t.duration_since(began));
    }
    at.sort();
    assert!(at[1] < at[0] + Duration::from_millis(900), "{}: the second body waited: {:?}", ip, at);
    assert_eq!(body_bytes_come_to(port, 0), 0, "held after the two bodies");
}

/// Q-1733 under `--host ::`, where an IPv4 client comes as an IPv6 address that holds it
/// (::ffff:a.b.c.d): this machine's network address is still one client, held to its share, and
/// 127.0.0.1 still this machine, not held.
#[test]
fn under_host_any_an_ipv4_client_is_held_as_itself() {
    let Some(ip) = own_address() else {
        eprintln!("skipping: no network address");
        return;
    };
    let d = folder("share-any");
    let (_g, port) = start(&d, &["--host", "::", "--max-bodies", "8MB"]);
    let two = |ip: String| {
        let began = Instant::now();
        let all: Vec<_> = (0..2).map(|_| { let ip = ip.clone(); std::thread::spawn(move || h1_post_to(&ip, port, 1 << 20, false)) }).collect();
        let mut at: Vec<Duration> = all.into_iter().map(|t| { let (text, t) = t.join().unwrap(); assert_eq!(text, "1048576"); t.duration_since(began) }).collect();
        at.sort();
        at
    };
    let at = two(ip.clone());
    assert!(at[1] >= at[0] + Duration::from_millis(900), "{}: the second body did not wait: {:?}", ip, at);
    let at = two("127.0.0.1".into());
    assert!(at[1] < at[0] + Duration::from_millis(900), "127.0.0.1: the second body waited: {:?}", at);
}

/// Q-1733: a body waiting for room is let in by its own next bytes as well as by the second's
/// sweep. Under `--max-bodies 3MB`, three uploads of 1 MiB hold it a second; a fourth, sent in
/// pieces every 50 ms, waits, then goes on as one of them ends, whole, and nothing is left held.
#[test]
fn a_waiting_body_is_let_in_by_its_own_next_bytes() {
    use std::io::{Read, Write};
    let d = folder("h1-waits");
    let (_g, port) = start(&d, &["--max-bodies", "3MB", "--metrics"]);
    let began = Instant::now();
    let three: Vec<_> = (0..3).map(|_| std::thread::spawn(move || h1_post(port, 1 << 20, false))).collect();
    std::thread::sleep(Duration::from_millis(300));
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(s, "POST /up HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", 1 << 20).unwrap();
    for _ in 0..32 {
        s.write_all(&vec![b'x'; 32 << 10]).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let out = String::from_utf8_lossy(&out).into_owned();
    assert_eq!(out.split_once("\r\n\r\n").map(|(_, b)| b), Some("1048576"), "{}", out);
    for t in three {
        assert_eq!(t.join().unwrap().0, "1048576");
    }
    assert!(began.elapsed() >= Duration::from_millis(2000), "the fourth body did not wait: {:?}", began.elapsed());
    assert_eq!(body_bytes_come_to(port, 0), 0, "held after the four uploads");
}

/// Q-1733: an idle connection's room for a large body (below half the budget the body is copied
/// out and the input keeps its room) is let go of after a second without a read, and the
/// connection goes on: another large body and a page, each as sent.
#[test]
fn an_idle_connections_room_is_let_go_and_it_goes_on() {
    use std::io::Write;
    let d = folder("h1-idle");
    let (_g, port) = start(&d, &["--metrics"]);
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let post = |b: &[u8]| {
        let mut r = format!("POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n", b.len()).into_bytes();
        r.extend_from_slice(b);
        r
    };
    let b: Vec<u8> = (0..3 << 20).map(|i| b'a' + (i % 26) as u8).collect();
    s.write_all(&post(&b)).unwrap();
    assert!(h1_answer(&mut s).as_bytes() == &b[..], "the first body not as sent");
    // Other requests keep the server's loop turning, so its sweep comes while this one is idle.
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(support::send(port, "GET", "/", &[], "").body, "home");
    }
    let b2: Vec<u8> = (0..2 << 20).map(|i| b'z' - (i % 26) as u8).collect();
    s.write_all(&post(&b2)).unwrap();
    assert!(h1_answer(&mut s).as_bytes() == &b2[..], "the body after the idle second not as sent");
    s.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    assert_eq!(h1_answer(&mut s), "home");
    assert_eq!(body_bytes_come_to(port, 0), 0, "held after the connection's bodies");
}

/// Q-1733: a body over 64 KiB read whole with its head, behind a request still running on the
/// connection, is counted as it is taken and given back when it ends.
#[test]
fn a_large_body_read_whole_behind_a_running_request_is_given_back() {
    use std::io::Write;
    let d = folder("h1-behind");
    let (_g, port) = start(&d, &["--metrics"]);
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.write_all(b"POST /up HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\n\r\nx").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let b: Vec<u8> = (0..100 << 10).map(|i| b'a' + (i % 26) as u8).collect();
    let mut r = format!("POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n", b.len()).into_bytes();
    r.extend_from_slice(&b);
    s.write_all(&r).unwrap();
    assert_eq!(h1_answer(&mut s), "1");
    assert!(h1_answer(&mut s).as_bytes() == &b[..], "the body behind not as sent");
    assert_eq!(body_bytes_come_to(port, 0), 0, "held after the body behind");
}

/// `--max-bodies` takes a size of 1MB or more.
#[test]
fn max_bodies_takes_a_size_of_a_megabyte_or_more() {
    let d = folder("max-bodies-arg");
    for v in ["512KB", "x", "0"] {
        let o = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "--port", "0", "--max-bodies", v]).arg(d.join("main.qwe")).output().unwrap();
        assert_eq!(o.status.code(), Some(2), "{}", v);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains(&format!("quillo: --max-bodies is a size of 1MB or more, such as 512MB or 2GB (or a number of bytes), got {:?}", v)), "{}: {}", v, err);
    }
}

/// `quillo run` on `d`'s main.qwe with `extra`, stdout and stderr both in `d/log`, as a journal
/// has them; its guard and port.
fn start_journal(d: &Path, extra: &[&str]) -> (support::Guard, u16) {
    let log = std::fs::File::create(d.join("log")).unwrap();
    let mut child: Child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--no-wt", "--port", "0"])
        .args(extra)
        .arg(d.join("main.qwe"))
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .expect("start quillo");
    let port = support::port_in_log(&mut child, &d.join("log"), Duration::from_secs(60));
    (support::Guard(child), port)
}

fn get(port: u16, path: &str) -> String {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(s, "GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", path).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

const PRINTS: &str = "print(\"top\\nof the program\")\nroute GET /log ? { v: str } { print(v)\n print(\"two:\", v)\n return \"ok\" }\n";

/// Q-1734: what a program that serves prints is one line, as Quillo's own log lines are: a
/// visitor's line breaks, carriage returns and a terminal's controls (ESC, and C1's CSI, U+009B)
/// written as escapes, a tab and other text as they are. Its top level, run before anyone asks,
/// prints as before.
#[test]
fn a_servers_print_writes_one_line_and_no_terminal_controls() {
    let d = support::temp_dir("feedback110-print");
    std::fs::write(d.join("main.qwe"), PRINTS).unwrap();
    let (_g, port) = start_journal(&d, &[]);
    assert!(get(port, "/log?v=a%0aGET%20/admin%20-%3E%20200%20(0.1ms)%0d%1b%5b31mRED%c2%9b2J%09tab%20%c3%a9t%c3%a9").ends_with("ok"));
    let log = log_says(&d, "GET /log");
    assert!(log.contains("top\nof the program\n"), "{}", log);
    let want = "a\\nGET /admin -> 200 (0.1ms)\\r\\x1b[31mRED\\x9b2J\ttab été";
    assert!(log.lines().any(|l| l == want), "{}", log);
    assert!(log.lines().any(|l| l == format!("two: {}", want)), "{}", log);
    assert!(!log.lines().any(|l| l.starts_with("GET /admin")), "a forged line: {}", log);
    assert!(!log.contains('\u{1b}') && !log.contains('\u{9b}') && !log.contains('\r'), "{:?}", log);
}

/// Q-1734: under `--log json` a printed line that is a JSON object is given as `{"print": ...}`,
/// so no access line can be written by a visitor; any other line (an array, text that begins
/// with `{`) is written as it is, escaped.
#[test]
fn under_log_json_a_printed_object_is_given_as_a_print() {
    let d = support::temp_dir("feedback110-print-json");
    std::fs::write(d.join("main.qwe"), "route GET /log ? { v: str } { print(v)\n return \"ok\" }\n").unwrap();
    let (_g, port) = start_journal(&d, &["--log", "json"]);
    let forged = r#"{"time":"2026-01-01T00:00:00Z","method":"GET","path":"/admin","status":200}"#;
    let q = |s: &str| s.bytes().map(|b| format!("%{:02x}", b)).collect::<String>();
    for v in [forged, " {\"a\":1}", "[1,2]", "{not json", "{\"a\":\"x\ny\"}"] {
        assert!(get(port, &format!("/log?v={}", q(v))).ends_with("ok"));
    }
    let last = serde_json::json!({ "print": "{\"a\":\"x\\ny\"}" }).to_string();
    let log = log_says(&d, &last);
    let lines: Vec<&str> = log.lines().collect();
    assert!(!lines.contains(&forged), "a forged line: {}", log);
    let wrapped = serde_json::json!({ "print": forged }).to_string();
    assert!(lines.contains(&wrapped.as_str()), "{}", log);
    assert!(lines.contains(&serde_json::json!({ "print": " {\"a\":1}" }).to_string().as_str()), "{}", log);
    assert!(lines.contains(&"[1,2]") && lines.contains(&"{not json"), "{}", log);
    // Its line break escaped first, `{"a":"x\ny"}` is an object still: given as a print.
    assert!(lines.contains(&last.as_str()), "{}", log);
}

/// Q-1734: a script's `print` is its output: line breaks and controls written as they are.
#[test]
fn a_scripts_print_is_as_it_was() {
    let d = support::temp_dir("feedback110-print-script");
    std::fs::write(d.join("s.qwe"), "print(\"a\\nb\\u{1b}[1m\")\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run"]).arg(d.join("s.qwe")).stdin(Stdio::null()).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "a\nb\u{1b}[1m\n");
}

/// Q-1735: `set_cookie` and `delete_cookie` refuse the names Quillo keeps for its own cookies
/// (`quillo_` first, after `__Host-` or `__Secure-` or a mount's `name.`, in any case): a link
/// naming the session cookie signed out whoever followed it. Names near them are the program's.
#[test]
fn set_cookie_refuses_quillos_own_names() {
    let d = support::temp_dir("feedback110-cookies");
    std::fs::write(
        d.join("main.qwe"),
        "route POST /in { set_session({ user: \"bob\" })\n return \"in\" }\nroute GET /who { return `user: ${session().user ?? \"none\"}` }\nroute GET /c ? { n: str } { set_cookie(n, \"1\")\n return \"ok\" }\nroute GET /d ? { n: str } { delete_cookie(n)\n return \"ok\" }\n",
    )
    .unwrap();
    let (_g, port) = start(&d, &[]);
    let ask = |method: &str, path: &str, cookie: &str| {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let c = if cookie.is_empty() { String::new() } else { format!("Cookie: {}\r\n", cookie) };
        write!(s, "{} {} HTTP/1.1\r\nHost: localhost\r\n{}Content-Length: 0\r\nConnection: close\r\n\r\n", method, path, c).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let signed = ask("POST", "/in", "");
    let line = signed.lines().find(|l| l.to_ascii_lowercase().starts_with("set-cookie:")).expect("a session cookie").to_string();
    let session = line.splitn(2, ':').nth(1).unwrap().trim().split(';').next().unwrap().to_string();
    assert!(ask("GET", "/who", &session).ends_with("user: bob"));
    for n in ["__Host-quillo_session", "quillo_session", "__Secure-Quillo_tag", "QUILLO_LAUNCH", "__Host-shop.quillo_session", "quillo_pref"] {
        for f in ["/c", "/d"] {
            let got = ask("GET", &format!("{}?n={}", f, n), &session);
            assert!(got.starts_with("HTTP/1.1 500"), "{} {}: {}", f, n, got);
            assert!(!got.to_ascii_lowercase().contains("set-cookie"), "{} {}: {}", f, n, got);
        }
    }
    assert!(ask("GET", "/who", &session).ends_with("user: bob"), "the session went");
    let log = log_says(&d, "`delete_cookie` cannot write the cookie `quillo_pref`");
    assert!(log.contains("`set_cookie` cannot write the cookie `__Host-quillo_session`: names that begin with `quillo_` are Quillo's own"), "{}", log);
    for n in ["quillo", "quillo-pref", "myquillo_pref", "pref_quillo_x", "__Host-pref"] {
        let got = ask("GET", &format!("/c?n={}", n), &session);
        assert!(got.starts_with("HTTP/1.1 200") && got.contains(&format!("{}=1", n)), "{}: {}", n, got);
    }
}

/// Q-1735: `quillo check` says so of a Quillo name written out, before it runs.
#[test]
fn check_refuses_a_quillo_cookie_name_written_out() {
    let d = support::temp_dir("feedback110-cookie-check");
    std::fs::write(d.join("main.qwe"), "route GET / { set_cookie(\"__Host-quillo_session\", \"1\")\n delete_cookie(\"quillo_tag\")\n set_cookie(\"theme\", \"dark\")\n return \"ok\" }\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["check"]).arg(d.join("main.qwe")).output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success(), "{}", said);
    assert!(said.contains("`set_cookie` cannot write the cookie `__Host-quillo_session`"), "{}", said);
    assert!(said.contains("`delete_cookie` cannot write the cookie `quillo_tag`"), "{}", said);
    assert!(!said.contains("`theme`"), "{}", said);
}
