//! h3client conns PORT N        open N HTTP/3 connections, each GET / and held; say how many were answered
//! h3client bodies PORT S MB    one connection, S POST streams of MB MiB each, never finished, held 12 s
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug)]
struct AnyCert;
impl rustls::client::danger::ServerCertVerifier for AnyCert {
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

fn endpoint() -> quinn::Endpoint {
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert))
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let mut cfg = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap()));
    let mut t = quinn::TransportConfig::default();
    t.max_idle_timeout(Some(Duration::from_secs(30).try_into().unwrap()));
    t.keep_alive_interval(Some(Duration::from_secs(5)));
    cfg.transport_config(Arc::new(t));
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(cfg);
    ep
}

type Send = h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>;

async fn open(ep: &quinn::Endpoint, port: u16) -> Option<(quinn::Connection, Send)> {
    let conn = tokio::time::timeout(Duration::from_secs(5), ep.connect(format!("127.0.0.1:{}", port).parse().unwrap(), "localhost").ok()?).await.ok()?.ok()?;
    let (mut driver, send) = h3::client::new(h3_quinn::Connection::new(conn.clone())).await.ok()?;
    tokio::spawn(async move {
        let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await;
    });
    Some((conn, send))
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u16 = a[2].parse().unwrap();
    let ep = endpoint();
    match a[1].as_str() {
        "conns" => {
            let n: usize = a[3].parse().unwrap();
            let mut held = Vec::new();
            let mut served = 0;
            for _ in 0..n {
                let Some((conn, mut send)) = open(&ep, port).await else { continue };
                let req = http::Request::get(format!("https://localhost:{}/", port)).body(()).unwrap();
                let ok = async {
                    let mut s = send.send_request(req).await.ok()?;
                    s.finish().await.ok()?;
                    let r = tokio::time::timeout(Duration::from_secs(3), s.recv_response()).await.ok()?.ok()?;
                    Some(r.status().as_u16())
                }
                .await;
                if ok == Some(200) {
                    served += 1;
                }
                held.push((conn, send));
            }
            println!("h3 connections served: {} of {}", served, n);
        }
        "bodies" => {
            let streams: usize = a[3].parse().unwrap();
            let mb: usize = a[4].parse().unwrap();
            let (_conn, send) = open(&ep, port).await.expect("an HTTP/3 connection");
            let chunk = Bytes::from(vec![b'x'; 64 << 10]);
            let mut tasks = Vec::new();
            for _ in 0..streams {
                let mut send = send.clone();
                let chunk = chunk.clone();
                tasks.push(tokio::spawn(async move {
                    let req = http::Request::post(format!("https://localhost:{}/up", port)).body(()).unwrap();
                    let Ok(mut s) = send.send_request(req).await else { return 0usize };
                    let mut sent = 0;
                    while sent < mb << 20 {
                        if s.send_data(chunk.clone()).await.is_err() {
                            break;
                        }
                        sent += chunk.len();
                    }
                    // Never finished: the server holds what it read until its 30 s deadline.
                    tokio::time::sleep(Duration::from_secs(12)).await;
                    drop(s);
                    sent
                }));
            }
            let mut total = 0;
            for t in tasks {
                total += t.await.unwrap_or(0);
            }
            println!("h3 one connection sent: {} MiB on {} streams", total >> 20, streams);
        }
        _ => eprintln!("h3client conns PORT N | h3client bodies PORT STREAMS MB"),
    }
}
