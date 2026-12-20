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
//! and re-execs as `quillo run <data>/<main>` with a one-time launch marker (see
//! `CHILD_ARG`).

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
/// The launcher's marker to the `quillo run` it starts: `--quillo-binary-child=<token><data>`,
/// first in argv, taken out of the arguments before anything reads them. It is good once, and
/// only with the file `<data>/.quillo-binary-child-<token>` the launcher wrote there, owned by the
/// same user, holding the payload's hash; and for a program file the payload holds. A process so
/// started issues the same to the services it starts apart (`--split`; `spawn_marker`). An environment variable was inherited and visible to the
/// program as `env(...)`, and its value (the payload's hash) is readable in the binary, so
/// `QUILLO_BINARY_CHILD=<hash> ./app run evil.qwe` ran any program; a PID compared on Windows,
/// where the launcher spawns rather than execs, never matched (FEEDBACK107.md, Q-1595; branch
/// feedback107-109).
const CHILD_ARG: &str = "--quillo-binary-child=";
const CHILD_TOKEN_FILE: &str = ".quillo-binary-child-";
pub const RELEASE_URL_ENV: &str = "QUILLO_RELEASE_URL";
pub const CACHE_ENV: &str = "QUILLO_RUNNER_CACHE";
/// The keys a mirror's own releases are signed with (FEEDBACK117.md, Q-1874; branch feedback117).
pub const RELEASE_KEY_ENV: &str = "QUILLO_RELEASE_KEY";
/// A release's signed manifest: each file's SHA-256, under a first line that names the release.
const MANIFEST: &str = "SHA256SUMS";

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
    /// The program's check passed on the files sealed here, as they are unpacked: a start of them
    /// does not make it again (`checked_as_built`). None: it does, as with a binary of before
    /// (FEEDBACK136.md, Q-2236; branch feedback136).
    #[serde(default)]
    pub checked: Option<SealedCheck>,
    pub entries: Vec<EntryMeta>,
}

/// What the check made as a binary was built found, past its having no error (FEEDBACK136.md,
/// Q-2236; branch feedback136).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedCheck {
    /// A `quillo.confirmed` held the program, the check read all of it, and no file of it uses a
    /// name it does not take: what `check::untaken_at_load` asks of a held start.
    pub held: bool,
}

pub struct BinaryBuildOptions {
    pub output: Option<PathBuf>,
    pub data_dir: Option<String>,
    pub target: Option<String>,
    pub run_opts: Vec<String>,
    pub has_client: bool,
    /// `--seed PATH`s: what the program writes that ships as its starting copy (FEEDBACK107.md,
    /// Q-1582; branch feedback107-109).
    pub seeds: Vec<String>,
    /// `--no-seed PATH`s: a database the program opens that is here, left out on purpose.
    pub no_seeds: Vec<String>,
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

/// A path that looks like a credential, compared case-folded (APFS and NTFS fold case, and so
/// does the runtime's own check): `.env*`, `.envrc`, `site.env`, `.netrc`, `.npmrc`, `.pypirc`,
/// `.yarnrc(.yml)`, `.pgpass`, `.htpasswd`, `.vault-token`, `credentials.json`, `secrets.json`
/// (`.yml`, `.yaml`), `.gitconfig`, `.git-credentials`, SSH private keys by their names,
/// `*.pem`, `*.key`, `*.p12`, `*.pfx`, `*.jks`, `*.keystore`, `*.ppk`, `*.kdbx`, `*.tfstate`, each
/// of these with a backup ending (`.bak`, `.old`, `.orig`, `.backup`, `.save`, `.swp`, `.tmp`,
/// `~`), anything in `.git/`, `.ssh/`, `.aws/`, `.gnupg/`, `.docker/` or `.kube/`, and
/// `.cargo/credentials*`. Names only, so `id_badge.svg`, `travel-journal.md`, `.gitkeep` and
/// `.github/` are packed (FEEDBACK107.md, Q-1591, and its review; branch feedback107-109).
fn is_secret_rel(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_lowercase();
    let parts: Vec<&str> = lower.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let Some(file) = parts.last().copied() else {
        return false;
    };
    let dirs = &parts[..parts.len() - 1];
    if parts
        .iter()
        .any(|p| matches!(*p, ".git" | ".ssh" | ".aws" | ".gnupg" | ".docker" | ".kube"))
    {
        return true;
    }
    if dirs.last() == Some(&".cargo") && file.starts_with("credentials") {
        return true;
    }
    let mut name = file;
    loop {
        if is_secret_name(name) {
            return true;
        }
        match [".bak", ".old", ".orig", ".backup", ".save", ".swp", ".tmp", "~"]
            .iter()
            .find_map(|suf| name.strip_suffix(suf))
        {
            Some(base) if !base.is_empty() => name = base,
            _ => return false,
        }
    }
}

/// A `.env` file: never packed, even named (its values are the deployment's, read at start).
fn is_env_file(rel: &str) -> bool {
    let file = rel.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    file == ".env" || file.starts_with(".env.") || file == ".envrc" || file == "site.env"
}

/// A file name (lowercased) that looks like a credential: see `is_secret_rel`.
fn is_secret_name(file: &str) -> bool {
    if file == ".env"
        || file.starts_with(".env.")
        || matches!(
            file,
            ".envrc"
                | "site.env"
                | ".netrc"
                | "_netrc"
                | ".npmrc"
                | ".pypirc"
                | ".yarnrc"
                | ".yarnrc.yml"
                | ".pgpass"
                | ".htpasswd"
                | ".vault-token"
                | ".gitconfig"
                | ".git-credentials"
                | "credentials.json"
                | "secrets.json"
                | "secrets.yml"
                | "secrets.yaml"
                | "id_rsa"
                | "id_dsa"
                | "id_ecdsa"
                | "id_ed25519"
                | "id_ecdsa_sk"
                | "id_ed25519_sk"
        )
    {
        return true;
    }
    matches!(
        Path::new(file).extension().and_then(|e| e.to_str()),
        Some("pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "ppk" | "kdbx" | "tfstate")
    )
}

/// A database's `-wal`, `-shm` or `-journal` file: never packed, a seed is the database file
/// alone (FEEDBACK107.md, Q-1582; branch feedback107-109).
fn is_db_sidecar(rel: &str) -> bool {
    let file = rel.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    ["-wal", "-shm", "-journal"].iter().any(|suf| {
        file.strip_suffix(suf).is_some_and(|base| {
            [".db", ".db3", ".sqlite", ".sqlite3"].iter().any(|x| base.ends_with(x))
        })
    })
}

/// What a build left out, said once it is done (FEEDBACK107.md, Q-1582, Q-1591, Q-1594; branch
/// feedback107-109).
#[derive(Default)]
struct BuildNotes {
    secrets: BTreeSet<String>,
    written: BTreeSet<String>,
    test_fns: usize,
    /// What the program writes, as `quillo.confirmed` and the scan list it.
    write_patterns: Vec<String>,
    /// Databases the program opens that are here, neither `--seed` nor `--no-seed`.
    unseeded_dbs: Vec<String>,
}

/// A new file, made here (`O_CREAT|O_EXCL`, so never through a planted file or symlink) with
/// `mode` (FEEDBACK107.md, Q-1585, Q-1590, Q-1598; branch feedback107-109).
fn create_new_file(path: &Path, mode: u32) -> std::io::Result<File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(mode).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(not(unix))]
    let _ = mode;
    o.open(path)
}

/// A file opened for reading without following a symlink at its last part, and what its
/// descriptor says it is (FEEDBACK107.md, Q-1585, Q-1598; branch feedback107-109).
fn open_no_follow(path: &Path) -> std::io::Result<(File, fs::Metadata)> {
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW);
    }
    let f = o.open(path)?;
    let m = f.metadata()?;
    Ok((f, m))
}

