//! SQL as each database reads it: one tokenizer for SQLite, PostgreSQL and MySQL/MariaDB,
//! which every part of Quillo that looks into SQL text goes through (FEEDBACK55.md, Q-746,
//! Q-749, Q-708; branch feedback55). Several small scanners, each with its own idea of quotes
//! and comments, refused function bodies as `begin` and `end`, read `?||` as an operator, and
//! looked for `set_config` only in a `select`.
//!
//! What it knows, by dialect:
//!
//! - strings: `'...'` with `''` everywhere; with `\` escapes on MySQL (its default sql_mode)
//!   and in PostgreSQL's `E'...'`; `U&'...'`, `B'...'`, `X'...'` and `N'...'`. `"..."` is a
//!   string on MySQL and a name elsewhere; `` `...` `` a name on MySQL and SQLite, `[...]` on
//!   SQLite;
//! - PostgreSQL's dollar quotes, `$$...$$` and `$tag$...$tag$`;
//! - comments: `--` (on MySQL only before a space), `#` on MySQL, `/* */` (nested on
//!   PostgreSQL), and MySQL's `/*! ... */`, whose text MySQL runs;
//! - placeholders: `?`, `?NNN` and `:name` everywhere; `@name` and `$name` on SQLite; `$n` on
//!   PostgreSQL, where a `?` after a value is an operator (jsonb's `?`, `?|`, `?&`, geometry's
//!   `?||`) and so is `@?`, while `'%'||?||'%'` and `like ?||'%'` hold a placeholder;
//! - statements, split at `;` outside parentheses and outside the bodies of `create
//!   function`, `procedure`, `trigger` and `event` (`begin atomic ... end`, MySQL's `begin ...
//!   end` with `end if`, `end loop` and `case` inside, SQLite's trigger bodies) and MariaDB's
//!   `begin not atomic ... end`. A placeholder in such a body is not the statement's.
//!
//! Values are numbered as SQLite numbers them, on every database: `?` takes the one after
//! the largest so far, `?NNN` the NNNth, and a name the next the first time it is seen.
//!
//! A text is read once for each dialect, and kept: statements are mostly written in the
//! program, so few, and each call then costs a look-up (without a lock for those a thread used
//! last).

use crate::value::{Map, Value};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Dialect {
    Sqlite,
    Postgres,
    Mysql,
}

impl Dialect {
    pub const ALL: [Dialect; 3] = [Dialect::Sqlite, Dialect::Postgres, Dialect::Mysql];
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A keyword or a name as written.
    Word,
    /// A quoted name: `"x"`, `` `x` ``, `[x]`.
    Quoted,
    /// A string, dollar-quoted text included.
    Str,
    Num,
    /// A placeholder.
    Param(Mark),
    /// An operator, or a character with no other part.
    Op,
    Open,
    Close,
    OpenBracket,
    CloseBracket,
    Comma,
    Semi,
    Dot,
    /// `::`
    Cast,
    /// MySQL's `@name` and `@@name`.
    Var,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    /// `?`
    Question,
    /// `?NNN`
    Numbered(usize),
    /// `:name`, and SQLite's `@name` and `$name`
    Named,
    /// PostgreSQL's `$n`
    Dollar(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct Tok {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

/// A statement's tokens, `from..to`, while the text is read.
#[derive(Clone, Copy, Debug)]
struct Span {
    from: usize,
    to: usize,
    routine: bool,
}

/// A statement as kept: where it is in the text, and its first two words.
#[derive(Clone, Copy, Debug)]
pub struct Stmt {
    pub start: usize,
    pub end: usize,
    /// It makes a function, procedure, trigger or event, whose body has statements of its
    /// own (and placeholders of the body's).
    pub routine: bool,
    head: [(usize, usize); 2],
}

/// The most values a statement can take: past it, a number is not a placeholder's.
const MOST_VALUES: usize = 65_535;

/// What Quillo needs of a text, read once and kept: not its tokens, which took some thirty
/// times the text's size, and 800 MB for a thousand texts with long lists written in them
/// (found in review).
pub struct Scan {
    pub sql: Arc<str>,
    pub dialect: Dialect,
    pub stmts: Vec<Stmt>,
    /// The placeholders, in order: where each is in the text, and the value (from 1) it takes.
    marks: Vec<(usize, usize, usize)>,
    /// How many values the SQL takes (the largest number).
    pub count: usize,
    /// A placeholder names its value (`:id`): one map gives the values by name.
    pub named: bool,
    /// The name of each value (from 1), with its sign, as a range of `sql`.
    names: Vec<Option<(usize, usize)>>,
    /// The SQL as the database takes it, when not as written (`$1` for PostgreSQL, `?` for
    /// MySQL).
    native: Option<Box<str>>,
    /// The value each of the database's own placeholders takes, when not 1, 2, 3...
    order: Option<Box<[usize]>>,
    tx_alone: bool,
    tx_any: bool,
    prepares: bool,
    /// PostgreSQL: whether it changes the session whatever its values, and the placeholders
    /// (by their place in `marks`) whose values say (`set_config`'s third).
    lasting: bool,
    given: Vec<usize>,
    /// PostgreSQL: it may change the session where this reading cannot see: a `do` block, whose
    /// SQL may be made as it runs (`execute`).
    pub unseen: bool,
    /// PostgreSQL and MySQL: the names it calls as functions, as the server reads them (a function of
    /// the program's may change the session too).
    pub calls: Vec<Box<str>>,
    /// PostgreSQL: it makes, replaces or drops functions (or an extension's).
    pub defines: bool,
    /// MySQL: the first statement that commits the transaction around it by itself.
    commits: Option<(usize, usize)>,
    /// MySQL: the session's database may be another one after it, or none: `use`, SQL made as it
    /// runs (`execute`), a database dropped, or made again (FEEDBACK135.md, Q-2220; branch feedback135).
    pub moves: bool,
    /// PostgreSQL takes the first placeholder's value as an array.
    array_first: bool,
    /// The placeholders that are a list's whole, `in (?)` and `in (:ids)`: given a list, each
    /// takes its items (`with_lists`; FEEDBACK114.md, Q-1814; branch feedback114).
    lists: Vec<InList>,
    /// The tables it reads and writes (live updates, replicas), read from these tokens
    /// (FEEDBACK55.md, Q-750; branch feedback55).
    pub tables: crate::sqlinfo::Tables,
    /// It only reads, wherever it runs: see `reads_only`.
    reads_only: bool,
    /// MySQL's `@name` variables, as ranges of `sql` without the `@`.
    pub vars: Vec<(usize, usize)>,
    /// `insert ... values (?, ...)` and nothing after: where `values` starts, and how many `?`.
    tuple: Option<(usize, usize)>,
    /// SQLite: the columns a `create table` or `alter table` gives a type kept as a float
    /// (`warn_lossy_columns`), as (table, column, type).
    pub lossy: Vec<(Box<str>, Box<str>, Box<str>)>,
    /// MySQL: one `replace` or `insert ... on duplicate key update`, whose rows MySQL counts
    /// twice when it replaces or updates them.
    twice: bool,
    /// SQLite `db.exec`: 1 for `insert`/`replace`, 2 when it also has `do update`, 0 otherwise.
    pub sqlite_insert: u8,
    /// MySQL: it has `||`, which MariaDB reads as `or` unless the session says otherwise.
    bars: bool,
    /// PostgreSQL: for each value (from 1), whether a placeholder of it is a column's value as
    /// written (`Reader::assigned_at`).
    assigned: Vec<bool>,
    /// PostgreSQL: it changes a schema, and the names it changes (None: any; `Reader::ddl`).
    ddl: Option<Option<Vec<Box<str>>>>,
    /// MySQL: for each value (from 1), the column it is given to or compared with, in lower
    /// case (`Reader::column_at`).
    columns: Vec<Option<Box<str>>>,
    /// PostgreSQL: it calls `lastval()`, `currval()` or `setseed()`, which read or set the
    /// session's sequences or its random numbers.
    last_value: bool,
    /// PostgreSQL: it makes, changes or drops something of the catalog's (`create`, `alter` or
    /// `drop` of anything but a temporary one, a `do` block), after which
    /// whether the database's own code uses a session's state is asked again (FEEDBACK75.md,
    /// Q-1060, and its reviews; branch feedback86-89).
    catalog: bool,
    /// PostgreSQL: it cannot run inside a transaction block (`vacuum`, `... concurrently`, `create
    /// database`, `alter system`, ...), or controls one: on a database whose code uses a session's
    /// state, where a shared connection's statement runs inside one with its reset, it runs apart
    /// (FEEDBACK75.md, Q-1060, the fourth review; branch feedback86-89).
    outside_tx: bool,
}

/// A placeholder alone in `in (...)`: which of `Scan::marks` it is, where the phrase is in the
/// text (from `in`, or the `not` before it, to its `)`), and whether it is `not in`.
#[derive(Clone, Copy, Debug)]
struct InList {
    mark: usize,
    from: usize,
    to: usize,
    not: bool,
}

/// When what `set_config` sets ends.
enum Ends {
    WithTransaction,
    WithSession,
    /// As the value of the placeholder at this token says.
    AsGiven(usize),
}

// ---- reading ----------------------------------------------------------------------------

fn ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

fn ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// Where SQLite's parameter at `i` (`:`, `@`, `#` or `$`, then a name) ends, as its tokenizer
/// (`sqlite3GetToken`) reads it: the name's letters, digits, `_`, `$` and bytes past ASCII, `::`
/// between its parts, and after a letter of it a `(` to the first `)`, which ends it, or to a space
/// (SQLite's error), what is between taken whole, quotes and `;` too (`:a(x')`, TCL's `$a(x)`).
/// None where no name follows (SQLite's error too).
fn sqlite_var_end(b: &[u8], i: usize) -> Option<usize> {
    let (mut j, mut named) = (i + 1, false);
    while let Some(&c) = b.get(j) {
        if ident(c) {
            named = true;
            j += 1;
        } else if c == b'(' && named {
            j += 1;
            while b.get(j).is_some_and(|&c| !matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r' | b')')) {
                j += 1;
            }
            if b.get(j) == Some(&b')') {
                j += 1;
            }
            break;
        } else if c == b':' && b.get(j + 1) == Some(&b':') {
            j += 2;
        } else {
            break;
        }
    }
    named.then_some(j)
}

fn ident_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && ident(b[i]) {
        i += 1;
    }
    i
}

fn pg_op(c: u8) -> bool {
    matches!(c, b'+' | b'-' | b'*' | b'/' | b'<' | b'>' | b'=' | b'~' | b'!' | b'@' | b'#' | b'%' | b'^' | b'&' | b'|' | b'`' | b'?')
}

/// Where a quoted text that starts at `i` ends (after its closing quote, or at the end).
fn quote_end(b: &[u8], i: usize, q: u8, backslash: bool) -> usize {
    let mut j = i + 1;
    while j < b.len() {
        let c = b[j];
        if backslash && c == b'\\' {
            j += 2;
            continue;
        }
        if c == q {
            if b.get(j + 1) == Some(&q) {
                j += 2;
                continue;
            }
            return j + 1;
        }
        j += 1;
    }
    b.len()
}

/// Where a `/* */` comment that starts at `i` ends (PostgreSQL's nest), and how many it left
/// open at the end of the text.
fn comment_end(b: &[u8], i: usize, nest: bool) -> (usize, usize) {
    let (mut depth, mut j) = (0usize, i);
    while j < b.len() {
        if b[j] == b'/' && b.get(j + 1) == Some(&b'*') {
            if depth == 0 || nest {
                depth += 1;
            }
            j += 2;
        } else if b[j] == b'*' && b.get(j + 1) == Some(&b'/') {
            depth -= 1;
            j += 2;
            if depth == 0 {
                return (j, 0);
            }
        } else {
            j += 1;
        }
    }
    (b.len(), depth)
}

/// Where a `--` (or MySQL's `#`) comment at `i` ends: at `\n`, and on PostgreSQL (`pg`) at `\r` too,
/// its lexer's `non_newline` being `[^\n\r]`: read to the `\n`, `--\rDO $q$ ... $q$` was taken for a
/// comment that PostgreSQL ran (FEEDBACK83.md, Q-1300, found by review 6 of aebe60e; branch
/// feedback82-85). SQLite's and MySQL's end at `\n` alone.
fn line_end(b: &[u8], i: usize, pg: bool) -> usize {
    b[i..].iter().position(|&c| c == b'\n' || (pg && c == b'\r')).map_or(b.len(), |k| i + k)
}

/// `$tag$ ... $tag$` (PostgreSQL) starting at `i`: where it ends, or None for no such quote.
fn dollar_quote_end(s: &str, i: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut k = i + 1;
    while k < b.len() && ident(b[k]) && b[k] != b'$' {
        k += 1;
    }
    if b.get(k) != Some(&b'$') {
        return None;
    }
    let open = &s[i..=k];
    Some(s[k + 1..].find(open).map_or(b.len(), |e| k + 1 + e + open.len()))
}

fn number_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() {
        let c = b[i];
        if !(c.is_ascii_alphanumeric() || c == b'_' || c == b'.') {
            break;
        }
        if (c == b'e' || c == b'E') && matches!(b.get(i + 1), Some(b'+' | b'-')) && b.get(i + 2).map_or(false, u8::is_ascii_digit) {
            i += 2;
        }
        i += 1;
    }
    i
}

/// The digits at `i`, as a placeholder's number (None past `MOST_VALUES`, or 0), and where
/// they end.
fn digits(b: &[u8], i: usize) -> (Option<usize>, usize) {
    let mut j = i;
    let mut n: usize = 0;
    while j < b.len() && b[j].is_ascii_digit() {
        n = n.saturating_mul(10).saturating_add((b[j] - b'0') as usize);
        j += 1;
    }
    (Some(n).filter(|n| (1..=MOST_VALUES).contains(n)), j)
}

/// Words after which a `?` is a value, not one of PostgreSQL's operators.
const BEFORE_VALUE: &[&str] = &[
    "select", "where", "and", "or", "not", "limit", "offset", "by", "on", "having", "when", "then", "else", "case",
    "in", "is", "like", "ilike", "similar", "to", "between", "symmetric", "asymmetric", "values", "set", "returning",
    "distinct", "all", "any", "some", "escape", "exists", "return", "first", "next", "using", "from", "for", "zone",
    "overlaps", "placing", "both", "leading", "trailing",
];

/// Whether the last token ends a value: a name, a string, a number, a placeholder, `)`, `]`.
fn value_ends(out: &[Tok]) -> bool {
    matches!(out.last().map(|t| t.kind), Some(Kind::Word | Kind::Quoted | Kind::Str | Kind::Num | Kind::Param(_) | Kind::Close | Kind::CloseBracket))
}

/// Whether the token before a `?` ends a value (then the `?` is PostgreSQL's operator): a
/// name, a column, a string, a number, `)` or `]`. After an operator, a bracket, a comma or
/// a keyword such as `limit`, it is a placeholder.
fn value_before(s: &str, out: &[Tok]) -> bool {
    match out.last() {
        None => false,
        Some(t) => match t.kind {
            Kind::Quoted | Kind::Str | Kind::Num | Kind::Close | Kind::CloseBracket | Kind::Param(_) => true,
            Kind::Word => !BEFORE_VALUE.iter().any(|w| s[t.start..t.end].eq_ignore_ascii_case(w)),
            _ => false,
        },
    }
}

/// A run of PostgreSQL's operator characters at `start`, as tokens: the `?` in it a
/// placeholder or an operator. Where it ends.
fn pg_ops(s: &str, start: usize, out: &mut Vec<Tok>) -> usize {
    let b = s.as_bytes();
    let mut j = start;
    while j < b.len() && pg_op(b[j]) {
        // A comment ends an operator (PostgreSQL's rule).
        if j > start && ((b[j] == b'-' && b.get(j + 1) == Some(&b'-')) || (b[j] == b'/' && b.get(j + 1) == Some(&b'*'))) {
            break;
        }
        j += 1;
    }
    let mut k = start;
    let mut end = j;
    while k < j {
        let Some(p) = b[k..j].iter().position(|&c| c == b'?') else {
            out.push(Tok { kind: Kind::Op, start: k, end: j });
            break;
        };
        let q = k + p;
        // `@?`: jsonpath's operator.
        if p == 1 && b[k] == b'@' {
            out.push(Tok { kind: Kind::Op, start: k, end: q + 1 });
            k = q + 1;
            continue;
        }
        if p > 0 {
            // `=?`, `||?`: an operator, then a value.
            out.push(Tok { kind: Kind::Op, start: k, end: q });
        } else if value_before(s, out) {
            // `data ? 'k'`, `data ?| array[...]`, `a ?|| b`: one operator.
            out.push(Tok { kind: Kind::Op, start: q, end: j });
            break;
        }
        // A placeholder (`?1` numbered); `?||` is one and `||`.
        let mut kind = Kind::Param(Mark::Question);
        let mut e = q + 1;
        if e == j {
            let (n, d) = digits(b, e);
            if d > e {
                kind = n.map_or(Kind::Op, |n| Kind::Param(Mark::Numbered(n)));
                e = d;
                end = d;
            }
        }
        out.push(Tok { kind, start: q, end: e });
        k = q + 1;
    }
    end
}

