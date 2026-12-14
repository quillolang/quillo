//! FEEDBACK114.md, question 11 (the user, 2026-12-10: "lift it before the release"): a
//! component calls a table with a rule wherever the table is declared, below the component in
//! its file or in another file the component's file takes it from. It called only one declared
//! above it in its own file. The call is the same door either way, held to the table's rule.
//! Branch feedback114-q11.

mod support;

use quillo::Interp;

const DB: &str = "db.open(\":memory:\")\n\
db.exec(\"create table notes (id integer primary key, owner int not null, text text not null, done boolean not null default false, secret text default 'argon2-SECRET')\")\n\
db.exec(\"insert into notes (owner, text) values (1, 'mine'), (2, 'theirs'), (1, 'also mine')\")\n";
const NOTE: &str = "type Note = { id: int, owner: int, text: str, done: bool = false }\n";
const LOGIN: &str = "route GET /login/id:str {\n    set_session({ user: int(request.params.id) })\n    return \"ok\"\n}\n";
const RULED: &str = "table notes: Note { read: { owner: session().user }, write: { owner: session().user } }\n";
const NOTES: &str = "component Notes() {\n    state shown = false\n    state mine = notes.where({ done: shown }, { order: \"id\" })\n    <div>\n        <ul>{for x in mine ?? [] => <li>{x.text}</li>}</ul>\n        <button onclick={() => notes.insert({ text: \"new\", owner: 99 })}>+</button>\n    </div>\n}\n";

/// A program of several files in a folder of its own; the first is `main.qwe`.
fn folder(name: &str, files: &[(&str, String)]) -> std::path::PathBuf {
    let d = support::temp_dir(&format!("f114q11-{}", name));
    for (path, text) in files {
        if let Some(p) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        std::fs::write(d.join(path), text).unwrap();
    }
    d
}

/// What `quillo check` says of it, each with its file's name and line.
fn said(d: &std::path::Path) -> Vec<String> {
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), quillo::check::Options::default());
    a.diagnostics.iter().map(|x| format!("{}:{}: {}", std::path::Path::new(&x.file).file_name().unwrap().to_string_lossy(), x.line, x.message)).collect()
}

/// The doors a program made, as `table.call`, with each one's name.
fn doors(d: &std::path::Path) -> Vec<(String, String)> {
    let mut it = Interp::new(d);
    it.load_file(&d.join("main.qwe")).unwrap_or_else(|e| panic!("{:#}", e));
    let mut out: Vec<(String, String)> = quillo::value::scope_vars(&it.globals)
        .into_iter()
        .filter_map(|(name, _)| quillo::table::door_of(&name).map(|(table, call)| (format!("{}.{}", table, call), name.clone())))
        .collect();
    out.sort();
    out
}

fn login(port: u16, id: u32) -> String {
    let a = support::send(port, "GET", &format!("/login/{}", id), &[], "");
    a.header("set-cookie").unwrap_or_else(|| panic!("no cookie: {:?}", a.headers)).split(';').next().unwrap().to_string()
}

fn post(port: u16, name: &str, cookie: &str, args: &str) -> support::Answer {
    let mut h = vec![("content-type", "application/json"), ("sec-fetch-site", "same-origin")];
    if !cookie.is_empty() {
        h.push(("cookie", cookie));
    }
    support::send(port, "POST", &format!("/_quillo/rpc/{}", name), &h, args)
}

/// The page's first paint for this visitor: the texts of its list.
fn page(port: u16, cookie: &str) -> Vec<String> {
    let h: Vec<(&str, &str)> = if cookie.is_empty() { vec![] } else { vec![("cookie", cookie)] };
    let page = support::send(port, "GET", "/", &h, "").body;
    assert!(!page.contains("argon2") && !page.contains("secret"), "{}", page);
    page.split("<li>").skip(1).map(|r| r.split("</li>").next().unwrap().to_string()).collect()
}

