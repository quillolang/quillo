//! FEEDBACK108.md, slice J (branch feedback107-109): the server's and the command line's messages,
//! Q-1672 to Q-1687, and Q-101 seen again. Why `json` is missing (another content type, a body
//! that is no JSON) and the shape it must have; the first item of a request that does not fit, by
//! its place; under `--watch` a builtin error a route returns is logged and its place given to the
//! page; a service's address where its file goes; TLS files in words; an option that needs another;
//! a policy's and quillo.confirmed's keys; quillo.lock's lines; a `.qwep` that is not here; a tick's
//! error under its own name, once; a route that answers a function; `quillo run`'s options with what
//! was given; `redirect("")`; the limits as they were set; one shape of log line; a short secret;
//! a browser compile error's own file and line. Every test runs `quillo` (QUILLO_TEST_BIN may name
//! another binary) with a deadline, servers on ports the system picks.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// A folder of files, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        // A number of its own: tests that share a name run at once.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let d = support::temp_dir(&format!("f108j-{}-{}", name, N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        for (f, text) in files {
            if let Some(p) = Path::new(f).parent() {
                std::fs::create_dir_all(d.join(p)).unwrap();
            }
            std::fs::write(d.join(f), text).unwrap();
        }
        Dir(d)
    }

    fn path(&self, f: &str) -> PathBuf {
        self.0.join(f)
    }

    /// `quillo args` in the folder, under a deadline: (success, stdout, stderr).
    fn quillo(&self, args: &[&str], env: &[(&str, &str)]) -> (bool, String, String) {
        let mut c = Command::new(bin());
        c.args(args).current_dir(&self.0).envs(env.iter().copied()).env("QUILLO_SECRET", "a test secret of forty-three characters or more");
        waited(c, &format!("quillo {:?}", args))
    }

    /// `quillo check file`: whether it passed, and what it said (on stderr).
    fn check(&self, file: &str) -> (bool, String) {
        let (ok, out, err) = self.quillo(&["check", file], &[]);
        (ok, format!("{}{}", out, err))
    }

    /// `quillo run main.qwe --port 0 opts`, its stderr in a file of the folder.
    fn serve(&self, file: &str, opts: &[&str], env: &[(&str, &str)]) -> Served {
        let log = self.path(&format!("{}.log", file));
        let err = std::fs::File::create(&log).unwrap();
        let mut child = Command::new(bin())
            .args(["run", file, "--port", "0", "--workers", "4"])
            .args(opts)
            .current_dir(&self.0)
            .env("QUILLO_SECRET", "a test secret of forty-three characters or more")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(err)
            .spawn()
            .unwrap();
        support::stop_with_tests(&child);
        let port = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| support::port_in_log(&mut child, &log, Duration::from_secs(30)))) {
            Ok(p) => p,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                std::panic::resume_unwind(e)
            }
        };
        Served { child, port, log }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Served {
    child: Child,
    port: u16,
    log: PathBuf,
}

impl Served {
    fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> support::Answer {
        support::send(self.port, method, path, headers, body)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// The log once it holds `what`, within 20 seconds.
    fn logged(&self, what: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let l = self.log();
            if l.contains(what) {
                return l;
            }
            assert!(Instant::now() < deadline, "no {:?} in the log:\n{}", what, l);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A child under a deadline: (success, stdout, stderr).
fn waited(mut cmd: Command, what: &str) -> (bool, String, String) {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let o = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut out, &mut s);
        s
    });
    let e = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut err, &mut s);
        s
    });
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{} passed its deadline", what);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    (status.success(), o.join().unwrap(), e.join().unwrap())
}

