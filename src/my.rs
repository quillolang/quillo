//! MySQL and MariaDB for `db` (`mysql://user:pass@host:3306/app`): a pool
//! of connections, placeholders, and conversion between Quillo values and
//! MySQL's types. Built with the `mysql` feature (on by default).
//!
//! Statements are prepared, so values never become SQL text, and results
//! come back typed: ints, floats, strings, `tinyint(1)` as a bool, DECIMAL
//! as an int when whole (else a float), JSON columns as maps and lists
//! (MySQL's; MariaDB's JSON is text), and dates and times as ISO text.
//! `?` is MySQL's own placeholder; `:name`, with a map, is translated to it.
//!
//! The driver is async (on the runtime the Postgres pool uses); `db` calls
//! it from a pool thread, while the server answers other requests.

use crate::driver;
use crate::sql::Dialect;
use crate::value::*;
use mysql_async::prelude::*;
use mysql_async::consts::ColumnType;
use mysql_async::{Opts, OptsBuilder, Params, Value as My};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

pub fn is_url(s: &str) -> bool {
    s.starts_with("mysql://") || s.starts_with("mariadb://")
}

/// The connection options of a URL. TLS is required (the server's
/// certificate and name checked) for a server on another machine, as the
/// driver would otherwise send the password in the clear, unless the URL
/// says `require_ssl=false`; on this one, when the URL says
/// `require_ssl=true` or names a CA. The TLS options are read here, as the
/// driver reads them only with `require_ssl=true`:
///
/// - `ssl_ca=/path/ca.pem`: the CAs (PEM) to check the server's certificate
///   against, instead of the usual public ones (a cloud's own, or a
///   company's);
/// - `ssl_server_name=db.example.com`: the name the certificate is checked
///   for, where the host connected to is another (an address, a tunnel);
/// - `verify_ca=false`: the certificate is not checked at all (encrypted,
///   but someone in the middle can pose as the server);
/// - `built_in_roots=true`: the public CAs as well as those in `ssl_ca`;
/// - `ssl_cert` and `ssl_key`: a certificate and its key, for servers that
///   ask for one (`REQUIRE X509`).
/// The host a connection to `url` goes to, as the driver reads it (`Opts::from_url` of the same
/// string `opts_of` makes) (FEEDBACK83.md, Q-1300, found in review 3; branch feedback82-85). A
/// Unix socket is no host, and said.
pub fn hosts(url: &str) -> Result<Vec<String>, String> {
    Ok(addrs(url)?.into_iter().map(|(h, _)| h).collect())
}

/// `hosts`, with the port the driver connects to: the one written, or 3306 (FEEDBACK119.md,
/// Q-1911, the user's decision of 2026-12-14; branch feedback119-ports).
pub fn addrs(url: &str) -> Result<Vec<(String, u16)>, String> {
    let opts = opts_of(url)?;
    if let Some(s) = opts.socket() {
        return Err(format!("a database reached through the socket {} is not held to confirmed hosts; give its host", s));
    }
    Ok(vec![(opts.ip_or_hostname().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase(), opts.tcp_port())])
}

fn opts_of(url: &str) -> Result<Opts, String> {
    link_of(url).map(|(opts, _)| opts)
}

/// A link held to TLS 1.3 (FEEDBACK125.md, Q-2033; branch feedback123-130; the user's decision
/// of 2026-12-15: `--secure` sets TLS 1.3 outbound, and a word in the database's URL holds
/// one link). The MySQL driver makes its own handshake, from settings it builds itself with
/// no place for a version (mysql_async 0.37.1, `build_tls_connector`), so the floor cannot be
/// in the handshake as PostgreSQL's and `http.*`'s are: the server is asked what the link is
/// on (`Ssl_version`) when a connection is first used, before any statement of the
/// program's, and a connection on anything older is closed. Asked again a minute later, as
/// connections are told apart by the server's number for them, which a server started anew
/// gives out again.
pub(crate) struct Held {
    /// What set the floor, and the way under it, for the refusal's words.
    from: String,
    way_in: &'static str,
    /// The connections found on TLS 1.3, by the server's number for each, and when.
    found: Mutex<HashMap<u32, std::time::Instant>>,
}

/// How long a connection found on TLS 1.3 is taken to be the same connection.
const HELD_FOR: std::time::Duration = std::time::Duration::from_secs(60);

impl Held {
    fn new(from: String, way_in: &'static str) -> Arc<Held> {
        Arc::new(Held { from, way_in, found: Mutex::new(HashMap::new()) })
    }

    /// Whether the connection numbered `id` was found on TLS 1.3 less than `HELD_FOR` before
    /// `now`.
    fn known(&self, id: u32, now: std::time::Instant) -> bool {
        self.found.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).is_some_and(|at| now.saturating_duration_since(*at) < HELD_FOR)
    }

    /// The connection numbered `id` is on TLS 1.3, found at `now`. No more than 1,024 are
    /// remembered: past that all are forgotten, and asked again.
    fn found(&self, id: u32, now: std::time::Instant) {
        let mut found = self.found.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if found.len() >= 1024 {
            found.clear();
        }
        found.insert(id, now);
    }

    /// What is said of a link on `version` (as the server names it; none: no TLS at all).
    fn refusal(&self, opts: &Opts, version: &str) -> String {
        let on = if version.is_empty() { "no TLS".to_string() } else { version.replace("TLSv", "TLS ") };
        format!("{}{}: {} (this link was on {})", crate::db::CANNOT_CONNECT, place(opts), crate::tls::no_tls13(&self.from, self.way_in), on)
    }

    /// What the server's answer makes of the connection numbered `id`: `said` is the TLS
    /// version it named (none: the link has no TLS), or why it named none. Only "TLSv1.3"
    /// is remembered and let through.
    fn settle(&self, id: u32, now: std::time::Instant, said: Result<Option<String>, String>, opts: &Opts) -> Result<(), String> {
        match said {
            Ok(Some(version)) if version == "TLSv1.3" => {
                self.found(id, now);
                Ok(())
            }
            Ok(version) => Err(self.refusal(opts, &version.unwrap_or_default())),
            Err(why) => Err(format!("{}{}: the server did not say what TLS the link is on ({})", crate::db::CANNOT_CONNECT, place(opts), why)),
        }
    }

    /// `c`, once the server has said it is on TLS 1.3; a connection on anything else is
    /// closed, and the error says what held it.
    async fn hold(&self, mut c: mysql_async::Conn, opts: &Opts) -> Result<mysql_async::Conn, String> {
        let now = std::time::Instant::now();
        if self.known(c.id(), now) {
            return Ok(c);
        }
        let row: Result<Option<(String, String)>, _> = c.query_first("show session status like 'Ssl_version'").await;
        let said = row.map(|r| r.map(|(_, version)| version).filter(|v| !v.is_empty())).map_err(|e| my_err(&e));
        match self.settle(c.id(), now, said, opts) {
            Ok(()) => Ok(c),
            Err(e) => {
                let _ = c.disconnect().await;
                Err(e)
            }
        }
    }
}

/// `c` as `held` leaves it (`Held::hold`); with no floor, `c`.
async fn held_to(held: &Option<Arc<Held>>, c: mysql_async::Conn, opts: &Opts) -> Result<mysql_async::Conn, String> {
    match held {
        None => Ok(c),
        Some(h) => h.hold(c, opts).await,
    }
}

