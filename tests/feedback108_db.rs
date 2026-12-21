//! FEEDBACK108.md, slice I (branch feedback107-109): the database's messages, Q-1658 to Q-1671.
//! PostgreSQL's hint and the place in the program's own text; a migration's file, line and
//! statement; where a connection was tried; the value a constraint refused, on SQLite; which row
//! of `db.exec_many`; a value's number from 1 and its column; what a map has; `$1` with `?`, and
//! `?2`; one statement, on every database; double-quoted text (kept on SQLite, by the user's
//! decision; said on PostgreSQL); the part of a URL that is wrong; MySQL's errors in PostgreSQL's
//! shape; `quillo check` on the SQL calls it can read; the reason `idempotent`'s table failed.
//! PostgreSQL and MariaDB run as throwaway servers (tests/support), and their tests say so when
//! they are not installed.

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
    // Read as it comes: a large output would fill the pipe and the child would wait on it.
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
        let d = support::temp_dir(&format!("f108i-{}", name));
        for (f, text) in files {
            if let Some(p) = Path::new(f).parent() {
                std::fs::create_dir_all(d.join(p)).unwrap();
            }
            std::fs::write(d.join(f), text).unwrap();
        }
        Dir(d)
    }

    fn quillo(&self, args: &[&str], env: &[(&str, &str)]) -> (bool, String, String) {
        let mut c = Command::new(bin());
        c.args(args).current_dir(&self.0).envs(env.iter().copied());
        waited(c, &format!("quillo {:?}", args))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What `main.qwe` (with other files) printed, line by line, run without the checks first.
fn printed_with(name: &str, src: &str, files: &[(&str, &str)], env: &[(&str, &str)]) -> Vec<String> {
    let mut all = vec![("main.qwe", src)];
    all.extend_from_slice(files);
    let d = Dir::new(name, &all);
    let (_, out, err) = d.quillo(&["run", "--no-check", "main.qwe"], env);
    let lines: Vec<String> = out.lines().map(String::from).collect();
    assert!(!lines.is_empty() || err.is_empty(), "nothing printed: {}", err);
    lines
}

fn printed(name: &str, src: &str) -> Vec<String> {
    printed_with(name, src, &[], &[])
}

/// What `db.migrate()` stopped with: the run's last line, from `quillo: main.qwe:N: `.
fn migrate_said(name: &str, open: &str, files: &[(&str, &str)]) -> String {
    let src = format!("db.open({:?})\nprint(db.migrate())\n", open);
    let mut all = vec![("main.qwe", src.as_str())];
    all.extend_from_slice(files);
    let d = Dir::new(name, &all);
    let (_, _, err) = d.quillo(&["run", "--no-check", "main.qwe"], &[]);
    let line = err.lines().find(|l| l.contains("db.migrate: ")).unwrap_or_else(|| panic!("no db.migrate error in: {}", err));
    line.split_once("db.migrate: ").map(|(_, r)| r.to_string()).unwrap()
}

#[track_caller]
fn same(got: &[String], want: &[&str]) {
    let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
    assert_eq!(got, &want[..], "\ngot:\n{}\nwant:\n{}", got.join("\n"), want.join("\n"));
}

// ---- SQLite: the value a constraint refused (Q-1661) ----------------------------------------

const USERS: &str = r#"db.open(":memory:")
db.exec("create table teams (id integer primary key, code text unique)")
db.exec("insert into teams (id, code) values (1, 'red')")
db.exec("create table users (id integer primary key, email text unique, team int references teams(id), kit text references teams(code), a int, b text, unique (a, b))")
db.exec("insert into users (email, team, a, b) values ('a@x', 1, 7, 'k')")
"#;

#[test]
fn q1661_a_unique_column_names_the_value_already_there() {
    let long = "é".repeat(45);
    let src = format!(
        r#"{}
print(db.exec("insert into users (email) values (?)", "a@x").error)
print(db.exec("insert into users (email) values ('a@x')").error)
print(db.exec("insert into users (email) values (:e)", {{ e: "a@x" }}).error)
print(db.exec("insert into users (a, b) values (?, ?)", 7, "k").error)
db.exec("insert into users (email) values (?)", "{long}")
print(db.exec("insert into users (email) values (?)", "{long}").error)
print(db.exec("update users set email = ? where id = 2", "a@x").error)
print(db.exec("insert into users (email) select email from users").error)
print(db.exec("insert into users (email) values ('a@x'), ('b@x')").error)
"#,
        USERS
    );
    let cut = format!("\"{}…", "é".repeat(39));
    same(
        &printed("unique", &src),
        &[
            "db: UNIQUE constraint failed: users.email (the value \"a@x\" is there already)",
            "db: UNIQUE constraint failed: users.email (the value \"a@x\" is there already)",
            "db: UNIQUE constraint failed: users.email (the value \"a@x\" is there already)",
            "db: UNIQUE constraint failed: users.a, users.b (the values 7 and \"k\" are there already)",
            &format!("db: UNIQUE constraint failed: users.email (the value {} is there already)", cut),
            "db: UNIQUE constraint failed: users.email (the value \"a@x\" is there already)",
            // Where the value cannot be told (rows from a query, several rows), SQLite's words.
            "db: UNIQUE constraint failed: users.email",
            "db: UNIQUE constraint failed: users.email",
        ],
    );
}

#[test]
fn q1661_a_foreign_key_names_the_column_the_value_and_the_parent() {
    let src = format!(
        r#"{}
print(db.exec("insert into users (team) values (?)", 99).error)
print(db.exec("insert into users (team) values (99)").error)
print(db.exec("insert into users (kit) values (?)", "blue").error)
print(db.exec("update users set team = ? where id = 1", 5).error)
print(db.exec("insert into users (team) values (?)", null))
print(db.exec("delete from teams where id = 1").error)
"#,
        USERS
    );
    same(
        &printed("fk", &src),
        &[
            "db: FOREIGN KEY constraint failed: users.team = 99 is not an id in teams",
            "db: FOREIGN KEY constraint failed: users.team = 99 is not an id in teams",
            "db: FOREIGN KEY constraint failed: users.kit = \"blue\" is not a code in teams",
            "db: FOREIGN KEY constraint failed: users.team = 5 is not an id in teams",
            "{ changes: 1, last_id: 2 }",
            // A parent's row deleted: no value of the statement's points at nothing.
            "db: FOREIGN KEY constraint failed",
        ],
    );
}

#[test]
fn q1661_an_integer_primary_key_says_what_it_got() {
    let src = r#"db.open(":memory:")
db.exec("create table k (id integer primary key, n int)")
print(db.exec("insert into k (id) values (?)", 1.5).error)
print(db.exec("insert into k values (?, 1)", "x").error)
print(db.exec("insert into k (id) values (?)", 2))
"#;
    same(
        &printed("mismatch", src),
        &["db: datatype mismatch: k.id is an integer primary key, got 1.5", "db: datatype mismatch: k.id is an integer primary key, got \"x\"", "{ changes: 1, last_id: 2 }"],
    );
}

// ---- db.exec_many: which row (Q-1662) --------------------------------------------------------

#[test]
fn q1662_exec_many_says_which_row_of_how_many_and_that_none_stayed() {
    let src = r#"db.open(":memory:")
db.exec("create table u (id integer primary key, n int)")
print(db.exec_many("insert into u (id, n) values (?, ?)", [[5, 1], [6, 2], [5, 3]]).error)
print(db.one("select count(*) as c from u").c)
print(db.exec_many("insert into u (id, n) values (?, ?)", [[1.5, 1]]).error)
db.exec("insert into u (id, n) values (1, 1), (2, 2)")
print(db.exec_many("update u set id = ? where n = ?", [[3, 1], [3, 2]]).error)
print(db.exec_many("insert into u (id, n) values (?, ?)", [[7, 1], [8, 2]]))
"#;
    same(
        &printed("many", src),
        &[
            "db: row 3 of 3: UNIQUE constraint failed: u.id (the value 5 is there already); nothing was inserted",
            "0",
            "db: row 1 of 1: datatype mismatch: u.id is an integer primary key, got 1.5; nothing was inserted",
            "db: row 2 of 2: UNIQUE constraint failed: u.id (the value 3 is there already); nothing was changed",
            "{ changes: 2 }",
        ],
    );
}

// ---- what a map has, and `?` (Q-1664, Q-1665) -----------------------------------------------

#[test]
fn q1664_q1665_a_map_and_a_count_say_what_they_hold() {
    let src = r#"db.open(":memory:")
db.exec("create table t (id int, name text)")
print(db.one("select * from t where id = :id", { idd: 1 }).error)
print(db.one("select * from t where id = :id", { ID: 1 }).error)
print(db.one("select * from t where id = :id", {}).error)
print(db.one("select * from t where id = :id", { k1: 1, k2: 2, k3: 3, k4: 4, k5: 5, k6: 6, k7: 7, k8: 8 }).error)
print(db.one("select * from t where id = :id", { naïve: 1 }).error)
print(db.query("select * from t where id = :id and name = ?", { id: 1 }).error)
print(db.query("select * from t where id = ?2", 1).error)
print(db.query("select * from t where id = ?3").error)
print(db.query("select * from t where id = ? and name = ?", 1).error)
print(db.query("select * from t where id = :id", { id: 1 }))
"#;
    same(
        &printed("map", src),
        &[
            "db: no value for `:id`: the map has `idd` (did you mean `id`?)",
            "db: no value for `:id`: the map has `ID` (did you mean `id`?)",
            "db: no value for `:id`: the map is empty",
            "db: no value for `:id`: the map has `k1`, `k2`, `k3`, `k4`, `k5`, `k6` and 2 more",
            "db: no value for `:id`: the map has `naïve`",
            "db: the 2nd placeholder is `?`, which takes no value from a map: name it (`:name`), or give the values in order after the SQL",
            "db: `?2` takes value 2, and 1 value was given",
            "db: `?3` takes value 3, and no value was given",
            // Placeholders 1 to N, one short: as it was said.
            "db: the query has 2 parameters, got 1",
            "[]",
        ],
    );
}

// ---- double-quoted text on SQLite: kept (Q-1667) ---------------------------------------------

/// The user's decision: off only if a view and a trigger written with "text" by an older Quillo
/// still work, which they do not (SQLite resolves a view's and a trigger's body as each statement
/// that reads or fires them is made). So it stays on: the database made with views and triggers
/// that say `"on"` is opened and used again, as each run of an older Quillo would.
#[test]
fn q1667_views_and_triggers_written_with_double_quoted_text_keep_working() {
    let d = Dir::new(
        "dqs",
        &[
            (
                "make.qwe",
                r#"db.open("old.db")
db.exec("create table t (id integer primary key, s text)")
db.exec("create table log (x text)")
db.exec("create view v as select * from t where s = \"on\"")
db.exec("create trigger tr after insert on t when new.s = \"on\" begin insert into log values (\"hit\"); end")
"#,
            ),
            (
                "main.qwe",
                r#"db.open("old.db")
print(db.exec("insert into t (s) values ('on')"))
print(db.one("select count(*) as c from v").c)
print(db.one("select x from log").x)
print(db.exec("insert into t (s) values (\"zz\")"))
print(db.one("select s from t where id = 2").s)
"#,
            ),
        ],
    );
    let (ok, _, err) = d.quillo(&["run", "--no-check", "make.qwe"], &[]);
    assert!(ok, "{}", err);
    let (_, out, err) = d.quillo(&["run", "--no-check", "main.qwe"], &[]);
    assert_eq!(out, "{ changes: 1, last_id: 1 }\n1\nhit\n{ changes: 1, last_id: 2 }\nzz\n", "{}", err);
}

// ---- a connection: where it was tried (Q-1660) ------------------------------------------------

/// What a file that is not a database is said to be: with SQLCipher built in, it may be an encrypted
/// one opened without its passphrase (FEEDBACK137.md, Q-2255; branch feedback137).
const NOT_A_DATABASE: &str = if cfg!(feature = "sqlcipher") { " is not a SQLite database, or is encrypted and needs its passphrase: db.open(path, { passphrase: ... })" } else { " is not a SQLite database" };

#[test]
fn q1660_a_connection_says_where_it_was_tried() {
    let (pg, my) = (support::free_port(), support::free_port());
    let src = format!(
        r#"print(db.open("postgres://me:hunter2@127.0.0.1:{pg}/app").error)
print(db.open("postgres://me@127.0.0.1:{pg}").error)
print(db.open("mysql://root:hunter2@127.0.0.1:{my}/app").error)
print(db.open("postgres://me@nohost.invalid/app").error)
print(db.open("notdb.db").error)
print(db.open("empty.db"))
"#
    );
    let got = printed_with("connect", &src, &[("notdb.db", "this is a text file, not a database at all")], &[]);
    same(
        &got,
        &[
            &format!("db: cannot connect to PostgreSQL at 127.0.0.1:{} (database app): connection refused: is the server running, on that port?", pg),
            &format!("db: cannot connect to PostgreSQL at 127.0.0.1:{}: connection refused: is the server running, on that port?", pg),
            &format!("db: cannot connect to MySQL at 127.0.0.1:{} (database app): connection refused: is the server running, on that port?", my),
            "db: cannot connect to PostgreSQL at nohost.invalid:5432 (database app): no address found for the host nohost.invalid",
            &format!("db: notdb.db{}", NOT_A_DATABASE),
            "null",
        ],
    );
    assert!(!got.join("\n").contains("hunter2"));
}

#[test]
fn q1660_quillo_db_is_named_when_it_cannot_be_opened() {
    let port = support::free_port();
    let src = "print(db.query(\"select 1 as one\").error)\nprint(db.query(\"select 1 as one\").error)\n";
    let url = format!("postgres://me:hunter2@127.0.0.1:{}/app", port);
    let said = format!("db: the program's database ($QUILLO_DB, PostgreSQL at 127.0.0.1:{}) cannot be opened: connection refused: is the server running, on that port?", port);
    same(&printed_with("quillo-db-pg", src, &[], &[("QUILLO_DB", &url)]), &[&said, &said]);
    let said = format!("db: the program's database ($QUILLO_DB) cannot be opened: notdb.db{}", NOT_A_DATABASE);
    same(&printed_with("quillo-db-file", src, &[("notdb.db", "words, not a database")], &[("QUILLO_DB", "notdb.db")]), &[&said, &said]);
    let ok = printed_with("quillo-db-ok", "print(db.query(\"select 1 as one\"))\n", &[], &[("QUILLO_DB", "good.db")]);
    same(&ok, &["[{ one: 1 }]"]);
}

// ---- a URL: the part that is wrong (Q-1668) --------------------------------------------------

#[test]
fn q1668_a_url_names_the_part_that_is_wrong() {
    let src = r#"print(db.open("postgres://me:hunter2@localhost:notaport/app").error)
print(db.open("postgres://me@localhost:65536/app").error)
print(db.open("postgres://me@localhost/postgres?foo=1").error)
print(db.open("postgres://me@localhost/postgres?pool_max=3").error)
print(db.open("mysql://u:hunter2@localhost/app?pool_size=8").error)
print(db.open("mysql://u@localhost/app?pool_sz=8").error)
print(db.open("mysql://u:hunter2@localhost:abc/app").error)
"#;
    let got = printed("url", src);
    same(
        &got,
        &[
            "db: the port in the PostgreSQL URL, `notaport`, is not a number from 0 to 65535",
            "db: the port in the PostgreSQL URL, `65536`, is not a number from 0 to 65535",
            "db: the PostgreSQL URL has no option `foo` (it takes sslmode, schema, pool_size, options, …)",
            "db: `pool_max` is MySQL's: on PostgreSQL write `pool_size=3`",
            "db: `pool_size` is PostgreSQL's: on MySQL write `pool_max=8`",
            "db: the MySQL URL has no option `pool_sz` (it takes pool_min, pool_max, require_ssl, ssl_ca, verify_ca, socket, …)",
            "db: the port in the MySQL URL, `abc`, is not a number from 0 to 65535",
        ],
    );
    assert!(!got.join("\n").contains("hunter2"));
}

// ---- a migration: its file, line and statement (Q-1659) -------------------------------------

#[test]
fn q1659_a_migration_names_its_file_line_and_statement() {
    let ok = ("migrations/001_a.sql", "create table a (id integer primary key);\n");
    // The third of four statements; a syntax error's line and column; a statement over two lines
    // after a comment and an empty line; one past 60 characters; a line of text in another script.
    let cases: [(&str, &str); 5] = [
        (
            "create table b (id int);\ninsert into b (id) values (1);\ninsert into bb (id) values (2);\ninsert into b (id) values (3);\n",
            "migrations/002_b.sql:3: no such table: bb (in `insert into bb (id) values (2)`; the file was rolled back)",
        ),
        ("create tabel y (id int);\n", "migrations/002_b.sql:1:8: near \"tabel\": syntax error"),
        (
            "-- the second\ninsert into a values (1);\n\ninsert into a values\n  (1);\n",
            "migrations/002_b.sql:4: UNIQUE constraint failed: a.id (in `insert into a values (1)`; the file was rolled back)",
        ),
        (
            "insert into a (id) values (1);\ninsert into a (id) select id from a where id in (1, 2, 3, 4, 5, 6, 7, 8, 9, 10);\n",
            "migrations/002_b.sql:2: UNIQUE constraint failed: a.id (in `insert into a (id) select id from a where id in (1, 2, 3, 4,…`; the file was rolled back)",
        ),
        ("create table c (s text);\ninsert into c values ('ünï'); selec 1;\n", "migrations/002_b.sql:2:31: near \"selec\": syntax error"),
    ];
    for (i, (text, want)) in cases.iter().enumerate() {
        let got = migrate_said(&format!("mig-{}", i), "m.db", &[ok, ("migrations/002_b.sql", text)]);
        assert_eq!(got, *want, "case {}", i);
    }
    // The file was rolled back: the first ran, nothing of the second stayed.
    let d = Dir::new(
        "mig-back",
        &[ok, ("migrations/002_b.sql", cases[0].0), ("main.qwe", "db.open(\"m.db\")\nprint(db.migrate())\n"), ("after.qwe", "db.open(\"m.db\")\nprint(db.query(\"select name from sqlite_schema where type = 'table' order by name\") | map(r => r.name))\n")],
    );
    d.quillo(&["run", "--no-check", "main.qwe"], &[]);
    let (_, out, _) = d.quillo(&["run", "--no-check", "after.qwe"], &[]);
    assert_eq!(out, "[\"_quillo_migrations\", \"a\"]\n");
}

/// On MySQL too, the failed statement and its line, where its place among the results says it; the
/// file alone with a `call`, whose results do not (branch feedback108-rest).
#[cfg(feature = "mysql")]
#[test]
fn q1659_a_mysql_migration_names_its_line_and_statement() {
    const MANY: &str = concat!(
        "do 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\n",
        "do 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\n",
        "do 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\n",
        "do 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndo 1;\ndrop table bb;"
    );
    let Some(my) = support::mariadb("f108i-mig") else { return };
    let stay = "on MySQL, its schema changes before the failure stay: they commit as they run";
    let cases: [(&str, String); 10] = [
        ("create table b (id int);\ninsert into b (id) values (1);\ninsert into bb (id) values (2);\ninsert into b (id) values (3);\n", format!("migrations/002_b.sql:3: Table 'f108_0.bb' doesn't exist [42S02, 1146] (in `insert into bb (id) values (2)`; {})", stay)),
        // The first, the last, and the only one.
        ("insert into bb values (1);\ncreate table c (id int);\n", format!("migrations/002_b.sql:1: Table 'f108_1.bb' doesn't exist [42S02, 1146] (in `insert into bb values (1)`; {})", stay)),
        ("create table c (id int);\n-- then\ninsert into bb\n  values (1)", format!("migrations/002_b.sql:3: Table 'f108_2.bb' doesn't exist [42S02, 1146] (in `insert into bb values (1)`; {})", stay)),
        ("drop table bb;", format!("migrations/002_b.sql:1: Unknown table 'f108_3.bb' [42S02, 1051] (in `drop table bb`; {})", stay)),
        // A `;` in text and a comment is no statement's end.
        ("create table c (s text);\ninsert into c values ('a;b'); /* x; y */ insert into bb values (1);", format!("migrations/002_b.sql:2: Table 'f108_4.bb' doesn't exist [42S02, 1146] (in `insert into bb values (1)`; {})", stay)),
        // After statements that give rows, one of them with none.
        ("select 1;\nselect 2 from a;\ninsert into bb values (1);", format!("migrations/002_b.sql:3: Table 'f108_5.bb' doesn't exist [42S02, 1146] (in `insert into bb values (1)`; {})", stay)),
        ("call nothing_there();\n", format!("migrations/002_b.sql: PROCEDURE f108_6.nothing_there does not exist [42000, 1305] ({})", stay)),
        // A `select` that fails as its second row is read, with a statement after it.
        ("insert into a values (1), (2);\nselect 1;\nselect json_value(id, '$') + (select id from a where a.id >= b.id) from a b order by id desc;\ninsert into a values (3);\n", format!("migrations/002_b.sql:3: Subquery returns more than 1 row [21000, 1242] (in `select json_value(id, '$') + (select id from a where a.id >=…`; {})", stay)),
        // Counted with 40 statements before it.
        (MANY, format!("migrations/002_b.sql:41: Unknown table 'f108_8.bb' [42S02, 1051] (in `drop table bb`; {})", stay)),
        // A row refused as it ran, not as it was made.
        ("insert into a (id) values (1);\ninsert into a (id) values (1);\n", format!("migrations/002_b.sql:2: Duplicate entry '1' for key 'PRIMARY' [23000, 1062] (in `insert into a (id) values (1)`; {})", stay)),
    ];
    for (i, (text, want)) in cases.iter().enumerate() {
        let url = my.url(&format!("f108_{}", i));
        let got = migrate_said(&format!("mymig-{}", i), &url, &[("migrations/001_a.sql", "create table a (id int primary key);\n"), ("migrations/002_b.sql", text)]);
        assert_eq!(got, *want, "case {}", i);
    }
    // What works still does: rows, several statements, a comment at the end, and text with `;`.
    let url = my.url("f108_ok");
    let d = Dir::new("mymig-ok", &[("main.qwe", &format!("db.open({:?})\nprint(db.migrate())\nprint(db.query(\"select s from c order by s\") | map(r => r.s))\nprint(db.migrate())\n", url)), ("migrations/001_a.sql", "create table c (s varchar(9));\nselect 1;\ninsert into c values ('a;b');\nselect s from c;\ninsert into c values ('z');\n-- the end\n")]);
    let (_, out, err) = d.quillo(&["run", "--no-check", "main.qwe"], &[]);
    assert_eq!(out, "[\"001_a.sql\"]\n[\"a;b\", \"z\"]\n[]\n", "{}", err);
}

// ---- PostgreSQL (Q-1658, Q-1659, Q-1663, Q-1665, Q-1666, Q-1667) ----------------------------

#[test]
fn postgres_says_the_hint_the_place_the_value_and_the_statement() {
    let Some(pg) = support::postgres("f108i") else { return };
    let url = pg.database("f108i");
    let src = format!(
        r#"db.open("{url}")
db.exec("create table users (id serial primary key, name text, n int, ok bool)")
db.exec("insert into users (name, n) values ('a', 1)")
print(db.query("select nme from users").error)
print(db.query("selct * from users").error)
print(db.query("select * from users where id = ? and nme = ?", 1, 2).error)
print(db.query("select * from users where name = :name and nme = 1", {{ name: "a" }}).error)
print(db.query("select * from users where name = $1 and nme = 1", "a").error)
print(db.query("select * from users where name = 'é' and nme = 1").error)
print(db.exec("insert into users (name, n) values (?, ?)", "a", "b").error)
print(db.exec("insert into users (name, ok) values (?, ?)", "a", "yes").error)
print(db.one("select ?::int as x", "b").error)
print(db.one("select 1; select 2").error)
print(db.query("select * from users where id = $1 and name = ?", 1, "a").error)
print(db.query("select * from users where id = $1 and name = $2", 1).error)
print(db.exec("insert into users (name) values (\"zz\")").error)
print(db.query("select * from users where name = \"zz\"").error)
print(db.query("select \"nme\" from users").error)
print(db.error_kind(db.exec("insert into users (id) values (1)")))
"#
    );
    same(
        &printed("pg", &src),
        &[
            "db: column \"nme\" does not exist, at character 8 (Perhaps you meant to reference the column \"users.name\".) [42703]",
            "db: syntax error at or near \"selct\", at character 1 [42601]",
            // At the place in the program's text, where `?` was sent as `$1`.
            "db: column \"nme\" does not exist, at character 38 (Perhaps you meant to reference the column \"users.name\".) [42703]",
            "db: column \"nme\" does not exist, at character 44 (Perhaps you meant to reference the column \"users.name\".) [42703]",
            "db: column \"nme\" does not exist, at character 41 (Perhaps you meant to reference the column \"users.name\".) [42703]",
            "db: column \"nme\" does not exist, at character 42 (Perhaps you meant to reference the column \"users.name\".) [42703]",
            "db: value 2 is the str \"b\", and n is an int column (int4): pass `int(\"b\")`, or a number",
            "db: value 2 is the str \"yes\", and ok is a bool column (bool)",
            "db: value 1 is the str \"b\", and PostgreSQL takes an int (int4) there: pass `int(\"b\")`, or a number",
            "db: the SQL has more than one statement: a query, or db.exec given values, runs one (db.exec of the text alone, without values, runs them all) [42601]",
            "db: `$1` and `?` do not mix in one statement (with `$1`, a `?` is jsonb's operator): write `$2` for the second value",
            "db: the query has 2 parameters, got 1",
            "db: column \"zz\" does not exist, at character 34 (in SQL, \"zz\" is a column's name: write 'zz' for text) [42703]",
            "db: column \"zz\" does not exist, at character 34 (in SQL, \"zz\" is a column's name: write 'zz' for text) [42703]",
            // A name in double quotes where a name goes: no hint.
            "db: column \"nme\" does not exist, at character 8 (Perhaps you meant to reference the column \"users.name\".) [42703]",
            "unique",
        ],
    );
    // A migration: the file, the line and the statement, or the line and column of a syntax error.
    for (i, (text, want)) in [
        (
            "create table a (id int);\ninsert into a (id) values (1);\ninsert into bb (id) values (2);\n",
            "migrations/002_b.sql:3: relation \"bb\" does not exist (in `insert into bb (id) values (2)`; the file was rolled back) [42P01]",
        ),
        ("create table a (id int);\ncreate tabel y (id int);\n", "migrations/002_b.sql:2:8: syntax error at or near \"tabel\" [42601]"),
        (
            "create table a (id int primary key);\ninsert into a values (1);\ninsert into a values (1);\n",
            "migrations/002_b.sql: duplicate key value violates unique constraint \"a_pkey\" (Key (id)=(1) already exists.) (the file was rolled back) [23505]",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let url = pg.database(&format!("f108i_m{}", i));
        let got = migrate_said(&format!("pg-mig-{}", i), &url, &[("migrations/001_a.sql", "create table x (id int);\n"), ("migrations/002_b.sql", text)]);
        assert_eq!(got, want, "case {}", i);
    }
}

// ---- MySQL (Q-1666, Q-1669) ------------------------------------------------------------------

#[test]
fn mysql_errors_read_as_postgresqls_do() {
    let Some(my) = support::mariadb("f108i") else { return };
    let url = my.url("f108i");
    let src = format!(
        r#"db.open("{url}")
db.exec("create table teams (id int primary key)")
db.exec("create table users (id int auto_increment primary key, email varchar(20) unique, team int, constraint to_team foreign key (team) references teams(id))")
db.exec("insert into users (email) values ('a@x')")
let dup = db.exec("insert into users (email) values ('a@x')")
let fk = db.exec("insert into users (team) values (99)")
print(dup.error)
print(fk.error)
print([db.error_kind(dup), db.error_kind(fk)])
print(db.one("select 1; select 2").error)
print(db.one("select * from users where id = :id", {{ idd: 1 }}).error)
"#
    );
    same(
        &printed("my", &src),
        &[
            "db: Duplicate entry 'a@x' for key 'email' [23000, 1062]",
            "db: Cannot add or update a child row: a foreign key constraint fails (`f108i`.`users`, CONSTRAINT `to_team` FOREIGN KEY (`team`) REFERENCES `teams` (`id`)) [23000, 1452]",
            "[\"unique\", \"foreign_key\"]",
            "db: the SQL has more than one statement: a query, or db.exec given values, runs one (db.exec of the text alone, without values, runs them all) [42000, 1064]",
            "db: no value for `:id`: the map has `idd` (did you mean `id`?)",
        ],
    );
}

// ---- quillo check (Q-1670) -------------------------------------------------------------------

#[test]
fn q1670_check_says_the_sql_calls_that_surely_fail() {
    let d = Dir::new(
        "check",
        &[(
            "main.qwe",
            r#"fn a() {
  db.exec("insert into u (e, f) values (?, ?)", "d@x")
  db.one("select * from u where id = :id", { idd: 1 })
  db.query("select 1; select 2")
  let r = db.transaction({ isolation: "serialisable" }, () => 1)
  db.exec("insert into u (e) values (?)")
  db.one("select * from u where id = ?2", 1, 2, 3)
}
"#,
        )],
    );
    let (ok, out, err) = d.quillo(&["check", "main.qwe"], &[]);
    let said = format!("{}{}", out, err);
    // The isolation is an error, as a misspelled option is; the SQL's, warnings.
    assert!(!ok);
    for want in [
        "main.qwe:2: warning: this SQL has 2 `?`, and `db.exec` is given 1 value\n",
        "main.qwe:3: warning: the SQL names `:id`, and the map has no `id` (did you mean `idd`?)\n",
        "main.qwe:4: warning: `db.query`: the SQL has more than one statement: a query, or db.exec given values, runs one (db.exec of the text alone, without values, runs them all)\n",
        "main.qwe:5: error: `db.transaction`'s isolation is \"serializable\", \"repeatable_read\" or \"read_committed\", got \"serialisable\" (did you mean \"serializable\"?)\n",
        "main.qwe:6: warning: this SQL has 1 `?`, and `db.exec` is given no value\n",
        "main.qwe:7: warning: this SQL has 2 values, and `db.one` is given 3 values\n",
    ] {
        assert!(said.contains(want), "want {:?} in:\n{}", want, said);
    }
    // And as it runs, the same isolation words.
    let d = Dir::new("iso-run", &[("main.qwe", "print(db.transaction({ isolation: \"Repeatable Read\" }, () => 1))\n")]);
    let (_, _, err) = d.quillo(&["run", "--no-check", "main.qwe"], &[]);
    assert!(
        err.contains("`db.transaction`'s isolation is \"serializable\", \"repeatable_read\" or \"read_committed\", got \"Repeatable Read\" (did you mean \"repeatable_read\"?)"),
        "{}",
        err
    );
}

#[test]
fn q1670_check_passes_the_calls_that_work() {
    let d = Dir::new(
        "check-ok",
        &[(
            "main.qwe",
            r#"fn a(m) {
  db.exec("insert into u (e, f) values (?, ?)", "d@x", 1)
  db.one("select * from u where id = :id", { id: 1, other: 2 })
  db.one("select * from u where id = :id", m)
  db.query("select k from t where k ? 'a' and id = ?", 1)
  db.exec("create table a (x int); create table b (y int)")
  db.exec("insert into u (e) values (?1, ?1)", 1)
  db.query("select 1 as one")
  let r = db.transaction({ isolation: "read_committed" }, () => 1)
  return r
}
"#,
        )],
    );
    let (ok, out, err) = d.quillo(&["check", "main.qwe"], &[]);
    assert!(ok && !format!("{}{}", out, err).contains("error") && !format!("{}{}", out, err).contains("SQL"), "{}{}", out, err);
}