/// A server that would start and keep running: started with a deadline of a few seconds, then
/// stopped; (whether it was still running, stderr so far).
fn starts(d: &Dir, args: &[&str]) -> (bool, String) {
    let log = d.path("start.log");
    let err = std::fs::File::create(&log).unwrap();
    let mut child = Command::new(bin()).args(args).current_dir(&d.0).env("QUILLO_SECRET", "a test secret of forty-three characters or more").stdin(Stdio::null()).stdout(Stdio::null()).stderr(err).spawn().unwrap();
    support::stop_with_tests(&child);
    let deadline = Instant::now() + Duration::from_secs(20);
    let running = loop {
        if let Ok(Some(_)) = child.try_wait() {
            break false;
        }
        if support::port_said_in(&log).is_some() {
            break true;
        }
        if Instant::now() > deadline {
            break true;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = child.kill();
    let _ = child.wait();
    (running, std::fs::read_to_string(&log).unwrap_or_default())
}

const JSON: (&str, &str) = ("Content-Type", "application/json");

// ---- Q-1672 and Q-1677: why a request pattern missed -------------------------------------------

const FORM: &str = "route POST /form { json: { name: str, tags: [int] } } {\n  return `ok ${name}`\n}\nroute POST /one { json: { tags: [int] } } = \"one\"\nroute POST /pair { json: { p: [int, str, ..] } } = \"pair\"\nroute POST /grid { json: { grid: [[int]] } } = \"grid\"\nroute POST /m { json: { xs: list } } {\n  return match xs { [x] => \"one\", _ => \"other\" }\n}\ntype Item = { sku: str, qty: int }\nroute POST /r { json: { pairs: [{ k: str, v: int }] } } = `${len(pairs)}`\nroute POST /n { json: { items: [Item] } } = \"n\"\nroute POST /r3 { json: { pairs: [{ k: str, v: int }] } } = `${len(pairs)} ${pairs[2].k} ${pairs[2].v}`\n";

mod q1672_q1677_request_patterns {
    use super::*;

    /// Each miss of `/form`, as the 400 under `--watch` says it.
    fn said(s: &Served, headers: &[(&str, &str)], body: &str) -> String {
        let a = s.send("POST", "/form", headers, body);
        assert_eq!(a.status, 400, "{}", a.body);
        a.body.strip_prefix("bad request: no route pattern matches this request\n").unwrap_or(&a.body).trim_end().to_string()
    }

    #[test]
    fn json_missing_says_why_and_what_it_must_be() {
        let d = Dir::new("q1672", &[("main.qwe", FORM)]);
        let s = d.serve("main.qwe", &["--watch"], &[]);
        let at = "POST /form (main.qwe:1): ";
        // Not JSON, sent as JSON.
        assert_eq!(said(&s, &[JSON], "notjson"), format!("{}`json` is missing: the body is not JSON (line 1, column 2: not a JSON value; text is written in double quotes)", at));
        // Cut short: the column after its last character.
        assert_eq!(said(&s, &[JSON], r#"{"name":"x","tags":[1],"#), format!("{}`json` is missing: the body is not JSON (line 1, column 24: it ends early)", at));
        // JSON, sent as a form (curl's default).
        assert_eq!(
            said(&s, &[("Content-Type", "application/x-www-form-urlencoded")], r#"{"name":"x","tags":[1]}"#),
            format!("{}`json` is missing: the body came as application/x-www-form-urlencoded, not application/json (send `content-type: application/json`, or take `form: {{…}}`)", at)
        );
        // Its parameters left out, the type said in lower case.
        assert_eq!(
            said(&s, &[("Content-Type", "Text/Plain; charset=utf-8")], r#"{"name":"x"}"#),
            format!("{}`json` is missing: the body came as text/plain, not application/json (send `content-type: application/json`, or take `form: {{…}}`)", at)
        );
        // No body at all: what it must be, in place of "what its pattern takes".
        assert_eq!(said(&s, &[], ""), format!("{}`json` is missing, and must be a map with name: str, tags: [int]", at));
        // A JSON type of its own (`+json`), cut on its second line, past a character beyond ASCII.
        assert_eq!(said(&s, &[("Content-Type", "application/ld+json")], "{\"name\":\n\"é"), format!("{}`json` is missing: the body is not JSON (line 2, column 3: it ends early)", at));
        // The form that must keep working.
        assert_eq!(s.send("POST", "/form", &[JSON], r#"{"name":"x","tags":[1]}"#).body, "ok x");
        assert_eq!(s.send("POST", "/form", &[JSON], r#"{"name":"é","tags":[7]}"#).body, "ok é");
        // The log line says the same, once, and never the body.
        let log = s.logged("it ends early");
        assert!(!log.contains("notjson"), "{}", log);
    }

    #[test]
    fn the_first_item_that_does_not_fit_is_named_by_its_place() {
        let d = Dir::new("q1677", &[("main.qwe", FORM)]);
        let s = d.serve("main.qwe", &["--watch"], &[]);
        let at = "POST /form (main.qwe:1): ";
        // `[int]` is a list of ints of any length, as in a form or a query (the user's decision,
        // 2026-12-04): 0, 1 and 3 items are taken.
        for tags in ["[]", "[1]", "[1,2,3]"] {
            let a = s.send("POST", "/form", &[JSON], &format!(r#"{{"name":"x","tags":{}}}"#, tags));
            assert_eq!((a.status, a.body.as_str()), (200, "ok x"), "{}", tags);
        }
        // The first item that is not an int, by its place: the first, the second, the last.
        assert_eq!(said(&s, &[JSON], r#"{"name":"x","tags":["a"]}"#), format!("{}`json.tags[0]` is text, not an int", at));
        assert_eq!(said(&s, &[JSON], r#"{"name":"x","tags":["a",1]}"#), format!("{}`json.tags[0]` is text, not an int", at));
        assert_eq!(said(&s, &[JSON], r#"{"name":"x","tags":[1,"a"]}"#), format!("{}`json.tags[1]` is text, not an int", at));
        assert_eq!(said(&s, &[JSON], r#"{"name":"x","tags":[1,2,3.5]}"#), format!("{}`json.tags[2]` is a float, not an int", at));
        // Nested, `[[int]]`: any length at each level, and a bad item by both places.
        for grid in ["[]", "[[]]", "[[1],[2,3,4],[]]"] {
            assert_eq!(s.send("POST", "/grid", &[JSON], &format!(r#"{{"grid":{}}}"#, grid)).body, "grid", "{}", grid);
        }
        let a = s.send("POST", "/grid", &[JSON], r#"{"grid":[[1],[2,"a"]]}"#);
        assert!(a.body.ends_with("POST /grid (main.qwe:6): `json.grid[1][1]` is text, not an int\n"), "{}", a.body);
        let a = s.send("POST", "/grid", &[JSON], r#"{"grid":[[1],5]}"#);
        assert!(a.body.ends_with("POST /grid (main.qwe:6): `json.grid[1]` is an int, not a list of int\n"), "{}", a.body);
        // A record written in place, and a type of the program's, the same: any length, and a bad
        // item named by its place and its field, never by what was sent.
        let ends = |path: &str, body: &str, end: &str| {
            let a = s.send("POST", path, &[JSON], body);
            assert!(a.status == 400 && a.body.ends_with(end), "{} {}: {}", path, body, a.body);
            assert!(!a.body.contains("secret"), "{}", a.body);
        };
        // `pairs` is bound to the whole list, of any length (the user's decision, 2026-12-04).
        for (pairs, n) in [("[]", "0"), (r#"[{"k":"a","v":1}]"#, "1"), (r#"[{"k":"a","v":1},{"k":"b","v":2},{"k":"c","v":3}]"#, "3")] {
            let a = s.send("POST", "/r", &[JSON], &format!(r#"{{"pairs":{}}}"#, pairs));
            assert_eq!((a.status, a.body.as_str()), (200, n), "{}", pairs);
        }
        let a = s.send("POST", "/r3", &[JSON], r#"{"pairs":[{"k":"a","v":1},{"k":"b","v":2},{"k":"c","v":3}]}"#);
        assert_eq!((a.status, a.body.as_str()), (200, "3 c 3"));
        ends("/r", r#"{"pairs":[{"k":"a","v":1},{"k":"b","v":"secret"}]}"#, "POST /r (main.qwe:11): `json.pairs[1].v` is text, not an int\n");
        ends("/r", r#"{"pairs":[{"k":"a"}]}"#, "POST /r (main.qwe:11): `json.pairs[0].v` is missing, and must be an int\n");
        ends("/r", r#"{"pairs":[{"k":"a","v":1},5]}"#, "POST /r (main.qwe:11): `json.pairs[1]` is an int, not a map with k: str, v: int\n");
        for items in ["[]", r#"[{"sku":"a","qty":1}]"#, r#"[{"sku":"a","qty":1},{"sku":"b","qty":2},{"sku":"c","qty":3}]"#] {
            assert_eq!(s.send("POST", "/n", &[JSON], &format!(r#"{{"items":{}}}"#, items)).body, "n", "{}", items);
        }
        ends("/n", r#"{"items":[{"sku":"a","qty":1},{"sku":"b","qty":"secret"}]}"#, "POST /n (main.qwe:12): `json.items[1].qty` is text, not an int\n");
        ends("/n", r#"{"items":[{"sku":"a","qty":1},{"qty":2}]}"#, "POST /n (main.qwe:12): `json.items[1].sku` is missing\n");
        ends("/n", r#"{"items":[{"sku":"a","qty":1},"secret"]}"#, "POST /n (main.qwe:12): `json.items[1]` is text, not an Item\n");
        ends("/r", r#"{"pairs":[{"k":"a","v":1},null]}"#, "POST /r (main.qwe:11): `json.pairs[1]` is null, not a map with k: str, v: int\n");
        ends("/n", r#"{"items":[null]}"#, "POST /n (main.qwe:12): `json.items[0]` is null, not an Item\n");
        // The program's own `match [x]` still takes exactly one item.
        assert_eq!(s.send("POST", "/m", &[JSON], r#"{"xs":[1]}"#).body, "one");
        assert_eq!(s.send("POST", "/m", &[JSON], r#"{"xs":[1,2]}"#).body, "other");
        // `[int, str, ..]`: the second item, at 1, and at least two.
        let a = s.send("POST", "/pair", &[JSON], r#"{"p":[1,2,3]}"#);
        assert!(a.body.ends_with("POST /pair (main.qwe:5): `json.p[1]` is an int, not a str
"), "{}", a.body);
        let a = s.send("POST", "/pair", &[JSON], r#"{"p":[1]}"#);
        assert!(a.body.ends_with("POST /pair (main.qwe:5): `json.p` holds 1 item, and its pattern [int, str, ..] takes at least 2 items
"), "{}", a.body);
        assert_eq!(s.send("POST", "/pair", &[JSON], r#"{"p":[1,"é",3]}"#).body, "pair");
        // Not a list at all: as before.
        assert_eq!(said(&s, &[JSON], r#"{"name":"x","tags":5}"#), format!("{}`json.tags` is an int, not a list of int", at));
        // A list where a map is taken.
        assert_eq!(said(&s, &[JSON], "[1]"), format!("{}`json` is a list, not a map with name: str, tags: [int]", at));
        assert_eq!(said(&s, &[JSON], "\"text\""), format!("{}`json` is text, not a map with name: str, tags: [int]", at));
        // The value itself is never said.
        let a = s.send("POST", "/form", &[JSON], r#"{"name":"x","tags":["secret-token"]}"#);
        assert!(a.status == 400 && !a.body.contains("secret-token"), "{}", a.body);
    }

    /// `quillo check` reads `pairs` as the server binds it: a list of `{ k: str, v: int }`, and `k`
    /// alone is no name there (Q-1677, the user's decision of 2026-12-04).
    #[test]
    fn check_binds_a_json_list_of_records_as_the_list() {
        let ok = "route POST /r { json: { pairs: [{ k: str, v: int }] } } {\n    let first = pairs[0].k\n    let total = 0\n    for p in pairs {\n        total = total + p.v\n    }\n    return `${first} ${total}`\n}\n";
        let d = Dir::new("q1677c", &[("ok.qwe", ok), ("alone.qwe", "route POST /r { json: { pairs: [{ k: str, v: int }] } } {\n    return `${k}`\n}\n")]);
        let (passed, out) = d.check("ok.qwe");
        assert!(passed, "{}", out);
        let (passed, out) = d.check("alone.qwe");
        assert!(!passed && out.contains("alone.qwe:2:") && out.contains("`k`"), "{}", out);
        let s = d.serve("ok.qwe", &[], &[]);
        let a = s.send("POST", "/r", &[JSON], r#"{"pairs":[{"k":"a","v":1},{"k":"b","v":2}]}"#);
        assert_eq!((a.status, a.body.as_str()), (200, "a 3"));
    }

    #[test]
    fn production_logs_the_reason_and_answers_none_of_it() {
        let d = Dir::new("q1672p", &[("main.qwe", FORM)]);
        let s = d.serve("main.qwe", &[], &[]);
        let a = s.send("POST", "/form", &[JSON], r#"{"name":"x","tags":[1],"#);
        assert_eq!((a.status, a.body.as_str()), (400, "bad request: no route pattern matches this request\n"));
        // One shape of line (Q-1686): the request once, then the 400 and the route's place.
        let log = s.logged("it ends early");
        assert!(log.contains("quillo: warning: POST /form (rid "), "{}", log);
        assert!(log.contains("): 400 (main.qwe:1): `json` is missing: the body is not JSON (line 1, column 24: it ends early)\n"), "{}", log);
        assert!(!log.contains("400: POST /form"), "{}", log);
    }
}

// ---- Q-1673: a builtin error a route returns, under --watch ------------------------------------

const RETURNS: &str = "route GET /q {\n  let n = int(\"abc\")?\n  return `${n}`\n}\nroute GET /m {\n  return { n: int(\"x\"), ok: 1 }\n}\nroute GET /own = err(\"mine\")\n";

mod q1673_watch_logs_a_returned_builtin_error {
    use super::*;

    #[test]
    fn logged_and_placed_under_watch() {
        let d = Dir::new("q1673", &[("main.qwe", RETURNS)]);
        let s = d.serve("main.qwe", &["--watch"], &[]);
        let a = s.send("GET", "/q", &[], "");
        assert_eq!((a.status, a.body.as_str()), (500, r#"{"error":"main.qwe:2: `int`: \"abc\" is not an int"}"#));
        let log = s.logged("GET /q -> 500");
        assert!(log.contains("quillo: error: GET /q (rid ") && log.contains("): main.qwe:2: `int`: \"abc\" is not an int\n"), "{}", log);
        // Inside an answer's map too.
        let a = s.send("GET", "/m", &[], "");
        assert_eq!((a.status, a.body.as_str()), (200, r#"{"n":{"error":"main.qwe:6: `int`: \"x\" is not an int"},"ok":1}"#));
        s.logged("): main.qwe:6: `int`: \"x\" is not an int");
        // The program's own error: as it was written, once in the log.
        let a = s.send("GET", "/own", &[], "");
        assert_eq!((a.status, a.body.as_str()), (500, r#"{"error":"mine"}"#));
        let log = s.logged("GET /own -> 500");
        assert_eq!(log.matches("main.qwe:8: mine").count(), 1, "{}", log);
    }

    #[test]
    fn production_is_as_it_was() {
        let d = Dir::new("q1673p", &[("main.qwe", RETURNS)]);
        let s = d.serve("main.qwe", &[], &[]);
        let a = s.send("GET", "/q", &[], "");
        assert_eq!((a.status, a.body.as_str()), (500, r#"{"error":"internal error"}"#));
        let log = s.logged("GET /q -> 500");
        assert!(log.contains("): main.qwe:2: `int`: \"abc\" is not an int\n"), "{}", log);
        assert_eq!(s.send("GET", "/m", &[], "").body, r#"{"n":{"error":"internal error"},"ok":1}"#);
    }
}

// ---- Q-1674: a service's address where its file goes -------------------------------------------

mod q1674_service_file_or_address {
    use super::*;

    #[test]
    fn an_address_is_an_error_in_check_and_run_without_its_password() {
        let d = Dir::new("q1674", &[("app.qwe", "service risk = \"http://ops:hunter2@127.0.0.1:47997\"\nroute GET / = \"x\"\n")]);
        let want = "`service risk` names its file, not its address: write `service risk = \"risk.qwe\"`, and give the address with `--service-url risk=http://127.0.0.1:47997` (or QUILLO_SERVICE_RISK)";
        let (ok, out) = d.check("app.qwe");
        assert!(!ok && out.contains(&format!("app.qwe:1: error: {}", want)), "{}", out);
        let (ok, _, err) = d.quillo(&["run", "app.qwe", "--no-check", "--port", "0"], &[]);
        assert!(!ok && err.contains(&format!("quillo: app.qwe:1: {}", want)), "{}", err);
        assert!(!out.contains("hunter2") && !err.contains("hunter2"));
    }

    #[test]
    fn a_missing_file_says_where_to_put_it() {
        let d = Dir::new("q1674m", &[("app2.qwe", "service risk = \"risk.qwe\"\nroute GET / = \"x\"\n")]);
        let (ok, _, err) = d.quillo(&["run", "app2.qwe", "--port", "0"], &[]);
        assert!(!ok && err.contains("quillo: app2.qwe:1: service risk: risk.qwe is not here: put it beside app2.qwe, or say where it runs with --service-url risk=http://host:port"), "{}", err);
        // `check` keeps its warning: the service may run elsewhere.
        let (ok, out) = d.check("app2.qwe");
        assert!(ok && out.contains("app2.qwe:1: warning: service risk: risk.qwe is not here, so its calls are not checked"), "{}", out);
    }
}

// ---- Q-1675 and Q-1676: TLS files, and options that need another -----------------------------

fn pem_pair(d: &Dir) {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap().self_signed(&key).unwrap();
    std::fs::write(d.path("c1.pem"), cert.pem()).unwrap();
    std::fs::write(d.path("k1.pem"), key.serialize_pem()).unwrap();
    // The key is its owner's alone, as a key is kept: one other users can read is said at
    // each start (FEEDBACK125.md, Q-2035; branch feedback123-130), and these tests are of
    // what is said of the pair.
    #[cfg(unix)]
    std::fs::set_permissions(d.path("k1.pem"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let pem = cert.pem();
    std::fs::write(d.path("trunc.pem"), &pem[..pem.len() / 2]).unwrap();
}

mod q1675_q1676_tls {
    use super::*;

    #[test]
    fn pem_files_are_said_in_words() {
        let d = Dir::new("q1675", &[("a.qwe", "route GET / = \"x\"\n")]);
        pem_pair(&d);
        let refused = |args: &[&str]| {
            let mut all = vec!["run", "a.qwe", "--port", "0", "--https"];
            all.extend_from_slice(args);
            let (ok, _, err) = d.quillo(&all, &[]);
            assert!(!ok, "{:?}: {}", args, err);
            err
        };
        assert_eq!(refused(&["--tls-cert", "c1.pem", "--tls-key", "c1.pem"]), "quillo: --tls-key c1.pem holds no private key (it holds a certificate: was the certificate given twice?)\n");
        assert_eq!(refused(&["--tls-cert", "trunc.pem", "--tls-key", "k1.pem"]), "quillo: --tls-cert trunc.pem is cut short: its -----BEGIN CERTIFICATE----- has no -----END CERTIFICATE-----\n");
        assert_eq!(refused(&["--tls-cert", "k1.pem", "--tls-key", "k1.pem"]), "quillo: --tls-cert k1.pem holds no certificate (it holds a private key: were the certificate and the key swapped?)\n");
        assert_eq!(refused(&["--tls-cert", "a.qwe", "--tls-key", "k1.pem"]), "quillo: --tls-cert a.qwe holds no certificate (it holds no PEM section)\n");
        // The pair that works still does.
        let (running, err) = starts(&d, &["run", "a.qwe", "--port", "0", "--https", "--no-http3", "--tls-cert", "c1.pem", "--tls-key", "k1.pem"]);
        assert!(running && err.contains("listening on https://"), "{}", err);
    }

    #[test]
    fn h3_port_alone_is_refused_and_tls_alone_is_said() {
        let d = Dir::new("q1676", &[("a.qwe", "route GET / = \"x\"\n")]);
        pem_pair(&d);
        let (ok, _, err) = d.quillo(&["run", "a.qwe", "--port", "0", "--h3-port", "8443"], &[]);
        assert_eq!((ok, err.as_str()), (false, "quillo: --h3-port goes with --http3 or --https: quillo run app.qwe --https --h3-port 8443\n"));
        // TLS files without --https: WebTransport's, a warning, and the server starts.
        let (running, err) = starts(&d, &["run", "a.qwe", "--port", "0", "--tls-cert", "c1.pem", "--tls-key", "k1.pem"]);
        assert!(running && err.contains("quillo: warning: --tls-cert and --tls-key are used for WebTransport only here: add --https to serve pages over TLS\n"), "{}", err);
        // A bad file is checked at start, and said; the server still starts, as before.
        let (running, err) = starts(&d, &["run", "a.qwe", "--port", "0", "--tls-cert", "a.qwe", "--tls-key", "a.qwe"]);
        assert!(running && err.contains("quillo: warning: --tls-cert a.qwe holds no certificate (it holds no PEM section): WebTransport is off, and pages use a WebSocket\n"), "{}", err);
        // A script given them serves nothing, and is told nothing.
        let s = Dir::new("q1676s", &[("s.qwe", "print(\"ran\")\n")]);
        pem_pair(&s);
        let (ok, out, err) = s.quillo(&["run", "s.qwe", "--tls-cert", "c1.pem", "--tls-key", "k1.pem"], &[]);
        assert_eq!((ok, out.as_str(), err.as_str()), (true, "ran\n", ""));
    }
}

// ---- Q-1678: the policy file and quillo.confirmed ---------------------------------------------

mod q1678_policy_and_confirmed {
    use super::*;

    fn policy_says(text: &str) -> String {
        let d = Dir::new("q1678p", &[("a.qwe", "route GET / = \"x\"\n"), ("p.toml", text)]);
        let (ok, _, err) = d.quillo(&["run", "a.qwe", "--port", "0", "--policy", "p.toml"], &[]);
        assert!(!ok, "{}", err);
        err.lines().next().unwrap_or("").to_string()
    }

    #[test]
    fn a_wrong_kind_says_what_the_key_takes_and_what_it_was_given() {
        assert_eq!(policy_says("[limits]\nworkers = \"x\"\n"), "quillo: p.toml:2: `limits.workers` is a positive number, as `--workers` takes, not \"x\"");
        assert_eq!(policy_says("[run]\nwatch = \"yes\"\n"), "quillo: p.toml:2: `run.watch` is true or false, not \"yes\"");
        assert_eq!(policy_says("[plugins]\nbuild = 1\n"), "quillo: p.toml:2: `plugins.build` is true or false, not 1");
        // A long value cut at 40 characters.
        let long = "y".repeat(60);
        assert_eq!(policy_says(&format!("[run]\nwatch = \"{}\"\n", long)), format!("quillo: p.toml:2: `run.watch` is true or false, not \"{}…", "y".repeat(39)));
    }

    #[test]
    fn an_unknown_key_says_where_it_goes_or_what_was_meant() {
        assert_eq!(policy_says("[run]\nmax_compute = 5\n"), "quillo: p.toml:2: `run.max_compute` is not something a policy says: `max_compute` goes under `[limits]`");
        assert_eq!(policy_says("[limits]\nworkrs = 3\n"), "quillo: p.toml:2: `limits.workrs` is not something a policy says (did you mean `limits.workers`?)");
        assert_eq!(policy_says("[http]\nallow = [\"x\"]\n"), "quillo: p.toml:2: `http.allow` is not something a policy says: `allow` goes under `[plugins]` or `[effects]`");
        let far = policy_says("[run]\nnope = true\n");
        assert!(far.starts_with("quillo: p.toml:2: `run.nope` is not something a policy says: `[run]` says trust_proxy, with, watch,") && !far.contains("plugins.build"), "{}", far);
    }

    #[test]
    fn quillo_confirmed_is_said_once_with_its_line() {
        let d = Dir::new("q1678c", &[("main.qwe", "route GET / = \"x\"\n"), ("quillo.confirmed", "[\"main.qwe\"]\nhtp = []\n")]);
        let (ok, out) = d.check("main.qwe");
        assert!(!ok && out.contains("quillo.confirmed:2: error: `htp` is not something quillo.confirmed says (did you mean `http`?)\n"), "{}", out);
        assert_eq!(out.matches("quillo.confirmed").count(), 2, "the path once, and the name in the message: {}", out);
        // Nothing near: the keys it says.
        std::fs::write(d.path("quillo.confirmed"), "[\"main.qwe\"]\nzzzz = []\n").unwrap();
        let (_, out) = d.check("main.qwe");
        assert!(out.contains("quillo.confirmed:2: error: `zzzz` is not something quillo.confirmed says (it says http, files, writes,"), "{}", out);
    }
}

// ---- Q-1679 and Q-1680: quillo.lock and a `.qwep` that is not here ----------------------------

mod q1679_q1680_packages {
    use super::*;

    fn remove_says(lock: &str) -> String {
        let d = Dir::new("q1679", &[("main.qwe", "route GET / = \"x\"\n"), ("quillo.lock", lock)]);
        let (ok, out, err) = d.quillo(&["remove", "acme/widgets"], &[]);
        assert!(!ok, "{}{}", out, err);
        err.trim_end().to_string()
    }

    #[test]
    fn the_lock_says_its_lines() {
        assert_eq!(
            remove_says("[package.acme]\nvendor = \"acme\"\nfle = \"widgets.qwep\"\n"),
            "quillo remove: quillo.lock:1: [package.acme] has no `product` or `file` (`fle` on line 3 is not a key: did you mean `file`?)"
        );
        assert_eq!(remove_says("[package.acme]\nvendor = \"acme\"\nproduct \"widgets\"\n"), "quillo remove: quillo.lock:3: expected `key = \"value\"`, got `product \"widgets\"`");
        assert_eq!(remove_says("vendor = \"acme\"\n"), "quillo remove: quillo.lock:1: `vendor` is before any [package.…] entry, which it would belong to");
        // A misspelling in an entry that has all it needs: refused, not dropped.
        assert_eq!(
            remove_says("[package.\"acme/w\"]\nvendor = \"acme\"\nproduct = \"w\"\nfile = \"w.qwep\"\nsha265 = \"ab\"\n"),
            "quillo remove: quillo.lock:5: `sha265` is not a key: did you mean `sha256`?"
        );
    }

    #[test]
    fn a_key_far_from_all_is_left_for_a_newer_quillo() {
        let lock = "[package.\"acme/w\"]\nvendor = \"acme\"\nproduct = \"w\"\nfile = \"w.qwep\"\nchannel = \"beta\"\n";
        let d = Dir::new("q1679k", &[("main.qwe", "route GET / = \"x\"\n"), ("quillo.lock", lock)]);
        let (_, out, err) = d.quillo(&["remove", "acme/w"], &[]);
        assert!(!err.contains("is not a key") && !out.contains("is not a key"), "{}{}", out, err);
    }

    #[test]
    fn a_missing_qwep_says_whether_the_lock_lists_it() {
        let d = Dir::new("q1680", &[("m.qwe", "import \"acme/widgets.qwep\" use Thing\nroute GET / = \"x\"\n")]);
        let want = "m.qwe:1: error: acme/widgets.qwep is not here, and quillo.lock does not list it: `quillo add acme/widgets` fetches it";
        let (ok, out) = d.check("m.qwe");
        assert!(!ok && out.contains(want), "{}", out);
        let (ok, _, err) = d.quillo(&["run", "m.qwe", "--no-check", "--port", "0"], &[]);
        assert!(!ok && err.contains("quillo: m.qwe:1: acme/widgets.qwep is not here, and quillo.lock does not list it: `quillo add acme/widgets` fetches it"), "{}", err);
        std::fs::write(d.path("quillo.lock"), "[package.\"acme/widgets\"]\nvendor = \"acme\"\nproduct = \"widgets\"\nfile = \"acme/widgets.qwep\"\n").unwrap();
        let (_, out) = d.check("m.qwe");
        assert!(out.contains("m.qwe:1: error: acme/widgets.qwep is not here, though quillo.lock lists it: `quillo add acme/widgets` fetches it again"), "{}", out);
    }
}

// ---- Q-1681: a tick's error under its own name, once -------------------------------------------

mod q1681_ticks {
    use super::*;

    #[test]
    fn a_failing_tick_is_logged_as_itself_once() {
        let src = "let runs = 0\nfn tick() {\n  runs = runs + 1\n  return int(\"x\")?\n}\nevery(50, tick)\nroute GET /runs = runs\n";
        let d = Dir::new("q1681", &[("main.qwe", src)]);
        let s = d.serve("main.qwe", &[], &[]);
        // Several runs, by the program's own count, not by time.
        let deadline = Instant::now() + Duration::from_secs(20);
        while s.send("GET", "/runs", &[], "").body.parse::<u32>().unwrap_or(0) < 5 {
            assert!(Instant::now() < deadline, "the tick did not run: {}", s.log());
            std::thread::sleep(Duration::from_millis(20));
        }
        let log = s.log();
        let line = "quillo: error: every(50, tick) (main.qwe:6): main.qwe:4: `int`: \"x\" is not an int\n";
        assert_eq!(log.matches(line).count(), 1, "{}", log);
        assert!(!log.contains("/_quillo/tick/"), "{}", log);
    }

    #[test]
    fn a_job_is_named_as_written() {
        let src = "fn sweep() {\n  return int(\"y\")?\n}\nschedule(\"1s\", sweep)\nroute GET / = \"x\"\n";
        let d = Dir::new("q1681j", &[("main.qwe", src)]);
        let s = d.serve("main.qwe", &[], &[]);
        s.logged("quillo: error: schedule(\"1s\", sweep) (main.qwe:4): main.qwe:2: `int`: \"y\" is not an int\n");
    }
}

// ---- Q-1682: a route that answers a function ---------------------------------------------------

mod q1682_function_answers {
    use super::*;

    #[test]
    fn check_refuses_it_and_the_run_names_its_place() {
        let src = "fn f() {\n  return 1\n}\ncomponent Home() {\n  <p>hi</p>\n}\nroute GET /fn = f\nroute GET /home = Home\nroute GET /m = { items: [1, 2, { handler: f }] }\nroute GET /ok = f()\n";
        let d = Dir::new("q1682", &[("s.qwe", src)]);
        let (ok, out) = d.check("s.qwe");
        assert!(!ok, "{}", out);
        assert!(out.contains("s.qwe:7: error: the answer of GET /fn is the function `f`, not its result: call it, `f(…)`"), "{}", out);
        assert!(out.contains("s.qwe:8: error: the answer of GET /home is the component `Home`, not what it shows: write `<Home/>`"), "{}", out);
        // In the answer, a warning as before.
        assert!(out.contains("s.qwe:9: warning: this route's answer holds a function at `items[2].handler`"), "{}", out);
        let s = d.serve("s.qwe", &["--no-check"], &[]);
        assert_eq!(s.send("GET", "/m", &[], "").status, 500);
        s.logged("): `answer.items[2].handler` is a function, which JSON cannot hold\n");
        assert_eq!(s.send("GET", "/fn", &[], "").status, 500);
        s.logged("): `answer` is a function, which JSON cannot hold\n");
        assert_eq!(s.send("GET", "/ok", &[], "").body, "1");
    }
}

// ---- Q-1683: `quillo run`'s options say what they were given ----------------------------------

mod q1683_options {
    use super::*;

    fn refused(args: &[&str]) -> String {
        let d = Dir::new("q1683", &[("a.qwe", "route GET / = \"x\"\n")]);
        let mut all = vec!["run", "a.qwe"];
        all.extend_from_slice(args);
        let (ok, _, err) = d.quillo(&all, &[]);
        assert!(!ok, "{:?}: {}", args, err);
        err.trim_end().to_string()
    }

    #[test]
    fn each_says_what_was_given() {
        assert_eq!(refused(&["--workers", "0"]), "quillo: --workers is a positive number, got \"0\"");
        assert_eq!(refused(&["--max-compute", "5x"]), "quillo: --max-compute is a length of time such as 500ms, 2s or 1m, got \"5x\"");
        assert_eq!(refused(&["--drain", ""]), "quillo: --drain is a length of time such as 500ms, 30s or 2m, got \"\"");
        assert_eq!(refused(&["--trust-proxy", "1.2.3.4", "--trust-proxy", "1.2.3.5"]), "quillo: --trust-proxy is given twice: give it once, with the addresses joined by commas: --trust-proxy 1.2.3.4,1.2.3.5");
        assert_eq!(refused(&["--trust-proxy", "nope"]), "quillo: --trust-proxy is addresses or networks, as 127.0.0.1 or 10.0.0.0/8,192.168.0.0/16, got \"nope\"");
        assert_eq!(refused(&["--wt-port", "70000"]), "quillo: --wt-port is a port number from 1 to 65535, got \"70000\"");
        assert_eq!(refused(&["--user-header", "x-a", "--user-header", "x-b"]), "quillo: --user-header is given twice: give it once");
        // A URL's password is left out; a long value cut at 40 characters, unicode whole.
        assert_eq!(refused(&["--service-url", "risk=ftp://ops:hunter2@h"]), "quillo: --service-url is name=http://host:port (billing=http://10.0.0.5:8081), got \"risk=ftp://h\"");
        let long = format!("{}é", "9".repeat(45));
        assert_eq!(refused(&["--workers", &long]), format!("quillo: --workers is a positive number, got \"{}…\" (46 characters)", "9".repeat(40)));
        // The value that works still does.
        let d = Dir::new("q1683ok", &[("a.qwe", "route GET / = \"x\"\n")]);
        let (running, err) = starts(&d, &["run", "a.qwe", "--port", "0", "--workers", "2", "--trust-proxy", "1.2.3.4,1.2.3.5", "--max-compute", "2s"]);
        assert!(running && !err.contains("got \""), "{}", err);
    }
}

// ---- Q-1684: `redirect("")` -------------------------------------------------------------------

#[test]
fn q1684_an_empty_redirect_is_an_error() {
    let d = Dir::new("q1684", &[("r.qwe", "route GET /r = redirect(\"\")\nroute GET /s = redirect(\"  \")\nroute GET /ok = redirect(\"/\")\n")]);
    let s = d.serve("r.qwe", &[], &[]);
    let a = s.send("GET", "/r", &[], "");
    assert_eq!(a.status, 500);
    assert!(a.header("location").is_none());
    s.logged("): r.qwe:1: `redirect` is given an empty URL: give a path such as \"/\"\n");
    assert_eq!(s.send("GET", "/s", &[], "").status, 500);
    let a = s.send("GET", "/ok", &[], "");
    assert_eq!((a.status, a.header("location")), (303, Some("/")));
}

// ---- Q-1685: the limits as they were set ------------------------------------------------------

#[test]
fn q1685_limits_are_said_as_they_were_set() {
    let src = "route GET /spin {\n  let n = 0\n  while n >= 0 {\n    n = n + 1\n  }\n  return `${n}`\n}\nroute GET /big = \"x\".repeat(2000000)\nroute POST /form { form: { a: str } } = \"ok\"\n";
    let d = Dir::new("q1685", &[("l.qwe", src)]);
    let s = d.serve("l.qwe", &["--max-memory", "1MB", "--max-body", "1KB", "--max-compute", "300ms"], &[]);
    assert_eq!(s.send("GET", "/spin", &[], "").status, 500);
    s.logged("): l.qwe:3: this request computed for longer than --max-compute allows (300ms)\n");
    assert_eq!(s.send("GET", "/big", &[], "").status, 500);
    s.logged("): l.qwe:8: this request's value would be bigger than --max-memory allows (1MB)\n");
    // At the limit and one past it.
    let form = |n: usize| format!("a={}", "x".repeat(n - 2));
    assert_eq!(s.send("POST", "/form", &[("Content-Type", "application/x-www-form-urlencoded")], &form(1024)).body, "ok");
    let a = s.send("POST", "/form", &[("Content-Type", "application/x-www-form-urlencoded")], &form(1025));
    // The client is told as before; the size and the limit are the log's only (Q-1685's review).
    assert_eq!((a.status, a.body.as_str()), (413, "request body too large\n"));
    s.logged("POST /form HTTP/1.1 -> 413 (a body of 1025 bytes, over --max-body, 1KB)\n");
    // Another refusal keeps its own words for the client.
    let b = s.send("POST", "/form", &[("Content-Type", "application/x-www-form-urlencoded"), ("Content-Encoding", "br")], "a=1");
    assert_eq!((b.status, b.body.as_str()), (415, "a body in a coding this server cannot read (it takes gzip)\n"));
}

// ---- Q-1686: one shape of log line for a server fn -------------------------------------------

#[test]
fn q1686_a_server_fns_error_has_the_request_and_its_rid() {
    let src = "fn share(n: int) {\n  return 100 / n\n}\nserver fn save(n: int) {\n  return share(n)\n}\nroute GET / = \"x\"\n";
    let d = Dir::new("q1686", &[("t3.qwe", src)]);
    let s = d.serve("t3.qwe", &[], &[]);
    let a = s.send("POST", "/_quillo/rpc/save", &[JSON], "[0]");
    assert_eq!(a.status, 500);
    let log = s.logged("t3.qwe:2: division by zero");
    let line = log.lines().find(|l| l.contains("division by zero")).unwrap();
    assert!(line.starts_with("quillo: error: POST /_quillo/rpc/save (rid ") && line.contains("): server fn `save`: t3.qwe:2: division by zero"), "{}", log);
    assert!(log.contains("\n  in share, called at t3.qwe:5\n"), "{}", log);
    assert!(!log.contains("error in server fn"), "{}", log);
}

// ---- Q-1687: a short QUILLO_SECRET -------------------------------------------------------------

#[test]
fn q1687_a_short_secret_is_warned_of_and_the_server_starts() {
    let d = Dir::new("q1687", &[("a.qwe", "route GET / = \"x\"\n")]);
    let s = d.serve("a.qwe", &[], &[("QUILLO_SECRET", "x")]);
    let log = s.log();
    assert!(log.contains("quillo: QUILLO_SECRET is 1 character; a signing secret should be at least 32 random bytes, which is 43 characters or more (`openssl rand -hex 32` makes one of 64)\n"), "{}", log);
    assert!(!log.contains("is 1 characters") && !log.contains(": x\n"), "{}", log);
    drop(s);
    // 42 characters is one short; 43 is enough (it was 31 and 32: FEEDBACK117.md, Q-1877).
    let s = d.serve("a.qwe", &[], &[("QUILLO_SECRET", &"s".repeat(42))]);
    assert!(s.log().contains("QUILLO_SECRET is 42 characters;"), "{}", s.log());
    drop(s);
    let s = d.serve("a.qwe", &[], &[("QUILLO_SECRET", &"s".repeat(43))]);
    assert!(!s.log().contains("QUILLO_SECRET is"), "{}", s.log());
}

// ---- Q-101: a browser compile error names its own file and line --------------------------------

mod q101_browser_compile_errors {
    use super::*;

    const MAIN: &str = "import \"lib.qwe\" use rules, helper\n\ncomponent Counter(start: int) {\n  state count = start\n  <button onclick={() => count = count + 1}>{rules[0](count)}</button>\n}\nroute GET / = <Counter start={1}/>\n";

    #[test]
    fn a_top_level_value_is_said_at_its_own_file() {
        let lib = "fn helper(x: int) {\n  return x + 1\n}\n\nlet rules = [(x) => udp.send(\"a\", 1)]\n";
        let d = Dir::new("q101a", &[("main.qwe", MAIN), ("lib.qwe", lib)]);
        let (ok, _, err) = d.quillo(&["run", "main.qwe", "--no-check", "--port", "0"], &[]);
        assert!(!ok && err.contains("quillo: lib.qwe:5: `udp` is not available in the browser, where `rules`'s functions run for <Counter> (called at main.qwe:5): call them from a `server fn`"), "{}", err);
        // Said at its own file and line; the caller's place is named in the message, as what brought
        // it to the browser (FEEDBACK108.md, Q-1690; branch feedback107-109).
        assert!(!err.contains("quillo: main.qwe:5") && err.matches("main.qwe:5").count() == 1, "{}", err);
    }

    #[test]
    fn a_helper_is_said_at_its_own_line() {
        let lib = "fn load() with db {\n  return 1\n}\n";
        let main = "import \"lib.qwe\" use load\n\ncomponent Counter(start: int) {\n  state count = start\n  <div>\n    <p>hello</p>\n    <button onclick={() => load()}>{count}</button>\n  </div>\n}\nroute GET / = <Counter start={1}/>\n";
        let d = Dir::new("q101b", &[("main.qwe", main), ("lib.qwe", lib)]);
        let (ok, _, err) = d.quillo(&["run", "main.qwe", "--no-check", "--port", "0"], &[]);
        assert!(!ok && err.contains("quillo: lib.qwe:1: `load` declares `with db`, which the browser cannot do, and it runs there for <Counter> (called at main.qwe:7): make it a `server fn`"), "{}", err);
        assert!(!err.contains("lib.qwe:7"), "{}", err);
    }
}
