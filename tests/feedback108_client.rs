//! FEEDBACK108.md, slice K (branch feedback107-109): the browser and its compiler. A failed server
//! fn call says what the browser knows (Q-1688); a typed prop is checked when a new value comes
//! (Q-1689); a compile error in a helper says what brought it to the browser, in the checker's words
//! (Q-1690, Q-1692); a value made of the server's own says by what (Q-1691); a handler's error names
//! its component, event and element (Q-1693); the development call chain (Q-1694); `--no-build`'s
//! reasons (Q-1695); a refused channel says why (Q-1696); and the browser twins of Q-1626 and Q-1633,
//! and `unwrap`'s hidden text.

mod support;

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// A temporary folder of files, removed when the test ends (passed or not).
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let d = support::temp_dir(&format!("f108k-{}-{}", name, N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        for (f, src) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, src).unwrap();
        }
        Dir(d)
    }

    /// `quillo <args>` here, with a cache folder of its own (its build key's), under a deadline.
    fn quillo(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut c = Command::new(bin());
        c.args(args).current_dir(&self.0).env("XDG_CACHE_HOME", self.keys()).env_remove("QUILLO_RUNTIME_COVERAGE").stdin(Stdio::null());
        for (k, v) in env {
            c.env(k, v);
        }
        let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // Read as it is written: a long stderr filled the pipe, and the child waited on it.
        let read = |mut r: Box<dyn std::io::Read + Send>| {
            std::thread::spawn(move || {
                let mut b = Vec::new();
                let _ = r.read_to_end(&mut b);
                b
            })
        };
        let (out, err) = (read(Box::new(child.stdout.take().unwrap())), read(Box::new(child.stderr.take().unwrap())));
        let deadline = Instant::now() + Duration::from_secs(120);
        let status = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break st;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("quillo {:?} did not finish", args);
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        Output { status, stdout: out.join().unwrap(), stderr: err.join().unwrap() }
    }

    /// The user's cache folder for it (its build key's), beside it: a key inside the program's
    /// folder is no key.
    fn keys(&self) -> PathBuf {
        self.0.with_extension("keys")
    }

    /// What `quillo <args>` says on stderr.
    fn said(&self, args: &[&str]) -> String {
        String::from_utf8_lossy(&self.quillo(args, &[]).stderr).into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(self.keys());
    }
}

/// `quillo run main.qwe` in `d` with `args`, its stderr in a log file, until dropped.
struct Served {
    _g: support::Guard,
    port: u16,
    log: PathBuf,
}

impl Served {
    fn new(d: &Dir, args: &[&str]) -> Served {
        let log = d.0.join("server.log");
        let f = std::fs::File::create(&log).unwrap();
        let child = Command::new(bin())
            .args(["run", "main.qwe", "--port", "0"])
            .args(args)
            .current_dir(&d.0)
            .env("XDG_CACHE_HOME", d.keys())
            .env("QUILLO_SECRET", "a test secret of the tests, long enough to sign")
            .env_remove("QUILLO_RUNTIME_COVERAGE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(f)
            .spawn()
            .unwrap();
        let mut g = support::Guard::new(child);
        let port = support::port_in_log(&mut g.0, &log, Duration::from_secs(60));
        Served { _g: g, port, log }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

/// Clicks the elements `clicks` names (`#id`, or any selector) on the page in headless Chrome, one
/// after another, each once what it said has come; `before` runs before the click of the same
/// index's element. Returns what the console said (`said`: errors, each with its index's `== `
/// line before it; `warned`), and `#s`'s text after each click (`shown`). None without Chrome,
/// which the test says.
fn clicked(s: &Served, clicks: &[&str], before: &[&str]) -> Option<serde_json::Value> {
    clicked_warned(s, clicks, before, 0)
}

/// `clicked`, with the warnings kept from before the page's first script on, and waited for until
/// there are `warnings` of them. The script above runs once the page is complete: where the page
/// warned as it started, a slow machine listened after that, and gave none (CI's run of
/// FEEDBACK135.md's first commit; branch feedback135).
fn clicked_warned(s: &Served, clicks: &[&str], before: &[&str], warnings: usize) -> Option<serde_json::Value> {
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return None;
    };
    let script = format!(
        r##"(async () => {{
  const tick = (ms) => new Promise((r) => setTimeout(r, ms));
  const out = {{ said: [], warned: window.__warned || [], shown: [] }};
  const error = console.error, warn = console.warn;
  console.error = (...a) => {{ out.said.push(a.filter((x) => !(x instanceof Error)).map(String).join(" ")); error(...a); }};
  if (!window.__warned) console.warn = (...a) => {{ out.warned.push(a.map(String).join(" ")); warn(...a); }};
  for (let i = 0; i < 300 && !(window[Symbol.for("quillo")] || {{}}).booted; i++) await tick(30);
  const clicks = {clicks}, before = {before};
  try {{
    for (let i = 0; i < clicks.length; i++) {{
      if (before[i]) (0, eval)(before[i]);
      out.said.push("== " + clicks[i]);
      const n = out.said.length;
      const el = document.querySelector(clicks[i]);
      if (el) el.click(); else out.said.push("no " + clicks[i]);
      for (let k = 0; k < 30 && out.said.length === n; k++) await tick(50);
      await tick(200);
      const t = document.querySelector("#s");
      out.shown.push(t ? t.textContent : null);
    }}
    for (let k = 0; k < 600 && out.warned.length < {warnings}; k++) await tick(50);
  }} catch (e) {{ out.exception = String(e && e.stack || e); }}
  document.body.setAttribute("data-result", JSON.stringify(out));
}})();"##,
        clicks = serde_json::to_string(clicks).unwrap(),
        before = serde_json::to_string(before).unwrap()
    );
    // A folder of its own: the tests run at once.
    let tdir = support::temp_dir(&format!("f108k-chrome-{}", s.port));
    std::fs::write(tdir.join("t.js"), script).unwrap();
    // The profile's folder is named as the other browser tests name theirs.
    let profile = std::env::temp_dir().join(format!("quillo-chrome-f108k-{}-{}", std::process::id(), s.port));
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let first = tdir.join("first.js");
    std::fs::write(&first, "window.__warned = []; { const warn = console.warn; console.warn = (...a) => { window.__warned.push(a.map(String).join(\" \")); warn(...a); }; }").unwrap();
    let mut node = Command::new("node");
    if warnings > 0 {
        node.env("QUILLO_PAGE_FIRST", &first);
    }
    let out = node
        .arg(root.join("browser/run.js"))
        .arg(&chrome)
        .arg(format!("http://127.0.0.1:{}/", s.port))
        .arg(&profile)
        .arg("60000")
        .arg(tdir.join("t.js"))
        .stdin(Stdio::null())
        .output()
        .expect("node");
    let _ = std::fs::remove_dir_all(&tdir);
    let _ = std::fs::remove_dir_all(&profile);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    assert!(r.get("exception").is_none(), "{r}");
    Some(r)
}

