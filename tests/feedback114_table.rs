//! FEEDBACK114.md, the `table` layer (Q-1812, Q-1813): `table notes: Note` declares a table of
//! the database whose rows are the record `Note`, called as `notes.find(id)`,
//! `notes.where(filter, options)`, `notes.count(filter)`, `notes.insert(row)`,
//! `notes.update(id, fields)` and `notes.delete(id)`, the same on SQLite, PostgreSQL and
//! MySQL/MariaDB. Branch feedback114-table.

mod support;

use quillo::Interp;

const TYPES: &str = "type Note = { id: int, owner: int, text: str, done: bool = false, price: dec?, order: int = 0 }\n\
    table notes: Note\n\
    type Tag = { name: str, uses: int }\n\
    table tags: Tag\n\
    fn ids(rows) = rows | map((n) => n.id)\n";

/// The tables, as each database writes an id it makes and a decimal.
fn schema(id: &str, dec: &str) -> String {
    format!(
        "db.exec(\"drop table if exists notes\")\n\
         db.exec(\"drop table if exists tags\")\n\
         db.exec(\"create table notes (id {}, owner int not null, text varchar(200) not null, done boolean not null default false, price {}, {} int not null default 0, secret varchar(20) default 'hidden')\")\n\
         db.exec(\"create table tags (name varchar(40) primary key, uses int not null)\")\n",
        id, dec, "{ORDER}"
    )
}

