//! FEEDBACK122 (a personal ledger for iOS and Android), Q-1970: a program inside an app, with
//! no socket (src/embed.rs), never answers 304, and its own 3xx with no `Location` is an error
//! with the reason, as an app's web view can be handed neither (branch feedback122).

use quillo::embed::{request_of, Program};
use quillo::server::HttpResponse;
use std::path::PathBuf;

/// A bundle holding `main.qwe` and `files`, opened as a phone app's program.
fn open(name: &str, src: &str, files: &[(&str, &[u8])]) -> Program {
    let root: PathBuf = std::env::temp_dir().join(format!("quillo-feedback122-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (from, to) = (root.join("bundle"), root.join("data"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::write(from.join("main.qwe"), src).unwrap();
    for (f, body) in files {
        let at = from.join(f);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, body).unwrap();
    }
    Program::open(&from, &to, "", "{}", "mobile").unwrap()
}

fn ask(p: &Program, method: &str, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
    let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    p.request_whole(request_of(method, &format!("quillo://app{}", path), headers, vec![]))
}

fn text(r: &HttpResponse) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

fn sent<'a>(r: &'a HttpResponse, name: &str) -> Option<&'a str> {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

const FILES: &str = r#"route GET / = <html><head><link rel="stylesheet" href="/static/a.css"/></head><body><a href="/two">two</a></body></html>
route GET /static/*path = files("public", path)
route GET /one = file("public/a.css")
route GET /own = respond(200, "version one", { etag: "\"v1\"" })
route GET /asked = (request.headers["if-none-match"] ?? "none") + " " + (request.headers["if-modified-since"] ?? "none") + " " + (request.headers["x-kept"] ?? "none")
"#;

/// The report's case: the page's stylesheet, asked for again with what the first answer said.
/// On a server that is a 304 (tests/statics.rs); here it is the file, whole, each time.
#[test]
fn a_file_asked_for_again_is_sent_whole() {
    let css = "body { color: #123 } /* caf\u{e9} \u{2615} */\n";
    let p = open("files", FILES, &[("public/a.css", css.as_bytes()), ("public/empty.css", b""), ("public/caf\u{e9}.css", b"x")]);
    for path in ["/static/a.css", "/one"] {
        let first = ask(&p, "GET", path, &[]);
        assert_eq!((first.status, text(&first).as_str()), (200, css), "{}", path);
        let etag = sent(&first, "etag").unwrap_or_else(|| panic!("{}: no etag in {:?}", path, first.headers)).to_string();
        let modified = sent(&first, "last-modified").unwrap_or_else(|| panic!("{}: no last-modified in {:?}", path, first.headers)).to_string();
        // Each way a web view asks whether its copy is current, in any case of the names.
        let ways: [&[(&str, &str)]; 7] = [
            &[("if-none-match", &etag)],
            &[("If-None-Match", &etag)],
            &[("IF-NONE-MATCH", "*")],
            &[("if-modified-since", &modified)],
            &[("If-Modified-Since", &modified)],
            &[("if-none-match", &etag), ("if-modified-since", &modified)],
            &[("if-none-match", &etag), ("if-none-match", "\"another\"")],
        ];
        for way in ways {
            let again = ask(&p, "GET", path, way);
            assert_eq!((again.status, text(&again).as_str()), (200, css), "{} with {:?}", path, way);
            assert_eq!(sent(&again, "etag"), Some(etag.as_str()), "{} with {:?}", path, way);
            assert_eq!(ask(&p, "HEAD", path, way).status, 200, "HEAD {} with {:?}", path, way);
        }
    }
    // An empty file and a name beyond ASCII, the same.
    for (path, body) in [("/static/empty.css", ""), ("/static/caf%C3%A9.css", "x")] {
        let first = ask(&p, "GET", path, &[]);
        assert_eq!((first.status, text(&first).as_str()), (200, body), "{}", path);
        let etag = sent(&first, "etag").unwrap().to_string();
        let again = ask(&p, "GET", path, &[("if-none-match", &etag)]);
        assert_eq!((again.status, text(&again).as_str()), (200, body), "{}", path);
    }
    // The page that links it, twice, as the app loads it.
    for _ in 0..2 {
        assert_eq!(ask(&p, "GET", "/", &[("if-none-match", "*")]).status, 200);
    }
    p.stop();
}

