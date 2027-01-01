//! HTTP/3's early stop (FEEDBACK142.md; branch h3-stop).
//!
//! A server may answer before it has read the request to its end, and then tells the client to
//! stop sending (RFC 9114, 4.1). Quillo's client took that for a failed call and dropped the
//! answer (Q-2301); its server said it with code 0, which is no HTTP/3 code (Q-2302); and the
//! sending had no time limit (Q-2303). The far side here is written by hand, frame by frame, so
//! that the stop comes while the client is still sending, each time.
#![cfg(feature = "realtime")]

mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_rustls::rustls;

const H3_NO_ERROR: u64 = 0x100;
const H3_REQUEST_REJECTED: u64 = 0x10b;

fn folder(name: &str) -> PathBuf {
    let d = support::temp_dir(&format!("feedback142-{}", name));
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
    d
}

/// What `call.qwe` prints for one call: its status and its body, or the error `r` is.
fn call(d: &Path, port: u16, what: &str, opts: &str) -> String {
    let (f, args) = what.split_once(' ').unwrap();
    let code = format!(
        "let u = \"https://127.0.0.1:{port}/up\"\nlet r = http.{f}(u, {args}, {{ ca: \"cert.pem\", http: \"3\", public_only: false{opts} }})\nprint(`${{r.status}} ${{r.body}}`)\n"
    );
    std::fs::write(d.join("call.qwe"), code).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).current_dir(d).args(["run", "call.qwe"]).stdin(Stdio::null()).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim().to_string()
}

/// What the hand-written server does with a request.
#[derive(Clone, Copy)]
enum Does {
    /// Reads it to its end and answers 200 `read`.
    Reads,
    /// Answers 503 `full` with only the head read, and stops the request with this code.
    Answers(u64),
    /// Stops the request with this code and takes back the answer.
    Refuses(u64),
    /// Closes the connection with nothing read.
    Closes,
    /// Reads nothing and says nothing.
    Nothing,
}

/// A HEADERS frame of a status from QPACK's static table, and a DATA frame.
fn answer(status: u8, body: &[u8]) -> Vec<u8> {
    let mut a = vec![0x01, 3, 0, 0, 0xc0 | status, 0x00, body.len() as u8];
    a.extend_from_slice(body);
    a
}

/// Reads a request's HEADERS frame, and nothing after it.
async fn read_head(recv: &mut quinn::RecvStream) {
    let mut b = [0; 2];
    recv.read_exact(&mut b).await.unwrap();
    assert_eq!(b[0], 0x01, "a HEADERS frame first");
    let mut len = usize::from(b[1] & 0x3f);
    if b[1] >> 6 == 1 {
        let mut low = [0; 1];
        recv.read_exact(&mut low).await.unwrap();
        len = len << 8 | usize::from(low[0]);
    }
    recv.read_exact(&mut vec![0; len]).await.unwrap();
}

struct Far {
    port: u16,
    ep: quinn::Endpoint,
    tls: rustls::ServerConfig,
    does: Arc<std::sync::Mutex<Does>>,
    /// The first request's bytes, once one was read.
    read: Arc<std::sync::Mutex<Vec<u8>>>,
    rt: tokio::runtime::Runtime,
}

impl Far {
    fn new(d: &Path) -> Far {
        use rustls::pki_types::pem::PemObject;
        let cert = rustls::pki_types::CertificateDer::from_pem_file(d.join("cert.pem")).unwrap();
        let key = rustls::pki_types::PrivateKeyDer::from_pem_file(d.join("key.pem")).unwrap();
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        tls.alpn_protocols = vec![b"h3".to_vec()];
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let _in = rt.enter();
        let ep = quinn::Endpoint::server(Far::config(&tls, 1 << 20), "127.0.0.1:0".parse().unwrap()).unwrap();
        let does = Arc::new(std::sync::Mutex::new(Does::Reads));
        let read = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (e, w, r) = (ep.clone(), does.clone(), read.clone());
        rt.spawn(async move {
            while let Some(c) = e.accept().await {
                let (w, r) = (w.clone(), r.clone());
                tokio::spawn(async move {
                    let Ok(conn) = c.await else { return };
                    // The control stream with empty settings, held as long as the connection.
                    let mut control = conn.open_uni().await.unwrap();
                    control.write_all(&[0x00, 0x04, 0x00]).await.unwrap();
                    let Ok((mut send, mut recv)) = conn.accept_bi().await else { return };
                    let does = *w.lock().unwrap();
                    match does {
                        Does::Reads => {
                            let got = recv.read_to_end(1 << 20).await.unwrap();
                            *r.lock().unwrap() = got;
                            send.write_all(&answer(25, b"read")).await.unwrap();
                            send.finish().unwrap();
                        }
                        Does::Answers(code) => {
                            // The head is read first, as by any server with an answer. The client
                            // writes it in two pieces, and a stop between them, which a busy
                            // machine gave at times, leaves no request to answer
                            // (FEEDBACK146.md; branch slow-streams). On the one thread there is,
                            // the stop goes out with what the reading frees, so the client is
                            // given no room to end the request first.
                            read_head(&mut recv).await;
                            recv.stop(quinn::VarInt::from_u64(code).unwrap()).unwrap();
                            // The stop first, by itself: the answer half a second later is still read.
                            tokio::time::sleep(Duration::from_millis(500)).await;
                            send.write_all(&answer(28, b"full")).await.unwrap();
                            send.finish().unwrap();
                        }
                        Does::Refuses(code) => {
                            let code = quinn::VarInt::from_u64(code).unwrap();
                            recv.stop(code).unwrap();
                            send.reset(code).unwrap();
                        }
                        Does::Closes => conn.close(quinn::VarInt::from_u64(H3_NO_ERROR).unwrap(), b"going"),
                        Does::Nothing => {}
                    }
                    conn.closed().await;
                    drop((control, send, recv));
                });
            }
        });
        let port = ep.local_addr().unwrap().port();
        drop(_in);
        Far { port, ep, tls, does, read, rt }
    }