fn program(name: &str, url: &str, id: &str, dec: &str, order: &str) -> Interp {
    let d = support::temp_dir(&format!("f114t-{}", name));
    let mut it = Interp::new(&d);
    let src = format!("db.open(\"{}\")\n{}{}", url, schema(id, dec).replace("{ORDER}", order), TYPES);
    it.load_source(&src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

fn sqlite(name: &str) -> Interp {
    program(name, ":memory:", "integer primary key", "text", "\\\"order\\\"")
}

fn eval(it: &mut Interp, e: &str) -> String {
    it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap_or_else(|x| panic!("{}\n{}", x, e));
    match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
        Err(_) => "returned".into(),
    }
}

/// The same calls and the same answers on each database.
fn the_same_everywhere(what: &str, it: &mut Interp) {
    let mut same = |e: &str, want: &str| assert_eq!(eval(it, e), want, "{}: {}", what, e);
    // No row yet: an empty list, null, 0, false.
    same("notes.where()", "[]");
    same("notes.where({ done: false })", "[]");
    same("notes.find(1)", "null");
    same("notes.count()", "0");
    same("notes.delete(1)", "false");
    same("notes.update(1, { done: true })", "null");
    // `insert` gives the row as the database holds it: the id it made, its defaults, and no
    // column the record does not name (`secret`).
    same("notes.insert({ owner: 1, text: \"milk\" })", "{ id: 1, owner: 1, text: \"milk\", done: false, order: 0 }");
    same("notes.insert({ owner: 2, text: \"it's \\\"名前\\\" ünï\", done: true, price: 12.50m, order: 3 })", "{ id: 2, owner: 2, text: \"it's \\\"名前\\\" ünï\", done: true, price: 12.50m, order: 3 }");
    same("notes.insert({ owner: 1, text: \"\", order: 2 }).id", "3");
    // The row is the record: a function declared to give one takes it, and its fields are typed.
    same("fn one() -> Note { return notes.find(2) }\nlet n = one()\nreturn [type_of(n.done), type_of(n.price), type_of(n.id), n.price + 1]", "[\"bool\", \"dec\", \"int\", 13.50m]");
    // `find`: by id, an int or text; no such row is null.
    same("notes.find(1).text", "\"milk\"");
    same("notes.find(99)", "null");
    // `where`: one column, several, a list (its items), an empty list, null, no filter.
    same("ids(notes.where({ owner: 1 }, { order: \"id\" }))", "[1, 3]");
    same("ids(notes.where({ owner: 1, done: false, order: 2 }))", "[3]");
    same("ids(notes.where({ id: [1, 2, 9] }, { order: \"id\" }))", "[1, 2]");
    same("ids(notes.where({ id: [2] }))", "[2]");
    same("ids(notes.where({ id: [] }))", "[]");
    same("ids(notes.where({ price: null }, { order: \"id\" }))", "[1, 3]");
    same("ids(notes.where({ price: null, owner: [1], text: \"\" }))", "[3]");
    same("ids(notes.where({}, { order: \"id\" }))", "[1, 2, 3]");
    same("ids(notes.where(null, { order: \"id\" }))", "[1, 2, 3]");
    // The filter's columns in a variable, and a column named by a word of SQL.
    same("let f = { order: 3 }\nreturn ids(notes.where(f))", "[2]");
    // Text is a value: a quote, another script, SQL written to end the statement.
    same("ids(notes.where({ text: \"it's \\\"名前\\\" ünï\" }))", "[2]");
    same("ids(notes.where({ text: \"x' or 1=1 --\" }))", "[]");
    same("ids(notes.where({ text: [\"milk\", \"a'; drop table notes; --\"] }))", "[1]");
    same("notes.count()", "3");
    // `order`: one column, newest first, several; `limit` and `offset`.
    same("ids(notes.where({}, { order: \"-id\" }))", "[3, 2, 1]");
    same("ids(notes.where({}, { order: [\"owner\", \"-id\"] }))", "[3, 1, 2]");
    same("ids(notes.where({}, { order: \"-order\" }))", "[2, 3, 1]");
    same("ids(notes.where({}, { order: \"id\", limit: 2 }))", "[1, 2]");
    same("ids(notes.where({}, { order: \"id\", limit: 2, offset: 2 }))", "[3]");
    same("ids(notes.where({}, { order: \"id\", limit: 1, offset: 3 }))", "[]");
    same("ids(notes.where({}, { order: \"id\", limit: 0 }))", "[]");
    same("ids(notes.where({ owner: 1 }, { order: \"-id\", limit: 1 }))", "[3]");
    // `count`.
    same("[notes.count(), notes.count({ owner: 1 }), notes.count({ id: [] }), notes.count({ price: null }), notes.count({}), notes.count(null)]", "[3, 2, 0, 2, 3, 3]");
    // `update`: the row after it; a row that is not there is null and nothing changes; null
    // empties a column.
    same("notes.update(1, { done: true, text: \"oat milk\" })", "{ id: 1, owner: 1, text: \"oat milk\", done: true, order: 0 }");
    same("notes.update(2, { price: null }).price", "null");
    same("notes.update(99, { done: true })", "null");
    same("notes.count({ done: true })", "2");
    // `delete`: whether a row went.
    same("[notes.delete(3), notes.delete(3), notes.count()]", "[true, false, 2]");
    // A row with its own id, and a table whose key is text and not `id`.
    same("notes.insert({ id: 40, owner: 7, text: \"own id\" }).id", "40");
    same("notes.find(40).owner", "7");
    same("tags.where({ name: \"a\" })", "[]");
    same("tags.count({ uses: [1, 2] })", "0");
    // `insert` gives the row where the record has no `id` too (MySQL has no `returning`: the
    // row is read by what was given).
    same("tags.insert({ name: \"a\", uses: 2 })", "{ name: \"a\", uses: 2 }");
    same("tags.insert({ uses: 1, name: \"b'\\\"c\" })", "{ name: \"b'\\\"c\", uses: 1 }");
    same("is_err(tags.insert({ name: \"a\", uses: 3 }))", "true");
    same("tags.where({ uses: [1, 2] }, { order: \"-name\" })", "[{ name: \"b'\\\"c\", uses: 1 }, { name: \"a\", uses: 2 }]");
    // A row with nothing given takes the table's defaults: here `owner` has none, so the
    // database refuses it. A change of the id itself gives the row under its new id.
    same("is_err(notes.insert({}))", "true");
    same("[notes.update(40, { id: 41 }).id, notes.find(40), notes.find(41).owner]", "[41, null, 7]");
    // In a transaction that fails, nothing stays.
    same("let _ = db.transaction(() => {\n notes.insert({ owner: 5, text: \"gone\" })\n notes.update(1, { owner: 5 })\n notes.delete(2)\n err(\"back\")\n})\nreturn [notes.count({ owner: 5 }), notes.count()]", "[0, 3]");
    same("db.transaction(() => {\n notes.insert({ owner: 5, text: \"kept\" })\n})\nreturn notes.count({ owner: 5 })", "1");
    // A statement the database refuses is an error value, as `db.query`'s is: `owner` has no
    // default and may not be null.
    same("is_err(notes.insert({ text: \"no owner\" }))", "true");
    same("is_err(notes.update(1, { owner: null }))", "true");
    same("notes.count()", "4");
}

#[test]
fn the_calls_on_sqlite() {
    the_same_everywhere("SQLite", &mut sqlite("s"));
}

#[test]
fn the_calls_on_postgresql() {
    let Some(pg) = support::postgres("f114-table") else {
        eprintln!("skipping: no PostgreSQL");
        return;
    };
    let mut it = program("pg", &pg.database("f114_table"), "serial primary key", "numeric(10,2)", "\\\"order\\\"");
    the_same_everywhere("PostgreSQL", &mut it);
}

#[test]
fn the_calls_on_mariadb() {
    let Some(my) = support::mariadb("f114table") else {
        eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
        return;
    };
    let mut it = program("my", &my.url("f114_table"), "int auto_increment primary key", "decimal(10,2)", "`order`");
    the_same_everywhere("MariaDB", &mut it);
}

/// What a call says when it is refused: a run-time error of the builtin's, which a visitor is
/// never shown.
fn refused(it: &mut Interp, e: &str, with: &str) {
    let got = eval(it, e);
    assert!(got.starts_with("ERROR: ") && got.contains(with), "{}\n  gave {}\n  wanted an error with {:?}", e, got, with);
}

#[test]
fn a_column_that_is_not_the_records_never_reaches_the_sql() {
    let mut it = sqlite("cols");
    assert_eq!(eval(&mut it, "notes.insert({ owner: 1, text: \"a\" }).id"), "1");
    // A column of the table that the record does not name, a misspelt one, and text written to
    // be SQL, in each place a column's name goes: the filter, the row, the fields, the order.
    for col in ["secret", "ownr", "id\\\" = 1 or \\\"id", "id; drop table notes; --", "", "1", "名前", "id\\u0000"] {
        let k = format!("set({{}}, \"{}\", 1)", col);
        refused(&mut it, &format!("notes.where({})", k), "is not a field of Note, which has id, owner, text, done, price, order");
        refused(&mut it, &format!("notes.count({})", k), "is not a field of Note");
        refused(&mut it, &format!("notes.insert({})", k), "is not a field of Note");
        refused(&mut it, &format!("notes.update(1, {})", k), "is not a field of Note");
        refused(&mut it, &format!("notes.where({{}}, {{ order: \"{}\" }})", col), "is not a field of Note");
        refused(&mut it, &format!("notes.where({{}}, {{ order: [\"id\", \"-{}\"] }})", col), "is not a field of Note");
    }
    // `desc`, a function and a second column written into `order`.
    refused(&mut it, "notes.where({}, { order: \"id desc\" })", "the order's `id desc` is not a field");
    refused(&mut it, "notes.where({}, { order: \"random()\" })", "is not a field");
    refused(&mut it, "notes.where({}, { order: \"id, owner\" })", "is not a field");
    refused(&mut it, "notes.where({}, { order: \"--id\" })", "the order's `-id` is not a field");
    // A name written to be read as two columns of a statement kept already: refused as the
    // one name it is, in each place.
    assert_eq!(eval(&mut it, "[notes.count({ owner: 1, done: false }), len(notes.where({ owner: 1 }, { order: \"id\", limit: 1 }))]"), "[1, 1]");
    refused(&mut it, "notes.count(set({}, \"owner\\u0000v\\u0000done\", 1))", "the filter's `owner\\0v\\0done` is not a field of Note");
    refused(&mut it, "notes.where(set({}, \"owner\\u0000v\\u0000done\", 1))", "is not a field of Note");
    refused(&mut it, "notes.where({ owner: 1 }, { order: \"id\\u0000L\" })", "the order's `id\\0L` is not a field of Note");
    refused(&mut it, "notes.insert(set({ owner: 1 }, \"text\\u0000done\", 1))", "the row's `text\\0done` is not a field of Note");
    refused(&mut it, "notes.update(1, set({ owner: 1 }, \"text\\u0000done\", 1))", "the field `text\\0done` is not a field of Note");
    // Nothing was written or dropped by any of it, and a refused shape is refused again.
    assert_eq!(eval(&mut it, "[notes.count(), notes.find(1).text]"), "[1, \"a\"]");
    refused(&mut it, "notes.where({ secret: 1 })", "the filter's `secret` is not a field of Note");
    assert_eq!(eval(&mut it, "db.one(\"select secret from notes\").secret"), "\"hidden\"");
}

#[test]
fn a_call_given_the_wrong_thing_says_what_it_takes() {
    let mut it = sqlite("args");
    assert_eq!(eval(&mut it, "notes.insert({ owner: 1, text: \"a\" }).id"), "1");
    refused(&mut it, "notes.where(1)", "`notes.where` takes a filter, a map from column to value as `{ done: false }`: got int");
    refused(&mut it, "notes.where(\"done = 1\")", "takes a filter");
    refused(&mut it, "notes.where([1])", "takes a filter");
    refused(&mut it, "notes.count(\"1=1\")", "`notes.count` takes a filter");
    refused(&mut it, "notes.where({}, 5)", "takes its options as a map");
    refused(&mut it, "notes.where({}, { limit: -1 })", "`limit` is a whole number, 0 or more: got -1");
    refused(&mut it, "notes.where({}, { limit: \"1; drop table notes\" })", "`limit` is a whole number");
    refused(&mut it, "notes.where({}, { limit: 1.5 })", "`limit` is a whole number");
    refused(&mut it, "notes.where({}, { limit: 5, offset: -1 })", "`offset` is a whole number");
    refused(&mut it, "notes.where({}, { offset: 1 })", "`offset` goes with a `limit`");
    refused(&mut it, "notes.where({}, { order: 1 })", "`order` is a column or a list of them");
    refused(&mut it, "notes.where({}, { order: [1] })", "`order` is a column or a list of them");
    refused(&mut it, "notes.where({}, { sort: \"id\" })", "has no option `sort`: it takes order, limit, offset and with");
    refused(&mut it, "notes.where({}, {}, 1)", "`notes.where` takes at most 2 arguments: got 3");
    refused(&mut it, "notes.count({}, {})", "`notes.count` takes at most 1 argument: got 2");
    refused(&mut it, "notes.find()", "`notes.find` takes the row's id, an int or text: got nothing");
    refused(&mut it, "notes.find(null)", "got null");
    refused(&mut it, "notes.find([1])", "got list");
    refused(&mut it, "notes.find({ id: 1 })", "got map");
    refused(&mut it, "notes.find(1.5)", "got float");
    refused(&mut it, "notes.find(1, 2)", "at most 1 argument");
    refused(&mut it, "notes.insert()", "`notes.insert` takes the new row, a map from column to value: got nothing");
    refused(&mut it, "notes.insert([1])", "got list");
    refused(&mut it, "notes.insert({ owner: 1, text: (x) => x })", "`text` is fn, which is no column's value");
    refused(&mut it, "notes.insert({ owner: 1, text: int(\"x\") })", "`text` is error");
    refused(&mut it, "notes.update(1)", "takes the row's id and the fields to change");
    refused(&mut it, "notes.update(1, {})", "`notes.update` was given no field to change");
    refused(&mut it, "notes.update({ done: true })", "takes the row's id");
    refused(&mut it, "notes.update(1, { done: true }, 3)", "at most 2 arguments");
    refused(&mut it, "notes.delete()", "takes the row's id");
    refused(&mut it, "notes.delete({})", "got map");
    refused(&mut it, "notes.where({ done: int(\"x\") })", "the filter's `done` is an error value");
    refused(&mut it, "notes.where({ done: { a: 1 } })", "the filter's `done` is map, which is no column's value");
    refused(&mut it, "notes.where({ done: len })", "is no column's value");
    // A call a table has not, with the one meant where it is near.
    refused(&mut it, "notes.first()", "a table has no call `first`: `notes` has find, where, count, insert, update and delete; anything else is SQL");
    refused(&mut it, "notes.finds(1)", "(did you mean `find`?)");
    refused(&mut it, "notes.all()", "a table has no call `all`");
    // A table whose record has no `id` is found by `where` only.
    refused(&mut it, "tags.find(\"a\")", "`tags.find` finds a row by its `id`, and Tag has no field `id`: `tags.where({ ... })` takes any column");
    refused(&mut it, "tags.update(\"a\", { uses: 1 })", "Tag has no field `id`");
    refused(&mut it, "tags.delete(\"a\")", "Tag has no field `id`");
    assert_eq!(eval(&mut it, "[tags.insert({ name: \"a\", uses: 2 }), tags.where({ name: \"a\" })]"), "[{ name: \"a\", uses: 2 }, [{ name: \"a\", uses: 2 }]]");
    // Nothing above wrote.
    assert_eq!(eval(&mut it, "[notes.count(), notes.find(1).text]"), "[1, \"a\"]");
}

#[test]
fn only_a_declared_table_is_a_table() {
    let mut it = sqlite("forged");
    // A map with a table's keys, written in the program or sent by a visitor, is a map.
    refused(&mut it, "let t = { \"$table\": \"notes\", \"$type\": \"Note\" }\nreturn t.where({})", "where");
    refused(&mut it, "let t = json.parse(\"{\\\"$table\\\":\\\"notes\\\",\\\"$type\\\":\\\"Note\\\"}\")\nreturn t.count()", "count");
    // A copy of a table with a key changed is no table either.
    refused(&mut it, "let t = set(notes, \"$table\", \"tags\")\nreturn t.count()", "count");
    // A table is not a filter, a row or the fields to change.
    refused(&mut it, "notes.where(notes)", "takes a filter");
    refused(&mut it, "notes.insert(tags)", "takes the new row");
    refused(&mut it, "notes.update(1, notes)", "the fields to change");
    // The declaration's own builtin makes no table as the program runs: a visitor's text would
    // choose the table (Q-1811).
    refused(&mut it, "let t = __table(\"tags\", \"Note\")\nreturn t.count()", "a table is declared at the top of a file, `table notes: Note`, and not made as the program runs");
    refused(&mut it, "__table(\"notes\", \"Note\")", "not made as the program runs");
    // The table itself, passed on, is still the table.
    assert_eq!(eval(&mut it, "fn n(t) with db { return t.count() }\nreturn n(notes)"), "0");
}

#[test]
fn a_row_that_is_not_the_record_is_an_error_and_not_a_wrong_value() {
    let d = support::temp_dir("f114t-rows");
    let mut it = Interp::new(&d);
    let src = "db.open(\":memory:\")\n\
        db.exec(\"create table notes (id integer primary key, text text, n text)\")\n\
        db.exec(\"insert into notes (text, n) values (null, 'x'), ('b', '5')\")\n\
        type Note = { id: int, text: str, n: int? }\n\
        table notes: Note\n\
        type Wide = { id: int, text: str?, missing: int? }\n\
        table wide: Wide\n\
        type Either = { id: int | str, text: str }\n\
        table either: Either\n\
        db.exec(\"create table either (id integer primary key, text text)\")\n\
        db.exec(\"insert into either (text) values ('a')\")\n\
        type Listed = { id: int, text: list<str> }\n\
        table listed: Listed\n\
        db.exec(\"create table listed (id integer primary key, text text)\")\n\
        db.exec(\"insert into listed (text) values ('a')\")\n";
    it.load_source(src, "app.qwe").unwrap();
    // `text` is null where the record says `str`.
    refused(&mut it, "notes.find(1)", "`notes.find`: a row of `notes` is not a Note");
    refused(&mut it, "notes.where()", "a row of `notes` is not a Note");
    // `n` is text where the record says `int`: not made a number silently.
    refused(&mut it, "notes.find(2)", "a row of `notes` is not a Note");
    // A field of two types takes either, by the long way; one that is a list takes no text.
    assert_eq!(eval(&mut it, "either.find(1)"), "{ id: 1, text: \"a\" }");
    refused(&mut it, "listed.find(1)", "a row of `listed` is not a Listed");
    // A field the table has no column for, and a table that is not there: the database's
    // refusal, an error value as `db.query` gives.
    assert_eq!(eval(&mut it, "is_err(wide.where())"), "true");
    assert_eq!(eval(&mut it, "[is_err(wide.find(1)), is_err(wide.count()), is_err(wide.insert({ id: 1 })), is_err(wide.update(1, { text: \"a\" })), is_err(wide.delete(1))]"), "[true, true, true, true, true]");
}

/// What loading `src` says: "" when it loads.
fn loads(src: &str) -> String {
    let d = support::temp_dir(&format!("f114t-load-{}", src.len()));
    let mut it = Interp::new(&d);
    it.load_source(src, "app.qwe").err().map_or(String::new(), |e| e.to_string())
}

#[test]
fn the_declaration_and_what_else_table_can_be() {
    // `table` is still a name anywhere a name goes.
    assert_eq!(loads("let table = [1, 2]\nlet n = len(table)\nfn f(table) = table\nlet m = { table: 1 }\nlet x = m.table\n"), "");
    assert_eq!(loads("fn table(a) = a\nlet t = table(1)\n"), "");
    // The declaration: a name, a colon, a record's name, on one line.
    assert_eq!(loads("type Note = { id: int }\ntable notes: Note\n"), "");
    // Declared before its type, and twice the same.
    assert_eq!(loads("table notes: Note\ntype Note = { id: int }\n"), "");
    assert!(loads("table notes: note\n").contains("`table notes:` is followed by the record its rows are, a type's name: `table notes: Note`"));
    assert!(loads("table notes:\n").contains("is followed by the record its rows are"));
    assert!(loads("table notes: 5\n").contains("is followed by the record its rows are"));
    // (A block is the table's relations and rules since question 7 and decision 3 were built:
    // tests/feedback114_with.rs, tests/feedback114_doors.rs.)
    assert_eq!(loads("type Note = { id: int }\ntable notes: Note { read: all }\n"), "");
    assert!(loads("table if: Note\n") != "");
    // A name too long for a database, at the limit and one past it.
    let at = "a".repeat(63);
    assert_eq!(loads(&format!("type Note = {{ id: int }}\ntable {}: Note\n", at)), "");
    assert!(loads(&format!("type Note = {{ id: int }}\ntable {}a: Note\n", at)).contains("at most 63"));
    assert!(loads("type Note = { id: int }\ntable nötes: Note\n").contains("ASCII letters, digits and `_`"));
    // The parser's own call, written by hand with the wrong things.
    assert!(loads("let t = __table(1, 2)\n").contains("`table` takes a name and the record its rows are: table notes: Note"));
    assert!(loads("let t = __table(\"a b\", \"Note\")\n").contains("ASCII letters, digits and `_`"));
    // A type that is no record, or is not there, is said at the first call.
    let d = support::temp_dir("f114t-norecord");
    let mut it = Interp::new(&d);
    it.load_source("db.open(\":memory:\")\ntype Id = int\ntable ids: Id\ntable gone: Nothing\ntype Odd = { id: int, \"first name\": str }\ntable odd: Odd\n", "app.qwe").unwrap();
    refused(&mut it, "ids.count()", "`table ids: Id` needs `Id` to be a record: type Id = { id: int, ... }");
    refused(&mut it, "gone.where()", "`table gone: Nothing` needs `Nothing` to be a record");
    refused(&mut it, "odd.count()", "the field `first name` cannot be a column's name");
}

#[test]
fn the_statements_kept_are_bounded() {
    let d = support::temp_dir("f114t-kept");
    let mut it = Interp::new(&d);
    // A record of 8 columns has 8! orders of them in a filter: more than are kept.
    let cols: Vec<String> = (0..8).map(|i| format!("c{}", i)).collect();
    let src = format!(
        "db.open(\":memory:\")\ndb.exec(\"create table wide ({})\")\ntype Wide = {{ {} }}\ntable wide: Wide\n\
         fn perms(xs) {{\n if len(xs) < 2 {{ return [xs] }}\n let out = []\n for i in range(len(xs)) {{\n  let rest = [...slice(xs, 0, i), ...slice(xs, i + 1)]\n  for p in perms(rest) {{ out = [...out, [xs[i], ...p]] }}\n }}\n return out\n}}\n",
        cols.iter().map(|c| format!("{} int", c)).collect::<Vec<_>>().join(", "),
        cols.iter().map(|c| format!("{}: int?", c)).collect::<Vec<_>>().join(", "),
    );
    it.load_source(&src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    let n = eval(&mut it, "let n = 0\nfor p in perms([\"c0\", \"c1\", \"c2\", \"c3\", \"c4\", \"c5\", \"c6\"]) {\n let f = {}\n for c in p { f = set(f, c, 1) }\n n = n + wide.count(f)\n}\nreturn n");
    assert_eq!(n, "0");
    // 5,040 shapes were called; at most the bound is kept, and a shape past it still answers.
    assert!(quillo::table::kept() <= 2048, "{}", quillo::table::kept());
    assert_eq!(eval(&mut it, "[wide.insert({ c7: 1, c0: 2 }).c7, wide.count({ c7: 1, c0: 2 }), wide.count({ c0: 2, c7: 1 })]"), "[1, 1, 1]");
}

/// What `quillo check` says of `src` as main.qwe: "line: message", warnings and errors.
fn said(name: &str, src: &str) -> Vec<String> {
    let d = support::temp_dir(&format!("f114t-check-{}", name));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), quillo::check::Options::default());
    let _ = std::fs::remove_dir_all(&d);
    a.diagnostics.iter().map(|x| format!("{}: {}", x.line, x.message)).collect()
}

