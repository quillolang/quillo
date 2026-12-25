//! FEEDBACK77.md: a program's pages in a browser that runs no script. Q-1141: a part that waits
//! (`defer`) comes a second time as plain markup, in a `<noscript>`. Q-1140: a form whose `action`
//! is a `server fn` calls it, with a script and without (branch no-js).

mod support;

use quillo::server::{HttpRequest, HttpResponse};
use quillo::Interp;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn app(src: &str) -> Interp {
    let mut it = Interp::new(std::path::Path::new("."));
    it.load_source(src, "main.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

fn ask(it: &mut Interp, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> HttpResponse {
    it.handle(&HttpRequest {
        method: method.into(),
        url: url.into(),
        headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        body: body.to_vec(),
        remote: "127.0.0.1".into(),
    })
}

fn page(it: &mut Interp, url: &str) -> String {
    let r = ask(it, "GET", url, &[], b"");
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    String::from_utf8(r.body).unwrap()
}

const RULE: &str = "<noscript><style>[data-qd]{display:none!important}</style></noscript>";

/// The copies of a page's parts, as they were sent, in order: not the rule at the end.
fn copies(page: &str) -> Vec<&str> {
    page.split("<noscript>").skip(1).map(|r| &r[..r.find("</noscript>").unwrap()]).filter(|c| !c.starts_with("<style>[data-qd]")).collect()
}

/// `f` in a component that defers `v`, alone on a page.
fn one(markup: &str) -> String {
    format!(
        "server fn load() -> str = \"loaded\"\ncomponent Part() {{\n    state v = defer(load())\n    {}\n}}\nroute GET / = <html><body><Part/><footer>end</footer></body></html>\n",
        markup
    )
}

#[test]
fn a_waiting_part_comes_as_plain_markup_too() {
    let mut it = app(
        r#"
server fn slow(n: int) -> list = ["a", "<b>&\"'", "é山"]
component Reviews(n: int) {
    state secret_props = "kept"
    state rs = defer(slow(n))
    <div>{rs == null ? <p>Loading…</p> : <ul title={rs[1]}>{for r in rs => <li>{r}</li>}</ul>}<i>{secret_props}</i></div>
}
route GET / = <html><body><h1>P</h1><Reviews n={1}/><Reviews n={2}/><footer>end</footer></body></html>
route GET /none = <html><body><p>plain</p></body></html>
"#,
    );
    let html = page(&mut it, "/");
    let c = copies(&html);
    assert_eq!(c.len(), 2, "{}", html);
    assert_eq!(c[0], "<div><ul title=\"&lt;b&gt;&amp;&quot;&#39;\"><li>a</li><li>&lt;b&gt;&amp;&quot;&#39;</li><li>é山</li></ul><i>kept</i></div>");
    assert_eq!(c[0], c[1]);
    // No island: no state, no props, no nonce; the part beside it has them.
    assert!(!c[0].contains("data-") && html.contains("<template data-qt=\"0\"><quillo-island"), "{}", html);
    // Each after its part and the line that swaps it in, the rule once, after the last, then the
    // end of the page.
    let at = |s: &str| html.find(s).unwrap_or_else(|| panic!("no {}: {}", s, html));
    assert!(at("<footer>") < at("data-qt=\"0\"") && at(".swap(\"0\")") < at("<noscript><div>") && at("<noscript><div>") < at("data-qt=\"1\""), "{}", html);
    assert_eq!(html.matches(RULE).count(), 1);
    assert!(html.ends_with(&format!("{}</body></html>", RULE)), "{}", html);
    // A page that waits for nothing has none of it.
    let plain = page(&mut it, "/none");
    assert!(!plain.contains("noscript"), "{}", plain);
}

/// To a browser that runs scripts a `<noscript>` is text up to `</noscript`: none in the copy but
/// its own last, whatever the program's raw markup holds, or what follows it would run.
#[test]
fn nothing_in_a_part_ends_its_copy_early() {
    for (raw, copy) in [
        ("<p>a</noscript><script>bad()</script></p>", "<p>a</x-noscript><script>bad()</script></p>"),
        ("<a title='</NoScript x><img src=x>'>t</a>", "<a title='</x-NoScript x><img src=x>'>t</a>"),
        ("<noscript><b>js off</b></noscript>", "<x-noscript><b>js off</b></x-noscript>"),
        ("</noscript/><i>x</i></noscript\n>", "</x-noscript/><i>x</i></x-noscript\n>"),
        // Near ones are left.
        ("</noscrip></ noscript><nos>", "</noscrip></ noscript><nos>"),
    ] {
        let src = one(&format!("<div>{{raw({:?})}}{{v}}</div>", raw)).replace("\\'", "'");
        let html = page(&mut app(&src), "/");
        let start = html.find("<noscript><div>").unwrap_or_else(|| panic!("{}", html)) + 10;
        let (all, rule) = html[start..].split_once(RULE).unwrap();
        assert_eq!(rule, "</body></html>");
        let inner = all.strip_suffix("</noscript>").unwrap();
        assert!(!inner.to_ascii_lowercase().contains("</noscript"), "{}", inner);
        assert!(inner.contains(copy), "{}\n{}", copy, inner);
    }
    // A visitor's own text is escaped already, in the text and in an attribute.
    let src = "server fn load(q: str) -> str = q\ncomponent Part(q: str) {\n    state v = defer(load(q))\n    <p title={v ?? \"\"}>{v}</p>\n}\nroute GET / = <html><body><Part q={request.query.q}/></body></html>\n";
    let html = page(&mut app(src), "/?q=%3C%2Fnoscript%3E%3Cscript%3Ebad()%3C%2Fscript%3E");
    assert_eq!(copies(&html), ["<p title=\"&lt;/noscript&gt;&lt;script&gt;bad()&lt;/script&gt;\">&lt;/noscript&gt;&lt;script&gt;bad()&lt;/script&gt;</p>"]);
}

/// Parts of a table or of a drawing stand in one: outside it the parser drops their tags.
#[test]
fn parts_of_a_table_and_of_a_drawing_stand_in_one() {
    for (markup, around, copy) in [
        ("<tr><td>{v}</td></tr>", ("<table>", "</table>"), "<table><tr><td>loaded</td></tr></table>"),
        ("<tbody><tr><td>{v}</td></tr></tbody>", ("<table>", "</table>"), "<table><tbody><tr><td>loaded</td></tr></tbody></table>"),
        ("<td>{v}</td>", ("<table><tr>", "</tr></table>"), "<table><tr><td>loaded</td></tr></table>"),
        ("<th>{v}</th>", ("<table><tr>", "</tr></table>"), "<table><tr><th>loaded</th></tr></table>"),
        ("<g><text>{v}</text></g>", ("<svg>", "</svg>"), "<svg overflow=\"visible\"><g><text>loaded</text></g></svg>"),
        ("<li>{v}</li>", ("<ul>", "</ul>"), "<li>loaded</li>"),
        ("<track-list>{v}</track-list>", ("", ""), "<track-list>loaded</track-list>"),
    ] {
        let src = one(markup).replace("<Part/>", &format!("{}<Part/>{}", around.0, around.1));
        let html = page(&mut app(&src), "/");
        assert_eq!(copies(&html), [copy], "{}", html);
    }
    // One that shows nothing once it has its data.
    let html = page(&mut app(&one("v == null ? <p>wait</p> : null")), "/");
    assert_eq!(copies(&html), [""], "{}", html);
}

/// A part that fails has no copy; the rule is there where any part came, as the ones that came
/// are shown further down.
#[test]
fn a_part_that_fails_has_no_copy() {
    let src = r#"
server fn load(n: int) -> int = 10 / n
component Part(n: int) {
    state v = defer(load(n))
    <p>{v == null ? "waiting" : v}</p>
}
route GET /one = <html><body><Part n={0}/><Part n={5}/></body></html>
route GET /all = <html><body><Part n={0}/></body></html>
"#;
    let mut it = app(src);
    let html = page(&mut it, "/one");
    assert_eq!(copies(&html), ["<p>2</p>"], "{}", html);
    assert_eq!(html.matches(RULE).count(), 1);
    let html = page(&mut it, "/all");
    assert!(!html.contains("noscript") && html.contains("waiting"), "its placeholder stays: {}", html);
}

fn dir(name: &str, src: &str) -> PathBuf {
    let d = support::temp_dir(&format!("f77-{}", name));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    d
}

/// A body sent in chunks, put together.
fn whole(body: &str) -> String {
    let (mut rest, mut out) = (body, String::new());
    while let Some((n, r)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(n, 16).unwrap();
        out.push_str(&r[..n]);
        if n == 0 {
            break;
        }
        rest = &r[n + 2..];
    }
    out
}

const LATER: &str = r#"
server fn slow(n: int) -> str {
    sleep(50)
    "part " + n
}
component Later(n: int) {
    state v = defer(slow(n))
    <p class="later">{v == null ? "Loading…" : v}</p>
}
"#;

/// Over a connection the parts come one by one, and a page's policy lets the rule through: by its
/// hash where it names what a `<style>` may be, and as it is where that is any or not said.
#[test]
fn a_streamed_page_and_its_policy_carry_the_copies() {
    let hash = "'sha256-".to_string() + &quillo::crypto_b64(&<sha2::Sha256 as sha2::Digest>::digest(b"[data-qd]{display:none!important}")) + "'";
    let policies = ["default-src 'self'", "style-src 'self'", "style-src-elem 'self'; style-src-attr 'unsafe-inline'", "style-src 'self' 'unsafe-inline'", "img-src 'self'", ""];
    let mut src = LATER.to_string();
    for (i, p) in policies.iter().enumerate() {
        if !p.is_empty() {
            src.push_str(&format!("site_headers(\"/p{}\", {{ \"content-security-policy\": \"{}\" }})\n", i, p));
        }
        src.push_str(&format!("route GET /p{} = <html><head><title>p</title></head><body><Later n={{1}}/><Later n={{2}}/></body></html>\n", i));
    }
    let d = dir("policy", &src);
    let s = support::serve(&d.join("main.qwe"), &[]);
    for (i, p) in policies.iter().enumerate() {
        for early in [false, true] {
            let headers: &[(&str, &str)] = if early { &[("Sec-Purpose", "prefetch")] } else { &[] };
            let a = support::send(s.port, "GET", &format!("/p{}", i), headers, "");
            assert_eq!(a.status, 200, "{}", a.body);
            let body = if early { a.body.clone() } else { whole(&a.body) };
            assert_eq!(copies(&body), ["<p class=\"later\">part 1</p>", "<p class=\"later\">part 2</p>"], "{} {}: {}", p, early, a.body);
            assert_eq!(body.matches(RULE).count(), 1);
            // (A page made whole has its loader's tags after them.)
            assert!(early || body.ends_with(&format!("{}</body></html>", RULE)), "{}", body);
            let got = a.header("content-security-policy").unwrap_or("");
            assert_eq!(got.matches(&hash).count(), usize::from(i < 3), "{}: {}", p, got);
            assert_eq!(got.contains("'unsafe-inline'"), p.contains("'unsafe-inline'"), "{}", got);
        }
        let head = support::send(s.port, "HEAD", &format!("/p{}", i), &[], "");
        assert_eq!((head.status, head.body.as_str()), (200, ""));
    }
}

/// `body` run in a page of `src`'s program, with `off(path)`: the program's page at `path` in a
/// frame that runs no script (a sandbox lets forms be sent and this page read it, no more), and
/// `on(path)`: in one that does, its components taken up. What it returns.
fn in_chrome(name: &str, src: &str, body: &str) -> Option<serde_json::Value> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return None;
    };
    let d = dir(name, &format!("route GET /_t = <html><head><title>t</title></head><body><p>t</p></body></html>\n{}", src));
    let s = support::serve(&d.join("main.qwe"), &[]);
    let script = format!(
        r#"(async () => {{
  const tick = (ms) => new Promise((r) => setTimeout(r, ms));
  const wait = async (f, ms = 10000) => {{ const end = Date.now() + ms; while (Date.now() < end) {{ try {{ if (f()) return true; }} catch (_) {{}} await tick(20); }} return false; }};
  const frame = async (path, sandbox) => {{
    const f = document.createElement("iframe");
    f.style.width = "800px"; f.style.height = "600px";
    if (sandbox) f.setAttribute("sandbox", "allow-same-origin allow-forms");
    f.src = path;
    document.body.appendChild(f);
    await new Promise((r) => f.addEventListener("load", r, {{ once: true }}));
    return f;
  }};
  const off = (path) => frame(path, true);
  const on = async (path) => {{ const f = await frame(path, false); await wait(() => f.contentWindow[Symbol.for("quillo")] && f.contentWindow[Symbol.for("quillo")].booted); return f; }};
  // The frame's next page, once `f` has sent it there.
  const next = async (f, go) => {{ const p = new Promise((r) => f.addEventListener("load", r, {{ once: true }})); go(f.contentDocument); await p; return f.contentDocument; }};
  const text = (f) => f.contentDocument.body.innerText.replace(/\s+/g, " ").trim();
  let out;
  try {{ out = await (async () => {{
{body}
  }})(); }} catch (e) {{ out = {{ exception: String((e && e.stack) || e) }}; }}
  document.body.dataset.result = JSON.stringify(out);
}})();"#
    );
    let t = d.join("t.js");
    std::fs::write(&t, script).unwrap();
    let mut c = Command::new("node")
        .env_remove("QUILLO_PAGE_FOCUS")
        .env_remove("QUILLO_PAGE_CDP")
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/run.js"))
        .arg(&chrome)
        .arg(format!("http://127.0.0.1:{}/_t", s.port))
        .arg(d.join("profile"))
        .arg("60000")
        .arg(&t)
        .stdout(std::fs::File::create(d.join("said.json")).unwrap())
        .stderr(std::fs::File::create(d.join("err.txt")).unwrap())
        .stdin(Stdio::null())
        .spawn()
        .expect("node");
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(s) = c.try_wait().unwrap() {
            break Some(s);
        }
        if Instant::now() > deadline {
            let _ = c.kill();
            let _ = c.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let read = |f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default();
    assert!(status.is_some_and(|s| s.success()), "{}", read("err.txt"));
    let v: serde_json::Value = serde_json::from_str(&read("said.json")).unwrap_or_else(|e| panic!("{}: {}", e, read("said.json")));
    assert!(v.get("exception").is_none(), "{}", v);
    Some(v)
}

