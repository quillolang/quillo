//! FEEDBACK137.md (GitHub issue 26): encrypted SQLite databases. Q-2256: SQLCipher's key pragmas,
//! which SQLite ignores without SQLCipher, are refused, so no program believes its file encrypted.

mod support;

use quillo::Interp;
use std::path::{Path, PathBuf};

fn dir(name: &str) -> PathBuf {
    support::temp_dir(&format!("feedback137-{}", name))
}

fn load(d: &Path, src: &str) -> Interp {
    let mut it = Interp::new(d);
    it.load_source(src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

fn eval(it: &mut Interp, e: &str) -> String {
    it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap();
    match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
        Err(_) => "returned".into(),
    }
}

fn plain_file(p: &Path) -> bool {
    std::fs::read(p).is_ok_and(|b| b.starts_with(b"SQLite format 3\0"))
}

/// The pragmas that set a key, in each spelling SQLite reads as theirs.
const SET: &[&str] = &[
    "pragma key = 'right'",
    "PRAGMA KEY = 'right'",
    "pragma Key='right'",
    "pragma key('right')",
    "pragma main.key = 'right'",
    "pragma \"key\" = 'right'",
    "pragma [key] = 'right'",
    "pragma hexkey = '00112233'",
    "pragma textkey = 'right'",
    "pragma key = ''",
    "pragma key = 'ключ 🔑'",
];

/// Those that change one.
const CHANGE: &[&str] = &["pragma rekey = 'new'", "pragma REKEY = 'new'", "pragma hexrekey = '00112233'", "pragma textrekey = 'new'"];

#[test]
#[cfg(not(feature = "sqlcipher"))]
fn every_key_pragma_is_refused_and_the_file_stays_plain() {
    let d = dir("pragma-key");
    let mut it = load(&d, "db.open(\"app.db\")\ndb.exec(\"create table t (s text)\")\n");
    for sql in SET.iter().chain(CHANGE) {
        for call in ["db.exec", "db.query"] {
            let got = eval(&mut it, &format!("{}({:?})", call, sql));
            assert!(got.starts_with("err(\"db: `pragma ") && got.contains("would do nothing: this Quillo is built without SQLCipher"), "{} {}: {}", call, sql, got);
            assert!(got.contains("--features sqlcipher") && got.contains("passphrase"), "says what does encrypt: {}", got);
            assert!(!got.contains("right") && !got.contains("new") && !got.contains("ключ"), "the key is not in the error: {}", got);
        }
    }
    // Named as the program named it, in small letters.
    assert!(eval(&mut it, "db.exec(\"PRAGMA HEXREKEY = 'x'\")").contains("`pragma hexrekey`"));
    // The rest of a batch after it does not run, and what came before did.
    let got = eval(&mut it, "db.exec(\"insert into t values ('before'); pragma key = 'right'; insert into t values ('after')\")");
    assert!(got.contains("would do nothing"), "{}", got);
    assert_eq!(eval(&mut it, "db.query(\"select s from t\").map(r => r.s)"), r#"["before"]"#);
    // The database works on, unencrypted, which the error said.
    assert!(!eval(&mut it, "db.exec(\"insert into t values ('x')\")").starts_with("err("));
    assert!(plain_file(&d.join("app.db")));
}

#[test]
#[cfg(not(feature = "sqlcipher"))]
fn a_key_pragma_is_refused_on_a_database_in_memory_and_one_connected() {
    let d = dir("pragma-key-other");
    let mut it = load(&d, "db.open(\":memory:\")\nlet other = db.connect(\"other.db\")\n");
    assert!(eval(&mut it, "db.exec(\"pragma key = 'right'\")").contains("would do nothing"));
    assert!(eval(&mut it, "other.exec(\"pragma key = 'right'\")").contains("would do nothing"));
    assert!(eval(&mut it, "other.query(\"pragma rekey = 'right'\")").contains("would do nothing"));
}

#[test]
fn other_pragmas_and_names_like_key_still_run() {
    let d = dir("pragma-other");
    let mut it = load(&d, "db.open(\"app.db\")\ndb.exec(\"create table key (key text)\")\n");
    // Pragmas near the key's names, a table and a column named key, and SQLCipher's other pragmas,
    // which without it SQLite answers with no rows.
    assert!(!eval(&mut it, "db.exec(\"pragma user_version = 7\")").starts_with("err("));
    assert_eq!(eval(&mut it, "db.one(\"pragma user_version\").user_version"), "7");
    assert_eq!(eval(&mut it, "len(db.query(\"pragma table_info(key)\"))"), "1");
    for sql in ["pragma keys", "pragma keyx = 1", "pragma ke", "pragma rekeys", "pragma kéy = 'x'", "pragma foreign_key_list(key)"] {
        let got = eval(&mut it, &format!("db.query({:?})", sql));
        assert!(!got.starts_with("err("), "{}: {}", sql, got);
    }
    #[cfg(not(feature = "sqlcipher"))]
    assert_eq!(eval(&mut it, "db.query(\"pragma cipher_version\")"), "[]");
    assert!(!eval(&mut it, "db.exec(\"insert into key (key) values ('k')\")").starts_with("err("));
    assert_eq!(eval(&mut it, "db.one(\"select count(*) as n from key where key = 'k'\").n"), "1");
}
