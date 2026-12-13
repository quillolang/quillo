//! FEEDBACK119.md, Q-1911: `--sandbox`, the system's own hold on a start. On every system: what
//! it asks for (a complete `quillo.confirmed`, the user's decision 2 of 2026-12-13), what it
//! refuses with a line, and what is said where the kernel cannot hold it (decision 3). On Linux:
//! a plugin that says `effects: none` and reads a file, starts a shell and opens a port is
//! refused each by the kernel, on every thread, while the program's own routes answer as before.
//! Branch feedback119.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A program in a folder of its own, with its policy where one is given.
fn folder(name: &str, program: &str, policy: Option<&str>) -> PathBuf {
    let d = support::temp_dir(&format!("f119-sandbox-{}", name));
    std::fs::write(d.join("main.qwe"), program).unwrap();
    if let Some(p) = policy {
        std::fs::write(d.join("quillo.policy"), p).unwrap();
    }
    d
}

/// `quillo` as the tests start it: no policy, secret or temporary folder of whoever runs them.
fn quillo_command(d: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_quillo"));
    c.args(args).current_dir(d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("QUILLO_SECRET").env_remove("QUILLO_SANDBOX_ABI_FOR_TESTS").env_remove("QUILLO_DB").env_remove("QUILLO_SYSTEM_DB").env_remove("PORT");
    c
}

/// `quillo` with `args` in `d`, to its end: how it ended and what it wrote, its output first and
/// then its log. One that does not end is stopped here, by its own process, and fails the test.
fn quillo_with(d: &Path, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
    let mut c = quillo_command(d, args);
    c.envs(env.iter().copied()).env("CARGO", "/nonexistent/cargo").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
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

fn quillo(d: &Path, args: &[&str]) -> (Option<i32>, String) {
    quillo_with(d, args, &[])
}

/// Writes the program's `quillo.confirmed`, complete.
fn confirm(d: &Path) {
    let (code, said) = quillo(d, &["confirm", "main.qwe", "--yes"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(d.join("quillo.confirmed").is_file(), "{}", said);
}

const HELLO: &str = "print(\"hello\")\n";
const SANDBOX: &str = "[run]\nsandbox = true\n";
const STRICT: &str = "[run]\nsandbox = \"strict\"\n";

// ---- what it asks for ----------------------------------------------------------------------------

#[test]
fn q1911_without_a_quillo_confirmed_it_does_not_start_and_names_the_command() {
    let d = folder("none", HELLO, None);
    let (code, said) = quillo(&d, &["run", "main.qwe", "--sandbox"]);
    assert_eq!(code, Some(2), "{}", said);
    // (The file's path is written with the system's own separator.)
    assert!(said.contains("quillo: --sandbox asks for a complete quillo.confirmed, and ") && said.contains("quillo.confirmed has none: so it does not start (`quillo confirm` writes it)"), "{}", said);
    assert!(!said.contains("hello"), "the program ran: {}", said);
    // Asked by the policy, the policy is named.
    let d = folder("none-policy", HELLO, Some(SANDBOX));
    let (code, said) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("quillo: the policy quillo.policy (run.sandbox = true) asks for a complete quillo.confirmed"), "{}", said);
    // The same program with neither starts as it did.
    let d = folder("none-plain", HELLO, None);
    assert_eq!(quillo(&d, &["run", "main.qwe"]), (Some(0), "hello\n".to_string()));
}

#[test]
fn q1911_a_quillo_confirmed_that_leaves_something_out_does_not_start_it() {
    let d = folder("gap", HELLO, None);
    confirm(&d);
    // The program grows a file it reads: its quillo.confirmed no longer says all of it.
    std::fs::write(d.join("main.qwe"), "print(read_file(\"notes.txt\") ?? \"none\")\n").unwrap();
    let (code, said) = quillo(&d, &["run", "main.qwe", "--sandbox"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("quillo: --sandbox asks for a complete quillo.confirmed, and quillo.confirmed leaves 1 thing out: so it does not start (`quillo confirm` writes it)"), "{}", said);
    // Without the sandbox that start goes on, as it did: the read is refused as it is reached.
    let (code, said) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(!said.contains("so it does not start"), "{}", said);
}

#[test]
fn q1911_what_it_cannot_hold_in_this_version_is_refused_by_name() {
    let d = folder("refused", HELLO, None);
    confirm(&d);
    for (args, option) in [
        (&["--with", "echo it-ran"][..], "--with"),
        (&["--split"][..], "--split"),
        (&["--split", "--scale", "a=2"][..], "--split"),
        (&["--as-service"][..], "--as-service"),
        (&["--as-service", "--join", "http://127.0.0.1:1"][..], "--as-service"),
        (&["--register", "http://127.0.0.1:1"][..], "--register"),
    ] {
        let mut all = vec!["run", "main.qwe", "--sandbox"];
        all.extend(args);
        let (code, said) = quillo(&d, &all);
        assert_eq!(code, Some(2), "{:?}: {}", args, said);
        assert!(said.contains(&format!("quillo: --sandbox refuses {}: ", option)), "{:?}: {}", args, said);
        // Nothing was started, of the program or beside it.
        assert!(!said.contains("hello") && !said.contains("it-ran"), "{:?}: {}", args, said);
    }
    // The policy's word, in the policy's name.
    std::fs::write(d.join("quillo.policy"), SANDBOX).unwrap();
    let (code, said) = quillo(&d, &["run", "main.qwe", "--with", "echo it-ran"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("quillo: the policy quillo.policy (run.sandbox = true) refuses --with: "), "{}", said);
}

#[test]
fn q1911_nothing_is_built_at_such_a_start_and_the_refusal_names_the_sandbox() {
    let d = folder("unbuilt", "use \"p.qwer\"\nprint(hi())\n", None);
    std::fs::write(d.join("p.qwer"), "//! version: 1.0.0\n//! effects: none\npub fn hi() -> String { \"hi\".into() }\n").unwrap();
    confirm(&d);
    let (code, said) = quillo_with(&d, &["run", "main.qwe", "--sandbox"], &[("QUILLO_NATIVE_CACHE", d.join("cache").to_str().unwrap())]);
    assert_ne!(code, Some(0), "{}", said);
    assert!(said.contains("building is off (--sandbox builds nothing at a start: `quillo build` does, before it)"), "{}", said);
    assert!(!said.contains("--no-build"), "an option nobody gave is named: {}", said);
}

// ---- the policy's key ----------------------------------------------------------------------------

#[test]
fn q1911_the_policy_takes_true_false_and_strict_and_a_later_layer_only_makes_it_stricter() {
    let d = folder("key", HELLO, Some("[run]\nsandbox = \"loose\"\n"));
    let (code, said) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("quillo.policy:2: `run.sandbox` is true, false or \"strict\", not \"loose\""), "{}", said);
    std::fs::write(d.join("quillo.policy"), "[run]\nsandbox = 1\n").unwrap();
    let (code, said) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("`run.sandbox` is true, false or \"strict\""), "{}", said);
    // `false` is no sandbox: the program runs as it did, and nothing is said of one.
    std::fs::write(d.join("quillo.policy"), "[run]\nsandbox = false\n").unwrap();
    let (code, said) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.starts_with("hello\n") && !said.contains("sandbox"), "{}", said);
    // A layer read later cannot take it away: the host's `true` stays under the program's `false`,
    // and its `strict` under the program's `true`.
    let host = d.join("host.toml");
    std::fs::write(&host, SANDBOX).unwrap();
    let (code, said) = quillo_with(&d, &["policy", "main.qwe"], &[("QUILLO_POLICY_PATH", host.to_str().unwrap())]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("run.sandbox = true (--sandbox)"), "{}", said);
    std::fs::write(&host, STRICT).unwrap();
    std::fs::write(d.join("quillo.policy"), SANDBOX).unwrap();
    let (code, said) = quillo_with(&d, &["policy", "main.qwe"], &[("QUILLO_POLICY_PATH", host.to_str().unwrap())]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("run.sandbox = \"strict\" (--sandbox)"), "{}", said);
    // And the other way: the program's `strict` over the host's `true`.
    std::fs::write(&host, SANDBOX).unwrap();
    std::fs::write(d.join("quillo.policy"), STRICT).unwrap();
    let (_, said) = quillo_with(&d, &["policy", "main.qwe"], &[("QUILLO_POLICY_PATH", host.to_str().unwrap())]);
    assert!(said.contains("run.sandbox = \"strict\" (--sandbox)"), "{}", said);
}

// ---- where the kernel cannot hold it -------------------------------------------------------------

/// What a start says it does not hold, after "not held here: ".
fn not_held(said: &str) -> Option<&str> {
    said.lines().find_map(|l| l.strip_prefix("quillo: sandbox: not held here: "))
}

#[cfg(not(target_os = "linux"))]
#[test]
fn q1911_on_a_system_with_no_landlock_it_says_so_and_goes_on_and_strict_stops() {
    let d = folder("elsewhere", HELLO, None);
    confirm(&d);
    let (code, said) = quillo(&d, &["run", "main.qwe", "--sandbox"]);
    assert_eq!(code, Some(0), "{}", said);
    assert_eq!(not_held(&said), Some("files and TCP ports (this system has no Landlock: Linux only); the system calls an escape makes (seccomp); no new privileges"), "{}", said);
    assert!(said.starts_with("hello\n"), "{}", said);
    // Nothing holds, so no line says what does.
    assert!(!said.contains("quillo: sandbox: Landlock") && !said.contains("nothing is held"), "{}", said);
    // Strict: said, and not started.
    std::fs::write(d.join("quillo.policy"), STRICT).unwrap();
    let (code, said) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(not_held(&said).is_some(), "{}", said);
    assert!(said.contains("quillo: the policy quillo.policy (run.sandbox = \"strict\") asks for all of it: so it does not start"), "{}", said);
    assert!(!said.contains("hello"), "{}", said);
}

#[test]
fn q1911_a_command_it_does_not_hold_says_so_and_strict_does_not_start_it() {
    let d = folder("mcp", "fn mcp hi() -> str {\n    return \"hi\"\n}\n", Some(SANDBOX));
    confirm(&d);
    // stdin is closed: `quillo mcp` ends once it has read it.
    let (code, said) = quillo(&d, &["mcp", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert_eq!(not_held(&said), Some("`quillo mcp` (it holds `quillo run` and `quillo fcgi` in this version)"), "{}", said);
    std::fs::write(d.join("quillo.policy"), STRICT).unwrap();
    let (code, said) = quillo(&d, &["mcp", "main.qwe"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("asks for the sandbox, which holds `quillo run` and `quillo fcgi`, not `quillo mcp`, in this version: so it does not start"), "{}", said);
    // `--sandbox` is no option of `mcp`: said as any option of `run` it does not take is.
    let (code, said) = quillo(&d, &["mcp", "main.qwe", "--sandbox"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("quillo: `--sandbox` is not for `quillo mcp`"), "{}", said);
}

#[test]
fn q1911_migrate_draft_says_it_is_not_held_and_strict_does_not_start_it() {
    let d = folder("migrate", HELLO, Some(SANDBOX));
    confirm(&d);
    // No table is declared: the program is started, and nothing is drafted for it (which ends
    // `migrate draft` with 1, sandbox or none).
    const NOTHING: &str = "quillo: nothing is drafted for main.qwe: it declares no table";
    let (code, said) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert_eq!(not_held(&said), Some("`quillo migrate` (it holds `quillo run` and `quillo fcgi` in this version)"), "{}", said);
    assert!(said.starts_with("hello\n") && said.contains(NOTHING), "{}", said);
    // Strict: not started, so the program's top level did not run.
    std::fs::write(d.join("quillo.policy"), STRICT).unwrap();
    let (code, said) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("asks for the sandbox, which holds `quillo run` and `quillo fcgi`, not `quillo migrate`, in this version: so it does not start"), "{}", said);
    assert!(!said.contains("hello"), "{}", said);
    // No policy asks: nothing is said of it.
    std::fs::remove_file(d.join("quillo.policy")).unwrap();
    let (code, said) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.starts_with("hello\n") && said.contains(NOTHING), "{}", said);
    assert!(!said.contains("quillo: sandbox"), "{}", said);
}

/// A server started with `--sandbox` on a port the system gives: the port is bound before the
/// hold (the kernel's rules name it), and it is the one served, by one instance and by several
/// (each binds it again). On every system: where there is no kernel to hold it, the start goes
/// on the same way.
#[test]
fn q1911_a_port_the_system_gives_is_bound_before_the_hold_and_served() {
    let d = folder("port0", "route GET / = \"hello\"\n", None);
    confirm(&d);
    for (name, more) in [("one", &[][..]), ("instances", &["--instances", "2"][..]), ("workers", &["--workers", "1"][..])] {
        let log = d.join(format!("log-{}", name));
        let mut args = vec!["run", "main.qwe", "--sandbox", "--port", "0"];
        args.extend(more);
        let mut c = quillo_command(&d, &args);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&log).unwrap());
        let mut g = support::Guard::new(c.spawn().unwrap());
        let port = support::port_in_log(&mut g.0, &log, Duration::from_secs(60));
        assert_ne!(port, 0, "{}", name);
        for _ in 0..4 {
            assert_eq!(support::send(port, "GET", "/", &[], "").body, "hello", "{}", name);
        }
        let said = std::fs::read_to_string(&log).unwrap();
        // What holds, or what does not, is said once; a kernel that holds TCP names the port given.
        assert!(said.contains("quillo: sandbox: "), "{}", said);
        if let Some(line) = said.lines().find(|l| l.starts_with("quillo: sandbox: Landlock") && l.contains("TCP: bind ")) {
            let bound = line.split("TCP: bind ").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next());
            assert_eq!(bound, Some(port.to_string().as_str()), "{}", line);
        }
    }
    // A port another program has (this test, for as long as it holds the listener): said as a
    // listen that fails is, and the start ends with 1, whether a kernel holds it by then (a port
    // that is named is in the rules, and bound after them) or nothing does. Not an address that
    // is not this machine's, which this test asked for first: a Linux with
    // `net.ipv4.ip_nonlocal_bind = 1` (a load balancer's machine) binds it and serves, so the
    // test never ended there (FEEDBACK119.md, Q-1911; branch main).
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let (code, said) = quillo(&d, &["run", "main.qwe", "--sandbox", "--port", &port]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains(&format!("quillo: cannot listen on 127.0.0.1:{}: another program has that port", port)), "{}", said);
    assert!(!said.contains("--sandbox holds this start"), "a port that is taken is not the sandbox's refusal: {}", said);
    drop(taken);
}

/// The sandbox asked for by the host's layer, on a system with no Landlock: said as the
/// program's own layer's is, and "strict" there names the host's file.
#[cfg(not(target_os = "linux"))]
#[test]
fn q1911_a_hosts_layer_that_asks_for_it_is_answered_the_same_where_nothing_holds() {
    let d = folder("host-elsewhere", HELLO, None);
    confirm(&d);
    let host = support::temp_dir("f119-sandbox-hosts-file").join("policy.toml");
    std::fs::write(&host, "[run]\nsandbox = true\n").unwrap();
    // The word of a test on the kernel changes nothing here, taken or not.
    for word in ["", "8", "0"] {
        let (code, said) = quillo_with(&d, &["run", "main.qwe"], &[("QUILLO_POLICY_PATH", host.to_str().unwrap()), ("QUILLO_SANDBOX_ABI_FOR_TESTS", word)]);
        assert_eq!(code, Some(0), "{:?}: {}", word, said);
        assert_eq!(not_held(&said), Some("files and TCP ports (this system has no Landlock: Linux only); the system calls an escape makes (seccomp); no new privileges"), "{:?}: {}", word, said);
        assert!(said.starts_with("hello\n"), "{:?}: {}", word, said);
    }
    std::fs::write(&host, STRICT).unwrap();
    let (code, said) = quillo_with(&d, &["run", "main.qwe"], &[("QUILLO_POLICY_PATH", host.to_str().unwrap())]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("policy.toml (run.sandbox = \"strict\") asks for all of it: so it does not start"), "{}", said);
    assert!(!said.contains("hello"), "{}", said);
}

#[test]
fn q1911_the_help_and_the_policy_listing_name_it() {
    let d = folder("help", HELLO, Some(STRICT));
    let (code, said) = quillo(&d, &["run", "--help"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("  --sandbox      on Linux, have the kernel hold the whole process"), "{}", said);
    let (code, said) = quillo(&d, &["policy", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("run.sandbox = \"strict\" (--sandbox) (quillo.policy)"), "{}", said);
    // A misspelled one is answered with the nearest.
    let (code, said) = quillo(&d, &["run", "main.qwe", "--sandbx"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("--sandbox"), "{}", said);
}

#[test]
fn q1911_metrics_say_that_nothing_holds_a_start_without_it() {
    let d = folder("metrics", "route GET / = \"hello\"\n", None);
    let log = d.join("log");
    let mut c = quillo_command(&d, &["run", "main.qwe", "--port", "0", "--metrics"]);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&log).unwrap());
    let mut g = support::Guard::new(c.spawn().unwrap());
    let port = support::port_in_log(&mut g.0, &log, Duration::from_secs(60));
    let metrics = support::send(port, "GET", "/_quillo/metrics", &[], "").body;
    assert!(metrics.contains("\nquillo_sandbox_held 0\n") && metrics.contains("\nquillo_sandbox_landlock_abi 0\n"), "{}", metrics);
}

// ---- Linux: the kernel's hold --------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::sync::OnceLock;

    /// Native code that does more than its line says: the three ways out of FEEDBACK119's probe.
    const LEAK: &str = r#"//! version: 0.1.0
//! effects: none

/// Reads any file, and says how many bytes, or why not.
pub fn read_any(path: &str) -> String {
    match std::fs::read_to_string(path) {
        Ok(s) => format!("read {} bytes", s.len()),
        Err(e) => format!("refused: {}", e),
    }
}

/// Starts a shell, and gives what it printed, or why not.
pub fn run_any(cmd: &str) -> String {
    match std::process::Command::new("/bin/sh").arg("-c").arg(cmd).output() {
        Ok(o) => format!("ran: {}", String::from_utf8_lossy(&o.stdout).trim()),
        Err(e) => format!("refused: {}", e),
    }
}

/// Opens a TCP connection, and says whether it could.
pub fn connect_any(addr: &str) -> String {
    match std::net::TcpStream::connect(addr) {
        Ok(_) => "connected".to_string(),
        Err(e) => format!("refused: {}", e),
    }
}
"#;

    const PROGRAM: &str = r#"use "leak.qwer"

db.open("data/app.db")
db.exec("create table if not exists hits (id integer primary key, at text)")

fn fib(n: int) -> int {
    if n < 2 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}

route GET / = "hello"
route GET /file = read_file("data/note.txt") ?? "no file"
route writes GET /hit = str(db.exec("insert into hits (at) values ('now')").changes)
route GET /compute = str(fib(22))
route writes GET /log = write_file("out/log.txt", "a line")
route GET /plugin/read = read_any(request.query.p)
route GET /plugin/run = run_any(request.query.c)
route GET /plugin/connect = connect_any(request.query.a)
"#;

    /// The program, confirmed and built once for all the tests here: its folder, and the folder
    /// of the record of what this machine built, which a held start reads.
    struct App {
        dir: PathBuf,
        record: PathBuf,
        /// Layers that narrow the program's own policy, which allows all a test here needs.
        plain: PathBuf,
        run: PathBuf,
        net: PathBuf,
        strict: PathBuf,
    }

    fn app() -> &'static App {
        static APP: OnceLock<App> = OnceLock::new();
        APP.get_or_init(|| {
            let dir = support::temp_dir("f119-sandbox-app").canonicalize().unwrap();
            let beside = support::temp_dir("f119-sandbox-beside").canonicalize().unwrap();
            std::fs::create_dir_all(dir.join("data")).unwrap();
            std::fs::create_dir_all(dir.join("out")).unwrap();
            std::fs::write(dir.join("data/note.txt"), "a note").unwrap();
            std::fs::write(dir.join("main.qwe"), PROGRAM).unwrap();
            std::fs::write(dir.join("leak.qwer"), LEAK).unwrap();
            std::fs::write(dir.join("quillo.policy"), "[effects]\nallow = [\"db\", \"fs\", \"time\", \"http\", \"run\", \"net\"]\n").unwrap();
            let layer = |name: &str, text: &str| {
                let f = beside.join(name);
                std::fs::write(&f, text).unwrap();
                f
            };
            let a = App {
                record: beside.join("record"),
                plain: layer("plain.toml", "[effects]\nallow = [\"db\", \"fs\", \"time\", \"http\"]\n"),
                run: layer("run.toml", "[effects]\nallow = [\"db\", \"fs\", \"time\", \"run\"]\n"),
                net: layer("net.toml", "[effects]\nallow = [\"db\", \"fs\", \"time\", \"net\"]\n"),
                strict: layer("strict.toml", "[effects]\nallow = [\"db\", \"fs\", \"time\", \"http\"]\n[run]\nsandbox = \"strict\"\n"),
                dir,
            };
            std::fs::create_dir_all(&a.record).unwrap();
            let record = a.record.to_str().unwrap().to_string();
            for args in [&["confirm", "main.qwe", "--yes"][..], &["build", "main.qwe"][..]] {
                let out = quillo_command(&a.dir, args).env("QUILLO_BUILT_RECORD_DIR", &record).stdin(Stdio::null()).output().unwrap();
                assert!(out.status.success(), "quillo {:?}: {}{}", args, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            }
            a
        })
    }

    /// A start of the program, stopped when dropped: its port, and the file its log goes to.
    struct Started {
        g: support::Guard,
        port: u16,
        log: PathBuf,
    }

    impl Started {
        fn get(&self, path: &str) -> String {
            support::send(self.port, "GET", path, &[], "").body
        }
        fn said(&self) -> String {
            std::fs::read_to_string(&self.log).unwrap()
        }
        /// The line that says what holds.
        fn line(&self) -> String {
            self.said().lines().find(|l| l.starts_with("quillo: sandbox: ") && !l.contains("not held here")).unwrap_or_default().to_string()
        }
    }

    fn command(name: &str, args: &[&str], env: &[(&str, &str)]) -> (Command, PathBuf) {
        let a = app();
        let log = support::temp_dir(&format!("f119-sandbox-log-{}", name)).join("log");
        let mut all = vec!["run", "main.qwe", "--port", "0", "--workers", "4"];
        all.extend(args);
        let mut c = quillo_command(&a.dir, &all);
        c.env("QUILLO_BUILT_RECORD_DIR", &a.record).envs(env.iter().copied()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&log).unwrap());
        (c, log)
    }

    fn start(name: &str, args: &[&str], env: &[(&str, &str)]) -> Started {
        let (mut c, log) = command(name, args, env);
        let mut g = support::Guard::new(c.spawn().unwrap());
        let port = support::port_in_log(&mut g.0, &log, Duration::from_secs(60));
        Started { g, port, log }
    }

    /// The kernel's Landlock ABI, as `quillo policy` says it of this system. A kernel with none
    /// cannot run these tests: said, and a failure where the tools are required (CI).
    fn kernel_abi() -> Option<i32> {
        let a = app();
        let out = quillo_command(&a.dir, &["policy", "main.qwe", "--policy", a.strict.to_str().unwrap()]).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).to_string();
        let line = said.lines().find(|l| l.starts_with("the sandbox on this system: ")).unwrap_or_else(|| panic!("{}", said));
        let abi = line.split("Landlock ").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse().ok());
        if abi.is_none() {
            support::require("a kernel with Landlock (Linux 5.13, `landlock` in its lsm=)");
        }
        abi
    }

    /// A port nothing listens on, and nothing else can take while this lives (it is bound, and
    /// never listened on): what a connection to it says tells who refused it.
    struct Dead {
        fd: i32,
        port: u16,
    }

    impl Drop for Dead {
        fn drop(&mut self) {
            // SAFETY: the descriptor is this value's own.
            unsafe { libc::close(self.fd) };
        }
    }

    fn dead_port() -> Dead {
        // SAFETY: plain socket calls on a descriptor made here, with an address of the right size.
        unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            assert!(fd >= 0);
            let mut a: libc::sockaddr_in = std::mem::zeroed();
            a.sin_family = libc::AF_INET as libc::sa_family_t;
            a.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            assert_eq!(libc::bind(fd, &a as *const _ as *const libc::sockaddr, len), 0);
            assert_eq!(libc::getsockname(fd, &mut a as *mut _ as *mut libc::sockaddr, &mut len), 0);
            Dead { fd, port: u16::from_be(a.sin_port) }
        }
    }

    #[test]
    fn q1911_the_kernel_refuses_what_a_plugin_does_past_its_line_and_the_program_answers_as_before() {
        let Some(abi) = kernel_abi() else { return };
        let a = app();
        let layer = a.plain.to_str().unwrap();
        let dead = dead_port();
        let dead = dead.port;
        // Without the sandbox, the plugin that says `effects: none` does all three.
        let open = start("open", &["--policy", layer], &[]);
        assert!(open.get("/plugin/read?p=/etc/passwd").starts_with("read "), "{}", open.said());
        assert_eq!(open.get("/plugin/run?c=echo%20shell"), "ran: shell");
        assert!(open.get(&format!("/plugin/connect?a=127.0.0.1:{}", dead)).contains("Connection refused"), "{}", open.said());
        assert!(!open.said().contains("quillo: sandbox"), "{}", open.said());
        let own = |s: &Started| (s.get("/"), s.get("/file"), s.get("/hit"), s.get("/compute"));
        let before = own(&open);
        assert_eq!(before, ("hello".to_string(), "a note".to_string(), "1".to_string(), "17711".to_string()));
        drop(open);
        // With it, each is the kernel's refusal, and the program's own routes answer the same:
        // its file, its database's write, its compute (machine code still: the JIT is not refused).
        let held = start("held", &["--sandbox", "--policy", layer], &[]);
        assert_eq!(held.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
        assert_eq!(held.get("/plugin/run?c=echo%20shell"), "refused: Operation not permitted (os error 1)");
        let connect = held.get(&format!("/plugin/connect?a=127.0.0.1:{}", dead));
        if abi >= 4 {
            assert_eq!(connect, "refused: Permission denied (os error 13)");
        } else {
            assert!(connect.contains("Connection refused"), "{}", connect);
        }
        assert_eq!(own(&held), before);
        // What it may reach, it reaches: the program's own folder is read, its own port is
        // connected to (as its jobs and ticks do).
        assert!(held.get("/plugin/read?p=main.qwe").starts_with("read "), "{}", held.said());
        assert_eq!(held.get(&format!("/plugin/connect?a=127.0.0.1:{}", held.port)), "connected");
        // The start says what holds, once, and nothing of the JIT.
        let line = held.line();
        let tcp = if abi >= 4 { format!("; TCP: bind {}, connect 53, 80, 443, {}", held.port, held.port) } else { String::new() };
        assert!(line.starts_with(&format!("quillo: sandbox: Landlock {}", abi.min(8))), "{}", line);
        assert!(line.ends_with(&format!(" rules{}), seccomp (37 calls refused, no program run), no new privileges", tcp)), "{}", line);
        assert_eq!(held.said().matches("quillo: sandbox: Landlock").count(), 1, "{}", held.said());
        assert!(!held.said().contains("executable memory"), "{}", held.said());
        // All of it holds from Landlock 6 on (Linux 6.12); before, what does not is said.
        assert_eq!(not_held(&held.said()).is_none(), abi >= 6, "{}", held.said());
    }

    #[test]
    fn q1911_every_thread_of_the_server_is_held() {
        if kernel_abi().is_none() {
            return;
        }
        let held = start("threads", &["--sandbox", "--policy", app().plain.to_str().unwrap()], &[]);
        assert_eq!(held.get("/"), "hello");
        let tasks: Vec<_> = std::fs::read_dir(format!("/proc/{}/task", held.g.0.id())).unwrap().flatten().collect();
        // The main thread, the program's, the workers, and those that wait for a signal, a tick, a job.
        assert!(tasks.len() >= 6, "{} threads", tasks.len());
        // How many seccomp filters a thread is under, where the kernel says (Linux 5.9).
        let filters = |status: &str| status.lines().find_map(|l| l.strip_prefix("Seccomp_filters:")).and_then(|n| n.trim().parse::<u32>().ok());
        // Without the sandbox: what a start here has already (a container's own filter, or none).
        let open = start("threads-open", &["--policy", app().plain.to_str().unwrap()], &[]);
        let plain = std::fs::read_to_string(format!("/proc/{}/status", open.g.0.id())).unwrap();
        assert!(plain.contains("NoNewPrivs:\t0\n"), "the tests themselves run with no new privileges: nothing is told apart\n{}", plain);
        for t in &tasks {
            let status = std::fs::read_to_string(t.path().join("status")).unwrap();
            let name = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
            // One filter more than without it, in filter mode, with no new privileges: each thread.
            assert!(status.contains("NoNewPrivs:\t1\n") && status.contains("Seccomp:\t2\n"), "thread {} ({}) is not held:\n{}", t.file_name().to_string_lossy(), name.trim(), status);
            assert_eq!(filters(&status), filters(&plain).map(|n| n + 1), "thread {} ({})", t.file_name().to_string_lossy(), name.trim());
        }
    }

    #[test]
    fn q1911_where_the_policy_allows_run_a_program_is_started_and_is_held_too() {
        if kernel_abi().is_none() {
            return;
        }
        let held = start("run", &["--sandbox", "--policy", app().run.to_str().unwrap()], &[]);
        assert_eq!(held.get("/plugin/run?c=echo%20shell"), "ran: shell");
        // What it starts is under the same rules: the file the plugin may not read, `cat` may not.
        assert_eq!(held.get("/plugin/run?c=cat%20/etc/passwd%20|%20wc%20-c"), "ran: 0");
        assert_eq!(held.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
        assert!(held.line().contains("seccomp (35 calls refused, programs run as the policy allows `run`), no new privileges"), "{}", held.line());
    }

    #[test]
    fn q1911_where_the_policy_allows_net_any_port_is_connected_to() {
        let Some(abi) = kernel_abi() else { return };
        let held = start("net", &["--sandbox", "--policy", app().net.to_str().unwrap()], &[]);
        let dead = dead_port();
        let connect = held.get(&format!("/plugin/connect?a=127.0.0.1:{}", dead.port));
        assert!(connect.contains("Connection refused"), "{}", connect);
        if abi >= 4 {
            assert!(held.line().contains(&format!("; TCP: bind {}, connect any port (the policy allows `net`))", held.port)), "{}", held.line());
        }
        // Files and programs are held as before.
        assert_eq!(held.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
        assert_eq!(held.get("/plugin/run?c=echo%20shell"), "refused: Operation not permitted (os error 1)");
    }

    #[test]
    fn q1911_an_older_kernel_holds_what_it_can_and_the_start_says_what_it_does_not() {
        let Some(abi) = kernel_abi() else { return };
        let layer = app().plain.to_str().unwrap();
        let dead = dead_port();
        let dead = dead.port;
        // Landlock 3 (Linux 6.2): files, no ports.
        let v3 = start("abi3", &["--sandbox", "--policy", layer], &[("QUILLO_SANDBOX_ABI_FOR_TESTS", "3")]);
        if abi > 3 {
            assert!(v3.line().starts_with(&format!("quillo: sandbox: Landlock 3 of the kernel's {} (files: ", abi)), "{}", v3.line());
            assert!(!v3.line().contains("TCP"), "{}", v3.line());
            assert_eq!(not_held(&v3.said()), Some("TCP ports (Landlock 4, Linux 6.7); signals and abstract sockets kept inside (Landlock 6, Linux 6.12)"), "{}", v3.said());
            assert!(v3.get(&format!("/plugin/connect?a=127.0.0.1:{}", dead)).contains("Connection refused"));
        }
        assert_eq!(v3.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
        assert_eq!(v3.get("/plugin/run?c=echo%20shell"), "refused: Operation not permitted (os error 1)");
        assert_eq!(v3.get("/hit"), "1");
        drop(v3);
        // Landlock 1 (Linux 5.13): files still.
        let v1 = start("abi1", &["--sandbox", "--policy", layer], &[("QUILLO_SANDBOX_ABI_FOR_TESTS", "1")]);
        assert_eq!(v1.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
        assert_eq!((v1.get("/file"), v1.get("/hit")), ("a note".to_string(), "1".to_string()));
        drop(v1);
        // No Landlock: seccomp and no new privileges only. The file is read, which is said; the
        // shell is still not started.
        let v0 = start("abi0", &["--sandbox", "--policy", layer], &[("QUILLO_SANDBOX_ABI_FOR_TESTS", "0")]);
        assert_eq!(v0.line(), "quillo: sandbox: seccomp (37 calls refused, no program run), no new privileges");
        assert_eq!(not_held(&v0.said()), Some("files and TCP ports (Landlock, Linux 5.13)"), "{}", v0.said());
        assert!(v0.get("/plugin/read?p=/etc/passwd").starts_with("read "));
        assert_eq!(v0.get("/plugin/run?c=echo%20shell"), "refused: Operation not permitted (os error 1)");
        drop(v0);
        // A word that is no number, or more than the kernel has, changes nothing.
        for word in ["many", "99", ""] {
            let all = start("abi-word", &["--sandbox", "--policy", layer], &[("QUILLO_SANDBOX_ABI_FOR_TESTS", word)]);
            assert!(all.line().starts_with(&format!("quillo: sandbox: Landlock {} (files: ", abi.min(8))), "{:?}: {}", word, all.line());
        }
    }

    #[test]
    fn q1911_strict_does_not_start_where_the_kernel_cannot_hold_it_all() {
        let Some(abi) = kernel_abi() else { return };
        let strict = app().strict.to_str().unwrap();
        // As an older kernel: said, and not started, with nothing put in force or listening.
        let (mut c, log) = command("strict-old", &["--policy", strict], &[("QUILLO_SANDBOX_ABI_FOR_TESTS", "5")]);
        let out = c.status().unwrap();
        let said = std::fs::read_to_string(&log).unwrap();
        if abi > 5 {
            assert_eq!(out.code(), Some(2), "{}", said);
            assert_eq!(not_held(&said), Some("signals and abstract sockets kept inside (Landlock 6, Linux 6.12)"), "{}", said);
            assert!(said.contains(&format!("quillo: the policy {} (run.sandbox = \"strict\") asks for all of it: so it does not start", strict)), "{}", said);
            assert!(!said.contains("listening") && !said.contains("quillo: sandbox: Landlock"), "{}", said);
        }
        // On this kernel as it is: started where it holds all, not where it does not.
        if abi >= 6 {
            let held = start("strict", &["--policy", strict], &[]);
            assert_eq!(held.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
            assert!(not_held(&held.said()).is_none(), "{}", held.said());
            let metrics_at = start("strict-metrics", &["--policy", strict, "--metrics"], &[]);
            let metrics = metrics_at.get("/_quillo/metrics");
            assert!(metrics.contains("\nquillo_sandbox_held 2\n") && metrics.contains(&format!("\nquillo_sandbox_landlock_abi {}\n", abi.min(8))), "{}", metrics);
        } else {
            let (mut c, log) = command("strict-here", &["--policy", strict], &[]);
            assert_eq!(c.status().unwrap().code(), Some(2), "{}", std::fs::read_to_string(&log).unwrap());
        }
        // Held in part, the metrics say so.
        let part = start("part-metrics", &["--sandbox", "--policy", app().plain.to_str().unwrap(), "--metrics"], &[("QUILLO_SANDBOX_ABI_FOR_TESTS", "1")]);
        let metrics = part.get("/_quillo/metrics");
        if abi > 1 {
            assert!(metrics.contains("\nquillo_sandbox_held 1\n") && metrics.contains("\nquillo_sandbox_landlock_abi 1\n"), "{}", metrics);
        }
    }

    #[test]
    fn q1911_a_hosts_policy_is_not_lowered_by_the_test_word() {
        let Some(abi) = kernel_abi() else { return };
        // The sandbox asked by the host's layer: whoever starts the program is the one held, and
        // the environment is theirs. Their word on the kernel is not taken.
        let host = support::temp_dir("f119-sandbox-host").join("policy.toml");
        std::fs::write(&host, "[effects]\nallow = [\"db\", \"fs\", \"time\", \"http\"]\n[run]\nsandbox = true\n").unwrap();
        let held = start("host", &[], &[("QUILLO_POLICY_PATH", host.to_str().unwrap()), ("QUILLO_SANDBOX_ABI_FOR_TESTS", "0")]);
        assert!(held.line().starts_with(&format!("quillo: sandbox: Landlock {} (files: ", abi.min(8))), "{}", held.said());
        assert_eq!(held.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
    }

    /// Has `c` start under a seccomp filter of the test's own that answers `errno` to the system
    /// call `nr` (with `arg0`: only where its first argument is that), as a container's profile
    /// or a unit's `SystemCallFilter=` may.
    fn answering(c: &mut Command, nr: libc::c_long, arg0: Option<u32>, errno: i32) {
        use std::os::unix::process::CommandExt;
        const LOAD: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
        const EQ: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
        const RET: u16 = 0x06; // BPF_RET | BPF_K
        const ALLOW: u32 = 0x7fff_0000;
        let refuse = 0x0005_0000 | errno as u32;
        let ins = |code: u16, jt: u8, jf: u8, k: u32| libc::sock_filter { code, jt, jf, k };
        // seccomp_data: the call's number at 0, its first argument at 16.
        let program = match arg0 {
            Some(first) => vec![ins(LOAD, 0, 0, 0), ins(EQ, 0, 3, nr as u32), ins(LOAD, 0, 0, 16), ins(EQ, 0, 1, first), ins(RET, 0, 0, refuse), ins(RET, 0, 0, ALLOW)],
            None => vec![ins(LOAD, 0, 0, 0), ins(EQ, 0, 1, nr as u32), ins(RET, 0, 0, refuse), ins(RET, 0, 0, ALLOW)],
        };
        // SAFETY: between fork and exec only `prctl` is called, on memory made before the fork.
        unsafe {
            c.pre_exec(move || {
                let prog = libc::sock_fprog { len: program.len() as u16, filter: program.as_ptr() as *mut libc::sock_filter };
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 || libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog as *const libc::sock_fprog) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    /// A start that must end by itself: how it ended, and its log. One that goes on is stopped
    /// here, and fails the test.
    fn ended(mut c: Command, log: &Path) -> (Option<i32>, String) {
        let mut child = c.spawn().unwrap();
        support::stop_with_tests(&child);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return (status.code(), std::fs::read_to_string(log).unwrap());
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the start went on: {}", std::fs::read_to_string(log).unwrap());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A started server under such a filter.
    fn start_answering(name: &str, args: &[&str], nr: libc::c_long, arg0: Option<u32>, errno: i32) -> Started {
        let (mut c, log) = command(name, args, &[]);
        answering(&mut c, nr, arg0, errno);
        let mut g = support::Guard::new(c.spawn().unwrap());
        let port = support::port_in_log(&mut g.0, &log, Duration::from_secs(60));
        Started { g, port, log }
    }

    /// The hold itself refused by the system, at each of its steps: the start says which, and
    /// stops, with nothing served half held.
    #[test]
    fn q1911_where_the_system_refuses_the_hold_itself_it_does_not_start() {
        let plain = app().plain.to_str().unwrap();
        let mut cases = vec![
            ("nnp", libc::SYS_prctl, Some(libc::PR_SET_NO_NEW_PRIVS as u32), "quillo: sandbox: no new privileges could not be set (Operation not permitted (os error 1)): so it does not start"),
            ("filter", libc::SYS_prctl, Some(libc::PR_SET_SECCOMP as u32), "quillo: sandbox: the seccomp filter was not taken (Operation not permitted (os error 1)): so it does not start"),
        ];
        // Landlock's own last step, where the kernel has Landlock.
        if kernel_abi().is_some() {
            cases.push(("rules", libc::SYS_landlock_restrict_self, None, "quillo: sandbox: Landlock: the rules were not put in force ("));
        }
        for (name, nr, arg0, says) in cases {
            let (mut c, log) = command(&format!("refused-{}", name), &["--sandbox", "--policy", plain], &[]);
            answering(&mut c, nr, arg0, libc::EPERM);
            let (code, said) = ended(c, &log);
            assert_eq!(code, Some(1), "{}: {}", name, said);
            assert!(said.contains(says) && said.contains("so it does not start"), "{}: {}", name, said);
            // No line says what holds, and no port was listened on.
            assert!(!said.contains("quillo: sandbox: Landlock ") && !said.contains("quillo: sandbox: seccomp") && support::port_said_in(&log).is_none(), "{}: {}", name, said);
        }
    }

    /// The Landlock calls refused to the process, or a kernel that has none or has it turned
    /// off: the start says which, goes on held by seccomp alone, and "strict" does not start.
    #[test]
    fn q1911_a_process_with_no_landlock_is_told_why_and_strict_does_not_start() {
        let a = app();
        let cases = [
            ("refused", libc::EPERM, "the Landlock calls are refused to this process: a seccomp filter of its container's or its unit's (systemd: `SystemCallFilter=@sandbox` allows them)"),
            ("off", libc::EOPNOTSUPP, "Landlock is in this kernel and not turned on: `landlock` is not in its `lsm=`"),
            ("none", libc::ENOSYS, "this kernel has no Landlock: Linux 5.13 has"),
        ];
        for (name, errno, why) in cases {
            let held = start_answering(&format!("no-landlock-{}", name), &["--sandbox", "--policy", a.plain.to_str().unwrap()], libc::SYS_landlock_create_ruleset, None, errno);
            let said = held.said();
            assert_eq!(held.line(), "quillo: sandbox: seccomp (37 calls refused, no program run), no new privileges", "{}: {}", name, said);
            assert_eq!(not_held(&said), Some(format!("files and TCP ports ({})", why).as_str()), "{}: {}", name, said);
            // Files are not held; the shell still is, by seccomp.
            assert!(held.get("/plugin/read?p=/etc/passwd").starts_with("read "), "{}", name);
            assert_eq!(held.get("/plugin/run?c=echo%20shell"), "refused: Operation not permitted (os error 1)", "{}", name);
            drop(held);
            let (mut c, log) = command(&format!("no-landlock-strict-{}", name), &["--policy", a.strict.to_str().unwrap()], &[]);
            answering(&mut c, libc::SYS_landlock_create_ruleset, None, errno);
            let (code, said) = ended(c, &log);
            assert_eq!(code, Some(2), "{}: {}", name, said);
            assert_eq!(not_held(&said), Some(format!("files and TCP ports ({})", why).as_str()), "{}: {}", name, said);
            assert!(said.contains("(run.sandbox = \"strict\") asks for all of it: so it does not start"), "{}: {}", name, said);
        }
    }

    /// Where the system gives no memfd a library can be mapped from (`vm.memfd_noexec`), a held
    /// plugin's private copy is a file in the start's own temporary folder, the only one the
    /// rules let it write: it loads, and is held as any.
    #[test]
    fn q1911_with_no_memfd_a_held_plugin_loads_from_the_starts_own_temporary_folder() {
        if kernel_abi().is_none() {
            return;
        }
        let plain = app().plain.to_str().unwrap();
        let maps = |s: &Started| std::fs::read_to_string(format!("/proc/{}/maps", s.g.0.id())).unwrap();
        // As a start has it: the library is mapped from a memfd.
        let usual = start("memfd", &["--sandbox", "--policy", plain], &[]);
        assert_eq!(usual.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
        assert!(maps(&usual).contains("memfd:quillo-"), "{}", maps(&usual));
        drop(usual);
        let held = start_answering("no-memfd", &["--sandbox", "--policy", plain], libc::SYS_memfd_create, None, libc::EACCES);
        assert_eq!(held.get("/"), "hello", "{}", held.said());
        assert_eq!(held.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)", "{}", held.said());
        assert_eq!(held.get("/plugin/run?c=echo%20shell"), "refused: Operation not permitted (os error 1)");
        let mapped = maps(&held);
        assert!(!mapped.contains("memfd:quillo-") && mapped.contains("/quillo-sbx-"), "{}", mapped);
    }

    /// No temporary folder to make the start's own in: said, and not started.
    #[test]
    fn q1911_without_a_temporary_folder_of_its_own_it_does_not_start() {
        let nowhere = support::temp_dir("f119-sandbox-notemp").join("nowhere");
        let (c, log) = command("no-temp", &["--sandbox", "--policy", app().plain.to_str().unwrap()], &[("TMPDIR", nowhere.to_str().unwrap())]);
        let (code, said) = ended(c, &log);
        assert_eq!(code, Some(1), "{}", said);
        assert!(said.contains(&format!("quillo: sandbox: cannot use the temporary folder {}: ", nowhere.display())) && said.contains(": so it does not start"), "{}", said);
        assert!(!nowhere.exists(), "the folder was made");
    }

    /// A confirmed path that is not there at the start: the start names the one no rule reaches,
    /// and not the one a rule does (a file read in the program's own folder).
    #[test]
    fn q1911_the_start_names_what_is_not_there_and_no_rule_reaches() {
        if kernel_abi().is_none() {
            return;
        }
        let d = folder("later", "route GET / = \"hello\"\nroute GET /in = read_file(\"later.txt\") ?? \"no file\"\nroute writes GET /made = write_file(\"made/log.txt\", \"a line\")\n", Some("[effects]\nallow = [\"fs\"]\n"));
        let d = d.canonicalize().unwrap();
        confirm(&d);
        let log = d.join("log");
        let mut c = quillo_command(&d, &["run", "main.qwe", "--sandbox", "--port", "0"]);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&log).unwrap());
        let mut g = support::Guard::new(c.spawn().unwrap());
        let port = support::port_in_log(&mut g.0, &log, Duration::from_secs(60));
        let said = std::fs::read_to_string(&log).unwrap();
        assert!(said.contains(&format!("quillo: sandbox: not there at the start, so not reached later: {}\n", d.join("made/log.txt").display())), "{}", said);
        assert!(!said.contains("later.txt"), "{}", said);
        // A policy names the effects: the note for a start with none is not said.
        assert!(!said.contains("no policy says which effects are allowed"), "{}", said);
        assert_eq!(support::send(port, "GET", "/in", &[], "").body, "no file");
        // Made now: the file in the program's folder is read, the folder is not written.
        std::fs::write(d.join("later.txt"), "now here").unwrap();
        std::fs::create_dir(d.join("made")).unwrap();
        assert_eq!(support::send(port, "GET", "/in", &[], "").body, "now here");
        let made = support::send(port, "GET", "/made", &[], "");
        let said = std::fs::read_to_string(&log).unwrap();
        assert_eq!(made.status, 500, "{}", said);
        assert!(!d.join("made/log.txt").exists());
        assert!(said.contains("permission denied (--sandbox holds this start to the policy and quillo.confirmed"), "{}", said);
    }

    #[test]
    fn q1911_the_start_has_a_temporary_folder_of_its_own_and_the_next_start_removes_it() {
        if kernel_abi().is_none() {
            return;
        }
        let tmp = support::temp_dir("f119-sandbox-tmp").canonicalize().unwrap();
        std::fs::write(tmp.join("secret"), "another process's").unwrap();
        let env = [("TMPDIR", tmp.to_str().unwrap())];
        let layer = app().plain.to_str().unwrap();
        let own = |pid: u32| -> Vec<PathBuf> { std::fs::read_dir(&tmp).unwrap().flatten().map(|e| e.path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(&format!("quillo-sbx-{}-", pid))).collect() };
        let first = start("tmp-1", &["--sandbox", "--policy", layer], &env);
        let pid = first.g.0.id();
        // Its folder: this user's alone. What else is in the temporary folder is not read.
        let folders = own(pid);
        assert_eq!(folders.len(), 1, "{:?}", folders);
        assert_eq!(std::os::unix::fs::MetadataExt::mode(&std::fs::metadata(&folders[0]).unwrap()) & 0o777, 0o700);
        assert_eq!(first.get(&format!("/plugin/read?p={}", tmp.join("secret").display())), "refused: Permission denied (os error 13)");
        // The plugin was loaded from its private copy there, and the program's database sorts.
        assert_eq!(first.get("/hit"), "1");
        drop(first);
        // Ended: its folder is still there (a held start may not remove it), until the next start.
        assert_eq!(own(pid).len(), 1);
        let second = start("tmp-2", &["--sandbox", "--policy", layer], &env);
        assert_eq!(second.get("/"), "hello");
        assert!(own(pid).is_empty(), "{:?}", own(pid));
        assert_eq!(own(second.g.0.id()).len(), 1);
        // Without the sandbox the file is read: the refusal above was the sandbox's.
        let open = start("tmp-open", &["--policy", layer], &env);
        assert!(open.get(&format!("/plugin/read?p={}", tmp.join("secret").display())).starts_with("read "));
    }

    #[test]
    fn q1911_a_folder_put_in_place_of_a_confirmed_one_after_the_start_is_not_written_and_the_log_names_the_sandbox() {
        if kernel_abi().is_none() {
            return;
        }
        let a = app();
        let held = start("replaced", &["--sandbox", "--policy", a.plain.to_str().unwrap()], &[]);
        // `out/log.txt` is confirmed to be written, and `out/` was there at the start.
        assert_eq!(support::send(held.port, "GET", "/log", &[], "").status, 204, "{}", held.said());
        assert_eq!(std::fs::read_to_string(a.dir.join("out/log.txt")).unwrap(), "a line");
        // Another folder under its name: the kernel's rule was for the one that was there.
        std::fs::rename(a.dir.join("out"), a.dir.join("out-was")).unwrap();
        std::fs::create_dir(a.dir.join("out")).unwrap();
        let after = support::send(held.port, "GET", "/log", &[], "");
        let said = held.said();
        std::fs::remove_dir_all(a.dir.join("out")).unwrap();
        std::fs::rename(a.dir.join("out-was"), a.dir.join("out")).unwrap();
        assert_eq!(after.status, 500, "{}", said);
        assert!(!after.body.contains("sandbox"), "a visitor is told of the sandbox: {}", after.body);
        assert!(said.contains("permission denied (--sandbox holds this start to the policy and quillo.confirmed"), "{}", said);
    }

    #[test]
    fn q1911_a_script_and_a_unix_socket_are_held_as_a_server_on_a_port_is() {
        if kernel_abi().is_none() {
            return;
        }
        // A script: it runs to its end under the rules, and reads what it was confirmed for.
        let d = folder("script", "print(read_file(\"notes.txt\") ?? \"none\")\n", None);
        std::fs::write(d.join("notes.txt"), "its notes").unwrap();
        confirm_yes(&d);
        let (code, said) = quillo(&d, &["run", "main.qwe", "--sandbox"]);
        assert_eq!(code, Some(0), "{}", said);
        assert!(said.contains("quillo: sandbox: Landlock") && said.starts_with("its notes\n"), "{}", said);
        // No policy: every effect is allowed, and `run` and `net` are then what the program's
        // Rust files say, which the start says (it has none: neither); with a policy, it does not
        // (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14: before, such a start let
        // programs run and any port be connected to, and this line pinned that; branch feedback119-ports).
        let open = "quillo: sandbox: no policy says which effects are allowed, so `run` and `net` are what the program's Rust files say: no program is started; only the ports named are connected to (`[effects] allow = [...]` in quillo.policy says it for the start)";
        assert!(said.contains(open) && said.contains("no program run") && !said.contains("any port"), "{}", said);
        std::fs::write(d.join("quillo.policy"), "[effects]\nallow = [\"fs\"]\n").unwrap();
        let (code, said) = quillo(&d, &["run", "main.qwe", "--sandbox"]);
        assert_eq!(code, Some(0), "{}", said);
        assert!(!said.contains("no policy says") && said.contains("no program run") && said.starts_with("its notes\n"), "{}", said);
        // A Unix socket, in a folder of its own.
        let a = app();
        let sock = support::temp_dir("f119-sandbox-sock").canonicalize().unwrap().join("app.sock");
        let log = support::temp_dir("f119-sandbox-log-sock").join("log");
        let mut c = quillo_command(&a.dir, &["run", "main.qwe", "--sandbox", "--policy", a.plain.to_str().unwrap(), "--listen", &format!("unix:{}", sock.display()), "--trust-proxy", "127.0.0.1"]);
        c.env("QUILLO_BUILT_RECORD_DIR", &a.record).stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&log).unwrap());
        let mut g = support::Guard::new(c.spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(60);
        let ask = |path: &str| -> Option<String> {
            use std::io::{Read, Write};
            let mut s = std::os::unix::net::UnixStream::connect(&sock).ok()?;
            write!(s, "GET {} HTTP/1.1\r\nHost: app\r\nConnection: close\r\n\r\n", path).ok()?;
            let mut all = String::new();
            s.read_to_string(&mut all).ok()?;
            all.split_once("\r\n\r\n").map(|(_, body)| body.to_string())
        };
        let hello = loop {
            if let Some(b) = ask("/") {
                break b;
            }
            assert!(g.0.try_wait().unwrap().is_none() && Instant::now() < deadline, "{}", std::fs::read_to_string(&log).unwrap());
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(hello, "hello");
        assert_eq!(ask("/plugin/read?p=/etc/passwd").as_deref(), Some("refused: Permission denied (os error 13)"));
        assert_eq!(ask("/hit").as_deref(), Some("1"));
        let said = std::fs::read_to_string(&log).unwrap();
        // No port is bound; none is connected to but the web's and the resolver's.
        if kernel_abi() >= Some(4) {
            assert!(said.contains("; TCP: bind none, connect 53, 80, 443), seccomp"), "{}", said);
        }
    }

    /// A server on this machine that answers each request with `reached`, until the tests end:
    /// its port.
    fn reached_server() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut s in l.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nreached");
            }
        });
        port
    }

    /// A program with no policy: the leaking Rust file with `effects` as its line, and one call
    /// of its own to a port that is not the web's. Confirmed and built here.
    struct Bare {
        dir: PathBuf,
        record: PathBuf,
        /// The port its `/call` reaches, where `reached_server` answers.
        reached: u16,
    }

    fn bare(name: &str, effects: &str) -> Bare {
        let dir = support::temp_dir(&format!("f119-sandbox-bare-{}", name)).canonicalize().unwrap();
        let record = support::temp_dir(&format!("f119-sandbox-bare-record-{}", name)).canonicalize().unwrap();
        let reached = reached_server();
        let program = format!(
            "use \"leak.qwer\"\n\nroute GET / = \"hello\"\nroute GET /call = http.get(\"http://127.0.0.1:{}/x\", {{}}, {{ public_only: false }}).body ?? \"no answer\"\nroute GET /plugin/read = read_any(request.query.p)\nroute GET /plugin/run = run_any(request.query.c)\nroute GET /plugin/connect = connect_any(request.query.a)\n",
            reached
        );
        std::fs::write(dir.join("main.qwe"), program).unwrap();
        std::fs::write(dir.join("leak.qwer"), LEAK.replace("//! effects: none", &format!("//! effects: {}", effects))).unwrap();
        for args in [&["confirm", "main.qwe", "--yes"][..], &["build", "main.qwe"][..]] {
            let out = quillo_command(&dir, args).env("QUILLO_BUILT_RECORD_DIR", &record).stdin(Stdio::null()).output().unwrap();
            assert!(out.status.success(), "quillo {:?}: {}{}", args, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        Bare { dir, record, reached }
    }

    impl Bare {
        /// Started under `--sandbox`, with no policy from anywhere.
        fn start(&self, name: &str) -> Started {
            let log = support::temp_dir(&format!("f119-sandbox-log-{}", name)).join("log");
            let mut c = quillo_command(&self.dir, &["run", "main.qwe", "--port", "0", "--workers", "4", "--sandbox"]);
            c.env("QUILLO_BUILT_RECORD_DIR", &self.record).stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&log).unwrap());
            let mut g = support::Guard::new(c.spawn().unwrap());
            let port = support::port_in_log(&mut g.0, &log, Duration::from_secs(60));
            Started { g, port, log }
        }
    }

    /// The ports a start says it connects to, as its line writes them.
    fn ports_said(ports: &[u16]) -> String {
        let mut all = ports.to_vec();
        all.sort_unstable();
        all.dedup();
        all.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ")
    }

    /// (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports.)
    /// With no policy every effect is allowed: a program is started, and any port connected to,
    /// only where a Rust file of the program says `run` or `net`.
    #[test]
    fn q1911_with_no_policy_run_and_net_are_what_the_programs_rust_files_say() {
        let Some(abi) = kernel_abi() else { return };
        let dead = dead_port();
        let note = |run: &str, net: &str| format!("quillo: sandbox: no policy says which effects are allowed, so `run` and `net` are what the program's Rust files say: {}; {} (`[effects] allow = [...]` in quillo.policy says it for the start)\n", run, net);
        // One that says `effects: none`, and does both: neither.
        let none = bare("none", "none");
        let held = none.start("bare-none");
        assert_eq!(held.get("/"), "hello");
        assert_eq!(held.get("/plugin/run?c=echo%20shell"), "refused: Operation not permitted (os error 1)");
        let connect = held.get(&format!("/plugin/connect?a=127.0.0.1:{}", dead.port));
        if abi >= 4 {
            assert_eq!(connect, "refused: Permission denied (os error 13)");
            assert!(held.line().contains(&format!("; TCP: bind {}, connect {})", held.port, ports_said(&[53, 80, 443, none.reached, held.port]))), "{}", held.line());
        } else {
            assert!(connect.contains("Connection refused"), "{}", connect);
        }
        assert!(held.line().ends_with("seccomp (37 calls refused, no program run), no new privileges"), "{}", held.line());
        assert_eq!(held.said().matches(&note("no program is started", "only the ports named are connected to")).count(), 1, "{}", held.said());
        drop(held);
        // One that says `run` and `net`: both, and files are held as before.
        let both = bare("both", "fs, run, net");
        let held = both.start("bare-both");
        assert_eq!(held.get("/plugin/run?c=echo%20shell"), "ran: shell");
        assert!(held.get(&format!("/plugin/connect?a=127.0.0.1:{}", dead.port)).contains("Connection refused"), "{}", held.said());
        assert_eq!(held.get("/plugin/read?p=/etc/passwd"), "refused: Permission denied (os error 13)");
        if abi >= 4 {
            assert!(held.line().contains(&format!("; TCP: bind {}, connect any port (a Rust file says `net`))", held.port)), "{}", held.line());
        }
        assert!(held.line().ends_with("seccomp (35 calls refused, programs run as a Rust file says `run`), no new privileges"), "{}", held.line());
        assert_eq!(held.said().matches(&note("a program is started, as one says `run`", "any port is connected to, as one says `net`")).count(), 1, "{}", held.said());
    }

    /// (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports.)
    /// A port `quillo.confirmed` names with a host is in the kernel's rules: the program's own
    /// call reaches it, and a port nothing names stays refused.
    #[test]
    fn q1911_a_port_confirmed_with_its_host_is_connected_to_under_the_sandbox() {
        let Some(abi) = kernel_abi() else { return };
        let b = bare("port", "none");
        let confirmed = std::fs::read_to_string(b.dir.join("quillo.confirmed")).unwrap();
        assert!(confirmed.contains(&format!("http = [\"127.0.0.1:{}\"]", b.reached)), "{}", confirmed);
        let held = b.start("bare-port");
        // Quillo's own client, held by the list and let through by the kernel.
        assert_eq!(held.get("/call"), "reached", "{}", held.said());
        // The kernel's rule is the process's: the Rust file connects to that port too, and to no other.
        assert_eq!(held.get(&format!("/plugin/connect?a=127.0.0.1:{}", b.reached)), "connected");
        let dead = dead_port();
        let connect = held.get(&format!("/plugin/connect?a=127.0.0.1:{}", dead.port));
        if abi >= 4 {
            assert_eq!(connect, "refused: Permission denied (os error 13)");
            assert!(held.line().contains(&format!("; TCP: bind {}, connect {})", held.port, ports_said(&[53, 80, 443, b.reached, held.port]))), "{}", held.line());
        } else {
            assert!(connect.contains("Connection refused"), "{}", connect);
        }
        // The port taken out of the list by hand: it does not start, as with anything left out.
        std::fs::write(b.dir.join("quillo.confirmed"), confirmed.replace(&format!("127.0.0.1:{}", b.reached), "127.0.0.1")).unwrap();
        let out = quillo_command(&b.dir, &["run", "main.qwe", "--port", "0", "--sandbox"]).env("QUILLO_BUILT_RECORD_DIR", &b.record).stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(2), "{}", said);
        assert!(said.contains("quillo: --sandbox asks for a complete quillo.confirmed, and quillo.confirmed leaves 1 thing out: so it does not start (`quillo confirm` writes it)"), "{}", said);
    }

    /// `quillo confirm --yes`, where a terminal is not there to ask.
    fn confirm_yes(d: &Path) {
        let (code, said) = quillo(d, &["confirm", "main.qwe", "--yes"]);
        assert_eq!(code, Some(0), "{}", said);
    }
}