/// The tokens, and how many block comments the text leaves open at its end.
pub(crate) fn lex(d: Dialect, s: &str) -> (Vec<Tok>, usize) {
    let b = s.as_bytes();
    let n = b.len();
    let mut out: Vec<Tok> = Vec::with_capacity(n / 4 + 2);
    let mut i = 0;
    // PostgreSQL: inside `[...]`, where `a[lo:hi]` is a slice, not a name.
    let mut brackets = 0usize;
    // MySQL: inside `/*! ... */`, whose text it runs.
    let mut hint = false;
    let mut open = 0;
    let (pg, my, lite) = (d == Dialect::Postgres, d == Dialect::Mysql, d == Dialect::Sqlite);
    while i < n {
        let c = b[i];
        let start = i;
        // SQLite's parameter here, read once (`sqlite_var_end`).
        let var = if lite && matches!(c, b':' | b'@' | b'#' | b'$') { sqlite_var_end(b, i) } else { None };
        let kind = match c {
            b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c => {
                i += 1;
                continue;
            }
            b'-' if b.get(i + 1) == Some(&b'-') && (!my || b.get(i + 2).map_or(true, |c| c.is_ascii_whitespace() || c.is_ascii_control())) => {
                i = line_end(b, i, pg);
                continue;
            }
            b'#' if my => {
                i = line_end(b, i, false);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                // MySQL's `/*! ... */` and MariaDB's `/*M! ... */` (found in review).
                let runs = if b.get(i + 2) == Some(&b'!') { Some(3) } else if b.get(i + 2) == Some(&b'M') && b.get(i + 3) == Some(&b'!') { Some(4) } else { None };
                if let (true, Some(skip)) = (my, runs) {
                    i += skip;
                    while i < n && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    hint = true;
                } else {
                    (i, open) = comment_end(b, i, pg);
                }
                continue;
            }
            b'*' if hint && b.get(i + 1) == Some(&b'/') => {
                hint = false;
                i += 2;
                continue;
            }
            b'\'' => {
                i = quote_end(b, i, b'\'', my);
                Kind::Str
            }
            b'"' if my => {
                i = quote_end(b, i, b'"', true);
                Kind::Str
            }
            b'"' => {
                i = quote_end(b, i, b'"', false);
                Kind::Quoted
            }
            b'`' if !pg => {
                i = quote_end(b, i, b'`', false);
                Kind::Quoted
            }
            b'[' if d == Dialect::Sqlite => {
                i = b[i..].iter().position(|&c| c == b']').map_or(n, |k| i + k + 1);
                Kind::Quoted
            }
            b'[' => {
                brackets += 1;
                i += 1;
                Kind::OpenBracket
            }
            b']' => {
                brackets = brackets.saturating_sub(1);
                i += 1;
                Kind::CloseBracket
            }
            b'(' => {
                i += 1;
                Kind::Open
            }
            b')' => {
                i += 1;
                Kind::Close
            }
            b',' => {
                i += 1;
                Kind::Comma
            }
            b';' => {
                i += 1;
                Kind::Semi
            }
            b'.' if !b.get(i + 1).map_or(false, u8::is_ascii_digit) => {
                i += 1;
                Kind::Dot
            }
            // SQLite's parameters, as its tokenizer reads them (`sqlite_var_end`): `:a(x');commit`
            // is one, whose `'` this reading took for a string's start, and the `commit` after it
            // for none of the statement's: a kit's migration ended Quillo's transaction around it
            // (FEEDBACK83.md, Q-1300, found by the live review of b3a2998; branch feedback82-85).
            b':' | b'@' | b'#' | b'$' if var.is_some() => {
                i = var.unwrap_or(i + 1);
                Kind::Param(Mark::Named)
            }
            b':' if b.get(i + 1) == Some(&b':') => {
                i += 2;
                Kind::Cast
            }
            // A name (SQLite's above). In PostgreSQL's brackets, after a value it is a slice's
            // bound (`a[lo:hi]`), else a name (`array[:a, :b]`; found in review).
            b':' if b.get(i + 1).map_or(false, |&c| ident_start(c)) && !(pg && brackets > 0 && value_ends(&out)) =>
            {
                i = ident_end(b, i + 1);
                Kind::Param(Mark::Named)
            }
            b'?' if !pg => {
                let (num, e) = digits(b, i + 1);
                i = e;
                match (num, e > start + 1) {
                    (_, false) => Kind::Param(Mark::Question),
                    (Some(n), true) => Kind::Param(Mark::Numbered(n)),
                    (None, true) => Kind::Op,
                }
            }
            b'@' if my => {
                i += 1;
                if b.get(i) == Some(&b'@') {
                    i += 1;
                }
                match b.get(i) {
                    Some(&q @ (b'\'' | b'"' | b'`')) => i = quote_end(b, i, q, q != b'`'),
                    _ => {
                        while i < n && (ident(b[i]) || b[i] == b'.') {
                            i += 1;
                        }
                    }
                }
                Kind::Var
            }
            b'$' if pg && b.get(i + 1).map_or(false, u8::is_ascii_digit) => {
                let (num, e) = digits(b, i + 1);
                i = e;
                num.map_or(Kind::Op, |n| Kind::Param(Mark::Dollar(n)))
            }
            b'$' if pg => match dollar_quote_end(s, i) {
                Some(e) => {
                    i = e;
                    Kind::Str
                }
                None => {
                    i += 1;
                    Kind::Op
                }
            },
            c if c.is_ascii_digit() || c == b'.' => {
                i = number_end(b, i);
                Kind::Num
            }
            c if ident_start(c) || (c == b'$' && my) => {
                let w = ident_end(b, i);
                let one = (w == i + 1).then(|| c | 0x20);
                if pg && one == Some(b'u') && b.get(w) == Some(&b'&') && matches!(b.get(w + 1), Some(b'\'' | b'"')) {
                    // U&'...', U&"..."
                    let q = b[w + 1];
                    i = quote_end(b, w + 1, q, false);
                    if q == b'\'' {
                        Kind::Str
                    } else {
                        Kind::Quoted
                    }
                } else if b.get(w) == Some(&b'\'') && matches!(one, Some(b'b' | b'x' | b'n')) || (pg && one == Some(b'e') && b.get(w) == Some(&b'\'')) {
                    // E'...' (with escapes), B'...', X'...', N'...'
                    i = quote_end(b, w, b'\'', my || one == Some(b'e'));
                    Kind::Str
                } else {
                    i = w;
                    Kind::Word
                }
            }
            c if pg && pg_op(c) => {
                i = pg_ops(s, i, &mut out);
                continue;
            }
            _ => {
                // One character (the rest of a UTF-8 one is a name's: see `ident`).
                i += 1;
                Kind::Op
            }
        };
        out.push(Tok { kind, start, end: i.min(n) });
    }
    (out, open)
}

// ---- statements -------------------------------------------------------------------------

/// Whether the statement at token `i` makes a routine whose body holds statements: `create
/// [or replace] function` or `procedure` (PostgreSQL's `begin atomic`, MySQL's `begin`),
/// a trigger on MySQL and SQLite, an event on MySQL, MariaDB's `begin not atomic`.
fn routine_at(d: Dialect, s: &str, toks: &[Tok], i: usize) -> bool {
    let word = |k: usize| toks.get(k).filter(|t| t.kind == Kind::Word).map(|t| &s[t.start..t.end]);
    let is = |k: usize, w: &str| word(k).map_or(false, |x| x.eq_ignore_ascii_case(w));
    if d == Dialect::Mysql && is(i, "begin") && is(i + 1, "not") && is(i + 2, "atomic") {
        return true;
    }
    if !is(i, "create") {
        return false;
    }
    // Past `or replace`, `temp`, `definer = 'u'@'h'`, `aggregate`, `constraint`, ...
    for k in i + 1..(i + 16).min(toks.len()) {
        if toks[k].kind == Kind::Semi {
            return false;
        }
        let Some(w) = word(k) else { continue };
        let w = w.to_ascii_lowercase();
        match w.as_str() {
            "function" | "procedure" => return true,
            // PostgreSQL's names a function; MySQL's and SQLite's have a body.
            "trigger" => return d != Dialect::Postgres,
            "event" => return d == Dialect::Mysql,
            "table" | "view" | "index" | "sequence" | "schema" | "database" | "type" | "role" | "user" | "extension" | "domain"
            | "materialized" | "policy" | "rule" | "server" | "tablespace" | "publication" | "subscription" | "cast" | "operator"
            | "transform" | "collation" | "conversion" | "language" | "foreign" | "statistics" => return false,
            _ => {}
        }
    }
    false
}