/// With no script the parts are read, their placeholders gone; with it each is in its place and
/// said once, and what raw markup holds is not let out of its copy.
#[test]
fn a_browser_shows_the_parts_with_and_without_scripts() {
    let src = LATER.to_string()
        + r#"
component Raw() {
    state v = defer(slow(3))
    <div>{raw("<b title='</noscript><p id=out>out</p>'>raw</b>")} {v}</div>
}
component Row() {
    state v = defer(slow(4))
    <tr><td>{v == null ? "Loading…" : v}</td></tr>
}
route GET /p = <html><body><h1>Top</h1><Later n={1}/><Raw/><table><Row/></table><footer>Foot</footer></body></html>
"#;
    let Some(v) = in_chrome(
        "parts",
        &src,
        r##"
    const a = await off("/p"), b = await on("/p");
    await wait(() => b.contentDocument.querySelectorAll("template[data-qt]").length === 0);
    const doc = a.contentDocument;
    return {
      off: text(a), on: text(b), out: b.contentDocument.querySelectorAll("#out").length, outOff: doc.querySelectorAll("#out").length,
      hidden: [...doc.querySelectorAll("[data-qd]")].map((e) => a.contentWindow.getComputedStyle(e).display),
      cells: doc.querySelectorAll("td").length, scripts: b.contentDocument.querySelectorAll("script").length > 0,
    };
"##,
    ) else {
        return;
    };
    assert_eq!(v["off"], "Top Foot part 1 raw part 3 part 4", "{}", v);
    assert_eq!(v["on"], "Top part 1 raw part 3 part 4 Foot", "{}", v);
    assert_eq!((&v["out"], &v["outOff"]), (&0.into(), &0.into()), "{}", v);
    assert_eq!(v["hidden"], serde_json::json!(["none", "none", "none"]));
    assert_eq!(v["cells"], 2, "{}", v);
}

