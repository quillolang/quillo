//! FEEDBACK108.md, slice G2 (branch feedback107-109): Q-1605. A function's `list<T>` and map-shape
//! parameters and results are checked to the end as the program runs, as a record's fields are,
//! under `--watch` and `quillo test` alone (the user's decision): a plain `quillo run` or a served
//! program takes them as any list and map, as before, and pays one test of a flag. The browser's
//! development bundle checks them too.

mod support;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// A child under a deadline: (success, stdout, stderr).
fn waited(mut cmd: Command, what: &str) -> (bool, String, String) {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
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
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// A folder of files, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = support::temp_dir(&format!("f108g2-{}", name));
        for (f, text) in files {
            std::fs::write(d.join(f), text).unwrap();
        }
        Dir(d)
    }

    fn quillo_env(&self, args: &[&str], env: &[(&str, &str)]) -> (bool, String, String) {
        let mut c = Command::new(bin());
        c.args(args).current_dir(&self.0).envs(env.iter().copied());
        waited(c, &format!("quillo {:?}", args))
    }

    fn quillo(&self, args: &[&str]) -> (bool, String, String) {
        self.quillo_env(args, &[])
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `quillo check` takes `src`, then `quillo test` on it: everything it said.
fn tested(name: &str, src: &str) -> String {
    let d = Dir::new(name, &[("main.qwe", src)]);
    let (ok, out, err) = d.quillo(&["check", "main.qwe"]);
    assert!(ok, "check refused it:\n{}{}\n--- source ---\n{}", out, err, src);
    let (_, out, err) = d.quillo(&["test", "main.qwe"]);
    format!("{}{}", out, err)
}

/// `quillo test` stopped `test` with exactly this message, on its own line.
#[track_caller]
fn fails_with(out: &str, test: &str, want: &str) {
    let at = out.find(&format!("FAIL main.qwe :: {}\n", test)).unwrap_or_else(|| panic!("`{}` did not fail:\n{}", test, out));
    let next = out[at..].lines().nth(1).unwrap_or_default();
    assert_eq!(next.trim(), want, "\n{}", out);
}

const DEFS: &str = "type Uu = { n: int }
fn f(x: list<Uu>) -> int { return len(x) }
fn h(xs: list<int>) -> list<int> { return xs | map((x) => json.parse(`\"${x}\"`)) }
fn nest(m: { a: { b: list<{ c: int }> } }) -> int { return 1 }
fn ll(xs: list<list<int>>) -> int { return len(xs) }
";

mod q1605_shapes_checked_under_test_and_watch {
    use super::*;

    #[test]
    fn an_argument_list_of_records_names_the_wrong_field() {
        let out = tested(
            "arg",
            &format!("{}test fn bad() {{ print(f(json.parse(`[{{\"n\":1}},{{\"n\":\"x\"}}]`))) }}\ntest fn gone() {{ print(f(json.parse(`[{{\"n\":1}},{{}}]`))) }}\n", DEFS),
        );
        fails_with(&out, "bad", "main.qwe:6: argument `x` of `f` must be list<Uu>, but `x[1].n` is str \"x\", not int");
        fails_with(&out, "gone", "main.qwe:7: argument `x` of `f` must be list<Uu>, but `x[1].n` is missing");
    }

    #[test]
    fn a_result_list_names_the_wrong_item() {
        let out = tested("ret", &format!("{}test fn bad() {{ print(h([1])) }}\n", DEFS));
        fails_with(&out, "bad", "main.qwe:3: `h` must return list<int>, but `[0]` is str \"1\"");
    }

    #[test]
    fn a_map_shape_and_a_nested_list_name_their_path() {
        let out = tested(
            "map",
            &format!(
                "{}test fn shape() {{ print(nest(json.parse(`{{\"a\":{{\"b\":[{{\"c\":\"z\"}}]}}}}`))) }}\ntest fn lists() {{ print(ll(json.parse(`[[1],[2,\"z\"]]`))) }}\n",
                DEFS
            ),
        );
        fails_with(&out, "shape", "main.qwe:6: argument `m` of `nest` must be { a: { b: list<{ c: int }> } }, but `m.a.b[0].c` is str \"z\", not int");
        fails_with(&out, "lists", "main.qwe:7: argument `xs` of `ll` must be list<list<int>>, but `xs[1][1]` is str \"z\", not int");
    }

    /// A name for a list type, a union with a list in it, a unicode field, a float list given a
    /// whole number (refused, as a record's `float` field and a `float` parameter refuse one), and
    /// the last of a million items.
    #[test]
    fn aliases_unions_unicode_floats_and_a_million_items() {
        let out = tested(
            "edges",
            "type Ids = list<int>
type Pp = { prénom: str }
fn al(x: Ids) -> int { return len(x) }
fn un(x: list<int> | str) -> int { return 1 }
fn pp(x: list<Pp>) -> int { return len(x) }
fn fl(xs: list<float>) -> int { return len(xs) }
fn big(xs: list<int>) -> int { return len(xs) }
test fn alias() { print(al(json.parse(`[1, \"a\"]`))) }
test fn union() { print(un(json.parse(`[\"a\"]`))) }
test fn unicode() { print(pp(json.parse(`[{\"prénom\": \"Zoé\"}, {\"prénom\": 5}]`))) }
test fn floats() { print(fl(json.parse(`[1.5, 2]`))) }
test fn million() {
    let xs = range(1000000) | map((i) => i)
    print(big(xs))
    print(big(xs + json.parse(`[\"end\"]`)))
}
",
        );
        fails_with(&out, "alias", "main.qwe:8: argument `x` of `al` must be Ids, but `x[1]` is str \"a\", not int");
        fails_with(&out, "union", "main.qwe:9: argument `x` of `un` must be list<int> | str, but `x[0]` is str \"a\", not int");
        fails_with(&out, "unicode", "main.qwe:10: argument `x` of `pp` must be list<Pp>, but `x[1].prénom` is int 5, not str");
        fails_with(&out, "floats", "main.qwe:11: argument `xs` of `fl` must be list<float>, but `xs[1]` is int 2, not float");
        assert!(out.contains("  | 1000000\nFAIL main.qwe :: million\n"), "{}", out);
        fails_with(&out, "million", "main.qwe:15: argument `xs` of `big` must be list<int>, but `xs[1000000]` is str \"end\", not int");
    }

    /// What must keep working: `any`, unions, `T?`, a bare `list`, empty lists and maps, null where
    /// `T?`, optional map fields; beside one that fails, so that the run is known to check.
    #[test]
    fn the_forms_that_fit_still_pass() {
        let out = tested(
            "fit",
            &format!(
                "{}fn ok(xs: list<int>, a: list<any>, u: list<int | str>, o: list<int?>?, b: list, e: list<Uu>, m: {{ a: int, b: str? }}, fs: list<float>) -> list<int | str> {{ return u }}
test fn fits() {{
    print(ok([1], [1, \"a\", null], [1, \"a\"], null, [true], [], json.parse(`{{\"a\":1}}`), [1.5]))
    print(ok([], [], [], [1, null], [], [{{ n: 1 }}], {{ a: 1, b: null }}, json.parse(`[2.5]`)))
    print(f(json.parse(`[{{\"n\":1,\"more\":true}}]`)))
}}
test fn bad() {{ print(ll(json.parse(`[[\"q\"]]`))) }}
",
                DEFS
            ),
        );
        assert!(out.contains("  | [1, \"a\"]\n  | []\n  | 1\nok   main.qwe :: fits\n"), "{}", out);
        fails_with(&out, "bad", "main.qwe:12: argument `xs` of `ll` must be list<list<int>>, but `xs[0][0]` is str \"q\", not int");
    }

    /// A plain run takes the shapes as any list and map, exactly as before; `quillo test` on the
    /// same program says what is wrong.
    #[test]
    fn a_plain_run_does_not_check_and_quillo_test_does() {
        let src = format!(
            "{}let d = json.parse(`[{{\"n\":1}},{{\"n\":\"x\"}}]`)\nprint(f(d))\nprint(h([1, 2]))\ntest fn t() {{ print(f(d)) }}\n",
            DEFS
        );
        let d = Dir::new("plain", &[("main.qwe", &src)]);
        let (ok, out, err) = d.quillo(&["run", "main.qwe"]);
        assert!(ok, "{}{}", out, err);
        assert_eq!(out, "2\n[\"1\", \"2\"]\n", "{}", err);
        let (_, out, err) = d.quillo(&["test", "main.qwe"]);
        let all = format!("{}{}", out, err);
        // The program's top level runs first in `quillo test` too, and stops there.
        assert!(all.contains("main.qwe:7: argument `x` of `f` must be list<Uu>, but `x[1].n` is str \"x\", not int"), "{}", all);
    }

    /// The JIT compiles no function with a list or map in its annotations (`jit::ty_takes`): the
    /// interpreter checks them, the same with machine code on and off.
    #[test]
    fn the_same_with_the_jit_on_and_off() {
        let src = format!(
            "{}fn sq(x: int) -> int {{ return x * x }}\ntest fn bad() {{\n    let s = 0\n    for i in 0..2000 {{ s = s + sq(i) }}\n    print(s)\n    print(ll(json.parse(`[[1],[2,\"z\"]]`)))\n}}\n",
            DEFS
        );
        let d = Dir::new("jit", &[("main.qwe", &src)]);
        let (ok, out, err) = d.quillo(&["check", "main.qwe"]);
        assert!(ok, "{}{}", out, err);
        let on = d.quillo_env(&["test", "main.qwe"], &[("QUILLO_JIT", "1")]);
        let off = d.quillo_env(&["test", "main.qwe"], &[("QUILLO_JIT", "0")]);
        let on = format!("{}{}", on.1, on.2);
        let off = format!("{}{}", off.1, off.2);
        let strip = |s: &str| s.lines().filter(|l| !l.contains(" ms") && !l.contains("s)")).collect::<Vec<_>>().join("\n");
        assert_eq!(strip(&on), strip(&off));
        assert!(on.contains("  | 2664667000\n"), "{}", on);
        fails_with(&on, "bad", "main.qwe:11: argument `xs` of `ll` must be list<list<int>>, but `xs[1][1]` is str \"z\", not int");
    }

    /// Under `--watch` the page says it, with the program's own file names; served without it, the
    /// same program answers as before.
    #[test]
    fn watch_shows_it_and_a_served_program_does_not_check() {
        let src = format!("{}route GET / = `n=${{f(json.parse(`[{{\"n\":1}},{{\"n\":\"x\"}}]`))}}`\n", DEFS);
        let d = Dir::new("watch", &[("main.qwe", &src)]);
        let (ok, out, err) = d.quillo(&["check", "main.qwe"]);
        assert!(ok, "{}{}", out, err);
        // Started in the program's folder, as `quillo run main.qwe --watch` is: the file is said as
        // it was given.
        let child = Command::new(bin())
            .args(["run", "main.qwe", "--port", "0", "--watch"])
            .current_dir(&d.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut g = support::Guard::new(child);
        let port = support::port_in_stderr(&mut g.0, "main.qwe", Instant::now() + Duration::from_secs(30));
        let a = support::send(port, "GET", "/", &[], "");
        drop(g);
        assert_eq!(a.status, 500, "{}", a.body);
        assert!(a.body.contains("main.qwe:6: argument `x` of `f` must be list<Uu>, but `x[1].n` is str \"x\", not int"), "{}", a.body);
        assert!(!a.body.contains(&d.0.display().to_string()), "{}", a.body);
        let s = support::serve(&d.0.join("main.qwe"), &[]);
        let a = support::send(s.port, "GET", "/", &[], "");
        assert_eq!((a.status, a.body.as_str()), (200, "n=2"));
    }
}

/// Found in review: a list checked against a parameter's or a result's type is not walked again at
/// each call, a list changed after a call that passed is checked again, null is said once, and the
/// walk stops where a record's does, 64 levels down (a name for a type is a level).
mod q1605_review {
    use super::*;

    fn timed(d: &Dir, args: &[&str]) -> (Duration, String) {
        let at = Instant::now();
        let (_, out, err) = d.quillo(args);
        (at.elapsed(), format!("{}{}", out, err))
    }

    /// 200,000 calls over the same 200,000 rows: walked at each call, this took minutes (20,000
    /// took 38 s where a plain run took 0.01 s). `quillo test` runs the loop once, as the plain
    /// run does; a list with one bad row more is still refused.
    #[test]
    fn a_list_checked_once_is_not_walked_again() {
        let defs = "type Row = { id: int, name: str }
fn at(xs: list<Row>, i: int) -> int { return xs[i].id }
fn rows(n: int) -> list<Row> { return range(n) | map((i) => { id: i, name: \"r\" }) }
fn run(n: int) -> int {
    let rs = rows(n)
    let s = 0
    for i in 0..n { s = s + at(rs, i) }
    return s
}
";
        let d = Dir::new("loop", &[
            ("run.qwe", &format!("{}print(run(200000))\n", defs)),
            ("test.qwe", &format!("{}test fn t() {{ print(run(200000)) }}\ntest fn bad() {{ print(at(rows(3) + json.parse(`[{{\"id\":\"x\",\"name\":\"y\"}}]`), 0)) }}\n", defs)),
        ]);
        for f in ["run.qwe", "test.qwe"] {
            let (ok, out, err) = d.quillo(&["check", f]);
            assert!(ok, "{}{}", out, err);
        }
        // Each twice, the faster kept: the first start of a binary pays for its loading.
        let plain = (0..2).map(|_| timed(&d, &["run", "run.qwe"])).min_by_key(|t| t.0).unwrap();
        let tested = (0..2).map(|_| timed(&d, &["test", "test.qwe"])).min_by_key(|t| t.0).unwrap();
        assert_eq!(plain.1, "19999900000\n");
        assert!(tested.1.contains("  | 19999900000\nok   test.qwe :: t\n"), "{}", tested.1);
        let at = tested.1.find("FAIL test.qwe :: bad\n").unwrap_or_else(|| panic!("{}", tested.1));
        assert_eq!(tested.1[at..].lines().nth(1).unwrap().trim(), "test.qwe:11: argument `xs` of `at` must be list<Row>, but `xs[3].id` is str \"x\", not int");
        let ratio = tested.0.as_secs_f64() / plain.0.as_secs_f64();
        assert!(ratio <= 3.0, "quillo test took {:?}, a plain run {:?}: {:.1}x", tested.0, plain.0, ratio);
    }

    /// A list that passed, then given a bad item (a new list: lists do not change in place), is
    /// refused at the next call; so is a result given back changed.
    #[test]
    fn a_list_changed_after_a_passing_call_is_checked_again() {
        let out = tested(
            "changed",
            "type Row = { id: int }
fn at(xs: list<Row>, i: int) -> int { return xs[i].id }
fn same(xs: list) -> list<int> { return xs }
test fn pushed() {
    let xs = [{ id: 1 }, { id: 2 }]
    print(at(xs, 0))
    xs = xs | push(json.parse(`{\"id\":\"x\"}`))
    print(at(xs, 0))
}
test fn set_back() {
    let ys = [1, 2]
    print(same(ys))
    ys = set(ys, 0, json.parse(`\"q\"`))
    print(same(ys))
}
",
        );
        assert!(out.contains("  | 1\nFAIL main.qwe :: pushed\n"), "{}", out);
        fails_with(&out, "pushed", "main.qwe:8: argument `xs` of `at` must be list<Row>, but `xs[2].id` is str \"x\", not int");
        assert!(out.contains("  | [1, 2]\nFAIL main.qwe :: set_back\n"), "{}", out);
        fails_with(&out, "set_back", "main.qwe:3: `same` must return list<int>, but `[0]` is str \"q\"");
    }

    /// "is null, not int", not "is null null"; a record's field says null once too.
    #[test]
    fn null_is_said_once() {
        let out = tested(
            "null",
            "type Tt = { xs: list<int> }
fn f(xs: list<int>) -> int { return len(xs) }
fn k(t: Tt) -> int { return 1 }
test fn item() { print(f(json.parse(`[1, null]`))) }
test fn field() { print(k(json.parse(`{\"xs\":[1,null]}`))) }
",
        );
        fails_with(&out, "item", "main.qwe:4: argument `xs` of `f` must be list<int>, but `xs[1]` is null, not int");
        fails_with(&out, "field", "main.qwe:5: argument `t` of `k` must be Tt, got map { xs: [1, null] } (`xs[1]` must be int, got null)");
    }

    /// The walk goes 64 levels down, as a record's: a value nested 64 lists deep is checked to its
    /// end, 65 deep is taken below that; a name for a type is a level of its own.
    #[test]
    fn the_walk_stops_at_64_levels() {
        let case = |n: usize| {
            let lists = |k: usize| format!("{}{}{}", "list<".repeat(k), "{}", ">".repeat(k));
            let value = format!("{}\\\"z\\\"{}", "[".repeat(n), "]".repeat(n));
            format!(
                "type Li = list<int>\nfn f(x: {}) -> int {{ return 1 }}\nfn g(x: {}) -> int {{ return 1 }}\ntest fn lists() {{ print(f(json.parse(\"{}\"))) }}\ntest fn named() {{ print(g(json.parse(\"{}\"))) }}\n",
                lists(n).replace("{}", "int"),
                lists(n - 1).replace("{}", "Li"),
                value,
                value
            )
        };
        let path = |n: usize| format!("`x{}` is str \"z\", not int", "[0]".repeat(n));
        let said = |out: &str, test: &str| -> Option<String> {
            let at = out.find(&format!("FAIL main.qwe :: {}\n", test))?;
            Some(out[at..].lines().nth(1).unwrap().trim().to_string())
        };
        let out = tested("depth63", &case(63));
        assert!(said(&out, "lists").unwrap_or_default().ends_with(&path(63)), "{}", out);
        assert!(said(&out, "named").unwrap_or_default().ends_with(&path(63)), "{}", out);
        let out = tested("depth64", &case(64));
        assert!(said(&out, "lists").unwrap_or_default().ends_with(&path(64)), "{}", out);
        assert!(out.contains("  | 1\nok   main.qwe :: named\n"), "{}", out);
        let out = tested("depth65", &case(65));
        assert!(out.contains("  | 1\nok   main.qwe :: lists\n") && out.contains("  | 1\nok   main.qwe :: named\n"), "{}", out);
    }
}

/// Found in the second review: what is known checked is held weakly, so lists it saw are freed as
/// they would be; a parameter's default is checked as a value given is.
mod q1605_second_review {
    use super::*;

    /// `quillo <args>` in `d`, under a deadline: everything it said, and its peak memory as the
    /// system counts it (only a ratio of two is compared, never an amount).
    fn peak(d: &Dir, args: &[&str]) -> (String, i64) {
        use std::os::unix::process::ExitStatusExt;
        let out = d.0.join(format!("out-{}.txt", args[0]));
        let child = Command::new(bin())
            .args(args)
            .current_dir(&d.0)
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&out).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watch = {
            let done = done.clone();
            std::thread::spawn(move || {
                let end = Instant::now() + Duration::from_secs(120);
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    if Instant::now() > end {
                        // SAFETY: a signal to the child this test started, not yet waited for.
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        };
        let mut status = 0;
        // SAFETY: rusage is plain data, written by wait4.
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        let got = loop {
            // SAFETY: waits for this test's own child, with valid pointers.
            let r = unsafe { libc::wait4(pid, &mut status, 0, &mut ru) };
            if r != -1 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                break r;
            }
        };
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = watch.join();
        std::mem::forget(child);
        assert_eq!(got, pid, "{}", std::io::Error::last_os_error());
        assert!(std::process::ExitStatus::from_raw(status).signal().is_none(), "quillo {:?} was stopped by a signal (its deadline or a crash)", args);
        (std::fs::read_to_string(&out).unwrap_or_default(), ru.ru_maxrss as i64)
    }

    /// 16 calls, each with a new list of 200,000 rows: kept by what knows them checked, they all
    /// stayed in memory (91 MB in a plain run, 1.1 GB under `quillo test`). Under `quillo test`
    /// the peak is now within twice a plain run's; a bad row is still refused.
    #[test]
    fn lists_known_checked_are_not_kept_in_memory() {
        let defs = "fn f(xs: list<{ n: int }>) -> int { return len(xs) }
fn many() -> int {
    let s = 0
    for k in 0..16 {
        let xs = range(200000) | map((i) => { n: i + k })
        s = s + f(xs)
    }
    return s
}
";
        let d = Dir::new("memory", &[
            ("run.qwe", &format!("{}print(many())\n", defs)),
            ("test.qwe", &format!("{}test fn t() {{ print(many()) }}\ntest fn bad() {{ print(f(json.parse(`[{{\"n\":\"x\"}}]`))) }}\n", defs)),
        ]);
        let (plain_out, plain) = peak(&d, &["run", "run.qwe"]);
        let (test_out, tested) = peak(&d, &["test", "test.qwe"]);
        assert_eq!(plain_out, "3200000\n");
        assert!(test_out.contains("  | 3200000\nok   test.qwe :: t\n"), "{}", test_out);
        let at = test_out.find("FAIL test.qwe :: bad\n").unwrap_or_else(|| panic!("{}", test_out));
        assert_eq!(test_out[at..].lines().nth(1).unwrap().trim(), "test.qwe:11: argument `xs` of `f` must be list<{ n: int }>, but `xs[0].n` is str \"x\", not int");
        assert!(tested <= 2 * plain, "quillo test's peak {} against a plain run's {}", tested, plain);
    }

    /// A parameter's default is checked as an argument given is, under `quillo test` and on a page
    /// under `--watch`.
    #[test]
    fn a_default_is_checked() {
        let src = "fn dflt(xs: list<int> = json.parse(`[\"d\"]`)) -> int { return len(xs) }
fn fine(xs: list<int> = [1, 2]) -> int { return len(xs) }
route GET /d = `d=${dflt()}`
route GET /f = `f=${fine()}`
test fn t() { print(dflt()) }
test fn ok() { print(fine()) }
";
        let out = tested("default", src);
        fails_with(&out, "t", "main.qwe:5: argument `xs` of `dflt` must be list<int>, but `xs[0]` is str \"d\", not int");
        assert!(out.contains("  | 2\nok   main.qwe :: ok\n"), "{}", out);
        let d = Dir::new("default-watch", &[("main.qwe", src)]);
        let child = Command::new(bin())
            .args(["run", "main.qwe", "--port", "0", "--watch"])
            .current_dir(&d.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut g = support::Guard::new(child);
        let port = support::port_in_stderr(&mut g.0, "main.qwe", Instant::now() + Duration::from_secs(30));
        let bad = support::send(port, "GET", "/d", &[], "");
        let fine = support::send(port, "GET", "/f", &[], "");
        drop(g);
        assert_eq!(bad.status, 500, "{}", bad.body);
        assert!(bad.body.contains("main.qwe:3: argument `xs` of `dflt` must be list<int>, but `xs[0]` is str \"d\", not int"), "{}", bad.body);
        assert_eq!((fine.status, fine.body.as_str()), (200, "f=2"));
    }
}

/// The browser's development bundle (`client::DEV`, set under `--watch`) checks the same shapes and
/// says the same; the production bundle has no such check. In one test: `DEV` is the process's.
mod q1605_browser {
    use super::*;

    fn node_says(it: &quillo::Interp) -> String {
        let js = quillo::client::test_script(it, "__t").unwrap_or_else(|e| panic!("{}", e));
        // A statement's line marks, which the development bundle turns into its source map.
        let js: String = js.split('\u{1}').enumerate().filter(|(i, part)| i % 2 == 0 || !part.chars().all(|c| c.is_ascii_digit())).map(|(_, p)| p).collect();
        let file = support::temp_dir("f108g2-node").join("t.cjs");
        std::fs::write(&file, &js).unwrap();
        let mut c = Command::new("node");
        c.arg(&file);
        let (_, out, err) = waited(c, "node");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
        format!("{}{}", out, err)
    }

    fn script(it: &quillo::Interp) -> String {
        quillo::client::test_script(it, "__t").unwrap_or_else(|e| panic!("{}", e))
    }

    #[test]
    fn the_development_bundle_checks_and_production_does_not() {
        if !support::node_check() {
            support::require("Node 22+");
            eprintln!("this test needs Node 22+");
            return;
        }
        let load = |body: &str| {
            let mut it = quillo::Interp::new(".");
            let src = format!("{}fn __t() {{\n{}\n}}\n", DEFS, body);
            it.load_source(&src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
            it
        };
        let arg = load("    return f(json.parse(`[{\"n\":1},{\"n\":\"x\"}]`))");
        let ret = load("    return h([1])");
        let gone = load("    return nest(json.parse(`{\"a\":{\"b\":[{\"d\":1}]}}`))");
        let fits = load("    return [f([{ n: 1 }]), ll([[1], []]), nest({ a: { b: [] } })]");
        let off = script(&arg);
        assert!(!off.contains("argshape") && !script(&ret).contains("retshape"), "{}", off);
        quillo::client::DEV.store(true, std::sync::atomic::Ordering::Relaxed);
        let (a, r, g, ok) = (node_says(&arg), node_says(&ret), node_says(&gone), node_says(&fits));
        quillo::client::DEV.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(a.contains("argument `x` of `f` must be list<Uu>, but `x[1].n` is str \"x\", not int"), "{}", a);
        assert!(r.contains("`h` must return list<int>, but `[0]` is str \"1\""), "{}", r);
        assert!(g.contains("argument `m` of `nest` must be { a: { b: list<{ c: int }> } }, but `m.a.b[0].c` is missing"), "{}", g);
        assert!(!ok.contains("must be") && !ok.contains("Error"), "{}", ok);
    }
}
