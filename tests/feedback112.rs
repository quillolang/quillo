//! FEEDBACK112.md: Quillo on Windows. Q-1770: a kept-alive HTTP/1.1 connection's next request
//! was never read there (mio watches a Windows socket again only once a read finds nothing, and
//! the server stopped at a short read); Q-1771: a server on 127.0.0.1 listens on [::1] too, so
//! `localhost` (::1 first on Windows, 2 s to be refused there) answers at once. Branch
//! feedback112.
//!
//! Self-contained (no tests/support): CI runs this file on Windows as well.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const HOME: &str = "route GET / = <main><h1>Movie Night</h1></main>\nroute GET /n = `${len(request.query.s ?? \"\")}`\nroute POST /echo { return `${len(request.body)}` }\nroute GET /ip = request.ip\n";

/// Stops the server it holds when the test ends, passed or not, and removes its folder.
struct Server(Child, PathBuf);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("quillo-feedback112-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("main.qwe"), HOME).unwrap();
    d
}

/// `quillo run` on `d`'s main.qwe with `extra` and `--port port` (0: any), its log in `d/log`;
/// the server and the port its log names.
fn start_on(d: &Path, port: u16, extra: &[&str]) -> (Server, u16) {
    let log = std::fs::File::create(d.join("log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--no-wt", "--port", &port.to_string()])
        .args(extra)
        .arg(d.join("main.qwe"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .expect("start quillo");
    let mut server = Server(child, d.to_path_buf());
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let text = std::fs::read_to_string(d.join("log")).unwrap_or_default();
        let said = text.lines().find_map(|l| {
            let (_, at) = l.split_once(" listening on ")?;
            let at = at.split_whitespace().next()?;
            at.rsplit(':').next()?.parse::<u16>().ok()
        });
        if let Some(p) = said {
            return (server, p);
        }
        if let Ok(Some(st)) = server.0.try_wait() {
            panic!("quillo ended ({}) before it listened: {}", st, text);
        }
        assert!(Instant::now() < deadline, "no port in the log: {}", text);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn start(d: &Path, extra: &[&str]) -> (Server, u16) {
    start_on(d, 0, extra)
}

/// Whether this machine has an IPv6 loopback to test on.
fn has_v6() -> bool {
    TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_ok()
}

fn connect(at: SocketAddr) -> BufReader<TcpStream> {
    let s = TcpStream::connect_timeout(&at, Duration::from_secs(10)).unwrap_or_else(|e| panic!("connect to {}: {}", at, e));
    // An answer that does not come within 10 s is the hang (Q-1770): the server's own answer
    // takes under a millisecond.
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    BufReader::new(s)
}

fn v4(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

fn v6(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv6Addr::LOCALHOST, port))
}

/// One answer read off a kept-alive connection: its status and body, by its Content-Length.
fn answer(r: &mut BufReader<TcpStream>, what: &str) -> (u16, String) {
    let mut status = String::new();
    if let Err(e) = r.read_line(&mut status) {
        panic!("{}: no answer ({})", what, e);
    }
    assert!(status.starts_with("HTTP/1.1 "), "{}: {:?}", what, status);
    let code = status[9..12].parse().unwrap();
    let mut length = None;
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap_or_else(|e| panic!("{}: head cut off ({})", what, e));
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse::<usize>().ok();
            }
        }
    }
    let mut body = vec![0u8; length.unwrap_or_else(|| panic!("{}: no Content-Length", what))];
    r.read_exact(&mut body).unwrap_or_else(|e| panic!("{}: body cut off ({})", what, e));
    (code, String::from_utf8(body).unwrap())
}

fn get(r: &mut BufReader<TcpStream>, path: &str) {
    write!(r.get_mut(), "GET {} HTTP/1.1\r\nHost: localhost\r\n\r\n", path).unwrap();
}

const PAGE: &str = "<main><h1>Movie Night</h1></main>";

