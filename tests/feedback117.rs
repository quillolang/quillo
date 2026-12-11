//! FEEDBACK117.md: the post-quantum key exchange on every TLS door (Q-1870, Q-1871).
//!
//! The peer in each test is rustls itself, held to the key-exchange groups the test names: no
//! `openssl` of a version that knows ML-KEM is needed, so the tests run the same everywhere.

mod support;

use rustls::crypto::aws_lc_rs::kx_group::{SECP256R1, SECP384R1, X25519, X25519MLKEM768};
use rustls::crypto::SupportedKxGroup;
use rustls::{NamedGroup, ProtocolVersion};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Kx = &'static dyn SupportedKxGroup;

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = support::temp_dir(&format!("feedback117-{}", name));
    for (file, text) in files {
        std::fs::write(d.join(file), text).unwrap();
    }
    d
}

/// A certificate for `localhost` signed by itself, as `cert.pem` and `key.pem` in `d`.
fn certificate(d: &Path) {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
}

/// aws-lc-rs with `groups` alone as its key exchange, in that order.
fn provider(groups: &[Kx]) -> Arc<rustls::crypto::CryptoProvider> {
    let mut p = rustls::crypto::aws_lc_rs::default_provider();
    p.kx_groups = groups.to_vec();
    Arc::new(p)
}

/// A client that takes any certificate: the tests are of the key exchange.
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCert {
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
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn client_config(p: Arc<rustls::crypto::CryptoProvider>, versions: &[&'static rustls::SupportedProtocolVersion]) -> rustls::ClientConfig {
    rustls::ClientConfig::builder_with_provider(p.clone())
        .with_protocol_versions(versions)
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert(p)))
        .with_no_client_auth()
}

/// `quillo run --https` of `main.qwe` in `d`, with the certificate in it.
fn https(d: &Path, more: &[&str]) -> (support::Guard, u16) {
    started(d, &["--https", "--no-wt"], more)
}

/// `quillo run` of `main.qwe` in `d` with the certificate in it, `how` and `more`.
fn started(d: &Path, how: &[&str], more: &[&str]) -> (support::Guard, u16) {
    certificate(d);
    let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--port", "0", "--tls-cert", "cert.pem", "--tls-key", "key.pem"])
        .args(how)
        .args(more)
        .arg("main.qwe")
        .current_dir(d)
        .env_remove("QUILLO_POLICY")
        .env_remove("QUILLO_POLICY_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start quillo");
    let port = support::port_in_stderr(&mut child, "main.qwe", Instant::now() + Duration::from_secs(20));
    (support::Guard::new(child), port)
}

/// One `GET /` over TLS from a client that offers `groups` and `versions`: the group and the
/// version settled on, and the answer; or the handshake's error.
fn get(port: u16, groups: &[Kx], versions: &[&'static rustls::SupportedProtocolVersion]) -> Result<(Option<NamedGroup>, Option<ProtocolVersion>, String), String> {
    let cfg = client_config(provider(groups), versions);
    let mut conn = rustls::ClientConnection::new(Arc::new(cfg), "localhost".try_into().unwrap()).map_err(|e| e.to_string())?;
    let mut sock = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut answer = Vec::new();
    {
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        tls.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
        // The server closes after the answer; a close with no notice still leaves what was read.
        let _ = tls.read_to_end(&mut answer);
    }
    Ok((conn.negotiated_key_exchange_group().map(|g| g.name()), conn.protocol_version(), String::from_utf8_lossy(&answer).to_string()))
}

const PAGE: &str = "route GET / = \"hello over tls\"\n";

#[test]
fn q1870_a_client_that_offers_the_hybrid_alone_is_served() {
    let d = folder("hybrid-only", &[("main.qwe", PAGE)]);
    let (_s, port) = https(&d, &[]);
    let (group, version, answer) = get(port, &[X25519MLKEM768], &[&rustls::version::TLS13]).unwrap();
    assert_eq!(group, Some(NamedGroup::X25519MLKEM768));
    assert_eq!(version, Some(ProtocolVersion::TLSv1_3));
    assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("hello over tls"), "{}", answer);
}

#[test]
fn q1870_the_hybrid_is_taken_where_a_client_offers_it_first() {
    let d = folder("hybrid-first", &[("main.qwe", PAGE)]);
    let (_s, port) = https(&d, &[]);
    // As a browser offers: the hybrid first, X25519 after it.
    for groups in [&[X25519MLKEM768, X25519][..], &[X25519MLKEM768, X25519, SECP256R1, SECP384R1][..], &[X25519MLKEM768, SECP256R1][..]] {
        let (group, _, answer) = get(port, groups, &[&rustls::version::TLS13]).unwrap();
        assert_eq!(group, Some(NamedGroup::X25519MLKEM768), "{:?}", groups);
        assert!(answer.starts_with("HTTP/1.1 200"), "{}", answer);
    }
    // Offered behind a classical group, the client's own order is kept, as rustls keeps it for
    // every group (the hello is part of what the handshake signs, so no one between the two can
    // reorder it): such a client is served with the group it put first.
    for groups in [&[X25519, X25519MLKEM768][..], &[SECP384R1, SECP256R1, X25519, X25519MLKEM768][..]] {
        let (group, _, answer) = get(port, groups, &[&rustls::version::TLS13]).unwrap();
        assert_eq!(group, Some(groups[0].name()), "{:?}", groups);
        assert!(answer.starts_with("HTTP/1.1 200"), "{}", answer);
    }
}

