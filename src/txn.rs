//! `db.transaction`'s options: an isolation level, and trying again when
//! another transaction got in the way.
//!
//! ```text
//! db.transaction(() => { ... })                                      // as before
//! db.transaction({ isolation: "serializable", retries: 3 }, () => { ... })
//! ```
//!
//! - `isolation`: `"serializable"`, `"repeatable_read"` or `"read_committed"`.
//!   PostgreSQL begins with `begin isolation level ...`; MySQL runs `set
//!   transaction isolation level ...` before `begin` (it applies to that
//!   transaction only). SQLite has one writer at a time, so its transactions
//!   are serializable whatever is asked; with options, it begins with
//!   `begin immediate`, taking the write lock at once rather than at the
//!   first write (where another process holding it would fail the
//!   transaction part way).
//! - `retries`: how many times to run the whole function again when the
//!   database gave up on the transaction because of another one: PostgreSQL's
//!   serialization failures and deadlocks (SQLSTATE 40001 and 40P01),
//!   MySQL's deadlocks, lock wait timeouts, rows changed since the snapshot
//!   and tables made since it began (1213, 1205, 1020, 1412), and SQLite's
//!   busy database (another process writing). Each try waits a little
//!   longer than the one before, with some randomness, so the transactions
//!   that collided do not collide again. Any other failure ends it at once.
//!
//! A nested transaction is a savepoint inside the outermost one, whose
//! isolation it cannot change: asking is an error. Only the outermost
//! retries (a conflict aborts the whole transaction, not a savepoint).
//!
//! Once a statement has failed that way, the transaction is over: Postgres
//! refuses the rest, and MySQL has already rolled it back (what came next
//! would run outside any transaction). So the next statements of the try
//! fail at once (see `db::Pinned`), and a function that ignores the error
//! still does not commit.

use crate::interp::{fail, Ctrl, Interp};
use crate::value::*;

type R = Result<Value, Ctrl>;

/// A transaction's isolation level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Isolation {
    Serializable,
    RepeatableRead,
    ReadCommitted,
}

impl Isolation {
    fn sql(self) -> &'static str {
        match self {
            Isolation::Serializable => "serializable",
            Isolation::RepeatableRead => "repeatable read",
            Isolation::ReadCommitted => "read committed",
        }
    }
}

/// What `db.transaction({ ... }, f)` was given.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub isolation: Option<Isolation>,
    pub retries: u32,
    /// Options were given at all (SQLite then begins `immediate`).
    pub given: bool,
    /// The database refuses every write in it: how the MCP door runs a tool found to only read,
    /// so a statement misjudged fails instead of writing. Not an option a program writes
    /// (FEEDBACK56.md, Q-858; branch feedback56).
    pub read_only: bool,
}

/// The most `retries` may be: past that, something else is wrong.
const MAX_RETRIES: i64 = 20;

/// The options `db.transaction` takes.
pub const OPTIONS: [&str; 2] = ["isolation", "retries"];

/// Reads `{ isolation, retries }` (other keys are left to the caller: see
/// `idempotent`, which takes these too).
pub fn options(v: &Value, f: &str, line: u32) -> Result<Options, Ctrl> {
    let Value::Map(m) = v else {
        return fail(line, format!("`{}` expects options as a map, like {{ isolation: \"serializable\", retries: 3 }}", f));
    };
    let mut o = Options { given: true, ..Options::default() };
    // A key misspelled was the default, quietly: `isolaton` ran at read committed (FEEDBACK55.md,
    // Q-738; branch feedback55). `idempotent` reads its own.
    if f == "db.transaction" {
        if let Some(k) = m.keys().find(|k| !OPTIONS.contains(&k.as_str())) {
            return fail(line, format!("`db.transaction` has no option `{}` ({})", k, OPTIONS.join(", ")));
        }
    }
    match m.get("isolation") {
        None | Some(Value::Nil) => {}
        Some(Value::Str(s) | Value::Css(s)) => {
            o.isolation = Some(match &**s {
                "serializable" => Isolation::Serializable,
                "repeatable_read" => Isolation::RepeatableRead,
                "read_committed" => Isolation::ReadCommitted,
                other => return fail(line, isolation_refused(f, other)),
            })
        }
        Some(other) => return fail(line, format!("`{}`'s isolation is a string, got {}", f, other.type_name())),
    }
    match m.get("retries") {
        None | Some(Value::Nil) => {}
        Some(Value::Int(n)) if (0..=MAX_RETRIES).contains(n) => o.retries = *n as u32,
        Some(other) => return fail(line, format!("`{}`'s retries is a number from 0 to {}, got {}", f, MAX_RETRIES, other.repr())),
    }
    Ok(o)
}

