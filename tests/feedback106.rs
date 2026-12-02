//! Regression tests for FEEDBACK106 (`Q-1570` to `Q-1575`):
//! `test fn` declarations (identifier and quoted description), `quillo test` discovery & isolated
//! sandbox execution, `assert`/`assert_eq`/`assert_ne` marked errors, and production exclusion.

mod support;

use quillo::ast::Stmt;
use quillo::check::{check_file_opts, check_source, check_test_file_opts, Options, Severity, SymbolKind};
use quillo::parser::Parser;
use quillo::Interp;
use std::collections::HashMap;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use support::temp_dir;

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = temp_dir(&format!("fb106-{}", name));
    for (file, text) in files {
        if let Some(parent) = Path::new(file).parent() {
            std::fs::create_dir_all(d.join(parent)).unwrap();
        }
        std::fs::write(d.join(file), text).unwrap();
    }
    d
}

fn quillo_cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

// FEEDBACK106 Q-1570: `@test` remains refused under Quillo's no-decorators design and points to `test fn`,
// while `test fn name()` and `test fn "description" ()` parse cleanly and `test` stays a valid identifier.
#[test]
fn q1570_test_fn_syntax_and_no_decorators() {
    let err_at = Parser::new("@test\nfn add(a, b) = a + b").parse_program().unwrap_err();
    assert!(err_at.msg.contains("no decorators"), "unexpected msg: {}", err_at.msg);
    assert!(err_at.msg.contains("test fn"), "expected `test fn` hint in: {}", err_at.msg);

    let stmts = Parser::new(
        r#"
test fn adds_two() {
    assert_eq(1 + 2, 3)
}
test fn "handles an empty cart" () = assert(true)
"#,
    )
    .parse_program()
    .unwrap();
    assert_eq!(stmts.len(), 2);
    match &stmts[0] {
        Stmt::Fn(d) => {
            assert!(d.test);
            assert_eq!(d.name, "adds_two");
            assert!(d.params.is_empty());
        }
        other => panic!("expected Fn, got {:?}", other),
    }
    match &stmts[1] {
        Stmt::Fn(d) => {
            assert!(d.test);
            assert_eq!(d.name, "handles an empty cart");
            assert!(d.params.is_empty());
        }
        other => panic!("expected Fn, got {:?}", other),
    }

    // `test` still works as an ordinary identifier (variable, function name, standalone expr).
    let ident_ok = Parser::new("let test = 1\nfn test_helper() = test\ntest\nfn after() = 2").parse_program().unwrap();
    assert_eq!(ident_ok.len(), 4);
    assert!(matches!(&ident_ok[3], Stmt::Fn(d) if !d.test && d.name == "after"));

    // Disallowed forms: private/public/mcp/server/nested/empty-name/params.
    for bad_src in [
        "private test fn p() {}",
        "public test fn p() {}",
        "test fn mcp tool() {}",
        "test server fn s() {}",
        "server test fn s() {}",
        "fn outer() {\n    test fn inner() {}\n}",
        "test fn \"   \" () {}",
        "test fn `hi ${x}` () {}",
    ] {
        assert!(Parser::new(bad_src).parse_program().is_err(), "should fail to parse: {}", bad_src);
    }

    let param_check = check_source("test fn bad(x: int) = assert_eq(x, 1)", "main.qwe", Path::new("."));
    assert!(
        param_check.errors().any(|d| d.message.contains("takes no parameters")),
        "expected parameter error, got: {:?}",
        param_check.diagnostics
    );

    // Calling a `test fn` directly from non-test code is refused by `quillo check`.
    let call_check = check_source("test fn my_t() = assert(true)\nfn run_it() = my_t()", "main.qwe", Path::new("."));
    assert!(
        call_check.errors().any(|d| d.message.contains("cannot be called directly")),
        "expected call error, got: {:?}",
        call_check.diagnostics
    );
}

