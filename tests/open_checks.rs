//! What the studies of FEEDBACK59, 62, 63, 74, 76 and 77 found that needed no decision (branch
//! open-checks): `quillo check` on what the server or the browser is certain to refuse (Q-1132,
//! Q-1134 to Q-1136, Q-1138, Q-1143), another language's decorators (Q-929), a union's reason
//! (Q-1045), a migration run out of order (Q-917), and a validator for Quillo's own files (Q-908).

mod support;

use quillo::Interp;
use std::path::{Path, PathBuf};
use std::process::Command;

fn check_in(d: &Path, src: &str) -> String {
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_quillo")).arg("check").arg("main.qwe").current_dir(d).output().unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

fn dir(name: &str) -> PathBuf {
    support::temp_dir(&format!("open-checks-{name}"))
}

/// `quillo check` of a component with `body`, shown by a route.
fn component(d: &Path, body: &str) -> String {
    check_in(d, &format!("component C(n: int) {{\n{body}\n}}\nroute GET / = <html><body><C n={{3}}/></body></html>\n"))
}

/// Each `(body, what is said)`; "" for a body nothing is said of.
fn each(name: &str, cases: &[(&str, &str)]) {
    let d = dir(name);
    for (body, want) in cases {
        let said = component(&d, body);
        if want.is_empty() {
            assert!(said.starts_with("main.qwe: ok (") && !said.contains("warning"), "{body}\n{said}");
        } else {
            assert!(said.contains(want), "{body}\nwanted: {want}\n{said}");
        }
    }
}

// Q-1135: what `js` gives is null while the server renders.
#[test]
fn a_js_value_used_while_the_server_renders_is_refused() {
    const SET: &str = "main.qwe:3: error: `title` is set on what `js` gives, and the server renders <C> first, where that is null: do it in @mount or an event handler";
    each(
        "render",
        &[
            ("    let d = js(\"document\")\n    d.title = `${n}`\n    <p>{n}</p>", SET),
            ("    let d = js(\"document\")\n    d.querySelector(\"#x\")\n    <p>{n}</p>", "main.qwe:3: error: `querySelector` is called on what `js` gives"),
            ("    js(\"document\").querySelector(\"#x\")\n    <p>{n}</p>", "`querySelector` is called on what `js` gives"),
            ("    let u = js_new(\"URL\", \"https://a.b\")\n    u.hash = \"x\"\n    <p>{n}</p>", "`hash` is set on what `js_new` gives"),
            // Where it may not run on the server, or is asked about first.
            ("    let d = js(\"document\")\n    if d != null { d.title = \"x\" }\n    <p>{n}</p>", ""),
            ("    let d = js(\"document\")\n    if d == null { return <p>wait</p> }\n    d.title = \"x\"\n    <p>{n}</p>", ""),
            ("    <button onclick={() => { let d = js(\"document\")\n        d.title = \"x\" }}>{n}</button>", ""),
            ("    <p @mount={(el) => { let d = js(\"document\")\n        d.title = \"x\" }}>{n}</p>", ""),
        ],
    );
}

// The report's program was a 500 on each request: `quillo run` now stops before it serves.
#[test]
fn what_is_refused_would_have_been_a_500() {
    let d = dir("render-500");
    std::fs::write(d.join("main.qwe"), "component C() {\n    let d = js(\"document\")\n    d.title = \"x\"\n    <p>a</p>\n}\nroute GET / = <html><body><C/></body></html>\n").unwrap();
    let s = support::serve_unchecked(&d.join("main.qwe"));
    assert_eq!(support::send(s.port, "GET", "/", &[], "").status, 500);
}

// Q-1136: `markdown` in a component's markup, run without the check: `quillo run` stops before it
// serves, with the check's words and the line.
#[test]
fn markdown_in_markup_is_refused_where_nothing_checked_it() {
    let d = dir("markdown-run");
    std::fs::write(d.join("main.qwe"), "component C() {\n    <div>{raw(markdown(\"x\"))}</div>\n}\nroute GET / = <html><body><C/></body></html>\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe", "--no-check", "--port", "0"]).env("QUILLO_ALLOW_DEV_SECRET", "1").current_dir(&d).output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && said.contains("main.qwe:2: `markdown` waits on the server, so <C> cannot call it as it is drawn"), "{said}");
}

