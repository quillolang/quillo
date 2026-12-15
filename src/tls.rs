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

/// What a call out's handshake may settle on (FEEDBACK125.md, Q-2033; branch feedback123-130;
/// the user's decision of 2026-12-15: per-call `tls_min` and `post_quantum`, and `--secure`
/// sets TLS 1.3 outbound). A door could be held (`--tls-min 1.3`, `--post-quantum require`);
/// a call out took whatever its peer had, TLS 1.2 on a classical curve under `--secure` too.
/// It is held in the handshake itself: a version or a group that is not offered cannot be
/// settled on, whatever the peer answers.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Floor {
    /// TLS 1.3 alone is offered.
    pub min13: bool,
    /// The post-quantum key exchanges alone are offered (TLS 1.3 then, which alone has them).
    pub pq: bool,
}

impl Floor {
    /// The floor of a call that says none: TLS 1.3 under `--secure`, as its doors have. The
    /// post-quantum key exchange is offered first and not required, as at the doors (the
    /// user's decision 3 on FEEDBACK117).
    pub fn of_run() -> Floor {
        Floor { min13: crate::policy::secure(), pq: false }
    }

    /// The floor of a call that said `tls_min` (`Some(true)`: "1.3", `Some(false)`: "1.2",
    /// which lets one named old server in under `--secure`) and `post_quantum: "require"`.
    pub fn said(min13: Option<bool>, pq: bool) -> Floor {
        Floor { min13: pq || min13.unwrap_or_else(crate::policy::secure), pq }
    }

    /// The protocol versions offered.
    pub fn versions(self) -> &'static [&'static rustls::SupportedProtocolVersion] {
        if self.min13 || self.pq {
            &ONLY13
        } else {
            rustls::DEFAULT_VERSIONS
        }
    }

    /// The provider: `provider()`, or with `pq` one that offers the post-quantum groups alone,
    /// every one known (a peer held to ML-KEM-1024 or to a hybrid on a NIST curve is reached
    /// too), the hybrid on X25519 first, whose key share goes with the first message.
    pub fn provider(self) -> Arc<rustls::crypto::CryptoProvider> {
        if !self.pq {
            return provider();
        }
        static PQ: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
        PQ.get_or_init(|| {
            let mut p = (*provider()).clone();
            p.kx_groups = KNOWN.iter().filter(|k| is_post_quantum(k.2.name())).map(|k| k.2).collect();
            Arc::new(p)
        })
        .clone()
    }

    /// What a handshake's failure `e` means under this floor, for the call's error: a peer
    /// with TLS 1.2 alone ends a handshake that offers 1.3 alone with the alert
    /// `protocol_version`, and one with no post-quantum group ends it with
    /// `handshake_failure` (or, rustls's own doors, says that no group is shared). `from`:
    /// what set the floor, as the program or the operator wrote it; `way_in`: where it was
    /// the run's (`--secure`), how the call or the URL names a server with TLS 1.2 to let it
    /// in (`WAY_IN_CALL`, `WAY_IN_URL`), else nothing.
    pub fn refusal(self, e: &str, from: &str, way_in: &str) -> Option<String> {
        if self.min13 && (e.contains("ProtocolVersion") || e.contains("protocol version")) {
            return Some(no_tls13(from, way_in));
        }
        if self.pq && (e.contains("HandshakeFailure") || e.contains("handshake failure") || e.contains("no kx group overlap") || e.contains("NoKxGroupsInCommon")) {
            return Some(format!("the server ended the handshake, and {} offers post-quantum key exchange alone: the server has none of ML-KEM's groups, or none of what else was offered", from));
        }
        None
    }
}

static ONLY13: [&rustls::SupportedProtocolVersion; 1] = [&rustls::version::TLS13];

/// What is said of a server with TLS 1.2 alone that a floor refused (`Floor::refusal`, and
/// the MySQL driver's check after its own handshake).
pub fn no_tls13(from: &str, way_in: &str) -> String {
    format!("the server has no TLS 1.3, and {} takes nothing older{}", from, way_in)
}

/// The way under `--secure`'s floor for one server, as an `http.*` call and as a database's
/// URL say it.
pub const WAY_IN_CALL: &str = "; `tls_min: \"1.2\"` on the call lets this one server in";
pub const WAY_IN_URL: &str = "; `tls_min=1.2` in the database's URL lets this server in";

