//! Cached client JS artifacts under `.quillo/client/` written by `quillo build` and loaded
//! automatically by `quillo run` (`Q-1534`, `Q-909`).

use crate::client::{self, bundle_for_states_with_chunks, hash_text, PageRef, RuntimeFile, RuntimePart};
use crate::error::QuilloError;
use crate::interp::Interp;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

// 2: the manifest holds each file's SHA-256 and the `PUBLIC_...` values written, and is signed
// with this user's key (`manifest.mac`; FEEDBACK107.md, Q-1578, Q-1584; branch feedback107-109).
const MANIFEST_VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct ClientManifest {
    version: u32,
    quillo_version: String,
    runtime_sha256: String,
    base: String,
    source_hash: String,
    whole_bundle: String,
    runtime: Option<CachedRuntime>,
    recovery: Option<CachedFile>,
    devtools: Option<CachedFile>,
    chunks: HashMap<String, String>,
    bundles: Vec<CachedBundle>,
    all_states: Vec<String>,
    /// Each file written, by its path in `.quillo/client`, and the SHA-256 of what it holds.
    #[serde(default)]
    files: BTreeMap<String, String>,
    /// Each `PUBLIC_...` variable the bundles hold, and the SHA-256 of its value (None: unset).
    #[serde(default)]
    public_env: BTreeMap<String, Option<String>>,
}

#[derive(Serialize, Deserialize)]
struct CachedRuntimePart {
    hash: String,
    file: String,
    #[serde(default)]
    units: Vec<usize>,
}

#[derive(Serialize, Deserialize)]
struct CachedRuntime {
    hash: String,
    file: String,
    exported: Vec<String>,
    keep: Vec<bool>,
    #[serde(default)]
    parts: Vec<CachedRuntimePart>,
}

#[derive(Serialize, Deserialize)]
struct CachedFile {
    hash: String,
    file: String,
}

#[derive(Serialize, Deserialize)]
struct CachedBundle {
    roots_key: String,
    set_key: String,
    set: Vec<String>,
    hash: String,
    file: String,
    split: bool,
    #[serde(default)]
    rt_parts: Vec<String>,
    styles: Vec<String>,
    libs: Vec<String>,
    hints: String,
    t_keys: Option<Vec<String>>,
    states: Vec<String>,
}

struct RouteRow {
    label: String,
    detail: String,
    raw: usize,
    gzip: usize,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn gzip_size(parts: &[&str]) -> usize {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    for p in parts {
        let _ = enc.write_all(p.as_bytes());
    }
    enc.finish().map_or(0, |v| v.len())
}

fn format_route_path(segs: &[crate::ast::Seg]) -> String {
    if segs.is_empty() {
        return "/".to_string();
    }
    let mut s = String::new();
    for seg in segs {
        s.push('/');
        match seg {
            crate::ast::Seg::Lit(l) => s.push_str(l),
            // As the path writes it (FEEDBACK127.md, Q-2073; branch feedback123-130).
            crate::ast::Seg::Param(name, ty, prefix) => s.push_str(&format!("{}{}:{}", prefix, name, ty.as_deref().unwrap_or("str"))),
            crate::ast::Seg::Rest(name) => s.push_str(&format!("{}:path", name)),
        }
    }
    s
}

/// Computes the deterministic cache key from Quillo version, runtime SHA-256, `--base`,
/// and every loaded source file's relative path + content SHA-256.
/// The files of the programs it mounts or calls as services, and those reached through a link,
/// count too, each once by where it is (FEEDBACK107.md, Q-1584; branch feedback107-109).
pub fn source_hash(it: &Interp) -> String {
    let canon_base = std::fs::canonicalize(it.src_dir()).unwrap_or_else(|_| it.src_dir().to_path_buf());
    let mut files: Vec<PathBuf> = it.loaded.iter().cloned().collect();
    files.extend(it.watched.iter().chain(it.via_links.iter()).map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())));
    files.sort();
    files.dedup();
    let mut entries: Vec<(String, String)> = files
        .iter()
        .map(|p| {
            let rel = p
                .strip_prefix(&canon_base)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/");
            let file_sha = std::fs::read(p)
                .map(|b| sha256_hex(&b))
                .unwrap_or_else(|e| format!("err:{e}"));
            (rel, file_sha)
        })
        .collect();
    entries.sort();
    let mut h = Sha256::new();
    h.update(env!("CARGO_PKG_VERSION").as_bytes());
    h.update(b"\0");
    h.update(client::runtime_sha256().as_bytes());
    h.update(b"\0");
    h.update(it.base.as_bytes());
    h.update(b"\0");
    for (rel, fsha) in entries {
        h.update(rel.as_bytes());
        h.update(b"=");
        h.update(fsha.as_bytes());
        h.update(b"\n");
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn cache_dir(it: &Interp) -> PathBuf {
    it.src_dir().join(".quillo/client")
}

/// Where `p` (`.quillo`, or `.quillo/client` in `within`) is, as the system names it, if it is
/// there: a folder, or a link to a folder inside the program's folder `program` (Q-1340's
/// `.quillo -> qstore`), not that folder or one above it, nor one that holds `within`. Asked of
/// the link's end, never followed out: with `.quillo -> ../victim`, `quillo build` deleted
/// `../victim/client` and wrote there (FEEDBACK107.md, Q-1583; branch feedback107-109).
/// `shown`: its name as the program's (for what is said).
fn own_place(p: &Path, shown: &Path, program: &Path, within: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let m = match std::fs::symlink_metadata(p) {
        Err(_) => return Ok(None),
        Ok(m) => m,
    };
    if !m.file_type().is_symlink() {
        if !m.is_dir() {
            return Err(format!("{} is not a folder", shown.display()));
        }
        return std::fs::canonicalize(p).map(Some).map_err(|e| format!("cannot read {}: {}", shown.display(), e));
    }
    let outside = || {
        format!(
            "{} is a symbolic link that leads out of the program's folder: Quillo writes and reads its client cache only in a folder of the program's own",
            shown.display()
        )
    };
    let to = std::fs::canonicalize(p).map_err(|_| outside())?;
    let inside = to != program && crate::statics::holds(program, &to) && !crate::statics::holds(&to, program);
    if !inside || within.is_some_and(|w| crate::statics::holds(&to, w)) || !to.is_dir() {
        return Err(outside());
    }
    // Not the repository's own, nor one that holds it: with `.quillo -> .git`, its history would
    // be where the cache is written (FEEDBACK107.md, Q-1583's second review; branch feedback107-109).
    let in_git = to.strip_prefix(program).is_ok_and(|r| r.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")));
    if in_git || std::fs::symlink_metadata(to.join(".git")).is_ok() {
        return Err(format!(
            "{} is a symbolic link to a git repository's folder: Quillo writes its client cache only in a folder of its own",
            shown.display()
        ));
    }
    Ok(Some(to))
}


/// The first `n` bytes of the regular file `p`, read without following a link.
fn head_of(p: &Path, n: usize) -> Option<Vec<u8>> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW);
    let f = o.open(p).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut b = Vec::with_capacity(n);
    std::io::Read::read_to_end(&mut std::io::Read::take(f, n as u64), &mut b).ok()?;
    Some(b)
}

/// Whether the entry `p` named `name` is what a file browser leaves in a folder it shows: a
/// regular file, never a folder or a link, and by what it holds, not its name alone: Finder's
/// `._*` (AppleDouble, 00 05 16 07) and `.DS_Store` (00 00 00 01 "Bud1"), Windows' `Thumbs.db` and
/// `desktop.ini` under 1 MB. A real `._notes` of the program's was deleted with the cache
/// (FEEDBACK107.md, Q-1583's third and fourth reviews; branch feedback107-109).
fn browser_litter(p: &Path, name: &str) -> bool {
    let Ok(m) = std::fs::symlink_metadata(p) else { return false };
    if !m.is_file() {
        return false;
    }
    if name == ".DS_Store" {
        head_of(p, 8).is_some_and(|h| h == [0, 0, 0, 1, b'B', b'u', b'd', b'1'])
    } else if name.starts_with("._") {
        head_of(p, 4).is_some_and(|h| h == [0, 5, 0x16, 7])
    } else {
        (name.eq_ignore_ascii_case("Thumbs.db") || name.eq_ignore_ascii_case("desktop.ini")) && m.len() < 1 << 20
    }
}

/// Whether `p` is a regular file (no folder, no link).
fn plain_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}

/// Whether the regular file `p` is the whole bundle a Quillo build before 0.8.24 wrote: its
/// opening and its version line (`VERSION="0.8.`), as 0.8.23 wrote them, or, for a program with
/// no component, the empty wrapper it wrote.
fn old_whole_bundle(p: &Path) -> bool {
    let Some(b) = head_of(p, 16 << 20) else { return false };
    let text = String::from_utf8_lossy(&b);
    // A program with no component's: the empty wrapper alone.
    text == "(function () {\n\"use strict\";\n})();\n"
        || text.starts_with("(function () {\n\"use strict\";") && text.contains("class QuilloError extends Error{}") && text.contains("VERSION=\"0.")
}