// Q-1136 and Q-1138: what waits, where nothing waits for it.
#[test]
fn markdown_and_page_updated_in_a_components_own_body() {
    each(
        "waits",
        &[
            ("    <div>{raw(markdown(\"x\"))}{n}</div>", "error: `markdown` waits on the server, so <C> cannot call it as it is drawn: write `state x = str(markdown(...))`, and show it with `{raw(x)}`"),
            ("    state x = str(markdown(\"**b**\"))\n    <div>{raw(x)}{n}</div>", ""),
            ("    state x = \"\"\n    <button onclick={() => { x = str(markdown(\"b\")) }}>{raw(x)}{n}</button>", ""),
            ("    state k = 1\n    if k > 0 { page_updated() }\n    <button onclick={() => { k = 2 }}>{n}</button>", "warning: `page_updated()` is waited for in an event handler or @mount, not in a component's own statement"),
            ("    state k = 1\n    <button onclick={() => { k = 2\n        page_updated() }}>{k}{n}</button>", ""),
        ],
    );
    // A component's form the guide gives starts, and shows the markdown.
    let d = dir("markdown");
    std::fs::write(d.join("main.qwe"), "component P(md: str) {\n    state x = str(markdown(md))\n    <div>{raw(x)}</div>\n}\nroute GET / = <html><body><P md=\"**b**\"/></body></html>\n").unwrap();
    let s = support::serve(&d.join("main.qwe"), &[]);
    let a = support::send(s.port, "GET", "/", &[], "");
    assert!(a.status == 200 && a.body.contains("<strong>b</strong>"), "{} {}", a.status, a.body);
}

// Q-1132: a tag no browser has, in a component; not in a route's markup, which may be XML.
#[test]
fn a_tag_that_is_no_element_is_said_in_a_component() {
    each(
        "tags",
        &[
            ("    state k = \"\"\n    <div><window onkeydown={(e) => { k = e.key }}/>{k}{n}</div>", "warning: <window> is no HTML element, and its handlers never fire: listen in @mount, `window.addEventListener(\"keydown\", f)`"),
            ("    <div><document onclick={() => print(n)}/></div>", "warning: <document> is no HTML element"),
            ("    <div><buton>{n}</buton></div>", "warning: <buton> is no HTML, SVG or MathML element (did you mean <button>?)"),
            ("    <div><my-window>{n}</my-window><math><mi>x</mi></math><svg viewBox=\"0 0 1 1\"><feDropShadow/><linearGradient/></svg></div>", ""),
        ],
    );
    let d = dir("xml");
    let said = check_in(&d, "route GET /feed = respond(<rss><channel><item><guid>a</guid></item></channel></rss>, { headers: { \"content-type\": \"application/rss+xml\" } })\n");
    assert!(!said.contains("is no HTML"), "{said}");
}

// Q-1134: other frameworks' names are answered with Quillo's.
#[test]
fn other_frameworks_names_say_quillos() {
    let say = |name: &str, how: &str| (format!("    <button onclick={{() => {{ {name}(() => 1) }}}}>{{n}}</button>"), format!("unknown name `{name}`: {how}"));
    let cases = [
        say("tick", "`page_updated()` waits until the page shows what was set"),
        say("nextTick", "`page_updated()` waits"),
        say("useEffect", "React's: a statement in the component runs again when a state it reads changes"),
        say("useRef", "React's: `@mount={(el) => ...}` is given the element"),
        say("useState", "React's `useState` is `state x = v`"),
        ("    <Portal to=\"body\">{n}</Portal>".into(), "unknown name `Portal`: a `<dialog>` opened with `showModal()`".into()),
        ("    state b = null\n    <input bind:this={b}/>".into(), "error: `bind:this` is Svelte's: write `@mount={(el) => ...}`, which is given the element".into()),
        ("    state b = 1\n    <input bind:valu={b}/>".into(), "`bind:valu` is not something a person changes in <input>".into()),
    ];
    each("names", &cases.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>());
    // A name of the program's own is its own.
    let said = check_in(&dir("own-tick"), "fn tick(n: int) -> int = n + 1\nprint(tick(1))\n");
    assert!(said.contains("main.qwe: ok"), "{said}");
}

