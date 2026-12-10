//! FEEDBACK114.md, Q-1811 (branch feedback114-table): `quillo check` warns of a door whose
//! caller chooses the table, a `server fn` or a tool that gives its own parameter to `sql_name`
//! where the SQL names a table. There is no injection in such code; what is wrong is that any
//! visitor can name any table. Advice from reading the code: the boundary is a `table`
//! declaration with its rule.

mod support;

/// What `quillo check` says of `src` as main.qwe: "line: message", warnings and errors.
fn said(name: &str, src: &str) -> Vec<String> {
    let d = support::temp_dir(&format!("f114q-{}", name));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), quillo::check::Options::default());
    let _ = std::fs::remove_dir_all(&d);
    a.diagnostics.iter().map(|x| format!("{}: {}", x.line, x.message)).collect()
}

const DB: &str = "db.open(\":memory:\")\n";

fn warning(door: &str, p: &str) -> String {
    format!(
        "the caller chooses the table `{}` reads or writes: its parameter `{}` is the table's name in the SQL, and whoever calls `{}` may name any table there, `users` too (test `{}` against the tables it may be, or declare the table, `table notes: Note {{ read: ... }}`, which a component calls with no name sent)",
        door, p, door, p
    )
}

/// One door of `body` (after `db.open`, so on line 2 and below), with what is said of it.
fn door(name: &str, head: &str, body: &str) -> Vec<String> {
    said(name, &format!("{}{} {{\n{}\n}}\nroute GET / = \"up\"\n", DB, head, body))
}

#[test]
fn a_door_whose_parameter_names_the_table_is_warned_of() {
    // The report's program: a model layer written by hand.
    let got = said(
        "report",
        &format!(
            "{}server fn rows_of(table: str, filter: map) -> list with db {{\n    let w = keys(filter) | map((c) => `${{sql_name(c)}} = ${{sql_param(c)}}`) | join(\" and \")\n    db.query(`select * from ${{sql_name(table)}} where 1 = 1` + (w == \"\" ? \"\" : \" and \" + w), filter)\n}}\nroute GET / = \"up\"\n",
            DB
        ),
    );
    assert_eq!(got, [format!("4: {}", warning("rows_of", "table"))]);
    // Each place a table is named, in any case, over a line end, behind a quote.
    for (i, sql) in [
        "`select * from ${sql_name(t)}`",
        "`SELECT * FROM ${sql_name(t)} WHERE id = 1`",
        "`insert into ${sql_name(t)} (a) values (1)`",
        "`update ${sql_name(t)} set a = 1`",
        "`delete from\n        ${sql_name(t)}`",
        "`select * from notes join ${sql_name(t)} on true`",
        "`drop table ${sql_name(t)}`",
        "`truncate ${sql_name(t)}`",
        "`select * from \"${sql_name(t)}`",
        "`select * from ${db.sql_name(t)}`",
        "`select * from ${t | sql_name}`",
        "`select * from ${t | sql_name()}`",
        "\"select * from \" + sql_name(t)",
        "\"select * \" + \"from \" + sql_name(t) + \" where id = 1\"",
        "`select ${\"*\"} from ` + sql_name(t)",
    ]
    .iter()
    .enumerate()
    {
        let got = door(&format!("place-{}", i), "server fn f(t: str) with db", &format!("    return db.query({})", sql));
        // A name piped to `sql_name` is also what the injection warning says it does not know.
        assert_eq!(got.len(), if sql.contains("| sql_name") { 2 } else { 1 }, "{}: {:?}", sql, got);
        assert!(got[0].ends_with(&warning("f", "t")) && got[0].starts_with(if sql.contains('\n') { "4: " } else { "3: " }), "{}: {:?}", sql, got);
    }
    // A parameter with no type, one that may be text, a tool.
    assert_eq!(door("untyped", "server fn f(t) with db", "    return db.query(`select * from ${sql_name(t)}`)").len(), 1);
    assert_eq!(door("union", "server fn f(t: str | int) with db", "    return db.query(`select * from ${sql_name(t)}`)").len(), 1);
    let got = door("tool", "fn mcp f(t: str) with db", "    return db.query(`select * from ${sql_name(t)}`)");
    assert!(got.iter().any(|m| m.ends_with(&warning("f", "t"))), "{:?}", got);
    // Two parameters, two tables: each said, once.
    let got = door("two", "server fn f(a: str, b: str) with db", "    db.query(`select * from ${sql_name(a)}`)\n    db.query(`select * from ${sql_name(a)}`)\n    return db.query(`select * from ${sql_name(b)}`)");
    assert_eq!(got, [format!("3: {}", warning("f", "a")), format!("4: {}", warning("f", "a")), format!("5: {}", warning("f", "b"))]);
}

