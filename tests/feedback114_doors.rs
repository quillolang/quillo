//! FEEDBACK114.md, decisions 2 and 3 (the user, 2026-12-09): a table's call written in a
//! component is a door made as the program loads, with its columns fixed in the source; and a
//! table is called from a component only when its block says who may read and write its rows,
//! `read: all` or `read: { owner: session().user }`. The rule is part of every statement the
//! door runs. Branch feedback114-table.

mod support;

use quillo::Interp;

const APP: &str = r#"db.open(":memory:")
db.exec("create table notes (id integer primary key, owner int not null, text text not null, done boolean not null default false, secret text default 'argon2-SECRET')")
db.exec("create table users (id integer primary key, name text not null, password_hash text default 'argon2-SECRET')")
db.exec("create table tags (id integer primary key, note_id int not null, label text not null)")
db.exec("insert into users (name) values ('Ada'), ('Bo')")
db.exec("insert into notes (owner, text, done) values (1, 'mine', false), (2, 'theirs', false), (1, 'done one', true)")
db.exec("insert into tags (note_id, label) values (1, 'a'), (2, 'b')")
type Note = { id: int, owner: int, text: str, done: bool = false }
type User = { id: int, name: str }
type Tag = { id: int, note_id: int, label: str }
table users: User { read: all }
table notes: Note {
    owner_row: users by owner
    read: { owner: session().user }
    write: { owner: session().user }
}
table tags: Tag {
    note: notes
    read: all
}
route GET /login/id:str {
    set_session({ user: int(request.params.id) })
    return "ok"
}
component Notes() {
    state shown = false
    state mine = live(notes.where({ done: shown }, { order: "id" }))
    state newest = notes.where({}, { order: "-id", limit: 2, with: "owner_row" })
    state n = notes.count()
    state one = notes.find(1)
    state tagged = tags.where({}, { with: "note", order: "id" })
    state draft = "new"
    <div>
        <ul>{for x in mine ?? [] => <li key={x.id}>{x.text}</li>}</ul>
        <button id="add" onclick={() => notes.insert({ text: draft, owner: 99 })}>+</button>
        <button id="upd" onclick={() => notes.update(1, { done: !shown })}>u</button>
        <button id="del" onclick={() => notes.delete(1)}>d</button>
    </div>
}
route GET / = <Notes/>
route GET /n = str(notes.count())
"#;

fn post(port: u16, name: &str, cookie: &str, args: &str, more: &[(&str, &str)]) -> support::Answer {
    let mut h = vec![("content-type", "application/json"), ("sec-fetch-site", "same-origin")];
    if !cookie.is_empty() {
        h.push(("cookie", cookie));
    }
    h.extend_from_slice(more);
    support::send(port, "POST", &format!("/_quillo/rpc/{}", name), &h, args)
}

/// Signs in as `id`: the session's cookie.
fn login(port: u16, id: u32) -> String {
    let a = support::send(port, "GET", &format!("/login/{}", id), &[], "");
    let c = a.header("set-cookie").unwrap_or_else(|| panic!("no cookie: {:?}", a.headers));
    c.split(';').next().unwrap().to_string()
}

/// The page's state, as its HTML carries it.
fn state(port: u16, cookie: &str) -> serde_json::Value {
    let h: Vec<(&str, &str)> = if cookie.is_empty() { vec![] } else { vec![("cookie", cookie)] };
    let page = support::send(port, "GET", "/", &h, "").body;
    assert!(!page.contains("argon2") && !page.contains("secret") && !page.contains("password_hash"), "{}", page);
    let s = page.split("data-s=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("{}", page));
    serde_json::from_str(&s.replace("&quot;", "\"").replace("&amp;", "&").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">")).unwrap_or_else(|e| panic!("{}: {}", e, s))
}

/// The doors a program made, by the call each is for: its name, and how many values it takes.
fn doors(it: &Interp) -> Vec<(String, String, usize)> {
    let mut out: Vec<(String, String, usize)> = quillo::value::scope_vars(&it.globals)
        .into_iter()
        .filter_map(|(name, v)| {
            let (table, call) = quillo::table::door_of(&name)?;
            let quillo::Value::Func(f) = v else { return None };
            Some((format!("{}.{}", table, call), name.clone(), f.def.params.len()))
        })
        .collect();
    out.sort();
    out
}

fn door<'a>(all: &'a [(String, String, usize)], call: &str, values: usize) -> &'a str {
    let found: Vec<&(String, String, usize)> = all.iter().filter(|(c, _, n)| c == call && *n == values).collect();
    assert_eq!(found.len(), 1, "{} with {} values: {:?}", call, values, all);
    &found[0].1
}