// Q-1143: one click that calls a `server fn` and sends the form too.
#[test]
fn a_submit_button_that_calls_and_sends_is_said() {
    let d = dir("twice");
    let form = |attrs: &str, inner: &str| {
        check_in(
            &d,
            &format!("let hits = 0\nserver fn add() -> int {{\n    hits += 1\n    return hits\n}}\ncomponent C() {{\n    state n = 0\n    <form {attrs}>{inner}<b>{{n}}</b></form>\n}}\nroute GET / = <html><body><C/></body></html>\nroute POST /add {{\n    redirect(\"/\")\n}}\n"),
        )
    };
    const SAID: &str = "this button calls `add`, and then sends its form too";
    let posts = "method=\"post\" action=\"/add\"";
    for button in ["<button onclick={() => { n = add() }}>Add</button>", "<button type=\"submit\" onclick={() => { n = add() }}>Add</button>", "<input type=\"submit\" onclick={() => { n = add() }}/>"] {
        let said = form(posts, button);
        assert!(said.contains(SAID), "{button}\n{said}");
    }
    for (attrs, button) in [
        (posts, "<button type=\"button\" onclick={() => { n = add() }}>Add</button>"),
        (posts, "<button onclick={(e) => { e.preventDefault()\n n = add() }}>Add</button>"),
        (posts, "<button onclick={() => { n = 2 }}>Draft</button>"),
        (posts, "<button onclick={() => { let fs = [() => 2]\n n = fs[0]() }}>Draft</button>"),
        ("method=\"post\" action=\"/add\" onsubmit={() => { n = add() }}", "<button onclick={() => { n = 2 }}>Add</button>"),
        ("onsubmit={() => { n = add() }}", "<button>Add</button>"),
    ] {
        let said = form(attrs, button);
        assert!(!said.contains(SAID), "{attrs} {button}\n{said}");
    }
}

// Q-929: a decorator of another language's is answered with Quillo's form.
#[test]
fn a_decorator_is_told_quillos_form() {
    let d = dir("decorators");
    for (written, how) in [
        ("@mcp.tool()", "a tool is `fn mcp name(...)`, with a `///` comment above it for its description"),
        ("@tool", "a tool is `fn mcp name(...)`"),
        ("@app.route(\"/\")", "a route is `route GET /path { ... }`"),
        ("@router.get(\"/\")", "a route is `route GET /path { ... }`"),
        ("@login_required", "a check before routes is middleware, `routes / | signed_in { ... }`"),
        ("@functools.lru_cache", "keep the value in a variable at the top level"),
        ("@dataclass", "there are no classes: a `type` says what a record holds"),
        ("@zork", "there are no decorators, and in markup it starts an event, as `@click`"),
        ("@get", "there are no decorators, and in markup it starts an event, as `@click`"),
        ("@", "there are no decorators, and in markup it starts an event, as `@click`"),
        ("@test", "to write a test, use `test fn name() { ... }`"),
        ("@é", "there are no decorators, and in markup"),
    ] {
        let said = check_in(&d, &format!("{written}\nfn add(a: int, b: int) -> int = a + b\n"));
        assert!(said.contains("main.qwe:1: error: unexpected character `@`: there are no decorators") && said.contains(how), "{written}\n{said}");
    }
}