/// 16 random bytes as hex: a temp file's name, a launch token.
fn random_hex() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).map_err(|e| format!("no random bytes: {}", e))?;
    Ok(crate::crypto::hex(&b))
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
    // Read from a descriptor opened without following a symlink, and checked to be the file
    // just looked at: a swap between the checks and the read is refused, not packed
    // (FEEDBACK107.md, Q-1598; branch feedback107-109).
    let (mut f, fmeta) = open_no_follow(&canon)
        .map_err(|e| format!("cannot read `{}`: {}", path.display(), e))?;
    if !fmeta.is_file() {
        return Err(format!("`{}` is not a regular file", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (fmeta.dev(), fmeta.ino()) != (meta.dev(), meta.ino()) {
            return Err(format!(
                "`{}` changed while `quillo build --binary` read it; build again",
                path.display()
            ));
        }
        if fmeta.nlink() > 1 {
            return Err(format!(
                "refusing hard-linked file `{}` (`nlink` = {}) inside `--binary` package",
                path.display(),
                fmeta.nlink()
            ));
        }
    }
    let mut bytes = Vec::with_capacity(fmeta.len() as usize);
    f.read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read `{}`: {}", path.display(), e))?;
    Ok(bytes)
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
    seed: bool,
    notes: &mut BuildNotes,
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
            if is_secret_rel(&child_rel) {
                notes.secrets.insert(child_rel);
                continue;
            }
            if is_db_sidecar(&child_rel) {
                continue;
            }
            let ft = ent.file_type().map_err(|e| e.to_string())?;
            if ft.is_symlink() {
                return Err(format!(
                    "refusing symlink `{}` inside `--binary` package",
                    child_abs.display()
                ));
            }
            // What the program writes is its own at run time, `data/` too: packed only as a
            // `--seed` (FEEDBACK107.md, Q-1582; branch feedback107-109).
            let in_data = seed || is_data_rel(&child_rel);
            if path_covered_by_writes(&child_rel, write_patterns) {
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
    seeds: &[String],
    no_seeds: &[String],
    notes: &mut BuildNotes,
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
            let bytes = without_test_fns(rel_name, bytes, notes);
            entries.insert(rel_name.clone(), (EntryKind::Code, bytes, false));
        }
    }

    // Ensure main file is present even if scan didn't insert it.
    if !entries.contains_key(&main_rel) {
        let bytes = check_safe_file(root_canon, &main_canon, &main_rel)?;
        let bytes = without_test_fns(&main_rel, bytes, notes);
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

    notes.write_patterns = write_patterns.clone();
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
        // What the program writes, a database or a `data/` folder included, is the developer's
        // working copy: never packed unless named with `--seed`, and said at the end of the build
        // (FEEDBACK107.md, Q-1582; branch feedback107-109).
        let on_disk = dir.join(trimmed);
        let has_content = match fs::symlink_metadata(&on_disk) {
            Ok(m) if m.is_file() => true,
            Ok(m) if m.is_dir() => fs::read_dir(&on_disk).is_ok_and(|mut d| d.next().is_some()),
            _ => false,
        };
        if has_content && !path_covered_by_writes(trimmed, seeds) {
            // A database file here that the program opens may be one it only reads (a reference
            // table): left out silently, the binary fails at its first query. The build asks
            // which (Q-1582, review).
            let is_db = fs::symlink_metadata(&on_disk).is_ok_and(|m| m.is_file())
                && crate::mobile::is_data(Path::new(trimmed))
                && !is_db_sidecar(trimmed);
            if is_db && !no_seeds.iter().any(|n| crate::confirm::normal(n) == crate::confirm::normal(trimmed)) {
                notes.unseeded_dbs.push(trimmed.to_string());
            } else {
                notes.written.insert(trimmed.to_string());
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
        // The repository is never packed, whatever its case (FEEDBACK107.md, Q-1591; branch
        // feedback107-109).
        if rel.split('/').any(|p| p.eq_ignore_ascii_case(".git")) {
            return Err(format!(
                "refusing `{}` in `quillo.confirmed`: a `.git` folder is never packed into a `--binary`",
                fp
            ));
        }
        // A file `quillo.confirmed` names by itself (a certificate the program reads, a Keynote
        // `talk.key`) ships with a warning; in a confirmed folder it is left out and said so
        // (Q-1591, review).
        if is_secret_rel(&rel) && (canon.is_dir() || is_env_file(&rel)) {
            notes.secrets.insert(rel);
            continue;
        }
        if is_secret_rel(&rel) {
            eprintln!("quillo: packed although it looks like a secret, as `quillo.confirmed` names it: {}", rel);
        }
        if is_db_sidecar(&rel) {
            continue;
        }
        if path_covered_by_writes(&rel, &write_patterns) {
            continue;
        }
        if canon.is_dir() {
            collect_dir_files(root_canon, &canon, &rel, &write_patterns, false, notes, entries)?;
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
            collect_dir_files(root_canon, &client_dir, ".quillo/client", &[], false, notes, entries)?;
        }
    }

    // `--seed PATH`: a file or folder the program starts from, packed as data (copied only where
    // missing at unpack), a written database included; its `-wal`/`-shm` are not (FEEDBACK107.md,
    // Q-1582; branch feedback107-109).
    for seed in seeds {
        let Some((canon, rel)) = validate_ref_path(dir, root_canon, seed)? else {
            return Err(format!(
                "`--seed {}`: no such file or folder in `{}`",
                seed,
                dir.display()
            ));
        };
        if rel.split('/').any(|p| p.eq_ignore_ascii_case(".git")) || is_env_file(&rel) || is_db_sidecar(&rel) {
            return Err(format!(
                "`--seed {}`: refusing a repository, `.env` or database journal file",
                seed
            ));
        }
        if canon.is_file() && is_secret_rel(&rel) {
            eprintln!("quillo: packed although it looks like a secret, as `--seed` names it: {}", rel);
        }
        if canon.is_dir() {
            collect_dir_files(root_canon, &canon, &rel, &[], true, notes, entries)?;
        } else if canon.is_file() {
            let wal = canon.with_file_name(format!(
                "{}-wal",
                canon.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            ));
            if fs::metadata(&wal).is_ok_and(|m| m.len() > 0) {
                eprintln!(
                    "quillo: `{}-wal` holds writes not yet in `{}`, and is not packed; stop the program (or checkpoint the database) and build again to ship them",
                    rel, rel
                );
            }
            let bytes = check_safe_file(root_canon, &canon, &rel)?;
            entries.insert(rel, (EntryKind::Data, bytes, false));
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

/// A packed `.qwe` with its `test fn`s blanked out, every other line where it was: a test's
/// fixtures and literal credentials stay out of the binary (FEEDBACK107.md, Q-1594; branch
/// feedback107-109). The staged copy is checked after, so a blanking that broke the file fails
/// the build.
fn without_test_fns(rel: &str, bytes: Vec<u8>, notes: &mut BuildNotes) -> Vec<u8> {
    if !rel.to_ascii_lowercase().ends_with(".qwe") || !bytes.windows(4).any(|w| w == b"test") {
        return bytes;
    }
    let Ok(src) = std::str::from_utf8(&bytes) else {
        return bytes;
    };
    match crate::parser::blank_test_fns(src) {
        Ok(Some((text, n))) => {
            notes.test_fns += n;
            text.into_bytes()
        }
        Ok(None) => bytes,
        // Said, not shipped silently with its tests.
        Err(e) => {
            eprintln!(
                "quillo: note: `{}` ships as written, its `test fn`s too: it could not be read for them ({})",
                rel, e
            );
            bytes
        }
    }
}

fn check_program_copy(main: &Path, label: &str) -> Result<crate::check::Analysis, String> {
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
    Ok(analysis)
}

/// What to seal of `a`, the check of the copy to be packed. None, so that each start checks, where
/// a source is packed as anything but code, which alone is held to its hash as the program starts (a
/// `.qwe` under `data/`, which the program may write), and where a `quillo.confirmed` holds the program and the check could not
/// read all of it or found a name not taken, which a held start refuses (FEEDBACK136.md, Q-2236,
/// Q-2237; branch feedback136).
fn sealed_check(a: &crate::check::Analysis, collected: &BTreeMap<String, (EntryKind, Vec<u8>, bool)>) -> Option<SealedCheck> {
    let source = |rel: &str| {
        let rel = rel.to_ascii_lowercase();
        rel.ends_with(".qwe") || rel.ends_with(".qwer")
    };
    if collected.iter().any(|(rel, (kind, _, _))| *kind != EntryKind::Code && source(rel)) {
        return None;
    }
    let held = collected.contains_key(crate::confirm::FILE);
    if held && !(a.untaken.is_empty() && a.unread.is_empty()) {
        return None;
    }
    Some(SealedCheck { held })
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
    // At most what the entries add up to, and one byte more to tell a longer stream
    // (FEEDBACK107.md, Q-1598; branch feedback107-109).
    let dec = GzDecoder::new(compressed);
    dec.take(total as u64 + 1)
        .read_to_end(&mut raw)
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

/// The load command `libsui` adds to an arm64 Mach-O file: a segment (72 bytes) with one section
/// (80).
const ADDED_COMMAND: usize = 152;

/// Bytes free between the load commands of the 64-bit Mach-O file `b` and its first section's
/// contents; none where `b` is no such file, or is cut short.
fn macho_room(b: &[u8]) -> Option<usize> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize);
    if !b.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) {
        return None;
    }
    let (count, end) = (u32_at(16)?, 32 + u32_at(20)?);
    let (mut at, mut first) = (32, b.len());
    for _ in 0..count {
        let size = u32_at(at + 4)?;
        if size < 8 || at + size > end {
            return None;
        }
        // LC_SEGMENT_64, its sections after its 72 bytes, 80 each. One with no contents in the
        // file (zeros, as `__bss`) has 0 for where they are.
        if u32_at(at)? == 0x19 {
            for s in 0..u32_at(at + 64)? {
                if 72 + (s + 1) * 80 > size {
                    return None;
                }
                let from = u32_at(at + 72 + s * 80 + 48)?;
                if from != 0 {
                    first = first.min(from);
                }
            }
        }
        at += size;
    }
    first.checked_sub(end)
}

/// Whether `libsui` may add its load command to this Mach-O runner. It writes it after the others
/// and does not look at what is there: with less room, over the program's first function, which then
/// ends the process where it is called (an illegal instruction). Every macOS Quillo before this one
/// had 80 bytes, and only which function came first decided what broke; `build.rs` asks the linker
/// for more now (FEEDBACK43.md, Q-2212; branch feedback43-drivers). An Intel one gets no command:
/// its payload goes after the file's end.
fn room_for_the_section(b: &[u8]) -> Result<(), String> {
    const ARM64: [u8; 4] = [0x0c, 0, 0, 1];
    if b.get(4..8) != Some(&ARM64[..]) {
        return Ok(());
    }
    match macho_room(b) {
        Some(room) if room >= ADDED_COMMAND => Ok(()),
        Some(room) => Err(format!("this macOS Quillo has {} bytes of room where the program's section needs {}, so the binary would be broken: use a later Quillo", room, ADDED_COMMAND)),
        None => Err("this macOS Quillo's headers cannot be read".into()),
    }
}

pub fn inject_section(runner_bytes: Vec<u8>, payload: Vec<u8>, target: TargetSpec) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(runner_bytes.len() + payload.len() + 65536);
    match target.os {
        OsKind::Macos => {
            if !is_macho_bytes(&runner_bytes) {
                return Err(format!("runner for `{}` is not a Mach-O executable", target.triple));
            }
            room_for_the_section(&runner_bytes)?;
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
    let asset = format!("quillo-v{}-{}.{}", version, target.triple, target.archive_ext);
    let (base, mirror) = match std::env::var(RELEASE_URL_ENV) {
        Ok(u) if !u.trim().is_empty() => {
            let u = u.trim().trim_end_matches('/').to_string();
            check_release_url(&u)?;
            (u, true)
        }
        _ => (format!("{}/v{}", DEFAULT_RELEASE_BASE, version), false),
    };
    let keys = release_keys(&base, mirror)?;

    // The cache keeps the archive and the hash it was downloaded against, in a folder of this
    // user's only (0700, checked, not a symlink), each file read without following a symlink and
    // only when this user owns it and no one else can write it, and written as a new file
    // renamed into place. A cache that fails the checks is not used, and said so
    // (FEEDBACK107.md, Q-1585; branch feedback107-109).
    let target_dir = runner_cache_root()?.join(version).join(target.triple);
    let cache_ok = match ensure_dir_0700(&target_dir) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("quillo: not using the runner cache: {}", e);
            false
        }
    };
    let cached_archive = target_dir.join(&asset);
    let cached_sha = target_dir.join(format!("{}.sha256", asset));
    if cache_ok {
        if let (Some(archive_bytes), Some(sha_text)) =
            (read_cache_file(&cached_archive), read_cache_file(&cached_sha))
        {
            let expected = parse_sha_text(&String::from_utf8_lossy(&sha_text));
            if expected.as_deref() == Some(sha256_hex(&archive_bytes).as_str()) {
                if let Ok(runner) = runner_from_archive(&archive_bytes, target) {
                    if verify_target_magic(&runner, target) {
                        return Ok(runner);
                    }
                }
            }
        }
    }

    let archive_url = format!("{}/{}", base, asset);
    let sha_url = format!("{}/{}.sha256", base, asset);

    let agent = crate::tls::agent()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(120))
        .user_agent(concat!("quillo/", env!("CARGO_PKG_VERSION"), " (binary-runner)"))
        .build();

    // Said without a user, password or query (Q-1585, review).
    let (sha_shown, archive_shown) = (shown_url(&sha_url), shown_url(&archive_url));
    // The hash comes from the release's manifest, signed by Quillo's offline keys, where one
    // must be (FEEDBACK117.md, Q-1874; branch feedback117). The `.sha256` beside the archive
    // comes from the same place as the archive: whoever replaces the one replaces the other,
    // so it is the hash only for a mirror on this machine, as before.
    let expected_archive_sha = match &keys {
        Some(keys) => signed_archive_sha(&agent, &base, version, &asset, keys)?,
        None => {
            let sha_text = small_download(&agent, &sha_url, 4096)?;
            let Some(sha) = parse_sha_text(&String::from_utf8_lossy(&sha_text)) else {
                return Err(format!("invalid checksum file at {}", sha_shown));
            };
            sha
        }
    };

    let arch_resp = agent.get(&archive_url).call().map_err(|e| download_error(&archive_shown, e))?;
    let mut archive_bytes = Vec::new();
    arch_resp
        .into_reader()
        .take(MAX_RUNNER_BYTES + 1)
        .read_to_end(&mut archive_bytes)
        .map_err(|e| format!("reading {}: {}", archive_shown, e))?;
    if archive_bytes.len() as u64 > MAX_RUNNER_BYTES {
        return Err(format!("{} exceeds runner size limit", archive_shown));
    }
    let actual_sha = sha256_hex(&archive_bytes);
    if actual_sha != expected_archive_sha {
        return Err(format!(
            "SHA-256 mismatch for {}: expected {}, got {}",
            asset, expected_archive_sha, actual_sha
        ));
    }

    let runner = runner_from_archive(&archive_bytes, target)?;
    if !verify_target_magic(&runner, target) {
        return Err(format!(
            "downloaded runner `{}` is not a valid binary for `{}`",
            asset, target.triple
        ));
    }

    if cache_ok {
        let _ = write_cache_file(&target_dir, &asset, &archive_bytes);
        let _ = write_cache_file(&target_dir, &format!("{}.sha256", asset), format!("{}\n", expected_archive_sha).as_bytes());
    }

    Ok(runner)
}

/// The keys a release at `base` must be signed with, or None where its `.sha256` is taken as
/// it comes: a mirror's own keys when `QUILLO_RELEASE_KEY` names them (an Ed25519 key, or that
/// and an ML-DSA-65 key after a comma, as `quillo install --registry-key` takes); Quillo's
/// own for releases, both schemes, for GitHub's releases and for a mirror over https, which is
/// a copy of them; none for a mirror on this machine over plain http, a developer's own builds
/// (FEEDBACK117.md, Q-1874; branch feedback117). The releases' keys are not the catalog's
/// (decision 14 of 2026-12-15; branch feedback123-130).
fn release_keys(base: &str, mirror: bool) -> Result<Option<crate::signed::Keys>, String> {
    release_keys_of(std::env::var(RELEASE_KEY_ENV).ok(), base, mirror)
}

/// `release_keys`, with what `QUILLO_RELEASE_KEY` holds given.
fn release_keys_of(given: Option<String>, base: &str, mirror: bool) -> Result<Option<crate::signed::Keys>, String> {
    if let Some(given) = given.filter(|k| !k.trim().is_empty()) {
        if !mirror {
            return Err(format!("`{}` names the keys of a mirror: set `{}` to the mirror's address with it", RELEASE_KEY_ENV, RELEASE_URL_ENV));
        }
        return crate::signed::Keys::given(&given).map(Some).map_err(|e| format!("`{}`: {}", RELEASE_KEY_ENV, e));
    }
    if mirror && base.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("http:")) {
        return Ok(None);
    }
    Ok(Some(crate::signed::Keys::releases()))
}

