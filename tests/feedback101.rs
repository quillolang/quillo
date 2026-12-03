//! Regression tests for FEEDBACK101 (Q-1520..Q-1525): unquoted dotted names in `js(...)` / `js_new(...)`.

mod support;

use quillo::check::{check_source, Severity};
use quillo::Interp;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn check_src(src: &str) -> Vec<(Severity, String)> {
    check_source(src, "case.qwe", Path::new("."))
        .diagnostics
        .into_iter()
        .map(|d| (d.severity, d.message))
        .collect()
}

fn errors_and_warnings(src: &str) -> Vec<(Severity, String)> {
    check_src(src).into_iter().filter(|(s, _)| *s != Severity::Hint).collect()
}

fn node_available() -> bool {
    support::node_check()
}

#[test]
fn q1520_unquoted_js_and_js_new_compile_like_quoted_and_run_on_both_sides() {
    let unquoted = r##"
component Theme() {
    state dark = false
    let w = js(window.innerWidth)
    let fmt = js_new(Intl.DateTimeFormat, "en")
    let id = js(crypto.randomUUID)
    let ok = js(confirm, "Ready?")
    <button @click={() => {
        dark = !dark
        js(localStorage.setItem, "theme", dark ? "dark" : "light")
        js(document.querySelector, "#x").focus()
        dark | js(console.log)
    }}>{w ?? ""}{str(fmt != null)}{str(id != null)}{str(ok != null)}</button>
}
route GET / = <html><body><Theme/></body></html>
"##;
    let errs: Vec<_> = errors_and_warnings(unquoted).into_iter().filter(|(s, _)| *s == Severity::Error).collect();
    assert!(errs.is_empty(), "{:#?}", errs);

    // State-initialized unquoted calls + event handlers produce zero diagnostics (no errors or warnings).
    let clean = r##"
component Theme() {
    state dark = false
    state wide = js(window.innerWidth)
    state fmt = js_new(Intl.DateTimeFormat, "en")
    state uid = js(crypto.randomUUID)
    <button @click={() => {
        dark = !dark
        js(localStorage.setItem, "theme", dark ? "dark" : "light")
        js(document.querySelector, "#x").focus()
        "saved" | js(console.log)
        js("$.ajax", "/ping")
    }}>{wide ?? ""}{str(fmt != null)}{uid ?? ""}</button>
}
route GET / = <html><body><Theme/></body></html>
"##;
    let diags = errors_and_warnings(clean);
    assert!(diags.is_empty(), "{:#?}", diags);

    // Byte-for-byte identical JS output between quoted and unquoted forms.
    let q_src = "fn __t() {\n    let a = js(\"Math.max\", 2, 9)\n    let b = js(\"window.innerWidth\")\n    let c = js_new(\"URLSearchParams\", { page: \"2\" })\n    let d = \"hi\" | js(\"logApi.log\")\n    [a, b, js(\"String\", c), d]\n}\n";
    let u_src = "fn __t() {\n    let a = js(Math.max, 2, 9)\n    let b = js(window.innerWidth)\n    let c = js_new(URLSearchParams, { page: \"2\" })\n    let d = \"hi\" | js(logApi.log)\n    [a, b, js(String, c), d]\n}\n";
    let mut it_q = Interp::new(".");
    it_q.load_source(q_src, "q.qwe").unwrap();
    let mut it_u = Interp::new(".");
    it_u.load_source(u_src, "u.qwe").unwrap();
    let js_q = quillo::client::test_script(&it_q, "__t").unwrap();
    let js_u = quillo::client::test_script(&it_u, "__t").unwrap();
    assert_eq!(js_u, js_q);

    // Called on the server, outside a component, `js` is an error, without evaluating unquoted
    // browser globals: it gave null without a word (FEEDBACK108.md, Q-1650, the user's decision;
    // branch feedback107-109).
    let s_res = match it_u.call(&quillo::value::lookup(&it_u.globals, "__t").unwrap(), vec![], 0) {
        Err(quillo::interp::Ctrl::Error(e)) => e.to_string(),
        Ok(v) | Err(quillo::interp::Ctrl::Return(v)) => panic!("no error: {}", v.repr()),
        Err(quillo::interp::Ctrl::Reply(_)) => panic!("unexpected reply"),
    };
    assert_eq!(s_res, "line 2: `js` calls the browser's JavaScript, and this code runs on the server: call it in a component's event handler or @mount");

    if node_available() {
        let prelude = "globalThis.window = { innerWidth: 1024 }; globalThis.logApi = { log: (x) => 'logged:' + x };";
        let out = support::node(&format!("{}\n{}\n", prelude, js_u)).unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let got = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert_eq!(got, "[9, 1024, \"page=2\", \"logged:hi\"]");
    }
}