const DECLARED: &str = "type Note = { id: int, owner: int, text: str, done: bool = false }\ntable notes: Note\ntype Tag = { name: str }\ntable tags: Tag\ndb.open(\":memory:\")\n";

/// What check says of `body`, written after the declarations: its lines counted from 1.
fn checked(name: &str, body: &str) -> Vec<String> {
    said(name, &format!("{}{}", DECLARED, body))
        .into_iter()
        .map(|m| {
            let (l, rest) = m.split_once(": ").unwrap();
            format!("{}: {}", l.parse::<u32>().unwrap() - 5, rest)
        })
        .collect()
}

#[test]
fn check_knows_a_tables_columns_and_calls() {
    // Q-1812: a misspelt column was a 500 at the request. Each place a column is written.
    assert_eq!(
        checked(
            "cols",
            "fn f() with db {\n let a = notes.where({ dne: 1, done: false })\n let b = notes.count({ ownr: 1 })\n let c = notes.insert({ txt: \"a\", owner: 1 })\n let d = notes.update(1, { don: true })\n let e = notes.where({}, { order: \"-created\" })\n let g = notes.where({}, { order: [\"id\", \"nope\"], limit: 5 })\n let h = notes.where({}, { sort: \"id\" })\n return [a, b, c, d, e, g, h]\n}\n"
        ),
        [
            "2: `notes.where`: the filter's `dne` is not a field of Note, which has id, owner, text, done",
            "3: `notes.count`: the filter's `ownr` is not a field of Note, which has id, owner, text, done",
            "4: `notes.insert`: the row's `txt` is not a field of Note, which has id, owner, text, done",
            "5: `notes.update`: the field `don` is not a field of Note, which has id, owner, text, done",
            "6: `notes.where`: the order's `created` is not a field of Note, which has id, owner, text, done",
            "7: `notes.where`: the order's `nope` is not a field of Note, which has id, owner, text, done",
            "8: `notes.where` has no option `sort`: it takes order, limit, offset and with",
        ]
    );
    // A call a table has not, too many arguments, and a call by id on a record with no `id`.
    assert_eq!(
        checked("calls", "fn f() with db {\n let a = notes.first()\n let b = notes.find(1, 2)\n let c = notes.where({}, {}, 1)\n let d = tags.find(\"a\")\n let e = tags.delete(\"a\")\n return [a, b, c, d, e]\n}\n"),
        [
            "2: a table has no call `first`: `notes` has find, where, count, insert, update and delete; anything else is SQL, `db.query(...)`",
            "3: `notes.find` takes at most 1 argument: got 2",
            "4: `notes.where` takes at most 2 arguments: got 3",
            "5: `tags.find` finds a row by its `id`, and Tag has no field `id`: `tags.where({ ... })` takes any column",
            "6: `tags.delete` finds a row by its `id`, and Tag has no field `id`: `tags.where({ ... })` takes any column",
        ]
    );
    // What is right says nothing: every call, columns in a variable, the table passed on.
    assert_eq!(
        checked(
            "fine",
            "fn f(k: str) with db {\n let a = notes.where({ done: false, id: [1, 2], owner: null }, { order: [\"-id\", \"owner\"], limit: 5, offset: 5 })\n let b = notes.count()\n let c = notes.insert({ owner: 1, text: \"a\" })\n let d = notes.update(1, { done: true })\n let e = notes.delete(1)\n let g = notes.find(1)\n let h = notes.where(set({}, k, 1))\n let i = tags.where({ name: \"a\" })\n return [a, b, c, d, e, g, h, i]\n}\n"
        ),
        [] as [&str; 0]
    );
}