/// The lines of `said` as strings.
fn lines(r: &serde_json::Value, key: &str) -> Vec<String> {
    r[key].as_array().unwrap_or_else(|| panic!("{r}")).iter().map(|v| v.as_str().unwrap_or("").to_string()).collect()
}

/// `text` with each request id after `request ` as `RID`, and the ids in order.
fn rids(text: &str) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut ids = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("request ") {
        out.push_str(&rest[..i + 8]);
        let id: String = rest[i + 8..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        assert_eq!(id.len(), 16, "{text}");
        out.push_str("RID");
        ids.push(id.clone());
        rest = &rest[i + 8 + id.len()..];
    }
    out.push_str(rest);
    (out, ids)
}

// ---- Q-1688: a failed server fn call in production -----------------------------------------------

const BOOM: &str = r#"server fn boom(x: int) -> int {
    let v = err("db is down")
    return v.unwrap() + x
}

component Panel() {
    state n = 0
    state shown = ""
    <div>
        <button id="boom" onclick={() => { n = boom(1) }}>boom</button>
        <button id="keep" onclick={() => { shown = str(boom(1)) }}>keep</button>
        <button id="net" onclick={() => { shown = str(boom(2)) }}>net</button>
        <span id="v">{n}</span>
        <span id="s">{shown}</span>
    </div>
}

route GET / = <html><body><Panel/></body></html>
"#;

mod q1688_a_failed_call_in_production {
    use super::*;

    /// Which call, its status and the request's id, with the server's own text hidden; one the
    /// network did not carry says so. The id is the server's log line's.
    #[test]
    fn says_the_call_status_and_request_not_the_servers_text() {
        let d = Dir::new("q1688", &[("main.qwe", BOOM)]);
        assert!(d.quillo(&["check", "main.qwe"], &[]).status.success(), "{}", d.said(&["check", "main.qwe"]));
        let s = Served::new(&d, &[]);
        let no_net = "window.fetch = () => Promise.reject(new TypeError(\"Failed to fetch\"))";
        let Some(r) = clicked(&s, &["#boom", "#keep", "#net"], &["", "", no_net]) else { return };
        let (said, ids) = rids(&lines(&r, "said").join("\n"));
        assert_eq!(
            said,
            "== #boom\nquillo: an error no statement took, shown in <Panel> as nothing: server fn `boom` failed (500, request RID): its error is in the server's log (give a value for it with `??`, or show something else with `is_err` or `match`)\n== #keep\n== #net"
        );
        let shown = lines(&r, "shown");
        let (kept, kept_ids) = rids(&shown[1]);
        assert_eq!(kept, "err(\"server fn `boom` failed (500, request RID): its error is in the server's log\")");
        assert_eq!(shown[2], "err(\"server fn `boom` could not be reached: Failed to fetch\")");
        // The server's log has the same ids, with the real error.
        let log = s.log();
        for id in ids.iter().chain(kept_ids.iter()) {
            assert!(log.contains(&format!("(rid {id}): server fn `boom`: main.qwe:3: unwrap of an error: db is down")), "{id}: {log}");
        }
        assert!(!r.to_string().contains("db is down"), "{r}");
    }
}

// ---- Q-1694: one message for a failed call, under --watch --------------------------------------

mod q1694_one_message_under_watch {
    use super::*;

    /// Shown by the page: said once, naming the state that holds it; not shown: said once after.
    #[test]
    fn a_failed_call_is_said_once() {
        let d = Dir::new("q1694a", &[("main.qwe", BOOM)]);
        let s = Served::new(&d, &["--watch"]);
        let Some(r) = clicked(&s, &["#boom", "#keep"], &[]) else { return };
        let (said, _) = rids(&lines(&r, "said").join("\n"));
        assert_eq!(
            said,
            "== #boom\nquillo: state `n` of <Panel> holds an error, shown as nothing: server fn `boom` failed (500, request RID): main.qwe:3: unwrap of an error: db is down\n  in boom; give a value for it with `??`, or show something else with `is_err` or `match`\n== #keep\nquillo: server fn `boom` failed (500, request RID): main.qwe:3: unwrap of an error: db is down\n  in boom"
        );
    }

    const CHAIN: &str = r#"fn helper(x) {
    let a = x.k
    return a + 1
}

fn rec(n, m) {
    if n == 0 {
        return m.k + 1
    }
    return rec(n - 1, m)
}

component Panel() {
    state n = 0
    <div>
        <button id="b6" onclick={() => { n = helper({}) }}>go</button>
        <button id="r" onclick={() => { n = rec(2, {}) }}>rec</button>
        <button class="plain" onclick={() => { n = helper({}) }}>plain</button>
        <span id="v">{n}</span>
    </div>
}

route GET / = <html><body><Panel/></body></html>
"#;

    const NULL_ADD: &str = "cannot add null and int: a missing map key, a field of null and `xs[i]` past the end are null; give a default with `x ?? 0`";

    /// Each function once, as the server says the chain (a recursive call is a call of its own),
    /// and the component and event the handler is.
    #[test]
    fn the_call_chain_is_the_servers_and_names_the_component() {
        let d = Dir::new("q1694b", &[("main.qwe", CHAIN)]);
        assert!(d.quillo(&["check", "main.qwe"], &[]).status.success(), "{}", d.said(&["check", "main.qwe"]));
        let s = Served::new(&d, &["--watch"]);
        let Some(r) = clicked(&s, &["#b6", "#r"], &[]) else { return };
        assert_eq!(
            lines(&r, "said"),
            vec![
                "== #b6".to_string(),
                format!("quillo: main.qwe:3: {NULL_ADD}\n  in helper, called at main.qwe:16\n  in <Panel>, onclick"),
                "== #r".to_string(),
                format!("quillo: main.qwe:8: {NULL_ADD}\n  in rec, called at main.qwe:10\n  in rec, called at main.qwe:10\n  in rec, called at main.qwe:17\n  in <Panel>, onclick"),
            ]
        );
    }

    // ---- Q-1693: production names the component, the event and the element ----

    /// Production says where the handler is (none of it the server's), and how to get the line.
    #[test]
    fn production_names_the_component_event_and_element() {
        let d = Dir::new("q1693", &[("main.qwe", CHAIN)]);
        let s = Served::new(&d, &[]);
        let Some(r) = clicked(&s, &["#b6", "button.plain"], &[]) else { return };
        assert_eq!(
            lines(&r, "said"),
            vec![
                "== #b6".to_string(),
                format!("quillo: in <Panel>, onclick on <button id=\"b6\">: {NULL_ADD} (run with --watch for the .qwe line)"),
                "== button.plain".to_string(),
                format!("quillo: in <Panel>, onclick on <button>: {NULL_ADD} (run with --watch for the .qwe line)"),
            ]
        );
    }

    // ---- Q-1693 and Q-1694: what fails outside a handler (branch feedback108-rest) ----

    const PARTS: &str = r#"fn helper(x) {
    let a = x.k
    return a + 1
}