/// The statement that begins the outermost transaction. Read-only, PostgreSQL's `begin read
/// only` and MySQL's and MariaDB's `start transaction read only`, whose `begin` takes no mode
/// (FEEDBACK56.md, Q-858; branch feedback56).
pub(crate) fn begin_sql(mysql: bool, isolation: Option<Isolation>, read_only: bool) -> String {
    let begin = match (mysql, read_only) {
        (_, false) => "begin",
        (false, true) => "begin read only",
        (true, true) => "start transaction read only",
    };
    match (isolation, mysql) {
        (None, _) => begin.into(),
        (Some(i), false) if read_only => format!("begin isolation level {}, read only", i.sql()),
        (Some(i), false) => format!("begin isolation level {}", i.sql()),
        // For the next transaction only.
        (Some(i), true) => format!("set transaction isolation level {}; {}", i.sql(), begin),
    }
}

/// Runs `body` in a transaction on connection `on` (None: the program's
/// database), trying again as the options allow.
pub fn run(it: &mut Interp, on: Option<usize>, opts: &Options, line: u32, body: &mut dyn FnMut(&mut Interp) -> R) -> R {
    let mut tries = 0;
    loop {
        let (r, conflict) = crate::db::attempt(it, on, opts, line, body);
        if !conflict || tries >= opts.retries {
            return r;
        }
        tries += 1;
        backoff(it, tries);
    }
}

/// Waits before try `n` (1, 2, ...): about 10 ms, then twice as long each
/// time up to 320 ms, give or take half, so two transactions that collided
/// are unlikely to start again together.
fn backoff(it: &mut Interp, n: u32) {
    let base = 10u64 << (n - 1).min(5);
    let ms = fastrand::u64(base / 2..=base + base / 2);
    it.unlocked(move || std::thread::sleep(std::time::Duration::from_millis(ms)));
}

/// What a try that conflicted gives when there are no tries left, and its
/// function did not see the error (it went on, or the commit failed).
pub(crate) fn gave_up() -> Value {
    Value::err(Value::str(
        "db: the transaction was rolled back: it conflicted with another (a serialization failure or a deadlock); try again, or give it retries",
    ))
}

/// The isolation levels `db.transaction` takes.
pub const ISOLATIONS: [&str; 3] = ["serializable", "repeatable_read", "read_committed"];

/// What `f` says of an isolation it does not take, with the nearest it does: `"serialisable"`
/// (FEEDBACK108.md, Q-1670; branch feedback107-109). `quillo check` says the same of one written
/// out.
pub fn isolation_refused(f: &str, got: &str) -> String {
    let low = got.to_ascii_lowercase().replace([' ', '-'], "_");
    let near = ISOLATIONS.iter().map(|o| (crate::check::edit_distance(&low, o), *o)).filter(|(d, _)| *d <= 3).min();
    let hint = near.map_or_else(String::new, |(_, o)| format!(" (did you mean {:?}?)", o));
    let shown: String = got.chars().take(40).collect();
    format!("`{}`'s isolation is \"serializable\", \"repeatable_read\" or \"read_committed\", got {:?}{}", f, shown, hint)
}
