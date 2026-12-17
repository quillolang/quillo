//! FEEDBACK132.md, Q-2172 (branch feedback132): the functions written in a block name each other
//! whatever their order, as the server and a real browser run them. What `quillo check` says of
//! them is in tests/feedback132.rs.

mod support;

use std::path::{Path, PathBuf};

fn dir(name: &str, src: &str) -> PathBuf {
    let d = support::temp_dir(&format!("f132-{}", name));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    d
}

/// One test at a time drives Chrome or times a compile: on CI's machine several Chromes beside a
/// long compile left a page no time to start in its 30 seconds (a different one in each run).
fn turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn in_chrome(chrome: &Path, url: &str, script: &str) -> serde_json::Value {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let d = support::temp_dir("f132-chrome");
    std::fs::write(d.join("t.js"), script).unwrap();
    let out = std::process::Command::new("node").arg(root.join("browser/run.js")).arg(chrome).arg(url).arg(d.join("profile")).arg("30000").arg(d.join("t.js")).output().expect("node");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout)))
}

/// The page's own JavaScript, as a visitor's browser is sent it.
fn bundle(port: u16) -> String {
    let page = support::send(port, "GET", "/", &[], "").body;
    let at = page.find("/_quillo/b/").unwrap_or_else(|| panic!("no bundle: {}", page));
    let path: String = page[at..].chars().take_while(|c| !"\"'> ".contains(*c)).collect();
    support::send(port, "GET", &path, &[], "").body
}

const PLAIN: &str = r#"
fn helper() {
    return "top"
}

fn places() {
    fn first() {
        return second() + "," + helper()
    }
    fn second() {
        return "second"
    }
    fn helper() {
        return "own"
    }
    return first()
}

fn even_of(n) {
    fn even(k) {
        return k == 0 ? "even" : odd(k - 1)
    }
    fn odd(k) {
        return k == 0 ? "odd" : even(k - 1)
    }
    return even(n)
}

fn through() {
    fn a() {
        let g = () => b(1)
        fn inner() {
            return g() + b(2)
        }
        return inner() + 3.b()
    }
    fn b(x) {
        return x * 10
    }
    return a()
}

// The inner block's `helper` is not made yet at its first call: the one around is called, which
// is written below too.
fn shadow() {
    fn f() {
        let got = helper()
        fn helper() {
            return "inner"
        }
        return got + "/" + helper()
    }
    fn helper() {
        return "outer"
    }
    return f()
}

fn all_of() {
    return [places(), even_of(7), even_of(40), through(), shadow()] | join(" ")
}

component Same() {
    state out = "-"
    <button id="same" onclick={() => { out = all_of() }}>{out}</button>
}

route GET / = <html><body><p id="server">{all_of()}</p><Same/></body></html>
"#;

// The same answers from the server, and from the same functions in the browser.
#[test]
fn q2172_functions_in_any_order_answer_alike_on_both_sides() {
    let _turn = turn();
    let want = "second,own odd even 60 outer/inner";
    let d = dir("plain", PLAIN);
    let s = support::serve(&d.join("main.qwe"), &[]);
    let page = support::send(s.port, "GET", "/", &[], "").body;
    assert!(page.contains(&format!("<p id=\"server\">{}</p>", want)), "{}", page);
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping the browser half: no Chrome");
        return;
    };
    let script = r#"(async () => {
  const tick = (ms) => new Promise((r) => setTimeout(r, ms));
  const b = document.getElementById("same");
  for (let i = 0; i < 300 && b.textContent === "-"; i++) { b.click(); await tick(30); }
  document.body.dataset.result = JSON.stringify({ out: b.textContent, errors: window.__quilloErrors });
})();"#;
    let r = in_chrome(&chrome, &format!("http://127.0.0.1:{}/", s.port), script);
    assert_eq!(r, serde_json::json!({ "out": want, "errors": [] }));
}

