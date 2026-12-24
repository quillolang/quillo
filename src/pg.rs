//! PostgreSQL for `db`: a connection pool, placeholder translation, and
//! conversion between Quillo values and Postgres types.
//!
//! Queries are prepared, so parameters never become SQL text. Quillo's `?`
//! and `:name` placeholders are rewritten to `$1, $2, ...` (a query that
//! already uses `$1` is left alone). Parameters are encoded for the type
//! Postgres expects; for types without a direct encoding (numeric, dates,
//! uuid, arrays, ...) the parameter is sent as text and cast by Postgres.
//! Results come back as Quillo values: numbers, strings, booleans, JSON as
//! maps and lists, arrays as lists, `numeric` as decimals, and dates, times
//! and UUIDs as strings.

use crate::driver::{self, f32_wide, json_cell, local_host, Owner, CHECKOUT_WAIT};
use crate::sql::Dialect;
use crate::value::*;
use bytes::{BufMut, BytesMut};
use postgres::types::{FromSql, IsNull, Kind, ToSql, Type};
use std::collections::HashMap;
use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

// Where they were, for who names them here.
pub use crate::driver::{runtime, RUNTIME_THREADS};

type BoxErr = Box<dyn Error + Sync + Send>;

/// Default and largest pool size; `?pool_size=N` in the URL changes it.
const DEFAULT_POOL: usize = 8;

pub fn is_url(s: &str) -> bool {
    s.starts_with("postgres://") || s.starts_with("postgresql://")
}

/// The hosts a connection to `url` goes to, as the driver reads them (`tokio_postgres::Config`
/// from the same string `Pool::open_as` parses): its hosts and its `hostaddr`s, percent-decoded,
/// the user being all before the first `@` (FEEDBACK83.md, Q-1300, found in review 3; branch
/// feedback82-85). A Unix socket is no host, and said.
pub fn hosts(url: &str) -> Result<Vec<String>, String> {
    Ok(addrs(url)?.into_iter().map(|(h, _)| h).collect())
}

/// `hosts`, each with the port the driver connects to: the one written for it, the only one
/// written, or 5432 (as `connect_failed` says them). A `hostaddr` takes the port of the host in
/// its place (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports).
pub fn addrs(url: &str) -> Result<Vec<(String, u16)>, String> {
    let Options { url, .. } = take_options(url)?;
    let config: tokio_postgres::Config = url.parse().map_err(|e| url_refused(&url, e))?;
    let ports = config.get_ports();
    let port = |i: usize| ports.get(i).or(ports.first()).copied().unwrap_or(5432);
    let mut out = Vec::new();
    for (i, h) in config.get_hosts().iter().enumerate() {
        match h {
            tokio_postgres::config::Host::Tcp(name) => out.push((name.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase(), port(i))),
            #[cfg(unix)]
            tokio_postgres::config::Host::Unix(p) => return Err(format!("a database reached through the socket {} is not held to confirmed hosts; give its host", p.display())),
        }
    }
    out.extend(config.get_hostaddrs().iter().enumerate().map(|(i, ip)| (ip.to_string(), port(i))));
    if out.is_empty() {
        out.push(("localhost".into(), port(0)));
    }
    Ok(out)
}

// ---- connections ---------------------------------------------------------

/// One connection and the statements prepared on it.
pub struct Conn {
    client: postgres::Client,
    stmts: HashMap<String, postgres::Statement>,
    /// In a transaction that retries: whether a statement failed because
    /// of another transaction (see `crate::txn`). None: not watching.
    conflict: Option<bool>,
    /// Opened past the pool's size by `checkout_nested`: closed when given
    /// back, not kept.
    aside: bool,
    /// The decimals of a `money` value here, once a result has had one (`money_digits`).
    money: Option<u32>,
    /// Statements prepared with the types of some values declared (`declared`), or None where
    /// PostgreSQL would not take them: by the types and the SQL.
    typed: HashMap<String, Option<postgres::Statement>>,
    /// In a transaction Quillo began (`batch`), where a statement that fails to prepare would
    /// end it.
    in_tx: bool,
    /// Closed by the server or failed with a connection/shutdown error, so
    /// `give_back` drops it even before `client.is_closed()` catches up.
    broken: bool,
    /// The pool's schema changes, and the count of them its statements were prepared under
    /// (`Pool::schema`).
    schema: (Arc<Schema>, u64),
    /// Whose statement ran here last, outside the lanes (`Owner`). On a database whose code uses a
    /// session's state, another's statement goes after a reset (FEEDBACK75.md, Q-1060, the third
    /// and fourth reviews; branch feedback86-89).
    pub(crate) owner: Owner,
    /// A statement ran here while the database counted as using a session's state: set back
    /// before another's, whatever it counts as now (FEEDBACK75.md, Q-1060, the fifth review;
    /// branch feedback86-89).
    pub(crate) dirty: bool,
}

pub struct Pool {
    config: postgres::Config,
    /// The same, for the connections requests share (`Lanes`).
    async_config: tokio_postgres::Config,
    tls: Connector,
    idle: Mutex<(Vec<Conn>, usize)>,
    freed: Condvar,
    max: usize,
    lanes: OnceLock<Arc<Lanes>>,
    /// Names called as functions, and whether one of them is not PostgreSQL's own (a function
    /// of the program's may change the session: see `db::isolated`).
    own_fns: Mutex<HashMap<String, bool>>,
    /// Its database's state, shared by every pool of the process on that database (`DbState`).
    /// What the process knows of the database (`DbState`), found at the first need: a script's
    /// statements, one after another, never need it.
    state: OnceLock<Arc<DbState>>,
    /// Its `?schema=`, where Quillo's own tables are `quillo_<schema>` when a role holds them
    /// (`own_tables`; the user's decision of 2026-11-26, branch feedback86-89).
    schema_name: Option<String>,
    /// Its tables known to have changed: by a schema's statement run here, or a kept statement
    /// PostgreSQL refused as prepared before one ("cached plan must not change result type").
    /// Each connection lets go its statements on what changed when it is behind, so one that
    /// saw the change saves the others (in a transaction too) the failure (FEEDBACK55.md, Q-745;
    /// branch feedback55).
    schema: Arc<Schema>,
}

/// What a session changed is set back with, its prepared statements kept (Quillo's own among
/// them): `discard all` but `deallocate all` (FEEDBACK44.md, Q-581). Its sequences' last values
/// too, so a transaction's `lastval()` never reads the one before it on the same connection
/// (FEEDBACK75.md, Q-1060; branch feedback86-89).
pub const RESET: &str = "set session authorization default; reset all; close all; discard temp; discard sequences; select pg_advisory_unlock_all(); unlisten *";
/// `RESET`, sent with a transaction's end.
const AFTER_TX: &str = "; set session authorization default; reset all; close all; discard temp; discard sequences; select pg_advisory_unlock_all(); unlisten *";

/// The built-in functions of `pg_catalog` (by oid: below 16384) a database's stored trees may call
/// and still count as using no session state: plain value functions (text, numbers, dates, JSON, arrays), none of which runs
/// SQL text, takes a lock, reads or changes a setting, makes a temporary object or reads a file.
/// Beside these, every aggregate and window function of `pg_catalog`, and the functions behind its
/// operators and casts. Anything else a database's code calls makes it pay the reset: the cost
/// goes to unusual databases, never a leak (FEEDBACK75.md, Q-1060, the fourth review's whitelist;
/// branch feedback86-89). Each name is in PostgreSQL 17's `pg_proc` (tests/f812_db.rs).
pub const SAFE_FUNCTIONS: &[&str] = &[
    // text
    "lower", "upper", "initcap", "length", "char_length", "character_length", "octet_length", "substr", "replace", "btrim", "ltrim", "rtrim",
    "lpad", "rpad", "concat", "concat_ws", "format", "left", "right", "split_part", "strpos", "starts_with", "repeat", "reverse", "translate",
    "regexp_replace", "regexp_match", "regexp_matches", "regexp_split_to_array", "regexp_split_to_table", "regexp_count", "regexp_like",
    "md5", "sha256", "encode", "decode", "to_char", "to_number", "to_date", "to_timestamp", "quote_ident", "quote_literal", "quote_nullable",
    "string_to_array", "array_to_string", "ascii", "chr", "to_hex",
    // numbers
    "abs", "ceil", "ceiling", "floor", "round", "trunc", "mod", "power", "sqrt", "exp", "ln", "log", "sign", "div", "gcd", "lcm", "width_bucket",
    "random", "num_nonnulls", "num_nulls",
    // dates
    "now", "clock_timestamp", "statement_timestamp", "transaction_timestamp", "date_trunc", "date_part", "age", "make_date", "make_time",
    "make_timestamp", "make_timestamptz", "make_interval", "justify_days", "justify_hours", "justify_interval", "isfinite", "date_bin",
    // JSON
    "to_json", "to_jsonb", "row_to_json", "array_to_json", "json_build_object", "jsonb_build_object", "json_build_array", "jsonb_build_array",
    "json_object", "jsonb_object", "json_array_elements", "jsonb_array_elements", "json_array_elements_text", "jsonb_array_elements_text",
    "json_each", "jsonb_each", "json_each_text", "jsonb_each_text", "json_object_keys", "jsonb_object_keys", "json_array_length",
    "jsonb_array_length", "json_typeof", "jsonb_typeof", "json_extract_path", "jsonb_extract_path", "json_extract_path_text",
    "jsonb_extract_path_text", "jsonb_set", "jsonb_set_lax", "jsonb_insert", "jsonb_strip_nulls", "json_strip_nulls", "jsonb_pretty",
    "json_populate_record", "jsonb_populate_record", "json_to_record", "jsonb_to_record", "json_to_recordset", "jsonb_to_recordset",
    "jsonb_path_query", "jsonb_path_query_array", "jsonb_path_query_first", "jsonb_path_exists", "jsonb_path_match",
    // arrays and sets
    "array_length", "array_upper", "array_lower", "array_append", "array_prepend", "array_cat", "array_remove", "array_replace",
    "array_position", "array_positions", "cardinality", "unnest", "generate_series", "generate_subscripts", "array_fill", "array_ndims",
    "array_dims", "trim_array",
    // casts written as calls
    "date", "text", "int4", "int8", "float8", "bool", "timezone",
    // other values
    "gen_random_uuid", "nextval", "pg_typeof",
];

/// Whether a database's own code may use a session's state, from its parsed trees only, never its
/// text (the user's decision after the fifth review: every reading of text missed a spelling).
/// `$1` is `SAFE_FUNCTIONS`; `$2` the bodies of Quillo's own functions there, which pass as they
/// are (slice E). It is clean (`bad` false) only when all of these hold:
/// - every function of its own (outside `pg_catalog` and `information_schema`, an extension's
///   members aside) is in SQL with a stored body (`begin atomic` or `return`), or one of `$2`;
///   PL/pgSQL, a text body, any other language: using it;
/// - it has no event trigger;
/// - each function its stored trees call, and each operator's function, by the trees' oid fields
///   (`:funcid`, `:opfuncid`, `:aggfnoid`, `:winfnoid`, `:hashfuncid`, `:negfuncid`; `:opno`,
///   `:opnos`, `:sortop`, `:eqop` through `oprcode`), is its own (so held to the above) or safe:
///   built in (oid below 16384, so no extension's or anyone's of a name; in C or `internal`, so
///   not one of the SQL built-ins a superuser could replace in place) and on `$1`, or a built-in
///   aggregate or window function, or a built-in operator's or cast's. An extension's member is
///   not safe by its name: it counts as the database's own;
/// - the trees: views' and rules' actions and conditions (`ev_action`, `ev_qual`), policies,
///   column and domain defaults, checks, index and partition expressions, extended statistics'
///   expressions, triggers' `when`, functions' argument defaults and stored bodies; and the
///   functions of its aggregates, operators, casts and triggers;
/// - none reads `pg_settings`, whose rule runs `set_config`.
///
/// (FEEDBACK75.md, Q-1060, the fifth review; branch feedback86-89.)
pub const USES_SESSION: &str = r"with
sysns(oid) as (
    select oid from pg_catalog.pg_namespace where nspname in ('pg_catalog', 'information_schema') or nspname like 'pg\_toast%'
),
ext(objid) as (
    select objid from pg_catalog.pg_depend where deptype = 'e' and classid = 'pg_catalog.pg_proc'::pg_catalog.regclass
),
own_fn(oid, lang, kind, src, args, body) as (
    select p.oid, p.prolang, p.prokind, p.prosrc, p.proargdefaults::text, p.prosqlbody::text from pg_catalog.pg_proc p
    where p.pronamespace not in (select oid from sysns) and p.oid not in (select objid from ext)
),
builtin(oid) as (
    select p.oid from pg_catalog.pg_proc p where p.oid < 16384 and p.pronamespace = 'pg_catalog'::pg_catalog.regnamespace
      and p.prolang in (select oid from pg_catalog.pg_language where lanname in ('internal', 'c'))
),
safe_fn(oid) as (
    select p.oid from pg_catalog.pg_proc p where p.oid in (select oid from builtin) and (p.proname = any($1::text[]) or p.prokind in ('a', 'w'))
    union select o.oprcode from pg_catalog.pg_operator o where o.oid < 16384 and o.oprcode in (select oid from builtin)
    union select k.castfunc from pg_catalog.pg_cast k where k.oid < 16384 and k.castfunc in (select oid from builtin)
),
fine(oid) as (
    select oid from own_fn union select oid from safe_fn union select 0::pg_catalog.oid
),
trees(t) as (
    select w.ev_action::text || coalesce(w.ev_qual::text, '') from pg_catalog.pg_rewrite w join pg_catalog.pg_class c on c.oid = w.ev_class
    where c.relnamespace not in (select oid from sysns)
    union all select coalesce(p.polqual::text, '') || coalesce(p.polwithcheck::text, '') from pg_catalog.pg_policy p
    union all select a.adbin::text from pg_catalog.pg_attrdef a join pg_catalog.pg_class c on c.oid = a.adrelid where c.relnamespace not in (select oid from sysns)
    union all select k.conbin::text from pg_catalog.pg_constraint k where k.connamespace not in (select oid from sysns) and k.conbin is not null
    union all select coalesce(x.indexprs::text, '') || coalesce(x.indpred::text, '') from pg_catalog.pg_index x join pg_catalog.pg_class c on c.oid = x.indexrelid
    where c.relnamespace not in (select oid from sysns)
    union all select pt.partexprs::text from pg_catalog.pg_partitioned_table pt where pt.partexprs is not null
    union all select se.stxexprs::text from pg_catalog.pg_statistic_ext se where se.stxexprs is not null
    union all select t.tgqual::text from pg_catalog.pg_trigger t where not t.tgisinternal and t.tgqual is not null
    union all select y.typdefaultbin::text from pg_catalog.pg_type y where y.typnamespace not in (select oid from sysns) and y.typdefaultbin is not null
    union all select coalesce(f.args, '') || coalesce(f.body, '') from own_fn f
),
fref(oid) as (
    select (pg_catalog.regexp_matches(t, ':(?:funcid|opfuncid|aggfnoid|winfnoid|hashfuncid|negfuncid) (\d+)', 'g'))[1]::pg_catalog.oid from trees
),
oref(oid) as (
    select (pg_catalog.regexp_matches(t, ':(?:opno|sortop|eqop) (\d+)', 'g'))[1]::pg_catalog.oid from trees
    union all select pg_catalog.unnest(pg_catalog.string_to_array(pg_catalog.btrim((pg_catalog.regexp_matches(t, ':opnos \(o([ 0-9]+)\)', 'g'))[1]), ' '))::pg_catalog.oid from trees
)
select exists (select 1 from own_fn f where f.kind <> 'a' and not (f.src = any($2::text[]))
                 and (f.lang <> (select oid from pg_catalog.pg_language where lanname = 'sql') or f.body is null))
    or exists (select 1 from pg_catalog.pg_event_trigger)
    or exists (select 1 from fref where oid not in (select oid from fine))
    or exists (select 1 from oref r join pg_catalog.pg_operator o on o.oid = r.oid where o.oprcode not in (select oid from fine))
    or exists (select 1 from trees where t ~ (':relid ' || 'pg_catalog.pg_settings'::pg_catalog.regclass::pg_catalog.oid || ' '))
    or exists (select 1 from pg_catalog.pg_operator o where o.oid >= 16384 and o.oprcode not in (select oid from fine))
    or exists (select 1 from pg_catalog.pg_aggregate g where g.aggfnoid >= 16384
               and (g.aggtransfn not in (select oid from fine) or g.aggfinalfn not in (select oid from fine) or g.aggcombinefn not in (select oid from fine)
                  or g.aggserialfn not in (select oid from fine) or g.aggdeserialfn not in (select oid from fine) or g.aggmtransfn not in (select oid from fine)
                  or g.aggminvtransfn not in (select oid from fine) or g.aggmfinalfn not in (select oid from fine)))
    or exists (select 1 from pg_catalog.pg_cast k where k.oid >= 16384 and k.castfunc not in (select oid from fine))
    or exists (select 1 from pg_catalog.pg_trigger t where not t.tgisinternal and t.tgfoid not in (select oid from fine)) as bad";

/// What changes when anything `USES_SESSION` reads changes, cheaply: each catalog's rows of the
/// database's own (oid 16384 and up; every function, built-ins too, which a superuser can replace
/// in place: the sixth review), counted and their `xmin`s summed, and every role's or the
/// database's settings. Asked every `RECHECK_MS` (FEEDBACK75.md, Q-1060, the fifth review; branch
/// feedback86-89).
pub const FINGERPRINT: &str = r"select pg_catalog.concat_ws('|',
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_proc),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_rewrite where oid >= 16384),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_trigger where oid >= 16384),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_policy),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_attrdef),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_constraint where oid >= 16384),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_index where indexrelid >= 16384),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_type where oid >= 16384),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_aggregate where aggfnoid >= 16384),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_operator where oid >= 16384),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_cast where oid >= 16384),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_event_trigger),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_extension),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_partitioned_table),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_statistic_ext),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_db_role_setting),
    (select count(*) || ':' || coalesce(sum(xmin::text::bigint), 0) from pg_catalog.pg_depend where deptype = 'e')) as f";

/// How often the watcher asks `FINGERPRINT`: DDL from another process (or a pool the process has
/// not seen it through) is seen within this.
pub const RECHECK_MS: u64 = 2000;

/// How long an answer of the watcher holds with no newer one: then nothing is known, and every
/// statement is set back until it answers again.
pub const STALE_MS: u64 = 10_000;

/// Quillo's own function bodies that pass `USES_SESSION` as they are (`own_tables`, byte for byte).
pub(crate) fn own_bodies() -> Vec<Value> {
    crate::db::own_tables::bodies().iter().map(|b| Value::str(b)).collect()
}

/// `USES_SESSION` on `c`.
fn session_use(c: &mut Conn) -> Result<bool, String> {
    let safe: Vec<Value> = SAFE_FUNCTIONS.iter().map(|n| Value::str(n)).collect();
    let rows = c.query(USES_SESSION, &[Value::list(safe), Value::list(own_bodies())], Some(1))?;
    match rows.first() {
        Some(Value::Map(m)) => Ok(!matches!(m.get("bad"), Some(Value::Bool(false)))),
        _ => Ok(true),
    }
}

/// What the process knows of one database (its hosts, ports and name), whichever of its pools
/// asks: how often its catalog changed (`epoch`), and what `USES_SESSION` said at which epoch
/// (`said`: the epoch, shifted, with 2 for known and 1 for uses).
pub struct DbState {
    /// The program's schema changes under way (`Pool::begin_change`), and a check under way
    /// after the catalog changed (`watch`): every statement counts the database as using a
    /// session's state meanwhile.
    changing: AtomicU64,
    epoch: AtomicU64,
    said: AtomicU64,
    /// Rung when the program changed the catalog: the watcher checks again at once.
    wake: (Mutex<bool>, Condvar),
    /// When the watcher last had an answer (`clock`): past `STALE_MS`, nothing is known.
    answered: AtomicU64,
}

/// Every database's state, by the server it is on and its oid there, as the server says (its
/// start time and port), so that `localhost` and `127.0.0.1`, or two spellings of a host, share
/// one; by the URL's hosts, ports and name when the server cannot say (FEEDBACK75.md, Q-1060, the
/// third review; branch feedback86-89). A new one's watcher starts with it.
fn db_state(config: &postgres::Config, tls: &Connector, c: &mut Conn) -> Arc<DbState> {
    static ALL: OnceLock<Mutex<HashMap<String, Arc<DbState>>>> = OnceLock::new();
    const WHO: &str = "select pg_catalog.pg_postmaster_start_time()::text || '|' || coalesce(pg_catalog.inet_server_port()::text, '') || '|' || d.oid::text as k \
                       from pg_catalog.pg_database d where d.datname = pg_catalog.current_database()";
    let key = match c.query(WHO, &[], Some(1)).ok().as_ref().and_then(|r| r.first()) {
        Some(Value::Map(m)) if matches!(m.get("k"), Some(Value::Str(_))) => m.get("k").map(|k| k.display().to_string()).unwrap_or_default(),
        _ => format!("{:?}|{:?}|{}", config.get_hosts(), config.get_ports(), config.get_dbname().or(config.get_user()).unwrap_or("postgres")),
    };
    let mut all = ALL.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(st) = all.get(&key) {
        return st.clone();
    }
    let st = Arc::new(DbState { changing: AtomicU64::new(0), epoch: AtomicU64::new(0), said: AtomicU64::new(0), wake: (Mutex::new(false), Condvar::new()), answered: AtomicU64::new(0) });
    all.insert(key, st.clone());
    let (watched, config, tls) = (st.clone(), config.clone(), tls.clone());
    std::thread::Builder::new().name("quillo-pg-watch".into()).spawn(move || watch(&watched, &config, tls)).ok();
    st
}

