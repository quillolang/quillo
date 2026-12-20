//! What a database driver is: the two traits PostgreSQL's (`pg.rs`) and MySQL's (`my.rs`) are
//! made to, the program's database over them (`Backend`, and `Pinned`, a connection of its), and
//! what the drivers share (the runtime their sockets are read on, JSON and `real` as values).
//! `db.rs` runs the program's statements through these and names no driver on the way: a fourth
//! database is a module with the two traits and its arm in `on_pool!` and `on_conn!`
//! (FEEDBACK43.md, Q-495; branch feedback43-drivers).
//!
//! Each driver is linked in, behind a Cargo feature of its name (`postgres`, `mysql`), and chosen
//! by a `match`, not through a `dyn`: a statement pays nothing for the seam. SQLite is not one of
//! them: it has no pool and no network, and runs in place (`db.rs`).

// What only the drivers left out would call.
#![cfg_attr(not(all(feature = "postgres", feature = "mysql")), allow(dead_code, unused_variables))]

use crate::db::ROWS_OVER;
use crate::migrate::Failed;
use crate::sql::Dialect;
use crate::value::*;
use rusqlite::Connection;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// A connection being waited for without a thread.
pub type Later<C> = Pin<Box<dyn Future<Output = Result<C, String>> + Send>>;

/// A server database's connections.
pub trait Pool: Send + Sync + Sized {
    type Conn: Conn;
    /// How the database reads SQL, and how Quillo's own is written for it.
    const DIALECT: Dialect;
    /// Whether requests share its connections outside a transaction, so that what a statement
    /// leaves in the session would be another's.
    const SHARED: bool = false;
    /// Sent with a transaction's `commit` or `rollback`, to set its session back.
    const AFTER_TX: &'static str = "";

    /// The hosts and ports a URL's connections go to, as the driver reads them.
    fn addrs(url: &str) -> Result<Vec<(String, u16)>, String>;
    /// Connects once, to check the URL. `make`: a schema or database that is not there is made.
    fn open_as(url: &str, make: bool) -> Result<Self, String>;
    /// Makes a tenant's schema or database: false when it was there.
    fn claim(url: &str) -> Result<bool, String>;
    /// The names `{tenant}` stands for in a URL, of the schemas or databases that are there.
    fn tenants(template: &str) -> Result<Vec<String>, String>;

    /// A connection, waited for on this thread.
    fn checkout(&self) -> Result<Self::Conn, String>;
    /// One for work done while the caller may hold one already: never waits for the caller's.
    fn checkout_nested(&self) -> Result<Self::Conn, String> {
        self.checkout()
    }
    /// One free now, or None.
    fn try_checkout(&self) -> Result<Option<Self::Conn>, String> {
        self.checkout().map(Some)
    }
    /// One as a future, where the driver has that; else it is tried for (`try_checkout`).
    fn checkout_later(&self) -> Option<Later<Self::Conn>> {
        None
    }
    /// Why none could be had in time.
    fn none_free(&self) -> String {
        "no database connection is free".to_string()
    }
    fn give_back(&self, c: Self::Conn);
    /// A connection not to use again.
    fn discard(&self, c: Self::Conn) {
        self.give_back(c)
    }
    /// Values in the database's own forms from now on (`Backend::keep_raw`), where this driver's
    /// differ from every database's.
    fn keep_raw(&self) {}
    fn is_raw(&self) -> bool {
        false
    }
    /// How many idle connections a server's restart may have ended, each to be tried.
    fn idle_most(&self) -> usize {
        1
    }

    /// Whether one of these names is a function of the database's own; None: not looked up yet.
    fn calls_own(&self, names: &[Box<str>]) -> Option<bool>;
    /// Looks the names up, and keeps what they are.
    fn look_up_fns(&self, names: &[Box<str>]) -> Result<bool, String>;
    fn forget_fns(&self);

    // What statements leave in a session, for a driver whose connections are shared (`SHARED`);
    // the others' connections are set back by their pool, and have nothing to do here.

    /// Whether the database's own code uses a session's state; None: not known yet.
    fn uses_session(&self) -> Option<bool> {
        Some(false)
    }
    /// Finds it out from now on.
    fn watch_session(&self) -> Result<(), String> {
        Ok(())
    }
    /// A statement that changes the catalog is about to be sent: whether `end_change` is owed.
    fn begin_change(&self) -> bool {
        false
    }
    fn end_change(&self) {}
    /// The catalog changed through the program (its migrations).
    fn catalog_changed(&self) {}
    /// Sets `c` back before a statement of `me`'s, if another's ran on it last: whether it did.
    fn set_back_for(&self, _c: &mut Self::Conn, _uses: Option<bool>, _me: Owner) -> Result<bool, String> {
        Ok(false)
    }
    /// Sets `c` back before Quillo's own statements, if anyone's ran on it.
    fn set_back_if_used(&self, _c: &mut Self::Conn) -> Result<(), String> {
        Ok(())
    }
    /// A transaction's `begin`, the session set back first if another's statement ran on it.
    fn begin(&self, c: &mut Self::Conn, _uses: Option<bool>, _me: Owner, begin: &str) -> Result<(), String> {
        c.batch(begin)
    }
}