// FEEDBACK106 Q-1572: `assert`, `assert_eq`, and `assert_ne` return marked `Value::Err` values on
// failure, integrate with `is_err`/`??`/`?`, and fail the `test fn` cleanly on the first failing statement.
#[test]
fn q1572_assertions_as_marked_errors() {
    let ok = quillo::eval_str(
        r#"
let passed = assert(true)
let eq_ok = assert_eq([1, { a: "x" }], [1, { a: "x" }])
let ne_ok = assert_ne(10, 20)
let caught = assert_eq(1 + 1, 3, "math")
let cond_err = assert(err("boom"))
let neg_msg = assert(false, "explicit failure")
let neg_ne = assert_ne("same", "same")
[passed, eq_ok, ne_ok, is_err(caught), caught.error, is_err(cond_err), cond_err.error, neg_msg.error, neg_ne.error]
"#,
    )
    .unwrap();
    let list = match ok {
        quillo::Value::List(l) => l,
        other => panic!("expected list, got {}", other.repr()),
    };
    let eq = |idx: usize, want: quillo::Value| {
        assert!(
            quillo::value::equal(&list[idx], &want),
            "item {}: expected {}, got {}",
            idx,
            want.repr(),
            list[idx].repr()
        );
    };
    eq(0, quillo::Value::Nil);
    eq(1, quillo::Value::Nil);
    eq(2, quillo::Value::Nil);
    eq(3, quillo::Value::Bool(true));
    eq(4, quillo::Value::str("math: expected 3, got 2"));
    eq(5, quillo::Value::Bool(true));
    eq(6, quillo::Value::str("assertion failed: got error (it failed before this call, <input>:6: boom)"));
    eq(7, quillo::Value::str("explicit failure"));
    eq(8, quillo::Value::str("expected values to differ, both were \"same\""));

    // Inside `run_test_case`: first dropped failure wins even if a subsequent line would error.
    let mut interp = Interp::new_for_test(".");
    interp
        .load_source(
            r#"
test fn stops_at_first_assertion() {
    let item = null
    assert(item != null, "item should exist")
    assert_eq(item.name, "ada")
}
test fn inspects_err_intentionally() {
    let e = assert_eq(2, 3)
    assert(is_err(e), "expected error value")
}
"#,
            "app.qwe",
        )
        .unwrap();
    assert_eq!(interp.tests.len(), 2);
    let first_err = interp.run_test_case(&interp.tests[0].clone()).unwrap_err();
    assert!(first_err.contains("item should exist"), "got: {}", first_err);
    assert!(!first_err.contains("field"), "subsequent error masked first assertion: {}", first_err);
    interp.run_test_case(&interp.tests[1].clone()).unwrap();
}

// FEEDBACK106 Q-1573: `test fn`s are excluded from production globals, `server_fns`, routes, MCP doors,
// client JS bundles, and `quillo.confirmed` requirements.
#[test]
fn q1573_excluded_from_production() {
    let dir = folder(
        "prod-exclude",
        &[(
            "main.qwe",
            r#"
fn add(a: int, b: int) = a + b
route GET / = str(add(2, 3))
test fn dev_only() {
    let _r = http.get("https://test-only.invalid/data")
    assert_eq(add(2, 3), 5)
}
"#,
        )],
    );
    let mut prod = Interp::new(&dir);
    prod.load_file(&dir.join("main.qwe")).unwrap();
    assert!(prod.tests.is_empty());
    assert!(prod.server_fns.is_empty());
    assert!(!quillo::value::scope_vars(&prod.globals).iter().any(|(k, _)| k.as_str() == "dev_only"));

    // Confirm scan ignores test-only hosts inside `test fn` in production files.
    let scan = quillo::confirm::scan(&dir.join("main.qwe"));
    let main_block = scan.files.get("main.qwe").unwrap();
    assert!(main_block.http.is_empty(), "test fn leaked into confirm scan: {:?}", main_block.http);

    // Also verify `describe::of_source` omits `test fn` from OpenAPI output.
    let doc = quillo::describe::of_source(&dir.join("main.qwe")).unwrap();
    assert!(!doc.to_string().contains("dev_only"), "describe leaked test fn: {}", doc);

    // Checker still counts and validates `test fn` with `SymbolKind::TestFn`.
    let analysis = check_file_opts(&dir.join("main.qwe"), HashMap::new(), Options::plain());
    assert_eq!(analysis.errors().count(), 0);
    assert_eq!(analysis.symbols.iter().filter(|s| s.kind == SymbolKind::TestFn).count(), 1);
    assert_eq!(analysis.tests.len(), 1);
}

