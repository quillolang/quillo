//! FEEDBACK140.md, Q-1706: rows made alike share their keys: a literal's, a record's, a long
//! database result's and a long JSON list's (branch shared-keys). What a program sees of them is
//! what it saw of maps with keys of their own; what they hold is their values.
//!
//! Bytes are what this thread is given by the allocator, exact on every machine and in every build.
//! The map itself is held against an ordinary one in src/value.rs (`shared_keys`).

mod support;

use quillo::value::{Key, Map};
use quillo::Value;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

/// The system's allocator, counting what each thread has allocated and not freed (as
/// tests/feedback109.rs counts).
struct Counting;

thread_local! {
    static NOW: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

fn count(d: isize) {
    let _ = NOW.try_with(|n| n.set(n.get() + d));
}

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        count(l.size() as isize);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        count(-(l.size() as isize));
        unsafe { std::alloc::System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// The bytes `v` holds: what is freed when it goes.
fn held(v: Value) -> usize {
    let before = NOW.with(|n| n.get());
    drop(v);
    (before - NOW.with(|n| n.get())).max(0) as usize
}

fn loaded(src: &str) -> quillo::Interp {
    let mut it = quillo::Interp::new(".");
    it.load_source(src, "case.qwe").unwrap_or_else(|e| panic!("{}\n--- source ---\n{}", e, src));
    it
}

fn called(it: &mut quillo::Interp, name: &str, args: Vec<Value>) -> Value {
    let f = quillo::value::lookup(&it.globals, name).unwrap();
    match it.call(&f, args, 0) {
        Ok(v) | Err(quillo::interp::Ctrl::Return(v)) => v,
        Err(quillo::interp::Ctrl::Error(e)) => panic!("{}: {}", name, e.msg),
        Err(quillo::interp::Ctrl::Reply(_)) => panic!("{}: a reply", name),
    }
}

const HEAD: usize = 2 * std::mem::size_of::<usize>() + std::mem::size_of::<Map>();

/// A row of `n` values that shares its keys, and a map of `n` with its own.
fn shared(n: usize) -> usize {
    HEAD + n * std::mem::size_of::<Value>()
}
fn apart(n: usize) -> usize {
    HEAD + n * std::mem::size_of::<(Key, Value)>()
}

/// The bytes the last map of a list holds, once the list has let go of the rest but the one before
/// it, which holds the keys they may share.
fn last(v: Value) -> usize {
    let Value::List(l) = v else { panic!("a list: {}", v.repr()) };
    let (_before, row) = (l[l.len() - 2].clone(), l.last().unwrap().clone());
    drop(l);
    held(row)
}

#[test]
fn a_literal_of_three_fields_or_more_holds_its_values_alone() {
    // 0, 1 and 2 fields have keys of their own; from 3 on, past 8 (where a map has a table) and
    // with long and unicode keys, they are shared. Each literal once before, so that what is kept
    // with it is not counted.
    let field = |i: usize| match i % 5 {
        3 => format!("\"é{}😀\": i", i),
        4 => format!("\"a key that is longer than 22 bytes {}\": i", i),
        _ => format!("f{}: i", i),
    };
    let src: String = [0usize, 1, 2, 3, 4, 8, 9, 12, 100].iter().map(|n| format!("fn row{}(i) {{\n    return {{ {} }}\n}}\n", n, (0..*n).map(field).collect::<Vec<_>>().join(", "))).collect();
    let mut it = loaded(&src);
    for n in [0usize, 1, 2, 3, 4, 8, 9, 12, 100] {
        let name = format!("row{}", n);
        drop(called(&mut it, &name, vec![Value::Int(1)]));
        let v = called(&mut it, &name, vec![Value::Int(7)]);
        let Value::Map(m) = &v else { panic!() };
        assert_eq!(m.len(), n);
        assert!(m.values().all(|x| x.repr() == "7"));
        drop(v.clone());
        assert_eq!(held(v), if n < 3 { apart(n) } else { shared(n) }, "Q-1706: a literal of {} fields", n);
    }
    assert_eq!((apart(4), shared(4)), (208, 112), "a row of 4 fields");
}

#[test]
fn a_record_holds_its_values_alone_where_no_field_is_left_out() {
    let src = r#"type Row = { id: int, name: str, note: str?, paid: bool = false }
type Two = { a: int, b: int }
fn all(i) {
    return Row({ paid: true, name: "n", id: i, note: "x" })
}
fn defaulted(i) {
    return Row({ id: i, name: "n", note: "x" })
}
fn without(i) {
    return Row({ id: i, name: "n" })
}
fn two(i) {
    return Two({ b: i, a: 1 })
}
fn changed(i) {
    let r = all(i)
    return [set(r, "id", 9), { ...r, name: "m" }, remove(r, "note"), set(r, "more", 1), r, Row(r), Row(set(r, "id", 5))]
}
"#;
    let mut it = loaded(src);
    for (name, shown, bytes) in [
        ("all", r#"{ id: 7, name: "n", note: "x", paid: true }"#, Some(shared(4))),
        ("defaulted", r#"{ id: 7, name: "n", note: "x", paid: false }"#, Some(shared(4))),
        // One left out: a map of the three it has.
        ("without", r#"{ id: 7, name: "n", paid: false }"#, None),
        ("two", "{ a: 1, b: 7 }", Some(apart(2))),
    ] {
        drop(called(&mut it, name, vec![Value::Int(1)]));
        let v = called(&mut it, name, vec![Value::Int(7)]);
        assert_eq!(v.repr(), shown, "{}", name);
        let Value::Map(m) = v else { panic!() };
        // Its texts are the program's own, or the record's: not counted here.
        let mut ints = (*m).clone();
        drop(m);
        ints.values_mut().for_each(|x| *x = Value::Int(0));
        let v = Value::map(ints);
        if let Some(bytes) = bytes {
            assert_eq!(held(v), bytes, "Q-1706: `{}`", name);
        } else {
            assert_eq!(held(v), apart(3), "Q-1706: `{}`", name);
        }
    }
    assert_eq!(
        called(&mut it, "changed", vec![Value::Int(7)]).repr(),
        r#"[{ id: 9, name: "n", note: "x", paid: true }, { id: 7, name: "m", note: "x", paid: true }, { id: 7, name: "n", paid: true }, { id: 7, name: "n", note: "x", paid: true, more: 1 }, { id: 7, name: "n", note: "x", paid: true }, { id: 7, name: "n", note: "x", paid: true }, { id: 5, name: "n", note: "x", paid: true }]"#
    );
}

#[test]
fn a_long_json_list_holds_the_values_of_its_maps_alone() {
    // The first 17 of a list have keys of their own; from the 18th on they share them, in a wide
    // row too, which had a table.
    let rows = |n: usize, fields: usize| {
        let row = |i: usize| format!("{{{}}}", (0..fields).map(|f| format!("\"f{}\":{}", f, i)).collect::<Vec<_>>().join(","));
        Value::parse_json(&format!("[{}]", (0..n).map(row).collect::<Vec<_>>().join(","))).unwrap()
    };
    for fields in [1usize, 4, 8] {
        assert_eq!(last(rows(17, fields)), apart(fields), "Q-1706: the 17th of {} fields", fields);
        assert_eq!(last(rows(1000, fields)), shared(fields), "Q-1706: the last of 1,000 of {} fields", fields);
    }
    for fields in [9usize, 12, 256] {
        assert!(last(rows(17, fields)) > apart(fields));
        assert_eq!(last(rows(1000, fields)), shared(fields), "Q-1706: the last of 1,000 of {} fields", fields);
    }
    // Past 256 fields each has its own, as before.
    assert!(last(rows(40, 257)) > apart(257));
}

#[test]
fn a_visitors_shared_rows_are_counted_under_the_memory_limit() {
    // Under --max-memory 1MB a body's rows are counted at what they take: as many of 4 fields as
    // 1 MB holds at 112 bytes a row, with the list's room (16 bytes a row, grown by twice), and
    // no more: neither a row uncounted, nor one counted as if its keys were its own.
    let dir = support::temp_dir("feedback140-body");
    std::fs::write(dir.join("main.qwe"), "route POST /n = `${len(request.json ?? [])}`\n").unwrap();
    let log = dir.join("server.log");
    let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .arg("run")
        .arg(dir.join("main.qwe"))
        .args(["--port", "0", "--log", "off", "--max-memory", "1MB"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    support::stop_with_tests(&child);
    let port = support::port_in_log(&mut child, &log, Duration::from_secs(60));
    let json = [("Content-Type", "application/json")];
    let fits = |row: &dyn Fn(usize) -> String, n: usize| {
        let body = format!("[{}]", (0..n).map(row).collect::<Vec<_>>().join(","));
        let a = support::send(port, "POST", "/n", &json, &body);
        assert!((a.status, a.body.as_str()) == (200, &n.to_string()) || a.status == 500, "{} rows: {} {}", n, a.status, a.body);
        a.status == 200
    };
    // The most rows that fit, between one that does and one that does not.
    let most = |row: &dyn Fn(usize) -> String, mut low: usize, mut high: usize| {
        assert!(fits(row, low) && !fits(row, high));
        while high - low > 1 {
            let mid = (low + high) / 2;
            if fits(row, mid) {
                low = mid
            } else {
                high = mid
            }
        }
        low
    };
    let limit = 1usize << 20;
    let four = |i: usize| format!("{{\"id\":{},\"a\":1,\"b\":2,\"c\":3}}", i % 10);
    let n = most(&four, 4_000, 12_000);
    let took = n * shared(4) + 17 * (apart(4) - shared(4)) + n.next_power_of_two() * 16;
    assert!(took <= limit && took > limit - 2 * limit / 8, "Q-1706: {} rows of 4 fields, {} bytes, fit 1MB", n, took);
    assert!(n > limit / apart(4), "Q-1706: more fit than with keys of their own: {}", n);
    // Rows that turn out not to be alike at their last key are maps of their own, counted as such.
    let unlike = |i: usize| if i < 17 { four(i) } else { format!("{{\"id\":{},\"a\":1,\"b\":2,\"d\":3}}", i % 10) };
    let n = most(&unlike, 3_000, 12_000);
    let took = n * apart(4) + n.next_power_of_two() * 16;
    assert!(took <= limit && took > limit - limit / 8, "Q-1706: {} rows with keys of their own, {} bytes, fit 1MB", n, took);
    // So too where that key is long, and its text is counted with each.
    let long = |i: usize| if i < 17 { four(i) } else { format!("{{\"id\":{},\"a\":1,\"b\":2,\"{}\":3}}", i % 10, "é".repeat(100)) };
    let n = most(&long, 1_000, 5_000);
    assert!(n * (apart(4) + 200) <= limit && n * (apart(4) + 240) + n.next_power_of_two() * 16 > limit - limit / 8, "Q-1706: {} rows with a key of 200 bytes fit 1MB", n);
    // A long text in a row, and rows inside rows, are counted still.
    let text = |i: usize| format!("{{\"id\":{},\"t\":\"{}\"}}", i % 10, "x".repeat(1000));
    let n = most(&text, 100, 2_000);
    assert!(n * 1000 <= limit && n * 1200 > limit - limit / 8, "Q-1706: {} rows of a 1,000-byte text fit 1MB", n);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a program sees of a table's rows, given its database's URL and how the types are spelt.
fn a_databases_rows(url: &str, dir: &std::path::Path, text: &str) {
    let src = format!(
        r#"let conn = db.connect("{url}")
fn fill() {{
    conn.exec("create table t140 (id integer primary key, name {text}, total integer, note {text})")
    for i in range(0, 40) {{
        conn.exec("insert into t140 values (?, ?, ?, ?)", i, "né " + str(i), i * 2, i % 2 == 0 ? null : "x")
    }}
    return null
}}
fn rows(n) {{
    return conn.query("select id, name, total, note from t140 where id < ? order by id", n)
}}
fn ints(n) {{
    return conn.query("select id, total, id as a, id as b from t140 where id < ? order by id", n)
}}
fn twice() {{
    return conn.query("select id, total as id from t140 order by 1")
}}
fn used() {{
    let rs = rows(40)
    let r = rs[30]
    return [
        r, r.name, r["total"], keys(r), len(r), has(r, "note"), has(r, "nope"), r.nope ?? "none",
        json.stringify(r), {{ ...r, name: "z" }}, {{ ...r, more: 1 }}, set(r, "id", 0), remove(r, "name"), merge(r, {{ total: 1, last: 2 }}),
        r == rows(40)[30], r == {{ note: null, total: 60, name: "né 30", id: 30 }}, rs[30], rs | filter((x) => x.id > 37) | map((x) => x.total),
        rs | sort_by((x) => 0 - x.id) | first(),
    ]
}}
"#
    );
    let mut it = quillo::Interp::new(dir.to_str().unwrap());
    it.load_source(&src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    called(&mut it, "fill", vec![]);
    // Every row, of a short answer and a long one, reads as it should.
    for n in [0usize, 1, 15, 16, 17, 18, 40] {
        let v = called(&mut it, "rows", vec![Value::Int(n as i64)]);
        let want: Vec<String> = (0..n).map(|i| format!("{{ id: {}, name: \"né {}\", total: {}, note: {} }}", i, i, i * 2, if i % 2 == 0 { "null" } else { "\"x\"" })).collect();
        assert_eq!(v.repr(), format!("[{}]", want.join(", ")), "{} rows from {}", n, url);
    }
    assert_eq!(last(called(&mut it, "ints", vec![Value::Int(16)])), apart(4), "Q-1706: a row of a page's few, {}", url);
    assert_eq!(last(called(&mut it, "ints", vec![Value::Int(40)])), shared(4), "Q-1706: a row of a long answer, {}", url);
    assert_eq!(
        called(&mut it, "used", vec![]).repr(),
        concat!(
            r#"[{ id: 30, name: "né 30", total: 60, note: null }, "né 30", 60, ["id", "name", "total", "note"], 4, true, false, "none", "#,
            r#""{\"id\":30,\"name\":\"né 30\",\"total\":60,\"note\":null}", { id: 30, name: "z", total: 60, note: null }, { id: 30, name: "né 30", total: 60, note: null, more: 1 }, "#,
            r#"{ id: 0, name: "né 30", total: 60, note: null }, { id: 30, total: 60, note: null }, { id: 30, name: "né 30", total: 1, note: null, last: 2 }, "#,
            r#"true, true, { id: 30, name: "né 30", total: 60, note: null }, [76, 78], { id: 39, name: "né 39", total: 78, note: "x" }]"#
        )
    );
    // Two columns of one name: the last one's value, once, as in a short answer.
    let v = called(&mut it, "twice", vec![]);
    let Value::List(l) = &v else { panic!() };
    assert_eq!((l.len(), l[0].repr(), l[39].repr()), (40, "{ id: 0 }".into(), "{ id: 78 }".into()));
}

#[test]
fn a_long_answer_from_sqlite_shares_its_keys() {
    let dir = support::temp_dir("feedback140-sqlite");
    a_databases_rows("t.db", &dir, "text");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_long_answer_from_postgresql_shares_its_keys() {
    let Some(pg) = support::postgres("feedback140") else { return };
    a_databases_rows(&pg.url, &PathBuf::from("."), "text");
}

#[test]
fn a_long_answer_from_mysql_shares_its_keys() {
    let Some(my) = support::mariadb("feedback140") else { return };
    a_databases_rows(&my.url("test"), &PathBuf::from("."), "varchar(100)");
}

#[test]
fn every_thread_reads_and_changes_rows_of_the_same_keys() {
    // A literal's keys are held by all the threads at once and counted by none.
    let src = "fn work(n) {\n    let t = 0\n    for i in range(0, n) {\n        let r = { id: i, a: 1, b: \"x\", c: [i] }\n        let q = set(r, \"a\", i)\n        let s = { ...q, d: 1 }\n        t = t + q.a + len(s) + s.c[0]\n    }\n    return t\n}\n";
    let sums: Vec<String> = std::thread::scope(|s| {
        let all: Vec<_> = (0..8).map(|_| s.spawn(move || called(&mut loaded(src), "work", vec![Value::Int(20_000)]).repr())).collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let want = (0..20_000i64).map(|i| 2 * i + 5).sum::<i64>().to_string();
    assert!(sums.iter().all(|x| *x == want), "{:?}", sums);
}
