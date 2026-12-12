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
