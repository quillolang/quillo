//! Self-contained executable packaging and startup (`quillo build --binary`).
//!
//! `quillo build main.qwe --binary` packs the shaken program, `.quillo/client/`,
//! target `.quillo/native/` libraries, `.qwep` dependencies, `quillo.policy`,
//! `app.toml`, and confirmed read assets into an executable section
//! (`__quillo_app`) inside a release runner using `libsui` (Mach-O, ELF, PE).
//!
//! At startup, [`maybe_run_embedded`] unpacks or verifies the payload into
//! `<exe_dir>/<exe_stem>.data/` (or `--data DIR`), creates `writes` folders
//! empty (`0o700`), preserves `data/` entries across upgrades (copy-if-missing),
//! and re-execs as `quillo run <data>/<main>` with `QUILLO_BINARY_CHILD` set.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::{DeflateDecoder, GzDecoder};
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ast::{Expr, Lit, Stmt, TPart};

pub const SECTION_NAME: &str = "__quillo_app";
pub const CHILD_ENV: &str = "QUILLO_BINARY_CHILD";
pub const RELEASE_URL_ENV: &str = "QUILLO_RELEASE_URL";
pub const CACHE_ENV: &str = "QUILLO_RUNNER_CACHE";

const DEFAULT_RELEASE_BASE: &str = "https://github.com/quillolang/quillo/releases/download";
const MAGIC: &[u8; 4] = b"QLB1";
const FORMAT_VERSION: u32 = 1;
const MARKER_SHA: &str = ".quillo-binary-sha256";
const MARKER_FILES: &str = ".quillo-binary-files";
const MAX_RUNNER_BYTES: u64 = 256 * 1024 * 1024;
const MAX_EXTRACT_FILES: usize = 32768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsKind {
    Linux,
    Macos,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetSpec {
    pub triple: &'static str,
    pub os: OsKind,
    pub lib_ext: &'static str,
    pub archive_ext: &'static str,
    pub exe_ext: &'static str,
}

pub const TARGETS: &[TargetSpec] = &[
    TargetSpec {
        triple: "x86_64-unknown-linux-gnu",
        os: OsKind::Linux,
        lib_ext: "so",
        archive_ext: "tar.gz",
        exe_ext: "",
    },
    TargetSpec {
        triple: "aarch64-unknown-linux-gnu",
        os: OsKind::Linux,
        lib_ext: "so",
        archive_ext: "tar.gz",
        exe_ext: "",
    },
    TargetSpec {
        triple: "aarch64-apple-darwin",
        os: OsKind::Macos,
        lib_ext: "dylib",
        archive_ext: "tar.gz",
        exe_ext: "",
    },
    TargetSpec {
        triple: "x86_64-apple-darwin",
        os: OsKind::Macos,
        lib_ext: "dylib",
        archive_ext: "tar.gz",
        exe_ext: "",
    },
    TargetSpec {
        triple: "x86_64-pc-windows-msvc",
        os: OsKind::Windows,
        lib_ext: "dll",
        archive_ext: "zip",
        exe_ext: ".exe",
    },
];

pub fn host_target() -> Option<TargetSpec> {
    let triple = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        _ => return None,
    };
    TARGETS.iter().copied().find(|t| t.triple == triple)
}

pub fn parse_target(spec: &str) -> Result<TargetSpec, String> {
    let norm = spec.trim().to_ascii_lowercase();
    let triple = match norm.as_str() {
        "x86_64-unknown-linux-gnu" | "linux-x86_64" | "linux-amd64" | "x86_64-linux" => {
            "x86_64-unknown-linux-gnu"
        }
        "aarch64-unknown-linux-gnu" | "linux-aarch64" | "linux-arm64" | "aarch64-linux" => {
            "aarch64-unknown-linux-gnu"
        }
        "aarch64-apple-darwin"
        | "macos-arm64"
        | "macos-aarch64"
        | "darwin-arm64"
        | "darwin-aarch64"
        | "mac-arm64" => "aarch64-apple-darwin",
        "x86_64-apple-darwin"
        | "macos-x86_64"
        | "macos-amd64"
        | "darwin-x86_64"
        | "mac-x86_64" => "x86_64-apple-darwin",
        "x86_64-pc-windows-msvc"
        | "windows-x86_64"
        | "windows-amd64"
        | "win-x86_64"
        | "x86_64-windows" => "x86_64-pc-windows-msvc",
        _ => {
            return Err(format!(
                "unknown --target `{}`; supported targets: linux-x86_64, linux-aarch64, macos-arm64, macos-x86_64, windows-x86_64",
                spec
            ));
        }
    };
    TARGETS
        .iter()
        .copied()
        .find(|t| t.triple == triple)
        .ok_or_else(|| format!("unsupported target {}", spec))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Code,
    Asset,
    Data,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryMeta {
    pub path: String,
    pub kind: EntryKind,
    pub sha256: String,
    pub len: u64,
    #[serde(default)]
    pub executable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PayloadMeta {
    pub format: u32,
    pub quillo_version: String,
    pub target: String,
    pub main: String,
    #[serde(default)]
    pub default_data: Option<String>,
    #[serde(default)]
    pub run_opts: Vec<String>,
    #[serde(default)]
    pub has_qwer: bool,
    pub archive_sha256: String,
    #[serde(default)]
    pub write_dirs: Vec<String>,
    pub entries: Vec<EntryMeta>,
}

pub struct BinaryBuildOptions {
    pub output: Option<PathBuf>,
    pub data_dir: Option<String>,
    pub target: Option<String>,
    pub run_opts: Vec<String>,
    pub has_client: bool,
}

fn sha256_hex(bytes: &[u8]) -> String {
    crate::crypto::hex(&Sha256::digest(bytes))
}

fn slash_rel(p: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("path `{}` must stay inside the program folder", p.display()));
            }
        }
    }
    if parts.is_empty() {
        return Err("empty relative path".into());
    }
    Ok(parts.join("/"))
}

fn is_env_secret_name(rel: &str) -> bool {
    let file = Path::new(rel)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    file == ".env" || file.starts_with(".env.") || file == "site.env"
}

fn is_data_rel(rel: &str) -> bool {
    rel == "data" || rel.starts_with("data/") || crate::mobile::is_data(Path::new(rel))
}

