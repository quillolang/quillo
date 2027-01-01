//! `quillo install <plugin>...`: Rust plugins (`.qwer` files) from quillolang.org's
//! catalog, into a program's folder.
//!
//! The catalog is `<registry>/plugins/index.json` (the registry is
//! https://quillolang.org, or `--registry` / `QUILLO_REGISTRY`): each plugin's name,
//! version, the SHA-256 of its file, and where its files are. A plugin is downloaded,
//! its hash and the version in its header checked against the catalog, and written
//! beside the program (`--dir` for another folder) as `<name>.qwer`. A file already
//! there is left alone when it is the same, replaced when the catalog's is newer, and
//! kept when it is newer or was changed by hand (unless `--force`).
//!
//!   quillo install csv qr jwt          several at once
//!   quillo install csv --example       and its example program, csv.qwe
//!   quillo install --update            every installed plugin the catalog has newer
//!   quillo install --list [word]       what the catalog has
//!
//! The catalog is signed (Ed25519): quillolang.org's with the key below, whose private half
//! is kept on the machine the website is built on, never in a repository; another registry's
//! with the key given as `--registry-key` or `QUILLO_REGISTRY_KEY`, or taken unchecked with
//! `--unsigned`, or as it is when it is on this machine (a loopback `http://` registry, as
//! tests and local mirrors have). Before, the catalog's hashes were all there was, and the
//! catalog itself rested on the registry's TLS alone: a server that served it, broken into, or
//! a certificate wrongly issued, could hand out any plugin with a hash to match (FEEDBACK104.md,
//! Q-1567; branch catalog-signing).

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const REGISTRY: &str = "https://quillolang.org";
// `REGISTRY`'s catalog is signed twice, by the keys in `crate::signed` (Ed25519 and ML-DSA-65),
// and both must verify: `plugins/index.json.sig` and `plugins/index.json.mldsa.sig`, made by
// the website's `tools/sign-catalog.mjs` (FEEDBACK117.md, Q-1873; branch feedback117).
/// No plugin, example or catalog is bigger than this.
const MAX_DOWNLOAD: u64 = 8 << 20;

pub const USAGE: &str = "\
usage:
  quillo install <name>[@version]...   download plugins into this folder
  quillo install --update              update the plugins installed here
  quillo install --list [word]         the plugins there are

options:
  --example         also download each plugin's example program (<name>.qwe)
  --dir DIR         install into DIR instead of this folder
  --force           replace a file that was changed by hand, or is newer
  --registry URL    another catalog (default $QUILLO_REGISTRY, then https://quillolang.org)
  --registry-key K  the key that catalog is signed with (Ed25519, base64url; or that and an
                    ML-DSA-65 key after a comma; or $QUILLO_REGISTRY_KEY)
  --unsigned        take that catalog without checking its signature";

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    title: String,
    version: String,
    summary: String,
    group: String,
    sha256: String,
    file: String,
    example: String,
    files: Vec<String>,
}

#[derive(Debug, Default)]
struct Options {
    names: Vec<String>,
    example: bool,
    force: bool,
    update: bool,
    list: bool,
    dir: Option<PathBuf>,
    registry: Option<String>,
    registry_key: Option<String>,
    unsigned: bool,
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a, None),
        };
        let mut value = |what: &str| -> Result<String, String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            i += 1;
            let v = args.get(i).cloned().ok_or(format!("{} takes {}", flag, what))?;
            // `--dir --force demo`: an option is no folder, and would be made one, the option lost
            // (`--dir=--force` names one on purpose), as `run` refuses it since Q-381
            // (FEEDBACK55.md, Q-846; branch feedback55).
            // A key is a key whatever it begins with: one in 4,096 begins with `--` in base64url, and
            // none is an option's name (FEEDBACK146.md, Q-2316; branch slow-streams).
            let is_key = flag == "--registry-key" && crate::signed::Keys::given(&v).is_ok();
            if !is_key && (v.starts_with("--") || matches!(v.as_str(), "-f" | "-u" | "-l" | "-h")) {
                return Err(format!("`{}` needs {}, and `{}` is an option", flag, what, v));
            }
            Ok(v)
        };
        match flag {
            "--example" | "--examples" => o.example = true,
            "--force" | "-f" => o.force = true,
            "--update" | "-u" => o.update = true,
            "--list" | "-l" => o.list = true,
            "--dir" => o.dir = Some(PathBuf::from(value("a folder")?)),
            "--registry" => o.registry = Some(value("a URL")?),
            "--registry-key" => o.registry_key = Some(value("a key")?),
            "--unsigned" => o.unsigned = true,
            "--help" | "-h" => return Err(String::new()),
            f if f.starts_with('-') => return Err(format!("unknown option `{}`", f)),
            name => o.names.push(name.to_string()),
        }
        i += 1;
    }
    Ok(o)
}

/// `csv` or `csv@1.2.0`.
fn split_name(arg: &str) -> Result<(String, Option<String>), String> {
    let (name, version) = match arg.split_once('@') {
        Some((n, v)) => (n, Some(v.trim_start_matches('v').to_string())),
        None => (arg, None),
    };
    let name = name.trim_end_matches(".qwer").to_ascii_lowercase().replace('-', "_");
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return Err(format!("`{}` is not a plugin name (letters, digits and _)", arg));
    }
    Ok((name, version))
}

/// The `//! version: X.Y.Z` line of a plugin's header.
pub(crate) fn header_version(text: &str) -> Option<String> {
    text.lines()
        .take_while(|l| l.trim_start().starts_with("//!"))
        .find_map(|l| l.trim_start().trim_start_matches("//!").trim().strip_prefix("version:").map(|v| v.trim().to_string()))
}

/// Versions compared as numbers, part by part: 1.10.0 after 1.9.0.
fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| v.split(|c| c == '.' || c == '-').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a).cmp(&parts(b))
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{:02x}", b)).collect()
}

