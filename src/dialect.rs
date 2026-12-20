//! The SQL Quillo writes itself (its own tables, transactions, `db.atomic`, migrations), where the
//! databases differ in it: each difference once, by `Dialect`, where a driver's author finds them
//! all. They were beside each use, in six files (FEEDBACK43.md, Q-495; branch feedback43-drivers).
//! How each database reads the program's SQL is `sql.rs`'s.

use crate::sql::Dialect;
use crate::txn::Isolation;

impl Dialect {
    fn mysql(self) -> bool {
        self == Dialect::Mysql
    }

    /// A name, quoted as the database reads one: MySQL reads `"x"` as text.
    pub(crate) fn quote(self, name: &str) -> String {
        // Its own mark in a name is written twice: a schema's name may have one (FEEDBACK135.md,
        // Q-2215; branch feedback135).
        let q = if self.mysql() { '`' } else { '"' };
        format!("{q}{}{q}", name.replace(q, &format!("{q}{q}")))
    }

    /// The type of a text column that is a key, or short: MySQL takes no `text` as one, and holds
    /// `most` characters.
    pub(crate) fn short(self, most: usize) -> String {
        if self.mysql() { format!("varchar({})", most) } else { "text".to_string() }
    }

    /// Puts a row in, unless one with its key is there: whether it did is its count of changes.
    pub(crate) fn insert_new(self, table: &str, columns: &[&str], key: &str) -> String {
        let values = insert_values(table, columns);
        if self.mysql() { format!("insert ignore {}", values) } else { format!("insert {} on conflict ({}) do nothing", values, key) }
    }

    /// Puts a row in, or sets `set` in the one that has its key.
    pub(crate) fn upsert(self, table: &str, columns: &[&str], key: &str, set: &[&str]) -> String {
        let values = insert_values(table, columns);
        let each = |f: &dyn Fn(&str) -> String| set.iter().map(|c| f(c)).collect::<Vec<_>>().join(", ");
        if self.mysql() {
            format!("insert {} on duplicate key update {}", values, each(&|c| format!("{c} = values({c})")))
        } else {
            format!("insert {} on conflict ({}) do update set {}", values, key, each(&|c| format!("{c} = excluded.{c}")))
        }
    }

    /// `upsert` of one column, only where the new value is past the one there: in one statement
    /// where its count of changes says which. MySQL counts the rows an update matches (Q-739), so
    /// it has none: the row goes in with `insert_new`, or is updated apart.
    pub(crate) fn upsert_later(self, table: &str, key: &str, at: &str) -> Option<String> {
        (!self.mysql()).then(|| format!("{} where {table}.{at} < excluded.{at}", self.upsert(table, &[key, at], key, &[at])))
    }

    /// The statement that begins the outermost transaction. Read-only, PostgreSQL's `begin read
    /// only` and MySQL's and MariaDB's `start transaction read only`, whose `begin` takes no mode
    /// (FEEDBACK56.md, Q-858; branch feedback56).
    pub(crate) fn begin(self, isolation: Option<Isolation>, read_only: bool) -> String {
        let begin = match (self.mysql(), read_only) {
            (_, false) => "begin",
            (false, true) => "begin read only",
            (true, true) => "start transaction read only",
        };
        match (isolation, self.mysql()) {
            (None, _) => begin.into(),
            (Some(i), false) if read_only => format!("begin isolation level {}, read only", i.sql()),
            (Some(i), false) => format!("begin isolation level {}", i.sql()),
            // For the next transaction only.
            (Some(i), true) => format!("set transaction isolation level {}; {}", i.sql(), begin),
        }
    }

    // A server database's part in `db.atomic`, by its id: PostgreSQL's prepared transactions,
    // MySQL's XA ones. (SQLite cannot prepare one: its part is a savepoint, released last.)

    pub(crate) fn part_begin(self, id: &str) -> String {
        if self.mysql() { format!("xa start '{}'", id) } else { "begin".to_string() }
    }

    pub(crate) fn part_prepare(self, id: &str) -> Vec<String> {
        if self.mysql() { vec![format!("xa end '{}'", id), format!("xa prepare '{}'", id)] } else { vec![format!("prepare transaction '{}'", id)] }
    }

    /// Commits a prepared part, on any connection.
    pub(crate) fn part_commit(self, id: &str) -> String {
        if self.mysql() { format!("xa commit '{}'", id) } else { format!("commit prepared '{}'", id) }
    }

    /// Rolls a part back: a prepared one on any connection, else on its own. Each is sent whatever
    /// the one before it gave (`xa end` fails where a failed prepare had ended it).
    pub(crate) fn part_rollback(self, id: &str, prepared: bool) -> Vec<String> {
        match (self.mysql(), prepared) {
            (false, true) => vec![format!("rollback prepared '{}'", id)],
            (false, false) => vec!["rollback".to_string()],
            (true, true) => vec![format!("xa rollback '{}'", id)],
            (true, false) => vec![format!("xa end '{}'", id), format!("xa rollback '{}'", id)],
        }
    }

    /// The parts left prepared: the statement that lists them, and the column of their ids.
    pub(crate) fn parts_left(self) -> Option<(&'static str, &'static str)> {
        match self {
            Dialect::Sqlite => None,
            Dialect::Postgres => Some(("select gid from pg_prepared_xacts where gid like 'quillo%'", "gid")),
            Dialect::Mysql => Some(("xa recover", "data")),
        }
    }

    // Migrations (`migrate.rs`).

