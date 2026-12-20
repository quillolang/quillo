//! FEEDBACK43 (Q-494 to Q-496): what the release's coverage run found no test for. The drivers'
//! interface used as a caller of any driver would, a service's settings after a reload, a migration
//! that fails as it is committed or written down, and databases declared where they cannot be
//! (FEEDBACK43.md; branch release-097).

#![cfg_attr(not(all(feature = "postgres", feature = "mysql")), allow(dead_code, unused_imports))]

mod support;

use quillo::check::{check_source, Severity};
use quillo::driver::{Conn, Pool};
use quillo::server::{HttpRequest, HttpResponse};
use quillo::value::Value;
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

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = support::temp_dir(&format!("f43rest-{}", name));
    for (f, text) in files {
        std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
        std::fs::write(d.join(f), text).unwrap();
    }
    d
}

fn load(d: &Path) -> Result<Interp, String> {
    let mut it = Interp::new(d);
    it.load_file(&d.join("main.qwe")).map_err(|e| e.to_string())?;
    Ok(it)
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

// ---- Q-495: the interface each driver answers ---------------------------------------------------

/// What every server's driver does, asked through the two traits alone, as code for any database would.
/// `forms`: whether its own values differ from every database's, so that `raw` is a thing to keep.
fn keeps_the_contract<P: Pool>(url: &str, forms: bool) {
    let pool = P::open_as(url, false).unwrap();
    assert!(!pool.is_raw(), "one form for every database, until asked otherwise");
    let mut c = pool.checkout().unwrap();
    c.batch("create table made (id int primary key, word varchar(20))").unwrap();
    let wrote = Conn::exec(&mut c, "insert into made values (?, ?), (?, ?), (?, ?)", &[Value::Int(1), Value::str("un"), Value::Int(2), Value::str("été"), Value::Int(3), Value::Nil]).unwrap();
    assert!(wrote.repr().contains("changes: 3"), "{}", wrote.repr());
    let read = |c: &mut P::Conn, params: &[Value], limit| Conn::query(c, "select word from made where id > ? order by id", params, limit).map(|r| r.iter().map(Value::repr).collect::<Vec<_>>());
    assert_eq!(read(&mut c, &[Value::Int(0)], None).unwrap(), ["{ word: \"un\" }", "{ word: \"été\" }", "{ word: null }"]);
    assert_eq!(read(&mut c, &[Value::Int(0)], Some(1)).unwrap(), ["{ word: \"un\" }"]);
    assert_eq!(read(&mut c, &[Value::Int(3)], None).unwrap(), [] as [&str; 0]);
    // A failure of the statement's own is not another transaction's doing, watched for or not.
    for on in [true, false] {
        c.watch_conflicts(on);
        assert!(!c.conflicted());
        assert!(Conn::exec(&mut c, "insert into made values (?, ?)", &[Value::Int(1), Value::Nil]).is_err());
        assert!(!c.conflicted());
    }
    // And the connection goes on after it.
    assert_eq!(read(&mut c, &[Value::Int(2)], None).unwrap(), ["{ word: null }"]);
    assert!(c.reset());
    pool.give_back(c);
    pool.keep_raw();
    assert_eq!(pool.is_raw(), forms);
    assert!(P::open_as(&url.replace("127.0.0.1", "127.0.0.1:1/no#"), false).is_err());
}

#[cfg(feature = "postgres")]
#[test]
fn postgresqls_driver_keeps_the_contract() {
    let Some(pg) = support::postgres("f43rest") else { return };
    keeps_the_contract::<quillo::pg::Pool>(&pg.database("contract"), false);
}

#[cfg(feature = "mysql")]
#[test]
fn mariadbs_driver_keeps_the_contract() {
    let Some(my) = support::mariadb("f43rest") else { return };
    keeps_the_contract::<quillo::my::Pool>(&my.url("contract"), true);
}

// ---- Q-495: a migration that fails after its statements ran ---------------------------------------

/// Each database's words for a file whose statements all ran, and that could not be kept: its
/// `commit` is refused, or the table its name is written in is gone. Nothing of it counts as applied.
fn fails_late(name: &str, url: &str, files: &[(&str, &str, &[&str])]) {
    for (file, sql, says) in files {
        let d = folder(&format!("{}-{}", name, file), &[("main.qwe", &format!("db.open(\"{}\")\ndb.migrate()\n", url)), (&format!("migrations/{}.sql", file), sql)]);
        let e = load(&d).err().unwrap_or_else(|| panic!("{}: {} was applied", name, file));
        for s in *says {
            assert!(e.contains(s), "{}: {}: no {:?} in {}", name, file, s, e);
        }
        // Said again as it is: not taken for applied.
        assert!(load(&d).is_err(), "{}: {}: applied the second time", name, file);
    }
}

#[cfg(feature = "postgres")]
#[test]
fn a_migration_postgresql_cannot_keep_is_said() {
    let Some(pg) = support::postgres("f43late") else { return };
    let url = pg.database("late");
    fails_late(
        "pg",
        &url,
        &[
            ("1_commit", "create table a (id int unique deferrable initially deferred);\ninsert into a values (1);\ninsert into a values (1);\n", &["1_commit.sql: ", "duplicate key", "(the file was rolled back)"]),
            ("2_gone", "create table b (id int);\ndrop table _quillo_migrations;\n", &["2_gone.sql", "_quillo_migrations", "does not exist", "the file was rolled back"]),
        ],
    );
    // Rolled back whole: neither table is there, and a file after them is applied.
    let d = folder("pg-after", &[("main.qwe", &format!("db.open(\"{}\")\nprint(db.migrate())\nroute GET / = str(db.one(\"select (to_regclass('a') is null and to_regclass('b') is null) as gone\").gone)\n", url)), ("migrations/3.sql", "create table c (id int);")]);
    assert_eq!(get(&mut load(&d).unwrap(), "/"), "true");
}

#[cfg(feature = "mysql")]
#[test]
fn a_migration_mariadb_cannot_write_down_is_said() {
    let Some(my) = support::mariadb("f43late") else { return };
    let url = my.url("late");
    fails_late("my", &url, &[("1_gone", "create table if not exists b (id int);\ndrop table _quillo_migrations;\n", &["1_gone.sql: ", "_quillo_migrations", "doesn't exist"])]);
}

// ---- Q-494: a service's settings after a reload ---------------------------------------------------

/// A service in the program's process reads its own `.env`, and under it the program's, as both are
/// after a reload that the program's made; what the environment sets still wins.
#[test]
fn a_service_reads_the_settings_a_reload_read() {
    let d = folder(
        "service",
        &[
            ("main.qwe", "service kit = \"kit/kit.qwe\"\nroute GET / = kit.seen()\nroute GET /own = `${env(\"SHARED\")} ${env(\"BOTH\")}`\n"),
            ("kit/kit.qwe", "server fn seen() = `${env(\"SHARED\")} ${env(\"BOTH\")} ${env(\"OUTSIDE\")} ${env(\"ADDED\", \"none\")}`\n"),
            (".env", "SHARED=one\nBOTH=app\nOUTSIDE=file\n"),
            ("kit/.env", "BOTH=kit\n"),
        ],
    );
    let log = d.join("server.log");
    let child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "main.qwe", "--port", "0", "--reload"])
        .current_dir(&d)
        .env("OUTSIDE", "environment")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut g = support::Guard::new(child);
    let port = support::port_in_log(&mut g.0, &log, Duration::from_secs(120));
    let ask = |path: &str| support::send(port, "GET", path, &[], "").body;
    assert_eq!(ask("/"), "one kit environment none");
    std::fs::write(d.join(".env"), "SHARED=two\nBOTH=app2\nOUTSIDE=file2\nADDED=yes\n").unwrap();
    let end = Instant::now() + Duration::from_secs(120);
    while ask("/own") != "two app2" {
        assert!(Instant::now() < end, "{}", std::fs::read_to_string(&log).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(ask("/"), "two kit environment yes");
}

// ---- Q-496: databases declared where they cannot be, and how each is opened ------------------------

/// The call the parser writes for `database name = ...`, written by hand: held to what the
/// declaration is, its name and its place.
#[test]
fn a_declaration_written_as_a_call_is_held_to_the_same() {
    let d = folder("by-hand", &[("main.qwe", "let x = db.connect(\"z.db\", { \"$as\": \"db\" })\n")]);
    let e = load(&d).err().unwrap();
    assert!(e.contains("`db` is always the program's database: declare it as `database main = ...`"), "{}", e);
    let d = folder("by-hand-late", &[("main.qwe", "fn late(n) = db.connect(\"z.db\", { \"$as\": n })\nroute GET / = str(late(\"late\"))\nroute GET /up = \"up\"\n")]);
    let mut it = load(&d).unwrap();
    assert_eq!(send(&mut it, "/").status, 500);
    assert!(!d.join("z.db").exists(), "nothing was opened");
    assert_eq!(get(&mut it, "/up"), "up");
}

/// A function gives each tenant's database; `database` is a word at the start of a statement still.
#[test]
fn a_declared_database_of_a_function() {
    let src = "tenant_from((req) => \"acme\")\ndatabase main = (t) => \"data/\" + t + \".db\"\nlet database = 3\ndatabase\nroute GET /new = { new_tenant(\"acme\", () => db.exec(\"create table t (x int)\")); \"\" }\nroute GET / = `${db.one(\"select count(*) as n from t\").n} ${database}`\n";
    let d = folder("function", &[("main.qwe", src)]);
    let mut it = load(&d).unwrap();
    get(&mut it, "/new");
    assert_eq!(get(&mut it, "/"), "0 3");
    assert!(d.join("data/acme.db").is_file());
}

/// In a transaction of another database, a tenant's `db` is its own, outside that transaction.
#[test]
fn a_tenants_database_in_anothers_transaction() {
    let src = r#"tenant_from((req) => "acme")
database main = "data/{tenant}.db"
database stats = "s.db"
stats.exec("create table if not exists t (x int)")
route GET /new = { new_tenant("acme", () => db.exec("create table t (x int)")); "" }
route GET /undone = {
    stats.transaction(() => {
        stats.exec("insert into t values (1)")
        db.exec("insert into t values (2)")
        err("undo")
    })
    `${stats.one("select count(*) as n from t").n} ${db.one("select count(*) as n from t").n}`
}
"#;
    let d = folder("tx", &[("main.qwe", src)]);
    let mut it = load(&d).unwrap();
    get(&mut it, "/new");
    assert_eq!(get(&mut it, "/undone"), "0 1");
}

/// One open already gives one form of its values, one for each tenant too: the other asked of it is said.
#[test]
fn raw_is_asked_once_of_a_database_for_each_tenant() {
    let src = "let a = db.connect(\"data/{tenant}.db\", { raw: true })\nlet b = db.connect(\"data/{tenant}.db\", { raw: true })\n";
    load(&folder("raw", &[("main.qwe", src)])).map(|_| ()).unwrap();
    let e = load(&folder("raw-two", &[("main.qwe", &format!("{}let c = db.connect(\"data/{{tenant}}.db\", {{ raw: false }})\n", src))])).err().unwrap();
    assert!(e.contains("this database is open already, with `raw: true`: every use of it gives the same forms"), "{}", e);
}

/// `db.open` of one database for each tenant is one in memory under `quillo test`, whatever its options.
#[test]
fn a_tenants_database_in_a_test_is_in_memory() {
    let test = "test fn opens() {\n    db.open(\"data/{tenant}.db\")\n    db.exec(\"create table t (x int)\")\n    assert(db.one(\"select count(*) as n from t\").n == 0)\n}\n";
    let d = folder("test", &[("main.qwe", "route GET / = \"up\"\n"), ("tests/a.qwe", test)]);
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).arg("test").current_dir(&d).env_remove("QUILLO_DB").output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.contains("1 passed; 0 failed"), "{}", said);
    assert!(!d.join("data").exists());
}

