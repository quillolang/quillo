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

/// Two routes' query patterns are compared piece by piece: nested deep, lists and records, on a
/// thread with less stack than a request's, the same pattern is said to cover and one that differs
/// at its deepest piece is not, with no crash (FEEDBACK113.md, Q-1796; branch feedback113;
/// AGENTS.md: a new recursive walk guards its stack; run in a debug build too). Lists go to the
/// parser's limit; records from 200, as a debug build's parser overflows this stack on records
/// nested about 250 deep before the check is reached (Q-1793; a release build parses them).
#[test]
fn query_patterns_as_deep_as_allowed_are_compared_on_a_small_stack() {
    let t = std::thread::Builder::new()
        .stack_size(512 << 10)
        .spawn(|| {
            for (open, close, from) in [("[", "]", 256), ("{ a: ", " }", 200)] {
                let mut said_at = 0;
                for n in (1..=from).rev() {
                    let pat = |inner: &str| format!("{}{}{}", open.repeat(n), inner, close.repeat(n));
                    let same = format!("route GET /d ? {{ q: {} }} = \"one\"\nroute GET /d ? {{ q: {} }} = \"two\"\n", pat("x"), pat("x"));
                    let a = quillo::check::check_source(&same, "deep.qwe", Path::new("."));
                    if a.diagnostics.iter().any(|d| d.message.contains("too deeply")) {
                        continue;
                    }
                    let msgs: Vec<&String> = a.diagnostics.iter().map(|d| &d.message).collect();
                    assert!(msgs.iter().any(|m| m.contains("this route is never reached")), "{} {}: {:?}", open, n, msgs);
                    let apart = format!("route GET /d ? {{ q: {} }} = \"one\"\nroute GET /d ? {{ q: {} }} = \"two\"\n", pat("x"), pat("1"));
                    let b = quillo::check::check_source(&apart, "deep.qwe", Path::new("."));
                    assert!(b.diagnostics.is_empty(), "{} {}: {:?}", open, n, b.diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>());
                    said_at = n;
                    break;
                }
                assert!(said_at >= 60, "{} refused from {} deep", open, said_at + 1);
            }
        })
        .unwrap();
    t.join().unwrap();
}

// ---- Q-1794..Q-1796: addresses no route answers, and routes never reached, by typos and types ----

/// What `quillo check` warns of `src` (main.qwe in a folder of its own): "line: message".
fn warnings(name: &str, src: &str) -> Vec<String> {
    let (d, _gone) = dir(name);
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), HashMap::new(), quillo::check::Options::default());
    a.diagnostics.iter().filter(|x| x.severity == quillo::check::Severity::Warning).map(|x| format!("{}: {}", x.line, x.message)).collect()
}

const SITE: &str = "route GET /about = \"about\"\nroute GET /users/:id(int) = `user ${id}`\nroute POST /save = \"saved\"\nroute GET /search ?{ page: int } = `page ${page}`\nroute GET /logo.png = \"png\"\nroute GET /b ?{ page: int = 1 } = `b ${page}`\nroute GET /c ?{ page: int | null } = `c ${page}`\nroute GET /d ?{ on: bool } = `d ${on}`\nroute GET /e ?{ tag: [str] } = `e ${len(tag)}`\nroute GET /g ?{ when: date } = `g ${when}`\n";

/// The page of `links` (one per line, from line 2) and the routes of `SITE` after it.
fn page(links: &[&str]) -> String {
    format!("route GET / = <html><body>\n{}\n</body></html>\n{}", links.join("\n"), SITE)
}

