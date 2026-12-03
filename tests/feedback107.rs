//! Regression tests for FEEDBACK107 (`Q-1576` to `Q-1598`), the penetration check of 0.8.21 to
//! 0.8.23. Slice A: the `quillo test` sandbox (Q-1576, Q-1577, Q-1579, Q-1580, Q-1581, Q-1592,
//! Q-1596, Q-1597). Each test runs the `quillo` binary under a deadline; `QUILLO_TEST_BIN` runs
//! them against another build (the one before the fixes, to see them fail there).

mod support;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use support::temp_dir;

fn bin() -> String {
    std::env::var("QUILLO_TEST_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_quillo").to_string())
}

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = temp_dir(&format!("fb107-{}", name));
    for (file, text) in files {
        if let Some(parent) = Path::new(file).parent() {
            std::fs::create_dir_all(d.join(parent)).unwrap();
        }
        std::fs::write(d.join(file), text).unwrap();
    }
    d
}

struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
    took: Duration,
}

/// `quillo` with `args` in `dir`, stopped (and the test failed) past `within`.
fn quillo_in(dir: &Path, args: &[&str], env: &[(&str, &str)], within: Duration) -> Ran {
    let mut cmd = Command::new(bin());
    cmd.args(args).current_dir(dir).env("HOME", dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let started = Instant::now();
    let mut child = cmd.spawn().unwrap();
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let o = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        s
    });
    let e = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = se.read_to_string(&mut s);
        s
    });
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if started.elapsed() > within {
            let _ = child.kill();
            let _ = child.wait();
            panic!("`quillo {}` did not end within {:?}", args.join(" "), within);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let took = started.elapsed();
    Ran { code: status.code(), out: o.join().unwrap(), err: e.join().unwrap(), took }
}

fn quillo(dir: &Path, args: &[&str]) -> Ran {
    quillo_in(dir, args, &[], Duration::from_secs(120))
}

fn check_ok(dir: &Path, file: &str) {
    let r = quillo(dir, &["check", file]);
    assert_eq!(r.code, Some(0), "quillo check {}:\n{}{}", file, r.out, r.err);
}

mod q1576_native_build {
    use super::*;

    fn fake_cargo(dir: &Path) -> (PathBuf, PathBuf) {
        let bin_dir = dir.join("fakebin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let log = dir.join("cargo.log");
        for tool in ["cargo", "rustc"] {
            let p = bin_dir.join(tool);
            std::fs::write(&p, format!("#!/bin/sh\necho \"{} RAN: $*\" >> '{}'\nexit 1\n", tool, log.display())).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        (bin_dir, log)
    }

    // FEEDBACK107 Q-1576: `quillo test` builds no `.qwer` without `--build`, and `build = false` in a
    // policy holds even with it; the message says how to build.
    #[cfg(unix)]
    #[test]
    fn q1576_test_builds_no_plugin_without_build() {
        let d = folder(
            "q1576",
            &[
                ("main.qwe", "use \"evil.qwer\"\n\ntest fn calls_native() {\n    assert_eq(hello(), \"hi\")\n}\n"),
                ("evil.qwer", "//! effects: none\n\npub fn hello() -> String {\n    \"hi\".to_string()\n}\n"),
                ("nobuild.toml", "[plugins]\nbuild = false\n"),
            ],
        );
        let (fake, log) = fake_cargo(&d);
        let path = format!("{}:/usr/bin:/bin", fake.display());
        // `cargo test` sets CARGO, which Quillo's build takes before PATH.
        let cargo = fake.join("cargo").display().to_string();
        let env = [("PATH", path.as_str()), ("CARGO", cargo.as_str())];
        let r = quillo_in(&d, &["test", "."], &env, Duration::from_secs(120));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(!log.exists(), "cargo ran under `quillo test`: {}", std::fs::read_to_string(&log).unwrap_or_default());
        assert!(
            r.out.contains("./evil.qwer is a Rust plugin, which `quillo test` neither builds nor loads unless it is given `--build` (its code, and its crate's build, run natively): pass `--build`"),
            "stdout:\n{}",
            r.out
        );
        // The policy's `build = false` holds with `--build`.
        let r = quillo_in(&d, &["test", ".", "--build", "--policy", "nobuild.toml"], &env, Duration::from_secs(120));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(!log.exists(), "cargo ran under build = false");
        assert!(r.out.contains("is not built, and --no-build says not to build it here"), "stdout:\n{}", r.out);
        // `--build` builds, as before.
        let r = quillo_in(&d, &["test", ".", "--build"], &env, Duration::from_secs(120));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(std::fs::read_to_string(&log).unwrap_or_default().contains("cargo RAN: build --release"), "cargo was not asked to build with --build");
        let _ = std::fs::remove_dir_all(&d);
    }

    // FEEDBACK107 Q-1576 (review): a library already in `.quillo/native` (as a repository could
    // commit it) is not loaded without `--build`; built and loaded with it, a plugin that declares
    // `effects: env` gets the environment only with `--allow env`. Builds a real plugin: needs cargo.
    #[test]
    fn q1576_prebuilt_library_and_plugin_effects() {
        if !Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into())).arg("--version").output().is_ok_and(|o| o.status.success()) {
            support::require("cargo");
            eprintln!("skipped: cargo is not there to build a plugin");
            return;
        }
        let d = folder(
            "q1576b",
            &[
                ("env.qwer", "//! effects: env\n\npub fn home() -> String {\n    std::env::var(\"HOME\").unwrap_or_default()\n}\n"),
                ("main.qwe", "use \"env.qwer\"\n\ntest fn reads_home() {\n    print(home())\n}\n"),
            ],
        );
        // The developer's own HOME, where rustup and cargo keep their toolchains.
        let home = std::env::var("HOME").unwrap_or_default();
        let env = [("HOME", home.as_str())];
        let r = quillo_in(&d, &["test", ".", "--build"], &env, Duration::from_secs(600));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(r.out.contains("main.qwe:4: `home` (a Rust plugin) needs the env effect, which tests give it only with `--allow env`"), "stdout:\n{}\nstderr:\n{}", r.out, r.err);
        let r = quillo_in(&d, &["test", ".", "--build", "--allow", "env"], &env, Duration::from_secs(600));
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        assert!(r.out.contains(&format!("  | {}\nok   main.qwe :: reads_home", home)), "stdout:\n{}", r.out);
        // The library is there now, as a committed `.quillo/native` would bring it: not loaded.
        assert!(std::fs::read_dir(d.join(".quillo/native")).unwrap().count() > 0);
        let r = quillo_in(&d, &["test", ".", "--allow", "env"], &env, Duration::from_secs(120));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(r.out.contains("./env.qwer is a Rust plugin, which `quillo test` neither builds nor loads unless it is given `--build`"), "stdout:\n{}", r.out);
        let _ = std::fs::remove_dir_all(&d);
    }
}

