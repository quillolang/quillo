//! FEEDBACK134 (is Quillo ready for 2038): a timer longer than a browser can hold, 2,147,483,647 ms
//! or 24.8 days, waits its whole time (Q-2190); and, found by those tests, a page starts whose
//! components use `notify`, decimals or `highlight` and little else (Q-2191). Branch long-timers.
//!
//! In the first, the page's own long timers are kept by a clock the test moves (`days`): one given more than a
//! browser holds fires at once there, as it does in a browser.

mod support;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn quillo() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_quillo")))
}

const HELP: &str = r#"const tick = (ms) => new Promise((r) => real(r, ms));
  const real = window.setTimeout.bind(window), realI = window.setInterval.bind(window), realC = window.clearTimeout.bind(window), realCI = window.clearInterval.bind(window);
  // Timers of over an hour wait for `days`; a shorter one is the browser's. The longest wait asked.
  let now = 0, next = 1e9, longest = 0;
  const held = new Map();
  const hold = (f, ms, every) => {
    const id = next++;
    if (ms > longest) longest = ms;
    held.set(id, { f, at: now + ms, gap: every ? ms : 0 });
    return id;
  };
  const long = (ms) => ms > 3600000 && ms <= 2147483647;
  window.setTimeout = (f, ms, ...a) => long(ms) ? hold(f, ms, false) : real(f, ms > 2147483647 ? 0 : ms, ...a);
  window.setInterval = (f, ms, ...a) => long(ms) ? hold(f, ms, true) : realI(f, ms > 2147483647 ? 0 : ms, ...a);
  window.clearTimeout = (id) => { if (!held.delete(id)) realC(id); };
  window.clearInterval = (id) => { if (!held.delete(id)) realCI(id); };
  const pass = async (ms) => {
    const end = now + ms;
    for (;;) {
      let first = null;
      for (const [id, t] of held) if (t.at <= end && (first === null || t.at < held.get(first).at)) first = id;
      if (first === null) break;
      const t = held.get(first);
      now = t.at;
      if (t.gap) t.at += t.gap; else held.delete(first);
      t.f();
    }
    now = end;
    await tick(30);
  };
  const days = (n) => pass(n * 86400000);
  // A page where nothing runs by itself loads its code as the pointer comes.
  document.querySelector("quillo-island button, [data-qi] button").dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
  for (let i = 0; i < 300 && !(window[Symbol.for("quillo")] || {}).booted; i++) await tick(30);
  const $ = (id) => document.getElementById(id);
  const text = (id) => $(id).textContent;
  const until = async (f, ms = 10000) => { const t0 = performance.now(); while (!f() && performance.now() - t0 < ms) await tick(20); return f(); };
  const click = async (...ids) => { for (const id of ids) { $(id).click(); await tick(30); } };"#;

/// The program in `d`, served with `args`: its process, stopped when dropped, and its port.
fn serve(d: &Path, name: &str, args: &[&str]) -> (support::Guard, u16) {
    let mut server = support::Guard::new(
        Command::new(quillo()).arg("run").arg(d.join("main.qwe")).args(["--port", "0"]).args(args).current_dir(d).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap(),
    );
    let port = support::port_in_stderr(&mut server.0, name, Instant::now() + Duration::from_secs(20));
    (server, port)
}

/// `src` served, and `body` run in its page at `/`: what it gave back. None without Chrome.
fn in_page(name: &str, src: &str, body: &str) -> Option<serde_json::Value> {
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return None;
    };
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let d = support::temp_dir(&format!("feedback134-{name}"));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let o = Command::new(quillo()).arg("check").arg(d.join("main.qwe")).output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let (server, port) = serve(&d, name, &[]);
    let script = format!(
        "(async () => {{\n  {HELP}\n  let out;\n  try {{ out = await (async () => {{\n{body}\n  }})(); }} catch (e) {{ out = {{ exception: String((e && e.stack) || e) }}; }}\n  out.errors = window.__quilloErrors;\n  document.body.dataset.result = JSON.stringify(out);\n}})();"
    );
    std::fs::write(d.join("t.js"), script).unwrap();
    let out = Command::new("node")
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/run.js"))
        .arg(&chrome)
        .arg(format!("http://127.0.0.1:{port}/"))
        .arg(d.join("profile"))
        .arg("60000")
        .arg(d.join("t.js"))
        .output()
        .expect("node");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    drop(server);
    let _ = std::fs::remove_dir_all(&d);
    Some(serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout))))
}

