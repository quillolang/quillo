//! `table notes: Note`: a table of the program's database whose rows are the record `Note`,
//! and its calls (FEEDBACK114.md, the `table` layer, Q-1812, Q-1813; branch feedback114-table):
//!
//! - `notes.find(id)`: the row with that `id`, or null;
//! - `notes.where(filter, { order, limit, offset })`: the rows the filter takes, each a `Note`;
//! - `notes.count(filter)`: how many;
//! - `notes.insert(row)`: the new row, as the database holds it;
//! - `notes.update(id, fields)`: the row after the change, or null where there is none;
//! - `notes.delete(id)`: whether a row went.
//!
//! A filter is a map from column to value: `{ done: false }` is `done = ?`, a list is `in (?)`
//! (its items, as `db.query` gives a list there: Q-1814), null is `is null`, and several are
//! joined by `and`. Anything else stays SQL: `db.query` is not replaced.
//!
//! What holds it: a column's name reaches the SQL text only when it is a field of the record, a
//! name of ASCII letters, digits and `_`, and it is quoted there. Every value is given to the
//! database apart from the text, as `db.query`'s are. The statement goes through `db.query`,
//! `db.one` and `db.exec` themselves, so a policy, a tenant, a transaction, Quillo's own tables
//! and live data treat it as the SQL it is.
//!
//! The SQL is made once for each shape of call (the table, the call, the filter's columns and
//! the kind of each value, the database) and kept, so a call costs a look-up and then what
//! `db.query` costs. Building it in Quillo on every call cost 2.4 times a written-out statement
//! (measured in the report, `p8`).

use crate::ast::TypeDef;
use crate::interp::{fail, Ctrl, Interp};
use crate::sql::Dialect;
use crate::value::{BuiltinDef, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

type R = Result<Value, Ctrl>;

const NAME: &str = "$table";
const TYPE: &str = "$type";
/// The line of the declaration, for what the start says of it (`at_start`).
const LINE: &str = "$line";
/// The relations of the declaration's block, each `{ table, by }` under its name: `author:
/// authors` in `books`' block is `author` to `{ table: "authors", by: "author_id" }`
/// (FEEDBACK114.md, question 7, form B; branch feedback114-table).
const WITH: &str = "$with";

/// The rules of the declaration's block: `read:` holds the rows a component's `find`, `where`
/// and `count` are given, `write:` the rows its `insert`, `update` and `delete` may make or
/// change. Each is the text `all` or a function of no argument that gives the columns a row
/// must have, `{ owner: session().user }`, made at each call on the server (FEEDBACK114.md,
/// decision 3; branch feedback114-table).
const READ: &str = "$read";
const WRITE: &str = "$write";

/// The most ids one statement of `with` is given: under every database's limit on a
/// statement's values (32,766 on SQLite), so more rows than that are asked for in parts.
const IDS: usize = 10_000;

/// What a table is called with.
pub const CALLS: &[&str] = &["find", "where", "count", "insert", "update", "delete"];

/// The values `table` declarations made, kept so their maps are never freed and their addresses
/// never reused. A table is one of these maps itself, never a copy or any map with its keys: a
/// visitor's JSON `{"$table": "users", "$type": "Note"}` is a map and no table (as a `site`'s:
/// FEEDBACK51.md, Q-640).
static DECLARED: Mutex<Vec<Arc<Map>>> = Mutex::new(Vec::new());

/// The most statements kept: a program writes tens of shapes, not thousands.
const KEPT: usize = 2048;

/// How many statements are kept, for the tests.
pub fn kept() -> usize {
    MADE.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map_or(0, |m| m.len())
}

/// The statements made so far, by shape (see `key`).
static MADE: RwLock<Option<HashMap<String, Value>>> = RwLock::new(None);

/// The mark a table's map carries where a record's carries its type's number (`Map::made_as`):
/// no type has it, and a change to the map clears it. With it, asking whether a method call's
/// value is a table costs one compare for any other map, where a search for the `$table` key
/// cost every `m.len()` 1.5% (measured, old against new).
const MARK: u64 = 1 << 62;

fn declared(v: &Value) -> Option<Arc<Map>> {
    let Value::Map(m) = v else { return None };
    let ours = m.made_as() == MARK && DECLARED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|d| Arc::ptr_eq(d, m));
    ours.then(|| m.clone())
}

/// Whether a value is one a `table` declaration made: asked of a method call's value that is a
/// map without that method, after it was found to be no `site`.
#[inline(always)]
pub fn is_table(v: &Value) -> bool {
    matches!(v, Value::Map(m) if m.made_as() == MARK) && declared(v).is_some()
}