/// Whether `p` is a folder only the client cache could have made: nothing but its folders `r`,
/// `b`, `c`, `d` (real folders) of `<hash>.js` files and its `quillo.js`, `manifest.json` and
/// `manifest.mac`, each a regular file, and a file browser's litter anywhere (`browser_litter`);
/// with `whole`, a manifest of the cache's, or none, where `quillo.js` is absent or the bundle an
/// earlier Quillo wrote (a build before 0.8.24 that stopped before its manifest). Err names,
/// relative to it, the first thing that is not the cache's. A build replaces, and a failed one
/// deletes, only such a folder: with `.quillo -> app`, a folder `app/client` of the program's was
/// deleted, and with names alone judged, `web/client/quillo.js` of the program's was overwritten
/// and a folder named `quillo.js` deleted (FEEDBACK107.md, Q-1583's second to fourth reviews;
/// branch feedback107-109).
fn cache_made(p: &Path, whole: bool) -> Result<(), String> {
    if !std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
        return Err(String::new());
    }
    let rd = std::fs::read_dir(p).map_err(|_| String::new())?;
    let mut entries: Vec<std::fs::DirEntry> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let n = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        match n.as_str() {
            "r" | "b" | "c" | "d" => {
                if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                    return Err(n);
                }
                let mut inner: Vec<std::fs::DirEntry> = std::fs::read_dir(&path).map_err(|_| n.clone())?.flatten().collect();
                inner.sort_by_key(|f| f.file_name());
                for f in inner {
                    let fname = f.file_name().to_string_lossy().into_owned();
                    let fp = f.path();
                    let ours = fname.strip_suffix(".js").is_some_and(is_hash) && plain_file(&fp);
                    if !ours && !browser_litter(&fp, &fname) {
                        return Err(format!("{n}/{fname}"));
                    }
                }
            }
            "quillo.js" | "manifest.json" | "manifest.mac" => {
                if !plain_file(&path) {
                    return Err(n);
                }
            }
            _ => {
                if !browser_litter(&path, &n) {
                    return Err(n);
                }
            }
        }
    }
    if whole {
        let manifest = p.join("manifest.json");
        if std::fs::symlink_metadata(&manifest).is_ok() {
            if !std::fs::read(&manifest).is_ok_and(|b| serde_json::from_slice::<ClientManifest>(&b).is_ok()) {
                return Err("manifest.json".into());
            }
        } else if std::fs::symlink_metadata(p.join("quillo.js")).is_ok() && !old_whole_bundle(&p.join("quillo.js")) {
            return Err("quillo.js".into());
        }
    }
    Ok(())
}

/// Why the folder at `dir` is not replaced or deleted, if it is not the cache's (`cache_made`),
/// naming what in it is not (Q-1583's third review).
fn not_the_caches(dir: &Path, shown: &Path) -> Option<String> {
    if std::fs::symlink_metadata(dir).is_err() {
        return None;
    }
    let shown = shown.strip_prefix(".").unwrap_or(shown);
    cache_made(dir, true).err().map(|what| {
        if what.is_empty() {
            format!("`{}` is not a folder the client cache can replace", shown.display())
        } else {
            format!(
                "`{}` was not written by Quillo's client cache, so the build will not replace the folder; move it out or delete `{}`",
                shown.join(&what).display(),
                shown.display()
            )
        }
    })
}

/// The real path of the cache folder `dir` (`<program>/.quillo/client`), there or where it is
/// to be made, each part judged by `own_place` (FEEDBACK107.md, Q-1583; branch feedback107-109).
fn cache_place(dir: &Path) -> Result<PathBuf, String> {
    let q = dir.parent().unwrap_or(dir);
    let program = q.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let program = std::fs::canonicalize(program).map_err(|e| format!("cannot read {}: {}", program.display(), e))?;
    let Some(real_q) = own_place(q, q, &program, None)? else {
        return Ok(program.join(".quillo").join("client"));
    };
    let c = real_q.join("client");
    // `.quillo/client` is never a link: what it led to was replaced whole (Q-1583's second review).
    if std::fs::symlink_metadata(&c).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!(
            "{} is a symbolic link: Quillo writes its client cache only in a folder of its own (`.quillo` itself may be a link to one)",
            dir.display()
        ));
    }
    Ok(own_place(&c, dir, &program, Some(&real_q))?.unwrap_or(c))
}

/// Removes `<dir>/.quillo/client`, where `cache_place` says it is, what `quillo build` does when
/// the program does not load (FEEDBACK107.md, Q-1583; branch feedback107-109).
pub fn remove_cache(dir: &Path) -> Result<(), String> {
    let shown = dir.join(".quillo").join("client");
    let c = cache_place(&shown)?;
    if let Some(why) = not_the_caches(&c, &shown) {
        return Err(why);
    }
    match std::fs::remove_dir_all(&c) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("cannot remove {}: {}", c.display(), e)),
        _ => Ok(()),
    }
}

/// A new name beside `p`'s: `client.<what>-<pid>-<random>`.
fn beside(p: &Path, what: &str) -> Result<PathBuf, String> {
    let mut b = [0u8; 8];
    getrandom::getrandom(&mut b).map_err(|e| format!("no random bytes: {e}"))?;
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(p.with_file_name(format!("{}.{}-{}-{}", name, what, std::process::id(), crate::crypto::hex(&b))))
}

/// Removes what builds that stopped half way left beside the cache folder `dir`: any
/// `client.old-*`, and a `client.new-*` of a process that is gone and last changed over an hour
/// ago: a PID alone says nothing of a build in another PID namespace (a container) on the same
/// folder (FEEDBACK107.md, Q-1583's reviews; branch feedback107-109).
fn clear_leftovers(dir: &Path) {
    let (Some(q), Some(name)) = (dir.parent(), dir.file_name().map(|n| n.to_string_lossy().into_owned())) else { return };
    let Ok(rd) = std::fs::read_dir(q) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = n.strip_prefix(&name) else { continue };
        let gone = if rest.starts_with(".old-") {
            true
        } else if let Some(r) = rest.strip_prefix(".new-") {
            let old = newest_change(&e.path()).is_some_and(|t| t.elapsed().is_ok_and(|d| d > std::time::Duration::from_secs(3600)));
            #[cfg(unix)]
            {
                old && r.split('-').next().and_then(|p| p.parse::<i32>().ok()).is_some_and(|pid| {
                    // SAFETY: kill with signal 0 only asks whether the process is there.
                    pid > 0 && unsafe { libc::kill(pid, 0) } == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                })
            }
            #[cfg(not(unix))]
            {
                let _ = (r, old);
                false
            }
        } else {
            false
        };
        if gone && e.file_type().is_ok_and(|t| t.is_dir()) && cache_made(&e.path(), false).is_ok() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// When anything in the folder `p` last changed: it, its entries and theirs (a cache's depth), at
/// most 10,000 looked at; a build still writing in a subfolder leaves the top's time alone
/// (Q-1583's fourth review).
fn newest_change(p: &Path) -> Option<std::time::SystemTime> {
    let mut newest = std::fs::symlink_metadata(p).ok()?.modified().ok()?;
    let mut seen = 0usize;
    let mut todo = vec![(p.to_path_buf(), 0u8)];
    while let Some((d, depth)) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 10_000 {
                return Some(std::time::SystemTime::now());
            }
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            if let Ok(t) = m.modified() {
                newest = newest.max(t);
            }
            if m.is_dir() && depth < 1 {
                todo.push((e.path(), depth + 1));
            }
        }
    }
    Some(newest)
}

/// The cache as it is written: a new folder beside `.quillo/client`, each file made new in it
/// (no link followed) and its SHA-256 noted; removed unless `finish` puts it in place
/// (FEEDBACK107.md, Q-1583; branch feedback107-109).
struct Writer {
    tmp: PathBuf,
    files: BTreeMap<String, String>,
    done: bool,
}

impl Writer {
    /// `dir` as `cache_place` gives it.
    fn new(dir: &Path) -> Result<Writer, String> {
        let q = dir.parent().unwrap_or(dir);
        // Each folder 0755 and file 0644, set so whatever the umask: under root's 027 a service's
        // user could read none of it (Q-1578's third review).
        let open = |p: &Path| {
            #[cfg(unix)]
            std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(|e| format!("cannot set {}: {}", p.display(), e))?;
            Ok::<(), String>(())
        };
        if std::fs::symlink_metadata(q).is_err() {
            std::fs::create_dir(q).map_err(|e| format!("cannot create {}: {}", q.display(), e))?;
            open(q)?;
        }
        clear_leftovers(dir);
        let tmp = beside(dir, "new")?;
        std::fs::create_dir(&tmp).map_err(|e| format!("cannot create {}: {}", tmp.display(), e))?;
        let w = Writer { tmp, files: BTreeMap::new(), done: false };
        open(&w.tmp)?;
        for sub in ["r", "d", "b", "c"] {
            std::fs::create_dir(w.tmp.join(sub)).map_err(|e| format!("cannot create {}/{}: {}", w.tmp.display(), sub, e))?;
            open(&w.tmp.join(sub))?;
        }
        Ok(w)
    }

    fn put(&mut self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        let path = self.tmp.join(rel);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut f| {
                #[cfg(unix)]
                f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
                f.write_all(bytes)
            })
            .map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
        self.files.insert(rel.to_string(), sha256_hex(bytes));
        Ok(())
    }

    /// Puts the new folder at `dir`, the one there before moved aside first and then removed.
    fn finish(mut self, dir: &Path) -> Result<(), String> {
        if std::fs::symlink_metadata(dir).is_ok_and(|m| !m.is_dir()) {
            return Err(format!("{} is not a folder", dir.display()));
        }
        if let Some(why) = not_the_caches(dir, dir) {
            return Err(why);
        }
        let old = if std::fs::symlink_metadata(dir).is_ok() {
            let old = beside(dir, "old")?;
            std::fs::rename(dir, &old).map_err(|e| format!("cannot move {} aside: {}", dir.display(), e))?;
            Some(old)
        } else {
            None
        };
        std::fs::rename(&self.tmp, dir).map_err(|e| format!("cannot put the new client cache at {}: {}", dir.display(), e))?;
        self.done = true;
        if let Some(old) = old {
            let _ = std::fs::remove_dir_all(old);
        }
        Ok(())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_dir_all(&self.tmp);
        }
    }
}

/// Why there is no key for the client cache: none there (or no place for one), or one there that
/// is not this user's alone, which is said (FEEDBACK107.md, Q-1578's second review).
enum NoKey {
    Absent(String),
    NotOwn(String),
}

