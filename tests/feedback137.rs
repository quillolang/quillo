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

/// Those that change one, which SQLCipher takes on a database opened with its passphrase.
#[cfg_attr(feature = "sqlcipher", allow(dead_code))]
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

// Q-2255: `db.open(path, { passphrase })`.

/// What a program sees of a call that stops it, or of a value it gets.
fn tried(it: &mut Interp, e: &str) -> String {
    eval(it, e)
}

#[test]
#[cfg(not(feature = "sqlcipher"))]
fn a_passphrase_stops_a_build_without_sqlcipher_and_no_file_is_made() {
    let d = dir("no-cipher");
    let mut it = Interp::new(&d);
    for call in [
        "db.open(\"secure.db\", { passphrase: \"right\" })",
        "db.connect(\"secure.db\", { passphrase: \"right\" })",
        "db.open(\"t/{tenant}.db\", { passphrase: \"right\" })",
        "db.open(\":memory:\", { passphrase: \"right\" })",
        // Each of these too: what was asked was an encrypted file.
        "db.open(\"secure.db\", { passphrase: null })",
        "db.open(\"secure.db\", { passphrase: \"\" })",
        "db.open(\"secure.db\", { passphrase: 7 })",
        "db.open(\"secure.db\", { raw: true, passphrase: \"right\" })",
    ] {
        let got = tried(&mut it, call);
        let f = if call.starts_with("db.connect") { "db.connect" } else { "db.open" };
        assert_eq!(
            got,
            format!("ERROR: `{}`'s `passphrase` needs a Quillo built with SQLCipher (`cargo build --release --features sqlcipher`): this one cannot encrypt a database, and would open it unencrypted", f),
            "{}",
            call
        );
    }
    assert!(!d.join("secure.db").exists() && !d.join("t").exists(), "nothing was made");
    // A declared database stops the program as it loads.
    let e = Interp::new(&d).load_source("database vault = \"vault.db\", { passphrase: \"right\" }\n", "app.qwe").err().map(|e| e.to_string()).unwrap_or_default();
    assert!(e.contains("app.qwe:1: `database vault`'s `passphrase` needs a Quillo built with SQLCipher"), "{}", e);
    assert!(!d.join("vault.db").exists());
    // Another option is named with the three it has.
    assert!(tried(&mut it, "db.open(\"secure.db\", { password: \"right\" })").contains("has no option `password` (replicas, raw, passphrase)"));
}

#[cfg(feature = "sqlcipher")]
mod cipher {
    use super::*;

    fn contains(p: &Path, what: &[u8]) -> bool {
        std::fs::read(p).is_ok_and(|b| b.windows(what.len()).any(|w| w == what))
    }