// ---- Q-1140: `<form action={add_note}>` ----------------------------------------------------------

const MULTI: &str = "multipart/form-data; boundary=XX";

/// A multipart body of these fields; a value `@name` is a file of that name holding "bytes".
fn multipart(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut b = String::new();
    for (k, v) in fields {
        match v.strip_prefix('@') {
            Some(f) => b.push_str(&format!("--XX\r\nContent-Disposition: form-data; name=\"{k}\"; filename=\"{f}\"\r\nContent-Type: text/plain\r\n\r\nbytes\r\n")),
            None => b.push_str(&format!("--XX\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")),
        }
    }
    b.push_str("--XX--\r\n");
    b.into_bytes()
}

/// What the browser sends with a form of a page at `from`.
fn sent_from(from: &'static str) -> Vec<(&'static str, &'static str)> {
    vec![("content-type", MULTI), ("host", "shop.test"), ("origin", "http://shop.test"), ("sec-fetch-site", "same-origin"), ("referer", from)]
}

fn post(it: &mut Interp, name: &str, fields: &[(&str, &str)]) -> HttpResponse {
    ask(it, "POST", &format!("/_quillo/form/{}", name), &sent_from("http://shop.test/notes?page=2"), &multipart(fields))
}

/// The same, sent by the runtime: its answer's JSON.
fn post_js(it: &mut Interp, name: &str, fields: &[(&str, &str)]) -> (u16, serde_json::Value) {
    let mut h = sent_from("http://shop.test/notes?page=2");
    h.push(("x-quillo-form", "1"));
    let r = ask(it, "POST", &format!("/_quillo/form/{}", name), &h, &multipart(fields));
    assert_eq!(header(&r, "x-quillo-answer"), "1");
    (r.status, serde_json::from_slice(&r.body).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&r.body))))
}

fn header<'a>(r: &'a HttpResponse, name: &str) -> &'a str {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map_or("", |(_, v)| v)
}

fn body(r: &HttpResponse) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

/// A program with `f`, which gives what it was given as text, kept in `got`.
fn heard(f: &str) -> Interp {
    app(&format!("let got = \"\"\nfn heard(v) {{\n    got = json.stringify(v)\n    null\n}}\nserver fn f{}\nroute GET / = got\n", f))
}

fn got(it: &mut Interp) -> String {
    body(&ask(it, "GET", "/", &[], b""))
}

const FORMS: &str = r#"
server fn add(text: str, n: int = 1) { null }
server fn inner(x: str) for ["other"] { null }
fn plain(x) = x
view Pure(save) = <form action={save}><input name="text"/></form>
view Own() = <form method="post" enctype="application/x-www-form-urlencoded" action={add} class="c" {...{ id: "i" }}><input name="text"/></form>
component Form() {
    state draft = ""
    <form action={add}><input name="text" value={draft}/></form>
}
route GET /v = <html><body><Pure save={add}/></body></html>
route GET /own = <html><body><Own/></body></html>
route GET /c = <html><body><Form/></body></html>
route GET /none = <html><body><Pure save={plain}/><Pure save={null}/><form action="/x"></form><form {...{ action: add }}></form><a action={add}>x</a></body></html>
"#;

/// The server writes the address, `post` and `multipart/form-data` on a form whose action is a
/// server fn, in a view and in a component, but not what the form has written out; and no
/// attribute for any other function, as before.
#[test]
fn a_forms_action_may_be_a_server_fn() {
    let mut it = app(FORMS);
    let door = "action=\"/_quillo/form/add\" method=\"post\" enctype=\"multipart/form-data\"";
    assert!(page(&mut it, "/v").contains(&format!("<form {}><input name=\"text\"></form>", door)), "{}", page(&mut it, "/v"));
    assert!(page(&mut it, "/c").contains(&format!("<form {}>", door)), "{}", page(&mut it, "/c"));
    let own = page(&mut it, "/own");
    assert!(own.contains("action=\"/_quillo/form/add\"") && own.matches("method=").count() == 1 && own.matches("enctype=").count() == 1, "{}", own);
    let none = page(&mut it, "/none");
    assert!(!none.contains("_quillo/form") && none.contains("<form action=\"/x\">") && none.contains("<form></form>") && none.contains("<a>x</a>"), "{}", none);
    // Under a mount's prefix, the address the visitor's browser sees.
    let mut it = app(FORMS);
    it.base = "/shop".into();
    assert!(page(&mut it, "/v").contains("action=\"/shop/_quillo/form/add\""));
}