/// One connection of a server database.
pub trait Conn: Send {
    /// A statement's rows, as maps; at most `limit` of them.
    fn query(&mut self, sql: &str, params: &[Value], limit: Option<usize>) -> Result<Vec<Value>, String>;
    /// A statement's `{ changes, last_id }`.
    fn exec(&mut self, sql: &str, params: &[Value]) -> Result<Value, String>;
    /// Statements with no values, whose rows nobody reads.
    fn batch(&mut self, sql: &str) -> Result<(), String>;
    /// Starts (or stops) noting statements that fail because of another transaction.
    fn watch_conflicts(&mut self, on: bool);
    fn conflicted(&self) -> bool;
    /// A migration's file: its statements, and where one failed as far as the database says.
    fn run_file(&mut self, text: &str) -> Result<(), Failed> {
        self.batch(text).map_err(Failed::from)
    }
    /// Sets back what a session changed, its prepared statements kept: whether it could be.
    fn reset(&mut self) -> bool {
        true
    }
    /// A session as new, for the next of a migration's files: `reset`, with what it leaves and a
    /// file may set. The locks it holds are let go (FEEDBACK135.md, Q-2219; branch feedback135).
    fn renew(&mut self) -> Result<(), String> {
        self.reset().then_some(()).ok_or_else(|| "the connection could not be set back".into())
    }
    /// Notes whose statement ran here last.
    fn ran_for(&mut self, _me: Owner) {}
}

/// A SQLite database's connection, and whether its rows are given as SQLite keeps them.
pub struct Lite {
    c: Mutex<Connection>,
    raw: std::sync::atomic::AtomicBool,
}

impl Lite {
    pub fn new(c: Connection) -> Lite {
        Lite { c: Mutex::new(c), raw: Default::default() }
    }
}

impl std::ops::Deref for Lite {
    type Target = Mutex<Connection>;
    #[inline]
    fn deref(&self) -> &Mutex<Connection> {
        &self.c
    }
}

impl std::ops::DerefMut for Lite {
    fn deref_mut(&mut self) -> &mut Mutex<Connection> {
        &mut self.c
    }
}

/// The database a program uses.
pub enum Backend {
    Sqlite(Lite),
    #[cfg(feature = "postgres")]
    Postgres(crate::pg::Pool),
    #[cfg(feature = "mysql")]
    Mysql(crate::my::Pool),
    /// Built with no server's driver: never made, it keeps the two kinds apart for the compiler.
    #[cfg(not(any(feature = "postgres", feature = "mysql")))]
    NoServer,
}

/// A connection taken from a server database's pool.
pub enum Pinned {
    #[cfg(feature = "postgres")]
    Pg(crate::pg::Conn),
    #[cfg(feature = "mysql")]
    My(crate::my::Conn),
    /// Built with no server's driver: never made, it keeps the two kinds apart for the compiler.
    #[cfg(not(any(feature = "postgres", feature = "mysql")))]
    NoServer,
}

/// `$e` with `$p` the pool, whichever the driver; `$none` for SQLite.
macro_rules! on_pool {
    ($b:expr, $p:ident => $e:expr, $none:expr) => {
        match $b {
            Backend::Sqlite(_) => $none,
            #[cfg(feature = "postgres")]
            Backend::Postgres($p) => $e,
            #[cfg(feature = "mysql")]
            Backend::Mysql($p) => $e,
            #[cfg(not(any(feature = "postgres", feature = "mysql")))]
            Backend::NoServer => $none,
        }
    };
}

/// `$e` with `$p` the pool and `$c` its connection; `$none` for a connection of another kind.
macro_rules! on_both {
    ($b:expr, $c:expr, $p:ident, $k:ident => $e:expr, $none:expr) => {
        match ($b, $c) {
            #[cfg(feature = "postgres")]
            (Backend::Postgres($p), Pinned::Pg($k)) => $e,
            #[cfg(feature = "mysql")]
            (Backend::Mysql($p), Pinned::My($k)) => $e,
            #[allow(unreachable_patterns)]
            _ => $none,
        }
    };
}

