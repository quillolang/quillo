//! FEEDBACK114.md, decisions 2 and 3: a component's table calls in a real browser. The page's
//! own code calls the doors (it holds no table, column or SQL), and live data follows a door's
//! write. A Chrome test: run alone, `-- --test-threads=1`. Branch feedback114-table.

mod support;

use std::path::PathBuf;
use std::process::Command;

const APP: &str = r#"db.open(":memory:")
db.exec("create table notes (id integer primary key, owner int not null, text text not null, done boolean not null default false, secret text default 'argon2-SECRET')")
db.exec("insert into notes (owner, text) values (1, 'first'), (2, 'row-of-another')")
type Note = { id: int, owner: int, text: str, done: bool = false }
table notes: Note {
    read: { owner: 1 }
    write: { owner: 1 }
}
component Notes() {
    state mine = live(notes.where({ done: false }, { order: "id" }))
    state draft = "ünï 名前 <b>"
    state said = "-"
    <div>
        <ul id="list">{for n in mine ?? [] => <li key={n.id}>{n.text}<button class="x" onclick={() => notes.delete(n.id)}>x</button><button class="ok" onclick={() => notes.update(n.id, { done: true })}>ok</button></li>}</ul>
        <button id="add" onclick={() => notes.insert({ text: draft, owner: 2 })}>+</button>
        <button id="n" onclick={() => { said = str(notes.count()) }}>n</button>
        <p id="said">{said}</p>
    </div>
}
route GET / = <html><body><Notes/></body></html>
"#;

#[test]
fn a_page_reads_and_writes_a_table_through_its_doors() {
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let d = support::temp_dir("f114dc-app");
    std::fs::write(d.join("main.qwe"), APP).unwrap();
    let s = support::serve(&d.join("main.qwe"), &[]);
    // What the browser is sent holds no table's name beside the doors', no column and no SQL.
    let page = support::send(s.port, "GET", "/", &[], "").body;
    let mut sent = page.clone();
    for src in page.split("\"/_quillo/").skip(1).filter_map(|r| r.split('"').next()) {
        sent.push_str(&support::send(s.port, "GET", &format!("/_quillo/{}", src), &[], "").body);
    }
    assert!(sent.contains("__notes_where_") && sent.contains("__notes_insert_"), "{}", &sent[..sent.len().min(2000)]);
    // Words the runtime's own text does not hold: under QUILLO_RUNTIME_COVERAGE (CI) it is sent
    // with its comments, which say "select " of the element and "not shown" of a node; the test
    // first looked for those two and failed there (FEEDBACK114.md, decisions 2 and 3, found by
    // CI; branch feedback114-table).
    for absent in ["argon2", "secret", "select *", "select \"", "from \"notes\"", "delete from", "insert into", "$read", "$write", "__table", "row-of-another"] {
        assert!(!sent.contains(absent), "{} is in what the browser is sent", absent);
    }
    let script = r##"(async () => {
  const tick = (ms) => new Promise((r) => setTimeout(r, ms));
  for (let i = 0; i < 300 && !(window[Symbol.for("quillo")] || {}).booted; i++) await tick(30);
  const list = () => [...document.querySelectorAll("#list li")].map((li) => li.firstChild.textContent);
  const until = async (f) => { for (let i = 0; i < 200 && !f(); i++) await tick(30); return f(); };
  const press = (el) => { el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); el.click(); };
  const out = { first: list() };
  press(document.getElementById("add"));
  out.added = await until(() => list().length === 2) && list();
  press(document.getElementById("n"));
  out.count = await until(() => document.getElementById("said").textContent !== "-") && document.getElementById("said").textContent;
  press(document.querySelector("#list li .ok"));
  out.done = await until(() => list().length === 1) && list();
  press(document.querySelector("#list li .x"));
  out.gone = await until(() => list().length === 0) && list();
  out.html = document.getElementById("list").innerHTML.includes("<b>");
  document.body.dataset.result = JSON.stringify(out);
})();"##;
    let tdir = support::temp_dir("f114dc-run");
    std::fs::write(tdir.join("t.js"), script).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let out = Command::new("node").arg(root.join("browser/run.js")).arg(&chrome).arg(format!("http://127.0.0.1:{}/", s.port)).arg(tdir.join("profile")).arg("30000").arg(tdir.join("t.js")).output().expect("node");
    let _ = std::fs::remove_dir_all(&tdir);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    // The row of another owner is never on the page; the new row is the rule's owner's, though
    // the source says 2, and its text is text.
    assert_eq!(r["first"], serde_json::json!(["first"]), "{r}");
    assert_eq!(r["added"], serde_json::json!(["first", "ünï 名前 <b>"]), "{r}");
    assert_eq!(r["count"], "2", "{r}");
    assert_eq!(r["done"], serde_json::json!(["ünï 名前 <b>"]), "{r}");
    assert_eq!(r["gone"], serde_json::json!([]), "{r}");
    assert_eq!(r["html"], false, "{r}");
}