/// With no script: the function runs with the fields as its arguments, and the answer is a 303 to
/// the page the form was on. With one, JSON.
#[test]
fn a_form_calls_its_server_fn() {
    let src = r#"
let notes = []
server fn add_note(text: str) {
    if text == "" { return err("Write something first") }
    if text == "gone" { return redirect("/notes/1") }
    if text == "away" { return redirect("https://example.com/", 307) }
    if text == "boom" { return 1 / len("") }
    if text == "page" { return respond(409, <p>taken</p>, { "x-own": "1" }) }
    if text == "plain" { reply 409 "taken" }
    if text == "fine" { return respond(200, "fine", { "x-own": "1" }) }
    if text == "map" { return err({ field: "text" }) }
    notes = notes + [text]
    len(notes)
}
route GET / = notes
"#;
    let mut it = app(src);
    let r = post(&mut it, "add_note", &[("text", "é & <b>"), ("other", "x")]);
    assert_eq!((r.status, header(&r, "location"), body(&r).as_str()), (303, "/notes?page=2", ""));
    assert_eq!(header(&r, "cache-control"), "no-store");
    assert_eq!(post_js(&mut it, "add_note", &[("text", "two")]), (200, serde_json::json!({ "ok": true })));
    assert_eq!(body(&ask(&mut it, "GET", "/", &[], b"")), "[\"é & <b>\",\"two\"]");

    // What the function says went wrong is read, escaped; and its own failure is not.
    let r = post(&mut it, "add_note", &[("text", "")]);
    assert_eq!((r.status, header(&r, "content-type")), (422, "text/html; charset=utf-8"));
    assert!(body(&r).contains("<p>Write something first</p>") && body(&r).contains("<a href=\"/notes?page=2\">"), "{}", body(&r));
    assert_eq!(post_js(&mut it, "add_note", &[("text", "")]), (422, serde_json::json!({ "err": "Write something first" })));
    assert_eq!(post_js(&mut it, "add_note", &[("text", "map")]).0, 422);
    let r = post(&mut it, "add_note", &[("text", "boom")]);
    assert_eq!(r.status, 500);
    assert!(body(&r).contains("internal error in `add_note`") && !body(&r).contains("division"), "{}", body(&r));
    assert_eq!(post_js(&mut it, "add_note", &[("text", "boom")]), (500, serde_json::json!({ "err": "internal error in `add_note`" })));

    // Its redirect is followed, with a GET; its own answer sent as it is.
    let r = post(&mut it, "add_note", &[("text", "gone")]);
    assert_eq!((r.status, header(&r, "location")), (303, "/notes/1"));
    let r = post(&mut it, "add_note", &[("text", "away")]);
    assert_eq!((r.status, header(&r, "location")), (303, "https://example.com/"));
    assert_eq!(post_js(&mut it, "add_note", &[("text", "gone")]), (200, serde_json::json!({ "go": "/notes/1" })));
    let r = post(&mut it, "add_note", &[("text", "page")]);
    assert_eq!((r.status, body(&r).as_str(), header(&r, "x-own")), (409, "<p>taken</p>", "1"));
    assert_eq!(post_js(&mut it, "add_note", &[("text", "page")]), (409, serde_json::json!({ "err": "the form was refused (409)" })));
    assert_eq!(post_js(&mut it, "add_note", &[("text", "plain")]), (409, serde_json::json!({ "err": "taken" })));
    assert_eq!(post_js(&mut it, "add_note", &[("text", "fine")]), (200, serde_json::json!({ "ok": true })));

    // `application/x-www-form-urlencoded` too.
    let mut h = sent_from("http://shop.test/");
    h[0].1 = "application/x-www-form-urlencoded";
    let r = ask(&mut it, "POST", "/_quillo/form/add_note", &h, b"text=a+b%C3%A9");
    assert_eq!((r.status, header(&r, "location")), (303, "/"));
    assert!(body(&ask(&mut it, "GET", "/", &[], b"")).contains("a bé"));
}

/// A field's text is made its parameter's type, as a route's form is; one left empty, unticked or
/// not there is the default, null, false or an empty list.
#[test]
fn a_forms_fields_are_made_the_parameters_types() {
    let cases: &[(&str, &[(&str, &str)], &str)] = &[
        ("(n: int, x: float, b: bool, d: date) = heard([n, x, b, d])", &[("n", "12"), ("x", "1.5"), ("b", "on"), ("d", "2026-12-25")], "[12,1.5,true,\"2026-12-25\"]"),
        ("(b: bool, s: str) = heard([b, s])", &[("s", "")], "[false,\"\"]"),
        ("(n: int = 7, s: str = \"d\", last: str) = heard([n, s, last])", &[("n", ""), ("last", "z")], "[7,\"d\",\"z\"]"),
        ("(n: int?, m: int | null) = heard([n, m])", &[("n", "")], "[null,null]"),
        ("(tags: list<str>) = heard(tags)", &[("tags", "a"), ("x", "-"), ("tags", "b")], "[\"a\",\"b\"]"),
        ("(tags: list<int>) = heard(tags)", &[("tags[]", "1"), ("tags[]", "2")], "[1,2]"),
        ("(tags: list<str>) = heard(tags)", &[], "[]"),
        ("(tags: list<str> = [\"none\"]) = heard(tags)", &[], "[\"none\"]"),
        ("(any) = heard(any)", &[("any", "5")], "\"5\""),
        ("(name: str) = heard(name)", &[("name", "first"), ("name", "last")], "\"last\""),
        ("(doc: map) = heard([doc.filename, doc.size])", &[("doc", "@a.txt")], "[\"a.txt\",5]"),
        ("(doc: map?) = heard(doc)", &[], "null"),
        ("(docs: list<map>) = heard(docs | map((d) => d.filename))", &[("docs", "@a.txt")], "[\"a.txt\"]"),
        ("(docs: list<map>) = heard(docs | map((d) => d.filename))", &[("docs", "@a.txt"), ("docs", "@b.txt")], "[\"a.txt\",\"b.txt\"]"),
        ("(tags: list<str>, n: int) = heard([tags, n])", &[("tags", "a"), ("n", "4")], "[[\"a\"],4]"),
        ("() = heard(\"none\")", &[("n", "1")], "\"none\""),
    ];
    for (f, fields, want) in cases {
        let mut it = heard(f);
        let r = post(&mut it, "f", fields);
        assert_eq!(r.status, 303, "{}: {}", f, body(&r));
        assert_eq!(got(&mut it), *want, "{}", f);
    }
    // The lists of a urlencoded body.
    let mut it = heard("(tags: list<str>) = heard(tags)");
    let mut h = sent_from("http://shop.test/");
    h[0].1 = "application/x-www-form-urlencoded";
    assert_eq!(ask(&mut it, "POST", "/_quillo/form/f", &h, b"tags=a%26&&tags&tags=%C3%A9&x=1").status, 303);
    assert_eq!(got(&mut it), "[\"a&\",\"\",\"é\"]");
    // As many of them as a multipart form may have parts, and no more.
    for (n, status) in [(1000, 303), (1001, 413)] {
        let r = ask(&mut it, "POST", "/_quillo/form/f", &h, "tags=1&".repeat(n).as_bytes());
        assert_eq!(r.status, status);
        assert_eq!(got(&mut it).matches("\"1\"").count(), 1000);
    }
    // What does not fit is said by the field's name, in words, and the function does not run.
    for (f, fields, why) in [
        ("(n: int) = heard(n)", &[("n", "abc")][..], "`n` must be a whole number"),
        ("(n: int) = heard(n)", &[("n", "")][..], "`n` must be a whole number"),
        ("(n: float) = heard(n)", &[("n", "1,5")][..], "`n` must be a number"),
        ("(n: date) = heard(n)", &[("n", "2026-02-30")][..], "`n` must be a date"),
        ("(n: bool) = heard(n)", &[("n", "maybe")][..], "`n` must be yes or no"),
        ("(n: \"a\" | \"b\") = heard(n)", &[("n", "c")][..], "`n` must be \"a\" | \"b\""),
        ("(n: str) = heard(n)", &[("m", "c")][..], "the form sends no `n`"),
        ("(n: list<int>) = heard(n)", &[("n", "1"), ("n", "c")][..], "each `n` must be a whole number"),
    ] {
        let mut it = heard(f);
        let (status, j) = post_js(&mut it, "f", fields);
        assert!(status == 400 && j["err"].as_str().unwrap().starts_with(why), "{}: {}", f, j);
        assert_eq!(got(&mut it), "", "{}", f);
    }
    // A failure as an argument is made is the program's own.
    for ty in ["Doc", "list<Doc>"] {
        let mut it = app(&format!("type Doc = {{ filename: str, b: int = 1 / len(\"\") }}\nserver fn f(doc: {}) = null\n", ty));
        assert_eq!(post_js(&mut it, "f", &[("doc", "@a.txt")]), (500, serde_json::json!({ "err": "internal error in `f`" })));
    }
}

