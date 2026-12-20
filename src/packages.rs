//! Paid components and plugins (`.qwep` packages): vendor catalog verification,
//! license activation (`quillo add` / `quillo remove`), `quillo.lock`, `.quillo/`
//! lease cache, `site.env` keys, runtime vault unlocking, and background lease
//! refresh (FEEDBACK100.md, Q-1510 to Q-1519).

use crate::error::QuilloError;
use crate::interp::{Ctrl, Interp};
use crate::parser::Parser;
use quillo_vault::{
    read_header, unlock_and_parse, pack_package, BuildSecret, ComponentSchema, ExportSchema,
    LeaseLimits, PublicHeader, RefusalAction, UnlockInfo, UnlockResult, VaultError,
    DEFAULT_GRACE_SECS,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

include!(concat!(env!("OUT_DIR"), "/vault_secret.rs"));

const DEFAULT_REGISTRY: &str = "https://quillolang.org";
const MAX_DOWNLOAD: u64 = 16 << 20;
const REFRESH_LEAD_SECS: u64 = 3600;
const REFRESH_TICK_SECS: u64 = 300;
pub const LOCK_FILE: &str = "quillo.lock";
pub const SITE_ENV_FILE: &str = "site.env";

pub const ADD_USAGE: &str = "\
usage:
  quillo add <vendor> <component|plugin> [<name>[@version]] [options]
  quillo add <vendor>/<name>[@version] [options]

options:
  --license-key KEY   license key (use `-` to read from stdin out of shell history)
  --dir DIR           program folder (default .)
  --registry URL      catalog URL (default $QUILLO_REGISTRY, then https://quillolang.org)";

pub const REMOVE_USAGE: &str = "\
usage:
  quillo remove <vendor> <component|plugin> [<name>] [options]
  quillo remove <vendor>/<name> [options]

options:
  --dir DIR           program folder (default .)
  --registry URL      catalog URL (default $QUILLO_REGISTRY, then https://quillolang.org)";

pub const PACK_USAGE: &str = "\
usage:
  quillo pack <file.qwe|file.qwer> --vendor V --product P --version X.Y.Z [options]

options:
  --kind TYPE         component or plugin (default inferred from extension)
  --summary TEXT      short summary shown in package header
  --out FILE          output .qwep file path (default <product>.qwep)
  --key-out FILE      write JSON key share for the vendor's license server";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockEntry {
    pub vendor: String,
    pub product: String,
    pub kind: String,
    pub version: String,
    pub sha256: String,
    pub file: String,
    pub url: String,
}

#[derive(Debug, Clone)]
struct ActivePackage {
    vendor: String,
    product: String,
    kind: String,
    version: String,
    program_dir: PathBuf,
    registry: String,
    expires: u64,
    grace_secs: u64,
    on_refusal: RefusalAction,
    unloaded_reason: Option<String>,
    symbols: Vec<String>,
}

static ACTIVE_PACKAGES: OnceLock<Mutex<HashMap<String, ActivePackage>>> = OnceLock::new();
static GLOBAL_STOP: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static REFRESH_STARTED: OnceLock<()> = OnceLock::new();
static ANY_REFUSAL: AtomicBool = AtomicBool::new(false);

pub fn has_any_refusal() -> bool {
    ANY_REFUSAL.load(Ordering::Relaxed)
}

fn active_map() -> &'static Mutex<HashMap<String, ActivePackage>> {
    ACTIVE_PACKAGES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn global_stop_slot() -> &'static Mutex<Option<String>> {
    GLOBAL_STOP.get_or_init(|| Mutex::new(None))
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

pub fn is_qwep(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".qwep")
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{:02x}", b)).collect()
}

/// Environment variable name holding a vendor license key, e.g. `QUILLO_LICENSE_ACME`.
pub fn vendor_env_key(vendor: &str) -> String {
    let clean: String = vendor
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' })
        .collect();
    format!("QUILLO_LICENSE_{}", clean)
}

/// Reads the license key for `vendor` from process env or `site.env` in `dir`, never `.env`.
pub fn read_license_key(dir: &Path, vendor: &str) -> Option<String> {
    let var = vendor_env_key(vendor);
    if let Ok(v) = std::env::var(&var) {
        if !v.trim().is_empty() && !crate::dotenv::set_by_file(&var) {
            return Some(v.trim().to_string());
        }
    }
    crate::dotenv::read_site_env_var(dir, &var)
}

fn valid_slug(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn not_a_link(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(format!("{} is a symbolic link: refused", path.display())),
        _ => Ok(()),
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    not_a_link(path)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {}", parent.display(), e))?;
        }
    }
    let name = path.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let mut tries = 0;
    let (tmp, mut out) = loop {
        let tmp = path.with_file_name(format!("{}.{}-{:08x}.part", name, std::process::id(), fastrand::u32(..)));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        match opts.open(&tmp) {
            Ok(out) => break (tmp, out),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 16 => tries += 1,
            Err(e) => return Err(format!("{}: {}", tmp.display(), e)),
        }
    };
    let res = out.write_all(bytes);
    drop(out);
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {}", tmp.display(), e));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {}", path.display(), e)
    })
}

/// Parses `quillo.lock` beside the program.
pub fn read_lock(dir: &Path) -> Result<Vec<LockEntry>, String> {
    let path = dir.join(LOCK_FILE);
    not_a_link(&path)?;
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {}", path.display(), e)),
    };
    parse_lock(&text)
}

/// Each line said by its number, `quillo.lock:3: …`; an entry that lacks a key names what it lacks
/// and a key it did not know, the misspelling that left it out; a key before any entry, or one
/// spelled within two letters of a key, is refused rather than dropped (FEEDBACK108.md, Q-1679;
/// branch feedback107-109). A key far from all of them is left alone, for a newer Quillo's.
pub fn parse_lock(text: &str) -> Result<Vec<LockEntry>, String> {
    const KEYS: [&str; 7] = ["vendor", "product", "kind", "version", "sha256", "file", "url"];
    let mut out = Vec::new();
    // The entry, its header as written and its line, and the keys it did not know, with theirs.
    let mut cur: Option<(LockEntry, String, usize, Vec<(String, usize)>)> = None;
    let near = |k: &str| KEYS.iter().map(|w| (crate::check::edit_distance(w, k), *w)).filter(|(d, _)| *d > 0 && *d <= 2).min_by_key(|(d, _)| *d).map(|(_, w)| w);
    let flush = |cur: &mut Option<(LockEntry, String, usize, Vec<(String, usize)>)>, out: &mut Vec<LockEntry>| -> Result<(), String> {
        if let Some((e, header, at, unknown)) = cur.take() {
            let lacks: Vec<&str> = [("vendor", &e.vendor), ("product", &e.product), ("file", &e.file)].into_iter().filter(|(_, v)| v.is_empty()).map(|(k, _)| k).collect();
            if !lacks.is_empty() {
                let lacks = lacks.iter().map(|k| format!("`{}`", k)).collect::<Vec<_>>().join(" or ");
                let why = match unknown.first() {
                    Some((k, n)) => match near(k) {
                        Some(w) => format!(" (`{}` on line {} is not a key: did you mean `{}`?)", k, n, w),
                        None => format!(" (`{}` on line {} is not a key)", k, n),
                    },
                    None => String::new(),
                };
                return Err(format!("{}:{}: {} has no {}{}", LOCK_FILE, at, header, lacks, why));
            }
            // A misspelled key in an entry that has the keys it needs: refused too, as `sha265`
            // left the entry's hash out without a word.
            if let Some((k, n, w)) = unknown.iter().find_map(|(k, n)| near(k).map(|w| (k, n, w))) {
                return Err(format!("{}:{}: `{}` is not a key: did you mean `{}`?", LOCK_FILE, n, k, w));
            }
            out.push(e);
        }
        Ok(())
    };
    // Its line's number counted by hand: `lines().enumerate()` here moved where the compiler put
    // that iterator, and `client::units_of`, which reads the runtime's 12,000 lines at each start
    // with it, called it in place of inlining it: `quillo run` +1.2% (FEEDBACK108.md, slice J's
    // bench; branch feedback107-109).
    let mut n = 0;
    for raw in text.lines() {
        n += 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("[package.") && line.ends_with(']') {
            flush(&mut cur, &mut out)?;
            let e = LockEntry {
                vendor: String::new(),
                product: String::new(),
                kind: "component".into(),
                version: String::new(),
                sha256: String::new(),
                file: String::new(),
                url: String::new(),
            };
            cur = Some((e, line.chars().take(80).collect(), n, Vec::new()));
            continue;
        }
        let shown: String = line.chars().take(80).collect();
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("{}:{}: expected `key = \"value\"`, got `{}`", LOCK_FILE, n, shown));
        };
        let k = k.trim();
        let v = v.trim().trim_matches('"').to_string();
        if matches!(k, "license" | "license_key" | "key") {
            return Err(format!("{} must never store `{}`: put license keys in the environment or {}", LOCK_FILE, k, SITE_ENV_FILE));
        }
        let Some((ref mut e, _, _, ref mut unknown)) = cur else {
            return Err(format!("{}:{}: `{}` is before any [package.…] entry, which it would belong to", LOCK_FILE, n, k));
        };
        match k {
            "vendor" => e.vendor = v,
            "product" => e.product = v,
            "kind" => e.kind = v,
            "version" => e.version = v,
            "sha256" => e.sha256 = v,
            "file" => e.file = v,
            "url" => e.url = v,
            _ => unknown.push((k.to_string(), n)),
        }
    }
    flush(&mut cur, &mut out)?;
    Ok(out)
}

pub fn write_lock(dir: &Path, entries: &[LockEntry]) -> Result<(), String> {
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| a.vendor.cmp(&b.vendor).then(a.product.cmp(&b.product)));
    let mut s = String::from("# Managed by `quillo add` / `quillo remove`. Never store license keys here.\n");
    let esc = |x: &str| x.replace('\\', "\\\\").replace('"', "\\\"");
    for e in sorted {
        s.push_str(&format!(
            "\n[package.\"{}/{}\"]\nvendor = \"{}\"\nproduct = \"{}\"\nkind = \"{}\"\nversion = \"{}\"\nsha256 = \"{}\"\nfile = \"{}\"\nurl = \"{}\"\n",
            esc(&e.vendor),
            esc(&e.product),
            esc(&e.vendor),
            esc(&e.product),
            esc(&e.kind),
            esc(&e.version),
            esc(&e.sha256),
            esc(&e.file),
            esc(&e.url),
        ));
    }
    write_atomic(&dir.join(LOCK_FILE), s.as_bytes())
}

pub fn upsert_lock(dir: &Path, entry: LockEntry) -> Result<(), String> {
    let mut entries = read_lock(dir)?;
    entries.retain(|e| !(e.vendor == entry.vendor && e.product == entry.product));
    entries.push(entry);
    write_lock(dir, &entries)
}

pub fn remove_lock(dir: &Path, vendor: &str, product: &str) -> Result<bool, String> {
    let mut entries = read_lock(dir)?;
    let before = entries.len();
    entries.retain(|e| !(e.vendor == vendor && e.product == product));
    if entries.len() == before {
        return Ok(false);
    }
    if entries.is_empty() {
        let p = dir.join(LOCK_FILE);
        if p.exists() {
            let _ = std::fs::remove_file(&p);
        }
    } else {
        write_lock(dir, &entries)?;
    }
    Ok(true)
}

pub fn lease_path(dir: &Path, vendor: &str, product: &str) -> PathBuf {
    dir.join(".quillo").join("leases").join(format!("{}--{}.json", vendor, product))
}

fn catalog_cache_path(dir: &Path) -> PathBuf {
    dir.join(".quillo").join("vendors-index.json")
}