const SAID: &[(&str, &str)] = &[
    ("<form method=\"post\" action=\"/sav\"><button>x</button></form>", "no route answers `/sav`, so this form ends at a 404 (did you mean `/save`?)"),
    ("<form method=\"POST\" action=\"/about\"><button>x</button></form>", "only `GET /about` answers `/about`, and this form sends POST, so it gets a 405"),
    ("<form action=\"/save\"><button>x</button></form>", "only `POST /save` answers `/save`, and this form sends GET, so it gets a 405"),
    ("<img alt=\"\" src=\"/logo.pnj\"/>", "no route answers `/logo.pnj`, so this `src` is a 404 (did you mean `/logo.png`?)"),
    ("<script src=\"/app.js\"></script>", "no route answers `/app.js`, so this `src` is a 404"),
    ("<a href={\"/users/\" + \"ann\"}>x</a>", "no route answers `/users/ann`, so this link is a 404 (did you mean `/users/:id(int)`?)"),
    ("<a href=\"/search\">x</a>", "`GET /search` needs `page` (int), and this link has none, so it gets a 400"),
    ("<a href=\"/search?page=abc\">x</a>", "`GET /search` takes `page` as int, and this link gives `page=abc`, so it gets a 400"),
    ("<a href=\"/search?page=05#top\">x</a>", "`GET /search` takes `page` as int, and this link gives `page=05`, so it gets a 400"),
    ("<a href=\"/search?page=\">x</a>", "`GET /search` takes `page` as int, and this link gives `page` no value, so it gets a 400"),
    ("<a href=\"/b?page=x\">x</a>", "`GET /b` takes `page` as int, and this link gives `page=x`, so it gets a 400"),
    ("<a href=\"/c?page=x\">x</a>", "`GET /c` takes `page` as int, and this link gives `page=x`, so it gets a 400"),
    ("<a href=\"/d?on=maybe\">x</a>", "`GET /d` takes `on` as bool, and this link gives `on=maybe`, so it gets a 400"),
    ("<a href=\"/d?on=\">x</a>", "`GET /d` takes `on` as bool, and this link gives `on` no value, so it gets a 400"),
    ("<a href=\"/g?when=2026-13-01\">x</a>", "`GET /g` takes `when` as date, and this link gives `when=2026-13-01`, so it gets a 400"),
];

/// Where the server answers, or where what it answers cannot be told from what is written.
const QUIET: &[&str] = &[
    "<form method=\"post\" action=\"/save\"><button>x</button></form>",
    "<form action=\"/search\"><input name=\"page\"/></form>",
    "<form method=\"dialog\" action=\"/nowhere\"><button>x</button></form>",
    "<form method={\"po\" + \"st\"} action=\"/nowhere\"><button>x</button></form>",
    "<form><button>x</button></form>",
    "<form method=\"post\" action=\"/nowhere\" @submit={(e) => { e.preventDefault() }}><button>x</button></form>",
    "<form action=\"/nowhere\" onsubmit=\"return false\"><button>x</button></form>",
    "<form action=\"/save\" {...{ method: \"post\" }}><button>x</button></form>",
    "<form action=\"/save\"><p><button formmethod=\"post\">x</button></p></form>",
    "<form action=\"/nowhere\"><input type=\"submit\" formaction=\"/save\" formmethod=\"post\"/></form>",
    "<img alt=\"\" src=\"/logo.png\"/>",
    "<img alt=\"\" src=\"https://example.com/x.png\"/>",
    "<img alt=\"\" src=\"//cdn.example.com/x.png\"/>",
    "<img alt=\"\" src=\"data:image/png;base64,AA==\"/>",
    "<div src=\"/nowhere\"></div>",
    "<a href={\"/users/\" + \"12\"}>x</a>",
    "<a href={\"/users/\" + \"1\" + \"2\"}>x</a>",
    "<a href={\"/users/\" + str(3)}>x</a>",
    "<a href=\"/search?page=2\">x</a>",
    "<a href=\"/search?page=%32\">x</a>",
    "<a href=\"/search?page=2&extra=1\">x</a>",
    "<a href=\"/search?page=1&page=x\">x</a>",
    "<a href={`/search?page=${1 + 1}`}>x</a>",
    "<a href=\"/b\">x</a>",
    "<a href=\"/c\">x</a>",
    "<a href=\"/c?page=\">x</a>",
    "<a href=\"/d?on\">x</a>",
    "<a href=\"/d?on=yes\">x</a>",
    "<a href=\"/e?tag=a&tag=b\">x</a>",
    "<a href=\"/g?when=2026-01-02\">x</a>",
];

