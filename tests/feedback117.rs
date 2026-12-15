//! FEEDBACK117.md: the post-quantum key exchange on every TLS door (Q-1870, Q-1871), what a
//! connection settled on and the options that narrow it (Q-1872), and a release's signed
//! manifest (Q-1874; the catalog's two signatures, Q-1873, are tested beside `quillo install`
//! in src/install.rs and src/signed.rs), a service's token algorithms (Q-1875), the length of a
//! signing secret (Q-1877) and a package's hash (Q-1880).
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
    // Offered behind a classical group, it is taken too: since rustls 0.23.49 the server
    // settles on the strongest group the client lists, where it kept the client's first (the
    // user's decision of 2026-12-15 to move to it; FEEDBACK125.md, Q-2038; branch
    // feedback123-130).
    for groups in [&[X25519, X25519MLKEM768][..], &[SECP384R1, SECP256R1, X25519, X25519MLKEM768][..]] {
        let (group, _, answer) = get(port, groups, &[&rustls::version::TLS13]).unwrap();
        assert_eq!(group, Some(NamedGroup::X25519MLKEM768), "{:?}", groups);
        assert!(answer.starts_with("HTTP/1.1 200"), "{}", answer);
    }
}

#[test]
fn q1870_a_client_that_knows_no_post_quantum_group_is_served_as_before() {
    let d = folder("classical", &[("main.qwe", PAGE)]);
    let (_s, port) = https(&d, &[]);
    for (groups, want) in [(&[X25519][..], NamedGroup::X25519), (&[SECP256R1][..], NamedGroup::secp256r1), (&[SECP384R1, X25519][..], NamedGroup::X25519), (&[X25519, SECP256R1, SECP384R1][..], NamedGroup::X25519)] {
        let (group, version, answer) = get(port, groups, &[&rustls::version::TLS13]).unwrap();
        assert_eq!(group, Some(want), "{:?}", groups);
        assert_eq!(version, Some(ProtocolVersion::TLSv1_3));
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("hello over tls"), "{:?}: {}", groups, answer);
    }
    // P-384 alone is not served where no policy names it (the user's decision of 2026-12-15,
    // with rustls 0.23.49, which would put it before X25519 at 2.4 times the work;
    // FEEDBACK125.md, Q-2037; branch feedback123-130): it was, until then.
    assert!(get(port, &[SECP384R1], &[&rustls::version::TLS13]).is_err());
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

/// `--register`'s call to limer, the one agent Q-1871 missed: it was `ureq::post`, ureq's own
/// agent on ring, and it carries limer's admin secret with every heartbeat (FEEDBACK125.md,
/// Q-2031; branch feedback123-130). Against a server that takes the hybrid alone the key
/// exchange is now made, and the call stops at the certificate, which no public root signed.
#[test]
fn q2031_registering_with_limer_offers_the_hybrid() {
    use std::io::BufRead;
    static HYBRID: [Kx; 1] = [X25519MLKEM768];
    static CLASSICAL: [Kx; 3] = [X25519, SECP256R1, SECP384R1];
    // With a server that knows no post-quantum group the call goes as far, as before.
    for (name, groups) in [("hybrid", &HYBRID[..]), ("classical", &CLASSICAL[..])] {
        let d = folder(&format!("register-{name}"), &[("main.qwe", "route GET / = \"hi\"\n")]);
        certificate(&d);
        let (limer, _seen) = peer(&d, groups);
        let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
            .args(["run", "main.qwe", "--port", &support::free_port().to_string(), "--register", &format!("https://127.0.0.1:{limer}")])
            .current_dir(&d)
            .env_remove("QUILLO_POLICY")
            .env_remove("QUILLO_POLICY_PATH")
            .env("LIMER_ADMIN_SECRET", "a limer secret for this test, long enough")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start quillo");
        let err = child.stderr.take().unwrap();
        let _guard = support::Guard::new(child);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                if line.contains("register") {
                    let _ = tx.send(line);
                    return;
                }
            }
        });
        let said = rx.recv_timeout(Duration::from_secs(30)).expect("a line about registering");
        assert!(said.contains(&format!("cannot register with limer at https://127.0.0.1:{limer}: ")), "{}: {}", name, said);
        assert!(said.contains("certificate"), "{}: {}", name, said);
        assert!(!said.to_lowercase().contains("handshake"), "{}: {}", name, said);
    }
}

// ---- Q-1872: what a connection settled on --------------------------------------------------

const TLS_PAGE: &str = "route GET / = if request.tls == null { `none ${request.scheme}` } else { `${request.tls.version} ${request.tls.group ?? \"-\"} ${request.tls.cipher ?? \"-\"} ${request.scheme}` }\n";

fn body(answer: &str) -> &str {
    answer.rsplit("\r\n\r\n").next().unwrap_or("")
}