#[test]
fn q1870_a_client_that_knows_no_post_quantum_group_is_served_as_before() {
    let d = folder("classical", &[("main.qwe", PAGE)]);
    let (_s, port) = https(&d, &[]);
    for (groups, want) in [(&[X25519][..], NamedGroup::X25519), (&[SECP256R1][..], NamedGroup::secp256r1), (&[SECP384R1][..], NamedGroup::secp384r1), (&[SECP384R1, X25519][..], NamedGroup::X25519)] {
        let (group, version, answer) = get(port, groups, &[&rustls::version::TLS13]).unwrap();
        assert!(group == Some(want) || groups.len() > 1 && groups.iter().any(|g| Some(g.name()) == group), "{:?}: {:?}", groups, group);
        assert_eq!(version, Some(ProtocolVersion::TLSv1_3));
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("hello over tls"), "{:?}: {}", groups, answer);
    }
    // TLS 1.2, which has no hybrid group: served, with a classical one.
    let (group, version, answer) = get(port, &[X25519MLKEM768, X25519, SECP256R1], &[&rustls::version::TLS12]).unwrap();
    assert_eq!(version, Some(ProtocolVersion::TLSv1_2));
    assert!(matches!(group, Some(NamedGroup::X25519) | Some(NamedGroup::secp256r1)), "{:?}", group);
    assert!(answer.starts_with("HTTP/1.1 200"), "{}", answer);
    // A client built on ring, as every Quillo before this was: served.
    let ring = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(ring.clone()).with_safe_default_protocol_versions().unwrap().dangerous().with_custom_certificate_verifier(Arc::new(AnyCert(ring))).with_no_client_auth();
    let mut conn = rustls::ClientConnection::new(Arc::new(cfg), "localhost".try_into().unwrap()).unwrap();
    let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut answer = Vec::new();
    {
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        tls.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
        let _ = tls.read_to_end(&mut answer);
    }
    assert_eq!(conn.negotiated_key_exchange_group().map(|g| g.name()), Some(NamedGroup::X25519));
    assert!(String::from_utf8_lossy(&answer).starts_with("HTTP/1.1 200"));
}

#[test]
fn q1870_http2_and_http3_take_the_hybrid_alone() {
    let d = folder("h2-h3", &[("main.qwe", "route GET / = request.protocol\n")]);
    let (_s, port) = https(&d, &[]);
    // HTTP/2, by ALPN on the same listener.
    let mut cfg = client_config(provider(&[X25519MLKEM768]), &[&rustls::version::TLS13]);
    cfg.alpn_protocols = vec![b"h2".to_vec()];
    let rt = tokio::runtime::Runtime::new().unwrap();
    let cfg = Arc::new(cfg);
    rt.block_on(async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let tls = tokio_rustls::TlsConnector::from(cfg.clone()).connect("localhost".try_into().unwrap(), tcp).await.unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        assert_eq!(tls.get_ref().1.negotiated_key_exchange_group().map(|g| g.name()), Some(NamedGroup::X25519MLKEM768));
        let (mut send, conn) = h2::client::handshake(tls).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = http::Request::builder().method("GET").uri("https://localhost/").body(()).unwrap();
        let (resp, _) = send.send_request(req, true).unwrap();
        let resp = resp.await.unwrap();
        assert_eq!(resp.status(), 200);
        // HTTP/3: QUIC on the same port's UDP side, its handshake with the hybrid alone.
        let mut cfg = client_config(provider(&[X25519MLKEM768]), &[&rustls::version::TLS13]);
        cfg.alpn_protocols = vec![b"h3".to_vec()];
        let quic = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(cfg).unwrap()));
        let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        endpoint.set_default_client_config(quic);
        let conn = tokio::time::timeout(Duration::from_secs(20), endpoint.connect(format!("127.0.0.1:{port}").parse().unwrap(), "localhost").unwrap()).await.expect("the QUIC handshake ends").expect("QUIC with the hybrid alone connects");
        let data = conn.handshake_data().unwrap().downcast::<quinn::crypto::rustls::HandshakeData>().unwrap();
        assert_eq!(data.protocol.as_deref(), Some(&b"h3"[..]));
        conn.close(0u32.into(), b"done");
        endpoint.wait_idle().await;
    });
}