/// Its gate is a server fn's: the program's own pages, by POST, and only what they may call.
#[test]
fn a_forms_door_is_the_programs_own_pages_alone() {
    let mut it = heard("(n: str) = heard(n)");
    let b = multipart(&[("n", "1")]);
    let with = |k: &'static str, v: &'static str| {
        let mut h = sent_from("http://shop.test/");
        h.retain(|(n, _)| *n != k);
        h.push((k, v));
        h
    };
    for (h, status) in [
        (with("sec-fetch-site", "cross-site"), 403),
        (with("sec-fetch-site", "same-site"), 403),
        (vec![("content-type", MULTI), ("host", "shop.test"), ("origin", "https://evil.example")], 403),
        (with("content-type", "application/json"), 415),
        (with("content-type", "text/plain"), 415),
        (vec![("host", "shop.test")], 415),
    ] {
        let r = ask(&mut it, "POST", "/_quillo/form/f", &h, &b);
        assert_eq!(r.status, status, "{:?}", h);
    }
    for m in ["GET", "PUT", "DELETE"] {
        let r = ask(&mut it, m, "/_quillo/form/f", &sent_from("http://shop.test/"), &b);
        assert_eq!((r.status, header(&r, "allow")), (405, "POST"));
    }
    let mut kept = app("server fn f(n: str) for [\"other\"] { null }\nview V() = <form action={f}></form>\nroute GET / = <html><body><V/></body></html>\n");
    assert_eq!(post(&mut kept, "f", &[("n", "1")]).status, 404, "a service's alone");
    assert!(!page(&mut kept, "/").contains("_quillo/form"));
    for name in ["nope", "heard", "", "f/x", "%3Cb%3E"] {
        let r = post(&mut it, name, &[("n", "1")]);
        assert_eq!(r.status, 404, "{}", name);
        assert!(!body(&r).contains("<b>"), "{}", body(&r));
    }
    assert_eq!(got(&mut it), "", "none of them ran");
    // Its name as a browser writes it.
    assert_eq!(post(&mut it, "%66", &[("n", "1")]).status, 303);
}

/// The way back is a page of this site's own, whatever the `Referer` says.
#[test]
fn a_form_leads_back_to_its_own_site() {
    let to = |base: &str, h: Vec<(&str, &str)>| {
        let mut it = heard("(n: str) = heard(n)");
        it.base = base.into();
        let mut all = vec![("content-type", MULTI), ("host", "shop.test")];
        all.extend(h);
        let r = ask(&mut it, "POST", "/_quillo/form/f", &all, &multipart(&[("n", "1")]));
        assert_eq!(r.status, 303);
        header(&r, "location").to_string()
    };
    for (referer, want) in [
        ("http://shop.test/a/b?c=%20d", "/a/b?c=%20d"),
        ("http://SHOP.test/a#b", "/a"),
        ("http://shop.test", "/"),
        ("http://shop.test?q=1", "/?q=1"),
        ("http://evil.example/a", "/"),
        ("http://shop.test.evil.example/a", "/"),
        ("http://shop.test@evil.example/a", "/"),
        ("http://shop.test//evil.example/a", "/"),
        ("http://shop.test/\\evil.example", "/"),
        ("http://shop.test/a b", "/"),
        ("http://shop.test/_quillo/form/f", "/"),
        ("about:blank", "/"),
        ("", "/"),
    ] {
        assert_eq!(to("", vec![("referer", referer)]), want, "{}", referer);
    }
    assert_eq!(to("", vec![]), "/");
    // A proxy that asks by another name: the browser's word that it is this site.
    assert_eq!(to("", vec![("sec-fetch-site", "same-origin"), ("referer", "https://www.shop.com/a")]), "/a");
    // Mounted: a page under its prefix, which is not put on twice; else its first page.
    for (referer, want) in [("http://shop.test/m/a?b", "/m/a?b"), ("http://shop.test/m", "/m/"), ("http://shop.test/m?x", "/m/?x"), ("http://shop.test/mm/a", "/m/"), ("http://shop.test/a", "/m/")] {
        assert_eq!(to("/m", vec![("referer", referer)]), want, "{}", referer);
    }
}

/// Over a connection: in a program mounted under a prefix, whose page the form comes back to; and
/// what `--max-memory` refuses does not run.
#[test]
fn a_form_of_a_mounted_program_and_a_form_past_the_memory_limit() {
    let d = dir("mounted", "mount /inner = \"inner.qwe\"\nroute GET / = \"outer\"\n");
    let inner = "let got = []\nserver fn add(text: list<str>) { got = got + text\n null }\nview V() = <form action={add}></form>\nroute GET / = <html><body><V/>{len(got)}</body></html>\n";
    std::fs::write(d.join("inner.qwe"), inner).unwrap();
    let srv = support::serve_with(&d.join("main.qwe"), &["--max-memory", "64KB"]);
    let page = || support::send(srv.port, "GET", "/inner", &[], "").body;
    assert!(page().contains("<form action=\"/inner/_quillo/form/add\" method=\"post\" enctype=\"multipart/form-data\"></form>0"), "{}", page());
    let from = format!("http://127.0.0.1:{}/inner?a=1", srv.port);
    let send = |text: &str| {
        let body = String::from_utf8(multipart(&[("text", "a"), ("text", text)])).unwrap();
        support::send(srv.port, "POST", "/inner/_quillo/form/add", &[("content-type", MULTI), ("sec-fetch-site", "same-origin"), ("referer", &from)], &body)
    };
    let a = send("b");
    assert_eq!((a.status, a.header("location")), (303, Some("/inner/?a=1")), "{}", a.body);
    assert!(page().contains("</form>2"), "{}", page());
    let a = send(&"x".repeat(70_000));
    assert!(a.status >= 400 && !a.body.contains("xxx"), "{} {}", a.status, a.body);
    assert!(page().contains("</form>2"), "{}", page());
    drop(srv);
    let _ = std::fs::remove_dir_all(&d);
}