// FEEDBACK106 Q-1571 & Q-1572 & Q-1574: `quillo test --help`, unknown options, standalone tests/,
// return/`?` error propagation, explicit `use "../main.qwe"`, and remote service blocking.
#[test]
fn q1571_cli_edges_standalone_and_remote_service_block() {
    let empty_dir = folder("empty-tests", &[("main.qwe", "fn ok() = 1\n")]);
    let help = quillo_cli(&empty_dir, &["test", "--help"]);
    assert!(help.status.success());
    assert!(out(&help).contains("quillo test"), "stdout: {}", out(&help));

    let bad_opt = quillo_cli(&empty_dir, &["test", "--bogus"]);
    assert_eq!(bad_opt.status.code(), Some(2));
    assert!(err(&bad_opt).contains("unknown option"), "stderr: {}", err(&bad_opt));

    let zero = quillo_cli(&empty_dir, &["test"]);
    assert!(zero.status.success());
    assert!(out(&zero).contains("0 tests found"), "stdout: {}", out(&zero));

    let miss_filter = quillo_cli(&empty_dir, &["test", "--filter", "nope"]);
    assert!(miss_filter.status.success());
    assert!(out(&miss_filter).contains("0 tests matched"), "stdout: {}", out(&miss_filter));

    // Standalone `tests/` without `main.qwe`, plus return/`?` error propagation and `assert_ne` message.
    let standalone = folder(
        "standalone",
        &[(
            "tests/unit_test.qwe",
            r#"
fn parse_pos(n: int) {
    if n <= 0 { return err("must be positive") }
    n
}
test fn returns_err_directly() = err("direct fail")
test fn propagates_via_question() {
    let _x = parse_pos(0)?
    assert(true)
}
test fn assert_ne_with_msg() {
    assert_ne(7, 7, "distinct")
}
test fn passes_unit() {
    assert_eq(parse_pos(5)?, 5)
}
"#,
        )],
    );
    let s_res = quillo_cli(&standalone, &["test"]);
    let s_out = out(&s_res);
    assert!(!s_res.status.success(), "stdout:\n{}", s_out);
    assert!(s_out.contains("1 passed; 3 failed"), "stdout:\n{}", s_out);
    assert!(s_out.contains("direct fail"), "stdout:\n{}", s_out);
    assert!(s_out.contains("must be positive"), "stdout:\n{}", s_out);
    assert!(s_out.contains("distinct: expected values to differ, both were 7"), "stdout:\n{}", s_out);

    // Local vs remote service calls inside `quillo test`.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    std::thread::spawn(move || {
        for _ in listener.incoming().flatten() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
        }
    });
    let svc_dir = folder(
        "services",
        &[
            ("billing.qwe", "server fn tax(n: int) = n * 2\n"),
            ("remote.qwe", "server fn charge(n: int) = n\n"),
            (
                "main.qwe",
                r#"
service billing = "billing.qwe"
service remote = "remote.qwe"

test fn local_service_works() {
    assert_eq(billing.tax(5), 10)
}
test fn remote_service_blocked() {
    let r = remote.charge(1)
    assert(is_err(r), "remote service call must fail in test mode")
}
"#,
            ),
            (
                "tests/explicit_use_test.qwe",
                r#"
use "../main.qwe"
test fn via_explicit_use() = assert_eq(billing.tax(3), 6)
"#,
            ),
        ],
    );
    let svc_res = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["test", "main.qwe"])
        .current_dir(&svc_dir)
        .env("HOME", &svc_dir)
        .env("QUILLO_SERVICE_REMOTE", format!("http://127.0.0.1:{}", port))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let svc_out = out(&svc_res);
    assert!(svc_res.status.success(), "stdout:\n{}\nstderr:\n{}", svc_out, err(&svc_res));
    assert_eq!(hits.load(Ordering::SeqCst), 0, "remote service hit network in test mode!");
    assert!(svc_out.contains("3 passed; 0 failed"), "stdout:\n{}", svc_out);
}