impl NoKey {
    fn why(&self) -> &str {
        match self {
            NoKey::Absent(w) | NoKey::NotOwn(w) => w,
        }
    }
}

/// This user's key for the client cache, made once: 32 random bytes in the user's own cache
/// folder (`$XDG_CACHE_HOME/quillo`, else `~/.cache/quillo`, on Windows else `%LOCALAPPDATA%\quillo`,
/// as the environment says, never a `.env`), which a repository or an archive cannot bring. A
/// `.quillo/client` signed with another key, or none, is not this user's build, and is not served
/// (FEEDBACK107.md, Q-1578; branch feedback107-109). None where there is no such folder, or it or
/// the key is a link, another user's, or others may write in it (the key: read it).
/// Made only by `quillo build` (`make`); a run reads one there is. Not in the program's folder or
/// one its file builtins reach (`--allow-path`), where an archive could bring it with a manifest
/// signed under it, as the record of built libraries is not (FEEDBACK107.md, Q-1578's review).
fn user_key(program: &Path, make: bool) -> Result<[u8; 32], NoKey> {
    let real = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty() && !crate::dotenv::set_by_file(k)).map(PathBuf::from);
    let dir = real("XDG_CACHE_HOME")
        .map(|c| c.join("quillo"))
        .or_else(|| real("HOME").map(|h| h.join(".cache").join("quillo")))
        .or_else(|| if cfg!(windows) { real("LOCALAPPDATA").map(|h| h.join("quillo")) } else { None })
        .ok_or_else(|| NoKey::Absent("there is no folder for it (HOME or XDG_CACHE_HOME is not set)".into()))?;
    let dir = std::path::absolute(&dir).map_err(|e| NoKey::Absent(e.to_string()))?;
    // Judged before anything is made there.
    let canon = crate::builtins::real_as_made(&dir);
    let mut reach = crate::builtins::allowed_paths();
    reach.extend(std::fs::canonicalize(program).ok());
    if reach.iter().filter(|r| r.parent().is_some()).any(|r| crate::statics::holds(r, &canon)) {
        return Err(NoKey::Absent(format!("{} is in the program's folder, where a repository or an archive could bring one", dir.display())));
    }
    if make {
        let mut made = std::fs::DirBuilder::new();
        made.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut made, 0o700);
        made.create(&dir).map_err(|e| NoKey::Absent(format!("cannot make {}: {}", dir.display(), e)))?;
    } else if std::fs::symlink_metadata(&dir).is_err() {
        return Err(NoKey::Absent(format!("{} is not there", dir.display())));
    }
    let not_own = |p: &Path| {
        NoKey::NotOwn(format!(
            "{} is not this user's alone (another user's, a link, or others may write it; `sudo quillo build` with this HOME makes it root's)",
            p.display()
        ))
    };
    if !private(&dir, 0o022) {
        return Err(not_own(&dir));
    }
    let file = dir.join("client-cache.key");
    if make && std::fs::symlink_metadata(&file).is_err() {
        new_key(&file, 0o600).map_err(|e| NoKey::Absent(format!("cannot make {}: {}", file.display(), e)))?;
    }
    if std::fs::symlink_metadata(&file).is_err() {
        return Err(NoKey::Absent(format!("{} is not there", file.display())));
    }
    if !private(&file, 0o077) {
        return Err(not_own(&file));
    }
    read_key(&file).ok_or_else(|| not_own(&file))
}

/// Where root's `quillo build` records each cache it builds: a file named by the SHA-256 of its
/// manifest, root's, 0644, in folders root's, 0755. Another user's `quillo run` serves a cache
/// wholly root's only where its manifest's record is there, root's alone: what `sudo git clone`,
/// `sudo tar x` or `sudo unzip` brings has none, and no other user can write one. By the manifest,
/// not the folder: a `cp -a` of a release, or a staging folder renamed, keeps its cache; its files
/// are each still checked for their owner and hash. A key every user could read could sign any
/// cache (FEEDBACK107.md, Q-1578's second to fourth reviews; branch feedback107-109).
const RECORDS_DIR: &str = "/var/lib/quillo/caches";

/// How long a record no build has touched is kept: a root build removes older ones.
const RECORD_DAYS: u64 = 180;

/// The record of the manifest `bytes` in `records`.
fn record_path(records: &Path, bytes: &[u8]) -> PathBuf {
    records.join(sha256_hex(bytes))
}

/// Why `d` is not a folder of `owner`'s alone (a real folder, not a link, that no one else may
/// write), if it is not.
fn owners_folder(d: &Path, owner: u32) -> Option<String> {
    let alone = std::fs::symlink_metadata(d).is_ok_and(|m| m.is_dir() && owned_by(&m, Some(owner)));
    (!alone).then(|| format!("{} is not root's alone (a link, another user's, or others may write it)", d.display()))
}

/// What root's build does after the cache is in place (`build_and_write_as`): records its manifest
/// `bytes` in `records` as `owner`'s (root's, 0), each folder on the way made 0755 where missing
/// and checked, never through a link, the record written apart and renamed in (a new time for one
/// there), and records no build touched for `RECORD_DAYS` removed (FEEDBACK107.md, Q-1578's third
/// and fourth reviews; branch feedback107-109).
fn record_build(records: &Path, bytes: &[u8], owner: u32) -> Result<PathBuf, String> {
    let base = records.parent().unwrap_or(records);
    let top = base.parent().unwrap_or(base);
    for d in [top, base, records] {
        if std::fs::symlink_metadata(d).is_err() {
            std::fs::create_dir(d).map_err(|e| format!("cannot make {}: {}", d.display(), e))?;
            #[cfg(unix)]
            std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(|e| format!("cannot set {}: {}", d.display(), e))?;
        }
    }
    for d in [base, records] {
        if let Some(why) = owners_folder(d, owner) {
            return Err(why);
        }
    }
    let file = record_path(records, bytes);
    let tmp = beside(&file, "new")?;
    let wrote = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp).and_then(|mut f| {
        #[cfg(unix)]
        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
        f.write_all(sha256_hex(bytes).as_bytes())
    });
    let put = wrote.and_then(|_| std::fs::rename(&tmp, &file));
    if put.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    put.map_err(|e| format!("cannot write {}: {}", file.display(), e))?;
    if let Ok(rd) = std::fs::read_dir(records) {
        let limit = std::time::Duration::from_secs(RECORD_DAYS * 24 * 3600);
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let stale = std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|d| d > limit)));
            if stale && n.len() == 64 && n.bytes().all(|c| c.is_ascii_hexdigit()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(file)
}

/// Whether the record of the manifest `bytes` in `records` is there, `owner`'s alone (it, its
/// folder and the one above), and names it; why not, if not.
fn record_ok(records: &Path, bytes: &[u8], owner: Option<u32>) -> Result<(), String> {
    let file = record_path(records, bytes);
    if std::fs::symlink_metadata(&file).is_err() {
        return Err(format!("there is no root record at {}; build it with `sudo quillo build`", file.display()));
    }
    let alone = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| owned_by(&m, owner));
    let base = records.parent().unwrap_or(records);
    if !alone(base) || !alone(records) || !alone(&file) || !plain_file(&file) {
        return Err(format!("the root record at {} is not root's alone (a link, another user's, or others may write it)", file.display()));
    }
    match read_key_text(&file) {
        Some(t) if t.trim() == sha256_hex(bytes) => Ok(()),
        _ => Err(format!("the root record at {} is not this build's; build it again with `sudo quillo build`", file.display())),
    }
}

/// A small file's text, read without following a link.
fn read_key_text(file: &Path) -> Option<String> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW);
    let mut t = String::new();
    std::io::Read::read_to_string(&mut o.open(file).ok()?, &mut t).ok()?;
    Some(t)
}

/// Whether this process is root's (whose builds are recorded, never signed with a key in a HOME
/// that `sudo` kept: Q-1578's second review).
fn is_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    false
}

/// The key this process's builds sign with and its runs check first: any user's but root's, whose
/// builds are recorded instead (`record_build`).
fn own_key(program: &Path, make: bool) -> Result<[u8; 32], NoKey> {
    if is_root() {
        Err(NoKey::Absent(format!("root's builds are recorded in {RECORDS_DIR}, not signed")))
    } else {
        user_key(program, make)
    }
}

/// 32 random bytes, a new file at `file` with `mode`, put in place only where none is: two first
/// builds keep the one made first.
fn new_key(file: &Path, mode: u32) -> std::io::Result<()> {
    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key).map_err(|e| std::io::Error::other(e.to_string()))?;
    let tmp = beside(file, "new").map_err(std::io::Error::other)?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, mode);
    #[cfg(not(unix))]
    let _ = mode;
    let wrote = o.open(&tmp).and_then(|mut f| f.write_all(&key));
    #[cfg(unix)]
    if wrote.is_ok() {
        // As asked, whatever the umask.
        let _ = std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(mode));
    }
    let linked = wrote.and_then(|_| std::fs::hard_link(&tmp, file));
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// A key file's 32 bytes, read without following a link.
fn read_key(file: &Path) -> Option<[u8; 32]> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW);
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut o.open(file).ok()?, &mut bytes).ok()?;
    bytes.try_into().ok()
}

/// Whether `p` is this user's, no link, with none of `mode`'s bits.
fn private(p: &Path, mode: u32) -> bool {
    let Ok(m) = std::fs::symlink_metadata(p) else { return false };
    if m.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        m.uid() == unsafe { libc::geteuid() } && m.mode() & mode == 0
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        true
    }
}

/// The signature of a manifest's text under this user's key.
fn manifest_mac(key: &[u8; 32], manifest: &[u8]) -> String {
    let mut msg = b"quillo client cache\0".to_vec();
    msg.extend_from_slice(manifest);
    crate::crypto::hex(&crate::crypto::hmac_sha256(key, &msg))
}

