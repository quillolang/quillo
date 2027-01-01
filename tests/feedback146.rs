//! HTTP/1.1 clients that read a streamed answer slowly (FEEDBACK146.md, Q-2315; branch
//! slow-streams): each held one of the `--workers` threads while it was waited for, and every
//! request that waits for something else waited for a thread, for as long as they read.

// The plain `ring` provider, as in feedback143.rs.
#![allow(deprecated)]

#[allow(dead_code)]
mod support;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PROGRAM: &str = r#"let made = 0
route GET /text = "text"
route GET /made = str(made)
// What waits on a thread of --workers.
route GET /out/port:int = "got " + http.get(`http://127.0.0.1:${port}/text`).body
// `n` pieces of 64 KB, each of one letter, a to z and over.
route writes GET /made-of/n:int = stream((send) => {
    for i in range(n) {
        send("abcdefghijklmnopqrstuvwxyz"[i % 26].repeat(65536))
        made = made + 1
    }
})
route GET /told/n:int = events((send) => {
    for i in range(n) { send("e".repeat(65536)) }
})
"#;

fn folder(name: &str) -> PathBuf {
    let d = support::temp_dir(&format!("feedback146-{}", name));
    std::fs::write(d.join("main.qwe"), PROGRAM).unwrap();
    d
}

