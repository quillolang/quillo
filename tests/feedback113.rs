//! FEEDBACK113.md: `quillo check` and a page state read where no page is made. A page state
//! (`state cart = []` at the top) is one visitor's page's: a `server fn` reading one was an error
//! of `quillo check`'s, but what the top level does as the program loads, what `every`,
//! `schedule`, `ready`, `udp.listen` and `channel.on` (`join`, `leave`) run, and a tool (`fn mcp`)
//! an AI client calls, read one, or showed a component that does, with nothing said until it ran
//! and failed (Q-1790, Q-1791). A component's own functions (its handlers) run in the browser, so a
//! tick or a `server fn` showing a component whose button alone sets one is not (Q-1792). Branch
//! feedback113.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> (PathBuf, Gone) {
    let d = std::env::temp_dir().join(format!("quillo-feedback113-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    (d.clone(), Gone(d))
}

/// What `quillo check` says of `main.qwe` in `d`: "line: error: message", errors only.
fn errors_in(d: &Path) -> Vec<String> {
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), HashMap::new(), quillo::check::Options::default());
    a.diagnostics.iter().filter(|x| x.severity == quillo::check::Severity::Error).map(|x| format!("{}: {}", x.line, x.message)).collect()
}

/// `src` as main.qwe (and `files` beside it), checked: its errors.
fn errors(name: &str, src: &str, files: &[(&str, &str)]) -> Vec<String> {
    let (d, _gone) = dir(name);
    std::fs::write(d.join("main.qwe"), src).unwrap();
    for (f, s) in files {
        let p = d.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }
    errors_in(&d)
}

const STATE: &str = "state cart = []\n";
const ROUTE: &str = "route GET / = <html><body>{len(cart)}</body></html>\n";
const KEEP: &str = ": keep what it needs in a `let` or the database";
const CHANNEL: &str = ": have the page send what it needs, or keep it in a `let` or the database";
const TOP: &str = " as the program loads: read it in a route, a component or another page state's initializer";

fn program(body: &str) -> String {
    format!("{}component Badge() {{\n    <span>{{len(cart)}}</span>\n}}\nfn reads() -> int = len(cart)\nfn sets() {{ cart = [] }}\n{}{}", STATE, body, ROUTE)
}

// The program's first lines: state (1), Badge (2-4), reads (5), sets (6); the body from line 7.

#[test]
fn the_top_level_reading_one_is_an_error() {
    let said = errors("top", &program("let n = len(cart)\nlet m = reads()\nlet h = str(<Badge/>)\ncart = [1]\n"), &[]);
    assert_eq!(
        said,
        vec![
            format!("7: `cart` is the page's state, and the top level runs for no page{}", TOP),
            format!("8: `cart` is the page's state, and the top level runs for no page (it reads it through `reads`){}", TOP),
            format!("9: `cart` is the page's state, and the top level runs for no page (it reads it through `Badge`){}", TOP),
            format!("10: `cart` is the page's state, and the top level runs for no page{}", TOP),
        ]
    );
}

