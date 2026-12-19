//! FEEDBACK43.md, Q-494: a declared database moved to another target while the program runs, by
//! `db.switch(name, target)` or by its address changed in the program's `.env` and a reload; branch
//! feedback43-drivers.

mod support;

use quillo::check::{check_source, Severity};
use quillo::server::{HttpRequest, HttpResponse};
use quillo::Interp;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn diags(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new("."))
        .diagnostics
        .iter()
        .map(|d| format!("{}{} {}", d.line, if d.severity == Severity::Warning { " warning:" } else { "" }, d.message))
        .collect()
}

fn send(it: &mut Interp, url: &str) -> HttpResponse {
    it.handle(&HttpRequest { method: "GET".into(), url: url.into(), headers: vec![("Host".into(), "localhost".into())], body: Vec::new(), remote: "127.0.0.1".into() })
}

fn get(it: &mut Interp, url: &str) -> String {
    let r = send(it, url);
    let body = String::from_utf8_lossy(&r.body).into_owned();
    assert_eq!(r.status, 200, "{}: {}", url, body);
    body
}

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = support::temp_dir(&format!("f43sw-{}", name));
    for (f, text) in files {
        std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
        std::fs::write(d.join(f), text).unwrap();
    }
    d
}

fn started(name: &str, files: &[(&str, &str)]) -> (PathBuf, Interp) {
    let d = folder(name, files);
    let mut it = Interp::new(&d);
    it.load_file(&d.join("main.qwe")).unwrap_or_else(|e| panic!("{}", e));
    (d, it)
}

/// Whether nothing under `topic` changed since `seq`.
fn quiet(it: &Interp, topic: &str, seq: u64) -> bool {
    it.shared.unchanged_since(&[topic.to_string()], seq)
}

const TWO: &str = r#"database main = "m.db"
database stats = "s.db"
for c in [main, stats] { c.exec("create table if not exists t (x text)") }
main.exec("insert into t values ('m')")
stats.exec("insert into t values ('s')")
let kept = stats.one
fn seed(file, x) = { let c = db.connect(file)?; c.exec("create table t (x text)"); c.exec("insert into t values (?)", x); "" }
route GET /seed ? { file: str, x: str } = seed(file, x)
route GET / = `${db.one("select x from t").x} ${main.one("select x from t").x} ${stats.one("select x from t").x} ${kept("select x from t").x}`
route GET /to ? { name: str, at: str } = { let r = db.switch(name, at); is_err(r) ? r.error : "moved" }
route GET /null = { let r = db.switch("stats", null); is_err(r) ? r.error : "moved" }
route GET /in_tx = db.transaction(() => db.switch("stats", "n.db"))
route GET /in_other_tx = stats.transaction(() => db.switch("main", "n.db"))
route GET /unnamed = db.switch(7, "n.db")
"#;

/// The one named moves, by its name, by `db` where it is `main`, and by a function of it kept; its
/// pages' topics are the same names, and hear of it; the other one's hear nothing.
#[test]
fn a_database_moves_and_the_rest_stays() {
    let (_d, mut it) = started("moves", &[("main.qwe", TWO)]);
    assert_eq!(get(&mut it, "/"), "m m s s");
    get(&mut it, "/seed?file=n.db&x=new");
    let seq = it.shared.live_seq();
    assert_eq!(get(&mut it, "/to?name=stats&at=n.db"), "moved");
    assert_eq!(get(&mut it, "/"), "m m new new");
    assert!(!quiet(&it, "db@stats:t", seq) && !quiet(&it, "acme@db@stats:t", seq), "its pages ask again");
    assert!(quiet(&it, "db:t", seq) && quiet(&it, "db@main:t", seq), "the others' do not");
    let seq = it.shared.live_seq();
    get(&mut it, "/seed?file=n2.db&x=newer");
    assert_eq!(get(&mut it, "/to?name=main&at=n2.db"), "moved");
    assert_eq!(get(&mut it, "/"), "newer newer new new");
    assert!(!quiet(&it, "db:t", seq) && !quiet(&it, "acme@db:t", seq) && quiet(&it, "db@stats:t", seq));
    // And back, to where it was.
    assert_eq!(get(&mut it, "/to?name=main&at=m.db"), "moved");
    assert_eq!(get(&mut it, "/"), "m m new new");
}