// ---- idempotent: the reason its table failed (Q-1671) -----------------------------------------

#[test]
fn q1671_idempotent_keeps_the_reason_its_table_failed() {
    let d = Dir::new("idem", &[("main.qwe", "db.open(\"app.db\")\nroute POST /pay = idempotent(() => repeat(\"x\", 2000000))\n")]);
    // Its answer stored by a run without a limit; read again by one whose limit it is past.
    let post = |opts: &[&str]| -> (u16, String) {
        let mut args = vec!["run", "--port", "0"];
        args.extend_from_slice(opts);
        args.push("main.qwe");
        let mut child = support::Guard::new(Command::new(bin()).args(&args).current_dir(&d.0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap());
        let mut err = std::io::BufReader::new(child.0.stderr.take().unwrap());
        let mut line = String::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        let port = loop {
            assert!(Instant::now() < deadline, "the server did not start");
            line.clear();
            assert!(std::io::BufRead::read_line(&mut err, &mut line).unwrap() > 0, "the server stopped");
            if let Some(p) = line.split("http://127.0.0.1:").nth(1) {
                break p.trim().trim_end_matches('/').parse::<u16>().unwrap();
            }
        };
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        std::io::Write::write_all(&mut s, b"POST /pay HTTP/1.1\r\nHost: localhost\r\nIdempotency-Key: k1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut resp = Vec::new();
        let _ = std::io::Read::read_to_end(&mut s, &mut resp);
        let resp = String::from_utf8_lossy(&resp).into_owned();
        let status = resp.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        // The log line of the request's error, which comes before the request's own.
        let mut log = String::new();
        while Instant::now() < deadline {
            line.clear();
            if std::io::BufRead::read_line(&mut err, &mut line).unwrap_or(0) == 0 {
                break;
            }
            log.push_str(&line);
            if line.contains("POST /pay -> ") {
                break;
            }
        }
        (status, log)
    };
    assert_eq!(post(&[]).0, 200);
    let (status, log) = post(&["--max-memory", "1MB"]);
    assert_eq!(status, 503);
    assert!(
        log.contains("main.qwe:2: could not record the Idempotency-Key: this request's value would be bigger than --max-memory allows (1MB)\n"),
        "{}",
        log
    );
}

// ---- no part of a password in a message (Q-1660, Q-1668) ---------------------------------------

// A password with an `@` left unescaped, which the driver reads into the host, and a URL with no
// `user@`, whose `me:secret` reads as a host and a port: where it was tried, and what is wrong,
// with no part of the password (FEEDBACK108.md, Q-1660 and Q-1668; branch feedback107-109).
#[test]
fn q1660_q1668_no_part_of_a_password_is_shown() {
    let src = r#"print(db.open("postgres://u:s3c@ret@127.0.0.1:1/app").error)
print(db.open("postgres://u:s3cret").error)
print(db.open("postgres://u:s3cret@127.0.0.1:1/app").error)
print(db.open("mysql://u:s3c@ret@127.0.0.1:1/app").error)
print(db.open("mysql://u:s3cret").error)
print(db.open("mysql://u:s3cret@127.0.0.1:1/app").error)
print(db.open("mysql://u:s3c#ret@127.0.0.1:47819/app").error)
print(db.open("postgres://u@[::1]:1/app").error)
print(db.open("mysql://u@[::1]:1/app").error)
"#;
    let got = printed("nopassword", src);
    assert!(got.iter().all(|l| !l.contains("s3c") && !l.contains("ret@")), "{:#?}", got);
    same(
        &got,
        &[
            // The `@` the driver read into the host, said, the password not (found in review).
            "db: cannot connect to PostgreSQL at 127.0.0.1:1 (database app): the URL's user or password has an `@`, which must be written `%40`",
            "db: the port in the PostgreSQL URL is not a number from 0 to 65535",
            "db: cannot connect to PostgreSQL at 127.0.0.1:1 (database app): connection refused: is the server running, on that port?",
            "db: cannot connect to MySQL at 127.0.0.1:1 (database app): connection refused: is the server running, on that port?",
            "db: the port in the MySQL URL is not a number from 0 to 65535",
            "db: cannot connect to MySQL at 127.0.0.1:1 (database app): connection refused: is the server running, on that port?",
            // A `#` ends the URL before its host: the port that is fine is not blamed.
            "db: the MySQL URL's user or password has a `#`, which must be written `%23`",
            // An IPv6 address as a URL writes it.
            "db: cannot connect to PostgreSQL at [::1]:1 (database app): connection refused: is the server running, on that port?",
            "db: cannot connect to MySQL at [::1]:1 (database app): connection refused: is the server running, on that port?",
        ],
    );
}

// ---- a value named only where it is surely the one refused (Q-1661) ---------------------------

// Of several rows, rows of a `select`, or an upsert, which value was refused is not known: none
// is named. One row and an `update` name it; a trigger's refusal in another table names none
// (FEEDBACK108.md, Q-1661; branch feedback107-109; found in review).
#[test]
fn q1661_a_value_is_named_only_where_it_is_surely_the_one() {
    let src = r#"db.open(":memory:")
db.exec("create table u (id integer primary key, email text unique, nick text unique, team int references u(id))")
db.exec("create table log (nick text unique)")
db.exec("pragma foreign_keys = on")
db.exec("insert into u (email, nick) values ('a', 'n1'), ('b', 'n2')")
print(db.exec("insert into u (email, nick) values (?, ?), (?, ?)", "c", "n3", "d", "n1").error)
print(db.exec("insert into u (email, nick) values ('c', 'n3'), ('d', 'n1')").error)
print(db.exec("insert into u (email, nick) select 'e', nick from u where id = ?", 1).error)
print(db.exec("insert into u (email, nick) values (?, ?) on conflict (email) do update set nick = ?", "a", "zz", "n2").error)
print(db.exec("insert into u (email, team) values (?, ?), (?, ?)", "f", 1, "g", 99).error)
print(db.exec("insert into u (id, email) values (?, ?), (?, ?)", 7, "h", 1.5, "i").error)
print(db.exec("insert into u (email, nick) values (?, ?)", "q", "n1").error)
print(db.exec("update u set nick = ? where id = ?", "n2", 1).error)
db.exec("insert into log values ('t1')")
db.exec("create trigger tr after insert on u begin insert into log values ('t1'); end")
print(db.exec("insert into u (email, nick) values (?, ?)", "w", "w1").error)
"#;
    same(
        &printed("surely", src),
        &[
            "db: UNIQUE constraint failed: u.nick",
            "db: UNIQUE constraint failed: u.nick",
            "db: UNIQUE constraint failed: u.nick",
            "db: UNIQUE constraint failed: u.nick",
            "db: FOREIGN KEY constraint failed",
            "db: datatype mismatch",
            "db: UNIQUE constraint failed: u.nick (the value \"n1\" is there already)",
            "db: UNIQUE constraint failed: u.nick (the value \"n2\" is there already)",
            "db: UNIQUE constraint failed: log.nick",
        ],
    );
}

// ---- a value past an int column's range (Q-1663) ----------------------------------------------

// Past the column's range, no `int(...)` makes it fit: the range is said (FEEDBACK108.md, Q-1663;
// branch feedback107-109; found in review). Within it, `int(...)` is the advice.
#[test]
fn q1663_a_value_past_an_int_columns_range_says_the_range() {
    let Some(pg) = support::postgres("f108r") else { return };
    let url = pg.database("f108r");
    let src = format!(
        r#"db.open("{url}")
db.exec("create table r (a int2, b int4, c int8)")
print(db.exec("insert into r (a) values (?)", 32767.5).error)
print(db.exec("insert into r (a) values (?)", 32768.0).error)
print(db.exec("insert into r (b) values (?)", 2147483648.0).error)
print(db.exec("insert into r (c) values (?)", 9223372036854775808.0).error)
print(db.exec("insert into r (c) values (?)", 100000000000000000000000000m).error)
print(db.exec("insert into r (c) values (?)", -2.5m).error)
"#
    );
    same(
        &printed("pgrange", &src),
        &[
            "db: value 1 is the float 32767.5, and a is an int column (int2): pass `int(32767.5)`, or a number",
            "db: value 1 is the float 32768.0, and a is an int column (int2): it is past int2's range, -32768 to 32767",
            "db: value 1 is the float 2147483648.0, and b is an int column (int4): it is past int4's range, -2147483648 to 2147483647",
            "db: value 1 is the float 9223372036854776000, and c is an int column (int8): it is past int8's range, -9223372036854775808 to 9223372036854775807",
            "db: value 1 is the dec 100000000000000000000000000m, and c is an int column (int8): it is past int8's range, -9223372036854775808 to 9223372036854775807",
            "db: value 1 is the dec -2.5m, and c is an int column (int8): pass `int(-2.5m)`, or a number",
        ],
    );
}
