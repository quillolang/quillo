//! FEEDBACK119.md, Q-1911, the user's two decisions of 2026-12-14. `quillo.confirmed` keeps each
//! host's port: a host alone is the web's ports (80 of `http://`, 443 of `https://`), every other
//! TCP port is written, a database's own too, so that `--sandbox` can tell the kernel of it. And
//! with no policy that names effects, `--sandbox` lets a program be started and any port be
//! connected to only where a Rust file of the program says `run` or `net`. Here: what `quillo
//! confirm` writes, what a file confirmed before says is missing, and what a run is held to.
//! The kernel's side is in tests/feedback119_sandbox.rs. Branch feedback119-ports.

mod support;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = support::temp_dir(&format!("f119-ports-{}", name));
    for (f, text) in files {
        std::fs::write(d.join(f), text).unwrap();
    }
    d
}

/// `quillo` with `args` in `d`, to its end: how it ended, and its output then its log. One that
/// does not end is stopped here, by its own process, and fails the test.
fn quillo(d: &Path, args: &[&str]) -> (Option<i32>, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_quillo"));
    c.args(args).current_dir(d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("QUILLO_SECRET").env_remove("QUILLO_DB").env_remove("QUILLO_SYSTEM_DB");
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().expect("cannot start quillo");
    let deadline = Instant::now() + Duration::from_secs(120);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("quillo {:?} did not end", args);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// The `http` list of `file`'s block in the folder's `quillo.confirmed`, as written.
fn confirmed_hosts(d: &Path, file: &str) -> Vec<String> {
    let text = std::fs::read_to_string(d.join("quillo.confirmed")).unwrap();
    let block = text.split(&format!("[\"{}\"]\n", file)).nth(1).unwrap_or_else(|| panic!("no block of {}:\n{}", file, text));
    let block = block.split("\n[").next().unwrap();
    let Some(list) = block.lines().find_map(|l| l.strip_prefix("http = [")) else { return Vec::new() };
    list.trim_end_matches(']').split(", ").map(|h| h.trim_matches('"').to_string()).filter(|h| !h.is_empty()).collect()
}

fn confirm(d: &Path, file: &str) -> String {
    let (code, said) = quillo(d, &["confirm", file, "--yes"]);
    assert_eq!(code, Some(0), "{}", said);
    said
}

/// A server on a port of this machine that answers every request with `body`, until the test
/// ends: something for a call to reach.
fn answering(body: &'static str) -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            let _ = write!(s, "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", body.len(), body);
        }
    });
    port
}

// ---- what `quillo confirm` writes ----------------------------------------------------------------

