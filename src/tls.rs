//! The one TLS provider of every door, in and out (FEEDBACK117.md, Q-1870 and Q-1871; branch
//! feedback117): aws-lc-rs, whose key exchange lists the hybrid `X25519MLKEM768` first and keeps
//! X25519 and the NIST curves for a peer that does not know it. ring, which rustls used before,
//! has no post-quantum key exchange; it stays in the build for what Quillo signs and hashes
//! itself, and for crates that name it.

use std::sync::{Arc, OnceLock};

/// The provider, made once. The first call also names it the process's own, for a crate that
/// asks rustls for "the default" (mysql_async does): with two providers compiled in, rustls
/// has none until one is named, and stops the process where it is asked.
pub fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    static P: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    P.get_or_init(|| {
        let mut p = rustls::crypto::aws_lc_rs::default_provider();
        // The groups a call out offers, written out: the hybrid, then X25519 and the NIST
        // curves, a key share for the first two. It was rustls's own default list until
        // 0.23.49 moved P-384 to second place, which sends a P-384 share with every call and
        // settles a server that has both on P-384 (FEEDBACK125.md, Q-2037; branch
        // feedback123-130; the user's decision of 2026-12-15: calls out offer what they did).
        {
            use rustls::crypto::aws_lc_rs::kx_group as kx;
            p.kx_groups = vec![kx::X25519MLKEM768, kx::X25519, kx::SECP256R1, kx::SECP384R1];
        }
        let p = Arc::new(p);
        // Named already by an embedder of the library: theirs stays the process's, ours is
        // still what Quillo's own configurations are given.
        let _ = rustls::crypto::CryptoProvider::install_default((*p).clone());
        p
    })
    .clone()
}

/// The client configuration of a call that names no certificate of its own: the bundled roots
/// (as ureq's own default has), this provider. Given to every `ureq` agent, which would
/// otherwise build its own with ring and offer no post-quantum key exchange.
pub fn client() -> Arc<rustls::ClientConfig> {
    static C: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    C.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .expect("the provider has the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(config)
    })
    .clone()
}

/// A new `ureq` agent builder with `client()` as its TLS.
pub fn agent() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().tls_config(client())
}

/// The mode of the file at `p` where users of this machine other than its owner can read it,
/// for a file that holds a secret (a private key, the env file): a start with one of mode 644
/// said nothing (FEEDBACK125.md, Q-2035; branch feedback123-130). PostgreSQL's rule for a key
/// file: no access for the group or for others; root's may be read by its group (0640, as
/// Debian keeps keys: `root:ssl-cert`). The file a link names is the one judged, as it is the
/// one read. `None` where it cannot be asked: no such file, or a system with no such modes.
pub fn read_by_others(p: &std::path::Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(p).ok()?;
        let mode = m.mode() & 0o777;
        let beyond = if m.uid() == 0 { 0o037 } else { 0o077 };
        (mode & beyond != 0).then_some(mode)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        None
    }
}

/// What is said of a secret file others can read (`read_by_others`), after its name.
pub fn read_by_others_words(p: &std::path::Path, mode: u32) -> String {
    format!("other users of this machine can read it (mode {:03o}); `chmod 600 {}` keeps it to its owner", mode, p.display())
}

/// A database's client key (`sslkey`, `ssl_key`) that others can read: said once for each file,
/// and refused under `--secure`, as libpq refuses one always (FEEDBACK125.md, Q-2035; branch
/// feedback123-130).
pub fn db_key_private(option: &str, path: &str) -> Result<(), String> {
    let p = std::path::Path::new(path);
    let Some(mode) = read_by_others(p) else { return Ok(()) };
    let words = read_by_others_words(p, mode);
    if crate::policy::secure() {
        return Err(format!("{} {}: {} (refused under {})", option, path, words, crate::policy::secure_from()));
    }
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|s| s == path) {
        said.push(path.to_string());
        eprintln!("quillo: {} {}: {} (refused under --secure)", option, path, words);
    }
    Ok(())
}

