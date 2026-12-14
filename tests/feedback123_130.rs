//! FEEDBACK123 to FEEDBACK130's fixes (branch feedback123-130), each by its issue.

mod support;

use quillo::check::{check_file_opts, check_source, Diagnostic, Severity};
use std::path::{Path, PathBuf};
use support::temp_dir;

fn shown(d: &Diagnostic) -> String {
    let sev = match d.severity {
        Severity::Error => "",
        Severity::Warning => " warning:",
        Severity::Hint => " hint:",
    };
    format!("{}{} {}", d.line, sev, d.message)
}

fn diags(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new(".")).diagnostics.iter().map(shown).collect()
}

fn says(src: &str, want: &[&str]) {
    assert_eq!(diags(src), want, "\n--- source ---\n{}", src);
}

fn clean(src: &str) {
    says(src, &[]);
}

/// A folder of files for one test.
struct App(PathBuf);

impl App {
    fn new(name: &str, files: &[(&str, &str)]) -> App {
        let d = temp_dir(&format!("f123-130-{}", name));
        for (f, text) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        App(d.canonicalize().unwrap())
    }

    /// Each diagnostic with its file's name and its line.
    fn check(&self) -> Vec<String> {
        let dir = format!("{}/", self.0.display());
        check_file_opts(&self.0.join("main.qwe"), Default::default(), Default::default())
            .diagnostics
            .iter()
            .map(|d| format!("{}:{}", d.file.strip_prefix(&dir).unwrap_or(&d.file), shown(d)).replace(&dir, ""))
            .collect()
    }
}

// ---- FEEDBACK124, Q-2010: a plain fn that reaches `js(...)`, called on the server ------------

const JS_TAIL: &str = "runs on the server: call it in a component's event handler or @mount";