fn split(d: Dialect, s: &str, toks: &[Tok]) -> Vec<Span> {
    let word = |k: usize| toks.get(k).filter(|t| t.kind == Kind::Word).map(|t| &s[t.start..t.end]);
    let is = |k: usize, w: &str| word(k).map_or(false, |x| x.eq_ignore_ascii_case(w));
    let mut out = Vec::new();
    let (mut from, mut depth, mut body) = (0, 0usize, 0usize);
    let mut routine: Option<bool> = None;
    let mut i = 0;
    while i < toks.len() {
        if routine.is_none() {
            routine = Some(routine_at(d, s, toks, i));
        }
        match toks[i].kind {
            Kind::Open => depth += 1,
            Kind::Close => depth = depth.saturating_sub(1),
            Kind::Semi if depth == 0 && body == 0 => {
                if i > from {
                    out.push(Span { from, to: i, routine: routine == Some(true) });
                }
                from = i + 1;
                routine = None;
            }
            // A body's blocks, as psql counts them: `begin` opens one, `case` too inside one,
            // `end` closes one. MySQL's `end if`, `end loop`, `end while`, `end repeat` and
            // MariaDB's `end for` close what was not counted, and `end case` a `case`.
            Kind::Word if depth == 0 && routine == Some(true) => {
                // PostgreSQL's body is `begin atomic`: a `begin` of the header's (a type's name)
                // took the statement after the routine into it, unread (the review of Q-1060's
                // first fix; branch feedback86-89).
                if is(i, "begin") && (d != Dialect::Postgres || is(i + 1, "atomic")) {
                    body += 1;
                } else if is(i, "case") {
                    if body > 0 {
                        body += 1;
                    }
                } else if is(i, "end") {
                    if d == Dialect::Mysql && ["if", "loop", "while", "repeat", "for"].iter().any(|w| is(i + 1, w)) {
                        i += 1;
                    } else {
                        if d == Dialect::Mysql && is(i + 1, "case") {
                            i += 1;
                        }
                        body = body.saturating_sub(1);
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    if from < toks.len() {
        out.push(Span { from, to: toks.len(), routine: routine == Some(true) });
    }
    out
}

// ---- reading --------------------------------------------------------------------------------

/// A text's tokens and statements while it is read; what is kept is drawn from it (`Scan`).
struct Reader<'a> {
    d: Dialect,
    sql: &'a str,
    toks: Vec<Tok>,
    spans: Vec<Span>,
    /// Comments the text leaves open at its end.
    open: usize,
}

/// Function-like words that are no function: SQL's own, before a `(`.
const NOT_CALLS: &[&str] = &[
    "in", "values", "exists", "any", "all", "some", "over", "filter", "using", "on", "as", "and", "or", "not", "into", "from",
    "join", "where", "conflict", "references", "key", "primary", "unique", "check", "default", "constraint", "partition", "window",
    "array", "row", "cast", "case", "when", "then", "else", "select", "with", "lateral", "returning", "by", "is", "like",
    "between", "set", "rollup", "cube", "within", "group", "table", "index", "type", "do", "return", "execute", "perform", "if",
];

impl<'a> Reader<'a> {
    fn new(d: Dialect, sql: &'a str) -> Reader<'a> {
        let (toks, open) = lex(d, sql);
        let spans = split(d, sql, &toks);
        Reader { d, sql, toks, spans, open }
    }

    fn text(&self, i: usize) -> &'a str {
        let t = self.toks[i];
        &self.sql[t.start..t.end]
    }

    /// Token `i`, if it is the word `w` (in any case).
    fn is_word(&self, i: usize, w: &str) -> bool {
        self.toks.get(i).map_or(false, |t| t.kind == Kind::Word && self.sql[t.start..t.end].eq_ignore_ascii_case(w))
    }

    fn kind(&self, i: usize) -> Option<Kind> {
        self.toks.get(i).map(|t| t.kind)
    }

    /// A statement's first two words, as ranges of the text ((0, 0) for none).
    fn head(&self, sp: &Span) -> [(usize, usize); 2] {
        let w = |k: usize| if k < sp.to && self.toks[k].kind == Kind::Word { (self.toks[k].start, self.toks[k].end) } else { (0, 0) };
        [w(sp.from), w(sp.from + 1)]
    }

    fn head_text(&self, sp: &Span) -> (&'a str, &'a str) {
        let [a, b] = self.head(sp);
        (&self.sql[a.0..a.1], &self.sql[b.0..b.1])
    }

    /// The placeholders, in order: their token and the value (from 1) each takes, numbered as
    /// SQLite numbers them. A query that numbers its own (`$1`) keeps only those, its `?`
    /// jsonb's.
    fn marks(&self) -> (Vec<(usize, usize)>, usize, Vec<Option<(usize, usize)>>, bool) {
        let mut found: Vec<usize> = Vec::new();
        for sp in self.spans.iter().filter(|sp| !sp.routine) {
            found.extend((sp.from..sp.to).filter(|&i| matches!(self.toks[i].kind, Kind::Param(_))));
        }
        let numbered = found.iter().any(|&i| matches!(self.toks[i].kind, Kind::Param(Mark::Dollar(_))));
        if numbered {
            found.retain(|&i| matches!(self.toks[i].kind, Kind::Param(Mark::Dollar(_))));
        }
        let mut largest = 0;
        let mut seen: Vec<(&str, usize)> = Vec::new();
        let mut names: Vec<Option<(usize, usize)>> = Vec::new();
        let mut marks = Vec::with_capacity(found.len());
        for &i in &found {
            let t = self.toks[i];
            let slot = match t.kind {
                Kind::Param(Mark::Question) => largest + 1,
                Kind::Param(Mark::Numbered(n) | Mark::Dollar(n)) => n,
                _ => {
                    let name = &self.sql[t.start..t.end];
                    match seen.iter().find(|(x, _)| *x == name) {
                        Some((_, slot)) => *slot,
                        None => {
                            seen.push((name, largest + 1));
                            names.resize(largest + 1, None);
                            names[largest] = Some((t.start, t.end));
                            largest + 1
                        }
                    }
                }
            };
            largest = largest.max(slot);
            marks.push((i, slot));
        }
        names.resize(largest, None);
        (marks, largest, names, numbered)
    }

    fn controls_tx(&self, sp: &Span) -> bool {
        let (a, b) = self.head_text(sp);
        // MariaDB's `begin not atomic ... end` is a block of statements.
        if self.d == Dialect::Mysql && a.eq_ignore_ascii_case("begin") && b.eq_ignore_ascii_case("not") {
            return false;
        }
        ["begin", "commit", "end", "rollback", "savepoint", "release", "abort"].iter().any(|w| a.eq_ignore_ascii_case(w))
            || (a.eq_ignore_ascii_case("start") && b.eq_ignore_ascii_case("transaction"))
    }

    /// A name as PostgreSQL reads it: a word folded to lower case; a quoted name as written,
    /// its `""` one `"`, and `U&"..."`'s escapes decoded (`U&"set\005fconfig"`; found in review).
    fn name(&self, i: usize) -> Option<String> {
        let t = self.text(i);
        match self.toks[i].kind {
            Kind::Word => Some(t.to_ascii_lowercase()),
            Kind::Quoted => {
                let unicode = t.get(..3).map_or(false, |p| p.eq_ignore_ascii_case("u&\""));
                let rest = if unicode { &t[3..] } else { t.strip_prefix('"')? };
                // One never closed ends with the text.
                let inner = rest.strip_suffix('"').unwrap_or(rest).replace("\"\"", "\"");
                // `UESCAPE '!'` after it names another escape character (the review of Q-1060's
                // first fix; branch feedback86-89).
                let esc = (unicode && self.is_word(i + 1, "uescape") && self.kind(i + 2) == Some(Kind::Str))
                    .then(|| str_body(self.text(i + 2)))
                    .and_then(|b| {
                        let mut c = b.chars();
                        c.next().filter(|_| c.next().is_none())
                    })
                    .unwrap_or('\\');
                Some(if unicode { unicode_escapes(&inner, esc) } else { inner })
            }
            _ => None,
        }
    }

    /// Whether, on PostgreSQL, tokens `from..to` change the session past their transaction:
    /// a statement, or the text of a `do` block (`depth` deep), where statements also start
    /// after `begin`, `then`, `else` and `loop`. A `set_config` whose third value is given notes
    /// its placeholder's token in `given`.
    fn lasts(&self, from: usize, to: usize, given: &mut Vec<usize>, depth: usize) -> bool {
        let is = |k: usize, w: &str| k < to && self.is_word(k, w);
        let any = |k: usize, ws: &[&str]| ws.iter().any(|w| is(k, w));
        for k in from..to {
            let starts = k == from || (depth > 0 && (self.kind(k - 1) == Some(Kind::Semi) || any(k - 1, &["begin", "then", "else", "loop"])));
            let lasting = starts
                && if is(k, "set") {
                    !any(k + 1, &["local", "transaction", "constraints"])
                } else if is(k, "create") {
                    // `create temp`, `create local temporary`, `create or replace temp view`.
                    (k + 1..(k + 6).min(to)).any(|j| any(j, &["temp", "temporary"]))
                } else if is(k, "declare") {
                    (k..to).any(|j| is(j, "with") && is(j + 1, "hold"))
                } else if is(k, "do") && depth < 2 {
                    // What the block runs, read as statements.
                    (k + 1..to).find(|&j| self.toks[j].kind == Kind::Str).map_or(false, |j| self.body_lasts(self.text(j), depth))
                } else {
                    any(k, &["listen", "load"])
                };
            if lasting {
                return true;
            }
            // SQL a `do` block makes from a string written out: read too.
            if depth > 0 && depth < 4 && is(k, "execute") && self.kind(k + 1) == Some(Kind::Str) && self.body_lasts(self.text(k + 1), depth) {
                return true;
            }
            let Some(name) = self.name(k) else { continue };
            let called = self.kind(k + 1) == Some(Kind::Open);
            // A temporary table by its schema's name (`create table pg_temp.x`; found in review).
            if name == "pg_temp" && self.kind(k + 1) == Some(Kind::Dot) {
                return true;
            }
            if name == "into" && any(k + 1, &["temp", "temporary"]) {
                return true;
            }
            // `update pg_settings set setting = ...` is `set`, for the session, as PostgreSQL
            // defines it (FEEDBACK75.md, Q-1060; branch feedback75).
            if name == "pg_settings" && self.updated(k, from) {
                return true;
            }
            if called && matches!(name.as_str(), "pg_advisory_lock" | "pg_advisory_lock_shared" | "pg_try_advisory_lock" | "pg_try_advisory_lock_shared") {
                return true;
            }
            if called && name == "set_config" {
                match self.set_config_ends(k + 1, to) {
                    Ends::WithTransaction => {}
                    Ends::AsGiven(p) if depth == 0 => given.push(p),
                    _ => return true,
                }
            }
        }
        false
    }

    /// Whether the table named at token `k` is the one an `update` changes: `update t`, `update
    /// only t`, `update pg_catalog.t`; never before `from`, the statement's start.
    fn updated(&self, k: usize, from: usize) -> bool {
        let mut j = k;
        if j >= from + 2 && self.kind(j - 1) == Some(Kind::Dot) && self.name(j - 2).as_deref() == Some("pg_catalog") {
            j -= 2;
        }
        if j > from && self.is_word(j - 1, "only") {
            j -= 1;
        }
        j > from && self.is_word(j - 1, "update")
    }

    /// Whether a string's text, read as PostgreSQL statements, changes the session.
    fn body_lasts(&self, quoted: &str, depth: usize) -> bool {
        let text = str_body(quoted);
        let body = Reader::new(Dialect::Postgres, &text);
        let mut inner = Vec::new();
        body.spans.iter().any(|sp| body.lasts(sp.from, sp.to, &mut inner, depth + 1)) || !inner.is_empty()
    }

    /// When what `set_config(...)`, its `(` at token `open`, sets ends: with the transaction
    /// when its third argument is the word `true`; as given, for a placeholder; else with the
    /// session (`false`, `'false'`, anything else).
    fn set_config_ends(&self, open: usize, to: usize) -> Ends {
        let (mut depth, mut arg, mut third) = (0usize, 0usize, Vec::new());
        for k in open + 1..to {
            match self.toks[k].kind {
                Kind::Open => depth += 1,
                Kind::Close if depth == 0 => break,
                Kind::Close => depth -= 1,
                Kind::Comma if depth == 0 => {
                    arg += 1;
                    continue;
                }
                _ => {}
            }
            if arg == 2 {
                third.push(k);
            }
        }
        match third.as_slice() {
            [k] if self.is_word(*k, "true") => Ends::WithTransaction,
            [k] if matches!(self.toks[*k].kind, Kind::Param(_)) => Ends::AsGiven(*k),
            _ => Ends::WithSession,
        }
    }

    /// Whether MySQL commits the transaction around a statement by itself before it runs (a
    /// schema's change, `truncate`, `lock tables`, a user's or a grant's...). A temporary
    /// table's `create` and `drop` do not, nor MariaDB's `analyze select ...`.
    fn commits(&self, sp: &Span) -> bool {
        let (a, b) = self.head_text(sp);
        // No such word is longer than `uninstall`.
        if a.len() > 9 {
            return false;
        }
        let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
        let table_soon = || (sp.from + 1..(sp.from + 4).min(sp.to)).any(|k| self.is_word(k, "table") || self.is_word(k, "tables"));
        match a.as_str() {
            "alter" | "rename" | "truncate" | "grant" | "revoke" | "install" | "uninstall" | "flush" | "cache" | "lock" | "unlock" | "stop"
            | "change" => true,
            "optimize" | "repair" | "analyze" => table_soon(),
            "create" | "drop" => !(sp.from + 1..(sp.from + 5).min(sp.to)).any(|k| self.is_word(k, "temporary")),
            "load" => b == "index",
            "check" => b == "table",
            "reset" => b != "persist",
            "start" => b != "transaction",
            "set" => b == "password",
            _ => false,
        }
    }

    /// The placeholder at token `t`, if it is alone in the parentheses of an `in`: `in (?)`,
    /// `not in (:ids)`. Where the phrase starts and ends in the text, and whether it is `not in`
    /// (FEEDBACK114.md, Q-1814; branch feedback114).
    fn in_list(&self, t: usize) -> Option<(usize, usize, bool)> {
        if t < 2 || !matches!(self.kind(t), Some(Kind::Param(Mark::Question | Mark::Named))) {
            return None;
        }
        if self.kind(t - 1) != Some(Kind::Open) || self.kind(t + 1) != Some(Kind::Close) || !self.is_word(t - 2, "in") {
            return None;
        }
        let not = t >= 3 && self.is_word(t - 3, "not");
        Some((self.toks[if not { t - 3 } else { t - 2 }].start, self.toks[t + 1].end, not))
    }

    /// Whether PostgreSQL takes the value of the placeholder at token `t` as an array: in
    /// `any(?)`, `all(?)`, `unnest(?)`, `cardinality(?)`, or cast to one (`?::int[]`, `cast(?
    /// as text[])`).
    fn takes_an_array(&self, t: usize) -> bool {
        let call = |name: &str| t >= 2 && self.kind(t - 1) == Some(Kind::Open) && self.is_word(t - 2, name);
        if ["any", "all", "some", "unnest", "cardinality", "array_length"].iter().any(|f| call(f)) {
            return true;
        }
        // Past the type's name (`character varying(10)`, `public."T"`): `[`.
        let array_after = |mut k: usize| {
            while let Some(kind) = self.kind(k) {
                match kind {
                    Kind::Word | Kind::Quoted | Kind::Dot => k += 1,
                    Kind::Open => {
                        while self.kind(k).map_or(false, |x| x != Kind::Close) {
                            k += 1;
                        }
                        k += 1;
                    }
                    _ => break,
                }
            }
            self.kind(k) == Some(Kind::OpenBracket)
        };
        (self.kind(t + 1) == Some(Kind::Cast) && array_after(t + 2)) || (call("cast") && self.is_word(t + 1, "as") && array_after(t + 2))
    }

    /// Whether the SQL only reads, wherever it runs, so a read replica can answer it: one
    /// statement, a `select`, `with`, `values`, `table` or `show`, that writes no table, puts
    /// nothing `into` a table or a variable, locks no row (`for update`, `for share`, `lock in
    /// share mode`), takes no sequence's next value (`next value for`) and calls none of the
    /// databases' own functions that write or keep something in the session (`nextval`,
    /// `pg_advisory_lock`, `get_lock`...). A `select nextval('s')` went to the replica, which
    /// refused it, and took the replica out of use for ten seconds (FEEDBACK55.md, Q-750; branch
    /// feedback55). A function of the program's own is looked up where it is known
    /// (`db::reader`).
    fn reads_only(&self, tables: &crate::sqlinfo::Tables) -> bool {
        let [sp] = self.spans.as_slice() else { return false };
        let first = self.head_text(sp).0;
        if !["select", "with", "values", "table", "show"].iter().any(|w| first.eq_ignore_ascii_case(w)) || !tables.writes.is_empty() {
            return false;
        }
        let is = |k: usize, w: &str| self.is_word(k, w);
        !(sp.from..sp.to).any(|k| {
            (is(k, "for") && (is(k + 1, "update") || is(k + 1, "share") || (is(k + 1, "no") && is(k + 2, "key")) || (is(k + 1, "key") && is(k + 2, "share"))))
                || (is(k, "lock") && is(k + 1, "in") && is(k + 2, "share"))
                || is(k, "into")
                || (is(k, "next") && is(k + 1, "value") && is(k + 2, "for"))
                || (self.kind(k + 1) == Some(Kind::Open) && self.name(k).map_or(false, |n| writes_when_called(&n)))
        })
    }

    /// For each token, the `(` it is in, within its statement, and how many commas of those
    /// parentheses are before it (the item it is, from 0): `None` outside any. Read once for a
    /// statement, where `assigned_at` and `column_at` each walked back to the `(` for every
    /// placeholder: 65,535 of them in one `in (...)`, which a list given to `in (?)` now writes,
    /// took 3.7 seconds to read (FEEDBACK114.md, Q-1814; branch feedback114).
    fn inside(&self) -> Vec<Option<(u32, u32)>> {
        let mut out = vec![None; self.toks.len()];
        let mut open: Vec<(u32, u32)> = Vec::new();
        for sp in &self.spans {
            open.clear();
            for j in sp.from..sp.to {
                out[j] = open.last().copied();
                match self.toks[j].kind {
                    Kind::Open => open.push((j as u32, 0)),
                    Kind::Close => {
                        open.pop();
                    }
                    Kind::Comma => {
                        if let Some(o) = open.last_mut() {
                            o.1 += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// Whether the placeholder at token `t` is a column's value as written: an item of an
    /// `insert`'s `values (...)`, or the whole right side of `set col = ?` (in an `update`, an
    /// upsert's `do update set`), a cast after it or not. Elsewhere (a function's argument, a
    /// comparison) it is a value of an expression (FEEDBACK55.md, Q-733; branch feedback55).
    fn assigned_at(&self, t: usize, inside: &[Option<(u32, u32)>]) -> bool {
        let Some(sp) = self.spans.iter().find(|sp| sp.from <= t && t < sp.to) else { return false };
        // After it, past a cast (`::jsonb`, `::varchar(10)[]`): where the item ends.
        let mut k = t + 1;
        if self.kind(k) == Some(Kind::Cast) {
            k += 1;
            while matches!(self.kind(k), Some(Kind::Word | Kind::Quoted | Kind::Dot)) {
                k += 1;
            }
            if self.kind(k) == Some(Kind::Open) {
                while k < sp.to && self.kind(k) != Some(Kind::Close) {
                    k += 1;
                }
                k += 1;
            }
            while self.kind(k) == Some(Kind::OpenBracket) && self.kind(k + 1) == Some(Kind::CloseBracket) {
                k += 2;
            }
        }
        if !(k >= sp.to || matches!(self.kind(k), Some(Kind::Comma | Kind::Close | Kind::Word))) || t == sp.from {
            return false;
        }
        // The `(` it is in.
        let open = inside[t].map(|(o, _)| o as usize);
        let before = self.toks[t - 1].kind;
        match open {
            // `set col = ?`, `set a = 1, col = ?`.
            None => {
                t >= sp.from + 3
                    && before == Kind::Op
                    && self.text(t - 1) == "="
                    && matches!(self.kind(t - 2), Some(Kind::Word | Kind::Quoted))
                    && (self.is_word(t - 3, "set") || (self.kind(t - 3) == Some(Kind::Comma) && (sp.from..t).any(|j| self.is_word(j, "set"))))
            }
            // An item of `values (...)`, the first row's or another's.
            Some(o) => {
                let head = self.is_word(sp.from, "insert") || self.is_word(sp.from, "replace") || self.is_word(sp.from, "with");
                let tuple = o > sp.from && (self.is_word(o - 1, "values") || (self.kind(o - 1) == Some(Kind::Comma) && o >= 2 && self.kind(o - 2) == Some(Kind::Close)));
                head && tuple && matches!(before, Kind::Open | Kind::Comma) && self.kind(k) != Some(Kind::Word)
            }
        }
    }

    /// MySQL: the column the placeholder at token `t` is given to or compared with, as written
    /// beside it: `insert into t (a, b) values (?, ?)`, `set a = ?`, `a = ?`, `? <> a`, `a in (?,
    /// ?)`. Without a column's type a value has none of its own (a BIT's digits, a FLOAT's
    /// range: FEEDBACK55.md, Q-741; found in review, branch feedback55).
    fn column_at(&self, t: usize, inside: &[Option<(u32, u32)>]) -> Option<Box<str>> {
        let sp = self.spans.iter().find(|sp| sp.from <= t && t < sp.to)?;
        // A name as MySQL writes it: a word, or in backticks.
        let col = |k: usize| {
            let t = self.text(k);
            // And as SQLite and PostgreSQL quote one, for what a failure says (`column_of`;
            // FEEDBACK108.md, Q-1661; branch feedback107-109): MySQL's are in backticks.
            let n = match self.kind(k) {
                Some(Kind::Quoted) if t.starts_with('"') => t[1..t.len().saturating_sub(1).max(1)].replace("\"\"", "\""),
                Some(Kind::Quoted) if t.starts_with('[') => t[1..t.len().saturating_sub(1).max(1)].to_string(),
                Some(Kind::Quoted) => t.trim_start_matches('`').trim_end_matches('`').replace("``", "`"),
                _ => t.to_string(),
            };
            Some(n.to_lowercase().into_boxed_str())
        };
        let named = |k: usize| matches!(self.kind(k), Some(Kind::Word | Kind::Quoted)) && !["and", "or", "not", "where", "set", "on", "when", "then", "else"].iter().any(|w| self.is_word(k, w));
        // An operator written next to the placeholder, of MySQL's one-character tokens: where it
        // starts (before) or ends (after), if it compares.
        let op = |from: usize, to: usize| ["=", "<>", "!=", "<", ">", "<=", ">=", "<=>"].contains(&&self.sql[self.toks[from].start..self.toks[to].end]);
        let mut b = t;
        while b > sp.from && self.kind(b - 1) == Some(Kind::Op) && (b == t || self.toks[b - 1].end == self.toks[b].start) {
            b -= 1;
        }
        // The whole operand: `a = ? + 1` compares no value of `a`'s with the placeholder's.
        if b < t && op(b, t - 1) && b > sp.from && named(b - 1) && self.kind(t + 1) != Some(Kind::Op) {
            return col(b - 1);
        }
        let mut a = t;
        while self.kind(a + 1) == Some(Kind::Op) && (a == t || self.toks[a].end == self.toks[a + 1].start) {
            a += 1;
        }
        if a > t && op(t + 1, a) && a + 1 < sp.to && named(a + 1) && (t == sp.from || self.kind(t - 1) != Some(Kind::Op)) && self.kind(a + 2) != Some(Kind::Op) {
            return col(a + 1);
        }
        // Inside parentheses: `a in (?, ?)`, or an insert's values by its column list.
        let (o, item) = inside[t].map(|(o, item)| (o as usize, item as usize))?;
        if !matches!(self.toks[t - 1].kind, Kind::Open | Kind::Comma) || !matches!(self.kind(t + 1), Some(Kind::Comma | Kind::Close)) {
            return None;
        }
        if o >= sp.from + 2 && self.is_word(o - 1, "in") && named(o - 2) {
            return col(o - 2);
        }
        if !(self.is_word(sp.from, "insert") || self.is_word(sp.from, "replace")) {
            return None;
        }
        let tuple = o > sp.from && (self.is_word(o - 1, "values") || self.is_word(o - 1, "value") || (self.kind(o - 1) == Some(Kind::Comma) && self.kind(o - 2) == Some(Kind::Close)));
        if !tuple {
            return None;
        }
        // The column list: the first `(` of the statement, before `values`.
        let list = (sp.from..o).find(|&j| self.kind(j) == Some(Kind::Open))?;
        let names: Vec<usize> = (list + 1..sp.to).take_while(|&j| self.kind(j) != Some(Kind::Close)).filter(|&j| matches!(self.kind(j), Some(Kind::Word | Kind::Quoted))).collect();
        (list < o).then(|| names.get(item).and_then(|&j| col(j))).flatten()
    }

    /// PostgreSQL: whether it changes what a kept statement may read (`alter`, `drop`, `create
    /// or replace`), and the tables, views and functions it names, in lower case (None: it may
    /// change any, as `drop ... cascade` and `alter schema` do). A new table, index or function
    /// changes none: `create table if not exists`, which Quillo's own tables run often, lets
    /// nothing go (FEEDBACK55.md, Q-745; found in review, branch feedback55).
    fn ddl(&self) -> Option<Option<Vec<Box<str>>>> {
        // What is named after the word; any other (`schema`, `owned`, `role`...): all.
        const OBJECTS: &[&str] = &["table", "view", "function", "procedure", "routine", "aggregate", "type", "domain", "sequence", "index", "trigger", "rule", "policy", "statistics"];
        let name = |k: usize| self.name(k).map(|n| n.to_lowercase().into_boxed_str());
        let mut names = Vec::new();
        let mut any = false;
        for sp in &self.spans {
            let (a, b) = self.head_text(sp);
            let mut k = sp.from + 1;
            if a.eq_ignore_ascii_case("create") && b.eq_ignore_ascii_case("or") && self.is_word(k + 1, "replace") {
                k += 2;
            } else if !a.eq_ignore_ascii_case("alter") && !a.eq_ignore_ascii_case("drop") {
                continue;
            }
            any = true;
            while ["materialized", "foreign", "temp", "temporary", "recursive", "trusted", "procedural", "unlogged"].iter().any(|w| self.is_word(k, w)) {
                k += 1;
            }
            let kind = self.toks.get(k).filter(|t| t.kind == Kind::Word).map(|t| self.sql[t.start..t.end].to_ascii_lowercase());
            if !kind.as_deref().map_or(false, |w| OBJECTS.contains(&w)) || (sp.from..sp.to).any(|j| self.is_word(j, "cascade")) {
                return Some(None);
            }
            k += 1;
            while ["if", "not", "exists", "only", "concurrently"].iter().any(|w| self.is_word(k, w)) {
                k += 1;
            }
            // `a`, `s.a`, `a, b` (a drop's list), `f(int)`.
            loop {
                let mut last = None;
                while matches!(self.kind(k), Some(Kind::Word | Kind::Quoted)) {
                    last = name(k);
                    k += 1;
                    if self.kind(k) != Some(Kind::Dot) {
                        break;
                    }
                    k += 1;
                }
                names.extend(last);
                if self.kind(k) == Some(Kind::Open) {
                    let mut depth = 0;
                    while k < sp.to {
                        match self.toks[k].kind {
                            Kind::Open => depth += 1,
                            Kind::Close => depth -= 1,
                            _ => {}
                        }
                        k += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                if self.kind(k) != Some(Kind::Comma) || k >= sp.to {
                    break;
                }
                k += 1;
            }
            // `alter table a rename to b`: b too.
            for j in sp.from..sp.to {
                if self.is_word(j, "rename") {
                    if let Some(to) = (j + 1..sp.to).find(|&t| self.is_word(t, "to")) {
                        names.extend(name(to + 1));
                    }
                }
            }
        }
        any.then_some(Some(names))
    }

    /// MySQL's `@name` variables (not `@@` the server's), as ranges of the text without the `@`
    /// (and the quotes of `@'name'`).
    fn vars(&self) -> Vec<(usize, usize)> {
        self.toks
            .iter()
            .filter(|t| t.kind == Kind::Var && !self.sql[t.start..t.end].starts_with("@@"))
            .map(|t| {
                let quoted = matches!(self.sql.as_bytes().get(t.start + 1), Some(b'\'' | b'"' | b'`'));
                if quoted && t.end >= t.start + 3 {
                    (t.start + 2, t.end - 1)
                } else {
                    (t.start + 1, t.end)
                }
            })
            .collect()
    }

    /// `insert ... values (?, ...)` with nothing after its values, as one statement, its only
    /// placeholders in that tuple: where its `values` starts, and how many `?` it has. Read from
    /// the tokens, where it was read from the text, which a string or a comment could mislead.
    fn tuple(&self) -> Option<(usize, usize)> {
        let [sp] = self.spans.as_slice() else { return None };
        if !self.is_word(sp.from, "insert") || sp.to < sp.from + 3 || self.kind(sp.to - 1) != Some(Kind::Close) {
            return None;
        }
        let at = (sp.from..sp.to).rev().find(|&k| self.is_word(k, "values"))?;
        if self.kind(at + 1) != Some(Kind::Open) {
            return None;
        }
        // `(?, ?, ...)`, its `)` the statement's last token.
        let mut n = 0;
        for (j, k) in (at + 2..sp.to - 1).enumerate() {
            let want = if j % 2 == 0 { Kind::Param(Mark::Question) } else { Kind::Comma };
            if self.toks[k].kind != want {
                return None;
            }
            n += (j % 2 == 0) as usize;
        }
        let before = (sp.from..at).any(|k| matches!(self.toks[k].kind, Kind::Param(_)));
        (n > 0 && (sp.to - at - 3) % 2 == 1 && !before).then(|| (self.toks[at].start, n))
    }

    /// SQLite: the columns a `create table` or an `alter table ... add` gives `money`, `decimal`,
    /// `numeric(p, s)` or `dec`, which it keeps with NUMERIC affinity, as (table, column, type):
    /// read from the tokens, where comments and strings are none (FEEDBACK50.md, Q-628).
    fn lossy(&self) -> Vec<(Box<str>, Box<str>, Box<str>)> {
        let unquote = |t: &str| t.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']')).into();
        // A name, `schema.name` too, at `k`: as written, and where it ends.
        let name_at = |mut k: usize| -> Option<(Box<str>, usize)> {
            let from = k;
            while matches!(self.kind(k), Some(Kind::Word | Kind::Quoted)) {
                k += 1;
                if self.kind(k) != Some(Kind::Dot) {
                    break;
                }
                k += 1;
            }
            (k > from).then(|| (unquote(&self.sql[self.toks[from].start..self.toks[k - 1].end]), k))
        };
        let lossy_type = |k: usize| -> Option<Box<str>> {
            // No token there: the text ends at the column's name (`create table t (a`), and
            // reading its type one token on stopped the process, `quillo check` and a running
            // program alike (no FEEDBACK report: found by the Fuzz run of 2026-12-09 on main,
            // target `check`; branch fuzz-lossy-type).
            self.toks.get(k)?;
            let w = self.text(k).to_ascii_lowercase();
            let open = self.kind(k + 1) == Some(Kind::Open);
            (self.kind(k) == Some(Kind::Word) && (w.starts_with("money") || w == "decimal" || w == "dec" || (w == "numeric" && open))).then(|| w.into())
        };
        let mut out = Vec::new();
        for sp in &self.spans {
            let mut k = sp.from;
            if self.is_word(k, "create") {
                k += 1;
                if self.is_word(k, "temp") || self.is_word(k, "temporary") {
                    k += 1;
                }
                if !self.is_word(k, "table") {
                    continue;
                }
                k += 1;
                if self.is_word(k, "if") && self.is_word(k + 1, "not") && self.is_word(k + 2, "exists") {
                    k += 3;
                }
                let Some((table, mut k)) = name_at(k) else { continue };
                if self.kind(k) != Some(Kind::Open) {
                    continue;
                }
                // Each column, after the table's `(` or a `,` directly inside it.
                let mut depth = 0;
                while k < sp.to {
                    match self.toks[k].kind {
                        Kind::Open => depth += 1,
                        Kind::Close => depth -= 1,
                        _ => {}
                    }
                    if depth == 1 && matches!(self.toks[k].kind, Kind::Open | Kind::Comma) {
                        if let Some((col, at)) = name_at(k + 1).filter(|(_, at)| *at == k + 2) {
                            if let Some(ty) = lossy_type(at) {
                                out.push((table.clone(), col, ty));
                            }
                        }
                    }
                    k += 1;
                }
            } else if self.is_word(k, "alter") && self.is_word(k + 1, "table") {
                let Some((table, k)) = name_at(k + 2) else { continue };
                if !self.is_word(k, "add") {
                    continue;
                }
                let k = if self.is_word(k + 1, "column") { k + 2 } else { k + 1 };
                if let Some((col, at)) = name_at(k).filter(|(_, at)| *at == k + 1) {
                    if let Some(ty) = lossy_type(at) {
                        out.push((table, col, ty));
                    }
                }
            }
        }
        out
    }
}

/// The databases' own functions that write, or keep something in the session a later statement
/// reads, which only the primary can run (see `Reader::reads_only`): PostgreSQL's sequences,
/// locks, settings, notices, large objects, transaction ids and WAL; MySQL's and MariaDB's
/// sequences and locks, and the session's last id and counts.
fn writes_when_called(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "nextval", "setval", "currval", "lastval", "set_config", "pg_notify", "setseed", "txid_current", "txid_current_if_assigned", "pg_switch_wal",
        "pg_reload_conf", "pg_rotate_logfile", "pg_terminate_backend", "pg_cancel_backend", "pg_promote", "pg_import_system_collations", "dblink_exec",
        "get_lock", "release_lock", "release_all_locks", "last_insert_id", "found_rows", "row_count",
    ];
    const STARTS: &[&str] = &["pg_advisory", "pg_try_advisory", "lo_", "pg_stat_reset", "pg_create_", "pg_drop_", "pg_replication_", "pg_logical_", "pg_current_", "pg_backup_", "pg_start_backup", "pg_stop_backup"];
    NAMES.contains(&name) || STARTS.iter().any(|p| name.starts_with(p))
}

/// PostgreSQL's own functions that run SQL from text (`query_to_xml('select ...', ...)`,
/// `ts_stat('select ...')`, `ts_rewrite(q, 'select ...')`), a cursor's (`cursor_to_xml`), or read
/// tables and views by name (`table_to_xml`, `schema_to_xml`, `database_to_xml`): a view's or the
/// text's `set_config(..., false)` changed the session that every request shares (FEEDBACK75.md,
/// Q-1060 and its review; branch feedback75).
fn runs_sql(name: &str) -> bool {
    // And those that run a type's input, named as text, on text: a domain's check (the review of
    // Q-1060's first fix; branch feedback86-89).
    const NAMES: &[&str] = &["ts_stat", "ts_rewrite", "pg_input_is_valid", "pg_input_error_info"];
    const STARTS: &[&str] = &["query_to_xml", "cursor_to_xml", "table_to_xml", "schema_to_xml", "database_to_xml"];
    NAMES.contains(&name) || STARTS.iter().any(|p| name.starts_with(p))
}

/// `U&"..."`'s text decoded: `\XXXX`, `\+XXXXXX` and `\\`.
fn unicode_escapes(t: &str, esc: char) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(at) = rest.find(esc) {
        out.push_str(&rest[..at]);
        rest = &rest[at + esc.len_utf8()..];
        let (digits, len) = if rest.starts_with('+') { (rest.get(1..7), 7) } else { (rest.get(..4), 4) };
        match digits.and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32) {
            Some(c) => {
                out.push(c);
                rest = &rest[len..];
            }
            None if rest.starts_with(esc) => {
                out.push(esc);
                rest = &rest[esc.len_utf8()..];
            }
            None => out.push(esc),
        }
    }
    out.push_str(rest);
    out
}

// ---- what is kept ---------------------------------------------------------------------------

impl Scan {
    fn new(d: Dialect, sql: &str) -> Scan {
        let r = Reader::new(d, sql);
        let (marks, count, names, numbered) = r.marks();
        let pg = d == Dialect::Postgres;
        let rewrite = |to: &dyn Fn(usize) -> String| {
            let mut out = String::with_capacity(sql.len() + 8);
            let mut at = 0;
            for &(i, slot) in &marks {
                let t = r.toks[i];
                out.push_str(&sql[at..t.start]);
                out.push_str(&to(slot));
                at = t.end;
            }
            out.push_str(&sql[at..]);
            out
        };
        let (mut native, mut order) = (None, None);
        match d {
            Dialect::Postgres if !numbered && !marks.is_empty() => native = Some(rewrite(&|slot| format!("${}", slot))),
            Dialect::Mysql if marks.iter().any(|&(i, _)| !matches!(r.toks[i].kind, Kind::Param(Mark::Question))) => {
                native = Some(rewrite(&|_| "?".to_string()));
                order = Some(marks.iter().map(|&(_, slot)| slot).collect::<Box<[usize]>>());
            }
            _ => {}
        }
        // A comment left open ends with the text, as on SQLite: PostgreSQL refuses it.
        if pg && r.open > 0 {
            let mut text = native.unwrap_or_else(|| sql.to_string());
            text.push_str(&"*/".repeat(r.open));
            native = Some(text);
        }
        // PostgreSQL: what changes the session, and what may where this cannot see.
        let (mut lasting, mut given, mut unseen, mut calls, mut defines) = (false, Vec::new(), false, Vec::<Box<str>>::new(), false);
        if pg {
            let mut at = Vec::new();
            // Making a function runs nothing of its body.
            lasting = r.spans.iter().filter(|sp| !sp.routine).any(|sp| r.lasts(sp.from, sp.to, &mut at, 0));
            given = at.iter().filter_map(|t| marks.iter().position(|(m, _)| m == t)).collect();
            if given.len() < at.len() {
                lasting = true;
            }
        }
        // The functions it calls, PostgreSQL's and MySQL's (whose own may write, which a replica
        // must not be asked: FEEDBACK55.md, Q-750; found in review, branch feedback55).
        if d != Dialect::Sqlite {
            for sp in &r.spans {
                let a = r.head_text(sp).0.to_ascii_lowercase();
                unseen |= pg && a == "do";
                defines |= matches!(a.as_str(), "create" | "drop" | "alter")
                    && (sp.from + 1..(sp.from + 5).min(sp.to)).any(|k| ["function", "procedure", "routine", "extension"].iter().any(|w| r.is_word(k, w)));
                if sp.routine {
                    continue;
                }
                for k in sp.from..sp.to {
                    if r.kind(k + 1) != Some(Kind::Open) {
                        continue;
                    }
                    // MySQL's names in any case are one.
                    let name = if pg { r.name(k) } else { r.name(k).map(|n| n.to_lowercase()) };
                    if let Some(mut n) = name {
                        // PostgreSQL keeps 63 bytes of a name (the review of Q-1060's first fix).
                        if pg && n.len() > 63 {
                            let mut cut = 63;
                            while !n.is_char_boundary(cut) {
                                cut -= 1;
                            }
                            n.truncate(cut);
                        }
                        // PostgreSQL's own functions that run SQL given as text or read tables and
                        // views by name: what they run is not read here, so they run isolated, as
                        // a `do` block does (FEEDBACK75.md, Q-1060; branch feedback75).
                        unseen |= pg && runs_sql(&n);
                        if !(r.toks[k].kind == Kind::Word && NOT_CALLS.contains(&n.as_str())) && !calls.iter().any(|c| **c == *n) {
                            calls.push(n.into_boxed_str());
                        }
                    }
                }
            }
        }
        let last_value = pg && calls.iter().any(|c| matches!(&**c, "lastval" | "currval" | "setseed"));
        let mut catalog = false;
        if pg {
            // A temporary one is the session's alone, and gone with it.
            let temp = |sp: &Span| (sp.from + 1..(sp.from + 4).min(sp.to)).any(|k| r.is_word(k, "temp") || r.is_word(k, "temporary"));
            catalog = unseen
                || r.spans.iter().any(|sp| match r.head_text(sp).0.to_ascii_lowercase().as_str() {
                    "create" => !temp(sp),
                    "alter" | "drop" => true,
                    _ => false,
                });
        }
        let tx_alone = r.spans.len() == 1 && r.controls_tx(&r.spans[0]);
        let tx_any = r.spans.iter().any(|sp| r.controls_tx(sp));
        let outside_tx = pg
            && (tx_any
                || r.spans.iter().any(|sp| {
                    let head = r.head_text(sp).0.to_ascii_lowercase();
                    let second = (sp.from + 1 < sp.to).then(|| r.name(sp.from + 1)).flatten().unwrap_or_default().to_ascii_lowercase();
                    matches!(head.as_str(), "vacuum" | "cluster" | "reindex" | "discard" | "checkpoint")
                        || (matches!(head.as_str(), "create" | "drop" | "alter") && matches!(second.as_str(), "database" | "tablespace" | "system" | "subscription"))
                        || (sp.from..sp.to).any(|k| r.is_word(k, "concurrently"))
                }));
        let prepares = r.spans.iter().any(|sp| r.head_text(sp).0.eq_ignore_ascii_case("prepare"));
        let commits = if d == Dialect::Mysql {
            r.spans.iter().find(|sp| r.commits(sp)).map(|sp| (r.toks[sp.from].start, r.toks[sp.to - 1].end))
        } else {
            None
        };
        let moves = d == Dialect::Mysql
            && r.spans.iter().any(|sp| {
                let (a, b) = r.head_text(sp);
                let is = |w: &str, x: &str| w.eq_ignore_ascii_case(x);
                is(a, "use") || is(a, "execute") || ((is(a, "drop") || is(a, "create")) && (is(b, "database") || is(b, "schema")))
            });
        let array_first = pg && marks.first().map_or(false, |&(t, _)| r.takes_an_array(t));
        // Not in a statement that numbers its own values (`$1`), whose places are PostgreSQL's.
        let lists: Vec<InList> = if numbered { Vec::new() } else { marks.iter().enumerate().filter_map(|(k, &(t, _))| r.in_list(t).map(|(from, to, not)| InList { mark: k, from, to, not })).collect() };
        let tables = crate::sqlinfo::tables_in(sql, &r.toks);
        let reads_only = r.reads_only(&tables);
        let vars = if d == Dialect::Mysql { r.vars() } else { Vec::new() };
        let tuple = r.tuple();
        let bars = d == Dialect::Mysql && r.toks.windows(2).any(|w| w[0].end == w[1].start && &sql[w[0].start..w[1].end] == "||");
        let ddl = if pg { r.ddl() } else { None };
        let inside = if d != Dialect::Sqlite && !marks.is_empty() { r.inside() } else { Vec::new() };
        let mut columns: Vec<Option<Box<str>>> = Vec::new();
        if d == Dialect::Mysql {
            columns.resize(count, None);
            for &(t, slot) in &marks {
                if slot >= 1 && slot <= count && columns[slot - 1].is_none() {
                    columns[slot - 1] = r.column_at(t, &inside);
                }
            }
        }
        let mut assigned = Vec::new();
        if pg {
            assigned.resize(count, false);
            for &(t, slot) in &marks {
                if slot >= 1 && slot <= count && r.assigned_at(t, &inside) {
                    assigned[slot - 1] = true;
                }
            }
        }
        let twice = d == Dialect::Mysql
            && r.spans.len() == 1
            && (r.is_word(r.spans[0].from, "replace")
                || (r.is_word(r.spans[0].from, "insert") && (r.spans[0].from..r.spans[0].to).any(|k| r.is_word(k, "duplicate") && r.is_word(k + 1, "key") && r.is_word(k + 2, "update"))));
        let sqlite_insert = if d == Dialect::Sqlite {
            r.spans.last().map_or(0, |sp| {
                if r.is_word(sp.from, "insert") || r.is_word(sp.from, "replace") {
                    if (sp.from + 1..sp.to.saturating_sub(1)).any(|k| r.is_word(k, "do") && r.is_word(k + 1, "update")) { 2 } else { 1 }
                } else {
                    0
                }
            })
        } else {
            0
        };
        let lossy = if d == Dialect::Sqlite && r.spans.iter().any(|sp| r.is_word(sp.from, "create") || r.is_word(sp.from, "alter")) { r.lossy() } else { Vec::new() };
        let stmts = r.spans.iter().map(|sp| Stmt { start: r.toks[sp.from].start, end: r.toks[sp.to - 1].end, routine: sp.routine, head: r.head(sp) }).collect();
        let marks = marks.iter().map(|&(i, slot)| (r.toks[i].start, r.toks[i].end, slot)).collect();
        Scan {
            sql: Arc::from(sql),
            dialect: d,
            stmts,
            marks,
            count,
            named: names.iter().any(Option::is_some),
            names,
            native: native.map(String::into_boxed_str),
            order,
            tx_alone,
            tx_any,
            prepares,
            lasting,
            given,
            unseen,
            calls,
            defines,
            commits,
            moves,
            array_first,
            lists,
            tables,
            reads_only,
            vars,
            tuple,
            lossy,
            twice,
            sqlite_insert,
            bars,
            assigned,
            ddl,
            columns,
            last_value,
            catalog,
            outside_tx,
        }
    }

    /// About what it holds, in bytes, for the cache's bound.
    fn size(&self) -> usize {
        256 + self.sql.len()
            + self.native.as_ref().map_or(0, |n| n.len())
            + self.marks.len() * 24
            + self.names.len() * 24
            + self.order.as_ref().map_or(0, |o| o.len() * 8)
            + self.stmts.len() * std::mem::size_of::<Stmt>()
            + self.calls.iter().map(|c| c.len() + 16).sum::<usize>()
            + self.tables.reads.iter().chain(&self.tables.writes).map(|t| t.len() + 24).sum::<usize>()
            + self.vars.len() * 16
            + self.assigned.len()
            + self.columns.iter().flatten().map(|c| c.len() + 24).sum::<usize>()
            + self.ddl.iter().flatten().flatten().map(|n| n.len() + 16).sum::<usize>()
            + self.lossy.iter().map(|(a, b, c)| a.len() + b.len() + c.len() + 48).sum::<usize>()
    }

    /// The SQL as the database takes it.
    pub fn native(&self) -> &str {
        self.native.as_deref().unwrap_or(&self.sql)
    }

    /// Whether a placeholder of this SQL is a list's whole (`in (?)`): see `with_lists`.
    #[inline]
    pub fn has_lists(&self) -> bool {
        !self.lists.is_empty()
    }

    /// A list given to a placeholder alone in `in (...)` is that list's items: the SQL with a
    /// placeholder for each item, and the values with the items in the list's place, as the
    /// program would have written them out; `None` where no such placeholder is given a list, and
    /// the call goes on as written. A list there was one value, its JSON text, which matches no
    /// row, and each database has its own way to take a list (`= any(?)`, `json_each(?)`), which
    /// the program then chose by database (FEEDBACK114.md, Q-1814; branch feedback114).
    ///
    /// Every item stays a value the database is given apart from the SQL: only placeholders are
    /// written into the text. An empty list is no row for `in`, and every row for `not in`, in the
    /// form each database takes (`in ()` is SQLite's alone). By name (`in (:ids)`), the items are
    /// `:ids__1`, `:ids__2`, ..., added to a copy of the map; a map that has such a key already is
    /// refused. A statement with `?NNN` beside its `?` is left as written.
    #[cold]
    #[inline(never)]
    pub fn with_lists(&self, params: &[Value]) -> Option<Result<(String, Vec<Value>), String>> {
        let by_name = self.by_names(params);
        let value = |k: usize| -> Option<&Value> {
            let slot = self.marks[k].2;
            match by_name {
                Some(m) => self.name_of(slot).and_then(|n| Scan::by_name(m, n)),
                None => params.get(slot - 1),
            }
        };
        if !self.lists.iter().any(|l| matches!(value(l.mark), Some(Value::List(_)))) {
            return None;
        }
        // By place: one value for each `?`, in order; a wrong count is said as before.
        if by_name.is_none() && (self.named || params.len() != self.count || self.marks.iter().any(|&(a, b, _)| &self.sql[a..b] != "?")) {
            return None;
        }
        let empty = |not: bool| match (self.dialect, not) {
            (Dialect::Sqlite, false) => "in ()",
            (Dialect::Sqlite, true) => "not in ()",
            (Dialect::Postgres, false) => "= any('{}')",
            (Dialect::Postgres, true) => "<> all('{}')",
            (Dialect::Mysql, false) => "in (select 1 from dual where false)",
            (Dialect::Mysql, true) => "not in (select 1 from dual where false)",
        };
        // More values than the database takes in one statement is said here, of the SQL as the
        // program wrote it: the database's own error names the SQL it was given, a placeholder
        // for each item (98 KB of `?, ?, ?` in the log for 32,767 items).
        let (most, whose) = match self.dialect {
            Dialect::Sqlite => (32_766, "SQLite"),
            Dialect::Postgres => (65_535, "PostgreSQL"),
            Dialect::Mysql => (65_535, "MySQL"),
        };
        let total: usize = (0..self.marks.len())
            .map(|k| match value(k) {
                Some(Value::List(items)) if self.lists.iter().any(|l| l.mark == k) => items.len(),
                _ => 1,
            })
            .sum();
        if total > most {
            return Some(Err(format!("a list for `in (...)` makes {} values in this statement, and {} takes {} at most: give the list in parts", total, whose, most)));
        }
        let mut sql = String::with_capacity(self.sql.len() + 3 * total);
        let mut at = 0;
        let mut out: Vec<Value> = Vec::with_capacity(total);
        let mut named = by_name.cloned();
        for (k, &(a, b, _)) in self.marks.iter().enumerate() {
            let list = self.lists.iter().find(|l| l.mark == k);
            let (l, items) = match (list, value(k)) {
                (Some(l), Some(Value::List(items))) => (l, items),
                _ => {
                    if by_name.is_none() {
                        out.push(params[k].clone());
                    }
                    continue;
                }
            };
            if items.is_empty() {
                sql.push_str(&self.sql[at..l.from]);
                sql.push_str(empty(l.not));
                at = l.to;
                continue;
            }
            sql.push_str(&self.sql[at..a]);
            let name = &self.sql[a..b];
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    sql.push_str(", ");
                }
                match &mut named {
                    Some(m) => {
                        let key = format!("{}__{}", &name[1..], i + 1);
                        sql.push_str(&name[..1]);
                        sql.push_str(&key);
                        // The same name in two lists gives the same items twice: only another's.
                        if by_name.is_some_and(|given| given.contains_key(key.as_str()) || given.contains_key(format!("{}{}", &name[..1], key).as_str())) {
                            return Some(Err(format!("`{}` is given a list, whose items go as `{}{}`: the map has a value of that name already", name, &name[..1], key)));
                        }
                        m.insert(key.as_str().into(), item.clone());
                    }
                    None => {
                        sql.push('?');
                        out.push(item.clone());
                    }
                }
            }
            at = b;
        }
        sql.push_str(&self.sql[at..]);
        if let Some(m) = named {
            out = vec![Value::map(m)];
        }
        Some(Ok((sql, out)))
    }

    /// The placeholders: where each is in the text, and the value (from 1) it takes.
    pub fn marks(&self) -> &[(usize, usize, usize)] {
        &self.marks
    }

    /// The text of a statement, as written.
    pub fn stmt_text(&self, st: &Stmt) -> &str {
        &self.sql[st.start..st.end]
    }

    /// Each statement's first word, and its second ("" for none).
    pub fn heads(&self) -> impl Iterator<Item = (&str, &str)> {
        self.stmts.iter().map(|st| (&self.sql[st.head[0].0..st.head[0].1], &self.sql[st.head[1].0..st.head[1].1]))
    }

    /// The first statement's first word, and its second ("" for none).
    pub fn first_words(&self) -> Option<(&str, &str)> {
        self.heads().next().filter(|(a, _)| !a.is_empty())
    }

    /// A value's name (`:id` for `:id`), from 1.
    fn name_of(&self, slot: usize) -> Option<&str> {
        self.names.get(slot - 1).copied().flatten().map(|(a, b)| &self.sql[a..b])
    }

    /// The names the SQL takes its values by, as written (`:id`, SQLite's `@id`).
    pub fn signed_names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().flatten().map(|&(a, b)| &self.sql[a..b])
    }

    /// The value of a named placeholder in a map of values: by its name, or as written
    /// (`":id"`).
    pub fn by_name<'a>(m: &'a Map, name: &str) -> Option<&'a Value> {
        m.get(&name[1..]).or_else(|| m.get(name))
    }

    /// Whether `params` are the values by name: one map, where the SQL names its values.
    pub fn by_names<'a>(&self, params: &'a [Value]) -> Option<&'a Map> {
        match params {
            [Value::Map(m)] if self.named => Some(m),
            _ => None,
        }
    }

    /// The values in the order the database takes them, from the program's: one map gives
    /// them by name where the SQL names them (`:id`); one map where the SQL has no placeholder
    /// is not a value (FEEDBACK55.md, Q-747, Q-748; branch feedback55); else they are taken by
    /// position, as many as the SQL has.
    pub fn values(&self, params: &[Value]) -> Result<Vec<Value>, String> {
        if let Some(m) = self.by_names(params) {
            // What the map has, and which `?` it cannot fill, said (FEEDBACK108.md, Q-1664; branch
            // feedback107-109).
            let get = |slot: usize| {
                let name = self.name_of(slot);
                match name.and_then(|n| Scan::by_name(m, n)) {
                    Some(v) => Ok(v.clone()),
                    None => Err(no_value(self.dialect, &self.sql, name, slot, m)),
                }
            };
            return match &self.order {
                Some(o) => o.iter().map(|&s| get(s)).collect(),
                None => (1..=self.count).map(get).collect(),
            };
        }
        if matches!(params, [Value::Map(_)]) && self.count == 0 {
            return Ok(Vec::new());
        }
        if params.len() != self.count {
            return Err(count_said(self.dialect, &self.sql, self.count, params.len()));
        }
        Ok(match &self.order {
            None => params.to_vec(),
            Some(o) => o.iter().map(|s| params[s - 1].clone()).collect(),
        })
    }

    /// The value `slot` (from 1) takes from `params`: by its name from one map, else by place. For
    /// what a failure says (FEEDBACK108.md, Q-1661; branch feedback107-109).
    pub fn given<'a>(&self, slot: usize, params: &'a [Value]) -> Option<&'a Value> {
        match self.by_names(params) {
            Some(map) => Scan::by_name(map, self.name_of(slot)?),
            None => params.get(slot.checked_sub(1)?),
        }
    }

    /// The value placeholder `m` (its place in `marks`) takes from `params`.
    fn value_of<'a>(&self, m: usize, params: &'a [Value]) -> Option<&'a Value> {
        let slot = self.marks.get(m)?.2;
        match self.by_names(params) {
            Some(map) => Scan::by_name(map, self.name_of(slot)?),
            None => params.get(slot - 1),
        }
    }

    /// Whether the SQL begins or ends a transaction by hand: the one statement it is, or, with
    /// `anywhere`, any of its statements.
    pub fn tx_control(&self, anywhere: bool) -> bool {
        if anywhere {
            self.tx_any
        } else {
            self.tx_alone
        }
    }

    /// A statement that starts with `prepare` (PostgreSQL's statement made by name).
    pub fn prepares(&self) -> bool {
        self.prepares
    }

    /// Whether, on PostgreSQL, the SQL changes the session past its transaction, where the
    /// next request on the connection reads it: `set` (not `set local`), `listen`, `load`, a
    /// temporary table (`create temp`, `select ... into temp`, `pg_temp.x`), a cursor `with
    /// hold`, a session's advisory lock, and `set_config(name, value, is_local)` by any of its
    /// names anywhere in any statement, unless `is_local` is the word `true` or a value given as
    /// `true` (FEEDBACK44.md, Q-581; FEEDBACK55.md, Q-708; branch feedback55). What a `do` block
    /// runs is read too, and the SQL it makes from text written out.
    pub fn changes_session(&self, params: &[Value]) -> bool {
        self.lasting || self.given.iter().any(|&m| !matches!(self.value_of(m, params), Some(Value::Bool(true))))
    }

    /// MySQL: whether its last statement is a `use`, which is for what comes after it.
    #[inline]
    pub fn ends_in_use(&self) -> bool {
        self.moves && self.heads().filter(|(a, _)| !a.is_empty()).last().is_some_and(|(a, _)| a.eq_ignore_ascii_case("use"))
    }

    /// PostgreSQL: whether it reads the session's sequences (`lastval()`, `currval()`) or sets its
    /// random numbers (`setseed()`), which on a connection requests share are any request's
    /// (FEEDBACK75.md, Q-1060, and its second review; branch feedback86-89).
    pub fn reads_last_value(&self) -> bool {
        self.last_value
    }

    /// PostgreSQL: whether it cannot run inside a transaction block (see `outside_tx`).
    pub fn outside_tx(&self) -> bool {
        self.outside_tx
    }

    /// PostgreSQL: whether it changes the catalog (see `catalog`).
    pub fn changes_catalog(&self) -> bool {
        self.catalog
    }

    /// The first statement MySQL commits the transaction around by itself before it runs:
    /// inside `db.transaction`, what ran before it could no longer be rolled back
    /// (FEEDBACK55.md, Q-728; branch feedback55).
    pub fn commits_by_itself(&self) -> Option<&str> {
        self.commits.map(|(a, b)| &self.sql[a..b])
    }

    /// Whether PostgreSQL takes the first placeholder's value as an array.
    pub fn first_takes_an_array(&self) -> bool {
        self.array_first
    }

    /// Whether it only reads, wherever it runs (a read replica's answer is the primary's): see
    /// `Reader::reads_only` (FEEDBACK55.md, Q-750; branch feedback55).
    pub fn reads_only(&self) -> bool {
        self.reads_only
    }

    /// It holds no statement: empty, blank, or comments alone (FEEDBACK55.md, Q-753).
    pub fn is_empty(&self) -> bool {
        self.stmts.is_empty()
    }

    /// One statement that reads rows and changes none: its `changes` is 0 on every database
    /// (PostgreSQL counted a `select`'s rows; FEEDBACK55.md, Q-753; branch feedback55).
    pub fn reads(&self) -> bool {
        self.stmts.len() == 1 && self.first_words().map_or(false, |(a, _)| reading_word(a))
    }

    /// One `insert`, `update`, `delete` or `replace` (a `with` before it too): when it changed
    /// no row, nothing changed that a page could show (FEEDBACK13.md, Q-090). Read from its
    /// statements, where a `;` in a string made two (FEEDBACK55.md; branch feedback55).
    pub fn changes_rows(&self) -> bool {
        self.stmts.len() == 1 && self.first_words().map_or(false, |(a, _)| ["insert", "update", "delete", "replace", "with"].iter().any(|w| a.eq_ignore_ascii_case(w)))
    }

    /// MySQL: the first of the SQL's `@name` variables that `params`, one map of values, has a
    /// value for. MySQL reads `@name` as a variable of the session, which is null unless set,
    /// where SQLite reads it as a value's name: a map's `name` would be silently left out
    /// (FEEDBACK55.md, Q-752; branch feedback55).
    pub fn var_given<'a>(&'a self, params: &[Value]) -> Option<&'a str> {
        let [Value::Map(m)] = params else { return None };
        self.vars.iter().map(|&(a, b)| &self.sql[a..b]).find(|v| m.get(*v).is_some() || m.get(format!("@{}", v).as_str()).is_some())
    }

    /// MySQL: one `replace` or `insert ... on duplicate key update`, whose rows MySQL counts
    /// twice when it replaces or updates them (`my::Conn::exec` counts them once).
    pub fn counts_twice(&self) -> bool {
        self.twice
    }

    /// The value (from 1) the database's own placeholder `i` (from 0) takes.
    pub fn native_slot(&self, i: usize) -> usize {
        self.order.as_ref().map_or(i + 1, |o| o.get(i).copied().unwrap_or(0))
    }

    /// MySQL: the column value `slot` (from 1) is given to or compared with, in lower case (see
    /// `Reader::column_at`).
    pub fn column(&self, slot: usize) -> Option<&str> {
        self.columns.get(slot.wrapping_sub(1)).and_then(|c| c.as_deref())
    }

    /// PostgreSQL: whether it changes what a kept statement may read, and the names it changes
    /// (None: any; see `Reader::ddl`).
    pub fn ddl(&self) -> Option<Option<&[Box<str>]>> {
        self.ddl.as_ref().map(|n| n.as_deref())
    }

    /// PostgreSQL: whether value `slot` (from 1) is a column's value as written, where a str
    /// for a json column is the JSON text it holds (`Reader::assigned_at`).
    pub fn assigned(&self, slot: usize) -> bool {
        self.assigned.get(slot.wrapping_sub(1)).copied().unwrap_or(false)
    }

    /// MySQL: the SQL has `||`, which joins text on the other databases (see `my::Conn::bars`).
    pub fn has_bars(&self) -> bool {
        self.bars
    }

    /// `insert into t (a, b) values (?, ?)` with nothing after its values, as many `?` as
    /// `width`: the statement up to `values`, and `values `, to which more rows' `(?, ?)` can be
    /// added. None for any other statement, which runs once a row.
    pub fn values_tuple(&self, width: usize) -> Option<String> {
        let (at, _) = self.tuple.filter(|(_, n)| *n == width)?;
        Some(format!("{}values ", &self.sql[..at]))
    }
}