/// A route's own `etag` (a 304 on a server, tests/routes.rs) is answered whole too, and the
/// program is not shown the two headers; any other header reaches it as before.
#[test]
fn a_routes_own_etag_is_answered_whole_and_the_program_sees_neither_header() {
    let p = open("own", FILES, &[]);
    let first = ask(&p, "GET", "/own", &[]);
    assert_eq!((first.status, text(&first).as_str(), sent(&first, "etag")), (200, "version one", Some("\"v1\"")));
    for held in ["\"v1\"", "W/\"v1\"", "*", "\"v0\", \"v1\""] {
        let again = ask(&p, "GET", "/own", &[("if-none-match", held)]);
        assert_eq!((again.status, text(&again).as_str()), (200, "version one"), "{}", held);
    }
    assert_eq!(text(&ask(&p, "GET", "/asked", &[("If-None-Match", "\"v1\""), ("If-Modified-Since", "Sat, 12 Dec 2026 00:00:00 GMT"), ("X-Kept", "yes")])), "none none yes");
    assert_eq!(text(&ask(&p, "GET", "/asked", &[])), "none none none");
    p.stop();
}

/// A large file goes out from disk on a thread of its own (the answer is read back from a
/// socket): whole as well, and a range of it is still a 206.
#[test]
fn a_large_file_asked_for_again_is_sent_whole_and_a_range_stays_a_range() {
    let big = vec![7u8; 2 << 20];
    let p = open("big", "route GET /static/*path = files(\"public\", path)\n", &[("public/big.bin", &big)]);
    let first = ask(&p, "GET", "/static/big.bin", &[]);
    assert_eq!((first.status, first.body.len()), (200, big.len()));
    let etag = sent(&first, "etag").unwrap().to_string();
    let again = ask(&p, "GET", "/static/big.bin", &[("if-none-match", &etag)]);
    assert_eq!((again.status, again.body.len()), (200, big.len()));
    let part = ask(&p, "GET", "/static/big.bin", &[("range", "bytes=0-9"), ("if-none-match", &etag)]);
    assert_eq!((part.status, part.body.len()), (206, 10));
    // `If-Match` is not a revalidation: one that does not name the file is still refused.
    assert_eq!(ask(&p, "GET", "/static/big.bin", &[("if-match", "\"another\"")]).status, 412);
    p.stop();
}

const OWN: &str = r#"route GET /s/:code(int) = respond(code, "the program's own")
route GET /moved = respond(301, "", { location: "/there" })
route GET /Moved = respond(302, "", { "Location": "/there" })
route GET /redirected = redirect("/there")
route GET /nowhere = respond(302, "", { location: "" })
route GET /blank = respond(302, "", { location: "   " })
route GET /there = "there"
route POST /form/:code(int) = respond(code, "posted")
route POST /form-moved = redirect("/there")
"#;