#[test]
fn check_knows_what_a_tables_call_gives() {
    // A row is the record: a field it has not is said, and the rows of `where` are records.
    assert_eq!(
        checked("fields", "fn f() with db {\n let n = notes.find(1)\n let all = notes.where()?\n for x in all {\n  print(x.txt)\n }\n return n.ownr\n}\n"),
        ["5: `x` has no field `txt` (did you mean `text`?)", "7: `n` has no field `ownr` (did you mean `owner`?)"]
    );
    // A function declared to give the record, or a list of it, takes what the calls give.
    assert_eq!(
        checked(
            "returns",
            "fn one() -> Note? with db { return notes.find(1) ?? null }\nfn open() -> list<Note> with db { return notes.where({ done: false }) ?? [] }\nfn n() -> int with db { return notes.count() ?? 0 }\nfn gone() -> bool with db { return notes.delete(1) ?? false }\n"
        ),
        [] as [&str; 0]
    );
    assert_eq!(checked("wrong-return", "fn n() -> str with db {\n return notes.count() ?? 0\n}\n").len(), 1);
}

#[test]
fn check_holds_a_tables_call_to_the_database_effect_and_the_server() {
    // A function that declares its effects must name `db`, as for `db.query`.
    let got = checked("effect", "fn f() with time {\n return notes.count()\n}\nfn g() with db {\n return notes.count()\n}\nfn h() {\n return notes.count()\n}\n");
    assert_eq!(got.len(), 1, "{:?}", got);
    assert!(got[0].starts_with("2: `notes.count` needs the db effect, but `f` is declared `with time`"), "{:?}", got);
    // In a component, which also runs in the browser: refused, with what to write.
    let got = checked("component", "component Notes() {\n state mine = notes.where({ done: false })\n <ul>{for n in mine => <li>{n.text}</li>}</ul>\n}\nroute GET / = <Notes/>\n");
    assert!(got.contains(&"2: `notes.where` in a component needs `table notes` to say who may read its rows: `read: all` for anyone, or the columns a row must have, `read: { owner: session().user }`".to_string()), "{:?}", got);
    // A `server fn` is the door a component calls.
    let got = checked("door", "server fn mine() -> list<Note> {\n return notes.where({ done: false }) ?? []\n}\ncomponent Notes() {\n state rows = live(mine)\n <ul>{for n in rows ?? [] => <li>{n.text}</li>}</ul>\n}\nroute GET / = <Notes/>\n");
    assert_eq!(got, [] as [&str; 0]);
    // Through a function with no `with` of its own, the effect is still found.
    let got = checked("through", "fn deep() {\n return notes.count()\n}\nfn outer() with time {\n return deep()\n}\n");
    assert_eq!(got, ["5: `deep` may use the db effect, but `outer` is declared `with time`"]);
    let got = checked("through-two", "fn deep() {\n return notes.count()\n}\nfn mid() {\n return deep()\n}\nfn outer() with time {\n return mid()\n}\n");
    assert_eq!(got, ["8: `mid` may use the db effect, but `outer` is declared `with time`"]);
    // A function a component calls runs in the browser too: one that asks a table is refused.
    let got = checked("component-fn", "fn rows() {\n return notes.where() ?? []\n}\ncomponent Notes() {\n <ul>{for n in rows() => <li>{n.text}</li>}</ul>\n}\nroute GET / = <Notes/>\n");
    assert_eq!(got.len(), 1, "{:?}", got);
    assert!(got[0].starts_with("2: `notes` is a table of the database, declared on the server") && got[0].ends_with("make `rows` a `server fn`"), "{:?}", got);
    // A view is made on the server: it may ask a table.
    assert_eq!(checked("view", "view Count() {\n <b>{notes.count() ?? 0}</b>\n}\nroute GET / = <Count/>\n"), [] as [&str; 0]);
    // A GET route that writes through a table is warned of, as one that writes with `db.exec`.
    let by_table = checked("get-writes", "route GET /w = str(notes.insert({ owner: 1, text: \"x\" }))\nroute GET /d = str(notes.delete(1))\nroute GET /u = str(notes.update(1, { done: true }))\nroute GET /r = str(notes.count())\nroute POST /p = str(notes.delete(1))\n");
    let lines: Vec<&str> = by_table.iter().map(|m| m.split(':').next().unwrap()).collect();
    assert_eq!(lines, ["1", "2", "3"], "{:?}", by_table);
    assert!(by_table[0].contains("`notes.insert`"), "{:?}", by_table);
    let by_exec = checked("get-writes-exec", "route GET /w = str(db.exec(\"insert into notes (text) values ('x')\"))\n");
    assert_eq!(by_exec.len(), 1);
    // A local of the table's name is the local.
    assert_eq!(checked("local", "fn f(notes: list<int>) {\n return notes.len()\n}\n"), [] as [&str; 0]);
    // A table whose type is no record is said where it is called.
    let got = said("norecord", "type Id = int\ntable ids: Id\ndb.open(\":memory:\")\nfn f() with db {\n return ids.count()\n}\n");
    assert_eq!(got, ["5: `table ids: Id` needs `Id` to be a record: type Id = { id: int, ... }"]);
}