/// `$e` with `$c` the connection, whichever the driver.
macro_rules! on_conn {
    ($self:expr, $c:ident => $e:expr) => {
        match $self {
            #[cfg(feature = "postgres")]
            Pinned::Pg($c) => $e,
            #[cfg(feature = "mysql")]
            Pinned::My($c) => $e,
            #[cfg(not(any(feature = "postgres", feature = "mysql")))]
            Pinned::NoServer => unreachable!("no server database is built in"),
        }
    };
}

#[cfg(feature = "postgres")]
impl From<crate::pg::Conn> for Pinned {
    fn from(c: crate::pg::Conn) -> Pinned {
        Pinned::Pg(c)
    }
}

#[cfg(feature = "mysql")]
impl From<crate::my::Conn> for Pinned {
    fn from(c: crate::my::Conn) -> Pinned {
        Pinned::My(c)
    }
}

/// What a statement gets in a transaction that already failed because of
/// another (see `crate::txn`).
const CONFLICTED: &str = "the transaction conflicted with another and was rolled back";

impl Pinned {
    pub(crate) fn query(&mut self, sql: &str, params: &[Value], limit: Option<usize>) -> Result<Vec<Value>, String> {
        if self.conflicted() {
            return Err(CONFLICTED.into());
        }
        on_conn!(self, c => c.query(sql, params, limit))
    }

    pub(crate) fn exec(&mut self, sql: &str, params: &[Value]) -> Result<Value, String> {
        if self.conflicted() {
            return Err(CONFLICTED.into());
        }
        on_conn!(self, c => c.exec(sql, params))
    }

    pub(crate) fn batch(&mut self, sql: &str) -> Result<(), String> {
        on_conn!(self, c => c.batch(sql))
    }

    pub(crate) fn watch_conflicts(&mut self, on: bool) {
        on_conn!(self, c => c.watch_conflicts(on))
    }

    pub(crate) fn conflicted(&self) -> bool {
        on_conn!(self, c => c.conflicted())
    }

    pub(crate) fn run_file(&mut self, text: &str) -> Result<(), Failed> {
        on_conn!(self, c => Conn::run_file(c, text))
    }

    pub(crate) fn reset(&mut self) -> bool {
        on_conn!(self, c => Conn::reset(c))
    }

    pub(crate) fn renew(&mut self) -> Result<(), String> {
        on_conn!(self, c => Conn::renew(c))
    }

    pub(crate) fn ran_for(&mut self, me: Owner) {
        on_conn!(self, c => Conn::ran_for(c, me))
    }
}

/// What a call meant for a server's pool says on SQLite.
const NO_POOL: &str = "SQLite has no pool";

impl Backend {
    /// A connection from the pool, for a server database.
    pub(crate) fn checkout(&self) -> Result<Pinned, String> {
        on_pool!(self, p => Pool::checkout(p).map(Pinned::from), Err(NO_POOL.into()))
    }

    /// A connection for work done while the request may hold one already
    /// (Quillo's own tables): it never waits for one of the pool's (see
    /// `pg::Pool::checkout_nested`). MySQL's pool is the driver's, larger.
    pub(crate) fn checkout_nested(&self) -> Result<Pinned, String> {
        on_pool!(self, p => Pool::checkout_nested(p).map(Pinned::from), Err(NO_POOL.into()))
    }

    pub(crate) fn try_checkout(&self) -> Result<Option<Pinned>, String> {
        on_pool!(self, p => Pool::try_checkout(p).map(|c| c.map(Pinned::from)), Err(NO_POOL.into()))
    }

    pub(crate) fn checkout_later(&self) -> Option<Later<Pinned>> {
        on_pool!(self, p => Pool::checkout_later(p).map(|c| -> Later<Pinned> { Box::pin(async move { c.await.map(Pinned::from) }) }), None)
    }

    pub(crate) fn none_free(&self) -> String {
        on_pool!(self, p => Pool::none_free(p), NO_POOL.into())
    }

    pub(crate) fn discard(&self, c: Pinned) {
        on_both!(self, c, p, k => Pool::discard(p, k), {})
    }

    pub(crate) fn give_back(&self, c: Pinned) {
        on_both!(self, c, p, k => Pool::give_back(p, k), {})
    }

    pub(crate) fn idle_most(&self) -> usize {
        on_pool!(self, p => Pool::idle_most(p), 1)
    }