/// One small file of a release, whole: at most `most` bytes.
fn small_download(agent: &ureq::Agent, url: &str, most: u64) -> Result<Vec<u8>, String> {
    let shown = shown_url(url);
    let resp = agent.get(url).call().map_err(|e| download_error(&shown, e))?;
    let mut bytes = Vec::new();
    resp.into_reader().take(most + 1).read_to_end(&mut bytes).map_err(|e| format!("reading {}: {}", shown, e))?;
    if bytes.len() as u64 > most {
        return Err(format!("{} is larger than {} bytes", shown, most));
    }
    Ok(bytes)
}

/// The SHA-256 of `asset` as the release's manifest has it, once the manifest's signatures
/// hold: `SHA256SUMS`, with `SHA256SUMS.sig` (Ed25519) and `SHA256SUMS.mldsa.sig`
/// (ML-DSA-65) beside it. Nothing of the archive is read before they do.
fn signed_archive_sha(agent: &ureq::Agent, base: &str, version: &str, asset: &str, keys: &crate::signed::Keys) -> Result<String, String> {
    let url = format!("{}/{}", base, MANIFEST);
    let shown = shown_url(&url);
    // A file that is not there is a release not signed; any other failure is said as it is.
    let unsigned = |e: String| match e.ends_with(": HTTP 404") {
        true => format!("{}; release {} is not signed there, so its runner is not taken (a release is signed after it is built, and a mirror needs {}, {}.sig and {}.mldsa.sig beside the archives)", e, version, MANIFEST, MANIFEST, MANIFEST),
        false => e,
    };
    let manifest = small_download(agent, &url, 64 << 10).map_err(unsigned)?;
    let first = small_download(agent, &format!("{}.sig", url), 16 << 10).map_err(unsigned)?;
    let second = match keys.mldsa65.is_empty() {
        true => None,
        false => Some(small_download(agent, &format!("{}.mldsa.sig", url), 16 << 10).map_err(unsigned)?),
    };
    if let Err(which) = keys.check(&manifest, Some(&first), second.as_deref()) {
        let (scheme, ending) = which.said();
        return Err(format!("{} is not signed with the release's key ({}, {}{}): it was changed after it was signed, or is not Quillo's; the runner was not downloaded", shown, scheme, MANIFEST, ending));
    }
    crate::signed::manifest_hash(&manifest, version, asset).map_err(|e| format!("{} {}; the runner was not downloaded", shown, e))
}