/// A signature of the cached vendor catalog, beside it: `ending` is `.sig` or `.mldsa.sig`.
fn catalog_sig_path(dir: &Path, ending: &str) -> PathBuf {
    dir.join(".quillo").join(format!("vendors-index.json{}", ending))
}

fn http_agent() -> ureq::Agent {
    crate::tls::agent()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("quillo/", env!("CARGO_PKG_VERSION"), " (packages)"))
        .build()
}

fn http_get(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("{} answered {}", url, code),
        e => format!("{}: {}", url, e),
    })?;
    let mut bytes = Vec::new();
    resp.into_reader().take(MAX_DOWNLOAD + 1).read_to_end(&mut bytes).map_err(|e| format!("{}: {}", url, e))?;
    if bytes.len() as u64 > MAX_DOWNLOAD {
        return Err(format!("{} exceeds {} MB limit", url, MAX_DOWNLOAD >> 20));
    }
    Ok(bytes)
}

fn http_post_json(agent: &ureq::Agent, url: &str, body: &serde_json::Value) -> Result<(u16, String), String> {
    let payload = body.to_string();
    match agent
        .post(url)
        .set("content-type", "application/json")
        .send_string(&payload)
    {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.into_string().map_err(|e| format!("{}: {}", url, e))?;
            Ok((status, text))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            Ok((code, text))
        }
        Err(e) => Err(format!("{}: {}", url, e)),
    }
}

fn registry_url(explicit: Option<&str>) -> String {
    explicit
        .map(str::to_string)
        .or_else(|| std::env::var("QUILLO_REGISTRY").ok().filter(|r| !r.is_empty()))
        .unwrap_or_else(|| DEFAULT_REGISTRY.into())
        .trim_end_matches('/')
        .to_string()
}

/// Reads an `.qwep` file's unencrypted public header for `quillo check` and `quillo lsp`.
/// What `check` and `run` say of an imported `.qwep` that is not here (`written`, as the program
/// wrote it, from `program_dir`): whether `quillo.lock` lists it, and how to fetch it, in place of
/// the system's "No such file or directory" (FEEDBACK108.md, Q-1680; branch feedback107-109).
#[cold]
pub fn qwep_missing(program_dir: &Path, written: &str) -> String {
    let shown = written.trim_start_matches("./");
    let slug = shown.strip_suffix(".qwep").unwrap_or(shown);
    let listed = read_lock(program_dir).ok().is_some_and(|entries| entries.iter().any(|e| e.file == shown || format!("{}/{}", e.vendor, e.product) == slug));
    if listed {
        format!("{} is not here, though {} lists it: `quillo add {}` fetches it again", shown, LOCK_FILE, slug)
    } else {
        format!("{} is not here, and {} does not list it: `quillo add {}` fetches it", shown, LOCK_FILE, slug)
    }
}

pub fn read_qwep_header(path: &Path) -> Result<PublicHeader, String> {
    not_a_link(path)?;
    let bytes = crate::error::read_file(path).map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
    let hdr = read_header(&bytes).map_err(|e| format!("{}: {}", path.display(), e))?;
    // Reject unauthenticated header slug traversal before anything turns it into a path (FEEDBACK104, Q-1565).
    if !valid_slug(&hdr.vendor) || !valid_slug(&hdr.product) {
        return Err(format!("{}: invalid vendor or product name in package header", path.display()));
    }
    Ok(hdr)
}

/// Returns whether a string literal in committed source looks like an embedded license key.
pub fn looks_like_license_key(s: &str) -> bool {
    let t = s.trim();
    if t.len() < 16 || t.contains(char::is_whitespace) {
        return false;
    }
    t.starts_with("ql_live_")
        || t.starts_with("ql_test_")
        || t.starts_with("qkey_")
        || (t.starts_with("QUILLO_LICENSE_") && t.contains('='))
}

/// Checks if a package's runtime access has been refused/stopped in the background.
pub fn check_global_stop() -> Result<(), String> {
    if let Some(reason) = global_stop_slot().lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
        return Err(reason.clone());
    }
    Ok(())
}

/// Checks whether calling a global loaded from a paid package is allowed right now.
pub fn check_symbol_active(symbol: &str) -> Result<(), String> {
    check_global_stop()?;
    let map = active_map().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for pkg in map.values() {
        if let Some(reason) = &pkg.unloaded_reason {
            if pkg.symbols.iter().any(|s| s == symbol) {
                return Err(reason.clone());
            }
        }
    }
    Ok(())
}

fn key_for(vendor: &str, product: &str) -> String {
    format!("{}/{}", vendor, product)
}

/// The vendor catalog, fetched or (where the fetch fails and `force_fetch` is not asked) as it
/// was last kept.
///
/// It needs Quillo's two signatures over its bytes, as the plugin catalog and the releases do
/// (`crate::signed`): `/vendors/index.json.sig` is Ed25519's, `/vendors/index.json.mldsa.sig`
/// is ML-DSA-65's, and both must hold before the vault is asked. The vault's own check is one
/// Ed25519 signature inside the file, which a quantum computer would forge from the key in
/// every binary; a forged catalog names where license keys are sent and which vendors are
/// revoked (FEEDBACK121.md, Q-1950; branch feedback121). The two signatures are kept beside
/// the cached catalog and asked of it again when it is read.
///
/// Signed is not the same as today's: a catalog from before a vendor was revoked carries the
/// same signatures, and it was taken, and written over a newer one. Its issue time (`issued`,
/// under both signatures and the vault's) is now read as the plugin catalog's is
/// (`signed::catalog_fresh`): one older than the newest read from the registry before is
/// refused, fetched or kept, and one older than 30 days is taken with a warning
/// (FEEDBACK121.md, Q-1951; branch feedback123-130; the user's decision of 2026-12-15).
fn fetch_or_cached_catalog(dir: &Path, registry: &str, force_fetch: bool) -> Result<String, String> {
    catalog_with(dir, registry, force_fetch, &crate::signed::Keys::quillos(), &vault_takes, catalog_record(registry).as_deref(), now_unix())
}

/// Where the newest issue time read from `registry`'s vendor catalog is kept: the file the
/// plugin catalog's is in (`signed::catalog_record`), in the user's own cache folder, which a
/// repository cannot bring as it can bring `.quillo/vendors-index.json`.
fn catalog_record(registry: &str) -> Option<PathBuf> {
    crate::signed::catalog_record(crate::install::is_loopback_http(registry))
}

/// What a vendor catalog's issue time allows (`signed::catalog_fresh`, as a catalog of
/// `vendors`): the lines to say, or why it is not taken. Its `kind` is not asked for: the
/// vault takes a vendor catalog alone, and its signer writes none.
fn catalog_fresh(text: &str, url: &str, registry: &str, record: Option<&Path>, now: u64) -> Result<Vec<String>, String> {
    let j: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("{}: not a vendor catalog ({})", url, e))?;
    crate::signed::catalog_fresh(&j, "vendors", url, registry, false, record, now)
}

/// Where a license key is sent is https, and names no credentials: a vendor's `endpoint`
/// (its `/activate`, `/verify` and `/release` are posted the key) and its `catalog`. A
/// package's download URL was held to that (`lock_url_matches_vendor`) and these were not.
/// The catalog is Quillo's to sign, so this guards against Quillo's own mistake: a catalog
/// with one such entry is not taken at all, fetched or kept, as one wrongly signed is not,
/// and no key leaves in the clear. A registry on this machine over plain http (a test's, a
/// developer's) may name vendors on this machine over plain http
/// (FEEDBACK121.md, Q-1954; branch feedback123-130).
fn endpoints_are_https(text: &str, url: &str, registry: &str) -> Result<(), String> {
    let j: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("{}: not a vendor catalog ({})", url, e))?;
    for v in j["vendors"].as_array().into_iter().flatten() {
        for field in ["endpoint", "catalog"] {
            let said = match &v[field] {
                serde_json::Value::Null => continue,
                serde_json::Value::String(u) => u.as_str(),
                other => return Err(format!("{}: vendor {}'s `{}` is {}, not an address: the catalog is not taken", url, v["name"], field, other)),
            };
            let parsed = url::Url::parse(said).ok();
            let plain = parsed.as_ref().is_some_and(|u| u.username().is_empty() && u.password().is_none() && u.host_str().is_some());
            let https = parsed.as_ref().is_some_and(|u| u.scheme() == "https");
            let here = crate::install::is_loopback_http(registry) && crate::install::is_loopback_http(said);
            if !(plain && (https || here)) {
                // Without what it may hold of a password.
                let shown = parsed.map_or_else(|| "not an address".to_string(), |u| format!("{}://{}", u.scheme(), u.host_str().unwrap_or("")));
                return Err(format!("{}: vendor {}'s `{}` ({}) is not https without credentials, and license keys are sent there: the catalog is not taken", url, v["name"], field, shown));
            }
        }
    }
    Ok(())
}

/// Whether `line` has not been said by this process: the catalog is read again every few
/// minutes while a paid package is loaded, and its age is said once.
fn first_time(line: &str) -> bool {
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let new = !said.iter().any(|l| l == line);
    if new {
        said.push(line.to_string());
    }
    new
}

/// The vault's own check of a vendor catalog.
fn vault_takes(text: &str) -> Result<(), String> {
    quillo_vault::verify_catalog(text).map(|_| ()).map_err(|e| e.to_string())
}

/// `fetch_or_cached_catalog`, by `keys` and with `vault` as the vault's check.
/// `record` and `now`: `signed::catalog_fresh`'s.
fn catalog_with(dir: &Path, registry: &str, force_fetch: bool, keys: &crate::signed::Keys, vault: &dyn Fn(&str) -> Result<(), String>, record: Option<&Path>, now: u64) -> Result<String, String> {
    let cache = catalog_cache_path(dir);
    let url = format!("{}/vendors/index.json", registry);
    let agent = http_agent();
    let fetched = http_get(&agent, &url).and_then(|bytes| {
        let ed = http_get(&agent, &format!("{}.sig", url)).map_err(|e| format!("{}: the vendor catalog's signature could not be read ({})", url, e))?;
        let ml = http_get(&agent, &format!("{}.mldsa.sig", url)).map_err(|e| format!("{}: the vendor catalog's ML-DSA-65 signature could not be read ({})", url, e))?;
        Ok((bytes, ed, ml))
    });
    match fetched {
        Ok((bytes, ed, ml)) => {
            if let Err(which) = keys.check(&bytes, Some(&ed), Some(&ml)) {
                let (scheme, ending) = which.said();
                return Err(format!("{}: the vendor catalog is not signed with Quillo's key ({}, {}{}): it was changed after it was signed, or is not Quillo's", url, scheme, url, ending));
            }
            let text = String::from_utf8(bytes).map_err(|_| format!("{}: invalid UTF-8", url))?;
            vault(&text)?;
            endpoints_are_https(&text, &url, registry)?;
            // Not an older one than was read before: refused as one wrongly signed is, and
            // the kept copy stays (FEEDBACK121.md, Q-1951; branch feedback123-130).
            for line in catalog_fresh(&text, &url, registry, record, now)? {
                if first_time(&line) {
                    eprintln!("quillo: {}", line);
                }
            }
            let _ = write_atomic(&cache, text.as_bytes());
            let _ = write_atomic(&catalog_sig_path(dir, ".sig"), &ed);
            let _ = write_atomic(&catalog_sig_path(dir, ".mldsa.sig"), &ml);
            Ok(text)
        }
        Err(fetch_err) => match force_fetch {
            true => Err(fetch_err),
            false => cached_catalog(dir, registry, keys, vault, record).ok_or(fetch_err),
        },
    }
}