/// `opts_of`, with what the link is held to: `tls_min=1.3` in the URL, or `--secure` (a URL
/// that says `tls_min=1.2` is let in under it). None for a link with no floor, or no TLS.
fn link_of(url: &str) -> Result<(Opts, Option<Arc<Held>>), String> {
    // `mariadb://` is the same protocol.
    let url = match url.strip_prefix("mariadb://") {
        Some(rest) => format!("mysql://{}", rest),
        None => url.to_string(),
    };
    let (base, query) = url.split_once('?').unwrap_or((&url, ""));
    let (mut require, mut verify_ca, mut verify_identity, mut built_in) = (None, true, true, None);
    let (mut ca, mut cert, mut key, mut name) = (None, None, None, None);
    let (mut min13, mut pq) = (None, false);
    let mut rest = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let flag = |v: &str| v.parse::<bool>().map_err(|_| format!("{} is true or false, not {:?}", k, v));
        let path = || std::path::PathBuf::from(crate::server::percent_decode(v, false));
        match k {
            // For the tenants' list (see `TenantDbs`), not for the connection.
            "open_tenants" => {
                v.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| format!("bad open_tenants: {}", v))?;
            }
            "require_ssl" => require = Some(flag(v)?),
            "verify_ca" => verify_ca = flag(v)?,
            "verify_identity" => verify_identity = flag(v)?,
            "ssl_server_name" => name = Some(crate::server::percent_decode(v, false)),
            "built_in_roots" => built_in = Some(flag(v)?),
            "ssl_ca" => ca = Some(path()),
            "ssl_cert" => cert = Some(path()),
            "ssl_key" => key = Some(path()),
            // What the link's TLS may settle on, in the words PostgreSQL's URL and an
            // `http.*` call have (FEEDBACK125.md, Q-2033; branch feedback123-130).
            "tls_min" => {
                min13 = Some(match v {
                    "1.2" => false,
                    "1.3" => true,
                    _ => return Err(format!("bad tls_min: {:?} (1.2 or 1.3)", v)),
                })
            }
            "post_quantum" => {
                pq = match v {
                    "prefer" => false,
                    "require" => true,
                    _ => return Err(format!("bad post_quantum: {:?} (prefer or require)", v)),
                }
            }
            _ => rest.push(pair),
        }
    }
    if pq && min13 == Some(false) {
        return Err("post_quantum=require with tls_min=1.2: TLS 1.2 has no post-quantum key exchange, so the link is on TLS 1.3 or it is not made; say one of the two".into());
    }
    // Said, not taken and left unheld: the driver's handshake offers the hybrid first and
    // takes a classical curve from a server without it, and no server says which key
    // exchange a link settled on (MySQL and MariaDB have a status for the version and the
    // cipher alone).
    if pq {
        return Err("post_quantum=require cannot be held on a MySQL or MariaDB link: the driver makes its own handshake, and the server does not say which key exchange a link settled on (tls_min=1.3 is held; the hybrid X25519MLKEM768 is offered first either way)".into());
    }
    let strict = min13 == Some(true);
    let found_rows = !rest.iter().any(|p| p.starts_with("client_found_rows="));
    let url = if rest.is_empty() { base.to_string() } else { format!("{}?{}", base, rest.join("&")) };
    let opts = Opts::from_url(&url).map_err(|e| url_refused(&url, e))?;
    let mut b = OptsBuilder::from_opts(opts.clone());
    // An IPv6 address, `[::1]`, without its brackets, which the driver looked up as a name
    // (FEEDBACK55.md, Q-756; branch feedback55).
    let host = opts.ip_or_hostname();
    if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        b = b.ip_or_hostname(ip.to_string());
    }
    // `changes` counts the rows a statement matched, as SQLite and PostgreSQL count them: MySQL
    // counted those it changed, so an update to the value a row had was 0, and "update, else
    // insert" inserted a second row (FEEDBACK55.md, Q-739; branch feedback55).
    b = b.client_found_rows(found_rows || opts.client_found_rows());
    // The driver closed every connection handed back past ten idle ones (its idle time to live
    // is 0 by default), so 8 requests at once opened hundreds of connections in 5 s and 64 at
    // once ran out of ports: idle connections now stay a minute, unless the URL says otherwise
    // (FEEDBACK78.md, Q-1169; branch feedback75).
    if !rest.iter().any(|p| p.starts_with("inactive_connection_ttl=")) {
        b = b.pool_opts(opts.pool_opts().clone().with_inactive_connection_ttl(std::time::Duration::from_secs(60)));
    }
    let opts: Opts = b.into();
    let remote = opts.socket().is_none() && !crate::driver::local_host(opts.ip_or_hostname());
    // A link with no TLS cannot be held to one; `tls_min=1.3` asks for TLS, on this machine
    // too (FEEDBACK125.md, Q-2033; branch feedback123-130).
    if strict && opts.socket().is_some() {
        return Err("tls_min=1.3: a link over a Unix socket has no TLS to hold; leave it out".into());
    }
    if strict && require == Some(false) {
        return Err("tls_min=1.3 with require_ssl=false: the link has no TLS to hold".into());
    }
    if !require.unwrap_or(remote || ca.is_some() || strict) {
        return Ok((opts, None));
    }
    // The driver's check of the name alone fails with the rustls it is
    // built with (it looks for the error's old wording), so the name is
    // always checked: one the certificate is for is given instead.
    if !verify_identity && verify_ca {
        return Err("verify_identity=false is not supported: connect by a name the server's certificate is for, or give that name with ssl_server_name=".into());
    }
    let identity = match (cert, key) {
        (None, None) => None,
        (Some(c), Some(k)) => {
            crate::tls::db_key_private("ssl_key", &k.to_string_lossy())?;
            Some(mysql_async::ClientIdentity::new(c.into(), k.into()))
        }
        _ => return Err("ssl_cert and ssl_key go together: a certificate, and its key".into()),
    };
    // The driver asks rustls for the process's provider: named here, before it does
    // (FEEDBACK117.md, Q-1871; branch feedback117).
    crate::tls::provider();
    let ssl = mysql_async::SslOpts::default()
        .with_danger_accept_invalid_certs(!verify_ca)
        // As the mysql client's --ssl-ca: those CAs, not the public ones too.
        .with_disable_built_in_roots(!built_in.unwrap_or(ca.is_none()))
        .with_root_certs(ca.into_iter().map(Into::into).collect())
        .with_client_identity(identity)
        .with_danger_tls_hostname_override(name);
    // Over a socket the driver makes no TLS, whatever is asked: nothing to hold.
    let floor = crate::tls::Floor::said(min13, false);
    let held = (floor.min13 && opts.socket().is_none()).then(|| match strict {
        true => Held::new("the URL (`tls_min=1.3`)".to_string(), ""),
        false => Held::new(crate::policy::secure_from(), crate::tls::WAY_IN_URL),
    });
    Ok((OptsBuilder::from_opts(opts).ssl_opts(ssl).into(), held))
}

/// Where `opts` connects, as a failure says it: "MySQL at localhost:3306 (database app)".
fn place(opts: &Opts) -> String {
    let at = match opts.socket() {
        Some(s) => format!("the socket {}", s),
        // An IPv6 address in brackets, as a URL writes it (found in review).
        None if opts.ip_or_hostname().contains(':') => format!("[{}]:{}", opts.ip_or_hostname(), opts.tcp_port()),
        None => format!("{}:{}", opts.ip_or_hostname(), opts.tcp_port()),
    };
    match opts.db_name() {
        Some(d) => format!("MySQL at {} (database {})", at, d),
        None => format!("MySQL at {}", at),
    }
}

/// What part of a MySQL URL the driver refused, in words: an option it does not take (PostgreSQL's
/// `pool_size`, said as MySQL's `pool_max`), a port that is no number; else the driver's words,
/// without the URL's password (FEEDBACK108.md, Q-1668; branch feedback107-109).
#[cold]
#[inline(never)]
fn url_refused(url: &str, e: mysql_async::UrlError) -> String {
    let cut = |t: &str| t.chars().take(40).collect::<String>();
    match &e {
        mysql_async::UrlError::UnknownParameter { param } if param == "pool_size" => {
            let n = url.split(['?', '&']).find_map(|p| p.strip_prefix("pool_size=")).filter(|v| v.parse::<usize>().is_ok()).unwrap_or("8");
            format!("`pool_size` is PostgreSQL's: on MySQL write `pool_max={}`", n)
        }
        mysql_async::UrlError::UnknownParameter { param } => {
            format!("the MySQL URL has no option `{}` (it takes pool_min, pool_max, require_ssl, ssl_ca, verify_ca, socket, …)", cut(param))
        }
        mysql_async::UrlError::InvalidParamValue { param, value } => format!("the MySQL URL's `{}` cannot be `{}`", cut(param), cut(value)),
        mysql_async::UrlError::Parse(url::ParseError::InvalidPort) => {
            let rest = url.split_once("://").map_or(url, |(_, r)| r);
            let authority = &rest[..rest.find(['/', '?']).unwrap_or(rest.len())];
            // A `#` before the `@` ends the URL there, and a valid port was blamed: the user or
            // password's own, never shown (found in review).
            if authority.rsplit_once('@').is_some_and(|(u, _)| u.contains('#')) {
                return "the MySQL URL's user or password has a `#`, which must be written `%23`".to_string();
            }
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            let port = host.rsplit_once(']').map_or(host, |(_, t)| t).rsplit_once(':').map_or("", |(_, p)| p);
            // With no `user@`, the text may be a password: not shown (as PostgreSQL's, Q-1668).
            if !authority.contains('@') {
                return "the port in the MySQL URL is not a number from 0 to 65535".to_string();
            }
            format!("the port in the MySQL URL, `{}`, is not a number from 0 to 65535", cut(port))
        }
        e => crate::fetch::scrub_credentials(&e.to_string()),
    }
}

/// A MySQL error as PostgreSQL's are said: the server's message and its codes after it, `Cannot add
/// or update a child row: ... [23000, 1452]`, where the driver put "Server error: `ERROR 1452
/// (23000): ...'" with quotes that do not match; and the system's words once, where the driver
/// said "Input/output error: " twice (FEEDBACK108.md, Q-1669; branch feedback107-109).
#[cold]
#[inline(never)]
pub(crate) fn my_err(e: &mysql_async::Error) -> String {
    match e {
        mysql_async::Error::Server(s) => format!("{} [{}, {}]", s.message, s.state, s.code),
        mysql_async::Error::Io(mysql_async::IoError::Io(io)) => crate::builtins::io_words(io),
        mysql_async::Error::Io(io) => io.to_string(),
        mysql_async::Error::Driver(d) => d.to_string(),
        mysql_async::Error::Url(u) => u.to_string(),
        mysql_async::Error::Other(o) => o.to_string(),
    }
}

