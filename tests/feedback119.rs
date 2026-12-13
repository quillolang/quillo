//! FEEDBACK119.md: what holds a plugin to the policy. Q-1914: under `--secure`, a Rust file whose
//! text does what its `//! effects:` line leaves out is an error where the policy allows that
//! effect to nothing (the user's decision 4 of 2026-12-13). Q-1910: `quillo confirm` says which
//! crates of such a file the reading has no entry for. Branch feedback119.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What the reading says of a file that starts a program on its line 3, after the file's name
/// and what its line says.
const STARTS: &str = "and calls std::process::Command::new (line 3): a reading of its text, not a proof (a crate can do what it does unseen)";

/// A plugin whose line says `effects`, with `code` as the body of its one function, on line 3.
fn plugin(effects: &str, code: &str) -> String {
    format!("//! version: 1.0.0\n//! effects: {}\npub fn hi() -> String {{ {} \"hi\".into() }}\n", effects, code)
}

const RUN: &str = "let _ = std::process::Command::new(\"ls\").output();";
const FS: &str = "let _ = std::fs::read(\"/etc/hosts\");";

/// A policy that allows these effects and no other.
fn allows(effects: &[&str]) -> String {
    format!("[effects]\nallow = [{}]\n", effects.iter().map(|e| format!("{:?}", e)).collect::<Vec<_>>().join(", "))
}

/// A program in a folder of its own: `main.qwe` takes `p.qwer`, and `policy` is its
/// quillo.policy where one is given.
fn folder(name: &str, plugin: &str, policy: Option<&str>) -> PathBuf {
    let d = support::temp_dir(&format!("f119-{}", name));
    std::fs::write(d.join("main.qwe"), "use \"p.qwer\"\nroute GET / = hi()\n").unwrap();
    std::fs::write(d.join("p.qwer"), plugin).unwrap();
    if let Some(p) = policy {
        std::fs::write(d.join("quillo.policy"), p).unwrap();
    }
    d
}