#[test]
fn a_components_calls_are_doors_held_to_the_tables_rules() {
    let d = support::temp_dir("f114d-served");
    std::fs::write(d.join("main.qwe"), APP).unwrap();
    // The doors' names, from the program loaded here: the server's are the same.
    let mut it = Interp::new(&d);
    it.load_file(&d.join("main.qwe")).unwrap_or_else(|e| panic!("{:#}", e));
    let all = doors(&it);
    let calls: Vec<&str> = all.iter().map(|(c, _, _)| c.as_str()).collect();
    assert_eq!(calls, ["notes.count", "notes.delete", "notes.find", "notes.insert", "notes.update", "notes.where", "notes.where", "tags.where"], "{:?}", all);
    drop(it);
    let s = support::serve(&d.join("main.qwe"), &[]);
    let (ada, bo) = (login(s.port, 1), login(s.port, 2));

    // The page of each visitor: the rows the rule gives them, and no other.
    let p = state(s.port, &ada);
    assert_eq!(p["mine"].to_string(), r#"[{"id":1,"owner":1,"text":"mine","done":false}]"#);
    assert_eq!(p["newest"].to_string(), r#"[{"id":3,"owner":1,"text":"done one","done":true,"owner_row":{"id":1,"name":"Ada"}},{"id":1,"owner":1,"text":"mine","done":false,"owner_row":{"id":1,"name":"Ada"}}]"#);
    assert_eq!((p["n"].to_string(), p["one"]["text"].to_string()), ("2".to_string(), "\"mine\"".to_string()));
    // A row brought by `with` is held to its own table's rule: the note of another is null.
    assert_eq!(p["tagged"].to_string(), r#"[{"id":1,"note_id":1,"label":"a","note":{"id":1,"owner":1,"text":"mine","done":false}},{"id":2,"note_id":2,"label":"b","note":null}]"#);
    let p = state(s.port, &bo);
    assert_eq!(p["mine"].to_string(), r#"[{"id":2,"owner":2,"text":"theirs","done":false}]"#);
    assert_eq!((p["n"].to_string(), p["one"].to_string()), ("1".to_string(), "null".to_string()));
    assert_eq!(p["tagged"][0]["note"].to_string(), "null");
    // A visitor not signed in: the rule has a null in it, which is no row, and never `is null`.
    let p = state(s.port, "");
    assert_eq!((p["mine"].to_string(), p["newest"].to_string(), p["n"].to_string(), p["one"].to_string()), ("[]".into(), "[]".into(), "0".into(), "null".into()));
    assert_eq!(p["tagged"].to_string(), r#"[{"id":1,"note_id":1,"label":"a","note":null},{"id":2,"note_id":2,"label":"b","note":null}]"#);

    // The doors, called as a browser calls them, and as anyone can with any values.
    let wher = door(&all, "notes.where", 1);
    assert_eq!(post(s.port, wher, &ada, "[true]", &[]).body, r#"{"ok":[{"id":3,"owner":1,"text":"done one","done":true}]}"#);
    assert_eq!(post(s.port, wher, &bo, "[true]", &[]).body, r#"{"ok":[]}"#);
    assert_eq!(post(s.port, wher, "", "[false]", &[]).body, r#"{"ok":[]}"#);
    // A list is its items, a null is `is null`: more rows of the visitor's own, never another's.
    assert_eq!(post(s.port, wher, &ada, "[[true,false]]", &[]).body.matches("\"owner\":1").count(), 2);
    assert_eq!(post(s.port, wher, &bo, "[[true,false]]", &[]).body.matches("\"owner\":").count(), 1);
    assert_eq!(post(s.port, wher, &bo, "[null]", &[]).body, r#"{"ok":[]}"#);
    // What is no column's value is refused, and the visitor is told nothing.
    assert_eq!(post(s.port, wher, &bo, "[[{\"a\":1}]]", &[]).body, r#"{"ok":[]}"#);
    for hostile in ["[{\"$table\":\"users\"}]", "[{\"owner\":2}]"] {
        let a = post(s.port, wher, &bo, hostile, &[]);
        assert!(a.body.contains("internal error"), "{}: {}", hostile, a.body);
        for leak in ["Note", "owner", "argon2", "select", "rule"] {
            assert!(!a.body.contains(leak), "{}: {}", hostile, a.body);
        }
    }
    // Text written to end a statement is a value.
    assert_eq!(post(s.port, door(&all, "notes.find", 1), &bo, "[\"1 or 1=1\"]", &[]).body, r#"{"ok":null}"#);
    assert_eq!(post(s.port, door(&all, "notes.find", 1), &bo, "[1]", &[]).body, r#"{"ok":null}"#);
    assert!(post(s.port, door(&all, "notes.find", 1), &ada, "[1]", &[]).body.contains("\"text\":\"mine\""));
    // No door takes a table, a column or a rule: a name that is no door is not found.
    assert_eq!(post(s.port, "__users_where_0000000000000000", &ada, "[]", &[]).status, 404);
    assert_eq!(post(s.port, "db.table_read", &ada, "[]", &[]).status, 404);

    // `insert`: the rule's column is the rule's value, whatever the source or the browser said
    // (the source says 99); a visitor not signed in makes no row.
    let ins = door(&all, "notes.insert", 1);
    assert_eq!(post(s.port, ins, &bo, "[\"bo's\"]", &[]).body, r#"{"ok":{"id":4,"owner":2,"text":"bo's","done":false}}"#);
    let a = post(s.port, ins, "", "[\"nobody's\"]", &[]);
    assert!(a.body.contains("internal error") && !a.body.contains("rule"), "{}", a.body);
    assert_eq!(support::send(s.port, "GET", "/n", &[], "").body, "4");
    // `update` and `delete`: only a row the rule gives the visitor; another's is as one that is
    // not there.
    let (upd, del) = (door(&all, "notes.update", 2), door(&all, "notes.delete", 1));
    assert_eq!(post(s.port, upd, &bo, "[1,true]", &[]).body, r#"{"ok":null}"#);
    assert_eq!(post(s.port, upd, "", "[1,true]", &[]).body, r#"{"ok":null}"#);
    assert_eq!(post(s.port, del, &bo, "[1]", &[]).body, r#"{"ok":false}"#);
    assert_eq!(post(s.port, del, "", "[1]", &[]).body, r#"{"ok":false}"#);
    assert_eq!(post(s.port, door(&all, "notes.find", 1), &ada, "[1]", &[]).body, r#"{"ok":{"id":1,"owner":1,"text":"mine","done":false}}"#);
    assert_eq!(post(s.port, upd, &ada, "[1,true]", &[]).body, r#"{"ok":{"id":1,"owner":1,"text":"mine","done":true}}"#);
    // Live data: the loader's door watches the table, and a door's write moves it on.
    let live = |cookie: &str| post(s.port, wher, cookie, "[false]", &[("x-quillo-live", "1")]).body;
    let seq = |body: &str| body.split("\"seq\":").nth(1).and_then(|r| r.split([',', '}']).next()).and_then(|n| n.parse::<u64>().ok()).unwrap_or_else(|| panic!("{}", body));
    let before = live(&bo);
    assert!(before.contains("\"db:notes\"") && before.contains("theirs") && !before.contains("mine"), "{}", before);
    // A live answer is each visitor's own: the same door with the same values, asked by three.
    assert!(live(&ada).contains("\"ok\":[]") && live("").contains("\"ok\":[]") && live(&bo).contains("theirs"), "{}\n{}\n{}", live(&ada), live(""), live(&bo));
    assert_eq!(post(s.port, del, &ada, "[1]", &[]).body, r#"{"ok":true}"#);
    assert!(seq(&live(&bo)) > seq(&before));
    assert_eq!(support::send(s.port, "GET", "/n", &[], "").body, "3");
    // A door is a `server fn`'s door: a request from another site is refused as theirs is.
    let cross = support::send(s.port, "POST", &format!("/_quillo/rpc/{}", wher), &[("content-type", "application/json"), ("sec-fetch-site", "cross-site"), ("cookie", &ada)], "[false]");
    assert_eq!(cross.status, 403, "{}", cross.body);
}

fn loads(src: &str) -> String {
    let d = support::temp_dir(&format!("f114d-load-{}", src.len()));
    let mut it = Interp::new(&d);
    it.load_source(src, "app.qwe").err().map_or(String::new(), |e| e.to_string())
}

#[test]
fn a_rule_and_what_it_takes() {
    let t = "type Note = { id: int, owner: int }\n";
    let block = |b: &str| loads(&format!("{}table notes: Note {}\n", t, b));
    assert_eq!(block("{ read: all }"), "");
    assert_eq!(block("{ read: all, write: all }"), "");
    assert_eq!(block("{\n    read: { owner: session().user }\n    write: { owner: session().user, id: [1, 2] }\n}"), "");
    assert_eq!(block("{ read: { owner: 1 }, write: all }"), "");
    // `all` is still a name.
    assert_eq!(block("{ read: all }\nlet all = 1\nfn f(all) = all"), "");
    let said = |w: &str| format!("`{}:` in `table notes: Note`'s block is the rule of the table's calls in a component: `{}: all` for every row, or the columns a row must have, `{}: {{ owner: session().user }}`", w, w, w);
    for wrong in ["{ read: 5 }", "{ read: none }", "{ read: {} }", "{ read: \"all\" }", "{ read:\n all }", "{ read: all all }", "{ read: { owner: 1 } all }", "{ read: [1] }", "{ read: { ...x } }", "{ read: users }"] {
        assert!(block(wrong).contains(&said("read")), "{}: {}", wrong, block(wrong));
    }
    assert!(block("{ write: 5 }").contains(&said("write")));
    assert!(block("{ read: all, read: all }").contains("`table notes: Note` names `read` twice"));
    assert!(block("{ write: all\n write: { owner: 1 } }").contains("`table notes: Note` names `write` twice"));
    // The parser's own call written by hand.
    assert!(loads(&format!("{}let t = __table(\"notes\", \"Note\", {{ \"$read\": 5 }})\n", t)).contains("a rule is `all` or the columns a row must have"));
    assert!(loads(&format!("{}let t = __table(\"notes\", \"Note\", {{ \"$write\": \"some\" }})\n", t)).contains("a rule is `all` or the columns a row must have"));
}

#[test]
fn in_a_component_the_columns_are_written_out() {
    let t = "type Note = { id: int, owner: int, done: bool }\ntable notes: Note { read: all, write: all }\n";
    let comp = |body: &str| loads(&format!("{}component C(f) {{\n{}\n<p>x</p>\n}}\n", t, body));
    // What is fixed in the source, and what the browser sends.
    assert_eq!(comp("state a = notes.where({ done: f, owner: 1 }, { order: [\"-id\", \"owner\"], limit: f, offset: 0, with: [] })"), "");
    assert_eq!(comp("state a = notes.where()\nstate b = notes.where(null, null)\nstate c = notes.count({})\nstate d = notes.find(f)"), "");
    for (call, what, src) in [
        ("where", "its filter", "state a = notes.where(f)"),
        ("where", "its filter", "state a = notes.where({ ...f })"),
        ("where", "its options", "state a = notes.where({}, f)"),
        ("count", "its filter", "state a = notes.count(f)"),
        ("insert", "the row", "let g = () => notes.insert(f)"),
        ("update", "the fields", "let g = () => notes.update(1, f)"),
        ("where", "its filter", "state a = notes.where(set({}, f, 1))"),
        ("where", "its filter", "state a = notes.where(\"done\")"),
    ] {
        let want = format!("in a component `notes.{}` takes {} written out, `{{ done: shown }}`: its columns are fixed in the source, and only their values come from the browser (a `server fn` can build one)", call, what);
        assert!(comp(src).contains(&want), "{}: {}", src, comp(src));
    }
    assert!(comp("state a = notes.where({}, { order: f })").contains("in a component `notes.where`'s `order` is written out, `order: \"-id\"`: what a visitor may order by or bring is fixed in the source"));
    assert!(comp("state a = notes.where({}, { order: [\"id\", f] })").contains("`order` is written out"));
    assert!(comp("state a = notes.where({}, { with: f })").contains("in a component `notes.where`'s `with` is written out, `with: \"author\"`"));
    // On the server a filter may still be built: the rule there is the program's own code.
    assert_eq!(loads(&format!("{}server fn any(f: map) = notes.where(f)\nfn g(f) = notes.where(f, f)\n", t)), "");
    // A call that is no table's: a field of something else, a function, a method of a value.
    assert_eq!(comp("state a = f.notes.where(1)\nstate b = len([1]) + [1].len()\nstate c = f.where(1)"), "");
    // The component's own value of the table's name is not the table.
    assert_eq!(loads(&format!("{}component D(notes) {{\n<p>{{notes.where(1)}}</p>\n}}\n", t)), "");
}

#[test]
fn one_call_is_one_door_and_its_name_holds_from_start_to_start() {
    let names = |src: &str| {
        let d = support::temp_dir(&format!("f114d-names-{}", src.len()));
        let mut it = Interp::new(&d);
        it.load_source(src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        doors(&it)
    };
    let t = "type Note = { id: int, owner: int, done: bool }\ntable notes: Note { read: all, write: all }\n";
    // The same call written twice, with other values and on other lines, is one door.
    let a = names(&format!("{}component C(x) {{\nstate a = notes.where({{ done: x }})\nstate b = notes.where({{ done: !x }})\n\n\nstate c = live(notes.where({{ done: true && x }}))\n<p>x</p>\n}}\n", t));
    assert_eq!(a.len(), 1, "{:?}", a);
    // The same on another start, and with lines added above.
    let b = names(&format!("// one more line\n\n{}component C(x) {{\nstate a = notes.where({{ done: x }})\n<p>x</p>\n}}\n", t));
    assert_eq!(a, b);
    // Another column, another literal, another order, another call: another door.
    let many = names(&format!("{}component C(x) {{\nstate a = notes.where({{ done: x }})\nstate b = notes.where({{ owner: x }})\nstate c = notes.where({{ done: true }})\nstate d = notes.where({{ done: false }})\nstate e = notes.where({{ done: x }}, {{ order: \"id\" }})\nstate f = notes.where({{ done: x }}, {{ order: \"-id\" }})\nstate g = notes.count({{ done: x }})\nstate h = notes.where({{ done: x }}, {{ limit: 1 }})\nstate i = notes.where({{ done: x }}, {{ limit: x }})\n<p>x</p>\n}}\n", t));
    let mut distinct: Vec<&String> = many.iter().map(|(_, n, _)| n).collect();
    distinct.dedup();
    assert_eq!((many.len(), distinct.len()), (9, 9), "{:?}", many);
    assert!(many.iter().any(|(_, n, _)| *n == a[0].1));
    // A door's name is told from any other name, and said as the call it was written as.
    assert_eq!(quillo::table::door_of(&a[0].1), Some(("notes", "where")));
    assert_eq!(quillo::table::door_of("__order_lines_delete_0123456789abcdef"), Some(("order_lines", "delete")));
    for other in ["notes_where_0123456789abcdef", "__notes_where_0123456789abcde", "__notes_where_0123456789abcdeg", "__notes_first_0123456789abcdef", "___where_0123456789abcdef", "__where_0123456789abcdef", "__table", "__", ""] {
        assert_eq!(quillo::table::door_of(other), None, "{}", other);
    }
    assert_eq!(quillo::table::doors_as_written("`__notes_where_0123456789abcdef` waits, x__notes_where_0123456789abcdef and __site(__a__) and __notes_count_00000000000000ff(...)__".into()), "`notes.where` waits, x__notes_where_0123456789abcdef and __site(__a__) and notes.count(...)__");
    assert_eq!(quillo::table::doors_as_written("no door here".into()), "no door here");
}

/// What `quillo check` says of `src` as main.qwe: "line: message", warnings and errors.
fn said(name: &str, src: &str) -> Vec<String> {
    let d = support::temp_dir(&format!("f114d-check-{}", name));
    std::fs::write(d.join("main.qwe"), src).unwrap();
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), quillo::check::Options::default());
    let _ = std::fs::remove_dir_all(&d);
    a.diagnostics.iter().map(|x| format!("{}: {}", x.line, x.message)).collect()
}

#[test]
fn check_refuses_a_table_with_no_rule_in_a_component_and_holds_a_rule_to_the_record() {
    let types = "type Note = { id: int, owner: int, text: str }\ntype User = { id: int, name: str }\ndb.open(\":memory:\")\n";
    // No rule: refused, with what to write (decision 3). Each call needs its own rule.
    let got = said("norule", &format!("{}table notes: Note\ncomponent C() {{\n    state a = notes.where()\n    <button onclick={{() => notes.delete(1)}}>x</button>\n}}\nroute GET / = <C/>\n", types));
    assert_eq!(
        got,
        vec![
            "6: `notes.where` in a component needs `table notes` to say who may read its rows: `read: all` for anyone, or the columns a row must have, `read: { owner: session().user }`",
            "7: `notes.delete` in a component needs `table notes` to say who may write its rows: `write: all` for anyone, or the columns a row must have, `write: { owner: session().user }`",
        ]
    );
    let got = said("readonly", &format!("{}table notes: Note {{ read: all }}\ncomponent C() {{\n    state a = notes.where()\n    <button onclick={{() => notes.insert({{ text: \"x\" }})}}>x</button>\n}}\nroute GET / = <C/>\n", types));
    assert_eq!(got, vec!["7: `notes.insert` in a component needs `table notes` to say who may write its rows: `write: all` for anyone, or the columns a row must have, `write: { owner: session().user }`"]);
    // With both rules it is a door, and nothing is said.
    let ok = format!("{}table notes: Note {{ read: {{ owner: session().user }}, write: {{ owner: session().user }} }}\ncomponent C() {{\n    state a = notes.where({{}}, {{ order: \"id\" }})\n    <button onclick={{() => notes.insert({{ text: \"x\" }})}}>{{len(a ?? [])}}</button>\n}}\nroute GET / = <C/>\n", types);
    assert_eq!(said("ruled", &ok), Vec::<String>::new());
    // A table declared below the component that calls it is a door too (FEEDBACK114.md, question
    // 11, the user's decision of 2026-12-10; branch feedback114-q11: it was refused, "a table
    // declared above it in its own file"); and a call a table has not.
    let got = said("below", &format!("{}component C() {{\n    state a = notes.where()\n    <p>x</p>\n}}\ntable notes: Note {{ read: all }}\nroute GET / = <C/>\n", types));
    assert_eq!(got, Vec::<String>::new());
    let got = said("nocall", &format!("{}table notes: Note {{ read: all }}\ncomponent C() {{\n    state a = notes.first()\n    <p>x</p>\n}}\nroute GET / = <C/>\n", types));
    assert!(got.iter().any(|m| m.contains("a table has no call `first`")) && got.iter().any(|m| m.contains("a component calls a table its file declares or takes from another file")), "{:?}", got);
    // A rule's columns are the record's; its values are checked as any code is.
    let got = said("columns", &format!("{}table notes: Note {{ read: {{ ownr: 1 }}, write: {{ owner: session().user, nope: 2 }} }}\ntable users: User {{ read: {{ id: nothing() }} }}\n", types));
    assert_eq!(
        got,
        vec![
            "4: `notes.read`: the rule's `ownr` is not a field of Note, which has id, owner, text",
            "4: `notes.write`: the rule's `nope` is not a field of Note, which has id, owner, text",
            "5: unknown name `nothing`",
        ]
    );
    // A door's calls are checked as the calls they are, and said as they were written.
    let got = said("checked", &format!("{}table notes: Note {{ read: all, write: {{ owner: session().user }} }}\ncomponent C() {{\n    state a = notes.where({{ txt: 1 }}, {{ order: \"nope\" }})\n    state b = notes.find()\n    <button onclick={{() => notes.update(1, {{ owner: 2, text: \"x\" }})}}>{{notes.count()}}</button>\n}}\nroute GET / = <C/>\n", types));
    assert_eq!(
        got,
        vec![
            "6: `notes.where`: the filter's `txt` is not a field of Note, which has id, owner, text",
            "6: `notes.where`: the order's `nope` is not a field of Note, which has id, owner, text",
            "8: `notes.count` waits on the server, so <C> can only call it from an event handler (onclick={() => { ... }}) or to set state: state x = notes.count(...)",
            "8: `notes.update`: `owner` is a column of the `write:` rule, which a change from a component leaves as it is",
        ],
        "{:?}",
        got
    );
    // What `with` brings to a component is held to the other table's rule: it must have one.
    let rel = format!("{}table users: User\ntable notes: Note {{ owner_row: users by owner, read: all }}\ncomponent C() {{\n    state a = notes.where({{}}, {{ with: \"owner_row\" }})\n    <p>x</p>\n}}\nroute GET / = <C/>\n", types);
    assert_eq!(said("with", &rel), vec!["7: `notes.where`: `with: \"owner_row\"` brings rows of `users` to a component, and `table users` does not say who may read them: `read: all` for anyone, or the columns a row must have, `read: { owner: session().user }`"]);
    assert_eq!(said("withok", &rel.replace("table users: User\n", "table users: User { read: all }\n")), Vec::<String>::new());
    // On the server `with` needs no rule, as no call there does.
    assert_eq!(said("server", &format!("{}table users: User\ntable notes: Note {{ owner_row: users by owner }}\nserver fn f() = notes.where({{}}, {{ with: \"owner_row\" }})\n", types)), Vec::<String>::new());
}

/// A program whose rule reads who is asking from a table, so that a test with no request can
/// say who: `me` holds one row.
fn ruled(name: &str, url: &str, id: &str) -> (Interp, Vec<(String, String, usize)>) {
    let d = support::temp_dir(&format!("f114d-{}", name));
    let mut it = Interp::new(&d);
    let src = format!(
        "db.open(\"{url}\")\n\
         db.exec(\"drop table if exists tasks\")\ndb.exec(\"drop table if exists people\")\ndb.exec(\"drop table if exists me\")\n\
         db.exec(\"create table people (id {id}, name varchar(40) not null)\")\n\
         db.exec(\"create table tasks (id {id}, owner int not null, team int, text varchar(80) not null, done boolean not null default false)\")\n\
         db.exec(\"create table me (v int, teams varchar(20))\")\n\
         db.exec(\"insert into me (v, teams) values (1, '10')\")\n\
         db.exec(\"insert into people (name) values ('Ada'), ('Bo')\")\n\
         db.exec(\"insert into tasks (owner, team, text) values (1, 10, 'a1'), (2, 10, 'b1'), (1, 20, 'a2'), (2, null, 'b2')\")\n\
         type Person = {{ id: int, name: str }}\n\
         type Task = {{ id: int, owner: int, team: int?, text: str, done: bool = false }}\n\
         fn who() = db.one(\"select v from me\").v\n\
         fn teams() = split(db.one(\"select teams from me\").teams ?? \"\", \",\") | filter((t) => t != \"\") | map((t) => int(t))\n\
         table people: Person {{ read: {{ id: who() }} }}\n\
         table tasks: Task {{\n    person: people by owner\n    read: {{ owner: who() }}\n    write: {{ owner: who() }}\n}}\n\
         type Shared = {{ id: int, owner: int, team: int?, text: str }}\n\
         table shared: Shared {{ read: {{ team: teams() }}, write: {{ team: teams() }} }}\n\
         db.exec(\"drop view if exists shared\")\n\
         db.exec(\"create view shared as select id, owner, team, text from tasks\")\n\
         component C(x, y) {{\n\
             state a = tasks.where({{ done: x }}, {{ order: \"id\" }})\n\
             state b = tasks.where({{}}, {{ order: \"id\", with: \"person\" }})\n\
             state c = tasks.count()\n\
             state d = tasks.find(x)\n\
             state e = shared.where({{ owner: x }}, {{ order: \"id\" }})\n\
             state f = people.where({{}}, {{ with: \"tasks\" }})\n\
             let g = () => tasks.insert({{ text: x, team: y }})\n\
             let h = () => tasks.update(x, {{ text: y }})\n\
             let i = () => tasks.delete(x)\n\
             let j = () => shared.count({{ owner: x }})\n\
             <p>x</p>\n\
         }}\n"
    );
    it.load_source(&src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    let all = doors(&it);
    (it, all)
}

fn eval(it: &mut Interp, e: &str) -> String {
    it.load_source(&format!("fn __t() {{\n{}\n}}\n", e), "case.qwe").unwrap_or_else(|x| panic!("{}\n{}", x, e));
    match it.call(&quillo::value::lookup(&it.globals, "__t").unwrap(), vec![], 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR: {}", e.msg),
        Err(_) => "returned".into(),
    }
}

/// The same rows through the doors on each database.
fn the_same_everywhere(what: &str, it: &mut Interp, all: &[(String, String, usize)]) {
    let d = |call: &str, n: usize| door(all, call, n).to_string();
    let mut same = |e: String, want: &str| assert_eq!(eval(it, &e), want, "{}: {}", what, e);
    let texts = "| map((t) => t.text)";
    // The rule's column and-ed with the filter's, with an order.
    same(format!("return {}(false) {}", d("tasks.where", 1), texts), "[\"a1\", \"a2\"]");
    same(format!("return {}(true)", d("tasks.where", 1)), "[]");
    same(format!("return [{}(), {}(1).text, {}(2)]", d("tasks.count", 0), d("tasks.find", 1), d("tasks.find", 1)), "[2, \"a1\", null]");
    // `with`, each way, held to the other table's rule.
    same(format!("return {}() | map((t) => [t.text, t.person.name])", d("tasks.where", 0)), "[[\"a1\", \"Ada\"], [\"a2\", \"Ada\"]]");
    same(format!("return {}() | map((p) => [p.name, p.tasks {}])", d("people.where", 0), texts), "[[\"Ada\", [\"a1\", \"a2\"]]]");
    // A rule whose value is a list: one of its items.
    same(format!("return [{}(1) {}, {}(2) {}, {}(2)]", d("shared.where", 1), texts, d("shared.where", 1), texts, d("shared.count", 1)), "[[\"a1\"], [\"b1\"], 1]");
    same(format!("db.exec(\"update me set teams = '10,20'\")\nreturn {}(1) {}", d("shared.where", 1), texts), "[\"a1\", \"a2\"]");
    same(format!("db.exec(\"update me set teams = ''\")\nreturn [{}(1), {}(1)]", d("shared.where", 1), d("shared.count", 1)), "[[], 0]");
    // Writes: the new row is the visitor's; another's row is as one that is not there.
    same(format!("let r = {}(\"new\", 30)\nreturn [r.owner, r.team, r.text, r.done]", d("tasks.insert", 2)), "[1, 30, \"new\", false]");
    same(format!("return [{}(2, \"x\"), {}(1, \"a1!\").text, {}(2), {}(3), {}(3)]", d("tasks.update", 2), d("tasks.update", 2), d("tasks.delete", 1), d("tasks.delete", 1), d("tasks.delete", 1)), "[null, \"a1!\", false, true, false]");
    // As the other person: their rows, and the row made above is not theirs.
    same(format!("db.exec(\"update me set v = 2\")\nreturn [{}(false) {}, {}(), {}(5), {}() | map((p) => p.name)]", d("tasks.where", 1), texts, d("tasks.count", 0), d("tasks.find", 1), d("people.where", 0)), "[[\"b1\", \"b2\"], 2, null, [\"Bo\"]]");
    // As nobody: no row, no change, and no new row.
    same(format!("db.exec(\"update me set v = null\")\nreturn [{}(false), {}(), {}(2), {}(), {}(), {}(2, \"x\"), {}(2)]", d("tasks.where", 1), d("tasks.count", 0), d("tasks.find", 1), d("tasks.where", 0), d("people.where", 0), d("tasks.update", 2), d("tasks.delete", 1)), "[[], 0, null, [], [], null, false]");
    same(format!("return {}(\"x\", 1)", d("tasks.insert", 2)), "ERROR: `tasks.insert`: the `write:` rule has a null in it for this visitor, so no row is theirs to make");
    // The calls on the server, with no rule: every row.
    same("return [tasks.count(), len(tasks.where({}, { with: \"person\" })), people.count()]".to_string(), "[4, 4, 2]");
}

#[test]
fn the_rules_on_sqlite() {
    let (mut it, all) = ruled("s", ":memory:", "integer primary key");
    the_same_everywhere("SQLite", &mut it, &all);
}

#[test]
fn the_rules_on_postgresql() {
    let Some(pg) = support::postgres("f114-doors") else {
        eprintln!("skipping: no PostgreSQL");
        return;
    };
    let (mut it, all) = ruled("pg", &pg.database("f114_doors"), "serial primary key");
    the_same_everywhere("PostgreSQL", &mut it, &all);
}

#[test]
fn the_rules_on_mariadb() {
    let Some(my) = support::mariadb("f114doors") else {
        eprintln!("skipping: no MariaDB server (mariadbd, mariadb-install-db) was found");
        return;
    };
    let (mut it, all) = ruled("my", &my.url("f114_doors"), "int auto_increment primary key");
    the_same_everywhere("MariaDB", &mut it, &all);
}

#[test]
fn a_rule_that_is_wrong_as_it_runs_refuses_the_call() {
    let run = |rule: &str, call: &str| {
        let d = support::temp_dir(&format!("f114d-wrong-{}", rule.len() + call.len()));
        let mut it = Interp::new(&d);
        let src = format!("db.open(\":memory:\")\ndb.exec(\"create table notes (id integer primary key, owner int, text text)\")\ndb.exec(\"insert into notes (owner, text) values (1, 'a'), (2, 'b')\")\ntype Note = {{ id: int, owner: int?, text: str? }}\nfn odd() = 5\nfn cols() = {{ nope: 1 }}\nfn deep() = {{ owner: {{ a: 1 }} }}\nfn mine() = {{ owner: [1, 2] }}\ntable notes: Note {{ {} }}\ncomponent C(x) {{\nstate a = {}\n<p>x</p>\n}}\n", rule, call);
        it.load_source(&src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        let all = doors(&it);
        let name = all[0].1.clone();
        eval(&mut it, &format!("return {}(1)", name))
    };
    // What a rule's map holds is looked at each time it is made.
    assert_eq!(run("read: { owner: [1, 2] }", "notes.find(x)"), "{ id: 1, owner: 1, text: \"a\" }");
    assert_eq!(run("read: { owner: [] }", "notes.find(x)"), "null");
    assert_eq!(run("read: { owner: { a: 1 } }", "notes.find(x)"), "ERROR: `table notes`'s `read:` rule: `owner` is map, which is no column's value");
    assert_eq!(run("read: { owner: err(\"x\") }", "notes.find(x)"), "ERROR: `table notes`'s `read:` rule: `owner` is error, which is no column's value");
    assert_eq!(run("write: { owner: len }", "notes.delete(x)"), "ERROR: `table notes`'s `write:` rule: `owner` is fn, which is no column's value");
    // A list in a `write:` rule: the new row's own value must be one of its items.
    assert_eq!(run("write: { owner: [1, 2] }", "notes.insert({ owner: x })"), "{ id: 3, owner: 1 }");
    assert_eq!(run("write: { owner: [2, 3] }", "notes.insert({ owner: x })"), "ERROR: `notes.insert`: the `write:` rule holds `owner` to one of 2 values, and the row's is not one of them");
    assert_eq!(run("write: { owner: [2, 3] }", "notes.insert({ text: x })"), "ERROR: `notes.insert`: the `write:` rule holds `owner` to one of 2 values, and the row's is not one of them");
    assert_eq!(run("write: { owner: [2, 3] }", "notes.delete(x)"), "false");
    assert_eq!(run("write: { owner: [1, 3] }", "notes.delete(x)"), "true");
    assert_eq!(run("write: all", "notes.update(x, { owner: 9 })"), "{ id: 1, owner: 9, text: \"a\" }");
    // Run unchecked (`quillo check` says each of these before): a rule that names no column of
    // the record, and a change to a column of the `write:` rule.
    assert_eq!(run("read: { nope: 1 }", "notes.find(x)"), "ERROR: `notes.find`: the `read:` rule's `nope` is not a field of Note, which has id, owner, text");
    assert_eq!(run("write: { owner: 1 }", "notes.update(x, { owner: 2 })"), "ERROR: `notes.update`: `owner` is a column of the `write:` rule, which a change from a component leaves as it is");
    assert_eq!(run("write: { owner: 1 }", "notes.update(x, { text: \"mine now\" })"), "{ id: 1, owner: 1, text: \"mine now\" }");
    assert_eq!(run("write: { owner: 2 }", "notes.update(x, { text: \"not mine\" })"), "null");
}

#[test]
fn a_door_whose_table_lost_its_rule_is_shut() {
    // A door is made for a table with a rule. Loaded again with the rule gone (an edit under
    // `--watch`, a script), the door of the page already open answers nothing.
    let d = support::temp_dir("f114d-lost");
    let mut it = Interp::new(&d);
    let decl = "db.open(\":memory:\")\ndb.exec(\"create table notes (id integer primary key, owner int)\")\ndb.exec(\"insert into notes (owner) values (1)\")\ntype Note = { id: int, owner: int? }\n";
    it.load_source(&format!("{}table notes: Note {{ read: all, write: all }}\ncomponent C(x) {{\nstate a = notes.count()\nlet g = () => notes.delete(x)\n<p>x</p>\n}}\n", decl), "app.qwe").unwrap();
    let all = doors(&it);
    let (count, delete) = (door(&all, "notes.count", 0).to_string(), door(&all, "notes.delete", 1).to_string());
    assert_eq!(eval(&mut it, &format!("return {}()", count)), "1");
    it.load_source("table notes: Note\n", "app.qwe").unwrap();
    assert_eq!(eval(&mut it, &format!("return {}()", count)), "ERROR: `notes.count` in a component needs `table notes` to say who may read its rows: `read: all` for anyone, or the columns a row must have, `read: { owner: session().user }`");
    assert_eq!(eval(&mut it, &format!("return {}(1)", delete)), "ERROR: `notes.delete` in a component needs `table notes` to say who may write its rows: `write: all` for anyone, or the columns a row must have, `write: { owner: session().user }`");
    assert_eq!(eval(&mut it, "return notes.count()"), "1");
    // The parser's own call written by hand with a rule that gives no map.
    it.load_source("let notes = __table(\"notes\", \"Note\", { \"$read\": () => 5 })\n", "app.qwe").unwrap();
    assert_eq!(eval(&mut it, &format!("return {}()", count)), "ERROR: `table notes`'s `read:` rule is the columns a row must have, a map");
}

/// A component's own value with a table's name is that value from where it is declared: the
/// parser made every `notes.find(...)` in a component the table's door, so the list a `state
/// notes = live(notes.where(...))` holds could not be called (`notes.find((n) => n.done)` was
/// refused as a call that waits on the server).
#[test]
fn a_components_own_value_with_a_tables_name_is_that_value() {
    const T: &str = "db.open(\":memory:\")\n\
        db.exec(\"create table notes (id integer primary key, text text not null)\")\n\
        db.exec(\"insert into notes (text) values ('a'), ('b')\")\n\
        type Note = { id: int, text: str }\n\
        table notes: Note { read: all, write: all }\n";
    let d = support::temp_dir("f114d-own");
    let mut it = Interp::new(&d);
    let src = format!(
        "{}\
        component Before() {{\n    state n = notes.count()\n    <p>{{n}}</p>\n}}\n\
        let early = str(<Before/>)\n\
        component State() {{\n    state notes = live(notes.where({{}}, {{ order: \"id\" }}))\n    let second = notes.find((n) => n.id == 2)\n    <ul>{{for n in notes => <li>{{n.text}}</li>}}<li>{{second.text}}</li><li>{{notes.count((n) => n.id > 0)}}</li></ul>\n}}\n\
        let shown = str(<State/>)\n\
        component Let() {{\n    let notes = [{{ id: 1, text: \"mine\" }}, {{ id: 2, text: \"too\" }}]\n    <ul><li>{{notes.count((x) => x.id == 1)}}</li><li>{{notes.find((x) => x.id == 2).text}}</li></ul>\n}}\n\
        component Taken() {{\n    let [notes, other] = [[5, 6, 7], 1]\n    <p>{{notes.count((x) => x > other)}}</p>\n}}\n\
        component Each() {{\n    <ul>{{for notes in [[1, 2], [3]] => <li>{{notes.len()}}</li>}}{{[[7]].map((notes) => <b>{{notes.count((x) => x > 0)}}</b>)}}{{[[8, 9]].map(notes => <i>{{notes.len()}}</i>)}}</ul>\n}}\n\
        component After() {{\n    state n = notes.count({{ id: 1 }})\n    state one = notes.find(2)\n    <p>{{n}} {{one.text}}</p>\n}}\n\
        fn server_side() {{\n    let notes = [1, 2, 3]\n    return notes.count((x) => x > 1)\n}}\n",
        T
    );
    it.load_source(&src, "app.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    // A door is known where a top level under its component shows that component: it is made
    // before the component, not at the file's end.
    assert!(eval(&mut it, "early").contains("<p>2</p>"), "{}", eval(&mut it, "early"));
    // The state's own value is given by the table's door; from its declaration on, the name is
    // the state's list.
    let shown = eval(&mut it, "shown");
    assert!(shown.contains("<ul><li>a</li><li>b</li><li>b</li><li>2</li></ul>"), "{}", shown);
    // A `let`, a pattern's names, a `for`'s item, a function's parameter in both forms.
    assert!(eval(&mut it, "str(<Let/>)").contains("<ul><li>1</li><li>too</li></ul>"));
    assert!(eval(&mut it, "str(<Taken/>)").contains("<p>3</p>"));
    assert!(eval(&mut it, "str(<Each/>)").contains("<ul><li>2</li><li>1</li><b>1</b><i>2</i></ul>"));
    // The next component's `notes` is the table again; a function on the server is as it was.
    assert!(eval(&mut it, "str(<After/>)").contains("<p>1 b</p>"));
    assert_eq!(eval(&mut it, "server_side()"), "2");
    // The doors: `count()` and `where` with an order from Before and State, `count({ id: 1 })`
    // and `find` (its id is a value sent) from After, and none for a call on a component's own
    // value.
    let all = doors(&it);
    let calls: Vec<(&str, usize)> = all.iter().map(|(c, _, n)| (c.as_str(), *n)).collect();
    assert_eq!(calls, [("notes.count", 0), ("notes.count", 0), ("notes.find", 1), ("notes.where", 0)], "{:?}", all);
    // After the name is the component's own, a table's call under it is the value's call, and
    // refused as that: no door is made for a list.
    let got = said("own-late", &format!("{}component Late() {{\n    state shown = 0\n    let notes = [1]\n    <button onclick={{() => {{ shown = notes.count({{ id: 1 }}) }}}}>{{shown}}</button>\n}}\nroute GET / = <Late/>\n", T));
    assert_eq!(got, ["9: `count`'s `f` must be a function, got map: `xs.count((x) => …)`"]);
    // A `for`'s item and a function's parameter hide the table in their own body only: after
    // it, in the same component, the name is the table again, and its call a door.
    let src = format!(
        "{}component Mixed() {{\n    let sizes = [[1], [2, 3]].map((notes) => notes.len())\n    let more = [[4]].map(notes => notes.len())\n    let each = for notes in [[1, 2, 3]] => notes.len()\n    state n = notes.count()\n    <p>{{n}} {{sizes[1]}} {{more[0]}} {{each[0]}}</p>\n}}\n",
        T
    );
    assert_eq!(said("own-inner", &format!("{}route GET / = <Mixed/>\n", src)), Vec::<String>::new());
    let mut inner = Interp::new(&d);
    inner.load_source(&src, "inner.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    assert!(eval(&mut inner, "str(<Mixed/>)").contains("<p>2 2 1 3</p>"));
    // A `let` in a block of the component holds to the component's end: a table's call after
    // it is not a door, and `quillo check` refuses it.
    let got = said("own-block", &format!("{}component Blocked() {{\n    state n = 0\n    <button onclick={{() => {{\n        if n == 0 {{\n            let notes = [1]\n            n = notes.len()\n        }}\n        n = notes.count()\n    }}}}>{{n}}</button>\n}}\nroute GET / = <Blocked/>\n", T));
    assert_eq!(got.len(), 1, "{:?}", got);
    assert!(got[0].starts_with("13: `notes.count()` asks the database on the server, and <Blocked> also runs in the browser"), "{:?}", got);
    // A parameter of the component, as before; and a name that is no table's hides nothing.
    let got = said("own-param", &format!("{}component P(notes) {{\n    <p>{{notes.count((x) => x > 0)}}</p>\n}}\ncomponent Q() {{\n    let other = [1]\n    state n = notes.count()\n    <p>{{n}} {{other.len()}}</p>\n}}\nroute GET / = <div><P notes={{[1]}}/><Q/></div>\n", T));
    assert_eq!(got, Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&d);
}
