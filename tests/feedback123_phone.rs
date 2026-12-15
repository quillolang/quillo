//! FEEDBACK123 (the personal ledger as a phone app on 0.9.0), what the program's side and the
//! shell's script decide with no page: a form's answer is kept for Back and for a web view that
//! restores its history, and one no longer kept sends the page to the form (Q-1990).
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
