//! FEEDBACK114.md, question 7 (form B, the user 2026-12-10) and Q-1815: a table's block says what
//! its rows belong to, `table books: Book { author: authors }`, and `where`'s `with` brings the
//! related rows in one more statement for each relation, the same on SQLite, PostgreSQL and
//! MySQL/MariaDB. Branch feedback114-table.

mod support;

use quillo::Interp;

const TYPES: &str = "type Author = { id: int, name: str }\n\
    type Lang = { id: str, name: str }\n\
    type Book = { id: int, author_id: int?, edited_by: int?, lang_id: str?, title: str }\n\
    type Cat = { id: int, parent_id: int?, name: str }\n\
    type Tag = { name: str, book_id: int }\n\
    table books: Book {\n\
        author: authors\n\
        editor: authors by edited_by\n\
        lang: langs\n\
    }\n\
    table authors: Author\n\
    table langs: Lang\n\
    table cats: Cat { parent: cats }\n\
    table tags: Tag { book: books }\n\
    fn titles(rows) = rows | map((b) => b.title)\n";

fn schema(id: &str) -> String {
    format!(
        "db.exec(\"drop table if exists tags\")\n\
         db.exec(\"drop table if exists books\")\n\
         db.exec(\"drop table if exists authors\")\n\
         db.exec(\"drop table if exists langs\")\n\
         db.exec(\"drop table if exists cats\")\n\
         db.exec(\"create table authors (id {id}, name varchar(80) not null)\")\n\
         db.exec(\"create table langs (id varchar(8) primary key, name varchar(80) not null)\")\n\
         db.exec(\"create table books (id {id}, author_id int, edited_by int, lang_id varchar(8), title varchar(80) not null)\")\n\
         db.exec(\"create table cats (id {id}, parent_id int, name varchar(80) not null)\")\n\
         db.exec(\"create table tags (name varchar(40) primary key, book_id int not null)\")\n",
    )
}

