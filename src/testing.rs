//! `quillo test`: discovers `test fn` cases and runs each in an isolated sandbox (`FEEDBACK106`).

use crate::check;
use crate::Interp;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

pub const USAGE: &str = "\
Run `test fn` tests in a Quillo program and its `tests/` folder:

usage:
  quillo test [<file.qwe|folder>] [--filter PATTERN] [--policy FILE]

Discovers every `test fn` in `<file.qwe>` (its `use`d files too) and any `.qwe`
files inside a `tests/` folder beside it, checks the program, and runs each
test in a fresh sandbox (in-memory SQLite; no live database or network).

options:
  --filter PATTERN   run only tests whose name or file matches PATTERN (`-k`)
  --policy FILE      narrow allowed effects/limits as in `quillo check`
  -h, --help         show this help";

/// Computes a POSIX `/` `use` path starting with `./` or `../` from `from_file`'s folder to
/// `to_file`, matching `modules::resolve_use`'s relative-path rules.
pub fn rel_use_path(from_file: &Path, to_file: &Path) -> String {
    let from_dir = crate::modules::source_dir(from_file);
    let from_abs = from_dir.canonicalize().unwrap_or_else(|_| crate::modules::key(&from_dir));
    let to_abs = to_file.canonicalize().unwrap_or_else(|_| crate::modules::key(to_file));
    let f_parts: Vec<_> = from_abs.components().collect();
    let t_parts: Vec<_> = to_abs.components().collect();
    let mut common = 0usize;
    while common < f_parts.len() && common < t_parts.len() && f_parts[common] == t_parts[common] {
        common += 1;
    }
    if common == 0 {
        return to_abs.to_string_lossy().replace('\\', "/");
    }
    let mut rel: Vec<String> = Vec::new();
    for c in &f_parts[common..] {
        if matches!(c, Component::Normal(_)) {
            rel.push("..".to_string());
        }
    }
    if rel.is_empty() {
        rel.push(".".to_string());
    }
    for c in &t_parts[common..] {
        rel.push(c.as_os_str().to_string_lossy().into_owned());
    }
    rel.join("/")
}

struct Target {
    main: Option<PathBuf>,
    include_main_tests: bool,
    test_files: Vec<PathBuf>,
    base_dir: PathBuf,
}

#[derive(Clone)]
struct Discovered {
    canonical: PathBuf,
    entry_file: PathBuf,
    display_file: String,
    name: String,
    line: u32,
}

fn collect_qwe_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        if p.is_dir() {
            collect_qwe_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("qwe")) {
            out.push(p);
        }
    }
}