/// Q-1770: 60 requests one after another on one connection, each answered (Windows: the second
/// never was, 19 of 40 waited forever on a GitHub runner).
#[test]
fn every_request_on_a_kept_alive_connection_is_answered() {
    let d = folder("keep");
    let (_s, port) = start(&d, &[]);
    let mut c = connect(v4(port));
    for i in 0..60 {
        get(&mut c, "/");
        assert_eq!(answer(&mut c, &format!("request {}", i + 1)), (200, PAGE.to_string()));
    }
}

/// Q-1770, edge: the next request in pieces, its head over three writes and its body over two,
/// each after a pause; then two in one write, then one more.
#[test]
fn a_request_in_pieces_and_two_in_one_write_on_a_kept_alive_connection() {
    let d = folder("pieces");
    let (_s, port) = start(&d, &[]);
    let mut c = connect(v4(port));
    get(&mut c, "/");
    assert_eq!(answer(&mut c, "first"), (200, PAGE.to_string()));
    for part in ["POST /echo HTTP/1.1\r\n", "Host: localhost\r\nContent-Le", "ngth: 10\r\n\r\n", "01234", "56789"] {
        std::thread::sleep(Duration::from_millis(60));
        c.get_mut().write_all(part.as_bytes()).unwrap();
    }
    assert_eq!(answer(&mut c, "in pieces"), (200, "10".to_string()));
    c.get_mut().write_all(b"GET /n?s=ab HTTP/1.1\r\nHost: localhost\r\n\r\nGET /n?s=abc HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    assert_eq!(answer(&mut c, "first of two"), (200, "2".to_string()));
    assert_eq!(answer(&mut c, "second of two"), (200, "3".to_string()));
    get(&mut c, "/");
    assert_eq!(answer(&mut c, "after the two"), (200, PAGE.to_string()));
}

/// Q-1770, edge: bodies larger than one read (16 KiB) and than the socket's buffers, one after
/// another on one connection, then a page; and a request after a quiet second and a half (past
/// the server's sweep, which must not be what reads it).
#[test]
fn large_bodies_then_a_page_and_a_request_after_a_pause() {
    let d = folder("large");
    let (_s, port) = start(&d, &[]);
    let mut c = connect(v4(port));
    for n in [16 << 10, (16 << 10) + 1, 300 << 10, 3 << 20] {
        let mut req = format!("POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n", n).into_bytes();
        req.extend(std::iter::repeat_n(b'x', n));
        c.get_mut().write_all(&req).unwrap();
        assert_eq!(answer(&mut c, &format!("a body of {}", n)), (200, n.to_string()));
    }
    get(&mut c, "/");
    assert_eq!(answer(&mut c, "the page after"), (200, PAGE.to_string()));
    std::thread::sleep(Duration::from_millis(1500));
    let asked = Instant::now();
    get(&mut c, "/");
    assert_eq!(answer(&mut c, "after a pause"), (200, PAGE.to_string()));
    assert!(asked.elapsed() < Duration::from_millis(500), "answered by the sweep, not its own bytes: {:?}", asked.elapsed());
}

/// Q-1770, edge: kept-alive connections from several clients at once, each asking in turn.
#[test]
fn kept_alive_connections_side_by_side() {
    let d = folder("side");
    let (_s, port) = start(&d, &[]);
    let mut cs: Vec<_> = (0..8).map(|_| connect(v4(port))).collect();
    for round in 0..10 {
        for c in cs.iter_mut() {
            get(c, "/");
        }
        for (k, c) in cs.iter_mut().enumerate() {
            assert_eq!(answer(c, &format!("round {} client {}", round, k)), (200, PAGE.to_string()));
        }
    }
}

/// Q-1771: on 127.0.0.1 (the default) the same port on [::1] serves the program too, kept alive
/// as on 127.0.0.1; with `--instances 2` as well.
#[test]
fn localhost_over_ipv6_is_served() {
    if !has_v6() {
        eprintln!("no IPv6 loopback here: not tested");
        return;
    }
    for extra in [&[][..], &["--instances", "2"][..]] {
        let d = folder(if extra.is_empty() { "v6" } else { "v6-instances" });
        let (_s, port) = start(&d, extra);
        let mut c = connect(v6(port));
        for i in 0..20 {
            get(&mut c, "/");
            assert_eq!(answer(&mut c, &format!("{:?}: [::1] request {}", extra, i + 1)), (200, PAGE.to_string()));
        }
        let mut c = connect(v4(port));
        get(&mut c, "/");
        assert_eq!(answer(&mut c, "127.0.0.1 alongside"), (200, PAGE.to_string()));
        // Many at once, each its own connection.
        let all: Vec<_> = (0..20)
            .map(|_| {
                std::thread::spawn(move || {
                    let mut c = connect(v6(port));
                    get(&mut c, "/");
                    answer(&mut c, "one of many over [::1]")
                })
            })
            .collect();
        for t in all {
            assert_eq!(t.join().unwrap(), (200, PAGE.to_string()));
        }
    }
}

/// Q-1771, found in review: a proxy that `--trust-proxy 127.0.0.1` names, dialing `localhost`
/// and reaching [::1], is trusted there as on 127.0.0.1: the visitor it names is `request.ip`.
/// Without it, nginx (which tries both) had half its visitors taken for [::1]. Nothing else on
/// [::1] is taken at its word, without `--trust-proxy` or with another proxy named.
#[test]
fn a_trusted_local_proxy_on_ipv6_names_its_visitor() {
    if !has_v6() {
        eprintln!("no IPv6 loopback here: not tested");
        return;
    }
    let ask = |at: SocketAddr| {
        let mut c = connect(at);
        write!(c.get_mut(), "GET /ip HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 203.0.113.5\r\n\r\n").unwrap();
        answer(&mut c, "request.ip").1
    };
    let d = folder("proxy");
    let (_s, port) = start(&d, &["--trust-proxy", "127.0.0.1"]);
    assert_eq!(ask(v6(port)), "203.0.113.5");
    assert_eq!(ask(v4(port)), "203.0.113.5");
    for extra in [&[][..], &["--trust-proxy", "10.0.0.1"][..]] {
        let d = folder("proxy-not");
        let (_s, port) = start(&d, extra);
        assert_eq!(ask(v6(port)), "::1", "{:?}", extra);
        assert_eq!(ask(v4(port)), "127.0.0.1", "{:?}", extra);
    }
}

/// Q-1771, edge: with [::1] at that port taken by another program, the server starts and serves
/// on 127.0.0.1 all the same, and leaves the other program its connections.
#[test]
fn ipv6_taken_by_another_program_leaves_127_0_0_1_serving() {
    if !has_v6() {
        eprintln!("no IPv6 loopback here: not tested");
        return;
    }
    let other = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    let port = other.local_addr().unwrap().port();
    if TcpListener::bind(("127.0.0.1", port)).is_err() {
        eprintln!("127.0.0.1:{} is not free beside [::1]:{}: not tested", port, port);
        return;
    }
    let d = folder("taken");
    let (_s, said) = start_on(&d, port, &[]);
    assert_eq!(said, port);
    let mut c = connect(v4(port));
    get(&mut c, "/");
    assert_eq!(answer(&mut c, "127.0.0.1"), (200, PAGE.to_string()));
    let _to_other = TcpStream::connect(v6(port)).unwrap();
    other.set_nonblocking(false).unwrap();
    let (_, from) = other.accept().unwrap();
    assert!(from.is_ipv6(), "{}", from);
}

/// Q-1771, edge: on any other address no [::1] is added: `--host 0.0.0.0` is every IPv4
/// address, and [::1] is refused as before.
#[test]
fn another_host_gets_no_ipv6_twin() {
    if !has_v6() {
        eprintln!("no IPv6 loopback here: not tested");
        return;
    }
    let d = folder("host");
    let (_s, port) = start(&d, &["--host", "0.0.0.0"]);
    let mut c = connect(v4(port));
    get(&mut c, "/");
    assert_eq!(answer(&mut c, "127.0.0.1 under 0.0.0.0"), (200, PAGE.to_string()));
    // Nothing of the server's on [::1]: refused, or (Windows) not answered.
    if let Ok(s) = TcpStream::connect_timeout(&v6(port), Duration::from_secs(5)) {
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut r = BufReader::new(s);
        get(&mut r, "/");
        let mut line = String::new();
        let got = r.read_line(&mut line);
        assert!(got.is_err() || line.is_empty(), "[::1] answered: {:?}", line);
    }
}

/// Q-1771, edge: over HTTPS (`--https` on 127.0.0.1) [::1] is served too, its TLS as on
/// 127.0.0.1. By curl, where there is one.
#[test]
fn https_on_localhost_over_ipv6_is_served() {
    if !has_v6() || Command::new("curl").arg("--version").stdout(Stdio::null()).status().is_err() {
        eprintln!("no IPv6 loopback or no curl here: not tested");
        return;
    }
    let d = folder("https");
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
    let (c, k) = (d.join("cert.pem").display().to_string(), d.join("key.pem").display().to_string());
    let (_s, port) = start(&d, &["--https", "--no-http3", "--tls-cert", &c, "--tls-key", &k]);
    let cert_for = |d: &Path| {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
        std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
        (d.join("cert.pem").display().to_string(), d.join("key.pem").display().to_string())
    };
    // On [::1] itself no twin is wanted: served there, as before.
    let d6 = folder("https-v6");
    let (c6, k6) = cert_for(&d6);
    let (_s6, port6) = start(&d6, &["--https", "--no-http3", "--host", "::1", "--tls-cert", &c6, "--tls-key", &k6]);
    let out = Command::new("curl").args(["-sk", "--max-time", "10", "-g", &format!("https://[::1]:{}/", port6)]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), PAGE, "--host ::1: {}", String::from_utf8_lossy(&out.stderr));
    for host in ["[::1]", "127.0.0.1"] {
        let out = Command::new("curl")
            .args(["-sk", "--max-time", "10", "-g", &format!("https://{}:{}/", host, port), &format!("https://{}:{}/", host, port)])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{}{}", PAGE, PAGE), "{}: {}", host, String::from_utf8_lossy(&out.stderr));
    }
}

