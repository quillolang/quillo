//! Integration tests for Phase 1 web protocols: native HTTP/2 (`h2c` prior knowledge +
//! `h2` over TLS ALPN), HTTPS/TLS (`--https`), `request.protocol` / `request.scheme`,
//! and HTTP/2 response/stream trailers.

mod support;

use bytes::Bytes;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SECRET: &str = "a signing secret for protocol integration tests, long enough";

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = support::temp_dir(&format!("proto-h2-{}", name));
    for (file, text) in files {
        std::fs::write(d.join(file), text).unwrap();
    }
    d
}

fn spawn_quillo(dir: &std::path::Path, file: &str, extra: &[&str]) -> (support::Guard, u16) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_quillo"));
    cmd.args(["run", "--no-wt", "--port", "0"])
        .args(extra)
        .arg(dir.join(file))
        .env("SESSION_SECRET", SECRET)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("start quillo");
    let port = support::port_in_stderr(&mut child, file, Instant::now() + Duration::from_secs(20));
    (support::Guard(child), port)
}

#[derive(Debug)]
struct NoVerify;

impl tokio_rustls::rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[tokio_rustls::rustls::pki_types::CertificateDer<'_>],
        _server_name: &tokio_rustls::rustls::pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: tokio_rustls::rustls::pki_types::UnixTime,
    ) -> Result<tokio_rustls::rustls::client::danger::ServerCertVerified, tokio_rustls::rustls::Error> {
        Ok(tokio_rustls::rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        _dss: &tokio_rustls::rustls::DigitallySignedStruct,
    ) -> Result<tokio_rustls::rustls::client::danger::HandshakeSignatureValid, tokio_rustls::rustls::Error> {
        Ok(tokio_rustls::rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &tokio_rustls::rustls::pki_types::CertificateDer<'_>,
        _dss: &tokio_rustls::rustls::DigitallySignedStruct,
    ) -> Result<tokio_rustls::rustls::client::danger::HandshakeSignatureValid, tokio_rustls::rustls::Error> {
        Ok(tokio_rustls::rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<tokio_rustls::rustls::SignatureScheme> {
        vec![
            tokio_rustls::rustls::SignatureScheme::ECDSA_NISTP256_SHA256,
            tokio_rustls::rustls::SignatureScheme::ECDSA_NISTP384_SHA384,
            tokio_rustls::rustls::SignatureScheme::RSA_PSS_SHA256,
            tokio_rustls::rustls::SignatureScheme::RSA_PKCS1_SHA256,
            tokio_rustls::rustls::SignatureScheme::ED25519,
        ]
    }
}

fn tls_client_config(alpn: &[&[u8]]) -> Arc<tokio_rustls::rustls::ClientConfig> {
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let mut cfg = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify))
        .with_no_client_auth();
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Arc::new(cfg)
}

async fn read_h2_response(
    mut recv: h2::RecvStream,
) -> (Vec<u8>, Option<http::HeaderMap>) {
    let mut body = Vec::new();
    while let Some(chunk) = recv.data().await {
        let bytes = chunk.expect("h2 data chunk");
        body.extend_from_slice(&bytes);
        let _ = recv.flow_control().release_capacity(bytes.len());
    }
    let trailers = recv.trailers().await.expect("h2 trailers");
    (body, trailers)
}

fn app_source() -> &'static str {
    r#"
let tick_count = 0
every(50, () => { tick_count = tick_count + 1 })

route GET /info = {
    protocol: request.protocol,
    scheme: request.scheme,
    ticks: tick_count,
}

route POST /echo = request.body

route GET /with-trailers = respond(200, "hello-body", {
    "content-type": "text/plain; charset=utf-8",
    trailers: { "x-checksum": "abc123", "x-done": "yes" },
})

route GET /stream-trailers = stream((send) => {
    send("part1\n")
    send("part2\n", { trailers: { "x-stream-end": "ok" } })
})
"#
}