fn runner_from_archive(archive_bytes: &[u8], target: TargetSpec) -> Result<Vec<u8>, String> {
    if target.archive_ext == "zip" {
        extract_zip_runner(archive_bytes, target)
    } else {
        extract_tar_gz_runner(archive_bytes, target)
    }
}

/// The first word of a `.sha256` file, when it is 64 hex digits, lowercased.
fn parse_sha_text(text: &str) -> Option<String> {
    let s = text.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

/// `QUILLO_RELEASE_URL` is https; plain http only for a mirror on this machine. The address is
/// not echoed: it may carry a password (FEEDBACK107.md, Q-1585; branch feedback107-109).
fn check_release_url(u: &str) -> Result<(), String> {
    // Read as an HTTP client reads it, not by text: `http://x\\@localhost/` is host `x` to
    // one and `localhost` to a split at `@` (Q-1585, review).
    let refused = || {
        format!(
            "`{}` must start with https:// (plain http:// is taken only for a mirror on this machine: 127.0.0.1, [::1] or localhost)",
            RELEASE_URL_ENV
        )
    };
    let url = url::Url::parse(u).map_err(|_| refused())?;
    match url.scheme() {
        "https" if url.host_str().is_some() => Ok(()),
        "http" => match url.host() {
            Some(url::Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") => Ok(()),
            Some(url::Host::Ipv4(ip)) if ip == std::net::Ipv4Addr::LOCALHOST => Ok(()),
            Some(url::Host::Ipv6(ip)) if ip == std::net::Ipv6Addr::LOCALHOST => Ok(()),
            _ => Err(refused()),
        },
        _ => Err(refused()),
    }
}

/// An address as a message shows it: without a user, password, query or fragment.
fn shown_url(u: &str) -> String {
    match url::Url::parse(u) {
        Ok(mut url) => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        }
        Err(_) => "the release address".into(),
    }
}

/// A download's failure, its address shown as `shown_url` does, not as ureq's message has it.
fn download_error(what: &str, e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("downloading {}: HTTP {}", what, code),
        ureq::Error::Transport(t) => format!("downloading {}: {}", what, t.kind()),
    }
}

/// A cached file's bytes, when it is a regular file (not a symlink), this user's, and not
/// writable by group or others (FEEDBACK107.md, Q-1585; branch feedback107-109).
fn read_cache_file(path: &Path) -> Option<Vec<u8>> {
    let (mut f, m) = open_no_follow(path).ok()?;
    if !m.is_file() || m.len() > MAX_RUNNER_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o022 != 0 {
            return None;
        }
    }
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Writes `dir/name` as a new 0600 file renamed into place: a symlink planted at `name` is
/// replaced, never written through (FEEDBACK107.md, Q-1585; branch feedback107-109).
fn write_cache_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let tmp = dir.join(format!(".{}.{}", name, random_hex()?));
    let res = create_new_file(&tmp, 0o600)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, dir.join(name)));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.map_err(|e| e.to_string())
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
    let mut notes = BuildNotes::default();
    let mut collected: BTreeMap<String, (EntryKind, Vec<u8>, bool)> = BTreeMap::new();
    let (main_rel, has_qwer) = collect_confirmed_and_assets(
        main,
        &dir,
        &root_canon,
        target,
        opts.has_client,
        &opts.seeds,
        &opts.no_seeds,
        &mut notes,
        &mut write_dirs,
        &mut collected,
    )?;
    if let Some(db) = notes.unseeded_dbs.first() {
        return Err(format!(
            "`{}` is a database the program opens, and a copy of it is here: `--binary` packs it only when told. Pass `--seed {}` to ship this copy as the starting one (copied only where missing), or `--no-seed {}` to start without it",
            db, db, db
        ));
    }
    for s in &notes.secrets {
        if is_env_file(s) {
            eprintln!("quillo: not packed, looks like a secret: {}", s);
        } else {
            eprintln!(
                "quillo: not packed, looks like a secret: {} (name the file itself in `quillo.confirmed`, or pass `--seed {}`, to ship it)",
                s, s
            );
        }
    }

    // Where the binary goes, settled before anything is written: never over a source or setting
    // of the program, or over a file it packs, compared as the file system compares names (a
    // case-folding one too); the default name steps aside from a folder (FEEDBACK107.md, Q-1590;
    // branch feedback107-109).
    let out_path = match opts.output {
        Some(p) => p,
        None => {
            let stem = main
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty() && *s != "main")
                .or_else(|| root_canon.file_name().and_then(|s| s.to_str()))
                .unwrap_or("app")
                .to_string();
            let plain = PathBuf::from(format!("{}{}", stem, target.exe_ext));
            if plain.is_dir() {
                PathBuf::from(format!("{}.bin{}", stem, target.exe_ext))
            } else {
                plain
            }
        }
    };
    check_output_path(&out_path, &root_canon, &collected, &notes.write_patterns)?;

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
    let checked = sealed_check(&check_program_copy(&staged_main, "staged")?, &collected);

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
        checked,
        entries,
    };

    let payload = pack_payload(&meta, &raw_concat)?;
    let runner_bytes = obtain_runner(target)?;
    let output_bytes = inject_section(runner_bytes, payload, target)?;

    if let Some(p) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(p).map_err(|e| format!("{}: {}", p.display(), e))?;
    }
    write_output(&out_path, &output_bytes)?;

    println!(
        "built binary {} ({}, {} bytes, {} packed files)",
        out_path.display(),
        target.triple,
        output_bytes.len(),
        meta.entries.len()
    );
    // What ships as data, and what the program writes that stays behind (FEEDBACK107.md,
    // Q-1582, Q-1594; branch feedback107-109).
    for e in meta.entries.iter().filter(|e| e.kind == EntryKind::Data) {
        println!("  data, copied only where missing: {}", e.path);
    }
    for w in &notes.written {
        println!(
            "  not packed, the program writes it: {} (`--seed {}` ships it as a starting copy)",
            w, w
        );
    }
    if notes.test_fns > 0 {
        println!(
            "  left out of the packed sources: {} `test fn`{}",
            notes.test_fns,
            if notes.test_fns == 1 { "" } else { "s" }
        );
    }
    Ok(out_path)
}