/// The `PUBLIC_...` variables the program's bundles hold, each with the SHA-256 of its value
/// now (FEEDBACK107.md, Q-1584; branch feedback107-109).
fn public_env_now(names: impl Iterator<Item = String>) -> BTreeMap<String, Option<String>> {
    names.map(|n| {
        let v = std::env::var(&n).ok().map(|v| sha256_hex(v.as_bytes()));
        (n, v)
    }).collect()
}

/// Writes `.quillo/client/` for a loaded program, prints the per-route size table,
/// and enforces `--max-js` if specified.
/// Written in a new folder beside it and put in place whole, signed with this user's key
/// (FEEDBACK107.md, Q-1578, Q-1583; branch feedback107-109).
/// What `quillo build` made of a GET route it asked for its page (`render_pages`).
#[derive(Debug, PartialEq)]
pub enum Rendered {
    /// A page: the bundle of what it rendered is kept.
    Page,
    /// An answer that is no page (JSON, text, a file), or a page with no browser code.
    NoPage,
    /// Another status than 200: a redirect to a sign-in, a 404 the route made, an error.
    Status(u16),
}

/// The path of a route `quillo build` asks for its page: a GET with no parameter in its path,
/// not declared `writes`. None for every other route.
fn page_path(r: &crate::ast::RouteDef) -> Option<String> {
    if r.method != "GET" || r.writes {
        return None;
    }
    let mut path = String::new();
    for seg in &r.path {
        match seg {
            crate::ast::Seg::Lit(l) => {
                path.push('/');
                path.push_str(l);
            }
            _ => return None,
        }
    }
    Some(if path.is_empty() { "/".to_string() } else { path })
}

/// Asks the program for each page `quillo build` can ask for with nothing known of a visitor,
/// so that the bundles those pages need are made, and then kept by `build_and_write` under
/// what each page rendered, which is what a running server looks a bundle up by. Before, the
/// cache held a bundle for the components a route's body names, a page asks for the bundle of
/// the components it rendered, and the two are the same key only for a page of one component
/// with none inside it: every other page's bundle was compiled again on its first visit after
/// each start, in each instance (FEEDBACK130.md, Q-2132; branch feedback123-130; the user's
/// decision of 2026-12-15: `quillo build` keeps the bundle of each page it can render, the GET
/// routes with no parameter).
///
/// A route is asked as a visitor with no cookie would ask, from this machine, once. Not
/// asked: a route with a parameter (no value is known), a route of another method, a GET
/// declared `writes`, a path a mounted program or another service answers, and anything when
/// the program's pages share one bundle (`moves_in_place`). Each route asked, as written, and
/// what came of it.
pub fn render_pages(it: &mut Interp) -> Vec<(String, Rendered)> {
    if it.site.in_place {
        return Vec::new();
    }
    let under = |path: &str, prefix: &str| path == prefix || path.starts_with(&format!("{}/", prefix));
    let asked: Vec<(String, String)> = it
        .routes
        .iter()
        .filter_map(|r| page_path(r).map(|path| (format!("{} {}", r.method, format_route_path(&r.path)), path)))
        .filter(|(_, path)| !it.mounts.iter().any(|(p, _)| under(path, p)) && !it.remote_mounts.iter().any(|(p, _)| under(path, p)))
        .collect();
    let mut made = Vec::with_capacity(asked.len());
    let mut seen = std::collections::HashSet::new();
    for (label, path) in asked {
        // Two routes of one path (a guarded group's and an open one) are one request.
        if !seen.insert(path.clone()) {
            continue;
        }
        let req = crate::server::HttpRequest {
            method: "GET".into(),
            url: path,
            headers: vec![("host".into(), "localhost".into()), ("accept".into(), "text/html".into())],
            body: Vec::new(),
            remote: "127.0.0.1".into(),
        };
        let before = it.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).kept().0.len();
        let resp = it.handle(&req);
        let after = it.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).kept().0.len();
        let page = resp.sent("content-type").is_some_and(|t| t.starts_with("text/html")) && (after > before || String::from_utf8_lossy(&resp.body).contains("/_quillo/b/"));
        made.push((
            label,
            match resp.status {
                200 if page => Rendered::Page,
                200 => Rendered::NoPage,
                status => Rendered::Status(status),
            },
        ));
    }
    made
}

/// What `quillo build` says of the pages it asked for: how many have their bundles kept, and
/// each route that answered with an error of the server's, which a build with no database or
/// no secret gives. A redirect, a refusal and what is no page are a route's ordinary answers
/// to a visitor nothing is known of, and are not said.
pub fn rendered_said(made: &[(String, Rendered)]) -> Vec<String> {
    let pages = made.iter().filter(|(_, r)| *r == Rendered::Page).count();
    let mut said = Vec::new();
    if pages > 0 {
        said.push(match pages {
            1 => "  1 page rendered: its bundle is kept, so its first visit after a start compiles nothing".to_string(),
            n => format!("  {} pages rendered: their bundles are kept, so their first visits after a start compile nothing", n),
        });
    }
    for (label, r) in made {
        if let Rendered::Status(status @ 500..=599) = r {
            said.push(format!("  {} answered {} here, so its bundle is not kept: its first visit after each start compiles it", label, status));
        }
    }
    said
}

pub fn build_and_write(it: &Interp, max_js: Option<usize>) -> Result<(), String> {
    build_and_write_as(it, max_js, is_root().then_some((Path::new(RECORDS_DIR), 0)))
}