    /// `{ raw: true }`: values in the forms the database itself gives, where Quillo gives one form
    /// for every database. Said as it is opened, before a query runs on it
    /// (FEEDBACK43.md, Q-494; branch feedback43-drivers).
    pub(crate) fn keep_raw(&self) {
        if let Backend::Sqlite(l) = self {
            l.raw.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        on_pool!(self, p => Pool::keep_raw(p), {})
    }

    pub(crate) fn is_raw(&self) -> bool {
        if let Backend::Sqlite(l) = self {
            return l.raw.load(std::sync::atomic::Ordering::Relaxed);
        }
        on_pool!(self, p => Pool::is_raw(p), false)
    }

    /// A database on a server: it has a pool.
    #[inline]
    pub(crate) fn is_server(&self) -> bool {
        !matches!(self, Backend::Sqlite(_))
    }

    /// How the database reads SQL (src/sql.rs).
    #[inline]
    pub(crate) fn dialect(&self) -> Dialect {
        fn of<P: Pool>(_: &P) -> Dialect {
            P::DIALECT
        }
        on_pool!(self, p => of(p), Dialect::Sqlite)
    }

    pub(crate) fn is_mysql(&self) -> bool {
        self.dialect() == Dialect::Mysql
    }

    /// Whether requests share its connections (`Pool::SHARED`).
    #[inline]
    pub(crate) fn shared(&self) -> bool {
        fn of<P: Pool>(_: &P) -> bool {
            P::SHARED
        }
        on_pool!(self, p => of(p), false)
    }

    pub(crate) fn after_tx(&self) -> &'static str {
        fn of<P: Pool>(_: &P) -> &'static str {
            P::AFTER_TX
        }
        on_pool!(self, p => of(p), "")
    }

    pub(crate) fn calls_own(&self, names: &[Box<str>]) -> Option<bool> {
        on_pool!(self, p => Pool::calls_own(p, names), Some(false))
    }

    pub(crate) fn look_up_fns(&self, names: &[Box<str>]) -> Result<bool, String> {
        on_pool!(self, p => Pool::look_up_fns(p, names), { let _ = names; Ok(false) })
    }

    pub(crate) fn forget_fns(&self) {
        on_pool!(self, p => Pool::forget_fns(p), {})
    }

    #[inline]
    pub(crate) fn uses_session(&self) -> Option<bool> {
        on_pool!(self, p => Pool::uses_session(p), Some(false))
    }

    pub(crate) fn watch_session(&self) -> Result<(), String> {
        on_pool!(self, p => Pool::watch_session(p), Ok(()))
    }

    pub(crate) fn begin_change(&self) -> bool {
        on_pool!(self, p => Pool::begin_change(p), false)
    }

    pub(crate) fn end_change(&self) {
        on_pool!(self, p => Pool::end_change(p), {})
    }

    pub(crate) fn catalog_changed(&self) {
        on_pool!(self, p => Pool::catalog_changed(p), {})
    }

    pub(crate) fn set_back_for(&self, c: &mut Pinned, uses: Option<bool>, me: Owner) -> Result<bool, String> {
        on_both!(self, c, p, k => Pool::set_back_for(p, k, uses, me), Ok(false))
    }

    pub(crate) fn set_back_if_used(&self, c: &mut Pinned) -> Result<(), String> {
        on_both!(self, c, p, k => Pool::set_back_if_used(p, k), Ok(()))
    }

    /// A transaction's `begin` on a connection of its own.
    pub(crate) fn begin(&self, c: &mut Pinned, uses: Option<bool>, me: Owner, begin: &str) -> Result<(), String> {
        on_both!(self, c, p, k => Pool::begin(p, k, uses, me, begin), { let _ = (uses, me, begin); Ok(()) })
    }
}

// ---- a target's driver ------------------------------------------------------------------------

/// The server database a target names by its URL, whether or not this Quillo was built with its
/// driver; None for a SQLite file.
pub(crate) fn server_of(target: &str) -> Option<Dialect> {
    let is = |schemes: [&str; 2]| schemes.iter().any(|s| target.strip_prefix(s).is_some_and(|r| r.starts_with("://")));
    if is(["postgres", "postgresql"]) {
        Some(Dialect::Postgres)
    } else if is(["mysql", "mariadb"]) {
        Some(Dialect::Mysql)
    } else {
        None
    }
}

/// `$e` with `$P` the pool's type for the target's driver; an error where it is not built in.
macro_rules! with_driver {
    ($d:expr, $P:ident => $e:expr) => {
        match $d {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => {
                type $P = crate::pg::Pool;
                $e
            }
            #[cfg(feature = "mysql")]
            Dialect::Mysql => {
                type $P = crate::my::Pool;
                $e
            }
            #[allow(unreachable_patterns)]
            other => Err(not_built(other)),
        }
    };
}

/// What a URL of a database whose driver was left out gets.
fn not_built(d: Dialect) -> String {
    match d {
        Dialect::Postgres => "this Quillo was built without PostgreSQL (cargo build --features postgres)".into(),
        Dialect::Mysql => "this Quillo was built without MySQL (cargo build --features mysql)".into(),
        Dialect::Sqlite => "a SQLite file has no server".into(),
    }
}