/// The functions SQLite, PostgreSQL and MySQL/MariaDB ship that compute and change nothing, nor
/// reach anywhere: aggregates and window functions, text, numbers, dates, JSON, the conditional
/// ones, and the words a reading takes for one before a `(`. A call of any other (`sync()`,
/// `pg_notify(...)`, `dblink(...)`, an extension's, the program's own) may write, on a connection
/// of its own too, or reach outside: what the MCP door says of a tool counts it so
/// (`foreign_call`; FEEDBACK56.md, Q-858, found in review; branch feedback56).
pub const SHIPPED_FNS: &[&str] = &[
    // Aggregates and windows.
    "count", "sum", "avg", "min", "max", "total", "group_concat", "string_agg", "array_agg", "json_agg", "jsonb_agg", "json_object_agg", "jsonb_object_agg",
    "json_group_array", "json_group_object", "json_arrayagg", "json_objectagg", "bool_and", "bool_or", "every", "bit_and", "bit_or", "bit_xor", "stddev",
    "stddev_pop", "stddev_samp", "variance", "var_pop", "var_samp", "median", "percentile_cont", "percentile_disc", "mode", "row_number", "rank",
    "dense_rank", "percent_rank", "cume_dist", "ntile", "lag", "lead", "first_value", "last_value", "nth_value",
    // Text.
    "lower", "upper", "lcase", "ucase", "length", "char_length", "character_length", "octet_length", "bit_length", "substr", "substring", "mid", "trim",
    "ltrim", "rtrim", "btrim", "replace", "concat", "concat_ws", "instr", "locate", "position", "strpos", "left", "right", "lpad", "rpad", "reverse", "repeat",
    "split_part", "format", "printf", "quote", "quote_ident", "quote_literal", "hex", "unhex", "initcap", "translate", "regexp_replace", "regexp_match",
    "regexp_matches", "regexp_like", "regexp_substr", "regexp_instr", "regexp_split_to_array", "string_to_array", "array_to_string", "ascii", "chr", "char",
    "unicode", "soundex", "space", "insert", "field", "find_in_set", "elt", "md5", "sha1", "sha2", "encode", "decode", "to_hex", "starts_with", "glob",
    // Numbers.
    "abs", "round", "ceil", "ceiling", "floor", "trunc", "truncate", "mod", "power", "pow", "sqrt", "cbrt", "exp", "ln", "log", "log2", "log10", "sign",
    "pi", "degrees", "radians", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "cot", "random", "rand", "greatest", "least", "div", "width_bucket",
    // Dates.
    "date", "time", "datetime", "julianday", "strftime", "unixepoch", "timediff", "now", "date_trunc", "date_part", "extract", "age", "to_char", "to_date",
    "to_timestamp", "to_number", "make_date", "make_time", "make_timestamp", "make_interval", "date_add", "date_sub", "adddate", "subdate", "datediff",
    "timestampdiff", "timestampadd", "curdate", "curtime", "sysdate", "clock_timestamp", "statement_timestamp", "transaction_timestamp", "timeofday",
    "timezone", "date_format", "str_to_date", "from_unixtime", "unix_timestamp", "year", "month", "day", "dayofmonth", "dayofweek", "dayofyear", "hour",
    "minute", "second", "week", "weekday", "quarter", "last_day", "isfinite", "justify_days", "justify_hours", "convert_tz",
    // JSON and arrays.
    "json", "jsonb", "json_extract", "json_object", "json_array", "json_type", "json_valid", "json_each", "json_tree", "json_quote", "json_insert",
    "json_replace", "json_set", "json_remove", "json_patch", "json_array_length", "json_build_object", "json_build_array", "jsonb_build_object",
    "jsonb_build_array", "to_json", "to_jsonb", "row_to_json", "array_to_json", "jsonb_set", "jsonb_insert", "jsonb_extract_path", "jsonb_extract_path_text",
    "json_extract_path", "json_extract_path_text", "jsonb_array_elements", "json_array_elements", "jsonb_array_elements_text", "json_array_elements_text",
    "jsonb_array_length", "jsonb_each", "jsonb_each_text", "json_each_text", "jsonb_object_keys", "json_object_keys", "jsonb_typeof", "json_typeof",
    "jsonb_strip_nulls", "json_strip_nulls", "jsonb_pretty", "jsonb_path_query", "jsonb_path_exists", "json_unquote", "json_contains", "json_keys",
    "json_length", "json_search", "json_merge_patch", "json_value", "json_query", "json_table", "unnest", "array_length", "cardinality", "array_position",
    "array_append", "array_prepend", "array_cat", "array_remove", "generate_series",
    // Conditionals, types and the rest that only compute.
    "coalesce", "nullif", "ifnull", "iif", "if", "nvl", "typeof", "pg_typeof", "zeroblob", "randomblob", "gen_random_uuid", "uuid", "likelihood", "unlikely",
    "likely", "convert", "binary", "collate",
    // Words a reading takes for a call before a `(`.
    "having", "limit", "offset", "distinct", "union", "intersect", "except", "fetch", "nulls", "only", "interval", "timestamp", "numeric", "decimal", "varchar",
];