#[test]
fn q1872_a_request_says_the_version_the_group_and_the_suite_its_connection_settled_on() {
    // P-384 is taken where a policy names it (the user's decision of 2026-12-15; FEEDBACK125.md,
    // Q-2037; branch feedback123-130): this one names it, with what a door takes by default.
    let d = folder("request-tls", &[("main.qwe", TLS_PAGE), ("quillo.policy", "[run]\ntls_groups = [\"X25519MLKEM768\", \"X25519\", \"P-256\", \"P-384\"]\n")]);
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

// ---- Q-1874: a runner is taken by the release's signed manifest ------------------------------

/// A release mirror on this machine: `files` by path, anything else 404, until dropped.
struct Mirror {
    port: u16,
    stop: Arc<std::sync::atomic::AtomicBool>,
    asked: Arc<std::sync::Mutex<Vec<String>>>,
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn mirror(files: Vec<(String, Vec<u8>)>) -> Mirror {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (stopped, said) = (stop.clone(), asked.clone());
    std::thread::spawn(move || {
        while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
            let Ok((mut s, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut buf = [0u8; 2048];
            let k = s.read(&mut buf).unwrap_or(0);
            let path = String::from_utf8_lossy(&buf[..k]).split_whitespace().nth(1).unwrap_or("").to_string();
            said.lock().unwrap().push(path.clone());
            let (status, body) = match files.iter().find(|(p, _)| *p == path) {
                Some((_, body)) => ("200 OK", body.clone()),
                None => ("404 Not Found", Vec::new()),
            };
            let _ = s.write_all(format!("HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", status, body.len()).as_bytes());
            let _ = s.write_all(&body);
        }
    });
    Mirror { port, stop, asked }
}

/// The other Linux than this machine's, so the build downloads its runner.
fn cross() -> (&'static str, &'static str, u16) {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("linux-arm64", "aarch64-unknown-linux-gnu", 183)
    } else {
        ("linux-x86_64", "x86_64-unknown-linux-gnu", 62)
    }
}

/// The least file that reads as an ELF executable of `machine`.
fn elf(machine: u16) -> Vec<u8> {
    let mut buf = vec![0u8; 4096];
    buf[0..4].copy_from_slice(b"\x7fELF");
    (buf[4], buf[5], buf[6]) = (2, 1, 1);
    buf[16..18].copy_from_slice(&2u16.to_le_bytes());
    buf[18..20].copy_from_slice(&machine.to_le_bytes());
    buf[20..24].copy_from_slice(&1u32.to_le_bytes());
    buf[24..32].copy_from_slice(&0x400000u64.to_le_bytes());
    buf[32..40].copy_from_slice(&64u64.to_le_bytes());
    buf[52..54].copy_from_slice(&64u16.to_le_bytes());
    buf[54..56].copy_from_slice(&56u16.to_le_bytes());
    buf[56..58].copy_from_slice(&1u16.to_le_bytes());
    buf[64..68].copy_from_slice(&1u32.to_le_bytes());
    buf[68..72].copy_from_slice(&5u32.to_le_bytes());
    buf[80..88].copy_from_slice(&0x400000u64.to_le_bytes());
    buf[88..96].copy_from_slice(&0x400000u64.to_le_bytes());
    buf[96..104].copy_from_slice(&4096u64.to_le_bytes());
    buf[104..112].copy_from_slice(&4096u64.to_le_bytes());
    buf[112..120].copy_from_slice(&0x1000u64.to_le_bytes());
    buf
}

/// `content` as the file `quillo` in a `.tar.gz`, as a release's archive has it.
fn tgz(content: &[u8]) -> Vec<u8> {
    let mut header = [0u8; 512];
    header[..6].copy_from_slice(b"quillo");
    header[100..108].copy_from_slice(b"0000755\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    header[124..136].copy_from_slice(format!("{:011o}\0", content.len()).as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let csum: u32 = header.iter().map(|&b| b as u32).sum();
    header[148..156].copy_from_slice(format!("{:06o}\0 ", csum).as_bytes());
    let mut tar = header.to_vec();
    tar.extend_from_slice(content);
    tar.extend(vec![0u8; (512 - content.len() % 512) % 512 + 1024]);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{:02x}", b)).collect()
}

fn b64url(bytes: &[u8]) -> String {
    quillo::crypto::b64url(bytes)
}

/// A signer of the test's own: one key pair of each scheme, as a release has.
struct Signer {
    ed: ring::signature::Ed25519KeyPair,
    ml: aws_lc_rs::signature::PqdsaKeyPair,
}

impl Signer {
    fn new() -> Signer {
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        Signer { ed: ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap(), ml: aws_lc_rs::signature::PqdsaKeyPair::generate(&aws_lc_rs::signature::ML_DSA_65_SIGNING).unwrap() }
    }

    /// Its public keys as `QUILLO_RELEASE_KEY` takes them: both, or the first alone.
    fn keys(&self, both: bool) -> String {
        use aws_lc_rs::signature::KeyPair as _;
        use ring::signature::KeyPair as _;
        let ed = b64url(self.ed.public_key().as_ref());
        if both {
            format!("{},{}", ed, b64url(self.ml.public_key().as_ref()))
        } else {
            ed
        }
    }

    fn ed_sig(&self, bytes: &[u8]) -> Vec<u8> {
        format!("{}\n", b64url(self.ed.sign(bytes).as_ref())).into_bytes()
    }

    fn ml_sig(&self, bytes: &[u8]) -> Vec<u8> {
        let mut sig = vec![0u8; 3309];
        let n = self.ml.sign(bytes, &mut sig).unwrap();
        format!("{}\n", b64url(&sig[..n])).into_bytes()
    }
}

/// `quillo build --binary --target <the other Linux>` against the mirror at `url`, with a cache
/// of its own: whether it built, and what it said.
fn cross_build(name: &str, url: &str, key: Option<&str>) -> (bool, String) {
    let d = folder(&format!("release-{}", name), &[("main.qwe", "print(1)\n")]);
    let cache = support::temp_dir(&format!("feedback117-runners-{}", name));
    let mut c = Command::new(env!("CARGO_BIN_EXE_quillo"));
    c.args(["build", "main.qwe", "--binary", "--target", cross().0, "-o", "out"]).env("QUILLO_RUNNER_CACHE", &cache).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("QUILLO_RELEASE_KEY").env_remove("QUILLO_RELEASE_URL").stdin(Stdio::null());
    if !url.is_empty() {
        c.env("QUILLO_RELEASE_URL", url);
    }
    if let Some(key) = key {
        c.env("QUILLO_RELEASE_KEY", key);
    }
    let out = c.output().unwrap();
    let built = out.status.success() && d.join("out").is_file();
    let _ = std::fs::remove_dir_all(&cache);
    (built, format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A release's files as the mirror serves them: the archive, and the manifest with its two
/// signatures by `signer` (each as given, or left out).
fn release(archive: &[u8], manifest: &[u8], first: Option<Vec<u8>>, second: Option<Vec<u8>>) -> Vec<(String, Vec<u8>)> {
    let asset = format!("quillo-v{}-{}.tar.gz", env!("CARGO_PKG_VERSION"), cross().1);
    let mut files = vec![(format!("/{}", asset), archive.to_vec()), ("/SHA256SUMS".to_string(), manifest.to_vec())];
    files.extend(first.map(|s| ("/SHA256SUMS.sig".to_string(), s)));
    files.extend(second.map(|s| ("/SHA256SUMS.mldsa.sig".to_string(), s)));
    files
}

#[test]
fn q1874_a_runner_is_taken_by_the_manifest_both_keys_signed() {
    let version = env!("CARGO_PKG_VERSION");
    let (_, triple, machine) = cross();
    let asset = format!("quillo-v{}-{}.tar.gz", version, triple);
    let archive = tgz(&elf(machine));
    let signer = Signer::new();
    let both = signer.keys(true);
    let manifest = format!("# quillo {} release\n{}  some-other-file.zip\n{}  {}\n", version, "0".repeat(64), sha256_hex(&archive), asset).into_bytes();
    let (ed, ml) = (signer.ed_sig(&manifest), signer.ml_sig(&manifest));

    // Signed by both: built, and the `.sha256` beside the archive is not asked for.
    let m = mirror(release(&archive, &manifest, Some(ed.clone()), Some(ml.clone())));
    let (built, said) = cross_build("good", &format!("http://127.0.0.1:{}", m.port), Some(&both));
    assert!(built, "{}", said);
    let asked = m.asked.lock().unwrap().clone();
    assert_eq!(asked, ["/SHA256SUMS", "/SHA256SUMS.sig", "/SHA256SUMS.mldsa.sig", &format!("/{}", asset)], "the manifest and its signatures first, the archive last");

    // One key given: its signature is enough, and the second file is not asked for.
    let m = mirror(release(&archive, &manifest, Some(ed.clone()), None));
    let (built, said) = cross_build("one-key", &format!("http://127.0.0.1:{}", m.port), Some(&signer.keys(false)));
    assert!(built, "{}", said);

    let other = Signer::new();
    let refused = |name: &str, files: Vec<(String, Vec<u8>)>, why: &str| {
        let m = mirror(files);
        let (built, said) = cross_build(name, &format!("http://127.0.0.1:{}", m.port), Some(&both));
        assert!(!built, "{}: {}", name, said);
        assert!(said.contains(why), "{}: {}", name, said);
        // Refused before the archive: nothing of it was downloaded.
        assert!(!m.asked.lock().unwrap().iter().any(|p| p.ends_with(".tar.gz")), "{}: {:?}", name, m.asked.lock().unwrap());
    };
    let not_signed = "is not signed there, so its runner is not taken";
    // A signature missing: each of the two, and the manifest itself (a `.sha256` beside the
    // archive, as releases had before, is not a way around it).
    refused("no-second", release(&archive, &manifest, Some(ed.clone()), None), not_signed);
    refused("no-first", release(&archive, &manifest, None, Some(ml.clone())), not_signed);
    let mut old_style = vec![(format!("/{}", asset), archive.clone()), (format!("/{}.sha256", asset), format!("{}  {}\n", sha256_hex(&archive), asset).into_bytes())];
    refused("no-manifest", old_style.clone(), not_signed);
    old_style.push(("/SHA256SUMS.sig".into(), ed.clone()));
    old_style.push(("/SHA256SUMS.mldsa.sig".into(), ml.clone()));
    refused("signatures-of-nothing", old_style, not_signed);
    // A signature that does not hold: junk, empty, another signer's, the two swapped.
    let first_bad = "is not signed with the release's key (Ed25519, SHA256SUMS.sig)";
    let second_bad = "is not signed with the release's key (ML-DSA-65, SHA256SUMS.mldsa.sig)";
    refused("junk-second", release(&archive, &manifest, Some(ed.clone()), Some(b"not a signature!".to_vec())), second_bad);
    refused("empty-second", release(&archive, &manifest, Some(ed.clone()), Some(Vec::new())), second_bad);
    refused("other-second", release(&archive, &manifest, Some(ed.clone()), Some(other.ml_sig(&manifest))), second_bad);
    refused("other-first", release(&archive, &manifest, Some(other.ed_sig(&manifest)), Some(ml.clone())), first_bad);
    refused("swapped", release(&archive, &manifest, Some(ml.clone()), Some(ed.clone())), first_bad);
    refused("other-both", release(&archive, &manifest, Some(other.ed_sig(&manifest)), Some(other.ml_sig(&manifest))), first_bad);
    // The manifest changed after it was signed: one hash digit, and a line added.
    let mut changed = manifest.clone();
    let at = changed.iter().rposition(|b| *b == b' ').unwrap() - 2;
    changed[at] = if changed[at] == b'0' { b'1' } else { b'0' };
    refused("changed", release(&archive, &changed, Some(ed.clone()), Some(ml.clone())), first_bad);
    let mut longer = manifest.clone();
    longer.extend_from_slice(format!("{}  {}\n", "1".repeat(64), asset).as_bytes());
    refused("longer", release(&archive, &longer, Some(ed.clone()), Some(ml.clone())), first_bad);
    // Signed by the release's own keys, and still not this release's: an older version's
    // manifest (its runner, with a fault since fixed, under this version's name), and one
    // that does not name the file.
    let older = format!("# quillo 0.0.1 release\n{}  {}\n", sha256_hex(&archive), asset).into_bytes();
    refused("older", release(&archive, &older, Some(signer.ed_sig(&older)), Some(signer.ml_sig(&older))), "is not the manifest of release");
    let without = format!("# quillo {} release\n{}  quillo-v{}-other.tar.gz\n", version, sha256_hex(&archive), version).into_bytes();
    refused("unnamed", release(&archive, &without, Some(signer.ed_sig(&without)), Some(signer.ml_sig(&without))), &format!("does not name {}", asset));

    // The manifest holds and the archive is another: refused by its hash, as before.
    let m = mirror(release(&tgz(&elf(machine + 1)), &manifest, Some(ed.clone()), Some(ml.clone())));
    let (built, said) = cross_build("other-archive", &format!("http://127.0.0.1:{}", m.port), Some(&both));
    assert!(!built && said.contains("SHA-256 mismatch"), "{}", said);
}

#[test]
fn q1874_which_keys_a_release_is_held_to() {
    let version = env!("CARGO_PKG_VERSION");
    let (_, triple, machine) = cross();
    let asset = format!("quillo-v{}-{}.tar.gz", version, triple);
    let archive = tgz(&elf(machine));
    // A mirror on this machine with no key named: the `.sha256` beside the archive, as before.
    let m = mirror(vec![(format!("/{}", asset), archive.clone()), (format!("/{}.sha256", asset), format!("{}  {}\n", sha256_hex(&archive), asset).into_bytes())]);
    let (built, said) = cross_build("local", &format!("http://127.0.0.1:{}", m.port), None);
    assert!(built, "{}", said);
    assert!(!m.asked.lock().unwrap().iter().any(|p| p.contains("SHA256SUMS")));
    // A mirror over https with no key named is a copy of Quillo's releases: the manifest is
    // what is asked for (port 1: refused; a connection that fails is not called an unsigned
    // release, which is what a missing file is).
    let (built, said) = cross_build("https", "https://127.0.0.1:1/rel", None);
    assert!(!built && said.contains("downloading https://127.0.0.1:1/rel/SHA256SUMS") && !said.contains("is not signed there"), "{}", said);
    // A `.sha256` there that is no hash is said, as before.
    let junk = mirror(vec![(format!("/{}", asset), archive.clone()), (format!("/{}.sha256", asset), b"not a hash\n".to_vec())]);
    let (built, said) = cross_build("local-junk", &format!("http://127.0.0.1:{}", junk.port), None);
    assert!(!built && said.contains("invalid checksum file at http://127.0.0.1:"), "{}", said);
    // A manifest past 64 KiB is not one, whoever signed it: not read to its end.
    let signer = Signer::new();
    let mut big = format!("# quillo {} release\n{}  {}\n", version, sha256_hex(&archive), asset).into_bytes();
    big.extend(std::iter::repeat_n(b'\n', 64 << 10));
    let m2 = mirror(release(&archive, &big, Some(signer.ed_sig(&big)), Some(signer.ml_sig(&big))));
    let (built, said) = cross_build("big-manifest", &format!("http://127.0.0.1:{}", m2.port), Some(&signer.keys(true)));
    assert!(!built && said.contains("SHA256SUMS is larger than 65536 bytes"), "{}", said);
    // Keys that are not keys, and keys with no mirror: said before anything is fetched.
    let signer = Signer::new();
    for bad in ["abc", &format!("{},", signer.keys(false)), &format!("{},{}", signer.keys(true), "x"), "ключ"] {
        let (built, said) = cross_build("bad-key", &format!("http://127.0.0.1:{}", m.port), Some(bad));
        assert!(!built && said.contains("`QUILLO_RELEASE_KEY`: ") && said.contains("is not a key: an Ed25519 public key"), "{}: {}", bad, said);
    }
    let (built, said) = cross_build("key-alone", "", Some(&signer.keys(true)));
    assert!(!built && said.contains("`QUILLO_RELEASE_KEY` names the keys of a mirror: set `QUILLO_RELEASE_URL`"), "{}", said);
    // An empty `QUILLO_RELEASE_KEY` is none.
    let (built, said) = cross_build("empty-key", &format!("http://127.0.0.1:{}", m.port), Some(" "));
    assert!(built, "{}", said);
}

// ---- Q-1873, Q-1874: a release has keys of its own (decision 14 of 2026-12-15) --------------

/// The public halves of the releases' keys as `QUILLO_RELEASE_KEY` takes them, read from the
/// files a reader checks a release with (`src/keys/`).
fn release_keys_published() -> String {
    let keys = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/keys");
    let pem = std::fs::read_to_string(keys.join("quillo-release-ed25519.pem")).unwrap();
    let der = quillo::signed::sig_bytes(pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>().as_bytes()).unwrap();
    format!("{},{}", b64url(&der[der.len() - 32..]), std::fs::read_to_string(keys.join("quillo-release-mldsa65.pub")).unwrap().trim())
}

/// The manifest of 0.9.3 as it was published, which the keys of then signed (they are the
/// plugin catalog's keys now), is no release to a build held to the releases' keys: refused on
/// the first signature, with either signature alone too, and the runner is not asked for.
/// Held to the keys of then, its signatures hold (the refusal is by key, not by a damaged
/// file). (FEEDBACK117.md, Q-1873 and Q-1874, the user's decision 14 of 2026-12-15; branch
/// feedback123-130.)
#[test]
fn q1874_what_the_catalogs_keys_signed_is_not_taken_for_a_release() {
    let fixture = |f: &str| std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/release-0.9.3").join(f)).unwrap();
    let (manifest, ed, ml) = (fixture("SHA256SUMS"), fixture("SHA256SUMS.sig"), fixture("SHA256SUMS.mldsa.sig"));
    let archive = tgz(&elf(cross().2));
    let ours = release_keys_published();
    for (name, first, second, why) in [
        ("both", Some(ed.clone()), Some(ml.clone()), "is not signed with the release's key (Ed25519, SHA256SUMS.sig)"),
        ("first", Some(ed.clone()), None, "is not signed there"),
        ("second", None, Some(ml.clone()), "is not signed there"),
    ] {
        let m = mirror(release(&archive, &manifest, first, second));
        let (built, said) = cross_build(&format!("catalog-signed-{}", name), &format!("http://127.0.0.1:{}", m.port), Some(&ours));
        assert!(!built && said.contains(why), "{}: {}", name, said);
        assert!(!m.asked.lock().unwrap().iter().any(|p| p.ends_with(".tar.gz")), "{}: the runner was asked for", name);
    }
    // With the Ed25519 key alone named, that one signature is all that is asked: refused too.
    let m = mirror(release(&archive, &manifest, Some(ed.clone()), Some(ml.clone())));
    let (built, said) = cross_build("catalog-signed-one", &format!("http://127.0.0.1:{}", m.port), ours.split(',').next());
    assert!(!built && said.contains("is not signed with the release's key (Ed25519, SHA256SUMS.sig)"), "{}", said);
    // The keys of then, named as a mirror's: both signatures hold, and what stops the build is
    // not a signature (this version's archive is not what that manifest names).
    let then = {
        let keys = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/keys");
        let pem = std::fs::read_to_string(keys.join("quillo-ed25519.pem")).unwrap();
        let der = quillo::signed::sig_bytes(pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>().as_bytes()).unwrap();
        format!("{},{}", b64url(&der[der.len() - 32..]), std::fs::read_to_string(keys.join("quillo-mldsa65.pub")).unwrap().trim())
    };
    assert_ne!(then, ours);
    let m = mirror(release(&archive, &manifest, Some(ed), Some(ml)));
    let (built, said) = cross_build("catalog-signed-then", &format!("http://127.0.0.1:{}", m.port), Some(&then));
    assert!(!built && !said.contains("is not signed with the release's key") && !said.contains("is not signed there"), "{}", said);
}

// ---- Q-1874: the tool that signs a release ---------------------------------------------------

/// `node <args>` in `dir`: whether it ended well, and what it wrote.
fn node(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let out = Command::new("node").args(args).envs(env.iter().copied()).current_dir(dir).stdin(Stdio::null()).output().expect("node starts");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn q1874_what_the_signing_tool_writes_is_what_quillo_takes() {
    let d = folder("sign-tool", &[]);
    // The tool needs a Node that has ML-DSA (24.7 or later), as CI's and a release machine's is.
    let make_keys = "const c=require('crypto'),fs=require('fs');for(const [k,f] of [['ed25519','ed.pem'],['ml-dsa-65','ml.pem'],['ed25519','ed2.pem']]){fs.writeFileSync(f,c.generateKeyPairSync(k).privateKey.export({type:'pkcs8',format:'pem'}))}";
    if !node(&d, &["-e", make_keys], &[]).0 {
        support::require("Node 24.7+ (ML-DSA in node:crypto)");
        return;
    }
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/sign-release.mjs");
    let tool = tool.to_str().unwrap();
    let version = env!("CARGO_PKG_VERSION");
    let (_, triple, machine) = cross();
    let asset = format!("quillo-v{}-{}.tar.gz", version, triple);
    let archive = tgz(&elf(machine));
    let rel = d.join("rel");
    std::fs::create_dir_all(&rel).unwrap();
    std::fs::write(rel.join(&asset), &archive).unwrap();
    std::fs::write(rel.join(format!("quillo-v{}-x86_64-pc-windows-msvc.zip", version)), b"a zip").unwrap();
    std::fs::write(rel.join("notes.txt"), b"not an archive").unwrap();
    let keys = [("KEY_ED25519", "ed.pem"), ("KEY_MLDSA65", "ml.pem")];

    // Signed with keys of the test's own, as a mirror's owner does.
    let (ok, said) = node(&d, &[tool, version, "--dir", "rel", "--own-keys"], &keys);
    assert!(ok, "{}", said);
    assert!(said.contains(&format!("signed 2 archives of v{}: SHA256SUMS, SHA256SUMS.sig, SHA256SUMS.mldsa.sig", version)), "{}", said);
    let key = said.lines().find_map(|l| l.strip_prefix("QUILLO_RELEASE_KEY=")).expect("the keys are printed").to_string();
    let manifest = std::fs::read_to_string(rel.join("SHA256SUMS")).unwrap();
    // The release's name first, then each archive by name; what is no archive is left out.
    let mut lines = [format!("{}  {}", sha256_hex(&archive), asset), format!("{}  quillo-v{}-x86_64-pc-windows-msvc.zip", sha256_hex(b"a zip"), version)];
    lines.sort_by(|a, b| a[66..].cmp(&b[66..]));
    assert_eq!(manifest, format!("# quillo {} release\n{}\n{}\n", version, lines[0], lines[1]));
    // Quillo builds from a mirror that serves exactly those files, held to those keys.
    let served = |rel: &Path| ["SHA256SUMS", "SHA256SUMS.sig", "SHA256SUMS.mldsa.sig", asset.as_str()].iter().map(|f| (format!("/{}", f), std::fs::read(rel.join(f)).unwrap())).collect::<Vec<_>>();
    let m = mirror(served(&rel));
    let (built, out) = cross_build("tool-good", &format!("http://127.0.0.1:{}", m.port), Some(&key));
    assert!(built, "{}", out);
    // The same files under another signer's keys: refused.
    let (ok, said2) = node(&d, &[tool, version, "--dir", "rel", "--own-keys"], &[("KEY_ED25519", "ed2.pem"), ("KEY_MLDSA65", "ml.pem")]);
    assert!(ok, "{}", said2);
    let m = mirror(served(&rel));
    let (built, out) = cross_build("tool-other", &format!("http://127.0.0.1:{}", m.port), Some(&key));
    assert!(!built && out.contains("is not signed with the release's key (Ed25519, SHA256SUMS.sig)"), "{}", out);

    // What the tool refuses, writing nothing: keys that are not Quillo's without `--own-keys`;
    // an archive that is not what its `.sha256` says; a folder with no archive; another
    // version's archives; a key of the wrong kind; no version; `--upload` with `--dir`.
    let fresh = |name: &str, files: &[(&str, &[u8])]| {
        let r = d.join(name);
        std::fs::create_dir_all(&r).unwrap();
        for (f, bytes) in files {
            std::fs::write(r.join(f), bytes).unwrap();
        }
        name.to_string()
    };
    let refused = |args: &[&str], env: &[(&str, &str)], why: &str, dir: &str| {
        let (ok, said) = node(&d, args, env);
        assert!(!ok && said.contains(why), "{:?}: {}", args, said);
        assert!(!d.join(dir).join("SHA256SUMS").exists() && !d.join(dir).join("SHA256SUMS.sig").exists(), "{:?} wrote a manifest", args);
    };
    let r = fresh("r1", &[(&asset, &archive)]);
    refused(&[tool, version, "--dir", &r], &keys, "the Ed25519 key is not one Quillo checks a release with", &r);
    // It is the releases' own keys the tool holds a signer to, and it says so (decision 14 of
    // 2026-12-15; branch feedback123-130).
    refused(&[tool, version, "--dir", &r], &keys, "the releases' key is not the catalog's)", &r);
    let r = fresh("r2", &[(&asset, &archive), (&format!("{}.sha256", asset), format!("{}  {}\n", "0".repeat(64), asset).as_bytes())]);
    refused(&[tool, version, "--dir", &r, "--own-keys"], &keys, "is not what its .sha256 says", &r);
    let r = fresh("r3", &[("notes.txt", b"x")]);
    refused(&[tool, version, "--dir", &r, "--own-keys"], &keys, "no archive (.tar.gz, .zip) in", &r);
    let r = fresh("r4", &[("quillo-v0.0.1-x86_64-unknown-linux-gnu.tar.gz", &archive)]);
    refused(&[tool, version, "--dir", &r, "--own-keys"], &keys, &format!("is not an archive of v{}", version), &r);
    let r = fresh("r5", &[(&asset, &archive)]);
    refused(&[tool, version, "--dir", &r, "--own-keys"], &[("KEY_ED25519", "ml.pem"), ("KEY_MLDSA65", "ml.pem")], "is a ml-dsa-65 key, not ed25519", &r);
    refused(&[tool, version, "--dir", &r, "--own-keys"], &[("KEY_ED25519", "ed.pem"), ("KEY_MLDSA65", "missing.pem")], "is not a private key this Node reads", &r);
    refused(&[tool, "--dir", &r, "--own-keys"], &keys, "which release?", &r);
    refused(&[tool, "latest", "--dir", &r, "--own-keys"], &keys, "which release?", &r);
    refused(&[tool, version, "--dir", &r, "--upload", "--own-keys"], &keys, "--upload signs what the release has", &r);
    // A `.sha256` that agrees is taken, with `v` before the version too.
    let r = fresh("r6", &[(&asset, &archive), (&format!("{}.sha256", asset), format!("{}  {}\n", sha256_hex(&archive).to_uppercase(), asset).as_bytes())]);
    let (ok, said) = node(&d, &[tool, &format!("v{}", version), "--dir", &r, "--own-keys"], &keys);
    assert!(ok && said.contains("signed 1 archive of"), "{}", said);
}

// ---- Q-1875: `algs` in a service's `jwt` rules, and ML-DSA tokens ----------------------------

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// A token of `header` and `claims`, signed by `sign` over its first two parts.
fn token(header: &str, claims: &str, sign: impl Fn(&[u8]) -> Vec<u8>) -> String {
    let m = format!("{}.{}", b64url(header.as_bytes()), b64url(claims.as_bytes()));
    format!("{}.{}", m, b64url(&sign(m.as_bytes())))
}

#[test]
fn q1875_a_services_jwt_rules_name_the_algorithms_they_take() {
    use aws_lc_rs::signature::{KeyPair as _, PqdsaKeyPair, ML_DSA_44_SIGNING, ML_DSA_65_SIGNING, ML_DSA_87_SIGNING};
    use quillo::svcauth::{verify_jwt, JwtRules};
    use ring::signature::KeyPair as _;
    let rng = ring::rand::SystemRandom::new();
    let ed = ring::signature::Ed25519KeyPair::from_pkcs8(ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap();
    let ec_pkcs8 = ring::signature::EcdsaKeyPair::generate_pkcs8(&ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let ec = ring::signature::EcdsaKeyPair::from_pkcs8(&ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING, ec_pkcs8.as_ref(), &rng).unwrap();
    let point = ec.public_key().as_ref().to_vec();
    let ml = |alg| PqdsaKeyPair::generate(alg).unwrap();
    let (ml44, ml65, ml87) = (ml(&ML_DSA_44_SIGNING), ml(&ML_DSA_65_SIGNING), ml(&ML_DSA_87_SIGNING));
    let ml_sign = |pair: &PqdsaKeyPair, m: &[u8]| {
        let mut sig = vec![0u8; 4627];
        let n = pair.sign(m, &mut sig).unwrap();
        sig.truncate(n);
        sig
    };
    // One provider's keys: an old EC key beside the new ones, as the finding has it; ML-DSA
    // keys as RFC 9964 writes them (`AKP`, the algorithm named, the key in `pub`).
    let keys = serde_json::json!({ "keys": [
        { "kty": "EC", "crv": "P-256", "kid": "old", "use": "sig", "x": b64url(&point[1..33]), "y": b64url(&point[33..]) },
        { "kty": "OKP", "crv": "Ed25519", "kid": "new", "use": "sig", "x": b64url(ed.public_key().as_ref()) },
        { "kty": "AKP", "alg": "ML-DSA-44", "kid": "pq", "use": "sig", "pub": b64url(ml44.public_key().as_ref()) },
        { "kty": "AKP", "alg": "ML-DSA-65", "kid": "pq", "use": "sig", "pub": b64url(ml65.public_key().as_ref()) },
        { "kty": "AKP", "alg": "ML-DSA-87", "kid": "pq87", "pub": b64url(ml87.public_key().as_ref()) },
        { "kty": "AKP", "alg": "ML-DSA-65", "kid": "empty" },
    ] });
    let m = mirror(vec![("/jwks".to_string(), keys.to_string().into_bytes())]);
    let url = format!("http://127.0.0.1:{}/jwks", m.port);
    let claims = serde_json::json!({ "sub": "reports", "iss": "idp", "aud": "billing", "exp": now_secs() + 120 }).to_string();
    let t_ed = token(r#"{"alg":"EdDSA","kid":"new"}"#, &claims, |m| ed.sign(m).as_ref().to_vec());
    let t_ec = token(r#"{"alg":"ES256","kid":"old"}"#, &claims, |m| ec.sign(&rng, m).unwrap().as_ref().to_vec());
    let t_44 = token(r#"{"alg":"ML-DSA-44","kid":"pq"}"#, &claims, |m| ml_sign(&ml44, m));
    let t_65 = token(r#"{"alg":"ML-DSA-65","kid":"pq"}"#, &claims, |m| ml_sign(&ml65, m));
    let t_87 = token(r#"{"alg":"ML-DSA-87"}"#, &claims, |m| ml_sign(&ml87, m));
    let t_hs = token(r#"{"alg":"HS256"}"#, &claims, |m| quillo::crypto::hmac_sha256(b"the secret", m).to_vec());
    let rules = |algs: &[&str]| JwtRules { jwks: Some(url.clone()), audience: Some("billing".into()), issuer: Some("idp".into()), secret: Some("the secret".into()), algs: algs.iter().map(|a| a.to_string()).collect() };

    // No list: each algorithm the rules can check is taken, the post-quantum ones too.
    for t in [&t_ed, &t_ec, &t_44, &t_65, &t_87, &t_hs] {
        assert_eq!(verify_jwt(t, &rules(&[])).unwrap()["sub"], "reports");
    }
    // `algs: ["EdDSA"]`: the old key signs nothing here, nor does the secret.
    let only = rules(&["EdDSA"]);
    assert_eq!(verify_jwt(&t_ed, &only).unwrap()["sub"], "reports");
    assert_eq!(verify_jwt(&t_ec, &only).unwrap_err(), "a token signed with ES256, which is not taken here (EdDSA)");
    assert_eq!(verify_jwt(&t_hs, &only).unwrap_err(), "a token signed with HS256, which is not taken here (EdDSA)");
    assert_eq!(verify_jwt(&t_65, &only).unwrap_err(), "a token signed with ML-DSA-65, which is not taken here (EdDSA)");
    // Two named: those two and no other; one level of ML-DSA is not another.
    let two = rules(&["ML-DSA-65", "EdDSA"]);
    assert!(verify_jwt(&t_65, &two).is_ok() && verify_jwt(&t_ed, &two).is_ok());
    assert_eq!(verify_jwt(&t_44, &two).unwrap_err(), "a token signed with ML-DSA-44, which is not taken here (ML-DSA-65, EdDSA)");
    assert_eq!(verify_jwt(&t_87, &two).unwrap_err(), "a token signed with ML-DSA-87, which is not taken here (ML-DSA-65, EdDSA)");
    // A list does not make an unsigned token or an unknown algorithm anything else.
    let unsigned = token(r#"{"alg":"none"}"#, &claims, |_| Vec::new());
    assert_eq!(verify_jwt(&unsigned, &only).unwrap_err(), "an unsigned token");
    assert_eq!(verify_jwt(&token(r#"{"typ":"JWT"}"#, &claims, |_| Vec::new()), &only).unwrap_err(), "an unsigned token");
    let ps = token(r#"{"alg":"PS256","kid":"new"}"#, &claims, |m| ed.sign(m).as_ref().to_vec());
    for r in [&only, &rules(&[])] {
        assert_eq!(verify_jwt(&ps, r).unwrap_err(), "a token signed with PS256, which is not taken (HS256, RS256, ES256, EdDSA, ML-DSA-44, ML-DSA-65, ML-DSA-87)");
    }

    // ML-DSA tokens that are not good: signed by another level's key under this level's name
    // (the key for a level is that level's alone), one bit of the claims changed, a signature
    // cut short, a key that names no `pub`, a `kid` the provider does not have.
    let all = rules(&[]);
    let wrong = "the token's signature is wrong";
    let as_65_by_44 = token(r#"{"alg":"ML-DSA-65","kid":"pq"}"#, &claims, |m| ml_sign(&ml44, m));
    assert_eq!(verify_jwt(&as_65_by_44, &all).unwrap_err(), wrong);
    let by_another = token(r#"{"alg":"ML-DSA-65","kid":"pq"}"#, &claims, |m| ml_sign(&ml(&ML_DSA_65_SIGNING), m));
    assert_eq!(verify_jwt(&by_another, &all).unwrap_err(), wrong);
    let (head, sig) = t_65.rsplit_once('.').unwrap();
    let other_claims = serde_json::json!({ "sub": "admin", "iss": "idp", "aud": "billing", "exp": now_secs() + 120 }).to_string();
    let forged = format!("{}.{}.{}", head.split('.').next().unwrap(), b64url(other_claims.as_bytes()), sig);
    assert_eq!(verify_jwt(&forged, &all).unwrap_err(), wrong);
    assert_eq!(verify_jwt(&format!("{}.{}", head, &sig[..sig.len() - 4]), &all).unwrap_err(), wrong);
    assert_eq!(verify_jwt(&format!("{}.", head), &all).unwrap_err(), wrong);
    let no_pub = token(r#"{"alg":"ML-DSA-65","kid":"empty"}"#, &claims, |m| ml_sign(&ml65, m));
    assert_eq!(verify_jwt(&no_pub, &all).unwrap_err(), "the key has no pub");
    let no_key = token(r#"{"alg":"ML-DSA-87","kid":"pq"}"#, &claims, |m| ml_sign(&ml87, m));
    assert_eq!(verify_jwt(&no_key, &all).unwrap_err(), "no key `pq` in the identity provider's keys");
    // An EdDSA token is not checked with an ML-DSA key of its `kid`, nor the other way.
    let ed_as_pq = token(r#"{"alg":"EdDSA","kid":"pq"}"#, &claims, |m| ed.sign(m).as_ref().to_vec());
    assert_eq!(verify_jwt(&ed_as_pq, &all).unwrap_err(), "no key `pq` in the identity provider's keys");
    // The claims are still checked after an ML-DSA signature holds.
    let late = serde_json::json!({ "sub": "reports", "iss": "idp", "aud": "billing", "exp": now_secs() - 600 }).to_string();
    assert_eq!(verify_jwt(&token(r#"{"alg":"ML-DSA-65","kid":"pq"}"#, &late, |m| ml_sign(&ml65, m)), &all).unwrap_err(), "the token has expired");
}

#[test]
fn q1875_accept_calls_reads_algs_and_says_what_is_wrong_with_it() {
    let d = folder("jwt-algs", &[]);
    let list = "(HS256, RS256, ES256, EdDSA, ML-DSA-44, ML-DSA-65, ML-DSA-87)";
    let not_a_list = format!("`accept_calls`: `jwt`: `algs` is a list of the algorithms taken, like algs: [\"EdDSA\"] {}, not ", list);
    for (rules, why) in [
        // Taken.
        ("jwks: \"https://idp.example/jwks\", algs: [\"EdDSA\"]", String::new()),
        ("jwks: \"https://idp.example/jwks\", algs: [\"ML-DSA-65\", \"EdDSA\", \"ES256\", \"RS256\", \"ML-DSA-44\", \"ML-DSA-87\"]", String::new()),
        ("secret: \"s\", algs: [\"HS256\"]", String::new()),
        ("secret: \"s\", jwks: \"https://idp.example/jwks\", algs: [\"HS256\", \"EdDSA\"]", String::new()),
        ("secret: \"s\", algs: null", String::new()),
        ("secret: \"s\"", String::new()),
        // Not a list of them.
        ("secret: \"s\", algs: \"HS256\"", not_a_list.clone()),
        ("secret: \"s\", algs: []", not_a_list.clone()),
        ("secret: \"s\", algs: [\"hs256\"]", not_a_list.clone()),
        ("secret: \"s\", algs: [\"HS256\", \"none\"]", not_a_list.clone()),
        ("secret: \"s\", algs: [\"HS256\", \"\"]", not_a_list.clone()),
        ("secret: \"s\", algs: [\"PS256\"]", not_a_list.clone()),
        ("secret: \"s\", algs: [5]", not_a_list.clone()),
        ("secret: \"s\", algs: true", not_a_list.clone()),
        ("secret: \"s\", algs: { EdDSA: true }", not_a_list.clone()),
        // One that nothing in the rules could check.
        ("secret: \"s\", algs: [\"EdDSA\"]", "`accept_calls`: `jwt`: `algs` names EdDSA, and there is no `jwks` to check it with".to_string()),
        ("secret: \"s\", algs: [\"HS256\", \"ML-DSA-65\"]", "`algs` names ML-DSA-65, and there is no `jwks` to check it with".to_string()),
        ("jwks: \"https://idp.example/jwks\", algs: [\"EdDSA\", \"HS256\"]", "`algs` names HS256, and there is no `secret` to check it with".to_string()),
        // A key the rules do not have still says the list with `algs` in it.
        ("secret: \"s\", alg: [\"HS256\"]", "`jwt` has no `alg` (issuer, audience, jwks, secret, algs)".to_string()),
    ] {
        std::fs::write(d.join("y.qwe"), format!("accept_calls {{ jwt: {{ audience: \"billing\", {} }} }}\nprint(\"loaded\")\n", rules)).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "y.qwe", "--no-check"]).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null()).output().unwrap();
        let (so, se) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        if why.is_empty() {
            assert!(so.contains("loaded"), "{}: {}", rules, se);
        } else {
            assert!(se.contains(&why) && !so.contains("loaded"), "{}: {}", rules, se);
        }
    }
}

// ---- Q-1877: a signing secret's length -------------------------------------------------------

#[test]
fn q1877_a_secret_of_16_random_bytes_in_hex_is_said_and_32_bytes_are_not() {
    let d = folder("secret-length", &[("main.qwe", "print(\"ran\")\n")]);
    let run = |secret: &str, more: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe"]).args(more).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("QUILLO_SERVICE_SECRET").env_remove("LIMER_ADMIN_SECRET").env("QUILLO_SECRET", secret).stdin(Stdio::null()).output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
    };
    // `openssl rand -hex 16`: 32 characters, 128 bits. Said, and the program runs.
    let (code, out, err) = run("9f86d081884c7d659a2feaa0c55ad015", &[]);
    assert_eq!((code, out.trim()), (Some(0), "ran"), "{}", err);
    assert!(err.contains("quillo: QUILLO_SECRET is 32 characters; a signing secret should be at least 32 random bytes, which is 43 characters or more (`openssl rand -hex 32` makes one of 64)"), "{}", err);
    assert!(!err.contains("9f86d081"), "the secret is not echoed: {}", err);
    // 42 said, 43 not; `openssl rand -hex 32` and `openssl rand -base64 32` not.
    assert!(run(&"k".repeat(42), &[]).2.contains("QUILLO_SECRET is 42 characters"));
    for enough in ["k".repeat(43), "9f86d081884c7d659a2feaa0c55ad015".repeat(2), "n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg=".to_string()] {
        let (code, out, err) = run(&enough, &[]);
        assert_eq!((code, out.trim()), (Some(0), "ran"), "{}", err);
        assert!(!err.contains("QUILLO_SECRET"), "{}: {}", enough.len(), err);
    }
    // Under `--secure` the same secret is a refusal, in the same words.
    let (code, out, err) = run("9f86d081884c7d659a2feaa0c55ad015", &["--secure"]);
    assert_eq!(code, Some(2), "{}", err);
    assert!(!out.contains("ran") && err.contains("refused under --secure: QUILLO_SECRET is 32 characters"), "{}", err);
    let (code, out, err) = run(&"k".repeat(43), &["--secure"]);
    assert_eq!((code, out.trim()), (Some(0), "ran"), "{}", err);
}

// ---- Q-1880: a package is taken only by a hash its vendor's catalog states -------------------

#[test]
fn q1880_a_package_with_no_hash_in_the_vendors_catalog_is_not_taken() {
    use quillo::packages::package_sha_problem;
    let got = sha256_hex(b"the package");
    // The catalog states it and the download has it: taken, in either case of the digits.
    assert_eq!(package_sha_problem(&got, &got), None);
    assert_eq!(package_sha_problem(&got.to_uppercase(), &got), None);
    // No hash, or what is not one: refused, where it was written and locked before.
    for none in ["", " ", "sha256", &got[..63], &format!("{}0", got), &format!("{}g", &got[..63]), &format!("sha256:{}", got), "хэш"] {
        let why = package_sha_problem(none, &got).unwrap();
        assert!(why.contains("the vendor's catalog states no SHA-256 for it (64 hex digits)") && why.contains("nothing was written"), "{:?}: {}", none, why);
    }
    // Another hash: refused, with both said.
    let other = sha256_hex(b"another package");
    assert_eq!(package_sha_problem(&other, &got).unwrap(), format!("SHA-256 mismatch (got {}, expected {}); nothing was written", got, other));
}