fn is_under_tests_dir(file: &Path) -> Option<PathBuf> {
    let abs = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    for anc in abs.ancestors().skip(1) {
        if anc.file_name().and_then(|n| n.to_str()) == Some("tests") {
            if let Some(parent) = anc.parent() {
                let candidate = parent.join("main.qwe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            return None;
        }
    }
    None
}

fn resolve_target(arg: Option<&str>) -> Result<Target, String> {
    let path = PathBuf::from(arg.unwrap_or("."));
    if !path.exists() {
        return Err(format!("cannot find `{}`", path.display()));
    }
    if path.is_dir() {
        let main = path.join("main.qwe");
        if main.is_file() {
            let mut test_files = Vec::new();
            collect_qwe_files(&path.join("tests"), &mut test_files);
            return Ok(Target { main: Some(main), include_main_tests: true, test_files, base_dir: path });
        }
        let tests_sub = path.join("tests");
        if tests_sub.is_dir() {
            let mut test_files = Vec::new();
            collect_qwe_files(&tests_sub, &mut test_files);
            return Ok(Target { main: None, include_main_tests: false, test_files, base_dir: path });
        }
        let mut test_files = Vec::new();
        collect_qwe_files(&path, &mut test_files);
        if test_files.is_empty() {
            return Err(format!("no `main.qwe` or `.qwe` tests found in `{}`", path.display()));
        }
        let main = if path.file_name().and_then(|n| n.to_str()) == Some("tests") {
            path.parent().map(|p| p.join("main.qwe")).filter(|p| p.is_file())
        } else {
            None
        };
        let base_dir = main.as_ref().and_then(|m| m.parent()).unwrap_or(&path).to_path_buf();
        return Ok(Target { main, include_main_tests: false, test_files, base_dir });
    }
    if let Some(app_main) = is_under_tests_dir(&path) {
        let base_dir = app_main.parent().unwrap_or(Path::new(".")).to_path_buf();
        return Ok(Target { main: Some(app_main), include_main_tests: false, test_files: vec![path], base_dir });
    }
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
    let mut test_files = Vec::new();
    collect_qwe_files(&dir.join("tests"), &mut test_files);
    Ok(Target { main: Some(path), include_main_tests: true, test_files, base_dir: dir })
}

fn display_path(base: &Path, file: &Path) -> String {
    let base_canon = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    let file_canon = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    file_canon
        .strip_prefix(&base_canon)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file.display().to_string())
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", USAGE);
        return 0;
    }
    let mut target_arg: Option<String> = None;
    let mut filter: Option<String> = None;
    let mut policies: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if let Some(v) = a.strip_prefix("--filter=") {
            filter = Some(v.to_string());
        } else if matches!(a, "--filter" | "-k") {
            match args.get(i + 1) {
                Some(v) => {
                    filter = Some(v.clone());
                    i += 1;
                }
                None => {
                    eprintln!("quillo: `{}` needs a pattern", a);
                    return 2;
                }
            }
        } else if let Some(v) = a.strip_prefix("--policy=") {
            policies.push(PathBuf::from(v));
        } else if a == "--policy" {
            match args.get(i + 1) {
                Some(v) if !v.starts_with('-') => {
                    policies.push(PathBuf::from(v));
                    i += 1;
                }
                _ => {
                    eprintln!("quillo: `--policy` needs a policy file");
                    return 2;
                }
            }
        } else if a.starts_with('-') {
            eprintln!("quillo: unknown option `{}` for `test` (run `quillo test --help`)", a);
            return 2;
        } else if target_arg.is_none() {
            target_arg = Some(a.to_string());
        } else if filter.is_none() {
            filter = Some(a.to_string());
        } else {
            eprintln!("quillo: unexpected argument `{}` for `test`", a);
            return 2;
        }
        i += 1;
    }

    let target = match resolve_target(target_arg.as_deref()) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("quillo: {}", e);
            return 1;
        }
    };

    let policy_anchor = target
        .main
        .as_deref()
        .or_else(|| target.test_files.first().map(PathBuf::as_path))
        .unwrap_or(Path::new("main.qwe"));
    match crate::policy::load(policy_anchor, &policies) {
        Ok(p) => crate::policy::set(p),
        Err(e) => {
            eprintln!("quillo: {}", e);
            return 2;
        }
    }

    let opts = check::Options { strict_null: false, css: false, ..check::Options::plain() };
    let mut seen: HashSet<(PathBuf, u32, String)> = HashSet::new();
    let mut seen_diags: HashSet<(PathBuf, u32, String)> = HashSet::new();
    let mut cases: Vec<Discovered> = Vec::new();
    let mut had_errors = false;

    if let Some(main) = &target.main {
        let a = check::check_file_opts(main, Default::default(), opts.clone());
        for d in &a.diagnostics {
            if seen_diags.insert((crate::modules::key(Path::new(&d.file)), d.line, d.message.clone())) {
                eprintln!("{}", d);
            }
        }
        if a.errors().count() > 0 {
            had_errors = true;
        }
        if target.include_main_tests {
            for t in &a.tests {
                let canon = crate::modules::key(Path::new(&t.file));
                if seen.insert((canon.clone(), t.line, t.name.clone())) {
                    cases.push(Discovered {
                        canonical: canon,
                        entry_file: main.clone(),
                        display_file: display_path(&target.base_dir, Path::new(&t.file)),
                        name: t.name.clone(),
                        line: t.line,
                    });
                }
            }
        } else {
            for t in &a.tests {
                seen.insert((crate::modules::key(Path::new(&t.file)), t.line, t.name.clone()));
            }
        }
    }

    for tf in &target.test_files {
        let a = check::check_test_file_opts(target.main.as_deref(), tf, Default::default(), opts.clone());
        for d in &a.diagnostics {
            if seen_diags.insert((crate::modules::key(Path::new(&d.file)), d.line, d.message.clone())) {
                eprintln!("{}", d);
            }
        }
        if a.errors().count() > 0 {
            had_errors = true;
        }
        for t in &a.tests {
            let canon = crate::modules::key(Path::new(&t.file));
            if seen.insert((canon.clone(), t.line, t.name.clone())) {
                cases.push(Discovered {
                    canonical: canon,
                    entry_file: tf.clone(),
                    display_file: display_path(&target.base_dir, Path::new(&t.file)),
                    name: t.name.clone(),
                    line: t.line,
                });
            }
        }
    }

    if had_errors {
        return 1;
    }

    let selected: Vec<Discovered> = match &filter {
        Some(pat) => cases
            .into_iter()
            .filter(|c| c.name.contains(pat.as_str()) || c.display_file.contains(pat.as_str()))
            .collect(),
        None => cases,
    };

    if selected.is_empty() {
        if let Some(pat) = &filter {
            println!("0 tests matched `{}`", pat);
        } else {
            println!("0 tests found");
        }
        return 0;
    }

    let mut passed = 0usize;
    let mut failed = 0usize;
    for case in &selected {
        let label = format!("{} :: {}", case.display_file, case.name);
        let mut interp = Interp::new_for_test(&target.base_dir);
        let load_res = check::with_test_prelude(target.main.as_deref(), &case.entry_file, || interp.load_file(&case.entry_file));
        if let Err(e) = load_res {
            failed += 1;
            println!("FAIL {}", label);
            println!("     {:#}", e);
            continue;
        }
        let found = interp
            .tests
            .iter()
            .find(|c| {
                c.def.name == case.name
                    && c.def.line == case.line
                    && c.def.file.as_deref().is_some_and(|f| crate::modules::key(Path::new(f)) == case.canonical)
            })
            .or_else(|| interp.tests.iter().find(|c| c.def.name == case.name && c.def.line == case.line))
            .cloned();
        let Some(closure) = found else {
            failed += 1;
            println!("FAIL {}", label);
            println!("     test `{}` did not load", case.name);
            continue;
        };
        match interp.run_test_case(&closure) {
            Ok(()) => {
                passed += 1;
                println!("ok   {}", label);
            }
            Err(msg) => {
                failed += 1;
                println!("FAIL {}", label);
                println!("     {}", msg);
            }
        }
    }

    println!("\ntest result: {}. {} passed; {} failed", if failed == 0 { "ok" } else { "FAILED" }, passed, failed);
    if failed == 0 { 0 } else { 1 }
}