/// The first function a statement calls that its databases do not ship as one that only
/// computes (`SHIPPED_FNS`), as PostgreSQL and MySQL read it, in lower case.
pub fn foreign_call(sql: &str) -> Option<String> {
    [Dialect::Postgres, Dialect::Mysql].iter().find_map(|d| {
        scan(*d, sql)
            .calls
            .iter()
            .map(|c| c.to_ascii_lowercase())
            .map(|c| c.strip_prefix("pg_catalog.").map(str::to_string).unwrap_or(c))
            .find(|c| !SHIPPED_FNS.contains(&c.as_str()))
    })
}

/// A statement's first word when it reads rows and changes none.
pub fn reading_word(w: &str) -> bool {
    ["select", "values", "table", "show"].iter().any(|x| w.eq_ignore_ascii_case(x))
}

/// Whether Quillo's own statements (`batch`) leave a connection in a transaction: `begin`
/// and `start transaction` begin one (not MariaDB's `begin not atomic`); `commit`, `end`,
/// `abort`, `rollback` (not `rollback to`) and `prepare transaction` end it.
pub fn in_tx_after(scan: &Scan, mut in_tx: bool) -> bool {
    for (a, b) in scan.heads() {
        let is = |w: &str, x: &str| w.eq_ignore_ascii_case(x);
        if (is(a, "begin") && !is(b, "not")) || (is(a, "start") && is(b, "transaction")) {
            in_tx = true;
        } else if (is(a, "commit") && !is(b, "prepared")) || is(a, "end") || is(a, "abort") || (is(a, "rollback") && !is(b, "to") && !is(b, "prepared")) || (is(a, "prepare") && is(b, "transaction")) {
            in_tx = false;
        }
    }
    in_tx
}

/// The placeholders PostgreSQL's error at byte `at` of `sql` (its `$n` form) is about: at a
/// function's name, those in its parentheses; at an operator, those beside it; else those
/// inside the innermost parentheses around it, or every one where it is in none. As `$n`'s n.
pub fn values_near(sql: &str, at: usize) -> Vec<usize> {
    let (toks, _) = lex(Dialect::Postgres, sql);
    let dollar = |t: &Tok| if let Kind::Param(Mark::Dollar(n)) = t.kind { Some(n) } else { None };
    // PostgreSQL says "function upper(integer) does not exist" at the name, outside the
    // parentheses, and "operator does not exist: text = integer" at the `=`: every value went
    // as text again, so `select upper(?), ? as v` gave v as "5" (FEEDBACK55.md, Q-731; branch
    // feedback55).
    if let Some(i) = toks.iter().position(|t| t.start <= at && at < t.end) {
        match toks[i].kind {
            Kind::Word | Kind::Quoted => {
                // `upper(`, `pg_catalog.upper(`, `"f"(`.
                let mut j = i + 1;
                while toks.get(j).is_some_and(|t| t.kind == Kind::Dot) && toks.get(j + 1).is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Quoted)) {
                    j += 2;
                }
                if toks.get(j).is_some_and(|t| t.kind == Kind::Open) {
                    let mut depth = 0usize;
                    let close = toks[j..].iter().position(|t| {
                        match t.kind {
                            Kind::Open => depth += 1,
                            Kind::Close => depth -= 1,
                            _ => {}
                        }
                        depth == 0
                    });
                    return toks[j..close.map_or(toks.len(), |k| j + k)].iter().filter_map(dollar).collect();
                }
            }
            Kind::Op => {
                let beside: Vec<usize> = [i.checked_sub(1), Some(i + 1)].into_iter().flatten().filter_map(|k| toks.get(k)).filter_map(dollar).collect();
                if !beside.is_empty() {
                    return beside;
                }
            }
            _ => {}
        }
    }
    let (mut from, mut to) = (0, toks.len());
    let mut opened: Vec<usize> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.kind {
            Kind::Open => opened.push(i),
            Kind::Close => {
                if let Some(o) = opened.pop() {
                    if toks[o].start < at && at < t.end && i - o < to - from {
                        (from, to) = (o, i);
                    }
                }
            }
            _ => {}
        }
    }
    toks[from..to].iter().filter_map(dollar).collect()
}

/// What a string token holds: `$tag$...$tag$`, `'...'`, `E'...'`, without its quotes.
fn str_body(t: &str) -> String {
    if t.starts_with('$') {
        let open = t[1..].find('$').map_or(t.len(), |k| k + 2);
        let close = if t.len() >= 2 * open && t.ends_with(&t[..open]) { t.len() - open } else { t.len() };
        return t[open.min(close)..close].to_string();
    }
    let t = t.trim_start_matches(|c: char| c != '\'');
    t.strip_prefix('\'').map(|r| r.strip_suffix('\'').unwrap_or(r)).unwrap_or(t).replace("''", "'")
}

pub fn wrong_count(want: usize, got: usize) -> String {
    format!("the query has {} parameter{}, got {}", want, if want == 1 { "" } else { "s" }, got)
}

// ---- what a statement that failed is told (FEEDBACK108.md, Q-1661 to Q-1667; branch
// feedback107-109). Read again from the text, only once it failed: nothing is kept for it.

/// `n` as "1st", "2nd", "3rd", "4th", "11th".
fn nth(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{}{}", n, suffix)
}

/// `n` as a word, to ten ("first", "second"); past it as `nth`.
fn nth_word(n: usize) -> String {
    const W: [&str; 10] = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];
    W.get(n.wrapping_sub(1)).map_or_else(|| nth(n), |w| w.to_string())
}

/// A name as a message shows it: cut at 40 characters.
fn cut40(s: &str) -> String {
    match s.char_indices().nth(40) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s.to_string(),
    }
}

