//! FEEDBACK141.md, Q-2300 (branch deep-text): a value nested deep, written as text, on whatever
//! stack it is written: a request's, a function's of `parallel`, one with little left. The writer
//! goes down 10,000 levels and did not look at its stack, and the server stopped. The same for the
//! walks of markup, a class list, a search for errors, a database's parameter and an island's props.

mod support;

const APP: &str = r#"db.open(":memory:")
component Isl(v) {
    state n = 0
    <button @click={() => { n += 1 }}>{n}</button>
}
fn nest(kind, n) {
    let v = "é"
    for i in 0..n {
        v = kind == "list" ? [v] : kind == "map" ? { a: v } : kind == "row" ? { a: 1, b: v, c: 2, d: 3 } : i % 2 == 0 ? [v, i] : { "ü k": v }
    }
    v
}
fn said(op, v, w) {
    if op == "str" { return len(str(v)) }
    if op == "template" { return len(`${v}${w}`) }
    if op == "join" { return len(join([v, w], "")) }
    if op == "key" { return len(set({}, v, 1)) }
    if op == "group" { return len(group_by([v, w], x => x)) }
    if op == "markup" { return len(str(<p>{v}</p>)) }
    if op == "class" { return len(str(<p class={v}>x</p>)) }
    if op == "data" { return len(str(<p data-x={v}>x</p>)) }
    if op == "island" { return len(str(<Isl v={v}/>)) > 0 }
    if op == "db" { return len(db.one("select ? as v", v).v) }
    if op == "json" { return is_err(json.stringify(v)) }
    if op == "same" { return v == w }
    len(unique([v, w]))
}
fn under(calls, v) = calls == 0 ? len(str(v)) : under(calls - 1, v) + 0

route GET /alone/kind:str/op:str/n:int { let v = nest(kind, n); let w = nest(kind, n); { is: said(op, v, w) } }
route GET /two/kind:str/op:str/n:int {
    let v = nest(kind, n)
    let w = nest(kind, n)
    { is: parallel([() => said(op, v, w), () => said(op, w, v)]) }
}
route GET /under/n:int { let v = nest("row", n); { is: parallel([() => under(100, v), () => under(1, v)]) } }
route GET /text/kind:str/n:int { let v = nest(kind, n); { is: parallel([() => str(v), () => `${v}`]) } }
route GET /ping = "pong"
"#;

const KINDS: [&str; 4] = ["list", "map", "row", "mixed"];

/// Every way to a text, and the walks beside it: in a request and in two functions of `parallel`, at
/// the depths the stack begins to be looked at (32 in a debug build, 256), the deepest shown (10,000)
/// and past it. The same answer on either stack, and a server that answers after.
#[test]
fn a_deep_values_text_is_written_on_any_stack() {
    let d = support::temp_dir("f141-walks");
    std::fs::write(d.join("main.qwe"), APP).unwrap();
    let s = support::serve(&d.join("main.qwe"), &[]);
    let get = |p: &str| support::send(s.port, "GET", p, &[], "");
    for kind in KINDS {
        for op in ["str", "template", "join", "key", "group", "markup", "class", "data", "island", "db", "json", "same", "unique"] {
            for n in [0, 1, 31, 32, 33, 255, 256, 257, 9_999, 10_000, 10_001, 20_000] {
                let a = get(&format!("/alone/{kind}/{op}/{n}"));
                assert_eq!(a.status, 200, "{kind} {op} {n}: {}", a.body);
                let b = get(&format!("/two/{kind}/{op}/{n}"));
                let one = a.body.trim_start_matches("{\"is\":").trim_end_matches('}');
                assert_eq!((b.status, b.body.clone()), (200, format!("{{\"is\":[{one},{one}]}}")), "{kind} {op} {n}");
            }
        }
        assert_eq!(get("/ping").body, "pong", "{kind}");
    }
    // No limit but the value's own: in a request's stack too.
    for kind in ["list", "map"] {
        for op in ["markup", "class", "island", "db", "str"] {
            for way in ["alone", "two"] {
                let r = get(&format!("/{way}/{kind}/{op}/400000"));
                assert_eq!(r.status, 200, "{way} {kind} {op}: {}", r.body);
            }
        }
        assert_eq!(get("/ping").body, "pong", "{kind}");
    }
    // Written under calls that have used some of the stack.
    for n in [255, 9_999, 10_001] {
        let r = get(&format!("/under/{n}"));
        assert_eq!(r.status, 200, "{n}: {}", r.body);
    }
    assert_eq!(get("/ping").body, "pong");
}

/// The text itself: whole to 10,000 levels, `…` in place of what is deeper.
#[test]
fn a_deep_values_text_is_what_it_was() {
    let d = support::temp_dir("f141-text");
    std::fs::write(d.join("main.qwe"), APP).unwrap();
    let s = support::serve(&d.join("main.qwe"), &[]);
    let texts = |kind: &str, n: usize| -> Vec<String> {
        let r = support::send(s.port, "GET", &format!("/text/{kind}/{n}"), &[], "");
        assert_eq!(r.status, 200, "{kind} {n}");
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        v["is"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
    };
    for n in [1, 33, 257, 10_000] {
        let list = format!("{}\"é\"{}", "[".repeat(n), "]".repeat(n));
        assert_eq!(texts("list", n), [list.clone(), list], "{n}");
        let row = format!("{}\"é\"{}", "{ a: 1, b: ".repeat(n), ", c: 2, d: 3 }".repeat(n));
        assert_eq!(texts("row", n), [row.clone(), row], "{n}");
    }
    // 10,001 levels are shown, counted from 0, and the next is not.
    for n in [10_002, 15_000] {
        let list = format!("{}…{}", "[".repeat(10_001), "]".repeat(10_001));
        assert_eq!(texts("list", n), [list.clone(), list], "{n}");
    }
}

/// What a list in a list holds is treated as what the first one does: an error value is left out, a number and `true` show as they do elsewhere, and a page over `--max-memory`
/// stops in the inner list too.
#[test]
fn a_nested_list_in_markup_is_shown_as_a_flat_one() {
    let d = support::temp_dir("f141-nested");
    std::fs::write(
        d.join("main.qwe"),
        r#"fn put(x) = <p class={["a", [["b", [x]], 7, false]]}>{["<", [1, [x, true, null, <b>i</b>], []], 2.5]}</p>
route GET /plain = put("c")
route GET /bad = put(err("no"))
route GET /empty = <p class={[[], [[]]]}>{[[], [[]]]}</p>
route GET /big/kind:str {
    let t = repeat("0123456789abcdef", 65536)
    let v = [[(0..200).map(i => t)]]
    kind == "text" ? <p>{v}</p> : <p class={v}>x</p>
}
"#,
    )
    .unwrap();
    let s = support::serve_with(&d.join("main.qwe"), &["--max-memory", "64MB"]);
    let get = |p: &str| support::send(s.port, "GET", p, &[], "");
    let answers = |p: &str, status: u16, body: &str| {
        let r = get(p);
        assert_eq!((r.status, r.body.as_str()), (status, body), "{p}");
    };
    answers("/plain", 200, "<p class=\"a b c 7\">&lt;1c<b>i</b>2.5</p>");
    answers("/bad", 200, "<p class=\"a b 7\">&lt;1<b>i</b>2.5</p>");
    answers("/empty", 200, "<p></p>");
    answers("/big/text", 500, "internal error\n");
    answers("/big/class", 500, "internal error\n");
    // The server goes on.
    answers("/plain", 200, "<p class=\"a b c 7\">&lt;1c<b>i</b>2.5</p>");
}
