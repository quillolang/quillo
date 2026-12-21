//! FEEDBACK43.md, Q-496: databases declared by name (`database analytics = env("ANALYTICS_URL")`), which of
//! them is `db`, and the topics of their tables; and Q-2210, `db.system` called twice.

mod support;

use quillo::check::{check_source, Severity};
use quillo::server::{HttpRequest, HttpResponse};
use quillo::Interp;
use std::path::{Path, PathBuf};
use std::process::Command;

fn diags(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new("."))
        .diagnostics
        .iter()
        .map(|d| format!("{}{} {}", d.line, if d.severity == Severity::Warning { " warning:" } else { "" }, d.message))
        .collect()
}

fn send(it: &mut Interp, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> HttpResponse {
    let mut hs: Vec<(String, String)> = vec![("Host".into(), "localhost".into())];
    hs.extend(headers.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    it.handle(&HttpRequest { method: method.into(), url: url.into(), headers: hs, body: body.as_bytes().to_vec(), remote: "127.0.0.1".into() })
}

fn get(it: &mut Interp, url: &str) -> String {
    String::from_utf8_lossy(&send(it, "GET", url, &[], "").body).into_owned()
}

/// A program of one file, or of `(name, text)` files, loaded; its folder.
fn load(name: &str, files: &[(&str, &str)]) -> (PathBuf, Result<Interp, String>) {
    let d = support::temp_dir(&format!("f43db-{}", name));
    for (f, text) in files {
        std::fs::write(d.join(f), text).unwrap();
    }
    let mut it = Interp::new(&d);
    let r = it.load_file(&d.join("main.qwe")).map(|_| ()).map_err(|e| e.msg.clone());
    (d, r.map(|_| it))
}

fn started(name: &str, src: &str) -> (PathBuf, Interp) {
    let (d, it) = load(name, &[("main.qwe", src)]);
    (d, it.unwrap_or_else(|e| panic!("{}", e)))
}

fn refused(name: &str, files: &[(&str, &str)]) -> String {
    match load(name, files).1 {
        Ok(_) => panic!("{}: it started", name),
        Err(e) => e,
    }
}

/// The topics a live call of `f` follows, and the place in the feed it was answered at.
fn topics(it: &mut Interp, f: &str) -> (Vec<String>, u64) {
    let r = send(it, "POST", &format!("/_quillo/rpc/{}", f), &[("X-Quillo-Live", "1"), ("Content-Type", "application/json")], "[]");
    let j: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    let mut t: Vec<String> = j["topics"].as_array().unwrap_or_else(|| panic!("{}", j)).iter().map(|t| t.as_str().unwrap().split('~').next().unwrap().to_string()).collect();
    t.sort();
    (t, j["seq"].as_u64().unwrap())
}

// ---- which one is `db` ----------------------------------------------------------------------------

#[test]
fn the_one_named_main_is_db_wherever_it_is_written() {
    for (k, order) in [("first", ["database main = \"m.db\"", "database stats = \"s.db\""]), ("last", ["database stats = \"s.db\"", "database main = \"m.db\""])] {
        let (d, mut it) = started(
            k,
            &format!(
                "{}\n{}\ndb.exec(\"create table t (x text)\")\nmain.exec(\"insert into t values ('in main')\")\nstats.exec(\"create table t (x text)\")\nstats.exec(\"insert into t values ('in stats')\")\nroute GET / = `${{db.one(\"select x from t\").x}}, ${{main.one(\"select x from t\").x}}, ${{stats.one(\"select x from t\").x}}`\n",
                order[0], order[1]
            ),
        );
        assert_eq!(get(&mut it, "/"), "in main, in main, in stats", "{}", k);
        assert!(d.join("m.db").is_file() && d.join("s.db").is_file());
    }
}

#[test]
fn the_only_one_is_db_by_any_name() {
    let (_d, mut it) = started(
        "only",
        "database shop = \"shop.db\"\ndb.exec(\"create table t (x text)\")\nshop.exec(\"insert into t values ('one')\")\nroute GET / = db.one(\"select x from t\").x\n",
    );
    assert_eq!(get(&mut it, "/"), "one");
}

/// `db` and the name it is declared with are one connection: one transaction, whichever is written,
/// and a rollback takes back both's writes.
#[test]
fn db_and_its_name_share_a_transaction() {
    let (_d, mut it) = started(
        "tx",
        r#"database main = "m.db"
database other = "o.db"
db.exec("create table t (x text)")
other.exec("create table t (x text)")
route GET /n = `${db.one("select count(*) as n from t").n} ${other.one("select count(*) as n from t").n}`
route GET /fail = {
    let r = db.transaction(() => {
        main.exec("insert into t values ('a')")
        db.exec("insert into t values ('b')")
        err("no")
    })
    `${is_err(r)}`
}
route GET /keep = {
    let r = main.transaction(() => {
        db.exec("insert into t values ('a')")
        main.transaction(() => main.exec("insert into t values ('b')"))
        main.one("select count(*) as n from t").n
    })
    `${r}`
}
"#,
    );
    assert_eq!(get(&mut it, "/fail"), "true");
    assert_eq!(get(&mut it, "/n"), "0 0");
    assert_eq!(get(&mut it, "/keep"), "2");
    assert_eq!(get(&mut it, "/n"), "2 0");
}

/// Several, none `main`: `db` is an error that names them, where it was an empty database in memory
/// that took the writes and lost them. The named ones work.
#[test]
fn with_several_and_no_main_db_is_an_error_that_names_them() {
    let (_d, mut it) = started(
        "several",
        "database a = \"a.db\"\ndatabase b = \"b.db\"\ndatabase c = \"c.db\"\nroute GET / = `${error_message(db.exec(\"create table t (x text)\"))}`\nroute GET /b = `${b.one(\"select 1 as x\").x}`\nfn error_message(e) = if is_err(e) { e.error } else { \"ran\" }\n",
    );
    let said = get(&mut it, "/");
    assert!(said.contains("`db` is none of the databases this program declares (`a`, `b` and `c`)") && said.contains("database main = ..."), "{}", said);
    assert_eq!(get(&mut it, "/b"), "1");
}

/// Work done on `db` while one database was declared is that one's; one declared after would move
/// `db`, so the program is refused, not half of its tables put in each.
#[test]
fn a_database_declared_after_db_was_used_is_refused() {
    let src = "database a = \"a.db\"\ndb.exec(\"create table t (x text)\")\ndatabase main = \"m.db\"\n";
    let e = refused("late", &[("main.qwe", src)]);
    assert!(e.contains("`database main` comes after `db` was used, when `a` was the only database declared"), "{}", e);
    // Used by its own name alone, nothing moved.
    let (_d, mut it) = started("late-ok", "database a = \"a.db\"\na.exec(\"create table t (x text)\")\ndatabase main = \"m.db\"\nroute GET / = `${is_err(db.query(\"select x from t\"))}`\n");
    assert_eq!(get(&mut it, "/"), "true", "`db` is main, which has no table t");
    // After `main`, any number, at any place.
    started("late-main", "database main = \"m.db\"\ndb.exec(\"create table t (x text)\")\ndatabase b = \"b.db\"\n");
}

#[test]
fn db_open_still_sets_db() {
    // A database opened by `db.open` is `db`; a declared one beside it is its own.
    let (_d, mut it) = started(
        "open-first",
        "db.open(\"o.db\")\ndatabase stats = \"s.db\"\ndb.exec(\"create table t (x text)\")\nroute GET / = `${is_err(db.query(\"select x from t\"))} ${is_err(stats.query(\"select x from t\"))}`\n",
    );
    assert_eq!(get(&mut it, "/"), "false true");
    let (_d, mut it) = started(
        "open-after",
        "database stats = \"s.db\"\ndb.open(\"o.db\")\ndb.exec(\"create table t (x text)\")\nroute GET / = `${is_err(db.query(\"select x from t\"))} ${is_err(stats.query(\"select x from t\"))}`\n",
    );
    assert_eq!(get(&mut it, "/"), "false true");
    // `main` is `db`, at whatever `db.open` set it to.
    let (_d, mut it) = started(
        "open-main",
        "database main = \"m.db\"\nroute GET /go = { db.open(\"o.db\"); db.exec(\"create table t (x text)\"); \"\" }\nroute GET / = `${is_err(db.query(\"select x from t\"))} ${is_err(main.query(\"select x from t\"))}`\n",
    );
    assert_eq!(get(&mut it, "/"), "true true");
    get(&mut it, "/go");
    assert_eq!(get(&mut it, "/"), "false false");
}

fn run(d: &Path, env: &[(&str, &str)]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe"]).current_dir(d).env_remove("QUILLO_DB").envs(env.iter().copied()).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// `$QUILLO_DB` says which database `db` is, as before: only `main` is asked first.
#[test]
fn quillo_db_is_db_unless_one_is_main() {
    let d = support::temp_dir("f43db-env");
    let src = "let r = db.exec(\"create table t (x text)\")\nprint(is_err(r), is_err(stats.query(\"select x from t\")))\n";
    std::fs::write(d.join("main.qwe"), format!("database stats = \"s.db\"\n{}", src)).unwrap();
    let (code, out) = run(&d, &[("QUILLO_DB", "env.db")]);
    assert!(code == Some(0) && out.contains("false true"), "{}", out);
    assert!(d.join("env.db").is_file());
    let (code, out) = run(&d, &[]);
    assert!(code == Some(0) && out.contains("false false"), "the only one is `db` with no $QUILLO_DB: {}", out);
    std::fs::write(d.join("main.qwe"), format!("database stats = \"s2.db\"\ndatabase main = env(\"HERE\")\n{}", src)).unwrap();
    let (code, out) = run(&d, &[("QUILLO_DB", "env2.db"), ("HERE", "here.db")]);
    assert!(code == Some(0) && out.contains("false true"), "{}", out);
    assert!(d.join("here.db").is_file() && !d.join("env2.db").exists());
}

// ---- the start -------------------------------------------------------------------------------------

#[test]
fn one_that_cannot_be_opened_stops_the_start() {
    let e = refused("cannot", &[("main.qwe", "database stats = \"no/such/folder/\\u{0}s.db\"\nroute GET / = \"up\"\n")]);
    assert!(e.contains("database stats") && e.contains("so the program does not start"), "{}", e);
    // The variable not set: said as what it is.
    let e = refused("unset", &[("main.qwe", "database stats = env(\"F43_NO_SUCH_VARIABLE\")\n")]);
    assert_eq!(e, "`database stats` is given null, not a path or a URL: is the environment variable it reads set?");
    let e = refused("int", &[("main.qwe", "database stats = 3\n")]);
    assert!(e.contains("`database stats` expects a path, a URL, or a function giving one for each tenant, got int"), "{}", e);
    let e = refused("option", &[("main.qwe", "database stats = \"s.db\", { replica: [] }\n")]);
    assert!(e.contains("`database stats` has no option `replica` (replicas, raw, passphrase)"), "{}", e);
    let e = refused("replicas", &[("main.qwe", "database stats = \"s.db\", { replicas: [\"r.db\"] }\n")]);
    assert!(e.contains("replicas are of a PostgreSQL or MySQL database, not SQLite"), "{}", e);
}

/// No password in what the failed start says.
#[test]
fn a_server_that_is_not_there_is_said_without_its_password() {
    let port = support::free_port();
    let e = refused("server", &[("main.qwe", &format!("database stats = \"postgres://app:hunter2secret@127.0.0.1:{}/stats\"\n", port))]);
    assert!(e.contains("database stats") && e.contains("so the program does not start") && !e.contains("hunter2secret"), "{}", e);
}

#[test]
fn a_name_is_one_database_in_the_whole_program() {
    let e = refused("twice", &[("main.qwe", "import \"b.qwe\" use stats_b\ndatabase stats = \"s.db\"\n"), ("b.qwe", "database stats = \"t.db\"\nfn stats_b() = stats.query(\"select 1\")\n")]);
    assert!(e.contains("declared twice") && e.contains("b.qwe:1") || e.contains("stats"), "{}", e);
}

#[test]
fn a_file_takes_a_database_from_another_by_its_name() {
    let (_d, it) = load(
        "import",
        &[
            ("main.qwe", "import \"data.qwe\" use stats\nstats.exec(\"create table t (x text)\")\nstats.exec(\"insert into t values ('taken')\")\nroute GET / = stats.one(\"select x from t\").x\n"),
            ("data.qwe", "database main = \"m.db\"\ndatabase stats = \"s.db\"\nprivate database hidden = \"h.db\"\n"),
        ],
    );
    let mut it = it.unwrap();
    assert_eq!(get(&mut it, "/"), "taken");
    let e = refused("private", &[("main.qwe", "import \"data.qwe\" use hidden\n"), ("data.qwe", "private database hidden = \"h.db\"\n")]);
    assert!(e.contains("hidden") && e.contains("private"), "{}", e);
}

#[test]
fn one_for_each_tenant() {
    let (d, mut it) = started(
        "tenants",
        "tenant_from((req) => req.headers[\"x-tenant\"])\ndatabase main = \"data/{tenant}.db\"\ndatabase shared = \"shared.db\"\nshared.exec(\"create table t (x text)\")\nnew_tenant(\"acme\", () => db.exec(\"create table t (x text)\"))\nroute GET / = { main.exec(\"insert into t values ('x')\"); `${db.one(\"select count(*) as n from t\").n} ${shared.one(\"select count(*) as n from t\").n}` }\n",
    );
    let r = send(&mut it, "GET", "/", &[("x-tenant", "acme")], "");
    assert_eq!(String::from_utf8_lossy(&r.body), "1 0");
    assert!(d.join("data/acme.db").is_file());
}

// ---- what is written -------------------------------------------------------------------------------

#[test]
fn database_is_still_a_name() {
    let (_d, mut it) = started(
        "name",
        "let database = \"x\"\nfn f(database) = database\nlet m = { database: 1 }\nstate = 3\nlet state = 4\nroute GET / = `${database} ${f(2)} ${m.database}`\n".replace("state = 3\nlet state = 4\n", "").as_str(),
    );
    assert_eq!(get(&mut it, "/"), "x 2 1");
    let (_d, mut it) = started("name-set", "let database = 1\ndatabase = 2\nlet a =\n    database\nroute GET / = `${database} ${a}`\n");
    assert_eq!(get(&mut it, "/"), "2 2");
}

#[test]
fn what_is_not_a_declaration_is_said() {
    for (src, said) in [
        ("fn f() {\n    database x = \"x.db\"\n}\n", "2: `database x` is written at the top level of a file: a database opened as the program runs is `db.connect(...)`"),
        ("database db = \"x.db\"\n", "1: `db` is always the program's database: declare it as `database main = ...`"),
        ("database x = \"x.db\", [1]\n", "1: `database x`'s options are written as a map: `database x = url, { replicas: [...] }`"),
        ("let o = {}\ndatabase x = \"x.db\", o\n", "2: `database x`'s options are written as a map: `database x = url, { replicas: [...] }`"),
        ("database x = \"x.db\", { \"$as\": \"y\" }\n", "1: `database x`'s options are written as a map: `database x = url, { replicas: [...] }`"),
    ] {
        let e = quillo::parser::Parser::new(src).parse_program().map(|_| ()).unwrap_err();
        assert_eq!(format!("{}: {}", e.line, e.msg), said);
    }
}

#[test]
fn the_check_reads_a_declared_database() {
    // No warning that it may be an error: one that cannot be opened stops the start.
    assert_eq!(diags("database a = \"a.db\"\na.exec(\"create table t (x int)\")\nfn f() with db = a.query(\"select x from t\")\nroute GET / = f()\n"), [""; 0]);
    assert_eq!(
        diags("database a = \"a.db\"\nfn f() with http = a.query(\"select 1\")\nroute GET / = f()\n"),
        ["2 `a.query` needs the db effect, but `f` is declared `with http`"]
    );
    // Built SQL is said as on `db`.
    let d = diags("database a = \"a.db\"\nroute GET /t ? { q } = a.query(`select * from t where x = '${q}'`)\n");
    assert!(d.len() == 1 && d[0].contains("a.query"), "{:?}", d);
    let two = "database a = \"a.db\"\ndatabase b = \"b.db\"\nroute GET / = db.query(\"select 1 as x\")\n";
    let d = diags(two);
    assert!(d.len() == 1 && d[0].starts_with("3 warning: `db.query` is asked of the program's `db`, and none of the databases it declares (`a`, `b`) is `main`"), "{:?}", d);
    assert_eq!(diags(&two.replace("database b", "database main")), [""; 0]);
    assert_eq!(diags(&two.replace("database b = \"b.db\"\n", "\n")), [""; 0], "the only one is `db`");
    assert_eq!(diags(&two.replace("route", "db.open(\"c.db\")\nroute")), [""; 0]);
}

#[test]
fn a_component_cannot_hold_one() {
    let d = diags("database stats = \"s.db\"\ncomponent C() {\n    <p>{stats.one(\"select 1 as x\").x}</p>\n}\nroute GET / = <C/>\n");
    assert!(d.iter().any(|m| m.contains("stats")), "{:?}", d);
    assert!(!d.iter().any(|m| m.contains("$as")), "{:?}", d);
    let d = diags("database stats = \"s.db\"\ncomponent C() {\n    <p>{stats}</p>\n}\nroute GET / = <C/>\n");
    assert!(d.iter().any(|m| m.contains("`stats` is a database, declared on the server")), "{:?}", d);
}

// ---- topics ----------------------------------------------------------------------------------------

const PAGES: &str = r#"server fn of_db() = db.query("select x from t")
server fn of_stats() = stats.query("select x from t")
route GET /write_db = { db.exec("insert into t values ('a')"); "" }
route GET /write_main = { main.exec("insert into t values ('a')"); "" }
route GET /write_stats = { stats.exec("insert into t values ('a')"); "" }
route GET /write_connected = { db.connect("./s.db").exec("insert into t values ('a')"); "" }
"#;

/// The topics are of the name, not of the address: `db:` for the one that is `db`, by either name, and
/// `db@stats:` for another, the same wherever it is.
#[test]
fn topics_have_the_databases_name() {
    for file in ["s.db", "elsewhere.db"] {
        let src = format!("database main = \"m.db\"\ndatabase stats = \"{}\"\ndb.exec(\"create table t (x text)\")\nstats.exec(\"create table t (x text)\")\n{}", file, PAGES);
        let (_d, mut it) = started("topics", &src);
        let (t, seq) = topics(&mut it, "of_stats");
        assert!(t.iter().any(|t| t == "db@stats:t"), "{:?}", t);
        let (t, _) = topics(&mut it, "of_db");
        assert!(t.iter().any(|t| t == "db:t") && !t.iter().any(|t| t.starts_with("db@")), "{:?}", t);
        let quiet = |it: &Interp, topic: &str, seq: u64| it.shared.unchanged_since(&[topic.to_string()], seq);
        get(&mut it, "/write_stats");
        assert!(!quiet(&it, "db@stats:t", seq) && quiet(&it, "db:t", seq));
        let seq = it.shared.live_seq();
        get(&mut it, "/write_main");
        assert!(!quiet(&it, "db:t", seq) && quiet(&it, "db@stats:t", seq) && quiet(&it, "db@main:t", seq));
        let seq = it.shared.live_seq();
        get(&mut it, "/write_db");
        assert!(!quiet(&it, "db:t", seq) && quiet(&it, "db@main:t", seq));
        // `db.connect` of the same file is that database, with its topics.
        if file == "s.db" {
            let seq = it.shared.live_seq();
            get(&mut it, "/write_connected");
            assert!(!quiet(&it, "db@stats:t", seq));
        }
    }
}

#[test]
fn on_postgresql_too() {
    let Some(pg) = support::postgres("f43db") else { return };
    let (main, stats) = (pg.database("f43main"), pg.database("f43stats"));
    let src = format!("database stats = \"{}\", {{ replicas: [\"{}\"] }}\ndatabase main = \"{}\"\ndb.exec(\"create table t (x text)\")\nstats.exec(\"create table t (x text)\")\n{}route GET /n = `${{db.one(\"select count(*) as n from t\").n}} ${{stats.one(\"select count(*) as n from t\").n}}`\nroute GET /tx = {{ db.transaction(() => {{ main.exec(\"insert into t values ('z')\"); err(\"no\") }}); \"\" }}\n", stats, stats, main, PAGES);
    let (_d, mut it) = started("pg", &src);
    get(&mut it, "/write_db");
    get(&mut it, "/write_main");
    get(&mut it, "/write_stats");
    assert_eq!(get(&mut it, "/n"), "2 1");
    get(&mut it, "/tx");
    assert_eq!(get(&mut it, "/n"), "2 1", "`main` inside `db.transaction` is in it");
    assert!(topics(&mut it, "of_stats").0.contains(&"db@stats:t".to_string()));
}

#[test]
fn on_mariadb_too() {
    let Some(my) = support::mariadb("f43db") else { return };
    let src = format!("database stats = \"{}\"\ndatabase main = \"m.db\"\ndb.exec(\"create table t (x text)\")\nstats.exec(\"create table t (x text)\")\n{}route GET /n = `${{db.one(\"select count(*) as n from t\").n}} ${{stats.one(\"select count(*) as n from t\").n}} ${{stats.sql_name(\"a\")}} ${{main.sql_name(\"a\")}}`\n", my.url("f43stats"), PAGES);
    let (_d, mut it) = started("my", &src);
    get(&mut it, "/write_stats");
    assert_eq!(get(&mut it, "/n"), "0 1 `a` &quot;a&quot;".replace("&quot;", "\"").as_str());
}

// ---- quillo.confirmed ------------------------------------------------------------------------------

/// `quillo confirm` lists a declared database as it lists `db.connect`'s, and `main`'s as what sets
/// `db` for every file.
#[test]
fn quillo_confirm_lists_them() {
    let d = support::temp_dir("f43db-confirm");
    std::fs::create_dir_all(d.join("kit")).unwrap();
    std::fs::write(d.join("main.qwe"), "import \"kit/kit.qwe\" use Badge\nroute GET / = <Badge/>\n").unwrap();
    let list = |kit: &str| {
        std::fs::write(d.join("kit/kit.qwe"), format!("{}\nview Badge() = <b>x</b>\n", kit)).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["confirm", "main.qwe", "--yes"]).current_dir(&d).output().unwrap();
        let file = std::fs::read_to_string(d.join("quillo.confirmed")).unwrap_or_default();
        let _ = std::fs::remove_file(d.join("quillo.confirmed"));
        format!("{}{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr), file)
    };
    let (by_call, declared) = (list("let audit = db.connect(\"data/audit.db\")"), list("database audit = \"data/audit.db\""));
    assert!(declared.contains("data/audit.db") && !declared.contains("$as"), "{}", declared);
    let lines = |s: &str| s.lines().filter(|l| l.contains("data/audit.db")).map(str::to_string).collect::<Vec<_>>();
    assert_eq!(lines(&by_call), lines(&declared));
    assert!(!declared.contains("db.open"), "{}", declared);
    let main = list("database main = \"data/audit.db\"");
    assert!(main.contains("db.open"), "{}", main);
}

// ---- Q-2210 ----------------------------------------------------------------------------------------

/// `db.system` again took its connection out of the list and put the new one at the end: every
/// connection made after the first was asked of the next one's database, in silence.
#[test]
fn connections_stay_theirs_after_db_system_is_called_again() {
    let (_d, mut it) = started(
        "system",
        r#"db.system("s1.db")
let a = db.connect("a.db")
let b = db.connect("b.db")
let keep = a.one
for c in [a, b] { c.exec("create table t (x text)") }
a.exec("insert into t values ('a')")
b.exec("insert into t values ('b')")
route GET / = `${a.one("select x from t").x} ${b.one("select x from t").x} ${keep("select x from t").x}`
route GET /again = { db.system("s2.db"); "" }
"#,
    );
    assert_eq!(get(&mut it, "/"), "a b a");
    get(&mut it, "/again");
    assert_eq!(get(&mut it, "/"), "a b a");
    get(&mut it, "/again");
    assert_eq!(get(&mut it, "/"), "a b a");
}

// ---- `with db.analytics` ---------------------------------------------------------------------------

const TWO: &str = "database main = \"m.db\"\ndatabase stats = \"s.db\"\nlet other = db.connect(\"o.db\")?\n";

/// The check: each way to reach a database, against each `with` (`db`: all; `db.main`: `db` and `main`;
/// `db.stats`: that one; another effect: none).
#[test]
fn a_with_names_one_database_in_the_check() {
    let calls = [("db.query(\"select 1\")", "main"), ("main.query(\"select 1\")", "main"), ("stats.query(\"select 1\")", "stats"), ("other.query(\"select 1\")", "other")];
    for (with, allows) in [("db", &["main", "stats", "other"][..]), ("db.main", &["main"]), ("db.stats", &["stats"]), ("db.main, db.stats", &["main", "stats"]), ("http", &[])] {
        for (call, of) in calls {
            let d = diags(&format!("{}fn f() with {} = {}\nroute GET / = f()\n", TWO, with, call));
            if allows.contains(&of) {
                assert_eq!(d, [""; 0], "with {}: {}", with, call);
            } else {
                assert!(d.len() == 1 && d[0].starts_with("4 `") && d[0].contains(&format!("but `f` is declared `with {}`", with)), "with {}: {}: {:?}", with, call, d);
            }
        }
    }
    let said = |with: &str, call: &str| diags(&format!("{}fn f() with {} = {}\nroute GET / = f()\n", TWO, with, call)).join("|");
    assert_eq!(said("db.main", "stats.query(\"select 1\")"), "4 `stats.query` needs the db.stats effect, but `f` is declared `with db.main`");
    assert_eq!(said("db.stats", "db.query(\"select 1\")"), "4 `db.query` needs the db.main effect, but `f` is declared `with db.stats`");
    assert_eq!(said("db.stats", "other.query(\"select 1\")"), "4 `other.query` needs the db effect, but `f` is declared `with db.stats`");
    assert_eq!(said("http", "db.query(\"select 1\")"), "4 `db.query` needs the db effect, but `f` is declared `with http`");
}

#[test]
fn a_call_through_a_function_needs_its_database() {
    let d = diags(&format!("{}fn helper() = stats.query(\"select 1\")\nfn f() with db.main = helper()\nfn g() with db.stats = helper()\nfn h() with db = g()\nfn k() with db.main = g()\nroute GET / = [f(), g(), h(), k()]\n", TWO));
    assert_eq!(
        d,
        ["5 warning: `helper` may use the db.stats effect, but `f` is declared `with db.main`", "8 `g` needs the db.stats effect, but `k` is declared `with db.main`"]
    );
    // One opened with `db.connect` is seen through a function too, and a parameter of its name is not it.
    let d = diags("let there = db.connect(\"o.db\")?\nfn helper() = there.query(\"select 1\")\nfn other(there) = there.len\nfn f() with http = helper()\nfn g() with http = other([1])\nroute GET / = [f(), g()]\n");
    assert_eq!(d, ["4 warning: `helper` may use the db effect, but `f` is declared `with http`"]);
    // A route's and a group's.
    let d = diags(&format!("{}route GET / with db.stats = db.query(\"select 1\")\n", TWO));
    assert_eq!(d, ["4 `db.query` needs the db.main effect, but `route GET /` is declared `with db.stats`"]);
}

#[test]
fn a_database_the_program_does_not_declare_is_said() {
    let d = diags(&format!("{}fn f() with db.stat = 1\nroute GET / = f()\n", TWO));
    assert_eq!(d, ["4 `with db.stat`: the program declares no database `stat` (did you mean `db.stats`?)"]);
    let d = diags(&format!("{}fn f() with db.zebra = 1\nroute GET / = f()\n", TWO));
    assert_eq!(d, ["4 `with db.zebra`: the program declares no database `zebra` (it has `db.main`, `db.stats`)"]);
    let d = diags("fn f() with db.zebra = 1\nroute GET / = f()\n");
    assert!(d.len() == 1 && d[0].starts_with("1 warning: `with db.zebra`: this program declares no database"), "{:?}", d);
    // `db.main` is the program's own, declared or not.
    assert_eq!(diags("fn f() with db.main = db.query(\"select 1\")\nroute GET / = f()\n"), [""; 0]);
    for (src, said) in [("fn f() with db. = 1\n", "followed by the name of a database"), ("fn f() with http.x = 1\n", "expected"), ("fn f() with db.main, = 1\n", "expected an effect")] {
        let e = quillo::parser::Parser::new(src).parse_program().map(|_| ()).unwrap_err();
        assert!(e.msg.contains(said), "{}: {}", src, e.msg);
    }
}

/// The run holds it too, however the connection's function is reached: kept in a variable, given to
/// another function, piped to, or called in one with no `with` of its own.
#[test]
fn a_with_names_one_database_in_the_run() {
    let src = format!(
        r#"{}for c in [main, stats, other] {{ c.exec("create table t (x text)") }}
let kept = stats.one
let own = {{ q: db.one }}
fn call(f) with db.main = f("select count(*) as n from t")
fn through(c) = c.one("select count(*) as n from t")
fn only_main(c) with db.main = through(c)
fn only_stats(c) with db.stats = through(c)
fn all(c) with db = through(c)
fn piped() with db.main = "select count(*) as n from t" | stats.one
fn connects() with db.main = db.connect("o.db")
fn tx() with db.stats = stats.transaction(() => stats.exec("insert into t values ('a')"))
fn tx_other() with db.stats = stats.transaction(() => main.exec("insert into t values ('a')"))
route GET /kept = `${{call(kept)}}`
route GET /own = `${{call(own.q).n}}`
route GET /main/main = `${{only_main(main).n}}`
route GET /main/stats = `${{only_main(stats).n}}`
route GET /main/other = `${{only_main(other).n}}`
route GET /stats/main = `${{only_stats(main).n}}`
route GET /stats/stats = `${{only_stats(stats).n}}`
route GET /stats/other = `${{only_stats(other).n}}`
route GET /all/main = `${{all(main).n}}`
route GET /all/stats = `${{all(stats).n}}`
route GET /all/other = `${{all(other).n}}`
route GET /piped = `${{piped()}}`
route GET /connects = `${{connects()}}`
route GET /tx = `${{tx().changes}}`
route GET /tx_other = `${{tx_other()}}`
route GET /count = `${{all(main).n}} ${{all(stats).n}}`
"#,
        TWO
    );
    let (_d, mut it) = started("with", &src);
    for (path, ok) in [
        ("/kept", false),
        ("/own", true),
        ("/main/main", true),
        ("/main/stats", false),
        ("/main/other", false),
        ("/stats/main", false),
        ("/stats/stats", true),
        ("/stats/other", false),
        ("/all/main", true),
        ("/all/stats", true),
        ("/all/other", true),
        ("/piped", false),
        ("/connects", false),
        ("/tx_other", false),
        ("/tx", true),
    ] {
        let r = send(&mut it, "GET", path, &[], "");
        assert_eq!(r.status, if ok { 200 } else { 500 }, "{}: {}", path, String::from_utf8_lossy(&r.body));
    }
    assert_eq!(get(&mut it, "/count"), "0 1");
}

/// The only database declared is `db`, by its name too.
#[test]
fn the_only_one_is_db_in_a_with() {
    let src = "database shop = \"shop.db\"\nfn a() with db.shop = db.one(\"select 1 as x\").x\nfn b() with db.main = shop.one(\"select 1 as x\").x\nroute GET / = `${a()} ${b()}`\n";
    let (_d, mut it) = started("with-only", src);
    assert_eq!(get(&mut it, "/"), "1 1");
    let d = diags(src);
    assert!(d.iter().all(|m| !m.contains("effect")), "{:?}", d);
}

/// 55 databases, the most there may be, each held apart from the next; one more is refused.
#[test]
fn as_many_databases_as_there_are_bits() {
    let most = quillo::ast::MOST_DATABASES;
    let decl = |n: usize| (0..n).map(|i| format!("database {} = \":memory:\"\n", if i == 0 { "main".to_string() } else { format!("d{}", i) })).collect::<String>();
    let src = format!("{}fn last() with db.d{l} = d{l}.one(\"select 1 as x\").x\nfn near(c) with db.d{l} = c.one(\"select 1 as x\").x\nroute GET /last = `${{last()}}`\nroute GET /near = `${{near(d{})}}`\n", decl(most), most - 2, l = most - 1);
    let (_d, mut it) = started("most", &src);
    assert_eq!(get(&mut it, "/last"), "1");
    assert_eq!(send(&mut it, "GET", "/near", &[], "").status, 500);
    let e = refused("too-many", &[("main.qwe", &decl(most + 1))]);
    assert!(e.contains(&format!("a program declares {} databases at most", most)), "{}", e);
}

#[test]
fn a_mask_keeps_its_parts_apart() {
    use quillo::ast::*;
    assert_eq!(EFFECTS.iter().fold(0, |m, e| m | effect_bit(e)), ALL_EFFECTS);
    let mut seen = DB_MAIN | DB_OTHER;
    for i in 0..MOST_DATABASES {
        let b = database_bit(i);
        assert!(b.count_ones() == 1 && seen & b == 0 && DB_ANY & b != 0, "{}", i);
        seen |= b;
    }
    assert_eq!(seen, DB_ANY);
    assert_eq!(effect_names(DB_ANY), ["db"]);
    assert_eq!(effect_names(database_bit(3) | effect_bit("fs")), ["db", "fs"]);
    // As a catalog keeps them: the bits they were in 0.9.6.
    for (m, packed) in [(0, 0), (ALL_EFFECTS, 255), (effect_bit("db"), 1), (effect_bit("http") | effect_bit("run"), 2 | 128)] {
        assert_eq!((effects_packed(m), effects_unpacked(packed)), (packed, m));
    }
}