/// Refuses an output that would replace the program's own source or settings, or a file the
/// binary packs, or that is a folder (FEEDBACK107.md, Q-1590; branch feedback107-109).
fn check_output_path(
    out: &Path,
    root_canon: &Path,
    collected: &BTreeMap<String, (EntryKind, Vec<u8>, bool)>,
    write_patterns: &[String],
) -> Result<(), String> {
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name.is_empty() {
        return Err(format!("`-o {}` names no file", out.display()));
    }
    let source = [".qwe", ".qwer", ".qwep"].iter().any(|x| name.ends_with(x))
        || name == ".env"
        || name.starts_with(".env.")
        || matches!(
            name.as_str(),
            ".envrc" | "site.env" | "quillo.confirmed" | "quillo.policy" | "quillo.lock" | "app.toml"
        );
    if source {
        return Err(format!(
            "refusing `-o {}`: the binary would replace a program source or setting; name another file",
            out.display()
        ));
    }
    // Where the program writes (its database, its uploads), compared case-folded (Q-1590,
    // review: `-o app.db` replaced the working database).
    let abs = std::path::absolute(out).unwrap_or_else(|_| out.to_path_buf());
    let parent = abs.parent().map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    if let Some(rel) = parent
        .and_then(|p| p.join(out.file_name().unwrap_or_default()).strip_prefix(root_canon).ok().map(Path::to_path_buf))
        .and_then(|r| slash_rel(&r).ok())
    {
        let lower: Vec<String> = write_patterns.iter().map(|w| w.to_lowercase()).collect();
        if path_covered_by_writes(&rel.to_lowercase(), &lower) {
            return Err(format!(
                "refusing `-o {}`: the program writes `{}`; name another file",
                out.display(),
                rel
            ));
        }
    }
    let Ok(m) = fs::metadata(out) else {
        return Ok(());
    };
    if m.is_dir() {
        return Err(format!(
            "`-o {}` is a folder; name the file to write, as `-o {}`",
            out.display(),
            out.join("app").display()
        ));
    }
    for rel in collected.keys() {
        if same_file(&root_canon.join(rel), out) {
            return Err(format!(
                "refusing `-o {}`: it is `{}`, which the binary packs; name another file",
                out.display(),
                rel
            ));
        }
    }
    // Only an earlier `--binary` build is replaced: an executable that holds a payload's magic.
    // A plain quillo does not, and is refused like any other file (Q-1590, review).
    let earlier = fs::read(out).is_ok_and(|b| {
        (is_macho_bytes(&b) || is_elf_bytes(&b) || is_pe_bytes(&b)) && b.windows(MAGIC.len()).any(|w| w == MAGIC)
    });
    if !earlier {
        return Err(format!(
            "refusing `-o {}`: it is a file that is not a Quillo binary; name another file, or remove it first",
            out.display()
        ));
    }
    Ok(())
}

/// Whether `a` and `b` are one file, as the file system finds them (so `MAIN.qwe` is `main.qwe`
/// on a case-folding one).
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(a), fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase(),
            _ => false,
        }
    }
}

/// Writes the binary through a new temp file beside it (random name, `O_EXCL`, never through a
/// symlink, 0755), renamed into place, and removed if anything fails (FEEDBACK107.md, Q-1590;
/// branch feedback107-109).
fn write_output(out: &Path, bytes: &[u8]) -> Result<(), String> {
    let file = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "app".into());
    let tmp = out.with_file_name(format!(".{}.tmp-{}-{}", file, std::process::id(), random_hex()?));
    let res = create_new_file(&tmp, 0o755)
        .and_then(|mut f| {
            // As before, 0755 whatever the umask; on the descriptor, not the name.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(fs::Permissions::from_mode(0o755))?;
            }
            f.write_all(bytes)?;
            f.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, out));
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("writing `{}`: {}", out.display(), e));
    }
    Ok(())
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
        check_data_ancestors(dir)?;
    }
    Ok(())
}

/// Every folder above the data folder, checked each start and not only when the folder is made:
/// one anybody can write to without the sticky bit lets another user rename the data folder away
/// and put their own in its place. A folder a group shares (`/srv/app` 2775, `/opt/homebrew`
/// 0775) is the admin's choice and passes; inside a sticky shared folder such as `/tmp`, the
/// data folder's own checks (this user's, 0700, no symlink) are what keep others out
/// (FEEDBACK107.md, Q-1589; branch feedback107-109).
#[cfg(unix)]
fn check_data_ancestors(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let canon = fs::canonicalize(dir)
        .map_err(|e| format!("cannot resolve data directory `{}`: {}", dir.display(), e))?;
    // Run as root (or by sudo), each folder above must be root's or this user's, as OpenSSH's
    // StrictModes asks: another user owning one could swap the data folder between its check
    // and its read. An ordinary run keeps group deploy folders working (final review).
    let euid = unsafe { libc::geteuid() };
    let strict = euid == 0 || std::env::var_os("SUDO_UID").is_some();
    let mut cur = canon.parent();
    while let Some(a) = cur {
        if let Ok(m) = fs::metadata(a) {
            if strict && m.uid() != 0 && m.uid() != euid {
                return Err(format!(
                    "refusing data directory `{}`: the folder `{}` above it belongs to uid {}, who could replace it; run as root (or by sudo), every folder above the data folder must be root's or uid {}'s",
                    dir.display(),
                    a.display(),
                    m.uid(),
                    euid
                ));
            }
            let mode = m.mode();
            if mode & 0o002 != 0 && mode & 0o1000 == 0 {
                return Err(format!(
                    "refusing data directory `{}`: the folder `{}` above it is writable by everyone without the sticky bit (mode {:04o}), so another user could replace it; use a folder under one only its owner can change",
                    dir.display(),
                    a.display(),
                    mode & 0o7777
                ));
            }
        }
        cur = a.parent();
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

/// A line of the previous unpack's file list as a path to delete: plain parts only, every folder
/// on the way real (not a symlink), and not the unpack's own markers or lock.
fn stale_entry_path(data_dir: &Path, rel: &str) -> Option<PathBuf> {
    let comps: Vec<_> = Path::new(rel).components().collect();
    if comps.is_empty() || !comps.iter().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    if comps.len() == 1 {
        let n = rel.to_ascii_lowercase();
        if n == MARKER_SHA || n == MARKER_FILES || n == ".lock" || n.starts_with(CHILD_TOKEN_FILE) {
            return None;
        }
    }
    let mut cur = data_dir.to_path_buf();
    for (i, c) in comps.iter().enumerate() {
        cur.push(c.as_os_str());
        if i + 1 < comps.len() {
            let m = fs::symlink_metadata(&cur).ok()?;
            if m.file_type().is_symlink() || !m.is_dir() {
                return None;
            }
        }
    }
    Some(cur)
}

/// Every code entry (sources, settings, native libraries) is in `data_dir` as packed: a plain
/// file, not a symlink, with the packed hash.
fn code_matches(data_dir: &Path, meta: &PayloadMeta) -> bool {
    meta.entries.iter().filter(|e| e.kind == EntryKind::Code).all(|e| {
        let Some(path) = stale_entry_path(data_dir, &e.path) else {
            return false;
        };
        match open_no_follow(&path) {
            Ok((mut f, m)) if m.is_file() && m.len() == e.len => {
                let mut b = Vec::with_capacity(e.len as usize);
                f.read_to_end(&mut b).is_ok() && sha256_hex(&b) == e.sha256
            }
            _ => false,
        }
    })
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
                    // Only a plain path inside the data folder, through real folders, and not
                    // one of the unpack's own files: an edited list deletes nothing else
                    // (FEEDBACK107.md, Q-1588; branch feedback107-109).
                    let Some(p) = stale_entry_path(data_dir, old_rel) else {
                        continue;
                    };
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
            // A temp name of this file's own (`main.qwe` and `main.css` no longer share one),
            // made new, never through a symlink (FEEDBACK107.md, Q-1598; branch feedback107-109).
            let file = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let tmp = dst.with_file_name(format!(".{}.unpack-{}-{}", file, std::process::id(), random_hex()?));
            let written = create_new_file(&tmp, 0o600).and_then(|mut f| f.write_all(&bytes));
            if let Err(e) = written {
                let _ = fs::remove_file(&tmp);
                return Err(format!("cannot unpack `{}`: {}", dst.display(), e));
            }
            set_unpacked_file_mode(&tmp, ent.kind, ent.executable);
            if let Err(e) = fs::rename(&tmp, &dst) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("cannot install `{}`: {}", dst.display(), e));
            }
        }
        fs::write(&prev_files_path, tracked.join("\n") + "\n")
            .map_err(|e| format!("writing {}: {}", prev_files_path.display(), e))?;
        fs::write(data_dir.join(MARKER_SHA), format!("{}\n", meta.archive_sha256))
            .map_err(|e| format!("writing {}: {}", MARKER_SHA, e))?;
    }

    for wd in &meta.write_dirs {
        // Its result is the answer, not a hint (FEEDBACK107.md, Q-1598; branch feedback107-109).
        validate_entry_path_components(data_dir, &format!("{}/.keep_dir_check", wd))?;
        let full = data_dir.join(wd);
        ensure_dir_0700(&full)?;
    }

    Ok(())
}