// ---- Q-1871: outbound ----------------------------------------------------------------------

/// A TLS server of the test's own that takes `groups` alone and answers each request `ok`: its
/// port, and the group settled on for each connection it answered.
fn peer(d: &Path, groups: &'static [Kx]) -> (u16, std::sync::mpsc::Receiver<NamedGroup>) {
    use rustls::pki_types::pem::PemObject;
    let chain: Vec<_> = rustls::pki_types::CertificateDer::pem_file_iter(d.join("cert.pem")).unwrap().map(|c| c.unwrap()).collect();
    let key = rustls::pki_types::PrivateKeyDer::from_pem_file(d.join("key.pem")).unwrap();
    let cfg = rustls::ServerConfig::builder_with_provider(provider(groups)).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(chain, key).unwrap();
    let cfg = Arc::new(cfg);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // Every connection is taken, for as long as the test runs: a caller may open one it
        // does not use before the one it does.
        loop {
            let Ok((mut sock, _)) = listener.accept() else { return };
            sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut conn = rustls::ServerConnection::new(cfg.clone()).unwrap();
            let mut ok = false;
            {
                let mut tls = rustls::Stream::new(&mut conn, &mut sock);
                let mut seen = Vec::new();
                let mut buf = [0u8; 1024];
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut buf) {
                        Ok(n) if n > 0 => seen.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                if seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    ok = tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").is_ok();
                    let _ = tls.flush();
                }
            }
            conn.send_close_notify();
            let _ = conn.complete_io(&mut sock);
            let group = conn.negotiated_key_exchange_group().map(|g| g.name());
            if let (true, Some(g)) = (ok, group) {
                let _ = tx.send(g);
            }
        }
    });
    (port, rx)
}

/// `quillo run main.qwe` of a script in `d`, with `PORT` set: what it printed.
fn script(d: &Path, port: u16) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe"]).current_dir(d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env("PORT", port.to_string()).stdin(Stdio::null()).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

const CALL: &str = "let r = http.get(`https://127.0.0.1:${env(\"PORT\")}/`, {}, { ca: \"cert.pem\", public_only: false })\nprint(`answer: ${r.status ?? r.error} ${r.body ?? \"\"}`)\n";

#[test]
fn q1871_http_get_reaches_a_server_that_takes_the_hybrid_alone() {
    static HYBRID: [Kx; 1] = [X25519MLKEM768];
    let d = folder("out-hybrid", &[("main.qwe", CALL)]);
    certificate(&d);
    let (port, seen) = peer(&d, &HYBRID);
    let said = script(&d, port);
    assert!(said.contains("answer: 200 ok"), "{}", said);
    assert_eq!(seen.recv_timeout(Duration::from_secs(20)).unwrap(), NamedGroup::X25519MLKEM768);
}

#[test]
fn q1871_http_get_settles_on_the_hybrid_with_a_server_that_takes_any_and_on_a_classical_group_with_one_that_knows_no_other() {
    static ANY_CLASSICAL_FIRST: [Kx; 4] = [SECP384R1, SECP256R1, X25519, X25519MLKEM768];
    static X: [Kx; 1] = [X25519];
    static P256: [Kx; 1] = [SECP256R1];
    static P384: [Kx; 1] = [SECP384R1];
    for (name, groups, want) in [
        ("any", &ANY_CLASSICAL_FIRST[..], None),
        ("x25519", &X[..], Some(NamedGroup::X25519)),
        ("p256", &P256[..], Some(NamedGroup::secp256r1)),
        ("p384", &P384[..], Some(NamedGroup::secp384r1)),
    ] {
        let d = folder(&format!("out-{name}"), &[("main.qwe", CALL)]);
        certificate(&d);
        let (port, seen) = peer(&d, groups);
        let said = script(&d, port);
        assert!(said.contains("answer: 200 ok"), "{}: {}", name, said);
        let group = seen.recv_timeout(Duration::from_secs(20)).unwrap();
        // With a server that takes any (and lists the classical ones first), the call's own
        // order holds: the hybrid, which it offers first.
        assert_eq!(group, want.unwrap_or(NamedGroup::X25519MLKEM768), "{}", name);
    }
}