/// `<form idempotent action={pay}>`: sent twice, it runs once, and both answers are the first's.
#[test]
fn a_form_sent_twice_runs_its_server_fn_once() {
    let src = r#"
db.open(":memory:")
db.exec("create table paid (n integer)")
server fn pay(n: int) = idempotent({ required: true }, () => {
    if n < 0 { return err("no refunds") }
    if n == 7 { return redirect("/thanks") }
    db.exec("insert into paid values (?)", n)
    n
})
route GET / = db.query("select n from paid")
route GET /p = <html><body><form idempotent action={pay}><input name="n"/></form></body></html>
"#;
    let mut it = app(src);
    let html = page(&mut it, "/p");
    assert!(html.contains("action=\"/_quillo/form/pay\"") && html.contains("name=\"_idempotency_key\""), "{}", html);
    for _ in 0..2 {
        let r = post(&mut it, "pay", &[("_idempotency_key", "k1"), ("n", "5")]);
        assert_eq!((r.status, header(&r, "location")), (303, "/notes?page=2"), "{}", body(&r));
        assert_eq!(post_js(&mut it, "pay", &[("_idempotency_key", "k2"), ("n", "6")]), (200, serde_json::json!({ "ok": true })));
        assert_eq!(post_js(&mut it, "pay", &[("_idempotency_key", "k3"), ("n", "-1")]), (422, serde_json::json!({ "err": "no refunds" })));
        let r = post(&mut it, "pay", &[("_idempotency_key", "k4"), ("n", "7")]);
        assert_eq!((r.status, header(&r, "location")), (303, "/thanks"), "{}", body(&r));
    }
    assert_eq!(body(&ask(&mut it, "GET", "/", &[], b"")), "[{\"n\":5},{\"n\":6}]");
    let r = post(&mut it, "pay", &[("n", "5")]);
    assert_eq!(r.status, 400);
    assert!(body(&r).contains("<p>this request needs an Idempotency-Key header</p>"), "{}", body(&r));
}

/// What `quillo check` says of a form that calls a server fn, and of one that does not.
#[test]
fn check_reads_a_forms_fields() {
    let said = |form: &str| -> Vec<String> {
        let src = format!(
            "server fn add(title: str, n: int = 1, ok: bool = true, tags: list<str>) {{ print(title, n, ok, tags) }}\nfn local(e) = print(e)\nview Field(name: str) = <input {{name}}/>\ncomponent F() {{\n    state title = \"\"\n    {}\n}}\nroute GET / = <html><body><F/></body></html>\n",
            form
        );
        quillo::check::check_source(&src, "main.qwe", std::path::Path::new(".")).diagnostics.iter().map(|d| d.message.clone()).collect()
    };
    let none: Vec<String> = Vec::new();
    for ok in [
        "<form action={add}><input name=\"title\" value={title}/><button>Add</button></form>",
        "<form action={add}><input name=\"title\" value={title}/><input name=\"tags[]\"/><select name=\"n\"></select><button>Add</button></form>",
        "<form action={add} method=\"POST\"><textarea name=\"title\">{title}</textarea></form>",
        "<form idempotent action={add}><input name=\"title\" value={title}/></form>",
        // Fields not seen here.
        "<form action={add}><Field name=\"title\"/>{title}</form>",
        "<form action={add}><input {...{ name: \"title\" }}/>{title}</form>",
        "<form action={add}><input name={title}/></form>",
        "<form action={add}>{for t in [title] => <p><input name=\"title\" value={t}/></p>}</form>",
        "<form action={add} onsubmit={() => { let r = add(title, 1, true, []); print(r) }}><input name=\"title\" value={title}/></form>",
        "<form action=\"/\"><input name=\"other\" value={title}/></form>",
        "<form onsubmit={() => { title = \"\" }}><input value={title}/></form>",
        "<form action={add}>{for t in [title] => <p>{t}<input name=\"title\" value={t}/></p>}</form>",
        // What its spread gives may be an `action`.
        "<form {...{ id: \"f\" }} onsubmit={() => { add(title, 1, true, []); title = \"\" }}><input value={title}/></form>",
    ] {
        assert_eq!(said(ok), none, "{}", ok);
    }
    for (bad, why) in [
        ("<form action={add}><input name=\"titel\" value={title}/><input name=\"title\"/></form>", "`add` has no parameter `titel`, so this field is not sent to it (did you mean `title`?)"),
        ("<form action={add}><input name=\"n\" value={title}/></form>", "`add` needs `title`, and no field of this form has `name=\"title\"`"),
        ("<form action={add}><input name=\"title\" value={title}/><input type=\"checkbox\" name=\"ok\"/></form>", "`ok` is then its default, true"),
        ("<form action={add} method=\"get\"><input name=\"title\" value={title}/></form>", "leave `method` out"),
        ("<form action={local}><input name=\"title\" value={title}/></form>", "`local` is not a `server fn`"),
        ("<form action={() => { title = \"\" }}><input value={title}/></form>", "a path or a `server fn`'s name"),
        ("<form onsubmit={() => { add(title, 1, true, []); title = \"\" }}><input value={title}/></form>", "write `<form action={add}>`"),
    ] {
        let s = said(bad);
        assert!(s.len() == 1 && s[0].contains(why), "{}\n{:?}", bad, s);
    }
}