fn check_safe_file(root_canon: &Path, path: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let mut cur = root_canon.to_path_buf();
    for comp in Path::new(rel).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => {
                cur.push(part);
                let meta = fs::symlink_metadata(&cur)
                    .map_err(|e| format!("cannot read `{}`: {}", path.display(), e))?;
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "refusing symlink `{}` inside `--binary` package",
                        cur.display()
                    ));
                }
            }
            _ => {
                return Err(format!(
                    "refusing `{}`: path must remain inside `{}`",
                    path.display(),
                    root_canon.display()
                ));
            }
        }
    }
    let canon = fs::canonicalize(path)
        .map_err(|e| format!("cannot resolve `{}`: {}", path.display(), e))?;
    if !canon.starts_with(root_canon) {
        return Err(format!(
            "refusing `{}`: lies outside program folder `{}`",
            path.display(),
            root_canon.display()
        ));
    }
    let meta = fs::symlink_metadata(&canon)
        .map_err(|e| format!("cannot stat `{}`: {}", path.display(), e))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "refusing symlink `{}` inside `--binary` package",
            path.display()
        ));
    }
    if !meta.is_file() {
        return Err(format!("`{}` is not a regular file", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() > 1 {
            return Err(format!(
                "refusing hard-linked file `{}` (`nlink` = {}) inside `--binary` package",
                path.display(),
                meta.nlink()
            ));
        }
    }
    fs::read(&canon).map_err(|e| format!("cannot read `{}`: {}", path.display(), e))
}

fn is_fixed_str_expr(e: &Expr) -> bool {
    match e {
        Expr::Lit(Lit::Str(_)) => true,
        Expr::Template(parts) => parts.len() <= 1 && parts.iter().all(|p| matches!(p, TPart::Lit(_))),
        _ => false,
    }
}

fn callee_name(c: &Expr) -> String {
    match c {
        Expr::Ident(n, _) => n.as_str().to_string(),
        Expr::Field(o, f, _) => match &**o {
            Expr::Ident(m, _) => format!("{}.{}", m, f),
            _ => f.clone(),
        },
        _ => String::new(),
    }
}

fn dynamic_read_calls(stmts: &[Stmt]) -> Vec<(u32, String)> {
    let prod: Vec<Stmt>;
    let stmts = if stmts.iter().any(|s| matches!(s, Stmt::Fn(d) if d.test)) {
        prod = stmts.iter().filter(|s| !matches!(s, Stmt::Fn(d) if d.test)).cloned().collect();
        &prod
    } else {
        stmts
    };
    let mut out = Vec::new();
    let mut piped = std::collections::HashSet::<*const Expr>::new();
    crate::check::each_expr_of(stmts, &mut |e| match e {
        Expr::Pipe(lhs, rhs, _) => {
            if let Expr::Call(c, args, line) = &**rhs {
                piped.insert(&**rhs as *const Expr);
                let name = callee_name(c);
                if matches!(
                    name.as_str(),
                    "read_file" | "file" | "files" | "image.info" | "image.convert" | "check_program"
                ) && !is_fixed_str_expr(lhs)
                {
                    let _ = args;
                    out.push((*line, name));
                } else if (name == "db.migrate" || name.ends_with(".migrate") || name == "translations")
                    && !is_fixed_str_expr(lhs)
                {
                    out.push((*line, name));
                }
            }
        }
        Expr::Call(c, args, line) if !piped.contains(&(e as *const Expr)) => {
            let name = callee_name(c);
            let needs_check = match name.as_str() {
                "read_file" | "file" | "files" | "image.info" | "image.convert" | "check_program" => {
                    args.first().is_some_and(|a| !is_fixed_str_expr(a))
                }
                n if n == "db.migrate" || n.ends_with(".migrate") || n == "translations" => {
                    args.first().is_some_and(|a| !is_fixed_str_expr(a))
                }
                _ => false,
            };
            if needs_check {
                out.push((*line, name));
            }
        }
        _ => {}
    });
    out
}

fn path_covered_by_writes(rel: &str, write_patterns: &[String]) -> bool {
    let norm = crate::confirm::normal(rel);
    write_patterns.iter().any(|w| {
        let wn = crate::confirm::normal(w);
        if wn.ends_with('/') {
            norm == wn.trim_end_matches('/') || norm.starts_with(&wn)
        } else {
            norm == wn
        }
    })
}

fn collect_dir_files(
    root_canon: &Path,
    dir_abs: &Path,
    rel_prefix: &str,
    write_patterns: &[String],
    entries: &mut BTreeMap<String, (EntryKind, Vec<u8>, bool)>,
) -> Result<(), String> {
    let mut stack = vec![(dir_abs.to_path_buf(), rel_prefix.trim_end_matches('/').to_string())];
    while let Some((cur_abs, cur_rel)) = stack.pop() {
        let meta = fs::symlink_metadata(&cur_abs)
            .map_err(|e| format!("cannot inspect `{}`: {}", cur_abs.display(), e))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing symlink `{}` inside `--binary` package",
                cur_abs.display()
            ));
        }
        let rd = fs::read_dir(&cur_abs)
            .map_err(|e| format!("cannot read folder `{}`: {}", cur_abs.display(), e))?;
        let mut children: Vec<_> = rd.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
        children.sort_by_key(|e| e.file_name());
        for ent in children {
            let name = ent.file_name().to_string_lossy().into_owned();
            if name == ".git" || name == ".DS_Store" || name == "target" {
                continue;
            }
            let child_abs = ent.path();
            let child_rel = if cur_rel.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", cur_rel, name)
            };
            if is_env_secret_name(&child_rel) {
                continue;
            }
            let ft = ent.file_type().map_err(|e| e.to_string())?;
            if ft.is_symlink() {
                return Err(format!(
                    "refusing symlink `{}` inside `--binary` package",
                    child_abs.display()
                ));
            }
            let in_data = is_data_rel(&child_rel);
            if !in_data && path_covered_by_writes(&child_rel, write_patterns) {
                continue;
            }
            if ft.is_dir() {
                stack.push((child_abs, child_rel));
            } else if ft.is_file() {
                let bytes = check_safe_file(root_canon, &child_abs, &child_rel)?;
                let kind = if in_data { EntryKind::Data } else { EntryKind::Asset };
                entries.insert(child_rel, (kind, bytes, false));
            }
        }
    }
    Ok(())
}

fn validate_ref_path(root: &Path, root_canon: &Path, item: &str) -> Result<Option<(PathBuf, String)>, String> {
    let trimmed = item.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Err(format!("refusing whole-folder path `{}` in binary assets", item));
    }
    if Path::new(trimmed).is_absolute()
        || Path::new(trimmed)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(format!(
            "refusing asset path `{}` outside the program folder `{}`",
            item,
            root.display()
        ));
    }
    let abs = root.join(trimmed);
    let Ok(meta) = fs::symlink_metadata(&abs) else {
        return Ok(None);
    };
    if meta.file_type().is_symlink() {
        return Err(format!("refusing symlink `{}`", abs.display()));
    }
    let canon = fs::canonicalize(&abs).map_err(|e| format!("{}: {}", abs.display(), e))?;
    if !canon.starts_with(root_canon) {
        return Err(format!(
            "refusing `{}` outside the program folder `{}`",
            abs.display(),
            root.display()
        ));
    }
    let rel = slash_rel(canon.strip_prefix(root_canon).unwrap_or(Path::new(trimmed)))?;
    Ok(Some((canon, rel)))
}

