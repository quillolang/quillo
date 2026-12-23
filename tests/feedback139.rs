//! FEEDBACK139 (branch feedback139): what `quillo check` says of a type that is not there. The
//! names it looks near are counted against the one limit of a check (Q-2285), every builtin type
//! written with a capital is told its own spelling (Q-2286), a name off by its capitals only is
//! suggested (Q-2287), a name whose own line was refused is not refused again (Q-2288), and a
//! view's, a function's or a service's name is no type (Q-2289). From pull request 15 by
//! CoconutTheSlayer.

mod support;

use std::path::Path;
use std::time::Duration;

use quillo::check::{check_file, check_file_opts, check_source, Diagnostic, Options, Severity};

const TAIL: &str = ": a type is a builtin (`int`, `str`, …) or one of the program's `type`s";

fn lines(d: &[Diagnostic]) -> Vec<String> {
    d.iter().filter(|d| d.severity == Severity::Error).map(|d| format!("{}: {}", d.line, d.message)).collect()
}

fn errors(src: &str) -> Vec<String> {
    lines(&check_source(src, "t.qwe", Path::new(".")).diagnostics)
}

fn exactly(src: &str, want: &[&str]) {
    assert_eq!(errors(src), want, "\n--- source ---\n{}", src);
}

fn clean(src: &str) {
    let d = check_source(src, "t.qwe", Path::new(".")).diagnostics;
    assert!(d.is_empty(), "{:#?}\n--- source ---\n{}", d, src);
}

/// The errors of `main.qwe` among `files`.
fn program(name: &str, files: &[(&str, &str)]) -> Vec<String> {
    let dir = support::temp_dir(&format!("f139-{}", name));
    for (f, text) in files {
        let at = dir.join(f);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }
    let d = check_file(&dir.join("main.qwe")).diagnostics;
    let _ = std::fs::remove_dir_all(&dir);
    lines(&d)
}

fn no_type(line: u32, name: &str, near: &str) -> String {
    let near = if near.is_empty() { String::new() } else { format!(" (did you mean `{}`?)", near) };
    format!("{}: there is no type `{}`{}{}, or one taken with `import lib/x.qwe use {}`", line, name, near, TAIL, name)
}

fn small(line: u32, name: &str, builtin: &str) -> String {
    format!("{}: there is no type `{}`: the builtin types are written in small letters, `{}`", line, name, builtin)
}

mod q2285_one_limit {
    use super::*;

    /// `n` types and `n` names a letter off them, in annotations or in patterns.
    fn wrong(n: usize, patterns: bool) -> String {
        let mut s = String::new();
        for i in 0..n {
            s.push_str(&format!("type Rec{:05}x = {{ a: int }}\n", i));
        }
        for i in 0..n {
            if patterns {
                s.push_str(&format!("fn f{}(v) = match v {{ Rec{:05}y => 1, _ => 0 }}\n", i, i));
            } else {
                s.push_str(&format!("fn f{}(v: Rec{:05}y) = 1\n", i, i));
            }
        }
        s
    }

    fn checked(name: &str, src: &str, confined: bool) -> (usize, usize) {
        let dir = support::temp_dir(&format!("f139-{}", name));
        let at = dir.join("main.qwe");
        std::fs::write(&at, src).unwrap();
        // Given time enough that only the limit on what is measured can stop the suggestions.
        let opts = Options { confined, time: Some(Duration::from_secs(3600)), ..Default::default() };
        let d = check_file_opts(&at, Default::default(), opts).diagnostics;
        let _ = std::fs::remove_dir_all(&dir);
        let said: Vec<_> = d.iter().filter(|d| d.message.starts_with("there is no type `Rec")).collect();
        (said.len(), said.iter().filter(|d| d.message.contains("did you mean")).count())
    }

    /// Every wrong name is still said; past the limit, with no suggestion. Before, each of them
    /// was held against every type of the program, however many there were.
    #[test]
    fn a_confined_check_stops_suggesting() {
        for patterns in [false, true] {
            let (said, near) = checked("many", &wrong(1_200, patterns), true);
            assert_eq!(said, 1_200, "patterns: {}", patterns);
            assert!(near > 0 && near < 600, "patterns: {}, suggested {}", patterns, near);
        }
    }

    /// A program of an ordinary size has every one, confined or not.
    #[test]
    fn a_small_program_has_them_all() {
        for patterns in [false, true] {
            for confined in [false, true] {
                assert_eq!(checked("few", &wrong(40, patterns), confined), (40, 40), "patterns: {}, confined: {}", patterns, confined);
            }
        }
        assert_eq!(checked("open", &wrong(1_200, false), false), (1_200, 1_200));
    }

    /// Confined, a name is looked up to 64 letters: that long it is suggested, one more it is not.
    #[test]
    fn a_long_name() {
        for (letters, near) in [(63, 1), (64, 1), (65, 0)] {
            let name = format!("Rec{}", "a".repeat(letters - 3));
            let src = format!("type {}b = {{ a: int }}\nfn f(v: {}c) = 1\n", &name[..letters - 1], &name[..letters - 1]);
            assert_eq!(checked("long", &src, true), (1, near), "{} letters", letters);
        }
    }
}