/// The watcher of one database, beside the program: the check (`USES_SESSION`) at once, then the
/// catalog's fingerprint (`FINGERPRINT`) every `RECHECK_MS`, or at once when the program changed
/// the catalog, and the check again when it moved; meanwhile the database counts as using a
/// session's state. No request ever waits for it: one that comes before an answer is set back. A
/// connection or a check that fails is tried again later, 1 s at first, then up to 30 s
/// (FEEDBACK75.md, Q-1060, the fifth review; branch feedback86-89).
fn watch(st: &DbState, config: &postgres::Config, tls: Connector) {
    // A deadline on all it asks, and on the connection: a server that stops answering leaves the
    // database unknown (`STALE_MS`), so every statement is set back, never a verdict kept on
    // (FEEDBACK75.md, Q-1060, the sixth review; branch feedback86-89).
    let mut config = config.clone();
    let options = format!("{} -c statement_timeout={} -c lock_timeout={}", config.get_options().unwrap_or(""), STALE_MS, STALE_MS);
    config.options(options.trim());
    config.connect_timeout(std::time::Duration::from_millis(STALE_MS));
    config.keepalives(true);
    config.keepalives_idle(std::time::Duration::from_secs(5));
    let mut backoff = 1000u64;
    let mut seen: Option<String> = None;
    let mut c: Option<Conn> = None;
    loop {
        let epoch = st.epoch.load(Relaxed);
        let known = { let said = st.said.load(Relaxed); said & 2 != 0 && said >> 2 == epoch };
        let r = (|| -> Result<(), String> {
            if c.as_ref().map_or(true, |c| c.client.is_closed()) {
                let client = config.connect(tls.clone()).map_err(|e| connect_failed(config.get_hosts(), config.get_ports(), config.get_dbname(), &e))?;
                c = Some(Conn { client, stmts: HashMap::new(), conflict: None, aside: false, money: None, typed: HashMap::new(), in_tx: false, broken: false, schema: (Arc::default(), 0), owner: Owner::Nobody, dirty: false });
            }
            let conn = c.as_mut().expect("connected");
            let print = match conn.query(FINGERPRINT, &[], Some(1))?.first() {
                Some(Value::Map(m)) => m.get("f").map(|v| v.display().to_string()).unwrap_or_default(),
                _ => String::new(),
            };
            if known && seen.as_deref() == Some(print.as_str()) {
                st.answered.store(clock(), Relaxed);
                return Ok(());
            }
            // Changed, or never asked: using a session's state until the check says.
            st.changing.fetch_add(1, Relaxed);
            let epoch = st.epoch.fetch_add(1, Relaxed) + 1;
            let uses = session_use(conn);
            st.changing.fetch_sub(1, Relaxed);
            let uses = uses?;
            if st.epoch.load(Relaxed) == epoch {
                st.said.store(epoch << 2 | 2 | uses as u64, Relaxed);
                st.answered.store(clock(), Relaxed);
                seen = Some(print);
            }
            Ok(())
        })();
        let wait = match r {
            Ok(()) => {
                backoff = 1000;
                RECHECK_MS
            }
            Err(_) => {
                c = None;
                let w = backoff;
                backoff = (backoff * 2).min(30_000);
                w
            }
        };
        let (m, cv) = &st.wake;
        let g = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (mut g, _) = cv.wait_timeout_while(g, std::time::Duration::from_millis(wait), |rung| !*rung).unwrap_or_else(std::sync::PoisonError::into_inner);
        *g = false;
    }
}

/// PostgreSQL as one of Quillo's drivers (FEEDBACK43.md, Q-495; branch feedback43-drivers).
impl driver::Pool for Pool {
    type Conn = Conn;
    const DIALECT: Dialect = Dialect::Postgres;
    const SHARED: bool = true;
    const AFTER_TX: &'static str = AFTER_TX;

    fn addrs(url: &str) -> Result<Vec<(String, u16)>, String> {
        addrs(url)
    }
    fn open_as(url: &str, make: bool) -> Result<Pool, String> {
        Pool::open_as(url, make)
    }
    fn claim(url: &str) -> Result<bool, String> {
        Pool::claim(url)
    }

    /// The schemas named around {tenant}: `t_{tenant}` in `?schema=t_{tenant}&...`.
    fn tenants(template: &str) -> Result<Vec<String>, String> {
        let (before, after) = template.split_once("{tenant}").unwrap_or((template, ""));
        let prefix = before.rsplit_once("schema=").map_or("", |(_, p)| p);
        let suffix = after.split('&').next().unwrap_or("");
        // The URL without the schema: its other options (TLS's among them) kept.
        let base = match template.split_once('?') {
            Some((base, query)) => {
                let rest: Vec<&str> = query.split('&').filter(|p| !p.starts_with("schema=")).collect();
                if rest.is_empty() { base.to_string() } else { format!("{}?{}", base, rest.join("&")) }
            }
            None => template.to_string(),
        };
        let pool = Pool::open(&base)?;
        let mut c = pool.checkout()?;
        let rows = c.query("select nspname from pg_namespace order by 1", &[], None);
        pool.give_back(c);
        let named = |r: &Value| match r {
            Value::Map(m) => m.get("nspname").map(|v| v.display().to_string()),
            _ => None,
        };
        Ok(rows?.iter().filter_map(named).filter_map(|s| s.strip_prefix(prefix)?.strip_suffix(suffix).map(str::to_string)).collect())
    }

    fn checkout(&self) -> Result<Conn, String> {
        self.checkout()
    }
    fn checkout_nested(&self) -> Result<Conn, String> {
        self.checkout_nested()
    }
    fn try_checkout(&self) -> Result<Option<Conn>, String> {
        self.try_checkout()
    }
    fn none_free(&self) -> String {
        self.none_free()
    }
    fn give_back(&self, c: Conn) {
        self.give_back(c)
    }
    fn discard(&self, c: Conn) {
        self.discard(c)
    }
    fn idle_most(&self) -> usize {
        self.size()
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
    #[inline]
    fn uses_session(&self) -> Option<bool> {
        self.uses_session()
    }
    fn watch_session(&self) -> Result<(), String> {
        self.state().map(|_| ())
    }
    fn begin_change(&self) -> bool {
        self.begin_change()
    }
    fn end_change(&self) {
        self.end_change()
    }
    fn catalog_changed(&self) {
        self.catalog_changed()
    }

    /// On a database whose code uses a session's state (`uses`), a connection someone else's
    /// statement ran on last is set back before `me`'s; it is `me`'s after. A reset that fails is
    /// the answer, and the connection is closed (`db::Taken`), never handed on (FEEDBACK75.md,
    /// Q-1060, the third and fourth reviews; branch feedback86-89).
    fn set_back_for(&self, conn: &mut Conn, uses: Option<bool>, me: Owner) -> Result<bool, String> {
        let mut did = false;
        if conn.owner != Owner::Nobody && conn.owner != me {
            // Not known: set back, and the watcher started (a script's statements, one after
            // another, never come here). A statement of a time the database counted as using a
            // session's state ran here: set back too (the fifth review).
            let used = uses.unwrap_or_else(|| {
                let _ = self.state();
                true
            });
            if used || conn.dirty {
                conn.batch(LANE_RESET)?;
                conn.dirty = false;
                did = true;
            }
        }
        conn.owner = me;
        if uses != Some(false) {
            conn.dirty = true;
        }
        Ok(did)
    }

    fn set_back_if_used(&self, c: &mut Conn) -> Result<(), String> {
        c.set_back_if_used(self.uses_session())
    }

    /// A transaction's `begin`, after a reset, apart, where someone else's statement ran on its
    /// connection last and the database uses a session's state, is not known to use none, or did
    /// when that statement ran (`set_back_for`; FEEDBACK75.md, Q-1060, the fifth review; branch
    /// feedback86-89).
    fn begin(&self, c: &mut Conn, uses: Option<bool>, me: Owner, begin: &str) -> Result<(), String> {
        let other = c.owner != Owner::Nobody && c.owner != me;
        if driver::Pool::set_back_for(self, c, uses, me)? || !other {
            return c.batch(begin);
        }
        // Someone else's statement ran here last, on a database that uses no session state: its
        // sequences' last values are let go, in the same query, so that the transaction's first
        // `lastval()` or `currval()` never reads another request's id. `begin; commit` ends the
        // transaction `discard sequences` ran in (a bare `commit` warned, on every transaction), so
        // the `begin` after it still sets its isolation level, and a `set transaction` after it is
        // still taken (FEEDBACK75.md, Q-1060, reviewS1f's f3; branch feedback86-89).
        c.batch(&format!("discard sequences; begin; commit; {}", begin))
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

    fn run_file(&mut self, text: &str) -> Result<(), crate::migrate::Failed> {
        self.batch(text).map_err(|e| pg_failed(e, text))
    }

    /// What a session changed is set back, its prepared statements kept (Quillo's own among
    /// them): whether that worked. One that did not is closed, not given back (found in review).
    fn reset(&mut self) -> bool {
        let ok = self.batch(RESET).is_ok();
        // Set back: anyone's next statement needs no reset of its own (FEEDBACK75.md, Q-1060;
        // branch feedback86-89).
        if ok {
            self.owner = Owner::Nobody;
            self.dirty = false;
        }
        ok
    }
    /// And the statements a file prepared, which `RESET` keeps: the next may name its own alike, and
    /// one it executes is not there when the file runs alone (FEEDBACK135.md, Q-2219; branch
    /// feedback135).
    fn renew(&mut self) -> Result<(), String> {
        self.batch(RESET)?;
        self.owner = Owner::Nobody;
        self.dirty = false;
        let left = self.query("select coalesce(string_agg('deallocate ' || quote_ident(name), '; '), '') as them from pg_catalog.pg_prepared_statements where from_sql", &[], None)?;
        let them = left.first().and_then(|r| if let Value::Map(m) = r { m.get("them") } else { None });
        self.batch(&them.map(|t| t.display().to_string()).unwrap_or_default())
    }
    fn ran_for(&mut self, me: Owner) {
        self.owner = me;
    }
}

/// PostgreSQL's failure of a file sent whole, where it says the place (", at character N" in
/// `pg::describe`, in characters from 1 of the file's text): the place as a byte, out of the
/// words (FEEDBACK108.md, Q-1659; branch feedback107-109).
fn pg_failed(e: String, text: &str) -> crate::migrate::Failed {
    let Some((head, tail)) = e.split_once(", at character ") else {
        // No place (a constraint, as the file ran): which statement is not known.
        return match e.strip_suffix(']').and_then(|w| w.rsplit_once(" [")) {
            Some((w, c)) => format!("{} (the file was rolled back) [{}]", w, c).into(),
            None => format!("{} (the file was rolled back)", e).into(),
        };
    };
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    let Ok(n) = digits.parse::<usize>() else { return e.into() };
    let at = text.char_indices().nth(n.saturating_sub(1)).map_or(text.len(), |(b, _)| b);
    crate::migrate::Failed { why: format!("{}{}", head, &tail[digits.len()..]), at: Some(at), stmt: None }
}

/// Which of the names given are functions of the database's own (not in `pg_catalog`).
const OWN_FNS: &str = "select distinct p.proname::text as name from pg_proc p join pg_namespace n on n.oid = p.pronamespace \
                       where p.proname = any($1::text[]) and n.nspname not in ('pg_catalog', 'information_schema')";

impl Pool {
    /// Whether one of these names is a function of the database's own, as far as known: None
    /// when a name was never looked up (`look_up_fns`).
    pub fn calls_own(&self, names: &[Box<str>]) -> Option<bool> {
        let known = self.own_fns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut own = false;
        for n in names {
            own |= *known.get(&**n)?;
        }
        Some(own)
    }

    /// Looks the names up (on a connection of the pool's), and keeps what they are.
    pub fn look_up_fns(&self, names: &[Box<str>]) -> Result<bool, String> {
        // Kept only when no function was made or dropped meanwhile (the review of Q-1060's first
        // fix; branch feedback86-89).
        let epoch = || self.state.get().map_or(0, |st| st.epoch.load(Relaxed));
        let forgot = epoch();
        let mut c = self.checkout_nested()?;
        let list: Vec<Value> = names.iter().map(|n| Value::str(&**n)).collect();
        let rows = c.query(OWN_FNS, &[Value::list(list)], None);
        self.give_back(c);
        let rows = rows?;
        let own: Vec<String> = rows.iter().filter_map(|r| if let Value::Map(m) = r { m.get("name").map(|v| v.display().to_string()) } else { None }).collect();
        if epoch() != forgot {
            return Ok(!own.is_empty());
        }
        let mut known = self.own_fns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if known.len() >= 4096 {
            known.clear();
        }
        for n in names {
            known.insert(n.to_string(), own.iter().any(|o| o == &**n));
        }
        Ok(!own.is_empty())
    }

    /// The database's name, as PostgreSQL takes it from the URL (the user's when none is given).
    pub fn dbname(&self) -> String {
        self.config.get_dbname().or(self.config.get_user()).unwrap_or("postgres").to_string()
    }

    /// Its `?schema=`, if it has one.
    pub fn schema_name(&self) -> Option<&str> {
        self.schema_name.as_deref()
    }

    /// The program made, replaced or dropped functions: what names are is looked up again.
    pub fn forget_fns(&self) {
        self.own_fns.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    }

    /// Whether the database's own code uses a session's state (`USES_SESSION`), as its watcher
    /// last found since the catalog changed; None while not known (FEEDBACK75.md, Q-1060; branch
    /// feedback86-89).
    #[inline]
    pub fn uses_session(&self) -> Option<bool> {
        let st = self.state.get()?;
        if st.changing.load(Relaxed) > 0 {
            return Some(true);
        }
        let said = st.said.load(Relaxed);
        if clock().saturating_sub(st.answered.load(Relaxed)) > STALE_MS {
            return None;
        }
        (said & 2 != 0 && said >> 2 == st.epoch.load(Relaxed)).then_some(said & 1 == 1)
    }

    /// The database's state, found now if it was not (`db_state`, on a connection of its own),
    /// which starts its watcher.
    pub fn state(&self) -> Result<&Arc<DbState>, String> {
        if let Some(st) = self.state.get() {
            return Ok(st);
        }
        let mut c = self.connect()?;
        let st = db_state(&self.config, &self.tls, &mut c);
        Ok(self.state.get_or_init(|| st))
    }

    /// `USES_SESSION` now, on a connection of the pool's, for tests and tools; nothing kept.
    pub fn ask_session_use(&self) -> Result<bool, String> {
        let mut c = self.checkout()?;
        let r = session_use(&mut c);
        self.give_back(c);
        r
    }

    /// Rings the watcher: the program changed the catalog.
    fn wake(st: &DbState) {
        let (m, cv) = &st.wake;
        *m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        cv.notify_all();
    }

    /// The database's catalog changed through the program (its migrations): checked again
    /// (FEEDBACK75.md, Q-1060; branch feedback86-89). Before anything needed the state (a
    /// script's, a program's start), nothing to tell: its first check comes after.
    pub fn catalog_changed(&self) {
        if let Some(st) = self.state.get() {
            st.epoch.fetch_add(1, Relaxed);
            Self::wake(st);
        }
    }

    /// A schema's statement of the program's is about to be sent: until `end_change`, every
    /// statement on the database counts it as using a session's state (FEEDBACK75.md, Q-1060, the
    /// fourth review; branch feedback86-89). False before anything needed the state (a script's
    /// schema, a program's at its start, which no watcher or reset depends on yet): nothing to end.
    pub fn begin_change(&self) -> bool {
        let Some(st) = self.state.get() else { return false };
        st.changing.fetch_add(1, Relaxed);
        st.epoch.fetch_add(1, Relaxed);
        true
    }

    /// The change `begin_change` announced is done (or its transaction ended): checked again.
    pub fn end_change(&self) {
        if let Some(st) = self.state.get() {
            st.epoch.fetch_add(1, Relaxed);
            st.changing.fetch_sub(1, Relaxed);
            Self::wake(st);
        }
    }

    /// Parses the URL and opens one connection to check it. TLS is required,
    /// and the server's certificate and name checked, for a server on
    /// another machine; it is used on this one when the server offers it.
    /// The URL can say otherwise as libpq's do (`sslmode`, `sslrootcert`,
    /// `sslcert`, `sslkey`); see `Tls`.
    pub fn open(url: &str) -> Result<Pool, String> {
        Pool::open_as(url, true)
    }

    /// `open`; with `make` false, the schema (`?schema=`) must exist.
    pub fn open_as(url: &str, make: bool) -> Result<Pool, String> {
        let Options { url, max, schema, tls } = take_options(url)?;
        let mut config: tokio_postgres::Config = url.parse().map_err(|e| url_refused(&url, e))?;
        let tls = tls.settle(&mut config)?;
        // Added to the URL's own `options`, which it replaced: `?options=-c statement_timeout=100`
        // was lost with `&schema=` (FEEDBACK55.md, Q-737; branch feedback55).
        if let Some(s) = &schema {
            let path = search_path(s);
            let options = match config.get_options() {
                Some(o) if !o.trim().is_empty() => format!("{} {}", o, path),
                _ => path,
            };
            config.options(&options);
        }
        let pool = Pool {
            config: config.clone().into(),
            async_config: config,
            tls,
            idle: Mutex::new((Vec::new(), 0)),
            freed: Condvar::new(),
            max,
            lanes: OnceLock::new(),
            own_fns: Mutex::new(HashMap::new()),
            state: OnceLock::new(),
            schema_name: schema.clone(),
            schema: Arc::default(),
        };
        let mut first = pool.checkout()?;
        // A tenant's schema is made when the program first uses it.
        if let Some(s) = &schema {
            let r = if make {
                first.batch(&format!("create schema if not exists \"{}\"", s))
            } else {
                match first.query("select 1 from pg_namespace where nspname = $1", &[Value::str(s)], Some(1)) {
                    Ok(rows) if rows.is_empty() => Err(format!("there is no schema {:?}", s)),
                    other => other.map(|_| ()),
                }
            };
            if let Err(e) = r {
                pool.give_back(first);
                return Err(e);
            }
        }
        pool.give_back(first);
        Ok(pool)
    }

    /// Makes the schema a URL names, or says false when it is there. Of two at once, the
    /// server lets one make it (FEEDBACK20.md, Q-165; branch feedback20-fixes). A database
    /// of its own (`postgres://host/app_{tenant}`) is made beforehand, so it only says.
    pub fn claim(url: &str) -> Result<bool, String> {
        let Options { url: plain, max, schema, tls } = take_options(url)?;
        let Some(schema) = schema else {
            return Pool::open_as(url, false).map(|_| false).or_else(|e| Err(format!("its database is made beforehand: {}", e)));
        };
        let mut config: tokio_postgres::Config = plain.parse().map_err(|e| url_refused(&plain, e))?;
        let tls = tls.settle(&mut config)?;
        let pool = Pool {
            config: config.clone().into(),
            async_config: config,
            tls,
            idle: Mutex::new((Vec::new(), 0)),
            freed: Condvar::new(),
            max,
            lanes: OnceLock::new(),
            own_fns: Mutex::new(HashMap::new()),
            // Only makes a schema, and is let go.
            state: OnceLock::new(),
            schema_name: Some(schema.clone()),
            schema: Arc::default(),
        };
        let mut c = pool.checkout()?;
        match c.batch(&format!("create schema \"{}\"", schema)) {
            Ok(()) => Ok(true),
            Err(e) if e.contains("already exists") => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn connect(&self) -> Result<Conn, String> {
        let client = self.config.connect(self.tls.clone()).map_err(|e| connect_failed(self.async_config.get_hosts(), self.async_config.get_ports(), self.async_config.get_dbname(), &e))?;
        let schema = (self.schema.clone(), self.schema.count.load(Relaxed));
        Ok(Conn { client, stmts: HashMap::new(), conflict: None, aside: false, money: None, typed: HashMap::new(), in_tx: false, broken: false, schema, owner: Owner::Nobody, dirty: false })
    }

    /// An idle connection or a new one, or None when all `max` are taken.
    pub fn try_checkout(&self) -> Result<Option<Conn>, String> {
        let mut g = self.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // One the server ended while it sat idle, as the client knows by now, is let go here,
        // not handed out to fail (FEEDBACK49.md, Q-601; found in review).
        while let Some(c) = g.0.pop() {
            if c.client.is_closed() {
                g.1 = g.1.saturating_sub(1);
                continue;
            }
            return Ok(Some(c));
        }
        if g.1 >= self.max {
            return Ok(None);
        }
        g.1 += 1;
        drop(g);
        self.connect().map(Some).inspect_err(|_| {
            self.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1 -= 1;
            self.freed.notify_one();
        })
    }

    /// A connection: an idle one, a new one, or the next one returned
    /// within `CHECKOUT_WAIT`, waiting on this thread. A request in the
    /// server waits without a thread instead (`db::checkout_for_tx`).
    pub fn checkout(&self) -> Result<Conn, String> {
        let until = Instant::now() + CHECKOUT_WAIT;
        loop {
            if let Some(c) = self.try_checkout()? {
                return Ok(c);
            }
            if Instant::now() >= until {
                return Err(self.none_free());
            }
            // In slices: one given back between the try and the wait is not
            // missed for long.
            let g = self.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = self.freed.wait_timeout(g, std::time::Duration::from_millis(50));
        }
    }

    /// Why no connection could be had.
    pub fn none_free(&self) -> String {
        format!(
            "no PostgreSQL connection free after {} s: all {} are in use (`?pool_size=N` in the URL allows more)",
            CHECKOUT_WAIT.as_secs(),
            self.max
        )
    }

    /// The connections requests in the server share (see `Lanes`).
    pub fn lanes(&self) -> Arc<Lanes> {
        self.lanes
            .get_or_init(|| {
                Arc::new(Lanes {
                    config: self.async_config.clone(),
                    tls: self.tls.clone(),
                    slots: (0..self.max).map(|_| Mutex::new(None)).collect(),
                    schema: self.schema.clone(),
                })
            })
            .clone()
    }

    /// A connection for work a request does while it may already hold one
    /// (a transaction's): Quillo's own tables, made or written apart. As
    /// `checkout`, but when every connection is taken it opens one more
    /// rather than wait, since the one it would wait for may be the
    /// caller's own.
    pub fn checkout_nested(&self) -> Result<Conn, String> {
        match self.try_checkout()? {
            Some(c) => Ok(c),
            None => self.connect().map(|c| Conn { aside: true, ..c }),
        }
    }

    /// A connection not to give back (one whose session could not be reset): closed, and
    /// its place in the pool freed.
    /// How many connections it holds at most.
    pub fn size(&self) -> usize {
        self.max
    }

    pub fn discard(&self, c: Conn) {
        drop(c);
        let mut g = self.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        g.1 = g.1.saturating_sub(1);
        drop(g);
        self.freed.notify_one();
    }

    pub fn give_back(&self, c: Conn) {
        if c.aside {
            return;
        }
        let mut g = self.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if c.broken || c.client.is_closed() {
            g.1 -= 1;
        } else {
            g.0.push(c);
        }
        drop(g);
        self.freed.notify_one();
    }
}

/// The connection option that makes `schema` where tables are looked for
/// and made.
fn search_path(schema: &str) -> String {
    format!("-c search_path=\"{}\"", schema)
}

/// A URL's options that are Quillo's, or that the driver does not read.
struct Options {
    url: String,
    max: usize,
    schema: Option<String>,
    tls: Tls,
}

/// Takes Quillo's own options out of the URL: `pool_size`, and `schema`
/// (`?schema={tenant}`: a schema per tenant in one database); and those
/// about TLS (see `Tls`), which the driver reads only in part.
fn take_options(url: &str) -> Result<Options, String> {
    let mut o = Options { url: url.to_string(), max: DEFAULT_POOL, schema: None, tls: Tls::default() };
    let Some((base, query)) = url.split_once('?') else { return Ok(o) };
    let mut rest = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let value = || crate::server::percent_decode(pair.split_once('=').map_or("", |(_, v)| v), false);
        match pair.split_once('=') {
            Some(("pool_size", v)) => {
                o.max = v.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| format!("bad pool_size: {}", v))?;
            }
            // For the tenants' list (see `TenantDbs`), not for the connection.
            Some(("open_tenants", v)) => {
                v.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| format!("bad open_tenants: {}", v))?;
            }
            Some(("schema", v)) => {
                if !crate::site::tenant_name_ok(v) {
                    return Err(format!("bad schema: {:?} (lowercase letters, digits, - and _)", v));
                }
                // Postgres's own: a tenant named `public` must not get the
                // schema everyone shares (a prefix, `schema=t_{tenant}`, avoids it).
                if v == "public" || v == "information_schema" || v.starts_with("pg_") {
                    return Err(format!("the schema {:?} is Postgres's own; prefix tenants' (schema=t_{{tenant}})", v));
                }
                o.schema = Some(v.to_string());
            }
            Some(("sslmode", v)) => {
                o.tls.mode = Some(match v {
                    "disable" => SslMode::Disable,
                    "prefer" => SslMode::Prefer,
                    "require" => SslMode::Require,
                    "verify-ca" => SslMode::VerifyCa,
                    "verify-full" => SslMode::VerifyFull,
                    _ => return Err(format!("bad sslmode: {:?} (disable, prefer, require, verify-ca or verify-full)", v)),
                })
            }
            // What the link's TLS may settle on, as an `http.*` call says it (FEEDBACK125.md,
            // Q-2033; branch feedback123-130; the user's decision of 2026-12-15).
            Some(("tls_min", v)) => {
                o.tls.min13 = Some(match v {
                    "1.2" => false,
                    "1.3" => true,
                    _ => return Err(format!("bad tls_min: {:?} (1.2 or 1.3)", v)),
                })
            }
            Some(("post_quantum", v)) => {
                o.tls.pq = match v {
                    "prefer" => false,
                    "require" => true,
                    _ => return Err(format!("bad post_quantum: {:?} (prefer or require)", v)),
                }
            }
            Some(("sslrootcert", _)) => o.tls.root = Some(value()),
            Some(("sslcert", _)) => o.tls.cert = Some(value()),
            Some(("sslkey", _)) => o.tls.key = Some(value()),
            _ => rest.push(pair),
        }
    }
    if o.tls.pq && o.tls.min13 == Some(false) {
        return Err("post_quantum=require with tls_min=1.2: TLS 1.2 has no post-quantum key exchange, so the link is on TLS 1.3 or it is not made; say one of the two".into());
    }
    o.url = if rest.is_empty() { base.to_string() } else { format!("{}?{}", base, rest.join("&")) };
    Ok(o)
}

// ---- TLS -----------------------------------------------------------------

/// rustls's connector, which also takes a name it cannot check (a Unix socket's, given as
/// "") and fails only if TLS is then tried: tokio-postgres asks for a connector for every
/// host, TLS or not, and rustls refused the socket's empty name, so no socket could be opened
/// (found by FEEDBACK49.md, Q-602, which made the failed `db.open` stop the program; branch
/// main).
#[derive(Clone)]
pub struct Connector(tokio_postgres_rustls::MakeRustlsConnect, Option<Arc<Held>>);

/// A link's floor, and who set it: what a handshake it ended is said with (FEEDBACK125.md,
/// Q-2033; branch feedback123-130). The server's alert alone ("received fatal alert:
/// ProtocolVersion") names neither the floor nor the way past it.
pub struct Held {
    floor: crate::tls::Floor,
    from: String,
    way_in: &'static str,
}

impl<S> tokio_postgres::tls::MakeTlsConnect<S> for Connector
where
    tokio_postgres_rustls::MakeRustlsConnect: tokio_postgres::tls::MakeTlsConnect<S>,
    <<tokio_postgres_rustls::MakeRustlsConnect as tokio_postgres::tls::MakeTlsConnect<S>>::TlsConnect as tokio_postgres::tls::TlsConnect<S>>::Future: Send + 'static,
{
    type Stream = <tokio_postgres_rustls::MakeRustlsConnect as tokio_postgres::tls::MakeTlsConnect<S>>::Stream;
    type TlsConnect = Named<<tokio_postgres_rustls::MakeRustlsConnect as tokio_postgres::tls::MakeTlsConnect<S>>::TlsConnect>;
    type Error = std::convert::Infallible;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error> {
        Ok(Named(self.0.make_tls_connect(domain).ok(), self.1.clone()))
    }
}

/// A connector for a host, or none for a name TLS cannot check.
pub struct Named<T>(Option<T>, Option<Arc<Held>>);

impl<S, T> tokio_postgres::tls::TlsConnect<S> for Named<T>
where
    T: tokio_postgres::tls::TlsConnect<S>,
    T::Future: Send + 'static,
{
    type Stream = T::Stream;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    type Future = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T::Stream, Self::Error>> + Send>>;

    fn connect(self, stream: S) -> Self::Future {
        match self.0 {
            Some(t) => {
                let f = t.connect(stream);
                let held = self.1;
                Box::pin(async move {
                    f.await.map_err(|e| {
                        let e: Self::Error = e.into();
                        match held.and_then(|h| h.floor.refusal(&e.to_string(), &h.from, h.way_in)) {
                            Some(words) => words.into(),
                            None => e,
                        }
                    })
                })
            }
            None => Box::pin(async { Err("TLS cannot check this host's name (a Unix socket has none): connect without TLS, sslmode=disable".into()) }),
        }
    }
}

/// libpq's `sslmode`, less `allow` (plain first, which leaves the
/// password to whoever answers).
#[derive(Debug, Clone, Copy, PartialEq)]
enum SslMode {
    /// No TLS.
    Disable,
    /// TLS if the server offers it. Someone in the middle can say it does
    /// not, so this is for servers on this machine.
    Prefer,
    /// TLS always, the certificate unchecked unless `sslrootcert` is given
    /// (then as `VerifyCa`). Nobody can read the connection, but someone in
    /// the middle can pose as the server.
    Require,
    /// TLS, with a certificate signed by a CA in `sslrootcert`, for any name.
    VerifyCa,
    /// TLS, with a certificate signed by a trusted CA, for the host's name.
    VerifyFull,
}

/// What a URL says about TLS, as libpq reads it: `sslmode`; `sslrootcert`,
/// a file of PEM certificates of the CAs to trust instead of the usual
/// public ones (a cloud's own, or a company's), or `system` for the
/// operating system's; and `sslcert` and `sslkey`, a certificate and its
/// key for servers that ask for one.
#[derive(Debug, Default, Clone, PartialEq)]
struct Tls {
    mode: Option<SslMode>,
    root: Option<String>,
    cert: Option<String>,
    key: Option<String>,
    /// `tls_min` as the URL said it (`Some(true)`: 1.3) and whether it said
    /// `post_quantum=require`: what the link's handshake may settle on, as an `http.*` call
    /// says it; with neither, TLS 1.3 under `--secure` (FEEDBACK125.md, Q-2033; branch
    /// feedback123-130).
    min13: Option<bool>,
    pq: bool,
}

/// How a server's certificate is checked.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Check {
    Nothing,
    Chain,
    ChainAndName,
}