#[test]
fn q1911_a_call_is_listed_with_its_port_where_that_is_not_its_schemes_own() {
    let program = r#"fn a() { return http.get("http://api.example:8443/x") }
fn b() { return http.get("https://api.example/x") }
fn c() { return http.get("http://plain.example:80/x") }
fn d() { return http.get("https://tls.example:443/x") }
fn e() { return http.get("https://odd.example:80/x") }
fn f() { return http.get("http://odd.example:443/x") }
fn g(id) { return http.get("http://part.example:8080/" + id) }
fn h(id) { return http.post(`https://tpl.example:9443/items/${id}`, {}) }
fn i() { return http.get("http://[::1]:9090/x") }
fn j() { return http.get("http://[::1]/x") }
fn k() { return http.get("HTTP://Upper.Example:8081/x") }
fn l() { return http.request("PUT", "http://req.example:1/x") }
fn m() { return http.get("http://last.example:65535/x") }
print("ok")
"#;
    let d = folder("http", &[("main.qwe", program)]);
    confirm(&d, "main.qwe");
    // In the file's own order (by text). A host alone: the scheme's port, written or not.
    assert_eq!(
        confirmed_hosts(&d, "main.qwe"),
        [
            "::1",
            "[::1]:9090",
            "api.example",
            "api.example:8443",
            "last.example:65535",
            "odd.example:443",
            "odd.example:80",
            "part.example:8080",
            "plain.example",
            "req.example:1",
            "tls.example",
            "tpl.example:9443",
            "upper.example:8081"
        ]
    );
    // What it wrote, it reads as complete.
    let (code, said) = quillo(&d, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
}

#[test]
fn q1911_a_port_that_is_worked_out_is_not_listed_and_a_bad_one_is_no_item() {
    let program = r#"fn a(p) { return http.get("http://worked.example:" + p) }
fn b(p) { return http.get(`http://tpl.example:${p}/x`) }
fn c() { return http.get("http://big.example:65536/x") }
fn d() { return http.get("http://zero.example:0/x") }
fn e() { return http.get("http://none.example:/x") }
print("ok")
"#;
    let d = folder("worked", &[("main.qwe", program)]);
    confirm(&d, "main.qwe");
    // An empty port is the scheme's own, as the client reads it; port 0 is written as it is, and
    // no call reaches it.
    assert_eq!(confirmed_hosts(&d, "main.qwe"), ["none.example", "zero.example:0"]);
}

#[test]
fn q1911_a_database_is_listed_with_the_port_its_driver_connects_to() {
    let program = r#"fn a() { return db.connect("postgres://u@pg.example/app") }
fn b() { return db.connect("postgresql://u@pg5.example:5433/app") }
fn c() { return db.connect("postgres://u@one.example,two.example:5434/app") }
fn d() { return db.connect("postgres://u@[::1]:5435/app") }
fn e() { return db.connect("mysql://u@my.example/app") }
fn f() { return db.connect("mariadb://u@maria.example:3307/app") }
fn g() { return db.connect("postgres://u@lead.example/app", { replicas: ["postgres://u@rep.example:6432/app"] }) }
fn h() { return db.connect("postgres:///app") }
print("ok")
"#;
    let d = folder("db", &[("main.qwe", program)]);
    confirm(&d, "main.qwe");
    assert_eq!(
        confirmed_hosts(&d, "main.qwe"),
        [
            "[::1]:5435",
            "lead.example:5432",
            "localhost:5432",
            "maria.example:3307",
            "my.example:3306",
            "one.example:5432",
            "pg.example:5432",
            "pg5.example:5433",
            "rep.example:6432",
            "two.example:5434"
        ]
    );
    let (code, said) = quillo(&d, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
}

#[test]
fn q1911_a_udp_send_and_a_push_are_listed_by_host_as_before() {
    let program = "fn a() { return udp.send(\"Syslog.Example\", 514, \"x\") }\nfn b() { return udp.send(\"[::1]\", 514, \"x\") }\nprint(\"ok\")\n";
    let d = folder("udp", &[("main.qwe", program)]);
    confirm(&d, "main.qwe");
    assert_eq!(confirmed_hosts(&d, "main.qwe"), ["::1", "syslog.example"]);
}

// ---- a file confirmed before ---------------------------------------------------------------------

#[test]
fn q1911_a_file_confirmed_before_ports_were_kept_says_what_is_missing_and_one_confirm_writes_it() {
    let program = "fn a() { return http.get(\"http://api.example:8443/x\") }\nfn b() { return http.get(\"https://web.example/x\") }\nfn c() { return db.connect(\"postgres://u@pg.example/app\") }\nprint(\"ok\")\n";
    let d = folder("before", &[("main.qwe", program), ("quillo.confirmed", "[\"main.qwe\"]\nhttp = [\"api.example\", \"pg.example\", \"web.example\"]\n")]);
    let (code, said) = quillo(&d, &["check", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("main.qwe:1: error: reaches api.example:8443: not confirmed for this file"), "{}", said);
    assert!(said.contains("main.qwe:3: error: reaches pg.example:5432: not confirmed for this file"), "{}", said);
    // The web's port is confirmed as it was.
    assert!(!said.contains("web.example"), "{}", said);
    confirm(&d, "main.qwe");
    // The two hosts alone are no longer reached by anything, and leave the list.
    assert_eq!(confirmed_hosts(&d, "main.qwe"), ["api.example:8443", "pg.example:5432", "web.example"]);
    let (code, said) = quillo(&d, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
}

// ---- what a run is held to -----------------------------------------------------------------------

#[test]
fn q1911_a_call_is_held_to_the_port_confirmed_for_its_host() {
    let port = answering("reached");
    let program = format!("print(http.get(\"http://127.0.0.1:{}/x\", {{}}, {{ public_only: false }}).body ?? \"no answer\")\n", port);
    let d = folder("held", &[("main.qwe", &program)]);
    confirm(&d, "main.qwe");
    assert_eq!(confirmed_hosts(&d, "main.qwe"), [format!("127.0.0.1:{}", port)]);
    let (code, said) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!((code, said.trim()), (Some(0), "reached"), "{}", said);
    // Each list that does not name the host with this port refuses the call, by its port.
    let other = if port == u16::MAX { port - 1 } else { port + 1 };
    let refused = format!("quillo: main.qwe: a call to 127.0.0.1:{} was refused: it is not confirmed for this file (`quillo confirm` lists it)", port);
    for list in ["\"127.0.0.1\"".to_string(), format!("\"127.0.0.1:{}\"", other), format!("\"localhost:{}\"", port), format!("\"*.0.0.1\", \"[127.0.0.1]:{}\", \"127.0.0.1:0{}\", \"127.0.0.1:+{}\"", port, port, port)] {
        std::fs::write(d.join("quillo.confirmed"), format!("[\"main.qwe\"]\nhttp = [{}]\n", list)).unwrap();
        let (_, said) = quillo(&d, &["run", "main.qwe"]);
        assert!(said.contains(&refused), "{}: {}", list, said);
        assert_eq!(said.lines().next(), Some("no answer"), "{}: {}", list, said);
    }
    // A pattern written by hand covers a port where it names it, and `*` covers every host and port.
    for list in [format!("\"*.0.0.1:{}\"", port), "\"*\"".to_string(), format!("\"other.example\", \"127.0.0.1:{}\"", port)] {
        std::fs::write(d.join("quillo.confirmed"), format!("[\"main.qwe\"]\nhttp = [{}]\n", list)).unwrap();
        let (_, said) = quillo(&d, &["run", "main.qwe"]);
        assert!(said.lines().next() == Some("reached") && !said.contains("was refused"), "{}: {}", list, said);
    }
}

#[test]
fn q1911_a_database_is_held_to_the_port_confirmed_for_its_host() {
    // Nothing listens on these: what is said tells who refused, the list or the connection.
    let program = "print(db.open(\"postgres://u@127.0.0.1:1/app?sslmode=disable&connect_timeout=2\"))\n";
    let d = folder("held-db", &[("main.qwe", program)]);
    for list in ["\"127.0.0.1\"", "\"127.0.0.1:5432\"", "\"127.0.0.1:2\"", "\"localhost:1\""] {
        std::fs::write(d.join("quillo.confirmed"), format!("[\"main.qwe\"]\nhttp = [{}]\n", list)).unwrap();
        let (_, said) = quillo(&d, &["run", "main.qwe"]);
        assert!(said.contains("quillo: main.qwe: 127.0.0.1:1 was refused: it is not confirmed for this file (`quillo confirm` lists it)"), "{}: {}", list, said);
        assert!(said.contains("err(\"db: 127.0.0.1:1 is not confirmed for main.qwe (quillo confirm)\")"), "{}: {}", list, said);
    }
    confirm(&d, "main.qwe");
    assert_eq!(confirmed_hosts(&d, "main.qwe"), ["127.0.0.1:1"]);
    let (_, said) = quillo(&d, &["run", "main.qwe"]);
    assert!(!said.contains("was refused") && !said.contains("not confirmed"), "{}", said);
    assert!(said.contains("err(\"db: "), "the connection itself fails: {}", said);
    // A default port is one the list names too: `postgres://h/app` is `h:5432`.
    let program = "print(db.open(\"postgres://u@127.0.0.1/app?sslmode=disable&connect_timeout=2\"))\nprint(db.connect(\"mysql://u@127.0.0.1/app\"))\n";
    let d = folder("held-db-default", &[("main.qwe", program)]);
    std::fs::write(d.join("quillo.confirmed"), "[\"main.qwe\"]\nhttp = [\"127.0.0.1\"]\n").unwrap();
    let (_, said) = quillo(&d, &["run", "main.qwe"]);
    assert!(said.contains("err(\"db: 127.0.0.1:5432 is not confirmed for main.qwe (quillo confirm)\")"), "{}", said);
    assert!(said.contains("127.0.0.1:3306 is not confirmed for main.qwe (quillo confirm)"), "{}", said);
}

// ---- the readers ---------------------------------------------------------------------------------

#[test]
fn q1911_an_item_names_a_port_only_as_digits_after_its_host() {
    use quillo::confirm::{item_port, reached, with_port};
    for (item, port) in [("db:5432", Some(5432)), ("[::1]:5432", Some(5432)), ("h:1", Some(1)), ("h:65535", Some(65535)), ("*.example.com:8443", Some(8443)), ("*:9000", Some(9000)), ("münchen.example:81", Some(81))] {
        assert_eq!(item_port(item), port, "{}", item);
    }
    for item in ["", "h", "h:", ":", ":80x", "h:0", "h:080", "h:+80", "h:-1", "h:65536", "h:99999999999", "h:80 ", "h: 80", "h:8o", "::1", "fe80::1:5432", "[::1]", "[::1]:", "[::1]5432", "[::1]:0", "[::1", "*", "*.example.com", "h:٨٠"] {
        assert_eq!(item_port(item), None, "{:?}", item);
    }
    assert_eq!(with_port("db.example", 5432), "db.example:5432");
    assert_eq!(with_port("::1", 5432), "[::1]:5432");
    assert_eq!(with_port("10.0.0.1", 1), "10.0.0.1:1");
    // What is written and what is read back agree, for a name and for both kinds of address.
    for host in ["db.example", "::1", "10.0.0.1", "fe80::1"] {
        for port in [1, 80, 5432, 65535] {
            assert_eq!(item_port(&with_port(host, port)), Some(port), "{} {}", host, port);
        }
    }
    for (url, whole, item) in [
        ("http://h:8080/", true, Some("h:8080")),
        ("https://h:443/", true, Some("h")),
        ("https://h/", true, Some("h")),
        ("http://h:80/", true, Some("h")),
        ("http://h:443/", true, Some("h:443")),
        ("https://h:80/", true, Some("h:80")),
        ("https://[::1]:8080/", true, Some("[::1]:8080")),
        ("https://[::1]/", true, Some("::1")),
        ("http://u:p@127.0.0.1:47831/boot", true, Some("127.0.0.1:47831")),
        // The user's part is no host: the call goes to 127.0.0.1, port 9.
        ("http://good.example:80@127.0.0.1:9/", true, Some("127.0.0.1:9")),
        ("https://API.Example.com.:8443/x", true, Some("api.example.com:8443")),
        ("//cdn.example:8443/x", true, Some("cdn.example:8443")),
        ("https://h:8443", false, None),
        ("https://h:8443/", false, Some("h:8443")),
        ("https://h:84", false, None),
        ("https://h:99999/", true, None),
        ("ftp://h:21/", true, None),
        ("https://", true, None),
    ] {
        assert_eq!(reached(url, whole).as_deref(), item, "{}", url);
    }
}

#[test]
fn q1911_a_drivers_hosts_come_with_their_ports() {
    let addrs = |url: &str| quillo::db::server_addrs(url).unwrap().unwrap();
    let one = |h: &str, p: u16| vec![(h.to_string(), p)];
    assert_eq!(addrs("postgres://u@db.example/app"), one("db.example", 5432));
    assert_eq!(addrs("postgres://u@DB.Example:5433/app"), one("db.example", 5433));
    assert_eq!(addrs("postgres:///app"), one("localhost", 5432));
    assert_eq!(addrs("postgres:///app?port=6000"), one("localhost", 6000));
    assert_eq!(addrs("postgres://u@[::1]:5435/app"), one("::1", 5435));
    // Each host its own port; one port written for all of them; an address in a host's place.
    assert_eq!(addrs("postgres://u@a,b:5433/app"), vec![("a".to_string(), 5432), ("b".to_string(), 5433)]);
    assert_eq!(addrs("postgres://u@/app?host=a&port=7000"), one("a", 7000));
    assert_eq!(addrs("postgres://u@a:5440/app?hostaddr=10.0.0.1"), vec![("a".to_string(), 5440), ("10.0.0.1".to_string(), 5440)]);
    // The address the driver goes to, not the one read by eye.
    assert_eq!(addrs("postgres://db.example.invalid/app@127.0.0.1:47977/x"), one("127.0.0.1", 47977));
    assert_eq!(addrs("mysql://u@my.example/app"), one("my.example", 3306));
    assert_eq!(addrs("mariadb://u:p@my.example:3307/app"), one("my.example", 3307));
    assert_eq!(addrs("mysql://u@[::1]:3308/app"), one("::1", 3308));
    // A socket is no host, and a file no server.
    assert!(quillo::db::server_addrs("postgres:///db?host=/var/run/postgresql").unwrap().is_err());
    assert!(quillo::db::server_addrs("mysql://u@h/db?socket=/tmp/m.sock").unwrap().is_err());
    assert!(quillo::db::server_addrs("data/app.db").is_none());
    assert!(quillo::db::server_addrs(":memory:").is_none());
    // The hosts alone are the same hosts.
    assert_eq!(quillo::confirm::db_hosts("postgres://u@a,b:5433/db?hostaddr=10.0.0.1").unwrap(), quillo::confirm::db_reached("postgres://u@a,b:5433/db?hostaddr=10.0.0.1").unwrap().iter().map(|i| i.rsplit_once(':').unwrap().0.to_string()).collect::<Vec<_>>());
}
