//! FEEDBACK114.md, question 8 (the user's decision of 2026-12-10; branch feedback114-table):
//! `quillo migrate draft` writes the migration a program's `table` declarations need, as a
//! file to review in the folder `db.migrate()` reads. It runs nothing: the file is named
//! `.sql.draft`, which `db.migrate()` does not read.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

/// `quillo <args>` in `dir`: its exit code, what it printed, what it said.
fn quillo(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(args).current_dir(dir).env_remove("DATABASE_URL").output().unwrap();
    // A path is said with the system's own separator: read here as `/`.
    let text = |b: &[u8]| if cfg!(windows) { String::from_utf8_lossy(b).replace('\\', "/") } else { String::from_utf8_lossy(b).into_owned() };
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

/// A program's folder with `main.qwe`, and a `migrations` folder where `migrations` is given.
fn folder(name: &str, src: &str, migrations: Option<&[(&str, &str)]>) -> PathBuf {
    let d = support::temp_dir(&format!("f114d-{}", name));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    if let Some(files) = migrations {
        std::fs::create_dir_all(d.join("migrations")).unwrap();
        for (n, t) in files {
            std::fs::write(d.join("migrations").join(n), t).unwrap();
        }
    }
    d
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// The draft's statements and comments, without the four lines at its head.
fn body(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {}", path.display(), e));
    let (head, rest) = text.split_once("\n\n").unwrap();
    assert_eq!(head.lines().count(), 4, "{}", text);
    assert!(head.lines().all(|l| l.starts_with("-- ")), "{}", text);
    rest.to_string()
}

const HEAD: &str = "db.migrate()\n\
    type Shelf = { id: int, name: str }\n\
    table shelves: Shelf\n";
const ITEM_1: &str = "type Item = { id: int, shelf_id: int, name: str, done: bool = false, price: dec?, weight: float = 1.5, order: int = 0, label: str = \"new\" }\n\
    table items: Item { shelf: shelves }\n";
const ITEM_2: &str = "type Item = { id: int, shelf_id: int, name: str, done: bool = false, price: dec?, weight: float = 1.5, order: int = 0, label: str = \"new\", note: str, stock: int, seen: bool, rate: float?, cost: dec = 0.00m, low: int = -3 }\n\
    table items: Item { shelf: shelves }\n";

/// The whole way on one database: a draft for tables that are not there, which nothing runs
/// until it is taken; taken, the program starts and the calls read each field as its type; a
/// draft for fields added later, over a row that is there; then nothing to draft.
fn drafted_taken_and_read(what: &str, url: &str, on: &str, create: &str, added: &str) {
    let open = format!("db.open(\"{}\")\n", url);
    let d = folder(&format!("round-{}", what), &format!("{}{}{}", open, HEAD, ITEM_1), Some(&[]));
    let m = d.join("migrations");
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, err.as_str()), (0, ""), "{}: {}", what, out);
    assert_eq!(
        out,
        format!("wrote ./migrations/001_shelves_items.sql.draft: 2 statements for {}\nread it, then take `.draft` off its name: `db.migrate()` runs it at the next start\n", on),
        "{}",
        what
    );
    assert_eq!(names(&m), ["001_shelves_items.sql.draft"], "{}", what);
    let text = std::fs::read_to_string(m.join("001_shelves_items.sql.draft")).unwrap();
    assert!(text.starts_with(&format!("-- Drafted by `quillo migrate draft` from the `table` declarations of main.qwe, for {}.\n-- A draft: `db.migrate()` does not run a file named `.draft`.", on)), "{}: {}", what, text);
    assert_eq!(body(&m.join("001_shelves_items.sql.draft")), create, "{}", what);
    // Nothing ran it: the start still stops at the tables, and says both.
    let (code, _, err) = quillo(&d, &["run", "main.qwe"]);
    assert!(code != 0 && err.contains("the database has no table `shelves`") && err.contains("the database has no table `items`"), "{}: {}", what, err);
    // A second draft is not written over the first, nor beside it.
    let (code, out, err) = quillo(&d, &["migrate", "draft"]);
    assert_eq!((code, out.as_str()), (1, ""), "{}", what);
    assert!(err.contains("001_shelves_items.sql.draft is a draft already: take `.draft` off its name to have `db.migrate()` run it, or delete it, then draft again"), "{}: {}", what, err);
    assert_eq!(std::fs::read_to_string(m.join("001_shelves_items.sql.draft")).unwrap(), text, "{}", what);
    // Taken as it was drafted: the program starts, and each field is read as its type.
    std::fs::rename(m.join("001_shelves_items.sql.draft"), m.join("001_shelves_items.sql")).unwrap();
    let uses = "let s = shelves.insert({ name: \"top\" })\n\
        let i = items.insert({ shelf_id: s.id, name: \"x\", price: 12.50m })\n\
        let r = items.find(i.id)\n\
        print([r.id, r.shelf_id, r.name, r.done, type_of(r.done), r.price == 12.50m, type_of(r.price), r.weight, type_of(r.weight), r.order, r.label])\n\
        print(items.where({ done: false }, { with: \"shelf\" })[0].shelf.name)\n\
        let big = items.insert({ shelf_id: s.id, name: \"big\", price: 12345678901234567.89m, weight: 0.1 })\n\
        print([items.find(big.id).price == 12345678901234567.89m, items.find(big.id).weight, big.id])\n";
    std::fs::write(d.join("main.qwe"), format!("{}{}{}{}", open, HEAD, ITEM_1, uses)).unwrap();
    let (code, out, err) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, 0, "{}: {}", what, err);
    assert_eq!(out, "[1, 1, \"x\", false, \"bool\", true, \"dec\", 1.5, \"float\", 0, \"new\"]\ntop\n[true, 0.1, 2]\n", "{}: {}", what, err);
    // Fields added to the record: one statement each, in the record's order, and the rows
    // that are there are given a value where the field is never null.
    std::fs::write(d.join("main.qwe"), format!("{}{}{}", open, HEAD, ITEM_2)).unwrap();
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, err.as_str()), (0, ""), "{}: {}", what, out);
    assert!(out.starts_with(&format!("wrote ./migrations/002_items.sql.draft: 6 statements for {}\n", on)), "{}: {}", what, out);
    assert_eq!(body(&m.join("002_items.sql.draft")), added, "{}", what);
    std::fs::rename(m.join("002_items.sql.draft"), m.join("002_items.sql")).unwrap();
    let uses = "let r = items.find(1)\n\
        print([r.name, r.note, r.stock, r.seen, type_of(r.seen), r.rate, r.cost == 0.00m, type_of(r.cost), r.low])\n\
        let n = items.insert({ shelf_id: 1, name: \"y\", note: \"n\", stock: 2, seen: true })\n\
        print([n.cost == 0.00m, n.low, n.rate, items.count()])\n";
    std::fs::write(d.join("main.qwe"), format!("{}{}{}{}", open, HEAD, ITEM_2, uses)).unwrap();
    let (code, out, err) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, 0, "{}: {}", what, err);
    assert_eq!(out, "[\"x\", \"\", 0, false, \"bool\", null, true, \"dec\", -3]\n[true, -3, null, 3]\n", "{}: {}", what, err);
    // Nothing is missing now: said, and no file made.
    std::fs::write(d.join("main.qwe"), format!("{}{}{}", open, HEAD, ITEM_2)).unwrap();
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, out.as_str(), err.as_str()), (0, "main.qwe: the database has every declared table and a column for every field: nothing to draft\n", ""), "{}", what);
    assert_eq!(names(&m), ["001_shelves_items.sql", "002_items.sql"], "{}", what);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_whole_way_on_sqlite() {
    drafted_taken_and_read(
        "SQLite",
        "app.db",
        "SQLite",
        "-- `table shelves: Shelf` (main.qwe:4): the database has no table shelves\n\
         create table \"shelves\" (\n    \"id\" integer primary key,\n    \"name\" text not null\n);\n\n\
         -- `table items: Item` (main.qwe:6): the database has no table items\n\
         create table \"items\" (\n    \"id\" integer primary key,\n    \"shelf_id\" integer not null,\n    \"name\" text not null,\n    \"done\" boolean not null default false,\n    \"price\" decimal_text,\n    \"weight\" real not null default 1.5,\n    \"order\" integer not null default 0,\n    \"label\" text not null default 'new'\n);\n",
        "-- `table items: Item` (main.qwe:6): the table has id, shelf_id, name, done, price, weight, order, label\n\
         alter table \"items\" add column \"note\" text not null default ''; -- the rows already there are given this default\n\
         alter table \"items\" add column \"stock\" integer not null default 0; -- the rows already there are given this default\n\
         alter table \"items\" add column \"seen\" boolean not null default false; -- the rows already there are given this default\n\
         alter table \"items\" add column \"rate\" real;\n\
         alter table \"items\" add column \"cost\" decimal_text not null default 0.00;\n\
         alter table \"items\" add column \"low\" integer not null default -3;\n",
    );
}