#[test]
fn q1871_every_agent_of_quillos_own_offers_the_hybrid_first() {
    // The provider's list, as every configuration of Quillo's is given it.
    let groups = quillo::tls::groups();
    assert_eq!(groups.first().map(String::as_str), Some("X25519MLKEM768"), "{:?}", groups);
    assert!(groups.iter().any(|g| g == "X25519") && groups.iter().any(|g| g == "secp256r1"), "{:?}", groups);
    // The agent that `quillo install`, `quillo add`, the services' calls and push are built on,
    // against a server that takes the hybrid alone: the handshake's key exchange is made (the
    // call then fails at the certificate, which no public root signed: the roots are the
    // bundled ones, as before).
    static HYBRID: [Kx; 1] = [X25519MLKEM768];
    let d = folder("agent", &[]);
    certificate(&d);
    let (port, _seen) = peer(&d, &HYBRID);
    let e = quillo::tls::agent().timeout(Duration::from_secs(20)).build().get(&format!("https://127.0.0.1:{port}/")).call().unwrap_err().to_string();
    assert!(e.contains("UnknownIssuer") || e.contains("invalid peer certificate"), "{}", e);
    assert!(!e.contains("HandshakeFailure"), "{}", e);
    // And with the ring provider, as ureq builds for itself, the same server refuses the hello:
    // what each of those calls did before.
    let (port, _seen) = peer(&d, &HYBRID);
    let e = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build().get(&format!("https://127.0.0.1:{port}/")).call().unwrap_err().to_string();
    assert!(e.contains("HandshakeFailure"), "{}", e);
}

// ---- Q-1872: what a connection settled on --------------------------------------------------

const TLS_PAGE: &str = "route GET / = if request.tls == null { `none ${request.scheme}` } else { `${request.tls.version} ${request.tls.group ?? \"-\"} ${request.tls.cipher ?? \"-\"} ${request.scheme}` }\n";

fn body(answer: &str) -> &str {
    answer.rsplit("\r\n\r\n").next().unwrap_or("")
}

#[test]
fn q1872_a_request_says_the_version_the_group_and_the_suite_its_connection_settled_on() {
    let d = folder("request-tls", &[("main.qwe", TLS_PAGE)]);
    let (_s, port) = https(&d, &["--metrics"]);
    for (groups, versions, want) in [
        (&[X25519MLKEM768][..], &[&rustls::version::TLS13][..], "1.3 X25519MLKEM768 TLS13_"),
        (&[X25519][..], &[&rustls::version::TLS13][..], "1.3 X25519 TLS13_"),
        (&[SECP256R1][..], &[&rustls::version::TLS13][..], "1.3 secp256r1 TLS13_"),
        (&[SECP384R1][..], &[&rustls::version::TLS13][..], "1.3 secp384r1 TLS13_"),
        (&[X25519][..], &[&rustls::version::TLS12][..], "1.2 X25519 TLS_ECDHE_"),
    ] {
        let (_, _, answer) = get(port, groups, versions).unwrap();
        assert!(body(&answer).starts_with(want) && body(&answer).ends_with(" https"), "{}: {}", want, answer);
    }
    // Two requests on one connection say the same.
    let cfg = client_config(provider(&[X25519MLKEM768]), &[&rustls::version::TLS13]);
    let mut conn = rustls::ClientConnection::new(Arc::new(cfg), "localhost".try_into().unwrap()).unwrap();
    let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut answer = Vec::new();
    {
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        tls.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\nGET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
        let _ = tls.read_to_end(&mut answer);
    }
    let answer = String::from_utf8_lossy(&answer);
    assert_eq!(answer.matches("1.3 X25519MLKEM768 TLS13_").count(), 2, "{}", answer);
    // The count of handshakes, by version and group: five above and this one.
    let (_, _, metrics) = get_path(port, "/_quillo/metrics");
    for line in [
        "quillo_tls_handshakes_total{version=\"1.3\",group=\"X25519MLKEM768\"} 2",
        "quillo_tls_handshakes_total{version=\"1.3\",group=\"X25519\"} 2",
        "quillo_tls_handshakes_total{version=\"1.3\",group=\"secp256r1\"} 1",
        "quillo_tls_handshakes_total{version=\"1.3\",group=\"secp384r1\"} 1",
        "quillo_tls_handshakes_total{version=\"1.2\",group=\"X25519\"} 1",
        "quillo_tls_handshakes_total{version=\"1.2\",group=\"secp256r1\"} 0",
        "quillo_tls_handshakes_total{version=\"1.3\",group=\"unknown\"} 0",
    ] {
        assert!(metrics.contains(line), "{}: {}", line, metrics);
    }
    assert!(!metrics.contains("version=\"1.2\",group=\"X25519MLKEM768\""), "{}", metrics);
}

/// `GET path` over TLS 1.3 with X25519: the group, the version, the answer.
fn get_path(port: u16, path: &str) -> (Option<NamedGroup>, Option<ProtocolVersion>, String) {
    let cfg = client_config(provider(&[X25519]), &[&rustls::version::TLS13]);
    let mut conn = rustls::ClientConnection::new(Arc::new(cfg), "localhost".try_into().unwrap()).unwrap();
    let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut answer = Vec::new();
    {
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        tls.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        let _ = tls.read_to_end(&mut answer);
    }
    (conn.negotiated_key_exchange_group().map(|g| g.name()), conn.protocol_version(), String::from_utf8_lossy(&answer).to_string())
}