const TIMERS: &str = r###"component Timer(ms, many: bool, hit) {
    if many { every(ms, hit) }
    <button #start onclick={() => { if !many { run_after(ms, hit) } }}>start</button>
}
component Host() {
    state ms = 0
    state many = false
    state shown = false
    state n = 0
    let start = (m, e) => { n = 0; ms = m; many = e; shown = true }
    <div>
        <button #below onclick={() => start(2147483646, false)}>one under the longest</button>
        <button #edge onclick={() => start(2147483647, false)}>the longest</button>
        <button #over onclick={() => start(2147483648, false)}>one over</button>
        <button #month onclick={() => start(2592000000, false)}>30 days</button>
        <button #long onclick={() => start(8640000000.5, false)}>100 days and a half</button>
        <button #never onclick={() => start(1e308 * 10, false)}>no end</button>
        <button #zero onclick={() => start(0, false)}>none</button>
        <button #less onclick={() => start(-5, false)}>less</button>
        <button #eedge onclick={() => start(2147483647, true)}>every longest</button>
        <button #eover onclick={() => start(2147483648, true)}>every one over</button>
        <button #emonth onclick={() => start(2592000000, true)}>every 30 days</button>
        <button #enever onclick={() => start(1e308 * 10, true)}>every no end</button>
        <button #eless onclick={() => start(-5, true)}>every less</button>
        <button #hide onclick={() => { shown = false }}>hide</button>
        {shown ? <Timer {ms} {many} hit={() => { n += 1 }}/> : null}
        <p #n>{n}</p>
    </div>
}
route GET / = <html><head><title>t</title></head><body><Host/></body></html>
"###;

#[test]
fn a_component_timer_of_any_length_waits_its_whole_time() {
    let body = r##"const out = { once: {}, every: {} };
    const n = () => +text("n");
    // 2 ms before its time (a last step of 1 ms is the browser's own), at it, and as long again
    // after it: once.
    for (const [id, ms] of [["below", 2147483646], ["edge", 2147483647], ["over", 2147483648], ["month", 2592000000], ["long", 8640000000.5]]) {
      await click(id, "start");
      const seen = [n()];
      await pass(ms - 2); seen.push(n());
      await pass(2); await tick(30); seen.push(n());
      await pass(ms + 10); seen.push(n());
      out.once[id] = seen;
      await click("hide");
    }
    await click("never", "start"); await days(40000); out.once.never = n(); await click("hide");
    for (const id of ["zero", "less"]) { await click(id, "start"); await until(() => n() > 0); await tick(60); out.once[id] = n(); await click("hide"); }
    // Gone while a later step of its wait goes on: it never fires, and nothing is left waiting.
    await click("long", "start"); await days(60); await click("hide"); out.waiting = held.size; await days(100); out.gone = n();
    // `every`: before its first tick, at it, at the second, after the fifth; then stopped.
    for (const [id, ms] of [["eedge", 2147483647], ["eover", 2147483648], ["emonth", 2592000000]]) {
      await click(id);
      const seen = [n()];
      await pass(ms - 1); seen.push(n());
      await pass(1); seen.push(n());
      await pass(ms); seen.push(n());
      await pass(3 * ms + 10); seen.push(n());
      await click("hide"); await pass(2 * ms); seen.push(n());
      out.every[id] = seen;
    }
    await click("enever"); await days(40000); out.every.never = n(); await click("hide");
    await click("eless"); out.every.less = await until(() => n() > 2); await click("hide");
    out.left = held.size;
    out.asked = longest;
    return out;"##;
    let Some(r) = in_page("timers", TIMERS, body) else { return };
    let once = [0, 0, 1, 1];
    let every = [0, 0, 1, 2, 5, 5];
    let want = serde_json::json!({
        "once": { "below": once, "edge": once, "over": once, "month": once, "long": once, "never": 0, "zero": 1, "less": 1 },
        "waiting": 0, "gone": 0,
        "every": { "eedge": every, "eover": every, "emonth": every, "never": 0, "less": true },
        "left": 0, "asked": 2147483647u32, "errors": [],
    });
    assert_eq!(r, want);
}

