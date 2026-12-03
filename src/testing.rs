//! `quillo test`: discovers `test fn` cases and runs each in an isolated sandbox (`FEEDBACK106`).

use crate::check;
use crate::Interp;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

pub const USAGE: &str = "\
Run `test fn` tests in a Quillo program and its `tests/` folder:

usage:
  quillo test [<file.qwe|folder>] [--filter PATTERN] [--policy FILE] [--allow fs,env]
              [--timeout 60s] [--build]

Discovers every `test fn` in `<file.qwe>` (its `use`d files too) and any `.qwe`
files inside a `tests/` folder beside it, checks the program, and runs each
test in a fresh sandbox: in-memory SQLite, no live database or network, no
`write_file` (or other file writer), `env(...)` as if unset, the program's
policy and quillo.confirmed held as `quillo run` holds them.

options:
  --filter PATTERN   run only tests whose name or file matches PATTERN (`-k`)
  --policy FILE      narrow allowed effects/limits as in `quillo check`
  --allow LIST       also let tests write files (`fs`), read the environment
                     (`env`) or load paid packages (`packages`); comma-separated
  --timeout TIME     stop a test that runs longer (`500ms`, `30s`, `2m`; `0` for
                     no limit); default 60s
  --build            build and load the program's Rust plugins (`.qwer`);
                     without it a test neither builds nor loads any
  -h, --help         show this help";

/// What `--allow` lets tests do beyond the sandbox (FEEDBACK107.md, Q-1581 and Q-1597; branch
/// feedback107-109): write files, read the environment, load a paid package.
pub const ALLOW_FS: u8 = 1;
pub const ALLOW_ENV: u8 = 2;
pub const ALLOW_PACKAGES: u8 = 4;
static ALLOWED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether `quillo test` was given `--allow` for `what`.
pub fn allows(what: u8) -> bool {
    ALLOWED.load(std::sync::atomic::Ordering::Relaxed) & what != 0
}

/// `print` under `quillo test`: each line `shown`, after `PRINTED` (FEEDBACK107.md, Q-1592;
/// branch feedback107-109).
pub static PRINTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What each line a test prints begins with: never a line of the runner's own.
pub const PRINTED: &str = "  | ";
/// What each line of a failure's message begins with.
const SAID: &str = "     ";