#[test]
fn the_whole_way_on_postgresql() {
    let Some(pg) = support::postgres("f114-draft") else {
        eprintln!("skipping: no PostgreSQL");
        return;
    };
    drafted_taken_and_read(
        "PostgreSQL",
        &pg.database("f114_draft"),
        "PostgreSQL",
        "-- `table shelves: Shelf` (main.qwe:4): the database has no table shelves\n\
         create table \"shelves\" (\n    \"id\" bigint generated by default as identity primary key,\n    \"name\" text not null\n);\n\n\
         -- `table items: Item` (main.qwe:6): the database has no table items\n\
         create table \"items\" (\n    \"id\" bigint generated by default as identity primary key,\n    \"shelf_id\" bigint not null,\n    \"name\" text not null,\n    \"done\" boolean not null default false,\n    \"price\" numeric,\n    \"weight\" double precision not null default 1.5,\n    \"order\" bigint not null default 0,\n    \"label\" text not null default 'new'\n);\n",
        "-- `table items: Item` (main.qwe:6): the table has id, shelf_id, name, done, price, weight, order, label\n\
         alter table \"items\" add column \"note\" text not null default ''; -- the rows already there are given this default\n\
         alter table \"items\" add column \"stock\" bigint not null default 0; -- the rows already there are given this default\n\
         alter table \"items\" add column \"seen\" boolean not null default false; -- the rows already there are given this default\n\
         alter table \"items\" add column \"rate\" double precision;\n\
         alter table \"items\" add column \"cost\" numeric not null default 0.00;\n\
         alter table \"items\" add column \"low\" bigint not null default -3;\n",
    );
}