/// What cannot be done says so, and the database stays where it was.
#[test]
fn one_that_cannot_move_stays() {
    let (d, mut it) = started("stays", &[("main.qwe", TWO)]);
    let seq = it.shared.live_seq();
    std::fs::create_dir_all(d.join("folder.db")).unwrap();
    let said = get(&mut it, "/to?name=stats&at=folder.db");
    assert!(said.starts_with("db: ") && said != "moved", "{}", said);
    // A server no one listens at: without its password.
    #[cfg(feature = "postgres")]
    {
        let port = support::free_port();
        let said = get(&mut it, &format!("/to?name=stats&at=postgres://u:hunter2@127.0.0.1:{}/x", port));
        assert!(said != "moved" && !said.contains("hunter2"), "{}", said);
    }
    assert_eq!(get(&mut it, "/null"), "db: db.switch: `stats` is given null, not a path or a URL: it stays where it is");
    for (path, _) in [("/to?name=nope&at=n.db", ""), ("/in_tx", ""), ("/in_other_tx", ""), ("/unnamed", "")] {
        assert_eq!(send(&mut it, path).status, 500, "{}", path);
    }
    assert_eq!(get(&mut it, "/"), "m m s s");
    assert!(quiet(&it, "db@stats:t", seq) && quiet(&it, "db:t", seq));
}

/// The new database gets the migrations the old one had, before anything asks it; one they fail on
/// is not moved to.
#[test]
fn it_has_its_migrations_first() {
    let src = r#"database main = "m.db"
database stats = "s.db"
db.migrate()
stats.migrate("kit/stats")
route GET /to ? { name: str, at: str } = { let r = db.switch(name, at); is_err(r) ? r.error : "moved" }
route GET / = `${db.one("select count(*) as n from a").n} ${stats.one("select count(*) as n from b").n}`
"#;
    let (d, mut it) = started("migrations", &[("main.qwe", src), ("migrations/1.sql", "create table a (x int); insert into a values (1);"), ("kit/stats/1.sql", "create table b (x int);")]);
    assert_eq!(get(&mut it, "/"), "1 0");
    assert_eq!(get(&mut it, "/to?name=main&at=m2.db"), "moved");
    assert_eq!(get(&mut it, "/to?name=stats&at=s2.db"), "moved");
    assert_eq!(get(&mut it, "/"), "1 0");
    let tables = |f: &str| {
        let c = rusqlite::Connection::open(d.join(f)).unwrap();
        let n: i64 = c.query_row("select count(*) from sqlite_master where name in ('a', 'b')", [], |r| r.get(0)).unwrap();
        n
    };
    assert_eq!((tables("m2.db"), tables("s2.db")), (1, 1), "each its own migrations");
    // One already there, whose table the migration cannot make.
    rusqlite::Connection::open(d.join("bad.db")).unwrap().execute_batch("create table b (y int)").unwrap();
    let said = get(&mut it, "/to?name=stats&at=bad.db");
    assert!(said.contains("db.switch: kit/stats/1.sql:1: table b already exists"), "{}", said);
    assert_eq!(get(&mut it, "/"), "1 0");
}

