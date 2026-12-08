//! FEEDBACK114.md: what the study of a built-in ORM found that needs no ORM. Q-1816: `quillo
//! check` warned of SQL injection where the guide's pairs for an update (`map` of `sql_name` and
//! `sql_param`, joined) were moved into a helper function. Q-1817, found on the way: a helper that
//! calls the program's own `sql_name` (one defined at the top, a parameter, a `let`) was taken for
//! one that makes names, so SQL built from a value through it was not warned of. Q-1814: a list
//! given to a placeholder alone in `in (...)` is its items, on SQLite, PostgreSQL and MySQL alike.
//! Branch feedback114.

mod support;

use std::collections::HashMap;
use std::path::PathBuf;

struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What `quillo check` says of `src` as main.qwe: "line: message", warnings and errors.
fn said(name: &str, src: &str) -> Vec<String> {
    let d = std::env::temp_dir().join(format!("quillo-feedback114-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let _gone = Gone(d.clone());
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), HashMap::new(), quillo::check::Options::default());
    a.diagnostics.iter().map(|x| format!("{}: {}", x.line, x.message)).collect()
}

const INJECTION: &str = "with SQL built from values";

/// The lines `quillo check` warns of SQL built from values on.
fn warned(name: &str, src: &str) -> Vec<u32> {
    said(name, src).iter().filter(|m| m.contains(INJECTION)).map(|m| m.split(':').next().unwrap().parse().unwrap()).collect()
}

mod q1816_a_helper_that_joins_names {
    use super::*;

    const OPEN: &str = "db.open(\":memory:\")\n";

    /// The report's repro: the pairs in a helper, and the same written in the function.
    #[test]
    fn the_guides_pairs_in_a_helper_are_not_warned_of() {
        let src = format!(
            "{OPEN}fn where_sql(cols: list) -> str = cols | map((c) => `${{sql_name(c)}} = ${{sql_param(c)}}`) | join(\" and \")\n\
             fn helper(filter: map) -> list with db =\n    db.query(\"select * from notes where \" + where_sql(keys(filter)), filter)\n\
             fn inline(filter: map) -> list with db {{\n    let w = keys(filter) | map((c) => `${{sql_name(c)}} = ${{sql_param(c)}}`) | join(\" and \")\n    db.query(`select * from notes where ${{w}}`, filter)\n}}\n"
        );
        assert_eq!(said("repro", &src), Vec::<String>::new());
    }

    /// Every way the join is written, a block for a body, the helper in a template and through
    /// another helper, names in another script, one column and none.
    #[test]
    fn however_the_helper_is_written() {
        for (i, helper) in [
            "fn w(cols) = join(map(cols, (c) => `${sql_name(c)} = ${sql_param(c)}`), \", \")",
            "fn w(cols) = cols | map((c) => sql_name(c)) | join(\", \")",
            "fn w(cols) = cols | map(sql_name) | join",
            "fn w(cols) {\n    cols | map((c) => `${sql_name(c)} = ${sql_param(c)}`) | join(\" and \")\n}",
            "fn w(cols) = [sql_name(\"名前\"), sql_name(\"id\")] | join(\", \")",
            "fn w(cols) = [sql_name(\"id\")] | join(\", \")",
            "fn w(cols) = [] | join(\", \")",
            "fn pair(c) = `${sql_name(c)} = ${sql_param(c)}`\nfn w(cols) = cols | map(pair) | join(\" and \")",
            "fn inner(cols) = cols | map((c) => sql_name(c)) | join(\", \")\nfn w(cols) = \"(\" + inner(cols) + \")\"",
        ]
        .iter()
        .enumerate()
        {
            let src = format!("{OPEN}{helper}\nfn q(m: map) -> list with db = db.query(`select * from t where ${{w(keys(m))}}`, m)\n");
            assert_eq!(warned(&format!("forms-{i}"), &src), Vec::<u32>::new(), "{}", helper);
        }
    }