fn collect_confirmed_and_assets(
    main: &Path,
    dir: &Path,
    root_canon: &Path,
    target: TargetSpec,
    has_client: bool,
    write_dirs_out: &mut BTreeSet<String>,
    entries: &mut BTreeMap<String, (EntryKind, Vec<u8>, bool)>,
) -> Result<(String, bool), String> {
    let main_canon = fs::canonicalize(main)
        .map_err(|e| format!("cannot resolve `{}`: {}", main.display(), e))?;
    if !main_canon.starts_with(root_canon) {
        return Err(format!(
            "main file `{}` must lie inside `{}`",
            main.display(),
            dir.display()
        ));
    }
    let main_rel = slash_rel(
        main_canon
            .strip_prefix(root_canon)
            .map_err(|_| "main file must be inside project folder".to_string())?,
    )?;

    // Track dynamic read calls and reachable .qwe / .qwer / .qwep files.
    let mut dynamic_by_file: BTreeMap<String, Vec<(u32, String)>> = BTreeMap::new();
    let mut qwep_refs: Vec<String> = Vec::new();
    let mut qwer_files: Vec<PathBuf> = Vec::new();
    crate::native::walk_program(main, &mut |file_path, stmts| {
        let name = crate::confirm::name_from(dir, file_path);
        let dyn_calls = dynamic_read_calls(stmts);
        if !dyn_calls.is_empty() {
            dynamic_by_file.insert(name, dyn_calls);
        }
        for st in stmts {
            if let Stmt::Use(u, ..) = st {
                if u.to_ascii_lowercase().ends_with(".qwep") {
                    qwep_refs.push(u.clone());
                }
            }
        }
    })?;

    // Check every .qwe / .qwer reachable file and reject files outside root or symlink/hardlink.
    let scan = crate::confirm::scan(main);
    let conf_path = dir.join(crate::confirm::FILE);
    let conf = crate::confirm::read(&conf_path)?;

    if !dynamic_by_file.is_empty() {
        let Some(ref conf_map) = conf else {
            let (file, calls) = dynamic_by_file.iter().next().unwrap();
            let (line, call) = &calls[0];
            return Err(format!(
                "{}:{}: `{}` builds a path at run time; confirm it in `quillo.confirmed` (`quillo confirm`) before `quillo build --binary`",
                file, line, call
            ));
        };
        for (file, calls) in &dynamic_by_file {
            let has_confirmed_files = conf_map
                .get(file)
                .is_some_and(|b| !b.files.is_empty() || !b.writes.is_empty());
            if !has_confirmed_files {
                let (line, call) = &calls[0];
                return Err(format!(
                    "{}:{}: `{}` builds a path at run time and `{}` has no confirmed paths in `quillo.confirmed` (`quillo confirm`)",
                    file, line, call, file
                ));
            }
        }
    }

    if let Some(ref conf_map) = conf {
        let missing = crate::confirm::missing(&scan, conf_map);
        let unconfirmed_files: Vec<_> = missing
            .into_iter()
            .filter(|m| m.kind == "files" || m.kind == "sha256")
            .collect();
        if !unconfirmed_files.is_empty() {
            let m = &unconfirmed_files[0];
            return Err(format!(
                "{}: `{}` (`{}`) is not confirmed in `quillo.confirmed`; run `quillo confirm` before `quillo build --binary`",
                m.file, m.item, m.kind
            ));
        }
    }

    // Collect every scanned .qwe / .qwer file.
    for rel_name in scan.files.keys() {
        if rel_name.starts_with("..") || Path::new(rel_name).is_absolute() {
            return Err(format!(
                "refusing `{}`: imported file lies outside `{}`",
                rel_name,
                dir.display()
            ));
        }
        let abs = dir.join(rel_name);
        if abs.exists() {
            let bytes = check_safe_file(root_canon, &abs, rel_name)?;
            if crate::native::is_rust(rel_name) {
                qwer_files.push(abs);
            }
            entries.insert(rel_name.clone(), (EntryKind::Code, bytes, false));
        }
    }

    // Ensure main file is present even if scan didn't insert it.
    if !entries.contains_key(&main_rel) {
        let bytes = check_safe_file(root_canon, &main_canon, &main_rel)?;
        entries.insert(main_rel.clone(), (EntryKind::Code, bytes, false));
    }

    // Collect referenced .qwep packages and quillo.lock.
    for qp in qwep_refs {
        if let Some((canon, rel)) = validate_ref_path(dir, root_canon, &qp)? {
            let bytes = check_safe_file(root_canon, &canon, &rel)?;
            entries.insert(rel, (EntryKind::Code, bytes, false));
        }
    }
    for optional in ["quillo.lock", "quillo.policy", crate::confirm::FILE, crate::pwa::FILE] {
        let p = dir.join(optional);
        if fs::symlink_metadata(&p).is_ok() {
            let bytes = check_safe_file(root_canon, &p, optional)?;
            entries.insert(optional.to_string(), (EntryKind::Code, bytes, false));
        }
    }

    if let Some(Ok(app)) = crate::pwa::AppToml::read(dir) {
        if let Some(icon) = app
            .entries
            .iter()
            .rev()
            .find(|e| e.key == "icon")
            .map(|e| e.value.trim())
            .filter(|s| !s.is_empty())
        {
            if let Some((canon, rel)) = validate_ref_path(dir, root_canon, icon)? {
                let bytes = check_safe_file(root_canon, &canon, &rel)?;
                entries.insert(rel, (EntryKind::Asset, bytes, false));
            }
        }
    }

    // Gather all write patterns (excluded from code/asset and created empty 0o700 at unpack).
    let mut write_patterns: Vec<String> = Vec::new();
    let mut file_patterns: Vec<String> = Vec::new();
    for block in scan.files.values() {
        write_patterns.extend(block.writes.keys().cloned());
        file_patterns.extend(block.files.keys().cloned());
    }
    if let Some(ref conf_map) = conf {
        for (file, block) in conf_map {
            if scan.files.contains_key(file) {
                write_patterns.extend(block.writes.keys().cloned());
                file_patterns.extend(block.files.keys().cloned());
            }
        }
    }

    for wp in &write_patterns {
        let trimmed = wp.trim();
        if trimmed.is_empty() || trimmed == "." || trimmed == ":memory:" {
            continue;
        }
        if Path::new(trimmed).is_absolute()
            || Path::new(trimmed)
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(format!(
                "refusing write path `{}` outside the program folder `{}`",
                trimmed,
                dir.display()
            ));
        }
        let dir_part = if trimmed.ends_with('/') {
            trimmed.trim_end_matches('/').to_string()
        } else {
            Path::new(trimmed)
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default()
        };
        if !dir_part.is_empty() {
            write_dirs_out.insert(dir_part.clone());
        }
        // If write path lives inside `data/`, preserve any shipped seed files as `Data` (copy-if-missing).
        if is_data_rel(trimmed) {
            if let Some((canon, rel)) = validate_ref_path(dir, root_canon, trimmed)? {
                if canon.is_dir() {
                    collect_dir_files(root_canon, &canon, &rel, &[], entries)?;
                } else if canon.is_file() {
                    let bytes = check_safe_file(root_canon, &canon, &rel)?;
                    entries.insert(rel, (EntryKind::Data, bytes, false));
                }
            }
        }
    }

    for fp in &file_patterns {
        if fp.contains('*') {
            return Err(format!(
                "wildcard path `{}` in `quillo.confirmed` cannot be packed automatically for `--binary`; list concrete folders or files",
                fp
            ));
        }
        let Some((canon, rel)) = validate_ref_path(dir, root_canon, fp)? else {
            continue;
        };
        if is_env_secret_name(&rel) {
            continue;
        }
        if !is_data_rel(&rel) && path_covered_by_writes(&rel, &write_patterns) {
            continue;
        }
        if canon.is_dir() {
            collect_dir_files(root_canon, &canon, &rel, &write_patterns, entries)?;
        } else if canon.is_file() {
            let bytes = check_safe_file(root_canon, &canon, &rel)?;
            let kind = if is_data_rel(&rel) {
                EntryKind::Data
            } else {
                EntryKind::Asset
            };
            entries.insert(rel, (kind, bytes, false));
        }
    }

    // If `data/` exists directly under the project folder and wasn't explicitly scanned yet, pack its non-secret files as Data (copy-if-missing) ONLY if referenced by files/writes.
    // Pack `.quillo/client/` when client artifacts were built.
    if has_client {
        let client_dir = dir.join(".quillo").join("client");
        if client_dir.is_dir() {
            collect_dir_files(root_canon, &client_dir, ".quillo/client", &[], entries)?;
        }
    }

    // Pack `.qwer` compiled libraries + `.quillo/plugins.lock` for the chosen target.
    let has_qwer = !qwer_files.is_empty();
    if has_qwer {
        let is_host = host_target().is_some_and(|h| h == target);
        if is_host {
            let lock_path = dir.join(".quillo").join("plugins.lock");
            if lock_path.is_file() {
                let bytes = check_safe_file(root_canon, &lock_path, ".quillo/plugins.lock")?;
                entries.insert(".quillo/plugins.lock".into(), (EntryKind::Code, bytes, false));
            }
            let native_dir = dir.join(".quillo").join("native");
            if native_dir.is_dir() {
                let mut found_lib = false;
                for ent in fs::read_dir(&native_dir)
                    .map_err(|e| format!("cannot read `{}`: {}", native_dir.display(), e))?
                {
                    let ent = ent.map_err(|e| e.to_string())?;
                    let p = ent.path();
                    if p.extension().and_then(|e| e.to_str()) == Some(target.lib_ext) {
                        let name = ent.file_name().to_string_lossy().into_owned();
                        let rel = format!(".quillo/native/{}", name);
                        let bytes = check_safe_file(root_canon, &p, &rel)?;
                        entries.insert(rel, (EntryKind::Code, bytes, true));
                        found_lib = true;
                    }
                }
                if !found_lib {
                    return Err(format!(
                        "missing compiled `.{}` library in `.quillo/native/` for `{}`",
                        target.lib_ext, target.triple
                    ));
                }
            }
        } else {
            let target_native = dir.join(".quillo").join("native").join(target.triple);
            let target_lock = target_native.join("plugins.lock");
            if !target_native.is_dir() {
                return Err(format!(
                    "this program uses `.qwer` plugins and cannot cross-compile Rust for `{}`; build on `{}` and copy `.quillo/native/*` and `plugins.lock` into `.quillo/native/{}/`",
                    target.triple, target.triple, target.triple
                ));
            }
            if target_lock.is_file() {
                let rel_src = format!(".quillo/native/{}/plugins.lock", target.triple);
                let bytes = check_safe_file(root_canon, &target_lock, &rel_src)?;
                entries.insert(".quillo/plugins.lock".into(), (EntryKind::Code, bytes, false));
            }
            let mut found_lib = false;
            for ent in fs::read_dir(&target_native)
                .map_err(|e| format!("cannot read `{}`: {}", target_native.display(), e))?
            {
                let ent = ent.map_err(|e| e.to_string())?;
                let p = ent.path();
                if p.extension().and_then(|e| e.to_str()) == Some(target.lib_ext) {
                    let name = ent.file_name().to_string_lossy().into_owned();
                    let rel_src = format!(".quillo/native/{}/{}", target.triple, name);
                    let bytes = check_safe_file(root_canon, &p, &rel_src)?;
                    entries.insert(
                        format!(".quillo/native/{}", name),
                        (EntryKind::Code, bytes, true),
                    );
                    found_lib = true;
                }
            }
            if !found_lib {
                return Err(format!(
                    "missing `.{}` plugin libraries in `.quillo/native/{}/`",
                    target.lib_ext, target.triple
                ));
            }
        }
    }

    Ok((main_rel, has_qwer))
}