/// The client configuration of a call that names no certificate of its own: the bundled roots
/// (as ureq's own default has), this provider. Given to every `ureq` agent, which would
/// otherwise build its own with ring and offer no post-quantum key exchange. Under the run's
/// floor (`Floor::of_run`): Quillo's own calls too (between services, push, an install) are
/// on TLS 1.3 under `--secure`.
pub fn client() -> Arc<rustls::ClientConfig> {
    client_for(Floor::of_run())
}

/// `client()` under `floor`, each made once.
pub fn client_for(floor: Floor) -> Arc<rustls::ClientConfig> {
    static C: [OnceLock<Arc<rustls::ClientConfig>>; 4] = [OnceLock::new(), OnceLock::new(), OnceLock::new(), OnceLock::new()];
    C[usize::from(floor.min13) | usize::from(floor.pq) << 1]
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = rustls::ClientConfig::builder_with_provider(floor.provider())
                .with_protocol_versions(floor.versions())
                .expect("the provider has the protocol versions offered")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

/// A new `ureq` agent builder with `client()` as its TLS, each handshake seen (`Seen`).
pub fn agent() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().tls_connector(seen(client()))
}

/// `agent()` for a call that says its own floor (`http.*`'s `tls_min` and `post_quantum`).
pub fn agent_for(floor: Floor) -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().tls_connector(seen(client_for(floor)))
}

/// `config` as a connector that sees what each handshake settles on.
pub fn seen(config: Arc<rustls::ClientConfig>) -> Arc<Seen> {
    Arc::new(Seen(config))
}

/// A call out's TLS, made as `ureq` makes it and seen: what each handshake settled on is
/// counted (`quillo_tls_client_handshakes_total`) and kept for the connection, so that an
/// `http.*` answer says it (`tls`). The inbound side could be seen and held (`request.tls`,
/// the handshake counter, `--tls-min`); a call out settled on whatever the peer offered,
/// down to TLS 1.2 with a classical curve, and nothing said so (FEEDBACK125.md, Q-2033;
/// branch feedback123-130).
pub struct Seen(Arc<rustls::ClientConfig>);

type Link = (std::net::SocketAddr, std::net::SocketAddr);

/// What the handshake of each open connection settled on (`server::tls_said`), by its two
/// addresses: an answer names the connection it came over by them.
fn links() -> std::sync::MutexGuard<'static, std::collections::HashMap<Link, &'static str, crate::value::BuildFx>> {
    static LINKS: OnceLock<std::sync::Mutex<std::collections::HashMap<Link, &'static str, crate::value::BuildFx>>> = OnceLock::new();
    LINKS.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

thread_local! {
    /// The handshake this thread's call made, if it made one: a connection the peer closes
    /// with its answer is gone, and forgotten, by the time the answer is looked at.
    static MADE: std::cell::Cell<Option<(Link, &'static str)>> = const { std::cell::Cell::new(None) };
}

/// A call of this thread starts: the handshake its last call made is no longer its own.
pub fn call_starts() {
    MADE.set(None);
}

/// What the TLS of the connection between `local` and `remote` settled on: `https`, the
/// version, the group, the suite. None for a connection that is not TLS, or not one of
/// `Seen`'s. An open connection's, or the one this thread's call made (`call_starts`).
pub fn link_said(local: std::net::SocketAddr, remote: std::net::SocketAddr) -> Option<&'static str> {
    let open = links().get(&(local, remote)).copied();
    open.or_else(|| MADE.get().filter(|(at, _)| *at == (local, remote)).map(|(_, mark)| mark))
}

/// A handshake a call out made ended with `mark`: counted.
pub fn client_handshake(mark: &'static str) -> &'static str {
    crate::metrics::tls_client_handshake(mark);
    mark
}

impl ureq::TlsConnector for Seen {
    fn connect(&self, dns_name: &str, mut io: Box<dyn ureq::ReadWrite>) -> Result<Box<dyn ureq::ReadWrite>, ureq::Error> {
        // As `ureq`'s own connector does, step for step. Where a step fails the error is
        // `ureq`'s to make (its kinds cannot be made outside it, and a call between services
        // is sent again by the kind): its own connector is asked, and fails the same way.
        let bare = dns_name.strip_prefix('[').and_then(|n| n.strip_suffix(']')).unwrap_or(dns_name);
        let conn = rustls::pki_types::ServerName::try_from(bare).ok().and_then(|name| rustls::ClientConnection::new(self.0.clone(), name.to_owned()).ok());
        let Some(mut conn) = conn else { return ureq::TlsConnector::connect(&self.0, dns_name, io) };
        if let Err(e) = conn.complete_io(&mut io) {
            return ureq::TlsConnector::connect(&self.0, dns_name, Box::new(Failed(std::sync::Mutex::new(Some(e)))));
        }
        let mark = client_handshake(crate::server::tls_said(&conn));
        let at = io.socket().and_then(|s| Some((s.local_addr().ok()?, s.peer_addr().ok()?)));
        if let Some(at) = at {
            links().insert(at, mark);
            MADE.set(Some((at, mark)));
        }
        Ok(Box::new(SeenStream { tls: rustls::StreamOwned::new(conn, io), at }))
    }
}

/// A connection `Seen` made: forgotten when it is closed.
struct SeenStream {
    tls: rustls::StreamOwned<rustls::ClientConnection, Box<dyn ureq::ReadWrite>>,
    at: Option<Link>,
}

impl Drop for SeenStream {
    fn drop(&mut self) {
        if let Some(at) = self.at {
            links().remove(&at);
        }
    }
}

impl std::fmt::Debug for SeenStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SeenStream")
    }
}

