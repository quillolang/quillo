//! FEEDBACK111 (the phone runtime with no server), what both shells go through,
//! `embed::Program::open`: the program's `quillo.policy` holds its phone app (Q-1750), and a
//! request that computes without end is seen, named and, under a policy's `max_compute`, ended
//! (Q-1759). A policy holds a whole process, so each case is a process of its own.
//! Branch phone-finish.

mod support;

use quillo::embed::{request_of, Program};
use quillo::server::HttpResponse;
use std::path::PathBuf;
use std::process::Command;

/// The case `name` run by a process of its own: what it wrote. None in that process, which goes
/// on to run it.
fn apart(name: &str) -> Option<String> {
    if std::env::var("F111_CASE").as_deref() == Ok(name) {
        return None;
    }
    let o = Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--nocapture"]).env("F111_CASE", name).env_remove("QUILLO_SECRET").output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{name}: {said}");
    assert!(said.contains("1 passed"), "{name} did not run: {said}");
    Some(said)
}

fn open(name: &str, src: &str, policy: Option<&str>) -> Result<Program, String> {
    let root: PathBuf = support::temp_dir(&format!("f111-{name}"));
    let (from, to) = (root.join("bundle"), root.join("data"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::write(from.join("main.qwe"), src).unwrap();
    if let Some(p) = policy {
        std::fs::write(from.join("quillo.policy"), p).unwrap();
    }
    Program::open(&from, &to, "", "{}", "mobile")
}

fn ask(p: &Program, method: &str, path: &str, body: Vec<u8>) -> HttpResponse {
    let headers = if body.is_empty() { vec![] } else { vec![("content-type".to_string(), "text/plain".to_string())] };
    p.request_whole(request_of(method, &format!("https://quillo.localhost{path}"), headers, body))
}

fn text(r: &HttpResponse) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

const SIZE: &str = "route GET / = \"hi\"\nroute POST /size = str(len(request.body))\n";

#[test]
fn q1750_a_phone_app_is_held_to_its_policy() {
    if apart("q1750_a_phone_app_is_held_to_its_policy").is_some() {
        return;
    }
    let src = format!("{SIZE}route GET /out {{\n    let r = http.get(\"https://example.com/\")\n    return is_err(r) ? \"refused\" : \"asked\"\n}}\n");
    let p = open("policy", &src, Some("[http]\nhosts = [\"api.example.com\"]\n[limits]\nmax_body = \"1KB\"\n")).unwrap();
    let held = quillo::policy::get();
    assert_eq!(held.kinds, [quillo::policy::Kind::Program], "the program's alone: a phone has no host's file");
    assert!(held.http("https://example.com/").unwrap_err().contains("not among the hosts"));
    assert_eq!(text(&ask(&p, "GET", "/", vec![])), "hi");
    assert_eq!(text(&ask(&p, "GET", "/out", vec![])), "refused");
    // The body's limit, and one byte either side of it.
    for (n, status, said) in [(0, 200, "0"), (1023, 200, "1023"), (1024, 200, "1024"), (1025, 413, "request body too large\n")] {
        let r = ask(&p, "POST", "/size", vec![b'a'; n]);
        assert_eq!((r.status, text(&r).as_str()), (status, said), "{n} bytes");
    }
    // A HEAD over the limit has the refusal's head and none of its body (found in review;
    // FEEDBACK111.md, Q-1751; branch after-099).
    let r = ask(&p, "HEAD", "/size", vec![b'a'; 1025]);
    assert_eq!((r.status, r.body.len(), r.header("content-length")), (413, 0, Some("23")));
}

#[test]
fn q1750_a_broken_policy_stops_the_start() {
    if apart("q1750_a_broken_policy_stops_the_start").is_some() {
        return;
    }
    let no = |name: &str, policy: &str| open(name, SIZE, Some(policy)).err().unwrap_or_else(|| panic!("{name} started"));
    let e = no("toml", "[limits\n");
    assert!(e.contains("quillo.policy"), "{e}");
    let e = no("unknown", "[limits]\nmax_boddy = \"1KB\"\n");
    assert!(e.contains("max_boddy"), "{e}");
    // The host's to say, and a phone has no host.
    let e = no("host", "[env]\nset = { F111_SET = \"x\" }\n");
    assert!(e.contains("`env.set` is the host's to say"), "{e}");
    assert!(std::env::var("F111_SET").is_err());
}

#[test]
fn q1750_an_app_with_no_policy_or_an_empty_one_has_no_limit() {
    if apart("q1750_an_app_with_no_policy_or_an_empty_one_has_no_limit").is_some() {
        return;
    }
    // Over what a server takes by default (10 MB): a photo's or a video's, the person's own.
    for (name, policy) in [("none", None), ("empty", Some(""))] {
        let p = open(name, SIZE, policy).unwrap();
        let r = ask(&p, "POST", "/size", vec![b'a'; 11 << 20]);
        assert_eq!((r.status, text(&r)), (200, (11 << 20).to_string()), "{name}");
        p.stop();
    }
}

const LOOPS: &str = "route GET / = \"hi\"\nroute GET /spins {\n    let n = 0\n    while true { n = n + 1 }\n    return \"never\"\n}\nroute GET /sleeps {\n    sleep(1200)\n    return \"slept\"\n}\n";

#[test]
fn q1759_a_request_past_the_policys_limit_is_ended() {
    if apart("q1759_a_request_past_the_policys_limit_is_ended").is_some() {
        return;
    }
    let p = open("compute", LOOPS, Some("[limits]\nmax_compute = \"300ms\"\n")).unwrap();
    for _ in 0..3 {
        assert_eq!(ask(&p, "GET", "/spins", vec![]).status, 500);
        assert_eq!(text(&ask(&p, "GET", "/", vec![])), "hi", "the app goes on");
    }
    // Waiting is not computing.
    assert_eq!(text(&ask(&p, "GET", "/sleeps", vec![])), "slept");
}

#[test]
fn q1759_a_request_that_computes_for_long_is_named() {
    let Some(said) = apart("q1759_a_request_that_computes_for_long_is_named") else {
        let src = "route GET /long {\n    let t = now()\n    let n = 0\n    while now() - t < 7000 { n = n + 1 }\n    return \"done\"\n}\n";
        let p = open("named", src, None).unwrap();
        let r = ask(&p, "GET", "/long?of=7", vec![]);
        assert_eq!((r.status, text(&r).as_str()), (200, "done"), "with no limit it ends as it would");
        return;
    };
    let lines: Vec<&str> = said.lines().filter(|l| l.contains("has been computing for")).collect();
    assert_eq!(lines.len(), 1, "{said}");
    assert!(lines[0].contains("without letting go: GET /long"), "{}", lines[0]);
}
