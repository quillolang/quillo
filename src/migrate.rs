//! `db.migrate("migrations")`: brings a database's schema up to date from a
//! folder of SQL files, applied in name order (`001_todos.sql`,
//! `002_tags.sql`, ...). Each file runs once, in a transaction of its own,
//! and is recorded in `_quillo_migrations` with its SHA-256; a recorded file
//! whose text has since changed gets a warning, not a second run. Servers
//! starting together take turns: Postgres through an advisory lock, SQLite
//! through an immediate transaction.

use crate::db::Backend;
use crate::pg;
use crate::sql::Dialect;
use crate::value::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

/// What judges each file a migration runs, by its path as listed, where it really is and its text,
/// as it is read (`run`): db.rs's, which holds a taken file's migration as it holds its statements.
pub type Judge<'a> = &'a (dyn Fn(&Path, &Path, &str) -> Result<(), String> + Sync);

/// The files to apply, in order: name and text, each judged (`judge`) by the text read, which is the
/// text that runs: judged by a first reading of its own, a file could be another by the time it ran
/// (FEEDBACK83.md, Q-1300, found by the coverage tests of 0038a97; branch feedback82-85).
fn files(dir: &Path, judge: Judge<'_>) -> Result<Vec<(String, String)>, String> {
    // A folder that is not there may be one git did not keep, as it keeps no empty folder: said,
    // with what to do (FEEDBACK34.md, Q-423; branch feedback27-35-fixes).
    let entries = std::fs::read_dir(dir).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!(
            "cannot read {}: there is no such folder (git keeps no empty folder: put the first migration in it, or a .gitkeep, which is not read)",
            dir.display()
        ),
        // In words, as a file builtin says it (FEEDBACK108.md, Q-1654; branch feedback108-rest).
        _ if std::fs::metadata(dir).is_ok_and(|m| !m.is_dir()) => format!("cannot read {}: it is a file, not a folder", dir.display()),
        _ => format!("cannot read {}: {}", dir.display(), crate::builtins::io_words(&e)),
    })?;
    let mut out = Vec::new();
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().map_or(false, |x| x == "sql") && path.is_file() {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let text = read_judged(&path, judge)?;
            // A file with no statement yet (an editor's new file, made empty before it is
            // written) waits: applied empty, it was recorded, and the SQL then written in it
            // never ran, under --watch at the first save (FEEDBACK62.md, Q-919, found in review).
            if crate::sql::scan(crate::sql::Dialect::Sqlite, &text).stmts.is_empty() {
                eprintln!("quillo: warning: migration {} has no statement yet: it is applied once it has one", name);
                continue;
            }
            out.push((name, text));
        }
    }
    out.sort();
    Ok(out)
}

/// The text of the migration at `path`, read where it really is, and judged there with it (`judge`):
/// its last part is read as no link (`O_NOFOLLOW`), and the file opened is the one judged, by the
/// path the system says it opened (`opened_path`): a folder of the path swapped for a link between
/// the two had the file read be another than the one judged (FEEDBACK83.md, Q-1300, found by review
/// 6 of aebe60e; branch feedback82-85).
fn read_judged(path: &Path, judge: Judge<'_>) -> Result<String, String> {
    let cannot = |e: std::io::Error| format!("cannot read {}: {}", path.display(), crate::builtins::io_words(&e));
    let real = std::fs::canonicalize(path).map_err(cannot)?;
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = o.open(&real).map_err(cannot)?;
    // The two in one form (`statics::sys_form`): realpath keeps the name it was given, where the
    // system names the file it opened by its own, and on macOS `/System/Volumes/Data/private/x` is
    // `/private/x`, so every migration of a program started by the long name was refused, held or
    // not, where 0.8.10 applied it (FEEDBACK83.md, Q-1300, found by the coverage tests; branch
    // feedback82-85); and a program started as `/.nofollow/.../main.qwe`, which F_GETPATH names
    // without it (found by the review of 3e793e3). A folder swapped for a link still names another
    // place, and is refused.
    if let Some(opened) = opened_path(&f) {
        if crate::statics::sys_form_of(&opened) != crate::statics::sys_form_of(&real) {
            return Err(format!("cannot read {}: the file opened, {}, is not the one judged, {} (a folder of its path changed as it was read)", path.display(), opened.display(), real.display()));
        }
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut f, &mut text).map_err(cannot)?;
    judge(path, &real, &text)?;
    Ok(text)
}

/// Where the system says the file `f` is, as it opened it: macOS's `F_GETPATH`, Linux's
/// `/proc/self/fd`. None where it cannot say (another system).
#[cfg(target_os = "macos")]
fn opened_path(f: &std::fs::File) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::AsRawFd;
    let mut buf = vec![0u8; libc::PATH_MAX as usize + 1];
    // SAFETY: the buffer holds PATH_MAX bytes and its end, as F_GETPATH asks; the descriptor is
    // the open file's.
    if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == -1 {
        return None;
    }
    let len = buf.iter().position(|&b| b == 0)?;
    Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..len])))
}