fn start(d: &Path, args: &[&str]) -> (support::Guard, u16) {
    let log = std::fs::File::create(d.join("log")).unwrap();
    let mut child: Child = Command::new(std::env::var_os("QUILLO_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into()))
        .current_dir(d)
        .args(["run", "--port", "0"])
        .args(args)
        .arg("main.qwe")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .expect("start quillo");
    let port = support::port_in_log(&mut child, &d.join("log"), Duration::from_secs(60));
    (support::Guard(child), port)
}

trait Wire: Read + Write + Send {}
impl<T: Read + Write + Send> Wire for T {}

/// Asks for `path` and reads none of the answer.
fn asked(mut w: Box<dyn Wire>, path: &str) -> Box<dyn Wire> {
    write!(w, "GET {} HTTP/1.0\r\nHost: localhost\r\n\r\n", path).unwrap();
    w.flush().unwrap();
    w
}

fn plain(port: u16) -> Box<dyn Wire> {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    Box::new(s)
}

fn secure(port: u16, root: &rustls::pki_types::CertificateDer<'static>) -> Box<dyn Wire> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(root.clone()).unwrap();
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let c = rustls::ClientConnection::new(Arc::new(cfg), "localhost".try_into().unwrap()).unwrap();
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    Box::new(rustls::StreamOwned::new(c, s))
}

/// The body of a whole answer over HTTP/1.0: to the end, past the head.
fn body(w: &mut dyn Wire) -> Vec<u8> {
    let mut all = Vec::new();
    w.read_to_end(&mut all).unwrap();
    let at = all.windows(4).position(|w| w == b"\r\n\r\n").expect("a head") + 4;
    assert!(all.starts_with(b"HTTP/1."), "{}", String::from_utf8_lossy(&all[..at]));
    all.split_off(at)
}

/// Waits until the streams have made all that fits on the way, and wait for their clients: nothing
/// more in 6 s. On macOS a socket that is full takes a little more some 4 s later, which let a
/// thread go and one request by.
fn all_wait(open: &dyn Fn() -> Box<dyn Wire>) -> usize {
    let (mut last, mut since) = (usize::MAX, Instant::now());
    let until = Instant::now() + Duration::from_secs(120);
    while since.elapsed() < Duration::from_secs(6) {
        assert!(Instant::now() < until, "the streams go on, and nobody reads");
        std::thread::sleep(Duration::from_millis(100));
        let n = String::from_utf8(body(&mut *asked(open(), "/made"))).unwrap().parse().unwrap();
        if n != last {
            (last, since) = (n, Instant::now());
        }
    }
    last
}

/// A request that waits on a thread is answered while the slow clients wait, well before the 30 s
/// after which the first of them is cut off and its thread, if it holds one, is free.
fn others_go_on(open: &dyn Fn() -> Box<dyn Wire>, to: u16) {
    let from = Instant::now();
    let mut w = asked(open(), &format!("/out/{}", to));
    assert_eq!(String::from_utf8(body(&mut *w)).unwrap(), "got text");
    assert!(from.elapsed() < Duration::from_secs(20), "answered after {:?}, when the slow clients were cut off", from.elapsed());
}

/// More of them than `--workers`, and exactly as many, over HTTP: a `stream` and an `events` each.
#[test]
fn slow_readers_hold_no_thread_of_the_others() {
    let d = folder("plain");
    let (_g, port) = start(&d, &["--workers", "4"]);
    // One address for the program to call that is no part of this.
    let (_g2, other) = start(&folder("plain-other"), &[]);
    let mut slow: Vec<_> = (0..4).map(|_| asked(plain(port), "/made-of/400")).collect();
    all_wait(&|| plain(port));
    others_go_on(&|| plain(port), other);
    slow.extend((0..8).map(|i| asked(plain(port), if i % 2 == 0 { "/told/400" } else { "/made-of/400" })));
    all_wait(&|| plain(port));
    others_go_on(&|| plain(port), other);
    // Those that read on get all of it, in order.
    let whole: Vec<u8> = (0..400u32).flat_map(|i| std::iter::repeat_n(b'a' + (i % 26) as u8, 65536)).collect();
    for w in &mut slow[..4] {
        assert!(body(&mut **w) == whole, "not what was sent");
    }
    // Those that leave meanwhile are let go: none is waited for, and the server answers.
    drop(slow);
    others_go_on(&|| plain(port), other);
}

/// The same over HTTPS, where what waits is in the TLS session.
#[test]
fn slow_readers_over_https_hold_no_thread_of_the_others() {
    let d = folder("tls");
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
    let root = cert.cert.der().clone();
    let (_g, port) = start(&d, &["--workers", "4", "--https", "--tls-cert", "cert.pem", "--tls-key", "key.pem"]);
    let (_g2, other) = start(&folder("tls-other"), &[]);
    let mut slow: Vec<_> = (0..12).map(|_| asked(secure(port, &root), "/made-of/300")).collect();
    all_wait(&|| secure(port, &root));
    others_go_on(&|| secure(port, &root), other);
    let whole: Vec<u8> = (0..300u32).flat_map(|i| std::iter::repeat_n(b'a' + (i % 26) as u8, 65536)).collect();
    assert!(body(&mut *slow[0]) == whole, "not what was sent");
}

/// The same on a Unix socket.
#[cfg(unix)]
#[test]
fn slow_readers_on_a_unix_socket_hold_no_thread_of_the_others() {
    use std::os::unix::net::UnixStream;
    let d = folder("unix");
    let at = d.join("s");
    let log = std::fs::File::create(d.join("log")).unwrap();
    let bin = std::env::var_os("QUILLO_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into());
    let child = Command::new(bin).current_dir(&d).args(["run", "--listen", "unix:s", "--workers", "4", "main.qwe"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::from(log)).spawn().unwrap();
    let _g = support::Guard::new(child);
    let until = Instant::now() + Duration::from_secs(60);
    while UnixStream::connect(&at).is_err() {
        assert!(Instant::now() < until, "{}", std::fs::read_to_string(d.join("log")).unwrap());
        std::thread::sleep(Duration::from_millis(20));
    }
    let open = || -> Box<dyn Wire> {
        let s = UnixStream::connect(&at).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        Box::new(s)
    };
    let (_g2, other) = start(&folder("unix-other"), &[]);
    let mut slow: Vec<_> = (0..12).map(|_| asked(open(), "/made-of/100")).collect();
    all_wait(&open);
    others_go_on(&open, other);
    assert_eq!(body(&mut *slow[11]).len(), 100 * 65536);
}

/// One that takes nothing for 30 s is cut off, as before, and what was made for it stops; one that
/// takes a little every few seconds is not.
#[test]
fn one_that_takes_nothing_is_cut_off_and_a_slow_one_is_not() {
    let d = folder("cut");
    let (_g, port) = start(&d, &[]);
    let mut nothing = asked(plain(port), "/made-of/1000");
    let before = all_wait(&|| plain(port));
    assert!(before < 1000, "all {} pieces made for a client that read none", before);
    let mut slow = asked(plain(port), "/made-of/400");
    let (mut got, mut piece) = (0, vec![0u8; 2 << 20]);
    let from = Instant::now();
    while from.elapsed() < Duration::from_secs(36) {
        slow.read_exact(&mut piece[..1 << 20]).unwrap();
        got += 1 << 20;
        std::thread::sleep(Duration::from_secs(4));
    }
    let mut left = Vec::new();
    // An end, clean or not, before all of it has come.
    let _ = nothing.read_to_end(&mut left);
    assert!(left.len() < 1000 * 65536, "the one that took nothing went on");
    loop {
        match slow.read(&mut piece).unwrap() {
            0 => break,
            n => got += n,
        }
    }
    // The head is in front of it.
    assert!(got > 400 * 65536 && got < 400 * 65536 + 4096, "{} bytes", got);
}