impl ureq::ReadWrite for SeenStream {
    fn socket(&self) -> Option<&std::net::TcpStream> {
        self.tls.get_ref().socket()
    }
}

impl std::io::Read for SeenStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.tls.read(buf)
    }
}

impl std::io::Write for SeenStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tls.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.tls.flush()
    }
}

/// A connection that fails with the error a handshake ended on, for `ureq`'s own connector to
/// say it.
#[derive(Debug)]
struct Failed(std::sync::Mutex<Option<std::io::Error>>);

impl Failed {
    fn error(&self) -> std::io::Error {
        let kept = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        kept.unwrap_or_else(|| std::io::Error::other("the TLS handshake failed"))
    }
}

impl ureq::ReadWrite for Failed {
    fn socket(&self) -> Option<&std::net::TcpStream> {
        None
    }
}

impl std::io::Read for Failed {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(self.error())
    }
}

impl std::io::Write for Failed {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(self.error())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(self.error())
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// A TLS server on this machine with a certificate of its own for `localhost`, which
    /// answers each connection `ok` once it has read a line: its port, and a client
    /// configuration that trusts it.
    fn peer() -> (u16, Arc<rustls::ClientConfig>) {
        let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let cert = made.cert.der().clone();
        let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
        let server = rustls::ServerConfig::builder_with_provider(provider()).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert.clone()], key).unwrap();
        let server = Arc::new(server);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut sock in listener.incoming().flatten() {
                let mut conn = rustls::ServerConnection::new(server.clone()).unwrap();
                let mut tls = rustls::Stream::new(&mut conn, &mut sock);
                let mut buf = [0u8; 64];
                if tls.read(&mut buf).is_ok_and(|n| n > 0) {
                    let _ = tls.write_all(b"ok");
                    let _ = tls.flush();
                }
                conn.send_close_notify();
                let _ = conn.complete_io(&mut sock);
            }
        });
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(provider()).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
        (port, Arc::new(client))
    }

    // FEEDBACK125 Q-2033 (branch feedback123-130): the connector sees what a handshake settled
    // on, keeps it for the connection by its two addresses, and forgets it when the connection
    // closes.
    #[test]
    fn q2033_a_connection_is_seen_while_it_is_open() {
        let (port, config) = peer();
        let sock = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let at = (sock.local_addr().unwrap(), sock.peer_addr().unwrap());
        assert_eq!(link_said(at.0, at.1), None, "not before the handshake");
        let mut tls = ureq::TlsConnector::connect(&*seen(config.clone()), "localhost", Box::new(sock)).unwrap();
        assert_eq!(link_said(at.0, at.1), Some("https 1.3 X25519MLKEM768 TLS13_AES_256_GCM_SHA384"));
        // Open, it is said to every thread.
        assert_eq!(std::thread::spawn(move || link_said(at.0, at.1)).join().unwrap().map(|m| m.len()), Some(49));
        // Not by its addresses the other way round, nor by another port.
        assert_eq!(link_said(at.1, at.0), None);
        assert_eq!(link_said(at.0, std::net::SocketAddr::from(([127, 0, 0, 1], 1))), None);
        // It is the connection: what is written is read by the peer, and its answer read here.
        assert_eq!(tls.socket().map(|s| s.peer_addr().unwrap()), Some(at.1));
        tls.write_all(b"hello\n").unwrap();
        tls.flush().unwrap();
        let mut answer = String::new();
        tls.read_to_string(&mut answer).unwrap();
        assert_eq!(answer, "ok");
        assert_eq!(format!("{:?}", tls), "SeenStream");
        assert_eq!(link_said(at.0, at.1).map(|m| m.len()), Some(49), "still, while it is open");
        // Closed, it is still the connection this thread's call made, until its next call starts:
        // a peer that closes with its answer has closed before the answer is looked at.
        drop(tls);
        assert_eq!(link_said(at.0, at.1).map(|m| m.len()), Some(49));
        assert_eq!(link_said(at.1, at.0), None);
        assert_eq!(std::thread::spawn(move || link_said(at.0, at.1)).join().unwrap(), None, "another thread's call did not make it");
        call_starts();
        assert_eq!(link_said(at.0, at.1), None, "forgotten when it is closed");
        // A connection still open when this thread's next call starts is said all the same.
        let sock = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let kept = (sock.local_addr().unwrap(), sock.peer_addr().unwrap());
        let open = ureq::TlsConnector::connect(&*seen(config.clone()), "localhost", Box::new(sock)).unwrap();
        call_starts();
        assert_eq!(link_said(kept.0, kept.1).map(|m| m.len()), Some(49));
        // What two handshakes settled on alike is one text, found again and not made again.
        let again = link_said(kept.0, kept.1).unwrap();
        assert_eq!(again, "https 1.3 X25519MLKEM768 TLS13_AES_256_GCM_SHA384");
        assert!(std::ptr::eq(again, crate::server::tls_mark("1.3", "X25519MLKEM768", "TLS13_AES_256_GCM_SHA384")));
        drop(open);
        assert_eq!(link_said(kept.0, kept.1), None);
        // A second connection is another, with its own addresses; a name in brackets is the
        // address it is.
        let sock = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let second = (sock.local_addr().unwrap(), sock.peer_addr().unwrap());
        // The certificate is for `localhost`: an address is refused, after the name was read.
        let refused = ureq::TlsConnector::connect(&*seen(config), "[::1]", Box::new(sock)).unwrap_err();
        assert_eq!(refused.kind(), ureq::ErrorKind::ConnectionFailed, "{}", refused);
        assert_eq!(link_said(second.0, second.1), None, "nothing is kept of a handshake that failed");
    }

    // What fails is said by `ureq`'s own connector, in its words and by its kind, as before: a
    // call between services is sent again by the kind.
    #[test]
    fn q2033_a_floor_is_the_versions_and_the_groups_offered() {
        // This process's tests run under no `--secure`: the run's floor is none.
        assert_eq!(Floor::of_run(), Floor::default());
        assert_eq!(Floor::said(None, false), Floor::default());
        assert_eq!(Floor::said(Some(false), false), Floor::default());
        assert_eq!(Floor::said(Some(true), false), Floor { min13: true, pq: false });
        // Post-quantum is TLS 1.3's alone, whatever was said of the version.
        assert_eq!(Floor::said(None, true), Floor { min13: true, pq: true });
        assert_eq!(Floor::said(Some(false), true), Floor { min13: true, pq: true });
        let names = |f: Floor| -> Vec<String> { f.provider().kx_groups.iter().map(|g| format!("{:?}", g.name())).collect() };
        let versions = |f: Floor| -> Vec<rustls::ProtocolVersion> { f.versions().iter().map(|v| v.version).collect() };
        // None: what a call offered before, both versions.
        assert_eq!(names(Floor::default()), groups());
        assert_eq!(names(Floor::default()), ["X25519MLKEM768", "X25519", "secp256r1", "secp384r1"]);
        assert_eq!(versions(Floor::default()).len(), 2);
        assert!(versions(Floor::default()).contains(&rustls::ProtocolVersion::TLSv1_2));
        // TLS 1.3: the same groups, one version.
        let min13 = Floor { min13: true, pq: false };
        assert_eq!(names(min13), groups());
        assert_eq!(versions(min13), [rustls::ProtocolVersion::TLSv1_3]);
        // Post-quantum: every such group known, the hybrid on X25519 first, no classical one;
        // and one version, also for a floor written by hand with `min13` left out.
        for pq in [Floor { min13: true, pq: true }, Floor { min13: false, pq: true }] {
            assert_eq!(names(pq), ["X25519MLKEM768", "secp256r1MLKEM768", "secp384r1MLKEM1024", "MLKEM1024", "MLKEM768"]);
            assert!(pq.provider().kx_groups.iter().all(|g| is_post_quantum(g.name())));
            assert_eq!(versions(pq), [rustls::ProtocolVersion::TLSv1_3]);
        }
        // Each floor's client settings are its own, made once.
        let all = [Floor::default(), min13, Floor { min13: true, pq: true }, Floor { min13: false, pq: true }];
        for (i, a) in all.iter().enumerate() {
            assert!(Arc::ptr_eq(&client_for(*a), &client_for(*a)));
            for b in &all[i + 1..] {
                assert!(!Arc::ptr_eq(&client_for(*a), &client_for(*b)), "{:?} {:?}", a, b);
            }
        }
        assert!(Arc::ptr_eq(&client(), &client_for(Floor::default())));
        assert!(Arc::ptr_eq(&Floor::default().provider(), &provider()));
    }

    #[test]
    fn q2033_a_floors_refusal_is_said_for_its_own_alerts_alone() {
        let none = Floor::default();
        let min13 = Floor { min13: true, pq: false };
        let pq = Floor { min13: true, pq: true };
        let version = "Connection Failed: tls connection init failed: received fatal alert: ProtocolVersion";
        let failure = "received fatal alert: HandshakeFailure";
        // No floor: nothing to say, the library's words stay.
        assert_eq!(none.refusal(version, "--secure", WAY_IN_CALL), None);
        assert_eq!(none.refusal(failure, "--secure", WAY_IN_CALL), None);
        // TLS 1.3: the version alert, with the way in for the run's floor alone.
        assert_eq!(min13.refusal(version, "--secure", WAY_IN_CALL).unwrap(), "the server has no TLS 1.3, and --secure takes nothing older; `tls_min: \"1.2\"` on the call lets this one server in");
        assert_eq!(min13.refusal(version, "--secure", WAY_IN_URL).unwrap(), "the server has no TLS 1.3, and --secure takes nothing older; `tls_min=1.2` in the database's URL lets this server in");
        assert_eq!(min13.refusal(version, "this call", "").unwrap(), "the server has no TLS 1.3, and this call takes nothing older");
        // A handshake failure there is not the floor's: any server may end one.
        assert_eq!(min13.refusal(failure, "--secure", WAY_IN_CALL), None);
        // Post-quantum: both.
        assert!(pq.refusal(failure, "this call", "").unwrap().starts_with("the server ended the handshake, and this call offers post-quantum key exchange alone"));
        assert!(pq.refusal("peer is incompatible: NoKxGroupsInCommon", "this call", "").is_some());
        assert_eq!(pq.refusal(version, "this call", "").unwrap(), "the server has no TLS 1.3, and this call takes nothing older");
        // What is no alert of the floor's: a certificate, a refused connection, nothing.
        for other in ["invalid peer certificate: UnknownIssuer", "Connection refused", "timed out", ""] {
            assert_eq!((min13.refusal(other, "x", WAY_IN_CALL), pq.refusal(other, "x", WAY_IN_URL)), (None, None), "{}", other);
        }
    }

    #[test]
    fn q2033_a_handshake_that_fails_is_said_as_before() {
        let config = client();
        let failing = |why: &str| Box::new(Failed(std::sync::Mutex::new(Some(std::io::Error::other(why.to_string())))));
        let e = ureq::TlsConnector::connect(&*seen(config.clone()), "localhost", failing("the line went quiet")).unwrap_err();
        assert_eq!(e.kind(), ureq::ErrorKind::ConnectionFailed);
        assert_eq!(e.to_string(), "Connection Failed: tls connection init failed: the line went quiet");
        // The same from `ureq`'s own connector, which this one stands in for.
        let own = ureq::TlsConnector::connect(&config, "localhost", failing("the line went quiet")).unwrap_err();
        assert_eq!((own.kind(), own.to_string()), (e.kind(), e.to_string()));
        // A name that is no host: `ureq`'s words for it.
        for name in ["not a name", "", "[not a name]"] {
            let e = ureq::TlsConnector::connect(&*seen(config.clone()), name, failing("unused")).unwrap_err();
            let own = ureq::TlsConnector::connect(&config, name, failing("unused")).unwrap_err();
            assert_eq!(e.kind(), ureq::ErrorKind::Dns, "{:?}: {}", name, e);
            assert_eq!(e.to_string(), own.to_string(), "{:?}", name);
        }
        // The stand-in connection fails every way it is used: with the handshake's error
        // once, then in words of its own; it is no socket.
        let mut f = Failed(std::sync::Mutex::new(Some(std::io::Error::other("first"))));
        assert!(ureq::ReadWrite::socket(&f).is_none());
        assert_eq!(f.read(&mut [0u8; 4]).unwrap_err().to_string(), "first");
        assert_eq!(f.write(b"x").unwrap_err().to_string(), "the TLS handshake failed");
        assert_eq!(f.flush().unwrap_err().to_string(), "the TLS handshake failed");
        assert_eq!(f.read(&mut [0u8; 4]).unwrap_err().to_string(), "the TLS handshake failed");
    }
}