/// The `quillo run` options a binary takes at start, with or without `=value`: where and how it
/// listens, its limits and its log. Anything else (`--with`, which runs a command; `--env-file`,
/// `--policy`, `--allow-path`, `--join`, `--register`, `--program-root`, `--as-service`, ...) is
/// set when the binary is built, so that one allowed to run it (a sudoers rule for /opt/app)
/// cannot widen what it does. After `--`, all is the program's (FEEDBACK107.md, Q-1595, second
/// review; branch feedback107-109).
/// Those af1a85c's binaries took at start that the hosting chapter shows (`--socket-mode`,
/// `--instances`, `--base`, TLS and HTTP/3, `--split`, ...) stay (final review); `-h`/`--help`
/// prints the usage.
const FORWARDED_VALUE_OPTIONS: &[&str] = &[
    "--port", "--host", "--listen", "--socket-mode", "--workers", "--instances", "--base",
    "--max-body", "--max-bodies", "--max-compute", "--max-memory", "--max-connections", "--connections-per-client",
    "--live-per-client", "--max-tool-calls", "--log", "--drain", "--trust-proxy", "--allowed-hosts",
    "--tls-cert", "--tls-key", "--wt-port", "--h3-port",
];
const FORWARDED_FLAGS: &[&str] = &[
    "--metrics", "--query-stats", "--no-wt", "--https", "--plain-http", "--http3", "--no-http3",
    "--no-prefetch", "--no-view-cache", "--split", "--no-jobs", "-h", "--help",
];

fn forwarded_options(args: Vec<String>) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.push(a);
            out.extend(it);
            break;
        }
        let name = a.split_once('=').map_or(a.as_str(), |(n, _)| n).to_string();
        let name = name.as_str();
        if FORWARDED_FLAGS.contains(&name) && !a.contains('=') {
            out.push(a);
        } else if FORWARDED_VALUE_OPTIONS.contains(&name) {
            let has_value = a.contains('=');
            out.push(a);
            if !has_value {
                match it.next() {
                    Some(v) => out.push(v),
                    None => return Err(format!("`{}` needs a value", name)),
                }
            }
        } else if a.starts_with('-') {
            return Err(format!(
                "this binary does not take `{}` at start: it takes --data and {}, {}; other options of `quillo run` are given when it is built (`quillo build --binary {} ...`)",
                name,
                FORWARDED_VALUE_OPTIONS.join(", "),
                FORWARDED_FLAGS.join(", "),
                name
            ));
        } else {
            return Err(format!(
                "this binary does not take `{}` at start: the program's own arguments go after `--`, as `-- {}`",
                a, a
            ));
        }
    }
    Ok(out)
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
/// Returns `Ok(None)` when running plain `quillo`, or when this is the `quillo run` the launcher
/// started (its one-time marker, taken out of `args`). Otherwise unpacks/verifies the embedded
/// program into `<data>` and runs it as `quillo run <data>/<main>`.
pub fn maybe_run_embedded(args: &mut Vec<String>) -> Result<Option<i32>, String> {
    let Ok(Some(section)) = libsui::find_section(SECTION_NAME) else {
        return Ok(None);
    };
    let (meta, compressed) = parse_payload_header(section)?;
    if let Some(marker) = args.get(1).and_then(|a| a.strip_prefix(CHILD_ARG)).map(str::to_string) {
        args.remove(1);
        let data_dir = child_marker_ok(&meta, &marker, args)?;
        // The check made as it was built, for a start of the program itself by the Quillo that made
        // it: a service `--split` starts is another program, checked by its app. The files are the
        // payload's byte for byte (`child_marker_ok`; FEEDBACK136.md, Q-2236; branch feedback136).
        if let Some(c) = meta.checked.filter(|_| meta.quillo_version == env!("CARGO_PKG_VERSION")) {
            let _ = CHECKED.set((crate::modules::key(&data_dir.join(&meta.main)), c));
        }
        let _ = VERIFIED.set((data_dir, meta.archive_sha256.clone()));
        // What the payload holds, by its hash: a `.quillo/client` this binary carries is trusted
        // as the payload's own, as no key of the machine that built it is here (FEEDBACK107.md,
        // Q-1578; branch feedback107-109).
        let _ = PACKED.set(meta.entries.iter().map(|e| (e.path.clone(), e.sha256.clone())).collect());
        return Ok(None);
    }

    // The program to run is one the payload holds, as a plain relative path (FEEDBACK107.md,
    // Q-1598; branch feedback107-109).
    if slash_rel(Path::new(&meta.main)).ok().as_deref() != Some(meta.main.as_str())
        || !meta.entries.iter().any(|e| e.path == meta.main && e.kind == EntryKind::Code)
    {
        return Err("corrupt embedded payload: its main file is not one it holds".into());
    }

    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot locate running executable: {}", e))?;
    let exe_dir = exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let (cli_data, runtime_args) = split_data_arg(args.get(1..).unwrap_or(&[]))?;
    let runtime_args = forwarded_options(runtime_args)?;

    // A relative `--data` given at build time is found from the working folder, as it always
    // was: a service's folder is where it is started, a `current -> releases/<id>` link or a
    // read-only binary folder changes nothing, and one binary can serve several folders (the
    // coordinator's decision on FEEDBACK107.md, Q-1589, second review; branch feedback107-109).
    let data_dir = if let Some(d) = cli_data {
        d
    } else if let Some(ref baked) = meta.default_data {
        PathBuf::from(baked)
    } else {
        let stem = exe
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("app");
        exe_dir.join(format!("{}.data", stem))
    };
    let data_dir = std::path::absolute(&data_dir).unwrap_or(data_dir);

    // A folder that is there, holds files and is no unpack of a binary is someone's own (under
    // sudo, `/etc` or the caller's working folder with a baked `--data .`): its files would be
    // replaced and the program run among them. Refused, never unpacked into (FEEDBACK107.md,
    // Q-1589, final review; branch feedback107-109).
    if fs::symlink_metadata(&data_dir).is_ok_and(|m| m.is_dir())
        && !data_dir.join(MARKER_SHA).is_file()
        && fs::read_dir(&data_dir).is_ok_and(|mut d| d.next().is_some())
    {
        return Err(format!(
            "refusing data directory `{}`: it holds files and is not a folder this binary unpacked into (no `{}`); name an empty or new folder with `--data`",
            data_dir.display(),
            MARKER_SHA
        ));
    }

    ensure_unpacked(&data_dir, &meta, compressed)?;
    remove_stale_tokens(&data_dir);

    let main_file = data_dir.join(&meta.main);
    // The one-time token: a new file in the data folder (this user's, 0700) that the child
    // checks and deletes before the program starts (FEEDBACK107.md, Q-1595; branch
    // feedback107-109).
    let (marker, token_file) = issue_marker(&data_dir, &meta.archive_sha256)?;
    let mut cmd_args: Vec<String> = vec![
        marker,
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
    cmd.current_dir(&data_dir);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        let _ = fs::remove_file(&token_file);
        return Err(format!("cannot exec embedded program: {}", err));
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status();
        let _ = fs::remove_file(&token_file);
        let status = status.map_err(|e| format!("cannot start embedded program: {}", e))?;
        return Ok(Some(status.code().unwrap_or(1)));
    }
}