#[test]
fn h2c_prior_knowledge_routes_stream_head_and_trailers() {
    let dir = folder("h2c", &[("app.qwe", app_source())]);
    let (_guard, port) = spawn_quillo(&dir, "app.qwe", &[]);

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (mut send_req, conn) = h2::client::handshake(tcp).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });

        // 1. GET /info -> protocol HTTP/2.0, scheme http
        let req = http::Request::builder()
            .method("GET")
            .uri(format!("http://127.0.0.1:{}/info", port))
            .body(())
            .unwrap();
        let (resp_fut, _send) = send_req.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let (body, trailers) = read_h2_response(resp.into_body()).await;
        assert!(trailers.is_none());
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["protocol"], "HTTP/2.0");
        assert_eq!(json["scheme"], "http");

        // 2. POST /echo with body
        let req = http::Request::builder()
            .method("POST")
            .uri(format!("http://127.0.0.1:{}/echo", port))
            .body(())
            .unwrap();
        let (resp_fut, mut send_stream) = send_req.send_request(req, false).unwrap();
        send_stream.send_data(Bytes::from_static(b"h2c-payload"), true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let (body, _) = read_h2_response(resp.into_body()).await;
        assert_eq!(body, b"h2c-payload");

        // 3. HEAD /info -> content-length without body
        let req = http::Request::builder()
            .method("HEAD")
            .uri(format!("http://127.0.0.1:{}/info", port))
            .body(())
            .unwrap();
        let (resp_fut, _) = send_req.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        assert!(resp.headers().contains_key("content-length"));
        let (body, _) = read_h2_response(resp.into_body()).await;
        assert!(body.is_empty());

        // 4. respond(..., { trailers: ... })
        let req = http::Request::builder()
            .method("GET")
            .uri(format!("http://127.0.0.1:{}/with-trailers", port))
            .body(())
            .unwrap();
        let (resp_fut, _) = send_req.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let (body, trailers) = read_h2_response(resp.into_body()).await;
        assert_eq!(body, b"hello-body");
        let ts = trailers.expect("expected HTTP/2 trailers");
        assert_eq!(ts.get("x-checksum").unwrap(), "abc123");
        assert_eq!(ts.get("x-done").unwrap(), "yes");

        // 5. stream((send) => ... { trailers: ... })
        let req = http::Request::builder()
            .method("GET")
            .uri(format!("http://127.0.0.1:{}/stream-trailers", port))
            .body(())
            .unwrap();
        let (resp_fut, _) = send_req.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let (body, trailers) = read_h2_response(resp.into_body()).await;
        assert_eq!(body, b"part1\npart2\n");
        let ts = trailers.expect("expected stream trailers");
        assert_eq!(ts.get("x-stream-end").unwrap(), "ok");
    });

    // 6. Regular HTTP/1.1 still works on the same listener!
    let ans = support::send(port, "GET", "/info", &[], "");
    assert_eq!(ans.status, 200);
    let json: serde_json::Value = serde_json::from_str(&ans.body).unwrap();
    assert_eq!(json["protocol"], "HTTP/1.1");
    assert_eq!(json["scheme"], "http");
}

#[test]
fn https_alpn_h2_http11_fallback_and_jobs() {
    let dir = folder("https", &[("app.qwe", app_source())]);
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, cert.cert.pem()).unwrap();
    std::fs::write(&key_path, cert.signing_key.serialize_pem()).unwrap();

    let (_guard, port) = spawn_quillo(
        &dir,
        "app.qwe",
        &[
            "--https",
            "--tls-cert",
            cert_path.to_str().unwrap(),
            "--tls-key",
            key_path.to_str().unwrap(),
        ],
    );

    // Let `every(50, ...)` tick at least once via internal self.sock!
    std::thread::sleep(Duration::from_millis(180));

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        // 1. ALPN "h2"
        let connector = tokio_rustls::TlsConnector::from(tls_client_config(&[b"h2", b"http/1.1"]));
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let tls = connector.connect(name.clone(), tcp).await.unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));

        let (mut send_req, conn) = h2::client::handshake(tls).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = http::Request::builder()
            .method("GET")
            .uri("https://localhost/info")
            .body(())
            .unwrap();
        let (resp_fut, _) = send_req.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let (body, _) = read_h2_response(resp.into_body()).await;
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["protocol"], "HTTP/2.0");
        assert_eq!(json["scheme"], "https");
        assert!(json["ticks"].as_i64().unwrap_or(0) >= 1, "expected background every() job to tick under --https: {json}");

        // 2. Trailers over TLS H2
        let req = http::Request::builder()
            .method("GET")
            .uri("https://localhost/with-trailers")
            .body(())
            .unwrap();
        let (resp_fut, _) = send_req.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let (body, trailers) = read_h2_response(resp.into_body()).await;
        assert_eq!(body, b"hello-body");
        assert_eq!(trailers.unwrap().get("x-checksum").unwrap(), "abc123");

        // 3. ALPN "http/1.1" fallback over TLS
        let connector11 = tokio_rustls::TlsConnector::from(tls_client_config(&[b"http/1.1"]));
        let tcp11 = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut tls11 = connector11.connect(name, tcp11).await.unwrap();
        assert_eq!(tls11.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tls11
            .write_all(b"GET /info HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut raw = Vec::new();
        tls11.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8_lossy(&raw);
        let body = text.split("\r\n\r\n").nth(1).unwrap();
        let json: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(json["protocol"], "HTTP/1.1");
        assert_eq!(json["scheme"], "https");
    });
}