impl Tls {
    /// The mode for these hosts. Postgres's own default, `prefer`, sends the
    /// password in the clear to anyone in the middle who says the server has
    /// no TLS; so for a server on another machine, TLS is required and its
    /// certificate checked (`verify-full`) unless the URL says otherwise.
    fn mode_for(&self, config: &tokio_postgres::Config) -> SslMode {
        use tokio_postgres::config::Host;
        let remote = config.get_hosts().iter().any(|h| match h {
            Host::Tcp(name) => !local_host(name),
            #[allow(unreachable_patterns)]
            _ => false,
        }) || config.get_hostaddrs().iter().any(|a| !a.is_loopback());
        // Over a Unix socket, as libpq has it, no TLS: it was tried, with the socket's path for
        // the server's name, and failed (found by FEEDBACK49.md, Q-602, which made a failed
        // `db.open` stop the program; branch main).
        #[cfg(unix)]
        let socket = !config.get_hosts().is_empty() && config.get_hosts().iter().all(|h| matches!(h, Host::Unix(_)));
        #[cfg(not(unix))]
        let socket = false;
        match self.mode {
            Some(m) => m,
            None if socket => SslMode::Disable,
            None if remote || self.root.as_deref() == Some("system") => SslMode::VerifyFull,
            // A URL that holds the link's TLS asks for TLS: `prefer` would take a server
            // on this machine that has none, in the clear (FEEDBACK125.md, Q-2033; branch
            // feedback123-130).
            None if self.strict() => SslMode::Require,
            None => SslMode::Prefer,
        }
    }

    /// Whether the URL holds the link to more than TLS 1.2: `tls_min=1.3` or
    /// `post_quantum=require`.
    fn strict(&self) -> bool {
        self.pq || self.min13 == Some(true)
    }

    /// The floor of the link's handshake: the URL's, else the run's (`--secure`).
    fn floor(&self) -> crate::tls::Floor {
        crate::tls::Floor::said(self.min13, self.pq)
    }

    /// What set the floor, for a refusal's words.
    fn floor_from(&self) -> String {
        match (self.pq, self.min13) {
            (true, _) => "the URL (`post_quantum=require`)".to_string(),
            (false, Some(true)) => "the URL (`tls_min=1.3`)".to_string(),
            _ => crate::policy::secure_from(),
        }
    }

    /// What the certificate is checked for in `mode`. As libpq does, a root
    /// certificate given makes `prefer` and `require` check the chain.
    fn check(&self, mode: SslMode) -> Check {
        match mode {
            SslMode::VerifyFull => Check::ChainAndName,
            SslMode::VerifyCa => Check::Chain,
            SslMode::Prefer | SslMode::Require if self.root.is_some() => Check::Chain,
            _ => Check::Nothing,
        }
    }

    /// Sets the driver's mode in `config`, and makes the TLS connector.
    fn settle(&self, config: &mut tokio_postgres::Config) -> Result<Connector, String> {
        use tokio_postgres::config::SslMode as Driver;
        let mode = self.mode_for(config);
        // A link with no TLS, or one that may end without it, cannot be held to one
        // (FEEDBACK125.md, Q-2033; branch feedback123-130).
        if self.strict() && matches!(mode, SslMode::Disable | SslMode::Prefer) {
            let word = if self.pq { "post_quantum=require" } else { "tls_min=1.3" };
            return Err(match self.mode {
                Some(SslMode::Prefer) => format!("{} with sslmode=prefer: a server with no TLS would be taken in the clear; say sslmode=require or more", word),
                Some(_) => format!("{} with sslmode=disable: the link has no TLS to hold", word),
                None => format!("{}: a link over a Unix socket has no TLS to hold; leave it out", word),
            });
        }
        config.ssl_mode(match mode {
            SslMode::Disable => Driver::Disable,
            SslMode::Prefer => Driver::Prefer,
            _ => Driver::Require,
        });
        let floor = self.floor();
        // The words of a handshake the floor ended, made where there is a floor.
        let held = (floor != crate::tls::Floor::default()).then(|| Arc::new(Held { floor, from: self.floor_from(), way_in: if self.strict() { "" } else { crate::tls::WAY_IN_URL } }));
        self.client_config(mode).map(|c| Connector(tokio_postgres_rustls::MakeRustlsConnect::new(c), held))
    }

    fn client_config(&self, mode: SslMode) -> Result<rustls::ClientConfig, String> {
        // The versions and the key exchanges the link's floor leaves (FEEDBACK125.md, Q-2033;
        // branch feedback123-130): the provider's own, and both versions, without one.
        let floor = self.floor();
        let provider = floor.provider();
        let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(floor.versions())
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(self.verifier(mode, provider)?);
        match (&self.cert, &self.key) {
            (None, None) => Ok(builder.with_no_client_auth()),
            (Some(cert), Some(key)) => {
                use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
                let chain = CertificateDer::pem_file_iter(cert)
                    .and_then(|certs| certs.collect::<Result<Vec<_>, _>>())
                    .map_err(|e| format!("sslcert {}: {}", cert, e))?;
                crate::tls::db_key_private("sslkey", key)?;
                let key = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("sslkey {}: {}", key, e))?;
                builder.with_client_auth_cert(chain, key).map_err(|e| format!("sslcert and sslkey: {}", e))
            }
            _ => Err("sslcert and sslkey go together: a certificate, and its key".into()),
        }
    }

    /// What checks the server's certificate in `mode`.
    fn verifier(&self, mode: SslMode, provider: Arc<rustls::crypto::CryptoProvider>) -> Result<Arc<dyn rustls::client::danger::ServerCertVerifier>, String> {
        let check = self.check(mode);
        // libpq's rules, which keep a weak check from passing for a strong one.
        if self.root.as_deref() == Some("system") && mode != SslMode::VerifyFull {
            return Err(format!("sslrootcert=system needs sslmode=verify-full, not {:?}", mode));
        }
        if check == Check::Chain && self.root.is_none() {
            return Err("sslmode=verify-ca needs sslrootcert, the CA certificates to check the server's against".into());
        }
        let algs = provider.signature_verification_algorithms;
        Ok(match check {
            Check::ChainAndName => rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(self.roots()?), provider)
                .build()
                .map_err(|e| e.to_string())?,
            Check::Chain => Arc::new(Verifier { roots: Some(Arc::new(self.roots()?)), algs }),
            Check::Nothing => Arc::new(Verifier { roots: None, algs }),
        })
    }

    /// The CAs whose certificates are trusted: those in `sslrootcert`, the
    /// system's, or the usual public ones.
    fn roots(&self) -> Result<rustls::RootCertStore, String> {
        use rustls::pki_types::{pem::PemObject, CertificateDer};
        let mut roots = rustls::RootCertStore::empty();
        match self.root.as_deref() {
            None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
            Some("system") => {
                let found = rustls_native_certs::load_native_certs();
                roots.add_parsable_certificates(found.certs);
                if roots.is_empty() {
                    return Err(format!("sslrootcert=system: no CA certificates found on this system{}", found.errors.first().map(|e| format!(" ({})", e)).unwrap_or_default()));
                }
            }
            Some(path) => {
                let certs = CertificateDer::pem_file_iter(path)
                    .and_then(|certs| certs.collect::<Result<Vec<_>, _>>())
                    .map_err(|e| format!("sslrootcert {}: {}", path, e))?;
                for c in certs {
                    roots.add(c).map_err(|e| format!("sslrootcert {}: {}", path, e))?;
                }
                if roots.is_empty() {
                    return Err(format!("sslrootcert {}: no PEM certificates in it", path));
                }
            }
        }
        Ok(roots)
    }
}

/// Checks a server's certificate for `verify-ca` (signed by one of `roots`,
/// whatever name it is for), or not at all (`require` without a root
/// certificate). Either way the server proves in the handshake that it
/// holds the certificate's key.
#[derive(Debug)]
struct Verifier {
    roots: Option<Arc<rustls::RootCertStore>>,
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl rustls::client::danger::ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _name: &rustls::pki_types::ServerName<'_>,
        _ocsp: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if let Some(roots) = &self.roots {
            let cert = rustls::server::ParsedCertificate::try_from(end_entity)?;
            rustls::client::verify_server_cert_signed_by_trust_anchor(&cert, roots, intermediates, now, self.algs.all)?;
        }
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// The server's message for a database error, else the error itself.
fn describe(e: &postgres::Error) -> String {
    match e.as_db_error() {
        Some(db) => {
            let mut s = db.message().to_string();
            // Where in the statement, and the server's hint, as psql shows them: both were dropped
            // (FEEDBACK108.md, Q-1658; branch feedback107-109). The place is in characters from 1,
            // of the text sent (`said` gives it in the program's).
            if let Some(postgres::error::ErrorPosition::Original(n)) = db.position() {
                s.push_str(&format!(", at character {}", n));
            }
            if let Some(d) = db.detail() {
                s.push_str(&format!(" ({})", d));
            }
            if let Some(h) = db.hint() {
                s.push_str(&format!(" ({})", h));
            }
            // Its SQLSTATE, which `db.error_kind` reads: the words are in the server's language
            // (FEEDBACK43.md, Q-493; branch feedback40-43).
            s.push_str(&format!(" [{}]", db.code().code()));
            s
        }
        None => {
            let mut s = e.to_string();
            let mut src = e.source();
            while let Some(inner) = src {
                s.push_str(&format!(": {}", inner));
                src = inner.source();
            }
            if s.contains("UnknownIssuer") {
                s.push_str(" (the server's certificate is signed by a CA not among those trusted: give its CA's certificates with sslrootcert=/path/to/ca.pem)");
            }
            s
        }
    }
}

/// Why a connection to the server could not be made, with where it was tried: "cannot connect to
/// PostgreSQL at localhost:5432 (database app): connection refused: is the server running, on that
/// port?" (FEEDBACK108.md, Q-1660; branch feedback107-109). The server's own refusal (a password,
/// a database not there) as it said it, with its code; else the driver's words, kept whole where
/// they have none here.
#[cold]
#[inline(never)]
pub(crate) fn connect_failed(hosts: &[tokio_postgres::config::Host], ports: &[u16], db: Option<&str>, e: &postgres::Error) -> String {
    let port = |i: usize| ports.get(i).or(ports.first()).copied().unwrap_or(5432);
    // A password with an `@` left unescaped, which the driver reads into the host: only what
    // follows its last `@`, never the password's tail (FEEDBACK108.md, Q-1660; branch feedback107-109).
    let shown = |name: &str| {
        let h = name.rsplit_once('@').map_or(name, |(_, h)| h);
        // An IPv6 address in brackets, as a URL writes it: `[::1]:5432` (found in review).
        if h.contains(':') && !h.starts_with('[') { format!("[{}]", h) } else { h.to_string() }
    };
    let at_sign = hosts.iter().any(|h| matches!(h, tokio_postgres::config::Host::Tcp(n) if n.contains('@')));
    let places: Vec<String> = hosts
        .iter()
        .enumerate()
        .map(|(i, h)| match h {
            tokio_postgres::config::Host::Tcp(name) => format!("{}:{}", shown(name), port(i)),
            #[cfg(unix)]
            tokio_postgres::config::Host::Unix(dir) => format!("the socket {}/.s.PGSQL.{}", dir.display(), port(i)),
        })
        .collect();
    let at = if places.is_empty() { format!("localhost:{}", port(0)) } else { places.join(" or ") };
    let first = hosts.first().map_or_else(|| "localhost".to_string(), |h| match h {
        tokio_postgres::config::Host::Tcp(name) => shown(name),
        #[cfg(unix)]
        tokio_postgres::config::Host::Unix(_) => "localhost".into(),
    });
    let said = describe(e);
    let why = match e.as_db_error() {
        // What the driver read as the host had an `@`: the user or password's own, unescaped,
        // never shown (found in review).
        _ if at_sign => "the URL's user or password has an `@`, which must be written `%40`".to_string(),
        Some(_) => said,
        None => match crate::fetch::net_words(&format!("postgres://{}:{}", first, port(0)), &said, false) {
            Some(w) if w == "connection refused" => "connection refused: is the server running, on that port?".to_string(),
            // A host not found; a certificate's failure is the driver's, with the URL's own advice.
            Some(w) if w.starts_with("no address found") => w,
            _ => said,
        },
    };
    match db {
        Some(d) => format!("{}PostgreSQL at {} (database {}): {}", crate::db::CANNOT_CONNECT, at, d, why),
        None => format!("{}PostgreSQL at {}: {}", crate::db::CANNOT_CONNECT, at, why),
    }
}

/// The options a PostgreSQL URL takes: the driver's, and Quillo's own (`take_options`).
const URL_OPTIONS: &[&str] = &[
    "sslmode", "schema", "pool_size", "options", "sslrootcert", "sslcert", "sslkey", "tls_min", "post_quantum", "open_tenants", "user", "password", "dbname",
    "application_name", "sslnegotiation", "host", "hostaddr", "port", "connect_timeout", "tcp_user_timeout", "keepalives",
    "keepalives_idle", "keepalives_interval", "keepalives_retries", "target_session_attrs", "channel_binding", "load_balance_hosts",
];

/// What part of a PostgreSQL URL the driver refused (`e`, "invalid connection string" for any):
/// a port that is no number, an option it does not take; else the driver's words (FEEDBACK108.md,
/// Q-1668; branch feedback107-109). Never the URL itself, which may hold a password.
#[cold]
#[inline(never)]
fn url_refused(url: &str, e: impl std::fmt::Display) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let (authority, query) = {
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let q = rest.split_once('?').map_or("", |(_, q)| q);
        (&rest[..end], q)
    };
    let hosts = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    for h in hosts.split(',') {
        // After an IPv6 address's brackets.
        let tail = h.rsplit_once(']').map_or(h, |(_, t)| t);
        if let Some((_, p)) = tail.rsplit_once(':') {
            if !p.is_empty() && p.parse::<u16>().is_err() {
                // With no `user@`, `postgres://me:secret` reads as a host and a port: the text is
                // not shown, as it may be a password (FEEDBACK108.md, Q-1668; branch feedback107-109).
                if !authority.contains('@') {
                    return "the port in the PostgreSQL URL is not a number from 0 to 65535".to_string();
                }
                let p: String = p.chars().take(40).collect();
                return format!("the port in the PostgreSQL URL, `{}`, is not a number from 0 to 65535", p);
            }
        }
    }
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let k = pair.split_once('=').map_or(pair, |(k, _)| k);
        if !URL_OPTIONS.contains(&k) {
            let k: String = k.chars().take(40).collect();
            if k == "pool_max" {
                let n = pair.split_once('=').map(|(_, v)| v).filter(|v| v.parse::<usize>().is_ok()).unwrap_or("8");
                return format!("`pool_max` is MySQL's: on PostgreSQL write `pool_size={}`", n);
            }
            return format!("the PostgreSQL URL has no option `{}` (it takes sslmode, schema, pool_size, options, …)", k);
        }
    }
    format!("bad Postgres URL: {}", crate::fetch::scrub_credentials(&e.to_string()))
}