/// The data folder and payload hash of a `quillo run` started by this binary's launcher, once
/// its marker is checked: what `spawn_marker` issues markers from.
static VERIFIED: std::sync::OnceLock<(PathBuf, String)> = std::sync::OnceLock::new();

/// The program of the verified payload, and what its check found as it was built.
static CHECKED: std::sync::OnceLock<(PathBuf, SealedCheck)> = std::sync::OnceLock::new();

/// Whether the check of the program at `main` was made as this binary was built, on the files it
/// starts, under what it starts under: a policy or `--secure` may ask for more than the build did,
/// and a hold that was not there then, or no longer is, asks for something else, so each is
/// checked as before. A start said every warning the build had said, and took 17 ms more for a
/// program of cms's size (FEEDBACK136.md, Q-2236; branch feedback136).
pub fn checked_as_built(main: &Path) -> bool {
    let Some((key, c)) = CHECKED.get() else { return false };
    *key == crate::modules::key(main)
        && c.held == crate::confirm::held()
        && !crate::policy::secure()
        && crate::policy::get().files.is_empty()
}

/// The SHA-256 of each file the verified payload holds, by its path in the data folder.
static PACKED: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();

/// The SHA-256 the payload of this embedded program holds for `rel` (a path in its data folder,
/// with `/`), and that data folder: None unless this process is a verified embedded `quillo run`
/// (FEEDBACK107.md, Q-1578; branch feedback107-109).
pub(crate) fn packed_sha256(rel: &str) -> Option<(&'static Path, &'static str)> {
    let (data_dir, _) = VERIFIED.get()?;
    PACKED.get()?.get(rel).map(|h| (data_dir.as_path(), h.as_str()))
}

/// A new one-time marker for a `quillo run` of this payload in `data_dir`, and its token file.
fn issue_marker(data_dir: &Path, archive_sha256: &str) -> Result<(String, PathBuf), String> {
    let token = random_hex()?;
    let token_file = data_dir.join(format!("{}{}", CHILD_TOKEN_FILE, token));
    create_new_file(&token_file, 0o600)
        .and_then(|mut f| f.write_all(archive_sha256.as_bytes()))
        .map_err(|e| format!("cannot write `{}`: {}", token_file.display(), e))?;
    Ok((format!("{}{}{}", CHILD_ARG, token, data_dir.display()), token_file))
}

/// The marker to put first in the arguments of a `quillo run` this process starts of itself (a
/// `--split` service), when this process is an embedded program's: None otherwise. Without it,
/// the binary would take the service for a launch of its own (FEEDBACK107.md, Q-1595; branch
/// feedback107-109).
pub fn spawn_marker() -> Option<(String, PathBuf)> {
    let (data_dir, sha) = VERIFIED.get()?;
    issue_marker(data_dir, sha).ok()
}