/// Components that wait on the server, each written twice: its functions as they call each
/// other (`Fwd`), and each below what it calls (`Old`), the order that has always worked.
fn waiting() -> String {
    let go = "    fn go() {\n        load()\n        msg = \"done\"\n    }\n";
    let row = "    fn row(x) {\n        return <li>{x}</li>\n    }\n";
    let load = "    fn load() {\n        n = twice(n + 1)\n    }\n";
    let load_of = |name: &str, fns: &str| format!("component {0}() {{\n    state n = 0\n    state msg = \"\"\n{1}    <div id=\"{0}\"><button onclick={{go}}>go</button><ul>{{row(n)}}</ul><i>{{msg}}</i></div>\n}}\n", name, fns);
    // A chain, its functions in no order, the last of which waits.
    let link = |i: usize| if i < 11 { format!("    fn f{}() {{\n        return f{}() + 1\n    }}\n", i, i + 1) } else { "    fn f11() {\n        return twice(5)\n    }\n".to_string() };
    let chain = |name: &str, order: &[usize]| format!("component {0}() {{\n    state n = 0\n{1}    <div id=\"{0}\"><button onclick={{() => {{ n = f0() }}}}>go</button><ul>{{n}}</ul></div>\n}}\n", name, order.iter().map(|i| link(*i)).collect::<String>());
    // The answer reaches the state through two functions of the handler's: the latest call is
    // the one shown, whichever answers last (FEEDBACK55.md, Q-800).
    let (a, b) = ("        fn a() {\n            return b()\n        }\n", "        fn b() {\n            return r\n        }\n");
    let late = |name: &str, fns: &str| format!("component {0}() {{\n    state n = \"\"\n    fn pick(x, ms) {{\n        let r = late(x, ms)\n{1}        n = a()\n    }}\n    <div id=\"{0}\"><button onclick={{() => {{ pick(\"old\", 600) }}}}>1</button><button onclick={{() => {{ pick(\"new\", 1) }}}}>2</button><ul>{{n}}</ul></div>\n}}\n", name, fns);
    // A `state`'s first value, worked out in a block of its own; a handler's functions inside it;
    // and, in the handler of a button another function makes, one called on a value, beside one
    // that does not wait and one of the program's.
    let (top, low) = ("        fn a() {\n            return b() + 1\n        }\n", "        fn b() {\n            return twice(5)\n        }\n");
    let first = |name: &str, fns: &str| format!("component {0}() {{\n    state n = {{\n{1}        a()\n    }}\n    <div id=\"{0}\"><button>go</button><ul>{{n}}</ul></div>\n}}\n", name, fns);
    let inner = |name: &str, fns: &str| format!("component {0}() {{\n    state n = 0\n    fn go() {{\n{1}        n = a()\n    }}\n    <div id=\"{0}\"><button onclick={{go}}>go</button><ul>{{n}}</ul></div>\n}}\n", name, fns);
    let (on, plain, dbl) = ("    fn press() {\n        return <button onclick={() => { n = 5.dbl() + plain() + [1, 2].len() * 5 }}>go</button>\n    }\n    fn sum() {\n        return plain() + ten()\n    }\n", "    fn plain() {\n        return 1\n    }\n", "    fn dbl(x) {\n        return twice(x)\n    }\n");
    let value = |name: &str, fns: &str| format!("component {0}() {{\n    state n = 0\n{1}    <div id=\"{0}\">{{press()}}<ul>{{n}}</ul><b>{{sum()}}</b></div>\n}}\n", name, fns);
    [
        "fn ten() {\n    return 10\n}\nserver fn twice(x) {\n    return x * 2\n}\nserver fn late(x, ms) {\n    sleep(ms)\n    return x\n}\n".to_string(),
        load_of("LoadFwd", &format!("{}{}{}", go, row, load)),
        load_of("LoadOld", &format!("{}{}{}", load, row, go)),
        chain("ChainFwd", &[7, 0, 11, 3, 9, 1, 5, 10, 2, 8, 4, 6]),
        chain("ChainOld", &[11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0]),
        late("LateFwd", &format!("{}{}", a, b)),
        late("LateOld", &format!("{}{}", b, a)),
        first("FirstFwd", &format!("{}{}", top, low)),
        first("FirstOld", &format!("{}{}", low, top)),
        inner("InnerFwd", &format!("{}{}", top, low)),
        inner("InnerOld", &format!("{}{}", low, top)),
        value("ValueFwd", &format!("{}{}{}", on, plain, dbl)),
        value("ValueOld", &format!("{}{}{}", dbl, plain, on)),
        "route GET / = <html><body><FirstFwd/><FirstOld/><InnerFwd/><InnerOld/><ValueFwd/><ValueOld/><LoadFwd/><LoadOld/><ChainFwd/><ChainOld/><LateFwd/><LateOld/></body></html>\n".to_string(),
    ]
    .concat()
}