/// `build_and_write`, as root (`records` and its owner given) or as any other user (None): root's
/// build records its manifest and signs nothing (FEEDBACK107.md, Q-1578's fourth review).
fn build_and_write_as(it: &Interp, max_js: Option<usize>, root: Option<(&Path, u32)>) -> Result<(), String> {
    let dir = cache_dir(it);
    let place = cache_place(&dir)?;
    if let Some(why) = not_the_caches(&place, &dir) {
        return Err(why);
    }
    let mut out = Writer::new(&place)?;

    let whole_js = it.client_js();
    let rt_opt = it.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).runtime.clone();
    let all_states = client::all_states(it);

    out.put("quillo.js", whole_js.as_bytes())?;

    let mut cached_runtime = None;
    let mut cached_recovery = None;
    let mut cached_devtools = None;
    let mut rt_raw = 0usize;
    let mut rt_str: Option<Arc<String>> = None;

    let mut rt_part_strs: HashMap<String, Arc<String>> = HashMap::new();

    if let Some(rt) = &rt_opt {
        let rt_rel = format!("r/{}.js", rt.hash);
        out.put(&rt_rel, rt.js.as_bytes())?;
        rt_raw = rt.js.len();
        rt_str = Some(rt.js.clone());
        let mut cached_parts = Vec::with_capacity(rt.parts.len());
        for p in &rt.parts {
            let p_rel = format!("r/{}.js", p.hash);
            out.put(&p_rel, p.js.as_bytes())?;
            rt_part_strs.insert(p.hash.clone(), p.js.clone());
            let unit_indices: Vec<usize> = p.units.iter().enumerate().filter_map(|(i, &u)| u.then_some(i)).collect();
            cached_parts.push(CachedRuntimePart { hash: p.hash.clone(), file: p_rel, units: unit_indices });
        }
        cached_runtime = Some(CachedRuntime {
            hash: rt.hash.clone(),
            file: rt_rel,
            exported: rt.exported_sorted(),
            keep: rt.keep_slice().to_vec(),
            parts: cached_parts,
        });
        if let Some((rec_hash, rec_js)) = &rt.rec {
            let rec_rel = format!("r/{}.js", rec_hash);
            out.put(&rec_rel, rec_js.as_bytes())?;
            cached_recovery = Some(CachedFile { hash: rec_hash.clone(), file: rec_rel });
        }
        if let Some((tools_hash, tools_js)) = &rt.tools {
            let tools_rel = format!("d/{}.js", tools_hash);
            out.put(&tools_rel, tools_js.as_bytes())?;
            cached_devtools = Some(CachedFile { hash: tools_hash.clone(), file: tools_rel });
        }
    }

    let mut chunks_map: HashMap<String, String> = HashMap::new();
    let mut bundles_out: Vec<CachedBundle> = Vec::new();
    let mut seen_roots: HashMap<String, (String, bool, usize, usize)> = HashMap::new();
    let mut route_rows: Vec<RouteRow> = Vec::new();

    for r in it.routes.iter() {
        if r.method == crate::ast::GUARD_METHOD {
            continue;
        }
        let label = format!("{} {}", r.method, format_route_path(&r.path));
        if it.site.in_place {
            route_rows.push(RouteRow {
                label,
                detail: "quillo.js".to_string(),
                raw: whole_js.len(),
                gzip: gzip_size(&[whole_js.as_str()]),
            });
            continue;
        }
        let roots = client::route_component_roots(it, &r.body);
        if roots.is_empty() {
            route_rows.push(RouteRow {
                label,
                detail: "(none)".to_string(),
                raw: 0,
                gzip: 0,
            });
            continue;
        }
        let roots_key = roots.join(",");
        let (hash, split, raw, gz) = if let Some(cached) = seen_roots.get(&roots_key) {
            cached.clone()
        } else {
            let (bundle, states, chunks, lazy_key) = bundle_for_states_with_chunks(it, &roots, rt_opt.as_deref())
                .map_err(|e| e.to_string())?;
            for (ch_hash, ch_js) in chunks {
                if !chunks_map.contains_key(&ch_hash) {
                    let ch_rel = format!("c/{}.js", ch_hash);
                    out.put(&ch_rel, ch_js.as_bytes())?;
                    chunks_map.insert(ch_hash, ch_rel);
                }
            }
            let b_hash = hash_text(&bundle.js);
            let b_rel = format!("b/{}.js", b_hash);
            out.put(&b_rel, bundle.js.as_bytes())?;
            let part_refs: Vec<&str> = bundle
                .rt_parts
                .iter()
                .filter_map(|h| rt_part_strs.get(h).map(|s| s.as_str()))
                .collect();
            let parts_raw: usize = part_refs.iter().map(|s| s.len()).sum();
            let initial_raw = if bundle.split { rt_raw + parts_raw + bundle.js.len() } else { bundle.js.len() };
            let initial_gz = if bundle.split {
                let mut gz_parts: Vec<&str> = vec![rt_str.as_deref().map_or("", String::as_str)];
                gz_parts.extend(part_refs);
                gz_parts.push(&bundle.js);
                gzip_size(&gz_parts)
            } else {
                gzip_size(&[&bundle.js])
            };
            let mut set_key = bundle.set.join(",");
            if !lazy_key.is_empty() {
                set_key.push_str(";lazy=");
                set_key.push_str(&lazy_key);
            }
            bundles_out.push(CachedBundle {
                roots_key: roots_key.clone(),
                set_key,
                set: bundle.set,
                hash: b_hash.clone(),
                file: b_rel,
                split: bundle.split,
                rt_parts: bundle.rt_parts,
                styles: bundle.styles,
                libs: bundle.libs,
                hints: bundle.hints,
                t_keys: bundle.t_keys.map(|v| (*v).clone()),
                states: (*states).clone(),
            });
            let entry = (b_hash, bundle.split, initial_raw, initial_gz);
            seen_roots.insert(roots_key.clone(), entry.clone());
            entry
        };
        route_rows.push(RouteRow {
            label,
            detail: if split { format!("b/{hash}.js (+runtime)") } else { format!("b/{hash}.js") },
            raw,
            gzip: gz,
        });
    }

    // The bundles of the pages rendered before this (`render_pages`), each under the components
    // its page rendered: the key a running server asks by (FEEDBACK130.md, Q-2132; branch
    // feedback123-130). A bundle the routes' own roots gave above is the same file.
    let (pages, lazy) = it.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).kept();
    for (ch_hash, ch_js) in lazy {
        if !chunks_map.contains_key(&ch_hash) {
            let ch_rel = format!("c/{}.js", ch_hash);
            out.put(&ch_rel, ch_js.as_bytes())?;
            chunks_map.insert(ch_hash, ch_rel);
        }
    }
    for (roots_key, set_key, page, js) in pages {
        if seen_roots.contains_key(&roots_key) {
            continue;
        }
        let b_rel = format!("b/{}.js", page.hash);
        if !out.files.contains_key(&b_rel) {
            out.put(&b_rel, js.as_bytes())?;
        }
        let set = set_key.split(";lazy=").next().unwrap_or("").split(',').map(str::to_string).collect();
        bundles_out.push(CachedBundle {
            roots_key,
            set_key,
            set,
            hash: page.hash,
            file: b_rel,
            split: page.split,
            rt_parts: page.rt_parts,
            styles: page.styles,
            libs: page.libs,
            hints: page.hints,
            t_keys: page.t_keys.map(|v| (*v).clone()),
            states: (*page.states).clone(),
        });
    }

    let manifest = ClientManifest {
        version: MANIFEST_VERSION,
        quillo_version: env!("CARGO_PKG_VERSION").to_string(),
        runtime_sha256: client::runtime_sha256(),
        base: it.base.clone(),
        source_hash: source_hash(it),
        whole_bundle: "quillo.js".to_string(),
        runtime: cached_runtime,
        recovery: cached_recovery,
        devtools: cached_devtools,
        chunks: chunks_map.clone(),
        bundles: bundles_out,
        all_states: (*all_states).clone(),
        files: out.files.clone(),
        public_env: public_env_now(client::PUBLIC_READ.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().cloned()),
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("cannot encode manifest: {e}"))?;
    out.put("manifest.json", manifest_json.as_bytes())?;
    if root.is_none() {
        match own_key(it.src_dir(), true) {
            Ok(key) => out.put("manifest.mac", manifest_mac(&key, manifest_json.as_bytes()).as_bytes())?,
            Err(no) => eprintln!(
                "quillo: no key for the client cache: {}; `quillo run` compiles the client at start instead of using {}",
                no.why(),
                dir.display()
            ),
        }
    }
    out.finish(&place)?;
    // Root's build, recorded where only root writes (Q-1578's third review).
    if let Some((records, owner)) = root {
        if let Err(e) = record_build(records, manifest_json.as_bytes(), owner) {
            eprintln!("quillo: {e}; another user's `quillo run` compiles the client at start instead of using {}", dir.display());
        }
    }

    let whole_gz = gzip_size(&[whole_js.as_str()]);
    println!("client bundles in {}:", dir.display());
    if let Some(rt) = &rt_opt {
        let rt_gz = gzip_size(&[rt.js.as_str()]);
        println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "shared runtime", format!("r/{}.js", rt.hash), rt.js.len(), rt_gz);
        for p in &rt.parts {
            println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "runtime part", format!("r/{}.js", p.hash), p.js.len(), gzip_size(&[p.js.as_str()]));
        }
        if let Some((rec_h, rec_js)) = &rt.rec {
            println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "lazy recovery", format!("r/{}.js", rec_h), rec_js.len(), gzip_size(&[rec_js.as_str()]));
        }
        if let Some((tools_h, tools_js)) = &rt.tools {
            println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "lazy devtools", format!("d/{}.js", tools_h), tools_js.len(), gzip_size(&[tools_js.as_str()]));
        }
    }
    for row in &route_rows {
        println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", row.label, row.detail, row.raw, row.gzip);
    }
    for (h, rel) in &chunks_map {
        if let Ok(text) = std::fs::read_to_string(dir.join(rel)) {
            println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", format!("lazy chunk {}", &h[..8.min(h.len())]), rel, text.len(), gzip_size(&[text.as_str()]));
        }
    }
    println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "whole bundle", "quillo.js", whole_js.len(), whole_gz);

    if let Some(limit) = max_js {
        for row in &route_rows {
            if row.raw > limit {
                return Err(format!(
                    "route {} initial JS is {} bytes (gzip {} bytes), exceeding --max-js {} bytes",
                    row.label, row.raw, row.gzip, limit
                ));
            }
        }
        if route_rows.is_empty() && whole_js.len() > limit {
            return Err(format!(
                "whole client bundle is {} bytes (gzip {} bytes), exceeding --max-js {} bytes",
                whole_js.len(), whole_gz, limit
            ));
        }
    }
    Ok(())
}

/// Attempts to load `.quillo/client/` into `it` if present and matching the current program.
/// Returns `Ok(true)` if loaded, `Ok(false)` to fall back to in-memory compilation, or `Err`
/// when `--no-build` is set and an existing `.quillo/client/` cache is stale or incomplete.
/// Only a cache this user's `quillo build` wrote on this machine (signed with its key), or one
/// the verified payload of this binary holds, is served; its files are named by their hashes,
/// none by a path from the manifest, and each must hold what the manifest says. One brought by
/// a repository or an archive is compiled again in memory, said once (FEEDBACK107.md, Q-1578;
/// branch feedback107-109).
pub fn try_load_cached(it: &mut Interp) -> Result<bool, QuilloError> {
    if client::DEV.load(Ordering::Relaxed)
        || client::covering()
        || client::REBUILD_CLIENT_CACHE.load(Ordering::Relaxed)
    {
        return Ok(false);
    }
    let shown = cache_dir(it);
    let quillo_dir = shown.parent().unwrap_or(&shown).to_path_buf();
    if std::fs::symlink_metadata(&quillo_dir).is_err() || std::fs::symlink_metadata(&shown).is_err() {
        return Ok(false);
    }
    let dir = match cache_place(&shown) {
        Ok(d) => d,
        Err(why) => {
            not_served(&why);
            return Ok(false);
        }
    };
    try_load_as(it, &shown, &dir, root_owner(), Path::new(RECORDS_DIR))
}

/// The owner whose `.quillo/client` this process serves without its own key, when recorded:
/// root's, built by `sudo quillo build` and served by a service's user or root itself. None on
/// Windows (FEEDBACK107.md, Q-1578's reviews; branch feedback107-109).
fn root_owner() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(0)
    }
    #[cfg(not(unix))]
    None
}

/// Whether `m` is a folder or file of `owner`'s, no link, that no one else may write.
fn owned_by(m: &std::fs::Metadata, owner: Option<u32>) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        owner.is_some_and(|o| !m.file_type().is_symlink() && m.uid() == o && m.mode() & 0o022 == 0)
    }
    #[cfg(not(unix))]
    {
        let _ = (m, owner);
        false
    }
}

