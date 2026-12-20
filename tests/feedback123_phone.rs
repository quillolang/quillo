//! FEEDBACK123 (the personal ledger as a phone app on 0.9.0), what the program's side and the
//! shell's script decide with no page: a form's answer is kept for Back and for a web view that
//! restores its history, and one no longer kept sends the page to the form (Q-1990); and a
//! page's own `fetch` follows a redirect, as a browser's does (Q-1992). With them, FEEDBACK126's
//! Q-2052: a page asked for and answered by a redirect is a page that goes on, since WebKit
//! follows no redirect an app's scheme answers with.
//! The forms a real page decides are in tests/feedback123_phone_page.rs. Branch feedback123-130.

mod support;

use quillo::embed::{bridge_message, request_of, shell_js, Program};
use quillo::server::HttpResponse;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

/// A bundle holding `main.qwe`, opened as a phone app's program.
fn open(name: &str, src: &str) -> Program {
    let root: PathBuf = std::env::temp_dir().join(format!("quillo-feedback123-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (from, to) = (root.join("bundle"), root.join("data"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::write(from.join("main.qwe"), src).unwrap();
    Program::open(&from, &to, "", "{}", "mobile").unwrap()
}

fn ask(p: &Program, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> HttpResponse {
    let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    p.request_whole(request_of(method, &format!("https://quillo.localhost{}", path), headers, body.to_vec()))
}

fn get(p: &Program, path: &str) -> HttpResponse {
    ask(p, "GET", path, &[], b"")
}

fn text(r: &HttpResponse) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

fn sent<'a>(r: &'a HttpResponse, name: &str) -> Option<&'a str> {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// A form's post as the bridge hands it over: the id of the answer kept, and the answer.
fn post_form(p: &Program, path: &str, body: &str) -> (Option<String>, HttpResponse) {
    let headers = vec![("content-type".to_string(), "application/x-www-form-urlencoded".to_string()), ("origin".to_string(), "https://quillo.localhost".to_string())];
    p.post(request_of("POST", &format!("https://quillo.localhost{}", path), headers, body.as_bytes().to_vec()))
}

/// The report's program: a form whose answer is a page when a name is missing, and a redirect
/// when it is saved; `/asked` counts how often the program ran the form's route.
const FORM: &str = r#"
let asked = 0
route GET / = <html><body><Form problem=""/></body></html>
route POST /save {
    asked = asked + 1
    let name = request.form.name ?? ""
    if name == "" { reply 422 <html><body><Form problem={`Name is needed (${request.form.n ?? "-"})`}/></body></html> }
    return redirect("/done")
}
route GET /done = <html><body><p>saved</p></body></html>
route GET /asked = asked
view Form(problem: str) = <form method="post" action="/save">
    {problem != "" && <p class="problem">{problem}</p>}
    <input name="name"/><button>Save</button>
</form>
"#;

/// The report's case, as the Android app asks: the 422 page is shown, the form is corrected and
/// saved, and Back asks for the 422 page again. Before, the second asking was a bare 404, "this
/// answer was shown already". The page is shown as it was, as often as it is asked for, and
/// the program is not asked again (the post is not sent twice).
#[test]
fn q1990_back_to_a_forms_answer_shows_it_again() {
    let p = open("back", FORM);
    let (id, first) = post_form(&p, "/save", "name=&n=caf%C3%A9");
    let id = id.expect("a page to show is kept");
    assert_eq!(first.status, 422);
    let at = format!("/_quillo/posted/{}?from=%2F", id);
    let shown = get(&p, &at);
    assert_eq!(shown.status, 422);
    assert!(text(&shown).contains("Name is needed (caf\u{e9})"), "{}", text(&shown));
    // Corrected and saved: a redirect is the page's to follow, and is not kept.
    let (none, saved) = post_form(&p, "/save", "name=Ada");
    assert_eq!((none, saved.status, sent(&saved, "location")), (None, 303, Some("/done")));
    // Back, a reload, a restore: the same page each time, with or without the `from`.
    for again in [at.as_str(), at.as_str(), &format!("/_quillo/posted/{}", id), &format!("/_quillo/posted/{}?x=1", id)] {
        let r = get(&p, again);
        assert_eq!((r.status, text(&r)), (422, text(&shown)), "{}", again);
        assert_eq!(sent(&r, "content-type"), sent(&shown, "content-type"));
    }
    assert_eq!(text(&get(&p, "/asked")), "2", "the route ran for the two posts only");
    p.stop();
}

/// The limit: sixteen answers are all kept; the seventeenth drops the first, whose address then
/// sends the page to the form it names. Each is its own page (not the last one's).
#[test]
fn q1990_the_last_sixteen_answers_are_kept_and_an_older_one_sends_the_page_to_its_form() {
    let p = open("sixteen", FORM);
    let ids: Vec<String> = (0..16).map(|i| post_form(&p, "/save", &format!("name=&n={}", i)).0.unwrap()).collect();
    for (i, id) in ids.iter().enumerate() {
        let r = get(&p, &format!("/_quillo/posted/{}?from=%2F", id));
        assert_eq!(r.status, 422, "{}", i);
        assert!(text(&r).contains(&format!("Name is needed ({})", i)), "{}: {}", i, text(&r));
    }
    let newest = post_form(&p, "/save", "name=&n=16").0.unwrap();
    let gone = get(&p, &format!("/_quillo/posted/{}?from=%2Fadd%3Fday%3D2026-12-13", ids[0]));
    assert_eq!((gone.status, sent(&gone, "location")), (303, Some("/add?day=2026-12-13")), "{}", text(&gone));
    assert_eq!(text(&gone), "", "nothing to read: the page goes on");
    assert_eq!(get(&p, &format!("/_quillo/posted/{}", ids[1])).status, 422, "the second is still kept");
    assert!(text(&get(&p, &format!("/_quillo/posted/{}", newest))).contains("(16)"));
    p.stop();
}

/// An answer that was never kept, or whose app was ended and started again (nothing is kept
/// over a start): to the form the address names, and only to a page of the program's own.
#[test]
fn q1990_an_answer_that_is_not_kept_sends_the_page_to_the_form_and_nowhere_else() {
    let p = open("gone", FORM);
    for (asked, to) in [
        ("/_quillo/posted/0123456789abcdef?from=%2F", "/"),
        ("/_quillo/posted/0123456789abcdef?from=%2Fa%2F1%2Fedit", "/a/1/edit"),
        ("/_quillo/posted/0123456789abcdef?from=%2Fcaf%25C3%25A9%3Fq%3D%25E5%25B1%25B1", "/caf%C3%A9?q=%E5%B1%B1"),
        ("/_quillo/posted/0123456789abcdef", "/"),
        ("/_quillo/posted/", "/"),
        ("/_quillo/posted/?from=%2Fadd", "/add"),
        ("/_quillo/posted/x?from=%2F%2Fevil.example%2F", "/"),
        ("/_quillo/posted/x?from=%2F%5Cevil.example", "/"),
        ("/_quillo/posted/x?from=https%3A%2F%2Fevil.example", "/"),
        ("/_quillo/posted/x?from=javascript%3Aalert(1)", "/"),
        ("/_quillo/posted/x?from=%2F_quillo%2Fposted%2Fy", "/"),
        ("/_quillo/posted/x?from=%2Fa%0D%0Ax-injected%3A%201", "/"),
    ] {
        let r = get(&p, asked);
        assert_eq!((r.status, sent(&r, "location")), (303, Some(to)), "{}", asked);
        assert_eq!(sent(&r, "x-injected"), None);
        assert_eq!(sent(&r, "cache-control"), Some("no-store"), "{}", asked);
    }
    // The page it is sent to is the form, in the app's own look.
    assert!(text(&get(&p, "/")).contains("<form method=\"post\" action=\"/save\">"));
    assert_eq!(text(&get(&p, "/asked")), "0", "no route of the program's ran for any of these");
    p.stop();
}

/// `body` run in Node beside the shell's script for `bodies`, with a page's names stood in: the
/// page is at `href` (on the Android app's origin), `posted` holds what the script sent the app,
/// `went` each address the script sent the page to, and `wire` is what the runtime is handed.
/// What `body` returns comes back as JSON.
fn in_node(bodies: &str, href: &str, body: &str) -> serde_json::Value {
    let script = format!(
        r#"
const posted = [], went = [], listeners = new Map();
const on = (k, f) => {{ const a = listeners.get(k) || []; a.push(f); listeners.set(k, a); }};
globalThis.__post = (m) => posted.push(JSON.parse(m));
globalThis.window = {{ fetch: (u, init) => globalThis.__real(u, init), addEventListener: (k, f) => on("win:" + k, f) }};
globalThis.document = {{
  addEventListener: (k, f) => on("doc:" + k, f),
  dispatchEvent: (ev) => {{ for (const f of (listeners.get("doc:" + ev.type) || [])) f(ev); }},
}};
const here = new URL({href});
globalThis.location = {{
  origin: here.origin, protocol: here.protocol, pathname: here.pathname, search: here.search,
  get href() {{ return here.href; }},
  set href(to) {{ went.push(String(to)); }},
}};
globalThis.CustomEvent = function (type, init) {{ this.type = type; this.detail = init && init.detail; }};
eval({shell});
let wire;
document.dispatchEvent(new CustomEvent("quillo-wire", {{ detail: (w) => {{ wire = w; }} }}));
const receive = (m) => document.dispatchEvent(new CustomEvent("quillo-wire-receive", {{ detail: m }}));
(async () => {{
{body}
}})().then((out) => process.stdout.write(JSON.stringify(out === undefined ? null : out)), (e) => {{ process.stderr.write(String((e && e.stack) || e)); process.exit(1); }});
"#,
        href = serde_json::to_string(href).unwrap(),
        shell = serde_json::to_string(&shell_js("globalThis.__post", bodies)).unwrap(),
    );
    let out = support::node(&script).expect("node");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout)))
}

