//! FEEDBACK77.md: a program's pages in a browser that runs no script. Q-1141: a part that waits
//! (`defer`) comes a second time as plain markup, in a `<noscript>` (branch no-js).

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
