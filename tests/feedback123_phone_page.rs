//! FEEDBACK123 (the personal ledger as a phone app), the part a real page decides: the script a
//! phone app runs before every page (`embed::SHELL_JS`) reads a form's address, method and
//! encoding by attribute, the submit button's first (Q-1993). Run in Chrome, since what went wrong
//! is the page's own rule that a field named `action` stands for the form's `action`.
//! Branch feedback123-130.

mod support;

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn quillo() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_quillo")))
}

fn wait_for(c: &mut Child, within: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + within;
    loop {
        if let Some(s) = c.try_wait().unwrap() {
            return Some(s);
        }
        if Instant::now() > deadline {
            let _ = c.kill();
            let _ = c.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// One Chrome at a time: several at once overload small CI machines.
fn chrome_turn() -> std::sync::MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// The shell's script for `bodies` ("bridge": Android; "bytes": iOS) run in a page at `/t/page`
/// as a shell runs it, what it posts to the app kept in `msgs`; then `body`, with
/// `send(html, button)`: the form in `html` put in the page and sent by the button `button`
/// selects (by nothing when null). It gives what the script posted (`to`: the address's path and
/// query; `type`, `body`), or `{ left: true }` for a form the script left to the page.
fn in_chrome(name: &str, bodies: &str, body: &str) -> Option<serde_json::Value> {
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return None;
    };
    let _turn = chrome_turn();
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = Dir(support::temp_dir(&format!("f123p-{}-{}", name, N.fetch_add(1, Ordering::SeqCst))));
    std::fs::write(dir.0.join("main.qwe"), "route GET /t/page = <html><head><title>t</title></head><body><p>t</p></body></html>\n").unwrap();
    let log = dir.0.join("log.txt");
    let mut child = Command::new(quillo())
        .arg("run")
        .arg(dir.0.join("main.qwe"))
        .args(["--port", "0"])
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let port = support::port_in_log(&mut child, &log, Duration::from_secs(30));
    let _guard = support::Guard::new(child);
    let shell = quillo::embed::shell_js("window.__post", bodies);
    let script = format!(
        r#"(async () => {{
  const tick = (ms) => new Promise((r) => setTimeout(r, ms));
  const wait = async (f, ms = 5000) => {{ const end = Date.now() + ms; while (Date.now() < end) {{ if (f()) return true; await tick(10); }} return false; }};
  const msgs = [], seen = [];
  window.__post = (m) => msgs.push(JSON.parse(m));
  {shell};
  // After the shell's listener (the document's, capturing): whether it took the form, and no
  // form of the test leaves the page.
  window.addEventListener("submit", (e) => {{ seen.push(e.defaultPrevented); e.preventDefault(); }});
  const send = async (html, button) => {{
    const d = document.createElement("div");
    d.innerHTML = html;
    document.body.appendChild(d);
    const f = d.querySelector("form"), by = button ? d.querySelector(button) : null;
    const n = msgs.length, s = seen.length;
    if (by) f.requestSubmit(by); else f.requestSubmit();
    await wait(() => seen.length > s);
    const took = seen[s] === true && await wait(() => msgs.length > n);
    d.remove();
    if (!took) return {{ left: seen[s] === false }};
    const m = msgs[n], u = new URL(m.url);
    return {{ op: m.op, method: m.method, origin: u.origin === location.origin, to: u.pathname + u.search, type: m.headers["content-type"] || "", body: atob(m.body) }};
  }};
  let out;
  try {{ out = await (async () => {{
{body}
  }})(); }} catch (e) {{ out = {{ exception: String((e && e.stack) || e) }}; }}
  document.body.dataset.result = JSON.stringify(out);
}})();"#
    );
    let t = dir.0.join("t.js");
    std::fs::write(&t, script).unwrap();
    let run = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/run.js");
    let mut c = Command::new("node")
        .env_remove("QUILLO_PAGE_FOCUS")
        .env_remove("QUILLO_PAGE_CDP")
        .arg(&run)
        .arg(&chrome)
        .arg(format!("http://127.0.0.1:{}/t/page", port))
        .arg(dir.0.join("profile"))
        .arg("60000")
        .arg(&t)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("node");
    let (mut so, mut se) = (c.stdout.take().unwrap(), c.stderr.take().unwrap());
    let t1 = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = std::io::Read::read_to_end(&mut so, &mut v);
        v
    });
    let t2 = std::thread::spawn(move || {
        let mut v = String::new();
        let _ = std::io::Read::read_to_string(&mut se, &mut v);
        v
    });
    let status = wait_for(&mut c, Duration::from_secs(120));
    let (stdout, stderr) = (t1.join().unwrap(), t2.join().unwrap());
    assert!(status.is_some_and(|s| s.success()), "{}\n{}", stderr, std::fs::read_to_string(&log).unwrap_or_default());
    let v: serde_json::Value = serde_json::from_slice(&stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&stdout)));
    assert!(v.get("exception").is_none(), "{}", v);
    Some(v)
}