#[test]
fn a_long_note_stays_until_its_time() {
    let src = r###"component Page() {
    state n = 0
    <div>
        <button #note onclick={() => { n += 1; notify("kept", { seconds: 2592000 }) }}>note</button>
        <button #short onclick={() => { n += 1; notify("soon", { seconds: 0 }) }}>short</button>
        <p #n>{n}</p>
    </div>
}
route GET / = <html><head><title>t</title></head><body><Page/></body></html>
"###;
    let body = r##"const notes = () => [...document.querySelectorAll(".q-toast .q-message")].map((e) => e.textContent).join(",");
    const out = {};
    await click("note"); await until(() => text("n") === "1"); await tick(400); out.shown = notes();
    await click("short"); await until(() => text("n") === "2" && notes() === "kept"); out.other = notes();
    await days(29.9); await tick(400); out.day29 = notes();
    await days(0.2); await until(() => notes() === ""); out.day30 = notes();
    return out;"##;
    let Some(r) = in_page("note", src, body) else { return };
    assert_eq!(r, serde_json::json!({ "shown": "kept", "other": "kept", "day29": "kept", "day30": "", "errors": [] }));
}

// `live({ every })` with a gap over 24.8 days asked again at each change, as if it had none.
#[test]
fn a_long_gap_between_refreshes_is_kept() {
    let src = r###"db.open(":memory:")
db.exec("create table notes (id integer primary key)")
server fn load() = db.one("select count(*) as n from notes").n
server fn add() { db.exec("insert into notes default values") }
component Page() {
    state n = live({ every: "43200m" }, load)
    state m = live(load)
    <div><button #add onclick={() => { add() }}>add</button><p #n>{n}</p><p #m>{m}</p></div>
}
route GET / = <html><head><title>t</title></head><body><Page/></body></html>
"###;
    let body = r##"const out = { first: text("n") };
    // The first change comes after no refresh, and is shown at once; the next ones wait for the gap.
    for (const k of [1, 2, 3]) { $("add").click(); await until(() => text("m") === String(k)); await tick(300); }
    out.kept = [text("n"), text("m")];
    await days(29); await tick(300); out.day29 = text("n");
    await days(2); await until(() => text("n") === "3"); out.day31 = text("n");
    return out;"##;
    let Some(r) = in_page("gap", src, body) else { return };
    assert_eq!(r, serde_json::json!({ "first": "0", "kept": ["1", "3"], "day29": "1", "day31": "3", "errors": [] }));
}

