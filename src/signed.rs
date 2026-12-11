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
//! A signature is the scheme's own over the file's bytes as they are, written as base64url or
//! base64 text: `FILE.sig` is Ed25519's, `FILE.mldsa.sig` is ML-DSA-65's.

/// Ed25519 public keys Quillo's own files are signed with: 32 bytes, base64url. One key pair
/// per scheme signs both the catalog and the releases (the user's decision 2 on FEEDBACK117).
const ED25519_KEYS: &[&str] = &["gzuIv_3Ps2XytMlCikqoed1Glx270fYjXQEAFB4GcgM"];
/// ML-DSA-65 public keys of the same: 1952 bytes, base64url.
const MLDSA65_KEYS: &[&str] = &[include_str!("keys/quillo-mldsa65.pub")];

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
    /// Quillo's own, built in: both schemes.
    pub fn quillos() -> Keys {
        let raw = |keys: &[&str]| keys.iter().map(|k| crate::crypto::unb64url(k.trim()).expect("a built-in key is base64url")).collect();
        Keys { ed25519: raw(ED25519_KEYS), mldsa65: raw(MLDSA65_KEYS) }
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
}