component Draws(v) {
    <p id="d">{helper(v)}</p>
}

component Names(n: int) {
    <p id="n">{n}</p>
}

component Panel() {
    state v = { k: 1 }
    state rows = [{ k: 1 }]
    state n = 1
    state on = false
    <div>
        <button id="draw" onclick={() => { v = {} }}>draw</button>
        <button id="row" onclick={() => { rows = [{ k: 1 }, {}] }}>row</button>
        <button id="after" onclick={() => { run_after(10, () => helper({})) }}>after</button>
        <button id="mount" onclick={() => { on = true }}>mount</button>
        <button id="prop" onclick={() => { n = "5" }}>prop</button>
        <Draws v={v}/>
        <Names n={n}/>
        <ul>{for r in rows { <li>{helper(r)}</li> }}</ul>
        {if on { <em @mount={(el) => { helper({}) }}>m</em> }}
    </div>
}

route GET / = <html><body><Panel/></body></html>
"#;

    const PARTS_CLICKS: [&str; 5] = ["#draw", "#row", "#after", "#mount", "#prop"];

    /// The component whose code failed, where no handler did: one that draws, a list's row, a timer
    /// and an `@mount`; said once where the message names it (a prop's).
    #[test]
    fn production_names_the_component_of_what_is_no_handler() {
        let d = Dir::new("q1693b", &[("main.qwe", PARTS)]);
        let s = Served::new(&d, &["--no-check"]);
        let Some(r) = clicked(&s, &PARTS_CLICKS, &[]) else { return };
        let of = |c: &str| format!("quillo: in <{c}>: {NULL_ADD} (run with --watch for the .qwe line)");
        assert_eq!(
            lines(&r, "said"),
            vec!["== #draw".to_string(), of("Draws"), "== #row".into(), of("Panel"), "== #after".into(), of("Panel"), "== #mount".into(), of("Panel"), "== #prop".into(), "quillo: prop `n` of <Names> must be int, got str \"5\" (given by <Panel>)".into()]
        );
    }

    /// Under `--watch`, after the call chain.
    #[test]
    fn watch_names_the_component_of_what_is_no_handler() {
        let d = Dir::new("q1694c", &[("main.qwe", PARTS)]);
        let s = Served::new(&d, &["--no-check", "--watch"]);
        let Some(r) = clicked(&s, &PARTS_CLICKS, &[]) else { return };
        let said = lines(&r, "said");
        let of = |line: u32, c: &str| format!("quillo: main.qwe:3: {NULL_ADD}\n  in helper, called at main.qwe:{line}\n  in <{c}>");
        assert_eq!(said[..8], ["== #draw".to_string(), of(7, "Draws"), "== #row".into(), of(27, "Panel"), "== #after".into(), of(22, "Panel"), "== #mount".into(), of(28, "Panel")]);
        assert!(said.len() == 10 && said[9].contains("prop `n` of <Names> must be int, got str \"5\" (given by <Panel>)") && !said[9].contains("\n  in <Names>"), "{said:?}");
    }
}

// ---- Q-1689: a typed prop checked when a new value comes ------------------------------------------

mod q1689_typed_props_on_update {
    use super::*;

    const PROPS: &str = r#"component Child(n: int, label: str = "é") {
    <span id="c">{n + 1}{label}</span>
}

component Panel() {
    state v = 5
    <div>
        <Child n={v}/>
        <button id="ok" onclick={() => { v = 7 }}>ok</button>
        <button id="bad" onclick={() => { v = "5" }}>bad</button>
        <span id="s">{v}</span>
    </div>
}

route GET / = <html><body><Panel/></body></html>
"#;

    /// A new int is shown; a str for `n: int` is refused as the server refuses it, said as a prop
    /// with the component that gave it, and `51` is never shown.
    #[test]
    fn a_new_value_of_the_wrong_type_is_refused() {
        let d = Dir::new("q1689", &[("main.qwe", PROPS)]);
        assert!(d.quillo(&["check", "main.qwe"], &[]).status.success(), "{}", d.said(&["check", "main.qwe"]));
        let s = Served::new(&d, &[]);
        let Some(chrome_said) = clicked(&s, &["#ok", "#bad"], &["", ""]) else { return };
        assert_eq!(
            lines(&chrome_said, "said"),
            vec!["== #ok", "== #bad", "quillo: prop `n` of <Child> must be int, got str \"5\" (given by <Panel>)"]
        );
        assert_eq!(lines(&chrome_said, "shown"), vec!["7", "5"]);
        assert!(!chrome_said.to_string().contains("51"), "{chrome_said}");
    }

    const VIEW: &str = r#"view Count(n: int, part: float, label: str? = null) {
    <p id="c">{n + 1}{" "}{part}{" "}{label ?? "none"}</p>
}

component Panel() {
    state n = 1
    state part = 1
    state label = null
    <div>
        <button id="ok" onclick={() => { n = 7 }}>ok</button>
        <button id="whole" onclick={() => { part = 3 }}>whole</button>
        <button id="opt" onclick={() => { label = "é" }}>opt</button>
        <button id="bad" onclick={() => { n = "5" }}>bad</button>
        <button id="again" onclick={() => { n = 8 }}>again</button>
        <button id="null" onclick={() => { n = null }}>null</button>
        <Count n={n} part={part} label={label}/>
    </div>
}