/// Why a connection to the server could not be made, with where it was tried, as PostgreSQL's is
/// said: "cannot connect to MySQL at localhost:3306 (database app): connection refused: is the
/// server running, on that port?" (FEEDBACK108.md, Q-1660; branch feedback107-109).
#[cold]
#[inline(never)]
fn connect_failed(opts: &Opts, e: &mysql_async::Error) -> String {
    let said = my_err(e);
    let why = match e {
        mysql_async::Error::Server(_) => said,
        _ => match crate::fetch::net_words(&format!("mysql://{}", if opts.ip_or_hostname().contains(':') { format!("[{}]:{}", opts.ip_or_hostname(), opts.tcp_port()) } else { format!("{}:{}", opts.ip_or_hostname(), opts.tcp_port()) }), &e.to_string(), false) {
            Some(w) if w == "connection refused" => "connection refused: is the server running, on that port?".to_string(),
            // A host not found; a certificate's failure is the driver's (as PostgreSQL's).
            Some(w) if w.starts_with("no address found") => w,
            _ => said,
        },
    };
    format!("{}{}: {}", crate::db::CANNOT_CONNECT, place(opts), why)
}

/// SQL of several statements where one runs (a query, or `db.exec` given values), which MySQL
/// refuses as a syntax error (1064) near the second: said as SQLite says it, with MySQL's codes
/// (FEEDBACK108.md, Q-1666; branch feedback107-109).
fn more_than_one(e: String, scan: &crate::sql::Scan) -> String {
    if scan.stmts.len() > 1 && e.ends_with(", 1064]") {
        return format!("{} [42000, 1064]", crate::db::MORE_THAN_ONE);
    }
    e
}

fn run<T>(f: impl std::future::Future<Output = T>) -> T {
    crate::driver::runtime().block_on(f)
}

/// Whether the server lets the URL's user in, with no database: what `/_quillo/ready` asks of a
/// database per tenant with none open. A login, not a connection closed before it, which the
/// server counts toward `max_connect_errors` and then refuses the host for; a database it says is
/// not there, after the login, counts as in (FEEDBACK79.md, Q-1254, found in review; branch
/// feedback72-81).
pub fn logs_in(url: &str) -> bool {
    let Ok((opts, held)) = link_of(url) else { return false };
    let server = OptsBuilder::from_opts(opts.clone()).db_name(None::<String>);
    run(async {
        match mysql_async::Conn::new(server).await {
            // In, where the link is one the program's own would be (FEEDBACK125.md, Q-2033;
            // branch feedback123-130): a server held to TLS 1.3 that has none is not ready.
            Ok(c) => match held_to(&held, c, &opts).await {
                Ok(c) => {
                    let _ = c.disconnect().await;
                    true
                }
                Err(_) => false,
            },
            Err(e) => e.to_string().contains("Unknown database"),
        }
    })
}

/// The database's connections.
pub struct Pool {
    pool: Option<mysql_async::Pool>,
    /// What its connections asked the server, once for all of them.
    asked: Arc<Asked>,
    /// Where it connects, for what a failure to connect says (FEEDBACK108.md, Q-1660; branch
    /// feedback107-109).
    opts: Opts,
    /// What its links are held to (FEEDBACK125.md, Q-2033; branch feedback123-130): None for
    /// no floor, which is every pool not under `--secure` and without `tls_min=1.3`.
    held: Option<Arc<Held>>,
}

/// What a pool's connections asked the server, kept for all of them.
#[derive(Default)]
struct Asked {
    /// The server's `max_allowed_packet` (0 before asked).
    packet: AtomicUsize,
    /// Tables' columns and their types, in lower case (`Conn::by_columns`); let go when the
    /// program changes a schema.
    columns: Mutex<HashMap<String, Vec<(String, String)>>>,
    /// Names called as functions, and whether each is one of the database's own (`calls_own`).
    fns: Mutex<HashMap<String, bool>>,
    /// Each table's `json` columns, by its database and name (`Conn::read_json`); let go as
    /// `columns` is.
    json: Mutex<HashMap<(String, String), Arc<[String]>>>,
    /// `{ raw: true }`: MariaDB's `json` columns stay text (`Backend::keep_raw`).
    raw: std::sync::atomic::AtomicBool,
}

impl Asked {
    /// What its tables' columns are is asked again.
    fn forget_columns(&self) {
        self.columns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        self.json.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    }
}

/// A connection; in a transaction that retries, whether a statement failed because of another
/// transaction (see `crate::txn`; None: not watching); whether Quillo began a transaction on
/// it (`batch`); what its pool asked the server (`Asked`); whether its session reads `||`
/// as the other databases do (`bars`); and whether a statement may have left it in another
/// database than its URL's (`Scan::moves`).
pub struct Conn(Option<mysql_async::Conn>, Option<bool>, bool, Arc<Asked>, bool, bool);

impl Drop for Pool {
    fn drop(&mut self) {
        if let Some(p) = self.pool.take() {
            crate::driver::runtime().spawn(async move {
                let _ = p.disconnect().await;
            });
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // Back to its pool, which takes the runtime to do.
        if let Some(mut c) = self.0.take() {
            // In its own database again first: the pool's reset leaves the one a `use` took it to,
            // and the next request on this connection asked that one (FEEDBACK135.md, Q-2220; branch
            // feedback135). Where it cannot go back it is closed, but for one left in none, whose
            // database the program dropped: that one can make it again, where a new one is refused.
            if self.5 {
                self.3.forget_columns();
                crate::driver::runtime().spawn(async move {
                    if go_home(&mut c).await.is_err() && !in_none(&mut c).await {
                        let _ = c.disconnect().await;
                    }
                });
                return;
            }
            let _in = crate::driver::runtime().enter();
            drop(c);
        }
    }
}

/// `c` in the database its URL names, which a `use` left. With a URL that names none there is no
/// way back, and the server refuses the empty name.
async fn go_home(c: &mut mysql_async::Conn) -> mysql_async::Result<()> {
    let home = c.opts().db_name().unwrap_or_default().replace('`', "``");
    c.query_drop(format!("use `{}`", home)).await
}

/// Whether `c` is in no database.
async fn in_none(c: &mut mysql_async::Conn) -> bool {
    matches!(c.query_first::<Option<String>, _>("select database()").await, Ok(Some(None)))
}

impl Pool {
    /// Connects (to check that it can); with `make`, makes the database
    /// first if the server does not have it (a tenant's, for one).
    pub fn open_as(url: &str, make: bool) -> Result<Pool, String> {
        let (opts, held) = link_of(url)?;
        if make {
            if let Some(name) = opts.db_name().map(str::to_string) {
                let server = OptsBuilder::from_opts(opts.clone()).db_name(None::<String>);
                run(async {
                    let c = mysql_async::Conn::new(server).await.map_err(|e| connect_failed(&opts, &e))?;
                    let mut c = held_to(&held, c, &opts).await?;
                    c.query_drop(format!("create database if not exists `{}`", name.replace('`', "``"))).await.map_err(|e| my_err(&e))?;
                    c.disconnect().await.map_err(|e| my_err(&e))
                })?;
            }
        }
        let pool = mysql_async::Pool::new(opts.clone());
        let asked = Arc::new(Asked::default());
        let c = run(pool.get_conn()).map_err(|e| connect_failed(&opts, &e))?;
        let c = match &held {
            None => c,
            Some(h) => run(h.hold(c, &opts))?,
        };
        drop(Conn(Some(c), None, false, asked.clone(), false, false));
        Ok(Pool { pool: Some(pool), asked, opts, held })
    }

    /// Makes the database a URL names, or says false when it is there. Of two at once, the
    /// server lets one make it (FEEDBACK20.md, Q-165; branch feedback20-fixes).
    pub fn claim(url: &str) -> Result<bool, String> {
        let (opts, held) = link_of(url)?;
        let name = opts.db_name().unwrap_or("").replace('`', "``");
        let server = OptsBuilder::from_opts(opts.clone()).db_name(None::<String>);
        run(async {
            let c = mysql_async::Conn::new(server).await.map_err(|e| connect_failed(&opts, &e))?;
            let mut c = held_to(&held, c, &opts).await?;
            let made = match c.query_drop(format!("create database `{}`", name)).await {
                Ok(()) => Ok(true),
                Err(e) if e.to_string().contains("database exists") => Ok(false),
                Err(e) => Err(my_err(&e)),
            };
            let _ = c.disconnect().await;
            made
        })
    }

    pub fn checkout(&self) -> Result<Conn, String> {
        let pool = self.pool.as_ref().expect("open");
        let c = run(pool.get_conn()).map_err(|e| connect_failed(&self.opts, &e))?;
        // A connection the pool has just made, or one not asked for a minute, says what TLS
        // it is on first (`Held`); with no floor nothing is asked.
        let c = match &self.held {
            None => c,
            Some(h) => run(h.hold(c, &self.opts))?,
        };
        Ok(Conn(Some(c), None, false, self.asked.clone(), false, false))
    }