/// The program serves its page and its two doors as the one-file form does: each visitor
/// their own rows, no column the record has not, a write held to the rule, nothing for a
/// visitor not signed in.
fn serves_held_to_the_rule(d: &std::path::Path, table: &str) {
    assert_eq!(said(d), Vec::<String>::new());
    let all = doors(d);
    let calls: Vec<&str> = all.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(calls, [format!("{table}.insert"), format!("{table}.where")], "{:?}", all);
    let (insert, wher) = (&all[0].1, &all[1].1);
    let s = support::serve(&d.join("main.qwe"), &[]);
    let (ada, bo) = (login(s.port, 1), login(s.port, 2));
    assert_eq!(page(s.port, &ada), ["mine", "also mine"]);
    assert_eq!(page(s.port, &bo), ["theirs"]);
    assert_eq!(page(s.port, ""), Vec::<String>::new());
    let got = post(s.port, wher, &bo, "[false]");
    assert_eq!(got.status, 200, "{}", got.body);
    assert!(got.body.contains("theirs") && !got.body.contains("mine") && !got.body.contains("argon2"), "{}", got.body);
    // Signed out: no row, and an insert is refused (question 10).
    let got = post(s.port, wher, "", "[false]");
    assert!(got.status == 200 && !got.body.contains("mine") && !got.body.contains("theirs"), "{} {}", got.status, got.body);
    let got = post(s.port, insert, "", "[]");
    assert!(!got.body.contains("\"id\""), "{}", got.body);
    // The row is the visitor's, whatever owner the source wrote.
    let got = post(s.port, insert, &bo, "[]");
    assert_eq!(got.status, 200, "{}", got.body);
    assert_eq!(page(s.port, &bo), ["theirs", "new"]);
    assert_eq!(page(s.port, &ada), ["mine", "also mine"]);
    // A door takes only its values: no filter of the caller's.
    let got = post(s.port, wher, &bo, "[{\"owner\": 1}]");
    assert!(!got.body.contains("mine"), "{}", got.body);
}

#[test]
fn a_table_declared_below_the_component_that_calls_it() {
    let d = folder("below", &[("main.qwe", format!("{DB}{NOTE}{LOGIN}{NOTES}{RULED}route GET / = <Notes/>\n"))]);
    serves_held_to_the_rule(&d, "notes");
    // The same doors, by name, as with the table above: a page made before the lines were
    // moved finds its doors.
    let above = folder("above", &[("main.qwe", format!("{DB}{NOTE}{LOGIN}{RULED}{NOTES}route GET / = <Notes/>\n"))]);
    std::fs::rename(above.join("main.qwe"), d.join("main.qwe")).unwrap();
    let moved = doors(&d);
    let d2 = folder("below", &[("main.qwe", format!("{DB}{NOTE}{LOGIN}{NOTES}{RULED}route GET / = <Notes/>\n"))]);
    assert_eq!(moved, doors(&d2));
}

#[test]
fn a_table_in_another_file() {
    let models = format!("{NOTE}{RULED}");
    // Taken by name, from a folder's file; taken whole; the component's file under a folder.
    for (name, take, ui_path, models_path) in [
        ("named", "import ../models.qwe use notes\n", "ui/notes.qwe", "models.qwe"),
        ("whole", "use ../models.qwe\n", "ui/notes.qwe", "models.qwe"),
        ("beside", "import models.qwe use notes, Note\n", "notes.qwe", "models.qwe"),
        ("deep", "import ../../data/models.qwe use notes\n", "ui/parts/notes.qwe", "data/models.qwe"),
    ] {
        let d = folder(
            name,
            &[
                ("main.qwe", format!("{DB}{LOGIN}import {ui_path} use Notes\nroute GET / = <Notes/>\n")),
                (models_path, models.clone()),
                (ui_path, format!("{take}{NOTES}")),
            ],
        );
        serves_held_to_the_rule(&d, "notes");
    }
}