mod q2286_small_letters {
    use super::*;

    #[test]
    fn every_builtin_with_a_capital() {
        for t in quillo::parser::TYPE_NAMES {
            let name = format!("{}{}", t[..1].to_uppercase(), &t[1..]);
            exactly(&format!("fn f(x: {}) = 1", name), &[&small(1, &name, t)]);
            exactly(&format!("fn f(x: list<{}>) = 1", name), &[&small(1, &name, t)]);
            exactly(&format!("type Holder = {{ a: {}? }}", name), &[&small(1, &name, t)]);
        }
    }

    #[test]
    fn other_languages_names() {
        for (name, t) in [
            ("Integer", "int"), ("Long", "int"), ("String", "str"), ("Boolean", "bool"), ("Object", "any"), ("Double", "float"),
            ("Array", "list"), ("Vec", "list"), ("Dict", "map"), ("Decimal", "dec"), ("Number", "num"), ("DaTe", "date"),
        ] {
            exactly(&format!("fn f(x: {}) = 1", name), &[&small(1, name, t)]);
            exactly(&format!("fn f() -> {} {{ return g() }}\nfn g() = null", name), &[&small(1, name, t)]);
        }
        // Near one, and not one.
        exactly("fn f(x: Dates) = 1", &[&no_type(1, "Dates", "")]);
    }

    /// Before, a type near it in letters was suggested instead: `Later` for `Date`.
    #[test]
    fn before_a_type_near_it() {
        exactly("type Later = { a: int }\nfn f(x: Date) = 1", &[&small(2, "Date", "date")]);
    }

    #[test]
    fn a_type_of_the_programs_own_is_it() {
        for t in ["Date", "Response", "Money", "Number", "Vec", "Html", "Int"] {
            clean(&format!("type {} = {{ y: int }}\nfn f(d: {}) -> {} {{ return d }}\nprint(f({{ y: 1 }}).y)", t, t, t));
        }
    }

    #[test]
    fn in_a_pattern() {
        exactly("fn f(x) = match x { Int => 1, _ => 0 }", &["1: there is no type `Int`, so this never matches (did you mean `int`?)"]);
        exactly("fn f(x) = match x { [Decimal] => 1, _ => 0 }", &["1: there is no type `Decimal`, so this never matches (did you mean `dec`?)"]);
        exactly("fn f(x) = match x { Strr => 1, _ => 0 }", &["1: there is no type `Strr`, so this never matches (did you mean `str`?)"]);
    }
}

mod q2287_capitals_only {
    use super::*;

    #[test]
    fn the_type_is_suggested() {
        exactly("type OrderLine = { id: int }\nfn f(o: Orderline) = o", &[&no_type(2, "Orderline", "OrderLine")]);
        exactly("type Orderline = { id: int }\nfn f(o: OrderLINE) = o", &[&no_type(2, "OrderLINE", "Orderline")]);
        exactly("type Usér = { id: int }\nfn f(o: UsÉr) = o", &[&no_type(2, "UsÉr", "Usér")]);
        exactly(
            "type OrderLine = { id: int }\nfn f(o) = match o { Orderline => 1, _ => 0 }",
            &["2: there is no type `Orderline`, so this never matches (did you mean `OrderLine`?)"],
        );
    }

    /// Before one a letter off; of two, the first in the alphabet, the same every run.
    #[test]
    fn before_a_letter_off() {
        for _ in 0..8 {
            exactly(
                "type Orderlines = { id: int }\ntype OrderLine = { id: int }\ntype OrderLIne = { id: int }\nfn f(o: Orderline) = o",
                &[&no_type(4, "Orderline", "OrderLIne")],
            );
        }
        exactly("type User = { id: int }\nfn f(o: Usr) = o", &[&no_type(2, "Usr", "User")]);
    }
}

mod q2288_said_once {
    use super::*;

    #[test]
    fn a_file_that_is_not_there() {
        for main in [
            "import lib/missing.qwe use Missing\nfn f(u: Missing) = u\nfn g(u) = match u { Missing => 1, _ => 0 }\n",
            "use \"lib/missing.qwe\"\nfn f(u: Missing) = u\nfn g(u) = match u { Missing => 1, _ => 0 }\n",
        ] {
            let got = program("gone", &[("main.qwe", main)]);
            assert!(got.len() == 1 && got[0].starts_with("1: "), "{:#?}", got);
        }
    }

    #[test]
    fn a_name_the_file_does_not_have() {
        let got = program("noname", &[
            ("main.qwe", "import lib/geo.qwe use Missing, Point as Pt\nfn f(u: Missing, p: Pt) = u\nfn g(o: Othr) = o\n"),
            ("lib/geo.qwe", "type Point = { x: int }\n"),
        ]);
        assert!(got.len() == 2 && got[0].contains("no public name `Missing`"), "{:#?}", got);
        // Another wrong name of the file is still said.
        assert_eq!(got[1], no_type(3, "Othr", ""));
    }