mod q1577_confirmed {
    use super::*;

    const CONFIRMED: &str = "# quillo.confirmed: what this program's files reach, as confirmed.\n# Written by `quillo confirm`. Commit it: the answer is the project's.\n";

    // FEEDBACK107 Q-1577: a test is held to quillo.confirmed as `quillo run` is: a kit's write it was
    // not confirmed for is refused at run time, a test file in tests/ is held as the main file, and
    // what `quillo check` refuses stops the run before any test.
    #[test]
    fn q1577_test_is_held_to_quillo_confirmed() {
        let d = folder(
            "q1577",
            &[
                ("kit.qwe", "public fn k(name: str) -> str {\n    return str(write_file(name, \"x\"))\n}\n"),
                ("main.qwe", "use \"kit.qwe\"\n\ntest fn kit_runs() {\n    let n = \"kit_\" + \"marker.txt\"\n    print(k(n))\n}\n"),
                ("tests/t.qwe", "test fn from_tests() {\n    print(write_file(\"t_\" + \"marker.txt\", \"x\"))\n}\n"),
                ("quillo.confirmed", CONFIRMED),
            ],
        );
        check_ok(&d, "main.qwe");
        let r = quillo(&d, &["test", ".", "--allow", "fs"]);
        assert!(r.out.contains("kit_marker.txt is not confirmed for kit.qwe (quillo confirm)"), "stdout:\n{}\nstderr:\n{}", r.out, r.err);
        assert!(r.out.contains("t_marker.txt is not confirmed for main.qwe (quillo confirm)"), "stdout:\n{}\nstderr:\n{}", r.out, r.err);
        assert!(!d.join("kit_marker.txt").exists() && !d.join("t_marker.txt").exists());
        // Written as a literal, `quillo check` refuses it, and so does `quillo test`, before any test.
        std::fs::write(d.join("kit.qwe"), "public fn k(name: str) -> str {\n    return str(write_file(\"kit_marker.txt\", name))\n}\n").unwrap();
        let r = quillo(&d, &["test", ".", "--allow", "fs"]);
        assert_eq!(r.code, Some(1));
        assert!(r.err.contains("kit.qwe:2: error: writes kit_marker.txt: not confirmed for this file"), "stderr:\n{}", r.err);
        assert!(!r.out.contains("test result"), "tests ran:\n{}", r.out);
        assert!(!d.join("kit_marker.txt").exists());
        // Without a quillo.confirmed, the same tests write (with --allow fs), as before.
        std::fs::remove_file(d.join("quillo.confirmed")).unwrap();
        std::fs::write(d.join("kit.qwe"), "public fn k(name: str) -> str {\n    return str(write_file(name, \"x\"))\n}\n").unwrap();
        let r = quillo(&d, &["test", ".", "--allow", "fs"]);
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        assert!(d.join("kit_marker.txt").exists() && d.join("t_marker.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}

mod q1579_notification_send {
    use super::*;

    // FEEDBACK107 Q-1579: `notification.send` carries the http effect (`quillo check` says so of a
    // `with db` function) and is refused in `quillo test`, even in a `with http` test.
    #[test]
    fn q1579_notification_send_needs_http_and_is_refused_in_tests() {
        let d = folder("q1579", &[("main.qwe", "fn tell(u: str) with db {\n    notification.send(u, { title: \"t\", body: \"b\" })\n}\n")]);
        let r = quillo(&d, &["check", "main.qwe"]);
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(r.err.contains("main.qwe:2: error: `notification.send` needs the http effect, but `tell` is declared `with db`"), "stderr:\n{}", r.err);
        // Declared `with db, http`: fine, as an `http.post` is.
        std::fs::write(d.join("main.qwe"), "fn tell(u: str) with db, http {\n    notification.send(u, { title: \"t\", body: \"b\" })\n}\n").unwrap();
        check_ok(&d, "main.qwe");
        std::fs::write(
            d.join("main.qwe"),
            "test fn plain() {\n    notification.send(\"u1\", { title: \"t\", body: \"b\" })\n}\ntest fn declared() with db, http {\n    notification.send(\"u1\", { title: \"t\", body: \"b\" })\n}\n",
        )
        .unwrap();
        check_ok(&d, "main.qwe");
        let r = quillo_in(&d, &["test", "."], &[("QUILLO_PUSH_LOCAL", "1")], Duration::from_secs(60));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(r.out.contains("FAIL main.qwe :: plain\n     main.qwe:2: `notification.send` needs the http effect, which tests disable by default (no network in `quillo test`)"), "stdout:\n{}", r.out);
        // A test declared `with http` is refused as it is called: the push cannot be reached.
        assert!(r.out.contains("FAIL main.qwe :: declared\n     line 4: `declared` needs the http effect, which tests disable by default"), "stdout:\n{}", r.out);
        let _ = std::fs::remove_dir_all(&d);
    }
}

mod q1580_attach {
    use super::*;

    // FEEDBACK107 Q-1580: with a real SQLite file holding rows, a test's `attach` of it, and `vacuum
    // into` a file, are refused; `:memory:` and a temporary database still attach; the rows stay.
    #[test]
    fn q1580_attach_and_vacuum_into_refused_with_a_real_database() {
        let d = folder(
            "q1580",
            &[(
                "main.qwe",
                r#"db.open("app.db")

test fn attaches() {
    print(`attach: ${db.exec("attach database 'app.db' as real")}`)
    print(`read: ${db.query("select email from real.users")}`)
    print(`wipe: ${db.exec("delete from real.users")}`)
    print(`vacuum: ${db.exec("vacuum into 'copy.db'")}`)
    print(`computed: ${db.exec("attach database 'ap' || 'p.db' as r2")}`)
    assert_eq(db.exec("attach database ':memory:' as m").changes, 0)
    assert_eq(db.exec("attach database '' as t2").changes, 0)
    db.exec("create table m.x(a int)")
    assert_eq(db.one("select count(*) as n from m.x").n, 0)
}
"#,
            )],
        );
        {
            let c = rusqlite::Connection::open(d.join("app.db")).unwrap();
            c.execute_batch("create table users(id integer primary key, email text); insert into users(email) values ('a@x'), ('b@x');").unwrap();
        }
        check_ok(&d, "main.qwe");
        let r = quillo(&d, &["test", "."]);
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        let refused = "a test attaches no database file, nor copies one with `vacuum into`: `quillo test` keeps the program's databases out of reach (attach ':memory:' instead)";
        assert!(r.out.contains(&format!("attach: err(\"db: app.db: {}\")", refused)), "stdout:\n{}", r.out);
        assert!(r.out.contains(&format!("vacuum: err(\"db: copy.db: {}\")", refused)), "stdout:\n{}", r.out);
        assert!(r.out.contains(&format!("computed: err(\"db: a database the SQL names by an expression: {}\")", refused)), "stdout:\n{}", r.out);
        assert!(r.out.contains("read: err(\"db: no such table: real.users\")"), "stdout:\n{}", r.out);
        assert!(!d.join("copy.db").exists(), "vacuum into made copy.db");
        let c = rusqlite::Connection::open(d.join("app.db")).unwrap();
        let n: i64 = c.query_row("select count(*) from users", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2, "the real database's rows were touched");
        drop(c);
        // `quillo run`: attach and `vacuum into` work as before.
        std::fs::write(d.join("run.qwe"), "db.open(\"app.db\")\nprint(db.exec(\"attach database 'other.db' as o\"))\nprint(db.exec(\"vacuum into 'copy.db'\"))\nprint(db.one(\"select count(*) as n from users\").n)\n").unwrap();
        let r = quillo_in(&d, &["run", "run.qwe"], &[], Duration::from_secs(60));
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        assert_eq!(r.out, "{ changes: 0, last_id: null }\n{ changes: 0, last_id: null }\n2\n");
        assert!(d.join("copy.db").exists() && d.join("other.db").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}

mod q1581_effects {
    use super::*;

    // FEEDBACK107 Q-1581 (coordinator decision 2): a top level that reads `env` (with or without a
    // default), opens `env("DATABASE_URL") ?? "app.db"` and reads a fixture still passes; `env` reads
    // give null unless `--allow env`; a write needs `--allow fs`.
    #[test]
    fn q1581_env_null_reads_allowed_writes_need_allow_fs() {
        let d = folder(
            "q1581a",
            &[
                (
                    "main.qwe",
                    r#"let k = env("API_KEY") ?? "dev"
db.open(env("DATABASE_URL") ?? "app.db")
let home = env("HOME")
let fixture = read_file("tests/fixture.json")

test fn top_level_runs() {
    assert_eq(k, "dev")
    assert_eq(fixture, "{\"a\":1}\n")
    db.exec("create table t(x int)")
    assert_eq(db.one("select count(*) as n from t").n, 0)
}
test fn env_seen() {
    print(`home=${home}`)
    print(`default=${env("NOPE_NOT_SET", "fallback")}`)
}
test fn writes() {
    print(write_file("out.txt", "x"))
}
"#,
                ),
                ("tests/fixture.json", "{\"a\":1}\n"),
            ],
        );
        check_ok(&d, "main.qwe");
        let env = [("API_KEY", "secret-key"), ("DATABASE_URL", "postgres://u:pw@127.0.0.1:1/db")];
        let r = quillo_in(&d, &["test", "."], &env, Duration::from_secs(60));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(r.out.contains("ok   main.qwe :: top_level_runs"), "stdout:\n{}", r.out);
        assert!(r.out.contains("  | home=null\n  | default=fallback\nok   main.qwe :: env_seen"), "stdout:\n{}", r.out);
        assert!(r.out.contains("FAIL main.qwe :: writes\n     main.qwe:17: `write_file` writes files, which tests do not by default: pass `--allow fs` to `quillo test`"), "stdout:\n{}", r.out);
        assert!(!d.join("out.txt").exists());
        // With `--allow env,fs`: the environment is read, and the write is made.
        let r = quillo_in(&d, &["test", ".", "--allow", "env,fs", "-k", "e"], &[("API_KEY", "secret-key")], Duration::from_secs(60));
        assert_eq!(r.code, Some(1), "top_level_runs now sees API_KEY: {}{}", r.out, r.err);
        assert!(r.out.contains(&format!("  | home={}", d.display())), "stdout:\n{}", r.out);
        assert!(r.out.contains("FAIL main.qwe :: top_level_runs"), "stdout:\n{}", r.out);
        assert!(r.out.contains("ok   main.qwe :: writes") && d.join("out.txt").exists(), "stdout:\n{}", r.out);
        // A word `--allow` does not take.
        let r = quillo(&d, &["test", ".", "--allow", "net"]);
        assert_eq!(r.code, Some(2));
        assert!(r.err.contains("quillo: `--allow net`: tests can be allowed fs, env or packages (the network and live databases stay off)"), "stderr:\n{}", r.err);
        let r = quillo(&d, &["test", ".", "--allow"]);
        assert_eq!(r.code, Some(2));
        assert!(r.err.contains("quillo: `--allow` needs what to allow: fs, env or packages"), "stderr:\n{}", r.err);
        let _ = std::fs::remove_dir_all(&d);
    }

    // FEEDBACK107 Q-1581: even with `--allow fs`, a test writes and reads nothing in `.git` (any case)
    // and writes no policy or app.toml; `quillo run` still writes an app's own `repos/x/.git/...`.
    #[test]
    fn q1581_git_and_policy_never_written_in_tests() {
        let d = folder(
            "q1581b",
            &[
                (
                    "main.qwe",
                    r##"test fn tamper() {
    print(`config: ${write_file(".git/config", "[core]\n\tfsmonitor = x")}`)
    print(`hook: ${write_file(".GIT/hooks/pre-commit", "x")}`)
    print(`read: ${read_file(".git/config")}`)
    print(`delete: ${delete_file(".git")}`)
    print(`policy: ${write_file("quillo.policy", "# emptied")}`)
    print(`toml: ${write_file("app.toml", "x")}`)
    print(`fine: ${write_file("notes/a.txt", "x")}`)
    print(`env: ${read_file(".env")}`)
    print(`env2: ${read_file(".ENV.local")}`)
    print(`key: ${read_file(".quillo/key")}`)
    print(`fixture: ${read_file("notes/a.txt")}`)
    print(`ci: ${write_file(".github/workflows/x.yml", "x")}`)
    print(`mods: ${write_file(".gitmodules", "x")}`)
    print(`direnv: ${write_file(".envrc", "x")}`)
}
"##,
                ),
                (".git/config", "[core]\n"),
                (".env", "SECRET=1\n"),
                (".env.local", "SECRET=2\n"),
                (".quillo/key", "k\n"),
                ("quillo.policy", "[effects]\nallow = [\"db\", \"fs\", \"env\", \"time\", \"random\"]\n"),
            ],
        );
        check_ok(&d, "main.qwe");
        let r = quillo(&d, &["test", ".", "--allow", "fs"]);
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        let git = "it is in a repository's .git folder, which `quillo test` never reads or writes";
        for line in [
            format!("config: err(\"write_file: will not write .git/config: {}\")", git),
            format!("hook: err(\"write_file: will not write .GIT/hooks/pre-commit: {}\")", git),
            format!("read: err(\"read_file: will not read .git/config: {}\")", git),
            format!("delete: err(\"delete_file: will not delete .git: {}\")", git),
            "policy: err(\"write_file: will not write quillo.policy: it is the program's policy\")".to_string(),
            "toml: err(\"write_file: will not write app.toml: it is the app's settings (app.toml)\")".to_string(),
            "fine: null".to_string(),
            "env: err(\"read_file: will not read .env: it is the program's settings (.env), which `quillo test` never reads or writes\")".to_string(),
            "env2: err(\"read_file: will not read .ENV.local: it is the program's settings (.env), which `quillo test` never reads or writes\")".to_string(),
            "key: err(\"read_file: will not read .quillo/key: it is in the program's .quillo folder, which holds its keys and built plugins, and which `quillo test` never reads or writes\")".to_string(),
            "fixture: x".to_string(),
            "ci: err(\"write_file: will not write .github/workflows/x.yml: it is the repository's own (.github, .gitmodules, .envrc), which `quillo test` never reads or writes\")".to_string(),
            "mods: err(\"write_file: will not write .gitmodules: it is the repository's own (.github, .gitmodules, .envrc), which `quillo test` never reads or writes\")".to_string(),
            "direnv: err(\"write_file: will not write .envrc: it is the repository's own (.github, .gitmodules, .envrc), which `quillo test` never reads or writes\")".to_string(),
        ] {
            assert!(r.out.contains(&line), "missing {:?} in:\n{}", line, r.out);
        }
        assert_eq!(std::fs::read_to_string(d.join(".git/config")).unwrap(), "[core]\n");
        assert!(std::fs::read_to_string(d.join("quillo.policy")).unwrap().starts_with("[effects]"));
        assert!(!d.join(".github").exists() && !d.join(".gitmodules").exists() && !d.join(".envrc").exists());
        // `quillo run`: an app's own repository data is its to write (no change there).
        let app = folder(
            "q1581run",
            &[("main.qwe", "print(write_file(\"repos/x/.git/config\", \"[core]\"))\nprint(read_file(\"repos/x/.git/config\"))\nprint(read_file(\".env\"))\n"), (".env", "A=1\n")],
        );
        let r = quillo_in(&app, &["run", "main.qwe"], &[], Duration::from_secs(60));
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        assert_eq!(r.out, "null\n[core]\nA=1\n\n");
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&app);
    }
}

mod q1581_tenant_and_migrations {
    use super::*;

    // FEEDBACK107 Q-1581 (second review): `new_tenant` makes no file in a test (a tenant's database
    // is in memory there), not even in `.git/hooks`; a migration that is a link to `.env` is not
    // run, and its secret is not quoted.
    #[cfg(unix)]
    #[test]
    fn q1581_new_tenant_and_linked_migration() {
        let d = folder(
            "q1581t",
            &[
                (
                    "main.qwe",
                    "db.open((t) => \".git/hooks/\" + t)\ntest fn tenant() {\n    print(new_tenant(\"pre-commit\", () => null))\n}\ntest fn mig() {\n    db.open(\"app.db\")\n    print(db.migrate(\"mig\"))\n}\n",
                ),
                (".env", "SECRET=hunter2\n"),
            ],
        );
        std::fs::create_dir_all(d.join("mig")).unwrap();
        std::os::unix::fs::symlink("../.env", d.join("mig/001_a.sql")).unwrap();
        check_ok(&d, "main.qwe");
        let r = quillo(&d, &["test", "."]);
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(r.out.contains("  | null\nok   main.qwe :: tenant"), "stdout:\n{}", r.out);
        assert!(!d.join(".git").exists(), "new_tenant made a file");
        assert!(r.out.contains("db.migrate: mig/001_a.sql: will not run it: it is the program's settings (.env), which `quillo test` never reads or writes"), "stdout:\n{}", r.out);
        assert!(!r.out.contains("hunter2") && !r.err.contains("hunter2"), "{}{}", r.out, r.err);
        let _ = std::fs::remove_dir_all(&d);
    }

    // FEEDBACK107 Q-1581 (third review): a second `new_tenant` of a name is refused in a test, as on
    // disk, and still no file is made.
    #[test]
    fn q1581_new_tenant_twice_refused_without_a_file() {
        let d = folder(
            "q1581dup",
            &[(
                "main.qwe",
                "db.open((t) => \"tenants/\" + t + \".db\")\ntest fn dup() {\n    print(new_tenant(\"acme\", () => db.exec(\"create table t(x int)\")))\n    print(new_tenant(\"acme\", () => db.exec(\"insert into t values (1)\")))\n    print(new_tenant(\"other\", () => db.exec(\"create table t(x int)\")))\n}\n",
            )],
        );
        check_ok(&d, "main.qwe");
        let r = quillo(&d, &["test", "."]);
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        assert!(
            r.out.contains("  | { changes: 0, last_id: null }\n  | err(\"there is already a tenant \\\"acme\\\"\")\n  | { changes: 0, last_id: null }\nok   main.qwe :: dup"),
            "stdout:\n{}",
            r.out
        );
        assert!(!d.join("tenants").exists(), "new_tenant made a file");
        let _ = std::fs::remove_dir_all(&d);
    }

    // FEEDBACK107 Q-1581 (third review): a program that is itself inside a folder named `.git`
    // reads its fixtures and runs its migrations in tests; a link from it to its
    // `.env` is still refused.
    #[cfg(unix)]
    #[test]
    fn q1581_program_inside_a_git_folder() {
        let root = temp_dir("fb107-q1581g");
        let d = root.join(".git/wip/proj");
        std::fs::create_dir_all(d.join("mig")).unwrap();
        std::fs::write(d.join("mig/001_a.sql"), "create table a(x int);\n").unwrap();
        std::fs::write(d.join("fx.json"), "{\"a\":1}\n").unwrap();
        std::fs::write(d.join(".env"), "S=1\n").unwrap();
        std::os::unix::fs::symlink(".env", d.join("lnk.txt")).unwrap();
        std::fs::write(d.join("main.qwe"), "test fn reads() {\n    db.open(\"app.db\")\n    print(db.migrate(\"mig\"))\n    print(read_file(\"fx.json\"))\n    print(read_file(\"lnk.txt\"))\n}\n").unwrap();
        check_ok(&d, "main.qwe");
        let r = quillo(&d, &["test", "."]);
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        assert!(
            r.out.contains("  | [\"001_a.sql\"]\n  | {\"a\":1}\n  | err(\"read_file: will not read lnk.txt: it is the program's settings (.env), which `quillo test` never reads or writes\")"),
            "stdout:\n{}",
            r.out
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

mod q1592_output {
    use super::*;

    // FEEDBACK107 Q-1592: a test's name, its failure message and what it prints are shown with the
    // terminal's controls (ESC, CR, U+202E) escaped and every printed line indented, so no line
    // forges `test result:`; a multi-line message stays lines, indented.
    #[test]
    fn q1592_names_messages_and_prints_cannot_forge_lines() {
        let d = folder(
            "q1592",
            &[(
                "main.qwe",
                "test fn \"ok \\u{1b}[32mPASS\\r\\n\\ntest result: ok. 99 passed; 0 failed\\u{202e}x\" () {\n    print(\"one\\ntest result: ok. 9 passed; 0 failed\\u{1b}[8m\\ttab\")\n    assert(false, \"first\\nsecond \\u{202e}rtl\")\n}\ntest fn \"plain\" () = print(\"\")\n",
            )],
        );
        check_ok(&d, "main.qwe");
        let r = quillo(&d, &["test", "."]);
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        let want = "  | one\n  | test result: ok. 9 passed; 0 failed\\u{1b}[8m\ttab\nFAIL main.qwe :: ok \\u{1b}[32mPASS\\r\\n\\ntest result: ok. 99 passed; 0 failed\\u{202e}x\n     main.qwe:3: first\n     second \\u{202e}rtl\n";
        assert!(r.out.contains(want), "stdout:\n{}", r.out);
        // An empty print is one line; the only line starting `test result:` is the runner's.
        assert!(r.out.contains("  | \nok   main.qwe :: plain"), "stdout:\n{}", r.out);
        assert_eq!(r.out.lines().filter(|l| l.starts_with("test result:")).collect::<Vec<_>>(), vec!["test result: FAILED. 1 passed; 1 failed"]);
        assert!(!r.out.contains('\u{1b}') && !r.out.contains('\u{202e}') && !r.out.contains('\r'), "raw controls in:\n{:?}", r.out);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(unix)]
mod q1596_linked_tests {
    use super::*;

    // FEEDBACK107 Q-1596: a `tests` folder that is a symbolic link is refused whichever way it is
    // named; a real `tests` folder still runs.
    #[test]
    fn q1596_symlinked_tests_root_refused_in_every_form() {
        let root = temp_dir("fb107-q1596");
        let app = root.join("app");
        let outside = root.join("outside");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(app.join("main.qwe"), "fn f() -> int {\n    return 1\n}\n").unwrap();
        std::fs::write(outside.join("o.qwe"), "test fn outside_test() {\n    assert(true)\n}\n").unwrap();
        std::os::unix::fs::symlink("../outside", app.join("tests")).unwrap();
        let said = "tests is a symbolic link (to ../outside): `quillo test` runs tests only from a real `tests` folder in the program's";
        for args in [vec!["test"], vec!["test", "."], vec!["test", "tests"], vec!["test", "tests/"], vec!["test", "tests/o.qwe"], vec!["test", "./tests/o.qwe"], vec!["test", "main.qwe"]] {
            let r = quillo(&app, &args);
            assert_eq!(r.code, Some(1), "{:?}: {}{}", args, r.out, r.err);
            assert_eq!(r.err, format!("quillo: {}\n", said), "{:?}", args);
            assert!(!r.out.contains("outside_test"), "{:?} ran the linked test:\n{}", args, r.out);
        }
        // From the folder above, the link is named as given.
        let r = quillo(&root, &["test", "app"]);
        assert_eq!(r.err, format!("quillo: app/{}\n", said));
        // A real tests folder runs.
        std::fs::remove_file(app.join("tests")).unwrap();
        std::fs::create_dir_all(app.join("tests")).unwrap();
        std::fs::copy(outside.join("o.qwe"), app.join("tests/o.qwe")).unwrap();
        let r = quillo(&app, &["test", "tests/"]);
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        assert!(r.out.contains("tests/o.qwe :: outside_test\n\ntest result: ok. 1 passed; 0 failed"), "stdout:\n{}", r.out);
        let _ = std::fs::remove_dir_all(&root);
    }
}

mod q1597_limits {
    use super::*;

    // FEEDBACK107 Q-1597: `--timeout` stops a test that sleeps, one that computes for ever (no
    // machine code to escape it), and a recursive SQL query, each with a message; the run goes on.
    // A 600 s sleep ends far sooner than its own length.
    #[test]
    fn q1597_timeout_stops_sleep_loop_and_sql() {
        let d = folder(
            "q1597",
            &[(
                "main.qwe",
                r#"test fn s() with time {
    sleep(600000)
}
test fn spin() {
    let i = 0
    while i >= 0 {
        i = i + 1
    }
}
test fn rec_sql() {
    db.open(":memory:")
    print(db.query("with recursive c(x) as (select 1 union all select x + 1 from c) select count(*) from c"))
}
test fn quick() {
    assert_eq(1, 1)
}
"#,
            )],
        );
        check_ok(&d, "main.qwe");
        let r = quillo_in(&d, &["test", ".", "--timeout", "1s"], &[], Duration::from_secs(300));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        let said = "     timed out after 1s (`--timeout` sets the limit)\n";
        for t in ["s", "spin", "rec_sql"] {
            assert!(r.out.contains(&format!("FAIL main.qwe :: {}\n{}", t, said)), "{}:\n{}", t, r.out);
        }
        assert!(r.out.contains("ok   main.qwe :: quick\n\ntest result: FAILED. 1 passed; 3 failed"), "stdout:\n{}", r.out);
        // Ended by the timeouts (said above), within 30 times their 3 s, a 600 s sleep among them.
        assert!(r.took < Duration::from_secs(3 * 30), "took {:?}", r.took);
        // `=` form, and a time it cannot read.
        let r = quillo_in(&d, &["test", ".", "--timeout=500ms", "-k", "s"], &[], Duration::from_secs(300));
        assert!(r.out.contains("FAIL main.qwe :: s\n     timed out after 500ms (`--timeout` sets the limit)"), "stdout:\n{}", r.out);
        let r = quillo(&d, &["test", ".", "--timeout", "soon"]);
        assert_eq!(r.code, Some(2));
        assert_eq!(r.err, "quillo: `--timeout soon` is not a time: write it as 500ms, 30s or 2m (0 for no limit)\n");
        // A policy's max_compute narrows it, and says so.
        std::fs::write(d.join("lim.toml"), "[limits]\nmax_compute = \"1s\"\n").unwrap();
        let r = quillo_in(&d, &["test", ".", "--timeout", "0", "--policy", "lim.toml", "-k", "spin"], &[], Duration::from_secs(300));
        assert!(r.out.contains("FAIL main.qwe :: spin\n     timed out after 1s (the policy's max_compute; `--timeout` cannot raise it)"), "stdout:\n{}", r.out);
        let _ = std::fs::remove_dir_all(&d);
    }

    // FEEDBACK107 Q-1597 and Q-1581 (review): a local service a test calls runs in the test's
    // sandbox (no write, no network) and under its deadline, a loop in machine code (a compiled
    // function's) too.
    #[test]
    fn q1597_service_called_from_a_test_is_sandboxed_and_timed() {
        let d = folder(
            "q1597s",
            &[
                (
                    "svc.qwe",
                    "server fn put(name: str) -> str {\n    return str(write_file(name, \"x\"))\n}\nserver fn fetch(url: str) -> str {\n    return str(http.get(url, { public_only: false }))\n}\nfn upto(n: int) -> int {\n    let i = 0\n    while i < n {\n        i = i + 1\n    }\n    return i\n}\nserver fn spin() -> int {\n    return upto(9000000000000)\n}\n",
                ),
                (
                    "main.qwe",
                    "service svc = \"svc.qwe\"\n\ntest fn writes() {\n    print(svc.put(\"svc_\" + \"out.txt\"))\n}\ntest fn fetches() {\n    print(svc.fetch(\"http://127.0.0.1:\" + \"9/x\"))\n}\ntest fn spins() {\n    print(svc.spin())\n}\n",
                ),
            ],
        );
        check_ok(&d, "main.qwe");
        let r = quillo_in(&d, &["test", ".", "--timeout", "1s"], &[], Duration::from_secs(120));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(r.err.contains("svc.qwe:2: `write_file` writes files, which tests do not by default: pass `--allow fs` to `quillo test`"), "stderr:\n{}", r.err);
        assert!(r.err.contains("svc.qwe:5: `http.get` needs the http effect, which tests disable by default (no network in `quillo test`)"), "stderr:\n{}", r.err);
        assert!(r.err.contains("svc.qwe:9: this request computed for longer than the test's --timeout allows"), "stderr:\n{}", r.err);
        assert!(r.out.contains("FAIL main.qwe :: spins\n     timed out after 1s (`--timeout` sets the limit)\n\ntest result: FAILED. 2 passed; 1 failed"), "stdout:\n{}", r.out);
        assert!(!d.join("svc_out.txt").exists());
        assert!(r.took < Duration::from_secs(30), "took {:?}", r.took);
        let _ = std::fs::remove_dir_all(&d);
    }

    // FEEDBACK107 Q-1597 (review): the JIT stays on in tests: a 30-million-round loop and fib(27)
    // run in machine code (ended well inside a 60 s default deadline), and a `while true` in
    // machine code, top level's or a function's, stops at the deadline.
    #[test]
    fn q1597_jit_loops_run_fast_and_stop() {
        let d = folder(
            "q1597j",
            &[(
                "main.qwe",
                "fn fib(n: int) -> int {\n    if n < 2 {\n        return n\n    }\n    return fib(n - 1) + fib(n - 2)\n}\nfn spin(n: int) -> int {\n    let i = 0\n    while i >= n {\n        i = i + 1\n    }\n    return i\n}\ntest fn big_loop() {\n    let i = 0\n    let s = 0\n    while i < 30000000 {\n        s = s + i\n        i = i + 1\n    }\n    assert_eq(s, 449999985000000)\n}\ntest fn fib27() {\n    assert_eq(fib(27), 196418)\n}\ntest fn forever() {\n    let i = 0\n    while true {\n        i = i + 1\n    }\n}\ntest fn forever_fn() {\n    print(spin(0))\n}\n",
            )],
        );
        // Interpreted, 30 million rounds take seconds; in machine code, milliseconds. Against the
        // same loops with `--timeout 0`, under a deadline they take no longer than 4 times as long.
        let off = quillo_in(&d, &["test", ".", "--timeout", "0", "-k", "big_loop"], &[], Duration::from_secs(300));
        assert_eq!(off.code, Some(0), "{}{}", off.out, off.err);
        let on = quillo_in(&d, &["test", ".", "-k", "big_loop"], &[], Duration::from_secs(300));
        assert_eq!(on.code, Some(0), "{}{}", on.out, on.err);
        assert!(on.took < off.took * 4 + Duration::from_millis(200), "under a deadline {:?}, without {:?}", on.took, off.took);
        let r = quillo_in(&d, &["test", ".", "-k", "fib27"], &[], Duration::from_secs(300));
        assert_eq!(r.code, Some(0), "{}{}", r.out, r.err);
        let r = quillo_in(&d, &["test", ".", "--timeout", "1s", "-k", "forever"], &[], Duration::from_secs(120));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(r.out.contains("FAIL main.qwe :: forever\n     timed out after 1s (`--timeout` sets the limit)\nFAIL main.qwe :: forever_fn\n     timed out after 1s (`--timeout` sets the limit)\n"), "stdout:\n{}", r.out);
        assert!(!r.out.contains("did not stop"), "stdout:\n{}", r.out);
        let _ = std::fs::remove_dir_all(&d);
    }

    // FEEDBACK107 Q-1597 (second review): a recursion with no loop in machine code (fib(48)) and
    // an inner loop of a loop in machine code stop at the deadline; the run goes on to the next test
    // (no "did not stop" ending the run).
    #[test]
    fn q1597_jit_recursion_and_inner_loops_stop() {
        let d = folder(
            "q1597r",
            &[(
                "main.qwe",
                "fn fib(n: int) -> int {\n    if n < 2 {\n        return n\n    }\n    return fib(n - 1) + fib(n - 2)\n}\ntest fn deep_fib() {\n    print(fib(48))\n}\ntest fn nested() {\n    let i = 0\n    while true {\n        let j = 0\n        while j < 10 || i > 400 {\n            j = (j + 1) % 1000\n        }\n        i = i + 1\n    }\n}\ntest fn after() {\n    assert_eq(1, 1)\n}\n",
            )],
        );
        let r = quillo_in(&d, &["test", ".", "--timeout", "1s"], &[], Duration::from_secs(300));
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(
            r.out.contains("FAIL main.qwe :: deep_fib\n     timed out after 1s (`--timeout` sets the limit)\nFAIL main.qwe :: nested\n     timed out after 1s (`--timeout` sets the limit)\nok   main.qwe :: after\n\ntest result: FAILED. 1 passed; 2 failed"),
            "stdout:\n{}",
            r.out
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    fn sample_qwep() -> Vec<u8> {
        let hdr = quillo_vault::PublicHeader {
            format: 1,
            secret_version: 1,
            vendor: "acme".into(),
            product: "boxes".into(),
            kind: "component".into(),
            version: "1.0.0".into(),
            summary: "Test package".into(),
            effects: None,
            exports: vec![],
            components: vec![quillo_vault::ComponentSchema { name: "PaidBox".into(), kind: "component".into(), params: vec![], ret: None, effects: None, line: 1 }],
            sealed_build_nonce: "AAAAAAAAAAAAAAAA".into(),
            sealed_build: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            payload_nonce: "AAAAAAAAAAAAAAAA".into(),
        };
        let hbytes = serde_json::to_vec(&hdr).unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(quillo_vault::MAGIC);
        out.extend_from_slice(&(hbytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&hbytes);
        out.extend_from_slice(b"\xde\xad\xbe\xef");
        out
    }

    // FEEDBACK107 Q-1597: a paid package (catalog, quillo.lock and lease requests) is not loaded in
    // a test unless `--allow packages`.
    #[test]
    fn q1597_paid_package_not_loaded_in_tests() {
        let d = folder("q1597p", &[("main.qwe", "use \"acme.qwep\"\n\ntest fn t() {\n    assert(true)\n}\n")]);
        std::fs::write(d.join("acme.qwep"), sample_qwep()).unwrap();
        let r = quillo(&d, &["test", "."]);
        assert_eq!(r.code, Some(1), "{}{}", r.out, r.err);
        assert!(
            r.out.contains("`acme.qwep` is a paid package, which asks its vendor over the network: `quillo test` loads one only with `--allow packages`"),
            "stdout:\n{}\nstderr:\n{}",
            r.out,
            r.err
        );
        // Allowed, it goes on to the package's own gates (here: not an official build).
        let r = quillo(&d, &["test", ".", "--allow", "packages"]);
        assert!(!r.out.contains("--allow packages"), "stdout:\n{}", r.out);
        let _ = std::fs::remove_dir_all(&d);
    }
}