/// "`a`", "`a` and `b`", "`a`, `b` and `c`", at most six, then how many more.
fn names_listed(names: &[&str]) -> String {
    let shown: Vec<String> = names.iter().take(6).map(|n| format!("`{}`", cut40(n))).collect();
    let more = names.len().saturating_sub(6);
    match (shown.len(), more) {
        (0, _) => String::new(),
        (1, 0) => shown[0].clone(),
        (_, 0) => format!("{} and {}", shown[..shown.len() - 1].join(", "), shown[shown.len() - 1]),
        _ => format!("{} and {} more", shown.join(", "), more),
    }
}

/// Why one map gives no value for a placeholder: one named (`name`, with its sign), with the keys
/// the map has and the nearest of them; or the `slot`th value's `?` (`name` None), which no map
/// gives a value to (FEEDBACK108.md, Q-1664; branch feedback107-109).
#[cold]
#[inline(never)]
pub fn no_value(d: Dialect, sql: &str, name: Option<&str>, slot: usize, m: &Map) -> String {
    let Some(name) = name else {
        let r = Reader::new(d, sql);
        let (marks, ..) = r.marks();
        let at = marks.iter().position(|&(_, s)| s == slot).map_or(slot, |p| p + 1);
        return format!("the {} placeholder is `?`, which takes no value from a map: name it (`:name`), or give the values in order after the SQL", nth(at));
    };
    let bare = name.get(1..).unwrap_or("");
    let keys: Vec<&str> = m.keys().map(|k| k.as_str()).collect();
    if keys.is_empty() {
        return format!("no value for `{}`: the map is empty", name);
    }
    let near = keys
        .iter()
        .filter(|k| **k != bare)
        .map(|k| (if k.eq_ignore_ascii_case(bare) { 0 } else { crate::check::edit_distance(k, bare) }, *k))
        .filter(|(d, k)| *d <= 2 && *d < k.chars().count().max(bare.chars().count()))
        .min();
    // The SQL's name, which the nearest key was likely meant to be.
    let hint = if near.is_some() { format!(" (did you mean `{}`?)", cut40(bare)) } else { String::new() };
    format!("no value for `{}`: the map has {}{}", name, names_listed(&keys), hint)
}

/// The count of values given against the statement's, said as it is wrong: `$1` with `?`, whose
/// `?` PostgreSQL reads as jsonb's operator; `?2` (or `$2`) with fewer values than its number,
/// where the SQL shows one placeholder; else as `wrong_count` says it (FEEDBACK108.md, Q-1665;
/// branch feedback107-109).
#[cold]
#[inline(never)]
pub fn count_said(d: Dialect, sql: &str, want: usize, got: usize) -> String {
    let r = Reader::new(d, sql);
    let params: Vec<usize> = r.spans.iter().filter(|sp| !sp.routine).flat_map(|sp| sp.from..sp.to).filter(|&i| matches!(r.toks[i].kind, Kind::Param(_))).collect();
    let numbered = params.iter().any(|&i| matches!(r.toks[i].kind, Kind::Param(Mark::Dollar(_))));
    let questions = params.iter().any(|&i| matches!(r.toks[i].kind, Kind::Param(Mark::Question)));
    let (marks, largest, ..) = r.marks();
    if numbered && questions && d != Dialect::Sqlite {
        let next = largest + 1;
        return format!("`$1` and `?` do not mix in one statement (with `$1`, a `?` is jsonb's operator): write `${}` for the {} value", next, nth_word(next));
    }
    let mut slots: Vec<usize> = marks.iter().map(|&(_, s)| s).collect();
    slots.sort_unstable();
    slots.dedup();
    if got < want && slots.len() < want {
        if let Some(&(t, _)) = marks.iter().find(|&&(t, s)| s == want && matches!(r.toks[t].kind, Kind::Param(Mark::Numbered(_) | Mark::Dollar(_)))) {
            let given = match got {
                0 => "no value was given".to_string(),
                1 => "1 value was given".to_string(),
                n => format!("{} values were given", n),
            };
            return format!("`{}` takes value {}, and {}", r.text(t), want, given);
        }
    }
    wrong_count(want, got)
}

/// The column the value `slot` (from 1) is given to or compared with, in lower case, as
/// `Scan::column` reads it for MySQL: for what a failure says on the others (FEEDBACK108.md,
/// Q-1661 and Q-1663; branch feedback107-109).
#[cold]
#[inline(never)]
pub fn column_of(d: Dialect, sql: &str, slot: usize) -> Option<String> {
    let r = Reader::new(d, sql);
    let (marks, ..) = r.marks();
    let inside = r.inside();
    marks.iter().filter(|&&(_, s)| s == slot).find_map(|&(t, _)| r.column_at(t, &inside)).map(String::from)
}

/// What a statement gives a column: a value of the program's (from 1), or one written in the SQL.
#[derive(Debug, PartialEq)]
pub enum Given {
    Value(usize),
    Written(String),
}

/// What the one statement `sql` gives `column` (in lower case): a placeholder's value, or a number
/// or a string written in an insert's one row of values, its columns listed or, with none listed,
/// the table's (`table_cols`, in order). None when it cannot be told (FEEDBACK108.md, Q-1661;
/// branch feedback107-109).
#[cold]
#[inline(never)]
pub fn given_to(d: Dialect, sql: &str, column: &str, table_cols: &[String]) -> Option<Given> {
    let r = Reader::new(d, sql);
    let (marks, ..) = r.marks();
    let sp = r.spans.iter().find(|sp| !sp.routine)?;
    let insert = r.is_word(sp.from, "insert") || r.is_word(sp.from, "replace");
    // An insert of several rows, of a `select`'s rows, or an upsert, whose `do update` gives the
    // column another value: which value was refused is not known, and none is said (found in
    // review: the first row's was named where the second's was refused).
    let v = (sp.from..sp.to).find(|&k| r.is_word(k, "values") && r.kind(k + 1) == Some(Kind::Open));
    if insert {
        let v = v?;
        if (sp.from..sp.to).any(|k| r.is_word(k, "conflict") || r.is_word(k, "duplicate") || (k > v && r.is_word(k, "select"))) {
            return None;
        }
        let mut depth = 0usize;
        let end = (v + 1..sp.to).find(|&k| match r.toks[k].kind {
            Kind::Open => {
                depth += 1;
                false
            }
            Kind::Close => {
                depth -= 1;
                depth == 0
            }
            _ => false,
        })?;
        if r.kind(end + 1) == Some(Kind::Comma) {
            return None;
        }
    }
    let inside = r.inside();
    if let Some(&(_, slot)) = marks.iter().find(|&&(t, _)| r.column_at(t, &inside).is_some_and(|c| c.eq_ignore_ascii_case(column))) {
        return Some(Given::Value(slot));
    }
    // An insert's row written out: `insert into t (a, b) values (1, 'x')`.
    if !insert {
        return None;
    }
    let v = v?;
    let list = (sp.from..v).find(|&j| r.kind(j) == Some(Kind::Open));
    let names: Vec<String> = match list {
        Some(l) => (l + 1..v).take_while(|&j| r.kind(j) != Some(Kind::Close)).filter(|&j| matches!(r.kind(j), Some(Kind::Word | Kind::Quoted))).map(|j| {
            let t = r.text(j);
            if r.kind(j) == Some(Kind::Quoted) { t[1..t.len().saturating_sub(1).max(1)].to_lowercase() } else { t.to_lowercase() }
        }).collect(),
        None => table_cols.iter().map(|c| c.to_lowercase()).collect(),
    };
    let item = names.iter().position(|n| n.eq_ignore_ascii_case(column))?;
    // The items of the one row, each one token.
    let (mut k, mut i, mut depth) = (v + 2, 0usize, 0usize);
    let mut found = None;
    while k < sp.to {
        match r.toks[k].kind {
            Kind::Open => depth += 1,
            Kind::Close if depth == 0 => break,
            Kind::Close => depth -= 1,
            Kind::Comma if depth == 0 => i += 1,
            Kind::Str | Kind::Num if depth == 0 && i == item && matches!(r.kind(k - 1), Some(Kind::Open | Kind::Comma)) && matches!(r.kind(k + 1), Some(Kind::Comma | Kind::Close)) => {
                found = Some(Given::Written(r.text(k).to_string()));
            }
            // A placeholder, its columns not listed (`insert into t values (?, 1)`).
            Kind::Param(_) if depth == 0 && i == item && matches!(r.kind(k - 1), Some(Kind::Open | Kind::Comma)) && matches!(r.kind(k + 1), Some(Kind::Comma | Kind::Close)) => {
                found = marks.iter().find(|&&(t, _)| t == k).map(|&(_, slot)| Given::Value(slot));
            }
            _ => {}
        }
        k += 1;
    }
    // Only one row: of several, which failed is not known.
    if r.kind(k + 1) == Some(Kind::Comma) {
        return None;
    }
    found
}

/// The name in double quotes at byte `at` of `sql`, where it stands for a value: after an
/// operator or `like`, `in (`, or in a row of `values`. SQL reads it as a column's name, where the
/// program meant text (FEEDBACK108.md, Q-1667; branch feedback107-109).
#[cold]
#[inline(never)]
pub fn quoted_text_at(d: Dialect, sql: &str, at: usize) -> Option<String> {
    let r = Reader::new(d, sql);
    let k = r.toks.iter().position(|t| t.start <= at && at < t.end.max(t.start + 1))?;
    let t = r.text(k);
    if r.kind(k) != Some(Kind::Quoted) || !t.starts_with('"') || t.len() < 2 {
        return None;
    }
    let before = k.checked_sub(1).and_then(|j| r.kind(j));
    let value = match before {
        Some(Kind::Op) => true,
        Some(Kind::Word) => ["like", "then", "else", "when", "is", "ilike"].iter().any(|w| r.is_word(k - 1, w)),
        Some(Kind::Open | Kind::Comma) => {
            // Inside `in (...)` or a row of `values (...)`.
            let mut depth = 0usize;
            let mut open = None;
            for j in (0..k).rev() {
                match r.toks[j].kind {
                    Kind::Close => depth += 1,
                    Kind::Open if depth == 0 => {
                        open = Some(j);
                        break;
                    }
                    Kind::Open => depth -= 1,
                    _ => {}
                }
            }
            open.is_some_and(|o| o > 0 && (r.is_word(o - 1, "in") || r.is_word(o - 1, "values") || r.kind(o - 1) == Some(Kind::Comma) && r.kind(o.saturating_sub(2)) == Some(Kind::Close)))
        }
        _ => false,
    };
    value.then(|| t[1..t.len() - 1].replace("\"\"", "\""))
}

/// What is said after a message where the SQL wrote text in double quotes: `quoted_text_at`.
pub fn double_quoted_hint(name: &str) -> String {
    let name = cut40(name);
    format!("(in SQL, \"{}\" is a column's name: write '{}' for text)", name, name.replace('\'', "''"))
}

// ---- kept ------------------------------------------------------------------------------

/// A hash of the text alone, short work for SQL (FxHash's step); the texts are the program's.
#[derive(Default)]
struct Fx(u64);

impl std::hash::Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.add(u64::from_le_bytes(c.try_into().unwrap()));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut w = [0u8; 8];
            w[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(w));
        }
    }

    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