/// Q-1771, edge: a stop closes [::1] as it does 127.0.0.1: once the server has ended, a
/// connection there is refused, and a new server can have the port.
///
/// Up to four times, each with a port of its own, and passed by the first that holds: the port
/// is free between the stop and the next server, and this file's other tests ask the system for
/// any free port meanwhile. CI run 48895290412 failed here once with `[::1]:42847 still taken
/// after the stop`, the server ended; that did not show again in 1,590 runs of the file on Linux
/// (the VPS, debug), so another test's port is the likely holder, not a known one. A server that
/// keeps [::1] after its stop, or does not take it again, fails all four. (The same run's
/// `connect to [::1]:44913: Connection refused` was the server's: [::1] bound after the line
/// that says it listens, fixed in `bind_tcp` and tested there. FEEDBACK112.md, Q-1771; branch
/// feedback112-ready.)
#[cfg(unix)]
#[test]
fn a_stop_lets_go_of_ipv6_too() {
    if !has_v6() {
        eprintln!("no IPv6 loopback here: not tested");
        return;
    }
    let mut said = Vec::new();
    for turn in 0..4 {
        match std::panic::catch_unwind(|| stopped_and_started_again(turn)) {
            Ok(()) => return,
            Err(e) => said.push(e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()),
        }
    }
    panic!("four times of four: {}", said.join("; "));
}

