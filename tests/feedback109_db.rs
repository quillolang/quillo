//! FEEDBACK109.md, Q-1710 (branch feedback107-109): a connection's function taken as a value
//! (`let ex = c2.exec`, then `ex(...)`) ran on the program's own database, not on `c2`. Each is
//! now bound to its connection: handed on, kept in a list or a map, called after the variable was
//! given another connection, in a held run (`quillo.confirmed`), for a tenant, on PostgreSQL and
//! MariaDB as on SQLite. What the program's own database holds is read afterwards, by another run.
//! PostgreSQL and MariaDB run as throwaway servers (tests/support), and their tests say so when
//! they are not installed. `QUILLO_TEST_BIN` names another quillo to run (the branch's parent, to
//! see a test fail there).

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// A child under a deadline: (success, stdout, stderr).
fn waited(mut cmd: Command, what: &str) -> (bool, String, String) {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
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
            panic!("{} passed its deadline", what);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    (status.success(), o.join().unwrap(), e.join().unwrap())
}

/// A folder of files, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = support::temp_dir(&format!("f109db-{}", name));
        for (f, text) in files {
            if let Some(p) = Path::new(f).parent() {
                std::fs::create_dir_all(d.join(p)).unwrap();
            }
            std::fs::write(d.join(f), text).unwrap();
        }
        Dir(d)
    }

    fn quillo(&self, args: &[&str]) -> (bool, String, String) {
        let mut c = Command::new(bin());
        c.args(args).current_dir(&self.0).env_remove("QUILLO_DB");
        waited(c, &format!("quillo {:?}", args))
    }

    /// `quillo check` of main.qwe, which must pass, then its run: the lines it printed, and its
    /// errors.
    fn run(&self) -> (Vec<String>, String) {
        let (ok, out, err) = self.quillo(&["check", "main.qwe"]);
        assert!(ok, "quillo check failed:\n{}{}", out, err);
        let (_, out, err) = self.quillo(&["run", "--no-check", "main.qwe"]);
        (out.lines().map(String::from).collect(), err)
    }

    /// The run held to a `quillo.confirmed` that `quillo confirm --yes` wrote.
    fn held_run(&self) -> (Vec<String>, String) {
        let (ok, out, err) = self.quillo(&["confirm", "--yes"]);
        assert!(ok, "quillo confirm failed:\n{}{}", out, err);
        assert!(self.0.join("quillo.confirmed").exists(), "no quillo.confirmed");
        self.run()
    }

    /// The run held to the `quillo.confirmed` given.
    fn held_run_with(&self, confirmed: &str) -> (Vec<String>, String) {
        std::fs::write(self.0.join("quillo.confirmed"), confirmed).unwrap();
        self.run()
    }

    /// What a SQLite file holds, read by another run (with no `quillo.confirmed`): its tables, and
    /// the rows of `table` if it has it.
    fn holds(&self, file: &str, table: &str) -> String {
        let _ = std::fs::remove_file(self.0.join("quillo.confirmed"));
        assert!(self.0.join(file).exists(), "{} was not made", file);
        let src = format!(
            "db.open({file:?})\nlet names = db.query(\"select name from sqlite_master where type = 'table' order by name\") | map((r) => r.name)\nprint(names, contains(names, {table:?}) ? db.query(\"select * from {table} order by 1\") : [])\n"
        );
        std::fs::write(self.0.join("look.qwe"), src).unwrap();
        let (ok, out, err) = self.quillo(&["run", "--no-check", "look.qwe"]);
        assert!(ok, "reading {}: {}", file, err);
        out.trim_end().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[track_caller]
fn same(got: &[String], err: &str, want: &[&str]) {
    let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
    assert_eq!(got, &want[..], "\ngot:\n{}\nwant:\n{}\nstderr:\n{}", got.join("\n"), want.join("\n"), err);
}

mod q1710_bound_members {
    use super::*;

    /// Every way a connection's function is taken: as a value, handed to a function, kept in a
    /// list and a map, put in a map of another `$db`, called after `c2` was given another
    /// connection; `exec`, `exec_many`, `query`, `one`, `transaction`, `migrate` and `sql_name`.
    const MAIN: &str = r#"db.open("main.db")
db.exec("create table if not exists m (x int)")
let c2 = db.connect("other.db")?
let c3 = db.connect("third.db")?
c3.exec("create table if not exists u (x int)")
let ex = c2.exec
print(ex("create table u (x int)"))
print(ex("insert into u (x) values (1)"))
fn run(f, sql) {
    return f(sql)
}
print(run(ex, "insert into u (x) values (2)"))
let fs = [c2.exec, c3.exec]
let m = { put: c2.exec }
print(fs[0]("insert into u (x) values (3)"))
print(fs[1]("insert into u (x) values (30)"))
print(m.put("insert into u (x) values (4)"))
let other = { "$db": 1, exec: c2.exec }
print(other.exec("insert into u (x) values (5)"))
let many = c2.exec_many
print(many("insert into u (x) values (?)", [[6], [7]]))
let q = c2.query
let one = c2.one
let t2 = c2.transaction
print(t2(() => {
    ex("insert into u (x) values (99)")
    return err("rolled back")
}))
let c2 = c3
print(q("select x from u order by x") | map((r) => r.x))
print(one("select count(*) as n from u"))
print(c2.one("select count(*) as n from u"))
let mig = c3.migrate
print(mig("migrations"))
let sn = c3.sql_name
print(sn("ab"))
print(ex == db.exec, str(ex), ex == fs[1])
"#;

    const MIGRATION: &str = "create table made (y int);\n";

    const WANT: &[&str] = &[
        "{ changes: 0, last_id: null }",
        "{ changes: 1, last_id: 1 }",
        "{ changes: 1, last_id: 2 }",
        "{ changes: 1, last_id: 3 }",
        "{ changes: 1, last_id: 1 }",
        "{ changes: 1, last_id: 4 }",
        "{ changes: 1, last_id: 5 }",
        "{ changes: 2 }",
        "err(\"rolled back\")",
        "[1, 2, 3, 4, 5, 6, 7]",
        "{ n: 7 }",
        "{ n: 1 }",
        "[\"001_made.sql\"]",
        "\"ab\"",
        "true <builtin db.exec> true",
    ];

    fn check_files(d: &Dir) {
        // The program's own database has its own table alone, and nothing in it.
        assert_eq!(d.holds("main.db", "m"), "[\"m\"] []");
        assert_eq!(d.holds("other.db", "u"), "[\"u\"] [{ x: 1 }, { x: 2 }, { x: 3 }, { x: 4 }, { x: 5 }, { x: 6 }, { x: 7 }]");
        assert_eq!(d.holds("third.db", "u"), "[\"_quillo_migrations\", \"made\", \"u\"] [{ x: 30 }]");
    }

    #[test]
    fn a_connections_functions_taken_as_values_run_on_it() {
        let d = Dir::new("values", &[("main.qwe", MAIN), ("migrations/001_made.sql", MIGRATION)]);
        let (got, err) = d.run();
        same(&got, &err, WANT);
        check_files(&d);
    }

    #[test]
    fn held_to_a_quillo_confirmed_they_run_on_it_too() {
        let d = Dir::new("held", &[("main.qwe", MAIN), ("migrations/001_made.sql", MIGRATION)]);
        // As `quillo confirm` writes it, with the folder `mig("migrations")` reads, which it
        // cannot see through the value.
        let (got, err) = d.held_run_with("[\"main.qwe\"]\nfiles = [\"migrations/\"]\nwrites = [\"main.db\", \"other.db\", \"third.db\"]\n");
        same(&got, &err, WANT);
        check_files(&d);
    }

    /// Handed to another file's function, and taken there from a connection handed to it, in a
    /// held run and in one with no `quillo.confirmed`.
    const KIT_MAIN: &str = r#"import kit/put.qwe use put, grab
db.open("main.db")
db.exec("create table if not exists m (x int)")
let c2 = db.connect("other.db")?
c2.exec("create table if not exists u (x int)")
print(put(c2.exec, 5))
let g = grab(c2)
print(g("select x from u"))
"#;

    const KIT: &str = "fn put(f, x) {\n    return f(\"insert into u (x) values (?)\", x)\n}\nfn grab(c) {\n    return c.query\n}\n";

    #[test]
    fn handed_to_another_files_function_they_stay_on_their_connection() {
        for held in [false, true] {
            let d = Dir::new(if held { "kit-held" } else { "kit" }, &[("main.qwe", KIT_MAIN), ("kit/put.qwe", KIT)]);
            let (got, err) = if held { d.held_run() } else { d.run() };
            same(&got, &err, &["{ changes: 1, last_id: 1 }", "[{ x: 5 }]"]);
            assert_eq!(d.holds("main.db", "m"), "[\"m\"] []", "held: {}", held);
            assert_eq!(d.holds("other.db", "u"), "[\"u\"] [{ x: 5 }]", "held: {}", held);
        }
    }

    /// The program's database is one per tenant: a connection's function taken as a value runs on
    /// that connection inside `new_tenant` and `with_tenant`, and a tenants' connection's on the
    /// tenant's own database of that connection.
    const TENANTS: &str = r#"db.open("data/{tenant}.db")
let c2 = db.connect("other.db")?
c2.exec("create table if not exists u (x int)")
let tc = db.connect("t/{tenant}.db")?
let ex = c2.exec
let te = tc.exec
let tq = tc.query
print(new_tenant("acme", () => {
    db.exec("create table if not exists u (x int)")
    ex("insert into u (x) values (1)")
    te("create table if not exists v (y int)")
    return te("insert into v (y) values (7)")
}))
print(with_tenant("acme", () => db.one("select count(*) as n from u")))
print(with_tenant("acme", () => tq("select y from v")))
let ts = tc.tenants
let there = tc.tenant_exists
print(ts(), there("acme"), there("zz"))
print(c2.query("select x from u"))
"#;

    #[test]
    fn for_a_tenant_they_run_on_their_connection() {
        for held in [false, true] {
            let d = Dir::new(if held { "tenants-held" } else { "tenants" }, &[("main.qwe", TENANTS)]);
            // `quillo confirm` writes `data/{tenant}.db`, which does not let `new_tenant` make
            // data/acme.db in a held run, at the branch's parent too: each tenant's file is named.
            let confirmed = "[\"main.qwe\"]\nwrites = [\"data/{tenant}.db\", \"data/acme.db\", \"other.db\", \"t/{tenant}.db\", \"t/acme.db\"]\n";
            let (got, err) = if held { d.held_run_with(confirmed) } else { d.run() };
            same(&got, &err, &["{ changes: 1, last_id: 1 }", "{ n: 0 }", "[{ y: 7 }]", "[\"acme\"] true false", "[{ x: 1 }]"]);
            // The tenant's own database has its table alone, and nothing in it.
            assert_eq!(d.holds("data/acme.db", "u"), "[\"u\"] []", "held: {}", held);
            assert_eq!(d.holds("t/acme.db", "v"), "[\"v\"] [{ y: 7 }]", "held: {}", held);
        }
    }

    /// Shards' functions are bound to the shards: taken as a value, `exec` says what it says
    /// called on them, and `on` gives the shard's connection.
    #[test]
    fn shards_functions_are_bound_to_the_shards() {
        let src = r#"db.open("main.db")
let sh = db.shards(["s1.db", "s2.db"])?
let she = sh.exec
print(sh.exec("select 1"))
print(she("select 1"))
let on = sh.on
let s = on(1)
let se = s.exec
print(se("create table u (x int)"))
print(se("insert into u (x) values (1)"))
let all = sh.all
print(all("select count(*) as n from u").error)
print(db.query("select name from sqlite_master"))
"#;
        let d = Dir::new("shards", &[("main.qwe", src)]);
        let (got, err) = d.run();
        let shards = "err(\"db: these are shards: `.on(key)` is the one for a key, `.all(sql)` asks every one\")";
        same(&got, &err, &[shards, shards, "{ changes: 0, last_id: null }", "{ changes: 1, last_id: 1 }", "db: shard 1: no such table: u", "[]"]);
    }

    /// However many connections a program has made, a connection's function taken as a value is
    /// bound to its own: no pool of them runs out, whatever ran before (600 connections of a
    /// function, and shards made again in a function 100 times).
    #[test]
    fn no_number_of_connections_made_runs_out_the_bound_functions() {
        let src = r#"db.open("main.db")
db.exec("create table if not exists m (x int)")
let first = db.connect("first.db")?
let fex = first.exec
let cs = range(0, 600) | map((i) => db.connect((t) => "x.db"))
fn sharded(i) {
    return db.shards(["s1.db", "s2.db"])
}
let ss = range(0, 100) | map(sharded)
let last = db.connect("last.db")?
let ex = last.exec
print(ex("create table t (x int)"))
print(ex("insert into t (x) values (1)"))
print(fex("create table f (x int)"))
let sn = cs[599].sql_name
print(sn("ab"))
let on = ss[99].on
print(on(1).one("select 1 as one"))
"#;
        let d = Dir::new("many", &[("main.qwe", src)]);
        let (got, err) = d.run();
        same(&got, &err, &["{ changes: 0, last_id: null }", "{ changes: 1, last_id: 1 }", "{ changes: 0, last_id: null }", "\"ab\"", "{ one: 1 }"]);
        assert_eq!(d.holds("main.db", "m"), "[\"m\"] []");
        assert_eq!(d.holds("last.db", "t"), "[\"t\"] [{ x: 1 }]");
        assert_eq!(d.holds("first.db", "f"), "[\"f\"] []");
    }

    /// A GET of `path` on 127.0.0.1:`port`: the answer's body.
    fn get(port: u16, path: &str) -> String {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        write!(s, "GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", path).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or(out)
    }

    /// A connection's call refused before its function took the connection (`c2.migrate(5)`, on
    /// it or as a value) leaves nothing set for the next call: under 16 clients at once, every
    /// other request's own `db.exec` runs on the program's database (on the branch's parent, 211
    /// of 300 ran on `c2`'s, which has no table `m`).
    #[test]
    fn a_refused_call_leaves_no_connection_for_the_next_request() {
        let src = r#"db.open("main.db")
db.exec("create table if not exists m (x int)")
let c2 = db.connect("other.db")?
c2.exec("create table if not exists u (x int)")

route GET /b = {
    let r = db.exec("insert into m (x) values (2)")
    return is_err(r) ? r.error : "ok"
}

route GET /bad = {
    c2.migrate(5)
    return "bad"
}

route GET /bad2 = {
    let mg = c2.migrate
    mg(5)
    return "bad"
}

route GET /count = {
    return str(db.one("select count(*) as n from m").n)
}
"#;
        let d = Dir::new("stale", &[("main.qwe", src)]);
        let child = Command::new(bin())
            .args(["run", "--no-check", "main.qwe", "--port", "0", "--workers", "8"])
            .current_dir(&d.0)
            .env_remove("QUILLO_DB")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut server = support::Guard::new(child);
        let port = support::port_in_stderr(&mut server.0, "main.qwe", Instant::now() + Duration::from_secs(20));
        let next = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let threads: Vec<_> = (0..16)
            .map(|_| {
                let next = next.clone();
                std::thread::spawn(move || {
                    let mut said = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= 900 {
                            return said;
                        }
                        match i % 3 {
                            0 => said.push(get(port, "/b")),
                            1 => drop(get(port, "/bad")),
                            _ => drop(get(port, "/bad2")),
                        }
                    }
                })
            })
            .collect();
        let said: Vec<String> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
        let wrong: Vec<&String> = said.iter().filter(|b| b.as_str() != "ok").collect();
        assert_eq!(said.len(), 300);
        assert!(wrong.is_empty(), "{} of 300 were not ok, the first: {:?}", wrong.len(), wrong.first());
        assert_eq!(get(port, "/count"), "300");
    }

    /// PostgreSQL's and MariaDB's connections: as SQLite's, in a run with no `quillo.confirmed`
    /// and a held one, each on a table of its own.
    fn on_a_server(name: &str, url: &str) {
        for held in [false, true] {
            let t = if held { "u_held" } else { "u_plain" };
            let src = format!(
                r#"db.open("main.db")
db.exec("create table if not exists m (x int)")
let c2 = db.connect("{url}")?
let ex = c2.exec
print(ex("create table {t} (x int)").changes)
fn run(f, sql) {{
    return f(sql)
}}
print(run(ex, "insert into {t} (x) values (1)").changes)
let kept = [c2.query]
let one = c2.one
let c2 = null
print(kept[0]("select x from {t} order by x"))
print(one("select count(*) as n from {t}"))
"#
            );
            let d = Dir::new(&format!("{}-{}", name, t), &[("main.qwe", &src)]);
            let (got, err) = if held { d.held_run() } else { d.run() };
            same(&got, &err, &["0", "1", "[{ x: 1 }]", "{ n: 1 }"]);
            assert_eq!(d.holds("main.db", t), "[\"m\"] []", "held: {}", held);
        }
    }

    #[test]
    fn on_postgresql_they_run_on_their_connection() {
        let Some(pg) = support::postgres("f109db") else {
            eprintln!("skipped: PostgreSQL is not installed");
            return;
        };
        let url = pg.database("f109db");
        on_a_server("pg", &url);
    }

    #[test]
    fn on_mariadb_they_run_on_their_connection() {
        let Some(my) = support::mariadb("f109db") else {
            eprintln!("skipped: MariaDB is not installed");
            return;
        };
        let url = my.url("f109db");
        on_a_server("my", &url);
    }
}
