//! What Quillo's offline keys signed, checked in one place (FEEDBACK117.md, Q-1873 and Q-1874;
//! branch feedback117): the plugin catalog `quillo install` reads, and the manifest of a
//! release's files that `quillo build --binary --target` downloads a runner by.
//!
//! Two schemes sign each of them, and both must verify: Ed25519, which a quantum computer
//! would forge from the public key in every binary, and ML-DSA-65 (FIPS 204), which it would
//! not. While only one of the two is broken, a forgery still fails. Each scheme has a list of
//! accepted keys, not one: a release can add the next key while the last still signs, so a key
//! is changed without stranding the binaries already installed.
//!
//! The catalog and the releases have keys of their own (`Keys::quillos`, `Keys::releases`):
//! the catalog is signed after every change to a plugin, a release a few times a year, and
//! whoever came to hold the keys in daily use could otherwise sign a runner too (the user's
//! decision 14 of 2026-12-15, which replaces decision 2 on FEEDBACK117; branch feedback123-130).
//!
//! A signature is the scheme's own over the file's bytes as they are, written as base64url or
//! base64 text: `FILE.sig` is Ed25519's, `FILE.mldsa.sig` is ML-DSA-65's.

/// Ed25519 public keys the plugin catalog (and a vendor's catalog) is signed with: 32 bytes,
/// base64url. Up to 0.9.3 they signed the releases too.
const ED25519_KEYS: &[&str] = &["gzuIv_3Ps2XytMlCikqoed1Glx270fYjXQEAFB4GcgM"];
/// ML-DSA-65 public keys of the same: 1952 bytes, base64url.
const MLDSA65_KEYS: &[&str] = &[include_str!("keys/quillo-mldsa65.pub")];

/// Ed25519 public keys a release's manifest is signed with, from 0.9.4 (FEEDBACK117.md,
/// Q-1873 and Q-1874, the user's decision 14 of 2026-12-15; branch feedback123-130). None of
/// them is a key of the catalog's: a binary takes a runner of its own version only, so no
/// release signed with the old keys is asked of this one.
const RELEASE_ED25519_KEYS: &[&str] = &["EDOQqlylX6v00eMmxIPrKJHrO892q9_gLrCUZ4oeexs"];
/// ML-DSA-65 public keys of the same.
const RELEASE_MLDSA65_KEYS: &[&str] = &[include_str!("keys/quillo-release-mldsa65.pub")];

const ED25519_LEN: usize = 32;
const MLDSA65_LEN: usize = 1952;

/// The keys something must be signed with: every scheme that has a key here must verify, by
/// any one of its keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Keys {
    pub ed25519: Vec<Vec<u8>>,
    pub mldsa65: Vec<Vec<u8>>,
}

/// Which of the two did not hold, for the refusal's words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unsigned {
    Ed25519,
    MlDsa65,
}

impl Unsigned {
    /// The scheme's name and its file's ending.
    pub fn said(self) -> (&'static str, &'static str) {
        match self {
            Unsigned::Ed25519 => ("Ed25519", ".sig"),
            Unsigned::MlDsa65 => ("ML-DSA-65", ".mldsa.sig"),
        }
    }
}

impl Keys {
    /// Quillo's own for the plugin catalog, built in: both schemes.
    pub fn quillos() -> Keys {
        Keys { ed25519: built_in(ED25519_KEYS), mldsa65: built_in(MLDSA65_KEYS) }
    }

    /// Quillo's own for a release's manifest, built in: both schemes, and no key of the
    /// catalog's (FEEDBACK117.md, Q-1873 and Q-1874, decision 14; branch feedback123-130).
    pub fn releases() -> Keys {
        Keys { ed25519: built_in(RELEASE_ED25519_KEYS), mldsa65: built_in(RELEASE_MLDSA65_KEYS) }
    }

    /// The keys of another registry or mirror, as its owner gives them: an Ed25519 key, or an
    /// Ed25519 key and an ML-DSA-65 key with a comma between, each base64url. With one key the
    /// one signature is checked, as before; with two, both.
    pub fn given(text: &str) -> Result<Keys, String> {
        let not_one = || format!("`{}` is not a key: an Ed25519 public key (32 bytes in base64url, 43 characters), or that and an ML-DSA-65 public key (1952 bytes in base64url) with a comma between", crate::fetch::url_shown(&text.chars().take(60).collect::<String>()));
        let mut parts = text.trim().splitn(3, ',');
        let key = |part: Option<&str>, len: usize| part.and_then(|k| crate::crypto::unb64url(k.trim())).filter(|raw| raw.len() == len);
        let ed = key(parts.next(), ED25519_LEN).ok_or_else(not_one)?;
        let ml = match parts.next() {
            None => Vec::new(),
            Some(k) => vec![key(Some(k), MLDSA65_LEN).ok_or_else(not_one)?],
        };
        if parts.next().is_some() {
            return Err(not_one());
        }
        Ok(Keys { ed25519: vec![ed], mldsa65: ml })
    }

    /// Whether `bytes` carry every signature these keys ask for: `ed` is the text of `.sig`,
    /// `ml` of `.mldsa.sig` (None where the file could not be had). Says which did not hold.
    pub fn check(&self, bytes: &[u8], ed: Option<&[u8]>, ml: Option<&[u8]>) -> Result<(), Unsigned> {
        let holds = |sig: Option<&[u8]>, keys: &[Vec<u8>], by: fn(&[u8], &[u8], &[u8]) -> bool| {
            let Some(sig) = sig.and_then(sig_bytes) else { return false };
            keys.iter().any(|k| by(bytes, &sig, k))
        };
        if !holds(ed, &self.ed25519, ed25519_signed) {
            return Err(Unsigned::Ed25519);
        }
        if !self.mldsa65.is_empty() && !holds(ml, &self.mldsa65, mldsa65_signed) {
            return Err(Unsigned::MlDsa65);
        }
        Ok(())
    }
}