#[test]
fn q2172_a_function_that_waits_may_be_written_below_its_callers() {
    let _turn = turn();
    let d = dir("waiting", &waiting());
    let s = support::serve(&d.join("main.qwe"), &[]);
    // What each twin is sent: as many templates and waits, whatever the order.
    let js = bundle(s.port);
    let part = |name: &str| {
        let at = js.find(&format!("W.component(\"{}\"", name)).unwrap_or_else(|| panic!("no {}: {}", name, js));
        js[at..].split("W.component(").nth(1).unwrap().to_string()
    };
    for kind in ["Load", "Chain", "Late", "First", "Inner", "Value"] {
        let (f, o) = (part(&format!("{}Fwd", kind)), part(&format!("{}Old", kind)));
        for piece in ["async function", "await ", "W.block(", "W.call("] {
            assert_eq!(f.matches(piece).count(), o.matches(piece).count(), "{} of {}:\n{}\n{}", piece, kind, f, o);
        }
        assert!(f.contains("await "), "{}: {}", kind, f);
    }
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping the browser half: no Chrome");
        return;
    };
    let script = r##"(async () => {
  const tick = (ms) => new Promise((r) => setTimeout(r, ms));
  for (let i = 0; i < 300 && !(window[Symbol.for("quillo")] || {}).booted; i++) await tick(30);
  const el = (c, q) => document.querySelector("#" + c + " " + q), text = (c, q) => el(c, q).textContent;
  const all = ["FirstFwd", "FirstOld", "InnerFwd", "InnerOld", "ValueFwd", "ValueOld", "LoadFwd", "LoadOld", "ChainFwd", "ChainOld", "LateFwd", "LateOld"];
  for (const c of all) el(c, "button").click();
  await tick(60);
  for (const c of ["LateFwd", "LateOld"]) document.querySelectorAll("#" + c + " button")[1].click();
  for (let i = 0; i < 300 && all.some((c) => ["", "0"].includes(text(c, "ul"))); i++) await tick(30);
  await tick(1500);
  const out = {};
  for (const c of all) out[c] = text(c, "ul") + (el(c, "i") ? " " + text(c, "i") : "");
  document.body.dataset.result = JSON.stringify({ out, errors: window.__quilloErrors });
})();"##;
    let r = in_chrome(&chrome, &format!("http://127.0.0.1:{}/", s.port), script);
    let want = serde_json::json!({ "FirstFwd": "11", "FirstOld": "11", "InnerFwd": "11", "InnerOld": "11", "ValueFwd": "21", "ValueOld": "21", "LoadFwd": "2 done", "LoadOld": "2 done", "ChainFwd": "21", "ChainOld": "21", "LateFwd": "new", "LateOld": "new" });
    assert_eq!(r, serde_json::json!({ "out": want, "errors": [] }));
}