/// A kit's `database main` is the program's `db` only where it was confirmed to be; the kit's only
/// database is not `db` for being the only one, and that is said by its name.
#[test]
fn a_kits_database_is_db_only_where_it_is_confirmed() {
    for (name, says) in [("main", "database main sets every file's database, and is not confirmed for kit/kit.qwe"), ("audit", "`db` is none of the databases this program declares (`audit`)")] {
        let kit = format!("database {} = \"data/a.db\"\nview Badge() = <b>x</b>\nfn read() = str({}.one(\"select 1 as n\").n)\n", name, name);
        let d = folder(&format!("kit-{}", name), &[("main.qwe", "import \"kit/kit.qwe\" use Badge, read\nprint(\"kit \" + read())\nlet r = db.query(\"select 1 as n\")\nprint(is_err(r) ? r.error : \"main \" + str(r[0].n))\n"), ("kit/kit.qwe", &kit), ("data/.keep", "")]);
        let quillo = |args: &[&str]| {
            let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(args).current_dir(&d).env_remove("QUILLO_DB").output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
        };
        let said = quillo(&["confirm", "main.qwe", "--yes"]);
        let file = std::fs::read_to_string(d.join("quillo.confirmed")).unwrap_or_else(|_| panic!("{}", said));
        if name == "main" {
            assert!(file.contains("db.open"), "{}", file);
            let out = quillo(&["run", "main.qwe"]);
            assert!(out.contains("kit 1\n") && out.contains("main 1\n"), "{}", out);
        }
        // Not confirmed to set it.
        let held: String = file.lines().map(|l| if l.contains("db.open") { l.replace("\"db.open\", ", "").replace(", \"db.open\"", "").replace("\"db.open\"", "") } else { l.to_string() } + "\n").collect();
        std::fs::write(d.join("quillo.confirmed"), held).unwrap();
        let out = quillo(&["run", "main.qwe", "--no-check"]);
        assert!(out.contains(says) && !out.contains("main 1\n"), "{}: {}\n{}", name, out, file);
    }
}