/// `Pool::addrs` of the target's driver.
pub(crate) fn addrs(d: Dialect, target: &str) -> Result<Vec<(String, u16)>, String> {
    with_driver!(d, P => <P as Pool>::addrs(target))
}

/// Connects to a server's database. `make` and `tenant`: PostgreSQL's `?schema=` is made when not
/// there; a MySQL database only for a tenant (FEEDBACK55.md, Q-736; branch feedback55).
pub(crate) fn open(d: Dialect, target: &str, make: bool, tenant: bool) -> Result<Backend, String> {
    let make = make && (tenant || d != Dialect::Mysql);
    match d {
        #[cfg(feature = "postgres")]
        Dialect::Postgres => crate::pg::Pool::open_as(target, make).map(Backend::Postgres),
        #[cfg(feature = "mysql")]
        Dialect::Mysql => crate::my::Pool::open_as(target, make).map(Backend::Mysql),
        #[allow(unreachable_patterns)]
        other => {
            let _ = (target, make);
            Err(not_built(other))
        }
    }
}

pub(crate) fn claim(d: Dialect, target: &str) -> Result<bool, String> {
    with_driver!(d, P => <P as Pool>::claim(target))
}

pub(crate) fn tenants(d: Dialect, template: &str) -> Result<Vec<String>, String> {
    with_driver!(d, P => <P as Pool>::tenants(template))
}

// ---- what the drivers share -------------------------------------------------------------------

/// How long a transaction waits for a connection of its own.
pub const CHECKOUT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Threads for the shared connections' runtime (more with `--instances`).
pub static RUNTIME_THREADS: AtomicUsize = AtomicUsize::new(2);

/// The runtime the shared connections run on, and the rest of Quillo that waits on sockets
/// (`fetch`, HTTP/2, WebTransport).
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(RUNTIME_THREADS.load(Relaxed).max(1))
            .thread_name("quillo-pg")
            .enable_all()
            .build()
            .expect("a runtime for sockets")
    })
}

/// Whether a database host is this machine: the password and the data then
/// cross no network that someone else could be on.
pub(crate) fn local_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.is_empty()
        || h.starts_with('/')
        || h.eq_ignore_ascii_case("localhost")
        || h.to_ascii_lowercase().ends_with(".localhost")
        || h.parse::<std::net::IpAddr>().map_or(false, |a| a.is_loopback())
}

/// Whose statements a connection's session holds what of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Owner {
    /// No one's: new, or set back.
    Nobody,
    /// The program's own code outside any request: its start, its jobs and timers.
    Program,
    /// A request's, by its number.
    Request(usize),
}

/// A `real` (or MySQL's `FLOAT`) as the float that prints as it does, through its shortest text:
/// 0.1 read back as 0.10000000149011612, and 3.4e38 as 3.3999999521443642e+38, where psql and
/// Python's drivers show 0.1 (FEEDBACK55.md, Q-744; branch feedback55).
pub(crate) fn f32_wide(f: f32) -> f64 {
    if f.is_finite() {
        format!("{:e}", f).parse().unwrap_or(f as f64)
    } else {
        f as f64
    }
}

/// How deep JSON a database gives may nest: PostgreSQL keeps what its stack allows, past
/// serde_json's 128, which failed the whole query. As every reader takes (FEEDBACK55.md, Q-875's
/// second review; branch feedback55).
const JSON_DEPTH: usize = crate::value::JSON_NESTING;

/// JSON a database gives (PostgreSQL's json and jsonb, MySQL's JSON), as a value, read here
/// rather than by serde_json, whose limits failed the whole query for one value (FEEDBACK55.md,
/// Q-732; branch feedback55): a whole number past an int is a `dec` (2^64 - 1 and 2^64 - 2 read
/// as one float, and matched each other's rows); a lone surrogate (`"\ud800"`, which `json`
/// keeps) is U+FFFD; nesting goes to 1,000. What cannot be read even so (a number past a `dec`
/// or a float, `1e400`; deeper nesting) is an error value in that row's column, the other rows
/// and columns read.
///
/// Each list, map and text it makes is held to `--max-memory` as it is made, as `json.parse`'s are:
/// `ROWS_OVER` past it. A value takes many times its text (`[0,0,...]`), and only the text was
/// compared (found with FEEDBACK43.md, Q-494; branch feedback43-drivers).
pub(crate) fn json_cell(raw: &[u8]) -> Result<Value, String> {
    match json_value(raw) {
        Err(why) if why != ROWS_OVER => Ok(Value::err(Value::str(format!("db: this JSON could not be read: {}", why)))),
        r => r,
    }
}