/// The cached vendor catalog, where it still carries both signatures and the vault takes it.
/// One kept by a Quillo before the two signatures has none beside it, and is not taken.
/// Nor is one older than the newest read from `registry` before (`record`): the folder it is
/// kept in comes with the program, and a repository or an archive can bring last month's
/// catalog with its signatures (FEEDBACK121.md, Q-1951; branch feedback123-130). Its age is
/// not said: with the registry out of reach, the kept one is as old as it is.
fn cached_catalog(dir: &Path, registry: &str, keys: &crate::signed::Keys, vault: &dyn Fn(&str) -> Result<(), String>, record: Option<&Path>) -> Option<String> {
    let bytes = crate::error::read_file(&catalog_cache_path(dir)).ok()?;
    let ed = crate::error::read_file(&catalog_sig_path(dir, ".sig")).ok()?;
    let ml = crate::error::read_file(&catalog_sig_path(dir, ".mldsa.sig")).ok()?;
    keys.check(&bytes, Some(&ed), Some(&ml)).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    vault(&text).ok()?;
    endpoints_are_https(&text, &catalog_cache_path(dir).display().to_string(), registry).ok()?;
    // At time 0 nothing is old: no line to say comes back.
    catalog_fresh(&text, &catalog_cache_path(dir).display().to_string(), registry, record, 0).ok()?;
    Some(text)
}

fn spawn_refresh_thread() {
    REFRESH_STARTED.get_or_init(|| {
        std::thread::Builder::new()
            .name("quillo-vault-refresh".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(REFRESH_TICK_SECS));
                refresh_active_leases();
            })
            .ok();
    });
}

fn refresh_active_leases() {
    let items: Vec<(String, ActivePackage)> = active_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if items.is_empty() {
        return;
    }
    let now = now_unix();
    let agent = http_agent();
    let machine = quillo_vault::machine_id();
    for (k, pkg) in items {
        if pkg.unloaded_reason.is_some() {
            continue;
        }
        // Check vendor catalog revocation and renew lease ahead of expiry.
        let cat_json = match fetch_or_cached_catalog(&pkg.program_dir, &pkg.registry, true) {
            Ok(c) => c,
            // The kept one only with its two signatures (FEEDBACK121.md, Q-1950; branch
            // feedback121).
            Err(_) => match cached_catalog(&pkg.program_dir, &pkg.registry, &crate::signed::Keys::quillos(), &vault_takes, catalog_record(&pkg.registry).as_deref()) {
                Some(c) => c,
                None => continue,
            },
        };
        let Ok(catalog) = quillo_vault::verify_catalog(&cat_json) else {
            apply_refusal(&k, &pkg, format!("{}/{}: vendor catalog verification failed", pkg.vendor, pkg.product));
            continue;
        };
        let Some(vendor_entry) = catalog.vendors.iter().find(|v| v.name == pkg.vendor) else {
            apply_refusal(&k, &pkg, format!("{}/{}: vendor `{}` removed from catalog", pkg.vendor, pkg.product, pkg.vendor));
            continue;
        };
        if vendor_entry.status != "active" {
            apply_refusal(&k, &pkg, format!("{}/{}: vendor `{}` is {}", pkg.vendor, pkg.product, pkg.vendor, vendor_entry.status));
            continue;
        }
        if now.saturating_add(REFRESH_LEAD_SECS) < pkg.expires {
            continue;
        }
        let Some(license_key) = read_license_key(&pkg.program_dir, &pkg.vendor) else {
            if now > pkg.expires.saturating_add(pkg.grace_secs) {
                apply_refusal(&k, &pkg, format!("{}/{}: license expired and {} is missing", pkg.vendor, pkg.product, vendor_env_key(&pkg.vendor)));
            }
            continue;
        };
        let verify_url = format!("{}/verify", vendor_entry.endpoint.trim_end_matches('/'));
        let body = serde_json::json!({
            "vendor": pkg.vendor,
            "product": pkg.product,
            "kind": pkg.kind,
            "version": pkg.version,
            "license_key": license_key,
            "machine": machine,
        });
        match http_post_json(&agent, &verify_url, &body) {
            Ok((status, resp_text)) if (200..300).contains(&status) => {
                match quillo_vault::verify_lease(
                    &resp_text,
                    &catalog,
                    &pkg.vendor,
                    &pkg.product,
                    &pkg.version,
                    &pkg.kind,
                    &machine,
                    now,
                    false,
                ) {
                    Ok((lease, action, _)) => {
                        let _ = write_atomic(&lease_path(&pkg.program_dir, &pkg.vendor, &pkg.product), resp_text.as_bytes());
                        if let Some(entry) = active_map().lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_mut(&k) {
                            entry.expires = lease.expires;
                            entry.grace_secs = lease.grace_secs;
                            entry.on_refusal = action;
                        }
                    }
                    Err(e) => apply_refusal(&k, &pkg, e.to_string()),
                }
            }
            Ok((status, resp_text)) if status == 401 || status == 403 || status == 404 => {
                let msg = serde_json::from_str::<serde_json::Value>(&resp_text)
                    .ok()
                    .and_then(|j| j["error"].as_str().map(str::to_string))
                    .unwrap_or_else(|| format!("vendor `{}` refused license ({})", pkg.vendor, status));
                apply_refusal(&k, &pkg, format!("{}/{}: {}", pkg.vendor, pkg.product, msg));
            }
            _ => {
                if now > pkg.expires.saturating_add(pkg.grace_secs) {
                    apply_refusal(&k, &pkg, format!("{}/{}: license expired and vendor `{}` could not be reached", pkg.vendor, pkg.product, pkg.vendor));
                }
            }
        }
    }
}

fn apply_refusal(key: &str, pkg: &ActivePackage, reason: String) {
    let _ = std::fs::remove_file(lease_path(&pkg.program_dir, &pkg.vendor, &pkg.product));
    ANY_REFUSAL.store(true, Ordering::Release);
    if pkg.on_refusal == RefusalAction::Stop {
        *global_stop_slot().lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(reason.clone());
    }
    if let Some(entry) = active_map().lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_mut(key) {
        entry.unloaded_reason = Some(reason);
    }
}

/// Validates that `sha256` is a non-empty 64-character hex digest (FEEDBACK104, Q-1564).
pub fn is_valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Why a downloaded package is not taken, by its hash: the vendor's catalog must state a
/// SHA-256 and the download must have it. An entry with none (or one dropped on the way) was
/// written and locked under whatever hash the download had, a hash nobody vouched for, as
/// `unlock_qwep` did before Q-1564 (FEEDBACK117.md, Q-1880; branch feedback117).
pub fn package_sha_problem(expected: &str, got: &str) -> Option<String> {
    if !is_valid_sha256(expected) {
        return Some("the vendor's catalog states no SHA-256 for it (64 hex digits), and a package no one vouches a hash for is not taken; nothing was written".to_string());
    }
    if !got.eq_ignore_ascii_case(expected) {
        return Some(format!("SHA-256 mismatch (got {}, expected {}); nothing was written", got, expected));
    }
    None
}

/// Validates that a `quillo.lock` download URL is HTTPS without credentials and matches the signed
/// vendor catalog's endpoint, catalog, or registry host (FEEDBACK104, Q-1564).
pub fn lock_url_matches_vendor(
    lock_url: &str,
    vendor_endpoint: &str,
    vendor_catalog: Option<&str>,
    registry: &str,
) -> Result<(), String> {
    let parsed = url::Url::parse(lock_url).map_err(|e| format!("invalid package URL `{}`: {}", lock_url, e))?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!("package URL `{}` must use https without credentials", lock_url));
    }
    let Some(host) = parsed.host_str() else {
        return Err(format!("package URL `{}` has no host", lock_url));
    };
    let allowed = [Some(vendor_endpoint), vendor_catalog, Some(registry)]
        .into_iter()
        .flatten()
        .filter_map(|u| url::Url::parse(u).ok())
        .filter(|u| u.scheme() == "https")
        .filter_map(|u| u.host_str().map(str::to_string))
        .any(|h| h.eq_ignore_ascii_case(host));
    if !allowed {
        return Err(format!("package URL `{}` host `{}` does not match signed vendor catalog", lock_url, host));
    }
    Ok(())
}

fn find_lock_entry(program_dir: &Path, qwep_path: &Path) -> Result<LockEntry, String> {
    let rel = qwep_path
        .strip_prefix(program_dir)
        .unwrap_or(qwep_path)
        .to_string_lossy()
        .replace('\\', "/");
    let file_name = qwep_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let entries = read_lock(program_dir)?;
    entries
        .into_iter()
        .find(|e| e.file == rel || e.file == file_name)
        // What is missing is quillo.lock's entry, not the file (FEEDBACK108.md, Q-1680; branch
        // feedback107-109).
        .ok_or_else(|| format!("{} is not here, and {} has no entry with file = \"{}\"", rel, LOCK_FILE, rel))
}

fn verify_active_vendor(
    program_dir: &Path,
    vendor: &str,
    product: &str,
) -> Result<(String, String, quillo_vault::VendorEntry), String> {
    let registry = registry_url(None);
    let cat_json = fetch_or_cached_catalog(program_dir, &registry, false)?;
    let catalog = quillo_vault::verify_catalog(&cat_json).map_err(|e| e.to_string())?;
    let vendor_entry = catalog
        .vendors
        .iter()
        .find(|v| v.name == vendor)
        .ok_or_else(|| format!("unknown vendor `{}` in Quillo catalog", vendor))?
        .clone();
    if vendor_entry.status != "active" {
        return Err(format!(
            "vendor `{}` has status `{}`: `{}/{}` cannot load",
            vendor, vendor_entry.status, vendor, product
        ));
    }
    Ok((registry, cat_json, vendor_entry))
}

