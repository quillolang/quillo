//! A page whose components no page had shown yet (FEEDBACK147.md, Q-2317; branch known-once): the
//! whole program was read again for its bundle. What is read once must never be an older program's.

#[allow(dead_code)]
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
    fn run(name: &str, main: &str, args: &[&str]) -> Srv {
        let dir = support::temp_dir(&format!("feedback147-{}", name));
        std::fs::write(dir.join("main.qwe"), main).unwrap();
        let log = std::fs::File::create(dir.join("log")).unwrap();
        let mut child = Command::new(std::env::var_os("QUILLO_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into()))
            .current_dir(&dir)
            .env("KEY", "open-sesame")
            .args(["run", "--port", "0"])
            .args(args)
            .arg("main.qwe")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .spawn()
            .expect("start quillo");
        let port = support::port_in_log(&mut child, &dir.join("log"), Duration::from_secs(60));
        Srv { _child: support::Guard(child), port, dir }
    }

    fn get(&self, path: &str) -> String {
        support::send(self.port, "GET", path, &[], "").body
    }

    /// The page, and every file under `/_quillo/` it names, and those they name (`--watch` loads
    /// a program's files from a list in its bundle).
    fn all_of(&self, path: &str) -> (String, String) {
        let page = self.get(path);
        let mut seen: Vec<String> = Vec::new();
        let (mut all, mut left) = (String::new(), vec![page.clone()]);
        while let Some(text) = left.pop() {
            // In development a bundle lists its files by their place under `/_quillo/src/`.
            let listed = text.contains("const at = \"/_quillo/src/\"");
            for word in text.split(['"', '\'']).filter(|w| w.ends_with(".js")) {
                let file = match word.strip_prefix("/_quillo/") {
                    Some(_) => word.to_string(),
                    None if listed => format!("/_quillo/src/{}", word),
                    None => continue,
                };
                if !seen.contains(&file) {
                    let js = self.get(&file);
                    all.push_str(&js);
                    left.push(js);
                    seen.push(file);
                }
            }
        }
        (support::no_nonce(&page), all)
    }

    fn until(&self, what: &str, mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !f() {
            assert!(Instant::now() < end, "never: {}\n{}", what, std::fs::read_to_string(self.dir.join("log")).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn pages(n: usize) -> String {
    let mut src = String::new();
    for i in 0..n {
        src.push_str(&format!("component C{i}() {{ state n = {i}; <button onclick={{() => n = n + 1}}>mark-{i}-{{n}}</button> }}\nroute GET /p{i} = <html><body><C{i}/></body></html>\n"));
    }
    src
}

#[test]
fn each_page_has_its_own_components_code() {
    let src = pages(4);
    let (one, other) = (Srv::run("order-a", &src, &[]), Srv::run("order-b", &src, &[]));
    let there: Vec<_> = (0..4).map(|i| one.all_of(&format!("/p{i}")).1).collect();
    let back: Vec<_> = (0..4).rev().map(|i| other.all_of(&format!("/p{i}")).1).collect();
    for i in 0..4 {
        assert!(there[i].contains(&format!("mark-{i}-")), "page {i}");
        assert!(!there[i].contains(&format!("mark-{}-", (i + 1) % 4)), "page {i} has another's");
        assert_eq!(there[i], back[3 - i], "page {i} depends on what was asked before it");
    }
}

/// More pages than the bundles kept (256): the first is made again, as it was.
#[test]
fn a_bundle_made_again_is_the_same() {
    let srv = Srv::run("again", &pages(260), &["--no-check"]);
    let first = srv.all_of("/p0").1;
    assert!(first.contains("mark-0-"));
    for i in 1..260 {
        assert!(srv.get(&format!("/p{i}")).contains("_quillo"), "page {i}");
    }
    assert_eq!(srv.all_of("/p0").1, first);
}

/// A value the program now reads from the server's environment is not in the browser's code, with
/// a page asked for before and after the change.
#[test]
fn a_value_made_private_by_a_reload_stays_on_the_server() {
    let with = |key: &str, text: &str| {
        format!("let key = {key}\ncomponent Shown() {{ state n = 0; <button onclick={{() => n = len(key)}}>{{n}}</button> }}\ncomponent Other() {{ state n = 0; <i onclick={{() => n = 1}}>{{n}}</i> }}\nroute GET / = <html><body>{text}<Shown/></body></html>\nroute GET /other = <html><body>{text}<Other/></body></html>\n")
    };
    for args in [&["--watch"][..], &["--reload"], &["--reload", "--instances", "2"], &["--reload", "--no-check"]] {
        let srv = Srv::run(&format!("private{}", args.concat()), &with("\"plain-text\"", "first"), args);
        assert!(srv.all_of("/").1.contains("plain-text"), "{:?}", args);
        std::fs::write(srv.dir.join("main.qwe"), with("env(\"KEY\")", "second")).unwrap();
        // Refused, or served with no such component's code: never the key.
        srv.until("it is refused or served", || {
            let log = std::fs::read_to_string(srv.dir.join("log")).unwrap();
            log.contains("`key`") || srv.get("/other").contains("second")
        });
        for path in ["/", "/other", "/"] {
            let (page, js) = srv.all_of(path);
            assert!(!page.contains("open-sesame") && !js.contains("open-sesame"), "{:?} {}", args, path);
        }
        assert!(!srv.get("/_quillo/quillo.js").contains("open-sesame"), "{:?}", args);
    }
}
