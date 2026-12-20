//! FEEDBACK135 (Q-2215 to Q-2217): a migration that runs and is not written down says so, and is
//! written down whatever place the file sets; a component's table call is named as it is written;
//! a field none of a union's records has is a mistake (branch feedback135).

mod support;

use std::path::Path;
use std::process::Command;

fn quillo(d: &Path, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_quillo")).args(args).current_dir(d).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

/// What `quillo check` says of `src`, a line each.
fn check(name: &str, src: &str) -> Vec<String> {
    // A folder for each: the tests run side by side.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let d = support::temp_dir(&format!("f135-{}-{}", name, NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let (_, out, err) = quillo(&d, &["check", "main.qwe"]);
    let _ = std::fs::remove_dir_all(&d);
    (out + &err).lines().filter(|l| l.starts_with("main.qwe:") && !l.starts_with("main.qwe: ok")).map(String::from).collect()
}

// ---- Q-2215: a migration that runs and is not written down ------------------------------------

/// `db.migrate()` on `url` with the files given, run in `d`: what it printed, and its error from
/// "db.migrate: " on.
fn migrate(d: &Path, url: &str, files: &[(&str, &str)]) -> (String, String) {
    let _ = std::fs::remove_dir_all(d.join("migrations"));
    std::fs::create_dir_all(d.join("migrations")).unwrap();
    for (f, text) in files {
        std::fs::write(d.join("migrations").join(f), text).unwrap();
    }
    std::fs::write(d.join("main.qwe"), format!("db.open({:?})\nprint(db.migrate())\n", url)).unwrap();
    let (_, out, err) = quillo(d, &["run", "main.qwe"]);
    let said = err.lines().find_map(|l| l.split_once("db.migrate: ").map(|(_, r)| r.to_string())).unwrap_or_default();
    (out.trim().to_string(), said)
}

/// The text of one query on `url`.
#[cfg(any(feature = "postgres", feature = "mysql"))]
fn ask(d: &Path, url: &str, sql: &str) -> String {
    std::fs::write(d.join("ask.qwe"), format!("db.open({:?})\nprint(db.query({:?}))\n", url, sql)).unwrap();
    let (_, out, err) = quillo(d, &["run", "ask.qwe"]);
    (out + &err).trim().to_string()
}

const FIRST: (&str, &str) = ("001_a.sql", "create table a (id int);\n");
const RAN: &str = "its statements ran, but recording it in `_quillo_migrations` failed: ";

#[test]
fn a_sqlite_file_that_drops_the_record_says_what_failed() {
    let d = support::temp_dir("f135-lite");
    let (out, said) = migrate(&d, "app.db", &[FIRST, ("002_b.sql", "-- two\ncreate table b (id int);\ndrop table _quillo_migrations;\n")]);
    assert_eq!((out.as_str(), said), ("", format!("migrations/002_b.sql: {RAN}no such table: _quillo_migrations (the file was rolled back)")));
    // Rolled back it was: without its last line, the file is applied.
    let (out, said) = migrate(&d, "app.db", &[FIRST, ("002_b.sql", "-- two\ncreate table b (id int);\n")]);
    assert_eq!((out.as_str(), said.as_str()), ("[\"002_b.sql\"]", ""));
}

#[cfg(feature = "postgres")]
#[test]
fn a_postgresql_file_not_written_down_names_no_line_of_its_own() {
    let Some(pg) = support::postgres("f135-said") else { return };
    let d = support::temp_dir("f135-said");
    for (i, (last, why)) in [
        ("drop table _quillo_migrations;", "relation \"public._quillo_migrations\" does not exist (the file was rolled back) [42P01]"),
        // No place in the database's words, and a code that stays last.
        ("alter table _quillo_migrations add check (name not like '002%');", "new row for relation \"_quillo_migrations\" violates check constraint \"_quillo_migrations_name_check\""),
        ("create role f135_low; set role f135_low;", "permission denied for table _quillo_migrations (the file was rolled back) [42501]"),
    ]
    .iter()
    .enumerate()
    {
        let url = pg.database(&format!("said{i}"));
        let (out, said) = migrate(&d, &url, &[FIRST, ("002_b.sql", &format!("create table b (id int);\n{last}\n"))]);
        assert_eq!(out, "", "{last}");
        assert!(said.starts_with(&format!("migrations/002_b.sql: {RAN}{why}")), "{last}: {said}");
        assert!(!said.contains("at character") && !said.contains("002_b.sql:1"), "{said}");
        assert!(said.ends_with(']') && said.matches("(the file was rolled back)").count() == 1, "{said}");
        // The file's own failure is placed as it was.
        let (_, said) = migrate(&d, &url, &[FIRST, ("002_b.sql", "create table b (id int);\nselect 1 from nosuch;\n")]);
        assert_eq!(said, "migrations/002_b.sql:2: relation \"nosuch\" does not exist (in `select 1 from nosuch`; the file was rolled back) [42P01]");
    }
}

/// A file `pg_dump` wrote empties `search_path`, and one may set its own: each failed as it was
/// written down, whatever it held. It is written where the record is, read there by the files after
/// it, and once.
#[cfg(feature = "postgres")]
#[test]
fn a_postgresql_file_that_sets_the_search_path_is_written_down() {
    let Some(pg) = support::postgres("f135-path") else { return };
    let d = support::temp_dir("f135-path");
    let dumped = ("002_dump.sql", "select pg_catalog.set_config('search_path', '', false);\ncreate table public.b (id int);\n");
    let schema = ("003_shop.sql", "create schema shop;\nset search_path to shop;\ncreate table c (id int);\n");
    let last = ("004_d.sql", "create table public.d (id int);\n");
    let url = pg.database("dumped");
    let files = [FIRST, dumped, schema, last];
    assert_eq!(migrate(&d, &url, &files), ("[\"001_a.sql\", \"002_dump.sql\", \"003_shop.sql\", \"004_d.sql\"]".into(), String::new()));
    assert_eq!(migrate(&d, &url, &files), ("[]".into(), String::new()), "each is applied once");
    assert_eq!(ask(&d, &url, "select table_schema || '.' || table_name as t from information_schema.tables where table_name in ('_quillo_migrations', 'c') order by 1"), "[{ t: \"public._quillo_migrations\" }, { t: \"shop.c\" }]");

    // A schema with a record of its own (another program's) is not written in: the file was taken
    // as applied there, and ran again here at the next start.
    let url = pg.database("two");
    let other = "create schema other;\ncreate table other._quillo_migrations (name text primary key, sha256 text not null, applied_at text not null);\n";
    let files = [("001_o.sql", other), ("002_set.sql", "set search_path to other;\ncreate table made (id int);\n")];
    assert_eq!(migrate(&d, &url, &files).0, "[\"001_o.sql\", \"002_set.sql\"]");
    assert_eq!(ask(&d, &url, "select count(*) as n from other._quillo_migrations"), "[{ n: 0 }]");
    assert_eq!(migrate(&d, &url, &files), ("[]".into(), String::new()));

    // The program's own schema (`?schema=`), one whose name needs its quotes, holds its record.
    let url = format!("{}?schema=my-shop", pg.database("named"));
    assert_eq!(migrate(&d, &url, &[FIRST, dumped]).0, "[\"001_a.sql\", \"002_dump.sql\"]");
    assert_eq!(ask(&d, &url, "select table_schema as s from information_schema.tables where table_name = '_quillo_migrations'"), "[{ s: \"my-shop\" }]");
    assert_eq!(migrate(&d, &url, &[FIRST, dumped]), ("[]".into(), String::new()));
}

#[cfg(feature = "mysql")]
#[test]
fn a_mysql_file_that_uses_another_database_is_written_down() {
    let Some(my) = support::mariadb("f135-use") else { return };
    let d = support::temp_dir("f135-use");
    let url = my.url("f135");
    let files = [FIRST, ("002_use.sql", "create database f135_other;\nuse f135_other;\ncreate table made (id int);\n"), ("003_c.sql", "create table f135.c (id int);\n")];
    assert_eq!(migrate(&d, &url, &files), ("[\"001_a.sql\", \"002_use.sql\", \"003_c.sql\"]".into(), String::new()));
    assert_eq!(migrate(&d, &url, &files), ("[]".into(), String::new()));
    assert_eq!(ask(&d, &url, "select table_schema as s from information_schema.tables where table_name = '_quillo_migrations'"), "[{ s: \"f135\" }]");
    let (_, said) = migrate(&d, &url, &[FIRST, files[1], files[2], ("004_d.sql", "create table d (id int);\ndrop table _quillo_migrations;\n")]);
    assert_eq!(said, format!("migrations/004_d.sql: {RAN}Table 'f135._quillo_migrations' doesn't exist [42S02, 1146] (on MySQL, its schema changes before the failure stay: they commit as they run)"));
}

// ---- Q-2219: each migration file in a session as new ------------------------------------------

/// Files applied in one start leave what they leave when each is applied in its own: `files` on
/// two databases, then `sql`'s answer on both, which is `want`.
#[cfg(any(feature = "postgres", feature = "mysql"))]
fn together_and_apart(d: &Path, urls: [&str; 2], files: &[(&str, &str)], sql: &str, want: &str) {
    let all: Vec<String> = files.iter().map(|(f, _)| format!("{f:?}")).collect();
    assert_eq!(migrate(d, urls[0], files), (format!("[{}]", all.join(", ")), String::new()));
    for n in 1..=files.len() {
        assert_eq!(migrate(d, urls[1], &files[..n]), (format!("[{}]", all[n - 1]), String::new()));
    }
    for url in urls {
        assert_eq!(ask(d, url, sql), want, "{url}");
        assert_eq!(migrate(d, url, files), ("[]".into(), String::new()));
    }
}

#[cfg(feature = "postgres")]
#[test]
fn a_postgresql_file_is_not_run_in_the_session_of_the_one_before() {
    let Some(pg) = support::postgres("f135-fresh") else { return };
    let d = support::temp_dir("f135-fresh");
    let files = [
        ("001_set.sql", "create schema shop;\ncreate table seen (f text, path text, role boolean, sync text, temp boolean, prepared bigint, locks bigint);\nset search_path to shop;\nset synchronous_commit to off;\ncreate temp table notes (id int);\nprepare \"Mine\" as select 1;\nselect pg_advisory_lock(5);\ndeclare c cursor with hold for select 1;\n"),
        // What the file before set is not there; its names are free.
        ("002_tags.sql", "create table tags (id int);\nprepare \"Mine\" as select 2;\ncreate temp table notes (other int);\nset role pg_monitor;\nreset role;\ninsert into public.seen select '2', current_schema(), current_user = session_user, current_setting('synchronous_commit'), to_regclass('pg_temp.notes') is not null, (select count(*) from pg_prepared_statements where from_sql), (select count(*) from pg_locks where locktype = 'advisory' and objid = 5 and pid = pg_backend_pid());\n"),
        ("003_seen.sql", "insert into seen select '3', current_schema(), current_user = session_user, current_setting('synchronous_commit'), to_regclass('pg_temp.notes') is not null, (select count(*) from pg_prepared_statements where from_sql), (select count(*) from pg_locks where locktype = 'advisory' and objid = 5 and pid = pg_backend_pid());\n"),
    ];
    together_and_apart(
        &d,
        [&pg.database("one"), &pg.database("each")],
        &files,
        "select f || ' ' || path || ' ' || role || ' ' || sync || ' ' || temp || ' ' || prepared || ' ' || locks as s from seen union all select table_schema || '.tags' from information_schema.tables where table_name = 'tags' order by 1",
        "[{ s: \"2 public true on true 1 0\" }, { s: \"3 public true on false 0 0\" }, { s: \"public.tags\" }]",
    );
    // The program's own schema is each file's again.
    let urls = [format!("{}?schema=app", pg.database("named")), format!("{}?schema=app", pg.database("named_each"))];
    together_and_apart(
        &d,
        [&urls[0], &urls[1]],
        &[("001_set.sql", "set search_path to public;\ncreate table a (id int);\n"), ("002_b.sql", "create table b (id int);\n")],
        "select table_schema || '.' || table_name as t from information_schema.tables where table_name in ('a', 'b') order by 1",
        "[{ t: \"app.b\" }, { t: \"public.a\" }]",
    );
}

/// The lock goes with each session: servers starting at once apply each file once, in order, and
/// none is told that another's file came late.
#[cfg(any(feature = "postgres", feature = "mysql"))]
fn four_at_once(d: &Path, url: &str, order: &str) {
    let files: Vec<(String, String)> = (1..=12).map(|i| (format!("{i:03}_t.sql"), if i == 1 { "create table ran (n int);\ninsert into ran values (1);\n".into() } else { format!("create table t{i} (id int);\ninsert into ran select count(*) + 1 from ran;\n") })).collect();
    std::fs::create_dir_all(d.join("migrations")).unwrap();
    for (f, text) in &files {
        std::fs::write(d.join("migrations").join(f), text).unwrap();
    }
    std::fs::write(d.join("main.qwe"), format!("db.open({url:?})\nprint(db.migrate())\n")).unwrap();
    let started: Vec<_> = (0..4).map(|_| Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe"]).current_dir(d).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap()).collect();
    let mut ran = Vec::new();
    for c in started {
        let o = c.wait_with_output().unwrap();
        let (out, err) = (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned());
        assert!(o.status.success() && !err.contains("warning"), "{out}{err}");
        ran.extend(out.split('"').filter(|s| s.ends_with(".sql")).map(String::from));
    }
    ran.sort();
    assert_eq!(ran, files.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>(), "each once, by one of them");
    assert_eq!(ask(d, url, order), "[{ n: 12, last: 12 }]");
}

#[cfg(feature = "postgres")]
#[test]
fn postgresql_servers_starting_at_once_apply_each_file_once() {
    let Some(pg) = support::postgres("f135-four") else { return };
    let d = support::temp_dir("f135-four");
    four_at_once(&d, &pg.database("four"), "select count(distinct n) as n, max(n) as last from ran");
}

#[cfg(feature = "mysql")]
#[test]
fn a_mysql_file_is_not_run_in_the_session_of_the_one_before() {
    let Some(my) = support::mariadb("f135-fresh") else { return };
    let d = support::temp_dir("f135-fresh-my");
    four_at_once(&d, &my.url("four"), "select count(distinct n) as n, max(n) as last from ran");
    for (n, db) in ["one", "each"].iter().enumerate() {
        let files = [
            ("001_set.sql".to_string(), format!("create database shop{n};\nuse shop{n};\nset @mine = 5;\nset session sql_mode = '';\ncreate temporary table notes (id int);\ncreate table made (id int);\n")),
            ("002_tags.sql".to_string(), "create table tags (id int);\ncreate temporary table notes (other int);\ncreate table seen as select database() as d, @mine as mine, @@session.sql_mode = '' as blank;\n".to_string()),
        ];
        let files: Vec<(&str, &str)> = files.iter().map(|(f, t)| (f.as_str(), t.as_str())).collect();
        // In one start, then each in its own.
        if n == 0 {
            assert_eq!(migrate(&d, &my.url(db), &files), ("[\"001_set.sql\", \"002_tags.sql\"]".into(), String::new()));
        } else {
            assert_eq!(migrate(&d, &my.url(db), &files[..1]).0, "[\"001_set.sql\"]");
            assert_eq!(migrate(&d, &my.url(db), &files), ("[\"002_tags.sql\"]".into(), String::new()));
        }
        assert_eq!(ask(&d, &my.url(db), "select * from seen"), format!("[{{ d: \"{db}\", mine: null, blank: 0 }}]"));
        assert_eq!(ask(&d, &my.url(db), &format!("select table_schema as s from information_schema.tables where table_name = 'tags' and table_schema in ('{db}', 'shop{n}')")), format!("[{{ s: \"{db}\" }}]"));
    }
}

/// Nor what a migration's last file uses (Q-2220).
#[cfg(feature = "mysql")]
#[test]
fn a_statement_that_uses_another_database_is_not_the_next_requests() {
    let Some(my) = support::mariadb("f135-home") else { return };
    let d = support::temp_dir("f135-home");
    // One connection: what is left on it is the next statement's.
    let link = |db: &str| format!("{}?pool_min=1&pool_max=1", my.url(db));
    let url = link("home`s");
    let run = |body: &str| {
        std::fs::write(d.join("main.qwe"), format!("db.open({url:?})\nfn at() = str(db.one(\"select database() as d\").d)\n{body}")).unwrap();
        let (ok, out, err) = quillo(&d, &["run", "main.qwe"]);
        assert!(ok, "{body}\n{out}{err}");
        out.trim().to_string()
    };
    std::fs::create_dir_all(d.join("migrations")).unwrap();
    std::fs::write(d.join("migrations/001_use.sql"), "create database away;\nuse away;\ncreate table t (id int, who text);\n").unwrap();
    assert_eq!(run("print(db.migrate())\nprint(at())\nprint(at())\n"), "[\"001_use.sql\"]\nhome`s\nhome`s");
    for sql in ["use away", "USE `away`", "/*!use away */", "select 1; use away;"] {
        // Alone it would do nothing, and what follows write elsewhere than it says.
        for how in ["exec", "query"] {
            assert_eq!(run(&format!("let r = db.{how}({sql:?})\nprint(is_err(r) && contains(r.message, \"so `use` does not reach the next statement\"))\nprint(at())\n")), "true\nhome`s", "{how} {sql}");
        }
        assert_eq!(run(&format!("let _ = db.transaction(() => db.exec({sql:?}))\nprint(at())\nprint(at())\n")), "home`s\nhome`s", "{sql}");
    }
    for sql in ["use away; insert into t values (1, 'a')", "execute immediate 'use away'"] {
        assert_eq!(run(&format!("db.exec({sql:?})?\nprint(at())\nprint(at())\n")), "home`s\nhome`s", "{sql}");
    }
    assert_eq!(run("print(db.one(\"select count(*) as n from away.t\").n)\n"), "1");
    // In its transaction it holds, as it did.
    assert_eq!(run("print(db.transaction(() => {\n    db.exec(\"use away\")?\n    return at()\n}))\nprint(at())\n"), "away\nhome`s");
    // A URL that names no database has none to go back to: the next statement is in none.
    let none = link("");
    std::fs::write(d.join("none.qwe"), format!("db.open({none:?})\nfn at() = str(db.one(\"select database() as d\").d)\nprint(at())\ndb.exec(\"use away; select 1\")?\nprint(at())\nlet _ = db.transaction(() => db.exec(\"use away\"))\nprint(at())\ndb.exec(\"create database if not exists away\")?\nprint(at())\n")).unwrap();
    let (ok, out, err) = quillo(&d, &["run", "none.qwe"]);
    assert!(ok, "{out}{err}");
    assert_eq!(out.trim(), "null\nnull\nnull\nnull");
    // Its database gone, a connection in another is closed and not left there; one in none makes
    // it again, and is in it.
    assert_eq!(run("db.exec(\"use away; drop database `home``s`\")?\nlet r = db.one(\"select database() as d\")\nprint(is_err(r) && contains(r.message, \"Unknown database\"))\n"), "true");
    let server = my.url("away");
    assert!(ask(&d, &server, "select 1 as n").contains("n: 1"));
    std::fs::write(d.join("make.qwe"), format!("db.open({server:?})\ndb.exec(\"create database `home``s`\")?\n")).unwrap();
    assert!(quillo(&d, &["run", "make.qwe"]).0);
    assert_eq!(run("db.exec(\"drop database `home``s`\")?\ndb.exec(\"create database `home``s`\")?\nprint(at())\n"), "home`s");
}

// ---- Q-2216: a component's table call, as it is written ---------------------------------------

const NOTES: &str = "type Note = { id: int, owner: int, text: str }
db.open(\":memory:\")
db.exec(\"create table notes (id integer primary key, owner int, text text)\")
table notes: Note { read: all, write: all }
";

#[test]
fn a_components_table_call_the_page_may_not_make_is_an_error_in_its_own_name() {
    let page = |state: &str, with: &str| format!("{NOTES}component Shows() {{\n    state n = {state}\n    <p>{{str(n)}}</p>\n}}\nroute GET / {with} = <main><Shows/></main>\n");
    for (state, call) in [("notes.count()", "count"), ("notes.where({ owner: 1 })", "where"), ("live(notes.where({ owner: 1 }))", "where"), ("notes.find(1)", "find")] {
        let said = check("effect", &page(state, "with time"));
        assert_eq!(said.len(), 1, "{state}: {said:?}");
        assert!(said[0].starts_with(&format!("main.qwe:9: error: `notes.{call}` needs the db effect, but `route GET /` is declared `with time`: <Shows> calls it in `state n` (line 6)")), "{said:?}");
        assert_eq!(check("effect", &page(state, "with db")), [] as [&str; 0]);
        assert_eq!(check("effect", &page(state, "")), [] as [&str; 0]);
    }
    // Made only by a click, it needs nothing of the page's route.
    let click = format!("{NOTES}component Adds() {{\n    <button onclick={{() => notes.insert({{ text: \"x\" }})}}>Add</button>\n}}\nroute GET / with time = <main><Adds/></main>\n");
    assert_eq!(check("click", &click), [] as [&str; 0]);
    // Where the component is shown on a condition, it is a warning still.
    let maybe = page("notes.count()", "with time").replace("= <main><Shows/></main>", "= <main>{request.query.all == \"1\" ? <Shows/> : \"\"}</main>");
    let said = check("maybe", &maybe);
    assert!(said.len() == 1 && said[0].starts_with("main.qwe:9: warning: `notes.count` needs the db effect, but "), "{said:?}");
    // A function that makes the call is said with it.
    let through = format!("{NOTES}server fn how_many() = notes.count()\ncomponent Shows() {{\n    state n = how_many()\n    <p>{{n}}</p>\n}}\nroute GET / with time = <main><Shows/></main>\n");
    assert!(check("through", &through)[0].contains("`how_many` needs the db effect (it calls `notes.count`), but "));
}

/// The log too: it said `db.table_read`, in `__notes_count_93e73eef53c54f2c`.
#[test]
fn the_log_names_the_call_as_it_is_written() {
    let d = support::temp_dir("f135-log");
    std::fs::write(
        d.join("main.qwe"),
        format!("{NOTES}component Shows() {{\n    state n = notes.count()\n    <p>{{str(n)}}</p>\n}}\nroute GET / with time = <main><Shows/></main>\nroute POST /add with time = notes.insert({{ owner: 1, text: \"x\" }})\nroute GET /sql with time = db.query(\"select 1\")\n"),
    )
    .unwrap();
    let log = d.join("log.txt");
    let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--no-check", "main.qwe", "--port", "0"])
        .current_dir(&d)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let port = support::port_in_log(&mut child, &log, std::time::Duration::from_secs(60));
    let _guard = support::Guard::new(child);
    for (method, path) in [("GET", "/"), ("POST", "/add"), ("GET", "/sql")] {
        let r = support::send(port, method, path, &[], "");
        assert_eq!((r.status, r.body.trim_end()), (500, "internal error"), "{path}");
    }
    let said = std::fs::read_to_string(&log).unwrap();
    assert!(said.contains("`notes.count` needs the db effect, but `route GET /` is declared `with time`"), "{said}");
    assert!(said.contains("\n  in notes.count, called at main.qwe:6"), "{said}");
    assert!(said.contains("`notes.insert` needs the db effect, but `route POST /add` is declared `with time`"), "{said}");
    assert!(said.contains("`db.query` needs the db effect"), "{said}");
    assert!(!said.contains("table_read") && !said.contains("table_write") && !said.contains("__notes_"), "{said}");
}

// ---- Q-2217: a field none of a union's records has --------------------------------------------

const PETS: &str = "type Cat = { kind: \"cat\", name: str, lives: int }
type Dog = { kind: \"dog\", name: str, tricks: int }
type Pet = Cat | Dog
type Fish = { kind: \"fish\", fins: int }
type Any = Pet | Fish
type Home = { pet: Pet, all: list<Pet> }
";

fn pets(body: &str) -> Vec<String> {
    check("pets", &format!("{PETS}{body}\n"))
}

#[test]
fn a_field_no_record_of_a_union_has_is_an_error() {
    for (body, want) in [
        ("fn f(p: Pet) { return p.nmae }", "main.qwe:7: error: `p` (a Pet) has no field `nmae` in any of its records (did you mean `name`?)"),
        ("fn f(p: Cat | Dog) { return p.nmae }", "`p` has no field `nmae` in any of its records (did you mean `name`?)"),
        ("fn f(p: Pet?) { return p.nmae }", "has no field `nmae` in any"),
        // Asked which it is or not, none has it.
        ("fn f(p: Pet) { return p.kind == \"cat\" ? p.livs : 0 }", "has no field `livs` in any of its records (did you mean `lives`?)"),
        ("fn f(p: Pet) { return p.colour }", "has no field `colour` in any of its records (they have kind, lives, name, tricks)"),
        // A union in a union.
        ("fn f(p: Any) { return p.nmae }", "`p` (an Any) has no field `nmae` in any of its records (did you mean `name`?)"),
        ("fn f(p: Pet | Fish) { return p.finz }", "has no field `finz` in any of its records (did you mean `fins`?)"),
        // From a list, a loop, a lambda, a field, a variable, what a function gives.
        ("fn f(ps: list<Pet>) { for p in ps { print(p.nmae) } }", "`p` has no field `nmae` in any"),
        ("fn f(ps: list<Pet>) { return ps | map((p) => p.nmae) }", "`p` has no field `nmae` in any"),
        ("fn f(ps: list<Pet>) { return ps[0].nmae }", "`ps[0]` has no field `nmae` in any"),
        ("fn f(h: Home) { return h.pet.nmae }", "`h.pet` has no field `nmae` in any"),
        ("fn f(h: Home) { let p = first(h.all)\n return p ? p.nmae : \"\" }", "`p` has no field `nmae` in any"),
        ("fn g() -> Pet { return { kind: \"cat\", name: \"T\", lives: 9 } }\nprint(g().nmae)", "a Pet (from `g()`) has no field `nmae` in any"),
        ("component C(p: Pet) {\n    <p>{p.nmae}</p>\n}\nroute GET / = <C p={{ kind: \"cat\", name: \"T\", lives: 9 }}/>", "`p` (a Pet) has no field `nmae` in any"),
    ] {
        let said = pets(body);
        assert!(said.iter().any(|l| l.contains(want) && l.contains(": error: ")), "{body}\nwanted: {want}\n{said:?}");
        assert_eq!(said.iter().filter(|l| l.contains("has no field")).count(), 1, "once: {body}\n{said:?}");
    }
}

#[test]
fn what_is_not_known_to_be_one_of_the_records_is_let_be() {
    for body in [
        // Fields some or all have, and what every map has.
        "fn f(p: Pet) { return p.name + p.kind }",
        "fn f(p: Pet) { return p.kind == \"cat\" ? p.lives : p.tricks }",
        "fn f(p: Pet) { return [p.len, p.keys, p.values] }",
        "fn f(p: Any) { return p.kind == \"fish\" ? p.fins : 0 }",
        // Anything else besides.
        "fn f(p: Pet | map) { return p.nmae }",
        "fn f(p: any) { return p.nmae }",
        "fn f(p: Cat | map) { return p.nmae }",
        "type Tom = Cat\nfn f(p: Tom | map) { return p.nmae }",
        "fn f(p: Cat | money) { return p.amount }",
        "type Loose = Cat | map\nfn f(p: Loose | Fish) { return p.nmae }",
        "fn f(ps: list<Cat | map>) { return ps[0].nmae }",
        // A map made of one, with more in it, or given another value.
        "fn f(p: Pet) { return set(p, \"nmae\", 1).nmae }",
        "fn f(p: Pet) { return merge(p, { nmae: 1 }).nmae }",
        "fn f(p: Pet) { return { ...p, nmae: 1 }.nmae }",
        "fn f(p: Pet) { let q = p\n q = { nmae: 1 }\n return q.nmae }",
        "fn f(ps: list<Pet>) { return (ps + [{ nmae: 1 }]) | map((p) => p.nmae) }",
        "fn f(ps: list<Pet>) { return push(ps, { nmae: 1 }) | map((p) => p.nmae) }",
        // Its own name is another's.
        "fn f(p: Pet) { return [{ nmae: 1 }] | map((p) => p.nmae) }",
    ] {
        let said = pets(body);
        assert!(!said.iter().any(|l| l.contains("has no field")), "{body}\n{said:?}");
    }
    // A record alone, or with text or null, is held to its fields as it was (Q-2218).
    for body in ["fn f(p: Cat) { return p.nmae }", "fn f(p: Cat?) { return p.nmae }", "type Tom = Cat\nfn f(p: Tom) { return p.nmae }"] {
        assert!(pets(body).iter().any(|l| l.contains("has no field `nmae` (did you mean `name`?)")), "{body}: {:?}", pets(body));
    }
    // A call that may fail: what an error holds may be read, and a wrong name may not.
    let call = |field: &str| pets(&format!("server fn load() -> Pet {{ return {{ kind: \"cat\", name: \"T\", lives: 9 }} }}\ncomponent C() {{\n    state said = \"\"\n    <button onclick={{() => {{ let r = load()\n said = str(r.{field}) }}}}>{{said}}</button>\n}}\nroute GET / = <C/>"));
    for field in ["error", "message", "name"] {
        assert!(!call(field).iter().any(|l| l.contains("has no field")), "{field}: {:?}", call(field));
    }
    assert!(call("nmae").iter().any(|l| l.contains("has no field `nmae` in any of its records")), "{:?}", call("nmae"));
}

/// A union of records is a map whose fields are not known to all else that asks: one less another may
/// be money, as it was.
#[test]
fn a_union_of_records_is_any_map_to_the_rest_of_the_check() {
    assert_eq!(pets("fn f(a: Pet, b: Pet) { return a - b }"), [] as [&str; 0]);
    assert_eq!(pets("fn f(a: Pet, b: money) { return b - a }"), [] as [&str; 0]);
}

/// Past the size a confined check keeps (code from a program's users), a union's fields are not
/// known, and nothing is said; a smaller one is held to them there too.
#[test]
fn a_union_too_large_for_a_confined_check_is_let_be() {
    let said = |fields: usize| {
        let rec = |n: &str, k: &str| format!("type {n} = {{ kind: \"{k}\", {} }}\n", (0..fields).map(|i| format!("{k}{i}: int")).collect::<Vec<_>>().join(", "));
        let d = support::temp_dir(&format!("f135-confined-{fields}"));
        std::fs::write(d.join("main.qwe"), format!("{}{}fn f(p: Aa | Bb) {{ return p.nmae }}\n", rec("Aa", "a"), rec("Bb", "b"))).unwrap();
        let mut o = quillo::check::Options::default();
        o.confined = true;
        let a = quillo::check::check_file_opts(&d.join("main.qwe"), Default::default(), o);
        a.diagnostics.iter().filter(|x| x.message.contains("has no field `nmae`")).count()
    };
    assert_eq!((said(10), said(6000)), (1, 0));
}

/// A union of many records, and one that holds itself, are read once each.
#[test]
fn a_large_union_and_one_of_itself_are_read() {
    let many: String = (0..300).map(|i| format!("type Rec{i} = {{ kind: \"k{i}\", f{i}: int }}\n")).collect();
    let all = (0..300).map(|i| format!("Rec{i}")).collect::<Vec<_>>().join(" | ");
    let said = check("many", &format!("{many}type All = {all}\nfn f(a: All) {{ return [a.f0, a.f299, a.f300] }}\n"));
    assert_eq!(said.iter().filter(|l| l.contains("has no field `f300` in any of its records")).count(), 1, "{said:?}");
    assert!(!said.iter().any(|l| l.contains("has no field `f299`") || l.contains("has no field `f0`")), "{said:?}");
    let tree = "type Leaf = { kind: \"leaf\", n: int }\ntype Node = { kind: \"node\", left: Tree, right: Tree }\ntype Tree = Leaf | Node\n";
    assert!(check("tree", &format!("{tree}fn f(t: Tree) {{ return t.lefft }}\n")).iter().any(|l| l.contains("has no field `lefft` in any of its records (did you mean `left`?)")));
    assert_eq!(check("tree", &format!("{tree}fn f(t: Tree) -> int {{ return match t {{\n Leaf as l => l.n\n Node as n => f(n.left) + f(n.right)\n}} }}\n")), [] as [&str; 0]);
}