/// Unlocks and parses `.qwep` inside the vault without exposing plaintext outside.
pub fn unlock_qwep<T>(
    program_dir: &Path,
    qwep_path: &Path,
    parser: impl FnOnce(&PublicHeader, &LeaseLimits, &str) -> Result<T, String>,
) -> Result<UnlockResult<T>, String> {
    not_a_link(qwep_path)?;
    // Enforce slug, policy, and official-build gates before any `quillo.lock` network fetch or
    // disk write (FEEDBACK104, Q-1564 / Q-1565).
    let (bytes, hdr, cat_json, vendor_entry) = if let Ok(bytes) = crate::error::read_file(qwep_path) {
        let hdr = read_header(&bytes).map_err(|e| format!("{}: {}", qwep_path.display(), e))?;
        if !valid_slug(&hdr.vendor) || !valid_slug(&hdr.product) {
            return Err(format!("{}: invalid vendor or product name in package header", qwep_path.display()));
        }
        crate::policy::get().package(&hdr.vendor, &hdr.product)?;
        if !quillo_vault::is_official() {
            return Err(format!("{}/{}: this package needs an official Quillo build", hdr.vendor, hdr.product));
        }
        let (_registry, cat_json, vendor_entry) = verify_active_vendor(program_dir, &hdr.vendor, &hdr.product)?;
        (bytes, hdr, cat_json, vendor_entry)
    } else {
        let entry = find_lock_entry(program_dir, qwep_path)?;
        if !valid_slug(&entry.vendor) || !valid_slug(&entry.product) {
            return Err(format!("{}: invalid vendor or product name in {}", qwep_path.display(), LOCK_FILE));
        }
        crate::policy::get().package(&entry.vendor, &entry.product)?;
        if !quillo_vault::is_official() {
            return Err(format!("{}/{}: this package needs an official Quillo build", entry.vendor, entry.product));
        }
        if entry.url.is_empty() || !is_valid_sha256(&entry.sha256) {
            return Err(format!(
                "{} is missing and {} lacks a valid download URL/sha256 for `{}/{}`",
                qwep_path.display(),
                LOCK_FILE,
                entry.vendor,
                entry.product
            ));
        }
        let (registry, cat_json, vendor_entry) = verify_active_vendor(program_dir, &entry.vendor, &entry.product)?;
        lock_url_matches_vendor(&entry.url, &vendor_entry.endpoint, vendor_entry.catalog.as_deref(), &registry)?;
        let bytes = http_get(&http_agent(), &entry.url)?;
        let got = hex_sha256(&bytes);
        if !got.eq_ignore_ascii_case(&entry.sha256) {
            return Err(format!(
                "{}: downloaded SHA-256 {} does not match {} ({})",
                entry.file, got, LOCK_FILE, entry.sha256
            ));
        }
        let hdr = read_header(&bytes).map_err(|e| format!("{}: {}", qwep_path.display(), e))?;
        if !valid_slug(&hdr.vendor) || !valid_slug(&hdr.product) || hdr.vendor != entry.vendor || hdr.product != entry.product {
            return Err(format!("{}: downloaded package header does not match {}", qwep_path.display(), LOCK_FILE));
        }
        write_atomic(qwep_path, &bytes)?;
        (bytes, hdr, cat_json, vendor_entry)
    };

    let now = now_unix();
    let cache_file = lease_path(program_dir, &hdr.vendor, &hdr.product);
    let cached_lease = not_a_link(&cache_file).ok().and_then(|_| std::fs::read_to_string(&cache_file).ok());
    let machine = quillo_vault::machine_id();
    let agent = http_agent();

    let (lease_json, allow_grace, fresh) = if let Some(license_key) = read_license_key(program_dir, &hdr.vendor) {
        let verify_url = format!("{}/verify", vendor_entry.endpoint.trim_end_matches('/'));
        let body = serde_json::json!({
            "vendor": hdr.vendor,
            "product": hdr.product,
            "kind": hdr.kind,
            "version": hdr.version,
            "license_key": license_key,
            "machine": machine,
        });
        match http_post_json(&agent, &verify_url, &body) {
            // Kept once it has opened the package, not here (`keep_checked`).
            Ok((status, text)) if (200..300).contains(&status) => (text, false, true),
            Ok((status, text)) if status == 401 || status == 403 || status == 404 => {
                let _ = std::fs::remove_file(&cache_file);
                let msg = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|j| j["error"].as_str().map(str::to_string))
                    .unwrap_or_else(|| format!("license refused by `{}` ({})", hdr.vendor, status));
                return Err(format!("{}/{}: {}", hdr.vendor, hdr.product, msg));
            }
            _ => match cached_lease {
                Some(cached) => (cached, true, false),
                None => {
                    return Err(format!(
                        "{}/{}: could not verify license with `{}` and no cached lease exists",
                        hdr.vendor, hdr.product, hdr.vendor
                    ))
                }
            },
        }
    } else if let Some(cached) = cached_lease {
        (cached, true, false)
    } else {
        return Err(format!(
            "{}/{}: missing license key (set {} or put it in {})",
            hdr.vendor,
            hdr.product,
            vendor_env_key(&hdr.vendor),
            SITE_ENV_FILE
        ));
    };

    let secret: BuildSecret = build_secret();
    keep_checked(&cache_file, &lease_json, fresh, unlock_and_parse(&bytes, &lease_json, &cat_json, &secret, now, allow_grace, parser))
}

/// What becomes of the kept lease once the vault has answered. A lease the vendor just sent
/// (`fresh`) is kept when it has opened the package, and not before: it was written first and
/// checked after, so one answer with a bad signature (a vendor's server gone wrong, a proxy's
/// page with a 200) took the place of the good lease, and the next start with the vendor out
/// of reach had no lease to run on. Such an answer now leaves the kept one as it is. A lease
/// the vault refuses or finds expired is removed, as before
/// (FEEDBACK121.md, Q-1955; branch feedback123-130).
fn keep_checked<T>(cache_file: &Path, lease_json: &str, fresh: bool, opened: Result<T, VaultError>) -> Result<T, String> {
    match opened {
        Ok(v) => {
            if fresh {
                let _ = write_atomic(cache_file, lease_json.as_bytes());
            }
            Ok(v)
        }
        Err(e @ (VaultError::LicenseRefused(_) | VaultError::LicenseExpired(_))) => {
            let _ = std::fs::remove_file(cache_file);
            Err(e.to_string())
        }
        Err(other) => Err(other.to_string()),
    }
}

/// Registers an unlocked package so background lease refresh and refusal handling apply.
pub fn track_unlocked(program_dir: &Path, info: &UnlockInfo, symbols: Vec<String>) {
    let k = key_for(&info.vendor, &info.product);
    active_map().lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(
        k,
        ActivePackage {
            vendor: info.vendor.clone(),
            product: info.product.clone(),
            kind: info.kind.clone(),
            version: info.version.clone(),
            program_dir: program_dir.to_path_buf(),
            registry: registry_url(None),
            expires: info.expires,
            grace_secs: info.grace_secs,
            on_refusal: info.on_refusal,
            unloaded_reason: None,
            symbols,
        },
    );
    spawn_refresh_thread();
}

/// Loads a `.qwep` package inside `Interp::run_use`: decrypts & parses inside the vault.
pub fn use_qwep(
    it: &mut Interp,
    qwep: &Path,
    only: Option<&[(String, String)]>,
    renames: Option<&HashMap<String, Option<String>>>,
    line: u32,
) -> Result<(), Ctrl> {
    let base_dir = it.base_dir.to_path_buf();
    let fname = qwep.display().to_string();
    // A paid package asks its catalog, `quillo.lock`'s URL and its vendor's lease over the
    // network: not from a test unless allowed (FEEDBACK107.md, Q-1597; branch feedback107-109).
    if it.test_mode && !crate::testing::allows(crate::testing::ALLOW_PACKAGES) {
        let shown = qwep.file_name().map_or_else(|| fname.clone(), |n| n.to_string_lossy().into_owned());
        return Err(Ctrl::Error(Box::new(QuilloError::new(format!("`{}` is a paid package, which asks its vendor over the network: `quillo test` loads one only with `--allow packages`", shown), line).in_file(&fname))));
    }
    enum UnlockedKind {
        Ast { stmts: std::sync::Arc<Vec<crate::ast::Stmt>>, symbols: Vec<String> },
        RustSource(String),
    }

    let res = unlock_qwep(&base_dir, qwep, |hdr, limits, src| {
        if hdr.kind == "plugin" {
            Ok(UnlockedKind::RustSource(src.to_string()))
        } else {
            let mut stmts = Parser::new(src).parse_program().map_err(|e| format!("{}:{}: {}", fname, e.line, e.msg))?;
            if let Some(max_c) = limits.max_components {
                let n = stmts.iter().filter(|s| matches!(s, crate::ast::Stmt::Fn(f) if f.component)).count() as u32;
                if n > max_c {
                    return Err(format!("{}/{}: license allows at most {} components (package has {})", hdr.vendor, hdr.product, max_c, n));
                }
            }
            let mut syms = Vec::new();
            for s in &stmts {
                if let crate::ast::Stmt::Fn(f) = s {
                    syms.push(f.name.clone());
                }
            }
            let _ = &mut stmts;
            Ok(UnlockedKind::Ast {
                stmts: std::sync::Arc::new(stmts),
                symbols: syms,
            })
        }
    })
    .map_err(|e| Ctrl::Error(Box::new(QuilloError::new(e, line).in_file(&fname))))?;

    let info = res.info;
    match res.value {
        UnlockedKind::Ast { stmts, symbols } => {
            track_unlocked(&base_dir, &info, symbols);
            std::sync::Arc::make_mut(&mut it.program).push(stmts.clone());
            let g = it.globals.clone();
            let was_file = it.cur_file.replace(std::sync::Arc::from(fname.as_str()));
            let mut ran_res = Ok(());
            for s in stmts.iter() {
                match it.exec_stmt(s, &g) {
                    Ok(_) => {}
                    Err(Ctrl::Return(_)) => break,
                    Err(e) => {
                        ran_res = Err(match e {
                            Ctrl::Error(err) => Ctrl::Error(Box::new(err.in_file(&fname))),
                            other => other,
                        });
                        break;
                    }
                }
            }
            it.cur_file = was_file;
            ran_res
        }
        UnlockedKind::RustSource(src) => {
            let loaded = crate::native::use_unlocked_rust(it, qwep, &src, only, renames, line)?;
            track_unlocked(&base_dir, &info, loaded);
            Ok(())
        }
    }
}

#[derive(Debug, Default)]
struct AddOptions {
    vendor: String,
    kind: Option<String>,
    product: Option<String>,
    version: Option<String>,
    license_key: Option<String>,
    dir: Option<PathBuf>,
    registry: Option<String>,
}

fn parse_add_args(args: &[String]) -> Result<AddOptions, String> {
    let mut o = AddOptions::default();
    let mut pos: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a, None),
        };
        let mut take = |what: &str| -> Result<String, String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("`{}` requires {}", flag, what))
        };
        match flag {
            "--license-key" => o.license_key = Some(take("a license key or `-`")?),
            "--dir" => o.dir = Some(PathBuf::from(take("a folder")?)),
            "--registry" => o.registry = Some(take("a URL")?),
            "--help" | "-h" => return Err(String::new()),
            f if f.starts_with('-') => return Err(format!("unknown option `{}`", f)),
            p => pos.push(p.to_string()),
        }
        i += 1;
    }
    if pos.is_empty() {
        return Err("missing <vendor>".into());
    }
    if let Some((v, rest)) = pos[0].split_once('/') {
        let (prod, ver) = match rest.split_once('@') {
            Some((p, vr)) => (p, Some(vr.trim_start_matches('v').to_string())),
            None => (rest, None),
        };
        o.vendor = v.to_ascii_lowercase();
        o.product = Some(prod.to_ascii_lowercase());
        o.version = ver;
        if let Some(k) = pos.get(1) {
            if !matches!(k.as_str(), "component" | "plugin") {
                return Err(format!("expected `component` or `plugin`, got `{}`", k));
            }
            o.kind = Some(k.clone());
        }
    } else {
        o.vendor = pos[0].to_ascii_lowercase();
        if pos.len() < 2 || !matches!(pos[1].as_str(), "component" | "plugin") {
            return Err("expected `quillo add <vendor> component|plugin [<name>]`".into());
        }
        o.kind = Some(pos[1].clone());
        if let Some(p) = pos.get(2) {
            let (prod, ver) = match p.split_once('@') {
                Some((n, vr)) => (n, Some(vr.trim_start_matches('v').to_string())),
                None => (p.as_str(), None),
            };
            o.product = Some(prod.to_ascii_lowercase());
            o.version = ver;
        }
    }
    if !valid_slug(&o.vendor) || o.product.as_deref().is_some_and(|p| !valid_slug(p)) {
        return Err("vendor and product names may use only letters, digits, `_`, and `-`".into());
    }
    Ok(o)
}

fn read_key_from_arg_or_env(arg: Option<&str>, dir: &Path, vendor: &str) -> Result<String, String> {
    match arg {
        Some("-") => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf).map_err(|e| format!("reading license key from stdin: {}", e))?;
            let k = buf.trim().to_string();
            if k.is_empty() {
                return Err("no license key read from stdin".into());
            }
            Ok(k)
        }
        Some(k) => Ok(k.trim().to_string()),
        None => read_license_key(dir, vendor).ok_or_else(|| {
            format!(
                "missing license key for `{}`: pass `--license-key -` or set {} in your environment or {}",
                vendor,
                vendor_env_key(vendor),
                SITE_ENV_FILE
            )
        }),
    }
}