/// The built-in keys of a list, as bytes.
fn built_in(keys: &[&str]) -> Vec<Vec<u8>> {
    keys.iter().map(|k| crate::crypto::unb64url(k.trim()).expect("a built-in key is base64url")).collect()
}

/// The bytes of a `.sig` file's text: base64url as Quillo's tools write it, or base64 as
/// `openssl base64` does, a line end and `=` padding allowed.
pub fn sig_bytes(text: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(text).ok()?;
    let one: String = text.trim().trim_end_matches('=').chars().filter(|c| *c != '\n' && *c != '\r').map(|c| match c {
        '+' => '-',
        '/' => '_',
        c => c,
    }).collect();
    crate::crypto::unb64url(&one)
}

/// Whether `sig` is `key`'s Ed25519 signature of `bytes`.
pub fn ed25519_signed(bytes: &[u8], sig: &[u8], key: &[u8]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(bytes, sig).is_ok()
}

/// Whether `sig` is `key`'s ML-DSA-65 signature of `bytes` (FIPS 204, no context).
pub fn mldsa65_signed(bytes: &[u8], sig: &[u8], key: &[u8]) -> bool {
    key.len() == MLDSA65_LEN && aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ML_DSA_65, key).verify(bytes, sig).is_ok()
}

/// What a release's signed manifest (`SHA256SUMS`) says the SHA-256 of `asset` is. Its first
/// line names the release, `# quillo <version> release`, so a manifest that was signed for
/// another version, older and with a known fault, is not taken for this one; each line after
/// is `<64 hex digits>  <file>`, as `shasum -a 256` writes and `shasum -c` reads.
pub fn manifest_hash(manifest: &[u8], version: &str, asset: &str) -> Result<String, String> {
    let text = std::str::from_utf8(manifest).map_err(|_| "is not text".to_string())?;
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some(format!("# quillo {} release", version).as_str()) {
        return Err(format!("is not the manifest of release {} (its first line is not `# quillo {} release`)", version, version));
    }
    for line in lines {
        let mut words = line.split_whitespace();
        let (Some(hash), Some(name), None) = (words.next(), words.next(), words.next()) else { continue };
        if name.trim_start_matches('*') == asset {
            return if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) { Ok(hash.to_ascii_lowercase()) } else { Err(format!("has no SHA-256 for {}", asset)) };
        }
    }
    Err(format!("does not name {}", asset))
}

/// How old a signed catalog may be before `quillo install` says so: 30 days (the user's
/// decision of 2026-12-15; FEEDBACK125.md, Q-2032; branch feedback123-130).
pub const CATALOG_AGE_SAID: u64 = 30 * 86_400;
/// The registries the record keeps: the last 200 read.
const RECORD_KEPT: usize = 200;

impl Keys {
    /// Whether one of these is a key of Quillo's own: a mirror of quillolang.org's catalog is
    /// held to what quillolang.org's is.
    pub fn has_quillos(&self) -> bool {
        let own = Keys::quillos();
        self.ed25519.iter().any(|k| own.ed25519.contains(k))
    }
}

/// A signed catalog's own word on what it is and when it was signed, held against the newest
/// one this user has read from the same registry.
///
/// Both signatures of every catalog ever published hold for ever, so whoever answers in a
/// registry's name (a mirror or a cache gone stale, a certificate wrongly issued) could serve
/// last month's, from before a plugin's fix, and it was taken as today's. A catalog now says
/// when it was signed (`issued`, seconds since 1970) and what it is (`kind`), both under the
/// signature (FEEDBACK125.md, Q-2032; branch feedback123-130):
///
/// - a `kind` that is not `kind` is another file the same keys signed: refused;
/// - one older than the newest read from `registry` before (`record`) is refused;
/// - one with no `issued` is refused where the registry has had one, and where `must` (Quillo's
///   own catalog, which has both since 0.9.4: every catalog signed before has neither);
/// - one older than 30 days is taken, and said: a registry signs anew inside that time.
///
/// Ok: the lines to say. Err: why it is not taken. `url` is the catalog's address.
pub fn catalog_fresh(j: &serde_json::Value, kind: &str, url: &str, registry: &str, must: bool, record: Option<&std::path::Path>, now: u64) -> Result<Vec<String>, String> {
    match &j["kind"] {
        serde_json::Value::String(k) if k == kind => {}
        serde_json::Value::Null if !must => {}
        serde_json::Value::Null => return Err(format!("{}: the catalog does not say what it is (`kind`), as Quillo's own has since 0.9.4: an old copy of it is being served", url)),
        other => return Err(format!("{}: signed as {}, not as a catalog of {}: it is another file the same keys signed", url, shown(other), kind)),
    }
    let issued = match &j["issued"] {
        serde_json::Value::Null => None,
        v => Some(v.as_u64().ok_or_else(|| format!("{}: the catalog's issue time (`issued`) is {}, not a time in seconds", url, shown(v)))?),
    };
    let seen = record.and_then(|r| record_get(r, kind, registry));
    let reset = |r: Option<&std::path::Path>| r.map(|r| format!("; if the registry did go back, remove its line from {}", r.display())).unwrap_or_default();
    let Some(issued) = issued else {
        if must {
            return Err(format!("{}: the catalog carries no issue time (`issued`), as Quillo's own has since 0.9.4: an old copy of it is being served", url));
        }
        if let Some(seen) = seen {
            return Err(format!("{}: the catalog carries no issue time (`issued`), and one signed on {} was read from this registry before: an old copy of it is being served{}", url, when(seen), reset(record)));
        }
        return Ok(vec![format!("note: the catalog at {} carries no issue time (`issued`), so an old copy of it cannot be told from today's", registry)]);
    };
    if let Some(seen) = seen.filter(|s| *s > issued) {
        return Err(format!(
            "{}: this catalog was signed on {}, and one signed on {} was read from this registry before: an old copy is being served (a mirror or a cache gone stale, or someone answering in the registry's name){}",
            url,
            when(issued),
            when(seen),
            reset(record)
        ));
    }
    if let Some(r) = record.filter(|_| seen != Some(issued)) {
        record_put(r, kind, registry, issued);
    }
    let age = now.saturating_sub(issued);
    // What an old copy of each catalog is without (the vendor catalog: FEEDBACK121.md,
    // Q-1951; branch feedback123-130).
    let (name, lost) = match kind {
        "vendors" => ("vendor catalog", "in which a vendor revoked since is still active"),
        _ => ("catalog", "without a plugin's latest fix"),
    };
    Ok(match age > CATALOG_AGE_SAID {
        true => vec![format!(
            "warning: the {} at {} was signed {} days ago ({}): a registry signs its catalog anew within {} days, so this may be an old copy, {}",
            name,
            registry,
            age / 86_400,
            when(issued),
            CATALOG_AGE_SAID / 86_400,
            lost
        )],
        false => Vec::new(),
    })
}