/// Removes the tokens of starts that never came to check theirs (a child killed first, a
/// service that did not start): any older than five minutes, as a token is checked within
/// moments of being written (Q-1595, review).
fn remove_stale_tokens(data_dir: &Path) {
    let Ok(rd) = fs::read_dir(data_dir) else {
        return;
    };
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(300);
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().starts_with(CHILD_TOKEN_FILE) {
            continue;
        }
        if let Ok(m) = fs::symlink_metadata(e.path()) {
            if m.is_file() && m.modified().is_ok_and(|t| t < old) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Whether the `quillo run` this process is was started by this binary's launcher (or by a
/// process it started, for a service): argv is `run <file> ...` with the file one the payload
/// holds as code, inside the data folder the marker names; that folder passes the launcher's
/// checks and holds this payload's unpack; and the token's file is there, a plain file of this
/// user's naming this payload. The file is deleted, so a token works once. Works the same where
/// the launcher execs (Unix: the child is the launcher's own process) and where it spawns
/// (Windows), with no PID compared (FEEDBACK107.md, Q-1595; branch feedback107-109).
fn child_marker_ok(meta: &PayloadMeta, marker: &str, args: &[String]) -> Result<PathBuf, String> {
    let refused = || "this binary was started with a launch marker it did not issue; run it without one".to_string();
    let (token, data) = (marker.get(..32).ok_or_else(refused)?, marker.get(32..).unwrap_or(""));
    if !token.bytes().all(|b| b.is_ascii_hexdigit()) || data.is_empty() {
        return Err(refused());
    }
    let data_dir = PathBuf::from(data);
    if !data_dir.is_absolute() || args.get(1).map(String::as_str) != Some("run") {
        return Err(refused());
    }
    check_safe_data_dir(&data_dir).map_err(|_| refused())?;
    let data_canon = fs::canonicalize(&data_dir).map_err(|_| refused())?;
    let file = fs::canonicalize(args.get(2).ok_or_else(refused)?).map_err(|_| refused())?;
    let rel = file
        .strip_prefix(&data_canon)
        .ok()
        .and_then(|r| slash_rel(r).ok())
        .ok_or_else(refused)?;
    if !meta.entries.iter().any(|e| e.path == rel && e.kind == EntryKind::Code) {
        return Err(refused());
    }
    let token_file = data_dir.join(format!("{}{}", CHILD_TOKEN_FILE, token));
    let (mut f, m) = open_no_follow(&token_file).map_err(|_| refused())?;
    if !m.is_file() {
        return Err(refused());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.uid() != unsafe { libc::geteuid() } {
            return Err(refused());
        }
    }
    let mut held = String::new();
    f.read_to_string(&mut held).map_err(|_| refused())?;
    drop(f);
    let _ = fs::remove_file(&token_file);
    let unpacked = fs::read_to_string(data_dir.join(MARKER_SHA)).unwrap_or_default();
    if held != meta.archive_sha256 || unpacked.trim() != meta.archive_sha256 {
        return Err(refused());
    }
    // The code it will run is the payload's, byte for byte: a folder the same user made, with
    // the hash file copied and a token of their own, runs nothing else (Q-1595, review).
    if !code_matches(&data_dir, meta) {
        return Err(refused());
    }
    Ok(data_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signed::Keys;

    /// A binary built before its check was sealed in has none, and each start of it checks
    /// (FEEDBACK136.md, Q-2236; branch feedback136).
    #[test]
    fn a_payload_of_before_has_no_check() {
        let old = r#"{"format":FORMAT,"quillo_version":"0.9.7","target":"t","main":"main.qwe","archive_sha256":"","entries":[]}"#.replace("FORMAT", &FORMAT_VERSION.to_string());
        let mut meta: PayloadMeta = serde_json::from_str(&old).unwrap();
        assert_eq!(meta.checked, None);
        meta.checked = Some(SealedCheck { held: true });
        let packed = pack_payload(&meta, b"").unwrap();
        assert_eq!(parse_payload_header(&packed).unwrap().0.checked, Some(SealedCheck { held: true }));
    }

    /// What is sealed of a check: nothing where a source is not packed as code, or where a held
    /// start would refuse what the check found (FEEDBACK136.md, Q-2236, Q-2237; branch feedback136).
    #[test]
    fn a_check_is_sealed_where_a_start_could_find_nothing_new() {
        let packed = |files: &[(&str, EntryKind)]| files.iter().map(|(rel, kind)| (rel.to_string(), (*kind, Vec::new(), false))).collect::<BTreeMap<_, _>>();
        let main = ("main.qwe", EntryKind::Code);
        let clean = crate::check::Analysis::default();
        assert_eq!(sealed_check(&clean, &packed(&[main, ("data/app.db", EntryKind::Data), ("logo.png", EntryKind::Asset)])), Some(SealedCheck { held: false }));
        assert_eq!(sealed_check(&clean, &packed(&[main, ("data/w.qwe", EntryKind::Data)])), None);
        assert_eq!(sealed_check(&clean, &packed(&[main, ("public/W.QWER", EntryKind::Asset)])), None);
        let held = packed(&[main, (crate::confirm::FILE, EntryKind::Code)]);
        assert_eq!(sealed_check(&clean, &held), Some(SealedCheck { held: true }));
        let said = crate::check::Diagnostic { kind: crate::check::Concern::Plain, file: "k.qwe".into(), line: 1, severity: crate::check::Severity::Warning, message: "m".into() };
        let untaken = crate::check::Analysis { untaken: vec![said.clone()], ..Default::default() };
        let unread = crate::check::Analysis { unread: vec![(said, "split it".into())], ..Default::default() };
        for a in [&untaken, &unread] {
            assert_eq!(sealed_check(a, &held), None);
            assert_eq!(sealed_check(a, &packed(&[main])), Some(SealedCheck { held: false }));
        }
    }

    /// A Mach-O header for `cpu` with one segment of the sections whose contents are at `at`, and
    /// 4 KB in all.
    fn macho(cpu: u32, at: &[u32]) -> Vec<u8> {
        let size = 72 + 80 * at.len() as u32;
        let mut b = vec![0xcf, 0xfa, 0xed, 0xfe];
        for n in [cpu, 0, 2, 1, size, 0, 0, 0x19, size] {
            b.extend_from_slice(&n.to_le_bytes());
        }
        b.resize(32 + 64, 0);
        b.extend_from_slice(&(at.len() as u32).to_le_bytes());
        b.resize(32 + 72, 0);
        for from in at {
            b.extend_from_slice(&[0; 48]);
            b.extend_from_slice(&from.to_le_bytes());
            b.extend_from_slice(&[0; 28]);
        }
        b.resize(4096, 0);
        b
    }

    // Q-2212 (FEEDBACK43.md; branch feedback43-drivers): the command `--binary` adds went over the
    // program's first function where the headers had less room than it takes.
    #[test]
    fn q2212_a_macos_runner_with_no_room_for_the_section_is_refused() {
        const ARM64: u32 = 0x0100_000c;
        let end = 32 + 72 + 160;
        // The first of its sections in the file counts, in any order; one with no contents does not.
        assert_eq!(macho_room(&macho(ARM64, &[end + 900, end + 152])), Some(152));
        assert_eq!(macho_room(&macho(ARM64, &[0, end + 151])), Some(151));
        // No such file: a 32-bit one, one for several processors, another system's, none.
        for other in [&[0xce, 0xfa, 0xed, 0xfe][..], &[0xca, 0xfe, 0xba, 0xbe], b"\x7fELF", b"MZ", b""] {
            assert_eq!(macho_room(other), None, "{:?}", other);
        }
        // The room at the limit, one under it, what every Quillo to 0.9.6 had, and none.
        assert_eq!(room_for_the_section(&macho(ARM64, &[end + 900, end + 152])), Ok(()));
        for room in [151, 80, 0] {
            let e = room_for_the_section(&macho(ARM64, &[0, end + room])).unwrap_err();
            assert!(e.contains(&format!("has {} bytes of room where the program's section needs 152", room)), "{}", e);
        }
        // An Intel one's payload goes after its end.
        assert_eq!(room_for_the_section(&macho(0x0100_0007, &[0, end])), Ok(()));
        // Headers cut short, or that say what cannot be: an error, never a panic.
        let whole = macho(ARM64, &[end + 900, end + 152]);
        for n in 0..end as usize {
            assert!(n < 8 || room_for_the_section(&whole[..n]).is_err(), "cut at {}", n);
        }
        for (at, what) in [(16, "commands"), (20, "their size"), (36, "a command's size"), (96, "sections")] {
            for n in [u32::MAX, 0x7fff_ffff, 10_000] {
                let mut b = whole.clone();
                b[at..at + 4].copy_from_slice(&n.to_le_bytes());
                assert!(room_for_the_section(&b).is_err(), "{} {}", n, what);
            }
        }
        let mut b = whole.clone();
        b[36..40].copy_from_slice(&0u32.to_le_bytes());
        assert!(room_for_the_section(&b).is_err(), "a command of no size");
    }

    // A release is held to the releases' own keys, which are not the catalog's (FEEDBACK117.md,
    // Q-1873 and Q-1874, the user's decision 14 of 2026-12-15; branch feedback123-130).
    #[test]
    fn q1874_quillos_releases_are_held_to_the_releases_keys() {
        let github = "https://github.com/quillolang/quillo/releases/download/v0.9.4";
        // GitHub's own, and a mirror over https, which is a copy of them.
        for (base, mirror) in [(github, false), ("https://mirror.example/rel", true), ("HTTPS://mirror.example/rel", true), ("ftp://mirror.example/rel", true), ("", true)] {
            assert_eq!(release_keys_of(None, base, mirror), Ok(Some(Keys::releases())), "{}", base);
            assert_eq!(release_keys_of(Some(" \n".into()), base, mirror), Ok(Some(Keys::releases())), "{}", base);
        }
        assert_ne!(Keys::releases(), Keys::quillos());
        // A mirror on plain http is a developer's own builds: no keys, in any case of letters.
        for base in ["http://127.0.0.1:9/rel", "HTTP://127.0.0.1:9/rel", "http:"] {
            assert_eq!(release_keys_of(None, base, true), Ok(None), "{}", base);
        }
        // Not a mirror: Quillo's own, whatever the address begins with.
        assert_eq!(release_keys_of(None, "http://github.example", false), Ok(Some(Keys::releases())));
    }

    #[test]
    fn q1874_a_mirrors_named_keys_are_its_own_and_only_a_mirrors() {
        let ed = crate::crypto::b64url(&[7u8; 32]);
        let ml = crate::crypto::b64url(&[9u8; 1952]);
        let one = Keys { ed25519: vec![vec![7; 32]], mldsa65: vec![] };
        let two = Keys { ed25519: vec![vec![7; 32]], mldsa65: vec![vec![9; 1952]] };
        // Over http too: a mirror that names keys is held to them.
        for base in ["https://mirror.example/rel", "http://127.0.0.1:9/rel"] {
            assert_eq!(release_keys_of(Some(ed.clone()), base, true), Ok(Some(one.clone())));
            assert_eq!(release_keys_of(Some(format!("{},{}", ed, ml)), base, true), Ok(Some(two.clone())));
        }
        // The catalog's public keys named for a mirror are that mirror's keys, as any others.
        let catalogs = Keys::quillos();
        let named = format!("{},{}", crate::crypto::b64url(&catalogs.ed25519[0]), crate::crypto::b64url(&catalogs.mldsa65[0]));
        assert_eq!(release_keys_of(Some(named), "https://mirror.example/rel", true), Ok(Some(catalogs)));
        // No mirror: keys alone are refused, and what is no key is said.
        let said = release_keys_of(Some(ed.clone()), "https://github.com/x", false).unwrap_err();
        assert!(said.contains("`QUILLO_RELEASE_KEY` names the keys of a mirror: set `QUILLO_RELEASE_URL`"), "{}", said);
        for bad in ["abc", &format!("{},", ed), &format!("{},{},x", ed, ml), "\u{43a}\u{43b}\u{44e}\u{447}"] {
            let said = release_keys_of(Some(bad.to_string()), "https://mirror.example/rel", true).unwrap_err();
            assert!(said.starts_with("`QUILLO_RELEASE_KEY`: ") && said.contains("is not a key: an Ed25519 public key"), "{}", said);
        }
    }
}