fn agent() -> ureq::Agent {
    crate::tls::agent()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .user_agent(concat!("quillo/", env!("CARGO_PKG_VERSION"), " (install)"))
        .build()
}

fn download(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("{} answered {}", url, code),
        e => format!("{}: {}", url, e),
    })?;
    let mut bytes = Vec::new();
    resp.into_reader().take(MAX_DOWNLOAD + 1).read_to_end(&mut bytes).map_err(|e| format!("{}: {}", url, e))?;
    if bytes.len() as u64 > MAX_DOWNLOAD {
        return Err(format!("{} is larger than {} MB", url, MAX_DOWNLOAD >> 20));
    }
    Ok(bytes)
}

/// The keys `registry`'s catalog must be signed with, or None where it is taken as it comes:
/// those given (`--registry-key`, `QUILLO_REGISTRY_KEY`); quillolang.org's own for it, both
/// schemes; none with `--unsigned`, said, or for a registry on this machine; else it is
/// refused before anything is fetched.
fn catalog_key(registry: &str, given: Option<&str>, unsigned: bool) -> Result<Option<crate::signed::Keys>, String> {
    if let Some(k) = given {
        return crate::signed::Keys::given(k).map(Some).map_err(|e| format!("--registry-key: {}", e));
    }
    if registry == REGISTRY {
        return Ok(Some(crate::signed::Keys::quillos()));
    }
    if unsigned {
        eprintln!("quillo install: the catalog at {} is taken unchecked (--unsigned)", registry);
        return Ok(None);
    }
    if is_loopback_http(registry) {
        return Ok(None);
    }
    Err(format!(
        "the catalog at {} cannot be checked: pass the key it is signed with (--registry-key KEY, or QUILLO_REGISTRY_KEY), or --unsigned to take it as it comes",
        registry
    ))
}

/// Whether a catalog signed with `keys` and read from `registry` is Quillo's own, which says
/// what it is and when it was signed: quillolang.org's, and a mirror's of it.
fn quillos_own(registry: &str, keys: &crate::signed::Keys) -> bool {
    registry == REGISTRY || keys.has_quillos()
}

/// `record`: where the newest issue time read from each registry is kept (`None`: nowhere).
fn catalog(agent: &ureq::Agent, registry: &str, keys: Option<&crate::signed::Keys>, record: Option<&Path>) -> Result<Vec<Entry>, String> {
    let url = format!("{}/plugins/index.json", registry);
    let bytes = download(agent, &url)?;
    if let Some(keys) = keys {
        let sig = download(agent, &format!("{}.sig", url)).map_err(|e| format!("{}: the catalog's signature could not be read ({})", url, e))?;
        // The second signature, where the registry has a second key: both must hold
        // (FEEDBACK117.md, Q-1873; branch feedback117).
        let second = match keys.mldsa65.is_empty() {
            true => None,
            false => Some(download(agent, &format!("{}.mldsa.sig", url)).map_err(|e| format!("{}: the catalog's ML-DSA-65 signature ({}.mldsa.sig) could not be read ({}); nothing was installed", url, url, e))?),
        };
        if let Err(which) = keys.check(&bytes, Some(&sig), second.as_deref()) {
            let (scheme, ending) = which.said();
            return Err(format!("{}: the catalog is not signed with the registry's key ({}, {}{}): it was changed after it was signed, or is not the registry's; nothing was installed", url, scheme, url, ending));
        }
    }
    let j: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| format!("{}: not a catalog ({})", url, e))?;
    if j["format"].as_u64() != Some(1) {
        return Err(format!("{}: a catalog in a format this quillo does not read; a newer quillo may", url));
    }
    // A signed catalog says what it is and when it was signed: an old copy of it, as well signed
    // as today's and from before a plugin's fix, is not taken for today's (FEEDBACK125.md,
    // Q-2032; branch feedback123-130). One taken unchecked says nothing that can be held to.
    if let Some(keys) = keys {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        match crate::signed::catalog_fresh(&j, "plugins", &url, registry, quillos_own(registry, keys), record, now) {
            Ok(said) => said.iter().for_each(|line| eprintln!("quillo install: {}", line)),
            Err(e) => return Err(format!("{}; nothing was installed", e)),
        }
    }
    let text = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    Ok(j["plugins"]
        .as_array()
        .map(|ps| {
            ps.iter()
                .map(|p| Entry {
                    name: text(p, "name"),
                    title: text(p, "title"),
                    version: text(p, "version"),
                    summary: text(p, "summary"),
                    group: text(p, "group"),
                    sha256: text(p, "sha256"),
                    file: text(p, "file"),
                    example: text(p, "example"),
                    files: p["files"].as_array().map(|f| f.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                })
                .filter(|e| !e.name.is_empty() && !e.file.is_empty())
                .collect()
        })
        .unwrap_or_default())
}

pub(crate) fn is_loopback_http(u: &str) -> bool {
    url::Url::parse(u).ok().is_some_and(|p| {
        p.scheme() == "http"
            && match p.host() {
                Some(url::Host::Domain(h)) => h.eq_ignore_ascii_case("localhost"),
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            }
    })
}

/// A URL in the catalog: HTTPS absolute, or a path on the registry. Non-HTTPS sub-URLs
/// (including `http://` downgrades) are refused outside loopback test registries (FEEDBACK104, Q-1567).
fn absolute(registry: &str, u: &str) -> Result<String, String> {
    if u.starts_with("https://") || (is_loopback_http(registry) && is_loopback_http(u)) {
        Ok(u.to_string())
    } else if u.contains("://") {
        Err(format!("refusing non-HTTPS URL `{}` in catalog", u))
    } else {
        Ok(format!("{}/{}", registry, u.trim_start_matches('/')))
    }
}

