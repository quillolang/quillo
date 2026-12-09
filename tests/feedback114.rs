//! FEEDBACK114.md: what the study of a built-in ORM found that needs no ORM. Q-1816: `quillo
//! check` warned of SQL injection where the guide's pairs for an update (`map` of `sql_name` and
//! `sql_param`, joined) were moved into a helper function. Q-1817, found on the way: a helper that
//! calls the program's own `sql_name` (one defined at the top, a parameter, a `let`) was taken for
//! one that makes names, so SQL built from a value through it was not warned of. Q-1814: a list
//! given to a placeholder alone in `in (...)` is its items, on SQLite, PostgreSQL and MySQL alike.
//! Branch feedback114. Q-1818: a value nested very deep, answered by a `server fn`, given to
//! `set_session` or answered `live`, stopped the server; Q-1819: a message that shows a value's
//! start wrote the whole value first (branch feedback114-q1818). Q-1810: the answer of a `server fn` or a tool, and a component's prop, declared
//! a record are that record, its fields and no other (branch feedback114-q1810).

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

mod q1810_a_door_gives_the_record_it_declares {
    use super::*;

    const SECRET: &str = "argon2-SECRET";

    /// A table with columns no page should see, and the types that leave them out.
    const PROGRAM: &str = r#"db.open(":memory:")
db.exec("create table users (id integer primary key, name text not null, email text not null, password_hash text not null, team integer)")
db.exec("insert into users (name, email, password_hash, team) values ('Ada', 'ada@example.com', 'argon2-SECRET', 1), ('Zoë', 'zoe@example.com', 'argon2-SECRET', 1)")

type Public = { id: int, name: str }
type Member = { id: int, name: str, role: str = "member", team: int? }
type Team = { lead: Public, members: list<Public> }
type Node = { v: int, kids: list<Node> }

fn row(id: int) with db = db.one("select * from users where id = ?", id)
fn rows() with db = db.query("select * from users order by id")

server fn me() -> Public with db = row(1)
server fn everyone() -> list<Public> with db = rows()
server fn nobody() -> list<Public> with db = db.query("select * from users where id < 0")
server fn maybe(id: int) -> Public? with db = row(id)
server fn either(id: int) -> Public | str with db = if id == 0 { "none" } else { row(id) }
server fn shape() -> { user: Public, n: int, more: map } with db = { user: row(1), n: 2, more: row(1), beside: "kept" }
server fn team() -> Team with db = { lead: row(1), members: rows(), budget: 9 }
server fn member() -> Member with db = db.one("select *, 'lead' as role from users where id = 2")
server fn no_role() -> Member with db = row(2)
server fn made() -> Public = Public({ id: 7, name: "made" })
server fn tree() -> Node = { v: 1, x: "argon2-SECRET", kids: [{ v: 2, x: "argon2-SECRET", kids: [{ v: 3, x: "argon2-SECRET", kids: [] }] }] }
fn grown(n: int) {
    let t = { v: 0, x: "argon2-SECRET", kids: [] }
    for i in range(n) {
        t = { v: i + 1, x: "argon2-SECRET", kids: [t] }
    }
    return t
}
server fn deep(n: int) -> Node = grown(n)
fn levels(t) {
    let at = t
    let n = 0
    let fields = 0
    for i in range(100000) {
        n = n + 1
        fields = fields + len(keys(at))
        if len(at.kids) == 0 {
            return [n, fields]
        }
        at = at.kids[0]
    }
    return [n, fields]
}
type Shown = Public
type Score = { id: int, score: float, tags: list<str>, extra: map, who: Public?, all: list<Public> }
type Noted = { id: int, note: str? = "none" }
server fn exact_row() -> Public with db = db.one("select id, name from users where id = 1")
server fn exact_rows() -> list<Public> with db = db.query("select id, name from users order by id")
server fn alias() -> Shown with db = row(1)
server fn big(n: int) -> Public {
    let m = { id: 1, name: "Ada" }
    for i in range(n) {
        m = set(m, `k${i}`, "argon2-SECRET")
    }
    return m
}
server fn score(wide: bool, who) -> Score {
    let s = { id: 1, score: 1.5, tags: ["a", "b"], extra: { k: 1 }, who: who, all: [{ id: 2, name: "Zoë" }] }
    return if wide { set(s, "password_hash", "argon2-SECRET") } else { s }
}
type Bag = { id: int, items: list, either: list<int> | str, anything: any }
server fn bag(wide: bool) -> Bag {
    let b = { id: 1, items: [1, "two", { password_hash: "kept: `list` says nothing of its items" }], either: [1, 2], anything: [3] }
    return if wide { set(b, "password_hash", "argon2-SECRET") } else { b }
}
type Priced = { id: int, total: dec }
type Rows = list<Public>
server fn sums() -> { total: dec, w: float } = json.parse("{\"total\":5,\"w\":5,\"x\":1}")
server fn priced() -> list<Priced> = json.parse("[{\"id\":1,\"total\":5,\"x\":\"argon2-SECRET\"}]")
server fn not_it() -> list<Public> = json.parse("[{\"id\":1,\"password_hash\":\"argon2-SECRET\"},7,null,[{\"password_hash\":\"in a list, no record\"}]]")
server fn mixed() -> list<Public | Team> = json.parse("[{\"lead\":{\"id\":1,\"name\":\"a\",\"x\":\"argon2-SECRET\"},\"members\":[],\"x\":\"argon2-SECRET\"},{\"id\":\"neither\",\"x\":\"argon2-SECRET\"},\"text\",[1]]")
server fn lists() -> list<list<Public> | str> = json.parse("[[{\"id\":1,\"x\":\"argon2-SECRET\"}],\"text\"]")
server fn named() -> Rows | str = json.parse("[{\"id\":1,\"x\":\"argon2-SECRET\"},{\"id\":2,\"name\":\"b\",\"x\":\"argon2-SECRET\"}]")
server fn noted(note) -> Noted = if note == null { { id: 1, x: "argon2-SECRET" } } else { { id: 1, note: note } }
server fn deep_exact(n: int) -> Node {
    let t = { v: 0, kids: [] }
    for i in range(n) {
        t = { v: i + 1, kids: [t] }
    }
    return t
}
server fn short() -> Public with db = db.one("select id from users where id = 1")
server fn failed() -> Public = err("no such user")
server fn untyped() with db = row(1)
server fn loose() -> map with db = row(1)
server fn number() -> int = 3
fn plain() -> Public with db = row(1)

/// The first user.
server fn mcp first_user() -> Public with db = row(1)

/// The first user, to AI clients only.
fn mcp tool_only() -> list<Public> with db = rows()

component Card(u: Public, all: list<Public>, raw, n: int) {
    state k = n
    <button onclick={() => { k = k + 1 }}>{u.name} {len(all)} {k}</button>
}

component Tree(t: Node) {
    state open = false
    <button onclick={() => { open = !open }}>{t.v}</button>
}

component Own() {
    state u = me()
    state l = everyone()
    <button onclick={() => { u = me() }}>{u.name}</button>
}

route GET / = <html><body><Card u={row(1)} all={rows()} raw={{ id: 1 }} n={1}/><Own/></body></html>
route GET /wrong = <html><body><Card u={db.one("select id from users where id = 1")} all={[]} raw={1} n={1}/></body></html>
route GET /exact = <html><body><Card u={db.one("select id, name from users where id = 2")} all={db.query("select id, name from users")} raw={null} n={2}/></body></html>
route GET /tree ? { n: int } = <html><body><Tree t={grown(n)}/></body></html>
route GET /plain = plain()
route GET /called = me()
route POST /login = set_session({ user: "ana" })
"#;