// A gap whose milliseconds no number holds wrapped round to a short one.
#[test]
fn a_gap_too_large_for_a_number_is_refused() {
    let d = support::temp_dir("feedback134-gap-check");
    for (gap, ok) in [("43200m", true), ("307445734561825m", true), ("307445734561826m", false), ("18446744073709551s", true), ("18446744073709552s", false), ("99999999999999999999ms", false)] {
        std::fs::write(d.join("main.qwe"), format!("server fn load() = 1\ncomponent C() {{\n    state x = live({{ every: \"{gap}\" }}, load)\n    <p>{{x}}</p>\n}}\nroute GET / = <html><body><C/></body></html>\n")).unwrap();
        let o = Command::new(quillo()).arg("check").arg(d.join("main.qwe")).output().unwrap();
        let said = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.success(), ok, "{gap}: {said}");
        assert!(ok || said.contains("the least time between refreshes"), "{gap}: {said}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

// A stream that asks for a long wait before the next try (`retry:`) was asked again without a pause.
#[test]
fn a_stream_that_asks_for_a_long_wait_is_given_it() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { return };
            let mut head = Vec::new();
            let mut buf = [0u8; 4096];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                match c.read(&mut buf) {
                    Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            if !head.starts_with(b"GET ") {
                let _ = c.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: *\r\nConnection: close\r\n\r\n");
                continue;
            }
            let k = count.fetch_add(1, Ordering::SeqCst) + 1;
            // A chunked answer cut short: the connection dropped, not the stream's end.
            let event = format!("retry: 2592000000\ndata: {k}\n\n");
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nAccess-Control-Allow-Origin: *\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{event}\r\n", event.len());
            // Read before it is cut: a browser drops what it has not read yet.
            std::thread::sleep(Duration::from_millis(300));
        }
    });
    let src = format!(
        "component Page() {{\n    state n = 0\n    <div><button #go onclick={{() => {{ listen(\"http://127.0.0.1:{port}/s\", (k) => {{ n = k }}) }}}}>go</button><p #n>{{n}}</p></div>\n}}\nroute GET / = <html><head><title>t</title></head><body><Page/></body></html>\n"
    );
    let body = r##"const out = {};
    await click("go"); await until(() => text("n") === "1"); await tick(600); out.soon = text("n");
    await days(29); await tick(300); out.day29 = text("n");
    await days(1); await until(() => text("n") === "2"); await tick(300); out.day30 = text("n");
    return out;"##;
    let Some(r) = in_page("retry", &src, body) else { return };
    assert_eq!(r, serde_json::json!({ "soon": "1", "day29": "1", "day30": "2", "errors": [] }));
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

/// A component with `state` and a button that runs `click` and shows `n` and `show`.
fn page(state: &str, click: &str, show: &str) -> String {
    format!(
        "component Page() {{\n    state n = 0\n{state}    <div><button #go onclick={{() => {{ n += 1; {click} }}}}>{{n}}</button><p #s>{show}</p></div>\n}}\nroute GET / = <html><head><title>t</title></head><body><Page/></body></html>\n"
    )
}

const DEC: &str = "    state d = 1.5m\n";

/// What has code of its own in the browser (the packs of `runtime_file` in src/client.rs), alone
/// and together, and with code that a draw's failure needs or without.
fn programs() -> Vec<(&'static str, String)> {
    vec![
        ("nothing", page("", "", "")),
        ("notify", page("", "notify(\"a\")", "")),
        ("ask", page("", "if ask(\"ok?\") { n = 9 }", "")),
        ("decimal", page(DEC, "d = d + 1.25m", "{d}")),
        ("highlight", page("    state h = \"\"\n", "h = highlight(\"let x = 1\", \"js\")", "{h}")),
        ("all", page("    state d = 1.5m\n    state h = \"\"\n", "d = d + 1.25m; h = highlight(\"let x = 1\", \"js\"); notify(\"a\")", "{d}{h}")),
        ("decimal and a branch", page(DEC, "d = d + 1.25m", "{n > 0 ? <b>{d}</b> : null}")),
        ("notify and a list", page("", "notify(\"a\")", "{for x in [1, n] => <i key={x}>{x}</i>}")),
        ("notify and a child", format!("component Kid(n) {{ <b>{{n}}</b> }}\n{}", page("", "notify(\"a\")", "<Kid {n}/>"))),
    ]
}

/// The page's own files at `port`: the runtime's, each once.
fn runtime_files(port: u16, base: &str) -> Vec<String> {
    let html = support::send(port, "GET", "/", &[], "").body;
    let mut at: Vec<&str> = html.split('"').filter(|u| u.contains("/_quillo/r/") && u.ends_with(".js")).collect();
    at.sort();
    at.dedup();
    assert!(!at.is_empty(), "{html}");
    at.iter()
        .map(|u| {
            let u = u.strip_prefix(base).unwrap_or_else(|| panic!("{u} is not under {base}"));
            let a = support::send(port, "GET", u, &[], "");
            assert_eq!(a.status, 200, "{u}");
            a.body
        })
        .collect()
}