    /// One server at a time, across every server sharing the database: taken, and let go. (SQLite
    /// has an immediate transaction instead.)
    pub(crate) fn migration_lock(self) -> (&'static str, &'static str) {
        match self {
            Dialect::Mysql => ("select get_lock('quillo_migrations', 600) as got", "select release_lock('quillo_migrations') as released"),
            _ => ("select pg_advisory_lock(7171717171)", "select pg_advisory_unlock(7171717171)"),
        }
    }

    /// The table of the migrations applied.
    pub(crate) fn migration_table(self) -> &'static str {
        match self {
            Dialect::Mysql => "create table if not exists _quillo_migrations (name varchar(255) primary key, sha256 char(64) not null, applied_at varchar(32) not null)",
            _ => "create table if not exists _quillo_migrations (name text primary key, sha256 text not null, applied_at text not null)",
        }
    }

    /// Where that table is made, as a server names the place: asked before any file runs.
    pub(crate) fn migration_home(self) -> &'static str {
        match self {
            Dialect::Mysql => "select database() as home",
            _ => "select current_schema()::text as home",
        }
    }

    /// The time now as text, as `_quillo_migrations` keeps it.
    pub(crate) fn now_text(self) -> &'static str {
        match self {
            Dialect::Sqlite => "datetime('now')",
            Dialect::Postgres => "now()::text",
            Dialect::Mysql => "cast(now() as char)",
        }
    }

    /// What became of a migration's file that failed: MySQL commits a schema change as it runs.
    pub(crate) fn migration_undone(self) -> &'static str {
        match self {
            Dialect::Mysql => "on MySQL, its schema changes before the failure stay: they commit as they run",
            _ => "the file was rolled back",
        }
    }
}

fn insert_values(table: &str, columns: &[&str]) -> String {
    format!("into {} ({}) values ({})", table, columns.join(", "), vec!["?"; columns.len()].join(", "))
}

#[cfg(test)]
mod tests {
    use super::Dialect::{self, *};
    use crate::txn::Isolation;

    /// Quillo's own statements are, to the letter, what each database was sent before they were
    /// gathered here: two servers of two versions share these tables (FEEDBACK43.md, Q-495).
    #[test]
    fn quillos_own_statements_are_what_they_were() {
        let later = ["tenant", "made", "at"];
        let up = |d: Dialect| d.upsert("_quillo_later_tenants", &later, "tenant", &later[1..]);
        assert_eq!(up(Mysql), "insert into _quillo_later_tenants (tenant, made, at) values (?, ?, ?) on duplicate key update made = values(made), at = values(at)");
        for d in [Sqlite, Postgres] {
            assert_eq!(up(d), "insert into _quillo_later_tenants (tenant, made, at) values (?, ?, ?) on conflict (tenant) do update set made = excluded.made, at = excluded.at");
            assert_eq!(d.upsert_later("_quillo_jobs", "name", "at").unwrap(), "insert into _quillo_jobs (name, at) values (?, ?) on conflict (name) do update set at = excluded.at where _quillo_jobs.at < excluded.at");
            assert_eq!(d.insert_new("t", &["id"], "id"), "insert into t (id) values (?) on conflict (id) do nothing");
            assert_eq!((d.short(64), d.quote("a b")), ("text".to_string(), "\"a b\"".to_string()));
        }
        assert_eq!(Mysql.upsert_later("_quillo_jobs", "name", "at"), None);
        assert_eq!(Mysql.insert_new("_quillo_jobs", &["name", "at"], "name"), "insert ignore into _quillo_jobs (name, at) values (?, ?)");
        assert_eq!((Mysql.short(64), Mysql.quote("a b")), ("varchar(64)".to_string(), "`a b`".to_string()));
    }

    #[test]
    fn a_transaction_begins_as_each_database_takes_it() {
        let all = |d: Dialect| [(None, false), (None, true), (Some(Isolation::Serializable), false), (Some(Isolation::Serializable), true)].map(|(i, r)| d.begin(i, r));
        assert_eq!(all(Postgres), ["begin", "begin read only", "begin isolation level serializable", "begin isolation level serializable, read only"]);
        assert_eq!(all(Mysql), ["begin", "start transaction read only", "set transaction isolation level serializable; begin", "set transaction isolation level serializable; start transaction read only"]);
    }

    /// The time `_quillo_migrations` keeps, asked of each database as text (FEEDBACK43.md, Q-495;
    /// branch release-097).
    #[test]
    fn each_database_gives_the_time_as_text() {
        assert_eq!([Sqlite, Postgres, Mysql].map(Dialect::now_text), ["datetime('now')", "now()::text", "cast(now() as char)"]);
    }

    /// Each end of a part of `db.atomic`, prepared or not.
    #[test]
    fn a_part_of_atomic_ends_as_each_database_takes_it() {
        assert_eq!((Postgres.part_begin("g"), Postgres.part_prepare("g"), Postgres.part_commit("g")), ("begin".into(), vec!["prepare transaction 'g'".into()], "commit prepared 'g'".into()));
        assert_eq!((Postgres.part_rollback("g", true), Postgres.part_rollback("g", false)), (vec!["rollback prepared 'g'".to_string()], vec!["rollback".to_string()]));
        assert_eq!((Mysql.part_begin("g"), Mysql.part_prepare("g"), Mysql.part_commit("g")), ("xa start 'g'".into(), vec!["xa end 'g'".into(), "xa prepare 'g'".into()], "xa commit 'g'".into()));
        assert_eq!((Mysql.part_rollback("g", true), Mysql.part_rollback("g", false)), (vec!["xa rollback 'g'".to_string()], vec!["xa end 'g'".to_string(), "xa rollback 'g'".to_string()]));
        assert_eq!(Dialect::ALL.map(|d| d.parts_left().map(|(_, c)| c)), [None, Some("gid"), Some("data")]);
    }
}