// A name nothing defines in a local `fn` is said by the browser's compile, which a program not
// checked meets, in the words it had, whether or not another `fn` waits for its line.
#[test]
fn q2172_the_compilers_own_error_in_a_local_fn_is_as_it_was() {
    for src in ["component A() {\n    fn a() {\n        return nope()\n    }\n    fn b() {\n        return a()\n    }\n    <p>{b()}</p>\n}\n", "component A() {\n    fn b() {\n        return a()\n    }\n    fn a() {\n        return nope()\n    }\n    <p>{b()}</p>\n}\n"] {
        let mut it = quillo::interp::Interp::new(".");
        let said = match it.load_source(src, "t.qwe") {
            Err(e) => e.to_string(),
            Ok(_) => quillo::client::bundle(&it).err().map(|e| e.to_string()).unwrap_or_default(),
        };
        assert!(said.contains("unknown name `nope`"), "{:?}\n{}", said, src);
    }
}

const CROSSING: &str = r#"server fn late(x, ms) {
    sleep(ms)
    return x
}

component Two() {
    state v = "-"
    fn slow() {
        let r = late("slow", 400)
        v = r
    }
    fn quick() {
        let r = late("quick", 1)
        v = r
    }
    <div>
        <button id="slow" onclick={slow}>slow</button>
        <button id="quick" onclick={quick}>quick</button>
        <button id="clear" onclick={() => { v = "cleared" }}>clear</button>
        <button id="own" onclick={() => {
            let r = late("own", 1)
            v = r
        }}>own</button>
        <p id="v">{v}</p>
    </div>
}

route GET / = <html><body><Two/></body></html>
"#;

// Q-2171 (decided 2026-12-17): under `--watch`, a set with an answer that gives way to another
// function's call says so in the console, once for each two functions. Not where the same
// function was called again, which the rule is for, nor where a plain set came since; and a page
// without `--watch` is sent none of it. What the page shows is the latest call's, as before.
#[test]
fn q2171_a_set_that_gives_way_to_another_functions_call_says_so_under_watch() {
    let _turn = turn();
    let d = dir("crossing", CROSSING);
    let plain = support::serve(&d.join("main.qwe"), &[]);
    let js = bundle(plain.port);
    // (Its own code; the runtime around it goes out as written while its coverage is measured.)
    let own = &js[js.find("W.component(\"Two\"").expect("the component")..];
    assert!(own.contains("W.to(") && !own.contains("W.gave") && !own.contains("W.claims"), "{}", own);
    if std::env::var_os("QUILLO_RUNTIME_COVERAGE").is_none() {
        assert!(!js.contains("made a call since") && !js.contains("Gave"), "{}", js);
    }
    let s = support::serve_with(&d.join("main.qwe"), &["--watch"]);
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping the browser half: no Chrome");
        return;
    };
    let script = r##"(async () => {
  const tick = (ms) => new Promise((r) => setTimeout(r, ms)), said = [], info = console.info;
  console.info = (...a) => { said.push(a.join(" ")); info.apply(console, a); };
  for (let i = 0; i < 300 && !(window[Symbol.for("quillo")] || {}).booted; i++) await tick(30);
  const v = () => document.getElementById("v").textContent, out = [];
  // Each pair pressed one after the other, and the slow one's answer let come.
  for (const [a, b] of [["slow", "quick"], ["slow", "quick"], ["slow", "slow"], ["slow", "clear"], ["slow", "own"], ["quick"]]) {
    const had = said.length;
    document.getElementById(a).click();
    await tick(120);
    if (b) document.getElementById(b).click();
    await tick(900);
    out.push([a, b || "", v(), said.slice(had).filter((x) => x.includes("the latest call wins"))]);
  }
  document.body.dataset.result = JSON.stringify({ out, errors: window.__quilloErrors });
})();"##;
    let r = in_chrome(&chrome, &format!("http://127.0.0.1:{}/", s.port), script);
    let line = |by: &str| {
        format!("quillo: `v = …` in `slow` (FILE:10) was not made: {} made a call since, and the latest call wins. To make it whatever other functions do, hand the answer to a helper that sets it (\"Two functions, one state\" in the guide)", by)
    };
    // (The file as the server's log names it, whose folder is the test's.)
    let file = d.join("main.qwe").display().to_string();
    let file = std::fs::canonicalize(&file).map_or(file, |p| p.display().to_string());
    let got: serde_json::Value = serde_json::from_str(&r["out"].to_string().replace(serde_json::json!(file).as_str().unwrap(), "FILE")).unwrap();
    let want = serde_json::json!([
        ["slow", "quick", "quick", [line("`quick`")]],
        ["slow", "quick", "quick", []],
        ["slow", "slow", "slow", []],
        ["slow", "clear", "cleared", []],
        ["slow", "own", "own", [line("the function at FILE:21")]],
        ["quick", "", "quick", []],
    ]);
    assert_eq!(got, want);
    assert_eq!(r["errors"], serde_json::json!([]));
}