#[test]
fn what_runs_on_a_clock_or_a_message_reading_one_is_an_error() {
    let body = "every(1000, () => { print(len(cart)) })\n\
                every(1000, () => { print(str(<Badge/>)) })\n\
                every(1000, sets)\n\
                every(1000, reads)\n\
                schedule(\"5m\", () => { print(reads()) })\n\
                ready(\"cart\", () => len(cart) == 0)\n\
                udp.listen(18799, (p) => { print(reads()) })\n\
                channel.on(\"room\", (msg, peer) => { print(cart) }, { join: (peer) => len(cart) == 0, leave: (peer) => { cart = [] } })\n";
    let said = errors("later", &program(body), &[]);
    assert_eq!(
        said,
        vec![
            format!("7: `cart` is the page's state, and `every`'s function runs for no page{}", KEEP),
            format!("8: `cart` is the page's state, and `every`'s function runs for no page (it reads it through `Badge`){}", KEEP),
            // One of the program's that reads or sets it itself is named, and nothing else.
            format!("9: `cart` is the page's state, and `every`'s function `sets` runs for no page{}", KEEP),
            format!("10: `cart` is the page's state, and `every`'s function `reads` runs for no page{}", KEEP),
            format!("11: `cart` is the page's state, and `schedule`'s job runs for no page (it reads it through `reads`){}", KEEP),
            format!("12: `cart` is the page's state, and `ready`'s check runs for no page{}", KEEP),
            format!("13: `cart` is the page's state, and `udp.listen`'s handler runs for no page (it reads it through `reads`){}", KEEP),
            format!("14: `cart` is the page's state, and `channel.on`'s handler runs for no page{}", CHANNEL),
            format!("14: `cart` is the page's state, and `channel.on`'s `join` runs for no page{}", CHANNEL),
            format!("14: `cart` is the page's state, and `channel.on`'s `leave` runs for no page{}", CHANNEL),
        ]
    );
}

#[test]
fn a_tool_reading_one_is_an_error() {
    let body = "fn mcp size() -> int {\n    return len(cart)\n}\nfn mcp total() -> int {\n    return reads() + 1\n}\nfn mcp echo(cart: list) -> int {\n    return len(cart)\n}\n";
    let said = errors("tool", &program(body), &[]);
    assert_eq!(
        said,
        vec![
            "7: `cart` is the page's state, and tool `size` (`fn mcp`) runs for no page when an AI client calls it: pass it as an argument".to_string(),
            "10: `cart` is the page's state, and tool `total` (`fn mcp`) runs for no page (it reads it through `reads`) when an AI client calls it: pass it as an argument".to_string(),
        ]
    );
    // A `server fn mcp` is said once, as a `server fn`.
    let said = errors("server-tool", &format!("{}server fn mcp size() -> int {{\n    return len(cart)\n}}\n{}", STATE, ROUTE), &[]);
    assert_eq!(said, vec!["3: `cart` is the page's state, and server fn `size` runs for no page: pass it as an argument".to_string()]);
}

#[test]
fn each_state_is_said_once_for_each_place_and_a_server_fn_once() {
    let src = format!(
        "{}state 장바구니 = [1]\nserver fn save() {{ cart = [] }}\nevery(1000, save)\nevery(1000, () => {{ print(len(cart) + len(cart) + len(장바구니)) }})\nlet n = len(cart) + len(장바구니) + len(cart)\n{}",
        STATE, ROUTE
    );
    let said = errors("once", &src, &[]);
    assert_eq!(
        said,
        vec![
            "3: `cart` is the page's state, and server fn `save` runs for no page: pass it as an argument".to_string(),
            format!("5: `cart` is the page's state, and `every`'s function runs for no page{}", KEEP),
            format!("5: `장바구니` is the page's state, and `every`'s function runs for no page{}", KEEP),
            format!("6: `cart` is the page's state, and the top level runs for no page{}", TOP),
            format!("6: `장바구니` is the page's state, and the top level runs for no page{}", TOP),
        ]
    );
}

#[test]
fn another_files_top_level_is_said_in_that_file() {
    let (d, _gone) = dir("files");
    std::fs::write(d.join("main.qwe"), format!("import lib/jobs.qwe use tick\n{}{}", STATE, ROUTE)).unwrap();
    std::fs::create_dir_all(d.join("lib")).unwrap();
    std::fs::write(d.join("lib/jobs.qwe"), "fn tick() { print(len(cart)) }\nevery(1000, tick)\n").unwrap();
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), HashMap::new(), quillo::check::Options::default());
    let said: Vec<String> = a.diagnostics.iter().filter(|x| x.severity == quillo::check::Severity::Error).map(|x| format!("{}:{}: {}", x.file.rsplit(['/', '\\']).next().unwrap_or_default(), x.line, x.message)).collect();
    assert_eq!(said, vec![format!("jobs.qwe:2: `cart` is the page's state, and `every`'s function `tick` runs for no page{}", KEEP)]);
}