/// A name the SQL text may hold, quoted: ASCII letters, digits and `_`, not starting with a
/// digit, at most 63 bytes (PostgreSQL's limit, the smallest).
fn plain(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && !b[0].is_ascii_digit()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// `__table(name, type)`: the value `table name: Type` declares.
pub fn declare(_it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    // Only as the program loads, where the parser's `table notes: Note` runs: called in a request,
    // with a name the visitor sent, it would be a door that takes the table (Q-1811).
    if !crate::value::loading() {
        return fail(line, "a table is declared at the top of a file, `table notes: Note`, and not made as the program runs");
    }
    let (Some(Value::Str(name)), Some(Value::Str(ty)), None | Some(Value::Map(_)), true) = (args.first(), args.get(1), args.get(2), args.len() <= 3) else {
        return fail(
            line,
            "`table` takes a name and the record its rows are: table notes: Note",
        );
    };
    let block = match args.get(2) {
        Some(Value::Map(b)) => Some(b),
        _ => None,
    };
    // A relation's table and column are written into SQL text, quoted: plain names only.
    for (rel, to) in block.iter().flat_map(|b| b.iter()) {
        if rel.as_str() == READ || rel.as_str() == WRITE {
            if !matches!(to, Value::Func(_)) && !matches!(to, Value::Str(s) if &**s == "all") {
                return fail(line, format!("`table {}: {}`: a rule is `all` or the columns a row must have: `read: {{ owner: session().user }}`", &**name, &**ty));
            }
            continue;
        }
        let part = |k: &str| match to {
            Value::Map(m) => match m.get(k) {
                Some(Value::Str(s)) if plain(s) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        };
        if part("table").is_none() || part("by").is_none() || matches!(to, Value::Map(m) if m.len() != 2) {
            return fail(line, format!("`table {}: {}`: the relation `{}` names a table and a column of ASCII letters, digits and `_`: `{}: authors by writer_id`", &**name, &**ty, rel.as_str(), rel.as_str()));
        }
    }
    if !plain(name) {
        return fail(
            line,
            format!(
                "`table` takes a name of ASCII letters, digits and `_`, at most 63: got {:?}",
                &**name
            ),
        );
    }
    let mut m = Map::new();
    m.insert(NAME.into(), Value::Str(name.clone()));
    m.insert(TYPE.into(), Value::Str(ty.clone()));
    m.insert(LINE.into(), Value::Int(i64::from(line)));
    let mut ruled = false;
    if let Some(b) = block {
        let mut with = Map::new();
        for (k, v) in b.iter() {
            if k.as_str() == READ || k.as_str() == WRITE {
                ruled |= matches!(v, Value::Func(_));
                m.insert(k.as_str().into(), v.clone());
            } else {
                with.insert(k.as_str().into(), v.clone());
            }
        }
        if with.len() > 0 {
            m.insert(WITH.into(), Value::map(with));
        }
    }
    // The same declaration run again (a reload, a script) is the one made before.
    let mut all = DECLARED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let same = |d: &Map, k: &str| matches!((d.get(k), m.get(k)), (Some(Value::Str(a)), Some(Value::Str(b))) if a == b);
    // (Declared on another line, after an edit and a reload, it is another: the start says the
    // line it is on now.)
    // (And with another block, it is another.)
    let block_of = |d: &Map| (d.get(WITH).map(|w| w.display()), d.get(READ).map(|w| w.display()), d.get(WRITE).map(|w| w.display()));
    let at = all.iter().position(|d| same(d, NAME) && same(d, TYPE) && block_of(d) == block_of(&m) && matches!((d.get(LINE), m.get(LINE)), (Some(Value::Int(a)), Some(Value::Int(b))) if a == b));
    // A rule written as a function is this load's own: the declaration made before holds the
    // last load's function, and is not given again. (It stays a table for the program that
    // made it, which may still run: one mounted beside this one.)
    let at = at.filter(|_| !ruled);
    let m = match at.map(|i| &all[i]) {
        Some(d) => d.clone(),
        None => {
            let m = Arc::new(m.made(MARK));
            all.push(m.clone());
            m
        }
    };
    Ok(Value::Map(m))
}

/// The builtin a table's call `name` is: one that reads or one that writes, so a cached view
/// and a read-only place tell them apart by name. None for a call a table has not.
pub fn method(name: &str) -> Option<&'static BuiltinDef> {
    static READ: BuiltinDef = ("db.table_read", read);
    static WRITE: BuiltinDef = ("db.table_write", write);
    // `$where` is a door's `where` (see `Rule`).
    match name.strip_prefix('$').unwrap_or(name) {
        "find" | "where" | "count" => Some(&READ),
        "insert" | "update" | "delete" => Some(&WRITE),
        _ => None,
    }
}

/// `notes.count`, of the builtin `name` and the arguments a table's call gives it: None for another
/// builtin (FEEDBACK135.md, Q-2216; branch feedback135).
pub fn call_said(name: &str, args: &[Value]) -> Option<String> {
    let ("db.table_read" | "db.table_write", [table, Value::Str(call), ..]) = (name, args) else { return None };
    let table = declared(table)?.get(NAME)?.display();
    Some(format!("{}.{}", table, call.strip_prefix('$').unwrap_or(call)))
}

/// What to say of `notes.first()`: the same at the run and in `quillo check`.
pub fn no_call_said(table: &str, name: &str) -> String {
    let near = CALLS
        .iter()
        .find(|c| !name.is_empty() && (c.starts_with(name) || name.starts_with(**c)));
    let hint = near.map_or(String::new(), |c| format!(" (did you mean `{}`?)", c));
    format!("a table has no call `{}`{}: `{}` has find, where, count, insert, update and delete; anything else is SQL, `db.query(...)`", name, hint, table)
}

pub fn no_call(v: &Value, name: &str) -> String {
    no_call_said(
        &declared(v)
            .and_then(|m| m.get(NAME).map(|n| n.display()))
            .unwrap_or_default(),
        name,
    )
}

/// What to say of a column the record has not, in a filter, a row, the fields or the order.
pub fn no_column_said(
    table: &str,
    call: &str,
    what: &str,
    col: &str,
    ty: &str,
    names: &[&str],
) -> String {
    format!(
        "`{}.{}`: {} `{}` is not a field of {}, which has {}",
        table,
        call,
        what,
        col,
        ty,
        names.join(", ")
    )
}

/// What to say of a call by id on a record with no `id`.
pub fn no_id_said(table: &str, call: &str, ty: &str) -> String {
    format!("`{}.{}` finds a row by its `id`, and {} has no field `id`: `{}.where({{ ... }})` takes any column", table, call, ty, table)
}

/// What to say of a table whose type is no record.
pub fn no_record_said(table: &str, ty: &str) -> String {
    format!(
        "`table {}: {}` needs `{}` to be a record: type {} = {{ id: int, ... }}",
        table, ty, ty, ty
    )
}

/// The most arguments a call takes.
pub fn most_args(call: &str) -> usize {
    match call {
        "where" | "update" => 2,
        _ => 1,
    }
}

pub fn too_many_said(table: &str, call: &str, got: usize) -> String {
    let most = most_args(call);
    format!(
        "`{}.{}` takes at most {} argument{}: got {}",
        table,
        call,
        most,
        if most == 1 { "" } else { "s" },
        got
    )
}

/// A call's table, its record and the call's name, taken off the front of the arguments.
struct Call {
    /// The value the declaration made: its relations are read off it.
    decl: Arc<Map>,
    table: crate::thin::ThinStr,
    td: Arc<TypeDef>,
    name: crate::thin::ThinStr,
    rest: Vec<Value>,
    /// Whether it is a door's call (`$where`), and what the table's rule lets it have: every
    /// row for a call written on the server.
    door: bool,
    rule: Rule,
}

/// A door's call (`$where`, which the parser writes for a component's `where`), held to the
/// table's rule.
#[derive(Clone)]
enum Rule {
    /// No rule holds the call: one written on the server, or a rule that is `all`.
    Open,
    /// The rule had a null in it (`session().user` of a visitor not signed in): no row, as a
    /// null in middleware is no match (FEEDBACK51.md). Never `is null`, which would give such
    /// a visitor the rows nobody owns.
    Deny,
    /// The columns a row must have, and-ed into every statement of the call.
    Only(Arc<Map>),
}

/// The table and the call of a door's name, `__notes_where_0123456789abcdef` (the parser's
/// `table_door`): None for any other name.
pub fn door_of(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("__")?;
    let (rest, hash) = rest.rsplit_once('_')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (table, call) = rest.rsplit_once('_')?;
    (CALLS.contains(&call) && !table.is_empty()).then_some((table, call))
}

/// A message with each door's name in it written as the call the door was made for,
/// `notes.where`: what the developer wrote, and can find.
pub fn doors_as_written(msg: String) -> String {
    if !msg.contains("__") {
        return msg;
    }
    let mut out = String::with_capacity(msg.len());
    let mut rest = msg.as_str();
    while let Some(at) = rest.find("__") {
        let end = rest[at..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(rest.len(), |n| at + n);
        // A name starts where no letter comes before it.
        let starts = !rest[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
        out.push_str(&rest[..at]);
        match door_of(&rest[at..end]).filter(|_| starts) {
            Some((table, call)) => {
                out.push_str(table);
                out.push('.');
                out.push_str(call);
            }
            None => out.push_str(&rest[at..end]),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// What to say of a component's `update` of a column the `write:` rule names.
pub fn rule_column_said(table: &str, col: &str) -> String {
    format!("`{}.update`: `{}` is a column of the `write:` rule, which a change from a component leaves as it is", table, col)
}

/// What to say of a door on a table with no rule for it (`quillo check` says the same before).
pub fn no_rule_said(table: &str, call: &str) -> String {
    let rule = if matches!(call, "insert" | "update" | "delete") { "write" } else { "read" };
    format!("`{}.{}` in a component needs `table {}` to say who may {} its rows: `{}: all` for anyone, or the columns a row must have, `{}: {{ owner: session().user }}`", table, call, table, rule, rule, rule)
}

/// The rule that holds a door's call of `table`, made now: the rule's function is called, on
/// the server, at each call.
#[cold]
#[inline(never)]
fn rule_of(it: &mut Interp, decl: &Map, table: &str, td: &TypeDef, call: &str, line: u32) -> Result<Rule, Ctrl> {
    let which = if matches!(call, "insert" | "update" | "delete") { WRITE } else { READ };
    let f = match decl.get(which) {
        Some(Value::Str(_)) => return Ok(Rule::Open),
        Some(f @ Value::Func(_)) => f.clone(),
        _ => return fail(line, no_rule_said(table, call)),
    };
    let Value::Map(m) = it.call(&f, Vec::new(), line)? else {
        return fail(line, format!("`table {}`'s `{}:` rule is the columns a row must have, a map", table, &which[1..]));
    };
    let mut deny = false;
    for (col, v) in m.iter() {
        if !fields(td).iter().any(|(f, _)| f == col.as_str()) {
            let names: Vec<&str> = fields(td).iter().map(|(f, _)| f.as_str()).collect();
            return fail(line, no_column_said(table, call, &format!("the `{}:` rule's", &which[1..]), col.as_str(), &td.name, &names));
        }
        match v {
            Value::Nil => deny = true,
            Value::Map(_) | Value::Func(_) | Value::Builtin(..) | Value::Err(..) => return fail(line, format!("`table {}`'s `{}:` rule: `{}` is {}, which is no column's value", table, &which[1..], col.as_str(), v.type_name())),
            _ => {}
        }
    }
    Ok(if deny { Rule::Deny } else { Rule::Only(m) })
}

/// A table's own name and its record's, off the value a declaration made.
fn named(v: Option<Value>) -> Option<(Arc<Map>, crate::thin::ThinStr, crate::thin::ThinStr)> {
    let t = declared(v.as_ref()?)?;
    let (Value::Str(table), Value::Str(ty)) = (t.get(NAME)?, t.get(TYPE)?) else { return None };
    let (table, ty) = (table.clone(), ty.clone());
    Some((t, table, ty))
}

fn head(it: &mut Interp, args: Vec<Value>, line: u32) -> Result<Call, Ctrl> {
    let mut args = args.into_iter();
    let (Some((decl, table, ty)), Some(Value::Str(name))) = (named(args.next()), args.next()) else {
        return fail(line, "a table's call is made on a value a `table` declaration made");
    };
    let Some(td) = it.types.get(&*ty).filter(|td| td.is_record()).cloned() else {
        return fail(line, no_record_said(&table, &ty));
    };
    // `$where`: a door's call.
    let (name, door, rule) = match name.strip_prefix('$') {
        Some(plain) => (crate::thin::ThinStr::from(plain), true, rule_of(it, &decl, &table, &td, plain, line)?),
        None => (name, false, Rule::Open),
    };
    Ok(Call { decl, table, td, name, rest: args.collect(), door, rule })
}

fn fields(td: &TypeDef) -> &[(String, crate::ast::Ty)] {
    td.ty.fields.as_deref().unwrap_or(&[])
}

fn dialect(it: &mut Interp) -> Dialect {
    // No database open: the statement is `db.query`'s to refuse, in its words.
    crate::db::backend_on(it, None).map_or(Dialect::Sqlite, |b| b.dialect())
}

fn quote(d: Dialect, name: &str, out: &mut String) {
    let q = if d == Dialect::Mysql { '`' } else { '"' };
    out.push(q);
    out.push_str(name);
    out.push(q);
}

fn columns(d: Dialect, td: &TypeDef, out: &mut String) {
    for (i, (f, _)) in fields(td).iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        quote(d, f, out);
    }
}

thread_local! {
    /// The text a shape's key is written in, kept between calls: a call whose statement is made
    /// already asks for no memory.
    static KEY: std::cell::Cell<String> = const { std::cell::Cell::new(String::new()) };
}

/// The statement of the shape `shape` writes after the key's start: the one kept, or `make`'s,
/// kept. The values the statement takes are `shape`'s to gather as it goes.
fn made(c: &Call, d: Dialect, shape: impl FnOnce(&mut String) -> Result<(), Ctrl>, make: impl FnOnce() -> Result<String, String>, line: u32) -> Result<Value, Ctrl> {
    let mut k = KEY.take();
    k.clear();
    // The record (a reload makes a new one), the database, the table and the call.
    for b in c.td.id.to_le_bytes() {
        k.push(b as char);
    }
    k.push(match d {
        Dialect::Sqlite => 's',
        Dialect::Postgres => 'p',
        Dialect::Mysql => 'm',
    });
    k.push_str(&c.table);
    k.push('\0');
    k.push_str(&c.name);
    shape(&mut k)?;
    let kept = MADE.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(|m| m.get(k.as_str()).cloned());
    if let Some(sql) = kept {
        KEY.set(k);
        return Ok(sql);
    }
    // A column's name is quoted in the text, and a quote in it would end the name.
    if let Some((bad, _)) = fields(&c.td).iter().find(|(f, _)| !plain(f)) {
        return fail(line, format!("`table {}: {}`: the field `{}` cannot be a column's name, which is ASCII letters, digits and `_`", c.table, c.td.name, bad));
    }
    let sql = match make() {
        Ok(s) => Value::str(s),
        Err(e) => return fail(line, e),
    };
    let mut kept = MADE.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    let kept = kept.get_or_insert_with(HashMap::new);
    // A filter whose columns a visitor chooses has as many shapes as the record's columns have
    // orders: past `KEPT` a shape is made at each call and not kept.
    if kept.len() < KEPT {
        kept.insert(k, sql.clone());
    }
    Ok(sql)
}

fn no_column(c: &Call, what: &str, col: &str) -> String {
    let names: Vec<&str> = fields(&c.td).iter().map(|(f, _)| f.as_str()).collect();
    no_column_said(&c.table, &c.name, what, col, &c.td.name, &names)
}

fn has(c: &Call, col: &str) -> bool {
    fields(&c.td).iter().any(|(f, _)| f == col)
}

/// A column's name written into a shape's key after `mark`. The key's parts are divided by
/// NUL, so a name with one in it could be read as another shape's parts (`"owner\0v\0done"` as
/// `owner` and `done`): it is no field, and is refused here, before the look-up.
fn key_part(c: &Call, k: &mut String, mark: char, col: &str, what: &str, line: u32) -> Result<(), Ctrl> {
    if col.contains('\0') {
        return fail(line, no_column(c, what, &col.replace('\0', "\\0")));
    }
    k.push(mark);
    k.push_str(col);
    Ok(())
}

/// A filter's part of the key and its values: each column, and whether its value is null (`n`),
/// a list (`l`) or one value (`v`).
fn filter_key(
    c: &Call,
    f: Option<&Value>,
    k: &mut String,
    vals: &mut Vec<Value>,
    line: u32,
) -> Result<(), Ctrl> {
    let m = match f {
        None | Some(Value::Nil) => {
            rule_key(c, k, vals);
            return Ok(());
        }
        Some(Value::Map(m)) if !is_table(f.unwrap_or(&Value::Nil)) => m,
        Some(other) => return fail(
            line,
            format!(
                "`{}.{}` takes a filter, a map from column to value as `{{ done: false }}`: got {}",
                c.table,
                c.name,
                other.type_name()
            ),
        ),
    };
    for (col, v) in m.iter() {
        key_part(c, k, '\0', col.as_str(), "the filter's", line)?;
        match v {
            Value::Nil => k.push_str("\0n"),
            Value::List(_) => {
                k.push_str("\0l");
                vals.push(v.clone());
            }
            Value::Err(..) => {
                return fail(
                    line,
                    format!(
                        "`{}.{}`: the filter's `{}` is an error value: {}",
                        c.table,
                        c.name,
                        col.as_str(),
                        v.display()
                    ),
                )
            }
            Value::Map(_) | Value::Func(_) | Value::Builtin(..) => {
                return fail(
                    line,
                    format!(
                        "`{}.{}`: the filter's `{}` is {}, which is no column's value",
                        c.table,
                        c.name,
                        col.as_str(),
                        v.type_name()
                    ),
                );
            }
            _ => {
                k.push_str("\0v");
                vals.push(v.clone());
            }
        }
    }
    rule_key(c, k, vals);
    Ok(())
}

/// A door's rule in the key and its values, after the filter's: each column the rule names, and
/// whether its value is a list (`l`) or one value (`v`).
#[inline(always)]
fn rule_key(c: &Call, k: &mut String, vals: &mut Vec<Value>) {
    if let Rule::Only(m) = &c.rule {
        rule_key_of(m, k, vals);
    }
}

#[cold]
#[inline(never)]
fn rule_key_of(m: &Map, k: &mut String, vals: &mut Vec<Value>) {
    k.push_str("\0R");
    for (col, v) in m.iter() {
        k.push('\0');
        k.push_str(col.as_str());
        k.push_str(if matches!(v, Value::List(_)) { "\0l" } else { "\0v" });
        vals.push(v.clone());
    }
}

/// A door's rule in the statement: ` and "owner" = ?` for each column it names (` where ` for
/// the first where nothing came before).
#[inline(always)]
fn rule_sql(c: &Call, d: Dialect, first: bool, out: &mut String) {
    if let Rule::Only(m) = &c.rule {
        rule_sql_of(m, d, first, out);
    }
}

#[cold]
#[inline(never)]
fn rule_sql_of(m: &Map, d: Dialect, mut first: bool, out: &mut String) {
    for (col, v) in m.iter() {
        out.push_str(if first { " where " } else { " and " });
        first = false;
        quote(d, col.as_str(), out);
        out.push_str(if matches!(v, Value::List(_)) { " in (?)" } else { " = ?" });
    }
}

/// ` where "a" = ? and "b" in (?) and "c" is null`, or nothing.
fn filter_sql(c: &Call, d: Dialect, f: Option<&Value>, out: &mut String) -> Result<(), String> {
    let Some(Value::Map(m)) = f else {
        rule_sql(c, d, true, out);
        return Ok(());
    };
    for (i, (col, v)) in m.iter().enumerate() {
        if !has(c, col.as_str()) {
            return Err(no_column(c, "the filter's", col.as_str()));
        }
        out.push_str(if i == 0 { " where " } else { " and " });
        quote(d, col.as_str(), out);
        out.push_str(match v {
            Value::Nil => " is null",
            Value::List(_) => " in (?)",
            _ => " = ?",
        });
    }
    rule_sql(c, d, m.len() == 0, out);
    Ok(())
}

/// The `id` column a call by id needs.
fn needs_id(c: &Call, line: u32) -> Result<(), Ctrl> {
    if has(c, "id") {
        return Ok(());
    }
    fail(line, no_id_said(&c.table, &c.name, &c.td.name))
}

fn one_id(c: &Call, line: u32) -> Result<Value, Ctrl> {
    match c.rest.first() {
        Some(v @ (Value::Int(_) | Value::Str(_))) => Ok(v.clone()),
        other => fail(
            line,
            format!(
                "`{}.{}` takes the row's id, an int or text: got {}",
                c.table,
                c.name,
                other.map_or("nothing", |v| v.type_name())
            ),
        ),
    }
}

fn too_many(c: &Call, line: u32) -> Result<(), Ctrl> {
    if c.rest.len() <= most_args(&c.name) {
        return Ok(());
    }
    fail(line, too_many_said(&c.table, &c.name, c.rest.len()))
}

/// A row the database gave, as the record, made as `Note(row)` makes one: checked field by
/// field, a `dec` or `money` kept as text made the number, and marked as that record.
fn row(it: &mut Interp, c: &Call, mut v: Value, line: u32) -> R {
    // The row as the database gave it is the record already where it has each field in the
    // record's order (the statement names them so), none null, each of its type: marked, and
    // not made again (a row made again cost 4,200 instructions, measured). A null goes the long
    // way, where a field that may be null is left out and one with a default takes it, as
    // `Note(row)` has it.
    if let Value::Map(m) = &mut v {
        let fs = fields(&c.td);
        if m.len() == fs.len() && m.iter().zip(fs).all(|((k, x), (f, ty))| k.as_str() == f && plainly(ty, x)) {
            Arc::make_mut(m).mark_made(c.td.id);
            return Ok(v);
        }
    }
    let ty = crate::ast::Ty { names: vec![c.td.name.clone()], optional: false, elem: None, fields: None };
    match crate::record::make_program(it, &ty, &v, false)? {
        Ok(r) => Ok(r),
        Err(why) => fail(line, format!("`{}.{}`: a row of `{}` is not {} {}{}", c.table, c.name, c.table, crate::ast::article(&c.td.name), c.td.name, crate::interp::because(&why))),
    }
}

/// Whether a column's value is the field's type as it stands: one of the plain types, and the
/// value of that kind. A null, a type with several names, a list, a record or a set of texts is
/// not judged here: the long way judges it.
#[inline]
fn plainly(ty: &crate::ast::Ty, v: &Value) -> bool {
    let [name] = ty.names.as_slice() else { return false };
    matches!((name.as_str(), v), ("int", Value::Int(_)) | ("str", Value::Str(_)) | ("bool", Value::Bool(_)) | ("float", Value::Float(_)) | ("dec", Value::Dec(_)))
}

fn rows(it: &mut Interp, c: &Call, v: Value, line: u32) -> R {
    let Value::List(l) = v else { return Ok(v) };
    // The list is this call's own: its rows are taken out of it, not copied.
    let l = Arc::try_unwrap(l).map(crate::value::Items::into_vec).unwrap_or_else(|l| l.to_vec());
    let mut out = Vec::with_capacity(l.len());
    for r in l {
        out.push(row(it, c, r, line)?);
    }
    Ok(Value::list(out))
}

fn first(it: &mut Interp, c: &Call, v: Value, line: u32) -> R {
    match v {
        Value::Map(_) => row(it, c, v, line),
        Value::List(l) => match l.first() {
            Some(r) => row(it, c, r.clone(), line),
            None => Ok(Value::Nil),
        },
        v => Ok(v),
    }
}

fn find_sql(c: &Call, d: Dialect) -> String {
    let mut s = String::from("select ");
    columns(d, &c.td, &mut s);
    s.push_str(" from ");
    quote(d, &c.table, &mut s);
    s.push_str(" where ");
    quote(d, "id", &mut s);
    s.push_str(" = ?");
    s
}

fn find(it: &mut Interp, c: &Call, d: Dialect, id: Value, line: u32) -> R {
    // A call written on the server: the statement as it was before a rule could hold one.
    if !c.door {
        let sql = made(c, d, |_| Ok(()), || Ok(find_sql(c, d)), line)?;
        let v = crate::db::one(it, vec![sql, id], line)?;
        return first(it, c, v, line);
    }
    let mut vals = vec![Value::Nil, id];
    let sql = made(
        c,
        d,
        |k| {
            rule_key(c, k, &mut vals);
            Ok(())
        },
        || {
            let mut s = find_sql(c, d);
            rule_sql(c, d, false, &mut s);
            Ok(s)
        },
        line,
    )?;
    vals[0] = sql;
    let v = crate::db::one(it, vals, line)?;
    first(it, c, v, line)
}

/// `where`'s second argument: `{ order: "-created", limit: 20, offset: 40 }`.
struct Options {
    /// The relations to bring with the rows.
    with: Vec<String>,
    order: Vec<String>,
    limit: Option<Value>,
    offset: Option<Value>,
}

fn options(c: &Call, line: u32) -> Result<Options, Ctrl> {
    let mut o = Options {
        with: Vec::new(),
        order: Vec::new(),
        limit: None,
        offset: None,
    };
    let m = match c.rest.get(1) {
        None | Some(Value::Nil) => return Ok(o),
        Some(Value::Map(m)) => m,
        Some(other) => return fail(
            line,
            format!(
                "`{}.where` takes its options as a map, `{{ order: \"id\", limit: 20 }}`: got {}",
                c.table,
                other.type_name()
            ),
        ),
    };
    for (k, v) in m.iter() {
        match (k.as_str(), v) {
            ("order", Value::Str(s)) => o.order.push(s.to_string()),
            ("order", Value::List(l)) if l.iter().all(|x| matches!(x, Value::Str(_))) => o.order.extend(l.iter().map(|x| x.display())),
            ("limit", Value::Int(n)) if *n >= 0 => o.limit = Some(v.clone()),
            ("offset", Value::Int(n)) if *n >= 0 => o.offset = Some(v.clone()),
            ("with", Value::Str(s)) => o.with.push(s.to_string()),
            ("with", Value::List(l)) if l.iter().all(|x| matches!(x, Value::Str(_))) => o.with.extend(l.iter().map(|x| x.display())),
            ("with", _) => return fail(line, format!("`{}.where`: `with` is a relation's name or a list of them, `with: \"author\"`: got {}", c.table, v.type_name())),
            ("order", _) => return fail(line, format!("`{}.where`: `order` is a column or a list of them, `\"-created\"` for the newest first: got {}", c.table, v.type_name())),
            ("limit" | "offset", _) => return fail(line, format!("`{}.where`: `{}` is a whole number, 0 or more: got {}", c.table, k.as_str(), v.display())),
            (other, _) => return fail(line, format!("`{}.where` has no option `{}`: it takes order, limit, offset and with", c.table, other)),
        }
    }
    if o.offset.is_some() && o.limit.is_none() {
        return fail(
            line,
            format!("`{}.where`: `offset` goes with a `limit`", c.table),
        );
    }
    Ok(o)
}

#[cold]
#[inline(never)]
fn denied_read(c: &Call, line: u32) -> R {
    too_many(c, line)?;
    match &*c.name {
        "find" => {
            needs_id(c, line)?;
            one_id(c, line)?;
            Ok(Value::Nil)
        }
        "count" => Ok(Value::Int(0)),
        _ => {
            options(c, line)?;
            Ok(Value::list(Vec::new()))
        }
    }
}

fn read(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let c = head(it, args, line)?;
    let d = dialect(it);
    // The rule lets this visitor have no row: the call is checked as any other, and answers as
    // an empty table would, with no statement run.
    if matches!(c.rule, Rule::Deny) {
        return denied_read(&c, line);
    }
    match &*c.name {
        "find" => {
            too_many(&c, line)?;
            needs_id(&c, line)?;
            let id = one_id(&c, line)?;
            find(it, &c, d, id, line)
        }
        "count" => {
            too_many(&c, line)?;
            let mut vals = Vec::with_capacity(4);
            vals.push(Value::Nil);
            let sql = made(
                &c,
                d,
                |k| filter_key(&c, c.rest.first(), k, &mut vals, line),
                || {
                    let mut s = String::from("select count(*) as n from ");
                    quote(d, &c.table, &mut s);
                    filter_sql(&c, d, c.rest.first(), &mut s)?;
                    Ok(s)
                },
                line,
            )?;
            vals[0] = sql;
            match crate::db::one(it, vals, line)? {
                Value::Map(m) => Ok(m.get("n").cloned().unwrap_or(Value::Int(0))),
                other => Ok(other),
            }
        }
        _ => {
            too_many(&c, line)?;
            let mut o = options(&c, line)?;
            // What `with` names is found before the first statement: a name that is no relation
            // costs the database nothing.
            if o.with.is_empty() {
                let v = select(it, &c, d, o, line)?;
                return rows(it, &c, v, line);
            }
            let with = std::mem::take(&mut o.with);
            let plans = plans(it, &c, &with, line)?;
            let v = select(it, &c, d, o, line)?;
            let v = rows(it, &c, v, line)?;
            related(it, d, v, plans, line)
        }
    }
}

fn limit_one() -> Value {
    let mut o = Map::new();
    o.insert("limit".into(), Value::Int(1));
    Value::map(o)
}

/// `where`'s statement, run: the rows as the database gave them.
fn select(it: &mut Interp, c: &Call, d: Dialect, o: Options, line: u32) -> R {
    let mut vals = Vec::with_capacity(6);
    vals.push(Value::Nil);
    let sql = made(
        c,
        d,
        |k| {
            filter_key(c, c.rest.first(), k, &mut vals, line)?;
            for col in &o.order {
                k.push('\0');
                key_part(c, k, 'o', col, "the order's", line)?;
            }
            k.push_str(match (&o.limit, &o.offset) {
                (Some(_), Some(_)) => "\0LO",
                (Some(_), None) => "\0L",
                _ => "",
            });
            Ok(())
        },
        || {
            let mut s = String::from("select ");
            columns(d, &c.td, &mut s);
            s.push_str(" from ");
            quote(d, &c.table, &mut s);
            filter_sql(c, d, c.rest.first(), &mut s)?;
            for (i, col) in o.order.iter().enumerate() {
                let (name, down) = match col.strip_prefix('-') {
                    Some(n) => (n, true),
                    None => (col.as_str(), false),
                };
                if !has(c, name) {
                    return Err(no_column(c, "the order's", name));
                }
                s.push_str(if i == 0 { " order by " } else { ", " });
                quote(d, name, &mut s);
                if down {
                    s.push_str(" desc");
                }
            }
            if o.limit.is_some() {
                s.push_str(" limit ?");
            }
            if o.offset.is_some() {
                s.push_str(" offset ?");
            }
            Ok(s)
        },
        line,
    )?;
    vals[0] = sql;
    vals.extend(o.limit);
    vals.extend(o.offset);
    crate::db::query(it, vals, line)
}

// ---- `with`: related rows, in one more statement for each relation ----
//
// `authors.where({}, { with: "books" })` reads the authors, then their books by a list of ids
// (Q-1814's `in (?)`), and puts each author's under `books`: two statements where a loop made one
// a row (Q-1815: 0.44 ms against 7.74 ms a page of 200 on PostgreSQL). The rows that come back
// carry one key more than the record, so they are maps and no longer marked that record.

/// A relation as the block holds it, `{ table, by }` (`declare` let no other in).
fn parts(r: &Value) -> Option<(crate::thin::ThinStr, crate::thin::ThinStr)> {
    let Value::Map(r) = r else { return None };
    let (Some(Value::Str(t)), Some(Value::Str(by))) = (r.get("table"), r.get("by")) else { return None };
    Some((t.clone(), by.clone()))
}

/// A relation of a table's block: the table its rows belong to, and the column that says which.
fn relation(decl: &Map, name: &str) -> Option<(crate::thin::ThinStr, crate::thin::ThinStr)> {
    let Some(Value::Map(w)) = decl.get(WITH) else { return None };
    parts(w.get(name)?)
}

/// The table declared as `name` in this program, as a call of its `where`.
fn other(it: &Interp, name: &str) -> Option<Call> {
    let (v, _) = crate::value::lookup_global(&it.globals, name)?;
    let (decl, table, ty) = named(Some(v))?;
    // The name a relation says is the table's own, not a second name given to its value.
    if &*table != name {
        return None;
    }
    let td = it.types.get(&*ty).filter(|td| td.is_record()).cloned()?;
    Some(Call { decl, table, td, name: "where".into(), rest: Vec::new(), door: false, rule: Rule::Open })
}

/// The relations of `child` that say a row belongs to a row of `table`, each with its column.
fn pointing(child: &Map, table: &str) -> Vec<(String, crate::thin::ThinStr)> {
    let Some(Value::Map(w)) = child.get(WITH) else { return Vec::new() };
    w.iter().filter_map(|(name, r)| parts(r).filter(|(t, _)| &**t == table).map(|(_, by)| (name.as_str().to_string(), by))).collect()
}

/// What `with` may name on a table: its own relations, and the tables whose rows belong to it.
pub fn relations_said(own: &[&str], theirs: &[&str]) -> String {
    let all: Vec<&str> = own.iter().chain(theirs).copied().collect();
    if all.is_empty() {
        return "it has no relation: one is declared in a table's block, `table books: Book { author: authors }`".to_string();
    }
    format!("it has {}", all.join(", "))
}

pub fn no_relation_said(table: &str, name: &str, own: &[&str], theirs: &[&str]) -> String {
    format!("`{}.where`: `with` names `{}`, which is no relation of `{}`: {}", table, name, table, relations_said(own, theirs))
}

/// What to say of a relation to what is no table with an `id`.
pub fn rel_no_table_said(table: &str, ty: &str, name: &str, to: &str) -> String {
    format!("`table {}: {}`: the relation `{}` is to `{}`, which is no table declared here whose record has a field `id`", table, ty, name, to)
}

/// What to say of a relation by a column the record has not.
pub fn rel_no_column_said(table: &str, ty: &str, name: &str, to: &str, by: &str) -> String {
    format!("`table {}: {}`: the relation `{}` is by `{}`, which is not a field of {}: say the column that holds the id of a row of `{}`, as `{}: {} by writer_id`", table, ty, name, by, ty, to, name, to)
}

/// What to say of a relation with a field's name.
pub fn rel_field_said(table: &str, ty: &str, name: &str) -> String {
    format!("`table {}: {}`: the relation `{}` has the name of a field of {}, where the row `with` brings would go: give it another name and say the column, as `{}_row: users by {}`", table, ty, name, ty, name, name)
}

/// What to say of `with: "books"` where `books` belongs to the table by several relations.
pub fn twice_said(table: &str, child: &str, rels: &[&str]) -> String {
    let each: Vec<String> = rels.iter().map(|r| format!("`with: \"{}.{}\"`", child, r)).collect();
    format!("`{}.where`: `{}` belongs to `{}` by {} relations: say which, {}", table, child, table, rels.len(), each.join(" or "))
}

/// What to say of two names of `with` whose rows go under the same key.
pub fn same_key_said(table: &str, a: &str, b: &str, key: &str) -> String {
    format!("`{}.where`: `with` names `{}` and `{}`, and the rows of both would go under `{}`: bring one, and read the other with its own `where`", table, a, b, key)
}

pub fn hides_said(table: &str, name: &str, ty: &str) -> String {
    format!("`{}.where`: `with: \"{}\"` would hide the field `{}` of {}", table, name, name, ty)
}

/// An id as a key: the kinds an `id` column has.
#[derive(PartialEq, Eq, Hash)]
enum Id {
    Int(i64),
    Text(crate::thin::ThinStr),
}

fn id_of(v: Option<&Value>) -> Option<Id> {
    match v {
        Some(Value::Int(n)) => Some(Id::Int(*n)),
        Some(Value::Str(s)) => Some(Id::Text(s.clone())),
        _ => None,
    }
}

/// The rows of `of` whose `col` is one of the values the rows have under `from`, asked in parts
/// of `IDS`; an error value where the database gave one.
fn fetch(it: &mut Interp, of: &mut Call, d: Dialect, base: &[Value], from: &str, col: &str, ordered: bool, line: u32) -> Result<Result<Vec<Value>, Value>, Ctrl> {
    let mut seen: std::collections::HashSet<Id> = std::collections::HashSet::new();
    let mut ids: Vec<Value> = Vec::new();
    for r in base {
        let Value::Map(m) = r else { continue };
        let v = m.get(from);
        if let Some(id) = id_of(v) {
            if seen.insert(id) {
                ids.extend(v.cloned());
            }
        }
    }
    let mut out = Vec::new();
    for part in ids.chunks(IDS) {
        let mut f = Map::new();
        f.insert(col.into(), Value::list(part.to_vec()));
        of.rest = vec![Value::map(f)];
        if ordered {
            let mut o = Map::new();
            o.insert("order".into(), Value::str("id"));
            of.rest.push(Value::map(o));
        }
        let o = options(of, line)?;
        let v = select(it, of, d, o, line)?;
        match rows(it, of, v, line)? {
            Value::List(l) => out.extend(l.iter().cloned()),
            failed => return Ok(Err(failed)),
        }
    }
    Ok(Ok(out))
}

/// One relation to bring: the other table as a call of its `where`, the key its rows go under,
/// and how the rows meet.
struct Plan {
    of: Call,
    key: String,
    /// The column of this table's rows whose value is looked for.
    from: crate::thin::ThinStr,
    /// The column of the other table it is looked for in.
    col: crate::thin::ThinStr,
    /// Whether each row gets a list (the rows that belong to it) or one row or null.
    many: bool,
}

/// What `with` names, each found among the table's relations and the tables that belong to it.
#[inline(never)]
fn plans(it: &mut Interp, c: &Call, with: &[String], line: u32) -> Result<Vec<Plan>, Ctrl> {

    let mut out: Vec<Plan> = Vec::with_capacity(with.len());
    for (i, name) in with.iter().enumerate() {
        if with[..i].contains(name) {
            continue;
        }
        // `books.author`: the rows of `books` that belong to this table by their `author`.
        let (key, which) = match name.split_once('.') {
            Some((child, rel)) => (child, Some(rel)),
            None => (name.as_str(), None),
        };
        if let Some(earlier) = with[..i].iter().find(|w| w.split_once('.').map_or(w.as_str(), |(k, _)| k) == key) {
            return fail(line, same_key_said(&c.table, earlier, name, key));
        }
        if has(c, key) {
            return fail(line, hides_said(&c.table, key, &c.td.name));
        }
        // The table's own relation: each row's one row of the other table, or null.
        if let Some((table, by)) = which.is_none().then(|| relation(&c.decl, name)).flatten() {
            let Some(of) = other(it, &table).filter(|o| has(o, "id")) else {
                return fail(line, rel_no_table_said(&c.table, &c.td.name, name, &table));
            };
            if !has(c, &by) {
                return fail(line, rel_no_column_said(&c.table, &c.td.name, name, &table, &by));
            }
            out.push(Plan { of, key: key.to_string(), from: by, col: "id".into(), many: false });
            continue;
        }
        // A table whose rows belong to this one: each row's list of them.
        let of = other(it, key);
        let mut cols = of.as_ref().map(|o| pointing(&o.decl, &c.table)).unwrap_or_default();
        if let Some(rel) = which {
            cols.retain(|(r, _)| r == rel);
        }
        let (Some(of), [(rel, col)]) = (of, cols.as_slice()) else {
            if cols.len() > 1 {
                let rels: Vec<&str> = cols.iter().map(|(r, _)| r.as_str()).collect();
                return fail(line, twice_said(&c.table, key, &rels));
            }
            let (own, theirs) = relations(&*it, c);
            let (own, theirs): (Vec<&str>, Vec<&str>) = (own.iter().map(|s| s.as_str()).collect(), theirs.iter().map(|s| s.as_str()).collect());
            return fail(line, no_relation_said(&c.table, name, &own, &theirs));
        };
        needs_id(c, line)?;
        if !has(&of, col) {
            return fail(line, rel_no_column_said(&of.table, &of.td.name, rel, &c.table, col));
        }
        out.push(Plan { key: key.to_string(), from: "id".into(), col: col.clone(), many: true, of });
    }
    // A door's call brings the rows the other table's own `read:` rule gives this visitor: a
    // table with no rule gives a component nothing, brought or asked for.
    if c.door {
        for p in out.iter_mut() {
            p.of.rule = rule_of(it, &p.of.decl, &p.of.table, &p.of.td, "where", line)?;
            p.of.door = true;
        }
    }
    Ok(out)
}

#[inline(never)]
fn related(it: &mut Interp, d: Dialect, v: Value, plans: Vec<Plan>, line: u32) -> R {
    // An error value of the first statement is the answer.
    let Value::List(l) = v else { return Ok(v) };
    let mut base = Arc::try_unwrap(l).map(crate::value::Items::into_vec).unwrap_or_else(|l| l.to_vec());
    for mut p in plans {
        // The rows that belong to a row come in the order of their ids, where they have one.
        let ordered = p.many && has(&p.of, "id");
        let got = match &p.of.rule {
            Rule::Deny => Vec::new(),
            _ => match fetch(it, &mut p.of, d, &base, &p.from, &p.col, ordered, line)? {
                Ok(got) => got,
                Err(failed) => return Ok(failed),
            },
        };
        let mut by_id: HashMap<Id, Vec<Value>> = HashMap::with_capacity(got.len());
        for r in got {
            if let Some(id) = id_of(if let Value::Map(m) = &r { m.get(&*p.col) } else { None }) {
                by_id.entry(id).or_default().push(r);
            }
        }
        for r in base.iter_mut() {
            let Value::Map(m) = r else { continue };
            let theirs = id_of(m.get(&*p.from)).and_then(|id| by_id.get(&id));
            let v = match (p.many, theirs) {
                (true, Some(rows)) => Value::list(rows.clone()),
                (true, None) => Value::list(Vec::new()),
                (false, Some(rows)) => rows[0].clone(),
                (false, None) => Value::Nil,
            };
            Arc::make_mut(m).insert(p.key.as_str().into(), v);
        }
    }
    Ok(Value::list(base))
}

/// The names `with` may say on a call's table: its own relations, and the tables declared here
/// whose rows belong to it.
fn relations(it: &Interp, c: &Call) -> (Vec<String>, Vec<String>) {
    let own = match c.decl.get(WITH) {
        Some(Value::Map(w)) => w.iter().map(|(k, _)| k.as_str().to_string()).collect(),
        _ => Vec::new(),
    };
    let mut theirs: Vec<String> = crate::value::scope_vars(&it.globals).into_iter().filter(|(n, v)| declared(v).is_some_and(|d| matches!(d.get(NAME), Some(Value::Str(t)) if &**t == n.as_str()) && !pointing(&d, &c.table).is_empty())).map(|(n, _)| n).collect();
    theirs.sort();
    (own, theirs)
}

/// The columns and values of `insert`'s row or `update`'s fields.
fn given<'a>(c: &Call, v: Option<&'a Value>, what: &str, line: u32) -> Result<&'a Map, Ctrl> {
    match v {
        Some(Value::Map(m)) if !is_table(v.unwrap_or(&Value::Nil)) => {
            if let Some((col, x)) = m
                .iter()
                .find(|(_, x)| matches!(x, Value::Err(..) | Value::Func(_) | Value::Builtin(..)))
            {
                return fail(
                    line,
                    format!(
                        "`{}.{}`: `{}` is {}, which is no column's value",
                        c.table,
                        c.name,
                        col.as_str(),
                        x.type_name()
                    ),
                );
            }
            Ok(m)
        }
        other => fail(
            line,
            format!(
                "`{}.{}` takes {}, a map from column to value: got {}",
                c.table,
                c.name,
                what,
                other.map_or("nothing", |v| v.type_name())
            ),
        ),
    }
}

/// Whether `db.exec`'s answer says a row changed.
fn changed(v: &Value) -> bool {
    matches!(v, Value::Map(m) if matches!(m.get("changes"), Some(Value::Int(n)) if *n > 0))
}

/// What a door's `insert` is given, held to the `write:` rule: each column the rule names is
/// the rule's value, whatever the browser sent; where the rule's value is a list, the row's own
/// must be one of its items.
fn ruled_row(c: &mut Call, line: u32) -> Result<(), Ctrl> {
    let Rule::Only(rule) = &c.rule else { return Ok(()) };
    let Some(Value::Map(given)) = c.rest.first() else { return Ok(()) };
    let mut row = (**given).clone();
    for (col, v) in rule.iter() {
        match v {
            Value::List(any) => {
                let ok = row.get(col.as_str()).is_some_and(|x| any.iter().any(|a| a.repr() == x.repr()));
                if !ok {
                    return fail(line, format!("`{}.insert`: the `write:` rule holds `{}` to one of {} values, and the row's is not one of them", c.table, col.as_str(), any.len()));
                }
            }
            v => {
                row.insert(col.as_str().into(), v.clone());
            }
        }
    }
    c.rest[0] = Value::map(row);
    Ok(())
}

/// A door's write, held to the `write:` rule before its statement: the answer where the rule
/// lets this visitor change no row.
#[cold]
#[inline(never)]
fn ruled_write(c: &mut Call, line: u32) -> Result<Option<Value>, Ctrl> {
    // The rule lets this visitor change no row: a new row is refused, and a change or a removal
    // finds no row, as of a row that is not there.
    if matches!(c.rule, Rule::Deny) {
        too_many(c, line)?;
        return match &*c.name {
            "insert" => fail(line, format!("`{}.insert`: the `write:` rule has a null in it for this visitor, so no row is theirs to make", c.table)),
            "update" => Ok(Some(Value::Nil)),
            _ => Ok(Some(Value::Bool(false))),
        };
    }
    if &*c.name == "insert" {
        ruled_row(c, line)?;
    }
    // A change may not move a row out of the rule: the columns the rule names stay.
    if let (Rule::Only(rule), "update", Some(Value::Map(m))) = (&c.rule, &*c.name, c.rest.get(1)) {
        if let Some((col, _)) = m.iter().find(|(col, _)| rule.contains_key(col.as_str())) {
            return fail(line, rule_column_said(&c.table, col.as_str()));
        }
    }
    Ok(None)
}

fn write(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let mut c = head(it, args, line)?;
    let d = dialect(it);
    if c.door {
        if let Some(answer) = ruled_write(&mut c, line)? {
            return Ok(answer);
        }
    }
    // MySQL has no `returning`: the row is read after the statement.
    let returning = d != Dialect::Mysql;
    match &*c.name {
        "insert" => {
            too_many(&c, line)?;
            let m = given(&c, c.rest.first(), "the new row", line)?;
            let mut vals = Vec::with_capacity(m.len() + 1);
            vals.push(Value::Nil);
            let sql = made(
                &c,
                d,
                |k| {
                    for (col, v) in m.iter() {
                        key_part(&c, k, '\0', col.as_str(), "the row's", line)?;
                        vals.push(v.clone());
                    }
                    Ok(())
                },
                || {
                    let mut s = String::from("insert into ");
                    quote(d, &c.table, &mut s);
                    if m.len() == 0 {
                        s.push_str(if d == Dialect::Mysql {
                            " () values ()"
                        } else {
                            " default values"
                        });
                    } else {
                        s.push_str(" (");
                        for (i, (col, _)) in m.iter().enumerate() {
                            if !has(&c, col.as_str()) {
                                return Err(no_column(&c, "the row's", col.as_str()));
                            }
                            if i > 0 {
                                s.push_str(", ");
                            }
                            quote(d, col.as_str(), &mut s);
                        }
                        s.push_str(") values (");
                        s.push_str(&vec!["?"; m.len()].join(", "));
                        s.push(')');
                    }
                    if returning {
                        s.push_str(" returning ");
                        columns(d, &c.td, &mut s);
                    }
                    Ok(s)
                },
                line,
            )?;
            vals[0] = sql;
            if returning {
                let v = crate::db::query(it, vals, line)?;
                return first(it, &c, v, line);
            }
            let done = crate::db::exec(it, vals, line)?;
            let Value::Map(r) = &done else {
                return Ok(done);
            };
            // The row's own id where it gave one, the database's where it made it.
            let id = match (m.get("id"), r.get("last_id")) {
                (Some(v @ (Value::Int(_) | Value::Str(_))), _) => Some(v.clone()),
                (_, Some(v @ Value::Int(_))) => Some(v.clone()),
                _ => None,
            };
            match id {
                Some(id) if has(&c, "id") => find(it, &c, d, id, line),
                // A record with no `id`: the row that has what was given.
                _ => {
                    let given = Value::Map(Arc::new(m.clone()));
                    let again = Call {
                        decl: c.decl.clone(),
                        table: c.table.clone(),
                        td: c.td.clone(),
                        name: "where".into(),
                        rest: vec![given, limit_one()],
                        door: c.door,
                        rule: c.rule.clone(),
                    };
                    let o = options(&again, line)?;
                    let v = select(it, &again, d, o, line)?;
                    first(it, &c, v, line)
                }
            }
        }
        "update" => {
            too_many(&c, line)?;
            needs_id(&c, line)?;
            let id = one_id(&c, line)?;
            let m = given(
                &c,
                c.rest.get(1),
                "the row's id and the fields to change",
                line,
            )?;
            if m.len() == 0 {
                return fail(
                    line,
                    format!("`{}.update` was given no field to change", c.table),
                );
            }
            let mut vals = Vec::with_capacity(m.len() + 2);
            // The rule's values go after the id, as its columns do in the statement.
            let mut ruled = Vec::new();
            vals.push(Value::Nil);
            let sql = made(
                &c,
                d,
                |k| {
                    for (col, v) in m.iter() {
                        key_part(&c, k, '\0', col.as_str(), "the field", line)?;
                        vals.push(v.clone());
                    }
                    rule_key(&c, k, &mut ruled);
                    Ok(())
                },
                || {
                    let mut s = String::from("update ");
                    quote(d, &c.table, &mut s);
                    s.push_str(" set ");
                    for (i, (col, _)) in m.iter().enumerate() {
                        if !has(&c, col.as_str()) {
                            return Err(no_column(&c, "the field", col.as_str()));
                        }
                        if i > 0 {
                            s.push_str(", ");
                        }
                        quote(d, col.as_str(), &mut s);
                        s.push_str(" = ?");
                    }
                    s.push_str(" where ");
                    quote(d, "id", &mut s);
                    s.push_str(" = ?");
                    rule_sql(&c, d, false, &mut s);
                    if returning {
                        s.push_str(" returning ");
                        columns(d, &c.td, &mut s);
                    }
                    Ok(s)
                },
                line,
            )?;
            vals[0] = sql;
            vals.push(id.clone());
            vals.extend(ruled);
            if returning {
                let v = crate::db::query(it, vals, line)?;
                return first(it, &c, v, line);
            }
            let done = crate::db::exec(it, vals, line)?;
            if !matches!(done, Value::Map(_)) {
                return Ok(done);
            }
            // The id the row has now, where the change was to its id.
            let id = match m.get("id") {
                Some(v @ (Value::Int(_) | Value::Str(_))) => v.clone(),
                _ => id,
            };
            find(it, &c, d, id, line)
        }
        _ => {
            too_many(&c, line)?;
            needs_id(&c, line)?;
            let id = one_id(&c, line)?;
            let mut vals = vec![Value::Nil, id];
            let sql = made(
                &c,
                d,
                |k| {
                    rule_key(&c, k, &mut vals);
                    Ok(())
                },
                || {
                    let mut s = String::from("delete from ");
                    quote(d, &c.table, &mut s);
                    s.push_str(" where ");
                    quote(d, "id", &mut s);
                    s.push_str(" = ?");
                    rule_sql(&c, d, false, &mut s);
                    Ok(s)
                },
                line,
            )?;
            vals[0] = sql;
            let done = crate::db::exec(it, vals, line)?;
            match &done {
                Value::Map(_) => Ok(Value::Bool(changed(&done))),
                _ => Ok(done),
            }
        }
    }
}

// ---- the declarations against the database, as the program starts ----
//
// The user's decision 4 (2026-12-09): a declared table is only checked against the database's
// own catalog at start, after the top level (`db.open`, `db.migrate()`) has run. It is never
// created or altered: migrations stay SQL files.

/// The columns of `table` as the database's catalog has them; none where there is no such table.
fn catalog(d: Dialect) -> &'static str {
    match d {
        Dialect::Sqlite => "select name from pragma_table_info(?)",
        Dialect::Postgres => "select column_name as name from information_schema.columns where table_schema = current_schema() and table_name = ?",
        Dialect::Mysql => "select column_name as name from information_schema.columns where table_schema = database() and table_name = ?",
    }
}

/// A declared table the database does not hold as declared.
pub struct Gap {
    pub line: u32,
    pub table: String,
    pub ty: String,
    /// The columns the database has for it: none where it has no such table.
    pub has: Vec<String>,
    /// The record's fields with no column, all of them where there is no table: each with its
    /// type and the default the record gives it.
    pub fields: Vec<(String, crate::ast::Ty, Option<crate::ast::Expr>)>,
}

/// Each table the program declared against the database it opened: the tables that are not
/// there and the fields with no column, in the order they are declared. An `Err` says why the
/// database could not be asked.
#[cold]
#[inline(never)]
pub fn gaps(it: &mut Interp) -> Result<(Dialect, Vec<Gap>), &'static str> {
    let mut tables: Vec<Arc<Map>> = crate::value::scope_vars(&it.globals).into_iter().filter_map(|(_, v)| declared(&v)).collect();
    if tables.is_empty() {
        return Err("it declares no table");
    }
    let line_of = |t: &Map| if let Some(Value::Int(n)) = t.get(LINE) { *n as u32 } else { 0 };
    tables.sort_by_key(|t| line_of(t));
    tables.dedup_by(|a, b| Arc::ptr_eq(a, b));
    // A program that has opened no database is not given the default one here, which asking for
    // it would open.
    if it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_none() {
        return Err("it opens no database as it starts");
    }
    let Ok(d) = crate::db::backend_on(it, None).map(|b| b.dialect()) else { return Err("its database is one for each tenant or several shards, and none is open as it starts") };
    // SQLite and MySQL read a column's name in any case; PostgreSQL reads a quoted one exactly.
    let exact = d == Dialect::Postgres;
    let mut out = Vec::new();
    for t in &tables {
        let (Some(Value::Str(table)), Some(Value::Str(ty))) = (t.get(NAME), t.get(TYPE)) else { continue };
        // A type that is no record is the first call's to say, and `quillo check`'s.
        let Some(td) = it.types.get(&**ty).filter(|td| td.is_record()).cloned() else { continue };
        let Ok(Value::List(rows)) = crate::db::query(it, vec![Value::str(catalog(d)), Value::Str(table.clone())], line_of(t)) else { continue };
        let has: Vec<String> = rows.iter().filter_map(|r| if let Value::Map(m) = r { m.get("name").map(|n| n.display()) } else { None }).collect();
        let fields: Vec<_> = fields(&td)
            .iter()
            .filter(|(f, _)| !has.iter().any(|c| if exact { c == f } else { c.eq_ignore_ascii_case(f) }))
            .map(|(f, fty)| (f.clone(), fty.clone(), td.defaults.iter().find(|(n, _)| n == f).map(|(_, e)| e.clone())))
            .collect();
        // A table that is not there is a gap whatever the record holds, one of no field too.
        if has.is_empty() || !fields.is_empty() {
            out.push(Gap { line: line_of(t), table: table.to_string(), ty: ty.to_string(), has, fields });
        }
    }
    Ok((d, out))
}

/// Set by `quillo migrate draft`, which reads the gaps itself: the start is not stopped by them.
pub static DRAFTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Each table the program declared, held to the database it opened: a table that is not there,
/// and a field of the record the table has no column for, stop the start, each said with what
/// the database has. A program that declares no table asks nothing. Where the database cannot
/// be asked as the program starts (none opened, one for each tenant, shards, a catalog it may
/// not read), nothing is said: the first call will say it.
pub fn at_start(it: &mut Interp) -> Result<(), crate::error::QuilloError> {
    // No table was declared by any program here: the commonest start, and no look at the names.
    if DECLARED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty() {
        return Ok(());
    }
    if DRAFTING.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let Ok((_, gaps)) = gaps(it) else { return Ok(()) };
    let Some(first) = gaps.first() else { return Ok(()) };
    let mut said: Vec<String> = Vec::new();
    for g in &gaps {
        if g.has.is_empty() {
            said.push(format!("`table {}: {}`: the database has no table `{}` (a migration makes it: the declaration creates nothing)", g.table, g.ty, g.table));
            continue;
        }
        for (f, fty, _) in &g.fields {
            said.push(format!("`table {}: {}`: `{}.{}` is declared {}; the database has no such column (`{}` has {})", g.table, g.ty, g.table, f, fty.text(), g.table, g.has.join(", ")));
        }
    }
    Err(crate::error::QuilloError::new(said.join("\n"), first.line))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two builtins are reached through a table's value only: given anything else (no
    /// program can name them, so this is the one way to), they refuse.
    #[test]
    fn a_call_on_what_is_no_table_is_refused() {
        let d = std::env::temp_dir().join(format!("quillo-table-unit-{}", std::process::id()));
        let mut it = Interp::new(&d);
        let mut forged = Map::new();
        forged.insert(NAME.into(), Value::str("notes"));
        forged.insert(TYPE.into(), Value::str("Note"));
        let forged = Value::map(forged.made(MARK));
        for args in [vec![], vec![Value::Int(1), Value::str("find")], vec![forged.clone(), Value::str("find"), Value::Int(1)], vec![forged.clone()]] {
            for f in [read as crate::value::BuiltinFn, write] {
                let Err(Ctrl::Error(e)) = f(&mut it, args.clone(), 3) else { panic!("answered") };
                assert_eq!(e.msg, "a table's call is made on a value a `table` declaration made");
            }
        }
        assert!(!is_table(&forged) && !is_table(&Value::Int(1)));
        assert_eq!(method("where").map(|m| m.0), Some("db.table_read"));
        assert_eq!(method("delete").map(|m| m.0), Some("db.table_write"));
        assert!(method("first").is_none() && method("").is_none());
        assert!(no_call_said("notes", "").contains("a table has no call ``:"));
    }
}