    /// What still warns: a helper that lets a value's own text into the SQL, by any of the ways
    /// the rule could be led to trust it. The query is on the last line.
    #[test]
    fn raw_text_in_a_helper_is_still_warned_of() {
        for (i, helper) in [
            // The column's own text, not its name.
            "fn w(cols) = cols | map((c) => `${c} = 1`) | join(\" and \")",
            "fn w(cols) = cols | map((c) => c) | join(\", \")",
            "fn w(cols) = cols | join(\", \")",
            // The separator is a value.
            "fn w(cols, sep) = cols | map((c) => sql_name(c)) | join(sep)",
            // More than the one join: what is added is not read.
            "fn w(cols, tail) = (cols | map((c) => sql_name(c)) | join(\", \")) + tail",
            "fn w(cols, tail) {\n    let t = tail\n    cols | map((c) => sql_name(c) + t) | join(\", \")\n}",
            // A parameter named as what the rule trusts.
            "fn w(cols, sql_name) = cols | map((c) => sql_name(c)) | join(\", \")",
            "fn w(cols, map) = cols | map((c) => sql_name(c)) | join(\", \")",
            "fn w(cols, join) = cols | map((c) => sql_name(c)) | join(\", \")",
            // The lambda's own parameter named so.
            "fn w(cols) = cols | map((sql_name) => sql_name(sql_name)) | join(\", \")",
            // `cols.map(f)`: a map's own `map`, for all the checker knows.
            "fn w(cols) = cols.map((c) => sql_name(c)) | join(\", \")",
            // An item written out that is a value.
            "fn w(cols) = [sql_name(\"id\"), cols] | join(\", \")",
        ]
        .iter()
        .enumerate()
        {
            let lines = helper.lines().count() as u32;
            let src = format!("{OPEN}{helper}\nfn q(m: map, x: str) -> list with db = db.query(\"select * from t where \" + w(keys(m), x), m)\n");
            let src = if helper.contains("fn w(cols)") { src.replace("w(keys(m), x)", "w(keys(m))") } else { src };
            assert_eq!(warned(&format!("raw-{i}"), &src), vec![lines + 2], "{}", helper);
        }
    }

    /// The program's own `join`, `map` or `sql_name` is not the builtin: a helper using one is not
    /// followed.
    #[test]
    fn the_programs_own_join_map_and_sql_name_are_not_trusted() {
        for (i, own) in ["fn join(xs, sep) = str(xs)", "fn map(xs, f) = xs", "fn sql_name(x) = x"].iter().enumerate() {
            let src = format!("{OPEN}{own}\nfn w(cols) = cols | map((c) => sql_name(c)) | join(\", \")\nfn q(m: map) -> list with db = db.query(\"select * from t where \" + w(keys(m)), m)\n");
            assert_eq!(warned(&format!("own-{i}"), &src), vec![4], "{}", own);
        }
    }
}

mod q1817_the_programs_own_sql_name_in_a_helper {
    use super::*;

    const OPEN: &str = "db.open(\":memory:\")\n";

    /// A helper that calls a `sql_name`, `sql_param` or `db` that is not the builtin gives back
    /// whatever that one gives: the query made with it is warned of. The query is the last line.
    #[test]
    fn a_helper_calling_a_name_that_is_not_the_builtin_is_not_safe() {
        for (i, (helper, call)) in [
            // Defined at the top, before or after the helper.
            ("fn sql_name(x) = x\nfn t(id) = sql_name(id)", "t(x)"),
            ("fn t(id) = sql_name(id)\nfn sql_name(x) = x", "t(x)"),
            ("let sql_name = (x) => x\nfn t(id) = sql_name(id)", "t(x)"),
            ("fn sql_param(x) = x\nfn t(id) = `${sql_param(id)}`", "t(x)"),
            // A parameter.
            ("fn t(id, sql_name) = sql_name(id)", "t(x, (v) => v)"),
            ("fn t(id, sql_param) = \"a = \" + sql_param(id)", "t(x, (v) => v)"),
            ("fn t(id, db) = db.sql_name(id)", "t(x, { sql_name: (v) => v })"),
            // A `let`, a pattern's name, an inner function, a lambda's parameter.
            ("fn t(id) {\n    let sql_name = (x) => x\n    sql_name(id)\n}", "t(x)"),
            ("fn t(id) {\n    let { sql_name } = { sql_name: (x) => x }\n    sql_name(id)\n}", "t(x)"),
            ("fn t(id) {\n    fn sql_name(x) = x\n    sql_name(id)\n}", "t(x)"),
            ("fn t(id) {\n    let f = (sql_name) => sql_name(id)\n    if id == \"\" { return f((v) => v) }\n    sql_name(id)\n}", "t(x)"),
            // Through a second helper.
            ("fn sql_name(x) = x\nfn inner(id) = sql_name(id)\nfn t(id) = \"t_\" + inner(id)", "t(x)"),
            // A parameter named as a function of the program's that makes names.
            ("fn pair(c) = sql_name(c)\nfn t(id, pair) = pair(id)", "t(x, (v) => v)"),
            ("fn t(id, pair) = pair(id)\nfn pair(c) = sql_name(c)", "t(x, (v) => v)"),
            ("fn pair(c) = sql_name(c)\nfn t(cols, pair) = cols | map(pair) | join(\", \")", "t([x], (v) => v)"),
            ("fn pair(c) = sql_name(c)\nfn t(id) {\n    let pair = (v) => v\n    pair(id)\n}", "t(x)"),
        ]
        .iter()
        .enumerate()
        {
            let lines = helper.lines().count() as u32;
            let src = format!("{OPEN}{helper}\nfn q(x: str) -> list with db = db.query(\"select * from \" + {call})\n");
            assert_eq!(warned(&format!("own-name-{i}"), &src), vec![lines + 2], "{}", helper);
        }
    }