/// A source with no file of its own (a program in a test, or embedded) is said by its line.
#[test]
fn a_database_declared_twice_is_said_by_its_place() {
    let d = folder("twice", &[]);
    let mut it = Interp::new(&d);
    let e = it.load_source("database stats = \"s.db\"\nlet other = db.connect(\"t.db\", { \"$as\": \"stats\" })\n", "app.qwe").err().unwrap().to_string();
    assert!(e.contains("`database stats` is declared twice: ") && e.contains("1 has it too"), "{}", e);
}

// ---- Q-496: the check, through functions and components ---------------------------------------------

/// A connection held by another name, a table's call and `db.switch` given its name through `|`.
#[test]
fn the_check_follows_a_connection_and_a_table_into_what_a_page_shows() {
    let d = diags("server fn load_it() {\n    let c = db.connect(\"b.db\")?\n    c.one(\"select 1 as n\").n\n}\ncomponent Shows() {\n    state v = load_it()\n    <p>{v}</p>\n}\nroute GET / with time = <html><body><Shows/></body></html>\n");
    assert!(d.iter().any(|m| m.contains("`load_it` needs the db effect (it calls `db.connect`), but `route GET /` is declared `with time`")), "{:?}", d);
    const NOTES: &str = "type Note = { id: int, text: str }\ntable notes: Note { read: all }\n";
    let d = diags(&format!("{}server fn how_many() = notes.count()\ncomponent Shows() {{\n    state v = how_many()\n    <p>{{v}}</p>\n}}\nroute GET / with time = <html><body><Shows/></body></html>\n", NOTES));
    assert!(d.iter().any(|m| m.contains("`how_many` needs the db effect (it calls `notes.count`), but `route GET /` is declared `with time`")), "{:?}", d);
    let d = diags(&format!("{}component Shows() {{\n    <p>{{notes.count()}}</p>\n}}\nroute GET / with time = <html><body><Shows/></body></html>\n", NOTES));
    // An error since FEEDBACK135.md, Q-2216 (branch feedback135): the page is a 500 each time.
    assert!(d.iter().any(|m| m.starts_with("6 `notes.count` needs the db effect, but ") && m.contains("`route GET /` is declared `with time`: <Shows> calls it as it renders (line 4)")), "{:?}", d);
    // A connection of a function's own, in the lambda it calls.
    let d = diags("fn outer() with http {\n    let c = db.connect(\"b.db\")?\n    let f = () => c.query(\"select 1 as x\")\n    f()\n}\n");
    assert!(d.iter().any(|m| m.contains("`f` may use the db effect, but `outer` is declared `with http`")), "{:?}", d);
    assert_eq!(diags("database main = \"m.db\"\ndatabase stats = \"s.db\"\nfn a() = \"stats\" | db.switch(\"x.db\")\nfn b(n) = db.switch(n, \"x.db\")\n"), [] as [&str; 0]);
}