/// `quillo` with `args` in `d`: how it ended and what it wrote. No cargo is on its path, so a
/// start that is not refused stops at the plugin it would build, and a run that goes on past
/// that is stopped here, by its own process, and fails the test.
fn quillo(d: &Path, args: &[&str]) -> (Option<i32>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(args)
        .current_dir(d)
        .env_remove("QUILLO_POLICY")
        .env_remove("QUILLO_POLICY_PATH")
        .env_remove("QUILLO_SECRET")
        .env("CARGO", "/nonexistent/cargo")
        .env("QUILLO_NATIVE_CACHE", d.join("cache"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("cannot start quillo");
    let deadline = Instant::now() + Duration::from_secs(120);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("quillo {:?} did not end", args);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

// ---- Q-1914: `quillo check` ----------------------------------------------------------------------

#[test]
fn q1914_without_secure_it_is_the_warning_it_was() {
    let d = folder("plain", &plugin("none", RUN), Some(&allows(&["db", "fs", "time", "http"])));
    let (code, said) = quillo(&d, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains(&format!("p.qwer:3: warning: p.qwer says `effects: none`, {}\n", STARTS)), "{}", said);
    assert!(said.contains("1 warning") && !said.contains("error") && !said.contains("--secure"), "{}", said);
}

#[test]
fn q1914_under_secure_a_line_that_denies_what_the_policy_refuses_is_an_error() {
    // The report's: `effects: none`, a shell started, a policy with no `run`.
    let d = folder("secure", &plugin("none", RUN), Some(&allows(&["db", "fs", "time", "http"])));
    // Before the file or after it, and with `--strict-null`.
    for args in [&["check", "--secure", "main.qwe"][..], &["check", "main.qwe", "--secure"], &["check", "main.qwe", "--strict-null", "--secure"]] {
        let (code, said) = quillo(&d, args);
        assert_eq!(code, Some(1), "{:?}: {}", args, said);
        assert!(said.contains(&format!("p.qwer:3: error: p.qwer says `effects: none`, {} (--secure)\n", STARTS)), "{:?}: {}", args, said);
        assert!(said.contains("quillo: 1 error") && !said.contains("warning"), "{:?}: {}", args, said);
    }
}

#[test]
fn q1914_a_policy_that_says_secure_holds_the_check_as_the_option_does() {
    let policy = format!("[run]\nsecure = true\n{}", allows(&["fs"]));
    let d = folder("policy-secure", &plugin("none", RUN), Some(&policy));
    let (code, said) = quillo(&d, &["check", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains(&format!("p.qwer:3: error: p.qwer says `effects: none`, {} (--secure)\n", STARTS)), "{}", said);
    // `secure = false` is no `--secure`.
    let d = folder("policy-not-secure", &plugin("none", RUN), Some(&format!("[run]\nsecure = false\n{}", allows(&["fs"]))));
    let (code, said) = quillo(&d, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("p.qwer:3: warning: ") && !said.contains("--secure"), "{}", said);
}

#[test]
fn q1914_where_the_policy_allows_the_effect_it_stays_a_warning() {
    // The line is wrong, and nothing the policy refuses is done: the policy allows `run`, alone
    // or among others; or there is no policy, or one with no `[effects]`, and each is allowed.
    for (name, policy) in [
        ("run-alone", Some(allows(&["run"]))),
        ("run-among", Some(allows(&["db", "fs", "run", "http"]))),
        ("none", None),
        ("no-effects", Some("[http]\nhosts = [\"example.com\"]\n".to_string())),
    ] {
        let d = folder(&format!("allowed-{}", name), &plugin("none", RUN), policy.as_deref());
        let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
        assert_eq!(code, Some(0), "{}: {}", name, said);
        assert!(said.contains(&format!("p.qwer:3: warning: p.qwer says `effects: none`, {}\n", STARTS)), "{}: {}", name, said);
        assert!(said.contains("1 warning") && !said.contains("error") && !said.contains("(--secure)"), "{}: {}", name, said);
    }
}

#[test]
fn q1914_a_line_that_names_some_effects_is_held_for_the_ones_it_leaves_out() {
    // It says `fs`, and reads a file and starts a program: `run` is left out, and refused.
    let both = format!("{} {}", FS, RUN);
    let d = folder("some", &plugin("fs", &both), Some(&allows(&["fs"])));
    let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains(&format!("p.qwer:3: error: p.qwer says `effects: fs`, {} (--secure)\n", STARTS)), "{}", said);
    // It says `run` and leaves `fs` out, under a policy that allows `fs` and not `run`: what is
    // left out is allowed, so that is the warning; what the line names is refused by name, as
    // it was.
    let d = folder("some-allowed", &plugin("run", &both), Some(&allows(&["fs"])));
    let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("p.qwer:3: warning: p.qwer says `effects: run`, and calls std::fs::read (line 3)") && !said.contains("(--secure)"), "{}", said);
    assert!(said.contains("main.qwe:2: error: `hi` needs the run effect, which quillo.policy does not allow"), "{}", said);
    // Two left out, one of them refused: an error, and the note names both as it did.
    let d = folder("two-left", &plugin("none", &both), Some(&allows(&["fs"])));
    let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("p.qwer:3: error: p.qwer says `effects: none`, and calls std::fs::read (line 3), std::process::Command::new (line 3)") && said.contains("(--secure)\n"), "{}", said);
}

#[test]
fn q1914_a_line_that_says_what_the_file_does_is_as_it_was() {
    // Allowed: nothing is said, with `--secure` and without.
    let d = folder("true-allowed", &plugin("run", RUN), Some(&allows(&["run"])));
    for args in [&["check", "main.qwe"][..], &["check", "--secure", "main.qwe"]] {
        let (code, said) = quillo(&d, args);
        assert_eq!(code, Some(0), "{:?}: {}", args, said);
        assert!(said.contains("main.qwe: ok") && !said.contains("warning") && !said.contains("p.qwer"), "{:?}: {}", args, said);
    }
    // Refused: by name, at the call, as before; it is no finding of the reading.
    let d = folder("true-refused", &plugin("run", RUN), Some(&allows(&["fs"])));
    for args in [&["check", "main.qwe"][..], &["check", "--secure", "main.qwe"]] {
        let (code, said) = quillo(&d, args);
        assert_eq!(code, Some(1), "{:?}: {}", args, said);
        assert!(said.contains("main.qwe:2: error: `hi` needs the run effect, which quillo.policy does not allow") && !said.contains("(--secure)"), "{:?}: {}", args, said);
    }
    // A file that does nothing and says so.
    let d = folder("nothing", &plugin("none", ""), Some(&allows(&["fs"])));
    let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("main.qwe: ok") && !said.contains("warning"), "{}", said);
}

