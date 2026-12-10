//! FEEDBACK115.md, Q-1831: `quillo check` warns of a `db.transaction` with no `isolation` whose
//! function reads a table with a plain `select` and then updates or deletes in it. On PostgreSQL
//! and MySQL two requests at once both read before either writes (Q-1830: 506 tickets sold of
//! 500). The user's decisions of 2026-12-10: the databases keep their default isolation, and the
//! warning shows wherever the database may be a server's, not where every `db.open` is written
//! out as a SQLite file. Branch feedback115.

mod support;

const WORDS: &str = "with no lock and no `isolation`";

/// A program of several files in a folder of its own; the first is `main.qwe`.
fn folder(name: &str, files: &[(&str, String)]) -> std::path::PathBuf {
    let d = support::temp_dir(&format!("f115-{}", name));
    for (path, text) in files {
        std::fs::write(d.join(path), text).unwrap();
    }
    d
}

/// What `quillo check` says of it, each with its file's name and line.
fn said_of(d: &std::path::Path) -> Vec<String> {
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), quillo::check::Options::default());
    a.diagnostics.iter().map(|x| format!("{}:{}: {}", std::path::Path::new(&x.file).file_name().unwrap().to_string_lossy(), x.line, x.message)).collect()
}

fn said(name: &str, src: &str) -> Vec<String> {
    said_of(&folder(name, &[("main.qwe", src.to_string())]))
}

/// The warnings of this kind alone.
fn warned(name: &str, src: &str) -> Vec<String> {
    said(name, src).into_iter().filter(|m| m.contains(WORDS)).collect()
}

/// The video's handler: `open` before it, `tx` the call's start, `read` the first statement.
fn buy(open: &str, tx: &str, read: &str) -> String {
    format!(
        "{open}route POST /buy ? {{ buyer: int }} {{\n    let r = {tx}\n        let e = db.one(\"{read}\")\n        if e.sold >= e.total {{ return err(\"sold out\") }}\n        db.exec(\"insert into orders (event_id, buyer) values (1, ?)\", buyer)?\n        db.exec(\"update events set sold = sold + 1 where id = 1\")?\n        return \"ok\"\n    }})\n    if is_err(r) {{ reply 409 {{ error: \"sold out\" }} }}\n    reply 201 {{ ok: true }}\n}}\n"
    )
}

const TX: &str = "db.transaction(() => {";
const READ: &str = "select total, sold from events where id = 1";

#[test]
fn a_read_then_an_update_of_the_same_table_is_warned_of_at_the_read() {
    let w = warned("plain", &buy("", TX, READ));
    assert_eq!(w.len(), 1, "{:?}", w);
    // The read is on line 3, the write on line 6.
    assert!(w[0].starts_with("main.qwe:3: this `db.transaction` reads `events` here and writes it on line 6"), "{}", w[0]);
    // The three ways are named.
    for way in ["update ... where sold < total", "isolation: \"serializable\"", "select ... for update", "which SQLite does not take"] {
        assert!(w[0].contains(way), "{} is not in {}", way, w[0]);
    }
}

#[test]
fn it_is_said_wherever_the_database_may_be_a_servers() {
    for (name, open) in [
        ("none", ""),
        ("env", "db.open(env(\"DATABASE_URL\"))\n"),
        ("envdefault", "db.open(env(\"APP_DB\", \"app.db\"))\n"),
        ("pg", "db.open(\"postgres://u@h/app\")\n"),
        ("postgresql", "db.open(\"postgresql://u@h/app\")\n"),
        ("mysql", "db.open(\"mysql://u@h/app\")\n"),
        ("mariadb", "db.open(\"mariadb://u@h/app\")\n"),
        // One opened as a file and one that is not written out.
        ("two", "db.open(\"app.db\")\nfn again(at: str) {\n    db.open(at)\n}\n"),
    ] {
        assert_eq!(warned(name, &buy(open, TX, READ)).len(), 1, "{}", open);
    }
}

#[test]
fn a_program_that_opens_sqlite_alone_is_not_warned() {
    for (name, open) in [
        ("memory", "db.open(\":memory:\")\n"),
        ("file", "db.open(\"app.db\")\n"),
        ("path", "db.open(\"/var/lib/app/data.sqlite\")\n"),
        ("twice", "db.open(\"a.db\")\ndb.open(\"b.db\")\n"),
        // A name that only looks like a server's.
        ("looks", "db.open(\"postgres.db\")\n"),
        ("empty", "db.open(\"\")\n"),
        ("unicode", "db.open(\"données-日本.db\")\n"),
    ] {
        assert_eq!(said(name, &buy(open, TX, READ)), Vec::<String>::new(), "{}", open);
    }
}