    struct App {
        s: support::Server,
        d: PathBuf,
    }

    impl Drop for App {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.d);
        }
    }

    fn app(name: &str) -> App {
        let d = support::temp_dir(&format!("f114-q1810-{}", name));
        std::fs::write(d.join("main.qwe"), PROGRAM).unwrap();
        let s = support::serve(&d.join("main.qwe"), &[]);
        App { s, d }
    }

    impl App {
        fn call(&self, f: &str, body: &str) -> (u16, String) {
            let r = support::send(self.s.port, "POST", &format!("/_quillo/rpc/{}", f), &[("content-type", "application/json"), ("sec-fetch-site", "same-origin")], body);
            (r.status, r.body)
        }

        fn ok(&self, f: &str, body: &str) -> String {
            let (status, text) = self.call(f, body);
            assert_eq!(status, 200, "{}: {}", f, text);
            text
        }

        fn get(&self, path: &str) -> (u16, String) {
            let r = support::send(self.s.port, "GET", path, &[], "");
            (r.status, r.body)
        }
    }

    /// The report's repro and each form of a type with a record in it: the record alone, a list
    /// of it (none, two), optional, in a union, in a map shape, in another record, with a default.
    #[test]
    fn a_server_fn_answers_with_the_records_fields() {
        let a = app("answers");
        assert_eq!(a.ok("me", "[]"), r#"{"ok":{"id":1,"name":"Ada"}}"#);
        assert_eq!(a.ok("everyone", "[]"), r#"{"ok":[{"id":1,"name":"Ada"},{"id":2,"name":"Zoë"}]}"#);
        assert_eq!(a.ok("nobody", "[]"), r#"{"ok":[]}"#);
        assert_eq!(a.ok("maybe", "[2]"), r#"{"ok":{"id":2,"name":"Zoë"}}"#);
        assert_eq!(a.ok("maybe", "[99]"), r#"{"ok":null}"#);
        assert_eq!(a.ok("either", "[1]"), r#"{"ok":{"id":1,"name":"Ada"}}"#);
        assert_eq!(a.ok("either", "[0]"), r#"{"ok":"none"}"#);
        assert_eq!(a.ok("team", "[]"), r#"{"ok":{"lead":{"id":1,"name":"Ada"},"members":[{"id":1,"name":"Ada"},{"id":2,"name":"Zoë"}]}}"#);
        // An optional field that is there stays, in the record's order.
        assert_eq!(a.ok("member", "[]"), r#"{"ok":{"id":2,"name":"Zoë","role":"lead","team":1}}"#);
        // A field with a default that the answer lacks is refused, as it was: an answer is
        // checked as it is before it is narrowed.
        assert_eq!(a.call("no_role", "[]").0, 500);
        // Made by its constructor already: as it is.
        assert_eq!(a.ok("made", "[]"), r#"{"ok":{"id":7,"name":"made"}}"#);
        assert_eq!(a.ok("tree", "[]"), r#"{"ok":{"v":1,"kids":[{"v":2,"kids":[{"v":3,"kids":[]}]}]}}"#);
    }

    /// What is already the record is sent as it is, and says the same: a row of the record's
    /// columns, a list of them, a record behind a type that names it, floats, lists and maps in
    /// fields, a null field. One key more anywhere and it is dropped: at 62, 63, 64
    /// and 65 keys beside the record's two, and 300.
    #[test]
    fn a_value_that_is_the_record_already_is_as_it_is() {
        let a = app("exact");
        assert_eq!(a.ok("exact_row", "[]"), r#"{"ok":{"id":1,"name":"Ada"}}"#);
        assert_eq!(a.ok("exact_rows", "[]"), r#"{"ok":[{"id":1,"name":"Ada"},{"id":2,"name":"Zoë"}]}"#);
        assert_eq!(a.ok("alias", "[]"), r#"{"ok":{"id":1,"name":"Ada"}}"#);
        for n in [0, 1, 61, 62, 63, 64, 65, 300] {
            assert_eq!(a.ok("big", &format!("[{}]", n)), r#"{"ok":{"id":1,"name":"Ada"}}"#, "{}", n);
        }
        let who = r#"{"id":3,"name":"Bo"}"#;
        let all = r#"[{"id":2,"name":"Zoë"}]"#;
        for wide in [false, true] {
            assert_eq!(a.ok("score", &format!("[{},null]", wide)), format!(r#"{{"ok":{{"id":1,"score":1.5,"tags":["a","b"],"extra":{{"k":1}},"who":null,"all":{}}}}}"#, all), "{}", wide);
            assert_eq!(
                a.ok("score", &format!(r#"[{},{{"id":3,"name":"Bo","email":"argon2-SECRET"}}]"#, wide)),
                format!(r#"{{"ok":{{"id":1,"score":1.5,"tags":["a","b"],"extra":{{"k":1}},"who":{},"all":{}}}}}"#, who, all),
                "{}",
                wide
            );
        }
        // A list with no item type, a union of a list and text, `any`: as given, in the record
        // or beside a key that is dropped.
        for wide in [false, true] {
            assert_eq!(
                a.ok("bag", &format!("[{}]", wide)),
                r#"{"ok":{"id":1,"items":[1,"two",{"password_hash":"kept: `list` says nothing of its items"}],"either":[1,2],"anything":[3]}}"#,
                "{}",
                wide
            );
        }
        // A default is the constructor's to put in: an answer without the field is sent without.
        assert_eq!(a.ok("noted", "[null]"), r#"{"ok":{"id":1}}"#);
        assert_eq!(a.ok("noted", "[\"mine\"]"), r#"{"ok":{"id":1,"note":"mine"}}"#);
        for n in [0, 1, 3, 4, 5, 7, 8, 9, 40] {
            let text = a.ok("deep_exact", &format!("[{}]", n));
            assert_eq!(text.matches("\"v\":").count(), n + 1, "{}: {}", n, text);
        }
        let (status, html) = a.get("/exact");
        assert_eq!(status, 200, "{}", html);
        assert!(
            html.contains("data-p=\"{&quot;u&quot;:{&quot;id&quot;:2,&quot;name&quot;:&quot;Zoë&quot;},&quot;all&quot;:[{&quot;id&quot;:1,&quot;name&quot;:&quot;Ada&quot;},{&quot;id&quot;:2,&quot;name&quot;:&quot;Zoë&quot;}],&quot;raw&quot;:null,&quot;n&quot;:2}\""),
            "{}",
            html
        );
    }

    /// Only fields are dropped. A number is not made another kind (a parameter's `dec` and
    /// `float` are; an answer's are as the function gave them, in a map shape and in a record in
    /// a list), and an answer with no record in its type is the very value. A list's item that
    /// is not the record, which a list's type does not check, loses its other fields all the
    /// same; in a union, by the name it fits, or by the first record named.
    #[test]
    fn nothing_but_the_other_fields_is_changed() {
        let a = app("only");
        assert_eq!(a.ok("sums", "[]"), r#"{"ok":{"total":5,"w":5,"x":1}}"#);
        assert_eq!(a.ok("priced", "[]"), r#"{"ok":[{"id":1,"total":5}]}"#);
        assert_eq!(a.ok("not_it", "[]"), r#"{"ok":[{"id":1},7,null,[{"password_hash":"in a list, no record"}]]}"#);
        assert_eq!(a.ok("mixed", "[]"), r#"{"ok":[{"lead":{"id":1,"name":"a"},"members":[]},{"id":"neither"},"text",[1]]}"#);
        assert_eq!(a.ok("lists", "[]"), r#"{"ok":[[{"id":1}],"text"]}"#);
        assert_eq!(a.ok("named", "[]"), r#"{"ok":[{"id":1},{"id":2,"name":"b"}]}"#);
    }

    /// A map shape is not a record: the record inside it is narrowed, the shape's own other keys
    /// and a field declared `map` are as the function gave them.
    #[test]
    fn a_map_shape_keeps_its_keys_and_narrows_the_record_in_it() {
        let a = app("shape");
        let j: serde_json::Value = serde_json::from_str(&a.ok("shape", "[]")).unwrap();
        assert_eq!(j["ok"]["user"], serde_json::json!({ "id": 1, "name": "Ada" }));
        assert_eq!(j["ok"]["beside"], "kept");
        assert_eq!(j["ok"]["more"]["password_hash"], SECRET);
    }

    /// Valid forms that keep working as they did: no type, `map`, a scalar, an error the program
    /// wrote, a function that is no door (`plain`, sent by a route), and a door's answer that
    /// lacks a field, refused as before with nothing of it sent.
    #[test]
    fn what_is_not_a_record_at_a_door_is_as_before() {
        let a = app("before");
        assert!(a.ok("untyped", "[]").contains(SECRET));
        assert!(a.ok("loose", "[]").contains(SECRET));
        assert_eq!(a.ok("number", "[]"), r#"{"ok":3}"#);
        let (status, text) = a.call("failed", "[]");
        assert!(text.contains("no such user") && !text.contains("\"ok\""), "{} {}", status, text);
        let (status, text) = a.get("/plain");
        assert_eq!(status, 200, "{}", text);
        assert!(text.contains(SECRET), "{}", text);
        let (status, text) = a.call("short", "[]");
        assert_eq!(status, 500, "{}", text);
        assert!(!text.contains("\"ok\"") && !text.contains("name"), "{}", text);
    }

    /// The door's function called in the program gives the same record: a route that sends it,
    /// and a component's state in the page's HTML, where the report found the hash.
    #[test]
    fn the_page_and_a_route_hold_what_the_door_gives() {
        let a = app("page");
        assert_eq!(a.get("/called"), (200, r#"{"id":1,"name":"Ada"}"#.to_string()));
        let (status, html) = a.get("/");
        assert_eq!(status, 200, "{}", html);
        assert!(html.contains("data-s=\"{&quot;u&quot;:{&quot;id&quot;:1,&quot;name&quot;:&quot;Ada&quot;},&quot;l&quot;:[{&quot;id&quot;:1,&quot;name&quot;:&quot;Ada&quot;},{&quot;id&quot;:2,&quot;name&quot;:&quot;Zoë&quot;}]}\""), "{}", html);
        // A component's props: the record and the list of it narrowed, an untyped prop and a
        // scalar as given.
        assert!(
            html.contains("data-p=\"{&quot;u&quot;:{&quot;id&quot;:1,&quot;name&quot;:&quot;Ada&quot;},&quot;all&quot;:[{&quot;id&quot;:1,&quot;name&quot;:&quot;Ada&quot;},{&quot;id&quot;:2,&quot;name&quot;:&quot;Zoë&quot;}],&quot;raw&quot;:{&quot;id&quot;:1},&quot;n&quot;:1}\""),
            "{}",
            html
        );
        assert!(!html.contains(SECRET) && !html.contains("example.com"), "{}", html);
        // A prop that is not of its type is refused as it was.
        let (status, html) = a.get("/wrong");
        assert_eq!(status, 500, "{}", html);
    }

    /// A tool's answer, to an AI client: `server fn mcp` and `fn mcp` alike.
    #[test]
    fn a_tool_answers_with_the_records_fields() {
        let a = app("tool");
        for (name, want) in [("first_user", serde_json::json!({ "id": 1, "name": "Ada" })), ("tool_only", serde_json::json!([{ "id": 1, "name": "Ada" }, { "id": 2, "name": "Zoë" }]))] {
            let body = format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"_meta":{{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{{}}}},"name":"{}","arguments":{{}}}}}}"#,
                name
            );
            let r = support::send(a.s.port, "POST", "/login", &[("sec-fetch-site", "same-origin")], "");
            let cookie = r.header("set-cookie").unwrap_or_else(|| panic!("no session: {} {}", r.status, r.body)).split(';').next().unwrap().to_string();
            let headers = [("Content-Type", "application/json"), ("Cookie", cookie.as_str()), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", name)];
            let r = support::send(a.s.port, "POST", "/_quillo/mcp", &headers, &body);
            assert_eq!(r.status, 200, "{}: {}", name, r.body);
            assert!(!r.body.contains(SECRET) && !r.body.contains("example.com"), "{}: {}", name, r.body);
            let j: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{}: {} {}", name, e, r.body));
            assert!(r.body.contains("Ada"), "{}: {}", name, r.body);
            if want.is_object() {
                assert_eq!(j["result"]["structuredContent"], want, "{}", j);
            }
        }
    }

    /// A record nested in itself is narrowed at every level, past the 64 an answer is checked to
    /// as well: at no depth is a field the record lacks sent.
    #[test]
    fn a_nested_record_is_narrowed_to_its_end_or_refused() {
        let a = app("deep");
        for n in [0, 1, 31, 32, 33, 63, 64, 65, 120, 300] {
            let (status, text) = a.call("deep", &format!("[{}]", n));
            assert!(!text.contains(SECRET) && !text.contains("\"x\""), "{}: {}", n, &text[..text.len().min(300)]);
            assert_eq!(status, 200, "{}: {}", n, &text[..text.len().min(300)]);
            assert_eq!(text.matches("\"v\":").count(), n + 1, "{}", n);
        }
        // Past the most a value is walked (`value::DEEPEST`), refused whole, a component's prop
        // as a door's answer. (An answer between 2,000 and 10,000 levels is in the test below,
        // which sends none: sent, one that deep stops a debug build's server whatever its type,
        // FEEDBACK114.md, Q-1818.)
        for n in [600, 5001, 6000] {
            let (status, text) = a.call("deep", &format!("[{}]", n));
            assert!(!text.contains(SECRET) && !text.contains("\"x\""), "{}: {} {}", n, status, &text[..text.len().min(300)]);
            assert_eq!(status == 200, n < 5000, "{}: {}", n, &text[..text.len().min(300)]);
        }
        for n in [0, 3, 6000] {
            let (status, html) = a.get(&format!("/tree?n={}", n));
            assert!(!html.contains(SECRET) && !html.contains("&quot;x&quot;"), "{}: {} {}", n, status, &html[..html.len().min(300)]);
            assert_eq!(status, if n < 5000 { 200 } else { 500 }, "{}", n);
            assert_eq!(html.matches("&quot;v&quot;:").count(), if n < 5000 { n + 1 } else { 0 }, "{}", n);
        }
    }

    /// The most levels, and one more: 4,999 records, each in the list of the one above, with the
    /// last one's empty list are 10,000 levels, narrowed at every one (two fields a record);
    /// 5,000 are 10,001 and refused with what is wrong, which the log has (it shows the start of
    /// the value, as every wrong answer's line does) and a visitor does not (the test above).
    /// Called in the program, where a door's function answers as it does to the browser.
    #[test]
    fn the_deepest_answer_and_one_past_it() {
        let d = support::temp_dir("f114-q1810-deepest");
        let mut it = quillo::Interp::new(&d);
        it.load_source(PROGRAM, "app.qwe").unwrap_or_else(|e| panic!("{}", e));
        let mut eval = |e: &str| {
            it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap_or_else(|x| panic!("{}\n{}", x, e));
            match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
                Ok(v) => v.repr(),
                Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
                Err(_) => "returned".into(),
            }
        };
        assert_eq!(eval("return levels(grown(3))"), "[4, 12]");
        for n in [0, 1, 64, 2000, 4998, 4999] {
            assert_eq!(eval(&format!("return levels(deep({}))", n)), format!("[{}, {}]", n + 1, 2 * (n + 1)), "{}", n);
        }
        for n in [5000, 5001, 9000] {
            let got = eval(&format!("return levels(deep({}))", n));
            assert!(got.starts_with("ERROR: `deep` must return Node") && got.ends_with("(is nested more than 10000 deep)"), "{}: {}", n, &got[..got.len().min(200)]);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `quillo check` on the program: nothing said of it, and a read of a field the declared
    /// record lacks is an error, from a door's answer as from any function's.
    #[test]
    fn check_refuses_a_read_past_the_record() {
        assert_eq!(said("q1810-clean", PROGRAM), Vec::<String>::new());
        let src = "type Public = { id: int, name: str }\nserver fn me() -> Public = { id: 1, name: \"a\", email: \"e\" }\nlet e = me().email\nprint(e)\n";
        let got = said("q1810-read", src);
        assert!(got.iter().any(|m| m.starts_with("3:") && m.contains("no field `email`")), "{:?}", got);
    }
}

mod q1818_a_very_deep_value_at_a_door {
    use super::*;

    const PROGRAM: &str = r#"fn grown(n: int) {
    let t = { v: 0, kids: [] }
    for i in range(n) {
        t = { v: i + 1, kids: [t] }
    }
    return t
}
server fn nested(n: int) = grown(n)
server fn failed(n: int) = err(grown(n))
server fn kinds() = { d: dec("1.50"), big: 9007199254740993, one: { "$x": [1, 2.5, null, true] }, text: "a\"b<é>", none: [], empty: {} }
server fn once(n: int) with db = idempotent(() => grown(n))
server fn once_failed(n: int) with db = idempotent(() => err(grown(n)))
server fn once_alone(n: int) with db = idempotent({ transaction: false }, () => err(grown(n)))
server fn once_mine(n: int) with db = idempotent({ user: "u7" }, () => grown(n))
fn marks(n: int) {
    let t = { "$a": 1 }
    for i in range(n) {
        t = { "$a": t }
    }
    return t
}
route POST /marks ? { n: int } {
    set_session({ user: "a", data: marks(n) })
    return "set"
}
route POST /session ? { n: int } {
    set_session({ user: "a", data: grown(n) })
    return "set"
}
server fn load(n: int, hidden: bool) {
    let t = { v: 0, kids: if hidden { [int("x")] } else { [] } }
    for i in range(n) {
        t = { v: i + 1, kids: [t] }
    }
    return t
}
component Tree(n: int, hidden: bool) {
    state t = live(load, n, hidden)
    <button onclick={() => { t = null }}>{type_of(t)}</button>
}
route GET /tree ? { n: int, hidden: bool = false } = <html><body><Tree n={n} hidden={hidden}/></body></html>
route GET / = "ok"
"#;

    struct App {
        s: support::Server,
        d: PathBuf,
    }

    impl Drop for App {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.d);
        }
    }

    fn app(name: &str, opts: &[&str]) -> App {
        let d = support::temp_dir(&format!("f114-q1818-{}", name));
        std::fs::write(d.join("main.qwe"), format!("db.open(\"{}\")\n{}", d.join("app.db").to_str().unwrap(), PROGRAM)).unwrap();
        let s = support::serve_with(&d.join("main.qwe"), opts);
        App { s, d }
    }

    impl App {
        fn call(&self, f: &str, body: &str, live: bool) -> (u16, String) {
            self.call_with(f, body, if live { &[("x-quillo-live", "1")] } else { &[] })
        }

        fn call_with(&self, f: &str, body: &str, more: &[(&str, &str)]) -> (u16, String) {
            let mut headers = vec![("content-type", "application/json"), ("sec-fetch-site", "same-origin")];
            headers.extend_from_slice(more);
            let r = support::send(self.s.port, "POST", &format!("/_quillo/rpc/{}", f), &headers, body);
            (r.status, r.body)
        }

        /// The server answers still.
        fn lives(&self) -> bool {
            support::send(self.s.port, "GET", "/", &[], "").status == 200
        }
    }

    /// How many maps deep an answer's JSON goes, by its `"v":`.
    fn maps(text: &str) -> usize {
        text.matches("\"v\":").count()
    }

    /// The report's repro: 20,000 maps, each in the list of the one above, answered whole, and
    /// the server answers the next call. One map, none (a number), and an error's payload as
    /// deep, with `--max-memory` and without: the same text either way.
    #[test]
    fn a_server_fn_answers_a_value_nested_very_deep() {
        let plain = app("door", &[]);
        let held = app("door-held", &["--max-memory", "512MB"]);
        for n in [0, 1, 127, 128, 129, 2000] {
            let (a, b) = (plain.call("nested", &format!("[{}]", n), false), held.call("nested", &format!("[{}]", n), false));
            assert_eq!(a.0, 200, "{}", n);
            assert_eq!(maps(&a.1), n + 1, "{}", n);
            assert_eq!(a, b, "{}", n);
        }
        // Past what a debug build's stack took before (3,000) and a release build's (15,000).
        for n in [3000, 20000] {
            let (status, text) = plain.call("nested", &format!("[{}]", n), false);
            assert_eq!((status, maps(&text)), (200, n + 1), "{}", n);
            assert!(text.starts_with(&format!("{{\"ok\":{{\"v\":{},\"kids\":[{{\"v\":{},", n, n - 1)) && text.ends_with("]}}"), "{}", n);
            let (status, text) = plain.call("failed", &format!("[{}]", n), false);
            assert_eq!((status, maps(&text)), (200, n + 1), "{}", n);
            assert!(text.starts_with("{\"err\":{\"v\":"), "{}", &text[..40]);
            assert!(plain.lives(), "{}", n);
        }
        // Every mark an answer has is written as it was: a decimal, an int past what JavaScript
        // holds, a one-key map whose key starts with `$`, quotes and other letters in a text.
        let want = r#"{"ok":{"d":{"$dec":"1.50"},"big":{"$int":"9007199254740993"},"one":{"$":["$x",[1,2.5,null,true]]},"text":"a\"b<é>","none":[],"empty":{}}}"#;
        assert_eq!(plain.call("kinds", "[]", false), (200, want.to_string()));
        assert_eq!(held.call("kinds", "[]", false), (200, want.to_string()));
    }

    /// An answer kept by `idempotent` is written by the same writer: deep, and a second call
    /// with the key gets the first one's.
    #[test]
    fn an_idempotent_answer_nested_very_deep() {
        let a = app("idem", &[]);
        for n in [1, 3000] {
            // Its value, an error it wrote (in a transaction, which is not kept, and outside
            // one, which is), and one kept for a user the program names.
            for (f, starts) in [("once", "{\"ok\":{\"v\":"), ("once_failed", "{\"err\":{\"v\":"), ("once_alone", "{\"err\":{\"v\":"), ("once_mine", "{\"ok\":{\"v\":")] {
                let (body, key) = (format!("[{}]", n), format!("key-{}-{}", f, n));
                let first = a.call_with(f, &body, &[("idempotency-key", &key)]);
                assert_eq!((first.0, maps(&first.1)), (200, n + 1), "{} {}", f, n);
                assert!(first.1.starts_with(starts), "{} {}: {}", f, n, &first.1[..40]);
                assert_eq!(a.call_with(f, &body, &[("idempotency-key", &key)]), first, "{} {}", f, n);
                assert!(a.lives(), "{} {}", f, n);
            }
        }
    }

    /// A `live` answer: 4,999 maps (9,999 levels with their lists, and the last one's empty
    /// list the 10,000th) is answered, one more is refused with `internal error`, 200,000 too,
    /// and the server answers on.
    #[test]
    fn a_live_answer_is_held_to_the_deepest_a_value_goes() {
        let a = app("live", &[]);
        for n in [0, 3, 2000] {
            let (status, text) = a.call("nested", &format!("[{}]", n), true);
            assert_eq!((status, maps(&text)), (200, n + 1), "{}", n);
            assert!(text.contains("\"topics\":"), "{}", n);
        }
        for n in [5000, 5001, 200000] {
            let (status, text) = a.call("nested", &format!("[{}]", n), true);
            assert_eq!(status, 500, "{}: {}", n, &text[..text.len().min(200)]);
            assert!(text.contains("internal error") && !text.contains("\"v\""), "{}: {}", n, &text[..text.len().min(200)]);
            assert!(a.lives(), "{}", n);
        }
        // An error's payload as deep is refused the same.
        assert_eq!(a.call("failed", "[6000]", true).0, 500);
        assert!(a.lives());
        // In a page, where a component's state starts as the answer: the same limit, with a
        // hidden error at the bottom of the value too (such a value is kept by another path).
        for (n, hidden, want) in [(3, false, 200), (2000, false, 200), (4999, false, 200), (5000, false, 500), (200000, false, 500), (3, true, 200), (5000, true, 500)] {
            let r = support::send(a.s.port, "GET", &format!("/tree?n={}&hidden={}", n, hidden), &[], "");
            assert_eq!(r.status, want, "{} {}: {}", n, hidden, &r.body[..r.body.len().min(200)]);
            assert!(a.lives(), "{} {}", n, hidden);
        }
    }

    /// `set_session`: the deepest map a request can read back is stored (125 maps here: with
    /// the session's own two levels, 127), one more is refused as before with what to do, and
    /// 20,000 and 200,000 are refused the same where they stopped the server.
    #[test]
    fn a_session_nested_very_deep_is_refused_as_one_too_deep() {
        let a = app("session", &[]);
        let get = |n: usize| support::send(a.s.port, "POST", &format!("/session?n={}", n), &[("sec-fetch-site", "same-origin")], "");
        let mut most = 0;
        for n in [0, 1, 60, 61, 62, 63, 64, 125, 126, 127, 128, 129] {
            let r = get(n);
            assert!(r.status == 200 || r.status == 500, "{}: {}", n, r.status);
            if r.status == 200 {
                assert_eq!(most, if n == 0 { 0 } else { most }, "a deeper one was stored after a refusal: {}", n);
            } else if most == 0 {
                most = n;
            }
        }
        // The limit is where it was: 62 maps are 124 levels of the 128 read back, 63 are 126,
        // and the session's own map and its `data` take the rest.
        assert!(most == 63 || most == 64, "{}", most);
        for n in [20000, 200000] {
            assert_eq!(get(n).status, 500, "{}", n);
            assert!(a.lives(), "{}", n);
        }
        // A one-key map whose key starts with `$` is stored as two levels: 70 of them are 71
        // levels as the program has them and past the 128 as stored, refused by the count of
        // what is stored, as before; a few are stored.
        let marks = |n: usize| support::send(a.s.port, "POST", &format!("/marks?n={}", n), &[("sec-fetch-site", "same-origin")], "").status;
        assert_eq!((marks(0), marks(5), marks(70), marks(126), marks(127), marks(128), marks(20000)), (200, 200, 500, 500, 500, 500, 500));
        assert!(a.lives());
    }
}

mod q1819_the_start_of_a_value_in_a_message {
    use super::*;
    use quillo::value::Value;

    /// `repr_start`: the first bytes of `repr`, cut at a character's end, for every kind of
    /// value: at 0, 1, the length and ±1, and in the middle of a two-, three- and four-byte
    /// character.
    #[test]
    fn the_start_is_what_repr_starts_with() {
        let mut m = quillo::value::Map::new();
        m.insert("名前".into(), Value::str("Zoë 🎉 \"q\"\n"));
        m.insert("n".into(), Value::Int(-12345678901234));
        m.insert("list".into(), Value::list(vec![Value::Nil, Value::Bool(true), Value::Float(1.5), Value::list(vec![]), Value::map(quillo::value::Map::new())]));
        m.insert("e".into(), Value::own_err(Value::str("no")));
        let samples = [Value::map(m.clone()), Value::list(vec![Value::map(m), Value::str("é".repeat(300))]), Value::str("🎉".repeat(50)), Value::Int(7), Value::Nil, Value::list(vec![])];
        for v in &samples {
            let whole = v.repr();
            for most in (0..whole.len() + 3).chain([10_000]) {
                let got = v.repr_start(most);
                assert!(whole.starts_with(&got), "{} at {}: {}", whole, most, got);
                // Cut at `most` or at the character's end after it; a number's digits and a
                // closing mark already begun are written whole.
                assert!(got.len() >= most.min(whole.len()) || whole.len() <= got.len() + 24, "{} at {}: {}", whole, most, got);
                assert!(got.len() <= most + 24, "{} at {}: {}", whole, most, got.len());
            }
            assert_eq!(v.repr_start(whole.len() + 1), whole);
        }
    }

    /// A wrong return's message shows the same 40 characters as before, for a value shorter,
    /// just as long, one longer, and very long, with characters of several bytes.
    #[test]
    fn a_message_shows_the_same_40_characters() {
        let d = support::temp_dir("f114-q1819");
        let mut it = quillo::Interp::new(&d);
        it.load_source("type Node = { v: int }\nfn given(x) -> Node = x\nfn long(n: int) = range(n) | map((i) => `item ${i} of a long list`)\n", "app.qwe").unwrap_or_else(|e| panic!("{}", e));
        let mut eval = |e: &str| {
            it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap_or_else(|x| panic!("{}\n{}", x, e));
            match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
                Ok(v) => v.repr(),
                Err(quillo::interp::Ctrl::Error(e)) => e.msg,
                Err(_) => "returned".into(),
            }
        };
        for (given, shown) in [
            ("\"x\"", "str \"x\""),
            // 40 characters with its quotes, then 41.
            ("\"12345678901234567890123456789012345678\"", "str \"12345678901234567890123456789012345678\""),
            ("\"123456789012345678901234567890123456789\"", "str \"123456789012345678901234567890123456789…"),
            ("\"ééééééééééééééééééééééééééééééééééééééé🎉\"", "str \"ééééééééééééééééééééééééééééééééééééééé…"),
            ("long(3)", "list [\"item 0 of a long list\", \"item 1 of a l…"),
            ("long(200000)", "list [\"item 0 of a long list\", \"item 1 of a l…"),
            ("[]", "list []"),
        ] {
            assert_eq!(eval(&format!("return given({})", given)), format!("`given` must return Node, but returned {}", shown), "{}", given);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