#[cfg(target_os = "linux")]
fn opened_path(f: &std::fs::File) -> Option<std::path::PathBuf> {
    use std::os::unix::io::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn opened_path(_: &std::fs::File) -> Option<std::path::PathBuf> {
    None
}

/// Says that files were applied after `name`, which comes after them: a branch's `005_five.sql`
/// merged once `006_six.sql` had run. A new database runs the two the other way round, and they
/// differ where both touch one table; nothing said so (FEEDBACK62.md, Q-917; branch open-checks).
/// Files are taken in name order, so what this run applied before it met `name` is what came late;
/// `told` counts those said already.
fn out_of_order(applied: &[String], told: &mut usize, name: &str) {
    if let Some(late) = applied.get(*told..).filter(|l| !l.is_empty()) {
        eprintln!(
            "quillo: warning: migration {} ran after {}, which comes after {} by name: a new database runs them the other way round",
            late.join(", "),
            name,
            if late.len() == 1 { "it" } else { "them" }
        );
        *told = applied.len();
    }
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{:02x}", b)).collect()
}

const TABLE: &str = "create table if not exists _quillo_migrations (name text primary key, sha256 text not null, applied_at text not null)";

/// The folders `db.migrate` has read in this process, for `--watch` to watch: the default
/// database's, a tenant's, a shard's, and one a load that failed read (FEEDBACK62.md, Q-919,
/// found in review). At most 64.
static FOLDERS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn folders() -> Vec<std::path::PathBuf> {
    FOLDERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// The name of a draft for `tables`, after the migrations `dir` has (`existing`, their names):
/// `003_notes.sql.draft` after `002_tags.sql`, its number as wide as the last one's. Where the
/// last has no number, or the next number would not sort after it (`1000_` after `999_`), the
/// last one's name is kept in front: `init_then_notes.sql.draft`. `db.migrate()` reads `.sql`
/// files only, so a draft runs once `.draft` is taken off its name, and then after every
/// migration that was there (FEEDBACK114.md, question 8; branch feedback114-table).
pub fn draft_name(existing: &[String], tables: &[String]) -> String {
    let mut what = match tables {
        [] => "tables".to_string(),
        [a] => a.clone(),
        [a, b] => format!("{}_{}", a, b),
        [a, b, c] => format!("{}_{}_{}", a, b, c),
        [a, rest @ ..] => format!("{}_and_{}_more", a, rest.len()),
    };
    if what.len() > 60 {
        what = "tables".to_string();
    }
    let Some(last) = existing.iter().max() else { return format!("001_{}.sql.draft", what) };
    let digits = last.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        // One more, as text: a number of any length.
        let mut n: Vec<u8> = last.as_bytes()[..digits].to_vec();
        let mut i = digits;
        loop {
            if i == 0 {
                n.insert(0, b'1');
                break;
            }
            i -= 1;
            if n[i] == b'9' {
                n[i] = b'0';
            } else {
                n[i] += 1;
                break;
            }
        }
        let name = format!("{}_{}.sql", String::from_utf8_lossy(&n), what);
        if name.as_str() > last.as_str() {
            return format!("{}.draft", name);
        }
    }
    format!("{}_then_{}.sql.draft", last.strip_suffix(".sql").unwrap_or(last), what)
}

/// Writes a draft for `tables` in `dir`, made if it is not there: a new file, never one written
/// over. A draft already there is the developer's to take or delete first: its number is the
/// one a new draft would have.
pub fn write_draft(dir: &Path, tables: &[String], text: &str) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {}", dir.display(), crate::builtins::io_words(&e)))?;
    let mut existing = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {}", dir.display(), crate::builtins::io_words(&e)))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".sql.draft") {
            return Err(format!("{} is a draft already: take `.draft` off its name to have `db.migrate()` run it, or delete it, then draft again", dir.join(&name).display()));
        }
        if name.ends_with(".sql") {
            existing.push(name);
        }
    }
    let path = dir.join(draft_name(&existing, tables));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
    std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
    Ok(path)
}

// ---- the migration a declaration's gaps need, drafted ----
//
// The user's decision 8 (2026-12-10): a command drafts the `create table` and `alter table ...
// add column` the start asked for, into the folder `db.migrate()` reads, as a file to review
// (FEEDBACK114.md, question 8; branch feedback114-table). The column types are the ones each
// database's driver reads back as the field's type (`db.rs`'s `col_kind` on SQLite).

/// What `drafted` wrote.
pub struct Draft {
    pub sql: String,
    /// How many statements it holds.
    pub statements: usize,
    /// The fields left for the developer to write, as `notes.tags (list<str>)`.
    pub left: Vec<String>,
}

/// The column type of a field declared `ty` on `d`; none for a type no column is drafted for.
#[cold]
#[inline(never)]
fn column_type(d: Dialect, ty: &crate::ast::Ty) -> Option<&'static str> {
    if ty.names.len() != 1 {
        return None;
    }
    Some(match (ty.names[0].as_str(), d) {
        ("int", Dialect::Sqlite) => "integer",
        ("int", _) => "bigint",
        ("str", _) => "text",
        ("bool", _) => "boolean",
        ("dec", Dialect::Postgres) => "numeric",
        // The one SQLite keeps every digit of (`db.rs`'s warning for `decimal(...)` there).
        ("dec", Dialect::Sqlite) => "decimal_text",
        ("dec", Dialect::Mysql) => "decimal(38, 10)",
        ("float", Dialect::Sqlite) => "real",
        ("float", Dialect::Postgres) => "double precision",
        ("float", Dialect::Mysql) => "double",
        _ => return None,
    })
}

/// A record's default as SQL, where it is a literal of the field's type that reads the same
/// on every database.
#[cold]
#[inline(never)]
fn default_sql(d: Dialect, ty: &str, e: Option<&crate::ast::Expr>) -> Option<String> {
    use crate::ast::{Expr, Lit, UnOp};
    // `-1` is written as the literal under a minus.
    let (minus, e) = match e? {
        Expr::Unary(UnOp::Neg, x, _) => ("-", &**x),
        e => ("", e),
    };
    let Expr::Lit(l) = e else { return None };
    match (ty, l) {
        ("int", Lit::Int(n)) => Some(format!("{}{}", minus, n)),
        ("float", Lit::Float(f)) if f.is_finite() => Some(format!("{}{:?}", minus, f)),
        ("dec", Lit::Dec(n)) => Some(format!("{}{}", minus, n)),
        ("bool", Lit::Bool(b)) if minus.is_empty() => Some(b.to_string()),
        // A backslash is not the same character in every database's text. MySQL takes a
        // `text` column's default in brackets only, which MariaDB reads too.
        ("str", Lit::Str(s)) if minus.is_empty() && s.len() <= 200 && !s.chars().any(|c| c == '\\' || c.is_control()) => {
            let text = format!("'{}'", s.replace('\'', "''"));
            Some(if d == Dialect::Mysql { format!("({})", text) } else { text })
        }
        _ => None,
    }
}