fn check_program_copy(main: &Path, label: &str) -> Result<(), String> {
    let mut analysis = crate::check::check_file_opts(main, HashMap::new(), crate::check::Options::plain());
    let reach = crate::confirm::for_check(main, &analysis.parsed);
    analysis.diagnostics.extend(reach);
    let mut msgs = Vec::new();
    for d in &analysis.diagnostics {
        eprintln!("{}", d);
        if d.severity == crate::check::Severity::Error {
            msgs.push(d.to_string());
        }
    }
    if !msgs.is_empty() {
        return Err(format!(
            "`quillo check` failed on {} copy ({} error(s))",
            label,
            msgs.len()
        ));
    }
    Ok(())
}

fn make_staging_dir() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for n in 0..128u32 {
        let cand = base.join(format!("quillo-binary-stage-{}-{}", pid, n));
        let res = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&cand)
            }
            #[cfg(not(unix))]
            {
                fs::DirBuilder::new().create(&cand)
            }
        };
        if res.is_ok() {
            return Ok(cand);
        }
    }
    Err("could not create staging directory for `quillo build --binary`".into())
}

struct StagingCleanup(PathBuf);
impl Drop for StagingCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pack_payload(
    meta: &PayloadMeta,
    raw_concat: &[u8],
) -> Result<Vec<u8>, String> {
    let meta_json = serde_json::to_vec(meta).map_err(|e| e.to_string())?;
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(raw_concat).map_err(|e| e.to_string())?;
    let compressed = gz.finish().map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(4 + 4 + meta_json.len() + compressed.len());
    out.extend_from_slice(MAGIC);
    let meta_len = u32::try_from(meta_json.len()).map_err(|_| "payload metadata too large")?;
    out.extend_from_slice(&meta_len.to_be_bytes());
    out.extend_from_slice(&meta_json);
    out.extend_from_slice(&compressed);
    Ok(out)
}

fn parse_payload_header(raw: &[u8]) -> Result<(PayloadMeta, &[u8]), String> {
    if raw.len() < 8 || &raw[..4] != MAGIC {
        return Err("invalid embedded payload header".into());
    }
    let meta_len = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let end = 8usize
        .checked_add(meta_len)
        .ok_or_else(|| "corrupt embedded payload size".to_string())?;
    if end > raw.len() {
        return Err("truncated embedded payload metadata".into());
    }
    let meta: PayloadMeta = serde_json::from_slice(&raw[8..end])
        .map_err(|e| format!("corrupt embedded payload metadata: {}", e))?;
    if meta.format != FORMAT_VERSION {
        return Err(format!("unsupported embedded payload format v{}", meta.format));
    }
    Ok((meta, &raw[end..]))
}