#[test]
fn the_whole_way_on_mariadb() {
    let Some(my) = support::mariadb("f114draft") else {
        eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
        return;
    };
    // A `text` column's default is written in brackets there, the one form MySQL takes and
    // MariaDB reads.
    drafted_taken_and_read(
        "MariaDB",
        &my.url("f114_draft"),
        "MySQL or MariaDB",
        "-- `table shelves: Shelf` (main.qwe:4): the database has no table shelves\n\
         create table `shelves` (\n    `id` bigint auto_increment primary key,\n    `name` text not null\n);\n\n\
         -- `table items: Item` (main.qwe:6): the database has no table items\n\
         create table `items` (\n    `id` bigint auto_increment primary key,\n    `shelf_id` bigint not null,\n    `name` text not null,\n    `done` boolean not null default false,\n    `price` decimal(38, 10),\n    `weight` double not null default 1.5,\n    `order` bigint not null default 0,\n    `label` text not null default ('new')\n);\n",
        "-- `table items: Item` (main.qwe:6): the table has id, shelf_id, name, done, price, weight, order, label\n\
         alter table `items` add column `note` text not null default (''); -- the rows already there are given this default\n\
         alter table `items` add column `stock` bigint not null default 0; -- the rows already there are given this default\n\
         alter table `items` add column `seen` boolean not null default false; -- the rows already there are given this default\n\
         alter table `items` add column `rate` double;\n\
         alter table `items` add column `cost` decimal(38, 10) not null default 0.00;\n\
         alter table `items` add column `low` bigint not null default -3;\n",
    );
}

/// A draft on SQLite for `types` (declarations after `db.open` and what `before` makes):
/// its exit code, what it printed, what it said, and the draft's body ("" where none).
fn draft_of(name: &str, before: &str, types: &str) -> (i32, String, String, String) {
    let d = folder(name, &format!("db.open(\"app.db\")\n{}{}", before, types), None);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    let drafts: Vec<String> = names(&d.join("migrations")).into_iter().filter(|n| n.ends_with(".draft")).collect();
    assert!(drafts.len() <= 1, "{:?}", drafts);
    let text = drafts.first().map_or(String::new(), |n| body(&d.join("migrations").join(n)));
    let _ = std::fs::remove_dir_all(&d);
    (code, out, err, text)
}