/// The program's own 3xx with no `Location`: an error, hidden as any other, with the reason on
/// the page in development. 300 and 399 are the limits; 299 and 400 pass as they are, and so
/// does any 3xx that says where to go. One test, as what is shown is one switch for the process.
#[test]
fn the_programs_own_3xx_with_no_location_is_an_error_that_says_why() {
    let p = open("own-3xx", OWN, &[]);
    for code in [300, 301, 302, 303, 304, 307, 308, 399] {
        let r = ask(&p, "GET", &format!("/s/{}", code), &[]);
        assert_eq!((r.status, text(&r).as_str()), (500, "internal error\n"), "{}", code);
        assert_eq!(sent(&r, "location"), None, "{}", code);
    }
    // A 304 to a request that asked whether its copy is current, the same.
    assert_eq!(ask(&p, "GET", "/s/304", &[("if-none-match", "*")]).status, 500);
    assert_eq!(ask(&p, "HEAD", "/s/304", &[]).status, 500);
    for path in ["/nowhere", "/blank"] {
        let r = ask(&p, "GET", path, &[]);
        assert_eq!((r.status, text(&r).as_str()), (500, "internal error\n"), "{}", path);
    }
    // Either side of the limits, and what leads somewhere.
    for code in [200, 204, 299, 400, 404, 500] {
        let r = ask(&p, "GET", &format!("/s/{}", code), &[]);
        assert_eq!(r.status, code, "{}", code);
        if code != 204 {
            assert_eq!(text(&r), "the program's own", "{}", code);
        }
    }
    for (path, status) in [("/moved", 301), ("/Moved", 302)] {
        let r = ask(&p, "GET", path, &[]);
        assert_eq!((r.status, sent(&r, "location")), (status, Some("/there")), "{}", path);
    }
    let r = ask(&p, "GET", "/redirected", &[]);
    assert!((300..400).contains(&r.status), "{}", r.status);
    assert_eq!(sent(&r, "location"), Some("/there"));

    // A form through the bridge: the error is kept for the page to show, a redirect is followed.
    let own = || vec![("origin".to_string(), "quillo://app".to_string())];
    let (page, r) = p.post(request_of("POST", "quillo://app/form/304", own(), vec![]));
    assert_eq!((r.status, text(&r).as_str()), (500, "internal error\n"));
    let shown = ask(&p, "GET", &format!("/_quillo/posted/{}", page.expect("the error is a page to show")), &[]);
    assert_eq!((shown.status, text(&shown).as_str()), (500, "internal error\n"));
    let (page, r) = p.post(request_of("POST", "quillo://app/form-moved", own(), vec![]));
    assert_eq!((page, sent(&r, "location")), (None, Some("/there")));
    let (page, r) = p.post(request_of("POST", "quillo://app/form/200", own(), vec![]));
    assert_eq!((page.is_some(), r.status, text(&r).as_str()), (true, 200, "posted"));

    // In development (`quillo app --watch`) the page says what the log says; the query stays out.
    quillo::server::SHOW_ERRORS.store(true, std::sync::atomic::Ordering::SeqCst);
    let r = ask(&p, "GET", "/s/304?token=secret", &[]);
    quillo::server::SHOW_ERRORS.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        (r.status, text(&r).as_str()),
        (500, "GET /s/304 answered 304 with no Location, which an app's page cannot be given: answer whole, or redirect with a Location\n")
    );
    assert_eq!(text(&ask(&p, "GET", "/s/300", &[])), "internal error\n");
    p.stop();
}

/// Q-1972: a `use` that does not find its file says where the path was counted from, and names
/// the file beside the one that wrote it with the `./` form that finds it; the names of that
/// file are not each said again as untaken (src/modules.rs unread_use and beside, src/check.rs
/// missing_file and taken).
mod q1972 {
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    pub(super) struct Dir(pub(super) PathBuf);