fn decompress_entries<'a>(meta: &'a PayloadMeta, compressed: &[u8]) -> Result<Vec<(&'a EntryMeta, Vec<u8>)>, String> {
    let total: usize = meta
        .entries
        .iter()
        .try_fold(0usize, |acc, e| acc.checked_add(usize::try_from(e.len).ok()?))
        .ok_or_else(|| "embedded payload size overflow".to_string())?;
    let mut raw = Vec::with_capacity(total.min(64 * 1024 * 1024));
    let mut dec = GzDecoder::new(compressed);
    dec.read_to_end(&mut raw)
        .map_err(|e| format!("failed to decompress embedded payload: {}", e))?;
    if raw.len() != total {
        return Err("embedded payload size mismatch".into());
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(meta.entries.len());
    for ent in &meta.entries {
        let len = ent.len as usize;
        let slice = raw[cursor..cursor + len].to_vec();
        cursor += len;
        if sha256_hex(&slice) != ent.sha256 {
            return Err(format!("corrupt embedded entry `{}`", ent.path));
        }
        out.push((ent, slice));
    }
    Ok(out)
}

fn is_elf_bytes(b: &[u8]) -> bool {
    b.starts_with(b"\x7fELF")
}

fn is_macho_bytes(b: &[u8]) -> bool {
    b.len() >= 4
        && matches!(
            [b[0], b[1], b[2], b[3]],
            [0xcf, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xce, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xce]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        )
}

fn is_pe_bytes(b: &[u8]) -> bool {
    b.starts_with(b"MZ")
}

pub fn inject_section(runner_bytes: Vec<u8>, payload: Vec<u8>, target: TargetSpec) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(runner_bytes.len() + payload.len() + 65536);
    match target.os {
        OsKind::Macos => {
            if !is_macho_bytes(&runner_bytes) {
                return Err(format!("runner for `{}` is not a Mach-O executable", target.triple));
            }
            libsui::Macho::from(runner_bytes)
                .map_err(|e| format!("Mach-O parse error: {}", e))?
                .write_section(SECTION_NAME, payload)
                .map_err(|e| format!("Mach-O write_section error: {}", e))?
                .build_and_sign(&mut out)
                .map_err(|e| format!("Mach-O build_and_sign error: {}", e))?;
        }
        OsKind::Linux => {
            if !is_elf_bytes(&runner_bytes) {
                return Err(format!("runner for `{}` is not an ELF executable", target.triple));
            }
            libsui::Elf::new(&runner_bytes)
                .append(SECTION_NAME, &payload, &mut out)
                .map_err(|e| format!("ELF append error: {}", e))?;
        }
        OsKind::Windows => {
            if !is_pe_bytes(&runner_bytes) {
                return Err(format!("runner for `{}` is not a PE executable", target.triple));
            }
            libsui::PortableExecutable::from(&runner_bytes)
                .map_err(|e| format!("PE parse error: {}", e))?
                .write_resource(SECTION_NAME, payload)
                .map_err(|e| format!("PE write_resource error: {}", e))?
                .build(&mut out)
                .map_err(|e| format!("PE build error: {}", e))?;
        }
    }
    Ok(out)
}

fn runner_cache_root() -> Result<PathBuf, String> {
    if let Some(override_dir) = std::env::var_os(CACHE_ENV) {
        return Ok(PathBuf::from(override_dir));
    }
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
        return Ok(PathBuf::from(xdg).join("quillo").join("runners"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Ok(PathBuf::from(home).join(".cache").join("quillo").join("runners"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return Ok(PathBuf::from(local).join("quillo").join("runners"));
    }
    Err("cannot locate cache folder (set HOME, XDG_CACHE_HOME, or QUILLO_RUNNER_CACHE)".into())
}

fn verify_target_magic(bytes: &[u8], target: TargetSpec) -> bool {
    match target.os {
        OsKind::Linux => is_elf_bytes(bytes),
        OsKind::Macos => is_macho_bytes(bytes),
        OsKind::Windows => is_pe_bytes(bytes),
    }
}

fn extract_tar_gz_runner(bytes: &[u8], target: TargetSpec) -> Result<Vec<u8>, String> {
    let mut gz = GzDecoder::new(bytes);
    let mut tar_bytes = Vec::new();
    gz.by_ref()
        .take(MAX_RUNNER_BYTES + 1)
        .read_to_end(&mut tar_bytes)
        .map_err(|e| format!("failed to gunzip runner archive: {}", e))?;
    let want_name = format!("quillo{}", target.exe_ext);
    let mut pos = 0usize;
    let mut long_name: Option<String> = None;
    while pos + 512 <= tar_bytes.len() {
        let hdr = &tar_bytes[pos..pos + 512];
        pos += 512;
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let size_str = std::str::from_utf8(&hdr[124..136])
            .unwrap_or("")
            .trim_matches(|c: char| c == '\0' || c == ' ');
        let size = usize::from_str_radix(size_str, 8)
            .map_err(|_| "corrupt tar entry size in runner archive".to_string())?;
        let typeflag = hdr[156];
        let raw_name = std::str::from_utf8(&hdr[0..100])
            .unwrap_or("")
            .trim_end_matches('\0');
        let prefix = std::str::from_utf8(&hdr[345..500])
            .unwrap_or("")
            .trim_end_matches('\0');
        let name = if let Some(ln) = long_name.take() {
            ln
        } else if !prefix.is_empty() {
            format!("{}/{}", prefix, raw_name)
        } else {
            raw_name.to_string()
        };
        let end = pos
            .checked_add(size)
            .ok_or_else(|| "tar entry overflow".to_string())?;
        if end > tar_bytes.len() {
            return Err("truncated tar archive in runner download".into());
        }
        if typeflag == b'L' {
            let s = std::str::from_utf8(&tar_bytes[pos..end])
                .unwrap_or("")
                .trim_end_matches('\0')
                .to_string();
            long_name = Some(s);
        } else if (typeflag == 0 || typeflag == b'0')
            && Path::new(&name)
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == want_name)
        {
            return Ok(tar_bytes[pos..end].to_vec());
        }
        let padded = (size + 511) & !511;
        pos = pos
            .checked_add(padded)
            .ok_or_else(|| "tar offset overflow".to_string())?;
    }
    Err(format!("runner `{}` not found inside archive", want_name))
}

fn extract_zip_runner(bytes: &[u8], target: TargetSpec) -> Result<Vec<u8>, String> {
    let want_name = format!("quillo{}", target.exe_ext);
    let min_eocd = bytes.len().saturating_sub(65557);
    let mut eocd = None;
    let mut idx = bytes.len().saturating_sub(22);
    loop {
        if idx + 22 <= bytes.len() && &bytes[idx..idx + 4] == b"PK\x05\x06" {
            eocd = Some(idx);
            break;
        }
        if idx <= min_eocd {
            break;
        }
        idx -= 1;
    }
    let eocd = eocd.ok_or_else(|| "invalid zip archive (missing EOCD)".to_string())?;
    let total_entries = u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]) as usize;
    let cd_offset =
        u32::from_le_bytes([bytes[eocd + 16], bytes[eocd + 17], bytes[eocd + 18], bytes[eocd + 19]])
            as usize;
    let mut pos = cd_offset;
    for _ in 0..total_entries {
        if pos + 46 > bytes.len() || &bytes[pos..pos + 4] != b"PK\x01\x02" {
            return Err("corrupt zip central directory".into());
        }
        let method = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 20],
            bytes[pos + 21],
            bytes[pos + 22],
            bytes[pos + 23],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 30], bytes[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[pos + 32], bytes[pos + 33]]) as usize;
        let lfh_offset = u32::from_le_bytes([
            bytes[pos + 42],
            bytes[pos + 43],
            bytes[pos + 44],
            bytes[pos + 45],
        ]) as usize;
        let name_start = pos + 46;
        let name_end = name_start + name_len;
        if name_end + extra_len + comment_len > bytes.len() {
            return Err("truncated zip central directory entry".into());
        }
        let name = std::str::from_utf8(&bytes[name_start..name_end]).unwrap_or("");
        pos = name_end + extra_len + comment_len;
        if Path::new(name)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == want_name)
        {
            if lfh_offset + 30 > bytes.len() || &bytes[lfh_offset..lfh_offset + 4] != b"PK\x03\x04" {
                return Err("corrupt zip local header".into());
            }
            let lf_name = u16::from_le_bytes([bytes[lfh_offset + 26], bytes[lfh_offset + 27]]) as usize;
            let lf_extra =
                u16::from_le_bytes([bytes[lfh_offset + 28], bytes[lfh_offset + 29]]) as usize;
            let data_start = lfh_offset + 30 + lf_name + lf_extra;
            let data_end = data_start
                .checked_add(comp_size)
                .ok_or_else(|| "zip data size overflow".to_string())?;
            if data_end > bytes.len() {
                return Err("truncated zip entry data".into());
            }
            let comp = &bytes[data_start..data_end];
            return match method {
                0 => Ok(comp.to_vec()),
                8 => {
                    let mut out = Vec::new();
                    let d = DeflateDecoder::new(comp);
                    d.take(MAX_RUNNER_BYTES + 1)
                        .read_to_end(&mut out)
                        .map_err(|e| format!("failed to inflate zip runner: {}", e))?;
                    Ok(out)
                }
                _ => Err(format!("unsupported zip compression method {}", method)),
            };
        }
    }
    Err(format!("runner `{}` not found inside zip archive", want_name))
}