fn program(name: &str, url: &str, id: &str) -> Interp {
    let d = support::temp_dir(&format!("f114w-{}", name));
    let mut it = Interp::new(&d);
    let src = format!("db.open(\"{}\")\n{}{}", url, schema(id), TYPES);
    it.load_source(&src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

fn sqlite(name: &str) -> Interp {
    program(name, ":memory:", "integer primary key")
}

fn eval(it: &mut Interp, e: &str) -> String {
    it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap_or_else(|x| panic!("{}\n{}", x, e));
    match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
        Err(_) => "returned".into(),
    }
}

fn refused(it: &mut Interp, e: &str, with: &str) {
    let got = eval(it, e);
    assert!(got.starts_with("ERROR: ") && got.contains(with), "{}\n  gave {}\n  wanted an error with {:?}", e, got, with);
}

/// The same rows on each database.
fn the_same_everywhere(what: &str, it: &mut Interp) {
    let mut same = |e: &str, want: &str| assert_eq!(eval(it, e), want, "{}: {}", what, e);
    // No row: no second statement, and an empty list.
    same("authors.where({}, { with: \"books.author\" })", "[]");
    same("books.where({}, { with: [\"author\", \"editor\", \"lang\"] })", "[]");
    same("authors.insert({ name: \"Ada\" }).id", "1");
    same("authors.insert({ name: \"Bo\" }).id", "2");
    same("authors.insert({ name: \"Cy's \\\"名前\\\"\" }).id", "3");
    same("langs.insert({ id: \"en\", name: \"English\" }).id", "\"en\"");
    same("langs.insert({ id: \"sv'\", name: \"Svenska\" }).id", "\"sv'\"");
    same("books.insert({ author_id: 1, edited_by: 2, lang_id: \"en\", title: \"One\" }).id", "1");
    same("books.insert({ author_id: 1, lang_id: \"sv'\", title: \"Two\" }).id", "2");
    same("books.insert({ author_id: 3, edited_by: 3, title: \"Three\" }).id", "3");
    // Belonging to no row, and to a row that is not there.
    same("books.insert({ title: \"Orphan\" }).id", "4");
    same("books.insert({ author_id: 99, lang_id: \"xx\", title: \"Lost\" }).id", "5");
    // Each row's one row of the other table, or null; the row itself keeps its fields.
    same(
        "books.where({ id: [1, 4, 5] }, { with: \"author\", order: \"id\" })",
        "[{ id: 1, author_id: 1, edited_by: 2, lang_id: \"en\", title: \"One\", author: { id: 1, name: \"Ada\" } }, { id: 4, title: \"Orphan\", author: null }, { id: 5, author_id: 99, lang_id: \"xx\", title: \"Lost\", author: null }]",
    );
    // Another column to the same table, and a table whose id is text.
    same("books.where({}, { with: [\"editor\", \"lang\"], order: \"id\" }) | map((b) => [b.editor?.name, b.lang?.name])", "[[\"Ada\", \"English\"], [null, \"Svenska\"], [\"Cy's \\\"名前\\\"\", null], [null, null], [null, null]]".replace("[\"Ada\", \"English\"]", "[\"Bo\", \"English\"]").as_str());
    // A relation named twice is brought once.
    same("len(keys(books.where({ id: 1 }, { with: [\"author\", \"author\"] })[0]))", "6");
    // The rows that belong to each row, by their id; none is an empty list.
    same("authors.where({}, { with: \"tags\" })", "ERROR: `authors.where`: `with` names `tags`, which is no relation of `authors`: it has books");
    // A table that belongs to this one by two relations: which is said, and the rows go under
    // the table's name either way.
    same("authors.where({}, { with: \"books.author\", order: \"id\" }) | map((a) => [a.name, titles(a.books)])", "[[\"Ada\", [\"One\", \"Two\"]], [\"Bo\", []], [\"Cy's \\\"名前\\\"\", [\"Three\"]]]");
    same("authors.where({}, { with: \"books.editor\", order: \"id\" }) | map((a) => titles(a.books))", "[[], [\"One\"], [\"Three\"]]");
    same("authors.where({}, { with: [\"books.editor\", \"books.editor\"], order: \"id\", limit: 1 })", "[{ id: 1, name: \"Ada\", books: [] }]");
    same("langs.where({}, { with: \"books\", order: \"id\" }) | map((l) => [l.id, titles(l.books)])", "[[\"en\", [\"One\"]], [\"sv'\", [\"Two\"]]]");
    same("books.where({ id: [1, 2] }, { with: \"tags\", order: \"id\" }) | map((b) => b.tags)", "[[], []]");
    same("tags.insert({ name: \"b\", book_id: 1 }).name", "\"b\"");
    same("tags.insert({ name: \"a\", book_id: 1 }).name", "\"a\"");
    same("len(books.where({ id: [1, 2] }, { with: \"tags\", order: \"id\" })[0].tags)", "2");
    same("tags.where({}, { with: \"book\", order: \"name\" }) | map((t) => [t.name, t.book.title])", "[[\"a\", \"One\"], [\"b\", \"One\"]]");
    // With a filter, an order, a limit and an offset: the related rows of the rows asked for.
    same("books.where({ author_id: 1 }, { with: \"lang\", order: \"-id\", limit: 1 }) | map((b) => [b.title, b.lang.id])", "[[\"Two\", \"sv'\"]]");
    same("books.where({}, { with: \"author\", order: \"id\", limit: 2, offset: 2 }) | map((b) => [b.title, b.author?.name])", "[[\"Three\", \"Cy's \\\"名前\\\"\"], [\"Orphan\", null]]");
    // A table that belongs to itself: each row's parent, and each row's children.
    same("cats.insert({ name: \"root\" }).id", "1");
    same("cats.insert({ parent_id: 1, name: \"a\" }).id", "2");
    same("cats.insert({ parent_id: 1, name: \"b\" }).id", "3");
    same("cats.where({}, { with: [\"parent\", \"cats\"], order: \"id\" }) | map((c) => [c.name, c.parent?.name, c.cats | map((k) => k.name)])", "[[\"root\", null, [\"a\", \"b\"]], [\"a\", \"root\", []], [\"b\", \"root\", []]]");
    // The related rows are the other table's records; the row with them is a map with one key
    // more, and no longer the record.
    same("fn a(x: Author) = x.name\nreturn a(books.where({ id: 1 }, { with: \"author\" })[0].author)", "\"Ada\"");
    same("fn b(x: Book) = x.title\nreturn [b(books.find(1)), b(Book(books.where({ id: 1 }, { with: \"author\" })[0]))]", "[\"One\", \"One\"]");
    // The names in a variable, as the filter's columns may be.
    same("let w = [\"author\"]\nreturn books.where({ id: 3 }, { with: w })[0].author.id", "3");
}

#[test]
fn related_rows_on_sqlite() {
    the_same_everywhere("SQLite", &mut sqlite("s"));
}

#[test]
fn related_rows_on_postgresql() {
    let Some(pg) = support::postgres("f114-with") else {
        eprintln!("skipping: no PostgreSQL");
        return;
    };
    let mut it = program("pg", &pg.database("f114_with"), "serial primary key");
    the_same_everywhere("PostgreSQL", &mut it);
}

#[test]
fn related_rows_on_mariadb() {
    let Some(my) = support::mariadb("f114with") else {
        eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
        return;
    };
    let mut it = program("my", &my.url("f114_with"), "int auto_increment primary key");
    the_same_everywhere("MariaDB", &mut it);
}

#[test]
fn with_given_the_wrong_thing_says_what_it_takes() {
    let mut it = sqlite("wrong");
    refused(&mut it, "authors.where({}, { with: 5 })", "`authors.where`: `with` is a relation's name or a list of them, `with: \"author\"`: got int");
    refused(&mut it, "authors.where({}, { with: [\"books\", 5] })", "`with` is a relation's name or a list of them");
    refused(&mut it, "authors.where({}, { with: { books: true } })", "got map");
    // A name that is no relation: what the table has, its own and the tables that belong to it.
    refused(&mut it, "books.where({}, { with: \"writer\" })", "`with` names `writer`, which is no relation of `books`: it has author, editor, lang, tags");
    refused(&mut it, "langs.where({}, { with: \"\" })", "`with` names ``, which is no relation of `langs`: it has books");
    refused(&mut it, "tags.where({}, { with: \"books\" })", "which is no relation of `tags`: it has book");
    // A name a visitor chose is a name looked up, never text in a statement.
    refused(&mut it, "let w = \"books\\\" where 1=1 --\"\nreturn authors.where({}, { with: w })", "which is no relation of `authors`");
    refused(&mut it, "authors.where({}, { with: \"db\" })", "which is no relation of `authors`");
    refused(&mut it, "authors.where({}, { with: \"titles\" })", "which is no relation of `authors`");
    // A field's name: the rows would hide it.
    refused(&mut it, "books.where({}, { with: \"title\" })", "`books.where`: `with: \"title\"` would hide the field `title` of Book");
    // Two columns to the same table.
    refused(&mut it, "authors.where({}, { with: \"books\" })", "`authors.where`: `books` belongs to `authors` by 2 relations: say which, `with: \"books.author\"` or `with: \"books.editor\"`");
    refused(&mut it, "authors.where({}, { with: [\"books.author\", \"books.editor\"] })", "`authors.where`: `with` names `books.author` and `books.editor`, and the rows of both would go under `books`: bring one, and read the other with its own `where`");
    refused(&mut it, "authors.where({}, { with: \"books.lang\" })", "`with` names `books.lang`, which is no relation of `authors`: it has books");
    refused(&mut it, "authors.where({}, { with: \"books.\" })", "`with` names `books.`, which is no relation of `authors`");
    refused(&mut it, "authors.where({}, { with: \".author\" })", "`with` names `.author`, which is no relation of `authors`");
    refused(&mut it, "books.where({}, { with: \"author.books\" })", "`with` names `author.books`, which is no relation of `books`");
    refused(&mut it, "books.where({}, { with: \"title.x\" })", "`with: \"title\"` would hide the field `title` of Book");
    // The other options still hold beside it.
    refused(&mut it, "books.where({}, { with: \"author\", order: \"nope\" })", "the order's `nope` is not a field of Book");
    refused(&mut it, "books.where({}, { with: \"author\", first: 1 })", "`books.where` has no option `first`: it takes order, limit, offset and with");
    // `with` is `where`'s.
    refused(&mut it, "books.find(1, { with: \"author\" })", "`books.find` takes at most 1 argument: got 2");
}

/// A program whose tables and blocks are `decl`, loaded as `quillo run --no-check` loads one.
fn unchecked(name: &str, decl: &str) -> Interp {
    let d = support::temp_dir(&format!("f114w-{}", name));
    let mut it = Interp::new(&d);
    let src = format!("db.open(\":memory:\")\ndb.exec(\"create table a (id integer primary key, b_id int, n int)\")\ndb.exec(\"create table b (id integer primary key, k text)\")\ndb.exec(\"insert into b (k) values ('x')\")\ndb.exec(\"insert into a (b_id, n) values (1, 2)\")\ntype Alpha = {{ id: int, b_id: int?, n: int? }}\ntype Beta = {{ id: int, k: str? }}\ntype Kay = {{ k: str }}\n{}", decl);
    it.load_source(&src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

#[test]
fn a_block_that_is_wrong_is_said_at_the_call_where_it_was_not_checked() {
    // To what is no table, to a value that is no table, to a table with no `id`.
    let mut it = unchecked("notable", "table a: Alpha { b: nothing, c: len by b_id, k: ks by b_id }\ntable ks: Kay\n");
    refused(&mut it, "a.where({}, { with: \"b\" })", "`table a: Alpha`: the relation `b` is to `nothing`, which is no table declared here whose record has a field `id`");
    refused(&mut it, "a.where({}, { with: \"c\" })", "the relation `c` is to `len`, which is no table");
    refused(&mut it, "a.where({}, { with: \"k\" })", "the relation `k` is to `ks`, which is no table declared here whose record has a field `id`");
    // By a column the record has not, from either side.
    let mut it = unchecked("nocolumn", "table a: Alpha { b: bs by owner }\ntable bs: Beta\n");
    refused(&mut it, "a.where({}, { with: \"b\" })", "`table a: Alpha`: the relation `b` is by `owner`, which is not a field of Alpha: say the column that holds the id of a row of `bs`, as `b: bs by writer_id`");
    refused(&mut it, "bs.where({}, { with: \"a\" })", "`table a: Alpha`: the relation `b` is by `owner`, which is not a field of Alpha");
    // Said before the first statement: no table `bs` is in this database, and it is not asked.
    assert_eq!(eval(&mut it, "is_err(bs.where())"), "true");
    // A second name given to a table's value is not the table a relation names.
    let mut it = unchecked("alias", "table b: Beta\nlet other = b\ntable a: Alpha { b: other }\n");
    refused(&mut it, "a.where({}, { with: \"b\" })", "the relation `b` is to `other`, which is no table");
    // The rows of a table with no `id` have nothing for another table's rows to belong to.
    let mut it = unchecked("noid", "table ks: Kay\ntable a: Alpha { k: ks by b_id }\n");
    refused(&mut it, "ks.where({}, { with: \"a\" })", "`ks.where` finds a row by its `id`, and Kay has no field `id`");
    // A relation with a field's name.
    let mut it = unchecked("field", "table b: Beta\ntable a: Alpha { n: b by b_id }\n");
    refused(&mut it, "a.where({}, { with: \"n\" })", "`with: \"n\"` would hide the field `n` of Alpha");
    // A table that is right answers.
    let mut it = unchecked("right", "table b: Beta\ntable a: Alpha { b: b }\n");
    assert_eq!(eval(&mut it, "a.where({}, { with: \"b\" })"), "[{ id: 1, b_id: 1, n: 2, b: { id: 1, k: \"x\" } }]");
    assert_eq!(eval(&mut it, "b.where({}, { with: \"a\" })"), "[{ id: 1, k: \"x\", a: [{ id: 1, b_id: 1, n: 2 }] }]");
}

#[test]
fn the_second_statements_failure_is_the_answer_and_more_rows_than_one_statement_takes_are_asked_in_parts() {
    let mut it = sqlite("parts");
    // 10,001 authors, the first and the last with a book: one past what one statement is given.
    assert_eq!(eval(&mut it, "db.exec_many(\"insert into authors (name) values (?)\", range(0, 10001) | map((i) => [`a${i}`]))\nreturn authors.count()"), "10001");
    assert_eq!(eval(&mut it, "books.insert({ author_id: 1, title: \"first\" })\nbooks.insert({ author_id: 10001, title: \"last\" })\nbooks.insert({ author_id: 10000, title: \"at\" })\nreturn books.count()"), "3");
    assert_eq!(eval(&mut it, "let r = tags.where()\nlet a = cats.where({}, { with: \"cats\" })\nreturn [r, a]"), "[[], []]");
    it.load_source("table writers: Author\ntype Work = { id: int, author_id: int?, title: str }\ntable works: Work { writer: writers by author_id }\ndb.exec(\"create view writers as select * from authors\")\ndb.exec(\"create view works as select id, author_id, title from books\")\n", "more.qwe").unwrap();
    assert_eq!(eval(&mut it, "let r = writers.where({}, { with: \"works\", order: \"id\" })\nreturn [len(r), r[0].works[0].title, r[9999].works[0].title, r[10000].works[0].title, len(r[5000].works)]"), "[10001, \"first\", \"at\", \"last\", 0]");
    assert_eq!(eval(&mut it, "let r = works.where({}, { with: \"writer\", order: \"id\" })\nreturn r | map((w) => w.writer.name)"), "[\"a0\", \"a10000\", \"a9999\"]");
    // The table of the second statement is gone: the answer is the database's error value, as
    // `where`'s own failure is.
    assert_eq!(eval(&mut it, "db.exec(\"drop view works\")\nlet r = writers.where({ id: 1 }, { with: \"works\" })\nreturn [is_err(r), is_err(works.where())]"), "[true, true]");
    assert_eq!(eval(&mut it, "db.exec(\"drop view writers\")\nreturn is_err(writers.where({}, { with: \"works\" }))"), "true");
}

fn loads(src: &str) -> String {
    let d = support::temp_dir(&format!("f114w-load-{}", src.len()));
    let mut it = Interp::new(&d);
    it.load_source(src, "app.qwe").err().map_or(String::new(), |e| e.to_string())
}

#[test]
fn the_block_and_what_it_takes() {
    let t = "type Note = { id: int, owner_id: int }\ntype User = { id: int }\ntable users: User\n";
    let block = |b: &str| loads(&format!("{}table notes: Note {}\n", t, b));
    // Empty, on one line, on several, with commas, with `by`.
    assert_eq!(block("{}"), "");
    assert_eq!(block("{ owner: users }"), "");
    assert_eq!(block("{ owner: users, writer: users by owner_id }"), "");
    assert_eq!(block("{\n    owner: users\n    writer: users by owner_id\n}"), "");
    assert_eq!(block("{\n\n    owner: users,\n}"), "");
    // `by` is still a name, and so is a relation called `by` or `table`.
    assert_eq!(block("{ by: users by owner_id, table: users by owner_id }\nlet by = 1\nfn f(by) = by"), "");
    // The block opens on the declaration's line; on the next it is a block of its own.
    assert_eq!(block("\n{ let x = 1 }"), "");
    // What is not a relation.
    let shape = "a line of `table notes: Note`'s block is a relation, `author: authors` or `author: authors by writer_id`, or a rule, `read: all`";
    assert!(block("{ owner }").contains(shape));
    assert!(block("{ 5: users }").contains(shape));
    assert!(block("{ owner: users users }").contains(shape));
    assert!(block("{ owner: users by owner_id owner_id }").contains(shape));
    assert!(block("{ owner = users }").contains(shape));
    assert!(block("{ owner: \"users\" }").contains("`owner:` in `table notes: Note`'s block is followed by the table those rows are in: `owner: authors`"));
    assert!(block("{ owner:\n users }").contains("is followed by the table those rows are in"));
    assert!(block("{ owner: if }").contains("is followed by the table those rows are in"));
    assert!(block("{ owner: users by }").contains("`by` is followed by the column of `notes` that holds the `id` of a row of `users`: `owner: users by writer_id`"));
    assert!(block("{ owner: users by 5 }").contains("`by` is followed by the column"));
    assert!(block("{ owner: users, owner: users by owner_id }").contains("`table notes: Note` names `owner` twice"));
    assert!(block("{ owner: users").contains("`table notes: Note {` is not closed with `}`"));
    // The two names that are the rules of a component's calls (tests/feedback114_doors.rs): no
    // relation has them, and a rule goes beside the relations.
    assert!(block("{ read: users }").contains("`read:` in `table notes: Note`'s block is the rule of the table's calls in a component"));
    assert_eq!(block("{ owner: users\n write: all }"), "");
    // A name the SQL text cannot hold, of the table or the column.
    assert!(block("{ owner: üsers }").contains("the relation `owner` names a table and a column of ASCII letters, digits and `_`: `owner: authors by writer_id`"));
    assert!(block("{ owner: users by ägare }").contains("the relation `owner` names a table and a column of ASCII letters"));
    // The parser's own call written by hand.
    for hand in ["__table(\"notes\", \"Note\", 5)", "__table(\"notes\", \"Note\", { a: 5 })", "__table(\"notes\", \"Note\", { a: { table: \"users\" } })", "__table(\"notes\", \"Note\", { a: { table: \"users\", by: \"x y\" } })", "__table(\"notes\", \"Note\", { a: { table: \"users\", by: \"x\", more: 1 } })", "__table(\"notes\", \"Note\", {}, 1)"] {
        assert!(loads(&format!("{}let t = {}\n", t, hand)) != "", "{}", hand);
    }
    // The same declaration loaded again is the same table; with another block it is another.
    let d = support::temp_dir("f114w-again");
    let mut it = Interp::new(&d);
    let src = format!("db.open(\":memory:\")\ndb.exec(\"create table users (id integer primary key)\")\ndb.exec(\"create table notes (id integer primary key, owner_id int)\")\ndb.exec(\"insert into users default values\")\ndb.exec(\"insert into notes (owner_id) values (1)\")\n{}", t);
    it.load_source(&format!("{}table notes: Note {{ owner: users }}\n", src), "app.qwe").unwrap();
    assert_eq!(eval(&mut it, "notes.where({}, { with: \"owner\" })[0].owner"), "{ id: 1 }");
    it.load_source("table notes: Note { writer: users by owner_id }\n", "app.qwe").unwrap();
    assert_eq!(eval(&mut it, "notes.where({}, { with: \"writer\" })[0].writer"), "{ id: 1 }");
    refused(&mut it, "notes.where({}, { with: \"owner\" })", "which is no relation of `notes`: it has writer");
}

/// What `quillo check` says of `src` as main.qwe: "line: message", warnings and errors.
fn said(name: &str, src: &str) -> Vec<String> {
    let d = support::temp_dir(&format!("f114w-check-{}", name));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), quillo::check::Options::default());
    let _ = std::fs::remove_dir_all(&d);
    a.diagnostics.iter().map(|x| format!("{}: {}", x.line, x.message)).collect()
}

const DECLARED: &str = "type Author = { id: int, name: str }\ntype Book = { id: int, author_id: int?, edited_by: int?, title: str }\ntype Tag = { name: str, book_id: int }\ntable books: Book { author: authors, editor: authors by edited_by }\ntable authors: Author\ntable tags: Tag { book: books }\ndb.open(\":memory:\")\n";

fn checked(name: &str, body: &str) -> Vec<String> {
    said(name, &format!("{}{}", DECLARED, body))
        .into_iter()
        .map(|m| {
            let (l, rest) = m.split_once(": ").unwrap();
            format!("{}: {}", l.parse::<u32>().unwrap() - 7, rest)
        })
        .collect()
}

#[test]
fn check_holds_a_block_to_the_tables_and_their_records() {
    // A block that is right, to a table declared further down, says nothing.
    assert_eq!(checked("right", ""), Vec::<String>::new());
    let got = said(
        "block",
        "type Author = { id: int, name: str }\ntype Book = { id: int, author_id: int?, title: str }\ntype Key = { k: str }\ntable keys: Key\n\
         table books: Book {\n    author: authors\n    title: authors by author_id\n    editor: authors\n    owner: users\n    key: keys by author_id\n    len: len by author_id\n}\ntable authors: Author\n",
    );
    assert_eq!(
        got,
        vec![
            "5: `table books: Book`: the relation `title` has the name of a field of Book, where the row `with` brings would go: give it another name and say the column, as `title_row: users by title`",
            "5: `table books: Book`: the relation `editor` is by `editor_id`, which is not a field of Book: say the column that holds the id of a row of `authors`, as `editor: authors by writer_id`",
            "5: `table books: Book`: the relation `owner` is to `users`, which is no table declared here whose record has a field `id`",
            "5: `table books: Book`: the relation `owner` is by `owner_id`, which is not a field of Book: say the column that holds the id of a row of `users`, as `owner: users by writer_id`",
            "5: `table books: Book`: the relation `key` is to `keys`, which is no table declared here whose record has a field `id`",
            "5: `table books: Book`: the relation `len` is to `len`, which is no table declared here whose record has a field `id`",
        ]
    );
    // A relation to what is no table is said where it is declared, and once: `with` then says
    // nothing more of it, and its row is of no known type.
    assert_eq!(
        said("unknown", "type Book = { id: int, owner_id: int }\ntable books: Book { owner: users }\ndb.open(\":memory:\")\nfn f() with db {\n    let b = books.where({}, { with: \"owner\" })?\n    return b[0].owner.anything\n}\n"),
        vec!["2: `table books: Book`: the relation `owner` is to `users`, which is no table declared here whose record has a field `id`"]
    );
    // A table whose type is no record: said at its calls, as before, and not of its block.
    assert_eq!(said("norecord", "type Id = int\ntable ids: Id { a: ids }\n"), Vec::<String>::new());
}

#[test]
fn check_knows_what_with_brings() {
    // The relation's name, its own and the other side's.
    assert_eq!(checked("names", "fn f() with db = books.where({}, { with: \"writer\" })\n"), vec!["1: `books.where`: `with` names `writer`, which is no relation of `books`: it has author, editor, tags"]);
    assert_eq!(checked("list", "fn f() with db = books.where({}, { with: [\"author\", \"nope\", \"title\"] })\n"), vec!["1: `books.where`: `with` names `nope`, which is no relation of `books`: it has author, editor, tags", "1: `books.where`: `with: \"title\"` would hide the field `title` of Book"]);
    assert_eq!(checked("twice", "fn f() with db = authors.where({}, { with: \"books\" })\n"), vec!["1: `authors.where`: `books` belongs to `authors` by 2 relations: say which, `with: \"books.author\"` or `with: \"books.editor\"`"]);
    assert_eq!(checked("which", "fn f() with db {\n    let r = authors.where({}, { with: \"books.editor\" })?\n    return r[0].books[0].titel\n}\nfn g() with db = authors.where({}, { with: [\"books.author\", \"books.author\", \"books.editor\"] })\nfn h() with db = authors.where({}, { with: \"books.lang\" })\n"), vec!["3: `r[0].books[0]` has no field `titel` (did you mean `title`?)", "5: `authors.where`: `with` names `books.author` and `books.editor`, and the rows of both would go under `books`: bring one, and read the other with its own `where`", "6: `authors.where`: `with` names `books.lang`, which is no relation of `authors`: it has books"]);
    assert_eq!(checked("none", "fn f() with db = authors.where({}, { with: \"tags\" })\n"), vec!["1: `authors.where`: `with` names `tags`, which is no relation of `authors`: it has books"]);
    assert_eq!(said("norel", "type Ant = { id: int }\ntable a: Ant\nfn f() with db = a.where({}, { with: \"b\" })\n"), vec!["3: `a.where`: `with` names `b`, which is no relation of `a`: it has no relation: one is declared in a table's block, `table books: Book { author: authors }`"]);
    assert_eq!(said("noid", "type Ant = { id: int, k: str }\ntype Key = { k: str }\ntable ks: Key\ntable a: Ant { k_row: ks by k }\nfn f() with db = ks.where({}, { with: \"a\" })\n"), vec!["4: `table a: Ant`: the relation `k_row` is to `ks`, which is no table declared here whose record has a field `id`", "5: `ks.where` finds a row by its `id`, and Key has no field `id`: `ks.where({ ... })` takes any column"]);
    // The rows' type: the record's fields, and the relation's rows under its name.
    assert_eq!(
        checked("types", "fn f() with db {\n    let bs = books.where({}, { with: [\"author\", \"tags\"] })?\n    for b in bs {\n        print(b.title, b.author?.name, b.tags | map((t) => t.name))\n        print(b.author?.nmae)\n        print(b.editor)\n        for t in b.tags { print(t.nmae) }\n    }\n    return books.where()?[0].author\n}\n"),
        vec![
            "5: this map has no field `nmae` (did you mean `name`?)",
            "6: `b` has no field `editor` (it has author, author_id, edited_by, id, tags, title)",
            "7: `t` has no field `nmae` (did you mean `name`?)",
            "9: this map has no field `author` (it has author_id, edited_by, id, title)",
        ]
    );
    // Names known only as the program runs: the rows are maps, and nothing is said of a field.
    assert_eq!(checked("open", "fn f(w: list) with db {\n    let bs = books.where({}, { with: w })?\n    return bs[0].anything\n}\nfn g(w: str) with db = books.where({}, { with: w, order: \"nope\" })\n"), vec!["5: `books.where`: the order's `nope` is not a field of Book, which has id, author_id, edited_by, title"]);
    // A row with related rows is not the record: a door declared the record sends the record.
    assert_eq!(checked("narrow", "fn f() -> list<Book> with db = books.where({}, { with: \"author\" })?\n"), Vec::<String>::new());
    // In a component it is refused as any call of a table is.
    let got = checked("component", "component C() {\n    state bs = books.where({}, { with: \"author\" })\n    <p>{len(bs)}</p>\n}\nroute GET / = <C/>\n");
    assert!(got.iter().any(|m| m.contains("`books.where` in a component needs `table books` to say who may read its rows")), "{:?}", got);
}