    /// A stream may bring `window` bytes until some are read.
    fn config(tls: &rustls::ServerConfig, window: u32) -> quinn::ServerConfig {
        let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(quinn::crypto::rustls::QuicServerConfig::try_from(tls.clone()).unwrap()));
        let mut t = quinn::TransportConfig::default();
        t.stream_receive_window(window.into());
        cfg.transport_config(Arc::new(t));
        cfg
    }

    /// From the next connection on.
    fn does(&self, does: Does, window: u32) {
        *self.does.lock().unwrap() = does;
        self.ep.set_server_config(Some(Far::config(&self.tls, window)));
    }

    /// How long the last request's HEADERS frame was, by its own length.
    fn head_len(&self) -> u32 {
        let got = self.read.lock().unwrap().clone();
        assert_eq!(got[0], 0x01, "a HEADERS frame first: {:?}", &got[..got.len().min(8)]);
        match got[1] >> 6 {
            0 => 2 + u32::from(got[1]),
            1 => 3 + (u32::from(got[1] & 0x3f) << 8 | u32::from(got[2])),
            _ => panic!("a head of over 16 KB"),
        }
    }
}

impl Drop for Far {
    fn drop(&mut self) {
        self.ep.close(0u32.into(), b"");
        let _ = &self.rt;
    }
}

/// Q-2301. The server's window takes the request's head and one byte: what the client still sends
/// to end the request (a filler frame) waits until the stop comes, each time.
#[test]
fn an_answer_is_kept_when_the_server_stops_a_get_that_is_ending() {
    let d = folder("get");
    let far = Far::new(&d);
    assert_eq!(call(&d, far.port, "get {}", ""), "200 read");
    let window = far.head_len() + 1;
    for code in [0, H3_NO_ERROR, H3_REQUEST_REJECTED] {
        far.does(Does::Answers(code), window);
        assert_eq!(call(&d, far.port, "get {}", ""), "503 full", "stopped with {:#x}", code);
    }
}

/// Q-2301, with a body that is not all sent when the stop comes.
#[test]
fn an_answer_is_kept_when_the_server_stops_a_body() {
    let d = folder("post");
    let far = Far::new(&d);
    let post = "post \"x\" | repeat(300000), null";
    let ok = call(&d, far.port, post, "");
    assert_eq!(ok, "200 read");
    for (code, window) in [(H3_NO_ERROR, far.head_len() + 1), (H3_NO_ERROR, 100_000), (0, 4096)] {
        far.does(Does::Answers(code), window);
        assert_eq!(call(&d, far.port, post, ""), "503 full", "stopped with {:#x} at {}", code, window);
    }
}

/// With no answer to keep it is an error still, and at once.
#[test]
fn a_request_stopped_with_no_answer_is_an_error() {
    let d = folder("refused");
    let far = Far::new(&d);
    for what in ["get {}", "post \"x\" | repeat(300000), null"] {
        far.does(Does::Refuses(H3_REQUEST_REJECTED), 1000);
        let said = call(&d, far.port, what, "");
        assert!(said.contains("Remote reset: H3_REQUEST_REJECTED"), "{}: {}", what, said);
    }
}

/// A connection that ends while the request is being sent is an error, and at once: nothing is left
/// to read an answer from.
#[test]
fn a_connection_closed_while_sending_is_an_error() {
    let d = folder("closed");
    let far = Far::new(&d);
    far.does(Does::Closes, 1000);
    let said = call(&d, far.port, "post \"x\" | repeat(300000), null", "");
    assert!(said.contains("`r` is an error") && !said.contains("its timeout"), "{}", said);
}

