//! FEEDBACK108.md, slice E (branch feedback107-109): parse-time messages, Q-1613 to Q-1621 and
//! Q-008 seen again. A bracket left open is said where it opened, never on a line past the last;
//! other languages' forms (`for (;;)`, `for x of`, `a if c else b`, `new`, `#`, `^`, `$`) say
//! what to write; a map written with `=`, `=>` or no `:` is told so; a missing imported file says
//! what is there, the same in `run` and `check`; and the "newer Quillo" note stays off typos.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use quillo::check::{check_source, Severity};

/// The errors only, `line: message`.
fn errors(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new("."))
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{}: {}", d.line, d.message))
        .collect()
}

/// The warnings only, `line: message`.
fn warnings(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new("."))
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .map(|d| format!("{}: {}", d.line, d.message))
        .collect()
}

/// Exactly these errors, in this order.
fn exactly(src: &str, want: &[&str]) {
    assert_eq!(errors(src), want, "\n--- source ---\n{}", src);
}

/// No diagnostics at all.
fn clean(src: &str) {
    let r = check_source(src, "t.qwe", Path::new("."));
    let d: Vec<String> = r.diagnostics.iter().map(|d| format!("{}: {}", d.line, d.message)).collect();
    assert!(d.is_empty(), "expected no diagnostics, got {:#?}\n--- source ---\n{}", d, src);
}

/// Whether `quillo check` adds the "written for a newer Quillo" note to `src`'s parse error.
fn noted(src: &str) -> bool {
    !check_source(src, "t.qwe", Path::new(".")).syntax_errors.is_empty()
}