#[test]
fn a_program_with_a_component_on_a_table_does_not_start() {
    // `quillo run` checks first: the component's call stops the start, with what to write.
    let d = support::temp_dir("f114t-component");
    let src = format!("{}component Notes() {{\n state mine = notes.where({{ done: false }})\n <ul>{{for n in mine => <li>{{n.text}}</li>}}</ul>\n}}\nroute GET / = <Notes/>\n", DECLARED);
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).arg("run").arg("--port").arg("0").arg(d.join("main.qwe")).stdin(std::process::Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
    let _ = std::fs::remove_dir_all(&d);
    assert!(!out.status.success(), "{}", said);
    assert!(said.contains("`notes.where` in a component needs `table notes` to say who may read its rows: `read: all` for anyone, or the columns a row must have, `read: { owner: session().user }`"), "{}", said);
}

const SERVED: &str = r#"db.open(":memory:")
db.exec("create table notes (id integer primary key, owner int not null, text text not null, done boolean not null default false, secret text default 'argon2-SECRET')")
type Note = { id: int, owner: int, text: str, done: bool = false }
table notes: Note
server fn add(text: str) -> Note = notes.insert({ owner: 1, text: text })
server fn mine() -> list<Note> = notes.where({ owner: 1 }, { order: "id" })
server fn by(col: str) = notes.where(set({}, col, 1))
server fn sorted(col: str) = notes.where({}, { order: col })
server fn call_first() {
    let t = notes
    return t.first()
}
server fn drop(id: int) = notes.delete(id)
route GET /n = str(notes.count())
"#;