/// Where there is a page, or where the name is not the page state's, nothing is said.
#[test]
fn what_runs_with_a_page_is_not_an_error() {
    let cases: &[(&str, &str)] = &[
        // A route, a component, another page state's initializer.
        ("route", "route GET /r { cart = [1]\n return `${len(cart)}` }\n"),
        ("component", "component Add() {\n    <button onclick={() => { cart = cart + [1] }}>{len(cart)}</button>\n}\nroute GET /a = <html><body><Add/></body></html>\n"),
        ("initializer", "state n = len(cart)\n"),
        // A component's `every` is the browser's.
        ("browser-every", "component Clock() {\n    state t = 0\n    every(1000, () => { t = len(cart) })\n    <span>{t}</span>\n}\nroute GET /c = <html><body><Clock/></body></html>\n"),
        // A lambda the top level keeps runs where it is called.
        ("kept", "let pick = () => cart\nroute GET /k = <html><body>{len(pick())}</body></html>\n"),
        // Names its own code binds.
        ("param", "every(1000, (cart) => { print(cart) })\n"),
        ("local", "every(1000, () => { let cart = [2]\n print(len(cart)) })\n"),
        ("field", "channel.on(\"room\", (msg, peer) => { print(msg.cart) })\n"),
        // Q-1792: what a component's button runs is the browser's.
        ("tick-shows", "component Clear() {\n    <button onclick={() => { cart = [] }}>clear</button>\n}\nfn tick() { print(str(<Clear/>)) }\nevery(1000, tick)\n"),
        ("server-fn-shows", "component Clear() {\n    <button onclick={() => { cart = [] }}>clear</button>\n}\nserver fn clear_html() { return str(<Clear/>) }\n"),
        ("mount", "component M() {\n    <i @mount={(el) => { print(len(cart)) }}></i>\n}\nfn tick() { print(str(<M/>)) }\nevery(1000, tick)\n"),
        ("own-every", "component T() {\n    state t = 0\n    every(1000, () => { t = len(cart) })\n    <i>{t}</i>\n}\nfn tick() { print(str(<T/>)) }\nevery(1000, tick)\n"),
        // A tool that reads none.
        ("tool", "fn mcp size(cart: list) -> int {\n    return len(cart)\n}\n"),
    ];
    for (name, body) in cases {
        let said = errors(name, &format!("{}{}{}", STATE, body, ROUTE), &[]);
        assert!(said.is_empty(), "{}: {:?}", name, said);
    }
    // A program with no page state, and one whose own `every` hides the builtin's.
    assert!(errors("none", "let cart = []\nevery(1000, () => { print(len(cart)) })\nroute GET / = \"hi\"\n", &[]).is_empty());
    let own = errors("own-every", &format!("{}fn every(ms: int, f: fn) {{ print(ms) }}\nevery(1000, () => {{ print(len(cart)) }})\n{}", STATE, ROUTE), &[]);
    assert!(own.iter().all(|l| !l.contains("page's state")), "{:?}", own);
}

/// 10 times the registrations take about 10 times as long, not 100: one walk of the top level,
/// and what each function reaches found once.
#[test]
fn many_registrations_are_checked_in_linear_time() {
    let make = |k: usize| {
        let mut s = String::from("state cart = []\nfn reads() -> int = len(cart)\n");
        for i in 0..k {
            s.push_str(&format!("every(1000, () => {{ print(reads() + {}) }})\n", i));
        }
        s.push_str(ROUTE);
        s
    };
    let (d, _gone) = dir("scale");
    let time = |k: usize| {
        std::fs::write(d.join("main.qwe"), make(k)).unwrap();
        let mut best = Duration::MAX;
        let mut n = 0;
        for _ in 0..3 {
            let t = Instant::now();
            n = errors_in(&d).len();
            best = best.min(t.elapsed());
        }
        (n, best)
    };
    let (small_n, small) = time(4_000);
    let (big_n, big) = time(40_000);
    assert_eq!((small_n, big_n), (4_000, 40_000));
    assert!(big < small * 40, "4,000: {:?}, 40,000: {:?}", small, big);
}