/// A person at the form, with a script and without: the note is saved once, and read back; what is
/// wrong is said; and with a script the page stays, the field empty again, an edit's text kept.
#[test]
fn a_browser_sends_a_form_with_and_without_scripts() {
    let src = r#"
let notes = ["first"]
let title = "Old"
let calls = 0
server fn load_notes() = notes
server fn add_note(text: str, by: str = "", doc: map? = null) {
    calls += 1
    if text == "" { return err("Write something first") }
    if text == "go" { return redirect("/n/1") }
    notes = notes + [text + (by == "" ? "" : " by " + by) + (doc == null ? "" : " with " + doc.filename)]
    null
}
server fn rename(name: str) { title = name; null }
component Notes() {
    state items = live(load_notes)
    state draft = ""
    state clicks = 0
    <div>
        <ul>{for n in items ?? [] => <li>{n}</li>}</ul>
        <form action={add_note}>
            <input name="text" value={draft}/>
            <button id="add">Add</button>
            <button id="ada" name="by" value="Ada">As Ada</button>
        </form>
        <p id="draft">[{draft}]</p>
        <button id="up" onclick={() => { clicks += 1 }}>{clicks}</button>
    </div>
}
component Title(name: str) {
    state t = name
    <form action={rename}><input id="t" name="name" value={t}/><button>Save</button></form>
}
component Kid(save) {
    state n = 0
    <form id="kid" action={save}><input name="text" value="kid"/><button onclick={() => { n += 1 }}>{n}</button></form>
}
component Pick(to: str) {
    state on = true
    <div><form id="pick" action={on ? add_note : to}><input name="text"/><button>Go</button><button type="button" id="sw" onclick={() => { on = !on }}>sw</button></form><Kid save={add_note}/></div>
}
view Bare() = <form action={add_note}><input name="text"/><button>Add</button></form>
route GET /n = <html><body><h1>Notes</h1><Notes/></body></html>
route GET /n/id:int = <html><body><h1>Note {id}</h1></body></html>
route GET /t = <html><body><h1>{title}</h1><Title name={title}/></body></html>
route GET /b = <html><body><Bare/><i>{len(notes)}</i></body></html>
route GET /k = <html><body><Pick to="/n"/></body></html>
route GET /calls = calls
"#;
    let Some(v) = in_chrome(
        "forms",
        src,
        r##"
    const q = (f, s) => f.contentDocument.querySelector(s);
    const items = (f) => [...f.contentDocument.querySelectorAll("li")].map((x) => x.textContent);
    const type = (f, s, t) => { const x = q(f, s); x.focus(); x.dispatchEvent(new Event("focusin", { bubbles: true })); x.value = t; x.dispatchEvent(new Event("input", { bubbles: true })); };
    const out = {};
    // No script: the form's own post, and the page again.
    const a = await off("/n");
    q(a, "input").value = "plain é";
    await next(a, () => q(a, "#add").click());
    out.off = [a.contentWindow.location.pathname, items(a), q(a, "input").value];
    q(a, "input").value = "two";
    await next(a, () => q(a, "#ada").click());
    out.offBy = items(a).at(-1);
    await next(a, () => q(a, "#add").click());
    out.offErr = text(a);
    out.offBack = q(a, "a").getAttribute("href");
    const g = await off("/n");
    q(g, "input").value = "go";
    await next(g, () => q(g, "#add").click());
    out.offGo = g.contentWindow.location.pathname;
    // With one.
    const b = await on("/n");
    q(b, "#up").click();
    type(b, "input", "scripted");
    await wait(() => q(b, "#draft").textContent === "[scripted]");
    q(b, "#add").click();
    out.busy = q(b, "form").getAttribute("aria-busy");
    q(b, "#add").click(); // a second click while it is on its way
    await wait(() => items(b).includes("scripted") && q(b, "input").value === "");
    out.on = [items(b).filter((x) => x === "scripted").length, q(b, "input").value, q(b, "#draft").textContent, q(b, "#up").textContent, b.contentWindow.location.pathname, q(b, "form").hasAttribute("aria-busy")];
    type(b, "input", "three");
    q(b, "#ada").click();
    await wait(() => items(b).includes("three by Ada"));
    out.onBy = items(b).at(-1);
    await wait(() => q(b, "input").value === "");
    q(b, "#add").click();
    await wait(() => q(b, "#add").validationMessage !== "");
    out.onErr = [q(b, "#add").validationMessage, q(b, "input").value];
    // The words go with the next click, which sends again.
    type(b, "input", "go");
    out.cleared = q(b, "#add").validationMessage;
    await next(b, () => q(b, "#add").click());
    out.onGo = b.contentWindow.location.pathname;
    // An edit keeps what was saved.
    const t = await on("/t");
    type(t, "#t", "New");
    q(t, "button").click();
    await wait(() => q(t, "form").getAttribute("aria-busy") === null && true);
    await tick(200);
    out.edit = q(t, "#t").value;
    // A view's form, on a page with no component: the browser's own post.
    const c = await on("/b");
    q(c, "input").value = "bare";
    const n = +q(c, "i").textContent;
    await next(c, () => q(c, "button").click());
    out.bare = [c.contentWindow.location.pathname, +q(c, "i").textContent - n];
    // The action changes with the state.
    const k = await on("/k");
    const act = () => { const f = q(k, "#pick"); return [f.getAttribute("action"), f.getAttribute("method")]; };
    out.pick = [act()];
    q(k, "#sw").click();
    await wait(() => act()[0] === "/n");
    out.pick.push(act()[0]);
    q(k, "#sw").click();
    await wait(() => act()[0] !== "/n");
    out.pick.push(act()[0]);
    // One given as a prop, and what the form came with kept.
    q(k, "#kid button").click();
    await wait(() => q(k, "#kid").getAttribute("aria-busy") === null);
    await tick(100);
    out.kid = [q(k, "#kid").getAttribute("action"), k.contentWindow.location.pathname, q(k, "#kid input").value, await (await fetch("/calls")).text()];
    return out;
"##,
    ) else {
        return;
    };
    assert_eq!(v["off"], serde_json::json!(["/n", ["first", "plain é"], ""]), "{}", v);
    assert_eq!(v["offBy"], "two by Ada", "{}", v);
    assert!(v["offErr"].as_str().unwrap().starts_with("Write something first"), "{}", v);
    assert_eq!(v["offBack"], "/n", "{}", v);
    assert_eq!(v["offGo"], "/n/1", "{}", v);
    assert_eq!(v["busy"], "true", "{}", v);
    assert_eq!(v["on"], serde_json::json!([1, "", "[]", "1", "/n", false]), "{}", v);
    assert_eq!(v["onBy"], "three by Ada", "{}", v);
    assert_eq!(v["onErr"], serde_json::json!(["Write something first", ""]), "{}", v);
    assert_eq!(v["cleared"], "", "{}", v);
    assert_eq!(v["onGo"], "/n/1", "{}", v);
    assert_eq!(v["edit"], "New", "{}", v);
    assert_eq!(v["bare"], serde_json::json!(["/b", 1]), "{}", v);
    assert_eq!(v["kid"], serde_json::json!(["/_quillo/form/add_note", "/k", "kid", "10"]), "{}", v);
    assert_eq!(v["pick"], serde_json::json!([["/_quillo/form/add_note", "post"], "/n", "/_quillo/form/add_note"]), "{}", v);
}

/// With a script, at its edges: no answer, one that is not the server's, files and boxes, the
/// person's own `onsubmit`, a button with an address of its own, and a key that is new once the
/// form was answered.
#[test]
fn a_form_in_a_browser_at_its_edges() {
    let src = r#"
db.open(":memory:")
let got = []
server fn save(text: str = "", ok: bool, doc: map? = null, kind: str = "") = idempotent(() => {
    got = got + [text + "|" + ok + "|" + (doc == null ? "" : doc.filename) + "|" + kind]
    text == "bad" ? err("No") : null
})
server fn none() = err("Said nowhere")
component All() {
    state typed = ""
    state own = 0
    <div>
        <form id="a" idempotent action={save}>
            <input name="text" oninput={(e) => { typed = upper(e.value) }}/>
            <textarea name="kind"></textarea>
            <input type="checkbox" name="ok"/>
            <input type="file" name="doc"/>
            <button>Save</button>
            <button id="else" formaction="/else">Else</button>
        </form>
        <form id="b" action={save} onsubmit={() => { own += 1 }}><input name="text"/><button>Own</button></form>
        <form id="c" action={none}></form>
        <form id="d" action={save} target="other"><button>T</button></form>
        <p id="typed">{typed}</p><p id="own">{own}</p>
    </div>
}
route GET /p = <html><body><All/></body></html>
route GET /got = got
route POST /else = <html><body><h1>else</h1></body></html>
"#;
    let Some(v) = in_chrome(
        "edges",
        src,
        r##"
    const f = await on("/p"), w = f.contentWindow, d = f.contentDocument, q = (s) => d.querySelector(s), real = w.fetch;
    const got = async () => (await (await fetch("/got")).json());
    const idle = () => wait(() => !q("#a").hasAttribute("aria-busy"));
    const save = q("#a button"), key = () => q("#a input[type=hidden]").value, out = {};
    q("#a [name=text]").focus();
    const set = (s, v) => { q(s).value = v; q(s).dispatchEvent(new w.Event("input", { bubbles: true })); };
    // No connection: said, nothing lost, and the same key when it is sent again.
    const k0 = key();
    set("#a [name=text]", "one");
    w.fetch = () => Promise.reject(new Error("down"));
    save.click(); await idle();
    out.down = [save.validationMessage, q("#a [name=text]").value, key() === k0];
    // A proxy's page.
    w.fetch = async () => new w.Response("<h1>Bad gateway</h1>", { status: 502 });
    save.click(); await idle();
    out.proxy = [save.validationMessage, key() === k0];
    w.fetch = real;
    // With a file and a box: the texts and the file go, the box stays as it is, the key is new.
    const dt = new w.DataTransfer(); dt.items.add(new w.File(["hi"], "é.txt")); q("#a [type=file]").files = dt.files;
    q("#a [type=checkbox]").checked = true;
    set("#a textarea", "k");
    save.click(); await idle();
    await wait(() => q("#typed").textContent === "");
    out.sent = [q("#a [name=text]").value, q("#a textarea").value, q("#a [type=file]").files.length, q("#a [type=checkbox]").checked, q("#typed").textContent, key() !== k0, save.validationMessage];
    out.got = await got();
    // Refused: what was typed stays, the words by the button, gone with the next key.
    set("#a [name=text]", "bad");
    save.click(); await idle();
    out.bad = [save.validationMessage, q("#a [name=text]").value, q("#typed").textContent];
    set("#a [name=text]", "x");
    out.after = save.validationMessage;
    // The page's own handler instead.
    q("#b button").click();
    await wait(() => q("#own").textContent === "1");
    out.own = [q("#own").textContent, (await got()).length];
    // Nothing to say it by: the console.
    const said = []; const err = w.console.error; w.console.error = (...a) => said.push(a.map(String).join(" "));
    q("#c").requestSubmit();
    await wait(() => said.length);
    w.console.error = err;
    out.said = said.join(" ");
    // To another window, and to a button's own address: the browser's.
    const sub = new w.SubmitEvent("submit", { bubbles: true, cancelable: true });
    w.addEventListener("submit", (e) => { if (e === sub) { out.target = e.defaultPrevented; e.preventDefault(); } });
    q("#d").dispatchEvent(sub);
    await next(f, () => q("#else").click());
    out.else = [f.contentWindow.location.pathname, text(f)];
    return out;
"##,
    ) else {
        return;
    };
    assert_eq!(v["down"], serde_json::json!(["The form could not be sent: check the connection, and try again.", "one", true]), "{}", v);
    assert_eq!(v["proxy"], serde_json::json!(["The form could not be sent (502).", true]), "{}", v);
    assert_eq!(v["sent"], serde_json::json!(["", "", 0, true, "", true, ""]), "{}", v);
    assert_eq!(v["got"], serde_json::json!(["one|true|é.txt|k"]), "{}", v);
    assert_eq!(v["bad"], serde_json::json!(["No", "bad", "BAD"]), "{}", v);
    assert_eq!(v["after"], "", "{}", v);
    assert_eq!(v["own"], serde_json::json!(["1", 2]), "{}", v);
    assert!(v["said"].as_str().unwrap().contains("Said nowhere"), "{}", v);
    assert_eq!(v["target"], false, "{}", v);
    assert_eq!(v["else"], serde_json::json!(["/else", "else"]), "{}", v);
}