#[test]
fn a_type_no_column_is_drafted_for_is_left_as_a_comment() {
    // A list, a map, a date, a union, and a record: named in the file and to the developer.
    let (code, out, err, text) = draft_of(
        "left",
        "",
        "type Place = { city: str }\ntype Note = { id: int, text: str, tags: list<str>, meta: map, day: date, either: int | str, place: Place, n: int? }\ntable notes: Note\n",
    );
    assert_eq!((code, err.as_str()), (0, ""), "{}", out);
    assert_eq!(
        text,
        "-- `table notes: Note` (main.qwe:4): the database has no table notes\n\
         create table \"notes\" (\n    \"id\" integer primary key,\n    \"text\" text not null,\n    \"n\" integer\n\
         \x20   -- tags: declared list<str>, a type no column is drafted for: write its column\n\
         \x20   -- meta: declared map, a type no column is drafted for: write its column\n\
         \x20   -- day: declared date, a type no column is drafted for: write its column\n\
         \x20   -- either: declared int | str, a type no column is drafted for: write its column\n\
         \x20   -- place: declared Place, a type no column is drafted for: write its column\n);\n"
    );
    assert_eq!(
        out,
        "wrote ./migrations/001_notes.sql.draft: 1 statement for SQLite\n\
         left for you to write, as comments in it: notes.tags (list<str>), notes.meta (map), notes.day (date), notes.either (int | str), notes.place (Place)\n\
         read it, then take `.draft` off its name: `db.migrate()` runs it at the next start\n\
         main.qwe does not call `db.migrate()` as it starts: add it after `db.open`, or the file is never run\n"
    );
    // The same as columns to add: a comment each, and the table's key is never added.
    let (code, out, _, text) = draft_of(
        "left-add",
        "db.exec(\"create table notes (text text)\")\n",
        "type Note = { id: int, text: str, tags: list<str>, either: int | str, n: int? }\ntable notes: Note\n",
    );
    assert_eq!(code, 0);
    assert_eq!(
        text,
        "-- `table notes: Note` (main.qwe:4): the table has text\n\
         -- id: the table's key is not added by a draft: write its column\n\
         -- tags: declared list<str>, a type no column is drafted for: write its column\n\
         -- either: declared int | str, a type no column is drafted for: write its column\n\
         alter table \"notes\" add column \"n\" integer;\n"
    );
    assert!(out.contains("1 statement for SQLite\nleft for you to write, as comments in it: notes.id (int), notes.tags (list<str>), notes.either (int | str)\n"), "{}", out);
    // No field of the record has a column type: the `create table` itself is a comment, the
    // file holds no statement, and the developer is told so.
    let (code, out, _, text) = draft_of("left-all", "", "type Bag = { items: list<int>, about: map }\ntable bags: Bag\n");
    assert_eq!(code, 0);
    assert_eq!(
        text,
        "-- `table bags: Bag` (main.qwe:3): the database has no table bags\n\
         -- create table \"bags\" (\n\
         \x20   -- items: declared list<int>, a type no column is drafted for: write its column\n\
         \x20   -- about: declared map, a type no column is drafted for: write its column\n\
         -- );\n"
    );
    assert!(out.contains("0 statements for SQLite\n") && out.contains("\nit holds no statement yet: write those columns in it, then take `.draft` off its name\n"), "{}", out);
}

#[test]
fn the_key_and_the_defaults_as_each_is_written() {
    // A text key; a key that may be null is a column like any other.
    let (_, _, _, text) = draft_of("key-str", "", "type Tag = { id: str, uses: int }\ntable tags: Tag\ntype Odd = { id: int?, name: str? }\ntable odds: Odd\n");
    assert_eq!(
        text,
        "-- `table tags: Tag` (main.qwe:3): the database has no table tags\n\
         create table \"tags\" (\n    \"id\" text primary key,\n    \"uses\" integer not null\n);\n\n\
         -- `table odds: Odd` (main.qwe:5): the database has no table odds\n\
         create table \"odds\" (\n    \"id\" integer,\n    \"name\" text\n);\n"
    );
    // A default is written where it is a plain value of the field's type: a quote doubled,
    // other alphabets as they are; none for a backslash, a line end, a text over 200 bytes,
    // a call, or a default of another type's literal. A field that may be null keeps its own.
    let long = "x".repeat(201);
    let edge = "y".repeat(200);
    let types = format!(
        "type Row = {{ id: int, a: str = \"it's\", b: str = \"né 日本\", c: str = \"a\\\\b\", d: str = \"a\\nb\", e: str = \"{}\", f: str = \"{}\", g: str = upper(\"x\"), h: int = 7, i: int = -7, j: float = 2.0, k: float = -0.5, l: dec = 1.25m, m: dec = -1.25m, n: bool = true, o: str? = \"opt\", p: float = 1e300, q: str = \"\" }}\ntable rows: Row\n",
        long, edge
    );
    let (code, _, err, text) = draft_of("defaults", "", &types);
    assert_eq!((code, err.as_str()), (0, ""));
    let cols: Vec<&str> = text.lines().skip(2).collect();
    assert_eq!(
        cols,
        [
            "    \"id\" integer primary key,",
            "    \"a\" text not null default 'it''s',",
            "    \"b\" text not null default 'né 日本',",
            "    \"c\" text not null, -- the record's default is not a plain value: write the column's",
            "    \"d\" text not null, -- the record's default is not a plain value: write the column's",
            "    \"e\" text not null, -- the record's default is not a plain value: write the column's",
            &format!("    \"f\" text not null default '{}',", edge),
            "    \"g\" text not null, -- the record's default is not a plain value: write the column's",
            "    \"h\" integer not null default 7,",
            "    \"i\" integer not null default -7,",
            "    \"j\" real not null default 2.0,",
            "    \"k\" real not null default -0.5,",
            "    \"l\" decimal_text not null default 1.25,",
            "    \"m\" decimal_text not null default -1.25,",
            "    \"n\" boolean not null default true,",
            "    \"o\" text default 'opt',",
            "    \"p\" real not null default 1e300,",
            "    \"q\" text not null default ''",
            ");",
        ]
    );
    // Added to a table with rows: a default that is no plain value is said beside the one
    // the rows are given, and a field that may be null with a default keeps both.
    let (_, _, _, text) = draft_of(
        "defaults-add",
        "db.exec(\"create table rows (id integer primary key)\")\n",
        "type Row = { id: int, g: str = upper(\"x\"), o: str? = \"opt\", n: bool = true }\ntable rows: Row\n",
    );
    assert_eq!(
        text,
        "-- `table rows: Row` (main.qwe:4): the table has id\n\
         alter table \"rows\" add column \"g\" text not null default ''; -- the record's default is not a plain value: the rows already there are given this one\n\
         alter table \"rows\" add column \"o\" text default 'opt';\n\
         alter table \"rows\" add column \"n\" boolean not null default true;\n"
    );
}

