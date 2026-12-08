//! FEEDBACK114.md: what the study of a built-in ORM found that needs no ORM. Q-1816: `quillo
//! check` warned of SQL injection where the guide's pairs for an update (`map` of `sql_name` and
//! `sql_param`, joined) were moved into a helper function. Q-1817, found on the way: a helper that
//! calls the program's own `sql_name` (one defined at the top, a parameter, a `let`) was taken for
//! one that makes names, so SQL built from a value through it was not warned of. Branch
//! feedback114.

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
        ]
        .iter()
        .enumerate()
        {
            let src = format!("{OPEN}{helper}\nfn q(x: str) -> list with db = db.query(\"select * from \" + {call})\n");
            assert_eq!(warned(&format!("builtin-{i}"), &src), Vec::<u32>::new(), "{}", helper);
        }
    }
}