/// A value of a catalog as a refusal shows it: its start.
fn shown(v: &serde_json::Value) -> String {
    let text = v.to_string();
    match text.chars().count() > 40 {
        true => format!("{}...", text.chars().take(40).collect::<String>()),
        false => text,
    }
}

/// Seconds since 1970 as a refusal says them: `2026-12-15 08:31 UTC`.
fn when(secs: u64) -> String {
    let (y, m, d) = crate::dates::civil((secs / 86_400) as i64);
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", y, m, d, secs % 86_400 / 3600, secs % 3600 / 60)
}

/// The file the newest issue time read from each registry is kept in: `catalogs.txt` in the
/// user's own cache folder (`$XDG_CACHE_HOME/quillo`, else `~/.cache/quillo`, else
/// `%LOCALAPPDATA%\quillo`), which a repository or an archive cannot bring. None where there
/// is no such folder, and for a registry on this machine (`local`), whose address is a port
/// that another server has tomorrow. `QUILLO_CATALOG_RECORD_DIR` names another folder, for a
/// registry on this machine too (the tests'). Nothing is made here: the folder is made when
/// the first time is written.
pub fn catalog_record(local: bool) -> Option<std::path::PathBuf> {
    let real = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let dir = match real("QUILLO_CATALOG_RECORD_DIR") {
        Some(dir) => dir,
        None if local => return None,
        None => user_cache(&real)?,
    };
    std::path::absolute(dir).ok().map(|d| d.join("catalogs.txt"))
}

/// The user's cache folder for Quillo, by what `var` says of the environment.
fn user_cache(var: &dyn Fn(&str) -> Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    var("XDG_CACHE_HOME").map(|c| c.join("quillo")).or_else(|| var("HOME").map(|h| h.join(".cache").join("quillo"))).or_else(|| var("LOCALAPPDATA").map(|l| l.join("quillo")))
}

/// The newest issue time recorded for `registry`'s catalog of `kind`. Each line is `kind time
/// registry`. A record that is a link, another user's, or that others may write is not read:
/// then there is none.
fn record_get(record: &std::path::Path, kind: &str, registry: &str) -> Option<u64> {
    if !crate::native::own_alone(record) {
        return None;
    }
    let text = std::fs::read_to_string(record).ok()?;
    text.lines().rev().find_map(|l| {
        let mut words = l.splitn(3, ' ');
        let time = (words.next()? == kind).then(|| words.next())??.parse().ok()?;
        (words.next()? == registry).then_some(time)
    })
}