// Q-1045: the reason is of the member the value says it is.
#[test]
fn a_union_gives_the_reason_of_the_member_whose_tag_the_value_has() {
    let d = dir("union");
    let types = "type Idle = { phase: \"idle\" }\ntype Done = { phase: \"done\", rows: list<str> }\ntype Load = Idle | Done\nfn show(s: Load) -> str = s.phase\n";
    let of = |call: &str| {
        let mut it = Interp::new(&d);
        it.load_source(&format!("{types}{call}"), "app.qwe").map(|v| v.repr()).map_err(|e| e.to_string())
    };
    assert_eq!(of("show({ phase: \"idle\" })").unwrap(), "\"idle\"");
    assert_eq!(of("show({ phase: \"done\", rows: [] })").unwrap(), "\"done\"");
    let no = |call: &str| of(call).unwrap_err();
    assert!(no("show({ phase: \"done\" })").contains("(`rows` is missing)"), "{}", no("show({ phase: \"done\" })"));
    assert!(no("show({ phase: \"done\", rows: [1] })").contains("`rows[0]` must be str, got int 1"), "{}", no("show({ phase: \"done\", rows: [1] })"));
    // None has the tag: the first member's reason, as before.
    assert!(no("show({ phase: \"gone\" })").contains("`phase` must be \"idle\", got str \"gone\""), "{}", no("show({ phase: \"gone\" })"));
    assert!(no("show({})").contains("`phase` is missing"), "{}", no("show({})"));
    // A record's own constructor, and a request's body, say it too.
    assert!(no("type Page = { load: Load }\nPage({ load: { phase: \"done\" } })?").contains("`load.rows` is missing"), "{}", no("type Page = { load: Load }\nPage({ load: { phase: \"done\" } })?"));
    // Written inline, as TypeScript has it.
    let said = check_in(&d, "type Load = { phase: \"idle\" } | { phase: \"done\" }\n");
    assert!(said.contains("main.qwe:1: error: a record in a union is named first: `type Idle = { ... }`, then `type Load = Idle | ...`"), "{said}");
}

// Q-1045: the reason is kept from as deep as a constructor looks, past 64 steps, where the walk goes
// on out of the way of the shallow values (each list here is two steps).
#[test]
fn a_union_deep_in_a_value_gives_its_reason_too() {
    let d = dir("union-deep");
    let of = |leaf: &str, n: usize| {
        let src = format!("type Tree = int | list<Tree>\ntype Box = {{ t: Tree }}\nlen(str(Box({{ t: {}{leaf}{} }})?))", "[".repeat(n), "]".repeat(n));
        let mut it = Interp::new(&d);
        it.load_source(&src, "app.qwe").map(|v| v.repr()).map_err(|e| e.to_string())
    };
    for n in [0, 1, 30, 31, 32, 33, 60] {
        assert!(of("1", n).is_ok(), "{n}: {:?}", of("1", n));
        let no = of("\"x\"", n).unwrap_err();
        assert!(no.contains(&format!("`t{}` must be ", "[0]".repeat(n))) && no.contains("got str \"x\""), "{n}: {no}");
    }
}