#[test]
fn q1521_q1523_clashes_and_blocked_paths_fail_cleanly() {
    // Local variable sharing root name -> Q-1523 error.
    let d1 = errors_and_warnings("component C() {\n    let localStorage = { setItem: (k, v) => k }\n    <button @click={() => { js(localStorage.setItem, \"a\", \"b\") }}>x</button>\n}\n");
    assert_eq!(d1.len(), 1, "{:#?}", d1);
    assert_eq!(d1[0].0, Severity::Error);
    assert!(d1[0].1.contains("your variable") && d1[0].1.contains("js(\"localStorage.setItem\", ...)"), "{}", d1[0].1);

    // Function variable holding a name -> Q-100 / Q-1521 single error.
    let d2 = errors_and_warnings("component C() {\n    let name = \"Math.max\"\n    <button @click={() => { js(name, 1, 2) }}>x</button>\n}\n");
    assert_eq!(d2.len(), 1, "{:#?}", d2);
    assert!(d2[0].1.contains("`js` needs the name of what it calls written out"), "{}", d2[0].1);

    // Top-level function clash -> error.
    let d3 = errors_and_warnings("fn helper() = 1\ncomponent C() {\n    <button @click={() => { js(helper) }}>x</button>\n}\n");
    assert!(d3.iter().any(|(s, m)| *s == Severity::Error && m.contains("helper") && m.contains("your variable")), "{:#?}", d3);

    // Quillo module clash (except browser `crypto`) -> error.
    let d4 = errors_and_warnings("component C() {\n    <button @click={() => { js(math.sqrt, 4) }}>x</button>\n}\n");
    assert!(d4.iter().any(|(s, m)| *s == Severity::Error && m.contains("a Quillo module")), "{:#?}", d4);

    // Blocked dangerous globals and `.bind` warning match quoted form.
    for bad in ["js(eval, \"1\")", "js(Function, \"return 1\")", "js(window.eval, \"1\")", "js(Reflect.set, {})"] {
        let src = format!("component C() {{\n    <button @click={{() => {{ {} }}}}>x</button>\n}}\n", bad);
        let d = errors_and_warnings(&src);
        assert!(d.iter().any(|(s, _)| *s == Severity::Error), "{}: {:#?}", bad, d);
    }
    let warn_bind = errors_and_warnings("component C() {\n    <button @click={() => { js(console.log.bind) }}>x</button>\n}\n");
    assert_eq!(warn_bind.len(), 1, "{:#?}", warn_bind);
    assert_eq!(warn_bind[0].0, Severity::Warning);
    assert!(warn_bind[0].1.contains("Function's `bind`"), "{}", warn_bind[0].1);

    // Client compiler directly also enforces variable/blocked checks even without check_source().
    let mut it = Interp::new(".");
    let err = it.load_source("component C() {\n    let localStorage = {}\n    <button @click={() => { js(localStorage.setItem, \"a\", \"b\") }}>x</button>\n}\n", "c.qwe");
    assert!(err.is_err());
}