/// What a row already there is given in a new column that is never null: the nothing of a
/// type `column_type` knows.
#[cold]
#[inline(never)]
fn zero_sql(d: Dialect, ty: &str) -> &'static str {
    match ty {
        "bool" => "false",
        "str" if d == Dialect::Mysql => "('')",
        "str" => "''",
        _ => "0",
    }
}

/// Text for a `--` comment of the draft, on its one line: a column's name is the database's to
/// give, and one with a line end in it would write the rest of itself as a statement of the
/// file.
#[cold]
#[inline(never)]
fn in_comment(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// The migration for `gaps` on `d`: a `create table` for each table that is not there, an
/// `alter table ... add column` for each field with no column. A field whose type has no
/// column type here (a list, a map, a date, a union) is left as a comment, and listed.
#[cold]
#[inline(never)]
pub fn drafted(d: Dialect, gaps: &[crate::table::Gap], file: &str) -> Draft {
    let file = &in_comment(file);
    let mut sql = String::new();
    let mut statements = 0;
    let mut left = Vec::new();
    // Quoted as a call's statement quotes a name (`quote`), written here apart: one caller more
    // of that had the calls' own code laid out another way, 0.5% dearer for `find`.
    let q = |name: &str| if d == Dialect::Mysql { format!("`{}`", name) } else { format!("\"{}\"", name) };
    for g in gaps {
        if !sql.is_empty() {
            sql.push('\n');
        }
        if g.has.is_empty() {
            sql.push_str(&format!("-- `table {}: {}` ({}:{}): the database has no table {}\n", g.table, g.ty, file, g.line, g.table));
            // Each column, and what is said after it.
            let mut cols: Vec<(String, &str)> = Vec::new();
            let mut notes: Vec<String> = Vec::new();
            for (f, fty, default) in &g.fields {
                let name = fty.names.first().map_or("", String::as_str);
                let mut said = "";
                let col = match (f.as_str(), name, d) {
                    _ if fty.names.len() != 1 => None,
                    ("id", "int", Dialect::Sqlite) if !fty.optional => Some("integer primary key".to_string()),
                    ("id", "int", Dialect::Postgres) if !fty.optional => Some("bigint generated by default as identity primary key".to_string()),
                    ("id", "int", Dialect::Mysql) if !fty.optional => Some("bigint auto_increment primary key".to_string()),
                    ("id", "str", Dialect::Mysql) if !fty.optional => Some("varchar(255) primary key".to_string()),
                    ("id", "str", _) if !fty.optional => Some("text primary key".to_string()),
                    _ => column_type(d, fty).map(|t| {
                        let mut c = t.to_string();
                        if !fty.optional {
                            c.push_str(" not null");
                        }
                        match default_sql(d, name, default.as_ref()) {
                            Some(v) => {
                                c.push_str(" default ");
                                c.push_str(&v);
                            }
                            // An `insert` that leaves the field out is given the column's
                            // default, and this column has none.
                            None if default.is_some() => said = " -- the record's default is not a plain value: write the column's",
                            None => {}
                        }
                        c
                    }),
                };
                match col {
                    Some(c) => cols.push((format!("    {} {}", q(f), c), said)),
                    None => {
                        notes.push(format!("    -- {}: declared {}, a type no column is drafted for: write its column\n", f, fty.text()));
                        left.push(format!("{}.{} ({})", g.table, f, fty.text()));
                    }
                }
            }
            if cols.is_empty() {
                sql.push_str(&format!("-- create table {} (\n{}-- );\n", q(&g.table), notes.concat()));
                continue;
            }
            let last = cols.len() - 1;
            let cols: Vec<String> = cols.into_iter().enumerate().map(|(i, (c, said))| format!("{}{}{}\n", c, if i < last { "," } else { "" }, said)).collect();
            sql.push_str(&format!("create table {} (\n{}{});\n", q(&g.table), cols.concat(), notes.concat()));
            statements += 1;
            continue;
        }
        sql.push_str(&format!("-- `table {}: {}` ({}:{}): the table has {}\n", g.table, g.ty, file, g.line, in_comment(&g.has.join(", "))));
        for (f, fty, default) in &g.fields {
            let name = fty.names.first().map_or("", String::as_str);
            let Some(t) = column_type(d, fty).filter(|_| f != "id") else {
                let why = if f == "id" { "the table's key is not added by a draft".to_string() } else { format!("declared {}, a type no column is drafted for", fty.text()) };
                sql.push_str(&format!("-- {}: {}: write its column\n", f, why));
                left.push(format!("{}.{} ({})", g.table, f, fty.text()));
                continue;
            };
            let mut c = format!("alter table {} add column {} {}", q(&g.table), q(f), t);
            let mut note = "";
            if let Some(v) = default_sql(d, name, default.as_ref()) {
                if !fty.optional {
                    c.push_str(" not null");
                }
                c.push_str(" default ");
                c.push_str(&v);
            } else if !fty.optional {
                // Never null, and rows may be there: they are given the type's nothing.
                c.push_str(" not null");
                c.push_str(" default ");
                c.push_str(zero_sql(d, name));
                note = if default.is_some() { " -- the record's default is not a plain value: the rows already there are given this one" } else { " -- the rows already there are given this default" };
            }
            sql.push_str(&format!("{};{}\n", c, note));
            statements += 1;
        }
    }
    Draft { sql, statements, left }
}

/// `quillo migrate draft`: the program's top level has run (`table::DRAFTING` set, so its gaps did not
/// stop it); what its declared tables lack is written as a draft in the folder its
/// `db.migrate()` reads (`migrations` beside the program where it calls none). What to tell
/// the developer and whether a draft was written, or why none could be.
#[cold]
#[inline(never)]
pub fn draft_to_file(it: &mut crate::interp::Interp, program: &Path) -> Result<(String, bool), String> {
    let file = program.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let (d, gaps) = crate::table::gaps(it).map_err(|why| format!("nothing is drafted for {}: {}", file, why))?;
    if gaps.is_empty() {
        return Ok((format!("{}: the database has every declared table and a column for every field: nothing to draft", file), false));
    }
    let draft = drafted(d, &gaps, &file);
    let base = program.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let called = it.site.migrations.clone();
    let dir = called.clone().unwrap_or_else(|| base.join("migrations"));
    let on = match d {
        Dialect::Sqlite => "SQLite",
        Dialect::Postgres => "PostgreSQL",
        Dialect::Mysql => "MySQL or MariaDB",
    };
    let text = format!(
        "-- Drafted by `quillo migrate draft` from the `table` declarations of {}, for {}.\n\
         -- A draft: `db.migrate()` does not run a file named `.draft`. Read it, change what is\n\
         -- not right (a column's type and default are a guess from the field's type), then\n\
         -- take `.draft` off its name.\n\n{}",
        in_comment(&file), on, draft.sql
    );
    let mut tables: Vec<String> = gaps.iter().map(|g| g.table.clone()).collect();
    tables.dedup();
    let path = write_draft(&dir, &tables, &text)?;
    let mut said = format!("wrote {}: {} statement{} for {}", path.display(), draft.statements, if draft.statements == 1 { "" } else { "s" }, on);
    if !draft.left.is_empty() {
        said.push_str(&format!("\nleft for you to write, as comments in it: {}", draft.left.join(", ")));
    }
    if draft.statements == 0 {
        said.push_str("\nit holds no statement yet: write those columns in it, then take `.draft` off its name");
    } else {
        said.push_str("\nread it, then take `.draft` off its name: `db.migrate()` runs it at the next start");
    }
    if called.is_none() {
        said.push_str(&format!("\n{} does not call `db.migrate()` as it starts: add it after `db.open`, or the file is never run", file));
    }
    Ok((said, true))
}

/// Applies what `dir` has that the database has not; returns the names
/// applied. Stops at the first file that fails, which is rolled back. Each file is judged as it is
/// read (`judge`), all of them before any runs.
pub fn run(db: &Backend, dir: &Path, judge: Judge<'_>) -> Result<Vec<String>, String> {
    run_keyed(db, dir, judge, "", &dir.display().to_string())
}

/// `run`, each file recorded in `_quillo_migrations` under its name with `prefix` before it, and
/// said by its name alone. A taken file's migrations are recorded under its folder (db.rs:
/// `kit/m/002_lock_down.sql`), the main file's and an unheld program's by their names as they
/// always were: recorded by the bare name whatever the folder, a kit's `002_lock_down.sql` run first
/// kept the main file's own `migrations/002_lock_down.sql` from ever running ("changed after it was
/// applied") (FEEDBACK83.md, Q-1300, found by the final review of a6cee54; branch feedback82-85).
///
/// A failure names the file by `shown` (the folder as the program named it) and its name, and the
/// line, with the statement, where the database says (FEEDBACK108.md, Q-1659; branch
/// feedback107-109).
pub fn run_keyed(db: &Backend, dir: &Path, judge: Judge<'_>, prefix: &str, shown: &str) -> Result<Vec<String>, String> {
    let shown = if shown.is_empty() { String::new() } else { format!("{}/", shown.trim_end_matches('/')) };
    {
        let mut f = FOLDERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if f.len() < 64 && !f.iter().any(|d| d == dir) {
            f.push(dir.to_path_buf());
        }
    }
    let todo = files(dir, judge)?;
    match db {
        Backend::Sqlite(m) => {
            let c = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // Quillo's own table, written as its own where a taken file's statements may not write
            // one (db.rs `OwnSql`; FEEDBACK83.md, Q-1300, found by the review of bc460fd; branch
            // feedback82-85).
            {
                let _own = crate::db::OwnSql::enter();
                c.execute_batch(TABLE).map_err(|e| e.to_string())?;
            }
            let (mut applied, mut told) = (Vec::new(), 0);
            for (name, text) in &todo {
                // SQLite takes `pragma foreign_keys` only outside a transaction, and each file
                // runs in one: a file that turns them off to rebuild a table, as SQLite's own
                // steps do, had them on, and dropping the old table ran its children's `on
                // delete` actions, deleting or blanking their rows while `db.migrate` said it
                // worked. Such a file has them off for its run, its foreign keys checked before
                // it commits, and on again after (FEEDBACK62.md, Q-915; branch cache-and-migrate).
                let says = sqlite_says(text);
                let off = says.keys_off && c.query_row("pragma foreign_keys", [], |r| r.get::<_, i64>(0)).map_or(false, |v| v == 1);
                if off {
                    own(&c, "pragma foreign_keys = off").map_err(|e| e.to_string())?;
                }
                let r = sqlite_one(&c, &format!("{}{}", prefix, name), name, text, &says, off).map_err(|e| e.said(&format!("{}{}", shown, name), text, crate::sql::Dialect::Sqlite));
                if off {
                    let _ = own(&c, "pragma foreign_keys = on");
                }
                if r? {
                    applied.push(name.clone());
                } else {
                    out_of_order(&applied, &mut told, name);
                }
            }
            Ok(applied)
        }
        Backend::Postgres(pool) => {
            let mut c = pool.checkout()?;
            // Not under a role or `search_path` a request's statement left there (FEEDBACK75.md,
            // Q-1060, the sixth review; branch feedback86-89).
            if let Err(e) = c.set_back_if_used(pool.uses_session()) {
                pool.discard(c);
                return Err(e);
            }
            let own = crate::db::own_tables::mode(db);
            let r = pg_run(&mut c, prefix, &todo, own.as_deref(), &shown);
            // What a migration set in the session (`set search_path`) is not the next request's
            // (FEEDBACK55.md, Q-708; branch feedback55).
            if c.batch(pg::RESET).is_ok() {
                pool.give_back(c);
            } else {
                pool.discard(c);
            }
            r
        }
        #[cfg(feature = "mysql")]
        Backend::Mysql(pool) => {
            let mut c = pool.checkout()?;
            let own = crate::db::own_tables::mode(db);
            let r = my_run(&mut c, prefix, &todo, own.as_deref(), &shown);
            pool.give_back(c);
            r
        }
    }
}

/// Why a file failed, and where in it: the byte the database points at, else the statement that
/// failed (a range of the file's text), when known.
struct Failed {
    why: String,
    at: Option<usize>,
    stmt: Option<(usize, usize)>,
}

impl From<String> for Failed {
    fn from(why: String) -> Failed {
        Failed { why, at: None, stmt: None }
    }
}

impl Failed {
    /// "migrations/002_b.sql:3: no such table: bb (in `insert into bb (id) values (2)`; the file was
    /// rolled back)", or for a syntax error, its line and column: "migrations/002_b.sql:1:8: near
    /// \"tabel\": syntax error" (FEEDBACK108.md, Q-1659; branch feedback107-109).
    fn said(self, path: &str, text: &str, d: crate::sql::Dialect) -> String {
        // What became of the file: MySQL commits a schema change as it runs.
        let then = match d {
            crate::sql::Dialect::Mysql => "on MySQL, its schema changes before the failure stay: they commit as they run",
            _ => "the file was rolled back",
        };
        let line_col = |b: usize| {
            let b = b.min(text.len());
            let before = &text[..b];
            let line = before.matches('\n').count() + 1;
            let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
            (line, col)
        };
        // The statement the place is in, where the database gave a place only.
        let stmt = self.stmt.or_else(|| {
            let at = self.at?;
            let scan = crate::sql::scan(d, text);
            scan.stmts.iter().find(|st| st.start <= at && at <= st.end).map(|st| (st.start, st.end))
        });
        let syntax = self.why.contains("syntax error") || self.why.contains("incomplete input");
        // PostgreSQL's code stays last, where it is read (`db.error_kind`).
        let (why, code) = match self.why.strip_suffix(']').and_then(|w| w.rsplit_once(" [")) {
            Some((w, c)) if c.len() == 5 => (w.to_string(), format!(" [{}]", c)),
            _ => (self.why.clone(), String::new()),
        };
        match (self.at, stmt) {
            (Some(at), _) if syntax => {
                let (l, c) = line_col(at);
                format!("{}:{}:{}: {}{}", path, l, c, why, code)
            }
            (at, Some((a, b))) => {
                let (l, _) = line_col(at.unwrap_or(a));
                let one: String = text[a..b.min(text.len())].trim_end_matches([';', ' ', '\n', '\r', '\t']).split_whitespace().collect::<Vec<_>>().join(" ");
                let one = match one.char_indices().nth(60) {
                    Some((i, _)) => format!("{}…", &one[..i]),
                    None => one,
                };
                format!("{}:{}: {} (in `{}`; {}){}", path, l, why, one, then, code)
            }
            (Some(at), None) => format!("{}:{}: {} ({}){}", path, line_col(at).0, why, then, code),
            (None, None) if matches!(d, crate::sql::Dialect::Mysql) => format!("{}: {} ({})", path, self.why, then),
            (None, None) => format!("{}: {}", path, self.why),
        }
    }
}

/// Runs a SQLite file's statements one by one, as `execute_batch` does, keeping where each is:
/// where SQLite points in the one it could not make (its offset), or the one that failed as it
/// ran.
fn sqlite_file(c: &rusqlite::Connection, text: &str) -> Result<(), Failed> {
    use rusqlite::fallible_iterator::FallibleIterator;
    let mut batch = rusqlite::Batch::new(c, text);
    let mut pos = 0usize;
    loop {
        let stmt = match batch.next() {
            Ok(Some(s)) => s,
            Ok(None) => return Ok(()),
            Err(e) => {
                // SQLite's offset is in the rest of the text it was given, from where it stopped.
                let at = match &e {
                    rusqlite::Error::SqlInputError { sql, offset, .. } if *offset >= 0 && sql.len() <= text.len() => Some(text.len() - sql.len() + *offset as usize),
                    _ => None,
                };
                let why = match e {
                    rusqlite::Error::SqlInputError { msg, .. } => msg,
                    e => e.to_string(),
                };
                // With no place, the statement SQLite was making: the next one after the last.
                let stmt = match at {
                    Some(_) => None,
                    None => crate::sql::scan(crate::sql::Dialect::Sqlite, text).stmts.iter().find(|st| st.start >= pos).map(|st| (st.start, st.end)),
                };
                return Err(Failed { why, at, stmt });
            }
        };
        // Where this statement is: its text, as SQLite kept it, from where the last one ended.
        let range = stmt.expanded_sql().and_then(|t| {
            let i = text.get(pos..)?.find(t.as_str())? + pos;
            pos = i + t.len();
            let lead = crate::sql::lex(crate::sql::Dialect::Sqlite, &t).0.first().map_or(0, |tok| tok.start);
            Some((i + lead, i + t.len()))
        });
        let mut stmt = stmt;
        let stepped = stmt.raw_query().next().map(|_| ()).map_err(|e| e.to_string());
        if let Err(why) = stepped {
            return Err(Failed { why, at: None, stmt: range });
        }
    }
}

/// One file on SQLite, in a transaction of its own: whether it was applied (false when it
/// was already). `off` is that foreign keys were turned off for it.
/// One of Quillo's own statements around a SQLite migration's file (its transaction, its turn of
/// the foreign keys), run as Quillo's own (`db::OwnSql`): under a quillo.confirmed a taken file's
/// migration begins or ends no transaction and sets no pragma, which SQLite's authorizer judges as
/// it runs, and these are not the file's (FEEDBACK83.md, Q-1300, found by the live review of
/// b3a2998; branch feedback82-85).
fn own(c: &rusqlite::Connection, sql: &str) -> rusqlite::Result<()> {
    let _own = crate::db::OwnSql::enter();
    c.execute_batch(sql)
}

fn sqlite_one(c: &rusqlite::Connection, key: &str, name: &str, text: &str, says: &SqliteSays, off: bool) -> Result<bool, Failed> {
    let hash = digest(text);
    own(c, "begin immediate").map_err(|e| e.to_string())?;
    // Quillo's own table, read as its own: the file's code may not read it (db.rs `authorize`), and
    // a taken file's second `c.migrate()` had found nothing and applied its files again
    // (FEEDBACK83.md, Q-1300, found by tests/cover8285_confirm.rs; branch feedback82-85).
    let had: Option<String> = {
        let _own = crate::db::OwnSql::enter();
        c.query_row("select sha256 from _quillo_migrations where name = ?1", [key], |r| r.get(0)).ok()
    };
    if let Some(had) = had {
        let _ = own(c, "commit");
        if had != hash {
            eprintln!("quillo: warning: migration {} changed after it was applied; it is not run again", name);
        }
        return Ok(false);
    }
    // A migration is where tables are made (FEEDBACK50.md, Q-628; found in review).
    crate::db::warn_lossy_columns(text);
    if !off {
        warn_dropped_parents(c, name, &says.drops);
    }
    // Rows already pointing at nothing (made with foreign keys off, by the `sqlite3` shell say)
    // are not this file's doing: only those it leaves are refused (found in review).
    let before = if off { violations(c) } else { Ok(Vec::new()) };
    let before = match before {
        Ok(b) => b,
        Err(e) => {
            let _ = own(c, "rollback");
            return Err(e.into());
        }
    };
    let done = sqlite_file(c, text)
        .and_then(|_| {
            let _own = crate::db::OwnSql::enter();
            c.execute("insert into _quillo_migrations (name, sha256, applied_at) values (?1, ?2, datetime('now'))", [key, &hash]).map(|_| ()).map_err(|e| e.to_string().into())
        })
        .and_then(|_| if off { foreign_key_check(c, name, &before).map_err(Failed::from) } else { Ok(()) });
    match done {
        // A deferred constraint fails at the commit, which leaves the file open
        // (FEEDBACK16.md, Q-143; branch feedback20-fixes).
        Ok(()) => {
            if let Err(e) = own(c, "commit") {
                let _ = own(c, "rollback");
                return Err(format!("{} (the file was rolled back)", e).into());
            }
            Ok(true)
        }
        Err(e) => {
            let _ = own(c, "rollback");
            Err(e)
        }
    }
}

/// What a SQLite migration's statements say, read by the tokenizer, so that a comment or a
/// string saying it is not taken (FEEDBACK62.md, Q-915; branch cache-and-migrate).
#[derive(Default)]
struct SqliteSays {
    /// A `pragma foreign_keys = off` (or `0`, `false`, `no`, and the `(off)` form).
    keys_off: bool,
    /// The tables it drops, as named (without quotes).
    drops: Vec<String>,
}

fn sqlite_says(text: &str) -> SqliteSays {
    use crate::sql::Kind;
    let (toks, _) = crate::sql::lex(crate::sql::Dialect::Sqlite, text);
    let word = |i: usize| toks.get(i).filter(|t| t.kind == Kind::Word).map(|t| text[t.start..t.end].to_ascii_lowercase());
    let unquoted = |i: usize| {
        toks.get(i).filter(|t| matches!(t.kind, Kind::Word | Kind::Quoted | Kind::Str)).map(|t| {
            let w = &text[t.start..t.end];
            if t.kind == Kind::Word { w.to_string() } else { w[1..w.len().saturating_sub(1).max(1)].to_string() }
        })
    };
    let mut says = SqliteSays::default();
    // Each statement starts after a `;`, or at the text's start.
    let mut starts = vec![0];
    starts.extend(toks.iter().enumerate().filter(|(_, t)| t.kind == Kind::Semi).map(|(i, _)| i + 1));
    for i in starts {
        match word(i).as_deref() {
            Some("pragma") => {
                // `pragma [schema.]foreign_keys = off`, or `pragma foreign_keys(off)`.
                let mut j = i + 1;
                if toks.get(j + 1).is_some_and(|t| t.kind == Kind::Dot) {
                    j += 2;
                }
                if !unquoted(j).is_some_and(|n| n.eq_ignore_ascii_case("foreign_keys")) {
                    continue;
                }
                let v = match toks.get(j + 1).map(|t| (t.kind, &text[t.start..t.end])) {
                    Some((Kind::Op, "=")) | Some((Kind::Open, _)) => toks.get(j + 2),
                    _ => None,
                };
                if let Some(t) = v {
                    let v = text[t.start..t.end].trim_matches(|c| c == '\'' || c == '"').to_ascii_lowercase();
                    if matches!(v.as_str(), "off" | "0" | "false" | "no") {
                        says.keys_off = true;
                    }
                }
            }
            Some("drop") if word(i + 1).as_deref() == Some("table") => {
                let mut j = i + 2;
                if word(j).as_deref() == Some("if") && word(j + 1).as_deref() == Some("exists") {
                    j += 2;
                }
                if toks.get(j + 1).is_some_and(|t| t.kind == Kind::Dot) {
                    j += 2;
                }
                if let Some(t) = unquoted(j) {
                    says.drops.push(t);
                }
            }
            _ => {}
        }
    }
    says
}

/// Dropping a table that others point at with an `on delete` action runs it for each row,
/// foreign keys being on: said before the file runs, with what to write instead (FEEDBACK62.md,
/// Q-915; branch cache-and-migrate).
fn warn_dropped_parents(c: &rusqlite::Connection, name: &str, drops: &[String]) {
    for table in drops {
        let Ok(mut q) = c.prepare(
            "select m.name, f.on_delete from sqlite_schema m, pragma_foreign_key_list(m.name) f \
             where m.type = 'table' and f.\"table\" = ?1 collate nocase and m.name <> ?1 collate nocase \
             and f.on_delete in ('CASCADE', 'SET NULL', 'SET DEFAULT')",
        ) else {
            continue;
        };
        let children: Vec<(String, String)> = q
            .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        if let Some((child, action)) = children.first() {
            let more = if children.len() > 1 { format!(" (and {} more)", children.len() - 1) } else { String::new() };
            let does = if action == "CASCADE" { "deletes their rows" } else { "blanks their references" };
            eprintln!(
                "quillo: warning: migration {} drops table {}, which {} points at with on delete {}{}: with foreign keys on, the drop {}. To rebuild a table, write `pragma foreign_keys = off` in the file: Quillo turns them off for that file and checks them before it commits",
                name, table, child, action.to_ascii_lowercase(), more, does
            );
        }
    }
}

/// The rows whose foreign key finds no row: table, row, parent and which key.
fn violations(c: &rusqlite::Connection) -> Result<Vec<(String, Option<i64>, String, i64)>, String> {
    let mut q = c.prepare("pragma foreign_key_check").map_err(|e| e.to_string())?;
    let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// After a file run with foreign keys off: every row's foreign key still finds its row, but as
/// many as found none before it, or the file fails, naming a row of the first table and parent
/// that has more (FEEDBACK62.md, Q-915; branch cache-and-migrate). Counted by table and parent,
/// not by row, as a rebuilt table numbers its rows again, and one `without rowid` has none
/// (found in review).
fn foreign_key_check(c: &rusqlite::Connection, name: &str, before: &[(String, Option<i64>, String, i64)]) -> Result<(), String> {
    let all = violations(c)?;
    let count = |vs: &[(String, Option<i64>, String, i64)], t: &str, p: &str| vs.iter().filter(|v| v.0 == t && v.2 == p).count();
    let mut grown: Vec<(&str, &str)> = Vec::new();
    for v in &all {
        let key = (v.0.as_str(), v.2.as_str());
        if !grown.contains(&key) && count(&all, key.0, key.1) > count(before, key.0, key.1) {
            grown.push(key);
        }
    }
    let bad: Vec<_> = all.iter().filter(|v| grown.contains(&(v.0.as_str(), v.2.as_str()))).collect();
    if !before.is_empty() {
        let (t, row, p, _) = &before[0];
        let more = if before.len() > 1 { format!(" (and {} more)", before.len() - 1) } else { String::new() };
        eprintln!(
            "quillo: warning: before migration {} ran, {}{} already pointed at no row of {}{}: left as they are, as the file did not make them",
            name,
            t,
            row.map_or(String::new(), |id| format!(" row {}", id)),
            p,
            more
        );
    }
    // One that was not there before, when rows tell them apart; how many more there are now.
    let new_rows: usize = grown.iter().map(|(t, p)| count(&all, t, p) - count(before, t, p)).sum();
    match bad.iter().find(|v| !before.contains(v)).or(bad.first()) {
        None => Ok(()),
        Some((table, rowid, parent, _)) => {
            let row = rowid.map_or(String::new(), |id| format!(" row {}", id));
            let more = if new_rows > 1 { format!(" (and {} more)", new_rows - 1) } else { String::new() };
            Err(format!(
                "it turns foreign keys off, and leaves {}{} pointing at no row of {}{}: FOREIGN KEY constraint failed, so it was rolled back",
                table, row, parent, more
            ))
        }
    }
}

/// PostgreSQL's failure of a file sent whole, where it says the place (", at character N" in
/// `pg::describe`, in characters from 1 of the file's text): the place as a byte, out of the
/// words (FEEDBACK108.md, Q-1659; branch feedback107-109).
fn pg_failed(e: String, text: &str) -> Failed {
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
    Failed { why: format!("{}{}", head, &tail[digits.len()..]), at: Some(at), stmt: None }
}

/// MySQL: one server at a time through a named lock. A statement that
/// changes the schema commits at once there (MySQL's rule), so a migration
/// that fails part way may leave what came before it done.
#[cfg(feature = "mysql")]
fn my_run(c: &mut crate::my::Conn, prefix: &str, todo: &[(String, String)], own: Option<&crate::db::own_tables::Own>, shown: &str) -> Result<Vec<String>, String> {
    // As `pg_run`'s (`own_tables`; branch feedback86-89).
    let record = |c: &mut crate::my::Conn, sql: &str, params: &[Value], rows: bool| -> Result<Vec<Value>, String> {
        match own {
            Some(o) => {
                let (call, p) = crate::db::own_tables::call(o, sql, params, rows);
                let got = c.query(&call, &p, None)?;
                Ok(match crate::db::own_tables::result(o, got, rows) {
                    Value::List(l) => l.to_vec(),
                    _ => Vec::new(),
                })
            }
            None if rows => c.query(sql, params, Some(1)),
            None if params.is_empty() => c.batch(sql).map(|_| Vec::new()),
            None => c.exec(sql, params).map(|_| Vec::new()),
        }
    };
    c.query("select get_lock('quillo_migrations', 600) as got", &[], Some(1))?;
    let r = (|| {
        record(c, "create table if not exists _quillo_migrations (name varchar(255) primary key, sha256 char(64) not null, applied_at varchar(32) not null)", &[], false)?;
        let (mut applied, mut told) = (Vec::new(), 0);
        for (name, text) in todo {
            let (hash, key) = (digest(text), format!("{}{}", prefix, name));
            let had = record(c, "select sha256 from _quillo_migrations where name = ?", &[Value::str(&key)], true)?;
            if let Some(Value::Map(row)) = had.first() {
                if !matches!(row.get("sha256"), Some(Value::Str(s) | Value::Css(s)) if **s == *hash) {
                    eprintln!("quillo: warning: migration {} changed after it was applied; it is not run again", name);
                }
                out_of_order(&applied, &mut told, name);
                continue;
            }
            c.batch("start transaction")?;
            // The statement that failed, where its place among the results says it (FEEDBACK108.md,
            // Q-1659; branch feedback108-rest).
            let mut stmt = None;
            let done = c.batch_counted(text).map_err(|(e, at)| {
                stmt = at.and_then(|n| crate::sql::scan(crate::sql::Dialect::Mysql, text).stmts.get(n).map(|st| (st.start, st.end)));
                e
            });
            let done = done.and_then(|_| {
                record(c, "insert into _quillo_migrations (name, sha256, applied_at) values (?, ?, cast(now() as char))", &[Value::str(&key), Value::str(&hash)], false)
            });
            match done {
                Ok(_) => {
                    if let Err(e) = c.batch("commit") {
                        let _ = c.batch("rollback");
                        return Err(format!("{}{}: {}", shown, name, e));
                    }
                    applied.push(name.clone());
                }
                Err(e) => {
                    let _ = c.batch("rollback");
                    return Err(Failed { why: e, at: None, stmt }.said(&format!("{}{}", shown, name), text, crate::sql::Dialect::Mysql));
                }
            }
        }
        Ok(applied)
    })();
    let _ = c.query("select release_lock('quillo_migrations') as released", &[], Some(1));
    r
}

fn pg_run(c: &mut pg::Conn, prefix: &str, todo: &[(String, String)], own: Option<&crate::db::own_tables::Own>, shown: &str) -> Result<Vec<String>, String> {
    // Quillo's record, as its role where one holds its tables, in the migration's own transaction
    // (`own_tables`; the user's decision of 2026-11-26, branch feedback86-89).
    let record = |c: &mut pg::Conn, sql: &str, params: &[Value], rows: bool| -> Result<Vec<Value>, String> {
        match own {
            Some(o) => {
                let (call, p) = crate::db::own_tables::call(o, sql, params, rows);
                let got = c.query(&call, &p, None)?;
                Ok(match crate::db::own_tables::result(o, got, rows) {
                    Value::List(l) => l.to_vec(),
                    _ => Vec::new(),
                })
            }
            None if rows => c.query(sql, params, Some(1)),
            None if params.is_empty() => c.batch(sql).map(|_| Vec::new()),
            None => c.exec(sql, params).map(|_| Vec::new()),
        }
    };
    // One server at a time, across every server sharing the database.
    c.batch("select pg_advisory_lock(7171717171)")?;
    let r = (|| {
        record(c, TABLE, &[], false)?;
        let (mut applied, mut told) = (Vec::new(), 0);
        for (name, text) in todo {
            let (hash, key) = (digest(text), format!("{}{}", prefix, name));
            let had = record(c, "select sha256 from _quillo_migrations where name = $1", &[Value::str(&key)], true)?;
            if let Some(Value::Map(row)) = had.first() {
                if !matches!(row.get("sha256"), Some(Value::Str(s) | Value::Css(s)) if **s == *hash) {
                    eprintln!("quillo: warning: migration {} changed after it was applied; it is not run again", name);
                }
                out_of_order(&applied, &mut told, name);
                continue;
            }
            c.batch("begin")?;
            let done = c.batch(text).and_then(|_| {
                record(c, "insert into _quillo_migrations (name, sha256, applied_at) values ($1, $2, now()::text)", &[Value::str(&key), Value::str(&hash)], false)
            });
            match done {
                Ok(_) => {
                    if let Err(e) = c.batch("commit") {
                        let _ = c.batch("rollback");
                        return Err(format!("{}{}: {} (the file was rolled back)", shown, name, e));
                    }
                    applied.push(name.clone());
                }
                Err(e) => {
                    let _ = c.batch("rollback");
                    return Err(pg_failed(e, text).said(&format!("{}{}", shown, name), text, crate::sql::Dialect::Postgres));
                }
            }
        }
        Ok(applied)
    })();
    let _ = c.batch("select pg_advisory_unlock(7171717171)");
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::Dialect::{Mysql, Postgres, Sqlite};

    /// A failure is said with what the database gave of its place: a byte in a statement, one in
    /// none (a comment after the last), a statement alone, or nothing (FEEDBACK108.md, Q-1659;
    /// branch feedback107-109).
    #[test]
    fn a_failure_is_said_with_what_is_known_of_its_place() {
        const TEXT: &str = "create table a (id int);\ninsert into b values (1);\n-- the end, é\n";
        let said = |at, stmt, d| Failed { why: "no such table: b".into(), at, stmt }.said("002.sql", TEXT, d);
        assert_eq!(said(Some(37), None, Sqlite), "002.sql:2: no such table: b (in `insert into b values (1)`; the file was rolled back)");
        assert_eq!(said(Some(55), None, Postgres), "002.sql:3: no such table: b (the file was rolled back)");
        // Past the end of the file: its last line.
        assert_eq!(said(Some(9999), None, Sqlite), "002.sql:4: no such table: b (the file was rolled back)");
        assert_eq!(said(None, Some((0, 24)), Sqlite), "002.sql:1: no such table: b (in `create table a (id int)`; the file was rolled back)");
        assert_eq!(said(None, None, Sqlite), "002.sql: no such table: b");
        assert!(said(None, None, Mysql).contains("they commit as they run"));
    }
}