#[test]
fn what_the_database_names_stays_in_its_comment() {
    // A column's name is the database's: one with a line end and a statement in it is
    // written on the comment's one line, so the draft, taken, runs no statement of its.
    let (code, _, err, text) = draft_of(
        "hostile",
        "db.exec(\"create table notes (id integer primary key, \\\"a\ndrop table notes; --\\\" int, \\\"b\rc\\\" int)\")\n",
        "type Note = { id: int, text: str? }\ntable notes: Note\n",
    );
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(text, "-- `table notes: Note` (main.qwe:6): the table has id, a drop table notes; --, b c\nalter table \"notes\" add column \"text\" text;\n");
    // A record of no field whose table is not there is still a table to make.
    let (code, out, _, text) = draft_of("empty", "", "type Nothing = {}\ntable nothings: Nothing\n");
    assert_eq!(code, 0, "{}", out);
    assert_eq!(text, "-- `table nothings: Nothing` (main.qwe:3): the database has no table nothings\n-- create table \"nothings\" (\n-- );\n");
}

#[test]
fn the_draft_is_sql_the_database_takes() {
    // Every form above, taken as drafted on SQLite: the file runs, and the program starts.
    let d = folder(
        "takes",
        "db.open(\"app.db\")\ndb.migrate()\ntype Row = { id: int, a: str = \"it's\", b: str = \"né 日本\", i: int = -7, k: float = -0.5, m: dec = -1.25m, n: bool = true, o: str? = \"opt\", p: float = 1e300, order: int = 0, select: str? }\ntable rows: Row\n",
        Some(&[("001_rows.sql", "create table rows (id integer primary key);\ninsert into rows (id) values (5);\n")]),
    );
    let (code, _, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!(code, 0, "{}", err);
    let m = d.join("migrations");
    std::fs::rename(m.join("002_rows.sql.draft"), m.join("002_rows.sql")).unwrap();
    let src = std::fs::read_to_string(d.join("main.qwe")).unwrap();
    std::fs::write(d.join("main.qwe"), format!("{}let r = rows.find(5)\nprint([r.a, r.b, r.i, r.k, r.m == -1.25m, r.n, r.o, r.p == 1e300, r.order, r.select])\n", src)).unwrap();
    let (code, out, err) = quillo(&d, &["run", "main.qwe"]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(out, "[\"it's\", \"né 日本\", -7, -0.5, true, true, \"opt\", true, 0, null]\n", "{}", err);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn where_the_draft_goes_and_how_it_is_numbered() {
    // The folder `db.migrate` is called with, and the number after the last file's, as wide.
    let d = folder("where", "db.open(\"app.db\")\ndb.migrate(\"db/steps\")\ntype Note = { id: int, text: str }\ntable notes: Note\n", None);
    std::fs::create_dir_all(d.join("db/steps")).unwrap();
    std::fs::write(d.join("db/steps/0007_users.sql"), "create table users (id integer primary key);\n").unwrap();
    std::fs::write(d.join("db/steps/readme.txt"), "not a migration").unwrap();
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.starts_with("wrote ") && out.contains("db/steps/0008_notes.sql.draft: 1 statement for SQLite\n") && !out.contains("does not call"), "{}", out);
    assert_eq!(names(&d.join("db/steps")), ["0007_users.sql", "0008_notes.sql.draft", "readme.txt"]);
    assert!(!d.join("migrations").exists());
    let _ = std::fs::remove_dir_all(&d);
    // No `db.migrate()` in the program: `migrations` beside it, made, and the developer told.
    let d = folder("where-none", "db.open(\"app.db\")\ntype Note = { id: int, text: str }\ntable notes: Note\n", None);
    let (code, out, _) = quillo(&d, &["migrate", "draft"]);
    assert_eq!(code, 0);
    assert!(out.ends_with("main.qwe does not call `db.migrate()` as it starts: add it after `db.open`, or the file is never run\n"), "{}", out);
    assert_eq!(names(&d.join("migrations")), ["001_notes.sql.draft"]);
    let _ = std::fs::remove_dir_all(&d);
    // The program named by its folder, from another one.
    let d = folder("where-far", "db.open(\"app.db\")\ntype Note = { id: int, text: str }\ntable notes: Note\n", None);
    let (code, out, err) = quillo(d.parent().unwrap(), &["migrate", "draft", &d.join("main.qwe").display().to_string()]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("001_notes.sql.draft"), "{}", out);
    assert_eq!(names(&d.join("migrations")), ["001_notes.sql.draft"]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_name_of_a_draft() {
    use quillo::migrate::draft_name;
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let name = |existing: &[&str], tables: &[&str]| draft_name(&s(existing), &s(tables));
    // The first; the next, as wide as the last; the last by name, whatever the order read.
    assert_eq!(name(&[], &["notes"]), "001_notes.sql.draft");
    assert_eq!(name(&["001_a.sql"], &["notes"]), "002_notes.sql.draft");
    assert_eq!(name(&["002_b.sql", "001_a.sql", "010_c.sql"], &["notes"]), "011_notes.sql.draft");
    assert_eq!(name(&["0009_a.sql"], &["notes"]), "0010_notes.sql.draft");
    assert_eq!(name(&["1_a.sql"], &["notes"]), "2_notes.sql.draft");
    assert_eq!(name(&["20261210_a.sql"], &["notes"]), "20261211_notes.sql.draft");
    assert_eq!(name(&["20261210120000_a.sql"], &["notes"]), "20261210120001_notes.sql.draft");
    // A number longer than any integer.
    assert_eq!(name(&["123456789012345678901234567890_a.sql"], &["n"]), "123456789012345678901234567891_n.sql.draft");
    assert_eq!(name(&["199_a.sql"], &["n"]), "200_n.sql.draft");
    // One more digit would sort before the last (`1000_` before `999_`, `10_` before `9_`):
    // the last one's name is kept in front, which sorts after it.
    assert_eq!(name(&["999_a.sql"], &["notes"]), "999_a_then_notes.sql.draft");
    assert_eq!(name(&["9_a.sql"], &["notes"]), "9_a_then_notes.sql.draft");
    // The same number as the last, by a name that sorts before it.
    assert_eq!(name(&["001_zebra.sql", "001_apple.sql"], &["notes"]), "002_notes.sql.draft");
    // No number: after the last by its name.
    assert_eq!(name(&["init.sql"], &["notes"]), "init_then_notes.sql.draft");
    assert_eq!(name(&["a.sql", "schéma.sql"], &["notes"]), "schéma_then_notes.sql.draft");
    assert_eq!(name(&["v2.sql"], &["notes"]), "v2_then_notes.sql.draft");
    // Whatever it is, taken (`.draft` off) it sorts after every file there, as `db.migrate`
    // sorts them.
    for existing in [&[][..], &["001_a.sql"], &["999_a.sql"], &["9_a.sql", "10_b.sql"], &["init.sql"], &["Z.sql", "a.sql"], &["0.sql"], &["99.sql"], &["_.sql"], &["~.sql"], &["001_a.sql", "001_a_then_b.sql"]] {
        let n = name(existing, &["t"]);
        let taken = n.strip_suffix(".draft").unwrap();
        assert!(taken.ends_with(".sql") && existing.iter().all(|e| *e < taken), "{} after {:?}", taken, existing);
    }
    // The tables in the name: up to three, then how many more; a very long name is not used.
    assert_eq!(name(&[], &["a", "b"]), "001_a_b.sql.draft");
    assert_eq!(name(&[], &["a", "b", "c"]), "001_a_b_c.sql.draft");
    assert_eq!(name(&[], &["a", "b", "c", "d"]), "001_a_and_3_more.sql.draft");
    assert_eq!(name(&[], &[]), "001_tables.sql.draft");
    let long = "t".repeat(60);
    assert_eq!(name(&[], &[&long]), format!("001_{}.sql.draft", long));
    assert_eq!(name(&[], &[&format!("{}t", long)]), "001_tables.sql.draft");
}

#[test]
fn what_stops_a_draft() {
    // A program that does not check: its errors, and nothing made.
    let d = folder("stop-check", "db.open(\"app.db\")\ntype Note = { id: int }\ntable notes: Note\nlet x = nope\n", None);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, out.as_str()), (1, ""), "{}", err);
    assert!(err.contains("nope") && !d.join("migrations").exists() && !d.join("app.db").exists(), "{}", err);
    let _ = std::fs::remove_dir_all(&d);
    // No table declared; no database opened.
    let d = folder("stop-none", "db.open(\"app.db\")\nprint(\"up\")\n", None);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, out.as_str(), err.as_str()), (1, "up\n", "quillo: nothing is drafted for main.qwe: it declares no table\n"));
    let _ = std::fs::remove_dir_all(&d);
    let d = folder("stop-nodb", "type Note = { id: int }\ntable notes: Note\n", None);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, out.as_str(), err.as_str()), (1, "", "quillo: nothing is drafted for main.qwe: it opens no database as it starts\n"));
    assert!(!d.join("migrations").exists());
    let _ = std::fs::remove_dir_all(&d);
    // A top level that stops for another reason, with nothing to draft: its error.
    let d = folder("stop-top", "db.open(\"app.db\")\ndb.exec(\"create table notes (id integer primary key)\")\ntype Note = { id: int }\ntable notes: Note\ndb.exec(\"nonsense\")?\n", None);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, out.as_str()), (1, ""), "{}", err);
    assert!(err.contains("main.qwe:5") && !d.join("migrations").exists(), "{}", err);
    let _ = std::fs::remove_dir_all(&d);
    // A top level that stops at the table that is not there (a row put in as it starts):
    // the stop is said, and the draft that ends it is written.
    let d = folder("stop-seed", "db.open(\"app.db\")\ntype Note = { id: int, text: str }\ntable notes: Note\nnotes.insert({ text: \"first\" })?\nprint(\"not reached\")\n", None);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!(code, 0, "{}", err);
    assert!(err.starts_with("quillo: the program's top level stopped: ") && err.contains("main.qwe:4"), "{}", err);
    assert!(out.starts_with("wrote ./migrations/001_notes.sql.draft: 1 statement for SQLite\n"), "{}", out);
    let _ = std::fs::remove_dir_all(&d);
    // A top level that stops, and no table declared before it did: both said.
    let d = folder("stop-two", "db.open(\"app.db\")\ndb.exec(\"nonsense\")?\ntype Note = { id: int }\ntable notes: Note\n", None);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, out.as_str()), (1, ""), "{}", err);
    let lines: Vec<&str> = err.lines().collect();
    assert!(lines.len() == 2 && lines[0].contains("main.qwe:2") && lines[1] == "quillo: nothing is drafted for main.qwe: it declares no table", "{}", err);
    let _ = std::fs::remove_dir_all(&d);
    // A top level that leaves by `exit`: its code, and nothing drafted.
    let d = folder("stop-both", "exit(3)\n", None);
    let (code, _, _) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!(code, 3);
    let _ = std::fs::remove_dir_all(&d);
    // The migrations folder's name taken by a file.
    let d = folder("stop-file", "db.open(\"app.db\")\ntype Note = { id: int }\ntable notes: Note\n", None);
    std::fs::write(d.join("migrations"), "a file").unwrap();
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert_eq!((code, out.as_str()), (1, ""), "{}", err);
    assert!(err.starts_with("quillo: cannot make ./migrations: "), "{}", err);
    assert_eq!(std::fs::read_to_string(d.join("migrations")).unwrap(), "a file");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_command_as_it_is_written() {
    let d = folder("words", "db.open(\"app.db\")\ntype Note = { id: int }\ntable notes: Note\n", None);
    // `migrate` alone: its usage, as a mistake; `--help`: the same, as an answer.
    let (code, out, err) = quillo(&d, &["migrate"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.starts_with("usage: quillo migrate draft [<file.qwe>]"), "{}", err);
    for args in [&["migrate", "--help"][..], &["migrate", "-h"], &["migrate", "draft", "--help"], &["migrate", "draft", "main.qwe", "-h"]] {
        let (code, out, err) = quillo(&d, args);
        assert_eq!((code, err.as_str()), (0, ""), "{:?}", args);
        assert!(out.starts_with("usage: quillo migrate draft [<file.qwe>]") && out.contains("Nothing is run"), "{:?}: {}", args, out);
    }
    // Another word; an option that is `run`'s; a second program; a program not there.
    let (code, _, err) = quillo(&d, &["migrate", "apply"]);
    assert_eq!((code, err.as_str()), (2, "quillo: `migrate` has one command, `draft`, not `apply`: quillo migrate draft [<file.qwe>]\n"));
    let (code, _, err) = quillo(&d, &["migrate", "main.qwe"]);
    assert_eq!((code, err.as_str()), (2, "quillo: `migrate` has one command, `draft`, not `main.qwe`: quillo migrate draft [<file.qwe>]\n"));
    let (code, _, err) = quillo(&d, &["migrate", "draft", "main.qwe", "--port", "18999"]);
    assert_eq!((code, err.as_str()), (2, "quillo: unknown option `--port` for `migrate draft`\n"));
    let (code, _, err) = quillo(&d, &["migrate", "draft", "main.qwe", "--polcy", "x"]);
    assert_eq!(code, 2);
    assert!(err.starts_with("quillo: unknown option `--polcy` for `migrate draft`") && err.contains("--policy"), "{}", err);
    let (code, _, err) = quillo(&d, &["migrate", "draft", "main.qwe", "other.qwe"]);
    assert_eq!((code, err.as_str()), (2, "quillo: unknown argument `other.qwe`: `migrate draft` takes one program\n"));
    let (code, _, err) = quillo(&d, &["migrate", "draft", "gone.qwe"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("quillo: there is no gone.qwe here"), "{}", err);
    // Its options are held as `run`'s are: a folder that is not there, a policy or an `.env`
    // file asked for and not there, a folder the policy does not let a program be given.
    let (code, _, err) = quillo(&d, &["migrate", "draft", "main.qwe", "--allow-path", "gone"]);
    assert_eq!(code, 2, "{}", err);
    assert!(err.contains("--allow-path needs a folder that is there"), "{}", err);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe", "--policy", "gone.toml"]);
    assert!(code != 0 && out.is_empty() && err.contains("gone.toml"), "{}", err);
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe", "--env-file", "gone.env"]);
    assert!(code != 0 && out.is_empty() && err.contains("gone.env"), "{}", err);
    // None of those made anything.
    assert_eq!(names(&d), ["main.qwe"]);
    std::fs::create_dir_all(d.join("inner")).unwrap();
    std::fs::write(d.join("narrow.toml"), format!("[fs]\npaths = [\"{}\"]\n", d.join("inner").display().to_string().replace('\\', "/"))).unwrap();
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe", "--policy", "narrow.toml", "--allow-path", &std::env::temp_dir().display().to_string()]);
    assert!(code == 2 && out.is_empty() && err.contains("--allow-path"), "{} {}", code, err);
    assert!(!d.join("migrations").exists());
    // A quillo.confirmed that cannot be read holds the program from starting, here too.
    std::fs::write(d.join("quillo.confirmed"), "\u{0}not a confirmed file\n[[[\n").unwrap();
    let (code, out, err) = quillo(&d, &["migrate", "draft", "main.qwe"]);
    assert!(code == 2 && out.is_empty() && err.contains("quillo.confirmed"), "{} {}", code, err);
    assert!(!d.join("migrations").exists() && !d.join("app.db").exists());
    std::fs::remove_file(d.join("quillo.confirmed")).unwrap();
    std::fs::remove_file(d.join("narrow.toml")).unwrap();
    std::fs::remove_dir(d.join("inner")).unwrap();
    // It is in `quillo help`, and a near word is led to it.
    let (_, out, _) = quillo(&d, &["help"]);
    assert!(out.contains("quillo migrate draft [<file.qwe>]"), "{}", out);
    let (code, _, err) = quillo(&d, &["migrat"]);
    assert!(code != 0 && err.contains("migrate"), "{}", err);
    // Its `.env` is read, as `run` reads it: the database it names is the one asked.
    std::fs::write(d.join(".env"), "DB_FILE=env.db\n").unwrap();
    std::fs::write(d.join("main.qwe"), "db.open(env(\"DB_FILE\"))\ndb.exec(\"create table notes (id integer primary key)\")\ntype Note = { id: int, text: str }\ntable notes: Note\n").unwrap();
    let (code, out, err) = quillo(&d, &["migrate", "draft"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.starts_with("wrote ./migrations/001_notes.sql.draft: 1 statement for SQLite\n") && d.join("env.db").exists(), "{}", out);
    // A policy that refuses the database stops it as it stops a run.
    std::fs::remove_dir_all(d.join("migrations")).unwrap();
    std::fs::write(d.join("deny.toml"), "[db]\nallow = false\n").unwrap();
    let (code, out, err) = quillo(&d, &["migrate", "draft", "--policy", "deny.toml"]);
    assert!(code != 0 && out.is_empty() && !d.join("migrations").exists(), "{} / {}", out, err);
    let _ = std::fs::remove_dir_all(&d);
}