/// A text a `json` column holds where the database keeps it as any text (SQLite, MariaDB): its
/// value, as PostgreSQL gives it, or the text as it is where it is not JSON, which SQLite takes
/// (FEEDBACK43.md, Q-494; branch feedback43-drivers).
pub(crate) fn json_text_cell(text: Value) -> Result<Value, String> {
    match &text {
        Value::Str(s) => match json_value(s.as_bytes()) {
            Err(why) if why != ROWS_OVER => Ok(text),
            r => r,
        },
        _ => Ok(text),
    }
}

/// What growing a list, a map or a text says where `--max-memory` stopped it.
#[cold]
fn over(_: crate::httpd::OverMemory) -> String {
    ROWS_OVER.to_string()
}

fn json_value(raw: &[u8]) -> Result<Value, String> {
    let mut r = Json { b: raw, i: 0 };
    let v = r.value(0)?;
    r.space();
    if r.i == raw.len() {
        Ok(v)
    } else {
        Err("text after its end".to_string())
    }
}

/// A number's text in a message: its first digits, and how many there are, past 24.
fn shown(text: &str) -> String {
    if text.len() <= 24 {
        return text.to_string();
    }
    format!("{}... ({} characters)", &text[..16], text.len())
}

struct Json<'a> {
    b: &'a [u8],
    i: usize,
}