#[test]
fn q2010_a_route_that_calls_a_plain_fn_reaching_js_is_told_at_the_call() {
    // The report's program: `quillo check` said ok, and every request answered 500.
    says(
        "fn lang() {\n    return js(navigator.language)\n}\n\nroute GET / = `lang: ${lang()}`",
        &[&format!("5 `lang` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // `js_new`, and a call by a pipe.
    says(
        "fn made() {\n    return js_new(\"Date\")\n}\nroute GET / = `${1 | str} ${made()}`",
        &[&format!("4 `made` calls the browser's JavaScript (`js_new` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    says(
        "fn shout(t) {\n    return js(\"alert\", t)\n}\nroute GET / {\n    return \"x\" | shout\n}",
        &[&format!("5 `shout` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
}

#[test]
fn q2010_the_way_through_other_functions_is_named() {
    // One between, two between, and a way too long to name whole.
    says(
        "fn a() {\n    return b()\n}\nfn b() {\n    return js(\"f\")\n}\nroute GET / = a()",
        &[&format!("7 `a` calls the browser's JavaScript through `b` (`js` at t.qwe:5), and a route {}", JS_TAIL)],
    );
    says(
        "fn a() {\n    return b()\n}\nfn b() {\n    return c()\n}\nfn c() {\n    return js(\"f\")\n}\nroute GET / = a()",
        &[&format!("10 `a` calls the browser's JavaScript through `b` and `c` (`js` at t.qwe:8), and a route {}", JS_TAIL)],
    );
    let mut long = String::new();
    for i in 0..7 {
        long += &format!("fn f{}() {{\n    return f{}()\n}}\n", i, i + 1);
    }
    long += "fn f7() {\n    return js(\"f\")\n}\nroute GET / = f0()";
    says(&long, &[&format!("25 `f0` calls the browser's JavaScript through `f1`, `f2`, 4 more and `f7` (`js` at t.qwe:23), and a route {}", JS_TAIL)]);
    // Exactly four on the way are all named; five are not.
    let chain = |n: usize| {
        let mut s = String::new();
        for i in 0..n {
            s += &format!("fn f{}() {{\n    return f{}()\n}}\n", i, i + 1);
        }
        s + &format!("fn f{}() {{\n    return js(\"f\")\n}}\nroute GET / = f0()", n)
    };
    assert!(diags(&chain(4))[0].contains("through `f1`, `f2`, `f3` and `f4` ("), "{:?}", diags(&chain(4)));
    assert!(diags(&chain(5))[0].contains("through `f1`, `f2`, 2 more and `f5` ("), "{:?}", diags(&chain(5)));
    // The shortest way is the one named, whichever is written first.
    says(
        "fn a() {\n    let x = far()\n    return near()\n}\nfn far() {\n    return near()\n}\nfn near() {\n    return js(\"f\")\n}\nroute GET / = a()",
        &["2 warning: unused variable `x` (name it `_x` if that is intended)", &format!("11 `a` calls the browser's JavaScript through `near` (`js` at t.qwe:9), and a route {}", JS_TAIL)],
    );
}

#[test]
fn q2010_each_place_that_runs_on_the_server_is_named() {
    let lang = "fn lang() {\n    return js(navigator.language)\n}\n";
    says(&format!("{}server fn s() {{\n    return lang()\n}}", lang), &[&format!("5 `lang` calls the browser's JavaScript (`js` at t.qwe:2), and a `server fn` {}", JS_TAIL)]);
    says(&format!("{}let top = lang()\nprint(top)", lang), &[&format!("4 `lang` calls the browser's JavaScript (`js` at t.qwe:2), and the top level {}", JS_TAIL)]);
    // Every call on the server is told, each at its own line.
    says(
        &format!("{}route GET /a = lang()\nroute GET /b = lang()", lang),
        &[
            &format!("4 `lang` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL),
            &format!("5 `lang` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL),
        ],
    );
}

#[test]
fn q2010_functions_that_call_each_other_end() {
    // Two that call each other, one of them reaching `js`: both are told, and the walk ends.
    let src = "fn ping(n) {\n    if n > 0 {\n        return pong(n - 1)\n    }\n    return 0\n}\nfn pong(n) {\n    js(\"console.log\", n)\n    return ping(n)\n}\nroute GET /a = ping(2)\nroute GET /b = pong(2)";
    says(
        src,
        &[
            &format!("11 `ping` calls the browser's JavaScript through `pong` (`js` at t.qwe:8), and a route {}", JS_TAIL),
            &format!("12 `pong` calls the browser's JavaScript (`js` at t.qwe:8), and a route {}", JS_TAIL),
        ],
    );
    // Asked the other way round first, the answers are the same (what one walk learns is right
    // for the next).
    let src = "fn ping(n) {\n    if n > 0 {\n        return pong(n - 1)\n    }\n    return 0\n}\nfn pong(n) {\n    js(\"console.log\", n)\n    return ping(n)\n}\nroute GET /b = pong(2)\nroute GET /a = ping(2)";
    says(
        src,
        &[
            &format!("11 `pong` calls the browser's JavaScript (`js` at t.qwe:8), and a route {}", JS_TAIL),
            &format!("12 `ping` calls the browser's JavaScript through `pong` (`js` at t.qwe:8), and a route {}", JS_TAIL),
        ],
    );
    // Two that call each other and reach none, and one that calls itself: nothing.
    clean("fn even(n) {\n    return n == 0 || odd(n - 1)\n}\nfn odd(n) {\n    return n != 0 && even(n - 1)\n}\nfn down(n) {\n    return n > 0 ? down(n - 1) : 0\n}\nroute GET / = `${even(4)} ${down(3)}`");
    // A ring that reaches none, then a function outside it that does and calls into the ring:
    // the ring stays clean.
    says(
        "fn a() {\n    return b()\n}\nfn b() {\n    return a()\n}\nfn c() {\n    let r = a()\n    return js(\"f\", r)\n}\nroute GET /ring = a()\nroute GET /c = c()",
        &[&format!("12 `c` calls the browser's JavaScript (`js` at t.qwe:9), and a route {}", JS_TAIL)],
    );
}

#[test]
fn q2010_what_may_run_in_the_browser_is_not_told() {
    // The same function from a component's handler and its mount: fine. From a route: told there.
    let src = "fn lang() {\n    return js(navigator.language)\n}\ncomponent C() {\n    state l = \"\"\n    <button @mount={(el) => { l = lang() }} onclick={() => { l = lang() }}>{l}</button>\n}\nroute GET / = <html><body><C/></body></html>";
    clean(src);
    says(
        &format!("{}\nroute GET /l = lang()", src),
        &[&format!("9 `lang` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // Never called: nothing. Passed as a value, not called: nothing (it runs where it is called).
    clean("fn lang() {\n    return js(navigator.language)\n}\nroute GET / = \"x\"");
    clean("fn lang() {\n    return js(navigator.language)\n}\nfn keep(f) {\n    return 1\n}\nroute GET / = `${keep(lang)}`");
    // A function that only returns a handler does not call `js` itself.
    clean("fn closer() {\n    return () => js(\"close\")\n}\nlet c = closer()\ncomponent C() {\n    <button onclick={c}>x</button>\n}\nroute GET / = <html><body><C/></body></html>");
    // Markup a plain fn makes: its handlers and what it gives a component run in the browser.
    clean("component Btn(go) {\n    <button onclick={go}>x</button>\n}\nfn bar() {\n    return <div><Btn go={() => js(\"alert\", 1)}/></div>\n}\ncomponent Page() {\n    <main>{bar()}</main>\n}\nroute GET / = <html><body><Page/></body></html>");
    // A parameter and a local of the name are the function's own, not the program's function.
    clean("fn lang() {\n    return js(navigator.language)\n}\nfn other(lang) {\n    return lang(1)\n}\nfn local() {\n    let lang = (x) => x + 1\n    return lang(1)\n}\nroute GET / = `${other((x) => x)} ${local()}`");
    // A `server fn` or a component a plain fn calls is not read through: each is checked itself.
    clean("fn show() {\n    return <C/>\n}\ncomponent C() {\n    state l = \"\"\n    <p @mount={(el) => { l = js(navigator.language) }}>{l}</p>\n}\nroute GET / = <html><body>{show()}</body></html>");
}

#[test]
fn q2010_a_lambda_a_call_is_given_runs_as_the_call_does() {
    // `map`'s function runs on the server with the route.
    says(
        "fn each_one(xs) {\n    return map(xs, (x) => js(\"f\", x))\n}\nroute GET / = `${each_one([1])}`",
        &[&format!("4 `each_one` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // Through a function called inside such a lambda too.
    says(
        "fn one(x) {\n    return js(\"f\", x)\n}\nfn each_one(xs) {\n    return xs | map((x) => one(x))\n}\nroute GET / = `${each_one([1])}`",
        &[&format!("7 `each_one` calls the browser's JavaScript through `one` (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // The lambda's own parameter is not the program's function of that name.
    clean("fn one(x) {\n    return js(\"f\", x)\n}\nfn each_one(xs) {\n    return map(xs, (one) => one + 1)\n}\nroute GET / = `${each_one([1])}`");
}

#[test]
fn q2010_the_js_in_another_file_is_named_with_its_file() {
    let app = App::new(
        "q2010-files",
        &[
            ("main.qwe", "import lib/page.qwe use title\n\nroute GET / = `t: ${title()}`\n"),
            ("lib/page.qwe", "fn title() {\n    return inner()\n}\n\nfn inner() {\n    return js(document.title)\n}\n"),
        ],
    );
    assert_eq!(
        app.check(),
        [format!("main.qwe:3 `title` calls the browser's JavaScript through `inner` (`js` at lib/page.qwe:6), and a route {}", JS_TAIL)]
    );
}

#[test]
fn q2010_a_long_chain_is_read_once_and_costs_no_stack() {
    // 20,000 functions, each calling the next, the last one `js`: no stack overflow (the walk is
    // not recursive), and the way is named by its ends.
    let n = 20_000;
    let mut src = String::with_capacity(n * 40);
    for i in 0..n {
        src += &format!("fn f{}() {{\n    return f{}()\n}}\n", i, i + 1);
    }
    src += &format!("fn f{}() {{\n    return js(\"f\")\n}}\nroute GET /a = f0()\nroute GET /b = f1()\nroute GET /c = f{}()", n, n);
    let d = diags(&src);
    assert_eq!(d.len(), 3, "{:?}", &d[..d.len().min(4)]);
    assert!(d[0].contains(&format!("`f0` calls the browser's JavaScript through `f1`, `f2`, {} more and `f{}` (`js` at t.qwe:{})", n - 3, n, 3 * n + 2)), "{}", d[0]);
    assert!(d[1].contains(&format!("`f1` calls the browser's JavaScript through `f2`, `f3`, {} more and `f{}` (", n - 4, n)), "{}", d[1]);
    assert!(d[2].contains(&format!("`f{}` calls the browser's JavaScript (`js` at t.qwe:", n)), "{}", d[2]);
    // The same chain reaching nothing: clean.
    let mut src = String::with_capacity(n * 40);
    for i in 0..n {
        src += &format!("fn f{}() {{\n    return f{}()\n}}\n", i, i + 1);
    }
    src += &format!("fn f{}() {{\n    return 1\n}}\nroute GET /a = `${{f0()}}`", n);
    assert_eq!(diags(&src), Vec::<String>::new());
}

#[test]
fn q2010_edges_of_what_runs_now() {
    let lang = "fn lang() {\n    return js(navigator.language)\n}\n";
    // A tick at the top level calls it on the server: told, as a tick.
    says(
        &format!("{}every(1000, () => {{\n    print(lang())\n}})\nroute GET / = \"x\"", lang),
        &[&format!("5 `lang` calls the browser's JavaScript (`js` at t.qwe:2), and a tick {}", JS_TAIL)],
    );
    // A lambda a route only keeps is read as the route is, as its own `js` is.
    says(
        &format!("{}route GET / {{\n    let _f = () => lang()\n    return \"x\"\n}}", lang),
        &[&format!("5 `lang` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // What a plain fn starts for later is not counted as its own call (it is not held to the
    // server where it is written either).
    clean(&format!("{}fn start() {{\n    run_after(5, () => lang())\n    return 1\n}}\nroute GET / = `${{start()}}`", lang));
    // An element's plain attribute and its text are made as the function runs: told.
    says(
        &format!("{}fn bar() {{\n    return <div class={{lang()}}>x</div>\n}}\nroute GET / = <html><body>{{bar()}}</body></html>", lang),
        &[&format!("7 `bar` calls the browser's JavaScript through `lang` (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    says(
        &format!("{}fn bar() {{\n    return <div>{{lang()}}</div>\n}}\nroute GET / = <html><body>{{bar()}}</body></html>", lang),
        &[&format!("7 `bar` calls the browser's JavaScript through `lang` (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // The same element's handler is the browser's.
    clean(&format!("{}fn bar() {{\n    return <button onclick={{() => {{ let _l = lang() }}}}>x</button>\n}}\ncomponent P() {{\n    <main>{{bar()}}</main>\n}}\nroute GET / = <html><body><P/></body></html>", lang));
    // Called as a method of its first argument.
    says(
        "fn show(x) {\n    return js(\"f\", x)\n}\nroute GET / {\n    let n = 1\n    return n.show()\n}",
        &[&format!("6 `show` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // A name that is not ASCII, in the message as written.
    says(
        "fn größe() {\n    return js(\"f\")\n}\nroute GET / = größe()",
        &[&format!("4 `größe` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // Under a condition: told, as a route's own `js` under one is.
    says(
        "fn maybe(el) {\n    if el != null {\n        js(\"f\", el)\n    }\n    return 1\n}\nroute GET / = `${maybe(null)}`",
        &[&format!("7 `maybe` calls the browser's JavaScript (`js` at t.qwe:3), and a route {}", JS_TAIL)],
    );
    // A pipe to the name inside a plain fn is a call of it.
    says(
        "fn shout(t) {\n    return js(\"alert\", t)\n}\nfn loud(t) {\n    return t | shout\n}\nroute GET / = loud(\"x\")",
        &[&format!("7 `loud` calls the browser's JavaScript through `shout` (`js` at t.qwe:2), and a route {}", JS_TAIL)],
    );
    // What a plain fn calls that is no plain fn is not read through: a `server fn` (checked
    // itself), a top-level value that holds a lambda, a name the program does not have.
    clean("server fn saved() {\n    return 1\n}\nlet add = (x) => x + 1\nfn total() {\n    return saved() + add(1)\n}\nroute GET / = `${total()}`");
    // A function with nothing in it, and one that calls builtins only.
    clean("fn none() {\n}\nfn plain(xs) {\n    return len(xs) + 1\n}\nroute GET / = `${none()} ${plain([1])}`");
}

#[test]
fn q2010_lambdas_inside_lambdas_are_read_at_any_depth() {
    // `map` in `map`, 1, 8, 9 and 40 deep (more stack is taken at each 8th), the `js` innermost.
    for depth in [1usize, 7, 8, 9, 40] {
        let mut body = String::from("js(\"f\", x0)");
        for i in 0..depth {
            body = format!("map([x{}], (x{}) => {})", i + 1, i, body);
        }
        let src = format!("fn deep(x{}) {{\n    return {}\n}}\nroute GET / = `${{deep(1)}}`", depth, body);
        says(&src, &[&format!("4 `deep` calls the browser's JavaScript (`js` at t.qwe:2), and a route {}", JS_TAIL)]);
        // The same shape with the innermost lambda only kept: nothing.
        let mut body = String::from("() => js(\"f\", x0)");
        for i in 0..depth {
            body = format!("map([x{}], (x{}) => {})", i + 1, i, body);
        }
        clean(&format!("fn deep(x{}) {{\n    return {}\n}}\nroute GET / = `${{deep(1)}}`", depth, body));
    }
}

// ---- FEEDBACK125, Q-2031: `--register` and limer's admin secret --------------------------------
// (The key exchange of the call itself is tested with the other agents', in tests/feedback117.rs.)

/// `quillo run main.qwe --register <to>` with `$PORT` no number: what is said before anything
/// is started or called, and the exit code.
fn register_said(test: &str, to: &str) -> (Option<i32>, String) {
    let d = temp_dir(&format!("f123-130-q2031-{}", test));
    std::fs::write(d.join("main.qwe"), "route GET / = \"hi\"\n").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "main.qwe", "--register", to])
        .current_dir(&d)
        .env_remove("QUILLO_POLICY")
        .env_remove("QUILLO_POLICY_PATH")
        .env("PORT", "eighty")
        .env("LIMER_ADMIN_SECRET", "a limer secret for this test, long enough")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

const IN_THE_CLEAR: &str = "sends limer's admin secret over plain HTTP to another machine";

#[test]
fn q2031_register_over_plain_http_to_another_machine_is_said_at_the_start() {
    for to in ["http://192.0.2.1:2019", "http://lb:2019", "HTTP://LB.example:2019/", "http://[2001:db8::1]:2019", "http://0.0.0.0:2019", "http://localhost.example:2019", "http://b\u{fc}cher.example:2019"] {
        let (code, said) = register_said("said", to);
        assert_eq!(said.matches(IN_THE_CLEAR).count(), 1, "{}: {}", to, said);
        assert!(said.contains("register at an https:// address, or keep that network to these servers alone"), "{}: {}", to, said);
        // Said, not refused: the start goes on to what it did before.
        assert!(said.contains("--register needs a numeric --port") && code == Some(2), "{}: {:?} {}", to, code, said);
    }
    // The address is shown as given, without a password in it.
    let (_, said) = register_said("said", "http://admin:hunter2@10.0.0.1:2019");
    assert!(said.contains(&format!("quillo: --register http://10.0.0.1:2019 {}", IN_THE_CLEAR)), "{}", said);
    assert!(!said.contains("hunter2"), "{}", said);
}

#[test]
fn q2031_register_on_this_machine_or_over_https_says_nothing_more() {
    // This machine by each of its names, any loopback address, https anywhere; and what is no
    // address at all, which the call itself speaks of.
    for to in ["http://127.0.0.1:2019", "http://localhost:2019", "http://LOCALHOST", "http://[::1]:2019", "http://127.8.9.1:1", "https://10.0.0.1:2019", "https://lb.example", "lb:2019", "not an address", ""] {
        let (code, said) = register_said("quiet", to);
        assert!(!said.contains(IN_THE_CLEAR) && !said.contains("plain HTTP"), "{:?}: {}", to, said);
        assert!(said.contains("--register needs a numeric --port") && code == Some(2), "{:?}: {:?} {}", to, code, said);
    }
}

/// Each `.rs` file under `dir`, with its text.
fn rust_files(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
        if e.is_dir() {
            rust_files(&e, out);
        } else if e.extension().is_some_and(|x| x == "rs") {
            let text = std::fs::read_to_string(&e).unwrap();
            out.push((e, text));
        }
    }
}

#[test]
fn q2031_no_call_out_goes_around_quillos_own_agent() {
    // `ureq::post(...)` and its like build ureq's own agent, on ring, with no post-quantum key
    // exchange: `--register` did. Every call is built on `tls::agent()`, and only src/tls.rs
    // makes an `AgentBuilder`.
    const AROUND: &[&str] = &["ureq::get(", "ureq::post(", "ureq::put(", "ureq::delete(", "ureq::head(", "ureq::patch(", "ureq::request(", "ureq::request_url(", "ureq::agent(", "ureq::builder(", "AgentBuilder::new(", "Agent::new("];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() > 50 && files.iter().any(|(f, _)| f.ends_with("cluster.rs")), "{} files read", files.len());
    let mut found = Vec::new();
    for (file, text) in &files {
        if file == &src.join("tls.rs") {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            // A name brought in by `use ureq::{...}` would hide the call: not written so.
            if AROUND.iter().any(|a| code.contains(a)) || (code.trim_start().starts_with("use ureq::") && ["get", "post", "agent", "request", "AgentBuilder"].iter().any(|n| code.contains(n))) {
                found.push(format!("{}:{}: {}", file.strip_prefix(&src).unwrap().display(), i + 1, line.trim()));
            }
        }
    }
    assert_eq!(found, Vec::<String>::new(), "a call out that does not use `crate::tls::agent()`");
    // The one place that makes a builder gives it Quillo's configuration.
    let tls = std::fs::read_to_string(src.join("tls.rs")).unwrap();
    assert!(tls.contains("ureq::AgentBuilder::new().tls_config(client())"), "src/tls.rs");
}
