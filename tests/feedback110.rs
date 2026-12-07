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

const HOME: &str = "route GET / { return \"home\" }\n";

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