fn obtain_runner(target: TargetSpec) -> Result<Vec<u8>, String> {
    if host_target().is_some_and(|h| h == target) {
        let exe = std::env::current_exe()
            .map_err(|e| format!("cannot locate current quillo binary: {}", e))?;
        let bytes = fs::read(&exe)
            .map_err(|e| format!("cannot read `{}`: {}", exe.display(), e))?;
        if libsui::find_section(SECTION_NAME).ok().flatten().is_some() {
            return Err("cannot use an embedded binary as a runner for another build".into());
        }
        return Ok(bytes);
    }

    let version = env!("CARGO_PKG_VERSION");
    let cache_root = runner_cache_root()?;
    let target_dir = cache_root.join(version).join(target.triple);
    let bin_name = format!("quillo{}", target.exe_ext);
    let cached_bin = target_dir.join(&bin_name);
    let cached_sha = target_dir.join(format!("{}.sha256", bin_name));

    if cached_bin.is_file() && cached_sha.is_file() {
        let expected = fs::read_to_string(&cached_sha)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let bytes = fs::read(&cached_bin)
            .map_err(|e| format!("cannot read cached runner `{}`: {}", cached_bin.display(), e))?;
        if expected.len() == 64 && sha256_hex(&bytes) == expected && verify_target_magic(&bytes, target) {
            return Ok(bytes);
        }
    }

    let asset = format!("quillo-v{}-{}.{}", version, target.triple, target.archive_ext);
    let base = match std::env::var(RELEASE_URL_ENV) {
        Ok(u) if !u.trim().is_empty() => u.trim().trim_end_matches('/').to_string(),
        _ => format!("{}/v{}", DEFAULT_RELEASE_BASE, version),
    };
    let archive_url = format!("{}/{}", base, asset);
    let sha_url = format!("{}/{}.sha256", base, asset);

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(120))
        .user_agent(concat!("quillo/", env!("CARGO_PKG_VERSION"), " (binary-runner)"))
        .build();

    let sha_resp = agent.get(&sha_url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("downloading {}: HTTP {}", sha_url, code),
        e => format!("downloading {}: {}", sha_url, e),
    })?;
    let mut sha_text = String::new();
    sha_resp
        .into_reader()
        .take(4096)
        .read_to_string(&mut sha_text)
        .map_err(|e| format!("reading {}: {}", sha_url, e))?;
    let expected_archive_sha = sha_text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if expected_archive_sha.len() != 64
        || !expected_archive_sha
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
    {
        return Err(format!("invalid checksum file at {}", sha_url));
    }

    let arch_resp = agent.get(&archive_url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("downloading {}: HTTP {}", archive_url, code),
        e => format!("downloading {}: {}", archive_url, e),
    })?;
    let mut archive_bytes = Vec::new();
    arch_resp
        .into_reader()
        .take(MAX_RUNNER_BYTES + 1)
        .read_to_end(&mut archive_bytes)
        .map_err(|e| format!("reading {}: {}", archive_url, e))?;
    if archive_bytes.len() as u64 > MAX_RUNNER_BYTES {
        return Err(format!("{} exceeds runner size limit", archive_url));
    }
    let actual_sha = sha256_hex(&archive_bytes);
    if actual_sha != expected_archive_sha {
        return Err(format!(
            "SHA-256 mismatch for {}: expected {}, got {}",
            asset, expected_archive_sha, actual_sha
        ));
    }

    let runner = if target.archive_ext == "zip" {
        extract_zip_runner(&archive_bytes, target)?
    } else {
        extract_tar_gz_runner(&archive_bytes, target)?
    };
    if !verify_target_magic(&runner, target) {
        return Err(format!(
            "downloaded runner `{}` is not a valid binary for `{}`",
            asset, target.triple
        ));
    }

    // Best-effort cache write in 0700 folders.
    if ensure_dir_0700(&target_dir).is_ok() {
        let bin_sha = sha256_hex(&runner);
        let _ = fs::write(&cached_bin, &runner);
        let _ = fs::write(&cached_sha, format!("{}\n", bin_sha));
    }

    Ok(runner)
}

pub fn build_binary(main: &Path, opts: BinaryBuildOptions) -> Result<PathBuf, String> {
    let dir = crate::confirm::dir_of(main);
    let root_canon = fs::canonicalize(&dir)
        .map_err(|e| format!("cannot resolve program folder `{}`: {}", dir.display(), e))?;
    let target = match opts.target.as_deref() {
        Some(t) => parse_target(t)?,
        None => host_target().ok_or_else(|| "unsupported host architecture for `--binary`".to_string())?,
    };

    check_program_copy(main, "source")?;

    let mut write_dirs = BTreeSet::new();
    let mut collected: BTreeMap<String, (EntryKind, Vec<u8>, bool)> = BTreeMap::new();
    let (main_rel, has_qwer) = collect_confirmed_and_assets(
        main,
        &dir,
        &root_canon,
        target,
        opts.has_client,
        &mut write_dirs,
        &mut collected,
    )?;

    // Build and check staged copy independently.
    let stage = make_staging_dir()?;
    let _cleanup = StagingCleanup(stage.clone());
    for (rel, (_, bytes, _)) in &collected {
        let dst = stage.join(rel);
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        fs::write(&dst, bytes).map_err(|e| format!("staging `{}`: {}", rel, e))?;
    }
    for wd in &write_dirs {
        let _ = fs::create_dir_all(stage.join(wd));
    }
    let staged_main = stage.join(&main_rel);
    check_program_copy(&staged_main, "staged")?;

    // Compute canonical payload + archive SHA-256.
    let mut entries = Vec::with_capacity(collected.len());
    let mut raw_concat = Vec::new();
    let mut archive_hasher = Sha256::new();
    archive_hasher.update(format!("v1:{}:{}:{}\n", env!("CARGO_PKG_VERSION"), target.triple, main_rel).as_bytes());
    for wd in &write_dirs {
        archive_hasher.update(format!("W:{}\n", wd).as_bytes());
    }
    for (rel, (kind, bytes, executable)) in &collected {
        let sha = sha256_hex(bytes);
        let len = bytes.len() as u64;
        archive_hasher.update(format!("F:{}:{:?}:{}:{}\n", rel, kind, len, sha).as_bytes());
        archive_hasher.update(bytes);
        raw_concat.extend_from_slice(bytes);
        entries.push(EntryMeta {
            path: rel.clone(),
            kind: *kind,
            sha256: sha,
            len,
            executable: *executable,
        });
    }
    let archive_sha256 = crate::crypto::hex(&archive_hasher.finalize());

    let meta = PayloadMeta {
        format: FORMAT_VERSION,
        quillo_version: env!("CARGO_PKG_VERSION").to_string(),
        target: target.triple.to_string(),
        main: main_rel,
        default_data: opts.data_dir,
        run_opts: opts.run_opts,
        has_qwer,
        archive_sha256,
        write_dirs: write_dirs.into_iter().collect(),
        entries,
    };

    let payload = pack_payload(&meta, &raw_concat)?;
    let runner_bytes = obtain_runner(target)?;
    let output_bytes = inject_section(runner_bytes, payload, target)?;

    let out_path = opts.output.unwrap_or_else(|| {
        let stem = main
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && *s != "main")
            .or_else(|| root_canon.file_name().and_then(|s| s.to_str()))
            .unwrap_or("app");
        let name = format!("{}{}", stem, target.exe_ext);
        PathBuf::from(name)
    });
    if let Some(p) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(p).map_err(|e| format!("{}: {}", p.display(), e))?;
    }
    let tmp_out = out_path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp_out, &output_bytes)
        .map_err(|e| format!("writing `{}`: {}", out_path.display(), e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_out, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod `{}`: {}", out_path.display(), e))?;
    }
    fs::rename(&tmp_out, &out_path)
        .map_err(|e| format!("writing `{}`: {}", out_path.display(), e))?;

    println!(
        "built binary {} ({}, {} bytes, {} packed files)",
        out_path.display(),
        target.triple,
        output_bytes.len(),
        meta.entries.len()
    );
    Ok(out_path)
}

