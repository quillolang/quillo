//! FEEDBACK43.md, Q-494: a row reads the same from every database: a decimal with the scale its
//! column declares, a `json` column as the value it holds; and `{ raw: true }`, which keeps what
//! each database gives. Branch feedback43-drivers.

mod support;

use quillo::Interp;
use std::path::{Path, PathBuf};

fn load(d: &Path, src: &str) -> Interp {
    let mut it = Interp::new(d);
    it.load_source(src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

fn program(name: &str, src: &str) -> (PathBuf, Interp) {
    let d = support::temp_dir(&format!("f43val-{}", name));
    let it = load(&d, src);
    (d, it)
}

fn eval(it: &mut Interp, e: &str) -> String {
    it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap_or_else(|x| panic!("{}\n{}", x, e));
    match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
        Err(_) => "returned".into(),
    }
}

const MADE: &str = r#"
db.exec("create table ev (id int primary key, price decimal(10,2), big numeric(20,10), meta json, note text)")
db.exec("insert into ev values (?, ?, ?, ?, ?)", 1, 9.90m, 1.5m, { tags: ["a"], n: 1.5, "é": null }, "{\"x\":1}")
db.exec("insert into ev values (?, ?, ?, ?, ?)", 2, 100m, -0.5m, [], "[]")
db.exec("insert into ev values (?, ?, ?, ?, ?)", 3, null, null, null, null)
"#;

/// The contract every driver keeps: the same rows, read the same. `views`: through a view too,
/// where MariaDB does not say the column is JSON to a client that does not ask.
fn one_form(it: &mut Interp, views: bool) {
    let want = [
        r#"{ id: 1, price: 9.90m, big: 1.5000000000m, meta: { tags: ["a"], n: 1.5, é: null }, note: "{\"x\":1}" }"#,
        r#"{ id: 2, price: 100.00m, big: -0.5000000000m, meta: [], note: "[]" }"#,
        "{ id: 3, price: null, big: null, meta: null, note: null }",
    ];
    assert_eq!(eval(it, "db.query(\"select * from ev order by id\")"), format!("[{}]", want.join(", ")));
    // By another name, through a view, and one row.
    assert_eq!(eval(it, "db.one(\"select meta as m, price as p from ev where id = 1\")"), r#"{ m: { tags: ["a"], n: 1.5, é: null }, p: 9.90m }"#);
    assert_eq!(eval(it, "db.exec(\"create view seen as select meta as m, price as p from ev where id = 1\")\nlet m = db.one(\"select * from seen\").m\ntype_of(m) == \"str\" ? \"text\" : m.tags"), if views { r#"["a"]"# } else { "\"text\"" });
    // What was read is written back, and finds its row.
    assert_eq!(eval(it, "let r = db.one(\"select meta, price from ev where id = 1\")\ndb.exec(\"update ev set meta = ? where id = 2\", r.meta)\ndb.one(\"select meta from ev where id = 2\").meta == r.meta"), "true");
    assert_eq!(eval(it, "let r = db.one(\"select price from ev where id = 1\")\ndb.one(\"select id from ev where price = ?\", r.price).id"), "1");
    // Text given is the JSON it holds.
    assert_eq!(eval(it, "db.exec(\"update ev set meta = ? where id = 3\", json.stringify({ a: [1, { b: true }] }))\ndb.one(\"select meta from ev where id = 3\").meta"), "{ a: [1, { b: true }] }");
}

/// A `timestamp` reads as its database gives it, `sep` between the day and the time (the user's
/// decision of 2026-12-20), so that one read and given back finds its row, and those before it, on
/// SQLite too, which compares times as text.
fn a_time_goes_round(it: &mut Interp, sep: char) {
    let made = "db.exec(\"create table at_times (id int primary key, at timestamp)\")\nfor i in range(1, 6) { let _ = db.exec(\"insert into at_times values (?, ?)\", i, `2026-11-02 1${i}:00:00`) }\ndb.exec(\"insert into at_times values (6, null)\")\nlen(db.query(\"select * from at_times\"))";
    assert_eq!(eval(it, made), "6");
    assert_eq!(eval(it, "db.one(\"select at from at_times where id = 3\").at"), format!("\"2026-11-02{}13:00:00\"", sep));
    assert_eq!(eval(it, "db.one(\"select at from at_times where id = 6\").at"), "null");
    let read = "let at = db.one(\"select at from at_times where id = 3\").at\n";
    assert_eq!(eval(it, &format!("{}db.query(\"select id from at_times where at = ?\", at) | map((r) => r.id)", read)), "[3]");
    assert_eq!(eval(it, &format!("{}db.query(\"select id from at_times where at < ? order by at\", at) | map((r) => r.id)", read)), "[1, 2]");
    assert_eq!(eval(it, &format!("{}db.query(\"select id from at_times where at >= ? order by at desc\", at) | map((r) => r.id)", read)), "[5, 4, 3]");
}

#[test]
fn a_row_reads_the_same_on_sqlite() {
    let (_d, mut it) = program("lite", &format!("db.open(\"a.db\"){}", MADE));
    one_form(&mut it, true);
    a_time_goes_round(&mut it, ' ');
}

#[test]
fn a_row_reads_the_same_on_postgresql() {
    let Some(pg) = support::postgres("f43val") else { return };
    let (_d, mut it) = program("pg", &format!("db.open(\"{}\"){}", pg.database("f43val"), MADE));
    one_form(&mut it, true);
    a_time_goes_round(&mut it, 'T');
}

#[test]
fn a_row_reads_the_same_on_mariadb_and_its_odd_columns_too() {
    let Some(my) = support::mariadb("f43val") else { return };
    let url = my.url("f43val");
    let (_d, mut it) = program("my", &format!("db.open(\"{}\"){}", url, MADE));
    one_form(&mut it, false);
    a_time_goes_round(&mut it, ' ');
    // A name with a backtick; long text that is no JSON column, whatever it holds; bytes; two
    // columns by one name, of which a row has the last.
    eval(&mut it, "db.exec(\"create table odd (id int, `a``b` json, plain longtext, bin longtext character set utf8mb4 collate utf8mb4_bin, raw longblob)\")");
    eval(&mut it, "db.exec(\"insert into odd values (1, '[1]', '[2]', '[3]', '[4]')\")");
    assert_eq!(eval(&mut it, "values(db.one(\"select * from odd\"))"), r#"[1, [1], "[2]", "[3]", "[4]"]"#);
    assert_eq!(eval(&mut it, "db.one(\"select `a``b` as x, bin as x from odd\").x"), r#""[3]""#);
    assert_eq!(eval(&mut it, "db.one(\"select bin as x, `a``b` as x from odd\").x"), "[1]");
    // In a transaction, and a table changed by the program: asked again.
    assert_eq!(eval(&mut it, "db.transaction(() => db.one(\"select `a``b` as x from odd\").x)"), "[1]");
    eval(&mut it, "db.exec(\"alter table odd modify bin json\")");
    assert_eq!(eval(&mut it, "db.one(\"select bin from odd\").bin"), "[3]");
    // Worked out, MariaDB says nothing of it: its text.
    assert_eq!(eval(&mut it, "db.one(\"select (select meta from ev where id = 2) as x\").x.starts_with(\"{\")"), "true");
    // Another database's table, by its own columns.
    let (_e, mut other) = program("my-other", &format!("db.open(\"{}\")\ndb.exec(\"create table ev (meta longtext character set utf8mb4 collate utf8mb4_bin)\")\ndb.exec(\"insert into ev values ('[1]')\")\n", my.url("f43val2")));
    assert_eq!(eval(&mut other, "db.one(\"select meta from ev\").meta"), "\"[1]\"");
    assert_eq!(eval(&mut other, "db.one(\"select meta from f43val.ev where id = 2\").meta.tags"), "[\"a\"]");
    // Raw.
    let (_f, mut raw) = program("my-raw", &format!("db.open(\"{}\", {{ raw: true }})\n", url));
    assert_eq!(eval(&mut raw, "db.one(\"select meta, price from ev where id = 3\")"), r#"{ meta: "{\"a\":[1,{\"b\":true}]}", price: null }"#);
}

/// What SQLite lets a `json` column hold, and PostgreSQL would refuse, is given as it is.
#[test]
fn a_json_column_of_sqlite_takes_any_text() {
    let (_d, mut it) = program("json", "db.open(\":memory:\")\ndb.exec(\"create table t (a json, b JSONB not null default '{}', c jsonish, d text)\")\n");
    let mut read = |given: &str| eval(&mut it, &format!("db.exec(\"delete from t\")\ndb.exec(\"insert into t (a, c, d) values (?, ?, ?)\", {0}, {0}, {0})\nvalues(db.one(\"select * from t\"))", given));
    assert_eq!(read("\"hello\""), r#"["hello", {}, "hello", "hello"]"#);
    assert_eq!(read("\"\""), r#"["", {}, "", ""]"#);
    assert_eq!(read("\"{\\\"a\\\": 1\""), r#"["{\"a\": 1", {}, "{\"a\": 1", "{\"a\": 1"]"#);
    assert_eq!(read("\"[1] [2]\""), r#"["[1] [2]", {}, "[1] [2]", "[1] [2]"]"#);
    assert_eq!(read("\" [1, 2] \""), r#"[[1, 2], {}, " [1, 2] ", " [1, 2] "]"#);
    assert_eq!(read("\"\\\"hi\\\"\""), r#"["hi", {}, "\"hi\"", "\"hi\""]"#);
    assert_eq!(read("\"null\""), r#"[null, {}, "null", "null"]"#);
    // A number past a float, and a nesting past what JSON is read to: the text, not an error.
    assert_eq!(read("\"[1e400]\""), r#"["[1e400]", {}, "[1e400]", "[1e400]"]"#);
    let deep = |n: usize| format!("join(range({0}).map((_) => \"[\"), \"\") + join(range({0}).map((_) => \"]\"), \"\")", n);
    let kind = |it: &mut Interp, n: usize| eval(it, &format!("db.exec(\"delete from t\")\ndb.exec(\"insert into t (a) values (?)\", {})\ntype_of(db.one(\"select a from t\").a)", deep(n)));
    assert_eq!(kind(&mut it, 128), "\"list\"");
    assert_eq!(kind(&mut it, 129), "\"str\"");
    assert_eq!(kind(&mut it, 20000), "\"str\"");
    // Large whole numbers stay two.
    assert_eq!(eval(&mut it, "db.exec(\"delete from t\")\ndb.exec(\"insert into t (a) values ('[18446744073709551615, 18446744073709551614]')\")\ndb.one(\"select a from t\").a"), "[18446744073709551615m, 18446744073709551614m]");
    // Worked out by SQL, it is what the SQL gives.
    assert_eq!(eval(&mut it, "db.one(\"select json_array(1) as x\").x"), "\"[1]\"");
}

/// The scale is added to, never taken from: what SQLite kept is not rounded as it is read.
#[test]
fn a_decimal_of_sqlite_has_its_columns_scale() {
    let (_d, mut it) = program("dec", "db.open(\":memory:\")\n");
    let mut read = |ty: &str, given: &str| eval(&mut it, &format!("db.exec(\"drop table if exists t\")\ndb.exec(\"create table t (x {})\")\ndb.exec(\"insert into t values (?)\", {})\ndb.one(\"select x from t\").x", ty, given));
    for (ty, given, want) in [
        ("decimal(10,2)", "9.9m", "9.90m"),
        ("decimal(10, 2)", "0m", "0.00m"),
        ("DECIMAL ( 10 , 2 )", "-3m", "-3.00m"),
        ("numeric(10,2)", "9.90m", "9.90m"),
        ("dec(10,2)", "1m", "1.00m"),
        ("decimal_text(10,2)", "1.5m", "1.50m"),
        // More digits than declared stay.
        ("decimal(10,2)", "9.999m", "9.999m"),
        ("decimal(10,2)", "\"n/a\"", "\"n/a\""),
        ("decimal(10,2)", "null", "null"),
        // No scale: as before.
        ("decimal", "9.9m", "9.9m"),
        ("decimal(10)", "9m", "9m"),
        ("decimal(10,0)", "9m", "9m"),
        ("decimal_text", "9.90m", "9.90m"),
        ("money", "5m", "5m"),
        // The most a decimal has, one past it, and nonsense.
        ("decimal(28,28)", "0.5m", "0.5000000000000000000000000000m"),
        ("decimal(29,29)", "0.5m", "0.5m"),
        ("decimal(10,-2)", "1.5m", "1.5m"),
        ("numeric", "1.5m", "1.5"),
    ] {
        assert_eq!(read(ty, given), want, "{} {}", ty, given);
    }
    // No room for the zeros: as SQLite kept it.
    assert_eq!(read("decimal_text(38,10)", "12345678901234567890123456m"), "12345678901234567890123456m");
}

#[test]
fn raw_keeps_what_the_database_gives() {
    let (d, mut it) = program("raw", &format!("db.open(\"a.db\", {{ raw: true }}){}", MADE));
    assert_eq!(
        eval(&mut it, "db.one(\"select * from ev where id = 1\")"),
        r#"{ id: 1, price: 9.9m, big: 1.5m, meta: "{\"tags\":[\"a\"],\"n\":1.5,\"é\":null}", note: "{\"x\":1}" }"#
    );
    // `false`, `null` and no option are the common forms; each way to open one takes it.
    for (open, raw) in [
        ("db.connect(\"a.db\", { raw: false })", false),
        ("db.connect(\"a.db\", { raw: null })", false),
        ("db.connect(\"a.db\", {})", false),
        ("db.connect(\"a.db\")", false),
        ("db.connect(\"a.db\", { raw: true })", true),
    ] {
        let mut it = load(&d, &format!("let c = {}\n", open));
        assert_eq!(eval(&mut it, "c.one(\"select price from ev where id = 1\").price"), if raw { "9.9m" } else { "9.90m" }, "{}", open);
    }
    let mut it = load(&d, "database main = \"m.db\"\ndatabase old = \"a.db\", { raw: true }\n");
    assert_eq!(eval(&mut it, "old.one(\"select price from ev where id = 1\").price"), "9.9m");
    // Moved, it takes what the switch says.
    assert_eq!(eval(&mut it, "db.switch(\"old\", \"a.db\")\nold.one(\"select price from ev where id = 1\").price"), "9.90m");
    assert_eq!(eval(&mut it, "db.switch(\"old\", \"a.db\", { raw: true })\nold.one(\"select price from ev where id = 1\").price"), "9.9m");
}

#[test]
fn raw_for_every_tenant_and_what_is_refused() {
    let (_d, mut it) = program("tenants", "tenant_from((req) => \"acme\")\ndb.open(\"data/{tenant}.db\", { raw: true })\nfn make() = new_tenant(\"acme\", () => { db.exec(\"create table t (x decimal(10,2))\"); db.exec(\"insert into t values (9.9)\"); 1 })\nfn read() = with_tenant(\"acme\", () => db.one(\"select x from t\").x)\n");
    assert_eq!(eval(&mut it, "make()\nread()"), "9.9m");
    let (_d, mut it) = program("refused", "db.open(\"a.db\")\n");
    for (call, what) in [
        ("db.open(\"a.db\", { raw: 1 })", "`raw` is true or false, got int"),
        ("db.open(\"a.db\", { row: true })", "`db.open` has no option `row` (replicas, raw, passphrase)"),
        ("db.open(\"data/{tenant}.db\", { replicas: [] })", "replicas are of one database"),
    ] {
        let got = eval(&mut it, call);
        assert!(got.contains(what), "{}: {}", call, got);
    }
    // One connection gives one form: asking the other of it is refused, not left out in silence.
    assert_eq!(eval(&mut it, "let a = db.connect(\"b.db\", { raw: true })\nlet b = db.connect(\"b.db\")\nlet c = db.connect(\"b.db\", { raw: true })\nb[\"$db\"] == c[\"$db\"]"), "true");
    let got = eval(&mut it, "db.connect(\"b.db\", { raw: false })");
    assert!(got.contains("this database is open already, with `raw: true`"), "{}", got);
}

/// `json.parse` of what is read already says so.
#[test]
fn json_parse_of_a_value_already_read_says_so() {
    let (_d, mut it) = program("parse", "db.open(\":memory:\")\ndb.exec(\"create table t (a json)\")\ndb.exec(\"insert into t values (?)\", [1])\n");
    let got = eval(&mut it, "json.parse(db.one(\"select a from t\").a)");
    assert!(got.contains("got list") && got.contains("a `json` column is read already"), "{}", got);
    assert!(!eval(&mut it, "json.parse(1)").contains("read already"));
    assert_eq!(eval(&mut it, "json.parse(\"[1]\")"), "[1]");
}