/// Written whole or not at all: to a temporary file beside it, then renamed into place, which
/// replaces what is there at once. The temporary file was `<name>.qwer.part`, written with
/// `fs::write`, which follows a link: a cloned repository that shipped `csv.qwer.part ->
/// ~/.zshrc` had the developer's file written over, and `csv.qwer` became a link to it. It is
/// now made new under a name of its own (`create_new`, which a link there refuses, dangling or
/// not), removed on every failure, and a target that is itself a link is refused
/// (FEEDBACK71.md, Q-981; branch security).
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    not_a_link(path)?;
    let name = path.file_name().map_or_else(|| "plugin".into(), |n| n.to_string_lossy().into_owned());
    let mut tries = 0;
    let (tmp, mut out) = loop {
        let tmp = path.with_file_name(format!("{}.{}-{:08x}.part", name, std::process::id(), fastrand::u32(..)));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(out) => break (tmp, out),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 16 => tries += 1,
            Err(e) => return Err(format!("{}: {}", tmp.display(), e)),
        }
    };
    // A test's way to fail the write part way, in a debug build or the coverage run's (cargo
    // llvm-cov passes `--cfg coverage`, and scripts/coverage.sh builds for release) only: `ulimit
    // -f` also stops the coverage run's own file being written.
    let fail = cfg!(any(debug_assertions, coverage)) && std::env::var_os("QUILLO_TEST_FAIL_WRITE").is_some();
    let written = if fail { out.write_all(&bytes[..bytes.len() / 2]).and(Err(std::io::Error::other("QUILLO_TEST_FAIL_WRITE"))) } else { out.write_all(bytes) };
    drop(out);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {}", tmp.display(), e));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {}", path.display(), e)
    })
}

/// A plugin's or an example's file that is a symbolic link is neither read nor written: in a
/// cloned repository it may point anywhere, `/dev/zero` among them (FEEDBACK71.md, Q-981; branch
/// security).
fn not_a_link(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(format!("{} is a symbolic link: nothing written; remove it to install here", path.display())),
        _ => Ok(()),
    }
}

/// The names nearest a misspelt one: those sharing its start, else containing it.
fn suggest(name: &str, all: &[Entry]) -> String {
    let start: String = name.chars().take(3).collect();
    let mut near: Vec<&str> = all.iter().filter(|e| e.name.starts_with(&start) || e.name.contains(name) || name.contains(&e.name)).map(|e| e.name.as_str()).take(5).collect();
    near.sort();
    if near.is_empty() {
        " (`quillo install --list` shows them all)".into()
    } else {
        format!(" (did you mean {}?)", near.iter().map(|n| format!("`{}`", n)).collect::<Vec<_>>().join(", "))
    }
}

/// What happened to one plugin.
enum Done {
    Installed,
    Updated(String),
    UpToDate,
    Kept(String),
}

fn install_one(agent: &ureq::Agent, registry: &str, e: &Entry, o: &Options, dir: &Path) -> Result<Done, String> {
    let path = dir.join(format!("{}.qwer", e.name));
    // Asked before it is read: a link to `/dev/zero` was read without end (FEEDBACK71.md, Q-981;
    // branch security).
    not_a_link(&path)?;
    let had = crate::error::read_file(&path).ok();
    if let Some(old) = &had {
        if hex_sha256(old) == e.sha256 {
            return Ok(Done::UpToDate);
        }
        let mine = header_version(&String::from_utf8_lossy(old)).unwrap_or_else(|| "0".into());
        if !o.force {
            match version_cmp(&mine, &e.version) {
                std::cmp::Ordering::Less => {}
                // Only an `//! effects:` line added, as a policy asks: the catalog's file still,
                // not one changed by hand; one the catalog now has replaces it (FEEDBACK83.md,
                // Q-1306; branch feedback82-85).
                std::cmp::Ordering::Equal if hex_sha256(&without_effects(old)) == e.sha256 => return Ok(Done::UpToDate),
                std::cmp::Ordering::Equal if old_differs_only_in_effects(agent, registry, e, old) => {}
                std::cmp::Ordering::Equal => return Ok(Done::Kept(format!("{} {} here differs from the catalog's: changed by hand? --force replaces it", e.name, mine))),
                std::cmp::Ordering::Greater => return Ok(Done::Kept(format!("{} {} here is newer than the catalog's {}; --force replaces it", e.name, mine, e.version))),
            }
        }
    }
    let file_url = absolute(registry, &e.file)?;
    let bytes = download(agent, &file_url)?;
    let got = hex_sha256(&bytes);
    if got != e.sha256 {
        return Err(format!("{}: the download's SHA-256 is {}, the catalog says {}; nothing written", e.name, got, e.sha256));
    }
    match header_version(&String::from_utf8_lossy(&bytes)) {
        Some(v) if v == e.version => {}
        v => return Err(format!("{}: the file says version {}, the catalog {}; nothing written", e.name, v.unwrap_or_else(|| "none".into()), e.version)),
    }
    std::fs::create_dir_all(dir).map_err(|err| format!("{}: {}", dir.display(), err))?;
    write_atomic(&path, &bytes)?;
    Ok(match had {
        Some(old) => Done::Updated(header_version(&String::from_utf8_lossy(&old)).unwrap_or_else(|| "?".into())),
        None => Done::Installed,
    })
}

/// A plugin's text without the `//! effects:` lines of its header, the `//!` lines at its top:
/// one anywhere else is code, or a comment, the catalog's own (found in review 2).
fn without_effects(bytes: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(bytes);
    let header: std::collections::HashSet<usize> = crate::native::header_lines(&text, true).into_iter().filter(|(_, l)| l.trim_start().starts_with("effects:")).map(|(n, _)| n).collect();
    let mut out = String::with_capacity(text.len());
    for (n, l) in text.split_inclusive('\n').enumerate() {
        if !header.contains(&n) {
            out.push_str(l);
        }
    }
    out.into_bytes()
}

