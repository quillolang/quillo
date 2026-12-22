//! FEEDBACK111.md, Q-1751 (branch phone-stream): an answer taken in parts as the program makes
//! them (`Program::request_parts`), which every phone shell took whole. A page that reads slowly
//! holds up its own answer and no other, one that leaves ends it, and what waits has a bound.

mod support;

use quillo::embed::{request_of, shell_js, Parts, Program};
use quillo::server::HttpResponse;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(60);
/// What may wait for a page (`PARTS_WAITING` in src/embed.rs).
const WAITING: usize = 256 << 10;

struct App(Program, std::path::PathBuf);

impl Drop for App {
    fn drop(&mut self) {
        self.0.stop();
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn open(src: &str, extra: &[(&str, &[u8])]) -> App {
    static N: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!("quillo-f111s-{}-{}", std::process::id(), N.fetch_add(1, SeqCst)));
    let _ = std::fs::remove_dir_all(&root);
    let (from, to) = (root.join("bundle"), root.join("data"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::write(from.join("main.qwe"), src).unwrap();
    for (name, body) in extra {
        std::fs::write(from.join(name), body).unwrap();
    }
    App(Program::open(&from, &to, "", "{}", "mobile").unwrap(), root)
}

fn ask(a: &App, method: &str, path: &str, headers: &[(&str, &str)]) -> Arc<Parts> {
    let hs = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    Arc::new(a.0.request_parts(request_of(method, &format!("quillo://app{}", path), hs, vec![])))
}

/// `f` on a thread of its own, for at most `WAIT`: a wait that never ends fails its test.
fn soon<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(WAIT).unwrap_or_else(|_| panic!("{}: still waiting", what))
}

fn get(a: &App, path: &str) -> String {
    let (p, path2) = (a.0.clone(), path.to_string());
    let r = soon(path, move || p.request_whole(request_of("GET", &format!("quillo://app{}", path2), vec![], vec![])));
    assert_eq!(r.status, 200, "{}", path);
    String::from_utf8(r.body).unwrap()
}

fn head(p: &Arc<Parts>) -> Option<(u16, Vec<(String, String)>)> {
    let p = p.clone();
    soon("head", move || p.head())
}

/// The next part, at most `most` bytes.
fn next(p: &Arc<Parts>, most: usize) -> Vec<u8> {
    let p = p.clone();
    soon("read", move || {
        let mut buf = vec![0u8; most];
        let n = p.read(&mut buf, true).expect("it waited");
        buf.truncate(n);
        buf
    })
}

fn rest(p: &Arc<Parts>, most: usize) -> Vec<u8> {
    let p = p.clone();
    soon("the rest", move || {
        let (mut all, mut buf) = (Vec::new(), vec![0u8; most]);
        loop {
            match p.read(&mut buf, true).expect("it waited") {
                0 => return all,
                n => all.extend_from_slice(&buf[..n]),
            }
        }
    })
}

/// Until `is` is true.
fn until(what: &str, mut is: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    while !is() {
        assert!(Instant::now() < end, "{}", what);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_part_reaches_the_page_before_the_next_is_made() {
    let a = open(
        r#"
let go = false
route GET /go {
    go = true
    "ok"
}
route GET /s = stream((send) => {
    send("first é🦀")
    while !go { sleep(5) }
    send("second")
})
"#,
        &[],
    );
    let p = ask(&a, "GET", "/s", &[]);
    assert_eq!(head(&p).unwrap().0, 200);
    assert_eq!(next(&p, 1024), "first é🦀".as_bytes());
    // Nothing yet, said at once to one that does not wait; the second is made only now.
    assert_eq!(p.read(&mut [0u8; 8], false), None);
    assert_eq!(get(&a, "/go"), "ok");
    assert_eq!(rest(&p, 3), b"second");
    // The end is the end each time it is asked for, waited for or not.
    assert_eq!((p.read(&mut [0u8; 8], true), p.read(&mut [0u8; 8], false)), (Some(0), Some(0)));
}

const MANY: &str = r#"
let sent = 0
let over = false
let block = "x".repeat(65536)
fn many(send) {
    for i in range(160) {
        send(block)
        sent = sent + 1
    }
    over = true
}
route GET /many = stream(many)
route GET /sent = str(sent)
route GET /over = str(over)
route GET /fast = "ok"
route GET /moved = redirect("/many")
"#;

#[test]
fn a_page_that_reads_nothing_holds_up_its_own_answer_alone() {
    let a = open(MANY, &[]);
    let p = ask(&a, "GET", "/many", &[]);
    assert_eq!(head(&p).unwrap().0, 200);
    // It stops at what may wait: the part that passes the bound is the last made.
    let most = WAITING / 65536 + 1;
    until("the stream makes parts until the bound", || get(&a, "/sent").parse::<usize>().unwrap() >= most - 1);
    for _ in 0..20 {
        assert_eq!(get(&a, "/fast"), "ok");
    }
    assert!(get(&a, "/sent").parse::<usize>().unwrap() <= most, "{} made for a page that read none", get(&a, "/sent"));
    // Read on, it is all there.
    let all = rest(&p, 10_000);
    assert!(all.len() == 160 * 65536 && all.iter().all(|b| *b == b'x'), "{}", all.len());
    until("the stream ends", || get(&a, "/over") == "true");
}

/// More of them than the program keeps threads for, all asked for at once: each has a thread.
#[test]
fn eight_pages_that_read_nothing_leave_the_program_answering() {
    let a = open(MANY, &[]);
    let held: Vec<_> = (0..8).map(|_| ask(&a, "GET", "/many", &[])).collect();
    for p in &held {
        assert_eq!(head(p).unwrap().0, 200);
    }
    for _ in 0..10 {
        assert_eq!(get(&a, "/fast"), "ok");
    }
    for p in &held {
        assert_eq!(rest(p, 1 << 20).len(), 160 * 65536);
    }
}

/// An image behind a redirect is asked for again here (Q-1755): its answer waits for the page too.
#[test]
fn an_answer_behind_a_redirect_waits_for_its_page() {
    let a = open(MANY, &[]);
    let p = ask(&a, "GET", "/moved", &[("accept", "image/*")]);
    assert_eq!(head(&p).unwrap().0, 200);
    until("some are made", || get(&a, "/sent").parse::<usize>().unwrap() >= 4);
    assert_eq!(get(&a, "/over"), "false");
    assert!(get(&a, "/sent").parse::<usize>().unwrap() <= WAITING / 65536 + 1);
    assert_eq!(rest(&p, 1 << 16).len(), 160 * 65536);
}

#[test]
fn a_page_that_leaves_ends_its_stream() {
    let a = open(
        r#"
let made = 0
route GET /s = stream((send) => {
    while true {
        send("x".repeat(1000))
        made = made + 1
        sleep(2)
    }
})
route GET /made = str(made)
"#,
        &[],
    );
    let made = || get(&a, "/made").parse::<usize>().unwrap();
    let stops = |what: &str| {
        until(what, || {
            let was = made();
            std::thread::sleep(Duration::from_millis(200));
            made() == was
        })
    };
    let p = ask(&a, "GET", "/s", &[]);
    assert_eq!(head(&p).unwrap().0, 200);
    assert!(!next(&p, 100).is_empty());
    let was = made();
    until("it goes on while it is read", || !next(&p, 1 << 16).is_empty() && made() > was + 20);
    p.stop();
    assert_eq!(p.read(&mut [0u8; 8], true), Some(0), "nothing more for a page that left");
    assert_eq!(p.head(), None);
    p.stop();
    stops("the stream ends");
    // One whose page left before it had an answer.
    drop(ask(&a, "GET", "/s", &[]));
    stops("the other ends too");
}

/// Whoever waits for a part, or for the head, is told when the page leaves.
#[test]
fn leaving_wakes_whoever_waits() {
    let a = open(
        r#"
let go = false
route GET /go {
    go = true
    "ok"
}
route GET /quiet = stream((send) => {
    send("a")
    while !go { sleep(5) }
})
route GET /late {
    while !go { sleep(5) }
    "late"
}
"#,
        &[],
    );
    let p = ask(&a, "GET", "/quiet", &[]);
    assert_eq!(next(&p, 8), b"a");
    let late = ask(&a, "GET", "/late", &[]);
    let (tx, rx) = mpsc::channel();
    let (tx2, q, l) = (tx.clone(), p.clone(), late.clone());
    std::thread::spawn(move || tx.send(q.read(&mut [0u8; 8], true) == Some(0)));
    std::thread::spawn(move || tx2.send(l.head().is_none()));
    std::thread::sleep(Duration::from_millis(50));
    assert!(rx.try_recv().is_err(), "both wait");
    p.stop();
    late.stop();
    assert!(rx.recv_timeout(WAIT).unwrap() && rx.recv_timeout(WAIT).unwrap());
    assert_eq!(get(&a, "/go"), "ok");
}

/// A long poll, which says nothing for 25 seconds, lets its page go at once. (That what reads it
/// ends too is tested in src/embed.rs.)
#[test]
fn a_quiet_answer_lets_its_page_go() {
    let a = open("route GET / = \"hi\"\n", &[]);
    let now: serde_json::Value = serde_json::from_str(&get(&a, "/_quillo/live?since=0")).unwrap();
    let polls: Vec<_> = (0..3).map(|_| ask(&a, "GET", &format!("/_quillo/live?since={}", now["seq"]), &[])).collect();
    let began = Instant::now();
    let waiters: Vec<_> = polls.iter().cloned().map(|p| std::thread::spawn(move || p.head().is_none())).collect();
    std::thread::sleep(Duration::from_millis(100));
    for p in &polls {
        p.stop();
    }
    for w in waiters {
        assert!(w.join().unwrap());
    }
    assert!(began.elapsed() < Duration::from_secs(20));
    assert_eq!(get(&a, "/"), "hi");
}

/// A file sent from disk goes at the page's pace, whole, however many wait: the limits of a
/// server's visitors (eight at once each, a reader let go after 30 s) are not an app's.
#[test]
fn large_files_wait_for_their_page_and_are_not_counted() {
    let big: Vec<u8> = (0..3u32 << 20).map(|i| (i % 251) as u8).collect();
    let a = open("route GET /big = file(\"big.bin\")\nroute GET /fast = \"ok\"\n", &[("big.bin", &big)]);
    let held: Vec<_> = (0..12).map(|_| ask(&a, "GET", "/big", &[])).collect();
    for p in &held {
        assert_eq!(head(p).unwrap().0, 200);
    }
    assert_eq!(get(&a, "/fast"), "ok");
    for p in &held {
        assert!(rest(p, 77_777) == big);
    }
    // A part of it, by its range, and one left midway.
    let p = ask(&a, "GET", "/big", &[("range", "bytes=2000000-2999999")]);
    assert_eq!(head(&p).unwrap().0, 206);
    assert!(rest(&p, 4096) == big[2_000_000..3_000_000]);
    let p = ask(&a, "GET", "/big", &[]);
    assert_eq!(next(&p, 10), big[..10]);
    drop(p);
    assert_eq!(get(&a, "/fast"), "ok");
}

/// Inside a SQLite transaction the program cannot answer others meanwhile: a page that reads
/// nothing holds it a second, past the 4 MB that may wait there, and the transaction rolls back
/// (as for a server: FEEDBACK75.md, Q-1067).
#[test]
fn a_transaction_does_not_wait_for_a_page_for_good() {
    let a = open(
        r#"
db.open("app.db")
db.exec("create table seen (n int)")
let block = "x".repeat(65536)
route GET /export = stream((send) => db.transaction(() => {
    db.exec("insert into seen values (1)")
    for i in range(160) { send(block) }
}))
route GET /seen = str(db.one("select count(*) as n from seen").n)
"#,
        &[],
    );
    let idle = ask(&a, "GET", "/export", &[]);
    assert_eq!(head(&idle).unwrap().0, 200);
    assert_eq!(get(&a, "/seen"), "0", "rolled back");
    // One that reads has all of it, and it is committed.
    let p = ask(&a, "GET", "/export", &[]);
    assert_eq!(rest(&p, 1 << 20).len(), 160 * 65536);
    until("it is committed", || get(&a, "/seen") == "1");
}

#[test]
fn whole_answers_come_as_parts_too() {
    let a = open(
        r#"
route GET /text = "hello"
route GET /empty = ""
route GET /large = "y".repeat(2000000)
route GET /none = respond(204, "")
route GET /fails = read_file("missing.txt")
"#,
        &[],
    );
    let p = ask(&a, "GET", "/text", &[]);
    let (status, hs) = head(&p).unwrap();
    assert!(status == 200 && hs.iter().any(|(k, v)| k == "content-type" && v.starts_with("text/")), "{:?}", hs);
    assert_eq!((next(&p, 2), next(&p, 1), next(&p, 99), next(&p, 99)), (b"he".to_vec(), b"l".to_vec(), b"lo".to_vec(), vec![]));
    // A buffer of nothing takes nothing.
    let p = ask(&a, "GET", "/text", &[]);
    head(&p);
    assert_eq!(next(&p, 0), b"");
    assert_eq!(rest(&p, 5), b"hello");
    for (path, status, len) in [("/empty", 200, 0), ("/large", 200, 2_000_000), ("/none", 204, 0)] {
        let p = ask(&a, "GET", path, &[]);
        assert_eq!(head(&p).unwrap().0, status, "{}", path);
        assert_eq!(rest(&p, 65_536).len(), len, "{}", path);
    }
    let p = ask(&a, "GET", "/nowhere", &[]);
    assert_eq!(head(&p).unwrap().0, 404);
    // An error of the program's own making is said, the runtime's is not.
    let p = ask(&a, "GET", "/fails", &[]);
    assert_eq!(head(&p).unwrap().0, 500);
    assert!(!String::from_utf8(rest(&p, 999)).unwrap().contains("missing.txt"));
}

/// An answer made without the program (the shell's own, when it is not open).
#[test]
fn an_answer_already_whole_is_taken_the_same_way() {
    let resp = |body: &[u8]| HttpResponse { status: 503, headers: vec![("a".into(), "b".into())], body: body.to_vec() };
    let p = Arc::new(Parts::whole(&resp(b"not open")));
    assert_eq!(head(&p), Some((503, vec![("a".to_string(), "b".to_string())])));
    assert_eq!(rest(&p, 3), b"not open");
    let p = Arc::new(Parts::whole(&resp(b"")));
    assert_eq!((head(&p).unwrap().0, rest(&p, 3)), (503, vec![]));
}

/// An answer made as it goes says so, by whatever way it comes, and one that is whole does not:
/// what a shell goes by to give a script its parts.
#[test]
fn an_answer_made_as_it_goes_says_so() {
    let big = vec![1u8; 3 << 20];
    let a = open(
        "route GET /s = stream((send) => send(\"a\"))\nroute GET /e = events((send) => send(\"a\"))\nroute GET /moved = redirect(\"/s\")\nroute GET /text = \"hello\"\nroute GET /big = file(\"big.bin\")\n",
        &[("big.bin", &big)],
    );
    for (path, goes) in [("/s", true), ("/e", true), ("/moved", true), ("/text", false), ("/big", false), ("/nowhere", false)] {
        let p = ask(&a, "GET", path, &[("accept", "*/*")]);
        head(&p).unwrap();
        assert_eq!(p.as_it_goes(), goes, "{}", path);
    }
}

/// `body` run in Node beside the shell's script, with the app's side of an answer in parts stood
/// in for: `answers[path]` is `{ status, headers, parts }`, each part a text (or bytes) given at
/// one ask, `"wait"` one that is not there until the answer is left; `asked` lists each request.
fn in_node(bodies: &str, body: &str) -> serde_json::Value {
    let script = format!(
        r#"
const asked = [], open = new Map(), listeners = new Map();
let answers = {{}}, sent = [];
const on = (k, f) => {{ const a = listeners.get(k) || []; a.push(f); listeners.set(k, a); }};
globalThis.__post = () => {{}};
globalThis.EventSource = class {{ constructor(u) {{ this.real = u; }} }};
const real = async (u, init) => {{
  const url = new URL(u), hs = Object.fromEntries(new Headers((init && init.headers) || {{}}));
  asked.push(url.pathname.replace(/part\/.*/, "part") + url.search);
  if (url.pathname.startsWith("/_quillo/part/")) {{
    const a = open.get(url.pathname.slice(14));
    if (url.search === "?stop") {{ a.left = true; if (a.wake) a.wake(); return new Response(null, {{ status: 204 }}); }}
    let p = a.left ? undefined : a.parts.shift();
    if (p === "broken") throw new TypeError("gone");
    if (p === "wait") {{ await new Promise((ok) => {{ a.wake = ok; }}); p = undefined; }}
    return p === undefined ? new Response(null, {{ status: 204 }}) : new Response(p);
  }}
  sent.push(hs);
  const a = Object.assign({{ status: 200, headers: {{}} }}, [].concat(answers[url.pathname]).length > 1 ? answers[url.pathname].shift() : [].concat(answers[url.pathname])[0]);
  const key = "k" + open.size;
  open.set(key, {{ parts: [...(a.parts || [])] }});
  const r = new Response(null, {{ status: a.status, headers: Object.assign({{}}, a.headers, a.parts ? {{ "x-quillo-parts": key }} : {{}}) }});
  Object.defineProperty(r, "url", {{ value: url.href }});
  return r;
}};
globalThis.window = globalThis;
globalThis.fetch = real;
globalThis.addEventListener = (k, f) => on("win:" + k, f);
globalThis.document = {{ addEventListener: (k, f) => on("doc:" + k, f), dispatchEvent: () => {{}} }};
globalThis.location = new URL("https://quillo.localhost/page");
eval({shell});
const failed = async (promise) => {{ try {{ await promise; return "no error"; }} catch (e) {{ return e.name; }} }};
const left = () => [...open.values()].map((a) => !!a.left);
(async () => {{
{body}
}})().then((out) => {{ process.stdout.write(JSON.stringify(out)); process.exit(0); }}, (e) => {{ process.stderr.write(String((e && e.stack) || e)); process.exit(1); }});
"#,
        shell = serde_json::to_string(&shell_js("globalThis.__post", bodies)).unwrap(),
    );
    let out = support::node(&script).expect("node");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout)))
}

/// Android's web view keeps a small part from a script until 2 KB have come or the end, so the
/// script asks for the parts of one made as it goes, each as it is read.
#[test]
fn a_script_is_given_the_parts_on_android() {
    let v = in_node(
        "bridge",
        r#"
answers["/s"] = { headers: { "content-type": "text/plain", "x-own": "1" }, parts: ["one ", "two", "é🦀"] };
const r = await fetch("/s");
const before = asked.slice(), from = r.body.getReader(), got = [];
const first = await from.read();
const then = asked.slice();
for (let p = first; !p.done; p = await from.read()) got.push(new TextDecoder().decode(p.value));
return { status: r.status, url: r.url, type: r.headers.get("content-type"), own: r.headers.get("x-own"), key: r.headers.get("x-quillo-parts"), before, then, got, left: left() };
"#,
    );
    assert_eq!(v["got"], serde_json::json!(["one ", "two", "é🦀"]));
    assert_eq!((v["status"].as_u64(), v["url"].as_str(), v["type"].as_str(), v["own"].as_str(), v["key"].as_str()), (Some(200), Some("https://quillo.localhost/s"), Some("text/plain"), Some("1"), None), "{}", v);
    // Nothing is asked for before it is read, so the program waits for a script that reads slowly.
    assert_eq!((&v["before"], &v["then"]), (&serde_json::json!(["/s"]), &serde_json::json!(["/s", "/_quillo/part"])));
    assert_eq!(v["left"], serde_json::json!([false]), "ended, not left");

    // None at all, an answer that is whole, one with no body, and a part that cannot be had.
    let v = in_node(
        "bridge",
        r#"
answers["/none"] = { parts: [] };
answers["/whole"] = { status: 404 };
answers["/empty"] = { status: 204, parts: ["x"] };
answers["/broken"] = { parts: ["a", "broken"] };
return [await (await fetch("/none")).text(), (await fetch("/whole")).status, (await fetch("/empty")).status, await failed((await fetch("/broken")).text()), left()];
"#,
    );
    assert_eq!(v, serde_json::json!(["", 404, 204, "TypeError", [false, false, true, false]]));
}

#[test]
fn a_script_that_leaves_an_answer_ends_it() {
    let v = in_node(
        "bridge",
        r#"
answers["/s"] = { parts: ["a", "wait"] };
// Cancelled after a part; aborted while it waits for one; aborted between two.
const r = (await fetch("/s")).body.getReader();
await r.read(); await r.cancel();
const c = new AbortController(), q = (await fetch("/s", { signal: c.signal })).body.getReader();
await q.read();
const waits = failed(q.read());
await new Promise((ok) => setTimeout(ok, 5));
c.abort();
const d = new AbortController(), s = (await fetch("/s", { signal: d.signal })).body.getReader();
await s.read(); d.abort(); d.abort();
const told = [await waits, await failed(s.read())];
await new Promise((ok) => setTimeout(ok, 5));
return { told, left: left(), stops: asked.filter((a) => a.endsWith("?stop")).length };
"#,
    );
    assert_eq!(v, serde_json::json!({ "told": ["AbortError", "AbortError"], "left": [true, true, true], "stops": 3 }));
}

/// `EventSource` on Android, made of `fetch`: the standard's rules for lines, fields and ids,
/// however the parts cut them, an answer that ends asked for again with the last id, and one that
/// is no event stream closed for good.
#[test]
fn event_sources_hear_events_as_they_are_sent_on_android() {
    let v = in_node(
        "bridge",
        r#"
const type = { "content-type": "text/event-stream; charset=utf-8" };
const bytes = Buffer.from("data: é\n\n");
answers["/e"] = [
  { headers: type, parts: ["\uFEFFretry: 5\nda", "ta: one\r", "\n\r\n", ": a comment\ndata:two\ndata: 2\nid: 7\nevent: own\n\n", bytes.subarray(0, 7), bytes.subarray(7), "id: 8\n\ndata\rdata\r\r", "data: cut off"] },
  { headers: type, parts: ["data: again\n\n", "wait"] },
];
const heard = [], states = [];
const e = new EventSource("/e");
states.push(e.readyState, e.url);
e.onopen = () => heard.push("open " + e.readyState);
e.onerror = () => heard.push("error " + e.readyState);
await new Promise((ok) => {
  e.addEventListener("own", (m) => heard.push(["own", m.data, m.lastEventId]));
  e.onmessage = (m) => { heard.push(["message", m.data, m.lastEventId]); if (m.data === "again") ok(); };
});
e.close();
states.push(e.readyState, EventSource.CLOSED, e.CONNECTING);
await new Promise((ok) => setTimeout(ok, 30));
return { heard, states, ids: sent.map((h) => h["last-event-id"] || ""), accept: sent[0].accept, left: left() };
"#,
    );
    assert_eq!(
        v["heard"],
        serde_json::json!(["open 1", ["message", "one", ""], ["own", "two\n2", "7"], ["message", "é", "7"], ["message", "\n", "8"], "error 0", "open 1", ["message", "again", "8"]]),
        "{}",
        v
    );
    assert_eq!(v["states"], serde_json::json!([0, "https://quillo.localhost/e", 2, 2, 0]));
    assert_eq!((&v["ids"], v["accept"].as_str()), (&serde_json::json!(["", "8"]), Some("text/event-stream")));
    assert_eq!(v["left"], serde_json::json!([false, true]), "closed, so left");

    let v = in_node(
        "bridge",
        r#"
answers["/text"] = { headers: { "content-type": "text/plain" }, parts: ["data: x\n\n"] };
answers["/no"] = { status: 500 };
const out = [];
for (const at of ["/text", "/no"]) {
  const e = new EventSource(at);
  await new Promise((ok) => { e.onerror = ok; });
  out.push(e.readyState);
}
await new Promise((ok) => setTimeout(ok, 30));
return [out, asked.filter((a) => a === "/text" || a === "/no").length, left(), new EventSource("https://other.example/e").real];
"#,
    );
    assert_eq!(v, serde_json::json!([[2, 2], 2, [true, false], "https://other.example/e"]));
}

/// WebKit gives a script the parts as they come: nothing is changed there.
#[test]
fn ios_keeps_the_web_views_own() {
    let v = in_node("bytes", r#"return [new EventSource("/e").real];"#);
    assert_eq!(v, serde_json::json!(["/e"]));
}

/// A HEAD has no body in an app, as a server answers it, and says the length a GET would have,
/// as a server's head writes it: the shells were handed the body of a whole answer, of the page a
/// redirect becomes, of a form's kept answer, and of a long poll (found with FEEDBACK111.md,
/// Q-1751; branch after-099).
#[test]
fn a_head_is_answered_with_no_body() {
    let big = vec![7u8; 300_000];
    // Past a megabyte a file is sent from disk, its HEAD answered with its length alone.
    let huge = vec![8u8; (1 << 20) + 1];
    let a = open(
        "route GET /text = \"héllo\"\nroute GET /empty = \"\"\nroute GET /none = respond(204, \"\")\n\
         route GET /said = respond(200, \"x\", { \"content-length\": \"5\" })\nroute GET /unsaid = respond(200, \"abc\", { \"Content-Length\": null })\n\
         route GET /bare = respond(304, \"\")\nroute GET /old = redirect(\"/text\")\nroute GET /s = stream((send) => send(\"a\"))\n\
         route GET /e = events((send) => { for i in range(100000) { send(\"tick\")\n sleep(20) } })\nroute GET /big = file(\"big.bin\")\nroute GET /fast = \"ok\"\nroute POST /add = \"added\"\n\
         route GET /reset = respond(205, \"\")\nroute GET /huge = file(\"huge.bin\")\n\
         route GET /sl = stream((send) => send(\"a\"), { headers: { \"content-length\": \"999\", \"x-n\": \"1\" } })\n",
        &[("big.bin", &big), ("huge.bin", &huge)],
    );
    let len = |hs: &[(String, String)]| {
        let all: Vec<_> = hs.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.clone()).collect();
        assert!(all.len() <= 1, "one length: {:?}", all);
        all.into_iter().next()
    };
    let whole = |method: &str, path: &str, hs: &[(&str, &str)]| {
        let (p, url) = (a.0.clone(), format!("quillo://app{}", path));
        let hs: Vec<(String, String)> = hs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let m = method.to_string();
        soon(path, move || p.request_whole(request_of(&m, &url, hs, vec![])))
    };
    // The length of each as a server's head says it: the body's, whatever the program set, none
    // for a 204 or 304, and 0 for a 205.
    let cases: [(&str, &[(&str, &str)], u16, Option<&str>); 12] = [
        ("/text", &[], 200, Some("6")),
        ("/empty", &[], 200, Some("0")),
        ("/none", &[], 204, None),
        ("/said", &[], 200, Some("1")),
        ("/unsaid", &[], 200, Some("3")),
        ("/big", &[], 200, Some("300000")),
        ("/huge", &[], 200, Some("1048577")),
        ("/reset", &[], 205, Some("0")),
        ("/nowhere", &[], 404, Some("10")),
        // A page asked for: the redirect is a page of its own that goes on, with no body here.
        ("/old", &[("accept", "text/html")], 303, None),
        // A script's fetch, which a 3xx with no address cannot be given: a 500, with no body.
        ("/bare", &[("x-quillo-fetch", "follow")], 500, Some("15")),
        // What a page shows, an image, behind a redirect: asked again at its new address.
        ("/old", &[("accept", "image/avif,*/*;q=0.8")], 200, Some("6")),
    ];
    for (path, hs, status, length) in cases {
        let p = ask(&a, "HEAD", path, hs);
        let (s, h) = head(&p).unwrap();
        assert_eq!(s, status, "{}", path);
        if status != 303 {
            assert_eq!(len(&h).as_deref(), length, "{}", path);
        }
        assert!(rest(&p, 4096).is_empty(), "{}: no body in parts", path);
        let w = whole("HEAD", path, hs);
        assert_eq!((w.status, w.body.len()), (status, 0), "{}: no body whole", path);
        if status != 303 {
            assert_eq!(len(&w.headers).as_deref(), length, "{}", path);
        }
        // A GET of the same still has its body, where it has one.
        if matches!(status, 200 | 404) && path != "/empty" {
            assert!(!whole("GET", path, hs).body.is_empty(), "{}: a GET has a body", path);
        }
    }
    // The page a redirect becomes has a body on a GET.
    assert!(!whole("GET", "/old", &[("accept", "text/html")]).body.is_empty());
    // A form's answer, kept for the page to show: a HEAD of it has none of it, and a GET still
    // has it all.
    let (id, _) = a.0.post(request_of("POST", "quillo://app/add", vec![], b"x".to_vec()));
    let kept = format!("/_quillo/posted/{}", id.unwrap());
    let w = whole("HEAD", &kept, &[]);
    assert_eq!((w.status, w.body.len(), len(&w.headers).as_deref()), (200, 0, Some("5")));
    let p = ask(&a, "HEAD", &kept, &[]);
    assert_eq!(head(&p).unwrap().0, 200);
    assert!(rest(&p, 4096).is_empty(), "a kept answer's HEAD in parts");
    assert_eq!(whole("GET", &kept, &[]).body, b"added");
    // A long poll answers when there is news, and a HEAD of it has none of the answer's body.
    assert!(!get(&a, "/_quillo/live?since=0").is_empty());
    let w = whole("HEAD", "/_quillo/live?since=0", &[]);
    assert_eq!((w.status, w.body.len()), (200, 0), "a long poll's HEAD");
    let p = ask(&a, "HEAD", "/_quillo/live?since=0", &[]);
    assert_eq!(head(&p).unwrap().0, 200);
    assert!(rest(&p, 4096).is_empty(), "a long poll's HEAD in parts");
    // What is made as it goes has no length, not one the program set, as a server's head of it.
    for method in ["HEAD", "GET"] {
        let p = ask(&a, method, "/sl", &[]);
        let (s, h) = head(&p).unwrap();
        assert_eq!((s, len(&h)), (200, None), "{}", method);
        assert!(h.iter().any(|(k, v)| k == "x-n" && v == "1"), "{}: its other headers stay: {:?}", method, h);
        assert_eq!(String::from_utf8(rest(&p, 4096)).unwrap(), if method == "GET" { "a" } else { "" });
    }
    // What is made as it goes ends at its head, an endless one too (as before: a stream is not
    // run for a HEAD).
    for path in ["/s", "/e", "/e", "/e"] {
        let p = ask(&a, "HEAD", path, &[("accept", "text/event-stream")]);
        assert_eq!(head(&p).unwrap().0, 200, "{}", path);
        assert!(rest(&p, 4096).is_empty(), "{}", path);
    }
    assert_eq!(get(&a, "/fast"), "ok");
    // A GET of it still has its parts.
    let p = ask(&a, "GET", "/e", &[("accept", "text/event-stream")]);
    assert!(String::from_utf8(next(&p, 4096)).unwrap().contains("tick"));
}