// FEEDBACK106 Q-1571 & Q-1573 & Q-1574: `quillo test` discovers `main.qwe`, `use`d modules, and
// `tests/*.qwe`, isolates in-memory SQLite per test without creating disk DBs, and runs `server fn`s.
#[test]
fn q1571_discovery_isolation_and_in_memory_sqlite() {
    let dir = folder(
        "suite",
        &[
            (
                "lib/math.qwe",
                r#"
public fn mul(a: int, b: int) = a * b
test fn smoke() = assert_eq(mul(3, 4), 12)
"#,
            ),
            (
                "main.qwe",
                r#"
use lib/math.qwe
db.open("app.db")
db.exec("create table if not exists notes (id integer primary key, body text)")

fn add(a: int, b: int) = a + b

server fn create_note(body: str) with db {
    db.exec("insert into notes (body) values (?)", [body])
}

server fn note_count() -> int with db = db.one("select count(*) as n from notes").n

route GET / = str(note_count())

test fn inline_adds() {
    assert_eq(add(2, 3), 5)
}
test fn "handles empty note list" () {
    assert_eq(note_count(), 0)
}
"#,
            ),
            (
                "tests/notes_test.qwe",
                r#"
test fn smoke() {
    create_note("alpha")
    assert_eq(note_count(), 1)
}
test fn second_test_sees_fresh_db() {
    assert_eq(note_count(), 0)
    create_note("beta")
    create_note("gamma")
    assert_eq(note_count(), 2)
}
"#,
            ),
        ],
    );

    // `quillo check main.qwe` succeeds and reports the tests.
    let chk = quillo_cli(&dir, &["check", "main.qwe"]);
    assert!(chk.status.success(), "stderr: {}", err(&chk));
    assert!(out(&chk).contains("3 tests"), "stdout: {}", out(&chk));

    // `quillo test` discovers tests across main.qwe, lib/math.qwe, and tests/notes_test.qwe (same `smoke` name allowed across distinct files).
    let res = quillo_cli(&dir, &["test"]);
    let stdout = out(&res);
    assert!(res.status.success(), "stdout:\n{}\nstderr:\n{}", stdout, err(&res));
    assert!(stdout.contains("5 passed; 0 failed"), "stdout:\n{}", stdout);
    assert!(!dir.join("app.db").exists(), "quillo test touched app.db on disk!");

    // `--filter` runs only matching tests.
    let filtered = quillo_cli(&dir, &["test", "--filter", "empty note"]);
    let f_out = out(&filtered);
    assert!(filtered.status.success(), "stdout:\n{}\nstderr:\n{}", f_out, err(&filtered));
    assert!(f_out.contains("1 passed; 0 failed"), "stdout:\n{}", f_out);

    // Running a single file under `tests/` also sees `main.qwe` cleanly.
    let single = quillo_cli(&dir, &["test", "tests/notes_test.qwe"]);
    assert!(single.status.success(), "stdout:\n{}\nstderr:\n{}", out(&single), err(&single));
    assert!(out(&single).contains("2 passed; 0 failed"), "stdout:\n{}", out(&single));
}

// FEEDBACK106 Q-1574: Network (`http.*`) and live DB URLs (`postgres://...`) and script-only `exit()`
// are blocked by default inside `quillo test`, and failing tests return exit code 1.
#[test]
fn q1574_blocks_network_live_db_and_exits_nonzero_on_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    std::thread::spawn(move || {
        for _ in listener.incoming().flatten() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
        }
    });

    let dir = folder(
        "sandbox",
        &[(
            "main.qwe",
            &format!(
                r#"
test fn no_net() {{
    let _r = http.get("http://127.0.0.1:{}/hit")
}}
test fn no_live_pg() {{
    let r = db.open("postgres://user:pass@127.0.0.1:5432/prod")
    assert(is_err(r), "postgres should fail in test mode")
}}
test fn no_script_exit() {{
    exit(0)
}}
test fn failing_eq() {{
    assert_eq(2 + 2, 5)
}}
"#,
                port
            ),
        )],
    );

    let res = quillo_cli(&dir, &["test", "main.qwe"]);
    let stdout = out(&res);
    assert!(!res.status.success(), "expected failure, got stdout:\n{}", stdout);
    assert_eq!(hits.load(Ordering::SeqCst), 0, "network request reached listener during test!");
    // `no_live_pg` receives an error value from db.open and passes `assert(is_err(r))`; the other 3 fail cleanly.
    assert!(stdout.contains("1 passed; 3 failed"), "stdout:\n{}", stdout);
    assert!(stdout.contains("expected 5, got 4"), "stdout:\n{}", stdout);
    assert!(stdout.contains("no network in `quillo test`"), "stdout:\n{}", stdout);

    // Duplicate `test fn` names inside the SAME file fail static checking cleanly.
    let dup = folder("dup", &[("main.qwe", "test fn a() {}\ntest fn a() {}")]);
    let dup_res = quillo_cli(&dup, &["test", "main.qwe"]);
    assert!(!dup_res.status.success());
    assert!(err(&dup_res).contains("defined twice"), "stderr: {}", err(&dup_res));

    // Also verify `check_test_file_opts` reports `Severity::Error` cleanly without duplicate preludes.
    let no_main = check_test_file_opts(None, &dup.join("main.qwe"), HashMap::new(), Options::plain());
    assert!(no_main.diagnostics.iter().any(|d| d.severity == Severity::Error && d.message.contains("defined twice")));
}