/// One turn of `a_stop_lets_go_of_ipv6_too`.
#[cfg(unix)]
fn stopped_and_started_again(turn: usize) {
    let d = folder(&format!("stop-{}", turn));
    let (mut s, port) = start(&d, &[]);
    let mut c = connect(v6(port));
    get(&mut c, "/");
    assert_eq!(answer(&mut c, "before the stop"), (200, PAGE.to_string()));
    drop(c);
    let pid = s.0.id().to_string();
    assert!(Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
    let deadline = Instant::now() + Duration::from_secs(20);
    while s.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "did not stop");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(TcpStream::connect(v6(port)).is_err(), "[::1]:{} still taken after the stop", port);
    let d2 = folder(&format!("stop-again-{}", turn));
    let (_s2, again) = start_on(&d2, port, &[]);
    assert_eq!(again, port);
    let mut c = connect(v6(port));
    get(&mut c, "/");
    assert_eq!(answer(&mut c, "the next server"), (200, PAGE.to_string()));
}

/// Q-1771, found by CI on Linux: `--port 0` on 127.0.0.1 gives a port that [::1] has room at
/// too, though the system's choice is among those outgoing connections over [::1] hold; here,
/// 50 at once, each held, with 50 connections over [::1] open meanwhile. A port given is bound
/// as asked, and another address is left alone.
#[test]
fn any_free_port_is_free_on_ipv6_too() {
    if !has_v6() {
        eprintln!("no IPv6 loopback here: not tested");
        return;
    }
    let server = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    let at = server.local_addr().unwrap();
    let outgoing: Vec<_> = (0..50).map(|_| TcpStream::connect(at).unwrap()).collect();
    let held: Vec<_> = (0..50).map(|_| quillo::server::bind_tcp("127.0.0.1:0").unwrap()).collect();
    for l in &held {
        let port = l.local_addr().unwrap().port();
        // The port is kept on [::1] for the server from the moment it is chosen, so it takes a
        // connection there and no one else can bind it. This line bound it a second time, which
        // is the gap another program's port fell into in CI (`localhost_over_ipv6_is_served`,
        // run 48105021912; FEEDBACK112.md, Q-1771; branch flaky-tests).
        // It failed once on Windows (CI run 53102106150) and in none of 450 runs there after: should
        // it again, the message says what was refused, and whether anything holds the port
        // (FEEDBACK146.md; branch slow-streams).
        if let Err(e) = TcpStream::connect((Ipv6Addr::LOCALHOST, port)) {
            let ports = |all: Vec<std::io::Result<std::net::SocketAddr>>| all.into_iter().map(|a| a.map_or(0, |a| a.port())).collect::<Vec<_>>();
            panic!(
                "[::1]:{} is not the server's: {:?}; bound now: {:?}; over UDP: {:?}; connections from {:?}; chosen {:?}",
                port,
                e,
                TcpListener::bind((Ipv6Addr::LOCALHOST, port)).map(|_| ()),
                std::net::UdpSocket::bind(("127.0.0.1", port)).map(|_| ()),
                ports(outgoing.iter().map(|c| c.local_addr()).collect()),
                ports(held.iter().map(|l| l.local_addr()).collect())
            );
        }
        assert!(TcpListener::bind((Ipv6Addr::LOCALHOST, port)).is_err(), "[::1]:{} could be taken by another", port);
    }
    drop(outgoing);
    // A port given is bound as asked: one just let go, asked for until it binds. Another test of
    // this file starting its server meanwhile has, from its fork to its exec, a copy of every
    // descriptor of this process, the 50 listeners among them, and the ports are theirs until
    // then. On Linux `Address already in use` here in 24 runs of 490 with the file's tests
    // together and in none of 40 one at a time; nothing held 127.0.0.1 at that port a moment
    // later, and eight ports asked for in turn were refused all at once (6 runs of 400): so it
    // is the wait that answers, not another port (FEEDBACK112.md, Q-1771; branch
    // feedback112-ready).
    let given = held[0].local_addr().unwrap().port();
    drop(held);
    let until = Instant::now() + Duration::from_secs(20);
    let again = loop {
        match quillo::server::bind_tcp(&format!("127.0.0.1:{}", given)) {
            Ok(l) => break l,
            Err(e) => {
                assert!(e.kind() == std::io::ErrorKind::AddrInUse && Instant::now() < until, "127.0.0.1:{}: {}", given, e);
                eprintln!("127.0.0.1:{} waited for: {}", given, e);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    assert_eq!(again.local_addr().unwrap().port(), given);
    assert!(quillo::server::bind_tcp("0.0.0.0:0").unwrap().local_addr().unwrap().ip().is_unspecified());
}