#[test]
fn forms_srcs_joined_text_and_query_values_are_read() {
    let links: Vec<&str> = SAID.iter().map(|(l, _)| *l).chain(QUIET.iter().copied()).collect();
    let said = warnings("links", &page(&links));
    let want: Vec<String> = SAID.iter().enumerate().map(|(i, (_, w))| format!("{}: {}", i + 2, w)).collect();
    assert_eq!(said, want);
}

/// Each warning is what the server answers: every link of `SAID` gets its 400, 404 or 405, every
/// one of `QUIET` written out whole a 200.
#[test]
fn what_is_said_is_what_the_server_answers() {
    let (d, _gone) = dir("answers");
    std::fs::write(d.join("main.qwe"), page(&[])).unwrap();
    let ask = |port: u16, method: &str, path: &str| -> u16 {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let origin = format!("http://127.0.0.1:{}", port);
        write!(s, "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: {}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", method, path, port, origin).unwrap();
        let mut text = String::new();
        let _ = s.read_to_string(&mut text);
        text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
    };
    let cases: &[(&str, &str, u16)] = &[
        ("POST", "/sav", 404),
        ("POST", "/about", 405),
        ("GET", "/save", 405),
        ("GET", "/logo.pnj", 404),
        ("GET", "/app.js", 404),
        ("GET", "/users/ann", 404),
        ("GET", "/search", 400),
        ("GET", "/search?page=abc", 400),
        ("GET", "/search?page=05", 400),
        ("GET", "/search?page=", 400),
        ("GET", "/b?page=x", 400),
        ("GET", "/c?page=x", 400),
        ("GET", "/d?on=maybe", 400),
        ("GET", "/d?on=", 400),
        ("GET", "/g?when=2026-13-01", 400),
        ("POST", "/save", 200),
        ("GET", "/logo.png", 200),
        ("GET", "/users/12", 200),
        ("GET", "/search?page=2", 200),
        ("GET", "/search?page=%32", 200),
        ("GET", "/search?page=2&extra=1", 200),
        ("GET", "/b", 200),
        ("GET", "/d?on", 200),
        ("GET", "/d?on=yes", 200),
        ("GET", "/e?tag=a&tag=b", 200),
        ("GET", "/g?when=2026-01-02", 200),
    ];
    let mut got: Vec<(String, u16)> = Vec::new();
    let (status, log) = run_unchecked(&d, 0, |p| {
        for (m, path, _) in cases {
            got.push((format!("{} {}", m, path), ask(p, m, path)));
        }
    });
    assert_eq!(status, None, "{}", log);
    let want: Vec<(String, u16)> = cases.iter().map(|(m, p, c)| (format!("{} {}", m, p), *c)).collect();
    assert_eq!(got, want);
}