fn door(port: u16, name: &str, args: &str) -> support::Answer {
    support::send(port, "POST", &format!("/_quillo/rpc/{}", name), &[("content-type", "application/json"), ("sec-fetch-site", "same-origin")], args)
}

#[test]
fn behind_a_door_a_table_answers_its_record_and_hides_its_refusals() {
    let d = support::temp_dir("f114t-served");
    std::fs::write(d.join("main.qwe"), SERVED).unwrap();
    let s = support::serve(&d.join("main.qwe"), &[]);
    // The answer is the record: the table's `secret` column is not asked of the database.
    assert_eq!(door(s.port, "add", "[\"milk\"]").body, r#"{"ok":{"id":1,"owner":1,"text":"milk","done":false}}"#);
    assert_eq!(door(s.port, "add", "[\"ünï 名前 '\\\"\"]").body, r#"{"ok":{"id":2,"owner":1,"text":"ünï 名前 '\"","done":false}}"#);
    let all = door(s.port, "mine", "[]").body;
    assert_eq!(all, r#"{"ok":[{"id":1,"owner":1,"text":"milk","done":false},{"id":2,"owner":1,"text":"ünï 名前 '\"","done":false}]}"#);
    // A column the visitor names: one of the record's works; any other is refused, and the
    // visitor is told nothing of the table (default-hidden errors).
    assert_eq!(door(s.port, "by", "[\"owner\"]").body, all);
    for hostile in ["secret", "id\\\" = 1 or \\\"id", "id; drop table notes; --", "", "nope"] {
        for name in ["by", "sorted"] {
            let a = door(s.port, name, &format!("[\"{}\"]", hostile));
            assert!(a.body.contains("internal error"), "{} {}: {}", name, hostile, a.body);
            for leak in ["field", "Note", "argon2", "secret", "owner", "select"] {
                assert!(!a.body.contains(leak), "{} {}: {}", name, hostile, a.body);
            }
        }
    }
    let a = door(s.port, "call_first", "[]");
    assert!(a.body.contains("internal error") && !a.body.contains("find"), "{}", a.body);
    assert_eq!(door(s.port, "sorted", "[\"-id\"]").body.matches("\"id\":").count(), 2);
    // Live data: a loader that reads the table watches it, and a table's write moves it on.
    let live = |name: &str| support::send(s.port, "POST", &format!("/_quillo/rpc/{}", name), &[("content-type", "application/json"), ("sec-fetch-site", "same-origin"), ("x-quillo-live", "1")], "[]").body;
    let seq = |body: &str| body.split("\"seq\":").nth(1).and_then(|r| r.split([',', '}']).next()).and_then(|n| n.parse::<u64>().ok()).unwrap_or_else(|| panic!("{}", body));
    let before = live("mine");
    assert!(before.contains("\"db:notes\""), "{}", before);
    assert!(door(s.port, "add", "[\"third\"]").body.contains("\"id\":3"));
    let after = live("mine");
    assert!(seq(&after) > seq(&before), "{}\n{}", before, after);
    assert!(after.contains("third"), "{}", after);
    assert!(door(s.port, "drop", "[3]").body.contains("true"));
    assert!(seq(&live("mine")) > seq(&after));
    // Nothing was lost, and a route reads the same table.
    assert_eq!(support::send(s.port, "GET", "/n", &[], "").body, "2");
}

#[test]
fn a_tool_on_a_table_is_read_only_when_its_calls_only_read() {
    // An AI client's tool (`fn mcp`) is told to only read, and run in a read-only transaction,
    // when its code only reads: a table's `where`, `find` and `count` read, and its `insert`,
    // `update` and `delete` write, as `db.query` and `db.exec` do.
    let d = support::temp_dir("f114t-tools");
    let src = format!(
        "{}/// r\nfn mcp reads() -> list<Note> with db = notes.where({{ done: false }}) ?? []\n/// f\nfn mcp finds(id: int) with db = notes.find(id)\n/// c\nfn mcp counts() -> int with db = notes.count() ?? 0\n/// i\nfn mcp inserts(t: str) with db = notes.insert({{ owner: 1, text: t }})\n/// u\nfn mcp updates(id: int) with db = notes.update(id, {{ done: true }})\n/// d\nfn mcp deletes(id: int) with db = notes.delete(id)\n/// q\nfn mcp by_sql() -> list with db = db.query(\"select * from notes\")\n",
        DECLARED
    );
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let tools = quillo::mcp::of_source(&d.join("main.qwe")).unwrap_or_else(|e| panic!("{}", e));
    let _ = std::fs::remove_dir_all(&d);
    let read_only = |name: &str| {
        let t = tools.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no tool {}", name));
        t.annotations.get("readOnlyHint").and_then(serde_json::Value::as_bool)
    };
    for reads in ["reads", "finds", "counts", "by_sql"] {
        assert_eq!(read_only(reads), Some(true), "{}", reads);
    }
    for writes in ["inserts", "updates", "deletes"] {
        assert_eq!(read_only(writes), None, "{}", writes);
    }
}

#[test]
fn a_component_on_a_table_run_unchecked_is_refused_as_it_loads() {
    // `--no-check` skips `quillo check`; the table's value is the server's, and is not sent.
    let d = support::temp_dir("f114t-unchecked");
    let src = format!("{}component Notes() {{\n state mine = notes.where({{ done: false }})\n <ul>{{for n in mine => <li>{{n.text}}</li>}}</ul>\n}}\nroute GET / = <Notes/>\n", DECLARED);
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).arg("run").arg("--no-check").arg("--port").arg("0").arg(d.join("main.qwe")).stdin(std::process::Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
    let _ = std::fs::remove_dir_all(&d);
    assert!(!out.status.success(), "{}", said);
    assert!(said.contains("`notes` is a table of the database, declared on the server") && said.contains("<Notes> runs in the browser"), "{}", said);
    assert!(!said.contains("__table"), "{}", said);
}

/// What starting `src` from its file says: "" when it starts.
fn starts(name: &str, src: &str) -> String {
    let d = support::temp_dir(&format!("f114t-start-{}", name));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let mut it = Interp::new(&d);
    let r = it.load_file(&d.join("main.qwe")).err().map_or(String::new(), |e| format!("{:#}", e));
    let _ = std::fs::remove_dir_all(&d);
    r
}

const AT_START: &str = "type Note = { id: int, owner: int, text: str, done: bool = false }\ntable notes: Note\ntype Tag = { name: str, uses: int }\ntable tags: Tag\n";

/// The user's decision 4: a declared table is held to the database's own catalog as the
/// program starts, and never created or altered.
fn held_to_the_catalog(what: &str, url: &str, id: &str) {
    // A folder of each database's own: the three run at once.
    let starts = |name: &str, src: &str| starts(&format!("{}-{}", what, name), src);
    let open = format!("db.open(\"{}\")\ndb.exec(\"drop table if exists notes\")\ndb.exec(\"drop table if exists tags\")\ndb.exec(\"drop view if exists tags\")\n", url);
    let notes = format!("db.exec(\"create table notes (id {}, owner int not null, text varchar(200) not null, done boolean not null default false, extra int)\")\n", id);
    let tags = "db.exec(\"create table tags (name varchar(40) primary key, uses int not null)\")\n";
    // As declared, with a column more than the record names: it starts, and the calls answer.
    assert_eq!(starts("ok", &format!("{}{}{}{}let n = notes.insert({{ owner: 1, text: \"a\" }})\nif n.id != 1 {{ exit(3) }}\n", AT_START, open, notes, tags)), "", "{}", what);
    // The declarations after the tables are made, and a view in a table's place.
    assert_eq!(starts("after", &format!("{}{}{}{}", open, notes, tags, AT_START)), "", "{}", what);
    assert_eq!(starts("view", &format!("{}{}{}db.exec(\"create view tags as select text as name, owner as uses from notes\")\n", AT_START, open, notes)), "", "{}", what);
    // A table that is not there: said with the declaration's file and line, and nothing made.
    let got = starts("no-table", &format!("{}{}{}", AT_START, open, notes));
    assert!(got.contains("main.qwe:4") && got.ends_with("`table tags: Tag`: the database has no table `tags` (a migration makes it: the declaration creates nothing)"), "{}: {}", what, got);
    // Columns that are not there, each said, with what the table has; then the other table.
    let got = starts("no-column", &format!("{}{}db.exec(\"create table notes (id {}, owner int, body text)\")\n", AT_START, open, id));
    assert!(got.contains("main.qwe:2"), "{}: {}", what, got);
    let lines: Vec<&str> = got.lines().collect();
    assert_eq!(lines.len(), 3, "{}: {}", what, got);
    assert!(lines[0].ends_with("`table notes: Note`: `notes.text` is declared str; the database has no such column (`notes` has id, owner, body)"), "{}: {}", what, got);
    assert_eq!(lines[1], "`table notes: Note`: `notes.done` is declared bool; the database has no such column (`notes` has id, owner, body)", "{}", what);
    assert_eq!(lines[2], "`table tags: Tag`: the database has no table `tags` (a migration makes it: the declaration creates nothing)", "{}", what);
    // One field short, the last.
    let got = starts("one", &format!("{}{}{}db.exec(\"create table tags (name varchar(40) primary key)\")\n", AT_START, open, notes));
    assert!(got.ends_with("`table tags: Tag`: `tags.uses` is declared int; the database has no such column (`tags` has name)") && got.lines().count() == 1, "{}: {}", what, got);
}

#[test]
fn at_start_on_sqlite() {
    let d = support::temp_dir("f114t-start-db");
    let url = d.join("start.db").display().to_string();
    held_to_the_catalog("SQLite", &url, "integer primary key");
    // A column's name in another case is the column, as SQLite reads it.
    assert_eq!(starts("case", &format!("{}db.open(\":memory:\")\ndb.exec(\"create table notes (ID integer primary key, Owner int, TEXT text, done boolean)\")\ndb.exec(\"create table tags (name text, uses int)\")\n", AT_START)), "");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn at_start_on_postgresql() {
    let Some(pg) = support::postgres("f114-start") else {
        eprintln!("skipping: no PostgreSQL");
        return;
    };
    let url = pg.database("f114_start");
    held_to_the_catalog("PostgreSQL", &url, "serial primary key");
    // A column made with a capital in quotes is not the field written small: a call would fail.
    let got = starts("pg-case", &format!("{}db.open(\"{}\")\ndb.exec(\"drop table if exists notes\")\ndb.exec(\"drop table if exists tags\")\ndb.exec(\"create table notes (id serial primary key, \\\"Owner\\\" int, text text, done boolean)\")\ndb.exec(\"create table tags (NAME text, uses int)\")\n", AT_START, url));
    assert!(got.ends_with("`notes.owner` is declared int; the database has no such column (`notes` has id, Owner, text, done)") && got.lines().count() == 1, "{}", got);
}

#[test]
fn at_start_on_mariadb() {
    let Some(my) = support::mariadb("f114start") else {
        eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
        return;
    };
    held_to_the_catalog("MariaDB", &my.url("f114_start"), "int auto_increment primary key");
}

#[test]
fn at_start_nothing_is_asked_where_it_cannot_be() {
    // No table declared; no database opened (the default one is not opened to ask it); a type
    // that is no record, which the first call and `quillo check` say.
    assert_eq!(starts("none", "db.open(\":memory:\")\nprint(1)\n"), "");
    assert_eq!(starts("unopened", AT_START), "");
    assert_eq!(starts("norecord", "type Id = int\ntable ids: Id\ndb.open(\":memory:\")\n"), "");
    // A database for each tenant has none to ask as the program starts.
    let d = support::temp_dir("f114t-start-tenants");
    assert_eq!(starts("tenants", &format!("{}db.open(\"{}/{{tenant}}.db\")\n", AT_START, d.display())), "");
    let _ = std::fs::remove_dir_all(&d);
    // A file taken with `use` is not asked by itself: the program's start asks once, after its
    // own top level has opened the database.
    let d = support::temp_dir("f114t-start-use");
    std::fs::write(d.join("models.qwe"), AT_START).unwrap();
    std::fs::write(d.join("main.qwe"), "use \"models.qwe\"\ndb.open(\":memory:\")\ndb.exec(\"create table notes (id integer primary key, owner int, text text, done boolean)\")\n").unwrap();
    let mut it = Interp::new(&d);
    let got = it.load_file(&d.join("main.qwe")).err().map_or(String::new(), |e| format!("{:#}", e));
    let _ = std::fs::remove_dir_all(&d);
    assert!(got.ends_with("`table tags: Tag`: the database has no table `tags` (a migration makes it: the declaration creates nothing)") && got.lines().count() == 1, "{}", got);
}

#[test]
fn a_server_whose_table_is_not_the_databases_does_not_start() {
    let d = support::temp_dir("f114t-start-run");
    std::fs::write(d.join("main.qwe"), format!("{}db.open(\":memory:\")\ndb.exec(\"create table notes (id integer primary key, owner int, text text)\")\nroute GET / = \"up\"\n", AT_START)).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).arg("run").arg("--port").arg("0").arg(d.join("main.qwe")).stdin(std::process::Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).to_string();
    let _ = std::fs::remove_dir_all(&d);
    assert!(!out.status.success(), "{}", said);
    assert!(said.contains("`notes.done` is declared bool; the database has no such column (`notes` has id, owner, text)"), "{}", said);
    assert!(said.contains("the database has no table `tags`") && !said.contains("listening"), "{}", said);
}