    #[test]
    fn a_file_that_does_not_parse() {
        let got = program("broken", &[
            ("main.qwe", "use \"lib/broken.qwe\"\nfn f(u: BrokenUser) = u\nfn g(o: Othr) = o\n"),
            ("lib/broken.qwe", "type BrokenUser = { n: int }\nfn bad(= 1\n"),
        ]);
        assert_eq!(got.len(), 2, "{:#?}", got);
        assert!(got.contains(&no_type(3, "Othr", "")), "{:#?}", got);
    }

    /// A failed import is its own file's: another file's wrong name is said.
    #[test]
    fn another_files_name_is_said() {
        let got = program("two", &[
            ("main.qwe", "import lib/missing.qwe use Missing\nimport lib/b.qwe use b\nfn f(u: Missing) = u\nprint(b(1))\n"),
            ("lib/b.qwe", "fn b(u: Missing) = u\n"),
        ]);
        assert_eq!(got.iter().filter(|m| m.contains("there is no type `Missing`")).count(), 1, "{:#?}", got);
    }

    #[test]
    fn a_type_inside_a_function() {
        exactly("fn l() {\n  type Local = { next: Local? }\n}", &["2: `type` must be at the top level"]);
        exactly(
            "fn l() {\n  type Local = { n: int }\n  let g = (x: Local) => 1\n  return g(match 1 { Local => 1, _ => 0 })\n}",
            &["2: `type` must be at the top level"],
        );
        exactly("fn l() {\n  type Local = { n: int }\n}\nfn m(x: Othr) = 1", &["2: `type` must be at the top level", &no_type(4, "Othr", "")]);
    }
}

mod q2289_no_type_of_that_name {
    use super::*;

    fn defined(line: u32, name: &str, at: &str) -> String {
        format!("{}: there is no type `{}` (`{}`, {}, is no `type`){}", line, name, name, at, TAIL)
    }

    #[test]
    fn a_view_a_function_and_a_component() {
        exactly("view Card() = <div/>\nfn f(c: Card) = c", &[&defined(2, "Card", "line 1")]);
        exactly("fn Make() = 1\ntype Holder = { a: list<Make> }", &[&defined(2, "Make", "line 1")]);
        exactly("fn f() -> Counter? { return null }\ncomponent Counter() {\n  state n = 0\n  <p>{n}</p>\n}", &[&defined(1, "Counter", "line 2")]);
        exactly("view Int() = <div/>\nfn f(c: Int) = c", &[&small(2, "Int", "int")]);
        // A type near it is what was meant.
        exactly("view Usr() = <div/>\ntype User = { n: int }\nfn f(c: Usr) = c", &[&format!(
            "3: there is no type `Usr` (did you mean `User`?) (`Usr`, line 1, is no `type`){}", TAIL)]);
    }

    #[test]
    fn in_another_file() {
        let got = program("far", &[
            ("main.qwe", "import lib/ui.qwe use Card\nfn f(c: Card) = c\nroute GET / = <Card/>\nprint(f(1))\n"),
            ("lib/ui.qwe", "\nview Card() = <div/>\n"),
        ]);
        assert_eq!(got.len(), 1, "{:#?}", got);
        // The file as the program names it, never where the program is on the machine.
        assert_eq!(got[0], defined(2, "Card", "lib/ui.qwe:2"));
    }

    #[test]
    fn in_a_pattern() {
        exactly(
            "view Card() = <div/>\nfn f(c) = match c { Card => 1, _ => 0 }",
            &["2: there is no type `Card`, so this never matches (`Card`, line 1, is no `type`)"],
        );
    }

    /// What such a program did: no value was ever one.
    #[test]
    fn the_forms_that_work() {
        // A type used before its line, in a view's parameters, and beside a view near its name.
        clean("fn f(u: User?) -> list<User> { return [] }\ntype User = { n: int }\nview UserCard(user: User) = <p>{user.n}</p>\nroute GET / = <UserCard user={{ n: 1 }}/>\nprint(f(null))");
        clean("type Role = \"a\" | \"b\"\ntype Tree = { kids: list<Tree>, role: Role }\nfn f(t: Tree) = match t.kids { [Tree] => 1, _ => 0 }\nprint(f({ kids: [], role: \"a\" }))");
        let got = program("alias", &[
            ("main.qwe", "import lib/geo.qwe use Point as Pt\ntype Wrapper = { p: Pt }\nfn id(p: Pt) -> Pt = p\nfn far(w: Wrapper) = match w.p { Pt => 1, _ => 0 }\nprint(id({ x: 1 }).x, far({ p: { x: 1 } }))\n"),
            ("lib/geo.qwe", "type Point = { x: int }\n"),
        ]);
        assert!(got.is_empty(), "{:#?}", got);
    }
}