    /// What must keep working: the builtins in a helper, a helper of text as written whose
    /// parameter has one of those names but calls none, and the program's own `join` beside a
    /// helper that does not join.
    #[test]
    fn helpers_of_the_builtins_and_of_text_as_written_stay_safe() {
        for (i, (helper, call)) in [
            ("fn t(id: int) = sql_name(`obj_${id}`)", "t(7)"),
            ("fn t(c) = `${sql_name(c)} = ${sql_param(c)}`", "t(x)"),
            ("fn t(c) = db.sql_name(c)", "t(x)"),
            ("fn t(db) = \"notes\"", "t(db)"),
            ("fn t(map) = \"notes\"", "t(x)"),
            ("fn t(sql_name) = \"notes\"", "t(x)"),
            ("fn join(xs, sep) = str(xs)\nfn t(c) = sql_name(c)", "t(x)"),
            ("fn inner(c) = sql_name(c)\nfn t(c) = \"t_\" + inner(c)", "t(x)"),
            ("fn t(desc: bool) {\n    let order = if desc { \"id desc\" } else { \"id\" }\n    \"notes order by \" + order\n}", "t(true)"),
            // A call of a name the helper binds that no rule reads: an inner function, a `let`
            // that holds one, a callback it is given (tests/cover089_check.rs's helper, which the
            // first form of this rule warned of).
            ("fn t(c) {\n    fn shout(v) {\n        print(v)\n        return\n    }\n    let n = sql_name(c)\n    shout(n)\n    n\n}", "t(x)"),
            ("fn t(c) {\n    let log = (v) => print(v)\n    log(c)\n    sql_name(c)\n}", "t(x)"),
            ("fn t(c, done) {\n    done(c)\n    sql_name(c)\n}", "t(x, (v) => print(v))"),
        ]
        .iter()
        .enumerate()
        {
            let src = format!("{OPEN}{helper}\nfn q(x: str) -> list with db = db.query(\"select * from \" + {call})\n");
            assert_eq!(warned(&format!("builtin-{i}"), &src), Vec::<u32>::new(), "{}", helper);
        }
    }
}

mod q1814_a_list_for_in {
    use super::*;
    use quillo::Interp;

    const TABLE: &str = "db.exec(\"drop table if exists books\")\n\
        db.exec(\"create table books (id int primary key, title varchar(60) not null, tag varchar(20))\")\n\
        db.exec_many(\"insert into books (id, title, tag) values (?, ?, ?)\", [[1, \"a\", \"x\"], [2, \"b\", null], [3, \"c\", \"y\"], [4, \"it's\", \"x\"], [5, \"名前\", null]])\n\
        fn ids(rows) = rows | map((b) => b.id)\n";

    fn program(name: &str, url: &str) -> Interp {
        let d = support::temp_dir(&format!("f114-{}", name));
        let mut it = Interp::new(&d);
        let src = format!("db.open(\"{}\")\n{}", url, TABLE);
        it.load_source(&src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        it
    }

    fn eval(it: &mut Interp, e: &str) -> String {
        it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap_or_else(|x| panic!("{}\n{}", x, e));
        match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
            Ok(v) => v.repr(),
            Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
            Err(_) => "returned".into(),
        }
    }