route GET / = <html><body><Panel/></body></html>
"#;

    /// A view's typed prop too (branch feedback108-rest): `"5"` for `n: int` showed `51` and nothing
    /// was said. A good value after it is shown again; a float asked for reads a whole number as one;
    /// a null that comes after is what the view's code makes of it, as before.
    #[test]
    fn a_views_new_value_of_the_wrong_type_is_refused() {
        let d = Dir::new("q1689v", &[("main.qwe", VIEW)]);
        assert!(d.quillo(&["check", "main.qwe"], &[]).status.success(), "{}", d.said(&["check", "main.qwe"]));
        let s = Served::new(&d, &[]);
        let Some(r) = clicked(&s, &["#ok", "#whole", "#opt", "#bad", "#again", "#null"], &["", "", "", "", "", ""]) else { return };
        let said = lines(&r, "said");
        assert_eq!(
            said[..6],
            ["== #ok".to_string(), "== #whole".into(), "== #opt".into(), "== #bad".into(), "quillo: prop `n` of <Count> must be int, got str \"5\" (given by <Panel>)".into(), "== #again".into()],
            "{said:?}"
        );
        assert!(said.len() == 8 && said[6] == "== #null" && said[7].contains("cannot add null and int") && !said[7].contains("must be int"), "{said:?}");
        assert!(!r.to_string().contains("51"), "{r}");
    }

    const PAGE_LISTS: &str = r#"type Idle = { phase: "idle" }
type Done = { phase: "done", rows: list<str> }
type Load = Idle | Done

fn show(s: Load) -> str {
    return s.phase
}

component Panel() {
    state said = ""
    <div>
        <i class="row">a</i><i class="row">b</i>
        <button id="nodes" onclick={() => { for row in js("document.querySelectorAll", ".row") { said = said + row.textContent } }}>nodes</button>
        <button id="none" onclick={() => { for row in js("document.querySelectorAll", ".nothing") { said = said + "!" } }}>none</button>
        <button id="map" onclick={() => { for [k, v] in { x: 1, y: 2 } { said = said + k + str(v) } }}>map</button>
        <button id="union" onclick={() => { said = show({ phase: "done" }) }}>union</button>
        <p id="s">{said}</p>
    </div>
}

route GET / = <html><body><Panel/></body></html>
"#;

    /// What the page gives as a list is looped by its items, a map as before (FEEDBACK76.md,
    /// Q-1130), and a union's reason is the member's whose tag the value has (FEEDBACK74.md,
    /// Q-1045; branch open-checks).
    #[test]
    fn a_node_list_is_looped_by_its_elements() {
        let d = Dir::new("q1130", &[("main.qwe", PAGE_LISTS)]);
        let s = Served::new(&d, &["--no-check"]);
        let Some(r) = clicked(&s, &["#nodes", "#none", "#map", "#union"], &["", "", "", ""]) else { return };
        let said = lines(&r, "said").join("\n");
        assert_eq!(r["shown"], serde_json::json!(["ab", "ab", "abx1y2", "abx1y2"]), "{r}");
        assert!(!said.contains("has no field") && said.contains("`rows` is missing"), "{said}");
    }

    /// The server says a component's prop as a prop too.
    #[test]
    fn the_server_says_prop() {
        let src = "component Child(n: int) {\n    <span>{n}</span>\n}\nroute GET / = <html><body><Child n={\"5\"}/></body></html>\n";
        let d = Dir::new("q1689s", &[("main.qwe", src)]);
        let s = Served::new(&d, &["--no-check", "--watch"]);
        let body = support::send(s.port, "GET", "/", &[], "").body;
        assert!(body.contains("prop `n` of <Child> must be int, got str \"5\""), "{body}");
    }
}

// ---- Q-1633 and Q-1626 in the browser, and `unwrap`'s hidden text ---------------------------------

mod twins_in_the_browser {
    use super::*;

    const TWINS: &str = r#"fn two(a: int, b: int) {
    return a + b
}

fn outer(x: int) {
    fn inner(a: int) {
        return a + 1
    }
    return inner(x, 2)
}

component Panel() {
    state shown = ""
    <div>
        <button id="arity" onclick={() => { shown = str(two(1, 2, 3)) }}>arity</button>
        <button id="miss" onclick={() => { shown = str(two(1)) }}>miss</button>
        <button id="nested" onclick={() => { shown = str(outer(1)) }}>nested</button>
        <button id="upper" onclick={() => { shown = str.upper("a") }}>upper</button>
        <button id="hidden" onclick={() => { shown = str(int("x").unwrap()) }}>hidden</button>
        <button id="mine" onclick={() => { shown = str(err("mine é").unwrap()) }}>mine</button>
        <button id="retty" onclick={() => { shown = str(num("x")) }}>retty</button>
        <button id="private" onclick={() => { shown = str(three(1, 2)) }}>private</button>
        <span id="s">{shown}</span>
    </div>
}

route GET / = <html><body><Panel/></body></html>

fn num(s: str) -> int ! int {
    return int(s)
}

