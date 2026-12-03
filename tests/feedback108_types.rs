//! FEEDBACK108.md, slice D (branch feedback107-109): types and their messages, Q-1600 to Q-1612
//! (Q-1605 is left for the user). The checker keeps a type as it was written (`list<Order>`,
//! `User`, `str?`, `"a" | "b"`), holds values to it all the way down, says where (`m.a.b[0].c`,
//! items from 0), and the parser tells what to write for other languages' type forms.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use quillo::check::{check_source, Severity};

/// Every diagnostic, `line: message` (warnings marked).
fn diags(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new("."))
        .diagnostics
        .iter()
        .map(|d| format!("{}:{} {}", d.line, if d.severity == Severity::Warning { " warning:" } else { "" }, d.message))
        .collect()
}

/// The errors only, `line: message`.
fn errors(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new("."))
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{}: {}", d.line, d.message))
        .collect()
}

/// Exactly these errors, in this order.
fn exactly(src: &str, want: &[&str]) {
    let got = errors(src);
    assert_eq!(got, want, "\n--- source ---\n{}", src);
}

/// No diagnostics at all.
fn clean(src: &str) {
    let d = diags(src);
    assert!(d.is_empty(), "expected no diagnostics, got {:#?}\n--- source ---\n{}", d, src);
}

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// `quillo <cmd> app.qwe` on `src` in a folder of its own, under a deadline: (success, stdout, stderr).
fn quillo(cmd: &str, name: &str, src: &str) -> (bool, String, String) {
    let dir = support::temp_dir(&format!("f108d-{}", name));
    std::fs::write(dir.join("app.qwe"), src).unwrap();
    let mut child = Command::new(bin())
        .args([cmd, "app.qwe"])
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = std::fs::remove_dir_all(&dir);
            panic!("quillo {} {} passed its deadline", cmd, name);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

const NO_TYPE: &str = ": a type is a builtin (`int`, `str`, …) or one of the program's `type`s, or one taken with `import lib/x.qwe use ";

mod q1600_unknown_types {
    use super::*;

    #[test]
    fn a_parameter_a_result_an_error_and_a_field() {
        exactly(
            "type User = { name: str }\nfn f(x: Usr) -> int { return 1 }\nprint(f(5))",
            &[&format!("2: there is no type `Usr` (did you mean `User`?){}Usr`", NO_TYPE)],
        );
        exactly("fn f() -> Nothing { return 1 }", &[&format!("1: there is no type `Nothing`{}Nothing`", NO_TYPE)]);
        exactly("fn f() -> int ! Eror { return 1 }", &[&format!("1: there is no type `Eror`{}Eror`", NO_TYPE)]);
        exactly(
            "type Line = { sku: str }\ntype Order = { lines: list<Lin> }",
            &[&format!("2: there is no type `Lin` (did you mean `Line`?){}Lin`", NO_TYPE)],
        );
    }

    #[test]
    fn inside_lists_shapes_unions_and_lambdas() {
        exactly("fn f(m: { a: Usr }) -> int { return 1 }", &[&format!("1: there is no type `Usr`{}Usr`", NO_TYPE)]);
        exactly("fn f(m: int | Usr) -> int { return 1 }", &[&format!("1: there is no type `Usr`{}Usr`", NO_TYPE)]);
        exactly("fn f(m: list<list<Usr>>?) -> int { return 1 }", &[&format!("1: there is no type `Usr`{}Usr`", NO_TYPE)]);
        exactly("let g = (x: Usr) => 1\nprint(g(1))", &[&format!("1: there is no type `Usr`{}Usr`", NO_TYPE)]);
    }

    #[test]
    fn unicode_names_are_suggested() {
        exactly(
            "type Café = { n: int }\nfn f(x: Cafe) -> int { return 1 }",
            &[&format!("2: there is no type `Cafe` (did you mean `Café`?){}Cafe`", NO_TYPE)],
        );
    }

    /// The forms that must keep working: a type defined after its use, optional, in a list, one
    /// of another file taken with `use`, and Kotlin's names said once, as before.
    #[test]
    fn known_types_pass() {
        clean("fn f(x: User?, xs: list<User>) -> User? { return x }\ntype User = { name: str }\nprint(f(null, []))");
        exactly("fn f(x: Int) -> int { return 1 }", &["1: there is no type `Int`: the builtin types are written in small letters, `int`"]);
        let dir = support::temp_dir("f108d-q1600-use");
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("lib/x.qwe"), "type Usr = { n: int }\n").unwrap();
        std::fs::write(dir.join("main.qwe"), "import lib/x.qwe use Usr\nfn f(x: Usr) -> int { return x.n }\nprint(f({ n: 1 }))\n").unwrap();
        let a = quillo::check::check_file(&dir.join("main.qwe"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(a.diagnostics.is_empty(), "{:#?}", a.diagnostics);
    }

    /// `quillo run` checks first, so the program stops before any call fails.
    #[test]
    fn run_stops_at_the_check() {
        let (ok, _, err) = quillo("run", "q1600-run", "fn f(x: Usr) -> int { return 1 }\nprint(\"started\")\n");
        assert!(!ok);
        assert!(err.contains("there is no type `Usr`"), "{}", err);
    }
}

const ORDER: &str = "type Order = { id: int, customer: str, total: dec, status: \"open\" | \"paid\",\n               lines: list<{ sku: str, qty: int }>, note: str?, placed: date, ship_to: str }\n";

mod q1601_types_as_written {
    use super::*;

    #[test]
    fn records_by_name() {
        let src = format!(
            "{}type User = {{ name: str }}\nfn many(os: list<Order>) -> int {{ return 1 }}\nfn deep(u: User) -> str {{ return u.name }}\nprint(many({{ id: 1 }}))\nprint(deep([1]))\nprint(deep([]))",
            ORDER
        );
        exactly(
            &src,
            &[
                "6: argument `os` of `many` must be list<Order>, got map: a list of them is `[{ … }]`",
                "7: argument `u` of `deep` must be User, got list",
                "8: argument `u` of `deep` must be User, got list",
            ],
        );
    }

    #[test]
    fn optional_and_error_types() {
        exactly("fn opt(x: str?) -> int { return 1 }\nprint(opt(5))", &["2: argument `x` of `opt` must be str?, got int"]);
        exactly("fn b() -> int ! { code: int } { return err(\"x\") }", &["1: `b` declares errors as `! { code: int }`, but this returns err(str)"]);
        exactly("type User = { name: str }\nfn u() -> User { return 5 }", &["2: `u` must return User, but this returns int"]);
    }
}

mod q1602_string_unions {
    use super::*;

    const SRC: &str = "type Role = \"admin\" | \"member\"\ntype User = { name: str, role: \"admin\" | \"member\" = \"member\" }\nfn pick(r: \"a\" | \"b\") -> str { return r }\nfn setrole(r: Role) -> str { return r }\nfn deep(u: User) -> str { return u.name }\n";

    #[test]
    fn a_string_the_union_does_not_hold() {
        exactly(
            &format!("{}let a = pick(\"c\")\nlet b = setrole(\"owner\")\nlet e = deep({{ name: \"x\", role: \"boss\" }})\nlet d = pick(5)", SRC),
            &[
                "6: argument `r` of `pick` must be \"a\" | \"b\", got \"c\"",
                "7: argument `r` of `setrole` must be Role (\"admin\" | \"member\"), got \"owner\"",
                "8: argument `u` of `deep` has `u.role` as \"boss\", but it must be \"admin\" | \"member\"",
                "9: argument `r` of `pick` must be \"a\" | \"b\", got int",
            ],
        );
    }

    #[test]
    fn the_strings_it_holds_pass() {
        clean(&format!("{}print(pick(\"a\"), pick(\"b\"), setrole(\"admin\"), deep({{ name: \"x\", role: \"member\" }}))", SRC));
        // Text not written out is only known as str: nothing to say.
        clean(&format!("{}let s = \"zz\"\nprint(pick(s))", SRC));
        // `str` in the union takes any text.
        clean("fn p(r: \"a\" | str) -> str { return r }\nprint(p(\"zz\"))");
    }

    #[test]
    fn unicode_strings_props_and_results() {
        exactly(
            "fn g(r: \"café\" | \"thé\") -> str { return r }\nprint(g(\"cafe\"))\nprint(g(\"café\"))",
            &["2: argument `r` of `g` must be \"café\" | \"thé\", got \"cafe\""],
        );
        exactly(
            "type Role = \"admin\" | \"member\"\nview Card(role: Role) = <p>{role}</p>\nroute GET / = <Card role=\"boss\"/>\nfn rr() -> Role { return \"x\" }",
            &[
                "3: prop `role` of <Card> must be Role (\"admin\" | \"member\"), got \"boss\"",
                "4: `rr` must return Role (\"admin\" | \"member\"), but this returns \"x\"",
            ],
        );
    }
}

mod q1603_returns {
    use super::*;

    #[test]
    fn past_the_kind() {
        exactly(
            "type Address = { city: str, zip: str? }\ntype User = { name: str, address: Address? }\nfn r2() -> list<int> = [\"s\"]\nfn r3() -> { id: int } = { id: \"s\" }\nfn r4() -> User = { name: 5 }\nfn r5() -> User = { name: \"x\", address: { city: 5 } }\nfn r6() -> User { return {} }",
            &[
                "3: `r2` must return list<int>, but `[0]` is str \"s\"",
                "4: `r3` must return { id: int }, but this has `id` as str \"s\", and it must be int",
                "5: `r4` must return User, but this has `name` as int 5, and it must be str",
                "6: `r5` must return User, but this has `address.city` as int 5, and it must be str",
                "7: `r6` must return User, but this is missing `name`, which User needs",
            ],
        );
    }

    /// The review's case: a local shadowing a builtin (`len`, `first`, `last`) in a block's last
    /// value, an `if`'s branches and a `match` arm is the program's own, so valid programs check
    /// and run.
    const SHADOWING: &str = "fn c(m: int) -> list<int> {\n  let len = m\n  [len]\n}\nfn d(m: int, k: bool) -> list<int> {\n  if k {\n    let first = m\n    [first]\n  } else {\n    let last = m + 1\n    [last]\n  }\n}\nfn e(m: int) -> list<int> {\n  let first = m\n  return [first]\n}\nfn g(m: int) -> { n: int } {\n  let len = m\n  { n: len }\n}\nfn h(x: int) -> list<int> {\n  match x {\n    0 => [0]\n    n => {\n      let last = n\n      [last]\n    }\n  }\n}\nfn r(n: int) -> list<int> {\n  if n == 0 {\n    return []\n  }\n  let len = n\n  [len] + r(n - 1)\n}\nlet lam = (m: int): list<int> => {\n  let len = m\n  [len]\n}\nprint(lam(5), c(1), d(1, true), d(1, false), e(2), g(3), h(4), r(2))\n";

    #[test]
    fn shadowing_a_builtin_checks_and_runs() {
        assert!(errors(SHADOWING).is_empty(), "{:#?}", errors(SHADOWING));
        let (ok, out, err) = quillo("run", "q1603-shadow", SHADOWING);
        assert!(ok, "{}", err);
        assert_eq!(out.trim(), "[5] [1] [1] [2] [2] { n: 3 } [4] [2, 1]");
    }

    /// The same places, with a value that is wrong: each said where it is.
    #[test]
    fn shadowing_with_a_wrong_value() {
        exactly(
            "fn c(m: int) -> list<int> {\n  let len = \"x\"\n  [len]\n}\nfn d(m: int, k: bool) -> list<int> {\n  if k {\n    let first = \"a\"\n    [first]\n  } else {\n    [m]\n  }\n}\nfn g(m: int) -> { n: int } {\n  let len = \"s\"\n  { n: len }\n}\nfn h(x: int) -> list<int> {\n  match x {\n    0 => [0]\n    _ => {\n      let last = \"z\"\n      [last]\n    }\n  }\n}\nlet lam = (m: int): list<int> => {\n  let len = \"q\"\n  [len]\n}",
            &[
                "3: `c` must return list<int>, but `[0]` is str",
                "8: `d` must return list<int>, but `[0]` is str",
                "15: `g` must return { n: int }, but this has `n` as str, and it must be int",
                "22: `h` must return list<int>, but `[0]` is str",
                "28: `<fn>` must return list<int>, but `[0]` is str",
            ],
        );
    }

    /// A result's map shape is not held to its fields as the program runs, and a server fn's
    /// document promises none (FEEDBACK56.md, Q-856): a field left out of one is not said; a
    /// field of the wrong type is, and so is one a record needs.
    #[test]
    fn a_result_shape_may_leave_fields_out() {
        clean("fn person() -> { ok: bool } = {}\nfn rows() -> list<{ x: int, y: int? }> = [{}]\nprint(person(), rows())");
        exactly(
            "type User = { name: str }\nfn p() -> { ok: bool } = { ok: 1 }\nfn u() -> list<User> = [{}]",
            &["2: `p` must return { ok: bool }, but this has `ok` as int 1, and it must be bool", "3: `u` must return list<User>, but this has `[0]` without `name`, which User needs"],
        );
    }

    #[test]
    fn empty_one_and_last_items() {
        clean("fn a() -> list<int> { return [] }\nprint(a())");
        exactly("fn a() -> list<int> { return [\"x\"] }", &["1: `a` must return list<int>, but `[0]` is str \"x\""]);
        exactly("fn a() -> list<int> { return [1, 2, 3.5] }", &["1: `a` must return list<int>, but `[2]` is float 3.5"]);
    }
}

mod q1604_props {
    use super::*;

    #[test]
    fn held_to_their_types() {
        exactly(
            "type Item = { id: int, title: str }\nview Card(n: int, item: Item, tags: list<str>) = <p>{n}{item.title}</p>\nroute GET /a = <Card n={5} item={{ id: \"x\", title: \"t\" }} tags={[1, 2]} />\nroute GET /b = <Card n={5} item={[1]} tags={[\"a\"]} />\nroute GET /c = <Card n={5} item={{ id: 1 }} tags={[]} />",
            &[
                "3: prop `item` of <Card> has `item.id` as str \"x\", but it must be int",
                "3: prop `tags` of <Card> must be list<str>, but `tags[0]` is int 1",
                "4: prop `item` of <Card> must be Item, got list",
                "5: prop `item` of <Card> is missing `title`, which Item needs",
            ],
        );
        clean("type Item = { id: int, title: str }\nview Card(item: Item, tags: list<str>) = <p>{item.title}</p>\nroute GET / = <Card item={{ id: 1, title: \"t\" }} tags={[\"a\"]} />");
    }
}

mod q1606_paths {
    use super::*;

    #[test]
    fn the_path_and_every_missing_field() {
        let src = format!(
            "{}fn nest(m: {{ a: {{ b: list<{{ c: int }}> }} }}) -> int {{ return 1 }}\nfn save(o: Order) -> int {{ return o.id }}\nprint(nest({{ a: {{ b: [{{ c: \"z\" }}] }} }}))\nprint(save({{ id: 1 }}))\nprint(save({{ id: 1, customer: \"c\", total: 1m, status: \"open\", lines: [], placed: \"2026-01-01\" }}))",
            ORDER
        );
        exactly(
            &src,
            &[
                "5: argument `m` of `nest` has `m.a.b[0].c` as str \"z\", but it must be int",
                "6: argument `o` of `save` is missing `customer`, `total`, `status`, `lines`, `placed` and `ship_to`, which Order needs",
                "7: argument `o` of `save` is missing `ship_to`, which Order needs",
            ],
        );
    }

    #[test]
    fn nested_missing_fields_and_the_whole_value() {
        exactly(
            "type Address = { city: str, zip: str }\ntype User = { name: str, address: Address }\nfn f(u: User) -> int { return 1 }\nprint(f({ name: \"x\", address: { zip: \"1\" } }))",
            &["4: argument `u` of `f` has `u.address` without `city`, which Address needs"],
        );
        clean("type Address = { city: str, zip: str? }\ntype User = { name: str, address: Address }\nfn f(u: User) -> int { return 1 }\nprint(f({ name: \"x\", address: { city: \"c\" } }))");
    }
}

mod q1607_items_from_zero {
    use super::*;

    #[test]
    fn as_code_writes_them() {
        exactly(
            "type User = { email: str, name: str }\nfn f(xs: list<int>) -> int { return 1 }\nfn g(u: User) -> int { return 1 }\nprint(f([1, 2, \"three\"]))\nprint(f([\"zero\"]))\nprint(g({ name: \"x\" }))",
            &[
                "4: argument `xs` of `f` must be list<int>, but `xs[2]` is str \"three\"",
                "5: argument `xs` of `f` must be list<int>, but `xs[0]` is str \"zero\"",
                "6: argument `u` of `g` is missing `email`, which User needs",
            ],
        );
        // Text past 40 characters is cut: 40 is shown whole, 41 is not.
        exactly(
            &format!("fn f(xs: list<int>) -> int {{ return 1 }}\nprint(f([\"{}\"]))", "é".repeat(40)),
            &[&format!("2: argument `xs` of `f` must be list<int>, but `xs[0]` is str \"{}\"", "é".repeat(40))],
        );
        exactly(
            &format!("fn f(xs: list<int>) -> int {{ return 1 }}\nprint(f([\"{}\"]))", "é".repeat(41)),
            &[&format!("2: argument `xs` of `f` must be list<int>, but `xs[0]` is str \"{}\"…", "é".repeat(40))],
        );
        let long = "é".repeat(50);
        exactly(
            &format!("fn f(xs: list<int>) -> int {{ return 1 }}\nprint(f([\"{}\"]))", long),
            &[&format!("2: argument `xs` of `f` must be list<int>, but `xs[0]` is str \"{}\"…", "é".repeat(40))],
        );
    }

    #[test]
    fn builtins_count_from_zero() {
        let (ok, _, err) = quillo("run", "q1607-mean", "print(stats.mean([1, 2, \"x\"]))\n");
        assert!(!ok);
        assert!(err.contains("`stats.mean` expects a list of numbers, but `[2]` is str"), "{}", err);
        let (ok, _, err) = quillo("run", "q1607-clip", "print(vec.clip([1, \"a\"], 0, 1))\n");
        assert!(!ok);
        assert!(err.contains("`vec.clip` expects a list of numbers, but `[1]` is str"), "{}", err);
    }
}

mod q1608_result_types {
    use super::*;

    #[test]
    fn other_languages_result_types() {
        exactly("fn f() -> int[] { return [1] }", &["1: a list's item type goes in `<>`: `fn f() -> list<int>`"]);
        exactly("fn f() -> list[int] { return [1] }", &["1: a list's item type goes in `<>`: `fn f() -> list<int>`"]);
        exactly("fn f(a: int) -> list[str]? { return null }", &["1: a list's item type goes in `<>`: `fn f(a: int) -> list<str>?`"]);
        exactly("fn f() -> map<str, int> { return {} }", &["1: only `list` takes a type in `<>`: `-> map`, or the map's fields, `-> { name: str }`"]);
        exactly("fn f() -> Result<int, str> { return 1 }", &["1: an error type goes after `!`: `-> int ! str`"]);
        exactly("fn f() -> Promise<int> { return 1 }", &["1: a function that waits gives its value: `-> int`"]);
        exactly("fn f(x: int) => int { return 1 }", &["1: the result type follows `->`, not `=>`: `fn f(x: int) -> int { … }`"]);
        exactly("fn f(x: int) => x + 1", &["1: expected `=` or `{` to start the body of `f`, found `=>`"]);
    }
}

mod q1609_angle_brackets_and_tuples {
    use super::*;

    #[test]
    fn what_to_write_instead() {
        let cases: &[(&str, &str)] = &[
            ("fn f(xs: map<str, int>) -> int { return 1 }", "1: only `list` takes a type in `<>`: a map is `map`, or its fields, `{ name: str }`"),
            ("type User = { tags: map<str, int> }", "1: only `list` takes a type in `<>`: a map is `map`, or its fields, `{ name: str }`"),
            ("route GET /x ? { p: map<str,int> } {\n  return \"x\"\n}", "1: only `list` takes a type in `<>`: a map is `map`, or its fields, `{ name: str }`"),
            ("fn f(xs: Box<int>) -> int { return 1 }", "1: `Box` takes no type in `<>`: write `Box`"),
            ("fn f(xs: Optional<int>) -> int { return 1 }", "1: there is no `Optional`: `int?` is an int or null"),
            ("fn f(xs: Optional<str>) -> int { return 1 }", "1: there is no `Optional`: `str?` is a str or null"),
            ("fn f(xs: List<int>) -> int { return 1 }", "1: there is no type `List`: the builtin types are written in small letters, `list<int>`"),
            ("fn f(xs: list<int, str>) -> int { return 1 }", "1: a list takes one item type: `list<int | str>`"),
            ("fn f(xs: list<>) -> int { return 1 }", "1: a list's item type goes in `<>`: `list<int>`, or `list` for any items"),
            ("fn f(x: fn(int) -> int) -> int { return 1 }", "1: a function's type is written `fn`, without its parameters"),
            ("fn f(x: (int, str)) -> int { return 1 }", "1: there are no tuples: a list, `[1, 2]`, or a map, `{ a: 1, b: 2 }` (type `{ a: int, b: int }`)"),
            ("fn f() -> (int, str) { return 1 }", "1: there are no tuples: a list, `[1, 2]`, or a map, `{ a: 1, b: 2 }` (type `{ a: int, b: int }`)"),
            ("let x = (1, 2)", "1: there are no tuples: a list, `[1, 2]`, or a map, `{ a: 1, b: 2 }` (type `{ a: int, b: int }`)"),
            ("fn f(x: number) -> int { return 1 }", "1: unknown type `number`: did you mean `num` (an int or a float)?"),
        ];
        for (src, want) in cases {
            exactly(src, &[want]);
        }
    }

    /// The forms that must keep working.
    #[test]
    fn lists_parentheses_and_comparisons_still_parse() {
        clean("fn f(xs: list<list<int>>, m: { a: list<str> }, g: fn) -> list<int>? { return null }\nprint(f([], { a: [] }, (x) => x))");
        clean("let x = (1 + 2) * 3\nlet b = 1 < 2\nprint(x, b)");
        clean("type Ns = list<int>\nlet n = 1\nprint(n < 2)");
    }
}

mod q1610_route_patterns {
    use super::*;

    #[test]
    fn each_points_to_the_other() {
        exactly("fn f(xs: [str]) -> int { return 1 }", &["1: a list type is `list<str>` (`[str]` is how a route pattern writes it)"]);
        exactly("route GET /x ? { q: list<str> } {\n  return \"x\"\n}", &["1: a list in a pattern is `[str]`: `? { q: [str] }`"]);
        exactly("route GET /x ? { n: int? } {\n  return \"x\"\n}", &["1: a field that may be left out takes a default in a pattern: `n: int = 0`"]);
        clean("route GET /x ? { tags: [str], n: int = 0 } {\n  return \"x\"\n}");
    }
}

mod q1611_suggestions {
    use super::*;

    #[test]
    fn no_wrong_guesses() {
        let cases: &[(&str, &str)] = &[
            ("fn f(x: set<int>) -> int { return 1 }", "1: there is no `set` type: a `list<int>`, or a map with the items as keys"),
            ("type Rec = enum { A, B }", "1: there is no `enum`: a union of strings, `type Status = \"active\" | \"inactive\"`"),
            ("fn f() -> void { return 1 }", "1: there is no `void` or `unit`: a function that gives nothing has no `->`"),
            ("fn f() -> unit { return 1 }", "1: there is no `void` or `unit`: a function that gives nothing has no `->`"),
            ("type Status = active | inactive", "1: unknown type `active`: the words of a union are quoted, `\"active\" | \"inactive\"`"),
            ("type Status = \"active\" | inactive", "1: unknown type `inactive`: the words of a union are quoted, `\"active\" | \"inactive\"`"),
            ("route GET /users/{id:integer} {\n  return \"x\"\n}", "1: path parameters are written `:id(int)`, as in `/users/:id(int)`, not `{id:integer}`"),
        ];
        for (src, want) in cases {
            exactly(src, &[want]);
        }
    }

    /// One edit away, or two with the same first letter, still suggested.
    #[test]
    fn near_names_still_suggested() {
        exactly("fn f(x: flaot) -> int { return 1 }", &["1: unknown type `flaot`: did you mean `float`?"]);
        exactly("fn f(x: strng) -> int { return 1 }", &["1: unknown type `strng`: did you mean `str`?"]);
        exactly("fn f(x: integer) -> int { return 1 }", &["1: unknown type `integer`: did you mean `int`?"]);
    }
}

mod q1612_bang_without_type {
    use super::*;

    #[test]
    fn says_the_error_type_is_missing() {
        exactly(
            "fn f() -> int ! { return 1 }",
            &["1: a `!` after the result type names the error's type: `fn f() -> int ! str { … }`; drop the `!` if `f` gives no error"],
        );
        exactly(
            "fn g(a: str) -> list<int> !\n{\n  return []\n}",
            &["1: a `!` after the result type names the error's type: `fn g(a: str) -> list<int> ! str { … }`; drop the `!` if `g` gives no error"],
        );
        // A map as the error type still parses.
        clean("fn f() -> int ! { code: int } { return 1 }\nprint(f())");
    }
}

/// The review's LOW items for slice D (branch feedback107-109).
mod review_lows {
    use super::*;

    /// `{ a: { a: … int } }` nested `n` deep, given "z" at the bottom.
    fn nested(n: usize) -> String {
        let (mut t, mut v) = ("int".to_string(), "\"z\"".to_string());
        for _ in 0..n {
            t = format!("{{ a: {} }}", t);
            v = format!("{{ a: {} }}", v);
        }
        format!("fn f(m: {}) -> int {{ return 1 }}\nprint(f({}))", t, v)
    }

    /// Up to its depth the path is said; past it, what the kinds tell, never nothing (Q-1606).
    #[test]
    fn past_the_walks_depth_the_kinds_still_say_it() {
        exactly(&nested(16), &[&format!("2: argument `m` of `f` has `m{}` as str \"z\", but it must be int", ".a".repeat(16))]);
        for n in [17, 18] {
            exactly(&nested(n), &[&format!("2: argument `m` of `f` {}has `a` as str, but it must be int", "has `a` that ".repeat(n - 1))]);
        }
    }

    #[test]
    fn other_languages_maps_and_sets() {
        exactly("fn f(m: Map<str, int>) -> int { return 1 }", &["1: there is no type `Map`: a map is `map`, or its fields, `{ name: str }`"]);
        exactly("fn f(m: Dict<str, int>) -> int { return 1 }", &["1: there is no type `Dict`: a map is `map`, or its fields, `{ name: str }`"]);
        exactly("fn f(m: Set<str>) -> int { return 1 }", &["1: there is no `Set` type: a `list<str>`, or a map with the items as keys"]);
    }

    #[test]
    fn a_or_an_by_sound() {
        use quillo::ast::article;
        for (w, a) in [("int", "an"), ("Item", "an"), ("str", "a"), ("Uuid", "a"), ("Url", "a"), ("User", "a"), ("Unit", "a"), ("Uri", "a"), ("One", "a"), ("Order", "an"), ("Undo", "an"), ("\"admin\"", "an"), ("", "a")] {
            assert_eq!(article(w), a, "{}", w);
        }
        exactly("fn f(m: Optional<Uuid>) -> int { return 1 }", &["1: there is no `Optional`: `Uuid?` is a Uuid or null"]);
    }

    /// A long union is cut by whole choices; at 40 characters it is shown whole.
    #[test]
    fn a_long_union_is_cut() {
        exactly(
            "fn p(r: \"alpha\" | \"bravo\" | \"charlie\" | \"delta\" | \"echo\" | \"foxtrot\") -> str { return r }\nprint(p(\"zulu\"))",
            &["2: argument `r` of `p` must be \"alpha\" | \"bravo\" | \"charlie\" | \"delta\" | …, got \"zulu\""],
        );
        // `"ab…"` choices adding up to exactly 40 characters: whole.
        exactly(
            "fn p(r: \"aaaaaaaaaaaa\" | \"bbbbbbbbbbbb\" | \"cccc\") -> str { return r }\nprint(p(\"z\"))",
            &["2: argument `r` of `p` must be \"aaaaaaaaaaaa\" | \"bbbbbbbbbbbb\" | \"cccc\", got \"z\""],
        );
        exactly(
            "fn p(r: \"ééééééééééééé\" | \"bbbbbbbbbbbb\" | \"cccc\") -> str { return r }\nprint(p(\"z\"))",
            &["2: argument `r` of `p` must be \"ééééééééééééé\" | \"bbbbbbbbbbbb\" | …, got \"z\""],
        );
    }

    /// No type and no default made up.
    #[test]
    fn suggestions_make_nothing_up() {
        exactly("route GET /x ? { u: User? } {\n  return \"x\"\n}", &["1: a field that may be left out takes a default in a pattern: `u: User = ...`"]);
        exactly("route GET /x ? { s: str? } {\n  return \"x\"\n}", &["1: a field that may be left out takes a default in a pattern: `s: str = \"\"`"]);
        exactly("fn f() ! { return 1 }", &["1: a `!` names the error's type: `fn f() ! str { … }`; drop the `!` if `f` gives no error"]);
    }
}
