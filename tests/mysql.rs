//! MySQL and MariaDB (src/my.rs), against a server of its own: a fresh
//! data folder in a temporary place, on its own port, stopped at the end.
//! Skipped when no MariaDB or MySQL server is found (set QUILLO_TEST_MYSQL_BIN
//! to the folder holding mariadbd or mysqld, and mariadb-install-db).
#![cfg(feature = "mysql")]

mod support;

use quillo::Interp;
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    dir: PathBuf,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn bin() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = std::env::var("QUILLO_TEST_MYSQL_BIN")
        .map(|d| vec![PathBuf::from(d)])
        .unwrap_or_else(|_| vec!["/opt/homebrew/bin".into(), "/usr/local/bin".into(), "/usr/bin".into(), "/usr/sbin".into()]);
    candidates.into_iter().find(|d| d.join("mariadbd").exists() && d.join("mariadb-install-db").exists())
}

fn server() -> Option<Server> {
    server_with("my", |_| Vec::new())
}

/// A server in a folder named from `name`, started with the options `more`
/// gives from that folder.
fn server_with(name: &str, more: impl FnOnce(&std::path::Path) -> Vec<String>) -> Option<Server> {
    let bin = bin()?;
    let port = low_port();
    let dir = std::env::temp_dir().join(format!("quillo-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Temporary files of its own, the install's and the server's, as tests/support's: a server that
    // starts removes the temporary tables it finds in its folder, and in the system's shared one
    // took those of another test's install, which then failed (`Unknown table 'mysql.tmp_user_sys'`;
    // found in CI with FEEDBACK43.md, Q-494; branch feedback43-drivers).
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).ok()?;
    // One at a time, and what it says when it fails: three tests ran it at once and it failed on CI
    // twice in a day, saying nothing of why (no report: 2026-12-18).
    static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let installed = {
        let _one = INSTALL.lock().unwrap_or_else(|e| e.into_inner());
        Command::new(bin.join("mariadb-install-db"))
            .arg(format!("--datadir={}", dir.join("data").display()))
            .arg(format!("--tmpdir={}", tmp.display()))
            .args(["--auth-root-authentication-method=normal", "--skip-test-db"])
            .output()
            .ok()?
    };
    assert!(
        installed.status.success(),
        "mariadb-install-db failed ({}): {}{}",
        installed.status,
        String::from_utf8_lossy(&installed.stdout),
        String::from_utf8_lossy(&installed.stderr)
    );
    let more = more(&dir);
    let child = Command::new(bin.join("mariadbd"))
        .arg("--no-defaults")
        .arg(format!("--datadir={}", dir.join("data").display()))
        .arg(format!("--port={}", port))
        .arg("--bind-address=127.0.0.1")
        .arg(format!("--socket={}", dir.join("s").display()))
        .arg(format!("--pid-file={}", dir.join("pid").display()))
        .arg(format!("--log-error={}", dir.join("err.log").display()))
        .arg(format!("--tmpdir={}", tmp.display()))
        .arg("--skip-grant-tables")
        .args(more)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let s = Server { child, dir, port };
    let deadline = Instant::now() + Duration::from_secs(30);
    while !listening(port) {
        assert!(Instant::now() < deadline, "mariadbd did not start: {}", std::fs::read_to_string(s.dir.join("err.log")).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(s)
}

fn eval(it: &mut Interp, e: &str) -> String {
    it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap_or_else(|e| panic!("{}", e));
    match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
        Err(_) => "returned".into(),
    }
}

fn program(dir: &std::path::Path, src: &str) -> Interp {
    let mut it = Interp::new(dir);
    it.load_source(src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

/// Certificates for a test of TLS, written to `dir`: `ca.pem`, a private
/// CA; `other.pem`, a CA that signed nothing here; and `server.crt` and
/// `server.key`, for `localhost` and `db.quillo.test`, signed by the first.
fn certificates(dir: &std::path::Path) {
    let ca = |name: &str| {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        p.distinguished_name.push(rcgen::DnType::CommonName, name);
        std::fs::write(dir.join(format!("{}.pem", name)), p.self_signed(&key).unwrap().pem()).unwrap();
        rcgen::Issuer::new(p, key)
    };
    let ours = ca("ca");
    ca("other");
    let key = rcgen::KeyPair::generate().unwrap();
    let p = rcgen::CertificateParams::new(vec!["localhost".to_string(), "db.quillo.test".to_string()]).unwrap();
    std::fs::write(dir.join("server.crt"), p.signed_by(&key, &ours).unwrap().pem()).unwrap();
    std::fs::write(dir.join("server.key"), key.serialize_pem()).unwrap();
}

/// A server with TLS and a private CA's certificate: what `ssl_ca`,
/// `ssl_server_name` and `verify_ca` take and refuse.
#[test]
fn mysql_over_tls() {
    let s = server_with("mytls", |dir| {
        certificates(dir);
        let f = |n: &str| dir.join(n).display().to_string();
        vec![format!("--ssl-ca={}", f("ca.pem")), format!("--ssl-cert={}", f("server.crt")), format!("--ssl-key={}", f("server.key"))]
    });
    let Some(s) = s else {
        eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
        return;
    };
    let file = |f: &str| s.dir.join(f).display().to_string();
    let cipher = "db.one(\"show session status like 'Ssl_cipher'\")";
    // The cipher in use, or the error connecting.
    let try_run = |url: String| -> Result<String, String> {
        let src = format!("let o = db.open(\"{}\")\nlet r = is_err(o) ? o : {}\nis_err(r) ? \"error: \" + str(r.error) : r.Value", url, cipher);
        let out = Interp::new(".").load_source(&src, "my.qwe").map(|v| v.display().to_string()).map_err(|e| e.to_string())?;
        out.strip_prefix("error: ").map_or(Ok(out.clone()), |e| Err(e.to_string()))
    };
    let encrypted = |url: String| {
        let c = try_run(url.clone()).unwrap_or_else(|e| panic!("{}: {}", url, e));
        assert!(!c.is_empty(), "{}: not encrypted", url);
    };
    let fails = |url: String, what: &str| {
        let e = try_run(url.clone()).expect_err(&url);
        assert!(e.contains(what), "{}: {}", url, e);
    };
    let at = |host: &str, q: String| format!("mysql://root@{}:{}/mysql?{}", host, s.port, q);
    // A CA of its own: TLS, the certificate checked against it, and its name.
    encrypted(at("localhost", format!("ssl_ca={}", file("ca.pem"))));
    fails(at("localhost", format!("ssl_ca={}", file("other.pem"))), "UnknownIssuer");
    fails(at("127.0.0.1", format!("ssl_ca={}", file("ca.pem"))), "not valid for name");
    // Connected to by address, checked for a name it is for.
    encrypted(at("127.0.0.1", format!("ssl_ca={}&ssl_server_name=db.quillo.test", file("ca.pem"))));
    fails(at("127.0.0.1", format!("ssl_ca={}&ssl_server_name=elsewhere.test", file("ca.pem"))), "not valid for name");
    fails(at("127.0.0.1", format!("ssl_ca={}&ssl_server_name=db.quillo.test", file("other.pem"))), "UnknownIssuer");
    // The usual public CAs do not know it; unchecked, any certificate goes.
    fails(at("localhost", "require_ssl=true".into()), "UnknownIssuer");
    encrypted(at("127.0.0.1", "require_ssl=true&verify_ca=false".into()));
    // This machine, nothing said: no TLS.
    assert_eq!(try_run(at("127.0.0.1", String::new())).unwrap(), "");
}

/// FEEDBACK125.md, Q-2033 (branch feedback123-130): a link is held to TLS 1.3 by
/// `tls_min=1.3` in its URL, or by `--secure`. The driver makes its own handshake, so the
/// server is asked what the link is on before a statement of the program's goes over it.
#[test]
fn q2033_a_link_is_held_to_tls_13() {
    let tls = |name: &str, more: &'static [&'static str]| {
        server_with(name, |dir| {
            certificates(dir);
            let f = |n: &str| dir.join(n).display().to_string();
            let mut args = vec![format!("--ssl-ca={}", f("ca.pem")), format!("--ssl-cert={}", f("server.crt")), format!("--ssl-key={}", f("server.key"))];
            args.extend(more.iter().map(|a| a.to_string()));
            args
        })
    };
    let Some(old) = tls("myold", &["--tls-version=TLSv1.2"]) else {
        eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
        return;
    };
    let new = tls("mynew", &[]).unwrap();
    let version = "db.one(\"show session status like 'Ssl_version'\")";
    // The TLS version in use, or the error connecting.
    let try_run = |url: String| -> Result<String, String> {
        let src = format!("let o = db.open(\"{}\")\nlet r = is_err(o) ? o : {}\nis_err(r) ? \"error: \" + str(r.error) : r.Value", url, version);
        let out = Interp::new(".").load_source(&src, "my.qwe").map(|v| v.display().to_string()).map_err(|e| e.to_string())?;
        out.strip_prefix("error: ").map_or(Ok(out.clone()), |e| Err(e.to_string()))
    };
    let at = |s: &Server, q: &str| format!("mysql://root@127.0.0.1:{}/mysql?{}", s.port, q);
    let no_13 = |s: &Server, from: &str| format!("cannot connect to MySQL at 127.0.0.1:{} (database mysql): the server has no TLS 1.3, and {} takes nothing older", s.port, from);

    // No word: a server on TLS 1.2 is taken, as before; and `tls_min=1.2` says the same.
    assert_eq!(try_run(at(&old, "require_ssl=true&verify_ca=false")).unwrap(), "TLSv1.2");
    assert_eq!(try_run(at(&old, "require_ssl=true&verify_ca=false&tls_min=1.2")).unwrap(), "TLSv1.2");
    assert_eq!(try_run(at(&old, "require_ssl=true&verify_ca=false&post_quantum=prefer")).unwrap(), "TLSv1.2");
    assert_eq!(try_run(at(&old, "post_quantum=prefer&tls_min=1.2")).unwrap(), "", "neither word asks for TLS");
    // `tls_min=1.3`: refused, with what held it and what the link was on; the word asks
    // for TLS by itself on this machine, where nothing said is none.
    for words in ["require_ssl=true&verify_ca=false&tls_min=1.3", "verify_ca=false&tls_min=1.3"] {
        let e = try_run(at(&old, words)).expect_err(words);
        assert_eq!(e, format!("db: {} (this link was on TLS 1.2)", no_13(&old, "the URL (`tls_min=1.3`)")), "{}", words);
    }
    // What this driver cannot hold is said before anything is connected to.
    let e = try_run(at(&old, "verify_ca=false&post_quantum=require")).expect_err("post_quantum");
    assert!(e.starts_with("db: post_quantum=require cannot be held on a MySQL or MariaDB link"), "{}", e);
    // A server with TLS 1.3 is on it, with the word or without.
    assert_eq!(try_run(at(&new, "verify_ca=false&tls_min=1.3")).unwrap(), "TLSv1.3");
    assert_eq!(try_run(at(&new, "require_ssl=true&verify_ca=false")).unwrap(), "TLSv1.3");
    assert_eq!(try_run(at(&new, "")).unwrap(), "", "nothing said on this machine: no TLS, as before");

    // Not one statement of the program's reaches a server the link is refused on: the
    // table is not made, by `db.exec` straight after `db.open` or by a migration's lock.
    let refused = Interp::new(".").load_source(&format!("db.open(\"{}\")\ndb.exec(\"create table mysql.q2033 (n int)\")\n", at(&old, "verify_ca=false&tls_min=1.3")), "w.qwe");
    let said = refused.map(|v| v.display().to_string()).unwrap_or_else(|e| e.to_string());
    assert!(said.contains("the server has no TLS 1.3"), "{}", said);
    let tables = format!("db.open(\"{}\")\ndb.one(\"select count(*) as n from information_schema.tables where table_name = 'q2033'\").n", at(&old, ""));
    assert_eq!(Interp::new(".").load_source(&tables, "t.qwe").unwrap().display().to_string(), "0");

    // A held link asks once for a connection, not once a statement: 60 statements cost
    // the server a handful of asks (one a connection of the pool), far from 60.
    let asks = |s: &Server| -> i64 {
        let src = format!("db.open(\"{}\")\nint(db.one(\"show global status like 'Com_show_status'\").Value)", at(s, ""));
        Interp::new(".").load_source(&src, "n.qwe").unwrap().display().to_string().parse().unwrap()
    };
    let before = asks(&new);
    let many = format!("db.open(\"{}\")\nlet ones = for i in 0..60 {{ db.one(\"select 1 as one\").one }}\nlen(ones | filter((x) => x == 1))", at(&new, "verify_ca=false&tls_min=1.3"));
    assert_eq!(Interp::new(".").load_source(&many, "many.qwe").unwrap().display().to_string(), "60");
    let asked = asks(&new) - before - 1;
    assert!((1..=10).contains(&asked), "{} asks for 60 statements", asked);
    // In a transaction too: the connection it takes is held before its first statement.
    let tx = format!("db.open(\"{}\")\ndb.transaction(() => db.one(\"show session status like 'Ssl_version'\").Value)", at(&new, "verify_ca=false&tls_min=1.3"));
    assert_eq!(Interp::new(".").load_source(&tx, "tx.qwe").unwrap().display().to_string(), "TLSv1.3");
    let tx = format!("db.open(\"{}\")\n", at(&old, "require_ssl=true&verify_ca=false"));
    assert!(Interp::new(".").load_source(&tx, "tx.qwe").is_ok());

    // The same hold on each way a connection is taken: the database made first (a
    // tenant's), a database claimed, the wait a request's transaction makes, and what
    // `/_quillo/ready` asks of a tenant's server.
    let held = "verify_ca=false&tls_min=1.3";
    let named = |s: &Server, db: &str, q: &str| format!("mysql://root@127.0.0.1:{}/{}?{}", s.port, db, q);
    let pool = quillo::my::Pool::open_as(&named(&new, "q2033_made", held), true).unwrap_or_else(|e| panic!("{}", e));
    let c = quillo::pg::runtime().block_on(pool.checkout_later()).unwrap_or_else(|e| panic!("{}", e));
    drop(c);
    drop(pool.checkout().unwrap_or_else(|e| panic!("{}", e)));
    assert_eq!(quillo::my::Pool::claim(&named(&new, "q2033_claimed", held)), Ok(true));
    assert_eq!(quillo::my::Pool::claim(&named(&new, "q2033_claimed", held)), Ok(false));
    assert!(quillo::my::logs_in(&named(&new, "q2033_none", held)));
    for (db, how) in [("q2033_old_made", true), ("mysql", false)] {
        let e = quillo::my::Pool::open_as(&named(&old, db, held), how).err().expect("refused");
        assert!(e.contains("the server has no TLS 1.3"), "{}", e);
    }
    assert!(quillo::my::Pool::claim(&named(&old, "q2033_old_claimed", held)).unwrap_err().contains("the server has no TLS 1.3"));
    assert!(!quillo::my::logs_in(&named(&old, "mysql", held)), "a server the link is refused on is not ready");
    assert!(quillo::my::logs_in(&named(&old, "mysql", "require_ssl=true&verify_ca=false")));
    // Refused before the statement: neither database was made on the old server.
    let made = format!("db.open(\"{}\")\ndb.one(\"select count(*) as n from information_schema.schemata where schema_name like 'q2033%'\").n", at(&old, ""));
    assert_eq!(Interp::new(".").load_source(&made, "made.qwe").unwrap().display().to_string(), "0");
    let made = format!("db.open(\"{}\")\ndb.one(\"select count(*) as n from information_schema.schemata where schema_name like 'q2033%'\").n", at(&new, ""));
    assert_eq!(Interp::new(".").load_source(&made, "made.qwe").unwrap().display().to_string(), "2");

    // `--secure` holds every link that has TLS, and its refusal names the way in:
    // `tls_min=1.2` in the URL, for this one server.
    let d = old.dir.join("run");
    std::fs::create_dir_all(&d).unwrap();
    let run = |s: &Server, words: &str, how: &[&str]| -> String {
        std::fs::write(d.join("open.qwe"), format!("let o = db.open(\"{}\")\nprint(is_err(o) ? o : {}.Value)\n", at(s, words), version)).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "open.qwe"]).args(how).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(Stdio::null()).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).replace("\\\"", "\"")
    };
    assert_eq!(run(&old, "require_ssl=true&verify_ca=false", &[]).trim(), "TLSv1.2");
    let said = run(&old, "require_ssl=true&verify_ca=false", &["--secure"]);
    assert!(said.contains(&format!("{}; `tls_min=1.2` in the database's URL lets this server in (this link was on TLS 1.2)", no_13(&old, "--secure"))), "{}", said);
    assert_eq!(run(&old, "require_ssl=true&verify_ca=false&tls_min=1.2", &["--secure"]).trim(), "TLSv1.2");
    assert_eq!(run(&new, "require_ssl=true&verify_ca=false", &["--secure"]).trim(), "TLSv1.3");
    // The URL's own word is the one named when both hold it.
    let said = run(&old, "verify_ca=false&tls_min=1.3", &["--secure"]);
    assert!(said.contains(&no_13(&old, "the URL (`tls_min=1.3`)")) && !said.contains("lets this server in"), "{}", said);
    // A link with no TLS is not `--secure`'s to hold (this machine's own server).
    assert_eq!(run(&new, "", &["--secure"]).trim(), "");
}