private fn three(a: int) {
    return a
}
"#;

    const CLICKS: [&str; 8] = ["#arity", "#miss", "#nested", "#upper", "#hidden", "#mine", "#retty", "#private"];


    /// Production: the signature without the program's files; a builtin's error hidden in `unwrap`,
    /// the program's own shown.
    /// What the checker says of them, too.
    #[test]
    fn production_says_them_as_the_server_does() {
        let d = Dir::new("twins", &[("main.qwe", TWINS)]);
        let said = d.said(&["check", "main.qwe"]);
        for line in [
            "main.qwe:15: error: `two` takes 2 arguments, got 3: two(a: int, b: int), main.qwe:1",
            "main.qwe:16: error: missing argument `b` in call to `two`: two(a: int, b: int), main.qwe:1",
            "main.qwe:9: error: `inner` takes 1 argument, got 2: inner(a: int), main.qwe:6",
            "main.qwe:18: error: `str` is a function, not a module: `upper(\"a\")` or `\"a\".upper()`",
        ] {
            assert!(said.contains(line), "{line}\n{said}");
        }
        let s = Served::new(&d, &["--no-check"]);
        let Some(r) = clicked(&s, &CLICKS, &[]) else { return };
        let at = |id: &str, m: &str| format!("quillo: in <Panel>, onclick on <button id=\"{id}\">: {m} (run with --watch for the .qwe line)");
        assert_eq!(
            lines(&r, "said"),
            vec![
                "== #arity".to_string(),
                at("arity", "`two` takes 2 arguments, got 3: two(a: int, b: int)"),
                "== #miss".to_string(),
                at("miss", "missing argument `b` in call to `two`: two(a: int, b: int)"),
                "== #nested".to_string(),
                at("nested", "`inner` takes 1 argument, got 2: inner(a: int)"),
                "== #upper".to_string(),
                at("upper", "`str` is a function, not a module: `upper(\"a\")` or `\"a\".upper()`"),
                "== #hidden".to_string(),
                at("hidden", "unwrap of an error: internal error"),
                "== #mine".to_string(),
                at("mine", "unwrap of an error: mine é"),
                // A builtin's error a function returned against its `!` type: hidden (found in
                // slice K's review).
                "== #retty".to_string(),
                at("retty", "`num` declares errors as `! int`, but returned err(\"internal error\")"),
                // A private function by the name the program gave it (Q-1633's review).
                "== #private".to_string(),
                at("private", "`three` takes 1 argument, got 2: three(a: int)"),
            ]
        );
        assert!(!r.to_string().contains("main.qwe"), "{r}");
    }

    /// Under --watch, where the function is, and the builtin's own text.
    #[test]
    fn development_says_where() {
        let d = Dir::new("twins-dev", &[("main.qwe", TWINS)]);
        let s = Served::new(&d, &["--no-check", "--watch"]);
        let Some(r) = clicked(&s, &["#arity", "#nested", "#hidden"], &[]) else { return };
        assert_eq!(
            lines(&r, "said"),
            vec![
                "== #arity",
                "quillo: main.qwe:15: `two` takes 2 arguments, got 3: two(a: int, b: int), main.qwe:1\n  in <Panel>, onclick",
                "== #nested",
                "quillo: main.qwe:9: `inner` takes 1 argument, got 2: inner(a: int), main.qwe:6\n  in outer, called at main.qwe:17\n  in <Panel>, onclick",
                "== #hidden",
                "quillo: main.qwe:19: unwrap of an error: `int`: \"x\" is not an int\n  in <Panel>, onclick",
            ]
        );
    }

    /// `list.len([1])` in browser code: refused as it is compiled, in the checker's words.
    #[test]
    fn a_type_used_as_a_module_is_said_as_the_checker_says_it() {
        let src = "component C() {\n    state n = 0\n    <button onclick={() => { n = list.len([1]) }}>{n}</button>\n}\nroute GET / = <html><body><C/></body></html>\n";
        let d = Dir::new("q1626", &[("main.qwe", src)]);
        assert!(d.said(&["check", "main.qwe"]).contains("main.qwe:3: error: `list` is a type, not a value: `len([1])`"));
        let built = d.quillo(&["build", "main.qwe"], &[]);
        assert!(!built.status.success());
        assert_eq!(String::from_utf8_lossy(&built.stderr), "quillo: main.qwe:3: <C> (compiled for the browser): `list` is a type, not a value: `len([1])`\n");
    }
}

// ---- Q-1690 and Q-1692: what brought a helper to the browser, in the checker's words --------------

mod q1690_q1692_helpers {
    use super::*;

    /// `quillo build` (no checker) says what `quillo check` says, exactly.
    fn same(name: &str, files: &[(&str, &str)], want: &str) {
        let d = Dir::new(name, files);
        let built = d.quillo(&["build", "main.qwe"], &[]);
        assert!(!built.status.success(), "{name}");
        assert_eq!(String::from_utf8_lossy(&built.stderr), format!("quillo: {want}\n"), "{name}");
        let checked = d.said(&["check", "main.qwe"]);
        let (at, msg) = want.split_once(": ").unwrap();
        assert!(checked.contains(&format!("{at}: error: {msg}")), "{name}: {checked}");
    }

    const COUNTER: &str = "import \"lib.qwe\" use helper\n\ncomponent Counter() {\n    state n = \"\"\n    <button onclick={() => { n = helper(\"x\") }}>{n}</button>\n}\nroute GET / = <html><body><Counter/></body></html>\n";

    /// A helper says what brought it; a component's own code, as before, the component (the form
    /// that keeps working).
    #[test]
    fn a_helper_in_another_file() {
        same("q1690a", &[("main.qwe", COUNTER), ("lib.qwe", "fn helper(p) {\n    return read_file(p)\n}\n")], "lib.qwe:2: `read_file` is not available in the browser, where `helper` runs for <Counter> (called at main.qwe:5): make `helper` a `server fn`");
        let src = "component C() {\n    state n = \"\"\n    <button onclick={() => { n = read_file(\"x\") }}>{n}</button>\n}\nroute GET / = <html><body><C/></body></html>\n";
        let d = Dir::new("q1690d", &[("main.qwe", src)]);
        assert_eq!(d.said(&["build", "main.qwe"]), "quillo: main.qwe:3: <C> (compiled for the browser): `read_file` is not available in the browser; call it from a `server fn`\n");
    }

    /// One step, and a long way: its first three steps and its last, as the checker says it.
    #[test]
    fn the_way_there() {
        same(
            "q1690b",
            &[("main.qwe", COUNTER), ("lib.qwe", "fn helper(p) {\n    return mid(p)\n}\nfn mid(p) {\n    return db.query(p)\n}\n")],
            "lib.qwe:5: `db` is not available in the browser, where `mid` runs for <Counter> (called at lib.qwe:2 by `helper`, which <Counter> calls at main.qwe:5): make `mid` a `server fn`",
        );
        let chain: String = (1..=6).map(|i| format!("fn f{}(p) {{\n    return f{}(p)\n}}\n", i, i + 1)).collect::<String>() + "fn f7(p) {\n    return env(p)\n}\n";
        let main = COUNTER.replace("use helper", "use f1").replace("helper(\"x\")", "f1(\"x\")");
        same(
            "q1690c",
            &[("main.qwe", &main), ("lib.qwe", &chain)],
            "lib.qwe:20: `env` is not available in the browser (except `env(\"PUBLIC_…\")` written out), where `f7` runs for <Counter> (called at lib.qwe:17 by `f6`, called at lib.qwe:14 by `f5`, called at lib.qwe:11 by `f4`, … 2 more, called at lib.qwe:2 by `f1`, which <Counter> calls at main.qwe:5): make `f7` a `server fn`",
        );
    }

