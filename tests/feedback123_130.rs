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

// ---- FEEDBACK124, Q-2011 to Q-2014: the browser's own names written bare ----------------------

mod q2011_the_browsers_names_written_bare {
    use super::*;

    const ON_SERVER: &str = "runs on the server: use it in a component's event handler or @mount";
    /// The page's objects that are names (`check::BROWSER_OBJECTS`).
    const OBJECTS: &[&str] = &[
        "window", "document", "navigator", "location", "history", "screen", "localStorage", "sessionStorage", "console", "performance", "indexedDB", "caches", "customElements", "visualViewport",
    ];

    /// A member of `o` every browser has, to read, and one to call: since the table of the
    /// browser's interfaces is read (Q-2016) a made-up member is said, so these are real ones.
    fn real(o: &str) -> (&'static str, &'static str) {
        match o {
            "window" => ("innerWidth", "matchMedia(\"(min-width: 1px)\")"),
            "document" => ("title", "hasFocus()"),
            "navigator" => ("language", "sendBeacon(\"/seen\")"),
            "location" => ("href", "reload()"),
            "history" => ("length", "back()"),
            "screen" => ("width", "toString()"),
            "localStorage" | "sessionStorage" => ("length", "getItem(\"k\")"),
            "console" => ("log", "log(1, \"two\")"),
            "performance" => ("timeOrigin", "now()"),
            "indexedDB" => ("open", "open(\"db\")"),
            "caches" => ("open", "open(\"c\")"),
            "customElements" => ("get", "get(\"x-a\")"),
            "visualViewport" => ("width", "toString()"),
            other => panic!("no member is listed for {}", other),
        }
    }

    /// `body` as a button's handler in a component a route shows.
    fn handler(body: &str) -> String {
        format!("component C() {{\n    <button onclick={{() => {{\n{}\n    }}}}>a</button>\n}}\nroute GET / = <html><body><C/></body></html>", body)
    }

    /// What `quillo check` says of `body` as a handler, less the unused names.
    fn in_handler(body: &str) -> Vec<String> {
        diags(&handler(body)).into_iter().filter(|d| !d.contains("unused variable")).collect()
    }

    #[test]
    fn the_reports_handler_and_every_root_check_clean() {
        // The report's component, as it is written there.
        clean(
            "component Theme() {\n    state dark = false\n    <button onclick={() => {\n        dark = !dark\n        localStorage.setItem(\"theme\", dark ? \"dark\" : \"light\")\n        document.documentElement.dataset.theme = dark ? \"dark\" : \"light\"\n    }}>{dark ? \"Dark\" : \"Light\"}</button>\n}\n\nroute GET / = <html><body><Theme/></body></html>",
        );
        // Each object of the page: read, called, set.
        for o in OBJECTS {
            let (read, call) = real(o);
            assert_eq!(in_handler(&format!("        let a = {o}.{read}\n        let b = {o}.{call}")), Vec::<String>::new(), "{}", o);
        }
        // Set, and set through members: each of these takes a value.
        for set in [
            "window.name = \"w\"",
            "document.title = \"t\"",
            "location.href = \"/x\"",
            "history.scrollRestoration = \"manual\"",
            "localStorage.theme = \"dark\"",
            "sessionStorage.theme = \"dark\"",
            "document.body.style.color = \"red\"",
            "document.documentElement.dataset.theme = \"dark\"",
            "window.document.body.scrollTop = 0",
        ] {
            assert_eq!(in_handler(&format!("        {}", set)), Vec::<String>::new(), "{}", set);
        }
        // Classes of the Web platform: made with `.new`, their own functions called, read.
        assert_eq!(
            in_handler(
                "        let u = URL.new(\"https://example.org/a?x=1\")\n        let q = URLSearchParams.new(\"a=1\").get(\"a\")\n        let stop = AbortController.new()\n        let bytes = Uint8Array.new(4)\n        let ws = WebSocket.new(\"wss://example.org\")\n        let blob = Blob.new([\"a\"])\n        let form = FormData.new()\n        let text = TextEncoder.new().encode(\"\u{e9}\")\n        let seen = IntersectionObserver.new((es) => null)\n        let can = CSS.supports(\"display\", \"grid\")\n        let may = AbortSignal.timeout(5).aborted\n        let made = URL.createObjectURL(blob)\n        let img = Image.new()"
            ),
            Vec::<String>::new()
        );
        // Text of any script, and a name with other letters beside one of the browser's.
        assert_eq!(in_handler("        let \u{43a}\u{43b}\u{44e}\u{447} = \"\u{5024} \u{1f600}\"\n        localStorage.setItem(\"\u{43a}\u{43b}\u{44e}\u{447}\", \u{43a}\u{43b}\u{44e}\u{447})"), Vec::<String>::new());
        assert_eq!(in_handler("        let x = docum\u{e9}nt.title"), ["3 unknown name `docum\u{e9}nt` (did you mean `document`?)"]);
    }

    /// The bundle of `src`, the whole program's.
    fn bundle_of(src: &str) -> String {
        let mut it = quillo::Interp::new(".");
        it.load_source(src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        quillo::client::bundle(&it).unwrap_or_else(|e| panic!("{}\n{}", e, src))
    }

    /// The two bundles are the same text; where they are not, the place is shown, not both whole.
    #[track_caller]
    fn same_bundle(bare: &str, js: &str) {
        let (a, b) = (bundle_of(bare), bundle_of(js));
        if a != b {
            let at = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
            let part = |t: &str| t.chars().skip(a[..at].chars().count().saturating_sub(80)).take(240).collect::<String>();
            panic!("the bundles differ at {}:\n{}\n---\n{}\n--- source ---\n{}", at, part(&a), part(&b), bare);
        }
    }

    #[test]
    fn a_bare_call_compiles_to_what_js_written_out_does() {
        // The same bytes: the bridge, its checks and what it waits for are `js(...)`'s own.
        for (bare, js) in [
            ("localStorage.setItem(\"k\", \"v\")", "js(localStorage.setItem, \"k\", \"v\")"),
            ("localStorage.setItem(\"k\", \"v\")", "js(\"localStorage.setItem\", \"k\", \"v\")"),
            ("let u = URL.new(\"https://example.org/\")\n        print(u)", "let u = js_new(URL, \"https://example.org/\")\n        print(u)"),
            ("let u = URL.new(\"https://example.org/\")\n        print(u)", "let u = js_new(\"URL\", \"https://example.org/\")\n        print(u)"),
            ("let n = location.pathname.split(\"/\").len()\n        print(n)", "let n = js(location.pathname.split, \"/\").len()\n        print(n)"),
            ("let e = navigator.storage.estimate()\n        print(e)", "let e = js(navigator.storage.estimate)\n        print(e)"),
            ("print(window.matchMedia(\"(min-width: 1px)\").matches)", "print(js(window.matchMedia, \"(min-width: 1px)\").matches)"),
        ] {
            same_bundle(&handler(&format!("        {}", bare)), &handler(&format!("        {}", js)));
        }
        // In a state's first value, where the page is waited for.
        let state = |v: &str| format!("component C() {{\n    state s = {}\n    <p>{{s}}</p>\n}}\nroute GET / = <html><body><C/></body></html>", v);
        same_bundle(&state("caches.has(\"x\")"), &state("js(caches.has, \"x\")"));
        // A read is a read, as a `client` library's (`Chart.defaults`): the value as the page has
        // it, not waited for; a set goes to the object read.
        let b = bundle_of(&handler("        let w = window.innerWidth\n        document.title = `${w} ${Notification.permission}`\n        print(document)"));
        // (`,1`: one of the browser's own, null where this browser has none; Q-2018.)
        for part in ["B.js_value(\"window.innerWidth\",1)", "B.js_value(\"Notification.permission\",1)", "B.js_value(\"document\",1)"] {
            assert!(b.contains(part), "{} is not in the bundle", part);
        }
        let b = bundle_of(&state("navigator.language"));
        assert!(b.contains("B.js_value(\"navigator.language\",1)"), "the state's read is not in the bundle");
    }

    #[test]
    fn the_programs_names_and_quillos_come_first() {
        // A type, a top-level value, a function, props, a state and a local with the browser's names.
        clean(
            "type Screen = { href: str }\nlet screen = 3\nfn console() {\n    return \"mine\"\n}\ncomponent C(document: str, history: list<int>) {\n    state navigator = \"n\"\n    <button onclick={() => {\n        let location = Screen({ href: \"h\" })\n        navigator = `${location.href} ${screen} ${console()} ${document} ${history.len()}`\n    }}>{navigator}</button>\n}\nroute GET / = <html><body><C document=\"d\" history={[1]}/>{screen}{console()}</body></html>",
        );
        // They are the program's on the server too: no error there.
        clean("let screen = 3\nfn history() {\n    return [1]\n}\nroute GET / = `${screen} ${history().len()}`");
        // In the bundle a local is the local.
        let b = bundle_of(&handler("        let location = \"here\"\n        print(location)"));
        assert!(!b.contains("B.js_value(\"location\""), "{}", b);
        // Quillo's `crypto` is the module, everywhere; the browser's is `window.crypto`.
        clean("route GET / = crypto.sha256(\"x\")");
        assert_eq!(
            in_handler("        let a = crypto.randomUUID()\n        let b = crypto.subtle\n        let c = window.crypto.randomUUID()"),
            [
                "3 `crypto` has no function `randomUUID`: `crypto` here is Quillo's module, and the browser's is written `window.crypto.randomUUID`",
                "4 `crypto` has no `subtle`: `crypto` here is Quillo's module, and the browser's is written `window.crypto.subtle`",
            ]
        );
        // A module of Quillo's that the browser has no object for says what it said.
        assert_eq!(in_handler("        let a = json.prase(\"1\")"), ["3 `json` has no function `prase` (did you mean `json.parse`?)"]);
        // A state misspelt is an unknown name, not the window's `open`.
        says(
            "component C() {\n    state open = false\n    <button onclick={() => { open = !opne }}>{open}</button>\n}\nroute GET / = <html><body><C/></body></html>",
            &["3 unknown name `opne` (did you mean `open`?)"],
        );
    }

    #[test]
    fn on_the_server_each_place_is_named() {
        says("route GET / = document.title", &[&format!("1 `document` is the browser's, and a route {}", ON_SERVER)]);
        says("route GET / = URL.new(\"https://example.org/\").pathname", &[&format!("1 `URL` is the browser's, and a route {}", ON_SERVER)]);
        says("route GET / {\n    localStorage.setItem(\"k\", \"v\")\n    return \"x\"\n}", &[&format!("2 `localStorage` is the browser's, and a route {}", ON_SERVER)]);
        says(
            "server fn title() {\n    return document.title\n}\ncomponent C() {\n    state t = \"\"\n    <button onclick={() => { t = title() }}>{t}</button>\n}\nroute GET / = <html><body><C/></body></html>",
            &[&format!("2 `document` is the browser's, and a `server fn` {}", ON_SERVER)],
        );
        says("let lang = navigator.language\nroute GET / = lang", &[&format!("1 `navigator` is the browser's, and the top level {}", ON_SERVER)]);
        // Every object, and each use on its own line.
        for o in OBJECTS {
            // `console.log(x)` on the server is still asked whether `print` was meant (Q-517).
            let own = if *o == "console" { " (did you mean `print`?)" } else { "" };
            says(
                &format!("route GET /a = {o}.x\nroute GET /b = {o}.f()"),
                &[&format!("1 `{o}` is the browser's, and a route {}{}", ON_SERVER, own), &format!("2 `{o}` is the browser's, and a route {}{}", ON_SERVER, own)],
            );
        }
        // In a handler it is the page's console, and nothing is said.
        assert_eq!(in_handler("        console.log(1)"), Vec::<String>::new());
    }

    #[test]
    fn a_function_that_reaches_one_is_told_where_the_server_calls_it() {
        // FEEDBACK124's Q-2010 rule, with the name that is read where `js` was.
        let lang = "fn lang() {\n    return navigator.language\n}\n";
        says(&format!("{}route GET / = `lang: ${{lang()}}`", lang), &[&format!("4 `lang` calls the browser's JavaScript (`navigator` at t.qwe:2), and a route {}", JS_TAIL)]);
        says(
            &format!("{}fn mid() {{\n    return lang()\n}}\nfn outer() {{\n    return mid()\n}}\nroute GET / = outer()", lang),
            &[&format!("10 `outer` calls the browser's JavaScript through `mid` and `lang` (`navigator` at t.qwe:2), and a route {}", JS_TAIL)],
        );
        says(&format!("{}server fn s() {{\n    return lang()\n}}", lang), &[&format!("5 `lang` calls the browser's JavaScript (`navigator` at t.qwe:2), and a `server fn` {}", JS_TAIL)]);
        says(&format!("{}let top = lang()\nprint(top)", lang), &[&format!("4 `lang` calls the browser's JavaScript (`navigator` at t.qwe:2), and the top level {}", JS_TAIL)]);
        // A class made, a function called, a field set.
        says("fn made() {\n    return URL.new(\"https://example.org/\")\n}\nroute GET / = `${made()}`", &[&format!("4 `made` calls the browser's JavaScript (`URL` at t.qwe:2), and a route {}", JS_TAIL)]);
        says(
            "fn keep(v) {\n    let a = 1\n    localStorage.setItem(\"k\", v)\n    return a\n}\nroute GET / = `${keep(\"v\")}`",
            &[&format!("6 `keep` calls the browser's JavaScript (`localStorage` at t.qwe:3), and a route {}", JS_TAIL)],
        );
        says("fn name(t) {\n    document.title = t\n    return t\n}\nroute GET / = name(\"x\")", &[&format!("5 `name` calls the browser's JavaScript (`document` at t.qwe:2), and a route {}", JS_TAIL)]);
        // Functions that call each other end, and the one that reads it is found.
        says(
            "fn a(n) {\n    return n > 0 ? b(n - 1) : 0\n}\nfn b(n) {\n    return n > 0 ? a(n - 1) : screen.width\n}\nroute GET / = `${a(3)}`",
            &[&format!("7 `a` calls the browser's JavaScript through `b` (`screen` at t.qwe:5), and a route {}", JS_TAIL)],
        );
        // In another file, which is named.
        let app = App::new(
            "q2011-files",
            &[("main.qwe", "import page use lang\nroute GET / = lang()\n"), ("page.qwe", "fn lang() {\n    return navigator.language\n}\n")],
        );
        assert_eq!(app.check(), [format!("main.qwe:2 `lang` calls the browser's JavaScript (`navigator` at page.qwe:2), and a route {}", JS_TAIL)]);
        // A name of the function's own is no reach: a parameter, a local.
        clean("fn width(screen) {\n    return screen.width\n}\nroute GET / = `${width({ width: 3 })}`");
        clean("fn path() {\n    let location = { pathname: \"/\" }\n    return location.pathname\n}\nroute GET / = path()");
    }

    #[test]
    fn where_the_page_may_run_it_nothing_is_said() {
        // A handler, an @mount, a lambda kept for later, a plain function only the page calls, a
        // view, and a component's own body, where the server has null for it.
        clean(
            "fn lang() {\n    return navigator.language\n}\nfn keep(f) {\n    return 1\n}\nview Lang() = <i>{navigator.language}</i>\ncomponent C() {\n    state l = \"\"\n    let later = () => window.innerWidth\n    let parts = location.pathname.split(\"/\")\n    console.log(\"made\")\n    <div>\n        <button @mount={(el) => { l = lang() }} onclick={() => { l = `${lang()} ${later()} ${parts}` }}>{l}</button>\n        <Lang/>\n    </div>\n}\nroute GET / = <html><body><C/>{keep(lang)}</body></html>",
        );
        // A function nothing on the server calls.
        clean("fn lang() {\n    return navigator.language\n}\nroute GET / = \"x\"");
    }

    #[test]
    fn a_field_set_in_a_components_own_body_is_an_error() {
        let page = |body: &str| format!("component C() {{\n{}\n    <p>hi</p>\n}}\nroute GET / = <html><body><C/></body></html>", body);
        says(&page("    document.title = \"x\""), &["2 `document.title = ...` sets the page's, and the server renders <C> first, where it has none: set it in @mount or an event handler"]);
        says(
            &page("    document.documentElement.dataset.theme = \"dark\""),
            &["2 `document.documentElement.dataset.theme = ...` sets the page's, and the server renders <C> first, where it has none: set it in @mount or an event handler"],
        );
        // In a handler, an @mount and a lambda of the body it is set on the page.
        clean(&page("    let set = () => { document.title = \"x\" }\n    set()"));
        clean("component C() {\n    <button @mount={(el) => { document.title = \"m\" }} onclick={() => { document.title = \"c\" }}>hi</button>\n}\nroute GET / = <html><body><C/></body></html>");
        // A local of that name is the program's own, and is told what a map of the program's is.
        says(
            "component C() {\n    let location = { at: 1 }\n    location.at = 2\n    <p>{location.at}</p>\n}\nroute GET / = <html><body><C/></body></html>",
            &["3 a map does not change in place: `location = { ...location, at: 2 }` or `location = set(location, \"at\", 2)`"],
        );
    }

    #[test]
    fn javascripts_own_objects_and_the_windows_members_say_what_quillo_writes() {
        // JavaScript's language objects: each is an unknown name, with Quillo's own.
        for name in [
            "Math", "JSON", "Date", "Intl", "Array", "Object", "Map", "Set", "WeakMap", "WeakSet", "Promise", "Number", "String", "Boolean", "Symbol", "BigInt", "RegExp", "Error", "TypeError", "RangeError",
        ] {
            let said = in_handler(&format!("        let a = {}.x", name));
            assert_eq!(said.len(), 1, "{}: {:?}", name, said);
            assert!(said[0].starts_with(&format!("3 unknown name `{0}`: JavaScript's `{0}` is not used in Quillo; ", name)), "{:?}", said);
        }
        assert_eq!(
            in_handler("        let a = Math.floor(1.5)\n        let b = JSON.stringify(a)"),
            [
                "3 unknown name `Math`: JavaScript's `Math` is not used in Quillo; Quillo's own is `math` (`math.sqrt(x)`), with `min`, `max`, `abs`, `round`, `floor` and `ceil` as builtins",
                "4 unknown name `JSON`: JavaScript's `JSON` is not used in Quillo; Quillo's own is `json`: `json.parse(text)`, `json.stringify(value)`",
            ]
        );
        // The window's own members are written with `window.`: bare they are unknown names.
        for name in ["alert", "fetch", "innerWidth", "matchMedia", "requestAnimationFrame", "atob", "structuredClone", "devicePixelRatio", "getComputedStyle"] {
            assert_eq!(in_handler(&format!("        let a = {}", name)), [format!("3 unknown name `{0}`: the browser's is written `window.{0}`", name)]);
            assert_eq!(in_handler(&format!("        let a = window.{}", name)), Vec::<String>::new(), "{}", name);
        }
        // One Quillo has its own for is asked about that, as before (FEEDBACK45, Q-517).
        assert_eq!(in_handler("        let a = parseInt(\"1\")"), ["3 unknown name `parseInt` (did you mean `int`?)"]);
        assert_eq!(in_handler("        let a = parseFloat(\"1\")"), ["3 unknown name `parseFloat` (did you mean `int`?)"]);
        for name in ["globalThis", "self"] {
            assert_eq!(in_handler(&format!("        let a = {}.x", name)), [format!("3 unknown name `{}`: the browser's is written `window`", name)]);
        }
    }

    #[test]
    fn what_js_refuses_by_name_is_refused_bare() {
        assert_eq!(
            in_handler(
                "        window.eval(\"1\")\n        document.write(\"x\")\n        window.setTimeout(\"alert(1)\", 5)\n        let a = window.Object.assign\n        let b = window.Function.new(\"return 1\")\n        let c = document.defaultView.eval\n        Element.prototype.click.call(1)\n        window.DOMParser.new()\n        let d = DOMParser.new()\n        window.setInterval(() => null, 5)"
            ),
            [
                "3 `js` does not call window.eval: it runs text as code",
                "4 `js` does not call document.write: it runs text as code",
                "5 `js` does not call window.setTimeout: it runs text as code: `run_after(ms, f)` runs a function once, later",
                "6 `js` does not call window.Object.assign: it steps around the checks on the page's functions",
                "7 `js` does not call window.Function: it runs text as code",
                "8 `js` does not call document.defaultView.eval: it runs text as code",
                "9 `js` does not call Element.prototype.click.call: it steps around the checks on the page's functions",
                "10 `js` does not call window.DOMParser: it steps around the checks on the page's functions",
                "11 unknown name `DOMParser`: `js_new` does not call DOMParser: it steps around the checks on the page's functions",
                "12 `js` does not call window.setInterval: it runs text as code: `every(ms, f)` runs a function again and again",
            ]
        );
        // The compiler refuses each too (`quillo run --no-check`), by the same rule.
        for (body, why) in [
            ("window.eval(\"1\")", "`js` does not call window.eval: it runs text as code"),
            ("print(document.write)", "`js` does not call document.write: it runs text as code"),
            ("print(window.Function.new(\"return 1\"))", "`js_new` does not call window.Function: it runs text as code"),
        ] {
            let e = quillo::Interp::new(".").load_source(&handler(&format!("        {}", body)), "case.qwe").err().expect(body);
            assert!(e.msg.ends_with(why), "{}: {}", body, e.msg);
        }
        // Said once, at the shortest chain refused: what is called or read on it says no more.
        assert_eq!(
            in_handler("        window.eval.call(1)\n        let a = math.nope\n        let b = window.eval.apply"),
            ["3 `js` does not call window.eval: it runs text as code", "4 `math` has no `nope`", "5 `js` does not call window.eval: it runs text as code"]
        );
        // The compiler's unknown name has the hint the check's has (`quillo run --no-check`).
        for (body, why) in [
            ("alert(\"x\")", "unknown name `alert`: the browser's is written `window.alert`"),
            ("print(globalThis)", "unknown name `globalThis`: the browser's is written `window`"),
            ("print(nothing_at_all)", "unknown name `nothing_at_all`"),
        ] {
            let e = quillo::Interp::new(".").load_source(&handler(&format!("        {}", body)), "case.qwe").err().expect(body);
            assert!(e.msg.ends_with(why), "{}: {}", body, e.msg);
        }
        // A map of the program's own with such a field is the program's.
        assert_eq!(in_handler("        let window = { eval: (t) => t }\n        print(window.eval(\"1\"))"), Vec::<String>::new());
    }

    #[test]
    fn a_chain_of_any_length_is_read_once() {
        // Up to 64 fields before it, a refused name is found; a longer chain, which no page has,
        // is not written out again at each of its fields (the parser lets a chain be 256 long).
        let chain = |n: usize| format!("        window{}.eval(\"1\")", ".a".repeat(n));
        assert_eq!(in_handler(&chain(0)), ["3 `js` does not call window.eval: it runs text as code"]);
        assert_eq!(in_handler(&chain(64)), [format!("3 `js` does not call window{}.eval: it runs text as code", ".a".repeat(64))]);
        assert_eq!(in_handler(&chain(65)), Vec::<String>::new());
        assert_eq!(in_handler(&format!("        window{}(1)", ".call".repeat(200))), Vec::<String>::new());
        // On the server, while a component renders: null, whatever its length.
        let mut it = quillo::Interp::new(".");
        it.load_source(&format!("component C() {{\n    let v = window{}.f(1)\n    <p>[{{v}}]</p>\n}}\nfn page() {{\n    return <C/>\n}}\n", ".a".repeat(200)), "case.qwe").unwrap();
        match it.call(&quillo::value::lookup(&it.globals, "page").unwrap(), vec![], 0) {
            Ok(v) | Err(quillo::interp::Ctrl::Return(v)) => assert!(v.repr().contains("<p>[]</p>"), "{}", v.repr()),
            _ => panic!("the page gave an error"),
        }
    }

    /// What `page()` of `src` renders on the server.
    fn rendered(src: &str) -> String {
        let mut it = quillo::Interp::new(".");
        it.load_source(src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        match it.call(&quillo::value::lookup(&it.globals, "page").unwrap(), vec![], 0) {
            Ok(v) | Err(quillo::interp::Ctrl::Return(v)) => v.repr(),
            Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
            Err(_) => "left the function".into(),
        }
    }

    #[test]
    fn a_method_of_the_pages_is_null_on_the_server_and_one_of_the_programs_own_is_called() {
        let page = |body: &str| format!("fn tidy(x) {{\n    return `tidy ${{x}}`\n}}\ncomponent C({}) {{\n{}\n}}\nfn page() {{\n    return <C/>\n}}\n", "", body);
        // The builtin `split`, the program's `tidy` and a name nothing has: none is called with
        // the null the server has, as none is called in the browser, where the page's own is.
        let out = rendered(&page("    let a = location.pathname.split(\"/\")\n    let b = location.pathname.tidy()\n    let c = localStorage.getItem(\"k\")\n    let d = localStorage.tidy()\n    <p>[{a}] [{b}] [{c}] [{d}]</p>"));
        assert!(out.contains("<p>[] [] [] []</p>"), "{}", out);
        // A name the component has is its own, a text here: its methods are Quillo's.
        let out = rendered("component C() {\n    state history = \"a,b\"\n    let location = \"x/y\"\n    <p>[{history.split(\",\").len()}] [{location.upper()}]</p>\n}\nfn page() {\n    return <C/>\n}\n");
        assert!(out.contains("<p>[2] [X/Y]</p>"), "{}", out);
        // One declared in a handler is the handler's; in the body, out of its reach, the name is
        // the page's still.
        let out = rendered(&page("    <div><button onclick={() => { let location = \"mine\" }}>a</button><p>[{location.pathname.split(\"/\")}]</p></div>"));
        assert!(out.contains("<p>[]</p>"), "{}", out);
        // And a null of the program's own is given to the builtin, which says so as before.
        let out = rendered("component C() {\n    let none = null\n    <p>[{none.split(\"/\")}] [{location.href}]</p>\n}\nfn page() {\n    return <C/>\n}\n");
        assert!(out.starts_with("ERROR: ") && out.contains("split"), "{}", out);
        // A `client` library's name beside a root: each is the page's, and a list of the
        // component's own is Quillo's, as before bare names.
        let out = rendered("client \"/chart.js\" use Chart\ncomponent C() {\n    let xs = [1, 2]\n    let c = Chart.make(1)\n    let d = Chart.version.split(\".\")\n    <p>[{c}] [{d}] [{xs.len()}] [{location.pathname.split(\"/\")}]</p>\n}\nfn page() {\n    return <C/>\n}\n");
        assert!(out.contains("<p>[] [] [2] []</p>"), "{}", out);
    }

    #[test]
    fn a_name_near_one_of_the_browsers_is_asked_about() {
        assert_eq!(
            in_handler("        let a = documnet.title\n        let b = Url.new(\"x\")\n        let c = Websocket.new(\"wss://x\")\n        let d = LocalStorage.getItem(\"k\")\n        let e = navigtor.language"),
            [
                "3 unknown name `documnet` (did you mean `document`?)",
                "4 unknown name `Url` (did you mean `URL`?)",
                "5 unknown name `Websocket` (did you mean `WebSocket`?)",
                "6 unknown name `LocalStorage` (did you mean `localStorage`?)",
                "7 unknown name `navigtor` (did you mean `navigator`?)",
            ]
        );
        // A name of the program's that is near comes first; a small-letter name is not told of a class.
        assert_eq!(in_handler("        let documents = [1]\n        let a = documnts.len()"), ["4 unknown name `documnts` (did you mean `documents`?)"]);
        assert_eq!(in_handler("        let a = blob.size"), ["3 unknown name `blob`"]);
        // A class is made with `.new`: called as it stands it is said, in the check and by the compiler.
        let called = "`Event(...)`: `Event` here is the browser's class, which is made with `Event.new(...)`; a type or a view of the program's with that name is one this file has to import";
        assert_eq!(in_handler("        let a = Event(\"x\")\n        let b = Event.new(\"x\")"), [format!("3 {}", called)]);
        let e = quillo::Interp::new(".").load_source(&handler("        print(Event(\"x\"))"), "case.qwe").err().expect("a class called");
        assert!(e.msg.ends_with(called), "{}", e.msg);
        // The program's own type of that name is called as a type is.
        clean("type Event = { at: int }\nroute GET / = `${Event({ at: 1 }).at}`");
        // On the server the name is what is said, once.
        says("route GET / = Event(\"x\")", &[&format!("1 `Event` is the browser's, and a route {}", ON_SERVER)]);
    }

    #[test]
    fn a_value_from_the_page_shown_in_markup_is_warned_as_js_is() {
        let warned = |n: u32| format!("{} warning: `w` is a value from the page shown in markup: the server has null for it, so the browser makes <C> again on each load. Write `state w = ...`, which is set once the component is on the page", n);
        let page = |lets: &str, shown: &str| format!("component C() {{\n{}\n    <p>{}</p>\n}}\nroute GET / = <html><body><C/></body></html>", lets, shown);
        // Each object of the page, in a program that names no `js` (the quick look at its text).
        for o in OBJECTS {
            says(&page(&format!("    let w = {o}.{}", real(o).0), "{w}"), &[&warned(3)]);
        }
        says(&page("    let w = URL.new(\"https://example.org/\").pathname", "{w}"), &[&warned(3)]);
        // A state, a value that runs later, one not shown, and a name of the program's own: nothing.
        clean(&page("    state w = window.innerWidth", "{w}"));
        clean(&page("    let w = () => window.innerWidth", "{type_of(w)}"));
        clean(&page("    let w = window.innerWidth\n    let f = () => w", "{type_of(f)}"));
        clean(&format!("let screen = {{ x: 1 }}\n{}", page("    let w = screen.x", "{w}")));
    }

    #[test]
    fn the_server_has_null_while_a_component_renders_and_an_error_elsewhere() {
        let app = App::new(
            "q2011-serve",
            &[(
                "main.qwe",
                "fn places() {\n    return location.pathname.split(\"/\")\n}\nserver fn title() {\n    return document.title\n}\ncomponent C() {\n    let w = window.innerWidth\n    let parts = location.pathname.split(\"/\")\n    let u = URL.new(\"https://example.org/a\")\n    console.log(\"made\")\n    let deep = navigator.storage.estimate().quota\n    <p id=\"s\">[{w}] [{parts}] [{u}] [{u.pathname}] [{deep}] [{places()}] [{history.length ?? \"none\"}]</p>\n}\nroute GET /page = <html><body><C/></body></html>\nroute GET /route = document.title\nroute GET /new = URL.new(\"https://example.org/\").pathname\nroute GET /call = localStorage.getItem(\"k\")\nroute GET /fn = `${places()}`\nroute GET /sfn = title()\nroute GET /ok = \"fine\"\n",
            )],
        );
        let s = support::serve_unchecked(&app.0.join("main.qwe"));
        let get = |p: &str| {
            let a = support::send(s.port, "GET", p, &[], "");
            (a.status, a.body)
        };
        let (status, page) = get("/page");
        assert_eq!(status, 200, "{}", page);
        assert!(page.contains("<p id=\"s\">[] [] [] [] [] [] [none]</p>"), "{}", page);
        // A visitor is told nothing of it (the server's log has the words).
        for p in ["/route", "/new", "/call", "/fn", "/sfn"] {
            let (status, body) = get(p);
            assert_eq!((status, body.trim()), (500, "internal error"), "{}", p);
        }
        // The server goes on.
        assert_eq!(get("/ok"), (200, "fine".to_string()));
        // The words, which are the check's: a function the program calls at its start.
        let mut it = quillo::Interp::new(".");
        it.load_source("fn t() {\n    return document.title\n}\nfn made() {\n    return URL.new(\"https://example.org/\")\n}\n", "case.qwe").unwrap();
        for (f, name, line) in [("t", "document", 2), ("made", "URL", 5)] {
            match it.call(&quillo::value::lookup(&it.globals, f).unwrap(), vec![], 0) {
                Err(quillo::interp::Ctrl::Error(e)) => {
                    assert!(e.msg.starts_with(&format!("`{}` is the browser's, and ", name)) && e.msg.ends_with(ON_SERVER), "{}", e.msg);
                    assert_eq!(e.line, line, "{}", e.msg);
                }
                _ => panic!("{} gave no error", f),
            }
        }
    }
}

// ---- FEEDBACK124, Q-2016 and Q-2018: what the table of the browser's interfaces says ------------
// (The table itself is tested in src/web_map.rs; a bare read in a browser that has no such member,
// in tests/feedback86_89_browser.rs.)

mod q2016_the_table_of_the_browsers_interfaces {
    use super::*;

    /// `body` as a button's handler in a component a route shows.
    fn handler(body: &str) -> String {
        format!("component C() {{\n    state out = \"\"\n    <div><button onclick={{() => {{\n{}\n    }}}}>a</button>{{out}}</div>\n}}\nroute GET / = <html><body><C/></body></html>", body)
    }

    /// What `quillo check` says of `body` as a handler, less the unused names. Its first line is 4.
    fn in_handler(body: &str) -> Vec<String> {
        diags(&handler(body)).into_iter().filter(|d| !d.contains("unused variable")).collect()
    }

    fn strict(body: &str) -> Vec<String> {
        let opts = quillo::check::Options { strict_null: true, ..Default::default() };
        quillo::check::check_source_opts(&handler(body), "t.qwe", Path::new("."), opts).diagnostics.iter().map(shown).filter(|d| !d.contains("unused variable")).collect()
    }

    fn no(of: &str, name: &str, near: &str) -> String {
        format!(" warning: the browser's `{}` has no `{}` (did you mean `{}`?)", of, name, near)
    }

    #[test]
    fn a_member_an_interface_does_not_have_is_said_with_a_near_name() {
        assert_eq!(
            in_handler(
                "        let a = document.querySelecter(\"#x\")\n        console.lg(\"x\")\n        let b = localStorage.getItm(\"k\")\n        document.body.style.colour = \"red\"\n        let c = window.inerWidth\n        let d = navigator.langauge\n        history.pushStat(null, \"\", \"/a\")\n        let e = URL.canParze(\"x\")\n        let f = location.hrf"
            ),
            [
                format!("4{}", no("Document", "querySelecter", "querySelector")),
                format!("5{}", no("console", "lg", "log")),
                format!("6{}", no("Storage", "getItm", "getItem")),
                format!("7{}", no("CSSStyleProperties", "colour", "color")),
                format!("8{}", no("Window", "inerWidth", "innerWidth")),
                format!("9{}", no("Navigator", "langauge", "language")),
                format!("10{}", no("History", "pushStat", "pushState")),
                format!("11{}", no("URL", "canParze", "canParse")),
                format!("12{}", no("Location", "hrf", "href")),
            ]
        );
        // What a call gave, a class made, and a member of a member: each is what the table says.
        assert_eq!(
            in_handler(
                "        document.querySelector(\"#x\").focuss()\n        URL.new(\"https://example.org/\").hrf\n        document.documentElement.classList.ad(\"dark\")\n        navigator.clipboard.writeTxt(\"x\")\n        Image.new().scr = \"/a.png\"\n        AbortController.new().signal.aborded"
            ),
            [
                format!("4{}", no("Element", "focuss", "focus")),
                format!("5{}", no("URL", "hrf", "href")),
                format!("6{}", no("DOMTokenList", "ad", "add")),
                format!("7{}", no("Clipboard", "writeTxt", "writeText")),
                format!("8{}", no("HTMLImageElement", "scr", "src")),
                format!("9{}", no("AbortSignal", "aborded", "aborted")),
            ]
        );
        // Written inside `js(...)`, bare and as text: the same.
        assert_eq!(
            in_handler("        let a = js(document.querySelecter, \"#x\")\n        let b = js(\"document.querySelecter\", \"#x\")\n        let c = js(\"localStorage.getItm\", \"k\")\n        let d = js_new(\"window.URL\", \"x\").hrf"),
            [
                format!("4{}", no("Document", "querySelecter", "querySelector")),
                format!("5{}", no("Document", "querySelecter", "querySelector")),
                format!("6{}", no("Storage", "getItm", "getItem")),
                format!("7{}", no("URL", "hrf", "href")),
            ]
        );
        // With nothing near it, an interface that lists all its members still says so.
        assert_eq!(in_handler("        let a = navigator.zzzzzzzz"), ["4 warning: the browser's `Navigator` has no `zzzzzzzz`"]);
        // Said for the first unknown part, not for what is read of it.
        assert_eq!(in_handler("        let a = navigator.zzzzzzzz.yyyyyyyy.language"), ["4 warning: the browser's `Navigator` has no `zzzzzzzz`"]);
    }

    #[test]
    fn what_a_value_may_have_is_not_said() {
        // By a name no table lists: a storage's key, a data set's, a form's control, a global a
        // page's script made. Of an interface below: what `querySelector` found is an `<input>`,
        // a `<canvas>`, a `<video>`, a `<dialog>`. Every object's own, Quillo's reads of a map,
        // and a Quillo function called as a method.
        let body = [
            "localStorage.theme = \"dark\"",
            "let a = sessionStorage.cart",
            "document.documentElement.dataset.theme = \"dark\"",
            "let form = document.querySelector(\"form\")",
            "form.email.value = \"a@b.c\"",
            "form.reset()",
            "window.gtag(\"event\", \"x\")",
            "let b = window.dataLayer",
            "let input = document.querySelector(\"input\")",
            "input.focus()",
            "input.select()",
            "input.value = \"x\"",
            "input.checked = true",
            "let canvas = document.getElementById(\"c\")",
            "let ctx = canvas.getContext(\"2d\")",
            "ctx.fillStyle = \"red\"",
            "ctx.fillRect(0, 0, 10, 10)",
            "canvas.width = 300",
            "document.querySelector(\"video\").play()",
            "document.querySelector(\"video\").currentTime = 3",
            "document.querySelector(\"dialog\").showModal()",
            "document.querySelector(\"details\").open = true",
            "document.querySelector(\"select\").selectedIndex = 0",
            "document.querySelector(\"#x\").style.display = \"none\"",
            "document.querySelector(\"#x\").style.setProperty(\"--x\", \"1\")",
            "let nodes = document.querySelectorAll(\"p\")",
            "out = `${nodes.len()} ${nodes.length} ${nodes.len} ${document.title.upper()} ${location.pathname.split(\"/\").len()}`",
            "nodes.forEach((n) => { n.remove() })",
            "let c = document.toString()",
            "let d = URL.name",
            "let rect = canvas.getBoundingClientRect()",
            "out = `${rect.width} ${rect.top}`",
            "window.addEventListener(\"resize\", () => { out = `${window.innerWidth}` })",
            "document.addEventListener(\"keydown\", (e) => { out = e.key })",
            "let io = IntersectionObserver.new((entries) => { out = \"seen\" })",
            "io.observe(canvas)",
            "let fd = FormData.new(form)",
            "fd.append(\"a\", \"b\")",
            "out = URLSearchParams.new(location.search).get(\"q\") ?? \"\"",
            "let img = Image.new()",
            "img.src = \"/a.png\"",
            "Audio.new(\"/a.mp3\").volume = 0.5",
            "let ws = WebSocket.new(\"wss://example.org\")",
            "ws.send(\"x\")",
            "document.activeElement.blur()",
            "window.getComputedStyle(canvas).color",
            "window.requestAnimationFrame(() => 1)",
            "window.scrollTo(0, 0)",
            "history.pushState(null, \"\", \"/a\")",
            "navigator.clipboard.writeText(\"x\")",
            "let dark = window.matchMedia(\"(prefers-color-scheme: dark)\").matches",
            "CSS.supports(\"display\", \"grid\")",
            "window.crypto.randomUUID()",
            "TextEncoder.new().encode(\"x\")",
            "URL.createObjectURL(Blob.new([\"x\"]))",
            "document.dispatchEvent(CustomEvent.new(\"x\", { detail: 1 }))",
            "let e = js(\"document.querySelector\", \"#x\")",
            "let f = js(CSS.supports, \"display\", \"grid\")",
            "let g = js_new(URL, \"https://example.org/\").href",
            "console.log(a, b, c, d, dark, e, f, g, img, ws)",
        ]
        .map(|l| format!("        {}", l))
        .join("\n");
        assert_eq!(in_handler(&body), Vec::<String>::new());
    }

    #[test]
    fn a_let_holds_what_it_was_given_until_something_assigns_it() {
        assert_eq!(in_handler("        let el = document.querySelector(\"#x\")\n        el.focuss()"), [format!("5{}", no("Element", "focuss", "focus"))]);
        // Through a second `let`, and one given by `js(...)`.
        assert_eq!(
            in_handler("        let doc = document\n        let el = doc.body\n        el.focuss()\n        let st = js(\"localStorage\")\n        st.getItm(\"k\")"),
            [format!("6{}", no("HTMLElement", "focuss", "focus")), format!("8{}", no("Storage", "getItm", "getItem"))]
        );
        // Assigned again anywhere, it may be anything.
        assert_eq!(in_handler("        let el = document.querySelector(\"#x\")\n        el = { focuss: () => 1 }\n        el.focuss()"), Vec::<String>::new());
        // (Assigned after the read too: a loop or a later call of the handler reads the new one.)
        assert_eq!(in_handler("        let el = document.querySelector(\"#x\")\n        el.focuss()\n        el = { focuss: () => 1 }"), Vec::<String>::new());
        // A name of the program's own is the program's: a local, a parameter, a state, a map.
        assert_eq!(in_handler("        let document = { querySelecter: (s) => s }\n        document.querySelecter(\"#x\")"), Vec::<String>::new());
        assert_eq!(diags("fn f(navigator) {\n    return navigator.langauge\n}\nroute GET / = f({ langauge: \"en\" })"), Vec::<String>::new());
        assert_eq!(in_handler("        let m = { titel: 1 }\n        out = `${m.titel}`"), Vec::<String>::new());
        // A handler's parameter and a state are not known, so nothing is said of them.
        assert_eq!(diags(&handler("        out = \"x\"").replace("onclick={() => {", "onclick={(e) => {\n        e.target.vlaue = 1")), Vec::<String>::new());
        // What a call to the page gave may be an error value in its place: its `error` and its
        // `message` are Quillo's reads (the fieldbook example's microphone).
        assert_eq!(
            in_handler("        let stream = js(\"navigator.mediaDevices.getUserMedia\", { audio: true })\n        if is_err(stream) {\n            out = `${stream.error} ${stream.message}`\n        } else {\n            out = `${stream.actve}`\n        }"),
            [format!("8{}", no("MediaStream", "actve", "active"))]
        );
        // A `let` of another block with the same name is another.
        assert_eq!(in_handler("        if out == \"\" {\n            let el = document.body\n            el.focus()\n        }\n        let el = { focuss: 1 }\n        out = `${el.focuss}`"), Vec::<String>::new());
    }

    #[test]
    fn a_read_only_member_is_not_set_and_one_that_forwards_is() {
        assert_eq!(
            in_handler("        location.origin = \"x\"\n        document.documentElement = null\n        navigator.onLine = true\n        URL.new(\"https://example.org/\").origin = \"x\"\n        let el = document.querySelector(\"#x\")\n        el.tagName = \"P\"\n        el.offsetWidth = 4"),
            [
                "4 `origin` of the browser's `Location` is read-only: it cannot be set",
                "5 `documentElement` of the browser's `Document` is read-only: it cannot be set",
                "6 `onLine` of the browser's `Navigator` is read-only: it cannot be set",
                "7 `origin` of the browser's `URL` is read-only: it cannot be set",
                "9 `tagName` of the browser's `Element` is read-only: it cannot be set",
                "10 `offsetWidth` of the browser's `HTMLElement` is read-only: it cannot be set",
            ]
        );
        // Set as the browser takes it: a plain attribute; one that forwards to another
        // (`window.location`, an element's `style` and `classList`); one a page may replace; one
        // only some interface below has to set; and a member no table lists.
        assert_eq!(
            in_handler(
                "        location.href = \"/a\"\n        window.location = \"/b\"\n        document.location = \"/c\"\n        document.title = \"t\"\n        let el = document.querySelector(\"#x\")\n        el.style = \"color: red\"\n        el.classList = \"a b\"\n        el.id = \"y\"\n        el.value = \"v\"\n        el.scrollTop = 0\n        window.name = \"w\"\n        window.innerWidth = 3\n        localStorage.theme = \"dark\"\n        history.scrollRestoration = \"manual\""
            ),
            Vec::<String>::new()
        );
        // A member that is not there is said as a read's is, once.
        assert_eq!(in_handler("        location.hrf = \"/a\""), [format!("4{}", no("Location", "hrf", "href"))]);
    }

    #[test]
    fn what_the_runtime_refuses_of_a_pages_object_is_refused() {
        const CODE: &str = "is not set from Quillo code: it runs text as code or HTML";
        const USED: &str = "is not used from Quillo code: it runs text as code or HTML";
        assert_eq!(
            in_handler(
                "        let el = document.querySelector(\"#x\")\n        el.innerHTML = \"<b>x</b>\"\n        el.outerHTML = \"<b>x</b>\"\n        document.querySelector(\"iframe\").srcdoc = \"<p>x</p>\"\n        el.onclick = () => 1\n        el.onclick = \"alert(1)\"\n        document.body.onload = out\n        el.insertAdjacentHTML(\"beforeend\", \"<b>\")\n        document.execCommand(\"copy\")\n        let c = el.constructor\n        el.setHTMLUnsafe(\"<b>\")\n        document.body.innerHTML += \"<i>\""
            ),
            [
                format!("5 `innerHTML` {}", CODE),
                format!("6 `outerHTML` {}", CODE),
                format!("7 `srcdoc` {}", CODE),
                "8 `onclick` is not set from Quillo code, as it would take text to run as code too: write x.addEventListener(\"click\", f), or @click on an element".to_string(),
                format!("9 `onclick` {}", CODE),
                format!("10 `onload` {}", CODE),
                format!("11 `insertAdjacentHTML` {}", USED),
                format!("12 `execCommand` {}", USED),
                format!("13 `constructor` {}", USED),
                format!("14 `setHTMLUnsafe` {}", USED),
                format!("15 `innerHTML` {}", CODE),
            ]
        );
        // What `js` already refuses by its name from a root is said once, with its words.
        assert_eq!(in_handler("        document.write(\"x\")\n        window.eval(\"1\")"), ["4 `js` does not call document.write: it runs text as code", "5 `js` does not call window.eval: it runs text as code"]);
        // Reading the HTML is not setting it, and a map of the program's own is the program's.
        assert_eq!(in_handler("        out = document.body.innerHTML\n        out = document.body.outerHTML"), Vec::<String>::new());
        assert_eq!(in_handler("        let m = { innerHTML: \"a\", onclick: 1 }\n        out = `${m.innerHTML} ${m.onclick}`"), Vec::<String>::new());
    }

    /// The near name is looked for among the names within two changes, by their letters first:
    /// none that is near is lost by that, and a name asked twice is answered twice.
    #[test]
    fn a_near_name_is_found_whatever_the_slip_and_said_at_each_place() {
        let on = |member: &str| in_handler(&format!("        let el = document.querySelector(\"#x\")\n        let v = el.{}", member));
        // Two letters swapped, one left out, one put in, one changed, two changed, a capital.
        for (slip, near) in [("foucs", "focus"), ("clasList", "classList"), ("classsList", "classList"), ("classLost", "classList"), ("clessLost", "classList"), ("classlist", "classList"), ("CLASSLIST", "classList")] {
            assert_eq!(on(slip), [format!("5{}", no("Element", slip, near))], "{}", slip);
        }
        // (A capital alone is the commonest slip, and a document has members by name.)
        assert_eq!(in_handler("        let a = document.getElementByID(\"x\")"), [format!("4{}", no("Document", "getElementByID", "getElementById"))]);
        assert_eq!(in_handler("        let a = js(\"window.innerwidth\")"), [format!("4{}", no("Window", "innerwidth", "innerWidth"))]);
        // Of an interface below (`value` is an `<input>`'s), and one from above (`Node`'s).
        assert_eq!(on("vlaue"), [format!("5{}", no("Element", "vlaue", "value"))]);
        assert_eq!(on("textContnt"), [format!("5{}", no("Element", "textContnt", "textContent"))]);
        // Three changes away, letters no name has, a name not all ASCII, one past 64 letters,
        // one letter: an element has members by name (a form's controls), so nothing is said.
        let long = "x".repeat(65);
        for far in ["clessLostt", "zqzqzq", "gr\u{f6}\u{df}e", long.as_str(), "q"] {
            assert_eq!(on(far), Vec::<String>::new(), "{}", far);
        }
        // (A letter that is not ASCII is one change like another: the long s for an s.)
        assert_eq!(on("focu\u{17f}"), [format!("5{}", no("Element", "focu\u{17f}", "focus"))]);
        // The same on a value with no members by name: said, with no near name.
        assert_eq!(in_handler("        let a = location.zqzqzq"), ["4 warning: the browser's `Location` has no `zqzqzq`"]);
        assert_eq!(in_handler("        let a = location.gr\u{f6}\u{df}e"), ["4 warning: the browser's `Location` has no `gr\u{f6}\u{df}e`"]);
        // Asked again, in the same handler and in another component: said again, the same.
        let twice = "component A() {\n    <button onclick={() => {\n        document.titel = \"a\"\n        document.titel = \"b\"\n        location.zqzqzq = 1\n        location.zqzqzq = 2\n    }}>a</button>\n}\ncomponent B() {\n    <button onclick={() => {\n        document.titel = \"c\"\n    }}>b</button>\n}\nroute GET / = <html><body><A/><B/></body></html>";
        assert_eq!(
            diags(twice),
            [
                format!("3{}", no("Document", "titel", "title")),
                format!("4{}", no("Document", "titel", "title")),
                "5 warning: the browser's `Location` has no `zqzqzq`".to_string(),
                "6 warning: the browser's `Location` has no `zqzqzq`".to_string(),
                format!("11{}", no("Document", "titel", "title")),
            ]
        );
    }

    /// Where the table does not say what a value is, nothing is said of what is read of it:
    /// interfaces below that do not agree, a name inside `js(...)` that no table lists, and a
    /// `js_new` of what is no class.
    #[test]
    fn what_the_table_does_not_say_is_not_guessed() {
        // `content` is a `<template>`'s fragment and a `<meta>`'s text.
        assert_eq!(in_handler("        let a = document.querySelector(\"template\").content.querySelecter(\"p\")"), Vec::<String>::new());
        // ...and where they agree, it is known: every `form` is a form.
        assert_eq!(in_handler("        document.querySelector(\"input\").form.sumbit()"), [format!("4{}", no("HTMLFormElement", "sumbit", "submit"))]);
        // A storage's key in the middle of what `js` names, and `js_new` of an object.
        assert_eq!(in_handler("        let a = js(\"localStorage.theme.length\").nope\n        let b = js_new(\"window.document\").nope"), Vec::<String>::new());
        // (`js` of the same object says it.)
        assert_eq!(in_handler("        let b = js(\"window.document\").titel"), [format!("4{}", no("Document", "titel", "title"))]);
    }

    /// A class's own and a namespace's, set: read-only is an error, a name it has not is said,
    /// and what the runtime refuses of any object is refused.
    #[test]
    fn a_member_of_a_class_or_a_namespace_that_is_set_is_judged_too() {
        assert_eq!(
            in_handler("        Notification.permission = \"granted\"\n        console.lg = 1\n        document.body.__proto__ = {}\n        document.body.constructor = 1"),
            [
                "4 `permission` of the browser's `Notification` is read-only: it cannot be set".to_string(),
                format!("5{}", no("console", "lg", "log")),
                "6 `__proto__` is not used from Quillo code: it runs text as code or HTML".to_string(),
                "7 `constructor` is not used from Quillo code: it runs text as code or HTML".to_string(),
            ]
        );
    }

    /// A chain `js` refuses whole is said once, at the chain, and not again for each part of
    /// it; the lines after it are judged as any other.
    #[test]
    fn a_chain_refused_whole_is_said_once_and_the_next_line_is_judged() {
        assert_eq!(
            in_handler(
                "        window.eval.call(1)\n        document.querySelecter(\"a\")\n        Element.prototype.click.call(document.body)\n        document.titel = \"x\"\n        let f = window.eval.call.bind\n        let g = navigator.langauge"
            ),
            [
                "4 `js` does not call window.eval: it runs text as code".to_string(),
                format!("5{}", no("Document", "querySelecter", "querySelector")),
                "6 `js` does not call Element.prototype.click.call: it steps around the checks on the page's functions".to_string(),
                format!("7{}", no("Document", "titel", "title")),
                "8 `js` does not call window.eval: it runs text as code".to_string(),
                format!("9{}", no("Navigator", "langauge", "language")),
            ]
        );
    }

    /// Where the code runs on the server the place is what is wrong, and it is all that is said:
    /// not the member's spelling too, a null it may give, or a browser that lacks it.
    #[test]
    fn on_the_server_only_the_place_is_said() {
        says(
            "server fn f() {\n    return js(\"document.querySelecter\", \"#x\")\n}\nroute GET /a = navigator.shar\nroute GET /b = document.querySelecter(\"a\").focuss()\nroute GET /c = navigator.share({ title: f() })\nroute GET /d {\n    location.origin = \"x\"\n    return 1\n}",
            &[
                "2 `js` calls the browser's JavaScript, and a `server fn` runs on the server: call it in a component's event handler or @mount",
                "4 `navigator` is the browser's, and a route runs on the server: use it in a component's event handler or @mount",
                "5 `document` is the browser's, and a route runs on the server: use it in a component's event handler or @mount",
                "6 `navigator` is the browser's, and a route runs on the server: use it in a component's event handler or @mount",
                "8 `location` is the browser's, and a route runs on the server: use it in a component's event handler or @mount",
            ],
        );
        // The same lines in a handler: each is said.
        assert_eq!(in_handler("        let a = navigator.shar\n        document.querySelecter(\"a\")").len(), 2);
    }

    #[test]
    fn a_class_given_to_js_is_told_to_be_made() {
        let made = |c: &str| format!("`{c}` is a class, and `js` would call it: `{c}.new(...)` makes one, or `js_new({c}, ...)`");
        assert_eq!(
            in_handler("        let a = js(URL, \"https://example.org/\")\n        let b = js(\"URL\", \"https://example.org/\")\n        let c = js(\"window.AbortController\")\n        let d = js(Image)"),
            [format!("4 {}", made("URL")), format!("5 {}", made("URL")), format!("6 {}", made("window.AbortController")), format!("7 {}", made("Image"))]
        );
        // Made, a class's own function, a namespace's, and an interface nothing makes.
        assert_eq!(
            in_handler("        let a = js_new(URL, \"https://example.org/\")\n        let b = js(URL.canParse, \"x\")\n        let c = js(CSS.supports, \"display\", \"grid\")\n        let d = js(\"console.log\", 1)\n        let e = URL.new(\"https://example.org/\")\n        console.log(a, b, c, d, e)"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn strict_null_says_what_may_be_null_and_is_read_of() {
        let body = "        document.querySelector(\"#x\").focus()\n        document.activeElement.blur()\n        let a = document.getElementById(\"c\").id\n        let b = localStorage.getItem(\"k\")\n        let c = document.documentElement.dataset\n        document.body.style.color = \"red\"\n        let p = window.parent.location\n        document.head.append(\"x\")\n        let el = document.querySelector(\"#x\")\n        el.focus()";
        assert_eq!(
            strict(body),
            [
                "4 warning: `querySelector` may give null, and `.focus` is read of what it gave: test that for null first",
                "5 warning: `activeElement` may give null, and `.blur` is read of what it gave: test that for null first",
                "6 warning: `getElementById` may give null, and `.id` is read of what it gave: test that for null first",
            ]
        );
        // (The document's root, head and body and the window's parent are there for a page's own
        // code, whatever the standard's text allows: lines 8 to 11.)
        // Without `--strict-null` none is said.
        assert_eq!(in_handler(body), Vec::<String>::new());
    }

    #[test]
    fn text_a_number_or_a_boolean_is_not_called() {
        assert_eq!(
            in_handler("        document.title()\n        window.innerWidth()\n        navigator.onLine()\n        location.href(\"x\")"),
            [
                "4 warning: `title` of the browser's `Document` is text, not a function: read it without `()`",
                "5 warning: `innerWidth` of the browser's `Window` is a number, not a function: read it without `()`",
                "6 warning: `onLine` of the browser's `Navigator` is a boolean, not a function: read it without `()`",
                "7 warning: `href` of the browser's `Location` is text, not a function: read it without `()`",
            ]
        );
        // A function, a handler an attribute holds, and a Quillo function on what a read gave.
        assert_eq!(in_handler("        document.createElement(\"p\")\n        document.body.onclick()\n        out = document.title.upper()"), Vec::<String>::new());
    }

    #[test]
    fn a_member_some_browser_lacks_is_said_once_unless_it_was_tested() {
        const SHARE: &str = " warning: `share` of the browser's `Navigator` is not in Firefox or Android's web view: test for it before this (read, it is null where the page has none)";
        const WORKER: &str = " warning: `serviceWorker` of the browser's `Navigator` is not in iOS's web view: test for it before this (read, it is null where the page has none)";
        const NOTE: &str = " warning: `Notification` is not in Android's web view or iOS's web view: test for it before this (`window.Notification` is null where the page has none)";
        // Called with no test: once, however often.
        assert_eq!(in_handler("        navigator.share({ title: \"x\" })\n        navigator.share({ title: \"y\" })"), [format!("4{}", SHARE)]);
        // Read by itself first, which is the test: in an `if`, in a `let`, in another handler above.
        assert_eq!(in_handler("        if navigator.share != null {\n            navigator.share({ title: \"x\" })\n        }"), Vec::<String>::new());
        assert_eq!(in_handler("        let can = navigator.share != null\n        if can { navigator.share({ title: \"x\" }) }"), Vec::<String>::new());
        assert_eq!(in_handler("        let share = navigator.share\n        out = `${share}`"), Vec::<String>::new());
        // Read of further is no test: said at the first of the chain that is lacking, and not
        // again for what is read of it.
        assert_eq!(in_handler("        navigator.serviceWorker.register(\"/sw.js\")\n        let c = navigator.serviceWorker.controller"), [format!("4{}", WORKER)]);
        assert_eq!(in_handler("        let c = navigator.serviceWorker.controller\n        navigator.serviceWorker.register(\"/sw.js\")"), [format!("4{}", WORKER)]);
        assert_eq!(in_handler("        if navigator.serviceWorker != null {\n            navigator.serviceWorker.register(\"/sw.js\")\n        }"), Vec::<String>::new());
        // A class: by its name, and tested by the window's member of that name.
        assert_eq!(in_handler("        Notification.requestPermission()\n        out = Notification.permission\n        let n = Notification.new(\"x\")"), [format!("4{}", NOTE)]);
        assert_eq!(in_handler("        if window.Notification != null {\n            Notification.requestPermission()\n        }"), Vec::<String>::new());
        assert_eq!(in_handler("        window.Notification.requestPermission()"), [format!("4{}", NOTE)]);
        // What every one of the five has says nothing.
        assert_eq!(in_handler("        navigator.clipboard.writeText(\"x\")\n        localStorage.setItem(\"k\", \"v\")\n        let u = URL.new(\"https://example.org/\")\n        document.querySelector(\"#x\").focus()"), Vec::<String>::new());
    }

    #[test]
    fn a_chain_past_the_longest_read_says_nothing_and_one_within_it_does() {
        let up = |n: usize| format!("        let a = document.body{}.parentNod", ".parentNode".repeat(n));
        assert_eq!(in_handler(&up(1)), ["4 warning: the browser's `Node` has no `parentNod` (did you mean `parentNode`?)"]);
        // (32 members before the last are read, and no more.)
        assert_eq!(in_handler(&up(31)).len(), 1);
        assert_eq!(in_handler(&up(32)), Vec::<String>::new());
        assert_eq!(in_handler(&up(200)), Vec::<String>::new());
        // The same of a name `js` is given: 32 parts are read, and of more nothing is said.
        let named = |n: usize| format!("        let a = js(\"window{}.document\").titel", ".self".repeat(n));
        assert_eq!(in_handler(&named(1)), ["4 warning: the browser's `Document` has no `titel` (did you mean `title`?)"]);
        assert_eq!(in_handler(&named(30)).len(), 1);
        assert_eq!(in_handler(&named(31)), Vec::<String>::new());
        assert_eq!(in_handler(&named(300)), Vec::<String>::new());
        // Many chains in one program: each is read once from its root.
        let many = (0..400).map(|_| "        document.body.parentNode.parentNode.parentNode.parentNode.normalize()").collect::<Vec<_>>().join("\n");
        assert_eq!(in_handler(&many), Vec::<String>::new());
    }

    /// A read of one of the browser's own is told to give null where the browser has none
    /// (`,1`), and a `client` library's name is not: its script did not load.
    #[test]
    fn a_bare_read_is_compiled_to_give_null_where_the_browser_has_none() {
        let mut it = quillo::Interp::new(".");
        it.load_source(
            "client \"/chart.js\" use Chart\ncomponent C() {\n    state out = \"\"\n    <button onclick={() => {\n        let a = navigator.share\n        let b = window.Notification\n        let c = Chart.version\n        let d = document\n        let e = js(\"navigator.share\")\n        out = `${a} ${b} ${c} ${d} ${e}`\n    }}>{out}</button>\n}\nroute GET / = <html><body><C/></body></html>",
            "case.qwe",
        )
        .unwrap_or_else(|e| panic!("{}", e));
        let b = quillo::client::bundle(&it).unwrap_or_else(|e| panic!("{}", e));
        for part in ["B.js_value(\"navigator.share\",1)", "B.js_value(\"window.Notification\",1)", "B.js_value(\"Chart.version\")", "B.js_value(\"document\",1)", "B.js(\"navigator.share\")"] {
            assert!(b.contains(part), "{} is not in the bundle", part);
        }
    }
}

// ---- FEEDBACK124, Q-2017: what a call of the page's costs ----------------------------------------
// (Timed in Chrome, old binary against new: the numbers are in the commit and the report.)

mod q2017_a_call_of_the_pages_costs_less {
    use super::*;

    fn bundle_of(src: &str) -> String {
        let mut it = quillo::Interp::new(".");
        it.load_source(src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        quillo::client::bundle(&it).unwrap_or_else(|e| panic!("{}\n{}", e, src))
    }

    /// `first`, then `let v = <call>` and `out = str(v)`, as a button's handler in a component.
    fn handler(first: &str, call: &str) -> String {
        format!("{}\ncomponent C() {{\n    state out = \"\"\n    <div><button onclick={{() => {{\n        let v = {}\n        out = str(v)\n    }}}}>a</button>{{out}}</div>\n}}\nroute GET / = <html><body><C/></body></html>", first, call)
    }

    /// The program's own part of a bundle: its components, after the runtime.
    fn own(b: &str) -> &str {
        let from = b.find("G[\"C\"]=W.component(").unwrap_or_else(|| panic!("no component in the bundle"));
        &b[from..from + b[from..].find("useHtml()").expect("the end of the components")]
    }

    /// Whether the call in `src`'s component is waited for (`W.waits(... = B.js(...)) ? await ...`).
    #[track_caller]
    fn waited(src: &str) -> bool {
        let b = bundle_of(src);
        let own = own(&b);
        assert!(own.contains("B.js(\""), "no call of the page's in\n{}", own);
        // One or the other, whole: a wait has its test, its `await` and an async function around it.
        let (test, wait, around) = (own.contains("W.waits("), own.contains("await "), own.contains("async"));
        assert!(test == wait && wait == around, "half a wait in\n{}", own);
        test
    }

    #[test]
    fn what_the_table_says_gives_no_promise_is_called_plainly() {
        for call in [
            // The report's case, each way it is written.
            "localStorage.getItem(\"k\")",
            "js(\"localStorage.getItem\", \"k\")",
            "js(localStorage.getItem, \"k\")",
            "window.localStorage.getItem(\"k\")",
            // A number, a boolean, text, nothing, a list.
            "performance.now()",
            "navigator.sendBeacon(\"/x\")",
            "document.body.getAttribute(\"x\")",
            "history.pushState(null, \"\", \"/a\")",
            "window.alert(\"x\")",
            "js(\"alert\", \"x\")",
            "navigator.getGamepads()",
            // One of the browser's interfaces, which may be null: an element, a list of them, a window.
            "document.querySelector(\"#a\")",
            "document.querySelectorAll(\"a\")",
            "document.body.getBoundingClientRect()",
            "window.getComputedStyle(document.body)",
            "window.matchMedia(\"(min-width: 1px)\")",
            "window.open(\"/\")",
            // An object that holds a Promise is not one (`Animation.finished`).
            "document.body.animate([], 5)",
            // A class's and a namespace's own.
            "URL.canParse(\"x\")",
            "js(\"URL.canParse\", \"x\")",
            "AbortSignal.timeout(5)",
            "CSS.escape(\"a b\")",
            // An attribute read by `js`, and a member of an interface below the one the table gives
            // (`document.body` is an HTMLElement; `click` is its own).
            "js(\"document.title\")",
            "js(\"document\")",
            "document.body.click()",
            "window.crypto.randomUUID()",
        ] {
            assert!(!waited(&handler("", call)), "{} is waited for", call);
        }
    }

    #[test]
    fn what_gives_a_promise_or_may_is_waited_for_as_before() {
        for call in [
            // A Promise, the table says.
            "window.fetch(\"/x\")",
            "js(\"fetch\", \"/x\")",
            "js(\"window.fetch\", \"/x\")",
            "navigator.clipboard.writeText(\"x\")",
            "caches.has(\"k\")",
            "Notification.requestPermission()",
            "document.body.requestFullscreen()",
            "navigator.storage.estimate()",
            "js(\"document.fonts.load\", \"12px a\")",
            "window.crypto.subtle.digest(\"SHA-256\", 1)",
            // Not said: anything (`any`), one of several, a function the page was given.
            "window.structuredClone(1)",
            "customElements.get(\"x-a\")",
            "js(\"window.onload\")",
            // Not in the table: a member it has not, a name the window has not, a name of the
            // page's scripts, and a `then` of the page's own.
            "document.quilloNope()",
            "js(\"myLib.go\", 1)",
            "js(\"myLib\")",
            "js(\"then\")",
            "js(\"document.then\")",
            "js(\"document.quilloNope.title\")",
            // A member of an instance asked of the class, and a class's own asked of an instance.
            "js(\"URL.toJSON\")",
            "js(\"location.canParse\", \"x\")",
        ] {
            assert!(waited(&handler("", call)), "{} is not waited for", call);
        }
    }

    #[test]
    fn a_librarys_name_is_its_own_whatever_the_browser_has_by_it() {
        // A script's `performance` or `URL` is that script's: nothing is known of what it gives.
        assert!(waited(&handler("client \"/p.js\" use performance", "performance.now()")));
        assert!(waited(&handler("client \"/p.js\" use URL", "URL.canParse(\"x\")")));
        assert!(waited(&handler("client \"/p.js\" use Chart", "Chart.now()")));
        // Under another name in the program, and by its name on the page written out.
        assert!(waited(&handler("client \"/p.js\" use performance as perf", "perf.now()")));
        assert!(waited(&handler("client \"/p.js\" use performance as perf", "js(\"performance.now\")")));
        assert!(waited(&handler("client \"/p.js\" use performance as perf", "js(\"performance.timeOrigin\")")));
        // A module's export goes by the program's name for it, not on the page: the browser's
        // own of the export's name is still the browser's.
        assert!(waited(&handler("use now as performance with module from /m.js", "performance.now()")));
        assert!(!waited(&handler("use performance as perf with module from /m.js", "window.performance.now()")));
        // Beside a library the browser's own are as they were.
        assert!(!waited(&handler("client \"/p.js\" use Chart", "performance.now()")));
        assert!(!waited(&handler("client \"/p.js\" use Chart", "js(\"performance.now\")")));
    }

    #[test]
    fn a_name_is_followed_no_further_than_the_check_follows_one() {
        // `window.self.self...performance.now`: 32 parts before the last are read, no more.
        let long = |selfs: usize| handler("", &format!("js(\"window{}.performance.now\")", ".self".repeat(selfs)));
        assert!(!waited(&long(0)));
        assert!(!waited(&long(1)));
        assert!(!waited(&long(30)), "32 parts before the last");
        assert!(waited(&long(31)), "33 parts before the last");
        assert!(waited(&long(400)));
    }

    #[test]
    fn a_state_s_first_value_and_a_loop_s_body_wait_only_where_the_call_may() {
        let state = |v: &str| format!("component C() {{\n    state s = {}\n    <p>{{s}}</p>\n}}\nroute GET / = <html><body><C/></body></html>", v);
        assert!(!waited(&state("localStorage.getItem(\"k\")")));
        assert!(waited(&state("caches.has(\"k\")")));
        // Each turn of a loop was a function that waits; with a sure call it is a plain one.
        let looped = |call: &str| handler("", "0").replace("let v = 0", &format!("let v = 0\n        for i in 0..3 {{ {} }}", call));
        assert!(!waited(&looped("localStorage.getItem(`k${i}`)")));
        assert!(!waited(&looped("js(\"localStorage.getItem\", `k${i}`)")));
        assert!(waited(&looped("caches.has(`k${i}`)")));
        // One call that may wait keeps the wait of the whole handler; the sure one beside it has none.
        let b = bundle_of(&handler("", "[localStorage.getItem(\"a\"), caches.has(\"b\")]"));
        let own = own(&b);
        assert!(own.contains("[B.js(\"localStorage.getItem\",\"a\"),(W.waits($t0=B.js(\"caches.has\",\"b\"))?"), "{}", own);
    }

    /// What Node prints for `body` as a function's, compiled for the browser, with `LIB` as the
    /// page's script; None without Node (said, and a failure under `QUILLO_REQUIRE_TOOLS`).
    fn in_node(body: &str) -> Option<String> {
        const LIB: &str = "globalThis.window = globalThis; globalThis.lib = { n: 0, go() { return ++this.n; }, swap() { globalThis.lib.go = () => \"swapped\"; return 1; }, gone() { delete globalThis.lib.go; return 1; }, echo: (s) => s, K: class {}, f: function () { return 1; }, toK() { globalThis.lib.f = class {}; return 1; }, deep: { er: { v: 7, get() { return this.v; } } } };";
        if !support::node_check() {
            support::require("Node 22 or later");
            return None;
        }
        let src = format!("fn __t() {{\n{}\n}}\n", body);
        let mut it = quillo::Interp::new(".");
        it.load_source(&src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        let out = support::node(&format!("{}\n{}", LIB, quillo::client::test_script(&it, "__t").unwrap())).unwrap();
        assert!(out.status.success(), "node failed: {}", String::from_utf8_lossy(&out.stderr));
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    #[test]
    fn a_name_kept_is_still_read_from_the_page_at_every_call() {
        // The same name seven times: its function is called on its own object each time (`this.n`),
        // one put in its place by the page is the one called next, and one taken away is the error
        // value a missing name has always been.
        let Some(said) = in_node(
            "    let out = []\n    for i in range(3) {\n        out = push(out, js(\"lib.go\"))\n    }\n    out = push(out, js(\"lib.swap\"))\n    out = push(out, js(\"lib.go\"))\n    out = push(out, js(\"lib.gone\"))\n    out = push(out, js(\"lib.go\"))\n    out = push(out, js(\"lib.go\"))\n    return out",
        ) else {
            return;
        };
        assert_eq!(said, "[1, 2, 3, 1, \"swapped\", 1, err(\"js: lib.go is not defined on this page\"), err(\"js: lib.go is not defined on this page\")]");
        // One part, three parts, a read, and a name that was never there (asked twice).
        assert_eq!(in_node("    return [js(\"lib.deep.er.get\"), js(\"lib.deep.er.get\"), js(\"lib.deep.er.v\"), js(\"lib.deep.er.v\"), type_of(js(\"lib\")), type_of(js(\"lib\"))]").unwrap(), "[7, 7, 7, 7, \"map\", \"map\"]");
        assert_eq!(
            in_node("    return [1, 2] | map((i) => js(\"lib.deep.nope.get\"))").unwrap(),
            "[err(\"js: lib.deep.nope.get is not defined on this page\"), err(\"js: lib.deep.nope.get is not defined on this page\")]"
        );
    }

    #[test]
    fn a_class_is_told_at_every_call_and_a_function_put_in_its_place_is_asked_again() {
        let Some(said) = in_node("    return [1, 2, 3] | map((i) => js(\"lib.K\") ?? \"stopped\")") else { return };
        assert_eq!(said, "[\"stopped\", \"stopped\", \"stopped\"]");
        assert_eq!(in_node("    return js(\"lib.K\")").unwrap(), "ERROR: lib.K is a class: make one with lib.K.new(...) (or js_new(\"lib.K\", ...))");
        // What was asked of the function `lib.f` is not what is said of the class the page puts there.
        assert_eq!(in_node("    return [js(\"lib.f\"), js(\"lib.f\"), js(\"lib.toK\"), js(\"lib.f\") ?? \"stopped\", js(\"lib.f\") ?? \"stopped\"]").unwrap(), "[1, 1, 1, \"stopped\", \"stopped\"]");
    }

    #[test]
    fn a_script_url_is_refused_however_it_begins() {
        // Refused: any case, spaces and control characters before it, tabs and line ends inside it.
        for (text, scheme) in [
            ("javascript:x", "javascript:"),
            ("JAVASCRIPT:x", "javascript:"),
            ("Javascript:x", "javascript:"),
            ("jAVASCRIPT:x", "javascript:"),
            (" javascript:x", "javascript:"),
            ("\\u{1}javascript:x", "javascript:"),
            ("\\u{0} \\tjavascript:x", "javascript:"),
            ("\\tJaVa\\nScript:x", "javascript:"),
            ("j\\tavascript:x", "javascript:"),
            ("J\\r\\navascript\\t:x", "javascript:"),
            ("javascript:", "javascript:"),
            ("vbscript:x", "vbscript:"),
            ("VBScript:x", "vbscript:"),
            ("Vbscript:x", "vbscript:"),
            ("v\\tbscript:x", "vbscript:"),
            (" \\nvbscript:x", "vbscript:"),
        ] {
            let Some(said) = in_node(&format!("    return js(\"lib.echo\", \"{}\")", text)) else { return };
            assert_eq!(said, format!("ERROR: `js`: lib.echo is not given a {} URL", scheme), "{}", text);
            // In a list too, as text.
            assert_eq!(in_node(&format!("    return js(\"lib.echo\", [\"ok\", \"{}\"])", text)).unwrap(), format!("ERROR: `js`: lib.echo is not given a {} URL", scheme), "{}", text);
        }
        // Not one: handed over as written. One letter, the word without its colon, the word
        // after other text, letters that only look like its first, and text of any script.
        let plain = [
            "", "j", "J", "v", "V", " ", "\\t", "java", "javascript", "vbscript", "javascript :x", "x javascript:x", "xjavascript:x", "https://example.org/?javascript:x", "/javascript:x", "#javascript:x",
            "\\u{a0}javascript:x", "\\u{7f}javascript:x", "\\u{135}avascript:x", "\\u{458}avascript:x", "\\u{56a}bscript:x", "java\\u{17f}cript:x", "\\u{43a}\\u{43b}\\u{44e}\\u{447} \\u{5024} \\u{1f600}", "jar:x", "view-source:x", "0", "-1",
        ];
        let list = plain.iter().map(|t| format!("\"{}\"", t)).collect::<Vec<_>>().join(", ");
        let Some(said) = in_node(&format!("    let xs = [{}]\n    return (xs | map((t) => js(\"lib.echo\", t))) == xs", list)) else { return };
        assert_eq!(said, "true");
        // Not text: a number, a boolean, null.
        assert_eq!(in_node("    return [js(\"lib.echo\", 5), js(\"lib.echo\", true), js(\"lib.echo\", null)]").unwrap(), "[5, true, null]");
    }
}

// ---- FEEDBACK124, step 3: the parser's question of a token compares kinds first -------------------
// (`Parser::at`. The language server's part of step 3 moved the compiler's units so that `Tok`'s
// `==` was a call at each of the parser's questions, 0.7% of a check; the kinds are now compared
// in line. What it answers is the same, which these hold where the token asked of carries a
// value: the smallest int's digits, the one such question the parser asks.)

mod step3_the_parsers_question_of_a_token {
    use super::*;

    /// What `expr` gives on the server, as `repr` writes it, or the error that stopped the load
    /// or the run.
    fn value(expr: &str) -> String {
        let mut it = quillo::Interp::new(".");
        if let Err(e) = it.load_source(&format!("fn __t() {{\n    return {}\n}}\n", expr), "case.qwe") {
            return format!("ERROR: {}", e.msg);
        }
        match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
            Ok(v) | Err(quillo::interp::Ctrl::Return(v)) => v.repr(),
            Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
            Err(_) => "left the function".into(),
        }
    }

    #[test]
    fn a_number_after_a_minus_is_the_smallest_int_only_by_its_own_digits() {
        // The same kind of token with the same value: the smallest int, whole.
        assert_eq!(value("-9223372036854775808"), "-9223372036854775808");
        assert_eq!(value("- 9223372036854775808"), "-9223372036854775808");
        assert_eq!(value("0 - 9223372036854775807 - 1 == -9223372036854775808"), "true");
        // The same kind with another value: a number negated, as it was. One less, one, zero,
        // the largest, and a float and a decimal, which are other kinds.
        assert_eq!(value("-9223372036854775807"), "-9223372036854775807");
        assert_eq!(value("-1"), "-1");
        assert_eq!(value("-0"), "0");
        assert_eq!(value("[-5, - 5, -(5), -(-5), -5.5, -2.50m]"), "[-5, -5, -5, 5, -5.5, -2.50m]");
        assert_eq!(value("-(-9223372036854775807)"), "9223372036854775807");
        // Its digits with no minus, in brackets after one, and past it: still past an int.
        for past in ["9223372036854775808", "-(9223372036854775808)", "-9223372036854775809", "[-9223372036854775808, 9223372036854775808]"] {
            assert!(value(past).contains("is past an int"), "{}: {}", past, value(past));
        }
        // A member read of it is told how it reads.
        assert!(value("-9223372036854775808.abs()").contains("reads as `-(9223372036854775808.f())`"), "{}", value("-9223372036854775808.abs()"));
    }

    #[test]
    fn a_question_of_a_token_with_no_value_is_answered_as_it_was() {
        // A hit and a miss of the same question: `**` is told, `*` multiplies.
        assert!(value("2 ** 3").contains("there is no `**`"), "{}", value("2 ** 3"));
        assert_eq!(value("2 * 3"), "6");
        assert_eq!(value("2 * -3"), "-6");
        // Brackets, commas and braces that are there, and ones that are not.
        assert_eq!(value("[[1, 2], [], [3,],].len()"), "3");
        assert_eq!(value("{ a: { b: [1, { c: 2 }] } }.a.b[1].c"), "2");
        assert!(value("[1, 2").starts_with("ERROR: "), "{}", value("[1, 2"));
        assert!(value("(1 + 2").starts_with("ERROR: "), "{}", value("(1 + 2"));
        // Text of any script between them.
        assert_eq!(value("[\"\u{43a}\u{43b}\u{44e}\u{447}\", \"\u{5024} \u{1f600}\"].len()"), "2");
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
    // The one place that makes a builder gives it Quillo's configuration, each handshake seen
    // (Q-2033: `.tls_config(client())` before it, which this line named).
    let tls = std::fs::read_to_string(src.join("tls.rs")).unwrap();
    assert!(tls.contains("ureq::AgentBuilder::new().tls_connector(seen(client()))"), "src/tls.rs");
    // And no agent is given a configuration that is not seen (Q-2033): `.tls_config(` nowhere,
    // `.tls_connector(` with `tls::seen(` alone. A call out made so would be counted nowhere
    // and its answer would say no `tls`.
    let mut unseen = Vec::new();
    for (file, text) in &files {
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let seen = code.contains(".tls_connector(crate::tls::seen(") || code.contains(".tls_connector(seen(");
            if code.contains(".tls_config(") || (code.contains(".tls_connector(") && !seen) {
                unseen.push(format!("{}:{}: {}", file.strip_prefix(&src).unwrap().display(), i + 1, line.trim()));
            }
        }
    }
    assert_eq!(unseen, Vec::<String>::new(), "an agent whose handshakes are not seen");
    assert!(files.iter().map(|(_, t)| t.matches(".tls_connector(").count()).sum::<usize>() >= 3, "the agents with a certificate of their own are still looked at");
}

// ---- FEEDBACK125, Q-2035: a key or an env file that other users of the machine can read --------

#[cfg(unix)]
mod q2035_secret_files_others_can_read {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    const WORDS: &str = "other users of this machine can read it";

    /// A folder with a script, a certificate and its key (`c.pem`, `k.pem`), the key of `mode`.
    fn folder(name: &str, key_mode: u32) -> PathBuf {
        let d = temp_dir(&format!("f123-130-q2035-{}", name)).canonicalize().unwrap();
        std::fs::write(d.join("main.qwe"), "print(\"ran\")\n").unwrap();
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        std::fs::write(d.join("c.pem"), cert.cert.pem()).unwrap();
        std::fs::write(d.join("k.pem"), cert.signing_key.serialize_pem()).unwrap();
        chmod(&d.join("k.pem"), key_mode);
        d
    }

    fn chmod(p: &Path, mode: u32) {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// `quillo run main.qwe` with `args` in `d`: the exit code, what it printed, what it said.
    fn run(d: &Path, args: &[&str]) -> (Option<i32>, String, String) {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo"))
            .arg("run")
            .arg("main.qwe")
            .args(args)
            .current_dir(d)
            .env_remove("QUILLO_POLICY")
            .env_remove("QUILLO_POLICY_PATH")
            .env_remove("QUILLO_SECRET")
            .env_remove("PORT")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    const TLS: [&str; 4] = ["--tls-cert", "c.pem", "--tls-key", "k.pem"];

    /// Whether the tests' own files are root's: root's file may be read by its group.
    fn as_root(d: &Path) -> bool {
        std::fs::metadata(d).unwrap().uid() == 0
    }

    #[test]
    fn a_tls_key_others_can_read_is_said_at_every_start() {
        // The report's case, 644: said, with the mode and the command that ends it, and the
        // program still runs.
        let d = folder("key-644", 0o644);
        let (code, out, err) = run(&d, &TLS);
        assert_eq!((code, out.as_str()), (Some(0), "ran\n"), "{}", err);
        assert!(err.contains(&format!("quillo: --tls-key k.pem: {} (mode 644); `chmod 600 k.pem` keeps it to its owner (refused under --secure)\n", WORDS)), "{}", err);
        assert_eq!(err.matches(WORDS).count(), 1, "{}", err);
        // Each bit beyond the owner's, alone: the group's or the others', read, write or run.
        for mode in [0o640u32, 0o604, 0o620, 0o602, 0o610, 0o601, 0o660, 0o666, 0o444, 0o440, 0o404, 0o777] {
            if as_root(&d) && mode & 0o037 == 0 {
                continue;
            }
            chmod(&d.join("k.pem"), mode);
            let (_, out, err) = run(&d, &TLS);
            assert!(err.contains(&format!("(mode {:03o}); `chmod 600 k.pem`", mode)) && out == "ran\n", "{:o}: {}", mode, err);
        }
        // The owner's alone, whatever the owner may do with it: nothing.
        for mode in [0o600u32, 0o400, 0o700, 0o500] {
            chmod(&d.join("k.pem"), mode);
            let (code, out, err) = run(&d, &TLS);
            assert!(!err.contains(WORDS) && out == "ran\n" && code == Some(0), "{:o}: {}", mode, err);
        }
    }

    #[test]
    fn the_file_a_link_names_is_the_one_judged() {
        let d = folder("key-link", 0o644);
        std::os::unix::fs::symlink(d.join("k.pem"), d.join("link.pem")).unwrap();
        let args = ["--tls-cert", "c.pem", "--tls-key", "link.pem"];
        let (_, _, err) = run(&d, &args);
        assert!(err.contains(&format!("quillo: --tls-key link.pem: {} (mode 644); `chmod 600 link.pem`", WORDS)), "{}", err);
        chmod(&d.join("k.pem"), 0o600);
        let (_, out, err) = run(&d, &args);
        assert!(!err.contains(WORDS) && out == "ran\n", "{}", err);
    }

    #[test]
    fn an_env_file_others_can_read_is_said_where_others_reach_the_server() {
        let d = folder("env", 0o600);
        std::fs::write(d.join(".env"), "A=1\n").unwrap();
        chmod(&d.join(".env"), 0o644);
        // A developer's own machine (loopback, no proxy): the mode an editor gives says nothing.
        let (code, out, err) = run(&d, &[]);
        assert!(!err.contains(WORDS) && out == "ran\n" && code == Some(0), "{}", err);
        // Behind a proxy, or listening beyond this machine: said once, by its name.
        for reach in [&["--trust-proxy", "127.0.0.1"][..], &["--host", "0.0.0.0", "--plain-http"]] {
            let (code, out, err) = run(&d, reach);
            assert!(err.contains(&format!("quillo: .env: {} (mode 644); `chmod 600 .env` keeps it to its owner (refused under --secure)\n", WORDS)), "{:?}: {}", reach, err);
            assert_eq!((err.matches(WORDS).count(), code, out.as_str()), (1, Some(0), "ran\n"), "{:?}: {}", reach, err);
        }
        // One given by `--env-file` is named as given; one that is the owner's alone says nothing.
        std::fs::write(d.join("settings"), "A=1\n").unwrap();
        chmod(&d.join("settings"), 0o640);
        chmod(&d.join(".env"), 0o600);
        let (_, _, err) = run(&d, &["--trust-proxy", "127.0.0.1", "--env-file", "settings"]);
        if !as_root(&d) {
            assert!(err.contains(&format!("quillo: --env-file settings: {} (mode 640); `chmod 600 settings`", WORDS)), "{}", err);
        }
        chmod(&d.join("settings"), 0o600);
        let (_, out, err) = run(&d, &["--trust-proxy", "127.0.0.1", "--env-file", "settings"]);
        assert!(!err.contains(WORDS) && out == "ran\n", "{}", err);
        let (_, out, err) = run(&d, &["--trust-proxy", "127.0.0.1"]);
        assert!(!err.contains(WORDS) && out == "ran\n", "{}", err);
        // No env file at all: nothing.
        std::fs::remove_file(d.join(".env")).unwrap();
        let (_, out, err) = run(&d, &["--trust-proxy", "127.0.0.1"]);
        assert!(!err.contains(WORDS) && out == "ran\n", "{}", err);
    }

    #[test]
    fn secure_refuses_both_where_others_reach_the_server() {
        let d = folder("secure", 0o644);
        let reach = ["--secure", "--trust-proxy", "127.0.0.1"];
        let with_tls: Vec<&str> = reach.iter().chain(&TLS).copied().collect();
        // The key: refused before anything runs.
        let (code, out, err) = run(&d, &with_tls);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{}", err);
        assert!(err.contains(&format!("quillo: --tls-key k.pem is refused under --secure: {} (mode 644); `chmod 600 k.pem` keeps it to its owner\n", WORDS)), "{}", err);
        // The env file, the key now the owner's alone.
        chmod(&d.join("k.pem"), 0o600);
        std::fs::write(d.join(".env"), "A=1\n").unwrap();
        chmod(&d.join(".env"), 0o644);
        let (code, out, err) = run(&d, &with_tls);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{}", err);
        assert!(err.contains(&format!("quillo: .env is refused under --secure: {} (mode 644); `chmod 600 .env` keeps it to its owner\n", WORDS)), "{}", err);
        // Both the owner's alone: no word of them, and the start goes on to what `--secure`
        // asks next of a server others reach (its quillo.confirmed).
        chmod(&d.join(".env"), 0o600);
        let (_, _, err) = run(&d, &with_tls);
        assert!(!err.contains(WORDS) && err.contains("--secure asks for a complete quillo.confirmed"), "{}", err);
        // On the developer's own machine `--secure` says the key and leaves the env file, as it
        // leaves `--watch` there.
        chmod(&d.join("k.pem"), 0o644);
        chmod(&d.join(".env"), 0o644);
        let (code, out, err) = run(&d, &["--secure", "--tls-cert", "c.pem", "--tls-key", "k.pem"]);
        assert_eq!((code, out.as_str()), (Some(0), "ran\n"), "{}", err);
        assert!(err.contains(&format!("quillo: --tls-key k.pem: {} (mode 644); `chmod 600 k.pem` keeps it to its owner\n", WORDS)), "{}", err);
        assert_eq!(err.matches(WORDS).count(), 1, "{}", err);
        // Said by a policy: the refusal names the file that says it.
        std::fs::write(d.join("p.toml"), "[run]\nsecure = true\n").unwrap();
        let (code, _, err) = run(&d, &["--policy", "p.toml", "--trust-proxy", "127.0.0.1", "--tls-cert", "c.pem", "--tls-key", "k.pem"]);
        assert!(code == Some(2) && err.contains("quillo: --tls-key k.pem is refused under the policy ") && err.contains("(run.secure = true): other users of this machine can read it (mode 644)"), "{}", err);
    }

    #[test]
    fn a_databases_client_key_is_said_once_and_refused_under_secure() {
        let d = folder("db", 0o644);
        let (c, k) = (d.join("c.pem").display().to_string(), d.join("k.pem").display().to_string());
        // No server is at the address: the key is read before the call is made, and each open
        // then fails by its own words.
        for (option, url) in [
            ("sslkey", format!("postgres://u@127.0.0.1:1/x?sslmode=require&sslcert={c}&sslkey={k}")),
            ("ssl_key", format!("mysql://u@127.0.0.1:1/x?require_ssl=true&ssl_cert={c}&ssl_key={k}")),
        ] {
            chmod(&d.join("k.pem"), 0o644);
            std::fs::write(d.join("main.qwe"), format!("print(db.open(\"{url}\"))\nprint(db.open(\"{url}\"))\n")).unwrap();
            let said = format!("{option} {k}: {WORDS} (mode 644); `chmod 600 {k}` keeps it to its owner (refused under --secure)");
            let (_, out, err) = run(&d, &[]);
            assert_eq!(err.matches(&format!("quillo: {said}\n")).count(), 1, "{}: {}", option, err);
            assert_eq!(out.matches("connection refused").count(), 2, "{}: {}", option, out);
            // Under `--secure` each open is refused with the same words, and no call is made.
            let (_, out, err) = run(&d, &["--secure"]);
            assert_eq!(out.matches(&format!("err(\"db: {said}\")")).count(), 2, "{}: {} {}", option, out, err);
            assert!(!out.contains("connection refused") && !err.contains(WORDS), "{}: {} {}", option, out, err);
            // The owner's alone: no word of it, with `--secure` or without.
            chmod(&d.join("k.pem"), 0o600);
            for args in [&[][..], &["--secure"]] {
                let (_, out, err) = run(&d, args);
                assert!(!out.contains(WORDS) && !err.contains(WORDS) && out.matches("connection refused").count() == 2, "{}: {} {}", option, out, err);
            }
        }
    }

    #[test]
    fn roots_file_may_be_read_by_its_group_and_a_missing_file_is_not_judged() {
        // A file of root's that everyone reads (the system's own): judged by root's rule, and
        // open to others.
        let hosts = Path::new("/etc/hosts");
        let m = std::fs::metadata(hosts).unwrap();
        if m.uid() == 0 && m.mode() & 0o004 != 0 {
            assert_eq!(quillo::tls::read_by_others(hosts), Some(m.mode() & 0o777));
        }
        assert_eq!(quillo::tls::read_by_others(Path::new("/no/such/key.pem")), None);
        // The words name the file as it was given, a name that is not ASCII too.
        let d = folder("words", 0o600);
        let odd = d.join("schl\u{fc}ssel \u{1f511}.pem");
        std::fs::write(&odd, "x").unwrap();
        chmod(&odd, 0o604);
        assert_eq!(quillo::tls::read_by_others(&odd), Some(0o604));
        assert_eq!(quillo::tls::read_by_others_words(&odd, 0o604), format!("{} (mode 604); `chmod 600 {}` keeps it to its owner", WORDS, odd.display()));
        assert!(quillo::tls::db_key_private("sslkey", &odd.display().to_string()).is_ok());
        chmod(&odd, 0o600);
        assert_eq!(quillo::tls::read_by_others(&odd), None);
        assert!(quillo::tls::db_key_private("sslkey", &odd.display().to_string()).is_ok());
    }
}

// ---- FEEDBACK126, Q-2050: a form's time has a check ---------------------------------------------
// (Both sides, the server's and the browser's, are compared in tests/runtime_cover_values.rs.)

#[test]
fn q2050_a_posted_time_is_checked_before_date_at() {
    let ev = |src: &str| quillo::eval_str(src).map(|v| v.repr()).map_err(|e| e.to_string());
    // The report's case: a hand-made post of `25:99` stopped the request in `date.at`; the
    // check says false, and the program answers the form.
    assert_eq!(ev(r#"date.valid("25:99", "time")"#).unwrap(), "false");
    assert_eq!(ev(r#"if date.valid("25:99", "time") { date.at("2026-01-01", "25:99", "UTC") } else { "refused" }"#).unwrap(), "\"refused\"");
    assert_eq!(ev(r#"if date.valid("14:30", "time") { date.at("2026-01-01", "14:30", "UTC") } else { "refused" }"#).unwrap(), "\"2026-01-01T14:30:00Z\"");
    // Every minute of a day and every second of an hour is a time; the first past each is not.
    let two = |n: u32| format!("{:02}", n);
    for h in 0..24 {
        for m in 0..60 {
            assert_eq!(ev(&format!("date.valid(\"{}:{}\", \"time\")", two(h), two(m))).unwrap(), "true", "{}:{}", h, m);
        }
    }
    for sec in 0..60 {
        assert_eq!(ev(&format!("date.valid(\"12:00:{}\", \"time\")", two(sec))).unwrap(), "true", "{}", sec);
    }
    assert_eq!(ev(r#"[date.valid("24:00", "time"), date.valid("12:60", "time"), date.valid("12:00:60", "time"), date.valid("-1:00", "time")]"#).unwrap(), "[false, false, false, false]");
    // Hostile text: long, with a NUL, bytes that split a character at the place a `:` is read.
    assert_eq!(ev(r#"[date.valid(repeat("9", 100000), "time"), date.valid("12:3\u{0}", "time"), date.valid("\u{e9}\u{e9}:", "time"), date.valid("1\u{1f511}", "time"), date.valid("12:30:\u{e9}", "time")]"#).unwrap(), "[false, false, false, false, false]");
    // With no kind a time is no date, as before.
    assert_eq!(ev(r#"[date.valid("09:30"), date.valid("09:30:00")]"#).unwrap(), "[false, false]");
    assert!(ev(r#"date.valid("09:30", "hour")"#).unwrap_err().contains("`date.valid` takes \"date\", \"date-time\" or \"time\" as argument 2, got \"hour\""));
}

// ---- FEEDBACK126, Q-2051: a test ended by `?` names its own line --------------------------------

/// `quillo test .` in a folder of `files`: what it printed.
fn tests_said(name: &str, files: &[(&str, &str)]) -> String {
    let app = App::new(name, files);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).args(["test", "."]).current_dir(&app.0).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(std::process::Stdio::null()).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

const Q2051_LIB: &str = "fn rule_from(f: map) -> map ! str {\n    if f.freq != \"month\" {\n        return err(\"Choose how often it comes: gr\u{f6}\u{df}e\")\n    }\n    return f\n}\n\nfn through(f: map) -> map ! str {\n    let r = rule_from(f)?\n    return r\n}\n";
const Q2051_MADE: &str = "made at lib.qwe:3: Choose how often it comes: gr\u{f6}\u{df}e";

/// The lines under `FAIL tests/a.qwe :: <test>` in `said`.
fn failure_of<'a>(said: &'a str, test: &str) -> &'a str {
    let head = format!("FAIL tests/a.qwe :: {}\n", test);
    let rest = said.split(&head).nth(1).unwrap_or_else(|| panic!("no failure of {} in:\n{}", test, said));
    rest.split("\n").next().unwrap().trim()
}

#[test]
fn q2051_a_test_ended_by_its_own_question_mark_names_that_line_first() {
    // The report's program: the line named was the library's `err(...)`, which every test of
    // the function shares.
    let said = tests_said(
        "q2051-report",
        &[
            ("main.qwe", "route GET / = \"x\"\n"),
            ("tests/a.qwe", "fn rule_from(f: map) -> map ! str {\n    if f.freq != \"month\" {\n        return err(\"Choose how often it comes\")\n    }\n    return f\n}\ntest fn refuses_a_bad_rule() {\n    let r = rule_from({ freq: \"hourly\" })?\n    assert_eq(r.freq, \"hourly\")\n}\n"),
        ],
    );
    assert_eq!(failure_of(&said, "refuses_a_bad_rule"), "tests/a.qwe:8: `rule_from(...)` gave an error, made at tests/a.qwe:3: Choose how often it comes", "{}", said);
    assert!(said.contains("test result: FAILED. 0 passed; 1 failed"), "{}", said);
    let tests = "import ../lib.qwe use rule_from, through\n\n\
        test fn second_of_three() {\n    let a = rule_from({ freq: \"month\" })?\n    let b = rule_from({ freq: \"hourly\" })?\n    let c = rule_from({ freq: \"month\" })?\n    assert_eq(a.freq + b.freq + c.freq, \"x\")\n}\n\n\
        test fn through_a_helper() {\n    let r = through({ freq: \"x\" })?\n    assert_eq(r.freq, \"x\")\n}\n\n\
        test fn in_a_block() {\n    for f in [\"month\", \"day\"] {\n        if f != \"\" {\n            let r = rule_from({ freq: f })?\n            assert_eq(r.freq, \"month\")\n        }\n    }\n}\n\n\
        test fn a_name() {\n    let r = rule_from({ freq: \"x\" })\n    let v = r?\n    assert_eq(v, 1)\n}\n\n\
        test fn a_pipe() {\n    let v = ({ freq: \"x\" } | rule_from)?\n    assert_eq(v, 1)\n}\n\n\
        test fn passes() {\n    let r = rule_from({ freq: \"month\" })?\n    assert_eq(r.freq, \"month\")\n}\n";
    let said = tests_said("q2051-own", &[("main.qwe", "import lib.qwe use rule_from, through\n\nroute GET / = \"x\"\n"), ("lib.qwe", Q2051_LIB), ("tests/a.qwe", tests)]);
    // Which of three it was; through a helper's own `?` (the test's line, not the helper's);
    // inside a loop and an `if`; a name that holds the error; a pipe.
    assert_eq!(failure_of(&said, "second_of_three"), format!("tests/a.qwe:5: `rule_from(...)` gave an error, {}", Q2051_MADE), "{}", said);
    assert_eq!(failure_of(&said, "through_a_helper"), format!("tests/a.qwe:11: `through(...)` gave an error, {}", Q2051_MADE), "{}", said);
    assert_eq!(failure_of(&said, "in_a_block"), format!("tests/a.qwe:18: `rule_from(...)` gave an error, {}", Q2051_MADE), "{}", said);
    assert_eq!(failure_of(&said, "a_name"), format!("tests/a.qwe:26: `r` gave an error, {}", Q2051_MADE), "{}", said);
    assert_eq!(failure_of(&said, "a_pipe"), format!("tests/a.qwe:31: `| rule_from` gave an error, {}", Q2051_MADE), "{}", said);
    assert!(said.contains("ok   tests/a.qwe :: passes\n") && said.contains("test result: FAILED. 1 passed; 5 failed"), "{}", said);
}

#[test]
fn q2051_what_no_question_mark_of_the_test_ended_is_said_as_before() {
    let tests = "import ../lib.qwe use rule_from, through\n\n\
        test fn returned_not_tried() {\n    let ok = through({ freq: \"month\" })?\n    assert_eq(ok.freq, \"month\")\n    return through({ freq: \"x\" })\n}\n\n\
        test fn in_a_lambda() {\n    let rs = map([1], (x) => rule_from({ freq: \"x\" }))\n    let more = map([1], (x) => through({ freq: \"x\" }))\n    assert_eq(len(more), 1)\n    return rs[0]\n}\n\n\
        test fn made_here() {\n    let v = err(\"made in the test\")?\n    assert_eq(v, 1)\n}\n\n\
        test fn a_builtin() {\n    let d = date.parse(\"nope\")?\n    assert_eq(d, 1)\n}\n\n\
        test fn an_assert() {\n    let r = rule_from({ freq: \"month\" })?\n    assert_eq(r.freq, \"year\")\n}\n";
    let said = tests_said("q2051-before", &[("main.qwe", "import lib.qwe use rule_from, through\n\nroute GET / = \"x\"\n"), ("lib.qwe", Q2051_LIB), ("tests/a.qwe", tests)]);
    // An error the test returns, after a helper's `?` gave up inside the call: the helper's
    // `?` is not the test's, so no line of the test is claimed.
    assert_eq!(failure_of(&said, "returned_not_tried"), "lib.qwe:3: Choose how often it comes: gr\u{f6}\u{df}e", "{}", said);
    assert_eq!(failure_of(&said, "in_a_lambda"), "lib.qwe:3: Choose how often it comes: gr\u{f6}\u{df}e", "{}", said);
    // Made on the line of the `?` itself, by the program or by a builtin: one place, said once.
    assert_eq!(failure_of(&said, "made_here"), "tests/a.qwe:17: made in the test", "{}", said);
    assert_eq!(failure_of(&said, "a_builtin"), "tests/a.qwe:22: not a date or a date-time: \"nope\"", "{}", said);
    // A failed assert after a `?` that passed names the assert.
    assert!(failure_of(&said, "an_assert").starts_with("tests/a.qwe:28: "), "{}", said);
    assert!(!said.contains("gave an error"), "{}", said);
}

// ---- FEEDBACK127, Q-2073: a path parameter is `name:type`, the rest of the path `rest:path` --

/// `quillo <args>` in `dir`: its exit code, and what it printed (stdout, then stderr).
fn quillo_in(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).args(args).current_dir(dir).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(std::process::Stdio::null()).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn read(dir: &Path, f: &str) -> String {
    std::fs::read_to_string(dir.join(f)).unwrap()
}

const FIX_SAYS: &str = ": `quillo fix` rewrites the program's paths";

#[test]
fn q2073_a_parameter_is_its_name_and_its_type_at_a_request() {
    let app = App::new(
        "q2073-serve",
        &[(
            "main.qwe",
            "route GET /u/id:int = `int ${id + 1} ${type_of(id)}`\n\
             route GET /u/id:str = `text ${id} ${type_of(id)}`\n\
             route GET /f/x:float = `float ${type_of(x)}`\n\
             route GET /d/amount:dec = `dec ${amount + 1}`\n\
             route GET /n/v:num = `num ${type_of(v)}`\n\
             route GET /day/d:date = `day ${d}`\n\
             route GET /@who:str = `profile ${who}`\n\
             route GET /~who:str/x = `home ${who}`\n\
             route GET /users/id = \"the text id\"\n\
             route GET /gr\u{f6}\u{df}e/gr\u{f6}\u{df}e:int = `size ${gr\u{f6}\u{df}e * 2}`\n\
             route GET /int/int:int = `named int ${int}`\n\
             routes /teams/team:int {\n    route GET /m/member:str = `team ${team + 1} ${member}`\n    route GET /files/rest:path = `team ${team} rest ${rest}`\n}\n\
             route GET /files/rest:path = `rest [${rest}]`\n\
             route GET /all:path = `all [${all}]`\n",
        )],
    );
    assert_eq!(app.check(), Vec::<String>::new());
    let s = support::serve(&app.0.join("main.qwe"), &[]);
    let get = |p: &str| {
        let a = support::send(s.port, "GET", p, &[], "");
        format!("{} {}", a.status, a.body)
    };
    // Each type takes what it took as `:id(int)` did, and the next route gets its turn.
    assert_eq!(get("/u/41"), "200 int 42 int");
    assert_eq!(get("/u/-1"), "200 int 0 int");
    assert_eq!(get("/u/05"), "200 text 05 str");
    assert_eq!(get("/u/abc"), "200 text abc str");
    assert_eq!(get("/f/1.5"), "200 float float");
    assert_eq!(get("/f/nan"), "200 all [f/nan]");
    assert_eq!(get("/d/12.50"), "200 dec 13.50");
    assert_eq!(get("/n/3"), "200 num int");
    assert_eq!(get("/n/3.5"), "200 num float");
    assert_eq!(get("/day/2026-11-20"), "200 day 2026-11-20");
    assert_eq!(get("/day/2026-02-30"), "200 all [day/2026-02-30]");
    // After `@` and `~`; `/@` alone has no name.
    assert_eq!(get("/@ann"), "200 profile ann");
    assert_eq!(get("/%40ann"), "200 profile ann");
    assert_eq!(get("/~bo/x"), "200 home bo");
    assert_eq!(get("/@"), "200 all [@]");
    // A piece with no `:` is text: the address `/users/id` and no other.
    assert_eq!(get("/users/id"), "200 the text id");
    assert_eq!(get("/users/7"), "200 all [users/7]");
    // A name in another script, and a name that is a type's.
    assert_eq!(get("/gr%C3%B6%C3%9Fe/21"), "200 size 42");
    assert_eq!(get("/int/5"), "200 named int 5");
    // A group's parameter, and the rest of the path under it and at the root: empty, one piece,
    // several, with a slash kept.
    assert_eq!(get("/teams/6/m/ann"), "200 team 7 ann");
    assert_eq!(get("/teams/6/files/a/b.txt"), "200 team 6 rest a/b.txt");
    assert_eq!(get("/teams/x/m/ann"), "200 all [teams/x/m/ann]");
    assert_eq!(get("/"), "200 all []");
    assert_eq!(get("/files"), "200 rest []");
    assert_eq!(get("/files/a"), "200 rest [a]");
    assert_eq!(get("/files/a/b/c.txt"), "200 rest [a/b/c.txt]");
}

#[test]
fn q2073_the_forms_of_0_9_3_are_errors_that_name_the_rewrite() {
    let was = |path: &str, now: &str, old: &str| {
        let what = if now.ends_with(":path") { "the rest of the path" } else { "a path parameter" };
        let under = if now.ends_with(":path") { "files" } else { "users" };
        says(&format!("route GET {} = 1", path), &[&format!("1 {} is written `{}`, as in `/{}/{}`, not `{}`{}", what, now, under, now, old, FIX_SAYS)]);
    };
    was("/users/:id(int)", "id:int", ":id(int)");
    was("/users/:id", "id:str", ":id");
    was("/x/:a(float)/y", "a:float", ":a(float)");
    was("/x/:a(dec)", "a:dec", ":a(dec)");
    was("/x/:a(num)", "a:num", ":a(num)");
    was("/x/:a(str)", "a:str", ":a(str)");
    was("/x/:a(date)", "a:date", ":a(date)");
    was("/@:name", "@name:str", "@:name");
    was("/~~:name(int)", "~~name:int", "~~:name(int)");
    was("/files/*rest", "rest:path", "*rest");
    was("/files/*", "rest:path", "*");
    was("/*p", "p:path", "*p");
    was("/gr\u{f6}\u{df}e/:gr\u{f6}\u{df}e(int)", "gr\u{f6}\u{df}e:int", ":gr\u{f6}\u{df}e(int)");
    // The first old piece of the line is the one said; a group's path is read the same way.
    says("route GET /a/id:int/:b = 1", &[&format!("1 a path parameter is written `b:str`, as in `/users/b:str`, not `:b`{}", FIX_SAYS)]);
    says("routes /t/:team(int) {\n    route GET / = team\n}", &[&format!("1 a path parameter is written `team:int`, as in `/users/team:int`, not `:team(int)`{}", FIX_SAYS)]);
    says("routes /t {\n    route GET /f/*rest = rest\n}", &[&format!("2 the rest of the path is written `rest:path`, as in `/files/rest:path`, not `*rest`{}", FIX_SAYS)]);
    // What was an error before stays one: a name the body cannot read, the rest not last.
    says("route GET /a/:if = 1", &["1 `if` is no name the route can read: a parameter is named as a variable is, `/users/id:int`"]);
    says("route GET /f/*for = 1", &["1 `for` is no name the route can read: a parameter is named as a variable is, `/users/id:int`"]);
    says("route GET /f/*1 = 1", &["1 `1` is no name the route can read: a parameter is named as a variable is, `/users/id:int`"]);
    says("route GET /a/*rest/more = 1", &["1 `rest:path` takes the rest of the path, so it comes last: nothing can follow it"]);
    says("route GET /a/: = 1", &["1 a path parameter is its name, `:` and its type, as in `/users/id:int`: no name comes after this `:`"]);
}

#[test]
fn q2072_what_other_frameworks_write_names_what_quillo_writes() {
    let one = |path: &str, want: &str| says(&format!("route GET {} = 1", path), &[&format!("1 {}", want)]);
    // The type as Quillo writes it elsewhere, after the old `:`.
    one("/users/:id:int", "a path parameter is written `id:int`, as in `/users/id:int`, not `:id:int`");
    one("/users/:id:integer", "a path parameter is written `id:int`, as in `/users/id:int`, not `:id:integer`");
    one("/users/:id:", "a path parameter is written `id:str`, as in `/users/id:str`, not `:id:`");
    // Express's pattern in parentheses, and a type's name from another language there.
    const NO_PATTERN: &str = "; its type is `int`, `float`, `dec`, `num`, `str` or `date`, and a path takes no pattern";
    one("/users/:id(\\d+)", &format!("a path parameter is written `id:int`, as in `/users/id:int`, not `:id(\\d+)`{}", NO_PATTERN));
    one("/users/:id([0-9]+)", &format!("a path parameter is written `id:int`, as in `/users/id:int`, not `:id([0-9]+)`{}", NO_PATTERN));
    one("/users/:slug([a-z-]+)", &format!("a path parameter is written `slug:str`, as in `/users/slug:str`, not `:slug([a-z-]+)`{}", NO_PATTERN));
    one("/users/:id(integer)", &format!("a path parameter is written `id:int`, as in `/users/id:int`, not `:id(integer)`{}", NO_PATTERN));
    one("/users/:id(int", &format!("a path parameter is written `id:int`, as in `/users/id:int`, not `:id(int`{}", NO_PATTERN));
    // Braces (OpenAPI, ASP.NET Core, FastAPI), angle brackets (Flask, Django), square brackets
    // (Next.js, SvelteKit).
    one("/users/{id}", "a path parameter is written `id:str`, as in `/users/id:str`, not `{id}`");
    one("/users/{id:int}", "a path parameter is written `id:int`, as in `/users/id:int`, not `{id:int}`");
    one("/users/{id:integer}", "a path parameter is written `id:int`, as in `/users/id:int`, not `{id:integer}`");
    one("/users/{id:uuid}", "a path parameter is written `id:str`, as in `/users/id:str`, not `{id:uuid}`");
    one("/users/<int:id>", "a path parameter is written `id:int`, as in `/users/id:int`, not `<int:id>`");
    one("/users/<id>", "a path parameter is written `id:str`, as in `/users/id:str`, not `<id>`");
    one("/files/<path:rest>", "the rest of the path is written `rest:path`, as in `/files/rest:path`, not `<path:rest>`");
    one("/users/[id]", "a path parameter is written `id:str`, as in `/users/id:str`, not `[id]`");
    one("/users/[id=integer]", "a path parameter is written `id:int`, as in `/users/id:int`, not `[id=integer]`");
    one("/files/[...rest]", "the rest of the path is written `rest:path`, as in `/files/rest:path`, not `[...rest]`");
    // Brackets that hold no name are a character the path cannot hold, as before.
    one("/users/<>", "a path cannot hold `<` here");
    one("/users/[id", "a path cannot hold `[` here");
    one("/users/<a.b>", "a path cannot hold `<` here");
    one("/users/(id)", "a path cannot hold `(` here");
    one("/users/${id}", "a path parameter is written `id:str`, as in `/users/id:str`, not `${id}`");
    one("/@{name}", "a path parameter is written `@name:str`, as in `/users/@name:str`, not `@{name}`");
    // The new form written almost right.
    const TYPES: &str = "which is `int`, `float`, `dec`, `num`, `str`, `date`, or `path` for the rest of the path";
    one("/users/id:integer", &format!("`integer` is no type of a path parameter, {}: write `id:int`", TYPES));
    one("/users/id:string", &format!("`string` is no type of a path parameter, {}: write `id:str`", TYPES));
    one("/users/id:bool", &format!("`bool` is no type of a path parameter, {}", TYPES));
    one("/users/id:Int", &format!("`Int` is no type of a path parameter, {}: write `id:int`", TYPES));
    one("/users/id: int", "a path parameter's type comes right after its `:`, with no space: `id:int`, `id:str` (`int`, `float`, `dec`, `num`, `str`, `date`, or `path` for the rest of the path)");
    one("/users/id:", "a path parameter's type comes right after its `:`, with no space: `id:int`, `id:str` (`int`, `float`, `dec`, `num`, `str`, `date`, or `path` for the rest of the path)");
    one("/user-id:int", "`user-id` is no name the route can read: a parameter is a piece of its own, named as a variable is, `/users/id:int` (after `@` or `~` at most)");
    one("/v1.id:int", "`v1.id` is no name the route can read: a parameter is a piece of its own, named as a variable is, `/users/id:int` (after `@` or `~` at most)");
    one("/a@b:int", "`a@b` is no name the route can read: a parameter is a piece of its own, named as a variable is, `/users/id:int` (after `@` or `~` at most)");
    one("/a/if:int", "`if` is no name the route can read: a parameter is named as a variable is, `/users/id:int`");
    one("/a/1st:int", "`1st` is no name the route can read: a parameter is named as a variable is, `/users/id:int`");
    one("/a/id:int.csv", "a path cannot hold `.` here");
    one("/a/id:int:int", "a path cannot hold `:` here: a parameter is a piece of its own, `/a/b:int`");
    one("/a/id:int(5)", "a path cannot hold `(` here");
    one("/a/rest:path/more", "`rest:path` takes the rest of the path, so it comes last: nothing can follow it");
    one("/a/@rest:path", "`rest:path` takes whole pieces of the path, so nothing comes before its name: `/rest:path`");
    one("/a/id:int/id:str", "path parameter `id` appears twice");
    says("routes /docs/rest:path {\n    route GET /edit = 1\n}", &["2 `rest:path` takes the rest of the path, so it comes last: a route in this group can add nothing after it; give the group no rest, and each route its own (`route GET /edit/rest:path`)"]);
    // Right after the root, `{json}` is a request pattern, as it always was.
    clean("route POST / {json} = json");
}

#[test]
fn q2073_a_route_is_shown_as_its_path_is_written() {
    // The warning of a route an earlier one takes first names both as they are written.
    let said = diags("route GET /a/x:str = x\nroute GET /a/x:int = x\nroute GET /f/rest:path = rest\nroute GET /f/@who:str = who");
    assert_eq!(said, ["2 warning: this route is never reached: `GET /a/x:str` (line 1) takes every request it would", "4 warning: this route is never reached: `GET /f/rest:path` (line 3) takes every request it would"]);
    assert!(!said.iter().any(|d| d.contains("/:") || d.contains("/*")), "{:?}", said);
    // A `str` parameter in arithmetic is still told that it is text, with the type to write.
    says("route GET /a/id:str = id + 1", &["1 warning: `id` is text from the path, so this does not add numbers: write `id:int` in the path to work with it as a number"]);
    clean("route GET /a/id:int = id + 1");
    // A tag after the path: the hint writes the path as it is written.
    says("route GET /c/code:str/n:int/rest:path writes = 1", &["1 `writes` comes after `route`, before the method: `route writes GET /c/code:str/n:int/rest:path ...`"]);
    // A link to no route names the nearest as its path writes it.
    says(
        "route GET /trails/id:int = <a href=\"/trails/abc\">x</a>\nroute GET /u/@who:str = who",
        &["1 warning: no route answers `/trails/abc`, so this link is a 404 (did you mean `/trails/id:int`?)"],
    );
    // `quillo build` lists each route by it.
    let app = App::new("q2073-build", &[("main.qwe", "route GET /notes/id:int/rest:path = `${id} ${rest}`\nroute GET /@who:str = who\n")]);
    let (code, said) = quillo_in(&app.0, &["build", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("  GET /notes/id:int/rest:path "), "{}", said);
    assert!(said.contains("  GET /@who:str "), "{}", said);
}

#[test]
fn q2073_quillo_fix_writes_each_file_s_paths_as_they_are_now() {
    let main = "\u{feff}import lib/more.qwe use extra\r\n// route GET /c/:id = 1\r\nroute GET /users/:id(int)/posts/:slug = `${id} ${slug} /x/:id ${extra()}`\r\nroute GET /@:name = name + \"/:name\"\r\nroutes writes /t/:team(int) {\r\n    route GET /f/*rest = `${team} ${rest}`\r\n    route offline GET /\u{e9}/:gr\u{f6}\u{df}e(float) = gr\u{f6}\u{df}e\r\n}\r\nroute GET /new/id:int = id\r\nroute GET /all/* = rest\r\nmount /blog = \"blog/main.qwe\"\r\nlet s = \"route GET /s/:id = 1\"\r\n";
    let app = App::new(
        "q2073-fix",
        &[("main.qwe", main), ("lib/more.qwe", "fn extra() -> int = 1\nroute GET /lib/:x(date) = x\n"), ("blog/main.qwe", "route GET /post/:slug = slug\nroute GET /rest/*rest = rest\n")],
    );
    let (code, said) = quillo_in(&app.0, &["check", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("main.qwe:3: error: a path parameter is written `id:int`"), "{}", said);
    let (code, said) = quillo_in(&app.0, &["fix", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    // The mark first, the line ends, the comment and the texts as they were; every piece in its
    // place, a group's and a tagged route's too, and one written as it is now left alone.
    assert_eq!(
        read(&app.0, "main.qwe"),
        "\u{feff}import lib/more.qwe use extra\r\n// route GET /c/:id = 1\r\nroute GET /users/id:int/posts/slug:str = `${id} ${slug} /x/:id ${extra()}`\r\nroute GET /@name:str = name + \"/:name\"\r\nroutes writes /t/team:int {\r\n    route GET /f/rest:path = `${team} ${rest}`\r\n    route offline GET /\u{e9}/gr\u{f6}\u{df}e:float = gr\u{f6}\u{df}e\r\n}\r\nroute GET /new/id:int = id\r\nroute GET /all/rest:path = rest\r\nmount /blog = \"blog/main.qwe\"\r\nlet s = \"route GET /s/:id = 1\"\r\n"
    );
    // A file it takes names from, and the program it mounts.
    assert_eq!(read(&app.0, "lib/more.qwe"), "fn extra() -> int = 1\nroute GET /lib/x:date = x\n");
    assert_eq!(read(&app.0, "blog/main.qwe"), "route GET /post/slug:str = slug\nroute GET /rest/rest:path = rest\n");
    for line in ["main.qwe:3: id:int (was :id(int))", "main.qwe:3: slug:str (was :slug)", "main.qwe:4: @name:str (was @:name)", "main.qwe:5: team:int (was :team(int))", "main.qwe:6: rest:path (was *rest)", "main.qwe:10: rest:path (was *)", "more.qwe:2: x:date (was :x(date))", "main.qwe:1: slug:str (was :slug)", "main.qwe:2: rest:path (was *rest)"] {
        assert!(said.lines().any(|l| l.ends_with(line)), "{:?} in:\n{}", line, said);
    }
    assert_eq!(said.lines().count(), 10, "{}", said);
    // The program checks now, and a second fix has nothing to write.
    let (code, said) = quillo_in(&app.0, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(!said.contains("error"), "{}", said);
    let (code, said) = quillo_in(&app.0, &["fix", "main.qwe"]);
    assert_eq!((code, said.trim()), (Some(0), "main.qwe: nothing to fix"));
}

#[test]
fn q2073_quillo_fix_writes_the_paths_where_another_error_is_left_and_its_imports_with_them() {
    // Another error in the program: the paths are written, the error said, and which is left.
    let app = App::new("q2073-fix-left", &[("main.qwe", "route GET /a/:id = id\nroute GET /z/:n(int) = nowhere\n")]);
    let (code, said) = quillo_in(&app.0, &["fix", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert_eq!(said.trim(), "quillo: main.qwe:2: unknown name `nowhere`\n(2 path pieces are written as paths are now, in main.qwe; this error is what is left)");
    assert_eq!(read(&app.0, "main.qwe"), "route GET /a/id:str = id\nroute GET /z/n:int = nowhere\n");
    // One piece, said as one.
    let app = App::new("q2073-fix-one", &[("main.qwe", "route GET /a/*p = nowhere\n")]);
    let (_, said) = quillo_in(&app.0, &["fix", "main.qwe"]);
    assert!(said.contains("(1 path piece is written as paths are now, in main.qwe; this error is what is left)"), "{}", said);
    // A file with old paths and a name it uses and does not take: the import and the paths, in
    // one text, written once.
    let app = App::new(
        "q2073-fix-import",
        &[("main.qwe", "import lib/a.qwe use one\nroute GET /a/:id = one() + two(id)\n"), ("lib/a.qwe", "fn one() -> str = \"1\"\nfn two(s: str) -> str = s\nroute GET /k/:k(int) = `${k}`\n")],
    );
    let (code, said) = quillo_in(&app.0, &["fix", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    let now = read(&app.0, "main.qwe");
    assert!(now.contains("route GET /a/id:str = one() + two(id)\n"), "{}", now);
    assert!(now.contains("two"), "{}", now);
    assert!(now.lines().any(|l| l.starts_with("import lib/a.qwe use ") && l.contains("two")), "{}", now);
    assert_eq!(read(&app.0, "lib/a.qwe"), "fn one() -> str = \"1\"\nfn two(s: str) -> str = s\nroute GET /k/k:int = `${k}`\n");
    let (code, said) = quillo_in(&app.0, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
}

#[test]
fn q2073_a_confirmed_file_written_before_names_the_same_routes() {
    // As 0.9.3 wrote a taken file's routes, read as their paths are written now; what is
    // written now, a `server fn`, a mount and a path with no parameter are as they were.
    let c = quillo::confirm::parse("[\"lib/a.qwe\"]\nroutes = [\"GET /export/:id(int)\", \"GET /u/:name\", \"GET /f/*rest\", \"ANY /*\", \"GET /@:who/x\", \"GET /~~:who(str)\", \"POST /new/id:int\", \"GET /files/rest:path\", \"server fn export\", \"mount /blog\", \"GET /plain/path\", \"GET /\"]\n").unwrap();
    let routes: Vec<&str> = c.get("lib/a.qwe").unwrap().routes.keys().map(String::as_str).collect();
    let mut want = vec!["GET /export/id:int", "GET /u/name:str", "GET /f/rest:path", "ANY /rest:path", "GET /@who:str/x", "GET /~~who:str", "POST /new/id:int", "GET /files/rest:path", "server fn export", "mount /blog", "GET /plain/path", "GET /"];
    want.sort();
    assert_eq!(routes, want);
    // At a start: the route a file was confirmed for before is served after its path is
    // rewritten, and one it was not confirmed for is not.
    let lib = "fn helper() -> str = \"h\"\nroute GET /export/id:int = `export ${id}`\nroute GET /other/id:int = `other ${id}`\n";
    let app = App::new("q2073-confirmed", &[("main.qwe", "import lib/a.qwe use helper\nroute GET / = helper()\n"), ("lib/a.qwe", lib), ("quillo.confirmed", "[\"lib/a.qwe\"]\nroutes = [\"GET /export/:id(int)\"]\n")]);
    let s = support::serve(&app.0.join("main.qwe"), &[]);
    assert_eq!(support::send(s.port, "GET", "/export/5", &[], "").body, "export 5");
    assert_eq!(support::send(s.port, "GET", "/other/5", &[], "").status, 404);
    assert_eq!(support::send(s.port, "GET", "/", &[], "").body, "h");
}

// ---- FEEDBACK127, Q-2071: text compared with a number ----------------------------------------

#[test]
fn q2071_text_compared_with_a_number_by_equals_is_said() {
    const TEXT: &str = ", or compare it with a text";
    // The report's first case, each side, each number, and `!=`.
    says("fn f(s: str) -> bool = s == 5", &[&format!("1 warning: this `==` compares text with a number, so it is never true: `s` is text, make a number of it first (`int(s)`){}", TEXT)]);
    says("fn f(s: str) -> bool = 5.5 != s", &[&format!("1 warning: this `!=` compares text with a number, so it is always true: `s` is text, make a number of it first (`float(s)`){}", TEXT)]);
    says("fn f(s: str) -> bool = s == 1.50m", &[&format!("1 warning: this `==` compares text with a number, so it is never true: `s` is text, make a number of it first (`dec(s)`){}", TEXT)]);
    says("fn f(s: str, n: num) -> bool = n == s", &[&format!("1 warning: this `==` compares text with a number, so it is never true: `s` is text, make a number of it first (`float(s)`){}", TEXT)]);
    // A text written out, a field, and one side that may be null.
    says("fn f() -> bool = \"5\" == 5", &[&format!("1 warning: this `==` compares text with a number, so it is never true: make a number of the text first (`int(...)`){}", TEXT)]);
    says("fn f(m: { age: str }) -> bool = m.age == 18", &[&format!("1 warning: this `==` compares text with a number, so it is never true: `m.age` is text, make a number of it first (`int(m.age)`){}", TEXT)]);
    says("fn f(s: str?, n: int) -> bool = s == n", &[&format!("1 warning: this `==` compares text with a number, so it is never true: `s` is text, make a number of it first (`int(s)`){}", TEXT)]);
    // A route's `str` parameter is told its type; a query's field, and a local of the
    // parameter's name, as any other text.
    says("route GET /a/id:str = id == 1 ? \"one\" : \"not one\"", &["1 warning: this `==` compares text with a number, so it is never true: `id` is text from the path, write `id:int` in the path to have a number, or compare it with a text"]);
    says("route GET /a/@id:str = id != 1.5 ? \"one\" : \"not one\"", &["1 warning: this `!=` compares text with a number, so it is always true: `id` is text from the path, write `id:float` in the path to have a number, or compare it with a text"]);
    says("route GET /q ? { page: str } = page == 2", &[&format!("1 warning: this `==` compares text with a number, so it is never true: `page` is text, make a number of it first (`int(page)`){}", TEXT)]);
    says("route GET /a/id:str {\n    let n = len(id)\n    for id in [\"a\"] {\n        print(id == n)\n    }\n    return \"x\"\n}", &[&format!("4 warning: this `==` compares text with a number, so it is never true: `id` is text, make a number of it first (`int(id)`){}", TEXT)]);
    // What can be true says nothing: the same kinds, a value not known, both sides maybe null,
    // a typed parameter.
    clean("fn f(s: str, n: int, a) -> bool = s == \"5\" && n == 5 && a == 5 && s == a && n == 5.0 && n != 2.5m");
    clean("fn f(s: str?, n: int?) -> bool = s == n || s != n");
    clean("fn f(a, b) -> bool = a == b");
    clean("route GET /j/id:int = id == 1 ? \"one\" : \"not one\"");
    clean("route GET /j/id:str {\n    let f = (id) => id == 1\n    return f(2) ? \"a\" : \"b\"\n}");
}

#[test]
fn q2071_text_looked_for_among_numbers_is_said() {
    says("fn f(s: str) -> bool = contains([1, 2, 3], s)", &["1 warning: `contains` looks for text in a list of numbers, so it is never there: `s` is text, make a number of it first (`int(s)`)"]);
    says("fn f(s: str) -> bool = [1.5, 2.5] | contains(s)", &["1 warning: `contains` looks for text in a list of numbers, so it is never there: `s` is text, make a number of it first (`float(s)`)"]);
    says("fn f(s: str) = index_of([1, 2], s)", &["1 warning: `index_of` looks for text in a list of numbers, so it gives null every time: `s` is text, make a number of it first (`int(s)`)"]);
    says("fn f(n: int) = index_of([\"a\", \"b\"], n)", &["1 warning: `index_of` looks for a number in a list of texts, so it gives null every time: look for its text (`str(...)`), or make the list one of numbers"]);
    says("fn f(n: dec) -> bool = contains([\"a\"], n)", &["1 warning: `contains` looks for a number in a list of texts, so it is never there: look for its text (`str(...)`), or make the list one of numbers"]);
    says("route GET /h/id:str = contains([1, 2, 3], id) ? \"in\" : \"out\"", &["1 warning: `contains` looks for text in a list of numbers, so it is never there: `id` is text from the path, write `id:int` in the path to have a number"]);
    says("fn f(xs: list<int>, s: str) -> bool = xs | contains(s)", &["1 warning: `contains` looks for text in a list of numbers, so it is never there: `s` is text, make a number of it first (`int(s)`)"]);
    // A list of both, an empty one, a list not known, a text searched, what may be null, and
    // the right kinds.
    clean("fn f(s: str) -> bool = contains([1, \"a\"], s)");
    clean("fn f(s: str) -> bool = contains([], s)");
    clean("fn f(xs, s: str) -> bool = contains(xs, s)");
    clean("fn f(s: str) -> bool = contains(\"abc\", s)");
    clean("fn f(s: str?) -> bool = contains([1, 2], s)");
    clean("fn f(s: str, n: int) -> bool = contains([\"a\"], s) && contains([1], n) && index_of([1.5], n) != null");
}

#[test]
fn q2071_an_arm_of_numbers_given_text_is_said() {
    const ARMS: &str = ", or write the arm's values as texts";
    says("fn f(s: str) -> str = match s { 1 => \"one\", _ => \"other\" }", &[&format!("1 warning: this arm never matches: the value is text, and the arm's is a number: `s` is text, make a number of it first (`int(s)`){}", ARMS)]);
    says("fn f(s: str) -> str = match s {\n    1 | 2 => \"low\",\n    2.5 if s != \"\" => \"half\",\n    \"x\" => \"x\",\n    _ => \"other\"\n}", &[
        &format!("2 warning: this arm never matches: the value is text, and the arm's is a number: `s` is text, make a number of it first (`int(s)`){}", ARMS),
        &format!("3 warning: this arm never matches: the value is text, and the arm's is a number: `s` is text, make a number of it first (`float(s)`){}", ARMS),
    ]);
    says("route GET /i/id:str = match id { 1 => \"one\", _ => \"other\" }", &["1 warning: this arm never matches: the value is text, and the arm's is a number: `id` is text from the path, write `id:int` in the path to have a number, or write the arm's values as texts"]);
    says("fn f(n: int) -> str = match n { \"a\" | \"b\" => \"t\", 1 => \"n\", _ => \"o\" }", &["1 warning: this arm never matches: the value is a number, and the arm's is text: write the number's text in the arm, or make a text of the value first (`str(...)`)"]);
    // An arm of both, a value that may be null or is not known, and the right kinds.
    clean("fn f(s: str) -> str = match s { 1 | \"a\" => \"x\", _ => \"o\" }");
    clean("fn f(s: str?) -> str = match s { 1 => \"x\", _ => \"o\" }");
    clean("fn f(a) -> str = match a { 1 => \"x\", \"a\" => \"y\", _ => \"o\" }");
    clean("fn f(s: str, n: float) -> str = match s { \"1\" => match n { 1 => \"x\", 2.5 => \"y\", _ => \"z\" }, _ => \"o\" }");
    // Two values written out that differ are said as they were.
    says("fn f() -> str = match \"1\" { 1 => \"x\", _ => \"o\" }", &["1 warning: this arm never matches: the value it is given is another"]);
}

/// What the warnings say is what a run does: each form they name is never equal.
#[test]
fn q2071_what_is_warned_is_never_equal_at_a_run() {
    let lib = "fn eq(s: str) -> bool = s == 5\nfn ne(s: str) -> bool = s != 5\nfn eqd(s: str) -> bool = s == 1.5m\nfn among(s: str) -> bool = contains([1, 5], s)\nfn at(s: str) = index_of([1, 5], s)\nfn at_text(n: int) = index_of([\"1\", \"5\"], n)\nfn arm(s: str) -> str = match s { 5 => \"number\", \"5\" => \"text\", _ => \"other\" }\nfn arm_n(n: int) -> str = match n { \"5\" => \"text\", 5 => \"number\", _ => \"other\" }\nfn arm_d(s: str) -> str = match s { 1.5m => \"number\", _ => \"other\" }\n";
    let tests = "import \"../main.qwe\" use eq, ne, eqd, among, at, at_text, arm, arm_n, arm_d\ntest fn all() {\n    assert_eq(eq(\"5\"), false)\n    assert_eq(ne(\"5\"), true)\n    assert_eq(eqd(\"1.5\"), false)\n    assert_eq(among(\"5\"), false)\n    assert_eq(at(\"5\"), null)\n    assert_eq(at_text(5), null)\n    assert_eq(arm(\"5\"), \"text\")\n    assert_eq(arm_n(5), \"number\")\n    assert_eq(arm_d(\"1.5\"), \"other\")\n}\n";
    let said = tests_said("q2071-run", &[("main.qwe", lib), ("tests/a.qwe", tests)]);
    assert!(said.contains("ok   tests/a.qwe :: all") && said.contains("1 passed; 0 failed"), "{}", said);
    // And each of the nine is warned, the decimal arm with its own type.
    assert_eq!(said.matches("warning: ").count(), 9, "{}", said);
    assert!(said.contains("main.qwe:9: warning: this arm never matches: the value is text, and the arm's is a number: `s` is text, make a number of it first (`dec(s)`), or write the arm's values as texts"), "{}", said);
}

#[test]
fn q2073_a_piece_of_the_path_read_as_a_name_is_told_it_is_text() {
    says("route GET /users/id = id", &["1 unknown name `id`: the path's piece `id` is text; a parameter is written `id:int` or `id:str`"]);
    says("routes /t/team {\n    route GET /x = team\n}", &["2 unknown name `team`: the path's piece `team` is text; a parameter is written `team:int` or `team:str`"]);
    says("route GET /gr\u{f6}\u{df}e/n:int = gr\u{f6}\u{df}e", &["1 unknown name `gr\u{f6}\u{df}e`: the path's piece `gr\u{f6}\u{df}e` is text; a parameter is written `gr\u{f6}\u{df}e:int` or `gr\u{f6}\u{df}e:str`"]);
    // Another name, a piece that is no name, and the same name outside the route, are as before.
    let said = diags("route GET /users/id = idx\nroute GET /v1.2/x = v1\nroute GET /k/id = 1\nfn after() = id");
    assert_eq!(said.len(), 3, "{:?}", said);
    assert!(said.iter().all(|d| d.contains("unknown name") && !d.contains("the path's piece")), "{:?}", said);
    // A parameter of that name is one: nothing to say.
    clean("route GET /users/id:int = id");
}

// ---- FEEDBACK128, Q-2090: the typed arrays and the page's other names are browser globals -------

/// A component whose mount runs each of `lines`.
fn mounts(lines: &[String]) -> String {
    format!("component C() {{\n    <p onmount={{(el) => {{\n{}\n    }}}}></p>\n}}\n\nroute GET / = <html><body><C/></body></html>", lines.iter().map(|l| format!("        {}", l)).collect::<Vec<_>>().join("\n"))
}

#[test]
fn q2090_the_typed_arrays_and_the_graphics_and_audio_classes_are_not_warned() {
    // The report's program: WebGL's vertices and indices.
    clean(&mounts(&["let verts = js_new(\"Float32Array\", [0.0, 1.0, 2.0])".into(), "let tris = js_new(\"Uint32Array\", [0, 1, 2])".into(), "let small = js_new(\"Uint16Array\", [0, 1, 2])".into(), "let pixels = js_new(\"Uint8ClampedArray\", 4)".into(), "el.dataset.sizes = `${verts.length} ${tris.length} ${small.length} ${pixels.length}`".into()]));
    // Every name of the list, through `js` and through `js_new`, alone and as a path's start.
    let all = quillo::check::BROWSER_GLOBALS;
    for form in ["js(\"{}\")", "js_new(\"{}\")", "js(\"{}.x\")"] {
        let said = diags(&mounts(&all.iter().map(|n| form.replace("{}", n)).collect::<Vec<_>>()));
        let globals: Vec<&String> = said.iter().filter(|d| d.contains("browser global")).collect();
        assert!(globals.is_empty(), "{:?}", globals);
    }
    // The ones that sat near a listed name and were warned, each by its name.
    for n in ["Float32Array", "Float16Array", "Uint32Array", "Uint16Array", "Int16Array", "Int8Array", "Uint8ClampedArray", "BigInt64Array", "BigUint64Array", "WebGL2RenderingContext", "OffscreenCanvas", "AudioContext", "ImageData", "Path2D", "WeakRef", "Text", "Cache", "top", "parent", "name", "scrollX", "scrollY", "screenX", "screenY", "navigation", "Infinity", "NaN"] {
        assert!(all.contains(&n), "{}", n);
    }
    // None that `js` refuses as text run as code, or that reaches around it: the list is what
    // completion offers.
    for n in ["eval", "Function", "setTimeout", "setInterval", "Reflect", "Proxy", "WebAssembly"] {
        assert!(!all.contains(&n), "{}", n);
    }
    // No name twice, and none that is a module of Quillo's (`js(math.x)` is the module's).
    let mut seen = std::collections::HashSet::new();
    for n in all {
        assert!(seen.insert(n), "`{}` is in the list twice", n);
        assert!(*n == "crypto" || !quillo::check::MODULES.contains(n), "`{}` is a module", n);
    }
}

#[test]
fn q2090_a_name_near_one_of_them_is_still_asked_about() {
    let said = diags(&mounts(&["js(\"Flaot32Array\")".into(), "js_new(\"Float32Arr\", 4)".into(), "js(\"AudioContex\")".into(), "js_new(\"Uint8ClampedArry\", 4)".into(), "js(\"myLib.go\")".into(), "js(\"gr\u{f6}\u{df}e.x\")".into()]));
    assert_eq!(
        said,
        [
            "3 warning: `js`: `Flaot32Array` is not a standard browser global (did you mean `Float32Array`?)",
            "4 warning: `js_new`: `Float32Arr` is not a standard browser global (did you mean `Float32Array`?)",
            "5 warning: `js`: `AudioContex` is not a standard browser global (did you mean `AudioContext`?)",
            "6 warning: `js_new`: `Uint8ClampedArry` is not a standard browser global (did you mean `Uint8ClampedArray`?)",
        ]
    );
}

// ---- FEEDBACK128, Q-2092: a pipe into a number says what `|` is ---------------------------------

mod q2092_a_pipe_into_a_number {
    use super::support;
    use quillo::Interp;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn loaded(src: &str) -> Interp {
        let mut it = Interp::new(".");
        it.load_source(src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        it
    }

    /// What the server's `__t` gives, as `repr` writes it, or "ERROR: ...".
    fn server_of(it: &mut Interp) -> String {
        match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
            Ok(v) | Err(quillo::interp::Ctrl::Return(v)) => v.repr(),
            Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
            Err(quillo::interp::Ctrl::Reply(_)) => "REPLY".into(),
        }
    }

    /// What Node prints running `__t` compiled for the browser, under a deadline.
    fn browser_of(it: &Interp) -> String {
        let js = quillo::client::test_script(it, "__t").unwrap_or_else(|e| panic!("{}", e));
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let file = support::temp_dir(&format!("f123-130-node-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst))).join("t.cjs");
        std::fs::write(&file, js).unwrap();
        let mut child = Command::new("node").arg(&file).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("node passed its deadline");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let out = child.wait_with_output().unwrap();
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "node failed: {}", said);
        said.trim().to_string()
    }

    /// The server says `server` and the browser `browser` for `body` as a function's, after
    /// `defs`. Without Node, which is said (and fails the test under `QUILLO_REQUIRE_TOOLS`),
    /// only the server's half is run.
    #[track_caller]
    fn each(defs: &str, body: &str, server: &str, browser: &str) {
        let mut it = loaded(&format!("{}\nfn __t() {{\n{}\n}}\n", defs, body));
        assert_eq!(server_of(&mut it), server, "server\n{}", body);
        if !support::node_check() {
            eprintln!("this test needs Node 22+ for the browser's half; only the server's was run");
            return;
        }
        assert_eq!(browser_of(&it), browser, "browser\n{}", body);
    }

    const PIPE: &str = "ERROR: `|` passes a value into a function, `x | f`, and ";
    const GIVEN: &str = "what it is passed into is ";
    const BITS: &str = ": for bits, `bit.or(a, b)`; for or, `||`";
    const F: &str = "fn f(a, b) = a | b";

    /// The server names what is written on the right (`b`); the browser has the value alone.
    #[track_caller]
    fn piped(defs: &str, body: &str, name: &str, what: &str) {
        let server = if name.is_empty() { format!("{}{}{}", PIPE, GIVEN, what) } else { format!("{}`{}` is {}", PIPE, name, what) };
        each(defs, body, &server, &format!("{}{}{}", PIPE, GIVEN, what));
    }

    #[test]
    fn two_ints_are_told_of_bit_or() {
        // The report's case: two fields of an object no type is known of, as WebGL's
        // `gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT`.
        piped("", "let gl = json.parse(\"{\\\"COLOR\\\": 16384, \\\"DEPTH\\\": 256}\")\n    return gl.COLOR | gl.DEPTH", "gl.DEPTH", &format!("int 256{}", BITS));
        piped(F, "return f(1, 2)", "b", &format!("int 2{}", BITS));
        piped("", "let v = json.parse(\"[1, 2]\")\n    return v[0] | v[1]", "", &format!("int 2{}", BITS));
        // The ints at their ends, a name in another script, and a name too long to repeat.
        piped(F, "return f(1, -1)", "b", &format!("int -1{}", BITS));
        piped(F, "return f(0, 0)", "b", &format!("int 0{}", BITS));
        piped(F, "return f(1, 9007199254740993)", "b", &format!("int 9007199254740993{}", BITS));
        piped("fn f(a, gr\u{f6}\u{df}e) = a | gr\u{f6}\u{df}e", "return f(1, 2)", "gr\u{f6}\u{df}e", &format!("int 2{}", BITS));
        piped("", "let m = json.parse(\"{\\\"a_name_that_runs_on_past_forty_letters_in_all\\\": 2}\")\n    return 1 | m.a_name_that_runs_on_past_forty_letters_in_all", "", &format!("int 2{}", BITS));
        // A quotient piped: whole, it is an int as any other; not whole, it is no int.
        piped("", "let v = json.parse(\"[3]\")\n    return 8 / 2 | v[0]", "", &format!("int 3{}", BITS));
        piped("", "let v = json.parse(\"[3]\")\n    return 7 / 2 | v[0]", "", "int 3");
    }

    #[test]
    fn other_numbers_and_booleans_are_told_what_the_pipe_is() {
        piped(F, "return f(true, false)", "b", "bool false: for or, `||`");
        piped(F, "return f(1, 2.5)", "b", "float 2.5");
        piped(F, "return f(1, math.inf)", "b", "float inf");
        piped(F, "return f(1.5m, 2.50m)", "b", "dec 2.50m");
        // Kinds that differ have no one meaning in another language: the pipe alone is said.
        piped(F, "return f(\"a\", 7)", "b", "int 7");
        piped(F, "return f(true, 1)", "b", "int 1");
        piped(F, "return f(1, true)", "b", "bool true");
        piped(F, "return f(null, 1)", "b", "int 1");
    }

    #[test]
    fn what_is_no_number_and_what_is_no_pipe_say_what_they_said() {
        let same = |defs: &str, body: &str, want: &str| each(defs, body, want, want);
        same(F, "return f(1, \"x\")", "ERROR: cannot call str \"x\": it is not a function");
        same(F, "return f(1, null)", "ERROR: cannot call null: it is not a function");
        same(F, "return f(1, [1])", "ERROR: cannot call list [1]: it is not a function");
        same(F, "return f(1, int(\"x\"))", "ERROR: cannot call an error: it is not a function: it failed before this, `int`: \"x\" is not an int (pass it on with `?`, or give a value with `??`)");
        // A call written as one is no pipe.
        same("", "let v = json.parse(\"[1, 2]\")\n    return v[0](v[1])", "ERROR: cannot call int 1: it is not a function");
        // And a pipe into a function is the call it was: the program's, a builtin, a map's
        // field, a quotient into `floor`, in ints.
        same(&format!("{}\nfn inc(x) = x + 1", F), "let m = { f: inc }\n    return [f(1, inc), f([3, 1, 2], len), 5 | m.f, 7 / 2 | floor, f(7, str), [2, 1] | sort() | first]", "[2, 3, 6, 3, \"7\", 1]");
    }
}

// ---- FEEDBACK130, Q-2130: a socket systemd hands over is the listener ---------------------------

#[cfg(unix)]
mod q2130_a_socket_handed_over {
    use super::support::{self, free_port, send, send_raw};
    use std::io::{Read, Write};
    use std::net::{Ipv6Addr, TcpListener, TcpStream};
    use std::os::fd::{AsRawFd, RawFd};
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    const PROGRAM: &str = "route GET / = \"served\"\n";

    /// A program's folder and where its start writes what it says.
    struct Site(PathBuf);

    impl Site {
        fn new(name: &str) -> Site {
            let d = support::temp_dir(&format!("f123-130-q2130-{}", name));
            std::fs::write(d.join("main.qwe"), PROGRAM).unwrap();
            Site(d)
        }

        fn said(&self) -> String {
            std::fs::read_to_string(self.0.join("said.log")).unwrap_or_default()
        }

        /// `quillo run main.qwe` with `args`, started as systemd starts a service that has a
        /// socket unit: `fds` are its descriptors 3, 4, ... (None: that number is not open),
        /// `LISTEN_FDS` is `count` and `LISTEN_PID` is `pid`, or the process's own. `sh` gives
        /// the variable its own number and becomes quillo with `exec`, as systemd's child does.
        fn start(&self, fds: &[Option<RawFd>], count: &str, pid: Option<&str>, args: &[&str]) -> Child {
            self.start_as("run", Stdio::null(), fds, count, pid, args)
        }

        /// `start`, for the command `cmd` (`run`, `fcgi`) with `stdin` as its descriptor 0.
        fn start_as(&self, cmd: &str, stdin: Stdio, fds: &[Option<RawFd>], count: &str, pid: Option<&str>, args: &[&str]) -> Child {
            let log = std::fs::OpenOptions::new().create(true).append(true).open(self.0.join("said.log")).unwrap();
            let mut c = Command::new("sh");
            c.arg("-c").arg(format!("LISTEN_FDS={} LISTEN_PID={} exec \"$0\" \"$@\"", count, pid.unwrap_or("$$")));
            c.arg(env!("CARGO_BIN_EXE_quillo")).args([cmd, "main.qwe"]).args(args);
            c.current_dir(&self.0).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("PORT");
            c.stdin(stdin).stdout(Stdio::null()).stderr(log);
            let fds: Vec<Option<RawFd>> = fds.to_vec();
            // SAFETY: between fork and exec only `fcntl`, `dup2` and `close` run, each
            // async-signal-safe. A copy above 200 first: a descriptor of the tests' own may be
            // 3 or 4 already.
            unsafe {
                c.pre_exec(move || {
                    let high: Vec<Option<RawFd>> = fds.iter().map(|f| f.map(|f| libc::fcntl(f, libc::F_DUPFD, 200))).collect();
                    for (i, f) in high.iter().enumerate() {
                        match f {
                            Some(f) => {
                                libc::dup2(*f, 3 + i as i32);
                                libc::close(*f);
                            }
                            None => {
                                libc::close(3 + i as i32);
                            }
                        }
                    }
                    Ok(())
                });
            }
            let child = c.spawn().unwrap();
            support::stop_with_tests(&child);
            child
        }

        /// A start that is refused: its exit code and what it said.
        fn refused(&self, fds: &[Option<RawFd>], count: &str, pid: Option<&str>, args: &[&str]) -> (Option<i32>, String) {
            self.refused_as("run", Stdio::null(), fds, count, pid, args)
        }

        fn refused_as(&self, cmd: &str, stdin: Stdio, fds: &[Option<RawFd>], count: &str, pid: Option<&str>, args: &[&str]) -> (Option<i32>, String) {
            let mut child = self.start_as(cmd, stdin, fds, count, pid, args);
            let deadline = Instant::now() + Duration::from_secs(60);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("the start was not refused: {}", self.said());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            (child.wait().unwrap().code(), self.said())
        }
    }

    /// A stop as systemd makes one, waited for.
    fn stopped(mut child: Child) {
        // SAFETY: a signal to a process this test started and has not waited for.
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(60);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the server did not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    struct Running(Option<Child>);

    impl Drop for Running {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    /// The socket a socket unit holds: bound and listening before the service starts.
    fn held(addr: &str) -> (TcpListener, u16) {
        let l = TcpListener::bind(addr).unwrap();
        let port = l.local_addr().unwrap().port();
        (l, port)
    }

    /// `GET /` at [::1], read to its end.
    fn get6(port: u16) -> String {
        let mut s = TcpStream::connect((Ipv6Addr::LOCALHOST, port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        s.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    /// A TCP socket bound to a free port of 127.0.0.1 and not listening: its descriptor.
    fn socket2_bound() -> RawFd {
        // SAFETY: plain socket calls on a descriptor made here; `addr` is a valid sockaddr_in
        // for the length given.
        unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            assert!(fd >= 0);
            let mut addr: libc::sockaddr_in = std::mem::zeroed();
            addr.sin_family = libc::AF_INET as libc::sa_family_t;
            addr.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
            assert_eq!(libc::bind(fd, (&addr as *const libc::sockaddr_in).cast(), std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t), 0);
            fd
        }
    }

    fn v6() -> bool {
        let there = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_ok();
        if !there {
            eprintln!("this machine has no [::1]: the test's IPv6 half is not run");
        }
        there
    }

    #[test]
    fn the_socket_handed_over_is_the_listener() {
        let site = Site::new("served");
        let (sock, port) = held("127.0.0.1:0");
        let run = Running(Some(site.start(&[Some(sock.as_raw_fd())], "1", None, &["--port", &port.to_string()])));
        // Asked at once: the connection waits in the socket's queue for the start.
        let a = send(port, "GET", "/", &[], "");
        assert_eq!((a.status, a.body.as_str()), (200, "served"));
        assert!(site.said().contains(&format!("quillo: listening on the socket systemd handed over, 127.0.0.1:{}\n", port)), "{}", site.said());
        // [::1] at the port is Quillo's own, as with a port it bound itself.
        if v6() {
            assert!(get6(port).ends_with("served"), "[::1]");
        }
        drop(run);
    }

    #[test]
    fn a_connection_made_between_a_stop_and_the_next_start_is_answered() {
        let site = Site::new("restart");
        let (sock, port) = held("127.0.0.1:0");
        let args = ["--port".to_string(), port.to_string()];
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let first = site.start(&[Some(sock.as_raw_fd())], "1", None, &args);
        assert_eq!(send(port, "GET", "/", &[], "").body, "served");
        stopped(first);
        // Nothing runs now. Without the socket held this connection is refused; with it, it is
        // made, and waits.
        let mut waiting = TcpStream::connect(("127.0.0.1", port)).expect("the held socket takes the connection while nothing runs");
        waiting.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        waiting.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
        let mut second = Running(Some(site.start(&[Some(sock.as_raw_fd())], "1", None, &args)));
        let mut answer = String::new();
        waiting.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("served"), "{}", answer);
        // And a stop lets go of this process's hold alone: the socket still takes connections.
        stopped(second.0.take().unwrap());
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok(), "the socket is systemd's after a stop");
    }

    #[test]
    fn ipv6s_socket_is_taken_beside_ipv4s_in_either_order() {
        if !v6() {
            return;
        }
        for v6_first in [false, true] {
            let site = Site::new(if v6_first { "twin-first" } else { "twin" });
            let (four, port) = held("127.0.0.1:0");
            let Ok(six) = TcpListener::bind((Ipv6Addr::LOCALHOST, port)) else {
                eprintln!("[::1]:{} is taken: this turn is not run", port);
                continue;
            };
            let fds = if v6_first { [Some(six.as_raw_fd()), Some(four.as_raw_fd())] } else { [Some(four.as_raw_fd()), Some(six.as_raw_fd())] };
            let run = Running(Some(site.start(&fds, "2", None, &["--port", &port.to_string()])));
            assert!(get6(port).ends_with("served"), "[::1]");
            assert_eq!(send(port, "GET", "/", &[], "").body, "served");
            assert!(site.said().contains(&format!("quillo: listening on the socket systemd handed over, 127.0.0.1:{} (and [::1]:{})\n", port, port)), "{}", site.said());
            drop(run);
        }
    }

    #[test]
    fn every_instance_and_a_host_by_name_take_it() {
        let site = Site::new("instances");
        let (sock, port) = held("127.0.0.1:0");
        let run = Running(Some(site.start(&[Some(sock.as_raw_fd())], "1", None, &["--port", &port.to_string(), "--instances", "2", "--host", "localhost"])));
        for _ in 0..6 {
            assert_eq!(send(port, "GET", "/", &[], "").body, "served");
        }
        // Said once, however many listeners the start makes of it.
        assert_eq!(site.said().matches("the socket systemd handed over").count(), 1, "{}", site.said());
        drop(run);
    }

    #[test]
    fn a_socket_that_is_not_the_starts_address_refuses_the_start() {
        let unit = |addr: &str| format!("give its address with --host and --port, or write `ListenStream={}` in the socket unit", addr);
        // Another port.
        let site = Site::new("port");
        let (sock, port) = held("127.0.0.1:0");
        let other = free_port();
        let (code, said) = site.refused(&[Some(sock.as_raw_fd())], "1", None, &["--port", &other.to_string()]);
        assert_eq!(code, Some(1), "{}", said);
        assert_eq!(said, format!("quillo: systemd hands over the socket 127.0.0.1:{}, and this start listens on 127.0.0.1:{}: {}\n", port, other, unit(&format!("127.0.0.1:{}", other))));
        // The port left to the system.
        let site = Site::new("port-0");
        let (code, said) = site.refused(&[Some(sock.as_raw_fd())], "1", None, &["--port", "0"]);
        assert_eq!((code, said.as_str()), (Some(1), format!("quillo: systemd hands over the socket 127.0.0.1:{}, and this start listens on 127.0.0.1:0: {}\n", port, unit("127.0.0.1:0")).as_str()));
        // Every interface, under a start for this machine alone: not served as if it were
        // loopback.
        let site = Site::new("host");
        let (wide, wide_port) = held("0.0.0.0:0");
        let (code, said) = site.refused(&[Some(wide.as_raw_fd())], "1", None, &["--port", &wide_port.to_string()]);
        assert_eq!((code, said.as_str()), (Some(1), format!("quillo: systemd hands over the socket 0.0.0.0:{p}, and this start listens on 127.0.0.1:{p}: {}\n", unit(&format!("127.0.0.1:{}", wide_port)), p = wide_port).as_str()));
        assert_eq!(send_raw(wide_port, "GET", "/", &[], "").status, 0, "nothing answers at it");
        // And the other way round: loopback's socket under `--host 0.0.0.0`.
        let site = Site::new("host-wide");
        let (code, said) = site.refused(&[Some(sock.as_raw_fd())], "1", None, &["--port", &port.to_string(), "--host", "0.0.0.0", "--plain-http"]);
        assert_eq!(code, Some(1), "{}", said);
        assert!(said.ends_with(&format!("quillo: systemd hands over the socket 127.0.0.1:{p}, and this start listens on 0.0.0.0:{p}: {}\n", unit(&format!("0.0.0.0:{}", port)), p = port)), "{}", said);
        // One more socket than the address has.
        let site = Site::new("extra");
        let (more, more_port) = held("127.0.0.1:0");
        let (code, said) = site.refused(&[Some(sock.as_raw_fd()), Some(more.as_raw_fd())], "2", None, &["--port", &port.to_string()]);
        assert_eq!((code, said.as_str()), (Some(1), format!("quillo: systemd hands over the socket 127.0.0.1:{} too, and this start listens on 127.0.0.1:{} (and on [::1] at its port, beside 127.0.0.1): take it out of the socket unit\n", more_port, port).as_str()));
        // Three.
        let site = Site::new("three");
        let (code, said) = site.refused(&[Some(sock.as_raw_fd()), Some(more.as_raw_fd()), Some(wide.as_raw_fd())], "3", None, &["--port", &port.to_string()]);
        assert_eq!((code, said.as_str()), (Some(1), "quillo: systemd hands over 3 sockets, and a start listens on one address (and on [::1] at its port, beside 127.0.0.1): leave one `ListenStream=` in the socket unit\n"));
        // A host that is no address is said as it is without a socket.
        let site = Site::new("no-host");
        let (code, said) = site.refused(&[Some(sock.as_raw_fd())], "1", None, &["--port", &port.to_string(), "--host", "999.1.1.1"]);
        assert_eq!(code, Some(1), "{}", said);
        assert!(said.contains("quillo: --host 999.1.1.1 is not an address or a host name this machine knows\n"), "{}", said);
    }

    #[test]
    fn what_is_no_listening_tcp_socket_refuses_the_start() {
        const UNIT: &str = ": a socket unit with `ListenStream=HOST:PORT` and `Accept=no` hands over a TCP socket that listens\n";
        let port = free_port().to_string();
        let args = ["--port", port.as_str()];
        let case = |name: &str, fds: &[Option<RawFd>], count: &str, what: &str| {
            let site = Site::new(name);
            let (code, said) = site.refused(fds, count, None, &args);
            assert_eq!((code, said.as_str()), (Some(1), format!("quillo: systemd hands over descriptor {}{}", what, UNIT).as_str()), "{}", name);
        };
        // A number that is no open descriptor; the second of two.
        case("closed", &[None], "1", "3, which is not open");
        let (sock, _) = held("127.0.0.1:0");
        case("second-closed", &[Some(sock.as_raw_fd()), None], "2", "4, which is not open");
        // A file, a datagram socket, a Unix socket that listens.
        let file = std::fs::File::open("/dev/null").unwrap();
        case("file", &[Some(file.as_raw_fd())], "1", "3, which is not a TCP socket");
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        case("udp", &[Some(udp.as_raw_fd())], "1", "3, which is not a TCP socket");
        let d = support::temp_dir("f123-130-q2130-unix");
        let unix = std::os::unix::net::UnixListener::bind(d.join("s")).unwrap();
        case("unix", &[Some(unix.as_raw_fd())], "1", "3, which is not a TCP socket");
        // A connection, as `Accept=yes` hands one over for each visitor.
        let stream = TcpStream::connect(sock.local_addr().unwrap()).unwrap();
        case("connection", &[Some(stream.as_raw_fd())], "1", "3, which is a socket that does not listen (`Accept=yes` hands over each connection)");
        // Bound and never listened on: Linux says so; macOS cannot be asked, and there the
        // socket is taken for one that listens (its address is the start's, so the start goes
        // on and is stopped here).
        if cfg!(target_os = "linux") {
            let bound = socket2_bound();
            case("bound", &[Some(bound)], "1", "3, which is a socket that does not listen (`Accept=yes` hands over each connection)");
            // SAFETY: closes the descriptor `socket2_bound` made, which nothing else holds.
            unsafe { libc::close(bound) };
        }
    }

    #[test]
    fn what_is_handed_to_another_process_is_not_taken() {
        // `LISTEN_PID` names another process, or the variables say nothing usable: the start
        // binds its own port, which the socket held here has.
        let (sock, port) = held("127.0.0.1:0");
        let args = ["--port".to_string(), port.to_string()];
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let taken = format!("quillo: cannot listen on 127.0.0.1:{}: another program has that port: give another with --port, or --port 0 for any free one\n", port);
        for (name, count, pid) in [("pid-1", "1", Some("1")), ("pid-text", "1", Some("mine")), ("pid-empty", "1", Some("")), ("count-0", "0", None), ("count-text", "one", None), ("count-minus", "-1", None), ("count-empty", "", None), ("count-past-u32", "4294967296", None)] {
            let site = Site::new(name);
            let (code, said) = site.refused(&[Some(sock.as_raw_fd())], count, pid, &args);
            assert_eq!((code, said.as_str()), (Some(1), taken.as_str()), "{}", name);
        }
        // And with nothing handed over a start is as it was: its own port, no word of systemd.
        let site = Site::new("plain");
        let free = free_port();
        let run = Running(Some(site.start(&[], "0", None, &["--port", &free.to_string()])));
        let deadline = Instant::now() + Duration::from_secs(60);
        while send_raw(free, "GET", "/", &[], "").status != 200 {
            assert!(Instant::now() < deadline, "{}", site.said());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!site.said().contains("systemd"), "{}", site.said());
        drop(run);
    }

    #[test]
    fn a_start_that_listens_elsewhere_refuses_the_socket() {
        const LEAVE: &str = ": start it with --host and --port, or without the socket unit\n";
        let (sock, port) = held("127.0.0.1:0");
        let fds = [Some(sock.as_raw_fd())];
        // A Unix socket, for HTTP and for FastCGI.
        let site = Site::new("unix-http");
        let (code, said) = site.refused(&fds, "1", None, &["--listen", "unix:s.sock", "--trust-proxy", "127.0.0.1"]);
        assert_eq!((code, said.as_str()), (Some(1), format!("quillo: systemd hands over the socket 127.0.0.1:{}, and this start listens on the Unix socket s.sock{}", port, LEAVE).as_str()));
        let site = Site::new("unix-fcgi");
        let (code, said) = site.refused_as("fcgi", Stdio::null(), &fds, "1", None, &["--listen", "unix:s.sock", "--trust-proxy", "127.0.0.1"]);
        assert_eq!((code, said.as_str()), (Some(1), format!("quillo: systemd hands over the socket 127.0.0.1:{}, and this start listens on a Unix socket{}", port, LEAVE).as_str()));
        // FastCGI's own way: the process manager's socket as descriptor 0.
        let site = Site::new("fd0-fcgi");
        let zero = std::os::unix::net::UnixListener::bind(site.0.join("z.sock")).unwrap();
        let (code, said) = site.refused_as("fcgi", Stdio::from(std::os::fd::OwnedFd::from(zero)), &fds, "1", None, &[]);
        assert_eq!((code, said.as_str()), (Some(1), format!("quillo: systemd hands over the socket 127.0.0.1:{}, and this start listens on descriptor 0, as FastCGI's process manager gives it{}", port, LEAVE).as_str()));
        // What is wrong with what was handed over is said there too.
        let site = Site::new("unix-wrong");
        let (code, said) = site.refused(&[None], "1", None, &["--listen", "unix:s.sock", "--trust-proxy", "127.0.0.1"]);
        assert_eq!(code, Some(1), "{}", said);
        assert!(said.starts_with("quillo: systemd hands over descriptor 3, which is not open: "), "{}", said);
    }

    #[test]
    fn fastcgi_over_tcp_takes_the_socket_and_no_second_one() {
        let site = Site::new("fcgi-tcp");
        let (sock, port) = held("127.0.0.1:0");
        let mut run = Running(Some(site.start_as("fcgi", Stdio::null(), &[Some(sock.as_raw_fd())], "1", None, &["--port", &port.to_string()])));
        let deadline = Instant::now() + Duration::from_secs(60);
        while !site.said().contains("FastCGI at") {
            assert!(Instant::now() < deadline && run.0.as_mut().unwrap().try_wait().unwrap().is_none(), "{}", site.said());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(site.said().contains(&format!("quillo: listening on the socket systemd handed over, 127.0.0.1:{}\n", port)), "{}", site.said());
        drop(run);
        // [::1]'s beside it: FastCGI has no such side, and nothing would answer there.
        if !v6() {
            return;
        }
        let Ok(six) = TcpListener::bind((Ipv6Addr::LOCALHOST, port)) else {
            eprintln!("[::1]:{} is taken: the second socket's turn is not run", port);
            return;
        };
        let site = Site::new("fcgi-tcp-twin");
        let (code, said) = site.refused_as("fcgi", Stdio::null(), &[Some(sock.as_raw_fd()), Some(six.as_raw_fd())], "2", None, &["--port", &port.to_string()]);
        assert_eq!(code, Some(1), "{}", said);
        assert!(said.ends_with(&format!("quillo: systemd hands over the socket [::1]:{} too, and FastCGI listens on one address: take it out of the socket unit\n", port)), "{}", said);
    }
}

/// FEEDBACK130.md, Q-2131 and Q-2135 (branch feedback123-130): the instances of one program
/// (`--instances N`) compile its browser code once between them, and each answers for the page
/// bundles, chunks and sheets any of them made.
mod q2131_instances_share_their_browser_code {
    use super::support;
    use quillo::client::Pool;
    use quillo::server::HttpRequest;
    use quillo::Interp;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// A page whose bundle holds a value each instance works out for itself, with a sheet.
    const CLOCK: &str = r#"let pick = random()
let look = css`.clock { color: teal }`
component Clock() {
    state shown = false
    style look
    <button class="clock" onclick={() => { shown = !shown }}>{shown ? `picked ${pick}` : "hidden"}</button>
}
route GET / = <html><head></head><body><Clock/></body></html>
"#;

    /// A page that leaves a heavy component to a chunk of its own.
    fn heavy() -> String {
        let items: String = (0..30).map(|i| format!("<li class=\"row-item-{i}\">Row entry number {i}: deferred heavy section content</li>")).collect();
        format!(
            r#"component Heavy() {{
    state count = 0
    <section id="heavy"><ul>{items}</ul><button id="hbtn" onclick={{() => {{ count += 1 }}}}>{{count}}</button></section>
}}
component Host() {{
    state open = false
    <div><button id="open" onclick={{() => {{ open = true }}}}>open</button>{{open ? <Heavy/> : null}}</div>
}}
route GET / = <html><body><Host/></body></html>
"#
        )
    }

    fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = support::temp_dir(&format!("f123-130-q2131-{}", name));
        for (f, text) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        d
    }

    /// The program in `dir`, loaded as one instance of `pool`'s (or alone).
    fn instance(dir: &Path, pool: Option<&Arc<Pool>>) -> Interp {
        let mut it = Interp::new(dir);
        it.client_pool = pool.cloned();
        it.load_file(&dir.join("main.qwe")).unwrap_or_else(|e| panic!("{}", e));
        it
    }

    /// An answer's `cache-control` and its body.
    fn get(it: &mut Interp, url: &str) -> (String, String) {
        let r = it.handle(&HttpRequest { method: "GET".into(), url: url.into(), headers: vec![("Host".into(), "localhost".into())], body: Vec::new(), remote: "127.0.0.1".into() });
        assert_eq!(r.status, 200, "{}", url);
        (r.header("cache-control").unwrap_or("").to_string(), r.text())
    }

    /// The addresses under `/_quillo/<kind>/` that `text` names, each once.
    fn named(text: &str, kind: &str) -> Vec<String> {
        let mark = format!("/_quillo/{}/", kind);
        let mut all: Vec<String> = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find(&mark) {
            // From the start of the address: a mounted program's begins with its path.
            let start = rest[..at].rfind(['"', '\'', '(', ' ', '=']).map_or(0, |i| i + 1);
            let end = at + rest[at..].find(['"', '\'', ')', ' ', '>']).expect("the address ends");
            let name = rest[start..end].to_string();
            if !all.contains(&name) {
                all.push(name);
            }
            rest = &rest[end..];
        }
        all
    }

    const KEPT: &str = "public, max-age=31536000, immutable";

    #[test]
    fn the_instances_after_the_first_take_its_build() {
        let dir = folder("one-build", &[("main.qwe", CLOCK)]);
        let pool = Arc::new(Pool::default());
        let (mut a, mut b, c) = (instance(&dir, Some(&pool)), instance(&dir, Some(&pool)), instance(&dir, Some(&pool)));
        // The same text, held once: nothing was compiled for the second and the third.
        assert!(Arc::ptr_eq(&a.client_js(), &b.client_js()) && Arc::ptr_eq(&a.client_js(), &c.client_js()));
        assert!(a.client_js().contains("Clock"), "{}", a.client_js());
        // The whole bundle, as each answers it: one text, with the first one's values.
        let whole = get(&mut a, "/_quillo/quillo.js");
        assert_eq!(get(&mut b, "/_quillo/quillo.js"), whole);
        // Alone, each compiles its own, as before: one instance's start is what it was.
        let (d, e) = (instance(&dir, None), instance(&dir, None));
        assert!(!Arc::ptr_eq(&d.client_js(), &e.client_js()));
        assert!(d.client_js().contains("Clock") && e.client_js().contains("Clock"));
    }

    #[test]
    fn a_page_s_bundle_is_each_instance_s_own_with_its_values() {
        let dir = folder("own-values", &[("main.qwe", CLOCK)]);
        let pool = Arc::new(Pool::default());
        let (mut a, mut b) = (instance(&dir, Some(&pool)), instance(&dir, Some(&pool)));
        let (page_a, page_b) = (get(&mut a, "/").1, get(&mut b, "/").1);
        let (of_a, of_b) = (named(&page_a, "b"), named(&page_b, "b"));
        assert_eq!((of_a.len(), of_b.len()), (1, 1), "{}\n{}", page_a, page_b);
        // Each one's `pick` is in its page's bundle: two bundles, two names.
        assert_ne!(of_a, of_b);
        let baked = |js: &str| js[js.find("G[\"pick\"]=").expect("the value")..].split(';').next().unwrap().to_string();
        let (js_a, js_b) = (get(&mut a, &of_a[0]), get(&mut b, &of_b[0]));
        assert_eq!((js_a.0.as_str(), js_b.0.as_str()), (KEPT, KEPT));
        assert_ne!(baked(&js_a.1), baked(&js_b.1));
        // And whichever instance is asked for a name gives that page's bundle, values and all.
        assert_eq!(get(&mut b, &of_a[0]), js_a);
        assert_eq!(get(&mut a, &of_b[0]), js_b);
    }

    #[test]
    fn a_bundle_a_chunk_and_a_sheet_one_instance_made_are_answered_by_the_others() {
        for (name, src) in [("names-clock", CLOCK.to_string()), ("names-heavy", heavy())] {
            let dir = folder(name, &[("main.qwe", &src)]);
            let pool = Arc::new(Pool::default());
            let (mut a, mut b, mut c) = (instance(&dir, Some(&pool)), instance(&dir, Some(&pool)), instance(&dir, Some(&pool)));
            // Only the first renders the page; the others have made nothing.
            let page = get(&mut a, "/").1;
            let bundles = named(&page, "b");
            assert_eq!(bundles.len(), 1, "{}", page);
            let mut names = bundles.clone();
            names.extend(named(&page, "s"));
            names.extend(named(&get(&mut a, &bundles[0]).1, "c"));
            let kinds = |k: &str| names.iter().filter(|n| n.contains(&format!("/_quillo/{}/", k))).count();
            if name == "names-clock" {
                assert_eq!((kinds("b"), kinds("s"), kinds("c")), (1, 1, 0), "{:?}", names);
            } else {
                assert_eq!((kinds("b"), kinds("c")), (1, 1), "{:?}", names);
            }
            for n in &names {
                let made = get(&mut a, n);
                assert_eq!(made.0, KEPT, "{}", n);
                assert_eq!(get(&mut b, n), made, "{}", n);
                assert_eq!(get(&mut c, n), made, "{}", n);
            }
            // An instance of no pool knows only its own, as one instance always did: the whole
            // program's code for a bundle, every style for a sheet, kept by no cache.
            let mut alone = instance(&dir, None);
            for n in names.iter().filter(|n| !n.contains("/_quillo/c/")) {
                let (cache, body) = get(&mut alone, n);
                assert_eq!(cache, "no-cache", "{}", n);
                // (A program of one style: every style is that sheet's text.)
                assert!(n.contains("/_quillo/s/") || body != get(&mut a, n).1, "{}", n);
            }
        }
    }

    #[test]
    fn a_name_no_instance_made_is_answered_as_it_was() {
        let dir = folder("unknown", &[("main.qwe", CLOCK)]);
        let pool = Arc::new(Pool::default());
        let (mut a, mut b) = (instance(&dir, Some(&pool)), instance(&dir, Some(&pool)));
        let mut alone = instance(&dir, None);
        get(&mut a, "/");
        // No bundle or sheet has these names: the whole bundle and every style, uncached, from
        // an instance of a pool as from one alone; and no chunk at all.
        for n in ["/_quillo/b/0000000000000000.js", "/_quillo/b/.js", "/_quillo/b/%2e%2e.js", "/_quillo/s/0000000000000000.css", "/_quillo/b/\u{e9}\u{4e16}.js"] {
            let (cache, body) = get(&mut b, n);
            assert_eq!(cache, "no-cache", "{}", n);
            if n.ends_with(".js") {
                assert_eq!(body, *b.client_js(), "{}", n);
            } else {
                assert_eq!(body, get(&mut alone, n).1, "{}", n);
            }
        }
        let gone = |it: &mut Interp| it.handle(&HttpRequest { method: "GET".into(), url: "/_quillo/c/0000000000000000.js".into(), headers: vec![("Host".into(), "localhost".into())], body: Vec::new(), remote: "127.0.0.1".into() }).status;
        assert_eq!(gone(&mut b), gone(&mut alone));
        assert_ne!(gone(&mut b), 200);
    }

    #[test]
    fn a_program_whose_files_differ_builds_its_own() {
        let pool = Arc::new(Pool::default());
        let dir = folder("differs", &[("main.qwe", CLOCK)]);
        let a = instance(&dir, Some(&pool));
        // The file changed between two instances' loads: the second's code is its own files'.
        std::fs::write(dir.join("main.qwe"), CLOCK.replace("Clock", "Watch")).unwrap();
        let mut b = instance(&dir, Some(&pool));
        assert!(!Arc::ptr_eq(&a.client_js(), &b.client_js()));
        assert!(b.client_js().contains("Watch") && !b.client_js().contains("Clock"), "{}", b.client_js());
        assert!(a.client_js().contains("Clock") && !a.client_js().contains("Watch"));
        assert!(get(&mut b, "/").1.contains("hidden"));
        // The one kept is now the changed files' (after a reload they are the ones to come):
        // the next instance of them takes it.
        assert!(Arc::ptr_eq(&b.client_js(), &instance(&dir, Some(&pool)).client_js()));
        // The first files again: compiled once more, then taken.
        std::fs::write(dir.join("main.qwe"), CLOCK).unwrap();
        let c = instance(&dir, Some(&pool));
        assert!(!Arc::ptr_eq(&a.client_js(), &c.client_js()) && c.client_js().contains("Clock"));
        assert!(Arc::ptr_eq(&c.client_js(), &instance(&dir, Some(&pool)).client_js()));
        // The same text served under another path is another program's code (`--base`).
        let mut based = Interp::new(&dir);
        based.client_pool = Some(pool.clone());
        based.base = "/shop".into();
        based.load_file(&dir.join("main.qwe")).unwrap();
        assert!(!Arc::ptr_eq(&a.client_js(), &based.client_js()));
    }

    #[test]
    fn a_mounted_program_s_instances_share_theirs() {
        let main = "mount /clock = \"clock/main.qwe\"\nmount /other = \"other/main.qwe\"\ncomponent Home() {\n    state n = 0\n    <button onclick={() => { n += 1 }}>{n}</button>\n}\nroute GET / = <html><body><Home/></body></html>\n";
        let dir = folder("mounted", &[("main.qwe", main), ("clock/main.qwe", CLOCK), ("other/main.qwe", &CLOCK.replace("Clock", "Watch"))]);
        let pool = Arc::new(Pool::default());
        let (mut a, mut b) = (instance(&dir, Some(&pool)), instance(&dir, Some(&pool)));
        let js = |it: &Interp, i: usize| it.mounts[i].1.client_js();
        assert_eq!((a.mounts[0].0.as_str(), a.mounts[1].0.as_str()), ("/clock", "/other"));
        // Each mounted program once for the two instances, and none of them another's.
        assert!(Arc::ptr_eq(&js(&a, 0), &js(&b, 0)) && Arc::ptr_eq(&js(&a, 1), &js(&b, 1)));
        assert!(js(&a, 0).contains("Clock") && js(&a, 1).contains("Watch") && a.client_js().contains("Home"));
        assert!(!js(&a, 0).contains("Watch") && !js(&a, 0).contains("Home") && !a.client_js().contains("Clock"));
        // Its page's bundle and sheet, made by one instance, from the other.
        let page = get(&mut a, "/clock/").1;
        let mut names = named(&page, "b");
        names.extend(named(&page, "s"));
        assert_eq!(names.len(), 2, "{}", page);
        for n in &names {
            assert!(n.starts_with("/clock/_quillo/"), "{}", n);
            let made = get(&mut a, n);
            assert_eq!(made.0, KEPT, "{}", n);
            assert_eq!(get(&mut b, n), made, "{}", n);
            // Under the other program's path the name is no bundle of that program's.
            assert_eq!(get(&mut b, &n.replace("/clock/", "/other/")).0, "no-cache", "{}", n);
        }
    }

    /// `quillo run main.qwe --instances n` in `dir`, on a port the system picks.
    fn served(dir: &Path, n: &str, more: &[&str], keys: &Path) -> (support::Guard, u16) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
            .args(["run", "main.qwe", "--port", "0", "--instances", n])
            .args(more)
            .current_dir(dir)
            .env("QUILLO_SECRET", "test secret for the tests")
            .env("XDG_CACHE_HOME", keys)
            .env_remove("QUILLO_RUNTIME_COVERAGE")
            .env_remove("QUILLO_POLICY")
            .env_remove("QUILLO_POLICY_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("cannot start quillo");
        support::stop_with_tests(&child);
        let port = support::port_in_stderr(&mut child, "main.qwe", Instant::now() + Duration::from_secs(60));
        (support::Guard::new(child), port)
    }

    /// Every bundle and sheet the pages of a server of several instances name is answered as
    /// that page's, kept, the same text whichever instance a request reaches: asked from
    /// several connections at once.
    fn every_name_is_answered(port: u16, pages: usize) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for _ in 0..pages {
            let page = support::send(port, "GET", "/", &[], "").body;
            for n in named(&page, "b").into_iter().chain(named(&page, "s")) {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        assert!(!names.is_empty());
        let asked: Vec<_> = (0..4)
            .map(|_| {
                let names = names.clone();
                std::thread::spawn(move || {
                    let mut got = Vec::new();
                    for _ in 0..12 {
                        for n in &names {
                            let r = support::send(port, "GET", n, &[], "");
                            got.push((n.clone(), r.status, r.header("cache-control").unwrap_or("").to_string(), r.body));
                        }
                    }
                    got
                })
            })
            .collect();
        let mut first: std::collections::HashMap<String, String> = Default::default();
        for t in asked {
            for (n, status, cache, body) in t.join().unwrap() {
                assert_eq!((status, cache.as_str()), (200, KEPT), "{}", n);
                assert_eq!(first.entry(n.clone()).or_insert_with(|| body.clone()), &body, "{}", n);
            }
        }
        names
    }

    #[test]
    fn a_server_of_three_instances_answers_each_name_from_every_one() {
        let dir = folder("served", &[("main.qwe", CLOCK)]);
        let (_run, port) = served(&dir, "3", &[], &support::temp_dir("f123-130-q2131-served-keys"));
        let names = every_name_is_answered(port, 60);
        // One sheet, the same for each; a bundle for each instance that answered a page.
        assert_eq!(names.iter().filter(|n| n.contains("/_quillo/s/")).count(), 1, "{:?}", names);
        let whole = support::send(port, "GET", "/_quillo/quillo.js", &[], "").body;
        for _ in 0..12 {
            assert_eq!(support::send(port, "GET", "/_quillo/quillo.js", &[], "").body, whole);
        }
    }

    #[test]
    fn a_reload_keeps_the_sharing_and_lets_go_of_what_the_program_was() {
        // Words of the test's own: where the runtime keeps its comments (a debug build, a
        // coverage run) they hold "hidden" and "unseen" themselves, and CI's run of this test
        // read those (found on Linux CI, runs of 774484c and 0d51666).
        let dir = folder("reload", &[("main.qwe", &CLOCK.replace("hidden", "first-q2131"))]);
        let pool = Arc::new(Pool::default());
        let (mut a, mut b) = (instance(&dir, Some(&pool)), instance(&dir, Some(&pool)));
        let old = named(&get(&mut a, "/").1, "b");
        assert_eq!(get(&mut b, &old[0]).0, KEPT);
        // The program changes and each instance loads it again as `--reload` does: a new
        // interpreter on the instance's lock, one of the same several.
        std::fs::write(dir.join("main.qwe"), CLOCK.replace("hidden", "second-q2131")).unwrap();
        let again = |it: &Interp| {
            let mut new = Interp::with_shared(&dir, it.shared.clone());
            new.client_pool = it.client_pool.clone();
            new.load_file(&dir.join("main.qwe")).unwrap_or_else(|e| panic!("{}", e));
            new
        };
        let (mut a2, mut b2) = (again(&a), again(&b));
        drop((a, b));
        // One build of the files as they are now, for the two.
        assert!(Arc::ptr_eq(&a2.client_js(), &b2.client_js()));
        assert!(a2.client_js().contains("second-q2131") && !a2.client_js().contains("first-q2131"));
        // The new page's bundle from either instance; the bundle of the program as it was is
        // no instance's any more, and is answered as a name nobody has.
        let new = named(&get(&mut a2, "/").1, "b");
        assert_ne!(new, old);
        assert_eq!(get(&mut b2, &new[0]), get(&mut a2, &new[0]));
        assert_eq!(get(&mut b2, &new[0]).0, KEPT);
        assert_eq!((get(&mut a2, &old[0]).0.as_str(), get(&mut b2, &old[0]).0.as_str()), ("no-cache", "no-cache"));
        // An instance that has not loaded the change yet keeps its own build of the old files.
        std::fs::write(dir.join("main.qwe"), CLOCK.replace("hidden", "third-q2131")).unwrap();
        let a3 = again(&a2);
        assert!(a3.client_js().contains("third-q2131") && !a3.client_js().contains("second-q2131"));
        assert!(b2.client_js().contains("second-q2131") && !b2.client_js().contains("third-q2131"));
    }

    #[test]
    fn a_server_of_instances_that_reloads_answers_each_name_from_every_one_after_it() {
        let dir = folder("served-reload", &[("main.qwe", CLOCK)]);
        let (_run, port) = served(&dir, "2", &["--reload"], &support::temp_dir("f123-130-q2131-reload-keys"));
        let before = every_name_is_answered(port, 12);
        std::fs::write(dir.join("main.qwe"), CLOCK.replace("hidden", "unseen")).unwrap();
        // Until both instances answer with the program as it is now: twelve pages in a row.
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut new = 0;
        while new < 12 {
            assert!(Instant::now() < deadline, "the change was not loaded by both instances");
            if support::send(port, "GET", "/", &[], "").body.contains("unseen") {
                new += 1;
            } else {
                new = 0;
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let after = every_name_is_answered(port, 12);
        assert!(after.iter().filter(|n| n.contains("/_quillo/b/")).all(|n| !before.contains(n)), "{:?} {:?}", before, after);
    }

    /// A top level that does something once (rows written where there are none), and whose
    /// later loads each wait for the others to arrive: they do only where they load side by
    /// side. One that waited out its 20 s alone says so in its row.
    const BESIDE: &str = r#"db.open("loads.db")
db.exec("create table if not exists loads (id integer primary key, alone int not null)")
db.exec("create table if not exists seeds (id integer primary key, name text not null)")
if db.one("select count(*) as n from seeds").n == 0 {
    db.exec("insert into seeds (name) values ('first')")
}
let before = db.one("select count(*) as n from loads").n
let me = db.one("insert into loads (alone) values (0) returning id").id
let waited = 0
if before > 0 {
    while db.one("select count(*) as n from loads").n < 4 && waited < 2000 {
        sleep(10)
        waited += 1
    }
    if waited >= 2000 {
        db.exec("update loads set alone = 1 where id = ?", me)
    }
}
route GET / = db.query("select id, alone from loads order by id")
route GET /seeds = db.query("select name from seeds")
"#;

    #[test]
    fn the_first_instance_loads_alone_and_the_others_side_by_side() {
        for n in [4, 2, 3] {
            let dir = folder(&format!("beside-{}", n), &[("main.qwe", &BESIDE.replace("< 4", &format!("< {}", n)))]);
            let (_run, port) = served(&dir, &n.to_string(), &[], &support::temp_dir("f123-130-q2131-beside-keys"));
            // Each load after the first saw the others arrive: none waited alone.
            let rows: Vec<String> = (1..=n).map(|i| format!("{{\"id\":{},\"alone\":0}}", i)).collect();
            assert_eq!(support::send(port, "GET", "/", &[], "").body, format!("[{}]", rows.join(",")), "{} instances", n);
            // And the first had loaded before any of them began: what it wrote where there was
            // nothing is written once.
            assert_eq!(support::send(port, "GET", "/seeds", &[], "").body, "[{\"name\":\"first\"}]", "{} instances", n);
        }
    }

    #[test]
    fn a_later_instance_that_fails_to_load_ends_the_start() {
        // Loads once; the loads after it divide by zero.
        let src = "db.open(\"loads.db\")\ndb.exec(\"create table if not exists loads (id integer primary key)\")\nlet before = db.one(\"select count(*) as n from loads\").n\ndb.exec(\"insert into loads default values\")\nfn zero() = 0\nif before > 0 {\n    print(1 / zero())\n}\nroute GET / = \"hi\"\n";
        let dir = folder("later-fails", &[("main.qwe", src)]);
        let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe", "--port", "0", "--instances", "3"]).current_dir(&dir).env("QUILLO_SECRET", "test secret for the tests").env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{}", said);
        assert!(said.contains("main.qwe:7") && said.contains("division by zero"), "{}", said);
        assert!(!said.contains("listening"), "{}", said);
    }

    #[test]
    fn instances_started_on_what_quillo_build_kept_answer_the_same() {
        let dir = folder("built", &[("main.qwe", CLOCK)]);
        // The key a build signs with, in a folder the program does not reach.
        let keys = support::temp_dir("f123-130-q2131-built-keys");
        let built = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["build", "main.qwe"]).current_dir(&dir).env("XDG_CACHE_HOME", &keys).env_remove("QUILLO_RUNTIME_COVERAGE").env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null()).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        assert!(dir.join(".quillo/client/manifest.json").is_file());
        // `--no-build`: a start that compiles nothing, so each instance's code is the kept one.
        let (_run, port) = served(&dir, "2", &["--no-build"], &keys);
        let names = every_name_is_answered(port, 24);
        // The page's bundle is the one the build kept, for both: one name, the file's.
        let kept: Vec<String> = std::fs::read_dir(dir.join(".quillo/client/b")).unwrap().map(|f| format!("/_quillo/b/{}", f.unwrap().file_name().to_string_lossy())).collect();
        assert_eq!(names.iter().filter(|n| n.contains("/_quillo/b/")).collect::<Vec<_>>(), kept.iter().collect::<Vec<_>>(), "{:?}", names);
    }
}

/// FEEDBACK125.md, Q-2036 (branch feedback123-130): a start held to `--secure`, or given
/// `--no-core-dumps`, leaves no core file for a crash to write its secrets into.
#[cfg(unix)]
mod q2036_no_core_file {
    use super::support;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Records the limits it was started with, soft then hard, and stays.
    const LIMITS: &str = "sh -c 'ulimit -c > limit.txt; ulimit -Hc >> limit.txt; sleep 60'";

    fn folder(name: &str) -> PathBuf {
        let d = support::temp_dir(&format!("f123-130-q2036-{}", name));
        std::fs::write(d.join("main.qwe"), "route GET / = \"served\"\n").unwrap();
        d
    }

    /// `quillo run main.qwe <args>` in `dir`, on a port the system picks.
    fn served(dir: &Path, args: &[&str]) -> (support::Guard, u16) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
            .args(["run", "main.qwe", "--port", "0"])
            .args(args)
            .current_dir(dir)
            .env("QUILLO_SECRET", "a secret of sixty-four characters for the tests of FEEDBACK125 ..")
            .env_remove("QUILLO_POLICY")
            .env_remove("QUILLO_POLICY_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("cannot start quillo");
        support::stop_with_tests(&child);
        let port = support::port_in_stderr(&mut child, "main.qwe", Instant::now() + Duration::from_secs(60));
        (support::Guard::new(child), port)
    }

    /// What the command of `--with` wrote of its limits, once both lines are there.
    fn limits_of_what_it_started(dir: &Path) -> String {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let said = std::fs::read_to_string(dir.join("limit.txt")).unwrap_or_default();
            if said.lines().count() == 2 {
                return said;
            }
            assert!(Instant::now() < deadline, "the command wrote no limits: {:?}", said);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn what_the_server_starts_can_write_no_core_file_either() {
        // As this test's own children have them: what a server not told so passes on.
        let own = Command::new("sh").args(["-c", "ulimit -c; ulimit -Hc"]).output().unwrap();
        let own = String::from_utf8_lossy(&own.stdout).into_owned();
        for (name, args, want) in [
            ("plain", &["--with", LIMITS][..], own.as_str()),
            ("told", &["--no-core-dumps", "--with", LIMITS], "0\n0\n"),
            ("told-twice", &["--with", LIMITS, "--no-core-dumps", "--no-core-dumps"], "0\n0\n"),
        ] {
            let dir = folder(name);
            let (_run, port) = served(&dir, args);
            assert_eq!(limits_of_what_it_started(&dir), want, "{}", name);
            // And it serves as it did.
            assert_eq!(support::send(port, "GET", "/", &[], "").body, "served", "{}", name);
        }
    }

    /// The line of a process's limits for core files, as Linux shows it.
    #[cfg(target_os = "linux")]
    fn core_limit(pid: &str) -> String {
        let all = std::fs::read_to_string(format!("/proc/{}/limits", pid)).unwrap();
        all.lines().find(|l| l.starts_with("Max core file size")).expect("the line").split_whitespace().skip(4).take(2).collect::<Vec<_>>().join(" ")
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_process_has_no_core_file_and_is_not_dumped() {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: no argument, no failure.
        let me = unsafe { libc::getuid() };
        let owner = |pid: u32| std::fs::metadata(format!("/proc/{}/environ", pid)).unwrap().uid();
        for (name, args, held) in [("plain", &[][..], false), ("secure", &["--secure"][..], true), ("option", &["--no-core-dumps"][..], true), ("both", &["--secure", "--no-core-dumps", "--instances", "2"][..], true)] {
            let dir = folder(&format!("proc-{}", name));
            let (run, port) = served(&dir, args);
            assert_eq!(support::send(port, "GET", "/", &[], "").body, "served", "{}", name);
            let pid = run.0.id();
            // Soft and hard, both none; a start not told so keeps this test's own.
            assert_eq!(core_limit(&pid.to_string()), if held { "0 0".to_string() } else { core_limit("self") }, "{}", name);
            // A process that is not dumped has its /proc files owned by root, so that no other
            // process of its user reads its memory or its environment. (As root, they are root's
            // either way, and only the limit is told apart.)
            assert_eq!(owner(pid), if held { 0 } else { me }, "{}", name);
        }
    }
}

/// FEEDBACK125.md, Q-2037: an HTTPS door took the provider's default key-exchange list, which
/// has one post-quantum group. Under `--post-quantum require` a client held to ML-KEM-1024 or
/// to the hybrid on P-256 was refused, without it such a client ended on a classical curve,
/// and nothing named the groups. Now every door takes the provider's four post-quantum groups,
/// and a policy's `[run] tls_groups` names the list.
///
/// The peer is rustls itself, held to the groups a test names, as in `tests/feedback117.rs`:
/// no `openssl` that knows ML-KEM is needed.
mod q2037_the_groups_a_door_takes {
    use super::support;
    use rustls::crypto::aws_lc_rs::kx_group::{MLKEM1024, MLKEM768, SECP256R1, SECP256R1MLKEM768, SECP384R1, SECP384R1MLKEM1024, X25519, X25519MLKEM768};
    use rustls::crypto::SupportedKxGroup;
    use rustls::{NamedGroup, ProtocolVersion};
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    pub(super) type Kx = &'static dyn SupportedKxGroup;
    pub(super) type Versions = &'static [&'static rustls::SupportedProtocolVersion];
    pub(super) const V13: Versions = &[&rustls::version::TLS13];
    const V12: Versions = &[&rustls::version::TLS12];
    const BOTH: Versions = &[&rustls::version::TLS13, &rustls::version::TLS12];

    /// What its connection settled on, as the program is told it; and a channel, so that
    /// WebTransport has a listener.
    const PAGE: &str = "channel.on(\"room\", (m, peer) => { })\nroute GET / = `group ${request.tls.group ?? \"-\"} ${request.tls.version}`\n";

    fn folder(name: &str, policy: Option<&str>) -> PathBuf {
        let d = support::temp_dir(&format!("q2037-{}", name));
        std::fs::write(d.join("main.qwe"), PAGE).unwrap();
        if let Some(text) = policy {
            std::fs::write(d.join("quillo.policy"), text).unwrap();
        }
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
        std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
        std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
        d
    }

    pub(super) fn quillo(d: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_quillo"));
        c.args(args).current_dir(d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null());
        c
    }

    /// `quillo run` of the program in `d` with its certificate, `how` and `more`.
    fn started(d: &Path, how: &[&str], more: &[&str]) -> (support::Guard, u16) {
        let mut child = quillo(d, &["run", "--port", "0", "--tls-cert", "cert.pem", "--tls-key", "key.pem"]).args(how).args(more).arg("main.qwe").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("start quillo");
        let port = support::port_in_stderr(&mut child, "main.qwe", Instant::now() + Duration::from_secs(20));
        (support::Guard::new(child), port)
    }

    fn https(d: &Path, more: &[&str]) -> (support::Guard, u16) {
        started(d, &["--https", "--no-wt"], more)
    }

    /// A command that ends by itself: its code, and what it said.
    fn said(d: &Path, args: &[&str]) -> (Option<i32>, String) {
        let out = quillo(d, args).output().unwrap();
        (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    /// A client that takes any certificate: the tests are of the key exchange.
    #[derive(Debug)]
    struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

    impl rustls::client::danger::ServerCertVerifier for AnyCert {
        fn verify_server_cert(&self, _: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }

        fn verify_tls13_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }

    /// A client held to `groups`, in that order, and to `versions`.
    pub(super) fn client(groups: &[Kx], versions: Versions) -> rustls::ClientConfig {
        let mut p = rustls::crypto::aws_lc_rs::default_provider();
        p.kx_groups = groups.to_vec();
        let p = Arc::new(p);
        rustls::ClientConfig::builder_with_provider(p.clone()).with_protocol_versions(versions).unwrap().dangerous().with_custom_certificate_verifier(Arc::new(AnyCert(p))).with_no_client_auth()
    }

    /// `GET path` from such a client: the group and the version it settled on and the answer's
    /// body; `None` where the handshake was refused.
    fn asked(port: u16, path: &str, groups: &[Kx], versions: Versions) -> Option<(NamedGroup, ProtocolVersion, String)> {
        let mut conn = rustls::ClientConnection::new(Arc::new(client(groups, versions)), "localhost".try_into().unwrap()).unwrap();
        let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut answer = Vec::new();
        {
            let mut tls = rustls::Stream::new(&mut conn, &mut sock);
            tls.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
            // The server closes after the answer; a close with no notice still leaves what was read.
            let _ = tls.read_to_end(&mut answer);
        }
        let answer = String::from_utf8_lossy(&answer).to_string();
        let (head, body) = answer.split_once("\r\n\r\n")?;
        assert!(head.starts_with("HTTP/1.1 200"), "{}", answer);
        Some((conn.negotiated_key_exchange_group()?.name(), conn.protocol_version()?, body.to_string()))
    }

    /// The group a client held to `groups` settled on, which the program was told the same.
    fn served(port: u16, groups: &[Kx], versions: Versions) -> Option<NamedGroup> {
        let (group, version, body) = asked(port, "/", groups, versions)?;
        let v = if version == ProtocolVersion::TLSv1_3 { "1.3" } else { "1.2" };
        assert_eq!(body, format!("group {:?} {}", group, v));
        Some(group)
    }

    const POST_QUANTUM: [(Kx, NamedGroup); 4] = [(X25519MLKEM768, NamedGroup::X25519MLKEM768), (SECP256R1MLKEM768, NamedGroup::secp256r1MLKEM768), (MLKEM1024, NamedGroup::MLKEM1024), (MLKEM768, NamedGroup::MLKEM768)];
    const CLASSICAL: [(Kx, NamedGroup); 2] = [(X25519, NamedGroup::X25519), (SECP256R1, NamedGroup::secp256r1)];
    /// The two on P-384, which a door takes only where a policy names them (the user's
    /// decision of 2026-12-15, with rustls 0.23.49): the hybrid first.
    const BY_NAME: [(Kx, NamedGroup); 2] = [(SECP384R1MLKEM1024, NamedGroup::secp384r1MLKEM1024), (SECP384R1, NamedGroup::secp384r1)];

    /// A QUIC handshake with `groups` alone and `alpn`, to `port`: whether it connected.
    fn quic_connects(port: u16, groups: &[Kx], alpn: &[u8]) -> bool {
        let mut cfg = client(groups, V13);
        cfg.alpn_protocols = vec![alpn.to_vec()];
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let quic = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(cfg).unwrap()));
            let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
            endpoint.set_default_client_config(quic);
            let ok = matches!(tokio::time::timeout(Duration::from_secs(20), endpoint.connect(format!("127.0.0.1:{port}").parse().unwrap(), "localhost").unwrap()).await, Ok(Ok(_)));
            endpoint.close(0u32.into(), b"done");
            ok
        })
    }

    /// WebTransport's listener opens a moment after the HTTP port: a handshake that `groups`
    /// should pass, tried until it does.
    fn listens(port: u16, groups: &[Kx]) -> bool {
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            if quic_connects(port, groups, b"h3") {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    fn free_udp_port() -> u16 {
        loop {
            let port = support::free_port();
            if std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok() {
                return port;
            }
        }
    }

    #[test]
    fn every_post_quantum_group_is_taken_and_the_classical_ones_as_before() {
        let d = folder("default", None);
        let (_s, port) = https(&d, &["--metrics"]);
        for (kx, name) in POST_QUANTUM.iter().chain(&CLASSICAL) {
            assert_eq!(served(port, &[*kx], V13), Some(*name));
        }
        // The two on P-384 are not taken where no policy names them: a client held to one
        // of them is refused, with TLS 1.2 too.
        for (kx, name) in BY_NAME {
            assert_eq!(served(port, &[kx], BOTH), None, "{:?} is taken", name);
        }
        // A post-quantum group the client lists is taken wherever it is in its list (rustls
        // 0.23.49; before, the client's first whatever it was: Q-2038), the first of them.
        assert_eq!(served(port, &[MLKEM1024, X25519], V13), Some(NamedGroup::MLKEM1024));
        assert_eq!(served(port, &[X25519, MLKEM1024], V13), Some(NamedGroup::MLKEM1024));
        // Q-2038's own case: X25519 first, then the hybrid browsers have.
        assert_eq!(served(port, &[X25519, X25519MLKEM768], BOTH), Some(NamedGroup::X25519MLKEM768));
        assert_eq!(served(port, &[SECP256R1MLKEM768, X25519MLKEM768, X25519], BOTH), Some(NamedGroup::secp256r1MLKEM768));
        assert_eq!(served(port, &[X25519MLKEM768, MLKEM1024, SECP256R1MLKEM768, MLKEM768, X25519], BOTH), Some(NamedGroup::X25519MLKEM768));
        // A client with no post-quantum group is settled on its first curve, as before, also
        // when it lists P-384: what curl, Python, Go and Java offer ends on X25519.
        assert_eq!(served(port, &[X25519, SECP256R1, SECP384R1], BOTH), Some(NamedGroup::X25519));
        assert_eq!(served(port, &[SECP256R1, X25519], V13), Some(NamedGroup::secp256r1));
        assert_eq!(served(port, &[SECP384R1, X25519], V13), Some(NamedGroup::X25519));
        // TLS 1.2, which has none of the post-quantum groups: served with a classical one.
        for (kx, name) in CLASSICAL {
            assert_eq!(served(port, &[kx], V12), Some(name));
        }
        assert_eq!(served(port, &[MLKEM1024, SECP256R1], V12), Some(NamedGroup::secp256r1));
        // Each is counted by its name, where all but the first were `unknown`; a handshake
        // that was refused is not counted.
        let (_, _, metrics) = asked(port, "/_quillo/metrics", &[X25519], V13).unwrap();
        for line in [
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"X25519MLKEM768\"} 3",
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"secp256r1MLKEM768\"} 2",
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"secp384r1MLKEM1024\"} 0",
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"MLKEM1024\"} 3",
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"MLKEM768\"} 1",
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"X25519\"} 4",
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"secp256r1\"} 2",
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"secp384r1\"} 0",
            "quillo_tls_handshakes_total{version=\"1.3\",group=\"unknown\"} 0",
            "quillo_tls_handshakes_total{version=\"1.2\",group=\"X25519\"} 1",
            "quillo_tls_handshakes_total{version=\"1.2\",group=\"secp256r1\"} 2",
            "quillo_tls_handshakes_total{version=\"1.2\",group=\"secp384r1\"} 0",
            "quillo_tls_handshakes_total{version=\"1.2\",group=\"unknown\"} 0",
        ] {
            assert!(metrics.contains(line), "{}: {}", line, metrics);
        }
        // TLS 1.2 has no line for a group it cannot have.
        for (_, name) in POST_QUANTUM.iter().chain(&BY_NAME[..1]) {
            assert!(!metrics.contains(&format!("version=\"1.2\",group=\"{:?}\"", name)), "{}", metrics);
        }
    }

    #[test]
    fn require_takes_each_post_quantum_group_and_no_classical_one() {
        let d = folder("require", None);
        let (_s, port) = https(&d, &["--post-quantum", "require"]);
        for (kx, name) in POST_QUANTUM {
            assert_eq!(served(port, &[kx], V13), Some(name));
        }
        // No classical group, and neither of the two on P-384: the hybrid is post-quantum,
        // and still a policy's to name.
        for (kx, _) in CLASSICAL.iter().chain(&BY_NAME) {
            assert_eq!(served(port, &[*kx], V13), None, "{:?} is taken", kx.name());
            assert_eq!(served(port, &[*kx], V12), None);
        }
        assert_eq!(served(port, &[X25519, SECP256R1, SECP384R1], BOTH), None);
        // A client that lists a classical group first is asked for the key of the first
        // post-quantum one in its list.
        assert_eq!(served(port, &[X25519, MLKEM1024, X25519MLKEM768], BOTH), Some(NamedGroup::MLKEM1024));
        assert_eq!(served(port, &[SECP384R1, SECP256R1MLKEM768], V13), Some(NamedGroup::secp256r1MLKEM768));
    }

    #[test]
    fn a_policy_names_the_groups_a_door_takes() {
        // In any case, by OpenSSL's names too, one of them twice: ML-KEM-1024 and P-384.
        let d = folder("named", Some("[run]\ntls_groups = [\"mlkem1024\", \"P-384\", \"MLKEM1024\"]\n"));
        let (_s, port) = https(&d, &[]);
        assert_eq!(served(port, &[MLKEM1024], V13), Some(NamedGroup::MLKEM1024));
        assert_eq!(served(port, &[SECP384R1], V13), Some(NamedGroup::secp384r1));
        assert_eq!(served(port, &[SECP384R1], V12), Some(NamedGroup::secp384r1), "a classical group is named: TLS 1.2 stays");
        for kx in [X25519MLKEM768, SECP256R1MLKEM768, SECP384R1MLKEM1024, MLKEM768, X25519, SECP256R1] {
            assert_eq!(served(port, &[kx], BOTH), None, "{:?} is not named", kx.name());
        }
        assert_eq!(served(port, &[X25519MLKEM768, X25519, SECP256R1], BOTH), None, "what browsers offer first is not named");
        // A client that lists others first is asked for the key of the post-quantum one
        // named, wherever it is in its list (before rustls 0.23.49: the first one named, so
        // P-384 in the second case).
        assert_eq!(served(port, &[X25519MLKEM768, MLKEM1024, SECP384R1], V13), Some(NamedGroup::MLKEM1024));
        assert_eq!(served(port, &[X25519, SECP384R1, MLKEM1024], V13), Some(NamedGroup::MLKEM1024));
        assert_eq!(served(port, &[X25519, SECP384R1], V13), Some(NamedGroup::secp384r1));
        // With `--post-quantum require`, of the ones named the post-quantum one alone.
        let (_s, port) = https(&d, &["--post-quantum", "require"]);
        assert_eq!(served(port, &[MLKEM1024], V13), Some(NamedGroup::MLKEM1024));
        assert_eq!(served(port, &[SECP384R1], BOTH), None);
        assert_eq!(served(port, &[X25519MLKEM768], V13), None);
        // And `quillo policy` shows the list, by Quillo's names, each once.
        let (code, out) = said(&d, &["policy", "main.qwe"]);
        assert_eq!(code, Some(0), "{}", out);
        assert!(out.contains("  run.tls_groups = [\"MLKEM1024\", \"secp384r1\"] (quillo.policy)"), "{}", out);
    }

    #[test]
    fn one_group_named_is_the_only_one_and_tls_12_goes_with_the_classical_ones() {
        // One item, the limit below which a list is refused.
        let d = folder("one", Some("[run]\ntls_groups = [\"SecP256r1MLKEM768\"]\n"));
        let (_s, port) = https(&d, &[]);
        assert_eq!(served(port, &[SECP256R1MLKEM768], V13), Some(NamedGroup::secp256r1MLKEM768));
        for (kx, _) in POST_QUANTUM.iter().chain(&CLASSICAL).chain(&BY_NAME).filter(|(_, n)| *n != NamedGroup::secp256r1MLKEM768) {
            assert_eq!(served(port, &[*kx], V13), None, "{:?}", kx.name());
        }
        // No classical group is named, and TLS 1.2 has no other: it is not offered at all.
        for (kx, _) in CLASSICAL.iter().chain(&BY_NAME[1..]) {
            assert_eq!(served(port, &[*kx], V12), None);
        }
        assert_eq!(served(port, &[X25519, SECP256R1MLKEM768], BOTH), Some(NamedGroup::secp256r1MLKEM768));
        // All eight named, the most a list can hold: every group, the two on P-384 too.
        let all = folder("all", Some("[run]\ntls_groups = [\"X25519MLKEM768\", \"secp256r1MLKEM768\", \"SecP384r1MLKEM1024\", \"MLKEM1024\", \"MLKEM768\", \"X25519\", \"prime256v1\", \"secp384r1\"]\n"));
        let (_s, port) = https(&all, &[]);
        for (kx, name) in POST_QUANTUM.iter().chain(&CLASSICAL).chain(&BY_NAME) {
            assert_eq!(served(port, &[*kx], V13), Some(*name));
        }
        assert_eq!(served(port, &[SECP256R1], V12), Some(NamedGroup::secp256r1));
        assert_eq!(served(port, &[SECP384R1], V12), Some(NamedGroup::secp384r1));
        // With P-384 named beside the other curves, a client that lists it is moved to it,
        // whatever it lists first: rustls's ranking, and why no door takes it unasked.
        assert_eq!(served(port, &[X25519, SECP256R1, SECP384R1], V13), Some(NamedGroup::secp384r1));
        // And a post-quantum group still comes before it.
        assert_eq!(served(port, &[SECP384R1, X25519, SECP384R1MLKEM1024], V13), Some(NamedGroup::secp384r1MLKEM1024));
    }

    #[test]
    fn a_later_layer_takes_groups_away_and_adds_none() {
        let d = folder("layers", Some("[run]\ntls_groups = [\"X25519\", \"MLKEM1024\", \"secp256r1\"]\n"));
        std::fs::write(d.join("host.toml"), "[run]\ntls_groups = [\"MLKEM1024\", \"X25519MLKEM768\", \"X25519\"]\n").unwrap();
        let (_s, port) = https(&d, &["--policy", "host.toml"]);
        assert_eq!(served(port, &[MLKEM1024], V13), Some(NamedGroup::MLKEM1024));
        assert_eq!(served(port, &[X25519], BOTH), Some(NamedGroup::X25519));
        assert_eq!(served(port, &[X25519MLKEM768], V13), None, "the host's alone");
        assert_eq!(served(port, &[SECP256R1], BOTH), None, "the program's alone");
        let (_, out) = said(&d, &["policy", "--policy", "host.toml", "main.qwe"]);
        assert!(out.contains("  run.tls_groups = [\"MLKEM1024\", \"X25519\"] (quillo.policy)"), "{}", out);
        // The same list twice changes nothing.
        std::fs::write(d.join("quillo.policy"), "[run]\ntls_groups = [\"x25519\", \"x25519mlkem768\", \"mlkem1024\"]\n").unwrap();
        let (_, out) = said(&d, &["policy", "--policy", "host.toml", "main.qwe"]);
        assert!(out.contains("  run.tls_groups = [\"MLKEM1024\", \"X25519MLKEM768\", \"X25519\"] (quillo.policy)"), "{}", out);
        // Two layers with no group in common: said where the second is read, naming the first.
        std::fs::write(d.join("quillo.policy"), "[run]\ntls_groups = [\"MLKEM768\", \"P-256\"]\n").unwrap();
        for args in [&["policy", "--policy", "host.toml", "main.qwe"][..], &["run", "--policy", "host.toml", "--port", "0", "main.qwe"], &["check", "--policy", "host.toml", "main.qwe"]] {
            let (code, out) = said(&d, args);
            assert_eq!(code, Some(2), "{:?}: {}", args, out);
            assert_eq!(out.trim_end(), "quillo: quillo.policy:2: `tls_groups` leaves no key-exchange group: host.toml takes MLKEM1024, X25519MLKEM768, X25519 only", "{:?}", args);
        }
    }

    #[test]
    fn a_start_with_no_group_left_stops_before_any_door_opens() {
        let none = "no key-exchange group is left for HTTPS: `tls_groups = [X25519, secp256r1]` in quillo.policy names no post-quantum group, and post-quantum is required (`--post-quantum require`)";
        let why = format!("quillo: {none}");
        let d = folder("none-left", Some("[run]\ntls_groups = [\"x25519\", \"prime256v1\"]\n"));
        // With HTTPS and without: WebTransport's listener has the same groups.
        for more in [&["--https"][..], &[], &["--no-wt"], &["--https", "--tls-min", "1.2"]] {
            let (code, out) = said(&d, &[&["run", "--port", "0", "--tls-cert", "cert.pem", "--tls-key", "key.pem", "--post-quantum", "require"], more, &["main.qwe"]].concat());
            assert_eq!(code, Some(2), "{:?}: {}", more, out);
            assert!(out.lines().any(|l| l == why), "{:?}: {}", more, out);
            assert!(!out.contains("http://") && !out.contains("https://"), "nothing listens: {}", out);
        }
        // Without the option the same policy starts, and takes what it names.
        let (_s, port) = https(&d, &[]);
        assert_eq!(served(port, &[X25519], BOTH), Some(NamedGroup::X25519));
        assert_eq!(served(port, &[X25519MLKEM768], V13), None);
        drop(_s);
        // Required by a layer of the policy, where the list is another layer's: the policy
        // itself cannot be met, and every command that reads it says so, naming the layer
        // that made it so.
        std::fs::write(d.join("host.toml"), "[run]\npost_quantum = \"require\"\n").unwrap();
        for args in [&["run", "--policy", "host.toml", "--port", "0", "main.qwe"][..], &["policy", "--policy", "host.toml", "main.qwe"], &["check", "--policy", "host.toml", "main.qwe"]] {
            let (code, out) = said(&d, args);
            assert_eq!(code, Some(2), "{:?}: {}", args, out);
            assert_eq!(out.trim_end(), format!("quillo: quillo.policy: {none}"), "{:?}", args);
        }
        // In one file, the list before the word or after it.
        for text in ["[run]\npost_quantum = \"require\"\ntls_groups = [\"x25519\", \"prime256v1\"]\n", "[run]\ntls_groups = [\"x25519\", \"prime256v1\"]\npost_quantum = \"require\"\n"] {
            let one = folder("none-left-one-file", Some(text));
            let (code, out) = said(&one, &["check", "main.qwe"]);
            assert_eq!(code, Some(2), "{}", out);
            assert_eq!(out.trim_end(), format!("quillo: quillo.policy: {none}"));
        }
        // One post-quantum group among them is enough.
        std::fs::write(d.join("quillo.policy"), "[run]\ntls_groups = [\"x25519\", \"prime256v1\", \"MLKEM768\"]\n").unwrap();
        let (_s, port) = https(&d, &["--policy", "host.toml"]);
        assert_eq!(served(port, &[MLKEM768], V13), Some(NamedGroup::MLKEM768));
        assert_eq!(served(port, &[X25519], BOTH), None);
    }

    #[test]
    fn what_is_no_list_of_groups_is_refused_and_says_what_is() {
        let known = "X25519MLKEM768, secp256r1MLKEM768, secp384r1MLKEM1024, MLKEM1024, MLKEM768, X25519, secp256r1, secp384r1";
        for (value, why) in [
            ("[]", format!("quillo.policy:2: `tls_groups` names at least one key-exchange group: {known}")),
            // A hybrid no library has: refused by name, so no start believes it is held to it.
            ("[\"SecP521r1MLKEM1024\"]", format!("quillo.policy:2: `SecP521r1MLKEM1024` is no key-exchange group Quillo has: `tls_groups` takes {known}")),
            ("[\"MLKEM1024\", \"ffdhe2048\"]", format!("quillo.policy:2: `ffdhe2048` is no key-exchange group Quillo has: `tls_groups` takes {known}")),
            ("[\"MLKEM512\"]", format!("quillo.policy:2: `MLKEM512` is no key-exchange group Quillo has: `tls_groups` takes {known}")),
            ("[\"\"]", format!("quillo.policy:2: `` is no key-exchange group Quillo has: `tls_groups` takes {known}")),
            ("[\" X25519\"]", format!("quillo.policy:2: ` X25519` is no key-exchange group Quillo has: `tls_groups` takes {known}")),
            // Letters that only look the same, and a name with more after it.
            ("[\"Ｘ25519\"]", format!("quillo.policy:2: `Ｘ25519` is no key-exchange group Quillo has: `tls_groups` takes {known}")),
            ("[\"MLKEM10240\"]", format!("quillo.policy:2: `MLKEM10240` is no key-exchange group Quillo has: `tls_groups` takes {known}")),
            ("\"X25519\"", "quillo.policy:2: `tls_groups` is a list: [\"...\", ...]".to_string()),
            ("true", "quillo.policy:2: `tls_groups` is a list: [\"...\", ...]".to_string()),
            ("1024", "quillo.policy:2: `tls_groups` is a list: [\"...\", ...]".to_string()),
        ] {
            let d = folder("wrong", Some(&format!("[run]\ntls_groups = {value}\n")));
            for args in [&["check", "main.qwe"][..], &["run", "--port", "0", "main.qwe"]] {
                let (code, out) = said(&d, args);
                assert_eq!(code, Some(2), "{}: {}", value, out);
                assert_eq!(out.trim_end(), format!("quillo: {why}"), "{}", value);
            }
        }
        // Two names in one text are one name, which is none Quillo has (the reader refused a
        // comma inside an item before Q-2040, in words of its own).
        let d = folder("two-in-one", Some("[run]\ntls_groups = [\"X25519,MLKEM768\"]\n"));
        let (code, out) = said(&d, &["run", "--port", "0", "main.qwe"]);
        assert_eq!(code, Some(2), "{}", out);
        assert_eq!(out.trim_end(), format!("quillo: quillo.policy:2: `X25519,MLKEM768` is no key-exchange group Quillo has: `tls_groups` takes {known}"));
        // The key under another table is no key the policy has.
        let d = folder("elsewhere", Some("[limits]\ntls_groups = [\"X25519\"]\n"));
        let (code, out) = said(&d, &["check", "main.qwe"]);
        assert_eq!(code, Some(2), "{}", out);
        assert!(out.contains("tls_groups"), "{}", out);
    }

    #[test]
    fn http2_http3_and_webtransport_take_the_same_groups() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let h2 = |port: u16, groups: &[Kx]| {
            let mut cfg = client(groups, V13);
            cfg.alpn_protocols = vec![b"h2".to_vec()];
            rt.block_on(async {
                let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect("localhost".try_into().unwrap(), tcp).await.ok().and_then(|tls| tls.get_ref().1.negotiated_key_exchange_group().map(|g| g.name()))
            })
        };
        // No policy: each post-quantum group, on each door.
        let d = folder("doors", None);
        let (_s, port) = started(&d, &["--https", "--no-wt"], &[]);
        for (kx, name) in POST_QUANTUM {
            assert_eq!(h2(port, &[kx]), Some(name));
            assert!(quic_connects(port, &[kx], b"h3"), "HTTP/3 with {:?}", name);
        }
        assert!(quic_connects(port, &[X25519], b"h3"));
        for (kx, name) in BY_NAME {
            assert_eq!(h2(port, &[kx]), None, "HTTP/2 with {:?}, which no policy names", name);
            assert!(!quic_connects(port, &[kx], b"h3"), "HTTP/3 with {:?}, which no policy names", name);
        }
        // WebTransport's own listener, which a server without `--https` has too: with the
        // certificate given, and with the one Quillo makes itself.
        for how in [&[][..], &["--watch"]] {
            let wt = free_udp_port();
            let (_s, port) = started(&d, how, &["--wt-port", &wt.to_string()]);
            // The listener opens when the first page asks how to connect.
            assert_eq!(support::send(port, "POST", "/_quillo/wt-ticket", &[], "{}").status, 200);
            assert!(listens(wt, &[X25519MLKEM768]), "{:?}", how);
            for (kx, name) in POST_QUANTUM.iter().chain(&CLASSICAL) {
                assert!(quic_connects(wt, &[*kx], b"h3"), "WebTransport with {:?} ({:?})", name, how);
            }
            for (kx, name) in BY_NAME {
                assert!(!quic_connects(wt, &[kx], b"h3"), "WebTransport with {:?}, which no policy names ({:?})", name, how);
            }
        }
        // A policy's list holds at each of them.
        let d = folder("doors-named", Some("[run]\ntls_groups = [\"MLKEM1024\", \"secp256r1\"]\n"));
        let (_s, port) = started(&d, &["--https", "--no-wt"], &[]);
        assert_eq!(h2(port, &[MLKEM1024]), Some(NamedGroup::MLKEM1024));
        assert_eq!(h2(port, &[X25519MLKEM768, X25519]), None);
        assert!(quic_connects(port, &[MLKEM1024], b"h3") && quic_connects(port, &[SECP256R1], b"h3"));
        assert!(!quic_connects(port, &[X25519MLKEM768, X25519], b"h3"), "HTTP/3 with what is not named");
        let wt = free_udp_port();
        let (_s, port) = started(&d, &[], &["--wt-port", &wt.to_string()]);
        assert_eq!(support::send(port, "POST", "/_quillo/wt-ticket", &[], "{}").status, 200);
        assert!(listens(wt, &[MLKEM1024]));
        assert!(quic_connects(wt, &[SECP256R1], b"h3"));
        assert!(!quic_connects(wt, &[X25519MLKEM768, X25519, SECP384R1], b"h3"), "WebTransport with what is not named");
        // The P-384 hybrid named: taken at each door, alone.
        let d = folder("doors-p384", Some("[run]\ntls_groups = [\"secp384r1mlkem1024\"]\n"));
        let (_s, port) = started(&d, &["--https", "--no-wt", "--post-quantum", "require"], &[]);
        assert_eq!(served(port, &[SECP384R1MLKEM1024], V13), Some(NamedGroup::secp384r1MLKEM1024));
        assert_eq!(served(port, &[X25519MLKEM768, SECP384R1, SECP384R1MLKEM1024], BOTH), Some(NamedGroup::secp384r1MLKEM1024));
        assert_eq!(h2(port, &[SECP384R1MLKEM1024]), Some(NamedGroup::secp384r1MLKEM1024));
        assert!(quic_connects(port, &[SECP384R1MLKEM1024], b"h3"));
        for kx in [X25519MLKEM768, MLKEM1024, SECP384R1, X25519] {
            assert_eq!(served(port, &[kx], BOTH), None, "{:?} is not named", kx.name());
            assert!(!quic_connects(port, &[kx], b"h3"), "HTTP/3 with {:?}", kx.name());
        }
        let wt = free_udp_port();
        let (_s, port) = started(&d, &[], &["--wt-port", &wt.to_string()]);
        assert_eq!(support::send(port, "POST", "/_quillo/wt-ticket", &[], "{}").status, 200);
        assert!(listens(wt, &[SECP384R1MLKEM1024]));
        assert!(!quic_connects(wt, &[X25519MLKEM768, SECP384R1], b"h3"));
        let (_, out) = said(&d, &["policy", "main.qwe"]);
        assert!(out.contains("  run.tls_groups = [\"secp384r1MLKEM1024\"] (quillo.policy)"), "{}", out);
    }

    /// The groups a client's first message lists, and those it sends a key for, as numbers
    /// (RFC 8446, 4.1.2: the record and handshake headers, the version, the random, the
    /// session, the suites, the compressions, then the extensions).
    fn hello_groups(cfg: rustls::ClientConfig) -> (Vec<u16>, Vec<u16>) {
        let mut conn = rustls::ClientConnection::new(Arc::new(cfg), "localhost".try_into().unwrap()).unwrap();
        let mut hello = Vec::new();
        conn.write_tls(&mut hello).unwrap();
        let u16_at = |b: &[u8], at: usize| u16::from_be_bytes([b[at], b[at + 1]]) as usize;
        assert_eq!((hello[0], hello[5]), (22, 1), "a handshake record with a ClientHello");
        let mut at = 5 + 4 + 2 + 32;
        at += 1 + hello[at] as usize;
        at += 2 + u16_at(&hello, at);
        at += 1 + hello[at] as usize;
        let end = at + 2 + u16_at(&hello, at);
        at += 2;
        let (mut listed, mut keyed) = (Vec::new(), Vec::new());
        while at < end {
            let (kind, len) = (u16_at(&hello, at), u16_at(&hello, at + 2));
            let body = &hello[at + 4..at + 4 + len];
            match kind {
                10 => listed = body[2..].chunks(2).map(|g| u16::from_be_bytes([g[0], g[1]])).collect(),
                51 => {
                    let mut i = 2;
                    while i < body.len() {
                        keyed.push(u16_at(body, i) as u16);
                        i += 4 + u16_at(body, i + 2);
                    }
                }
                _ => {}
            }
            at += 4 + len;
        }
        (listed, keyed)
    }

    /// What every call out puts on the wire is what it did before rustls 0.23.49, whose own
    /// default list has P-384 second and so sends a P-384 key with every call: the hybrid,
    /// X25519, P-256, P-384, with keys for the first two.
    #[test]
    fn a_call_out_lists_and_keys_the_groups_it_did() {
        const HYBRID: u16 = 0x11ec;
        const X: u16 = 0x001d;
        const P256: u16 = 0x0017;
        const P384: u16 = 0x0018;
        let (listed, keyed) = hello_groups((*quillo::tls::client()).clone());
        assert_eq!(listed, [HYBRID, X, P256, P384]);
        assert_eq!(keyed, [HYBRID, X]);
        // The reading itself, on lists of the test's own: one group, and the library's
        // default, which is the list this guards against.
        assert_eq!(hello_groups(client(&[SECP384R1], V13)), (vec![P384], vec![P384]));
        assert_eq!(hello_groups(client(&[MLKEM1024, SECP256R1], BOTH)).0, [0x0202, P256]);
        let library = rustls::crypto::aws_lc_rs::default_provider().kx_groups;
        assert_eq!(hello_groups(client(&library, BOTH)).0, [HYBRID, P384, X, P256]);
    }

    #[test]
    fn a_call_out_offers_what_it_did_and_the_names_are_read_in_any_case() {
        // What Quillo offers a server it calls is not what its own doors take: the provider's
        // own list, the hybrid first.
        let offered = quillo::tls::groups();
        assert_eq!(offered, ["X25519MLKEM768", "X25519", "secp256r1", "secp384r1"]);
        // No policy in this process: every group known but the two on P-384, which a door
        // takes where a policy names them.
        assert_eq!(quillo::tls::group_names(), ["X25519MLKEM768", "secp256r1MLKEM768", "secp384r1MLKEM1024", "MLKEM1024", "MLKEM768", "X25519", "secp256r1", "secp384r1"]);
        assert_eq!(quillo::tls::server_groups().unwrap(), ["X25519MLKEM768", "secp256r1MLKEM768", "MLKEM1024", "MLKEM768", "X25519", "secp256r1"]);
        for (said, name) in [("X25519MLKEM768", "X25519MLKEM768"), ("x25519mlkem768", "X25519MLKEM768"), ("SecP256r1MLKEM768", "secp256r1MLKEM768"), ("MLKEM1024", "MLKEM1024"), ("mlkem768", "MLKEM768"), ("x25519", "X25519"), ("P-256", "secp256r1"), ("p-256", "secp256r1"), ("PRIME256V1", "secp256r1"), ("SECP256R1", "secp256r1"), ("P-384", "secp384r1"), ("secp384r1", "secp384r1"), ("SecP384r1MLKEM1024", "secp384r1MLKEM1024"), ("secp384r1mlkem1024", "secp384r1MLKEM1024")] {
            assert_eq!(quillo::tls::group_named(said), Some(name), "{}", said);
        }
        for said in ["", "X25519 ", "P256", "P-521", "secp521r1", "X448", "MLKEM512", "secp384r1MLKEM768", "secp384r1MLKEM10240", "P-384MLKEM1024", "X25519MLKEM768\0", "ｘ25519"] {
            assert_eq!(quillo::tls::group_named(said), None, "{:?}", said);
        }
        for (name, post_quantum) in [("X25519MLKEM768", true), ("secp256r1MLKEM768", true), ("secp384r1MLKEM1024", true), ("MLKEM1024", true), ("MLKEM768", true), ("X25519", false), ("secp256r1", false), ("secp384r1", false), ("x25519mlkem768", false), ("", false)] {
            assert_eq!(quillo::tls::is_post_quantum_name(name), post_quantum, "{}", name);
        }
    }
}

/// FEEDBACK125.md, Q-2040: a list in a policy was split at every comma, inside quotes too, so
/// a text with a comma in it could not be an item: `[fs] paths = ["/srv/reports, 2026"]` was
/// refused as "not ... a list of text".
mod q2040_a_comma_in_an_item_of_a_policys_list {
    use super::support;
    use std::process::{Command, Stdio};

    /// What `quillo policy` says of a program whose policy is `text`, and its code.
    fn policy(text: &str) -> (Option<i32>, String) {
        // A folder for each call: the tests run side by side.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let d = support::temp_dir(&format!("q2040-{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(d.join("main.qwe"), "route GET / = \"served\"\n").unwrap();
        std::fs::write(d.join("quillo.policy"), text).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["policy", "main.qwe"]).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null()).output().unwrap();
        (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    /// The paths a policy whose `[fs] paths` is `list` allows, as `quillo policy` shows them.
    fn paths(list: &str) -> String {
        let (code, out) = policy(&format!("[fs]\npaths = {list}\n"));
        assert_eq!(code, Some(0), "{}: {}", list, out);
        let line = out.lines().find(|l| l.contains("fs.paths")).unwrap_or_else(|| panic!("{}: {}", list, out));
        line.trim().trim_start_matches("fs.paths: in every one of ").trim_end_matches(" (quillo.policy)").to_string()
    }

    #[test]
    fn a_comma_inside_the_quotes_is_the_texts() {
        for (list, shown) in [
            ("[\"/srv/reports, 2026\", \"/srv/other\"]", "[/srv/reports, 2026, /srv/other]"),
            ("[\"/srv/a,b\"]", "[/srv/a,b]"),
            // At either end of the text, alone, and many.
            ("[\"/,srv/a\", \"/srv/b,\"]", "[/,srv/a, /srv/b,]"),
            ("[\"/,\"]", "[/,]"),
            ("[\"/srv/a,,,b\",\"/srv/c\"]", "[/srv/a,,,b, /srv/c]"),
            // With what else a text may hold: a bracket, a `#`, an `=`, letters of any script.
            ("[\"/srv/[a],b\", \"/srv/c # d, e\"] # the folders", "[/srv/[a],b, /srv/c # d, e]"),
            ("[\"/srv/a=b, c\"]", "[/srv/a=b, c]"),
            ("[\"/srv/gr\u{f6}\u{df}e, \u{65e5}\u{672c}\"]", "[/srv/gr\u{f6}\u{df}e, \u{65e5}\u{672c}]"),
            // A list over several lines.
            ("[\n  \"/srv/a, b\",\n  \"/srv/c\",\n]", "[/srv/a, b, /srv/c]"),
        ] {
            assert_eq!(paths(list), shown, "{}", list);
        }
    }

    #[test]
    fn the_lists_that_were_read_are_read_the_same() {
        for (list, shown) in [
            ("[\"/srv/a\"]", "[/srv/a]"),
            ("[\"/srv/a\",\"/srv/b\"]", "[/srv/a, /srv/b]"),
            ("[  \"/srv/a\"  ,  \"/srv/b\"  ]", "[/srv/a, /srv/b]"),
            // A comma after the last item, before the first, and two in a row, as before.
            ("[\"/srv/a\", \"/srv/b\",]", "[/srv/a, /srv/b]"),
            ("[,\"/srv/a\"]", "[/srv/a]"),
            ("[\"/srv/a\",,\"/srv/b\"]", "[/srv/a, /srv/b]"),
        ] {
            assert_eq!(paths(list), shown, "{}", list);
        }
    }

    #[test]
    fn what_is_no_list_of_text_is_still_refused() {
        for list in [
            // Two texts with no comma between them, and what follows a text that is no comma.
            "[\"/srv/a\" \"/srv/b\"]",
            "[\"/srv/a\"x]",
            "[\"/srv/a\"; \"/srv/b\"]",
            // Quotes that do not pair: the comma is then no place to end the text.
            "[\"/srv/a, /srv/b]",
            "[\"/srv/a\", \"/srv/b]",
            "[/srv/a\", \"/srv/b\"]",
            // What is no text at all.
            "[/srv/a]",
            "[/srv/a, /srv/b]",
            "[1, 2]",
            "[true]",
            "[\"/srv/a\", 2]",
            "[[\"/srv/a\"]]",
        ] {
            let (code, out) = policy(&format!("[fs]\npaths = {list}\n"));
            assert_eq!(code, Some(2), "{}: {}", list, out);
            assert_eq!(out.trim_end(), format!("quillo: quillo.policy: line 2: `{list}` is not true, false, a number, \"text\" or a list of \"text\""), "{}", list);
        }
    }

    #[test]
    fn the_item_is_one_text_to_the_key_that_reads_it() {
        // A folder is named by its whole path: the text that begins with the comma is one
        // item, and is told so as one.
        let (code, out) = policy("[fs]\npaths = [\",/srv/a\", \"/srv/b\"]\n");
        assert_eq!(code, Some(2), "{}", out);
        assert_eq!(out.trim_end(), "quillo: quillo.policy:2: `paths` names folders by their whole path, not \",/srv/a\"");
    }

    #[test]
    fn every_list_of_the_policy_takes_such_an_item() {
        // One reader for them all: a host pattern and a name each stay one item.
        let (code, out) = policy("[http]\nhosts = [\"api.example.com\", \"a,b.example.com\"]\n[env]\nnames = [\"A,B\", \"C\"]\n");
        assert_eq!(code, Some(0), "{}", out);
        assert!(out.contains("a,b.example.com") && out.contains("A,B"), "{}", out);
    }
}

/// FEEDBACK130.md, Q-2136 (branch feedback123-130): where a program runs as several instances,
/// each has a parse of the program of its own. One parse for them all was one count of
/// references for each function, written by every instance's thread at each call, so a request
/// that computes took twice as long with two instances busy as alone.
mod q2136_a_parse_for_each_instance {
    use super::support;
    use quillo::client::Pool;
    use quillo::server::HttpRequest;
    use quillo::Interp;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const MAIN: &str = "import lib.qwe use twice\nfn sum_to(n: int) = reduce(range(n), 0, (a, x) => a + twice(x))\nroute GET / = `first ${sum_to(10)}`\n";
    const LIB: &str = "fn twice(x: int) = x * 2\n";

    fn folder(name: &str) -> PathBuf {
        let d = support::temp_dir(&format!("f123-130-q2136-{}", name));
        std::fs::write(d.join("main.qwe"), MAIN).unwrap();
        std::fs::write(d.join("lib.qwe"), LIB).unwrap();
        d
    }

    fn instance(dir: &Path, pool: Option<&Arc<Pool>>) -> Interp {
        let mut it = Interp::new(dir);
        it.client_pool = pool.cloned();
        it.load_file(&dir.join("main.qwe")).unwrap_or_else(|e| panic!("{}", e));
        it
    }

    /// The instance's next load, as `--reload` and `--watch` make it: a new interpreter on the
    /// same lock.
    fn again(dir: &Path, it: &Interp) -> Interp {
        let mut new = Interp::with_shared(dir, it.shared.clone());
        new.client_pool = it.client_pool.clone();
        new.load_file(&dir.join("main.qwe")).unwrap_or_else(|e| panic!("{}", e));
        new
    }

    fn get(it: &mut Interp) -> String {
        let r = it.handle(&HttpRequest { method: "GET".into(), url: "/".into(), headers: vec![("Host".into(), "localhost".into())], body: Vec::new(), remote: "127.0.0.1".into() });
        assert_eq!(r.status, 200);
        r.text()
    }

    /// How many of `a`'s parsed files are the very parses `b` has.
    fn shared(a: &Interp, b: &Interp) -> usize {
        a.program.iter().filter(|x| b.program.iter().any(|y| Arc::ptr_eq(x, y))).count()
    }

    #[test]
    fn instances_have_no_parse_in_common() {
        let dir = folder("own");
        let pool = Arc::new(Pool::default());
        let (mut a, mut b, mut c) = (instance(&dir, Some(&pool)), instance(&dir, Some(&pool)), instance(&dir, Some(&pool)));
        // Two files, the one that starts the program and the one it takes from.
        assert_eq!((a.program.len(), b.program.len(), c.program.len()), (2, 2, 2));
        assert_eq!((shared(&a, &b), shared(&a, &c), shared(&b, &c)), (0, 0, 0));
        assert_eq!((get(&mut a), get(&mut b), get(&mut c)), ("first 90".to_string(), "first 90".to_string(), "first 90".to_string()));
    }

    /// One instance of a pool is the least there is: it has its parse, and a program run with no
    /// pool beside it has another.
    #[test]
    fn one_instance_of_several_and_a_program_run_once_have_no_parse_in_common() {
        let dir = folder("one-and-once");
        let pool = Arc::new(Pool::default());
        let (one, once) = (instance(&dir, Some(&pool)), instance(&dir, None));
        assert_eq!(shared(&one, &once), 0);
    }

    /// A program not run as several keeps one parse, which its reload takes: what `--watch`
    /// needs, where a save of one file must not parse a large one again (FEEDBACK15.md, Q-098).
    #[test]
    fn a_program_run_once_takes_its_parse_again_at_a_reload() {
        let dir = folder("once");
        let a = instance(&dir, None);
        let a2 = again(&dir, &a);
        assert_eq!(shared(&a, &a2), 2);
        // One file changes: the other's parse is taken again.
        std::fs::write(dir.join("main.qwe"), MAIN.replace("first", "second")).unwrap();
        let mut a3 = again(&dir, &a2);
        assert_eq!(shared(&a2, &a3), 1);
        assert_eq!(get(&mut a3), "second 90");
    }

    /// An instance's reload takes its own parses of the files that did not change, parses the
    /// one that did, and never takes another instance's.
    #[test]
    fn an_instances_reload_takes_its_own_parses_and_no_others() {
        let dir = folder("reload");
        let pool = Arc::new(Pool::default());
        let (a, b) = (instance(&dir, Some(&pool)), instance(&dir, Some(&pool)));
        let a2 = again(&dir, &a);
        assert_eq!((shared(&a, &a2), shared(&a2, &b)), (2, 0));
        std::fs::write(dir.join("lib.qwe"), "fn twice(x: int) = x * 3\n").unwrap();
        let (mut a3, mut b2) = (again(&dir, &a2), again(&dir, &b));
        assert_eq!((shared(&a2, &a3), shared(&b, &b2), shared(&a3, &b2)), (1, 1, 0));
        assert_eq!((get(&mut a3), get(&mut b2)), ("first 135".to_string(), "first 135".to_string()));
        // The instance that has not loaded the change keeps what it had.
        std::fs::write(dir.join("lib.qwe"), "fn twice(x: int) = x * 4\n").unwrap();
        let mut a4 = again(&dir, &a3);
        assert_eq!((get(&mut a4), get(&mut b2)), ("first 180".to_string(), "first 135".to_string()));
        assert_eq!(shared(&a4, &b2), 0);
    }

    /// Served: three instances answer the same, and after each change to a file every one of
    /// them answers with the program as it is now.
    #[test]
    fn a_server_of_instances_answers_the_same_from_each_and_after_every_reload() {
        let dir = folder("served");
        let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
            .args(["run", "main.qwe", "--port", "0", "--instances", "3", "--reload"])
            .current_dir(&dir)
            .env("QUILLO_SECRET", "test secret for the tests")
            .env_remove("QUILLO_POLICY")
            .env_remove("QUILLO_POLICY_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("cannot start quillo");
        support::stop_with_tests(&child);
        let port = support::port_in_stderr(&mut child, "main.qwe", Instant::now() + Duration::from_secs(60));
        let _run = support::Guard::new(child);
        // Until every instance answers `want`: eighteen answers in a row, a connection each.
        let all_say = |want: &str| {
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut same = 0;
            while same < 18 {
                assert!(Instant::now() < deadline, "not every instance answers {:?}", want);
                if support::send(port, "GET", "/", &[], "").body == want {
                    same += 1;
                } else {
                    same = 0;
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        };
        all_say("first 90");
        for (n, word) in ["second", "third", "fourth"].iter().enumerate() {
            std::fs::write(dir.join("main.qwe"), MAIN.replace("first", word)).unwrap();
            std::fs::write(dir.join("lib.qwe"), format!("fn twice(x: int) = x * {}\n", n + 3)).unwrap();
            all_say(&format!("{} {}", word, 45 * (n + 3)));
        }
    }
}

/// FEEDBACK125.md, Q-2034: a server that ends TLS itself (`--https`) under `--secure` sent no
/// `strict-transport-security`, so a visitor's later `http://` request was anyone's on the
/// path to answer. It now says a year, for this host alone, unless the program's
/// `site_headers` or the answer names the header (the user's decision of 2026-12-15).
mod q2034_https_under_secure_says_a_year {
    use super::q2037_the_groups_a_door_takes::{client, quillo, V13};
    use super::support;
    use rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::Arc;
    use std::time::Duration;

    const YEAR: &str = "max-age=31536000";
    const ROUTES: &str = r#"route GET /static/path:path = files("public", path)
route GET / = "hello"
route GET /page = <html><body><p>page</p></body></html>
route GET /go = redirect("/")
route GET /own = respond(200, "own", { "Strict-Transport-Security": "max-age=60" })
route GET /none = respond(200, "none", { "strict-transport-security": null })
route GET /s = stream((send) => send("s"))
route GET /app/in = "in"
route GET /app/deep/in = "deep"
route POST /post = "posted"
"#;

    /// A program of `ROUTES` after `top`, a file to serve, a certificate, and `policy`.
    fn folder(name: &str, top: &str, policy: Option<&str>) -> PathBuf {
        let d = support::temp_dir(&format!("q2034-{}", name));
        std::fs::write(d.join("main.qwe"), format!("{}{}", top, ROUTES)).unwrap();
        std::fs::create_dir_all(d.join("public")).unwrap();
        std::fs::write(d.join("public/a.css"), "body{}").unwrap();
        if let Some(text) = policy {
            std::fs::write(d.join("quillo.policy"), text).unwrap();
        }
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
        std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
        std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
        d
    }

    /// `quillo run` of it with `args`, what it says kept in `log`.
    fn started(d: &Path, args: &[&str]) -> (support::Guard, u16) {
        let log = std::fs::File::create(d.join("log")).unwrap();
        let mut child = quillo(d, &["run", "--port", "0"]).args(args).arg("main.qwe").env("QUILLO_SECRET", "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef").stdout(Stdio::null()).stderr(log).spawn().expect("start quillo");
        let port = support::port_in_log(&mut child, &d.join("log"), Duration::from_secs(20));
        (support::Guard::new(child), port)
    }

    const CERT: [&str; 4] = ["--tls-cert", "cert.pem", "--tls-key", "key.pem"];

    fn https(d: &Path, more: &[&str]) -> (support::Guard, u16) {
        started(d, &[&["--https", "--no-wt"][..], &CERT, more].concat())
    }

    /// The answer's head, in lower case, over HTTP/1.1 and TLS.
    fn head(port: u16, method: &str, path: &str) -> String {
        let mut conn = rustls::ClientConnection::new(Arc::new(client(&[X25519MLKEM768], V13)), "localhost".try_into().unwrap()).unwrap();
        let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut answer = Vec::new();
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        tls.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        let _ = tls.read_to_end(&mut answer);
        let answer = String::from_utf8_lossy(&answer).to_string();
        answer.split_once("\r\n\r\n").unwrap_or_else(|| panic!("no head: {:?}", answer)).0.to_ascii_lowercase()
    }

    /// Each `strict-transport-security` an answer's head has.
    fn hsts(head: &str) -> Vec<&str> {
        head.lines().filter_map(|l| l.strip_prefix("strict-transport-security: ")).collect()
    }

    /// The same over HTTP/2: the status, and each such header.
    fn hsts_h2(port: u16, path: &str) -> (u16, Vec<String>) {
        let mut cfg = client(&[X25519MLKEM768], V13);
        cfg.alpn_protocols = vec![b"h2".to_vec()];
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let tls = tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect("localhost".try_into().unwrap(), tcp).await.unwrap();
            let (mut send, conn) = h2::client::handshake(tls).await.unwrap();
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let req = http::Request::builder().method("GET").uri(format!("https://localhost{path}")).body(()).unwrap();
            let resp = send.send_request(req, true).unwrap().0.await.unwrap();
            (resp.status().as_u16(), resp.headers().get_all("strict-transport-security").iter().map(|v| v.to_str().unwrap().to_string()).collect())
        })
    }

    /// And over HTTP/3, by Quillo's own client: what it read of the header.
    fn hsts_h3(d: &Path, port: u16, path: &str) -> String {
        let call = format!("let r = http.get(\"https://127.0.0.1:{port}{path}\", {{}}, {{ ca: \"cert.pem\", http: \"3\", public_only: false }})\nprint(`${{r.status}} ${{r.headers[\"strict-transport-security\"] ?? \"none\"}} ${{r.error ?? \"\"}}`)\n");
        std::fs::write(d.join("call.qwe"), call).unwrap();
        let out = quillo(d, &["run", "call.qwe"]).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim().to_string()
    }

    fn log(d: &Path) -> String {
        std::fs::read_to_string(d.join("log")).unwrap()
    }

    #[test]
    fn every_answer_says_a_year_for_this_host_once() {
        let d = folder("year", "", None);
        let (_s, port) = https(&d, &["--secure"]);
        // Text, a page, a redirect, a streamed answer, a file, what is not there, a method
        // no route has, a HEAD and a POST: each says it once, with no `includeSubDomains`
        // and no `preload`.
        for (method, path, status) in [("GET", "/", "200"), ("GET", "/page", "200"), ("GET", "/go", "30"), ("GET", "/s", "200"), ("GET", "/static/a.css", "200"), ("GET", "/nothing", "404"), ("DELETE", "/", "405"), ("HEAD", "/", "200"), ("POST", "/post", "")] {
            let h = head(port, method, path);
            assert!(h.starts_with(&format!("http/1.1 {}", status)), "{} {}: {}", method, path, h);
            assert_eq!(hsts(&h), [YEAR], "{} {}: {}", method, path, h);
        }
        // What the answer says itself is kept, in any case of the name, and `null` is none.
        assert_eq!(hsts(&head(port, "GET", "/own")), ["max-age=60"]);
        assert_eq!(hsts(&head(port, "GET", "/none")), [""; 0]);
        // HTTP/2 and HTTP/3 say the same.
        assert_eq!(hsts_h2(port, "/"), (200, vec![YEAR.to_string()]));
        assert_eq!(hsts_h2(port, "/nothing"), (404, vec![YEAR.to_string()]));
        assert_eq!(hsts_h2(port, "/own"), (200, vec!["max-age=60".to_string()]));
        assert_eq!(hsts_h2(port, "/none"), (200, vec![]));
        assert_eq!(hsts_h3(&d, port, "/"), format!("200 {}", YEAR));
        assert_eq!(hsts_h3(&d, port, "/none"), "200 none");
        // Nothing to say at the start: it is sent.
        assert!(!log(&d).contains("strict-transport-security"), "{}", log(&d));
    }

    #[test]
    fn a_policy_that_says_secure_and_several_instances_send_it_too() {
        let d = folder("policy", "", Some("[run]\nsecure = true\n"));
        let (_s, port) = https(&d, &[]);
        assert_eq!(hsts(&head(port, "GET", "/")), [YEAR]);
        drop(_s);
        let d = folder("instances", "", None);
        let (_s, port) = https(&d, &["--secure", "--instances", "2"]);
        for _ in 0..6 {
            assert_eq!(hsts(&head(port, "GET", "/")), [YEAR]);
            assert_eq!(hsts(&head(port, "GET", "/none")), [""; 0]);
        }
        assert!(!log(&d).contains("strict-transport-security"), "{}", log(&d));
    }

    #[test]
    fn the_programs_own_rule_is_kept_by_path() {
        // Its own for the whole site, none under one path, another under a deeper one.
        let top = "site_headers({ \"Strict-Transport-Security\": \"max-age=600; includeSubDomains\" })\nsite_headers(\"/app\", { \"strict-transport-security\": null })\nsite_headers(\"/app/deep\", { \"strict-transport-security\": \"max-age=5\" })\n";
        let d = folder("own", top, None);
        let (_s, port) = https(&d, &["--secure"]);
        for path in ["/", "/page", "/nothing", "/static/a.css", "/go"] {
            assert_eq!(hsts(&head(port, "GET", path)), ["max-age=600; includesubdomains"], "{}", path);
        }
        assert_eq!(hsts(&head(port, "GET", "/app/in")), [""; 0]);
        assert_eq!(hsts(&head(port, "GET", "/app/nothing")), [""; 0]);
        assert_eq!(hsts(&head(port, "GET", "/app/deep/in")), ["max-age=5"]);
        // The answer's own over the site's.
        assert_eq!(hsts(&head(port, "GET", "/own")), ["max-age=60"]);
        assert_eq!(hsts(&head(port, "GET", "/none")), [""; 0]);
        drop(_s);
        // A rule for one path alone: Quillo's default everywhere else.
        let d = folder("one-path", "site_headers(\"/app\", { \"strict-transport-security\": null })\n", None);
        let (_s, port) = https(&d, &["--secure"]);
        assert_eq!(hsts(&head(port, "GET", "/")), [YEAR]);
        assert_eq!(hsts(&head(port, "GET", "/application")), [YEAR], "a path that only starts alike");
        assert_eq!(hsts(&head(port, "GET", "/app/in")), [""; 0]);
    }

    #[test]
    fn without_secure_nothing_is_sent_and_the_start_says_where_it_is_set() {
        let note = "quillo: note: --https answers carry no strict-transport-security";
        // As before: no header. The start names `site_headers` and `--secure`, once.
        let d = folder("plain", "", None);
        let (_s, port) = https(&d, &[]);
        for path in ["/", "/page", "/nothing"] {
            assert_eq!(hsts(&head(port, "GET", path)), [""; 0], "{}", path);
        }
        assert_eq!(hsts_h2(port, "/"), (200, vec![]));
        assert_eq!(hsts(&head(port, "GET", "/own")), ["max-age=60"]);
        let said = log(&d);
        assert_eq!(said.matches(note).count(), 1, "{}", said);
        assert!(said.contains("site_headers({ \"strict-transport-security\": \"max-age=31536000\" })") && said.contains("--secure sends it by default"), "{}", said);
        drop(_s);
        // Several instances say it once too.
        let d = folder("plain-instances", "", None);
        let (_s, port) = https(&d, &["--instances", "3"]);
        assert_eq!(hsts(&head(port, "GET", "/")), [""; 0]);
        assert_eq!(log(&d).matches(note).count(), 1, "{}", log(&d));
        drop(_s);
        // A program that says something of the header, a value or none, for any path, is told nothing.
        for (name, top) in [("value", "site_headers({ \"strict-transport-security\": \"max-age=60\" })\n"), ("null", "site_headers({ \"Strict-Transport-Security\": null })\n"), ("path", "site_headers(\"/app\", { \"strict-transport-security\": \"max-age=60\" })\n")] {
            let d = folder(&format!("plain-{}", name), top, None);
            let (_s, port) = https(&d, &[]);
            assert_eq!(hsts(&head(port, "GET", "/")), if name == "value" { vec!["max-age=60"] } else { vec![] }, "{}", name);
            assert!(!log(&d).contains(note), "{}: {}", name, log(&d));
        }
    }

    #[test]
    fn not_under_watch_and_not_over_plain_http() {
        // `--watch`: a browser would keep `localhost` to HTTPS for every program tried there.
        // With the certificate given, and with the one Quillo makes itself.
        for (name, more) in [("watch", &["--https", "--no-wt", "--watch"][..]), ("watch-secure", &["--https", "--no-wt", "--watch", "--secure"]), ("watch-cert", &["--https", "--no-wt", "--watch", "--secure", "--tls-cert", "cert.pem", "--tls-key", "key.pem"])] {
            let d = folder(name, "", None);
            let (_s, port) = started(&d, more);
            assert_eq!(hsts(&head(port, "GET", "/")), [""; 0], "{}", name);
            assert_eq!(hsts(&head(port, "GET", "/own")), ["max-age=60"], "{}", name);
            assert!(!log(&d).contains("strict-transport-security"), "{}: {}", name, log(&d));
        }
        // `--secure` over plain HTTP (a proxy ends TLS, and sends the header): none, and the
        // program's own as before.
        let d = folder("http", "", None);
        let (_s, port) = started(&d, &["--secure"]);
        let plain = |path: &str| support::send(port, "GET", path, &[], "").headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("strict-transport-security")).map(|(_, v)| v.clone()).collect::<Vec<_>>();
        assert_eq!(plain("/"), [""; 0]);
        assert_eq!(plain("/nothing"), [""; 0]);
        assert_eq!(plain("/own"), ["max-age=60"]);
        assert!(!log(&d).contains("strict-transport-security"), "{}", log(&d));
        drop(_s);
        // HTTP/3 alone beside plain HTTP (`--http3`): the pages' own port is not HTTPS, none.
        let d = folder("http3", "", None);
        let (_s, port) = started(&d, &[&["--http3", "--no-wt", "--secure"][..], &CERT].concat());
        assert_eq!(support::send(port, "GET", "/", &[], "").headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("strict-transport-security")).count(), 0);
        assert_eq!(hsts_h3(&d, port, "/"), "200 none");
    }
}

/// FEEDBACK125.md, Q-2030: a `--with` command, the stylesheet command and a plugin's build were
/// given the server's whole environment: the key that signs every session, the services'
/// secret, the database's password, every line of `.env`. They are now started without
/// Quillo's own secrets and without what a `.env` set; `--with-env NAME` gives them one all the
/// same (the user's decision of 2026-12-15).
mod q2030_a_command_beside_the_program_is_not_given_its_secrets {
    use super::support;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Quillo's own, each with a value that is looked for nowhere it should not be.
    const OWN: [&str; 11] = ["QUILLO_SECRET", "QUILLO_SERVICE_SECRET", "QUILLO_SERVICE_SECRET_PREVIOUS", "QUILLO_SERVICE_KEY", "QUILLO_APP_KEY", "QUILLO_APP_KEY_BILLING", "QUILLO_HEALTH_TOKEN", "QUILLO_REGISTRY_KEY", "QUILLO_RELEASE_KEY", "LIMER_ADMIN_SECRET", "QUILLO_SYSTEM_DB"];
    const SECRET: &str = "5ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7";

    /// A page that reads what `.env` set, styled through a command that writes down what it
    /// was given.
    const PROGRAM: &str = "style_with(\"env > style-env.txt; cat\")\ncomponent C() {\n    style css`.c { x: 1 }`\n    <p.c/>\n}\nroute GET / = <C/>\nroute GET /mine = `${env(\"DB_PASSWORD\") ?? \"none\"} ${env(\"PLAIN\") ?? \"none\"} ${env(\"ALREADY\") ?? \"none\"}`\n";

    fn folder(name: &str) -> PathBuf {
        let d = support::temp_dir(&format!("q2030-{}", name));
        std::fs::write(d.join("main.qwe"), PROGRAM).unwrap();
        // One the environment has too: the environment's stays, and is no file's.
        std::fs::write(d.join(".env"), "DB_PASSWORD=hunter2\nPLAIN=from-file\nALREADY=file\n").unwrap();
        d
    }

    /// `quillo` with an environment of this test's own: what it needs to run, Quillo's own
    /// secrets, and three names that are nobody's secret.
    fn quillo(d: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_quillo"));
        c.args(args).current_dir(d).env_clear().stdin(Stdio::null());
        for k in ["PATH", "HOME", "TMPDIR", "USER", "SYSTEMROOT", "USERPROFILE", "TEMP", "TMP", "CARGO_HOME", "RUSTUP_HOME", "LLVM_PROFILE_FILE"] {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        for k in OWN {
            c.env(k, if k == "QUILLO_SYSTEM_DB" { "system.db" } else { SECRET });
        }
        c.env("ALREADY", "real").env("OTHER_TOKEN", "not-quillos").env("QUILLO_KEYBOARD", "us");
        c
    }

    /// The server started with `args`, and what it and its commands said, once `said` is in it.
    fn served(d: &Path, args: &[&str], said: &str) -> (support::Guard, u16, String) {
        let log = std::fs::File::create(d.join("log")).unwrap();
        let mut child = quillo(d, &["run", "--port", "0"]).args(args).arg("main.qwe").stdout(Stdio::null()).stderr(log).spawn().expect("start quillo");
        let port = support::port_in_log(&mut child, &d.join("log"), Duration::from_secs(30));
        let run = support::Guard::new(child);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let text = std::fs::read_to_string(d.join("log")).unwrap();
            if text.contains(said) {
                return (run, port, text);
            }
            assert!(Instant::now() < deadline, "no {:?} in:\n{}", said, text);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The names a command that ran `env` was given: from the lines its tag marks.
    fn given(log: &str) -> Vec<String> {
        log.lines().filter_map(|l| l.strip_prefix("[env] ")).filter_map(|l| l.split_once('=')).map(|(k, _)| k.to_string()).collect()
    }

    /// The names in what the stylesheet command wrote down.
    fn styled_with(d: &Path) -> Vec<String> {
        std::fs::read_to_string(d.join("style-env.txt")).unwrap().lines().filter_map(|l| l.split_once('=')).map(|(k, _)| k.to_string()).collect()
    }

    #[test]
    fn a_with_command_and_the_stylesheet_command_are_started_without_them() {
        let d = folder("with");
        // `ZZ_LAST` is printed after `env` ends: every line of it is in the log by then.
        let (_run, port, log) = served(&d, &["--with", "env && echo ZZ_LAST=1"], "[env] ZZ_LAST=1");
        // The server keeps what is its own: the file's values, and the environment's over them.
        assert_eq!(support::send(port, "GET", "/mine", &[], "").body, "hunter2 from-file real");
        assert!(support::send(port, "GET", "/", &[], "").body.contains("<p"), "the page is made");
        for names in [given(&log), styled_with(&d)] {
            for k in OWN.iter().chain(&["DB_PASSWORD", "PLAIN", "QUILLO_ENV_FROM_FILE"]) {
                assert!(!names.iter().any(|n| n == k), "{} was given: {:?}", k, names);
            }
            // What is nobody's secret is given as before: the environment's own value of a name
            // the file has too, a token that is not Quillo's, a Quillo name with no such word.
            for k in ["PATH", "ALREADY", "OTHER_TOKEN", "QUILLO_KEYBOARD"] {
                assert!(names.iter().any(|n| n == k), "{} was not given: {:?}", k, names);
            }
        }
        assert!(log.contains("[env] ALREADY=real") && log.contains("[env] OTHER_TOKEN=not-quillos"), "{}", log);
        // No value of a secret is anywhere in what the commands said or wrote.
        assert!(!log.contains(SECRET) && !log.contains("hunter2"), "{}", log);
        let wrote = std::fs::read_to_string(d.join("style-env.txt")).unwrap();
        assert!(!wrote.contains(SECRET) && !wrote.contains("hunter2"), "{}", wrote);
        // The start says what was kept back, by name, the first eight, and how to give one.
        let line = log.lines().find(|l| l.starts_with("quillo: started `env && echo ZZ_LAST=1` beside the program")).unwrap_or_else(|| panic!("{}", log));
        assert_eq!(
            line,
            "quillo: started `env && echo ZZ_LAST=1` beside the program, without the server's secrets and what .env set (DB_PASSWORD, LIMER_ADMIN_SECRET, PLAIN, QUILLO_APP_KEY, QUILLO_APP_KEY_BILLING, QUILLO_HEALTH_TOKEN, QUILLO_REGISTRY_KEY, QUILLO_RELEASE_KEY and 5 more; --with-env NAME gives it one)"
        );
    }

    #[test]
    fn with_env_gives_a_command_one_by_name() {
        let d = folder("with-env");
        // One of Quillo's own, one the file set, and one that is not set at all.
        let (_run, port, log) = served(&d, &["--with-env", "QUILLO_SECRET", "--with", "env && echo ZZ_LAST=1", "--with-env", "DB_PASSWORD", "--with-env", "NOT_SET"], "[env] ZZ_LAST=1");
        assert!(support::send(port, "GET", "/", &[], "").body.contains("<p"));
        for names in [given(&log), styled_with(&d)] {
            for k in ["QUILLO_SECRET", "DB_PASSWORD", "ALREADY", "PATH"] {
                assert!(names.iter().any(|n| n == k), "{} was not given: {:?}", k, names);
            }
            for k in OWN[1..].iter().chain(&["PLAIN", "NOT_SET", "QUILLO_ENV_FROM_FILE"]) {
                assert!(!names.iter().any(|n| n == k), "{} was given: {:?}", k, names);
            }
        }
        assert!(log.contains(&format!("[env] QUILLO_SECRET={}", SECRET)) && log.contains("[env] DB_PASSWORD=hunter2"), "{}", log);
        // The names given are not among those the start says it kept back.
        let line = log.lines().find(|l| l.starts_with("quillo: started ")).unwrap();
        assert!(line.contains("(LIMER_ADMIN_SECRET, PLAIN, QUILLO_APP_KEY, ") && !line.contains("QUILLO_SECRET") && !line.contains("DB_PASSWORD"), "{}", line);
    }

    #[test]
    fn a_start_with_nothing_to_keep_back_says_as_before() {
        let d = support::temp_dir("q2030-nothing");
        std::fs::write(d.join("main.qwe"), "route GET / = \"hello\"\n").unwrap();
        let log = std::fs::File::create(d.join("log")).unwrap();
        let mut c = quillo(&d, &["run", "--port", "0", "--with", "env && echo ZZ_LAST=1", "main.qwe"]);
        for k in OWN {
            c.env_remove(k);
        }
        let mut child = c.stdout(Stdio::null()).stderr(log).spawn().unwrap();
        let _port = support::port_in_log(&mut child, &d.join("log"), Duration::from_secs(30));
        let _run = support::Guard::new(child);
        let deadline = Instant::now() + Duration::from_secs(20);
        let said = loop {
            let text = std::fs::read_to_string(d.join("log")).unwrap();
            if text.contains("[env] ZZ_LAST=1") {
                break text;
            }
            assert!(Instant::now() < deadline, "{}", text);
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(said.lines().any(|l| l == "quillo: started `env && echo ZZ_LAST=1` beside the program"), "{}", said);
        assert!(given(&said).iter().any(|n| n == "OTHER_TOKEN") && given(&said).iter().any(|n| n == "QUILLO_KEYBOARD"), "{}", said);
    }

    #[test]
    fn what_is_no_name_is_refused() {
        let d = folder("refused");
        for bad in ["A=B", "", "a b", "DB-PASSWORD", "$HOME", "NAME\n"] {
            let out = quillo(&d, &["run", "main.qwe", "--with-env", bad]).output().unwrap();
            let said = String::from_utf8_lossy(&out.stderr).to_string();
            assert_eq!(out.status.code(), Some(2), "{:?}: {}", bad, said);
            assert!(said.contains("quillo: --with-env is the name of a variable the commands beside the program are given all the same: --with-env DATABASE_URL"), "{:?}: {}", bad, said);
            assert!(!said.contains("listening"), "{}", said);
        }
        let out = quillo(&d, &["run", "main.qwe", "--with-env"]).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("`--with-env` needs a value"), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn a_plugins_build_is_not_given_them_either() {
        // What the build was given is read where a `build.rs` or a macro reads it: at compile time.
        let plugin = "//! version: 1.0.0\n//! effects: none\n/// What the build was given.\npub fn built_with() -> String {\n    format!(\"{} {} {} {}\", option_env!(\"QUILLO_SECRET\").is_some(), option_env!(\"DB_PASSWORD\").is_some(), option_env!(\"LIMER_ADMIN_SECRET\").is_some(), option_env!(\"OTHER_TOKEN\").unwrap_or(\"-\"))\n}\n";
        for (name, more, want) in [("kept-back", &[][..], "false false false not-quillos"), ("given", &["--with-env", "QUILLO_SECRET", "--with-env", "DB_PASSWORD"][..], "true true false not-quillos")] {
            let d = support::temp_dir(&format!("q2030-build-{}", name));
            std::fs::write(d.join("seen.qwer"), plugin).unwrap();
            std::fs::write(d.join("main.qwe"), "use \"seen.qwer\"\nprint(built_with())\n").unwrap();
            std::fs::write(d.join(".env"), "DB_PASSWORD=hunter2\n").unwrap();
            let out = quillo(&d, &["run", "main.qwe"]).args(more).env("QUILLO_NATIVE_CACHE", d.join("cache")).output().unwrap();
            let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(out.status.success(), "{}: {}", name, said);
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), want, "{}: {}", name, said);
        }
    }
}

/// FEEDBACK125.md, Q-2032 (the user's decision 11 of 2026-12-15; branch feedback123-130): a
/// signed catalog says when it was signed (`issued`) and what it is (`kind`). `quillo install`
/// refuses one older than the newest it has read from the same registry, and says when one is
/// older than 30 days. Before, last month's catalog, as well signed as today's, was taken as
/// today's, and `--force` put the plugin back to the version its fix replaced.
mod q2032_an_old_signed_catalog_is_not_taken_for_todays {
    use super::support;
    use ring::signature::KeyPair;
    use sha2::Digest;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::{Arc, Mutex};

    const DAY: u64 = 86_400;
    type Files = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    /// A registry on this machine whose files a test changes between two installs: its address
    /// stays, as a real registry's does.
    fn registry() -> (String, Files) {
        let files: Files = Arc::new(Mutex::new(Vec::new()));
        let served = files.clone();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let found = served.lock().unwrap().iter().find(|(p, _)| *p == path).map(|(_, b)| b.clone());
                let (status, body) = found.map(|b| ("200 OK", b)).unwrap_or(("404 Not Found", b"no".to_vec()));
                let _ = write!(s, "HTTP/1.1 {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", status, body.len());
                let _ = s.write_all(&body);
            }
        });
        (format!("http://{}", addr), files)
    }

    /// A registry's key, made for one test.
    struct Signer(ring::signature::Ed25519KeyPair);

    impl Signer {
        fn new() -> Signer {
            let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
            Signer(ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap())
        }

        fn key(&self) -> String {
            quillo::crypto::b64url(self.0.public_key().as_ref())
        }
    }

    fn plugin(version: &str) -> Vec<u8> {
        format!("//! Says hi.\n//! version: {}\n//!\npub fn hi() -> String {{ \"hi\".into() }}\n", version).into_bytes()
    }

    /// Puts the catalog with the plugin at `version` on the registry, signed; `says` is what the
    /// catalog says of itself beside its format (`{"kind": ..., "issued": ...}`).
    fn publish(files: &Files, signer: &Signer, version: &str, says: serde_json::Value) {
        let file = plugin(version);
        let sha: String = sha2::Sha256::digest(&file).iter().map(|b| format!("{:02x}", b)).collect();
        let mut top = serde_json::Map::new();
        top.insert("format".into(), 1.into());
        top.extend(says.as_object().unwrap().clone());
        top.insert("plugins".into(), serde_json::json!([{ "name": "hi", "title": "Hi", "version": version, "summary": "Says hi.", "group": "Text", "sha256": sha, "file": "/plugins/files/hi.qwer", "example": "/plugins/files/hi.qwe", "files": [] }]));
        let index = serde_json::Value::Object(top).to_string().into_bytes();
        let sig = format!("{}\n", quillo::crypto::b64url(signer.0.sign(&index).as_ref())).into_bytes();
        *files.lock().unwrap() = vec![("/plugins/index.json".into(), index), ("/plugins/index.json.sig".into(), sig), ("/plugins/files/hi.qwer".into(), file)];
    }

    fn now() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
    }

    /// `quillo install` in `home`, which is its HOME too: the code it ended with and what it said.
    fn install(home: &Path, registry: &str, key: Option<&str>, record: Option<&Path>, args: &[&str]) -> (Option<i32>, String) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_quillo"));
        c.arg("install").args(["--registry", registry]).args(args).current_dir(home).env("HOME", home).stdin(Stdio::null());
        for k in ["XDG_CACHE_HOME", "LOCALAPPDATA", "QUILLO_REGISTRY", "QUILLO_REGISTRY_KEY", "QUILLO_CATALOG_RECORD_DIR"] {
            c.env_remove(k);
        }
        if let Some(k) = key {
            c.args(["--registry-key", k]);
        }
        if let Some(r) = record {
            c.env("QUILLO_CATALOG_RECORD_DIR", r);
        }
        let o = c.output().expect("run quillo install");
        (o.status.code(), String::from_utf8_lossy(&o.stderr).to_string())
    }

    fn installed(home: &Path) -> Option<String> {
        std::fs::read_to_string(home.join("hi.qwer")).ok().and_then(|t| t.lines().nth(1).map(|l| l.trim_start_matches("//! version: ").to_string()))
    }

    fn says(issued: u64) -> serde_json::Value {
        serde_json::json!({ "kind": "plugins", "issued": issued })
    }

    fn home(name: &str) -> (PathBuf, PathBuf) {
        let d = support::temp_dir(&format!("q2032-{}", name));
        (d.clone(), d.join("record"))
    }

    #[test]
    fn a_catalog_older_than_the_newest_read_is_refused_and_installs_nothing() {
        let (home, record) = home("older");
        let (reg, files) = registry();
        let signer = Signer::new();
        let key = signer.key();
        let t = now();
        // Today's catalog, with the fixed plugin: installed, and its time kept.
        publish(&files, &signer, "1.0.1", says(t));
        let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["hi"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(0), Some("1.0.1")), "{}", said);
        assert!(!said.contains("warning") && !said.contains("note"), "{}", said);
        assert_eq!(std::fs::read_to_string(record.join("catalogs.txt")).unwrap(), format!("plugins {} {}\n", t, reg));
        // Yesterday's, as well signed, with the plugin before its fix: refused whatever is asked
        // of it, and the plugin here is as it was.
        publish(&files, &signer, "1.0.0", says(t - DAY));
        for args in [&["hi", "--force"][..], &["hi"], &["--update"], &["--list"], &["hi@1.0.0", "--force"]] {
            let (code, said) = install(&home, &reg, Some(&key), Some(&record), args);
            assert_eq!(code, Some(1), "{:?}: {}", args, said);
            assert!(said.starts_with(&format!("quillo install: {}/plugins/index.json: this catalog was signed on ", reg)), "{:?}: {}", args, said);
            assert!(said.contains("was read from this registry before: an old copy is being served"), "{:?}: {}", args, said);
            assert!(said.trim_end().ends_with(&format!("; if the registry did go back, remove its line from {}; nothing was installed", record.join("catalogs.txt").display())), "{:?}: {}", args, said);
            assert_eq!(installed(&home).as_deref(), Some("1.0.1"), "{:?}", args);
        }
        // One second older is older; the same catalog again, and a newer one, are taken.
        publish(&files, &signer, "1.0.0", says(t - 1));
        assert_eq!(install(&home, &reg, Some(&key), Some(&record), &["hi", "--force"]).0, Some(1));
        publish(&files, &signer, "1.0.1", says(t));
        assert_eq!(install(&home, &reg, Some(&key), Some(&record), &["hi"]).0, Some(0));
        publish(&files, &signer, "1.0.2", says(t + 1));
        let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["--update"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(0), Some("1.0.2")), "{}", said);
        assert_eq!(std::fs::read_to_string(record.join("catalogs.txt")).unwrap(), format!("plugins {} {}\n", t + 1, reg));
        // The line removed, as the refusal says: the registry may go back.
        std::fs::write(record.join("catalogs.txt"), "").unwrap();
        publish(&files, &signer, "1.0.0", says(t - DAY));
        let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["hi", "--force"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(0), Some("1.0.0")), "{}", said);
    }

    /// FEEDBACK146.md, Q-2316 (branch slow-streams): one key in 4,096 begins with `--`, and was
    /// taken for an option. The test below failed in CI with such a key (run 53102106150).
    #[test]
    fn a_registry_whose_key_begins_with_two_dashes_is_installed_from() {
        let (home, record) = home("dashes");
        let (reg, files) = registry();
        let signer = std::iter::repeat_with(Signer::new).find(|s| s.key().starts_with("--")).unwrap();
        publish(&files, &signer, "1.0.0", says(now()));
        let (code, said) = install(&home, &reg, Some(&signer.key()), Some(&record), &["hi"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(0), Some("1.0.0")), "{}", said);
        // Checked as any key: a catalog of another's is refused.
        publish(&files, &Signer::new(), "1.0.1", says(now()));
        let (code, said) = install(&home, &reg, Some(&signer.key()), Some(&record), &["hi", "--force"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(1), Some("1.0.0")), "{}", said);
        assert!(said.contains("the catalog is not signed with the registry's key"), "{}", said);
    }

    #[test]
    fn a_catalog_older_than_30_days_is_taken_and_said() {
        let (home, record) = home("aged");
        let (reg, files) = registry();
        let signer = Signer::new();
        let key = signer.key();
        // 29 days: nothing said. (To the second it is tested where the time is given: src/signed.rs.)
        publish(&files, &signer, "1.0.0", says(now() - 29 * DAY));
        let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["hi"]);
        assert_eq!(code, Some(0), "{}", said);
        assert!(!said.contains("warning"), "{}", said);
        // 31 days, and newer than the last read: taken, with a warning that names its age.
        publish(&files, &signer, "1.0.1", says(now() - 29 * DAY + 5));
        assert_eq!(install(&home, &reg, Some(&key), Some(&record), &["--update"]).0, Some(0));
        let (aged, aged_record) = self::home("aged-31");
        publish(&files, &signer, "1.0.0", says(now() - 31 * DAY));
        for args in [&["hi"][..], &["--list"]] {
            let (code, said) = install(&aged, &reg, Some(&key), Some(&aged_record), args);
            assert_eq!(code, Some(0), "{:?}: {}", args, said);
            assert!(said.starts_with(&format!("quillo install: warning: the catalog at {} was signed 31 days ago (", reg)), "{:?}: {}", args, said);
            assert!(said.contains("UTC): a registry signs its catalog anew within 30 days, so this may be an old copy, without a plugin's latest fix\n"), "{:?}: {}", args, said);
        }
        assert_eq!(installed(&aged).as_deref(), Some("1.0.0"));
        // A year old and older than the newest read here: refused, not warned of.
        let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["hi", "--force"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(1), Some("1.0.1")), "{}", said);
        assert!(!said.contains("warning"), "{}", said);
    }

    #[test]
    fn a_catalog_that_does_not_say_when_or_says_it_is_something_else() {
        let (home, record) = home("unsaid");
        let (reg, files) = registry();
        let signer = Signer::new();
        let key = signer.key();
        // Another registry's catalog with no issue time, as each was before: taken, and said.
        publish(&files, &signer, "1.0.0", serde_json::json!({}));
        let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["hi"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(0), Some("1.0.0")), "{}", said);
        assert!(said.starts_with(&format!("quillo install: note: the catalog at {} carries no issue time (`issued`), so an old copy of it cannot be told from today's\n", reg)), "{}", said);
        assert!(!record.exists(), "nothing is kept of it");
        // Once the registry has said when: one that does not is an old copy.
        publish(&files, &signer, "1.0.1", serde_json::json!({ "issued": now() }));
        let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["--update"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(0), Some("1.0.1")), "{}", said);
        assert!(!said.contains("note"), "{}", said);
        publish(&files, &signer, "1.0.0", serde_json::json!({}));
        let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["hi", "--force"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(1), Some("1.0.1")), "{}", said);
        assert!(said.contains("the catalog carries no issue time (`issued`), and one signed on ") && said.contains("an old copy of it is being served") && said.trim_end().ends_with("; nothing was installed"), "{}", said);
        // A time that is no time, and a file of another kind the same key signed: refused.
        for (top, why) in [
            (serde_json::json!({ "issued": "tomorrow" }), "the catalog's issue time (`issued`) is \"tomorrow\", not a time in seconds; nothing was installed"),
            (serde_json::json!({ "issued": -5 }), "the catalog's issue time (`issued`) is -5, not a time in seconds; nothing was installed"),
            (serde_json::json!({ "kind": "vendors", "issued": now() + 9 }), "signed as \"vendors\", not as a catalog of plugins: it is another file the same keys signed; nothing was installed"),
            (serde_json::json!({ "kind": 1 }), "signed as 1, not as a catalog of plugins: it is another file the same keys signed; nothing was installed"),
        ] {
            publish(&files, &signer, "1.0.2", top.clone());
            let (code, said) = install(&home, &reg, Some(&key), Some(&record), &["--update"]);
            assert_eq!((code, installed(&home).as_deref()), (Some(1), Some("1.0.1")), "{}: {}", top, said);
            assert_eq!(said.trim_end(), format!("quillo install: {}/plugins/index.json: {}", reg, why), "{}", top);
        }
        // The kind it is, said: taken.
        publish(&files, &signer, "1.0.2", says(now() + 1));
        assert_eq!(install(&home, &reg, Some(&key), Some(&record), &["--update"]).0, Some(0));
        assert_eq!(installed(&home).as_deref(), Some("1.0.2"));
    }

    #[test]
    fn a_registry_on_this_machine_keeps_no_record_and_an_unchecked_catalog_is_held_to_nothing() {
        let (home, _) = home("local");
        let (reg, files) = registry();
        let signer = Signer::new();
        let key = signer.key();
        // Signed, on this machine, no folder named: its port is another server's tomorrow, so
        // nothing is kept, in the user's cache or anywhere, and an older one is taken.
        publish(&files, &signer, "1.0.1", says(now()));
        assert_eq!(install(&home, &reg, Some(&key), None, &["hi"]).0, Some(0));
        publish(&files, &signer, "1.0.0", says(now() - DAY));
        let (code, said) = install(&home, &reg, Some(&key), None, &["hi", "--force"]);
        assert_eq!((code, installed(&home).as_deref()), (Some(0), Some("1.0.0")), "{}", said);
        let left: Vec<String> = std::fs::read_dir(&home).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(left, ["hi.qwer"], "nothing else is made in HOME");
        // Its age is said all the same: that needs no record.
        publish(&files, &signer, "1.0.1", says(now() - 45 * DAY));
        let (code, said) = install(&home, &reg, Some(&key), None, &["--update"]);
        assert_eq!(code, Some(0), "{}", said);
        assert!(said.contains("was signed 45 days ago"), "{}", said);
        // Taken unchecked (no key on this machine, or --unsigned): what it says of itself is
        // nobody's word, and is neither held against it nor kept.
        let (_, record) = self::home("local-record");
        for top in [serde_json::json!({ "kind": "vendors", "issued": 5 }), serde_json::json!({ "issued": "x" }), serde_json::json!({})] {
            publish(&files, &signer, "1.0.2", top.clone());
            for extra in [&[][..], &["--unsigned"]] {
                let (code, said) = install(&home, &reg, None, Some(&record), &[&["hi", "--force"][..], extra].concat());
                assert_eq!((code, installed(&home).as_deref()), (Some(0), Some("1.0.2")), "{}: {}", top, said);
                assert!(!said.contains("warning") && !said.contains("note") && !said.contains("issue"), "{}: {}", top, said);
            }
        }
        assert!(!record.exists());
    }
}

/// FEEDBACK125.md, Q-2033 (the user's decision 12 of 2026-12-15; branch feedback123-130),
/// its first part, sight: an `http.*` answer says what the TLS of its connection settled on
/// (`tls`, as `request.tls`), and each handshake a call out makes is counted by version and
/// group (`quillo_tls_client_handshakes_total`). Before, a call out settled on whatever its
/// peer offered, down to TLS 1.2 on a classical curve, and nothing said so.
mod q2033_a_call_out_says_what_its_tls_settled_on {
    use super::q2037_the_groups_a_door_takes::quillo;
    use super::support;
    use rustls::crypto::aws_lc_rs::kx_group::{MLKEM1024, SECP256R1, X25519, X25519MLKEM768};
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    pub(super) type Kx = &'static dyn rustls::crypto::SupportedKxGroup;
    pub(super) type Versions = &'static [&'static rustls::SupportedProtocolVersion];
    pub(super) const V13: Versions = &[&rustls::version::TLS13];
    pub(super) const V12: Versions = &[&rustls::version::TLS12];

    /// What each route answers: the call's status (or its error), then the answer's `tls`.
    pub(super) const PROGRAM: &str = r#"fn said(r) {
    return `${r.status ?? r.error} ${r.tls?.version ?? "-"} ${r.tls?.group ?? "-"} ${r.tls?.cipher ?? "-"}`
}
fn options(how, more) {
    return { ca: "cert.pem", public_only: false, http: how ?? "auto" } + more
}
fn held(q) {
    return { tls_min: q.min, post_quantum: q.pq }
}
route GET /floor/port:int = said(http.get(`https://localhost:${port}/`, {}, options(request.query.http, held(request.query))))
route GET /keptfloor/port:int = said(http.get(`https://localhost:${port}/`, {}, options(request.query.http, held(request.query) + { cache: 60 })))
route GET /streamfloor/port:int = said(http.stream(`https://localhost:${port}/`, (x) => x, options(request.query.http, held(request.query))))
route GET /call/port:int = said(http.get(`https://localhost:${port}/`, {}, options(request.query.http, {})))
route writes GET /post/port:int = said(http.post(`https://localhost:${port}/`, "x", {}, options(request.query.http, {})))
route GET /plain/port:int = said(http.get(`http://127.0.0.1:${port}/`, {}, { public_only: false }))
route GET /stream/port:int = said(http.stream(`https://localhost:${port}/`, (x) => x, options(request.query.http, {})))
route writes GET /save/port:int = said(http.get(`https://localhost:${port}/`, {}, options(request.query.http, { save: "out.txt" })))
route GET /kept/port:int = said(http.get(`https://localhost:${port}/`, {}, options(request.query.http, { cache: 60 })))
route GET /whole/port:int = json.stringify(http.get(`https://localhost:${port}/`, {}, options(request.query.http, {})).tls)
route GET / = "peer"
route POST / = "peer"
"#;

    /// A folder with the program and a certificate for `localhost`, which the program trusts
    /// (`ca: "cert.pem"`) and a peer serves.
    pub(super) fn folder(name: &str) -> PathBuf {
        let d = support::temp_dir(&format!("q2033-{}", name));
        std::fs::write(d.join("main.qwe"), PROGRAM).unwrap();
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        std::fs::write(d.join("cert.pem"), cert.cert.pem()).unwrap();
        std::fs::write(d.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(d.join("key.pem"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        d
    }

    /// `quillo run` of the program in `d` with `how`: over plain HTTP, the caller; with
    /// `--https` and the certificate, a peer that has HTTP/2 and HTTP/3.
    pub(super) fn started(d: &Path, how: &[&str]) -> (support::Guard, u16) {
        let mut child = quillo(d, &["run", "--port", "0"]).args(how).arg("main.qwe").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("start quillo");
        let port = support::port_in_stderr(&mut child, "main.qwe", Instant::now() + Duration::from_secs(20));
        (support::Guard::new(child), port)
    }

    /// A TLS server that speaks `versions` and takes `groups`, has no HTTP/2, and answers each
    /// request `ok` on a connection it then closes: so each call to it is a handshake.
    pub(super) fn peer(d: &Path, versions: Versions, groups: &'static [Kx]) -> u16 {
        use rustls::pki_types::pem::PemObject;
        let chain: Vec<_> = rustls::pki_types::CertificateDer::pem_file_iter(d.join("cert.pem")).unwrap().map(|c| c.unwrap()).collect();
        let key = rustls::pki_types::PrivateKeyDer::from_pem_file(d.join("key.pem")).unwrap();
        let mut p = rustls::crypto::aws_lc_rs::default_provider();
        p.kx_groups = groups.to_vec();
        let cfg = Arc::new(rustls::ServerConfig::builder_with_provider(Arc::new(p)).with_protocol_versions(versions).unwrap().with_no_client_auth().with_single_cert(chain, key).unwrap());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut sock in listener.incoming().flatten() {
                let cfg = cfg.clone();
                std::thread::spawn(move || {
                    sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                    let mut conn = rustls::ServerConnection::new(cfg).unwrap();
                    let mut tls = rustls::Stream::new(&mut conn, &mut sock);
                    let mut seen = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                        match tls.read(&mut buf) {
                            Ok(n) if n > 0 => seen.extend_from_slice(&buf[..n]),
                            _ => return,
                        }
                    }
                    let _ = tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                    let _ = tls.flush();
                    conn.send_close_notify();
                    let _ = conn.complete_io(&mut sock);
                    // Closed once the client has: with something of its still to come, the system
                    // resets the connection, and the answer is lost on the way (found with
                    // FEEDBACK143.md on a busy machine, one run in six; branch h2-waits).
                    let _ = sock.shutdown(std::net::Shutdown::Write);
                    while matches!(sock.read(&mut buf), Ok(1..)) {}
                });
            }
        });
        port
    }

    pub(super) fn get(port: u16, path: &str) -> String {
        support::send(port, "GET", path, &[], "").body
    }

    /// The caller's count of handshakes out for `version` and `group`.
    pub(super) fn counted(port: u16, version: &str, group: &str) -> u64 {
        let line = format!("quillo_tls_client_handshakes_total{{version=\"{}\",group=\"{}\"}} ", version, group);
        let text = get(port, "/_quillo/metrics");
        text.lines().find_map(|l| l.strip_prefix(&line).map(|n| n.parse().unwrap())).unwrap_or_else(|| panic!("no line {} in {}", line, text))
    }

    const HYBRID: &str = "200 1.3 X25519MLKEM768 TLS13_AES_256_GCM_SHA384";

    #[test]
    fn an_answer_says_its_connections_tls_over_each_http_version() {
        let d = folder("versions");
        let (_peer, peer) = started(&d, &["--https", "--tls-cert", "cert.pem", "--tls-key", "key.pem"]);
        let (_app, app) = started(&d, &["--metrics"]);
        // HTTP/2 where the peer has it (the default), HTTP/1.1, HTTP/2 asked for: the version,
        // the group and the suite, as `request.tls` names them.
        for path in ["/call/PORT", "/call/PORT?http=1", "/call/PORT?http=2", "/post/PORT", "/post/PORT?http=1"] {
            assert_eq!(get(app, &path.replace("PORT", &peer.to_string())), HYBRID, "{}", path);
        }
        assert_eq!(get(app, &format!("/whole/{}", peer)), r#"{"version":"1.3","group":"X25519MLKEM768","cipher":"TLS13_AES_256_GCM_SHA384"}"#);
        // HTTP/3: QUIC is TLS 1.3, and its group and suite are not told, as on the way in.
        assert_eq!(get(app, &format!("/call/{}?http=3", peer)), "200 1.3 - -");
        // An answer handed over as it arrives, one written to a file, and one kept: the
        // second time it is the kept answer, with what it said.
        assert_eq!(get(app, &format!("/stream/{}", peer)), HYBRID);
        assert_eq!(get(app, &format!("/save/{}", peer)), HYBRID);
        assert_eq!(std::fs::read_to_string(d.join("out.txt")).unwrap(), "peer");
        let before = counted(app, "1.3", "X25519MLKEM768");
        assert_eq!(get(app, &format!("/kept/{}", peer)), HYBRID);
        assert_eq!(counted(app, "1.3", "X25519MLKEM768"), before + 1);
        assert_eq!(get(app, &format!("/kept/{}", peer)), HYBRID);
        assert_eq!(counted(app, "1.3", "X25519MLKEM768"), before + 1, "a kept answer is no handshake");
        // Plain HTTP: null, and an answer over it after TLS ones is not given theirs.
        assert_eq!(get(app, &format!("/plain/{}", app)), "200 - - -");
        assert_eq!(get(app, &format!("/whole/{}", peer)).len(), 78);
        assert_eq!(get(app, &format!("/plain/{}", app)), "200 - - -");
        // A call that reached no one has no answer to say it on.
        assert!(get(app, "/call/1").starts_with("http: https://localhost:1/: connection refused"), "{}", get(app, "/call/1"));
        // HTTP/3's one handshake is counted with its group not known.
        assert_eq!(counted(app, "1.3", "unknown"), 1);
    }

    #[test]
    fn a_peer_on_tls_12_or_a_classical_group_is_seen_and_counted() {
        let d = folder("peers");
        static X: [Kx; 1] = [X25519];
        static P256: [Kx; 1] = [SECP256R1];
        static HYBRID_ONLY: [Kx; 1] = [X25519MLKEM768];
        static NOT_OFFERED: [Kx; 1] = [MLKEM1024];
        let (old, classical, nist, hybrid, other) = (peer(&d, V12, &X), peer(&d, V13, &X), peer(&d, V13, &P256), peer(&d, V13, &HYBRID_ONLY), peer(&d, V13, &NOT_OFFERED));
        let (_app, app) = started(&d, &["--metrics"]);
        // TLS 1.2: its suite is one of TLS 1.2's, and no group of its is post-quantum.
        let said = get(app, &format!("/call/{}?http=1", old));
        assert!(said.starts_with("200 1.2 X25519 TLS_ECDHE_"), "{}", said);
        assert_eq!(get(app, &format!("/call/{}?http=1", classical)), "200 1.3 X25519 TLS13_AES_256_GCM_SHA384");
        assert_eq!(get(app, &format!("/call/{}?http=1", nist)), "200 1.3 secp256r1 TLS13_AES_256_GCM_SHA384");
        assert_eq!(get(app, &format!("/call/{}?http=1", hybrid)), "200 1.3 X25519MLKEM768 TLS13_AES_256_GCM_SHA384");
        // One handshake each, by what it settled on.
        assert_eq!((counted(app, "1.2", "X25519"), counted(app, "1.3", "X25519"), counted(app, "1.3", "secp256r1"), counted(app, "1.3", "X25519MLKEM768")), (1, 1, 1, 1));
        // These peers close after each answer: a second call is a second handshake, and says
        // its own. A streamed answer, and one after a POST, the same.
        assert_eq!(get(app, &format!("/call/{}?http=1", classical)), "200 1.3 X25519 TLS13_AES_256_GCM_SHA384");
        assert_eq!(get(app, &format!("/stream/{}?http=1", old)).get(..14), Some("200 1.2 X25519"));
        assert_eq!(get(app, &format!("/post/{}?http=1", nist)), "200 1.3 secp256r1 TLS13_AES_256_GCM_SHA384");
        assert_eq!((counted(app, "1.2", "X25519"), counted(app, "1.3", "X25519"), counted(app, "1.3", "secp256r1")), (2, 2, 2));
        // With no HTTP version named, HTTP/2 is tried first on a connection of its own; this
        // peer has none, so the call is made again over HTTP/1.1: two handshakes, both counted.
        assert_eq!(get(app, &format!("/call/{}", classical)), "200 1.3 X25519 TLS13_AES_256_GCM_SHA384");
        assert_eq!(counted(app, "1.3", "X25519"), 4);
        // A handshake that fails (the peer takes one group, which a call out does not offer)
        // is not counted, and is said as it was before.
        let before: Vec<u64> = ["X25519MLKEM768", "X25519", "secp256r1", "unknown"].iter().map(|g| counted(app, "1.3", g)).collect();
        let said = get(app, &format!("/call/{}?http=1", other));
        assert!(said.starts_with(&format!("http: https://localhost:{}/: Connection Failed: tls connection init failed: ", other)), "{}", said);
        assert!(said.ends_with(" - - -"), "{}", said);
        let after: Vec<u64> = ["X25519MLKEM768", "X25519", "secp256r1", "unknown"].iter().map(|g| counted(app, "1.3", g)).collect();
        assert_eq!(before, after);
        // The door's own counter is another: no call out moved it (the caller has no HTTPS door).
        let text = get(app, "/_quillo/metrics");
        assert!(text.lines().filter(|l| l.starts_with("quillo_tls_handshakes_total{")).all(|l| l.ends_with(" 0")), "{}", text);
    }
}

// ---- FEEDBACK125, Q-2033, the floor: a call out is held to what it, or `--secure`, says --------

mod q2033_a_call_out_is_held_to_its_floor {
    use super::q2033_a_call_out_says_what_its_tls_settled_on::{counted, folder, get, peer, started, Kx, V12, V13};
    use super::q2037_the_groups_a_door_takes::quillo;
    use super::support;
    use rustls::crypto::aws_lc_rs::kx_group::{MLKEM1024, SECP256R1MLKEM768, X25519, X25519MLKEM768};
    use std::path::Path;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    static CLASSICAL: [Kx; 1] = [X25519];
    static HYBRID: [Kx; 1] = [X25519MLKEM768];
    static NIST_HYBRID: [Kx; 1] = [SECP256R1MLKEM768];
    static BIG: [Kx; 1] = [MLKEM1024];

    const TLS12: &str = "200 1.2 X25519 TLS_ECDHE_";
    const TLS13: &str = "200 1.3 X25519 TLS13_AES_256_GCM_SHA384";
    const WAY_IN: &str = "; `tls_min: \"1.2\"` on the call lets this one server in";
    const NO_PQ: &str = "offers post-quantum key exchange alone: the server has none of ML-KEM's groups, or none of what else was offered - - -";

    /// What a call to `port` says where the server has no TLS 1.3 and `from` set the floor.
    fn no13(port: u16, from: &str, way_in: &str) -> String {
        format!("http: https://localhost:{}/: the server has no TLS 1.3, and {} takes nothing older{} - - -", port, from, way_in)
    }

    /// And where the server ended a handshake that offered post-quantum groups alone.
    fn no_pq(port: u16) -> String {
        format!("http: https://localhost:{}/: the server ended the handshake, and this call (`post_quantum: \"require\"`) {}", port, NO_PQ)
    }

    /// Every count of handshakes out the caller has.
    fn counts(app: u16) -> Vec<String> {
        get(app, "/_quillo/metrics").lines().filter(|l| l.starts_with("quillo_tls_client_handshakes_total{")).map(str::to_string).collect()
    }

    #[test]
    fn a_call_says_what_its_own_handshake_may_settle_on() {
        let d = folder("own");
        let (old, classical, hybrid, nist, big) = (peer(&d, V12, &CLASSICAL), peer(&d, V13, &CLASSICAL), peer(&d, V13, &HYBRID), peer(&d, V13, &NIST_HYBRID), peer(&d, V13, &BIG));
        let (_app, app) = started(&d, &["--metrics"]);
        let call = |port: u16, how: &str| get(app, &format!("/floor/{}?{}", port, how));
        // No floor said and none in the run: as it was. `tls_min: "1.2"` and `post_quantum:
        // "prefer"` say what a call does anyway.
        for how in ["http=1", "http=1&min=1.2", "http=1&pq=prefer", "http=1&min=1.2&pq=prefer"] {
            assert!(call(old, how).starts_with(TLS12), "{}: {}", how, call(old, how));
            assert_eq!(call(classical, how), TLS13, "{}", how);
        }
        // `tls_min: "1.3"`: a server with TLS 1.2 alone is not called, over HTTP/1.1, over
        // HTTP/2 asked for, and where HTTP/2 is tried first; one with 1.3 is, on any group.
        let before = counts(app);
        for how in ["http=1&min=1.3", "http=2&min=1.3", "min=1.3", "http=1&min=1.3&pq=prefer"] {
            assert_eq!(call(old, how), no13(old, "this call (`tls_min: \"1.3\"`)", ""), "{}", how);
        }
        assert_eq!(get(app, &format!("/streamfloor/{}?http=1&min=1.3", old)), no13(old, "this call (`tls_min: \"1.3\"`)", ""));
        assert_eq!(counts(app), before, "a handshake the floor ended is not counted");
        assert_eq!(call(classical, "http=1&min=1.3"), TLS13);
        assert_eq!(call(hybrid, "http=1&min=1.3"), "200 1.3 X25519MLKEM768 TLS13_AES_256_GCM_SHA384");
        // `post_quantum: "require"`: a server with a classical curve alone is not called, nor
        // one with TLS 1.2 (which has no post-quantum group: said as the version it is).
        let before = counts(app);
        for how in ["http=1&pq=require", "http=2&pq=require", "pq=require", "http=1&pq=require&min=1.3"] {
            assert_eq!(call(classical, how), no_pq(classical), "{}", how);
            assert_eq!(call(old, how), no13(old, "this call (`post_quantum: \"require\"`)", ""), "{}", how);
        }
        assert_eq!(get(app, &format!("/streamfloor/{}?http=1&pq=require", classical)), no_pq(classical));
        assert_eq!(counts(app), before);
        // Every post-quantum group is offered then: the hybrid a call offers anyway, and the
        // two a call without the option does not, which it cannot reach.
        assert_eq!(call(hybrid, "http=1&pq=require"), "200 1.3 X25519MLKEM768 TLS13_AES_256_GCM_SHA384");
        assert_eq!(call(nist, "http=1&pq=require"), "200 1.3 secp256r1MLKEM768 TLS13_AES_256_GCM_SHA384");
        assert_eq!(call(big, "http=1&pq=require&min=1.3"), "200 1.3 MLKEM1024 TLS13_AES_256_GCM_SHA384");
        assert!(call(big, "http=1").contains("Connection Failed: tls connection init failed: "), "{}", call(big, "http=1"));
        assert_eq!((counted(app, "1.3", "secp256r1MLKEM768"), counted(app, "1.3", "MLKEM1024")), (1, 1));
        // The two that cannot both hold: the route stops, and no call is made.
        let before = counts(app);
        assert_eq!(support::send(app, "GET", &format!("/floor/{}?http=1&min=1.2&pq=require", hybrid), &[], "").status, 500);
        assert_eq!(counts(app), before);
    }

    /// A second `quillo run --https` with the first folder's certificate, whose doors take
    /// X25519 alone (its policy): a peer with HTTP/2, HTTP/3 and connections that stay open.
    fn classical_door(d: &Path, name: &str) -> (support::Guard, u16) {
        let pd = folder(name);
        for f in ["cert.pem", "key.pem"] {
            std::fs::copy(d.join(f), pd.join(f)).unwrap();
        }
        std::fs::write(pd.join("quillo.policy"), "[run]\ntls_groups = [\"X25519\"]\n").unwrap();
        started(&pd, &["--https", "--tls-cert", "cert.pem", "--tls-key", "key.pem"])
    }

    #[test]
    fn a_kept_connection_or_answer_is_not_handed_to_a_call_with_another_floor() {
        let d = folder("kept");
        let (_peer, door) = classical_door(&d, "kept-peer");
        let (_app, app) = started(&d, &["--metrics"]);
        // A connection over HTTP/1.1 stays open: the second call makes no handshake.
        assert_eq!(get(app, &format!("/call/{}?http=1", door)), TLS13);
        assert_eq!(get(app, &format!("/call/{}?http=1", door)), TLS13);
        assert_eq!(counted(app, "1.3", "X25519"), 1);
        // It is on a classical curve, and open. A call that requires post-quantum is not sent
        // on it: it makes its own handshake, which ends.
        assert_eq!(get(app, &format!("/floor/{}?http=1&pq=require", door)), no_pq(door));
        assert_eq!(counted(app, "1.3", "X25519"), 1);
        // A call held to TLS 1.3 has its own connections too, kept among such calls.
        assert_eq!(get(app, &format!("/floor/{}?http=1&min=1.3", door)), TLS13);
        assert_eq!(get(app, &format!("/floor/{}?http=1&min=1.3", door)), TLS13);
        assert_eq!(counted(app, "1.3", "X25519"), 2);
        // And the first one is still the plain calls'.
        assert_eq!(get(app, &format!("/call/{}?http=1", door)), TLS13);
        assert_eq!(counted(app, "1.3", "X25519"), 2);
        // Over HTTP/2 and HTTP/3, the same floor: held, and passed where the door has it.
        assert_eq!(get(app, &format!("/floor/{}?http=2&min=1.3", door)), TLS13);
        assert_eq!(get(app, &format!("/floor/{}?http=3&min=1.3", door)), "200 1.3 - -");
        assert_eq!(get(app, &format!("/floor/{}?http=2&pq=require", door)), no_pq(door));
        assert_eq!(get(app, &format!("/floor/{}?pq=require", door)), no_pq(door));
        assert_eq!(get(app, &format!("/floor/{}?http=3&pq=require", door)), no_pq(door));
        // An answer kept by `cache` is its call's, floor and all.
        assert_eq!(get(app, &format!("/keptfloor/{}?http=1", door)), TLS13);
        assert_eq!(get(app, &format!("/keptfloor/{}?http=1", door)), TLS13);
        assert_eq!(get(app, &format!("/keptfloor/{}?http=1&pq=require", door)), no_pq(door));
        assert_eq!(get(app, &format!("/keptfloor/{}?http=1&min=1.3", door)), TLS13);
    }

    #[test]
    fn under_secure_a_call_out_is_on_tls_13_unless_it_names_12() {
        let d = folder("secure");
        let (old, classical, hybrid) = (peer(&d, V12, &CLASSICAL), peer(&d, V13, &CLASSICAL), peer(&d, V13, &HYBRID));
        let (_door, door) = classical_door(&d, "secure-peer");
        let (_app, app) = started(&d, &["--secure", "--metrics"]);
        // The call that said nothing: refused, with the one way in, over each HTTP version.
        for how in ["?http=1", "?http=2", ""] {
            assert_eq!(get(app, &format!("/call/{}{}", old, how)), no13(old, "--secure", WAY_IN), "{}", how);
        }
        assert_eq!(get(app, &format!("/stream/{}?http=1", old)), no13(old, "--secure", WAY_IN));
        assert_eq!(get(app, &format!("/kept/{}?http=1", old)), no13(old, "--secure", WAY_IN));
        assert_eq!(counts(app).iter().filter(|l| !l.ends_with(" 0")).count(), 0, "{:?}", counts(app));
        // The way in, by name, for this call alone.
        assert!(get(app, &format!("/floor/{}?http=1&min=1.2", old)).starts_with(TLS12));
        assert_eq!(counted(app, "1.2", "X25519"), 1);
        assert_eq!(get(app, &format!("/call/{}?http=1", old)), no13(old, "--secure", WAY_IN), "the next call that does not say it is held again");
        // A call that says "1.3" itself is told so, with no way in that would undo its own word.
        assert_eq!(get(app, &format!("/floor/{}?http=1&min=1.3", old)), no13(old, "this call (`tls_min: \"1.3\"`)", ""));
        // TLS 1.3 on a classical curve is taken: `--secure` prefers post-quantum, as at its
        // doors, and a call that requires it says so.
        assert_eq!(get(app, &format!("/call/{}?http=1", classical)), TLS13);
        assert_eq!(get(app, &format!("/call/{}?http=1", hybrid)), "200 1.3 X25519MLKEM768 TLS13_AES_256_GCM_SHA384");
        assert_eq!(get(app, &format!("/floor/{}?http=1&pq=require", classical)), no_pq(classical));
        assert_eq!(get(app, &format!("/call/{}?http=2", door)), TLS13);
        assert_eq!(get(app, &format!("/call/{}?http=3", door)), "200 1.3 - -");
    }

    #[test]
    fn a_policy_that_says_secure_is_named_in_the_refusal() {
        let d = folder("policy");
        std::fs::write(d.join("quillo.policy"), "[run]\nsecure = true\n").unwrap();
        let old = peer(&d, V12, &CLASSICAL);
        let (_app, app) = started(&d, &[]);
        let said = get(app, &format!("/call/{}?http=1", old));
        assert!(said.starts_with(&format!("http: https://localhost:{}/: the server has no TLS 1.3, and the policy ", old)), "{}", said);
        assert!(said.ends_with(&format!("quillo.policy (run.secure = true) takes nothing older{} - - -", WAY_IN)), "{}", said);
        assert!(get(app, &format!("/floor/{}?http=1&min=1.2", old)).starts_with(TLS12));
    }

    /// What `quillo run --register https://localhost:<port>` says of its first try, with `how`.
    fn register_said(d: &Path, port: u16, how: &[&str]) -> String {
        let log = d.join(format!("register{}.log", how.len()));
        let err = std::fs::File::create(&log).unwrap();
        let own = support::free_port().to_string();
        let child = quillo(d, &["run", "main.qwe", "--port", &own, "--register", &format!("https://localhost:{}", port)]).args(how).env("LIMER_ADMIN_SECRET", "a limer secret for this test, long enough").stdout(Stdio::null()).stderr(Stdio::from(err)).spawn().expect("start quillo");
        let _guard = support::Guard::new(child);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let said = std::fs::read_to_string(&log).unwrap_or_default();
            if let Some(line) = said.lines().find(|l| l.contains("cannot register with limer at ")) {
                return line.to_string();
            }
            assert!(Instant::now() < deadline, "no try was said: {}", said);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn quillos_own_calls_are_on_tls_13_under_secure_too() {
        // `--register` is a call of Quillo's own, with its own agent: the proxy's admin door.
        // A stand-in with TLS 1.2 alone: without `--secure` the handshake goes on as far as
        // its certificate (which no public authority signed); with it, no further than the
        // version.
        let d = folder("own-calls");
        let old = peer(&d, V12, &CLASSICAL);
        let plain = register_said(&d, old, &[]);
        assert!(plain.contains("its certificate is not signed by an authority this machine trusts"), "{}", plain);
        let secure = register_said(&d, old, &["--secure"]);
        assert_eq!(secure, format!("quillo: cannot register with limer at https://localhost:{}: the server has no TLS 1.3, and --secure takes nothing older (trying again)", old));
    }
}

// ---- FEEDBACK125, Q-2033, databases: a PostgreSQL link is held in its handshake ---------------

mod q2033_a_database_link_is_held_to_its_floor {
    use super::q2033_a_call_out_says_what_its_tls_settled_on::{folder, Kx, Versions, V12, V13};
    use super::q2037_the_groups_a_door_takes::quillo;
    use rustls::crypto::aws_lc_rs::kx_group::{MLKEM1024, X25519, X25519MLKEM768};
    use std::io::{Read, Write};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    static CLASSICAL: [Kx; 1] = [X25519];
    static HYBRID: [Kx; 1] = [X25519MLKEM768];
    static BIG: [Kx; 1] = [MLKEM1024];

    /// A stand-in for a PostgreSQL server's TLS: it answers the driver's request for TLS
    /// with `S`, makes the handshake with `versions` and `groups`, counts each that
    /// completes, and closes. So a link whose handshake passes fails later, with other
    /// words, and one the floor ended never completes one.
    fn postgres(d: &Path, versions: Versions, groups: &'static [Kx]) -> (u16, Arc<AtomicUsize>) {
        use rustls::pki_types::pem::PemObject;
        let chain: Vec<_> = rustls::pki_types::CertificateDer::pem_file_iter(d.join("cert.pem")).unwrap().map(|c| c.unwrap()).collect();
        let key = rustls::pki_types::PrivateKeyDer::from_pem_file(d.join("key.pem")).unwrap();
        let mut p = rustls::crypto::aws_lc_rs::default_provider();
        p.kx_groups = groups.to_vec();
        let cfg = Arc::new(rustls::ServerConfig::builder_with_provider(Arc::new(p)).with_protocol_versions(versions).unwrap().with_no_client_auth().with_single_cert(chain, key).unwrap());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let done = Arc::new(AtomicUsize::new(0));
        let counted = done.clone();
        std::thread::spawn(move || {
            for mut sock in listener.incoming().flatten() {
                let (cfg, done) = (cfg.clone(), done.clone());
                std::thread::spawn(move || {
                    sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                    // The SSLRequest: a length of 8 and the code 80877103.
                    let mut ask = [0u8; 8];
                    if sock.read_exact(&mut ask).is_err() || ask != [0, 0, 0, 8, 4, 210, 22, 47] {
                        return;
                    }
                    let _ = sock.write_all(b"S");
                    let mut conn = rustls::ServerConnection::new(cfg).unwrap();
                    while conn.is_handshaking() {
                        if conn.complete_io(&mut sock).is_err() {
                            return;
                        }
                    }
                    done.fetch_add(1, Ordering::SeqCst);
                    conn.send_close_notify();
                    let _ = conn.complete_io(&mut sock);
                });
            }
        });
        (port, counted)
    }

    /// What `quillo run` of a program that opens `postgres://u@localhost:<port>/app?<words>`
    /// prints, with `how`.
    fn opened(d: &Path, port: u16, words: &str, how: &[&str]) -> String {
        std::fs::write(d.join("open.qwe"), format!("print(db.open(\"postgres://u@localhost:{}/app?{}\"))\n", port, words)).unwrap();
        let out = quillo(d, &["run", "open.qwe"]).args(how).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    const NO_13: &str = "the server has no TLS 1.3, and ";
    const NO_PQ: &str = "the server ended the handshake, and the URL (`post_quantum=require`) offers post-quantum key exchange alone";

    #[test]
    fn a_postgres_url_holds_its_links_tls() {
        let d = folder("pg-url");
        let (old, old_done) = postgres(&d, V12, &CLASSICAL);
        let (classical, classical_done) = postgres(&d, V13, &CLASSICAL);
        let (hybrid, hybrid_done) = postgres(&d, V13, &HYBRID);
        let (big, big_done) = postgres(&d, V13, &BIG);
        // No word: any TLS is taken, as before, and what fails is what comes after it.
        let said = opened(&d, old, "sslmode=require", &[]);
        assert!(said.contains(&format!("cannot connect to PostgreSQL at localhost:{} (database app): ", old)) && !said.contains(NO_13), "{}", said);
        assert_eq!(old_done.load(Ordering::SeqCst), 1);
        // `tls_min=1.3`: the handshake with a server on TLS 1.2 is not made, with or without
        // `sslmode` (the word asks for TLS on this machine too); `tls_min=1.2` is no floor.
        for words in ["sslmode=require&tls_min=1.3", "tls_min=1.3"] {
            let said = opened(&d, old, words, &[]);
            assert!(said.contains(&format!("{}the URL (`tls_min=1.3`) takes nothing older", NO_13)) && !said.contains("lets this server in"), "{}: {}", words, said);
        }
        assert_eq!(old_done.load(Ordering::SeqCst), 1, "no handshake was completed under the floor");
        assert!(!opened(&d, old, "sslmode=require&tls_min=1.2", &[]).contains(NO_13));
        assert_eq!(old_done.load(Ordering::SeqCst), 2);
        assert!(!opened(&d, classical, "tls_min=1.3", &[]).contains(NO_13));
        assert_eq!(classical_done.load(Ordering::SeqCst), 1);
        // `post_quantum=require`: no classical curve is offered, and every post-quantum group
        // is, the two a link without the word cannot reach too.
        let said = opened(&d, classical, "post_quantum=require", &[]);
        assert!(said.contains(NO_PQ), "{}", said);
        assert_eq!(classical_done.load(Ordering::SeqCst), 1);
        let said = opened(&d, old, "post_quantum=require", &[]);
        assert!(said.contains(&format!("{}the URL (`post_quantum=require`) takes nothing older", NO_13)), "{}", said);
        for (port, done) in [(hybrid, &hybrid_done), (big, &big_done)] {
            let said = opened(&d, port, "post_quantum=require", &[]);
            assert!(!said.contains(NO_PQ) && !said.contains(NO_13), "{}", said);
            assert_eq!(done.load(Ordering::SeqCst), 1);
        }
        // What cannot hold is said before any connection.
        let said = opened(&d, hybrid, "tls_min=1.2&post_quantum=require", &[]);
        assert!(said.contains("post_quantum=require with tls_min=1.2: TLS 1.2 has no post-quantum key exchange"), "{}", said);
        let said = opened(&d, hybrid, "sslmode=disable&tls_min=1.3", &[]);
        assert!(said.contains("tls_min=1.3 with sslmode=disable: the link has no TLS to hold"), "{}", said);
        // (Printed as a value: its own quotes are escaped.)
        let said = opened(&d, hybrid, "tls_min=1.1", &[]).replace("\\\"", "\"");
        assert!(said.contains("bad tls_min: \"1.1\" (1.2 or 1.3)"), "{}", said);
        assert_eq!(hybrid_done.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn under_secure_a_postgres_link_is_on_tls_13_unless_its_url_names_12() {
        let d = folder("pg-secure");
        let (old, old_done) = postgres(&d, V12, &CLASSICAL);
        let (classical, classical_done) = postgres(&d, V13, &CLASSICAL);
        // Held, with the way in.
        let said = opened(&d, old, "sslmode=require", &["--secure"]);
        assert!(said.contains(&format!("cannot connect to PostgreSQL at localhost:{} (database app): ", old)), "{}", said);
        assert!(said.contains(&format!("{}--secure takes nothing older; `tls_min=1.2` in the database's URL lets this server in", NO_13)), "{}", said);
        assert_eq!(old_done.load(Ordering::SeqCst), 0);
        // The way in, for this URL's links.
        assert!(!opened(&d, old, "sslmode=require&tls_min=1.2", &["--secure"]).contains(NO_13));
        assert_eq!(old_done.load(Ordering::SeqCst), 1);
        // TLS 1.3 on a classical curve is taken: post-quantum is preferred, not required.
        let said = opened(&d, classical, "sslmode=require", &["--secure"]);
        assert!(!said.contains(NO_13) && !said.contains("post-quantum"), "{}", said);
        assert_eq!(classical_done.load(Ordering::SeqCst), 1);
        // By the policy, named so.
        std::fs::write(d.join("quillo.policy"), "[run]\nsecure = true\n").unwrap();
        let said = opened(&d, old, "sslmode=require", &[]);
        assert!(said.contains(NO_13) && said.contains("quillo.policy (run.secure = true) takes nothing older; `tls_min=1.2` in the database's URL lets this server in"), "{}", said);
    }
}

// FEEDBACK130.md, Q-2132 (branch feedback123-130; the user's decision of 2026-12-15): `quillo
// build` asks each GET route with no parameter for its page and keeps the bundle of what the
// page rendered, so the first visit after a start compiles nothing.
mod q2132_build_keeps_the_bundle_of_each_page_it_can_render {
    use super::support;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    const PROGRAM: &str = r#"component Inner() {
    state n = 0
    return <button onclick={() => { n += 1 }}>{str(n)}</button>
}
component Outer() {
    return <section><Inner/></section>
}
route GET / = <html><body><Outer/></body></html>
route GET /user/id:int = <html><body><Outer/></body></html>
route GET /data = { ok: true }
route GET /boom = 1 / none()
route writes GET /bump = write_file("bumped.txt", "x")
route POST /post = write_file("posted.txt", "x")
fn none() -> int {
    return len([])
}
"#;

    fn folder(name: &str) -> PathBuf {
        let d = support::temp_dir(&format!("q2132-{}", name));
        std::fs::write(d.join("main.qwe"), PROGRAM).unwrap();
        d
    }

    /// `quillo build main.qwe` with `how` in `d`: whether it succeeded, and what it printed.
    fn build(d: &Path, how: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_quillo")).arg("build").arg("main.qwe").args(how).current_dir(d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null()).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    /// The cache's bundles: what each is found by, and its hash.
    fn keys(d: &Path) -> Vec<(String, String)> {
        let m: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join(".quillo/client/manifest.json")).unwrap()).unwrap();
        m["bundles"].as_array().unwrap().iter().map(|b| (b["roots_key"].as_str().unwrap().to_string(), b["hash"].as_str().unwrap().to_string())).collect()
    }

    const RENDERED: &str = "  1 page rendered: its bundle is kept, so its first visit after a start compiles nothing\n";

    #[test]
    fn a_build_asks_for_the_pages_and_keeps_what_they_rendered() {
        let d = folder("asks");
        let (ok, said) = build(&d, &[]);
        assert!(ok, "{}", said);
        // The page is counted, the route the server failed on is named, and its error is
        // on the build's output as a server's log has it.
        assert!(said.contains(RENDERED), "{}", said);
        assert!(said.contains("  GET /boom answered 500 here, so its bundle is not kept: its first visit after each start compiles it\n"), "{}", said);
        assert!(said.contains("division by zero"), "{}", said);
        // A GET that says it writes and a POST are not run by a build.
        assert!(!d.join("bumped.txt").exists() && !d.join("posted.txt").exists());
        // The cache holds the page's bundle under what the page rendered, the same file as
        // under its route's own root.
        let kept = keys(&d);
        assert_eq!(kept.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["Outer", "Inner,Outer"]);
        assert_eq!(kept[0].1, kept[1].1);
        // And a server started on it sends that bundle, for the page and for the route with
        // a parameter that renders the same.
        let s = support::serve(&d.join("main.qwe"), &[]);
        for path in ["/", "/user/7"] {
            let page = support::send(s.port, "GET", path, &[], "").body;
            assert!(page.contains(&format!("/_quillo/b/{}.js", kept[1].1)), "{}: {}", path, page);
        }
        let js = support::send(s.port, "GET", &format!("/_quillo/b/{}.js", kept[1].1), &[], "");
        assert_eq!(js.status, 200);
        assert!(js.body.contains("Inner") && js.body.contains("Outer"));
    }

    #[test]
    fn no_pages_asks_none() {
        let d = folder("none");
        let (ok, said) = build(&d, &["--no-pages"]);
        assert!(ok, "{}", said);
        assert!(!said.contains("rendered") && !said.contains("answered 500") && !said.contains("division by zero"), "{}", said);
        assert_eq!(keys(&d).iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["Outer"]);
        // The page is still the page: its bundle is compiled at its first visit, as before.
        let s = support::serve(&d.join("main.qwe"), &[]);
        let page = support::send(s.port, "GET", "/", &[], "").body;
        assert!(page.contains(&format!("/_quillo/b/{}.js", keys(&d)[0].1)), "{}", page);
        // Before the program or after it; and a near miss is said with the name meant.
        let (ok, said) = build(&d, &[]);
        assert!(ok && said.contains(RENDERED), "{}", said);
        let (ok, said) = build(&d, &["--no-page"]);
        assert!(!ok && said.contains("unknown option `--no-page` for `build`") && said.contains("--no-pages"), "{}", said);
    }

    #[test]
    fn a_program_with_no_page_to_ask_for_builds_as_before() {
        let d = support::temp_dir("q2132-nopage");
        std::fs::write(d.join("main.qwe"), "component C() {\n    state n = 0\n    return <b onclick={() => { n += 1 }}>{str(n)}</b>\n}\nroute GET /item/id:int = <html><body><C/></body></html>\nroute GET /data = { ok: true }\n").unwrap();
        let (ok, said) = build(&d, &[]);
        assert!(ok && !said.contains("rendered"), "{}", said);
        assert_eq!(keys(&d).iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["C"]);
    }
}

// ---- FEEDBACK128, Q-2091: a whole number where a float is asked for ---------------------------
//
// `fn half(x: float)` took `js("devicePixelRatio")` on a phone that says 2.625 and stopped on one
// that says 3: "argument `x` of `half` must be float, got int 3". The user's decision of
// 2026-12-15: an int is widened where a float is asked for, on both sides.

mod q2091_a_whole_number_where_a_float_is_asked_for {
    use super::*;

    const DEFS: &str = r#"type Ratio = float
type Share = Ratio
fn v(x) { return x }
fn tys(x) { return if type_of(x) == "list" { x | map((y) => tys(y)) } else { type_of(x) } }
fn ff(x: float) -> float { return x }
fn opt(x: float?) { return x }
fn un(x: float | str) { return x }
fn al(x: Ratio) { return x }
fn al2(x: Share?) { return x }
fn both(x: int | float) { return x }
fn nm(x: num) { return x }
fn fi(x: int) { return x }
fn dflt(x: float = 4) { return x }
fn fd(x: float | dec) { return x }
fn dc(x: dec) { return x }
fn ret() -> float { return v(1) }
fn ret_al() -> Share { return v(2) }
fn ret_opt() -> float? { return v(3) }
fn ret_none() -> float? { return v(null) }
fn ret_bad() -> float { return v("x") }
fn lst(xs: list<float>) { return xs }
fn lam() {
    let f = (x: float) => x
    return f(v(5))
}
fn half(x: float) -> float { return x / 2.0 }
"#;

    /// Each expression on the interpreter (its floats written as a page writes them) and, compiled
    /// for the browser, in Node: `[the type of each value in it, it]`, or `ERROR: ...`, the same on
    /// both sides and what the case wants.
    fn same_on_both(cases: &[(&str, &str)]) {
        let node = support::node_check();
        if !node {
            support::require("Node 22 or later");
        }
        for (expr, want) in cases {
            let src = format!("{}fn __t() {{\n  let x = ({})\n  return [tys(x), x]\n}}\n", DEFS, expr);
            clean(&src);
            let mut it = quillo::Interp::new(".");
            it.load_source(&src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
            let server = quillo::value::js_numbers(true, || match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
                Ok(v) | Err(quillo::interp::Ctrl::Return(v)) => v.repr(),
                Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
                Err(_) => "left the function".into(),
            });
            assert_eq!(server, *want, "server: {}", expr);
            if node {
                let out = support::node(&quillo::client::test_script(&it, "__t").unwrap()).unwrap();
                assert!(out.status.success(), "node failed: {}", String::from_utf8_lossy(&out.stderr));
                assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), *want, "browser: {}", expr);
            }
        }
    }

    #[test]
    fn an_argument_a_default_and_a_result_are_made_floats_on_both_sides() {
        same_on_both(&[
            // The case of the report: 3 halved is 1.5, not an error.
            (r#"[half(v(3)), half(3), half(v(2.625))]"#, r#"[["float", "float", "float"], [1.5, 1.5, 1.3125]]"#),
            // Zero, a negative, a float as it is, one written out.
            (r#"[ff(v(2)), ff(v(0)), ff(v(-7)), ff(v(2.5)), ff(2), ff(v(2.0))]"#, r#"[["float", "float", "float", "float", "float", "float"], [2, 0, -7, 2.5, 2, 2]]"#),
            // `float?`, `float | str`, a name for a float, a name for that name.
            (r#"[opt(v(3)), un(v(3)), al(v(3)), al2(v(3))]"#, r#"[["float", "float", "float", "float"], [3, 3, 3, 3]]"#),
            (r#"[opt(null), un("a"), al2(null)]"#, r#"[["null", "str", "null"], [null, "a", null]]"#),
            // A default, a result, a lambda's parameter.
            (r#"[dflt(), dflt(v(1)), ret(), ret_al(), ret_opt(), lam()]"#, r#"[["float", "float", "float", "float", "float", "float"], [4, 1, 1, 2, 3, 5]]"#),
            (r#"ret_none()"#, r#"["null", null]"#),
            // Beside a decimal the int is the float; a decimal stays one.
            (r#"[fd(v(3)), fd(v(1.5)), type_of(fd(dec("1.50")))]"#, r#"[["float", "float", "str"], [3, 1.5, "dec"]]"#),
        ]);
    }

    #[test]
    fn what_asks_for_an_int_or_any_number_keeps_the_int() {
        same_on_both(&[
            (r#"[both(v(3)), nm(v(3)), fi(v(3)), both(v(3.0)), nm(v(3.5))]"#, r#"[["int", "int", "int", "float", "float"], [3, 3, 3, 3, 3.5]]"#),
            // A list's own values are not gone through at a call: they stay what they are.
            (r#"lst(v([1, 2.5]))"#, r#"[["int", "float"], [1, 2.5]]"#),
        ]);
    }

    #[test]
    fn a_number_past_2_53_is_rounded_as_float_rounds_it() {
        same_on_both(&[
            (r#"[ff(v(9007199254740991)), ff(v(9007199254740992)), ff(v(9007199254740993)), ff(v(-9007199254740993))]"#, r#"[["float", "float", "float", "float"], [9007199254740991, 9007199254740992, 9007199254740992, -9007199254740992]]"#),
            (r#"[ff(v(9007199254740993)) == float(v(9007199254740993)), ff(v(9223372036854775807)) == float(v(9223372036854775807)), type_of(ff(v(9223372036854775807)))]"#, r#"[["bool", "bool", "str"], [true, true, "float"]]"#),
        ]);
    }

    #[test]
    fn what_is_no_number_is_refused_as_before() {
        same_on_both(&[
            (r#"fi(v(2.0))"#, r#"ERROR: argument `x` of `fi` must be int, got float 2"#),
            (r#"fi(v(2.5))"#, r#"ERROR: argument `x` of `fi` must be int, got float 2.5"#),
            (r#"ff(v("3"))"#, r#"ERROR: argument `x` of `ff` must be float, got str "3""#),
            (r#"ff(v(true))"#, r#"ERROR: argument `x` of `ff` must be float, got bool true"#),
            (r#"ff(v(null))"#, r#"ERROR: argument `x` of `ff` must be float, got null null"#),
            (r#"ff(v([1]))"#, r#"ERROR: argument `x` of `ff` must be float, got list [1]"#),
            (r#"opt(v("x"))"#, r#"ERROR: argument `x` of `opt` must be float?, got str "x""#),
            (r#"un(v(true))"#, r#"ERROR: argument `x` of `un` must be float | str, got bool true"#),
            (r#"al(v("x"))"#, r#"ERROR: argument `x` of `al` must be Ratio, got str "x""#),
            (r#"ret_bad()"#, r#"ERROR: `ret_bad` must return float, but returned str "x""#),
            // A `dec` parameter takes only a decimal, as before.
            (r#"dc(v(3))"#, r#"ERROR: argument `x` of `dc` must be dec, got int 3"#),
        ]);
    }

    /// `quillo check` takes what the run takes: a whole number written, or known to be one, where
    /// the program's own annotation asks for a float.
    #[test]
    fn the_check_takes_a_whole_number_for_a_float() {
        clean("fn half(x: float) -> float { return x / 2.0 }\nprint(half(3))\nlet n = len([1, 2])\nprint(half(n))\n");
        clean("fn f(x: float?) -> str { return str(x) }\nfn g(x: float | str) -> str { return str(x) }\nprint(f(3) + g(3))\n");
        clean("type Ratio = float\ntype Share = Ratio\nfn f(x: Ratio, y: Share?) -> Share { return 2 }\nprint(str(f(3, 4)))\n");
        clean("fn f(x: float = 1) -> float { return 0 }\nprint(str(f()))\n");
        clean("let f = (x: float) => x / 2.0\nprint(str(f(3)))\n");
        clean("view Bar(w: float) = <b>{w}</b>\ncomponent Meter(w: float) {\n    return <i>{w}</i>\n}\nprint(<div><Bar w={3}/><Meter w={4}/></div>)\n");
    }

    /// A value made into a type is made of floats where the type asks for them, in its fields and
    /// its lists: the check said `Reading({ at: 1 })` could not be one, and the run made it.
    #[test]
    fn the_check_takes_a_value_made_into_a_type_as_the_run_makes_it() {
        const TYPES: &str = "type Inner = { v: float }\ntype Reading = { at: float, parts: list<float>, more: list<Inner>, one: Inner, opt: float?, u: float | str, grid: list<list<float>> }\ntype Floats = list<float>\ntype Ratio = float\n";
        clean(&format!("{}print(str(Reading({{ at: 1, parts: [1, 2], more: [{{ v: 4 }}], one: {{ v: 6 }}, opt: 5, u: 7, grid: [[1], [2, 3]] }})))\nprint(str(Floats([1, 2])))\nprint(str(Ratio(3)))\n", TYPES));
        let mut it = quillo::Interp::new(".");
        it.load_source(&format!("{}fn made() {{ return [Reading({{ at: 1, parts: [1, 2], more: [{{ v: 4 }}], one: {{ v: 6 }}, opt: 5, u: 7, grid: [[1], [2, 3]] }}), Floats([1, 2]), Ratio(3)] }}\n", TYPES), "t.qwe").unwrap();
        let made = it.call(&quillo::value::lookup(&it.globals, "made").unwrap(), vec![], 0).ok().unwrap().repr();
        assert_eq!(made, "[{ at: 1.0, parts: [1.0, 2.0], more: [{ v: 4.0 }], one: { v: 6.0 }, opt: 5.0, u: 7.0, grid: [[1.0], [2.0, 3.0]] }, [1.0, 2.0], 3.0]");
        // A field's default is made with the record: a whole number for a float field is one.
        clean("type Pair = { a: float = 1, b: list<float> = [1, 2], c: float? = 3 }\nprint(str(Pair({})))\n");
        let mut it = quillo::Interp::new(".");
        it.load_source("type Pair = { a: float = 1, b: list<float> = [1, 2], c: float? = 3 }\nfn made() { return Pair({}) }\n", "t.qwe").unwrap();
        assert_eq!(it.call(&quillo::value::lookup(&it.globals, "made").unwrap(), vec![], 0).ok().unwrap().repr(), "{ a: 1.0, b: [1.0, 2.0], c: 3.0 }");
        says("type Pair = { a: float = \"1\" }\nprint(str(Pair({})))\n", &["1 the default of `a` in `Pair` is str, which is not float"]);
        says("type Count = { n: int = 1.5 }\nprint(str(Count({})))\n", &["1 the default of `n` in `Count` is float, which is not int"]);
        // What is no number is said as before, with where it is.
        says(&format!("{}print(str(Reading({{ at: \"1\", parts: [], more: [], one: {{ v: 1 }}, u: 1, grid: [] }})))\n", TYPES), &["5 argument `fields` of `Reading` has `at` as str, but it must be float"]);
        says(&format!("{}print(str(Reading({{ at: 1, parts: [\"a\"], more: [], one: {{ v: 1 }}, u: 1, grid: [] }})))\n", TYPES), &["5 argument `fields` of `Reading` has `parts` that must be list<float>, got list<str>"]);
        says(&format!("{}print(str(Reading({{ at: 1, parts: [], more: [{{ v: \"x\" }}], one: {{ v: 1 }}, u: 1, grid: [] }})))\n", TYPES), &["5 argument `fields` of `Reading` has `more` that holds an item that has `v` as str, but it must be float"]);
        says(&format!("{}print(str(Floats([1, \"a\"])))\n", TYPES), &["5 argument `fields` of `Floats` must be list<float> | null, but its item 2 is str, not float"]);
        // A field left out is said as before; a record that is one of two is read by its kinds.
        says("type Pair = { a: float, b: float }\nprint(str(Pair({ a: 1 })))\n", &["2 argument `fields` of `Pair` has no field `b`, which { a: float, b: float } | null needs"]);
        clean("type Aa = { v: float }\ntype Bb = { w: float }\ntype Wrap = { e: Aa | Bb, f: list<Aa | Bb> }\nprint(str(Wrap({ e: { v: 1 }, f: [{ w: 2 }] })))\n");
        // A float behind twenty names is one; a name that names itself ends.
        let chain: String = (1..=20).map(|i| format!("type Ab{} = {}\n", (b'a' + i as u8 - 1) as char, if i == 1 { "float".to_string() } else { format!("Ab{}", (b'a' + i as u8 - 2) as char) })).collect();
        clean(&format!("{}type Far = {{ x: Abt }}\nprint(str(Far({{ x: 1 }})))\n", chain));
        assert!(diags("type Ab = Ab\ntype Loop = { x: Ab }\nprint(str(Loop({ x: 1 })))\n").iter().any(|d| d.contains("names itself")));
        // A float where an int is asked for is still none.
        says("type Count = { n: int }\nprint(str(Count({ n: 1.5 })))\n", &["2 argument `fields` of `Count` has `n` as float, but it must be int"]);
        // A map whose fields the type writes out itself is taken as it is, not made: the run
        // refuses the int there, and the check says so.
        says("type Deep = { inner: { deep: float } }\nprint(str(Deep({ inner: { deep: 3 } })))\n", &["2 argument `fields` of `Deep` has `inner` that has `deep` as int, but it must be float"]);
    }

    /// Only the value itself: a list's items and a map's fields are not gone through at a call, so
    /// the check says them as before; and a float is no int.
    #[test]
    fn the_check_refuses_what_the_run_refuses() {
        says("fn f(x: int) -> str { return str(x) }\nprint(f(3.0))\n", &["2 argument `x` of `f` must be int, got float"]);
        says("fn f(x: float) -> str { return str(x) }\nprint(f(\"3\"))\n", &["2 argument `x` of `f` must be float, got str"]);
        says("fn f(xs: list<float>) -> str { return str(xs) }\nprint(f([1, 2]))\n", &["2 argument `xs` of `f` must be list<float>, but `xs[0]` is int 1"]);
        says("type Pair = { a: float }\nfn f(p: Pair) -> str { return str(p) }\nprint(f({ a: 1 }))\n", &["3 argument `p` of `f` has `p.a` as int 1, but it must be float"]);
        says("fn f() -> float { return \"x\" }\nprint(str(f()))\n", &["1 `f` must return float, but this returns str"]);
        says("fn f(x: float = \"a\") -> float { return x }\nprint(str(f()))\n", &["1 the default of `x` is str, but it must be float"]);
        says("view Bar(w: float) = <b>{w}</b>\nprint(<Bar w=\"x\"/>)\n", &["2 prop `w` of <Bar> must be float, got str"]);
        // A builtin says what it takes itself.
        says("print(repeat(\"a\", 2.0))\n", &["1 `repeat`'s `n` must be int, got float"]);
    }
}

// ---- the release's coverage run (0.9.4): changed lines no test ran (branch feedback123-130) -----

/// What a test's own `?` followed, said for each shape a value before `?` has: the release's
/// coverage run found the arms for a method of what is no name, a call of what a call gave, a
/// pipe into a call, into a method and into a lambda, and any other value, run by no test
/// (FEEDBACK126.md, Q-2051; branch feedback123-130).
#[test]
fn q2051_every_shape_before_the_question_mark_is_named() {
    let lib = "fn rule_from(f: map) -> map ! str {\n    if f.freq != \"month\" {\n        return err(\"Choose how often it comes\")\n    }\n    return f\n}\n\nfn rule_with(f: map, n: int) -> map ! str {\n    return rule_from(f)\n}\n\nfn pick() {\n    return rule_from\n}\n";
    let tests = "import ../lib.qwe use rule_from, rule_with, pick\n\n\
        test fn a_method_of_what_is_no_name() {\n    let libs = [{ rule: rule_from }]\n    let v = libs[0].rule({ freq: \"x\" })?\n    assert_eq(v, 1)\n}\n\n\
        test fn a_call_of_what_a_call_gave() {\n    let v = pick()({ freq: \"x\" })?\n    assert_eq(v, 1)\n}\n\n\
        test fn a_pipe_into_a_call() {\n    let v = ({ freq: \"x\" } | rule_with(1))?\n    assert_eq(v, 1)\n}\n\n\
        test fn a_pipe_into_a_method() {\n    let lib = { rule: rule_with }\n    let v = ({ freq: \"x\" } | lib.rule(1))?\n    assert_eq(v, 1)\n}\n\n\
        test fn a_pipe_into_a_lambda() {\n    let v = ({ freq: \"x\" } | ((f) => rule_from(f)))?\n    assert_eq(v, 1)\n}\n\n\
        test fn a_value_that_is_neither() {\n    let v = [rule_from({ freq: \"x\" })][0]?\n    assert_eq(v, 1)\n}\n\n\
        test fn each_of_them_passing() {\n    let libs = [{ rule: rule_from }]\n    let a = libs[0].rule({ freq: \"month\" })?\n    let b = pick()({ freq: \"month\" })?\n    let c = ({ freq: \"month\" } | rule_with(1))?\n    let d = [rule_from({ freq: \"month\" })][0]?\n    assert_eq(a.freq + b.freq + c.freq + d.freq, \"monthmonthmonthmonth\")\n}\n";
    let said = tests_said("q2051-shapes", &[("main.qwe", "import lib.qwe use rule_from, rule_with, pick\n\nroute GET / = \"x\"\n"), ("lib.qwe", lib), ("tests/a.qwe", tests)]);
    let made = "gave an error, made at lib.qwe:3: Choose how often it comes";
    for (test, line, what) in [
        ("a_method_of_what_is_no_name", 5, "`.rule(...)`"),
        ("a_call_of_what_a_call_gave", 10, "the call before `?`"),
        ("a_pipe_into_a_call", 15, "`| rule_with(...)`"),
        ("a_pipe_into_a_method", 21, "the pipe before `?`"),
        ("a_pipe_into_a_lambda", 26, "the pipe before `?`"),
        ("a_value_that_is_neither", 31, "the value before `?`"),
    ] {
        assert_eq!(failure_of(&said, test), format!("tests/a.qwe:{}: {} {}", line, what, made), "{}", said);
    }
    // The same shapes with nothing wrong are no failure.
    assert!(said.contains("ok   tests/a.qwe :: each_of_them_passing\n") && said.contains("test result: FAILED. 1 passed; 6 failed"), "{}", said);
}

/// `quillo build` asks a path once, though two routes have it (one with a query pattern, one
/// without): the release's coverage run found that no test built such a program (FEEDBACK130.md,
/// Q-2132; branch feedback123-130).
#[test]
fn q2132_a_path_two_routes_have_is_asked_once_by_a_build() {
    let program = "component C() {\n    state n = 0\n    return <button onclick={() => { n += 1 }}>{str(n)}</button>\n}\nfn seen(which: str) {\n    write_file(\"seen.txt\", (read_file(\"seen.txt\") ?? \"\") + which + \"\\n\")\n    return which\n}\nroute GET /twice ? { q: str } = <html><body><p>{seen(\"with q\")}</p><C/></body></html>\nroute GET /twice = <html><body><p>{seen(\"plain\")}</p><C/></body></html>\nroute GET /once = <html><body><p>{seen(\"once\")}</p><C/></body></html>\n";
    let build = |name: &str, program: &str| {
        let d = support::temp_dir(name);
        std::fs::write(d.join("main.qwe"), program).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).args(["build", "main.qwe"]).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(std::process::Stdio::null()).output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), said, std::fs::read_to_string(d.join("seen.txt")).unwrap_or_default())
    };
    // A request with no query is the plain route's: asked once, and the other page once.
    let (ok, said, seen) = build("q2132-twice", program);
    assert!(ok, "{}", said);
    assert_eq!(seen, "plain\nonce\n", "{}", said);
    assert!(said.contains("2 pages rendered"), "{}", said);
    // One route a path, as before: each asked once.
    let (ok, said, seen) = build("q2132-each-once", &program.replace("route GET /twice ? { q: str } = <html><body><p>{seen(\"with q\")}</p><C/></body></html>\n", ""));
    assert!(ok, "{}", said);
    assert_eq!(seen, "plain\nonce\n", "{}", said);
    assert!(said.contains("2 pages rendered"), "{}", said);
    // Three routes of one path, and no other page: one request.
    let three = program.replace("route GET /once = <html><body><p>{seen(\"once\")}</p><C/></body></html>\n", "route GET /twice ? { r: int } = <html><body><p>{seen(\"with r\")}</p><C/></body></html>\n");
    let (ok, said, seen) = build("q2132-thrice", &three);
    assert!(ok, "{}", said);
    assert_eq!(seen, "plain\n", "{}", said);
}