/// `--tls-min 1.3` and `--post-quantum require` on the command line (FEEDBACK117.md, Q-1872;
/// branch feedback117).
static MIN13_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PQ_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--tls-min 1.3` was given: for this process, as `[run] tls_min = "1.3"` is for every start.
pub fn say_min13() {
    MIN13_SAID.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// `--post-quantum require` was given, as `[run] post_quantum = "require"` is for every start.
pub fn say_pq_required() {
    PQ_SAID.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this process's HTTPS doors take a hybrid post-quantum key exchange only: a client
/// that offers none is refused in the handshake (FEEDBACK117.md, Q-1872; branch feedback117).
pub fn pq_required() -> bool {
    PQ_SAID.load(std::sync::atomic::Ordering::Relaxed) || crate::policy::get().run.pq_required
}

/// Whether this process's HTTPS doors refuse TLS 1.2: said by `--tls-min 1.3`, by the policy,
/// by `--secure` (the user's decision 3 on FEEDBACK117: `--secure` requires TLS 1.3 and prefers
/// the post-quantum key exchange, which is the default order, without requiring it), and by
/// requiring post-quantum, whose groups TLS 1.2 does not have, be it by the option or by a
/// policy that names no other group.
pub fn min13() -> bool {
    MIN13_SAID.load(std::sync::atomic::Ordering::Relaxed) || crate::policy::get().run.tls_min13 || crate::policy::secure() || pq_required() || only_post_quantum_named()
}

/// Whether the policy's `[run] tls_groups` names post-quantum groups alone: TLS 1.2 has none
/// of them, so a door that offered it could never finish its handshake (FEEDBACK125.md,
/// Q-2037; branch feedback123-130).
fn only_post_quantum_named() -> bool {
    crate::policy::get().run.tls_groups.as_ref().is_some_and(|l| l.iter().all(|n| is_post_quantum_name(n)))
}

/// The protocol versions an HTTPS door of this process takes.
pub fn server_versions() -> &'static [&'static rustls::SupportedProtocolVersion] {
    static ONLY13: [&rustls::SupportedProtocolVersion; 1] = [&rustls::version::TLS13];
    if min13() {
        &ONLY13
    } else {
        rustls::DEFAULT_VERSIONS
    }
}

/// A key-exchange group, as rustls has it.
type Kx = &'static dyn rustls::crypto::SupportedKxGroup;

/// The key-exchange groups a door of this process can take (FEEDBACK125.md, Q-2037; branch
/// feedback123-130): the name `request.tls` and the metrics give each, other names it is
/// written by (OpenSSL's), and the group. The hybrid every browser offers, then the provider's
/// other post-quantum groups, which its own default list leaves out, then the classical ones.
/// Before, a door took the provider's default list: a client held to ML-KEM-1024 or to a
/// hybrid on a NIST curve was refused under `--post-quantum require` and settled on a
/// classical curve without it.
///
/// The last field is true for a group a door takes only where a policy names it: the two on
/// P-384 (the user's decision of 2026-12-15, with the move to rustls 0.23.49, which has
/// `secp384r1MLKEM1024` and whose server settles on the strongest group a client lists, not
/// its first). P-384 costs a server 2.3 times the work of X25519, and with it in the list
/// every client without post-quantum that also lists it (curl, Python, Go, Java) would be
/// moved to it, after one more round trip, for nothing against a recording.
static KNOWN: [(&str, &[&str], Kx, bool); 8] = {
    use rustls::crypto::aws_lc_rs::kx_group as kx;
    [
        ("X25519MLKEM768", &[], kx::X25519MLKEM768, false),
        ("secp256r1MLKEM768", &[], kx::SECP256R1MLKEM768, false),
        ("secp384r1MLKEM1024", &[], kx::SECP384R1MLKEM1024, true),
        ("MLKEM1024", &[], kx::MLKEM1024, false),
        ("MLKEM768", &[], kx::MLKEM768, false),
        ("X25519", &[], kx::X25519, false),
        ("secp256r1", &["P-256", "prime256v1"], kx::SECP256R1, false),
        ("secp384r1", &["P-384"], kx::SECP384R1, true),
    ]
};

/// The name Quillo gives the group written `said` (a policy's `[run] tls_groups`): its own
/// names and OpenSSL's, in any case (`SecP256r1MLKEM768`, `p-256`). `None` for any other.
pub fn group_named(said: &str) -> Option<&'static str> {
    KNOWN.iter().find(|(name, also, ..)| name.eq_ignore_ascii_case(said) || also.iter().any(|a| a.eq_ignore_ascii_case(said))).map(|k| k.0)
}

/// Every group `group_named` knows, in the order a door lists them.
pub fn group_names() -> Vec<&'static str> {
    KNOWN.iter().map(|k| k.0).collect()
}

/// Whether the group named `name` (one of `group_names`) is post-quantum.
pub fn is_post_quantum_name(name: &str) -> bool {
    KNOWN.iter().any(|(n, _, g, _)| *n == name && is_post_quantum(g.name()))
}

/// The groups this process's HTTPS doors take: every one known but the two on P-384, or those
/// the policy's `[run] tls_groups` names, which may be those two; and of them, with
/// `--post-quantum require`, the post-quantum ones. Which of them a handshake ends on: a
/// post-quantum one if the client lists any here (its first such), else the first in its list
/// that is here, or P-384 before the other curves where a policy named it (rustls's ranking
/// since 0.23.49; before, the client's first whatever it was: FEEDBACK125.md, Q-2038). With
/// none left no door can open, and the start says why.
pub fn server_groups() -> Result<Vec<&'static str>, String> {
    let policy = crate::policy::get();
    let named = policy.run.tls_groups.as_deref();
    let required = pq_required();
    // The one case with none left, as `policy::add_layer` says it of a policy alone.
    if let Some(why) = policy.no_group_left().filter(|_| required) {
        return Err(why);
    }
    let groups = KNOWN.iter().filter(|k| named.map_or(!k.3, |l| l.contains(&k.0)) && (!required || is_post_quantum(k.2.name()))).map(|k| k.0).collect();
    Ok(groups)
}

/// The provider of this process's HTTPS doors: `provider()` with `server_groups()` as its key
/// exchange, so no handshake ends on a group the start did not allow, whatever the client
/// lists first. Calls out keep `provider()`: what a door takes is no reason to offer more.
pub fn server_provider() -> Result<Arc<rustls::crypto::CryptoProvider>, String> {
    // Made at each call, which is once for each listener: the options are read, and a
    // certificate tried, before the policy is, so one kept from the first call would be the
    // start's without its policy.
    let names = server_groups()?;
    let mut p = (*provider()).clone();
    p.kx_groups = KNOWN.iter().filter(|k| names.contains(&k.0)).map(|k| k.2).collect();
    Ok(Arc::new(p))
}

/// A group that holds against a quantum computer recording today: ML-KEM, alone or in a hybrid
/// with a classical curve.
pub fn is_post_quantum(g: rustls::NamedGroup) -> bool {
    matches!(g, rustls::NamedGroup::X25519MLKEM768 | rustls::NamedGroup::secp256r1MLKEM768 | rustls::NamedGroup::secp384r1MLKEM1024 | rustls::NamedGroup::MLKEM768 | rustls::NamedGroup::MLKEM1024)
}

/// The key-exchange groups offered and taken, by name, in order (for a test and `--describe`).
pub fn groups() -> Vec<String> {
    provider().kx_groups.iter().map(|g| format!("{:?}", g.name())).collect()
}