pub fn add_main(args: &[String]) -> i32 {
    let o = match parse_add_args(args) {
        Ok(o) => o,
        Err(e) if e.is_empty() => {
            println!("{}", ADD_USAGE);
            return 0;
        }
        Err(e) => {
            eprintln!("quillo add: {}", e);
            eprintln!("{}", ADD_USAGE);
            return 2;
        }
    };
    let dir = o.dir.unwrap_or_else(|| PathBuf::from("."));
    let registry = registry_url(o.registry.as_deref());
    if !quillo_vault::is_official() {
        eprintln!("quillo add: paid packages need an official Quillo build");
        return 1;
    }
    if let Ok(pol) = crate::policy::load(&dir.join("main.qwe"), &[]) {
        if let Err(e) = pol.package(&o.vendor, o.product.as_deref().unwrap_or("*")) {
            eprintln!("quillo add: {}", e);
            return 1;
        }
    }
    let license_key = match read_key_from_arg_or_env(o.license_key.as_deref(), &dir, &o.vendor) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("quillo add: {}", e);
            return 2;
        }
    };
    let cat_json = match fetch_or_cached_catalog(&dir, &registry, true) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("quillo add: {}", e);
            return 1;
        }
    };
    let catalog = match quillo_vault::verify_catalog(&cat_json) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("quillo add: {}", e);
            return 1;
        }
    };
    let Some(vendor_entry) = catalog.vendors.iter().find(|v| v.name == o.vendor) else {
        eprintln!("quillo add: unknown vendor `{}` in {}/vendors/index.json", o.vendor, registry);
        return 1;
    };
    if vendor_entry.status != "active" {
        eprintln!("quillo add: vendor `{}` is `{}` and cannot issue packages", o.vendor, vendor_entry.status);
        return 1;
    }
    let agent = http_agent();
    let vcat_url = vendor_entry
        .catalog
        .clone()
        .unwrap_or_else(|| format!("{}/catalog.json", vendor_entry.endpoint.trim_end_matches('/')));
    let vcat_bytes = match http_get(&agent, &vcat_url) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("quillo add: {}", e);
            return 1;
        }
    };
    let vcat: serde_json::Value = match serde_json::from_slice(&vcat_bytes) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("quillo add: {}: invalid catalog JSON ({})", vcat_url, e);
            return 1;
        }
    };
    let items = vcat["packages"].as_array().cloned().unwrap_or_default();
    let candidates: Vec<&serde_json::Value> = items
        .iter()
        .filter(|p| o.kind.as_deref().is_none_or(|k| p["kind"].as_str() == Some(k)))
        .filter(|p| o.product.as_deref().is_none_or(|n| p["name"].as_str() == Some(n)))
        .collect();
    let pkg = match candidates.as_slice() {
        [one] => *one,
        [] => {
            eprintln!("quillo add: vendor `{}` offers no matching package", o.vendor);
            return 1;
        }
        many => {
            let names: Vec<&str> = many.iter().filter_map(|p| p["name"].as_str()).collect();
            eprintln!("quillo add: vendor `{}` has multiple packages ({}); specify one", o.vendor, names.join(", "));
            return 2;
        }
    };
    let product = pkg["name"].as_str().unwrap_or("").to_string();
    let kind = pkg["kind"].as_str().unwrap_or("component").to_string();
    let version = o.version.unwrap_or_else(|| pkg["version"].as_str().unwrap_or("1.0.0").to_string());
    let sha_expected = pkg["sha256"].as_str().unwrap_or("").to_string();
    let pkg_url = pkg["url"].as_str().unwrap_or("").to_string();
    if pkg_url.is_empty() || !valid_slug(&product) {
        eprintln!("quillo add: vendor catalog entry for `{}` is incomplete", o.vendor);
        return 1;
    }

    let machine = quillo_vault::machine_id();
    let activate_url = format!("{}/activate", vendor_entry.endpoint.trim_end_matches('/'));
    let (status, lease_text) = match http_post_json(
        &agent,
        &activate_url,
        &serde_json::json!({
            "vendor": o.vendor,
            "product": product,
            "kind": kind,
            "version": version,
            "license_key": license_key,
            "machine": machine,
        }),
    ) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("quillo add: {}", e);
            return 1;
        }
    };
    if !(200..300).contains(&status) {
        eprintln!("quillo add: `{}` refused activation ({}): {}", o.vendor, status, lease_text);
        return 1;
    }
    if let Err(e) = quillo_vault::verify_lease(
        &lease_text,
        &catalog,
        &o.vendor,
        &product,
        &version,
        &kind,
        &machine,
        now_unix(),
        false,
    ) {
        eprintln!("quillo add: {}", e);
        return 1;
    }

    let bytes = match http_get(&agent, &pkg_url) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("quillo add: {}", e);
            return 1;
        }
    };
    let got_sha = hex_sha256(&bytes);
    if let Some(why) = package_sha_problem(&sha_expected, &got_sha) {
        eprintln!("quillo add: `{}/{}`: {}", o.vendor, product, why);
        return 1;
    }
    let out_file = format!("{}.qwep", product);
    let out_path = dir.join(&out_file);
    if let Err(e) = write_atomic(&out_path, &bytes) {
        eprintln!("quillo add: {}", e);
        return 1;
    }
    if let Err(e) = write_atomic(&lease_path(&dir, &o.vendor, &product), lease_text.as_bytes()) {
        eprintln!("quillo add: {}", e);
        return 1;
    }
    if let Err(e) = upsert_lock(
        &dir,
        LockEntry {
            vendor: o.vendor.clone(),
            product: product.clone(),
            kind: kind.clone(),
            version: version.clone(),
            sha256: got_sha,
            file: out_file.clone(),
            url: pkg_url,
        },
    ) {
        eprintln!("quillo add: {}", e);
        return 1;
    }
    println!("added {}/{} {} ({}) -> {}", o.vendor, product, version, kind, out_path.display());
    println!("Use it in a program: use \"{}\"", out_file);
    println!("Keep your key in {} or {} (never commit it).", vendor_env_key(&o.vendor), SITE_ENV_FILE);
    0
}

pub fn remove_main(args: &[String]) -> i32 {
    let o = match parse_add_args(args) {
        Ok(o) => o,
        Err(e) if e.is_empty() => {
            println!("{}", REMOVE_USAGE);
            return 0;
        }
        Err(e) => {
            eprintln!("quillo remove: {}", e);
            eprintln!("{}", REMOVE_USAGE);
            return 2;
        }
    };
    let dir = o.dir.unwrap_or_else(|| PathBuf::from("."));
    let entries = match read_lock(&dir) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("quillo remove: {}", e);
            return 1;
        }
    };
    let matches: Vec<LockEntry> = entries
        .into_iter()
        .filter(|e| e.vendor == o.vendor)
        .filter(|e| o.kind.as_deref().is_none_or(|k| e.kind == k))
        .filter(|e| o.product.as_deref().is_none_or(|p| e.product == p))
        .collect();
    if matches.is_empty() {
        eprintln!("quillo remove: no matching package from `{}` in {}", o.vendor, LOCK_FILE);
        return 1;
    }
    if matches.len() > 1 {
        let names: Vec<&str> = matches.iter().map(|m| m.product.as_str()).collect();
        eprintln!("quillo remove: multiple packages match `{}` ({}); specify the name", o.vendor, names.join(", "));
        return 2;
    }
    let target = &matches[0];
    let registry = registry_url(o.registry.as_deref());
    if let Some(license_key) = read_license_key(&dir, &target.vendor) {
        if let Ok(cat_json) = fetch_or_cached_catalog(&dir, &registry, false) {
            if let Ok(cat) = quillo_vault::verify_catalog(&cat_json) {
                if let Some(vendor_entry) = cat.vendors.iter().find(|v| v.name == target.vendor) {
                    let release_url = format!("{}/release", vendor_entry.endpoint.trim_end_matches('/'));
                    let _ = http_post_json(
                        &http_agent(),
                        &release_url,
                        &serde_json::json!({
                            "vendor": target.vendor,
                            "product": target.product,
                            "kind": target.kind,
                            "license_key": license_key,
                            "machine": quillo_vault::machine_id(),
                        }),
                    );
                }
            }
        }
    }
    let pkg_path = dir.join(&target.file);
    if pkg_path.exists() {
        let _ = std::fs::remove_file(&pkg_path);
    }
    let lp = lease_path(&dir, &target.vendor, &target.product);
    if lp.exists() {
        let _ = std::fs::remove_file(&lp);
    }
    if let Err(e) = remove_lock(&dir, &target.vendor, &target.product) {
        eprintln!("quillo remove: {}", e);
        return 1;
    }
    println!("removed {}/{} ({})", target.vendor, target.product, target.file);
    let var = vendor_env_key(&target.vendor);
    if crate::dotenv::read_site_env_var(&dir, &var).is_some() {
        println!("Note: {} is still present in {}.", var, SITE_ENV_FILE);
    }
    0
}

fn build_component_schemas(src: &str) -> Result<Vec<ComponentSchema>, String> {
    let stmts = Parser::new(src).parse_program().map_err(|e| format!("line {}: {}", e.line, e.msg))?;
    let mut out = Vec::new();
    for s in stmts {
        if let crate::ast::Stmt::Fn(f) = s {
            if f.name.starts_with('_') {
                continue;
            }
            let eff_mask = f.effects.as_ref().map(|es| {
                crate::ast::effects_packed(crate::ast::allowed_by(es, |_| crate::ast::effect_bit("db")))
            });
            let kind = if f.component {
                "component"
            } else if f.server {
                "server_fn"
            } else if f.name.starts_with(|c: char| c.is_ascii_uppercase()) {
                "view"
            } else {
                "fn"
            };
            out.push(ComponentSchema {
                name: f.name.clone(),
                kind: kind.into(),
                params: f
                    .params
                    .iter()
                    .map(|p| (p.name.as_str().to_string(), p.ty.as_ref().map_or("any".into(), |t| t.text())))
                    .collect(),
                ret: f.ret.as_ref().map(|t| t.text()),
                effects: eff_mask,
                line: f.line,
            });
        }
    }
    Ok(out)
}