#[test]
fn the_three_ways_the_guide_names_are_not_warned_of() {
    // The read locked, in each form the databases have.
    for (i, lock) in ["for update", "FOR UPDATE", "for no key update", "for share", "for key share", "lock in share mode", "for update skip locked"].iter().enumerate() {
        let read = format!("{} {}", READ, lock);
        assert_eq!(warned(&format!("lock{}", i), &buy("", TX, &read)), Vec::<String>::new(), "{}", lock);
    }
    // An isolation given, whatever it is: the developer has chosen.
    for (i, tx) in [
        "db.transaction({ isolation: \"serializable\", retries: 5 }, () => {",
        "db.transaction({ isolation: \"repeatable_read\" }, () => {",
        "db.transaction({ isolation: \"read_committed\" }, () => {",
        "db.transaction({ isolation: level }, () => {",
    ]
    .iter()
    .enumerate()
    {
        let src = format!("let level = \"serializable\"\n{}", buy("", tx, READ));
        assert_eq!(warned(&format!("iso{}", i), &src), Vec::<String>::new(), "{}", tx);
    }
    // The test in the write: no read at all.
    let guarded = "route POST /buy {\n    let r = db.transaction(() => {\n        let u = db.exec(\"update events set sold = sold + 1 where id = 1 and sold < total\")?\n        if u.changes == 0 { return err(\"sold out\") }\n        return \"ok\"\n    })\n    reply 201 { ok: !is_err(r) }\n}\n";
    assert_eq!(said("guarded", guarded), Vec::<String>::new());
}

#[test]
fn retries_alone_and_empty_options_are_still_warned_of() {
    for (i, tx) in ["db.transaction({ retries: 5 }, () => {", "db.transaction({}, () => {"].iter().enumerate() {
        assert_eq!(warned(&format!("opts{}", i), &buy("", tx, READ)).len(), 1, "{}", tx);
    }
    // Options that are not written out may give an isolation: nothing is said.
    let src = format!("let opts = {{ isolation: \"serializable\" }}\n{}", buy("", "db.transaction(opts, () => {", READ));
    assert_eq!(warned("optsvar", &src), Vec::<String>::new());
}

#[test]
fn what_the_function_does_decides() {
    let tx = |name: &str, body: &str| warned(name, &format!("route POST /x {{\n    let r = db.transaction(() => {{\n{}        return \"ok\"\n    }})\n    reply 201 {{ ok: !is_err(r) }}\n}}\n", body));
    // A delete after the read is a write too.
    assert_eq!(tx("delete", "        let n = db.one(\"select count(*) as n from seats where held = 1\")\n        db.exec(\"delete from seats where id = 1\")?\n").len(), 1);
    // `db.query` reads as `db.one` does, a join reads both tables, and names match whatever their case (a table is named in small letters).
    let w = tx("join", "        let rows = db.query(\"select * from orders o join Events e on e.id = o.event_id\")\n        db.exec(\"UPDATE events SET sold = 0\")?\n");
    assert!(w.len() == 1 && w[0].contains("reads `events` here and writes it on line 4"), "{:?}", w);
    // Another table written: nothing of this kind.
    assert_eq!(tx("other", "        let e = db.one(\"select sold from events where id = 1\")\n        db.exec(\"update orders set paid = 1 where id = 1\")?\n"), Vec::<String>::new());
    // The write first, then the read: the row is already locked by the write.
    assert_eq!(tx("after", "        db.exec(\"update events set sold = sold + 1 where id = 1\")?\n        let e = db.one(\"select sold from events where id = 1\")\n"), Vec::<String>::new());
    // An insert alone after a read is not said (the report's suggestion names update and delete).
    assert_eq!(tx("insert", "        let e = db.one(\"select sold from events where id = 1\")\n        db.exec(\"insert into events (sold) values (1)\")?\n"), Vec::<String>::new());
    // Only reads.
    assert_eq!(tx("reads", "        let a = db.one(\"select sold from events where id = 1\")\n        let b = db.one(\"select sold from events where id = 2\")\n"), Vec::<String>::new());
    // Nothing in it.
    assert_eq!(tx("nothing", ""), Vec::<String>::new());
    // Two tables read and both written: said once for a transaction, at the first.
    let w = tx("once", "        let a = db.one(\"select 1 from events\")\n        let b = db.one(\"select 1 from seats\")\n        db.exec(\"update seats set held = 1\")?\n        db.exec(\"update events set sold = 1\")?\n");
    assert!(w.len() == 1 && w[0].starts_with("main.qwe:4: this `db.transaction` reads `seats` here and writes it on line 5"), "{:?}", w);
    // SQL text that is hostile or cut short says nothing and stops nothing.
    for (i, sql) in ["select", "select * from", "update", "'; drop table events; --", "select 'update events' from events", "\u{1F3AB}"].iter().enumerate() {
        let body = format!("        let a = db.one(\"{}\")\n        db.exec(\"{}\")\n", sql, sql);
        let _ = tx(&format!("hostile{}", i), &body);
    }
    // Text in a string is not a table: the read names `events`, the update `tickets`.
    assert_eq!(tx("string", "        let a = db.one(\"select 'update events' as t from events\")\n        db.exec(\"update tickets set note = 'from events'\")?\n"), Vec::<String>::new());
}

