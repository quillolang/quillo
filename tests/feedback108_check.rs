//! FEEDBACK108.md, slice F (branch feedback107-109): `quillo check`'s messages, Q-1622 to Q-1633.
//! Browser code that `run` refuses is found through the program's own helpers and values; a
//! message names the value, the part, the parameter and the fix; a function's arity error shows
//! how it is declared and where. Where `run` says the same thing, it says it the same new way.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use quillo::check::{check_source, check_source_opts, Options, Severity};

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
    let d: Vec<String> = check_source(src, "t.qwe", Path::new(".")).diagnostics.iter().map(|d| format!("{}: {}", d.line, d.message)).collect();
    assert!(d.is_empty(), "expected no diagnostics, got {:#?}\n--- source ---\n{}", d, src);
}

/// The warnings `--strict-null` adds, `line: message`.
fn strict(src: &str) -> Vec<String> {
    let opts = Options { strict_null: true, ..Options::default() };
    check_source_opts(src, "t.qwe", Path::new("."), opts)
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .map(|d| format!("{}: {}", d.line, d.message))
        .collect()
}

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// A folder of files, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = support::temp_dir(&format!("f108f-{}", name));
        for (f, text) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        Dir(d)
    }

    /// `quillo <args>` here, under a deadline: (success, stdout and stderr together).
    fn quillo(&self, args: &[&str]) -> (bool, String) {
        let mut child = Command::new(bin())
            .args(args)
            .current_dir(&self.0)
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
                panic!("quillo {:?} passed its deadline", args);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let out = child.wait_with_output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `quillo run --no-check app.qwe` on `src`: what it says when it stops.
fn run_says(name: &str, src: &str) -> String {
    let d = Dir::new(name, &[("app.qwe", src)]);
    let (ok, out) = d.quillo(&["run", "--no-check", "app.qwe"]);
    assert!(!ok, "expected the run to stop: {}", out);
    out
}

/// A page with component `C` around `body`, after `defs`.
fn page(defs: &str, body: &str) -> String {
    format!("{}\ncomponent C() {{\n  state s = \"\"\n  {}\n}}\nroute GET / = <html><body><C/></body></html>\n", defs, body)
}

mod q1622_browser_code_through_helpers {
    use super::*;

    #[test]
    fn a_helper_that_uses_db() {
        let src = page("fn rows() -> list { return db.query(\"select 1\") }", "<button onclick={() => { s = str(rows()) }}>x</button>");
        exactly(&src, &["1: `db` is not available in the browser, where `rows` runs for <C> (called at t.qwe:4): make `rows` a `server fn`"]);
    }

    #[test]
    fn a_chain_of_helpers_says_each_call() {
        let src = page("fn rd() -> str { return read_file(\"x\") }\nfn mid() -> str { return rd() }", "<button onclick={() => { s = mid() }}>x</button>");
        exactly(&src, &["1: `read_file` is not available in the browser, where `rd` runs for <C> (called at t.qwe:2 by `mid`, which <C> calls at t.qwe:5): make `rd` a `server fn`"]);
    }

    #[test]
    fn a_helper_that_changes_a_server_variable() {
        let src = page("let hits = 0\nfn bump() { hits += 1 }", "<button onclick={() => bump()}>x</button>");
        exactly(&src, &["2: `hits` is a server variable that the program changes, and `bump` runs in the browser for <C> (called at t.qwe:5): make `bump` a `server fn`, or, for one each page has of its own, write `state hits = ...` at the top"]);
    }

    #[test]
    fn three_and_four_functions_are_said_from_the_inside_out() {
        let src = page("fn rd() -> str { return read_file(\"x\") }\nfn mid() -> str { return rd() }\nfn top() -> str { return mid() }", "<button onclick={() => { s = top() }}>x</button>");
        exactly(&src, &["1: `read_file` is not available in the browser, where `rd` runs for <C> (called at t.qwe:2 by `mid`, called at t.qwe:3 by `top`, which <C> calls at t.qwe:6): make `rd` a `server fn`"]);
        let src = page("fn rd() -> str { return read_file(\"x\") }\nfn mid() -> str { return rd() }\nfn top() -> str { return mid() }\nfn up() -> str { return top() }", "<button onclick={() => { s = up() }}>x</button>");
        exactly(&src, &["1: `read_file` is not available in the browser, where `rd` runs for <C> (called at t.qwe:2 by `mid`, called at t.qwe:3 by `top`, called at t.qwe:4 by `up`, which <C> calls at t.qwe:7): make `rd` a `server fn`"]);
    }

    #[test]
    fn a_long_way_shows_its_first_three_and_its_last() {
        let mut defs = vec!["fn f0() -> str { return read_file(\"x\") }".to_string()];
        for i in 1..=600 {
            defs.push(format!("fn f{}() -> str {{ return f{}() }}", i, i - 1));
        }
        let src = page(&defs.join("\n"), "<button onclick={() => { s = f600() }}>x</button>");
        exactly(&src, &["1: `read_file` is not available in the browser, where `f0` runs for <C> (called at t.qwe:2 by `f1`, called at t.qwe:3 by `f2`, called at t.qwe:4 by `f3`, … 596 more, called at t.qwe:601 by `f600`, which <C> calls at t.qwe:604): make `f0` a `server fn`"]);
    }

    /// `quillo check app.qwe` in `d`, under a deadline: whether it passed, and its peak memory as
    /// the system counts it (a ratio of two is compared, never an amount).
    fn check_peak(d: &Dir) -> (bool, i64) {
        use std::os::unix::process::ExitStatusExt;
        let child = Command::new(bin()).args(["check", "app.qwe"]).current_dir(&d.0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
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
        assert_eq!(got, pid, "{}", std::io::Error::last_os_error());
        let st = std::process::ExitStatus::from_raw(status);
        assert!(st.signal().is_none(), "the check was stopped by a signal (its deadline or a crash): {:?}", st);
        (st.success(), ru.ru_maxrss as i64)
    }

    #[test]
    fn a_long_chain_ending_in_an_error_keeps_its_memory() {
        // Each level copied the way below it: 20,000 helpers took 6 GB (found in review), a
        // hundred times 2,000's. The program itself is ten times larger, read and kept as it was
        // by 0.8.23 (about four times the memory here): well under six times.
        let chain = |n: usize| {
            let mut defs = vec!["fn f0() -> str { return read_file(\"x\") }".to_string()];
            for i in 1..=n {
                defs.push(format!("fn f{}() -> str {{ return f{}() }}", i, i - 1));
            }
            Dir::new(&format!("q1622-way{}", n), &[("app.qwe", &page(&defs.join("\n"), &format!("<button onclick={{() => {{ s = f{}() }}}}>x</button>", n)))])
        };
        let (ok_small, small) = check_peak(&chain(2000));
        let (ok_big, big) = check_peak(&chain(20000));
        assert!(!ok_small && !ok_big, "both have the error");
        assert!(big < small * 6, "peak memory {} for 20,000 helpers against {} for 2,000", big, small);
    }

    #[test]
    fn a_long_chain_of_values_does_not_stop_the_check() {
        // 30,000 `let`s, each the one before: the walk grows its stack (found in review).
        let mut defs = vec!["let a0 = env(\"SECRET\")".to_string()];
        for i in 1..=30000 {
            defs.push(format!("let a{} = a{}", i, i - 1));
        }
        let d = Dir::new("q1622-deep", &[("app.qwe", &page(&defs.join("\n"), "<button onclick={() => print(a30000)}>x</button>"))]);
        let (ok, out) = d.quillo(&["check", "app.qwe"]);
        assert!(!ok && out.contains("app.qwe:30004: error: `a30000` is made by `env(\"SECRET\")` on the server (app.qwe:1), and <C> runs in the browser, where it would be sent to every visitor: pass what the page needs as a prop or read it with a `server fn`"), "{}", &out[..out.len().min(400)]);
    }

    #[test]
    fn the_line_of_an_assignment() {
        let src = page("let hits = 0\nfn bump() {\n  let a = 1\n  print(a)\n\n\n  hits = 5\n}", "<button onclick={() => bump()}>x</button>");
        let got = errors(&src);
        assert!(got.len() == 1 && got[0].starts_with("7: `hits` is a server variable"), "{:?}", got);
    }

    #[test]
    fn env_and_uncalled_browser_functions() {
        let src = page("fn k() -> str { return env(\"KEY\") ?? \"\" }", "<button onclick={() => { s = k() }}>x</button>");
        exactly(&src, &["1: `env` is not available in the browser (except `env(\"PUBLIC_…\")` written out), where `k` runs for <C> (called at t.qwe:4): make `k` a `server fn`"]);
        for f in ["js", "js_new", "live"] {
            let src = page(&format!("fn h() -> int {{\n  let f = {}\n  print(f)\n  return 1\n}}", f), "<button onclick={() => { s = str(h()) }}>x</button>");
            exactly(&src, &[&format!("2: `{}` can only be called, with the name of what it calls written out, and `h` runs in the browser for <C> (called at t.qwe:8): make `h` a `server fn`", f)]);
        }
    }

    #[test]
    fn a_server_fn_in_a_component_has_its_own_error_only() {
        let src = "fn rows() -> list { return db.query(\"select 1\") }\ncomponent C() {\n  state s = \"\"\n  server fn load() -> list { return rows() }\n  <button onclick={() => { s = str(len(load())) }}>{s}</button>\n}\nroute GET / = <html><body><C/></body></html>\n";
        exactly(src, &["4: `server fn` and `component` must be declared at the top level"]);
    }

    #[test]
    fn a_helper_that_replies() {
        let src = page("fn r() { reply 404 }", "<button onclick={() => r()}>x</button>");
        exactly(&src, &["1: `reply` answers a request, and `r` runs in the browser for <C> (called at t.qwe:4): make `r` a `server fn`, or return a value and let <C> show it"]);
    }

    #[test]
    fn a_helper_declared_with_db() {
        let src = page("fn w() with db { return 1 }", "<button onclick={() => w()}>x</button>");
        exactly(&src, &["1: `w` declares `with db`, which the browser cannot do, and it runs there for <C> (called at t.qwe:4): make it a `server fn`"]);
    }

    #[test]
    fn a_value_made_on_the_server_read_in_a_handler() {
        // What makes it the server's, and where (FEEDBACK108.md, Q-1691; branch feedback107-109).
        for (def, name, made) in [("let build_id = uuid()", "build_id", "uuid()"), ("let conn = db.open(\":memory:\")", "conn", "db.open(\":memory:\")"), ("let key = env(\"SECRET\")", "key", "env(\"SECRET\")")] {
            let src = page(def, &format!("<button onclick={{() => print({})}}>x</button>", name));
            exactly(&src, &[&format!("4: `{}` is made by `{}` on the server (t.qwe:1), and <C> runs in the browser, where it would be sent to every visitor: pass what the page needs as a prop or read it with a `server fn`", name, made)]);
        }
    }

    #[test]
    fn a_value_made_through_other_values_and_functions() {
        // What makes it the server's, and where (FEEDBACK108.md, Q-1691; branch feedback107-109).
        let msg = |n: &str, made: &str, at: u32| format!("5: `{}` is made by `{}` on the server (t.qwe:{}), and <C> runs in the browser, where it would be sent to every visitor: pass what the page needs as a prop or read it with a `server fn`", n, made, at);
        let src = page("let base = env(\"API\")\nlet url = base + \"/x\"", "<button onclick={() => print(url)}>x</button>");
        exactly(&src, &[&msg("url", "env(\"API\")", 1)]);
        let src = page("fn cfg() -> str { return read_file(\"c\") }\nlet conf = cfg()", "<button onclick={() => print(conf)}>x</button>");
        exactly(&src, &[&msg("conf", "cfg()", 2)]);
        // Made of plain values, or of a public variable: sent as it is.
        clean(&page("let base = \"/api\"\nlet url = base + \"/x\"", "<button onclick={() => print(url)}>x</button>"));
        clean(&page("let key = env(\"PUBLIC_KEY\")\nlet k2 = key", "<button onclick={() => print(k2)}>x</button>"));
    }

    #[test]
    fn a_map_of_functions_that_sleep() {
        let src = page("let rules = { a: () => sleep(1) }", "<button onclick={() => rules.a()}>x</button>");
        exactly(&src, &["1: `sleep` is not available in the browser, where `rules`'s functions run for <C> (called at t.qwe:4): call them from a `server fn`"]);
    }

    #[test]
    fn said_once_for_many_calls() {
        let src = page("fn rows() -> list { return db.query(\"select 1\") }", "<p>{len(rows())}<button onclick={() => { s = str(rows()) }}>x</button></p>");
        assert_eq!(errors(&src).len(), 1, "{:?}", errors(&src));
    }

    #[test]
    fn check_says_what_build_refuses() {
        let src = page("fn rows() -> list { return db.query(\"select 1\") }", "<button onclick={() => { s = str(rows()) }}>x</button>");
        let d = Dir::new("q1622-build", &[("app.qwe", &src)]);
        let (ok, out) = d.quillo(&["check", "app.qwe"]);
        assert!(!ok && out.contains("app.qwe:1: error: `db` is not available in the browser, where `rows` runs for <C>"), "{}", out);
        let (ok, out) = d.quillo(&["build", "app.qwe"]);
        assert!(!ok && out.contains("`db` is not available in the browser"), "{}", out);
    }

    #[test]
    fn what_the_browser_can_do_stays_clean() {
        // Browser builtins, a server fn (called over the network), a public variable, a constant,
        // a style read on the server, a helper only routes use, and a local named like a module.
        clean(&page("fn fmt(n: int) -> str { return format_number(n) + upper(\"x\") }", "<button onclick={() => { s = fmt(1) }}>x</button>"));
        clean(&page("server fn rows() -> list { return db.query(\"select 1\") }", "<button onclick={() => { s = str(rows()) }}>x</button>"));
        clean(&page("fn k() -> str { return env(\"PUBLIC_KEY\") ?? \"\" }", "<button onclick={() => { s = k() }}>x</button>"));
        clean(&page("let names = [\"a\", \"b\"]\nlet shout = { up: (x) => upper(x) }", "<button onclick={() => { s = shout.up(names[0]) }}>x</button>"));
        clean("let card_css = read_file(\"card.css\")\ncomponent Card(title: str) {\n  style card_css\n  <div class=\"card\">{title}</div>\n}\nroute GET / = <html><body><Card title=\"x\"/></body></html>\n");
        clean("fn rows() -> list { return db.query(\"select 1\") }\nroute GET / = str(rows())\n");
        clean(&page("fn f() -> int {\n  let db = { n: 1 }\n  return db.n\n}", "<button onclick={() => { s = str(f()) }}>x</button>"));
    }

    #[test]
    fn a_helper_calling_itself() {
        let src = page("fn walk(n: int) -> int { return n > 0 ? walk(n - 1) : len(read_file(\"x\")) }", "<button onclick={() => { s = str(walk(3)) }}>x</button>");
        exactly(&src, &["1: `read_file` is not available in the browser, where `walk` runs for <C> (called at t.qwe:4): make `walk` a `server fn`"]);
        clean(&page("fn walk(n: int) -> int { return n > 0 ? walk(n - 1) : 0 }", "<button onclick={() => { s = str(walk(3)) }}>x</button>"));
    }
}

mod q1623_one_error_for_a_missing_field {
    use super::*;

    #[test]
    fn no_second_error_about_null() {
        exactly("type User = { name: str, email: str }\nfn g(u: User) -> str = u.nmae\n", &["2: `u` (a User) has no field `nmae` (did you mean `name`?)"]);
    }

    #[test]
    fn the_right_field_still_types() {
        exactly("type User = { name: str }\nfn g(u: User) -> int = u.name\n", &["2: `g` must return int, but this returns str"]);
    }
}

mod q1624_which_map {
    use super::*;

    #[test]
    fn a_path_and_a_call() {
        exactly("let w = { a: { b: 1 } }\nprint(w.a.c)\n", &["2: `w.a` has no field `c` (did you mean `b`?)"]);
        exactly("type User = { name: str, email: str }\nfn k() -> User = { name: \"a\", email: \"b\" }\nprint(k().emial)\n", &["3: a User (from `k()`) has no field `emial` (did you mean `email`?)"]);
    }

    #[test]
    fn the_type_named_is_the_one_declared() {
        // Two types with the same fields: the one the parameter says, and none for a shape written
        // in place (found in review).
        let src = "type Order = { id: int }\ntype Item = { id: int }\nfn g(u: Order) -> int = u.idd\nfn h(m: { id: int }) -> int = m.idd\nfn k() -> Item = { id: 1 }\nprint(k().idd)\n";
        exactly(src, &[
            "3: `u` (an Order) has no field `idd` (did you mean `id`?)",
            "4: `m` has no field `idd` (did you mean `id`?)",
            "6: an Item (from `k()`) has no field `idd` (did you mean `id`?)",
        ]);
        exactly("type Item = { id: int }\nlet x = { id: 1 }\nprint(x.idd)\n", &["3: `x` has no field `idd` (did you mean `id`?)"]);
    }

    #[test]
    fn an_item_and_a_long_value() {
        exactly("let xs = [{ a: 1 }]\nprint(xs[0].b)\n", &["2: `xs[0]` has no field `b` (did you mean `a`?)"]);
        exactly("type Item = { id: int }\nfn k(a: int, b: int, c: int, d: int, e: int, f: int, g: int, h: int, i: int) -> Item = { id: 1 }\nprint(k(100000, 200000, 300000, 400000, 500000, 600000, 700000, 800000, 900000).nope)\n", &["3: this Item has no field `nope` (it has id)"]);
    }
}

mod q1625_where_a_return_path_ends {
    use super::*;

    #[test]
    fn if_without_else_an_if_that_returns_and_a_for() {
        let src = "fn f(x: int) -> str = if x > 1 { \"a\" }\nfn g(x: int) -> str {\n  if x > 1 { return \"a\" }\n}\nfn h(x: int) -> str {\n  for i in range(0, x) { return \"a\" }\n}\n";
        exactly(src, &[
            "1: `f` must return str, but this `if` has no `else`, so it gives null when `x > 1` is false: add `else { … }`",
            "3: `g` must return str, but it can reach its end after the `if` on line 3 and give null: add a `return` after it",
            "6: `h` must return str, but it ends with a `for`, whose value is a list: add a `return` after the loop",
        ]);
    }

    #[test]
    fn a_while_and_a_long_test() {
        exactly("fn w(x: int) -> int {\n  while x > 1 { return 1 }\n}\n", &["2: `w` must return int, but it ends with a `while`, whose value is null: add a `return` after the loop"]);
        exactly("fn f(x: int) -> int = if x > 1 && x < 5 { 1 }\n", &["1: `f` must return int, but this `if` has no `else`, so it gives null when its test is false: add `else { … }`"]);
    }

    #[test]
    fn the_forms_that_return_stay_clean() {
        clean("fn f(x: int) -> str = if x > 1 { \"a\" } else { \"b\" }\n");
        clean("fn f(x: int) -> str? = if x > 1 { \"a\" }\n");
        clean("fn g(x: int) -> str {\n  if x > 1 { return \"a\" }\n  return \"b\"\n}\n");
        clean("fn h(x: int) -> list = for i in range(0, x) { i }\n");
    }
}

mod q1626_a_type_name_as_a_module {
    use super::*;

    #[test]
    fn str_int_and_list() {
        exactly("print(str.upper(\"a\"))\nprint(int.parse(\"5\"))\nprint(list.len([1]))\n", &[
            "1: `str` is a function, not a module: `upper(\"a\")` or `\"a\".upper()`",
            "2: `int` is a function, not a module: `int(\"5\")` reads a number from text",
            "3: `list` is a type, not a value: `len([1])`",
        ]);
    }

    #[test]
    fn run_says_the_same() {
        assert!(run_says("q1626-str", "print(str.upper(\"a\"))\n").contains("app.qwe:1: `str` is a function, not a module: `upper(\"a\")` or `\"a\".upper()`"));
        assert!(run_says("q1626-int", "print(int.parse(\"5\"))\n").contains("app.qwe:1: `int` is a function, not a module: `int(\"5\")` reads a number from text"));
        assert!(run_says("q1626-list", "print(list.len([1]))\n").contains("app.qwe:1: `list` is a type, not a value: `len([1])`"));
    }

    #[test]
    fn a_variable_of_that_name_and_a_method_stay() {
        clean("fn f() -> str {\n  let str = { upper: (x) => x }\n  return str.upper(\"a\")\n}\n");
        clean("print(\"a\".upper())\nprint(int(\"5\"))\n");
    }
}

mod q1627_pipe_into_a_value {
    use super::*;

    #[test]
    fn bits_and_or() {
        exactly("let x = 5 | 3\n", &["1: `|` passes a value into a function, `x | f`, and `3` is an int: for bits, `bit.or(5, 3)`; for or, `||`"]);
        exactly("let x = true | false\n", &["1: `|` passes a value into a function, `x | f`, and `false` is a bool: for or, `||`"]);
    }

    #[test]
    fn other_values_are_named_by_their_text() {
        exactly("print(1 | \"x\")\n", &["1: `|` passes a value into a function, `x | f`, and `\"x\"` is a str"]);
        exactly("print([1] | (1 + 2 * 3))\n", &["1: `|` passes a value into a function, `x | f`, and this is an int"]);
    }

    #[test]
    fn a_function_on_the_right_stays() {
        clean("let xs = [1] | len\nfn f(x: int) -> int = x\nlet y = 5 | f\n");
    }
}

mod q1628_a_piped_lambda_is_checked {
    use super::*;

    #[test]
    fn filter_sort_by_and_reduce() {
        exactly("let xs = [1, 2]\nprint(xs | filter((x, i) => x > 1))\nprint(xs | sort_by((p, q) => p - q))\nprint(xs | reduce(0, (x) => x))\n", &[
            "2: `filter` passes its function one item, but this one takes 2: for the index, `for [i, x] in enumerate(xs) => ...`, which gives a list too",
            "3: `sort_by` gives its function one item, not two to compare: say what to sort by, `sort_by((x) => x.n)`",
            "4: `reduce` passes the total so far and an item: `reduce(0, (total, x) => total + x)`",
        ]);
    }

    #[test]
    fn the_call_and_method_forms_say_it_their_way() {
        exactly("let xs = [1]\nprint(sort_by(xs, (p, q) => p - q))\nprint(xs.sort_by((p, q) => p - q))\n", &[
            "2: `sort_by` gives its function one item, not two to compare: say what to sort by, `sort_by(xs, (x) => x.n)`",
            "3: `sort_by` gives its function one item, not two to compare: say what to sort by, `xs.sort_by((x) => x.n)`",
        ]);
    }

    #[test]
    fn one_parameter_stays() {
        clean("let xs = [1, 2]\nprint(xs | filter((x) => x > 1) | sort_by((x) => x) | map((x) => x + 1))\n");
    }
}

mod q1629_arguments_counted_as_written {
    use super::*;

    #[test]
    fn named_parameters_and_the_value_before_the_dot() {
        exactly("let xs = [\"a\"]\nlet n = 5\nprint(\"a,b\".split(5))\nprint(xs | map(5))\nprint(n.split(\",\"))\nprint(xs | join(1, 2))\n", &[
            "3: `split`'s `sep` must be str, got int",
            "4: `map`'s `f` must be a function, got int: `map((x) => …)`",
            "5: `split` works on text, but `n` is int: `str(n).split(\",\")`",
            "6: `join` takes 1 argument after the piped list, got 2: xs | join(sep)",
            "6: `join`'s `sep` must be str, got int",
        ]);
    }

    #[test]
    fn the_plain_call_names_them_too() {
        exactly("print(upper(1))\nprint(map([1], 2))\n", &[
            "1: `upper`'s `s` must be str, got int",
            "2: `map`'s `f` must be a function, got int: `map(xs, (x) => …)`",
        ]);
    }

    #[test]
    fn right_calls_stay() {
        clean("let xs = [\"a\"]\nprint(\"a,b\".split(\",\"))\nprint(xs | join(\",\"))\nprint(xs | map((x) => x))\n");
    }
}

mod q1630_which_part_of_a_pattern {
    use super::*;

    #[test]
    fn check_names_the_part() {
        exactly("let [a, b] = { x: 1 }\nlet { x } = [1, 2]\nlet [c, d] = [1]\n", &[
            "1: `let [a, b]` takes a list, but the value is a map: `let { x } = …` takes its fields",
            "2: `let { x }` takes a map, but the value is a list: `let [a, b] = …` takes its items",
            "3: `let [c, d]` does not match [1]: the list has 1 item, and the pattern takes 2",
        ]);
    }

    #[test]
    fn run_names_the_part() {
        assert!(run_says("q1630-rec", "let { a, b } = { a: 1 }\n").contains("app.qwe:1: `let { a, b }` does not match { a: 1 }: `b` is missing"));
        assert!(run_says("q1630-list", "let [a, b] = [1]\n").contains("app.qwe:1: `let [a, b]` does not match [1]: the list has 1 item, and the pattern takes 2"));
        assert!(run_says("q1630-for", "for [a, b] in [[1]] { print(a) }\n").contains("app.qwe:1: `for [a, b]` does not match item 0, [1]: the list has 1 item, and the pattern takes 2"));
        assert!(run_says("q1630-for2", "for [a, b] in [[1, 2], [3, 4], 5] { print(a) }\n").contains("`for [a, b]` does not match item 2, 5: it takes a list, but the value is an int"));
    }

    #[test]
    fn the_browser_says_the_same() {
        if !support::node_check() {
            return;
        }
        for (body, want) in [
            ("let { a, b } = { a: 1 }\na", "ERROR: `let { a, b }` does not match { a: 1 }: `b` is missing"),
            ("let xs = [[1, 2], [3]]\nlet out = []\nfor [a, b] in xs { out = out + [a] }\nout", "ERROR: `for [a, b]` does not match item 1, [3]: the list has 1 item, and the pattern takes 2"),
            ("let [a, ..r] = []\na", "ERROR: `let [a, ..r]` does not match []: the list has 0 items, and the pattern takes at least 1"),
        ] {
            let src = format!("fn __t() {{\n{}\n}}\n", body);
            let mut it = quillo::Interp::new(".");
            it.load_source(&src, "case.qwe").unwrap();
            let server = match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
                Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
                Ok(v) => panic!("expected an error: {}", v.repr()),
                Err(_) => panic!("expected an error value"),
            };
            let js = quillo::client::test_script(&it, "__t").unwrap();
            let out = support::node(&js).expect("node");
            let browser = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert_eq!(server, want, "server");
            assert_eq!(browser, want, "browser");
        }
    }

    #[test]
    fn matching_patterns_stay() {
        clean("let [a, b] = [1, 2]\nlet { x } = { x: 1 }\nfor [i, v] in enumerate([\"é\"]) { print(i, v, a, b, x) }\n");
    }
}

mod q1631_strict_null_names_the_operand {
    use super::*;

    #[test]
    fn the_operand_the_operator_and_the_fix() {
        assert_eq!(strict("fn l(m: { a: int? }) -> int = m.a * 2\n"), ["1: `m.a` may be null here (it is int?), and `*` does not take null: `(m.a ?? 0) * 2`, or test `m.a != null` first"]);
        assert_eq!(strict("fn r(n: int?) -> int = 1 + n\n"), ["1: `n` may be null here (it is int?), and `+` does not take null: `1 + (n ?? 0)`, or test `n != null` first"]);
    }

    #[test]
    fn a_long_operand() {
        assert_eq!(strict("fn f(m: { a: int? }, b: int, c: int) -> int = (m.a) - (b + c * 2)\n"), ["1: `m.a` may be null here (it is int?), and `-` does not take null: test `m.a != null` first"]);
    }
}

mod q1632_operators_indexes_and_loops {
    use super::*;

    #[test]
    fn name_the_operand_and_the_fix() {
        exactly("let x = 5\nfor i in x { print(i) }\nlet xs = [1]\nprint(xs + 1)\nprint(xs[\"k\"])\n", &[
            "2: cannot loop over `x`, an int: `for i in range(0, x)`",
            "4: cannot add list and int: `xs + [1]` adds an item",
            "5: cannot index list with str: a list takes a place, `xs[0]`; a map takes a key",
        ]);
        exactly("fn f() {\n  let ys = [1]\n  ys += 1\n  return ys\n}\n", &["3: cannot add list and int: `ys += [1]` adds an item"]);
    }
}

mod q1633_a_functions_arity_shows_it {
    use super::*;

    #[test]
    fn same_file() {
        exactly("fn two(a: int, b: int) -> int = a + b\nprint(two(1))\nprint(two(1, 2, 3))\n", &[
            "2: missing argument `b` in call to `two`: two(a: int, b: int), t.qwe:1",
            "3: `two` takes 2 arguments, got 3: two(a: int, b: int), t.qwe:1",
        ]);
    }

    #[test]
    fn a_used_file_is_named_by_check_and_run() {
        let d = Dir::new("q1633", &[("lib/m.qwe", "// m\n\nfn two(a: int, b: int = 2, c: str) -> int = a + b\n"), ("main.qwe", "import lib/m.qwe use two\nprint(two(1, 2, \"x\", 4))\n")]);
        let (ok, out) = d.quillo(&["check", "main.qwe"]);
        assert!(!ok && out.contains("main.qwe:2: error: `two` takes 3 arguments, got 4: two(a: int, b: int = 2, c: str), lib/m.qwe:3"), "{}", out);
        let (ok, out) = d.quillo(&["run", "--no-check", "main.qwe"]);
        assert!(!ok && out.contains("main.qwe:2: `two` takes 3 arguments, got 4: two(a: int, b: int = 2, c: str), lib/m.qwe:3"), "{}", out);
        assert!(!out.contains(&*d.0.to_string_lossy()), "no absolute path: {}", out);
    }

    #[test]
    fn run_says_a_missing_argument_the_same_way() {
        assert!(run_says("q1633-run", "fn two(a: int, b: int) -> int = a + b\nprint(two(1))\n").contains("app.qwe:2: missing argument `b` in call to `two`: two(a: int, b: int), app.qwe:1"));
    }
}