/// How many lines `src` has, as an editor counts them.
fn lines_in(src: &str) -> u32 {
    src.lines().count().max(1) as u32
}

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// `quillo <args>` in `dir`, with `input` on its stdin, under a deadline: (success, stdout + stderr).
fn quillo_in(dir: &Path, args: &[&str], input: &str) -> (bool, String) {
    use std::io::Write;
    let mut child = Command::new(bin())
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("quillo {:?} passed its deadline", args);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A folder of its own holding `files`, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = support::temp_dir(&format!("f108e-{}", name));
        for (f, text) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

mod q1613_brackets_where_they_opened {
    use super::*;

    #[test]
    fn a_block_left_open_is_said_at_its_keyword() {
        exactly("fn a() {\n  if true {\n    print(1)\n\nfn b() { return 2 }\n", &["2: the `{` of `if` on line 2 is never closed: add `}` where its block ends"]);
        exactly("fn total() {\n  return 1\n", &["1: the `{` of `fn total` on line 1 is never closed: add `}` where its block ends"]);
        exactly("if true {\n  print(1)\n} else {\n  print(2)\n", &["3: the `{` of `else` on line 3 is never closed: add `}` where its block ends"]);
        exactly("route GET /a {\n  reply 200 \"x\"\n", &["1: the `{` of `route GET /a` on line 1 is never closed: add `}` where its block ends"]);
        // A map's `{` is no block.
        exactly("fn a() {\n  let m = {\n", &["2: the `{` on line 2 is never closed: add `}` where it ends"]);
    }

    #[test]
    fn a_bracket_closed_on_a_later_line_than_wanted() {
        exactly("let x = (1 + 2\nprint(x)\n", &["1: the `(` on line 1 is never closed: add `)` before `print` on line 2"]);
        exactly("let x = [1, 2\nprint(x)\n", &["1: the `[` on line 1 is never closed: add `]` before `print` on line 2"]);
        exactly("print(1\nlet x = 2\n", &["1: the `(` on line 1 is never closed: add `)` before `let` on line 2"]);
        // Unicode on the line moves nothing.
        exactly("let s = \"é\"\nlet x = (s + \"ü\"\nprint(x)\n", &["2: the `(` on line 2 is never closed: add `)` before `print` on line 3"]);
    }

    #[test]
    fn a_bracket_the_blocks_brace_closed() {
        exactly("fn f() {\n  let a = (1 + 2\n}\nprint(1)\n", &["2: the `(` on line 2 is never closed: add `)` before `}` on line 3"]);
        exactly("fn f() {\n  print(1, 2\n}\n", &["2: the `(` on line 2 is never closed: add `)` before `}` on line 3"]);
        exactly("fn f() {\n  let x = foo(1, [2, 3\n}\n", &["2: the `[` on line 2 is never closed: add `]` before `}` on line 3"]);
        // On one line, as it was.
        exactly("fn f() { let a = (1 + 2 }\n", &["1: expected `)`, found `}`"]);
    }

    #[test]
    fn an_operator_last_and_a_one_line_file() {
        exactly("let y = 1\nlet x = 1 +\n", &["2: line 2 ends with `+`, and nothing follows it"]);
        exactly("let x = 1 +", &["1: line 1 ends with `+`, and nothing follows it"]);
        exactly("let f = (a, b) =>\n", &["1: line 1 ends with `=>`, and nothing follows it"]);
        exactly("let x = (1", &["1: the `(` on line 1 is never closed: add `)` where it ends"]);
    }

    #[test]
    fn never_past_the_last_line() {
        for src in ["fn f()\n", "fn f() {\n", "let x =\n\n\n", "view V() {\n  <p>\n", "let m = {a: 1,\n", "x.\n", "fn f() {\n  return [1,\n"] {
            let r = check_source(src, "t.qwe", Path::new("."));
            assert!(!r.diagnostics.is_empty(), "{:?}", src);
            for d in &r.diagnostics {
                assert!(d.line >= 1 && d.line <= lines_in(src), "{:?}: line {} of {}: {}", src, d.line, lines_in(src), d.message);
            }
        }
    }

    #[test]
    fn same_line_errors_and_valid_brackets_stay() {
        exactly("let x = f(1 2)\n", &["1: expected `)` after arguments, found `2`"]);
        clean("let w = (1 +\n  2)\nlet z = [\n  1,\n  2\n]\nlet m = {\n  a: 1\n}\nprint(w, z, m)\n");
    }

    #[test]
    fn the_repl_reads_on_inside_a_bracket() {
        assert!(quillo::parser::wants_more("the `(` on line 1 is never closed: add `)` where it ends"));
        assert!(quillo::parser::wants_more("the `{` of `if` on line 1 is never closed: add `}` where its block ends"));
        assert!(quillo::parser::wants_more("line 1 ends with `+`, and nothing follows it"));
        assert!(!quillo::parser::wants_more("the `(` on line 1 is never closed: add `)` before `print` on line 2"));
        let d = Dir::new("repl", &[]);
        let (_, out) = quillo_in(&d.0, &["repl"], "let x = (1 +\n2)\nprint(x)\nif true {\nprint(5)\n}\n");
        assert_eq!(out, "3\n5\n");
    }
}

mod q1614_brace_in_parameters {
    use super::*;

    #[test]
    fn a_paren_left_open_before_a_brace() {
        exactly("fn broken( {\nprint(1)\n", &["1: the `(` of `broken` on line 1 is never closed: add `)` before `{`"]);
        exactly("fn broken(a,\n  {\nprint(1)\n", &["1: the `(` of `broken` on line 1 is never closed: add `)` before `{` on line 2"]);
    }

    #[test]
    fn the_parameters_around_the_pattern_are_kept() {
        exactly("fn f(a, {b}) { return 1 }\n", &["1: a parameter is a name, not a `{ ... }` pattern: write `f(a, b)`, or take the map and read its fields"]);
        exactly("fn f(a, {b}, c) { return 1 }\n", &["1: a parameter is a name, not a `{ ... }` pattern: write `f(a, b, c)`, or take the map and read its fields"]);
        // As before: no names, and a view's props.
        exactly("fn f({}) { return 1 }\n", &["1: a parameter is a name, not a `{ ... }` pattern: write `f(title, body)`, or take the map and read its fields"]);
        exactly("view Card({title, body}) {\n  <p>{title}</p>\n}\n", &["1: a view's parameters are its props, each by name: write `view Card(title, body)`, without the braces"]);
    }

    #[test]
    fn in_an_imported_one_line_file_it_is_on_line_1() {
        let d = Dir::new("q1614", &[("main.qwe", "use lib/bad.qwe\nprint(1)\n"), ("lib/bad.qwe", "fn broken( {")]);
        let (ok, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(!ok);
        assert!(out.contains("bad.qwe:1: error: the `(` of `broken` on line 1 is never closed: add `)` before `{`"), "{}", out);
    }
}

mod q1615_other_languages_loops_and_words {
    use super::*;

    const C_FOR: &str = "1: there is no `for (...; ...; ...)`: `for i in range(0, 3) { ... }`";

    #[test]
    fn c_style_for() {
        exactly("for (let i = 0; i < 3; i += 1) { print(i) }\n", &[C_FOR]);
        exactly("for (var i = 0; i < 3; i++) { print(i) }\n", &[C_FOR]);
        exactly("for (i = 0; i < 3; i += 1) { print(i) }\n", &[C_FOR]);
        exactly("for i = 0; i < 3 { print(i) }\n", &[C_FOR]);
        // JavaScript's `(x, i)` keeps its own.
        exactly("let xs = [1]\nfor (x, i) in xs { print(x) }\n", &["2: `for (x, i)`: a pattern takes no parentheses; for each item with its index, write `for [i, x] in enumerate(xs)`"]);
    }

    #[test]
    fn for_of_if_else_and_new() {
        exactly("let xs = [1]\nfor x of xs { print(x) }\n", &["2: expected `in` after the `for` pattern, found `of`: `for x in xs`"]);
        exactly("let x = 1\nlet y = x if x > 0 else 0\n", &["2: there is no `a if c else b`: `c ? a : b`"]);
        exactly("let m = new Map()\n", &["1: there is no `new`: a map is `{}`, a list `[]`, and a type is made by calling it, `User({ ... })`"]);
    }

    #[test]
    fn the_forms_that_work() {
        clean("let xs = [1, 2]\nfor x in xs { print(x) }\nfor [i, x] in enumerate(xs) => print(i)\nlet x = 1\nlet y = x > 0 ? x : 0\nif x > 0 { print(y) } else { print(0) }\nlet new = 3\nprint(new)\n");
    }
}

mod q1616_maps_read_as_blocks {
    use super::*;

    const JOINED: &str = "a map's key and value are joined by `:`: `{ a: 1 }`";
    const NUMBER_KEY: &str = "a map's key is a name or text: `\"3\": 4`";

    #[test]
    fn a_key_and_a_value_with_no_colon() {
        exactly("let m = {a 1}\n", &[&format!("1: {}", JOINED)]);
        exactly("let m = {\"a\" 1}\n", &[&format!("1: {}", JOINED)]);
        exactly("print({a 2.5})\n", &[&format!("1: {}", JOINED)]);
        // A word and then text is a call written without its parentheses, not a map.
        exactly("let r = { log \"x\" }\n", &["1: expected end of statement, found a string"]);
    }

    #[test]
    fn a_key_and_a_value_joined_by_eq() {
        exactly("let m = {a = 1}\n", &[&format!("1: {}, not `=`", JOINED)]);
        exactly("let m = {a = 1, b = 2}\n", &[&format!("1: {}, not `=`", JOINED)]);
        // As a call's argument and a list's item too.
        exactly("print({a = 1})\n", &[&format!("1: {}, not `=`", JOINED)]);
        exactly("let xs = [{a = 1}]\nprint(xs)\n", &[&format!("1: {}, not `=`", JOINED)]);
        exactly("fn f() {\n  let m = {a = 1}\n  return m\n}\nprint(f())\n", &[&format!("2: {}, not `=`", JOINED)]);
    }

    #[test]
    fn a_block_giving_a_function() {
        assert_eq!(warnings("let m = {a => 1}\nprint(m)\n"), ["1: this `{ ... }` is a block that gives a function; a map is `{ a: 1 }`"]);
        assert_eq!(warnings("let m = {a => \"x\"}\nprint(m)\n"), ["1: this `{ ... }` is a block that gives a function; a map is `{ a: 1 }`"]);
        // One that uses its parameter is a function meant.
        assert_eq!(warnings("let f = {a => a + 1}\nprint(f)\n"), Vec::<String>::new());
    }

    #[test]
    fn a_number_key() {
        exactly("let m = {a: 1, 3: 4}\n", &[&format!("1: {}", NUMBER_KEY)]);
        exactly("let m = {3: 4}\n", &[&format!("1: {}", NUMBER_KEY)]);
        exactly("let m = {a: 1, 2.5: 4}\n", &[&format!("1: {}", NUMBER_KEY)]);
    }

    #[test]
    fn maps_and_blocks_that_work() {
        clean("let a = 1\nlet m = {a = 2}\nprint(m, a)\n");
        clean("let a = 1\nprint({a = 2}, [{a = 3}])\n");
        clean("let m = {a: 1, \"b c\": 2}\nlet n = {}\nlet k = 1\nlet s = {k}\nlet f = (x) => { x * 2 }\nlet ok = true\nif ok { print(\"hi\") }\nprint(m, n, s, f(1))\n");
        // A block's body is other code: not told of maps.
        exactly("let ok = true\nif ok { print \"hi\" }\n", &["2: expected end of statement, found a string"]);
    }
}

mod q1617_attribute_brace_left_open {
    use super::*;

    #[test]
    fn a_value_left_open_before_the_tags_end() {
        exactly(
            "view Home() {\n  <input type=\"text\" value={x>\n}\n",
            &["2: `value={` on line 2, column 28 is never closed: add `}` before the tag's `>` on line 2; without it, that `>` is read as greater than"],
        );
        exactly(
            "view Home() {\n  <img src={x/>\n}\n",
            &["2: `src={` on line 2, column 12 is never closed: add `}` before the tag's `/>`; without it, that `/` is read as division and the `>` as greater than"],
        );
        // An error on the tag's own line keeps what Q-1371 says of it.
        exactly("view Home() {\n  <p title={x>hi</p>\n}\n", &["2: `title={` on line 2, column 12: expected `}` to close it, found `<`"]);
    }

    #[test]
    fn values_that_work() {
        clean("let x = 2\nview Home() {\n  <div>\n    <input type=\"text\" value={x}>\n    <p title={x > 1 ? \"big\" : \"small\"}>hi</p>\n  </div>\n}\nroute GET / = Home()\n");
    }
}

mod q1618_a_file_under_one_name {
    use super::*;

    #[test]
    fn use_as_and_star_as() {
        let d = Dir::new("q1618", &[("lib/m.qwe", "fn price() { return 1 }\n")]);
        for (src, line) in [("use lib/m.qwe as m\n", 1), ("import lib/m.qwe use * as m\n", 1)] {
            std::fs::write(d.0.join("main.qwe"), src).unwrap();
            let (ok, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
            assert!(!ok);
            assert!(
                out.contains(&format!("main.qwe:{}: error: a file's names are taken one by one, not under one name: `import lib/m.qwe use price, rate`, or `use lib/m.qwe` for all of them", line)),
                "{}",
                out
            );
        }
    }

    #[test]
    fn import_is_named_at_the_top_level() {
        let d = Dir::new("q1618b", &[("lib/m.qwe", "fn price() { return 1 }\n"), ("main.qwe", "fn f() {\n  import lib/m.qwe use price\n  return price()\n}\nprint(f())\n")]);
        let (_, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(out.contains("main.qwe:2: error: `import` must be at the top level"), "{}", out);
        std::fs::write(d.0.join("main.qwe"), "fn f() {\n  use lib/m.qwe\n  return price()\n}\nprint(f())\n").unwrap();
        let (_, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(out.contains("main.qwe:2: error: `use` must be at the top level"), "{}", out);
    }
}

mod q1619_missing_imported_file {
    use super::*;

    #[test]
    fn a_file_not_there_in_check_and_run() {
        let d = Dir::new("q1619", &[("main.qwe", "import lib/missing.qwe use price\nprint(price())\n"), ("lib/m.qwe", "fn price() { return 1 }\n")]);
        let folder = d.0.canonicalize().unwrap();
        let (_, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(out.contains(&format!("main.qwe:1: error: there is no file lib/missing.qwe (paths count from the program's folder, {})\n", folder.display())), "{}", out);
        let (ok, out) = quillo_in(&d.0, &["run", "--no-check", "main.qwe"], "");
        assert!(!ok);
        assert!(out.contains("there is no file lib/missing.qwe (paths count from the program's folder)"), "{}", out);
        assert!(!out.contains("os error"), "{}", out);
    }

    #[test]
    fn a_folder_and_a_path_without_its_extension() {
        let d = Dir::new("q1619b", &[("main.qwe", "use lib\nprint(1)\n"), ("lib/m.qwe", "fn price() { return 1 }\n"), ("l01.qwe", "let z = 1\n")]);
        let (_, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(out.contains("main.qwe:1: error: lib is a folder: name a file in it, `use lib/m.qwe`\n"), "{}", out);
        let (_, out) = quillo_in(&d.0, &["run", "--no-check", "main.qwe"], "");
        assert!(out.contains("lib is a folder: name a file in it, `use lib/m.qwe`"), "{}", out);
        // No folder: each file it could be, and no far name (`l01.qwe`) suggested.
        std::fs::write(d.0.join("main.qwe"), "import libs use price\nprint(1)\n").unwrap();
        let (_, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(out.contains("main.qwe:1: error: there is no file libs.qwe, libs.qwer or libs.rs\n"), "{}", out);
        let (_, out) = quillo_in(&d.0, &["run", "--no-check", "main.qwe"], "");
        assert!(out.contains("there is no file libs.qwe, libs.qwer or libs.rs"), "{}", out);
    }

    #[test]
    fn a_folder_with_names_taken_and_one_with_no_quillo_file() {
        let d = Dir::new("q1619d", &[("main.qwe", "import lib use price, rate as r\nprint(1)\n"), ("lib/m.qwe", "fn price() { return 1 }\n"), ("lib2/x.txt", "x\n")]);
        let (_, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(out.contains("main.qwe:1: error: lib is a folder: name a file in it, `import lib/m.qwe use price, rate as r`\n"), "{}", out);
        std::fs::write(d.0.join("main.qwe"), "use lib2\nprint(1)\n").unwrap();
        let (_, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(out.contains("main.qwe:1: error: lib2 is a folder: name a .qwe file in it\n"), "{}", out);
    }

    /// A save that did not load is told to open pages without the server's folder
    /// (found in review).
    #[test]
    fn a_page_is_told_no_folder() {
        let d = Dir::new("q1619e", &[("main.qwe", "route GET / = \"ok\"\n")]);
        let port = support::free_port().to_string();
        let mut child = Command::new(bin())
            .args(["run", "main.qwe", "--watch", "--port", &port])
            .current_dir(&d.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let port: u16 = port.parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        let version = loop {
            if let Ok(r) = std::panic::catch_unwind(|| support::send(port, "GET", "/_quillo/events", &[], "")) {
                if r.status == 200 {
                    break r.body;
                }
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("the server did not start");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        std::fs::write(d.0.join("main.qwe"), "import gone.qwe use g\nroute GET / = g()\n").unwrap();
        let said = support::send(port, "GET", &format!("/_quillo/events?v={}&e=0", version), &[], "").body;
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(said, "err:1:\"main.qwe:1: error: there is no file gone.qwe (paths count from the program's folder)\"");
    }

    #[test]
    fn a_close_name_is_suggested() {
        let d = Dir::new("q1619c", &[("main.qwe", "import lib/prise.qwe use price\nprint(price())\n"), ("lib/price.qwe", "fn price() { return 1 }\n")]);
        let (_, out) = quillo_in(&d.0, &["check", "main.qwe"], "");
        assert!(out.contains("there is no file lib/prise.qwe (paths count from the program's folder, ") && out.contains(") (did you mean lib/price.qwe?)\n"), "{}", out);
    }
}

mod q1620_characters_and_numbers {
    use super::*;

    #[test]
    fn other_languages_characters() {
        exactly("# comment\n", &["1: unexpected character `#`: a comment starts with `//`"]);
        exactly("let x = 5 ^ 2\n", &["1: unexpected character `^`: a power is `pow(5, 2)`; for bits, `bit.xor(a, b)`"]);
        exactly("let y = 1\nlet x = $y\n", &["2: unexpected character `$`: a name has no `$`; to put a value in text, `${y}` inside backticks"]);
        // In an attribute's `{...}`, the tag's text read as code: no hint.
        exactly("component Like() {\n    state n = 0\n    <p hidden={n > 0 #main>t</p>\n}\n", &["3: unexpected character `#`"]);
    }

    #[test]
    fn a_number_run_into_letters() {
        exactly("let 3x = 3\n", &["1: `3x` is not a name: a name starts with a letter or `_`"]);
        exactly("let x = 1.5e\n", &["1: `1.5e` has no exponent: `1.5e3`"]);
        exactly("let x = 2e\n", &["1: `2e` has no exponent: `2e3`"]);
        let neither = ": a name starts with a letter or `_`, and a number is written `12`, `1.5e3`, `12.5m` or `0x1F`";
        exactly("let x = 12abc\n", &[&format!("1: `12abc` is neither a number nor a name{}", neither)]);
        exactly("let x = 1m2\n", &[&format!("1: `1m2` is neither a number nor a name{}", neither)]);
        exactly("let x = 3émoi\n", &[&format!("1: `3émoi` is neither a number nor a name{}", neither)]);
    }

    #[test]
    fn what_the_lexer_takes_stays() {
        clean("let a = 1e5\nlet b = 0x1F\nlet c = 1_000\nlet d = 3.0\nlet e = 12.50m\nlet f = 2.5e-3\nlet s = \"# not ^ a $x ${y}\"\nlet t = `total ${a + 1} $ # ^`\nprint(a, b, c, d, e, f, s, t)\n");
    }
}

mod q1621_number_limits_and_let_types {
    use super::*;

    #[test]
    fn past_an_int() {
        exactly(
            "let x = 99999999999999999999\n",
            &["1: number `99999999999999999999` is past an int (at most 9223372036854775807): `99999999999999999999.0` is a float, `99999999999999999999m` a decimal"],
        );
        // One past the most, and one too long for a decimal.
        exactly(
            "let x = 9223372036854775808\n",
            &["1: number `9223372036854775808` is past an int (at most 9223372036854775807): `9223372036854775808.0` is a float, `9223372036854775808m` a decimal"],
        );
        exactly(
            "let x = 123456789012345678901234567890\n",
            &["1: number `123456789012345678901234567890` is past an int (at most 9223372036854775807): `123456789012345678901234567890.0` is a float"],
        );
        exactly("let x = 0x8000000000000000\n", &["1: number `0x8000000000000000` is past an int (at most 0x7FFFFFFFFFFFFFFF)"]);
        clean("let x = 9223372036854775807\nlet y = -9223372036854775808\nprint(x, y)\n");
    }

    #[test]
    fn a_let_with_a_type() {
        exactly("let g: list<int> = [1]\n", &["1: a `let` takes no type, but its value's: `let g = ...`"]);
        exactly("type Rec = { a: int }\nlet x: Rec = [1]\n", &["2: a `let` takes no type, but its value's: `let x = ...`"]);
        exactly("let g: int = 1\n", &["1: a `let` takes no type, but its value's: `let g = ...`, or `int(...)` to make one"]);
    }
}

mod q008_newer_quillo_note_on_typos {
    use super::*;

    #[test]
    fn no_note_on_typos() {
        for src in ["fn f() with dbx {\n  return 1\n}\n", "with dbx {\n}\n", "let 3x = 3\n", "let x = 12abc\n", "let xs = [1]\nfor x of xs { print(x) }\n", "print(1\nlet x = 2\n", "let x = 1.5e\n"] {
            assert!(!noted(src), "noted: {:?} {:?}", src, errors(src));
        }
        assert!(!quillo::error::may_be_newer_syntax("expected `:` and a type after `name`, found `str`"));
        assert!(!quillo::error::may_be_newer_syntax("expected `)` after arguments, found `let`"));
        assert!(!quillo::error::may_be_newer_syntax("expected `in` after the `for` pattern, found `on`"));
    }

    #[test]
    fn an_effect_close_to_one() {
        exactly("fn f() with dbx {\n  return 1\n}\n", &["1: expected an effect after `with` (db, http, fs, env, time, random, net, run), found `dbx` (did you mean `db`?)"]);
        exactly("with dbx {\n}\n", &["1: expected end of statement, found `dbx` (did you mean `db`?): `with db` goes after a function's parameters, `fn f() with db { ... }`"]);
    }

    #[test]
    fn a_word_this_quillo_does_not_know_keeps_it() {
        assert!(noted("let x = 1 frobnicate\n"));
        assert!(noted("fn f() with telepathy {\n  return 1\n}\n"));
        assert!(quillo::error::may_be_newer_syntax("expected end of statement, found `frobnicate`"));
    }
}
