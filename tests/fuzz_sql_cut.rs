//! SQL text that ends anywhere is read without stopping the process. `create table t (a`, a
//! text that ends at a column's name, stopped `quillo check` and a running program with
//! "index out of bounds": the reader looked for the column's type one token past the last.
//! No FEEDBACK report: found by the Fuzz run of 2026-12-09 on main (target `check`); branch
//! fuzz-lossy-type.

use quillo::sql::{self, Dialect};
use std::process::Command;

fn quillo() -> String {
    std::env::var("QUILLO_TEST_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_quillo").to_string())
}

/// Statements of every kind the reader has a rule for; each is also read cut at every
/// character, and with every one of its tokens as the last.
const TEXTS: &[&str] = &[
    "create table t (a",
    "create table t (a, b",
    "create temp table if not exists main.t (id integer primary key, price decimal, paid money, n numeric(10, 2), d dec)",
    "create table \"t\" (\"a\" numeric(1), [b] money, `c` dec)",
    "alter table t add a",
    "alter table t add column a",
    "alter table main.t add column price decimal(10, 2)",
    "insert into t (a, b) values (?, ?)",
    "insert into t values (1, 'x', ?), (2, 'y', ?)",
    "replace into t (a) values (?)",
    "update t set a = ?, b = b + 1 where id = ? and c in (?, ?) and ? <> d",
    "select a, \"b\", U&\"d\\0061t\\+000061\" uescape '!' from pg_catalog.pg_class where x = $1 and y like \"text\"",
    "select set_config('a', $1, false); select nextval('s'); select upper($2::text)",
    "do $$ begin execute 'select 1'; end $$; begin; commit; start transaction; savepoint s",
    "with x as (select 1) insert into t select * from x returning id",
    "select * from t where a = :name and b = @other and c = ?1 -- note\n/* open",
    "select 'it''s', \"q\"\"q\", `b``t`, [sq], 1.5e3, x'ff' from t where 名前 = 'Zoë 🎉'",
    "prepare p as select 1; set search_path = a; select lastval(); vacuum; create index concurrently i on t (a)",
    "",
    " ",
    "(",
    ")",
    ";",
    "?",
    "\"",
    "U&\"",
    "'",
];

fn read_all(text: &str) {
    for d in Dialect::ALL {
        let scan = sql::scan_apart(d, text);
        let _ = (scan.native(), scan.has_lists(), scan.marks().len(), scan.first_words(), scan.reads_only(), scan.reads());
        let _ = (scan.tx_control(true), scan.prepares(), scan.changes_catalog(), scan.commits_by_itself(), scan.ddl(), scan.is_empty());
        let _ = (scan.column(0), scan.column(1), scan.assigned(0), scan.values_tuple(2), scan.heads().count(), scan.signed_names().count());
        let _ = sql::column_of(d, text, 0);
        let _ = sql::column_of(d, text, 1);
        let _ = sql::given_to(d, text, "a", &["a".to_string(), "b".to_string()]);
        let _ = sql::count_said(d, text, 2, 1);
        for at in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            let _ = sql::quoted_text_at(d, text, at);
        }
    }
    let _ = (sql::foreign_call(text), sql::tx_control_everywhere(text), sql::values_for_a_list(text));
    for at in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
        let _ = sql::values_near(text, at);
    }
}

#[test]
fn a_text_cut_anywhere_is_read() {
    for text in TEXTS {
        for end in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            read_all(&text[..end]);
            // And with blanks or a comment after the cut: the last token is the same one.
            read_all(&format!("{} ", &text[..end]));
            read_all(&format!("{} -- x", &text[..end]));
        }
    }
}

#[test]
fn a_column_with_no_type_at_the_texts_end_has_none() {
    // The cases that stopped the process: the text ends at a column's name.
    for text in ["create table t (a", "create table t (a, b", "create table if not exists t (id integer, a", "alter table t add a", "alter table t add column a"] {
        let scan = sql::scan_apart(Dialect::Sqlite, text);
        assert_eq!(scan.native(), text, "{text}");
    }
    // One token on, the type is read as before.
    let warned = |text: &str| {
        let d = std::env::temp_dir().join(format!("quillo-fuzz-sql-cut-{}-{}", std::process::id(), text.len()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("main.qwe"), format!("db.exec(\"{text}\")\n")).unwrap();
        let o = Command::new(quillo()).arg("check").arg(d.join("main.qwe")).output().unwrap();
        let _ = std::fs::remove_dir_all(&d);
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(o.status.code().is_some(), "{text}: stopped by a signal: {said}");
        assert!(!said.contains("panicked"), "{text}: {said}");
        said
    };
    let cut = warned("create table t (a");
    let typed = warned("create table t (a decimal");
    let whole = warned("create table t (a decimal)");
    assert!(!cut.contains("decimal"), "{cut}");
    assert_eq!(typed.contains("decimal"), whole.contains("decimal"), "{typed}\n{whole}");
}

#[test]
fn check_and_run_say_what_the_database_says() {
    // The program the fuzzer wrote, reduced: once checked, once run on SQLite.
    let d = std::env::temp_dir().join(format!("quillo-fuzz-sql-cut-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("main.qwe"), "let r = db.exec(\"create table t (a\")\nprint(is_err(r))\n").unwrap();
    for cmd in ["check", "run"] {
        let o = Command::new(quillo()).arg(cmd).arg(d.join("main.qwe")).current_dir(&d).output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(!said.contains("panicked") && !said.contains("out of bounds"), "{cmd}: {said}");
        assert!(o.status.code().is_some(), "{cmd}: stopped by a signal: {said}");
        if cmd == "run" {
            // SQLite refuses the text; the program goes on with the error.
            assert!(said.contains("true"), "{said}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}