#[test]
fn q1914_a_crate_that_does_it_unseen_is_held_too() {
    // No call in the text: the crate is the find, and the error has no line.
    let src = "//! version: 1.0.0\n//! effects: none\n//! [dependencies]\n//! ureq = \"2\"\npub fn hi() -> String { \"hi\".into() }\n";
    let d = folder("crate", src, Some(&allows(&["fs"])));
    let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("p.qwer: error: p.qwer says `effects: none`, and calls the crate ureq: a reading of its text, not a proof (a crate can do what it does unseen) (--secure)\n"), "{}", said);
    // Allowed `http`: the warning.
    let d = folder("crate-allowed", src, Some(&allows(&["http"])));
    let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("p.qwer: warning: p.qwer says `effects: none`, and calls the crate ureq") && !said.contains("(--secure)"), "{}", said);
}

#[test]
fn q1914_each_file_is_held_by_its_own_line() {
    // Two plugins, one whose line is true: the error is of the other alone.
    let d = folder("two", &plugin("none", RUN), Some(&allows(&["fs"])));
    std::fs::write(d.join("ok.qwer"), "//! version: 1.0.0\n//! effects: fs\npub fn there() -> bool { std::fs::metadata(\"/etc/hosts\").is_ok() }\n").unwrap();
    std::fs::write(d.join("main.qwe"), "use \"p.qwer\"\nuse \"ok.qwer\"\nroute GET / = hi()\nroute GET /t = there()\n").unwrap();
    let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("p.qwer:3: error: p.qwer says `effects: none`") && said.contains("quillo: 1 error") && !said.contains("ok.qwer"), "{}", said);
    // A name in another script, escaped as the listing has it.
    let d = folder("unicode", &plugin("none", RUN), Some(&allows(&["fs"])));
    std::fs::rename(d.join("p.qwer"), d.join("pé.qwer")).unwrap();
    std::fs::write(d.join("main.qwe"), "use \"pé.qwer\"\nroute GET / = hi()\n").unwrap();
    let (code, said) = quillo(&d, &["check", "--secure", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("pé.qwer:3: error: pé.qwer says `effects: none`") && said.contains("(--secure)\n"), "{}", said);
}

// ---- Q-1914: a start -----------------------------------------------------------------------------

/// The two lines a refused start says, for a file that says `effects: none`.
fn refused(said: &str, by: &str) -> bool {
    said.contains(&format!("quillo: p.qwer says `effects: none`, {} (--secure)\n", STARTS))
        && said.contains(&format!("quillo: quillo.policy does not allow `run`, and {} holds a Rust file to what its line says: so it does not start (a line that says what the file does is refused by name)\n", by))
}