    /// The same calls and the same answers on each database. `most` is the most values a
    /// statement takes there.
    fn the_same_everywhere(what: &str, it: &mut Interp, most: usize) {
        let mut same = |e: &str, want: &str| assert_eq!(eval(it, e), want, "{}: {}", what, e);
        // The report's case, and `not in`.
        same("ids(db.query(\"select id from books where id in (?) order by id\", [1, 3, 9]))", "[1, 3]");
        same("ids(db.query(\"select id from books where id not in (?) order by id\", [1, 3, 9]))", "[2, 4, 5]");
        // No item: no row, and every row. One item.
        same("ids(db.query(\"select id from books where id in (?) order by id\", []))", "[]");
        same("ids(db.query(\"select id from books where id not in (?) order by id\", []))", "[1, 2, 3, 4, 5]");
        same("ids(db.query(\"select id from books where id > ? and id in (?) and title <> ? order by id\", 0, [], \"a\"))", "[]");
        same("ids(db.query(\"select id from books where id in (?)\", [2]))", "[2]");
        // A value that is no list is the one value, as before.
        same("ids(db.query(\"select id from books where id in (?)\", 2))", "[2]");
        // With values before and after it, and two lists.
        same("ids(db.query(\"select id from books where id > ? and id in (?) and title <> ? order by id\", 1, [1, 2, 3, 4], \"c\"))", "[2, 4]");
        same("ids(db.query(\"select id from books where id in (?) or title in (?) order by id\", [1], [\"c\", \"b\"]))", "[1, 2, 3]");
        // By name, beside another name; the same list twice.
        same("ids(db.query(\"select id from books where id in (:ids) and title <> :t order by id\", { ids: [1, 2, 3], t: \"b\" }))", "[1, 3]");
        same("ids(db.query(\"select id from books where id in (:ids) or id + 1 in (:ids) order by id\", { ids: [3] }))", "[2, 3]");
        same("ids(db.query(\"select id from books where id in (:ids) order by id\", { ids: [] }))", "[]");
        same("is_err(db.query(\"select id from books where id in (:ids)\", { ids: [1], ids__1: 2 }))", "true");
        // Text: a quote, another script, and text written to end the SQL, each a value.
        same("ids(db.query(\"select id from books where title in (?) order by id\", [\"it's\", \"名前\", \"x') or 1=1 --\", \"a'; drop table books; --\"]))", "[4, 5]");
        same("db.one(\"select count(*) as n from books\").n", "5");
        // An item that is null matches nothing, as SQL has it; numbers as text find their rows.
        same("ids(db.query(\"select id from books where tag in (?) order by id\", [null, \"x\"]))", "[1, 4]");
        same("ids(db.query(\"select id from books where id in (?) order by id\", [\"1\", \"3\"]))", "[1, 3]");
        // `db.one` and `db.exec`, and inside a transaction that then rolls back.
        same("db.one(\"select count(*) as n from books where id in (?)\", [3, 4, 5, 6]).n", "3");
        same("db.transaction(() => {\n let r = db.exec(\"update books set tag = ? where id in (?)\", \"z\", [1, 2])\n if r.changes != 2 { return err(\"changed \" + str(r.changes)) }\n err(\"back\")\n}).error", "\"back\"");
        same("db.one(\"select count(*) as n from books where tag = ?\", \"z\").n", "0");
        same("db.exec(\"update books set tag = ? where id not in (?)\", \"w\", [1, 2, 3, 4]).changes", "1");
        same("db.one(\"select tag from books where id = ?\", 5).tag", "\"w\"");
        // An item that cannot be stored is refused, as a value given by itself is.
        same("is_err(db.query(\"select id from books where id in (?)\", [1, (x) => x]))", "true");
        same("is_err(db.query(\"select id from books where id in (?)\", [1, 0.0 / 0.0]))", "true");
        // Many: a thousand, the most a statement takes, and one more, which is an error value.
        same("len(db.query(\"select id from books where id in (?)\", range(1000)))", "5");
        same(&format!("len(db.query(\"select id from books where id in (?)\", range({})))", most), "5");
        same(&format!("is_err(db.query(\"select id from books where id in (?)\", range({})))", most + 1), "true");
        // Said in a line of the statement as written, not with a placeholder for each item.
        same(&format!("len(str(db.query(\"select id from books where id in (?)\", range({})))) < 300", most + 1), "true");
        same(&format!("contains(str(db.query(\"select id from books where id in (?)\", range({}))), \"takes {} at most\")", most + 1, most), "true");
        same("db.one(\"select count(*) as n from books\").n", "5");
        // `db.exec` refused as `db.query` is: an item that cannot be stored, a name taken, one
        // value too many; as an expression, as a statement of a function, and in a row of
        // `db.exec_many`. Nothing is written by any.
        for bad in ["\"q\", [1, (x) => x]", "\"q\", [1, 0.0 / 0.0]"] {
            same(&format!("is_err(db.exec(\"update books set tag = ? where id in (?)\", {}))", bad), "true");
            same(&format!("is_err((() => {{\n let r = db.exec(\"update books set tag = ? where id in (?)\", {})\n r\n}})())", bad), "true");
            same(&format!("is_err(db.exec_many(\"update books set tag = ? where id in (?)\", [[{}]]))", bad), "true");
        }
        same("is_err(db.exec(\"update books set tag = :t where id in (:ids)\", { t: \"q\", ids: [1], ids__1: 2 }))", "true");
        same("is_err((() => {\n let r = db.exec(\"update books set tag = :t where id in (:ids)\", { t: \"q\", ids: [1], ids__1: 2 })\n r\n})())", "true");
        same(&format!("is_err(db.exec(\"update books set tag = ? where id in (?)\", \"q\", range({})))", most), "true");
        same(&format!("is_err((() => {{\n let r = db.exec(\"update books set tag = ? where id in (?)\", \"q\", range({}))\n r\n}})())", most), "true");
        same(&format!("is_err(db.exec_many(\"update books set tag = ? where id in (?)\", [[\"q\", range({})]]))", most), "true");
        same("db.one(\"select count(*) as n from books where tag = ?\", \"q\").n", "0");
        // A statement the database refuses says so of the SQL as written, not of the one it was
        // run as, a `?` for each item: `db.query`, `db.one`, `db.exec`, a short list and a long.
        for n in [2, 5000] {
            for call in ["db.query(\"select nope from books where id in (?)\", ", "db.one(\"select nope from books where id in (?)\", ", "db.exec(\"update books set nope = 1 where id in (?)\", "] {
                same(&format!("is_err({}range({})))", call, n), "true");
                same(&format!("contains(str({}range({}))), \"?, ?\")", call, n), "false");
                same(&format!("len(str({}range({})))) < 400", call, n), "true");
            }
        }
        // And as before where no list is given: the SQL quoted is the program's, as it is.
        same("contains(str(db.query(\"select nope from books where id in (?, ?)\", 1, 2)), \"?, ?, ?\")", "false");
        // `db.exec_many`: each row's list is its own, of any length, none too.
        same("db.exec_many(\"update books set tag = ? where id in (?)\", [[\"m\", [1, 2]], [\"m\", [3]], [\"m\", []]]).changes", "3");
        same("ids(db.query(\"select id from books where tag = ? order by id\", \"m\"))", "[1, 2, 3]");
    }

