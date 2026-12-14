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
        let p = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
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
/// requiring post-quantum, whose groups TLS 1.2 does not have.
pub fn min13() -> bool {
    MIN13_SAID.load(std::sync::atomic::Ordering::Relaxed) || crate::policy::get().run.tls_min13 || crate::policy::secure() || pq_required()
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

/// The provider of this process's HTTPS doors: `provider()`, or with `--post-quantum require`
/// one whose only key-exchange groups are the hybrid ones, so no handshake ends on a
/// classical group whatever the client lists first.
pub fn server_provider() -> Arc<rustls::crypto::CryptoProvider> {
    if !pq_required() {
        return provider();
    }
    static P: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    P.get_or_init(|| {
        let mut p = (*provider()).clone();
        p.kx_groups.retain(|g| is_hybrid(g.name()));
        Arc::new(p)
    })
    .clone()
}

/// A group that holds against a quantum computer recording today: a hybrid with ML-KEM.
pub fn is_hybrid(g: rustls::NamedGroup) -> bool {
    matches!(g, rustls::NamedGroup::X25519MLKEM768 | rustls::NamedGroup::secp256r1MLKEM768 | rustls::NamedGroup::MLKEM768 | rustls::NamedGroup::MLKEM1024)
}

/// The key-exchange groups offered and taken, by name, in order (for a test and `--describe`).
pub fn groups() -> Vec<String> {
    provider().kx_groups.iter().map(|g| format!("{:?}", g.name())).collect()
}