/// `try_load_cached` of the cache at `dir` (where `shown` leads), trusting one wholly of
/// `owner`'s, recorded in `records`, besides this user's own.
fn try_load_as(it: &mut Interp, shown: &Path, dir: &Path, owner: Option<u32>, records: &Path) -> Result<bool, QuilloError> {
    let no_build = crate::native::NO_BUILD.load(Ordering::Relaxed);
    // One reason for each cause, said after `.quillo/client`: ``.quillo/client was built by quillo
    // 0.8.22, and this is 0.8.23``, ``… is missing r/d624dda5281f3b3c.js`` (FEEDBACK108.md, Q-1695;
    // branch feedback107-109).
    let stale = |why: &str| -> Result<bool, QuilloError> {
        if no_build {
            Err(QuilloError::new(format!(".quillo/client{why} (--no-build compiles nothing: run `quillo build` again)"), 0))
        } else {
            Ok(false)
        }
    };
    let manifest_bytes = match read_own(dir, "manifest.json", None) {
        Some(b) => b,
        None => return stale(" has no manifest.json"),
    };
    let manifest: ClientManifest = match serde_json::from_slice(&manifest_bytes) {
        Ok(m) => m,
        Err(_) => return stale("'s manifest.json cannot be read"),
    };
    if manifest.version != MANIFEST_VERSION {
        return stale(&format!(" was written in another form (manifest {}, and this quillo reads {})", manifest.version, MANIFEST_VERSION));
    }
    if manifest.quillo_version != env!("CARGO_PKG_VERSION") {
        return stale(&format!(" was built by quillo {}, and this is {}", said(&manifest.quillo_version), env!("CARGO_PKG_VERSION")));
    }
    if manifest.runtime_sha256 != client::runtime_sha256() {
        return stale(&format!(" was built by another build of quillo {} (its browser runtime differs)", env!("CARGO_PKG_VERSION")));
    }
    if manifest.base != it.base {
        let base = |b: &str| if b.is_empty() { "the root".to_string() } else { format!("`{}`", said(b)) };
        return stale(&format!(" was built for the program mounted at {}, and it is at {}", base(&manifest.base), base(&it.base)));
    }
    if manifest.source_hash != source_hash(it) {
        return stale(&format!(" was built from other source ({})", changed_since(it, dir)));
    }
    // Whose it is first: a manifest from elsewhere stops nothing (Q-1578's review).
    let by_owner = match signed_here(dir, &manifest_bytes, it.src_dir(), owner, records) {
        Ok(o) => o,
        // Root's folder, and why it is not served: said on the server's stderr alone (Q-1578's
        // third review).
        Err(Some(why)) => {
            not_served(&format!("{} is root's, but {}", shown.display(), why));
            return Ok(false);
        }
        Err(None) => {
            // Why this user's key is none, where it is not theirs (`sudo quillo build` with their
            // HOME; Q-1578's second review).
            let why = match own_key(it.src_dir(), false) {
                Err(NoKey::NotOwn(w)) => format!(" (and {w})"),
                _ => String::new(),
            };
            not_served(&format!(
                "{} was not written by `quillo build` as this user on this machine{}",
                shown.display(),
                why
            ));
            return Ok(false);
        }
    };
    // A `PUBLIC_...` value the bundles hold that is not the environment's now (FEEDBACK107.md,
    // Q-1584; branch feedback107-109).
    let now = public_env_now(manifest.public_env.keys().cloned());
    if manifest.public_env != now {
        let changed: Vec<&str> = manifest.public_env.iter().filter(|(k, v)| now.get(*k) != Some(*v)).map(|(k, _)| k.as_str()).collect();
        return stale(&format!(" was built with another value of {}", changed.join(", ")));
    }
    match load_files(it, dir, manifest, by_owner) {
        Ok(()) => Ok(true),
        Err(why) => stale(&why),
    }
}

/// A text a manifest holds, as a message says it: at most 40 characters of it, no control
/// character (FEEDBACK108.md, Q-1695; branch feedback107-109).
fn said(t: &str) -> String {
    let t: String = t.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
    match t.char_indices().nth(40) {
        Some((at, _)) => format!("{}…", &t[..at]),
        None => t,
    }
}

/// Which of the program's files changed since the cache in `dir` was written, as `--no-build`
/// says it: `main.qwe changed since`, by their times against its manifest's, the first three
/// (FEEDBACK108.md, Q-1695; branch feedback107-109). The cache keeps one hash of them all.
#[cold]
fn changed_since(it: &Interp, dir: &Path) -> String {
    let Some(built) = std::fs::symlink_metadata(dir.join("manifest.json")).ok().and_then(|m| m.modified().ok()) else {
        return "a file of it changed since".into();
    };
    let base = std::fs::canonicalize(it.src_dir()).unwrap_or_else(|_| it.src_dir().to_path_buf());
    let mut files: Vec<PathBuf> = it.loaded.iter().cloned().collect();
    files.extend(it.watched.iter().chain(it.via_links.iter()).cloned());
    let mut names: Vec<String> = files
        .iter()
        .filter(|p| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).is_some_and(|t| t > built))
        .map(|p| {
            let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            real.strip_prefix(&base).map(|r| r.display().to_string()).unwrap_or_else(|_| p.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()))
        })
        .collect();
    names.sort();
    names.dedup();
    match names.len() {
        0 => "a file of it changed since".into(),
        1 => format!("{} changed since", names[0]),
        n if n <= 3 => format!("{} changed since", names.join(", ")),
        n => format!("{} and {} more changed since", names[..3].join(", "), n - 3),
    }
}

/// Says once that a `.quillo/client` there is not served, and why.
fn not_served(why: &str) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        eprintln!("quillo: {why}; the client is compiled at start instead (`quillo build` here makes a cache that is served)");
    }
}

/// `name` in the cache folder `dir`, a plain file read without following a link; `owner`'s alone
/// where one is given, the folder it is in too.
fn read_own(dir: &Path, name: &str, owner: Option<u32>) -> Option<Vec<u8>> {
    let path = dir.join(name);
    if owner.is_some() && !std::fs::symlink_metadata(path.parent()?).is_ok_and(|m| owned_by(&m, owner)) {
        return None;
    }
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW);
    let mut f = o.open(path).ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || owner.is_some() && !owned_by(&m, owner) {
        return None;
    }
    let mut b = Vec::new();
    std::io::Read::read_to_end(&mut f, &mut b).ok()?;
    Some(b)
}

/// Whose the manifest `bytes` in `dir` is: this user's (`manifest.mac` under its key) or the one
/// the verified payload of this binary holds at its own `.quillo/client`, Ok(None); with the
/// folder and the manifest `owner`'s alone and recorded by its build in `records`, Ok(owner),
/// whose its files must be too. Err(why) for a folder of `owner`'s that is not recorded so (root's
/// files alone are what `sudo git clone` makes as well), Err(None) otherwise (FEEDBACK107.md,
/// Q-1578's reviews; branch feedback107-109).
fn signed_here(dir: &Path, bytes: &[u8], program: &Path, owner: Option<u32>, records: &Path) -> Result<Option<u32>, Option<String>> {
    if let Some((data_dir, sha)) = crate::binary::packed_sha256(".quillo/client/manifest.json") {
        let same_dir = match (std::fs::canonicalize(dir), std::fs::canonicalize(data_dir.join(".quillo/client"))) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if same_dir && sha256_hex(bytes) == sha {
            return Ok(None);
        }
    }
    let signed = |key: &[u8; 32]| read_own(dir, "manifest.mac", None).is_some_and(|mac| crate::crypto::same(manifest_mac(key, bytes).as_bytes(), &mac));
    if own_key(program, false).is_ok_and(|key| signed(&key)) {
        return Ok(None);
    }
    let theirs = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| owned_by(&m, owner));
    if owner.is_none() || !theirs(dir) || !theirs(&dir.join("manifest.json")) {
        return Err(None);
    }
    record_ok(records, bytes, owner).map_err(Some)?;
    Ok(owner)
}

