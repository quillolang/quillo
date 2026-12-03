//! FEEDBACK108.md, slice G (branch feedback107-109): run-time messages, Q-1634 to Q-1643, and
//! FEEDBACK89.md's Q-1390 seen again. An operator, an index or a call given an error value says
//! what failed and where; null, NaN, booleans, overflows and `/` by 0 name their cause and numbers;
//! a lambda is named by where it is held or made; a value that is no function, `sort`'s items, a
//! builtin's missing arguments, a misspelled method, `range`, `repeat`, `..` and `match` say what
//! they were given. The browser says what the server says.

mod support;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use quillo::Interp;

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// A child under a deadline: (success, stdout and stderr together).
fn waited(mut cmd: Command, what: &str) -> (bool, String) {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("{} passed its deadline", what);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A folder of files, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = support::temp_dir(&format!("f108g-{}", name));
        for (f, text) in files {
            std::fs::write(d.join(f), text).unwrap();
        }
        Dir(d)
    }

    fn quillo(&self, args: &[&str]) -> (bool, String) {
        let mut c = Command::new(bin());
        c.args(args).current_dir(&self.0);
        waited(c, &format!("quillo {:?}", args))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `quillo run main.qwe` on `src`, checked first: what it printed and said.
fn run(name: &str, src: &str) -> String {
    let d = Dir::new(name, &[("main.qwe", src)]);
    d.quillo(&["run", "main.qwe"]).1
}

/// `quillo check main.qwe` on `src`: its diagnostics.
fn check(name: &str, src: &str) -> String {
    let d = Dir::new(name, &[("main.qwe", src)]);
    d.quillo(&["check", "main.qwe"]).1
}

/// The run stopped with exactly this message on this line.
#[track_caller]
fn stops(name: &str, src: &str, want: &str) {
    let out = run(name, src);
    assert!(out.contains(&format!("quillo: {}\n", want)), "want\n  quillo: {}\ngot\n{}\n--- source ---\n{}", want, out, src);
}

// ---- the server and the browser -------------------------------------------------------------

fn loaded(src: &str) -> Interp {
    let mut it = Interp::new(".");
    it.load_source(src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

/// What the server's `__t` gives, as `repr` writes it, or "ERROR: ...".
fn server_of(it: &mut Interp) -> String {
    match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
        Err(quillo::interp::Ctrl::Return(v)) => v.repr(),
        Err(quillo::interp::Ctrl::Reply(_)) => "REPLY".into(),
    }
}

/// What Node prints running `__t` compiled for the browser, under a deadline.
fn browser_of(it: &Interp) -> String {
    let js = quillo::client::test_script(it, "__t").unwrap_or_else(|e| panic!("{}", e));
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let file = support::temp_dir(&format!("f108g-node-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst))).join("t.cjs");
    std::fs::write(&file, js).unwrap();
    let mut c = Command::new("node");
    c.arg(&file);
    let (ok, out) = waited(c, "node");
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
    assert!(ok, "node failed: {}", out);
    out.trim().to_string()
}

/// (server, browser) for `body` as `__t`'s, after `defs`; None without Node, which is said (and
/// fails the test under `QUILLO_REQUIRE_TOOLS`): then only the server's half is run.
fn both(defs: &str, body: &str) -> Option<(String, String)> {
    if !support::node_check() {
        eprintln!("this test needs Node 22+ for the browser's half; only the server's was run");
        return None;
    }
    let mut it = loaded(&format!("{}\nfn __t() {{\n{}\n}}\n", defs, body));
    let server = server_of(&mut it);
    Some((server, browser_of(&it)))
}

/// The server and the browser both say `want`.
#[track_caller]
fn same(body: &str, want: &str) {
    same_with("", body, want);
}

#[track_caller]
fn same_with(defs: &str, body: &str, want: &str) {
    let Some((s, b)) = both(defs, body) else {
        let mut it = loaded(&format!("{}\nfn __t() {{\n{}\n}}\n", defs, body));
        assert_eq!(server_of(&mut it), want, "server\n{}", body);
        return;
    };
    assert_eq!(s, want, "server\n{}", body);
    assert_eq!(b, want, "browser\n{}", body);
}

/// The server says `server`, the browser `browser` (an error value has no place there).
#[track_caller]
fn each(body: &str, server: &str, browser: &str) {
    let Some((s, b)) = both("", body) else {
        let mut it = loaded(&format!("fn __t() {{\n{}\n}}\n", body));
        assert_eq!(server_of(&mut it), server, "server\n{}", body);
        return;
    };
    assert_eq!(s, server, "server\n{}", body);
    assert_eq!(b, browser, "browser\n{}", body);
}

const PASS_ON: &str = " (pass it on with `?`, or give a value with `??`)";

mod q1634_error_values_say_what_failed {
    use super::*;

    #[test]
    fn an_operator_says_the_error_and_where_it_was_made() {
        stops(
            "q1634-mul",
            "fn f(s) -> int = int(s)? + 1\nlet v = json.parse(\"[\\\"a\\\"]\")\nlet r = f(v[0])\nprint(r * 2)\n",
            &format!("main.qwe:4: cannot multiply error and int: the left side failed before this, main.qwe:1: `int`: \"a\" is not an int{}", PASS_ON),
        );
    }

    #[test]
    fn the_right_side_a_compare_an_index_a_negation_and_a_call() {
        let e = "let v = json.parse(\"[\\\"a\\\"]\")\n    let r = int(v[0])\n";
        each(
            &format!("{}    return 1 + r", e),
            &format!("ERROR: cannot add int and error: the right side failed before this, `int`: \"a\" is not an int{}", PASS_ON),
            &format!("ERROR: cannot add int and error: the right side failed before this, `int`: \"a\" is not an int{}", PASS_ON),
        );
        each(
            &format!("{}    return r < 1", e),
            &format!("ERROR: cannot compare error with int: the left side failed before this, `int`: \"a\" is not an int{}", PASS_ON),
            &format!("ERROR: cannot compare error with int: the left side failed before this, `int`: \"a\" is not an int{}", PASS_ON),
        );
        each(
            &format!("{}    return [1, 2][r]", e),
            &format!("ERROR: cannot index list with error: the index failed before this, `int`: \"a\" is not an int{}", PASS_ON),
            &format!("ERROR: cannot index list with error: the index failed before this, `int`: \"a\" is not an int{}", PASS_ON),
        );
        each(
            &format!("{}    return -r", e),
            &format!("ERROR: cannot negate error: it failed before this, `int`: \"a\" is not an int{}", PASS_ON),
            &format!("ERROR: cannot negate error: it failed before this, `int`: \"a\" is not an int{}", PASS_ON),
        );
    }

    #[test]
    fn where_it_was_made_is_said_from_the_programs_folder_wherever_quillo_starts() {
        let d = Dir::new("q1634-cwd", &[("main.qwe", "let v = json.parse(\"[\\\"a\\\"]\")\nlet r = int(v[0])\nprint(r * 2)\n")]);
        let mut c = Command::new(bin());
        c.args(["run", "--no-check", d.0.join("main.qwe").to_str().unwrap()]).current_dir("/");
        let (_, out) = waited(c, "quillo run");
        let said = out.split("cannot multiply").nth(1).unwrap_or_else(|| panic!("{}", out));
        let said = said.lines().next().unwrap();
        assert!(said.starts_with(" error and int: the left side failed before this, main.qwe:2: `int`: \"a\" is not an int"), "{}", out);
        no_folder_named(said, &d.0);
    }

    /// In production the browser hides a builtin's error, as `repr` does: its text never reaches
    /// the console or the page's list of errors; where the server shows errors, it is shown.
    #[test]
    fn the_browser_hides_a_builtins_error_in_production() {
        if !support::node_check() {
            eprintln!("this test needs Node 22+");
            return;
        }
        let it = loaded("fn __t() {\n    let v = json.parse(\"[\\\"secret\\\"]\")\n    let r = int(v[0])\n    return [r + 1, -r]\n}\n");
        let js = |hide: bool| quillo::value::hiding_here(hide, || quillo::client::test_script(&it, "__t").unwrap());
        let run_js = |js: String| {
            let file = support::temp_dir("f108g-node-hide").join(format!("t{}.cjs", js.len()));
            std::fs::write(&file, js).unwrap();
            let mut c = Command::new("node");
            c.arg(&file);
            let out = waited(c, "node").1;
            let _ = std::fs::remove_file(&file);
            out
        };
        let hidden = run_js(js(true));
        assert!(hidden.contains(&format!("cannot add error and int: the left side failed before this, internal error{}", PASS_ON)), "{}", hidden);
        assert!(!hidden.contains("secret"), "{}", hidden);
        let shown = run_js(js(false));
        assert!(shown.contains("the left side failed before this, `int`: \"secret\" is not an int"), "{}", shown);
        // The program's own error is its own to show, in production too.
        let it = loaded("fn __t() {\n    let r = err(\"mine\")\n    return r + 1\n}\n");
        let own = run_js(quillo::value::hiding_here(true, || quillo::client::test_script(&it, "__t").unwrap()));
        assert!(own.contains("the left side failed before this, mine"), "{}", own);
        let _ = std::fs::remove_dir_all(support::temp_dir("f108g-node-hide"));
    }

    #[test]
    fn unicode_in_the_error_and_the_form_that_works() {
        stops(
            "q1634-unicode",
            "let v = json.parse(\"[\\\"é💥\\\"]\")\nlet r = int(v[0])\nprint(r - 1)\n",
            &format!("main.qwe:3: cannot subtract error and int: the left side failed before this, main.qwe:2: `int`: \"é💥\" is not an int{}", PASS_ON),
        );
        same("let v = json.parse(\"[\\\"5\\\"]\")\n    return int(v[0]) * 2", "10");
        same("let v = json.parse(\"[\\\"5\\\"]\")\n    return (int(v[0]) ?? 0) + 1", "6");
    }
}

/// No part of `dir`'s path, with or without its first `/`, is in `said`: a message names a file
/// relative to the program's folder, or by its name alone (slice G's review).
#[track_caller]
fn no_folder_named(said: &str, dir: &std::path::Path) {
    let real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    for p in [dir, real.as_path()] {
        for part in p.components().filter_map(|c| c.as_os_str().to_str()).filter(|c| c.len() > 1) {
            assert!(!said.contains(part), "`{}` of {} is in: {}", part, p.display(), said);
        }
    }
}

mod q1635_nan_is_named {
    use super::*;

    #[test]
    fn ordering_nan_says_so_on_either_side() {
        let nan = "let v = json.parse(\"[0]\")\n    let n = v[0] / 0.0 - v[0] / 0.0\n";
        let why = "NaN has no order (it comes from 0.0 / 0.0, or inf - inf): test it first: `x != x` is true only for NaN";
        same(&format!("{}    return n < 1.5", nan), &format!("ERROR: cannot compare NaN with 1.5: {}", why));
        same(&format!("{}    return 2.5 >= n", nan), &format!("ERROR: cannot compare 2.5 with NaN: {}", why));
        same(&format!("{}    return n <= n", nan), &format!("ERROR: cannot compare NaN with NaN: {}", why));
        // What is no NaN compares as before.
        same("let v = json.parse(\"[0.5]\")\n    return v[0] < 1.0", "true");
    }
}

mod q1636_null_in_arithmetic {
    use super::*;

    const WHY: &str = ": a missing map key, a field of null and `xs[i]` past the end are null; give a default with `x ?? 0`";

    #[test]
    fn null_on_either_side_says_where_null_comes_from() {
        same("let v = json.parse(\"{\\\"user\\\": {}}\")\n    return v.user.age * 2", &format!("ERROR: cannot multiply null and int{}", WHY));
        same("let xs = json.parse(\"[1]\")\n    return xs[5] + 1", &format!("ERROR: cannot add null and int{}", WHY));
        same("let xs = json.parse(\"[1]\")\n    return 10 - xs[3]", &format!("ERROR: cannot subtract int and null{}", WHY));
        // `<` keeps its own hint, and `??` the way that works.
        same("let xs = json.parse(\"[1]\")\n    return (xs[5] ?? 0) + 1", "1");
    }
}

mod q1637_overflow_and_zero_name_their_numbers {
    use super::*;

    #[test]
    fn operators() {
        same(
            "let v = json.parse(\"{\\\"n\\\": 9223372036854775807}\")\n    return v.n + 1",
            "ERROR: integer overflow: 9223372036854775807 + 1 is past the largest int; use a float (`float(a) + b`) or a dec",
        );
        same(
            "let v = json.parse(\"{\\\"n\\\": -9223372036854775807}\")\n    return v.n - 2",
            "ERROR: integer overflow: -9223372036854775807 - 2 is past the smallest int; use a float (`float(a) - b`) or a dec",
        );
        same(
            "let v = json.parse(\"[3037000500]\")\n    return v[0] * (0 - v[0])",
            "ERROR: integer overflow: 3037000500 * (-3037000500) is past the smallest int; use a float (`float(a) * b`) or a dec",
        );
        // One below the limit fits.
        same("let v = json.parse(\"{\\\"n\\\": 9223372036854775806}\")\n    return v.n + 1", "9223372036854775807");
    }

    #[test]
    fn division_by_zero_says_which() {
        same("let v = json.parse(\"{\\\"z\\\": 0}\")\n    return 7 % v.z", "ERROR: division by zero: `7 % 0`: an int `%` by 0 is an error, so test `d != 0` first");
        same("let v = json.parse(\"{\\\"z\\\": 0}\")\n    return -7 / v.z", "ERROR: division by zero: `-7 / 0`: an int `/` by 0 is an error, so test `d != 0` first");
        same("let v = json.parse(\"{\\\"z\\\": 0}\")\n    return floor(7 / v.z)", "ERROR: division by zero: `floor(7 / 0)`: an int `/` by 0 is an error, so test `d != 0` first");
        same("let v = json.parse(\"{\\\"z\\\": 0}\")\n    return 1.5m / v.z", "ERROR: division by zero: `1.5m / 0`: a dec `/` by 0 is an error, so test `d != 0` first");
        // A float on a side is no error.
        same("let v = json.parse(\"{\\\"z\\\": 0}\")\n    return 7.0 / v.z", "inf");
    }

    #[test]
    fn builtins() {
        same("let v = json.parse(\"[30]\")\n    return pow(10, v[0])", "ERROR: integer overflow: `pow(10, 30)` is past the largest int: `pow(10.0, 30)` gives a float, `pow(dec(10), 30)` a dec");
        same("let v = json.parse(\"[21]\")\n    return math.factorial(v[0])", "ERROR: integer overflow: `math.factorial(21)` is past the largest int: 20 is the largest that fits");
        same("let v = json.parse(\"[20]\")\n    return math.factorial(v[0])", "2432902008176640000");
        same("let v = json.parse(\"[-9223372036854775807]\")\n    return abs(v[0] - 1)", "ERROR: integer overflow: `abs(-9223372036854775808)` has no positive int; `abs(float(x))` gives a float");
        same("let v = json.parse(\"[9223372036854775807, 1]\")\n    return sum(v)", "ERROR: integer overflow in `sum` at `[1]`: the total is past the largest int; use `float(...)` or `dec(...)` items");
        same("let v = json.parse(\"[1, 2, 3]\")\n    return sum(v)", "6");
        same(
            "let v = json.parse(\"[2]\")\n    return 79228162514264337593543950335m * v[0]",
            "ERROR: decimal overflow: 79228162514264337593543950335m * 2 is past the largest dec, 79228162514264337593543950335; a float holds numbers this large",
        );
        same("let v = json.parse(\"[-1]\")\n    return math.lcm(9223372036854775807, 2 * v[0])", "ERROR: integer overflow: `math.lcm` gives an int past what an int holds; use floats");
    }

    #[test]
    fn negation_in_compiled_code_says_what_the_interpreter_says() {
        let want = "integer overflow: -(-9223372036854775808) is past the largest int; use a float (`-float(x)`) or a dec";
        // A loop the JIT compiles: its `-t` fails as the interpreter's does.
        let src = "fn f() {\n    let t = 0\n    let xs = [0]\n    for i in 0..1000 {\n        xs = set(xs, 0, i)\n        t = i == 900 ? -9223372036854775807 - 1 : t\n        t = -t\n    }\n    return t\n}\nprint(f())\n";
        stops("q1637-jit", src, &format!("main.qwe:7: {}", want));
        same("let v = json.parse(\"[-9223372036854775807]\")\n    return -(v[0] - 1)", &format!("ERROR: {}", want));
    }
}

mod q1638_lambdas_are_named {
    use super::*;

    #[test]
    fn by_the_map_key_or_the_let_that_holds_it() {
        stops(
            "q1638-key",
            "let h = { go: (a, b) => a + b }\nprint(h.go(1))\n",
            "main.qwe:2: missing argument `b` in call to `h.go` (the function made at main.qwe:1): (a, b)",
        );
        stops(
            "q1638-let",
            "let add = (a, b) => a + b\nprint([1, 2] | map(add))\n",
            "main.qwe:2: missing argument `b` in call to `add` (the function made at main.qwe:1): (a, b)",
        );
        stops(
            "q1638-typed",
            "let f = (x: int) => x + 1\nlet v = json.parse(\"[\\\"s\\\"]\")\nprint(f(v[0]))\n",
            "main.qwe:3: argument `x` of `f` (the function made at main.qwe:1) must be int, got str \"s\"",
        );
    }

    #[test]
    fn by_its_line_when_nothing_holds_it_and_never_by_a_full_path() {
        let out = run("q1638-rec", "let v = json.parse(\"[1]\")\nprint([(n) => n + v[0]][0](1, 2))\n");
        assert!(out.contains("the function made at main.qwe:2 takes 1 argument, got 2: (n)"), "{}", out);
        assert!(!out.contains("<fn>"), "{}", out);
        // Run from another folder: the file's name, not the server's path to it.
        let d = Dir::new("q1638-path", &[("main.qwe", "let g = (a, b) => a\nprint(g(1))\n")]);
        let mut c = Command::new(bin());
        c.args(["run", "--no-check", d.0.join("main.qwe").to_str().unwrap()]).current_dir("/");
        let (_, out) = waited(c, "quillo run");
        let said = out.split("missing argument").nth(1).unwrap_or_else(|| panic!("{}", out));
        assert!(said.starts_with(" `b` in call to `g` (the function made at main.qwe:1): (a, b)\n"), "{}", out);
        no_folder_named(said.lines().next().unwrap(), &d.0);
    }

    #[test]
    fn recursion_and_the_call_chain() {
        let out = run("q1638-deep", "let rec = (n) => rec(n + 1)\nprint(rec(1))\n");
        assert!(out.contains("too much recursion (more than 10000 nested calls) in the function made at main.qwe:1"), "{}", out);
        assert!(out.contains("  in the function made at main.qwe:1, called at main.qwe:1"), "{}", out);
        assert!(!out.contains("a function, called"), "{}", out);
    }
}

mod q1639_what_is_no_function {
    use super::*;

    #[test]
    fn names_the_call_and_the_value() {
        stops("q1639-int", "let v = json.parse(\"{\\\"n\\\": 5}\")\nlet g = v.n\nprint(g(1))\n", "main.qwe:3: cannot call `g`: it is int 5, not a function");
        stops("q1639-null", "let v = json.parse(\"{\\\"nul\\\": null}\")\nprint(v.nul(1))\n", "main.qwe:2: cannot call `v.nul`: it is null, not a function (a missing map key is null)");
        // A callee that is no name: the value alone; in the browser too.
        same("let v = json.parse(\"[\\\"x\\\"]\")\n    return v[0](1)", "ERROR: cannot call str \"x\": it is not a function");
        // A long string is cut as values are.
        let long = "y".repeat(60);
        let out = run("q1639-long", &format!("let v = json.parse(\"[\\\"{}\\\"]\")\nlet g = v[0]\nprint(g())\n", long));
        assert!(out.contains(&format!("cannot call `g`: it is str \"{}…, not a function", "y".repeat(39))), "{}", out);
    }
}

mod q1640_sort_names_the_items {
    use super::*;

    #[test]
    fn a_missing_field_in_list_keys() {
        same(
            "let v = json.parse(\"[{\\\"age\\\": 3, \\\"name\\\": \\\"a\\\"}, {\\\"name\\\": \\\"b\\\"}]\")\n    return sort_by(v, (r) => [r.age, r.name])",
            "ERROR: `sort_by` cannot compare list with list: at `[0]` of each, null at `[1]` with int at `[0]`: an item without that field gives null; give one with `?? 0`",
        );
    }

    #[test]
    fn a_text_among_numbers_in_min_and_sort() {
        same("let v = json.parse(\"[3, \\\"1\\\", 2]\")\n    return min(v)", "ERROR: `min` cannot compare the str \"1\" at `[1]` with the int 3 at `[0]`");
        same("let v = json.parse(\"[{\\\"n\\\": 2}, {}]\")\n    return sort_by(v, (r) => r.n)", "ERROR: `sort_by` cannot compare null at `[1]` with the int 2 at `[0]`: an item without that field gives null; give one with `?? 0`");
        // One item, and items of one kind, sort as before.
        same("let v = json.parse(\"[\\\"é\\\"]\")\n    return sort(v)", "[\"é\"]");
        same("let v = json.parse(\"[3, 1, 2]\")\n    return max(v)", "3");
    }
}

mod q1641_a_builtin_given_too_few {
    use super::*;

    #[test]
    fn through_a_variable() {
        same("let fs = [len, split]\n    return fs[0]()", "ERROR: `len` takes 1 argument, got 0: len(x)");
        same("let fs = [str, type_of]\n    return [fs[1](), 0]", "ERROR: `type_of` takes 1 argument, got 0: type_of(x)");
        // A builtin that refuses it itself says so in its own words.
        same("let r = [range][0]\n    return r()", "ERROR: `range`'s `a` must be int, got nothing");
        same("let r = [replace][0]\n    return r(\"a\", \"b\")", "ERROR: `replace`'s `to` must be str, got nothing");
        // An argument the builtin may go without is no error.
        same("let sp = [split][0]\n    return sp(\"a b\")", "[\"a\", \"b\"]");
        same("let r = [range][0]\n    return r(2)", "[0, 1]");
    }
}

mod q1642_a_misspelled_method {
    use super::*;

    #[test]
    fn says_the_near_name_at_run_time() {
        stops("q1642-uper", "let v = json.parse(\"[\\\"a\\\"]\")\nprint(v[0].uper())\n", "main.qwe:2: str has no method `uper` (did you mean `upper`?)");
        stops("q1642-revers", "let v = json.parse(\"[[1]]\")\nprint(v[0].revers())\n", "main.qwe:2: list has no method `revers` (did you mean `reverse`?)");
        // Nothing near: nothing said.
        stops("q1642-far", "let v = json.parse(\"[\\\"a\\\"]\")\nprint(v[0].zzzqq())\n", "main.qwe:2: str has no method `zzzqq`");
    }
}

mod q1643_limits_say_their_numbers {
    use super::*;

    #[test]
    fn range_repeat_and_dotdot() {
        same(
            "let v = json.parse(\"[20000000]\")\n    return 0..v[0]",
            "ERROR: range is too large: `0..20000000` would hold 20,000,000 ints, and a range holds at most 10,000,000; `for i in a..b` loops without making the list",
        );
        same(
            "let v = json.parse(\"[10000001]\")\n    return range(0, v[0])",
            "ERROR: range is too large: `range(0, 10000001)` would hold 10,000,001 ints, and a range holds at most 10,000,000; `for i in a..b` loops without making the list",
        );
        same("let v = json.parse(\"[-10]\")\n    return repeat(\"ab\", v[0])", "ERROR: `repeat` count is -10: it is 0 or more");
        same("let v = json.parse(\"[500000000]\")\n    return repeat(\"ab\", v[0])", "ERROR: `repeat`: \"ab\" 500000000 times is 1,000,000,000 bytes, more than 100,000,000");
        same("let v = json.parse(\"[0]\")\n    return repeat(\"ab\", v[0])", "\"\"");
        same("let v = json.parse(\"[2.5]\")\n    return 0..v[0]", "ERROR: `..` needs two ints, got float 2.5 on the right: `floor(x)` makes an int");
        same("let v = json.parse(\"[\\\"1\\\"]\")\n    return v[0]..5", "ERROR: `..` needs two ints, got str \"1\" on the left: `int(s)` makes an int of text");
    }

    #[test]
    fn booleans_and_match() {
        same_with("fn lt(a, b) = a < b", "let v = json.parse(\"[false]\")\n    return lt(v[0], true)", "ERROR: cannot compare bool with bool: booleans have no order");
        same("let v = json.parse(\"[3]\")\n    return match v[0] { 1 => \"a\" }", "ERROR: no `match` arm matches 3: add `_ => …` for the rest");
        same("let v = json.parse(\"[3]\")\n    return match v[0] { 1 => \"a\", _ => \"b\" }", "\"b\"");
    }
}

mod q1390_an_error_read_as_a_row {
    use super::*;

    #[test]
    fn as_it_runs_the_error_is_said_with_where_it_was_made() {
        stops(
            "q1390-run",
            "let u = db.one(\"select * from userz where id = ?\", 1)\nprint(u.email)\n",
            "main.qwe:2: `u` is an error, not a row, so it has no field `email`: db: no such table: userz (made at main.qwe:1; take it with `?` or `??`)",
        );
        stops(
            "q1390-method",
            "let a = db.connect(\"bogus://x\")\nprint(a.query(\"select 1\"))\n",
            "main.qwe:2: `a` is an error, not a row, so it has no method `query`: db: unable to open database file: ./bogus://x (made at main.qwe:1; take it with `?` or `??`)",
        );
        // In the browser, with no name or place.
        each(
            "let v = json.parse(\"[\\\"a\\\"]\")\n    let r = int(v[0])\n    return r.email",
            "ERROR: `r` is an error, not a row, so it has no field `email`: `int`: \"a\" is not an int (take it with `?` or `??`)",
            "ERROR: this value is an error, not a row, so it has no field `email`: `int`: \"a\" is not an int (take it with `?` or `??`)",
        );
    }

    #[test]
    fn check_warns_of_a_held_connection_and_not_where_the_error_is_taken() {
        let out = check("q1390-warn", "let a = db.connect(\"postgres://nowhere.invalid/x\")\nprint(a.query(\"select 1\"))\n");
        assert!(out.contains("main.qwe:2: warning: `a` may hold the error `db.connect(...)` gives, and `.query()` is called on it as if it could not"), "{}", out);
        for (name, src) in [
            ("q", "let a = db.connect(\"postgres://nowhere.invalid/x\")?\nprint(a.query(\"select 1\"))\n"),
            ("is-err", "let a = db.connect(\"postgres://nowhere.invalid/x\")\nif is_err(a) {\n    print(\"down\")\n} else {\n    print(a.query(\"select 1\"))\n}\n"),
            ("default", "let a = db.connect(\"postgres://nowhere.invalid/x\") ?? db\nprint(a.query(\"select 1\"))\n"),
            ("match", "let a = db.connect(\"postgres://nowhere.invalid/x\")\nprint(match a { map => a.query(\"select 1\"), _ => \"down\" })\n"),
            ("one", "let u = db.one(\"select 1 as n\")\nprint(u.n)\n"),
        ] {
            let out = check(&format!("q1390-{}", name), src);
            assert!(!out.contains("may hold the error"), "{}: {}", name, out);
        }
    }
}