#[test]
fn routes_a_type_or_the_same_query_takes_first_are_never_reached() {
    let src = "route GET / = \"home\"\n\
               route GET /x/:s(str) = \"str\"\n\
               route GET /x/:y = \"never\"\n\
               route GET /f/:x(float) = \"float\"\n\
               route GET /f/:n(int) = \"never\"\n\
               route GET /m/:x(num) = \"num\"\n\
               route GET /m/:n(int) = \"never\"\n\
               route GET /m/:f(float) = \"never\"\n\
               route GET /q ?{ page: int } = \"q\"\n\
               route GET /q ?{ page: int } = \"never\"\n\
               route GET /p/@:s(str) = \"str\"\n\
               route GET /p/@:y = \"never\"\n";
    let never = "takes every request it would";
    let said: Vec<String> = warnings("never", src).into_iter().filter(|w| w.contains(never)).collect();
    assert_eq!(
        said,
        vec![
            format!("3: this route is never reached: `GET /x/:s(str)` (line 2) {}", never),
            format!("5: this route is never reached: `GET /f/:x(float)` (line 4) {}", never),
            format!("7: this route is never reached: `GET /m/:x(num)` (line 6) {}", never),
            format!("8: this route is never reached: `GET /m/:x(num)` (line 6) {}", never),
            format!("10: this route is never reached: `GET /q` (line 9) {}", never),
            format!("12: this route is never reached: `GET /p/@:s(str)` (line 11) {}", never),
        ]
    );
    // Running it, the routes said never answer.
    let (d, _gone) = dir("never-run");
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let mut got: Vec<String> = Vec::new();
    let (status, log) = run_unchecked(&d, 0, |p| {
        for path in ["/x/abc", "/x/5", "/f/5", "/f/1.5", "/m/5", "/m/1.5", "/q?page=1", "/p/@ann"] {
            got.push(get(p, path).1);
        }
    });
    assert_eq!(status, None, "{}", log);
    assert_eq!(got, ["str", "str", "float", "float", "num", "num", "q", "str"]);
    // Each reached by what the first does not take.
    let reached = "route GET / = \"home\"\n\
                   route GET /t/:x(date) = \"date\"\n\
                   route GET /t/:s(str) = \"str\"\n\
                   route GET /k/:a(int) = \"int\"\n\
                   route GET /k/:b(float) = \"float\"\n\
                   route GET /k/:c(str) = \"str\"\n\
                   route GET /v/:a(dec) = \"dec\"\n\
                   route GET /v/:b(float) = \"float\"\n\
                   route GET /w/:a(float) = \"float\"\n\
                   route GET /w/:b(dec) = \"dec\"\n\
                   route GET /z/~:a(int) = \"int\"\n\
                   route GET /z/:b(int) = \"int\"\n\
                   route GET /r ?{ page: int } = \"int\"\n\
                   route GET /r ?{ page: str } = \"str\"\n\
                   route GET /r ?{ page: int = 1 } = \"default\"\n\
                   route GET /r ?{ page: int = 1 } = \"defaults are not compared\"\n\
                   route GET /s ?{ page: int } = \"q\"\n\
                   route GET /s = \"no query\"\n";
    let said: Vec<String> = warnings("reached", reached).into_iter().filter(|w| w.contains(never)).collect();
    assert!(said.is_empty(), "{:?}", said);
}

/// Every text a path parameter of `u` takes, one of `t` takes, where `type_covers(t, u)`: on text
/// meant to sit at the edges of each type.
#[test]
fn a_type_that_covers_another_takes_all_it_takes() {
    let types = ["int", "float", "num", "dec", "str", "date"];
    let texts = [
        "0", "-0", "5", "-5", "05", "+5", " 5", "5 ", "1.5", "-1.5", "1.", ".5", "5.", "1e3", "2E-3", "1e400", "-1e400", "1e-400", "9223372036854775807", "9223372036854775808",
        "-9223372036854775808", "-9223372036854775809", "99999999999999999999999999999", "123456789012345678901234567890.5", "0.1", "00", "1_000", "0x10", "١٢", "Ⅻ", "NaN", "nan",
        "inf", "Infinity", "2026-01-02", "2026-13-01", "abc", "true", "1.0e10", "1e", "e5", "-", "", "0.000000000000000000000000000001",
    ];
    let mut covered = 0;
    for t in types {
        for u in types {
            if !quillo::check::type_covers(t, u) {
                continue;
            }
            covered += 1;
            for s in texts {
                if quillo::interp::coerce(u, s).is_some() && !s.is_empty() {
                    assert!(quillo::interp::coerce(t, s).is_some(), "{} covers {}, but `{}` is a {} and not a {}", t, u, s, u, t);
                }
            }
        }
    }
    // Each with itself (6), within `str` (5), and `int` within `float`, `num` and `dec`, `float`
    // and `num` within each other (5).
    assert_eq!(covered, 6 + 5 + 5);
}