#[test]
fn a_function_given_by_name_and_one_in_another_file_are_read() {
    let named = "fn sell() {\n    let e = db.one(\"select total, sold from events where id = 1\")\n    if e.sold >= e.total { return err(\"sold out\") }\n    db.exec(\"update events set sold = sold + 1 where id = 1\")?\n    return \"ok\"\n}\nroute POST /buy {\n    let r = db.transaction(sell)\n    reply 201 { ok: !is_err(r) }\n}\n";
    let w = warned("named", named);
    assert!(w.len() == 1 && w[0].starts_with("main.qwe:2: "), "{:?}", w);
    // The transaction in a file the program takes: said with that file's name; the program's
    // `db.open` in main still decides.
    let lib = "fn buy_one() {\n    return db.transaction(() => {\n        let e = db.one(\"select total, sold from events where id = 1\")\n        if e.sold >= e.total { return err(\"sold out\") }\n        db.exec(\"update events set sold = sold + 1 where id = 1\")?\n        return \"ok\"\n    })\n}\n";
    let main = |open: &str| format!("import shop.qwe use buy_one\n{}route POST /buy {{\n    reply 201 {{ ok: !is_err(buy_one()) }}\n}}\n", open);
    let d = folder("files", &[("main.qwe", main("db.open(env(\"DATABASE_URL\"))\n")), ("shop.qwe", lib.to_string())]);
    let w: Vec<String> = said_of(&d).into_iter().filter(|m| m.contains(WORDS)).collect();
    assert!(w.len() == 1 && w[0].starts_with("shop.qwe:3: "), "{:?}", w);
    let d = folder("files-sqlite", &[("main.qwe", main("db.open(\"shop.db\")\n")), ("shop.qwe", lib.to_string())]);
    assert_eq!(said_of(&d), Vec::<String>::new());
}

#[test]
fn what_is_not_the_builtin_or_not_seen_says_nothing() {
    // A `db` of the program's own.
    let own = "route POST /buy {\n    let db = { transaction: (f) => f(), one: (s) => 1, exec: (s) => 1 }\n    let r = db.transaction(() => {\n        let e = db.one(\"select sold from events\")\n        db.exec(\"update events set sold = 1\")\n        return \"ok\"\n    })\n    reply 201 { ok: r == \"ok\" }\n}\n";
    assert_eq!(warned("own", own), Vec::<String>::new());
    // SQL that is built as it runs is not read.
    let built = "route POST /buy ? { t: str } {\n    let r = db.transaction(() => {\n        let e = db.one(\"select sold from \" + db.sql_name(t))\n        db.exec(\"update events set sold = 1\")?\n        return \"ok\"\n    })\n    reply 201 { ok: !is_err(r) }\n}\n";
    assert_eq!(warned("built", built), Vec::<String>::new());
    // No transaction: each statement is its own, and nothing is said of it here.
    let bare = "route POST /buy {\n    let e = db.one(\"select sold from events\")\n    db.exec(\"update events set sold = 1\")?\n    reply 201 { ok: true }\n}\n";
    assert_eq!(warned("bare", bare), Vec::<String>::new());
    // A `db` of the program's own that has an `open`: it opens nothing of the builtin's, so
    // the program is still one with no `db.open`, and the builtin's transaction below is said.
    let own_open = format!("fn start() {{\n    let db = {{ open: (s) => 1 }}\n    db.open(\"app.db\")\n}}\n{}", buy("", TX, READ));
    assert_eq!(warned("ownopen", &own_open).len(), 1);
}

#[test]
fn a_function_that_is_not_written_out_there_says_nothing() {
    let body = "    let e = db.one(\"select sold from events\")\n    db.exec(\"update events set sold = 1\")?\n    return \"ok\"\n";
    // Given through a pipe: the function is not among the call's arguments.
    let piped = format!("route POST /buy {{\n    let r = (() => {{\n{}    }}) |> db.transaction\n    reply 201 {{ ok: !is_err(r) }}\n}}\n", body);
    assert_eq!(warned("piped", &piped), Vec::<String>::new());
    // A name that holds a function made elsewhere, and a call that gives one.
    let held = format!("fn make() {{\n    return () => {{\n{}    }}\n}}\nlet kept = make()\nroute POST /a {{\n    let r = db.transaction(kept)\n    reply 201 {{ ok: !is_err(r) }}\n}}\nroute POST /b {{\n    let r = db.transaction(make())\n    reply 201 {{ ok: !is_err(r) }}\n}}\n", body);
    assert_eq!(warned("held", &held), Vec::<String>::new());
    // Too many arguments: the check says so, and nothing of this kind.
    let three = format!("route POST /buy {{\n    let r = db.transaction({{}}, () => {{\n{}    }}, 3)\n    reply 201 {{ ok: !is_err(r) }}\n}}\n", body);
    assert_eq!(warned("three", &three), Vec::<String>::new());
}
