//! Component forms in a real browser: headless Chrome loads a program from
//! tests/client_pages, whose script clicks and records what it saw. Skipped
//! when no Chrome is found (set QUILLO_CHROME to point at one).

mod support;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn chrome() -> Option<PathBuf> {
    support::chrome()
}

fn node_ready() -> bool {
    support::node_check()
}

/// Serves `app` from tests/client_pages, loads `path`, runs `script` in the
/// page and gives what it stored in `data-result`.
fn run_page(chrome: &Path, app: &str, path: &str, script: &str) -> Value {
    // One Chrome at a time: several at once overload small machines.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    // The system picks the port and the server says which: a port picked here could be taken by
    // another process before the server bound it (a shown bug in the test; branch security).
    let mut server = support::Guard::new(
        Command::new(env!("CARGO_BIN_EXE_quillo"))
            .arg("run")
            .arg(root.join("client_pages").join(app))
            .args(["--port", "0"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let port = support::port_in_stderr(&mut server.0, app, Instant::now() + Duration::from_secs(10));
    let profile = std::env::temp_dir().join(format!("quillo-chrome-pages-{}-{}", std::process::id(), port));
    let out = Command::new("node")
        .arg(root.join("browser/run.js"))
        .arg(chrome)
        .arg(format!("http://127.0.0.1:{}{}", port, path))
        .arg(&profile)
        .arg("60000")
        .arg(root.join("client_pages").join(script))
        .output()
        .expect("node");
    drop(server);
    let _ = std::fs::remove_dir_all(&profile);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout)))
}

#[test]
fn the_rarer_component_forms_work_in_a_page() {
    let Some(chrome) = chrome().filter(|_| node_ready()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let r = run_page(&chrome, "forms.qwe", "/", "forms.js");
    assert_eq!(r["exception"], Value::Null, "{}", r);
    // `<Tried>`'s body gives its `int("x")?` error once clicked: shown, it shows nothing and is said
    // in the console (FEEDBACK81.md, Q-1272, decided; branch feedback72-81).
    assert_eq!(r["errors"], json!(["an error no statement took, shown in <Tried> as nothing: internal error (give a value for it with `??`, or show something else with `is_err` or `match`)"]), "{}", r);
    assert_eq!(r["late"], "late 0");
    assert_eq!(r["lateAfter"], "late 1");
    assert_eq!(r["earlyAfter"], "early 2");
    assert_eq!(r["lateGone"], true);
    assert_eq!(r["tried"], "42");
    assert_eq!(r["triedAfter"], Value::Null);
    assert_eq!(r["counted"], "2");
    assert_eq!(r["countedAfter"], "3");
    assert_eq!(r["parts"], "1-2");
    assert_eq!(r["partsAfter"], "2-2");
    // Here, the span itself: for what it holds, see the test after this one.
    assert_ne!(r["flag"], Value::Null);
    assert_eq!(r["bare"], true);
    assert_eq!(r["noclass"], "");
    assert_eq!(r["inblock"], "single");
    assert_eq!(r["guarded"], "one");
    assert_eq!(r["guardedAfter"], "many 2");
    assert_eq!(r["rows"], 1);
    assert_eq!(r["rowsAfter"], json!(["one:Mam", "two:MbmcmM"]));
    assert_eq!(r["counts"], json!(["1.M", "1.M"]));
    assert_eq!(r["nested"], json!(["big.M.M"]));
    assert_eq!(r["titles"], json!(["am.m", "bm.m", "cm.m"]));
    assert_eq!(r["fieldfn"], "A");
    assert_eq!(r["propfn"], "b?");
    assert_eq!(r["localfn"], "11");
    assert_eq!(r["itemfn"], "2");
    assert_eq!(r["letcalls"], "6");
}

#[test]
fn true_as_a_child_is_the_same_text_in_the_browser() {
    let Some(chrome) = chrome().filter(|_| node_ready()) else { return };
    let r = run_page(&chrome, "forms.qwe", "/", "forms.js");
    // Nothing, as on the server, as in React (FEEDBACK48.md, Q-564; branch main), where Q-118
    // had both show "true".
    assert_eq!(r["flag"], "");
}

#[test]
fn core_and_feature_parts_split_across_routes_in_chrome() {
    use std::io::{Read, Write};
    let Some(chrome) = chrome().filter(|_| node_ready()) else { return };
    let d = support::temp_dir("core-parts-split");
    let app = "component Plain() {\n    state n = 0\n    <button id=\"p\" onclick={() => { n += 1 }}>{str(n)}</button>\n}\ncomponent MoneyBox() {\n    state x = dec(\"1.25\")\n    <button id=\"m\" onclick={() => { x = x + dec(\"0.75\") }}>{str(x)}</button>\n}\nroute GET / = <html><body><Plain/></body></html>\nroute GET /money = <html><body><MoneyBox/></body></html>\n";
    std::fs::write(d.join("main.qwe"), app).unwrap();
    let probe = d.join("probe.js");
    std::fs::write(&probe, "(async () => {\n  const out = { exception: null, errors: [] };\n  const tick = (ms = 40) => new Promise(r => setTimeout(r, ms));\n  try {\n    const b = document.querySelector('#p, #m');\n    out.id = b.id;\n    out.before = b.textContent;\n    b.click();\n    for (let i = 0; i < 200 && !(window[Symbol.for('quillo')] || {}).booted; i++) await tick(30);\n    await tick(80);\n    if (b.textContent === out.before) { b.click(); await tick(80); }\n    out.after = b.textContent;\n    out.errors = window.__quilloErrors || [];\n  } catch (e) { out.exception = String(e && e.stack || e); }\n  document.body.setAttribute('data-result', JSON.stringify(out));\n})();\n").unwrap();

    let mut server = support::Guard::new(
        Command::new(env!("CARGO_BIN_EXE_quillo"))
            .arg("run")
            .arg(d.join("main.qwe"))
            .args(["--port", "0"])
            .env_remove("QUILLO_RUNTIME_COVERAGE")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let port = support::port_in_stderr(&mut server.0, "core-parts", Instant::now() + Duration::from_secs(10));
    let get = |path: &str| {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).unwrap();
        raw
    };
    let html_plain = get("/");
    let html_money = get("/money");
    let count_r = |html: &str| html.matches("/_quillo/r/").count();
    assert_eq!(count_r(&html_plain), 1, "plain route loaded extra runtime part: {html_plain}");
    assert_eq!(count_r(&html_money), 2, "money route did not split dec/money part: {html_money}");

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    for (route, expected_id, before, after) in [("/", "p", "0", "1"), ("/money", "m", "1.25", "2.00")] {
        let profile = std::env::temp_dir().join(format!("quillo-chrome-split-{}-{}", std::process::id(), expected_id));
        let out = Command::new("node")
            .arg(root.join("browser/run.js"))
            .arg(&chrome)
            .arg(format!("http://127.0.0.1:{}{}", port, route))
            .arg(&profile)
            .arg("60000")
            .arg(&probe)
            .output()
            .expect("node");
        let _ = std::fs::remove_dir_all(&profile);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["exception"], Value::Null, "{v}");
        assert_eq!(v["errors"], json!([]), "{v}");
        assert_eq!(v["id"], expected_id, "{v}");
        assert_eq!(v["before"], before, "{v}");
        assert_eq!(v["after"], after, "{v}");
    }
}