pub fn pack_main(args: &[String]) -> i32 {
    let mut input: Option<PathBuf> = None;
    let mut vendor = String::new();
    let mut product = String::new();
    let mut version = String::new();
    let mut kind: Option<String> = None;
    let mut summary = String::new();
    let mut out: Option<PathBuf> = None;
    let mut key_out: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a, None),
        };
        let mut take = |what: &str| -> Result<String, String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("`{}` requires {}", flag, what))
        };
        let r = match flag {
            "--vendor" => take("a vendor name").map(|v| vendor = v),
            "--product" => take("a product name").map(|v| product = v),
            "--version" => take("a version").map(|v| version = v),
            "--kind" => take("component or plugin").map(|v| kind = Some(v)),
            "--summary" => take("a summary").map(|v| summary = v),
            "--out" => take("an output path").map(|v| out = Some(PathBuf::from(v))),
            "--key-out" => take("a key output path").map(|v| key_out = Some(PathBuf::from(v))),
            "--help" | "-h" => {
                println!("{}", PACK_USAGE);
                return 0;
            }
            f if f.starts_with('-') => Err(format!("unknown option `{}`", f)),
            p => {
                input = Some(PathBuf::from(p));
                Ok(())
            }
        };
        if let Err(e) = r {
            eprintln!("quillo pack: {}", e);
            return 2;
        }
        i += 1;
    }

    let Some(inp) = input else {
        eprintln!("quillo pack: missing input file");
        eprintln!("{}", PACK_USAGE);
        return 2;
    };
    if !valid_slug(&vendor) || !valid_slug(&product) || version.is_empty() {
        eprintln!("quillo pack: `--vendor`, `--product`, and `--version` are required");
        return 2;
    }
    let src = match std::fs::read_to_string(&inp) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("quillo pack: {}: {}", inp.display(), e);
            return 1;
        }
    };
    let kind = kind.unwrap_or_else(|| {
        if crate::native::is_rust(&inp.to_string_lossy()) { "plugin".into() } else { "component".into() }
    });
    let (exports, components, effects) = if kind == "plugin" {
        let parsed = crate::native::parse(&src);
        let ex = parsed
            .exports
            .into_iter()
            .map(|e| ExportSchema {
                name: e.name,
                params: e.params,
                ret: e.ret.unwrap_or_default(),
                fails: false,
                effects: Some(crate::ast::effects_packed(e.effects)),
                line: e.line,
            })
            .collect();
        (ex, Vec::new(), parsed.effects.map(crate::ast::effects_packed))
    } else {
        match build_component_schemas(&src) {
            Ok(c) => (Vec::new(), c, None),
            Err(e) => {
                eprintln!("quillo pack: {}: {}", inp.display(), e);
                return 1;
            }
        }
    };
    let mut header = PublicHeader {
        format: 1,
        secret_version: 0,
        vendor: vendor.clone(),
        product: product.clone(),
        kind: kind.clone(),
        version: version.clone(),
        summary,
        effects,
        exports,
        components,
        sealed_build_nonce: String::new(),
        sealed_build: String::new(),
        payload_nonce: String::new(),
    };
    let mut r_vendor = [0u8; 32];
    let bytes = match pack_package(&mut header, &src, &build_secret(), &mut r_vendor) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("quillo pack: {}", e);
            return 1;
        }
    };
    let out_path = out.unwrap_or_else(|| PathBuf::from(format!("{}.qwep", product)));
    if let Err(e) = write_atomic(&out_path, &bytes) {
        eprintln!("quillo pack: {}", e);
        return 1;
    }
    if let Some(ko) = key_out {
        let key_json = serde_json::json!({
            "vendor": vendor,
            "product": product,
            "kind": kind,
            "version": version,
            "sha256": hex_sha256(&bytes),
            "key_share": crate::crypto::b64url(&r_vendor),
        });
        if let Err(e) = write_atomic(&ko, format!("{}\n", key_json).as_bytes()) {
            eprintln!("quillo pack: {}", e);
            return 1;
        }
    }
    println!("packed {}/{} {} -> {} (sha256: {})", vendor, product, version, out_path.display(), hex_sha256(&bytes));
    0
}

/// Silence dead-code warnings when helper constants aren't referenced by every cfg.
#[allow(dead_code)]
fn _default_grace() -> u64 {
    DEFAULT_GRACE_SECS
}

#[cfg(test)]
mod feedback121_tests {
    // FEEDBACK121.md, Q-1950 (branch feedback121): the vendor catalog needs Quillo's two
    // signatures over its bytes before the vault is asked, fetched or kept.
    use super::*;
    use aws_lc_rs::signature::{KeyPair as _, PqdsaKeyPair, ML_DSA_65_SIGNING};
    use ring::signature::KeyPair as _;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;

