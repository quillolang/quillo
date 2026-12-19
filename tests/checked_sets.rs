//! A set of texts and a union of records as `quillo check` reads them (FEEDBACK74.md, Q-1042 to
//! Q-1044; branch checked-sets): a text the set does not have, what a `match` misses, and a field
//! only some of a union's records have.

mod support;

use std::path::Path;
use std::process::Command;

const TYPES: &str = "type Leave = \"pending\" | \"approved\" | \"rejected\" | \"cancelled\"
type Row = { id: int, status: Leave, note: str }
type Idle = { phase: \"idle\" }
type Busy = { phase: \"busy\", since: int }
type Done = { phase: \"done\", since: int, rows: list<str> }
type Load = Idle | Busy | Done
";

fn check(d: &Path, src: &str) -> String {
    std::fs::write(d.join("main.qwe"), format!("{TYPES}{src}")).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_quillo")).arg("check").arg("main.qwe").current_dir(d).output().unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

/// Each `(program, what is said)`; "" for one nothing is said of.
fn each(name: &str, cases: &[(&str, &str)]) {
    let d = support::temp_dir(&format!("checked-sets-{name}"));
    for (src, want) in cases {
        let said = check(&d, src);
        if want.is_empty() {
            assert!(said.starts_with("main.qwe: ok (") && !said.contains("warning"), "{src}\n{said}");
        } else {
            assert!(said.contains(want), "{src}\nwanted: {want}\n{said}");
        }
    }
}

// Q-1042: a comparison that is never true.
#[test]
fn a_text_the_set_does_not_have_is_never_equal() {
    const FOUR: &str = "is not one of Leave (\"pending\" | \"approved\" | \"rejected\" | …) (did you mean \"approved\"?)";
    each(
        "compare",
        &[
            ("fn f(s: Leave) -> bool = s == \"aproved\"\nprint(f(\"pending\"))\n", &format!("main.qwe:7: warning: this is never true: \"aproved\" {FOUR}")),
            ("fn f(s: Leave) -> bool = \"aproved\" != s\nprint(f(\"pending\"))\n", &format!("this is always true: \"aproved\" {FOUR}")),
            ("fn f(r: Row) -> bool = r.status == \"aproved\"\nprint(f(Row({ id: 1, status: \"pending\", note: \"\" })))\n", FOUR),
            ("fn f(s: \"a\" | \"b\") -> bool = s == \"zzz\"\nprint(f(\"a\"))\n", "this is never true: \"zzz\" is not one of \"a\" | \"b\"\n"),
            ("fn now_is() -> Leave = \"pending\"\nprint(now_is() == \"aproved\")\n", FOUR),
            // One of them, null, another text field, a set with any text, and a parameter given another value.
            ("fn f(s: Leave) -> bool = s == \"approved\"\nprint(f(\"pending\"))\n", ""),
            ("fn f(s: Leave?) -> bool = s == null\nprint(f(\"pending\"))\n", ""),
            ("fn f(r: Row) -> bool = r.note == \"aproved\"\nprint(f(Row({ id: 1, status: \"pending\", note: \"\" })))\n", ""),
            ("type Any = Leave | str\nfn f(s: Any) -> bool = s == \"aproved\"\nprint(f(\"x\"))\n", ""),
            ("fn f(s: Leave) -> bool {\n    s = \"other\"\n    return s == \"other\"\n}\nprint(f(\"pending\"))\n", ""),
            ("fn f(s: Leave) -> list = [\"x\"] | map((s) => s == \"aproved\")\nprint(f(\"pending\"))\n", ""),
            ("fn f(s: str) -> bool = s == \"aproved\"\nprint(f(\"pending\"))\n", ""),
            // Nor is a field of what may be one record or another.
            ("fn f(s: Idle | Busy) -> bool = s.phase == \"aproved\"\nprint(f({ phase: \"idle\" }))\n", ""),
            // What a function kept in a list gives is not declared.
            ("fn f(fs: list) -> bool = fs[0]() == \"aproved\"\nprint(f([() => \"pending\"]))\n", ""),
        ],
    );
}

// Q-1042: a field's type is followed through eight fields, and not looked for past them.
#[test]
fn a_field_is_followed_eight_deep() {
    let at = |n: usize| format!("type Node = {{ next: Node, status: Leave }}\nfn f(x: Node) -> bool = x{}.status == \"aproved\"\nprint(len(\"f\"))\n", ".next".repeat(n));
    let (eight, nine) = (at(7), at(8));
    each("deep", &[(&at(0), "this is never true: \"aproved\" is not one of Leave"), (&eight, "this is never true: \"aproved\" is not one of Leave"), (&nine, "")]);
}

// Q-1044, and an arm of Q-1042's.
#[test]
fn a_match_that_misses_one_is_said() {
    let m = |arms: &str| format!("fn f(s: Leave) -> str = match s {{\n{arms}\n}}\nprint(f(\"pending\"))\n");
    let u = |arms: &str| format!("fn f(s: Load) -> int = match s {{\n{arms}\n}}\nprint(f({{ phase: \"idle\" }}))\n");
    let cases = [
        (m("    \"pending\" => \"a\"\n    \"approved\" => \"b\"\n    \"rejected\" => \"c\""), "main.qwe:7: warning: this `match` has no arm for `\"cancelled\"` of Leave, and stops there when one comes: add it, or `_ => ...` for the rest"),
        (m("    \"pending\" | \"approved\" => \"a\""), "has no arm for `\"rejected\"` and `\"cancelled\"` of Leave"),
        (m("    \"pending\" => \"a\"\n    \"aproved\" => \"b\"\n    _ => \"c\""), "main.qwe:9: warning: this arm never matches: \"aproved\" is not one of Leave"),
        (m("    \"pending\" if 1 > 2 => \"a\"\n    \"approved\" | \"rejected\" | \"cancelled\" => \"b\""), "has no arm for `\"pending\"` of Leave"),
        (m("    \"pending\" => \"a\"\n    \"approved\" | \"rejected\" => \"b\"\n    \"cancelled\" => \"c\""), ""),
        (m("    \"pending\" => \"a\"\n    _ => \"c\""), ""),
        (m("    \"pending\" => \"a\"\n    other => other"), ""),
        (m("    \"pending\" => \"a\"\n    str => \"c\""), ""),
        (u("    Idle => 0\n    Done as d => len(d.rows)"), "has no arm for `Busy` of Load"),
        (u("    Idle => 0\n    Busy as b => b.since\n    Done as d => len(d.rows)"), ""),
        (u("    Idle => 0\n    { since } => since"), ""),
        ("fn f(n: int | \"auto\") -> int = match n {\n    \"auto\" => 1\n    int => 2\n}\nprint(f(3))\n".into(), ""),
        ("fn f(n: str) -> int = match n {\n    \"auto\" => 1\n}\nprint(f(\"auto\"))\n".into(), ""),
    ];
    each("match", &cases.iter().map(|(a, b)| (a.as_str(), *b)).collect::<Vec<_>>());
}

// Q-1043: said only where the function never asks which it is.
#[test]
fn a_field_only_some_have_is_said_unless_it_is_asked_for() {
    let f = |body: &str| format!("fn f(s: Load) {{\n{body}\n}}\nprint(f({{ phase: \"idle\" }}))\n");
    let cases = [
        (f("    return len(s.rows)"), "main.qwe:8: warning: `s.rows` is null unless `s` is Done: ask which it is first, `match s { Done as x => ... }`"),
        (f("    return s.since"), "`s.since` is null unless `s` is Busy or Done"),
        (f("    if s.phase == \"done\" { return len(s.rows) }\n    return 0"), ""),
        (f("    return match s {\n        Done as d => len(d.rows)\n        _ => 0\n    }"), ""),
        (f("    return len(s.rows ?? [])"), ""),
        (f("    return s.rows != null && len(s.rows) > 0"), ""),
        (f("    if s.rows { return len(s.rows) }\n    return 0"), ""),
        (f("    return s.phase"), ""),
        // Piped to a function, or a lambda's own `s`: which it is may be asked there.
        (f("    let n = s | keys | len\n    return s.rows ?? n"), ""),
        (f("    let all = [{ rows: [1] }] | map((s) => s.rows)\n    return len(all)"), ""),
        ("fn done(s: Load) -> bool = s.phase == \"done\"\nfn f(s: Load) -> int {\n    if done(s) { return len(s.rows) }\n    return 0\n}\nprint(f({ phase: \"idle\" }))\n".into(), ""),
        ("fn f(s: Done) -> int = len(s.rows)\nprint(f({ phase: \"done\", since: 1, rows: [] }))\n".into(), ""),
    ];
    each("fields", &cases.iter().map(|(a, b)| (a.as_str(), *b)).collect::<Vec<_>>());
    // A field none of them has is not said to be some members' own.
    let said = check(&support::temp_dir("checked-sets-none"), &f("    return s.rowz"));
    assert!(!said.contains("is null unless"), "{said}");
}