/// The test running is past its `--timeout` (`Interp::test_deadline`): its steps stop (through
/// `httpd::OVER_TIME`, which every step looks at), its `sleep`, its SQL (`db::sqlite_progress`)
/// and its loops in machine code (`jit`, `jitloop`, at each round) (FEEDBACK107.md, Q-1597;
/// branch feedback107-109).
pub static TEST_STOPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The test met its deadline's stop (`stopped`): one that returned before it did is reported by
/// its own result, though the watchdog fired as it returned (found in the second review).
pub static STOP_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the test is past its deadline, noting that it met the stop.
#[inline]
pub fn stopped() -> bool {
    let now = TEST_STOPPED.load(std::sync::atomic::Ordering::SeqCst);
    if now {
        STOP_SEEN.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    now
}

/// This process is `quillo test`'s: machine code made in it looks at `TEST_STOPPED` each round of
/// a loop (`jit`, `jitloop`); made in any other process, it never does, and costs nothing more.
pub static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What a `sleep` past the deadline ends with; the runner says the timeout in its place.
pub const STOPPED: &str = "stopped: the test ran past its `--timeout`";

/// The effects a test has (`Interp::new_for_test`, and each handle on it, a local service's too):
/// `run_script`'s, not all but the network: `db`, `time` and `random`; `fs` for reading the
/// program's own files (a write needs `--allow fs`, `builtins::test_write`), and `env`, whose reads
/// give null without `--allow env` (`builtins::env_var`), so that a top level's `env("API_KEY") ??
/// "dev"` runs. Nothing else: no `run` (FEEDBACK107.md, Q-1581; branch feedback107-109).
pub fn effects() -> crate::ast::Effects {
    ["db", "time", "random", "fs", "env"].iter().fold(0, |m, e| m | crate::ast::effect_bit(e)) & crate::policy::ceiling()
}

/// The default `--timeout` (FEEDBACK107.md, Q-1597; branch feedback107-109).
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// How long a test past its deadline has to stop before the run ends with it.
const GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether a terminal does something with `c` other than show it: a control character (a tab
/// shows), a line or paragraph separator, an invisible format character, or one that turns the
/// direction of the text around it (FEEDBACK107.md, Q-1592; branch feedback107-109).
fn unseen(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
}

/// One line of the program's text as the runner prints it: what a terminal acts on escaped, as
/// a Quillo text writes it (`\r`, `\u{1b}`, `\u{202e}`).
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if unseen(c) => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// The program's text `s` as lines of the runner's output, each after `indent`: its own line
/// breaks kept as lines, everything else a terminal acts on escaped (`one_line`), so no line of
/// it can be read as the runner's (`test result: ok`) (FEEDBACK107.md, Q-1592; branch
/// feedback107-109).
pub fn shown(s: &str, indent: &str) -> String {
    let s = s.strip_suffix('\n').unwrap_or(s);
    s.split('\n').map(|l| format!("{}{}", indent, one_line(l.strip_suffix('\r').unwrap_or(l)))).collect::<Vec<_>>().join("\n")
}

/// `--timeout`'s time: `500ms`, `30s`, `2m`, or a number of seconds; `0` or `off` for none.
fn timeout_of(v: &str) -> Option<Option<std::time::Duration>> {
    if v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let (n, unit) = v.find(|c: char| !c.is_ascii_digit()).map_or((v, ""), |at| v.split_at(at));
    let n: u64 = n.parse().ok().filter(|n| *n > 0)?;
    let ms = n.checked_mul(match unit {
        "ms" => 1,
        "" | "s" => 1000,
        "m" => 60_000,
        _ => return None,
    })?;
    Some(Some(std::time::Duration::from_millis(ms)))
}

/// A time as `--timeout` is written: `2s`, `500ms`.
fn said_time(d: std::time::Duration) -> String {
    let ms = d.as_millis();
    if ms % 60_000 == 0 {
        format!("{}m", ms / 60_000)
    } else if ms % 1000 == 0 {
        format!("{}s", ms / 1000)
    } else {
        format!("{}ms", ms)
    }
}

/// Why `path`, which `quillo test` reads tests from, is not read: it is, or is under, a `tests`
/// folder that is a symbolic link, by whichever name it was given (`tests`, `tests/`,
/// `tests/o.qwe`, the folder beside `main.qwe`) (FEEDBACK107.md, Q-1596; branch feedback107-109).
fn linked_tests(path: &Path) -> Option<String> {
    // As given, without a trailing `/` (which would follow the link) or `.`; the nearest `tests`
    // alone, as `is_under_tests_dir` takes it: a folder of that name further up is not the tests'.
    let plain: PathBuf = path.components().filter(|c| !matches!(c, Component::CurDir)).collect();
    let at = plain.ancestors().find(|a| a.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("tests")))?;
    if !std::fs::symlink_metadata(at).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let to = std::fs::read_link(at).map_or_else(|_| "somewhere".to_string(), |t| t.display().to_string());
    Some(format!("{} is a symbolic link (to {}): `quillo test` runs tests only from a real `tests` folder in the program's", one_line(&at.display().to_string()), one_line(&to)))
}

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
    // The target itself, or the `tests` folder beside it (FEEDBACK107.md, Q-1596; branch
    // feedback107-109).
    let beside = if path.is_dir() { path.clone() } else { path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf() };
    if let Some(why) = linked_tests(&path).or_else(|| linked_tests(&beside.join("tests"))) {
        return Err(why);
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
    let mut allowed = 0u8;
    let mut timeout = Some(TIMEOUT);
    let mut build = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        // `--allow fs,env`, `--timeout 2s`, `--build` (FEEDBACK107.md, Q-1576, Q-1581 and Q-1597;
        // branch feedback107-109).
        if a == "--allow" || a.starts_with("--allow=") || a == "--timeout" || a.starts_with("--timeout=") {
            let (flag, v) = match a.split_once('=') {
                Some((f, v)) => (f, Some(v.to_string())),
                None => {
                    i += 1;
                    (a, args.get(i).filter(|v| !v.starts_with('-')).cloned())
                }
            };
            let Some(v) = v else {
                eprintln!("quillo: `{}` needs {}", flag, if flag == "--allow" { "what to allow: fs, env or packages" } else { "a time, like 30s" });
                return 2;
            };
            if flag == "--timeout" {
                match timeout_of(&v) {
                    Some(t) => timeout = t,
                    None => {
                        eprintln!("quillo: `--timeout {}` is not a time: write it as 500ms, 30s or 2m (0 for no limit)", one_line(&v));
                        return 2;
                    }
                }
            } else {
                for w in v.split(',').map(str::trim).filter(|w| !w.is_empty()) {
                    allowed |= match w {
                        "fs" => ALLOW_FS,
                        "env" => ALLOW_ENV,
                        "packages" => ALLOW_PACKAGES,
                        _ => {
                            eprintln!("quillo: `--allow {}`: tests can be allowed fs, env or packages (the network and live databases stay off)", one_line(w));
                            return 2;
                        }
                    };
                }
            }
        } else if a == "--build" {
            build = true;
        } else if let Some(v) = a.strip_prefix("--filter=") {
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

    RUNNING.store(true, std::sync::atomic::Ordering::Relaxed);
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
    // As `quillo run` takes it (`with_policy` in main.rs): `build = false` builds no plugin, the
    // policy's files and the settings beside the program are written by no test, and its limits
    // hold. And no plugin is built at all without `--build`: a build runs the crate's code, its
    // `build.rs` and its dependencies' (FEEDBACK107.md, Q-1576 and Q-1581; branch feedback107-109).
    let policy = match crate::policy::load(policy_anchor, &policies) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("quillo: {}", e);
            return 2;
        }
    };
    if !policy.build {
        crate::native::NO_BUILD.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if !build {
        crate::native::NONE_IN_TESTS.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    for f in &policy.files {
        crate::builtins::protect_named(f, crate::builtins::OWN_POLICY);
    }
    crate::builtins::protect_settings(&target.base_dir, None);
    policy.hold_limits();
    // The policy's `max_compute` narrows the deadline, as it narrows `--max-compute` (Q-1597).
    let limited_by_policy = policy.max_compute.is_some_and(|c| timeout.is_none_or(|t| c < t));
    if limited_by_policy {
        timeout = policy.max_compute;
    }
    crate::policy::set(policy);
    ALLOWED.store(allowed, std::sync::atomic::Ordering::Relaxed);
    // Held to its quillo.confirmed as `quillo run` holds it, the tests beside it as its main file,
    // and an unconfirmed Rust file stops the run (FEEDBACK107.md, Q-1577; branch feedback107-109).
    if let Some(main) = &target.main {
        crate::confirm::hold_as_main(&crate::confirm::dir_of(main), &target.test_files);
        if let Err(code) = crate::confirm::at_start(main, false) {
            return code;
        }
    }

    let opts = check::Options { strict_null: false, css: false, ..check::Options::plain() };
    let mut seen: HashSet<(PathBuf, u32, String)> = HashSet::new();
    let mut seen_diags: HashSet<(PathBuf, u32, String)> = HashSet::new();
    let mut cases: Vec<Discovered> = Vec::new();
    let mut had_errors = false;

    if let Some(main) = &target.main {
        let mut a = check::check_file_opts(main, Default::default(), opts.clone());
        // What its files reach, against the policy's hosts and its quillo.confirmed, as `quillo
        // check` says it (FEEDBACK107.md, Q-1577; branch feedback107-109).
        let reach = crate::confirm::for_check(main, &a.parsed);
        a.diagnostics.extend(reach);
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
    // What a test prints, shown as its own lines (Q-1592).
    PRINTING.store(true, std::sync::atomic::Ordering::Relaxed);
    let over = |t: std::time::Duration| {
        format!("timed out after {} ({})", said_time(t), if limited_by_policy { "the policy's max_compute; `--timeout` cannot raise it" } else { "`--timeout` sets the limit" })
    };
    for case in &selected {
        // Its name as one line, what a terminal acts on escaped (FEEDBACK107.md, Q-1592; branch
        // feedback107-109).
        let label = one_line(&format!("{} :: {}", case.display_file, case.name));
        let mut interp = Interp::new_for_test(&target.base_dir);
        // A deadline for the whole case, its program's top level as it loads too (Q-1597).
        let deadline = timeout.map(|t| {
            let said = format!("FAIL {}\n{}\n\ntest result: FAILED. {} passed; {} failed; the run stopped at a test that did not stop\n", label, shown(&format!("{}, and did not stop", over(t)), SAID), passed, failed + 1);
            Interp::test_deadline(t, GRACE, said)
        });
        let timed_out = |d: &Option<crate::interp::TestDeadline>| d.as_ref().is_some_and(|d| d.timed_out());
        let load_res = check::with_test_prelude(target.main.as_deref(), &case.entry_file, || interp.load_file(&case.entry_file));
        if let Err(e) = load_res {
            failed += 1;
            println!("FAIL {}", label);
            let msg = if timed_out(&deadline) { over(timeout.unwrap_or_default()) } else { format!("{:#}", e) };
            println!("{}", shown(&msg, SAID));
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
            println!("{}", shown(&format!("test `{}` did not load", case.name), SAID));
            continue;
        };
        let r = interp.run_test_case(&closure);
        // Stopped at its deadline, whatever it ended with: the stop is the failure; one that returned
        // as the watchdog fired, unstopped, is its own result (Q-1597).
        let r = if timed_out(&deadline) { Err(over(timeout.unwrap_or_default())) } else { r };
        drop(deadline);
        match r {
            Ok(()) => {
                passed += 1;
                println!("ok   {}", label);
            }
            Err(msg) => {
                failed += 1;
                println!("FAIL {}", label);
                println!("{}", shown(&msg, SAID));
            }
        }
    }
    PRINTING.store(false, std::sync::atomic::Ordering::Relaxed);

    println!("\ntest result: {}. {} passed; {} failed", if failed == 0 { "ok" } else { "FAILED" }, passed, failed);
    if failed == 0 { 0 } else { 1 }
}