    /// The table of FEEDBACK108.md's Q-1692, each as the checker says it.
    #[test]
    fn the_same_mistakes_in_the_same_words() {
        let page = |body: &str, call: &str| format!("{body}\ncomponent C() {{\n    state n = 0\n    <div><button onclick={{() => {{ n = {call} }}}}>1</button></div>\n}}\nroute GET / = <html><body><C/></body></html>\n");
        same("q1692a", &[("main.qwe", &page("fn h() {\n    return request.path\n}", "h()"))], "main.qwe:2: `request` only exists in routes and `server fn`s; pass what you need as an argument");
        same("q1692b", &[("main.qwe", &page("fn h() {\n    reply 200 \"x\"\n}", "h()"))], "main.qwe:2: `reply` answers a request, and `h` runs in the browser for <C> (called at main.qwe:6): make `h` a `server fn`, or return a value and let <C> show it");
        same("q1692c", &[("main.qwe", &page("let hits = 0\nfn h() {\n    hits = hits + 1\n    return hits\n}", "h()"))], "main.qwe:3: `hits` is a server variable that the program changes, and `h` runs in the browser for <C> (called at main.qwe:8): make `h` a `server fn`, or, for one each page has of its own, write `state hits = ...` at the top");
        let http = "fn ask() {\n    return http.get(\"https://x.example\")\n}\ncomponent C() {\n    <p>{ask()}</p>\n}\nroute GET / = <html><body><C/></body></html>\n";
        same("q1692d", &[("main.qwe", http)], "main.qwe:5: `ask` calls `http`, which in <C> runs in the browser, once the page has arrived, and the server renders <C> first: call it from an event handler or @mount, or make it a `server fn`");
        let server = "server fn save(x) = x\ncomponent C() {\n    <p>{save(1)}</p>\n}\nroute GET / = <html><body><C/></body></html>\n";
        same("q1692e", &[("main.qwe", server)], "main.qwe:3: `save` waits on the server, so <C> can only call it from an event handler (onclick={() => { ... }}) or to set state: state x = save(...)");
    }

}

// ---- Q-1691: what made a value the server's, and where ------------------------------------------

mod q1691_which_source {
    use super::*;

    fn both(name: &str, files: &[(&str, &str)], want: &str) {
        let d = Dir::new(name, files);
        let built = d.quillo(&["build", "main.qwe"], &[]);
        assert_eq!(String::from_utf8_lossy(&built.stderr), format!("quillo: {want}\n"), "{name}");
        let (at, msg) = want.split_once(": ").unwrap();
        let checked = d.said(&["check", "main.qwe"]);
        assert!(checked.contains(&format!("{at}: error: {msg}")), "{name}: {checked}");
    }

    const TAIL: &str = "and <C> runs in the browser, where it would be sent to every visitor: pass what the page needs as a prop or read it with a `server fn`";

    fn page(head: &str, read: &str) -> String {
        format!("{head}\ncomponent C() {{\n    state n = \"\"\n    <button onclick={{() => {{ n = {read} }}}}>{{n}}</button>\n}}\nroute GET / = <html><body><C/></body></html>\n")
    }

    #[test]
    fn a_value_made_by_a_source() {
        both("q1691a", &[("main.qwe", &page("let build_id = uuid()", "build_id"))], &format!("main.qwe:4: `build_id` is made by `uuid()` on the server (main.qwe:1), {TAIL}"));
        // Through a function, at the line that calls it; a name of its own in Unicode.
        both("q1691b", &[("main.qwe", &page("fn load() {\n    return env(\"SECRET\")\n}\nlet clé = load()", "clé"))], &format!("main.qwe:7: `clé` is made by `load()` on the server (main.qwe:4), {TAIL}"));
        // Made of another such value: what made that one, followed; a site's, by its name (found in
        // slice K's review).
        both("q1691f", &[("main.qwe", &page("let home = env(\"HOME\") ?? \"\"\nlet shown = upper(home)", "shown"))], &format!("main.qwe:5: `shown` is made by `env(\"HOME\")` on the server (main.qwe:1), {TAIL}"));
        both("q1691g", &[("main.qwe", &page("let K = [1].map((x) => crypto.token())", "str(K)"))], &format!("main.qwe:4: `K` is made by `crypto.token()` on the server (main.qwe:1), {TAIL}"));
        both("q1691h", &[("main.qwe", &page("site shop = \"https://shop.example.com\"\nlet K = shop", "str(K)"))], &format!("main.qwe:5: `K` comes from `shop` on the server (main.qwe:2), {TAIL}"));
        // Made in a file of `let`s alone: by its file, as `check` says it (found in the third review).
        both("q1691i", &[("main.qwe", &page("import \"lib.qwe\" use k\nlet x = k", "str(x)")), ("lib.qwe", "let k = uuid()\n")], &format!("main.qwe:5: `x` is made by `uuid()` on the server (lib.qwe:1), {TAIL}"));
        // A public variable, and plain values: sent, as before.
        for head in ["let k = env(\"PUBLIC_KEY\") ?? \"none\"", "let k = \"plain\" + \"é\""] {
            let d = Dir::new("q1691e", &[("main.qwe", &page(head, "k"))]);
            let built = d.quillo(&["build", "main.qwe"], &[]);
            assert!(built.status.success(), "{head}: {}", String::from_utf8_lossy(&built.stderr));
        }
    }

    /// A function a map holds, by its field.
    #[test]
    fn a_function_a_value_holds() {
        both(
            "q1691c",
            &[("main.qwe", &page("import \"lib.qwe\" use rules", "rules.check(\"x\")")), ("lib.qwe", "let rules = {\n    name: \"r\",\n    check: (x) => read_file(x)\n}\n")],
            "main.qwe:4: `rules.check` reads a file (`read_file(x)`, lib.qwe:3), which the browser cannot do: make it a `server fn`",
        );
    }

    /// Read in a helper: what made it, then the way.
    #[test]
    fn read_in_a_helper() {
        both(
            "q1691d",
            &[("main.qwe", &page("let cfg = env(\"DATABASE_URL\")\nfn show() {\n    return cfg\n}", "show()"))],
            "main.qwe:3: `cfg` is made by `env(\"DATABASE_URL\")` on the server (main.qwe:1), which would be sent to every browser, and `show` runs in the browser for <C> (called at main.qwe:7): make `show` a `server fn`",
        );
    }

}

// ---- Q-1695: --no-build's reasons -------------------------------------------------------------

mod q1695_no_build_reasons {
    use super::*;

    const APP: &str = "component C() {\n    state n = 0\n    <button onclick={() => { n += 1 }}>{n}</button>\n}\nroute GET / = <html><body><C/></body></html>\n";
    const TAIL: &str = " (--no-build compiles nothing: run `quillo build` again)\n";