/// Each route is held only against the earlier ones that can cover it, those of the same first
/// word and those that start with a parameter, a rest or nothing: the route named is still the
/// first of all that covers, whichever kind comes first, and a word covers no other word, another
/// case of it, or a parameter (FEEDBACK113.md, Q-1796; branch feedback113).
#[test]
fn the_route_named_as_reaching_first_is_the_first_of_all() {
    let said = |src: &str| -> Vec<String> {
        warnings("first-of-all", src).into_iter().map(|w| w.replace("this route is never reached: ", "").replace(" takes every request it would", "")).collect()
    };
    // A word before a parameter, and a parameter before a word.
    assert_eq!(
        said("route GET /y = \"a\"\nroute GET /:p = \"b\"\nroute GET /y = \"c\"\nroute GET /w/:id(int) = \"d\"\nroute GET /:s/5 = \"e\"\nroute GET /w/5 = \"f\"\nroute GET /v/5 = \"g\"\nroute GET /@:name = \"h\"\nroute GET /@ann = \"i\"\nroute GET /ann = \"j\"\n"),
        [
            "3: `GET /y` (line 1)",
            "6: `GET /w/:id(int)` (line 4)",
            "7: `GET /:s/5` (line 5)",
            "8: `GET /:p` (line 2)",
            "9: `GET /:p` (line 2)",
            "10: `GET /:p` (line 2)",
        ]
    );
    // `/`, a rest, a method of its own, `ANY`, and words that differ (`/Z` from `/z/w`).
    assert_eq!(
        said("route GET / = \"f\"\nroute GET /z/w = \"i\"\nroute GET /Z = \"j\"\nroute POST /y = \"k\"\nroute GET /y = \"y\"\nroute ANY /q = \"l\"\nroute POST /q = \"m\"\nroute GET /*rest = \"g\"\nroute GET / = \"h\"\nroute GET /z = \"z\"\nroute GET /q = \"q\"\n"),
        ["7: `ANY /q` (line 6)", "9: `GET /` (line 1)", "10: `GET /*rest` (line 8)", "11: `ANY /q` (line 6)"]
    );
    // None reaches another: no warning.
    assert_eq!(said("route GET /a = \"a\"\nroute GET /b = \"b\"\nroute GET /a/:x = \"c\"\nroute POST /a = \"d\"\nroute GET /:x/b = \"e\"\nroute GET /a/b/c = \"f\"\n"), Vec::<String>::new());
}

/// What a component runs as it is drawn, read where no page is: a function piped to, a parameter's
/// default, a default of a function `map` runs; and what is not: a name its own parameter binds.
/// At the top: a pipe to a function that reads one; and quiet, an assignment to a `let`, a call of
/// what is no name, another module's function, and `every` given what a call returns
/// (FEEDBACK113.md, Q-1790 and Q-1792; branch feedback113).
#[test]
fn pipes_defaults_and_calls_of_no_name_are_followed_where_no_page_is() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/f113_no_page_shapes.qwe")).unwrap();
    assert_eq!(
        errors("shapes", &src, &[]),
        [
            format!("16: `cart` is the page's state, and `every`'s function `tick` runs for no page (it reads it through `tally`){}", KEEP),
            format!("18: `cart` is the page's state, and `every`'s function `tock` runs for no page (it reads it through `Defaulted`){}", KEEP),
            format!("20: `cart` is the page's state, and `every`'s function `tuck` runs for no page (it reads it through `Inner`){}", KEEP),
            format!("25: `cart` is the page's state, and the top level runs for no page (it reads it through `tally`){}", TOP),
        ]
    );
}

/// Query patterns alike in every kind of piece cover each other, and unlike ones do not: `_`,
/// literals of each kind, alternatives, `as`; `5` is not `"5"`, a float literal is not compared,
/// and a field of a path (`a.b`) is not judged against a link's query (FEEDBACK113.md, Q-1795 and
/// Q-1796; branch feedback113). A `src`, a `navigate` and a redirect each say the 400 as theirs.
#[test]
fn query_patterns_of_every_kind_and_each_kind_of_link_are_compared() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/f113_query_kinds.qwe")).unwrap();
    let said = warnings("kinds", &src);
    let never = |l: u32, at: &str, e: u32| format!("{}: this route is never reached: `GET {}` (line {}) takes every request it would", l, at, e);
    assert_eq!(
        said,
        [
            never(2, "/w", 1),
            never(4, "/l", 3),
            never(8, "/a", 7),
            never(10, "/s", 9),
            "14: `GET /search` takes `page` as int, and this `src` gives `page=x`, so it gets a 400".to_string(),
            "15: `GET /search` takes `page` as int, and this redirect gives `page=z`, so it gets a 400".to_string(),
            "18: `GET /search` takes `page` as int, and this `navigate` gives `page=y`, so it gets a 400".to_string(),
        ]
    );
}
