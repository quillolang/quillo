//! Files caught half saved by `--watch` and `--reload` (FEEDBACK144.md, Q-2310; branch half-saved):
//! a copy empties a file before it fills it, and the program was loaded with nothing in it.
//! `QUILLO_TEST_BIN` runs another build's `quillo`.

mod support;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Srv {
    _child: support::Guard,
    port: u16,
    dir: PathBuf,
}

impl Srv {
    fn run(name: &str, files: &[(&str, &str)], args: &[&str]) -> Srv {
        let dir = support::temp_dir(&format!("feedback144-{}", name));
        for (f, text) in files {
            std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), text).unwrap();
        }
        let port = support::free_port();
        let child = Command::new(std::env::var_os("QUILLO_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into()))
            .current_dir(&dir)
            .args(["run", "main.qwe", "--port", &port.to_string()])
            .args(args)
            .env("QUILLO_SECRET", "a secret for the tests, long enough")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(dir.join("log")).unwrap())
            .spawn()
            .unwrap();
        let srv = Srv { _child: support::Guard(child), port, dir };
        srv.until("it starts", || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
        srv
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log")).unwrap_or_default()
    }

    fn get(&self, path: &str) -> String {
        support::send(self.port, "GET", path, &[], "").body
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    fn until(&self, what: &str, mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !f() {
            assert!(Instant::now() < end, "never: {}\n{}", what, self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

const REFUSED: &str = "main.qwe is empty now: it is loaded once it has text\nquillo: still serving the previous version";

#[test]
fn an_emptied_program_is_not_loaded_until_it_has_text() {
    for args in [&["--watch"][..], &["--reload"], &["--reload", "--instances", "2"], &["--reload", "--no-check"]] {
        let srv = Srv::run(&format!("main{}", args.concat()), &[("main.qwe", "route GET / = \"one\"\n")], args);
        srv.write("main.qwe", "");
        srv.until("it says so", || {
            assert_eq!(srv.get("/"), "one", "{:?}", args);
            srv.log().contains(REFUSED)
        });
        for _ in 0..10 {
            assert_eq!(srv.get("/"), "one", "{:?}", args);
        }
        srv.write("main.qwe", "route GET / = \"två ✓\"\n");
        srv.until("the new one", || {
            let b = srv.get("/");
            assert!(b == "one" || b == "två ✓", "{:?}: {}", args, b);
            b == "två ✓"
        });
        // As it was, once more: loaded, though it is what was served before.
        srv.write("main.qwe", "");
        srv.until("said twice", || srv.log().matches(REFUSED).count() == 2);
        let before = srv.log().matches("quillo: reloaded").count();
        srv.write("main.qwe", "route GET / = \"två ✓\"\n");
        srv.until("loaded again", || srv.log().matches("quillo: reloaded").count() > before);
        assert_eq!(srv.get("/"), "två ✓");
    }
}

/// The routes of a used file go nowhere either, another file's save beside it included.
#[test]
fn an_emptied_used_file_holds_back_the_others_saves() {
    let main = "use \"lib/more.qwe\"\nroute GET / = \"one\"\n";
    let srv = Srv::run("used", &[("main.qwe", main), ("lib/more.qwe", "route GET /more = \"more\"\n")], &["--reload"]);
    srv.write("lib/more.qwe", "");
    srv.until("it says so", || {
        assert_eq!(srv.get("/more"), "more");
        srv.log().contains("more.qwe is empty now")
    });
    let said = srv.log().matches("is empty now").count();
    srv.write("main.qwe", &main.replace("one", "two"));
    srv.until("said for the other save", || srv.log().matches("is empty now").count() > said);
    assert_eq!((srv.get("/"), srv.get("/more")), ("one".into(), "more".into()));
    srv.write("lib/more.qwe", "route GET /more = \"more 2\"\n");
    srv.until("both", || (srv.get("/"), srv.get("/more")) == ("two".into(), "more 2".into()));
    // Not used any more, it may be as empty as it likes.
    srv.write("main.qwe", "route GET / = \"three\"\n");
    srv.until("without it", || srv.get("/") == "three");
    srv.write("lib/more.qwe", "");
    srv.write("main.qwe", "route GET / = \"four\"\n");
    srv.until("still loads", || srv.get("/") == "four");
}

/// A file that never had text is no half save: it is loaded, and a comment is text.
#[test]
fn a_file_empty_from_the_start_and_one_of_comments_are_loaded() {
    let srv = Srv::run("bare", &[("main.qwe", "use \"later.qwe\"\nroute GET / = \"one\"\n"), ("later.qwe", "")], &["--reload"]);
    assert_eq!(srv.get("/"), "one");
    srv.write("main.qwe", "use \"later.qwe\"\nroute GET / = \"two\"\n");
    srv.until("loaded beside an empty file", || srv.get("/") == "two");
    srv.write("later.qwe", "route GET /later = \"now\"\n");
    srv.until("its first text", || srv.get("/later") == "now");
    srv.write("later.qwe", "// nothing now\n");
    srv.until("its route gone", || srv.get("/later") == "not found\n");
    assert!(!srv.log().contains("is empty now"), "{}", srv.log());
}

/// Settings may be emptied: the program is loaded again all the same, once a save had its second (a
/// line taken out keeps the value it had, as the guide says).
#[test]
fn emptied_settings_hold_nothing_back() {
    let srv = Srv::run("env", &[("main.qwe", "route GET / = env(\"WHO\") ?? \"nobody\"\n"), (".env", "WHO=ana\n")], &["--reload"]);
    assert_eq!(srv.get("/"), "ana");
    srv.write(".env", "");
    srv.until("loaded with none", || srv.log().contains("quillo: reloaded main.qwe"));
    assert_eq!(srv.get("/"), "ana");
    srv.write(".env", "WHO=bo\n");
    srv.until("the new one", || srv.get("/") == "bo");
}

/// One that never loaded says on its page that it is empty.
#[test]
fn an_emptied_program_that_never_loaded_says_so() {
    let srv = Srv::run("failed", &[("main.qwe", "route GET / = (\n")], &["--watch"]);
    srv.until("its error", || srv.get("/").contains("The program did not load"));
    srv.write("main.qwe", "");
    srv.until("that it is empty", || {
        let b = srv.get("/");
        assert_ne!(b, "not found\n");
        b.contains("main.qwe is empty now: it is loaded once it has text")
    });
    srv.write("main.qwe", "route GET / = \"one\"\n");
    srv.until("loaded", || srv.get("/") == "one");
}

/// A copy that fills the file a moment after it emptied it, over and over: no answer but the
/// program's.
#[test]
fn a_program_copied_over_and_over_answers_throughout() {
    let srv = Srv::run("copies", &[("main.qwe", "route GET / = \"v0\"\n")], &["--reload"]);
    for n in 1..=8 {
        srv.write("main.qwe", "");
        std::thread::sleep(Duration::from_millis(60));
        srv.write("main.qwe", &format!("route GET / = \"v{}\"\n", n));
        srv.until("the copy", || {
            let b = srv.get("/");
            assert!(b.starts_with('v'), "{}", b);
            b == format!("v{}", n)
        });
    }
}