    impl Dir {
        pub(super) fn new(name: &str, files: &[(&str, &str)]) -> Dir {
            let root = std::env::temp_dir().join(format!("quillo-feedback122-{}-{}", name, std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let d = Dir(root.canonicalize().unwrap());
            for (f, text) in files {
                d.write(f, text);
            }
            d
        }

        pub(super) fn write(&self, file: &str, text: &str) {
            let at = self.0.join(file);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }

        /// `quillo <args>` in the folder, under a deadline: (success, stdout + stderr).
        pub(super) fn quillo(&self, args: &[&str]) -> (bool, String) {
            let bin = std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into());
            let child = Command::new(bin).args(args).current_dir(&self.0).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let id = child.id();
            std::thread::spawn(move || {
                if rx.recv_timeout(std::time::Duration::from_secs(120)).is_err() {
                    let _ = Command::new("kill").args(["-9", &id.to_string()]).status();
                }
            });
            let out = child.wait_with_output().unwrap();
            let _ = tx.send(());
            (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
        }

        fn check(&self) -> String {
            self.quillo(&["check", "main.qwe"]).1
        }

        fn folder(&self) -> String {
            self.0.display().to_string()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const PAGE: &str = "fn helper() -> str {\n    return \"hi\"\n}\nfn other() -> str {\n    return \"o\"\n}\n";
    const FMT: &str = "fn fmt() -> str {\n    return \"f\"\n}\n";
    /// The main file takes `ui/page.qwe` itself, as the ledger's did, so its names are the
    /// program's, and `ui/home.qwe` used them without taking the file.
    const MAIN: &str = "use \"ui/page.qwe\"\nuse \"ui/home.qwe\"\nuse \"lib/fmt.qwe\"\nprint(from_ui() + helper() + fmt())\n";

    fn home(first: &str, body: &str) -> String {
        format!("{}\nfn from_ui() -> str {{\n    return {}\n}}\n", first, body)
    }

    fn program(name: &str, first: &str, body: &str) -> Dir {
        Dir::new(name, &[("main.qwe", MAIN), ("ui/page.qwe", PAGE), ("lib/fmt.qwe", FMT), ("ui/home.qwe", &home(first, body))])
    }

    /// The report's case, in each way a file is taken: one error that says what to write, and
    /// no line for each name of the file beside it.
    #[test]
    fn a_file_beside_the_one_that_writes_the_use_is_named_with_the_form_that_finds_it() {
        for (i, (first, none, write)) in [
            ("use \"page.qwe\"", "there is no file page.qwe", "use \"./page.qwe\""),
            ("use page.qwe", "there is no file page.qwe", "use \"./page.qwe\""),
            ("use page", "there is no file page.qwe, page.qwer or page.rs", "use ./page"),
            ("import page.qwe use helper", "there is no file page.qwe", "import ./page.qwe use helper"),
            ("import page.qwe use helper, other as o", "there is no file page.qwe", "import ./page.qwe use helper, other as o"),
            ("import page use helper", "there is no file page.qwe, page.qwer or page.rs", "import ./page use helper"),
        ]
        .iter()
        .enumerate()
        {
            let d = program(&format!("beside-{}", i), first, "helper() + other()");
            let out = d.check();
            let want = format!("./ui/home.qwe:1: error: {} in the program's folder ({}); ui/page.qwe is beside this file: write `{}`\nquillo: 1 error\n", none, d.folder(), write);
            assert_eq!(out, want, "{}", first);
            // A start says the same, with no path of the machine's.
            let (ok, out) = d.quillo(&["run", "--no-check", "main.qwe"]);
            assert!(!ok, "{}", first);
            assert!(out.contains(&format!("{} in the program's folder; ui/page.qwe is beside this file: write `{}`", none, write)), "{}: {}", first, out);
            assert!(!out.contains(&d.folder()), "{}: {}", first, out);
        }
        // As the message says to write it, each form checks clean and runs.
        for (i, first) in ["use \"./page.qwe\"", "use ./page", "import ./page.qwe use helper, other as o", "import ./page use helper"].iter().enumerate() {
            let body = if first.contains(" as o") { "helper() + o()" } else { "helper()" };
            let d = program(&format!("told-{}", i), first, body);
            let (ok, out) = d.quillo(&["check", "main.qwe"]);
            assert!(ok && out.starts_with("main.qwe: ok"), "{}: {}", first, out);
            let (ok, out) = d.quillo(&["run", "main.qwe"]);
            assert!(ok && out.ends_with("hif\n"), "{}: {}", first, out);
        }
    }

    /// Deeper folders, a path with a folder in it, and names beyond ASCII.
    #[test]
    fn the_file_beside_is_named_from_the_programs_folder_at_any_depth() {
        let d = Dir::new(
            "deep",
            &[
                ("main.qwe", "use \"ui/forms/a.qwe\"\nuse \"ui/caf\u{e9}/a.qwe\"\nprint(a() + c())\n"),
                ("ui/forms/a.qwe", "use \"parts/b.qwe\"\nfn a() -> str {\n    return \"a\"\n}\n"),
                ("ui/forms/parts/b.qwe", "fn b() -> str {\n    return \"b\"\n}\n"),
                ("ui/caf\u{e9}/a.qwe", "use \"na\u{ef}ve.qwe\"\nfn c() -> str {\n    return \"c\"\n}\n"),
                ("ui/caf\u{e9}/na\u{ef}ve.qwe", "fn n() -> str {\n    return \"n\"\n}\n"),
            ],
        );
        let out = d.check();
        let f = d.folder();
        assert!(out.contains(&format!("./ui/forms/a.qwe:1: error: there is no file parts/b.qwe in the program's folder ({}); ui/forms/parts/b.qwe is beside this file: write `use \"./parts/b.qwe\"`\n", f)), "{}", out);
        assert!(out.contains(&format!("./ui/caf\u{e9}/a.qwe:1: error: there is no file na\u{ef}ve.qwe in the program's folder ({}); ui/caf\u{e9}/na\u{ef}ve.qwe is beside this file: write `use \"./na\u{ef}ve.qwe\"`\n", f)), "{}", out);
        assert!(out.ends_with("quillo: 2 errors\n"), "{}", out);
    }

    /// A path written `./` or `../` was counted from the file's folder, and is told so.
    #[test]
    fn a_path_from_the_file_is_told_it_was_counted_from_the_files_folder() {
        for (i, (first, said)) in [
            ("use \"./nope.qwe\"", "there is no file ui/nope.qwe (`./nope.qwe` is counted from this file's folder"),
            ("use \"../nope.qwe\"", "there is no file nope.qwe (`../nope.qwe` is counted from this file's folder"),
            ("use ./nope", "there is no file ui/nope.qwe, ui/nope.qwer or ui/nope.rs (`./nope` is counted from this file's folder"),
            ("import ./sub/nope.qwe use helper", "there is no file ui/sub/nope.qwe (`./sub/nope.qwe` is counted from this file's folder"),
        ]
        .iter()
        .enumerate()
        {
            let d = program(&format!("from-file-{}", i), first, "\"x\"");
            let out = d.check();
            assert_eq!(out, format!("./ui/home.qwe:1: error: {}; the program's folder is {})\nquillo: 1 error\n", said, d.folder()), "{}", first);
            assert!(!out.contains("paths count from the program's folder"), "{}", out);
            let (ok, out) = d.quillo(&["run", "--no-check", "main.qwe"]);
            assert!(!ok && out.contains(&format!("{})", said)) && !out.contains(&d.folder()), "{}: {}", first, out);
        }
    }

    /// What has no file beside it is told as before, in the main file and in a folder; a folder
    /// of the name beside the file is no file.
    #[test]
    fn a_path_with_nothing_beside_it_is_told_as_before() {
        let d = program("nothing", "use \"gone.qwe\"", "\"x\"");
        assert_eq!(d.check(), format!("./ui/home.qwe:1: error: there is no file gone.qwe (paths count from the program's folder, {})\nquillo: 1 error\n", d.folder()));
        std::fs::create_dir_all(d.0.join("ui/gone.qwe")).unwrap();
        assert_eq!(d.check(), format!("./ui/home.qwe:1: error: there is no file gone.qwe (paths count from the program's folder, {})\nquillo: 1 error\n", d.folder()));
        // The main file's own miss: beside it is the program's folder.
        let d = Dir::new("main-miss", &[("main.qwe", "use \"page.qwe\"\nprint(1)\n"), ("ui/page.qwe", PAGE)]);
        assert_eq!(d.check(), format!("main.qwe:1: error: there is no file page.qwe (paths count from the program's folder, {})\nquillo: 1 error\n", d.folder()));
        let d = Dir::new("main-implied", &[("main.qwe", "use page\nprint(1)\n"), ("ui/page.qwe", PAGE)]);
        assert_eq!(d.check(), "main.qwe:1: error: there is no file page.qwe, page.qwer or page.rs\nquillo: 1 error\n");
        // An import with no extension that finds no file says so once, as one with `.qwe` does:
        // it went on to "unknown name `helper`". A name nothing defines is still said.
        for first in ["import nope use helper", "import nope.qwe use helper"] {
            let d = program("import-miss", first, "helper()");
            let out = d.check();
            assert!(out.contains("./ui/home.qwe:1: error: there is no file nope.qwe") && out.ends_with("quillo: 1 error\n"), "{}: {}", first, out);
            assert!(!out.contains("unknown name"), "{}: {}", first, out);
            let d = program("import-miss-other", first, "helper() + nowhere()");
            let out = d.check();
            assert!(out.contains("./ui/home.qwe:3: error: unknown name `nowhere`") && !out.contains("unknown name `helper`"), "{}: {}", first, out);
        }
    }

    /// The names of the file the `use` meant are not said again; a name of any other file this
    /// one does not take still is, and so are that file's names once the `use` is gone.
    #[test]
    fn only_the_names_of_the_file_that_was_meant_are_left_unsaid() {
        let d = program("others", "use \"page.qwe\"", "helper() + other() + fmt()");
        let out = d.check();
        assert_eq!(out.matches("which this file does not take").count(), 1, "{}", out);
        assert!(out.contains("`fmt` comes from lib/fmt.qwe, which this file does not take"), "{}", out);
        assert!(out.contains("ui/page.qwe is beside this file"), "{}", out);
        // A close name, written from the file: the one meant is named, and its names are left.
        let d = program("close", "use \"./pge.qwe\"", "helper() + other()");
        let out = d.check();
        assert!(out.contains("there is no file ui/pge.qwe (`./pge.qwe` is counted from this file's folder") && out.contains("(did you mean ui/page.qwe?)"), "{}", out);
        assert!(!out.contains("which this file does not take") && out.ends_with("quillo: 1 error\n"), "{}", out);
        // No `use` at all: each name is said, as it was.
        let d = program("none", "// nothing taken", "helper() + other()");
        let out = d.check();
        assert_eq!(out.matches("comes from ui/page.qwe, which this file does not take").count(), 2, "{}", out);
    }
}

/// Q-1971: `quillo check` warns on `??` after an element, which never runs; nothing changes at
/// run time (the user's decision of 2026-12-13) (src/check.rs, `Expr::Coalesce`).
mod q1971 {
    use super::q1972::Dir;

    const WARNING: &str = "never runs, whatever its view gives: check before the element, or have the view's caller decide";

    fn check(name: &str, src: &str) -> (bool, String) {
        Dir::new(name, &[("main.qwe", src)]).quillo(&["check", "main.qwe"])
    }

    /// The report's route: one warning at its line, naming the element, and the check passes.
    #[test]
    fn a_fallback_after_an_element_is_warned_of() {
        let src = "type Account = { id: int, name: str }\nfn find_account(id: int) -> Account? {\n    return id == 1 ? { id: 1, name: \"Checking\" } : null\n}\n\nview AccountPage(id: int) {\n    let a = find_account(id) ?? return null\n    return <h1>{a.name}</h1>\n}\n\nroute GET /a/:id(int) = <AccountPage id={id}/> ?? reply 404 \"no such account\"\n";
        let (ok, out) = check("report", src);
        assert!(ok, "{}", out);
        assert_eq!(out.matches("warning:").count(), 1, "{}", out);
        assert!(out.contains(&format!("main.qwe:11: warning: an element is never null, so the `??` after `<AccountPage>` {}\n", WARNING)), "{}", out);
    }

    /// Wherever it is written: a plain tag, in a function, in a component, over several lines
    /// (said at the element's first line), with text beyond ASCII, and once for a chain.
    #[test]
    fn it_is_said_once_wherever_the_element_is() {
        for (name, src, line, tag, count) in [
            ("plain", "fn f() {\n    let x = <p>hi</p> ?? \"none\"\n    return x\n}\nprint(f())\n", 2, "p", 1),
            ("lines", "fn f() {\n    return <section>\n        <p>caf\u{e9} \u{2615}</p>\n    </section> ?? \"none\"\n}\nprint(f())\n", 2, "section", 1),
            ("chain", "fn f() {\n    return <p>a</p> ?? <p>b</p> ?? \"none\"\n}\nprint(f())\n", 2, "p", 1),
            ("component", "component Card(n: int) {\n    return <div>{<b>{n}</b> ?? \"none\"}</div>\n}\nroute GET / = <Card n={1}/>\n", 2, "b", 1),
            ("two", "fn f() {\n    let a = <i>a</i> ?? \"x\"\n    let b = <u>b</u> ?? \"y\"\n    return [a, b]\n}\nprint(f())\n", 3, "u", 2),
        ] {
            let (ok, out) = check(name, src);
            assert!(ok, "{}: {}", name, out);
            assert_eq!(out.matches(WARNING).count(), count, "{}: {}", name, out);
            assert!(out.contains(&format!("main.qwe:{}: warning: an element is never null, so the `??` after `<{}>` {}", line, tag, WARNING)), "{}: {}", name, out);
        }
    }

    /// What may be null on the left is not warned of: a call that gives an element or null, a
    /// choice between an element and null, a name; nor an element on the right.
    #[test]
    fn a_fallback_after_what_may_be_null_is_not_warned_of() {
        for (name, src) in [
            ("call", "fn page(id: int) {\n    return id == 1 ? <h1>one</h1> : null\n}\nroute GET /a/:id(int) = page(id) ?? reply 404 \"no such account\"\n"),
            ("choice", "fn f(on: bool) {\n    return (on ? <p>a</p> : null) ?? <p>b</p>\n}\nprint(f(true))\n"),
            ("name", "fn f(on: bool) {\n    let x = on ? <p>a</p> : null\n    return x ?? \"none\"\n}\nprint(f(true))\n"),
            ("right", "fn f(x: str?) {\n    return x ?? <p>none</p>\n}\nprint(f(null))\n"),
            ("text", "fn f(x: str?) {\n    return <p>{x ?? \"none\"}</p>\n}\nprint(f(null))\n"),
        ] {
            let (ok, out) = check(name, src);
            assert!(ok && !out.contains("never null") && !out.contains("warning"), "{}: {}", name, out);
        }
    }
}