fn ensure_dir_0700(dir: &Path) -> Result<(), String> {
    if let Ok(m) = fs::symlink_metadata(dir) {
        if m.file_type().is_symlink() {
            return Err(format!("refusing symlink data directory `{}`", dir.display()));
        }
    } else {
        // Walk up to the deepest existing ancestor, canonicalize OS symlinks like macOS `/var -> /private/var`,
        // verify it isn't non-sticky world-writable, then create each missing segment with `0o700`.
        let abs = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        let mut missing_rev = Vec::new();
        let mut cur = abs.as_path();
        while !cur.exists() {
            if let Ok(m) = fs::symlink_metadata(cur) {
                if m.file_type().is_symlink() {
                    return Err(format!("refusing dangling symlink in data path: `{}`", cur.display()));
                }
            }
            let Some(name) = cur.file_name() else { break };
            missing_rev.push(name.to_os_string());
            let Some(parent) = cur.parent() else { break };
            cur = parent;
        }
        let anc_meta = fs::symlink_metadata(cur)
            .map_err(|e| format!("cannot inspect `{}`: {}", cur.display(), e))?;
        if anc_meta.file_type().is_symlink() {
            return Err(format!("refusing symlink data parent `{}`", cur.display()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let mode = anc_meta.mode();
            let sticky = (mode & 0o1000) != 0;
            if !sticky && (mode & 0o022) != 0 {
                return Err(format!(
                    "refusing data directory `{}`: parent `{}` is writable by group or others (mode {:04o})",
                    dir.display(),
                    cur.display(),
                    mode & 0o777
                ));
            }
        }
        let mut build = fs::canonicalize(cur)
            .map_err(|e| format!("cannot resolve `{}`: {}", cur.display(), e))?;
        for seg in missing_rev.into_iter().rev() {
            build.push(seg);
            if let Ok(m) = fs::symlink_metadata(&build) {
                if m.file_type().is_symlink() {
                    return Err(format!("refusing symlink in data path: `{}`", build.display()));
                }
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                match fs::DirBuilder::new().mode(0o700).create(&build) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(format!("cannot create `{}`: {}", build.display(), e)),
                }
            }
            #[cfg(not(unix))]
            {
                match fs::DirBuilder::new().create(&build) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(format!("cannot create `{}`: {}", build.display(), e)),
                }
            }
        }
    }
    check_safe_data_dir(dir)
}

fn is_system_temp_root(p: &Path) -> bool {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let canon = fs::canonicalize(&abs).unwrap_or(abs);
    let tmp = std::env::temp_dir();
    let tmp_canon = fs::canonicalize(&tmp).unwrap_or(tmp);
    if canon == tmp_canon {
        return true;
    }
    matches!(
        canon.to_string_lossy().trim_end_matches('/'),
        "/tmp" | "/private/tmp" | "/var/tmp" | "/private/var/tmp"
    )
}