/// The page's side: told that its form's answer is kept, the script goes to the answer with the
/// form's own address in it, written so that it comes back whole (a query, other letters).
#[test]
fn q1990_the_page_goes_to_the_kept_answer_with_the_forms_address() {
    if !support::node_check() {
        eprintln!("skipping: needs Node 22 or later");
        return;
    }
    for (href, want) in [
        ("https://quillo.localhost/add", "/_quillo/posted/abc?from=%2Fadd"),
        ("https://quillo.localhost/", "/_quillo/posted/abc?from=%2F"),
        ("https://quillo.localhost/a/1/edit?day=2026-12-13&n=2#top", "/_quillo/posted/abc?from=%2Fa%2F1%2Fedit%3Fday%3D2026-12-13%26n%3D2"),
        ("https://quillo.localhost/caf\u{e9}?q=\u{5c71} x", "/_quillo/posted/abc?from=%2Fcaf%25C3%25A9%3Fq%3D%25E5%25B1%25B1%2520x"),
        // A form sent from a kept answer (shown again with its problem) hands on the form's address.
        ("https://quillo.localhost/_quillo/posted/old?from=%2Fadd%3Fday%3D1", "/_quillo/posted/abc?from=%2Fadd%3Fday%3D1"),
        ("https://quillo.localhost/_quillo/posted/old?from=%2Fcaf%25C3%25A9", "/_quillo/posted/abc?from=%2Fcaf%25C3%25A9"),
        ("https://quillo.localhost/_quillo/posted/old", "/_quillo/posted/abc?from=%2F"),
        ("https://quillo.localhost/_quillo/posted/old?from=", "/_quillo/posted/abc?from=%2F"),
    ] {
        let v = in_node("bridge", href, r#"receive({ op: "posted", id: 7, page: "abc", location: null }); return went;"#);
        assert_eq!(v, serde_json::json!([want]), "{}", href);
    }
    // A redirect is followed as before, and the kept page is not gone to.
    let v = in_node("bridge", "https://quillo.localhost/add", r#"receive({ op: "posted", id: 7, page: null, location: "/done" }); receive(JSON.stringify({ op: "posted", id: 8, page: "abc", location: "/there" })); return went;"#);
    assert_eq!(v, serde_json::json!(["/done", "/there"]));
    // Neither a page nor a place: nothing.
    let v = in_node("bridge", "https://quillo.localhost/add", r#"receive({ op: "posted", id: 7, page: null, location: null }); receive({ op: "posted", id: 9, page: "abc", location: "javascript:alert(1)" }); return went;"#);
    assert_eq!(v, serde_json::json!(["/_quillo/posted/abc?from=%2Fadd"]), "a script's address is not gone to; the page kept is");
}

/// What the page's script writes is what the program reads: the round trip, by the bridge's own
/// messages. A form's page with a query and other letters comes back as the page had it.
#[test]
fn q1990_the_address_the_page_writes_is_the_one_the_program_sends_it_back_to() {
    if !support::node_check() {
        eprintln!("skipping: needs Node 22 or later");
        return;
    }
    let p = open("round", FORM);
    let (tx, rx) = mpsc::channel::<String>();
    let page: std::sync::Arc<dyn Fn(String) + Send + Sync> = std::sync::Arc::new(move |m| {
        let _ = tx.send(m);
    });
    let form = "https://quillo.localhost/caf\u{e9}/add?day=2026-12-13&q=\u{5c71}";
    // The post, as the shell's script sends it; the app's message back; the page's next address.
    bridge_message(&p, &serde_json::json!({ "op": "post", "id": 3, "method": "POST", "url": "https://quillo.localhost/save", "headers": { "content-type": "application/x-www-form-urlencoded" }, "body": "" }).to_string(), page.clone());
    let told = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let went = in_node("bridge", form, &format!("receive({}); return went[0];", serde_json::to_string(&told).unwrap()));
    let went = went.as_str().unwrap();
    assert!(went.starts_with("/_quillo/posted/") && went.contains("?from=%2Fcaf%25C3%25A9%2Fadd%3Fday%3D2026-12-13%26q%3D%25E5%25B1%25B1"), "{}", went);
    assert_eq!(get(&p, went).status, 422, "kept: shown");
    // The same address after the app has started again (another id stands for a keep that is
    // empty): back to the form's page, as the page had it.
    let id_at = "/_quillo/posted/".len();
    let other = format!("/_quillo/posted/{}{}", "0".repeat(16), &went[id_at + 16..]);
    let r = get(&p, &other);
    assert_eq!((r.status, sent(&r, "location")), (303, Some("/caf%C3%A9/add?day=2026-12-13&q=%E5%B1%B1")), "{}", other);
    p.stop();
}

// ---- Q-1992: a page's own `fetch` follows a redirect -------------------------------------------

const MOVES: &str = r#"
route GET / = <html><body><p>start</p></body></html>
route POST /go = redirect("/there")
route GET /hop = redirect("/there")
route GET /there = "there"
route GET /code/n:int = respond(n, "moved", { location: "/there?from=" + str(n) })
route POST /code/n:int = respond(n, "moved", { location: "/there?from=" + str(n) })
route GET /spaced = respond(302, "", { location: "  /there  " })
route GET /out = redirect("https://example.com/x")
route GET /login {
    set_session({ user: "ada" })
    return redirect("/me")
}
route GET /me = session()?.user ?? "nobody"
route GET /asks = (request.headers["x-quillo-fetch"] ?? "none") + " " + (request.headers["x-other"] ?? "none")
route POST /form {
    if (request.form.name ?? "") == "" { reply 422 "name is needed" }
    return redirect("/there")
}
"#;

const FOLLOW: (&str, &str) = ("x-quillo-fetch", "follow");

/// What the script is told of a redirect: the status and the address, by name, in a 200.
fn named(r: &HttpResponse) -> (u16, Option<&str>, Option<&str>, String) {
    (r.status, sent(r, "x-quillo-redirect"), sent(r, "x-quillo-location"), text(r))
}

/// The program's side: asked by the shell's script (`x-quillo-fetch: follow`), a redirect is a
/// 200 that names it, with no body, which every web view hands a script as it is; asked by the
/// web view itself (a page, a link), it is the redirect as before.
#[test]
fn q1992_a_redirect_is_named_to_the_script_and_sent_to_the_web_view() {
    let p = open("named", MOVES);
    // The report's two: a POST and a GET that redirect.
    assert_eq!(named(&ask(&p, "POST", "/go", &[FOLLOW], b"")), (200, Some("303"), Some("/there"), String::new()));
    let hop = ask(&p, "GET", "/hop", &[FOLLOW], b"");
    assert_eq!(named(&hop).2, Some("/there"));
    assert!(matches!(named(&hop).1, Some("302" | "303")), "{:?}", named(&hop));
    assert_eq!(sent(&hop, "location"), None, "nothing a web view would follow or refuse");
    assert_eq!(sent(&hop, "cache-control"), Some("no-store"));
    // As before without the header, or with another word in it.
    let plain = ask(&p, "POST", "/go", &[], b"");
    assert_eq!((plain.status, sent(&plain, "location"), sent(&plain, "x-quillo-redirect")), (303, Some("/there"), None));
    let other = ask(&p, "POST", "/go", &[("x-quillo-fetch", "manual")], b"");
    assert_eq!((other.status, sent(&other, "location"), sent(&other, "x-quillo-redirect")), (303, Some("/there"), None));
    // Each status that is a redirect, the name of the header in any case; the address as said.
    for code in [301, 302, 303, 307, 308] {
        for method in ["GET", "POST"] {
            let r = ask(&p, method, &format!("/code/{}", code), &[("X-Quillo-Fetch", "follow")], b"");
            let to = format!("/there?from={}", code);
            assert_eq!(named(&r), (200, Some(code.to_string().as_str()), Some(to.as_str()), String::new()), "{} {}", method, code);
        }
    }
    assert_eq!(named(&ask(&p, "GET", "/spaced", &[FOLLOW], b"")), (200, Some("302"), Some("/there"), String::new()));
    assert_eq!(named(&ask(&p, "GET", "/out", &[FOLLOW], b"")).2, Some("https://example.com/x"), "another site's address is the script's to go to");
    // A 3xx that is no redirect to follow is what it was: 300 and 305 with a Location as sent.
    for code in [300, 305, 306] {
        let r = ask(&p, "GET", &format!("/code/{}", code), &[FOLLOW], b"");
        assert_eq!((r.status, sent(&r, "x-quillo-redirect"), text(&r).as_str()), (code, None, "moved"), "{}", code);
    }
    // What is no redirect is the answer, with or without the header.
    for path in ["/there", "/", "/code/200", "/code/404", "/none"] {
        let (with, without) = (ask(&p, "GET", path, &[FOLLOW], b""), get(&p, path));
        assert_eq!((with.status, text(&with), sent(&with, "x-quillo-redirect")), (without.status, text(&without), None), "{}", path);
    }
    // The header is the script's word to the app: the program does not read it, and reads the rest.
    assert_eq!(text(&ask(&p, "GET", "/asks", &[FOLLOW, ("x-other", "kept")], b"")), "none kept");
    assert_eq!(text(&ask(&p, "GET", "/asks", &[("X-QUILLO-FETCH", "anything"), ("x-quillo-fetch", "follow")], b"")), "none none");
    // A cookie the redirect set is kept, though the script is not given the redirect.
    assert_eq!(text(&get(&p, "/me")), "nobody");
    assert_eq!(named(&ask(&p, "GET", "/login", &[FOLLOW], b"")).2, Some("/me"));
    assert_eq!(text(&ask(&p, "GET", "/me", &[FOLLOW], b"")), "ada");
    // An answer of a form that is no longer kept is a redirect like another.
    assert_eq!(named(&ask(&p, "GET", "/_quillo/posted/0123456789abcdef?from=%2Fthere", &[FOLLOW], b"")), (200, Some("303"), Some("/there"), String::new()));
    p.stop();
}

/// Over the bridge (Android, a `fetch` with a body) the same, by the bridge's own messages; and a
/// form's post, which is not a `fetch`, is told its redirect as before.
#[test]
fn q1992_the_bridge_names_a_redirect_to_a_fetch_and_not_to_a_form() {
    let p = open("bridged", MOVES);
    let (tx, rx) = mpsc::channel::<String>();
    let page: std::sync::Arc<dyn Fn(String) + Send + Sync> = std::sync::Arc::new(move |m| {
        let _ = tx.send(m);
    });
    let told = |m: serde_json::Value| -> serde_json::Value {
        bridge_message(&p, &m.to_string(), page.clone());
        serde_json::from_str(&rx.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap()
    };
    let a = told(serde_json::json!({ "op": "fetch", "id": 1, "method": "POST", "url": "https://quillo.localhost/go", "headers": { "x-quillo-fetch": "follow", "content-type": "text/plain" }, "body": "eA==" }));
    assert_eq!((a["op"].as_str(), a["id"].as_u64(), a["status"].as_u64()), (Some("answer"), Some(1), Some(200)), "{}", a);
    assert_eq!((a["headers"]["x-quillo-redirect"].as_str(), a["headers"]["x-quillo-location"].as_str(), a["body"].as_str()), (Some("303"), Some("/there"), Some("")), "{}", a);
    // A script that does not ask (a page built for an older app) is given what it was given.
    let a = told(serde_json::json!({ "op": "fetch", "id": 2, "method": "POST", "url": "https://quillo.localhost/go", "headers": {}, "body": "" }));
    assert_eq!((a["status"].as_u64(), a["headers"]["location"].as_str()), (Some(303), Some("/there")), "{}", a);
    // A form: its redirect is the page's to go to, its page is kept.
    let a = told(serde_json::json!({ "op": "post", "id": 3, "method": "POST", "url": "https://quillo.localhost/form", "headers": { "content-type": "application/x-www-form-urlencoded" }, "body": "bmFtZT1BZGE=" }));
    assert_eq!((a["op"].as_str(), a["location"].as_str(), a["page"].as_str()), (Some("posted"), Some("/there"), None), "{}", a);
    let a = told(serde_json::json!({ "op": "post", "id": 4, "method": "POST", "url": "https://quillo.localhost/form", "headers": { "content-type": "application/x-www-form-urlencoded", "x-quillo-fetch": "follow" }, "body": "" }));
    assert_eq!((a["op"].as_str(), a["location"].as_str()), (Some("posted"), None), "{}", a);
    assert!(a["page"].as_str().is_some_and(|id| id.len() == 16), "{}", a);
    p.stop();
}

/// The program's side stood in for the shell's script in Node (`in_node`): `routes(method, path,
/// headers, body)` is the program, answered by the scheme (the web view's own `fetch`, here
/// `__real`) or over the bridge (an `op: "fetch"` message, answered with `receive`), each naming a
/// redirect as `Carried` does. `calls` lists each request: how it went, its method, path and body.
const APP: &str = r#"
const calls = [];
let routes = (method, path) => ({ status: 404, headers: {}, body: "no " + method + " " + path });
const named = (a, hs) => (hs["x-quillo-fetch"] === "follow" && [301, 302, 303, 307, 308].includes(a.status) && a.headers.location
  ? { status: 200, headers: { "x-quillo-redirect": String(a.status), "x-quillo-location": a.headers.location }, body: "" } : a);
const asked = [];
globalThis.__real = async (u, init) => {
  init = init || {};
  if (init.signal && init.signal.aborted) throw new DOMException("aborted", "AbortError");
  const url = new URL(typeof Request !== "undefined" && u instanceof Request ? u.url : u, location.href);
  const method = init.method || (u instanceof Request ? u.method : "GET");
  if (url.origin !== location.origin) {
    calls.push(["outside", method, url.href, init.body ? Buffer.from(init.body).toString() : ""]);
    const r = new Response("outside");
    Object.defineProperty(r, "url", { value: url.href });
    return r;
  }
  const hs = {};
  new Headers(init.headers || {}).forEach((v, k) => { hs[k] = v; });
  const body = init.body ? Buffer.from(init.body).toString() : "";
  calls.push(["scheme", method, url.pathname + url.search, body]);
  asked.push(hs);
  const a = named(routes(method, url.pathname + url.search, hs, body), hs);
  const r = new Response(a.status === 204 || method === "HEAD" ? null : a.body, { status: a.status, headers: a.headers });
  Object.defineProperty(r, "url", { value: url.href });
  return r;
};
globalThis.__post = (m) => {
  const q = JSON.parse(m);
  posted.push(q);
  if (q.op !== "fetch") return;
  setTimeout(() => {
    const url = new URL(q.url), body = Buffer.from(q.body, "base64").toString();
    calls.push(["bridge", q.method, url.pathname + url.search, body]);
    // Names in lower case, as `bridge_message` reads them.
    const hs = Object.fromEntries(Object.entries(q.headers).map(([k, v]) => [k.toLowerCase(), v]));
    asked.push(hs);
    const a = named(routes(q.method, url.pathname + url.search, hs, body), hs);
    receive({ op: "answer", id: q.id, status: a.status, headers: a.headers, body: Buffer.from(a.body).toString("base64") });
  }, 0);
};
const to = (status, location) => ({ status, headers: { location }, body: "moved" });
const page = (body, headers = {}) => ({ status: 200, headers, body });
// What a script reads of an answer.
const read = async (r) => ({ status: r.status, ok: r.ok, redirected: r.redirected, url: r.url.replace(location.origin, ""), text: await r.text() });
const failed = async (promise) => { try { await promise; return "no error"; } catch (e) { return e.name + ": " + e.message; } };
"#;

fn fetched(bodies: &str, body: &str) -> serde_json::Value {
    in_node(bodies, "https://quillo.localhost/start/page?x=1", &format!("{}\n{}", APP, body))
}

/// The report's program, on both phones: `fetch(POST /go)` and `fetch(GET /hop)` resolve with the
/// page they were sent to, `status` 200, `ok` and `redirected` true, `url` the end's; on Android
/// the body went over the bridge and the GETs by the scheme, on iOS all by the scheme. Through
/// the page's own `fetch` (the name on `window`) and through the runtime's (`wire.fetch`).
#[test]
fn q1992_a_fetch_that_meets_a_redirect_resolves_with_the_page_it_led_to() {
    if !support::node_check() {
        eprintln!("skipping: needs Node 22 or later");
        return;
    }
    let body = r#"
routes = (method, path) => ({
  "POST /go": to(303, "/there"), "GET /hop": to(302, "/there"), "GET /there": page("there"),
}[method + " " + path] || { status: 404, headers: {}, body: "none" });
const out = {};
out.post = await read(await window.fetch("/go", { method: "POST", body: "a=1" }));
out.get = await read(await window.fetch("/hop"));
out.wire = await read(await wire.fetch("/go", { method: "post", body: new URLSearchParams({ a: "é 山" }) }));
out.plain = await read(await window.fetch("/there"));
out.none = await read(await window.fetch("/nowhere", { method: "POST", body: "x" }));
out.calls = calls;
out.asked = asked.every((hs) => hs["x-quillo-fetch"] === "follow");
return out;
"#;
    let there = serde_json::json!({ "status": 200, "ok": true, "redirected": true, "url": "/there", "text": "there" });
    for (bodies, with_body) in [("bridge", "bridge"), ("bytes", "scheme")] {
        let v = fetched(bodies, body);
        assert_eq!(v["post"], there, "{}", bodies);
        assert_eq!(v["get"], there, "{}", bodies);
        assert_eq!(v["wire"], there, "{}", bodies);
        assert_eq!(v["plain"], serde_json::json!({ "status": 200, "ok": true, "redirected": false, "url": "/there", "text": "there" }), "{}", bodies);
        assert_eq!(v["none"], serde_json::json!({ "status": 404, "ok": false, "redirected": false, "url": "/nowhere", "text": "none" }), "{}", bodies);
        assert_eq!(
            v["calls"],
            serde_json::json!([
                [with_body, "POST", "/go", "a=1"], ["scheme", "GET", "/there", ""],
                ["scheme", "GET", "/hop", ""], ["scheme", "GET", "/there", ""],
                [with_body, "POST", "/go", "a=%C3%A9+%E5%B1%B1"], ["scheme", "GET", "/there", ""],
                ["scheme", "GET", "/there", ""],
                [with_body, "POST", "/nowhere", "x"],
            ]),
            "{}",
            bodies
        );
        assert_eq!(v["asked"], true, "every request of the script's asks for a redirect by name");
    }
}

/// The Fetch standard's rules for the next request: a 303 is a GET with no body (a HEAD stays a
/// HEAD), a 301 or 302 after a POST too and after another method not, a 307 or 308 keeps the
/// method, the body and its type; an address is read from the one that redirected.
#[test]
fn q1992_the_next_request_is_made_by_the_rules_of_fetch() {
    if !support::node_check() {
        eprintln!("skipping: needs Node 22 or later");
        return;
    }
    let body = r#"
routes = (method, path, hs, body) => {
  const m = /^\/code\/(\d+)$/.exec(path);
  if (m) return to(+m[1], "/echo");
  if (path === "/echo") return page(method + " [" + body + "] " + (hs["content-type"] || "no type") + " " + (hs["x-kept"] || "no x-kept"));
  if (path === "/a/b/first") return to(302, "next?n=1");
  if (path === "/a/b/next?n=1") return to(302, "../up");
  if (path === "/a/up") return to(302, "//quillo.localhost/whole#part");
  if (path === "/whole") return page("whole");
  return { status: 404, headers: {}, body: "none" };
};
const out = {};
for (const code of [301, 302, 303, 307, 308]) for (const method of ["GET", "POST", "PUT", "DELETE", "HEAD"]) {
  const init = { method, headers: { "Content-Type": "text/x-test", "x-kept": "kept" } };
  if (method !== "GET" && method !== "HEAD") init.body = "the body";
  const r = await window.fetch("/code/" + code, init);
  out[code + " " + method] = method === "HEAD" ? "HEAD " + r.status + " " + r.redirected : await r.text();
}
out.head_calls = calls.filter((c) => c[1] === "HEAD").length;
out.relative = await read(await window.fetch("/a/b/first"));
out.headers_object = await (await window.fetch("/code/307", { method: "POST", body: "b", headers: new Headers({ "content-type": "text/x-h", "x-kept": "h" }) })).text();
out.headers_pairs = await (await window.fetch("/code/307", { method: "POST", body: "b", headers: [["content-type", "text/x-p"], ["x-kept", "p"]] })).text();
out.request = await read(await window.fetch(new Request(location.origin + "/code/308", { method: "POST", body: "in a request", headers: { "content-type": "text/x-r" } })));
out.request_and_init = await (await window.fetch(new Request(location.origin + "/code/303", { method: "POST", body: "r" }), { headers: { "x-kept": "init" } })).text();
out.request_get = await (await window.fetch(new Request(location.origin + "/code/302"))).text();
out.empty_body = await (await window.fetch("/code/307", { method: "POST", body: "" })).text();
return out;
"#;
    for bodies in ["bridge", "bytes"] {
        let v = fetched(bodies, body);
        let kept = |m: &str| format!("{} [the body] text/x-test kept", m);
        let got = "GET [] no type kept";
        for (case, want) in [
            ("301 GET", "GET [] text/x-test kept".to_string()),
            ("301 POST", got.to_string()),
            ("301 PUT", kept("PUT")),
            ("301 DELETE", kept("DELETE")),
            ("302 GET", "GET [] text/x-test kept".to_string()),
            ("302 POST", got.to_string()),
            ("302 PUT", kept("PUT")),
            ("302 DELETE", kept("DELETE")),
            ("303 GET", "GET [] text/x-test kept".to_string()),
            ("303 POST", got.to_string()),
            ("303 PUT", got.to_string()),
            ("303 DELETE", got.to_string()),
            ("307 GET", "GET [] text/x-test kept".to_string()),
            ("307 POST", kept("POST")),
            ("307 PUT", kept("PUT")),
            ("307 DELETE", kept("DELETE")),
            ("308 GET", "GET [] text/x-test kept".to_string()),
            ("308 POST", kept("POST")),
            ("308 PUT", kept("PUT")),
            ("308 DELETE", kept("DELETE")),
            ("301 HEAD", "HEAD 200 true".to_string()),
            ("303 HEAD", "HEAD 200 true".to_string()),
            ("308 HEAD", "HEAD 200 true".to_string()),
        ] {
            assert_eq!(v[case], want, "{} {}", bodies, case);
        }
        assert_eq!(v["head_calls"], 10, "a HEAD stays a HEAD after each of the five: {}", bodies);
        assert_eq!(v["relative"], serde_json::json!({ "status": 200, "ok": true, "redirected": true, "url": "/whole#part", "text": "whole" }), "{}", bodies);
        assert_eq!(v["headers_object"], "POST [b] text/x-h h", "{}", bodies);
        assert_eq!(v["headers_pairs"], "POST [b] text/x-p p", "{}", bodies);
        assert_eq!(v["request"], serde_json::json!({ "status": 200, "ok": true, "redirected": true, "url": "/echo", "text": "POST [in a request] text/x-r no x-kept" }), "{}", bodies);
        assert_eq!(v["request_and_init"], "GET [] no type init", "{}", bodies);
        assert_eq!(v["request_get"], "GET [] no type no x-kept", "{}", bodies);
        assert_eq!(v["empty_body"], "POST [] text/plain;charset=UTF-8 no x-kept", "{}", bodies);
    }
}

/// The limits and the ways out: twenty redirects are followed and the twenty-first fails, as
/// does a redirect that goes round; `redirect: "manual"` gives what a browser gives (an answer
/// that says only that it is a redirect) and `"error"` fails; one to another site is the web view's own `fetch` from there; a signal that has
/// aborted sends nothing; and an address of another site is not this script's at all.
#[test]
fn q1992_the_limits_of_following_and_what_is_not_followed() {
    if !support::node_check() {
        eprintln!("skipping: needs Node 22 or later");
        return;
    }
    let body = r#"
routes = (method, path) => {
  const m = /^\/n\/(\d+)$/.exec(path);
  if (m) return +m[1] > 0 ? to(302, "/n/" + (+m[1] - 1)) : page("end");
  if (path === "/round") return to(307, "/round");
  if (path === "/go") return to(303, "/there");
  if (path === "/out") return to(302, "https://example.com/x?y=1");
  if (path === "/out307") return to(307, "https://example.com/keep");
  if (path === "/bad") return to(302, "http://[bad");
  if (path === "/there") return page("there");
  return { status: 404, headers: {}, body: "none" };
};
const out = {};
out.twenty = await read(await window.fetch("/n/20"));
out.twenty_calls = calls.length;
out.twenty_one = await failed(window.fetch("/n/21"));
calls.length = 0;
out.round = await failed(window.fetch("/round", { method: "POST", body: "again" }));
out.round_calls = calls.length;
const manual = await window.fetch("/go", { method: "POST", body: "x", redirect: "manual" });
out.manual = [manual.type, manual.status, manual.ok, manual.redirected, manual.url.replace(location.origin, ""), await manual.text(), [...manual.headers.keys()]];
out.error = await failed(window.fetch("/go", { method: "POST", body: "x", redirect: "error" }));
out.error_no_redirect = await read(await window.fetch("/there", { redirect: "error" }));
calls.length = 0;
const outside = await window.fetch("/out");
out.outside = [outside.status, outside.redirected, outside.url, await outside.text()];
await window.fetch("/out307", { method: "POST", body: "kept" });
await window.fetch("https://example.com/direct", { method: "POST", body: "theirs", headers: { a: "b" } });
await window.fetch(new Request("https://example.com/request"));
out.outside_calls = calls.filter((c) => c[0] === "outside");
out.bad = await failed(window.fetch("/bad"));
calls.length = 0;
const gone = new AbortController();
gone.abort();
out.aborted = await failed(window.fetch("/go", { method: "POST", body: "x", signal: gone.signal }));
out.aborted_calls = calls.length;
// Aborted between two requests: the second is not sent.
const mid = new AbortController();
routes = (method, path) => { if (path === "/first") { mid.abort(); return to(302, "/second"); } return page("second"); };
out.aborted_between = await failed(window.fetch("/first", { signal: mid.signal }));
out.aborted_between_calls = calls.map((c) => c[2]);
// The program never answers: the signal's time limit ends the call, by its own name.
const answer = routes;
routes = () => { throw new Error("no answer"); };
const real = globalThis.__real, sends = globalThis.__post;
globalThis.__real = (u, init) => new Promise((_, no) => init.signal.addEventListener("abort", () => no(init.signal.reason)));
globalThis.__post = (m) => posted.push(JSON.parse(m));
// (As `AbortSignal.timeout` ends one; its own timer does not keep Node running.)
const limit = new AbortController();
setTimeout(() => limit.abort(new DOMException("took too long", "TimeoutError")), 30);
out.timed_out = await failed(window.fetch("/slow", { method: "POST", body: "x", signal: limit.signal }));
globalThis.__real = real; globalThis.__post = sends;
const own = new AbortController();
own.abort(new Error("my own reason"));
out.reason = await failed(window.fetch("/go", { signal: own.signal }));
return out;
"#;
    for bodies in ["bridge", "bytes"] {
        let v = fetched(bodies, body);
        assert_eq!(v["twenty"], serde_json::json!({ "status": 200, "ok": true, "redirected": true, "url": "/n/0", "text": "end" }), "{}", bodies);
        assert_eq!(v["twenty_calls"], 21, "twenty redirects and the end");
        assert_eq!(v["twenty_one"], "TypeError: fetch: more than 20 redirects, the last from https://quillo.localhost/n/1", "{}", bodies);
        assert_eq!(v["round"], "TypeError: fetch: more than 20 redirects, the last from https://quillo.localhost/round", "{}", bodies);
        assert_eq!(v["round_calls"], 21, "{}", bodies);
        assert_eq!(v["manual"], serde_json::json!(["opaqueredirect", 0, false, false, "/go", "", []]), "as a browser answers `redirect: \"manual\"`: {}", bodies);
        assert_eq!(v["error"], "TypeError: fetch: https://quillo.localhost/go answered with a redirect, and `redirect` is \"error\"", "{}", bodies);
        assert_eq!(v["error_no_redirect"]["text"], "there", "{}", bodies);
        assert_eq!(v["outside"], serde_json::json!([200, true, "https://example.com/x?y=1", "outside"]), "{}", bodies);
        assert_eq!(
            v["outside_calls"],
            serde_json::json!([
                ["outside", "GET", "https://example.com/x?y=1", ""],
                ["outside", "POST", "https://example.com/keep", "kept"],
                ["outside", "POST", "https://example.com/direct", "theirs"],
                ["outside", "GET", "https://example.com/request", ""],
            ]),
            "{}",
            bodies
        );
        assert_eq!(v["bad"], "TypeError: fetch: a redirect to http://[bad, which is no address", "{}", bodies);
        assert!(v["aborted"].as_str().unwrap().starts_with("AbortError: "), "{}: {}", bodies, v["aborted"]);
        assert_eq!(v["aborted_calls"], 0, "{}", bodies);
        assert!(v["aborted_between"].as_str().unwrap().starts_with("AbortError: "), "{}: {}", bodies, v["aborted_between"]);
        // A signal's own reason is the error: a time limit says it was the time, with a body
        // (over the bridge on Android, where the answer never comes) and between two requests.
        assert!(v["timed_out"].as_str().unwrap().starts_with("TimeoutError: "), "{}: {}", bodies, v["timed_out"]);
        assert_eq!(v["reason"], "Error: my own reason", "{}", bodies);
        assert_eq!(v["aborted_between_calls"], serde_json::json!(["/first"]), "{}", bodies);
    }
}

/// What another site is sent is the page's own request, untouched: no word of the app's in its
/// headers, on the way out or after a redirect out. A redirect out leaves behind what the script
/// said of who it is (`Authorization`), as a browser's `fetch` does on leaving an origin.
#[test]
fn q1992_another_site_is_not_sent_the_apps_header() {
    if !support::node_check() {
        eprintln!("skipping: needs Node 22 or later");
        return;
    }
    let body = r#"
const sent = [];
const real = globalThis.__real;
globalThis.__real = (u, init) => { const url = new URL(u instanceof Request ? u.url : u, location.href); if (url.origin !== location.origin) sent.push(Object.keys((init && init.headers) || {}).sort()); return real(u, init); };
const here = [];
routes = (method, path, hs) => { here.push(hs.authorization || "none"); return path === "/out" ? to(307, "https://example.com/x") : path === "/in" ? to(307, "/end") : page("ok"); };
await window.fetch("https://example.com/direct", { headers: { accept: "text/plain" } });
await window.fetch("/out", { method: "POST", body: "b", headers: { "x-mine": "1", Authorization: "Bearer secret" } });
// Within the program's own addresses it is kept, redirect or not.
await window.fetch("/in", { method: "POST", body: "b", headers: { authorization: "Bearer secret" } });
// Sent to another site by the script itself, it is the script's to send.
await window.fetch("https://example.com/direct", { headers: { Authorization: "theirs" } });
return { sent, here };
"#;
    for bodies in ["bridge", "bytes"] {
        let v = fetched(bodies, body);
        assert_eq!(v["sent"], serde_json::json!([["accept"], ["content-type", "x-mine"], ["Authorization"]]), "{}", bodies);
        assert_eq!(v["here"], serde_json::json!(["Bearer secret", "Bearer secret", "Bearer secret"]), "{}", bodies);
    }
}

// ---- FEEDBACK126, Q-2052: a page answered by a redirect goes on ---------------------------------

/// What a web view sends when it asks for a page (measured in WebKit on the iOS 27 simulator,
/// for a link, an address gone to and a form's post alike).
const PAGE: (&str, &str) = ("accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8");

fn goes_to(to: &str) -> String {
    format!(r#"<!doctype html><meta charset="utf-8"><meta http-equiv="refresh" content="0;url={to}"><script>location.replace("{to}")</script>"#)
}

/// The report's case: on iOS a form answered by `redirect(...)` was saved and the old page
/// stayed, because WebKit follows no redirect that an app's scheme answers with. A page asked
/// for is now answered with a page that goes on, under the redirect's status and `Location`
/// (which Android's shell reads, to write its own).
#[test]
fn q2052_a_page_answered_by_a_redirect_is_a_page_that_goes_on() {
    let p = open("goes-on", MOVES);
    // A form's post, and a link or an address gone to.
    for (method, path) in [("POST", "/go"), ("GET", "/hop")] {
        let r = ask(&p, method, path, &[PAGE], b"");
        assert!(matches!(r.status, 302 | 303), "{} {}: {}", method, path, r.status);
        assert_eq!(sent(&r, "location"), Some("/there"), "{} {}", method, path);
        assert_eq!(sent(&r, "content-type"), Some("text/html; charset=utf-8"), "{} {}", method, path);
        assert_eq!(text(&r), goes_to("/there"), "{} {}", method, path);
        assert_eq!(sent(&r, "content-length"), Some(goes_to("/there").len().to_string().as_str()));
    }
    // Each status that is a redirect; the program's own body of one gives way to the page.
    for code in [301, 302, 303, 307, 308] {
        for method in ["GET", "POST"] {
            let r = ask(&p, method, &format!("/code/{}", code), &[PAGE], b"");
            let to = format!("/there?from={}", code);
            assert_eq!((r.status, sent(&r, "location"), text(&r)), (code, Some(to.as_str()), goes_to(&to)), "{} {}", method, code);
            assert_eq!(r.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-type")).count(), 1, "one type: {:?}", r.headers);
            assert_eq!(r.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).count(), 1, "one length: {:?}", r.headers);
        }
    }
    // The header's name and value in any case, with space before it.
    for accept in [("Accept", "text/html"), ("ACCEPT", "  TEXT/HTML, */*"), ("accept", "text/html;q=0.9"), ("accept", "text/html , */*"), ("accept", "\ttext/html\t;q=1")] {
        assert_eq!(text(&ask(&p, "GET", "/hop", &[accept], b"")), goes_to("/there"), "{:?}", accept);
    }
    // Not a page asked for (a script of an older app, an image, a style sheet): no page that goes
    // on, but what the redirect leads to, as in a browser (FEEDBACK111.md, Q-1755; branch
    // phone-finish). It was the redirect as it was, which no web view follows.
    for accept in ["*/*", "image/webp,image/avif,*/*;q=0.5", "application/json", "text/plain, text/html", "text/htm", "text/html5", "text/html+xml", "text/htmlé", "", "text/css,*/*;q=0.1"] {
        let r = ask(&p, "GET", "/hop", &[("accept", accept)], b"");
        assert_eq!((r.status, sent(&r, "location"), text(&r).as_str()), (200, None, "there"), "{:?}", accept);
    }
    assert_eq!(text(&get(&p, "/hop")), "", "no Accept at all");
    // The shell's script asks first: a `fetch` that names a page's type is still a `fetch`.
    assert_eq!(named(&ask(&p, "POST", "/go", &[FOLLOW, PAGE], b"")), (200, Some("303"), Some("/there"), String::new()));
    // A 3xx that is no redirect to follow, and what is no redirect, are as they were.
    for code in [300, 305] {
        let r = ask(&p, "GET", &format!("/code/{}", code), &[PAGE], b"");
        assert_eq!((r.status, text(&r).as_str()), (code, "moved"), "{}", code);
    }
    assert_eq!(text(&ask(&p, "GET", "/there", &[PAGE], b"")), "there");
    // A form's answer that is no longer kept sends the page on the same way.
    let gone = ask(&p, "GET", "/_quillo/posted/0123456789abcdef?from=%2Fthere%3Fa%3D1", &[PAGE], b"");
    assert_eq!((gone.status, sent(&gone, "location"), text(&gone)), (303, Some("/there?a=1"), goes_to("/there?a=1")));
    // A cookie the redirect set is kept.
    assert_eq!(text(&ask(&p, "GET", "/login", &[PAGE], b"")), goes_to("/me"));
    assert_eq!(text(&get(&p, "/me")), "ada");
    p.stop();
}

/// The address is written as text in the page, whatever it holds: nothing in it ends the
/// attribute or the script, and one that would run as script is not gone to at all.
#[test]
fn q2052_the_address_is_written_as_text_whatever_it_holds() {
    let p = open("goes-on-text", "route GET /to = respond(302, \"\", { location: request.query.u ?? \"/\" })\n");
    for (u, attr, js) in [
        ("/a%22%3E%3Cscript%3Ealert(1)%3C/script%3E", "/a&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;", r#""/a\"><script>alert(1)</script>""#),
        ("/a%3C/script%3E%3Cscript%3Ealert(1)//", "/a&lt;/script&gt;&lt;script&gt;alert(1)//", r#""/a</script><script>alert(1)//""#),
        ("/a?b=1%26c=%27d%27%5Ce", "/a?b=1&amp;c='d'\\e", r#""/a?b=1&c='d'\\e""#),
        ("/caf%25C3%25A9?q=%25E5%25B1%25B1", "/caf%C3%A9?q=%E5%B1%B1", r#""/caf%C3%A9?q=%E5%B1%B1""#),
        ("https://example.com/x?y=1", "https://example.com/x?y=1", r#""https://example.com/x?y=1""#),
    ] {
        let r = ask(&p, "GET", &format!("/to?u={}", u), &[PAGE], b"");
        // In the script the three characters are written as JavaScript's escapes (a backslash,
        // `u` and four digits), spelled out here so that this file holds no such escape itself.
        let esc = |c: &str| format!("{}u00{}", '\\', c);
        let js = js.replace('<', &esc("3c")).replace('>', &esc("3e")).replace('&', &esc("26"));
        assert!(!js.contains('<') && !js.contains('>') && !js.contains('&'), "{}", js);
        let want = format!(r#"<!doctype html><meta charset="utf-8"><meta http-equiv="refresh" content="0;url={}"><script>location.replace({})</script>"#, attr, js);
        assert_eq!((r.status, text(&r)), (302, want), "{}", u);
        assert_eq!(text(&r).matches("<script>").count(), 1, "{}", u);
        assert_eq!(text(&r).matches("</script>").count(), 1, "{}", u);
    }
    // An address that would run in the page that goes on never gets there: `respond` and
    // `redirect` refuse such a `location` (FEEDBACK55, Q-719), which is the route's failure,
    // and no page is written for it. (`Carried`'s own refusal is tested in src/embed.rs.)
    for u in ["javascript:alert(1)", "%20JaVaScRiPt:alert(1)", "data:text/html,%3Cscript%3Ealert(1)%3C/script%3E", "vbscript:x"] {
        let r = ask(&p, "GET", &format!("/to?u={}", u), &[PAGE], b"");
        assert_eq!(r.status, 500, "{}", u);
        assert!(!text(&r).contains("location.replace") && !text(&r).contains("http-equiv") && sent(&r, "location").is_none(), "{}: {}", u, text(&r));
    }
    p.stop();
}

// ---- Q-1991: a download goes to the share sheet -------------------------------------------------

fn mobile(file: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mobile").join(file)).unwrap()
}

/// The hand-over is each shell's own code, run on the iOS simulator and the Android emulator
/// (FEEDBACK123.md has the runs); what can be held here is that each shell still has its
/// parts, and that Android's reads a shared file through a provider that is not exported.
#[test]
fn q1991_both_shells_hand_a_download_to_the_share_sheet() {
    let kt = mobile("android/app/src/main/java/org/quillolang/app/MainActivity.kt");
    for part in [
        // A page's address answered with an attachment: shared, and the page stays.
        "if (page && a.attached) {",
        "204, \"No Content\"",
        // A link with `download`, a file the WebView cannot show: the listener, and the answer kept for it.
        "web.setDownloadListener {",
        "val kept = held?.takeIf { it.first == url }?.second",
        // Only the program's own addresses.
        "if (own(url)) {",
        // The share sheet, with leave to read that one file.
        "Intent(Intent.ACTION_SEND)",
        "Intent.FLAG_GRANT_READ_URI_PERMISSION",
        "FileProvider.getUriForFile(this, \"$packageName.files\", file)",
        // No folder of the name's own.
        ".replace('/', '_')",
    ] {
        assert!(kt.contains(part), "MainActivity.kt no longer has {:?}", part);
    }
    assert!(mobile("android/app/src/main/res/xml/files.xml").contains("<cache-path name=\"downloads\" path=\"downloads/\" />"));
    let manifest = mobile("android/app/src/main/AndroidManifest.xml");
    let provider = &manifest[manifest.find("<provider").expect("the manifest has the provider")..];
    let provider = &provider[..provider.find("</provider>").unwrap()];
    assert!(provider.contains("android:authorities=\"${applicationId}.files\"") && provider.contains("android:exported=\"false\"") && provider.contains("android:grantUriPermissions=\"true\""), "{}", provider);

    let swift = mobile("ios/Quillo/App.swift");
    for part in [
        "let page = (200..<300).contains(status) && req.mainDocumentURL == u",
        "if page, isAttachment(fields) {",
        "asking.file(resp, in: \"downloads\")",
        "task.didFailWithError(NSError(domain: NSURLErrorDomain, code: NSURLErrorCancelled))",
        "if action.shouldPerformDownload, !origin.isEmpty, url.absoluteString.hasPrefix(origin + \"/\") {",
        "guard response.isForMainFrame, !response.canShowMIMEType, let url = response.response.url,",
        "UIActivityViewController(activityItems: [file], applicationActivities: nil)",
        ".replacingOccurrences(of: \"/\", with: \"_\")",
    ] {
        assert!(swift.contains(part), "App.swift no longer has {:?}", part);
    }
}

/// FEEDBACK126, Q-2052: the page that goes on is written in one place, the runtime. Android's
/// shell sends it and writes none of its own.
#[test]
fn q2052_androids_shell_writes_no_page_of_its_own_for_a_redirect() {
    let kt = mobile("android/app/src/main/java/org/quillolang/app/MainActivity.kt");
    assert!(!kt.contains("location.replace(") && !kt.contains("http-equiv"), "MainActivity.kt writes a page that goes on");
    assert!(kt.contains("if (status in 300..399 && location != null) {"));
    assert!(kt.contains("return WebResourceResponse(shown, charset ?: \"utf-8\", 200, \"OK\", HashMap(), body)"));
}