#[test]
fn what_is_not_warned_of() {
    let none = |name: &str, head: &str, body: &str| assert_eq!(door(name, head, body), Vec::<String>::new(), "{}", name);
    // The parameter is tested against what it may be: a list, a comparison, a `match`, a
    // look-up, a map's key.
    none("contains", "server fn f(t: str) with db", "    if ![\"notes\", \"tags\"].contains(t) { return [] }\n    return db.query(`select * from ${sql_name(t)}`)");
    none("contains-fn", "server fn f(t: str) with db", "    if !contains([\"notes\", \"tags\"], t) { return [] }\n    return db.query(`select * from ${sql_name(t)}`)");
    none("piped", "server fn f(t: str) with db", "    if !(t | contains(\"notes\")) { return [] }\n    return db.query(`select * from ${sql_name(t)}`)");
    none("equal", "server fn f(t: str) with db", "    if t != \"notes\" { return [] }\n    return db.query(`select * from ${sql_name(t)}`)");
    none("match", "server fn f(t: str) with db", "    let ok = match t {\n        \"notes\" => true\n        _ => false\n    }\n    if !ok { return [] }\n    return db.query(`select * from ${sql_name(t)}`)");
    none("has", "server fn f(t: str) with db", "    if !has({ notes: 1 }, t) { return [] }\n    return db.query(`select * from ${sql_name(t)}`)");
    // The table comes from the program's own map: what reaches the SQL is no parameter.
    none("looked-up", "server fn f(t: str) with db", "    let name = { notes: \"notes\", tags: \"tags\" }[t] ?? \"notes\"\n    return db.query(`select * from ${sql_name(name)}`)");
    // The name is bound again in the function: that value is not the caller's.
    none("rebound", "server fn f(t: str) with db", "    let t = \"notes\"\n    return db.query(`select * from ${sql_name(t)}`)");
    none("lambda", "server fn f(t: str) with db", "    return [\"notes\"] | map((t) => db.query(`select * from ${sql_name(t)}`))");
    // A column, an order, a text that only ends like a keyword, a value: no table is named.
    none("column", "server fn f(c: str) with db", "    return db.query(`select ${sql_name(c)} from notes order by ${sql_name(c)}`)");
    none("word", "server fn f(c: str) with db", "    return db.query(`select * from notes where platform = 1 and ${sql_name(c)} = 2`)");
    none("no-space", "server fn f(c: str) with db", "    return db.query(`select * from notes where a_from${sql_name(c)} = 2`)");
    none("value", "server fn f(t: str) with db", "    return db.query(\"select * from notes where name = ?\", t)");
    none("written", "server fn f(t: str) with db", "    return db.query(`select * from ${sql_name(\"notes\")}`)");
    // A parameter that is a number names no table; a function that is no door is the
    // program's to call; a route's own text is not a parameter.
    none("number", "server fn f(t: int) with db", "    return db.query(`select * from ${sql_name(str(t))}`)");
    none("plain", "fn f(t: str) with db", "    return db.query(`select * from ${sql_name(t)}`)");
    // Through the program's own helper: not followed, as one may give its own text whatever it
    // is given.
    let got = said("helper", &format!("{}fn quoted(x) = sql_name(x)\nfn fixed(x) = \"notes\"\nserver fn f(t: str) with db {{\n    db.query(`select * from ${{fixed(t)}}`)\n    return db.query(`select * from ${{quoted(t)}}`)\n}}\nroute GET / = \"up\"\n", DB));
    assert_eq!(got, Vec::<String>::new());
    // The program's own `sql_name` is not the builtin: what it does is its own.
    let got = said("own", &format!("{}fn sql_name(x) = \"notes\"\nserver fn f(t: str) with db {{\n    return db.query(`select * from ${{sql_name(t)}}`)\n}}\nroute GET / = \"up\"\n", DB));
    assert!(!got.iter().any(|m| m.contains("the caller chooses the table")), "{:?}", got);
    let got = said("own-let", &format!("{}let sql_name = (x) => \"notes\"\nserver fn f(t: str) with db {{\n    return db.query(`select * from ${{sql_name(t)}}`)\n}}\nroute GET / = \"up\"\n", DB));
    assert!(!got.iter().any(|m| m.contains("the caller chooses the table")), "{:?}", got);
    // So is one taken from another file, under its name or another.
    let d = support::temp_dir("f114q-taken");
    std::fs::create_dir_all(d.join("lib")).unwrap();
    std::fs::write(d.join("lib/names.qwe"), "fn sql_name(x) = \"notes\"\nfn other(x) = \"notes\"\n").unwrap();
    for take in ["sql_name", "other as sql_name"] {
        std::fs::write(d.join("main.qwe"), format!("import lib/names.qwe use {}\n{}server fn f(t: str) with db {{\n    return db.query(`select * from ${{sql_name(t)}}`)\n}}\nroute GET / = \"up\"\n", take, DB)).unwrap();
        let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), quillo::check::Options::default());
        assert!(!a.diagnostics.iter().any(|x| x.message.contains("the caller chooses the table")), "{}: {:?}", take, a.diagnostics.iter().map(|x| &x.message).collect::<Vec<_>>());
    }
    let _ = std::fs::remove_dir_all(&d);
    // And a name a script gives the page: `sql_name` there is the script's, and `db` too.
    // Each on a line of its own: `use sql_name` leaves `db.sql_name` the builtin's (line 5), and
    // `use db` leaves `sql_name` it (line 4).
    for (take, line) in [("sql_name", "5: "), ("Lib as sql_name", "5: "), ("db", "4: "), ("Lib as db", "4: ")] {
        let got = said("script", &format!("client \"https://cdn.example/lib.js\" use {}\n{}server fn f(t: str) with db {{\n    db.query(`select * from ${{sql_name(t)}}`)\n    return db.query(`select * from ${{db.sql_name(t)}}`)\n}}\nroute GET / = \"up\"\n", take, DB));
        let mine: Vec<&String> = got.iter().filter(|m| m.contains("the caller chooses the table")).collect();
        assert!(mine.len() == 1 && mine[0].starts_with(line), "{}: {:?}", take, got);
    }
    // A call of what is no name (a function in a list), beside a table named by the caller:
    // read past, and the table still said.
    let got = door("unnamed", "server fn f(t: str) with db", "    let same = [(x) => x][0](t)\n    return db.query(`select * from ${sql_name(t)}` + same)");
    assert!(got.iter().any(|m| m.ends_with(&warning("f", "t"))), "{:?}", got);
    // Text that ends in a value, not in written text, names no table before what follows.
    none("ends-in-value", "server fn f(t: str) with db", "    return db.query(`select * from notes where id = ${1}` + sql_name(t))");
    // A connection's `sql_name` is the builtin's: said as `db.sql_name` is.
    let got = said("conn", &format!("let c = db.connect(\":memory:\")?\nserver fn f(t: str) with db {{\n    return c.query(`select * from ${{c.sql_name(t)}}`)\n}}\nroute GET / = \"up\"\n"));
    assert_eq!(got, [format!("3: {}", warning("f", "t"))]);
    // A declared table called from a component: its doors take no table's name, and none is
    // warned of.
    let got = said(
        "table",
        &format!("{}db.exec(\"create table notes (id integer primary key, text text)\")\ntype Note = {{ id: int, text: str }}\ntable notes: Note {{ read: all }}\ncomponent Notes() {{\n    state mine = live(notes.where({{}}))\n    <ul>{{for n in mine ?? [] => <li>{{n.text}}</li>}}</ul>\n}}\nroute GET / = <Notes/>\n", DB),
    );
    assert_eq!(got, Vec::<String>::new());
    // Text in other alphabets before the name, and an empty text: read without a fault.
    none("unicode", "server fn f(t: str) with db", "    return db.query(`select 'né 日本' as from_é, ${sql_name(t)} from notes`)");
    none("empty", "server fn f(t: str) with db", "    return db.query(`` + sql_name(t) + ` from notes`)");
}

/// A check held to a time (`check_program`'s, of a program's users' code) that is spent says its
/// one error and nothing of this; given the time, it says the warning.
#[test]
fn a_check_out_of_time_says_nothing_of_it() {
    let d = support::temp_dir("f114q-time");
    std::fs::write(d.join("main.qwe"), format!("{}server fn f(t: str) with db {{\n    return db.query(`select * from ${{sql_name(t)}}`)\n}}\nroute GET / = \"up\"\n", DB)).unwrap();
    let said = |time| {
        let opts = quillo::check::Options { confined: true, time: Some(time), ..Default::default() };
        let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), opts);
        a.diagnostics.iter().map(|x| x.message.clone()).collect::<Vec<String>>()
    };
    assert_eq!(said(std::time::Duration::ZERO), ["the code is too complex to check: its types grew past what a check keeps, or the check took too long"]);
    assert_eq!(said(std::time::Duration::from_secs(3600)), [warning("f", "t")]);
    let _ = std::fs::remove_dir_all(&d);
}
