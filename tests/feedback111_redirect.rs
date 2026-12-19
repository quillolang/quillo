//! FEEDBACK111, Q-1755: in an app, what a page shows or runs (an image, a style sheet, a script) and
//! finds behind a redirect is what the redirect leads to, as in a browser. No web view follows a
//! redirect an app answers with, so the program does, within itself. Branch phone-finish.

mod support;

use quillo::embed::{request_of, Program};
use quillo::server::HttpResponse;

const SITE: &str = r##"
route GET /pic = respond(200, "the picture", { "content-type": "image/png" })
route GET /old = redirect("/pic")
route GET /img/rel = redirect("new?v=2")
route GET /img/new = `new ${request.query.v ?? "none"}`
route GET /code/n:int = respond(n, "moved", { location: "/pic" })
route GET /whole = redirect("https://quillo.localhost/pic")
route GET /away = redirect("https://example.com/pic.png")
route GET /near = redirect("//example.com/pic.png")
route GET /port = redirect("https://quillo.localhost:8443/pic")
route GET /round = redirect("/round")
route GET /count/n:int = n == 0 ? "there" : redirect(`/count/${n - 1}`)
route GET /marks {
    set_session({ user: "ada" })
    return redirect("/seen")
}
route GET /seen = session()?.user ?? "nobody"
route GET /gone = redirect("/nowhere")
route GET /told = redirect("/tells?a=1")
route GET /tells = `${request.method} ${request.query.a} ${request.headers["x-one"]}|${request.headers["x-none"]}|${request.headers["accept"]}`
"##;

fn ask(p: &Program, at: &str, path: &str, method: &str, accept: &str) -> HttpResponse {
    let headers = if accept.is_empty() { vec![] } else { vec![("Accept".to_string(), accept.to_string())] };
    p.request_whole(request_of(method, &format!("{at}{path}"), headers, vec![]))
}

fn text(r: &HttpResponse) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

fn location(r: &HttpResponse) -> Option<&str> {
    r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v.as_str())
}

#[test]
fn q1755_a_part_of_a_page_behind_a_redirect_is_what_it_leads_to() {
    let root = support::temp_dir("f111-redirect");
    std::fs::create_dir_all(root.join("bundle")).unwrap();
    std::fs::write(root.join("bundle/main.qwe"), SITE).unwrap();
    let p = Program::open(&root.join("bundle"), &root.join("data"), "", "{}", "mobile").unwrap();
    const ANDROID: &str = "https://quillo.localhost";
    const IOS: &str = "quillo://app";
    const IMAGE: &str = "image/avif,image/webp,*/*;q=0.8";

    // An image, a style sheet, a script, on both phones.
    for at in [ANDROID, IOS] {
        for accept in [IMAGE, "text/css,*/*;q=0.1", "*/*"] {
            let r = ask(&p, at, "/old", "GET", accept);
            assert_eq!((r.status, text(&r).as_str(), location(&r)), (200, "the picture", None), "{at} {accept}");
            assert!(r.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.starts_with("image/png")), "{:?}", r.headers);
        }
        assert_eq!(text(&ask(&p, at, "/img/rel", "GET", IMAGE)), "new 2", "an address counts from the one asked for");
        for code in [301, 302, 303, 307, 308] {
            assert_eq!(text(&ask(&p, at, &format!("/code/{code}"), "GET", IMAGE)), "the picture", "{code}");
        }
        // Where it leads to nothing, that is the answer.
        assert_eq!(ask(&p, at, "/gone", "GET", IMAGE).status, 404);
    }
    let head = ask(&p, ANDROID, "/old", "HEAD", IMAGE);
    assert_eq!((head.status, location(&head)), (200, None));
    assert_eq!(text(&ask(&p, ANDROID, "/whole", "GET", IMAGE)), "the picture", "its own address, whole");
    // A cookie the redirect set goes with the request after it.
    assert_eq!(text(&ask(&p, ANDROID, "/seen", "GET", IMAGE)), "nobody");
    assert_eq!(text(&ask(&p, ANDROID, "/marks", "GET", IMAGE)), "ada");

    // It asks with the first one's headers, an empty one and one of more than ASCII too.
    let with = |headers: &[(&str, &str)]| {
        let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        text(&p.request_whole(request_of("GET", &format!("{ANDROID}/told"), headers, vec![])))
    };
    assert_eq!(with(&[("Accept", IMAGE), ("X-One", "ünï 山"), ("X-None", "")]), format!("GET 1 ünï 山||{IMAGE}"));

    // Another site's, also by another port or with no scheme, is handed over as it is.
    for (path, to) in [("/away", "https://example.com/pic.png"), ("/near", "//example.com/pic.png"), ("/port", "https://quillo.localhost:8443/pic")] {
        let r = ask(&p, ANDROID, path, "GET", IMAGE);
        assert!((300..400).contains(&r.status), "{path}: {}", r.status);
        assert_eq!(location(&r), Some(to));
    }
    // Twenty are followed, and not one more; a circle ends.
    assert_eq!(text(&ask(&p, ANDROID, "/count/20", "GET", IMAGE)), "there");
    assert_eq!(location(&ask(&p, ANDROID, "/count/21", "GET", IMAGE)), Some("/count/0"));
    assert_eq!(location(&ask(&p, ANDROID, "/round", "GET", IMAGE)), Some("/round"));

    // As before: a page goes on by itself, and a request that says nothing of what it takes, or
    // that writes, is given the redirect.
    let page = ask(&p, ANDROID, "/old", "GET", "text/html,application/xhtml+xml");
    assert!(location(&page) == Some("/pic") && text(&page).contains("location.replace(\"/pic\")"), "{}", text(&page));
    assert_eq!(location(&ask(&p, ANDROID, "/old", "GET", "")), Some("/pic"));
    p.stop();
}