#[test]
fn q1872_http2_says_it_too_and_http3_says_the_version_alone() {
    let d = folder("request-tls-h2-h3", &[("main.qwe", TLS_PAGE)]);
    let (_s, port) = https(&d, &["--metrics"]);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let mut cfg = client_config(provider(&[X25519MLKEM768]), &[&rustls::version::TLS13]);
        cfg.alpn_protocols = vec![b"h2".to_vec()];
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let tls = tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect("localhost".try_into().unwrap(), tcp).await.unwrap();
        let (mut send, conn) = h2::client::handshake(tls).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        for _ in 0..2 {
            let req = http::Request::builder().method("GET").uri("https://localhost/").body(()).unwrap();
            let (resp, _) = send.send_request(req, true).unwrap();
            let mut resp = resp.await.unwrap();
            let mut got = Vec::new();
            while let Some(chunk) = resp.body_mut().data().await {
                got.extend_from_slice(&chunk.unwrap());
            }
            let got = String::from_utf8_lossy(&got).to_string();
            assert!(got.starts_with("1.3 X25519MLKEM768 TLS13_") && got.ends_with(" https"), "{}", got);
        }
    });
    // HTTP/3, by Quillo's own client: the version, and no group or suite (quinn tells neither).
    let call = format!("let r = http.get(\"https://127.0.0.1:{port}/\", {{}}, {{ ca: \"cert.pem\", http: \"3\", public_only: false }})\nprint(`h3: ${{r.body ?? r.error}}`)\n");
    std::fs::write(d.join("call.qwe"), call).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "call.qwe"]).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null()).output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(said.contains("h3: 1.3 - - https"), "{}", said);
    let (_, _, metrics) = get_path(port, "/_quillo/metrics");
    assert!(metrics.contains("quillo_tls_handshakes_total{version=\"1.3\",group=\"unknown\"} 1"), "{}", metrics);
    assert!(metrics.contains("quillo_tls_handshakes_total{version=\"1.3\",group=\"X25519MLKEM768\"} 1"), "{}", metrics);
}

#[test]
fn q1872_plain_http_has_no_tls_and_a_client_cannot_say_it_has() {
    let d = folder("request-tls-plain", &[("main.qwe", TLS_PAGE)]);
    let s = support::serve(&d.join("main.qwe"), &[]);
    let a = support::send(s.port, "GET", "/", &[], "");
    assert_eq!((a.status, a.body.as_str()), (200, "none http"));
    // The mark is Quillo's own: one a client sends is dropped, whatever it says.
    for forged in ["https 1.3 X25519MLKEM768 TLS13_AES_256_GCM_SHA384", "https", "https 1.3", ""] {
        let a = support::send(s.port, "GET", "/", &[("x-quillo-tls", forged)], "");
        assert_eq!((a.status, a.body.as_str()), (200, "none http"), "{}", forged);
    }
}


// ---- Q-1872, slice 2b: `--tls-min`, `--post-quantum`, their policy keys, and `--secure` ------

const V12: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS12];
const V13: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];
const BOTH: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13, &rustls::version::TLS12];