/// One server for every scenario.
#[test]
fn mysql() {
    let Some(s) = server() else {
        eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
        return;
    };
    let url = |db: &str| format!("mysql://root@127.0.0.1:{}/{}", s.port, db);
    let work = s.dir.join("work");
    std::fs::create_dir_all(work.join("migrations")).unwrap();

    // A database of its own, made when the program makes a tenant: here, by hand.
    let mut it = program(&work, &format!("db.open(\"{}\")\n", url("mysql")));
    assert_eq!(eval(&mut it, "db.exec(\"create database app\").changes"), "1");
    // Many rows a statement, as pymysql's executemany sends them (branch feedback40-43).
    assert_eq!(eval(&mut it, "db.exec(\"create database many\").changes"), "1");
    let many = Interp::new(".").load_source(&format!("db.open(\"{}\")\n{}", url("many"), support::EXEC_MANY), "many.qwe").map(|v| v.repr());
    assert_eq!(many.unwrap_or_else(|e| panic!("{}", e)), support::EXEC_MANY_WANT);

    let mut it = program(&work, &format!("db.open(\"{}\")\n", url("app")));
    // Values and types, both ways.
    eval(&mut it, "db.exec(\"create table things (id int auto_increment primary key, name varchar(50), n bigint, price decimal(10,2), whole decimal(10,0), ok tinyint(1), score double, born date, at datetime, note text, data json)\")");
    assert_eq!(
        eval(&mut it, r#"db.exec("insert into things (name, n, price, whole, ok, score, born, at, note, data) values (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", "Ada", 9007199254740993, 12.5, 7, true, 0.25, "1815-12-10", "2026-10-26 17:00:01", null, { tags: ["x"] })"#),
        "{ changes: 1, last_id: 1 }"
    );
    let row = eval(&mut it, "db.one(\"select name, n, price, whole, ok, score, born, at, note from things\")");
    assert_eq!(row, r#"{ name: "Ada", n: 9007199254740993, price: 12.50m, whole: 7, ok: true, score: 0.25, born: "1815-12-10", at: "2026-10-26 17:00:01", note: null }"#);
    // DECIMAL is exact: decimals both ways, the scale kept; an int when it
    // has none (`sum` of ints).
    eval(&mut it, "db.exec(\"create table money (id int auto_increment primary key, amount decimal(30,4), n int)\")");
    eval(&mut it, "db.exec(\"insert into money (amount, n) values (?, ?), (?, ?)\", 0.1m, 3, 12345678901234567890.1234m, -4)");
    assert_eq!(
        eval(&mut it, "[db.query(\"select amount from money order by id\") | map((r) => r.amount), db.one(\"select sum(amount) as s, sum(n) as n from money\"), db.one(\"select cast(? as decimal(10,2)) * 3 as t\", 0.10m).t]"),
        "[[0.1000m, 12345678901234567890.1234m], { s: 12345678901234567890.2234m, n: -1 }, 0.30m]"
    );
    // Its value, from MySQL and from MariaDB, which keeps JSON as text and gave that until
    // FEEDBACK43.md, Q-494 (decided 2026-11-02; branch feedback43-drivers).
    assert_eq!(eval(&mut it, "db.one(\"select data from things\").data"), r#"{ tags: ["x"] }"#);
    // Placeholders: `?`, and `:name` with a map.
    assert_eq!(eval(&mut it, r#"db.one("select name from things where id = :id and name = :name", { id: 1, name: "Ada" }).name"#), r#""Ada""#);
    assert_eq!(eval(&mut it, r#"db.one("select ':no' as s, ? + ? as sum", 2, 3)"#), r#"{ s: ":no", sum: 5 }"#);
    // A name from sql_name is a name here, not text (MySQL reads "name" as text).
    assert_eq!(eval(&mut it, "sql_name(\"name\")"), "\"`name`\"");
    assert_eq!(eval(&mut it, "db.one(`select ${sql_name(\"name\")} as v from things`).v"), r#""Ada""#);
    // Errors are values.
    assert!(eval(&mut it, "db.query(\"select * from nowhere\")").starts_with("err(\"db: "));
    // Several statements without parameters, as a schema has.
    eval(&mut it, "db.exec(\"create table a (x int); create table b (y int)\")");
    assert_eq!(eval(&mut it, "len(db.query(\"select * from a\")) + len(db.query(\"select * from b\"))"), "0");

    // Transactions: commit, roll back, nest as savepoints.
    eval(&mut it, "db.exec(\"create table t (v int)\")");
    assert_eq!(eval(&mut it, "db.transaction(() => db.exec(\"insert into t values (1)\").changes)"), "1");
    assert_eq!(eval(&mut it, "db.transaction(() => { db.exec(\"insert into t values (2)\")\nerr(\"no\") })"), r#"err("no")"#);
    assert_eq!(
        eval(&mut it, "db.transaction(() => {\nlet r = db.transaction(() => { db.exec(\"insert into t values (3)\")\nerr(\"inner\") })\ndb.exec(\"insert into t values (4)\")\nr\n})"),
        r#"err("inner")"#
    );
    assert_eq!(eval(&mut it, "db.transaction(() => {\ndb.transaction(() => db.exec(\"insert into t values (5)\"))\ndb.exec(\"insert into t values (6)\")\n})\ndb.query(\"select v from t order by v\") | map((r) => r.v)"), "[1, 5, 6]");

    // Migrations: once each, in order.
    std::fs::write(work.join("migrations/001_users.sql"), "create table users (id int primary key, email varchar(100))").unwrap();
    std::fs::write(work.join("migrations/002_more.sql"), "alter table users add column name varchar(50)").unwrap();
    assert_eq!(eval(&mut it, "db.migrate()"), r#"["001_users.sql", "002_more.sql"]"#);
    assert_eq!(eval(&mut it, "db.migrate()"), "[]");
    assert_eq!(eval(&mut it, "db.exec(\"insert into users values (1, 'a@x', 'A')\").changes"), "1");

    // A database per tenant, made when the program makes the tenant.
    let mut it = program(&work, &format!("db.open(\"{}\")\n", url("t_{tenant}")));
    assert_eq!(eval(&mut it, "with_tenant(\"acme\", () => db.exec(\"create table n (v int)\").changes)"), "0");
    assert_eq!(eval(&mut it, "with_tenant(\"beta\", () => db.exec(\"create table n (v int)\").changes)"), "0");
    assert_eq!(eval(&mut it, "db.tenants()"), r#"["acme", "beta"]"#);
    assert_eq!(eval(&mut it, "[db.tenant_exists(\"acme\"), db.tenant_exists(\"ghost\")]"), "[true, false]");

    // Beside SQLite in one program, each with its own transactions.
    let src = format!("db.open(\"local.db\")\ndb.exec(\"create table if not exists n (v int)\")\nlet my = db.connect(\"{}\")\nmy.exec(\"create table if not exists n (v int)\")\n", url("app"));
    let mut it = program(&work, &src);
    assert_eq!(
        eval(&mut it, "db.transaction(() => {\nlet r = my.transaction(() => { my.exec(\"insert into n values (1)\")\nerr(\"no\") })\ndb.exec(\"insert into n values (2)\")\nr\n})\n[len(db.query(\"select * from n\")), len(my.query(\"select * from n\"))]"),
        "[0, 0]"
    );
    assert_eq!(eval(&mut it, "my.exec(\"insert into n values (3)\")\n[len(db.query(\"select * from n\")), len(my.query(\"select * from n\"))]"), "[0, 1]");
    // One transaction over two MariaDB databases and SQLite (XA): all, or none.
    let mut it = program(&work, &format!("db.open(\"{}\")\n", url("mysql")));
    eval(&mut it, "db.exec(\"create database bank_a\")\ndb.exec(\"create database bank_b\")");
    let src = format!(
        "db.open(\"{}\")\nlet b = db.connect(\"{}\")\nlet local = db.connect(\"xa.db\")\n\
         db.exec(\"create table acct (id int primary key, n int)\")\nb.exec(\"create table acct (id int primary key, n int)\")\n\
         local.exec(\"create table if not exists moves (n int)\")\n\
         db.exec(\"insert into acct values (1, 100)\")\nb.exec(\"insert into acct values (1, 0)\")\n\
         fn move(n) = db.atomic([db, b, local], () => {{\n db.exec(\"update acct set n = n - ? where id = 1\", n)\n b.exec(\"update acct set n = n + ? where id = 1\", n)\n local.exec(\"insert into moves values (?)\", n)\n n > 50 ? err(\"too much\") : n\n}})\n",
        url("bank_a"),
        url("bank_b")
    );
    let mut it = program(&work, &src);
    assert_eq!(eval(&mut it, "[move(30), move(60)]"), r#"[30, err("too much")]"#);
    assert_eq!(eval(&mut it, "[db.one(\"select n from acct\").n, b.one(\"select n from acct\").n, len(local.query(\"select * from moves\")), len(db.query(\"xa recover\"))]"), "[70, 30, 1, 0]");
}

/// Whether MariaDB listens on `port`: a connection to itself (Linux can
/// give a socket the port it connects to) is not it.
fn listening(port: u16) -> bool {
    match TcpStream::connect(("127.0.0.1", port)) {
        Ok(s) => s.local_addr().map_or(false, |a| a.port() != port),
        Err(_) => false,
    }
}

/// A free port below the ones systems give to outgoing connections (see
/// tests/support's `free_port`).
fn low_port() -> u16 {
    loop {
        let port = 10_000 + fastrand::u16(0..20_000);
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}