/// Whether the copy here is the catalog's but for its `//! effects:` line, the catalog's having
/// one of its own now.
fn old_differs_only_in_effects(agent: &ureq::Agent, registry: &str, e: &Entry, old: &[u8]) -> bool {
    let Ok(url) = absolute(registry, &e.file) else { return false };
    match download(agent, &url) {
        Ok(new) => hex_sha256(&new) == e.sha256 && without_effects(&new) == without_effects(old),
        Err(_) => false,
    }
}

/// The plugin at `path` as `quillo install` checked it, kept in the `quillo.confirmed` of this
/// folder when the project has one: its SHA-256 and its effects line, so that a file changed
/// afterwards does not load (FEEDBACK83.md, Q-1307; branch feedback82-85). None is made here:
/// writing one holds the whole program to it.
/// The program's is the one in the folder installed into, or else in this folder, the one the
/// program is run from; the plugin is named from where that file is, an absolute `--dir` too
/// (found in review).
fn keep_confirmed(path: &Path, dir: &Path) -> Result<Option<PathBuf>, String> {
    let file = [dir.join(crate::confirm::FILE), PathBuf::from(crate::confirm::FILE)].into_iter().find(|f| f.exists()).unwrap_or_else(|| PathBuf::from(crate::confirm::FILE));
    let Some(mut conf) = crate::confirm::read(&file)? else { return Ok(None) };
    let bytes = crate::error::read_file(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let parsed = crate::native::parse(&String::from_utf8_lossy(&bytes));
    let name = crate::confirm::name_from(&crate::confirm::dir_of(&file.with_file_name("main.qwe")), path);
    let b = conf.entry(name).or_default();
    b.rust = true;
    b.sha256 = Some(hex_sha256(&bytes));
    b.effects = parsed.effects.map(|m| if m == 0 { "none".into() } else { crate::ast::effect_names(m).join(", ") });
    crate::confirm::write(&file, &conf)?;
    Ok(Some(file))
}

/// With --example: the plugin's example program and the files it reads, beside it. One
/// already there is kept, --force or not: --force replaces the plugin's file, never the
/// program's. An extra is a path on the registry, of a plain file name: with an address of
/// its own, or a name with `\`, a catalog that was changed wrote over `main.qwe`, or outside
/// the folder (FEEDBACK51.md, Q-673; branch feedback51-fixes).
fn install_extras(agent: &ureq::Agent, registry: &str, e: &Entry, _o: &Options, dir: &Path) -> Result<(), String> {
    let mut extra = vec![e.example.clone()];
    extra.extend(e.files.iter().cloned());
    for u in extra.iter().filter(|u| !u.is_empty()) {
        let file = u.rsplit('/').next().unwrap_or("");
        if u.contains("://") || file.is_empty() || file.starts_with('.') || file.contains(['\\', ':']) {
            println!("  {}: not a file on the registry: left out", u);
            continue;
        }
        let target = dir.join(file);
        if target.exists() {
            println!("  {} is already here: kept", target.display());
            continue;
        }
        let url = absolute(registry, u)?;
        write_atomic(&target, &download(agent, &url)?)?;
        println!("  and {}", target.display());
    }
    Ok(())
}

/// `quillo install ...`; the exit status.
pub fn main(args: &[String]) -> i32 {
    let o = match parse_args(args) {
        Ok(o) => o,
        // Asked for, the usage is the answer, on stdout as every command's is (FEEDBACK55.md,
        // Q-851; branch feedback55).
        Err(e) if e.is_empty() => {
            println!("{}", USAGE);
            return 0;
        }
        Err(e) => {
            eprintln!("quillo install: {}", e);
            eprintln!("{}", USAGE);
            return 2;
        }
    };
    let registry = o.registry.clone().or_else(|| std::env::var("QUILLO_REGISTRY").ok().filter(|r| !r.is_empty())).unwrap_or_else(|| REGISTRY.into());
    let registry = registry.trim_end_matches('/').to_string();
    let dir = o.dir.clone().unwrap_or_else(|| PathBuf::from("."));
    if !o.list && !o.update && o.names.is_empty() {
        eprintln!("quillo install: which plugins? `quillo install csv qr`, or `quillo install --list`");
        eprintln!("{}", USAGE);
        return 2;
    }
    let given = o.registry_key.clone().or_else(|| std::env::var("QUILLO_REGISTRY_KEY").ok().filter(|k| !k.is_empty()));
    let key = match catalog_key(&registry, given.as_deref(), o.unsigned) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("quillo install: {}", e);
            return 1;
        }
    };
    let agent = agent();
    let record = crate::signed::catalog_record(is_loopback_http(&registry));
    let all = match catalog(&agent, &registry, key.as_ref(), record.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("quillo install: {}", e);
            return 1;
        }
    };

    if o.list {
        let words: Vec<String> = o.names.iter().map(|w| w.to_lowercase()).collect();
        let mut shown: Vec<&Entry> = all
            .iter()
            .filter(|e| {
                let hay = format!("{} {} {} {}", e.name, e.title, e.summary, e.group).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect();
        shown.sort_by(|a, b| a.group.cmp(&b.group).then(a.name.cmp(&b.name)));
        let width = shown.iter().map(|e| e.name.len()).max().unwrap_or(4);
        // None at the start, not "", or those with no group get no heading
        // (FEEDBACK16.md, Q-131; branch feedback20-fixes).
        let mut group = None;
        for e in &shown {
            if group != Some(&e.group) {
                group = Some(&e.group);
                println!("\n{}", if e.group.is_empty() { "Other" } else { &e.group });
            }
            println!("  {:width$}  {:8}  {}", e.name, e.version, e.summary, width = width);
        }
        println!("\n{} plugin{}{}; `quillo install <name>` to install one", shown.len(), if shown.len() == 1 { "" } else { "s" },
            if words.is_empty() { String::new() } else { format!(" matching {}", words.join(" ")) });
        return 0;
    }

    // The plugins to install: those named, or with --update those already here.
    let mut wanted: Vec<(String, Option<String>)> = Vec::new();
    for n in &o.names {
        match split_name(n) {
            Ok(w) => wanted.push(w),
            Err(e) => {
                eprintln!("quillo install: {}", e);
                return 2;
            }
        }
    }
    if o.update {
        let here: Vec<String> = std::fs::read_dir(&dir)
            .map(|rd| rd.filter_map(|f| f.ok()).filter_map(|f| f.file_name().to_str().and_then(|n| n.strip_suffix(".qwer")).map(str::to_string)).collect())
            .unwrap_or_default();
        for n in here {
            if all.iter().any(|e| e.name == n) && !wanted.iter().any(|(w, _)| *w == n) {
                wanted.push((n, None));
            }
        }
        if wanted.is_empty() {
            println!("no plugins from the catalog in {}", dir.display());
            return 0;
        }
    }

    let mut failed = 0;
    let mut fresh = Vec::new();
    for (name, version) in &wanted {
        let Some(e) = all.iter().find(|e| e.name == *name) else {
            eprintln!("quillo install: no plugin `{}`{}", name, suggest(name, &all));
            failed += 1;
            continue;
        };
        if let Some(v) = version {
            if *v != e.version {
                eprintln!("quillo install: {}@{} is not in the catalog: it has {} {}", name, v, name, e.version);
                failed += 1;
                continue;
            }
        }
        match install_one(&agent, &registry, e, &o, &dir) {
            Ok(done) => {
                let keep = matches!(done, Done::Installed | Done::Updated(_) | Done::UpToDate);
                match done {
                    Done::Installed => {
                        println!("installed {} {} into {}", e.name, e.version, dir.join(format!("{}.qwer", e.name)).display());
                        fresh.push(e.name.clone());
                    }
                    Done::Updated(from) => println!("updated {} {} → {}", e.name, from, e.version),
                    Done::UpToDate => println!("{} {} is up to date", e.name, e.version),
                    Done::Kept(why) => println!("kept {}", why),
                }
                if keep {
                    // What it says it does, as the catalog gives it (FEEDBACK83.md, Q-1306).
                    let text = crate::error::read_file(&dir.join(format!("{}.qwer", e.name))).unwrap_or_default();
                    if let Some(m) = crate::native::parse(&String::from_utf8_lossy(&text)).effects {
                        println!("  its effects: {}", if m == 0 { "none".to_string() } else { crate::ast::effect_names(m).join(", ") });
                    }
                    match keep_confirmed(&dir.join(format!("{}.qwer", e.name)), &dir) {
                        Ok(Some(f)) => println!("  {} keeps its SHA-256", f.display()),
                        Ok(None) => {}
                        Err(err) => {
                            eprintln!("quillo install: {}", err);
                            failed += 1;
                        }
                    }
                }
                if o.example {
                    if let Err(err) = install_extras(&agent, &registry, e, &o, &dir) {
                        eprintln!("quillo install: {}", err);
                        failed += 1;
                    }
                }
            }
            Err(err) => {
                eprintln!("quillo install: {}", err);
                failed += 1;
            }
        }
    }
    if !fresh.is_empty() {
        println!("\nUse {} in a program:", if fresh.len() == 1 { "it" } else { "them" });
        for n in &fresh {
            println!("  use \"{}.qwer\"", n);
        }
        if which_cargo().is_none() {
            println!("\nThe first run builds each plugin with cargo, which is not on this PATH: install Rust from https://rustup.rs");
        }
    }
    if failed > 0 {
        1
    } else {
        0
    }
}

fn which_cargo() -> Option<PathBuf> {
    if let Ok(c) = std::env::var("CARGO") {
        return Some(PathBuf::from(c));
    }
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("cargo")).find(|c| c.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    // FEEDBACK146.md, Q-2316 (branch slow-streams): a key that begins with `--` is a key; what is
    // no whole key, or is another option's value, is an option still.
    #[test]
    fn q2316_a_key_may_begin_with_two_dashes() {
        let parse = |a: &[&str]| parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let ed = |first: [u8; 2]| crate::crypto::b64url(&[&first[..], &[7; 30]].concat());
        let (key, one) = (ed([0xfb, 0xef]), ed([0xfb, 0x00]));
        assert!(key.starts_with("--") && one.starts_with("-w"), "{} {}", key, one);
        let both = format!("{},{}", key, crate::crypto::b64url(&[9; 1952]));
        for k in [&key, &one, &both] {
            let o = parse(&["--registry-key", k, "--force", "hi"]).unwrap();
            assert_eq!((o.registry_key.as_ref(), o.force, &o.names[..]), (Some(k), true, &["hi".to_string()][..]));
            assert_eq!(parse(&[&format!("--registry-key={}", k)]).unwrap().registry_key.as_ref(), Some(k));
        }
        // One character fewer or more, a second key that is none, and options by name.
        for v in [&key[..42], &format!("{}A", key), &format!("{},", key), "--force", "--unsigned", "--", "-f"] {
            assert_eq!(parse(&["--registry-key", v]).unwrap_err(), format!("`--registry-key` needs a key, and `{}` is an option", v));
        }
        for flag in ["--dir", "--registry"] {
            assert!(parse(&[flag, &key]).unwrap_err().ends_with("is an option"), "{}", flag);
        }
        assert_eq!(parse(&["--registry-key"]).unwrap_err(), "--registry-key takes a key");
    }

    #[test]
    fn names_and_versions() {
        assert_eq!(split_name("csv").unwrap(), ("csv".into(), None));
        assert_eq!(split_name("csv@1.2.0").unwrap(), ("csv".into(), Some("1.2.0".into())));
        assert_eq!(split_name("File-Hash.qwer").unwrap(), ("file_hash".into(), None));
        assert!(split_name("../etc").is_err());
        assert_eq!(version_cmp("1.10.0", "1.9.0"), std::cmp::Ordering::Greater);
        assert_eq!(header_version("//! A thing.\n//! version: 1.4.2\n//!\n"), Some("1.4.2".into()));
        assert_eq!(header_version("fn x() {}\n//! version: 1.0.0"), None);
    }

    /// A registry on a port of its own: the catalog and one plugin, `files` by path.
    fn registry(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut s = s;
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (status, body) = files.iter().find(|(p, _)| *p == path).map(|(_, b)| ("200 OK", b.clone())).unwrap_or(("404 Not Found", b"no".to_vec()));
                let _ = write!(s, "HTTP/1.1 {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", status, body.len());
                let _ = s.write_all(&body);
            }
        });
        format!("http://{}", addr)
    }

    #[test]
    fn installs_checks_and_updates() {
        let v1 = b"//! Says hi.\n//! version: 1.0.0\n//!\npub fn hi() -> String { \"hi\".into() }\n".to_vec();
        let index = |file: &[u8], version: &str| {
            serde_json::json!({ "format": 1, "plugins": [{ "name": "hi", "title": "Hi", "version": version, "summary": "Says hi.",
                "group": "Text", "sha256": hex_sha256(file), "file": "/plugins/files/hi.qwer", "example": "/plugins/files/hi.qwe", "files": [] }] })
                .to_string()
                .into_bytes()
        };
        let reg = registry(vec![("/plugins/index.json", index(&v1, "1.0.0")), ("/plugins/files/hi.qwer", v1.clone())]);
        let dir = std::env::temp_dir().join(format!("quillo-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let args = |extra: &[&str]| -> Vec<String> {
            let mut a: Vec<String> = vec!["--registry".into(), reg.clone(), "--dir".into(), dir.display().to_string()];
            a.extend(extra.iter().map(|s| s.to_string()));
            a
        };
        assert_eq!(main(&args(&["hi"])), 0);
        assert_eq!(std::fs::read(dir.join("hi.qwer")).unwrap(), v1);
        // Again: up to date. A missing one fails, the rest still goes.
        assert_eq!(main(&args(&["hi"])), 0);
        assert_eq!(main(&args(&["hi", "nope"])), 1);
        assert_eq!(main(&args(&["hi@2.0.0"])), 1);
        // Changed by hand at the same version: kept, unless --force.
        std::fs::write(dir.join("hi.qwer"), b"//! Says hi.\n//! version: 1.0.0\n// mine\n").unwrap();
        assert_eq!(main(&args(&["hi"])), 0);
        assert!(String::from_utf8_lossy(&std::fs::read(dir.join("hi.qwer")).unwrap()).contains("// mine"));
        assert_eq!(main(&args(&["hi", "--force"])), 0);
        assert_eq!(std::fs::read(dir.join("hi.qwer")).unwrap(), v1);

        // A catalog whose hash does not match the file: nothing written.
        let bad = registry(vec![("/plugins/index.json", index(b"other", "1.0.0")), ("/plugins/files/hi.qwer", v1.clone())]);
        let dir2 = dir.join("bad");
        assert_eq!(main(&["--registry".into(), bad, "--dir".into(), dir2.display().to_string(), "hi".into()]), 1);
        assert!(!dir2.join("hi.qwer").exists());

        // A newer version in the catalog: --update takes it.
        let v2 = String::from_utf8(v1.clone()).unwrap().replace("1.0.0", "1.1.0").into_bytes();
        let newer = registry(vec![("/plugins/index.json", index(&v2, "1.1.0")), ("/plugins/files/hi.qwer", v2.clone())]);
        assert_eq!(main(&["--registry".into(), newer, "--dir".into(), dir.display().to_string(), "--update".into()]), 0);
        assert_eq!(std::fs::read(dir.join("hi.qwer")).unwrap(), v2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // FEEDBACK104 Q-1567: the catalog is signed. A registry on this machine serves a catalog
    // signed with a key of the test's own, given as --registry-key: installed; the same catalog
    // changed after signing, a signature that is not one, or none at all: refused, nothing
    // written. quillolang.org's key is built in; another registry with no key is refused before
    // anything is fetched, unless --unsigned (branch catalog-signing).
    #[test]
    fn q1567_the_catalog_is_signed() {
        use ring::signature::KeyPair;
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let key = crate::crypto::b64url(pair.public_key().as_ref());
        let v1 = b"//! Says hi.\n//! version: 1.0.0\n//!\npub fn hi() -> String { \"hi\".into() }\n".to_vec();
        let index = serde_json::json!({ "format": 1, "plugins": [{ "name": "hi", "title": "Hi", "version": "1.0.0", "summary": "Says hi.",
            "group": "Text", "sha256": hex_sha256(&v1), "file": "/plugins/files/hi.qwer", "example": "/plugins/files/hi.qwe", "files": [] }] })
            .to_string()
            .into_bytes();
        let sig = format!("{}\n", crate::crypto::b64url(pair.sign(&index).as_ref())).into_bytes();
        let dir = std::env::temp_dir().join(format!("quillo-install-signed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let run = |reg: String, sub: &str, extra: &[&str]| -> (i32, bool) {
            let d = dir.join(sub);
            let mut a: Vec<String> = vec!["--registry".into(), reg, "--dir".into(), d.display().to_string(), "hi".into()];
            a.extend(extra.iter().map(|s| s.to_string()));
            (main(&a), d.join("hi.qwer").exists())
        };
        let good = registry(vec![("/plugins/index.json", index.clone()), ("/plugins/index.json.sig", sig.clone()), ("/plugins/files/hi.qwer", v1.clone())]);
        assert_eq!(run(good.clone(), "good", &["--registry-key", &key]), (0, true));
        // Another key: refused.
        let other = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let other = crate::crypto::b64url(ring::signature::Ed25519KeyPair::from_pkcs8(other.as_ref()).unwrap().public_key().as_ref());
        assert_eq!(run(good.clone(), "other", &["--registry-key", &other]), (1, false));
        // Changed after it was signed (one byte): refused.
        let mut changed = index.clone();
        let at = changed.iter().position(|&b| b == b'S').unwrap();
        changed[at] = b's';
        let tampered = registry(vec![("/plugins/index.json", changed), ("/plugins/index.json.sig", sig.clone()), ("/plugins/files/hi.qwer", v1.clone())]);
        assert_eq!(run(tampered, "tampered", &["--registry-key", &key]), (1, false));
        // No signature, or one that is not base64url: refused.
        let none = registry(vec![("/plugins/index.json", index.clone()), ("/plugins/files/hi.qwer", v1.clone())]);
        assert_eq!(run(none.clone(), "none", &["--registry-key", &key]), (1, false));
        let junk = registry(vec![("/plugins/index.json", index.clone()), ("/plugins/index.json.sig", b"not a signature!".to_vec()), ("/plugins/files/hi.qwer", v1.clone())]);
        assert_eq!(run(junk, "junk", &["--registry-key", &key]), (1, false));
        // A key that is not one: refused before anything is fetched.
        assert_eq!(run(good.clone(), "badkey", &["--registry-key", "abc"]), (1, false));
        // On this machine with no key given: taken as it is, signed or not.
        assert_eq!(run(none, "local", &[]), (0, true));
        let _ = std::fs::remove_dir_all(&dir);

        // quillolang.org's key is built in; another registry needs a key, or --unsigned.
        // (FEEDBACK117.md, Q-1873: the key is now a set of keys in `crate::signed`, so the same
        // facts are asked of the set: quillolang.org's has both schemes, a given key is the one
        // given.)
        let quillos = catalog_key(REGISTRY, None, false).unwrap().unwrap();
        assert_eq!((quillos.ed25519[0].len(), quillos.mldsa65[0].len()), (32, 1952));
        assert!(catalog_key("https://mirror.example", None, false).unwrap_err().contains("--registry-key KEY"));
        assert_eq!(catalog_key("https://mirror.example", None, true).unwrap(), None);
        assert_eq!(catalog_key("https://mirror.example", Some(&key), false).unwrap().map(|k| (k.ed25519[0].len(), k.mldsa65.len())), Some((32, 0)));
        assert!(catalog_key(REGISTRY, Some("x"), false).is_err());
        // A real signature of quillolang.org's is checked against its key, and nothing else is.
        let sig_raw = crate::signed::sig_bytes(&sig).unwrap();
        assert!(!crate::signed::ed25519_signed(&index, &sig_raw, &quillos.ed25519[0]));
        assert!(crate::signed::ed25519_signed(&index, &sig_raw, pair.public_key().as_ref()));
    }

    // FEEDBACK117 Q-1873 (branch feedback117): a registry with two keys is signed twice, and
    // both must hold. One good signature with the other missing, junk, made by another key, or
    // made of another catalog: refused, nothing written. With one key given, one signature is
    // checked, as before.
    #[test]
    fn q1873_a_catalog_with_two_keys_needs_both_signatures() {
        use aws_lc_rs::signature::{KeyPair as _, PqdsaKeyPair, ML_DSA_65_SIGNING};
        use ring::signature::KeyPair as _;
        let ed = ring::signature::Ed25519KeyPair::from_pkcs8(ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap().as_ref()).unwrap();
        let ml = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
        let ml_sign = |pair: &PqdsaKeyPair, bytes: &[u8]| {
            let mut sig = vec![0u8; 3309];
            let n = pair.sign(bytes, &mut sig).unwrap();
            format!("{}\n", crate::crypto::b64url(&sig[..n])).into_bytes()
        };
        let ed_key = crate::crypto::b64url(ed.public_key().as_ref());
        let both = format!("{},{}", ed_key, crate::crypto::b64url(ml.public_key().as_ref()));
        let v1 = b"//! Says hi.\n//! version: 1.0.0\n//!\npub fn hi() -> String { \"hi\".into() }\n".to_vec();
        let index = serde_json::json!({ "format": 1, "plugins": [{ "name": "hi", "title": "Hi", "version": "1.0.0", "summary": "Says hi.",
            "group": "Text", "sha256": hex_sha256(&v1), "file": "/plugins/files/hi.qwer", "example": "/plugins/files/hi.qwe", "files": [] }] })
            .to_string()
            .into_bytes();
        let ed_sig = format!("{}\n", crate::crypto::b64url(ed.sign(&index).as_ref())).into_bytes();
        let ml_sig = ml_sign(&ml, &index);
        let dir = std::env::temp_dir().join(format!("quillo-install-two-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let run = |reg: String, sub: &str, key: &str| -> (i32, bool) {
            let d = dir.join(sub);
            let a: Vec<String> = vec!["--registry".into(), reg, "--dir".into(), d.display().to_string(), "hi".into(), "--registry-key".into(), key.into()];
            (main(&a), d.join("hi.qwer").exists())
        };
        let serve = |first: Option<Vec<u8>>, second: Option<Vec<u8>>| {
            let mut files = vec![("/plugins/index.json", index.clone()), ("/plugins/files/hi.qwer", v1.clone())];
            files.extend(first.map(|s| ("/plugins/index.json.sig", s)));
            files.extend(second.map(|s| ("/plugins/index.json.mldsa.sig", s)));
            registry(files)
        };
        // Both there and both good: installed. With base64 and its padding too, as openssl writes.
        assert_eq!(run(serve(Some(ed_sig.clone()), Some(ml_sig.clone())), "good", &both), (0, true));
        let padded = {
            let raw = crate::signed::sig_bytes(&ml_sig).unwrap();
            let url = crate::crypto::b64url(&raw).replace('-', "+").replace('_', "/");
            let folded: Vec<String> = url.as_bytes().chunks(64).map(|c| String::from_utf8_lossy(c).to_string()).collect();
            format!("{}{}\n", folded.join("\n"), "=".repeat((4 - url.len() % 4) % 4)).into_bytes()
        };
        assert_eq!(run(serve(Some(ed_sig.clone()), Some(padded)), "padded", &both), (0, true));
        // The second signature missing, empty, junk, cut by a byte, of another key, of another
        // catalog, or the first one's bytes in its place: refused.
        let other = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
        let mut cut = crate::signed::sig_bytes(&ml_sig).unwrap();
        cut.pop();
        for (name, second) in [
            ("none", None),
            ("empty", Some(Vec::new())),
            ("junk", Some(b"not a signature!".to_vec())),
            ("cut", Some(crate::crypto::b64url(&cut).into_bytes())),
            ("other-key", Some(ml_sign(&other, &index))),
            ("other-catalog", Some(ml_sign(&ml, b"{\"format\":1,\"plugins\":[]}"))),
            ("the-first", Some(ed_sig.clone())),
        ] {
            assert_eq!(run(serve(Some(ed_sig.clone()), second), name, &both), (1, false), "{}", name);
        }
        // The second good and the first not: refused the same.
        assert_eq!(run(serve(None, Some(ml_sig.clone())), "no-first", &both), (1, false));
        assert_eq!(run(serve(Some(ml_sig.clone()), Some(ml_sig.clone())), "first-is-second", &both), (1, false));
        // One key given: the one signature is checked, and a second file is not asked for.
        assert_eq!(run(serve(Some(ed_sig.clone()), None), "one-key", &ed_key), (0, true));
        // Keys that are not keys: refused before anything is fetched.
        for bad in [format!("{},", ed_key), format!("{},abc", ed_key), format!(",{}", ed_key), format!("{},{}", ed_key, ed_key), format!("{},x", both), String::new()] {
            assert_eq!(run(serve(Some(ed_sig.clone()), Some(ml_sig.clone())), "bad-key", &bad), (1, false), "{}", bad.chars().take(50).collect::<String>());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // FEEDBACK104 Q-1567: catalog sub-URLs must not downgrade an https:// registry to http://.
    // FEEDBACK125 Q-2032 (branch feedback123-130): a signed catalog is held to what it says of
    // itself, with the record `main` names; quillolang.org's and its mirrors' must say it.
    #[test]
    fn q2032_a_signed_catalog_is_held_to_its_kind_and_issue_time() {
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let keys = crate::signed::Keys::given(&crate::crypto::b64url(ring::signature::KeyPair::public_key(&pair).as_ref())).unwrap();
        let serve = |top: serde_json::Value| {
            let index = top.to_string().into_bytes();
            let sig = format!("{}\n", crate::crypto::b64url(pair.sign(&index).as_ref())).into_bytes();
            registry(vec![("/plugins/index.json", index), ("/plugins/index.json.sig", sig)])
        };
        let dir = std::env::temp_dir().join(format!("quillo-install-q2032-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let record = dir.join("catalogs.txt");
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let reg = serve(serde_json::json!({ "format": 1, "kind": "plugins", "issued": now, "plugins": [] }));
        assert_eq!(catalog(&agent(), &reg, Some(&keys), Some(&record)).map(|c| c.len()), Ok(0));
        assert_eq!(std::fs::read_to_string(&record).unwrap(), format!("plugins {} {}\n", now, reg));
        // With no record named, nothing is kept.
        std::fs::remove_file(&record).unwrap();
        assert!(catalog(&agent(), &reg, Some(&keys), None).is_ok());
        assert!(!record.exists());
        // Another kind: refused where it is signed, taken where it is unchecked.
        let other = serve(serde_json::json!({ "format": 1, "kind": "vendors", "issued": now, "plugins": [] }));
        assert_eq!(catalog(&agent(), &other, Some(&keys), Some(&record)).unwrap_err(), format!("{}/plugins/index.json: signed as \"vendors\", not as a catalog of plugins: it is another file the same keys signed; nothing was installed", other));
        assert!(catalog(&agent(), &other, None, Some(&record)).is_ok());
        assert!(!record.exists());
        // A format this quillo does not read is said first, as before.
        let newer = serve(serde_json::json!({ "format": 2, "kind": "vendors" }));
        assert!(catalog(&agent(), &newer, Some(&keys), Some(&record)).unwrap_err().contains("a newer quillo may"));
        // Quillo's own must say both: quillolang.org's by its address, a mirror's by its key.
        assert!(quillos_own(REGISTRY, &keys) && quillos_own("https://mirror.example", &crate::signed::Keys::quillos()));
        assert!(!quillos_own("https://mirror.example", &keys) && !quillos_own("https://quillolang.org.example", &keys));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q1567_catalog_sub_urls_refuse_http_downgrade() {
        assert_eq!(
            absolute("https://quillolang.org", "/plugins/files/csv.qwer").unwrap(),
            "https://quillolang.org/plugins/files/csv.qwer"
        );
        assert_eq!(
            absolute("https://quillolang.org", "https://cdn.example/csv.qwer").unwrap(),
            "https://cdn.example/csv.qwer"
        );
        let err = absolute("https://quillolang.org", "http://evil.example/csv.qwer").unwrap_err();
        assert!(err.contains("refusing non-HTTPS URL"), "{}", err);
        assert!(absolute("https://quillolang.org", "http://127.0.0.1:8080/csv.qwer").is_err());
        assert!(absolute("https://quillolang.org", "file:///etc/passwd").is_err());
        assert_eq!(
            absolute("http://127.0.0.1:8080", "http://127.0.0.1:9000/hi.qwer").unwrap(),
            "http://127.0.0.1:9000/hi.qwer"
        );
        assert!(absolute("http://127.0.0.1:8080", "http://169.254.169.254/latest").is_err());
    }
}