#[test]
fn a_table_taken_as_another_name_and_one_another_file_has_too() {
    // `as`: the component writes the name its file gave the table.
    let ui = format!("import models.qwe use notes as memos\n{}", NOTES.replace("notes.", "memos."));
    let d = folder("alias", &[("main.qwe", format!("{DB}{LOGIN}import ui.qwe use Notes\nroute GET / = <Notes/>\n")), ("models.qwe", format!("{NOTE}{RULED}")), ("ui.qwe", ui)]);
    serves_held_to_the_rule(&d, "memos");
    // The main file has a `notes` of its own, a list: the component's is still the table.
    let d = folder(
        "clash",
        &[
            ("main.qwe", format!("{DB}{LOGIN}let notes = [1, 2, 3]\nimport ui.qwe use Notes\nroute GET / = <Notes/>\nroute GET /own = str(len(notes))\n")),
            // A value made by a call beside the table: no table, and not taken for one.
            ("models.qwe", format!("{NOTE}let made = str(1)\n{RULED}")),
            ("ui.qwe", format!("import models.qwe use notes, made\n{NOTES}")),
        ],
    );
    serves_held_to_the_rule(&d, "notes");
    let s = support::serve(&d.join("main.qwe"), &[]);
    assert_eq!(support::send(s.port, "GET", "/own", &[], "").body, "3");
}

#[test]
fn what_is_still_refused_and_by_what_words() {
    let plain = "component C() {\n    state rows = notes.where({})\n    <p>{len(rows ?? [])}</p>\n}\n";
    // Another file's table with no rule: the rule is asked for, as in one file.
    let d = folder("norule", &[("main.qwe", format!("{DB}use models.qwe\nuse ui.qwe\nroute GET / = <C/>\n")), ("models.qwe", format!("{NOTE}table notes: Note\n")), ("ui.qwe", format!("import models.qwe use notes\n{plain}"))]);
    assert_eq!(said(&d), ["ui.qwe:3: `notes.where` in a component needs `table notes` to say who may read its rows: `read: all` for anyone, or the columns a row must have, `read: { owner: session().user }`"]);
    // A read rule only: a write from another file's component is refused the same way.
    let d = folder(
        "readonly",
        &[
            ("main.qwe", format!("{DB}use models.qwe\nuse ui.qwe\nroute GET / = <C/>\n")),
            ("models.qwe", format!("{NOTE}table notes: Note {{ read: all }}\n")),
            ("ui.qwe", "import models.qwe use notes\ncomponent C() {\n    <button onclick={() => notes.delete(1)}>x</button>\n}\n".to_string()),
        ],
    );
    assert_eq!(said(&d), ["ui.qwe:3: `notes.delete` in a component needs `table notes` to say who may write its rows: `write: all` for anyone, or the columns a row must have, `write: { owner: session().user }`"]);
    // A file that does not take the table: no door is made for it, and `check` says where a
    // table comes from.
    let d = folder("untaken", &[("main.qwe", format!("{DB}use models.qwe\nuse ui.qwe\nroute GET / = <C/>\n")), ("models.qwe", format!("{NOTE}table notes: Note {{ read: all }}\n")), ("ui.qwe", plain.to_string())]);
    let got = said(&d);
    assert!(got.iter().any(|m| m.starts_with("ui.qwe:2: `notes.where()` asks the database on the server, and <C> also runs in the browser: a component calls a table its file declares or takes from another file (`table notes` with its rule), or a `server fn`")), "{:?}", got);
    // And a start refuses it: the table itself is not sent to a browser.
    let mut it = Interp::new(&d);
    let e = it.load_file(&d.join("main.qwe")).err().map_or(String::new(), |e| e.to_string());
    assert!(e.contains("`notes` is a table of the database, declared on the server") && e.contains("<C> runs in the browser"), "{}", e);
    // Below the component, the second reading says what the first could not: a filter not
    // written out, at its own line.
    let d = folder("filter", &[("main.qwe", format!("{DB}{NOTE}component C() {{\n    let f = {{ done: false }}\n    state rows = notes.where(f)\n    <p>x</p>\n}}\ntable notes: Note {{ read: all }}\nroute GET / = <C/>\n"))]);
    let got = said(&d);
    assert_eq!(got.len(), 1, "{:?}", got);
    assert!(got[0].starts_with("main.qwe:7: in a component `notes.where` takes its filter written out"), "{:?}", got);
    // A table below with no rule is asked for its rule, not read again for nothing.
    let d = folder("below-norule", &[("main.qwe", format!("{DB}{NOTE}{plain}table notes: Note\nroute GET / = <C/>\n"))]);
    assert_eq!(said(&d), ["main.qwe:6: `notes.where` in a component needs `table notes` to say who may read its rows: `read: all` for anyone, or the columns a row must have, `read: { owner: session().user }`"]);
}