// What names the two functions is in a `--watch` page's code, with no line: one added above the
// component changes none of it, so hot reload leaves the component as it is (FEEDBACK54.md, Q-688).
// (Functions with no name: one with a name says its line to a call with the wrong arguments.)
#[test]
fn q2171_a_line_added_above_leaves_the_code_as_it_was() {
    let _turn = turn();
    let button = |x: &str| format!("        <button onclick={{() => {{\n            let r = late(\"{x}\", 1)\n            v = r\n        }}}}>{x}</button>\n");
    let src = format!("server fn late(x, ms) {{\n    sleep(ms)\n    return x\n}}\n\ncomponent Two() {{\n    state v = \"-\"\n    <div>\n{}{}        <p>{{v}}</p>\n    </div>\n}}\n\nroute GET / = <html><body><Two/></body></html>\n", button("a"), button("b"));
    let d = dir("above", &src);
    let ids = || {
        let s = support::serve_with(&d.join("main.qwe"), &["--watch"]);
        let js = bundle(s.port);
        let at = js.find(".ids = ").unwrap_or_else(|| panic!("no ids: {}", js)) + ".ids = ".len();
        serde_json::from_str::<serde_json::Value>(js[at..].split(";\n").next().unwrap()).unwrap()
    };
    let before = ids();
    assert!(before.to_string().contains("Two"), "{}", before);
    std::fs::write(d.join("main.qwe"), format!("// A line more.\n\n{}", src)).unwrap();
    assert_eq!(ids(), before);
    std::fs::write(d.join("main.qwe"), src.replace("\"b\", 1", "\"b\", 2")).unwrap();
    assert_ne!(ids(), before);
}

const ON_VALUES: &str = r#"server fn twice(x) {
    return x * 2
}

component On(k: int, row) {
    state a = 0
    state b = 0
    state c = 0
    state d = ""
    state e = "idle"
    fn dbl(x) {
        return twice(x)
    }
    fn resume(x) {
        return twice(2)
    }
    fn go() {
        a = 5.dbl() + 1
        let v = k * 10
        b = v.dbl() + a.dbl()
        c = [1, 2].len() + (k + 1).dbl()
        // A map's own `dbl` is the one called, as before.
        d = { dbl: (x) => "own" }.dbl(1)
    }
    let start = () => {
        let r = js("Promise.resolve", js_new("Promise", (done) => {
            let ctx = js_new("AudioContext")
            ctx.resume()
            done(true)
        }))
        e = is_err(r) ? "err" : "ok"
    }
    <div>
        <button id="go" onclick={go}>go</button>
        <button id="start" onclick={start}>start</button>
        <p id="out">{a} {b} {c} {d} {e}</p>
    </div>
}

route GET / = <html><body><On k={2} row={{ id: 1 }}/></body></html>
"#;