/// A statement's failure `e`, said of the statement as the program wrote it (`scan`) with the
/// values it gave (`params`): the place in its text, not in the one sent, where Quillo wrote
/// `$1` for `?` (Q-1658); a value of the wrong type by its number from 1 and its column, where the
/// driver counted from 0 (Q-1663); more than one statement, as SQLite says it (Q-1666); text in
/// double quotes, which PostgreSQL reads as a column's name (Q-1667) (FEEDBACK108.md; branch
/// feedback107-109). Only for one that failed.
#[cold]
#[inline(never)]
fn said(e: String, scan: &crate::sql::Scan, params: &[Value]) -> String {
    use crate::sql::Dialect::Postgres;
    if let Some(rest) = e.strip_prefix("error serializing parameter ") {
        let (n, why) = rest.split_once(": ").unwrap_or((rest, ""));
        if let Ok(i) = n.parse::<usize>() {
            let slot = scan.native_slot(i);
            let ty = why.rsplit_once(" as ").map_or("", |(_, t)| t);
            if !why.starts_with("cannot send ") {
                return format!("value {}: {}", slot, why);
            }
            let Some(v) = scan.given(slot, params) else { return e };
            let (kind, make) = match ty {
                "int2" | "int4" | "int8" => ("an int", Some("int")),
                "float4" | "float8" => ("a float", Some("float")),
                "numeric" => ("a dec", Some("dec")),
                "bool" => ("a bool", None),
                _ => ("", None),
            };
            let shown = crate::interp::short(v);
            let what = match (crate::sql::column_of(Postgres, &scan.sql, slot), kind.is_empty()) {
                (Some(c), false) => format!("{} is {} column ({})", c, kind, ty),
                (Some(c), true) => format!("{} is a {} column", c, ty),
                (None, false) => format!("PostgreSQL takes {} ({}) there", kind, ty),
                (None, true) => format!("PostgreSQL takes a {} there", ty),
            };
            // Past the column's range no `int(...)` helps: its range, said (found in review).
            let range = match ty {
                "int2" => Some((i16::MIN as i64, i16::MAX as i64)),
                "int4" => Some((i32::MIN as i64, i32::MAX as i64)),
                "int8" => Some((i64::MIN, i64::MAX)),
                _ => None,
            };
            let fits = |(lo, hi): (i64, i64)| match v {
                // An f64 at or past 2^63 is past i64's range (which `as f64` rounds up to).
                Value::Float(f) => f.is_finite() && f.trunc() >= lo as f64 && f.trunc() <= hi as f64 && f.trunc() < 9.223372036854775807e18,
                Value::Dec(d) => d.trunc_i64().is_some_and(|i| lo <= i && i <= hi),
                _ => true,
            };
            let pass = match (make, range) {
                (_, Some(r)) if !fits(r) => format!(": it is past {}'s range, {} to {}", ty, r.0, r.1),
                (Some(f), _) => format!(": pass `{}({})`, or a number", f, shown),
                (None, _) => String::new(),
            };
            return format!("value {} is the {} {}, and {}{}", slot, v.type_name(), shown, what, pass);
        }
        return e;
    }
    let Some(head) = e.strip_suffix(']').and_then(|x| x.rsplit_once(" [")) else { return e };
    let (msg, code) = head;
    // More than one statement: no place, as a syntax error would have.
    if code == "42601" && scan.stmts.len() > 1 && !msg.contains(", at character ") {
        return format!("{} [{}]", crate::db::MORE_THAN_ONE, code);
    }
    let Some((before, after)) = msg.split_once(", at character ") else { return e };
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    let Ok(n) = digits.parse::<usize>() else { return e };
    let sent = scan.native();
    let at = written_at(scan, sent, n);
    let mut out = format!("{}, at character {}{}", before, at, &after[digits.len()..]);
    if code == "42703" {
        let byte = scan.sql.char_indices().nth(at.saturating_sub(1)).map_or(scan.sql.len(), |(b, _)| b);
        if let Some(name) = crate::sql::quoted_text_at(Postgres, &scan.sql, byte) {
            out = format!("{} {}", out, crate::sql::double_quoted_hint(&name));
        }
    }
    format!("{} [{}]", out, code)
}

/// `said`, of the text `sql` read again (kept: one look-up).
#[cold]
#[inline(never)]
fn said_of(e: String, sql: &str, params: &[Value]) -> String {
    said(e, &crate::sql::scan(crate::sql::Dialect::Postgres, sql), params)
}

/// The character (from 1) of the program's text that character `n` of the text sent (`sent`, with
/// `$1` where it wrote `?` or `:name`) is.
fn written_at(scan: &crate::sql::Scan, sent: &str, n: usize) -> usize {
    let written: &str = &scan.sql;
    if sent == written {
        return n;
    }
    let target = sent.char_indices().nth(n.saturating_sub(1)).map_or(sent.len(), |(b, _)| b);
    let (mut w, mut s) = (0usize, 0usize);
    let mut byte = None;
    for &(start, end, _) in scan.marks() {
        let seg = start.saturating_sub(w);
        if target < s + seg {
            byte = Some(w + (target - s));
            break;
        }
        s += seg;
        // `$` and its digits, in the text sent.
        let len = 1 + sent.get(s + 1..).map_or(0, |r| r.bytes().take_while(u8::is_ascii_digit).count());
        if target < s + len {
            byte = Some(start);
            break;
        }
        s += len;
        w = end;
    }
    let byte = byte.unwrap_or(w + target.saturating_sub(s)).min(written.len());
    written[..byte].chars().count() + 1
}

// ---- running SQL ---------------------------------------------------------

/// A pool's schema changes (`Pool::schema`): how many, and the names each touched (None: any),
/// the last `SCHEMA_LOG` of them.
#[derive(Default)]
pub struct Schema {
    count: AtomicU64,
    log: Mutex<std::collections::VecDeque<(u64, Option<Vec<Box<str>>>)>>,
}

/// How many schema changes a pool remembers the names of; one further behind lets go all.
const SCHEMA_LOG: usize = 64;

impl Schema {
    /// A change to the tables, views or functions `names` (lower case; None: any).
    fn note(&self, names: Option<Vec<Box<str>>>) {
        let mut log = self.log.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = self.count.load(Relaxed) + 1;
        log.push_back((n, names));
        if log.len() > SCHEMA_LOG {
            log.pop_front();
        }
        self.count.store(n, Relaxed);
    }

    /// The names changed since count `seen`; None: any (one said so, or it is too far back).
    fn since(&self, seen: u64) -> Option<Vec<Box<str>>> {
        let log = self.log.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if log.front().map_or(true, |(n, _)| *n > seen + 1) {
            return None;
        }
        let mut out = Vec::new();
        for (_, names) in log.iter().filter(|(n, _)| *n > seen) {
            out.extend(names.as_ref()?.iter().cloned());
        }
        Some(out)
    }

    /// What a statement changed, if it changed a schema (see `sql::Scan::ddl`).
    fn changed_by(&self, scan: &crate::sql::Scan) {
        if let Some(names) = scan.ddl() {
            self.note(names.map(<[Box<str>]>::to_vec));
        }
    }

    /// After a kept statement was refused as prepared before a change: what it reads changed.
    fn refused(&self, scan: &crate::sql::Scan) {
        let names: Vec<Box<str>> = touched(scan).map(|t| t.to_lowercase().into_boxed_str()).collect();
        self.note((!names.is_empty()).then_some(names));
    }
}

/// The tables and functions a statement reads, writes or calls (tables in lower case, names
/// as PostgreSQL folds them).
fn touched(scan: &crate::sql::Scan) -> impl Iterator<Item = &str> + '_ {
    scan.tables.reads.iter().chain(&scan.tables.writes).map(String::as_str).chain(scan.calls.iter().map(|c| &**c))
}

/// Whether the statement kept as `sql` touches any of `names`. A schema's statement itself
/// (`drop table if exists x` run each time) keeps no plan of its tables, and is kept.
fn touches(sql: &str, names: &[Box<str>]) -> bool {
    let scan = crate::sql::scan(crate::sql::Dialect::Postgres, sql);
    let found = scan.ddl().is_none() && touched(&scan).any(|t| names.iter().any(|n| n.eq_ignore_ascii_case(t)));
    found
}

/// Lets go the statements kept that touch what changed since `seen` (all, when not known).
fn let_go<V>(schema: &Schema, seen: u64, stmts: &mut HashMap<String, V>, typed: &mut HashMap<String, Option<V>>) {
    match schema.since(seen) {
        None => {
            stmts.clear();
            typed.clear();
        }
        Some(names) => {
            stmts.retain(|k, _| !touches(k, &names));
            typed.retain(|k, _| !touches(k.split_once('\0').map_or(k.as_str(), |(_, s)| s), &names));
        }
    }
}

impl Conn {
    /// Before Quillo's own statements (its tables, a migration) on a connection someone's
    /// statement ran on: set back where the database uses a session's state, is not known to use
    /// none, or did when that statement ran, so that neither a role nor a `search_path` left there
    /// reaches them (FEEDBACK75.md, Q-1060, the sixth review; branch feedback86-89).
    pub fn set_back_if_used(&mut self, uses: Option<bool>) -> Result<(), String> {
        if self.owner != Owner::Nobody && (uses != Some(false) || self.dirty) {
            self.batch(LANE_RESET)?;
            self.owner = Owner::Nobody;
            self.dirty = false;
        }
        Ok(())
    }

    /// Its statements on what changed let go, when the pool's tables changed since they were
    /// prepared.
    fn current(&mut self) {
        let now = self.schema.0.count.load(Relaxed);
        if now != self.schema.1 {
            let_go(&self.schema.0, self.schema.1, &mut self.stmts, &mut self.typed);
            self.schema.1 = now;
        }
    }

    fn prepare(&mut self, sql: &str) -> Result<postgres::Statement, String> {
        if let Some(s) = self.stmts.get(sql) {
            return Ok(s.clone());
        }
        let s = self.client.prepare(sql).map_err(|e| self.failed(&e))?;
        if kept_is_full(&self.stmts, sql.len()) {
            self.stmts.clear();
        }
        self.stmts.insert(sql.to_string(), s.clone());
        Ok(s)
    }

    /// Prepares `sql` for `params`, casting from text where needed, and with the types of
    /// values PostgreSQL would take as text declared (`declared`); and the statement as
    /// PostgreSQL inferred it, whose types say how a value goes as text (`PgParam`).
    fn statement(&mut self, sql: &str, params: &[Value]) -> Result<(postgres::Statement, postgres::Statement), String> {
        self.current();
        let stmt = self.prepare(sql)?;
        let want = stmt.params().len();
        if want != params.len() {
            return Err(crate::sql::wrong_count(want, params.len()));
        }
        let casts = casts_for(sql, stmt.params());
        if let Some(types) = declared(stmt.params(), params) {
            if let Some(s) = self.typed(casts.as_deref().unwrap_or(sql), types)? {
                return Ok((s, stmt));
            }
        }
        match casts {
            None => Ok((stmt.clone(), stmt)),
            Some(cast_sql) => Ok((self.prepare(&cast_sql)?, stmt)),
        }
    }

    /// After PostgreSQL said a kept statement's plan no longer fits its tables ("cached plan
    /// must not change result type", once an `alter table` changed them, here or from another
    /// server): this connection's statements are let go, to be prepared again. Whether to try
    /// once more: not in a transaction, which the error ended. Each request on the connection
    /// failed until the server restarted (FEEDBACK55.md, Q-745; branch feedback55).
    fn replanned(&mut self, e: &postgres::Error, scan: &crate::sql::Scan) -> bool {
        if !plan_changed(e) {
            return false;
        }
        self.schema.0.refused(scan);
        self.current();
        !self.in_tx
    }

    /// `sql` prepared with the types `declared` gives, or with those of them PostgreSQL takes
    /// (not `x = ?` with a text column and an int), or None for none: worked out once, and kept.
    fn typed(&mut self, sql: &str, (sent, mut want): (Vec<Type>, Vec<Type>)) -> Result<Option<postgres::Statement>, String> {
        let key = typed_key(sql, &want);
        if let Some(s) = self.typed.get(&key) {
            return Ok(s.clone());
        }
        let mut s = None;
        for _ in 0..TRIES {
            match self.probe(sql, &want)? {
                Ok(st) => {
                    s = Some(st);
                    break;
                }
                Err(at) => {
                    if !as_sent_near(sql, at, &sent, &mut want) {
                        break;
                    }
                }
            }
        }
        if kept_is_full(&self.typed, key.len()) {
            self.typed.clear();
        }
        self.typed.insert(key, s.clone());
        Ok(s)
    }

    /// `sql` prepared with these types, or where PostgreSQL's refusal points (see `typed`). In
    /// a transaction it is tried in a savepoint, as a statement that fails to prepare ends the
    /// transaction.
    fn probe(&mut self, sql: &str, types: &[Type]) -> Result<Result<postgres::Statement, Option<usize>>, String> {
        if self.in_tx {
            self.client.batch_execute("savepoint quillo_types").map_err(|e| self.failed(&e))?;
        }
        let s = self.client.prepare_typed(sql, types).map_err(|e| refused_at(&e));
        if self.in_tx {
            let back = if s.is_ok() { "release savepoint quillo_types" } else { "rollback to savepoint quillo_types; release savepoint quillo_types" };
            self.client.batch_execute(back).map_err(|e| self.failed(&e))?;
        }
        Ok(s)
    }

    pub fn query(&mut self, sql: &str, params: &[Value], limit: Option<usize>) -> Result<Vec<Value>, String> {
        self.query_written(sql, params, limit).map_err(|e| said_of(e, sql, params))
    }

    fn query_written(&mut self, sql: &str, params: &[Value], limit: Option<usize>) -> Result<Vec<Value>, String> {
        let (scan, params) = translate(sql, params)?;
        let sql = scan.native();
        let mut again = true;
        let rows = loop {
            let (stmt, inferred) = self.statement(sql, &params)?;
            let args = pg_params(&params, &inferred, &scan);
            let refs: Vec<&(dyn ToSql + Sync)> = args.iter().map(|a| a as &(dyn ToSql + Sync)).collect();
            match self.client.query(&stmt, &refs) {
                Ok(rows) => break rows,
                Err(e) if again && self.replanned(&e, &scan) => again = false,
                Err(e) => return Err(self.failed(&e)),
            }
        };
        let digits = match (has_money(&rows), self.money) {
            (false, _) => 2,
            (true, Some(d)) => d,
            (true, None) => {
                let d = money_digits(self.client.query_one(MONEY_DIGITS, &[]).map_err(|e| self.failed(&e)))?;
                *self.money.insert(d)
            }
        };
        values(&rows, limit, digits)
    }

    /// `{ changes, last_id }`; Postgres has no last insert id, so use
    /// `insert ... returning id` with `db.one` for that. `changes` as the other databases count
    /// them: 0 for a statement that reads (PostgreSQL counted a `select`'s rows), and a
    /// script's last statement's, where it was null (FEEDBACK55.md, Q-753; branch feedback55).
    pub fn exec(&mut self, sql: &str, params: &[Value]) -> Result<Value, String> {
        self.exec_written(sql, params).map_err(|e| said_of(e, sql, params))
    }

    fn exec_written(&mut self, sql: &str, params: &[Value]) -> Result<Value, String> {
        let scan = crate::sql::scan(crate::sql::Dialect::Postgres, sql);
        let changes = if params.is_empty() && scan.stmts.len() > 1 {
            let r = self.client.simple_query(sql);
            last_count(&scan, &r.map_err(|e| self.failed(&e))?)
        } else {
            let params = scan.values(params)?;
            let mut again = true;
            let n = loop {
                let (stmt, inferred) = self.statement(scan.native(), &params)?;
                let args = pg_params(&params, &inferred, &scan);
                let refs: Vec<&(dyn ToSql + Sync)> = args.iter().map(|a| a as &(dyn ToSql + Sync)).collect();
                match self.client.execute(&stmt, &refs) {
                    Ok(n) => break n,
                    Err(e) if again && self.replanned(&e, &scan) => again = false,
                    Err(e) => return Err(self.failed(&e)),
                }
            };
            if scan.reads() { 0 } else { n as i64 }
        };
        self.schema.0.changed_by(&scan);
        Ok(exec_result(changes))
    }

    pub fn batch(&mut self, sql: &str) -> Result<(), String> {
        let r = self.client.batch_execute(sql);
        // A migration's schema.
        if r.is_ok() {
            self.schema.0.changed_by(&crate::sql::scan(crate::sql::Dialect::Postgres, sql));
        }
        // Quillo's own `begin`, `commit`, `prepare transaction`... (the program's are refused).
        // One that failed leaves it as it was, but a `commit` ends the transaction anyway.
        let after = in_tx_after(self.in_tx, sql);
        self.in_tx = if r.is_ok() { after } else { self.in_tx && after };
        r.map_err(|e| self.failed(&e))
    }

    /// The error's message; a serialization failure or a deadlock (SQLSTATE
    /// 40001, 40P01) is also noted, when watching, for the transaction to
    /// run again.
    fn failed(&mut self, e: &postgres::Error) -> String {
        use postgres::error::SqlState;
        if e.is_closed() || e.as_db_error().is_none() || e.code().is_some_and(|c| c.code().starts_with("57P") || c.code().starts_with("08")) {
            self.broken = true;
        }
        if let (Some(c), Some(code)) = (self.conflict.as_mut(), e.code()) {
            if *code == SqlState::T_R_SERIALIZATION_FAILURE || *code == SqlState::T_R_DEADLOCK_DETECTED {
                *c = true;
            }
        }
        describe(e)
    }

    /// Starts (or stops) noting conflicts with other transactions.
    pub fn watch_conflicts(&mut self, on: bool) {
        self.conflict = on.then_some(false);
    }

    /// Whether a statement failed because of another transaction since
    /// `watch_conflicts(true)`.
    pub fn conflicted(&self) -> bool {
        self.conflict == Some(true)
    }
}

/// How many decimals PostgreSQL's `money` has on a connection: those of its `lc_monetary`'s
/// currency (2 for dollars, 0 for yen, 3 for dinars). The binary value is a count of that
/// unit, which was read as cents whatever the currency: ￥1,234 came back as 12.34
/// (FEEDBACK50.md, Q-625; branch feedback50-fixes).
const MONEY_DIGITS: &str = "select scale(1::money::numeric)";