#[test]
fn names_that_are_no_table_stay_what_they_are() {
    let shown = |name: &str, src: String| {
        let d = folder(name, &[("main.qwe", src)]);
        assert_eq!(said(&d), Vec::<String>::new(), "{name}");
        assert_eq!(doors(&d), Vec::<(String, String)>::new(), "{name}");
        let s = support::serve(&d.join("main.qwe"), &[]);
        support::send(s.port, "GET", "/", &[], "").body
    };
    // A list declared below, called with a table's words: a list's calls.
    let page = shown("list", "component C() {\n    state one = items.find((x) => x > 1)\n    state n = items.count((x) => x > 1)\n    <p>{one}-{n}</p>\n}\nlet items = [1, 2, 3]\nroute GET / = <C/>\n".to_string());
    assert!(page.contains("<p>2-2</p>"), "{}", page);
    // The component's own value, named as a table declared below: the value, in both readings.
    let page = shown("own", format!("{DB}{NOTE}component C() {{\n    state notes = [4, 5, 6]\n    state big = notes.find((x) => x > 4)\n    <p>{{big}}</p>\n}}\ntable notes: Note {{ read: all }}\nroute GET / = <C/>\n"));
    assert!(page.contains("<p>5</p>"), "{}", page);
    // A prop of that name, and a loop's item.
    let page = shown("prop", format!("{DB}{NOTE}component C(notes: list = [7, 8]) {{\n    state n = notes.count((x) => x > 7)\n    <p>{{n}}</p>\n}}\ntable notes: Note {{ read: all }}\nroute GET / = <C/>\n"));
    assert!(page.contains("<p>1</p>"), "{}", page);
}

#[test]
fn a_file_read_twice_is_the_file_read_once() {
    // Lines, names and what a private name is called are the same after the second reading:
    // an error below the table is said at its line, and the program's values are as written.
    let d = folder("lines", &[("main.qwe", format!("{DB}{NOTE}{NOTES}{RULED}private fn hidden() {{\n    return 41\n}}\nroute GET / = <Notes/>\nroute GET /n = str(hidden() + 1)\nroute GET /bad = str(nothing_here())\n"))]);
    let lines = DB.lines().count() + NOTE.lines().count() + NOTES.lines().count() + RULED.lines().count();
    assert_eq!(said(&d), [format!("main.qwe:{}: unknown name `nothing_here`", lines + 6)]);
    let d = folder("lines-ok", &[("main.qwe", format!("{DB}{NOTE}{NOTES}{RULED}private fn hidden() {{\n    return 41\n}}\nroute GET / = <Notes/>\nroute GET /n = str(hidden() + 1)\n"))]);
    let s = support::serve(&d.join("main.qwe"), &[]);
    assert_eq!(support::send(s.port, "GET", "/n", &[], "").body, "42");
    // A syntax error in such a file is said once, at its line.
    let d = folder("syntax", &[("main.qwe", format!("{NOTE}{NOTES}{RULED}let x = (1\n"))]);
    let got = said(&d);
    assert_eq!(got.len(), 1, "{:?}", got);
    // Empty, one line, and unicode names around a table below.
    for (name, src) in [("empty", String::new()), ("one", "table notes: Note { read: all }\n".to_string())] {
        let d = folder(name, &[("main.qwe", src)]);
        let _ = said(&d);
    }
    let d = folder("unicode", &[("main.qwe", format!("{DB}{NOTE}component Zoë() {{\n    state 名前 = notes.where({{}}, {{ order: \"id\" }})\n    <p>{{len(名前 ?? [])}} 🎉</p>\n}}\ntable notes: Note {{ read: all }}\nroute GET / = <Zoë/>\n"))]);
    assert_eq!(said(&d), Vec::<String>::new());
    let s = support::serve(&d.join("main.qwe"), &[]);
    assert!(support::send(s.port, "GET", "/", &[], "").body.contains("<p>3 🎉</p>"));
}