// Q-2174: `5.dbl()` in a component's function is waited for as `dbl(5)` is, where the value surely
// has no method of its own; a map's own method, and a page object's, are called as before.
#[test]
fn q2174_a_function_that_waits_called_on_a_plain_value_is_waited_for() {
    let _turn = turn();
    let d = dir("on-values", ON_VALUES);
    let s = support::serve(&d.join("main.qwe"), &[]);
    let js = bundle(s.port);
    let of = |f: &str| js[js.find(&format!("\"{}\",[", f)).unwrap_or_else(|| panic!("{}", js)).saturating_sub(1200)..].split(&format!("\"{}\",[", f)).next().unwrap().matches("await ").count();
    assert!(of("go") >= 4, "{}", js);
    // FEEDBACK28.md, Q-420: the page's object may have a `resume` of its own, so the function given
    // to the Promise waits for nothing, and what it throws still rejects the Promise.
    let given = &js[..js.find("\"AudioContext\"").unwrap_or_else(|| panic!("{}", js))];
    let given = &given[given.rfind("\"Promise\"").unwrap()..];
    assert!(given.contains("function") && !given.contains("async"), "{}", given);
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping the browser half: no Chrome");
        return;
    };
    let script = r##"(async () => {
  const tick = (ms) => new Promise((r) => setTimeout(r, ms)), out = () => document.getElementById("out").textContent;
  for (let i = 0; i < 300 && !(window[Symbol.for("quillo")] || {}).booted; i++) await tick(30);
  document.getElementById("go").click();
  for (let i = 0; i < 300 && !out().includes("own"); i++) await tick(30);
  document.body.dataset.result = JSON.stringify({ out: out(), errors: window.__quilloErrors });
})();"##;
    let r = in_chrome(&chrome, &format!("http://127.0.0.1:{}/", s.port), script);
    assert_eq!(r, serde_json::json!({ "out": "11 62 8 own idle", "errors": [] }));
}

// Two `fn`s of one name in a body, which `quillo check` refuses, still compile: the second takes
// the first's place from its line on, as it did.
#[test]
fn q2172_two_fns_of_one_name_still_compile() {
    let _turn = turn();
    let src = "component A() {\n    fn b() {\n        return 1\n    }\n    fn b() {\n        return c()\n    }\n    fn c() {\n        return 2\n    }\n    <p>{b()}</p>\n}\nroute GET / = <html><body><A/></body></html>\n";
    assert!(quillo::check::check_source(src, "t.qwe", Path::new(".")).diagnostics.iter().any(|d| d.message.contains("`b` is defined twice here")));
    let s = support::serve_unchecked(&dir("two", src).join("main.qwe"));
    assert!(support::send(s.port, "GET", "/", &[], "").body.contains("<p>2</p>"));
    assert_eq!(bundle(s.port).matches(",\"b\",[]").count(), 2);
}

// 300 functions written as they call each other, the last one waiting: compiled in one more pass,
// not in one for each of them (measured: 400 took 6 s, and 0.1 s since). Held to the same
// functions in the old order, on the same machine.
#[test]
fn q2172_a_long_chain_that_waits_is_not_compiled_once_for_each_function() {
    let _turn = turn();
    let n = 300;
    let src = |down: bool| {
        let mut fns: Vec<String> = (0..n - 1).map(|i| format!("    fn f{}() {{\n        f{}()\n    }}\n", i, i + 1)).collect();
        fns.push(format!("    fn f{}() {{\n        n = twice(n + 1)\n    }}\n", n - 1));
        if !down {
            fns.reverse();
        }
        format!("server fn twice(x) {{\n    return x * 2\n}}\ncomponent A() {{\n    state n = 0\n{}    <button onclick={{f0}}>{{n}}</button>\n}}\nroute GET / = <html><body><A/></body></html>\n", fns.concat())
    };
    let took = |down: bool| {
        let d = dir(if down { "chain-down" } else { "chain-up" }, &src(down));
        (0..3)
            .map(|_| {
                let at = std::time::Instant::now();
                let s = support::serve(&d.join("main.qwe"), &[]);
                assert!(bundle(s.port).contains("await "));
                at.elapsed()
            })
            .min()
            .unwrap()
    };
    let (up, down) = (took(false), took(true));
    assert!(down < up * 12, "as called: {:?}, each below what it calls: {:?}", down, up);
}