    fn no_build(d: &Dir, extra: &[&str]) -> String {
        let mut args = vec!["run", "main.qwe", "--no-build", "--port", "0"];
        args.extend_from_slice(extra);
        let o = d.quillo(&args, &[]);
        assert!(!o.status.success());
        String::from_utf8_lossy(&o.stderr).into_owned()
    }

    fn manifest(d: &Dir, f: impl Fn(&mut serde_json::Value)) {
        let p = d.0.join(".quillo/client/manifest.json");
        let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        f(&mut m);
        std::fs::write(&p, serde_json::to_vec(&m).unwrap()).unwrap();
    }

    #[test]
    fn one_reason_for_each_cause() {
        let d = Dir::new("q1695", &[("main.qwe", APP), ("lib.qwe", "fn x() = 1\n")]);
        let build = || assert!(d.quillo(&["build", "main.qwe"], &[]).status.success());
        build();
        manifest(&d, |m| m["quillo_version"] = "0.8.22".into());
        assert_eq!(no_build(&d, &[]), format!("quillo: main.qwe: .quillo/client was built by quillo 0.8.22, and this is {}{TAIL}", env!("CARGO_PKG_VERSION")));
        build();
        manifest(&d, |m| m["version"] = 1.into());
        assert_eq!(no_build(&d, &[]), format!("quillo: main.qwe: .quillo/client was written in another form (manifest 1, and this quillo reads 2){TAIL}"));
        build();
        manifest(&d, |m| m["runtime_sha256"] = "0".repeat(64).into());
        assert_eq!(no_build(&d, &[]), format!("quillo: main.qwe: .quillo/client was built by another build of quillo {} (its browser runtime differs){TAIL}", env!("CARGO_PKG_VERSION")));
        build();
        assert_eq!(no_build(&d, &["--base", "/shop"]), format!("quillo: main.qwe: .quillo/client was built for the program mounted at the root, and it is at `/shop`{TAIL}"));
        build();
        let rel = std::fs::read_dir(d.0.join(".quillo/client/r")).unwrap().next().unwrap().unwrap().file_name().to_string_lossy().into_owned();
        std::fs::remove_file(d.0.join(".quillo/client/r").join(&rel)).unwrap();
        assert_eq!(no_build(&d, &[]), format!("quillo: main.qwe: .quillo/client is missing r/{rel}{TAIL}"));
        build();
        std::fs::write(d.0.join("main.qwe"), format!("{APP}// é\n")).unwrap();
        assert_eq!(no_build(&d, &[]), format!("quillo: main.qwe: .quillo/client was built from other source (main.qwe changed since){TAIL}"));
        // Built again: served, the form that keeps working.
        build();
        let s = Served::new(&d, &["--no-build"]);
        assert!(support::send(s.port, "GET", "/", &[], "").body.contains("<button"));
    }
}

// ---- Q-1696: why a channel refused the page -----------------------------------------------------

mod q1696_channel_refusals {
    use super::*;

    #[test]
    fn a_refusal_says_why() {
        let src = r#"channel.on("vip", (m) => null, { join: (peer) => false })
channel.on("bad", (m) => null, { join: (peer) => fail_now(peer) })
channel.on("open", (m) => null)

fn fail_now(p) {
    let e = err("no")
    return e.unwrap()
}

component Room() {
    state got = []
    let _vip = channel.open("vip", (m) => { got = got + ["vip"] })
    let _bad = channel.open("bad", (m) => { got = got + ["bad"] })
    let _open = channel.open("open", (m) => { got = got + ["open"] })
    <ul id="s">{for t in got => <li>{t}</li>}</ul>
}

route GET / = <html><body><Room/></body></html>
"#;
        let d = Dir::new("q1696", &[("main.qwe", src)]);
        assert!(d.quillo(&["check", "main.qwe"], &[]).status.success(), "{}", d.said(&["check", "main.qwe"]));
        let s = Served::new(&d, &[]);
        // Nothing to click: the joins answer as the page starts.
        let Some(r) = clicked_warned(&s, &["body"], &[], 2) else { return };
        let mut warned = lines(&r, "warned");
        warned.sort();
        assert_eq!(
            warned,
            vec!["quillo: channel `bad` refused this page: its `join` failed (see the server's log)", "quillo: channel `vip` refused this page: its `join` returned false"]
        );
        assert!(s.log().contains("quillo: error in channel bad"), "{}", s.log());
    }
}

// ---- Q-1691's second review: a chain of values is followed in linear time ----------------------

mod q1691_chains_are_followed_once {
    use super::*;

    /// `let a0 = env("SECRET")`, `let aN = aN-1` to `n`, and `reads` handlers reading the last ones.
    fn chain(n: usize, reads: usize) -> String {
        let mut s = String::from("let a0 = env(\"SECRET\")\n");
        for i in 1..=n {
            s.push_str(&format!("let a{} = a{}\n", i, i - 1));
        }
        s.push_str("component C() {\n    state s = \"\"\n    <div>\n");
        for k in 0..reads {
            s.push_str(&format!("        <button onclick={{() => {{ s = str(a{}) }}}}>x</button>\n", n - k));
        }
        s.push_str("    </div>\n}\nroute GET / = <html><body><C/></body></html>\n");
        s
    }

    /// The least of three runs' times, and what the last said.
    fn timed(d: &Dir, args: &[&str]) -> (Duration, String) {
        let mut best = Duration::MAX;
        let mut said = String::new();
        for _ in 0..3 {
            let t = Instant::now();
            let o = d.quillo(args, &[]);
            best = best.min(t.elapsed());
            said = String::from_utf8_lossy(&o.stderr).into_owned();
        }
        (best, said)
    }

    /// `build` of a chain six times as long takes about six times as long, not 36 (it walked the
    /// whole program at each step), and names what made the value.
    #[test]
    fn a_long_chain_is_followed_in_linear_time() {
        let small = Dir::new("q1691-10k", &[("main.qwe", &chain(10_000, 1))]);
        let big = Dir::new("q1691-60k", &[("main.qwe", &chain(60_000, 1))]);
        let (t10, said10) = timed(&small, &["build", "main.qwe"]);
        let (t60, said60) = timed(&big, &["build", "main.qwe"]);
        assert!(said10.contains("`a10000` is made by `env(\"SECRET\")` on the server (main.qwe:1)"), "{said10}");
        assert!(said60.contains("`a60000` is made by `env(\"SECRET\")` on the server (main.qwe:1)"), "{said60}");
        let ratio = t60.as_secs_f64() / t10.as_secs_f64();
        assert!(ratio < 15.0, "60,000 took {:?}, 10,000 {:?}: {:.1} times", t60, t10, ratio);
    }