#[test]
fn https_watch_uses_dev_cert_and_instances_works() {
    let dir = folder("https-watch", &[("app.qwe", app_source())]);
    let (_guard, port) = spawn_quillo(&dir, "app.qwe", &["--https", "--watch"]);

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let connector = tokio_rustls::TlsConnector::from(tls_client_config(&[b"h2"]));
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let tls = connector.connect(name, tcp).await.unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        let (mut send_req, conn) = h2::client::handshake(tls).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = http::Request::builder().method("GET").uri("https://localhost/info").body(()).unwrap();
        let (resp_fut, _) = send_req.send_request(req, true).unwrap();
        let resp = resp_fut.await.unwrap();
        assert_eq!(resp.status(), 200);
        let (body, _) = read_h2_response(resp.into_body()).await;
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["protocol"], "HTTP/2.0");
        assert_eq!(json["scheme"], "https");
    });
}

#[test]
fn https_without_cert_or_watch_refuses_to_start() {
    let dir = folder("https-nocert", &[("app.qwe", "route GET / = \"ok\"\n")]);
    let out = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--https", "--port", "0"])
        .arg(dir.join("app.qwe"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--https needs --tls-cert and --tls-key"), "unexpected stderr: {err}");
}

#[test]
fn http_client_uses_h2_alpn_h2c_h1_fallback_and_reads_trailers() {
    let srv_dir = folder("cli-srv", &[("app.qwe", app_source())]);
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let cert_path = srv_dir.join("cert.pem");
    let key_path = srv_dir.join("key.pem");
    std::fs::write(&cert_path, cert.cert.pem()).unwrap();
    std::fs::write(&key_path, cert.signing_key.serialize_pem()).unwrap();

    let (_https_guard, https_port) = spawn_quillo(
        &srv_dir,
        "app.qwe",
        &[
            "--https",
            "--tls-cert",
            cert_path.to_str().unwrap(),
            "--tls-key",
            key_path.to_str().unwrap(),
        ],
    );
    let (_h2c_guard, h2c_port) = spawn_quillo(&srv_dir, "app.qwe", &[]);

    let client_src = format!(
        r#"
let cert = "cert.pem"
let https_base = "https://127.0.0.1:{https_port}"
let h2c_base = "http://127.0.0.1:{h2c_port}"

let auto_info = http.get(https_base + "/info", {{}}, {{ ca: cert }}) ?? {{ err: "failed" }}
let forced_h1 = http.get(https_base + "/info", {{}}, {{ ca: cert, http: "1" }}) ?? {{ err: "failed" }}
let tls_trailers = http.get(https_base + "/with-trailers", {{}}, {{ ca: cert }}) ?? {{ err: "failed" }}
let h2c_info = http.get(h2c_base + "/info", {{}}, {{ http: "h2c" }}) ?? {{ err: "failed" }}
let h2c_post = http.post(h2c_base + "/echo", "client-h2c", {{}}, {{ http: "2" }}) ?? {{ err: "failed" }}
let h2c_trailers = http.get(h2c_base + "/with-trailers", {{}}, {{ http: "h2c" }}) ?? {{ err: "failed" }}

let chunks = ""
let stream_res = http.stream(h2c_base + "/stream-trailers", (c) => {{ chunks = chunks + c }}, {{ http: "h2c" }}) ?? {{ err: "failed" }}

let h2c_on_https_err = str(http.get(https_base + "/info", {{}}, {{ ca: cert, http: "h2c" }}))

route GET /results = {{
    auto_proto: auto_info.json.protocol,
    auto_scheme: auto_info.json.scheme,
    h1_proto: forced_h1.json.protocol,
    tls_trailers: tls_trailers.trailers,
    tls_body: tls_trailers.body,
    h2c_proto: h2c_info.json.protocol,
    h2c_post_body: h2c_post.body,
    h2c_trailers: h2c_trailers.trailers,
    stream_chunks: chunks,
    stream_trailers: stream_res.trailers,
    h2c_on_https_err: h2c_on_https_err,
}}
"#
    );
    let cli_dir = folder("cli-client", &[("client.qwe", &client_src), ("cert.pem", &cert.cert.pem())]);
    let (_cli_guard, cli_port) = spawn_quillo(&cli_dir, "client.qwe", &[]);

    let ans = support::send(cli_port, "GET", "/results", &[], "");
    assert_eq!(ans.status, 200, "body: {}", ans.body);
    let json: serde_json::Value = serde_json::from_str(&ans.body).unwrap();
    assert_eq!(json["auto_proto"], "HTTP/2.0", "{json}");
    assert_eq!(json["auto_scheme"], "https", "{json}");
    assert_eq!(json["h1_proto"], "HTTP/1.1", "{json}");
    assert_eq!(json["tls_body"], "hello-body", "{json}");
    assert_eq!(json["tls_trailers"]["x-checksum"], "abc123", "{json}");
    assert_eq!(json["tls_trailers"]["x-done"], "yes", "{json}");
    assert_eq!(json["h2c_proto"], "HTTP/2.0", "{json}");
    assert_eq!(json["h2c_post_body"], "client-h2c", "{json}");
    assert_eq!(json["h2c_trailers"]["x-checksum"], "abc123", "{json}");
    assert_eq!(json["stream_chunks"], "part1\npart2\n", "{json}");
    assert_eq!(json["stream_trailers"]["x-stream-end"], "ok", "{json}");
    assert!(
        json["h2c_on_https_err"].as_str().unwrap_or("").contains("h2c is for plain http://"),
        "{json}"
    );
}

#[test]
fn http3_server_alt_svc_and_client_routes_streams_trailers() {
    let srv_dir = folder("h3-srv", &[("app.qwe", app_source())]);
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let cert_path = srv_dir.join("cert.pem");
    let key_path = srv_dir.join("key.pem");
    std::fs::write(&cert_path, cert.cert.pem()).unwrap();
    std::fs::write(&key_path, cert.signing_key.serialize_pem()).unwrap();

    // --https starts TLS TCP (HTTP/2 + HTTP/1.1) and HTTP/3 (QUIC/UDP) on the same port.
    let (_https_guard, port) = spawn_quillo(
        &srv_dir,
        "app.qwe",
        &[
            "--https",
            "--tls-cert",
            cert_path.to_str().unwrap(),
            "--tls-key",
            key_path.to_str().unwrap(),
        ],
    );

    // Wait briefly for UDP HTTP/3 socket bind log if needed, then verify Alt-Svc over H2 and run H3 client.
    let client_src = format!(
        r#"
let cert = "cert.pem"
let base = "https://127.0.0.1:{port}"

let h2_head = http.get(base + "/info", {{}}, {{ ca: cert, http: "2" }}) ?? {{ err: "failed" }}
let h3_info = http.get(base + "/info", {{}}, {{ ca: cert, http: "3" }}) ?? {{ err: "failed" }}
let h3_post = http.post(base + "/echo", "hello-h3", {{}}, {{ ca: cert, http: "h3" }}) ?? {{ err: "failed" }}
let h3_trailers = http.get(base + "/with-trailers", {{}}, {{ ca: cert, http: "3" }}) ?? {{ err: "failed" }}

let chunks = ""
let h3_stream = http.stream(base + "/stream-trailers", (c) => {{ chunks = chunks + c }}, {{ ca: cert, http: "http/3" }}) ?? {{ err: "failed" }}

route GET /results = {{
    alt_svc: h2_head.headers["alt-svc"],
    h3_proto: h3_info.json.protocol,
    h3_scheme: h3_info.json.scheme,
    h3_post_body: h3_post.body,
    h3_trailers: h3_trailers.trailers,
    h3_trailers_body: h3_trailers.body,
    h3_stream_chunks: chunks,
    h3_stream_trailers: h3_stream.trailers,
}}
"#
    );
    let cli_dir = folder("h3-cli", &[("client.qwe", &client_src), ("cert.pem", &cert.cert.pem())]);
    let (_cli_guard, cli_port) = spawn_quillo(&cli_dir, "client.qwe", &[]);

    let ans = support::send(cli_port, "GET", "/results", &[], "");
    assert_eq!(ans.status, 200, "body: {}", ans.body);
    let json: serde_json::Value = serde_json::from_str(&ans.body).unwrap();
    assert_eq!(json["alt_svc"], format!("h3=\":{}\"; ma=86400", port), "{json}");
    assert_eq!(json["h3_proto"], "HTTP/3.0", "{json}");
    assert_eq!(json["h3_scheme"], "https", "{json}");
    assert_eq!(json["h3_post_body"], "hello-h3", "{json}");
    assert_eq!(json["h3_trailers_body"], "hello-body", "{json}");
    assert_eq!(json["h3_trailers"]["x-checksum"], "abc123", "{json}");
    assert_eq!(json["h3_trailers"]["x-done"], "yes", "{json}");
    assert_eq!(json["h3_stream_chunks"], "part1\npart2\n", "{json}");
    assert_eq!(json["h3_stream_trailers"]["x-stream-end"], "ok", "{json}");
}