/// Records `issued` for `registry`'s catalog of `kind`: the file written apart and renamed into
/// place, 0600, in a folder made 0700; the last `RECORD_KEPT` registries. Where the folder or
/// the file is not this user's alone nothing is written, and where it cannot be written the
/// install goes on with no record.
fn record_put(record: &std::path::Path, kind: &str, registry: &str, issued: u64) {
    let Some(dir) = record.parent() else { return };
    if registry.contains(['\n', '\r']) {
        return;
    }
    let mut made = std::fs::DirBuilder::new();
    made.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut made, 0o700);
    if made.create(dir).is_err() || !crate::native::own_alone(dir) || (std::fs::symlink_metadata(record).is_ok() && !crate::native::own_alone(record)) {
        return;
    }
    let old = std::fs::read_to_string(record).unwrap_or_default();
    let ours = |l: &str| {
        let mut words = l.splitn(3, ' ');
        words.next() == Some(kind) && words.nth(1) == Some(registry)
    };
    let mut lines: Vec<&str> = old.lines().filter(|l| !ours(l)).collect();
    let line = format!("{} {} {}", kind, issued, registry);
    lines.push(&line);
    let keep = &lines[lines.len().saturating_sub(RECORD_KEPT)..];
    let tmp = record.with_extension(format!("{}-{:08x}.part", std::process::id(), fastrand::u32(..)));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let written = o.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, format!("{}\n", keep.join("\n")).as_bytes()));
    if written.is_err() || std::fs::rename(&tmp, record).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // FEEDBACK117 Q-1873: a signature made outside Rust (Node's crypto on OpenSSL, a key of the
    // test's own) verifies here, so what the signing tools write is what Quillo reads.
    #[test]
    fn q1873_a_signature_made_by_node_and_openssl_verifies() {
        let key = crate::crypto::unb64url(include_str!("../tests/fixtures/mldsa65/node-openssl.pub").trim()).unwrap();
        let sig = sig_bytes(include_bytes!("../tests/fixtures/mldsa65/node-openssl-hello.sig")).unwrap();
        assert_eq!((key.len(), sig.len()), (1952, 3309));
        assert!(mldsa65_signed(b"hello", &sig, &key));
        // One bit of the message, of the signature, of the key: not signed.
        assert!(!mldsa65_signed(b"hellp", &sig, &key));
        assert!(!mldsa65_signed(b"", &sig, &key));
        let mut s = sig.clone();
        s[100] ^= 1;
        assert!(!mldsa65_signed(b"hello", &s, &key));
        let mut k = key.clone();
        k[7] ^= 1;
        assert!(!mldsa65_signed(b"hello", &sig, &k));
        // A key or a signature of another length is no key and no signature, not a panic.
        assert!(!mldsa65_signed(b"hello", &sig, &key[..1951]));
        assert!(!mldsa65_signed(b"hello", &sig, &[]));
        assert!(!mldsa65_signed(b"hello", &sig[..3308], &key));
        assert!(!mldsa65_signed(b"hello", &[], &key));
        // Quillo's own key is not this one.
        assert!(Keys::quillos().check(b"hello", None, Some(include_bytes!("../tests/fixtures/mldsa65/node-openssl-hello.sig"))).is_err());
    }

    // The keys as files, for a reader who checks a release by hand with `openssl` (the guide
    // names them): each is the key built in, so the two cannot come apart.
    #[test]
    fn q1874_the_published_key_files_are_the_built_in_keys() {
        let der = |pem: &str| sig_bytes(pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>().as_bytes()).unwrap();
        let keys = Keys::quillos();
        let ed = der(include_str!("keys/quillo-ed25519.pem"));
        assert_eq!((ed.len(), &ed[12..]), (44, &keys.ed25519[0][..]));
        let ml = der(include_str!("keys/quillo-mldsa65.pem"));
        assert_eq!((ml.len(), &ml[22..]), (1974, &keys.mldsa65[0][..]));
    }

    // The releases' own keys (decision 14 of 2026-12-15; branch feedback123-130): the files a
    // reader checks a release with from 0.9.4 are the keys built in, one of each scheme, both
    // asked, and none of them is a key of the catalog's.
    #[test]
    fn q1874_a_release_has_keys_of_its_own() {
        let der = |pem: &str| sig_bytes(pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>().as_bytes()).unwrap();
        let (releases, catalogs) = (Keys::releases(), Keys::quillos());
        let ed = der(include_str!("keys/quillo-release-ed25519.pem"));
        assert_eq!((ed.len(), &ed[12..]), (44, &releases.ed25519[0][..]));
        let ml = der(include_str!("keys/quillo-release-mldsa65.pem"));
        assert_eq!((ml.len(), &ml[22..]), (1974, &releases.mldsa65[0][..]));
        assert_eq!(releases.ed25519.iter().map(Vec::len).collect::<Vec<_>>(), [32]);
        assert_eq!(releases.mldsa65.iter().map(Vec::len).collect::<Vec<_>>(), [1952]);
        assert_eq!(releases.check(b"anything", None, None), Err(Unsigned::Ed25519));
        assert_eq!(releases.check(b"anything", Some(b"AAAA"), Some(b"AAAA")), Err(Unsigned::Ed25519));
        // No key of one list is in the other, of either scheme.
        assert!(!releases.ed25519.iter().any(|k| catalogs.ed25519.contains(k)));
        assert!(!releases.mldsa65.iter().any(|k| catalogs.mldsa65.contains(k)));
        // So a release's keys are not "Quillo's own" where a registry's keys are asked.
        assert!(!releases.has_quillos());
    }

    // What the catalog's keys signed is no release: the manifest of 0.9.3 as published, which
    // the keys of then signed (both signatures hold by them), is refused by the releases' keys,
    // by each scheme, and so is one with either signature of then beside a missing other.
    #[test]
    fn q1874_what_the_catalogs_keys_signed_is_not_a_release() {
        let manifest = include_bytes!("../tests/fixtures/release-0.9.3/SHA256SUMS");
        let ed = &include_bytes!("../tests/fixtures/release-0.9.3/SHA256SUMS.sig")[..];
        let ml = &include_bytes!("../tests/fixtures/release-0.9.3/SHA256SUMS.mldsa.sig")[..];
        let (releases, catalogs) = (Keys::releases(), Keys::quillos());
        assert_eq!(catalogs.check(manifest, Some(ed), Some(ml)), Ok(()));
        assert_eq!(manifest_hash(manifest, "0.9.3", "quillo-v0.9.3-aarch64-apple-darwin.tar.gz").map(|h| h.len()), Ok(64));
        assert_eq!(releases.check(manifest, Some(ed), Some(ml)), Err(Unsigned::Ed25519));
        assert_eq!(releases.check(manifest, Some(ed), None), Err(Unsigned::Ed25519));
        assert_eq!(releases.check(manifest, None, Some(ml)), Err(Unsigned::Ed25519));
        // Each scheme by itself refuses: with one scheme's key of then let in, the other still fails.
        let ed_of_then = Keys { ed25519: catalogs.ed25519.clone(), mldsa65: releases.mldsa65.clone() };
        assert_eq!(ed_of_then.check(manifest, Some(ed), Some(ml)), Err(Unsigned::MlDsa65));
        let ml_of_then = Keys { ed25519: releases.ed25519.clone(), mldsa65: catalogs.mldsa65.clone() };
        assert_eq!(ml_of_then.check(manifest, Some(ed), Some(ml)), Err(Unsigned::Ed25519));
        // One byte of the manifest changed: the keys of then refuse it too.
        let mut other = manifest.to_vec();
        other[20] ^= 1;
        assert_eq!(catalogs.check(&other, Some(ed), Some(ml)), Err(Unsigned::Ed25519));
    }

    #[test]
    fn q1873_the_built_in_keys_are_one_of_each_scheme_and_both_are_asked() {
        let keys = Keys::quillos();
        assert_eq!(keys.ed25519.iter().map(Vec::len).collect::<Vec<_>>(), [32]);
        assert_eq!(keys.mldsa65.iter().map(Vec::len).collect::<Vec<_>>(), [1952]);
        assert_eq!(keys.check(b"anything", None, None), Err(Unsigned::Ed25519));
        assert_eq!(keys.check(b"anything", Some(b"AAAA"), Some(b"AAAA")), Err(Unsigned::Ed25519));
        assert_eq!(Unsigned::Ed25519.said(), ("Ed25519", ".sig"));
        assert_eq!(Unsigned::MlDsa65.said(), ("ML-DSA-65", ".mldsa.sig"));
    }

    // A list of keys, for a change of key: a signature by any one of a scheme's keys holds,
    // and each scheme is still asked.
    #[test]
    fn q1873_any_key_of_a_schemes_list_signs_and_each_scheme_is_asked() {
        use aws_lc_rs::signature::{KeyPair as _, PqdsaKeyPair, ML_DSA_65_SIGNING};
        use ring::signature::KeyPair as _;
        let ed = || ring::signature::Ed25519KeyPair::from_pkcs8(ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap().as_ref()).unwrap();
        let (ed1, ed2, ed3) = (ed(), ed(), ed());
        let ml = || PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
        let (ml1, ml2, ml3) = (ml(), ml(), ml());
        let ml_sig = |pair: &PqdsaKeyPair, bytes: &[u8]| {
            let mut sig = vec![0u8; 3309];
            let n = pair.sign(bytes, &mut sig).unwrap();
            crate::crypto::b64url(&sig[..n]).into_bytes()
        };
        let ed_sig = |pair: &ring::signature::Ed25519KeyPair, bytes: &[u8]| crate::crypto::b64url(pair.sign(bytes).as_ref()).into_bytes();
        let keys = Keys { ed25519: vec![ed1.public_key().as_ref().to_vec(), ed2.public_key().as_ref().to_vec()], mldsa65: vec![ml1.public_key().as_ref().to_vec(), ml2.public_key().as_ref().to_vec()] };
        let m = b"the file";
        for (e, l, want) in [
            (&ed1, &ml1, Ok(())),
            (&ed2, &ml2, Ok(())),
            (&ed1, &ml2, Ok(())),
            (&ed2, &ml1, Ok(())),
            (&ed3, &ml1, Err(Unsigned::Ed25519)),
            (&ed1, &ml3, Err(Unsigned::MlDsa65)),
            (&ed3, &ml3, Err(Unsigned::Ed25519)),
        ] {
            assert_eq!(keys.check(m, Some(&ed_sig(e, m)), Some(&ml_sig(l, m))), want);
        }
        // Signed, but another file; and the empty file, signed as itself.
        assert_eq!(keys.check(b"the fil", Some(&ed_sig(&ed1, m)), Some(&ml_sig(&ml1, m))), Err(Unsigned::Ed25519));
        assert_eq!(keys.check(b"", Some(&ed_sig(&ed1, b"")), Some(&ml_sig(&ml1, b""))), Ok(()));
        // No ML-DSA key in the set: the one signature is all that is asked.
        let one = Keys { ed25519: keys.ed25519.clone(), mldsa65: vec![] };
        assert_eq!(one.check(m, Some(&ed_sig(&ed2, m)), None), Ok(()));
        // An empty set signs nothing.
        assert_eq!(Keys { ed25519: vec![], mldsa65: vec![] }.check(m, Some(&ed_sig(&ed1, m)), None), Err(Unsigned::Ed25519));
    }

    #[test]
    fn q1873_given_keys_are_one_or_two_and_nothing_else() {
        let ed = "gzuIv_3Ps2XytMlCikqoed1Glx270fYjXQEAFB4GcgM";
        let ml = include_str!("keys/quillo-mldsa65.pub").trim();
        assert_eq!(Keys::given(ed).unwrap(), Keys { ed25519: Keys::quillos().ed25519, mldsa65: vec![] });
        assert_eq!(Keys::given(&format!(" {} , {}\n", ed, ml)).unwrap(), Keys::quillos());
        for bad in ["", ",", "abc", &ed[..42], &format!("{}A", ed), &format!("{},", ed), &format!("{},{}", ml, ed), &format!("{},{},{}", ed, ml, ml), &format!("{},{}", ed, &ml[..ml.len() - 4]), "ключ"] {
            let said = Keys::given(bad).unwrap_err();
            assert!(said.contains("is not a key: an Ed25519 public key"), "{}", said);
            assert!(said.len() < 400, "a long key is not said whole: {}", said.len());
        }
    }

    #[test]
    fn q1873_a_sig_file_reads_as_base64url_or_base64() {
        assert_eq!(sig_bytes(b"-_8\n").unwrap(), [0xfb, 0xff]);
        assert_eq!(sig_bytes(b"+/8=\r\n").unwrap(), [0xfb, 0xff]);
        assert_eq!(sig_bytes(b"AAAA\nAAAA\n").unwrap(), [0; 6]);
        assert_eq!(sig_bytes(b"").unwrap(), [0u8; 0]);
        for bad in [&b"A"[..], b"AA AA", b"AA*A", &[0xff, 0xfe], "ключ".as_bytes()] {
            assert_eq!(sig_bytes(bad), None);
        }
    }

    // FEEDBACK117 Q-1874: what a release's manifest says of one file.
    #[test]
    fn q1874_a_manifest_names_its_release_and_each_files_hash() {
        let h1 = "a".repeat(64);
        let h2 = "0123456789ABCDEF".repeat(4);
        let m = format!("# quillo 0.8.30 release\n{h1}  quillo-x86_64-unknown-linux-gnu.tar.gz\n{h2} *quillo-aarch64-apple-darwin.tar.gz\n\nnot a line of it\n");
        assert_eq!(manifest_hash(m.as_bytes(), "0.8.30", "quillo-x86_64-unknown-linux-gnu.tar.gz").unwrap(), h1);
        assert_eq!(manifest_hash(m.as_bytes(), "0.8.30", "quillo-aarch64-apple-darwin.tar.gz").unwrap(), h2.to_lowercase());
        // Another version's manifest, signed as it may be, is not this release's.
        for version in ["0.8.29", "0.8.3", "0.8.300", ""] {
            assert!(manifest_hash(m.as_bytes(), version, "quillo-aarch64-apple-darwin.tar.gz").unwrap_err().contains("is not the manifest of release"), "{}", version);
        }
        // A file it does not name, a name that only starts or ends alike, a hash that is not one.
        for asset in ["quillo-x86_64-pc-windows-msvc.zip", "quillo-x86_64-unknown-linux-gnu.tar", "x86_64-unknown-linux-gnu.tar.gz", "", "not"] {
            assert!(manifest_hash(m.as_bytes(), "0.8.30", asset).unwrap_err().contains("does not name"), "{}", asset);
        }
        let short = format!("# quillo 0.8.30 release\n{}  a.tar.gz\n{}  b.tar.gz\n", &h1[..63], "g".repeat(64));
        assert!(manifest_hash(short.as_bytes(), "0.8.30", "a.tar.gz").unwrap_err().contains("has no SHA-256"));
        assert!(manifest_hash(short.as_bytes(), "0.8.30", "b.tar.gz").unwrap_err().contains("has no SHA-256"));
        // Empty, no header, not text, a catalog in its place.
        assert!(manifest_hash(b"", "0.8.30", "a").is_err());
        assert!(manifest_hash(format!("{h1}  a.tar.gz\n").as_bytes(), "0.8.30", "a.tar.gz").is_err());
        assert!(manifest_hash(&[0xff, 0xfe], "0.8.30", "a").unwrap_err().contains("is not text"));
        assert!(manifest_hash(b"{\"format\":1,\"plugins\":[]}", "0.8.30", "a").is_err());
        // Windows line ends are lines.
        let crlf = format!("# quillo 0.8.30 release\r\n{h1}  a.zip\r\n");
        assert_eq!(manifest_hash(crlf.as_bytes(), "0.8.30", "a.zip").unwrap(), h1);
    }

    /// A folder of this test's own for a record.
    fn record_dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("quillo-q2032-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    const DAY: u64 = 86_400;
    const NOW: u64 = 1_797_323_460;

    // FEEDBACK125 Q-2032 (branch feedback123-130): a signed catalog older than the newest one read
    // from its registry is refused, and the newest is kept.
    #[test]
    fn q2032_a_catalog_older_than_the_newest_read_is_refused() {
        let dir = record_dir("older");
        let record = dir.join("deeper").join("catalogs.txt");
        let cat = |issued: u64| serde_json::json!({ "format": 1, "kind": "plugins", "issued": issued, "plugins": [] });
        let fresh = |issued: u64, registry: &str| catalog_fresh(&cat(issued), "plugins", "URL", registry, true, Some(&record), NOW);
        // The first is taken and kept, in a folder made for it.
        assert_eq!(fresh(NOW - DAY, "https://r.example"), Ok(vec![]));
        assert_eq!(std::fs::read_to_string(&record).unwrap(), format!("plugins {} https://r.example\n", NOW - DAY));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&record).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(record.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // The same again: taken, and nothing written (the file is as it was, by its time too).
        let before = std::fs::metadata(&record).unwrap().modified().unwrap();
        assert_eq!(fresh(NOW - DAY, "https://r.example"), Ok(vec![]));
        assert_eq!(std::fs::metadata(&record).unwrap().modified().unwrap(), before);
        // One second older: refused, with both times and the way back; the record is as it was.
        let e = fresh(NOW - DAY - 1, "https://r.example").unwrap_err();
        assert!(e.starts_with("URL: this catalog was signed on 2026-12-14 08:30 UTC, and one signed on 2026-12-14 08:31 UTC was read from this registry before: an old copy is being served"), "{}", e);
        assert!(e.ends_with(&format!("; if the registry did go back, remove its line from {}", record.display())), "{}", e);
        assert!(fresh(0, "https://r.example").unwrap_err().contains("signed on 1970-01-01 00:00 UTC, and one"));
        assert_eq!(std::fs::read_to_string(&record).unwrap(), format!("plugins {} https://r.example\n", NOW - DAY));
        // One second newer: taken, and it is the newest now.
        assert_eq!(fresh(NOW - DAY + 1, "https://r.example"), Ok(vec![]));
        assert_eq!(fresh(NOW - DAY, "https://r.example").unwrap_err().contains("an old copy"), true);
        // Another registry, one whose name only starts alike or has spaces in it, and another
        // kind from the same registry: each has its own.
        assert_eq!(fresh(5, "https://r.example.org"), Ok(vec![format!("warning: the catalog at https://r.example.org was signed {} days ago (1970-01-01 00:00 UTC): a registry signs its catalog anew within 30 days, so this may be an old copy, without a plugin's latest fix", NOW / DAY)]));
        assert_eq!(fresh(NOW, "https://r.example/a b  c"), Ok(vec![]));
        assert!(fresh(NOW - 1, "https://r.example/a b  c").is_err());
        assert_eq!(fresh(NOW - 1, "https://r.example/a b"), Ok(vec![]));
        let vendors = serde_json::json!({ "format": 1, "kind": "vendors", "issued": 7 });
        assert_eq!(catalog_fresh(&vendors, "vendors", "URL", "https://r.example", true, Some(&record), 7), Ok(vec![]));
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            format!("plugins {} https://r.example\nplugins 5 https://r.example.org\nplugins {} https://r.example/a b  c\nplugins {} https://r.example/a b\nvendors 7 https://r.example\n", NOW - DAY + 1, NOW, NOW - 1)
        );
        // No record to keep it in: every one is taken, and nothing is written anywhere.
        let none = |issued: u64| catalog_fresh(&cat(issued), "plugins", "URL", "https://r.example", true, None, NOW);
        assert_eq!((none(NOW), none(NOW - DAY)), (Ok(vec![]), Ok(vec![])));
        // A registry's name that is no line is not written.
        assert_eq!(fresh(NOW, "https://r.example\nplugins 9 https://other"), Ok(vec![]));
        assert_eq!(fresh(NOW, "https://r.example\r"), Ok(vec![]));
        assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), 5);
        // Lines that are not the record's are passed over, and the last line for a registry counts.
        std::fs::write(&record, "\n\nplugins\nplugins x https://q.example\nplugins 10\nvendors 99 https://q.example\nplugins 20 https://q.example\nplugins 30 https://q.example\n 40 https://q.example\n").unwrap();
        assert!(fresh(29, "https://q.example").unwrap_err().contains("an old copy"));
        assert!(fresh(30, "https://q.example").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // What a signed catalog must say of itself, and what is said of one that is old.
    #[test]
    fn q2032_a_catalog_says_what_it_is_and_when_it_was_signed() {
        let dir = record_dir("says");
        let record = dir.join("catalogs.txt");
        let ask = |j: serde_json::Value, must: bool, record: Option<&std::path::Path>| catalog_fresh(&j, "plugins", "URL", "https://r.example", must, record, NOW);
        // Its kind: the one asked for; none only where it need not say; another, or no text, never.
        assert_eq!(ask(serde_json::json!({ "kind": "plugins", "issued": NOW }), true, None), Ok(vec![]));
        assert_eq!(ask(serde_json::json!({ "issued": NOW }), false, None), Ok(vec![]));
        assert_eq!(ask(serde_json::json!({ "issued": NOW }), true, None).unwrap_err(), "URL: the catalog does not say what it is (`kind`), as Quillo's own has since 0.9.4: an old copy of it is being served");
        for must in [true, false] {
            assert_eq!(ask(serde_json::json!({ "kind": "vendors", "issued": NOW }), must, None).unwrap_err(), "URL: signed as \"vendors\", not as a catalog of plugins: it is another file the same keys signed");
            for (kind, shown) in [(serde_json::json!("Plugins"), "\"Plugins\""), (serde_json::json!("plugins "), "\"plugins \""), (serde_json::json!(""), "\"\""), (serde_json::json!(1), "1"), (serde_json::json!(["plugins"]), "[\"plugins\"]"), (serde_json::json!(false), "false"), (serde_json::json!("p".repeat(60)), &format!("\"{}...", "p".repeat(39)))] {
                assert_eq!(ask(serde_json::json!({ "kind": kind, "issued": NOW }), must, None).unwrap_err(), format!("URL: signed as {}, not as a catalog of plugins: it is another file the same keys signed", shown));
            }
        }
        // Its issue time: whole seconds, and nothing else.
        for (issued, shown) in [(serde_json::json!("1797323460"), "\"1797323460\""), (serde_json::json!(-1), "-1"), (serde_json::json!(1.5), "1.5"), (serde_json::json!(true), "true"), (serde_json::json!([NOW]), "[1797323460]"), (serde_json::json!(""), "\"\"")] {
            for must in [true, false] {
                assert_eq!(ask(serde_json::json!({ "kind": "plugins", "issued": issued }), must, Some(&record)).unwrap_err(), format!("URL: the catalog's issue time (`issued`) is {}, not a time in seconds", shown));
            }
        }
        // None: refused of Quillo's own; of another's said, until that registry has had one.
        assert_eq!(ask(serde_json::json!({ "kind": "plugins" }), true, Some(&record)).unwrap_err(), "URL: the catalog carries no issue time (`issued`), as Quillo's own has since 0.9.4: an old copy of it is being served");
        let note = vec!["note: the catalog at https://r.example carries no issue time (`issued`), so an old copy of it cannot be told from today's".to_string()];
        assert_eq!(ask(serde_json::json!({ "kind": "plugins" }), false, Some(&record)), Ok(note.clone()));
        assert_eq!(ask(serde_json::json!({ "plugins": [] }), false, None), Ok(note.clone()));
        assert!(!dir.exists(), "nothing is kept of a catalog with no time");
        assert_eq!(ask(serde_json::json!({ "issued": NOW }), false, Some(&record)), Ok(vec![]));
        assert_eq!(
            ask(serde_json::json!({ "kind": "plugins" }), false, Some(&record)).unwrap_err(),
            format!("URL: the catalog carries no issue time (`issued`), and one signed on 2026-12-15 08:31 UTC was read from this registry before: an old copy of it is being served; if the registry did go back, remove its line from {}", record.display())
        );
        assert_eq!(ask(serde_json::json!({ "kind": "plugins" }), false, None), Ok(note));
        // Its age: 30 days to the second is not said, a second more is; one from a clock ahead
        // of this one is taken as new.
        let aged = |age: u64| ask(serde_json::json!({ "kind": "plugins", "issued": NOW - age }), true, None).unwrap();
        assert_eq!((aged(0), aged(29 * DAY), aged(CATALOG_AGE_SAID)), (vec![], vec![], vec![]));
        assert_eq!(aged(CATALOG_AGE_SAID + 1), ["warning: the catalog at https://r.example was signed 30 days ago (2026-11-15 08:30 UTC): a registry signs its catalog anew within 30 days, so this may be an old copy, without a plugin's latest fix"]);
        assert!(aged(400 * DAY)[0].contains("was signed 400 days ago (2025-11-10 08:31 UTC)"), "{:?}", aged(400 * DAY));
        assert_eq!(ask(serde_json::json!({ "kind": "plugins", "issued": NOW + 400 * DAY }), true, None), Ok(vec![]));
        assert_eq!(ask(serde_json::json!({ "kind": "plugins", "issued": u64::MAX }), true, None), Ok(vec![]));
        // Old and older than the newest read: refused, which is the stronger of the two.
        assert!(ask(serde_json::json!({ "kind": "plugins", "issued": NOW - 400 * DAY }), true, Some(&record)).unwrap_err().contains("an old copy is being served"));
        assert_eq!((when(951_782_399), when(951_782_400)), ("2000-02-28 23:59 UTC".to_string(), "2000-02-29 00:00 UTC".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The record keeps the last 200 registries, and is neither read nor written where it is not
    // this user's alone.
    #[test]
    fn q2032_the_record_is_this_users_alone_and_bounded() {
        let dir = record_dir("record");
        let record = dir.join("catalogs.txt");
        for n in 0..RECORD_KEPT as u64 + 3 {
            record_put(&record, "plugins", &format!("https://r{}.example", n), n + 1);
        }
        let text = std::fs::read_to_string(&record).unwrap();
        assert_eq!(text.lines().count(), RECORD_KEPT);
        assert_eq!((record_get(&record, "plugins", "https://r0.example"), record_get(&record, "plugins", "https://r2.example"), record_get(&record, "plugins", "https://r3.example"), record_get(&record, "plugins", "https://r202.example")), (None, None, Some(4), Some(203)));
        // One read again moves to the end and is not counted twice.
        record_put(&record, "plugins", "https://r3.example", 500);
        assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), RECORD_KEPT);
        assert_eq!((record_get(&record, "plugins", "https://r3.example"), record_get(&record, "plugins", "https://r4.example"), record_get(&record, "vendors", "https://r4.example"), record_get(&record, "plugins", "https://r4.exampl")), (Some(500), Some(5), None, None));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no part file is left");
        // No record: nothing read. A path with no folder above it: nothing written.
        assert_eq!(record_get(&dir.join("none.txt"), "plugins", "https://r3.example"), None);
        record_put(std::path::Path::new("/"), "plugins", "https://r3.example", 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // The record a link to another file: not read, not written through.
            let aside = dir.join("aside.txt");
            std::fs::write(&aside, "plugins 900 https://r3.example\n").unwrap();
            let linked = record_dir("linked");
            std::fs::create_dir_all(&linked).unwrap();
            std::fs::set_permissions(&linked, std::fs::Permissions::from_mode(0o700)).unwrap();
            let link = linked.join("catalogs.txt");
            std::os::unix::fs::symlink(&aside, &link).unwrap();
            assert_eq!(record_get(&link, "plugins", "https://r3.example"), None);
            record_put(&link, "plugins", "https://r3.example", 901);
            assert_eq!(std::fs::read_to_string(&aside).unwrap(), "plugins 900 https://r3.example\n");
            assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            // And so a catalog is taken as where there is no record.
            assert_eq!(catalog_fresh(&serde_json::json!({ "kind": "plugins", "issued": 1 }), "plugins", "URL", "https://r3.example", true, Some(&link), 1), Ok(vec![]));
            // A file others may write: not read. A folder others may write: nothing written.
            std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o666)).unwrap();
            assert_eq!(record_get(&record, "plugins", "https://r3.example"), None);
            record_put(&record, "plugins", "https://r3.example", 501);
            std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(record_get(&record, "plugins", "https://r3.example"), Some(500));
            let open = record_dir("open");
            std::fs::create_dir_all(&open).unwrap();
            std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
            record_put(&open.join("catalogs.txt"), "plugins", "https://r3.example", 1);
            assert_eq!(std::fs::read_dir(&open).unwrap().count(), 0);
            // A folder that cannot be made (a file is in its place): the install goes on.
            record_put(&aside.join("under").join("catalogs.txt"), "plugins", "https://r3.example", 1);
            // A record that cannot be renamed into place (a folder has its name): no part file left.
            let taken = record_dir("taken");
            std::fs::create_dir_all(taken.join("catalogs.txt").join("in")).unwrap();
            std::fs::set_permissions(&taken, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::set_permissions(taken.join("catalogs.txt"), std::fs::Permissions::from_mode(0o700)).unwrap();
            record_put(&taken.join("catalogs.txt"), "plugins", "https://r3.example", 1);
            assert_eq!(std::fs::read_dir(&taken).unwrap().count(), 1, "no part file is left");
            for d in [linked, open, taken] {
                let _ = std::fs::remove_dir_all(d);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Where the record is: the user's cache folder, by the environment's own order; and a key
    // of Quillo's own among those given.
    #[test]
    fn q2032_the_record_is_in_the_users_cache_folder() {
        use std::path::PathBuf;
        let env = |set: &'static [(&'static str, &'static str)]| move |k: &str| set.iter().find(|(n, _)| *n == k).map(|(_, v)| PathBuf::from(v));
        assert_eq!(user_cache(&env(&[("XDG_CACHE_HOME", "/x"), ("HOME", "/h"), ("LOCALAPPDATA", "/l")])), Some(PathBuf::from("/x").join("quillo")));
        assert_eq!(user_cache(&env(&[("HOME", "/h"), ("LOCALAPPDATA", "/l")])), Some(PathBuf::from("/h").join(".cache").join("quillo")));
        assert_eq!(user_cache(&env(&[("LOCALAPPDATA", "/l")])), Some(PathBuf::from("/l").join("quillo")));
        assert_eq!(user_cache(&env(&[("USERPROFILE", "/u")])), None);
        // A registry on this machine keeps none, unless the tests' folder is named.
        if std::env::var_os("QUILLO_CATALOG_RECORD_DIR").is_none() {
            assert_eq!(catalog_record(true), None);
            // Another registry's is in the user's cache, where this run has one.
            let real = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
            let there = catalog_record(false);
            assert_eq!(there.is_some(), user_cache(&real).is_some());
            assert!(there.is_none_or(|p| p.is_absolute() && p.ends_with(std::path::Path::new("quillo").join("catalogs.txt"))));
        }
        let quillos = Keys::quillos();
        assert!(quillos.has_quillos());
        assert!(Keys { ed25519: quillos.ed25519.clone(), mldsa65: vec![] }.has_quillos());
        assert!(Keys { ed25519: vec![vec![7; 32], quillos.ed25519[0].clone()], mldsa65: vec![] }.has_quillos());
        assert!(!Keys { ed25519: vec![vec![7; 32]], mldsa65: quillos.mldsa65.clone() }.has_quillos());
        assert!(!Keys { ed25519: vec![], mldsa65: vec![] }.has_quillos());
    }
}