    /// A registry on a port of its own, `files` by path; anything else is a 404.
    fn registry(files: Vec<(&'static str, Vec<u8>)>) -> String {
        registry_of(Arc::new(Mutex::new(files)))
    }

    /// `registry`, serving what `files` holds at the time of each request.
    fn registry_of(files: Arc<Mutex<Vec<(&'static str, Vec<u8>)>>>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (status, body) = files.lock().unwrap().iter().find(|(p, _)| *p == path).map(|(_, b)| ("200 OK", b.clone())).unwrap_or(("404 Not Found", b"no".to_vec()));
                let _ = write!(s, "HTTP/1.1 {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", status, body.len());
                let _ = s.write_all(&body);
            }
        });
        format!("http://{}", addr)
    }

    /// A registry nothing listens at: a port bound and let go.
    fn gone() -> String {
        format!("http://{}", TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap())
    }

    struct Signer {
        ed: ring::signature::Ed25519KeyPair,
        ml: PqdsaKeyPair,
    }

    impl Signer {
        fn new() -> Signer {
            let ed = ring::signature::Ed25519KeyPair::from_pkcs8(ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap().as_ref()).unwrap();
            Signer { ed, ml: PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap() }
        }
        fn keys(&self) -> crate::signed::Keys {
            crate::signed::Keys { ed25519: vec![self.ed.public_key().as_ref().to_vec()], mldsa65: vec![self.ml.public_key().as_ref().to_vec()] }
        }
        fn ed_sig(&self, bytes: &[u8]) -> Vec<u8> {
            format!("{}\n", crate::crypto::b64url(self.ed.sign(bytes).as_ref())).into_bytes()
        }
        fn ml_sig(&self, bytes: &[u8]) -> Vec<u8> {
            let mut sig = vec![0u8; 3309];
            let n = self.ml.sign(bytes, &mut sig).unwrap();
            format!("{}\n", crate::crypto::b64url(&sig[..n])).into_bytes()
        }
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("quillo-feedback121-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const CATALOG: &[u8] = br#"{"format":1,"issued":1796000000,"vendors":[],"signature":"x"}"#;
    /// A day after `CATALOG` was issued.
    const NOW: u64 = 1_796_086_400;

    fn serve(catalog: &[u8], ed: Option<Vec<u8>>, ml: Option<Vec<u8>>) -> String {
        let mut files = vec![("/vendors/index.json", catalog.to_vec())];
        files.extend(ed.map(|s| ("/vendors/index.json.sig", s)));
        files.extend(ml.map(|s| ("/vendors/index.json.mldsa.sig", s)));
        registry(files)
    }

    fn kept(dir: &Path) -> (bool, bool, bool) {
        (catalog_cache_path(dir).exists(), catalog_sig_path(dir, ".sig").exists(), catalog_sig_path(dir, ".mldsa.sig").exists())
    }

    #[test]
    fn a_vendor_catalog_with_both_signatures_is_taken_and_kept_with_them() {
        let signer = Signer::new();
        let keys = signer.keys();
        let yes = |_: &str| -> Result<(), String> { Ok(()) };
        let dir = folder("good");
        let reg = serve(CATALOG, Some(signer.ed_sig(CATALOG)), Some(signer.ml_sig(CATALOG)));
        assert_eq!(catalog_with(&dir, &reg, true, &keys, &yes, None, NOW).unwrap().as_bytes(), CATALOG);
        assert_eq!(kept(&dir), (true, true, true));
        assert_eq!(catalog_sig_path(&dir, ".mldsa.sig"), dir.join(".quillo").join("vendors-index.json.mldsa.sig"));
        // The registry not reached: the kept one, with its signatures; not when a fetch is asked for.
        assert_eq!(catalog_with(&dir, &gone(), false, &keys, &yes, None, NOW).unwrap().as_bytes(), CATALOG);
        assert!(catalog_with(&dir, &gone(), true, &keys, &yes, None, NOW).is_err());
        // Kept, and then the vault refuses it (a vendor catalog of another root): not taken.
        let no = |_: &str| -> Result<(), String> { Err("the vault says no".into()) };
        assert!(catalog_with(&dir, &gone(), false, &keys, &no, None, NOW).is_err());
        assert_eq!(cached_catalog(&dir, "http://127.0.0.1:9", &keys, &no, None), None);
        // Other keys than it was signed with: the kept one is not theirs.
        assert_eq!(cached_catalog(&dir, "http://127.0.0.1:9", &Signer::new().keys(), &yes, None), None);
        // The kept catalog changed by one byte, or one signature gone: not taken.
        let cache = catalog_cache_path(&dir);
        let mut changed = CATALOG.to_vec();
        changed[10] ^= 1;
        std::fs::write(&cache, &changed).unwrap();
        assert_eq!(cached_catalog(&dir, "http://127.0.0.1:9", &keys, &yes, None), None);
        std::fs::write(&cache, CATALOG).unwrap();
        assert_eq!(cached_catalog(&dir, "http://127.0.0.1:9", &keys, &yes, None).as_deref().map(str::as_bytes), Some(CATALOG));
        for ending in [".sig", ".mldsa.sig"] {
            let at = catalog_sig_path(&dir, ending);
            let was = std::fs::read(&at).unwrap();
            std::fs::remove_file(&at).unwrap();
            assert_eq!(cached_catalog(&dir, "http://127.0.0.1:9", &keys, &yes, None), None, "{}", ending);
            std::fs::write(&at, was).unwrap();
        }
        std::fs::remove_file(&cache).unwrap();
        assert_eq!(cached_catalog(&dir, "http://127.0.0.1:9", &keys, &yes, None), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_vendor_catalog_missing_a_signature_or_changed_is_refused_and_not_kept() {
        let signer = Signer::new();
        let keys = signer.keys();
        let yes = |_: &str| -> Result<(), String> { Ok(()) };
        let (ed, ml) = (signer.ed_sig(CATALOG), signer.ml_sig(CATALOG));
        let other = Signer::new();
        let try_it = |name: &str, reg: String| -> String {
            let dir = folder(name);
            let said = catalog_with(&dir, &reg, false, &keys, &yes, None, NOW).unwrap_err();
            assert_eq!(kept(&dir), (false, false, false), "{}", name);
            let _ = std::fs::remove_dir_all(&dir);
            said
        };
        // One signature not there: said as the one it is.
        assert!(try_it("no-ed", serve(CATALOG, None, Some(ml.clone()))).contains("signature could not be read"));
        assert!(try_it("no-ml", serve(CATALOG, Some(ed.clone()), None)).contains("ML-DSA-65 signature could not be read"));
        assert!(try_it("none", serve(CATALOG, None, None)).contains("could not be read"));
        // Signed by another key, one scheme at a time; a signature that is not one; one of another catalog.
        assert!(try_it("other-ed", serve(CATALOG, Some(other.ed_sig(CATALOG)), Some(ml.clone()))).contains("(Ed25519, "));
        assert!(try_it("other-ml", serve(CATALOG, Some(ed.clone()), Some(other.ml_sig(CATALOG)))).contains("(ML-DSA-65, "));
        assert!(try_it("junk-ml", serve(CATALOG, Some(ed.clone()), Some(b"not a signature!".to_vec()))).contains(".mldsa.sig"));
        assert!(try_it("empty-ed", serve(CATALOG, Some(Vec::new()), Some(ml.clone()))).contains("(Ed25519, "));
        assert!(try_it("of-another", serve(CATALOG, Some(ed.clone()), Some(signer.ml_sig(b"another catalog")))).contains("(ML-DSA-65, "));
        // Changed by one byte after it was signed.
        let mut changed = CATALOG.to_vec();
        changed[10] ^= 1;
        assert!(try_it("changed", serve(&changed, Some(ed.clone()), Some(ml.clone()))).contains("changed after it was signed"));
        // Signed twice and not text; signed twice and the vault refuses it; no catalog at all.
        let raw = [0xff, 0xfe, 0x00];
        assert!(try_it("not-text", serve(&raw, Some(signer.ed_sig(&raw)), Some(signer.ml_sig(&raw)))).contains("invalid UTF-8"));
        let dir = folder("vault-no");
        let no = |_: &str| -> Result<(), String> { Err("the vault says no".into()) };
        assert_eq!(catalog_with(&dir, &serve(CATALOG, Some(ed.clone()), Some(ml.clone())), false, &keys, &no, None, NOW).unwrap_err(), "the vault says no");
        assert_eq!(kept(&dir), (false, false, false));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(try_it("nothing", registry(Vec::new())).contains("answered 404"));
        // An empty catalog, signed, and a vault that takes it: its issue time is read now
        // (FEEDBACK121.md, Q-1951; branch feedback123-130), so what has none is no catalog.
        // Before, it was taken as the bytes it is.
        let said = try_it("empty", serve(b"", Some(signer.ed_sig(b"")), Some(signer.ml_sig(b""))));
        assert!(said.contains("/vendors/index.json: not a vendor catalog ("), "{}", said);
    }

    /// A vendor catalog signed at `issued`, as the vault's signer writes one.
    fn issued_at(issued: u64) -> Vec<u8> {
        format!(r#"{{"format":1,"issued":{},"vendors":[],"signature":"x"}}"#, issued).into_bytes()
    }

    // FEEDBACK121.md, Q-1951 (branch feedback123-130): a catalog from before a vendor was
    // revoked is signed as well as today's, and replaced the newer one.
    #[test]
    fn q1951_a_vendor_catalog_older_than_one_read_before_is_refused() {
        let signer = Signer::new();
        let keys = signer.keys();
        let yes = |_: &str| -> Result<(), String> { Ok(()) };
        let dir = folder("q1951-older");
        let record = dir.join("cache").join("catalogs.txt");
        let files = Arc::new(Mutex::new(Vec::new()));
        let reg = registry_of(files.clone());
        let serve_now = |c: &[u8]| *files.lock().unwrap() = vec![("/vendors/index.json", c.to_vec()), ("/vendors/index.json.sig", signer.ed_sig(c)), ("/vendors/index.json.mldsa.sig", signer.ml_sig(c))];
        let (t, day) = (1_797_000_000u64, 86_400u64);
        let take = |force: bool| catalog_with(&dir, &reg, force, &keys, &yes, Some(&record), t + day);
        let recorded = || std::fs::read_to_string(&record).unwrap();
        let kept = || std::fs::read(catalog_cache_path(&dir)).unwrap();

        // The first one read is taken and kept, and its time is recorded for this registry.
        serve_now(&issued_at(t));
        assert_eq!(take(true).unwrap().into_bytes(), issued_at(t));
        assert_eq!(recorded(), format!("vendors {} {}\n", t, reg));
        // The same again, and a newer one: taken.
        assert!(take(false).is_ok());
        serve_now(&issued_at(t + 60));
        assert_eq!(take(true).unwrap().into_bytes(), issued_at(t + 60));
        assert_eq!(recorded(), format!("vendors {} {}\n", t + 60, reg));
        // An older one, by a second, by a month or from 1970, signed as well as today's:
        // refused whether or not a fetch is asked for, and the kept copy stays the newer.
        for older in [t + 59, t, t - 30 * day, 0] {
            serve_now(&issued_at(older));
            for force in [true, false] {
                let said = take(force).unwrap_err();
                assert!(said.starts_with(&format!("{}/vendors/index.json: this catalog was signed on ", reg)), "{}: {}", older, said);
                assert!(said.contains("was read from this registry before: an old copy is being served") && said.ends_with(&format!("; if the registry did go back, remove its line from {}", record.display())), "{}: {}", older, said);
            }
            assert_eq!(kept(), issued_at(t + 60), "{}", older);
        }
        assert_eq!(recorded(), format!("vendors {} {}\n", t + 60, reg));

        // The kept copy is held the same way: one older than the newest read (a repository
        // can bring last month's, with its signatures) is not taken when the registry is
        // out of reach; the newest is.
        files.lock().unwrap().clear();
        assert_eq!(take(false).unwrap().into_bytes(), issued_at(t + 60));
        let old = issued_at(t);
        std::fs::write(catalog_cache_path(&dir), &old).unwrap();
        std::fs::write(catalog_sig_path(&dir, ".sig"), signer.ed_sig(&old)).unwrap();
        std::fs::write(catalog_sig_path(&dir, ".mldsa.sig"), signer.ml_sig(&old)).unwrap();
        assert_eq!(cached_catalog(&dir, &reg, &keys, &yes, Some(&record)), None);
        assert!(take(false).unwrap_err().contains("answered 404"));
        // With nothing recorded (no cache folder, a registry on this machine) it is taken,
        // as before; and what another registry, or this one's plugin catalog, has recorded
        // is not this catalog's.
        assert_eq!(cached_catalog(&dir, &reg, &keys, &yes, None).map(String::into_bytes), Some(old.clone()));
        std::fs::write(&record, format!("plugins {} {}\nvendors {} https://elsewhere.example\n", t + 999, reg, t + 999)).unwrap();
        assert_eq!(cached_catalog(&dir, &reg, &keys, &yes, Some(&record)).map(String::into_bytes), Some(old.clone()));
        assert!(recorded().ends_with(&format!("vendors {} {}\n", t, reg)) && recorded().starts_with("plugins "), "{}", recorded());

        // Older than 30 days: taken, its age said (once a process).
        serve_now(&old);
        assert_eq!(catalog_with(&dir, &reg, true, &keys, &yes, Some(&record), t + 31 * day).unwrap().into_bytes(), old);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q1951_a_vendor_catalogs_age_is_said_and_what_is_no_catalog_is_refused() {
        let (url, reg) = ("https://r.example/vendors/index.json", "https://r.example");
        let (t, day) = (1_797_000_000u64, 86_400u64);
        let text = |c: Vec<u8>| String::from_utf8(c).unwrap();
        let fresh = |now: u64| catalog_fresh(&text(issued_at(t)), url, reg, None, now);
        // 30 days to the second says nothing; a second more is said, in a vendor
        // catalog's words; a clock behind the catalog says nothing.
        assert_eq!(fresh(t + 30 * day), Ok(Vec::new()));
        assert_eq!(fresh(t), Ok(Vec::new()));
        assert_eq!(fresh(t - day), Ok(Vec::new()));
        let said = fresh(t + 30 * day + 1).unwrap();
        assert_eq!(said.len(), 1);
        assert!(said[0].starts_with("warning: the vendor catalog at https://r.example was signed 30 days ago (2026-12-11 "), "{}", said[0]);
        assert!(said[0].ends_with(" UTC): a registry signs its catalog anew within 30 days, so this may be an old copy, in which a vendor revoked since is still active"), "{}", said[0]);
        // A `kind` is not asked for, and one that is there is this catalog's.
        let kind = |k: &str| catalog_fresh(&format!(r#"{{"format":1,"kind":{},"issued":{},"vendors":[],"signature":"x"}}"#, k, t), url, reg, None, t);
        assert_eq!(kind("\"vendors\""), Ok(Vec::new()));
        for other in ["\"plugins\"", "\"Vendors\"", "\"\"", "7", "[\"vendors\"]"] {
            assert!(kind(other).unwrap_err().contains("not as a catalog of vendors: it is another file the same keys signed"), "{}", other);
        }
        // What is not a catalog, or says no time, is not taken.
        for not in ["", "vendors", "[1", "\u{0}"] {
            assert!(catalog_fresh(not, url, reg, None, t).unwrap_err().starts_with("https://r.example/vendors/index.json: not a vendor catalog ("), "{:?}", not);
        }
        for (time, shown) in [("\"soon\"", "\"soon\""), ("-1", "-1"), ("1.5", "1.5"), ("[]", "[]")] {
            let said = catalog_fresh(&format!(r#"{{"format":1,"issued":{},"vendors":[]}}"#, time), url, reg, None, t).unwrap_err();
            assert_eq!(said, format!("{}: the catalog's issue time (`issued`) is {}, not a time in seconds", url, shown));
        }
        // A line is said once a process.
        assert!(first_time("q1951: a line of this test"));
        assert!(!first_time("q1951: a line of this test"));
        assert!(first_time("q1951: another line of this test"));
        assert!(!first_time("q1951: another line of this test"));
    }

    // Quillo's own keys are the ones asked: a catalog signed by any other pair is refused
    // before the vault sees it, and a public build's vault takes none.
    #[test]
    fn quillos_keys_are_the_ones_a_vendor_catalog_is_checked_by() {
        let signer = Signer::new();
        let dir = folder("quillos");
        let said = fetch_or_cached_catalog(&dir, &serve(CATALOG, Some(signer.ed_sig(CATALOG)), Some(signer.ml_sig(CATALOG))), false).unwrap_err();
        assert!(said.contains("not signed with Quillo's key (Ed25519, "), "{}", said);
        assert_eq!(kept(&dir), (false, false, false));
        let _ = std::fs::remove_dir_all(&dir);
        if !quillo_vault::is_official() {
            assert!(vault_takes(std::str::from_utf8(CATALOG).unwrap()).is_err());
        }
    }

    // ---- Q-1954 (branch feedback123-130): where license keys are sent is https -----------------

    fn vendors(entries: &str) -> String {
        format!(r#"{{"format":1,"issued":1796000000,"vendors":[{}],"signature":"x"}}"#, entries)
    }

    fn vendor(name: &str, rest: &str) -> String {
        format!(r#"{{"name":"{}","title":"T","website":"http://plain.example","public_key":"k","status":"active"{}}}"#, name, rest)
    }

    const WEB: &str = "https://quillolang.org";

    #[test]
    fn q1954_a_vendor_whose_endpoint_or_catalog_is_not_https_is_no_catalog() {
        let check = |entries: &str, registry: &str| endpoints_are_https(&vendors(entries), "URL", registry);
        // As a catalog is written: https, with or without a catalog of its own, any number of vendors.
        for good in [
            String::new(),
            vendor("acme", r#","endpoint":"https://license.acme.example/v1""#),
            vendor("acme", r#","endpoint":"https://license.acme.example","catalog":"https://acme.example/catalog.json""#),
            vendor("acme", r#","endpoint":"https://license.acme.example","catalog":null"#),
            vendor("acme", r#","endpoint":"HTTPS://License.Acme.Example:8443/a?b=c""#),
            vendor("acme", r#","endpoint":"https://münchen.example/""#),
            vendor("acme", r#","endpoint":"https://[2001:db8::1]/""#),
            format!("{},{}", vendor("a", r#","endpoint":"https://a.example""#), vendor("b", r#","endpoint":"https://b.example""#)),
            // `website` is a page to read, not where a key goes: not held to it.
            vendor("acme", r#","endpoint":"https://x.example","website":"http://also-plain.example""#).replacen(r#""website":"http://plain.example","#, "", 1),
        ] {
            assert_eq!(check(&good, WEB), Ok(()), "{}", good);
        }
        // Not https, or with credentials, or no address at all: in `endpoint` and in `catalog`.
        for (bad, shown) in [
            ("http://license.acme.example/v1", "http://license.acme.example"),
            ("HTTP://license.acme.example", "http://license.acme.example"),
            ("https://user@license.acme.example", "https://license.acme.example"),
            ("https://user:hunter2@license.acme.example", "https://license.acme.example"),
            ("https://:hunter2@license.acme.example", "https://license.acme.example"),
            ("ftp://license.acme.example", "ftp://license.acme.example"),
            ("file:///etc/passwd", "file://"),
            ("//license.acme.example", "not an address"),
            ("license.acme.example", "not an address"),
            ("https://", "not an address"),
            ("", "not an address"),
            (" ", "not an address"),
            ("http://127.0.0.1:9000", "http://127.0.0.1"),
            ("http://localhost:9000", "http://localhost"),
        ] {
            for field in ["endpoint", "catalog"] {
                let rest = if field == "endpoint" { format!(r#","endpoint":"{}""#, bad) } else { format!(r#","endpoint":"https://ok.example","catalog":"{}""#, bad) };
                let said = check(&vendor("acme", &rest), WEB).unwrap_err();
                assert_eq!(said, format!("URL: vendor \"acme\"'s `{}` ({}) is not https without credentials, and license keys are sent there: the catalog is not taken", field, shown), "{:?}", bad);
                assert!(!said.contains("hunter2"), "{}", said);
            }
        }
        // The second vendor's: one such entry and the catalog is not taken.
        let two = format!("{},{}", vendor("good", r#","endpoint":"https://a.example""#), vendor("café", r#","endpoint":"http://b.example""#));
        assert!(check(&two, WEB).unwrap_err().contains("vendor \"café\"'s `endpoint` (http://b.example)"));
        // What is no text is no address.
        for (not, shown) in [("7", "7"), ("true", "true"), ("[\"https://a.example\"]", "[\"https://a.example\"]"), ("{}", "{}")] {
            let said = check(&vendor("acme", &format!(r#","endpoint":{}"#, not)), WEB).unwrap_err();
            assert_eq!(said, format!("URL: vendor \"acme\"'s `endpoint` is {}, not an address: the catalog is not taken", shown));
        }
        assert!(endpoints_are_https("{", "URL", WEB).unwrap_err().starts_with("URL: not a vendor catalog ("));
        // No list of vendors: nothing to hold (the vault's own reading refuses such a file).
        assert_eq!(endpoints_are_https(r#"{"vendors":7}"#, "URL", WEB), Ok(()));
        assert_eq!(endpoints_are_https("{}", "URL", WEB), Ok(()));
    }

    #[test]
    fn q1954_a_registry_on_this_machine_may_name_vendors_on_this_machine() {
        let check = |endpoint: &str, registry: &str| endpoints_are_https(&vendors(&vendor("acme", &format!(r#","endpoint":"{}""#, endpoint))), "URL", registry);
        for here in ["http://127.0.0.1:9000", "http://localhost:9000/v1", "http://[::1]:9000"] {
            for registry in ["http://127.0.0.1:18000", "http://localhost:18000", "http://[::1]:18000"] {
                assert_eq!(check(here, registry), Ok(()), "{} from {}", here, registry);
            }
            // Not from a registry on the network, whatever its scheme, nor from none.
            for registry in [WEB, "http://registry.example", "https://127.0.0.1", "https://localhost", ""] {
                assert!(check(here, registry).is_err(), "{} from {}", here, registry);
            }
        }
        // A registry here does not make a vendor elsewhere fine over plain http, nor credentials.
        for elsewhere in ["http://license.acme.example", "http://127.0.0.1.example", "http://10.0.0.1", "http://0.0.0.0", "http://user:pw@127.0.0.1:9000", "http://user@localhost"] {
            assert!(check(elsewhere, "http://127.0.0.1:18000").is_err(), "{}", elsewhere);
        }
        // https stays fine from a registry here.
        assert_eq!(check("https://license.acme.example", "http://127.0.0.1:18000"), Ok(()));
    }

    #[test]
    fn q1954_such_a_catalog_is_not_taken_fetched_or_kept_and_leaves_the_kept_one() {
        let signer = Signer::new();
        let keys = signer.keys();
        let yes = |_: &str| -> Result<(), String> { Ok(()) };
        let dir = folder("q1954");
        let record = dir.join("cache").join("catalogs.txt");
        let files = Arc::new(Mutex::new(Vec::new()));
        let reg = registry_of(files.clone());
        let serve_now = |c: &[u8]| *files.lock().unwrap() = vec![("/vendors/index.json", c.to_vec()), ("/vendors/index.json.sig", signer.ed_sig(c)), ("/vendors/index.json.mldsa.sig", signer.ml_sig(c))];
        let at = |issued: u64, endpoint: &str| format!(r#"{{"format":1,"issued":{},"vendors":[{}],"signature":"x"}}"#, issued, vendor("acme", &format!(r#","endpoint":"{}""#, endpoint))).into_bytes();
        let t = 1_797_000_000u64;
        // A good one is taken and kept.
        let good = at(t, "https://license.acme.example");
        serve_now(&good);
        assert_eq!(catalog_with(&dir, &reg, true, &keys, &yes, Some(&record), t + 60).unwrap().as_bytes(), &good[..]);
        // A newer one, signed, that sends keys over plain http: refused, the kept one stays,
        // and its issue time is not the newest read (the good one of the same time as the kept
        // one is still taken after it).
        let bad = at(t + 3600, "http://license.acme.example");
        serve_now(&bad);
        let said = catalog_with(&dir, &reg, true, &keys, &yes, Some(&record), t + 7200).unwrap_err();
        assert!(said.ends_with("/vendors/index.json: vendor \"acme\"'s `endpoint` (http://license.acme.example) is not https without credentials, and license keys are sent there: the catalog is not taken"), "{}", said);
        assert_eq!(std::fs::read(catalog_cache_path(&dir)).unwrap(), good);
        // Not forced: the same refusal, not the kept one in its place (the registry answered).
        assert_eq!(catalog_with(&dir, &reg, false, &keys, &yes, Some(&record), t + 7200).unwrap_err(), said);
        serve_now(&good);
        assert_eq!(catalog_with(&dir, &reg, true, &keys, &yes, Some(&record), t + 7200).unwrap().as_bytes(), &good[..]);
        // One kept with its signatures (a repository brings the folder) is not taken either.
        std::fs::write(catalog_cache_path(&dir), &bad).unwrap();
        std::fs::write(catalog_sig_path(&dir, ".sig"), signer.ed_sig(&bad)).unwrap();
        std::fs::write(catalog_sig_path(&dir, ".mldsa.sig"), signer.ml_sig(&bad)).unwrap();
        assert_eq!(cached_catalog(&dir, WEB, &keys, &yes, None), None);
        assert!(catalog_with(&dir, &gone(), false, &keys, &yes, None, t + 7200).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Q-1955 (branch feedback123-130): a lease is kept once it is checked, not before -------

    #[test]
    fn q1955_a_lease_is_kept_when_it_has_opened_the_package_and_not_before() {
        let dir = folder("q1955");
        let file = dir.join(".quillo").join("leases").join("acme--charts.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let kept = || std::fs::read_to_string(&file).ok();
        let bad = || -> Result<u8, VaultError> { Err(VaultError::Tampered("acme/charts: failed vendor signature check".into())) };
        // No lease kept yet, and the vendor's answer does not hold: nothing is written.
        assert_eq!(keep_checked(&file, "{\"not\":\"a lease\"}", true, bad()).unwrap_err(), "acme/charts: failed vendor signature check");
        assert_eq!(kept(), None);
        // A fresh one that opened the package is kept, as the bytes the vendor sent.
        assert_eq!(keep_checked(&file, "{\"lease\": \"é 1\"}\n", true, Ok::<u8, VaultError>(7)), Ok(7));
        assert_eq!(kept().as_deref(), Some("{\"lease\": \"é 1\"}\n"));
        // The finding: an answer that does not hold leaves the good one where it is, whatever
        // way it does not hold.
        for wrong in [
            VaultError::Tampered("t".into()),
            VaultError::Message("m".into()),
            VaultError::StubBuild("s".into()),
            VaultError::NewerQuilloNeeded("n".into()),
        ] {
            let said = wrong.to_string();
            assert_eq!(keep_checked::<u8>(&file, "garbage from a proxy", true, Err(wrong)).unwrap_err(), said);
            assert_eq!(kept().as_deref(), Some("{\"lease\": \"é 1\"}\n"), "{}", said);
        }
        // The kept one opened the package (the vendor out of reach): not written again.
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(keep_checked(&file, "something else", false, Ok::<u8, VaultError>(1)), Ok(1));
        assert_eq!(kept().as_deref(), Some("{\"lease\": \"é 1\"}\n"));
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), before);
        // A newer fresh one replaces it; an empty answer that somehow opened it is kept as it is.
        assert_eq!(keep_checked(&file, "{\"lease\":2}", true, Ok::<u8, VaultError>(2)), Ok(2));
        assert_eq!(kept().as_deref(), Some("{\"lease\":2}"));
        // Refused or expired, fresh or kept: the kept lease goes, as before.
        for (fresh, gone) in [(true, VaultError::LicenseRefused("refused".into())), (false, VaultError::LicenseExpired("expired".into())), (true, VaultError::LicenseExpired("expired".into())), (false, VaultError::LicenseRefused("refused".into()))] {
            std::fs::write(&file, "{\"lease\":2}").unwrap();
            let said = gone.to_string();
            assert_eq!(keep_checked::<u8>(&file, "{\"lease\":3}", fresh, Err(gone)).unwrap_err(), said);
            assert_eq!(kept(), None, "{} {}", fresh, said);
        }
        // With none kept, a refusal is still the refusal.
        assert_eq!(keep_checked::<u8>(&file, "x", true, Err(VaultError::LicenseRefused("refused".into()))).unwrap_err(), "refused");
        // A link in the lease's place is not written through (`write_atomic`).
        #[cfg(unix)]
        {
            let target = dir.join("elsewhere.txt");
            std::fs::write(&target, "mine").unwrap();
            std::os::unix::fs::symlink(&target, &file).unwrap();
            assert_eq!(keep_checked(&file, "{\"lease\":4}", true, Ok::<u8, VaultError>(4)), Ok(4));
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "mine");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Q-1957, Q-1956 (branch feedback123-130): what this build holds of the vault's ---------

    #[test]
    fn q1957_the_build_secret_is_masked_and_does_not_print_itself() {
        let s = build_secret();
        // Its Debug says its version and no byte of a share.
        assert_eq!(format!("{:?}", s), format!("BuildSecret {{ version: {}, .. }}", s.version));
        assert_eq!(format!("{:#?}", s), format!("BuildSecret {{ version: {}, .. }}", s.version));
        // The mask is drawn, not left at zero (a build with all 32 bytes zero by chance is
        // one in 2^256).
        assert_ne!(s.share_a, [0u8; 32]);
        // A build with no secret holds zeros under the mask: the two shares are the mask.
        #[cfg(not(feature = "vault"))]
        assert_eq!((s.version, s.share_a), (0, s.share_b));
        // The stand-in for the vault takes any 32 bytes; the vault fails without random ones.
        if !quillo_vault::is_official() {
            assert!(BuildSecret::from_raw(1, &[7u8; 32]).is_ok());
        }
    }

    #[test]
    fn q1956_an_empty_range_covers_no_version_in_any_build() {
        for empty in ["", " ", "\t\n"] {
            assert!(!quillo_vault::version_matches("1.2.0", empty), "{:?}", empty);
        }
        assert!(quillo_vault::version_matches("1.2.0", "*"));
        assert!(quillo_vault::version_matches("1.2.0", " * "));
        assert!(!quillo_vault::version_matches("1.2.0", "1.3.0"));
        // The vault's own reading (an official build): semver's caret, as its tests hold.
        if quillo_vault::is_official() {
            assert!(quillo_vault::version_matches("1", "^1.0"));
            assert!(!quillo_vault::version_matches("0.9.0", "^0.1"));
            assert!(!quillo_vault::version_matches("1.2-3", "=1.2.3"));
        } else {
            assert!(quillo_vault::version_matches("1.2.0", "1.2.0"));
        }
    }

    /// The machine id is the same each time it is asked, whatever the environment says now.
    #[test]
    fn q1952_the_machine_id_is_one_for_the_process() {
        let id = quillo_vault::machine_id();
        assert!(!id.is_empty());
        assert_eq!(quillo_vault::machine_id(), id);
    }
}

#[cfg(test)]
mod schema_tests {
    use super::*;
    use crate::ast::{effect_bit, effects_unpacked};

    /// What a packed component's header says it may do is what its `with` says: the database by any of
    /// the program's names is the db effect, as the one who takes it has databases of their own; none
    /// said is none said (FEEDBACK43.md, Q-496; branch release-097).
    #[test]
    fn a_packed_components_effects_are_its_withs() {
        let src = "fn a() with http, db.stats = 1\nfn b() with db = 1\nfn c() = 1\nfn d() with db.main, db.stats, time = 1\nfn _own() with env = 1\nlet x = 1\n";
        let got: Vec<(String, Option<crate::ast::Effects>)> = build_component_schemas(src).unwrap().into_iter().map(|c| (c.name, c.effects.map(effects_unpacked))).collect();
        let (db, http, time) = (effect_bit("db"), effect_bit("http"), effect_bit("time"));
        assert_eq!(got, [("a".to_string(), Some(db | http)), ("b".to_string(), Some(db)), ("c".to_string(), None), ("d".to_string(), Some(db | time))]);
    }
}