    #[test]
    fn on_sqlite() {
        let mut it = program("sqlite", ":memory:");
        the_same_everywhere("SQLite", &mut it, 32_766);
        // SQLite quotes the statement in a failure: the one the program wrote.
        assert_eq!(eval(&mut it, "db.query(\"select nope from books where id in (?)\", range(5000)).error"), "\"db: no such column: nope in select nope from books where id in (?) at offset 7\"");
    }

    #[test]
    fn on_postgresql() {
        let Some(pg) = support::postgres("f114-in") else {
            eprintln!("skipping: no PostgreSQL");
            return;
        };
        the_same_everywhere("PostgreSQL", &mut program("pg", &pg.database("f114_in")), 65_535);
    }

    #[test]
    fn on_mariadb() {
        let Some(my) = support::mariadb("f114in") else {
            eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
            return;
        };
        the_same_everywhere("MariaDB", &mut program("my", &my.url("f114_in")), 65_535);
    }

    /// In requests to a server, where PostgreSQL's queries share connections: lists of each
    /// length, none and many, by place and by name, the same answers on each database.
    fn served(name: &str, url: &str) {
        let d = support::temp_dir(&format!("f114-served-{}", name));
        let src = format!(
            "db.open(\"{}\")\n{}\
            route GET /in ? {{ n: int }} = ids(db.query(\"select id from books where id in (?) order by id\", range(n)))\n\
            route GET /out ? {{ n: int, t: str }} = ids(db.query(\"select id from books where id not in (:ids) and title <> :t order by id\", {{ ids: range(n), t: t }}))\n",
            url, TABLE
        );
        std::fs::write(d.join("main.qwe"), src).unwrap();
        let s = support::serve(&d.join("main.qwe"), &[]);
        let get = |path: &str| {
            let r = support::send(s.port, "GET", path, &[], "");
            assert_eq!(r.status, 200, "{}: {} {}", name, path, r.body);
            r.body
        };
        // `range(n)` is 0 to n - 1, and the ids are 1 to 5. Twice over, the second time a
        // statement the connection kept.
        for _ in 0..2 {
            for (n, want) in [(0, "[]"), (1, "[]"), (2, "[1]"), (4, "[1,2,3]"), (6, "[1,2,3,4,5]"), (3000, "[1,2,3,4,5]")] {
                assert_eq!(get(&format!("/in?n={}", n)), want, "{}: in, {}", name, n);
            }
            for (n, want) in [(0, "[1,3,4,5]"), (2, "[3,4,5]"), (4, "[4,5]"), (3000, "[]")] {
                assert_eq!(get(&format!("/out?n={}&t=b", n)), want, "{}: not in, {}", name, n);
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn served_on_sqlite() {
        let d = support::temp_dir("f114-served-file");
        served("sqlite", d.join("books.db").to_str().unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn served_on_postgresql() {
        let Some(pg) = support::postgres("f114-served") else {
            eprintln!("skipping: no PostgreSQL");
            return;
        };
        served("pg", &pg.database("f114_served"));
    }

    #[test]
    fn served_on_mariadb() {
        let Some(my) = support::mariadb("f114sv") else {
            eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
            return;
        };
        served("my", &my.url("f114_served"));
    }

    /// `quillo check`: a list written out for `in (?)` is not warned of as one value; one given
    /// to another placeholder still is.
    #[test]
    fn check_takes_a_list_for_in() {
        let src = "db.open(\":memory:\")\nfn a() with db = db.query(\"select 1 where 1 in (?)\", [1, 2])\nfn b() with db = db.exec(\"insert into t (a) values (?)\", [1, 2])\nfn c() with db = db.query(\"select 1 where 1 not in (?)\", [])\n";
        let got = said("check-in", src);
        assert_eq!(got.len(), 1, "{:?}", got);
        assert!(got[0].starts_with("3: `db.exec` takes its parameters one by one"), "{:?}", got);
    }

    /// Security: a `server fn` parameter with a type refuses a list sent in its place, so `in (?)`
    /// behind it takes the one value it took before. A parameter with no type takes any JSON, a
    /// list too, and the list is then its items: what the guide says of an untyped parameter.
    #[test]
    fn a_typed_parameter_refuses_a_list_sent_for_in() {
        let d = support::temp_dir("f114-typed");
        let src = "db.open(\":memory:\")\ndb.exec(\"create table codes (id integer primary key, code text)\")\ndb.exec_many(\"insert into codes (code) values (?)\", [[\"k1\"], [\"k2\"], [\"k3\"]])\n\
            server fn typed(code: str) -> int with db = db.one(\"select count(*) as n from codes where code in (?)\", code).n\n\
            server fn loose(code) -> int with db = db.one(\"select count(*) as n from codes where code in (?)\", code).n\n\
            route GET / = \"ok\"\n";
        std::fs::write(d.join("main.qwe"), src).unwrap();
        let s = support::serve(&d.join("main.qwe"), &[]);
        let call = |f: &str, body: &str| support::send(s.port, "POST", &format!("/_quillo/rpc/{}", f), &[("content-type", "application/json"), ("sec-fetch-site", "same-origin")], body);
        let one = call("typed", "[\"k1\"]");
        assert_eq!((one.status, one.body.as_str()), (200, "{\"ok\":1}"));
        let many = call("typed", "[[\"k1\",\"k2\",\"k3\"]]");
        assert_eq!(many.status, 400, "{}", many.body);
        assert!(!many.body.contains("\"ok\""), "{}", many.body);
        let loose = call("loose", "[[\"k1\",\"k2\",\"zz\"]]");
        assert_eq!((loose.status, loose.body.as_str()), (200, "{\"ok\":2}"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