/// What a component runs as it is drawn is its, a function it maps with too: shown where no page
/// is, it is an error, under a tick and in a `server fn` alike (Q-1792 lets its handlers alone go).
#[test]
fn a_component_drawing_one_is_an_error_where_no_page_is() {
    let rows = "component Rows() {\n    <ul>{map([1, 2], (x) => <li>{x + len(cart)}</li>)}</ul>\n}\n";
    let said = errors("draws", &format!("{}{}fn tick() {{ print(str(<Rows/>)) }}\nevery(1000, tick)\nserver fn rows() {{ return str(<Rows/>) }}\n{}", STATE, rows, ROUTE), &[]);
    assert_eq!(
        said,
        vec![
            format!("6: `cart` is the page's state, and `every`'s function `tick` runs for no page (it reads it through `Rows`){}", KEEP),
            "7: `cart` is the page's state, and server fn `rows` runs for no page (it reads it through `Rows`): pass it as an argument".to_string(),
        ]
    );
    // And running it fails as said.
    let (d, _gone) = dir("run-draws");
    std::fs::write(d.join("main.qwe"), format!("{}{}fn tick() {{ print(str(<Rows/>)) }}\nevery(50, tick)\n{}", STATE, rows, ROUTE)).unwrap();
    let (status, log) = run_unchecked(&d, 1, |_| {});
    assert_eq!(status, None, "{}", log);
    assert!(log.contains("every(50, tick) (") && log.contains(&format!("main.qwe:3: {}", RUNTIME)), "{}", log);
}

// ---- What running them does: each error is what `quillo run --no-check` meets ----------------