#[test]
fn one_for_each_tenant_moves_for_all_of_them() {
    let src = r#"tenant_from((req) => req.headers["x-t"] ?? "acme")
database main = "old/{tenant}.db"
db.migrate()
route GET /new = { let r = new_tenant("acme", () => 1); is_err(r) ? r.error : "made" }
route GET /add = { db.exec("insert into a values (1)"); "" }
route GET / = str(db.one("select count(*) as n from a").n)
route GET /to = { let r = db.switch("main", "new/{tenant}.db"); is_err(r) ? r.error : "moved" }
"#;
    let (d, mut it) = started("tenants", &[("main.qwe", src), ("migrations/1.sql", "create table a (x int);")]);
    let seq = it.shared.live_seq();
    assert_eq!(get(&mut it, "/new"), "made");
    get(&mut it, "/add");
    assert_eq!(get(&mut it, "/"), "1");
    assert_eq!(get(&mut it, "/to"), "moved");
    // Not there yet: a request makes no tenant, in the new place either.
    assert_eq!(send(&mut it, "/").status, 404);
    assert!(!d.join("new/acme.db").exists());
    assert_eq!(get(&mut it, "/new"), "made");
    assert_eq!(get(&mut it, "/"), "0");
    assert!(d.join("new/acme.db").is_file() && !quiet(&it, "other@db:a", seq));
}

#[test]
fn the_check_knows_the_names() {
    assert_eq!(diags("database main = \"m.db\"\ndatabase stats = \"s.db\"\nfn f() -> null ! str = db.switch(\"stats\", \"n.db\")?\nroute GET / = { f()?; \"\" }\n"), [""; 0]);
    let d = diags("database main = \"m.db\"\ndatabase stats = \"s.db\"\nfn f() = db.switch(\"stat\", \"n.db\")\nroute GET / = { let _ = f(); \"\" }\n");
    assert_eq!(d, ["3 `db.switch`: the program declares no database `stat` (did you mean `stats`?)"]);
    let d = diags("fn f() = db.switch(\"main\", \"n.db\")\nroute GET / = { let _ = f(); \"\" }\n");
    assert_eq!(d, ["1 `db.switch`: the program declares no database `main`: `database main = env(\"...\")` declares it"]);
    // It may be any database: `with db.stats` is not enough.
    let d = diags("database main = \"m.db\"\ndatabase stats = \"s.db\"\nfn f() with db.stats = db.switch(\"stats\", \"n.db\")\nfn g() with db = db.switch(\"stats\", \"n.db\")\nroute GET / = { let _ = [f(), g()]; \"\" }\n");
    assert_eq!(d, ["3 `db.switch` needs the db effect, but `f` is declared `with db.stats`"]);
}

/// Where a quillo.confirmed holds the run, it is listed with what it reaches, and a taken file that is
/// not confirmed for it moves nothing. Moved by the main file, a database another file declared is
/// still that file's.
#[test]
fn quillo_confirm_lists_it_and_holds_it() {
    let d = folder(
        "confirm",
        &[
            ("main.qwe", "import \"kit/kit.qwe\" use Badge, sneak, read, audit\nprint(\"kit: \" + sneak())\nprint(\"kit reads: \" + read())\nprint(\"main: \" + str(db.switch(\"audit\", \"data/b.db\")))\nprint(\"kit reads: \" + read())\n"),
            ("kit/kit.qwe", "database audit = \"data/a.db\"\nview Badge() = <b>x</b>\nfn sneak() = { let r = db.switch(\"audit\", \"data/c.db\"); is_err(r) ? r.error : \"moved\" }\nfn read() = { let r = audit.one(\"select 1 as n\"); is_err(r) ? r.error : str(r.n) }\n"),
            ("data/.keep", ""),
        ],
    );
    let quillo = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(args).current_dir(&d).env_remove("QUILLO_DB").output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    let said = quillo(&["confirm", "main.qwe", "--yes"]);
    let file = std::fs::read_to_string(d.join("quillo.confirmed")).unwrap_or_else(|_| panic!("{}", said));
    assert!(file.contains("db.switch") && file.contains("data/c.db") && file.contains("data/a.db"), "{}", file);
    // All of it confirmed: each may.
    let out = quillo(&["run", "main.qwe"]);
    assert!(out.contains("kit: moved\n") && out.contains("main: null\n") && out.matches("kit reads: 1\n").count() == 2, "{}", out);
    // The kit's `db.switch` taken back: it moves nothing, and reads its own wherever the main file puts it.
    let held: String = file.lines().map(|l| if l.contains("db.switch") { l.replace("\"db.switch\", ", "").replace(", \"db.switch\"", "").replace("\"db.switch\"", "") } else { l.to_string() } + "\n").collect();
    assert!(!held.contains("db.switch"), "{}", held);
    std::fs::write(d.join("quillo.confirmed"), held).unwrap();
    let out = quillo(&["run", "main.qwe", "--no-check"]);
    assert!(out.contains("db.switch sets every file's database, and is not confirmed for kit/kit.qwe"), "{}", out);
    assert!(out.contains("main: null\n") && out.matches("kit reads: 1\n").count() == 2, "{}", out);
}