fn money_digits<E: std::fmt::Display>(row: Result<postgres::Row, E>) -> Result<u32, String> {
    let scale: i32 = row.map_err(|e| e.to_string())?.try_get(0).map_err(|e| e.to_string())?;
    Ok(scale.clamp(0, 28) as u32)
}

/// `money_digits`, from a simple query's answer.
fn money_digits_text(got: Result<Vec<tokio_postgres::SimpleQueryMessage>, tokio_postgres::Error>) -> Result<u32, String> {
    let got = got.map_err(|e| describe(&e))?;
    let scale = got.iter().find_map(|m| match m {
        tokio_postgres::SimpleQueryMessage::Row(r) => r.get(0).and_then(|v| v.parse::<i32>().ok()),
        _ => None,
    });
    Ok(scale.ok_or("no money scale")?.clamp(0, 28) as u32)
}

/// Whether a result has a `money` column.
fn has_money(rows: &[postgres::Row]) -> bool {
    rows.first().map_or(false, |r| r.columns().iter().any(|c| *c.type_() == Type::MONEY))
}

thread_local! {
    /// The `money` decimals of the connection whose rows are being read (`values`).
    static MONEY: std::cell::Cell<u32> = const { std::cell::Cell::new(2) };
}

/// Rows as maps of column name to value; a `money` value with `digits` decimals.
fn values(rows: &[postgres::Row], limit: Option<usize>, digits: u32) -> Result<Vec<Value>, String> {
    MONEY.with(|m| m.set(digits));
    // The rows' list and each text compared with `--max-memory` as they are made from what the
    // driver read (FEEDBACK71.md, Q-977; branch security). The driver's own rows are read whole
    // first, and are not.
    let n = rows.len().min(limit.unwrap_or(usize::MAX));
    crate::value::list_of(n).map_err(|_| crate::db::ROWS_OVER.to_string())?;
    let mut out = Vec::with_capacity(n);
    // More than a page's few rows share their keys (FEEDBACK140.md, Q-1706; branch shared-keys).
    let keys = if n > crate::value::ROWS_APART { crate::value::RowKeys::of(rows[0].columns().iter().map(|c| c.name().into()).collect()) } else { None };
    for row in rows.iter().take(limit.unwrap_or(usize::MAX)) {
        let mut m = crate::value::RowMaker::new(keys.clone(), row.len());
        for (i, col) in row.columns().iter().enumerate() {
            let v: PgValue = row.try_get(i).map_err(|e| match e.source() {
                // A JSON value past the limit (`json_cell`).
                Some(why) if why.to_string() == crate::db::ROWS_OVER => crate::db::ROWS_OVER.to_string(),
                _ => describe(&e),
            })?;
            if let Value::Str(t) | Value::Css(t) = &v.0 {
                crate::httpd::making(t.len()).map_err(|_| crate::db::ROWS_OVER.to_string())?;
            }
            m.put(col.name(), v.0);
        }
        out.push(Value::map(m.done()));
    }
    Ok(out)
}

/// The cast-from-text rewrite of `sql` that `statement` needs for these
/// parameter types, if any.
fn casts_for(sql: &str, types: &[Type]) -> Option<String> {
    let casts: Vec<(usize, String)> =
        types.iter().enumerate().filter(|(_, t)| !encodes_directly(t)).map(|(i, t)| (i + 1, cast_name(t))).collect();
    if casts.is_empty() {
        return None;
    }
    Some(rewrite_numbered(sql, |n| casts.iter().find(|(i, _)| *i == n).map(|(_, t)| format!("(${}::text)::{}", n, t))))
}

// ---- connections shared by the server's requests --------------------------

/// Connections many requests use at once, in the server. What is sent to
/// one connection is pipelined (the next query goes out before the answer
/// to the last one comes back), so a few connections keep the database busy
/// without a thread waiting on each query. A request's queries (its
/// `parallel` calls' too) go to the same connection, and requests share a
/// few: the database then reads many queries at a time rather than waking a
/// process for each, which takes it less than half the work. While one of
/// those few is stuck behind a slow query, new requests use others, up to
/// the pool's size. Transactions keep a connection of their own instead
/// (`Pool::checkout`).
pub struct Lanes {
    config: tokio_postgres::Config,
    tls: Connector,
    slots: Vec<Mutex<Option<Arc<Lane>>>>,
    /// The pool's schema changes (`Pool::schema`).
    schema: Arc<Schema>,
}

/// How many connections requests share while none is stuck.
const USUAL_LANES: usize = 4;
/// How long a connection may wait for an answer before it counts as stuck.
const STUCK_MS: u64 = 20;

struct Lane {
    client: tokio_postgres::Client,
    stmts: Mutex<HashMap<String, tokio_postgres::Statement>>,
    /// As `Conn::typed`'s (never in a transaction here).
    typed: Mutex<HashMap<String, Option<tokio_postgres::Statement>>>,
    /// Queries sent and not yet answered.
    waiting: AtomicUsize,
    /// When it last answered, or was given work while it had none (`clock`).
    moved: AtomicU64,
    /// The decimals of a `money` value here, once a result has had one (`money_digits`).
    money: OnceLock<u32>,
    /// The pool's count of schema changes its statements were prepared under (`Pool::schema`).
    seen: AtomicU64,
    /// Held while a statement and the reset in front of it are sent, so that no other request's
    /// statement comes between them in the pipeline (`after_reset`).
    order: Mutex<()>,
    /// Its reset failed: what its session holds is unknown, and it answers no one again.
    broken: AtomicBool,
    /// Statements sent here while the database counted as using a session's state, and how many of
    /// them a reset has followed since: while fewer, every statement goes after a reset, whatever
    /// the database counts as now (FEEDBACK75.md, Q-1060, the fifth review; branch feedback86-89).
    old_sent: AtomicU64,
    cleaned: AtomicU64,
    /// `LANE_RESET_PARTS` prepared once, as the lane connects, so that a reset is bound and run
    /// with no parse (the sixth review's latency); None where one could not be (a function
    /// revoked): a statement that needs the reset then fails, and nothing runs.
    parts: Option<Vec<tokio_postgres::Statement>>,
}

/// What a statement on a shared connection can leave for the next one, set back in front of each
/// on a database whose own code uses a session's state: its settings, its role, its temporary
/// objects, its sequences' last values, its holdable cursors, what it listens to and its session
/// advisory locks (FEEDBACK75.md, Q-1060, the user's choice of cost and the third review; branch
/// feedback86-89). `RESET`'s, in another order, so that a server's log tells the two apart.
pub const LANE_RESET: &str = "set session authorization default; reset all; discard temp; discard sequences; close all; unlisten *; select pg_advisory_unlock_all()";