    #[test]
    fn a_database_opened_with_a_passphrase_is_encrypted_and_opens_again_with_it() {
        let d = dir("cipher-roundtrip");
        let mut it = load(&d, "db.open(\"secure.db\", { passphrase: \"right horse\" })\ndb.exec(\"create table t (s text)\")\ndb.exec(\"insert into t values ('FINDME-SECRET')\")\n");
        // While open: the database and its write-ahead log.
        assert!(!plain_file(&d.join("secure.db")) && !contains(&d.join("secure.db"), b"FINDME-SECRET") && !contains(&d.join("secure.db-wal"), b"FINDME-SECRET"));
        // A copy is encrypted with the same key.
        // A path in SQL counts from the process's folder (USERGUIDE.md), so this one is whole.
        let copy = d.join("copy.db");
        assert_eq!(tried(&mut it, &format!("db.exec(\"vacuum into '{}'\")", copy.display())), "{ changes: 0, last_id: null }");
        assert!(!plain_file(&d.join("copy.db")) && !contains(&d.join("copy.db"), b"FINDME-SECRET"));
        // A key changed with `rekey`, on a database opened with its passphrase.
        drop(it);
        let mut it = load(&d, "db.open(\"copy.db\", { passphrase: \"right horse\" })\n");
        assert_eq!(tried(&mut it, "is_err(db.exec(\"pragma rekey = 'another'\"))"), "false");
        assert_eq!(tried(&mut it, "db.one(\"select s from t\").s"), r#""FINDME-SECRET""#);
        drop(it);
        let mut it = load(&d, "db.open(\"copy.db\", { passphrase: \"another\" })\n");
        assert_eq!(tried(&mut it, "db.one(\"select s from t\").s"), r#""FINDME-SECRET""#);
        drop(it);
        let mut it = load(&d, "db.open(\"secure.db\", { passphrase: \"right horse\" })\n");
        assert_eq!(tried(&mut it, "db.one(\"select s from t\").s"), r#""FINDME-SECRET""#);
        // Key pragmas are refused here too: the file was read as it opened.
        for sql in SET {
            let got = tried(&mut it, &format!("db.exec({:?})", sql));
            assert!(got.contains("comes too late: the database is read as it opens") && got.contains("passphrase: ..."), "{}: {}", sql, got);
            assert!(!got.contains("right") && !got.contains("ключ"), "{}", got);
        }
        assert_eq!(tried(&mut it, "db.one(\"select s from t\").s"), r#""FINDME-SECRET""#, "the key is as it was");
    }

    #[test]
    fn a_wrong_passphrase_none_or_one_for_a_plain_file_is_said_without_the_passphrase() {
        let d = dir("cipher-wrong");
        drop(load(&d, "db.open(\"secure.db\", { passphrase: \"right\" })\ndb.exec(\"create table t (s text)\")\ndb.open(\"plain.db\")\ndb.exec(\"create table t (s text)\")\n"));
        assert!(plain_file(&d.join("plain.db")) && !plain_file(&d.join("secure.db")));
        let mut it = Interp::new(&d);
        let wrong = tried(&mut it, "db.open(\"secure.db\", { passphrase: \"wrong guess\" })");
        assert_eq!(wrong, r#"err("db: secure.db: the passphrase is wrong, or the file is not an encrypted database (one not encrypted opens without a passphrase)")"#);
        assert_eq!(tried(&mut it, "db.open(\"secure.db\")"), r#"err("db: secure.db is not a SQLite database, or is encrypted and needs its passphrase: db.open(path, { passphrase: ... })")"#);
        assert!(tried(&mut it, "db.open(\"plain.db\", { passphrase: \"right\" })").contains("plain.db: the passphrase is wrong, or the file is not an encrypted database"));
        // Nothing was changed by the tries: each opens as it was made.
        assert_eq!(tried(&mut it, "is_err(db.open(\"secure.db\", { passphrase: \"right\" }))"), "false");
        assert_eq!(tried(&mut it, "is_err(db.open(\"plain.db\"))"), "false");
        assert!(plain_file(&d.join("plain.db")));
    }

    #[test]
    fn a_passphrase_that_cannot_encrypt_stops_the_program_before_any_file_is_made() {
        let d = dir("cipher-bad");
        let mut it = Interp::new(&d);
        for (opts, why) in [
            ("{ passphrase: null }", "`db.open`'s `passphrase` is null (`env(...)` is null where the variable is not set): the database is not opened unencrypted"),
            ("{ passphrase: env(\"FEEDBACK137_NOT_SET\") }", "`db.open`'s `passphrase` is null"),
            ("{ passphrase: \"\" }", "`db.open`'s `passphrase` is empty: the database is not opened unencrypted"),
            ("{ passphrase: 7 }", "`db.open`'s `passphrase` is text, got int"),
            ("{ passphrase: [\"right\"] }", "`db.open`'s `passphrase` is text, got list"),
            ("{ passphrase: repeat(\"é\", 524288) + \"x\" }", "`db.open`'s `passphrase` is longer than 1 MiB (1048577 bytes)"),
        ] {
            let got = tried(&mut it, &format!("db.open(\"secure.db\", {})", opts));
            assert!(got.starts_with(&format!("ERROR: {}", why)), "{}: {}", opts, got);
        }
        assert!(!d.join("secure.db").exists());
        // A server's database: refused, its URL's password not said, nor the passphrase.
        for url in ["postgres://u:pw-secret@127.0.0.1:1/app", "mysql://u:pw-secret@127.0.0.1:1/app"] {
            let got = tried(&mut it, &format!("db.open({:?}, {{ passphrase: \"right\" }})", url));
            assert!(got.contains("a passphrase encrypts a SQLite file; PostgreSQL and MySQL encrypt on their server"), "{}", got);
            assert!(!got.contains("pw-secret") && !got.contains("right"), "{}", got);
        }
    }

    #[test]
    fn unicode_long_and_one_byte_passphrases_each_open_only_their_file() {
        let d = dir("cipher-edges");
        // 1 MiB is the most: in bytes, so in two-byte letters it is half as many.
        let long = "é".repeat(1 << 19);
        for (file, key) in [("u.db", "пароль 🔑 مرور"), ("long.db", long.as_str()), ("one.db", "a")] {
            drop(load(&d, &format!("db.open({:?}, {{ passphrase: {:?} }})\ndb.exec(\"create table t (s text)\")\ndb.exec(\"insert into t values ('ok')\")\n", file, key)));
            let mut it = Interp::new(&d);
            assert_eq!(tried(&mut it, &format!("db.open({:?}, {{ passphrase: {:?} }})\ndb.one(\"select s from t\").s", file, key)), r#""ok""#, "{}", file);
            // One letter off is another key: the last, so the longest stays within 1 MiB.
            let off = format!("{}!", &key[..key.len() - key.chars().last().unwrap().len_utf8()]);
            assert!(tried(&mut it, &format!("db.open({:?}, {{ passphrase: {:?} }})", file, off)).contains("the passphrase is wrong"), "{}", file);
        }
    }

    #[test]
    fn each_tenant_and_each_connection_is_encrypted_with_its_passphrase() {
        let d = dir("cipher-tenants");
        let mut it = load(&d, "db.open(\"t/{tenant}.db\", { passphrase: \"right\" })\ndatabase audit = \"audit.db\", { passphrase: \"other\" }\nlet notes = db.connect(\"notes.db\", { passphrase: \"third\" })\n");
        for t in ["acme", "zeta"] {
            assert_eq!(tried(&mut it, &format!("is_err(with_tenant({:?}, () => db.exec(\"create table a (x)\")))", t)), "false");
            assert!(!plain_file(&d.join(format!("t/{}.db", t))), "{}", t);
        }
        assert_eq!(tried(&mut it, "is_err(audit.exec(\"create table a (x)\"))"), "false");
        assert_eq!(tried(&mut it, "is_err(notes.exec(\"create table a (x)\"))"), "false");
        assert!(!plain_file(&d.join("audit.db")) && !plain_file(&d.join("notes.db")));
        drop(it);
        let mut it = Interp::new(&d);
        assert!(tried(&mut it, "db.open(\"audit.db\", { passphrase: \"right\" })").contains("the passphrase is wrong"));
        assert_eq!(tried(&mut it, "is_err(db.open(\"t/acme.db\", { passphrase: \"right\" }))"), "false");
    }
}

/// `quillo test` on a program `main` in a folder of its own: its exit and what it printed.
fn quillo_test(name: &str, main: &str) -> (PathBuf, bool, String) {
    let d = dir(name);
    std::fs::write(d.join("main.qwe"), main).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).args(["test", "main.qwe"]).current_dir(&d).output().unwrap();
    (d, out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn quillo_test_keeps_an_encrypted_programs_databases_in_memory() {
    let test = "test fn writes() {\n    db.exec(\"create table t (x)\")\n    assert_eq(db.one(\"select count(*) as n from t\").n, 0)\n}\n";
    for (name, open) in [("test-one", "db.open(\"app.db\", { passphrase: \"right\" })"), ("test-tenants", "db.open(\"t/{tenant}.db\", { passphrase: \"right\" })")] {
        let (d, ok, said) = quillo_test(name, &format!("{}\n{}", open, test));
        if cfg!(feature = "sqlcipher") {
            assert!(ok, "{}: {}", name, said);
        } else {
            assert!(!ok && said.contains("`db.open`'s `passphrase` needs a Quillo built with SQLCipher"), "{}: {}", name, said);
        }
        assert!(!said.contains("right"), "the passphrase is not said: {}", said);
        // Nothing on disk either way: in memory, or not opened at all.
        assert!(!d.join("app.db").exists() && !d.join("t").exists(), "{}", name);
    }
}

#[test]
fn a_file_that_is_not_a_database_is_named_for_the_build() {
    let d = dir("not-a-db");
    std::fs::write(d.join("notes.db"), "words, not a database").unwrap();
    let mut it = Interp::new(&d);
    let want = if cfg!(feature = "sqlcipher") { "notes.db is not a SQLite database, or is encrypted and needs its passphrase: db.open(path, { passphrase: ... })" } else { "notes.db is not a SQLite database" };
    assert_eq!(tried(&mut it, "db.open(\"notes.db\")"), format!("err(\"db: {}\")", want));
    assert_eq!(std::fs::read(d.join("notes.db")).unwrap(), b"words, not a database", "left as it was");
}