impl Json<'_> {
    fn space(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        self.space();
        let deeper = |depth: usize| if depth >= JSON_DEPTH { Err(format!("it nests more than {} deep", JSON_DEPTH)) } else { Ok(()) };
        match self.b.get(self.i) {
            None => Err("it ends early".into()),
            Some(b'{') => {
                deeper(depth)?;
                self.i += 1;
                let mut m = Map::new();
                self.space();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Value::map(m));
                }
                loop {
                    self.space();
                    if self.b.get(self.i) != Some(&b'"') {
                        return Err("a key is not a string".into());
                    }
                    let k = self.string()?;
                    self.space();
                    if self.b.get(self.i) != Some(&b':') {
                        return Err("no `:` after a key".into());
                    }
                    self.i += 1;
                    let v = self.value(depth + 1)?;
                    crate::value::insert_held(&mut m, k.as_str().into(), v).map_err(over)?;
                    self.space();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(Value::map(m));
                        }
                        _ => return Err("an object is not closed".into()),
                    }
                }
            }
            Some(b'[') => {
                deeper(depth)?;
                self.i += 1;
                let mut l = Vec::new();
                self.space();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Value::list(l));
                }
                loop {
                    let v = self.value(depth + 1)?;
                    crate::value::push_held(&mut l, v).map_err(over)?;
                    self.space();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Value::list(l));
                        }
                        _ => return Err("an array is not closed".into()),
                    }
                }
            }
            Some(b'"') => Ok(Value::str(self.string()?)),
            Some(b't') => self.word("true", Value::Bool(true)),
            Some(b'f') => self.word("false", Value::Bool(false)),
            Some(b'n') => self.word("null", Value::Nil),
            Some(_) => self.number(),
        }
    }

    fn word(&mut self, w: &str, v: Value) -> Result<Value, String> {
        if self.b[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Ok(v)
        } else {
            Err("a word that is not true, false or null".into())
        }
    }

    /// A number: an int, a `dec` past an int, a float with a fraction or an exponent.
    fn number(&mut self) -> Result<Value, String> {
        let start = self.i;
        let at = |i: usize| self.b.get(i).copied();
        let mut i = start;
        if at(i) == Some(b'-') {
            i += 1;
        }
        let digits = |mut i: usize| {
            while at(i).map_or(false, |c| c.is_ascii_digit()) {
                i += 1;
            }
            i
        };
        let whole = digits(i);
        if whole == i {
            return Err("a value that is not JSON".into());
        }
        let mut end = whole;
        if at(end) == Some(b'.') {
            end = digits(end + 1);
        }
        if matches!(at(end), Some(b'e' | b'E')) {
            let mut e = end + 1;
            if matches!(at(e), Some(b'+' | b'-')) {
                e += 1;
            }
            end = digits(e);
        }
        self.i = end;
        let text = std::str::from_utf8(&self.b[start..end]).unwrap_or("");
        if end == whole {
            if let Ok(n) = text.parse::<i64>() {
                return Ok(Value::Int(n));
            }
            // Past a dec (about 7.9e28), a float, as jsonb writes a float's whole number out in
            // digits (1.5e30 as 1500000000000000000000000000000): only one past a float is an
            // error (found in review).
            if let Some(d) = crate::decimal::Dec::parse(text) {
                return Ok(Value::Dec(d));
            }
        }
        let f: f64 = text.parse().map_err(|_| format!("the number {} is not one", shown(text)))?;
        let nonzero = self.b[start..end].iter().take_while(|c| !matches!(c, b'e' | b'E')).any(|c| (b'1'..=b'9').contains(c));
        if !f.is_finite() || (f == 0.0 && nonzero) {
            return Err(format!("the number {} is past what a float holds", shown(text)));
        }
        Ok(Value::Float(f + 0.0))
    }

    /// A string: its escapes read, a lone surrogate as U+FFFD.
    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let run = self.b[self.i..].iter().position(|&c| c == b'"' || c == b'\\').ok_or("a string is not closed")?;
            out.extend_from_slice(&self.b[self.i..self.i + run]);
            self.i += run;
            if self.b[self.i] == b'"' {
                self.i += 1;
                return Ok(String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()));
            }
            let c = *self.b.get(self.i + 1).ok_or("a string is not closed")?;
            self.i += 2;
            let one = match c {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => {
                    let hi = self.hex4()?;
                    let low = (0xD800..0xDC00).contains(&hi) && self.b[self.i..].starts_with(b"\\u");
                    let lo = if low {
                        let save = self.i;
                        self.i += 2;
                        let lo = self.hex4()?;
                        if (0xDC00..0xE000).contains(&lo) {
                            Some(lo)
                        } else {
                            self.i = save;
                            None
                        }
                    } else {
                        None
                    };
                    match lo {
                        Some(lo) => char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)).unwrap_or('\u{fffd}'),
                        None => char::from_u32(hi).unwrap_or('\u{fffd}'),
                    }
                }
                _ => return Err("a string has an escape JSON does not have".into()),
            };
            let mut buf = [0u8; 4];
            out.extend_from_slice(one.encode_utf8(&mut buf).as_bytes());
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.i..self.i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or("a \\u escape without four hex digits")?;
        self.i += 4;
        Ok(h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which targets are a server's, by their scheme alone, and every other a SQLite file: a scheme of
    /// another case or with nothing after it, a path that holds one, an empty target
    /// (FEEDBACK43.md, Q-495; branch feedback43-drivers).
    #[test]
    fn a_targets_scheme_says_its_driver() {
        for t in ["postgres://h/d", "postgresql://h/d", "postgres://", "postgres://u:p@h:1/d?schema=x", "postgres://h/app_{tenant}"] {
            assert_eq!(server_of(t), Some(Dialect::Postgres), "{}", t);
        }
        for t in ["mysql://h/d", "mariadb://h/d", "mysql://", "mariadb://u:p@[::1]:3306/d"] {
            assert_eq!(server_of(t), Some(Dialect::Mysql), "{}", t);
        }
        for t in ["", ":memory:", "app.db", "data/{tenant}.db", "postgres", "postgres:/h/d", "postgres:", "POSTGRES://h/d", " postgres://h/d", "x/postgres://h", "postgresqlx://h", "mysqls://h/d", "sqlite://a.db", "https://h/d", "mysql\u{2024}//h"] {
            assert_eq!(server_of(t), None, "{}", t);
        }
    }

    /// What a Quillo built without a driver says: which it lacks and how to build with it, as opening,
    /// naming hosts, claiming and listing tenants each say it.
    #[test]
    fn a_driver_left_out_is_named() {
        assert_eq!(not_built(Dialect::Postgres), "this Quillo was built without PostgreSQL (cargo build --features postgres)");
        assert_eq!(not_built(Dialect::Mysql), "this Quillo was built without MySQL (cargo build --features mysql)");
        assert_eq!(not_built(Dialect::Sqlite), "a SQLite file has no server");
        for (d, url, built) in [(Dialect::Postgres, "postgres://127.0.0.1:1/x", cfg!(feature = "postgres")), (Dialect::Mysql, "mysql://127.0.0.1:1/x", cfg!(feature = "mysql"))] {
            match addrs(d, url) {
                Ok(a) => assert!(built && a == [("127.0.0.1".to_string(), 1)], "{:?}", a),
                Err(e) => assert!(!built && e == not_built(d), "{}", e),
            }
            if !built {
                assert_eq!(open(d, url, false, false).err(), Some(not_built(d)));
                assert_eq!(claim(d, url).err(), Some(not_built(d)));
                assert_eq!(tenants(d, url).err(), Some(not_built(d)));
            }
        }
        // SQLite has no server, whatever is built.
        assert_eq!(open(Dialect::Sqlite, "app.db", true, true).err().as_deref(), Some("a SQLite file has no server"));
        assert_eq!(addrs(Dialect::Sqlite, "app.db").err().as_deref(), Some("a SQLite file has no server"));
    }

    /// Text a `json` column holds is the value it is, or itself where it is none: one cut short at each
    /// of its bytes is never a value (FEEDBACK43.md, Q-494; branch release-097).
    #[test]
    fn json_cut_short_is_its_text() {
        let whole = r#"[1, {"a": [true, null], "é": "x"}]"#;
        assert_eq!(json_text_cell(Value::str(whole)).unwrap().repr(), r#"[1, { a: [true, null], é: "x" }]"#);
        for (i, _) in whole.char_indices() {
            assert_eq!(json_text_cell(Value::str(&whole[..i])).unwrap().repr(), Value::str(&whole[..i]).repr());
        }
        for odd in ["[1 2]", "[1", "[1,]", "[,]", "{\"a\" 1}", "[1]]"] {
            assert_eq!(json_text_cell(Value::str(odd)).unwrap().repr(), Value::str(odd).repr(), "{}", odd);
        }
        assert_eq!(json_text_cell(Value::Int(3)).unwrap().repr(), "3");
    }

    /// A driver of only what each must say, with the interface's own answers for the rest: what a
    /// fourth database begins as (FEEDBACK43.md, Q-495; branch release-097).
    struct Plain(Mutex<Vec<String>>);
    struct PlainConn(Vec<String>);

    impl Pool for Plain {
        type Conn = PlainConn;
        const DIALECT: Dialect = Dialect::Postgres;
        fn addrs(_: &str) -> Result<Vec<(String, u16)>, String> {
            Ok(Vec::new())
        }
        fn open_as(_: &str, _: bool) -> Result<Plain, String> {
            Ok(Plain(Mutex::new(Vec::new())))
        }
        fn claim(_: &str) -> Result<bool, String> {
            Ok(true)
        }
        fn tenants(_: &str) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
        fn checkout(&self) -> Result<PlainConn, String> {
            Ok(PlainConn(Vec::new()))
        }
        fn give_back(&self, c: PlainConn) {
            self.0.lock().unwrap().extend(c.0);
        }
        fn calls_own(&self, _: &[Box<str>]) -> Option<bool> {
            Some(false)
        }
        fn look_up_fns(&self, _: &[Box<str>]) -> Result<bool, String> {
            Ok(false)
        }
        fn forget_fns(&self) {}
    }

    impl Conn for PlainConn {
        fn query(&mut self, sql: &str, _: &[Value], _: Option<usize>) -> Result<Vec<Value>, String> {
            self.batch(sql).map(|_| Vec::new())
        }
        fn exec(&mut self, sql: &str, _: &[Value]) -> Result<Value, String> {
            self.batch(sql).map(|_| Value::Nil)
        }
        fn batch(&mut self, sql: &str) -> Result<(), String> {
            if sql == "bad" {
                return Err("no such statement".into());
            }
            self.0.push(sql.to_string());
            Ok(())
        }
        fn watch_conflicts(&mut self, _: bool) {}
        fn conflicted(&self) -> bool {
            false
        }
    }

    #[test]
    fn a_driver_of_the_least_takes_the_interfaces_answers() {
        let p = Plain::open_as("plain://", false).unwrap();
        // Connections it does not keep apart: each way to one is the plain way, and one not to use
        // again is given back.
        let mut c = p.checkout_nested().unwrap();
        c.batch("a").unwrap();
        p.discard(c);
        let mut c = p.try_checkout().unwrap().expect("one");
        assert!(p.checkout_later().is_none());
        assert_eq!((p.none_free().as_str(), p.idle_most()), ("no database connection is free", 1));
        // Its values have no form of their own, and its sessions nothing to set back.
        p.keep_raw();
        assert!(!p.is_raw() && !Plain::SHARED && Plain::AFTER_TX.is_empty());
        assert_eq!(p.uses_session(), Some(false));
        p.watch_session().unwrap();
        assert!(!p.begin_change());
        p.end_change();
        p.catalog_changed();
        assert_eq!(p.set_back_for(&mut c, None, Owner::Program), Ok(false));
        p.set_back_if_used(&mut c).unwrap();
        p.begin(&mut c, None, Owner::Request(1), "begin").unwrap();
        c.ran_for(Owner::Request(1));
        // A file is its statements sent whole; a failure is the database's words, with no place.
        assert!(c.run_file("b; c").is_ok());
        let Err(f) = c.run_file("bad") else { panic!("taken") };
        assert_eq!((f.why.as_str(), f.at, f.stmt), ("no such statement", None, None));
        assert!(c.reset() && c.renew().is_ok());
        p.give_back(c);
        assert_eq!(*p.0.lock().unwrap(), ["a", "begin", "b; c"]);
    }
}