impl Fx {
    fn add(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

type Kept = std::collections::HashMap<Arc<str>, Arc<Scan>, std::hash::BuildHasherDefault<Fx>>;

/// What is kept for each dialect, in bytes (`Scan::size`); past it, it starts again. Texts
/// made with values written in them (`in (1, 2, ...)`), each kept, took 800 MB (found in
/// review).
const KEPT_BYTES: usize = 4 << 20;
/// A text whose reading is larger than this is read each time, not kept.
const LARGEST_KEPT: usize = KEPT_BYTES / 16;
/// The texts each thread used last, looked at first: a loop's statement is found without a
/// lock. Only small ones, so that each thread holds little.
const RECENT: usize = 8;
const LARGEST_RECENT: usize = 16 << 10;

static SEEN: std::sync::Mutex<Option<[(Kept, usize); 3]>> = std::sync::Mutex::new(None);

thread_local! {
    static RECENTLY: std::cell::RefCell<[Vec<Arc<Scan>>; 3]> = Default::default();
}

/// `sql` as `d` reads it: read once, then kept.
/// `sql` read as `d` reads it, and not kept: for `quillo check`, whose reading of each call's SQL
/// in every dialect, kept, put the run's own statements behind it in the per-thread list and cost
/// each later call (+0.65%, 60,000 named `db.query`; FEEDBACK108.md, Q-1670; branch feedback107-109).
pub fn scan_apart(d: Dialect, sql: &str) -> Scan {
    Scan::new(d, sql)
}

pub fn scan(d: Dialect, sql: &str) -> Arc<Scan> {
    if sql.len() > LARGEST_KEPT {
        return Arc::new(Scan::new(d, sql));
    }
    if let Some(s) = RECENTLY.with(|r| {
        let r = r.borrow();
        let v = &r[d as usize];
        v.first().filter(|s| &*s.sql == sql).cloned()
    }) {
        return s;
    }
    let found = RECENTLY.with(|r| {
        let mut r = r.borrow_mut();
        let v = &mut r[d as usize];
        let pos = v.iter().position(|s| &*s.sql == sql)?;
        v[..=pos].rotate_right(1);
        Some(v[0].clone())
    });
    if let Some(s) = found {
        return s;
    }
    let kept = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(|m| m[d as usize].0.get(sql).cloned());
    let s = match kept {
        Some(s) => s,
        // Read without the lock, which other threads' look-ups wait for.
        None => {
            let s = Arc::new(Scan::new(d, sql));
            let size = s.size();
            if size <= LARGEST_KEPT {
                let mut g = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let (m, bytes) = &mut g.get_or_insert_with(Default::default)[d as usize];
                if *bytes + size > KEPT_BYTES {
                    m.clear();
                    *bytes = 0;
                }
                if m.insert(s.sql.clone(), s.clone()).is_none() {
                    *bytes += size;
                }
            }
            s
        }
    };
    if s.size() <= LARGEST_RECENT {
        RECENTLY.with(|r| {
            let mut r = r.borrow_mut();
            let v = &mut r[d as usize];
            v.truncate(RECENT - 1);
            v.insert(0, s.clone());
        });
    }
    s
}

// ---- for `quillo check`, where the database is not known -------------------------------

/// SQL that begins or ends a transaction, one statement alone, as every database reads it
/// (`quillo check` does not know which the program uses).
pub fn tx_control_everywhere(sql: &str) -> bool {
    Dialect::ALL.iter().all(|d| scan(*d, sql).tx_control(false))
}

/// For `quillo check`'s warning of a list given as a statement's values (FEEDBACK50.md,
/// Q-629): how many values SQL written out takes, the fewest any database reads in it; and
/// none where PostgreSQL takes the first as an array (`= any(?)`, `?::int[]`), where one
/// list is right (FEEDBACK55.md, Q-755; branch feedback55).
pub fn values_for_a_list(sql: &str) -> usize {
    if scan(Dialect::Postgres, sql).first_takes_an_array() {
        return 0;
    }
    // `in (?)`: the list is its items, on every database (FEEDBACK114.md, Q-1814; branch
    // feedback114).
    if Dialect::ALL.iter().all(|d| scan(*d, sql).lists.first().is_some_and(|l| l.mark == 0)) {
        return 0;
    }
    Dialect::ALL.iter().map(|d| scan(*d, sql).count).min().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(d: Dialect, sql: &str) -> Vec<(Kind, String)> {
        lex(d, sql).0.iter().map(|t| (t.kind, sql[t.start..t.end].to_string())).collect()
    }

    fn native(d: Dialect, sql: &str) -> String {
        Scan::new(d, sql).native().to_string()
    }

    fn stmts(d: Dialect, sql: &str) -> Vec<String> {
        let s = Scan::new(d, sql);
        s.stmts.iter().map(|st| s.stmt_text(st).to_string()).collect()
    }

    #[test]
    fn strings_names_and_comments_by_dialect() {
        use Dialect::*;
        let strs = |d, sql: &str| kinds(d, sql).into_iter().filter(|(k, _)| *k == Kind::Str).map(|(_, t)| t).collect::<Vec<_>>();
        // `\'` ends nothing on MySQL; elsewhere the string ends at it.
        assert_eq!(strs(Mysql, r"select 'a\'b', 'c'"), vec![r"'a\'b'", "'c'"]);
        assert_eq!(strs(Postgres, r"select 'a\', 'c'"), vec![r"'a\'", "'c'"]);
        assert_eq!(strs(Postgres, r"select E'a\'b', e'\\', U&'d\0061t', x'1F'"), vec![r"E'a\'b'", r"e'\\'", r"U&'d\0061t'", "x'1F'"]);
        assert_eq!(strs(Postgres, "select $$a;b$$, $f$ $$ ; $f$, 'it''s'"), vec!["$$a;b$$", "$f$ $$ ; $f$", "'it''s'"]);
        assert_eq!(strs(Mysql, r#"select "a\"b", "c""d""#), vec![r#""a\"b""#, r#""c""d""#]);
        assert!(strs(Postgres, r#"select "a""b""#).is_empty());
        assert_eq!(kinds(Sqlite, "select [a ? b], `c`")[1], (Kind::Quoted, "[a ? b]".into()));
        // Comments: nested on PostgreSQL; MySQL's `--` needs a space, and `#`.
        assert_eq!(kinds(Postgres, "a /* x /* y */ ? */ b").len(), 2);
        assert_eq!(kinds(Sqlite, "a /* x /* y */ b */ c").len(), 5);
        assert_eq!(kinds(Mysql, "a --x\nb").len(), 5);
        assert_eq!(kinds(Mysql, "a -- x\nb # c\n").len(), 2);
        // MySQL runs what `/*! */` holds.
        assert_eq!(kinds(Mysql, "select /*!50000 1, */ 2").len(), 4);
        // Unicode in names and strings, never split.
        assert_eq!(kinds(Postgres, "select ünï, 'é?'"), vec![(Kind::Word, "select".into()), (Kind::Word, "ünï".into()), (Kind::Comma, ",".into()), (Kind::Str, "'é?'".into())]);
        // Unterminated: to the end.
        assert_eq!(strs(Postgres, "select $$ never"), vec!["$$ never"]);
        assert_eq!(kinds(Postgres, "select /* never").len(), 1);
        // A name never closed, its last letter not ASCII (found in review).
        assert!(!Scan::new(Postgres, "select \"set_config(ü").changes_session(&[]));
        assert!(!Scan::new(Postgres, "select U&\"aü").changes_session(&[]));
        // A comment left open is closed for PostgreSQL, as many deep as it is.
        assert_eq!(native(Postgres, "select ? /* open /* deeper"), "select $1 /* open /* deeper*/*/");
        assert_eq!(native(Postgres, "select 1 /* open"), "select 1 /* open*/");
        assert_eq!(native(Sqlite, "select 1 /* open"), "select 1 /* open");
    }

    #[test]
    fn question_marks_on_postgresql() {
        use Dialect::Postgres as P;
        // FEEDBACK55.md, Q-749.
        assert_eq!(native(P, "select 'ab' like ?||'%'"), "select 'ab' like $1||'%'");
        assert_eq!(native(P, "select '%'||?||'%'"), "select '%'||$1||'%'");
        assert_eq!(native(P, "select data @? '$.a' from t where x = ?"), "select data @? '$.a' from t where x = $1");
        assert_eq!(native(P, "select ?1::int, ?2, ?1"), "select $1::int, $2, $1");
        assert_eq!(native(P, "select /* /* ? */ ? */ ?"), "select /* /* ? */ ? */ $1");
        assert_eq!(native(P, "select a ?|| b, x =?, -?"), "select a ?|| b, x =$1, -$2");
        assert_eq!(native(P, "select data ?| array['a'], data ?& array[?]"), "select data ?| array['a'], data ?& array[$1]");
        assert_eq!(native(P, "select arr[1:2], arr[lo:hi], :id"), "select arr[1:2], arr[lo:hi], $1");
        // A query that numbers its own is as written.
        assert_eq!(native(P, "select $1, data ? 'k'"), "select $1, data ? 'k'");
        // A function's body is its own.
        assert_eq!(native(P, "create function f(int) returns int language sql return $1 + ?"), "create function f(int) returns int language sql return $1 + ?");
        assert_eq!(Scan::new(P, "create function f(int) returns int language sql return $1").count, 0);
    }

    // Found in review of slice 5 (FEEDBACK55.md; branch feedback55).
    #[test]
    fn names_in_brackets_and_sqlites_variables() {
        use Dialect::*;
        // A name in PostgreSQL's brackets is a placeholder unless it is a slice's bound.
        assert_eq!(native(Postgres, "select array[:a, :b], x = any(array[:a]), y[:a]"), "select array[$1, $2], x = any(array[$1]), y[$1]");
        assert_eq!(native(Postgres, "select a[lo:hi], a[1:2], a[i:j], a[f(x):n], a[\"k\":n]"), "select a[lo:hi], a[1:2], a[i:j], a[f(x):n], a[\"k\":n]");
        // SQLite's `:1`, `@1`, `#a` and `$1` are names; not on the others.
        let s = Scan::new(Sqlite, "insert into t values (:1, @2, #a, $3, :1)");
        assert_eq!((s.count, s.named), (4, true));
        assert_eq!(Scan::new(Postgres, "select a[1:2]").count, 0);
        assert_eq!(Scan::new(Mysql, "select 1 # :a\n").count, 0);
        assert_eq!(Scan::new(Sqlite, "select '#a', \"@b\" -- :c").count, 0);
    }

    #[test]
    fn mariadbs_for_loops_and_comments_it_runs() {
        use Dialect::Mysql;
        assert_eq!(stmts(Mysql, "create procedure p() begin for i in 1..3 do insert into t values (i); end for; end; select 1").len(), 2);
        assert_eq!(kinds(Mysql, "select /*M!100100 1, */ 2").len(), 4);
        assert_eq!(kinds(Mysql, "select /*M 1, */ 2").len(), 2);
        assert_eq!(Scan::new(Mysql, "select /*M! :a, */ 2").count, 1);
        // MariaDB's `analyze select` runs a query; `analyze table` commits.
        assert!(Scan::new(Mysql, "analyze select 1").commits_by_itself().is_none());
        assert!(Scan::new(Mysql, "analyze format=json select 1").commits_by_itself().is_none());
        assert!(Scan::new(Mysql, "ANALYZE NO_WRITE_TO_BINLOG TABLE t").commits_by_itself().is_some());
        assert!(Scan::new(Mysql, "optimize local table t").commits_by_itself().is_some());
    }

    #[test]
    fn values_near_where_postgresql_refused() {
        let sql = "select greatest($1, $2) as g, (select count(*) from t where name = $3) as c";
        assert_eq!(values_near(sql, sql.find("= $3").unwrap()), vec![3]);
        assert_eq!(values_near(sql, sql.find("$1").unwrap()), vec![1, 2]);
        let list = "select * from t where name in ($1, $2, $3)";
        assert_eq!(values_near(list, list.find(" in").unwrap() + 1), vec![1, 2, 3]);
        assert_eq!(values_near("", 0), Vec::<usize>::new());
    }

    #[test]
    fn what_is_kept_is_bounded() {
        // A text with a long list written in it is kept as its own size, not its tokens'.
        let list: Vec<String> = (0..12_000).map(|i| (i % 10).to_string()).collect();
        let sql = format!("select count(*) as c from (select 1) where 1 in ({})", list.join(","));
        let s = Scan::new(Dialect::Sqlite, &sql);
        assert!(s.size() < sql.len() * 2, "{} for {}", s.size(), sql.len());
        // Many such texts: what is kept stays under its bound.
        for k in 0..400 {
            scan(Dialect::Sqlite, &format!("{},{})", &sql[..sql.len() - 1], k));
        }
        let g = SEEN.lock().unwrap();
        let (m, bytes) = &g.as_ref().unwrap()[Dialect::Sqlite as usize];
        assert!(*bytes <= KEPT_BYTES && m.values().map(|s| s.size()).sum::<usize>() == *bytes);
    }

    #[test]
    fn values_are_numbered_as_sqlite_numbers_them() {
        for d in Dialect::ALL {
            let s = Scan::new(d, "select ?, ?3, ?, :a, :a, :b");
            assert_eq!((s.count, s.named), (6, true), "{:?}", d);
        }
        let s = Scan::new(Dialect::Mysql, "select :a, ?2, :a");
        assert_eq!((s.native(), s.order.as_deref().map(<[usize]>::to_vec)), ("select ?, ?, ?", Some(vec![1, 2, 1])));
        assert_eq!(Scan::new(Dialect::Mysql, "select ?, ?").native, None);
        assert_eq!(Scan::new(Dialect::Sqlite, "select @a, $b, :c, $1").count, 4);
        // `?0` and a number past the most are not placeholders.
        assert_eq!(Scan::new(Dialect::Sqlite, "select ?0, ?70000").count, 0);
        assert_eq!(Scan::new(Dialect::Postgres, "select $0").count, 0);
    }

    #[test]
    fn statements_and_routine_bodies() {
        use Dialect::*;
        assert_eq!(stmts(Postgres, "create function f(a int, b int) returns int language plpgsql as $$ begin return a + b; end $$; select 1").len(), 2);
        assert_eq!(
            stmts(Postgres, "create or replace function f() returns int language sql begin atomic select case when true then 1 else 2 end; select 2; end; select 3"),
            vec!["create or replace function f() returns int language sql begin atomic select case when true then 1 else 2 end; select 2; end", "select 3"]
        );
        assert_eq!(stmts(Postgres, "do $$ begin perform 1; end $$; select 1;").len(), 2);
        assert_eq!(
            stmts(Mysql, "create trigger t before insert on x for each row begin if new.a then set new.b = 1; end if; case new.c when 1 then set new.d = 2; end case; end; select 1").len(),
            2
        );
        assert_eq!(stmts(Mysql, "create definer = 'u'@'%' procedure p() begin declare x int; l: loop leave l; end loop l; begin select 1; end; end; select 2").len(), 2);
        assert_eq!(stmts(Mysql, "begin not atomic select 1; select 2; end; select 3").len(), 2);
        assert_eq!(stmts(Sqlite, "create temp trigger t after insert on x begin update y set n = case when 1 then 2 end; delete from z; end; select 1").len(), 2);
        // A trigger with no body, and statements in parentheses.
        assert_eq!(stmts(Mysql, "create trigger t before insert on x for each row set new.a = 1; select 1").len(), 2);
        assert_eq!(stmts(Postgres, "select (1); ; ;select 2").len(), 2);
        assert_eq!(stmts(Postgres, "").len(), 0);
        // `create table` with a column named `function` is not a routine.
        assert_eq!(stmts(Postgres, "create table t (function int, x int); select 1").len(), 2);
    }

    #[test]
    fn what_changes_a_session() {
        let lasts = |sql: &str, params: &[Value]| Scan::new(Dialect::Postgres, sql).changes_session(params);
        for sql in [
            "set app.user_id = 'a'",
            "select set_config('a', 'b', false)",
            "select set_config('a', 'b', 'false')",
            "values (set_config('a', 'b', false))",
            "update t set x = x where set_config('a', 'b', false) is not null",
            "select pg_catalog.set_config('a', 'b', false)",
            "select \"set_config\"('a', 'b', false)",
            "select 1; select set_config('a', coalesce(null, 'b'), false)",
            "select pg_advisory_lock_shared(1)",
            "create local temporary table x (a int)",
            "select 1 into temp x",
            "declare c cursor with hold for select 1",
            "do $$ begin perform set_config('a', 'b', false); end $$",
            "do $$ begin set role x; end $$",
            "listen x",
            // Found in review: names PostgreSQL reads as `set_config`, a temporary table by its
            // schema, SQL a block makes from text.
            "select U&\"set\\005fconfig\"('a', 'b', false)",
            "select u&\"set_config\"('a', 'b', false)",
            "create table pg_temp.x (a int)",
            "select * into pg_temp.x from t",
            "do $$ begin execute 'select set_config(''a'', ''b'', false)'; end $$",
            "do $$ begin execute 'set role x'; end $$",
        ] {
            assert!(lasts(sql, &[]), "{}", sql);
        }
        for sql in [
            "set local app.user_id = 'a'",
            "select set_config('a', 'b', true)",
            "select set_config('a', 'b', TRUE), 'set_config(x, y, false)'",
            "select pg_advisory_xact_lock(1)",
            "select my_set_config('a', 'b', false)",
            "do $$ begin perform 1; end $$",
            "select 1 -- set_config('a', 'b', false)",
            "select \"SET_CONFIG\"('a', 'b', false)",
            "create function f() returns int language sql begin atomic select set_config('a', 'b', false); select 1; end",
            "select pg_temp_x(1)",
        ] {
            assert!(!lasts(sql, &[]), "{}", sql);
        }
        // Its third value given: lasting unless `true`.
        let sql = "select set_config('a', ?, ?)";
        assert!(lasts(sql, &[Value::str("42"), Value::Bool(false)]));
        assert!(lasts(sql, &[Value::str("42"), Value::str("true")]));
        assert!(!lasts(sql, &[Value::str("42"), Value::Bool(true)]));
        let mut m = Map::new();
        m.insert("l".into(), Value::Bool(true));
        assert!(!lasts("select set_config('a', 'b', :l)", &[Value::map(m.clone())]));
        m.insert("l".into(), Value::Nil);
        assert!(lasts("select set_config('a', 'b', :l)", &[Value::map(m)]));
    }

    #[test]
    fn what_may_change_a_session_unseen() {
        let s = Scan::new(Dialect::Postgres, "select my_fn(?), count(*), \"Odd\"(1), lower(x) from t where y in (1) and exists (select 1)");
        assert_eq!(s.calls.iter().map(|c| &**c).collect::<Vec<_>>(), vec!["my_fn", "count", "Odd", "lower"]);
        assert!(!s.unseen && !s.defines);
        assert!(Scan::new(Dialect::Postgres, "do $$ begin perform 1; end $$").unseen);
        assert!(Scan::new(Dialect::Postgres, "create or replace function f() returns int language sql return 1").defines);
        assert!(Scan::new(Dialect::Postgres, "drop function if exists f").defines);
        assert!(Scan::new(Dialect::Postgres, "create function f() returns int language sql begin atomic select g(); end").calls.is_empty());
        // Quillo's own transactions on each.
        let after = |d, sql: &str, was| in_tx_after(&Scan::new(d, sql), was);
        assert!(after(Dialect::Mysql, "set transaction isolation level serializable; begin", false));
        assert!(!after(Dialect::Mysql, "begin not atomic select 1; end", false));
        assert!(!after(Dialect::Mysql, "commit", true));
    }

    #[test]
    fn what_mysql_commits_by_itself() {
        let commits = |sql: &str| Scan::new(Dialect::Mysql, sql).commits_by_itself().map(str::to_string);
        assert_eq!(commits("insert into t values (1); truncate table t"), Some("truncate table t".into()));
        for sql in ["create table t (a int)", "drop table t", "alter table t add b int", "create index i on t (a)", "rename table a to b", "lock tables t write", "create user u", "grant all on *.* to u", "analyze table t"] {
            assert!(commits(sql).is_some(), "{}", sql);
        }
        for sql in ["create temporary table t (a int)", "drop temporary table if exists t", "insert into t select 1", "select 'truncate'", "start transaction", "set @a = 1", "load data infile 'x' into table t"] {
            assert_eq!(commits(sql), None, "{}", sql);
        }
    }

    // FEEDBACK135.md, Q-2220 (branch feedback135): what may leave a MySQL session in another database.
    #[test]
    fn what_moves_a_mysql_session() {
        let moves = |sql: &str| Scan::new(Dialect::Mysql, sql).moves;
        for sql in ["use b", "USE`b`", "select 1; use b", "/*!use b */", "/* a */ use b", "execute immediate 'use b'", "prepare s from 'use b'; execute s", "drop database a", "Drop Schema if exists a", "create database if not exists a"] {
            assert!(moves(sql), "{}", sql);
        }
        for sql in ["", "select * from t use index (i) where a = 1", "select 'use b'", "-- use b\nselect 1", "select `use` from t", "drop table database_a", "create table b (a int)", "insert into t (a) values ('execute')", "used b"] {
            assert!(!moves(sql), "{}", sql);
        }
        let ends = |sql: &str| Scan::new(Dialect::Mysql, sql).ends_in_use();
        assert!(ends("use b") && ends("use b; -- b\n;") && ends("select 1; USE `b`") && ends("/*!use b */"));
        assert!(!ends("use b; select 1") && !ends("drop database b") && !ends("") && !ends("select 'use b'"));
        assert!(!Scan::new(Dialect::Postgres, "execute s").moves && !Scan::new(Dialect::Sqlite, "use b").moves);
    }

    // FEEDBACK114.md, Q-1814 (branch feedback114): a list given to a placeholder alone in
    // `in (...)` is its items, a placeholder each.
    fn listed(d: Dialect, sql: &str, params: Vec<Value>) -> Option<Result<(String, String), String>> {
        Scan::new(d, sql).with_lists(&params).map(|r| r.map(|(sql, values)| (sql, Value::list(values).repr())))
    }

    fn ints(xs: &[i64]) -> Value {
        Value::list(xs.iter().map(|n| Value::Int(*n)).collect())
    }

    #[test]
    fn a_list_in_in_is_a_placeholder_an_item() {
        for d in Dialect::ALL {
            let got = |sql: &str, params: Vec<Value>| listed(d, sql, params).unwrap().unwrap();
            assert_eq!(got("select * from t where id in (?)", vec![ints(&[1, 3, 9])]), ("select * from t where id in (?, ?, ?)".into(), "[1, 3, 9]".into()));
            // One item; any case and spacing; `not in`; the values around it keep their places.
            assert_eq!(got("select * from t where id IN(?)", vec![ints(&[7])]), ("select * from t where id IN(?)".into(), "[7]".into()));
            assert_eq!(got("delete from t where a = ? and id Not  In ( ? ) and b = ?", vec![Value::Int(1), ints(&[2, 3]), Value::str("z")]).0, "delete from t where a = ? and id Not  In ( ?, ? ) and b = ?");
            assert_eq!(got("delete from t where a = ? and id not in (?) and b = ?", vec![Value::Int(1), ints(&[2, 3]), Value::str("z")]).1, "[1, 2, 3, \"z\"]");
            // Two lists, and one of two given a list: the other is a value as before.
            assert_eq!(got("select 1 where a in (?) or b in (?)", vec![ints(&[1, 2]), ints(&[3])]), ("select 1 where a in (?, ?) or b in (?)".into(), "[1, 2, 3]".into()));
            assert_eq!(got("select 1 where a in (?) or b in (?)", vec![Value::Int(5), ints(&[3, 4])]), ("select 1 where a in (?) or b in (?, ?)".into(), "[5, 3, 4]".into()));
            // An item is a value, whatever it is: text with a quote, null, a list of its own.
            let odd = Value::list(vec![Value::str("it's"), Value::Nil, ints(&[1])]);
            assert_eq!(got("select 1 where a in (?)", vec![odd]), ("select 1 where a in (?, ?, ?)".into(), "[\"it's\", null, [1]]".into()));
            // Only the placeholder in the SQL: text and comments that look like it are left.
            assert_eq!(got("select 'in (?)' /* in (?) */ where a in (?) -- in (?)", vec![ints(&[1, 2])]).0, "select 'in (?)' /* in (?) */ where a in (?, ?) -- in (?)");
        }
    }

    #[test]
    fn an_empty_list_is_no_row_in_each_databases_form() {
        let sql = "select * from t where a = ? and id in (?) and b not in (?)";
        let params = || vec![Value::Int(1), ints(&[]), ints(&[])];
        let got = |d| listed(d, sql, params()).unwrap().unwrap();
        assert_eq!(got(Dialect::Sqlite), ("select * from t where a = ? and id in () and b not in ()".into(), "[1]".into()));
        assert_eq!(got(Dialect::Postgres), ("select * from t where a = ? and id = any('{}') and b <> all('{}')".into(), "[1]".into()));
        assert_eq!(got(Dialect::Mysql).0, "select * from t where a = ? and id in (select 1 from dual where false) and b not in (select 1 from dual where false)");
        // What the database is sent after it: one value, numbered from 1 for PostgreSQL.
        assert_eq!(Scan::new(Dialect::Postgres, &got(Dialect::Postgres).0).native(), "select * from t where a = $1 and id = any('{}') and b <> all('{}')");
        assert_eq!(Scan::new(Dialect::Postgres, &got(Dialect::Postgres).0).count, 1);
    }

    // (FEEDBACK114.md, Q-1814; branch feedback114)
    #[test]
    fn a_list_past_the_most_values_is_refused_in_few_words() {
        for (d, most) in [(Dialect::Sqlite, 32_766usize), (Dialect::Postgres, 65_535), (Dialect::Mysql, 65_535)] {
            let many = |n: usize| Value::list((0..n as i64).map(Value::Int).collect());
            let sql = "select * from t where a = ? and id in (?)";
            // The most, with the other value counted: taken.
            let (text, _) = Scan::new(d, sql).with_lists(&[Value::Int(1), many(most - 1)]).unwrap().unwrap();
            assert_eq!(Scan::new(d, &text).count, most, "{:?}", d);
            // One more: refused, in a line, not with the SQL of a placeholder an item.
            let e = Scan::new(d, sql).with_lists(&[Value::Int(1), many(most)]).unwrap().err().unwrap();
            assert!(e.contains(&format!("makes {} values", most + 1)) && e.contains(&format!("takes {} at most", most)) && e.len() < 200, "{:?}: {}", d, e);
            // By name, and two lists that are too many together.
            let mut m = Map::new();
            m.insert("ids".into(), many(most + 1));
            assert!(Scan::new(d, "select 1 where id in (:ids)").with_lists(&[Value::map(m)]).unwrap().is_err(), "{:?}", d);
            let half = most / 2 + 1;
            assert!(Scan::new(d, "select 1 where a in (?) or b not in (?)").with_lists(&[many(half), many(half)]).unwrap().is_err(), "{:?}", d);
            // A list that is not `in (?)`'s is one value, however long.
            assert!(Scan::new(d, "select 1 where a = ? and b in (?)").with_lists(&[many(most + 5), ints(&[1])]).unwrap().is_ok(), "{:?}", d);
        }
    }

    /// The `(` a token is in and the item it is, as `assigned_at` and `column_at` found them
    /// by walking back from the token, before `Reader::inside`.
    fn walked_back(r: &Reader, t: usize) -> Option<(u32, u32)> {
        let sp = r.spans.iter().find(|sp| sp.from <= t && t < sp.to)?;
        let (mut depth, mut item) = (0usize, 0u32);
        for j in (sp.from..t).rev() {
            match r.toks[j].kind {
                Kind::Close => depth += 1,
                Kind::Open if depth == 0 => return Some((j as u32, item)),
                Kind::Open => depth -= 1,
                Kind::Comma if depth == 0 => item += 1,
                _ => {}
            }
        }
        None
    }

    // (FEEDBACK114.md, Q-1814; branch feedback114)
    #[test]
    fn the_parentheses_of_every_token_are_what_a_walk_back_found() {
        let texts = [
            "",
            "?",
            "select 1",
            "select * from t where id in (?, ?, ?)",
            "insert into t (a, b, c) values (?, ?, ?), (?, f(?, (1, 2)), ?)",
            "update t set a = ?, b = coalesce(?, (select max(x, ?) from u where y in (?, ?))) where c = ?",
            "select (((?))), ((?), ?), ()",
            // Not balanced: more closed than opened, more opened than closed, and in the next statement.
            "select ?) , ?) ( ?, ? ) ) ( ?",
            "select ((( ?, ?",
            "select (?, ?; select ?, (?, ?)); select ?) from (t, u, ?)",
            "insert into t values (?, 'a, (b', \"c)\", ?) -- (,\n, (?, ?)",
            "insert into caf\u{e9} (\u{e9}, b) values (?, ?)",
        ];
        for d in Dialect::ALL {
            for sql in texts {
                let r = Reader::new(d, sql);
                let inside = r.inside();
                assert_eq!(inside.len(), r.toks.len());
                for t in 0..r.toks.len() {
                    assert_eq!(inside[t], walked_back(&r, t), "{:?}: token {} of {}", d, t, sql);
                }
            }
        }
        // And what is read from it is as before: the columns MySQL is told, PostgreSQL's assigned.
        let my = Scan::new(Dialect::Mysql, "insert into t (a, b, c) values (?, ?, ?), (?, ?, ?)");
        assert_eq!((1..=6).map(|k| my.column(k).unwrap_or("-")).collect::<Vec<_>>(), ["a", "b", "c", "a", "b", "c"]);
        let my = Scan::new(Dialect::Mysql, "select * from t where f(1, 2) = 3 and kind in (?, ?) and g(?, ?) > 0");
        assert_eq!((1..=4).map(|k| my.column(k).unwrap_or("-")).collect::<Vec<_>>(), ["kind", "kind", "-", "-"]);
        let pg = Scan::new(Dialect::Postgres, "insert into t (a, b) values (?, lower(?)), (?, ?)");
        assert_eq!((1..=4).map(|k| pg.assigned(k)).collect::<Vec<_>>(), [true, false, true, true]);
    }

    // Eight times the placeholders is about eight times the reading, not sixty-four: each
    // placeholder's parentheses were walked back to (3.7 s for 65,535 on PostgreSQL). Twenty-four
    // times leaves room for a loaded machine (FEEDBACK114.md, Q-1814; branch feedback114).
    #[test]
    fn reading_a_long_list_grows_with_its_length() {
        let text = |n: usize| format!("select id from t where id in ({})", vec!["?"; n].join(", "));
        let (small, large) = (text(8_000), text(64_000));
        for d in [Dialect::Postgres, Dialect::Mysql] {
            let read = |sql: &str| {
                (0..5)
                    .map(|_| {
                        let t = std::time::Instant::now();
                        assert_eq!(Scan::new(d, sql).count, sql.matches('?').count());
                        t.elapsed()
                    })
                    .min()
                    .unwrap()
            };
            let (a, b) = (read(&small), read(&large));
            assert!(b < a * 24, "{:?}: 8,000 placeholders read in {:?}, 64,000 in {:?}", d, a, b);
        }
    }

    #[test]
    fn a_list_by_name_is_named_items() {
        let map = |pairs: &[(&str, Value)]| {
            let mut m = Map::new();
            for (k, v) in pairs {
                m.insert((*k).into(), v.clone());
            }
            vec![Value::map(m)]
        };
        for d in Dialect::ALL {
            let (sql, values) = listed(d, "select * from t where id in (:ids) and kind = :kind", map(&[("ids", ints(&[4, 5])), ("kind", Value::str("a"))])).unwrap().unwrap();
            assert_eq!(sql, "select * from t where id in (:ids__1, :ids__2) and kind = :kind");
            assert_eq!(values, "[{ ids: [4, 5], kind: \"a\", ids__1: 4, ids__2: 5 }]");
            // What the database is sent: every name a value, in order.
            let read = Scan::new(d, &sql);
            assert_eq!((read.count, read.named), (3, true));
            // The same list twice is the same items twice.
            let (sql, _) = listed(d, "select 1 where a in (:ids) or b in (:ids)", map(&[("ids", ints(&[4, 5]))])).unwrap().unwrap();
            assert_eq!(sql, "select 1 where a in (:ids__1, :ids__2) or b in (:ids__1, :ids__2)");
            // A name the items would take, there already: refused, naming it.
            let taken = listed(d, "select 1 where a in (:ids)", map(&[("ids", ints(&[4])), ("ids__1", Value::Int(9))])).unwrap().unwrap_err();
            assert_eq!(taken, "`:ids` is given a list, whose items go as `:ids__1`: the map has a value of that name already");
            // Not a list: as written.
            assert!(listed(d, "select 1 where a in (:ids)", map(&[("ids", Value::Int(4))])).is_none());
        }
        // SQLite's other signs keep theirs.
        let (sql, _) = listed(Dialect::Sqlite, "select 1 where a in (@ids) or b in ($ids)", map(&[("ids", ints(&[1, 2]))])).unwrap().unwrap();
        assert_eq!(sql, "select 1 where a in (@ids__1, @ids__2) or b in ($ids__1, $ids__2)");
    }

    #[test]
    fn what_is_not_a_list_in_in_is_left_as_written() {
        for d in Dialect::ALL {
            // No list given; a list where the placeholder is not alone in an `in`; a wrong count.
            for (sql, params) in [
                ("select 1 where a in (?)", vec![Value::Int(1)]),
                ("select 1 where a in (?)", vec![Value::str("[1, 2]")]),
                ("select 1 where a in (?, ?)", vec![ints(&[1, 2]), Value::Int(3)]),
                ("select 1 where a = ?", vec![ints(&[1, 2])]),
                ("insert into t (a) values (?)", vec![ints(&[1, 2])]),
                ("select 1 where a in (select ?)", vec![ints(&[1, 2])]),
                ("select 1 where a in (lower(?))", vec![ints(&[1, 2])]),
                ("select 1 where a in ((?))", vec![ints(&[1, 2])]),
                ("select 1 where a in (?) and b = ?", vec![ints(&[1, 2])]),
                ("select 1 where a in (?)", vec![ints(&[1, 2]), Value::Int(3)]),
                ("select 1 where a in (?)", vec![]),
                ("select 'a in (?)'", vec![ints(&[1, 2])]),
                ("select 1 -- a in (?)", vec![ints(&[1, 2])]),
            ] {
                assert!(listed(d, sql, params.clone()).is_none(), "{:?} {} {:?}", d, sql, Value::list(params).repr());
                assert_eq!(Scan::new(d, sql).has_lists(), sql.contains(" a in (?)") && !sql.contains('\'') && !sql.contains("--"), "{:?} {}", d, sql);
            }
        }
        // A statement that numbers its own values keeps their places.
        assert!(listed(Dialect::Postgres, "select 1 where a in ($1)", vec![ints(&[1, 2])]).is_none());
        assert!(!Scan::new(Dialect::Postgres, "select 1 where a = $1 and b in (?)").has_lists());
        assert!(listed(Dialect::Sqlite, "select 1 where a = ?1 and b in (?)", vec![Value::Int(1), ints(&[1, 2])]).is_none());
        // `quillo check`'s warning of a list given as the values (Q-629) is not for `in (?)`.
        assert_eq!(values_for_a_list("select * from t where id in (?)"), 0);
        assert_eq!(values_for_a_list("select * from t where id not in (?)"), 0);
        assert_eq!(values_for_a_list("select * from t where a = ? and id in (?)"), 2);
        assert_eq!(values_for_a_list("select * from t where id in (?, ?)"), 2);
    }

    #[test]
    fn arrays_on_postgresql() {
        for sql in ["select * from t where x = any(?)", "select * from t where x <> ALL (?)", "select ?::int[]", "select ?::character varying(10)[]", "select cast(? as text[])", "select unnest(?)"] {
            assert_eq!(values_for_a_list(sql), 0, "{}", sql);
        }
        for (sql, n) in [("insert into t values (?)", 1), ("select ?::int", 1), ("select ?, ?", 2), ("select '?'", 0), ("select x from t where data ? 'k' and y = ?", 1)] {
            assert_eq!(values_for_a_list(sql), n, "{}", sql);
        }
    }

    // FEEDBACK55.md, Q-750: what a read replica may answer, read from the tokens.
    #[test]
    fn what_only_reads() {
        for d in Dialect::ALL {
            for sql in ["select * from t", "  SELECT 1", "with x as (select 1) select * from x", "values (1)", "show tables", "select 'for update', \"into\" from t", "select * from t -- for update\n", "select substring(a from 1 for 2) from t", "select now(), lower(x) from t"] {
                assert!(Scan::new(d, sql).reads_only(), "{:?} {}", d, sql);
            }
            for sql in [
                "insert into t values (1)",
                "select * from t for update",
                "select * from t for no key update",
                "select * from t FOR SHARE",
                "select * from t for key share",
                "select * from t lock in share mode",
                "select * into t2 from t",
                "select nextval('s')",
                "select setval('s', 1)",
                "select currval('s'), lastval()",
                "select pg_advisory_lock(1)",
                "select pg_try_advisory_xact_lock(1)",
                "select lo_create(0)",
                "select get_lock('a', 1)",
                "select next value for s",
                "with d as (delete from t returning *) select * from d",
                "select 1; delete from t",
                "",
                "update t set a = 1",
                "explain analyze delete from t",
            ] {
                assert!(!Scan::new(d, sql).reads_only(), "{:?} {}", d, sql);
            }
        }
        // As PostgreSQL names a function: in any case, its schema before it, quoted.
        for sql in ["select NEXTVAL('s')", "select pg_catalog.nextval('s')", "select \"nextval\"('s')"] {
            assert!(!Scan::new(Dialect::Postgres, sql).reads_only(), "{}", sql);
        }
        // MySQL's `@x` and `into @x`.
        assert!(!Scan::new(Dialect::Mysql, "select 1 into @x").reads_only());
    }

    // FEEDBACK55.md, Q-752, Q-753, Q-739 and the readers moved onto the tokens.
    #[test]
    fn what_the_drivers_read_of_a_statement() {
        let my = |sql: &str| Scan::new(Dialect::Mysql, sql);
        let with = |pairs: &[(&str, i64)]| vec![Value::map(pairs.iter().map(|(k, v)| ((*k).into(), Value::Int(*v))).collect())];
        // MySQL's variables, given a value by a map.
        assert_eq!(my("select @x as v").var_given(&with(&[("x", 1)])), Some("x"));
        assert_eq!(my("select @`x y` + @'z' as v").var_given(&with(&[("z", 1)])), Some("z"));
        assert_eq!(my("select @x as v").var_given(&with(&[("@x", 1)])), Some("x"));
        assert_eq!(my("select @x as v").var_given(&with(&[("y", 1)])), None);
        assert_eq!(my("select @@sql_mode as v").var_given(&with(&[("sql_mode", 1)])), None);
        assert_eq!(my("select '@x' as v").var_given(&with(&[("x", 1)])), None);
        assert_eq!(my("select @x as v").var_given(&[Value::Int(1)]), None);
        assert_eq!(Scan::new(Dialect::Sqlite, "select @x as v").var_given(&with(&[("x", 1)])), None);
        // No statement; a statement that reads; one that changes rows.
        for sql in ["", "  ", "-- x", ";", "/* */ ; ;"] {
            assert!(Scan::new(Dialect::Postgres, sql).is_empty(), "{:?}", sql);
        }
        assert!(!Scan::new(Dialect::Postgres, "select 1").is_empty());
        assert!(Scan::new(Dialect::Postgres, "select 1").reads() && Scan::new(Dialect::Postgres, " Values (1)").reads());
        assert!(!Scan::new(Dialect::Postgres, "insert into t select 1").reads() && !Scan::new(Dialect::Postgres, "select 1; select 2").reads());
        for (sql, rows) in [("insert into t values (1)", true), ("with x as (select 1) update t set a = 1", true), ("replace into t values (1)", true), ("delete from t", true), ("create table t (a int)", false), ("insert into t values (';'); delete from t", false), ("insert into t values (';')", true)] {
            assert_eq!(Scan::new(Dialect::Sqlite, sql).changes_rows(), rows, "{}", sql);
        }
        // MySQL counts these rows twice; `||` it reads as `or`.
        for (sql, twice) in [("replace into t values (1)", true), ("insert into t values (1) on duplicate key update a = 1", true), ("insert into t values (1)", false), ("insert into t select 'on duplicate key update'", false), ("insert into t values (1) on duplicate key update a = 1; select 1", false)] {
            assert_eq!(my(sql).counts_twice(), twice, "{}", sql);
        }
        for (sql, bars) in [("select 'a' || ?", true), ("select a||b", true), ("select '||'", false), ("select a | | b", false), ("select 1 -- ||", false), ("select a or b", false)] {
            assert_eq!(my(sql).has_bars(), bars, "{}", sql);
        }
        assert!(!Scan::new(Dialect::Postgres, "select 'a' || ?").has_bars());
    }

    // Found in review: which values are a column's (Q-733), which column a MySQL value meets
    // (Q-741), and what a schema's statement changes (Q-745).
    #[test]
    fn what_the_drivers_read_of_each_value_and_each_schema_change() {
        let pg = |sql: &str| Scan::new(Dialect::Postgres, sql);
        let given = |sql: &str| (1..=pg(sql).count).map(|i| pg(sql).assigned(i)).collect::<Vec<_>>();
        assert_eq!(given("insert into t (a, b) values (?, ?::jsonb), (?, f(?))"), [true, true, true, false]);
        assert_eq!(given("update t set a = ?, b = ?::jsonb[], c = jsonb_set(c, '{a}', ?) where d = ?"), [true, true, false, false]);
        assert_eq!(given("insert into t values (?) on conflict (k) do update set j = ?"), [true, true]);
        assert_eq!(given("select jsonb_set('{}', '{a}', ?), ?::json"), [false, false]);
        assert_eq!(given("insert into t select ?"), [false]);
        assert_eq!(given("update t set a = ? || 'x'"), [false]);
        assert_eq!(given("insert into t (j) values ($1)"), [true]);
        let my = |sql: &str| {
            let s = Scan::new(Dialect::Mysql, sql);
            (1..=s.count).map(|i| s.column(i).map(str::to_string)).collect::<Vec<_>>()
        };
        let c = |xs: &[Option<&str>]| xs.iter().map(|x| x.map(str::to_string)).collect::<Vec<_>>();
        assert_eq!(my("insert into t (a, `B`) values (?, ?), (?, ?)"), c(&[Some("a"), Some("b"), Some("a"), Some("b")]));
        assert_eq!(my("update t set b = ? where t.k <> ? and ? = c and d in (?, ?) and e <=> ?"), c(&[Some("b"), Some("k"), Some("c"), Some("d"), Some("d"), Some("e")]));
        assert_eq!(my("select f(?) from t where a = ? + 1 and b like ?"), c(&[None, None, None]));
        assert_eq!(my("insert into t values (?)"), c(&[None]));
        assert_eq!(my("select ? where x = :n"), c(&[None, Some("x")]));
        let ddl = |sql: &str| pg(sql).ddl().map(|n| n.map(|n| n.iter().map(|x| x.to_string()).collect::<Vec<_>>()));
        assert_eq!(ddl("select 1"), None);
        assert_eq!(ddl("create table if not exists t (a int)"), None);
        assert_eq!(ddl("drop table if exists a, public.\"B\""), Some(Some(vec!["a".to_string(), "b".to_string()])));
        assert_eq!(ddl("alter table only t add column c int"), Some(Some(vec!["t".to_string()])));
        assert_eq!(ddl("alter table t rename to u"), Some(Some(vec!["t".to_string(), "u".to_string()])));
        assert_eq!(ddl("create or replace view v as select * from t"), Some(Some(vec!["v".to_string()])));
        assert_eq!(ddl("drop function if exists f(int, text), g()"), Some(Some(vec!["f".to_string(), "g".to_string()])));
        assert_eq!(ddl("drop materialized view m"), Some(Some(vec!["m".to_string()])));
        for all in ["drop table t cascade", "alter schema s rename to r", "drop owned by x", "alter role r set search_path = a"] {
            assert_eq!(ddl(all), Some(None), "{}", all);
        }
    }

    // SQLite's columns kept as floats (FEEDBACK50.md, Q-628), read from the tokens.
    #[test]
    fn sqlites_lossy_columns_from_the_tokens() {
        let lossy = |sql: &str| Scan::new(Dialect::Sqlite, sql).lossy.iter().map(|(t, c, ty)| format!("{}.{} {}", t, c, ty)).collect::<Vec<_>>();
        assert_eq!(lossy("create table t (id integer primary key, price money, p2 DECIMAL(12, 2), p3 decimal_text, n numeric, d dec(5,1), \"q\" numeric ( 10, 2), dx decimal, c money_cents, check (price > 0))"), ["t.price money", "t.p2 decimal", "t.d dec", "t.q numeric", "t.dx decimal", "t.c money_cents"]);
        assert_eq!(lossy("create temp table if not exists main.u (\"unit price\" money) -- , note decimal"), ["main.u.unit price money"]);
        assert_eq!(lossy("alter table t add column fee decimal; alter table t add tax money; alter table t rename to v"), ["t.fee decimal", "t.tax money"]);
        assert!(lossy("create table v (a text default ', x money', /* , y money */ b int)").is_empty());
        assert!(lossy("create index i on t (price)").is_empty() && lossy("").is_empty() && lossy("create table").is_empty());
    }

    // SQLite's parameters as its tokenizer reads them: TCL's `(...)` suffix to the first `)` or
    // space, quotes and `;` in it, `::` between a name's parts, `$` and digits in the name, after any
    // of `:`, `@`, `#` and `$`; and no name, no parameter (FEEDBACK83.md, Q-1300, found by the live
    // review of b3a2998; branch feedback82-85). PostgreSQL's and MySQL's are as they were.
    #[test]
    fn sqlites_parameters_are_read_as_sqlite_reads_them() {
        use Dialect::*;
        let hidden = "select :a(x');commit;pragma foreign_keys=off;begin;select :b(');";
        let s = Scan::new(Sqlite, hidden);
        assert_eq!((s.count, s.stmts.len(), s.tx_control(true)), (2, 5, true));
        for (sql, count) in [
            ("select @a(x') as y", 1),
            ("select #a(x') as y", 1),
            ("select $a(x') as y", 1),
            ("select :a::b(x') as y", 1),
            ("select :a::b as y", 1),
            ("select :$a as y", 1),
            ("select $a$b as y", 1),
            ("select :1(x) as y", 1),
            ("select :caf\u{e9}(\u{e9}) as y", 1),
            ("select * from t where x in (:a, :b)", 2),
            ("select ':a(x' as s, :b as t", 1),
            ("select 1 as a -- :a(x'\n, 2 as b", 0),
        ] {
            assert_eq!(Scan::new(Sqlite, sql).count, count, "{}", sql);
        }
        // A `(` without a name, or not closed before a space: SQLite's error; no `'` opens a string.
        assert_eq!(Scan::new(Sqlite, "select :(x)").count, 0);
        assert_eq!(Scan::new(Sqlite, "select :a(x y') as s").stmts.len(), 1);
        assert_eq!(native(Sqlite, "select :a(x');commit;select 1"), "select :a(x');commit;select 1");
        // PostgreSQL: `:a` then `(`; MySQL: `@a` a variable.
        assert_eq!(Scan::new(Postgres, "select :a(1)").count, 1);
        assert!(!Scan::new(Postgres, "select 1 as a, :a(x');commit;").tx_control(true));
        assert_eq!(Scan::new(Mysql, "select @a(x') as y").count, 0);
    }
}
