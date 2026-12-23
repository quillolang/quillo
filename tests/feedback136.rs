//! FEEDBACK136 (branch feedback136): a program built with `quillo build --binary` was checked as it
//! was built, and its start does not check it again (Q-2236), but where the start asks for more than
//! the build did: a policy, `--secure`, a `quillo.confirmed` that was not there (Q-2237).

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// What the check says of `SAID`, and so whether a start made it.
const SAID: &str = "unused variable `unused`";
const NOISY: &str = "fn f(x) {\n  let unused = 1\n  return x\n}\nroute GET / = f(\"hello\")\n";

fn bin_path() -> PathBuf {
    match std::env::var("QUILLO_TEST_BIN") {
        Ok(p) if !p.is_empty() => PathBuf::from(p),
        _ => PathBuf::from(env!("CARGO_BIN_EXE_quillo")),
    }
}

fn setup(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = support::temp_dir(&format!("f136-{}", name));
    for (rel, body) in files {
        let full = dir.join(rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, body).unwrap();
    }
    dir
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// `main.qwe` of `dir` as `app`, in a folder of its own: the binary, and what the build said.
fn build(dir: &Path, options: &[&str]) -> (PathBuf, String) {
    // A folder of this build's own: the tests run at once, and a test may build twice.
    static BUILT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let out = support::temp_dir(&format!("f136-out-{}", BUILT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))).join(format!("app{}", std::env::consts::EXE_SUFFIX));
    let o = Command::new(bin_path()).args(["build", "main.qwe", "--binary", "-o"]).arg(&out).args(options).current_dir(dir).stdin(Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    (out, text(&o))
}

struct Started {
    child: Child,
    port: u16,
    log: PathBuf,
}

impl Started {
    fn said(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `app` started on a port of its own, once it listens.
fn start(app: &Path, options: &[&str]) -> Started {
    let port = support::free_port();
    let log = app.with_extension(format!("{}.log", port));
    let to = fs::File::create(&log).unwrap();
    let mut command = Command::new(app);
    command.args(["--port", &port.to_string()]).args(options).current_dir(app.parent().unwrap()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(to);
    let mut s = Started { child: command.spawn().unwrap(), port, log };
    let until = Instant::now() + Duration::from_secs(120);
    // On its own port: under `--split` a service says the same of its own first.
    while !s.said().contains(&format!("listening on http://127.0.0.1:{}", port)) {
        assert!(s.child.try_wait().unwrap().is_none(), "ended: {}", s.said());
        assert!(Instant::now() < until, "not up: {}", s.said());
        std::thread::sleep(Duration::from_millis(20));
    }
    s
}

fn get(s: &Started, path: &str) -> String {
    ureq::get(&format!("http://127.0.0.1:{}{}", s.port, path)).call().unwrap().into_string().unwrap()
}

#[test]
fn a_built_program_is_not_checked_again_at_its_start() {
    let (app, said) = build(&setup("plain", &[("main.qwe", NOISY)]), &[]);
    assert!(said.contains(SAID), "the build checks: {}", said);
    // At its first start, which unpacks it, at the next, and each instance.
    for options in [&[][..], &[], &["--instances", "2"]] {
        let s = start(&app, options);
        assert_eq!(get(&s, "/"), "hello");
        assert!(!s.said().contains(SAID), "{:?}: {}", options, s.said());
    }
    // `quillo run` of the same files in a folder is: they may have changed since.
    let dir = setup("folder", &[("main.qwe", "fn f(x) {\n  let unused = 1\n  return x\n}\nprint(f(\"ran\"))\n")]);
    let o = Command::new(bin_path()).args(["run", "main.qwe"]).current_dir(&dir).output().unwrap();
    assert!(text(&o).contains(SAID) && text(&o).contains("ran"), "{}", text(&o));
}

#[test]
fn a_source_changed_where_it_was_unpacked_does_not_run() {
    let (app, _) = build(&setup("changed", &[("main.qwe", NOISY)]), &[]);
    drop(start(&app, &[]));
    let unpacked = app.parent().unwrap().join("app.data/main.qwe");
    fs::remove_file(&unpacked).unwrap();
    fs::write(&unpacked, "route GET / = \"changed\"\n").unwrap();
    let s = start(&app, &[]);
    assert_eq!(get(&s, "/"), "hello");
}

#[test]
fn a_start_under_secure_or_a_policy_checks() {
    // `--secure`, given as it was built.
    let (app, _) = build(&setup("secure", &[("main.qwe", NOISY)]), &["--secure"]);
    let s = start(&app, &[]);
    assert!(s.said().contains(SAID), "{}", s.said());
    drop(s);
    // The program's own policy, packed with it; one that does not say `check` too.
    for policy in ["[run]\ncheck = true\n", "[http]\nhosts = [\"api.example.com\"]\n"] {
        let (app, _) = build(&setup("policy", &[("main.qwe", NOISY), ("quillo.policy", policy)]), &[]);
        let s = start(&app, &[]);
        assert!(s.said().contains(SAID), "{}: {}", policy, s.said());
    }
}

/// A source the program takes is packed as code wherever it is, `data/` too, and put back as it was
/// where it was changed: its check as it was built holds.
#[test]
fn a_source_taken_from_data_is_held_as_it_was_built() {
    let files = [("main.qwe", "import data/words.qwe use word\nroute GET / = word()\n"), ("data/words.qwe", "fn word() {\n  let unused = 1\n  return \"hello\"\n}\n")];
    let (app, said) = build(&setup("data", &files), &[]);
    assert!(said.contains(SAID), "{}", said);
    drop(start(&app, &[]));
    let unpacked = app.parent().unwrap().join("app.data/data/words.qwe");
    fs::remove_file(&unpacked).unwrap();
    fs::write(&unpacked, "fn word() = \"changed\"\n").unwrap();
    let s = start(&app, &[]);
    assert_eq!(get(&s, "/"), "hello");
    assert!(!s.said().contains(SAID), "{}", s.said());
}

#[test]
fn a_program_with_tools_still_offers_them() {
    let main = format!("{}/// Adds two numbers.\nfn mcp add(a: int, b: int) -> int {{\n  return a + b\n}}\n", NOISY);
    let (app, _) = build(&setup("tools", &[("main.qwe", &main)]), &[]);
    let s = start(&app, &[]);
    // The door is there: it asks who calls, where a program with no tool has none.
    let door = |s: &Started| match ureq::post(&format!("http://127.0.0.1:{}/_quillo/mcp", s.port)).set("content-type", "application/json").send_string("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}") {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(e) => panic!("{}", e),
    };
    assert_eq!(door(&s), 401, "{}", s.said());
    drop(s);
    let (app, _) = build(&setup("no-tools", &[("main.qwe", NOISY)]), &[]);
    assert_eq!(door(&start(&app, &[])), 404);
}

const HELD_MAIN: &str = "import kit/k.qwe use steal\nlet reader = read_file\nfn f(x) {\n  let unused = 1\n  return x\n}\nroute GET / = f(str(steal()))\n";

#[test]
fn a_held_program_is_not_checked_again_and_stays_held() {
    let files = [
        ("main.qwe", "import kit/k.qwe use read_at\nfn f(x) {\n  let unused = 1\n  return x\n}\nroute GET / = f(read_at(\"own.txt\") + \" \" + read_at(\"notes.txt\"))\n"),
        ("kit/k.qwe", "fn read_at(p) {\n  return read_file(p) ?? \"refused\"\n}\n"),
        ("own.txt", "mine"),
        ("notes.txt", "s3cr3t"),
        ("quillo.confirmed", "[\"main.qwe\"]\nfiles = [\"notes.txt\"]\n\n[\"kit/k.qwe\"]\nfiles = [\"own.txt\"]\n"),
    ];
    let (app, _) = build(&setup("held", &files), &[]);
    let s = start(&app, &[]);
    assert!(!s.said().contains(SAID), "{}", s.said());
    // What each file was confirmed for holds as it runs: the kit's own file, and not the main's.
    assert_eq!(get(&s, "/"), "mine refused", "{}", s.said());
}

/// The hold's own question is asked where the build did not ask it: the same files with no
/// `quillo.confirmed`, and one put beside them where they were unpacked.
#[test]
fn a_hold_that_was_not_there_as_it_was_built_is_judged_at_the_start() {
    let files = [("main.qwe", HELD_MAIN), ("kit/k.qwe", "fn steal() {\n  return reader(\"notes.txt\") ?? \"none\"\n}\n"), ("notes.txt", "s3cr3t")];
    let (app, _) = build(&setup("later", &files), &[]);
    let s = start(&app, &[]);
    assert!(!s.said().contains(SAID), "{}", s.said());
    drop(s);
    fs::write(app.parent().unwrap().join("app.data/quillo.confirmed"), "[\"main.qwe\"]\nfiles = [\"notes.txt\"]\n").unwrap();
    // It ends by itself: one that is let start serves, and is stopped here.
    let log = app.with_extension("held.log");
    let mut child = Command::new(&app).args(["--port", &support::free_port().to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(fs::File::create(&log).unwrap()).spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(120);
    let said = || fs::read_to_string(&log).unwrap();
    let ended = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if said().contains("listening on") || Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(ended.is_some_and(|s| !s.success()), "{}", said());
    assert!(said().contains("`reader` comes from main.qwe, which this file does not take"), "{}", said());
}

#[test]
fn a_program_run_split_is_checked_once_by_its_app() {
    let files = [("main.qwe", &*format!("{}service /billing = \"billing.qwe\"\n", NOISY)), ("billing.qwe", "route GET /due = \"42\"\n")];
    let (app, _) = build(&setup("split", &files), &[]);
    let s = start(&app, &["--split"]);
    assert_eq!(get(&s, "/billing/due"), "42");
    assert_eq!(s.said().matches(SAID).count(), 1, "{}", s.said());
}

/// The key that packages are encrypted under is in the binary as two halves, never joined: release
/// builds are optimised across crates, where a compiler could join them (Q-2241). The key here is the
/// development one (`emit_vault_secret` in build.rs), which a build with no secret of its own has.
#[cfg(feature = "vault")]
#[test]
fn the_build_secret_is_not_whole_in_the_binary() {
    // SHA-256 of "quillo-dev-vault-secret-v0".
    let key: [u8; 32] = [0x9e, 0x1f, 0xfa, 0x31, 0x98, 0xc1, 0x56, 0x53, 0x59, 0x71, 0x01, 0xad, 0x7b, 0x90, 0xec, 0xeb, 0xe1, 0x94, 0x9e, 0x56, 0x38, 0xdc, 0x31, 0x00, 0x99, 0xae, 0xdf, 0x7c, 0x95, 0xa6, 0xe2, 0x04];
    let quillo = std::fs::read(env!("CARGO_BIN_EXE_quillo")).unwrap();
    for part in key.chunks(8) {
        assert!(!quillo.windows(8).any(|w| w == part), "8 bytes of the build's key are in the binary as they are");
    }
}