#[test]
fn q1914_run_secure_does_not_start_such_a_program() {
    // No quillo.confirmed: `quillo run` reads no reach then, and under `--secure` it does.
    let d = folder("run", &plugin("none", RUN), Some(&allows(&["db", "fs", "time", "http"])));
    let (code, said) = quillo(&d, &["run", "--secure", "--port", "0", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(refused(&said, "--secure"), "{}", said);
    // Nothing was built, and nothing listened.
    assert!(!said.contains("building") && !said.contains("listening") && !said.contains("http://"), "{}", said);
    // `quillo mcp` starts the program too.
    let (code, said) = quillo(&d, &["mcp", "--secure", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(refused(&said, "--secure"), "{}", said);
}

#[test]
fn q1914_run_secure_says_each_file_it_holds() {
    // Two such files, one that starts a program and one that opens a file: both are said, and
    // the effects of both, once each, in the effects' own order.
    let d = folder("run-two", &plugin("none", RUN), Some(&allows(&["time"])));
    std::fs::write(d.join("q.qwer"), "//! version: 1.0.0\n//! effects: none\npub fn there() -> bool { let _ = std::process::Command::new(\"ls\").output(); std::fs::read(\"/etc/hosts\").is_ok() }\n").unwrap();
    std::fs::write(d.join("ok.qwer"), "//! version: 1.0.0\n//! effects: time\npub fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }\n").unwrap();
    std::fs::write(d.join("main.qwe"), "use \"p.qwer\"\nuse \"q.qwer\"\nuse \"ok.qwer\"\nroute GET / = hi()\nroute GET /t = there()\nroute GET /n = now()\n").unwrap();
    let (code, said) = quillo(&d, &["run", "--secure", "--port", "0", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains(&format!("quillo: p.qwer says `effects: none`, {} (--secure)\n", STARTS)), "{}", said);
    assert!(said.contains("quillo: q.qwer says `effects: none`, and calls std::process::Command::new (line 3), std::fs::read (line 3)") || said.contains("quillo: q.qwer says `effects: none`, and calls std::fs::read (line 3), std::process::Command::new (line 3)"), "{}", said);
    assert!(said.contains("quillo: quillo.policy does not allow `fs`, `run`, and --secure holds a Rust file to what its line says: so it does not start"), "{}", said);
    assert_eq!(said.matches("does not start").count(), 1, "{}", said);
    assert!(!said.contains("ok.qwer"), "{}", said);
}

#[test]
fn q1914_run_under_a_policy_that_says_secure_does_not_start_it() {
    let policy = format!("[run]\nsecure = true\n{}", allows(&["fs"]));
    let d = folder("run-policy", &plugin("none", RUN), Some(&policy));
    let (code, said) = quillo(&d, &["run", "--port", "0", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(refused(&said, "the policy quillo.policy (run.secure = true)"), "{}", said);
}

#[test]
fn q1914_run_secure_with_a_complete_quillo_confirmed_does_not_start_it_either() {
    // Confirmed by its owner, note and all: the file still says what the policy refuses.
    let d = folder("run-confirmed", &plugin("none", RUN), Some(&allows(&["db", "fs", "time", "http"])));
    let (code, said) = quillo(&d, &["confirm", "--yes", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(d.join("quillo.confirmed").exists(), "{}", said);
    let (code, said) = quillo(&d, &["run", "--secure", "--port", "0", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(refused(&said, "--secure"), "{}", said);
    assert!(!said.contains("building"), "{}", said);
    // Without `--secure` the confirmed note is the check's warning, and nothing stops.
    let (code, said) = quillo(&d, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("p.qwer:3: warning: p.qwer says `effects: none`") && !said.contains("(--secure)"), "{}", said);
}

#[test]
fn q1914_run_secure_goes_on_where_nothing_is_refused() {
    // Each of these passes the hold and reaches the build of the plugin, which no cargo makes:
    // the policy allows `run`; there is no policy; the line is true and allowed; no `--secure`.
    for (name, effects, policy, args) in [
        ("allowed", "none", Some(allows(&["fs", "run"])), &["run", "--secure", "--port", "0", "main.qwe"][..]),
        ("no-policy", "none", None, &["run", "--secure", "--port", "0", "main.qwe"]),
        ("true", "run", Some(allows(&["run"])), &["run", "--secure", "--port", "0", "main.qwe"]),
        ("plain", "none", Some(allows(&["fs"])), &["run", "--port", "0", "main.qwe"]),
    ] {
        let d = folder(&format!("go-{}", name), &plugin(effects, RUN), policy.as_deref());
        let (code, said) = quillo(&d, args);
        assert_eq!(code, Some(1), "{}: {}", name, said);
        assert!(said.contains("cargo did not run") && !said.contains("does not start") && !said.contains("(--secure)"), "{}: {}", name, said);
    }
}

#[test]
fn q1914_run_secure_starts_a_program_with_no_rust_file_as_before() {
    // The read of the files under `--secure` finds nothing to hold, and the program answers.
    let d = support::temp_dir("f119-no-rust");
    std::fs::write(d.join("main.qwe"), "route GET / = \"here\"\n").unwrap();
    std::fs::write(d.join("quillo.policy"), allows(&["fs"])).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "main.qwe", "--port", "0", "--secure"])
        .current_dir(&d)
        .env_remove("QUILLO_POLICY")
        .env_remove("QUILLO_POLICY_PATH")
        .env("QUILLO_SECRET", "a test secret of the tests of feedback119, long enough")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    support::stop_with_tests(&child);
    let mut g = support::Guard::new(child);
    let port = support::port_in_stderr(&mut g.0, "main.qwe", Instant::now() + Duration::from_secs(20));
    assert_eq!(support::send(port, "GET", "/", &[], "").body, "here");
}

// ---- Q-1910: the crates the reading has no entry for ---------------------------------------------

/// A plugin that takes these crates, and whose line says `effects`.
fn takes(effects: &str, deps: &[&str]) -> String {
    let deps: String = deps.iter().map(|d| format!("//! {}\n", d)).collect();
    format!("//! version: 1.0.0\n//! effects: {}\n//! [dependencies]\n{}pub fn hi() -> String {{ \"hi\".into() }}\n", effects, deps)
}

/// The `not read` line of `quillo confirm --list`, or none.
fn not_read(d: &Path) -> Option<String> {
    let (code, said) = quillo(d, &["confirm", "--list", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    let lines: Vec<&str> = said.lines().filter(|l| l.trim_start().starts_with("not read")).collect();
    assert!(lines.len() <= 1, "{}", said);
    lines.first().map(|l| l.trim_start().strip_prefix("not read").unwrap().trim_start().to_string())
}

#[test]
fn q1910_confirm_names_a_crate_it_has_no_entry_for() {
    // The report's: a file that says `effects: none` and takes `fs-err`, which reads files.
    let d = folder("unread-one", &takes("none", &["fs-err = \"2\""]), None);
    assert_eq!(not_read(&d).as_deref(), Some("the crate fs-err: what it does is not read (on Linux, --sandbox holds the whole process to the policy)"));
    // The list as a whole has it under the file, after its crates.
    let (_, said) = quillo(&d, &["confirm", "--list", "main.qwe"]);
    let at = |what: &str| said.find(what).unwrap_or_else(|| panic!("no {:?} in {}", what, said));
    assert!(at("crates        fs-err 2") < at("not read      the crate fs-err"), "{}", said);
    // Several, in the order of their names; a crate the reading knows (`ureq`) is not among them.
    let d = folder("unread-many", &takes("none", &["slug = \"0.1\"", "ureq = \"2\"", "fs-err = \"2\""]), None);
    assert_eq!(not_read(&d).as_deref(), Some("the crates fs-err, slug: what they do is not read (on Linux, --sandbox holds the whole process to the policy)"));
}

#[test]
fn q1910_the_question_before_a_confirm_has_it_too() {
    // Not a terminal: the list is shown, and nothing is written.
    let d = folder("unread-ask", &takes("none", &["fs-err = \"2\""]), None);
    let (code, said) = quillo(&d, &["confirm", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("    not read      the crate fs-err: what it does is not read (on Linux, --sandbox holds the whole process to the policy)\n"), "{}", said);
    assert!(!d.join("quillo.confirmed").exists());
}

#[test]
fn q1910_it_is_said_where_it_matters_only() {
    // A line that names an effect, and no policy that narrows: a pure crate is no news.
    let d = folder("unread-quiet", &takes("fs", &["fs-err = \"2\""]), None);
    assert_eq!(not_read(&d), None);
    // The same file under a policy that leaves an effect out: said.
    let d = folder("unread-narrowed", &takes("fs", &["fs-err = \"2\""]), Some(&allows(&["fs"])));
    assert_eq!(not_read(&d).as_deref(), Some("the crate fs-err: what it does is not read (on Linux, --sandbox holds the whole process to the policy)"));
    // No crate at all, and only crates the reading knows: no line.
    let d = folder("unread-no-crates", &plugin("none", ""), Some(&allows(&["fs"])));
    assert_eq!(not_read(&d), None);
    let d = folder("unread-known", &takes("none", &["ureq = \"2\""]), Some(&allows(&["fs"])));
    assert_eq!(not_read(&d), None);
}

#[test]
fn q1910_a_crate_is_named_as_the_package_it_is() {
    // Taken under another name: the package's name, once. A `-sys` crate has the note it had.
    let d = folder("unread-renamed", &takes("none", &["f = { package = \"fs-err\", version = \"2\" }", "é = \"1\""]), None);
    let said = not_read(&d).unwrap();
    assert!(said.starts_with("the crates ") && said.contains("fs-err") && !said.contains(" f,") && !said.contains(" f:"), "{}", said);
    let d = folder("unread-sys", &takes("none", &["libz-sys = \"1\""]), None);
    assert_eq!(not_read(&d), None);
}