/// `quillo run --no-check` on `d`'s main.qwe, `--port 0`, `then` given its port, `secs` more:
/// its exit status (None while it ran on) and its log; what it printed is in `d/out`.
fn run_unchecked(d: &Path, secs: u64, then: impl FnOnce(u16)) -> (Option<std::process::ExitStatus>, String) {
    let log = std::fs::File::create(d.join("log")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--no-check", "--no-wt", "--port", "0"])
        .arg(d.join("main.qwe"))
        .env("QUILLO_SECRET", "a test secret for the tests of feedback113")
        .stdin(Stdio::null())
        .stdout(Stdio::from(std::fs::File::create(d.join("out")).unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .expect("start quillo");
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut port = None;
    let mut status = None;
    while port.is_none() && status.is_none() && Instant::now() < deadline {
        let text = std::fs::read_to_string(d.join("log")).unwrap_or_default();
        port = text.lines().find_map(|l| l.split_once(" listening on ")?.1.split_whitespace().next()?.rsplit(':').next()?.parse::<u16>().ok());
        status = child.try_wait().unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Some(p) = port {
        then(p);
        std::thread::sleep(Duration::from_secs(secs));
    }
    let status = status.or_else(|| child.try_wait().unwrap());
    let _ = child.kill();
    let _ = child.wait();
    (status, std::fs::read_to_string(d.join("log")).unwrap_or_default())
}

fn get(port: u16, path: &str) -> (u16, String) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    write!(s, "GET {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n", path).unwrap();
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, text.split_once("\r\n\r\n").map_or(String::new(), |(_, b)| b.to_string()))
}

const RUNTIME: &str = "`cart` is the page's state, and this runs for no page";

#[test]
fn the_top_level_reading_one_stops_the_program() {
    let (d, _gone) = dir("run-top");
    std::fs::write(d.join("main.qwe"), program("let m = reads()\n")).unwrap();
    assert!(!errors_in(&d).is_empty());
    let (status, log) = run_unchecked(&d, 0, |_| {});
    assert!(status.is_some_and(|s| !s.success()), "{:?}: {}", status, log);
    assert!(log.contains(RUNTIME), "{}", log);
}

#[test]
fn a_tick_and_a_ready_check_reading_one_fail_as_said() {
    let (d, _gone) = dir("run-later");
    std::fs::write(d.join("main.qwe"), program("fn tick() { print(str(<Badge/>)) }\nevery(50, tick)\nready(\"cart\", () => len(cart) == 0)\n")).unwrap();
    let said = errors_in(&d);
    assert_eq!(said.len(), 2, "{:?}", said);
    let mut ready = (0, String::new());
    let (status, log) = run_unchecked(&d, 1, |p| ready = get(p, "/_quillo/ready"));
    assert_eq!(status, None, "{}", log);
    assert!(log.contains("every(50, tick) (") && log.contains(&format!("main.qwe:3: {}", RUNTIME)), "{}", log);
    assert_eq!(ready.0, 503, "{:?}", ready);
}

/// Q-1792: what check lets by runs: a tick and a `server fn` showing a component whose button
/// alone sets the page state.
#[test]
fn a_component_whose_button_sets_one_renders_for_no_page() {
    let (d, _gone) = dir("run-shows");
    let src = format!(
        "{}component Clear() {{\n    <button onclick={{() => {{ cart = [] }}}}>clear</button>\n}}\nfn tick() {{ print(str(<Clear/>)) }}\nevery(50, tick)\nserver fn clear_html() {{ return str(<Clear/>) }}\nroute GET /h = clear_html()\n{}",
        STATE, ROUTE
    );
    std::fs::write(d.join("main.qwe"), src).unwrap();
    assert!(errors_in(&d).is_empty());
    let mut page = (0, String::new());
    let (status, log) = run_unchecked(&d, 1, |p| page = get(p, "/h"));
    assert_eq!(status, None, "{}", log);
    assert!(!log.contains("error"), "{}", log);
    let out = std::fs::read_to_string(d.join("out")).unwrap();
    assert!(out.contains("<button>clear</button>"), "{}", out);
    assert_eq!(page.0, 200, "{:?}", page);
    assert!(page.1.contains("<button>clear</button>"), "{:?}", page);
}

/// The walk of a component's drawing goes into the functions it maps with, each inside the last:
/// as deep as the parser takes, on a thread with less stack than a request's, it is said, not a
/// crash (AGENTS.md: a new recursive walk guards its stack; run in a debug build too).
#[test]
fn a_component_drawing_as_deep_as_allowed_is_checked_on_a_small_stack() {
    let t = std::thread::Builder::new()
        .stack_size(512 << 10)
        .spawn(|| {
            let mut said_at = 0;
            for n in (1..=256).rev() {
                let open: String = (0..n).map(|i| format!("map([1], (a{}) => ", i)).collect();
                let src = format!(
                    "state cart = []\ncomponent Deep() {{\n    <ul>{{{}len(cart){}}}</ul>\n}}\nfn tick() {{ print(str(<Deep/>)) }}\nevery(1000, tick)\nroute GET / = <html><body>{{len(cart)}}</body></html>\n",
                    open,
                    ")".repeat(n)
                );
                let a = quillo::check::check_source(&src, "deep.qwe", Path::new("."));
                if a.diagnostics.iter().any(|d| d.message.contains("too deeply")) {
                    continue;
                }
                assert!(a.diagnostics.iter().any(|d| d.message.contains("`every`'s function `tick` runs for no page (it reads it through `Deep`)")), "{}: {:?}", n, a.diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>());
                said_at = n;
                break;
            }
            assert!(said_at >= 60, "refused from {} deep", said_at + 1);
        })
        .unwrap();
    t.join().unwrap();
}