/// `cases` (a name, a form's HTML, the button that sends it or "") sent one after the other;
/// each one's result by its name.
fn sent(name: &str, bodies: &str, cases: &[(&str, &str, &str)]) -> Option<serde_json::Value> {
    let list: Vec<serde_json::Value> = cases.iter().map(|(n, html, by)| serde_json::json!([n, html, if by.is_empty() { serde_json::Value::Null } else { (*by).into() }])).collect();
    let body = format!("const out = {{}};\nfor (const [n, html, by] of {}) out[n] = await send(html, by);\nreturn out;", serde_json::Value::Array(list));
    in_chrome(name, bodies, &body)
}

fn posted(v: &serde_json::Value, case: &str) -> (String, String) {
    let c = &v[case];
    assert_eq!((c["op"].as_str(), c["method"].as_str(), c["origin"].as_bool()), (Some("post"), Some("POST"), Some(true)), "{}: {}", case, c);
    (c["to"].as_str().unwrap().to_string(), c["body"].as_str().unwrap().to_string())
}

fn left(v: &serde_json::Value, case: &str) {
    assert_eq!(v[case], serde_json::json!({ "left": true }), "{}: the page sends this one itself", case);
}

/// The report's three forms, as the Android app sends them: a field named `action` (the form went
/// to `/[object HTMLInputElement]`), a field named `method` (the script threw and the web view
/// posted with no body), and a button's `formaction` (the form's own action ran instead).
#[test]
fn q1993_a_field_named_action_or_method_and_a_buttons_formaction_are_sent_as_a_browser_sends_them() {
    let Some(v) = sent(
        "report",
        "bridge",
        &[
            ("a", r#"<form method="post" action="/do"><input name="action" value="archive"/><button>A</button></form>"#, "button"),
            ("b", r#"<form method="post" action="/do"><input name="method" value="put"/><button>B</button></form>"#, "button"),
            ("c", r#"<form method="post" action="/do"><input name="x" value="1"/><button formaction="/other">C</button></form>"#, "button"),
        ],
    ) else {
        return;
    };
    assert_eq!(posted(&v, "a"), ("/do".into(), "action=archive".into()));
    assert_eq!(posted(&v, "b"), ("/do".into(), "method=put".into()));
    assert_eq!(posted(&v, "c"), ("/other".into(), "x=1".into()));
    assert_eq!(v["a"]["type"], "application/x-www-form-urlencoded;charset=UTF-8");
}

/// The button's attributes come first, each of the three; without a button (`requestSubmit()`
/// alone, the Enter key in a form with none) the form's own are read; and an attribute a button
/// has but leaves empty is the button's still, as in a browser (`formaction=""` is the page's
/// own address, not the form's action).
#[test]
fn q1993_the_submit_buttons_attributes_come_first_and_the_forms_own_without_one() {
    let two = r#"<form method="post" action="/save"><input name="note" value="thé 山 &amp; more"/><button id="s" name="then" value="list">Save</button><button id="d" formaction="/delete?id=7" name="then" value="gone">Delete</button><input id="i" type="submit" formaction="/other" value="Other"/></form>"#;
    let Some(v) = sent(
        "buttons",
        "bridge",
        &[
            ("save", two, "#s"),
            ("delete", two, "#d"),
            ("input", two, "#i"),
            ("none", two, ""),
            // The method: a button turns a GET form into a post, and a post into a GET.
            ("get_made_post", r#"<form action="/q"><input name="x" value="1"/><button formmethod="post">Go</button></form>"#, "button"),
            ("post_made_get", r#"<form method="post" action="/q"><input name="x" value="1"/><button formmethod="get">Go</button></form>"#, "button"),
            ("post_made_dialog", r#"<form method="post" action="/q"><button formmethod="dialog">Go</button></form>"#, "button"),
            ("upper", r#"<form method="POST" action="/q"><input name="x" value="1"/><button>Go</button></form>"#, "button"),
            ("button_upper", r#"<form action="/q"><input name="x" value="1"/><button formmethod="PoSt">Go</button></form>"#, "button"),
            // The encoding: the button's, and a field named `enctype` is a field.
            ("multipart_by_button", r#"<form method="post" action="/up"><input name="x" value="1"/><button formenctype="multipart/form-data">Go</button></form>"#, "button"),
            ("plain_by_button", r#"<form method="post" action="/up" enctype="multipart/form-data"><input name="x" value="1"/><button formenctype="application/x-www-form-urlencoded">Go</button></form>"#, "button"),
            ("field_named_enctype", r#"<form method="post" action="/up" enctype="multipart/form-data"><input name="enctype" value="e"/><input name="action" value="a"/><input name="method" value="m"/><button>Go</button></form>"#, "button"),
            // Empty attributes of the button's are the button's.
            ("empty_formaction", r#"<form method="post" action="/save"><input name="x" value="1"/><button formaction="">Go</button></form>"#, "button"),
            ("empty_formmethod", r#"<form method="post" action="/save"><button formmethod="">Go</button></form>"#, "button"),
            ("empty_formenctype", r#"<form method="post" action="/save" enctype="multipart/form-data"><input name="x" value="1"/><button formenctype="">Go</button></form>"#, "button"),
        ],
    ) else {
        return;
    };
    assert_eq!(posted(&v, "save"), ("/save".into(), "note=th%C3%A9+%E5%B1%B1+%26+more&then=list".into()));
    assert_eq!(posted(&v, "delete"), ("/delete?id=7".into(), "note=th%C3%A9+%E5%B1%B1+%26+more&then=gone".into()));
    assert_eq!(posted(&v, "input").0, "/other");
    assert_eq!(posted(&v, "none"), ("/save".into(), "note=th%C3%A9+%E5%B1%B1+%26+more".into()));
    assert_eq!(posted(&v, "get_made_post"), ("/q".into(), "x=1".into()));
    left(&v, "post_made_get");
    left(&v, "post_made_dialog");
    assert_eq!(posted(&v, "upper"), ("/q".into(), "x=1".into()));
    assert_eq!(posted(&v, "button_upper"), ("/q".into(), "x=1".into()));
    let multipart = |case: &str| {
        let t = v[case]["type"].as_str().unwrap();
        assert!(t.starts_with("multipart/form-data; boundary="), "{}: {}", case, t);
        posted(&v, case).1
    };
    assert!(multipart("multipart_by_button").contains("name=\"x\"\r\n\r\n1\r\n"));
    assert_eq!(posted(&v, "plain_by_button"), ("/up".into(), "x=1".into()));
    assert_eq!(v["plain_by_button"]["type"], "application/x-www-form-urlencoded;charset=UTF-8");
    let fields = multipart("field_named_enctype");
    assert_eq!(posted(&v, "field_named_enctype").0, "/up");
    for f in ["name=\"enctype\"\r\n\r\ne\r\n", "name=\"action\"\r\n\r\na\r\n", "name=\"method\"\r\n\r\nm\r\n"] {
        assert!(fields.contains(f), "{}", fields);
    }
    assert_eq!(posted(&v, "empty_formaction"), ("/t/page".into(), "x=1".into()));
    left(&v, "empty_formmethod");
    assert_eq!(posted(&v, "empty_formenctype"), ("/save".into(), "x=1".into()));
}

/// What kept working: a form with no action or an empty one goes to the page's own address, a
/// relative one is read from the page's base, a GET form and a form for another site are the
/// page's to send, and a form some script of the page took is left alone.
#[test]
fn q1993_the_forms_that_went_right_before_still_do() {
    let Some(v) = in_chrome(
        "kept",
        "bridge",
        r#"
const out = {};
out.no_action = await send(`<form method="post"><input name="x" value="1"/><button>Go</button></form>`, "button");
out.empty_action = await send(`<form method="post" action=""><input name="x" value="1"/><button>Go</button></form>`, "button");
out.relative = await send(`<form method="post" action="save?n=1"><input name="x" value="1"/><button>Go</button></form>`, "button");
out.whole = await send(`<form method="post" action="${location.origin}/whole"><input name="x" value="1"/><button>Go</button></form>`, "button");
out.get = await send(`<form action="/q"><input name="x" value="1"/><button>Go</button></form>`, "button");
out.no_method_field_named_method = await send(`<form action="/q"><input name="method" value="post"/><button>Go</button></form>`, "button");
out.other_site = await send(`<form method="post" action="https://example.com/x"><input name="x" value="1"/><button>Go</button></form>`, "button");
out.other_site_by_button = await send(`<form method="post" action="/x"><input name="x" value="1"/><button formaction="https://example.com/x">Go</button></form>`, "button");
out.no_address = await send(`<form method="post" action="http://[bad"><input name="x" value="1"/><button>Go</button></form>`, "button");
out.empty = await send(`<form method="post" action="/none"><button>Go</button></form>`, "button");
// The page's base decides a relative address, as for a link.
const base = document.createElement("base");
base.href = "/sub/dir/";
document.head.appendChild(base);
out.from_base = await send(`<form method="post" action="save"><input name="x" value="1"/><button>Go</button></form>`, "button");
out.no_action_with_base = await send(`<form method="post"><input name="x" value="1"/><button>Go</button></form>`, "button");
base.remove();
// A script of the page's that takes the form first: not the shell's.
window.addEventListener("submit", (e) => { if (e.target.id === "mine") e.preventDefault(); }, true);
const d = document.createElement("div");
d.innerHTML = `<form id="mine" method="post" action="/mine"><input name="x" value="1"/><button>Go</button></form>`;
document.body.appendChild(d);
const n = msgs.length;
d.querySelector("form").requestSubmit();
await tick(300);
out.taken_by_the_page = msgs.length - n;
d.remove();
return out;
"#,
    ) else {
        return;
    };
    assert_eq!(posted(&v, "no_action"), ("/t/page".into(), "x=1".into()));
    assert_eq!(posted(&v, "empty_action"), ("/t/page".into(), "x=1".into()));
    assert_eq!(posted(&v, "relative"), ("/t/save?n=1".into(), "x=1".into()));
    assert_eq!(posted(&v, "whole"), ("/whole".into(), "x=1".into()));
    left(&v, "get");
    left(&v, "no_method_field_named_method");
    left(&v, "other_site");
    left(&v, "other_site_by_button");
    left(&v, "no_address");
    assert_eq!(posted(&v, "empty"), ("/none".into(), "".into()));
    assert_eq!(posted(&v, "from_base"), ("/sub/dir/save".into(), "x=1".into()));
    assert_eq!(posted(&v, "no_action_with_base"), ("/t/page".into(), "x=1".into()));
    assert_eq!(v["taken_by_the_page"], 0, "a form the page's script took is the page's");
}

/// On iOS the scheme carries a form's bytes, so only a form with a file goes through the script:
/// that one is read by attribute too, and one without a file is still the page's to send.
#[test]
fn q1993_on_ios_a_form_with_a_file_is_read_by_attribute_and_one_without_is_the_pages() {
    let Some(v) = sent(
        "bytes",
        "bytes",
        &[
            ("file_and_action", r#"<form method="post" action="/up" enctype="multipart/form-data"><input name="action" value="archive"/><input type="file" name="f"/><button>Go</button></form>"#, "button"),
            ("file_and_formaction", r#"<form method="post" action="/up" enctype="multipart/form-data"><input type="file" name="f"/><button formaction="/other">Go</button></form>"#, "button"),
            ("file_made_get", r#"<form method="post" action="/up"><input type="file" name="f"/><button formmethod="get">Go</button></form>"#, "button"),
            ("no_file", r#"<form method="post" action="/do"><input name="action" value="archive"/><button formaction="/other">Go</button></form>"#, "button"),
        ],
    ) else {
        return;
    };
    let (to, body) = posted(&v, "file_and_action");
    assert_eq!(to, "/up");
    assert!(body.contains("name=\"action\"\r\n\r\narchive\r\n") && body.contains("name=\"f\"; filename=\"\""), "{}", body);
    assert!(v["file_and_action"]["type"].as_str().unwrap().starts_with("multipart/form-data; boundary="));
    assert_eq!(posted(&v, "file_and_formaction").0, "/other");
    left(&v, "file_made_get");
    left(&v, "no_file");
}

/// A form is sent as a browser sends it: after the page's own handlers, and not where one of them
/// prevented it. The script listened on the document's way down, before them all, so a form whose
/// `@submit` found a field wrong was posted anyway, in an app and not in a browser
/// (FEEDBACK111.md, Q-1753; branch phone-finish).
#[test]
fn q1753_a_form_the_page_prevents_is_not_sent() {
    let form = r#"<form method="post" action="/save"><input name="x" value="1"/><button>Go</button></form>"#;
    let Some(v) = in_chrome(
        "prevented",
        "bridge",
        &format!(
            r#"const html = {};
    const out = {{}};
    // Posts made while one form is sent with `how` listening: where, and by whom it was ended.
    const one = async (where, how) => {{
      const n = msgs.length, host = document.createElement("div");
      host.innerHTML = html;
      document.body.appendChild(host);
      const f = host.querySelector("form"), at = {{ form: f, above: host, document }}[where];
      let ran = 0;
      const l = (e) => {{ ran++; how(e); }};
      at.addEventListener("submit", l);
      // No form of the test leaves the page, sent or not, stopped or not: after the script's own.
      f.target = "nowhere";
      const keep = document.createElement("iframe"); keep.name = "nowhere"; document.body.appendChild(keep);
      f.requestSubmit(f.querySelector("button"));
      await tick(150);
      at.removeEventListener("submit", l);
      host.remove(); keep.remove();
      return {{ ran, sent: msgs.slice(n).map((m) => m.op + " " + new URL(m.url).pathname + " " + atob(m.body)) }};
    }};
    for (const where of ["form", "above", "document"]) {{
      out[where + " prevents"] = await one(where, (e) => e.preventDefault());
      out[where + " looks"] = await one(where, () => {{}});
    }}
    // Stopped on its way, and not prevented: a browser sends it.
    out["form stops"] = await one("form", (e) => e.stopPropagation());
    out["form stops and prevents"] = await one("form", (e) => {{ e.stopPropagation(); e.preventDefault(); }});
    out["above stops"] = await one("above", (e) => e.stopPropagation());
    out["above stops and prevents"] = await one("above", (e) => {{ e.preventDefault(); e.stopPropagation(); }});
    out["document stops"] = await one("document", (e) => e.stopPropagation());
    // The same form twice: each is sent once.
    const d = document.createElement("div"); d.innerHTML = html; document.body.appendChild(d);
    const n = msgs.length, f = d.querySelector("form");
    f.requestSubmit(); await wait(() => msgs.length > n); f.requestSubmit(); await wait(() => msgs.length > n + 1); await tick(100);
    out.twice = msgs.length - n;
    return out;"#,
            serde_json::json!(form)
        ),
    ) else {
        return;
    };
    let sent = serde_json::json!({ "ran": 1, "sent": ["post /save x=1"] });
    let kept = serde_json::json!({ "ran": 1, "sent": [] });
    for at in ["form", "above", "document"] {
        assert_eq!(v[format!("{at} prevents")], kept, "{at}: {v}");
        assert_eq!(v[format!("{at} looks")], sent, "{at}: {v}");
    }
    assert_eq!(v["form stops"], sent, "{v}");
    assert_eq!(v["form stops and prevents"], kept, "{v}");
    assert_eq!(v["above stops"], sent, "{v}");
    assert_eq!(v["above stops and prevents"], kept, "{v}");
    assert_eq!(v["document stops"], sent, "{v}");
    assert_eq!(v["twice"], 2, "{v}");
}

/// The script says which page the window has, as it starts and as the page is shown again as it
/// was: what the page before it left open is closed by that (tests/feedback111_bridge.rs). Its
/// number is the part its connections' numbers begin with; a frame says nothing, as its page is
/// still there (FEEDBACK111.md, Q-1754; branch phone-finish).
#[test]
fn q1754_a_page_says_it_is_there_and_a_frame_does_not() {
    let Some(v) = in_chrome(
        "page",
        "bridge",
        &format!(
            r#"const first = msgs.slice();
    window.dispatchEvent(new PageTransitionEvent("pageshow", {{ persisted: false }}));
    const fresh = msgs.length;
    window.dispatchEvent(new PageTransitionEvent("pageshow", {{ persisted: true }}));
    const back = msgs.slice(fresh);
    let wire;
    document.dispatchEvent(new CustomEvent("quillo-wire", {{ detail: (w) => {{ wire = w; }} }}));
    wire.socket("/_quillo/live");
    const opened = msgs[msgs.length - 1];
    const f = document.createElement("iframe"); document.body.appendChild(f);
    const framed = []; f.contentWindow.__post = (m) => framed.push(m);
    f.contentWindow.eval({});
    return {{ first, fresh, back, opened, framed }};"#,
            serde_json::json!(quillo::embed::shell_js("window.__post", "bridge"))
        ),
    ) else {
        return;
    };
    let id = v["first"][0]["id"].as_u64().unwrap();
    assert_eq!(v["first"], serde_json::json!([{ "op": "page", "id": id }]), "{v}");
    assert_eq!(id % (1 << 20), 0, "{v}");
    assert_eq!(v["fresh"], 1, "{v}");
    assert_eq!(v["back"], v["first"], "{v}");
    assert_eq!((v["opened"]["op"].as_str(), v["opened"]["id"].as_u64().map(|n| n >> 20)), (Some("open"), Some(id >> 20)), "{v}");
    assert_eq!(v["framed"], serde_json::json!([]), "{v}");
}