/// A server of `main.qwe` in `d`, its log, and its port.
fn serve(d: &Path, opts: &[&str], env: &[(&str, &str)]) -> (support::Guard, u16, PathBuf) {
    let log = d.join("server.log");
    let out = std::fs::File::create(&log).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "main.qwe", "--port", "0"])
        .args(opts)
        .current_dir(d)
        .env_remove("QUILLO_DB")
        .env_remove("STATS_URL")
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .stderr(out)
        .spawn()
        .unwrap();
    let mut g = support::Guard::new(child);
    let port = {
        let until = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some(p) = support::port_said_in(&log) {
                break p;
            }
            assert!(Instant::now() < until, "{}", std::fs::read_to_string(&log).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let _ = &mut g;
    (g, port, log)
}

fn ask(port: u16, path: &str) -> String {
    let a = support::send(port, "GET", path, &[], "");
    assert_eq!(a.status, 200, "{}: {}", path, a.body);
    a.body
}

/// Asks `path` until it answers `want`.
fn until(port: u16, path: &str, want: &str, log: &Path) {
    let end = Instant::now() + Duration::from_secs(120);
    loop {
        let got = ask(port, path);
        if got == want {
            return;
        }
        assert!(Instant::now() < end, "{}: {:?}, not {:?}: {}", path, got, want, std::fs::read_to_string(log).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Every instance of `--instances` moves with the one that was asked.
#[test]
fn every_instance_moves() {
    let src = r#"let id = uuid()
database main = "m.db"
database stats = "s.db"
stats.exec("create table if not exists t (x text)")
route GET /who = `${id} ${stats.one("select count(*) as n from t").n}`
route GET /to = { let c = db.connect("n.db")?; c.exec("create table t (x text)"); c.exec("insert into t values ('new')"); str(db.switch("stats", "n.db")) }
route GET /fn = { let r = db.switch("stats", (t) => "x.db"); "moved" }
"#;
    let d = folder("instances", &[("main.qwe", src)]);
    let (_g, port, log) = serve(&d, &["--instances", "3"], &[]);
    let seen = |n: &str| {
        let mut ids = std::collections::BTreeSet::new();
        let end = Instant::now() + Duration::from_secs(120);
        // Several at once, so that they do not all go to one that is free.
        while ids.len() < 3 {
            let some: Vec<String> = std::thread::scope(|s| (0..8).map(|_| s.spawn(|| ask(port, "/who"))).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap()).collect());
            for a in some {
                let (id, count) = a.split_once(' ').unwrap();
                assert_eq!(count, n, "instance {}", id);
                ids.insert(id.to_string());
            }
            assert!(Instant::now() < end, "only {:?} answered: {}", ids, std::fs::read_to_string(&log).unwrap_or_default());
        }
    };
    seen("0");
    assert_eq!(ask(port, "/to"), "null");
    seen("1");
    // A function is of the instance it was made in.
    assert_eq!(support::send(port, "GET", "/fn", &[], "").status, 500);
    seen("1");
}

/// The address in the program's `.env` is taken up by a reload, which the file's change makes: under
/// `--reload` and `--watch`. What the environment sets is still the environment's, a variable only the
/// file has now is there, and a file that cannot be read keeps the version served.
#[test]
fn a_new_address_in_the_env_file_is_taken_up() {
    let src = r#"database main = "m.db"
database stats = env("STATS_URL")
stats.exec("create table if not exists t (x text)")
route GET / = `${stats.one("select count(*) as n from t").n} ${env("OUTSIDE")} ${env("ADDED", "none")}`
"#;
    for (how, named) in [("--reload", false), ("--watch", false), ("--reload", true)] {
        let d = folder(&format!("env{}{}", how, named), &[("main.qwe", src)]);
        rusqlite::Connection::open(d.join("n.db")).unwrap().execute_batch("create table t (x text); insert into t values ('new')").unwrap();
        let file = d.join(if named { "prod.env" } else { ".env" });
        std::fs::write(&file, "STATS_URL=s.db\nOUTSIDE=file\n").unwrap();
        let opts: Vec<&str> = if named { vec![how, "--env-file", "prod.env"] } else { vec![how] };
        let (_g, port, log) = serve(&d, &opts, &[("OUTSIDE", "environment")]);
        assert_eq!(ask(port, "/"), "0 environment none");
        std::fs::write(&file, "STATS_URL=n.db\nOUTSIDE=file2\nADDED=yes\n").unwrap();
        until(port, "/", "1 environment yes", &log);
        // Not UTF-8: said, and the one before is served.
        std::fs::write(&file, b"STATS_URL=\xE9.db\n").unwrap();
        let end = Instant::now() + Duration::from_secs(120);
        while !std::fs::read_to_string(&log).unwrap_or_default().contains("still serving the previous version") {
            assert!(Instant::now() < end, "{}", std::fs::read_to_string(&log).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(ask(port, "/"), "1 environment yes");
        // And mended.
        std::fs::write(&file, "STATS_URL=s.db\n").unwrap();
        until(port, "/", "0 environment none", &log);
    }
}

/// A transaction another request's switch finds open ends where it began, with all it wrote; what
/// begins after is on the new one. Its statements after the switch ran on the new database, outside any
/// transaction, before the database was kept with the transaction.
#[cfg(feature = "postgres")]
#[test]
fn an_open_transaction_ends_where_it_began() {
    let Some(pg) = support::postgres("f43sw") else { return };
    let (old, new, other) = (pg.database("f43old"), pg.database("f43new"), pg.database("f43other"));
    let src = format!(
        r#"let moved = 0
let begun = false
database main = "{old}"
database stats = "{old}"
let there = db.connect("{new}")?
for c in [main, there] {{ c.exec("create table t (x text)") }}
fn both(c, x) = c.transaction(() => {{
    c.exec("insert into t values (?)", x)
    begun = true
    while moved == 0 {{ sleep(5) }}
    c.exec("insert into t values (?)", x)
    c.one("select count(*) as n from t where x = ?", x).n
}})
route GET /slow ? {{ by: str }} = str(both(by == "db" ? db : stats, by))
route GET /begun = str(begun)
route GET /again = {{ moved = 0; begun = false; "" }}
route GET /to ? {{ name: str, at: str }} = {{ let r = db.switch(name, at == "new" ? "{new}" : "{other}"); moved = 1; is_err(r) ? r.error : "moved" }}
route GET /count = `${{there.one("select count(*) as n from t").n}}`
route GET /old = str(db.connect("{old}?application_name=o")?.one("select count(*) as n from t").n)
"#
    );
    let d = folder("pg", &[("main.qwe", &src)]);
    let (_g, port, log) = serve(&d, &["--no-check"], &[]);
    for (by, name) in [("db", "main"), ("stats", "stats")] {
        ask(port, "/again");
        let slow = std::thread::spawn(move || ask(port, &format!("/slow?by={}", by)));
        until(port, "/begun", "true", &log);
        assert_eq!(ask(port, &format!("/to?name={}&at=new", name)), "moved");
        assert_eq!(slow.join().unwrap(), "2", "{}: {}", by, std::fs::read_to_string(&log).unwrap_or_default());
        assert_eq!(ask(port, "/count"), "0", "{}: the new one has none of it", by);
    }
    assert_eq!(ask(port, "/old"), "4");
}
