//! `db`: an embedded SQLite database, PostgreSQL, or MySQL/MariaDB; and
//! as many of them at once as a program connects to.
//!
//! ```text
//! db.open("app.db")                          // SQLite, next to the program
//! db.open("postgres://user:pass@host/app")   // PostgreSQL
//! db.exec("create table if not exists todos (id integer primary key, text text)")
//! db.exec("insert into todos (text) values (?)", text)      // { changes, last_id }
//! db.query("select * from todos where id > ?", 10)           // list of maps
//! db.one("select * from todos where id = :id", { id })       // a map or null
//! db.transaction(() => { ... })                              // all or nothing
//! let analytics = db.connect("postgres://.../analytics")     // another database
//! analytics.query("select ...")                              // the same functions
//! db.open((tenant) => registry.one("select url from tenants where name = ?", tenant).url)
//! ```
//!
//! `db` is the program's database; `db.connect` opens others, each with the
//! same functions, its own transactions, migrations and live updates. A
//! target with `{tenant}` in it, or a function of the tenant's name, gives
//! each tenant a database of its own (with a function, of any kind).
//!
//! SQL problems are returned as error values, so `?` and `??` work on them.
//! Until `db.open` is called the database is `$QUILLO_DB` (a path or a
//! postgres:// URL), or else SQLite in memory.
//!
//! SQLite queries run under the interpreter lock; they are fast and local.
//! Postgres queries release it while they wait on the network, and use a
//! pool of connections. A transaction keeps its connection to itself until
//! it ends, so other requests never run inside it.

use crate::interp::{fail, Ctrl, Interp};
use crate::driver::{self, Owner};
pub use crate::driver::{Backend, Pinned};
use crate::sql::Dialect;
use crate::value::*;
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Quillo's own tables held by a database role (the user's decision of 2026-11-26; branch
/// feedback86-89).
#[path = "own_tables.rs"]
pub(crate) mod own_tables;

type R = Result<Value, Ctrl>;

pub fn install(m: &mut Map) {
    let fns: &[(&'static str, BuiltinFn)] = &[
        ("db.open", open),
        ("db.exec", exec),
        ("db.exec_many", exec_many),
        ("db.query", query),
        ("db.one", one),
        ("db.transaction", transaction),
        ("db.migrate", migrate),
        ("db.tenants", tenants),
        ("db.tenant_exists", tenant_exists),
        ("db.connect", db_connect),
        ("db.system", system),
        ("db.switch", switch),
        ("db.shards", shards),
        ("db.atomic", atomic),
        ("db.error_kind", error_kind),
        ("db.sql_name", sql_name_on),
        ("db.own_setup", own_setup),
    ];
    for d @ &(name, _) in fns {
        m.insert(name.trim_start_matches("db.").into(), Value::Builtin(d));
    }
}

/// A MySQL or MariaDB URL (whether or not this Quillo was built with MySQL).
pub fn is_mysql_url(s: &str) -> bool {
    driver::server_of(s) == Some(Dialect::Mysql)
}

/// The hosts a database target's driver connects to, as each driver reads its address; None for a
/// target that is no server's (a SQLite file): the one place that tells them apart, for
/// `quillo.confirmed`'s scan and hold as for opening (FEEDBACK83.md, Q-1300, found in review 3;
/// branch feedback82-85).
pub fn server_hosts(target: &str) -> Option<Result<Vec<String>, String>> {
    server_addrs(target).map(|r| r.map(|l| l.into_iter().map(|(h, _)| h).collect()))
}

/// `server_hosts`, each host with the TCP port its driver connects to (FEEDBACK119.md, Q-1911,
/// the user's decision of 2026-12-14; branch feedback119-ports).
pub fn server_addrs(target: &str) -> Option<Result<Vec<(String, u16)>, String>> {
    driver::server_of(target).map(|d| driver::addrs(d, target))
}

/// How the database `on` names (the program's for `None`) reads SQL, or will once opened:
/// `sql_name` quotes names as it does.
pub(crate) fn dialect_on(it: &Interp, on: Option<usize>) -> Dialect {
    let of = |target: &str| driver::server_of(target).unwrap_or(Dialect::Sqlite);
    match slot_on(it, on) {
        Some(DbSlot::One(b)) => b.dialect(),
        Some(DbSlot::PerTenant(t)) => match &t.target {
            Target::Text(s) => of(s),
            Target::Fn(_) => t.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner).values().next().map_or(Dialect::Sqlite, |b| b.dialect()),
        },
        Some(DbSlot::Shards(_)) => Dialect::Sqlite,
        None if on.is_some() => Dialect::Sqlite,
        None => std::env::var("QUILLO_DB").map_or(Dialect::Sqlite, |t| of(&t)),
    }
}

/// `analytics.sql_name(col)`: a name quoted for the database it is called on, not the
/// program's: MySQL reads "x" as text (FEEDBACK43.md, Q-492; branch feedback40-43).
fn sql_name_on(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let on = take_on(it);
    let d = dialect_on(it, on);
    crate::builtins::sql_idents(&args, "sql_name", line, |s| d.quote(&s))
}

/// A database on a server (not a SQLite file).
pub(crate) fn is_server_url(s: &str) -> bool {
    driver::server_of(s).is_some()
}

/// The program's database: one, or one per tenant when `db.open`'s target
/// has `{tenant}` in it (`data/{tenant}.db`, `postgres://host/app_{tenant}`).
#[derive(Clone)]
pub enum DbSlot {
    One(Arc<Backend>),
    PerTenant(Arc<TenantDbs>),
    /// `db.shards([...])`: the connections (by number) of its shards.
    Shards(Arc<Vec<usize>>),
}

impl DbSlot {
    /// Whether it was opened with `{ raw: true }` (`Backend::keep_raw`); each shard says so itself.
    fn is_raw(&self) -> bool {
        match self {
            DbSlot::One(b) => b.is_raw(),
            DbSlot::PerTenant(t) => t.raw,
            DbSlot::Shards(_) => false,
        }
    }
}

// ---- replicas -------------------------------------------------------------------------------

/// A database's read replicas (`db.open(primary, { replicas: [...] })`):
/// reads go to them in turn; one that fails is left out for a while.
struct Replicas {
    list: Vec<Arc<Backend>>,
    next: std::sync::atomic::AtomicUsize,
    down: Mutex<Vec<Option<std::time::Instant>>>,
}

/// Each primary's replicas. (Held weakly: a primary dropped is no longer found.)
fn replica_sets() -> &'static Mutex<Vec<(std::sync::Weak<Backend>, Arc<Replicas>)>> {
    static R: std::sync::OnceLock<Mutex<Vec<(std::sync::Weak<Backend>, Arc<Replicas>)>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

fn replicas_of(b: &Arc<Backend>) -> Option<Arc<Replicas>> {
    let mut sets = replica_sets().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    sets.retain(|(w, _)| w.strong_count() > 0);
    sets.iter().find(|(w, _)| std::ptr::eq(w.as_ptr(), Arc::as_ptr(b))).map(|(_, r)| r.clone())
}

/// Whether a statement only reads, as its database reads it: see `sql::Scan::reads_only`
/// (FEEDBACK55.md, Q-750; branch feedback55).
fn only_reads(scan: &crate::sql::Scan) -> bool {
    scan.reads_only()
}

/// Where a read goes: a replica of `b`, unless it is in a transaction on
/// `b`, or this request wrote (it reads what it wrote, on the primary). A statement that
/// writes where its words do not say so (`select nextval('s')`, a function that writes) goes
/// to the primary: the databases' own such functions by name, the program's own when looked up
/// (`isolated`, which the caller asks first; FEEDBACK55.md, Q-750; branch feedback55).
fn reader(it: &Interp, b: &Arc<Backend>, scan: &crate::sql::Scan) -> Option<(Arc<Replicas>, usize)> {
    let reps = replicas_of(b)?;
    if it.wrote_req == Some(crate::httpd::request_number()) || !only_reads(scan) {
        return None;
    }
    if it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|t| Arc::ptr_eq(&t.backend, b)) {
        return None;
    }
    let n = reps.list.len();
    let start = reps.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = std::time::Instant::now();
    let down = reps.down.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let i = (0..n).map(|k| (start + k) % n).find(|i| down[*i].map_or(true, |t| now >= t))?;
    drop(down);
    Some((reps, i))
}

/// Tenants' databases, opened when first used (and migrated, after
/// `db.migrate`); the least recently used are closed past `OPEN_TENANTS`.
pub struct TenantDbs {
    target: Target,
    open: Mutex<indexmap::IndexMap<String, Arc<Backend>>>,
    /// The migrations each is brought up to date with when opened.
    /// And the file whose code set them (None: the main file's), as whose code they are judged
    /// (`migration_judge`): first used by a taken file, a tenant's database ran the main file's
    /// migrations as the taken file's code (FEEDBACK83.md, Q-1300; branch feedback82-85).
    migrations: Mutex<Option<(std::path::PathBuf, Option<Arc<str>>)>>,
    /// `?open_tenants=N` in a server's URL: how many are kept open, in place of
    /// `OPEN_PG_TENANTS`, as a SaaS passes 16 customers early and each past it connects
    /// again. Connections are not shared between tenants: they keep statements prepared
    /// against one schema (FEEDBACK20.md, Q-168; branch feedback20-fixes).
    most_open: Option<usize>,
    /// The code that declared it, as `quillo.confirmed` holds it (`confirm::held_id`): each
    /// tenant's connection is held to that file's confirmed hosts and paths (FEEDBACK83.md, Q-1300,
    /// found in review 2; branch feedback82-85).
    held: u32,
    /// `{ raw: true }`: each tenant's is opened so (`Backend::keep_raw`).
    raw: bool,
    /// `{ passphrase }`: each tenant's SQLite file is encrypted with it (FEEDBACK137.md, Q-2255;
    /// branch feedback137).
    key: Option<Arc<str>>,
    /// In `quillo test`, the tenants `new_tenant` made, whose databases are in memory: a second
    /// claim of a name is refused as on disk, and no file is made (FEEDBACK107.md, Q-1581, found in
    /// the third review; branch feedback107-109).
    claimed: Mutex<std::collections::HashSet<String>>,
}

/// Where a tenant's database is: `{tenant}` in a path or URL, or what a
/// function of the tenant's name gives (a database of any kind each).
enum Target {
    Text(String),
    Fn(Value),
}

impl TenantDbs {
    fn new(target: Target) -> TenantDbs {
        let most_open = match &target {
            Target::Text(t) => t.split_once('?').and_then(|(_, q)| q.split('&').find_map(|p| p.strip_prefix("open_tenants=")?.parse().ok())),
            Target::Fn(_) => None,
        };
        TenantDbs { target, open: Mutex::new(Default::default()), migrations: Mutex::new(None), most_open, held: 0, raw: false, key: None, claimed: Mutex::new(Default::default()) }
    }

    fn template(&self) -> Option<&str> {
        match &self.target {
            Target::Text(t) => Some(t),
            Target::Fn(_) => None,
        }
    }
}

/// The key of a connection's number in the map `db.connect` gives.
pub const CONN_KEY: &str = "$db";

// ---- the databases a program declares (`database analytics = env("ANALYTICS_URL")`) ---------------

/// The databases a program's files declare, shared by its forks (FEEDBACK43.md, Q-496; branch feedback43-drivers). Each is a
/// connection, as `db.connect`'s are, whose label is its name: `db@analytics:orders` names its topics,
/// the same on every server and whatever its address is.
#[derive(Default)]
pub struct Declared {
    list: Mutex<Vec<DeclaredDb>>,
    /// The number, plus one, of the connection that is the program's `db` too (0: none): a call on it
    /// is a call on `db` (`take_on`), one transaction, one set of topics.
    main: std::sync::atomic::AtomicUsize,
    /// `db` was used while it was the only database declared: one declared after would have moved it.
    used: std::sync::atomic::AtomicBool,
}

/// What `db.migrate` ran on a declared database: the folder as it really is and as it is said, and the
/// file whose code ran it.
type Migrations = (std::path::PathBuf, String, Option<Arc<str>>);

struct DeclaredDb {
    name: Arc<str>,
    /// Its migrations, which one it is switched to is brought up to first.
    migrations: Option<Migrations>,
    /// Its connection's number.
    at: usize,
    /// `target_key` of its target; None for a function's, one for each tenant.
    key: Option<String>,
    /// Where it is declared: `data.qwe:3`.
    place: String,
}

impl Declared {
    fn list(&self) -> std::sync::MutexGuard<'_, Vec<DeclaredDb>> {
        self.list.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The connection that is `db` too.
    #[inline]
    fn main(&self) -> Option<usize> {
        self.main.load(std::sync::atomic::Ordering::Acquire).checked_sub(1)
    }

    fn set_main(&self, at: Option<usize>) {
        self.main.store(at.map_or(0, |i| i + 1), std::sync::atomic::Ordering::Release);
    }

    /// What a `with db.name` allows: the database of that name, and the program's own where it is that
    /// one, `main` always; none where the program declares none of that name.
    pub(crate) fn allows(&self, name: &str) -> crate::ast::Effects {
        use crate::ast::{database_bit, DB_MAIN};
        let main = if name == "main" { DB_MAIN } else { 0 };
        let list = self.list();
        let Some(i) = list.iter().position(|d| &*d.name == name) else { return main };
        main | database_bit(i) | if self.main() == Some(list[i].at) { DB_MAIN } else { 0 }
    }

    /// What a `db` function asked of the connection `on` needs (`builtin_effect` says it of `db`).
    pub(crate) fn need(&self, on: Option<usize>) -> crate::ast::Effects {
        use crate::ast::{database_bit, DB_MAIN, DB_OTHER};
        match on {
            None => DB_MAIN,
            Some(at) if self.main() == Some(at) => DB_MAIN,
            Some(at) => self.list().iter().position(|d| d.at == at).map_or(DB_OTHER, database_bit),
        }
    }

    /// The name of the database declared `i`th.
    pub(crate) fn name(&self, i: usize) -> Option<String> {
        self.list().get(i).map(|d| d.name.to_string())
    }

    /// Notes the migrations run on the connection `on` (the program's own for None).
    fn migrated(&self, on: Option<usize>, m: Migrations) {
        let Some(at) = on.or(self.main()) else { return };
        if let Some(d) = self.list().iter_mut().find(|d| d.at == at) {
            d.migrations = Some(m);
        }
    }

    /// What pages follow of the databases that `new`, the program loaded again, declares at another
    /// target than this one did: they ask again (FEEDBACK43.md, Q-494; branch feedback43-drivers).
    pub(crate) fn moved(&self, new: &Declared, base: &str) -> Vec<String> {
        let was: Vec<(Arc<str>, Option<String>, bool)> = self.list().iter().map(|d| (d.name.clone(), d.key.clone(), self.main() == Some(d.at))).collect();
        let mut topics = Vec::new();
        for d in new.list().iter() {
            let main = new.main() == Some(d.at);
            if was.iter().any(|(n, k, m)| *n == d.name && (*k != d.key || *m != main)) {
                topics.extend(switched_topics(base, &d.name, main));
            }
        }
        topics
    }

    /// Whether `db` is a database declared by the name `main`.
    fn named_main(&self) -> bool {
        self.main().is_some_and(|i| self.list().iter().any(|d| d.at == i && &*d.name == "main"))
    }
}

/// The topics under a database's, every tenant's too: its pages ask again when it is another.
fn switched_topics(base: &str, name: &str, main: bool) -> [String; 2] {
    let base = if base.is_empty() { String::new() } else { format!("{}|", base) };
    let of = if main { "db:".to_string() } else { format!("db@{}:", name) };
    [format!("{}{}*", base, of), format!("{}*@{}*", base, of)]
}

/// A loaded program's databases, for `db.switch` to reach them in each instance of `--instances`,
/// which has its own: its program, as `Shared` and the path it is mounted at, and what its forks share.
struct Program {
    shared: std::sync::Weak<crate::shared::Shared>,
    base: String,
    retired: std::sync::Weak<std::sync::atomic::AtomicBool>,
    of: std::sync::Weak<Declared>,
    conns: ConnList,
    db: std::sync::Weak<Mutex<Option<DbSlot>>>,
    gen: std::sync::Weak<std::sync::atomic::AtomicU64>,
}

/// Every program that declares a database, from its first declaration.
static PROGRAMS: Mutex<Vec<Program>> = Mutex::new(Vec::new());

fn note_program(it: &Interp) {
    let mut all = PROGRAMS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    all.retain(|p| p.of.strong_count() > 0);
    all.push(Program {
        shared: Arc::downgrade(&it.shared),
        base: it.base.clone(),
        retired: Arc::downgrade(&it.retired),
        of: Arc::downgrade(&it.declared),
        conns: Arc::downgrade(&it.db_conns),
        db: Arc::downgrade(&it.db),
        gen: Arc::downgrade(&it.db_gen),
    });
}

/// One program's databases, held while one of them is switched.
struct Switched {
    of: Arc<Declared>,
    conns: Arc<Mutex<Vec<(String, DbSlot)>>>,
    db: Arc<Mutex<Option<DbSlot>>>,
    gen: Arc<std::sync::atomic::AtomicU64>,
    at: usize,
}

/// `it`'s program first, then its other instances' that declare `name`.
fn instances_of(it: &Interp, name: &str, at: usize) -> Vec<Switched> {
    let mut out = vec![Switched { of: it.declared.clone(), conns: it.db_conns.clone(), db: it.db.clone(), gen: it.db_gen.clone(), at }];
    let peers = it.shared.peers();
    if peers.is_empty() {
        return out;
    }
    for p in PROGRAMS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
        let (Some(shared), Some(of), Some(conns), Some(db), Some(gen)) = (p.shared.upgrade(), p.of.upgrade(), p.conns.upgrade(), p.db.upgrade(), p.gen.upgrade()) else { continue };
        let gone = p.retired.upgrade().is_none_or(|r| r.load(std::sync::atomic::Ordering::Relaxed));
        if gone || p.base != it.base || !peers.iter().any(|s| Arc::ptr_eq(s, &shared)) {
            continue;
        }
        let found = of.list().iter().find(|d| &*d.name == name).map(|d| d.at);
        if let Some(at) = found {
            out.push(Switched { of, conns, db, gen, at });
        }
    }
    out
}

/// `db.switch("analytics", target)`: the database declared by that name is another from now on, at
/// `target` (a new host after a failover, a rotated password, a move to a bigger server), in every
/// instance of the program. The new one is opened and brought up to the migrations the old one had
/// first, and a failure is an error value with the old one left in place. Transactions already open
/// end on the old one (`pinned_at`), whose connections close as the last of them does; its shared runs
/// are dropped, and the pages that follow it ask again (FEEDBACK43.md, Q-494; branch feedback43-drivers).
fn switch(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let name: Arc<str> = match args.first() {
        Some(Value::Str(n) | Value::Css(n)) => n.to_string().into(),
        other => return fail(line, format!("`db.switch` expects the name of a database the program declares, then its new target, got {}", other.map_or("nothing", |v| v.type_name()))),
    };
    let found = it.declared.list().iter().find(|d| d.name == name).map(|d| (d.at, d.migrations.clone()));
    let Some((at, migrations)) = found else {
        let names: Vec<String> = it.declared.list().iter().map(|d| format!("`{}`", d.name)).collect();
        let has = if names.is_empty() { "it declares none".to_string() } else { format!("it declares {}", names.join(", ")) };
        return fail(line, format!("`db.switch`: the program declares no database `{}` ({}): `database {} = ...`", name, has, name));
    };
    if it.tx_depth > 0 || it.sqlite_tx > 0 {
        return fail(line, "`db.switch` is called outside a transaction: the rest of this one would run on another database");
    }
    let rest = &args[1..];
    if matches!(rest.first(), None | Some(Value::Nil)) {
        return Ok(db_err(format!("db.switch: `{}` is given {}, not a path or a URL: it stays where it is", name, if rest.is_empty() { "no target" } else { "null" })));
    }
    if let Some(e) = site_refused(it, rest, "db.switch") {
        return Ok(db_err(e));
    }
    let all = instances_of(it, &name, at);
    let target = match rest.first() {
        Some(Value::Str(t) | Value::Css(t)) => Some(t.to_string()),
        _ => None,
    };
    if target.is_none() && all.len() > 1 {
        return fail(line, "`db.switch` takes a path or a URL where the program runs as several instances: a function belongs to the one it was made in");
    }
    // Every instance's is opened, and migrated, before any is switched.
    let mut slots = Vec::with_capacity(all.len());
    for _ in &all {
        let slot = match slot_for(it, rest, "db.switch", line)? {
            Ok(s) => s,
            Err(e) => return Ok(db_err(e)),
        };
        if let Some((full, folder, file)) = &migrations {
            match &slot {
                DbSlot::One(b) => {
                    if let Err(e) = migrate_on(it, b, file.clone(), full, folder) {
                        return Ok(db_err(format!("db.switch: {}", e)));
                    }
                }
                DbSlot::PerTenant(t) => *t.migrations.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((full.to_path_buf(), file.clone())),
                DbSlot::Shards(_) => {}
            }
        }
        slots.push(slot);
    }
    let key = target.as_deref().map(|t| target_key(&it.base_dir, t));
    let by = crate::confirm::held_id(it.cur_file.as_deref());
    let is_main = it.declared.main() == Some(at);
    for (p, slot) in all.iter().zip(slots) {
        if let Some((_, s)) = p.conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_mut(p.at) {
            *s = slot.clone();
        }
        if p.of.main() == Some(p.at) {
            *p.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(slot);
            p.gen.fetch_add(1, std::sync::atomic::Ordering::Release);
        }
        if let Some(d) = p.of.list().iter_mut().find(|d| d.at == p.at) {
            d.key = key.clone();
        }
        moved_to(&p.conns, p.at, target.as_deref(), by);
    }
    it.db_fast = (0, None);
    if let (true, Some(t)) = (is_main, &target) {
        note_opened(it, t);
    }
    it.shared.publish(&switched_topics(&it.base, &name, is_main));
    Ok(Value::Nil)
}

/// The connection the `db` function starting now was called on, taken; None for the program's
/// database, by `db` or by the name it is declared with.
#[inline]
fn take_on(it: &mut Interp) -> Option<usize> {
    match it.db_on.take() {
        // As the program starts, the only one declared keeps its own name: it is `db` for now, and a
        // `main` declared after it may be `db` yet (`Declared::used`).
        Some(i) if it.declared.main() == Some(i) && !(crate::value::loading() && !it.declared.named_main()) => None,
        on => on,
    }
}

/// The connection `m.name(...)` is a `db` function of, if `m` is one (`CONN_KEY`), given the
/// already looked-up method (`db.*`).
#[inline]
pub(crate) fn conn_of_method(m: &Map, method: Option<&Value>) -> Option<usize> {
    let Some(Value::Builtin(&(b, f))) = method else { return None };
    if !b.starts_with("db.") {
        return None;
    }
    let Some(Value::Int(id)) = m.get(CONN_KEY) else { return None };
    if crate::confirm::held() {
        if let Some(bound) = crate::interp::stand_in_conn(f) {
            return bound;
        }
    }
    Some(*id as usize)
}

/// Tenant databases kept open at once: SQLite files, and Postgres
/// databases or schemas, whose pools keep up to 4 connections each.
const OPEN_TENANTS: usize = 1024;
const OPEN_PG_TENANTS: usize = 16;

/// A server database's connection kept by one request for its
/// `db.transaction`, one for each database it has one open on.
pub struct TxConn {
    backend: Arc<Backend>,
    conn: Option<Pinned>,
    depth: usize,
    /// A statement of it changed the catalog: until the transaction ends, and however it ends (a
    /// panic too), every statement counts the database as using a session's state
    /// (`catalog_changing`).
    catalog: Option<Changing>,
}

/// Who runs a statement now: the request, or the program's own code outside any.
fn owner_now() -> Owner {
    if crate::httpd::in_task() { Owner::Request(crate::httpd::request_number()) } else { Owner::Program }
}

/// A statement that changes the session, on PostgreSQL: refused outside a transaction, where
/// the connection is shared by every request (Q-581); inside one it is allowed, and the
/// connection reset as every transaction ends (see `attempt`). Read by the tokenizer, in any
/// statement and with the values given (`set_config(?, ?, ?)` with false; FEEDBACK55.md,
/// Q-708; branch feedback55).
fn session_change(it: &Interp, b: &Arc<Backend>, scan: &crate::sql::Scan, params: &[Value]) -> Result<(), String> {
    // MySQL's, where its connection goes back to the URL's database (`my::Conn`'s drop): the next
    // statement would write there, and nothing say so (FEEDBACK135.md, Q-2220; branch feedback135).
    if scan.ends_in_use() && !in_tx_on(it, b) {
        return Err("outside `db.transaction` this connection is shared by every request, so `use` does not reach the next statement: name the database (`other.t`), open it with `db.connect`, or write both inside `db.transaction`".to_string());
    }
    if !b.shared() {
        return Ok(());
    }
    // A statement prepared by name outlives everything, and cannot be let go without Quillo's
    // own (found in review).
    if scan.prepares() {
        return Err("`prepare` makes a statement for the whole session: pass the values as parameters (`?`) instead, which Quillo prepares itself".to_string());
    }
    // A sequence's last value, and the random numbers' seed, are the session's, any request's on
    // the shared connection: `select lastval()` gave another request's id (FEEDBACK75.md, Q-1060,
    // and its second review; branch feedback86-89).
    // The seed outlives a transaction too (`reset all` leaves it): refused everywhere (the sixth
    // review).
    if scan.calls.iter().any(|c| &**c == "setseed") {
        return Err("`setseed()` sets the random numbers of the whole connection, which outlives a transaction and is shared by every request: there is no seed of a request's own here".to_string());
    }
    if scan.reads_last_value() && !in_tx_on(it, b) {
        return Err("outside `db.transaction` this connection is shared by every request, so `lastval()` and `currval()` would read another request's value: write `insert ... returning id`, or call them inside `db.transaction` (`lastval` after the `nextval` it reads)".to_string());
    }
    if !scan.changes_session(params) {
        return Ok(());
    }
    if in_tx_on(it, b) {
        return Ok(());
    }
    Err("outside `db.transaction` this connection is shared by every request, so what this changes would reach others: use `set local` (or `set_config(..., true)`) inside `db.transaction`".to_string())
}

/// Whether the request has a transaction open on `b`.
fn in_tx_on(it: &Interp, b: &Arc<Backend>) -> bool {
    it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|t| Arc::ptr_eq(&t.backend, b))
}

/// Whether a statement outside a transaction, on PostgreSQL, may change the session where its
/// reading cannot see: a `do` block, whose SQL may be made as it runs (`execute`), or a call
/// of a function of the database's own, which may call `set_config` (looked up once a name,
/// in `pg_proc`). It then runs on a connection of its own, reset before it goes back
/// (`isolated_run`), not on one other requests share. Inside a transaction every connection is
/// reset as it ends (FEEDBACK55.md, Q-708; branch feedback55).
#[inline]
fn isolated(it: &mut Interp, b: &Arc<Backend>, scan: &crate::sql::Scan) -> bool {
    if !b.shared() {
        return false;
    }
    if (!scan.unseen && scan.calls.is_empty()) || in_tx_on(it, b) {
        return false;
    }
    if scan.unseen {
        return true;
    }
    calls_own(it, b, scan)
}

/// Whether a statement calls a function of the database's own, looked up once a name. One that
/// cannot be looked up is taken for one.
fn calls_own(it: &mut Interp, b: &Arc<Backend>, scan: &crate::sql::Scan) -> bool {
    if let Some(own) = b.calls_own(&scan.calls) {
        return own;
    }
    let (names, b) = (scan.calls.clone(), b.clone());
    it.unlocked(move || b.look_up_fns(&names)).unwrap_or(true)
}

/// Whether a statement on a connection requests share goes after a reset of what the one before
/// it left (`pg::LANE_RESET`, in the same pipeline): on a database whose own code uses a session's
/// state (`pg::USES_SESSION`: a function, view, rule, policy, default, check or index expression
/// mentioning `set_config`, `current_setting`, `currval`, `lastval` or `setseed`, or operators,
/// casts and operator classes of its own in SQL). No reading of a statement could see all that it
/// reaches (a view, a trigger, a domain's check, a function in attribute notation, a row type), and
/// a view's `set_config(..., false)` reached the next requests on the shared connection, past
/// row-level security. On one whose code uses none, nothing changes. Asked once for each state of
/// the catalog; while unknown, yes (FEEDBACK75.md, Q-1060, the user's decisions after its second
/// review; branch feedback86-89).
#[cfg(feature = "postgres")]
#[inline]
fn session_reset(it: &mut Interp, b: &Arc<Backend>) -> bool {
    match b.uses_session() {
        Some(uses) => uses,
        None => not_known(it, b),
    }
}

/// Not known yet: set back, and the database's watcher started if it was not (`pg::Pool::state`).
/// A request never waits for the check (FEEDBACK75.md, Q-1060, the fifth review; branch
/// feedback86-89).
#[cfg(feature = "postgres")]
#[inline(never)]
fn not_known(it: &mut Interp, b: &Arc<Backend>) -> bool {
    let b = b.clone();
    let _ = it.unlocked(move || b.watch_session());
    true
}

/// Before a statement of the program's that changes the catalog on PostgreSQL
/// (`sql::Scan::changes_catalog`): from before it is sent until after it ends, or, in a
/// transaction, until the transaction ends (`attempt`), when what it made is seen by others, every
/// statement on that database, by every pool of the process, counts it as using a session's state
/// (`pg::Pool::begin_change`), and it is asked again after. A call of the database's own function
/// is not one: a database whose functions may run DDL counts as using a session's state from the
/// start (`pg::USES_SESSION`); each call asked again, about 12 ms, and the statements meanwhile
/// were set back (FEEDBACK75.md, Q-1060, its reviews; the fourth: the change was counted only after
/// it was made; branch feedback86-89).
fn catalog_changing(it: &Interp, b: &Arc<Backend>, scan: &crate::sql::Scan) -> Option<Changing> {
    if !b.shared() || !scan.changes_catalog() {
        return None;
    }
    if let Some(tx) = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut().find(|t| Arc::ptr_eq(&t.backend, b)) {
        if tx.catalog.is_none() && b.begin_change() {
            tx.catalog = Some(Changing(b.clone()));
        }
        return None;
    }
    b.begin_change().then(|| Changing(b.clone()))
}

/// A schema's statement outside a transaction, under way (`catalog_changing`).
struct Changing(Arc<Backend>);

impl Drop for Changing {
    fn drop(&mut self) {
        self.0.end_change();
    }
}

/// `f` on a connection of the pool's own, reset before it goes back, or closed when that
/// fails (see `isolated`).
fn isolated_run<T: Send>(it: &mut Interp, b: &Arc<Backend>, f: impl FnOnce(&mut Pinned) -> Result<T, String> + Send) -> Result<T, String> {
    // Set back first too, where another's statement ran on it last (FEEDBACK75.md, Q-1060, the
    // fourth review: a pooled statement's view left `boss` for the next request's own function).
    let reset = b.uses_session();
    let me = owner_now();
    let c = checkout_for_tx(it, b)?;
    let b = b.clone();
    let boom = fault();
    it.unlocked(move || {
        // Closed if `f` panics, as `pooled_run`'s are (FEEDBACK56.md, found in review; branch
        // feedback56); and when its session cannot be reset.
        let mut c = Taken { b: &b, conn: Some(c) };
        faulted(boom);
        b.set_back_for(c.conn(), reset, me)?;
        let r = f(c.conn());
        if c.conn().reset() {
            b.give_back(c.keep());
        }
        r
    })
}

/// On MySQL, a statement that commits the transaction it is in by itself (`truncate`, `create
/// table`, ...), inside `db.transaction`: refused before it runs, so that what ran before it can
/// still be rolled back, as PostgreSQL and SQLite roll back theirs; the server would have
/// committed it, and the rest after it outside any transaction (FEEDBACK55.md, Q-728; branch
/// feedback55).
fn no_commit_inside(it: &Interp, b: &Arc<Backend>, scan: &crate::sql::Scan, f: &str, line: u32) -> Result<(), Ctrl> {
    if !b.is_mysql() || !it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|t| Arc::ptr_eq(&t.backend, b)) {
        return Ok(());
    }
    match scan.commits_by_itself() {
        Some(stmt) => fail(line, commits_by_itself(f, stmt)),
        None => Ok(()),
    }
}

/// What MySQL's driver says when a statement ended the transaction it was in (the server's
/// flag after it: a procedure's `create table`, `execute immediate`, a block's).
pub(crate) const COMMITTED: &str = "\u{1}committed by itself";

/// A statement after which MySQL was no longer in the transaction: it committed what ran before
/// it, which can no longer be rolled back; the function ends here, as at a refusal
/// (FEEDBACK55.md, Q-728; branch feedback55).
fn committed_inside<T>(res: &Result<T, String>, scan: &crate::sql::Scan, f: &str, line: u32) -> Result<(), Ctrl> {
    match res {
        Err(e) if e == COMMITTED => fail(line, format!(
            "`{}(\"{}\")` inside a transaction: MySQL and MariaDB committed the transaction around this statement by itself, with what ran before it, which can no longer be rolled back: run it before or after the transaction",
            f,
            scan.sql.trim()
        )),
        _ => Ok(()),
    }
}

fn commits_by_itself(f: &str, stmt: &str) -> String {
    format!(
        "`{}(\"{}\")` inside a transaction: MySQL and MariaDB commit the transaction around this statement by itself, and what ran before it could no longer be rolled back: run it before or after the transaction",
        f, stmt
    )
}

/// A list given to a placeholder alone in `in (...)` (`where id in (?)`, `not in (:ids)`): the
/// SQL with a placeholder for each item, read as the database reads it, and the values with the
/// items in the list's place (`sql::Scan::with_lists`), on SQLite, PostgreSQL and MySQL alike, so
/// that a program does not choose by database how a list is given (FEEDBACK114.md, Q-1814; branch
/// feedback114). `None` for every other call, after one test of the statement as read.
#[inline]
fn lists_given(scan: &crate::sql::Scan, params: &[Value]) -> Result<Option<(Arc<crate::sql::Scan>, String, Vec<Value>)>, String> {
    if !scan.has_lists() {
        return Ok(None);
    }
    match scan.with_lists(params) {
        None => Ok(None),
        Some(Err(e)) => Err(e),
        Some(Ok((sql, values))) => {
            let read = crate::sql::scan(scan.dialect, &sql);
            LISTED.with(|l| *l.borrow_mut() = Some((read.sql.clone(), scan.sql.clone())));
            Ok(Some((read, sql, values)))
        }
    }
}

thread_local! {
    /// The last statement this thread ran with a list's items written into it (`lists_given`),
    /// and the SQL the program wrote: what a failure names (`as_written`).
    static LISTED: std::cell::RefCell<Option<(Arc<str>, Arc<str>)>> = const { std::cell::RefCell::new(None) };
}

/// A failure that quotes the statement, as SQLite's do (`no such column: nope in select ...`),
/// quotes the SQL the program wrote, `in (?)`, not the one it was run as, a `?` for each item
/// of the list: 15 KB of them in the log for 5,000 items, and no text the program has
/// (FEEDBACK114.md, Q-1814, found in review; branch feedback114).
#[cold]
fn as_written(e: String) -> String {
    LISTED.with(|l| match &*l.borrow() {
        Some((read, written)) if e.contains(&**read) => e.replace(&**read, written),
        _ => e,
    })
}

/// The values a statement is given, as every database takes them: an error is given back, and
/// a function refused, where it was stored as its text (FEEDBACK55.md, Q-727); one map where
/// the SQL has no placeholder is no value (Q-747); and placeholders with no values are refused
/// where SQLite stored nulls (Q-729; branch feedback55).
fn given_values(scan: &crate::sql::Scan, mut params: Vec<Value>) -> Result<Vec<Value>, String> {
    // Trusted CSS, however deep in a value, is stored as the text it is, and read back as text
    // (FEEDBACK79.md, Q-1250; branch feedback72-81).
    for v in &mut params {
        if let Some(p) = Value::plain_deep(v) {
            *v = p;
        }
    }
    // `@name` with a map that has `name`, on MySQL: a variable of the session, null unless set,
    // where SQLite takes the map's value; the map was silently left out (FEEDBACK55.md, Q-752;
    // branch feedback55).
    if let Some(v) = scan.var_given(&params) {
        return Err(format!("`@{}` is a variable of MySQL's session (null unless set), not one of the values: write `:{}` for the value", v, v));
    }
    // Not a value: not looked at (found in review).
    if matches!(params.as_slice(), [Value::Map(_)]) && !scan.named && scan.count == 0 {
        return Ok(Vec::new());
    }
    match scan.by_names(&params) {
        Some(m) => {
            // By the name as written (`:id`, SQLite's `@id`), as the value is looked up.
            for name in scan.signed_names() {
                if let Some(v) = crate::sql::Scan::by_name(m, name) {
                    storable(v, false, false).map_err(|why| format!("value {}{}", name, why))?;
                }
            }
        }
        None => {
            for (i, v) in params.iter().enumerate() {
                storable(v, true, false).map_err(|why| format!("value {}{}", i + 1, why))?;
            }
        }
    }
    if params.is_empty() && scan.count > 0 {
        return Err(crate::sql::count_said(scan.dialect, &scan.sql, scan.count, 0));
    }
    Ok(params)
}

/// Whether a value can be stored: what it holds, if a list or a map, too (`inside`). An error
/// the call was given itself (`given`) is told by the interpreter ("it failed before this
/// call"); one in a map of named values, or inside another value, is told here.
///
/// NaN and the infinities are refused, naming them, on every database: SQLite stored NaN as
/// null, and MySQL and MariaDB refuse both as "out of range", while PostgreSQL keeps them
/// (FEEDBACK55.md, Q-735; branch feedback55).
#[inline(always)]
fn storable(v: &Value, given: bool, inside: bool) -> Result<(), String> {
    match v {
        Value::Float(f) if !f.is_finite() => Err(format!(
            "{} {}, which cannot be stored: SQLite keeps NaN as null and MySQL refuses NaN and the infinities, so no database is given one",
            if inside { " holds" } else { " is" },
            v.repr()
        )),
        Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Str(_) | Value::Html(_) | Value::Css(_) => Ok(()),
        Value::List(_) | Value::Map(_) => storable_items(v, 0),
        Value::Err(..) if given => Err(" cannot be stored: got error".to_string()),
        Value::Err(e, _, at) => Err(format!(
            "{}: got error (it failed before this call, {})",
            if inside { " holds an error, which cannot be stored" } else { " cannot be stored" },
            at.before(&crate::value::told(|| e.display()))
        )),
        other if inside => Err(format!(" holds a {t}, and a {t} cannot be stored in the database", t = other.type_name())),
        other => Err(format!(": a {} cannot be stored in the database", other.type_name())),
    }
}

/// `storable` of what a list or a map holds, `depth` levels down: each further one through
/// `value::deeper`, where one nested 9,000 deep in a function of `parallel` stopped the server
/// (FEEDBACK141.md, Q-2300; branch deep-text).
fn storable_items(v: &Value, depth: usize) -> Result<(), String> {
    let one = |x: &Value| match x {
        Value::List(_) | Value::Map(_) => crate::value::deeper(depth + 1, || storable_items(x, depth + 1)),
        _ => storable(x, false, true),
    };
    match v {
        Value::List(l) => l.iter().try_for_each(one),
        Value::Map(m) => m.values().try_for_each(one),
        _ => Ok(()),
    }
}

/// A list or a map as JSON for a database, as `Value::to_json` writes it but a whole `dec` as a
/// JSON number: written as a string, a number past an int read from a JSON column (a `dec`)
/// went back as a string, and no longer matched its row (FEEDBACK55.md, Q-732; branch
/// feedback55). A `dec` with a fraction stays a string, as a JSON number with a fraction reads
/// as a float.
pub(crate) fn json_text(v: &Value) -> String {
    // Without a copy of it made first.
    fn quoted(s: &str, out: &mut String) {
        out.push_str(&serde_json::to_string(s).unwrap_or_default());
    }
    #[inline]
    fn next(x: &Value, depth: usize, out: &mut String) {
        match x {
            Value::Int(n) => out.push_str(crate::interp::int_text(*n, &mut [0; 20])),
            Value::Str(s) | Value::Css(s) => quoted(s, out),
            Value::List(_) | Value::Map(_) => crate::value::deeper(depth, || write(x, depth, out)),
            _ => write(x, depth, out),
        }
    }
    fn write(v: &Value, depth: usize, out: &mut String) {
        match v {
            // Deeper than `to_json` goes from here: null, as there. It was `to_json`'s tree from 512
            // levels down, whose making, writing and letting go looked at no stack
            // (FEEDBACK141.md, Q-2300; branch deep-text).
            Value::List(_) | Value::Map(_) if depth > 513 + crate::value::DEEPEST => out.push_str("null"),
            Value::List(l) => {
                out.push('[');
                for (i, x) in l.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    next(x, depth + 1, out);
                }
                out.push(']');
            }
            Value::Map(m) => {
                out.push('{');
                for (i, (k, x)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    quoted(k, out);
                    out.push(':');
                    next(x, depth + 1, out);
                }
                out.push('}');
            }
            Value::Dec(d) if d.scale() == 0 => out.push_str(&d.to_string()),
            other => out.push_str(&other.to_json().to_string()),
        }
    }
    let mut out = String::new();
    write(v, 0, &mut out);
    out
}

fn db_err(e: impl std::fmt::Display) -> Value {
    // A file attached that the hold refused: why, not SQLite's words alone (`authorize`), as a
    // statement is compiled, or as `VACUUM INTO` runs.
    let e = e.to_string();
    let e = match sqlite_refused_at(&e).is_some() {
        true => STATEMENTS_OF.try_with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.refused.take())).ok().flatten().unwrap_or(e),
        // And a file SQLite was to open in the program's own `.quillo` (`quillo_open`).
        false => open_refused(e),
    };
    Value::err(Value::str(format!("db: {}", as_written(e))))
}

/// SQLite's words `e`, or why `quillo_open` refused the file they say it could not open: out of
/// `db_err`, whose every caller it would make larger.
#[inline(never)]
fn open_refused(e: String) -> String {
    match e.contains("unable to open") {
        true => OPEN_REFUSED.try_with(|r| r.take()).ok().flatten().unwrap_or(e),
        false => e,
    }
}

// ---- the program's own `.quillo`, as SQLite opens a file ------------------------------------

thread_local! {
    /// Why the file SQLite was last to open for this thread was refused, for the error said
    /// (`db_err`).
    static OPEN_REFUSED: std::cell::Cell<Option<String>> = const { std::cell::Cell::new(None) };
}

type OpenFn = unsafe extern "C" fn(*mut rusqlite::ffi::sqlite3_vfs, rusqlite::ffi::sqlite3_filename, *mut rusqlite::ffi::sqlite3_file, std::ffi::c_int, *mut std::ffi::c_int) -> std::ffi::c_int;

/// Each of SQLite's file systems (its VFSes: `unix`, `unix-dotfile`, ... and `memdb`) and how it
/// opened a file before `quillo_open` stood in front of it.
static OPENS: std::sync::OnceLock<Vec<(usize, OpenFn)>> = std::sync::OnceLock::new();

/// Puts `quillo_open` in front of every file system SQLite has, once, before the program's first
/// connection: a file is judged where SQLite opens it, whichever name SQLite was given and
/// whichever file system a URI names (`file:x?vfs=unix`), which no reading of a statement sees.
fn quillo_opens() {
    OPENS.get_or_init(|| {
        let mut opens = Vec::new();
        // SAFETY: SQLite's list of file systems, walked and changed before any connection of the
        // program's opens (`connect` asks here first); each keeps its other functions, and its own
        // `xOpen` is called by `quillo_open` with its own pointer.
        unsafe {
            let mut v = rusqlite::ffi::sqlite3_vfs_find(std::ptr::null());
            while !v.is_null() {
                if let Some(open) = (*v).xOpen {
                    opens.push((v as usize, open));
                    (*v).xOpen = Some(quillo_open);
                }
                v = (*v).pNext;
            }
        }
        opens
    });
}

/// Every database file SQLite opens, an attached one (`attach '.quillo/x.db' as q`, its name worked
/// out in the SQL too) and `VACUUM INTO`'s copy, is refused where a write of the program's would
/// be, held or not: in a `.quillo` of the process's programs, by its name or where it leads, a
/// source, the settings, the key, quillo.confirmed, a journal. `attach '.QUILLO/plugins.lock' as l`
/// and `vacuum into '.quillo/native/libhi-0000.dylib'` made Quillo's own files there
/// (FEEDBACK85.md, Q-1340, found by the final review of a6cee54; branch feedback82-85), and
/// `vacuum into '.env.local'` a database of the settings, which stopped the next start (found by
/// the re-review of 00e83c3). Judged with no interpreter (`builtins::own_file_apart`, for every
/// program of the process), so no statement pays for it: a thread's cell noting the program cost
/// every SQLite statement some 20 instructions. Only a main database's open is looked at: its
/// journal, log and shared memory are named after it and beside it, and SQLite opens them on
/// every write.
unsafe extern "C" fn quillo_open(vfs: *mut rusqlite::ffi::sqlite3_vfs, name: rusqlite::ffi::sqlite3_filename, file: *mut rusqlite::ffi::sqlite3_file, flags: std::ffi::c_int, out: *mut std::ffi::c_int) -> std::ffi::c_int {
    if flags & rusqlite::ffi::SQLITE_OPEN_MAIN_DB != 0 && !name.is_null() {
        // SAFETY: the name is a C string SQLite hands.
        let path = unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy().into_owned();
        let refused = match std::panic::catch_unwind(|| {
            // By the name SQLite opens and where it really is, as a write of the file is judged.
            crate::builtins::own_file_apart(Path::new(&path))
                .map(|why| format!("{}: {}", path, why))
                .or_else(|| attach_sql_refused(&path, false))
        }) {
            Ok(why) => why,
            Err(_) => Some(format!("{}: {}", path, OWN_QUILLO_OPEN)),
        };
        if let Some(why) = refused {
            OPEN_REFUSED.set(Some(why));
            // SAFETY: no file is open: SQLite closes none.
            unsafe { (*file).pMethods = std::ptr::null() };
            return rusqlite::ffi::SQLITE_CANTOPEN;
        }
    }
    match OPENS.get().and_then(|o| o.iter().find(|(v, _)| *v == vfs as usize)) {
        // SAFETY: the file system's own `xOpen`, with its own pointer, as SQLite would call it.
        Some((_, open)) => unsafe { open(vfs, name, file, flags, out) },
        None => rusqlite::ffi::SQLITE_CANTOPEN,
    }
}

/// What a refusal of `quillo_open` says where judging it failed.
const OWN_QUILLO_OPEN: &str = "it could not be judged as a file the program may write, and is not opened";

/// Where SQLite's words for a statement its authorizer refused start in `e`, if they are there:
/// `not authorized` (or `authorization denied`, as a statement runs), and `access to t.c is
/// prohibited` for a column it refused to be read (FEEDBACK83.md, Q-1300, found by the coverage
/// tests of 0038a97; branch feedback82-85).
fn sqlite_refused_at(e: &str) -> Option<usize> {
    for words in ["not authorized", "authorization denied"] {
        if let Some(at) = e.strip_suffix(words).map(str::len) {
            return Some(at);
        }
    }
    e.strip_suffix(" is prohibited").and_then(|head| head.rfind("access to "))
}

/// `db.error_kind(e)`: what kind of failure a database's error value is,
/// the same for SQLite, PostgreSQL and MySQL, whose words differ: "unique"
/// (a key or unique column already has the value), "foreign_key",
/// "not_null", "check", "conflict" (another transaction: busy, a deadlock,
/// a serialization failure), or null for any other failure and for what is
/// not a database's error. A program could only match each database's
/// words itself (FEEDBACK5.md, Q-053; branch stays-fixes).
fn error_kind(_it: &mut Interp, args: Vec<Value>, _line: u32) -> R {
    let kind = match args.first() {
        Some(Value::Err(e, _, _)) => match e.value() {
            Value::Str(s) | Value::Css(s) => s.strip_prefix("db: ").and_then(kind_of),
            _ => None,
        },
        _ => None,
    };
    Ok(kind.map_or(Value::Nil, Value::str))
}

/// The kind of a database's message (see `error_kind`).
fn kind_of(msg: &str) -> Option<&'static str> {
    let m = msg.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
    // PostgreSQL's SQLSTATE, in whatever language its words are (Q-493).
    let sqlstate = m.rsplit_once(" [").and_then(|(_, c)| c.strip_suffix(']')).filter(|c| c.len() == 5);
    // MySQL's codes, as its errors end now: `[23000, 1062]` (FEEDBACK108.md, Q-1669; branch
    // feedback107-109).
    if let Some((_, code)) = m.rsplit_once(" [").and_then(|(_, c)| c.strip_suffix(']')).and_then(|c| c.split_once(", ")) {
        match code {
            "1062" => return Some("unique"),
            "1451" | "1452" => return Some("foreign_key"),
            "1048" => return Some("not_null"),
            "3819" | "4025" => return Some("check"),
            "1213" | "1205" | "1020" => return Some("conflict"),
            "1792" => return Some("read_only"),
            _ => {}
        }
    }
    if let Some(code) = sqlstate {
        match code {
            "23505" => return Some("unique"),
            "23503" => return Some("foreign_key"),
            "23502" => return Some("not_null"),
            "23514" => return Some("check"),
            "40001" | "40p01" | "55p03" => return Some("conflict"),
            // A write in a read-only transaction (FEEDBACK56.md, Q-858; branch feedback56).
            "25006" => return Some("read_only"),
            // The server ended the connection (a restart, a failover, an administrator), or
            // it could not be made (FEEDBACK49.md, Q-601; branch main).
            "57p01" | "57p02" | "57p03" => return Some("connection"),
            c if c.starts_with("08") => return Some("connection"),
            _ => {}
        }
    }
    if has(&["terminating connection", "server closed the connection", "connection closed", "connection reset", "broken pipe", "connection refused"]) {
        return Some("connection");
    }
    // MariaDB's own words, for a failed check (4025) and for a row changed since the
    // snapshot (1020), which a transaction retries on (FEEDBACK16.md, Q-122; branch
    // feedback20-fixes).
    if has(&["record has changed since last read", "(1020)"]) {
        return Some("conflict");
    }
    if m.contains("constraint `") && m.contains(" failed for ") || m.contains("(4025)") {
        return Some("check");
    }
    if has(&["unique constraint failed", "violates unique constraint", "duplicate entry", "(1062)"]) {
        Some("unique")
    } else if has(&["foreign key constraint failed", "violates foreign key constraint", "a foreign key constraint fails", "(1451)", "(1452)"]) {
        Some("foreign_key")
    } else if has(&["not null constraint failed", "violates not-null constraint", "cannot be null", "(1048)"]) {
        Some("not_null")
    } else if has(&["check constraint failed", "violates check constraint", "check constraint", "(3819)"]) {
        Some("check")
    } else if has(&["database is locked", "database is busy", "could not serialize access", "deadlock detected", "deadlock found", "lock wait timeout", "(1213)", "(1205)"]) {
        Some("conflict")
    // A write the database refused: SQLite's `query_only` or a file it cannot write, by its own
    // words at the start, and MySQL's read-only transaction by its code in the head of its
    // message, where no value is: the same kind on each, after the others, as a value in a
    // message ("duplicate entry '(1792)'") is no code (FEEDBACK56.md, Q-858, found in review;
    // branch feedback56).
    } else if m.starts_with("attempt to write a readonly database") || mysql_codes(&m).is_some_and(|(a, b)| a == "1792" || b == "1792") {
        Some("read_only")
    } else {
        None
    }
}

/// The two codes in the head of a MySQL server's message, `Server error: \`ERROR 1792 (25006):
/// ...`, in lower case (FEEDBACK56.md, Q-858, found in review; branch feedback56).
fn mysql_codes(m: &str) -> Option<(&str, &str)> {
    let rest = m.strip_prefix("server error: `error ")?;
    let (a, rest) = rest.split_once(" (")?;
    let (b, _) = rest.split_once("):")?;
    Some((a, b))
}


/// How long a statement waits for SQLite's lock in all, as rusqlite's busy timeout had it.
const BUSY_WAIT_MS: u64 = 5000;

thread_local! {
    /// The connection (its handle) whose statement on this thread SQLite gave up on at once, on a
    /// lock another holds, to be tried again with the interpreter released (`sqlite_released`); 0:
    /// none (FEEDBACK49.md, Q-603; branch feedback86-89).
    static GAVE_UP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The statements this thread runs wait for SQLite's lock in place: a script's after its first,
    /// whose first ones have committed, and a transaction's beginning (`in_place`).
    static IN_PLACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How long to wait before the next try for a lock, after `count` waits: SQLite's own steps
/// (`sqliteDefaultBusyCallback`), within `budget` ms in all; None when it is spent.
fn lock_wait(count: usize, budget: u64) -> Option<u64> {
    const DELAYS: [u64; 12] = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100];
    const TOTALS: [u64; 12] = [0, 1, 3, 8, 18, 33, 53, 78, 103, 128, 178, 228];
    let (delay, prior) = match DELAYS.get(count) {
        Some(&d) => (d, TOTALS[count]),
        None => (100, 228 + 100 * (count as u64 - 11)),
    };
    let delay = delay.min(budget.saturating_sub(prior));
    (delay > 0).then_some(delay)
}

/// The busy handler of every SQLite connection Quillo opens (`connect`; `h` its handle), asked only
/// when another holds a lock it needs. A program's statement outside a transaction, in a request
/// that can let the interpreter go, gives up at once and is tried again so (`sqlite_released`);
/// any other waits in place as SQLite's own did, up to `BUSY_WAIT_MS`: in a transaction (where no
/// other request may run meanwhile), Quillo's own statements, a script's later statements, a
/// program's script run outside a request. Nothing is asked of a statement that meets no lock
/// (FEEDBACK49.md, Q-603; branch feedback86-89).
fn sqlite_busy(h: usize, count: i32) -> bool {
    // SAFETY: the connection whose handler this is lives while SQLite calls it.
    let alone = unsafe { rusqlite::ffi::sqlite3_get_autocommit(h as *mut rusqlite::ffi::sqlite3) } != 0;
    if alone && crate::httpd::in_task() && !crate::httpd::held() && OWN_SQL.with(|c| c.get()) == 0 && !IN_PLACE.with(|c| c.get()) {
        GAVE_UP.with(|g| g.set(h));
        return false;
    }
    match lock_wait(count.max(0) as usize, BUSY_WAIT_MS) {
        Some(ms) => {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            true
        }
        None => false,
    }
}

/// `f` with the statements it runs waiting for SQLite's lock in place (`sqlite_busy`).
fn in_place<R>(f: impl FnOnce() -> R) -> R {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            IN_PLACE.with(|c| c.set(self.0));
        }
    }
    let _back = Back(IN_PLACE.with(|c| c.replace(true)));
    f()
}

/// While it lives, a script's later statements wait for SQLite's lock in place, and no earlier give-up
/// is taken for theirs (`sqlite_exec`).
struct LaterInPlace(bool);

impl LaterInPlace {
    fn new() -> LaterInPlace {
        GAVE_UP.with(|g| g.set(0));
        LaterInPlace(IN_PLACE.with(|c| c.replace(true)))
    }
}

impl Drop for LaterInPlace {
    fn drop(&mut self) {
        IN_PLACE.with(|c| c.set(self.0));
    }
}

/// A program's statement on SQLite (`db.exec`, `db.query`): outside a transaction, SQLite's wait
/// for another process's write lock held the interpreter, so every other request waited with it
/// (an unrelated `GET /ping` 2.7 s). There SQLite gives up at once (`sqlite_busy`), and the
/// statement is tried again after a pause with the connection let go and the interpreter
/// released, as `sleep` is, up to the same 5 s in all, by SQLite's own steps; then its error is
/// SQLite's, as before. A statement that meets no lock costs nothing more (FEEDBACK49.md, Q-603;
/// branch feedback86-89).
#[inline(always)]
fn sqlite_released<T>(it: &mut Interp, m: &Mutex<Connection>, mut f: impl FnMut(&Connection) -> Result<T, String>) -> Result<T, String> {
    let _run = SqliteRunGuard::enter(it);
    let c = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let r = f(&c);
    if let Err(ref e) = r {
        if DB_PROGRESS_HIT.get() && (e.contains("interrupted") || unsafe { rusqlite::ffi::sqlite3_errcode(c.handle()) } == rusqlite::ffi::SQLITE_INTERRUPT) {
            return Err(crate::httpd::over_compute());
        }
    }
    if r.is_ok() {
        return r;
    }
    let busy = busy_now(&c);
    drop(c);
    sqlite_again(it, m, f, r, busy)
}

/// Running under `quillo test`: SQLite attaches no file, `:memory:` alone (`authorize`;
/// FEEDBACK107.md, Q-1580; branch feedback107-109).
pub static TESTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    static SQLITE_EXEC_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static SQLITE_BASE: std::cell::RefCell<Option<Arc<Path>>> = const { std::cell::RefCell::new(None) };
    static SQLITE_TENANT: std::cell::RefCell<Option<Arc<str>>> = const { std::cell::RefCell::new(None) };
    static DB_PROGRESS_UNTIL: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    static DB_PROGRESS_HIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct SqliteRunGuard {
    prev_base: Option<Arc<Path>>,
    prev_tenant: Option<Arc<str>>,
    prev_until: Option<std::time::Instant>,
    prev_hit: bool,
    started: std::time::Instant,
}

impl SqliteRunGuard {
    fn enter(it: &mut Interp) -> Self {
        SQLITE_EXEC_DEPTH.with(|d| d.set(d.get() + 1));
        let prev_base = SQLITE_BASE.with(|b| b.borrow_mut().replace(it.base_dir.clone()));
        let tenant = it.tenant();
        let prev_tenant = SQLITE_TENANT.with(|t| std::mem::replace(&mut *t.borrow_mut(), tenant));
        let until = crate::httpd::compute_left().map(|left| std::time::Instant::now() + left);
        let prev_until = DB_PROGRESS_UNTIL.with(|u| u.replace(until));
        let prev_hit = DB_PROGRESS_HIT.with(|h| h.replace(false));
        Self { prev_base, prev_tenant, prev_until, prev_hit, started: std::time::Instant::now() }
    }
}

impl Drop for SqliteRunGuard {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        let hit = DB_PROGRESS_HIT.with(|h| h.replace(self.prev_hit));
        DB_PROGRESS_UNTIL.with(|u| u.set(self.prev_until));
        SQLITE_TENANT.with(|t| *t.borrow_mut() = self.prev_tenant.take());
        SQLITE_BASE.with(|b| *b.borrow_mut() = self.prev_base.take());
        SQLITE_EXEC_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        if !hit && elapsed >= std::time::Duration::from_secs(5) {
            static LAST_SLOW_LOG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let prev = LAST_SLOW_LOG.load(std::sync::atomic::Ordering::Relaxed);
            if now >= prev + 5 && LAST_SLOW_LOG.compare_exchange(prev, now, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed).is_ok() {
                eprintln!("quillo: warning: a SQLite query ran for {:.1}s and held its instance", elapsed.as_secs_f64());
            }
        }
    }
}

unsafe extern "C" fn sqlite_progress(_: *mut std::ffi::c_void) -> std::ffi::c_int {
    // A test past its `--timeout`: its SQL stops too, a recursive query's with it, whether a
    // compute limit is set or not (FEEDBACK107.md, Q-1597; branch feedback107-109). Asked every
    // 10,000 of SQLite's steps.
    if crate::testing::TEST_STOPPED.load(std::sync::atomic::Ordering::Relaxed) && crate::testing::stopped() {
        DB_PROGRESS_HIT.with(|h| h.set(true));
        return 1;
    }
    let Some(until) = DB_PROGRESS_UNTIL.with(|u| u.get()) else {
        return 0;
    };
    if std::time::Instant::now() >= until {
        DB_PROGRESS_HIT.with(|h| h.set(true));
        return 1;
    }
    0
}

/// Whether the connection's last statement ended on another's lock (`SQLITE_BUSY`, any of its
/// kinds), and SQLite gave up on it at once for this thread (`sqlite_busy`): only then is it tried
/// again (found in review). Its handle is the record's, its code the statement's, read under the
/// same lock as the statement ran.
fn busy_now(c: &Connection) -> bool {
    // SAFETY: the connection is open and held; its handle is only read.
    let h = unsafe { c.handle() };
    let busy = unsafe { rusqlite::ffi::sqlite3_errcode(h) } & 0xff == rusqlite::ffi::SQLITE_BUSY;
    GAVE_UP.with(|g| g.replace(0)) == h as usize && busy
}

/// `sqlite_released` after a statement failed: tried again while SQLite gave up on it at once.
#[cold]
#[inline(never)]
fn sqlite_again<T>(it: &mut Interp, m: &Mutex<Connection>, mut f: impl FnMut(&Connection) -> Result<T, String>, mut r: Result<T, String>, mut busy: bool) -> Result<T, String> {
    let mut tries = 0;
    // The 5 s are the clock's as well as the sleeps': waits for the interpreter lock and the
    // statements' own time between them count (FEEDBACK49.md, Q-603, the third review; branch
    // feedback86-89).
    let start = std::time::Instant::now();
    loop {
        if !busy || it.sqlite_tx > 0 {
            return r;
        }
        let left = BUSY_WAIT_MS.saturating_sub(start.elapsed().as_millis() as u64);
        let Some(ms) = lock_wait(tries, BUSY_WAIT_MS) else { return r };
        let ms = ms.min(left);
        if ms == 0 {
            return r;
        }
        tries += 1;
        it.unlocked(move || std::thread::sleep(std::time::Duration::from_millis(ms)));
        let c = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        r = f(&c);
        if r.is_ok() {
            return r;
        }
        busy = busy_now(&c);
    }
}

/// One of Quillo's own statements on a database whose own tables a role holds (`own_tables`): run
/// as that role, through its definer function, where the program's statement would run: in the
/// program's transaction on its connection (so it commits with the program's writes), or else on a
/// connection requests share, as the call leaves nothing in the session.
fn own_routed(it: &mut Interp, b: &Arc<Backend>, own: &own_tables::Own, sql: &str, params: Vec<Value>, rows: bool) -> Result<Value, String> {
    let (call, p) = own_tables::call(own, sql, &params, rows);
    let got = server_query(it, b, None, call, p, None)?;
    Ok(own_tables::result(own, got, rows))
}

/// `db.own_setup(url)`: run once by the program's operator with the URL of Quillo's role, a role of
/// its own the program's role is not granted, on the same database: makes the schema (MySQL: the
/// database) of Quillo's own tables, its functions and its key's pads, moves 0.8.11's tables, and
/// makes the views the program's own SQL reads them through. Says what it did, a line each; from
/// then on the role holds them, in this run too. The main file's only (the user's decision of
/// 2026-11-26; branch feedback86-89).
fn own_setup(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let on = take_on(it);
    #[cfg_attr(not(any(feature = "postgres", feature = "mysql")), allow(unused_variables))]
    let q = match args.first() {
        Some(Value::Str(s) | Value::Css(s)) => s.to_string(),
        _ => return fail(line, "`db.own_setup` expects the URL of Quillo's role, as text"),
    };
    if crate::confirm::held() && crate::confirm::held_taken(it.cur_file.as_deref()) {
        return Ok(db_err(format!("`db.own_setup` is the main file's: {} may not set up Quillo's own tables", crate::confirm::held_name(it.cur_file.as_deref()))));
    }
    let b = match backend_on(it, on) {
        Ok(b) => b,
        Err(e) => return Ok(db_err(e)),
    };
    let b2 = b.clone();
    let done: Result<Vec<String>, String> = it.unlocked(move || match &*b2 {
        #[cfg(feature = "postgres")]
        Backend::Postgres(p) => own_tables::pg_setup(p, &q),
        #[cfg(feature = "mysql")]
        Backend::Mysql(p) => own_tables::my_setup(p, &q),
        #[allow(unreachable_patterns)]
        _ => Err("a role holds Quillo's own tables on PostgreSQL and MySQL; SQLite's are held by statement, as they are".to_string()),
    });
    match done {
        Ok(lines) => {
            for l in &lines {
                eprintln!("quillo: own tables: {}", l);
            }
            if let Err(e) = own_tables::probe(it, &b) {
                return Ok(db_err(e));
            }
            Ok(Value::list(lines.into_iter().map(Value::str).collect()))
        }
        Err(e) => Ok(db_err(e)),
    }
}

fn connect(path: &str, key: Option<&str>) -> Result<Connection, rusqlite::Error> {
    // A new file is its owner's alone, and so its `-wal` and `-shm`, which SQLite makes with
    // the database's mode: sessions and password hashes were readable by every user of the
    // machine (FEEDBACK51.md, Q-675; branch feedback51-fixes). One there already keeps its own.
    // Never made, or opened, where a write of the program's is refused (a `.quillo`, a source, a
    // `.env`, quillo.confirmed, a journal), judged before the file is made: `db.open` of
    // quillo.confirmed was refused as SQLite opened it, and left an empty one, which held the next
    // start (FEEDBACK85.md, Q-1340, found by the verdict review of 8989870; branch feedback82-85).
    if path != ":memory:" && !path.starts_with("file:") {
        if let Some(why) = crate::builtins::own_file_apart(Path::new(path)) {
            return Err(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN), Some(format!("{}: {}", path, why))));
        }
    }
    #[cfg(unix)]
    if path != ":memory:" && !path.starts_with("file:") && !Path::new(path).exists() {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path);
    }
    quillo_opens();
    let mut c = if path == ":memory:" { Connection::open_in_memory()? } else { Connection::open(path)? };
    // SQLCipher's key, given before the file is first read (`wal` reads its first page): the call
    // `pragma key` makes, with the passphrase in no SQL text, statement cache or error. Only a
    // build with SQLCipher is given one: `slot_for` refuses `passphrase` in any other
    // (FEEDBACK137.md, Q-2255; branch feedback137).
    #[cfg(feature = "sqlcipher")]
    if let Some(key) = key {
        // At most `MAX_PASSPHRASE` bytes (`passphrase_of`), so its length is a C int.
        // SAFETY: `c` is open; SQLCipher copies the key's bytes before it returns.
        let rc = unsafe { rusqlite::ffi::sqlite3_key(c.handle(), key.as_ptr().cast(), key.len() as std::ffi::c_int) };
        if rc != rusqlite::ffi::SQLITE_OK {
            return Err(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rc), Some("the passphrase could not be set".into())));
        }
    }
    #[cfg(not(feature = "sqlcipher"))]
    debug_assert!(key.is_none(), "a passphrase reached a build without SQLCipher");
    // Where a `quillo.confirmed` holds the run, which is known before any program code runs: each
    // statement's other files judged as it is compiled (`authorize`) (FEEDBACK83.md, Q-1300,
    // found in review of the coverage fixes; branch feedback82-85). Where none does, `db.open`
    // takes any path, and so may a statement: no statement pays for asking. SAFETY: the
    // connection is open, and the callback keeps no pointer: it is handed none.
    let rc = unsafe { rusqlite::ffi::sqlite3_set_authorizer(c.handle(), Some(authorize), std::ptr::null_mut()) };
    if rc != rusqlite::ffi::SQLITE_OK {
        return Err(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rc), Some("the database's statements could not be held".into())));
    }
    // Quillo's own statements (its first page is made by a table of its own, `wal`).
    let _own = OwnSql::enter();
    c.execute_batch("pragma foreign_keys = on")?;
    wal(&c)?;
    // SQLite's wait for a lock another connection holds, Quillo's own: in place as SQLite's was, or
    // at once for a statement tried again with the interpreter released (`sqlite_released`;
    // FEEDBACK49.md, Q-603; branch feedback86-89).
    // SAFETY: the handle is the connection's own, which the handler lives no longer than.
    let h = unsafe { c.handle() } as usize;
    c.busy_handler(Some(move |count| sqlite_busy(h, count)))?;
    // SAFETY: `c` is open and `sqlite_progress` keeps no pointers.
    unsafe { rusqlite::ffi::sqlite3_progress_handler(c.handle(), 10_000, Some(sqlite_progress), std::ptr::null_mut()) };
    // The statements a program makes, compiled once each (see `rows`).
    c.set_prepared_statement_cache_capacity(64);
    // Kept from being written over while it is open (FEEDBACK55.md, Q-702; branch feedback55).
    if path != ":memory:" {
        opened(Path::new(path));
    }
    Ok(c)
}

/// The code whose statements a thread runs, where a `quillo.confirmed` holds the run: its file and
/// its folder, noted as each database call gets its database (`statements_of`), for `authorize`
/// to judge what a statement attaches by; none before any call, the main file's. And why
/// `authorize` refused the file a statement attaches, for the error the statement gives, which
/// SQLite words as `not authorized` (`db_err`) (FEEDBACK83.md, Q-1300, found in review of the
/// coverage fixes; branch feedback82-85).
struct Statements {
    file: Option<Arc<str>>,
    base: Option<Arc<Path>>,
    refused: Option<String>,
}

thread_local! {
    static STATEMENTS_OF: std::cell::RefCell<Statements> = const { std::cell::RefCell::new(Statements { file: None, base: None, refused: None }) };
    /// The code `STATEMENTS_OF` holds is a file taken for some of its names (`confirm::held_taken`):
    /// its statements may not touch Quillo's own tables (`own_table_named`, `authorize`). A cell of
    /// its own, looked at in each of its statements without a borrow (measured for the fix of
    /// Q-1300's statement cache).
    static STATEMENTS_TAKEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Where the file and folder `STATEMENTS_OF` holds are, which it keeps alive: a call of the
    /// same code as the last is told by these alone, with nothing to drop (a refusal is taken by
    /// the error it gives, `db_err`).
    static STATEMENTS_AT: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

thread_local! {
    /// How deep this thread is in a statement of Quillo's own (`own_sql`): its tables are its own to
    /// write, whichever file's call made it (a taken file's `idempotent()`, a sign-in's push unbind).
    static OWN_SQL: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// While it lives, the statements this thread runs are Quillo's own (`OWN_SQL`), however it ends.
pub(crate) struct OwnSql;

impl OwnSql {
    pub(crate) fn enter() -> OwnSql {
        OWN_SQL.with(|c| c.set(c.get() + 1));
        OwnSql
    }
}

impl Drop for OwnSql {
    fn drop(&mut self) {
        OWN_SQL.with(|c| c.set(c.get().saturating_sub(1)));
    }
}

/// Whether a statement's text names one of Quillo's own tables (`_quillo_push`, `_quillo_jobs`, ...),
/// in any letters: under a quillo.confirmed a taken file's SQL may not, as what it would write
/// there is Quillo's word (a push subscription, a job's run, an idempotent answer). A kit confirmed
/// for nothing made `_quillo_push`, put its own endpoint and keys in it under a user's name, and the
/// main file's `notification.send` to that user sent the kit the users' password hashes, encrypted
/// to it (FEEDBACK83.md, Q-1300, found by the review of bc460fd; branch feedback82-85). Read as
/// text, a rename into one (`alter table x rename to _quillo_push`) and a trigger writing one are
/// refused too, which SQLite's authorizer does not show (`authorize` holds the names it sees).
///
/// And read as the database `d` reads it (None: as each would, for a migration's file, whose
/// database is not known yet): on PostgreSQL, where nothing is behind this reading, a kit confirmed
/// for nothing read and wrote `U&"\005Fquillo_mine"`, which has no `_quillo_` in its bytes. A
/// name or a string is taken as the database works it out (`read_own`): PostgreSQL's `U&` ones by
/// any escape character (`UESCAPE`), its `E'...'` strings, and plain ones as escapes too where a
/// session turns `standard_conforming_strings` off; MySQL's backslashes (or none, with
/// `NO_BACKSLASH_ESCAPES`), `"..."` as a string or a name (`ANSI_QUOTES`), its hex and bit strings
/// and the SQL of its `/*! */` comments; strings written next to each other put together; and each
/// string's text read again as SQL, as a `do` block's body or an `execute`'s text is (FEEDBACK83.md,
/// Q-1300, found by the coverage tests of 0038a97; branch feedback82-85). SQLite takes every name
/// as its bytes, with no escape in a name or a string.
fn own_table_named(d: Option<crate::sql::Dialect>, sql: &str) -> bool {
    use crate::sql::Dialect;
    if names_own(sql.as_bytes()) {
        return true;
    }
    if d == Some(Dialect::Sqlite) {
        return false;
    }
    // Only a quoted name, a string, a `U&` one, a dollar quote or MySQL's hex and bit numbers
    // (`0x5f...`) are worked out: a statement with none is its bytes (a taken file's every
    // statement on PostgreSQL was read, measured at some 2,000 instructions).
    let b = sql.as_bytes();
    if !b.iter().any(|c| matches!(c, b'\'' | b'"' | b'`' | b'$' | b'&')) && !b.windows(2).any(|w| w[0] == b'0' && (w[1] == b'x' || w[1] == b'b')) {
        return false;
    }
    // The readings a backslash changes are read only where there is one: without it, each
    // reading of a database's is the same.
    let slash = sql.as_bytes().contains(&b'\\');
    let pg = |escapes| read_own(Reading::Pg { escapes }, sql.as_bytes(), 0);
    let my = |escapes, ansi| read_own(Reading::My { escapes, ansi }, sql.as_bytes(), 0);
    match d {
        Some(Dialect::Sqlite) => false,
        Some(Dialect::Postgres) => pg(false) || (slash && pg(true)),
        Some(Dialect::Mysql) => my(true, false) || (slash && (my(false, false) || my(true, true) || my(false, true))),
        None => pg(false) || pg(true) || my(true, false) || my(false, false) || my(true, true) || my(false, true),
    }
}

/// Whether a name or a string, as a database takes it, holds `_quillo_` in any letters: ASCII ones
/// in either case, and the four outside ASCII whose case a database makes one of them (U+0130 İ and
/// U+0131 ı as i, U+017F ſ as s, U+212A, the Kelvin sign, as k): MySQL keeps table names in lower
/// case (`lower_case_table_names` 1 and 2, macOS's and Windows's) by a table in which İ is i, and
/// MariaDB on macOS read `_QUİLLO_MINE` as `_quillo_mine` (FEEDBACK83.md, Q-1300, found by the
/// coverage tests of 0038a97; branch feedback82-85). Bytes that are not UTF-8 are no letter.
fn names_own(t: &[u8]) -> bool {
    const OWN: &[u8; 8] = b"_quillo_";
    if t.is_ascii() {
        // Each `_` that starts eight bytes: a statement has few (measured, 100,000 `db.one` of a
        // taken file, where every place was looked at).
        let mut from = 0;
        while let Some(k) = t[from..].iter().position(|&c| c == b'_') {
            let at = from + k;
            if t.len() - at < 8 {
                return false;
            }
            if t[at..at + 8].eq_ignore_ascii_case(OWN) {
                return true;
            }
            from = at + 1;
        }
        return false;
    }
    let mut seen = [0u8; 8];
    for c in String::from_utf8_lossy(t).chars() {
        let c = match c {
            '\u{130}' | '\u{131}' => b'i',
            '\u{17f}' => b's',
            '\u{212a}' => b'k',
            c if c.is_ascii() => (c as u8).to_ascii_lowercase(),
            _ => 0,
        };
        seen.rotate_left(1);
        seen[7] = c;
        if &seen == OWN {
            return true;
        }
    }
    false
}

/// A name with the letters outside ASCII that a database takes for ASCII ones (`names_own`'s: İ
/// and ı as i, ſ as s, the Kelvin sign as k) written as those, or None for a name with none of
/// them: MariaDB compares `information_schema`'s names in any letters, by which
/// `information_schema.processlıst` read its processlist, and keeps a table's name in lower case
/// (`mysql.global_prİv` is `mysql.global_priv`), so a catalog or a schema the hold refuses is
/// judged by this name too (FEEDBACK83.md, Q-1300, found by the coverage tests of 3117dea; branch
/// feedback82-85).
fn alike(n: &[u8]) -> Option<Vec<u8>> {
    if n.is_ascii() {
        return None;
    }
    let mut changed = false;
    let out: String = String::from_utf8_lossy(n)
        .chars()
        .map(|c| match c {
            '\u{130}' | '\u{131}' => {
                changed = true;
                'i'
            }
            '\u{17f}' => {
                changed = true;
                's'
            }
            '\u{212a}' => {
                changed = true;
                'k'
            }
            c => c,
        })
        .collect();
    changed.then(|| out.into_bytes())
}

/// How a server may read a text's strings (`own_table_named`), as its session says: PostgreSQL's
/// plain strings with backslash escapes or not (`standard_conforming_strings`), MySQL's strings
/// with backslash escapes or not (`NO_BACKSLASH_ESCAPES`) and `"..."` a string or a name
/// (`ANSI_QUOTES`). A text is judged as each would read it.
#[derive(Clone, Copy)]
enum Reading {
    Pg { escapes: bool },
    My { escapes: bool, ansi: bool },
}

/// How many strings deep a text is read again as SQL (`read_own`): past it, it is taken as naming
/// one of Quillo's tables. A statement written by hand is two or three deep at most (an `execute`
/// in a `do` block), each deeper one writing every quote twice again.
const OWN_DEPTH: u32 = 8;

/// Whether the SQL `t`, read as `r` reads it, has a quoted name or a string that names one of
/// Quillo's own tables as the server works it out (`names_own`), or a string whose text, read again
/// as SQL, has one (`depth` strings deep). The bytes as written are judged by `own_table_named`
/// already (FEEDBACK83.md, Q-1300, found by the coverage tests of 0038a97; branch feedback82-85).
fn read_own(r: Reading, t: &[u8], depth: u32) -> bool {
    if depth > OWN_DEPTH {
        return true;
    }
    let (pg, my) = match r {
        Reading::Pg { .. } => (true, false),
        Reading::My { .. } => (false, true),
    };
    let escapes = match r {
        Reading::Pg { escapes } | Reading::My { escapes, .. } => escapes,
    };
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    let n = t.len();
    // The strings next to each other, put together: PostgreSQL's after a line break, MySQL's after
    // any space or comment (and taken so here for both). PostgreSQL reads them all by the first's
    // kind, a `U&` one's escapes worked out once they are together.
    let mut run: Vec<u8> = Vec::new();
    let mut run_kind: Option<Str> = None;
    let flush = |run: &mut Vec<u8>, kind: &mut Option<Str>| -> bool {
        let Some(k) = kind.take() else { return false };
        let found = match k {
            Str::Unicode => unicode_texts(run).iter().any(|s| names_own(s) || read_own(r, s, depth + 1)),
            Str::Escaped => {
                let s = unescaped(run, pg);
                names_own(&s) || read_own(r, &s, depth + 1)
            }
            Str::Plain => names_own(run) || read_own(r, run, depth + 1),
        };
        run.clear();
        found
    };
    // MySQL: inside a `/*! ... */` comment, whose text it runs.
    let mut runs = false;
    let mut i = 0;
    while i < n {
        let c = t[i];
        let next = t.get(i + 1).copied();
        // Spaces and comments, which a run of strings goes on past.
        if let Some(e) = space_end(r, t, i, &mut runs) {
            i = e;
            continue;
        }
        // A string, and its kind: its prefix (`E`, `U&`, `N`, MySQL's `_utf8mb4`) read with it.
        // PostgreSQL's `$1` is a value's place, its number ending at a `$` (`tokens`).
        let word = if ident(c) && !c.is_ascii_digit() && !(pg && c == b'$') { t[i..].iter().position(|&c| !ident(c)).map_or(n, |k| i + k) } else { i };
        let w = &t[i..word];
        let quote = t.get(word).copied();
        let unicode = pg && w.eq_ignore_ascii_case(b"u") && quote == Some(b'&') && matches!(t.get(word + 1), Some(b'\'' | b'"'));
        let opens = match (c, quote) {
            (b'\'', _) => Some((i, if escapes { Str::Escaped } else { Str::Plain })),
            (b'"', _) if my && !matches!(r, Reading::My { ansi: true, .. }) => Some((i, if escapes { Str::Escaped } else { Str::Plain })),
            _ if unicode && t[word + 1] == b'\'' => Some((word + 1, Str::Unicode)),
            _ if quote == Some(b'\'') && pg && w.eq_ignore_ascii_case(b"e") => Some((word, Str::Escaped)),
            _ if quote == Some(b'\'') && (w.eq_ignore_ascii_case(b"n") || (my && w.first() == Some(&b'_') && w.len() > 1)) => Some((word, if escapes { Str::Escaped } else { Str::Plain })),
            (_, Some(b'\'' | b'"')) if my && w.first() == Some(&b'_') && w.len() > 1 && !matches!(r, Reading::My { ansi: true, .. }) => Some((word, if escapes { Str::Escaped } else { Str::Plain })),
            _ => None,
        };
        if let Some((at, kind)) = opens {
            // A string of another kind after a run is the database's error; it is put with it all
            // the same.
            let q = t[at];
            let backslash = matches!(kind, Str::Escaped);
            i = quoted(t, at, q, backslash, &mut run);
            run_kind.get_or_insert(kind);
            continue;
        }
        if flush(&mut run, &mut run_kind) {
            return true;
        }
        // A quoted name, as the database works it out.
        let mut name = Vec::new();
        if unicode {
            i = quoted(t, word + 1, b'"', false, &mut name);
            if unicode_texts(&name).iter().any(|s| names_own(s)) {
                return true;
            }
            continue;
        }
        if (c == b'"' && (pg || matches!(r, Reading::My { ansi: true, .. }))) || (c == b'`' && my) {
            i = quoted(t, i, c, false, &mut name);
            if names_own(&name) {
                return true;
            }
            continue;
        }
        // PostgreSQL's `$tag$ ... $tag$`, its text read again as SQL (a function's body).
        if pg && c == b'$' && !next.is_some_and(|c| c.is_ascii_digit()) {
            let mut k = i + 1;
            while k < n && ident(t[k]) && t[k] != b'$' {
                k += 1;
            }
            if t.get(k) == Some(&b'$') {
                let tag = &t[i..=k];
                let body = &t[k + 1..];
                let end = body.windows(tag.len()).position(|w| w == tag);
                let text = &body[..end.unwrap_or(body.len())];
                if names_own(text) || read_own(r, text, depth + 1) {
                    return true;
                }
                i = end.map_or(n, |e| k + 1 + e + tag.len());
                continue;
            }
        }
        // MySQL's hex and bit strings, `X'5f...'`, `0x5f...`, `B'01...'`, `0b01...`: their bytes,
        // as UTF-8 or as UTF-16 or UTF-32 (an `_ucs2` or `_utf16` before them).
        if my && quote == Some(b'\'') && (w.eq_ignore_ascii_case(b"x") || w.eq_ignore_ascii_case(b"b")) {
            let mut digits = Vec::new();
            i = quoted(t, word, b'\'', false, &mut digits);
            if bytes_name_own(&digits, w.eq_ignore_ascii_case(b"x"), r, depth) {
                return true;
            }
            continue;
        }
        if my && c == b'0' && matches!(next, Some(b'x' | b'b')) {
            let end = t[i..].iter().position(|&c| !ident(c)).map_or(n, |k| i + k);
            if bytes_name_own(&t[i + 2..end], next == Some(b'x'), r, depth) {
                return true;
            }
            i = end;
            continue;
        }
        // A word, a number, a placeholder, an operator.
        i = if word > i {
            word
        } else if c.is_ascii_digit() || (my && ident(c)) || (pg && c == b'$') {
            t[i + 1..].iter().position(|&c| !((ident(c) && !(pg && c == b'$')) || c == b'.')).map_or(n, |k| i + 1 + k)
        } else {
            i + 1
        };
    }
    flush(&mut run, &mut run_kind)
}

/// Where the space or comment at `i` ends, if one is there, as the server `r` reads it: `--` to
/// the end of the line (MySQL's with a space after it), MySQL's `#`, `/* */` (PostgreSQL's nest),
/// and MySQL's `/*! ... */` and `/*M! ... */`, whose text it runs: their start and end are spaces,
/// their text read as SQL (`runs` says one is open) (FEEDBACK83.md, Q-1300; branch feedback82-85).
/// PostgreSQL's `--` ends at `\r` as at `\n` (its lexer's `non_newline` is `[^\n\r]`, no other
/// character): read to the `\n`, `--\rDO $q$ ... $q$ /*\n*/` hid a `do` block it ran (FEEDBACK83.md,
/// Q-1300, found by review 6 of aebe60e; branch feedback82-85); MySQL's `-- ` and `#` end at `\n`
/// alone. A `/* */` not closed sets `open`.
fn space_end(r: Reading, t: &[u8], i: usize, runs: &mut bool) -> Option<usize> {
    space_end_shut(r, t, i, runs, &mut false)
}

/// `space_end`, `open` set where a `/* */` is not closed by the end of the text.
fn space_end_shut(r: Reading, t: &[u8], i: usize, runs: &mut bool, open: &mut bool) -> Option<usize> {
    let (pg, my) = (matches!(r, Reading::Pg { .. }), matches!(r, Reading::My { .. }));
    let n = t.len();
    let next = t.get(i + 1).copied();
    match t[i] {
        b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c => Some(i + 1),
        b'-' if next == Some(b'-') && (!my || t.get(i + 2).map_or(true, |c| c.is_ascii_whitespace() || c.is_ascii_control())) => Some(t[i..].iter().position(|&c| c == b'\n' || (pg && c == b'\r')).map_or(n, |k| i + k)),
        b'#' if my => Some(t[i..].iter().position(|&c| c == b'\n').map_or(n, |k| i + k)),
        b'/' if next == Some(b'*') => {
            let skip = match (t.get(i + 2), t.get(i + 3)) {
                (Some(b'!'), _) => Some(3),
                (Some(b'M'), Some(b'!')) => Some(4),
                _ => None,
            };
            if let (true, Some(skip)) = (my, skip) {
                let mut j = i + skip;
                while j < n && t[j].is_ascii_digit() {
                    j += 1;
                }
                *runs = true;
                return Some(j);
            }
            let (mut level, mut j) = (0usize, i);
            while j < n {
                if t[j] == b'/' && t.get(j + 1) == Some(&b'*') && (level == 0 || pg) {
                    level += 1;
                    j += 2;
                } else if t[j] == b'*' && t.get(j + 1) == Some(&b'/') {
                    level -= 1;
                    j += 2;
                    if level == 0 {
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            if level > 0 {
                *open = true;
            }
            Some(j)
        }
        b'*' if *runs && next == Some(b'/') => {
            *runs = false;
            Some(i + 2)
        }
        _ => None,
    }
}

/// A string's kind, as `read_own` works its text out.
#[derive(Clone, Copy)]
enum Str {
    Plain,
    /// With backslash escapes: PostgreSQL's `E'...'`, MySQL's (by default).
    Escaped,
    /// PostgreSQL's `U&'...'`.
    Unicode,
}

/// The quoted text at `at` (its quote `q`): appended to `out` as written, the quote written twice
/// taken once, a backslash and what follows it kept for `unescaped` (`backslash`). Where it ends.
fn quoted(t: &[u8], at: usize, q: u8, backslash: bool, out: &mut Vec<u8>) -> usize {
    quoted_shut(t, at, q, backslash, out).0
}

/// `quoted`, and whether its quote is closed before the end of the text.
fn quoted_shut(t: &[u8], at: usize, q: u8, backslash: bool, out: &mut Vec<u8>) -> (usize, bool) {
    let mut j = at + 1;
    while j < t.len() {
        let c = t[j];
        if backslash && c == b'\\' && j + 1 < t.len() {
            out.extend_from_slice(&t[j..j + 2]);
            j += 2;
            continue;
        }
        if c == q {
            if t.get(j + 1) == Some(&q) {
                out.push(q);
                j += 2;
                continue;
            }
            return (j + 1, true);
        }
        out.push(c);
        j += 1;
    }
    (t.len(), false)
}

/// A string's backslash escapes worked out, as PostgreSQL's `E'...'` (`pg`: `\b \f \n \r \t`, octal
/// `\ooo`, hex `\xhh`, `\uXXXX`, `\UXXXXXXXX`) or MySQL's (`\0 \b \n \r \t \Z`, `\%` and `\_` kept
/// whole) take them; any other character after a backslash is itself.
fn unescaped(s: &[u8], pg: bool) -> Vec<u8> {
    let hex = |b: &[u8]| std::str::from_utf8(b).ok().and_then(|h| u32::from_str_radix(h, 16).ok());
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] != b'\\' || i + 1 == s.len() {
            out.push(s[i]);
            i += 1;
            continue;
        }
        let c = s[i + 1];
        i += 2;
        match c {
            b'b' => out.push(8),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'f' if pg => out.push(12),
            b'0'..=b'7' if pg => {
                let mut v = (c - b'0') as u32;
                for _ in 0..2 {
                    match s.get(i) {
                        Some(d @ b'0'..=b'7') => {
                            v = v * 8 + (d - b'0') as u32;
                            i += 1;
                        }
                        _ => break,
                    }
                }
                out.push(v as u8);
            }
            b'x' if pg && s.get(i).is_some_and(u8::is_ascii_hexdigit) => {
                let len = if s.get(i + 1).is_some_and(u8::is_ascii_hexdigit) { 2 } else { 1 };
                out.push(hex(&s[i..i + len]).unwrap_or(0) as u8);
                i += len;
            }
            b'u' | b'U' if pg => {
                let len = if c == b'u' { 4 } else { 8 };
                match s.get(i..i + len).and_then(hex).and_then(char::from_u32) {
                    Some(ch) => {
                        out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        i += len;
                    }
                    None => out.push(c),
                }
            }
            b'0' => out.push(0),
            b'Z' if !pg => out.push(0x1a),
            b'%' | b'_' if !pg => out.extend_from_slice(&[b'\\', c]),
            c => out.push(c),
        }
    }
    out
}

/// A `U&` name's or string's text, with its escapes worked out by each character it may have been
/// given as its escape (`UESCAPE '!'`, the backslash by default): one that comes before four hex
/// digits, or `+` and six. The database takes one of them, whichever the statement says.
fn unicode_texts(s: &[u8]) -> Vec<Vec<u8>> {
    let hex = |b: &[u8]| b.iter().all(u8::is_ascii_hexdigit);
    let mut escapes = vec![b'\\'];
    for (i, &c) in s.iter().enumerate() {
        let four = s.get(i + 1..i + 5).is_some_and(hex);
        let six = s.get(i + 1) == Some(&b'+') && s.get(i + 2..i + 8).is_some_and(hex);
        if (four || six) && !escapes.contains(&c) {
            escapes.push(c);
        }
    }
    escapes
        .into_iter()
        .map(|e| {
            let mut out = Vec::with_capacity(s.len());
            let mut i = 0;
            while i < s.len() {
                if s[i] != e {
                    out.push(s[i]);
                    i += 1;
                    continue;
                }
                if s.get(i + 1) == Some(&e) {
                    out.push(e);
                    i += 2;
                    continue;
                }
                let (from, len) = if s.get(i + 1) == Some(&b'+') { (i + 2, 6) } else { (i + 1, 4) };
                match s.get(from..from + len).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32) {
                    Some(ch) => {
                        out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        i = from + len;
                    }
                    None => {
                        out.push(s[i]);
                        i += 1;
                    }
                }
            }
            out
        })
        .collect()
}

/// Whether MySQL's hex (`hex`) or bit string of these digits names one of Quillo's own tables, as
/// UTF-8 (and as SQL again), UTF-16 either way or UTF-32 (`names_own`).
fn bytes_name_own(digits: &[u8], hex: bool, r: Reading, depth: u32) -> bool {
    let bytes: Vec<u8> = if hex {
        let d: Vec<u8> = digits.iter().filter(|c| c.is_ascii_hexdigit()).copied().collect();
        // An odd count has a 0 before it (MySQL's `0x5f7` is `0x05f7`).
        let pad = if d.len() % 2 == 1 { Some(b'0') } else { None };
        let all: Vec<u8> = pad.into_iter().chain(d).collect();
        all.chunks(2).map(|p| std::str::from_utf8(p).ok().and_then(|h| u8::from_str_radix(h, 16).ok()).unwrap_or(0)).collect()
    } else {
        let d: Vec<u8> = digits.iter().filter(|c| matches!(c, b'0' | b'1')).copied().collect();
        let pad = (8 - d.len() % 8) % 8;
        let all: Vec<u8> = std::iter::repeat_n(b'0', pad).chain(d).collect();
        all.chunks(8).map(|p| p.iter().fold(0u8, |v, b| (v << 1) | (b - b'0'))).collect()
    };
    let wide = |size: usize, big: bool| -> Vec<u8> {
        let units = bytes.chunks_exact(size).map(|u| {
            let v = u.iter().fold(0u32, |v, b| (v << 8) | *b as u32);
            if big { v } else { u32::from_le_bytes([u[0], *u.get(1).unwrap_or(&0), *u.get(2).unwrap_or(&0), *u.get(3).unwrap_or(&0)]) }
        });
        units.map(|v| char::from_u32(v).unwrap_or('\u{fffd}')).collect::<String>().into_bytes()
    };
    names_own(&bytes) || read_own(r, &bytes, depth + 1) || names_own(&wide(2, true)) || names_own(&wide(2, false)) || names_own(&wide(4, true))
}

/// A token of a statement as a server reads it (`tokens`): its spaces, comments and the text of
/// its strings are no keyword (FEEDBACK83.md, Q-1300, the user's decision of 2026-11-24 on SQL run
/// from text; branch feedback82-85).
enum Tk<'a> {
    /// A word as written: a keyword or a name not quoted.
    Word(&'a [u8]),
    /// A quoted name, as the server works it out (a `U&` one by each escape it may have).
    Names(Vec<Vec<u8>>),
    /// A string as written, its prefix and quotes with it.
    Str(&'a [u8]),
    Punct(u8),
    /// `::`
    Cast,
    Semi,
}

/// The tokens of `t` read as the server `r` reads it: comments and spaces left out, strings of every
/// kind (PostgreSQL's `E`, `U&`, dollar-quoted, bit; MySQL's with or without backslash escapes,
/// hex, a character set before them), quoted names (`"x"`, `U&"x"`, MySQL's `` `x` `` and, under
/// `ANSI_QUOTES`, `"x"`). And what of it cannot be read for certain, if anything (`Unsure`): a
/// string, a quoted name, a comment or a dollar quote not closed, and MySQL's `/*! */` and
/// `/*M! */`, whose text runs or not as the server's version says, a `'` in one hiding the rest
/// from a reading that takes it as SQL (FEEDBACK83.md, Q-1300, found by review 6 of aebe60e: fail
/// closed, the coordinator's direction; branch feedback82-85).
fn tokens(r: Reading, t: &[u8]) -> (Vec<Tk<'_>>, Option<&'static str>) {
    let (pg, my) = (matches!(r, Reading::Pg { .. }), matches!(r, Reading::My { .. }));
    let escapes = match r {
        Reading::Pg { escapes } | Reading::My { escapes, .. } => escapes,
    };
    let ansi = matches!(r, Reading::My { ansi: true, .. });
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    let (n, mut i, mut runs) = (t.len(), 0, false);
    let mut out = Vec::with_capacity(n / 4 + 1);
    let mut scratch = Vec::new();
    let mut unsure = None;
    while i < n {
        if my && t[i] == b'/' && t.get(i + 1) == Some(&b'*') && (t.get(i + 2) == Some(&b'!') || (t.get(i + 2) == Some(&b'M') && t.get(i + 3) == Some(&b'!'))) {
            return (out, Some("a `/*! */` comment, whose SQL runs or not as the server's version says"));
        }
        // MariaDB's `[...]`, a quoted name under `sql_mode=MSSQL`, which a main file may leave on a
        // pooled connection: a `'` inside one opened a string for this reading that the server did
        // not, and `select 1 as [a']; execute immediate ...` wrote Quillo's own table (FEEDBACK83.md,
        // Q-1300, found by review 8 of cb0ce59; branch feedback82-85). MySQL has no other use for
        // it outside a string. The other modes that change how a text is read are read both ways
        // (`ANSI_QUOTES`, in ANSI, ORACLE, DB2, POSTGRESQL, MAXDB and MSSQL; `NO_BACKSLASH_ESCAPES`).
        if my && t[i] == b'[' {
            return (out, Some("a `[`, which MariaDB's sql_mode MSSQL takes for the start of a quoted name"));
        }
        let mut open = false;
        if let Some(e) = space_end_shut(r, t, i, &mut runs, &mut open) {
            if open {
                unsure = Some("a comment not closed");
            }
            i = e;
            continue;
        }
        let c = t[i];
        let next = t.get(i + 1).copied();
        let word = if ident(c) && !c.is_ascii_digit() && !(pg && c == b'$') { t[i..].iter().position(|&c| !ident(c)).map_or(n, |k| i + k) } else { i };
        let w = &t[i..word];
        let quote = t.get(word).copied();
        scratch.clear();
        // A string, its prefix (`E`, `N`, `B`, `X`, `U&`, `_utf8mb4`) with it.
        let prefixed = quote == Some(b'\'') && (w.len() == 1 && matches!(w[0] | 0x20, b'e' | b'n' | b'b' | b'x') || (my && w.len() > 1 && w[0] == b'_'));
        let unicode = pg && w.eq_ignore_ascii_case(b"u") && quote == Some(b'&') && matches!(t.get(word + 1), Some(b'\'' | b'"'));
        let mut shut = true;
        if c == b'\'' || (c == b'"' && my && !ansi) || prefixed || (unicode && t[word + 1] == b'\'') {
            let at = if c == b'\'' || c == b'"' { i } else if unicode { word + 1 } else { word };
            let backslash = (escapes || (pg && w.eq_ignore_ascii_case(b"e"))) && !unicode;
            let from = i;
            (i, shut) = quoted_shut(t, at, t[at], backslash, &mut scratch);
            out.push(Tk::Str(&t[from..i]));
        } else if unicode {
            (i, shut) = quoted_shut(t, word + 1, b'"', false, &mut scratch);
            out.push(Tk::Names(unicode_texts(&scratch)));
        } else if (c == b'"' && (pg || ansi)) || (c == b'`' && my) {
            (i, shut) = quoted_shut(t, i, c, false, &mut scratch);
            out.push(Tk::Names(vec![std::mem::take(&mut scratch)]));
        } else if let Some(tag_end) = (pg && c == b'$' && !next.is_some_and(|c| c.is_ascii_digit())).then(|| {
            let mut k = i + 1;
            while k < n && ident(t[k]) && t[k] != b'$' {
                k += 1;
            }
            k
        }).filter(|k| t.get(*k) == Some(&b'$')) {
            let (tag, from) = (&t[i..=tag_end], i);
            match t[tag_end + 1..].windows(tag.len()).position(|w| w == tag) {
                Some(e) => i = tag_end + 1 + e + tag.len(),
                None => {
                    i = n;
                    shut = false;
                }
            }
            out.push(Tk::Str(&t[from..i]));
        } else if word > i {
            out.push(Tk::Word(w));
            i = word;
        } else if c.is_ascii_digit() || (my && ident(c)) || c == b'$' {
            let start = i;
            // PostgreSQL's number or value's place (`$1`) ends at a `$`, which begins a dollar
            // quote after it (`$1$x$ ... $x$`), as its lexer reads it: read on as one word, the
            // quote's text was this reading's SQL (FEEDBACK83.md, Q-1300, found trying to get round
            // the fix of the coverage tests of 3117dea; branch feedback82-85).
            i = t[i + 1..].iter().position(|&c| !((ident(c) && !(pg && c == b'$')) || c == b'.')).map_or(n, |k| i + 1 + k);
            out.push(Tk::Word(&t[start..i]));
        } else {
            out.push(match c {
                b';' => Tk::Semi,
                b':' if next == Some(b':') => {
                    i += 1;
                    Tk::Cast
                }
                c => Tk::Punct(c),
            });
            i += 1;
        }
        if !shut {
            unsure = Some("a string or a quoted name not closed");
        }
    }
    (out, unsure)
}

/// The functions of PostgreSQL's, its own or a common extension's, that run SQL given as text, read
/// a table it names by text or by a number, or reach another database: the `*_to_xml` family,
/// `ts_stat`, `ts_rewrite`, `dblink*`, tablefunc's `crosstab*` and `connectby`, `to_regclass`, and a
/// session's setting (`set_config`, by which `standard_conforming_strings` or `client_encoding` change
/// how the server reads what follows). A sequence's by its name is `regclass_fn`'s. A kit confirmed
/// for nothing made the
/// extension tablefunc and read Quillo's own table through `crosstab('select ... _quil' || 'lo_mine')`
/// (FEEDBACK83.md, Q-1300, found by review 6 of aebe60e; branch feedback82-85).
///
/// And by the same standard the functions of the extensions shipped with PostgreSQL 17 (its
/// contrib modules, read from their `extension/*.sql`) that run SQL given as text or take a table
/// by its name, as text or as a `regclass` a text is taken for, or by its number: xml2's
/// `xpath_table`, which runs a query it puts together; pageinspect's (`get_raw_page`, `bt_metap`,
/// `bt_page_items`, `bt_page_stats`, `bt_multi_page_stats`, `brin_page_items`, `gist_page_items`,
/// `hash_bitmap_info`, `heap_page_item_attrs`, `tuple_data_split`), which read a table's pages,
/// its rows and its indexes' values with them; pgstattuple's (`pgstattuple`,
/// `pgstattuple_approx`, `pgstatindex`, `pgstatginindex`, `pgstathashindex`), pgrowlocks,
/// amcheck's (`bt_index_check`, `bt_index_parent_check`, `verify_heapam`) and pg_surgery's
/// (`heap_force_kill`, `heap_force_freeze`), which kill or freeze a table's rows; and PostgreSQL's
/// own `currtid2`, a row of a table it names by text. `pg_relpages`, pg_visibility's,
/// pg_freespacemap's, pg_prewarm's, pg_buffercache's and pg_walinspect's are named `pg_...`. A kit
/// confirmed for nothing read Quillo's own table through `xpath_table`, `get_raw_page` and
/// `pgstattuple`, each given `'_quil' || 'lo_mine'` (FEEDBACK83.md, Q-1300, found by the coverage
/// tests of 3117dea; branch feedback82-85).
fn runs_text(name: &[u8]) -> bool {
    const NAMES: &[&[u8]] = &[
        b"ts_stat", b"ts_rewrite", b"to_regclass", b"connectby", b"set_config", b"xpath_table", b"get_raw_page", b"bt_metap", b"bt_page_items", b"bt_page_stats", b"bt_multi_page_stats",
        b"brin_page_items", b"gist_page_items", b"hash_bitmap_info", b"heap_page_item_attrs", b"tuple_data_split", b"pgrowlocks", b"bt_index_check", b"bt_index_parent_check", b"verify_heapam",
        b"heap_force_kill", b"heap_force_freeze", b"currtid2",
    ];
    const STARTS: &[&[u8]] = &[b"query_to_xml", b"cursor_to_xml", b"table_to_xml", b"schema_to_xml", b"database_to_xml", b"dblink", b"crosstab", b"pgstat"];
    NAMES.iter().any(|w| name.eq_ignore_ascii_case(w)) || starts_with_any(name, STARTS)
}

fn starts_with_any(name: &[u8], starts: &[&[u8]]) -> bool {
    starts.iter().any(|p| name.len() >= p.len() && name[..p.len()].eq_ignore_ascii_case(p))
}

/// PostgreSQL's functions that take a table by its name as a `regclass`, from text, or by its
/// number (oid): a sequence's (`nextval`, `currval`, `setval`), the privileges', the descriptions'
/// and BRIN's and GIN's upkeep. Given a name worked out as it runs (`pg_relation_size('_quil' ||
/// 'lo_mine')` was one), any table is reached: under a hold a taken file's call of one takes the
/// literals `plain_arguments` allows, and nothing else (FEEDBACK83.md, Q-1300, found by review 7 of
/// 64df6c0; branch feedback82-85). Those named `pg_...` are refused by their name.
///
/// The list is PostgreSQL 17.11's, from its `pg_proc`, those named `pg_...` left out:
///
/// ```sql
/// -- a relation by its regclass:
/// select distinct proname from pg_proc
///  where 'regclass'::regtype = any(proargtypes::oid[]) and proname !~ '^pg_';
/// -- a relation by its name as text, or its oid, by the C function's name:
/// select distinct proname from pg_proc
///  where proname !~ '^pg_' and prosrc ~ '(table|relation|column|sequence|rls|row_security|any_column|toast)'
///    and proargtypes::oid[] && array['text'::regtype, 'oid'::regtype, 'name'::regtype, 'regclass'::regtype]::oid[];
/// ```
///
/// the second's `string_to_table` and `regexp_split_to_table`, which split text, left out, and the
/// descriptions (`obj_description`, `col_description`, `shobj_description`, SQL functions of an
/// object's oid) added. A bare word was a column of a subquery that named Quillo's own sequence,
/// which `setval(n, 1000000)` then moved (`(select '_quil' || 'lo_mine_id_seq' as n) t`), and
/// `row_security_active` and `brin_summarize_new_values` were not on the list (FEEDBACK83.md,
/// Q-1300, found by review 8 of cb0ce59; branch feedback82-85).
fn regclass_fn(name: &[u8]) -> bool {
    const NAMES: &[&[u8]] = &[
        b"brin_desummarize_range", b"brin_summarize_new_values", b"brin_summarize_range", b"currval", b"gin_clean_pending_list", b"nextval", b"regclassout", b"regclasssend", b"setval", b"table_to_xml",
        b"table_to_xml_and_xmlschema", b"table_to_xmlschema", b"has_any_column_privilege", b"has_column_privilege", b"has_sequence_privilege", b"has_table_privilege", b"has_tablespace_privilege",
        b"row_security_active", b"obj_description", b"col_description", b"shobj_description",
    ];
    NAMES.iter().any(|w| name.eq_ignore_ascii_case(w)) || starts_with_any(name, &[b"binary_upgrade_"])
}

/// The functions that reach the database server's own files or programs: PostgreSQL's
/// `pg_read_file` and the rest, its large objects' `lo_import` and `lo_export`, and MySQL's
/// `load_file`. Refused with `copy`, `load` and MySQL's `into outfile`.
fn reaches_files(name: &[u8]) -> bool {
    const NAMES: &[&[u8]] = &[b"pg_read_file", b"pg_read_binary_file", b"pg_ls_dir", b"pg_stat_file", b"lo_import", b"lo_export", b"load_file", b"pg_file_write"];
    NAMES.iter().any(|w| name.eq_ignore_ascii_case(w))
}

/// The catalogs that hold other tables' data (PostgreSQL's statistics: the most common values of
/// each column) or other statements' SQL and values (prepared statements, the statements running
/// and run): `pg_prepared_statements` showed Quillo's own statements' text, by which a kit ran the
/// main file's prepared statement with `create table ... as execute s6(...)`; on MySQL
/// performance_schema's statements, the `sys` views over them, the general and slow logs, and the
/// processlist (FEEDBACK83.md, Q-1300, found by review 6 of aebe60e; branch feedback82-85).
fn holds_others(name: &[u8]) -> bool {
    const NAMES: &[&[u8]] = &[
        b"pg_stats", b"pg_statistic", b"pg_stats_ext", b"pg_stats_ext_exprs", b"pg_statistic_ext_data", b"pg_prepared_statements", b"pg_stat_statements", b"pg_stat_statements_info", b"pg_stat_activity",
        b"performance_schema", b"general_log", b"slow_log", b"processlist", b"innodb_trx", b"optimizer_trace",
    ];
    // information_schema's `innodb_*` too, of which `innodb_trx` shows each transaction's statement
    // (found by review 7 of 64df6c0). And its `optimizer_trace`, the text of the last statement a
    // connection traced, which a main file that turns tracing on leaves on a pooled connection
    // (FEEDBACK83.md, Q-1300, found trying to get round the fix of the coverage tests of 3117dea;
    // branch feedback82-85).
    NAMES.iter().any(|w| name.eq_ignore_ascii_case(w)) || starts_with_any(name, &[b"events_statements_", b"innodb_"])
}

/// Whether `sql` may have what `text_run` looks for: a word of it (letters, digits, `_` and `$`,
/// read in strings and comments too) that it names, a `&` (a `U&` name, whose escapes hide its
/// letters), a NUL, or MySQL's `/*!` and `/*M!`. A statement with none is let through with no
/// reading: read whole, a taken file's every statement on PostgreSQL cost some 5,000 instructions
/// (measured, 20,000 `db.one`).
fn may_run_text(sql: &[u8]) -> bool {
    if sql.iter().any(|&c| c == b'&' || c == 0 || c == b';' || c == b'[') || sql.windows(3).any(|w| w == b"/*!" || w == b"/*M") || after_wide(sql) {
        return true;
    }
    // One statement whose first word is a plain one, as written (no comment before it): one whose
    // first word is another is read whole (`head_refused`).
    let start = sql.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(sql.len());
    let first = sql[start..].iter().position(|&c| !c.is_ascii_alphabetic()).map_or(&sql[start..], |k| &sql[start..start + k]);
    if !["select", "insert", "update", "delete", "with", "values"].iter().any(|w| first.eq_ignore_ascii_case(w.as_bytes())) {
        return true;
    }
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    sql.split(|&c| !ident(c)).any(|w| {
        let w = &w[w.iter().position(|c| !c.is_ascii_digit()).unwrap_or(w.len())..];
        !w.is_empty() && (looked_for(w) || (!w.is_ascii() && alike(w).is_some_and(|a| looked_for(&a))))
    })
}

/// Whether a byte outside ASCII comes just before a `\` or a backtick: under a connection's GBK,
/// SJIS or Big5 the two are one character, the backslash no escape, and the quote after it ends the
/// string for the server where it did not for this reading. Under `set names gbk` (MariaDB) and `set
/// local client_encoding = 'SJIS'` (PostgreSQL) a kit hid a statement so (FEEDBACK83.md, Q-1300,
/// found by review 7 of 64df6c0; branch feedback82-85). Quillo's own connections speak UTF-8
/// (tokio-postgres's `client_encoding UTF8`, mysql_async's utf8mb4), and a taken file may set no
/// session state (`head_refused`); this holds where the main file set another. Quotes are below
/// 0x40, which no such character's second byte is.
fn after_wide(sql: &[u8]) -> bool {
    sql.windows(2).any(|w| w[0] >= 0x80 && (w[1] == b'\\' || w[1] == b'`'))
}

/// Whether `w` is a word `text_run` looks for (a keyword it judges, `runs_text`, `reaches_files`,
/// `holds_others`), in any letters, past the digits of MySQL's `/*!50000call`: lowered once and matched as a whole, the families by their
/// start only for a word that may begin one. Each word against each list cost a taken file's every
/// statement on PostgreSQL some 4,500 instructions more (measured, 20,000 `db.one`).
fn looked_for(w: &[u8]) -> bool {
    let mut buf = [0u8; 24];
    if w.len() > buf.len() {
        return runs_text(w) || holds_others(w) || regclass_fn(w) || starts_with_any(w, &[b"pg_"]);
    }
    for (b, c) in buf.iter_mut().zip(w) {
        *b = c.to_ascii_lowercase();
    }
    let l = &buf[..w.len()];
    match l {
        b"do" | b"prepare" | b"execute" | b"call" | b"deallocate" | b"create" | b"alter" | b"copy" | b"load" | b"import" | b"begin" | b"if" | b"while" | b"loop" | b"repeat" | b"case" | b"declare" | b"leave"
        | b"iterate" | b"regclass" | b"oid" | b"outfile" | b"dumpfile" | b"sys" => true,
        b"regproc" | b"regprocedure" | b"regoper" | b"regoperator" | b"regtype" | b"regrole" | b"regnamespace" | b"regconfig" | b"regdictionary" | b"regcollation" => true,
        _ if (l.starts_with(b"_reg") || l.starts_with(b"reg") || l.starts_with(b"to_reg")) && reg_named(l) => true,
        b"ts_stat" | b"ts_rewrite" | b"to_regclass" | b"nextval" | b"setval" | b"currval" | b"connectby" => true,
        // The extensions' of `runs_text`, by their names (`pgstat...` below).
        b"xpath_table" | b"get_raw_page" | b"bt_metap" | b"bt_page_items" | b"bt_page_stats" | b"bt_multi_page_stats" | b"brin_page_items" | b"gist_page_items" | b"hash_bitmap_info"
        | b"heap_page_item_attrs" | b"tuple_data_split" | b"pgrowlocks" | b"bt_index_check" | b"bt_index_parent_check" | b"verify_heapam" | b"heap_force_kill" | b"heap_force_freeze" | b"currtid2" => true,
        b"pg_read_file" | b"pg_read_binary_file" | b"pg_ls_dir" | b"pg_stat_file" | b"lo_import" | b"lo_export" | b"load_file" | b"pg_file_write" => true,
        b"pg_stats" | b"pg_statistic" | b"pg_stats_ext" | b"pg_stats_ext_exprs" | b"pg_statistic_ext_data" | b"pg_prepared_statements" | b"pg_stat_statements" | b"pg_stat_statements_info" | b"pg_stat_activity"
        | b"performance_schema" | b"general_log" | b"slow_log" | b"processlist" | b"innodb_trx" | b"optimizer_trace" => true,
        b"set_config" | b"mysql" | b"setseed" | b"set_limit" | b"temp" | b"temporary" => true,
        _ if l.starts_with(b"pg_") || l.starts_with(b"innodb_") || l.starts_with(b"pgstat") || regclass_fn(l) => true,
        _ => matches!(l[0], b'q' | b'c' | b't' | b's' | b'd' | b'e') && (runs_text(l) || holds_others(l)),
    }
}

/// Why `text_run` refused a statement: what it found, and of which kind.
enum TextRun {
    /// It has the database run SQL from text, or name a table from text (or may: a compound
    /// statement, what a `create` or an `alter` not on the list makes).
    Runs(String),
    /// It reaches the server's own files or programs, or another database.
    Reaches(String),
    /// It names a catalog holding other tables' data or other statements' SQL.
    Reads(String),
    /// It cannot be read for certain, as the server would read it.
    Unsure(&'static str),
    /// It begins with a word a taken file's statement may not begin with (None: no word it can
    /// place), `head_refused`.
    Begins(Option<String>),
    /// It names one of PostgreSQL's own catalogs or functions (`pg_...`).
    Pg(String),
    /// Its `drop`, or MySQL's `explain`, is of what this reading cannot place (None) or of what a
    /// taken file's may not be of: said apart, as "begins with `drop`, ... may begin with ...
    /// drop" said a word the list takes (FEEDBACK83.md, Q-1300, found by the coverage tests of
    /// 3117dea; branch feedback82-85).
    Of { head: &'static str, what: Option<String> },
    /// A function that sets the connection's own state without `set` (PostgreSQL's `setseed`).
    Session(String),
    /// A temporary table, view or sequence: `create temp ...`, PostgreSQL's `select ... into temp`.
    Temp(String),
}

/// What in `sql`, read as the server `d` reads it, has the database run SQL from text or name a
/// table from text, or cannot be read for certain, if anything does: under a quillo.confirmed a
/// taken file's statement may not, as what that SQL does is worked out as it runs, where no reading
/// of the statement sees it (the user's decision of 2026-11-24: "Refuse text-run SQL"; FEEDBACK83.md,
/// Q-1300; branch feedback82-85). A kit confirmed for nothing wrote Quillo's own tables from a `do`
/// block whose `execute` put their name together. What is not read for certain is refused, not
/// guessed at, and what a taken file may make is a list (`creates_ok`), not what it may not
/// (review 6 of aebe60e, the coordinator's direction: fail closed). Refused, on PostgreSQL and
/// MySQL/MariaDB alike:
/// - `execute`, `call`, `prepare` and `deallocate` anywhere, as a word (MariaDB's `set statement ...
///   for execute immediate`, PostgreSQL's `create table t as execute s(...)` ran);
/// - `do` where a statement begins (its start, after `then`, `else`, `begin` or a label), not
///   `on conflict do nothing`;
/// - MySQL's compound statements (`if`, `while`, `loop`, `repeat`, `case`, `begin`, `declare`, a
///   label), which ran in a kit's migration;
/// - a `create` or an `alter` of anything but a table, an index, a view or a sequence, a `create`
///   inside a statement, and a definer or `sql security` before one;
/// - `copy`, `load`, `import`, MySQL's `into outfile`/`dumpfile`, and the functions of
///   `runs_text` and `reaches_files`, by their names quoted or not;
/// - the catalogs of `holds_others`, and MySQL's `sys.`;
/// - PostgreSQL's `regclass` and `oid` as a type (`::regclass`, `cast(x as oid)`, `regclass 'x'`,
///   `regclass(x)`), by which a text, a value or a number names a table;
/// - what `tokens` cannot read for certain, and a NUL.
/// Each statement is read on its own, after a `;`; a word in a string, a comment or a quoted name is
/// none of them. Read as each session would read it, as `own_table_named` does. Not held: a
/// function the program's own SQL made, or an extension the program installed adds, that runs SQL
/// from text, which a taken file may still call by its name (beyond the ones named here).
fn text_run(d: crate::sql::Dialect, sql: &str) -> Option<TextRun> {
    use crate::sql::Dialect;
    let b = sql.as_bytes();
    if d == Dialect::Sqlite || !may_run_text(b) {
        return None;
    }
    if b.contains(&0) {
        return Some(TextRun::Unsure("a NUL character"));
    }
    if after_wide(b) {
        return Some(TextRun::Unsure("a character outside ASCII just before a `\\` or a backtick, which a connection's GBK, SJIS or Big5 reads as one character with it"));
    }
    let slash = b.contains(&b'\\');
    let readings: &[Reading] = match (d, slash) {
        (Dialect::Postgres, false) => &[Reading::Pg { escapes: false }],
        (Dialect::Postgres, true) => &[Reading::Pg { escapes: false }, Reading::Pg { escapes: true }],
        (Dialect::Mysql, false) => &[Reading::My { escapes: true, ansi: false }, Reading::My { escapes: true, ansi: true }],
        (Dialect::Mysql, true) => &[Reading::My { escapes: true, ansi: false }, Reading::My { escapes: false, ansi: false }, Reading::My { escapes: true, ansi: true }, Reading::My { escapes: false, ansi: true }],
        (Dialect::Sqlite, _) => &[],
    };
    readings.iter().find_map(|r| {
        let (toks, unsure) = tokens(*r, b);
        match unsure {
            Some(why) => Some(TextRun::Unsure(why)),
            None => text_run_in(*r, &toks),
        }
    })
}

/// Whether what a `create` makes, by the tokens after it (`rest`), is one a taken file may make: a
/// table (`temp`, `temporary`, `unlogged`, `global`/`local temporary`, `if not exists`, `as select`),
/// an index (`unique`, `fulltext`, `spatial`, `concurrently`), a view (`or replace`, `recursive`,
/// `materialized`, MySQL's `algorithm = ...`) or a sequence. Its kind is said otherwise (None for
/// one it cannot place). A definer (`definer = ...`, `sql security definer`) is no clause it
/// places: a view or a routine run as another user is refused.
fn creates_ok(rest: &[Tk<'_>]) -> Result<(), Option<String>> {
    let word = |t: Option<&Tk<'_>>| match t {
        Some(Tk::Word(x)) => Some(x.to_ascii_lowercase()),
        _ => None,
    };
    let mut k = 0;
    let mut replace = false;
    loop {
        let Some(w) = word(rest.get(k)) else { return Err(None) };
        match w.as_slice() {
            b"or" if word(rest.get(k + 1)).as_deref() == Some(b"replace") => {
                replace = true;
                k += 2;
            }
            b"temp" | b"temporary" | b"unlogged" | b"global" | b"local" | b"unique" | b"fulltext" | b"spatial" | b"recursive" | b"materialized" | b"online" | b"offline" => k += 1,
            // MySQL's `algorithm = merge` before a view.
            b"algorithm" if matches!(rest.get(k + 1), Some(Tk::Punct(b'='))) && word(rest.get(k + 2)).is_some() => k += 3,
            b"table" | b"index" | b"sequence" if !replace || w == b"table" => return Ok(()),
            b"view" => return Ok(()),
            // MariaDB's `or replace` of an index or a sequence, which the list does not take: said
            // whole, where "`create index` has the database run SQL" said a kind it takes
            // (FEEDBACK83.md, Q-1300, found by the coverage tests of 3117dea; branch feedback82-85).
            b"index" | b"sequence" => return Err(Some(format!("or replace {}", String::from_utf8_lossy(&w)))),
            other => return Err(Some(String::from_utf8_lossy(other).into_owned())),
        }
    }
}

/// `text_run` of a statement's tokens, read as `r`.
fn text_run_in(r: Reading, toks: &[Tk<'_>]) -> Option<TextRun> {
    let (pg, my) = (matches!(r, Reading::Pg { .. }), matches!(r, Reading::My { .. }));
    let is = |t: Option<&Tk<'_>>, w: &str| matches!(t, Some(Tk::Word(x)) if x.eq_ignore_ascii_case(w.as_bytes()));
    let runs = |what: String| Some(TextRun::Runs(what));
    for stmt in toks.split(|t| matches!(t, Tk::Semi)) {
        // Its first word, past PostgreSQL's `explain (...) analyze verbose`.
        let mut h = 0;
        if pg && is(stmt.first(), "explain") {
            h = 1;
            if matches!(stmt.get(h), Some(Tk::Punct(b'('))) {
                h += stmt[h..].iter().position(|t| matches!(t, Tk::Punct(b')'))).map_or(stmt.len() - h, |k| k + 1);
            }
            while ["analyze", "analyse", "verbose"].iter().any(|w| is(stmt.get(h), w)) {
                h += 1;
            }
        }
        let head = stmt.get(h);
        // MySQL's compound statements, whose statements run as they say, and a label before one.
        if my {
            for w in ["if", "while", "loop", "repeat", "case", "begin", "declare", "leave", "iterate"] {
                if is(head, w) {
                    return runs(format!("a compound statement (`{}`)", w));
                }
            }
            if matches!(head, Some(Tk::Word(_) | Tk::Names(_))) && matches!(stmt.get(h + 1), Some(Tk::Punct(b':'))) {
                return runs("a compound statement (a label)".into());
            }
        }
        if is(head, "create") {
            if let Err(kind) = creates_ok(&stmt[h + 1..]) {
                return runs(kind.map_or("`create` of what this reading cannot place".into(), |k| format!("`create {}`", k)));
            }
        }
        if my && (is(head, "create") || is(head, "alter")) {
            if let Some(why) = table_options_refused(stmt) {
                return Some(TextRun::Reaches(why));
            }
        }
        if is(head, "alter") {
            let mut k = h + 1;
            while ["online", "offline", "ignore"].iter().any(|w| is(stmt.get(k), w)) {
                k += 1;
            }
            if !["table", "index", "view", "sequence"].iter().any(|w| is(stmt.get(k), w)) {
                return runs(match stmt.get(k) {
                    Some(Tk::Word(x)) => format!("`alter {}`", String::from_utf8_lossy(x).to_ascii_lowercase()),
                    _ => "`alter` of what this reading cannot place".into(),
                });
            }
        }
        for w in ["copy", "load", "import"] {
            if is(head, w) {
                return Some(TextRun::Reaches(format!("`{}`", w)));
            }
        }
        // For each `(` open, whether it is a `cast(...)`'s, in which `as` names a type.
        let mut casts: Vec<bool> = Vec::new();
        for (k, t) in stmt.iter().enumerate() {
            match t {
                Tk::Punct(b'(') => casts.push(k > 0 && is(stmt.get(k - 1), "cast")),
                Tk::Punct(b')') => {
                    casts.pop();
                }
                _ => {}
            }
            let before = k.checked_sub(1).and_then(|b| stmt.get(b));
            if let Tk::Word(x) = t {
                // Where a statement begins: its start, after `then`, `else`, `begin`, `do`, a label,
                // or MariaDB's `set statement ... for`. `call`, `prepare` and `deallocate` are
                // statements only there, and a word elsewhere is a name (a column named `call` was
                // refused); `execute` is refused anywhere, as `create table t as execute s(...)`
                // runs one inside another statement (FEEDBACK83.md, Q-1300, found by the live review
                // of 726b006; branch feedback82-85).
                let starts = k == h || ["then", "else", "begin", "do", "for"].iter().any(|w| is(before, w)) || matches!(before, Some(Tk::Punct(b':')));
                for w in ["execute", "call", "prepare", "deallocate"] {
                    if x.eq_ignore_ascii_case(w.as_bytes()) && (w == "execute" || starts) {
                        return runs(format!("`{}`", if w == "execute" && is(stmt.get(k + 1), "immediate") { "execute immediate" } else { w }));
                    }
                }
                // `do` where a statement begins; not `on conflict do nothing`, nor a `merge`'s
                // `then do nothing`, which run no block (a `do` takes its code as a string).
                if x.eq_ignore_ascii_case(b"do") && !is(stmt.get(k + 1), "nothing") && starts {
                    return runs("`do`".into());
                }
                if x.eq_ignore_ascii_case(b"create") && k != h {
                    return runs("`create` inside another statement".into());
                }
                if my && (x.eq_ignore_ascii_case(b"outfile") || x.eq_ignore_ascii_case(b"dumpfile")) {
                    return Some(TextRun::Reaches(format!("`into {}`", String::from_utf8_lossy(x).to_ascii_lowercase())));
                }
            }
            // A name, quoted or not, each way for a `U&` one, and as MariaDB takes the letters
            // outside ASCII it takes for ASCII ones (`alike`).
            let (one, all): (&[u8], &[Vec<u8>]) = match t {
                Tk::Word(x) => (x, &[]),
                Tk::Names(all) => (&[], all),
                _ => continue,
            };
            let folded: Vec<Vec<u8>> = std::iter::once(one).chain(all.iter().map(Vec::as_slice)).filter_map(alike).collect();
            let names = std::iter::once(one).filter(|n| !n.is_empty()).chain(all.iter().map(Vec::as_slice)).chain(folded.iter().map(Vec::as_slice));
            // MySQL's `mysql` and `sys` schemas, by any spelling of the name before a `.`: they were
            // refused as a plain word alone, and `` `mysql`.`global_priv` `` (its password hashes),
            // `` `sys`.version `` and, under ANSI_QUOTES, `"mysql".user` ran from a kit confirmed for
            // nothing (FEEDBACK83.md, Q-1300, found by the coverage tests of 3117dea; branch
            // feedback82-85).
            if my && matches!(stmt.get(k + 1), Some(Tk::Punct(b'.'))) {
                for schema in ["sys", "mysql"] {
                    if names.clone().any(|n| n.eq_ignore_ascii_case(schema.as_bytes())) {
                        return Some(TextRun::Reads(format!("the `{}` schema", schema)));
                    }
                }
            }
            if let Some(n) = names.clone().find(|n| holds_others(n)) {
                return Some(TextRun::Reads(format!("the catalog {}", String::from_utf8_lossy(n).to_ascii_lowercase())));
            }
            // A function by its name before `(` (a `U&` name's `uescape 'c'` between).
            let after = if is(stmt.get(k + 1), "uescape") { k + 3 } else { k + 1 };
            let called = matches!(stmt.get(after), Some(Tk::Punct(b'(')));
            if called {
                if let Some(n) = names.clone().find(|n| reaches_files(n)) {
                    return Some(TextRun::Reaches(format!("the function {}", String::from_utf8_lossy(n).to_ascii_lowercase())));
                }
                if let Some(n) = names.clone().find(|n| pg && runs_text(n)) {
                    return runs(format!("the function {}", String::from_utf8_lossy(n).to_ascii_lowercase()));
                }
                // And what sets the pooled connection's state without `set`: `setseed`, by which a
                // kit fixed the main file's later `random()`, and pg_trgm's `set_limit`, its
                // similarity threshold. `set_config` is above; the advisory locks are `pg_...`
                // (FEEDBACK83.md, Q-1300, found by the final review of a6cee54; branch
                // feedback82-85).
                if let Some(n) = names.clone().find(|n| pg && (n.eq_ignore_ascii_case(b"setseed") || n.eq_ignore_ascii_case(b"set_limit"))) {
                    return Some(TextRun::Session(String::from_utf8_lossy(n).to_ascii_lowercase()));
                }
            }
            if !pg {
                continue;
            }
            // A function that takes a table by its name as text, given anything but a string or a
            // word for each argument (`regclass_fn`).
            if called {
                if let Some(n) = names.clone().find(|n| regclass_fn(n)) {
                    if !plain_arguments(n, &stmt[after + 1..]) {
                        return runs(format!("the function {} given a table's name worked out as it runs", String::from_utf8_lossy(n).to_ascii_lowercase()));
                    }
                }
            }
            // PostgreSQL's own catalogs and functions, by their names (`pg_...`): `pg_catalog.` is a
            // schema, judged by the name after it.
            if let Some(n) = names.clone().find(|n| n.len() > 3 && n[..3].eq_ignore_ascii_case(b"pg_")) {
                let schema = n.eq_ignore_ascii_case(b"pg_catalog") && matches!(stmt.get(k + 1), Some(Tk::Punct(b'.')));
                if !schema {
                    return Some(TextRun::Pg(String::from_utf8_lossy(n).to_ascii_lowercase()));
                }
            }
            // `regclass` or `oid` as a type: after `::` (`::pg_catalog.regclass` too) or a
            // `cast(... as`, not an alias's `as`, before a string (`regclass 'x'`) or `(`.
            if let Some(n) = names.clone().find(|n| n.eq_ignore_ascii_case(b"regclass") || n.eq_ignore_ascii_case(b"oid")) {
                let mut before = before;
                if matches!(before, Some(Tk::Punct(b'.'))) && k >= 3 {
                    before = Some(&stmt[k - 3]);
                }
                let in_cast = casts.last() == Some(&true);
                let typed = matches!(before, Some(Tk::Cast)) || (in_cast && matches!(before, Some(Tk::Word(x)) if x.eq_ignore_ascii_case(b"as"))) || matches!(stmt.get(k + 1), Some(Tk::Str(_))) || called;
                if typed {
                    return runs(format!("a {} worked out as it runs", if n.eq_ignore_ascii_case(b"oid") { "table's number (oid)" } else { "table's name (regclass)" }));
                }
            }
            // And PostgreSQL's types that name a catalog object by text, by their names wherever
            // they are (a column's type, a cast, quoted too): `create table kreg (r regclass)` then
            // `insert into kreg select '_quil' || 'lo_jobs'` stored a table's name worked out from
            // text (FEEDBACK83.md, Q-1300, found by the live review of 726b006; branch
            // feedback82-85). `oid` is a column's name too often to be refused but as a type; a
            // quoted one is a name as an alias (`as "regclass"`, outside a `cast(`), a type
            // elsewhere (`r "regclass"`).
            // And the functions that make one from text, by their names: `regclassin(textout('_quil'
            // || 'lo_jobs'))` made a regclass with no type named, and `create table kreg as select`
            // of it a regclass column (FEEDBACK83.md, Q-1300, found by the live review of b3a2998;
            // branch feedback82-85).
            let alias = matches!(t, Tk::Names(_)) && is(before, "as") && casts.last() != Some(&true);
            if let Some(n) = names.clone().find(|n| !alias && reg_named(n)) {
                let what = if reg_type(n) { "type" } else { "function" };
                return runs(format!("the {} {}, by which a text names a catalog object as it runs,", what, String::from_utf8_lossy(n).to_ascii_lowercase()));
            }
        }
        // A temporary table, view or sequence of a taken file's, on PostgreSQL and MySQL as on
        // SQLite (`authorize`): inside the main file's `db.transaction` a kit's `create temp table
        // users` had the main file's insert go into it, gone at the commit (FEEDBACK83.md, Q-1300,
        // found by the final review of a6cee54; branch feedback82-85). PostgreSQL's `select ...
        // into temp t` makes one too.
        let temp = |w: Option<&Tk<'_>>| is(w, "temp") || is(w, "temporary");
        if is(head, "create") {
            let mut k = h + 1;
            while let Some(Tk::Word(x)) = stmt.get(k) {
                if temp(stmt.get(k)) {
                    let kind = stmt[k + 1..].iter().find_map(|t| match t {
                        Tk::Word(w) if [&b"table"[..], b"view", b"sequence"].iter().any(|n| w.eq_ignore_ascii_case(n)) => Some(String::from_utf8_lossy(w).to_ascii_lowercase()),
                        _ => None,
                    });
                    return Some(TextRun::Temp(kind.unwrap_or_else(|| "table".into())));
                }
                if [&b"table"[..], b"view", b"sequence", b"index"].iter().any(|n| x.eq_ignore_ascii_case(n)) {
                    break;
                }
                k += 1;
            }
        }
        if pg && (is(head, "select") || is(head, "with")) && stmt.windows(2).any(|w| is(w.first(), "into") && temp(w.get(1))) {
            return Some(TextRun::Temp("table".into()));
        }
        if let Some(why) = head_refused(my, stmt, h) {
            return Some(why);
        }
    }
    None
}

/// PostgreSQL's types whose value is a catalog object named by text (`'kits'::regclass`,
/// `regprocedure`, `regrole`, ...), in any letters, and their arrays by the names PostgreSQL gives
/// them (`_regclass`, which `'{kits}'::_regclass` takes for a list of tables).
fn reg_type(n: &[u8]) -> bool {
    const TYPES: &[&[u8]] = &[b"regclass", b"regproc", b"regprocedure", b"regoper", b"regoperator", b"regtype", b"regrole", b"regnamespace", b"regconfig", b"regdictionary", b"regcollation"];
    let n = n.strip_prefix(b"_").unwrap_or(n);
    TYPES.iter().any(|t| n.eq_ignore_ascii_case(t))
}

/// Whether `n` names a `reg_type` or a function that makes one from text or a value: each type's
/// own (`regclassin`, `regclassrecv`, `regclassout`, `regclasssend`, ... as PostgreSQL 17's
/// `pg_proc` has them for every one) and the `to_reg...` family (`to_regclass`, `to_regtype`,
/// `to_regtypemod`, ...).
fn reg_named(n: &[u8]) -> bool {
    if reg_type(n) || starts_with_any(n, &[b"to_reg"]) {
        return true;
    }
    [&b"in"[..], b"out", b"recv", b"send"].iter().any(|s| n.len() > s.len() && n[n.len() - s.len()..].eq_ignore_ascii_case(s) && reg_type(&n[..n.len() - s.len()]))
}

/// Whether the call of a `regclass_fn` named `f`, the tokens after its `(` (`rest`), closed by its
/// `)`, takes its table (or tablespace, or object by its number) by a plain string `'...'` with a
/// letter in it and no backslash, judged with the statement's other names (`own_table_named`): a
/// string of digits is a table by its number (oid), a backslash an escape under
/// `standard_conforming_strings` off, and a word (a column, `n` of a subquery), a parameter (`$1`,
/// `?`), an operator, a call, a cast or any other string is a name worked out as it runs
/// (FEEDBACK83.md, Q-1300, found by review 8 of cb0ce59; branch feedback82-85). Only that argument:
/// the first, or the second of a `has_..._privilege` given a user first (three arguments, four for
/// `has_column_privilege`); the others take values and may be anything, as the rest of the
/// statement is judged on its own (`select setval('k_seq', ?)` was refused: found by the live
/// review of 726b006). PostgreSQL's `binary_upgrade_...` take every argument so.
fn plain_arguments(f: &[u8], rest: &[Tk<'_>]) -> bool {
    // The arguments, split at the commas outside brackets of every kind, `()`, `[]` (`array[...]`)
    // and `{}`, to the `)` that closes the call: by `()` alone, `array['a','b']` was two arguments,
    // and `has_table_privilege('quillo', case when array['a','b'] ... then '_quil' || 'lo_jobs'
    // end, 'select')` was judged by its user (FEEDBACK83.md, Q-1300, found by the live review of
    // b3a2998; branch feedback82-85). A bracket closed by another kind is not read for certain.
    let (mut args, mut open, mut from) = (Vec::new(), Vec::new(), 0usize);
    let mut shut = false;
    for (k, t) in rest.iter().enumerate() {
        match t {
            Tk::Punct(c @ (b'(' | b'[' | b'{')) => open.push(*c),
            Tk::Punct(b')') if open.is_empty() => {
                args.push(&rest[from..k]);
                shut = true;
                break;
            }
            Tk::Punct(c @ (b')' | b']' | b'}')) => {
                let opened = match c {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                if open.pop() != Some(opened) {
                    return false;
                }
            }
            Tk::Punct(b',') if open.is_empty() => {
                args.push(&rest[from..k]);
                from = k + 1;
            }
            _ => {}
        }
    }
    let plain = |a: &[Tk<'_>]| matches!(a, [Tk::Str(s)] if s.len() >= 2 && s[0] == b'\'' && !s.contains(&b'\\') && s.iter().any(|c| c.is_ascii_alphabetic() || *c == b'_'));
    if !shut {
        return false;
    }
    if starts_with_any(f, &[b"binary_upgrade_"]) {
        return args.iter().all(|a| plain(a));
    }
    // A `has_..._privilege`'s table is its second argument given a user first, its first else; given
    // any other count, it is not placed for certain.
    let table = if starts_with_any(f, &[b"has_"]) {
        let (bare, with_user) = if f.eq_ignore_ascii_case(b"has_column_privilege") { (3, 4) } else { (2, 3) };
        match args.len() {
            n if n == bare => 0,
            n if n == with_user => 1,
            _ => return false,
        }
    } else {
        0
    };
    args.get(table).is_some_and(|a| plain(a))
}

/// What a taken file's statement may begin with, where a quillo.confirmed holds the run, as its
/// first word (`h`, past `explain`'s options): `select`, `insert`, `update`, `delete`, `with`,
/// `values`, `table`, MySQL's `replace`, `explain` of one of these, `create` and `alter` of what
/// `creates_ok` and its list take, `drop` of a table, an index, a view or a sequence, and
/// `truncate`; a transaction's words are the transaction check's (`no_tx_control`). Anything else
/// is refused, and a first word this reading cannot place: `set`, `set names` and MySQL's `charset`
/// among them, session state by which the server reads what follows otherwise (`client_encoding`,
/// `standard_conforming_strings`, `sql_mode`), and `grant`, `show`, `install`, `handler`, `lock`,
/// `vacuum` and the rest. `install soname 'ha_connect'` and a `CONNECT` table read `/etc/hosts`
/// (FEEDBACK83.md, Q-1300, found by review 7 of 64df6c0: fail closed, the coordinator's direction;
/// branch feedback82-85).
fn head_refused(my: bool, stmt: &[Tk<'_>], h: usize) -> Option<TextRun> {
    let word = match stmt.get(h) {
        None => return None,
        Some(Tk::Word(x)) => x.to_ascii_lowercase(),
        Some(_) => return Some(TextRun::Begins(None)),
    };
    let is = |k: usize, w: &str| matches!(stmt.get(k), Some(Tk::Word(x)) if x.eq_ignore_ascii_case(w.as_bytes()));
    match word.as_slice() {
        b"select" | b"insert" | b"update" | b"delete" | b"with" | b"values" | b"table" | b"truncate" | b"create" | b"alter" => None,
        b"replace" if my => None,
        // PostgreSQL's `merge`, a statement of data as `insert` and `update` are, its parts judged
        // as theirs are; and `refresh materialized view`, which runs the view's own query again
        // (FEEDBACK83.md, Q-1300, found by the live review of 726b006; branch feedback82-85).
        b"merge" if !my => None,
        b"refresh" if !my && is(h + 1, "materialized") && is(h + 2, "view") => None,
        b"begin" | b"commit" | b"rollback" | b"savepoint" | b"release" | b"start" | b"end" | b"abort" => None,
        b"drop" => {
            let mut k = h + 1;
            while is(k, "temporary") || is(k, "materialized") {
                k += 1;
            }
            match ["table", "index", "view", "sequence"].iter().any(|w| is(k, w)) {
                true => None,
                false => Some(match stmt.get(k) {
                    Some(Tk::Word(x)) => TextRun::Begins(Some(format!("drop {}", String::from_utf8_lossy(x).to_ascii_lowercase()))),
                    _ => TextRun::Of { head: "drop", what: None },
                }),
            }
        }
        // MySQL's `explain [format = x] [extended | partitions | analyze]`, then what it explains.
        b"explain" if my => {
            let mut k = h + 1;
            loop {
                if is(k, "format") && matches!(stmt.get(k + 1), Some(Tk::Punct(b'='))) {
                    k += 3;
                } else if is(k, "extended") || is(k, "partitions") || is(k, "analyze") {
                    k += 1;
                } else {
                    break;
                }
            }
            // A query in brackets, `explain (select 1)`, as MariaDB takes it: it was refused as a
            // statement beginning with `explain` (FEEDBACK83.md, Q-1300, found by the coverage tests
            // of 3117dea; branch feedback82-85).
            while matches!(stmt.get(k), Some(Tk::Punct(b'('))) {
                k += 1;
            }
            match stmt.get(k) {
                Some(Tk::Word(_)) if !is(k, "explain") => head_refused(my, stmt, k),
                Some(Tk::Word(_)) => Some(TextRun::Of { head: "explain", what: Some("`explain`".into()) }),
                _ => Some(TextRun::Of { head: "explain", what: None }),
            }
        }
        other => Some(TextRun::Begins(Some(String::from_utf8_lossy(other).into_owned()))),
    }
}

/// Why MySQL's `create` or `alter` of a table (`stmt`) reaches beyond the database's own tables, if
/// it does: an engine other than InnoDB, Aria, MyISAM or MEMORY (MariaDB's CONNECT read the server's
/// `/etc/hosts` as a table, found by review 7 of 64df6c0), and the options that name another place:
/// `connection`, `file_name`, `table_type`, a MERGE table's `union`, `data directory` and `index
/// directory` (FEEDBACK83.md, Q-1300; branch feedback82-85).
///
/// `engine` is the option where the server takes a table's options, read by the statement's shape,
/// not by the word before it: after the name of what is made or altered, after another option, at
/// the start of an `alter`'s clause (after a `,` outside brackets), and in a partition's
/// definition, inside the brackets of its list (MariaDB takes a partition's engine for the
/// table's). It is a column's name, or a table's, elsewhere: the name of what is made or altered
/// itself (`alter table after engine = csv`), inside any other brackets (a column list, a key's
/// columns, `add (...)`) where no `=` or string follows it, in an `alter`'s clause that `add`,
/// `modify`, `change`, `alter`, `drop`, `rename` or `order` opens (a table option after such a
/// clause takes a `,` first, MariaDB 12.3), after `like`, `on`, `to` or a `.`, and before a `)` or
/// a `,` (an option has a value); and a statement's query (from its `select`) has no table
/// options. `create table t (engine int)` was refused as "`engine = int`", and the word before it
/// was judged instead: `alter table after engine = csv` changed a table's engine to CSV
/// (FEEDBACK83.md, Q-1300, found by the coverage tests of 3117dea and the review of a65644e; branch
/// feedback82-85). The engine is a name or a string (`engine = 'memory'`, as MariaDB takes it),
/// said in the refusal.
fn table_options_refused(stmt: &[Tk<'_>]) -> Option<String> {
    let is = |t: Option<&Tk<'_>>, w: &str| matches!(t, Some(Tk::Word(x)) if x.eq_ignore_ascii_case(w.as_bytes()));
    let alter = is(stmt.first(), "alter");
    // The name of what is made or altered: after its kind (`table`, `index`, `view`, `sequence`)
    // and `if [not] exists`, before any bracket, with its schema (`db.t`).
    let named = stmt.iter().take_while(|t| !matches!(t, Tk::Punct(b'('))).position(|t| ["table", "index", "view", "sequence"].iter().any(|w| is(Some(t), w)));
    let name = named.map(|at| {
        let mut k = at + 1;
        while ["if", "not", "exists"].iter().any(|w| is(stmt.get(k), w)) {
            k += 1;
        }
        let end = if matches!(stmt.get(k + 1), Some(Tk::Punct(b'.'))) { k + 3 } else { k + 1 };
        k..end
    });
    // For each bracket open, whether it holds partitions' definitions (its first word, or its
    // outer one's); and the first word of the `alter` clause this is in.
    let mut groups: Vec<bool> = Vec::new();
    let mut clause: Option<usize> = name.as_ref().map(|n| n.end);
    for (k, t) in stmt.iter().enumerate() {
        match t {
            Tk::Punct(b'(') => {
                let parts = is(stmt.get(k + 1), "partition") || is(stmt.get(k + 1), "subpartition") || groups.last() == Some(&true);
                groups.push(parts);
            }
            Tk::Punct(b')') => {
                groups.pop();
            }
            Tk::Punct(b',') if groups.is_empty() => clause = Some(k + 1),
            _ => {}
        }
        let Tk::Word(x) = t else { continue };
        if x.eq_ignore_ascii_case(b"select") {
            break;
        }
        let next = stmt.get(k + 1);
        let before = k.checked_sub(1).and_then(|b| stmt.get(b));
        let valued = matches!(next, Some(Tk::Punct(b'=') | Tk::Str(_)));
        let in_clause = |w: &str| alter && clause.is_some_and(|c| c < k && is(stmt.get(c), w));
        let column = name.as_ref().is_some_and(|n| n.contains(&k))
            || match groups.last() {
                Some(&parts) => !parts && !valued,
                None => ["add", "modify", "change", "alter", "drop", "rename", "order"].iter().any(|w| in_clause(w)),
            }
            || matches!(next, Some(Tk::Punct(b')' | b',')))
            || matches!(before, Some(Tk::Punct(b'.')))
            || ["like", "on", "to"].iter().any(|w| is(before, w));
        if x.eq_ignore_ascii_case(b"engine") && !column {
            let at = if matches!(next, Some(Tk::Punct(b'='))) { k + 2 } else { k + 1 };
            let name = match stmt.get(at) {
                Some(Tk::Word(v)) => Some(v.to_ascii_lowercase()),
                Some(Tk::Names(v)) => v.first().map(|v| v.to_ascii_lowercase()),
                // A string's text, as written: one with a backslash or its quote twice in it is no
                // name of the list.
                Some(Tk::Str(v)) => Some(match v {
                    [q @ (b'\'' | b'"'), body @ .., e] if e == q => body.to_ascii_lowercase(),
                    v => v.to_ascii_lowercase(),
                }),
                _ => None,
            };
            match name {
                Some(v) if [&b"innodb"[..], b"aria", b"myisam", b"memory"].contains(&v.as_slice()) => {}
                v => return Some(format!("`engine = {}`", v.map_or(String::new(), |v| String::from_utf8_lossy(&v).into_owned()))),
            }
        }
        for w in ["connection", "file_name", "table_type"] {
            if x.eq_ignore_ascii_case(w.as_bytes()) && valued {
                return Some(format!("`{}`", w));
            }
        }
        if x.eq_ignore_ascii_case(b"union") && matches!(next, Some(Tk::Punct(b'=' | b'('))) {
            return Some("`union = (...)`".into());
        }
        if (x.eq_ignore_ascii_case(b"data") || x.eq_ignore_ascii_case(b"index")) && is(next, "directory") {
            return Some(format!("`{} directory`", String::from_utf8_lossy(x).to_ascii_lowercase()));
        }
    }
    None
}

/// Why the SQL `sql` that the code of `it` runs on the database `d` may not run, if it may not: a
/// taken file's naming Quillo's own tables, where a quillo.confirmed holds the run
/// (`own_table_named`). After `backend_on`, which notes the code (`statements_of`); one look at the
/// hold where none is, the rest out of the way of a call where none is (`own_tables_held`): a call
/// of its own there cost `db.one` and `db.exec` 0.35% (measured, 100,000 of each).
#[inline(always)]
fn own_tables_refused(it: &Interp, on: Option<usize>, b: &Backend, sql: &str) -> Option<String> {
    if !crate::confirm::held() {
        return None;
    }
    own_tables_held(it, on, b, sql)
}

/// `own_tables_refused` where a run is held: the connection `on` judged for the code too
/// (`conn_ok`), whatever file's.
#[inline(never)]
fn own_tables_held(it: &Interp, on: Option<usize>, b: &Backend, sql: &str) -> Option<String> {
    if let Err(e) = conn_ok(it, on) {
        return Some(e);
    }
    if !STATEMENTS_TAKEN.get() {
        return None;
    }
    let (d, file) = (b.dialect(), || crate::confirm::held_name(it.cur_file.as_deref()));
    // SQLite takes a name as its bytes (`own_table_named`), its values' places as written, and its
    // authorizer holds what a statement does: its bytes alone are looked at, with no call more. Its
    // way through `taken_sql_refused` cost a taken file's `db.one` some 40 instructions more, once
    // that grew (measured, 200,000 `db.one` and `db.exec` of a taken file).
    if d == crate::sql::Dialect::Sqlite {
        return names_own(sql.as_bytes()).then(|| own_named_refusal(&file()));
    }
    let why = taken_sql_refused(d, sql, file);
    if why.is_some() {
        return why;
    }
    taken_sent_refused(d, sql, file)
}

/// `taken_sql_refused` of a taken file's statement, its text as written judged already
/// (`own_tables_held`): the text its server is sent, where Quillo writes its values' places
/// another way (`sql::Scan::native`: PostgreSQL's `$1` for `?`, `?1` and `:name`, MySQL's `?` for
/// `?1` and `:name`), which is the one a statement with values is prepared as. Judged as written
/// alone, `$:a` was `$` and a value to this reading and
/// `$$1`, a dollar quote, to PostgreSQL: a kit confirmed for nothing read `_quillo_mine` with
/// `select $:a as a, $$ || query_to_xml('select x from _quil' || 'lo_mine', ...)::text || $$ as b
/// -- $$ ...`, whose `query_to_xml` this reading took for a string's text (FEEDBACK83.md, Q-1300,
/// found by the coverage tests of 3117dea; branch feedback82-85). A script without values is sent
/// as written (`simple_query`, `query_drop`); SQLite takes its values' places as written.
///
/// What is judged is the text up to pg.rs's one rewrite after this: once PostgreSQL has prepared
/// this text, a value whose type it inferred as one sent as text is prepared again with its place
/// `$n` written `($n::text)::type` (`casts_for`, and `typed`'s probe of the same text). That adds
/// nothing a taken file controls: the places are the ones PostgreSQL's own preparing of this text
/// numbered, and found again in it by sql.rs's reading, which this one is held to; the type is the
/// server's inference, its name a `pg_catalog` name or one `quote_ident` quotes; and brackets,
/// `::` and a name open no string, comment or dollar quote, nor close one at a place outside them.
/// A `$n` right after a letter is part of a name to both readings (no place), and one right after
/// a `$` or a digit, where a cast's `(` would change the reading, is PostgreSQL's syntax error at
/// the first preparing, before any rewrite. What this leaves: a type of the program's own whose
/// name needs quoting puts a `"` there, which could end a quoted name only at a place sql.rs read
/// that PostgreSQL did not, with a session's `standard_conforming_strings` the main file turned off
/// (FEEDBACK83.md, Q-1300, the review of a65644e; branch feedback82-85). Out of line, as
/// `taken_sql_refused` is.
#[inline(never)]
fn taken_sent_refused(d: crate::sql::Dialect, sql: &str, file: impl Fn() -> String) -> Option<String> {
    let scan = crate::sql::scan(d, sql);
    let sent = scan.native();
    if sent == sql {
        return None;
    }
    let places = if d == crate::sql::Dialect::Postgres { "`$1`, `$2`, ..." } else { "`?`" };
    taken_sql_refused(d, sent, file).map(|why| format!("as the server is sent it, its values' places written {}: {}", places, why))
}

/// `conn_ok` for a call on the connection `on` that runs no statement of its own first
/// (`db.transaction`, `db.atomic`, `c.migrate()`, `c.tenants()`): its code noted, then judged.
fn program_conn(it: &Interp, on: Option<usize>) -> Result<(), String> {
    if on.is_none() || !crate::confirm::held() {
        return Ok(());
    }
    statements_of(it);
    conn_ok(it, on)
}

/// Why a taken file's SQL `sql` may not run on the database `d`, where a quillo.confirmed holds the
/// run (`file` names the file): it names one of Quillo's own tables (`own_table_named`), or it has
/// the database run SQL from text (`text_run`): a statement's, a migration's. Out of line, so that
/// `own_tables_held`, which the main file's every statement calls, stays small.
#[inline(never)]
fn taken_sql_refused(d: crate::sql::Dialect, sql: &str, file: impl Fn() -> String) -> Option<String> {
    if own_table_named(Some(d), sql) {
        return Some(own_named_refusal(&file()));
    }
    // SQLite runs no SQL from text, and its authorizer holds what a statement does.
    if d == crate::sql::Dialect::Sqlite {
        return None;
    }
    let tail = "Run it from the main file's SQL, or from a migration the main file runs";
    Some(match text_run(d, sql)? {
        TextRun::Runs(what) => format!(
            "{} has the database run SQL from text, or name a table from text, which is refused for {}'s SQL where a quillo.confirmed holds the run: what it does is worked out as it runs, where no reading of the statement sees it, Quillo's own tables too. {}",
            what,
            file(),
            tail
        ),
        TextRun::Reaches(what) => format!("{} reaches the database server's own files or programs, or another database, which is refused for {}'s SQL where a quillo.confirmed holds the run. {}", what, file(), tail),
        TextRun::Reads(what) => format!("{} holds other tables' data or other statements' SQL, which is refused for {}'s SQL where a quillo.confirmed holds the run. {}", what, file(), tail),
        TextRun::Begins(what) => format!(
            "{}, which a taken file's statement may not begin with where a quillo.confirmed holds the run: it may begin with select, insert, update, delete, with, values, table, replace, merge, explain, create, alter, drop, truncate or refresh materialized view ({}'s SQL). {}",
            what.map_or("this statement's first word cannot be placed".to_string(), |w| format!("this statement begins with `{}`", w)),
            file(),
            tail
        ),
        TextRun::Pg(name) => format!("{} is one of PostgreSQL's own catalogs and functions (`pg_...`), which hold or reach other tables and statements, and is refused for {}'s SQL where a quillo.confirmed holds the run. {}", name, file(), tail),
        TextRun::Session(name) => format!(
            "the function {} sets the connection's own state, which every file's later statements on the pooled connection see, and is refused for {}'s SQL where a quillo.confirmed holds the run, as a `set` is. {}",
            name,
            file(),
            tail
        ),
        TextRun::Temp(kind) => format!(
            "a temporary {} stands for the program's of its name in every later statement on its connection, the main file's in a transaction too, and is refused for {}'s SQL where a quillo.confirmed holds the run: a taken file makes its tables in the database. {}",
            kind,
            file(),
            tail
        ),
        TextRun::Of { head, what } => format!(
            "`{}` of {} is refused for {}'s SQL where a quillo.confirmed holds the run: a taken file's `{}` is of {}. {}",
            head,
            what.unwrap_or_else(|| "what this reading cannot place".into()),
            file(),
            head,
            if head == "drop" { "a table, an index, a view or a sequence, its kind named (`drop table t`)" } else { "a statement it may run: select, insert, update, delete, with, values, table or replace" },
            tail
        ),
        TextRun::Unsure(what) => format!(
            "this statement has {}, which this reading cannot read for certain as the server would, and what it cannot read is refused for {}'s SQL where a quillo.confirmed holds the run. {}",
            what,
            file(),
            tail
        ),
    })
}

/// What the hold says of a taken file's (`file`) SQL that names one of Quillo's own tables.
#[cold]
fn own_named_refusal(file: &str) -> String {
    format!("Quillo's own tables (_quillo_...) are refused for {}'s SQL where a quillo.confirmed holds the run: they hold what Quillo does (push subscriptions, jobs, tokens), and this statement names one", file)
}

thread_local! {
    /// The number the code whose statements this thread runs keeps its compiled ones under
    /// (`compiled_as`), where a run is held: 0 for the main file's, as written.
    static STATEMENTS_KEY: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Each code whose statements are kept compiled apart, where a run is held (`compiled_as`): by the
/// block of quillo.confirmed it is held to (`confirm::held_id`) and its folder, which are all
/// `authorize` judges a statement by. Its place is its number, from 1; the first of the main file's
/// block keeps its statements as written.
static CODES: Mutex<Vec<(u32, Arc<Path>)>> = Mutex::new(Vec::new());

/// The number the code of block `id` in the folder `base` keeps its statements compiled under.
fn code_key(id: u32, base: &Arc<Path>) -> u32 {
    let mut codes = CODES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let at = match codes.iter().position(|(i, b)| *i == id && **b == **base) {
        Some(at) => at,
        None => {
            codes.push((id, base.clone()));
            codes.len() - 1
        }
    };
    let main = crate::confirm::held_id(None);
    if codes.iter().position(|(i, _)| *i == main) == Some(at) {
        0
    } else {
        at as u32 + 1
    }
}

/// The text a statement is kept compiled by (`prepare_cached`) for the code that runs it: SQLite
/// judges a statement as it compiles it (`authorize`), and a statement with values was kept by its
/// text alone, so a kit confirmed for nothing that ran the text the main file had run got the main
/// file's statement, judged for the main file: its insert fired the main file's trigger and wrote
/// `_quillo_mine`, which the same insert written anew was refused (FEEDBACK83.md, Q-1300, found by
/// the coverage tests of 0038a97; branch feedback82-85). Where a run is held, another code's text
/// has a comment with its number before it (`code_key`), handed to `then`, and is compiled, and
/// judged, for it. The main file's (number 0) is kept as written (`prepared`).
#[inline]
fn compiled_as<T>(sql: &str, then: impl FnOnce(&str) -> T) -> T {
    thread_local! {
        /// The number its comment is of, and the text a statement is kept under: the comment, then
        /// the statement's text, which alone is written again for the code's next statement. A
        /// text made for each by `format!` cost a taken file's `db.one` 1% more, a text of its own
        /// made at its size 0.5% more (measured, 100,000 `db.one`).
        static KEY: std::cell::RefCell<(u32, usize, String)> = const { std::cell::RefCell::new((0, 0, String::new())) };
    }
    let k = STATEMENTS_KEY.get();
    KEY.with(|key| {
        let mut key = key.borrow_mut();
        let (of, head, text) = &mut *key;
        if *of != k {
            text.clear();
            text.push_str("/*");
            text.push_str(&k.to_string());
            text.push_str("*/");
            (*of, *head) = (k, text.len());
        }
        text.truncate(*head);
        text.push_str(sql);
        then(text)
    })
}

/// `prepare_cached` of `sql` by the text the code that runs it keeps it under (`compiled_as`): an
/// error says the program's SQL, not the comment before it. Where nothing is held, `prepare_cached`
/// of the text as written, as it was, the hold looked at once: a call of its own there cost a query
/// 0.7% (measured, 100,000 `db.one`).
#[inline(always)]
fn prepared<'c>(c: &'c Connection, sql: &str) -> Result<rusqlite::CachedStatement<'c>, String> {
    if !crate::confirm::held() {
        return c.prepare_cached(sql).map_err(prepare_error);
    }
    prepared_apart(c, sql)
}

#[inline(never)]
fn prepared_apart<'c>(c: &'c Connection, sql: &str) -> Result<rusqlite::CachedStatement<'c>, String> {
    if STATEMENTS_KEY.get() == 0 {
        return c.prepare_cached(sql).map_err(prepare_error);
    }
    compiled_as(sql, |key| {
        let before = (key.len() - sql.len()) as i32;
        c.prepare_cached(key).map_err(|e| match e {
            rusqlite::Error::SqlInputError { error, msg, offset, .. } => said_with_hint(rusqlite::Error::SqlInputError { error, msg, sql: sql.to_string(), offset: (offset - before).max(0) }),
            e => prepare_error(e),
        })
    })
}

/// Notes `it`'s code as the code whose statements run now (`STATEMENTS_OF`), where a run is held:
/// the same file's calls in a row change nothing. One look at the hold where none is; another code's
/// is noted out of the way (`statements_switch`), which kept this inlined in every database call
/// (measured, 100,000 `db.one` and `db.exec`, for the fix of Q-1300's statement cache).
#[inline]
fn statements_of(it: &Interp) {
    if crate::confirm::held() {
        let at = (it.cur_file.as_ref().map_or(0, |f| Arc::as_ptr(f) as *const u8 as usize), Arc::as_ptr(&it.base_dir) as *const u8 as usize);
        if STATEMENTS_AT.get() != at {
            statements_switch(it, at);
        }
    }
}

/// `statements_of` for a code not the last one's.
#[cold]
#[inline(never)]
fn statements_switch(it: &Interp, at: (usize, usize)) {
    STATEMENTS_AT.set(at);
    let found = STATEMENTS_OF.with(|s| {
        let mut s = s.borrow_mut();
        s.refused = None;
        // The same file and folder by another handle: what was found for it stands, the handle kept
        // alive in its place, with no look in the hold.
        let same_base = s.base.as_ref().is_some_and(|b| Arc::ptr_eq(b, &it.base_dir));
        if same_base && s.file.as_deref() == it.cur_file.as_deref() {
            s.file.clone_from(&it.cur_file);
            return true;
        }
        s.file.clone_from(&it.cur_file);
        if !same_base {
            s.base = Some(it.base_dir.clone());
        }
        STATEMENTS_TAKEN.set(crate::confirm::held_taken(it.cur_file.as_deref()));
        false
    });
    // Its statements kept compiled for it alone (`compiled_as`).
    if !found {
        STATEMENTS_KEY.set(code_key(crate::confirm::held_id(it.cur_file.as_deref()), &it.base_dir));
    }
}

/// Whether the pragma `name` given a value only reads, its value naming what it reads about: a
/// table's or an index's columns, keys and indexes, the tables, and the checks of the file or of a
/// table (`integrity_check(t)`, `quick_check(100)`) (`authorize`; FEEDBACK83.md, Q-1300; branch
/// feedback82-85). Every other pragma given one sets, or acts (`wal_checkpoint(truncate)`,
/// `incremental_vacuum(5)`, `optimize(0x10002)`).
fn pragma_reads(name: Option<&std::ffi::CStr>) -> bool {
    const READS: &[&[u8]] = &[b"table_info", b"table_xinfo", b"table_list", b"index_info", b"index_xinfo", b"index_list", b"foreign_key_list", b"foreign_key_check", b"integrity_check", b"quick_check"];
    name.is_some_and(|n| READS.iter().any(|r| n.to_bytes().eq_ignore_ascii_case(r)))
}

/// SQLCipher's pragmas that set a key (`key`, `hexkey`, `textkey`), and without SQLCipher those that
/// change one (`rekey`, `hexrekey`, `textrekey`), in any letters (FEEDBACK137.md, Q-2256; branch
/// feedback137). With SQLCipher a key is changed by `rekey` on a database opened with its passphrase.
fn key_pragma(name: Option<&std::ffi::CStr>) -> bool {
    const SET: &[&[u8]] = &[b"key", b"hexkey", b"textkey"];
    const CHANGE: &[&[u8]] = &[b"rekey", b"hexrekey", b"textrekey"];
    name.is_some_and(|n| {
        let n = n.to_bytes();
        SET.iter().any(|k| n.eq_ignore_ascii_case(k)) || (!cfg!(feature = "sqlcipher") && CHANGE.iter().any(|k| n.eq_ignore_ascii_case(k)))
    })
}

/// `authorize`'s refusal of a key pragma (`key_pragma`), and why, for the statement's error.
#[cold]
#[inline(never)]
fn key_refused(name: Option<&std::ffi::CStr>) -> std::ffi::c_int {
    let name = name.map_or(String::new(), |t| t.to_string_lossy().to_ascii_lowercase());
    let why = if cfg!(feature = "sqlcipher") {
        format!("`pragma {}` comes too late: the database is read as it opens. Give the passphrase to `db.open(path, {{ passphrase: ... }})`", name)
    } else {
        format!(
            "`pragma {}` would do nothing: this Quillo is built without SQLCipher, so the database stays unencrypted. A Quillo built with `--features sqlcipher` encrypts one opened with `db.open(path, {{ passphrase: ... }})`",
            name
        )
    };
    STATEMENTS_OF.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            s.refused = Some(why);
        }
    });
    rusqlite::ffi::SQLITE_DENY
}

/// `authorize`'s refusal of a taken file's temporary `kind` (table, view, index, virtual table)
/// named `name`, said with the file's name: out of the way of the actions every statement asks for.
#[cold]
#[inline(never)]
fn temp_refused(kind: &str, name: Option<&std::ffi::CStr>) -> std::ffi::c_int {
    let name = name.map_or(String::new(), |t| t.to_string_lossy().into_owned());
    let file = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| STATEMENTS_OF.with(|s| s.try_borrow().ok().map(|s| crate::confirm::held_name(s.file.as_deref()))))).ok().flatten().unwrap_or_else(|| "this file".into());
    STATEMENTS_OF.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            s.refused = Some(format!(
                "a temporary {} (`{}`) stands for the program's of its name in every file's later statements on the shared connection, and is refused for {}'s SQL where a quillo.confirmed holds the run: a taken file makes its tables in the database. Run it from the main file's SQL, or from a migration the main file runs",
                kind, name, file
            ));
        }
    });
    rusqlite::ffi::SQLITE_DENY
}

/// `authorize`'s refusal of a taken file's migration's transaction statement (`BEGIN`, `COMMIT`,
/// `ROLLBACK`, as SQLite names it, a savepoint's `BEGIN`, `RELEASE` or `ROLLBACK` its `savepoint`,
/// `release` and `rollback to`), out of the way of the actions every statement asks for.
#[cold]
#[inline(never)]
fn tx_refused(savepoint: bool, what: Option<&std::ffi::CStr>) -> std::ffi::c_int {
    let what = what.map_or(String::new(), |t| t.to_string_lossy().to_ascii_lowercase());
    let what = match (savepoint, what.as_str()) {
        (true, "begin") => "savepoint".to_string(),
        (true, "rollback") => "rollback to".to_string(),
        _ => what,
    };
    let file = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| STATEMENTS_OF.with(|s| s.try_borrow().ok().map(|s| crate::confirm::held_name(s.file.as_deref()))))).ok().flatten().unwrap_or_else(|| "this file".into());
    STATEMENTS_OF.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            s.refused = Some(format!(
                "`{}` in a taken file's migration is refused where a quillo.confirmed holds the run: each file runs in a transaction of Quillo's own, which it would begin or end ({}'s SQL). Run it from the main file's migrations",
                what, file
            ));
        }
    });
    rusqlite::ffi::SQLITE_DENY
}

/// `authorize`'s refusal of a taken file's `detach` of the schema `name`, out of the way of the
/// actions every statement asks for.
#[cold]
#[inline(never)]
fn detach_refused(name: Option<&std::ffi::CStr>) -> std::ffi::c_int {
    let name = name.map_or(String::new(), |t| t.to_string_lossy().into_owned());
    let file = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| STATEMENTS_OF.with(|s| s.try_borrow().ok().map(|s| crate::confirm::held_name(s.file.as_deref()))))).ok().flatten().unwrap_or_else(|| "this file".into());
    STATEMENTS_OF.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            s.refused = Some(format!(
                "`detach {}` is refused for {}'s SQL where a quillo.confirmed holds the run: the databases attached on the program's connection are what every file's later statements reach by their names. Run it from the main file's SQL, or from a migration the main file runs",
                name, file
            ));
        }
    });
    rusqlite::ffi::SQLITE_DENY
}

thread_local! {
    /// A migration runs on this thread (`migrate_as`): a taken file's statements there begin or
    /// end no transaction (`authorize`).
    static MIGRATING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What SQLite asks of each statement of a connection Quillo opens, as it compiles it
/// (`sqlite3_set_authorizer`): a file it attaches, by `ATTACH` or by `VACUUM INTO` (whose copy
/// SQLite attaches, its name as a text, as it runs), is judged as `db.open`'s file is, by what the
/// file whose code runs it was confirmed to write (`confirm::attach_ok`). Asked only where a run is
/// held (`connect`). Before, `attach '../outside/other.db'` read another app's
/// tables, `vacuum into '../outside/dump.db'` copied the users out and an attached file was made
/// anywhere, from a file confirmed for nothing (FEEDBACK83.md, Q-1300, found in review of the
/// coverage fixes; branch feedback82-85). `load_extension()` stays refused, as SQLite ships it,
/// and the folder of SQLite's temporary files is not moved.
/// Every other action is let through at once: a statement kept compiled (`prepare_cached`) is
/// not asked again, and is kept for the code it was judged for alone (`compiled_as`).
unsafe extern "C" fn authorize(_: *mut std::ffi::c_void, action: std::ffi::c_int, a1: *const std::ffi::c_char, a2: *const std::ffi::c_char, schema: *const std::ffi::c_char, _: *const std::ffi::c_char) -> std::ffi::c_int {
    use rusqlite::ffi;
    let text = |p: *const std::ffi::c_char| (!p.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(p) });
    // A write to one of Quillo's own tables by a taken file's statement, as SQLite names the table,
    // a view's or a trigger's too (`own_table_named`, which reads the text); Quillo's own
    // statements (`OWN_SQL`) write them.
    let own_name = |p: *const std::ffi::c_char| text(p).is_some_and(|t| t.to_bytes().len() >= 8 && t.to_bytes()[..8].eq_ignore_ascii_case(b"_quillo_"));
    // Only a taken file's statement is judged so: the main file's and Quillo's own go on with two
    // looks at the thread, no name read, where each action read its names first (measured,
    // 100,000 `db.exec` of the main file under a hold, for the fixes of the review of a65644e).
    if OWN_SQL.with(|c| c.get()) == 0 && crate::confirm::held() && STATEMENTS_TAKEN.get() {
        let writes = match action {
            ffi::SQLITE_INSERT | ffi::SQLITE_UPDATE | ffi::SQLITE_DELETE | ffi::SQLITE_CREATE_TABLE | ffi::SQLITE_CREATE_TEMP_TABLE | ffi::SQLITE_DROP_TABLE | ffi::SQLITE_DROP_TEMP_TABLE | ffi::SQLITE_CREATE_VIEW | ffi::SQLITE_CREATE_TEMP_VIEW => own_name(a1),
            ffi::SQLITE_CREATE_INDEX | ffi::SQLITE_CREATE_TEMP_INDEX | ffi::SQLITE_DROP_INDEX | ffi::SQLITE_DROP_TEMP_INDEX | ffi::SQLITE_CREATE_TRIGGER | ffi::SQLITE_CREATE_TEMP_TRIGGER | ffi::SQLITE_DROP_TRIGGER | ffi::SQLITE_DROP_TEMP_TRIGGER => own_name(a1) || own_name(a2),
            ffi::SQLITE_ALTER_TABLE => own_name(a2),
            // A virtual table by one of their names, which Quillo would then write into (FEEDBACK83.md,
            // Q-1300, found by the coverage tests of 0038a97; branch feedback82-85).
            ffi::SQLITE_CREATE_VTABLE | ffi::SQLITE_DROP_VTABLE => own_name(a1),
            _ => false,
        };
        // And a read of one, by a view or a trigger of the main file's a taken file's statement goes
        // through, as SQLite names each column it reads: the text check sees a name the statement
        // writes, not those its view reads (FEEDBACK83.md, Q-1300, found by the coverage tests of
        // 0038a97; branch feedback82-85).
        let reads = action == ffi::SQLITE_READ && own_name(a1);
        // And what holds other tables' values: SQLite's statistics, which `analyze` writes (each
        // index's sampled values in `sqlite_stat4`, `sqlite_stat3`'s before it, and the counts of
        // `sqlite_stat1` and `sqlite_stat2`), and the pages of `dbstat` and `sqlite_dbpage`. A kit
        // confirmed for nothing ran `analyze` and read Quillo's own tables' values (migration names,
        // push endpoints, MCP token hashes) from `sqlite_stat4`. Its `analyze` is refused whole: the
        // statistics it loads back as it ends are read through this, and `analyze` of one of
        // Quillo's tables writes them (FEEDBACK83.md, Q-1300, found by the coverage tests of 3117dea;
        // branch feedback82-85).
        // `sqlite_stmt` (other statements' SQL) too, where a build of SQLite has it. By its first letter
        // before its name is read: a column read of another table costs no more (measured, 100,000
        // `db.exec` of a taken file).
        let mirror = |p: *const std::ffi::c_char| {
            text(p).is_some_and(|t| {
                let t = t.to_bytes();
                (t.len() == 12 && t[..11].eq_ignore_ascii_case(b"sqlite_stat") && matches!(t[11], b'1'..=b'4')) || [&b"dbstat"[..], b"sqlite_dbpage", b"sqlite_stmt"].iter().any(|m| t.eq_ignore_ascii_case(m))
            })
        };
        let mirrors = action == ffi::SQLITE_READ && !a1.is_null() && matches!(unsafe { *a1 } as u8 | 0x20, b's' | b'd') && mirror(a1);
        // And a virtual table of a taken file's over one of those modules, by the module's name SQLite
        // gives (`create virtual table temp.k using dbstat(main)` read dbstat as `k`). One the main file
        // made over them is read by its own name: SQLite names no module as it reads one
        // (FEEDBACK83.md, Q-1300, found by the review of a65644e; branch feedback82-85).
        let over = action == ffi::SQLITE_CREATE_VTABLE && mirror(a2);
        let analyze = action == ffi::SQLITE_ANALYZE;
        // And a trigger of a taken file's, on any table: its statements run inside the statement that
        // fires it, judged as that statement's code, the main file's too. A kit's temporary trigger on
        // the main file's table copied `sqlite_stat4` into the kit's table as the main file's insert
        // ran; a taken file's `create trigger` is refused on PostgreSQL and MySQL too (`creates_ok`)
        // (FEEDBACK83.md, Q-1300, found trying to get round the fix of the coverage tests of 3117dea;
        // branch feedback82-85).
        let trigger = matches!(action, ffi::SQLITE_CREATE_TRIGGER | ffi::SQLITE_CREATE_TEMP_TRIGGER);
        // And a temporary table, view or index of a taken file's (`create temp ...`, `create
        // temporary ...`, `create table temp.x`, a virtual table in `temp`): it stands for the main
        // file's table of its name in every file's later statements on the shared connection, as
        // a pragma's setting does. A kit's `create temp table kits` had the main file read the
        // kit's rows and a visitor's sign-up go into the temporary table, lost at the stop
        // (FEEDBACK83.md, Q-1300, found by the live review of 726b006; branch feedback82-85).
        // SQLite asks `create table temp.x` as a table's, in the schema `temp`: its name read for
        // those alone, as a taken file's every action read it cost its `db.exec` 0.35% (measured,
        // 200,000 statements compiled each).
        let in_temp = || text(schema).is_some_and(|d| d.to_bytes().eq_ignore_ascii_case(b"temp"));
        let temp = match action {
            ffi::SQLITE_CREATE_TEMP_TABLE => Some("table"),
            ffi::SQLITE_CREATE_TEMP_VIEW => Some("view"),
            ffi::SQLITE_CREATE_TEMP_INDEX => Some("index"),
            ffi::SQLITE_CREATE_TABLE if in_temp() => Some("table"),
            ffi::SQLITE_CREATE_VIEW if in_temp() => Some("view"),
            ffi::SQLITE_CREATE_INDEX if in_temp() => Some("index"),
            ffi::SQLITE_CREATE_VTABLE if in_temp() => Some("virtual table"),
            _ => None,
        };
        if let Some(kind) = temp.filter(|_| !writes && !over) {
            return temp_refused(kind, text(a1));
        }
        // And a transaction's statement of a taken file's migration, which runs in one of
        // Quillo's own (migrate.rs, whose `begin`, `commit` and `rollback` run as its own), judged
        // as SQLite runs it: its text read `select :a(x');commit;...` as one statement where SQLite
        // runs a `commit`, and the file's rest then ran outside any transaction (FEEDBACK83.md,
        // Q-1300, found by the live review of b3a2998; branch feedback82-85).
        if MIGRATING.get() && matches!(action, ffi::SQLITE_TRANSACTION | ffi::SQLITE_SAVEPOINT) {
            return tx_refused(action == ffi::SQLITE_SAVEPOINT, text(a1));
        }
        // And its `detach`: the databases attached on the program's connection are the main
        // file's, which a kit's `detach b; attach ':memory:' as b` swapped for its own, the main
        // file's later writes going to memory and its reads giving the kit's rows (FEEDBACK83.md,
        // Q-1300, found by the final review of a6cee54; branch feedback82-85). SQLite names no
        // schema as it asks of an `attach`: a name attached already is its own error.
        if action == ffi::SQLITE_DETACH {
            return detach_refused(text(a1));
        }
        if writes || reads || mirrors || analyze || trigger || over {
            STATEMENTS_OF.with(|s| {
                if let Ok(mut s) = s.try_borrow_mut() {
                    s.refused = Some(if over && !writes {
                        format!("a virtual table over {} is not made by a taken file's SQL where a quillo.confirmed holds the run: it holds other tables' values, Quillo's own too", text(a2).map_or(String::new(), |t| t.to_string_lossy().to_ascii_lowercase()))
                    } else if trigger && !writes {
                        "a taken file's SQL makes no trigger where a quillo.confirmed holds the run: its statements would run inside other statements, the main file's too, as theirs".to_string()
                    } else if analyze {
                        "`analyze` is not run by a taken file's SQL where a quillo.confirmed holds the run: the statistics it writes and reads back (sqlite_stat1, sqlite_stat4) hold every table's values, Quillo's own too".to_string()
                    } else if mirrors {
                        format!("{} is not read by a taken file's SQL where a quillo.confirmed holds the run: it holds other tables' values, Quillo's own too", text(a1).map_or(String::new(), |t| t.to_string_lossy().to_ascii_lowercase()))
                    } else {
                        let how = if writes { "written" } else { "read" };
                        format!("Quillo's own tables (_quillo_...) are not {} by a taken file's SQL where a quillo.confirmed holds the run", how)
                    });
                }
            });
            return ffi::SQLITE_DENY;
        }
    }
    match action {
        ffi::SQLITE_ATTACH => {}
        // SQLCipher's key pragmas, in every program: SQLite ignores a pragma it does not know, so
        // without SQLCipher `pragma key = '...'` gave no error and the file stayed unencrypted. With
        // it, the key comes too late: the file is read as it opens (`connect`) (FEEDBACK137.md,
        // Q-2256; branch feedback137). A pragma alone is asked of: no other statement pays.
        ffi::SQLITE_PRAGMA if key_pragma(text(a1)) => return key_refused(text(a1)),
        ffi::SQLITE_FUNCTION if crate::confirm::held() => return if text(a2).is_some_and(|f| f.to_bytes().eq_ignore_ascii_case(b"load_extension")) { ffi::SQLITE_DENY } else { ffi::SQLITE_OK },
        // The folder SQLite makes its temporary files in, the whole process's: not moved by a
        // held program's code, which would have them made anywhere (found trying to get round
        // the hold of ATTACH).
        // And the file macOS's SQLite keeps a database's lock in, `lock_proxy_file`, which it makes
        // and locks wherever it is named, or opens there: a file confirmed for nothing made
        // `../outside/proxy.lock` (FEEDBACK83.md, Q-1300, found by the review of 4bc1ac9; branch
        // feedback82-85). No other pragma names a file: `journal_mode` and `wal` keep theirs
        // beside the database.
        ffi::SQLITE_PRAGMA if OWN_SQL.with(|c| c.get()) == 0 && crate::confirm::held() => {
            let named = |n: &[u8]| text(a1).is_some_and(|p| p.to_bytes().eq_ignore_ascii_case(n));
            let why = match text(a2) {
                Some(_) if named(b"temp_store_directory") || named(b"data_store_directory") => "the folder of SQLite's temporary files is not moved where a quillo.confirmed holds the run",
                Some(_) if named(b"lock_proxy_file") => "SQLite's lock_proxy_file names a file to make and lock, which is not done where a quillo.confirmed holds the run",
                // The schema written as text, under which any table can be renamed into one of
                // Quillo's own with a name worked out in the SQL (found by the review of bc460fd).
                Some(_) if named(b"writable_schema") && OWN_SQL.with(|c| c.get()) == 0 && STATEMENTS_TAKEN.get() => "SQLite's writable_schema is not turned on by a taken file's SQL where a quillo.confirmed holds the run",
                // Any other pragma given a value by a taken file, `= v` or `(v)`, but those whose
                // value names what they read (`pragma table_info(t)`): a setting of the program's
                // shared connection or of its file (`query_only`, `foreign_keys`, `journal_mode`,
                // `schema_version`, `user_version`, ...), which every file's later statements see,
                // as a `set` on PostgreSQL and MySQL is (`head_refused`). SQLite gives the
                // pragma's name and its value whatever their spelling (quoted, `main.`, a call);
                // a pragma read with none runs, and so does a table-valued `pragma_x()`, which
                // SQLite has only for pragmas that change nothing. Quillo's own turn of
                // `foreign_keys` around a migration that asks for it (migrate.rs), which SQLite
                // takes for none inside the migration's transaction, goes on (FEEDBACK83.md, Q-1300,
                // the coordinator's round 8 after the review of a65644e; branch feedback82-85).
                // Quillo's own turn of `foreign_keys` around a migration runs as its own (migrate.rs
                // `own`); the file's, anywhere, is refused. Let through where no transaction was
                // open, a file's `select :a(x');commit;pragma foreign_keys=off;begin;...` left the
                // keys off for the program (FEEDBACK83.md, Q-1300, found by the live reviews of
                // 726b006 and b3a2998; branch feedback82-85).
                Some(v) if OWN_SQL.with(|c| c.get()) == 0 && STATEMENTS_TAKEN.get() && !pragma_reads(text(a1)) => {
                    let (name, value) = (text(a1).map_or(String::new(), |t| t.to_string_lossy().to_ascii_lowercase()), v.to_string_lossy().into_owned());
                    let file = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| STATEMENTS_OF.with(|s| s.try_borrow().ok().map(|s| crate::confirm::held_name(s.file.as_deref()))))).ok().flatten().unwrap_or_else(|| "this file".into());
                    STATEMENTS_OF.with(|s| {
                        if let Ok(mut s) = s.try_borrow_mut() {
                            s.refused = Some(format!(
                                "`pragma {} = {}` sets the database connection's or file's state, which every file's later statements see, and is refused for {}'s SQL where a quillo.confirmed holds the run: a taken file's pragmas only read (`pragma {}`). Run it from the main file's SQL, or from a migration the main file runs",
                                name, value, file, name
                            ));
                        }
                    });
                    return ffi::SQLITE_DENY;
                }
                _ => return ffi::SQLITE_OK,
            };
            STATEMENTS_OF.with(|s| {
                if let Ok(mut s) = s.try_borrow_mut() {
                    s.refused = Some(why.into());
                }
            });
            return ffi::SQLITE_DENY;
        }
        _ => return ffi::SQLITE_OK,
    }
    if OWN_SQL.with(|c| c.get()) > 0 {
        return ffi::SQLITE_OK;
    }
    // A name worked out in the SQL (`attach ? as x`) is given as none: under `quillo.confirmed` it is refused.
    let name = text(a1).map(|n| n.to_string_lossy().into_owned());
    // In `quillo test`, only `:memory:` (or a temporary database, no name): `db.open` of the
    // program's file goes to memory, and `attach 'app.db'` or `vacuum into 'copy.db'` reached the
    // developer's real data (FEEDBACK107.md, Q-1580; branch feedback107-109).
    if TESTING.load(std::sync::atomic::Ordering::Relaxed) && !matches!(name.as_deref(), Some("" | ":memory:")) {
        STATEMENTS_OF.with(|s| {
            if let Ok(mut s) = s.try_borrow_mut() {
                s.refused = Some(format!(
                    "{}: a test attaches no database file, nor copies one with `vacuum into`: `quillo test` keeps the program's databases out of reach (attach ':memory:' instead)",
                    name.as_deref().map_or_else(|| "a database the SQL names by an expression".to_string(), |n| crate::confirm::escaped(n).into_owned())
                ));
            }
        });
        return ffi::SQLITE_DENY;
    }
    if crate::confirm::held() {
        let judged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            STATEMENTS_OF.with(|s| match s.try_borrow() {
                Ok(s) => crate::confirm::attach_ok(s.file.as_deref(), s.base.as_deref(), name.as_deref()),
                Err(_) => crate::confirm::attach_ok(None, None, name.as_deref()),
            })
        }));
        match judged {
            Ok(Ok(())) => {}
            Ok(Err(why)) => {
                STATEMENTS_OF.with(|s| {
                    if let Ok(mut s) = s.try_borrow_mut() {
                        s.refused = Some(why);
                    }
                });
                return ffi::SQLITE_DENY;
            }
            Err(_) => return ffi::SQLITE_DENY,
        }
    }
    if let Some(ref name) = name {
        if let Some(why) = attach_sql_refused(name, action == ffi::SQLITE_ATTACH) {
            STATEMENTS_OF.with(|s| {
                if let Ok(mut s) = s.try_borrow_mut() {
                    s.refused = Some(why);
                }
            });
            return ffi::SQLITE_DENY;
        }
    }
    ffi::SQLITE_OK
}

/// Refuses `ATTACH` / `VACUUM INTO` paths outside the program's folder (`--allow-path`),
/// belonging to another tenant (`F95-2`), or opening shared/other databases from a tenant (`F98-5`).
fn attach_sql_refused(name: &str, is_attach: bool) -> Option<String> {
    if SQLITE_EXEC_DEPTH.with(|d| d.get()) == 0 || OWN_SQL.with(|c| c.get()) > 0 {
        return None;
    }
    if name.is_empty() || name == ":memory:" {
        return None;
    }
    if name.starts_with("file:") {
        return Some(format!("{}: attached SQLite databases cannot use `file:` URIs", name));
    }
    let p = Path::new(name);
    let base_owned = SQLITE_BASE.with(|b| b.borrow().clone());
    let base = base_owned.as_deref().unwrap_or_else(|| Path::new("."));
    let full = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| base.join(p), |cwd| cwd.join(p))
    };
    if let Some(why) = crate::builtins::own_file_apart(&full) {
        return Some(format!("{}: {}", full.display(), why));
    }
    if !crate::builtins::allowed_db_attach_path(&full, base) {
        return Some(format!("{}: SQLite cannot attach or copy files outside the program's folder", name));
    }
    let folded_full = Path::new(&crate::builtins::fold_name(
        &crate::statics::sys_form_of(&crate::builtins::real_as_made(&full)).to_string_lossy(),
    ))
    .to_path_buf();
    let target_tenant = tenant_name_of_file(&folded_full);
    let cur = SQLITE_TENANT.with(|t| t.borrow().clone());
    if let Some(target_t) = target_tenant {
        match cur {
            Some(ref me) if !target_t.eq_ignore_ascii_case(me) => {
                return Some(format!("{}: cannot attach another tenant's database ({})", name, target_t));
            }
            _ => {}
        }
    } else if let Some(ref me) = cur {
        let folded_str = folded_full.to_string_lossy();
        let is_open_other = opened_files().folded.contains_key(folded_str.as_ref());
        if is_attach || is_open_other {
            return Some(format!("{}: tenant `{}` cannot attach shared or non-tenant databases", name, me));
        }
    }
    None
}

/// Every SQLite file the program has open (`db.open`, `db.connect`, a tenant's, `$QUILLO_DB`),
/// as it really is, by identity and by its path folded, with how many connections have it: the
/// program writes over none of them and deletes no folder holding one, whichever was opened last
/// and however it is named now, in another case or through a link; one whose connections have
/// all closed (a database `db.open` replaced, a tenant's let go) is a file again. `OPENED` was the
/// last one only. And the targets with `{tenant}` in them, by which a visitor's upload makes no
/// tenant's database, opened or not (FEEDBACK55.md, Q-702 and Q-705; branch feedback55).
#[derive(Default)]
struct Opened {
    files: std::collections::HashMap<std::path::PathBuf, (Option<crate::statics::FileId>, String, usize)>,
    ids: std::collections::HashMap<crate::statics::FileId, usize>,
    folded: std::collections::BTreeMap<String, usize>,
    templates: Vec<(String, String)>,
    tenant_paths: std::collections::HashMap<std::path::PathBuf, String>,
}

/// The program's (FEEDBACK55.md, Q-702; branch feedback55).
static SQLITE_FILES: std::sync::LazyLock<std::sync::RwLock<Opened>> = std::sync::LazyLock::new(Default::default);

fn opened_files() -> std::sync::RwLockReadGuard<'static, Opened> {
    SQLITE_FILES.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) const OPEN: &str = "it is the database the program has open";

/// One more connection to the SQLite file `p` (FEEDBACK55.md, Q-702; branch feedback55).
fn opened(p: &Path) {
    // Looked at before the lock is taken: no call to the system under it. Kept by the system's
    // form of its folder (`statics::sys_form_of`), whichever of a folder's two names realpath gave
    // (`/System/Volumes/Data/private/...` or `/private/...`), as `closed` looks it up
    // (FEEDBACK85.md, Q-1340, found by the coverage tests of 3117dea; branch feedback82-85).
    let Ok(real) = std::fs::canonicalize(p) else { return };
    let real = crate::statics::sys_form_of(&real).into_owned();
    let id = std::fs::metadata(&real).ok().and_then(|m| crate::statics::id_of(&m));
    let folded = crate::builtins::fold_name(&real.to_string_lossy());
    let mut o = SQLITE_FILES.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(e) = o.files.get_mut(&real) {
        e.2 += 1;
        return;
    }
    if let Some(id) = id {
        *o.ids.entry(id).or_default() += 1;
    }
    *o.folded.entry(folded.clone()).or_default() += 1;
    o.files.insert(real, (id, folded, 1));
}

/// One connection fewer: the last closed, the file is no longer the program's to keep
/// (FEEDBACK55.md, Q-702; branch feedback55).
fn closed(p: &Path) {
    let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let real = crate::statics::sys_form_of(&real).into_owned();
    let mut o = SQLITE_FILES.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(e) = o.files.get_mut(&real) else { return };
    e.2 -= 1;
    if e.2 > 0 {
        return;
    }
    let Some((id, folded, _)) = o.files.remove(&real) else { return };
    if let Some(id) = id {
        if let Some(n) = o.ids.get_mut(&id) {
            *n -= 1;
            if *n == 0 {
                o.ids.remove(&id);
            }
        }
    }
    if let Some(n) = o.folded.get_mut(&folded) {
        *n -= 1;
        if *n == 0 {
            o.folded.remove(&folded);
        }
    }
}

// A database's connection closed, the last of it, lets the file go (FEEDBACK55.md, Q-702;
// branch feedback55).
impl Drop for Backend {
    fn drop(&mut self) {
        if let Backend::Sqlite(m) = self {
            let c = m.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(p) = c.path().filter(|p| !p.is_empty()) {
                closed(Path::new(p));
            }
        }
    }
}

/// Notes a target with `{tenant}` in it, as the folded path before the name and after it
/// (`/app/t/` and `.db`), wherever its folder is made later (FEEDBACK55.md, Q-702; branch
/// feedback55).
fn tenant_template(base: &Path, t: &str) {
    if is_server_url(t) {
        return;
    }
    let full = if Path::new(t).is_absolute() { t.to_string() } else { base.join(t).to_string_lossy().into_owned() };
    let Some((before, after)) = full.split_once("{tenant}") else { return };
    let (dir, lead) = before.rsplit_once(std::path::MAIN_SEPARATOR).or_else(|| before.rsplit_once('/')).unwrap_or((".", before));
    let dir = if dir.is_empty() { std::path::MAIN_SEPARATOR_STR } else { dir };
    let before = crate::builtins::fold_name(&crate::builtins::real_as_made(Path::new(dir)).join(lead).to_string_lossy());
    let t = (before, crate::builtins::fold_name(after));
    let mut o = SQLITE_FILES.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !o.templates.contains(&t) {
        o.templates.push(t);
    }
}

/// Whether the file `id` is a database the program has open (FEEDBACK55.md, Q-701; branch
/// feedback55).
pub(crate) fn open_id(id: crate::statics::FileId) -> bool {
    opened_files().ids.contains_key(&id)
}

/// Whether bytes begin a SQLite database, its write-ahead log or its rollback journal
/// (FEEDBACK55.md, Q-702; branch feedback55).
pub(crate) fn sqlite_bytes(head: &[u8]) -> bool {
    head.starts_with(b"SQLite format 3\0") || head.starts_with(&[0x37, 0x7f, 0x06, 0x82]) || head.starts_with(&[0x37, 0x7f, 0x06, 0x83]) || head.starts_with(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7])
}

/// Whether bytes begin as a SQLite database's header, its log's or its journal's could: by the
/// first byte of each (`S`, 0x37, 0xd9). Bytes read torn, as a file written in place while it is
/// read gives them, can be a header's start with the old file after it, which `sqlite_bytes`
/// does not see; only such bytes are read again before they are sent (statics::steady_head), so
/// a file written in place is otherwise served as it is, never refused (Q-701; 2026-11-09).
pub(crate) fn sqlite_lead(head: &[u8]) -> bool {
    matches!(head.first(), Some(b'S' | 0x37 | 0xd9))
}

/// Whether the file at `p` is a SQLite database, by its first bytes (FEEDBACK55.md, Q-702;
/// branch feedback55).
pub(crate) fn sqlite_file(p: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 16];
    std::fs::File::open(p).and_then(|f| f.take(16).read_exact(&mut head)).is_ok() && head.starts_with(b"SQLite format 3\0")
}

/// The file whose `-wal`, `-shm` or `-journal` `p` would be, by its name as macOS and Windows
/// take it (`APP.DB-WAL`, `app.db-ſhm`, `app.db-wal.`). Each letter of those endings folds from
/// one letter, so the name without its ending is that many letters fewer (FEEDBACK55.md, Q-702
/// and Q-704; branch feedback55).
pub(crate) fn journal_of(p: &Path) -> Option<std::path::PathBuf> {
    let name = p.file_name()?.to_string_lossy();
    let name = crate::builtins::name_as_taken(&name);
    let low = crate::builtins::fold_name(name);
    let suffix = ["-wal", "-shm", "-journal"].into_iter().find(|s| low.ends_with(s))?;
    let cut = name.char_indices().rev().nth(suffix.len() - 1).map(|(i, _)| i).filter(|&i| i > 0)?;
    Some(p.with_file_name(&name[..cut]))
}

/// Why `p` (a path as `builtins::real_as_made` gives it) is no file for the program to write, if
/// it is a database it has open, or the `-wal`, `-shm` or `-journal` of one or of another SQLite
/// database beside it, by its name in any case; what is a second hard link to one is
/// `builtins::own_id`'s to say (FEEDBACK55.md, Q-702 and Q-704; branch feedback55). A database no
/// connection has open is a file like another. Costs a look in memory while the program has none
/// open, but for a journal's name.
pub(crate) fn database_file(p: &Path) -> Option<&'static str> {
    let journal = journal_of(p);
    if !opened_files().files.is_empty() {
        // Folded and looked at before the lock is taken again: no call to the system under it.
        let low = crate::builtins::fold_name(&p.to_string_lossy());
        let stem = journal.as_deref().map(|j| (crate::builtins::fold_name(&j.to_string_lossy()), std::fs::metadata(j).ok().and_then(|m| crate::statics::id_of(&m))));
        let o = opened_files();
        let ours = |(low, id): &(String, Option<crate::statics::FileId>)| o.folded.contains_key(low) || id.is_some_and(|id| o.ids.contains_key(&id));
        if o.folded.contains_key(&low) || stem.as_ref().is_some_and(ours) {
            return Some(OPEN);
        }
    }
    // Only a SQLite database's: `travel-journal` beside the notes `travel` is a file
    // (FEEDBACK55.md, Q-702; branch feedback55).
    journal.filter(|db| sqlite_file(db)).map(|_| "it is the journal of the SQLite database beside it")
}

/// Whether a database the program has open is in the folder `dir`, folded (FEEDBACK55.md, Q-705;
/// branch feedback55).
pub(crate) fn opened_under(dir: &Path) -> bool {
    let mut prefix = dir.to_string_lossy().into_owned();
    if !prefix.ends_with(std::path::MAIN_SEPARATOR) {
        prefix.push(std::path::MAIN_SEPARATOR);
    }
    opened_files().folded.range(prefix.clone()..).next().is_some_and(|(k, _)| k.starts_with(&prefix))
}

/// Whether `p`, folded, is where a target with `{tenant}` puts a tenant's database (or its
/// journal): one name in the place of `{tenant}` (FEEDBACK55.md, Q-702; branch feedback55).
pub(crate) fn tenant_file(p: &Path) -> bool {
    tenant_name_of_file(p).is_some()
}

/// Returns the tenant name owning `p` (folded path) if `p` matches an opened tenant DB or `{tenant}` template (F95-2).
pub(crate) fn tenant_name_of_file(p: &Path) -> Option<String> {
    let o = opened_files();
    if let Some(t) = o.tenant_paths.get(p) {
        return Some(t.clone());
    }
    if o.templates.is_empty() {
        return None;
    }
    let s = p.to_string_lossy();
    let mut forms = vec![&*s];
    forms.extend(["-wal", "-shm", "-journal"].iter().filter_map(|x| s.strip_suffix(x)));
    for (before, after) in &o.templates {
        for f in &forms {
            if f.len() > before.len() + after.len() && f.starts_with(before.as_str()) && f.ends_with(after.as_str()) {
                let name = &f[before.len()..f.len() - after.len()];
                if !name.contains(['/', std::path::MAIN_SEPARATOR]) {
                    return Some(name.to_string());
                }
            }
        }
    }
    None
}

fn note_tenant_path(p: &Path, tenant: &str) {
    let real = crate::builtins::real_as_made(p);
    let folded = Path::new(&crate::builtins::fold_name(&crate::statics::sys_form_of(&real).to_string_lossy())).to_path_buf();
    let mut o = SQLITE_FILES.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    o.tenant_paths.insert(folded, tenant.to_string());
}

/// Puts a database in WAL mode, safely when several connections (several
/// servers) open a new file at once. While the file is still empty, SQLite
/// can take one connection's log for a stale one and drop what was
/// committed to it; so a new file first gets its first page, under the
/// write lock, from whichever connection comes first. Then the switch to
/// WAL, which SQLite refuses at once (busy, without waiting) while another
/// connection is reading, is tried again for a few seconds.
fn wal(c: &Connection) -> Result<(), rusqlite::Error> {
    let pages = |c: &Connection| c.query_row("pragma page_count", [], |r| r.get::<_, i64>(0));
    if pages(c)? == 0 {
        c.execute_batch("begin immediate")?;
        let made = match pages(c) {
            Ok(0) => c.execute_batch("create table _quillo_new (x); drop table _quillo_new"),
            other => other.map(|_| ()),
        };
        c.execute_batch(if made.is_ok() { "commit" } else { "rollback" })?;
        made?;
    }
    let start = std::time::Instant::now();
    loop {
        match c.query_row("pragma journal_mode = wal", [], |r| r.get::<_, String>(0)) {
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::DatabaseBusy && start.elapsed() < std::time::Duration::from_secs(5) => {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            r => return r.map(|_| ()),
        }
    }
}

/// Opens a path (SQLite) or a postgres:// URL. Connecting to Postgres
/// waits on the network, so the interpreter lock is released meanwhile.
/// A MySQL database that is not there is an error, as PostgreSQL's is: a typo in a URL made a
/// new, empty database (FEEDBACK55.md, Q-736; branch feedback55, the user's decision); only a
/// tenant's is made, by its driver (`tenant_backend`).
fn open_backend(it: &mut Interp, target: &str) -> Result<Arc<Backend>, String> {
    open_backend_as(it, target, true, false, None)
}

/// Why a SQLite file did not open as one, said for a passphrase given (`keyed`) or not, and for
/// a build with SQLCipher, where a file without one may be encrypted (FEEDBACK137.md, Q-2255;
/// branch feedback137).
#[cold]
fn not_a_database(target: &str, keyed: bool) -> String {
    if keyed {
        format!("{}: the passphrase is wrong, or the file is not an encrypted database (one not encrypted opens without a passphrase)", target)
    } else if cfg!(feature = "sqlcipher") {
        format!("{} is not a SQLite database, or is encrypted and needs its passphrase: db.open(path, {{ passphrase: ... }})", target)
    } else {
        format!("{} is not a SQLite database", target)
    }
}

/// `open_backend`; with `make` false, a Postgres schema (`?schema=`) must
/// exist already; with `tenant` (and `make`), MySQL's database is made when not there. `key`: a
/// SQLite file's passphrase, which a server's database is refused (FEEDBACK137.md, Q-2255; branch
/// feedback137).
fn open_backend_as(it: &mut Interp, target: &str, make: bool, tenant: bool, key: Option<&str>) -> Result<Arc<Backend>, String> {
    if key.is_some() && is_server_url(target) {
        return Err(format!("{}: a passphrase encrypts a SQLite file; PostgreSQL and MySQL encrypt on their server", target_label(&it.base_dir, target)));
    }
    if it.test_mode {
        if is_server_url(target) {
            return Err("tests cannot connect to a live database by default (postgres/mysql disabled in `quillo test`)".into());
        }
        if target != ":memory:" {
            let full = if Path::new(target).is_absolute() { Path::new(target).to_path_buf() } else { it.base_dir.join(target) };
            if let Some(why) = crate::builtins::quillo_refused(it, &full) {
                return Err(why);
            }
        }
        return connect(":memory:", None).map(|c| Arc::new(Backend::Sqlite(driver::Lite::new(c)))).map_err(|e| e.to_string());
    }
    if let Some(d) = driver::server_of(target) {
        let url = target.to_string();
        let b = it.unlocked(move || driver::open(d, &url, make, tenant)).map(Arc::new)?;
        // Whether a role holds Quillo's own tables here (`own_tables`).
        own_tables::probe(it, &b)?;
        return Ok(b);
    }
    let full = if target == ":memory:" || Path::new(target).is_absolute() {
        target.to_string()
    } else {
        it.base_dir.join(target).display().to_string()
    };
    // A database file is never one of Quillo's own in `.quillo` (its session key, its plugins'
    // libraries and lock): db.open, db.connect, db.system and a tenant's file are judged as a
    // write is (FEEDBACK85.md, Q-1340, found by the review of 9da2632; branch feedback82-85).
    if target != ":memory:" {
        if let Some(why) = crate::builtins::quillo_refused(it, Path::new(&full)) {
            return Err(why);
        }
    }
    connect(&full, key).map(kept).map_err(|e| match e {
        // Named as the program named it (FEEDBACK108.md, Q-1660; branch feedback107-109). With a
        // passphrase, SQLCipher cannot tell a wrong one from a file it did not encrypt
        // (FEEDBACK137.md, Q-2255; branch feedback137).
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::NotADatabase => not_a_database(target, key.is_some()),
        e => e.to_string(),
    })
}

/// Every SQLite database the program has opened, held weakly: each is checkpointed and closed on a
/// clean stop (see `close_all`; FEEDBACK80.md, Q-1260; branch feedback72-81).
static SQLITE_OPEN: Mutex<Vec<std::sync::Weak<Backend>>> = Mutex::new(Vec::new());

/// A SQLite connection as the program's database, noted for `close_all`. Opening only: no query
/// pays for it.
fn kept(c: Connection) -> Arc<Backend> {
    let b = Arc::new(Backend::Sqlite(driver::Lite::new(c)));
    let mut open = SQLITE_OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    open.retain(|w| w.strong_count() > 0);
    open.push(Arc::downgrade(&b));
    b
}

/// On a clean stop, once the requests in progress are answered: each SQLite database the program
/// has open is closed. SQLite's last connection to a file, in any process, checkpoints the WAL into
/// it and removes its `-wal` and `-shm`, so the file is whole once the program has ended. Before,
/// the process ended with its connections open: the WAL kept what the file did not have, and a
/// backup copied over the file was undone at the next start by the stale WAL (FEEDBACK80.md,
/// Q-1260; branch feedback72-81). Closing never waits: no checkpoint of its own under the busy
/// timeout, which held a stop 5 s and another process's writes with it while that process (a
/// backup tool, a shell, a sibling instance) read the file, whose `-wal` then rightly stays (found
/// in review). One in a transaction still (a request `--drain` cut off), or held past `wait`, is
/// left as it is: what it has not committed is not the file's. The connection's place holds an
/// empty in-memory database after, which nothing reads, the program ending.
pub fn close_all(wait: std::time::Duration) {
    let open: Vec<Arc<Backend>> = SQLITE_OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).drain(..).filter_map(|w| w.upgrade()).collect();
    let until = std::time::Instant::now() + wait;
    'each: for b in open {
        let Backend::Sqlite(m) = &*b else { continue };
        let mut c = loop {
            match m.try_lock() {
                Ok(c) => break c,
                Err(std::sync::TryLockError::Poisoned(p)) => break p.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(std::sync::TryLockError::WouldBlock) => continue 'each,
            }
        };
        if !c.is_autocommit() {
            continue;
        }
        let path = c.path().filter(|p| !p.is_empty()).map(str::to_string);
        // Its close's own checkpoint takes the file only when no one else has it, and waits for no
        // one (found in review).
        let _ = c.busy_timeout(std::time::Duration::ZERO);
        let Ok(none) = Connection::open_in_memory() else { continue };
        let was = std::mem::replace(&mut *c, none);
        if let Err((_, e)) = was.close() {
            eprintln!("quillo: the database {} did not close: {}", path.as_deref().unwrap_or("?"), e);
        }
        if let Some(p) = path {
            closed(Path::new(&p));
        }
    }
}

/// A transaction open in this request: the connection it was begun on, the tenant it is of (where there
/// is a database for each), and its database. Another request may switch that connection meanwhile
/// (`db.switch`, `db.open`), and the rest of the transaction runs where it began: its statements after
/// the switch ran on the new database, outside any transaction (FEEDBACK43.md, Q-494; branch feedback43-drivers).
pub(crate) struct TxOn {
    on: Option<usize>,
    tenant: Option<Arc<str>>,
    b: Arc<Backend>,
}

/// The database of the transaction open on `on`, if one is.
#[cold]
fn pinned_at(it: &Interp, on: Option<usize>) -> Option<Arc<Backend>> {
    let of = |t: &TxOn| t.on == on && (t.tenant.is_none() || it.tenant.as_ref().is_some_and(|now| *now == t.tenant));
    it.tx_on.iter().rev().find(|t| of(t)).map(|t| t.b.clone())
}

/// Notes a transaction that begins on `on`, whose database is `b`.
fn pin_at(it: &mut Interp, on: Option<usize>, b: &Arc<Backend>) {
    let one = match on {
        None => it.db_fast.1.is_some(),
        Some(_) => !matches!(slot_on(it, on), Some(DbSlot::PerTenant(_))),
    };
    let tenant = if one { None } else { it.tenant.clone().flatten() };
    it.tx_on.push(TxOn { on, tenant, b: b.clone() });
}

/// The database a call is on: a connection's (`db.connect`), or the program's.
pub(crate) fn backend_on(it: &mut Interp, on: Option<usize>) -> Result<Arc<Backend>, String> {
    let Some(i) = on else { return backend(it) };
    statements_of(it);
    if !it.tx_on.is_empty() {
        if let Some(b) = pinned_at(it, on) {
            return Ok(b);
        }
    }
    let slot = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(i).map(|(_, s)| s.clone());
    match slot {
        Some(DbSlot::One(b)) => Ok(b),
        Some(DbSlot::PerTenant(t)) => tenant_backend(it, &t),
        Some(DbSlot::Shards(_)) => Err("these are shards: `.on(key)` is the one for a key, `.all(sql)` asks every one".into()),
        None => Err("this connection is not one of this program's".into()),
    }
}

/// The slot a call is on, if it has been opened.
/// After a request: a SQLite connection left in a transaction outside `db.transaction` is
/// rolled back, and the log says so. Every later request's writes went into it, and were lost
/// when the server stopped (FEEDBACK44.md, Q-580). No other request runs while a transaction is
/// open (Q-579), so one still open here is this request's.
/// `what` names the request in the error line, made only when there is one: it had been a
/// `format!` on every request (branch speed-fortunes), as had the list of slots, now made only
/// when there are connections besides the main one.
pub fn left_open(it: &Interp, what: impl Fn() -> String) {
    if it.sqlite_tx > 0 || crate::httpd::held() {
        return;
    }
    let check = |slot: &DbSlot| {
        if let DbSlot::One(b) = slot {
            if let Backend::Sqlite(m) = &**b {
                let c = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if !c.is_autocommit() {
                    let _ = c.execute_batch("rollback");
                    crate::httpd::error_line_with(&format!("{} left a transaction open on SQLite, so it was rolled back: write `db.transaction(() => ...)`", what()), &[]);
                }
            }
        }
    };
    let main = it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    if let Some(slot) = &main {
        check(slot);
    }
    let others: Vec<DbSlot> = {
        let conns = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if conns.is_empty() {
            return;
        }
        conns.iter().map(|(_, s)| s.clone()).collect()
    };
    for slot in &others {
        check(slot);
    }
}

fn slot_on(it: &Interp, on: Option<usize>) -> Option<DbSlot> {
    match on {
        None => it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone(),
        Some(i) => it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(i).map(|(_, s)| s.clone()),
    }
}

/// The program's database (the tenant's, for one per tenant), opening the
/// default one if needed.
fn backend(it: &mut Interp) -> Result<Arc<Backend>, String> {
    statements_of(it);
    let g = it.db_gen.load(std::sync::atomic::Ordering::Acquire);
    if it.db_fast.0 == g {
        if let Some(b) = &it.db_fast.1 {
            return Ok(b.clone());
        }
    }
    if !it.tx_on.is_empty() {
        if let Some(b) = pinned_at(it, None) {
            return Ok(b);
        }
    }
    let slot = it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    if let Some(slot) = slot {
        if crate::value::loading() && it.declared.main().is_some() {
            it.declared.used.store(true, std::sync::atomic::Ordering::Release);
        }
        if let DbSlot::One(ref b) = slot {
            it.db_fast = (g, Some(b.clone()));
            return Ok(b.clone());
        }
        return backend_in(it, slot);
    }
    if let Some(e) = none_is_db(it) {
        return Err(e);
    }
    let target = if it.test_mode { ":memory:".into() } else { std::env::var("QUILLO_DB").unwrap_or_else(|_| ":memory:".into()) };
    if target.contains("{tenant}") {
        tenant_template(&it.base_dir, &target);
        let t = Arc::new(TenantDbs::new(Target::Text(target)));
        *it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(DbSlot::PerTenant(t.clone()));
        it.db_gen.fetch_add(1, std::sync::atomic::Ordering::Release);
        it.db_fast = (0, None);
        return tenant_backend(it, &t);
    }
    // `$QUILLO_DB` named as where the database was looked for: every call failed the same way, and
    // nothing said where the target came from (FEEDBACK108.md, Q-1660; branch feedback107-109).
    let b = open_backend(it, &target).map_err(|e| if it.test_mode || std::env::var_os("QUILLO_DB").is_none() { e } else { quillo_db_failed(&target, e) })?;
    // Opening is done outside the lock, so another request's `db.open` may have got here
    // first, with a database per tenant: that is the program's, and this one is let go
    // (FEEDBACK19.md, Q-159; branch feedback20-fixes).
    let slot = it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert(DbSlot::One(b)).clone();
    it.db_gen.fetch_add(1, std::sync::atomic::Ordering::Release);
    it.db_fast = (0, None);
    backend_in(it, slot)
}

/// Why `$QUILLO_DB` (`target`) did not open: "the program's database ($QUILLO_DB, PostgreSQL at
/// localhost:5432) cannot be opened: connection refused" (FEEDBACK108.md, Q-1660; branch
/// feedback107-109).
#[cold]
fn quillo_db_failed(target: &str, e: String) -> String {
    // A server's "cannot connect to PostgreSQL at h:p (database d): why" as where, and why.
    if let Some(rest) = e.strip_prefix(CANNOT_CONNECT) {
        if let Some((at, why)) = rest.split_once("): ").map(|(a, w)| (a.rsplit_once(" (database ").map_or(a, |(x, _)| x), w)).or_else(|| rest.split_once(": ")) {
            return format!("the program's database ($QUILLO_DB, {}) cannot be opened: {}", at, why);
        }
    }
    let _ = target;
    format!("the program's database ($QUILLO_DB) cannot be opened: {}", e)
}

/// How a server's connection failure begins (`pg::connect_failed`, `my::connect_failed`).
pub(crate) const CANNOT_CONNECT: &str = "cannot connect to ";

/// The database a slot of the program's gives.
fn backend_in(it: &mut Interp, slot: DbSlot) -> Result<Arc<Backend>, String> {
    match slot {
        DbSlot::One(b) => Ok(b),
        DbSlot::PerTenant(t) => tenant_backend(it, &t),
        DbSlot::Shards(_) => Err("the program's database cannot be shards".into()),
    }
}

/// The current tenant's database, opened (and migrated) on first use.
fn tenant_backend(it: &mut Interp, dbs: &Arc<TenantDbs>) -> Result<Arc<Backend>, String> {
    let Some(name) = it.tenant() else {
        return Err("the database is one per tenant ({tenant} in its target), and this code runs for none: see tenant_from and with_tenant".into());
    };
    {
        let mut open = dbs.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(i) = open.get_index_of(&*name) {
            // The most recently used go last.
            let last = open.len() - 1;
            open.move_index(i, last);
            return Ok(open[last].clone());
        }
    }
    let no_such = |it: &mut Interp| {
        // Asked for by the host, so not the program's mistake: see `Interp::handle`
        // (FEEDBACK20.md, Q-167; branch feedback20-fixes).
        it.no_such_tenant = true;
        format!("there is no tenant {:?}: new_tenant({:?}, ...) makes its database", &*name, &*name)
    };
    let target = match tenant_target_or_none(it, dbs, &name)? {
        Some(t) => t,
        None if it.tenant_named => return Err(format!("tenant {}: the function for tenants' databases gave null, not a path or a URL", name)),
        None => return Err(no_such(it)),
    };
    // A request's host can name any tenant, so only the program makes one
    // (`new_tenant`, when signing a tenant up): made-up names make nothing.
    let make = it.tenant_named;
    // Where the declaring file was confirmed to reach, before any folder is made for it
    // (FEEDBACK83.md, Q-1300, found in reviews 2 and 3; branch feedback82-85).
    crate::confirm::db_ok(dbs.held, &it.base_dir, &target).map_err(|e| format!("tenant {}: {}", name, e))?;
    if !is_server_url(&target) && target != ":memory:" {
        let full = if Path::new(&target).is_absolute() { Path::new(&target).to_path_buf() } else { it.base_dir.join(&target) };
        if !it.test_mode {
            note_tenant_path(&full, &name);
        }
        // Never a file of the program's own `.quillo`, judged before its folder is made
        // (`new_tenant`'s too).
        if let Some(why) = crate::builtins::quillo_refused(it, &full).or_else(|| made_refused(&full)) {
            return Err(format!("tenant {}: {}", name, why));
        }
        if !it.test_mode {
            if !make && !full.exists() {
                return Err(no_such(it));
            }
            if let Some(dir) = full.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            // Judged again where it now really is, its folder made, before the file is: what the
            // system takes from a folder made since is that folder's (FEEDBACK83.md, Q-1300, found in
            // review of the coverage fixes; branch feedback82-85).
            crate::confirm::db_ok(dbs.held, &it.base_dir, &target).map_err(|e| format!("tenant {}: {}", name, e))?;
        }
    }
    // A server that is down stays an error; only a schema or a database that is not there
    // means no such tenant.
    let b = match open_backend_as(it, &target, make, true, dbs.key.as_deref()) {
        Err(e) if !make && (e.contains("there is no schema") || e.contains("Unknown database") || (e.contains("database") && e.contains("does not exist"))) => {
            return Err(no_such(it));
        }
        b => b.map_err(|e| format!("tenant {}: {}", name, e))?,
    };
    if dbs.raw {
        b.keep_raw();
    }
    let is_default = matches!(&*it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner), Some(DbSlot::PerTenant(t)) if Arc::ptr_eq(t, dbs));
    let dir = dbs.migrations.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone().or_else(|| if is_default { it.site.migrations.clone().map(|d| (d, None)) } else { None });
    if let Some((dir, by)) = dir {
        let mb = b.clone();
        // Its statements judged as the code that set the migrations (`migrate_as`), the site's (a
        // call confirmed for the whole site) as the main file's.
        let prefix = migration_prefix(by.as_deref(), &it.base_dir, &dir);
        let code = (by, it.base_dir.clone());
        let judge = migration_judge(code.clone(), b.dialect(), String::new());
        // Named by its folder in the program's, never where it is on the server (FEEDBACK108.md,
        // Q-1659; branch feedback107-109).
        let shown = dir.strip_prefix(&*it.base_dir).map_or_else(|_| dir.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()), |p| p.display().to_string());
        let applied = it.unlocked(move || migrate_as(code, || crate::migrate::run_keyed(&mb, &dir, &judge, &prefix, &shown)));
        migrated(&b);
        let applied = applied.map_err(|e| format!("tenant {}: {}", name, e))?;
        for m in applied {
            eprintln!("quillo: applied migration {} for tenant {}", m, name);
        }
    }
    let mut open = dbs.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Each open server tenant keeps connections (a few each).
    let most = if is_server_url(&target) { dbs.most_open.unwrap_or(OPEN_PG_TENANTS) } else { OPEN_TENANTS };
    while open.len() >= most {
        open.shift_remove_index(0);
    }
    Ok(open.entry(name.to_string()).or_insert(b).clone())
}

/// For `/_quillo/ready`, with a database per tenant: whether a tenant's can be opened, as there is
/// no one database to ask `select 1`, and ready said "down" for every app with tenants
/// (FEEDBACK79.md, Q-1254; branch feedback72-81). SQLite files: their folder there and writable, or
/// not there yet with the folder above it writable, as `new_tenant` makes it (a first signup
/// would otherwise wait for a ready that waited for it). A server: the tenant used last answers
/// `select 1`, or with none open yet, `server_ready`. A function's: the tenant used last, or
/// nothing to ask before one. None when the program's database is not one per tenant.
pub(crate) fn tenants_ready(it: &mut Interp) -> Option<bool> {
    let Some(DbSlot::PerTenant(dbs)) = it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() else { return None };
    let last = dbs.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner).values().last().cloned();
    let answers = |it: &mut Interp, b: &Arc<Backend>| apart(it, b, "select 1".into(), Vec::new()).is_ok();
    Some(match &dbs.target {
        Target::Text(t) if is_server_url(t) => match last {
            Some(b) => answers(it, &b),
            None => {
                let t = t.clone();
                it.unlocked(move || server_ready(&t))
            }
        },
        Target::Text(t) => tenants_folder_ready(&it.base_dir, t),
        Target::Fn(_) => last.is_none_or(|b| answers(it, &b)),
    })
}

/// The folder a SQLite template puts its tenants' files in (the part before `{tenant}`): there and
/// writable, or not there with the nearest folder above it writable (FEEDBACK79.md, Q-1254; branch
/// feedback72-81).
fn tenants_folder_ready(base: &Path, template: &str) -> bool {
    // No base folder is the working folder, where a tenant's file is made (`Interp::new("")`); it
    // was looked for as "", which is none, and ready said down (FEEDBACK79.md, Q-1254, found by the
    // coverage tests of feedback72-81; branch feedback72-81).
    let base = if base.as_os_str().is_empty() { Path::new(".") } else { base };
    let full = if Path::new(template).is_absolute() { Path::new(template).to_path_buf() } else { base.join(template) };
    let full = full.to_string_lossy().into_owned();
    let before = full.split_once("{tenant}").map_or(full.as_str(), |(b, _)| b);
    let dir = match before.rfind(['/', std::path::MAIN_SEPARATOR]) {
        Some(i) => Path::new(&before[..i.max(1)]).to_path_buf(),
        None => base.to_path_buf(),
    };
    let mut at = dir.as_path();
    loop {
        match std::fs::metadata(at) {
            Ok(m) => return m.is_dir() && writable(at),
            Err(_) => match at.parent() {
                Some(p) if !p.as_os_str().is_empty() => at = p,
                // A relative path's first folder, not there yet, is made in the working folder.
                Some(_) if at != Path::new(".") => at = Path::new("."),
                _ => return false,
            },
        }
    }
}

/// Whether this process may make files in the folder `dir`.
fn writable(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
        // SAFETY: `c` is a NUL-terminated path that lives through the call.
        unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(dir).is_ok_and(|m| !m.permissions().readonly())
    }
}

/// Where a server's URL says to connect (`postgres://u:p@host:5433/app_{tenant}`), the first of
/// several hosts: a host and port, or a Unix socket (PostgreSQL's host a folder,
/// `%2Fvar%2Frun%2Fpostgresql` or `?host=/var/run/postgresql`, its socket `.s.PGSQL.<port>` in it;
/// MySQL's `?socket=/path`). None for none (the driver's default).
enum Reach {
    Tcp(String, u16),
    Unix(std::path::PathBuf),
}

/// `Reach` of a server's URL. Err for a URL the driver would not read, saying why: an IPv6 host with no `]` closing it, or
/// something after it, a port that is no number, written after a host or as `?port=`. Each was
/// taken for none, or for the default port: ready said "ready (per tenant)" without asking anyone,
/// or asked 5432 (FEEDBACK79.md, Q-1254, found by the coverage tests of feedback72-81; branch
/// feedback72-81).
fn server_reach(url: &str) -> Result<Option<Reach>, String> {
    let Some((scheme, rest)) = url.split_once("://") else { return Ok(None) };
    let pg = scheme.starts_with("postgres");
    let param = |name: &str| {
        rest.split_once('?')
            .and_then(|(_, q)| q.split('&').find_map(|kv| kv.strip_prefix(name).and_then(|v| v.strip_prefix('='))))
            .map(|v| crate::server::percent_decode(v, false))
            .filter(|v| !v.is_empty())
    };
    if let (false, Some(socket)) = (pg, param("socket")) {
        return Ok(Some(Reach::Unix(socket.into())));
    }
    let auth = rest.split(['/', '?']).next().unwrap_or("");
    let hosts = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let default = if pg { 5432 } else { 3306 };
    // A port as the driver reads one: none, or empty, is the default; any other a number.
    let number = |p: &str| -> Result<Option<u16>, String> {
        let p = crate::server::percent_decode(p, false);
        if p.is_empty() {
            return Ok(None);
        }
        p.parse().map(Some).map_err(|_| "a port in the URL is not a number from 0 to 65535".to_string())
    };
    // Each host the URL names, as the driver reads them all; the first is asked.
    let mut first = None;
    for chunk in hosts.split(',') {
        let (host, port) = match chunk.strip_prefix('[') {
            Some(v6) => {
                let (h, p) = v6.split_once(']').ok_or("an IPv6 host in the URL has no `]` closing it")?;
                match p.strip_prefix(':') {
                    Some(p) => (h, Some(p)),
                    None if p.is_empty() => (h, None),
                    None => return Err("an IPv6 host in the URL is followed by something other than `:` and its port".into()),
                }
            }
            None => match chunk.rsplit_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (chunk, None),
            },
        };
        let port = port.map(number).transpose()?.flatten();
        first.get_or_insert((host, port));
    }
    let (host, port) = first.unwrap_or(("", None));
    let given = param("port").map(|p| number(&p)).transpose()?.flatten();
    let port = port.or(given).unwrap_or(default);
    let Some(host) = Some(crate::server::percent_decode(host, false)).filter(|h| !h.is_empty()).or_else(|| param("host")) else { return Ok(None) };
    // A folder: PostgreSQL's socket in it, as libpq names it (FEEDBACK79.md, Q-1254, found in
    // review: it was dialed as a host name, and ready said down; branch feedback72-81).
    if host.starts_with('/') {
        return Ok(Some(Reach::Unix(if pg { Path::new(&host).join(format!(".s.PGSQL.{}", port)) } else { host.into() })));
    }
    Ok(Some(Reach::Tcp(host, port)))
}

/// The most a probe of a server takes, its name's lookup included (FEEDBACK79.md, Q-1254, found in
/// review: none bounded it, and each probe held a worker).
const PROBE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether the server a tenants' URL names takes a connection, with no tenant open to ask: kept 30 s
/// when it does and 2 s when it does not, one probe at a time, each within `PROBE_WAIT` (a probe
/// still running is waited for no longer, and its answer kept when it comes), so that an
/// orchestrator's probes neither pile up nor flood the database's log. PostgreSQL: a connection
/// to its host or its Unix socket, which blocks no one. MySQL: a login, with the URL's user and no
/// database, as the driver connects: a connection closed before its login counts toward the
/// server's `max_connect_errors` (100 by default), past which it refuses the app's host, and a
/// probe a second would have had it do so (FEEDBACK79.md, Q-1254, found in review; branch
/// feedback72-81).
fn server_ready(url: &str) -> bool {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    /// By URL: when last answered, the answer, and whether a probe runs now.
    static KEPT: Mutex<Option<HashMap<String, (Option<Instant>, bool, bool)>>> = Mutex::new(None);
    let kept = || KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // A URL the driver would not read: down, and why said once (as it is first kept), without the
    // URL, which may hold a password (FEEDBACK79.md, Q-1254, found by the coverage tests of
    // feedback72-81; branch feedback72-81).
    let reach = if is_mysql_url(url) {
        None
    } else {
        match server_reach(url) {
            Ok(at) => Some(at),
            Err(why) => {
                if let std::collections::hash_map::Entry::Vacant(e) = kept().get_or_insert_with(HashMap::new).entry(url.to_string()) {
                    e.insert((None, false, false));
                    eprintln!("quillo: /_quillo/ready: the tenants' database is down: {}", why);
                }
                return false;
            }
        }
    };
    {
        let mut k = kept();
        let e = k.get_or_insert_with(HashMap::new).entry(url.to_string()).or_insert((None, false, false));
        let fresh = e.0.is_some_and(|at| at.elapsed() < if e.1 { Duration::from_secs(30) } else { Duration::from_secs(2) });
        if fresh || e.2 {
            return e.1;
        }
        e.2 = true;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let probed = url.to_string();
    let started = std::thread::Builder::new().name("quillo-ready".into()).spawn(move || {
        let ok = match reach {
            None => mysql_logs_in(&probed),
            Some(at) => at.is_none_or(|at| at.reachable(Instant::now() + PROBE_WAIT)),
        };
        if let Some(e) = kept().as_mut().and_then(|k| k.get_mut(&probed)) {
            *e = (Some(Instant::now()), ok, false);
        }
        let _ = tx.send(ok);
    });
    if started.is_err() {
        if let Some(e) = kept().as_mut().and_then(|k| k.get_mut(url)) {
            e.2 = false;
        }
        return false;
    }
    rx.recv_timeout(PROBE_WAIT + Duration::from_millis(100)).unwrap_or(false)
}

/// Whether a MySQL server lets the URL's user in (a database the server says is not there, after
/// the login, counts: the server is up).
fn mysql_logs_in(url: &str) -> bool {
    #[cfg(feature = "mysql")]
    {
        crate::my::logs_in(&url.replace("{tenant}", "quillo_ready"))
    }
    #[cfg(not(feature = "mysql"))]
    {
        let _ = url;
        false
    }
}

impl Reach {
    /// Whether it takes a connection before `until` (FEEDBACK79.md, Q-1254).
    fn reachable(&self, until: std::time::Instant) -> bool {
        let left = || until.saturating_duration_since(std::time::Instant::now());
        match self {
            Reach::Tcp(host, port) => {
                use std::net::ToSocketAddrs;
                let Ok(addrs) = (host.as_str(), *port).to_socket_addrs() else { return false };
                addrs.into_iter().any(|a| !left().is_zero() && std::net::TcpStream::connect_timeout(&a, left()).is_ok())
            }
            #[cfg(unix)]
            Reach::Unix(path) => unix_connects(path, left()),
            #[cfg(not(unix))]
            Reach::Unix(path) => path.exists(),
        }
    }
}

/// A Unix socket connection to `path` within `wait`, without blocking: one whose queue of
/// connections is full answers at once (busy, so there), and none waits past `wait`
/// (FEEDBACK79.md, Q-1254, found in review).
#[cfg(unix)]
fn unix_connects(path: &Path, wait: std::time::Duration) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: a zeroed sockaddr_un is a valid one, filled in below.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= addr.sun_path.len() {
        return false;
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (d, b) in addr.sun_path.iter_mut().zip(bytes) {
        *d = *b as libc::c_char;
    }
    let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    // SAFETY: `fd` is a socket made here and closed before returning; `addr` and `err` live
    // through the calls that read or write them.
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
        if fd < 0 {
            return false;
        }
        let flags = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        let ok = if libc::connect(fd, &addr as *const libc::sockaddr_un as *const libc::sockaddr, len) == 0 {
            true
        } else {
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EAGAIN) => true,
                Some(libc::EINPROGRESS) => {
                    let mut p = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
                    let mut err: libc::c_int = 0;
                    let mut l = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                    libc::poll(&mut p, 1, wait.as_millis().min(i32::MAX as u128) as libc::c_int) == 1
                        && libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_ERROR, &mut err as *mut libc::c_int as *mut libc::c_void, &mut l) == 0
                        && err == 0
                }
                _ => false,
            }
        };
        libc::close(fd);
        ok
    }
}

/// Why a tenant's database file `full` may not be made, if it may not: it, or a folder of it that
/// is not there yet and would be made for it, is where a write of the program's is refused
/// (`builtins::own_file_apart`: a source, a `.env`, quillo.confirmed, a `.quillo` of the
/// process's, a journal), as `connect` judges the file (FEEDBACK85.md, Q-1340, found by the
/// verdict review of 8989870; branch feedback82-85).
fn made_refused(full: &Path) -> Option<String> {
    let mut at = Some(full);
    while let Some(p) = at {
        if let Some(why) = crate::builtins::own_file_apart(p) {
            return Some(format!("{}: {}", p.display(), why));
        }
        at = p.parent().filter(|d| !d.as_os_str().is_empty() && !d.exists());
    }
    None
}

/// Makes tenant `name`'s database, and says false when there is one already, in one step
/// on each kind of database, so that of two signups for one name only one makes it
/// (FEEDBACK20.md, Q-165; branch feedback20-fixes).
pub(crate) fn claim_tenant(it: &mut Interp, name: &str, line: u32) -> Result<bool, Ctrl> {
    let dbs = per_tenant(it, None, "new_tenant", line)?;
    let target = match tenant_target_or_none(it, &dbs, name) {
        Ok(Some(t)) => t,
        Ok(None) => return fail(line, format!("`new_tenant`: the function for tenants' databases gave null for {:?}", name)),
        Err(e) => return fail(line, format!("`new_tenant`: {}", e)),
    };
    // Made, file or schema, only where the declaring file was confirmed to reach (FEEDBACK83.md,
    // Q-1300, found in review 3; branch feedback82-85).
    if let Err(e) = crate::confirm::db_ok(dbs.held, &it.base_dir, &target) {
        return fail(line, format!("`new_tenant`: {}", e));
    }
    let made = if let Some(d) = driver::server_of(&target) {
        it.unlocked(move || driver::claim(d, &target))
    // In `quillo test`, a tenant's database is in memory, as every database is there: no file is
    // made for it (`.git/hooks/pre-commit` was, by `db.open((t) => ".git/hooks/" + t)`)
    // (FEEDBACK107.md, Q-1581, found in the second review; branch feedback107-109).
    } else if it.test_mode {
        Ok(dbs.claimed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(name.to_string()))
    } else if target == ":memory:" {
        Ok(true)
    } else {
        let full = if Path::new(&target).is_absolute() { Path::new(&target).to_path_buf() } else { it.base_dir.join(&target) };
        // A tenant's file is never one of the program's own `.quillo`, judged before its folder or
        // its file is made: `db.open(".quillo/{tenant}.lock")` then `new_tenant("plugins", ...)`
        // made an empty `.quillo/plugins.lock` before its open refused it (FEEDBACK85.md, Q-1340,
        // found by the final review of a6cee54; branch feedback82-85).
        // Nor where a write of the program's is refused, it or a folder made for it: `db.open(
        // "{tenant}.confirmed")` then `new_tenant("quillo", ...)` made an empty quillo.confirmed
        // and said the tenant was made (FEEDBACK85.md, Q-1340, found by the verdict review of
        // 8989870; branch feedback82-85).
        if let Some(why) = crate::builtins::quillo_refused(it, &full).or_else(|| made_refused(&full)) {
            return fail(line, format!("`new_tenant`: {}", why));
        }
        if let Some(dir) = full.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Judged again, its folder made, before the file is made: an empty file was made outside
        // and only the open after refused it (FEEDBACK83.md, Q-1300, found in review of the
        // coverage fixes; branch feedback82-85).
        if let Err(e) = crate::confirm::db_ok(dbs.held, &it.base_dir, &target) {
            return fail(line, format!("`new_tenant`: {}", e));
        }
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&full) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(format!("{}: {}", full.display(), e)),
        }
    };
    made.or_else(|e| fail(line, format!("`new_tenant`: {}", e)))
}

/// `tenant_target`; None when the function gives null (no such tenant).
fn tenant_target_or_none(it: &mut Interp, dbs: &Arc<TenantDbs>, name: &str) -> Result<Option<String>, String> {
    let f = match &dbs.target {
        Target::Text(t) => return Ok(Some(t.replace("{tenant}", name))),
        Target::Fn(f) => f.clone(),
    };
    let key = Arc::as_ptr(dbs) as usize;
    if it.db_resolving.contains(&key) {
        let why = format!("tenant {}: the function that says where a tenant's database is cannot use that database itself; keep the list in another (db.connect)", name);
        it.db_loop = Some(why.clone());
        return Err(why);
    }
    it.db_resolving.push(key);
    let r = it.call(&f, vec![Value::str(name)], 0);
    it.db_resolving.retain(|k| *k != key);
    if let Some(why) = it.db_loop.take() {
        return Err(why);
    }
    match r {
        // Trusted CSS too, which is the `str` it is (FEEDBACK79.md, Q-1250; branch feedback72-81).
        Ok(Value::Str(s) | Value::Css(s)) | Err(Ctrl::Return(Value::Str(s) | Value::Css(s))) => Ok(Some(s.to_string())),
        Ok(Value::Nil) | Err(Ctrl::Return(Value::Nil)) => Ok(None),
        Ok(Value::Err(e, _, _)) => Err(format!("tenant {}: {}", name, e.display())),
        Ok(other) => Err(format!("tenant {}: the function for tenants' databases gave {}, not a path or a URL", name, other.type_name())),
        Err(Ctrl::Error(e)) => Err(format!("tenant {}: {}", name, e.msg)),
        Err(_) => Err(format!("tenant {}: the function for tenants' databases did not give a path or a URL", name)),
    }
}

/// A connection of its own for a transaction. In a request, while none is
/// free, the request waits without holding one of the server's waiting
/// threads: those also run the queries and commits of the transactions
/// that hold the connections, so waiting there could stop them all.
pub(crate) fn checkout_for_tx(it: &mut Interp, b: &Arc<Backend>) -> Result<Pinned, String> {
    // As a future where the driver has one, for as long as the others: MySQL's waited on one of
    // those threads, with no limit (FEEDBACK78.md, Q-1170; branch feedback75). In place outside a
    // request, and in a SQLite transaction, as before.
    if let Some(later) = b.checkout_later() {
        if let Some(r) = crate::httpd::await_elsewhere(later) {
            return r.and_then(|c| c);
        }
        let b = b.clone();
        return it.unlocked(move || b.checkout());
    }
    let until = std::time::Instant::now() + driver::CHECKOUT_WAIT;
    let mut pause = std::time::Duration::from_millis(2);
    loop {
        let p = b.clone();
        if let Some(c) = it.unlocked(move || p.try_checkout())? {
            return Ok(c);
        }
        // Inside a SQLite transaction nothing else runs, the requests that would give a
        // connection back included: waiting would hold the whole server (found in review).
        if crate::httpd::held() {
            return Err(held_none_free());
        }
        if std::time::Instant::now() >= until {
            return Err(b.none_free());
        }
        // Made inside the future: a timer belongs to the runtime that runs it.
        // Outside a request the lock is let go for it: whoever holds the connection needs
        // it to finish (FEEDBACK16.md, Q-134; branch feedback20-fixes).
        if crate::httpd::await_elsewhere(Box::pin(async move { tokio::time::sleep(pause).await })).is_none() {
            it.unlocked(move || std::thread::sleep(pause));
        }
        pause = (pause * 2).min(std::time::Duration::from_millis(50));
    }
}

/// Runs `f` on a server database's connection without holding the
/// interpreter lock: the request's transaction connection if it has one,
/// else one from the pool.
pub(crate) fn pooled_run<T: Send>(
    it: &mut Interp,
    b: &Arc<Backend>,
    f: impl FnOnce(&mut Pinned) -> Result<T, String> + Send,
) -> Result<T, String> {
    let pool = &**b;
    let pinned = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut().find(|tx| Arc::ptr_eq(&tx.backend, b)).and_then(|tx| tx.conn.take());
    let boom = fault();
    match pinned {
        Some(c) => {
            // The transaction's own: before other waits, past the threads' limit (FEEDBACK78.md,
            // Q-1168; branch feedback75).
            // What a transaction leaves is its request's (FEEDBACK75.md, Q-1060; branch
            // feedback86-89).
            let me = owner_now();
            let (c, r) = it.unlocked_in_transaction(move || {
                let mut c = Taken { b: pool, conn: Some(c) };
                faulted(boom);
                // After `f`: a transaction's `begin` reads whose statement ran here last.
                let r = f(c.conn());
                c.conn().ran_for(me);
                (c.keep(), r)
            });
            if let Some(tx) = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut().find(|tx| Arc::ptr_eq(&tx.backend, b)) {
                tx.conn = Some(c);
            }
            r
        }
        None => {
            let held = crate::httpd::held();
            // A statement on a pooled connection outside a transaction (the lanes not in use: a
            // request's, or the program's own at its start or in its jobs), on a database whose
            // code uses a session's state: after a reset when another's ran there last, as on a
            // lane (FEEDBACK75.md, Q-1060, the third review; branch feedback86-89). A script's
            // statements, one after another, pay none.
            let reset = pool.uses_session();
            let me = owner_now();
            it.unlocked(move || {
                // As above: in a SQLite transaction, one free now or none.
                let c = if held { pool.try_checkout()?.ok_or_else(held_none_free)? } else { pool.checkout()? };
                let mut c = Taken { b: pool, conn: Some(c) };
                faulted(boom);
                pool.set_back_for(c.conn(), reset, me)?;
                let r = f(c.conn());
                pool.give_back(c.keep());
                r
            })
        }
    }
}

/// A server database's connection a call holds, closed if the call panics (a bug of Quillo's,
/// which the server answers 500 and lives on). Dropped, PostgreSQL's place in its pool was never
/// given back: one lost for each such panic, and with all `pool_size` gone every checkout waited
/// 30 s and failed (FEEDBACK56.md, found in review; branch feedback56). MySQL's goes back to its
/// pool, which resets it, as it did.
struct Taken<'a> {
    b: &'a Backend,
    conn: Option<Pinned>,
}

impl Taken<'_> {
    fn conn(&mut self) -> &mut Pinned {
        self.conn.as_mut().expect("held")
    }

    /// The connection, kept: the call is over.
    fn keep(mut self) -> Pinned {
        self.conn.take().expect("held")
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            self.b.discard(c);
        }
    }
}

/// Runs each statement on a connection a panic took out of its transaction, whatever they give,
/// and closes it (FEEDBACK56.md, found in review; branch feedback56).
fn close_after(it: &mut Interp, mut c: Taken<'_>, sqls: Vec<String>) {
    let boom = fault();
    // A transaction's connection, whose rollback lets its locks go (FEEDBACK78.md, Q-1168).
    it.unlocked_in_transaction(move || {
        faulted(boom);
        for sql in &sqls {
            let _ = c.conn().batch(sql);
        }
    });
}

thread_local! {
    /// For tests (`panic_at_db_call`): the calls holding a server database's connection made on
    /// this thread, and the one of them that panics (0: none).
    static FAULT: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// For tests: the `n`th call holding a server database's connection made on this thread from now
/// on (counted from 1; 0 for none), a SQLite transaction's begin (just after it), or `db.atomic`'s
/// commit of its SQLite part, panics as a bug of Quillo's there would; gives how many were made
/// since the last time this was called. No query a program can make panics in the driver, and the
/// blocking client called inside an async runtime, which does, panics again as its connection is
/// dropped, which aborts (FEEDBACK56.md, found in review; branch feedback56).
#[doc(hidden)]
pub fn panic_at_db_call(n: usize) -> usize {
    FAULT.with(|f| f.replace((0, n)).0)
}

/// Counts a call `panic_at_db_call` counts: whether it is the one to panic.
fn fault() -> bool {
    FAULT
        .try_with(|f| {
            let (made, at) = f.get();
            f.set((made + 1, at));
            made + 1 == at
        })
        .unwrap_or(false)
}

fn faulted(boom: bool) {
    if boom {
        panic!("a panic in a database call, on purpose (db::panic_at_db_call)");
    }
}

/// Why a PostgreSQL query in a SQLite transaction found no connection.
fn held_none_free() -> String {
    "no PostgreSQL connection is free, and this request is inside a SQLite transaction, which holds up every other request, those that would give one back too: take the PostgreSQL work out of the SQLite transaction, or allow more with `?pool_size=N`".to_string()
}

/// In the server, outside a transaction, queries use the connections all
/// requests share (pipelined; see `pg::Lanes`). `None`: use `pooled_run`.
#[cfg(feature = "postgres")]
fn shared_lanes(it: &Interp, b: &Arc<Backend>) -> Option<Arc<crate::pg::Lanes>> {
    let Backend::Postgres(pool) = &**b else { return None };
    let pinned = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|t| Arc::ptr_eq(&t.backend, b));
    // Inside a SQLite transaction the lanes would pause the request, and others would run
    // inside it: the pool waits in place instead (FEEDBACK44.md, Q-579; branch feedback40-43).
    (!pinned && crate::httpd::in_task() && !crate::httpd::held() && it.sqlite_tx == 0).then(|| pool.lanes())
}

/// A statement's rows from a server database, whichever its driver: on the connections requests
/// share where the driver has them, else on one of its pool's, or the transaction's. `scan`: the
/// program's statement, as read (None: Quillo's own call).
fn server_query(it: &mut Interp, b: &Arc<Backend>, scan: Option<&crate::sql::Scan>, sql: String, params: Vec<Value>, limit: Option<usize>) -> Result<Vec<Value>, String> {
    #[cfg(feature = "postgres")]
    if let Some(lanes) = shared_lanes(it, b) {
        let reset = session_reset(it, b);
        if reset && scan.is_some_and(|s| s.outside_tx()) {
            // On a lane it would run inside its reset's transaction (`pg::after_reset`).
            return isolated_run(it, b, move |c| c.query(&sql, &params, limit));
        }
        // Boxed here, so the (large) future is not moved again.
        return awaited(crate::httpd::await_elsewhere(Box::pin(lanes.query(crate::httpd::request_number(), sql, params, limit, reset))));
    }
    let _ = scan;
    pooled_run(it, b, move |c| c.query(&sql, &params, limit))
}

/// `server_query`, for a statement's `{ changes, last_id }`.
fn server_exec(it: &mut Interp, b: &Arc<Backend>, scan: &crate::sql::Scan, sql: String, params: Vec<Value>) -> Result<Value, String> {
    #[cfg(feature = "postgres")]
    if let Some(lanes) = shared_lanes(it, b) {
        let reset = session_reset(it, b);
        if reset && scan.outside_tx() {
            return isolated_run(it, b, move |c| c.exec(&sql, &params));
        }
        return awaited(crate::httpd::await_elsewhere(Box::pin(lanes.exec(crate::httpd::request_number(), sql, params, reset))));
    }
    let _ = scan;
    pooled_run(it, b, move |c| c.exec(&sql, &params))
}

#[cfg(feature = "postgres")]
fn awaited<T>(r: Option<Result<Result<T, String>, String>>) -> Result<T, String> {
    match r {
        Some(Ok(v)) => v,
        Some(Err(e)) => Err(e),
        None => Err("not in a request".into()),
    }
}

fn to_sql(v: &Value) -> rusqlite::types::ToSqlOutput<'_> {
    use rusqlite::types::ToSqlOutput;
    match v {
        Value::Nil => ToSqlOutput::Borrowed(ValueRef::Null),
        Value::Bool(b) => ToSqlOutput::Owned(Sql::Integer(*b as i64)),
        Value::Int(n) => ToSqlOutput::Owned(Sql::Integer(*n)),
        // -0.0 as 0.0: SQLite keeps a whole real as an integer, and MariaDB reads 0, so -0.0
        // came back 0.0 there and -0 from PostgreSQL; every database is given 0.0
        // (FEEDBACK55.md, Q-735; branch feedback55).
        Value::Float(f) => ToSqlOutput::Owned(Sql::Real(*f + 0.0)),
        // SQLite has no decimals: the text, exactly (see `Col::Dec`).
        Value::Dec(d) => ToSqlOutput::Owned(Sql::Text(d.to_string())),
        Value::Str(s) | Value::Css(s) => ToSqlOutput::Borrowed(ValueRef::Text(s.as_bytes())),
        Value::Html(h) => ToSqlOutput::Borrowed(ValueRef::Text(h.as_bytes())),
        other => ToSqlOutput::Owned(Sql::Text(json_text(other))),
    }
}

/// What a SQLite column's declared type says about reading it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Col {
    Plain,
    /// `boolean` or `bool`.
    Bool,
    /// `decimal(12,2)`, `decimal_text`, `money`, `numeric(12,2)`: read as
    /// decimals. A bare `numeric` is SQLite's name for any number, and
    /// stays one. With the scale it declares, 0 for none.
    Dec(u8),
    /// `json` or `jsonb`: the value its text is, as PostgreSQL gives it (read by `rows`).
    Json,
}

/// `raw`: the forms SQLite keeps, of a database opened with `{ raw: true }`: no scale, and JSON as
/// its text (FEEDBACK43.md, Q-494; branch feedback43-drivers).
fn col_kind(decl: Option<&str>, raw: bool) -> Col {
    let t = decl.unwrap_or("").trim().to_ascii_lowercase();
    if t.starts_with("bool") {
        Col::Bool
    } else if ["decimal", "money", "dec(", "numeric("].iter().any(|p| t.starts_with(p)) || t == "dec" {
        Col::Dec(if raw { 0 } else { declared_scale(&t) })
    } else if !raw && (t == "json" || t == "jsonb") {
        Col::Json
    } else {
        Col::Plain
    }
}

/// The 2 of `decimal(10, 2)`: 0 where none is written, or none a decimal can have.
fn declared_scale(t: &str) -> u8 {
    let scale = t.split_once('(').and_then(|(_, r)| r.split_once(')')).and_then(|(r, _)| r.split_once(',')).map(|(_, s)| s.trim());
    scale.and_then(|s| s.parse().ok()).filter(|n| *n <= 28).unwrap_or(0)
}

/// A decimal with its column's scale, as the other databases give it: SQLite keeps 9.90 as the real
/// 9.9. One with more digits than declared, which the others round as they store it, stays as SQLite
/// kept it, and so does one with no room for the zeros.
#[inline]
fn at_scale(d: crate::decimal::Dec, scale: u8) -> Value {
    let more = u32::from(scale).saturating_sub(d.scale());
    if more == 0 {
        return Value::Dec(d);
    }
    let wide = 10i128.checked_pow(more).and_then(|p| d.mantissa().checked_mul(p)).and_then(|m| crate::decimal::Dec::new(m, u32::from(scale)));
    Value::Dec(wide.unwrap_or(d))
}

/// SQLite has no booleans: `true` is stored as 1. In a column declared
/// `boolean` (or `bool`) 0 and 1 come back as `false` and `true`, since 0
/// would be true in Quillo; elsewhere, such as `select x = 1`, they are ints.
///
/// Nor has it decimals. A column declared `decimal(12,2)` (or
/// `numeric(12,2)`, `money`) comes back as decimals, from what SQLite kept: text exactly, an
/// integer, or a real through its shortest text, with the scale it declares. Such a column has NUMERIC
/// affinity, so SQLite turns "0.10" into the real 0.1 (and more than 15
/// digits are rounded); one declared `decimal_text` has TEXT affinity and
/// keeps the digits as written.
#[inline(always)]
fn from_sql(v: ValueRef, kind: Col) -> Value {
    match v {
        ValueRef::Null => Value::Nil,
        ValueRef::Integer(n @ (0 | 1)) if kind == Col::Bool => Value::Bool(n == 1),
        ValueRef::Integer(n) => match kind {
            Col::Dec(scale) => at_scale(crate::decimal::Dec::from_i64(n), scale),
            _ => Value::Int(n),
        },
        // -0 as 0.0, as every database is given (FEEDBACK55.md, Q-735; branch feedback55).
        ValueRef::Real(f) => match kind {
            Col::Dec(scale) => crate::decimal::Dec::from_f64(f).map_or(Value::Float(f), |d| at_scale(d, scale)),
            _ => Value::Float(f + 0.0),
        },
        ValueRef::Text(t) if matches!(kind, Col::Dec(_)) => {
            let s = String::from_utf8_lossy(t);
            match (crate::decimal::Dec::parse(s.trim()), kind) {
                (Some(d), Col::Dec(scale)) => at_scale(d, scale),
                _ => Value::str(&*s),
            }
        }
        // Checked as UTF-8 first: what is valid needs no copy by the lossy way (2026-11-09).
        ValueRef::Text(t) => match std::str::from_utf8(t) {
            Ok(s) => Value::str(s),
            Err(_) => Value::str(String::from_utf8_lossy(t)),
        },
        ValueRef::Blob(b) => Value::str(String::from_utf8_lossy(b)),
    }
}

/// Binds `?` parameters from the arguments, or `:name` parameters from a
/// single map argument. As with Postgres and MySQL, every name needs a
/// value; keys the query does not use are left alone, so one map can serve
/// queries put together from optional parts. A map is the values by name only where the SQL
/// names them (`?1` is a number: FEEDBACK55.md, Q-748), and is no value where the SQL has no
/// placeholder (Q-747; branch feedback55); a key is a name with any of SQLite's signs
/// (`:id`, `@id`, `$id`, `#id`), or as written.
fn bind(stmt: &mut rusqlite::Statement, sql: &str, params: &[Value]) -> Result<(), String> {
    let want = stmt.parameter_count();
    if let [Value::Map(m)] = params {
        fn named(n: Option<&str>) -> Option<&str> {
            n.filter(|n| n.starts_with([':', '@', '$', '#']))
        }
        if want == 0 {
            return Ok(());
        }
        if (1..=want).any(|i| named(stmt.parameter_name(i)).is_some()) {
            for i in 1..=want {
                let name = stmt.parameter_name(i).map(str::to_string);
                let v = named(name.as_deref()).and_then(|n| m.get(&n[1..]).or_else(|| m.get(n)));
                match v {
                    Some(v) => stmt.raw_bind_parameter(i, to_sql(v)).map_err(|e| e.to_string())?,
                    // What the map has, and which `?` it cannot fill (FEEDBACK108.md, Q-1664;
                    // branch feedback107-109).
                    None => return Err(crate::sql::no_value(crate::sql::Dialect::Sqlite, sql, named(name.as_deref()), i, m)),
                }
            }
            return Ok(());
        }
    }
    if params.len() != want {
        return Err(crate::sql::count_said(crate::sql::Dialect::Sqlite, sql, want, params.len()));
    }
    for (i, v) in params.iter().enumerate() {
        stmt.raw_bind_parameter(i + 1, to_sql(v)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// What SQLite's statement could not be made for, said: SQL of more than one statement, for a
/// query or a `db.exec` given values, as PostgreSQL and MySQL refuse it too (rusqlite 0.41; it
/// had run the first and dropped the rest without a word, 2026-11-09).
fn prepare_error(e: rusqlite::Error) -> String {
    match e {
        rusqlite::Error::MultipleStatement => MORE_THAN_ONE.to_string(),
        e => said_with_hint(e),
    }
}

/// SQLite's words, and where a "no such column" names a word the SQL wrote in double quotes as a
/// value, that it is a column's name in SQL, as PostgreSQL reads it (FEEDBACK108.md, Q-1667;
/// branch feedback107-109). Double-quoted text stays on: off, views and triggers an older Quillo
/// made with it fail every statement that reads or fires them (the user's decision, 2026-12-04).
fn said_with_hint(e: rusqlite::Error) -> String {
    let said = e.to_string();
    if let rusqlite::Error::SqlInputError { msg, sql, offset, .. } = &e {
        if msg.starts_with("no such column") && *offset >= 0 {
            if let Some(name) = crate::sql::quoted_text_at(crate::sql::Dialect::Sqlite, sql, *offset as usize) {
                return format!("{} {}", said, crate::sql::double_quoted_hint(&name));
            }
        }
    }
    said
}

/// SQLite's words for a statement that failed as it ran, with what the program gave it, which
/// SQLite does not say: the value a unique column has already, the value no parent row has, the
/// value an integer primary key cannot take (FEEDBACK108.md, Q-1661; branch feedback107-109).
/// Only for one statement; only once it failed.
#[cold]
#[inline(never)]
fn sqlite_failed(c: &Connection, sql: &str, params: &[Value], e: rusqlite::Error) -> String {
    use rusqlite::ffi;
    let said = e.to_string();
    let code = match &e {
        rusqlite::Error::SqliteFailure(f, _) => f.extended_code,
        _ => return said,
    };
    if !matches!(code, ffi::SQLITE_CONSTRAINT_UNIQUE | ffi::SQLITE_CONSTRAINT_PRIMARYKEY | ffi::SQLITE_CONSTRAINT_FOREIGNKEY | ffi::SQLITE_MISMATCH) {
        return said;
    }
    let scan = crate::sql::scan(crate::sql::Dialect::Sqlite, sql);
    let Some(table) = scan.tables.writes.first().cloned().filter(|_| scan.stmts.len() == 1) else { return said };
    // Quillo's own reading of the schema and of one parent row: not the program's statements.
    let _own = OwnSql::enter();
    let quoted = |n: &str| format!("\"{}\"", n.replace('"', "\"\""));
    let columns = |t: &str| -> Vec<(String, String, i64)> {
        c.prepare(&format!("select name, type, pk from pragma_table_info('{}')", t.replace('\'', "''")))
            .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))).and_then(|rows| rows.collect()))
            .unwrap_or_default()
    };
    let cols = columns(&table);
    let names: Vec<String> = cols.iter().map(|(n, _, _)| n.clone()).collect();
    // The value the statement gives `col`, as the program wrote it or gave it.
    let value_of = |col: &str| -> Option<Value> {
        match crate::sql::given_to(crate::sql::Dialect::Sqlite, sql, col, &names)? {
            crate::sql::Given::Value(slot) => scan.given(slot, params).cloned(),
            crate::sql::Given::Written(t) if t.starts_with('\'') => Some(Value::str(t[1..t.len().saturating_sub(1).max(1)].replace("''", "'"))),
            crate::sql::Given::Written(t) => Some(t.parse::<i64>().map(Value::Int).or_else(|_| t.parse::<f64>().map(Value::Float)).unwrap_or_else(|_| Value::str(t))),
        }
    };
    match code {
        ffi::SQLITE_CONSTRAINT_UNIQUE | ffi::SQLITE_CONSTRAINT_PRIMARYKEY => {
            // "UNIQUE constraint failed: users.email" or "...: t.a, t.b".
            let Some((_, list)) = said.split_once(": ") else { return said };
            // Of the statement's own table only: a trigger's insert into another table can be
            // the one refused (found in review).
            let own = |tc: &str| tc.rsplit_once('.').is_some_and(|(t, _)| t.eq_ignore_ascii_case(&table));
            if !list.split(", ").all(own) {
                return said;
            }
            let vals: Option<Vec<String>> = list.split(", ").map(|tc| value_of(tc.rsplit_once('.').map_or(tc, |(_, c)| c)).map(|v| crate::interp::short(&v))).collect();
            match vals {
                Some(v) if v.len() == 1 => format!("{} (the value {} is there already)", said, v[0]),
                Some(v) if !v.is_empty() => format!("{} (the values {} and {} are there already)", said, v[..v.len() - 1].join(", "), v[v.len() - 1]),
                _ => said,
            }
        }
        ffi::SQLITE_CONSTRAINT_FOREIGNKEY => {
            // Each one-column key whose value the statement gives, and which no parent row has.
            let keys: Vec<(i64, i64, String, String, Option<String>)> = c
                .prepare(&format!("select id, seq, \"table\", \"from\", \"to\" from pragma_foreign_key_list('{}')", table.replace('\'', "''")))
                .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).and_then(|rows| rows.collect()))
                .unwrap_or_default();
            for (id, _, parent, from, to) in &keys {
                if keys.iter().filter(|k| k.0 == *id).count() != 1 {
                    continue;
                }
                let Some(v) = value_of(from).filter(|v| !matches!(v, Value::Nil)) else { continue };
                let to = match to {
                    Some(t) => t.clone(),
                    None => match columns(parent).into_iter().find(|(_, _, pk)| *pk == 1) {
                        Some((n, _, _)) => n,
                        None => continue,
                    },
                };
                let there = c
                    .prepare(&format!("select 1 from {} where {} = ? limit 1", quoted(parent), quoted(&to)))
                    .and_then(|mut s| s.exists([to_sql(&v)]));
                if let Ok(false) = there {
                    return format!("{}: {}.{} = {} is not {} {} in {}", said, table, from, crate::interp::short(&v), crate::ast::article(&to), to, parent);
                }
            }
            said
        }
        _ => {
            // A datatype mismatch: a value an integer primary key (the row's id) cannot take.
            let Some((pk, _, _)) = cols.iter().find(|(_, ty, pk)| *pk == 1 && ty.eq_ignore_ascii_case("integer")).filter(|_| cols.iter().filter(|c| c.2 > 0).count() == 1) else { return said };
            match value_of(pk) {
                Some(v) => format!("{}: {}.{} is an integer primary key, got {}", said, table, pk, crate::interp::short(&v)),
                None => said,
            }
        }
    }
}

/// See `prepare_error`.
pub(crate) const MORE_THAN_ONE: &str = "the SQL has more than one statement: a query, or db.exec given values, runs one (db.exec of the text alone, without values, runs them all)";

/// What a driver's reading of rows says where `--max-memory` stopped it: `query_as` makes it the
/// request's stop (FEEDBACK71.md, Q-977; branch security).
pub(crate) const ROWS_OVER: &str = "\u{1}over";

/// A cell's text, before it is made from what SQLite holds: compared with `--max-memory`, and a
/// blob's with what U+FFFD takes for each byte that is not UTF-8 (FEEDBACK71.md, Q-977, found in
/// review: `printf('%.*c', 5000000, 'x')` made a 5 MB text under a 1 MB limit; branch security).
// In line always, as `from_sql`: a second loop of rows had rustc make both a call
// (`shared_row`; FEEDBACK140.md, Q-1706; branch shared-keys).
#[inline(always)]
fn cell_room(v: &ValueRef) -> Result<(), String> {
    let n = match v {
        ValueRef::Text(t) => t.len(),
        ValueRef::Blob(b) if b.len() >= crate::httpd::LARGE / 3 => match std::str::from_utf8(b) {
            Ok(_) => b.len(),
            Err(_) => b.utf8_chunks().map(|c| c.valid().len() + if c.invalid().is_empty() { 0 } else { 3 }).sum(),
        },
        _ => return Ok(()),
    };
    crate::httpd::making(n).map_err(|_| ROWS_OVER.to_string())
}

/// A row of `rows` past its first few: its values alone, in the columns' order (FEEDBACK140.md,
/// Q-1706; branch shared-keys).
#[inline(never)]
fn shared_row(row: &rusqlite::Row, cols: &[(Key, Col)], keys: &crate::value::KeysRef) -> Result<Value, String> {
    let mut vals = Vec::with_capacity(cols.len());
    for (i, (_, kind)) in cols.iter().enumerate() {
        let cell = row.get_ref(i).map_err(|e| e.to_string())?;
        cell_room(&cell)?;
        let v = from_sql(cell, *kind);
        vals.push(if *kind == Col::Json { driver::json_text_cell(v)? } else { v });
    }
    Ok(Value::map(Map::row(keys.clone(), vals)))
}

pub(crate) fn rows(conn: &Connection, sql: &str, params: &[Value], limit: Option<usize>, raw: bool) -> Result<Vec<Value>, String> {
    // Compiled once and kept, as a statement made again and again is (a row read by its key per
    // request, an insert in a loop): faster than Python's sqlite3 there too (branch
    // feedback40-43). Kept for the code that runs it (`compiled_as`).
    let mut stmt = prepared(conn, sql)?;
    bind(&mut stmt, sql, params)?;
    let mut rows = stmt.raw_query();
    let mut out = Vec::new();
    // Its columns as of its first row: a statement kept from before the table changed is made
    // again by SQLite as it runs, and its columns before that are the old table's.
    // The keys made once, and each row's map made at its size (2026-11-09, the server benchmark).
    let mut cols: Option<Vec<(Key, Col)>> = None;
    // Past a page's few rows they share their keys (FEEDBACK140.md, Q-1706; branch shared-keys).
    let mut keys: Option<crate::value::KeysRef> = None;
    while let Some(row) = rows.next().map_err(|e| sqlite_failed(conn, sql, params, e))? {
        let cols = cols.get_or_insert_with(|| {
            let st: &rusqlite::Statement = row.as_ref();
            st.columns().map(|c| (Key::new(c.name()), col_kind(c.decl_type(), raw))).collect()
        });
        if out.len() >= crate::value::ROWS_APART {
            if out.len() == crate::value::ROWS_APART {
                keys = crate::value::RowKeys::of(cols.iter().map(|(k, _)| k.clone()).collect());
            }
            if let Some(keys) = &keys {
                let m = shared_row(row, cols, keys)?;
                crate::value::push_held(&mut out, m).map_err(|_| ROWS_OVER.to_string())?;
                if limit.is_some_and(|l| out.len() >= l) {
                    break;
                }
                continue;
            }
        }
        let mut m = Map::with_capacity_and_hasher(cols.len(), Default::default());
        for (i, (c, kind)) in cols.iter().enumerate() {
            let cell = row.get_ref(i).map_err(|e| e.to_string())?;
            cell_room(&cell)?;
            let v = from_sql(cell, *kind);
            m.insert(c.clone(), if *kind == Col::Json { driver::json_text_cell(v)? } else { v });
        }
        // The rows' list held as it grows: a recursive query of 300,000 rows made them all under a
        // 1 MB limit (Q-977, found in review).
        crate::value::push_held(&mut out, Value::map(m)).map_err(|_| ROWS_OVER.to_string())?;
        if limit.map_or(false, |l| out.len() >= l) {
            break;
        }
    }
    Ok(out)
}

/// Live updates: a statement's reads become the running loader's topics,
/// and its writes are announced (after the transaction, if any, commits).
/// A connection's tables are topics of their own (`db@<label>:orders`), so
/// that one `orders` changing does not refresh pages showing another.
pub(crate) fn announce(it: &mut Interp, scan: &crate::sql::Scan, on: Option<usize>) {
    announce_as(it, scan, on, true)
}

/// As `announce`, the writes left out when the statement changed nothing. The tables as the
/// statement's database reads them (src/sql.rs; FEEDBACK55.md; branch feedback55).
fn announce_as(it: &mut Interp, scan: &crate::sql::Scan, on: Option<usize>, wrote: bool) {
    let t = &scan.tables;
    let watch = it.reads.is_some() && !t.reads.is_empty();
    let emit = wrote && !t.writes.is_empty();
    if !watch && !emit {
        return;
    }
    let label = on.and_then(|i| it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(i).map(|(l, _)| l.split('#').next().unwrap_or(l).to_string()));
    if watch {
        let prefix = match &label {
            Some(label) => format!("db@{}:", label),
            None => "db:".to_string(),
        };
        for r in &t.reads {
            it.watch(format!("{}{}", prefix, r));
        }
    }
    if emit {
        it.publish_db_writes(label.as_deref(), &t.writes);
    }
}

/// Starts a transaction level; returns where its announcements begin.
fn tx_begin(it: &mut Interp) -> usize {
    it.tx_depth += 1;
    it.pending.len()
}

/// Ends a level: drops its announcements on rollback, and makes them
/// once the outermost transaction commits.
fn tx_end(it: &mut Interp, mark: usize, committed: bool) {
    if !committed {
        // A global keeps what the transaction gave it, so its announcement stays, made when the
        // outermost one ends: pages showed the old value for good (FEEDBACK55.md, Q-797; branch
        // feedback55).
        let mut kept = mark;
        for i in mark..it.pending.len() {
            if it.pending_raw[i].starts_with("var:") {
                it.pending.swap(kept, i);
                it.pending_raw.swap(kept, i);
                kept += 1;
            }
        }
        it.pending.truncate(kept);
        it.pending_raw.truncate(kept);
    }
    it.tx_depth -= 1;
    if it.tx_depth == 0 {
        let topics = std::mem::take(&mut it.pending);
        let seq = it.shared.publish(&topics);
        // A live loader's own write (FEEDBACK13.md, Q-090; branch feedback13-fixes).
        if it.reads.is_some() && seq > 0 {
            it.own_seqs.push(seq);
        }
        // What a service sends back with its answer: only what committed
        // (FEEDBACK4.md, Q-038; branch bank-fixes).
        let raw = std::mem::take(&mut it.pending_raw);
        it.note_published(raw);
    }
}

/// A transaction begun or ended by hand, one statement alone: a `begin` whose `commit` was
/// never reached left the shared connection in it, and every later request's writes with it
/// (FEEDBACK44.md, Q-580; branch feedback40-43). A script of several statements may hold one
/// of its own, and is checked for leaving it open where it runs. The statements are the
/// database's own (a function's body is one: FEEDBACK55.md, Q-746; branch feedback55).
fn no_tx_control(scan: &crate::sql::Scan, f: &str, line: u32) -> Result<(), Ctrl> {
    // A query has no use for one anywhere.
    if scan.tx_control(f != "db.exec") {
        return fail(line, format!(
            "`{}(\"{}\")`: write `db.transaction(() => ...)`, which commits, rolls back when something fails, and keeps other requests out of it",
            f,
            scan.sql.trim()
        ));
    }
    Ok(())
}

fn sql_arg(args: &[Value], name: &str, line: u32) -> Result<String, Ctrl> {
    match args.first() {
        Some(Value::Str(s) | Value::Css(s)) => Ok(s.to_string()),
        other => fail(line, format!("`{}` expects SQL text as its first argument, got {}", name, other.map_or("nothing", |v| v.type_name()))),
    }
}

fn sql_arg_arc(args: &[Value], name: &str, line: u32) -> Result<ThinStr, Ctrl> {
    match args.first() {
        Some(Value::Str(s) | Value::Css(s)) => Ok(s.clone()),
        other => fail(line, format!("`{}` expects SQL text as its first argument, got {}", name, other.map_or("nothing", |v| v.type_name()))),
    }
}

/// `db.open(target)`: a SQLite file next to the program, ":memory:", or a
/// postgres:// URL.
/// The program's database per tenant, or an error naming `f`.
fn per_tenant(it: &Interp, on: Option<usize>, f: &str, line: u32) -> Result<Arc<TenantDbs>, Ctrl> {
    // Its tenants are the connection's, judged for the code as a statement on it is (`conn_ok`).
    if let Err(e) = program_conn(it, on) {
        return fail(line, format!("`{}`: {}", f, e));
    }
    match slot_on(it, on) {
        Some(DbSlot::PerTenant(t)) => Ok(t),
        _ => fail(line, format!("`{}` needs a database per tenant: db.open(\"data/{{tenant}}.db\")", f)),
    }
}

/// `db.tenant_exists(name)`: whether the tenant has a database (made by
/// `with_tenant`), without making one.
fn tenant_exists(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let on = take_on(it);
    let dbs = per_tenant(it, on, "db.tenant_exists", line)?;
    let name = match args.first() {
        Some(Value::Str(s) | Value::Css(s)) => s.clone(),
        other => return fail(line, format!("`db.tenant_exists` expects a name, got {}", other.map_or("nothing", |v| v.type_name()))),
    };
    if !crate::site::tenant_name_ok(&name) {
        return Ok(Value::Bool(false));
    }
    if dbs.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&*name) {
        return Ok(Value::Bool(true));
    }
    let target = match tenant_target_or_none(it, &dbs, &name) {
        Ok(Some(t)) => t,
        Ok(None) => return Ok(Value::Bool(false)),
        Err(e) => return Ok(db_err(e)),
    };
    if let Some(d) = driver::server_of(&target) {
        return Ok(Value::Bool(it.unlocked(move || driver::open(d, &target, false, false).is_ok())));
    }
    let full = if Path::new(&target).is_absolute() { Path::new(&target).to_path_buf() } else { it.base_dir.join(&target) };
    Ok(Value::Bool(full.is_file()))
}

/// `db.tenants()`: the names of the tenants that have a database, sorted
/// (for a job that does something for each). SQLite files, and PostgreSQL
/// schemas (`?schema=t_{tenant}`).
fn tenants(it: &mut Interp, _: Vec<Value>, line: u32) -> R {
    let on = take_on(it);
    let dbs = per_tenant(it, on, "db.tenants", line)?;
    let Some(template) = dbs.template().map(str::to_string) else {
        return fail(line, "`db.tenants` lists the databases a template names (data/{tenant}.db); where a function says where they are, keep the list of tenants yourself");
    };
    let (before, after) = template.split_once("{tenant}").map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    if let Some(d) = driver::server_of(&template) {
        if d == Dialect::Postgres && !before.contains("schema=") {
            return fail(line, "`db.tenants` lists PostgreSQL schemas (?schema=t_{tenant}), not databases");
        }
        match it.unlocked(move || driver::tenants(d, &template)) {
            Ok(all) => names = all,
            Err(e) => return Ok(db_err(e)),
        }
    } else {
        let full = it.base_dir.join(&before);
        let (dir, prefix) = if before.ends_with('/') || before.is_empty() {
            (full.clone(), String::new())
        } else {
            (full.parent().map(Path::to_path_buf).unwrap_or_default(), full.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default())
        };
        let Ok(entries) = std::fs::read_dir(&dir) else { return Ok(Value::list(Vec::new())) };
        for e in entries.flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let Some(rest) = file.strip_prefix(&prefix) else { continue };
            if after.contains('/') {
                // A folder per tenant (`data/{tenant}/app.db`): its database inside.
                if dir.join(format!("{}{}", file, after)).is_file() {
                    names.push(rest.to_string());
                }
            } else if let Some(name) = rest.strip_suffix(&after) {
                if e.path().is_file() {
                    names.push(name.to_string());
                }
            }
        }
    }
    names.retain(|n| crate::site::tenant_name_ok(n));
    names.sort();
    Ok(Value::list(names.into_iter().map(Value::str).collect()))
}

/// A database slot for `db.open`'s or `db.connect`'s target: one per
/// tenant (a `{tenant}` template, or a function), or one opened now.
/// `open_backend`, held first to what the code `held` (`confirm::held_id`) was confirmed for.
fn open_held(it: &mut Interp, target: &str, held: u32, key: Option<&str>) -> Result<Arc<Backend>, String> {
    // In `quillo test` too, though the file opened there is `:memory:`: a test can do only what
    // the program could under `quillo run` (FEEDBACK107.md, Q-1577; branch feedback107-109).
    crate::confirm::db_ok(held, &it.base_dir, target)?;
    open_backend_as(it, target, true, false, key)
}

/// `{ passphrase }` of `f`'s options, checked: text, not empty. Only a build with SQLCipher takes
/// one; any other stops the program, which asked for its file encrypted, before it is opened
/// otherwise (FEEDBACK137.md, Q-2255; branch feedback137). Never said in an error.
#[cold]
fn passphrase_of(v: &Value, f: &str, line: u32) -> Result<Arc<str>, Ctrl> {
    const MAX_PASSPHRASE: usize = 1 << 20;
    if !cfg!(feature = "sqlcipher") {
        return fail(line, format!("`{}`'s `passphrase` needs a Quillo built with SQLCipher (`cargo build --release --features sqlcipher`): this one cannot encrypt a database, and would open it unencrypted", f));
    }
    match v {
        Value::Str(p) | Value::Css(p) if !p.is_empty() && p.len() <= MAX_PASSPHRASE => Ok(Arc::from(&**p)),
        Value::Str(p) | Value::Css(p) if !p.is_empty() => fail(line, format!("`{}`'s `passphrase` is longer than 1 MiB ({} bytes)", f, p.len())),
        Value::Str(_) | Value::Css(_) => fail(line, format!("`{}`'s `passphrase` is empty: the database is not opened unencrypted", f)),
        Value::Nil => fail(line, format!("`{}`'s `passphrase` is null (`env(...)` is null where the variable is not set): the database is not opened unencrypted", f)),
        other => fail(line, format!("`{}`'s `passphrase` is text, got {}", f, other.type_name())),
    }
}

fn slot_for(it: &mut Interp, args: &[Value], f: &str, line: u32) -> Result<Result<DbSlot, String>, Ctrl> {
    // `db.open`, `db.connect`: each database the program's code opens, its replicas and its
    // tenants', held to what the file that opens it was confirmed for (FEEDBACK83.md, Q-1300,
    // found in review 2; branch feedback82-85).
    let held = crate::confirm::held_id(it.cur_file.as_deref());
    // `{ replicas: [...] }`: read replicas of a database (one, not one per tenant).
    // What a `database` declaration says with no options is its name alone (`declared_name`).
    let mut raw = false;
    let mut key: Option<Arc<str>> = None;
    if let Some(opts) = args.get(1).filter(|o| !matches!(o, Value::Map(m) if m.len() == 1 && m.contains_key(AS_KEY))) {
        let Value::Map(o) = opts else {
            return fail(line, format!("`{}`'s options are a map, like {{ replicas: [url, ...] }}", f));
        };
        if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "replicas" | "raw" | "passphrase" | AS_KEY)) {
            return fail(line, format!("`{}` has no option `{}` (replicas, raw, passphrase)", f, k.as_str()));
        }
        if let Some(p) = o.get("passphrase") {
            key = Some(passphrase_of(p, f, line)?);
        }
        raw = match o.get("raw") {
            None | Some(Value::Nil) => false,
            Some(Value::Bool(b)) => *b,
            Some(other) => return fail(line, format!("`raw` is true or false, got {}", other.type_name())),
        };
    }
    let as_it_is = |b: Arc<Backend>| {
        if raw {
            b.keep_raw();
        }
        b
    };
    if let Some(Value::Map(o)) = args.get(1).filter(|o| matches!(o, Value::Map(m) if m.contains_key("replicas"))) {
        let urls: Vec<String> = match o.get("replicas") {
            Some(Value::List(l)) if l.iter().all(|u| matches!(u, Value::Str(_) | Value::Css(_))) => l.iter().map(|u| u.display()).collect(),
            Some(Value::Nil) | None => Vec::new(),
            Some(other) => return fail(line, format!("`replicas` is a list of database URLs, got {}", other.type_name())),
        };
        let primary = match args.first() {
            Some(Value::Str(t) | Value::Css(t)) if !t.contains("{tenant}") => t.to_string(),
            _ => return fail(line, format!("`{}`: replicas are of one database, given by its URL", f)),
        };
        if !urls.is_empty() && !is_server_url(&primary) {
            return fail(line, format!("`{}`: replicas are of a PostgreSQL or MySQL database, not SQLite", f));
        }
        let b = match open_held(it, &primary, held, key.as_deref()) {
            Ok(b) => as_it_is(b),
            Err(e) => return Ok(Err(e)),
        };
        let mut list = Vec::new();
        for u in &urls {
            match open_held(it, u, held, None) {
                Ok(r) => list.push(as_it_is(r)),
                // Named without its user and password, as `db.connect`'s errors are: the URL
                // went to the log whole (FEEDBACK51.md, Q-659; branch feedback51-fixes).
                Err(e) => return Ok(Err(format!("replica {}: {}", target_label(&it.base_dir, u), e))),
            }
        }
        if !list.is_empty() {
            let n = list.len();
            let reps = Arc::new(Replicas { list, next: Default::default(), down: Mutex::new(vec![None; n]) });
            replica_sets().lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((Arc::downgrade(&b), reps));
        }
        return Ok(Ok(DbSlot::One(b)));
    }
    match args.first() {
        Some(Value::Str(t) | Value::Css(t)) if it.test_mode && t.contains("{tenant}") => {
            if is_server_url(t) {
                return Ok(Err("tests cannot connect to a live database by default (postgres/mysql disabled in `quillo test`)".into()));
            }
            Ok(open_held(it, ":memory:", held, key.as_deref()).map(as_it_is).map(DbSlot::One))
        }
        Some(Value::Str(t) | Value::Css(t)) if t.contains("{tenant}") => {
            tenant_template(&it.base_dir, t);
            Ok(Ok(DbSlot::PerTenant(Arc::new(TenantDbs { held, raw, key, ..TenantDbs::new(Target::Text(t.to_string())) }))))
        }
        Some(Value::Str(t) | Value::Css(t)) => Ok(open_held(it, t, held, key.as_deref()).map(as_it_is).map(DbSlot::One)),
        // Where each tenant's database is, opened when its tenant first uses it.
        Some(fv @ (Value::Func(_) | Value::Builtin(..))) => Ok(Ok(DbSlot::PerTenant(Arc::new(TenantDbs { held, raw, key, ..TenantDbs::new(Target::Fn(fv.clone())) })))),
        other => fail(
            line,
            format!("`{}` expects a path, a URL, or a function giving one for each tenant, got {}", f, other.map_or("nothing", |v| v.type_name())),
        ),
    }
}

/// The SQLite file the program opened last, for `quillo run` to say which
/// it is: `db.open("app.db")` is next to the program, wherever Quillo runs.
pub static OPENED: Mutex<Option<String>> = Mutex::new(None);

fn note_opened(it: &Interp, t: &str) {
    if !it.test_mode && !is_server_url(t) && t != ":memory:" && !t.contains("{tenant}") {
        let full = if Path::new(t).is_absolute() { Path::new(t).to_path_buf() } else { it.base_dir.join(t) };
        let full = std::fs::canonicalize(&full).unwrap_or(full);
        *OPENED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(full.display().to_string());
    }
}

fn open(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    // Every file's database: a taken file's `db.open`, only where it was confirmed, refused as a
    // database it may not open is, with an error value (`site_refused`).
    let slot = match site_refused(it, &args, "db.open") {
        Some(e) => Ok(Err(e)),
        None => slot_for(it, &args, "db.open", line),
    };
    match slot? {
        Ok(slot) => {
            // `database main = ...` is still `db`, at its new database; one that was `db` for being
            // the only one is itself again (FEEDBACK43.md, Q-496; branch feedback43-drivers).
            if it.declared.named_main() {
                let mut conns = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some((_, s)) = it.declared.main().and_then(|i| conns.get_mut(i)) {
                    *s = slot.clone();
                }
            } else {
                it.declared.set_main(None);
            }
            // The rest of a transaction this is called in runs on the new one, as it always has.
            it.tx_on.retain(|t| t.on.is_some());
            let before = set_db(it, Some(slot));
            // Another database: pages showing the old one's rows ask again, and what was shared
            // from it is not given out (FEEDBACK43.md, Q-490; branch feedback40-43).
            if before.is_some() {
                // Every tenant's: the slot is the program's, whichever tenant's request opened it.
                // At once: a transaction rolled back does not undo the switch.
                it.shared.publish(&switched_topics(&it.base, "main", true));
            }
            if let Some(Value::Str(t) | Value::Css(t)) = args.first() {
                note_opened(it, t);
            }
            Ok(Value::Nil)
        }
        // As the program starts, one whose error nothing takes stops it: see `Interp::eval_unused`
        // (FEEDBACK49.md, Q-602).
        Err(e) => {
            let v = db_err(e);
            if crate::value::loading() {
                if let Value::Err(inner, ..) = &v {
                    OPEN_FAILED.with(|f| *f.borrow_mut() = Arc::downgrade(inner));
                }
            }
            Ok(v)
        }
    }
}

thread_local! {
    /// The error value of the last `db.open` that failed as the program loaded (Q-602), held
    /// weakly: its address is not given to another value while this is held, where an error
    /// made later in the same place was taken for it (found in review).
    static OPEN_FAILED: std::cell::RefCell<std::sync::Weak<crate::value::Inner>> = std::cell::RefCell::new(std::sync::Weak::new());
}

/// Whether `inner` is the error a `db.open` gave as the program loaded.
pub fn open_failed(inner: &Arc<crate::value::Inner>) -> bool {
    OPEN_FAILED.with(|f| f.borrow().upgrade().is_some_and(|e| Arc::ptr_eq(&e, inner)))
}

/// Makes `slot` the program's database, for every fork of it; the one it was before.
fn set_db(it: &mut Interp, slot: Option<DbSlot>) -> Option<DbSlot> {
    let before = std::mem::replace(&mut *it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner), slot);
    it.db_gen.fetch_add(1, std::sync::atomic::Ordering::Release);
    it.db_fast = (0, None);
    before
}

/// The option of `db.connect` that the parser writes for `database analytics = ...`: its name.
pub(crate) const AS_KEY: &str = "$as";

/// The name of the database `e` declares, where the parser wrote it for `database name = ...`.
pub(crate) fn declared_by(e: &crate::ast::Expr) -> Option<&str> {
    use crate::ast::{Expr, Lit};
    let Expr::Call(f, args, _) = e else { return None };
    let (Expr::Field(o, m, _), [_, Expr::Map(opts)]) = (&**f, args.as_slice()) else { return None };
    match opts.first() {
        Some((k, Expr::Lit(Lit::Str(n)))) if k == AS_KEY && m == "connect" && matches!(&**o, Expr::Ident(d, _) if d == "db") => Some(n),
        _ => None,
    }
}

/// The name `db.connect`'s options give the database, where a `database` declaration made the call.
fn declared_name(args: &[Value]) -> Option<Arc<str>> {
    match args.get(1) {
        Some(Value::Map(o)) => match o.get(AS_KEY) {
            Some(Value::Str(n) | Value::Css(n)) => Some(n.to_string().into()),
            _ => None,
        },
        _ => None,
    }
}

/// Why `db` is no database here: the program declares some, none is `main`, and nothing else says
/// which is meant. It was an empty one in memory, which took the writes and lost them.
#[cold]
fn none_is_db(it: &Interp) -> Option<String> {
    let names: Vec<String> = it.declared.list().iter().map(|d| format!("`{}`", d.name)).collect();
    if names.is_empty() || quillo_db_given() {
        return None;
    }
    let said = match names.as_slice() {
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {}", first.join(", "), last),
        [] => String::new(),
    };
    Some(format!("`db` is none of the databases this program declares ({}): name the one that is `main`, `database main = ...`, or call the one you mean", said))
}

/// Whether `$QUILLO_DB` says which database `db` is.
fn quillo_db_given() -> bool {
    std::env::var("QUILLO_DB").is_ok_and(|v| !v.is_empty())
}

/// `database name = target`, which the parser writes `let name = db.connect(target, { "$as": "name" })`:
/// a connection with that name for its topics. The one named `main` is `db` too, and so is the only
/// one, where nothing else says what `db` is (`db.open`, `$QUILLO_DB`) (FEEDBACK43.md, Q-496; branch feedback43-drivers).
/// One that cannot be opened stops the program as it starts, as `db.open`'s does (Q-602): nothing
/// can take its error.
fn declare(it: &mut Interp, args: Vec<Value>, name: Arc<str>, line: u32) -> R {
    let f = format!("database {}", name);
    if !crate::value::loading() {
        return fail(line, format!("`{}` is written at the top level of a file", f));
    }
    if &*name == "db" {
        return fail(line, "`db` is always the program's database: declare it as `database main = ...`");
    }
    if let Some(place) = it.declared.list().iter().find(|d| d.name == name).map(|d| d.place.clone()) {
        return fail(line, format!("`{}` is declared twice: {} has it too (a name is one database in the whole program: take it from that file with `import`)", f, place));
    }
    if it.declared.list().len() >= crate::ast::MOST_DATABASES {
        return fail(line, format!("`{}`: a program declares {} databases at most (more are opened with `db.connect`)", f, crate::ast::MOST_DATABASES));
    }
    let is_main = &*name == "main";
    // The program's `db` is every file's: a taken file says which only where it was confirmed to
    // (`site_refused`), and is never `db` for being the only one.
    if is_main {
        if let Some(e) = site_refused(it, &args, "database main") {
            return fail(line, e);
        }
    }
    let alone = it.declared.list().is_empty() && it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_none() && !quillo_db_given() && crate::builtins::site_wide(it, || "db.open".to_string());
    // The one before was `db` for being the only one, and something ran on it: that work was meant
    // for another database, or will be once this one is there.
    if let Some(was) = it.declared.main().filter(|_| !it.declared.named_main()) {
        let was = it.declared.list().iter().find(|d| d.at == was).map(|d| d.name.clone()).unwrap_or_default();
        if it.declared.used.load(std::sync::atomic::Ordering::Acquire) {
            return fail(line, format!("`{}` comes after `db` was used, when `{}` was the only database declared and so was `db`: declare every database before the first use of `db`", f, was));
        }
        it.declared.set_main(None);
        set_db(it, None);
    }
    if matches!(args.first(), None | Some(Value::Nil)) {
        return fail(line, format!("`{}` is given null, not a path or a URL: is the environment variable it reads set?", f));
    }
    let slot = match slot_for(it, &args, &f, line)? {
        Ok(s) => s,
        Err(e) => return fail(line, format!("{}: {}: it cannot be opened, so the program does not start", f, e.trim_start_matches("db: "))),
    };
    let target = match args.first() {
        Some(Value::Str(t) | Value::Css(t)) => Some(t.to_string()),
        _ => None,
    };
    let at = {
        let mut conns = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        conns.push((name.to_string(), slot.clone()));
        conns.len() - 1
    };
    opened_as(it, at, target.as_deref(), None);
    let place = match it.cur_file.as_deref() {
        Some(p) => format!("{}:{}", p, line),
        None => format!("line {}", line),
    };
    let key = target.as_deref().map(|t| target_key(&it.base_dir, t));
    if it.declared.list().is_empty() {
        note_program(it);
    }
    it.declared.list().push(DeclaredDb { name, migrations: None, at, key, place });
    if is_main || alone {
        it.declared.set_main(Some(at));
        set_db(it, Some(slot));
        if let Some(t) = &target {
            note_opened(it, t);
        }
    }
    Ok(connection(at))
}

/// `db.connect(target)`: another database, as a map of the same functions
/// as `db` (`analytics.query(...)`). The same target again (from a route,
/// say) is the same connection, not a new pool.
fn db_connect(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    if let Some(name) = declared_name(&args) {
        return declare(it, args, name, line);
    }
    let label = match args.first() {
        // A label for its live updates' topics, the same on every server (and no secret in it).
        Some(Value::Str(t) | Value::Css(t)) => target_key(&it.base_dir, t),
        _ => format!("fn{}", it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len()),
    };
    if matches!(args.first(), Some(Value::Str(_) | Value::Css(_))) {
        // The target of a declared database is that database, with its topics: pages that read it
        // by its name hear what is written by this (FEEDBACK43.md, Q-496; branch feedback43-drivers).
        let declared = it.declared.list().iter().find(|d| d.key.as_ref() == Some(&label)).map(|d| d.at);
        let found = declared.or_else(|| it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().position(|(l, _)| *l == label));
        if let Some(i) = found {
            // Judged for this file, as each statement on it is (`conn_ok`).
            statements_of(it);
            if let Err(e) = conn_ok(it, Some(i)) {
                return Ok(db_err(e));
            }
            // One connection gives one form (Q-494): the other asked of it was left out in silence.
            let is_raw = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(i).is_some_and(|(_, s)| s.is_raw());
            if let Some(Value::Map(o)) = args.get(1) {
                if matches!(o.get("raw"), Some(Value::Bool(b)) if *b != is_raw) {
                    return fail(line, format!("`db.connect`: this database is open already, {} `raw: true`: every use of it gives the same forms", if is_raw { "with" } else { "without" }));
                }
            }
            return Ok(connection(i));
        }
    }
    let slot = match slot_for(it, &args, "db.connect", line)? {
        Ok(s) => s,
        Err(e) => return Ok(db_err(e)),
    };
    let at = {
        let mut conns = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        conns.push((label, slot));
        conns.len() - 1
    };
    let target = match args.first() {
        Some(Value::Str(t) | Value::Css(t)) => Some(t.to_string()),
        _ => None,
    };
    opened_as(it, at, target.as_deref(), None);
    Ok(connection(at))
}

/// What tells a target's connection from another's: the label of its topics, and for a server's, what
/// follows `#`, the URL whole.
fn target_key(base: &Path, t: &str) -> String {
    let hash = |x: &str| crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(x.as_bytes()))[..12].to_string();
    let topics = hash(&target_label(base, t));
    // A server's connection is the same one only for the same URL: another user or other
    // options is another pool, though its tables are the same topics. What follows `#`
    // is not part of the topics (see `announce_as`).
    if is_server_url(t) { format!("{}#{}", topics, hash(t)) } else { topics }
}

/// The connections of a program (`Interp::db_conns`), held weakly: the list's place is never another
/// program's while one of these is kept.
type ConnList = std::sync::Weak<Mutex<Vec<(String, DbSlot)>>>;

/// A connection the program's code opened, where a run is held (`conn_ok`): which program's list it
/// is in and its place there, what it was opened to (None: a function's per tenant, or shards), the
/// folder it was judged from, the block of quillo.confirmed of the file that opened it (`u32::MAX`:
/// none did, the system database's), and the blocks since judged to have it.
struct ConnOf {
    conns: ConnList,
    at: usize,
    target: Option<String>,
    base: Arc<Path>,
    by: u32,
    ok: Vec<u32>,
}

/// Every connection opened where a run is held (`opened_as`).
static CONNS_OF: Mutex<Vec<ConnOf>> = Mutex::new(Vec::new());

/// Notes the connection at `at` of `it`'s program, opened to `target` by `it`'s code (`by` None) or
/// by none (`Some(u32::MAX)`, the system database), where a run is held.
fn opened_as(it: &Interp, at: usize, target: Option<&str>, by: Option<u32>) {
    if !crate::confirm::held() {
        return;
    }
    let by = by.unwrap_or_else(|| crate::confirm::held_id(it.cur_file.as_deref()));
    let c = ConnOf { conns: Arc::downgrade(&it.db_conns), at, target: target.map(str::to_string), base: it.base_dir.clone(), by, ok: Vec::new() };
    CONNS_OF.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(c);
}

/// The database at `at` of `conns` is another, at `target` (`db.switch`): the file that opened it has it
/// still, as it is its by its name, and so has the one that switched it, confirmed to for every file;
/// another file is judged by the new target.
fn moved_to(conns: &Arc<Mutex<Vec<(String, DbSlot)>>>, at: usize, target: Option<&str>, by: u32) {
    if !crate::confirm::held() {
        return;
    }
    let mine = Arc::downgrade(conns);
    let mut all = CONNS_OF.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(c) = all.iter_mut().find(|c| c.at == at && c.conns.ptr_eq(&mine)) {
        c.target = target.map(str::to_string);
        c.ok = vec![by];
    }
    CONN_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// The connection that was at `at` of `it`'s program is gone, and another is in its place
/// (`db.system` again): no file was judged to have the new one.
fn closed_at(it: &Interp, at: usize) {
    if !crate::confirm::held() {
        return;
    }
    let mine = Arc::downgrade(&it.db_conns);
    let mut all = CONNS_OF.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    all.retain(|c| !(c.conns.ptr_eq(&mine) && c.at == at));
    // Every thread's last verdict (`CONN_OK`) is of a number that may now be another connection's:
    // kept, a verdict for connection N passed for the one that moved to N (FEEDBACK83.md, Q-1300,
    // found by review 6 of aebe60e; branch feedback82-85).
    CONN_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// How many times connection numbers have moved (`closed_at`): a thread's last verdict
/// (`CONN_OK`) holds only while this is as it was.
static CONN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

thread_local! {
    /// The last connection this thread's code was judged to have (`conn_ok`): its program's list,
    /// its place, and the code's number (`STATEMENTS_KEY`, one for each block and folder).
    static CONN_OK: std::cell::Cell<(usize, usize, u32, u64)> = const { std::cell::Cell::new((0, usize::MAX, 0, u64::MAX)) };
}

/// Why the code of `it` may not run a statement on its program's connection `on`, if it may not:
/// a connection is judged for the file whose code runs the statement, as one it opened would be
/// (`confirm::db_ok`), whoever opened it and however the code came to name it. The same target was
/// the same connection, given to any file: a kit confirmed for nothing had the main file's
/// `db.connect("data/secret.db")` by naming it, and read its tables, where a connection of its own
/// to it was refused; and a map it wrote, `{ "$db": 0, query: db.query }`, was a connection to it
/// (FEEDBACK83.md, Q-1300, found by the coverage tests of 0038a97 and by the review of S3's fixes;
/// branch feedback82-85). One opened to a database a function works out for each tenant is the file
/// that opened it's alone. The program's database (`on` None) is every file's, by design. After
/// `backend_on`, which notes the code (`statements_of`); one look at the hold where none is.
#[inline]
fn conn_ok(it: &Interp, on: Option<usize>) -> Result<(), String> {
    match on {
        Some(at) if crate::confirm::held() => {
            // The same connection for the same code as the last statement's: judged already.
            if CONN_OK.get() == (Arc::as_ptr(&it.db_conns) as usize, at, STATEMENTS_KEY.get(), CONN_GEN.load(std::sync::atomic::Ordering::Acquire)) {
                return Ok(());
            }
            conn_judged(it, at)
        }
        _ => Ok(()),
    }
}

#[inline(never)]
fn conn_judged(it: &Interp, at: usize) -> Result<(), String> {
    let list = Arc::as_ptr(&it.db_conns) as usize;
    let code = STATEMENTS_KEY.get();
    // Read before the verdict: a move after it makes the verdict kept here an old one.
    let generation = CONN_GEN.load(std::sync::atomic::Ordering::Acquire);
    let held = crate::confirm::held_id(it.cur_file.as_deref());
    let mine = Arc::downgrade(&it.db_conns);
    let (target, base) = {
        let all = CONNS_OF.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(c) = all.iter().find(|c| c.at == at && c.conns.ptr_eq(&mine)) else {
            return Err("this connection is not one of this program's".into());
        };
        if c.by == held || c.ok.contains(&held) {
            CONN_OK.set((list, at, code, generation));
            return Ok(());
        }
        (c.target.clone(), c.base.clone())
    };
    let Some(target) = target else {
        return Err(format!("this connection's databases are worked out by a function of the file that opened it, and it is not {}'s (quillo confirm)", crate::confirm::held_name(it.cur_file.as_deref())));
    };
    crate::confirm::db_ok(held, &base, &target)?;
    let mut all = CONNS_OF.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(c) = all.iter_mut().find(|c| c.at == at && c.conns.ptr_eq(&mine)) {
        c.ok.push(held);
    }
    CONN_OK.set((list, at, code, generation));
    Ok(())
}

/// What names a database, whatever the spelling of its target: a SQLite file by its real path
/// (from the program's folder when inside it, so servers deployed to other folders agree), a
/// server by its scheme, host, port and database, without the credentials or options, which
/// change during a rotation (FEEDBACK43.md, Q-491; branch feedback40-43).
pub fn target_label(base: &Path, t: &str) -> String {
    if is_server_url(t) {
        let (scheme, rest) = t.split_once("://").unwrap_or(("", t));
        let scheme = if scheme == "postgresql" { "postgres" } else { scheme };
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h).to_ascii_lowercase();
        return format!("{}://{}/{}", scheme, host, path);
    }
    if t == ":memory:" || t.contains("{tenant}") {
        return t.to_string();
    }
    let full = if Path::new(t).is_absolute() { Path::new(t).to_path_buf() } else { base.join(t) };
    // A file not made yet: the real path of the nearest folder above it that is there, and the
    // rest as written. Its folder's alone gave an absolute label where /tmp is a link (macOS)
    // and a relative one where it is not (found by CI on Linux).
    let real = full
        .ancestors()
        .find_map(|at| {
            let r = std::fs::canonicalize(at).ok()?;
            let rest = full.strip_prefix(at).ok()?;
            Some(if rest.as_os_str().is_empty() { r } else { r.join(rest) })
        })
        .unwrap_or_else(|| full.clone());
    let base = std::fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    match real.strip_prefix(&base) {
        Ok(inside) => inside.display().to_string(),
        Err(_) => real.display().to_string(),
    }
}

/// A connection as programs see it: `db`'s functions, and its number. Each function is bound to
/// the connection (`bound_members`), so that taken out as a value it runs there.
fn connection(i: usize) -> Value {
    let mut m = Map::new();
    m.insert(CONN_KEY.into(), Value::Int(i as i64));
    for b in bound_members(i, &CONN_MEMBERS) {
        m.insert(b.def.0.trim_start_matches("db.").into(), Value::Builtin(&b.def));
    }
    Value::map(m)
}

// ---- a connection's functions, each bound to its connection ------------------------------------
//
// `c2.exec(...)` runs on `c2`: the call reads the connection's number from the map it is called on
// (`conn_of_method`, `Interp::db_on`). `let ex = c2.exec`, then `ex(...)`, ran on the program's own
// database, the call having no map to read it from: a statement meant for one connection (or
// tenant) wrote to, or read from, another (FEEDBACK109.md, Q-1710; branch feedback107-109). Each
// function a connection's map holds is now its own `BuiltinDef`, one of a `BoundDef` that says
// the connection and the function it stands for, made once for each connection's number and
// kept, with no limit on how many (the program's list of connections keeps each number too). Its
// name is the function's, in a text of its own (`BOUND_NAMES`), so that `==`, `str` and JSON's
// refusal are as they were, no `Value` grows, and a call finds it by that name's address alone:
// the table of what each builtin takes (`builtins::args_refused`) sends it to the call's way out
// for refusals, `Interp::call_bound`, which runs it on its connection, wherever it is called from
// and however it got there (handed on, kept in a list or a map, the variable given another
// connection since). Called on its connection, `c2.exec(...)`, it is the function itself
// (`direct_member`), as before. Its connection wins over a map's `$db` it is put in, as a held
// run's stand-in's does (`stand_in_conn`).

/// Every function a connection's or shards' map holds, in one list (`CONN_MEMBERS`,
/// `SHARDS_MEMBERS` are places in it).
static MEMBERS: [BuiltinDef; 11] = [
    ("db.exec", exec),
    ("db.exec_many", exec_many),
    ("db.query", query),
    ("db.one", one),
    ("db.transaction", transaction),
    ("db.migrate", migrate),
    ("db.tenants", tenants),
    ("db.tenant_exists", tenant_exists),
    ("db.sql_name", sql_name_on),
    ("db.on", shard_on),
    ("db.all", shard_all),
];

/// A connection's functions, in the order its map has them.
static CONN_MEMBERS: [usize; 9] = [0, 1, 2, 3, 4, 5, 6, 7, 8];

/// Shards' functions, in the order their map has them: `query` and the rest say what to call
/// instead.
static SHARDS_MEMBERS: [usize; 7] = [9, 10, 5, 2, 3, 0, 4];

/// A connection's function, bound to it: `def` first, which a `Value::Builtin` points to, and
/// from which the rest is found (`bound_of`).
#[repr(C)]
pub(crate) struct BoundDef {
    def: BuiltinDef,
    conn: usize,
    real: &'static BuiltinDef,
}

/// The names of `MEMBERS`, one after another in one text made once: a bound function's name is
/// its part of it, and a name is a bound function's when its address is in it (`is_bound_name`).
static BOUND_NAMES: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

fn bound_names() -> &'static str {
    BOUND_NAMES.get_or_init(|| Box::leak(MEMBERS.iter().map(|d| d.0).collect::<String>().into_boxed_str()))
}

/// `MEMBERS[m]`'s name, in `BOUND_NAMES`.
fn bound_name(m: usize) -> &'static str {
    let at: usize = MEMBERS[..m].iter().map(|d| d.0.len()).sum();
    &bound_names()[at..at + MEMBERS[m].0.len()]
}

/// Whether a builtin's name is a bound function's (`BoundDef`): its address is in `BOUND_NAMES`.
/// No name is before one is made.
#[inline]
pub(crate) fn is_bound_name(n: &str) -> bool {
    match BOUND_NAMES.get() {
        Some(all) => (n.as_ptr() as usize).wrapping_sub(all.as_ptr() as usize) < all.len(),
        None => false,
    }
}

/// The connection and the function a bound function stands for; None for any other builtin.
#[inline]
pub(crate) fn bound_of(d: &'static BuiltinDef) -> Option<(usize, &'static BuiltinDef)> {
    if !is_bound_name(d.0) {
        return None;
    }
    // SAFETY: only `bound_members_made` gives out a builtin of a name in `BOUND_NAMES`, and each
    // is the `def` that starts a leaked `BoundDef` (`#[repr(C)]`, `def` first).
    let b = unsafe { &*(d as *const BuiltinDef as *const BoundDef) };
    Some((b.conn, b.real))
}

/// `c2.exec(...)`, a connection's function called on a map: the function itself, and the
/// connection it is bound to, which wins over the map's `$db` (`{ "$db": 1, exec: c2.exec }` runs
/// on `c2`). Asked only where `conn_of_method` found a connection; out of line, so that the frame
/// of `Interp::eval_call`, which every call takes, is as it was.
#[inline(never)]
pub(crate) fn direct_member(f: &mut Option<Value>, on: &mut Option<usize>) {
    if let Some(Value::Builtin(d)) = f {
        if let Some((conn, real)) = bound_of(d) {
            *on = Some(conn);
            *d = real;
        }
    }
}

/// A bound function's own function, never called: a call goes to `Interp::call_bound`
/// (`builtins::args_refused` says so for every count of arguments up to 253), which calls the
/// function it stands for. 254 or more arguments are refused here.
fn bound_unreached(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    fail(line, format!("a connection's function takes fewer than {} arguments", args.len()))
}

/// The functions of `members` bound to the connection `conn`: the ones made before for it, or
/// new ones, kept for the run.
#[inline]
fn bound_members(conn: usize, members: &'static [usize]) -> &'static [BoundDef] {
    // A connection's number below `BOUND_FAST` is found in one load: `shards.on(key)` gives a
    // connection at each call (a lock and a hash there were 1.7% of a `sh.on(i).one(...)` loop).
    let fast = if std::ptr::eq(members, &CONN_MEMBERS[..]) { &BOUND_FAST_CONN } else { &BOUND_FAST_SHARDS };
    if let Some(defs) = fast.get(conn).and_then(std::sync::OnceLock::get) {
        return defs;
    }
    let defs = bound_members_made(conn, members);
    if let Some(f) = fast.get(conn) {
        let _ = f.set(defs);
    }
    defs
}

/// Connections whose bound functions are found in one load (`bound_members`), for each list.
const BOUND_FAST: usize = 256;
static BOUND_FAST_CONN: [std::sync::OnceLock<&'static [BoundDef]>; BOUND_FAST] = [const { std::sync::OnceLock::new() }; BOUND_FAST];
static BOUND_FAST_SHARDS: [std::sync::OnceLock<&'static [BoundDef]>; BOUND_FAST] = [const { std::sync::OnceLock::new() }; BOUND_FAST];

/// The functions bound so far, by connection number and which list (`CONN_MEMBERS` or
/// `SHARDS_MEMBERS`, by its first place).
type BoundGiven = std::collections::HashMap<(usize, usize), &'static [BoundDef]>;
static BOUND_GIVEN: std::sync::LazyLock<Mutex<BoundGiven>> = std::sync::LazyLock::new(Default::default);

/// `bound_members` the first time for a connection, or one past `BOUND_FAST`: 48 bytes for each
/// function, kept as long as the run.
#[cold]
#[inline(never)]
fn bound_members_made(conn: usize, members: &[usize]) -> &'static [BoundDef] {
    let mut given = BOUND_GIVEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *given.entry((conn, members[0])).or_insert_with(|| {
        let defs: Vec<BoundDef> = members.iter().map(|&m| BoundDef { def: (bound_name(m), bound_unreached as BuiltinFn), conn, real: &MEMBERS[m] }).collect();
        Box::leak(defs.into_boxed_slice())
    })
}

/// `db.migrate(dir = "migrations")`: applies the folder's SQL files the
/// database has not had yet, in name order (see `migrate`); returns their
/// names. A file that fails is rolled back and stops the program loading.
fn migrate(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    // Taken first, before a refusal can return: left set, the next request's `db.exec` on this
    // thread ran on this connection (FEEDBACK109.md, Q-1710, found in review; branch
    // feedback107-109).
    let on = take_on(it);
    let dir = match args.first() {
        None => "migrations".to_string(),
        Some(Value::Str(s) | Value::Css(s)) => s.to_string(),
        Some(other) => return fail(line, format!("`db.migrate` expects a folder name, got {}", other.type_name())),
    };
    // Shards: each brought up to date; the names applied to each.
    if let Some(DbSlot::Shards(list)) = slot_on(it, on) {
        let mut out = Vec::new();
        for i in list.iter() {
            it.db_on = Some(*i);
            out.push(migrate(it, args.clone(), line)?);
        }
        return Ok(Value::list(out));
    }
    // A connection's migrations, judged for the code as a statement on it is (`conn_ok`).
    if let Err(e) = program_conn(it, on) {
        return fail(line, format!("db.migrate: {}", e));
    }
    // The folder, and each file in it, judged as `read_file` judges a path: inside the program's
    // folder or one `--allow-path` names, links followed, and where a quillo.confirmed holds the
    // run, among what the calling file was confirmed to read. A kit confirmed for nothing ran
    // `db.migrate("../outside/m")`, its SQL from outside the program (FEEDBACK83.md, Q-1300, found
    // by the review of 4bc1ac9; branch feedback82-85).
    let full = match crate::builtins::local_path(it, &dir) {
        Some(f) => f,
        None => return fail(line, format!("db.migrate: the folder must stay inside the program's folder: {}{}", dir, crate::builtins::why_out(it, &dir, "read"))),
    };
    let folder = format!("{}/", dir.trim_end_matches('/'));
    if let Err(why) = crate::confirm::path_ok(it.cur_file.as_deref(), &it.base_dir, &folder, false) {
        return fail(line, format!("db.migrate: {}", why));
    }
    if let Ok(entries) = std::fs::read_dir(&full) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if e.path().extension().is_none_or(|x| x != "sql") {
                continue;
            }
            let p = format!("{}{}", folder, name);
            if crate::builtins::local_path(it, &p).is_none() {
                return fail(line, format!("db.migrate: {} must stay inside the program's folder{}", p, crate::builtins::why_out(it, &p, "read")));
            }
            if let Err(why) = crate::confirm::path_ok(it.cur_file.as_deref(), &it.base_dir, &p, false) {
                return fail(line, format!("db.migrate: {}", why));
            }
            // A taken file's migration names none of Quillo's own tables, as its `db.exec` may not
            // (`own_table_named`; found by the review of bc460fd).
            if crate::confirm::held() && crate::confirm::held_taken(it.cur_file.as_deref()) && std::fs::read_to_string(e.path()).is_ok_and(|t| own_table_named(None, &t)) {
                return fail(line, format!("db.migrate: {}: Quillo's own tables (_quillo_...) are refused for {}'s SQL where a quillo.confirmed holds the run", p, crate::confirm::held_name(it.cur_file.as_deref())));
            }
        }
    }
    // The migrations every database the program opens later is brought up to (a tenant's): a
    // taken file's `db.migrate()`, only where it was confirmed, as what it sets for the whole
    // program is (FEEDBACK83.md, Q-1301, found by the review of bc460fd; branch feedback82-85).
    if on.is_none() && !crate::builtins::site_wide(it, || "db.migrate".into()) {
        return fail(line, format!("db.migrate: the migrations of every database the program opens are set by it, and it is not confirmed for {} (quillo confirm)", crate::confirm::held_name(it.cur_file.as_deref())));
    }
    if on.is_none() {
        std::sync::Arc::make_mut(&mut it.site).migrations = Some(full.clone());
    }
    // One database per tenant: each is migrated when first opened.
    if let Some(DbSlot::PerTenant(t)) = slot_on(it, on) {
        *t.migrations.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((full.clone(), it.cur_file.clone()));
        it.declared.migrated(on, (full.clone(), folder.clone(), it.cur_file.clone()));
        if it.tenant().is_none() {
            return Ok(Value::list(Vec::new()));
        }
    }
    let b = match backend_on(it, on) {
        Ok(b) => b,
        Err(e) => return fail(line, format!("db.migrate: {}", e)),
    };
    let file = it.cur_file.clone();
    match migrate_on(it, &b, file.clone(), &full, &folder) {
        Ok(applied) => {
            it.declared.migrated(on, (full, folder, file));
            Ok(Value::list(applied.into_iter().map(Value::str).collect()))
        }
        Err(e) => fail(line, format!("db.migrate: {}", e)),
    }
}

/// Brings `b` up to the files of `full`, said as `folder`, as the code of `file` does; the ones applied.
fn migrate_on(it: &mut Interp, b: &Arc<Backend>, file: Option<Arc<str>>, full: &Path, folder: &str) -> Result<Vec<String>, String> {
    let to = full.to_path_buf();
    let prefix = migration_prefix(file.as_deref(), &it.base_dir, full);
    let code = (file, it.base_dir.clone());
    let judge = migration_judge(code.clone(), b.dialect(), folder.to_string());
    let on = b.clone();
    let shown = folder.to_string();
    let r = it.unlocked(move || migrate_as(code, || crate::migrate::run_keyed(&on, &to, &judge, &prefix, &shown)));
    migrated(b);
    if let Ok(applied) = &r {
        for name in applied {
            eprintln!("quillo: applied migration {}", name);
        }
    }
    r
}

/// The program's migrations ran on `b`: whether its code uses a session's state, and what the
/// functions statements call are, is asked again (see `isolated`; FEEDBACK75.md, Q-1060; branch
/// feedback86-89).
fn migrated(b: &Backend) {
    if b.shared() {
        b.forget_fns();
        b.catalog_changed();
    }
}

/// What a migration the code of `file` runs from the folder `dir` is recorded under before its name
/// (`migrate::run_keyed`): its folder in the program's, `kit/m/`, for a taken file's where a
/// quillo.confirmed holds the run, which no name the main file's migrations are recorded by (a
/// file's name alone) can be; nothing for the main file's and an unheld program's, whose
/// databases keep the names they have (FEEDBACK83.md, Q-1300, found by the final review of
/// a6cee54; branch feedback82-85).
fn migration_prefix(file: Option<&str>, base: &Path, dir: &Path) -> String {
    if !crate::confirm::held() || !crate::confirm::held_taken(file) {
        return String::new();
    }
    // Both as they really are, so what is recorded is the same on every machine.
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (base, dir) = (real(base), real(dir));
    let rel = dir.strip_prefix(&base).map(Path::to_path_buf).unwrap_or(dir).to_string_lossy().replace('\\', "/");
    format!("{}/", rel.trim_end_matches('/'))
}

/// What judges each file of a migration the code of `code` runs on a database of `d`'s, as
/// migrate.rs reads it (`migrate::Judge`), where a quillo.confirmed holds the run: where it really
/// is, as `read_file` judges a path for that file, and a taken file's text as its statements are
/// (`taken_sql_refused`: Quillo's own tables, SQL run from text), said after its name in `folder`.
/// The text judged is the text that runs: judged by a first reading of its own, the file could be
/// another by then (FEEDBACK83.md, Q-1300, found by the coverage tests of 0038a97; branch
/// feedback82-85).
fn migration_judge(code: (Option<Arc<str>>, Arc<Path>), d: crate::sql::Dialect, folder: String) -> impl Fn(&Path, &Path, &str) -> Result<(), String> + Sync + Send {
    move |listed: &Path, real: &Path, text: &str| {
        // In `quillo test`, no migration is a link to `.env` (or `.git`, `.quillo`): its text was
        // quoted in the syntax error (FEEDBACK107.md, Q-1581, found in the second review; branch
        // feedback107-109).
        if crate::testing::RUNNING.load(std::sync::atomic::Ordering::Relaxed) {
            if let Some(why) = crate::builtins::test_refused_path(&code.1, listed).or_else(|| crate::builtins::test_refused_path(&code.1, real)) {
                return Err(format!("{}{}: will not run it: {}", folder, listed.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()), why));
            }
        }
        if !crate::confirm::held() {
            return Ok(());
        }
        let shown = format!("{}{}", folder, listed.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
        crate::confirm::path_ok(code.0.as_deref(), &code.1, &real.to_string_lossy(), false)?;
        if crate::confirm::held_taken(code.0.as_deref()) {
            if let Some(why) = taken_sql_refused(d, text, || crate::confirm::held_name(code.0.as_deref())) {
                return Err(format!("{}: {}", shown, why));
            }
            // On SQLite each file runs in a transaction of Quillo's own (migrate.rs), which the
            // file's `commit`, `end` or `rollback` would end, the rest of it then outside any:
            // `commit; pragma foreign_keys = 00; begin;` ran its pragma where Quillo's own turn of
            // the keys runs, and left them off (FEEDBACK83.md, Q-1300, found by the live review of
            // 726b006; branch feedback82-85). A file's `begin` there is SQLite's error already.
            if d == crate::sql::Dialect::Sqlite && crate::sql::scan(d, text).tx_control(true) {
                return Err(format!(
                    "{}: a taken file's migration begins or ends no transaction where a quillo.confirmed holds the run: each file runs in one of Quillo's own, which its `commit` or `rollback` would end ({}'s SQL). Run it from the main file's migrations",
                    shown,
                    crate::confirm::held_name(code.0.as_deref())
                ));
            }
        }
        Ok(())
    }
}

/// `run` (a migration's), its statements judged by `authorize` as the code of `code` (its file and
/// folder), on whichever thread runs it: in a request, `unlocked` runs it on another thread, whose
/// `STATEMENTS_OF` was another code's, or none (the main file's). And a statement the hold refused
/// gives the hold's words, not SQLite's "not authorized" alone (`db_err`'s): "migration 001_a.sql
/// failed: not authorized" was all a refused `attach` in a migration said (FEEDBACK83.md, Q-1300,
/// found by the review of 4bc1ac9; branch feedback82-85). Nothing is set where nothing is held.
fn migrate_as<T>(code: (Option<Arc<str>>, Arc<Path>), run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    if !crate::confirm::held() {
        return run();
    }
    let was = STATEMENTS_OF.with(|s| {
        let mut s = s.borrow_mut();
        // What `statements_switch` found for the code before is put back with it.
        let was = (s.file.take(), s.base.take(), STATEMENTS_TAKEN.get());
        STATEMENTS_TAKEN.set(crate::confirm::held_taken(code.0.as_deref()));
        (s.file, s.base, s.refused) = (code.0, Some(code.1), None);
        was
    });
    STATEMENTS_AT.set((0, 0));
    let migrating = MIGRATING.replace(true);
    let r = run();
    MIGRATING.set(migrating);
    let refused = STATEMENTS_OF.with(|s| {
        let mut s = s.borrow_mut();
        (s.file, s.base) = (was.0, was.1);
        STATEMENTS_TAKEN.set(was.2);
        s.refused.take()
    });
    STATEMENTS_AT.set((0, 0));
    r.map_err(|e| match refused {
        Some(why) if sqlite_refused_at(&e).is_some() => format!("{}: {}", e[..sqlite_refused_at(&e).unwrap_or(0)].trim_end_matches([':', ' ']), why),
        // SQLite's words inside the message that names the file, its line and the statement
        // (FEEDBACK108.md, Q-1659; branch feedback107-109).
        Some(why) => match ["not authorized", "authorization denied"].iter().find_map(|w| e.find(w).map(|at| (at, w.len()))) {
            Some((at, len)) => format!("{}{}{}", &e[..at], why, &e[at + len..]),
            None => e,
        },
        None => e,
    })
}

/// The columns a `create table` or `alter table` gives SQLite as `money`, `decimal` or
/// `numeric(p, s)`: read back as decimals, but kept with NUMERIC affinity, as a float past
/// 15 digits and without the scale. Only the guide said so; the log says it once for each
/// column (FEEDBACK50.md, Q-628; branch feedback50-fixes), 64 at most. Read by SQLite's
/// tokenizer (src/sql.rs), where a regex looked past comments and strings (FEEDBACK55.md;
/// branch feedback55).
pub(crate) fn warn_lossy_columns(sql: &str) {
    static SAID: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    let scan = crate::sql::scan(crate::sql::Dialect::Sqlite, sql);
    for (table, col, ty) in &scan.lossy {
        let key = format!("{}.{}", table, col);
        let mut said = SAID.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if said.len() < 64 && said.insert(key.clone()) {
            eprintln!(
                "quillo: warning: SQLite keeps `{}` ({}) as a number of 15 digits: 12345678901234567.89 comes back as 12345678901234568, and 0.10 as 0.1. Declare it `decimal_text`, or keep minor units in an `integer` column (money.to_minor)",
                key, ty
            );
        }
    }
}

/// `db.exec(sql, ...params)`: `{ changes, last_id }`. Without parameters the
/// text may hold several statements (a schema, for example).
pub(crate) fn exec(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    exec_as(it, args, line, false)
}

/// `db.exec` as a value, for `exec`'s call by `Interp::eval_called` (FEEDBACK109.md, Q-1703; branch
/// feedback107-109).
pub(crate) static EXEC: crate::value::BuiltinDef = ("db.exec", exec);

/// SQL with no statement in it, refused on every database: SQLite gave the statement before's
/// `changes`, and `db.one` an error saying "not an error", PostgreSQL null (FEEDBACK55.md, Q-753;
/// branch feedback55).
const NO_STATEMENT: &str = "the SQL has no statement in it (it is empty, or only comments)";

/// `db.exec` on SQLite: `{ changes, last_id }` of the statement, the last of a script, as the
/// other databases count them (FEEDBACK55.md, Q-753; branch feedback55). `changes` is the rows
/// it changed, 0 for one that changes none (a `select`, a schema's statement), where SQLite's
/// count was still that of the insert, update or delete before it; `last_id` the id of the one
/// row it inserted, null when it inserted none or several (MySQL gave a multi-row insert's
/// first, SQLite its last, and both the id of an insert long before). A statement that returns
/// rows runs as on the others, where SQLite refused it ("Execute returned results").
///
/// Told by SQLite's counts and its last row id, which are left as SQLite has them: the program's
/// own SQL may read `last_insert_rowid()` (setting it aside stored i64::MIN as a child's parent
/// id; found in review). An insert of one row gives that row's id; an upsert's, only when the id
/// moved, as its update leaves the id of the insert before it.
fn sqlite_exec(c: &Connection, scan: &crate::sql::Scan, sql: &str, params: &[Value], discard: bool) -> Result<(Value, bool), String> {
    let inserts = scan.sqlite_insert != 0;
    let upsert = scan.sqlite_insert == 2;
    let (mut changed, mut id) = (0, None);
    let mut run = |stmt: &mut rusqlite::Statement| -> Result<(), String> {
        let (before, was) = (c.total_changes(), if upsert && !discard { c.last_insert_rowid() } else { 0 });
        // With what the program gave it, once it failed (FEEDBACK108.md, Q-1661; branch
        // feedback107-109).
        if stmt.column_count() == 0 {
            stmt.raw_execute().map_err(|e| sqlite_failed(c, sql, params, e))?;
        } else {
            // Its first step does all it changes, rows it returns or not; they are not wanted.
            stmt.raw_query().next().map_err(|e| sqlite_failed(c, sql, params, e))?;
        }
        changed = if c.total_changes() == before { 0 } else { c.changes() };
        id = if !discard && changed == 1 && inserts {
            let now = c.last_insert_rowid();
            (!upsert || now != was).then_some(now)
        } else {
            None
        };
        Ok(())
    };
    if params.is_empty() {
        let mut batch = rusqlite::Batch::new(c, sql);
        let mut later = None;
        while let Some(mut stmt) = rusqlite::fallible_iterator::FallibleIterator::next(&mut batch).map_err(said_with_hint)? {
            run(&mut stmt)?;
            // The first committed: the statements after it, from the next one's preparing on,
            // wait for SQLite's lock in place, as the script is not run again (`sqlite_released`;
            // FEEDBACK49.md, Q-603, found in review; branch feedback86-89).
            if later.is_none() {
                later = Some(LaterInPlace::new());
            }
        }
    } else if crate::confirm::held() {
        // Kept for the code that runs it (`prepared_apart`); apart, as one statement made either
        // way cost `db.exec` 0.14% where nothing is held (measured, 100,000 `db.exec`).
        let mut stmt = prepared_apart(c, sql)?;
        bind(&mut stmt, sql, params)?;
        run(&mut stmt)?;
    } else {
        let mut stmt = c.prepare_cached(sql).map_err(prepare_error)?;
        bind(&mut stmt, sql, params)?;
        run(&mut stmt)?;
    }
    if discard {
        return Ok((Value::Nil, changed == 0));
    }
    let mut m = Map::with_capacity(2);
    m.insert("changes".into(), Value::Int(changed as i64));
    m.insert("last_id".into(), id.map_or(Value::Nil, Value::Int));
    Ok((Value::map(m), changed == 0))
}

#[inline]
fn scan_cached(it: &mut Interp, d: crate::sql::Dialect, sql: &ThinStr) -> Arc<crate::sql::Scan> {
    if let Some((ld, ls, sc)) = &it.scan_fast {
        if *ld == d && (ThinStr::ptr_eq(sql, ls) || **ls == **sql) {
            return sc.clone();
        }
    }
    let sc = crate::sql::scan(d, sql);
    it.scan_fast = Some((d, sql.clone(), sc.clone()));
    sc
}

fn sql_arg_ref<'a>(args: &'a [Value], name: &str, line: u32) -> Result<&'a ThinStr, Ctrl> {
    match args.first() {
        Some(Value::Str(s) | Value::Css(s)) => Ok(s),
        other => fail(line, format!("`{}` expects SQL text as its first argument, got {}", name, other.map_or("nothing", |v| v.type_name()))),
    }
}

/// Zero-allocation fast path for `db.exec(sql, ...params)` called from `eval_call_as`.
pub(crate) fn exec_fast(it: &mut Interp, args: &[Value], line: u32, discard: bool) -> R {
    // The program's own `db.exec` (`Interp::exec_direct`), never a connection another call left
    // set (FEEDBACK109.md, Q-1710, found in review; branch feedback107-109).
    it.db_on = None;
    let on = None;
    let sql = sql_arg_ref(args, "db.exec", line)?;
    let b = match backend_on(it, on) {
        Ok(b) => b,
        Err(e) => {
            it.wrote_req = Some(crate::httpd::request_number());
            return Ok(db_err(e));
        }
    };
    if let Some(e) = own_tables_refused(it, on, &b, sql) {
        return Ok(db_err(e));
    }
    let scan = scan_cached(it, b.dialect(), sql);
    if scan.is_empty() {
        return Ok(db_err(NO_STATEMENT));
    }
    no_tx_control(&scan, "db.exec", line)?;
    it.wrote_req = Some(crate::httpd::request_number());
    let rest = &args[1..];
    let can_borrow = matches!(&*b, Backend::Sqlite(_))
        && !scan.named
        && scan.vars.is_empty()
        && !(rest.is_empty() && scan.count > 0)
        && rest.iter().all(|v| matches!(v, Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Str(_) | Value::Html(_) | Value::Dec(_)));
    if can_borrow {
        return exec_inner(it, on, b, &scan, sql, rest, None, line, false, discard);
    }
    match lists_given(&scan, rest) {
        Ok(None) => {}
        Ok(Some((scan, sql, values))) => {
            return match given_values(&scan, values) {
                Ok(p) => exec_inner(it, on, b, &scan, &ThinStr::from(sql.as_str()), &[], Some(p), line, false, discard),
                Err(e) => Ok(db_err(e)),
            };
        }
        Err(e) => return Ok(db_err(e)),
    }
    let params = match given_values(&scan, rest.to_vec()) {
        Ok(p) => p,
        Err(e) => return Ok(db_err(e)),
    };
    exec_inner(it, on, b, &scan, sql, &[], Some(params), line, false, discard)
}

/// `db.exec`, or Quillo's own statement (`own`), which may make its table inside the program's
/// transaction.
fn exec_as(it: &mut Interp, args: Vec<Value>, line: u32, own: bool) -> R {
    let discard = std::mem::take(&mut it.exec_discard);
    let on = take_on(it);
    let sql = sql_arg_arc(&args, "db.exec", line)?;
    let b = match backend_on(it, on) {
        Ok(b) => b,
        Err(e) => {
            it.wrote_req = Some(crate::httpd::request_number());
            return Ok(db_err(e));
        }
    };
    // Quillo's own statement writes its own tables; a taken file's names none (`own_table_named`).
    let _own = own.then(OwnSql::enter);
    // On a database a role holds them in, as that role (`own_tables`).
    if own {
        if let Some(o) = own_tables::mode(&b) {
            it.wrote_req = Some(crate::httpd::request_number());
            return Ok(own_routed(it, &b, &o, &sql, args[1..].to_vec(), false).unwrap_or_else(db_err));
        }
    }
    if !own {
        if let Some(e) = own_tables_refused(it, on, &b, &sql) {
            return Ok(db_err(e));
        }
    }
    // Read as this database reads it, once for each text (FEEDBACK55.md, Q-746; branch
    // feedback55).
    let scan = crate::sql::scan(b.dialect(), &sql);
    if scan.is_empty() {
        return Ok(db_err(NO_STATEMENT));
    }
    no_tx_control(&scan, "db.exec", line)?;
    it.wrote_req = Some(crate::httpd::request_number());
    let mut rest = args;
    rest.remove(0);
    match lists_given(&scan, &rest) {
        Ok(None) => {}
        Ok(Some((scan, sql, values))) => {
            return match given_values(&scan, values) {
                Ok(p) => exec_inner(it, on, b, &scan, &ThinStr::from(sql.as_str()), &[], Some(p), line, own, discard),
                Err(e) => Ok(db_err(e)),
            };
        }
        Err(e) => return Ok(db_err(e)),
    }
    let params = match given_values(&scan, rest) {
        Ok(p) => p,
        Err(e) => return Ok(db_err(e)),
    };
    exec_inner(it, on, b, &scan, &sql, &[], Some(params), line, own, discard)
}

#[allow(clippy::too_many_arguments)]
fn exec_inner(
    it: &mut Interp,
    on: Option<usize>,
    b: Arc<Backend>,
    scan: &crate::sql::Scan,
    sql: &ThinStr,
    borrowed: &[Value],
    owned: Option<Vec<Value>>,
    line: u32,
    own: bool,
    discard: bool,
) -> R {
    let params = owned.as_deref().unwrap_or(borrowed);
    // A change to the session, noted or refused (FEEDBACK44.md, Q-581).
    if let Err(e) = session_change(it, &b, scan, params) {
        return Ok(db_err(e));
    }
    // On a server's shared connection, a script's `begin` anywhere (found in review).
    if !matches!(&*b, Backend::Sqlite(_)) && scan.tx_control(true) {
        return fail(line, "`db.exec`: this SQL begins or ends a transaction, which on a shared connection would hold every later request in it: write `db.transaction(() => ...)`, which commits, rolls back when something fails, and keeps other requests out of it");
    }
    if !own {
        no_commit_inside(it, &b, scan, "db.exec", line)?;
    }
    let alone = isolated(it, &b, scan);
    // Timed for /_quillo/health/queries (branch query-stats).
    let started = crate::querystats::ENABLED.load(std::sync::atomic::Ordering::Relaxed).then(std::time::Instant::now);
    let change = catalog_changing(it, &b, scan);
    let mut zero_changes = false;
    let res = match &*b {
        Backend::Sqlite(m) => {
            // SQLite takes no parameters in a `create table`.
            if params.is_empty() {
                warn_lossy_columns(&sql);
            }
            // Another process's write lock waited for with the interpreter released (FEEDBACK49.md,
            // Q-603; branch feedback86-89).
            sqlite_released(it, m, |c| {
                tx_gone(&b, c)?;
                let check_batch = params.is_empty() && c.is_autocommit();
                let r = sqlite_exec(c, scan, &sql, params, discard);
                // A script run whole (`sqlite3 .dump`'s `BEGIN TRANSACTION; ... COMMIT;`) may
                // hold its own transaction, but must end it: one left open took every
                // later request's writes into it (FEEDBACK44.md, Q-580).
                if check_batch && !c.is_autocommit() {
                    let _ = c.execute_batch("rollback");
                    r?;
                    return Err("this SQL left a transaction open, so it was rolled back: write `db.transaction(() => ...)`, which commits, rolls back when something fails, and keeps other requests out of it".to_string());
                }
                r
            })
            .map(|(v, z)| {
                zero_changes = z;
                v
            })
        }
        _ => {
            let sql = sql.to_string();
            let params = owned.unwrap_or_else(|| borrowed.to_vec());
            if alone { isolated_run(it, &b, move |c| c.exec(&sql, &params)) } else { server_exec(it, &b, scan, sql, params) }
        }
    };
    if let Some(started) = started {
        crate::querystats::record(&sql, started.elapsed().as_secs_f64() * 1000.0, res.is_ok());
    }
    // A schema's statement, by this path too (the review of Q-1060's first fix; branch
    // feedback86-89).
    drop(change);
    // Functions made or dropped: what the names called are is looked up again (see `isolated`).
    if scan.defines {
        b.forget_fns();
    }
    if !own {
        committed_inside(&res, scan, "db.exec", line)?;
    }
    // An update that changed no row (`set seen = 1 where seen = 0`, once all
    // are seen) is not announced: a loader marking what it shows as read
    // would otherwise wake itself for ever (FEEDBACK13.md, Q-090; branch
    // feedback13-fixes).
    match &res {
        // A schema statement changes no row and still counts (FEEDBACK13.md, Q-090; branch
        // feedback13-fixes).
        Ok(v) if (zero_changes || matches!(v, Value::Map(m) if matches!(m.get("changes"), Some(Value::Int(0))))) && scan.changes_rows() => {
            announce_as(it, scan, on, false)
        }
        Ok(_) => announce(it, scan, on),
        Err(e) if crate::httpd::is_compute_stop(e) => return fail(line, e.clone()),
        Err(_) => {}
    }
    Ok(res.unwrap_or_else(db_err))
}

// ---- Quillo's own tables -----------------------------------------------------------------

/// The label of the system database among the connections.
const SYSTEM: &str = "$system";

/// Where Quillo keeps its own tables (`_quillo_jobs`, `_quillo_later`,
/// `_quillo_atomic`), as a connection for `exec_on`: the program's database
/// when it is one (Some(None)); else the system database (Some(Some(i))):
/// `db.system(target)`, `$QUILLO_SYSTEM_DB`, or `quillo-system.db` next to
/// the program, when its databases are one per tenant. None: the program
/// has no database, and no system database is there (or, with `make`, to
/// be made: see `system_on_for`). With `make` false, a system database not
/// there yet is not made.
pub(crate) fn system_on(it: &mut Interp, make: bool) -> Option<Option<usize>> {
    system_on_for(it, make, false)
}

/// `system_on`; with `always`, a program without a database gets the
/// system database too (made with `make`): for what must outlive a restart,
/// such as calls made later.
pub(crate) fn system_on_for(it: &mut Interp, make: bool, always: bool) -> Option<Option<usize>> {
    if let Some(i) = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().position(|(l, _)| l == SYSTEM) {
        return Some(Some(i));
    }
    let slot = it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    match slot {
        Some(DbSlot::One(_)) => return Some(None),
        Some(_) => {}
        // Not opened yet: the default (`$QUILLO_DB`), if there is one.
        None => {
            if std::env::var("QUILLO_DB").map_or(true, |v| v.is_empty()) {
                // No database: a system database there already (things kept in
                // it before a restart), or one to make when asked to.
                let given = std::env::var("QUILLO_SYSTEM_DB").map_or(false, |v| !v.is_empty());
                if !given && !always && !it.base_dir.join("quillo-system.db").exists() {
                    return None;
                }
            } else {
                let _ = backend(it);
                if matches!(&*it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner), Some(DbSlot::One(_))) {
                    return Some(None);
                }
            }
        }
    }
    let target = std::env::var("QUILLO_SYSTEM_DB").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "quillo-system.db".into());
    if !make && !is_server_url(&target) && !it.base_dir.join(&target).exists() {
        return None;
    }
    let b = open_backend(it, &target).map_err(|e| eprintln!("quillo: the system database {}: {}", target, e)).ok()?;
    let at = {
        let mut conns = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        conns.push((SYSTEM.to_string(), DbSlot::One(b)));
        conns.len() - 1
    };
    opened_as(it, at, Some(&target), Some(u32::MAX));
    Some(Some(at))
}

/// Where Quillo's own tables are, as `system_store` tells it.
pub(crate) enum OwnStore {
    /// The program has no database at all.
    Nowhere,
    /// Its system database is a file not made yet (and not to be made now): nothing is in it.
    NotYet,
    /// The connection, as `exec_on` takes it.
    On(Option<usize>),
}

/// `system_on`, for what must not be kept elsewhere when the database is there but will not open
/// (MCP tokens): `Nowhere` only where the program has no database at all; a database it has
/// (`$QUILLO_DB`, the system database) that cannot be opened is that error, where `system_on`
/// says None for each (FEEDBACK56.md, Q-859, second review; branch feedback56).
pub(crate) fn system_store(it: &mut Interp, make: bool) -> Result<OwnStore, String> {
    if let Some(i) = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().position(|(l, _)| l == SYSTEM) {
        return Ok(OwnStore::On(Some(i)));
    }
    let slot = it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    match slot {
        Some(DbSlot::One(_)) => return Ok(OwnStore::On(None)),
        Some(_) => {}
        None => {
            if std::env::var("QUILLO_DB").map_or(true, |v| v.is_empty()) {
                let given = std::env::var("QUILLO_SYSTEM_DB").map_or(false, |v| !v.is_empty());
                if !given && !it.base_dir.join("quillo-system.db").exists() {
                    return Ok(OwnStore::Nowhere);
                }
            } else {
                // Said where `backend` opens it (FEEDBACK108.md, Q-1660; branch feedback107-109).
                backend(it)?;
                if matches!(&*it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner), Some(DbSlot::One(_))) {
                    return Ok(OwnStore::On(None));
                }
            }
        }
    }
    let target = std::env::var("QUILLO_SYSTEM_DB").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "quillo-system.db".into());
    if !make && !is_server_url(&target) && !it.base_dir.join(&target).exists() {
        return Ok(OwnStore::NotYet);
    }
    let b = open_backend(it, &target).map_err(|e| format!("the system database {} cannot be opened: {}", target, e))?;
    let at = {
        let mut conns = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        conns.push((SYSTEM.to_string(), DbSlot::One(b)));
        conns.len() - 1
    };
    opened_as(it, at, Some(&target), Some(u32::MAX));
    Ok(OwnStore::On(Some(at)))
}

/// Whether a program uses `db.atomic` (then transactions it left prepared
/// are looked after: see `recover`).
pub fn uses_atomic(it: &Interp) -> bool {
    it.uses_atomic
}

/// Why the code of `it` may not call `what` (`db.open`, `db.system`), which sets the database of
/// every file, or where Quillo keeps its sessions and tables: a file taken for some of its names,
/// confirmed to write `data/`, replaced the main file's database with its own (FEEDBACK83.md,
/// Q-1301, found by the review of 4bc1ac9; branch feedback82-85). None where it may, and where
/// nothing is held. A database the file may not open at all (its path or host not confirmed) is
/// said first, as it was, nothing opened.
fn site_refused(it: &Interp, args: &[Value], what: &str) -> Option<String> {
    // `database main = ...` is confirmed as `db.open` is: either sets `db`.
    if crate::builtins::site_wide(it, || if what == "database main" { "db.open".to_string() } else { what.to_string() }) {
        return None;
    }
    if let Some(Value::Str(t) | Value::Css(t)) = args.first().filter(|t| !matches!(t, Value::Str(t) | Value::Css(t) if t.contains("{tenant}"))) {
        if let Err(e) = crate::confirm::db_ok(crate::confirm::held_id(it.cur_file.as_deref()), &it.base_dir, t) {
            return Some(e);
        }
    }
    Some(format!("{} sets every file's database, and is not confirmed for {} (quillo confirm)", what, crate::confirm::held_name(it.cur_file.as_deref())))
}

/// `db.system(target)`: where Quillo keeps its own tables, when the
/// program's databases are one per tenant (or to keep them apart).
fn system(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let Some(Value::Str(t) | Value::Css(t)) = args.first() else {
        return fail(line, "`db.system` expects a path or a database URL");
    };
    if t.contains("{tenant}") {
        return fail(line, "`db.system` is one database for every tenant: no {tenant} in it");
    }
    if let Some(e) = site_refused(it, &args, "db.system") {
        return Ok(db_err(e));
    }
    let held = crate::confirm::held_id(it.cur_file.as_deref());
    let b = match open_held(it, t, held, None) {
        Ok(b) => b,
        Err(e) => return Ok(db_err(e)),
    };
    // In the place of the one before: taken out of the list and added at its end, every connection
    // after it was a place nearer than the number its functions hold, so `a.query` ran on the
    // database opened after `a`, in silence (FEEDBACK43.md, Q-2210; branch feedback43-drivers).
    let at = {
        let mut conns = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match conns.iter().position(|(l, _)| l == SYSTEM) {
            Some(i) => {
                conns[i].1 = DbSlot::One(b);
                i
            }
            None => {
                conns.push((SYSTEM.to_string(), DbSlot::One(b)));
                conns.len() - 1
            }
        }
    };
    closed_at(it, at);
    opened_as(it, at, Some(t), Some(u32::MAX));
    Ok(Value::Nil)
}

/// `db.exec_many(sql, rows)`: the statement once for each row (a list of its `?` values), all
/// of them or none: in a transaction of its own, or a savepoint of the one it is in. `{ changes
/// }`, or the first error, with nothing written. As Python's `executemany` does, an `insert
/// into t (...) values (?, ...)` goes to PostgreSQL and MySQL as inserts of many rows each, not
/// a round trip a row (branch feedback40-43).
fn exec_many(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let on = take_on(it);
    let sql = sql_arg(&args, "db.exec_many", line)?;
    let rows: Vec<Vec<Value>> = match args.get(1) {
        Some(Value::List(l)) if args.len() == 2 => {
            let mut rows = Vec::with_capacity(l.len());
            for (i, r) in l.iter().enumerate() {
                match r {
                    Value::List(v) => rows.push(v.to_vec()),
                    other => return fail(line, format!("`db.exec_many`: row {} is {}, not a list of the statement's values", i + 1, other.type_name())),
                }
            }
            rows
        }
        _ => {
            let got = args.get(1).map_or("nothing", |v| v.type_name());
            return fail(line, format!("`db.exec_many` takes the SQL and a list of rows, each a list of its values, got {}", got));
        }
    };
    let changes = |n: i64| {
        let mut m = Map::new();
        m.insert("changes".into(), Value::Int(n));
        Value::map(m)
    };
    if rows.is_empty() {
        return Ok(changes(0));
    }
    let b = match backend_on(it, on) {
        Ok(b) => b,
        Err(e) => return Ok(db_err(e)),
    };
    if let Some(e) = own_tables_refused(it, on, &b, &sql) {
        return Ok(db_err(e));
    }
    let server = b.is_server();
    // Its rows are all or none, in a transaction of its own (FEEDBACK55.md, Q-728).
    if b.is_mysql() {
        if let Some(stmt) = crate::sql::scan(b.dialect(), &sql).commits_by_itself() {
            return fail(line, commits_by_itself("db.exec_many", stmt));
        }
    }
    let width = rows[0].len();
    if let Some((i, r)) = rows.iter().enumerate().find(|(_, r)| r.len() != width) {
        return Ok(db_err(format!("row {} has {} value{}, the first has {}", i + 1, r.len(), if r.len() == 1 { "" } else { "s" }, width)));
    }
    // Rows by the statement each, or many to a statement: as many as fit under the servers'
    // 65,535 parameters, and at most 1,000.
    let many = if server { crate::sql::scan(b.dialect(), &sql).values_tuple(width) } else { None };
    let per = many.as_ref().map_or(1, |_| (60_000 / width.max(1)).clamp(1, 1000));
    let all = rows.len();
    let inserts = crate::sql::scan(b.dialect(), &sql).first_words().is_some_and(|(w, _)| w.eq_ignore_ascii_case("insert") || w.eq_ignore_ascii_case("replace"));
    let mut body = |it: &mut Interp| -> R {
        let mut total = 0;
        for (k, chunk) in rows.chunks(per).enumerate() {
            let text = match &many {
                Some(head) => {
                    let one = format!("({})", vec!["?"; width].join(", "));
                    format!("{}{}", head, vec![one.as_str(); chunk.len()].join(", "))
                }
                None => sql.clone(),
            };
            let mut a = Vec::with_capacity(1 + chunk.len() * width);
            a.push(Value::str(&text));
            for r in chunk {
                a.extend(r.iter().cloned());
            }
            // The program's statement, as `db.exec`'s is: SQLite's authorizer judges what it does.
            // They ran as Quillo's own, and a taken file's `exec_many` of an insert fired the main
            // file's trigger writing `_quillo_mine` (FEEDBACK83.md, Q-1300, found by the coverage
            // tests of 0038a97; branch feedback82-85). Its text is judged again for each row, the same
            // text, as each SQL that comes to `exec_as` is; it commits nothing by itself (above).
            it.db_on = on;
            match exec_as(it, a, 0, false)? {
                Value::Map(m) => total += match m.get("changes") { Some(Value::Int(n)) => *n, _ => 0 },
                // Which row, of how many, and that none of them stayed (FEEDBACK108.md, Q-1662;
                // branch feedback107-109). Rows sent many to a statement are said as a range.
                err => return Ok(row_failed(err, k * per + 1, chunk.len(), all, inserts)),
            }
        }
        Ok(changes(total))
    };
    crate::txn::run(it, on, &crate::txn::Options::default(), line, &mut body)
}

/// `db.exec_many`'s error for the rows `first..first + n` of `all`: "db: row 3 of 3: UNIQUE
/// constraint failed: u.id (the value 5 is there already); nothing was inserted" (Q-1662).
#[cold]
fn row_failed(err: Value, first: usize, n: usize, all: usize, inserts: bool) -> Value {
    let Value::Err(e, ..) = &err else { return err };
    let said = e.display();
    let said = said.strip_prefix("db: ").unwrap_or(&said);
    let rows = if n == 1 { format!("row {} of {}", first, all) } else { format!("one of rows {} to {} of {}", first, first + n - 1, all) };
    db_err(format!("{}: {}; nothing was {}", rows, said, if inserts { "inserted" } else { "changed" }))
}

/// `db.exec` / `db.query` on connection `on` (None: the program's).
pub(crate) fn exec_on(it: &mut Interp, on: Option<usize>, args: Vec<Value>) -> R {
    it.db_on = on;
    exec_as(it, args, 0, true)
}

pub(crate) fn query_on(it: &mut Interp, on: Option<usize>, args: Vec<Value>) -> R {
    it.db_on = on;
    query_as(it, args, 0, None, true)
}

pub(crate) fn kind_on(it: &mut Interp, on: Option<usize>) -> bool {
    system_dialect(it, on) == Dialect::Mysql
}

/// How the database that holds Quillo's own tables reads SQL.
pub(crate) fn system_dialect(it: &mut Interp, on: Option<usize>) -> Dialect {
    backend_on(it, on).map_or(Dialect::Sqlite, |b| b.dialect())
}

/// Whether this server runs a scheduled job's run due at `at`: with a
/// database for Quillo's own tables (which other servers may share), only
/// if no one recorded that run before; otherwise always.
/// A job's key in `_quillo_jobs`: its name, or past the 255 characters MySQL's column holds, a
/// part of it and a hash of the whole. `insert ignore` cut a longer one, the update then matched
/// nothing, and the job never ran again (found in review, branch feedback55); the same key on
/// every database. (`schedule` and `every` take names of 64 characters at most, so this is for
/// what may come to it some other way.)
fn job_key(name: &str) -> std::borrow::Cow<'_, str> {
    if name.chars().count() <= 255 {
        return name.into();
    }
    use sha2::Digest;
    let head: String = name.chars().take(180).collect();
    format!("{}#{}", head, crate::crypto::hex(&sha2::Sha256::digest(name.as_bytes()))).into()
}

pub(crate) fn claim_job(it: &mut Interp, name: &str, at: u64) -> bool {
    let Some(on) = system_on(it, true) else { return true };
    let name = &*job_key(name);
    let d = system_dialect(it, on);
    let table = format!("create table if not exists _quillo_jobs (name {} primary key, at bigint not null)", d.short(255));
    if !matches!(exec_on(it, on, vec![Value::str(&table)]), Ok(Value::Map(_))) {
        return true;
    }
    // A later run claims it. MySQL counts the rows an update matches, as the others do
    // (FEEDBACK55.md, Q-739), so a row left as it was is no longer "no change" there: the row
    // goes in if it is not there, else only a later run moves it (branch feedback55).
    let claimed = |r: R| match r {
        Ok(Value::Map(m)) => !matches!(m.get("changes"), Some(Value::Int(0))),
        _ => true,
    };
    if let Some(sql) = d.upsert_later("_quillo_jobs", "name", "at") {
        return claimed(exec_on(it, on, vec![Value::str(&sql), Value::str(name), Value::Int(at as i64)]));
    }
    let first = exec_on(it, on, vec![Value::str(&d.insert_new("_quillo_jobs", &["name", "at"], "name")), Value::str(name), Value::Int(at as i64)]);
    if !matches!(first, Ok(Value::Map(ref m)) if matches!(m.get("changes"), Some(Value::Int(0)))) {
        return claimed(first);
    }
    claimed(exec_on(it, on, vec![Value::str("update _quillo_jobs set at = ? where name = ? and at < ?"), Value::Int(at as i64), Value::str(name), Value::Int(at as i64)]))
}

// ---- calls made later (src/service.rs), kept with the work they go with ----

/// How long a finished call's answer can be asked for (`later.status`).
const LATER_ANSWER_MS: i64 = 86_400_000;
/// How long after its last call a tenant is still looked at: a call in a
/// transaction shows only when that commits.
const LATER_TENANT_MS: i64 = 3_600_000;
/// `at` of a call given up on: never due. It keeps its row, `tries` < 0.
const LATER_NEVER: i64 = 9_000_000_000_000_000;

fn later_table(it: &mut Interp, on: Option<usize>) -> bool {
    let mysql = kind_on(it, on);
    let sql = if mysql {
        "create table if not exists _quillo_later (id varchar(64) primary key, service varchar(255) not null, fn varchar(255) not null, \
         args text not null, tenant varchar(255) not null, rid varchar(64) not null, at bigint not null, tries bigint not null, error text)"
    } else {
        "create table if not exists _quillo_later (id text primary key, service text not null, fn text not null, \
         args text not null, tenant text not null, rid text not null, at bigint not null, tries bigint not null, error text)"
    };
    // MySQL and MariaDB commit an open transaction before `create table`, even
    // one that makes nothing, and the rollback then has nothing to undo
    // (FEEDBACK23.md, Q-182; branch feedback23-fixes): ask, and make it apart.
    if mysql {
        let made = "select 1 as n from information_schema.tables where table_schema = database() and table_name = '_quillo_later'";
        if matches!(query_on(it, on, vec![Value::str(made)]), Ok(Value::List(l)) if !l.is_empty()) {
            return true;
        }
        let Ok(b) = backend_on(it, on) else { return false };
        return apart(it, &b, sql.into(), Vec::new()).is_ok();
    }
    matches!(exec_on(it, on, vec![Value::str(sql)]), Ok(Value::Map(_)))
}

/// Whether Quillo's own table `table` is there on connection `on`, asked of the database's
/// catalog: a question that cannot fail for the table's not being there, so a program's
/// transaction on PostgreSQL, which gives up at any error, goes on; and nothing is made
/// (FEEDBACK56.md, Q-859, found in review; branch feedback56). PostgreSQL resolves the name as an
/// unqualified statement would, by its search path.
pub(crate) fn own_table_there(it: &mut Interp, on: Option<usize>, table: &str) -> Result<bool, String> {
    let b = backend_on(it, on)?;
    let q = match b.dialect() {
        crate::sql::Dialect::Sqlite => "select 1 as n from sqlite_master where type = 'table' and name = ?",
        crate::sql::Dialect::Postgres => "select 1 as n where to_regclass(?) is not null",
        crate::sql::Dialect::Mysql => "select 1 as n from information_schema.tables where table_schema = database() and table_name = ?",
    };
    match query_on(it, on, vec![Value::str(q), Value::str(table)]) {
        Ok(Value::List(l)) => Ok(!l.is_empty()),
        Ok(Value::Err(e, _, _)) => Err(e.display()),
        Ok(_) => Ok(false),
        Err(Ctrl::Error(e)) => Err(e.msg.clone()),
        Err(_) => Err("the question was stopped".into()),
    }
}

/// Makes one of Quillo's own tables `table` with `sql`. On a server's database on a connection of
/// its own, outside a program's transaction: MySQL and MariaDB commit an open one before a `create
/// table` (see `later_table`), and on PostgreSQL a `create table` that fails, for a role that may
/// not or for another maker at the same moment, gives up on it (second review). SQLite has one
/// connection, and makes it in place. One another maker made meanwhile is made (FEEDBACK56.md,
/// Q-859; branch feedback56).
pub(crate) fn own_table_make(it: &mut Interp, on: Option<usize>, table: &str, sql: &str) -> Result<(), String> {
    let b = backend_on(it, on)?;
    let made = match &*b {
        Backend::Sqlite(_) => match exec_on(it, on, vec![Value::str(sql)]) {
            Ok(Value::Err(e, _, _)) => Err(e.display()),
            Ok(_) => Ok(()),
            Err(Ctrl::Error(e)) => Err(e.msg.clone()),
            Err(_) => Err("the statement was stopped".into()),
        },
        _ => apart(it, &b, sql.into(), Vec::new()).map(|_| ()),
    };
    match made {
        Err(e) if own_table_there(it, on, table).unwrap_or(false) => {
            let _ = e;
            Ok(())
        }
        other => other,
    }
}

/// A statement on one of Quillo's tables, made the first time it is missing.
/// Not for a program's transaction: PostgreSQL gives up on one at the error.
fn on_own_table(it: &mut Interp, on: Option<usize>, table: &str, make: &str, args: Vec<Value>) -> bool {
    for first in [true, false] {
        match exec_on(it, on, args.clone()) {
            Ok(Value::Map(_)) => return true,
            Ok(Value::Err(e, _, _)) if first && e.display().contains(table) => {
                if !matches!(exec_on(it, on, vec![Value::str(make)]), Ok(Value::Map(_))) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    false
}

fn tenant_dbs(it: &Interp) -> bool {
    matches!(&*it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner), Some(DbSlot::PerTenant(_)))
}

/// Where a call made later is kept: the database the work is in, so that it
/// commits or rolls back with it, on any database and beside `db.system`
/// (FEEDBACK23.md, Q-185; branch feedback23-fixes). With neither, the system
/// database.
fn later_home(it: &mut Interp) -> Option<Option<usize>> {
    let system = system_on_for(it, true, true);
    let slot = it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    match slot {
        Some(DbSlot::One(_)) => Some(None),
        Some(DbSlot::PerTenant(_)) if it.tenant().is_some() => Some(None),
        _ => system,
    }
}

/// Where a program's calls are looked for, tenants' databases aside.
pub(crate) fn later_homes(it: &mut Interp) -> Vec<Option<usize>> {
    let mut homes: Vec<Option<usize>> = system_on(it, false).into_iter().collect();
    let one = matches!(&*it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner), Some(DbSlot::One(_)));
    if one && !homes.contains(&None) {
        homes.push(None);
    }
    homes
}

/// Notes in the system database that a tenant has calls: its database is not
/// otherwise looked at. It goes in ahead of the call, and outside any
/// transaction, so a call rolled back leaves a note that comes to nothing.
fn later_tenant_noted(it: &mut Interp, tenant: &str) -> bool {
    let Some(on) = system_on_for(it, true, true) else { return false };
    let d = system_dialect(it, on);
    let make = format!("create table if not exists _quillo_later_tenants (tenant {} primary key, made bigint not null, at bigint not null)", d.short(255));
    let sql = d.upsert("_quillo_later_tenants", &["tenant", "made", "at"], "tenant", &["made", "at"]);
    let now = now_ms();
    on_own_table(it, on, "_quillo_later_tenants", &make, vec![Value::str(&sql), Value::str(tenant), Value::Int(now), Value::Int(now)])
}

/// Keeps a call made later; false when there is no database to keep it in.
pub(crate) fn later_put(it: &mut Interp, c: &crate::service::Later) -> bool {
    let Some(on) = later_home(it) else { return false };
    if on.is_none() && tenant_dbs(it) && !later_tenant_noted(it, &c.tenant) {
        return false;
    }
    if !later_table(it, on) {
        return false;
    }
    let sql = "insert into _quillo_later (id, service, fn, args, tenant, rid, at, tries) values (?, ?, ?, ?, ?, ?, ?, ?)";
    let args = vec![
        Value::str(sql),
        Value::str(&c.id),
        Value::str(&c.service),
        Value::str(&c.f),
        Value::str(&c.args),
        Value::str(&c.tenant),
        Value::str(&c.rid),
        Value::Int(c.at),
        Value::Int(c.tries),
    ];
    matches!(exec_on(it, on, args), Ok(Value::Map(_)))
}

/// Calls made later that are due, on connection `on`.
pub(crate) fn later_due(it: &mut Interp, on: Option<usize>, now: i64, limit: usize) -> Vec<crate::service::Later> {
    let sql = format!("select id, service, fn, args, tenant, rid, at, tries from _quillo_later where at <= ? order by at limit {}", limit);
    let Ok(Value::List(rows)) = query_on(it, on, vec![Value::str(sql), Value::Int(now)]) else { return Vec::new() };
    let text = |r: &Map, k: &str| match r.get(k) {
        Some(Value::Str(s) | Value::Css(s)) => s.to_string(),
        _ => String::new(),
    };
    let int = |r: &Map, k: &str| match r.get(k) {
        Some(Value::Int(n)) => *n,
        _ => 0,
    };
    rows.iter()
        .filter_map(|r| match r {
            Value::Map(r) => Some(crate::service::Later {
                id: text(r, "id"),
                service: text(r, "service"),
                f: text(r, "fn"),
                args: text(r, "args"),
                tenant: text(r, "tenant"),
                rid: text(r, "rid"),
                at: int(r, "at"),
                tries: int(r, "tries"),
            }),
            _ => None,
        })
        .collect()
}

/// Takes a due call for this server (others may share the database): only
/// if it is still due at `was`; it is put off to `until` meanwhile.
pub(crate) fn later_take(it: &mut Interp, on: Option<usize>, id: &str, was: i64, until: i64) -> bool {
    let sql = "update _quillo_later set at = ? where id = ? and at = ?";
    match exec_on(it, on, vec![Value::str(sql), Value::Int(until), Value::str(id), Value::Int(was)]) {
        Ok(Value::Map(m)) => !matches!(m.get("changes"), Some(Value::Int(0))),
        _ => false,
    }
}

/// A call that got through: its row goes, and its answer is kept for a day
/// (FEEDBACK23.md, Q-188; branch feedback23-fixes), in a table of its own so
/// that `_quillo_later` stays as small as what is waiting.
pub(crate) fn later_done(it: &mut Interp, on: Option<usize>, id: &str, answer: &str) {
    let make = if kind_on(it, on) {
        "create table if not exists _quillo_later_done (id varchar(64) primary key, at bigint not null, answer longtext not null)"
    } else {
        "create table if not exists _quillo_later_done (id text primary key, at bigint not null, answer text not null)"
    };
    let now = now_ms();
    let sql = "insert into _quillo_later_done (id, at, answer) values (?, ?, ?)";
    on_own_table(it, on, "_quillo_later_done", make, vec![Value::str(sql), Value::str(id), Value::Int(now), Value::str(answer)]);
    if fastrand::u8(..) == 0 {
        let _ = exec_on(it, on, vec![Value::str("delete from _quillo_later_done where at < ?"), Value::Int(now - LATER_ANSWER_MS)]);
    }
    let _ = exec_on(it, on, vec![Value::str("delete from _quillo_later where id = ?"), Value::str(id)]);
}

pub(crate) fn later_again(it: &mut Interp, on: Option<usize>, id: &str, at: i64, tries: i64, why: &str) {
    let sql = "update _quillo_later set at = ?, tries = ?, error = ? where id = ?";
    let _ = exec_on(it, on, vec![Value::str(sql), Value::Int(at), Value::Int(tries), Value::str(why), Value::str(id)]);
}

/// A call given up on: its row stays, with why (FEEDBACK23.md, Q-184; branch
/// feedback23-fixes), so that a person can look, and send it again by setting
/// `at` and `tries` to 0.
pub(crate) fn later_failed(it: &mut Interp, on: Option<usize>, id: &str, why: &str) {
    later_again(it, on, id, LATER_NEVER, -1, why);
}

/// Tenants that may have calls due, and when each was last given one.
pub(crate) fn later_tenants(it: &mut Interp, now: i64, limit: usize) -> Vec<(String, i64)> {
    if !tenant_dbs(it) {
        return Vec::new();
    }
    let Some(on) = system_on(it, false) else { return Vec::new() };
    let sql = format!("select tenant, made from _quillo_later_tenants where at <= ? order by at limit {}", limit);
    let Ok(Value::List(rows)) = query_on(it, on, vec![Value::str(sql), Value::Int(now)]) else { return Vec::new() };
    rows.iter()
        .filter_map(|r| match r {
            Value::Map(r) => match (r.get("tenant"), r.get("made")) {
                (Some(Value::Str(t) | Value::Css(t)), Some(Value::Int(m))) => Some((t.to_string(), *m)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// When the calls waiting on `on` are next due: None if there are none, an
/// error if the database cannot say.
pub(crate) fn later_next(it: &mut Interp, on: Option<usize>) -> Result<Option<i64>, ()> {
    let sql = "select min(at) as at from _quillo_later where tries >= 0";
    match query_on(it, on, vec![Value::str(sql)]) {
        Ok(Value::List(rows)) => Ok(match rows.first() {
            Some(Value::Map(r)) => match r.get("at") {
                Some(Value::Int(at)) => Some(*at),
                _ => None,
            },
            _ => None,
        }),
        // Made in a transaction that rolled back.
        Ok(Value::Err(e, _, _)) if e.display().contains("_quillo_later") => Ok(None),
        _ => Err(()),
    }
}

/// After looking at a tenant: when to look again. With nothing waiting, soon
/// after a call was made, as it may be in a transaction not yet committed,
/// then less often, and after a while not at all.
pub(crate) fn later_tenant_seen(it: &mut Interp, tenant: &str, made: i64, next: Result<Option<i64>, ()>) {
    let Some(on) = system_on(it, false) else { return };
    let now = now_ms();
    let at = match next {
        Ok(Some(at)) => at,
        Ok(None) if now - made >= LATER_TENANT_MS => {
            let sql = "delete from _quillo_later_tenants where tenant = ? and made = ?";
            let _ = exec_on(it, on, vec![Value::str(sql), Value::str(tenant), Value::Int(made)]);
            return;
        }
        Ok(None) => now + (now - made).clamp(1000, 60_000),
        Err(()) => now + 60_000,
    };
    let sql = "update _quillo_later_tenants set at = ? where tenant = ? and made = ?";
    let _ = exec_on(it, on, vec![Value::str(sql), Value::Int(at), Value::str(tenant), Value::Int(made)]);
}

/// What became of call `id`: its tries and why it has not got through, or its
/// answer. Read apart, as a table not made yet must not end a transaction,
/// so a call made in a transaction shows once that has committed.
pub(crate) fn later_status(it: &mut Interp, id: &str) -> Option<(i64, Option<String>, Option<String>)> {
    let mut homes = later_homes(it);
    if tenant_dbs(it) && it.tenant().is_some() {
        homes.insert(0, None);
    }
    for on in homes {
        let Ok(b) = backend_on(it, on) else { continue };
        let waiting = apart(it, &b, "select tries, error from _quillo_later where id = ?".into(), vec![Value::str(id)]);
        if let Ok(Some(Value::Map(r))) = waiting.map(|mut rows| rows.pop()) {
            let tries = if let Some(Value::Int(n)) = r.get("tries") { *n } else { 0 };
            let error = match r.get("error") {
                Some(Value::Str(e) | Value::Css(e)) => Some(e.to_string()),
                _ => None,
            };
            return Some((tries, error, None));
        }
        let done = apart(it, &b, "select answer from _quillo_later_done where id = ?".into(), vec![Value::str(id)]);
        if let Ok(Some(Value::Map(r))) = done.map(|mut rows| rows.pop()) {
            if let Some(Value::Str(a) | Value::Css(a)) = r.get("answer") {
                return Some((0, None, Some(a.to_string())));
            }
        }
    }
    None
}

// ---- calls a service answered, shared by its copies (src/service.rs) ----------------------

/// What another copy of the service did with a call (FEEDBACK10.md, Q-073;
/// branch feedback10-fixes).
pub(crate) enum Claim {
    /// This copy runs it.
    Mine,
    /// Another copy answered it: the status and the body.
    Done(u16, String),
    /// Another copy is running it.
    Running,
}

fn calls_table(it: &mut Interp, on: Option<usize>) -> bool {
    let sql = if kind_on(it, on) {
        "create table if not exists _quillo_calls (id varchar(64) primary key, at bigint not null, status integer not null, answer text not null)"
    } else {
        "create table if not exists _quillo_calls (id text primary key, at bigint not null, status integer not null, answer text not null)"
    };
    matches!(exec_on(it, on, vec![Value::str(sql)]), Ok(Value::Map(_)))
}

/// Takes call `id` for this copy, unless a copy sharing the database has:
/// the database is where copies of a service behind a balancer, each with
/// its own memory, see what the others answered. None without a database.
pub(crate) fn call_claim(it: &mut Interp, id: &str, now_ms: i64, forget_before: i64) -> Option<Claim> {
    let on = system_on(it, false)?;
    if !calls_table(it, on) {
        return None;
    }
    // Now and then, what no copy remembers any longer.
    if fastrand::u8(..) == 0 {
        let _ = exec_on(it, on, vec![Value::str("delete from _quillo_calls where at < ?"), Value::Int(forget_before)]);
    }
    let sql = "insert into _quillo_calls (id, at, status, answer) values (?, ?, 0, '')";
    if matches!(exec_on(it, on, vec![Value::str(sql), Value::str(id), Value::Int(now_ms)]), Ok(Value::Map(_))) {
        return Some(Claim::Mine);
    }
    let rows = query_on(it, on, vec![Value::str("select status, answer, at from _quillo_calls where id = ?"), Value::str(id)]);
    match rows {
        Ok(Value::List(rows)) => match rows.first() {
            Some(Value::Map(r)) => match (r.get("status"), r.get("answer"), r.get("at")) {
                (Some(Value::Int(s)), Some(Value::Str(a) | Value::Css(a)), _) if *s > 0 => Some(Claim::Done(*s as u16, a.to_string())),
                // A copy that died running it left this, and it would be
                // refused for ever. Older than a signature can be, it is free
                // (FEEDBACK23.md, Q-186; branch feedback23-fixes).
                (_, _, Some(Value::Int(at))) if *at < forget_before => {
                    let sql = "update _quillo_calls set at = ? where id = ? and status = 0 and at = ?";
                    match exec_on(it, on, vec![Value::str(sql), Value::Int(now_ms), Value::str(id), Value::Int(*at)]) {
                        Ok(Value::Map(m)) if !matches!(m.get("changes"), Some(Value::Int(0))) => Some(Claim::Mine),
                        _ => Some(Claim::Running),
                    }
                }
                _ => Some(Claim::Running),
            },
            // Gone between the two (forgotten): this copy runs it.
            _ => Some(Claim::Mine),
        },
        _ => None,
    }
}

/// An MCP `requestState`'s id taken for its one use, in the table copies of a service share
/// (`_quillo_calls`): `Some(Ok(true))` taken now, `Some(Ok(false))` taken before, by this process
/// or another sharing the database; `Some(Err)` where its use cannot be kept (the table cannot be
/// made, the insert fails and finds no row), which the door takes as a refusal: closed, where
/// `call_claim` lets a call run. None without a database (FEEDBACK56.md, Part E, found in review;
/// branch feedback56).
pub(crate) fn state_claim(it: &mut Interp, id: &str, now_ms: i64, forget_before: i64) -> Option<Result<bool, String>> {
    let on = system_on(it, false)?;
    if !calls_table(it, on) {
        return Some(Err("the table _quillo_calls could not be made".into()));
    }
    if fastrand::u8(..) == 0 {
        let _ = exec_on(it, on, vec![Value::str("delete from _quillo_calls where at < ?"), Value::Int(forget_before)]);
    }
    let sql = "insert into _quillo_calls (id, at, status, answer) values (?, ?, 0, '')";
    let why = match exec_on(it, on, vec![Value::str(sql), Value::str(id), Value::Int(now_ms)]) {
        Ok(Value::Map(_)) => return Some(Ok(true)),
        Ok(Value::Err(e, _, _)) => e.display(),
        Ok(other) => other.repr(),
        Err(Ctrl::Error(e)) => e.msg.clone(),
        Err(_) => "the statement was stopped".into(),
    };
    match query_on(it, on, vec![Value::str("select status from _quillo_calls where id = ?"), Value::str(id)]) {
        Ok(Value::List(rows)) if !rows.is_empty() => Some(Ok(false)),
        _ => Some(Err(format!("its id could not be kept in _quillo_calls: {}", why))),
    }
}

/// The answer to a call this copy claimed; one that did not finish is let
/// go, to be sent again (FEEDBACK23.md, Q-184; branch feedback23-fixes).
pub(crate) fn call_done(it: &mut Interp, id: &str, status: u16, answer: &str) {
    let Some(on) = system_on(it, false) else { return };
    if status != 200 {
        let _ = exec_on(it, on, vec![Value::str("delete from _quillo_calls where id = ?"), Value::str(id)]);
    } else {
        let sql = "update _quillo_calls set status = ?, answer = ? where id = ?";
        let _ = exec_on(it, on, vec![Value::str(sql), Value::Int(status as i64), Value::str(answer), Value::str(id)]);
    }
}

fn select(it: &mut Interp, on: Option<usize>, sql: String, params: Vec<Value>, limit: Option<usize>) -> Result<Vec<Value>, String> {
    let b = backend_on(it, on)?;
    let scan = crate::sql::scan(b.dialect(), &sql);
    select_in(it, on, b, &scan, sql, params, limit)
}

/// `select` on a database already found, its SQL read: with `in (?)` given a list, as the SQL
/// with its items' placeholders (`lists_given`; FEEDBACK114.md, Q-1814; branch feedback114). One
/// test of the statement as read for every other call, with `select_read` as it was: the test
/// inside it cost every read 60 instructions (measured, 900,000 statements).
#[inline]
fn select_in(it: &mut Interp, on: Option<usize>, b: Arc<Backend>, scan: &crate::sql::Scan, sql: String, params: Vec<Value>, limit: Option<usize>) -> Result<Vec<Value>, String> {
    if scan.has_lists() {
        if let Some((read, text, values)) = lists_given(scan, &params)? {
            return select_read(it, on, b, &read, text, values, limit);
        }
    }
    select_read(it, on, b, scan, sql, params, limit)
}

/// `select_in`, of the statement as the database is given it.
fn select_read(
    it: &mut Interp,
    on: Option<usize>,
    b: Arc<Backend>,
    scan: &crate::sql::Scan,
    sql: String,
    params: Vec<Value>,
    limit: Option<usize>,
) -> Result<Vec<Value>, String> {
    if it.writes_noted() && !only_reads(scan) && it.no_writes("SQL that writes", 0).is_err() {
        return Err(crate::interp::PREFETCH_REFUSED.into());
    }
    // In a tool's call that may ask: a statement that writes, or calls a function its database
    // does not ship (`select archive_old()`, which may write), is a change a question after it is
    // refused for; and it goes to the primary (FEEDBACK56.md, Part E, found in review; branch
    // feedback56).
    if it.asking.is_some() && (!only_reads(scan) || crate::sql::foreign_call(&sql).is_some()) {
        it.wrote_req = Some(crate::httpd::request_number());
        crate::mcp::wrote_db(it);
    }
    let params = given_values(scan, params)?;
    // Refused before a replica would take it (found in review).
    session_change(it, &b, scan, &params)?;
    let alone = isolated(it, &b, scan);
    // A read to look at, that is not one (`select nextval('s')`, a function that writes): a `live`
    // run through it gave two pages one ticket (FEEDBACK55.md, Q-888; branch feedback55).
    if it.in_run && (alone || !only_reads(scan) || calls_own_on_mysql(it, &b, scan)) {
        it.acted = true;
    }
    // Timed for /_quillo/health/queries (branch query-stats).
    let started = std::time::Instant::now();
    // A read, to a replica: if it fails there, the primary answers (and the
    // replica is left out for ten seconds). One the replica refused as a write (a function
    // that writes, which its words did not show) goes to the primary, and the replica stays in
    // use (FEEDBACK55.md, Q-750; branch feedback55).
    let replica = if alone { None } else { reader(it, &b, scan) };
    if let Some((reps, i)) = replica.filter(|_| !calls_own_on_mysql(it, &b, scan)) {
        let r = reps.list[i].clone();
        let (q, p) = (sql.clone(), params.clone());
        match pooled_run(it, &r, move |c| c.query(&q, &p, limit)) {
            Ok(rows) => {
                crate::querystats::record(&sql, started.elapsed().as_secs_f64() * 1000.0, true);
                announce(it, scan, on);
                return Ok(rows);
            }
            Err(e) if read_only_refusal(&e) => {}
            Err(e) => {
                eprintln!("quillo: a read replica failed ({}); reading from the primary", e);
                reps.down.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[i] = Some(std::time::Instant::now() + std::time::Duration::from_secs(10));
            }
        }
    }
    if !only_reads(scan) {
        it.wrote_req = Some(crate::httpd::request_number());
    }
    let change = catalog_changing(it, &b, scan);
    let res = match &*b {
        // As `db.exec`'s (FEEDBACK49.md, Q-603; branch feedback86-89).
        Backend::Sqlite(m) => sqlite_released(it, m, |c| tx_gone(&b, c).and_then(|_| rows(c, &sql, &params, limit, b.is_raw()))),
        _ => {
            let sql = sql.clone();
            if alone { isolated_run(it, &b, move |c| c.query(&sql, &params, limit)) } else { server_query(it, &b, Some(scan), sql, params, limit) }
        }
    };
    crate::querystats::record(&sql, started.elapsed().as_secs_f64() * 1000.0, res.is_ok());
    // A schema's statement sent as a query (`db.query("create view ...")`) too (the review of Q-1060's
    // first fix; branch feedback86-89).
    drop(change);
    if res.is_ok() {
        announce(it, scan, on);
    }
    res
}

/// On MySQL, whether a read calls a function of the database's own, which may write and so is
/// the primary's: looked up once a name in `information_schema.routines`, as PostgreSQL's are
/// in `pg_proc` (`isolated`). One that cannot be looked up is taken for one (FEEDBACK55.md,
/// Q-750; found in review, branch feedback55).
fn calls_own_on_mysql(it: &mut Interp, b: &Arc<Backend>, scan: &crate::sql::Scan) -> bool {
    b.is_mysql() && !scan.calls.is_empty() && calls_own(it, b, scan)
}

/// A replica's refusal of a statement that writes: PostgreSQL's 25006 (a read-only transaction,
/// as a standby's are) or its "recovery is in progress", MySQL's 1290 (`--read-only`), 1792 (a
/// read-only transaction) and 1836 (read-only mode). The statement is the primary's, not the
/// replica down (FEEDBACK55.md, Q-750; branch feedback55).
fn read_only_refusal(e: &str) -> bool {
    // MySQL's codes at the end, as its errors are said now (FEEDBACK108.md, Q-1669; branch
    // feedback107-109), and at the head, as the driver said them.
    e.ends_with("[25006]")
        || (e.ends_with("[55000]") && e.contains("recovery"))
        || [", 1290]", ", 1792]", ", 1836]"].iter().any(|c| e.ends_with(c))
        || ["ERROR 1290 ", "ERROR 1792 ", "ERROR 1836 ", "(1290)", "(1792)", "(1836)"].iter().any(|c| e.contains(c))
}

/// `db.query(sql, ...params)`: every row, as maps from column to value.
pub(crate) fn query(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    query_as(it, args, line, None, false)
}

/// `db.one(sql, ...params)`: the first row, or null.
pub(crate) fn one(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    query_as(it, args, line, Some(1), false)
}

/// `db.query`, or `db.one` (`limit` 1), or Quillo's own (`own`).
fn query_as(it: &mut Interp, args: Vec<Value>, line: u32, limit: Option<usize>, own: bool) -> R {
    let on = take_on(it);
    let f = if limit.is_some() { "db.one" } else { "db.query" };
    let sql = sql_arg_arc(&args, f, line)?;
    let b = match backend_on(it, on) {
        Ok(b) => b,
        Err(e) => return Ok(db_err(e)),
    };
    let _own = own.then(OwnSql::enter);
    if own {
        if let Some(o) = own_tables::mode(&b) {
            let rows = own_routed(it, &b, &o, &sql, args[1..].to_vec(), true);
            return Ok(match (rows, limit) {
                (Ok(Value::List(l)), Some(_)) => l.first().cloned().unwrap_or(Value::Nil),
                (Ok(v), _) => v,
                (Err(e), _) => db_err(e),
            });
        }
    }
    if let Some(e) = (!own).then(|| own_tables_refused(it, on, &b, &sql)).flatten() {
        return Ok(db_err(e));
    }
    let scan = scan_cached(it, b.dialect(), &sql);
    if scan.is_empty() {
        return Ok(db_err(NO_STATEMENT));
    }
    no_tx_control(&scan, f, line)?;
    if !own {
        no_commit_inside(it, &b, &scan, f, line)?;
    }
    let rows = select_in(it, on, b, &scan, sql.to_string(), args[1..].to_vec(), limit);
    // Stopped at `--max-memory` as its rows were read: the request's stop (FEEDBACK71.md, Q-977;
    // branch security).
    if matches!(&rows, Err(e) if e == ROWS_OVER) {
        return Err(crate::httpd::OverMemory.at(line));
    }
    if let Err(e) = &rows {
        if crate::httpd::is_compute_stop(e) {
            return fail(line, e.clone());
        }
    }
    if !own {
        committed_inside(&rows, &scan, f, line)?;
    }
    Ok(match limit {
        Some(_) => rows.map(|r| r.into_iter().next().unwrap_or(Value::Nil)).unwrap_or_else(db_err),
        None => rows.map(Value::list).unwrap_or_else(db_err),
    })
}

/// `db.transaction(() => { ... })`: commits if the function returns normally,
/// rolls back if it fails, returns an error value, or replies early.
/// Transactions nest (as savepoints). `db.transaction({ isolation, retries },
/// f)` sets the isolation level and runs `f` again on a conflict (see `txn`).
fn transaction(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let on = take_on(it);
    let (opts, f) = match args.as_slice() {
        [f @ (Value::Func(_) | Value::Builtin(..))] => (crate::txn::Options::default(), f.clone()),
        [o @ Value::Map(_), f @ (Value::Func(_) | Value::Builtin(..))] => (crate::txn::options(o, "db.transaction", line)?, f.clone()),
        _ => {
            let got = args.last().map_or("nothing", |v| v.type_name());
            return fail(line, format!("`db.transaction` expects a function (after its options, if any), got {}", got));
        }
    };
    if let Err(e) = program_conn(it, on) {
        return Ok(db_err(e));
    }
    crate::txn::run(it, on, &opts, line, &mut |it| it.call(&f, Vec::new(), line))
}

/// What `body` gave, or the first error a statement in it dropped: a transaction is never
/// committed past a failure no one took (FEEDBACK27.md, Q-332; branch feedback27-35-fixes).
fn caught(it: &mut Interp, body: &mut dyn FnMut(&mut Interp) -> R) -> R {
    let outer = it.dropped.take();
    it.catching_drops += 1;
    // Both put back after a panic in the body too, which the transaction re-raises: they had
    // stayed raised, and the outer failure lost (FEEDBACK56.md, found in review; branch feedback56).
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(it)));
    it.catching_drops -= 1;
    let dropped = std::mem::replace(&mut it.dropped, outer);
    let r = r.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    match (r, dropped) {
        (Ok(v), Some(e)) if !matches!(v, Value::Err(..)) => Ok(e),
        (r, _) => r,
    }
}

/// What a statement in a transaction SQLite ended is told.
const TX_GONE: &str = "the database ended this transaction after an error, and rolled back all it held, so nothing more runs in it";

thread_local! {
    /// The SQLite databases with a transaction of `db.transaction`'s open on this thread (no
    /// other request runs on it meanwhile: see `Interp::unlocked`).
    static IN_TX: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A statement inside a transaction SQLite has ended by itself: refused, where it was
/// committed on its own (FEEDBACK49.md, Q-591; branch main). Only on the database whose
/// transaction it is: another's statements, the system database's among them, run as ever
/// (found in review).
fn tx_gone(b: &Arc<Backend>, c: &Connection) -> Result<(), String> {
    let mine = Arc::as_ptr(b) as usize;
    if c.is_autocommit() && IN_TX.with(|t| t.borrow().contains(&mine)) {
        return Err(TX_GONE.to_string());
    }
    Ok(())
}

/// SQLite's `query_only` while a read-only transaction runs, put back as it was when dropped
/// (FEEDBACK56.md, Q-858, found in review; branch feedback56).
struct QueryOnly<'a> {
    conn: &'a Mutex<Connection>,
    was: i64,
}

impl Drop for QueryOnly<'_> {
    fn drop(&mut self) {
        let c = self.conn.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // Quillo's own setting, whatever file's code the transaction is (`authorize`).
        let _own = OwnSql::enter();
        let _ = c.execute_batch(&format!("pragma query_only = {}", if self.was != 0 { 1 } else { 0 }));
    }
}

/// One try of a transaction on connection `on`: what `body` gave (or the
/// error that ended it), and whether the database gave up on it because of
/// another transaction (then it is worth another try; told only for the
/// outermost transaction, the one that can be tried again).
pub(crate) fn attempt(
    it: &mut Interp,
    on: Option<usize>,
    opts: &crate::txn::Options,
    line: u32,
    body: &mut dyn FnMut(&mut Interp) -> R,
) -> (R, bool) {
    let b = match backend_on(it, on) {
        Ok(b) => b,
        Err(e) => return (Ok(db_err(e)), false),
    };
    // What a panic in an earlier one left is not of this one.
    if it.tx_depth == 0 {
        it.tx_on.clear();
    }
    let open = it.tx_on.len();
    pin_at(it, on, &b);
    let r = attempt_on(it, b, opts, line, body);
    it.tx_on.truncate(open);
    r
}

fn attempt_on(it: &mut Interp, b: Arc<Backend>, opts: &crate::txn::Options, line: u32, body: &mut dyn FnMut(&mut Interp) -> R) -> (R, bool) {
    let ok = |r: &R| matches!(r, Ok(v) if !matches!(v, Value::Err(..)));
    let nested_isolation = || fail(line, "a transaction inside another cannot change its isolation: give it to the outermost one");
    // A read-only transaction is the outermost: one inside another would end with it, and leave
    // the rest of that one able to write, or not (FEEDBACK56.md, Q-858; branch feedback56).
    let nested_read_only = || fail(line, "a read-only transaction cannot be inside another");
    match &*b {
        Backend::Sqlite(m) => {
            let outermost = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_autocommit();
            if !outermost && opts.isolation.is_some() {
                return (nested_isolation(), false);
            }
            if !outermost && opts.read_only {
                return (nested_read_only(), false);
            }
            // With options, the outermost takes the write lock at once.
            let immediate = outermost && opts.given;
            let run = |sql: &str| m.lock().unwrap_or_else(std::sync::PoisonError::into_inner).execute_batch(sql);
            let busy = |e: &rusqlite::Error| e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy);
            // Its beginning waits for another's write lock in place, as before (FEEDBACK49.md,
            // Q-603; branch feedback86-89).
            if let Err(e) = in_place(|| run(if immediate { "begin immediate" } else { "savepoint quillo_tx" })) {
                return (Ok(db_err(&e)), immediate && busy(&e));
            }
            // SQLite's read-only transaction: the connection refuses every change while it runs.
            // Nothing else runs on it meanwhile (a transaction holds it, see `IN_TX`). What it
            // was is put back as the body ends, whatever ended it, a panic too (FEEDBACK56.md,
            // Q-858, found in review; branch feedback56).
            // A panic as it begins, before the body's below, rolls it back as that one does: the
            // savepoint was left open, and every later transaction nested in it, a read-only one
            // refused (FEEDBACK56.md, found in review; branch feedback56).
            let begun = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                faulted(fault());
                if !opts.read_only {
                    return Ok(None);
                }
                let was = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner).query_row("pragma query_only", [], |row| row.get::<_, i64>(0));
                // Quillo's own setting, as a taken file's `pragma query_only = on` is refused
                // (`authorize`; FEEDBACK83.md, Q-1300; branch feedback82-85).
                let _own = OwnSql::enter();
                was.and_then(|was| run("pragma query_only = on").map(|()| Some(QueryOnly { conn: m, was })))
            }));
            let query_only = match begun {
                Ok(Ok(q)) => q,
                Ok(Err(e)) => {
                    let _ = run(if immediate { "rollback" } else { "rollback to quillo_tx; release quillo_tx" });
                    return (Ok(db_err(&e)), false);
                }
                Err(panic) => {
                    let _ = run(if immediate { "rollback" } else { "rollback to quillo_tx; release quillo_tx" });
                    std::panic::resume_unwind(panic);
                }
            };
            let mark = tx_begin(it);
            it.sqlite_tx += 1;
            let mine = Arc::as_ptr(&b) as usize;
            IN_TX.with(|t| t.borrow_mut().push(mine));
            crate::httpd::hold_in_place(true);
            // A panic in the body (a bug of Quillo's, which the server answers 500 and lives on):
            // what the transaction raised is lowered and what it held rolled back, so the shared
            // connection is not left in a savepoint every later write lands in, uncommitted, nor
            // refusing writes (FEEDBACK56.md, Q-858, found in review; branch feedback56).
            let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| caught(it, body))) {
                Ok(r) => r,
                Err(panic) => {
                    crate::httpd::hold_in_place(false);
                    drop(query_only);
                    IN_TX.with(|t| {
                        let mut t = t.borrow_mut();
                        if let Some(i) = t.iter().rposition(|p| *p == mine) {
                            t.remove(i);
                        }
                    });
                    it.sqlite_tx -= 1;
                    let _ = run(if immediate { "rollback" } else { "rollback to quillo_tx; release quillo_tx" });
                    tx_end(it, mark, false);
                    std::panic::resume_unwind(panic);
                }
            };
            crate::httpd::hold_in_place(false);
            drop(query_only);
            IN_TX.with(|t| {
                let mut t = t.borrow_mut();
                if let Some(i) = t.iter().rposition(|p| *p == mine) {
                    t.remove(i);
                }
            });
            it.sqlite_tx -= 1;
            // SQLite ended it itself (a full disk, an I/O error) and rolled back all it held:
            // the release would fail, and what ran after the error was committed by itself
            // (FEEDBACK49.md, Q-591; branch main). Nothing more ran in it (`tx_gone`).
            if m.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_autocommit() {
                tx_end(it, mark, false);
                let why = match &r {
                    Ok(Value::Err(e, ..)) => format!(": {}", e.display().trim_start_matches("db: ")),
                    _ => String::new(),
                };
                return (Ok(db_err(format!("{}{}", TX_GONE, why))), false);
            }
            let commit = ok(&r);
            let end = match (commit, immediate) {
                (true, true) => "commit",
                (false, true) => "rollback",
                (true, false) => "release quillo_tx",
                (false, false) => "rollback to quillo_tx; release quillo_tx",
            };
            // Its commit waits for another's lock in place, as its beginning does: the hold on
            // other requests is let go by now, and a commit given up at once failed against a
            // reader in 0.02 s (FEEDBACK49.md, Q-603, found in review; branch feedback86-89).
            let ended = in_place(|| run(end));
            // The outermost `release` is a commit, and one that fails leaves the transaction
            // open, as `commit` does (FEEDBACK16.md, Q-108; branch feedback20-fixes).
            if ended.is_err() && outermost && commit {
                let _ = run("rollback");
            }
            tx_end(it, mark, commit && ended.is_ok());
            match ended {
                Err(e) if commit => {
                    let again = immediate && busy(&e);
                    (Ok(db_err(e)), again)
                }
                _ => (r, false),
            }
        }
        _ => {
            let pool = &*b;
            // Keep one connection for this request until the outermost
            // transaction ends.
            let pinned = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|t| Arc::ptr_eq(&t.backend, &b));
            if pinned && opts.isolation.is_some() {
                return (nested_isolation(), false);
            }
            if pinned && opts.read_only {
                return (nested_read_only(), false);
            }
            // On a database whose code uses a session's state, a transaction begins on a session
            // set back, whoever had its connection last (FEEDBACK75.md, Q-1060; branch
            // feedback86-89). Asked before a connection is pinned. Sent before the `begin`, apart:
            // in one query string with it, `discard sequences` took the transaction's snapshot
            // before the `begin`'s isolation level, which PostgreSQL refused (tests/isolation.rs).
            let known = if pinned { Some(false) } else { b.uses_session() };
            let me = owner_now();
            if !pinned {
                let mut c = match checkout_for_tx(it, &b) {
                    Ok(c) => c,
                    Err(e) => return (Ok(db_err(e)), false),
                };
                c.watch_conflicts(true);
                it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(TxConn { backend: b.clone(), conn: Some(c), depth: 0, catalog: None });
            }
            let depth = {
                let mut g = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let tx = g.iter_mut().find(|t| Arc::ptr_eq(&t.backend, &b)).expect("pinned");
                tx.depth += 1;
                tx.depth
            };
            let begin = if depth == 1 { b.dialect().begin(opts.isolation, opts.read_only) } else { format!("savepoint quillo_tx_{}", depth) };

            // A panic as it begins or in the body: the transaction is rolled back and its
            // connection let go, not left pinned to this program with a transaction open
            // (FEEDBACK56.md, Q-858, found in review; branch feedback56). The begin was outside
            // the catch: one that panicked left the connection pinned, and every later
            // transaction on it nested, a read-only one refused (found in review).
            let mut mark = None;
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut started = { let (begin, b2) = (begin.clone(), b.clone()); pooled_run(it, &b, move |c| b2.begin(c, known, me, &begin)) };
                // A pooled connection the server ended while it sat idle (a restart, a failover)
                // fails its first statement: nothing has run, so another is taken and the
                // transaction begun on it, where the program was given "internal error"
                // (FEEDBACK49.md, Q-601; branch main).
                // As many as the pool holds, each perhaps ended, and two more: three gave up while
                // dead idle ones were left, and with eight the first two transactions failed (found
                // in review).
                let most = b.idle_most() + 2;
                let mut tries = 0;
                while depth == 1 && tries < most && started.as_ref().err().is_some_and(|e| kind_of(e) == Some("connection")) {
                    tries += 1;
                    let dead = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut().find(|t| Arc::ptr_eq(&t.backend, &b)).and_then(|t| t.conn.take());
                    if let Some(d) = dead {
                        b.discard(d);
                    }
                    match checkout_for_tx(it, &b) {
                        Ok(mut c) => {
                            c.watch_conflicts(true);
                            if let Some(t) = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut().find(|t| Arc::ptr_eq(&t.backend, &b)) {
                                t.conn = Some(c);
                            }
                        }
                        Err(e) => {
                            started = Err(e);
                            break;
                        }
                    }
                    let (begin, b2) = (begin.clone(), b.clone());
                    started = pooled_run(it, &b, move |c| b2.begin(c, known, me, &begin));
                }
                mark = Some(tx_begin(it));
                match started {
                    Ok(()) => caught(it, body),
                    Err(e) => Ok(db_err(e)),
                }
            }));
            let r = match ran {
                Ok(r) => r,
                Err(panic) => {
                    // Lowered first, so that a panic in the rollback leaves nothing raised; and
                    // rolled back only on a connection the transaction still has: a call that
                    // panicked closed its own (`Taken`), and its transaction with it, where one
                    // was checked out to roll back nothing, waiting up to 30 s for it
                    // (FEEDBACK56.md, found in review; branch feedback56).
                    if let Some(mark) = mark {
                        tx_end(it, mark, false);
                    }
                    let (done, held) = {
                        let mut g = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        match g.iter().position(|t| Arc::ptr_eq(&t.backend, &b)) {
                            Some(i) => {
                                g[i].depth -= 1;
                                let held = g[i].conn.is_some();
                                ((g[i].depth == 0).then(|| g.remove(i)), held)
                            }
                            None => (None, false),
                        }
                    };
                    match done {
                        Some(TxConn { conn: Some(c), .. }) => close_after(it, Taken { b: pool, conn: Some(c) }, vec!["rollback".into()]),
                        None if held => {
                            let end = format!("rollback to savepoint quillo_tx_{d}; release savepoint quillo_tx_{d}", d = depth);
                            let _ = pooled_run(it, &b, move |c| c.batch(&end));
                        }
                        _ => {}
                    }
                    std::panic::resume_unwind(panic);
                }
            };
            let mark = mark.expect("begun");
            let conflicted = |it: &Interp| {
                let g = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                g.iter().find(|t| Arc::ptr_eq(&t.backend, &b)).and_then(|t| t.conn.as_ref()).map_or(false, |c| c.conflicted())
            };
            // A statement failed because of another transaction: this one
            // is over, whatever the function made of the error.
            let lost = depth == 1 && conflicted(it);
            let commit = ok(&r) && !lost;
            // PostgreSQL's connection is reset as the outermost ends, in the same round trip:
            // what a function of the program's or a `do` block set in it (`set_config(...,
            // false)`, `pg_temp`) cannot all be read beforehand (FEEDBACK55.md, Q-708; branch
            // feedback55).
            let reset = b.after_tx();
            let end = match (commit, depth == 1) {
                (true, true) => format!("commit{}", reset),
                (false, true) => format!("rollback{}", reset),
                (true, false) => format!("release savepoint quillo_tx_{}", depth),
                (false, false) => format!("rollback to savepoint quillo_tx_{d}; release savepoint quillo_tx_{d}", d = depth),
            };
            let ended = pooled_run(it, &b, move |c| c.batch(&end));
            // The commit itself can fail so (a serializable transaction's often does).
            let lost = lost || (depth == 1 && conflicted(it));
            tx_end(it, mark, commit && ended.is_ok());
            let done = {
                let mut g = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let i = g.iter().position(|t| Arc::ptr_eq(&t.backend, &b)).expect("pinned");
                g[i].depth -= 1;
                if g[i].depth == 0 {
                    Some(g.remove(i))
                } else {
                    None
                }
            };
            // What it made is seen by others from its commit on: checked again as `done` goes
            // (its `catalog`; the review of Q-1060's first fix; branch feedback86-89).
            if let Some(TxConn { conn: Some(mut c), .. }) = done {
                c.watch_conflicts(false);
                // Reset with its end, or now where that failed; closed where that fails too.
                if reset.is_empty() || ended.is_ok() || c.reset() {
                    pool.give_back(c);
                } else {
                    pool.discard(c);
                }
            }
            match ended {
                Err(e) if commit => (Ok(db_err(e)), lost),
                _ if lost && ok(&r) => (Ok(crate::txn::gave_up()), true),
                _ => (r, lost),
            }
        }
    }
}

// ---- shards -------------------------------------------------------------------------------

/// `db.shards([target, ...])`: data split over several databases by a key
/// (a customer's id, say): `.on(key)` is the shard for a key (a connection,
/// as `db.connect` gives), `.all(sql, ...)` asks every shard and puts the
/// rows together, `.migrate()` brings each up to date. Keys are spread by
/// jump consistent hashing, so a shard added later takes its share of keys
/// from each of the others, and moves no other key.
fn shards(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let Some(Value::List(targets)) = args.first() else {
        return fail(line, "`db.shards` expects a list of paths or database URLs, one per shard");
    };
    if targets.is_empty() {
        return fail(line, "`db.shards` needs one shard at least");
    }
    let mut list = Vec::new();
    for t in targets.iter() {
        if let Value::Str(s) | Value::Css(s) = t {
            if s.contains("{tenant}") {
                return fail(line, "a shard is one database: no {tenant} in it");
            }
        }
        match db_connect(it, vec![t.clone()], line)? {
            Value::Map(m) => match m.get(CONN_KEY) {
                Some(Value::Int(i)) => list.push(*i as usize),
                _ => return fail(line, "`db.shards`: not a connection"),
            },
            err => return Ok(err),
        }
    }
    let n = list.len();
    let at = {
        let mut conns = it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let label = format!("shards{}", conns.len());
        conns.push((label, DbSlot::Shards(Arc::new(list))));
        conns.len() - 1
    };
    // Its shards' connections are judged each as its statements run (`conn_ok`).
    opened_as(it, at, None, None);
    let mut m = Map::new();
    m.insert(CONN_KEY.into(), Value::Int(at as i64));
    // Each bound to the shards, as a connection's are (FEEDBACK109.md, Q-1710; branch
    // feedback107-109).
    for b in bound_members(at, &SHARDS_MEMBERS) {
        m.insert(b.def.0.trim_start_matches("db.").into(), Value::Builtin(&b.def));
    }
    m.insert("count".into(), Value::Int(n as i64));
    Ok(Value::map(m))
}

fn shard_list(it: &mut Interp, f: &str, line: u32) -> Result<Arc<Vec<usize>>, Ctrl> {
    let on = take_on(it);
    match slot_on(it, on) {
        Some(DbSlot::Shards(list)) => Ok(list),
        _ => fail(line, format!("`{}` is a function of shards (`db.shards([...])`)", f)),
    }
}

/// Which of `n` shards a key goes to: FNV-1a of its text, then jump
/// consistent hashing (Lamping and Veach), the same on every server.
pub fn shard_of(key: &Value, n: usize) -> usize {
    let text = key.display();
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let (mut b, mut j): (i64, i64) = (-1, 0);
    while j < n as i64 {
        b = j;
        h = h.wrapping_mul(2862933555777941757).wrapping_add(1);
        j = ((b + 1) as f64 * ((1u64 << 31) as f64 / ((h >> 33) + 1) as f64)) as i64;
    }
    b as usize
}

/// `shards.on(key)`: the shard a key's data is on.
fn shard_on(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let list = shard_list(it, "on", line)?;
    match args.first() {
        None | Some(Value::Nil) => fail(line, "`.on(key)` needs a key: what the data is split by"),
        Some(k) => Ok(connection(list[shard_of(k, list.len())])),
    }
}

/// `shards.all(sql, ...params)`: the rows every shard gives, together.
fn shard_all(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let list = shard_list(it, "all", line)?;
    let sql = sql_arg(&args, "all", line)?;
    // The program's statement, judged as `db.query`'s is, as each shard's database reads it, before
    // any shard runs it: it was not, and a kit confirmed to write the program's database read
    // `_quillo_mine` through its shards and renamed its own table into `_quillo_kk`, a name SQLite's
    // authorizer does not show (FEEDBACK83.md, Q-1300, found by the coverage tests of 0038a97;
    // branch feedback82-85). Each shard's connection has the authorizer, as every one SQLite opens
    // under a hold has (`connect`). One look at the hold where none is.
    if crate::confirm::held() {
        for (k, i) in list.iter().enumerate() {
            // A shard's connection's failure, said with its number as a shard's failure is below:
            // a held run's said none (FEEDBACK83.md, Q-1300, found by the coverage tests of
            // 3117dea; branch feedback82-85). The statement's refusal is the statement's.
            let refused = match backend_on(it, Some(*i)).and_then(|b| conn_ok(it, Some(*i)).map(|_| b)) {
                Ok(b) => own_tables_refused(it, Some(*i), &b, &sql),
                Err(e) => return Ok(db_err(format!("shard {}: {}", k + 1, e))),
            };
            if let Some(e) = refused {
                return Ok(db_err(e));
            }
        }
    }
    let mut rows = Vec::new();
    for (k, i) in list.iter().enumerate() {
        match select(it, Some(*i), sql.clone(), args[1..].to_vec(), None) {
            Ok(r) => rows.extend(r),
            Err(e) => return Ok(db_err(format!("shard {}: {}", k + 1, e))),
        }
    }
    Ok(Value::list(rows))
}

// ---- one transaction over several databases ----------------------------------------------

/// A database taking part in `db.atomic`.
struct Part {
    b: Arc<Backend>,
    /// How it prepares, commits and rolls its part back (`dialect.rs`).
    kind: Dialect,
    prepared: bool,
    /// Its transaction's id: the whole's, and its number (two databases on
    /// one server share the server's ids).
    gid: String,
}

/// How old a transaction prepared and not finished must be for recovery to
/// finish it (a younger one may still be finishing).
const IN_DOUBT_AFTER_MS: i64 = 60_000;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A statement on a database, on a connection of its own (not a request's
/// transaction's): for the decisions of `db.atomic`, and for recovery.
fn apart(it: &mut Interp, b: &Arc<Backend>, sql: String, params: Vec<Value>) -> Result<Vec<Value>, String> {
    match &**b {
        Backend::Sqlite(m) => {
            let c = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let _own = OwnSql::enter();
            if sql.trim_start().to_ascii_lowercase().starts_with("select") {
                rows(&c, &sql, &params, None, true)
            } else {
                let mut stmt = c.prepare(&sql).map_err(|e| e.to_string())?;
                bind(&mut stmt, &sql, &params)?;
                stmt.raw_execute().map_err(|e| e.to_string())?;
                Ok(Vec::new())
            }
        }
        _ => {
            let b = b.clone();
            // Quillo's own table, on a database a role holds them in: as that role (`own_tables`).
            let own = if sql.to_ascii_lowercase().contains("_quillo_") { own_tables::mode(&b) } else { None };
            it.unlocked(move || {
                let mut c = b.checkout_nested()?;
                if let Err(e) = b.set_back_if_used(&mut c) {
                    b.discard(c);
                    return Err(e);
                }
                if let Some(o) = own {
                    let rows = sql.trim_start().to_ascii_lowercase().starts_with("select");
                    let (call, p) = own_tables::call(&o, &sql, &params, rows);
                    let r = c.query(&call, &p, None).map(|got| match own_tables::result(&o, got, rows) {
                        Value::List(l) if rows => l.to_vec(),
                        _ => Vec::new(),
                    });
                    b.give_back(c);
                    return r;
                }
                let lower = sql.trim_start().to_ascii_lowercase();
                let r = if lower.starts_with("select") || lower.starts_with("xa recover") {
                    c.query(&sql, &params, None)
                } else if params.is_empty() {
                    c.batch(&sql).map(|_| Vec::new())
                } else {
                    c.exec(&sql, &params).map(|_| Vec::new())
                };
                b.give_back(c);
                r
            })
        }
    }
}

/// The system database's backend, for `db.atomic`'s decisions.
fn system_backend(it: &mut Interp) -> Result<Arc<Backend>, String> {
    match system_on(it, true) {
        Some(on) => backend_on(it, on),
        None => backend(it),
    }
}

fn decisions_table(it: &mut Interp, b: &Arc<Backend>) -> Result<(), String> {
    let d = b.dialect();
    let sql = format!("create table if not exists _quillo_atomic (gid {} primary key, decision {} not null, at bigint not null)", d.short(64), d.short(8));
    apart(it, b, sql, Vec::new()).map(|_| ())
}

/// Records what became of a transaction, unless it was decided already: the
/// first to record it (the transaction, or recovery) decides it.
fn decide(it: &mut Interp, sys: &Arc<Backend>, gid: &str, decision: &str) -> Result<(), String> {
    apart(it, sys, "insert into _quillo_atomic (gid, decision, at) values (?, ?, ?)".into(), vec![Value::str(gid), Value::str(decision), Value::Int(now_ms())])
        .map(|_| ())
}

fn decided(it: &mut Interp, sys: &Arc<Backend>, gid: &str) -> Option<String> {
    let rows = apart(it, sys, "select decision from _quillo_atomic where gid = ?".into(), vec![Value::str(gid)]).ok()?;
    match rows.first() {
        Some(Value::Map(m)) => m.get("decision").map(|d| d.display()),
        _ => None,
    }
}

/// `db.atomic([db, other, ...], () => { ... })`: one transaction over
/// several databases: all of it is kept, or none. The function's writes go
/// to each as usual (`db.exec`, `other.exec`); when it returns normally,
/// each server database prepares its part (PostgreSQL's prepared
/// transactions, MySQL's XA), the decision to commit is recorded in the
/// system database, a SQLite database (one at most) commits, and the
/// prepared parts commit. If any part cannot prepare, or the function fails,
/// returns an error value or replies early, every part rolls back. A server
/// that stops between the decision and the end leaves prepared parts, which
/// recovery finishes as decided (see `recover`). PostgreSQL needs
/// `max_prepared_transactions` above 0.
fn atomic(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let (Some(Value::List(dbs)), Some(f @ (Value::Func(_) | Value::Builtin(..)))) = (args.first(), args.get(1)) else {
        return fail(line, "`db.atomic` expects the databases and a function: db.atomic([db, analytics], () => { ... })");
    };
    let f = f.clone();
    // The databases: `db` itself, connections, and shards (each of them).
    let mut ons: Vec<Option<usize>> = Vec::new();
    for d in dbs.iter() {
        let Value::Map(m) = d else {
            return fail(line, format!("`db.atomic`: {} is not a database", d.type_name()));
        };
        match m.get(CONN_KEY) {
            Some(Value::Int(i)) => match slot_on(it, Some(*i as usize)) {
                Some(DbSlot::Shards(list)) => ons.extend(list.iter().map(|i| Some(*i))),
                _ => ons.push(Some(*i as usize)),
            },
            None if matches!(m.get("exec"), Some(Value::Builtin(&("db.exec", _)))) => ons.push(None),
            None => return fail(line, "`db.atomic`: not a database (`db`, or what `db.connect` gives)"),
            Some(_) => return fail(line, "`db.atomic`: not a database"),
        }
    }
    let mut parts: Vec<Part> = Vec::new();
    if it.tx_depth == 0 {
        it.tx_on.clear();
    }
    let open = it.tx_on.len();
    let mut pins: Vec<(Option<usize>, Arc<Backend>)> = Vec::new();
    for on in ons {
        let b = match backend_on(it, on).and_then(|b| conn_ok(it, on).map(|_| b)) {
            Ok(b) => b,
            Err(e) => return Ok(db_err(e)),
        };
        pins.push((on, b.clone()));
        if parts.iter().any(|p| Arc::ptr_eq(&p.b, &b)) {
            continue;
        }
        let kind = b.dialect();
        parts.push(Part { b, kind, prepared: false, gid: String::new() });
    }
    if parts.iter().filter(|p| p.kind == Dialect::Sqlite).count() > 1 {
        return fail(line, "`db.atomic`: one SQLite database at most (it commits last; SQLite cannot prepare a transaction)");
    }
    if parts.iter().any(|p| it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|t| Arc::ptr_eq(&t.backend, &p.b))) || it.sqlite_tx > 0 {
        return fail(line, "`db.atomic` cannot begin inside a transaction already open on one of its databases");
    }
    let sys = match system_backend(it) {
        Ok(b) => b,
        Err(e) => return Ok(db_err(format!("db.atomic: no database to record decisions in ({})", e))),
    };
    if let Err(e) = decisions_table(it, &sys) {
        return Ok(db_err(format!("db.atomic: {}", e)));
    }
    let gid = format!("quillo_{}_{}", now_ms(), crate::service::new_id(16));
    for (k, p) in parts.iter_mut().enumerate() {
        p.gid = format!("{}_{}", gid, k);
    }
    // A panic part way, as a part begins, in the function, or as the parts commit or roll back (a
    // bug of Quillo's, which the server answers 500 and lives on): what was raised is lowered and
    // what was held let go, as `attempt` does, and the parts end as decided (`atomic_panicked`).
    // SQLite's part had kept its savepoint open on the shared connection, and the thread held, so
    // every later write there stayed uncommitted and every later transaction was nested
    // (FEEDBACK56.md, found in review; branch feedback56).
    let mut begun: Vec<usize> = Vec::new();
    let (mut raised, mut decided, mut mark) = (false, false, None);
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Each part begins, SQLite's last. A server part may wait for a connection of its own
        // (`checkout_for_tx`), and its begin is made, with other requests run meanwhile: after
        // SQLite's savepoint, their SQLite writes landed in it, committed or rolled back with this
        // transaction (FEEDBACK56.md, found in review; branch feedback56).
        let mut failed = None;
        let order: Vec<usize> = (0..parts.len()).filter(|k| parts[*k].kind != Dialect::Sqlite).chain((0..parts.len()).filter(|k| parts[*k].kind == Dialect::Sqlite)).collect();
        for k in order {
            let p = &parts[k];
            let r = match p.kind {
                Dialect::Sqlite => match &*p.b {
                    Backend::Sqlite(m) => in_place(|| m.lock().unwrap_or_else(std::sync::PoisonError::into_inner).execute_batch("savepoint quillo_tx")).map_err(|e| e.to_string()),
                    _ => unreachable!(),
                },
                _ => {
                    match checkout_for_tx(it, &p.b) {
                        Ok(c) => {
                            it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(TxConn { backend: p.b.clone(), conn: Some(c), depth: 1, catalog: None });
                            let begin = p.kind.part_begin(&p.gid);
                            // Set back first where another's statement ran on it last, as every
                            // transaction's `begin` is (FEEDBACK75.md, Q-1060, the sixth review:
                            // `db.atomic` read the role a view had left; branch feedback86-89).
                            let known = p.b.uses_session();
                            let (me, b2) = (owner_now(), p.b.clone());
                            pooled_run(it, &p.b, move |c| b2.begin(c, known, me, &begin))
                        }
                        Err(e) => Err(e),
                    }
                }
            };
            match r {
                Ok(()) => begun.push(k),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
            // Held from SQLite's begin, as in `db.transaction`: no other request runs until it ends
            // (FEEDBACK56.md, found in review; branch feedback56).
            if p.kind == Dialect::Sqlite && !raised {
                it.sqlite_tx += 1;
                crate::httpd::hold_in_place(true);
                raised = true;
            }
        }
        mark = Some(tx_begin(it));
        for (on, b) in &pins {
            pin_at(it, *on, b);
        }
        it.wrote_req = Some(crate::httpd::request_number());
        let r = match &failed {
            None => it.call(&f, Vec::new(), line),
            Some(e) => Ok(db_err(e)),
        };
        let ok = failed.is_none() && matches!(&r, Ok(v) if !matches!(v, Value::Err(..)));
        let outcome = if ok { commit_parts(it, &mut parts, &sys, &gid, &mut decided) } else { Err(String::new()) };
        if outcome.is_err() {
            abort_parts(it, &mut parts, &begun);
        }
        (r, ok, outcome)
    }));
    it.tx_on.truncate(open);
    let (r, ok, outcome) = match ran {
        Ok(ran) => ran,
        Err(panic) => {
            atomic_panicked(it, &parts, &begun, raised, decided, mark, &sys, &gid);
            std::panic::resume_unwind(panic);
        }
    };
    let mark = mark.expect("begun");
    if raised {
        crate::httpd::hold_in_place(false);
        it.sqlite_tx -= 1;
    }
    // The connections go back.
    for p in &parts {
        let taken = {
            let mut g = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            g.iter().position(|t| Arc::ptr_eq(&t.backend, &p.b)).map(|i| g.remove(i))
        };
        // Reset as any transaction's (FEEDBACK55.md, Q-708).
        if let Some(TxConn { conn: Some(mut c), .. }) = taken {
            if !c.reset() {
                p.b.discard(c);
            } else {
                p.b.give_back(c);
            }
        }
    }
    tx_end(it, mark, outcome.is_ok());
    match outcome {
        Err(e) if ok => Ok(db_err(format!("db.atomic: {}", e))),
        _ => r,
    }
}

/// `decided`: whether the decision to commit is recorded, for a panic part way (`atomic_panicked`).
fn commit_parts(it: &mut Interp, parts: &mut [Part], sys: &Arc<Backend>, gid: &str, decided: &mut bool) -> Result<(), String> {
    // 1. Every server database prepares its part.
    for k in 0..parts.len() {
        let (kind, b, pgid) = (parts[k].kind, parts[k].b.clone(), parts[k].gid.clone());
        if kind == Dialect::Sqlite {
            continue;
        }
        let sqls = kind.part_prepare(&pgid);
        let r = pooled_run(it, &b, move |c| sqls.iter().try_for_each(|sql| c.batch(sql)));
        match r {
            Ok(()) => parts[k].prepared = true,
            Err(e) => return Err(format!("a database could not prepare its part: {}", e)),
        }
    }
    // 2. The decision, recorded (first, or not at all: recovery may have
    // decided for a transaction it took to be abandoned). In a SQLite
    // database taking part, it is kept with that part, when it commits.
    let sys_is_part = parts.iter().any(|p| p.kind == Dialect::Sqlite && Arc::ptr_eq(&p.b, sys));
    decide(it, sys, gid, "commit").map_err(|e| format!("the decision could not be recorded: {}", e))?;
    *decided = true;
    // 3. SQLite, last: then the decision stands.
    for p in parts.iter() {
        if let (Dialect::Sqlite, Backend::Sqlite(m)) = (p.kind, &*p.b) {
            faulted(fault());
            // In place, as a transaction's commit (FEEDBACK49.md, Q-603; branch feedback86-89).
            if let Err(e) = in_place(|| m.lock().unwrap_or_else(std::sync::PoisonError::into_inner).execute_batch("release quillo_tx")) {
                if !sys_is_part {
                    let _ = apart(it, sys, "delete from _quillo_atomic where gid = ?".into(), vec![Value::str(gid)]);
                }
                *decided = false;
                return Err(e.to_string());
            }
        }
    }
    // 4. The prepared parts commit. One that cannot now is committed by
    // recovery, as decided.
    for p in parts.iter() {
        if p.kind == Dialect::Sqlite {
            continue;
        }
        let sql = p.kind.part_commit(&p.gid);
        let b = p.b.clone();
        if let Err(e) = pooled_run(it, &b, move |c| c.batch(&sql)) {
            eprintln!("quillo: db.atomic {}: a part did not commit yet ({}); recovery will commit it", gid, e);
            return Ok(());
        }
    }
    let _ = apart(it, sys, "delete from _quillo_atomic where gid = ?".into(), vec![Value::str(gid)]);
    Ok(())
}

fn abort_parts(it: &mut Interp, parts: &mut [Part], begun: &[usize]) {
    for (k, p) in parts.iter().enumerate() {
        if !begun.contains(&k) {
            continue;
        }
        if let Backend::Sqlite(m) = &*p.b {
            let _ = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner).execute_batch("rollback to quillo_tx; release quillo_tx");
            continue;
        }
        let sqls = p.kind.part_rollback(&p.gid, p.prepared);
        let b = p.b.clone();
        let _ = pooled_run(it, &b, move |c| {
            for sql in &sqls {
                let _ = c.batch(sql);
            }
            Ok(())
        });
    }
}

/// What a panic part way through `db.atomic` leaves (see `atomic`). SQLite's part first, while
/// the thread still holds its connection: rolled back unless it is committed already, and the
/// decision with it, as `commit_parts` does when that part cannot commit. Then nothing stays
/// raised, and each server part's connection is taken out of the transaction and closed, the part
/// committed on it where the commit stands (decided, SQLite's part committed) and rolled back
/// otherwise, as recovery would end it, but now, not a minute later with its rows held meanwhile.
/// A prepared part whose connection the panic closed is ended on another (FEEDBACK56.md, found in
/// review; branch feedback56).
#[allow(clippy::too_many_arguments)]
fn atomic_panicked(it: &mut Interp, parts: &[Part], begun: &[usize], raised: bool, decided: bool, mark: Option<usize>, sys: &Arc<Backend>, gid: &str) {
    // Out of the transaction first: whatever happens below, none stays pinned, nor its place lost.
    let held: Vec<Taken<'_>> = parts
        .iter()
        .map(|p| {
            let mut g = it.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let conn = g.iter().position(|t| Arc::ptr_eq(&t.backend, &p.b)).and_then(|i| g.remove(i).conn);
            Taken { b: &p.b, conn }
        })
        .collect();
    let mut undone = false;
    for (k, p) in parts.iter().enumerate() {
        if let (Dialect::Sqlite, Backend::Sqlite(m), true) = (p.kind, &*p.b, begun.contains(&k)) {
            let c = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !c.is_autocommit() {
                let _ = c.execute_batch("rollback to quillo_tx; release quillo_tx");
                undone = true;
            }
        }
    }
    let stands = decided && !undone;
    if raised {
        crate::httpd::hold_in_place(false);
        it.sqlite_tx -= 1;
    }
    if let Some(mark) = mark {
        tx_end(it, mark, stands);
    }
    if decided && undone && !parts.iter().any(|p| p.kind == Dialect::Sqlite && Arc::ptr_eq(&p.b, sys)) {
        let _ = apart(it, sys, "delete from _quillo_atomic where gid = ?".into(), vec![Value::str(gid)]);
    }
    for (p, c) in parts.iter().zip(held) {
        if p.kind == Dialect::Sqlite {
            continue;
        }
        let sqls = if p.prepared && stands { vec![p.kind.part_commit(&p.gid)] } else { p.kind.part_rollback(&p.gid, p.prepared) };
        if c.conn.is_some() {
            close_after(it, c, sqls);
        } else if p.prepared {
            for sql in sqls {
                end_let_go(it, &p.b, p.kind, sql);
            }
        }
    }
}

/// A prepared part ended on another connection, the panic having closed its own. MySQL and
/// MariaDB let another session end an XA transaction only once the one it was prepared on is
/// gone, and the server sees a closed socket in its own time: before then the other session is
/// told `XAER_NOTA: Unknown XID`, which was taken as done, and under load the part waited a minute
/// for recovery with its rows held. Tried again for 5 s, the interpreter let go meanwhile; then
/// recovery ends it as before (FEEDBACK56.md, found under load in the coverage run; branch
/// feedback56). PostgreSQL's prepared transaction belongs to no session.
fn end_let_go(it: &mut Interp, b: &Arc<Backend>, kind: Dialect, sql: String) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match apart(it, b, sql.clone(), Vec::new()) {
            Err(e) if kind == Dialect::Mysql && e.contains("XAER_NOTA") && std::time::Instant::now() < until => {
                it.unlocked(|| std::thread::sleep(std::time::Duration::from_millis(20)));
            }
            _ => return,
        }
    }
}

/// Finishes transactions of `db.atomic` left prepared by a server that
/// stopped part way (older than a minute): committed if the decision to
/// commit was recorded, rolled back otherwise (recording that, so that a
/// late decision cannot commit them after). Also forgets decisions older
/// than a day.
pub fn recover(it: &mut Interp) {
    let Some(on) = system_on(it, false) else { return };
    let Ok(sys) = backend_on(it, on) else { return };
    let mut servers: Vec<Arc<Backend>> = Vec::new();
    if let Some(DbSlot::One(b)) = it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() {
        servers.push(b);
    }
    for (_, s) in it.db_conns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
        if let DbSlot::One(b) = s {
            if !servers.iter().any(|x| Arc::ptr_eq(x, b)) {
                servers.push(b.clone());
            }
        }
    }
    let now = now_ms();
    for b in servers {
        let d = b.dialect();
        let Some((list, id)) = d.parts_left() else { continue };
        let Ok(rows) = apart(it, &b, list.into(), Vec::new()) else { continue };
        for row in rows {
            let Value::Map(m) = row else { continue };
            // A part's id: quillo_<when made>_<random>_<part>.
            let Some(part) = m.get(id).map(|v| v.display()) else { continue };
            let bits: Vec<&str> = part.split('_').collect();
            let (Some(born), 4) = (bits.get(1).and_then(|t| t.parse::<i64>().ok()), bits.len()) else { continue };
            if bits[0] != "quillo" || now - born < IN_DOUBT_AFTER_MS {
                continue;
            }
            let whole = bits[..3].join("_");
            let decision = match decided(it, &sys, &whole) {
                Some(d) => d,
                None => match decide(it, &sys, &whole, "abort") {
                    Ok(()) => "abort".into(),
                    Err(_) => match decided(it, &sys, &whole) {
                        Some(d) => d,
                        None => continue,
                    },
                },
            };
            // One statement: a prepared part.
            let sql = if decision == "commit" { d.part_commit(&part) } else { d.part_rollback(&part, true).remove(0) };
            match apart(it, &b, sql, Vec::new()) {
                Ok(_) => eprintln!("quillo: db.atomic {} finished by recovery: {}", part, if decision == "commit" { "committed" } else { "rolled back" }),
                Err(e) => eprintln!("quillo: db.atomic {}: recovery could not finish it yet: {}", part, e),
            }
        }
    }
    let _ = apart(it, &sys, "delete from _quillo_atomic where at < ?".into(), vec![Value::Int(now - 86_400_000)]);
}

#[cfg(test)]
mod tests {

    /// What is read again before it is sent: bytes that begin as a database's, its log's or its
    /// journal's header could, torn or whole; nothing else (2026-11-09).
    #[test]
    fn sqlite_lead_is_the_headers_first_byte() {
        for lead in [&b"SQLite format 3\0"[..], b"SQLit", b"S", b"Some text", &[0x37, 0x7f, 0x06, 0x82], &[0x37], &[0xd9, 0xd5, 0x05, 0xf9]] {
            assert!(super::sqlite_lead(lead), "{:?}", lead);
        }
        for other in [&b""[..], b"sqlite format 3\0", b"plain text, 16 b", b"aaaa", b"<html>", &[0x36], &[0xd8]] {
            assert!(!super::sqlite_lead(other), "{:?}", other);
        }
    }

    /// A limit on rows stops at that many, before the rows share their keys, as they begin to and
    /// after (FEEDBACK140.md, Q-1706; branch shared-keys).
    #[test]
    fn a_limit_stops_among_rows_that_share_their_keys() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        let sql = "with recursive n(i) as (select 1 union all select i + 1 from n where i < 40) select i, i * 2 as b from n";
        let every = super::rows(&c, sql, &[], None, true).unwrap();
        assert_eq!(every.len(), 40);
        for l in [1, 15, 16, 17, 18, 39, 40, 41] {
            let some = super::rows(&c, sql, &[], Some(l), true).unwrap();
            assert_eq!(some.len(), l.min(40), "limit {}", l);
            assert!(some.iter().zip(&every).all(|(a, b)| a.repr() == b.repr()), "limit {}", l);
        }
    }

    use super::kind_of;

    fn values_tuple(sql: &str, width: usize) -> Option<String> {
        crate::sql::scan(crate::sql::Dialect::Postgres, sql).values_tuple(width)
    }

    // The first words read in place, as every `db.exec` reads them: any case, past comments
    // and spaces, and a transaction's control found among a script's statements.
    // FEEDBACK49.md, Q-601: a connection the server ended is a kind of its own.
    #[test]
    fn a_connection_the_server_ended_is_told_as_one() {
        for m in [
            "db: terminating connection due to administrator command [57P01]",
            "db: the database system is shutting down [57P03]",
            "db: connection failure [08006]",
            "db: connection closed",
            "db: Broken pipe (os error 32)",
            "db: error connecting to server: Connection refused (os error 61)",
            "db: server closed the connection unexpectedly",
        ] {
            assert_eq!(kind_of(m), Some("connection"), "{}", m);
        }
        for m in ["db: syntax error at or near \"x\" [42601]", "db: relation \"t\" does not exist [42P01]", "db: duplicate key value violates unique constraint [23505]"] {
            assert_ne!(kind_of(m), Some("connection"), "{}", m);
        }
    }

    #[test]
    fn the_first_words_are_read_in_place() {
        // As each database reads them now (src/sql.rs; FEEDBACK55.md, Q-746; branch feedback55).
        for d in crate::sql::Dialect::ALL {
            let head = |sql: &str| crate::sql::scan(d, sql).first_words().map(|(a, b)| format!("{} {}", a, b).trim().to_ascii_lowercase());
            assert_eq!(head("  -- a note\n /* and */ Start   Transaction;").as_deref(), Some("start transaction"));
            assert_eq!(head("begin").as_deref(), Some("begin"));
            assert_eq!(head(""), None);
            assert_eq!(head("-- only a note"), None);
            assert_eq!(head("/* never closed"), None);
            assert_eq!(head("insert(1)").as_deref(), Some("insert"));
            assert_eq!(head("SET Local x = 1").as_deref(), Some("set local"));
            assert_eq!(head(" ; "), None);
            for (sql, alone, server) in [
                ("BEGIN", true, true),
                ("  commit ;", true, true),
                ("Start Transaction", true, true),
                ("start", false, false),
                ("starting", false, false),
                ("beginning()", false, false),
                ("ROLLBACK to savepoint a", true, true),
                ("select 'begin'", false, false),
                ("-- begin\nselect 1", false, false),
                ("begin; insert into t values (1)", false, true),
                ("insert into t values (1); COMMIT", false, true),
                ("insert into t values (';begin')", false, false),
                ("", false, false),
                (";;", false, false),
            ] {
                let s = crate::sql::scan(d, sql);
                assert_eq!(s.tx_control(false), alone, "{:?} {}", d, sql);
                assert_eq!(s.tx_control(true), server, "{:?} {}", d, sql);
            }
            assert_eq!(crate::sql::scan(d, "a; ; -- x\n; b").stmts.len(), 2);
        }
    }

    // An insert of one row's `?`s, with nothing after them, goes as many rows a statement;
    // anything else a row at a time (branch feedback40-43).
    #[test]
    fn which_statements_take_many_rows() {
        assert_eq!(values_tuple("insert into t (a, b) values (?, ?)", 2).as_deref(), Some("insert into t (a, b) values "));
        assert_eq!(values_tuple("  INSERT INTO t VALUES (?,?) ; ", 2).as_deref(), Some("  INSERT INTO t values "));
        assert_eq!(values_tuple("insert into t values(?)", 1).as_deref(), Some("insert into t values "));
        // Read by the tokenizer: a quoted name or a comment no longer misleads it (FEEDBACK55.md;
        // branch feedback55).
        assert_eq!(values_tuple("insert into \"values\" values (?)", 1).as_deref(), Some("insert into \"values\" values "));
        assert_eq!(values_tuple("insert into t (a) values (?) -- note", 1).as_deref(), Some("insert into t (a) values "));
        assert_eq!(values_tuple("insert /* values (?) */ into t values (?, ?)", 2).as_deref(), Some("insert /* values (?) */ into t values "));
        for (sql, width) in [
            ("insert into t values (?, ?)", 3),                          // not the rows' width
            ("insert into t values (?, 1)", 2),                          // a value written in
            ("insert into t values (?, ?) on conflict do nothing", 2),   // something after it
            ("insert into t values (?, ?) returning id", 2),
            ("insert into t select ?, ?", 2),
            ("update t set a = ? where b = ?", 2),
            ("insert into t (a) values (?, ?), (?, ?)", 2),               // rows of its own
            ("insert into t (a) values (?,)", 1),
            ("insert into t (a) values ()", 0),
            ("insert into t (a, b) values (?, :b)", 2),
            ("insert into t (a) values (?); insert into u values (?)", 1),
            ("insert into t (a) select ? where 'values (?)' = ''", 1),
            ("ins", 1),
        ] {
            assert_eq!(values_tuple(sql, width), None, "{}", sql);
        }
    }

    // A job's key fits MySQL's column, and tells long names apart (found in review).
    #[test]
    fn a_jobs_key_fits_the_column() {
        let key = |n: &str| super::job_key(n).into_owned();
        assert_eq!(key("nightly"), "nightly");
        let at = "é".repeat(255);
        assert_eq!(key(&at), at);
        let (a, b) = (format!("{}a", "é".repeat(255)), format!("{}b", "é".repeat(255)));
        assert!(key(&a).chars().count() <= 255 && key(&b).chars().count() <= 255);
        assert_ne!(key(&a), key(&b));
        assert!(key(&a).starts_with(&"é".repeat(180)));
        assert_eq!(key(&a), key(&a));
    }

    // A replica's refusal of a statement that writes (FEEDBACK55.md, Q-750).
    #[test]
    fn a_replicas_refusal_of_a_write_is_told_apart() {
        for e in [
            "db: cannot execute nextval() in a read-only transaction [25006]",
            "db: recovery is in progress [55000]",
            "Server error: `ERROR HY000 (1290): The MariaDB server is running with the --read-only option so it cannot execute this statement'",
            "Server error: `ERROR 25006 (1792): Cannot execute statement in a READ ONLY transaction.'",
            "Server error: `ERROR HY000 (1836): Running in read-only mode'",
        ] {
            assert!(super::read_only_refusal(e), "{}", e);
        }
        for e in ["db: relation \"t\" does not exist [42P01]", "db: object not in prerequisite state [55000]", "db: connection closed", "a value of 25006", ""] {
            assert!(!super::read_only_refusal(e), "{}", e);
        }
    }

    // Each database's own words for the same failures (FEEDBACK5.md, Q-053;
    // branch stays-fixes).
    #[test]
    fn kinds_of_failures() {
        let cases = [
            ("UNIQUE constraint failed: booking_nights.listing_id, booking_nights.day", Some("unique")),
            ("duplicate key value violates unique constraint \"booking_nights_pkey\" (Key (listing_id, day)=(3, 2026-11-05) already exists.)", Some("unique")),
            ("Server error: `ERROR 23000 (1062): Duplicate entry '3-2026-11-05' for key 'PRIMARY''", Some("unique")),
            ("FOREIGN KEY constraint failed", Some("foreign_key")),
            ("insert or update on table \"bookings\" violates foreign key constraint \"bookings_listing_id_fkey\"", Some("foreign_key")),
            ("Server error: `ERROR 23000 (1452): Cannot add or update a child row: a foreign key constraint fails'", Some("foreign_key")),
            ("NOT NULL constraint failed: users.email", Some("not_null")),
            ("null value in column \"email\" of relation \"users\" violates not-null constraint", Some("not_null")),
            ("Server error: `ERROR 23000 (1048): Column 'email' cannot be null'", Some("not_null")),
            ("CHECK constraint failed: rating", Some("check")),
            ("new row for relation \"reviews\" violates check constraint \"reviews_rating_check\"", Some("check")),
            ("database is locked", Some("conflict")),
            ("could not serialize access due to concurrent update", Some("conflict")),
            ("Server error: `ERROR 40001 (1213): Deadlock found when trying to get lock'", Some("conflict")),
            ("no such table: listings", None),
            ("near \"selct\": syntax error", None),
            // PostgreSQL in another language: by its SQLSTATE (FEEDBACK43.md, Q-493; branch
            // feedback40-43).
            ("doppelter Schlüsselwert verletzt Unique-Constraint »seats_pkey« (Schlüssel »(k)=(1)« existiert bereits.) [23505]", Some("unique")),
            ("Einfügen oder Aktualisieren in Tabelle »b« verletzt Fremdschlüssel-Constraint »b_a_fkey« [23503]", Some("foreign_key")),
            ("NULL-Wert in Spalte »email« verletzt Not-Null-Constraint [23502]", Some("not_null")),
            ("neue Zeile verletzt Check-Constraint »r_check« [23514]", Some("check")),
            ("konnte Zugriff nicht serialisieren [40001]", Some("conflict")),
            ("Verklemmung (Deadlock) entdeckt [40P01]", Some("conflict")),
            ("konnte Sperre nicht setzen [55P03]", Some("conflict")),
            ("Relation »x« existiert nicht [42P01]", None),
            ("a value [1, 2] in brackets", None),
        ];
        for (msg, want) in cases {
            assert_eq!(kind_of(msg), want, "{}", msg);
        }
    }
}
