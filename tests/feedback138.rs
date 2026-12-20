//! FEEDBACK138 (GitHub issues 24 and 25; branch feedback136): every file a page's scripts name is
//! there, whatever the program's parameters are called (Q-2265), such a name costs the page nothing
//! (Q-2266), a line starts a statement or continues one as the documents say (Q-2267), and what
//! readers get names no report (Q-2268).

mod support;

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const RUNTIME: &str = include_str!("../src/client/runtime.js");

fn bin_path() -> PathBuf {
    match std::env::var("QUILLO_TEST_BIN") {
        Ok(p) if !p.is_empty() => PathBuf::from(p),
        _ => PathBuf::from(env!("CARGO_BIN_EXE_quillo")),
    }
}

struct Server(Child, String);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(name: &str, program: &str) -> Server {
    let dir = support::temp_dir(&format!("f138-{}", name));
    fs::write(dir.join("main.qwe"), program).unwrap();
    let port = support::free_port();
    let log = dir.join("log");
    let child = Command::new(bin_path()).args(["run", "main.qwe", "--port", &port.to_string()]).current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(fs::File::create(&log).unwrap()).spawn().unwrap();
    let mut s = Server(child, format!("http://127.0.0.1:{}", port));
    let until = Instant::now() + Duration::from_secs(120);
    while !fs::read_to_string(&log).unwrap().contains("listening on") {
        assert!(s.0.try_wait().unwrap().is_none() && Instant::now() < until, "{}", fs::read_to_string(&log).unwrap());
        std::thread::sleep(Duration::from_millis(20));
    }
    s
}

/// The addresses under `/_quillo/KIND/` that `text` names.
fn named(text: &str, kind: char) -> Vec<String> {
    let start = format!("/_quillo/{}/", kind);
    let mut out: Vec<String> = text.match_indices(&start).filter_map(|(i, _)| text[i..].find(".js").map(|n| text[i..i + n + 3].to_string())).collect();
    out.sort();
    out.dedup();
    out
}

/// What a page shows first (`head`, used as `shown`), and a component loaded when it is first shown.
fn program(head: &str, shown: &str) -> String {
    let rows: String = (0..20).map(|j| format!("    <p onclick={{() => n = n + {j}}}>row {j}: {{n + {j}}}, with text enough to be a file of its own</p>\n")).collect();
    format!("{head}\ncomponent Report() {{\n  state n = 0\n  <div>\n{rows}  </div>\n}}\ncomponent Shell() {{\n  state tab = 0\n  <main>\n    {shown}\n    <button onclick={{() => tab = tab + 1}}>next</button>\n    {{if tab == 1 {{ <Report/> }}}}\n  </main>\n}}\nroute GET / {{\n  <!doctype html><html><head><title>t</title></head><body><Shell/></body></html>\n}}\n")
}

/// The page's own bundle, and whether the page shares the runtime's file; every address the
/// bundle names was asked for and answered.
fn bundle(name: &str, head: &str, shown: &str) -> (String, bool) {
    let s = serve(name, &program(head, shown));
    let get = |path: &str| ureq::get(&format!("{}{}", s.1, path)).call().unwrap_or_else(|e| panic!("{}: {}: {}", name, path, e)).into_string().unwrap();
    let page = get("/");
    let own = named(&page, 'b');
    assert_eq!(own.len(), 1, "{}", page);
    let js = get(&own[0]);
    for lazy in named(&js, 'c') {
        assert!(get(&lazy).contains("row 19"), "{}: {}", name, lazy);
    }
    // Nothing of the program is lost: in the bundle, or in a file it names.
    assert!(js.contains("row 19") || !named(&js, 'c').is_empty(), "{}", js);
    (js, !named(&page, 'r').is_empty())
}

/// The names the runtime declares with `word` at its top level, as a program may name a parameter.
fn runtime_names(word: &str) -> Vec<&'static str> {
    // Quillo's own words, which no parameter is.
    let words = ["match", "state", "fn", "if", "for", "in", "let", "return", "else", "while", "true", "false", "null"];
    // (Not what only a development bundle has.)
    RUNTIME
        .lines()
        .filter(|l| !l.ends_with("// dev"))
        .filter_map(|l| l.strip_prefix("async ").unwrap_or(l).strip_prefix(word))
        .map(|r| r.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).next().unwrap())
        .filter(|n| n.starts_with(|c: char| c.is_ascii_lowercase()) && !n.contains('$') && !words.contains(n))
        .collect()
}

/// A view with each of `names` as a parameter with a default, and its use.
fn view(names: &[&str]) -> (String, String) {
    let params: String = names.iter().map(|n| format!(", {} = null", n)).collect();
    let shown: String = names.iter().map(|n| format!("{{{} ?? \"none\"}}", n)).collect();
    (format!("view Head(title{params}) {{\n  <h2>{{title}} {shown}</h2>\n}}"), "<Head title=\"Orders\"/>".to_string())
}