// A set's texts are compared where they stand: one with an escape, an empty one, one with a `"`.
#[test]
fn a_set_of_texts_is_read_as_written() {
    let d = dir("choices");
    let of = |call: &str| {
        let mut it = Interp::new(&d);
        let src = format!("type Odd = {}\nfn odd(x: Odd) -> str = \"taken\"\n{call}", r#""a\"b" | "c\\d" | "" | "é" | "\n" | "\\""#);
        it.load_source(&src, "app.qwe").map(|v| v.repr()).map_err(|e| e.to_string())
    };
    for x in [r#""a\"b""#, r#""c\\d""#, r#""""#, r#""é""#, r#""\n""#, r#""\\""#] {
        assert_eq!(of(&format!("odd({x})")).unwrap(), "\"taken\"", "{x}");
        assert_eq!(of(&format!("match {x} {{ Odd => 1, _ => 2 }}")).unwrap(), "1", "{x}");
    }
    // The text as the type writes it, escapes and all, is another text.
    for x in [r#""a\\\"b""#, r#""c\\\\d""#, r#""\"""#, r#""\"\"""#, r#""e""#, r#""n""#, r#""a""#, r#"" ""#] {
        let no = of(&format!("odd({x})")).unwrap_err();
        assert!(no.contains("must be"), "{x}: {no}");
        assert_eq!(of(&format!("match {x} {{ Odd => 1, _ => 2 }}")).unwrap(), "2", "{x}");
    }
}

// Q-917: a migration merged late is said once, and the run goes on.
#[test]
fn a_migration_run_after_a_later_one_is_said() {
    let d = dir("order");
    std::fs::create_dir_all(d.join("migrations")).unwrap();
    std::fs::write(d.join("main.qwe"), "db.open(\"app.db\")\nprint(db.migrate())\n").unwrap();
    let put = |name: &str| std::fs::write(d.join("migrations").join(name), format!("create table t{} (id integer primary key);", &name[..3])).unwrap();
    let run = || {
        let o = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe"]).current_dir(&d).output().unwrap();
        (String::from_utf8_lossy(&o.stdout).trim().to_string(), String::from_utf8_lossy(&o.stderr).lines().filter(|l| l.contains("warning")).map(str::to_string).collect::<Vec<_>>())
    };
    put("001_a.sql");
    put("006_six.sql");
    assert_eq!(run(), ("[\"001_a.sql\", \"006_six.sql\"]".into(), vec![]));
    put("005_five.sql");
    put("007_seven.sql");
    assert_eq!(
        run(),
        (
            "[\"005_five.sql\", \"007_seven.sql\"]".into(),
            vec!["quillo: warning: migration 005_five.sql ran after 006_six.sql, which comes after it by name: a new database runs them the other way round".to_string()]
        )
    );
    // Once: the next start has nothing to say.
    assert_eq!(run(), ("[]".into(), vec![]));
    put("002_b.sql");
    put("003_c.sql");
    assert_eq!(run().1, vec!["quillo: warning: migration 002_b.sql, 003_c.sql ran after 005_five.sql, which comes after them by name: a new database runs them the other way round".to_string()]);
}

// Q-908: Quillo's own files named by their content have a validator.
#[test]
fn a_file_named_by_its_content_is_revalidated_for_nothing() {
    let d = dir("etag");
    std::fs::write(d.join("main.qwe"), "component C() {\n    state n = 0\n    <button onclick={() => { n += 1 }}>{n}</button>\n}\nroute GET / = <html><body><C/></body></html>\n").unwrap();
    let s = support::serve(&d.join("main.qwe"), &[]);
    let page = support::send(s.port, "GET", "/", &[], "").body;
    let mut seen = 0;
    for folder in ["r", "b"] {
        let Some(at) = page.find(&format!("/_quillo/{folder}/")) else { continue };
        let path: String = page[at..].chars().take_while(|c| !matches!(c, '"' | '\'' | ' ' | '>' | ')')).collect();
        seen += 1;
        let first = support::send(s.port, "GET", &path, &[], "");
        let tag = first.headers.iter().find(|(k, _)| k == "etag").map(|(_, v)| v.clone()).unwrap_or_default();
        assert!(first.status == 200 && tag.starts_with(&format!("\"{folder}-")) && !first.body.is_empty(), "{path} {} {tag}", first.status);
        let same = support::send(s.port, "GET", &path, &[("If-None-Match", &tag)], "");
        assert!(same.status == 304 && same.body.is_empty(), "{path} {}", same.status);
        let other = support::send(s.port, "GET", &path, &[("If-None-Match", "\"x\"")], "");
        assert!(other.status == 200 && other.body == first.body, "{path} {}", other.status);
        // One this program does not have is no file of that name: no validator, or not found.
        let gone = support::send(s.port, "GET", &format!("/_quillo/{folder}/0123456789abcdef.js"), &[], "");
        assert!(!gone.headers.iter().any(|(k, _)| k == "etag"), "{:?}", gone.headers);
    }
    assert!(seen > 0, "{page}");
}