#[test]
fn q1524_client_libraries_and_modules_work_inside_js_and_js_new() {
    let src = r#"
client "https://cdn.example/confetti.js" use confetti
client "https://cdn.example/chart.js" use Chart as C
client module "https://cdn.example/three.mjs" use * as THREE

component Canvas() {
    state s = null
    <canvas @mount={(el) => {
        js(confetti, { particleCount: 5 })
        s = js_new(C, el, { type: "line" })
        let scene = js_new(THREE.Scene)
        js(console.log, scene, s)
    }}/>
}
route GET / = <html><body><Canvas/></body></html>
"#;
    let all = check_src(src);
    let non_hint: Vec<_> = all.iter().filter(|(s, _)| *s != Severity::Hint).collect();
    assert!(non_hint.is_empty(), "{:#?}", non_hint);
    assert!(all.iter().any(|(s, m)| *s == Severity::Hint && m.contains("confetti(...)")), "{:#?}", all);
    assert!(all.iter().any(|(s, m)| *s == Severity::Hint && m.contains("C.new(...)")), "{:#?}", all);

    let mut it = Interp::new(".");
    it.load_source(src, "libs.qwe").unwrap();
    let pb = quillo::client::bundle_for(&it, &["Canvas".into()], None).unwrap();
    assert!(pb.libs.iter().any(|l| l.contains("confetti.js")), "{:?}", pb.libs);
    assert!(pb.libs.iter().any(|l| l.contains("chart.js")), "{:?}", pb.libs);
    assert!(pb.js.contains("https://cdn.example/three.mjs"), "{}", pb.js);
    assert!(pb.js.contains("B.js(\"confetti\""), "{}", pb.js);
    assert!(pb.js.contains("B.js_new(\"Chart\""), "{}", pb.js);
    assert!(pb.js.contains("B.js_new(\"THREE.Scene\")"), "{}", pb.js);
}

#[test]
fn q1522_typos_warn_and_lsp_completes_browser_globals() {
    for src in [
        "component C() {\n    <button @click={() => { js(localStorag.setItem, \"k\", \"v\") }}>x</button>\n}\n",
        "component C() {\n    <button @click={() => { js(\"localStorag.setItem\", \"k\", \"v\") }}>x</button>\n}\n",
    ] {
        let d = errors_and_warnings(src);
        assert_eq!(d.len(), 1, "{}: {:#?}", src, d);
        assert_eq!(d[0].0, Severity::Warning);
        assert!(d[0].1.contains("did you mean `localStorage`"), "{}", d[0].1);
    }

    // Custom page script globals (non-typos) produce zero warnings.
    assert!(errors_and_warnings("component C() {\n    <button @click={() => { js(todoApp.showLeft, 1) }}>x</button>\n}\n").is_empty());

    // LSP completion inside `js(loc` and `js_new(Ch`.
    let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let send = |c: &mut std::process::Child, msg: Value| {
        let body = msg.to_string();
        let stdin = c.stdin.as_mut().unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
        stdin.flush().unwrap();
    };
    let req = |c: &mut std::process::Child, out: &mut BufReader<std::process::ChildStdout>, id: u64, method: &str, params: Value| -> Value {
        send(c, json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                out.read_line(&mut line).unwrap();
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some(v) = line.strip_prefix("Content-Length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut buf = vec![0; len];
            out.read_exact(&mut buf).unwrap();
            let m: Value = serde_json::from_slice(&buf).unwrap();
            if m.get("id") == Some(&json!(id)) {
                return m["result"].clone();
            }
        }
    };

    let _ = req(&mut child, &mut out, 1, "initialize", json!({ "capabilities": {} }));
    send(&mut child, json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
    let dir = support::temp_dir("fb101-lsp");
    let file = dir.join("app.qwe");
    let text = "client \"https://cdn.example/chart.js\" use Chart\ncomponent C() {\n    <button @click={() => {\n        js(loc\n        js_new(Ch\n    }}>x</button>\n}\n";
    std::fs::write(&file, text).unwrap();
    let uri = format!("file://{}", file.canonicalize().unwrap().display());
    send(&mut child, json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": { "uri": uri, "languageId": "quillo", "version": 1, "text": text } } }));

    let c1 = req(&mut child, &mut out, 2, "textDocument/completion", json!({ "textDocument": { "uri": uri }, "position": { "line": 3, "character": 14 } }));
    let labels1: Vec<&str> = c1.as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect();
    assert!(labels1.contains(&"localStorage") && labels1.contains(&"location"), "{:?}", labels1);

    let c2 = req(&mut child, &mut out, 3, "textDocument/completion", json!({ "textDocument": { "uri": uri }, "position": { "line": 4, "character": 17 } }));
    let labels2: Vec<&str> = c2.as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect();
    assert!(labels2.contains(&"Chart"), "{:?}", labels2);

    let _ = req(&mut child, &mut out, 4, "shutdown", Value::Null);
    send(&mut child, json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }));
    assert!(child.wait().unwrap().success());
}