// Q-2191, without a browser: each name a runtime file sets on a line of its own is declared in it,
// and it names a file of failure code only where there is one, which holds none of the page's.
#[test]
fn a_runtime_file_declares_what_it_sets() {
    let d = support::temp_dir("feedback134-files");
    for (name, src) in programs() {
        for base in ["", "/app"] {
            std::fs::write(d.join("main.qwe"), &src).unwrap();
            let (_server, port) = serve(&d, name, if base.is_empty() { &[] } else { &["--base", "/app"] });
            let files = runtime_files(port, base);
            for var in ["RecAt", "ToolsAt", "BASE", "VERSION"] {
                for f in files.iter().filter(|f| f.contains(&format!("{var} = \""))) {
                    let declared = f.split("let ").skip(1).any(|l| l.split(';').next().unwrap().split(',').any(|v| v.split('=').next().unwrap().trim() == var));
                    assert!(declared, "{name} {base}: a file sets {var} and does not declare it");
                }
            }
            let rec: Vec<&str> = files.iter().filter_map(|f| f.split("RecAt = \"").nth(1)).map(|r| r.split('"').next().unwrap()).collect();
            assert!(rec.len() <= 1, "{name}: {rec:?}");
            if matches!(name, "nothing" | "notify" | "decimal" | "highlight") {
                assert!(rec.is_empty(), "{name}: no draw of it can fail in a way that needs more code, and it names {rec:?}");
            }
            for r in rec {
                let a = support::send(port, "GET", r.strip_prefix(base).unwrap(), &[], "");
                assert_eq!(a.status, 200, "{name}: {r}");
                for own in ["B.notify", "B.highlight", "useDec"] {
                    assert!(!a.body.contains(&format!("{own}=")) && !a.body.contains(&format!("function {own}")), "{name}: the failure code's file holds {own}");
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_page_with_any_of_them_starts() {
    for (name, src) in programs() {
        let body = r##"const booted = !!window[Symbol.for("quillo")].booted;
    await click("go"); await until(() => text("go").startsWith("1"), 3000);
    return { booted, n: text("go"), shown: text("s"), note: !!document.querySelector(".q-toast") };"##;
        let Some(r) = in_page(&name.replace(' ', "-"), &src, body) else { return };
        let notes = matches!(name, "notify" | "all" | "notify and a list" | "notify and a child");
        let shown = match name {
            "decimal" | "decimal and a branch" => "2.75",
            "notify and a list" => "11",
            "notify and a child" => "1",
            _ => "",
        };
        assert_eq!((&r["booted"], &r["n"], &r["note"], &r["errors"]), (&true.into(), &"1".into(), &notes.into(), &serde_json::json!([])), "{name}: {r}");
        let s = r["shown"].as_str().unwrap();
        assert!(if matches!(name, "highlight" | "all") { s.contains("let") } else { s == shown }, "{name}: {r}");
    }
}

// The failure code's file, where a pack is there too: a draw that fails is made again once what it
// read changes, with the pack's values in it.
#[test]
fn a_failed_draw_beside_a_pack_recovers() {
    let src = page(DEC, "d = d + 1.25m; notify(\"a\")", "{n > 0 ? <b>{6 % (n - 1)} {d}</b> : <i>none</i>}");
    let body = r##"const out = {};
    await click("go"); out.said = await until(() => window.__quilloErrors.length > 0, 5000);
    await click("go"); await until(() => text("s") === "0 4.00"); out.back = text("s");
    window.__quilloErrors = [];
    return out;"##;
    let Some(r) = in_page("recover", &src, body) else { return };
    assert_eq!(r, serde_json::json!({ "back": "0 4.00", "said": true, "errors": [] }));
}