    /// `checkout`, as a future a request waits on without a thread, for at most
    /// `pg::CHECKOUT_WAIT`, as PostgreSQL's does (`db::checkout_for_tx`). Waited for on one of the
    /// server's waiting threads, with no limit, the transactions waiting for one of the pool's 100
    /// connections took the threads that requests and the transactions holding them needed
    /// (FEEDBACK78.md, Q-1170; branch feedback75).
    pub fn checkout_later(&self) -> impl std::future::Future<Output = Result<Conn, String>> + Send + 'static {
        let pool = self.pool.clone().expect("open");
        let asked = self.asked.clone();
        let opts = self.opts.clone();
        let held = self.held.clone();
        async move {
            match tokio::time::timeout(crate::driver::CHECKOUT_WAIT, pool.get_conn()).await {
                Ok(Ok(c)) => held_to(&held, c, &opts).await.map(|c| Conn(Some(c), None, false, asked, false, false)),
                Ok(Err(e)) => Err(connect_failed(&opts, &e)),
                Err(_) => Err(format!(
                    "no MySQL connection free after {} s: all the pool's are in use (`?pool_max=N` in the URL allows more)",
                    crate::driver::CHECKOUT_WAIT.as_secs()
                )),
            }
        }
    }

    /// Whether one of these names is a function of the database's own (which may write, so a
    /// replica is not asked), as far as known: None when a name was never looked up. MySQL's
    /// own functions are not in `information_schema.routines` (FEEDBACK55.md, Q-750; found in
    /// review, branch feedback55).
    pub fn calls_own(&self, names: &[Box<str>]) -> Option<bool> {
        let known = self.asked.fns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut own = false;
        for n in names {
            own |= *known.get(&**n)?;
        }
        Some(own)
    }

    /// Looks the names up, and keeps what they are.
    pub fn look_up_fns(&self, names: &[Box<str>]) -> Result<bool, String> {
        let mut c = self.checkout()?;
        let sql = format!(
            "select lower(routine_name) as name from information_schema.routines where routine_schema = database() and routine_type = 'FUNCTION' and lower(routine_name) in ({})",
            vec!["?"; names.len()].join(", ")
        );
        let rows = c.query(&sql, &names.iter().map(|n| Value::str(&**n)).collect::<Vec<_>>(), None)?;
        let own: Vec<String> = rows.iter().filter_map(|r| if let Value::Map(m) = r { m.get("name").map(|v| v.display().to_string()) } else { None }).collect();
        let mut known = self.asked.fns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if known.len() >= 4096 {
            known.clear();
        }
        for n in names {
            known.insert(n.to_string(), own.iter().any(|o| o == &**n));
        }
        Ok(!own.is_empty())
    }

    /// The program made or dropped functions: what names are is looked up again.
    pub fn forget_fns(&self) {
        self.asked.fns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    }

    pub fn give_back(&self, c: Conn) {
        drop(c);
    }

    /// The names of the server's databases (for `db.tenants`).
    pub fn databases(&self) -> Result<Vec<String>, String> {
        let mut c = self.checkout()?;
        let rows = c.query("show databases", &[], None)?;
        Ok(rows.iter().filter_map(|r| if let Value::Map(m) = r { m.values().next().map(|v| v.display()) } else { None }).collect())
    }
}

/// MySQL and MariaDB as one of Quillo's drivers: its pool (`mysql_async`'s) sets a connection back
/// as it is given back, so nothing of a session is left to another request (FEEDBACK43.md, Q-495;
/// branch feedback43-drivers).
impl driver::Pool for Pool {
    type Conn = Conn;
    const DIALECT: Dialect = Dialect::Mysql;

    fn addrs(url: &str) -> Result<Vec<(String, u16)>, String> {
        addrs(url)
    }
    fn open_as(url: &str, make: bool) -> Result<Pool, String> {
        Pool::open_as(url, make)
    }
    fn claim(url: &str) -> Result<bool, String> {
        Pool::claim(url)
    }

    /// The databases named around {tenant}: `app_{tenant}` in mysql://host/app_{tenant}.
    fn tenants(template: &str) -> Result<Vec<String>, String> {
        let (path, query) = template.split_once('?').unwrap_or((template, ""));
        let (server, db) = path.rsplit_once('/').unwrap_or((path, ""));
        let (pre, post) = db.split_once("{tenant}").unwrap_or_default();
        // The URL's options (TLS's among them) are the server's too.
        let server = if query.is_empty() { format!("{}/", server) } else { format!("{}/?{}", server, query) };
        let all = Pool::open_as(&server, false)?.databases()?;
        Ok(all.iter().filter_map(|d| d.strip_prefix(pre)?.strip_suffix(post).map(str::to_string)).collect())
    }

    fn keep_raw(&self) {
        self.asked.raw.store(true, Relaxed);
    }
    fn is_raw(&self) -> bool {
        self.asked.raw.load(Relaxed)
    }

    fn checkout(&self) -> Result<Conn, String> {
        self.checkout()
    }
    fn checkout_later(&self) -> Option<driver::Later<Conn>> {
        Some(Box::pin(self.checkout_later()))
    }
    fn give_back(&self, c: Conn) {
        self.give_back(c)
    }
    fn calls_own(&self, names: &[Box<str>]) -> Option<bool> {
        self.calls_own(names)
    }
    fn look_up_fns(&self, names: &[Box<str>]) -> Result<bool, String> {
        self.look_up_fns(names)
    }
    fn forget_fns(&self) {
        self.forget_fns()
    }
}

impl driver::Conn for Conn {
    fn query(&mut self, sql: &str, params: &[Value], limit: Option<usize>) -> Result<Vec<Value>, String> {
        self.query(sql, params, limit)
    }
    fn exec(&mut self, sql: &str, params: &[Value]) -> Result<Value, String> {
        self.exec(sql, params)
    }
    fn batch(&mut self, sql: &str) -> Result<(), String> {
        self.batch(sql)
    }
    fn watch_conflicts(&mut self, on: bool) {
        self.watch_conflicts(on)
    }
    fn conflicted(&self) -> bool {
        self.conflicted()
    }

    /// The statement that failed, where its place among the results says it (FEEDBACK108.md,
    /// Q-1659; branch feedback108-rest).
    fn run_file(&mut self, text: &str) -> Result<(), crate::migrate::Failed> {
        self.batch_counted(text).map_err(|(why, at)| {
            let stmt = at.and_then(|n| crate::sql::scan(Dialect::Mysql, text).stmts.get(n).map(|st| (st.start, st.end)));
            crate::migrate::Failed { why, at: None, stmt }
        })
    }

    /// What the pool does as a connection is given back, now, and its own database again: the
    /// server's reset leaves the one a `use` took it to (FEEDBACK135.md, Q-2219; branch
    /// feedback135).
    fn renew(&mut self) -> Result<(), String> {
        let c = self.conn();
        let r = run(async {
            // A server older than that reset (MySQL 5.7.2, MariaDB 10.2.3) signs in again.
            let _ = c.reset().await? || c.change_user(Default::default()).await.map(|_| true)?;
            go_home(c).await
        });
        r.map_err(|e| self.failed(e))?;
        self.3.forget_columns();
        (self.2, self.4, self.5) = (false, false, false);
        Ok(())
    }
}

impl Conn {
    fn conn(&mut self) -> &mut mysql_async::Conn {
        self.0.as_mut().expect("connected")
    }