    /// `check` of 1,000 reads of a chain of 30,000 takes about what 10 reads take (K2 took 38 times,
    /// following the whole chain for each read): each value is followed once.
    #[test]
    fn many_reads_follow_a_chain_once() {
        let few = Dir::new("q1691-few", &[("main.qwe", &chain(30_000, 10))]);
        let many = Dir::new("q1691-many", &[("main.qwe", &chain(30_000, 1000))]);
        let (t_few, said_few) = timed(&few, &["check", "main.qwe"]);
        let (t_many, said_many) = timed(&many, &["check", "main.qwe"]);
        assert!(said_few.contains("`a29991` is made by `env(\"SECRET\")` on the server (main.qwe:1)"), "{}", &said_few[..said_few.len().min(400)]);
        assert_eq!(said_many.matches("is made by `env(\"SECRET\")` on the server (main.qwe:1)").count(), 1000, "{}", &said_many[..said_many.len().min(400)]);
        let ratio = t_many.as_secs_f64() / t_few.as_secs_f64();
        assert!(ratio < 12.0, "1,000 reads took {:?}, 10 {:?}: {:.1} times", t_many, t_few, ratio);
    }
}

// ---- Q-1633's second review: a function called by another name -----------------------------------

mod q1633_called_by_another_name {
    use super::*;

    /// `use two as one`: the browser says `one`, as `quillo check` does.
    #[test]
    fn the_browser_says_the_name_the_file_calls_it() {
        let main = "import \"lib.qwe\" use two as one\n\ncomponent C() {\n    state s = \"\"\n    <div><button id=\"al\" onclick={() => { s = one(\"a\", \"b\") }}>x</button><button id=\"ty\" onclick={() => { s = one(5) }}>t</button><span id=\"s\">{s}</span></div>\n}\nroute GET / = <html><body><C/></body></html>\n";
        let d = Dir::new("q1633-as", &[("main.qwe", main), ("lib.qwe", "fn two(x: str) {\n    return x\n}\n")]);
        let checked = d.said(&["check", "main.qwe"]);
        assert!(checked.contains("main.qwe:5: error: `one` takes 1 argument, got 2: one(x: str), lib.qwe:1"), "{checked}");
        // Its type by that name too (found in the third review).
        assert!(checked.contains("main.qwe:5: error: argument `x` of `one` must be str, got int"), "{checked}");
        let s = Served::new(&d, &["--no-check"]);
        let Some(r) = clicked(&s, &["#al", "#ty"], &[]) else { return };
        assert_eq!(
            lines(&r, "said"),
            vec![
                "== #al",
                "quillo: in <C>, onclick on <button id=\"al\">: `one` takes 1 argument, got 2: one(x: str) (run with --watch for the .qwe line)",
                "== #ty",
                "quillo: in <C>, onclick on <button id=\"ty\">: argument `x` of `one` must be str, got int 5 (run with --watch for the .qwe line)",
            ]
        );
    }
}

// ---- The browser's own words, under --watch: what the coverage run found no test for ------------

mod browser_words {
    use super::*;

    /// A decimal past the largest, a map field missing from a `list<Item>` argument, a result that
    /// is not its `list<int>`, a method one letter off (swapped, or one too many), JSON in single
    /// quotes or with a stray character, and an `http.get` given its options as headers: each says
    /// in the browser what the server says (FEEDBACK108.md, Q-1605, Q-1640, Q-1642, Q-1647,
    /// Q-1649, Q-1655; branch feedback107-109).
    #[test]
    fn the_browser_says_what_the_server_says() {
        let main = r#"type Item = { n: int }
fn total(xs: list<Item>) -> int {
    return len(xs)
}
fn ids(xs: list) -> list<int> {
    return xs
}
component App() {
    state s = ""
    state raw = json.parse("[{\"m\": 1}]")
    state words = json.parse("[\"a\"]")
    state m = json.parse("{\"a\": 1}")
    state big = "79228162514264337593543950335"
    state single = "[1, 'b']"
    state stray = "[true, null, @]"
    <div>
        <p id="s">{s}</p>
        <button id="dec" @click={() => { s = str(dec(big) * dec("2")) }}>dec</button>
        <button id="miss" @click={() => { s = str(total(raw)) }}>miss</button>
        <button id="ret" @click={() => { s = str(ids(words)) }}>ret</button>
        <button id="swap" @click={() => { s = str(m.lne()) }}>swap</button>
        <button id="drop" @click={() => { s = str(m.lenn()) }}>drop</button>
        <button id="single" @click={() => { s = str(json.parse(single)) }}>single</button>
        <button id="stray" @click={() => { s = str(json.parse(stray)) }}>stray</button>
        <button id="http" @click={() => { let _r = http.get("/nothing", { timeout: 5 }) }}>http</button>
        <button id="zero" @click={() => { s = str(dec(big) / dec("0")) }}>zero</button>
        <button id="fits" @click={() => { s = str(ids(json.parse("[1, 2]"))) }}>fits</button>
    </div>
}
route GET / = <html><body><App/></body></html>
"#;
        let d = Dir::new("words", &[("main.qwe", main)]);
        let s = Served::new(&d, &["--watch"]);
        let Some(r) = clicked(&s, &["#dec", "#miss", "#ret", "#swap", "#drop", "#single", "#stray", "#http", "#zero", "#fits"], &[]) else { return };
        let said = lines(&r, "said").join("\n");
        let shown: Vec<String> = r["shown"].as_array().unwrap().iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
        let all = format!("{said}\n{}", shown.join("\n"));
        for want in [
            "decimal overflow: 79228162514264337593543950335m * 2m is past the largest dec",
            "argument `xs` of `total` must be list<Item>, but `xs[0].n` is missing",
            "`ids` must return list<int>, but",
            "has no method `lne` (did you mean `len`?)",
            "has no method `lenn` (did you mean `len`?)",
            "text is written in double quotes, not single",
            "`@` is not a value",
            "division by zero",
        ] {
            assert!(all.contains(want), "{want}\n--- said and shown ---\n{all}");
        }
        // A result of its shape is given back as it is.
        assert_eq!(shown.last().map(String::as_str), Some("[1, 2]"), "{all}");
        let warned = lines(&r, "warned").join("\n");
        assert!(warned.contains("`http.get`'s second argument is the headers, and `timeout` is an option: http.get(url, null, { timeout: … })"), "{warned}");
    }
}