/// Whether the handshake ended and the page came: a refusal is an error or no answer.
fn served(port: u16, groups: &[Kx], versions: &[&'static rustls::SupportedProtocolVersion]) -> Option<(NamedGroup, ProtocolVersion)> {
    match get(port, groups, versions) {
        Ok((Some(g), Some(v), answer)) if answer.contains("hello over tls") => Some((g, v)),
        _ => None,
    }
}

#[test]
fn q1872_tls_min_refuses_tls_12_and_only_that() {
    let d = folder("tls-min", &[("main.qwe", PAGE)]);
    // Not given, and given as 1.2: TLS 1.2 is taken, as before.
    for more in [&[][..], &["--tls-min", "1.2"]] {
        let (_s, port) = https(&d, more);
        assert_eq!(served(port, &[X25519], V12), Some((NamedGroup::X25519, ProtocolVersion::TLSv1_2)), "{:?}", more);
        assert_eq!(served(port, &[X25519MLKEM768], V13), Some((NamedGroup::X25519MLKEM768, ProtocolVersion::TLSv1_3)));
    }
    let (_s, port) = https(&d, &["--tls-min", "1.3"]);
    for groups in [&[X25519][..], &[SECP256R1], &[SECP384R1, X25519]] {
        assert_eq!(served(port, groups, V12), None, "TLS 1.2 is refused");
    }
    // A client that has both is served on 1.3; one with 1.3 and no post-quantum group too:
    // the least version says nothing of the group.
    assert_eq!(served(port, &[X25519MLKEM768, X25519], BOTH), Some((NamedGroup::X25519MLKEM768, ProtocolVersion::TLSv1_3)));
    assert_eq!(served(port, &[X25519], V13), Some((NamedGroup::X25519, ProtocolVersion::TLSv1_3)));
    assert_eq!(served(port, &[SECP256R1], BOTH), Some((NamedGroup::secp256r1, ProtocolVersion::TLSv1_3)));
    // And the server is still there after the refusals.
    assert!(served(port, &[X25519], V13).is_some());
}

#[test]
fn q1872_post_quantum_require_refuses_a_client_without_the_hybrid() {
    let d = folder("pq-require", &[("main.qwe", PAGE)]);
    // `prefer` is what no option says: a classical client is served.
    let (_s, port) = https(&d, &["--post-quantum", "prefer"]);
    assert_eq!(served(port, &[X25519], V13), Some((NamedGroup::X25519, ProtocolVersion::TLSv1_3)));
    assert_eq!(served(port, &[X25519], V12), Some((NamedGroup::X25519, ProtocolVersion::TLSv1_2)));
    let (_s, port) = https(&d, &["--post-quantum", "require"]);
    for groups in [&[X25519][..], &[SECP256R1], &[SECP384R1], &[X25519, SECP256R1, SECP384R1]] {
        assert_eq!(served(port, groups, V13), None, "a classical group is refused");
        // TLS 1.2 has no hybrid group: refused whatever it offers.
        assert_eq!(served(port, groups, V12), None);
    }
    assert_eq!(served(port, &[X25519MLKEM768], V13), Some((NamedGroup::X25519MLKEM768, ProtocolVersion::TLSv1_3)));
    // A client that lists a classical group first and sends its key for that one is asked for
    // the hybrid's, and gets the hybrid: its order does not decide here.
    assert_eq!(served(port, &[X25519, X25519MLKEM768], BOTH), Some((NamedGroup::X25519MLKEM768, ProtocolVersion::TLSv1_3)));
    assert_eq!(served(port, &[SECP256R1, SECP384R1, X25519MLKEM768], V13), Some((NamedGroup::X25519MLKEM768, ProtocolVersion::TLSv1_3)));
    // Both options at once, and `require` with a least version of 1.2: the same.
    for more in [&["--post-quantum", "require", "--tls-min", "1.3"][..], &["--tls-min", "1.2", "--post-quantum", "require"]] {
        let (_s, port) = https(&d, more);
        assert_eq!(served(port, &[X25519], BOTH), None, "{:?}", more);
        assert_eq!(served(port, &[X25519], V12), None, "{:?}", more);
        assert!(served(port, &[X25519MLKEM768], V13).is_some(), "{:?}", more);
    }
}

/// A QUIC handshake with `groups` alone and `alpn`, to `port`: whether it connected.
fn quic_connects(port: u16, groups: &[Kx], alpn: &[u8]) -> bool {
    let mut cfg = client_config(provider(groups), V13);
    cfg.alpn_protocols = vec![alpn.to_vec()];
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let quic = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(cfg).unwrap()));
        let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        endpoint.set_default_client_config(quic);
        let ok = matches!(tokio::time::timeout(Duration::from_secs(20), endpoint.connect(format!("127.0.0.1:{port}").parse().unwrap(), "localhost").unwrap()).await, Ok(Ok(_)));
        endpoint.close(0u32.into(), b"done");
        ok
    })
}