    pub fn query(&mut self, sql: &str, params: &[Value], limit: Option<usize>) -> Result<Vec<Value>, String> {
        let (scan, mut params) = translate(sql, params)?;
        let sql = scan.native().to_string();
        self.fits(&sql, &params)?;
        self.bars(&scan)?;
        self.by_columns(&scan, &mut params)?;
        let raw = self.3.raw.load(Relaxed);
        let c = self.conn();
        let r = run(async move {
            let mut result = c.exec_iter(sql, params).await?;
            let cols = result.columns().unwrap_or_else(|| Vec::new().into());
            let mut out = Vec::new();
            // Each text and the rows' list held to `--max-memory` as they are made: past it, the
            // rest of the result is read and dropped, as the connection needs (FEEDBACK71.md,
            // Q-977; branch security).
            let mut over = false;
            // Past a page's few rows they share their keys (FEEDBACK140.md, Q-1706; branch shared-keys).
            let mut keys = None;
            'rows: while let Some(row) = result.next().await? {
                if out.len() == crate::value::ROWS_APART {
                    keys = crate::value::RowKeys::of(cols.iter().map(|c| c.name_str().as_ref().into()).collect());
                }
                let mut m = crate::value::RowMaker::new(keys.clone(), cols.len());
                for (i, col) in cols.iter().enumerate() {
                    let v = row.as_ref(i).cloned().unwrap_or(My::NULL);
                    if matches!(&v, My::Bytes(b) if crate::httpd::making(b.len()).is_err()) {
                        over = true;
                        break 'rows;
                    }
                    let Ok(v) = from_my(v, col) else {
                        over = true;
                        break 'rows;
                    };
                    m.put(col.name_str().as_ref(), v);
                }
                if crate::value::push_held(&mut out, Value::map(m.done())).is_err() {
                    over = true;
                    break;
                }
                if limit.map_or(false, |l| out.len() >= l) {
                    break;
                }
            }
            result.drop_result().await?;
            let cols = (!raw && cols.iter().any(may_be_json) && !out.is_empty()).then_some(cols);
            Ok::<_, mysql_async::Error>(if over { Err(()) } else { Ok((out, cols)) })
        });
        let (mut rows, cols) = r.map_err(|e| more_than_one(self.failed(e), &scan))?.map_err(|_| crate::db::ROWS_OVER.to_string())?;
        self.still_in_tx()?;
        if let Some(cols) = cols {
            self.read_json(&cols, &mut rows)?;
        }
        Ok(rows)
    }

    /// MariaDB's `json` is a text column with a check that it is JSON, and is sent as any text: its
    /// value is read as MySQL's and PostgreSQL's are, where the result says the column is a table's
    /// own. Which columns are is asked of the server once a table
    /// (FEEDBACK43.md, Q-494; branch feedback43-drivers).
    fn read_json(&mut self, cols: &[mysql_async::Column], rows: &mut [Value]) -> Result<(), String> {
        for (i, col) in cols.iter().enumerate().filter(|(_, c)| may_be_json(c)) {
            // Of two columns by one name a row has the last.
            if cols[i + 1..].iter().any(|c| c.name_ref() == col.name_ref()) {
                continue;
            }
            let json = self.json_columns(&col.schema_str(), &col.org_table_str())?;
            if !json.iter().any(|c| *c == col.org_name_str()) {
                continue;
            }
            let name = col.name_str();
            for row in rows.iter_mut() {
                if let Value::Map(m) = row {
                    if let Some(v) = Arc::make_mut(m).get_mut(&*name) {
                        *v = crate::driver::json_text_cell(std::mem::replace(v, Value::Nil))?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The columns of a table MariaDB holds to JSON. MySQL, whose `json` says so by itself, has no
    /// table named in that view, and answers with an error: none.
    fn json_columns(&mut self, schema: &str, table: &str) -> Result<Arc<[String]>, String> {
        let key = (schema.to_string(), table.to_string());
        let asked = self.3.clone();
        if let Some(known) = asked.json.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key) {
            return Ok(known.clone());
        }
        let sql = "select check_clause from information_schema.check_constraints where constraint_schema = ? and table_name = ? and check_clause like 'json_valid(`%`)'";
        let said: Result<Vec<String>, _> = run(self.conn().exec(sql, (schema, table)));
        let clauses = match said {
            Ok(c) => c,
            Err(mysql_async::Error::Server(_)) => Vec::new(),
            Err(e) => return Err(self.failed(e)),
        };
        let names = |c: &String| Some(c.strip_prefix("json_valid(`")?.strip_suffix("`)")?.replace("``", "`"));
        let json: Arc<[String]> = clauses.iter().filter_map(names).collect();
        let mut known = asked.json.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if known.len() >= 4096 {
            known.clear();
        }
        known.insert(key, json.clone());
        Ok(json)
    }

    /// After a statement in a transaction Quillo began: whether the server is still in it, by
    /// the flag its answer carries. A statement that committed by itself (a procedure's `create
    /// table`, `execute immediate`, MariaDB's `begin not atomic` block) ended it, with what ran
    /// before (FEEDBACK55.md, Q-728; branch feedback55).
    fn still_in_tx(&mut self) -> Result<(), String> {
        if !self.2 {
            return Ok(());
        }
        let in_tx = self.conn().last_ok_packet().map_or(true, |ok| ok.status_flags().contains(mysql_async::consts::StatusFlags::SERVER_STATUS_IN_TRANS));
        if in_tx {
            return Ok(());
        }
        self.2 = false;
        Err(crate::db::COMMITTED.to_string())
    }

    /// Before SQL with `||`: the session reads it as text joined, as SQLite and PostgreSQL do,
    /// where MariaDB read it as `or` (`'%' || ? || '%'` was 0 or 1; FEEDBACK55.md, after slice 5;
    /// branch feedback55). PIPES_AS_CONCAT is added to the session's sql_mode, nothing else of
    /// ANSI's, until the pool resets the connection: for such SQL only, as MariaDB sends every
    /// row slower under it (300,000 rows, 20 ms more).
    fn bars(&mut self, scan: &crate::sql::Scan) -> Result<(), String> {
        self.5 |= scan.moves;
        if !scan.has_bars() || self.4 {
            return Ok(());
        }
        let r = run(self.conn().query_drop("set session sql_mode = concat_ws(',', nullif(@@sql_mode, ''), 'PIPES_AS_CONCAT')"));
        r.map_err(|e| self.failed(e))?;
        self.4 = true;
        Ok(())
    }

    /// Values whose column says what they are, as the others take them (FEEDBACK55.md; found
    /// in review, branch feedback55): a `BIT`'s digits, as Quillo reads one (`00000101`), as its
    /// number, where MySQL took the text's bytes (1406 Data too long) and compared none alike
    /// (Q-741); a float a `FLOAT` would keep as 0 (1e-46), refused as out of its range, as
    /// PostgreSQL's `real` refuses it (Q-734). Columns are known by the SQL beside the value
    /// (`sql::Scan::column`) and asked of the server once a table, only for such values.
    fn by_columns(&mut self, scan: &crate::sql::Scan, params: &mut Params) -> Result<(), String> {
        let Params::Positional(values) = params else { return Ok(()) };
        let want: Vec<(usize, String)> = values
            .iter()
            .enumerate()
            .filter(|(_, v)| match v {
                My::Bytes(b) => !b.is_empty() && b.len() <= 64 && b.iter().all(|c| *c == b'0' || *c == b'1'),
                My::Double(f) => *f != 0.0 && *f as f32 == 0.0,
                _ => false,
            })
            .filter_map(|(i, _)| scan.column(scan.native_slot(i)).map(|c| (i, c.to_string())))
            .collect();
        if want.is_empty() {
            return Ok(());
        }
        let tables: Vec<String> = scan.tables.reads.iter().chain(&scan.tables.writes).map(|t| t.to_lowercase()).collect();
        let types = self.column_types(&tables);
        for (i, col) in want {
            let kinds: Vec<&str> = tables.iter().filter_map(|t| types.get(t)).flatten().filter(|(c, _)| *c == col).map(|(_, ty)| ty.as_str()).collect();
            let only = |ty: &str| !kinds.is_empty() && kinds.iter().all(|k| *k == ty);
            match &values[i] {
                My::Bytes(b) if only("bit") => {
                    let digits = std::str::from_utf8(b).unwrap_or("0");
                    values[i] = My::UInt(u64::from_str_radix(digits, 2).unwrap_or(0));
                }
                My::Double(f) if only("float") => {
                    return Err(format!("value {} is {:e}, out of range for the FLOAT column `{}`, which would keep it as 0", scan.native_slot(i), f, col));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The columns of these tables and their types, asked of the server once a table.
    fn column_types(&mut self, tables: &[String]) -> HashMap<String, Vec<(String, String)>> {
        let asked = self.3.clone();
        let missing: Vec<String> = {
            let known = asked.columns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            tables.iter().filter(|t| !known.contains_key(*t)).cloned().collect()
        };
        if !missing.is_empty() {
            let sql = format!(
                "select lower(table_name) as t, lower(column_name) as c, lower(data_type) as ty from information_schema.columns where table_schema = database() and lower(table_name) in ({})",
                vec!["?"; missing.len()].join(", ")
            );
            let args = Params::Positional(missing.iter().map(|t| My::Bytes(t.as_bytes().to_vec())).collect());
            let rows: Result<Vec<(String, String, String)>, _> = run(self.conn().exec(sql, args));
            if let Ok(rows) = rows {
                let mut known = asked.columns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if known.len() >= 4096 {
                    known.clear();
                }
                for t in &missing {
                    known.insert(t.clone(), rows.iter().filter(|(rt, _, _)| rt == t).map(|(_, c, ty)| (c.clone(), ty.clone())).collect());
                }
            }
        }
        let known = asked.columns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        tables.iter().filter_map(|t| known.get(t).map(|cols| (t.clone(), cols.clone()))).collect()
    }

    /// After SQL that may change a schema (`create`, `alter`, `drop`, `rename`), what columns
    /// were asked is asked again.
    fn changed(&self, scan: &crate::sql::Scan) {
        if scan.heads().any(|(a, _)| ["create", "alter", "drop", "rename"].iter().any(|w| a.eq_ignore_ascii_case(w))) {
            self.3.forget_columns();
        }
    }

    /// The server's `max_allowed_packet`: asked once a pool, when a statement is large enough
    /// to need it.
    fn packet_limit(&mut self) -> Result<usize, String> {
        let known = self.3.packet.load(Relaxed);
        if known > 0 {
            return Ok(known);
        }
        let n: Option<usize> = run(self.conn().query_first("select @@max_allowed_packet")).map_err(|e| my_err(&e))?;
        let n = n.unwrap_or(usize::MAX);
        self.3.packet.store(n, Relaxed);
        Ok(n)
    }

    /// A statement whose text, or values, are more than the server takes in one packet
    /// (`max_allowed_packet`), refused saying so: the driver sent it, and it failed as "Broken
    /// pipe" or "Packets out of sync", in turn (FEEDBACK55.md, Q-751; branch feedback55). The
    /// values go in one packet with the statement's id up to 16 MB, each in packets of its own
    /// past that.
    fn fits(&mut self, sql: &str, params: &Params) -> Result<(), String> {
        let (mut total, mut largest) = (16, 0);
        if let Params::Positional(v) = params {
            for x in v {
                let n = if let My::Bytes(b) = x { b.len() + 9 } else { 9 };
                total += n;
                largest = largest.max(n);
            }
        }
        let need = sql.len().max(if total < mysql_async::consts::MAX_PAYLOAD_LEN { total } else { largest });
        // Below the least a server can be set to.
        if need < 1024 {
            return Ok(());
        }
        let limit = self.packet_limit()?;
        if need <= limit {
            return Ok(());
        }
        Err(format!(
            "this statement is {} bytes with its values, past the server's max_allowed_packet of {} bytes, the most MySQL and MariaDB take in one: raise max_allowed_packet on the server, or send less at once",
            need, limit
        ))
    }

    /// `{ changes, last_id }`. Without parameters the text may hold several
    /// statements. As the other databases count them (FEEDBACK55.md, Q-753; branch
    /// feedback55): `changes` is the rows matched (`CLIENT_FOUND_ROWS`, Q-739), a row an
    /// upsert or a `replace` took counted once, where MySQL counts an update or a replacement
    /// twice; `last_id` the id of the one row the statement inserted, past 2^63 a `dec` (it was
    /// negative; Q-740), and null for none or several (MySQL gave a multi-row insert's first,
    /// and 0 for none).
    pub fn exec(&mut self, sql: &str, params: &[Value]) -> Result<Value, String> {
        let scan = crate::sql::scan(crate::sql::Dialect::Mysql, sql);
        self.bars(&scan)?;
        let r = if params.is_empty() {
            self.fits(sql, &Params::Empty)?;
            run(self.conn().query_drop(sql))
        } else {
            let (scan, mut params) = translate(sql, params)?;
            let sql = scan.native().to_string();
            self.fits(&sql, &params)?;
            self.by_columns(&scan, &mut params)?;
            run(self.conn().exec_drop(sql, params))
        };
        r.map_err(|e| more_than_one(self.failed(e), &scan))?;
        self.changed(&scan);
        self.still_in_tx()?;
        let c = self.conn();
        let raw = c.affected_rows();
        let twice = scan.counts_twice();
        let changes = if twice { records(&c.info()).unwrap_or(raw.min(1)) } else { raw };
        let head = scan.heads().last().map(|(a, _)| a.to_ascii_lowercase()).unwrap_or_default();
        // An upsert's update counts 2, and its insert 1.
        let one = if twice && head == "insert" { raw == 1 } else { changes == 1 };
        let id = c.last_insert_id().filter(|&n| n > 0 && one && (head == "insert" || head == "replace"));
        let mut m = Map::new();
        m.insert("changes".into(), Value::Int(changes as i64));
        m.insert("last_id".into(), id.map_or(Value::Nil, unsigned));
        Ok(Value::map(m))
    }

    pub fn batch(&mut self, sql: &str) -> Result<(), String> {
        self.batch_counted(sql).map_err(|(e, _)| e)
    }

    /// `batch`, and with an error which of the text's statements it is of, counted from 0: each gives
    /// one result, and a statement's error is given as its own result is read (the driver keeps it
    /// from the reading before). None in a text with a `call`, which gives any number of results. For
    /// a migration, which says the statement and its line (FEEDBACK108.md, Q-1659; branch
    /// feedback108-rest).
    pub fn batch_counted(&mut self, sql: &str) -> Result<(), (String, Option<usize>)> {
        let scan = crate::sql::scan(crate::sql::Dialect::Mysql, sql);
        // A migration's `||` too (found in review).
        self.bars(&scan).map_err(|e| (e, None))?;
        let mut at = 0;
        let r = run(async {
            let mut results = self.conn().query_iter(sql).await?;
            while !results.is_empty() {
                results.for_each(drop).await?;
                at += 1;
            }
            results.drop_result().await
        });
        self.changed(&scan);
        // Quillo's own `begin`, `commit`, `rollback` (the program's are refused); and a
        // migration's schema, which commits as it runs there, so not in a transaction after.
        let after = crate::sql::in_tx_after(&scan, self.2);
        let server = self.conn().last_ok_packet().map_or(true, |ok| ok.status_flags().contains(mysql_async::consts::StatusFlags::SERVER_STATUS_IN_TRANS));
        self.2 = if r.is_ok() { after && server } else { self.2 && after };
        let calls = || scan.stmts.iter().any(|s| sql.get(s.start..s.start + 4).is_some_and(|w| w.eq_ignore_ascii_case("call")));
        r.map_err(|e| (self.failed(e), (!calls()).then_some(at)))
    }

    /// The error's message; a deadlock (1213, which rolls the whole
    /// transaction back), a lock wait that timed out (1205), a row changed
    /// since this transaction's snapshot (1020: MariaDB's snapshot
    /// isolation, on by default since 11.6) or a table made since the
    /// transaction began (1412) is also noted, when watching, for the
    /// transaction to run again.
    fn failed(&mut self, e: mysql_async::Error) -> String {
        if let (Some(c), mysql_async::Error::Server(s)) = (self.1.as_mut(), &e) {
            if matches!(s.code, 1213 | 1205 | 1020 | 1412) {
                *c = true;
            }
        }
        my_err(&e)
    }

    /// Starts (or stops) noting conflicts with other transactions.
    pub fn watch_conflicts(&mut self, on: bool) {
        self.1 = on.then_some(false);
    }

    /// Whether a statement failed because of another transaction since
    /// `watch_conflicts(true)`.
    pub fn conflicted(&self) -> bool {
        self.1 == Some(true)
    }
}

fn to_my(v: &Value) -> Result<My, String> {
    Ok(match v {
        Value::Nil => My::NULL,
        Value::Bool(b) => My::Int(*b as i64),
        Value::Int(n) => My::Int(*n),
        // -0.0 as 0.0, on every database (FEEDBACK55.md, Q-735; branch feedback55).
        Value::Float(f) => My::Double(*f + 0.0),
        // A whole one as an integer, which MySQL compares as one: as text, an unsigned id past
        // 2^63 was compared as a float, and matched its neighbours' rows (FEEDBACK55.md, Q-756;
        // branch feedback55). Else as text, which MySQL converts to a DECIMAL exactly.
        Value::Dec(d) if d.scale() == 0 && i64::try_from(d.mantissa()).is_ok() => My::Int(d.mantissa() as i64),
        Value::Dec(d) if d.scale() == 0 && u64::try_from(d.mantissa()).is_ok() => My::UInt(d.mantissa() as u64),
        Value::Dec(d) => My::Bytes(d.to_string().into_bytes()),
        Value::Str(s) | Value::Css(s) => My::Bytes(s.as_bytes().to_vec()),
        Value::Html(h) => My::Bytes(h.as_bytes().to_vec()),
        Value::List(_) | Value::Map(_) => My::Bytes(crate::db::json_text(v).into_bytes()),
        other => return Err(format!("a {} cannot be stored in the database", other.type_name())),
    })
}

/// The rows a statement took, from the server's note on one of several rows ("Records: 3
/// Duplicates: 1 Warnings: 0").
fn records(info: &str) -> Option<u64> {
    info.strip_prefix("Records: ")?.split_whitespace().next()?.parse().ok()
}

/// An unsigned integer: an int, or past 2^63 a `dec`, where it was a float (2^64 - 1 and
/// 2^64 - 2 read equal, and matched each other's rows) or a negative int (FEEDBACK55.md,
/// Q-740, Q-756; branch feedback55).
fn unsigned(n: u64) -> Value {
    i64::try_from(n).map(Value::Int).unwrap_or_else(|_| Value::Dec(crate::decimal::Dec::new(n as i128, 0).expect("a u64 fits a dec")))
}

/// Whether a result's column is one MariaDB may hold to JSON: a table's own long text, compared by
/// its bytes, as `json` is there.
fn may_be_json(c: &mysql_async::Column) -> bool {
    use mysql_async::consts::ColumnFlags;
    matches!(c.column_type(), ColumnType::MYSQL_TYPE_BLOB | ColumnType::MYSQL_TYPE_LONG_BLOB) && c.character_set() != 63 && c.flags().contains(ColumnFlags::BINARY_FLAG) && !c.org_table_ref().is_empty()
}

fn from_my(v: My, col: &mysql_async::Column) -> Result<Value, String> {
    let ty = col.column_type();
    Ok(match v {
        My::NULL => Value::Nil,
        // `tinyint(1)` is MySQL's boolean, but holds any byte: 2 or -1 read `true` (FEEDBACK55.md,
        // Q-756; branch feedback55).
        My::Int(n @ (0 | 1)) if ty == ColumnType::MYSQL_TYPE_TINY && col.column_length() == 1 => Value::Bool(n == 1),
        My::Int(n) => Value::Int(n),
        My::UInt(n) => unsigned(n),
        // -0 as 0.0, as every database is given (FEEDBACK55.md, Q-735; branch feedback55).
        My::Float(f) => Value::Float(crate::driver::f32_wide(f) + 0.0),
        My::Double(f) => Value::Float(f + 0.0),
        // A `BIT(n)` as PostgreSQL gives `bit(n)`: its n digits, "00000101", where its bytes were
        // passed off as text (FEEDBACK55.md, Q-741; branch feedback55).
        My::Bytes(b) if ty == ColumnType::MYSQL_TYPE_BIT && !b.is_empty() => {
            let n = (col.column_length() as usize).clamp(1, b.len() * 8);
            Value::str(b.iter().flat_map(|x| (0..8).rev().map(move |i| if x >> i & 1 == 1 { '1' } else { '0' })).skip(b.len() * 8 - n).collect::<String>())
        }
        My::Bytes(b) => {
            let text = String::from_utf8_lossy(&b);
            match ty {
                // An int without a scale (as `sum` of ints gives), else a
                // decimal with its scale, else (too many digits) the text.
                ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL => match text.parse::<i64>() {
                    Ok(n) => Value::Int(n),
                    Err(_) => crate::decimal::Dec::parse(&text).map_or_else(|| Value::str(&*text), Value::Dec),
                },
                // Read as PostgreSQL's json is (FEEDBACK55.md, Q-732; branch feedback55).
                ColumnType::MYSQL_TYPE_JSON => crate::driver::json_cell(&b)?,
                _ => Value::str(text),
            }
        }
        My::Date(y, mo, d, h, mi, s, us) => {
            if ty == ColumnType::MYSQL_TYPE_DATE {
                Value::str(format!("{:04}-{:02}-{:02}", y, mo, d))
            } else if us > 0 {
                Value::str(format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:06}", y, mo, d, h, mi, s, us))
            } else {
                Value::str(format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, mo, d, h, mi, s))
            }
        }
        My::Time(neg, days, h, mi, s, us) => {
            let hours = days as u64 * 24 + h as u64;
            let sign = if neg { "-" } else { "" };
            if us > 0 {
                Value::str(format!("{}{:02}:{:02}:{:02}.{:06}", sign, hours, mi, s, us))
            } else {
                Value::str(format!("{}{:02}:{:02}:{:02}", sign, hours, mi, s))
            }
        }
    })
}

/// `:name` and `?NNN` placeholders to MySQL's `?`, and the values in that order, read by the
/// tokenizer shared with the other databases (src/sql.rs): quotes, backticks, `#` and `-- `
/// comments skipped. One map is the values by name only where the SQL names them, so a map or
/// a record is the value of a lone `?` as on the others (FEEDBACK55.md, Q-748; branch
/// feedback55). Read once for each text.
fn translate(sql: &str, params: &[Value]) -> Result<(Arc<crate::sql::Scan>, Params), String> {
    let scan = crate::sql::scan(crate::sql::Dialect::Mysql, sql);
    let values = scan.values(params)?.iter().map(to_my).collect::<Result<Vec<_>, _>>()?;
    Ok((scan, if values.is_empty() { Params::Empty } else { Params::Positional(values) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_is_required_for_a_server_on_another_machine() {
        // What the review saw: TLS off unless `require_ssl=true`.
        for url in ["mysql://u:p@db.example.com/app", "mariadb://u:p@10.0.0.5:3306/app", "mysql://u@localhost/app?ssl_ca=/ca.pem"] {
            assert!(opts_of(url).unwrap().ssl_opts().is_some(), "{}", url);
        }
        for url in ["mysql://u:p@db.internal/app?require_ssl=false", "mysql://u@localhost/app", "mysql://u@127.0.0.1:3306/app"] {
            assert!(opts_of(url).unwrap().ssl_opts().is_none(), "{}", url);
        }
    }

    #[test]
    fn tls_options_are_read_whether_or_not_tls_is_asked_for() {
        let ssl = |url: &str| opts_of(url).unwrap().ssl_opts().cloned().unwrap();
        // Checked fully, against the public CAs, unless the URL says otherwise.
        let s = ssl("mysql://u@db.example.com/app");
        assert!(!s.accept_invalid_certs() && !s.skip_domain_validation() && !s.disable_built_in_roots() && s.root_certs().is_empty());
        // The driver dropped these without `require_ssl=true`.
        let s = ssl("mysql://u@10.0.0.5/app?ssl_server_name=db.example.com&pool_min=1");
        assert_eq!(s.tls_hostname_override(), Some("db.example.com"));
        assert!(ssl("mysql://u@db.example.com/app?verify_ca=false").accept_invalid_certs());
        assert!(opts_of("mysql://u@10.0.0.5/app?verify_identity=false").unwrap_err().contains("ssl_server_name"));
        assert!(ssl("mysql://u@10.0.0.5/app?verify_identity=false&verify_ca=false").accept_invalid_certs());
        // A CA of its own: only it, unless the public ones are asked for too.
        let s = ssl("mysql://u@db.example.com/app?ssl_ca=%2Fetc%2Fdb%20ca.pem");
        assert!(s.disable_built_in_roots());
        assert_eq!(format!("{:?}", s.root_certs()), r#"[Path("/etc/db ca.pem")]"#);
        assert!(!ssl("mysql://u@db.example.com/app?ssl_ca=/ca.pem&built_in_roots=true").disable_built_in_roots());
        assert!(ssl("mysql://u@db.example.com/app?ssl_cert=/c.pem&ssl_key=/k.pem").client_identity().is_some());
        assert!(opts_of("mysql://u@db.example.com/app?ssl_cert=/c.pem").is_err());
        assert!(opts_of("mysql://u@db.example.com/app?verify_ca=no").is_err());
    }

    // FEEDBACK125.md, Q-2033 (branch feedback123-130): the URL's `tls_min` and `post_quantum`.
    #[test]
    fn q2033_the_url_says_what_the_links_tls_may_settle_on() {
        let link = |query: &str| link_of(&format!("mysql://u@db.example.com/app?{}", query));
        let held = |url: &str| link_of(url).unwrap().1;
        // No word, no `--secure` (this process's tests run under none): no floor, as before;
        // `tls_min=1.2` and `post_quantum=prefer` say what a link does anyway.
        for nothing in ["pool_min=1", "tls_min=1.2", "post_quantum=prefer", "tls_min=1.2&post_quantum=prefer"] {
            let (opts, held) = link(nothing).unwrap();
            assert!(held.is_none() && opts.ssl_opts().is_some(), "{}", nothing);
        }
        // Read here, and not handed on to the driver, which would refuse the name.
        let (opts, h) = link("tls_min=1.3&pool_max=107").unwrap();
        assert_eq!(opts.pool_opts().constraints().max(), 107);
        let h = h.expect("held");
        assert_eq!((h.from.as_str(), h.way_in), ("the URL (`tls_min=1.3`)", ""));
        // It asks for TLS, on this machine too, where nothing said is no TLS.
        assert!(link_of("mysql://u@localhost/app").unwrap().0.ssl_opts().is_none());
        let (opts, h) = link_of("mysql://u@localhost/app?tls_min=1.3").unwrap();
        assert!(opts.ssl_opts().is_some() && h.is_some());
        assert!(held("mariadb://u@127.0.0.1:3306/app?tls_min=1.3&verify_ca=false").is_some());
        // Each is one of its two words.
        for wrong in ["tls_min=1.1", "tls_min=1.4", "tls_min=", "tls_min=TLSv1.3", "tls_min"] {
            assert!(link(wrong).err().unwrap().starts_with("bad tls_min: "), "{}", wrong);
        }
        assert_eq!(link("tls_min=1.0").err().unwrap(), "bad tls_min: \"1.0\" (1.2 or 1.3)");
        for wrong in ["post_quantum=required", "post_quantum=true", "post_quantum="] {
            assert!(link(wrong).err().unwrap().starts_with("bad post_quantum: "), "{}", wrong);
        }
        // The two that cannot both hold; and the one this driver cannot hold, said so and
        // never taken as held.
        assert!(link("tls_min=1.2&post_quantum=require").err().unwrap().starts_with("post_quantum=require with tls_min=1.2: TLS 1.2 has no post-quantum key exchange"));
        for word in ["post_quantum=require", "tls_min=1.3&post_quantum=require"] {
            assert!(link(word).err().unwrap().starts_with("post_quantum=require cannot be held on a MySQL or MariaDB link"), "{}", word);
        }
        // A link with no TLS cannot be held.
        assert_eq!(link("tls_min=1.3&require_ssl=false").err().unwrap(), "tls_min=1.3 with require_ssl=false: the link has no TLS to hold");
        assert_eq!(link_of("mysql://u@localhost/app?socket=%2Ftmp%2Fmy.sock&tls_min=1.3").err().unwrap(), "tls_min=1.3: a link over a Unix socket has no TLS to hold; leave it out");
        assert!(link("tls_min=1.2&require_ssl=false").unwrap().1.is_none());
        assert!(link_of("mysql://u@localhost/app?socket=%2Ftmp%2Fmy.sock&tls_min=1.2").unwrap().1.is_none());
    }

    #[test]
    fn q2033_a_connection_found_on_tls_13_is_asked_again_after_a_minute() {
        let h = Held::new("--secure".to_string(), crate::tls::WAY_IN_URL);
        let t0 = std::time::Instant::now();
        // Not known before it is found; known from then, by its number, for less than a minute.
        assert!(!h.known(7, t0));
        h.found(7, t0);
        assert!(h.known(7, t0) && !h.known(8, t0));
        assert!(h.known(7, t0 + HELD_FOR - std::time::Duration::from_millis(1)));
        assert!(!h.known(7, t0 + HELD_FOR), "at the minute it is asked again");
        assert!(!h.known(7, t0 + HELD_FOR + std::time::Duration::from_secs(3600)));
        // Found again: known again, from the new time. A time before it was found is no
        // crash (two threads may see the clock in either order).
        h.found(7, t0 + HELD_FOR);
        assert!(h.known(7, t0 + HELD_FOR + std::time::Duration::from_secs(59)));
        assert!(h.known(7, t0));
        // No more than 1,024 are remembered: the next one forgets them all, and they are
        // asked again.
        for id in 100..100 + 1023 {
            h.found(id, t0);
        }
        assert_eq!(h.found.lock().unwrap().len(), 1024);
        assert!(h.known(100, t0) && h.known(1122, t0));
        h.found(5000, t0);
        assert_eq!(h.found.lock().unwrap().len(), 1);
        assert!(h.known(5000, t0) && !h.known(100, t0) && !h.known(7, t0 + HELD_FOR));
    }

    #[test]
    fn q2033_a_refused_link_says_where_what_held_it_and_what_it_was_on() {
        let opts = opts_of("mysql://root@127.0.0.1:3307/shop?require_ssl=true").unwrap();
        let secure = Held::new("--secure".to_string(), crate::tls::WAY_IN_URL);
        assert_eq!(secure.refusal(&opts, "TLSv1.2"), "cannot connect to MySQL at 127.0.0.1:3307 (database shop): the server has no TLS 1.3, and --secure takes nothing older; `tls_min=1.2` in the database's URL lets this server in (this link was on TLS 1.2)");
        let url = Held::new("the URL (`tls_min=1.3`)".to_string(), "");
        assert_eq!(url.refusal(&opts, "TLSv1.1"), "cannot connect to MySQL at 127.0.0.1:3307 (database shop): the server has no TLS 1.3, and the URL (`tls_min=1.3`) takes nothing older (this link was on TLS 1.1)");
        assert!(url.refusal(&opts, "").ends_with("(this link was on no TLS)"));
        // The server's answer: TLS 1.3 alone is let through and remembered; an older one,
        // none, and no answer are each refused, and not remembered.
        let now = std::time::Instant::now();
        assert_eq!(url.settle(4, now, Ok(Some("TLSv1.3".to_string())), &opts), Ok(()));
        assert!(url.known(4, now));
        for (id, older) in [(5, "TLSv1.2"), (6, "TLSv1.1"), (7, "TLSv1"), (8, "SSLv3"), (9, "tlsv1.3"), (10, "TLSv1.3 "), (11, "TLSv1.30")] {
            let e = url.settle(id, now, Ok(Some(older.to_string())), &opts).unwrap_err();
            assert!(e.contains("the server has no TLS 1.3, and the URL (`tls_min=1.3`) takes nothing older") && !url.known(id, now), "{}: {}", older, e);
        }
        assert_eq!(url.settle(12, now, Ok(None), &opts).unwrap_err(), url.refusal(&opts, ""));
        assert_eq!(url.settle(13, now, Err("the connection was lost".to_string()), &opts).unwrap_err(), "cannot connect to MySQL at 127.0.0.1:3307 (database shop): the server did not say what TLS the link is on (the connection was lost)");
        assert!(!url.known(12, now) && !url.known(13, now));
        // A connection let through before is not forgotten by another's refusal.
        assert!(url.known(4, now));
        // Where: an IPv6 address in its brackets, a socket by its path, no database named.
        assert_eq!(place(&opts_of("mysql://root@[::1]:3306/app").unwrap()), "MySQL at [::1]:3306 (database app)");
        assert_eq!(place(&opts_of("mysql://root@localhost/").unwrap()), "MySQL at localhost:3306");
        assert!(place(&opts_of("mysql://root@localhost/app?socket=%2Ftmp%2Fmy.sock").unwrap()).starts_with("MySQL at the socket /tmp/my.sock"));
    }

    // Idle connections stay a minute unless the URL says otherwise, so a busy pool keeps them
    // (FEEDBACK78.md, Q-1169; branch feedback75).
    #[test]
    fn idle_connections_stay_a_minute_unless_the_url_says() {
        let ttl = |url: &str| opts_of(url).unwrap().pool_opts().inactive_connection_ttl().as_secs();
        assert_eq!(ttl("mysql://root@127.0.0.1/app"), 60);
        assert_eq!(ttl("mariadb://root@127.0.0.1/app"), 60);
        assert_eq!(ttl("mysql://root@127.0.0.1/app?inactive_connection_ttl=5"), 5);
        assert_eq!(ttl("mysql://root@127.0.0.1/app?inactive_connection_ttl=0"), 0);
        // With TLS settings the pool's settings are kept, and the driver's other pool settings too.
        assert_eq!(ttl("mysql://root@db.example.com/app?ssl_server_name=db.example.com"), 60);
        assert!(opts_of("mysql://root@db.example.com/app").unwrap().ssl_opts().is_some());
        let o = opts_of("mysql://root@127.0.0.1/app?pool_min=2&pool_max=7").unwrap();
        assert_eq!((o.pool_opts().constraints().min(), o.pool_opts().constraints().max()), (2, 7));
        assert_eq!(o.pool_opts().inactive_connection_ttl().as_secs(), 60);
        // An edge: a bad value is the driver's error, as before.
        assert!(opts_of("mysql://root@127.0.0.1/app?inactive_connection_ttl=soon").is_err());
    }

    // FEEDBACK55.md, Q-739, Q-740, Q-756.
    #[test]
    fn what_the_driver_is_told_and_counts() {
        // An IPv6 host without its brackets; rows matched unless the URL says otherwise.
        let o = opts_of("mysql://root@[::1]:3306/app").unwrap();
        assert_eq!((o.ip_or_hostname(), o.client_found_rows()), ("::1", true));
        assert_eq!(opts_of("mysql://root@[fe80::1]/app?require_ssl=false").unwrap().ip_or_hostname(), "fe80::1");
        assert_eq!(opts_of("mysql://root@db.internal/app?client_found_rows=false&require_ssl=false").unwrap().client_found_rows(), false);
        assert_eq!(opts_of("mysql://root@127.0.0.1/app").unwrap().ip_or_hostname(), "127.0.0.1");
        assert_eq!(records("Records: 3  Duplicates: 1  Warnings: 0"), Some(3));
        assert_eq!(records("Rows matched: 1  Changed: 0  Warnings: 0"), None);
        assert_eq!(records(""), None);
        assert_eq!(unsigned(9_223_372_036_854_775_807).repr(), "9223372036854775807");
        assert_eq!(unsigned(9_223_372_036_854_775_808).repr(), "9223372036854775808m");
        assert_eq!(unsigned(u64::MAX).repr(), "18446744073709551615m");
        let dec = |t: &str| to_my(&Value::Dec(crate::decimal::Dec::parse(t).unwrap())).unwrap();
        assert_eq!(dec("9223372036854775808"), My::UInt(9_223_372_036_854_775_808));
        assert_eq!(dec("-5"), My::Int(-5));
        assert_eq!(dec("2.50"), My::Bytes(b"2.50".to_vec()));
        assert_eq!(dec("18446744073709551616"), My::Bytes(b"18446744073709551616".to_vec()));
        assert_eq!(to_my(&Value::Float(-0.0)).unwrap(), My::Double(0.0));
    }

    #[test]
    fn placeholders() {
        let mut m = Map::new();
        m.insert("id".into(), Value::Int(1));
        m.insert("name".into(), Value::str("x"));
        let (scan, p) = translate("select :id, ':no', `:no`, :name -- :no\n, :id", &[Value::map(m)]).unwrap();
        assert_eq!(scan.native(), "select ?, ':no', `:no`, ? -- :no\n, ?");
        assert!(matches!(p, Params::Positional(v) if v.len() == 3));
        let (scan, _) = translate("select ? + ?", &[Value::Int(1), Value::Int(2)]).unwrap();
        assert_eq!(scan.native(), "select ? + ?");
        // Every name needs a value; keys the query does not use are ignored.
        let mut m = Map::new();
        m.insert("a".into(), Value::Int(1));
        m.insert("z".into(), Value::Int(2));
        assert!(translate("select :a", &[Value::map(m.clone())]).is_ok());
        // FEEDBACK108.md, Q-1658 (branch feedback107-109): the message names the map's keys.
        assert_eq!(translate("select :a + :b", &[Value::map(m)]).err().unwrap(), "no value for `:b`: the map has `a` and `z`");
    }
}