#[test]
fn a_parameter_named_as_a_function_of_the_runtime_costs_the_page_nothing() {
    for name in ["meta", "order", "live", "link", "display", "label"] {
        let (head, shown) = view(&[name]);
        let (js, shares) = bundle(name, &head, &shown);
        assert!(shares && named(&js, 'c').len() == 1 && js.len() < 4096, "{}: {} bytes", name, js.len());
    }
    // A function's parameter, as a view's.
    let (js, shares) = bundle("fn", "fn says(order = 1) {\n  return order + 1\n}\ncomponent Head(x) {\n  <h2 onclick={() => says(x)}>{says(x)}</h2>\n}", "<Head x={1}/>");
    assert!(shares && named(&js, 'c').len() == 1, "{} bytes", js.len());
}

/// Each of the runtime's functions and constants: one the program could assign would be lost.
#[test]
fn every_function_and_constant_of_the_runtime_is_a_name_a_parameter_may_have() {
    let mut names = runtime_names("function ");
    names.extend(runtime_names("const "));
    assert!(names.len() > 100 && names.contains(&"meta") && names.contains(&"order"), "{:?}", names);
    let (head, shown) = view(&names);
    let (js, shares) = bundle("all", &head, &shown);
    assert!(shares && named(&js, 'c').len() == 1, "{} bytes", js.len());
}

/// A variable of the runtime may be what is assigned, so the page carries its own runtime, whole.
#[test]
fn a_bundle_with_its_own_runtime_names_no_file_that_is_not_there() {
    let variables = runtime_names("let ");
    assert!(variables.len() > 20 && variables.contains(&"removing"), "{:?}", variables);
    for names in [&["removing"][..], &["hydrating"], &variables] {
        let (head, shown) = view(names);
        let (js, shares) = bundle("own", &head, &shown);
        assert!(!shares && named(&js, 'c').is_empty() && js.contains("row 19"), "{:?}: {} bytes", names, js.len());
    }
}

#[test]
fn a_line_continues_the_one_before_as_the_documents_say() {
    let run = |next: &str| {
        let dir = support::temp_dir("f138-line");
        fs::write(dir.join("main.qwe"), format!("fn f() {{\n  let a = 10\n    {}\n  return a\n}}\nprint(str(f()))\n", next)).unwrap();
        let o = Command::new(bin_path()).args(["run", "--no-check", "main.qwe"]).current_dir(&dir).stdin(Stdio::null()).output().unwrap();
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string())
    };
    for (next, value) in [("+ 2", "12"), ("- 2", "8"), ("* 2", "20"), ("% 4", "2"), ("== 10", "true"), ("!= 10", "false"), ("&& 3", "3"), ("|| 3", "10"), ("?? 3", "10"), ("| str", "10"), ("? 3 : 4", "3"), ("-2", "10")] {
        assert_eq!(run(next), (true, value.to_string()), "{}", next);
    }
    for next in ["/ 2", "< 2", "> 2", "<= 2", ">= 2", "+2"] {
        let (ok, said) = run(next);
        assert!(!ok && said.contains("expected an expression"), "{}: {}", next, said);
    }
    for (file, text) in [("llms.md", include_str!("../book/llms.md")), ("USERGUIDE.md", include_str!("../USERGUIDE.md"))] {
        let at = text.find("continues the one before").or_else(|| text.find("continues the previous line")).expect(file);
        let near = &text[at - 400..at + 400];
        for op in ["`*`", "`%`", "`==`", "`!=`", "`+`", "`-`", "`/`", "`<`", "`>`", "`<=`", "`>=`"] {
            assert!(near.contains(op), "{}: {}", file, op);
        }
    }
}

/// Where `text` names a report or an issue of these: `FEEDBACK` or `Q-`, then a digit.
fn report_names(text: &str) -> Vec<usize> {
    let names = |line: &str| {
        ["FEEDBACK", "Q-"].iter().any(|mark| {
            line.match_indices(mark).any(|(i, _)| {
                let starts_a_word = !line[..i].ends_with(|c: char| c.is_alphanumeric() || c == '-');
                starts_a_word && line[i + mark.len()..].starts_with(|c: char| c.is_ascii_digit())
            })
        })
    };
    text.lines().enumerate().filter(|(_, l)| names(l)).map(|(i, _)| i + 1).collect()
}

/// The guide, the README and the book are for people who use Quillo; the changelog keeps the history.
#[test]
fn what_readers_get_names_no_report() {
    assert_eq!(report_names("a\n(FEEDBACK52.md, Q-679)\n(Q-897).\nFEEDBACK130's\nQ-7"), [2, 3, 4, 5]);
    assert!(report_names("").is_empty());
    assert!(report_names("feedback/README.md\nFEEDBACK#.md\nQ-learning\nFAQ-12\nX-Q-1\nQ&A é Q-é").is_empty());
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<PathBuf> = ["USERGUIDE.md", "README.md", "book/llms.md"].iter().map(|f| root.join(f)).collect();
    files.extend(fs::read_dir(root.join("book/chapters")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "md")));
    assert!(files.len() > 40, "{}", files.len());
    for f in files {
        let lines = report_names(&fs::read_to_string(&f).unwrap());
        assert!(lines.is_empty(), "{} names a report on lines {:?}: say it in words", f.display(), lines);
    }
}