/// Whether `h` is a hash a cached file is named by: 16 hex digits, 17 with a lazy module's first.
fn is_hash(h: &str) -> bool {
    (h.len() == 16 || h.len() == 17) && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A name the browser code may carry: a page state's or a runtime unit's.
fn is_name(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Loads the files a trusted manifest names into `it`, each at the path its hash gives, holding
/// what the manifest says, and every field checked against what this program and this runtime
/// can give (FEEDBACK107.md, Q-1578; branch feedback107-109).
/// `owner`: whose each file and folder must be, for a cache trusted for its owner.
fn load_files(it: &mut Interp, dir: &Path, manifest: ClientManifest, owner: Option<u32>) -> Result<(), String> {
    let read = |rel: &str, hash: Option<&str>| -> Result<Arc<String>, String> {
        let want = manifest.files.get(rel).ok_or_else(|| format!("'s manifest does not list {rel}"))?;
        let bytes = read_own(dir, rel, owner).ok_or_else(|| format!(" is missing {rel}"))?;
        if sha256_hex(&bytes) != *want {
            return Err(format!("'s {rel} changed since it was written"));
        }
        let text = String::from_utf8(bytes).map_err(|_| format!("'s {rel} changed since it was written"))?;
        if let Some(h) = hash {
            // Its name is its text's hash, a lazy module's with one letter before it.
            let own = client::hash_text(&text);
            if h != own && h.get(1..) != Some(own.as_str()) {
                return Err(format!("'s {rel} changed since it was written"));
            }
        }
        Ok(Arc::new(text))
    };
    let named = |kind: &str, h: &str, file: &str| -> Result<String, String> {
        let rel = format!("{kind}/{h}.js");
        if !is_hash(h) || file != rel {
            return Err(format!("'s manifest names `{file}`"));
        }
        Ok(rel)
    };
    if manifest.whole_bundle != "quillo.js" {
        return Err("'s manifest names another whole bundle".into());
    }
    let whole_js = read("quillo.js", None)?;
    let units = client::runtime_unit_count();
    let runtime = if let Some(rt) = &manifest.runtime {
        if rt.keep.len() != units || !rt.exported.iter().all(|n| is_name(n) && client::runtime_has_unit(n)) {
            return Err("'s runtime is not this Quillo's".into());
        }
        let rt_js = read(&named("r", &rt.hash, &rt.file)?, Some(&rt.hash))?;
        let rec = match &manifest.recovery {
            Some(f) => Some((f.hash.clone(), read(&named("r", &f.hash, &f.file)?, Some(&f.hash))?)),
            None => None,
        };
        let tools = match &manifest.devtools {
            Some(f) => Some((f.hash.clone(), read(&named("d", &f.hash, &f.file)?, Some(&f.hash))?)),
            None => None,
        };
        let mut loaded_parts = Vec::with_capacity(rt.parts.len());
        for p in &rt.parts {
            let p_js = read(&named("r", &p.hash, &p.file)?, Some(&p.hash))?;
            let mut part_units = vec![false; units];
            for &idx in &p.units {
                *part_units.get_mut(idx).ok_or("'s runtime is not this Quillo's")? = true;
            }
            loaded_parts.push(RuntimePart { hash: p.hash.clone(), js: p_js, units: part_units });
        }
        Some(Arc::new(RuntimeFile::from_cached(
            rt.hash.clone(),
            rt_js,
            rec,
            tools,
            loaded_parts,
            rt.keep.clone(),
            rt.exported.clone(),
        )))
    } else {
        None
    };
    if !manifest.all_states.iter().all(|n| is_name(n)) {
        return Err("'s manifest names a page state no program has".into());
    }
    // What a page's head and loader carry: the program's own libraries and hints, styles by
    // their ids.
    let libs = client::all_libs(it);
    let hints = client::all_hints(it);
    let mut bundles = client::Bundles::default();
    bundles.runtime = runtime;
    for (ch_hash, ch_file) in &manifest.chunks {
        let ch_js = read(&named("c", ch_hash, ch_file)?, Some(ch_hash))?;
        bundles.insert_chunk(ch_hash.clone(), ch_js);
    }
    for b in manifest.bundles {
        let b_js = read(&named("b", &b.hash, &b.file)?, Some(&b.hash))?;
        let rt_ok = b.rt_parts.iter().all(|h| manifest.runtime.as_ref().is_some_and(|rt| rt.parts.iter().any(|p| &p.hash == h)));
        let styles_ok = b.styles.iter().all(|id| id.len() == 8 && id.bytes().all(|c| c.is_ascii_hexdigit()));
        let hints_ok = b.hints.split("<link").filter(|h| !h.is_empty()).all(|h| hints.contains(&format!("<link{h}")));
        if !rt_ok || !styles_ok || !hints_ok || !b.libs.iter().all(|l| libs.contains(l)) || !b.states.iter().all(|n| manifest.all_states.contains(n)) {
            return Err("'s manifest names what this program does not have".into());
        }
        let page = PageRef {
            hash: b.hash,
            split: b.split,
            rt_parts: b.rt_parts,
            styles: b.styles,
            libs: b.libs,
            hints: b.hints,
            t_keys: b.t_keys.map(Arc::new),
            states: Arc::new(b.states),
        };
        bundles.restore_cached(b.set_key, b.roots_key, page, b_js);
    }
    bundles.set_all_states(Arc::new(manifest.all_states));
    it.client_js = whole_js;
    it.bundles = Arc::new(std::sync::Mutex::new(bundles));
    Ok(())
}

/// Parses `--max-js` size (plain bytes or `KB` / `MB` / `K` / `M` suffix).
pub fn parse_byte_budget(s: &str) -> Result<usize, String> {
    let t = s.trim();
    if t.is_empty() {
        return Err("--max-js needs a byte size (for example `50000` or `64KB`)".to_string());
    }
    let lower = t.to_ascii_lowercase();
    let (num, mult) = if let Some(n) = lower.strip_suffix("kb") {
        (n, 1024usize)
    } else if let Some(n) = lower.strip_suffix("mb") {
        (n, 1024 * 1024)
    } else if let Some(n) = lower.strip_suffix('k') {
        (n, 1024usize)
    } else if let Some(n) = lower.strip_suffix('m') {
        (n, 1024 * 1024)
    } else if let Some(n) = lower.strip_suffix('b') {
        (n, 1)
    } else {
        (lower.as_str(), 1)
    };
    let base: usize = num.trim().parse().map_err(|_| format!("invalid --max-js byte size `{s}`"))?;
    base.checked_mul(mult).ok_or_else(|| format!("--max-js size `{s}` is too large"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const COUNTER: &str = "component Counter() {\n    state n = 0\n    return <button onclick={() => { n += 1 }}>{str(n)}</button>\n}\nroute GET / = <html><body><Counter/></body></html>\n";

    /// A program in `d/<name>`, loaded.
    fn program(d: &Path, name: &str) -> Interp {
        std::fs::create_dir_all(d.join(name)).unwrap();
        let main = d.join(name).join("app.qwe");
        if !main.exists() {
            std::fs::write(&main, COUNTER).unwrap();
        }
        let mut it = Interp::new(&d.join(name));
        it.load_file(&main).unwrap();
        it
    }

    #[cfg(unix)]
    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
    }

    // FEEDBACK130.md, Q-2132 (branch feedback123-130): the pages `quillo build` asks for, and
    // the bundles kept for them.
    const PAGES: &str = r#"component Inner() {
    state n = 0
    return <button onclick={() => { n += 1 }}>{str(n)}</button>
}
component Outer() {
    return <section><Inner/></section>
}
component Left() {
    state a = 0
    return <b onclick={() => { a += 1 }}>{str(a)}</b>
}
component Right() {
    state b = 0
    return <i onclick={() => { b += 1 }}>{str(b)}</i>
}
let side = "left"
route GET / = <html><body><Outer/></body></html>
route GET /either = <html><body>{side == "left" ? <Left/> : <Right/>}</body></html>
route GET /deep/in/the/site = <html><body><Right/></body></html>
route GET /data = { ok: true }
route GET /plain = <html><body><p>no code</p></body></html>
route GET /away = redirect("/")
route GET /boom = 1 / 0
route GET /user/id:int = <html><body><Outer/></body></html>
route GET /files/rest:path = <html><body><Right/></body></html>
route writes GET /bump = write_file("bumped.txt", "x")
route POST /post = write_file("posted.txt", "x")
route GET /slow.csv = stream((send) => {
    send("a,b\n")
})
"#;

    #[test]
    fn q2132_the_routes_asked_for_their_pages_are_gets_with_no_parameter() {
        let d = std::env::temp_dir().join(format!("quillo-cc-q2132-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("app")).unwrap();
        std::fs::write(d.join("app").join("app.qwe"), PAGES).unwrap();
        let mut it = program(&d, "app");
        let paths: Vec<Option<String>> = it.routes.iter().map(|r| page_path(r)).collect();
        let some = |p: &str| Some(p.to_string());
        assert_eq!(paths, [some("/"), some("/either"), some("/deep/in/the/site"), some("/data"), some("/plain"), some("/away"), some("/boom"), None, None, None, None, some("/slow.csv")]);
        let made = render_pages(&mut it);
        let want = [
            ("GET /", Rendered::Page),
            ("GET /either", Rendered::Page),
            ("GET /deep/in/the/site", Rendered::Page),
            ("GET /data", Rendered::NoPage),
            ("GET /plain", Rendered::NoPage),
            ("GET /away", Rendered::Status(303)),
            ("GET /boom", Rendered::Status(500)),
            ("GET /slow.csv", Rendered::NoPage),
        ];
        assert_eq!(made.iter().map(|(l, r)| (l.as_str(), r)).collect::<Vec<_>>(), want.iter().map(|(l, r)| (*l, r)).collect::<Vec<_>>());
        // Neither the GET that says it writes nor the POST was run.
        assert!(!d.join("app").join("bumped.txt").exists() && !d.join("app").join("posted.txt").exists());
        // What is kept: one bundle for each set of components a page rendered, under those
        // components; the branch not taken (`Right` beside `Left`) is in none of them.
        let (pages, _) = it.bundles.lock().unwrap().kept();
        assert_eq!(pages.iter().map(|(roots, set, _, _)| (roots.as_str(), set.as_str())).collect::<Vec<_>>(), [("Inner,Outer", "Inner,Outer"), ("Left", "Left"), ("Right", "Right")]);
        // What the build says: the count, and the route the server failed on; nothing of a
        // redirect or of what is no page.
        assert_eq!(
            rendered_said(&made),
            ["  3 pages rendered: their bundles are kept, so their first visits after a start compile nothing", "  GET /boom answered 500 here, so its bundle is not kept: its first visit after each start compiles it"]
        );
        assert_eq!(rendered_said(&made[..1]), ["  1 page rendered: its bundle is kept, so its first visit after a start compiles nothing"]);
        assert_eq!(rendered_said(&made[3..6]), Vec::<String>::new());
        assert_eq!(rendered_said(&[]), Vec::<String>::new());
        assert_eq!(rendered_said(&[("GET /x".to_string(), Rendered::Status(499)), ("GET /y".to_string(), Rendered::Status(599)), ("GET /z".to_string(), Rendered::Status(404))]).len(), 1);
        // A program whose pages share one bundle: none is asked.
        std::fs::create_dir_all(d.join("one")).unwrap();
        std::fs::write(d.join("one").join("app.qwe"), format!("moves_in_place()\n{}", PAGES)).unwrap();
        let mut one = program(&d, "one");
        assert_eq!(render_pages(&mut one), Vec::new());
        // No route at all, and a program with the root alone.
        std::fs::create_dir_all(d.join("none")).unwrap();
        std::fs::write(d.join("none").join("app.qwe"), "let x = 1\n").unwrap();
        assert_eq!(render_pages(&mut program(&d, "none")), Vec::new());
        assert_eq!(render_pages(&mut program(&d, "counter")), [("GET /".to_string(), Rendered::Page)]);
        let _ = std::fs::remove_dir_all(&d);
    }

    // The cache a build wrote after asking for the pages answers a page's first request by
    // what the page rendered, with nothing compiled; one written without asking does not.
    #[cfg(unix)]
    #[test]
    fn q2132_a_rendered_pages_bundle_is_found_by_what_the_page_rendered() {
        use std::os::unix::fs::MetadataExt;
        let d = std::env::temp_dir().join(format!("quillo-cc-q2132-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("app")).unwrap();
        std::fs::write(d.join("app").join("app.qwe"), PAGES).unwrap();
        let records = d.join("lib/quillo/caches");
        let me = std::fs::metadata(&d).unwrap().uid();
        let keys = |it: &Interp| -> Vec<(String, String)> {
            let dir = cache_dir(it);
            let m: ClientManifest = serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
            // Each bundle named is a file of the cache, once.
            for b in &m.bundles {
                assert!(dir.join(&b.file).is_file() && m.files.contains_key(&b.file), "{}", b.file);
            }
            m.bundles.iter().map(|b| (b.roots_key.clone(), b.hash.clone())).collect()
        };
        let loaded = |d: &Path| -> Interp {
            let mut it = program(d, "app");
            let dir = cache_dir(&it);
            let real = cache_place(&dir).unwrap();
            assert!(try_load_as(&mut it, &dir, &real, Some(me), &records).unwrap());
            it
        };
        let found = |it: &Interp, roots: &str| it.bundles.lock().unwrap().hash_for_roots(roots).map(|p| p.hash);

        // Without the pages asked for: the routes' own roots alone, as before.
        let it = program(&d, "app");
        build_and_write_as(&it, None, Some((&records, me))).unwrap();
        let before = keys(&it);
        assert_eq!(before.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["Outer", "Left,Right", "Right"]);
        let it = loaded(&d);
        assert_eq!(found(&it, "Inner,Outer"), None, "what `/` renders is not a key of that cache");

        // With them: the same, then each page's own key. `/`'s is the file its route's roots
        // gave (one file, two keys); `/either`'s is a bundle of its own, without `Right`.
        let mut it = program(&d, "app");
        render_pages(&mut it);
        build_and_write_as(&it, None, Some((&records, me))).unwrap();
        let after = keys(&it);
        assert_eq!(after[..3], before[..]);
        assert_eq!(after[3..].iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["Inner,Outer", "Left"]);
        let hash = |all: &[(String, String)], k: &str| all.iter().find(|(key, _)| key == k).unwrap().1.clone();
        assert_eq!(hash(&after, "Inner,Outer"), hash(&after, "Outer"));
        assert_ne!(hash(&after, "Left"), hash(&after, "Left,Right"));
        let it = loaded(&d);
        for (roots, key) in [("Inner,Outer", "Inner,Outer"), ("Left", "Left"), ("Right", "Right"), ("Outer", "Outer")] {
            assert_eq!(found(&it, roots), Some(hash(&after, key)), "{}", roots);
        }
        // And it is the bundle a server with no cache makes for that page, to the byte.
        let mut fresh = program(&d, "app");
        let page = |it: &mut Interp, url: &str| it.handle(&crate::server::HttpRequest { method: "GET".into(), url: url.into(), headers: vec![("host".into(), "localhost".into())], body: Vec::new(), remote: "127.0.0.1".into() }).text();
        let mut cached = loaded(&d);
        for url in ["/", "/either", "/deep/in/the/site", "/user/7", "/files/a/b"] {
            let (a, b) = (page(&mut fresh, url), page(&mut cached, url));
            let src = |html: &str| html.split("/_quillo/b/").nth(1).map(|r| r.split(".js").next().unwrap().to_string()).expect("a bundle");
            assert_eq!(src(&a), src(&b), "{}", url);
            assert_eq!(fresh.bundle_by_hash(&src(&a)), cached.bundle_by_hash(&src(&b)), "{}", url);
        }
        // A page rendered twice, and two routes of one page, are one entry each.
        let mut it = program(&d, "app");
        render_pages(&mut it);
        render_pages(&mut it);
        build_and_write_as(&it, None, Some((&records, me))).unwrap();
        assert_eq!(keys(&it), after);
        let _ = std::fs::remove_dir_all(&d);
    }

    // Root's build (the function production calls, its records' folder and owner given: tests
    // cannot make files root's, so the owner is this user) records the manifest, signs nothing,
    // and a cache wholly of the owner's with its record is served without this user's key, also
    // from a copy of the release. With no record (what `sudo git clone` brings), one not this
    // build's or not the owner's alone, a file or folder others may write, it is not, and the
    // reason is said (FEEDBACK107.md, Q-1578's reviews; branch feedback107-109).
    #[cfg(unix)]
    #[test]
    fn a_cache_wholly_of_the_owners_is_served_when_recorded() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = std::env::temp_dir().join(format!("quillo-cc-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let records = d.join("lib/quillo/caches");
        let me = std::fs::metadata(&d).unwrap().uid();
        // A record no build touched for 180 days goes; another name is left.
        std::fs::create_dir_all(&records).unwrap();
        let stale = records.join("a".repeat(64));
        std::fs::write(&stale, "x").unwrap();
        std::fs::write(records.join("notes"), "x").unwrap();
        for f in [&stale, &records.join("notes")] {
            assert!(std::process::Command::new("touch").args(["-t", "202001010000"]).arg(f).status().unwrap().success());
        }
        let it = program(&d, "app");
        build_and_write_as(&it, None, Some((&records, me))).unwrap();
        assert!(!stale.exists() && records.join("notes").exists());
        let dir = cache_dir(&it);
        assert!(!dir.join("manifest.mac").exists());
        let manifest = std::fs::read(dir.join("manifest.json")).unwrap();
        let rec = record_path(&records, &manifest);
        assert_eq!(mode(&rec), 0o644);
        let real = cache_place(&dir).unwrap();
        let set = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let mut it = program(&d, "app");
        let mut load = |owner: Option<u32>| try_load_as(&mut it, &dir, &real, owner, &records).unwrap();
        assert!(load(Some(me)));
        assert!(!load(Some(me + 1)));
        assert!(!load(None));
        let why = || signed_here(&real, &manifest, &d.join("app"), Some(me), &records).err().flatten();
        assert_eq!(why(), None);
        // No record (brought, not built): refused, the reason given.
        std::fs::rename(&rec, d.join("kept")).unwrap();
        assert!(!load(Some(me)));
        assert_eq!(why().unwrap(), format!("there is no root record at {}; build it with `sudo quillo build`", rec.display()));
        std::fs::rename(d.join("kept"), &rec).unwrap();
        assert!(load(Some(me)));
        // A record that does not name this manifest.
        std::fs::write(&rec, sha256_hex(b"another")).unwrap();
        assert_eq!(why().unwrap(), format!("the root record at {} is not this build's; build it again with `sudo quillo build`", rec.display()));
        std::fs::write(&rec, sha256_hex(&manifest)).unwrap();
        assert!(load(Some(me)));
        // The record, its folder or the one above others may write, or a link to one.
        for p in [rec.clone(), records.clone(), records.parent().unwrap().to_path_buf()] {
            let m = mode(&p);
            set(&p, m | 0o020);
            assert!(!load(Some(me)));
            assert!(why().unwrap().contains("is not root's alone"), "{}", p.display());
            set(&p, m);
        }
        std::fs::rename(&rec, d.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), &rec).unwrap();
        assert!(!load(Some(me)));
        std::fs::remove_file(&rec).unwrap();
        std::fs::rename(d.join("elsewhere"), &rec).unwrap();
        assert!(load(Some(me)));
        // A bundle others may write; then a folder; then the cache folder.
        let b = std::fs::read_dir(dir.join("b")).unwrap().next().unwrap().unwrap().path();
        for p in [b, dir.join("r"), dir.clone()] {
            let m = mode(&p);
            set(&p, m | 0o020);
            assert!(!load(Some(me)));
            set(&p, m);
        }
        assert!(load(Some(me)));
        // A copy of the release (`cp -a`), its record by the manifest: served there too.
        assert!(std::process::Command::new("cp").args(["-a"]).arg(d.join("app")).arg(d.join("copy")).status().unwrap().success());
        let mut copy = program(&d, "copy");
        let cdir = cache_dir(&copy);
        let creal = cache_place(&cdir).unwrap();
        assert!(try_load_as(&mut copy, &cdir, &creal, Some(me), &records).unwrap());
        // Root's build refuses a records' folder others may write, or one that is a link.
        set(&records, 0o775);
        assert!(record_build(&records, &manifest, me).unwrap_err().contains("is not root's alone"));
        set(&records, 0o755);
        std::fs::rename(&records, d.join("moved")).unwrap();
        std::os::unix::fs::symlink(d.join("moved"), &records).unwrap();
        assert!(record_build(&records, &manifest, me).unwrap_err().contains("is not root's alone"));
        let _ = std::fs::remove_dir_all(&d);
    }

    // Each mode is set, not left to the umask: under root's 027 the service's user could read
    // none of it. Run in a child process, as the umask is the whole process's (Q-1578's third and
    // fourth reviews).
    #[cfg(unix)]
    #[test]
    fn modes_are_set_whatever_the_umask() {
        use std::os::unix::fs::MetadataExt;
        if std::env::var_os("QUILLO_UMASK_CHILD").is_none() {
            let o = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["client_cache::tests::modes_are_set_whatever_the_umask", "--exact", "--test-threads=1"])
                .env("QUILLO_UMASK_CHILD", "1")
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&o.stdout);
            assert!(o.status.success() && out.contains("1 passed"), "{}{}", out, String::from_utf8_lossy(&o.stderr));
            return;
        }
        // SAFETY: umask has no preconditions; this process runs this test alone.
        unsafe { libc::umask(0o027) };
        let d = std::env::temp_dir().join(format!("quillo-cc-umask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let me = std::fs::metadata(&d).unwrap().uid();
        let records = d.join("lib/quillo/caches");
        let it = program(&d, "app");
        build_and_write_as(&it, None, Some((&records, me))).unwrap();
        let dir = cache_dir(&it);
        let rec = record_path(&records, &std::fs::read(dir.join("manifest.json")).unwrap());
        assert_eq!(
            [mode(&d.join("lib")), mode(records.parent().unwrap()), mode(&records), mode(&rec)],
            [0o755, 0o755, 0o755, 0o644]
        );
        assert_eq!(
            [mode(&d.join("app/.quillo")), mode(&dir), mode(&dir.join("b")), mode(&dir.join("quillo.js")), mode(&dir.join("manifest.json"))],
            [0o755, 0o755, 0o755, 0o644, 0o644]
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