/// WebTransport's listener opens a moment after the HTTP port: a handshake that `groups` should
/// pass, tried until it does.
fn listens(port: u16, groups: &[Kx]) -> bool {
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        if quic_connects(port, groups, b"h3") {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn free_udp_port() -> u16 {
    loop {
        let port = support::free_port();
        if std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

#[test]
fn q1872_post_quantum_require_holds_on_http2_http3_and_webtransport() {
    let d = folder("pq-require-quic", &[("main.qwe", "channel.on(\"room\", (m, peer) => { })\nroute GET / = \"hello over tls\"\n")]);
    let (_s, port) = https(&d, &["--post-quantum", "require"]);
    // HTTP/2: the same listener, so the same refusal in the handshake.
    let rt = tokio::runtime::Runtime::new().unwrap();
    for (groups, taken) in [(&[X25519][..], false), (&[X25519MLKEM768], true)] {
        let mut cfg = client_config(provider(groups), V13);
        cfg.alpn_protocols = vec![b"h2".to_vec()];
        let ok = rt.block_on(async {
            let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect("localhost".try_into().unwrap(), tcp).await.is_ok()
        });
        assert_eq!(ok, taken, "HTTP/2 with {:?}", groups.iter().map(|g| g.name()).collect::<Vec<_>>());
    }
    // HTTP/3 on the port's UDP side.
    assert!(quic_connects(port, &[X25519MLKEM768], b"h3"));
    assert!(!quic_connects(port, &[X25519], b"h3"), "QUIC with a classical group is refused");
    assert!(!quic_connects(port, &[SECP256R1, X25519], b"h3"));
    // WebTransport's own listener (a server without `--https` has one), whose TLS another crate
    // builds: with the certificate given, and with the one Quillo makes itself.
    for cert in [true, false] {
        let wt = free_udp_port();
        let (_s, port) = started(&d, if cert { &[][..] } else { &["--watch"] }, &["--post-quantum", "require", "--wt-port", &wt.to_string()]);
        // The listener opens when the first page asks how to connect.
        assert_eq!(support::send(port, "POST", "/_quillo/wt-ticket", &[], "{}").status, 200);
        assert!(listens(wt, &[X25519MLKEM768]), "WebTransport with the hybrid connects");
        assert!(!quic_connects(wt, &[X25519], b"h3"), "WebTransport with a classical group is refused");
        assert!(quic_connects(wt, &[X25519, X25519MLKEM768], b"h3"));
    }
    // Without the option both listeners take the classical client, as before.
    let wt = free_udp_port();
    let (_s, port) = started(&d, &[], &["--wt-port", &wt.to_string()]);
    assert_eq!(support::send(port, "POST", "/_quillo/wt-ticket", &[], "{}").status, 200);
    assert!(listens(wt, &[X25519]));
    assert!(quic_connects(wt, &[X25519MLKEM768], b"h3"));
    let (_s, port) = https(&d, &[]);
    assert!(quic_connects(port, &[X25519], b"h3"));
}

#[test]
fn q1872_secure_requires_tls_13_and_does_not_require_post_quantum() {
    let d = folder("secure-tls", &[("main.qwe", PAGE)]);
    let (_s, port) = https(&d, &["--secure"]);
    assert_eq!(served(port, &[X25519], V12), None, "TLS 1.2 is refused under --secure");
    assert_eq!(served(port, &[X25519MLKEM768], V12), None);
    // Preferred, not required: the hybrid where it is offered, a classical group where not.
    assert_eq!(served(port, &[X25519MLKEM768, X25519], BOTH), Some((NamedGroup::X25519MLKEM768, ProtocolVersion::TLSv1_3)));
    assert_eq!(served(port, &[X25519], BOTH), Some((NamedGroup::X25519, ProtocolVersion::TLSv1_3)));
    // `--tls-min 1.2` beside it loosens nothing; `--post-quantum require` beside it adds.
    let (_s, port) = https(&d, &["--secure", "--tls-min", "1.2"]);
    assert_eq!(served(port, &[X25519], V12), None);
    assert!(served(port, &[X25519], V13).is_some());
    let (_s, port) = https(&d, &["--secure", "--post-quantum", "require"]);
    assert_eq!(served(port, &[X25519], V13), None);
    assert!(served(port, &[X25519MLKEM768], V13).is_some());
}

#[test]
fn q1872_a_policy_forces_the_least_version_and_the_hybrid() {
    let d = folder("tls-policy", &[("main.qwe", PAGE), ("quillo.policy", "[run]\ntls_min = \"1.3\"\n")]);
    // No option, and the weaker option: the policy holds.
    for more in [&[][..], &["--tls-min", "1.2"]] {
        let (_s, port) = https(&d, more);
        assert_eq!(served(port, &[X25519], V12), None, "{:?}", more);
        assert_eq!(served(port, &[X25519], V13), Some((NamedGroup::X25519, ProtocolVersion::TLSv1_3)), "{:?}", more);
    }
    // A later layer that says the weaker value takes nothing back; one that says the stronger adds.
    std::fs::write(d.join("host.toml"), "[run]\ntls_min = \"1.3\"\npost_quantum = \"require\"\n").unwrap();
    std::fs::write(d.join("quillo.policy"), "[run]\ntls_min = \"1.2\"\npost_quantum = \"prefer\"\n").unwrap();
    let (_s, port) = https(&d, &["--policy", "host.toml", "--post-quantum", "prefer"]);
    assert_eq!(served(port, &[X25519], V12), None);
    assert_eq!(served(port, &[X25519], V13), None);
    assert!(served(port, &[X25519MLKEM768], V13).is_some());
    // The weaker values alone are what no policy says.
    let (_s, port) = https(&d, &[]);
    assert!(served(port, &[X25519], V12).is_some());
    // `post_quantum = "require"` alone refuses TLS 1.2 too.
    std::fs::write(d.join("quillo.policy"), "[run]\npost_quantum = \"require\"\n").unwrap();
    let (_s, port) = https(&d, &[]);
    assert_eq!(served(port, &[X25519], V12), None);
    assert_eq!(served(port, &[X25519], V13), None);
    assert!(served(port, &[X25519, X25519MLKEM768], V13).is_some());
}

/// `quillo <args>` in a folder of `files`, with no host policy read: its status and what it wrote.
fn cli(name: &str, files: &[(&str, &str)], args: &[&str]) -> (Option<i32>, String) {
    let d = folder(name, files);
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(args).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null()).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn q1872_a_value_that_is_neither_is_refused_before_anything_starts() {
    for (option, wrong, said) in [
        ("--tls-min", "1.1", "quillo: --tls-min is 1.2 or 1.3, got \"1.1\""),
        ("--tls-min", "1.4", "quillo: --tls-min is 1.2 or 1.3, got \"1.4\""),
        ("--tls-min", "", "quillo: --tls-min is 1.2 or 1.3, got \"\""),
        ("--tls-min", "TLS1.3", "quillo: --tls-min is 1.2 or 1.3, got \"TLS1.3\""),
        ("--tls-min", "1.3 ", "quillo: --tls-min is 1.2 or 1.3, got \"1.3 \""),
        ("--tls-min", "１.３", "quillo: --tls-min is 1.2 or 1.3, got \"１.３\""),
        ("--post-quantum", "yes", "quillo: --post-quantum is prefer or require, got \"yes\""),
        ("--post-quantum", "Require", "quillo: --post-quantum is prefer or require, got \"Require\""),
        ("--post-quantum", "", "quillo: --post-quantum is prefer or require, got \"\""),
        ("--post-quantum", "off", "quillo: --post-quantum is prefer or require, got \"off\""),
    ] {
        let (code, out) = cli("bad-value", &[("main.qwe", PAGE)], &["run", option, wrong, "--port", "0", "main.qwe"]);
        assert_eq!(code, Some(2), "{} {:?}: {}", option, wrong, out);
        assert_eq!(out.trim_end(), said, "{} {:?}", option, wrong);
    }
    // No value at all.
    for option in ["--tls-min", "--post-quantum"] {
        let (code, out) = cli("no-value", &[("main.qwe", PAGE)], &["run", "main.qwe", option]);
        assert_eq!(code, Some(2), "{}", out);
        assert!(out.contains(&format!("`{}` needs a value", option)), "{}", out);
    }
    // The help names both.
    let (_, help) = cli("help", &[], &["run", "--help"]);
    assert!(help.contains("--tls-min V") && help.contains("--post-quantum M"), "{}", help);
}

#[test]
fn q1872_the_policy_keys_say_what_they_take_and_quillo_policy_shows_them() {
    for (text, said) in [
        ("[run]\ntls_min = \"1.1\"\n", "quillo.policy:2: `run.tls_min` is \"1.2\" or \"1.3\", as `--tls-min` takes, not \"1.1\""),
        ("[run]\ntls_min = true\n", "quillo.policy:2: `run.tls_min` is \"1.2\" or \"1.3\", as `--tls-min` takes, not true"),
        ("[run]\ntls_min = \"\"\n", "quillo.policy:2: `run.tls_min` is \"1.2\" or \"1.3\", as `--tls-min` takes, not \"\""),
        ("[run]\npost_quantum = \"always\"\n", "quillo.policy:2: `run.post_quantum` is \"prefer\" or \"require\", as `--post-quantum` takes, not \"always\""),
        ("[run]\npost_quantum = true\n", "quillo.policy:2: `run.post_quantum` is \"prefer\" or \"require\", as `--post-quantum` takes, not true"),
        ("[run]\npost_quantum = [\"require\"]\n", "quillo.policy:2: `run.post_quantum` is \"prefer\" or \"require\", as `--post-quantum` takes, not"),
    ] {
        let (code, out) = cli("pol-wrong", &[("main.qwe", PAGE), ("quillo.policy", text)], &["check", "main.qwe"]);
        assert_eq!(code, Some(2), "{}: {}", text, out);
        assert!(out.contains(said), "{}: {}", text, out);
    }
    let (code, out) = cli("pol-said", &[("main.qwe", PAGE), ("quillo.policy", "[run]\ntls_min = \"1.3\"\npost_quantum = \"require\"\n")], &["policy", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", out);
    assert!(out.contains("  run.tls_min = \"1.3\" (--tls-min 1.3) (quillo.policy)"), "{}", out);
    assert!(out.contains("  run.post_quantum = \"require\" (--post-quantum require) (quillo.policy)"), "{}", out);
    // The first layer that said it is named.
    let (_, out) = cli("pol-said-2", &[("main.qwe", PAGE), ("quillo.policy", "[run]\ntls_min = \"1.3\"\n"), ("host.toml", "[run]\ntls_min = \"1.3\"\n")], &["policy", "--policy", "host.toml", "main.qwe"]);
    assert!(out.contains("  run.tls_min = \"1.3\" (--tls-min 1.3) (host.toml)"), "{}", out);
    // The weaker values are what no policy says: not shown.
    let (code, out) = cli("pol-said-3", &[("main.qwe", PAGE), ("quillo.policy", "[run]\ntls_min = \"1.2\"\npost_quantum = \"prefer\"\ncheck = true\n")], &["policy", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", out);
    assert!(out.contains("run.check = true") && !out.contains("run.tls_min") && !out.contains("run.post_quantum"), "{}", out);
}