/// Q-2303: a server that reads nothing holds the call no longer than its `timeout`.
#[test]
fn a_body_no_one_reads_ends_at_the_timeout() {
    let d = folder("unread");
    let far = Far::new(&d);
    far.does(Does::Nothing, 1000);
    let began = Instant::now();
    let mut c = Command::new(env!("CARGO_BIN_EXE_quillo"));
    std::fs::write(d.join("call.qwe"), format!("let r = http.post(\"https://127.0.0.1:{}/up\", \"x\" | repeat(300000), null, {{ ca: \"cert.pem\", http: \"3\", public_only: false, timeout: 1 }})\nprint(r.status)\n", far.port)).unwrap();
    let mut child: Child = c.current_dir(&d).args(["run", "call.qwe"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // Before the fix it ended with the connection, idle for 30 s, or never; the bound is the wait
    // for that, so a slow machine passes.
    while child.try_wait().unwrap().is_none() {
        if began.elapsed() > Duration::from_secs(25) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("still sending 25 s after a timeout of 1 s");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(said.contains("took more than 1 s (its timeout)"), "{}", said);
}

const MAIN: &str = "route GET / = \"home\"\nroute POST /up {\n    return `${len(request.body)}`\n}\n";

fn start(d: &Path, more: &[&str]) -> (support::Guard, u16) {
    std::fs::write(d.join("main.qwe"), MAIN).unwrap();
    let log = std::fs::File::create(d.join("log")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .current_dir(d)
        .args(["run", "main.qwe", "--no-wt", "--port", "0", "--https", "--tls-cert", "cert.pem", "--tls-key", "key.pem"])
        .args(more)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap();
    let port = support::port_in_log(&mut child, &d.join("log"), Duration::from_secs(60));
    (support::Guard(child), port)
}

/// Quillo to Quillo: a body over `--max-body` is told so, one at the limit is taken.
#[test]
fn a_body_over_the_limit_is_told_413_over_http_3() {
    let d = folder("limit");
    let (_s, port) = start(&d, &["--max-body", "1MB"]);
    let n = 1024 * 1024;
    assert_eq!(call(&d, port, &format!("post \"x\" | repeat({}), null", n), ""), format!("200 {}", n));
    for over in [n + 1, 3 * n] {
        let said = call(&d, port, &format!("post \"x\" | repeat({}), null", over), "");
        assert!(said.starts_with("413 "), "{} bytes: {}", over, said);
    }
}

#[derive(Debug)]
struct NoVerify;

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(&self, _: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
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

/// A HEADERS frame by hand (QPACK's static table and literals): `POST /up` with a length said, or
/// `GET /`.
fn request(length: Option<usize>) -> Vec<u8> {
    let mut b = vec![0, 0, if length.is_some() { 0xd4 } else { 0xd1 }, 0xd7, 0x50, 9];
    b.extend_from_slice(b"localhost");
    match length {
        Some(n) => {
            b.extend_from_slice(&[0x51, 3]);
            b.extend_from_slice(b"/up");
            let n = n.to_string();
            b.extend_from_slice(&[0x54, n.len() as u8]);
            b.extend_from_slice(n.as_bytes());
        }
        None => b.push(0xc1),
    }
    let mut f = vec![0x01, b.len() as u8];
    f.extend_from_slice(&b);
    f
}

/// Q-2302: the code Quillo's server stops a request with that it answers and does not read on:
/// H3_NO_ERROR, and none where the request had ended.
#[test]
fn the_server_stops_a_request_with_no_error() {
    let d = folder("code");
    let (_s, port) = start(&d, &["--max-body", "1KB"]);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider).with_protocol_versions(&[&rustls::version::TLS13]).unwrap().dangerous().with_custom_certificate_verifier(Arc::new(NoVerify)).with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let cfg = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap()));
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        ep.set_default_client_config(cfg);
        // The UDP port is said after the TCP one: tried until it answers.
        let deadline = Instant::now() + Duration::from_secs(60);
        let conn = loop {
            let c = ep.connect(format!("127.0.0.1:{}", port).parse().unwrap(), "localhost").unwrap();
            match tokio::time::timeout(Duration::from_secs(5), c).await {
                Ok(Ok(c)) => break c,
                e => assert!(Instant::now() < deadline, "no HTTP/3 connection: {:?}", e.map(|r| r.map(|_| ()))),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let mut control = conn.open_uni().await.unwrap();
        control.write_all(&[0x00, 0x04, 0x00]).await.unwrap();
        // DATA of 2,000 bytes, over `--max-body`: 413 with the rest of the stream unread.
        let mut over = request(Some(5000));
        over.extend_from_slice(&[0x00, 0x47, 0xd0]);
        over.extend_from_slice(&[b'x'; 2000]);
        for (what, bytes, ends, stopped, body) in [
            ("a GET whose end is not said", request(None), false, Some(H3_NO_ERROR), "home"),
            ("a body over the limit", over, false, Some(H3_NO_ERROR), "too large"),
            ("a whole GET", request(None), true, None, "home"),
        ] {
            let (mut send, mut recv) = conn.open_bi().await.unwrap();
            send.write_all(&bytes).await.unwrap();
            if ends {
                send.finish().unwrap();
            }
            let got = tokio::time::timeout(Duration::from_secs(60), recv.read_to_end(1 << 16)).await.expect(what).unwrap();
            assert!(String::from_utf8_lossy(&got).contains(body), "{}: {:?}", what, String::from_utf8_lossy(&got));
            let code = tokio::time::timeout(Duration::from_secs(60), send.stopped()).await.expect(what).unwrap();
            assert_eq!(code.map(|c| c.into_inner()), stopped, "{}", what);
        }
    });
}