/// The lane's session set back, then `f`'s statement, sent one after the other with nothing
/// between them in the lane's pipeline and no round trip more: `begin` and `LANE_RESET` in one
/// query, the statement, then `commit`. Whatever the last statement left there, through a view, a
/// rule, a trigger, a domain's check, a default or a function of the database's own, is gone
/// before this one runs; and where the reset fails, PostgreSQL itself skips the statement in the
/// transaction the failure aborted. The lane is then let go, and the reset's error is the answer.
/// Set back too where a statement of the time the database counted as using a session's state ran
/// on the lane and no reset has followed it (`old_sent`, `cleaned`; the fifth review). Each request
/// is sent as its future is first polled; all are polled once under `order`, which every statement
/// on a lane takes, before any is waited for. What tokio-postgres sends later by itself, the
/// lookup of a type it has not seen after a prepare, may land inside another statement's burst: it
/// is a read of `pg_catalog`'s type tables, which changes no session state and reads none a reset
/// sets back, so it cannot carry a session's state across; where it lands in a burst whose reset
/// failed it fails with it, and the lane is let go (FEEDBACK75.md, Q-1060; branch feedback86-89).
async fn after_reset<T>(lane: &Lane, reset: bool, f: impl std::future::Future<Output = Result<T, tokio_postgres::Error>>) -> Result<Result<T, tokio_postgres::Error>, String> {
    use std::future::Future;
    use std::task::Poll;
    static BEGIN: OnceLock<String> = OnceLock::new();
    let mut f = std::pin::pin!(f);
    // Decided, and the first poll made (which sends each request), under `order`, so that no other
    // statement comes between a reset and its statement, nor between the count of statements sent
    // under the reset and the choice to send this one without.
    let mut first = true;
    let mut burst: Option<(std::pin::Pin<Box<dyn Future<Output = Result<(), tokio_postgres::Error>> + Send + '_>>, std::pin::Pin<Box<dyn Future<Output = Result<(), tokio_postgres::Error>> + Send + '_>>)> = None;
    let mut upto = 0;
    let (mut a, mut b, mut z) = (None, None, None);
    std::future::poll_fn(|cx| {
        let _order = first.then(|| lane.order.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        if first {
            first = false;
            if reset {
                lane.old_sent.fetch_add(1, Relaxed);
            }
            upto = lane.old_sent.load(Relaxed);
            if reset || lane.cleaned.load(Relaxed) < upto {
                let begin = BEGIN.get_or_init(|| format!("begin; {}", LANE_RESET));
                burst = Some((Box::pin(lane.client.batch_execute(begin)), Box::pin(lane.client.batch_execute("commit"))));
            }
        }
        let Some((reset_f, commit_f)) = burst.as_mut() else {
            return match f.as_mut().poll(cx) {
                Poll::Ready(r) => {
                    b = Some(r);
                    Poll::Ready(())
                }
                Poll::Pending => Poll::Pending,
            };
        };
        if a.is_none() {
            if let Poll::Ready(r) = reset_f.as_mut().poll(cx) {
                a = Some(r);
            }
        }
        if b.is_none() {
            if let Poll::Ready(r) = f.as_mut().poll(cx) {
                b = Some(r);
            }
        }
        if z.is_none() {
            if let Poll::Ready(r) = commit_f.as_mut().poll(cx) {
                z = Some(r);
            }
        }
        if a.is_some() && b.is_some() && z.is_some() { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    if burst.is_none() {
        return b.ok_or_else(|| "the lane's answer was lost".to_string());
    }
    match (a, b, z) {
        (Some(Ok(())), Some(r), Some(Ok(()))) => {
            // A statement of the plain database after a reset: the earlier ones are set back.
            if !reset {
                lane.cleaned.fetch_max(upto, Relaxed);
            }
            Ok(r)
        }
        // The statement failed, and so its transaction: its own error.
        (Some(Ok(())), Some(Err(e)), _) => Ok(Err(e)),
        // `commit` refused it (a deferred constraint): nothing of it was kept.
        (Some(Ok(())), Some(Ok(_)), Some(Err(e))) => Ok(Err(e)),
        (Some(Err(e)), _, _) => {
            lane.broken.store(true, Relaxed);
            Err(format!("the connection's session could not be set back, so the statement was not run: {}", describe(&e)))
        }
        _ => {
            lane.broken.store(true, Relaxed);
            Err("the lane's answer was lost".into())
        }
    }
}

/// `LANE_RESET`'s statements one by one, for `statement_after`.
const LANE_RESET_PARTS: &[&str] = &["set session authorization default", "reset all", "discard temp", "discard sequences", "close all", "unlisten *", "select pg_advisory_unlock_all()"];

/// A prepared statement on a lane, after the reset where it needs one (as `after_reset` decides):
/// the reset's statements and it in one request under ONE Sync (`together`, the vendored
/// tokio-postgres's `Client::query_after`), so that where the reset fails PostgreSQL skips the
/// statement, with no `begin` or `commit` of its own (FEEDBACK75.md, Q-1060, the fifth review;
/// vendor/tokio-postgres-0.7.19/README-QUILLO.md; branch feedback86-89).
async fn statement_after<T>(
    lane: &Lane,
    reset: bool,
    plain: impl std::future::Future<Output = Result<T, tokio_postgres::Error>>,
    together: impl std::future::Future<Output = Result<Result<T, tokio_postgres::Error>, String>>,
) -> Result<Result<T, tokio_postgres::Error>, String> {
    let (mut plain, mut together) = (std::pin::pin!(plain), std::pin::pin!(together));
    let (mut first, mut need, mut upto) = (true, false, 0);
    let got = std::future::poll_fn(|cx| {
        let _order = first.then(|| lane.order.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        if first {
            first = false;
            if reset {
                lane.old_sent.fetch_add(1, Relaxed);
            }
            upto = lane.old_sent.load(Relaxed);
            need = reset || lane.cleaned.load(Relaxed) < upto;
        }
        if need {
            together.as_mut().poll(cx)
        } else {
            plain.as_mut().poll(cx).map(Ok)
        }
    })
    .await;
    match got {
        Ok(r) => {
            // Only where the statement ran: one that failed rolled its reset back with it, in the
            // one transaction they share (the sixth review).
            if need && !reset && r.is_ok() {
                lane.cleaned.fetch_max(upto, Relaxed);
            }
            Ok(r)
        }
        Err(e) => {
            lane.broken.store(true, Relaxed);
            Err(format!("the connection's session could not be set back, so the statement was not run: {}", e))
        }
    }
}

/// `query_after` with the lane's reset prepared (`Lane::parts`): none there, nothing runs.
async fn query_after(lane: &Lane, stmt: &tokio_postgres::Statement, refs: &[&(dyn ToSql + Sync)]) -> Result<Result<(Vec<tokio_postgres::Row>, u64), tokio_postgres::Error>, String> {
    let Some(parts) = &lane.parts else { return Err("its reset could not be prepared".into()) };
    lane.client.query_after(parts, stmt, refs).await.map_err(|e| describe(&e))
}

/// Milliseconds since the first call.
fn clock() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

impl Lane {
    /// Closed by the server, or let go after a failed reset.
    fn gone(&self) -> bool {
        self.client.is_closed() || self.broken.load(Relaxed)
    }

    fn stuck(&self, now: u64) -> bool {
        self.waiting.load(Relaxed) > 0 && now.saturating_sub(self.moved.load(Relaxed)) > STUCK_MS
    }

    /// Counts a query as waiting until the guard goes.
    fn send(self: &Arc<Self>) -> Sent {
        if self.waiting.fetch_add(1, Relaxed) == 0 {
            self.moved.store(clock(), Relaxed);
        }
        Sent(self.clone())
    }
}

struct Sent(Arc<Lane>);

impl Drop for Sent {
    fn drop(&mut self) {
        self.0.moved.store(clock(), Relaxed);
        self.0.waiting.fetch_sub(1, Relaxed);
    }
}

impl Lanes {
    /// The connection for request `n`: the same each time among the usual
    /// few, unless it is stuck; then the next that is not, the others in the
    /// pool included. Connects it (again) if needed.
    async fn lane(&self, n: usize) -> Result<Arc<Lane>, String> {
        let usual = self.slots.len().min(USUAL_LANES);
        let first = n % usual;
        let now = clock();
        let order = (0..usual).map(|k| (first + k) % usual).chain(usual..self.slots.len());
        let mut pick = first;
        for i in order {
            let l = self.slots[i].lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            match l {
                Some(l) if l.gone() => {
                    pick = i;
                    break;
                }
                Some(l) if !l.stuck(now) => return Ok(l),
                Some(_) => {}
                None => {
                    pick = i;
                    break;
                }
            }
        }
        if let Some(l) = self.slots[pick].lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() {
            if !l.gone() {
                return Ok(l);
            }
        }
        let (client, conn) = self.config.connect(self.tls.clone()).await.map_err(|e| connect_failed(self.config.get_hosts(), self.config.get_ports(), self.config.get_dbname(), &e))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let mut parts = Some(Vec::with_capacity(LANE_RESET_PARTS.len()));
        for p in LANE_RESET_PARTS {
            match client.prepare(p).await {
                Ok(st) => parts.as_mut().expect("parts").push(st),
                Err(_) => {
                    parts = None;
                    break;
                }
            }
        }
        let l = Arc::new(Lane {
            client,
            stmts: Mutex::new(HashMap::new()),
            typed: Mutex::new(HashMap::new()),
            waiting: AtomicUsize::new(0),
            moved: AtomicU64::new(0),
            money: OnceLock::new(),
            seen: AtomicU64::new(self.schema.count.load(Relaxed)),
            order: Mutex::new(()),
            broken: AtomicBool::new(false),
            old_sent: AtomicU64::new(0),
            cleaned: AtomicU64::new(0),
            parts,
        });
        *self.slots[pick].lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(l.clone());
        Ok(l)
    }

    async fn prepare(lane: &Lane, sql: &str, reset: bool) -> Result<tokio_postgres::Statement, String> {
        if let Some(s) = lane.stmts.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(sql) {
            return Ok(s.clone());
        }
        // Parsed on a session set back too: a literal is read as it is parsed, under the
        // `TimeZone` or `DateStyle` the last statement left, and the statement is kept
        // (FEEDBACK75.md, Q-1060, the third review; branch feedback86-89).
        let s = after_reset(lane, reset, lane.client.prepare(sql)).await?.map_err(|e| describe(&e))?;
        let mut g = lane.stmts.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept_is_full(&g, sql.len()) {
            g.clear();
        }
        g.insert(sql.to_string(), s.clone());
        Ok(s)
    }

    /// As `Conn::current`.
    fn current(&self, lane: &Lane) {
        let now = self.schema.count.load(Relaxed);
        let seen = lane.seen.swap(now, Relaxed);
        if seen != now {
            let mut stmts = lane.stmts.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut typed = lane.typed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let_go(&self.schema, seen, &mut *stmts, &mut *typed);
        }
    }

    async fn statement(&self, lane: &Lane, sql: &str, params: &[Value], reset: bool) -> Result<(tokio_postgres::Statement, tokio_postgres::Statement), String> {
        self.current(lane);
        let stmt = Self::prepare(lane, sql, reset).await?;
        let want = stmt.params().len();
        if want != params.len() {
            return Err(crate::sql::wrong_count(want, params.len()));
        }
        let casts = casts_for(sql, stmt.params());
        if let Some(types) = declared(stmt.params(), params) {
            if let Some(s) = Self::typed(lane, casts.as_deref().unwrap_or(sql), types, reset).await {
                return Ok((s, stmt));
            }
        }
        match casts {
            None => Ok((stmt.clone(), stmt)),
            Some(cast_sql) => Ok((Self::prepare(lane, &cast_sql, reset).await?, stmt)),
        }
    }

    /// As `Conn::replanned`: the lane's statements are let go (it is never in a transaction).
    fn replanned(&self, lane: &Lane, e: &tokio_postgres::Error, scan: &crate::sql::Scan) -> bool {
        if !plan_changed(e) {
            return false;
        }
        self.schema.refused(scan);
        self.current(lane);
        true
    }

    /// As `Conn::typed`.
    async fn typed(lane: &Lane, sql: &str, (sent, mut want): (Vec<Type>, Vec<Type>), reset: bool) -> Option<tokio_postgres::Statement> {
        let key = typed_key(sql, &want);
        if let Some(s) = lane.typed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key) {
            return s.clone();
        }
        let mut s = None;
        for _ in 0..TRIES {
            match after_reset(lane, reset, lane.client.prepare_typed(sql, &want)).await.ok()? {
                Ok(st) => {
                    s = Some(st);
                    break;
                }
                Err(e) => {
                    if !as_sent_near(sql, refused_at(&e), &sent, &mut want) {
                        break;
                    }
                }
            }
        }
        let mut g = lane.typed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept_is_full(&g, key.len()) {
            g.clear();
        }
        g.insert(key, s.clone());
        s
    }

    /// Runs a query for request `n` (see `lane`).
    pub async fn query(self: Arc<Self>, n: usize, sql: String, params: Vec<Value>, limit: Option<usize>, reset: bool) -> Result<Vec<Value>, String> {
        let (scan, given) = translate(&sql, &params)?;
        let r = self.query_written(n, &scan, given, limit, reset).await;
        r.map_err(|e| said(e, &scan, &params))
    }

    async fn query_written(self: Arc<Self>, n: usize, scan: &Arc<crate::sql::Scan>, params: Vec<Value>, limit: Option<usize>, reset: bool) -> Result<Vec<Value>, String> {
        let lane = self.lane(n).await?;
        let _sent = lane.send();
        let mut again = true;
        let rows = loop {
            let (stmt, inferred) = self.statement(&lane, scan.native(), &params, reset).await?;
            let args = pg_params(&params, &inferred, &scan);
            let refs: Vec<&(dyn ToSql + Sync)> = args.iter().map(|a| a as &(dyn ToSql + Sync)).collect();
            match statement_after(&lane, reset, lane.client.query(&stmt, &refs), async { query_after(&lane, &stmt, &refs).await.map(|r| r.map(|(rows, _)| rows)) }).await? {
                Ok(rows) => break rows,
                Err(e) if again && self.replanned(&lane, &e, &scan) => again = false,
                Err(e) => return Err(describe(&e)),
            }
        };
        let digits = match (has_money(&rows), lane.money.get()) {
            (false, _) => 2,
            (true, Some(d)) => *d,
            (true, None) => {
                // One whole statement, sent beside its reset (a `query_one` parses first).
                let d = money_digits_text(after_reset(&lane, reset, lane.client.simple_query(MONEY_DIGITS)).await?)?;
                *lane.money.get_or_init(|| d)
            }
        };
        values(&rows, limit, digits)
    }

    pub async fn exec(self: Arc<Self>, n: usize, sql: String, params: Vec<Value>, reset: bool) -> Result<Value, String> {
        let r = self.exec_written(n, &sql, &params, reset).await;
        r.map_err(|e| said_of(e, &sql, &params))
    }

    async fn exec_written(self: Arc<Self>, n: usize, sql: &str, params: &[Value], reset: bool) -> Result<Value, String> {
        let lane = self.lane(n).await?;
        let _sent = lane.send();
        let scan = crate::sql::scan(crate::sql::Dialect::Postgres, &sql);
        let changes = if params.is_empty() && scan.stmts.len() > 1 {
            last_count(&scan, &after_reset(&lane, reset, lane.client.simple_query(sql)).await?.map_err(|e| describe(&e))?)
        } else {
            let params = scan.values(&params)?;
            let mut again = true;
            let n = loop {
                let (stmt, inferred) = self.statement(&lane, scan.native(), &params, reset).await?;
                let args = pg_params(&params, &inferred, &scan);
                let refs: Vec<&(dyn ToSql + Sync)> = args.iter().map(|a| a as &(dyn ToSql + Sync)).collect();
                match statement_after(&lane, reset, lane.client.execute(&stmt, &refs), async { query_after(&lane, &stmt, &refs).await.map(|r| r.map(|(_, n)| n)) }).await? {
                    Ok(n) => break n,
                    Err(e) if again && self.replanned(&lane, &e, &scan) => again = false,
                    Err(e) => return Err(describe(&e)),
                }
            };
            if scan.reads() { 0 } else { n as i64 }
        };
        self.schema.changed_by(&scan);
        Ok(exec_result(changes))
    }
}

// ---- placeholders --------------------------------------------------------

/// Quillo's `?`, `?NNN` and `:name` as `$1, $2, ...`, and the values in that order, read by the
/// tokenizer shared with the other databases (src/sql.rs): a `?` after a value is jsonb's
/// operator, `?||` a placeholder and `||`, `@?` jsonpath's operator, `?1` the first value, and
/// comments nest (FEEDBACK55.md, Q-749; branch feedback55). A query that numbers its own (`$1`)
/// is as written. Read once for each text.
fn translate(sql: &str, params: &[Value]) -> Result<(Arc<crate::sql::Scan>, Vec<Value>), String> {
    let scan = crate::sql::scan(crate::sql::Dialect::Postgres, sql);
    let values = scan.values(params)?;
    Ok((scan, values))
}

/// Replaces `$n` where `f(n)` says so.
fn rewrite_numbered(sql: &str, f: impl Fn(usize) -> Option<String>) -> String {
    let scan = crate::sql::scan(crate::sql::Dialect::Postgres, sql);
    let mut out = String::with_capacity(sql.len() + 16);
    let mut at = 0;
    for &(start, end, n) in scan.marks() {
        if let Some(s) = f(n) {
            out.push_str(&sql[at..start]);
            out.push_str(&s);
            at = end;
        }
    }
    out.push_str(&sql[at..]);
    out
}

/// `{ changes, last_id }`: PostgreSQL has no id of the last row inserted (`returning id` gives
/// it).
fn exec_result(changes: i64) -> Value {
    let mut m = Map::new();
    m.insert("changes".into(), Value::Int(changes));
    m.insert("last_id".into(), Value::Nil);
    Value::map(m)
}

/// A script's `changes`: its last statement's, 0 when that one reads.
fn last_count(scan: &crate::sql::Scan, said: &[tokio_postgres::SimpleQueryMessage]) -> i64 {
    let last = said.iter().rev().find_map(|m| if let tokio_postgres::SimpleQueryMessage::CommandComplete(n) = m { Some(*n) } else { None });
    let reads = scan.heads().last().map_or(true, |(a, _)| crate::sql::reading_word(a));
    if reads { 0 } else { last.unwrap_or(0) as i64 }
}

/// Whether PostgreSQL refused a kept statement because the tables it reads changed since it
/// was prepared: by the routine that says so (`RevalidateCachedQuery`), which does not change
/// with the server's language, and its SQLSTATE, 0A000.
fn plan_changed(e: &tokio_postgres::Error) -> bool {
    e.as_db_error().map_or(false, |d| d.code().code() == "0A000" && d.routine() == Some("RevalidateCachedQuery"))
}

/// Whether Quillo's own statements leave the connection in a transaction: `begin` and `start
/// transaction` begin one; `commit`, `end`, `abort`, `rollback` (not `rollback to`) and
/// `prepare transaction` end it.
fn in_tx_after(in_tx: bool, sql: &str) -> bool {
    let scan = crate::sql::scan(crate::sql::Dialect::Postgres, sql);
    crate::sql::in_tx_after(&scan, in_tx)
}

// ---- parameters ----------------------------------------------------------

fn is_text_type(t: &Type) -> bool {
    matches!(*t, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN)
        || matches!(t.kind(), Kind::Enum(_))
        || t.name() == "citext"
}

fn encodes_directly(t: &Type) -> bool {
    matches!(*t, Type::BOOL | Type::INT2 | Type::INT4 | Type::INT8 | Type::FLOAT4 | Type::FLOAT8 | Type::JSON | Type::JSONB)
        || is_text_type(t)
}

/// The types to declare for values PostgreSQL inferred another for, or None for none: an int
/// or a float where nothing in the SQL says what it is (`select ? as v`, `greatest(?, ?)`,
/// `substring('hello', ?, ?)`) was taken as text, so 9 came after 10 and `substring` read a
/// pattern; and an int past an `int4` column's range could not be sent, where it is no match
/// (FEEDBACK55.md, Q-731; branch feedback55). An int is declared `int4` when it fits (as
/// functions such as `substring` take), else `int8`; a float `float8`. Where PostgreSQL does
/// not take the types (`name = ?` with a text column), the statement is as inferred.
/// As (the types the values go as, inferred or text for a cast; those with the declared).
fn declared(types: &[Type], params: &[Value]) -> Option<(Vec<Type>, Vec<Type>)> {
    let mut out: Option<(Vec<Type>, Vec<Type>)> = None;
    for (i, (t, v)) in types.iter().zip(params).enumerate() {
        let int = |n: i64| if i32::try_from(n).is_ok() { Type::INT4 } else { Type::INT8 };
        let want = match (v, t) {
            (Value::Int(n), t) if matches!(*t, Type::TEXT | Type::UNKNOWN) => int(*n),
            (Value::Float(_), t) if matches!(*t, Type::TEXT | Type::UNKNOWN) => Type::FLOAT8,
            (Value::Int(n), t) if *t == Type::INT2 && i16::try_from(*n).is_err() => int(*n),
            (Value::Int(n), t) if *t == Type::INT4 && i32::try_from(*n).is_err() => Type::INT8,
            _ => continue,
        };
        let (_, w) = out.get_or_insert_with(|| {
            let sent: Vec<Type> = types.iter().map(|t| if encodes_directly(t) { t.clone() } else { Type::TEXT }).collect();
            (sent.clone(), sent)
        });
        w[i] = want;
    }
    out
}

/// How many times `typed` prepares a statement with types declared: all of them, then without
/// those near where PostgreSQL refused them, each time. Never once for each value: 800 ints in
/// `name in (?, ...)` against a text column made 1,601 tries, 305 ms and as many lines in the
/// server's log (found in review). Each refusal now lets go only the values it is about (a
/// function's, an operator's: `sql::values_near`), so `select upper(?), lower(?), ? as v` is
/// refused twice before `v` goes as what it is; past five such refusals every value goes as
/// PostgreSQL inferred it, as before (FEEDBACK55.md, Q-731; branch feedback55).
const TRIES: usize = 6;

/// Where PostgreSQL said a statement was wrong, as a character from 1, if it did.
fn refused_at(e: &postgres::Error) -> Option<usize> {
    match e.as_db_error()?.position()? {
        postgres::error::ErrorPosition::Original(n) => Some(*n as usize),
        _ => None,
    }
}

/// After a refusal at character `at` of `sql`: the values near it (inside the parentheses
/// around it, or all of them) go as inferred again. Whether another try is worth it: some are
/// still declared, and some changed.
fn as_sent_near(sql: &str, at: Option<usize>, sent: &[Type], want: &mut [Type]) -> bool {
    let Some(at) = at else { return false };
    let byte = sql.char_indices().nth(at.saturating_sub(1)).map_or(sql.len(), |(b, _)| b);
    let mut changed = false;
    for n in crate::sql::values_near(sql, byte) {
        if let (Some(w), Some(s)) = (want.get_mut(n.wrapping_sub(1)), sent.get(n.wrapping_sub(1))) {
            if w != s {
                *w = s.clone();
                changed = true;
            }
        }
    }
    changed && want != sent
}

/// The most SQL text a connection keeps prepared statements for.
const KEPT_SQL: usize = 8 << 20;

/// Whether the statements kept are let go before one more of `more` bytes of SQL is kept: at
/// 256 of them, as before, and at `KEPT_SQL` bytes of their text together. A list given to `in
/// (?)` is a statement for each length of list, up to 65,535 placeholders (half a megabyte):
/// 256 of those kept on each connection, and as many plans on the server, was memory a caller
/// who chooses the lists could take (FEEDBACK114.md, Q-1814; branch feedback114). Counted when
/// a statement is prepared, which is a round trip to the server.
fn kept_is_full<V>(kept: &HashMap<String, V>, more: usize) -> bool {
    kept.len() >= 256 || kept.keys().map(String::len).sum::<usize>() + more > KEPT_SQL
}

/// What `Conn::typed` keeps a statement by.
fn typed_key(sql: &str, types: &[Type]) -> String {
    let mut k: String = types.iter().map(|t| format!("{},", t.oid())).collect();
    k.push('\0');
    k.push_str(sql);
    k
}

fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// The type a value sent as text is cast to: its own, but `varbit` for `bit`, as a bare `bit` is
/// `bit(1)`, which cut `?::bit(8)` to its first digit (`10100000` to `10000000`). The column's
/// or the SQL's own `bit(n)` then holds it, as it would the text (FEEDBACK55.md, Q-730; branch
/// feedback55).
fn cast_name(t: &Type) -> String {
    match *t {
        Type::BIT => "varbit".into(),
        Type::BIT_ARRAY => "varbit[]".into(),
        _ => type_name(t),
    }
}

fn type_name(t: &Type) -> String {
    if t.schema() == "pg_catalog" || t.schema().is_empty() {
        t.name().to_string()
    } else {
        format!("{}.{}", quote_ident(t.schema()), quote_ident(t.name()))
    }
}

/// A value's text for Postgres to parse (lists become array literals).
fn pg_text(v: &Value) -> String {
    match v {
        Value::List(items) => {
            let mut out = String::new();
            pg_items(items, 0, &mut out);
            out
        }
        Value::Map(_) => crate::db::json_text(v),
        other => other.display(),
    }
}

/// `pg_text` of a list, `depth` lists down, each further one through `value::deeper`: one nested deep
/// in a function of `parallel` stopped the server. Into one text, where each level copied all that is
/// in it (FEEDBACK141.md, Q-2300; branch deep-text).
fn pg_items(items: &[Value], depth: usize, out: &mut String) {
    out.push('{');
    for (i, x) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        match x {
            Value::Nil => out.push_str("NULL"),
            Value::List(l) => crate::value::deeper(depth + 1, || pg_items(l, depth + 1, out)),
            other => {
                out.push('"');
                for c in pg_text(other).chars() {
                    if matches!(c, '\\' | '"') {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out.push('"');
            }
        }
    }
    out.push('}');
}

/// A value's text for the type PostgreSQL inferred for it (`inferred`), which it casts that
/// text to: a year of 0 or before as PostgreSQL writes it, `0044-03-15 BC`, where ISO 8601's
/// `-0043-03-15` (which Quillo reads) was taken for a time zone (FEEDBACK55.md, Q-743); and the
/// items of a json or jsonb array as JSON, where a list was taken for a sub-array (Q-756; branch
/// feedback55).
fn pg_text_as(v: &Value, inferred: &Type, assigned: bool) -> String {
    match (v, inferred) {
        (Value::Str(s) | Value::Css(s), t) if matches!(*t, Type::DATE | Type::TIMESTAMP | Type::TIMESTAMPTZ) => bc_text(s).unwrap_or_else(|| s.to_string()),
        (Value::List(items), t) if matches!(*t, Type::JSON_ARRAY | Type::JSONB_ARRAY) => {
            let quote = |t: &str| format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""));
            let parts: Vec<String> = items
                .iter()
                .map(|x| match x {
                    Value::Nil => "NULL".to_string(),
                    // JSON text, as a json column's value takes it (Q-733).
                    Value::Str(s) | Value::Css(s) if assigned => quote(s),
                    other => quote(&crate::db::json_text(other)),
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        _ => pg_text(v),
    }
}

/// An ISO 8601 date (or time stamp) whose year is 0 or before (`0000-06-01`, `-0043-03-15`), as
/// PostgreSQL writes it: year 0 is 1 BC, -43 is 44 BC. None for any other text.
fn bc_text(s: &str) -> Option<String> {
    let t = s.trim();
    let (neg, rest) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t),
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits < 4 || rest.as_bytes().get(digits) != Some(&b'-') {
        return None;
    }
    let year: i64 = rest[..digits].parse().ok()?;
    if !neg && year != 0 {
        return None;
    }
    Some(format!("{:04}{} BC", year + 1, &rest[digits..]))
}

/// A value, the type PostgreSQL inferred for it (see `pg_text_as`), and whether it is a column's
/// value as written (`sql::Scan::assigned`).
struct PgParam<'a>(&'a Value, &'a Type, bool);

fn pg_params<'a>(params: &'a [Value], inferred: &'a postgres::Statement, scan: &crate::sql::Scan) -> Vec<PgParam<'a>> {
    params.iter().zip(inferred.params()).enumerate().map(|(i, (v, t))| PgParam(v, t, scan.assigned(i + 1))).collect()
}

impl std::fmt::Debug for PgParam<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0.repr())
    }
}

/// A float for `real` or `double precision`: one past the type's range is refused, as the
/// server refuses it in text, where it was stored as Infinity or 0 (`1e39`, `1e-46` for a
/// `real`; text `1e400` for a `double precision`; FEEDBACK55.md, Q-734); -0.0 goes as 0.0
/// (Q-735; branch feedback55).
fn float_for(v: &Value, ty: &Type) -> Result<f64, BoxErr> {
    let (f, nonzero) = match v {
        Value::Int(n) => (*n as f64, *n != 0),
        Value::Float(f) => (*f, *f != 0.0),
        Value::Dec(d) => (d.to_f64(), !d.is_zero()),
        Value::Str(s) | Value::Css(s) => {
            let t = s.trim();
            let f: f64 = t.parse().map_err(|_| bad(v, ty))?;
            if !f.is_finite() && !t.bytes().any(|c| c.is_ascii_digit()) {
                return Err(format!("{} cannot be stored: SQLite keeps NaN as null and MySQL refuses NaN and the infinities, so no database is given one", v.repr()).into());
            }
            (f, t.bytes().take_while(|c| !matches!(c, b'e' | b'E')).any(|c| (b'1'..=b'9').contains(&c)))
        }
        _ => return Err(bad(v, ty)),
    };
    let real = *ty == Type::FLOAT4;
    let kept = if real { f as f32 as f64 } else { f };
    if !kept.is_finite() || (kept == 0.0 && nonzero) {
        let shown = if let Value::Float(f) = v { format!("{:e}", f) } else { v.repr() };
        return Err(format!("{} is out of range for type {}", shown, if real { "real" } else { "double precision" }).into());
    }
    Ok(kept + 0.0)
}

fn bad(v: &Value, t: &Type) -> BoxErr {
    format!("cannot send {} {} as {}", v.type_name(), v.repr(), t).into()
}

impl ToSql for PgParam<'_> {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, BoxErr> {
        let v = self.0;
        if matches!(v, Value::Nil) {
            return Ok(IsNull::Yes);
        }
        let int = || -> Result<i64, BoxErr> {
            match v {
                Value::Int(n) => Ok(*n),
                // `as` would give the largest int for one too large: that stores a number no
                // one wrote (FEEDBACK16.md, Q-110; branch feedback20-fixes).
                Value::Float(f) if f.fract() == 0.0 && (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(f) => Ok(*f as i64),
                Value::Dec(d) if d.round(0, crate::decimal::Rounding::Down).ok() == Some(*d) => d.trunc_i64().ok_or_else(|| bad(v, ty)),
                Value::Str(s) | Value::Css(s) => s.trim().parse().map_err(|_| bad(v, ty)),
                _ => Err(bad(v, ty)),
            }
        };
        match *ty {
            Type::BOOL => match v {
                Value::Bool(b) => out.put_u8(*b as u8),
                _ => return Err(bad(v, ty)),
            },
            Type::INT2 => out.put_i16(i16::try_from(int()?).map_err(|_| bad(v, ty))?),
            Type::INT4 => out.put_i32(i32::try_from(int()?).map_err(|_| bad(v, ty))?),
            Type::INT8 => out.put_i64(int()?),
            Type::FLOAT4 => out.put_f32(float_for(v, ty)? as f32),
            Type::FLOAT8 => out.put_f64(float_for(v, ty)?),
            // A str given as a json column's value is JSON text, as MySQL's JSON column takes it:
            // `json.stringify(m)` was stored as one JSON string (FEEDBACK55.md, Q-733). Elsewhere
            // (`jsonb_set(j, '{a}', ?)`, a comparison) it is a JSON string, as MySQL's
            // `json_set` takes it (found in review; branch feedback55).
            Type::JSON | Type::JSONB => {
                if *ty == Type::JSONB {
                    out.put_u8(1);
                }
                match v {
                    Value::Str(s) | Value::Css(s) if self.2 => out.put_slice(s.as_bytes()),
                    _ => out.put_slice(crate::db::json_text(v).as_bytes()),
                }
            }
            _ => out.put_slice(pg_text_as(v, self.1, self.2).as_bytes()),
        }
        Ok(IsNull::No)
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    postgres::types::to_sql_checked!();
}

// ---- results -------------------------------------------------------------

struct PgValue(Value);

impl<'a> FromSql<'a> for PgValue {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, BoxErr> {
        Ok(PgValue(decode(ty, raw)?))
    }

    fn from_sql_null(_: &Type) -> Result<Self, BoxErr> {
        Ok(PgValue(Value::Nil))
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

fn take<const N: usize>(raw: &[u8], at: &mut usize) -> Result<[u8; N], BoxErr> {
    let b: [u8; N] = raw.get(*at..*at + N).ok_or("value too short")?.try_into()?;
    *at += N;
    Ok(b)
}

fn decode(ty: &Type, raw: &[u8]) -> Result<Value, BoxErr> {
    let mut at = 0;
    Ok(match *ty {
        Type::BOOL => Value::Bool(raw.first().copied().unwrap_or(0) != 0),
        Type::INT2 => Value::Int(i16::from_be_bytes(take(raw, &mut at)?) as i64),
        Type::INT4 => Value::Int(i32::from_be_bytes(take(raw, &mut at)?) as i64),
        Type::INT8 => Value::Int(i64::from_be_bytes(take(raw, &mut at)?)),
        Type::OID => Value::Int(u32::from_be_bytes(take(raw, &mut at)?) as i64),
        // -0 as 0.0, as every database is given (FEEDBACK55.md, Q-735; branch feedback55).
        Type::FLOAT4 => Value::Float(f32_wide(f32::from_be_bytes(take(raw, &mut at)?)) + 0.0),
        Type::FLOAT8 => Value::Float(f64::from_be_bytes(take(raw, &mut at)?) + 0.0),
        Type::NUMERIC => numeric(raw)?,
        Type::JSON => json_cell(raw)?,
        Type::JSONB => json_cell(raw.get(1..).unwrap_or_default())?,
        Type::UUID => {
            let h: String = raw.iter().map(|b| format!("{:02x}", b)).collect();
            if h.len() != 32 {
                return Err("bad uuid".into());
            }
            Value::str(format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]))
        }
        Type::DATE => {
            let d = i32::from_be_bytes(take(raw, &mut at)?);
            Value::str(match d {
                i32::MAX => "infinity".into(),
                i32::MIN => "-infinity".into(),
                d => date_text(d as i64),
            })
        }
        Type::TIMESTAMP | Type::TIMESTAMPTZ => {
            let us = i64::from_be_bytes(take(raw, &mut at)?);
            Value::str(match us {
                i64::MAX => "infinity".into(),
                i64::MIN => "-infinity".into(),
                us => {
                    let days = us.div_euclid(86_400_000_000);
                    let rest = us.rem_euclid(86_400_000_000);
                    let z = if *ty == Type::TIMESTAMPTZ { "Z" } else { "" };
                    format!("{}T{}{}", date_text(days), time_text(rest as u64), z)
                }
            })
        }
        Type::TIME => Value::str(time_text(i64::from_be_bytes(take(raw, &mut at)?) as u64)),
        Type::INTERVAL => {
            let us = i64::from_be_bytes(take(raw, &mut at)?);
            let days = i32::from_be_bytes(take(raw, &mut at)?);
            let months = i32::from_be_bytes(take(raw, &mut at)?);
            let mut parts = Vec::new();
            if months != 0 {
                // `unsigned_abs`: the smallest of each has no positive of its own type, and
                // `abs` gave wrong text for it (FEEDBACK19.md, Q-160; branch feedback20-fixes).
                parts.push(format!("{} mon{}", months, if months.unsigned_abs() == 1 { "" } else { "s" }));
            }
            if days != 0 {
                parts.push(format!("{} day{}", days, if days.unsigned_abs() == 1 { "" } else { "s" }));
            }
            if us != 0 || parts.is_empty() {
                let sign = if us < 0 { "-" } else { "" };
                parts.push(format!("{}{}", sign, time_text(us.unsigned_abs())));
            }
            Value::str(parts.join(" "))
        }
        Type::BYTEA => Value::str(format!("\\x{}", raw.iter().map(|b| format!("{:02x}", b)).collect::<String>())),
        _ => match ty.kind() {
            Kind::Array(elem) => array(elem, raw)?,
            Kind::Domain(inner) => decode(inner, raw)?,
            _ => other_type(ty, raw),
        },
    })
}

/// Postgres's binary NUMERIC: an int when it has no scale (as `sum` of
/// ints gives) and fits; else a decimal, its scale kept ("12.50"); else,
/// past 28 digits after the point or 29 in all, its exact text. NaN and
/// the infinities are floats.
fn numeric(raw: &[u8]) -> Result<Value, BoxErr> {
    let mut at = 0;
    let ndigits = usize::try_from(i16::from_be_bytes(take(raw, &mut at)?)).map_err(|_| "bad numeric")?;
    let weight = i16::from_be_bytes(take(raw, &mut at)?) as i64;
    let sign = u16::from_be_bytes(take(raw, &mut at)?);
    let dscale = usize::try_from(i16::from_be_bytes(take(raw, &mut at)?)).map_err(|_| "bad numeric")?;
    match sign {
        0xC000 => return Ok(Value::Float(f64::NAN)),
        0xD000 => return Ok(Value::Float(f64::INFINITY)),
        0xF000 => return Ok(Value::Float(f64::NEG_INFINITY)),
        _ => {}
    }
    let mut digits = Vec::with_capacity(ndigits);
    for _ in 0..ndigits {
        digits.push(i16::from_be_bytes(take(raw, &mut at)?) as i64);
    }
    let mut int_part = String::new();
    for k in 0..=weight.max(-1) {
        let d = digits.get(k as usize).copied().unwrap_or(0);
        if int_part.is_empty() {
            if d != 0 || k == weight {
                int_part = d.to_string();
            }
        } else {
            int_part.push_str(&format!("{:04}", d));
        }
    }
    if int_part.is_empty() {
        int_part.push('0');
    }
    let mut frac = String::new();
    let mut k = weight + 1;
    while frac.len() < dscale {
        let d = if k < 0 { 0 } else { digits.get(k as usize).copied().unwrap_or(0) };
        frac.push_str(&format!("{:04}", d));
        k += 1;
    }
    frac.truncate(dscale);
    let neg = sign == 0x4000;
    let text = format!("{}{}{}{}", if neg { "-" } else { "" }, int_part, if frac.is_empty() { "" } else { "." }, frac);
    if dscale == 0 {
        if let Ok(n) = format!("{}{}", if neg { "-" } else { "" }, int_part).parse::<i64>() {
            return Ok(Value::Int(n));
        }
    }
    Ok(crate::decimal::Dec::parse(&text).map_or_else(|| Value::str(text), Value::Dec))
}

/// Most dimensions a Postgres array has (its MAXDIM).
const MAX_DIMS: usize = 6;

/// A one- or more-dimensional array as (nested) lists. The sizes it states
/// are checked against what came: a server (or someone in the middle) that
/// says -1 or 2^31 cannot make this take all the memory there is.
fn array(elem: &Type, raw: &[u8]) -> Result<Value, BoxErr> {
    let mut at = 0;
    let ndim = usize::try_from(i32::from_be_bytes(take(raw, &mut at)?)).ok().filter(|n| *n <= MAX_DIMS).ok_or("bad array dimensions")?;
    let _has_null = i32::from_be_bytes(take(raw, &mut at)?);
    let _oid = u32::from_be_bytes(take(raw, &mut at)?);
    let mut dims = Vec::with_capacity(ndim);
    let mut lower = Vec::with_capacity(ndim);
    for _ in 0..ndim {
        dims.push(usize::try_from(i32::from_be_bytes(take(raw, &mut at)?)).map_err(|_| "bad array size")?);
        lower.push(i32::from_be_bytes(take(raw, &mut at)?));
    }
    let total: usize = if ndim == 0 { 0 } else { dims.iter().try_fold(1usize, |t, d| t.checked_mul(*d)).ok_or("bad array size")? };
    // Each item is at least its 4-byte length.
    if total > (raw.len() - at) / 4 {
        return Err("array too short".into());
    }
    let mut items = Vec::with_capacity(total);
    for _ in 0..total {
        let len = i32::from_be_bytes(take(raw, &mut at)?);
        if len < 0 {
            items.push(Value::Nil);
        } else {
            let len = len as usize;
            let bytes = raw.get(at..at.saturating_add(len)).ok_or("array too short")?;
            at += len;
            items.push(decode(elem, bytes)?);
        }
    }
    fn nest(items: &mut std::vec::IntoIter<Value>, dims: &[usize]) -> Value {
        match dims {
            [] => Value::Nil,
            [n] => Value::list(items.take(*n).collect()),
            [n, rest @ ..] => Value::list((0..*n).map(|_| nest(items, rest)).collect()),
        }
    }
    let list = if dims.is_empty() { Value::list(Vec::new()) } else { nest(&mut items.into_iter(), &dims) };
    // An array that does not start at 1 (`'[0:2]={1,2,3}'`) as PostgreSQL writes it, which
    // written back keeps its bounds: as a list, written back, every index moved (FEEDBACK55.md,
    // Q-756; branch feedback55).
    if lower.iter().any(|&l| l != 1) {
        let bounds: String = lower.iter().zip(&dims).map(|(l, n)| format!("[{}:{}]", l, *l as i64 + *n as i64 - 1)).collect();
        return Ok(Value::str(format!("{}={}", bounds, pg_text(&list))));
    }
    Ok(list)
}

/// Days since 2000-01-01 as YYYY-MM-DD.
fn date_text(days: i64) -> String {
    // Howard Hinnant's civil-from-days, shifted from 1970 to 2000.
    let z = days + 10957 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    // A year before 1 with its sign and four digits, ISO 8601's way (1 BC is 0000, 44 BC is
    // -0043), which Quillo writes back as PostgreSQL's BC (`bc_text`); `{:04}` wrote -043
    // (FEEDBACK55.md, Q-743; branch feedback55).
    if y < 0 {
        format!("-{:04}-{:02}-{:02}", -y, m, d)
    } else {
        format!("{:04}-{:02}-{:02}", y, m, d)
    }
}

/// A value of a type with no reader of its own. Types with a binary form of their own are
/// read as PostgreSQL writes them; text-like ones (text, varchar, enums, citext) are text
/// already, and what is left is shown as `bytea` is, as bytes passed off as text say nothing
/// (FEEDBACK16.md, Q-117; branch feedback20-fixes). By its type alone, always: bytes that
/// happened to be UTF-8 were text, so `regtype` came back as control characters and one
/// `timetz` column as NULs in one row and hex in the next (FEEDBACK55.md, Q-742; branch
/// feedback55). `timetz`, `pg_lsn`, `xid` and `xid8` are read as PostgreSQL writes them.
fn other_type(ty: &Type, raw: &[u8]) -> Value {
    if let ("money", Ok(units)) = (ty.name(), <[u8; 8]>::try_from(raw)) {
        if let Some(d) = crate::decimal::Dec::new(i64::from_be_bytes(units) as i128, MONEY.with(|m| m.get())) {
            return Value::Dec(d);
        }
    }
    let hex = |b: &[u8], sep: &str| b.iter().map(|x| format!("{:02x}", x)).collect::<Vec<_>>().join(sep);
    let text = match (ty.name(), raw) {
        ("inet" | "cidr", [family, bits, _, _, addr @ ..]) => {
            let shown = match (family, addr.len()) {
                (2, 4) => Some(std::net::Ipv4Addr::new(addr[0], addr[1], addr[2], addr[3]).to_string()),
                (3, 16) => <[u8; 16]>::try_from(addr).ok().map(|a| std::net::Ipv6Addr::from(a).to_string()),
                _ => None,
            };
            let whole = if addr.len() == 4 { 32 } else { 128 };
            shown.map(|a| if ty.name() == "cidr" || *bits != whole { format!("{}/{}", a, bits) } else { a })
        }
        ("macaddr", b) if b.len() == 6 => Some(hex(b, ":")),
        ("macaddr8", b) if b.len() == 8 => Some(hex(b, ":")),
        ("bit" | "varbit", [a, b, c, d, bytes @ ..]) => {
            let n = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
            Some(bytes.iter().flat_map(|x| (0..8).rev().map(move |i| if x >> i & 1 == 1 { '1' } else { '0' })).take(n).collect())
        }
        ("timetz", b) if b.len() == 12 => {
            let us = i64::from_be_bytes(b[..8].try_into().unwrap_or_default());
            // Seconds west of UTC, as PostgreSQL keeps them; written east, as it writes them.
            let east = -(i32::from_be_bytes(b[8..].try_into().unwrap_or_default()) as i64);
            let (sign, a) = (if east < 0 { '-' } else { '+' }, east.unsigned_abs());
            let mut zone = format!("{}{:02}", sign, a / 3600);
            if a % 3600 != 0 {
                zone.push_str(&format!(":{:02}", a % 3600 / 60));
            }
            if a % 60 != 0 {
                zone.push_str(&format!(":{:02}", a % 60));
            }
            Some(format!("{}{}", time_text(us.max(0) as u64), zone))
        }
        ("pg_lsn", b) if b.len() == 8 => {
            let n = u64::from_be_bytes(b.try_into().unwrap_or_default());
            Some(format!("{:X}/{:X}", n >> 32, n & 0xffff_ffff))
        }
        ("xid" | "cid", b) if b.len() == 4 => return Value::Int(u32::from_be_bytes(b.try_into().unwrap_or_default()) as i64),
        ("xid8", b) if b.len() == 8 => {
            let n = u64::from_be_bytes(b.try_into().unwrap_or_default());
            return i64::try_from(n).map_or_else(|_| crate::decimal::Dec::parse(&n.to_string()).map_or(Value::Nil, Value::Dec), Value::Int);
        }
        _ => None,
    };
    match text {
        Some(t) => Value::str(t),
        None if text_form(ty) => Value::str(String::from_utf8_lossy(raw)),
        None => Value::str(format!("\\x{}", hex(raw, ""))),
    }
}

/// Whether a type's binary form is its text: text and its kin, enums, citext, `xml`, `"char"`,
/// `refcursor`.
fn text_form(ty: &Type) -> bool {
    is_text_type(ty) || matches!(*ty, Type::XML | Type::CHAR | Type::REFCURSOR)
}

/// Microseconds since midnight as HH:MM:SS[.ffffff].
fn time_text(us: u64) -> String {
    let secs = us / 1_000_000;
    let frac = us % 1_000_000;
    let base = format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60);
    if frac == 0 {
        base
    } else {
        format!("{}.{}", base, format!("{:06}", frac).trim_end_matches('0'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a file failed, as far as PostgreSQL's words say it: a character of the file's text, which
    /// is a byte further where it is not ASCII; and with none, that the file was rolled back, before
    /// the code where there is one (FEEDBACK108.md, Q-1659; FEEDBACK43.md, Q-495; branch release-097).
    // tokio-postgres 0.7.19 reads `tcp_user_timeout` as PostgreSQL's own library does, in
    // milliseconds; 0.7.18 took seconds, so 30000 was over eight hours (pull request 28; branch
    // deps-december). 0 and less leave it to the system.
    #[test]
    fn a_urls_tcp_user_timeout_is_in_milliseconds() {
        let of = |v: &str| {
            let c: Result<tokio_postgres::Config, _> = format!("postgres://u@h/d?tcp_user_timeout={v}").parse();
            c.map(|c| c.get_tcp_user_timeout().copied()).map_err(|_| ())
        };
        let ms = |n| Ok(Some(std::time::Duration::from_millis(n)));
        assert_eq!(of("30000"), ms(30_000));
        assert_eq!(of("1"), ms(1));
        assert_eq!(of("0"), Ok(None));
        assert_eq!(of("-1"), Ok(None));
        assert_eq!(of("30s"), Err(()));
        assert_eq!(of(""), Err(()));
    }

    #[test]
    fn a_files_failure_is_placed_by_postgresqls_words() {
        let said = |e: &str| {
            let f = pg_failed(e.to_string(), "-- é\nselect x");
            (f.why, f.at)
        };
        assert_eq!(said("no column x, at character 13 [42703]"), ("no column x [42703]".to_string(), Some(13)));
        // Past the end: the end.
        assert_eq!(said("odd, at character 99"), ("odd".to_string(), Some(14)));
        assert_eq!(said("duplicate key [23505]"), ("duplicate key (the file was rolled back) [23505]".to_string(), None));
        assert_eq!(said("connection closed"), ("connection closed (the file was rolled back)".to_string(), None));
        assert_eq!(said("a ] alone]"), ("a ] alone] (the file was rolled back)".to_string(), None));
        assert_eq!(said("no number, at character x"), ("no number, at character x".to_string(), None));
    }

    // (FEEDBACK114.md, Q-1814; branch feedback114)
    #[test]
    fn what_is_kept_is_let_go_by_count_and_by_bytes() {
        let mut kept: HashMap<String, ()> = HashMap::new();
        assert!(!kept_is_full(&kept, 0) && !kept_is_full(&kept, KEPT_SQL));
        assert!(kept_is_full(&kept, KEPT_SQL + 1));
        // By count: 255 kept takes one more, 256 does not.
        for k in 0..255 {
            kept.insert(format!("select {}", k), ());
        }
        assert!(!kept_is_full(&kept, 10));
        kept.insert("select 255".into(), ());
        assert!(kept_is_full(&kept, 10) && kept_is_full(&kept, 0));
        // By bytes: what is kept and the one more, to the byte; text of another script by its bytes.
        let mut kept: HashMap<String, ()> = HashMap::new();
        kept.insert("x".repeat(KEPT_SQL - 100), ());
        kept.insert("\u{e9}".repeat(20), ());
        assert!(!kept_is_full(&kept, 60));
        assert!(kept_is_full(&kept, 61));
        // Long lists of every length: never more than the bound is kept, as `prepare` keeps them.
        let mut kept: HashMap<String, ()> = HashMap::new();
        for n in 60_000..60_100 {
            let sql = format!("select 1 where a in ({})", vec!["$1"; n].join(", "));
            if kept_is_full(&kept, sql.len()) {
                kept.clear();
            }
            kept.insert(sql, ());
            assert!(kept.keys().map(String::len).sum::<usize>() <= KEPT_SQL);
        }
        assert!(kept.len() < 100);
    }

    #[test]
    fn placeholders() {
        let p = |s: &str, _: &[Value]| crate::sql::scan(crate::sql::Dialect::Postgres, s).native().to_string();
        assert_eq!(p("select * from t where a = ? and b = ?", &[Value::Int(1), Value::Int(2)]), "select * from t where a = $1 and b = $2");
        assert_eq!(p("select '?', \"q?\", e'\\'?' -- ?\n, $$ ? $$, ? /* ? */", &[Value::Int(1)]), "select '?', \"q?\", e'\\'?' -- ?\n, $$ ? $$, $1 /* ? */");
        assert_eq!(p("select $1, ?", &[]), "select $1, ?");
        assert_eq!(p("select data ?| array['a'] from t where x = ?", &[]), "select data ?| array['a'] from t where x = $1");
        // jsonb's `?` after a value is the operator; after `=`, `(`, `,` or a keyword it is a parameter.
        assert_eq!(p("select * from t where data ? 'a' and x = ?", &[]), "select * from t where data ? 'a' and x = $1");
        assert_eq!(p("select x->'k' ? ?, (data) ? ?", &[]), "select x->'k' ? $1, (data) ? $2");
        assert_eq!(p("select ? limit ? offset ?", &[]), "select $1 limit $2 offset $3");
        assert_eq!(p("select * from t where a in (?, ?) and b between ? and ? or c like ?", &[]), "select * from t where a in ($1, $2) and b between $3 and $4 or c like $5");
        assert_eq!(p("select case when ? then ? else ? end", &[]), "select case when $1 then $2 else $3 end");
        let mut m = Map::new();
        m.insert("id".into(), Value::Int(1));
        m.insert("name".into(), Value::str("x"));
        let (scan, vals) = translate("select :id::text, :name, :id, ':no'", &[Value::map(m)]).unwrap();
        assert_eq!(scan.native(), "select $1::text, $2, $1, ':no'");
        assert_eq!(vals.len(), 2);
        assert_eq!(rewrite_numbered("a = $1 and b = $12", |n| (n == 12).then(|| "X".into())), "a = $1 and b = X");
        let several = |sql: &str| crate::sql::scan(crate::sql::Dialect::Postgres, sql).stmts.len() > 1;
        assert!(several("create table a (x int); create table b (y int);"));
        assert!(!several("insert into a values (';');"));
        // Quillo's own transactions, as `typed` needs to know (FEEDBACK55.md, Q-731).
        assert!(in_tx_after(false, "begin isolation level serializable"));
        assert!(in_tx_after(true, "savepoint quillo_tx_2"));
        assert!(in_tx_after(true, "rollback to savepoint quillo_tx_2; release savepoint quillo_tx_2"));
        assert!(!in_tx_after(true, "commit"));
        assert!(!in_tx_after(true, "prepare transaction 'g'"));
        assert!(!in_tx_after(false, "commit prepared 'g'"));
        assert!(!in_tx_after(true, "ROLLBACK"));
    }

    #[test]
    fn dates_and_numbers() {
        assert_eq!(date_text(0), "2000-01-01");
        assert_eq!(date_text(-1), "1999-12-31");
        assert_eq!(date_text(9131), "2024-12-31");
        assert_eq!(time_text(3_723_000_001), "01:02:03.000001");
        assert_eq!(pg_text(&Value::list(vec![Value::Int(1), Value::str("a\"b"), Value::Nil])), "{\"1\",\"a\\\"b\",NULL}");
        let o = take_options("postgres://h/db?pool_size=3&sslmode=require").unwrap();
        assert_eq!((o.url.as_str(), o.max, o.schema, o.tls.mode), ("postgres://h/db", 3, None, Some(SslMode::Require)));
        let o = take_options("postgres://h/db?schema=acme").unwrap();
        assert_eq!((o.url.as_str(), o.max, o.schema), ("postgres://h/db", DEFAULT_POOL, Some("acme".into())));
        // Other options stay in the URL, for the driver (FEEDBACK55.md, Q-737).
        let o = take_options("postgres://h/db?options=-c%20statement_timeout%3D100&schema=acme").unwrap();
        assert_eq!((o.url.as_str(), o.schema), ("postgres://h/db?options=-c%20statement_timeout%3D100", Some("acme".into())));
        assert!(take_options("postgres://h/db?schema=a;drop").is_err());
    }

    // FEEDBACK55.md, Q-732: JSON as a database gives it, read with no limit that fails the
    // whole query.
    #[test]
    fn json_a_database_gives_is_read_cell_by_cell() {
        // An error's own words (another test may have errors hidden as the server hides them).
        let j = |t: &str| match json_cell(t.as_bytes()).unwrap() {
            Value::Err(e, _, _) => format!("err(\"{}\")", e.display()),
            v => v.repr(),
        };
        assert_eq!(j(r#"{"a": [1, -2, 0.5, true, false, null, "x"], "b": {}}"#), r#"{ a: [1, -2, 0.5, true, false, null, "x"], b: {} }"#);
        assert_eq!(j("9223372036854775807"), "9223372036854775807");
        assert_eq!(j("9223372036854775808"), "9223372036854775808m");
        assert_eq!(j("-9223372036854775809"), "-9223372036854775809m");
        assert_eq!(j("79228162514264337593543950335"), "79228162514264337593543950335m");
        // Past a dec, a float; past a float, an error.
        assert_eq!(json_cell(b"79228162514264337593543950336").unwrap().repr(), Value::Float(79228162514264337593543950336.0).repr());
        assert_eq!(json_cell(format!("1{}", "0".repeat(308)).as_bytes()).unwrap().repr(), Value::Float(1e308).repr());
        assert!(j(&format!("1{}", "0".repeat(309))).contains("past what a float holds"));
        assert_eq!(json_cell(b"1e20").unwrap().repr(), Value::Float(1e20).repr());
        assert!(j("1e400").contains("the number 1e400 is past what a float holds"));
        assert!(j("-1e-400").contains("past what a float holds"));
        assert_eq!(j("0e-400"), "0.0");
        assert_eq!(j(r#""a\"b\\c\/\n\t\u00e9\ud83d\ude00""#), "\"a\\\"b\\\\c/\\n\\té😀\"");
        assert_eq!(j(r#""\ud800x""#), "\"\u{fffd}x\"");
        assert_eq!(j(r#""\udc00\ud800\u0041""#), "\"\u{fffd}\u{fffd}A\"");
        assert_eq!(j(" [ ] "), "[]");
        let deep = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
        assert!(!j(&deep(128)).contains("err("));
        assert!(j(&deep(129)).contains("it nests more than 128 deep"));
        for bad in ["", "[1,", "{\"a\" 1}", "{1: 2}", "tru", "[1] x", "\"abc", "\"\\q\"", "\"\\u12\"", "-", "nul"] {
            assert!(j(bad).starts_with("err(\"db: this JSON could not be read"), "{:?}: {}", bad, j(bad));
        }
    }

    // FEEDBACK55.md, Q-743, Q-744, Q-734, Q-742, Q-730.
    #[test]
    fn values_both_ways_as_postgresql_writes_them() {
        assert_eq!(date_text(-730_485), "0000-01-01");
        assert_eq!(date_text(-730_486), "-0001-12-31");
        assert_eq!(bc_text("-0043-03-15").as_deref(), Some("0044-03-15 BC"));
        assert_eq!(bc_text("0000-06-01").as_deref(), Some("0001-06-01 BC"));
        assert_eq!(bc_text(" -4713-11-24T00:00:00Z").as_deref(), Some("4714-11-24T00:00:00Z BC"));
        for t in ["0001-01-01", "2026-11-06", "-43-03-15", "infinity", "", "-", "0000", "12:00"] {
            assert_eq!(bc_text(t), None, "{}", t);
        }
        assert_eq!(f32_wide(0.1), 0.1);
        assert_eq!(f32_wide(3.4e38), 3.4e38);
        assert_eq!(f32_wide(-1.5), -1.5);
        assert!(f32_wide(f32::INFINITY).is_infinite() && f32_wide(f32::NAN).is_nan());
        let real = |v: Value| float_for(&v, &Type::FLOAT4).map_err(|e| e.to_string());
        let double = |v: Value| float_for(&v, &Type::FLOAT8).map_err(|e| e.to_string());
        assert!(real(Value::Float(1e39)).unwrap_err().contains("1e39 is out of range for type real"));
        assert!(real(Value::Float(1e-46)).unwrap_err().contains("out of range for type real"));
        assert!(real(Value::str("1e39")).unwrap_err().contains("out of range for type real"));
        assert!(double(Value::str("1e400")).unwrap_err().contains("out of range for type double precision"));
        assert!(double(Value::str("1e-400")).unwrap_err().contains("out of range"));
        assert!(double(Value::str("inf")).unwrap_err().contains("cannot be stored"));
        assert!(double(Value::str("x")).unwrap_err().contains("cannot send"));
        assert_eq!(real(Value::Float(-0.0)).unwrap().to_bits(), 0.0f64.to_bits());
        assert_eq!(double(Value::str("0e-400")).unwrap(), 0.0);
        assert_eq!(real(Value::Int(16_777_217)).unwrap(), 16_777_216.0);
        assert_eq!(double(Value::Dec(crate::decimal::Dec::parse("2.5").unwrap())).unwrap(), 2.5);
        assert_eq!(cast_name(&Type::BIT), "varbit");
        assert_eq!(cast_name(&Type::BIT_ARRAY), "varbit[]");
        assert_eq!(cast_name(&Type::DATE), "date");
        // By its type, whatever the bytes are.
        let tz = |us: i64, west: i32| other_type(&Type::TIMETZ, &[us.to_be_bytes().to_vec(), west.to_be_bytes().to_vec()].concat()).repr();
        assert_eq!(tz(0, 0), "\"00:00:00+00\"");
        assert_eq!(tz(43_200_000_000, -7200), "\"12:00:00+02\"");
        assert_eq!(tz(1_500_000, 19_815), "\"00:00:01.5-05:30:15\"");
        assert_eq!(other_type(&Type::REGTYPE, &[0, 0, 0, 23]).repr(), "\"\\\\x00000017\"");
        assert_eq!(other_type(&Type::REGTYPE, b"abcd").repr(), "\"\\\\x61626364\"");
        assert_eq!(other_type(&Type::PG_LSN, &0x16_b374_d848u64.to_be_bytes()).repr(), "\"16/B374D848\"");
        assert_eq!(other_type(&Type::XID, &7u32.to_be_bytes()).repr(), "7");
        assert_eq!(other_type(&Type::XID8, &u64::MAX.to_be_bytes()).repr(), "18446744073709551615m");
        assert_eq!(other_type(&Type::TEXT, "é".as_bytes()).repr(), "\"é\"");
        assert_eq!(other_type(&Type::XML, b"<a/>").repr(), "\"<a/>\"");
        assert_eq!(other_type(&Type::CHAR, b"x").repr(), "\"x\"");
        assert_eq!(other_type(&Type::TIMETZ, b"short").repr(), "\"\\\\x73686f7274\"");
    }

    // FEEDBACK55.md, Q-745 (found in review): what a connection lets go after a schema change.
    #[test]
    fn statements_on_what_changed_are_let_go() {
        let schema = Schema::default();
        let keep = |names: &[&str]| -> (HashMap<String, u8>, HashMap<String, Option<u8>>) {
            let stmts = names.iter().map(|n| (n.to_string(), 0)).collect();
            let typed = names.iter().map(|n| (format!("23,\0{}", n), Some(0))).collect();
            (stmts, typed)
        };
        let sqls = ["select * from a", "select * from b join c on true", "select f(x) from d"];
        schema.note(Some(vec!["b".into()]));
        let (mut stmts, mut typed) = keep(&sqls);
        let_go(&schema, 0, &mut stmts, &mut typed);
        assert!(stmts.contains_key("select * from a") && !stmts.contains_key("select * from b join c on true") && stmts.len() == 2);
        assert_eq!(typed.len(), 2);
        // A function's change; then one of any name, which lets go all.
        schema.note(Some(vec!["f".into()]));
        let (mut stmts, mut typed) = keep(&sqls);
        let_go(&schema, 1, &mut stmts, &mut typed);
        assert!(!stmts.contains_key("select f(x) from d") && stmts.len() == 2);
        schema.note(None);
        let (mut stmts, mut typed) = keep(&sqls);
        let_go(&schema, 2, &mut stmts, &mut typed);
        assert!(stmts.is_empty() && typed.is_empty());
        // Further behind than it remembers: all.
        for _ in 0..SCHEMA_LOG {
            schema.note(Some(vec!["zz".into()]));
        }
        assert_eq!(schema.since(2), None);
        assert_eq!(schema.since(3).map(|n| n.len()), Some(SCHEMA_LOG));
        assert_eq!(schema.since(schema.count.load(Relaxed) - 1), Some(vec!["zz".into()]));
        assert_eq!(schema.since(schema.count.load(Relaxed)), Some(Vec::new()));
    }

    // FEEDBACK55.md, Q-756: an array that does not start at 1, and a jsonb[]'s lists.
    #[test]
    fn arrays_keep_their_bounds_and_json_arrays_their_items() {
        let be = |xs: &[i32]| xs.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        assert_eq!(array(&Type::INT4, &be(&[1, 0, 23, 2, 0, 4, 7, 4, 8])).unwrap().repr(), "\"[0:1]={\\\"7\\\",\\\"8\\\"}\"");
        assert_eq!(array(&Type::INT4, &be(&[1, 0, 23, 2, 1, 4, 7, 4, 8])).unwrap().repr(), "[7, 8]");
        assert_eq!(array(&Type::INT4, &be(&[1, 0, 23, 1, -3, 4, 7])).unwrap().repr(), "\"[-3:-3]={\\\"7\\\"}\"");
        assert_eq!(array(&Type::INT4, &be(&[0, 0, 23])).unwrap().repr(), "[]");
        let list = Value::list(vec![Value::list(vec![Value::Int(1)]), Value::str("{\"a\":1}"), Value::Nil, Value::map(Map::new())]);
        assert_eq!(pg_text_as(&list, &Type::JSONB_ARRAY, true), r#"{"[1]","{\"a\":1}",NULL,"{}"}"#);
        assert_eq!(pg_text_as(&list, &Type::JSONB_ARRAY, false), r#"{"[1]","\"{\\\"a\\\":1}\"",NULL,"{}"}"#);
        assert_eq!(pg_text_as(&list, &Type::INT4_ARRAY, true), pg_text(&list));
        assert_eq!(pg_text_as(&Value::str("-0043-03-15"), &Type::DATE, false), "0044-03-15 BC");
        assert_eq!(pg_text_as(&Value::str("-0043-03-15"), &Type::TEXT, false), "-0043-03-15");
    }

    #[test]
    fn lengths_a_server_sends_are_checked() {
        let be = |xs: &[i32]| xs.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        // What the review saw: negative sizes cast to huge ones.
        assert!(array(&Type::INT4, &be(&[-1, 0, 23])).is_err());
        assert!(array(&Type::INT4, &be(&[1, 0, 23, -1, 1])).is_err());
        assert!(array(&Type::INT4, &be(&[1, 0, 23, i32::MAX, 1])).is_err());
        assert!(array(&Type::INT4, &be(&[2, 0, 23, 65536, 1, 65536, 1])).is_err());
        assert!(array(&Type::INT4, &be(&[7, 0, 23])).is_err());
        let ok = array(&Type::INT4, &be(&[1, 0, 23, 2, 1, 4, 7, -1])).unwrap();
        assert_eq!(ok.repr(), "[7, null]");
        let n = |h: [i16; 4]| h.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        assert!(numeric(&n([-1, 0, 0, 0])).is_err());
        assert!(numeric(&n([0, 0, 0, -1])).is_err());
        assert_eq!(numeric(&n([0, 0, 0, 2])).unwrap().repr(), "0.00m");
    }

    #[test]
    fn tls_is_required_for_a_server_on_another_machine() {
        let mode = |url: &str| {
            let o = take_options(url).unwrap();
            let c: tokio_postgres::Config = o.url.parse().unwrap();
            o.tls.mode_for(&c)
        };
        // What the review saw: `prefer`, which someone in the middle can turn off.
        assert_eq!(mode("postgres://u:p@db.example.com/app"), SslMode::VerifyFull);
        assert_eq!(mode("postgres://u:p@10.0.0.5:5432/app"), SslMode::VerifyFull);
        assert_eq!(mode("postgres://u:p@db.example.com/app?hostaddr=127.0.0.1"), SslMode::VerifyFull);
        assert_eq!(mode("postgres://u:p@localhost/app?hostaddr=10.0.0.5"), SslMode::VerifyFull);
        // Said in the URL: as it says. On this machine: Postgres's default.
        assert_eq!(mode("postgres://u:p@db.internal/app?sslmode=disable"), SslMode::Disable);
        assert_eq!(mode("postgres://u:p@db.internal/app?sslmode=verify-ca&sslrootcert=/ca.pem"), SslMode::VerifyCa);
        assert_eq!(mode("postgres://u:p@db.internal/app?sslmode=require"), SslMode::Require);
        for local in ["postgres://u@localhost/app", "postgres://u@127.0.0.1:5432/app", "postgres://u@[::1]/app"] {
            assert_eq!(mode(local), SslMode::Prefer, "{}", local);
        }
        // A Unix socket has no TLS, as in libpq, unless the URL says so.
        #[cfg(unix)]
        {
            assert_eq!(mode("postgres://u@%2Ftmp%2Fpg:5432/app"), SslMode::Disable);
            assert_eq!(mode("postgres://u@%2Ftmp%2Fpg:5432/app?sslmode=require"), SslMode::Require);
        }
        // The operating system's CAs: only to check the server's name too.
        assert_eq!(mode("postgres://u@localhost/app?sslrootcert=system"), SslMode::VerifyFull);
        assert!(take_options("postgres://h/db?sslmode=allow").is_err());
    }

    #[test]
    fn tls_options_leave_the_url_and_say_what_is_checked() {
        let o = take_options("postgres://u@h/db?sslmode=verify-ca&sslrootcert=%2Fetc%2Fdb%20ca.pem&connect_timeout=5&sslcert=/c.pem&sslkey=/k.pem").unwrap();
        assert_eq!(o.url, "postgres://u@h/db?connect_timeout=5");
        assert_eq!(o.tls, Tls { mode: Some(SslMode::VerifyCa), root: Some("/etc/db ca.pem".into()), cert: Some("/c.pem".into()), key: Some("/k.pem".into()), min13: None, pq: false });
        let t = |root: Option<&str>| Tls { root: root.map(str::to_string), ..Tls::default() };
        assert_eq!(t(None).check(SslMode::VerifyFull), Check::ChainAndName);
        assert_eq!(t(None).check(SslMode::Require), Check::Nothing);
        assert_eq!(t(None).check(SslMode::Prefer), Check::Nothing);
        // libpq's: a root certificate given makes `require` check the chain.
        assert_eq!(t(Some("/ca.pem")).check(SslMode::Require), Check::Chain);
        assert_eq!(t(Some("/ca.pem")).check(SslMode::VerifyCa), Check::Chain);
        assert_eq!(t(Some("/ca.pem")).check(SslMode::Disable), Check::Nothing);
        let err = |tls: Tls, mode| tls.client_config(mode).err().unwrap_or_default();
        assert!(err(t(None), SslMode::VerifyCa).contains("needs sslrootcert"));
        assert!(err(t(Some("system")), SslMode::Require).contains("needs sslmode=verify-full"));
        assert!(err(t(Some("/no/such/ca.pem")), SslMode::VerifyFull).contains("sslrootcert /no/such/ca.pem"));
        assert!(err(Tls { cert: Some("/c.pem".into()), ..Tls::default() }, SslMode::Require).contains("go together"));
        assert!(t(None).client_config(SslMode::VerifyFull).is_ok());
        assert!(t(None).client_config(SslMode::Require).is_ok());
    }

    // FEEDBACK125.md, Q-2033 (branch feedback123-130): the URL's `tls_min` and `post_quantum`.
    #[test]
    fn q2033_the_url_says_what_the_links_tls_may_settle_on() {
        let tls = |query: &str| take_options(&format!("postgres://u@db.example.com/app?{}", query)).map(|o| (o.tls, o.url));
        // Read, and not handed on to the driver, which has no such options.
        let (t, url) = tls("tls_min=1.3&connect_timeout=5&post_quantum=require").unwrap();
        assert_eq!((t.min13, t.pq, url.as_str()), (Some(true), true, "postgres://u@db.example.com/app?connect_timeout=5"));
        assert_eq!(tls("tls_min=1.2").unwrap().0.min13, Some(false));
        assert_eq!(tls("post_quantum=prefer").unwrap().0, Tls::default());
        assert_eq!(tls("sslmode=require").unwrap().0.min13, None);
        // Each is one of its two words.
        for wrong in ["tls_min=1.1", "tls_min=1.4", "tls_min=", "tls_min=TLSv1.3", "tls_min=13"] {
            assert!(tls(wrong).unwrap_err().starts_with("bad tls_min: "), "{}", wrong);
        }
        assert_eq!(tls("tls_min=1.0").unwrap_err(), "bad tls_min: \"1.0\" (1.2 or 1.3)");
        for wrong in ["post_quantum=required", "post_quantum=true", "post_quantum=", "post_quantum=Require"] {
            assert!(tls(wrong).unwrap_err().starts_with("bad post_quantum: "), "{}", wrong);
        }
        assert_eq!(tls("post_quantum=yes").unwrap_err(), "bad post_quantum: \"yes\" (prefer or require)");
        // The two that cannot both hold, in either order.
        for both in ["tls_min=1.2&post_quantum=require", "post_quantum=require&tls_min=1.2"] {
            assert!(tls(both).unwrap_err().starts_with("post_quantum=require with tls_min=1.2: TLS 1.2 has no post-quantum key exchange"), "{}", both);
        }
        assert!(tls("tls_min=1.2&post_quantum=prefer").is_ok() && tls("tls_min=1.3&post_quantum=require").is_ok());
        // `quillo`'s list of the URL's options has both: a misspelt one is still named.
        assert!(URL_OPTIONS.contains(&"tls_min") && URL_OPTIONS.contains(&"post_quantum"));
        assert_eq!(url_refused("postgres://h/db?tls_minimum=1.3", "invalid connection string"), "the PostgreSQL URL has no option `tls_minimum` (it takes sslmode, schema, pool_size, options, …)");
    }

    #[test]
    fn q2033_a_floor_in_the_url_is_the_handshakes_and_asks_for_tls() {
        let of = |url: &str| {
            let o = take_options(url).unwrap();
            let c: tokio_postgres::Config = o.url.parse().unwrap();
            (o.tls.clone(), o.tls.mode_for(&c), c)
        };
        // No word, no `--secure` (this process's tests run under none): no floor, as before.
        let (t, mode, _) = of("postgres://u@localhost/app");
        assert_eq!((t.floor(), t.strict(), mode), (crate::tls::Floor::default(), false, SslMode::Prefer));
        let (t, _, _) = of("postgres://u@localhost/app?tls_min=1.2&post_quantum=prefer");
        assert_eq!((t.floor(), t.strict()), (crate::tls::Floor::default(), false));
        // On this machine `prefer` is the default, which takes a server with no TLS: a URL
        // that holds the TLS asks for it. On another machine it is checked in full, as before.
        for word in ["tls_min=1.3", "post_quantum=require", "tls_min=1.3&post_quantum=require"] {
            let (t, mode, _) = of(&format!("postgres://u@localhost/app?{}", word));
            assert_eq!((t.strict(), mode), (true, SslMode::Require), "{}", word);
            assert_eq!(of(&format!("postgres://u@db.example.com/app?{}", word)).1, SslMode::VerifyFull, "{}", word);
            assert_eq!(of(&format!("postgres://u@localhost/app?sslmode=verify-ca&sslrootcert=/ca.pem&{}", word)).1, SslMode::VerifyCa, "{}", word);
        }
        let (t, _, _) = of("postgres://u@localhost/app?tls_min=1.3");
        assert_eq!((t.floor(), t.floor_from()), (crate::tls::Floor { min13: true, pq: false }, "the URL (`tls_min=1.3`)".to_string()));
        let (t, _, _) = of("postgres://u@localhost/app?post_quantum=require");
        assert_eq!((t.floor(), t.floor_from()), (crate::tls::Floor { min13: true, pq: true }, "the URL (`post_quantum=require`)".to_string()));
        assert_eq!(of("postgres://u@localhost/app").0.floor_from(), "--secure");
        // The handshake's settings are the floor's: one version, and with `post_quantum=require`
        // no classical group.
        let config = |word: &str| of(&format!("postgres://u@localhost/app?sslmode=require&{}", word)).0.client_config(SslMode::Require).unwrap();
        let groups = |c: &rustls::ClientConfig| -> Vec<String> { c.crypto_provider().kx_groups.iter().map(|g| format!("{:?}", g.name())).collect() };
        assert_eq!(groups(&config("connect_timeout=5")), crate::tls::groups());
        assert_eq!(groups(&config("tls_min=1.3")), crate::tls::groups());
        assert_eq!(groups(&config("post_quantum=require")), ["X25519MLKEM768", "secp256r1MLKEM768", "secp384r1MLKEM1024", "MLKEM1024", "MLKEM768"]);
        // A link that has no TLS, or may end without it, cannot be held: said before connecting.
        let refused = |url: &str| {
            let (t, _, mut c) = of(url);
            t.settle(&mut c).err().unwrap_or_default()
        };
        assert_eq!(refused("postgres://u@localhost/app?sslmode=disable&tls_min=1.3"), "tls_min=1.3 with sslmode=disable: the link has no TLS to hold");
        assert_eq!(refused("postgres://u@db.example.com/app?sslmode=disable&post_quantum=require"), "post_quantum=require with sslmode=disable: the link has no TLS to hold");
        assert_eq!(refused("postgres://u@localhost/app?sslmode=prefer&tls_min=1.3"), "tls_min=1.3 with sslmode=prefer: a server with no TLS would be taken in the clear; say sslmode=require or more");
        #[cfg(unix)]
        assert_eq!(refused("postgres://u@%2Ftmp%2Fpg:5432/app?post_quantum=require"), "post_quantum=require: a link over a Unix socket has no TLS to hold; leave it out");
        // What holds nothing is no refusal: `tls_min=1.2`, with any mode, and a floor with TLS.
        for fine in ["sslmode=disable&tls_min=1.2", "sslmode=prefer&tls_min=1.2&post_quantum=prefer", "tls_min=1.3", "sslmode=require&post_quantum=require"] {
            assert_eq!(refused(&format!("postgres://u@localhost/app?{}", fine)), "", "{}", fine);
        }
    }

    /// The certificates a server could present, checked as each mode does
    /// (the verifier the connection would use, without a server).
    #[test]
    fn certificates_are_checked_as_the_mode_says() {
        use rustls::pki_types::{ServerName, UnixTime};
        let dir = std::env::temp_dir().join(format!("quillo-pg-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ca = |name: &str| {
            let key = rcgen::KeyPair::generate().unwrap();
            let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
            p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            p.distinguished_name.push(rcgen::DnType::CommonName, name);
            let cert = p.self_signed(&key).unwrap();
            std::fs::write(dir.join(format!("{}.pem", name)), cert.pem()).unwrap();
            rcgen::Issuer::new(p, key)
        };
        let ours = ca("ours");
        let _theirs = ca("theirs");
        let server = rcgen::CertificateParams::new(vec!["db.example.internal".to_string()]).unwrap().signed_by(&rcgen::KeyPair::generate().unwrap(), &ours).unwrap();
        let der = server.der().clone();
        let check = |tls: &Tls, mode: SslMode, host: &str| {
            let v = tls.verifier(mode, crate::tls::provider()).unwrap();
            v.verify_server_cert(&der, &[], &ServerName::try_from(host.to_string()).unwrap(), &[], UnixTime::now()).is_ok()
        };
        let ok = |root: &str, mode: SslMode, host: &str| check(&Tls { root: Some(dir.join(root).to_str().unwrap().to_string()), ..Tls::default() }, mode, host);
        assert!(ok("ours.pem", SslMode::VerifyFull, "db.example.internal"));
        assert!(!ok("ours.pem", SslMode::VerifyFull, "10.0.0.5"));
        assert!(!ok("theirs.pem", SslMode::VerifyFull, "db.example.internal"));
        assert!(ok("ours.pem", SslMode::VerifyCa, "10.0.0.5"));
        assert!(!ok("theirs.pem", SslMode::VerifyCa, "10.0.0.5"));
        assert!(!ok("theirs.pem", SslMode::Require, "db.example.internal"));
        // Without a root certificate, `require` takes any.
        assert!(check(&Tls::default(), SslMode::Require, "x"));
        // And the usual public CAs do not know a private one's.
        assert!(!check(&Tls::default(), SslMode::VerifyFull, "db.example.internal"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