/// A sign-in: the session's cookie goes with the redirect, and with the answer to the runtime.
#[test]
fn a_form_signs_a_visitor_in_and_out() {
    let src = r#"
server fn sign_in(name: str) {
    if name == "" { return err("Who?") }
    set_session({ name })
    redirect("/me")
}
server fn out() { set_session(null) }
route GET /me = <html><body>{session().name}</body></html>
"#;
    let d = dir("sign-in", src);
    let srv = support::serve_with(&d.join("main.qwe"), &[]);
    let from = format!("http://127.0.0.1:{}/me", srv.port);
    let send = |name: &str, script: bool, cookie: &str, who: &str| {
        let body = String::from_utf8(multipart(&[("name", who)])).unwrap();
        let mut h = vec![("content-type", MULTI), ("sec-fetch-site", "same-origin"), ("referer", from.as_str())];
        h.extend(script.then_some(("x-quillo-form", "1")));
        h.extend((!cookie.is_empty()).then_some(("cookie", cookie)));
        support::send(srv.port, "POST", &format!("/_quillo/form/{}", name), &h, &body)
    };
    for script in [false, true] {
        let a = send("sign_in", script, "", "ana");
        if script {
            assert_eq!((a.status, a.body.as_str()), (200, "{\"go\":\"/me\"}"));
        } else {
            assert_eq!((a.status, a.header("location")), (303, Some("/me")));
        }
        let cookie = a.header("set-cookie").expect("a session").split(';').next().unwrap().to_string();
        assert!(support::send(srv.port, "GET", "/me", &[("cookie", &cookie)], "").body.contains("<body>ana"), "{}", cookie);
        let a = send("out", script, &cookie, "");
        assert!(a.status < 400 && a.header("set-cookie").is_some_and(|c| c.contains("Max-Age=0")), "{:?}", a.headers);
        // Refused: no cookie is given.
        let a = send("sign_in", script, "", "");
        assert!(a.status == 422 && a.header("set-cookie").is_none(), "{} {:?}", a.status, a.headers);
    }
    drop(srv);
    let _ = std::fs::remove_dir_all(&d);
}

/// The runtime a page with such a form loads names the form key's field; it is kept by browsers as
/// before, in a mounted program and in development too. A page with a key, and a program's own
/// script with one, are still not.
#[test]
fn the_script_that_sends_a_form_is_kept_and_a_page_with_a_key_is_not() {
    let part = r#"
server fn add(text: str) = text
component F() {
    state t = ""
    <form action={add}><input name="text" value={t}/></form>
}
view K() = <form idempotent action={add}><input name="text"/></form>
route GET / = <html><body><F/></body></html>
route GET /key = respond(200, <html><body><K/></body></html>, { "cache-control": "public, max-age=60" })
route GET /own.js = respond(200, "const f = '_idempotency_key';", { "cache-control": "public, max-age=60", "content-type": "text/javascript" })
"#;
    let d = dir("kept", &format!("mount /inner = \"inner.qwe\"\n{}", part));
    std::fs::write(d.join("inner.qwe"), part).unwrap();
    const KEPT: Option<&str> = Some("public, max-age=31536000, immutable");
    for how in [&[][..], &["--watch"][..]] {
        let srv = support::serve_with(&d.join("main.qwe"), how);
        let cache = |url: &str| {
            let a = support::send(srv.port, "GET", url, &[], "");
            assert_eq!(a.status, 200, "{}", url);
            (a.header("cache-control").map(str::to_string), a.body)
        };
        for at in ["", "/inner"] {
            let page = cache(&format!("{}/", at)).1;
            let mut urls: Vec<String> = page.split('"').filter(|u| u.starts_with(&format!("{}/_quillo/", at)) && u.ends_with(".js")).map(str::to_string).collect();
            assert!(!urls.is_empty(), "{}", page);
            // In development the page's script loads the files by name.
            for u in urls.clone() {
                let js = cache(&u).1;
                if let Some(from) = js.split("const at = \"").nth(1).and_then(|r| r.split('"').next()) {
                    let list = js.split("for (const f of [").nth(1).and_then(|r| r.split(']').next()).unwrap();
                    urls.extend(list.split(',').map(|f| format!("{}{}", from, f.trim().trim_matches('"'))));
                }
            }
            let mut names_the_field = 0;
            for u in &urls {
                let (kept, js) = cache(u);
                assert_eq!(kept.as_deref(), KEPT, "{} {:?}", u, how);
                names_the_field += js.contains("_idempotency_key") as u32;
            }
            assert!(names_the_field > 0, "{:?}: the script this is about", urls);
            for u in ["/key", "/own.js"] {
                assert_eq!(cache(&format!("{}{}", at, u)).0.as_deref(), Some("no-store"), "{}{}", at, u);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}