fn check_safe_data_dir(dir: &Path) -> Result<(), String> {
    if is_system_temp_root(dir) {
        return Err(format!(
            "refusing data directory `{}`: `--binary` never unpacks into shared /tmp",
            dir.display()
        ));
    }
    let meta = fs::symlink_metadata(dir)
        .map_err(|e| format!("cannot inspect data directory `{}`: {}", dir.display(), e))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "refusing symlink data directory `{}`",
            dir.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!("`{}` is not a directory", dir.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let euid = unsafe { libc::geteuid() };
        if meta.uid() != euid {
            return Err(format!(
                "refusing data directory `{}`: owned by uid {}, current uid is {}",
                dir.display(),
                meta.uid(),
                euid
            ));
        }
        let mode = meta.mode() & 0o777;
        if (mode & 0o022) != 0 {
            return Err(format!(
                "refusing data directory `{}`: writable by group or others (mode {:04o}; run `chmod 0700 {}`)",
                dir.display(),
                mode,
                dir.display()
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn lock_unpack_dir(dir: &Path) -> Result<File, String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let lock_path = dir.join(".lock");
    if let Ok(m) = fs::symlink_metadata(&lock_path) {
        if m.file_type().is_symlink() {
            return Err(format!("refusing symlink lock `{}`", lock_path.display()));
        }
    }
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("cannot open `{}`: {}", lock_path.display(), e))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(format!(
            "cannot lock `{}`: {}",
            lock_path.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(f)
}

#[cfg(not(unix))]
fn lock_unpack_dir(_dir: &Path) -> Result<(), String> {
    Ok(())
}

fn validate_entry_path_components(data_dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let mut cur = data_dir.to_path_buf();
    let comps: Vec<_> = Path::new(rel).components().collect();
    if comps.is_empty() {
        return Err("empty entry path".into());
    }
    for (idx, c) in comps.iter().enumerate() {
        match c {
            Component::Normal(p) => {
                cur.push(p);
                if idx + 1 < comps.len() {
                    if let Ok(m) = fs::symlink_metadata(&cur) {
                        if m.file_type().is_symlink() || !m.is_dir() {
                            return Err(format!("unsafe path component `{}`", cur.display()));
                        }
                    } else {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::DirBuilderExt;
                            match fs::DirBuilder::new().mode(0o700).create(&cur) {
                                Ok(()) => {}
                                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                                Err(e) => return Err(format!("{}: {}", cur.display(), e)),
                            }
                        }
                        #[cfg(not(unix))]
                        {
                            fs::create_dir_all(&cur).map_err(|e| e.to_string())?;
                        }
                    }
                }
            }
            _ => return Err(format!("unsafe relative entry `{}`", rel)),
        }
    }
    Ok(cur)
}

fn set_unpacked_file_mode(path: &Path, kind: EntryKind, executable: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = match (kind, executable) {
            (EntryKind::Data, _) => 0o600,
            (_, true) => 0o500,
            (_, false) => 0o400,
        };
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = executable;
        if kind != EntryKind::Data {
            if let Ok(meta) = fs::metadata(path) {
                let mut perms = meta.permissions();
                perms.set_readonly(true);
                let _ = fs::set_permissions(path, perms);
            }
        }
    }
}

fn verify_unpacked(data_dir: &Path, meta: &PayloadMeta) -> Option<String> {
    let sha_file = data_dir.join(MARKER_SHA);
    let recorded = fs::read_to_string(&sha_file).ok()?;
    if recorded.trim() != meta.archive_sha256 {
        return None;
    }
    for ent in &meta.entries {
        if ent.kind == EntryKind::Data {
            continue;
        }
        let path = data_dir.join(&ent.path);
        let Ok(m) = fs::symlink_metadata(&path) else {
            return Some(format!("{} missing", ent.path));
        };
        if m.file_type().is_symlink() || !m.is_file() {
            return Some(format!("{} replaced", ent.path));
        }
        let Ok(bytes) = fs::read(&path) else {
            return Some(format!("{} unreadable", ent.path));
        };
        if sha256_hex(&bytes) != ent.sha256 {
            return Some(format!("{} modified", ent.path));
        }
    }
    Some(String::new())
}

fn ensure_unpacked(data_dir: &Path, meta: &PayloadMeta, compressed: &[u8]) -> Result<(), String> {
    if meta.entries.len() > MAX_EXTRACT_FILES {
        return Err("embedded archive exceeds file count limit".into());
    }
    ensure_dir_0700(data_dir)?;
    let _lock = lock_unpack_dir(data_dir)?;
    check_safe_data_dir(data_dir)?;

    let verification = verify_unpacked(data_dir, meta);
    let already_ok = match &verification {
        Some(msg) if msg.is_empty() => true,
        Some(changed) => {
            eprintln!("quillo: unpacked file {} on disk; restoring from binary", changed);
            false
        }
        None => false,
    };

    if !already_ok {
        // Remove stale non-data files left behind by a previous build version.
        let prev_files_path = data_dir.join(MARKER_FILES);
        if let Ok(prev_list) = fs::read_to_string(&prev_files_path) {
            let next_set: BTreeSet<&str> = meta.entries.iter().map(|e| e.path.as_str()).collect();
            for old_rel in prev_list.lines().filter(|l| !l.is_empty()) {
                if !next_set.contains(old_rel) {
                    let p = data_dir.join(old_rel);
                    if let Ok(m) = fs::symlink_metadata(&p) {
                        if !m.file_type().is_symlink() && m.is_file() {
                            let mut perms = m.permissions();
                            #[allow(clippy::permissions_set_readonly_false)]
                            perms.set_readonly(false);
                            let _ = fs::set_permissions(&p, perms);
                            let _ = fs::remove_file(&p);
                        }
                    }
                }
            }
        }

        let unpacked = decompress_entries(meta, compressed)?;
        let mut tracked = Vec::new();
        for (ent, bytes) in unpacked {
            let dst = validate_entry_path_components(data_dir, &ent.path)?;
            if ent.kind == EntryKind::Data {
                if let Ok(m) = fs::symlink_metadata(&dst) {
                    if m.file_type().is_symlink() {
                        return Err(format!("refusing symlink data file `{}`", dst.display()));
                    }
                    // Never overwrite existing data files across upgrades!
                    continue;
                }
            } else {
                tracked.push(ent.path.as_str());
                if let Ok(m) = fs::symlink_metadata(&dst) {
                    if m.file_type().is_symlink() {
                        return Err(format!("refusing symlink `{}`", dst.display()));
                    }
                    let mut perms = m.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(&dst, perms);
                    let _ = fs::remove_file(&dst);
                }
            }
            let tmp = dst.with_extension(format!("unpack.{}", std::process::id()));
            fs::write(&tmp, &bytes)
                .map_err(|e| format!("cannot unpack `{}`: {}", dst.display(), e))?;
            set_unpacked_file_mode(&tmp, ent.kind, ent.executable);
            fs::rename(&tmp, &dst)
                .map_err(|e| format!("cannot install `{}`: {}", dst.display(), e))?;
        }
        fs::write(&prev_files_path, tracked.join("\n") + "\n")
            .map_err(|e| format!("writing {}: {}", prev_files_path.display(), e))?;
        fs::write(data_dir.join(MARKER_SHA), format!("{}\n", meta.archive_sha256))
            .map_err(|e| format!("writing {}: {}", MARKER_SHA, e))?;
    }

    for wd in &meta.write_dirs {
        let _ = validate_entry_path_components(data_dir, &format!("{}/.keep_dir_check", wd));
        let full = data_dir.join(wd);
        ensure_dir_0700(&full)?;
    }

    Ok(())
}

fn split_data_arg(args: &[String]) -> Result<(Option<PathBuf>, Vec<String>), String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut forwarded = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            forwarded.extend_from_slice(&args[i..]);
            break;
        }
        if let Some(val) = a.strip_prefix("--data=") {
            if val.is_empty() {
                return Err("`--data` needs a folder".into());
            }
            data_dir = Some(PathBuf::from(val));
            i += 1;
            continue;
        }
        if a == "--data" {
            let val = args.get(i + 1).ok_or_else(|| "`--data` needs a folder".to_string())?;
            if val.is_empty() {
                return Err("`--data` needs a folder".into());
            }
            data_dir = Some(PathBuf::from(val));
            i += 2;
            continue;
        }
        forwarded.push(a.clone());
        i += 1;
    }
    Ok((data_dir, forwarded))
}

/// Checks if the running binary embeds a packaged Quillo app section (`__quillo_app`).
///
/// Returns `Ok(None)` when running plain `quillo`, or when already inside the
/// unpacked child (`QUILLO_BINARY_CHILD=<archive_sha256>`). Otherwise unpacks/verifies
/// the embedded program into `<data>` and runs it as `quillo run <data>/<main>`.
pub fn maybe_run_embedded(raw_args: &[String]) -> Result<Option<i32>, String> {
    let Ok(Some(section)) = libsui::find_section(SECTION_NAME) else {
        return Ok(None);
    };
    let (meta, compressed) = parse_payload_header(section)?;
    if std::env::var(CHILD_ENV).ok().as_deref() == Some(meta.archive_sha256.as_str()) {
        return Ok(None);
    }

    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot locate running executable: {}", e))?;
    let (cli_data, runtime_args) = split_data_arg(raw_args.get(1..).unwrap_or(&[]))?;

    let data_dir = if let Some(d) = cli_data {
        d
    } else if let Some(ref baked) = meta.default_data {
        PathBuf::from(baked)
    } else {
        let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));
        let stem = exe
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("app");
        exe_dir.join(format!("{}.data", stem))
    };
    let data_dir = std::path::absolute(&data_dir).unwrap_or(data_dir);

    ensure_unpacked(&data_dir, &meta, compressed)?;

    let main_file = data_dir.join(&meta.main);
    let mut cmd_args: Vec<String> = vec![
        "run".into(),
        main_file.to_string_lossy().into_owned(),
    ];
    cmd_args.extend(meta.run_opts.iter().cloned());
    if meta.has_qwer {
        cmd_args.push("--no-build".into());
    }
    cmd_args.extend(runtime_args);

    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&cmd_args);
    cmd.env(CHILD_ENV, &meta.archive_sha256);
    cmd.current_dir(&data_dir);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        return Err(format!("cannot exec embedded program: {}", err));
    }
    #[cfg(not(unix))]
    {
        let status = cmd
            .status()
            .map_err(|e| format!("cannot start embedded program: {}", e))?;
        return Ok(Some(status.code().unwrap_or(1)));
    }
}
