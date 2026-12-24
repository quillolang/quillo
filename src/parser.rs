//! Recursive-descent parser. Precedence, lowest first:
//! `? :`, `??`, `|` (pipe), `||`, `&&`, comparisons, `..`, `+ -`, `* / %`,
//! unary `-`, then postfix calls, fields, indexing and `?`.

use crate::ast::*;
use crate::error::{Fix, Place, QuilloError};
use crate::lexer::{Lexer, StrPart, Tok, Token};
use std::sync::Arc;

type PResult<T> = Result<T, QuilloError>;

/// `<Row key={x.id}/>` says which item of a list a row is: it is the
/// list's, so a view or component cannot take it as a parameter.
fn key_not_a_param(def: &FnDef) -> PResult<()> {
    if def.params.iter().any(|p| p.name == "key") {
        return Err(QuilloError::new(
            format!("<{}> cannot take a parameter named `key`: in a list, key={{...}} says which item an element is, and is not passed on; name it otherwise (`code`, `id`)", def.name),
            def.line,
        ));
    }
    Ok(())
}

// `date`: text that is a calendar date, YYYY-MM-DD (FEEDBACK13.md, Q-093; branch open-fixes).
// `money` (FEEDBACK50.md, Q-621; branch feedback50-fixes).
/// There are no tuples (FEEDBACK108.md, Q-1609; branch feedback107-109).
pub const NO_TUPLES: &str = "there are no tuples: a list, `[1, 2]`, or a map, `{ a: 1, b: 2 }` (type `{ a: int, b: int }`)";
pub const TYPE_NAMES: &[&str] = &["int", "float", "dec", "num", "str", "date", "money", "bool", "list", "map", "html", "fn", "any", "response"];
pub const VOID_TAGS: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];

/// A `style`'s expression, as Go's html/template has it: every value put into a template that
/// reaches the style is escaped as one CSS value (`__css_value`), and every piece of text the
/// program wrote stays as written (FEEDBACK79.md, Q-1250, decided in the second review; branch
/// feedback72-81). Every template in the expression is taken for style text, wherever it stands:
/// in a branch, `+`, a call (its callee and receiver too: `` `...`.trim() ``, `[...].join("; ")`),
/// a list, a map, a field, an index, a `?`, a `for` or a `while`, a block's statements, a lambda's
/// body (`map(xs, (x) => `...`)`); not a tagged css`...`, whose values the parser escaped already
/// and which is the program's way to compose declarations, nor a style map's own values (escaped
/// as they are written, Q-668), nor markup. A template made apart (a top-level `let`, a function)
/// and given whole (`style={s}`) is the program's whole value (third review). In a loop, not by
/// recursion.
///
/// What decides is no style text: an `if`'s or a `while`'s condition, a `match`'s subject and its
/// guards, a comparison's sides and `!`'s, whose answer is true or false, and what is put together
/// there (a template, a list, a branch); a guard comparing `${v}` with a visitor's text took the
/// next arm inside a style, the first outside one. Nor a `reply`, whose status and body end the
/// request and never reach the style: its body was written escaped as CSS, and the same reply
/// before the markup sent the text as written. A value a decision hands on is still walked as a
/// style's: a call's callee and arguments (a function may keep what it is given, for a name the
/// style then gives), a block's statements, a lambda's or a fn's body, a `for` or a `while` loop's
/// (FEEDBACK79.md, Q-1250, found by the coverage tests of feedback72-81; branch feedback72-81).
fn style_values(v: &mut Expr, line: u32) {
    if matches!(v, Expr::Map(_)) {
        return;
    }
    // Each expression, with whether it only decides.
    let mut todo = vec![(v, false)];
    while let Some((e, decides)) = todo.pop() {
        if css_tag(e) {
            continue;
        }
        if let (Expr::Template(parts), false) = (&mut *e, decides) {
            for p in parts.iter_mut() {
                if let TPart::Expr(x) = p {
                    css_leaves(x, line);
                }
            }
        }
        match e {
            Expr::Lit(_) | Expr::Ident(..) | Expr::Html(..) | Expr::Reply(..) => {}
            Expr::Template(parts) => todo.extend(parts.iter_mut().filter_map(|p| match p {
                TPart::Expr(x) => Some((x, decides)),
                TPart::Lit(_) => None,
            })),
            Expr::List(xs) => todo.extend(xs.iter_mut().map(|x| (x, decides))),
            Expr::Map(kvs) => todo.extend(kvs.values_mut().map(|(_, x)| (x, decides))),
            Expr::Unary(UnOp::Not, a, _) => todo.push((&mut **a, true)),
            Expr::Unary(_, a, _) | Expr::Field(a, _, _) | Expr::Try(a) => todo.push((&mut **a, decides)),
            Expr::Binary(BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, a, b, _) => {
                todo.push((&mut **a, true));
                todo.push((&mut **b, true));
            }
            Expr::Binary(_, a, b, _) | Expr::Coalesce(a, b) | Expr::Index(a, b, _) => {
                todo.push((&mut **a, decides));
                todo.push((&mut **b, decides));
            }
            Expr::Pipe(a, b, _) | Expr::For(_, a, b, _) => {
                todo.push((&mut **a, false));
                todo.push((&mut **b, false));
            }
            Expr::While(c, body, _) => {
                todo.push((&mut **c, true));
                todo.push((&mut **body, false));
            }
            Expr::Call(f, args, _) => {
                todo.push((&mut **f, false));
                todo.extend(args.iter_mut().map(|x| (x, false)));
            }
            Expr::If(c, a, b) => {
                todo.push((&mut **c, true));
                todo.push((&mut **a, decides));
                if let Some(b) = b {
                    todo.push((&mut **b, decides));
                }
            }
            Expr::Match(x, arms, _) => {
                todo.push((&mut **x, true));
                for arm in arms.iter_mut() {
                    if let Some(g) = &mut arm.guard {
                        todo.push((g, true));
                    }
                    todo.push((&mut arm.body, decides));
                }
            }
            Expr::Block(stmts) => {
                for st in stmts.iter_mut() {
                    match st {
                        Stmt::Let(_, x, _) | Stmt::Expr(x) | Stmt::Assign(_, _, x, _) | Stmt::State(_, x, _) | Stmt::Return(Some(x), _) => todo.push((x, false)),
                        Stmt::SetField(o, _, _, x, _) => {
                            todo.push((o, false));
                            todo.push((x, false));
                        }
                        // A fn declared in the block, its parameters' defaults and its body: a
                        // template there is style text too (`{ fn mk(x) = `color: ${x}`; mk(v) }`
                        // let a value add a declaration; found verifying 10bf35a, FEEDBACK79.md,
                        // Q-1250; branch feedback72-81). Made while the source is read: no one
                        // else holds it yet.
                        Stmt::Fn(d) => {
                            if let Some(FnDef { params, body, .. }) = Arc::get_mut(d) {
                                todo.extend(params.iter_mut().filter_map(|p| p.default.as_mut()).map(|x| (x, false)));
                                todo.push((body, false));
                            }
                        }
                        _ => {}
                    }
                }
            }
            // Made while the source is read: no one else holds it yet. Its parameters' defaults
            // as well as its body (`((x = `color: ${v}`) => x)()`; found verifying 10bf35a).
            Expr::Lambda(d) => {
                if let Some(FnDef { params, body, .. }) = Arc::get_mut(d) {
                    todo.extend(params.iter_mut().filter_map(|p| p.default.as_mut()).map(|x| (x, false)));
                    todo.push((body, false));
                }
            }
        }
    }
}

/// What a `${...}` of a style's template puts in, down to its leaves: a literal stays (the
/// program's text), a template too (its own values are `style_values`'), as does css`...` and a
/// value given to `__css_value` already; a branch of a `? :`, `if`, `match`, `??`, `&&` or `||` is
/// looked into (`${big && "x: 1;"}` keeps the string and escapes `big`, whose bool `__css_value`
/// gives back as it is); any other value (a name, a call, a field) is given to `__css_value`. In a
/// loop, not by recursion.
fn css_leaves(x: &mut Expr, line: u32) {
    let mut todo = vec![x];
    while let Some(e) = todo.pop() {
        if css_tag(e) || css_wrapped(e) || matches!(e, Expr::Lit(_) | Expr::Template(_)) {
            continue;
        }
        let looked_into = match &*e {
            Expr::If(..) | Expr::Match(..) | Expr::Coalesce(..) | Expr::Binary(BinOp::And | BinOp::Or, ..) => true,
            Expr::Block(stmts) => matches!(stmts.last(), Some(Stmt::Expr(_))),
            _ => false,
        };
        // A choice whose strings have nothing escaping would change (`${c ?? "black"}`, `${big ? c :
        // "none"}`) is given whole: it writes the same, and is one value worked out as a direct
        // `${v}` is, where each of its values given apart cost a call (third review's speed check).
        let looked_into = looked_into && keeps_text(e);
        if !looked_into {
            let y = std::mem::replace(e, Expr::Lit(Lit::Nil));
            *e = Expr::Call(Box::new(Expr::Ident("__css_value".into(), line)), vec![y], line);
            continue;
        }
        match e {
            Expr::If(_, a, b) => {
                todo.push(&mut **a);
                if let Some(b) = b {
                    todo.push(&mut **b);
                }
            }
            Expr::Match(_, arms, _) => todo.extend(arms.iter_mut().map(|a| &mut a.body)),
            Expr::Coalesce(a, b) | Expr::Binary(_, a, b, _) => {
                todo.push(&mut **a);
                todo.push(&mut **b);
            }
            Expr::Block(stmts) => {
                if let Some(Stmt::Expr(last)) = stmts.last_mut() {
                    todo.push(last);
                }
            }
            _ => {}
        }
    }
}

/// Whether a choice `css_leaves` would look into holds text it must keep as written: a string with
/// a byte escaping changes, a template, or css`...` (whose text the escape would change too).
fn keeps_text(e: &Expr) -> bool {
    let mut todo = vec![e];
    while let Some(e) = todo.pop() {
        match e {
            Expr::Lit(Lit::Str(s)) if s.bytes().any(|b| matches!(b, b'{' | b'}' | b';' | b'\\' | b'&')) => return true,
            Expr::Template(_) => return true,
            _ if css_tag(e) => return true,
            Expr::If(_, a, b) => {
                todo.push(a);
                if let Some(b) = b {
                    todo.push(b);
                }
            }
            Expr::Match(_, arms, _) => todo.extend(arms.iter().map(|a| &a.body)),
            Expr::Coalesce(a, b) | Expr::Binary(BinOp::And | BinOp::Or, a, b, _) => {
                todo.push(a);
                todo.push(b);
            }
            Expr::Block(stmts) => {
                if let Some(Stmt::Expr(last)) = stmts.last() {
                    todo.push(last);
                }
            }
            _ => {}
        }
    }
    false
}

/// `__css_value(x)`, as `css_leaves` writes it.
fn css_wrapped(e: &Expr) -> bool {
    matches!(e, Expr::Call(f, args, _) if args.len() == 1 && matches!(&**f, Expr::Ident(n, _) if n == "__css_value"))
}

/// A tagged css`...`, as the parser writes it: `css(`...`)` whose values are each given to
/// `__css_value` already. An explicit `css(`...`)` call is an ordinary call, its template's values
/// not escaped yet, and its template is walked as any other (third review).
fn css_tag(e: &Expr) -> bool {
    match e {
        Expr::Call(f, args, _) if matches!(&**f, Expr::Ident(n, _) if n == "css") => matches!(args.as_slice(), [a] if css_tag_arg(a)),
        _ => false,
    }
}

/// What a tagged css`...` gives `css`: a template whose every value is given to `__css_value`, or
/// the text of one with none (css`color: red` is `css("color: red")`). Such a call of the builtin
/// `css` makes trusted CSS, on the server (`Interp::eval_call`) and in the browser (`W.csst`), as
/// both its text and its values are safe in a style; any other, `css(v)` say, makes plain text
/// (FEEDBACK79.md, Q-1250, the user's decision; branch feedback72-81).
pub fn css_tag_arg(a: &Expr) -> bool {
    match a {
        Expr::Lit(Lit::Str(_)) => true,
        Expr::Template(parts) => parts.iter().all(|p| match p {
            TPart::Expr(x) => css_wrapped(x),
            TPart::Lit(_) => true,
        }),
        _ => false,
    }
}

/// Whether an element starts an XML answer's markup, where HTML's void names are XML's elements
/// (`<link>` in a feed): a feed's or a sitemap's root (`<rss>`, `<feed>`, `<urlset>`,
/// `<sitemapindex>`), or the outermost element of its markup (`outermost`) with an `xmlns` or an
/// `xmlns:x` that is not HTML's own, as the answer's type takes it (`markup_type` in server.rs).
/// Not `<html>`, `<svg>` or `<math>`, whose rules are HTML's (`crate::foreign`) (FEEDBACK79.md,
/// Q-1259; branch feedback72-81).
fn xml_root(tag: &str, attrs: &[(String, AttrVal)], outermost: bool) -> bool {
    // A view's or component's tag is a call.
    if !tag.starts_with(|c: char| c.is_ascii_lowercase()) {
        return false;
    }
    match tag.to_ascii_lowercase().as_str() {
        // And a feed's or a sitemap's entry, which a helper makes apart (`fn entry(e) =
        // <entry>...</entry>`): none of them is HTML's (found in review).
        "rss" | "feed" | "urlset" | "sitemapindex" | "entry" | "item" | "url" | "sitemap" => true,
        "html" | "svg" | "math" => false,
        _ if !outermost => false,
        _ => attrs.iter().any(|(n, v)| {
            let n = n.to_ascii_lowercase();
            (n == "xmlns" || n.starts_with("xmlns:")) && !matches!(v, AttrVal::Expr(Expr::Lit(Lit::Str(s))) if &**s == "http://www.w3.org/1999/xhtml")
        }),
    }
}
pub(crate) const KEYWORDS: &[&str] = &[
    "let", "fn", "view", "route", "use", "return", "if", "then", "else", "match", "for", "in", "and", "or", "not",
    "true", "false", "null", "nil", "reply", "as", "component", "while",
];
const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "ANY"];
/// A `routes offline` group with no GET route in it: the tag keeps nothing (FEEDBACK67.md, B.2;
/// branch pwa).
const OFFLINE_NO_PAGE: &str = "this `routes offline` group has no GET route: `offline` keeps pages, which are GETs, and its other routes are sent again, never kept";
/// A `routes writes` group with no GET or ANY route in it: the tag says nothing (FEEDBACK70.md,
/// Q-965; branch security).
const WRITES_NO_PAGE: &str = "this `routes writes` group has no GET route (nor an ANY one, which takes GET): `writes` says that a GET's write is meant, and its other routes are expected to write";
/// What starts a line that takes names from a file: the file comes first, so an editor
/// knows them while they are typed (FEEDBACK19.md, Q-156; branch feedback19-fixes).
pub(crate) const IMPORT_WORDS: &[&str] = &["import", "client", "preload", "preconnect"];

/// How deeply expressions, patterns, types and elements may nest. Deeper
/// source is refused here, so that nothing that walks it later (the
/// checker, the interpreter, freeing it) runs out of stack.
pub const MAX_NESTING: u32 = 256;

/// `Parser::arrow_at` when no arrow function's body is about to be read, and when one is whose
/// start is not kept (`e => { ... }`; FEEDBACK87.md, Q-1371; branch feedback86-89).
const NO_ARROW: usize = usize::MAX;
const ARROW_UNKNOWN: usize = usize::MAX - 1;

/// A `>`, `>=` or `/` read as an operator right after an arrow function's block (`Parser::
/// after_arrow`): where, its line, where the arrow starts, whether a fix there is held (the block
/// holds a block or a map of its own, or ends in an operation), and where the operator ends
/// (FEEDBACK87.md, Q-1371; branch feedback86-89).
type Note = (usize, u32, usize, bool, usize);
const TOO_DEEP: &str = "the code nests too deeply";

pub struct Parser {
    lx: Lexer,
    peeked: Option<Token>,
    /// Inside a `type` declaration.
    in_typedef: bool,
    /// While > 0, `name => ...` is not an arrow function: in `for x in xs => body`
    /// the `=>` belongs to the loop.
    no_bare_arrow: u32,
    /// How deeply the code being parsed nests (see `MAX_NESTING`), and the
    /// deepest it went in the function being parsed.
    depth: u32,
    deepest: u32,
    /// What `ternary_ahead` found at each `?`, so that nested ternaries are
    /// looked ahead at once each, not again for every one around them.
    ternaries: std::collections::HashMap<(usize, bool), bool>,
    /// The file being parsed, stamped on its functions and routes.
    file: Option<Arc<str>>,
    /// The component or view whose body is being parsed, for `style`.
    styling: Option<Styling>,
    /// The id of the file's own `style`, which its components' elements carry, and how many of
    /// its `style`s and components there are so far (FEEDBACK37.md, Q-457; branch feedback36-39).
    file_style: Option<String>,
    file_styles: u32,
    components: u32,
    /// A `server fn` is being parsed, which may name its callers; and the names it gave.
    callers_ok: bool,
    callers: Option<Vec<String>>,
    /// The `fn` about to be parsed is a view (`view`, or a capital name).
    view_next: bool,
    /// The elements whose children are being parsed, innermost last: what a
    /// missing end tag is told against (branch editor-end-tags).
    open: Vec<OpenTag>,
    /// The elements still open where the text ended, if it ended inside
    /// markup: what an editor closes at the cursor (see `open_tags_at_end`).
    unclosed_at_end: Option<Vec<OpenTag>>,
    /// The statement being parsed is one of the file's own, at its top
    /// level: where a `routes` group may be (branch route-groups).
    top: bool,
    /// The routes of a group after its first, which the program takes after
    /// the statement that gave them (branch route-groups).
    more: Vec<Stmt>,
    /// The tables declared so far in this file, each with whether its block has a `read:` and a
    /// `write:` rule; and the doors made for the components' calls of them (FEEDBACK114.md,
    /// decisions 2 and 3; branch feedback114-table): those not yet in the program (`doors`),
    /// which takes each before the statement that calls it, and the name of every one made.
    tables: std::collections::HashMap<String, (bool, bool)>,
    doors: Vec<Stmt>,
    door_names: Vec<String>,
    /// The names a component called as a table (`notes.where(...)`) that were no table yet: one
    /// the file declares further down, with its rule, has the file read again with its tables
    /// known from the start (`parse_program`), so that a table may be declared below the
    /// component that calls it; and whether this is that second reading (FEEDBACK114.md,
    /// question 11; branch feedback114-q11).
    missed: Vec<String>,
    again: bool,
    /// The file's `private` names, renamed once it is parsed (src/privacy.rs;
    /// branch public-private), and what their new names end in.
    privates: std::collections::HashSet<String>,
    privacy_tag: String,
    /// The last `use` path read had its extension given here (`LibOptions::implied`).
    implied_ext: bool,
    /// What the block about to be parsed is the body of (an `if`, a `for`), for a `state` in it
    /// (FEEDBACK81.md, Q-1271; branch feedback72-81).
    block_of: &'static str,
    /// An attribute's `{` left open after a handler's block, `onclick={() => { n += 1 }>`, told by
    /// what the parser read, not by the text after it (FEEDBACK87.md, Q-1371, the coordinator's
    /// decision of round 3; branch feedback86-89): where the arrow function whose body is about to
    /// be read starts (its `(`; `ARROW_UNKNOWN` when not known, `NO_ARROW` for none); while its
    /// body in braces is read, the depth that body's own operators are read at and that start; a
    /// `>` or `/` read as an operator right after such a block (`Note`), kept while that operator's
    /// right side is read; and the `{` of a `{ ... }` value whose `}` was wanted where the value
    /// ended. `arrow_block` also holds how many `{` the lexer had read when the block's own `{`
    /// was read, which tells whether the block holds a block or a map of its own (round 4).
    arrow_at: usize,
    arrow_block: Option<(u32, usize, u32)>,
    after_arrow: Option<Box<Note>>,
    brace_wanted: Option<usize>,
    /// A parse that asks whether a fix is taken (`takes_with_brace`), which asks no more.
    trial: bool,
    /// How many notes (`after_arrow`) have been made, for a look ahead to drop one it made.
    notes: u32,
    /// The fix of the last error made with one, to be judged if that error leaves `parse_program`.
    pending: std::cell::RefCell<Option<Box<Pending>>>,
    /// Where the peeked token ends and where the last token taken ends, as character indexes,
    /// and where each top-level `test fn` starts and ends: what `blank_test_fns` blanks out of a
    /// `--binary`'s packed sources (FEEDBACK107.md, Q-1594; branch feedback107-109).
    peeked_end: usize,
    last_end: usize,
    test_spans: Vec<(usize, usize)>,
    /// A function's result type, after `->`, is being parsed: what a mistake in it is told with
    /// (FEEDBACK108.md, Q-1608; branch feedback107-109).
    ret_type: bool,
}

/// An element whose end tag has not been read yet.
#[derive(Debug, Clone)]
pub struct OpenTag {
    pub tag: String,
    /// The line of its `<`.
    pub line: u32,
    /// Just after its start tag's `>`, as a character index, and that line.
    pub end: usize,
    pub end_line: u32,
    /// The indentation of the line it starts on.
    pub indent: String,
    /// It is, or is inside, the root of an XML answer (see `xml_root`; FEEDBACK79.md, Q-1259;
    /// branch feedback72-81).
    pub xml: bool,
}

/// The elements open at the end of `src` (an editor's text up to its
/// cursor), outermost first; None when the text does not end in markup.
/// The parser's own reading, so that markup in `{...}` and text such as
/// `a < b` are told apart as they are when the file runs (branch
/// editor-end-tags).
pub fn open_tags_at_end(src: &str) -> Option<Vec<OpenTag>> {
    let mut p = Parser::new(src);
    // Its error is not shown: no fix of it is tried (`takes_edit`).
    p.trial = true;
    match p.parse_program() {
        Ok(_) => None,
        Err(_) => p.unclosed_at_end.filter(|o| !o.is_empty()),
    }
}

/// `src` with each top-level `test fn` blanked out, its line breaks kept so that every other
/// line keeps its number, and how many there were: `Ok(None)` when it has none, `Err` with the
/// parser's message when it does not parse. Only the spans are blanked, in the text as written,
/// so its line endings, a byte-order mark and a `#!` line stay as they were. A `test` that is a
/// name or inside a string is the parser's to tell, not a search's (FEEDBACK107.md, Q-1594;
/// branch feedback107-109).
pub fn blank_test_fns(src: &str) -> Result<Option<(String, usize)>, String> {
    let mut p = Parser::new(src);
    p.trial = true;
    p.parse_program().map_err(|e| e.msg.to_string())?;
    let mut spans = std::mem::take(&mut p.test_spans);
    spans.sort_unstable();
    spans.dedup();
    if spans.is_empty() {
        return Ok(None);
    }
    // Where each of the lexer's characters is in `src`: it drops a byte-order mark, reads a
    // `#!` line as one line break, and a `\r\n` as one `\n` (`Lexer::new`).
    let mut at: Vec<usize> = Vec::with_capacity(src.len());
    let body = src.strip_prefix('\u{FEFF}').map_or(0, |_| '\u{FEFF}'.len_utf8());
    let mut it = src[body..].char_indices().map(|(i, c)| (i + body, c)).peekable();
    if src[body..].starts_with("#!") {
        for (i, c) in it.by_ref() {
            if c == '\n' || c == '\r' {
                at.push(i);
                if c == '\r' && it.peek().is_some_and(|&(_, n)| n == '\n') {
                    it.next();
                }
                break;
            }
        }
    }
    while let Some((i, c)) = it.next() {
        at.push(i);
        if c == '\r' && it.peek().is_some_and(|&(_, n)| n == '\n') {
            it.next();
        }
    }
    if at.len() != p.lx.text().len() {
        return Err("its text could not be matched to the parser's".into());
    }
    let ranges: Vec<(usize, usize)> = spans
        .iter()
        .filter(|&&(a, b)| a < b && b <= at.len())
        .map(|&(a, b)| (at[a], at.get(b).copied().unwrap_or(src.len())))
        .collect();
    let mut out = String::with_capacity(src.len());
    for (i, c) in src.char_indices() {
        if c != '\n' && c != '\r' && ranges.iter().any(|&(a, b)| i >= a && i < b) {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    Ok(Some((out, spans.len())))
}

/// What a `use` that takes a Quillo file under one name is told (FEEDBACK108.md, Q-1618; branch
/// feedback107-109).
fn one_name(path: &str) -> String {
    format!("a file's names are taken one by one, not under one name: `import {0} use price, rate`, or `use {0}` for all of them", path)
}

/// Where the `}` of an attribute's `{` at `open` may go when left out: before each `>` (or `/>`) on
/// its line outside brackets and strings that is no `=>`, `->`, `>=` or `>>`, in order; none
/// where its `}` is on the line (FEEDBACK108.md, Q-1617; branch feedback107-109).
fn tag_ends_on_line(text: &[char], open: usize) -> Vec<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut found = Vec::new();
    let mut i = open + 1;
    while let Some(&c) = text.get(i) {
        if c == '\n' {
            break;
        }
        match quote {
            Some(q) => {
                if c == '\\' {
                    i += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' | '`' => quote = Some(c),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    if depth < 0 {
                        return Vec::new();
                    }
                }
                '>' if depth == 0 && !matches!(text.get(i - 1), Some('=' | '-' | '>')) && !matches!(text.get(i + 1), Some('=' | '>')) => {
                    found.push(if text.get(i - 1) == Some(&'/') { i - 1 } else { i });
                }
                _ => {}
            },
        }
        i += 1;
    }
    found
}

/// The bracket that closes `open`.
fn closing(open: char) -> char {
    match open {
        '(' => ')',
        '[' => ']',
        _ => '}',
    }
}

/// ` of `if``, ` of `fn total``: what the `{` at `pos` is the body of, by the words its line
/// starts with, when nothing else on that line before it is open; or nothing (FEEDBACK108.md,
/// Q-1613; branch feedback107-109).
fn opened_by(text: &[char], pos: usize) -> String {
    if text.get(pos) != Some(&'{') {
        return String::new();
    }
    let start = text[..pos].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
    let before: String = text[start..pos].iter().collect();
    let line = before.trim().trim_start_matches('}').trim_start();
    if line.contains(['{', '[']) || line.matches('(').count() != line.matches(')').count() || line.contains(" = ") || line.ends_with('=') {
        return String::new();
    }
    let mut words = line.split_whitespace();
    let first = words.next().unwrap_or("");
    fn name(w: Option<&str>) -> Option<&str> {
        w.map(|w| w.split(['(', '<']).next().unwrap_or("")).filter(|w| !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || c == '_'))
    }
    match first {
        "if" | "else" | "for" | "while" | "match" => format!(" of `{}`", first),
        "fn" | "view" | "component" | "type" => name(words.next()).map_or(String::new(), |n| format!(" of `{} {}`", first, n)),
        "server" if words.next() == Some("fn") => name(words.next()).map_or(String::new(), |n| format!(" of `server fn {}`", n)),
        "route" => {
            let shown: String = line.chars().take(40).collect();
            format!(" of `{}`", shown.trim_end())
        }
        _ => String::new(),
    }
}

/// Whether a parse error `msg` is one more input could mend: the input ended inside a statement,
/// with a bracket left open or an operator last (`parse_program`'s words for each),
/// for the REPL to read on (FEEDBACK108.md, Q-1613; branch feedback107-109).
pub fn wants_more(msg: &str) -> bool {
    msg.contains("end of input") || msg.ends_with("and nothing follows it") || (msg.contains(" is never closed: add `") && (msg.ends_with("where it ends") || msg.ends_with("where its block ends")))
}

/// The column of `pos` on its line, in characters.
fn col_at(text: &[char], pos: usize) -> u32 {
    text[..pos].iter().rev().take_while(|c| **c != '\n').count() as u32
}

/// Only spaces come before `pos` on its line.
fn starts_line(text: &[char], pos: usize) -> bool {
    text[..pos].iter().rev().take_while(|c| **c != '\n').all(|c| *c == ' ' || *c == '\t')
}

/// A line that starts a new declaration at its first column (`route GET
/// /x`, `fn f(`, `view Page`...): markup left open runs into it. Written to
/// its shape, as markup may start a line with a plain word.
pub(crate) fn starts_declaration(line: &[char]) -> bool {
    if line.first().map_or(true, |c| c.is_whitespace()) {
        return false;
    }
    let line: String = line.iter().take(80).collect();
    let mut words = line.split_whitespace();
    let (Some(first), Some(second)) = (words.next(), words.next()) else { return false };
    let name = |w: &str| w.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_');
    let upper = |w: &str| w.chars().next().is_some_and(char::is_uppercase);
    match first {
        // Past the tags of `route offline GET /menu` and `route writes GET /confirm`, in either
        // order (FEEDBACK70.md, Q-965; branch security).
        "route" => {
            let mut method = Some(second);
            for _ in 0..2 {
                if matches!(method, Some("offline" | "writes")) {
                    method = words.next();
                }
            }
            method.is_some_and(|m| m.chars().all(|c| c.is_ascii_uppercase()))
        }
        "view" | "component" | "type" => upper(second),
        "fn" => name(second) && line.contains('('),
        "server" => second == "fn",
        "let" => name(second) && line.contains('='),
        // `use "lib.qwe"`, `use lib/auth`, `use * from ...`, `use a, b from x.qwer` (branch use-editor).
        "use" => second.starts_with('"') || second == "*" || second.contains(['/', '\\', '.']) || line.contains(" from ") || words.next().is_none(),
        "service" => name(second),
        "import" | "client" | "preload" | "preconnect" => import_line(&line),
        _ => false,
    }
}

/// Whether a line, as written, starts an `import` or one of its browser kin: told by its
/// shape, as these words are names too (FEEDBACK19.md, Q-156; branch feedback19-fixes).
pub(crate) fn import_line(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let (Some(first), Some(second)) = (words.next(), words.next()) else { return false };
    let path = second.starts_with('"') || (second.contains(['/', '\\', '.']) && second.chars().any(char::is_alphanumeric));
    IMPORT_WORDS.contains(&first) && (path || second == "module" || words.any(|w| w == "use"))
}

/// The start of the name of the function a file's `style` is kept in.
pub const FILE_STYLE: &str = "__file_style_";

/// The mark of a file's style: from its path, so the same on the server and in the browser.
fn file_style_id(file: Option<&str>) -> String {
    crate::ast::style_id(file, FILE_STYLE)
}

/// A style in a body that writes no element of its own, only components and views, as
/// `view V() { style global css; <Inner/> }`: nothing on the page carries its mark, which is
/// how a page's sheet is chosen, so its `__style` names it, to be noted as it runs
/// (FEEDBACK28.md, Q-345; branch feedback29-fixes).
fn name_unmarked_styles(body: &mut Expr, styling: Option<Styling>) {
    let Some(Styling { scope: Some(id), marked: 0, .. }) = styling else { return };
    let Expr::Block(stmts) = body else { return };
    for s in stmts {
        if let Stmt::Expr(Expr::Call(f, args, _)) = s {
            if matches!(&**f, Expr::Ident(n, _) if n == "__style") {
                if args.len() == 1 {
                    args.push(Expr::Lit(Lit::Nil));
                }
                args.push(Expr::Lit(Lit::Str(id.as_str().into())));
            }
        }
    }
}

/// A component's or view's own CSS (FEEDBACK8.md, Q-067; branch
/// feedback8-fixes): after `style ...` in its body, each element it writes
/// carries `data-q-<id>`, on the server and in the browser alike, and its
/// rules are made to need it.
struct Styling {
    owner: String,
    may: bool,
    /// A component's body, or a helper's inside one: its elements carry the file's style's mark.
    component: bool,
    params: Vec<String>,
    /// A component's own values that have a table's name, from where each is declared on: its
    /// `state`, a `let`, a `for`'s item, a function's parameter. Such a name is that value there
    /// and no table (FEEDBACK114.md, decisions 2 and 3; branch feedback114-table).
    locals: Vec<String>,
    scope: Option<String>,
    /// Elements written so far: a `style` comes before them.
    els: u32,
    /// Those that carry its mark: not a component's or view's tag.
    marked: u32,
}

fn can_start_expr(t: &Tok) -> bool {
    match t {
        Tok::Int(_)
        | Tok::Float(_)
        | Tok::Dec(_)
        | Tok::Str(_)
        | Tok::LParen
        | Tok::LBracket
        | Tok::LBrace
        | Tok::Minus
        | Tok::Bang
        | Tok::Lt => true,
        Tok::Ident(k) => !matches!(k.as_str(), "else" | "then" | "and" | "or" | "in" | "as"),
        _ => false,
    }
}

/// A name `p` binds more than once, if one is: alternatives each bind their own (FEEDBACK55.md,
/// Q-785; branch feedback55). A record's field that only tests a type binds the field's name as
/// well, but such names may be the same: `{ user.id: int, order.id: int }` tests two ids, which
/// is no name written twice (found in review); a name written out may be none of them.
fn bound_twice(p: &Pattern) -> Option<String> {
    bound_twice_in(p, false)
}

/// `bound_twice`, for a route's patterns where `request`: there a field in `json` that is a list of
/// one pattern not a type test (`pairs: [{ k: str }]`) binds its own name and none of its item's
/// (FEEDBACK108.md, Q-1677; branch feedback107-109; user decision 2026-12-04).
fn bound_twice_in(p: &Pattern, request: bool) -> Option<String> {
    // Each name, and whether it is written out (`x`, `as x`, `..x`), not a tested field's.
    fn put(n: &str, written: bool, out: &mut Vec<(String, bool)>) -> Option<String> {
        if out.iter().any(|(m, w)| m == n && (written || *w)) {
            return Some(n.to_string());
        }
        out.push((n.to_string(), written));
        None
    }
    // `json`: 0 outside a request, 1 at a request pattern, 2 inside its `json`.
    fn names(p: &Pattern, out: &mut Vec<(String, bool)>, json: u8) -> Option<String> {
        match p {
            Pattern::Wild | Pattern::Lit(_) | Pattern::Type(_) => None,
            Pattern::Bind(n) => put(n.as_str(), true, out),
            Pattern::As(q, n) if json == 2 && q.is_json_item_list() => put(n, true, out),
            Pattern::As(q, n) => names(q, out, json).or_else(|| put(n, true, out)),
            Pattern::List(items, rest) => items.iter().find_map(|q| names(q, out, json)).or_else(|| match rest {
                Some(Some(n)) => put(n, true, out),
                _ => None,
            }),
            Pattern::Record(fields) => fields.iter().find_map(|f| {
                let j = if json == 2 || (json == 1 && f.path[0] == "json") { 2 } else { 0 };
                match f.path.last() {
                    Some(n) if f.pat.is_type_test() || (j == 2 && f.pat.is_json_item_list()) => put(n, false, out),
                    _ => names(&f.pat, out, j),
                }
            }),
            Pattern::Alt(ps) => {
                let before = out.len();
                let mut all: Vec<(String, bool)> = Vec::new();
                for q in ps {
                    let mut own = out[..before].to_vec();
                    if let Some(n) = names(q, &mut own, json) {
                        return Some(n);
                    }
                    for (n, w) in own.drain(before..) {
                        match all.iter_mut().find(|(m, _)| *m == n) {
                            Some(kept) => kept.1 |= w,
                            None => all.push((n, w)),
                        }
                    }
                }
                for (n, w) in all {
                    if let Some(d) = put(&n, w, out) {
                        return Some(d);
                    }
                }
                None
            }
        }
    }
    names(p, &mut Vec::new(), u8::from(request))
}

/// The names that more than one field `p` tests binds, each with those fields' paths and the
/// first one's test: `{ user.id: int, order.id: int }` binds `id` twice so, which is no mistake
/// until `id` is used, and then the last field's is the one taken (found in review). Alternatives
/// each bind their own.
fn tested_twice(p: &Pattern) -> Vec<(String, Vec<String>, String)> {
    tested_twice_in(p, false)
}

/// `tested_twice`, for a route's patterns where `request` (see `bound_twice_in`).
fn tested_twice_in(p: &Pattern, request: bool) -> Vec<(String, Vec<String>, String)> {
    fn test_text(p: &Pattern) -> String {
        match p {
            Pattern::Type(t) => t.clone(),
            Pattern::Lit(Lit::Nil) => "null".into(),
            Pattern::Alt(ps) => ps.iter().map(test_text).collect::<Vec<_>>().join(" | "),
            Pattern::List(items, _) => format!("[{}]", items.iter().map(test_text).collect::<Vec<_>>().join(", ")),
            _ => "...".into(),
        }
    }
    fn names(p: &Pattern, at: &[String], out: &mut Vec<(String, String, String)>, json: u8) {
        match p {
            Pattern::As(q, _) if json == 2 && q.is_json_item_list() => {}
            Pattern::As(q, _) => names(q, at, out, json),
            Pattern::List(items, _) => items.iter().for_each(|q| names(q, at, out, json)),
            Pattern::Alt(ps) => {
                if let Some(q) = ps.first() {
                    names(q, at, out, json);
                }
            }
            Pattern::Record(fields) => {
                for f in fields {
                    let mut path = at.to_vec();
                    path.extend(f.path.iter().cloned());
                    let j = if json == 2 || (json == 1 && f.path[0] == "json") { 2 } else { 0 };
                    match f.path.last() {
                        Some(n) if f.pat.is_type_test() || (j == 2 && f.pat.is_json_item_list()) => out.push((n.clone(), path.join("."), test_text(&f.pat))),
                        _ => names(&f.pat, &path, out, j),
                    }
                }
            }
            _ => {}
        }
    }
    let mut all = Vec::new();
    names(p, &[], &mut all, u8::from(request));
    let mut out: Vec<(String, Vec<String>, String)> = Vec::new();
    for (n, path, test) in all {
        match out.iter_mut().find(|(m, _, _)| *m == n) {
            Some(e) => e.1.push(path),
            None => out.push((n, vec![path], test)),
        }
    }
    out.retain(|(_, paths, _)| paths.len() > 1);
    out
}

/// Refused where a name more than one tested field of `p` binds is used in `uses`: which field's
/// it is cannot be told (see `tested_twice`).
fn tested_once(p: &Pattern, uses: &[&Expr], line: u32) -> PResult<()> {
    tested_once_in(p, false, uses, line)
}

/// `tested_once`, for a route's patterns where `request` (see `bound_twice_in`).
fn tested_once_in(p: &Pattern, request: bool, uses: &[&Expr], line: u32) -> PResult<()> {
    for (n, paths, test) in tested_twice_in(p, request) {
        let mut used = false;
        for u in uses {
            crate::check::walk_expr(u, &mut |e| used |= matches!(e, Expr::Ident(m, _) if m.as_str() == n));
        }
        if used {
            let first = &paths[0];
            return Err(QuilloError::new(format!(
                "`{}` is bound by each field tested here that ends in it, {}, and the last one's value is taken: name the one you mean with `as`, `{}: {} as {}_{}`",
                n,
                paths.iter().map(|p| format!("`{}`", p)).collect::<Vec<_>>().join(" and "),
                first,
                test,
                first.split('.').rev().nth(1).unwrap_or("first"),
                n,
            ), line));
        }
    }
    Ok(())
}

/// `p`, written at `line`, refused if it binds a name twice: such a pattern matched anything, the
/// last part's value kept, and `[x, x]` took `[1, 2]` (FEEDBACK55.md, Q-785; branch feedback55).
/// Refused as Python and Rust refuse it. Where braces may be a pattern or a block (a route's
/// body), only once they are taken for a pattern (found in review: `{ ok \n ok }` is a block).
fn bound_once(p: &Pattern, line: u32) -> PResult<()> {
    match bound_twice(p) {
        Some(n) => Err(QuilloError::new(format!("`{}` is bound twice in this pattern: to test that two parts are equal, use `[{}, {}2] if {} == {}2`", n, n, n, n, n), line)),
        None => Ok(()),
    }
}

/// `fn f(x: int)`, as a message shows the function being written (FEEDBACK108.md, Q-1608;
/// branch feedback107-109).
fn fn_head(name: &str, params: &[Param]) -> String {
    let ps: Vec<String> = params.iter().map(|p| match &p.ty {
        Some(t) => format!("{}: {}", p.name, t.text()),
        None => p.name.to_string(),
    }).collect();
    format!("fn {}({})", name, ps.join(", "))
}

/// What a path parameter's type may be; `path` takes the rest of the path, and comes last.
const PATH_TYPES: &[&str] = &["int", "float", "dec", "num", "str", "date", "path"];

/// The type meant by `t`, another language's name for it too; `str` where it is none, or not
/// written.
fn path_type_or_str(t: Option<&str>) -> &str {
    t.map(path_type_meant).filter(|t| PATH_TYPES.contains(t)).unwrap_or("str")
}

/// What is said of a path's piece written `wrote`, which Quillo writes `now`.
fn not_written(now: &str, wrote: &str) -> String {
    let (what, under) = if now.ends_with(":path") { ("the rest of the path", "files") } else { ("a path parameter", "users") };
    format!("{} is written `{1}`, as in `/{2}/{1}`, not `{3}`", what, now, under, wrote)
}

/// A path's piece written as 0.9.3 and before wrote it (`:id(int)`, `*rest`), where it is in
/// its file, and as it is written now (`id:int`, `rest:path`): what `quillo fix` writes
/// (FEEDBACK127.md, Q-2073; branch feedback123-130).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PathFix {
    pub line: u32,
    /// Where the piece starts in its line, in characters.
    pub col: usize,
    pub old: String,
    pub new: String,
}

thread_local! {
    /// While `quillo fix` reads a program on this thread: the old pieces met, which are then no
    /// errors. `None` at any other time, and on every other thread. Asked only where a path has
    /// an old piece, never on a path written as it is now.
    static PATH_FIXES: std::cell::RefCell<Option<Vec<PathFix>>> = const { std::cell::RefCell::new(None) };
}

/// Starts (`true`) or ends (`false`) the noting of old path pieces on this thread, for
/// `quillo fix`; what was noted since it started, each piece once, in the order of the text.
pub fn noting_path_fixes(on: bool) -> Vec<PathFix> {
    let mut noted = PATH_FIXES.with(|f| f.replace(on.then(Vec::new))).unwrap_or_default();
    noted.sort();
    noted.dedup();
    noted
}

/// A path parameter's type as written elsewhere (`integer`, `string`), as `id:int` takes it.
fn path_type_meant(t: &str) -> &str {
    match t {
        "integer" | "long" | "i64" | "i32" | "Int" | "Integer" => "int",
        "number" => "num",
        "string" | "text" | "String" | "Str" | "uuid" => "str",
        "double" | "f64" | "f32" | "real" | "Float" | "Double" => "float",
        "decimal" => "dec",
        other => other,
    }
}

fn lit_string(parts: Vec<StrPart>) -> Option<String> {
    let mut s = String::new();
    for p in parts {
        match p {
            StrPart::Lit(x) => s.push_str(&x),
            StrPart::Expr(..) => return None,
        }
    }
    Some(s)
}

/// What a fixed piece of a route's path may hold: letters, digits, `-._~%`, and the others a
/// URL's path takes as they are, `@+!$&` (`/a@b`, `/c++`), where `@` was refused
/// (FEEDBACK53.md, Q-683; branch main). `=`, `,`, `;`, `'`, `(`, `)` and `*` stay out, as the
/// route line gives them meanings of its own.
fn is_path_char(c: char) -> bool {
    c.is_alphanumeric() || "-._~%@+!$&".contains(c)
}

/// What a path written without quotes may have: past its first character, what an
/// address has as well. `:`, `@` and `+`, as in `https://cdn.example/chart@4/chart.js`
/// (branch js-libraries); `?bundle&v=2#x` and `[::1]` (branch library-hints).
pub(crate) fn is_use_path_char(c: char, first: bool) -> bool {
    is_path_char(c) || c == '/' || c == '\\' || (!first && matches!(c, ':' | '@' | '+' | '?' | '=' | '&' | '#' | '[' | ']'))
}

/// The name `callee` calls as a table would be called, `notes` of `notes.where`: a name and one
/// of a table's six calls (FEEDBACK114.md, question 11; branch feedback114-q11).
#[inline]
fn may_be_a_table(callee: &Expr) -> Option<&str> {
    match callee {
        Expr::Field(on, call, _) if matches!(call.as_str(), "find" | "where" | "count" | "insert" | "update" | "delete") => match &**on {
            Expr::Ident(table, _) => Some(&**table),
            _ => None,
        },
        _ => None,
    }
}

impl Parser {
    pub fn new(src: &str) -> Self {
        Self::with_line(src, 1)
    }

    pub fn with_line(src: &str, line: u32) -> Self {
        Parser { lx: Lexer::new(src, line), peeked: None, in_typedef: false, no_bare_arrow: 0, depth: 0, deepest: 0, ternaries: Default::default(), file: None, styling: None, file_style: None, file_styles: 0, components: 0, callers_ok: false, callers: None, view_next: false, open: Vec::new(), unclosed_at_end: None, top: false, more: Vec::new(), tables: Default::default(), doors: Vec::new(), door_names: Vec::new(), missed: Vec::new(), again: false,
                 privates: Default::default(), privacy_tag: crate::privacy::tag(None, src), implied_ext: false, block_of: "",
                 arrow_at: NO_ARROW, arrow_block: None, after_arrow: None, brace_wanted: None, trial: false, notes: 0, pending: Default::default(),
                 peeked_end: 0, last_end: 0, test_spans: Vec::new(), ret_type: false }
    }

    /// Records `file` on the functions and routes parsed (see `FnDef::file`).
    pub fn in_file(mut self, file: Option<Arc<str>>) -> Self {
        if let Some(f) = &file {
            self.privacy_tag = crate::privacy::tag(Some(f), "");
        }
        self.file = file;
        self
    }

    /// The tables the file takes from other files, by the names it calls them, each with whether
    /// its block has a `read:` and a `write:` rule: a component of this file calls them through
    /// doors as it does the file's own (src/modules.rs, `Links::tables`; FEEDBACK114.md,
    /// question 11; branch feedback114-q11).
    pub fn with_tables(mut self, seen: Option<&std::collections::HashMap<String, (bool, bool)>>) -> Self {
        if let Some(seen) = seen {
            self.tables.extend(seen.iter().map(|(n, rules)| (n.clone(), *rules)));
        }
        self
    }

    /// A component's call that may be a table's, of a name that is no table here (yet).
    #[cold]
    #[inline(never)]
    fn note_missed(&mut self, table: &str) {
        if !self.again && !self.missed.iter().any(|m| m == table) {
            self.missed.push(table.to_string());
        }
    }

    // ---- token helpers -------------------------------------------------

    /// The block of `table books: Book { author: authors, editor: authors by edited_by }`, after
    /// its `{`: each line names a relation, the table its rows belong to and, after `by`, the
    /// column that holds that table's `id` (`author_id` for `author` where none is said). Written
    /// as a map from the relation's name to `{ table, by }` (FEEDBACK114.md, question 7, form B;
    /// branch feedback114-table).
    fn table_block(&mut self, table: &str, ty: &str) -> PResult<Vec<(String, Expr)>> {
        let mut out: Vec<(String, Expr)> = Vec::new();
        loop {
            while matches!(self.peek()?, Tok::Newline | Tok::Semi | Tok::Comma) {
                self.next()?;
            }
            let line = self.line()?;
            let shape = || format!("a line of `table {}: {}`'s block is a relation, `author: authors` or `author: authors by writer_id`, or a rule, `read: all`", table, ty);
            let name = match self.peek()? {
                Tok::RBrace => {
                    self.next()?;
                    return Ok(out);
                }
                Tok::Ident(n) => n,
                Tok::Eof => return Err(QuilloError::new(format!("`table {}: {} {{` is not closed with `}}`", table, ty), line)),
                _ => return Err(QuilloError::new(shape(), line)),
            };
            self.next()?;
            if !self.at(&Tok::Colon)? {
                return Err(QuilloError::new(shape(), line));
            }
            self.next()?;
            // `read: all`, `write: { owner: session().user }`: who may call the table from a
            // component, and for which rows (decision 3). The map is made at each call, on the
            // server: written as a function of no argument.
            if name == "read" || name == "write" {
                let said = || format!("`{}:` in `table {}: {}`'s block is the rule of the table's calls in a component: `{}: all` for every row, or the columns a row must have, `{}: {{ owner: session().user }}`", name, table, ty, name, name);
                let rule = match self.peek()? {
                    Tok::Ident(w) if w == "all" && self.line()? == line => {
                        self.next()?;
                        Expr::Lit(Lit::Str("all".into()))
                    }
                    Tok::LBrace if self.line()? == line => {
                        let (made, nesting) = self.measured(|p| p.parse_expr())?;
                        match &made {
                            Expr::Map(m) if !m.is_empty() => arrow(Vec::new(), None, (made, nesting), line, self.file.clone()),
                            _ => return Err(QuilloError::new(said(), line)),
                        }
                    }
                    _ => return Err(QuilloError::new(said(), line)),
                };
                if !matches!(self.peek()?, Tok::Newline | Tok::Semi | Tok::Comma | Tok::RBrace | Tok::Eof) {
                    return Err(QuilloError::new(said(), line));
                }
                let key = format!("${}", name);
                if out.iter().any(|(k, _)| *k == key) {
                    return Err(QuilloError::new(format!("`table {}: {}` names `{}` twice", table, ty, name), line));
                }
                out.push((key, rule));
                continue;
            }
            let target = match self.peek()? {
                Tok::Ident(t) if self.line()? == line && !KEYWORDS.contains(&t.as_str()) => t,
                _ => return Err(QuilloError::new(format!("`{}:` in `table {}: {}`'s block is followed by the table those rows are in: `{}: authors`", name, table, ty, name), line)),
            };
            self.next()?;
            let mut by = format!("{}_id", name);
            if matches!(self.peek()?, Tok::Ident(b) if b == "by") && self.line()? == line {
                self.next()?;
                by = match self.peek()? {
                    Tok::Ident(c) if self.line()? == line => c.to_string(),
                    _ => return Err(QuilloError::new(format!("`by` is followed by the column of `{}` that holds the `id` of a row of `{}`: `{}: {} by writer_id`", table, target, name, target), line)),
                };
                self.next()?;
            }
            if !matches!(self.peek()?, Tok::Newline | Tok::Semi | Tok::Comma | Tok::RBrace | Tok::Eof) {
                return Err(QuilloError::new(shape(), line));
            }
            if out.iter().any(|(k, _)| *k == *name) {
                return Err(QuilloError::new(format!("`table {}: {}` names `{}` twice", table, ty, name), line));
            }
            let rel = vec![("table".to_string(), Expr::Lit(Lit::Str(target.as_str().into()))), ("by".to_string(), Expr::Lit(Lit::Str(by.as_str().into())))];
            out.push((name.to_string(), Expr::Map(rel.into())));
        }
    }

    /// A table's call written in a component, `notes.where({ done: shown })`, made a door: a
    /// `server fn` of this file whose body is the call with its columns as written and its
    /// values as parameters, and here a call of that function with the values. So the browser
    /// sends a door's name and values, never a table, a column or a filter's shape, and the door
    /// is one as any `server fn` is: the same address, the same check of where a request comes
    /// from, the same lists (`quillo confirm`, the policy). The door's call of the table is
    /// `$where`, which holds the rows to the table's `read:` or `write:` rule (src/table.rs).
    /// A call of a table with no such rule is left as written, for `quillo check` to refuse
    /// (FEEDBACK114.md, decisions 2 and 3; branch feedback114-table).
    /// A component's own value is declared under `names`: one that is a table's name is that
    /// value from here on in the component, and its calls are the value's (`state notes =
    /// live(notes.where())`, then `notes.find((n) => n.done)` on the list). Said once the
    /// value it is given is read, where the name was still the table. A `state` or a `let`
    /// holds to the component's end, whatever block declared it (a call of the table after
    /// it is left as written, which `quillo check` refuses); a `for`'s item and a function's
    /// parameter to the end of that body: what is given back is how many names were hidden
    /// before, for `shows_tables` (FEEDBACK114.md, decisions 2 and 3; branch feedback114-table).
    fn hides_tables<'n>(&mut self, names: impl Iterator<Item = &'n str>) -> usize {
        if self.tables.is_empty() {
            return 0;
        }
        let Some(s) = self.styling.as_mut().filter(|s| s.component) else { return 0 };
        let before = s.locals.len();
        for n in names {
            if self.tables.contains_key(n) {
                s.locals.push(n.to_string());
            }
        }
        before
    }

    /// The end of a body whose names `hides_tables` hid: the tables they hid are tables again.
    fn shows_tables(&mut self, before: usize) {
        if let Some(s) = self.styling.as_mut().filter(|s| s.locals.len() > before) {
            s.locals.truncate(before);
        }
    }

    fn table_door(&mut self, callee: Box<Expr>, mut args: Vec<Expr>, line: u32) -> PResult<Expr> {
        // `live(notes.where(...))`, the door inside made already: `live(door, values...)`.
        if matches!(&*callee, Expr::Ident(l, _) if &**l == "live") && args.len() == 1 {
            let is_door = |d: &Expr| matches!(d, Expr::Ident(d, _) if self.door_names.iter().any(|n| **n == **d));
            if matches!(&args[0], Expr::Call(door, _, _) if is_door(door)) {
                if let Some(Expr::Call(door, values, _)) = args.pop() {
                    args.push(*door);
                    args.extend(values);
                }
            }
            return Ok(Expr::Call(callee, args, line));
        }
        let named = match &*callee {
            Expr::Field(on, call, _) => match &**on {
                Expr::Ident(table, _) => self.tables.get(&**table).map(|rules| (table.to_string(), call.clone(), *rules)),
                _ => None,
            },
            _ => None,
        };
        let Some((table, call, (read, write))) = named else {
            if let Some(t) = may_be_a_table(&callee) {
                self.note_missed(t);
            }
            return Ok(Expr::Call(callee, args, line));
        };
        let ruled = match call.as_str() {
            "find" | "where" | "count" => read,
            "insert" | "update" | "delete" => write,
            _ => false,
        };
        // A call of a table with no rule for it is `quillo check`'s to refuse; and the
        // component's own value of that name is not the table.
        if !ruled || self.styling.as_ref().is_some_and(|s| s.params.iter().chain(&s.locals).any(|p| *p == table)) {
            return Ok(Expr::Call(callee, args, line));
        }
        // The values the browser sends, in the order written; the call's shape, for the name.
        let mut values: Vec<Expr> = Vec::new();
        let mut shape = format!("{}\0{}.{}", self.file.as_deref().unwrap_or(""), table, call);
        let fixed = |what: &str| QuilloError::new(format!("in a component `{}.{}` takes {} written out, `{{ done: shown }}`: its columns are fixed in the source, and only their values come from the browser (a `server fn` can build one)", table, call, what), line);
        // Which arguments are maps of columns, and what each is called.
        let maps: &[(usize, &str)] = match call.as_str() {
            "where" => &[(0, "its filter"), (1, "its options")],
            "count" => &[(0, "its filter")],
            "insert" => &[(0, "the row")],
            "update" => &[(1, "the fields")],
            _ => &[],
        };
        let mut body: Vec<Expr> = Vec::with_capacity(args.len());
        for (i, a) in args.into_iter().enumerate() {
            shape.push('\0');
            let what = maps.iter().find(|(at, _)| *at == i).map(|(_, w)| *w);
            body.push(match (what, a) {
                (Some(_), Expr::Lit(Lit::Nil)) => {
                    shape.push_str("null");
                    Expr::Lit(Lit::Nil)
                }
                (Some(what), Expr::Map(m)) => {
                    let mut out = Vec::with_capacity(m.len());
                    for (k, v) in m {
                        shape.push_str(&k);
                        shape.push('=');
                        // What is written out stays in the door: a value, the columns of an order,
                        // the relations to bring. Anything else is a value the browser sends.
                        let literal = match &v {
                            Expr::Lit(l) => Some(format!("{:?}", l)),
                            Expr::List(items) if items.iter().all(|x| matches!(x, Expr::Lit(_))) => Some(format!("{:?}", items.iter().map(|x| if let Expr::Lit(l) = x { format!("{:?}", l) } else { String::new() }).collect::<Vec<_>>())),
                            _ => None,
                        };
                        if what == "its options" && literal.is_none() && matches!(k.as_str(), "order" | "with") {
                            return Err(QuilloError::new(format!("in a component `{}.where`'s `{}` is written out, `{}: \"{}\"`: what a visitor may order by or bring is fixed in the source", table, k, k, if k == "order" { "-id" } else { "author" }), line));
                        }
                        match literal {
                            Some(l) => {
                                shape.push_str(&l);
                                out.push((k, v));
                            }
                            None => {
                                shape.push('?');
                                let p = format!("v{}", values.len());
                                values.push(v);
                                out.push((k, Expr::Ident(p.as_str().into(), line)));
                            }
                        }
                        shape.push(';');
                    }
                    Expr::Map(out.into())
                }
                (Some(what), _) => return Err(fixed(what)),
                (None, a) => {
                    shape.push('?');
                    let p = format!("v{}", values.len());
                    values.push(a);
                    Expr::Ident(p.as_str().into(), line)
                }
            });
        }
        // FNV-1a over the shape: the same call is the same door on every start, and a page made
        // before an edit finds its door or none, never another's.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in shape.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
        }
        let name = format!("__{}_{}_{:016x}", table, call, h);
        if !self.door_names.contains(&name) {
            self.door_names.push(name.clone());
            let params = (0..values.len()).map(|i| Param { name: format!("v{}", i).as_str().into(), ty: None, default: None }).collect();
            let on = Expr::Field(Box::new(Expr::Ident(table.as_str().into(), line)), format!("${}", call), line);
            let made = Expr::Call(Box::new(on), body, line);
            self.doors.push(Stmt::Fn(Arc::new(FnDef { name: name.clone(), params, ret: None, err: None, effects: None, server: true, mcp: false, component: false, test: false, body: made, line, nesting: 4, file: self.file.clone(), doc: None, hot: Default::default(), request_use: Default::default(), runs_by_itself: Default::default(), run: crate::script::parsing_run() })));
        }
        Ok(Expr::Call(Box::new(Expr::Ident(name.as_str().into(), line)), values, line))
    }

    fn peek(&mut self) -> PResult<Tok> {
        Ok(self.peek_ref()?.tok.clone())
    }

    /// The next token, looked at where it is. `line`, `at` and `at_kw` took a copy of it (`peek`),
    /// a name's or a text's allocated and freed again, at each look; with `at` no longer inlined,
    /// 0.8.11's parse of a small program took a third more instructions than 0.8.10's (196,000 to
    /// 262,000). Looked at in place, a check of quillolang.org's site takes 6.2% fewer than
    /// 0.8.11's did, 6.8% fewer than 0.8.10's (the release benchmark of 0.8.11; branch
    /// feedback82-85).
    fn peek_ref(&mut self) -> PResult<&Token> {
        if self.peeked.is_none() {
            self.peeked = Some(self.lx.next_token()?);
            self.peeked_end = self.lx.pos;
        }
        Ok(self.peeked.as_ref().unwrap())
    }

    fn line(&mut self) -> PResult<u32> {
        Ok(self.peek_ref()?.line)
    }

    fn next(&mut self) -> PResult<Token> {
        match self.peeked.take() {
            Some(t) => {
                self.last_end = self.peeked_end;
                Ok(t)
            }
            None => {
                let t = self.lx.next_token();
                self.last_end = self.lx.pos;
                t
            }
        }
    }

    fn at(&mut self, t: &Tok) -> PResult<bool> {
        // The kinds first, in line: nearly every question here is of a token of another kind,
        // and `Tok`'s `==` is a function of its own whenever the compiler's units fall that
        // way. They did with the language server's part of FEEDBACK124's step 3, which touches
        // no parser: 43,201 calls and 0.7% of a check of 200 functions, found by a processor
        // trace of both builds. The answer is the same: `==` compares the kinds first too
        // (FEEDBACK124.md, step 3; branch feedback123-130).
        let tok = &self.peek_ref()?.tok;
        Ok(std::mem::discriminant(tok) == std::mem::discriminant(t) && tok == t)
    }

    fn eat(&mut self, t: &Tok) -> PResult<bool> {
        if self.at(t)? {
            self.next()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect(&mut self, t: &Tok, what: &str) -> PResult<Token> {
        let tok = self.next()?;
        if &tok.tok == t {
            Ok(tok)
        } else {
            Err(QuilloError::new(format!("expected {}, found {}", what, tok.tok.describe()), tok.line))
        }
    }

    fn at_kw(&mut self, kw: &str) -> PResult<bool> {
        Ok(matches!(&self.peek_ref()?.tok, Tok::Ident(k) if k == kw))
    }

    fn eat_kw(&mut self, kw: &str) -> PResult<bool> {
        if self.at_kw(kw)? {
            self.next()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// `mcp` with a name after it on its line, after `fn`, `server fn`, `view` or `component`:
    /// the tag of a tool, taken. `fn mcp(x)` is a function named `mcp`, `fn mcp mcp()` a tool
    /// named `mcp`, and `mcp` is a name everywhere else, as `server` is (FEEDBACK56.md, Q-853;
    /// branch feedback56).
    fn mcp_tag(&mut self) -> PResult<bool> {
        if !self.at_kw("mcp")? {
            return Ok(false);
        }
        let (saved, line) = (self.save(), self.line()?);
        self.next()?;
        if matches!(self.peek()?, Tok::Ident(_)) && self.line()? == line {
            return Ok(true);
        }
        self.restore(saved);
        Ok(false)
    }

    /// After `service`, at the lexer: `mcp` with a name or a `/` after it on its line, the tag
    /// of `service mcp /billing = "billing.qwe"` and `service mcp crm = "https://..."`, taken;
    /// `service mcp = "mcp.qwe"` is a service named `mcp` (FEEDBACK56.md, Q-853; branch
    /// feedback56).
    fn service_mcp_tag(&mut self) -> PResult<bool> {
        let text = self.lx.text();
        let at = self.lx.pos;
        let word: String = text.get(at..).unwrap_or_default().iter().take_while(|c| c.is_alphanumeric() || **c == '_').collect();
        if word != "mcp" {
            return Ok(false);
        }
        let mut after = text.get(at + 3..).unwrap_or_default().iter().skip_while(|c| matches!(c, ' ' | '\t'));
        let (next, then) = (after.next().copied(), after.next().copied());
        let spaced = matches!(text.get(at + 3), Some(' ' | '\t'));
        // A `/` that starts a comment, `service mcp /* note */ = ...`, starts no path (FEEDBACK56.md,
        // Q-853, found in review; branch feedback56).
        let path = next == Some('/') && !matches!(then, Some('/' | '*'));
        if !spaced || !(path || next.is_some_and(|c| c.is_alphabetic() || c == '_')) {
            return Ok(false);
        }
        self.next()?;
        self.lx.skip_spaces();
        Ok(true)
    }

    fn expect_ident(&mut self, what: &str) -> PResult<String> {
        let t = self.next()?;
        match t.tok {
            Tok::Ident(s) if !KEYWORDS.contains(&s.as_str()) => Ok(s),
            Tok::Ident(s) => Err(QuilloError::new(format!("expected {}, found `{}`, which is a keyword: pick another name", what, s), t.line)),
            other => Err(QuilloError::new(format!("expected {}, found {}", what, other.describe()), t.line)),
        }
    }

    fn skip_seps(&mut self) -> PResult<()> {
        while matches!(self.peek()?, Tok::Newline | Tok::Semi) {
            self.next()?;
        }
        Ok(())
    }

    fn skip_list_seps(&mut self) -> PResult<()> {
        while matches!(self.peek()?, Tok::Newline | Tok::Semi | Tok::Comma) {
            self.next()?;
        }
        Ok(())
    }

    /// What is read again after a look ahead, with how many notes of a `>` after a handler's block
    /// had been made: one made in the look ahead is dropped (Q-1371, found in review; branch
    /// feedback86-89).
    fn save(&self) -> (Lexer, Option<Token>, u32, u32, usize) {
        (self.lx.clone(), self.peeked.clone(), self.depth, self.notes, self.peeked_end)
    }

    fn restore(&mut self, s: (Lexer, Option<Token>, u32, u32, usize)) {
        self.lx = s.0;
        self.peeked = s.1;
        self.depth = s.2;
        self.peeked_end = s.4;
        if self.notes != s.3 {
            self.after_arrow = None;
        }
    }

    /// One level deeper, unless that is too deep. A chain such as
    /// `a + b + c` nests as `(a + b) + c`, so each link counts too.
    fn deeper(&mut self) -> PResult<()> {
        if self.depth >= MAX_NESTING {
            return self.err_at(format!("{} (more than {} levels)", TOO_DEEP, MAX_NESTING));
        }
        self.depth += 1;
        self.deepest = self.deepest.max(self.depth);
        Ok(())
    }

    /// `f`, and how deeply what it parsed nests: a function's body.
    fn measured<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<(T, u32)> {
        let outer = std::mem::replace(&mut self.deepest, self.depth);
        let r = f(self)?;
        let n = self.deepest - self.depth;
        self.deepest = self.deepest.max(outer);
        Ok((r, n))
    }

    /// `f`, one level deeper (on more stack, when this one runs low).
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        let depth = self.depth;
        self.deeper()?;
        let r = crate::stack::maybe_grow(256 << 10, 2 << 20, || f(self));
        self.depth = depth;
        r
    }

    fn err_at<T>(&mut self, msg: impl Into<String>) -> PResult<T> {
        let line = self.line()?;
        Err(QuilloError::new(msg, line))
    }

    /// The first of `n` and on that is not a space, on this line.
    fn past_spaces(&self, mut n: usize) -> usize {
        while self.lx.peek_char_at(n).is_some_and(|c| c.is_whitespace() && c != '\n') {
            n += 1;
        }
        n
    }

    /// Whether `word`, whole, is `n` characters on.
    fn word_at(&self, n: usize, word: &str) -> bool {
        word.chars().enumerate().all(|(i, c)| self.lx.peek_char_at(n + i) == Some(c))
            && !self.lx.peek_char_at(n + word.chars().count()).is_some_and(|c| c.is_alphanumeric() || c == '_')
    }

    /// How far on the file starts when a `module` comes first. A file may be called that,
    /// so one `use` follows is the file.
    fn past_module(&self) -> Option<usize> {
        let at = self.past_spaces(0);
        let next = self.past_spaces(at + "module".len());
        (self.word_at(at, "module") && !self.word_at(next, "use")).then_some(next)
    }

    /// Past the first word of a line that takes names: whether a file and then `use` come
    /// next, here or on the next line (FEEDBACK19.md, Q-156; branch feedback19-fixes).
    /// Read as text, as a path is, and the `use` is what tells it from an expression:
    /// `client / 2` and `import(x)` are the names they always were.
    fn at_import(&self) -> bool {
        let at = |n: usize| self.lx.peek_char_at(n);
        let mut n = self.past_module().unwrap_or_else(|| self.past_spaces(0));
        if at(n) == Some('"') {
            n += 1;
            while !matches!(at(n), None | Some('"' | '\n')) {
                // `"x\".js"`: an escaped quote is in the path (FEEDBACK55.md, Q-822; branch
                // feedback55).
                n += if at(n) == Some('\\') && at(n + 1).is_some_and(|c| c != '\n') { 2 } else { 1 };
            }
            n += 1;
        } else {
            let start = n;
            while at(n).is_some_and(|c| is_use_path_char(c, n == start)) {
                n += 1;
            }
            if n == start {
                return false;
            }
        }
        n = self.past_spaces(n);
        if at(n) == Some('/') && at(n + 1) == Some('/') {
            while !matches!(at(n), None | Some('\n')) {
                n += 1;
            }
        }
        if at(n) == Some('\n') {
            n = self.past_spaces(n + 1);
        }
        self.word_at(n, "use")
    }

    /// What a map written with its key and value not joined by `:` is told, at `found`, the
    /// token after a block's first words: `{a 1}` and `{"a" 1}` (a value after the key), `{a = 1,`
    /// (a `,` after an assignment), `{3: 4}` (a number key). By the text of the line up to the
    /// last token read, from a `{` (FEEDBACK108.md, Q-1616; branch feedback107-109).
    fn map_as_block(&self, found: &Tok) -> Option<&'static str> {
        let text = self.lx.text();
        let upto = self.last_end.min(text.len());
        let start = text[..upto].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
        let line: String = text[start..upto].iter().collect();
        let (before, after) = line.rsplit_once('{')?;
        let after = after.trim();
        // A `{` where a value goes: after `=`, `(`, `,`, `[`, `:` or `return`; a block's body
        // (`if ok { print "hi" }`) is other code.
        let before = before.trim_end();
        if !(before.ends_with(['=', '(', ',', '[', ':']) && !before.ends_with("==") || before.ends_with("return") && !before.ends_with("_return")) {
            return None;
        }
        let name = |w: &str| w.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || c == '_');
        let text_key = |w: &str| w.len() >= 2 && w.starts_with('"') && w.ends_with('"') && !w[1..w.len() - 1].contains('"');
        match found {
            // Not a function called without its parentheses, `{ log "x" }`: a word and then text is
            // read as one (found in review).
            Tok::Int(_) | Tok::Float(_) | Tok::Dec(_) | Tok::Str(_) | Tok::Ident(_) if text_key(after) || (name(after) && !matches!(found, Tok::Str(_)) && !self.is_function(after)) => {
                Some("a map's key and value are joined by `:`: `{ a: 1 }`")
            }
            Tok::Comma => {
                let (key, value) = after.split_once('=')?;
                (name(key.trim()) && !value.starts_with(['=', '>']) && !value.trim().is_empty()).then_some("a map's key and value are joined by `:`: `{ a: 1 }`, not `=`")
            }
            Tok::Colon if !after.is_empty() && after.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_') => Some("a map's key is a name or text: `\"3\": 4`"),
            _ => None,
        }
    }

    /// Whether `name` is a builtin's or a function this file declares (`fn name`): a call written
    /// without its parentheses, not a map's key (FEEDBACK108.md, Q-1616, found in review; branch
    /// feedback107-109). Asked only after an error.
    fn is_function(&self, name: &str) -> bool {
        let text: String = self.lx.text().iter().collect();
        crate::builtins::names().iter().any(|n| n == name) || text.contains(&format!("fn {}(", name)) || text.contains(&format!("fn {} (", name))
    }

    /// The text of this line from `at`, a character index, to its end (FEEDBACK108.md, Q-1615;
    /// branch feedback107-109).
    fn rest_of_line_from(&self, at: usize) -> String {
        self.lx.text().get(at..).unwrap_or_default().iter().take_while(|c| **c != '\n').collect()
    }

    /// What is left of this statement's line, as written.
    fn rest_of_line(&self) -> String {
        (0..).map_while(|i| self.lx.peek_char_at(i).filter(|c| *c != '\n' && *c != ';')).collect()
    }

    /// Whether the rest of the line is names (and `as`), then `from`: read as text, so a
    /// path (`lib\\auth`) is never taken for code (branch imports).
    fn names_then_from(&self) -> bool {
        let line = self.rest_of_line();
        let words: Vec<&str> = line.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
        let Some(at) = words.iter().position(|w| *w == "from") else { return false };
        let ident = |w: &str| w.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || c == '_');
        at > 0 && words[..at].iter().all(|w| ident(w))
    }

    /// The file a `use` names: a string, or a path written as it is (`lib/auth.qwe`,
    /// `../shared/auth`, `lib\\auth`, a backslash read as `/`). Without an extension it
    /// is a `.qwe` file, or a `.qwer` one when the `use` takes names (branch imports).
    fn use_path(&mut self, names: bool, line: u32) -> PResult<String> {
        self.implied_ext = false;
        let quoted = self.peeked.is_some() || {
            self.lx.skip_spaces();
            self.lx.peek_char() == Some('"')
        };
        if quoted {
            if let Tok::Str(parts) = self.next()?.tok {
                return lit_string(parts).ok_or_else(|| QuilloError::new("`use` takes a plain path, not a template", line));
            }
            return Err(QuilloError::new("`use` expects a file: use lib/auth.qwe", line));
        }
        let mut p = String::new();
        while let Some(c) = self.lx.peek_char() {
            if is_use_path_char(c, p.is_empty()) {
                p.push(if c == '\\' { '/' } else { c });
                self.lx.bump();
            } else {
                break;
            }
        }
        if p.is_empty() || p.ends_with('/') {
            return Err(QuilloError::new("`use` expects a file: use lib/auth.qwe", line));
        }
        self.lx.last = Some(Tok::RParen);
        // `.QWE` is `.qwe`: it became `Lib.QWE.qwe` (FEEDBACK55.md, Q-820; branch feedback55).
        if !crate::native::ends_with_any_case(&p, ".qwe") && !crate::native::is_rust(&p) && !crate::ast::is_script(&p) && !crate::packages::is_qwep(&p) {
            p.push_str(if names { ".qwer" } else { ".qwe" });
            self.implied_ext = true;
        }
        Ok(p)
    }

    /// What follows `with` in a `use`: `module`, a hint, or both (branch library-hints).
    fn use_with(&mut self, line: u32) -> PResult<LibOptions> {
        let mut options = LibOptions::default();
        loop {
            let word = self.expect_ident("`module`, `preload` or `preconnect` after `with`")?;
            let hint = match word.as_str() {
                "module" => {
                    options.module = true;
                    None
                }
                "preload" => Some(LibHint::Preload),
                "preconnect" => Some(LibHint::Preconnect),
                other => return Err(QuilloError::new(format!("`use ... with` takes `module`, `preload` or `preconnect`, not `{}`", other), line)),
            };
            if hint.is_some() && options.hint.is_some() {
                return Err(QuilloError::new("`use ... with` takes `preload` or `preconnect`, not both: a preload opens the connection itself", line));
            }
            options.hint = options.hint.or(hint);
            if !self.eat(&Tok::Comma)? {
                return Ok(options);
            }
        }
    }

    /// What comes after `use` on a line that starts with the file: `*`, or names.
    fn import_names(&mut self, line: u32) -> PResult<Option<Vec<(String, String)>>> {
        let as_name = "the name to call it after `as`";
        if self.eat(&Tok::Star)? {
            // Not an operator: the line may end here.
            self.lx.last = Some(Tok::RParen);
            // `use *, price` (FEEDBACK45.md, Q-523).
            if self.at(&Tok::Comma)? {
                return Err(QuilloError::new("`*` takes every public name: write `use *` alone, or name each one", line));
            }
            return if self.eat_kw("as")? { Ok(Some(vec![("*".to_string(), self.expect_ident(as_name)?)])) } else { Ok(None) };
        }
        let mut list: Vec<(String, String)> = Vec::new();
        loop {
            let name = self.expect_ident("a name to take after `use`")?;
            let alias = if self.eat_kw("as")? { self.expect_ident(as_name)? } else { name.clone() };
            if list.iter().any(|(_, a)| *a == alias) {
                return Err(QuilloError::new(format!("`{}` is taken twice in this `use`", alias), line));
            }
            list.push((name, alias));
            let comma_line = self.line()?;
            if !self.eat(&Tok::Comma)? {
                return Ok(Some(list));
            }
            // `use price,` at a line's end, then `print(...)`: the list went on into the next
            // statement (FEEDBACK45.md, Q-523). A name on the next line goes on it; a call or an
            // assignment there does not.
            self.eat(&Tok::Newline)?;
            if self.line()? > comma_line {
                let saved = self.save();
                let next_is_name = matches!(self.next()?.tok, Tok::Ident(_))
                    && (matches!(self.peek()?, Tok::Comma | Tok::Newline | Tok::Semi | Tok::Eof) || self.at_kw("as")?);
                self.restore(saved);
                if !next_is_name {
                    return Err(QuilloError::new("this `use` list ends with `,`: drop it, or name what else to take on the next line", line));
                }
            }
        }
    }

    /// `import lib/auth.qwe use login, logout as bye`, and for what runs in the browser
    /// `client /assets/leaflet.js use L`, `preload module "https://..." use Chart` or
    /// `preconnect "https://..." use L`: the first word says how the page gets it, the
    /// file comes before its names so that an editor can offer them, and a long address
    /// may leave its `use` to the next line (FEEDBACK19.md, Q-156; branch feedback19-fixes).
    fn import_stmt(&mut self, word: &str, line: u32) -> PResult<Stmt> {
        self.next()?;
        let module = self.past_module();
        for _ in 0..module.unwrap_or(0) {
            self.lx.bump();
        }
        let module = module.is_some();
        let hint = match word {
            "preload" => Some(LibHint::Preload),
            "preconnect" => Some(LibHint::Preconnect),
            _ => None,
        };
        let path = self.use_path(true, line)?;
        self.eat(&Tok::Newline)?;
        self.next()?;
        let names = self.import_names(line)?;
        if word == "import" && (module || crate::ast::is_script(&path)) {
            return Err(QuilloError::new(format!(
                "`import` is for Quillo and Rust files; what runs in the browser starts with `client`, `preload` or `preconnect`: client \"{}\" use ...", path), line));
        }
        if word != "import" && !crate::ast::is_script(&path) {
            // Only a Quillo or Rust file is said to be one: `javascript:...` was told it is
            // Quillo (FEEDBACK55.md, Q-822; branch feedback55).
            if !crate::native::ends_with_any_case(&path, ".qwe") && !crate::native::is_rust(&path) {
                return Err(QuilloError::new(format!(
                    "`{}` is for what runs in the browser, a .js or .mjs file or an http(s) address, and `{}` is neither", word, path), line));
            }
            return Err(QuilloError::new(format!(
                "`{}` is for what runs in the browser, a .js or .mjs file or an address; {} is Quillo: import {} use ...", word, path, path), line));
        }
        let word = IMPORT_WORDS.iter().copied().find(|w| *w == word);
        self.use_stmt(path, names, line, LibOptions { module, hint, old: false, implied: false, word })
    }

    /// What every way of taking from a file must agree with, however it was written.
    fn use_stmt(&mut self, path: String, names: Option<Vec<(String, String)>>, line: u32, mut options: LibOptions) -> PResult<Stmt> {
        options.implied = std::mem::take(&mut self.implied_ext);
        if let Some(why) = crate::ast::bad_use_path(&path) {
            return Err(QuilloError::new(why, line));
        }
        // A script's names are what it defines on the page (branch js-libraries).
        if crate::ast::is_script(&path) {
            let Some(list) = &names else {
                return Err(QuilloError::new(format!(
                    "a script gives the page names of its own: name what it defines, as in client \"{}\" use Chart", path), line));
            };
            if let Some((n, _)) = list.iter().find(|(n, _)| n.starts_with("__")) {
                return Err(QuilloError::new(format!("`{}`: a name from a script cannot start with `__`", n), line));
            }
            options.module |= crate::ast::is_module_file(&path);
            if let (false, Some((_, alias))) = (options.module, list.iter().find(|(n, _)| n == "*")) {
                return Err(QuilloError::new(format!(
                    "`* as {}` takes a whole ES module: write client module \"{}\" use * as {}", alias, path, alias), line));
            }
            if options.module && list.iter().any(|(n, a)| n == "default" && a == "default") {
                return Err(QuilloError::new(format!(
                    "a module's default export needs a name of yours: client module \"{}\" use default as Name", path), line));
            }
            if options.hint == Some(LibHint::Preconnect) && crate::ast::script_origin(&path).is_none() {
                return Err(QuilloError::new(format!(
                    "`preconnect` is for a script at another address; `{}` is on this site's own connection (`preload` fetches it ahead)", path), line));
            }
            return Ok(Stmt::Use(path, names, line, options));
        }
        if options.module || options.hint.is_some() {
            return Err(QuilloError::new(format!("`with module`, `with preload` and `with preconnect` are for a browser library (a `.js` file or an address), not `{}`", path), line));
        }
        // A Quillo or Rust file's names are taken one by one (FEEDBACK108.md, Q-1618; branch
        // feedback107-109).
        if names.iter().flatten().any(|(n, _)| n == "*") {
            return Err(QuilloError::new(one_name(&path), line));
        }
        Ok(Stmt::Use(path, names, line, options))
    }

    // ---- statements ----------------------------------------------------

    /// What the lexer noted of `${name}` in plain strings (see `Lexer::plain_dollars`).
    pub fn plain_dollars(&self) -> Vec<(String, String)> {
        self.lx.plain_dollars.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().cloned().collect()
    }

    pub fn parse_program(&mut self) -> PResult<Vec<Stmt>> {
        let r = self.program();
        // A component called a table the file declares below it: read again, the file's tables
        // known from its first line, so the call is the door it is when the table is above
        // (FEEDBACK114.md, question 11; branch feedback114-q11).
        let r = match r {
            Ok(_) if !self.again && self.missed.iter().any(|m| self.tables.get(m).is_some_and(|(read, write)| *read || *write)) => self.program_again(),
            r => r,
        };
        match r {
            Err(mut e) if !self.trial => {
                if self.pending.borrow().is_some() {
                    self.judge_fix(&mut e);
                }
                self.left_open(&mut e);
                Err(e)
            }
            r => r,
        }
    }

    /// The file read a second time with the tables its first reading found (`parse_program`).
    #[cold]
    #[inline(never)]
    fn program_again(&mut self) -> PResult<Vec<Stmt>> {
        let text = self.lx.text();
        let first = self.lx.line - text[..self.lx.pos.min(text.len())].iter().filter(|c| **c == '\n').count() as u32;
        let src: String = text.iter().collect();
        let mut again = Parser::with_line(&src, first);
        again.file = self.file.take();
        again.privacy_tag = std::mem::take(&mut self.privacy_tag);
        again.trial = self.trial;
        again.tables = std::mem::take(&mut self.tables);
        again.again = true;
        *self = again;
        self.program()
    }

    /// The error leaving `parse_program`, said of what was left open or run together: a bracket
    /// by where it opened (the innermost one open at the end of the input, or the one whose
    /// closing bracket was wanted where a later line went on), a line ending in an operator, a
    /// number run into letters; and never on a line past the file's last (FEEDBACK108.md, Q-1613,
    /// Q-1620; branch feedback107-109). Not in a look ahead or a trial of a fix, which tell an
    /// input that ended by its words.
    #[cold]
    fn left_open(&mut self, e: &mut QuilloError) {
        let text = self.lx.text();
        let first = self.lx.line - text[..self.lx.pos.min(text.len())].iter().filter(|c| **c == '\n').count() as u32;
        let last = first + text.iter().filter(|c| **c == '\n').count() as u32 - u32::from(text.last() == Some(&'\n'));
        if e.named.is_none() && e.fix.is_none() {
            if let Some(m) = self.run_together(&e.msg) {
                e.msg = m;
            } else if e.msg == "unexpected end of input: missing `}`" || e.msg == "expected an expression, found end of input" || (e.msg.starts_with("expected `") && e.msg.ends_with("found end of input") && ["`)`", "`]`", "`}`"].iter().any(|c| e.msg[9..].starts_with(c))) {
                if let Some(&(_, line, pos)) = self.lx.stack.last() {
                    let open = text[pos];
                    let of = opened_by(text, pos);
                    let close = closing(open);
                    let r#where = if of.is_empty() { "where it ends" } else { "where its block ends" };
                    e.msg = format!("the `{}`{} on line {} is never closed: add `{}` {}", open, of, line, close, r#where);
                    e.line = line;
                } else if let Some(t) = self.lx.last.as_ref().filter(|_| e.msg == "expected an expression, found end of input").filter(|t| !matches!(t, Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Dec(_) | Tok::Str(_) | Tok::RParen | Tok::RBrace | Tok::RBracket | Tok::Newline | Tok::Question | Tok::Semi | Tok::Eof)) {
                    e.msg = format!("line {} ends with {}, and nothing follows it", self.lx.last_line, t.describe());
                    e.line = self.lx.last_line;
                }
            } else if let Some((close, found)) = ["`)`", "`]`", "`}`"].iter().find_map(|c| {
                let rest = e.msg.strip_prefix("expected ")?.strip_prefix(c)?;
                let found = rest.rsplit_once(", found ")?.1;
                (found.starts_with('`') && found.ends_with('`') && found.len() > 2).then(|| (c.as_bytes()[1] as char, found.to_string()))
            }) {
                let open = match close {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                // Or the one a `}` of the block around it took off the stack (`Lexer::dropped`).
                let dropped = self.lx.dropped.filter(|d| text.get(d.2) == Some(&open) && close != '}' && found == "`}`");
                if let Some(&(_, line, pos)) = self.lx.stack.iter().rev().filter(|s| s.1 < e.line).find(|s| text.get(s.2) == Some(&open)).or(dropped.as_ref().filter(|d| d.1 < e.line)) {
                    e.msg = format!("the `{}`{} on line {} is never closed: add `{}` before {} on line {}", open, opened_by(text, pos), line, close, found, e.line);
                    e.line = line;
                }
            }
        }
        if e.line > last {
            e.line = last.max(first);
        }
    }

    /// `12abc`, `1.5e`, `let 3x = 3`: a number and the word run into it, which the parser found
    /// as two (FEEDBACK108.md, Q-1620; branch feedback107-109). What to say of the error `msg`, by
    /// the word it found, where the parser read it.
    fn run_together(&self, msg: &str) -> Option<String> {
        let rest = msg.strip_prefix("expected ")?;
        let word = rest.rsplit_once(", found `")?.1.split('`').next()?;
        if word.is_empty() || !word.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        let text = self.lx.text();
        let len = word.chars().count();
        let is_word = |end: usize| end >= len && end <= text.len() && text[end - len..end].iter().copied().eq(word.chars());
        let end = [self.peeked.as_ref().map(|_| self.peeked_end), Some(self.last_end)].into_iter().flatten().find(|&end| is_word(end))?;
        let start = end - len;
        let mut from = start;
        while from > 0 && (text[from - 1].is_alphanumeric() || matches!(text[from - 1], '.' | '_')) {
            from -= 1;
        }
        let number: String = text[from..start].iter().collect();
        if !number.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        if word == "e" || word == "E" {
            return Some(format!("`{}{}` has no exponent: `{}{}3`", number, word, number, word));
        }
        // A name being declared: the word before it.
        let before: String = text[..from].iter().rev().skip_while(|c| **c == ' ' || **c == '\t').take_while(|c| c.is_alphanumeric() || **c == '_').collect::<Vec<_>>().into_iter().rev().collect();
        if matches!(before.as_str(), "let" | "state" | "fn" | "for" | "view" | "component" | "type" | "const" | "var") {
            return Some(format!("`{}{}` is not a name: a name starts with a letter or `_`", number, word));
        }
        Some(format!("`{}{}` is neither a number nor a name: a name starts with a letter or `_`, and a number is written `12`, `1.5e3`, `12.5m` or `0x1F`", number, word))
    }

    fn program(&mut self) -> PResult<Vec<Stmt>> {
        let mut out = Vec::new();
        loop {
            // The doors the last statement's table calls made, functions of the file as any
            // other, go after it (a component, which makes them and runs nothing): at the
            // program's end they were unknown names to a top level that shows the component
            // (`print(str(<Notes/>))` under it), which runs before a function below it is made
            // (FEEDBACK114.md, decisions 2 and 3, found trying a component's own value named as
            // its table; branch feedback114-table).
            if !self.doors.is_empty() {
                out.append(&mut self.doors);
            }
            self.skip_seps()?;
            if self.at(&Tok::Eof)? {
                if self.file_style.is_some() && self.components == 0 {
                    return Err(QuilloError::new("a file's `style` styles the components declared in it, and this file has none", self.lx.line));
                }
                // `private` names: renamed in the whole file (src/privacy.rs).
                if !self.privates.is_empty() {
                    crate::privacy::rename(&mut out, &self.privates, &self.privacy_tag)?;
                }
                return Ok(out);
            }
            self.top = true;
            // `state cart = []` at the top: the page's state, shared by its components, one value
            // for each page that is made (branch global-state). Only the word: a `~` there is
            // the operator.
            if matches!(self.peek()?, Tok::Ident(w) if w == "state") {
                let l = self.line()?;
                if let Some(n) = self.state_decl()? {
                    self.expect(&Tok::Assign, "`=` after the state name")?;
                    let e = self.parse_expr()?;
                    out.push(Stmt::State(n, e, l));
                    self.end_stmt()?;
                    continue;
                }
            }
            out.push(self.parse_stmt()?);
            // A `routes` group's other routes, in order (branch route-groups).
            out.append(&mut self.more);
            self.end_stmt()?;
        }
    }

    fn end_stmt(&mut self) -> PResult<()> {
        match self.peek()? {
            Tok::Newline | Tok::Semi => {
                self.next()?;
                Ok(())
            }
            Tok::Eof | Tok::RBrace => Ok(()),
            other => {
                // `a if c else b`, Python's; `new Map()`, JavaScript's (FEEDBACK108.md, Q-1615;
                // branch feedback107-109).
                if matches!(&other, Tok::Ident(w) if w == "if") && self.rest_of_line_from(self.peeked_end).split_whitespace().any(|w| w == "else") {
                    return self.err_at("there is no `a if c else b`: `c ? a : b`");
                }
                // `with db { ... }` on its own: effects follow a function's parameters; `with dbx`
                // is told the effect it is close to (FEEDBACK108.md, Q-008; branch feedback107-109).
                if let (Tok::Ident(w), Some("with")) = (&other, self.word_before().as_deref()) {
                    let near = EFFECTS.iter().filter(|x| crate::check::edit_distance(w, x) <= if w.chars().count() <= 4 { 1 } else { 2 }).min_by_key(|x| crate::check::edit_distance(w, x));
                    if let Some(x) = near {
                        let mean = if x == w { String::new() } else { format!(" (did you mean `{}`?)", x) };
                        return self.err_at(format!("expected end of statement, found `{}`{}: `with {}` goes after a function's parameters, `fn f() with {} {{ ... }}`", w, mean, x, x));
                    }
                }
                if matches!(&other, Tok::Ident(_)) && self.word_before().as_deref() == Some("new") {
                    return self.err_at("there is no `new`: a map is `{}`, a list `[]`, and a type is made by calling it, `User({ ... })`");
                }
                // `use lib/m.qwe as m`: a file taken under one name (FEEDBACK108.md, Q-1618; branch
                // feedback107-109).
                if matches!(&other, Tok::Ident(w) if w == "as") {
                    let text = self.lx.text();
                    let upto = self.lx.pos.min(text.len());
                    let start = text[..upto].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
                    let line: String = text[start..upto].iter().collect();
                    if let Some(path) = line.trim_start().strip_prefix("use ").and_then(|r| r.trim_end().strip_suffix("as")) {
                        return self.err_at(one_name(path.trim()));
                    }
                }
                // `{a 1}`, `{"a" 1}`, `{a = 1, b = 2}`: a map whose key and value are not joined
                // by `:`, read as a block (FEEDBACK108.md, Q-1616; branch feedback107-109).
                if let Some(h) = self.map_as_block(&other) {
                    return self.err_at(h);
                }
                if let Some(h) = old_syntax_hint(&other) {
                    return self.err_at(h);
                }
                // What a JavaScript habit gets here (FEEDBACK25.md, Q-324; branch
                // feedback26-fixes).
                if let Some(h) = habit(&other) {
                    return self.err_at(h);
                }
                if let Some(h) = self.word_before().and_then(|w| word_habit(&w)) {
                    return self.err_at(h);
                }
                // `x ? 1` alone, read as `x?` and then `1` (FEEDBACK45.md, Q-520).
                if matches!(other, Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Ident(_)) {
                    let text = self.lx.text();
                    let upto = self.lx.pos.min(text.len());
                    let start = text[..upto].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
                    let line: String = text[start..upto].iter().collect();
                    if let Some(q) = line.rfind(" ? ") {
                        if !line[q..].contains(':') && !line.contains("??") {
                            return self.err_at("`?` needs `:` and a value for when it does not hold: `x ? 1 : 0`, or `x && 1`");
                        }
                    }
                }
                // `use lib/m.qwe use price`: names are taken with `import` (Q-520).
                if matches!(&other, Tok::Ident(w) if w == "use") {
                    let text = self.lx.text();
                    let upto = self.lx.pos.min(text.len());
                    let start = text[..upto].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
                    let line: String = text[start..upto].iter().collect();
                    if let Some(path) = line.trim_start().strip_prefix("use ") {
                        let path = path.trim().trim_end_matches("use").trim();
                        return self.err_at(format!("to take names from a file, `import {} use ...`; `use {}` alone takes all its public names", path, path));
                    }
                }
                // `... } elif ...`: the word is what was found.
                if let Some(h) = match &other {
                    Tok::Ident(w) => word_habit(w),
                    _ => None,
                } {
                    return self.err_at(h);
                }
                // `retrun x`, `lett x = 1`, `mtach x {}`: a keyword misspelt (FEEDBACK45.md,
                // Q-520; branch feedback40-43).
                // A word written more than once is a name of the program's (`f 2` with an `fn f`),
                // not a slip (found in review).
                if let Some(w) = self.word_before().filter(|w| !KEYWORDS.contains(&w.as_str()) && self.word_count(w) <= 1) {
                    const STATEMENT: &[&str] = &["let", "fn", "view", "route", "routes", "use", "import", "return", "if", "else", "match", "for", "while", "component", "type", "state", "reply"];
                    let most = if w.chars().count() <= 4 { 1 } else { 2 };
                    if let Some(k) = STATEMENT.iter().copied().filter(|k| *k != w && crate::check::edit_distance(&w, k) <= most).min_by_key(|k| (crate::check::edit_distance(&w, k), *k)) {
                        return self.err_at(format!("`{}` is no keyword: did you mean `{}`?", w, k));
                    }
                }
                // `"""`, Python's text over several lines: `""` and then a string (FEEDBACK85.md,
                // Q-1345; branch feedback82-85).
                let triple = self.lx.triple;
                if matches!(other, Tok::Str(_)) && triple.is_some() && triple == Some(self.line()?) {
                    let q = if self.lx.text().get(self.lx.pos.saturating_sub(1)) == Some(&'\'') { "'''" } else { "\"\"\"" };
                    return self.err_at(format!("`{}` is not a string here: text over several lines is a backtick string, `line one ...` (`${{` interpolates)", q));
                }
                match other {
                    Tok::Comma => self.err_at("expected end of statement, found `,`: there is one `let` to a line"),
                    Tok::Colon => self.err_at("expected end of statement, found `:`: a map's key is a name or text, and for one in a variable use `set(m, k, v)`"),
                    _ => self.err_at(format!("expected end of statement, found {}", other.describe())),
                }
            }
        }
    }

    fn parse_stmt(&mut self) -> PResult<Stmt> {
        // Only the outermost statement is at the top level (route-groups).
        let top = std::mem::take(&mut self.top);
        let line = self.line()?;
        if let Tok::Ident(k) = self.peek()? {
            match k.as_str() {
                // `private fn helper()`, `public view Card`: who sees the name. Only
                // before a definition at a file's top level; otherwise a name
                // (branch public-private).
                "private" | "public" => {
                    let private = k == "private";
                    let saved = self.save();
                    self.next()?;
                    let what = match self.peek()? {
                        Tok::Ident(w) if self.line()? == line && ["fn", "view", "component", "let", "server", "type", "test", "database"].contains(&w.as_str()) => Some(w),
                        _ => None,
                    };
                    if let Some(what) = what {
                        if !top {
                            return Err(QuilloError::new(format!("`{}` is written at the top level of a file, before what it names", k), line));
                        }
                        if what == "test" {
                            let test_saved = self.save();
                            self.next()?;
                            if self.eat_kw("fn")? {
                                return Err(QuilloError::new(format!("a `test fn` cannot be `{}`: tests run only under `quillo test`", k), line));
                            }
                            self.restore(test_saved);
                        } else {
                        if private && what == "server" {
                            return Err(QuilloError::new("a `server fn` cannot be private: it is an address on the server that anyone can call; keep the work in a private `fn` it calls", line));
                        }
                        if private && what == "type" {
                            return Err(QuilloError::new("`private type` is not there yet: a type's name is the program's", line));
                        }
                        self.top = true;
                        let stmt = self.parse_stmt()?;
                        // A tool is an address too (FEEDBACK56.md, Q-853; branch feedback56).
                        if private && what == "fn" && matches!(&stmt, Stmt::Fn(def) if def.mcp) {
                            return Err(QuilloError::new("a `fn mcp` cannot be private: it is a tool, an address that anyone the door lets in can call; keep the work in a private `fn` it calls", line));
                        }
                        if private {
                            match &stmt {
                                Stmt::Fn(def) => {
                                    self.privates.insert(def.name.clone());
                                }
                                Stmt::Let(pat, _, _) => {
                                    let mut names = Vec::new();
                                    pattern_binds(pat, &mut names);
                                    self.privates.extend(names);
                                }
                                _ => {}
                            }
                        }
                        return Ok(stmt);
                        }
                    }
                    self.restore(saved);
                }
                // `style css`...`` (or a name): the CSS of the component or
                // view this is the body of. Otherwise `style` is a name.
                "style" => {
                    let saved = self.save();
                    self.next()?;
                    if self.line()? == line && matches!(self.peek()?, Tok::Ident(_) | Tok::Str(_)) {
                        if top && self.styling.is_none() {
                            return self.file_style_stmt(line);
                        }
                        return self.style_stmt(line);
                    }
                    self.restore(saved);
                }
                "let" => {
                    self.next()?;
                    let pat = self.parse_binding()?;
                    // `let x: int = 1`, TypeScript's: a `let` takes its value's type
                    // (FEEDBACK45.md, Q-519; branch feedback40-43).
                    if self.at(&Tok::Colon)? {
                        if let Pattern::Bind(n) = &pat {
                            // `int(...)` named only where `int` was written (FEEDBACK108.md, Q-1621;
                            // branch feedback107-109).
                            let line = self.line()?;
                            let saved = self.save();
                            self.next()?;
                            let int = matches!(self.peek()?, Tok::Ident(t) if t == "int");
                            self.restore(saved);
                            let make = if int { ", or `int(...)` to make one" } else { "" };
                            return Err(QuilloError::new(format!("a `let` takes no type, but its value's: `let {} = ...`{}", n, make), line));
                        }
                    }
                    self.expect(&Tok::Assign, "`=`")?;
                    let e = self.parse_expr()?;
                    if !self.tables.is_empty() {
                        let mut names = Vec::new();
                        crate::check::pattern_names(&pat, &mut names);
                        self.hides_tables(names.iter().map(String::as_str));
                    }
                    return Ok(Stmt::Let(pat, e, line));
                }
                "fn" | "view" => {
                    let view = k == "view";
                    let saved = self.save();
                    self.next()?;
                    if let Tok::Ident(_) = self.peek()? {
                        // `fn mcp total()`: a tool; `view mcp Card()` is taken for
                        // `quillo check` to refuse (FEEDBACK56.md, Q-853; branch feedback56).
                        let mcp = self.mcp_tag()?;
                        // `view mcp card()`: a view whatever its name, which `FnDef` does not keep,
                        // so refused here, in `quillo check`'s words (FEEDBACK56.md, Q-853, found in
                        // review; branch feedback56).
                        if view && mcp {
                            return Err(QuilloError::new("a view is not a tool: `fn mcp` is for a function that answers with data, not a page", line));
                        }
                        let name = self.expect_ident("a function name")?;
                        self.view_next = view || name.starts_with(|c: char| c.is_uppercase());
                        let mut def = self.parse_fn_rest(name, line)?;
                        def.mcp = mcp;
                        if view || def.name.starts_with(|c: char| c.is_uppercase()) {
                            key_not_a_param(&def)?;
                        }
                        return Ok(Stmt::Fn(Arc::new(def)));
                    }
                    self.restore(saved);
                }
                "server" => {
                    // `server fn name(...)`; otherwise `server` is an ordinary name.
                    let saved = self.save();
                    self.next()?;
                    if self.eat_kw("fn")? {
                        // `server fn mcp add_note()`: both doors (FEEDBACK56.md, Q-853; branch
                        // feedback56).
                        let mcp = self.mcp_tag()?;
                        let name = self.expect_ident("a function name after `server fn`")?;
                        self.callers_ok = true;
                        let def = self.parse_fn_rest(name, line);
                        self.callers_ok = false;
                        let mut def = def?;
                        def.server = true;
                        def.mcp = mcp;
                        // `for ["shop"]`: the services it takes calls from (FEEDBACK38.md, Q-458;
                        // branch feedback36-39), noted as the program loads.
                        if let Some(names) = self.callers.take() {
                            let list = Expr::List(names.into_iter().map(|n| Expr::Lit(Lit::Str(n.into()))).collect());
                            let note = Expr::Call(Box::new(Expr::Ident("__callers".into(), line)), vec![Expr::Lit(Lit::Str(def.name.as_str().into())), list], line);
                            self.more.push(Stmt::Expr(note));
                        }
                        return Ok(Stmt::Fn(Arc::new(def)));
                    }
                    self.restore(saved);
                }
                // `test fn name() { ... }` or `test fn "description" () { ... }`:
                // a test case; otherwise `test` is an ordinary name (FEEDBACK106, Q-1570).
                "test" => {
                    let saved = self.save();
                    // Where `test` starts: it is peeked, and four characters long.
                    let start = self.peeked_end.saturating_sub(4);
                    self.next()?;
                    if self.line()? == line && self.at_kw("server")? {
                        let s2 = self.save();
                        self.next()?;
                        if self.line()? == line && self.eat_kw("fn")? {
                            return Err(QuilloError::new("a `test fn` cannot be a `server fn`: tests call `server fn`s directly", line));
                        }
                        self.restore(s2);
                    }
                    if self.line()? == line && self.eat_kw("fn")? {
                        if !top {
                            return Err(QuilloError::new("`test fn` must be declared at the top level of a file", line));
                        }
                        if self.mcp_tag()? {
                            return Err(QuilloError::new("a `test fn` is not an MCP tool: `fn mcp` is for tools, `test fn` runs only under `quillo test`", line));
                        }
                        let name = if matches!(self.peek()?, Tok::Str(_)) {
                            let Tok::Str(parts) = self.next()?.tok else { unreachable!() };
                            match lit_string(parts) {
                                Some(n) if !n.trim().is_empty() => n,
                                Some(_) => return Err(QuilloError::new("a `test fn` name cannot be empty", line)),
                                None => return Err(QuilloError::new("a test's name is plain text: write `test fn \"...\" ()`", line)),
                            }
                        } else {
                            self.expect_ident("a test name after `test fn`")?
                        };
                        let mut def = self.parse_fn_rest(name, line)?;
                        def.test = true;
                        self.test_spans.push((start, self.last_end));
                        return Ok(Stmt::Fn(Arc::new(def)));
                    }
                    self.restore(saved);
                }
                // `accept_calls { keys: ... }`: how calls from other services are taken.
                "accept_calls" if top => {
                    let saved = self.save();
                    self.next()?;
                    if self.at(&Tok::LBrace)? && self.line()? == line {
                        let m = self.parse_expr()?;
                        return Ok(Stmt::Expr(Expr::Call(Box::new(Expr::Ident("accept_calls".into(), line)), vec![m], line)));
                    }
                    self.restore(saved);
                }
                "route" => {
                    self.next()?;
                    return Ok(Stmt::Route(Arc::new(self.parse_route(line)?)));
                }
                // `routes /admin | auth.required { route GET /users = ... }`: a
                // group, whose prefix, middleware and request pattern each of
                // its routes takes; otherwise `routes` is a name (branch route-groups).
                "routes" => {
                    let saved = self.save();
                    self.next()?;
                    self.lx.skip_spaces();
                    if self.peeked.is_none() {
                        if let Some(msg) = self.group_slip() {
                            return Err(QuilloError::new(msg, line));
                        }
                    }
                    // `routes offline /docs { ... }`: each GET route of the group kept for offline
                    // (FEEDBACK67.md, B.2; branch pwa). `routes writes /p { ... }`: each GET route
                    // of it writes on purpose (FEEDBACK70.md, Q-965; branch security).
                    let (offline, writes) = if self.peeked.is_none() { self.group_tags(line)? } else { (false, false) };
                    if self.peeked.is_none() && self.group_ahead() {
                        if !top {
                            return Err(QuilloError::new("a `routes` group is written at the top level of a file, as `route` is", line));
                        }
                        let routes = self.parse_group(line, &[], &[], &[], &None, offline, writes)?;
                        if routes.iter().all(|r| r.method == crate::ast::GUARD_METHOD) {
                            return Err(QuilloError::new("this `routes` group has no routes in it", line));
                        }
                        if offline && !routes.iter().any(|r| r.offline) {
                            return Err(QuilloError::new(OFFLINE_NO_PAGE, line));
                        }
                        if writes && !routes.iter().any(|r| r.writes) {
                            return Err(QuilloError::new(WRITES_NO_PAGE, line));
                        }
                        let mut routes = routes.into_iter();
                        let Some(first) = routes.next() else {
                            return Err(QuilloError::new("this `routes` group has no routes in it", line));
                        };
                        self.more.extend(routes.map(|r| Stmt::Route(Arc::new(r))));
                        return Ok(Stmt::Route(Arc::new(first)));
                    }
                    self.restore(saved);
                }
                "component" => {
                    self.next()?;
                    if top {
                        self.components += 1;
                    }
                    return Ok(Stmt::Fn(Arc::new(self.parse_component(line)?)));
                }
                "type" => {
                    // `type Name = ...`; otherwise `type` is a name.
                    let saved = self.save();
                    self.next()?;
                    if let Tok::Ident(n) = self.peek()? {
                        // `type if = int`: the keyword message, as for `let if` (FEEDBACK45.md,
                        // Q-526; branch feedback40-43).
                        if KEYWORDS.contains(&n.as_str()) && self.lx.text().get(self.lx.pos..).map_or(false, |rest| {
                            let after: String = rest.iter().skip_while(|c| c.is_alphanumeric() || **c == '_').skip_while(|c| **c == ' ' || **c == '\t').take(2).collect();
                            after.starts_with('=') && !after.starts_with("==")
                        }) {
                            return Err(QuilloError::new(format!("`{}` is a keyword, so it cannot be a name here: pick another name", n), line));
                        }
                        let capital = n.chars().next().map_or(false, |c| c.is_ascii_uppercase());
                        let lower_name = n.clone();
                        self.next()?;
                        // `type user = { ... }`: a type's name starts with a capital (Q-520).
                        if !capital && self.at(&Tok::Assign)? {
                            // By characters, not bytes: `type ūser`, `type Éclair` and `type _x` too
                            // (found in review).
                            let mut chars = lower_name.chars();
                            let first = chars.next().unwrap_or('_');
                            let up: String = first.to_uppercase().collect();
                            let msg = if first.is_ascii_lowercase() {
                                format!("a type's name starts with a capital letter: `type {}{} = ...`", up, chars.as_str())
                            } else if first.is_alphabetic() {
                                format!("a type's name starts with a capital letter from A to Z, as `User`: `{}` does not", lower_name)
                            } else {
                                format!("a type's name starts with a capital letter, as `User`: `{}` does not", lower_name)
                            };
                            return Err(QuilloError::new(msg, line));
                        }
                        if capital && self.at(&Tok::Assign)? {
                            if !crate::ast::is_type_name(&n) {
                                return Err(QuilloError::new(format!("a type is named like `User` or `OrderLine`, with small letters: `{}` reads as a constant", n), line));
                            }
                            self.next()?;
                            return Ok(Stmt::Type(Arc::new(self.parse_typedef(n, line)?)));
                        }
                    }
                    self.restore(saved);
                }
                // `site shop = "https://shop.example.com"`: a deployed Quillo site, whose server
                // fns are called as `shop.notes()` (FEEDBACK33.md, Q-412; branch
                // feedback27-35-fixes). Two names and `=` are nothing else, so `site` stays a name.
                "site" if top => {
                    let saved = self.save();
                    self.next()?;
                    let next = self.peek()?;
                    let same_line = self.line()? == line;
                    let name = match next {
                        Tok::Ident(n) if same_line && !KEYWORDS.contains(&n.as_str()) => Some(n),
                        _ => None,
                    };
                    if let Some(name) = name {
                        self.next()?;
                        if self.at(&Tok::Assign)? {
                            self.next()?;
                            let url = self.parse_expr()?;
                            let call = Expr::Call(Box::new(Expr::Ident("__site".into(), line)), vec![Expr::Lit(Lit::Str(name.as_str().into())), url], line);
                            return Ok(Stmt::Let(Pattern::Bind(name.as_str().into()), call, line));
                        }
                    }
                    self.restore(saved);
                }
                // `database analytics = env("ANALYTICS_URL")`: a database of the program, by name. A
                // name, another and `=` are nothing else at the start of a statement, so `database`
                // stays a name. It is `let analytics = db.connect(..., { "$as": "analytics" })`, so all
                // that reads a program for the databases it opens (`quillo confirm`, the sandbox, the
                // checker, what never goes to a browser) reads these too (FEEDBACK43.md, Q-496; branch feedback43-drivers).
                "database" => {
                    let saved = self.save();
                    self.next()?;
                    let name = match self.peek()? {
                        Tok::Ident(n) if self.line()? == line && !KEYWORDS.contains(&n.as_str()) => Some(n),
                        _ => None,
                    };
                    if let Some(name) = name {
                        self.next()?;
                        if self.at(&Tok::Assign)? && self.line()? == line {
                            if !top {
                                return Err(QuilloError::new(format!("`database {}` is written at the top level of a file: a database opened as the program runs is `db.connect(...)`", name), line));
                            }
                            if name == "db" {
                                return Err(QuilloError::new("`db` is always the program's database: declare it as `database main = ...`", line));
                            }
                            self.next()?;
                            let target = self.parse_expr()?;
                            let mut opts = vec![(crate::db::AS_KEY.to_string(), Expr::Lit(Lit::Str(name.as_str().into())))];
                            if self.eat(&Tok::Comma)? {
                                let at = self.line()?;
                                match self.parse_expr()? {
                                    Expr::Map(given) if !given.iter().any(|(k, _)| k == crate::db::AS_KEY || k.starts_with("...")) => opts.extend(given),
                                    _ => return Err(QuilloError::new(format!("`database {}`'s options are written as a map: `database {} = url, {{ replicas: [...] }}`", name, name), at)),
                                }
                            }
                            let connect = Expr::Field(Box::new(Expr::Ident("db".into(), line)), "connect".into(), line);
                            let call = Expr::Call(Box::new(connect), vec![target, Expr::Map(opts.into())], line);
                            return Ok(Stmt::Let(Pattern::Bind(name.as_str().into()), call, line));
                        }
                    }
                    self.restore(saved);
                }
                // `table notes: Note`: a table of the database whose rows are the record `Note`,
                // called as `notes.where({ done: false })` (src/table.rs). A name, a colon and a
                // type's name are nothing else at the start of a statement, so `table` stays a
                // name (FEEDBACK114.md, the `table` layer; branch feedback114-table).
                "table" if top => {
                    let saved = self.save();
                    self.next()?;
                    let next = self.peek()?;
                    let same_line = self.line()? == line;
                    let name = match next {
                        Tok::Ident(n) if same_line && !KEYWORDS.contains(&n.as_str()) => Some(n),
                        _ => None,
                    };
                    if let Some(name) = name {
                        self.next()?;
                        if self.at(&Tok::Colon)? && self.line()? == line {
                            self.next()?;
                            let ty = match self.peek()? {
                                Tok::Ident(t) if self.line()? == line && crate::ast::is_type_name(&t) => t,
                                _ => return Err(QuilloError::new(format!("`table {}:` is followed by the record its rows are, a type's name: `table {}: Note`", name, name), line)),
                            };
                            self.next()?;
                            let mut args = vec![Expr::Lit(Lit::Str(name.as_str().into())), Expr::Lit(Lit::Str(ty.as_str().into()))];
                            // `table books: Book { author: authors }`: the block says what the
                            // table's rows belong to (FEEDBACK114.md, question 7, form B; branch
                            // feedback114-table).
                            let mut rules = (false, false);
                            if self.at(&Tok::LBrace)? && self.line()? == line {
                                self.next()?;
                                let block = self.table_block(&name, &ty)?;
                                rules = (block.iter().any(|(k, _)| k == "$read"), block.iter().any(|(k, _)| k == "$write"));
                                args.push(Expr::Map(block.into()));
                            }
                            self.tables.insert(name.to_string(), rules);
                            let call = Expr::Call(Box::new(Expr::Ident("__table".into(), line)), args, line);
                            return Ok(Stmt::Let(Pattern::Bind(name.as_str().into()), call, line));
                        }
                    }
                    self.restore(saved);
                }
                // `build "/app.css" = tailwind(...)`: made once the port is open, beside the requests,
                // where top-level work held the port shut; a request for it that comes first waits for
                // it (FEEDBACK37.md, Q-454; branch feedback36-39). Otherwise `build` is a name.
                "build" if top => {
                    let saved = self.save();
                    self.next()?;
                    if let (Tok::Str(parts), true) = (self.peek()?, self.line()? == line) {
                        if let Some(path) = lit_string(parts) {
                            self.next()?;
                            if self.at(&Tok::Assign)? {
                                self.next()?;
                                if !path.starts_with('/') || path.contains(['?', '#', ':', '*']) || path.ends_with('/') {
                                    return Err(QuilloError::new(format!("`build` names the path it is served at, like \"/app.css\": got {:?}", path), line));
                                }
                                let made = self.measured(|p| p.parse_expr())?;
                                let f = arrow(Vec::new(), None, made, line, self.file.clone());
                                let body = Expr::Call(Box::new(Expr::Ident("__built".into(), line)), vec![Expr::Lit(Lit::Str(path.as_str().into())), f], line);
                                let segs = path.split('/').filter(|s| !s.is_empty()).map(|s| Seg::Lit(s.to_string())).collect();
                                return Ok(Stmt::Route(Arc::new(RouteDef {
                                    method: "GET".into(),
                                    path: segs,
                                    query: None,
                                    body_pat: None,
                                    guards: Vec::new(),
                                    body,
                                    line,
                                    file: self.file.clone(),
                                    uses_request: false,
                                    reads_visitor: false,
                                    middleware_reads: Default::default(),
                                    middleware_beyond: Default::default(),
                                    effects: None,
                                    limit: None,
                                    offline: false,
                                    writes: false,
                                })));
                            }
                        }
                    }
                    self.restore(saved);
                }
                "service" => {
                    // `service name = "file.qwe"` or `service /prefix = "file.qwe"`;
                    // otherwise `service` is a name.
                    let saved = self.save();
                    self.next()?;
                    if self.peeked.is_none() {
                        self.lx.skip_spaces();
                        let mcp = self.service_mcp_tag()?;
                        let prefix = if self.lx.peek_char() == Some('/') {
                            let mut p = String::new();
                            while let Some(c) = self.lx.peek_char() {
                                if c == '/' || is_path_char(c) {
                                    p.push(c);
                                    self.lx.bump();
                                } else {
                                    break;
                                }
                            }
                            let p = p.trim_end_matches('/').to_string();
                            if p.is_empty() || p.contains("//") {
                                return Err(QuilloError::new("`service` needs a name or a path: service billing = \"billing.qwe\"", line));
                            }
                            self.lx.last = Some(Tok::RParen);
                            Some(p)
                        } else {
                            None
                        };
                        let name = match &prefix {
                            Some(_) => Some(String::new()),
                            None => match self.peek()? {
                                Tok::Ident(n) if !KEYWORDS.contains(&n.as_str()) => {
                                    self.next()?;
                                    Some(n)
                                }
                                _ => None,
                            },
                        };
                        if let (Some(name), true) = (name, prefix.is_some() || self.at(&Tok::Assign)?) {
                            self.expect(&Tok::Assign, "`=` after the service")?;
                            let t = self.next()?;
                            if let Tok::Str(parts) = t.tok {
                                if let Some(file) = lit_string(parts) {
                                    let name = match &prefix {
                                        Some(_) => std::path::Path::new(&file).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string(),
                                        None => name,
                                    };
                                    if !name.chars().next().map_or(false, |c| c.is_ascii_alphabetic() || c == '_')
                                        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                                    {
                                        return Err(QuilloError::new(format!("a service is named like a variable: `{}` is not one (name the file so)", name), line));
                                    }
                                    // How it is called, on the same line: `{ timeout: "2s" }`.
                                    self.lx.skip_inline_ws();
                                    let options = if self.peeked.is_none() && self.lx.peek_char() == Some('{') {
                                        match self.parse_expr()? {
                                            e @ Expr::Map(_) => Some(e),
                                            _ => return Err(QuilloError::new("after a service's file, a map of how it is called: { timeout: \"2s\", retries: 2 }", line)),
                                        }
                                    } else {
                                        None
                                    };
                                    return Ok(Stmt::Service(name, prefix, file, options, line, mcp));
                                }
                            }
                            return Err(QuilloError::new("`service` expects a file: service billing = \"billing.qwe\"", line));
                        }
                    }
                    self.restore(saved);
                }
                "mount" => {
                    // `mount /prefix = "file.qwe"`; otherwise `mount` is a name.
                    let saved = self.save();
                    self.next()?;
                    if self.peeked.is_none() {
                        self.lx.skip_spaces();
                        if self.lx.peek_char() == Some('/') {
                            let mut prefix = String::new();
                            while let Some(c) = self.lx.peek_char() {
                                if c == '/' || is_path_char(c) {
                                    prefix.push(c);
                                    self.lx.bump();
                                } else {
                                    break;
                                }
                            }
                            let prefix = prefix.trim_end_matches('/').to_string();
                            if prefix.is_empty() || prefix.contains("//") {
                                return Err(QuilloError::new("`mount` needs a path such as /notes", line));
                            }
                            self.lx.last = Some(Tok::RParen);
                            self.expect(&Tok::Assign, "`=` after the mount path")?;
                            let t = self.next()?;
                            if let Tok::Str(parts) = t.tok {
                                if let Some(file) = lit_string(parts) {
                                    return Ok(Stmt::Mount(prefix, file, line));
                                }
                            }
                            return Err(QuilloError::new("`mount` expects a file: mount /notes = \"notes.qwe\"", line));
                        }
                    }
                    self.restore(saved);
                }
                "use" => {
                    self.next()?;
                    // `use lib/auth.qwe`, `use * from lib/auth`, `use a, b as c from redis.qwer`:
                    // names taken from a `.qwer` file, and paths with or without quotes
                    // (branch imports).
                    let mut names: Option<Vec<(String, String)>> = None;
                    let mut options = LibOptions::default();
                    // Told apart by the next character, so a path is read as written.
                    let next = if self.peeked.is_none() {
                        self.lx.skip_spaces();
                        self.lx.peek_char()
                    } else {
                        None
                    };
                    let path = if next == Some('"') || self.peeked.is_some() {
                        self.use_path(false, line)?
                    } else if next == Some('*') {
                        self.lx.bump();
                        // `use * as THREE with module from ...`: a whole module under
                        // one name (branch library-hints).
                        let whole = self.eat_kw("as")?;
                        if whole {
                            names = Some(vec![("*".to_string(), self.expect_ident("the name to call it after `as`")?)]);
                            if self.eat_kw("with")? {
                                options = self.use_with(line)?;
                            }
                        }
                        if !self.eat_kw("from")? {
                            return Err(QuilloError::new("`use *` takes every name from a file: import lib/auth.qwe use *", line));
                        }
                        options.old = true;
                        self.use_path(whole, line)?
                    } else if !self.names_then_from() {
                        self.use_path(false, line)?
                    } else {
                        // A list of names, then `from`.
                        let saved = self.save();
                        let mut list: Vec<(String, String)> = Vec::new();
                        let mut is_list = false;
                        while let Tok::Ident(name) = self.peek()? {
                            if name == "from" && !list.is_empty() {
                                break;
                            }
                            self.next()?;
                            let alias = if self.eat_kw("as")? { self.expect_ident("the name to call it after `as`")? } else { name.clone() };
                            if list.iter().any(|(_, a)| *a == alias) {
                                return Err(QuilloError::new(format!("`{}` is taken twice in this `use`", alias), line));
                            }
                            list.push((name, alias));
                            if self.eat(&Tok::Comma)? {
                                continue;
                            }
                            // `use Chart with module, preload from ...`, as 0.6 wrote
                            // what is now `preload module` (branch library-hints).
                            if self.eat_kw("with")? {
                                options = self.use_with(line)?;
                            }
                            is_list = self.at_kw("from")?;
                            break;
                        }
                        if is_list {
                            self.next()?;
                            names = Some(list);
                            options.old = true;
                            self.use_path(true, line)?
                        } else {
                            self.restore(saved);
                            self.use_path(false, line)?
                        }
                    };
                    return self.use_stmt(path, names, line, options);
                }
                w if IMPORT_WORDS.contains(&w) => {
                    if self.at_import() {
                        return self.import_stmt(w, line);
                    }
                    // `import { price } from "lib/m.qwe"`, `import price from ...`: JavaScript's
                    // and Python's order (FEEDBACK45.md, Q-520, Q-523; branch feedback40-43).
                    let rest = self.rest_of_line();
                    if w == "import" && (rest.trim_start().starts_with('{') || rest.contains(" from ")) {
                        let file = rest.rsplit(" from ").next().unwrap_or("").trim().trim_matches(|c| c == '"' || c == '\'' || c == ';');
                        let names: String = rest.split(" from ").next().unwrap_or("").trim().trim_matches(|c| c == '{' || c == '}').trim().to_string();
                        return Err(QuilloError::new(format!("the file comes first, then the names: `import {} use {}`", if file.is_empty() { "lib/m.qwe" } else { file }, if names.is_empty() { "price" } else { &names }), line));
                    }
                    // `client /total` is a division, so a path that starts with `/` needs its `use`.
                    if !rest.trim_start().starts_with('/') && import_line(&format!("{} {}", w, rest)) {
                        // `import lib/m.qwe price`: its `use` left out (Q-523).
                        // `preload module a.js`: the word `module` goes with the path.
                        let rest = rest.trim();
                        let (module, rest) = match rest.strip_prefix("module ") {
                            Some(r) => ("module ", r.trim_start()),
                            None => ("", rest),
                        };
                        let mut words = rest.splitn(2, char::is_whitespace);
                        let file = format!("{}{}", module, words.next().unwrap_or(""));
                        // Its `use` there already is not written twice (Q-822).
                        let names = words.next().map(str::trim).map(|n| n.strip_prefix("use").filter(|r| r.is_empty() || r.starts_with(char::is_whitespace)).map_or(n, str::trim)).filter(|n| !n.is_empty()).unwrap_or("...");
                        return Err(QuilloError::new(format!("`{}` takes names from a file, and says which after `use`: {} {} use {}", w, w, file, names), line));
                    }
                }
                "return" => {
                    self.next()?;
                    let e = if can_start_expr(&self.peek()?) { Some(self.parse_expr()?) } else { None };
                    return Ok(Stmt::Return(e, line));
                }
                _ => {}
            }
        }
        let e = self.parse_expr()?;
        self.assign_rest(e, line)
    }

    /// `e`, or the assignment it starts (`n += 1`, `el.value = x`).
    fn assign_rest(&mut self, e: Expr, line: u32) -> PResult<Stmt> {
        let op = match self.peek()? {
            Tok::Assign => Some(AssignOp::Set),
            Tok::PlusAssign => Some(AssignOp::Add),
            Tok::MinusAssign => Some(AssignOp::Sub),
            _ => None,
        };
        if let Some(op) = op {
            self.next()?;
            let name = match e {
                Expr::Ident(n, _) => n,
                Expr::Field(obj, name, _) => {
                    let rhs = self.parse_expr()?;
                    return Ok(Stmt::SetField(*obj, name, op, rhs, line));
                }
                Expr::List(_) => return Err(QuilloError::new("several names are not assigned at once: `let [c, d] = [b, a + b]`, then assign each", line)),
                // `xs[0] = 5`, `m["k"] += 1`: a list or a map is a value, which no assignment
                // changes in place; what to write instead, with what was written (FEEDBACK64.md,
                // Q-934; branch feedback64).
                Expr::Index(obj, at, _) => {
                    let rhs = self.parse_expr()?;
                    return Err(QuilloError::new(index_assign_advice(&obj, &at, op, &rhs), line));
                }
                _ => return Err(QuilloError::new("only variables, and the fields of the page's objects (`el.value = x`), can be assigned to", line)),
            };
            let rhs = self.parse_expr()?;
            return Ok(Stmt::Assign(name, op, rhs, line));
        }
        Ok(Stmt::Expr(e))
    }

    fn parse_fn_rest(&mut self, name: String, line: u32) -> PResult<FnDef> {
        self.expect(&Tok::LParen, "`(`")?;
        let mut params = Vec::new();
        while !self.at(&Tok::RParen)? {
            if self.at(&Tok::DotDot)? {
                return self.err_at("a function takes no `...rest`: take a list");
            }
            if self.at(&Tok::LBrace)? {
                return self.destructured_params(&name, &params);
            }
            let pname = self.expect_ident("a parameter name")?;
            let ty = self.param_type(&pname)?;
            let default = if self.eat(&Tok::Assign)? { Some(self.parse_expr()?) } else { None };
            params.push(Param { name: pname.into(), ty, default });
            if !self.eat(&Tok::Comma)? {
                break;
            }
        }
        self.expect(&Tok::RParen, "`)`")?;
        // `fn f(a: int): int`, TypeScript's and Kotlin's result type (FEEDBACK45.md, Q-519).
        if self.at(&Tok::Colon)? {
            return self.err_at("a function's result type follows `->`: `fn f(a: int) -> int = ...`");
        }
        // `fn f(x: int) => int { … }`: TypeScript's arrow where the result type follows `->`
        // (FEEDBACK108.md, Q-1608; branch feedback107-109). `=> x + 1` is left to the body's error.
        if self.at(&Tok::FatArrow)? {
            let saved = self.save();
            self.next()?;
            let written = self.parse_type().ok().filter(|_| matches!(self.peek(), Ok(Tok::LBrace | Tok::Assign)));
            self.restore(saved);
            if let Some(t) = written {
                return self.err_at(format!("the result type follows `->`, not `=>`: `{} -> {} {{ … }}`", fn_head(&name, &params), t.text()));
            }
        }
        let ret = if self.eat(&Tok::Arrow)? {
            // What a mistake in it is told with (FEEDBACK108.md, Q-1608; branch feedback107-109).
            let was = std::mem::replace(&mut self.ret_type, true);
            let r = self.parse_type();
            self.ret_type = was;
            let r = r?;
            // `-> int[]`, `-> list[int]`: the item type, not the outer one (FEEDBACK108.md, Q-1608;
            // branch feedback107-109).
            if self.at(&Tok::LBracket)? {
                let (item, optional) = self.list_item_written(&r);
                return self.err_at(format!("a list's item type goes in `<>`: `{} -> list<{}>{}`", fn_head(&name, &params), item, if optional { "?" } else { "" }));
            }
            Some(r)
        } else {
            None
        };
        let bang_line = self.line()?;
        let err = if self.eat(&Tok::Bang)? {
            // `-> int ! { return 1 }`: no error type, and the body read as a map type
            // (FEEDBACK108.md, Q-1612; branch feedback107-109). Said at the `!`.
            if self.at(&Tok::LBrace)? && !self.shape_ahead() {
                // With the result type written, none made up (found in review).
                let ret = ret.as_ref().map_or_else(String::new, |r| format!(" -> {}", r.text()));
                let after = if ret.is_empty() { "a `!`" } else { "a `!` after the result type" };
                return Err(QuilloError::new(format!(
                    "{} names the error's type: `{}{} ! str {{ … }}`; drop the `!` if `{}` gives no error",
                    after, fn_head(&name, &params), ret, name
                ), bang_line));
            }
            Some(self.parse_type()?)
        } else {
            None
        };
        let effects = self.parse_with()?;
        if std::mem::take(&mut self.callers_ok) && self.eat_kw("for")? {
            if !self.eat(&Tok::LBracket)? {
                return self.err_at("after `for`, the services it takes calls from: for [\"shop\", \"orders\"]");
            }
            let mut names = Vec::new();
            while !self.eat(&Tok::RBracket)? {
                match self.next()?.tok {
                    Tok::Str(parts) => match lit_string(parts) {
                        Some(n) if !n.is_empty() => names.push(n),
                        _ => return self.err_at("a caller is named in plain text: for [\"shop\"]"),
                    },
                    other => return self.err_at(format!("a caller is named in plain text, like \"shop\", found {}", other.describe())),
                }
                if !self.eat(&Tok::Comma)? {
                    self.expect(&Tok::RBracket, "`]` after the callers")?;
                    break;
                }
            }
            if names.is_empty() {
                return self.err_at("`for []` takes no caller: leave `for` out, or name the services that may call it");
            }
            self.callers = Some(names);
        }
        let may = std::mem::take(&mut self.view_next);
        // A helper written inside a styled component or view is part of it.
        let scope = if may { None } else { self.styling.as_ref().and_then(|s| s.scope.clone()) };
        let component = !may && self.styling.as_ref().is_some_and(|s| s.component);
        let styling = Styling { owner: name.clone(), may, component, params: params.iter().map(|p| p.name.to_string()).collect(), locals: Vec::new(), scope, els: 0, marked: 0 };
        let outer = self.styling.replace(styling);
        let body = if self.eat(&Tok::Assign)? {
            self.measured(Self::parse_arrow_body)
        } else if self.at(&Tok::LBrace)? {
            // A function's body, for a `state` in it: told as a function's, where it was told as a
            // block's (FEEDBACK81.md, Q-1271, found by the coverage tests of feedback72-81; branch
            // feedback72-81).
            self.block_of = "fn";
            let body = self.measured(Self::parse_block);
            self.block_of = "";
            body
        } else {
            self.styling = outer;
            // What was found, always (FEEDBACK108.md, Q-1608; branch feedback107-109).
            let found = self.peek()?.describe();
            return self.err_at(format!("expected `=` or `{{` to start the body of `{}`, found {}", name, found));
        };
        let ours = std::mem::replace(&mut self.styling, outer);
        let (mut body, nesting) = body?;
        name_unmarked_styles(&mut body, ours);
        // Its `///` comment (FEEDBACK56.md, Q-854; branch feedback56).
        let doc = self.lx.doc_above(line);
        Ok(FnDef { name, params, ret, err, effects, server: false, mcp: false, component: false, test: false, body, line, nesting, file: self.file.clone(), doc, hot: Default::default(), request_use: Default::default(), runs_by_itself: Default::default(), run: 0 })
    }

    /// `style <css>` at a file's top level: the CSS of the components the file declares, and no
    /// one else's: their elements carry the file's mark too, and its rules need it, sent once for
    /// the file where a CSS value given to each component's `style` was sent once for each
    /// (FEEDBACK37.md, Q-457; branch feedback36-39). A function of its own holds it, which the
    /// program's styles are taken from as a component's are.
    fn file_style_stmt(&mut self, line: u32) -> PResult<Stmt> {
        if self.components > 0 {
            return Err(QuilloError::new("a file's `style` comes before its components, so that its rules are written where they are read", line));
        }
        let mut global = false;
        if matches!(self.peek()?, Tok::Ident(w) if w == "global") {
            let saved = self.save();
            self.next()?;
            if self.line()? == line && matches!(self.peek()?, Tok::Ident(_) | Tok::Str(_)) {
                global = true;
            } else {
                self.restore(saved);
            }
        }
        let e = self.parse_expr()?;
        let id = file_style_id(self.file.as_deref());
        self.file_style = Some(id.clone());
        self.file_styles += 1;
        let name = format!("{}{}_{:04}", FILE_STYLE, id, self.file_styles);
        let mut args = vec![e, Expr::Lit(Lit::Bool(global)), Expr::Lit(Lit::Str(id.as_str().into()))];
        if !global {
            args[1] = Expr::Lit(Lit::Nil);
        }
        let body = Expr::Block(vec![Stmt::Expr(Expr::Call(Box::new(Expr::Ident("__style".into(), line)), args, line))]);
        Ok(Stmt::Fn(Arc::new(FnDef { name, params: Vec::new(), ret: None, err: None, effects: None, server: false, mcp: false, component: false, test: false, body, line, nesting: 1, file: self.file.clone(), doc: None, hot: Default::default(), request_use: Default::default(), runs_by_itself: Default::default(), run: 0 })))
    }

    /// `style <css>` in a component's or view's body: the call of `__style`,
    /// which does nothing as the code runs; the CSS is taken when the
    /// program loads (`Interp::styles`).
    fn style_stmt(&mut self, line: u32) -> PResult<Stmt> {
        let (owner, params) = match &self.styling {
            Some(s) if s.may => {
                if s.els > 0 {
                    return Err(QuilloError::new(format!("`style` comes before the markup of `{}`", s.owner), line));
                }
                (s.owner.clone(), s.params.clone())
            }
            _ => return Err(QuilloError::new("`style` belongs in the body of a component or a view", line)),
        };
        // `style global ...`: sent with the component, its selectors as written
        // (a library whose classes are its own already, such as the UI kit's
        // `ui-`). `global` alone is a name like any other (FEEDBACK8.md, Q-068;
        // branch style-global).
        let mut global = false;
        if matches!(self.peek()?, Tok::Ident(w) if w == "global") {
            let saved = self.save();
            self.next()?;
            if self.line()? == line && matches!(self.peek()?, Tok::Ident(_) | Tok::Str(_)) {
                global = true;
            } else {
                self.restore(saved);
            }
        }
        let e = self.parse_expr()?;
        let mut read = None;
        crate::check::walk_expr(&e, &mut |x| {
            if let Expr::Ident(n, _) = x {
                if read.is_none() && params.contains(&n.to_string()) {
                    read = Some(n.clone());
                }
            }
        });
        if let Some(n) = read {
            return Err(QuilloError::new(
                format!("a style is the same for every `{}`, so it cannot read its parameter `{}`; set a class or `style=` on an element instead", owner, n),
                line,
            ));
        }
        let id = style_id(self.file.as_deref(), &owner);
        if let Some(s) = &mut self.styling {
            s.scope = Some(id);
        }
        let mut args = vec![e];
        if global {
            args.push(Expr::Lit(Lit::Bool(true)));
        }
        Ok(Stmt::Expr(Expr::Call(Box::new(Expr::Ident("__style".into(), line)), args, line)))
    }

    /// `int`, `str?`, or a union: `int | str | null`.
    /// `component Name(params) { state x = init ... <html/> }`. `state` statements
    /// may only appear directly in the body.
    fn parse_component(&mut self, line: u32) -> PResult<FnDef> {
        // `component mcp Card()`, which `quillo check` refuses: no component is a tool
        // (FEEDBACK56.md, Q-853; branch feedback56).
        let mcp = self.mcp_tag()?;
        let name = self.expect_ident("a component name")?;
        if !name.chars().next().map_or(false, |c| c.is_uppercase()) {
            return Err(QuilloError::new(format!("component names start with a capital letter: `{}`", name), line));
        }
        self.expect(&Tok::LParen, "`(`")?;
        let mut params = Vec::new();
        while !self.at(&Tok::RParen)? {
            if self.at(&Tok::DotDot)? {
                return self.err_at("a function takes no `...rest`: take a list");
            }
            if self.at(&Tok::LBrace)? {
                return self.destructured_params(&name, &params);
            }
            let pname = self.expect_ident("a parameter name")?;
            let ty = if self.eat(&Tok::Colon)? { Some(self.parse_type()?) } else { None };
            let default = if self.eat(&Tok::Assign)? { Some(self.parse_expr()?) } else { None };
            params.push(Param { name: pname.into(), ty, default });
            if !self.eat(&Tok::Comma)? {
                break;
            }
        }
        self.expect(&Tok::RParen, "`)`")?;
        let styling = Styling { owner: name.clone(), may: true, component: true, params: params.iter().map(|p| p.name.to_string()).collect(), locals: Vec::new(), scope: None, els: 0, marked: 0 };
        let outer = self.styling.replace(styling);
        let body = self.measured(|p| p.component_body(&name));
        let ours = std::mem::replace(&mut self.styling, outer);
        let (mut body, nesting) = body?;
        name_unmarked_styles(&mut body, ours);
        let doc = self.lx.doc_above(line);
        let def = FnDef { name, params, ret: None, err: None, effects: None, server: false, mcp, component: true, test: false, body, line, nesting, file: self.file.clone(), doc, hot: Default::default(), request_use: Default::default(), runs_by_itself: Default::default(), run: 0 };
        key_not_a_param(&def)?;
        Ok(def)
    }

    fn component_body(&mut self, name: &str) -> PResult<Expr> {
        Ok(if self.eat(&Tok::Assign)? {
            self.parse_expr()?
        } else if self.eat(&Tok::LBrace)? {
            let mut stmts = Vec::new();
            loop {
                self.skip_seps()?;
                if self.eat(&Tok::RBrace)? {
                    break;
                }
                if self.at(&Tok::Eof)? {
                    return self.err_at("unexpected end of input: missing `}`");
                }
                let l = self.line()?;
                if let Some(n) = self.state_decl()? {
                    self.expect(&Tok::Assign, "`=` after the state name")?;
                    let e = self.parse_expr()?;
                    self.hides_tables(std::iter::once(&*n));
                    stmts.push(Stmt::State(n, e, l));
                } else {
                    stmts.push(self.parse_stmt()?);
                }
                self.end_stmt()?;
            }
            Expr::Block(stmts)
        } else {
            return self.err_at(format!("expected `=` or `{{` to start the body of component `{}`", name));
        })
    }

    /// `state count = ...` (or `~count = ...`) in a component: the state's
    /// name, with what comes after it next. Otherwise nothing is taken, and
    /// `state` is a name like any other (`let state = ...`, `state.label`).
    fn state_decl(&mut self) -> PResult<Option<String>> {
        if self.eat(&Tok::Tilde)? {
            return self.expect_ident("a state name after `~`").map(Some);
        }
        if !matches!(self.peek()?, Tok::Ident(w) if w == "state") {
            return Ok(None);
        }
        let saved = self.save();
        self.next()?;
        if let Tok::Ident(n) = self.peek()? {
            let line = self.line()?;
            self.next()?;
            if self.at(&Tok::Assign)? {
                // `state reply = ...`: a state meant, with a keyword for its name.
                if KEYWORDS.contains(&n.as_str()) {
                    return Err(QuilloError::new(
                        format!("expected a state name, found `{}`, which is a keyword: pick another name", n),
                        line,
                    ));
                }
                return Ok(Some(n));
            }
            // `state n: int = 0`: a state takes the type of its value (FEEDBACK45.md, Q-519).
            if self.at(&Tok::Colon)? {
                return Err(QuilloError::new(format!("a `state` takes no type, but its value's: `state {} = 0`", n), line));
            }
        }
        self.restore(saved);
        Ok(None)
    }

    fn parse_type(&mut self) -> PResult<Ty> {
        self.nested(Self::parse_type_union)
    }

    fn parse_type_union(&mut self) -> PResult<Ty> {
        let mut names: Vec<String> = Vec::new();
        let mut optional = false;
        let mut elem = None;
        let mut fields = None;
        loop {
            let t = self.next()?;
            let name = match t.tok {
                Tok::Ident(s) => s,
                // `{ title: str, tags: list<str> }`: a map and its fields.
                Tok::LBrace => {
                    fields = Some(self.parse_shape(None)?);
                    "map".to_string()
                }
                // `"admin" | "member"`: one of these strings.
                Tok::Str(parts) => match lit_string(parts) {
                    Some(s) => serde_json::to_string(&s).unwrap_or_default(),
                    None => return Err(QuilloError::new("a string in a type cannot contain `${…}`", t.line)),
                },
                // `xs: [str]`: a route pattern's list, where a type writes `list<str>` (FEEDBACK108.md,
                // Q-1610; branch feedback107-109).
                Tok::LBracket => {
                    let inner = if self.at(&Tok::RBracket)? { None } else { self.parse_type().ok() };
                    let item = inner.map_or_else(|| "str".to_string(), |i| i.text());
                    return Err(QuilloError::new(format!("a list type is `list<{0}>` (`[{0}]` is how a route pattern writes it)", item), t.line));
                }
                // `(int, str)`: a tuple (FEEDBACK108.md, Q-1609; branch feedback107-109).
                Tok::LParen => {
                    let tuple = self.parse_type().is_ok() && self.at(&Tok::Comma).unwrap_or(false);
                    return Err(QuilloError::new(if tuple { NO_TUPLES.to_string() } else { "expected a type, found `(`".to_string() }, t.line));
                }
                other => return Err(QuilloError::new(format!("expected a type, found {}", other.describe()), t.line)),
            };
            let known = TYPE_NAMES.contains(&name.as_str()) || crate::ast::is_type_name(&name);
            // `map<str, int>`, `Box<int>`, `Optional<int>`: only `list` takes a type in `<>`; and
            // `fn(int) -> int` (FEEDBACK108.md, Q-1608 and Q-1609; branch feedback107-109).
            if known && name != "list" && self.at(&Tok::Lt)? && self.line()? == t.line {
                let msg = self.angled(&name);
                return Err(QuilloError::new(msg, t.line));
            }
            if name == "fn" && self.at(&Tok::LParen)? && self.line()? == t.line {
                return Err(QuilloError::new("a function's type is written `fn`, without its parameters", t.line));
            }
            // `list<int>`: what the list holds.
            if name == "list" && self.eat(&Tok::Lt)? {
                // `list<>` and `list<int, str>` (FEEDBACK108.md, Q-1609; branch feedback107-109).
                if self.at(&Tok::Gt)? {
                    return Err(QuilloError::new("a list's item type goes in `<>`: `list<int>`, or `list` for any items", t.line));
                }
                let e = self.parse_type()?;
                if self.at(&Tok::Comma)? {
                    self.next()?;
                    let other = self.parse_type().map_or_else(|_| "str".to_string(), |o| o.text());
                    return Err(QuilloError::new(format!("a list takes one item type: `list<{} | {}>`", e.text(), other), t.line));
                }
                elem = Some(Box::new(e));
                self.expect(&Tok::Gt, "`>` after the list's type")?;
                // In a `type`, this `>` ends the line: it is no comparison, to go on
                // past it (FEEDBACK16.md, Q-136; branch feedback20-fixes). Elsewhere a
                // body may stand on the next line, as it always could after `>`.
                if self.in_typedef {
                    self.lx.last = Some(Tok::RBracket);
                }
            }
            if name == "nil" {
                return Err(QuilloError::new("use `null` instead of `nil`", t.line));
            }
            if name == "null" {
                optional = true;
            } else if known || name.starts_with('"') {
                if !names.contains(&name) {
                    names.push(name);
                }
            } else {
                // `integer`, `string`, `ayn`: the type meant, when it is plain (FEEDBACK45.md,
                // Q-517; branch feedback40-43).
                let meant = match name.as_str() {
                    "integer" | "long" | "i64" | "i32" => Some("int"),
                    "string" | "text" | "String" => Some("str"),
                    "boolean" | "Boolean" => Some("bool"),
                    "double" | "f64" | "f32" | "real" => Some("float"),
                    "decimal" => Some("dec"),
                    "array" | "vec" | "Vec" => Some("list"),
                    "dict" | "object" | "record" | "hash" => Some("map"),
                    "function" | "func" | "lambda" => Some("fn"),
                    // A near name only when it is one edit away, or two with the same first letter
                    // (`strng`): `set` was said to be `dec`, and `unit` `int` (FEEDBACK108.md,
                    // Q-1611; branch feedback107-109).
                    _ => TYPE_NAMES
                        .iter()
                        .copied()
                        .filter(|t| {
                            let d = crate::check::edit_distance(&name, t);
                            d < name.len() && (d == 1 || (d == 2 && name.chars().next() == t.chars().next()))
                        })
                        .min_by_key(|t| (crate::check::edit_distance(&name, t), *t)),
                };
                // Types other languages have, and union words left unquoted (FEEDBACK108.md,
                // Q-1609 and Q-1611; branch feedback107-109).
                let msg = match name.as_str() {
                    "number" => "unknown type `number`: did you mean `num` (an int or a float)?".to_string(),
                    "set" => {
                        let item = if self.eat(&Tok::Lt)? { self.parse_type().map_or_else(|_| "int".to_string(), |i| i.text()) } else { "int".to_string() };
                        format!("there is no `set` type: a `list<{}>`, or a map with the items as keys", item)
                    }
                    "enum" => "there is no `enum`: a union of strings, `type Status = \"active\" | \"inactive\"`".to_string(),
                    "void" | "unit" => "there is no `void` or `unit`: a function that gives nothing has no `->`".to_string(),
                    _ => match meant {
                        Some(m) => format!("unknown type `{}`: did you mean `{}`?", name, m),
                        None if self.union_word(&name, &names)? => {
                            // With the word before it, or else the one after.
                            let before = names.iter().rev().find(|n| n.starts_with('"')).map(|n| n.trim_matches('"').to_string());
                            let (a, b) = match (before, self.next_union_word()?) {
                                (Some(w), _) => (w, name.clone()),
                                (None, Some(w)) => (name.clone(), w),
                                (None, None) => (name.clone(), "other".to_string()),
                            };
                            format!("unknown type `{}`: the words of a union are quoted, `\"{}\" | \"{}\"`", name, a, b)
                        }
                        None => format!("unknown type `{}` (known types: {}, null, and the program's own, which start with a capital letter)", name, TYPE_NAMES.join(", ")),
                    },
                };
                return Err(QuilloError::new(msg, t.line));
            }
            if self.eat(&Tok::Question)? {
                optional = true;
            }
            if !self.eat(&Tok::Bar)? {
                break;
            }
        }
        if names.is_empty() {
            names.push("any".into());
        }
        Ok(Ty { names, optional, elem, fields })
    }

    /// At the `<` after `name`, a type other than `list`: what to write instead (FEEDBACK108.md,
    /// Q-1608 and Q-1609; branch feedback107-109). The `<` and what it holds are read.
    fn angled(&mut self, name: &str) -> String {
        let _ = self.next();
        let first = self.parse_type().ok().map(|t| t.text());
        let second = if self.eat(&Tok::Comma).unwrap_or(false) { self.parse_type().ok().map(|t| t.text()) } else { None };
        let inner = first.clone().unwrap_or_else(|| "int".to_string());
        match name {
            "map" if self.ret_type => "only `list` takes a type in `<>`: `-> map`, or the map's fields, `-> { name: str }`".to_string(),
            "map" => "only `list` takes a type in `<>`: a map is `map`, or its fields, `{ name: str }`".to_string(),
            "Result" => format!("an error type goes after `!`: `-> {} ! {}`", inner, second.unwrap_or_else(|| "str".to_string())),
            "Promise" | "Future" | "Task" => format!("a function that waits gives its value: `-> {}`", inner),
            "Optional" | "Option" | "Maybe" | "Nullable" => format!("there is no `{}`: `{}?` is {} {} or null", name, inner, crate::ast::article(&inner), inner),
            "List" | "Array" => format!("there is no type `{}`: the builtin types are written in small letters, `list<{}>`", name, inner),
            "Map" | "Dict" | "HashMap" => format!("there is no type `{}`: a map is `map`, or its fields, `{{ name: str }}`", name),
            "Set" | "HashSet" => format!("there is no `{}` type: a `list<{}>`, or a map with the items as keys", name, inner),
            _ => format!("`{0}` takes no type in `<>`: write `{0}`", name),
        }
    }

    /// Whether `name`, a word no type has, stands in a union (`active | inactive`).
    fn union_word(&mut self, name: &str, names: &[String]) -> PResult<bool> {
        Ok(name.chars().all(|c| c.is_ascii_lowercase() || c == '_') && (!names.is_empty() || self.at(&Tok::Bar)?))
    }

    /// The word after the next `|`, if one follows: `inactive` of `active | inactive`.
    fn next_union_word(&mut self) -> PResult<Option<String>> {
        if !self.at(&Tok::Bar)? {
            return Ok(None);
        }
        let saved = self.save();
        self.next()?;
        let w = match self.next()?.tok {
            Tok::Ident(w) => Some(w),
            _ => None,
        };
        self.restore(saved);
        Ok(w)
    }

    /// `type Name = ...` after the `=`: a record's fields, each perhaps with
    /// a default (`role: str = "member"`), or another type.
    fn parse_typedef(&mut self, name: String, line: u32) -> PResult<TypeDef> {
        self.in_typedef = true;
        let r = self.typedef_body(name, line);
        self.in_typedef = false;
        r
    }

    fn typedef_body(&mut self, name: String, line: u32) -> PResult<TypeDef> {
        self.skip_seps()?;
        if self.eat(&Tok::LBrace)? {
            let mut defaults = Vec::new();
            let fields = self.parse_shape(Some(&mut defaults))?;
            // `type Load = { phase: "idle" } | { ... }`, as TypeScript has it (FEEDBACK74.md,
            // Q-1045; branch open-checks).
            if self.at(&Tok::Bar)? {
                return self.err_at(format!("a record in a union is named first: `type Idle = {{ ... }}`, then `type {} = Idle | ...`", name));
            }
            let keys = crate::value::KeysCell::new(fields.len());
            return Ok(TypeDef { name, keys, ty: Ty { names: vec!["map".into()], optional: false, elem: None, fields: Some(fields) }, defaults, line, id: TypeDef::next_id() });
        }
        let ty = self.parse_type()?;
        Ok(TypeDef { name, ty, defaults: Vec::new(), line, id: TypeDef::next_id(), keys: crate::value::KeysCell::new(0) })
    }

    /// The fields of a map type, after its `{`; with `defaults`, a record's,
    /// which may have them.
    fn parse_shape(&mut self, mut defaults: Option<&mut Vec<(String, Expr)>>) -> PResult<Vec<(String, Ty)>> {
        let mut fields: Vec<(String, Ty)> = Vec::new();
        loop {
            self.skip_list_seps()?;
            if self.eat(&Tok::RBrace)? {
                return Ok(fields);
            }
            let t = self.next()?;
            let key = match t.tok {
                Tok::Ident(s) => s,
                Tok::Str(parts) => match lit_string(parts) {
                    Some(s) => s,
                    None => return Err(QuilloError::new("map keys must be plain strings", t.line)),
                },
                other => return Err(QuilloError::new(format!("expected a field name, found {}", other.describe()), t.line)),
            };
            // `{ name: str, name: int }`: the second won (FEEDBACK45.md, Q-508; branch
            // feedback40-43).
            if fields.iter().any(|(f, _)| *f == key) {
                return Err(QuilloError::new(format!("field `{}` is named twice in this type", key), t.line));
            }
            self.expect(&Tok::Colon, &format!("`:` and a type after `{}`", key))?;
            let ty = match self.parse_type() {
                Ok(t) => t,
                // `{ str: name }`: the name and type swapped (FEEDBACK45.md, Q-519).
                Err(e) if TYPE_NAMES.contains(&key.as_str()) && e.msg.starts_with("unknown type") => {
                    let written = e.msg.split('`').nth(1).unwrap_or("x").to_string();
                    return Err(QuilloError::new(format!("`{0}: {1}` has the name and type swapped: write `{1}: {0}`", key, written), e.line));
                }
                Err(e) => return Err(e),
            };
            // `tags: list[str]?`: as a parameter's (FEEDBACK56.md, Q-861; branch feedback56).
            if self.at(&Tok::LBracket)? {
                let msg = self.list_hint(&key, &ty);
                return self.err_at(msg);
            }
            if let Some(ds) = defaults.as_deref_mut() {
                if self.eat(&Tok::Assign)? {
                    let e = self.parse_expr()?;
                    ds.retain(|(k, _)| *k != key);
                    ds.push((key.clone(), e));
                }
            }
            fields.retain(|(k, _)| *k != key);
            fields.push((key, ty));
            match self.peek()? {
                Tok::Comma | Tok::Newline | Tok::Semi | Tok::RBrace => {}
                other => return self.err_at(format!("expected `,` or `}}` in a map type, found {}", other.describe())),
            }
        }
    }

    fn read_word(&mut self) -> String {
        let mut s = String::new();
        while let Some(c) = self.lx.peek_char() {
            if c.is_alphanumeric() || c == '_' {
                s.push(c);
                self.lx.bump();
            } else {
                break;
            }
        }
        s
    }

    /// `with db, http`, if it is there: the effects a function, a route or a group may use.
    fn parse_with(&mut self) -> PResult<Option<Vec<String>>> {
        if !self.eat_kw("with")? {
            return Ok(None);
        }
        let mut effs = Vec::new();
        loop {
            let t = self.next()?;
            match t.tok {
                // `with db.analytics`: that database and no other; which there are, the whole program
                // says (FEEDBACK43.md, Q-496; branch feedback43-drivers).
                Tok::Ident(e) if e == "db" && self.at(&Tok::Dot)? => {
                    self.next()?;
                    let t = self.next()?;
                    match t.tok {
                        Tok::Ident(n) if !KEYWORDS.contains(&n.as_str()) => effs.push(format!("db.{}", n)),
                        other => return Err(QuilloError::new(format!("`with db.` is followed by the name of a database, `with db.main`, found {}", other.describe()), t.line)),
                    }
                }
                Tok::Ident(e) if EFFECTS.contains(&e.as_str()) => effs.push(e),
                other => {
                    // `with dbx`: the effect it is close to (FEEDBACK108.md, Q-008; branch
                    // feedback107-109).
                    let near = match &other {
                        Tok::Ident(w) => EFFECTS.iter().filter(|x| crate::check::edit_distance(w, x) <= if w.chars().count() <= 4 { 1 } else { 2 }).min_by_key(|x| crate::check::edit_distance(w, x)),
                        _ => None,
                    };
                    let near = near.map_or(String::new(), |x| format!(" (did you mean `{}`?)", x));
                    return Err(QuilloError::new(
                        format!("expected an effect after `with` ({}), found {}{}", EFFECTS.join(", "), other.describe(), near),
                        t.line,
                    ));
                }
            }
            if !self.eat(&Tok::Comma)? {
                break;
            }
        }
        Ok(Some(effs))
    }

    fn parse_route(&mut self, line: u32) -> PResult<RouteDef> {
        // `route offline GET /menu = ...`: the tag, after the keyword as `fn mcp`'s is; `route` is
        // a keyword, so the word after it is the tag or the method, and `offline` stays a name
        // everywhere else (FEEDBACK67.md, B.2; branch pwa). `route writes GET /confirm/code:str`
        // says that a GET's write is meant, read the same way; the two tags in either order, each
        // once (FEEDBACK70.md, Q-965; branch security).
        let (mut offline, mut writes) = (false, false);
        loop {
            let tag = if self.at_kw("offline")? {
                "offline"
            } else if self.at_kw("writes")? {
                "writes"
            } else {
                break;
            };
            let (saved, at) = (self.save(), self.line()?);
            self.next()?;
            if !(matches!(self.peek()?, Tok::Ident(_)) && self.line()? == at) {
                self.restore(saved);
                break;
            }
            let given = if tag == "offline" { &mut offline } else { &mut writes };
            if *given {
                return Err(QuilloError::new(format!("`{}` is written twice: once is enough, `route {} GET /...`", tag, tag), line));
            }
            *given = true;
        }
        let method = self.expect_ident("an HTTP method")?;
        if method == "offline" {
            return Err(QuilloError::new("`offline` comes before the method, and a page kept for offline is a GET: `route offline GET /menu = ...`", line));
        }
        if method == "writes" {
            return Err(QuilloError::new("`writes` comes before the method, and says that a GET's write is meant: `route writes GET /confirm/code:str = ...`", line));
        }
        if !METHODS.contains(&method.as_str()) {
            return Err(QuilloError::new(
                format!("unknown HTTP method `{}` (use one of {})", method, METHODS.join(", ")),
                line,
            ));
        }
        // What the browser keeps is a page, which it asks for with a GET: a POST, a PUT or a
        // DELETE is sent again, never kept (FEEDBACK67.md, B.2; branch pwa).
        if offline && method != "GET" {
            return Err(QuilloError::new(format!("`offline` keeps a page for when there is no network, and a page is a GET: `route offline {} ...` cannot be kept (`route offline GET /...` for the page that shows it)", method), line));
        }
        // A POST, a PUT, a PATCH or a DELETE is expected to write: only a GET needs saying so, and
        // an ANY route, which takes GET (FEEDBACK70.md, Q-965; branch security).
        if writes && method != "GET" && method != "ANY" {
            return Err(QuilloError::new(format!("`writes` is for GET routes (and ANY, which takes GET): it says that a GET's write is meant, where a POST, a PUT, a PATCH or a DELETE is expected to write; drop it (`route {} /...`)", method), line));
        }
        for tag in ["offline", "writes"] {
            if self.tag_ahead(0, tag) {
                return Err(QuilloError::new(format!("`{}` comes after `route`, before the method: `route {} {} /...`", tag, tag, method), line));
            }
        }
        let path = self.parse_path("after the method")?;
        let mut r = self.parse_route_rest(method, path, line)?;
        r.offline = offline;
        r.writes = writes;
        Ok(r)
    }

    /// Whether the word ahead, on this line, `n` characters on and past the spaces there, is
    /// `tag`: read by character, as a path is (FEEDBACK67.md, B.2; FEEDBACK70.md, Q-965).
    fn tag_ahead(&self, mut n: usize, tag: &str) -> bool {
        if self.peeked.is_some() {
            return false;
        }
        while matches!(self.lx.peek_char_at(n), Some(' ' | '\t')) {
            n += 1;
        }
        tag.chars().enumerate().all(|(i, c)| self.lx.peek_char_at(n + i) == Some(c)) && !self.lx.peek_char_at(n + tag.len()).is_some_and(|c| c.is_alphanumeric() || c == '_')
    }

    /// After `routes`: the tags of `routes offline /docs { ... }` (FEEDBACK67.md, B.2; branch pwa)
    /// and `routes writes /p { ... }` (FEEDBACK70.md, Q-965; branch security), in either order,
    /// each with a space after it and a group's path after them, taken; otherwise nothing is.
    fn group_tags(&mut self, line: u32) -> PResult<(bool, bool)> {
        if self.peeked.is_some() {
            return Ok((false, false));
        }
        // As the path after it would be read: past the spaces.
        self.lx.skip_spaces();
        let (mut n, mut offline, mut writes) = (0, false, false);
        loop {
            let Some(tag) = ["offline", "writes"].into_iter().find(|t| self.tag_ahead(n, t)) else { break };
            let mut m = n + tag.len();
            // `routes offline/docs { ... }`: the tag and the path in one piece, which was said as
            // "`routes` is no keyword" (coverage of 0.8.7, Q-1103; branch coverage-087).
            if self.lx.peek_char_at(m) == Some('/') {
                let tags: String = (0..m).filter_map(|i| self.lx.peek_char_at(i)).collect();
                let path: String = (m..).map_while(|i| self.lx.peek_char_at(i)).take_while(|c| !c.is_whitespace() && !matches!(c, '{' | '|')).collect();
                return Err(QuilloError::new(format!("`{}` is a tag, and a space goes between it and the group's path: `routes {} {} {{ ... }}`", tag, tags, path), line));
            }
            if !matches!(self.lx.peek_char_at(m), Some(' ' | '\t')) {
                break;
            }
            while matches!(self.lx.peek_char_at(m), Some(' ' | '\t')) {
                m += 1;
            }
            let given = if tag == "offline" { &mut offline } else { &mut writes };
            if *given {
                return Err(QuilloError::new(format!("`{}` is written twice: once is enough, `routes {} /...`", tag, tag), line));
            }
            *given = true;
            n = m;
        }
        if n == 0 || self.lx.peek_char_at(n) != Some('/') {
            return Ok((false, false));
        }
        for _ in 0..n {
            self.lx.bump();
        }
        Ok((offline, writes))
    }

    /// A route's or a group's path, read character by character: `/users/id:int/rest:path`.
    /// A parameter is its name, `:` and its type, and is written in no other way; the rest of
    /// the path is the type `path` (FEEDBACK127.md, Q-2073, the user's decisions of 2026-12-14;
    /// branch feedback123-130). `:id`, `:id(int)` and `*rest`, as 0.9.3 and before wrote them, are
    /// errors that name the rewrite, which `quillo fix` writes (`old_piece`).
    fn parse_path(&mut self, after: &str) -> PResult<Vec<Seg>> {
        self.lx.skip_spaces();
        if self.lx.peek_char() != Some('/') {
            return Err(QuilloError::new(format!("expected a path starting with `/` {}", after), self.lx.line));
        }
        let mut path = Vec::new();
        while self.lx.peek_char() == Some('/') {
            self.lx.bump();
            // `/a/{id}` or `/a/{id:int}`, as OpenAPI, Express 5, ASP.NET and FastAPI write a
            // parameter: read as the path `/a/` and a request pattern, it matched nothing
            // (FEEDBACK45.md, Q-506; branch feedback40-43).
            // Right after the root `/`, `{json}` is a request pattern, as it always was
            // (found in review).
            // Not `id` or `path`: there, `/{id}` is a parameter meant (found in review).
            const REQUEST: &[&str] = &["method", "query", "query_string", "params", "headers", "cookies", "body", "json", "form", "files", "ip"];
            if let Some((name, ty)) = self.braced_param().filter(|(n, _)| !(path.is_empty() && REQUEST.contains(&n.as_str()))) {
                // `{id:integer}`: the type as a path parameter takes it, `int`, which `integer` is
                // not (FEEDBACK108.md, Q-1611; branch feedback107-109).
                let written = ty.as_ref().map_or(name.clone(), |t| format!("{}:{}", name, t));
                return Err(QuilloError::new(not_written(&format!("{}:{}", name, path_type_or_str(ty.as_deref())), &format!("{{{}}}", written)), self.lx.line));
            }
            let start = self.lx.pos;
            // `/@name:str`, `/~name:str`: a parameter after a prefix of `@` or `~`, as profiles'
            // addresses are written (FEEDBACK53.md, Q-683; branch main).
            let mut prefix = String::new();
            while let Some(c @ ('@' | '~')) = self.lx.peek_char_at(prefix.len()) {
                prefix.push(c);
            }
            // What the piece starts with, past a prefix where a `:` follows it (`/@:name`, as it
            // was written): `/@` and `/@ann` are text.
            let first = match self.lx.peek_char_at(prefix.len()) {
                Some(':') => Some(':'),
                _ => self.lx.peek_char(),
            };
            match first {
                // As it was written up to 0.9.3: `:id`, `:id(int)`; and `:id:int`, `:id(\d+)`,
                // which were never taken (Q-2072).
                Some(':') => {
                    for _ in 0..=prefix.len() {
                        self.lx.bump();
                    }
                    let name = self.read_word();
                    if name.is_empty() {
                        return Err(QuilloError::new("a path parameter is its name, `:` and its type, as in `/users/id:int`: no name comes after this `:`", self.lx.line));
                    }
                    self.path_name(&name)?;
                    let mut ty = "str".to_string();
                    match self.lx.peek_char() {
                        Some('(') => {
                            // To the `)` that closes it, or the piece's end: a type, or another
                            // framework's pattern (`:id(\d+)`).
                            let mut inner = String::new();
                            let mut depth = 0;
                            while let Some(c) = self.lx.peek_char().filter(|c| !c.is_whitespace()) {
                                self.lx.bump();
                                match c {
                                    '(' => depth += 1,
                                    ')' => depth -= 1,
                                    _ => {}
                                }
                                if depth == 0 {
                                    break;
                                }
                                inner.push(c);
                            }
                            let inner = inner.get(1..).unwrap_or("").to_string();
                            if depth != 0 || !PATH_TYPES.contains(&inner.as_str()) {
                                let meant = path_type_meant(&inner);
                                let now = if PATH_TYPES.contains(&meant) {
                                    meant
                                } else if inner.contains("\\d") || inner.contains("0-9") {
                                    "int"
                                } else {
                                    "str"
                                };
                                let old: String = self.lx.text()[start..self.lx.pos].iter().collect();
                                return Err(QuilloError::new(
                                    format!("{}; its type is `int`, `float`, `dec`, `num`, `str` or `date`, and a path takes no pattern", not_written(&format!("{}{}:{}", prefix, name, now), &old)),
                                    self.lx.line,
                                ));
                            }
                            ty = inner;
                        }
                        Some(':') => {
                            self.lx.bump();
                            let t = self.read_word();
                            let old: String = self.lx.text()[start..self.lx.pos].iter().collect();
                            return Err(QuilloError::new(not_written(&format!("{}{}:{}", prefix, name, path_type_or_str(Some(&t))), &old), self.lx.line));
                        }
                        _ => {}
                    }
                    self.old_piece(start, &format!("{}{}:{}", prefix, name, ty))?;
                    path.push(Seg::Param(name, (ty != "str").then_some(ty), prefix));
                }
                // `*rest`, `*`: the rest of the path, as it was written up to 0.9.3.
                Some('*') => {
                    self.lx.bump();
                    let name = self.read_word();
                    self.path_name(&name)?;
                    let name = if name.is_empty() { "rest".to_string() } else { name };
                    self.rest_is_last(&name)?;
                    self.old_piece(start, &format!("{}:path", name))?;
                    path.push(Seg::Rest(name));
                }
                Some(c) if is_path_char(c) => {
                    let mut s = String::new();
                    while let Some(c) = self.lx.peek_char() {
                        if !is_path_char(c) {
                            break;
                        }
                        s.push(c);
                        self.lx.bump();
                    }
                    // `/users/${id}`, `/@{name}`: a template's or OpenAPI's parameter after what
                    // a piece may now hold, taken for the text `$` and a request pattern
                    // (FEEDBACK53.md, Q-683; found in review).
                    if self.lx.peek_char() == Some('{') {
                        let name: String = (1..).map_while(|i| self.lx.peek_char_at(i).filter(|c| c.is_alphanumeric() || *c == '_')).collect();
                        let name = if name.is_empty() { "name".to_string() } else { name };
                        let before = s.trim_end_matches('$');
                        return Err(QuilloError::new(not_written(&format!("{}{}:str", before, name), &format!("{}{{{}}}", s, name)), self.lx.line));
                    }
                    if self.lx.peek_char() == Some(':') {
                        // `id:int`: the piece is a parameter's name, and its type follows.
                        let name = s[prefix.len()..].to_string();
                        self.lx.bump();
                        let t = self.read_word();
                        // `/user-id:int`, `/v1.id:int`: more than a name before the `:`.
                        if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                            return Err(QuilloError::new(
                                format!("`{}` is no name the route can read: a parameter is a piece of its own, named as a variable is, `/users/id:int` (after `@` or `~` at most)", name),
                                self.lx.line,
                            ));
                        }
                        self.path_name(&name)?;
                        match t.as_str() {
                            // Text needs no reading: as it comes, at a request.
                            "str" => path.push(Seg::Param(name, None, prefix)),
                            "int" | "float" | "dec" | "num" | "date" => path.push(Seg::Param(name, Some(t), prefix)),
                            "path" => {
                                if !prefix.is_empty() {
                                    return Err(QuilloError::new(format!("`{0}:path` takes whole pieces of the path, so nothing comes before its name: `/{0}:path`", name), self.lx.line));
                                }
                                self.rest_is_last(&name)?;
                                path.push(Seg::Rest(name));
                            }
                            "" => {
                                return Err(QuilloError::new(
                                    format!("a path parameter's type comes right after its `:`, with no space: `{0}:int`, `{0}:str` (`int`, `float`, `dec`, `num`, `str`, `date`, or `path` for the rest of the path)", name),
                                    self.lx.line,
                                ));
                            }
                            other => {
                                let meant = path_type_meant(other);
                                let hint = if PATH_TYPES.contains(&meant) { format!(": write `{}:{}`", name, meant) } else { String::new() };
                                return Err(QuilloError::new(
                                    format!("`{}` is no type of a path parameter, which is `int`, `float`, `dec`, `num`, `str`, `date`, or `path` for the rest of the path{}", other, hint),
                                    self.lx.line,
                                ));
                            }
                        }
                    } else {
                        // Decoded, as a request's pieces are before they are compared: `/a%20b` took
                        // only `/a%2520b` (found in review).
                        path.push(Seg::Lit(if s.contains('%') { crate::server::percent_decode(&s, false) } else { s }));
                    }
                }
                _ => {}
            }
            // `/a/id:int.csv`, `/a+b`, `/<int:id>`: a character the path cannot hold, where the
            // route line went on to say it expected its body (Q-546).
            if let Some(c) = self.lx.peek_char() {
                if !c.is_whitespace() && !matches!(c, '/' | '{' | '=' | '?' | '|' | ')' | ',' | ';') {
                    // `<int:id>` (Flask, Django), `[id]` and `[...rest]` (Next.js, SvelteKit).
                    if let Some((now, wrote)) = self.foreign_param() {
                        return Err(QuilloError::new(not_written(&now, &wrote), self.lx.line));
                    }
                    let hint = if c == ':' { ": a parameter is a piece of its own, `/a/b:int`" } else { "" };
                    return Err(QuilloError::new(format!("a path cannot hold `{}` here{}", c, hint), self.lx.line));
                }
            }
        }
        self.lx.last = Some(Tok::RParen);
        Ok(path)
    }

    /// `/users/if:int`, `/users/1st:int`: a name the route's body can never read (Q-546).
    fn path_name(&self, name: &str) -> PResult<()> {
        if KEYWORDS.contains(&name) || name.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(QuilloError::new(format!("`{}` is no name the route can read: a parameter is named as a variable is, `/users/id:int`", name), self.lx.line));
        }
        Ok(())
    }

    /// `/f/rest:path/more`: what came after the rest was never compared (FEEDBACK47.md, Q-540;
    /// branch feedback40-43).
    fn rest_is_last(&self, name: &str) -> PResult<()> {
        if self.lx.peek_char() == Some('/') {
            return Err(QuilloError::new(format!("`{}:path` takes the rest of the path, so it comes last: nothing can follow it", name), self.lx.line));
        }
        Ok(())
    }

    /// A piece written as 0.9.3 and before wrote it, from `start` to here, and as it is written
    /// now, `new`: an error that names the rewrite; and under `quillo fix`, which notes the
    /// rewrite and writes it, no error (FEEDBACK127.md, Q-2073; branch feedback123-130).
    fn old_piece(&self, start: usize, new: &str) -> PResult<()> {
        let text = self.lx.text();
        let old: String = text[start..self.lx.pos].iter().collect();
        let noted = PATH_FIXES.with(|f| match f.borrow_mut().as_mut() {
            Some(list) => {
                let from = text[..start].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
                list.push(PathFix { line: self.lx.line, col: start - from, old: old.clone(), new: new.to_string() });
                true
            }
            None => false,
        });
        if noted {
            return Ok(());
        }
        Err(QuilloError::new(format!("{}: `quillo fix` rewrites the program's paths", not_written(new, &old)), self.lx.line))
    }

    /// At a `<` or a `[` in a path: `<int:id>`, `<id>`, `[id]` or `[...rest]`, as other frameworks
    /// write a parameter, as Quillo writes it, and as it is written here.
    fn foreign_param(&self) -> Option<(String, String)> {
        let (open, close) = match self.lx.peek_char()? {
            '<' => ('<', '>'),
            '[' => ('[', ']'),
            _ => return None,
        };
        let inner: String = (1..).map_while(|i| self.lx.peek_char_at(i).filter(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '='))).collect();
        if inner.is_empty() || self.lx.peek_char_at(1 + inner.chars().count()) != Some(close) {
            return None;
        }
        let wrote = format!("{}{}{}", open, inner, close);
        let now = match (inner.strip_prefix("..."), inner.split_once(':'), inner.split_once('=')) {
            (Some(rest), _, _) => format!("{}:path", rest),
            // Flask's `<path:rest>` is the rest of the path too.
            (_, Some((t, n)), _) => format!("{}:{}", n, path_type_or_str(Some(t))),
            (_, _, Some((n, t))) => format!("{}:{}", n, path_type_or_str(Some(t))),
            _ => format!("{}:str", inner),
        };
        let name = now.split(':').next().unwrap_or("");
        (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some((now, wrote))
    }

    /// A parameter's `: type`, if it has one, and what other languages' forms of it mean
    /// (FEEDBACK45.md, Q-519; branch feedback40-43): `int: a` swapped, `a int` (Go), `int a` (C,
    /// Java), `a?: int` and `a: ?int`, `int[]` and `list[int]`.
    fn param_type(&mut self, pname: &str) -> PResult<Option<Ty>> {
        let typed = |n: &str| TYPE_NAMES.contains(&n);
        match self.peek()?.clone() {
            Tok::Ident(t) if typed(&t) => {
                return self.err_at(format!("a parameter's type follows its name after `:`: `{}: {}`", pname, t));
            }
            Tok::Ident(n) if typed(pname) => {
                return self.err_at(format!("a parameter's type follows its name after `:`: `{}: {}`", n, pname));
            }
            Tok::Question => {
                return self.err_at(format!("`?` goes after the type, for a value that may be null: `{}: int?`; for one that may be left out, give it a default, `{} = 0`", pname, pname));
            }
            Tok::Colon => {}
            _ => return Ok(None),
        }
        self.next()?;
        if self.at(&Tok::Question)? {
            return self.err_at(format!("`?` goes after the type: `{}: int?`", pname));
        }
        let ty = match self.parse_type() {
            Ok(t) => t,
            // `int: a`: the name is a type's, the type is no type.
            Err(e) if typed(pname) && e.msg.starts_with("unknown type") => {
                let written = e.msg.split('`').nth(1).unwrap_or("x").to_string();
                return Err(QuilloError::new(format!("`{0}: {1}` has the name and type swapped: write `{1}: {0}`", pname, written), e.line));
            }
            Err(e) => return Err(e),
        };
        if self.at(&Tok::LBracket)? {
            let msg = self.list_hint(pname, &ty);
            return self.err_at(msg);
        }
        Ok(Some(ty))
    }

    /// At a `[` after the type `ty` of `name`: `list[str]` or `str[]`, as TypeScript, Python and
    /// most of what an AI has read write a list's type. Where the item type goes, with the one
    /// written and a `?` after the `]`: `tags: list<str>?`, for a parameter and a map's or a
    /// record's field alike (FEEDBACK56.md, Q-861; branch feedback56).
    fn list_hint(&mut self, name: &str, ty: &Ty) -> String {
        let (item, optional) = self.list_item_written(ty);
        format!("a list's item type goes in `<>`: `{}: list<{}>{}`", name, item, if optional { "?" } else { "" })
    }

    /// At a `[` after the type `ty`: the item type meant, `int` of `int[]` and of `list[int]`, and
    /// whether a `?` follows the `]`. The `[` is not read.
    fn list_item_written(&mut self, ty: &Ty) -> (String, bool) {
        let saved = self.save();
        let _ = self.next();
        let inner = if self.at(&Tok::RBracket).unwrap_or(true) { None } else { self.parse_type().ok() };
        let optional = self.eat(&Tok::RBracket).unwrap_or(false) && self.at(&Tok::Question).unwrap_or(false);
        self.restore(saved);
        let item = match inner {
            Some(t) => t.text(),
            // `list[]`: no item type was written.
            None if ty.names == ["list"] && ty.elem.is_none() => "int".to_string(),
            None => ty.text(),
        };
        (item, optional)
    }

    /// At a `{` after a `!`: whether a map type follows (`{ code: int }`), not a body.
    fn shape_ahead(&mut self) -> bool {
        let saved = self.save();
        let _ = self.next();
        let _ = self.skip_list_seps();
        let key = matches!(self.next().map(|t| t.tok), Ok(Tok::Ident(_) | Tok::Str(_)));
        let shape = key && self.at(&Tok::Colon).unwrap_or(false);
        self.restore(saved);
        shape
    }

    /// `{id}` or `{id:int}` just after a path's `/`: its name and type. Not a request pattern
    /// (`{ json: ... }`), which has spaces or more than a name.
    fn braced_param(&self) -> Option<(String, Option<String>)> {
        if self.lx.peek_char() != Some('{') {
            return None;
        }
        let word = |from: usize| -> (String, usize) {
            let mut w = String::new();
            let mut n = from;
            while let Some(c) = self.lx.peek_char_at(n).filter(|c| c.is_alphanumeric() || *c == '_') {
                w.push(c);
                n += 1;
            }
            (w, n)
        };
        let (name, mut n) = word(1);
        if name.is_empty() {
            return None;
        }
        let mut ty = None;
        if self.lx.peek_char_at(n) == Some(':') {
            let (t, m) = word(n + 1);
            if t.is_empty() {
                return None;
            }
            ty = Some(t);
            n = m;
        }
        (self.lx.peek_char_at(n) == Some('}')).then_some((name, ty))
    }

    fn parse_route_rest(&mut self, method: String, path: Vec<Seg>, line: u32) -> PResult<RouteDef> {
        // Mistakes on the route line, each said for what it is (FEEDBACK47.md, Q-546; branch
        // feedback40-43).
        self.lx.skip_spaces();
        if self.peeked.is_none() && self.lx.peek_char() == Some('/') {
            return self.err_at("a path has no spaces: write it in one piece, `/a/b`");
        }
        if self.at(&Tok::Bar)? {
            return self.err_at("a route has no middleware of its own: put it in a group, `routes /x | g { route ... }`, or call it in the body, `request | g`");
        }
        let query = if self.eat(&Tok::Question)? {
            if !self.at(&Tok::LBrace)? {
                return self.err_at("expected `{` with query parameters after `?`");
            }
            Some(self.parse_pattern()?)
        } else {
            None
        };

        // `{ json: {...} } { body }` or `{ ... } = expr`: a pattern, then the body.
        let mut body_pat = None;
        if self.at(&Tok::LBrace)? {
            let saved = self.save();
            let at = self.line()?;
            let res = self.parse_inner_pattern();
            let is_pat = match &res {
                Ok(_) => matches!(self.peek(), Ok(Tok::LBrace) | Ok(Tok::Assign)) || matches!(self.peek(), Ok(Tok::Ident(k)) if k == "with"),
                Err(_) => false,
            };
            // Its names, once the braces are a pattern (Q-785).
            if let (true, Ok(p)) = (is_pat, &res) {
                bound_once(p, at)?;
            }
            if let (Ok(Pattern::Record(fields)), false) = (&res, is_pat) {
                if self.at(&Tok::Question)? {
                    return self.err_at("the query pattern goes before the request pattern: `route POST /x ? { q: str } { json: j } = ...`");
                }
                // Only when the braces are no body either: `{ "hi" }`, `{ n }` and `{ request }`
                // are blocks (found in review).
                let ends = matches!(self.peek(), Ok(Tok::Newline | Tok::Eof | Tok::RBrace));
                let is_block = ends && {
                    let after = self.save();
                    self.restore(saved.clone());
                    let ok = self.parse_block().is_ok();
                    self.restore(after);
                    ok
                };
                if ends && !is_block {
                    const REQUEST: &[&str] = &["json", "form", "headers", "query", "cookies", "files", "body", "method", "path", "params", "ip", "host"];
                    return if !fields.is_empty() && fields.iter().all(|f| REQUEST.contains(&f.path[0].as_str())) {
                        Err(QuilloError::new("this request pattern has no body after it: `= ...` or `{ ... }`", line))
                    } else {
                        Err(QuilloError::new("a route's `{` starts its body, or its request pattern: to answer this map, write `= { ... }`", line))
                    };
                }
            }
            if is_pat {
                body_pat = res.ok();
            } else {
                self.restore(saved);
            }
        }
        if let Some(name) = body_pat.as_ref().and_then(bare_alternative) {
            return Err(QuilloError::new(format!(
                "`| {}` after a request pattern is another pattern, one that takes any request, so the route always runs: a route has no middleware of its own; put it in a group, `routes /x | {} {{ route ... }}`, or call it in the body",
                name, name
            ), line));
        }

        // `with db`: what the route may do, as for a function (branch feedback40-43).
        let effects = self.parse_with()?;
        // `route POST /x with db { json: j } = j`: the pattern was read as the body (Q-546).
        if effects.is_some() && body_pat.is_none() && self.at(&Tok::LBrace)? {
            let saved = self.save();
            let pat = self.parse_inner_pattern();
            let pattern_then_body = pat.is_ok() && matches!(self.peek(), Ok(Tok::LBrace | Tok::Assign));
            self.restore(saved);
            if pattern_then_body {
                return self.err_at("the request pattern goes before `with`: `route POST /x { json: j } with db = ...`");
            }
        }
        let body = if self.eat(&Tok::Assign)? {
            self.parse_expr()?
        } else if self.at(&Tok::LBrace)? {
            self.parse_block()?
        } else if self.at_kw("offline")? {
            // FEEDBACK67.md wrote it so: `route GET /menu offline = ...` (B.2; branch pwa).
            return self.err_at(format!("`offline` comes after `route`, before the method: `route offline {} {} ...`", method, shown_path(&path)));
        } else if self.at_kw("writes")? {
            // As `offline` there (FEEDBACK70.md, Q-965; branch security).
            return self.err_at(format!("`writes` comes after `route`, before the method: `route writes {} {} ...`", method, shown_path(&path)));
        } else {
            return self.err_at("expected `=` or `{` to start the route body");
        };
        // The names the path, the query pattern and the request pattern bind together: one bound
        // by two of them was one value of the three with nothing said, the request's last
        // (found in review; the guide has no rule for it).
        // A path's own name written twice is said by `check` as such: each once here.
        let mut named: Vec<&String> = Vec::new();
        for seg in &path {
            if let Seg::Param(n, _, _) | Seg::Rest(n) = seg {
                if !named.contains(&n) {
                    named.push(n);
                }
            }
        }
        // The query and request patterns are moved in and back out, not copied: a copy of one
        // nested as deep as the parser takes overflowed 512 KiB in a debug build (FEEDBACK113.md,
        // Q-1793; branch feedback113).
        let mut all: Vec<Pattern> = named.into_iter().map(|n| Pattern::Bind(n.clone().into())).collect();
        let (has_query, has_body) = (query.is_some(), body_pat.is_some());
        all.extend(query);
        all.extend(body_pat);
        let together = Pattern::List(all, None);
        if let Some(n) = bound_twice_in(&together, true) {
            return Err(QuilloError::new(format!("`{}` is bound twice by this route, by two of its path, its query pattern and its request pattern: name one apart with `as` (`? {{ {}: str as query_{} }}`)", n, n, n), line));
        }
        tested_once_in(&together, true, &[&body], line)?;
        let Pattern::List(mut all, _) = together else { unreachable!("made as a list above") };
        let body_pat = if has_body { all.pop() } else { None };
        let query = if has_query { all.pop() } else { None };
        let uses_request = body_pat.is_some()
            || names_request(&body)
            || query.as_ref().map_or(false, pattern_names_request);
        let reads_visitor = body_pat.as_ref().is_some_and(pattern_reads_visitor)
            || request_use(|f| {
                query.iter().chain(body_pat.iter()).for_each(|p| crate::check::walk_pattern(p, f));
                crate::check::walk_expr(&body, f)
            })
            .1;
        Ok(RouteDef { method, path, query, body_pat, guards: Vec::new(), body, line, file: self.file.clone(), uses_request, reads_visitor, middleware_reads: Default::default(), middleware_beyond: Default::default(), effects, limit: None, offline: false, writes: false }.limited())
    }

    /// Whether what follows `routes` is a group's path: `/` and a path
    /// (`/admin`, `/:team`), or `/` alone before `|`, `{` or `with` (a group at
    /// the root). `routes / 2` is a division (branch route-groups).
    /// `routes GET /a { ... }` and `routes admin { ... }`: what a group is not, said as such
    /// rather than as a misspelt `route` (FEEDBACK47.md, Q-546; branch feedback40-43).
    fn group_slip(&self) -> Option<String> {
        let mut n = 0;
        let mut word = String::new();
        while let Some(c) = self.lx.peek_char_at(n) {
            if !(c.is_alphanumeric() || c == '_') {
                break;
            }
            word.push(c);
            n += 1;
        }
        if word.is_empty() {
            return None;
        }
        // The rest of a path written without its `/`, `routes writes-x { ... }`, which was said as
        // "`routes` is no keyword" (coverage of 0.8.7, Q-1103; branch coverage-087).
        let mut path = word.clone();
        let mut p = n;
        while let Some(c) = self.lx.peek_char_at(p).filter(|c| is_path_char(*c)) {
            path.push(c);
            p += 1;
        }
        while matches!(self.lx.peek_char_at(n), Some(' ' | '\t')) {
            n += 1;
        }
        while matches!(self.lx.peek_char_at(p), Some(' ' | '\t')) {
            p += 1;
        }
        let next = self.lx.peek_char_at(n);
        if METHODS.contains(&word.as_str()) && next == Some('/') {
            return Some(format!("a group takes no method, each of its routes has one: `routes /... {{ route {} /... = ... }}`", word));
        }
        if matches!(self.lx.peek_char_at(p), Some('{' | '|')) && !KEYWORDS.contains(&word.as_str()) {
            return Some(format!("a group's path starts with `/`: `routes /{} {{ ... }}`", path));
        }
        None
    }

    fn group_ahead(&self) -> bool {
        if self.lx.peek_char() != Some('/') {
            return false;
        }
        match self.lx.peek_char_at(1) {
            // What a piece may start with (`/@:name`, `/~me`), as the path reader takes it
            // (FEEDBACK53.md, Q-683; found in review).
            Some(c) if is_path_char(c) || matches!(c, ':' | '*') => true,
            _ => {
                let mut n = 1;
                while matches!(self.lx.peek_char_at(n), Some(' ' | '\t')) {
                    n += 1;
                }
                // `routes / with db { ... }`: `with` and a space (branch feedback40-43).
                let with = "with".chars().enumerate().all(|(i, c)| self.lx.peek_char_at(n + i) == Some(c))
                    && matches!(self.lx.peek_char_at(n + 4), Some(' ' | '\t'));
                with || matches!(self.lx.peek_char_at(n), Some('|' | '{'))
            }
        }
    }

    /// `routes /prefix | middleware ... { request pattern } { routes }`, the
    /// prefix and the rest added to those of the groups around it: its routes,
    /// each with the prefix before its path, the middleware called before its
    /// body (`__answer(m(request))`: a `reply` in it, or a response it gives,
    /// answers instead), and the pattern matched with its own (branch
    /// route-groups).
    /// `offline`: the group's tag, or a group's around it: each GET route in it is kept for offline
    /// (FEEDBACK67.md, B.2; branch pwa). `writes`, the same way: each GET route in it writes on
    /// purpose (FEEDBACK70.md, Q-965; branch security).
    #[allow(clippy::too_many_arguments)]
    fn parse_group(&mut self, line: u32, prefix: &[Seg], before: &[(Expr, u32)], guards: &[Pattern], outer: &Option<Vec<String>>, offline: bool, writes: bool) -> PResult<Vec<RouteDef>> {
        let mut path = prefix.to_vec();
        path.extend(self.parse_path("after `routes`")?);
        let mut before = before.to_vec();
        while self.eat(&Tok::Bar)? {
            // Its call is told of at the line it is written on.
            let at = self.line()?;
            before.push((self.parse_or()?, at));
        }
        // `routes /admin | signed_in with db { ... }`: what every route in it, and its
        // middleware, may do; a group inside narrows it further (branch feedback40-43).
        let with_line = self.line()?;
        let effects = match (outer, self.parse_with()?) {
            (None, mine) => mine,
            (Some(o), None) => Some(o.clone()),
            (Some(o), Some(mine)) => {
                if let Some(e) = mine.iter().find(|e| !o.contains(e)) {
                    return Err(QuilloError::new(format!("this group asks for `{}`, which the group around it does not allow (`with {}`)", e, o.join(", ")), with_line));
                }
                Some(mine)
            }
        };
        if self.at(&Tok::Bar)? {
            return self.err_at("a group's middleware goes before `with`: `routes /admin | signed_in with db { ... }`");
        }
        if self.at(&Tok::Question)? {
            return self.err_at("a group takes no query pattern: put `? { ... }` on each route that reads it");
        }
        let mut guards = guards.to_vec();
        if self.at(&Tok::LBrace)? {
            let saved = self.save();
            let at = self.line()?;
            match self.parse_inner_pattern() {
                Ok(p) if self.at(&Tok::LBrace)? => {
                    bound_once(&p, at)?;
                    // `routes /api { headers: ... } | g { ... }`: `| g` was an alternative that
                    // takes anything, so neither the pattern nor `g` ever refused a request
                    // (FEEDBACK47.md, Q-536; branch feedback40-43).
                    if let Some(name) = bare_alternative(&p) {
                        return Err(QuilloError::new(format!(
                            "`| {}` after a request pattern is another pattern, one that takes any request: a group's middleware goes before the pattern, `routes {} | {} {{ headers: ... }} {{ ... }}`",
                            name, shown_path(&path), name
                        ), line));
                    }
                    guards.push(p)
                }
                _ => self.restore(saved),
            }
        }
        if !self.eat(&Tok::LBrace)? {
            return self.err_at("expected `{` and the group's routes");
        }
        let mut out = Vec::new();
        loop {
            self.skip_seps()?;
            if self.eat(&Tok::RBrace)? {
                break;
            }
            let at = self.line()?;
            match self.peek()? {
                Tok::Ident(k) if k == "route" => {
                    self.next()?;
                    let mut r = self.parse_route(at)?;
                    // `routes /docs/rest:path { route GET /edit ... }`: the group's rest took every
                    // path under it, so its first route answered them all (Q-540).
                    if let (Some(Seg::Rest(name)), false) = (path.last(), r.path.is_empty()) {
                        return Err(QuilloError::new(format!(
                            "`{0}:path` takes the rest of the path, so it comes last: a route in this group can add nothing after it; give the group no rest, and each route its own (`route GET /edit/{0}:path`)",
                            name
                        ), at));
                    }
                    let mut full = path.clone();
                    full.append(&mut r.path);
                    r.path = full;
                    // `routes /t/team:int | member_of(team) { route POST /move { json: { team: int } } }`:
                    // the body's `team` took the path's place in the middleware's call, so a
                    // request chose whose team it was checked against (found in review).
                    let mut bound = Vec::new();
                    for p in r.query.iter().chain(r.body_pat.iter()).chain(r.guards.iter()) {
                        crate::check::pattern_names(p, &mut bound);
                    }
                    for (m, _) in &before {
                        let mut read = Vec::new();
                        crate::check::walk_expr(m, &mut |x| {
                            if let Expr::Ident(n, _) = x {
                                read.push(n.to_string());
                            }
                        });
                        if let Some(n) = bound.iter().find(|n| read.contains(n)) {
                            return Err(QuilloError::new(format!(
                                "this route's pattern binds `{0}`, which the group's middleware reads: it would be called with the request's `{0}`, not the path's; name the field otherwise (`{{ json: {{ {0}: other }} }}`)",
                                n
                            ), at));
                        }
                    }
                    let mut gs = guards.clone();
                    gs.append(&mut r.guards);
                    r.guards = gs;
                    if !before.is_empty() {
                        let mut stmts = guard_calls(&before);
                        stmts.push(Stmt::Expr(std::mem::replace(&mut r.body, Expr::Lit(Lit::Nil))));
                        r.body = Expr::Block(stmts);
                    }
                    r.uses_request = r.uses_request || !before.is_empty() || !r.guards.is_empty();
                    r.reads_visitor = r.reads_visitor || r.guards.iter().any(pattern_reads_visitor);
                    if let Some(g) = &effects {
                        match &r.effects {
                            Some(own) => {
                                if let Some(e) = own.iter().find(|e| !g.contains(e) && !(e.starts_with("db.") && g.iter().any(|g| g == "db"))) {
                                    return Err(QuilloError::new(format!("this route asks for `{}`, which its group does not allow (`with {}`)", e, g.join(", ")), at));
                                }
                            }
                            None => r.effects = Some(g.clone()),
                        }
                    }
                    r.offline |= offline && r.method == "GET";
                    r.writes |= writes && (r.method == "GET" || r.method == "ANY");
                    out.push(r.limited());
                }
                Tok::Ident(k) if k == "routes" => {
                    self.next()?;
                    let (tag, writes_tag) = self.group_tags(at)?;
                    let inner = self.parse_group(at, &path, &before, &guards, &effects, offline || tag, writes || writes_tag)?;
                    // As at the top level (Q-546): a group inside another with nothing in it.
                    if inner.iter().all(|r| r.method == crate::ast::GUARD_METHOD) {
                        return Err(QuilloError::new("this `routes` group has no routes in it", at));
                    }
                    if tag && !inner.iter().any(|r| r.offline) {
                        return Err(QuilloError::new(OFFLINE_NO_PAGE, at));
                    }
                    if writes_tag && !inner.iter().any(|r| r.writes) {
                        return Err(QuilloError::new(WRITES_NO_PAGE, at));
                    }
                    out.extend(inner);
                }
                other => return self.err_at(format!("a `routes` group holds `route` and `routes`, found {}", other.describe())),
            }
            self.end_stmt()?;
        }
        // Its middleware for what no route of it answers (Q-539): after the routes of groups
        // inside it, whose own guards are nearer.
        if !before.is_empty() {
            let mut guard_path = path.clone();
            if !matches!(guard_path.last(), Some(Seg::Rest(_))) {
                guard_path.push(Seg::Rest("__rest".into()));
            }
            let mut body = guard_calls(&before);
            body.push(Stmt::Expr(Expr::Lit(Lit::Nil)));
            out.push(
                RouteDef {
                    method: crate::ast::GUARD_METHOD.to_string(),
                    path: guard_path,
                    query: None,
                    body_pat: None,
                    // The group's request pattern (a host's) says which requests are under it.
                    guards: guards.clone(),
                    body: Expr::Block(body),
                    line,
                    file: self.file.clone(),
                    uses_request: true,
                    reads_visitor: guards.iter().any(pattern_reads_visitor),
                    middleware_reads: Default::default(),
                    middleware_beyond: Default::default(),
                    effects: effects.clone(),
                    limit: None,
                    offline: false,
                    writes: false,
                }
                .limited(),
            );
        }
        Ok(out)
    }

    /// Runs `f` with `name => ...` arrows allowed again (inside brackets).
    fn no_bare_arrow_off<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        let saved = std::mem::replace(&mut self.no_bare_arrow, 0);
        let r = f(self);
        self.no_bare_arrow = saved;
        r
    }

    /// After `(`: `(a, b: int = 1): T => body` if that is what follows,
    /// otherwise nothing is consumed.
    fn try_arrow(&mut self, line: u32) -> PResult<Option<Expr>> {
        // An arrow parameter's type error, told from a parse that only shows this is no arrow.
        const ARROW_TYPE: &str = "\u{1}arrow type: ";
        let saved = self.save();
        let head = (|| -> PResult<Option<(Vec<Param>, Option<Ty>)>> {
            let mut params = Vec::new();
            while !self.at(&Tok::RParen)? {
                let Tok::Ident(name) = self.peek()? else { return Ok(None) };
                if KEYWORDS.contains(&name.as_str()) {
                    return Ok(None);
                }
                self.next()?;
                // `(a: string) => a`: the type's error, not a parenthesis's; `name :` in a
                // parenthesis is nothing but an arrow's (FEEDBACK45.md, Q-519).
                let ty = if self.eat(&Tok::Colon)? {
                    match self.parse_type() {
                        Ok(t) => Some(t),
                        Err(e) if e.msg.starts_with("unknown type") && TYPE_NAMES.contains(&name.as_str()) => {
                            let written = e.msg.split('`').nth(1).unwrap_or("x").to_string();
                            return Err(QuilloError::new(format!("{}`{}: {}` has the name and type swapped: write `{}: {}`", ARROW_TYPE, name, written, written, name), e.line));
                        }
                        Err(e) if e.msg.starts_with("unknown type") => return Err(QuilloError::new(format!("{}{}", ARROW_TYPE, e.msg), e.line)),
                        Err(e) => return Err(e),
                    }
                } else {
                    None
                };
                let default = if self.eat(&Tok::Assign)? { Some(self.parse_expr()?) } else { None };
                params.push(Param { name: name.into(), ty, default });
                if !self.eat(&Tok::Comma)? {
                    break;
                }
            }
            if !self.eat(&Tok::RParen)? {
                return Ok(None);
            }
            let ret = if self.eat(&Tok::Colon)? { Some(self.parse_type()?) } else { None };
            if !self.eat(&Tok::FatArrow)? {
                return Ok(None);
            }
            Ok(Some((params, ret)))
        })();
        match head {
            Ok(Some((params, ret))) => {
                // Where it starts: its `(`, just read (Q-1371; branch feedback86-89).
                self.arrow_at = saved.0.pos.wrapping_sub(1);
                let hidden = self.hides_tables(params.iter().map(|p| &*p.name));
                let body = self.no_bare_arrow_off(|p| p.measured(Self::parse_arrow_body))?;
                self.shows_tables(hidden);
                Ok(Some(arrow(params, ret, body, line, self.file.clone())))
            }
            Err(e) if e.msg.starts_with(TOO_DEEP) => Err(e),
            Err(e) if e.msg.starts_with(ARROW_TYPE) => Err(QuilloError::new(e.msg.trim_start_matches(ARROW_TYPE).to_string(), e.line)),
            _ => {
                self.restore(saved);
                Ok(None)
            }
        }
    }

    /// `=> expr` or `=> { statements }`, also used for match arms and
    /// `fn f() = ...`. Here `{ x }` is a block giving `x`, as in
    /// JavaScript, not the map `{ x: x }`; `{ x, y }` and `{ x: 1 }` are maps.
    fn parse_arrow_body(&mut self) -> PResult<Expr> {
        self.arrow_body_of("fn")
    }

    /// `parse_arrow_body` for the body of `what`, which a `state` in its braces is told against: a
    /// function's, or a `match` arm's, which was told as a function's (FEEDBACK81.md, Q-1271, found
    /// by the coverage tests of feedback72-81; branch feedback72-81).
    fn arrow_body_of(&mut self, what: &'static str) -> PResult<Expr> {
        // An arrow function's, whose operators after its block are noted (`note_after_arrow`;
        // Q-1371; branch feedback86-89).
        let arrow = std::mem::replace(&mut self.arrow_at, NO_ARROW);
        if self.at(&Tok::LBrace)? {
            let s = self.save();
            self.next()?;
            let lone_name = matches!(self.peek()?, Tok::Ident(_)) && {
                self.next()?;
                matches!(self.peek()?, Tok::RBrace)
            };
            self.restore(s);
            if lone_name {
                return self.no_bare_arrow_off(|p| p.parse_block());
            }
        }
        // `() => n += 1`, `() => count = 0`: the assignment is the body, as in `() => { n += 1 }`,
        // and the arrow gives null (FEEDBACK45.md, Q-518; branch feedback40-43).
        let line = self.line()?;
        // A body in braces is a function's, or an arm's, for a `state` in it (Q-1271).
        let mut outer = None;
        if self.at(&Tok::LBrace)? {
            self.block_of = what;
            if arrow != NO_ARROW {
                outer = Some(self.arrow_block.replace((self.depth + 1, arrow, self.lx.braces)));
            }
        }
        let e = self.parse_expr();
        if let Some(o) = outer {
            self.arrow_block = o;
        }
        self.block_of = "";
        let e = e?;
        if matches!(self.peek()?, Tok::Assign | Tok::PlusAssign | Tok::MinusAssign) {
            return Ok(Expr::Block(vec![self.assign_rest(e, line)?]));
        }
        Ok(e)
    }

    fn parse_block(&mut self) -> PResult<Expr> {
        self.expect(&Tok::LBrace, "`{`")?;
        self.parse_block_rest()
    }

    /// The block that is the body of `what` (`if`, `for`, `while`), as `parse_block`, which a
    /// `state` in it is told against (`state_in_block`; FEEDBACK81.md, Q-1271; branch
    /// feedback72-81).
    fn block_for(&mut self, what: &'static str) -> PResult<Expr> {
        self.block_of = what;
        let r = self.parse_block();
        self.block_of = "";
        r
    }

    fn parse_block_rest(&mut self) -> PResult<Expr> {
        let what = std::mem::take(&mut self.block_of);
        let mut stmts: Vec<Stmt> = Vec::new();
        loop {
            self.skip_seps()?;
            if self.eat(&Tok::RBrace)? {
                // A `let` whose tested fields bind one name, used after it (`tested_once`).
                for (i, st) in stmts.iter().enumerate() {
                    if let Stmt::Let(p, _, line) = st {
                        if !tested_twice(p).is_empty() {
                            tested_once(p, &[&Expr::Block(stmts[i + 1..].to_vec())], *line)?;
                        }
                    }
                }
                return Ok(Expr::Block(stmts));
            }
            if self.at(&Tok::Eof)? {
                return self.err_at("unexpected end of input: missing `}`");
            }
            if self.styling.as_ref().is_some_and(|s| s.component) && matches!(self.peek()?, Tok::Ident(w) if w == "state") {
                self.state_in_block(what)?;
            }
            stmts.push(self.parse_stmt()?);
            self.end_stmt()?;
        }
    }

    /// `state extra = "x"` in a block of a component's (an `if`'s, a handler's): a state is
    /// declared at the top of the component's body, where it is found by its name. Read as the
    /// name `state`, the next word was "expected end of statement", with a note that a newer
    /// Quillo might know it (FEEDBACK81.md, Q-1271; branch feedback72-81). `what`: the block's
    /// `if`, `for` or `while`, else none known.
    fn state_in_block(&mut self, what: &str) -> PResult<()> {
        let saved = self.save();
        let line = self.line()?;
        self.next()?;
        let Tok::Ident(name) = self.peek()? else {
            self.restore(saved);
            return Ok(());
        };
        self.next()?;
        if !self.at(&Tok::Assign)? || KEYWORDS.contains(&name.as_str()) {
            self.restore(saved);
            return Ok(());
        }
        self.next()?;
        // A first value of the kind it is set to, for the line to write at the top.
        let first = match self.parse_expr() {
            Ok(Expr::Lit(Lit::Str(_)) | Expr::Template(_)) => "\"\"",
            Ok(Expr::Lit(Lit::Int(_))) => "0",
            Ok(Expr::Lit(Lit::Float(_))) => "0.0",
            Ok(Expr::Lit(Lit::Bool(_))) => "false",
            Ok(Expr::List(_)) => "[]",
            Ok(Expr::Map(_)) => "{}",
            _ => "null",
        };
        self.restore(saved);
        let (inside, there) = match what {
            "if" => ("an `if`", "the `if`"),
            "for" => ("a `for`", "the `for`"),
            "while" => ("a `while`", "the `while`"),
            "fn" => ("a function", "the function"),
            // A `match` arm's block (FEEDBACK81.md, Q-1271, found by the coverage tests of
            // feedback72-81; branch feedback72-81).
            "match" => ("a block", "the `match`"),
            _ => ("a block", "the block"),
        };
        Err(QuilloError::new(
            format!("`state` goes at the top of a component's body, not inside {}: declare `state {} = {}` there and set it in {}", inside, name, first, there),
            line,
        ))
    }

    // ---- expressions ---------------------------------------------------

    pub fn parse_expr(&mut self) -> PResult<Expr> {
        self.nested(Self::parse_ternary)
    }

    fn parse_ternary(&mut self) -> PResult<Expr> {
        let cond = self.parse_coalesce()?;
        // What follows the expression, looked at once: a `?`, or `and` or `or`, or its end.
        //
        // `a and b`, `a or b`: the word left after a whole expression gets its hint wherever the
        // expression is. Only the end of a statement gave it, so inside a call's arguments, a
        // list, a map, brackets, an index, and the condition of an `if`, a `while` or a match
        // arm the message was about the bracket or the `{` that was expected. The two words are
        // reserved and no syntax takes them, so this is never the reading of a correct program
        // (FEEDBACK120.md, Q-1938; branch feedback120).
        let hint = match &self.peek_ref()?.tok {
            Tok::Question => None,
            Tok::Ident(k) => match and_or_hint(k) {
                Some(h) => Some(h),
                None => return Ok(cond),
            },
            _ => return Ok(cond),
        };
        if let Some(h) = hint {
            return self.err_at(h);
        }
        // `cond ? a : b`
        self.next()?;
        let a = self.parse_expr()?;
        // `x ? 1` alone (FEEDBACK45.md, Q-520).
        if !self.at(&Tok::Colon)? {
            return self.err_at("`?` needs `:` and a value for when it does not hold: `x ? 1 : 0`, or `x && 1`");
        }
        self.expect(&Tok::Colon, "`:` in `cond ? a : b`")?;
        let b = self.parse_expr()?;
        Ok(Expr::If(Box::new(cond), Box::new(a), Some(Box::new(b))))
    }

    fn parse_coalesce(&mut self) -> PResult<Expr> {
        let depth = self.depth;
        let mut lhs = self.parse_pipe()?;
        while self.eat(&Tok::QQ)? {
            self.deeper()?;
            let rhs = self.parse_pipe()?;
            lhs = Expr::Coalesce(Box::new(lhs), Box::new(rhs));
        }
        self.depth = depth;
        Ok(lhs)
    }

    fn parse_pipe(&mut self) -> PResult<Expr> {
        let depth = self.depth;
        let mut lhs = self.parse_or()?;
        loop {
            let line = self.line()?;
            if self.at(&Tok::PipeGt)? {
                return self.err_at("the pipe is now a single `|`: `xs | map(f)`");
            }
            if !self.eat(&Tok::Bar)? {
                self.depth = depth;
                return Ok(lhs);
            }
            self.deeper()?;
            let rhs = self.parse_or()?;
            lhs = Expr::Pipe(Box::new(lhs), Box::new(rhs), line);
        }
    }

    fn parse_or(&mut self) -> PResult<Expr> {
        let depth = self.depth;
        let mut lhs = self.parse_and()?;
        loop {
            let line = self.line()?;
            if !self.eat(&Tok::OrOr)? {
                self.depth = depth;
                return Ok(lhs);
            }
            self.deeper()?;
            let rhs = self.parse_and()?;
            lhs = Expr::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs), line);
        }
    }

    fn parse_and(&mut self) -> PResult<Expr> {
        let depth = self.depth;
        let mut lhs = self.parse_cmp()?;
        loop {
            let line = self.line()?;
            if !self.eat(&Tok::AndAnd)? {
                self.depth = depth;
                return Ok(lhs);
            }
            self.deeper()?;
            let rhs = self.parse_cmp()?;
            lhs = Expr::Binary(BinOp::And, Box::new(lhs), Box::new(rhs), line);
        }
    }

    fn parse_cmp(&mut self) -> PResult<Expr> {
        let lhs = self.parse_range()?;
        let line = self.line()?;
        // `view V() = <p>a</p><p>b</p>`: the second element read as `<` (FEEDBACK45.md, Q-521;
        // branch feedback40-43).
        if matches!(lhs, Expr::Html(..)) && matches!(self.peek()?, Tok::Lt) && self.lx.peek_char().map_or(false, |c| c.is_alphabetic()) {
            return self.err_at("two elements side by side: a view gives one, so wrap them in one, like `<div>...</div>`");
        }
        let op = match self.peek()? {
            Tok::EqEq => BinOp::Eq,
            Tok::NotEq => BinOp::Ne,
            Tok::Lt => BinOp::Lt,
            Tok::Le => BinOp::Le,
            Tok::Gt => BinOp::Gt,
            Tok::Ge => BinOp::Ge,
            _ => return Ok(lhs),
        };
        // `}>` or `}>=` (its text beginning with `=`) in a handler's block, read apart (Q-1371).
        if matches!(op, BinOp::Gt | BinOp::Ge) && self.arrow_block.is_some_and(|b| b.0 == self.depth) {
            return self.after_arrow_block(lhs, op, line);
        }
        self.next()?;
        let rhs = self.parse_range()?;
        Ok(Expr::Binary(op, Box::new(lhs), Box::new(rhs), line))
    }

    fn parse_range(&mut self) -> PResult<Expr> {
        let lhs = self.parse_add()?;
        let line = self.line()?;
        if self.eat(&Tok::DotDot)? {
            let rhs = self.parse_add()?;
            return Ok(Expr::Binary(BinOp::Range, Box::new(lhs), Box::new(rhs), line));
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> PResult<Expr> {
        let depth = self.depth;
        let mut lhs = self.parse_mul()?;
        loop {
            let line = self.line()?;
            let op = match self.peek()? {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => {
                    self.depth = depth;
                    return Ok(lhs);
                }
            };
            self.next()?;
            self.deeper()?;
            let rhs = self.parse_mul()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), line);
        }
    }

    fn parse_mul(&mut self) -> PResult<Expr> {
        let depth = self.depth;
        let mut lhs = self.parse_unary()?;
        loop {
            let line = self.line()?;
            let op = match self.peek()? {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Mod,
                _ => {
                    self.depth = depth;
                    return Ok(lhs);
                }
            };
            // `}/>` in a handler's block, read apart (Q-1371).
            if op == BinOp::Div && self.arrow_block.is_some_and(|b| b.0 == self.depth) {
                lhs = self.after_arrow_block(lhs, op, line)?;
                continue;
            }
            self.next()?;
            self.deeper()?;
            if op == BinOp::Mul && self.at(&Tok::Star)? {
                return self.err_at("there is no `**`: `pow(x, 2)`");
            }
            let rhs = self.parse_unary()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), line);
        }
    }

    fn parse_unary(&mut self) -> PResult<Expr> {
        let line = self.line()?;
        if self.eat(&Tok::Minus)? {
            // `-9223372036854775808`, the smallest int, written as Rust, Java and Python take it:
            // its digits alone are past an int (FEEDBACK55.md, Q-795; branch feedback55).
            if self.at(&Tok::Int(i64::MIN))? {
                self.next()?;
                // `-x.f()` is `-(x.f())`, and these digits alone are past an int (found in review).
                if matches!(self.peek()?, Tok::Dot | Tok::LBracket) {
                    return self.err_at("`-9223372036854775808.f()` reads as `-(9223372036854775808.f())`, and 9223372036854775808 alone is past an int: write `(-9223372036854775808).f()`");
                }
                return Ok(Expr::Lit(Lit::Int(i64::MIN)));
            }
            let e = self.nested(Self::parse_unary)?;
            return Ok(Expr::Unary(UnOp::Neg, Box::new(e), line));
        }
        if self.eat(&Tok::Bang)? {
            let e = self.nested(Self::parse_unary)?;
            return Ok(Expr::Unary(UnOp::Not, Box::new(e), line));
        }
        self.parse_postfix()
    }

    /// After `x`, is `? a : b` coming (a ternary), or is `?` the postfix
    /// that returns an error? A ternary needs an expression and then `:`.
    fn ternary_ahead(&mut self) -> PResult<bool> {
        let at = (self.lx.pos, self.no_bare_arrow > 0);
        if let Some(&known) = self.ternaries.get(&at) {
            return Ok(known);
        }
        let saved = self.save();
        let ok = (|| -> PResult<bool> {
            self.expect(&Tok::Question, "`?`")?;
            if !can_start_expr(&self.peek()?) {
                return Ok(false);
            }
            self.parse_expr()?;
            Ok(self.at(&Tok::Colon)?)
        })();
        self.restore(saved);
        let ok = match ok {
            // Too deep either way.
            Err(e) if e.msg.starts_with(TOO_DEEP) => return Err(e),
            // `c ? a and b : 2`: wrong in either reading, and the word's hint says why; taken
            // as no ternary, it was told that `?` needs a `:` (FEEDBACK120.md, Q-1938; branch
            // feedback120).
            Err(e) if e.msg == USE_AND_AND || e.msg == USE_OR_OR => return Err(e),
            r => r.unwrap_or(false),
        };
        self.ternaries.insert(at, ok);
        Ok(ok)
    }

    fn parse_postfix(&mut self) -> PResult<Expr> {
        let depth = self.depth;
        let mut e = self.parse_primary()?;
        loop {
            let line = self.line()?;
            let t = self.peek()?;
            if matches!(t, Tok::LParen | Tok::Dot | Tok::LBracket | Tok::Question) {
                self.deeper()?;
            }
            match t {
                Tok::LParen => {
                    self.next()?;
                    let args = self.no_bare_arrow_off(|p| {
                        let mut args = Vec::new();
                        while !p.at(&Tok::RParen)? {
                            if p.at(&Tok::DotDot)? {
                                return p.err_at("a spread goes in a list or a map, not in a call: pass the list");
                            }
                            args.push(p.parse_expr()?);
                            if !p.eat(&Tok::Comma)? {
                                break;
                            }
                        }
                        if p.at(&Tok::FatArrow)? {
                            return p.err_at("a function's parameters are plain names, not patterns: `(p) => p[0] + p[1]`");
                        }
                        if p.at(&Tok::Colon)? {
                            // With the names written (FEEDBACK45.md, Q-525).
                            let f = match &e { Expr::Ident(n, _) => n.to_string(), _ => "f".to_string() };
                            let arg = match args.last() { Some(Expr::Ident(n, _)) => n.to_string(), _ => "c".to_string() };
                            return p.err_at(format!("there are no named arguments: give the value alone, `{}(...)`, or pass a map with the names, `{}({{ {}: ... }})`", f, f, arg));
                        }
                        let next = p.peek()?.clone();
                        if let Some(h) = habit(&next) {
                            return p.err_at(h);
                        }
                        // `print(typeof x)`: the word before what was found (Q-520).
                        if let (Some(Expr::Ident(w, _)), false) = (args.last(), matches!(next, Tok::RParen)) {
                            if let Some(h) = word_habit(w) {
                                return p.err_at(h);
                            }
                        }
                        p.expect(&Tok::RParen, "`)` after arguments")?;
                        Ok(args)
                    })?;
                    e = if !self.tables.is_empty() && self.styling.as_ref().is_some_and(|s| s.component) {
                        self.table_door(Box::new(e), args, line)?
                    } else {
                        // No table yet: one declared further down is found at the file's end.
                        if let Some(t) = may_be_a_table(&e).filter(|_| self.styling.as_ref().is_some_and(|s| s.component)) {
                            self.note_missed(t);
                        }
                        Expr::Call(Box::new(e), args, line)
                    };
                }
                Tok::Dot => {
                    self.next()?;
                    let t = self.next()?;
                    let name = match t.tok {
                        Tok::Ident(s) => s,
                        Tok::Int(n) => n.to_string(),
                        other => {
                            return Err(QuilloError::new(
                                format!("expected a field name after `.`, found {}", other.describe()),
                                t.line,
                            ))
                        }
                    };
                    e = Expr::Field(Box::new(e), name, line);
                }
                Tok::LBracket => {
                    self.next()?;
                    if self.at(&Tok::Colon)? {
                        return self.err_at("there are no slices with `:`, and no step: `slice(xs, a, b)`, and `filter` over `enumerate` for every second one");
                    }
                    let i = self.no_bare_arrow_off(|p| p.parse_expr())?;
                    if self.at(&Tok::Colon)? {
                        return self.err_at("there are no slices with `:`: `slice(xs, a, b)`");
                    }
                    self.expect(&Tok::RBracket, "`]`")?;
                    e = Expr::Index(Box::new(e), Box::new(i), line);
                }
                Tok::Question => {
                    if self.ternary_ahead()? {
                        self.depth = depth;
                        return Ok(e);
                    }
                    self.next()?;
                    e = Expr::Try(Box::new(e));
                }
                _ => {
                    self.depth = depth;
                    return Ok(e);
                }
            }
        }
    }

    fn parse_primary(&mut self) -> PResult<Expr> {
        let t = self.next()?;
        let line = t.line;
        match t.tok {
            // 2^63 after a `-` that is not its sign, `x - 9223372036854775808` (Q-795).
            Tok::Int(i64::MIN) => Err(QuilloError::new("number `9223372036854775808` is too large: the smallest int is written `-9223372036854775808`", line)),
            Tok::Int(n) => Ok(Expr::Lit(Lit::Int(n))),
            Tok::Float(f) => Ok(Expr::Lit(Lit::Float(f))),
            Tok::Dec(d) => Ok(Expr::Lit(Lit::Dec(d))),
            Tok::Str(parts) => self.template(parts),
            Tok::LParen => {
                if let Some(f) = self.try_arrow(line)? {
                    return Ok(f);
                }
                self.no_bare_arrow_off(|p| {
                    let e = p.parse_expr()?;
                    // `(1, 2)`: a tuple (FEEDBACK108.md, Q-1609; branch feedback107-109).
                    if p.at(&Tok::Comma)? {
                        return p.err_at(NO_TUPLES);
                    }
                    p.expect(&Tok::RParen, "`)`")?;
                    Ok(e)
                })
            }
            Tok::LBracket => self.no_bare_arrow_off(|p| {
                // `[...xs, 3]` is `__concat(xs, [3])`: lists between the spreads.
                let mut parts: Vec<Expr> = Vec::new();
                let mut items = Vec::new();
                while !p.at(&Tok::RBracket)? {
                    if p.eat_spread()? {
                        if !items.is_empty() {
                            parts.push(Expr::List(std::mem::take(&mut items)));
                        }
                        parts.push(p.parse_expr()?);
                    } else {
                        items.push(p.parse_expr()?);
                    }
                    if !p.eat(&Tok::Comma)? {
                        break;
                    }
                }
                p.expect(&Tok::RBracket, "`]` to close the list")?;
                if parts.is_empty() {
                    return Ok(Expr::List(items));
                }
                if !items.is_empty() {
                    parts.push(Expr::List(items));
                }
                Ok(Expr::Call(Box::new(Expr::Ident("__concat".into(), line)), parts, line))
            }),
            Tok::LBrace => self.no_bare_arrow_off(|p| {
                if p.brace_is_map()? {
                    p.parse_map_rest()
                } else {
                    p.parse_block_rest()
                }
            }),
            Tok::Lt => {
                if self.peeked.is_none() && self.lx.peek_char().map_or(false, |c| c.is_alphabetic()) {
                    self.parse_html(line)
                } else if self.peeked.is_none() && self.doctype_len() > 0 {
                    // `<!DOCTYPE html>` before `<html>`, as an HTML file has it: an <html> gets
                    // one by itself, so it is passed over (FEEDBACK36.md, Q-449; branch feedback36-39).
                    for _ in 0..self.doctype_len() {
                        self.lx.bump();
                    }
                    self.lx.skip_all_ws();
                    let html: String = (1..6).map_while(|i| self.lx.peek_char_at(i)).collect();
                    if self.lx.peek_char() != Some('<') || !html.to_ascii_lowercase().starts_with("html") || html.chars().nth(4).is_some_and(|c| c.is_alphanumeric()) {
                        return Err(QuilloError::new("`<!DOCTYPE html>` goes before an <html> element, which gets one by itself", line));
                    }
                    self.lx.bump();
                    self.parse_html(line)
                } else {
                    let fragment = self.peeked.is_none() && self.lx.peek_char() == Some('>');
                    Err(QuilloError::new(if fragment { FRAGMENTS } else { "expected an expression, found `<`" }, line))
                }
            }
            Tok::Ident(k) => match k.as_str() {
                "true" => Ok(Expr::Lit(Lit::Bool(true))),
                "false" => Ok(Expr::Lit(Lit::Bool(false))),
                "null" => Ok(Expr::Lit(Lit::Nil)),
                "nil" => Err(QuilloError::new("use `null` instead of `nil`", line)),
                "not" => Err(QuilloError::new("use `!x` instead of `not x`", line)),
                // A line that begins with the word, as one that begins with `&&` goes on from
                // the line before it: said `unexpected keyword` (FEEDBACK120.md, Q-1938; branch
                // feedback120).
                "and" => Err(QuilloError::new(USE_AND_AND, line)),
                "or" => Err(QuilloError::new(USE_OR_OR, line)),
                "if" => self.parse_if(),
                "match" => self.parse_match(line),
                "for" => self.parse_for(line),
                "while" => self.parse_while(line),
                "fn" => Err(QuilloError::new(
                    "anonymous functions are written `(x) => x * 2` (or `x => x * 2`); `fn` is for named functions",
                    line,
                )),
                // A reply's status may be a reply: it nests, and counts as nesting
                // (FEEDBACK16.md, Q-133; branch feedback20-fixes).
                "reply" => self.nested(|p| p.parse_reply(line)),
                // `?? return null`, `pat => return x`: leaves the function, as
                // the statement does.
                "return" => {
                    let e = if can_start_expr(&self.peek()?) { Some(self.parse_expr()?) } else { None };
                    Ok(Expr::Block(vec![Stmt::Return(e, line)]))
                }
                kw if KEYWORDS.contains(&kw) => Err(QuilloError::new(format!("unexpected keyword `{}`", kw), line)),
                _ if self.peeked.is_none() && self.lx.peek_char() == Some('`') => {
                    // A tagged template: css`...` is css(`...`).
                    let parts = self.lx.lex_template()?;
                    self.lx.last = Some(Tok::RParen);
                    let t = self.template(parts)?;
                    // css`...`'s values are CSS values: `__css_value` escapes what would end one
                    // (FEEDBACK51.md, Q-668; branch feedback51-fixes).
                    let t = match t {
                        Expr::Template(parts) if &*k == "css" => Expr::Template(
                            parts
                                .into_iter()
                                .map(|p| match p {
                                    TPart::Expr(e) => TPart::Expr(Expr::Call(Box::new(Expr::Ident("__css_value".into(), line)), vec![e], line)),
                                    lit => lit,
                                })
                                .collect(),
                        ),
                        other => other,
                    };
                    // A script's own css`...` is text: given to `css` inside a block, which is no
                    // tagged css`...` (`css_tag_arg`), so that its call makes no trusted CSS. Decided
                    // here, where it is written, as the program's helpers a script calls make trusted
                    // CSS as they do outside one (FEEDBACK79.md, Q-1250, found by the coverage tests
                    // of feedback72-81; branch feedback72-81).
                    let t = if &*k == "css" && crate::script::parsing_run() != 0 { Expr::Block(vec![Stmt::Expr(t)]) } else { t };
                    Ok(Expr::Call(Box::new(Expr::Ident(k.clone().into(), line)), vec![t], line))
                }
                _ => {
                    // `x => body`: an arrow function with one parameter.
                    if self.no_bare_arrow == 0 && self.at(&Tok::FatArrow)? {
                        self.next()?;
                        // Its start is not kept (Q-1371; branch feedback86-89).
                        self.arrow_at = ARROW_UNKNOWN;
                        let hidden = self.hides_tables(std::iter::once(&*k));
                        let body = self.measured(Self::parse_arrow_body)?;
                        self.shows_tables(hidden);
                        let params = vec![Param { name: k.clone().into(), ty: None, default: None }];
                        return Ok(arrow(params, None, body, line, self.file.clone()));
                    }
                    Ok(Expr::Ident(k.clone().into(), line))
                }
            },
            other => Err(QuilloError::new(format!("expected an expression, found {}", other.describe()), line)),
        }
    }

    /// After `{` in expression position: a map if it is empty or starts with
    /// The word just before the next token, for what an error can say of it.
    /// How many times `w` is written in the file as a whole word.
    fn word_count(&self, w: &str) -> usize {
        let text = self.lx.text();
        let want: Vec<char> = w.chars().collect();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        (0..text.len().saturating_sub(want.len() - 1))
            .filter(|&i| text[i..i + want.len()] == want[..] && (i == 0 || !word(text[i - 1])) && text.get(i + want.len()).map_or(true, |c| !word(*c)))
            .count()
    }

    fn word_before(&self) -> Option<String> {
        let text = self.lx.text();
        let upto = self.lx.pos.min(text.len());
        let line: Vec<char> = text[..upto].iter().rev().copied().skip_while(|c| !c.is_whitespace()).skip_while(|c| c.is_whitespace()).take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        (!line.is_empty()).then(|| line.into_iter().rev().collect())
    }

    /// `key:`, `key,` or `{ key }`; otherwise a block. A keyword may be a key
    /// (`{ view: "grid" }`), but not a shorthand one.
    fn brace_is_map(&mut self) -> PResult<bool> {
        match self.peek()? {
            Tok::RBrace => Ok(true),
            Tok::DotDot => {
                let s = self.save();
                let r = self.eat_spread()?;
                self.restore(s);
                Ok(r)
            }
            Tok::Ident(k) => {
                let keyword = KEYWORDS.contains(&k.as_str());
                let s = self.save();
                self.next()?;
                let r = match self.peek()? {
                    Tok::Colon => true,
                    Tok::Comma | Tok::RBrace => !keyword,
                    _ => false,
                };
                self.restore(s);
                Ok(r)
            }
            Tok::Str(_) => {
                let s = self.save();
                self.next()?;
                let r = matches!(self.peek()?, Tok::Colon);
                self.restore(s);
                Ok(r)
            }
            _ => Ok(false),
        }
    }

    /// `...` before a value in a list or a map, which spreads it.
    fn eat_spread(&mut self) -> PResult<bool> {
        if !self.at(&Tok::DotDot)? {
            return Ok(false);
        }
        let s = self.save();
        self.next()?;
        if self.eat(&Tok::Dot)? {
            return Ok(true);
        }
        self.restore(s);
        Ok(false)
    }

    fn parse_map_rest(&mut self) -> PResult<Expr> {
        // `{ ...m, name: v }` is `merge(m, { name: v })`: later keys win.
        let mut parts: Vec<Expr> = Vec::new();
        let mut entries = Vec::new();
        let mut first = true;
        loop {
            // One `,` between entries, as a list takes: `{ a: 1,, b: 2 }` is an empty entry
            // (FEEDBACK45.md, Q-529; branch feedback40-43).
            let mut commas = 0;
            while matches!(self.peek()?, Tok::Newline | Tok::Semi | Tok::Comma) {
                if matches!(self.next()?.tok, Tok::Comma) {
                    commas += 1;
                }
            }
            if commas > 1 || (first && commas > 0) {
                return self.err_at("an empty entry in a map: one `,` goes between two entries");
            }
            first = false;
            if self.eat(&Tok::RBrace)? {
                if parts.is_empty() {
                    return Ok(Expr::Map(entries.into()));
                }
                if !entries.is_empty() {
                    parts.push(Expr::Map(entries.into()));
                }
                let line = self.lx.line;
                return Ok(Expr::Call(Box::new(Expr::Ident("__merge".into(), line)), parts, line));
            }
            if self.eat_spread()? {
                if !entries.is_empty() {
                    parts.push(Expr::Map(std::mem::take(&mut entries).into()));
                }
                parts.push(self.parse_expr()?);
                match self.peek()? {
                    Tok::Comma | Tok::Newline | Tok::Semi | Tok::RBrace => {}
                    other => return self.err_at(format!("expected `,` or `}}` in map, found {}", other.describe())),
                }
                continue;
            }
            let t = self.next()?;
            let (key, shorthand_ok) = match t.tok {
                Tok::Ident(s) => (s, true),
                Tok::Str(parts) => match lit_string(parts) {
                    Some(s) => (s, false),
                    None => return Err(QuilloError::new("map keys must be plain strings", t.line)),
                },
                Tok::LBracket => return Err(QuilloError::new("a map's key is a name or text, and for one in a variable use `set(m, k, v)`", t.line)),
                // A number key (FEEDBACK108.md, Q-1616; branch feedback107-109).
                Tok::Int(_) | Tok::Float(_) | Tok::Dec(_) => return Err(QuilloError::new("a map's key is a name or text: `\"3\": 4`", t.line)),
                other => return Err(QuilloError::new(format!("expected a map key, found {}", other.describe()), t.line)),
            };
            if self.eat(&Tok::Colon)? {
                let v = self.parse_expr()?;
                entries.push((key, v));
            } else if shorthand_ok {
                // `j: a` and, on the next line, `and b`: in a map a line ends an entry, so the
                // word read as an entry of its own, a key that takes the variable of its name,
                // and the error was about what came after it. No variable has that name
                // (FEEDBACK120.md, Q-1938; branch feedback120).
                if let Some(h) = and_or_hint(&key) {
                    return Err(QuilloError::new(h, t.line));
                }
                entries.push((key.clone(), Expr::Ident(key.into(), t.line)));
            } else {
                return Err(QuilloError::new(format!("expected `:` after map key \"{}\"", key), t.line));
            }
            match self.peek()? {
                Tok::Comma | Tok::Newline | Tok::Semi | Tok::RBrace => {}
                other => return self.err_at(format!("expected `,` or `}}` in map, found {}", other.describe())),
            }
        }
    }

    fn template(&mut self, parts: Vec<StrPart>) -> PResult<Expr> {
        let mut out = Vec::new();
        for p in parts {
            match p {
                StrPart::Lit(s) => out.push(TPart::Lit(s)),
                StrPart::Expr(src, line, at) => {
                    let mut sub = Parser::with_line(&src, line);
                    // A part on line 1 is no file: a U+FEFF or `#!` at its start is its own text,
                    // not a byte-order mark or a shebang line to take away (`Lexer::new` takes them
                    // only on line 1), so its columns stay the file's (FEEDBACK87.md, Q-1371,
                    // round 11, found in review; branch feedback86-89).
                    if line == 1 && (src.starts_with('\u{FEFF}') || src.starts_with("#!")) {
                        sub.lx = Lexer::new(&src, 0);
                        sub.lx.line = 1;
                    }
                    (sub.depth, sub.deepest) = (self.depth, self.depth);
                    // No fix from inside `${…}`: its parser has the part's text alone, so a fix's
                    // column is the part's, and no whole-file parse judges it (FEEDBACK87.md,
                    // Q-1371, round 8, found in review; branch feedback86-89).
                    sub.trial = true;
                    let e = match sub.parse_expr() {
                        Ok(e) => e,
                        Err(mut e) => {
                            e.fix = None;
                            // A place its message names on the part's first line: its column from
                            // the line's start, which a template around this one moves in turn
                            // (rounds 9 and 10, found in review).
                            e.shift_named(line, col_at(self.lx.text(), at.min(self.lx.text().len())));
                            return Err(e);
                        }
                    };
                    self.deepest = self.deepest.max(sub.deepest);
                    sub.skip_seps()?;
                    if !sub.at(&Tok::Eof)? {
                        return Err(QuilloError::new("unexpected text inside `{…}` in string", line));
                    }
                    out.push(TPart::Expr(e));
                }
            }
        }
        if out.iter().all(|p| matches!(p, TPart::Lit(_))) {
            let s: String = out
                .into_iter()
                .map(|p| match p {
                    TPart::Lit(s) => s,
                    TPart::Expr(_) => unreachable!(),
                })
                .collect();
            Ok(Expr::Lit(Lit::Str(s.into())))
        } else {
            Ok(Expr::Template(out))
        }
    }

    fn parse_if(&mut self) -> PResult<Expr> {
        let cond = self.parse_expr()?;
        if self.at_kw("then")? {
            return self.err_at("`if c then a else b` is now written `c ? a : b`");
        }
        // `if x = 1 {`: an assignment meant as a comparison (FEEDBACK45.md, Q-520).
        if self.at(&Tok::Assign)? {
            return self.err_at("`=` gives a value; to compare, `==`: `if x == 1 { ... }`");
        }
        if !self.at(&Tok::LBrace)? {
            return self.err_at("expected `{` after the `if` condition (or write `cond ? a : b`)");
        }
        let a = self.block_for("if")?;
        let b = if self.eat_kw("else")? {
            if self.eat_kw("if")? {
                Some(Box::new(self.nested(Self::parse_if)?))
            } else {
                Some(Box::new(self.block_for("if")?))
            }
        } else {
            None
        };
        Ok(Expr::If(Box::new(cond), Box::new(a), b))
    }

    fn parse_match(&mut self, line: u32) -> PResult<Expr> {
        let subj = self.parse_expr()?;
        self.expect(&Tok::LBrace, "`{` after the match subject")?;
        let mut arms = Vec::new();
        loop {
            self.skip_list_seps()?;
            if self.eat(&Tok::RBrace)? {
                break;
            }
            let arm_line = self.line()?;
            let pat = self.parse_pattern()?;
            let guard = if self.eat_kw("if")? {
                self.no_bare_arrow += 1;
                let g = self.parse_expr();
                self.no_bare_arrow -= 1;
                Some(g?)
            } else {
                None
            };
            // `1: "a"`, `1 -> "a"`, `case 1 =>`, `n where n > 0 =>`: other languages' arms
            // (FEEDBACK45.md, Q-520; branch feedback40-43).
            match self.peek()? {
                Tok::Colon | Tok::Arrow => return self.err_at("a `match` arm is a pattern, `=>` and its value: `1 => \"one\"`"),
                Tok::Ident(w) if w == "where" || w == "when" => return self.err_at("a guard is written with `if`: `n if n > 0 => ...`"),
                // `1 or 2 =>`: the pattern's own word for it is `|`, where an expression's is
                // `||` (FEEDBACK120.md, Q-1938; branch feedback120).
                Tok::Ident(w) if w == "or" => return self.err_at("a pattern's alternatives are joined by `|`: `1 | 2 => ...`"),
                _ => {}
            }
            if let (Pattern::Bind(w), Tok::Int(_) | Tok::Str(_) | Tok::Ident(_)) = (&pat, self.peek()?.clone()) {
                if &**w == "case" {
                    return self.err_at("there is no `case`: a `match` arm is `1 => \"one\"`");
                }
            }
            self.expect(&Tok::FatArrow, "`=>` after the match pattern")?;
            let body = self.arrow_body_of("match")?;
            tested_once(&pat, &[&body].into_iter().chain(guard.iter()).collect::<Vec<_>>(), arm_line)?;
            arms.push(Arm { pat, guard, body, line: arm_line });
        }
        Ok(Expr::Match(Box::new(subj), arms, line))
    }

    fn parse_while(&mut self, line: u32) -> PResult<Expr> {
        self.no_bare_arrow += 1;
        let cond = self.parse_expr();
        self.no_bare_arrow -= 1;
        let cond = cond?;
        if !self.at(&Tok::LBrace)? {
            return self.err_at("expected `{` after the `while` condition");
        }
        let body = self.block_for("while")?;
        Ok(Expr::While(Box::new(cond), Box::new(body), line))
    }

    /// What `let` and `for` bind: a pattern, in which a bare name binds
    /// that name, even one that names a type (`let num = 5`), as a
    /// parameter does; `match` tests types.
    fn parse_binding(&mut self) -> PResult<Pattern> {
        let line = self.line()?;
        let word = match self.peek()? {
            Tok::Ident(k) => Some(k.clone()),
            _ => None,
        };
        // `let fn = 1` (`fn` is a type's name too), `let true = 1`: a keyword, as `let if`
        // is, not a name nor a pattern that fails as the program runs (FEEDBACK45.md, Q-516,
        // Q-526; branch feedback40-43).
        if let Some(k) = word.filter(|k| matches!(k.as_str(), "fn" | "true" | "false" | "null")) {
            return Err(QuilloError::new(format!("`{}` is a keyword, so it cannot be a name here: pick another name", k), line));
        }
        Ok(match self.parse_pattern()? {
            Pattern::Type(n) if TYPE_NAMES.contains(&n.as_str()) => Pattern::Bind(n.into()),
            p => p,
        })
    }

    /// React's `function Card({ title, body })`: a view's props are its parameters, each by name
    /// (FEEDBACK48.md, Q-577; branch main).
    /// The parameters before the pattern are kept in what to write, and those after it; a `{`
    /// with no names and no `}` on its line is the `(`'s left open, said so (FEEDBACK108.md,
    /// Q-1614; branch feedback107-109).
    fn destructured_params<T>(&mut self, name: &str, before: &[Param]) -> PResult<T> {
        let brace = self.line()?;
        let at = self.peeked_end.saturating_sub(1);
        let pattern = self.parse_binding();
        let found = match &pattern {
            Ok(Pattern::Record(fs)) => fs.iter().filter_map(|f| f.path.first().cloned()).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        if found.is_empty() && pattern.is_err() {
            let text = self.lx.text();
            let rest = text.get(at + 1..).unwrap_or_default().iter().take_while(|c| **c != '\n');
            if !rest.clone().any(|c| *c == '}') {
                if let Some(&(_, line, _)) = self.lx.stack.iter().rev().find(|s| text.get(s.2) == Some(&'(') && s.2 < at) {
                    let on = if line == brace { String::new() } else { format!(" on line {}", brace) };
                    return Err(QuilloError::new(format!("the `(` of `{}` on line {} is never closed: add `)` before `{{`{}", name, line, on), line));
                }
            }
        }
        let mut names: Vec<String> = before.iter().map(|p| p.name.to_string()).collect();
        names.extend(found.iter().cloned());
        if pattern.is_ok() {
            while self.eat(&Tok::Comma)? {
                match self.peek()? {
                    Tok::Ident(n) if !KEYWORDS.contains(&n.as_str()) => {
                        names.push(n);
                        self.next()?;
                        if self.eat(&Tok::Colon)? {
                            self.parse_type()?;
                        }
                    }
                    _ => break,
                }
            }
        }
        let names = if found.is_empty() { names.into_iter().chain(["title".to_string(), "body".to_string()]).collect::<Vec<_>>().join(", ") } else { names.join(", ") };
        if name.starts_with(|c: char| c.is_uppercase()) {
            self.err_at(format!("a view's parameters are its props, each by name: write `view {}({})`, without the braces", name, names))
        } else {
            self.err_at(format!("a parameter is a name, not a `{{ ... }}` pattern: write `{}({})`, or take the map and read its fields", name, names))
        }
    }

    fn parse_for(&mut self, line: u32) -> PResult<Expr> {
        // JavaScript's `(x, i)`, for the index (FEEDBACK48.md, Q-574; branch main).
        if self.at(&Tok::LParen)? {
            // C's and JavaScript's `for (let i = 0; i < 3; i += 1)`: a `let`, `var` or `;` in the
            // parentheses (FEEDBACK108.md, Q-1615; branch feedback107-109).
            let inside: String = self.rest_of_line_from(self.peeked_end);
            let first = inside.split(|c: char| !(c.is_alphanumeric() || c == '_')).find(|w| !w.is_empty()).unwrap_or("");
            if matches!(first, "let" | "var" | "const") || inside.split(')').next().is_some_and(|i| i.contains(';')) {
                return self.err_at("there is no `for (...; ...; ...)`: `for i in range(0, 3) { ... }`");
            }
            return self.err_at("`for (x, i)`: a pattern takes no parentheses; for each item with its index, write `for [i, x] in enumerate(xs)`");
        }
        let pat = self.parse_binding()?;
        if !self.eat_kw("in")? {
            // `for x of xs`, JavaScript's; `for i = 0; ...`, C's without parentheses (FEEDBACK108.md,
            // Q-1615; branch feedback107-109).
            if self.at_kw("of")? {
                return self.err_at("expected `in` after the `for` pattern, found `of`: `for x in xs`");
            }
            if self.at(&Tok::Assign)? {
                return self.err_at("there is no `for (...; ...; ...)`: `for i in range(0, 3) { ... }`");
            }
            return self.err_at("expected `in` after the `for` pattern");
        }
        self.no_bare_arrow += 1;
        let iter = self.parse_expr();
        self.no_bare_arrow -= 1;
        let iter = iter?;
        let mut hidden = usize::MAX;
        if !self.tables.is_empty() {
            let mut names = Vec::new();
            crate::check::pattern_names(&pat, &mut names);
            hidden = self.hides_tables(names.iter().map(String::as_str));
        }
        let body = if self.eat(&Tok::FatArrow)? {
            // A body in braces ends at its `}`, as without the arrow, so
            // what follows applies to the list: `for x in xs => { ... } |
            // flatten()` flattens the list, not each round's block
            // (FEEDBACK14.md, Q-095; branch feedback14-fixes).
            if self.at(&Tok::LBrace)? {
                self.parse_primary()?
            } else {
                self.parse_expr()?
            }
        } else if self.at(&Tok::LBrace)? {
            self.block_for("for")?
        } else {
            if matches!(self.peek()?, Tok::Ident(k) if k == "if") {
                return self.err_at("a `for` takes no `if`: `filter` the list first, or put the `if` in its body");
            }
            return self.err_at("expected `=>` or `{` after the `for` list");
        };
        self.shows_tables(hidden);
        tested_once(&pat, &[&body], line)?;
        Ok(Expr::For(pat, Box::new(iter), Box::new(body), line))
    }

    fn parse_reply(&mut self, line: u32) -> PResult<Expr> {
        let status = self.parse_postfix()?;
        let body = if can_start_expr(&self.peek()?) { Some(Box::new(self.parse_expr()?)) } else { None };
        Ok(Expr::Reply(Box::new(status), body, line))
    }

    // ---- patterns ------------------------------------------------------

    pub fn parse_pattern(&mut self) -> PResult<Pattern> {
        let line = self.line()?;
        let p = self.parse_inner_pattern()?;
        bound_once(&p, line)?;
        Ok(p)
    }

    /// A pattern inside another, whose names are looked at with the whole one's; or braces that
    /// may be one, looked at once they are (`bound_once`).
    fn parse_inner_pattern(&mut self) -> PResult<Pattern> {
        self.nested(Self::parse_pattern_alts)
    }

    fn parse_pattern_alts(&mut self) -> PResult<Pattern> {
        let mut alts = vec![self.parse_pattern_atom()?];
        while self.eat(&Tok::Bar)? {
            alts.push(self.parse_pattern_atom()?);
        }
        let mut p = if alts.len() == 1 { alts.pop().unwrap() } else { Pattern::Alt(alts) };
        while self.eat_kw("as")? {
            self.deeper()?;
            let n = self.expect_ident("a name after `as`")?;
            p = Pattern::As(Box::new(p), n);
        }
        Ok(p)
    }

    fn pattern_key(&mut self) -> PResult<String> {
        let t = self.next()?;
        match t.tok {
            Tok::Ident(s) => Ok(s),
            Tok::Str(parts) => {
                lit_string(parts).ok_or_else(|| QuilloError::new("pattern keys must be plain strings", t.line))
            }
            other => Err(QuilloError::new(format!("expected a field name, found {}", other.describe()), t.line)),
        }
    }

    fn parse_pattern_atom(&mut self) -> PResult<Pattern> {
        let t = self.next()?;
        let line = t.line;
        match t.tok {
            Tok::Int(n) => Ok(Pattern::Lit(Lit::Int(n))),
            Tok::Float(f) => Ok(Pattern::Lit(Lit::Float(f))),
            Tok::Dec(d) => Ok(Pattern::Lit(Lit::Dec(d))),
            Tok::Minus => {
                let t = self.next()?;
                match t.tok {
                    // The smallest int (Q-795).
                    Tok::Int(i64::MIN) => Ok(Pattern::Lit(Lit::Int(i64::MIN))),
                    Tok::Int(n) => Ok(Pattern::Lit(Lit::Int(-n))),
                    Tok::Float(f) => Ok(Pattern::Lit(Lit::Float(-f))),
                    Tok::Dec(d) => Ok(Pattern::Lit(Lit::Dec(d.neg()))),
                    other => Err(QuilloError::new(format!("expected a number after `-`, found {}", other.describe()), line)),
                }
            }
            Tok::Str(parts) => match lit_string(parts) {
                Some(s) => Ok(Pattern::Lit(Lit::Str(s.into()))),
                None => Err(QuilloError::new("string patterns cannot contain `{…}`", line)),
            },
            Tok::Ident(k) => Ok(match k.as_str() {
                "_" => Pattern::Wild,
                "true" => Pattern::Lit(Lit::Bool(true)),
                "false" => Pattern::Lit(Lit::Bool(false)),
                "null" => Pattern::Lit(Lit::Nil),
                "nil" => return Err(QuilloError::new("use `null` instead of `nil`", line)),
                t if TYPE_NAMES.contains(&t) => Pattern::Type(k.clone()),
                // A record, or another type of the program's own.
                t if crate::ast::is_type_name(t) => Pattern::Type(k.clone()),
                t if KEYWORDS.contains(&t) => {
                    return Err(QuilloError::new(format!("`{}` is a keyword, so it cannot be a name here: pick another name", t), line))
                }
                _ => Pattern::Bind(k.clone().into()),
            }),
            Tok::LBracket => {
                let mut items = Vec::new();
                let mut rest = None;
                while !self.at(&Tok::RBracket)? {
                    if self.eat(&Tok::DotDot)? {
                        let name =
                            if let Tok::Ident(_) = self.peek()? { Some(self.expect_ident("a name")?) } else { None };
                        rest = Some(name);
                        break;
                    }
                    items.push(self.parse_inner_pattern()?);
                    if !self.eat(&Tok::Comma)? {
                        break;
                    }
                }
                self.expect(&Tok::RBracket, "`]` to close the list pattern")?;
                Ok(Pattern::List(items, rest))
            }
            Tok::LBrace => {
                let mut fields = Vec::new();
                loop {
                    self.skip_list_seps()?;
                    if self.eat(&Tok::RBrace)? {
                        break;
                    }
                    let mut path = vec![self.pattern_key()?];
                    while self.eat(&Tok::Dot)? {
                        path.push(self.pattern_key()?);
                    }
                    let pat = if self.eat(&Tok::Colon)? {
                        self.parse_inner_pattern()?
                    } else {
                        Pattern::Bind(path.last().unwrap().clone().into())
                    };
                    let default = if self.eat(&Tok::Assign)? { Some(self.parse_expr()?) } else { None };
                    fields.push(RecField { path, pat, default });
                    match self.peek()? {
                        Tok::Comma | Tok::Newline | Tok::Semi | Tok::RBrace => {}
                        // `q: list<str>`, `p: map<str, int>` and `n: int?`, as a type writes them
                        // (FEEDBACK108.md, Q-1609 and Q-1610; branch feedback107-109).
                        Tok::Lt if matches!(&fields.last(), Some(RecField { pat: Pattern::Type(t), .. }) if t == "list") => {
                            let key = fields.last().map_or(String::new(), |f: &RecField| f.path.join("."));
                            self.next()?;
                            let item = self.parse_type().map_or_else(|_| "str".to_string(), |t| t.text());
                            return self.err_at(format!("a list in a pattern is `[{1}]`: `? {{ {0}: [{1}] }}`", key, item));
                        }
                        Tok::Lt if matches!(&fields.last(), Some(RecField { pat: Pattern::Type(_), .. })) => {
                            let t = match &fields.last() {
                                Some(RecField { pat: Pattern::Type(t), .. }) => t.clone(),
                                _ => String::new(),
                            };
                            let msg = self.angled(&t);
                            return self.err_at(msg);
                        }
                        Tok::Question if matches!(&fields.last(), Some(RecField { pat: Pattern::Type(_), default: None, .. })) => {
                            let (key, t) = match &fields.last() {
                                Some(RecField { path, pat: Pattern::Type(t), .. }) => (path.join("."), t.clone()),
                                _ => (String::new(), String::new()),
                            };
                            // A builtin's empty value; for any other type, none made up (found in
                            // review).
                            let zero = match t.as_str() {
                                "int" | "num" => "0",
                                "float" => "0.0",
                                "dec" => "0m",
                                "bool" => "false",
                                "list" => "[]",
                                "map" => "{}",
                                "str" => "\"\"",
                                _ => "...",
                            };
                            return self.err_at(format!("a field that may be left out takes a default in a pattern: `{}: {} = {}`", key, t, zero));
                        }
                        other => {
                            return self.err_at(format!("expected `,` or `}}` in record pattern, found {}", other.describe()))
                        }
                    }
                }
                Ok(Pattern::Record(fields))
            }
            other => Err(QuilloError::new(format!("expected a pattern, found {}", other.describe()), line)),
        }
    }

    // ---- HTML literals -------------------------------------------------
    //
    // <tag.class#id-{expr} attr="text {x}" flag other={expr}>
    //     "text" {expr} <child/>
    // </tag>

    fn parse_html(&mut self, line: u32) -> PResult<Expr> {
        let el = self.parse_html_el(line)?;
        self.lx.last = Some(Tok::RParen);
        Ok(Expr::Html(Box::new(el), line))
    }

    /// Whether what follows a start tag just read is text up to `</tag>` (any case), with nothing
    /// that starts another tag between (FEEDBACK79.md, Q-1259, found in review).
    fn holds_up_to_end(&self, tag: &str) -> bool {
        // What is in braces is code, whose `<` starts no tag (`{1 < 2 ? "a" : "b"}`), and its
        // strings, whose braces count for nothing (found in review).
        let (mut i, mut depth, mut quote) = (0, 0u32, None);
        while let Some(c) = self.lx.peek_char_at(i) {
            if depth > 0 {
                match (quote, c) {
                    (Some(_), '\\') => i += 1,
                    (Some(q), c) if c == q => quote = None,
                    (Some(_), _) => {}
                    (None, '"' | '`') => quote = Some(c),
                    (None, '{') => depth += 1,
                    (None, '}') => depth -= 1,
                    _ => {}
                }
                i += 1;
                continue;
            }
            if c == '{' {
                depth = 1;
                i += 1;
                continue;
            }
            if c == '<' {
                let end: Vec<char> = format!("</{}", tag).chars().collect();
                if !end.iter().enumerate().all(|(k, c)| self.lx.peek_char_at(i + k).is_some_and(|d| d.eq_ignore_ascii_case(c))) {
                    return false;
                }
                let mut j = i + end.len();
                while self.lx.peek_char_at(j).is_some_and(|c| c == ' ' || c == '\t') {
                    j += 1;
                }
                return self.lx.peek_char_at(j) == Some('>');
            }
            i += 1;
        }
        false
    }

    /// A `>`, `>=` or `/` (operator `op`, at `line`, about to be read after `lhs`) at the top of an
    /// arrow function's body in braces: the operator and its right side, with the
    /// operator noted while that side is read when `lhs` is that block, the body's first operand,
    /// and it is a `>`, `>=` or the `/` of `/>` (`() => { n += 1 }>`), the tag's end read as code
    /// (FEEDBACK87.md, Q-1371, the coordinator's decision of round 3; branch feedback86-89). The
    /// note goes once that side is read: a block compared or divided, `(v) => { v * 2 } > 5`, is a
    /// program's own (round 4, found in review), and an error past that side's first token is no
    /// tag's end (`attr_left_open`). Read apart so that the operators of any other code are read as
    /// they were, a comparison or a division paying one test of the depth (round 5, found in
    /// review: `*` and `%` never come here).
    #[cold]
    #[inline(never)]
    fn after_arrow_block(&mut self, lhs: Expr, op: BinOp, line: u32) -> PResult<Expr> {
        self.next()?;
        let noted = matches!(lhs, Expr::Block(_)) && self.note_after_arrow(&lhs, op, line);
        // As `parse_mul` reads a `/` and `parse_cmp` a comparison.
        let r = if op == BinOp::Div {
            self.deeper()?;
            self.parse_unary()?
        } else {
            self.parse_range()?
        };
        if noted {
            self.after_arrow = None;
        }
        Ok(Expr::Binary(op, Box::new(lhs), Box::new(r), line))
    }

    fn note_after_arrow(&mut self, lhs: &Expr, op: BinOp, line: u32) -> bool {
        let len = match op {
            BinOp::Gt => 1,
            BinOp::Ge => 2,
            BinOp::Div if self.lx.peek_char() == Some('>') => 1,
            _ => return false,
        };
        match (lhs, self.arrow_block) {
            // A block whose value is the point, `{ v * 2 }` or `{ p.n }`, is compared by a program
            // as written (`keep={(p) => { p.n } > $5}`, its right side broken while it is typed):
            // not noted (round 5, found in review).
            (Expr::Block(stmts), _) if ends_in_value(stmts) => false,
            // Its block holds one of its own when the lexer has read a `{` since the block's; and
            // one ending in an operation, `{ x * 2 > 5 }`, may be `{ x * 2 } > 5` with its own `}`
            // left out (round 4, found in review).
            (Expr::Block(stmts), Some((_, at, braces))) => {
                let held = self.lx.braces != braces || ends_in_operation(stmts);
                self.after_arrow = Some(Box::new((self.lx.pos - len, line, at, held, self.lx.pos)));
                self.notes = self.notes.wrapping_add(1);
                true
            }
            _ => false,
        }
    }

    /// `e`, the error of attribute `name`'s `{ ... }` value, whose `{` is at `open` on line `line`,
    /// or what it is when that `{` was left open, by what the parser read (FEEDBACK87.md, Q-1371,
    /// the coordinator's decision of round 3; branch feedback86-89; reading the text after the
    /// error kept finding forms it took wrongly, in review):
    /// - a handler's block, then a `>` or `/` read as an operator (`note_after_arrow`): the `}`
    ///   goes before that `>` or `/>`, and the fix puts it there when the arrow is the whole value;
    /// - the parser wanting this value's `}` where the value ended: said of this `{`, with no fix;
    /// - anything else, and an error at the end of the input (the REPL reads on after one), as it
    ///   was. The error keeps its line, from which the errors after it are looked for.
    #[cold]
    fn attr_left_open(&mut self, name: &str, open: usize, line: u32, tag: &str, mut e: QuilloError) -> QuilloError {
        let wanted = self.brace_wanted.take() == Some(open);
        let after = self.after_arrow.take().map(|n| *n);
        if e.msg.contains("end of input") && !wanted {
            return e;
        }
        let text = self.lx.text();
        let col = col_at(text, open) + 1;
        // The handler is the whole value: nothing but spaces between the `{` and its arrow; one
        // in a call or a list is as it was (round 5).
        let whole = |start: usize| start < ARROW_UNKNOWN && text.get(open + 1..start).is_some_and(|t| t.iter().all(|c| c.is_whitespace()));
        // The parser stopped at the operator's right side's first token (`}>♥`): one that reads
        // as code there (`}> 5/>`, a block compared then divided) is the value's own (round 4,
        // found in review); and that token is no `}`, `)` or `]` and not the end, which no text
        // of an element starts with, as `keep={(p) => { p.n } > }` has while it is typed (round 5).
        let at_first = |end: usize| {
            let mut lx = self.lx.clone();
            lx.pos = end;
            let first = lx.next_token();
            lx.pos == self.lx.pos && !matches!(first.map(|t| t.tok), Ok(Tok::RBrace | Tok::RParen | Tok::RBracket | Tok::Eof))
        };
        if let Some((at, at_line, _, held, _)) = after.filter(|a| a.0 > open && !e.msg.contains("end of input") && whole(a.2) && at_first(a.4)) {
            // Its line, unless both the `{` and the error are on it (found in review).
            let on = if at_line != line || at_line != e.line { format!(" on line {}", at_line) } else { String::new() };
            // Its place on the error, which a template's part around it moves (round 10).
            let after = if text[at] == '/' {
                format!(" is never closed: add `}}` before the tag's `/>`{}; without it, that `/` is read as division and the `>` as greater than", on)
            } else {
                format!(" is never closed: add `}}` before the tag's `>`{}; without it, that `>` is read as greater than and the text of <{}> as code", on, tag)
            };
            e = e.with_named(Place { line, col, before: format!("`{}={{` on line {}, column ", name, line), after });
            e.fix = None;
            // No fix is held for its block (`Note`): with no block or map of its own and no
            // operation at its end, its `}` and this `{`'s go at the same place, where one left out
            // of an `if` in it, `{ if n > 0 { n -= 1 n += 2 }>`, would be fixed into another program
            // (round 4, found in review). A template's `${` is no block: one left open there is the
            // lexer's error, before any `>` (round 4). And the parser takes the file with the `}`
            // put there, from the tag's line on (round 5: the parser is the judge of the fix).
            if !held {
                // Judged once the error leaves `parse_program` (`judge_fix`; round 7).
                if !self.trial {
                    *self.pending.borrow_mut() = Some(Box::new(Pending { line: at_line, col: col_at(text, at), at, len: 0, put: "}".into(), text_from: at, text_to: at, tag: String::new(), doubled: false }));
                }
                return e.with_fix(Fix { title: "Add }".into(), line: at_line, col: col_at(text, at), len: 0, text: "}".into() });
            }
            return e;
        }
        // A value that is no handler's block, `value={x>`: its `}` left out before the tag's `>` on
        // the `{`'s line, which was read as greater than. Said where the parser takes the file with
        // the `}` put there (FEEDBACK108.md, Q-1617; branch feedback107-109).
        // Only where the error went past the `{`'s line, naming no attribute, and the value holds no
        // arrow: what Q-1371 says of a handler, and of an error on the tag's own line, stays.
        let arrow = text.get(open..).unwrap_or_default().iter().take_while(|c| **c != '\n').collect::<String>().contains("=>");
        // On the `{`'s own line, only before a `/>` (`<img src={x/>`), which no value ends in.
        if !wanted && after.is_none() && !self.trial && e.line >= line && !arrow {
            let ended = e.msg.contains("end of input");
            let past = e.line > line;
            // The last place the parser takes, of the last few (`<p title={x>hi</p>`: not before
            // the end tag's `>`).
            if let Some(at) = tag_ends_on_line(text, open).into_iter().filter(|&at| past || text[at] == '/').rev().take(4).find(|&at| self.takes_edit(at, 0, "}", ended)) {
                {
                    let on = if e.line != line { format!(" on line {}", line) } else { String::new() };
                    let after = if text[at] == '/' {
                        format!(" is never closed: add `}}` before the tag's `/>`{}; without it, that `/` is read as division and the `>` as greater than", on)
                    } else if VOID_TAGS.contains(&tag) {
                        format!(" is never closed: add `}}` before the tag's `>`{}; without it, that `>` is read as greater than", on)
                    } else {
                        format!(" is never closed: add `}}` before the tag's `>`{}; without it, that `>` is read as greater than and the text of <{}> as code", on, tag)
                    };
                    let fix = Fix { title: "Add }".into(), line, col: col_at(text, at), len: 0, text: "}".into() };
                    // Said where the `{` opened, as its words say (found in review).
                    let mut e = e.with_named(Place { line, col, before: format!("`{}={{` on line {}, column ", name, line), after }).with_fix(fix);
                    e.line = line;
                    return e;
                }
            }
        }
        // Said of this `{`, and of what the parser wanted for it, which is no word on whether a
        // `}` comes later (`title={a b}`).
        if let Some(found) = e.msg.strip_prefix("expected `}`, ").filter(|_| wanted) {
            let after = format!(": expected `}}` to close it, {}", found);
            e = e.with_named(Place { line, col, before: format!("`{}={{` on line {}, column ", name, line), after });
            e.fix = None;
        }
        e
    }

    /// The fix of `e`, the error leaving `parse_program`, kept only where the parser takes the file
    /// with it (`takes_edit`), and an end tag's where its element's text does not hold its own end
    /// tag or `/>` with the `<` left out (`end_in_text`) and it is no `<b>hi<b>`. Judged here, once,
    /// and not where the error was made, as a look ahead throws errors away: judging each made a
    /// valid file's parse quadratic (FEEDBACK87.md, Q-1371, rounds 5 and 7, found in review; branch
    /// feedback86-89).
    #[cold]
    fn judge_fix(&mut self, e: &mut QuilloError) {
        let Some(p) = self.pending.borrow_mut().take() else { return };
        // The error's own fix, which its words may have had more said after (`judge_fix` tells it
        // by the fix, not the words).
        if e.fix.as_ref().map_or(true, |f| (f.line, f.col, f.text.as_str()) != (p.line, p.col, p.put.as_str())) {
            return;
        }
        let chars = self.lx.text();
        let region = &chars[p.text_from.min(p.text_to).min(chars.len())..p.text_to.min(chars.len())];
        let held = !p.tag.is_empty() && (end_in_text(region, &p.tag) || (p.doubled && region.iter().all(|c| c.is_whitespace())));
        // The input ending is no word against it only where it ended in the file as written too (a
        // view's own `}` still to come).
        let ended = e.msg.contains("end of input") || e.msg.contains("end of the file");
        if held || !self.takes_edit(p.at, p.len, &p.put, ended) {
            e.fix = None;
        }
    }

    /// Whether this parser's text, with the `len` characters at `at` replaced by `put`, parses with
    /// no error, or, where `ended`, none but its input ending: the parser's word on a fix, asked
    /// only once a parse has failed (FEEDBACK87.md, Q-1371, rounds 5 and 7; branch feedback86-89).
    #[cold]
    fn takes_edit(&self, at: usize, len: usize, put: &str, ended: bool) -> bool {
        TRIALS.with(|t| t.set(t.get() + 1));
        let text = self.lx.text();
        let first = self.lx.line - text[..self.lx.pos.min(text.len())].iter().filter(|c| **c == '\n').count() as u32;
        let (at, end) = (at.min(text.len()), (at + len).min(text.len()));
        let mut fixed: String = text[..at].iter().collect();
        fixed.push_str(put);
        fixed.extend(&text[end..]);
        let mut p = Parser::with_line(&fixed, first);
        p.trial = true;
        match p.parse_program() {
            Ok(_) => true,
            Err(e) => ended && e.msg.contains("end of input"),
        }
    }

    /// How many characters `!DOCTYPE html>` takes after a `<` just read (any case), or 0.
    fn doctype_len(&self) -> usize {
        let ahead: String = (0..15).map_while(|i| self.lx.peek_char_at(i)).collect();
        let lower = ahead.to_ascii_lowercase();
        if lower.starts_with("!doctype html>") {
            "!doctype html>".len()
        } else {
            0
        }
    }

    /// How many characters `<!-- ... -->` takes from its `<`, or `None` when it is not closed.
    fn html_comment_len(&self) -> Option<usize> {
        let mut i = 4;
        loop {
            match (self.lx.peek_char_at(i)?, self.lx.peek_char_at(i + 1), self.lx.peek_char_at(i + 2)) {
                ('-', Some('-'), Some('>')) => return Some(i + 3),
                _ => i += 1,
            }
        }
    }

    fn html_err<T>(&self, msg: impl Into<String>) -> PResult<T> {
        Err(QuilloError::new(msg, self.lx.line))
    }

    fn read_html_name(&mut self) -> String {
        let mut s = String::new();
        while let Some(c) = self.lx.peek_char() {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                s.push(c);
                self.lx.bump();
            } else {
                break;
            }
        }
        s
    }

    fn parse_html_el(&mut self, line: u32) -> PResult<HtmlEl> {
        // Where its `<` is (just read).
        let start = self.lx.pos.saturating_sub(1);
        let tag = self.read_html_name();
        // `<sCript>` and `<sTyle>` are a script and a style sheet to the browser, which takes a
        // tag in any case, while the renderer, the browser's compile and `quillo check` know them
        // by `script` and `style`: `<sCript>{raw(x)}</sCript>` wrote a visitor's `</script><img>`
        // as it was. Refused, as one way to write them is all a program needs (FEEDBACK71.md,
        // Q-990; branch security). (`<Script>` is a view's name.)
        if tag.starts_with(|c: char| c.is_ascii_lowercase()) && tag != "script" && tag != "style" && (tag.eq_ignore_ascii_case("script") || tag.eq_ignore_ascii_case("style")) {
            return self.html_err(format!(
                "write <{}> in lower case, <{}>: the browser takes it in any case, and Quillo writes what is in a script or a style sheet as such only for <script> and <style>",
                tag,
                tag.to_ascii_lowercase()
            ));
        }
        // Inside an XML answer's root, HTML's void names are XML's elements: `<link href="..."/>`
        // written so, and `<link>text</link>` an element with text (FEEDBACK79.md, Q-1259; branch
        // feedback72-81).
        let in_xml = self.open.last().is_some_and(|o| o.xml);
        let mut id = None;
        let mut classes = Vec::new();
        loop {
            match self.lx.peek_char() {
                Some('.') => {
                    self.lx.bump();
                    classes.push(self.read_interp_name()?);
                }
                Some('#') => {
                    self.lx.bump();
                    id = Some(self.read_interp_name()?);
                }
                _ => break,
            }
        }
        let mut attrs = Vec::new();
        let self_closing = loop {
            self.lx.skip_all_ws();
            match self.lx.peek_char() {
                Some('/') => {
                    self.lx.bump();
                    if self.lx.peek_char() != Some('>') {
                        return self.html_err(format!("expected `>` after `/` in <{}>", tag));
                    }
                    self.lx.bump();
                    break true;
                }
                Some('>') => {
                    self.lx.bump();
                    // In an XML answer, one that holds text up to its end tag (`<link>url</link>`);
                    // else empty, as 0.8.9 had `<link href="x">` there (found in review).
                    let void = VOID_TAGS.contains(&tag.as_str()) && !(in_xml && self.holds_up_to_end(&tag));
                    // `<img></img>`, `<br></br>`, as JSX and XHTML write them: the end tag right
                    // after is passed over, where it was taken for the end of the element around
                    // it (FEEDBACK48.md, Q-576; branch main).
                    if void {
                        let end: Vec<char> = format!("</{}>", tag).chars().collect();
                        if end.iter().enumerate().all(|(i, c)| self.lx.peek_char_at(i).is_some_and(|d| d.eq_ignore_ascii_case(c))) {
                            for _ in 0..end.len() {
                                self.lx.bump();
                            }
                        }
                    }
                    break void;
                }
                Some('.') => {
                    self.lx.bump();
                    classes.push(self.read_interp_name()?);
                }
                Some('#') => {
                    self.lx.bump();
                    id = Some(self.read_interp_name()?);
                }
                Some(c) if c.is_alphabetic() || c == '_' || c == '@' || c == ':' => {
                    let mut name = String::new();
                    while let Some(c) = self.lx.peek_char() {
                        if c.is_alphanumeric() || "-_:@.".contains(c) {
                            name.push(c);
                            self.lx.bump();
                        } else {
                            break;
                        }
                    }
                    self.lx.skip_inline_ws();
                    if self.lx.peek_char() == Some('=') {
                        self.lx.bump();
                        self.lx.skip_inline_ws();
                        let v = match self.lx.peek_char() {
                            // Plain text with HTML's entities, as in JSX: `&amp;` in a link is `&`
                            // (FEEDBACK48.md, Q-562 and Q-563; branch main).
                            Some('"') => Expr::Lit(Lit::Str(decode_entities(&self.lx.lex_attr_string()?).into())),
                            // One whose `{` is left open is said so, not what came after it
                            // (FEEDBACK87.md, Q-1371; branch feedback86-89).
                            Some('{') => {
                                let (open, open_line) = (self.lx.pos, self.lx.line);
                                match self.parse_braced_expr() {
                                    Ok(e) => e,
                                    Err(e) => return Err(self.attr_left_open(&name, open, open_line, &tag, e)),
                                }
                            }
                            // HTML's other two ways: 'single quotes' and an unquoted value, taken as
                            // the text they are, with no `{...}` in them (FEEDBACK36.md, Q-449;
                            // branch feedback36-39).
                            Some('\'') => {
                                self.lx.bump();
                                let mut v = String::new();
                                loop {
                                    match self.lx.bump() {
                                        Some('\'') => break,
                                        Some(c) => v.push(c),
                                        None => return self.html_err(format!("attribute `{}`'s value is never closed with `'`", name)),
                                    }
                                }
                                Expr::Lit(Lit::Str(decode_entities(&v).into()))
                            }
                            Some(c) if !c.is_whitespace() && !"\"'=<>`{}".contains(c) => {
                                let mut v = String::new();
                                while let Some(c) = self.lx.peek_char() {
                                    // `/>` ends the tag, as written after a value: `<img src=a.png/>`.
                                    if c.is_whitespace() || "\"'=<>`{}".contains(c) || (c == '/' && self.lx.peek_char_at(1) == Some('>')) {
                                        break;
                                    }
                                    v.push(c);
                                    self.lx.bump();
                                }
                                Expr::Lit(Lit::Str(decode_entities(&v).into()))
                            }
                            _ => {
                                return self.html_err(format!(
                                    "attribute `{}` needs a \"string\" or {{expression}} value",
                                    name
                                ))
                            }
                        };
                        attrs.push((name, AttrVal::Expr(v)));
                    } else {
                        attrs.push((name, AttrVal::Bool));
                    }
                }
                // `{/* a note */}` between attributes, as in JSX (FEEDBACK48.md, Q-575; branch main).
                Some('{') if self.braced_comment_len() > 0 => {
                    for _ in 0..self.braced_comment_len() {
                        self.lx.bump();
                    }
                }
                // `{...map}` spreads a map; `{name}` is short for name={name}.
                Some('{') => {
                    let line = self.lx.line;
                    if self.lx.peek_char_at(1) == Some('.')
                        && self.lx.peek_char_at(2) == Some('.')
                        && self.lx.peek_char_at(3) == Some('.')
                    {
                        self.lx.bump();
                        self.lx.bump();
                        self.lx.bump();
                        let e = self.parse_braced_expr()?;
                        attrs.push(("...".to_string(), AttrVal::Spread(e)));
                    } else {
                        match self.parse_braced_expr()? {
                            Expr::Ident(name, l) => attrs.push((name.clone().to_string(), AttrVal::Expr(Expr::Ident(name, l)))),
                            _ => {
                                return Err(QuilloError::new(
                                    format!("in <{}>, write {{name}} (short for name={{name}}) or {{...map}}", tag),
                                    line,
                                ))
                            }
                        }
                    }
                }
                None => return self.html_err(format!("unexpected end of input: unclosed <{}>", tag)),
                Some(c) => return self.html_err(format!("unexpected `{}` in <{}> tag", c, tag)),
            }
        };
        // `onclick={...}` on an element is `@click={...}`: a handler the program gives, not text the
        // browser runs. `onclick="..."` stays HTML's own, and text built from values stays refused
        // below; on a component, `on_change={...}` is a parameter (branch feedback40-43).
        // `.name` and `#name` on a view's tag are its `class` and `id`, as written out, where
        // they were dropped; a capital after the dot is JSX's member tag, which Quillo has not
        // (FEEDBACK48.md, Q-568 and Q-577; branch main).
        if tag.starts_with(|c: char| c.is_uppercase()) {
            let member = classes.iter().find_map(|c| match c {
                Expr::Lit(Lit::Str(n)) if n.starts_with(|c: char| c.is_uppercase()) => Some(n.to_string()),
                _ => None,
            });
            match member {
                Some(m) if tag == "React" && m == "Fragment" => return Err(QuilloError::new(FRAGMENTS, line)),
                Some(m) => {
                    return Err(QuilloError::new(
                        format!("there are no member tags: `<{tag}.{m}>` is <{tag}> with the class `{m}`; import the view by its own name and write <{m}>"),
                        line,
                    ))
                }
                None => {}
            }
            let mut parts = Vec::new();
            for (i, c) in std::mem::take(&mut classes).into_iter().enumerate() {
                if i > 0 {
                    parts.push(TPart::Lit(" ".to_string()));
                }
                match c {
                    Expr::Lit(Lit::Str(n)) => parts.push(TPart::Lit(n.to_string())),
                    Expr::Template(ps) => parts.extend(ps),
                    e => parts.push(TPart::Expr(e)),
                }
            }
            if !parts.is_empty() {
                let v = match parts.as_slice() {
                    [TPart::Lit(n)] => Expr::Lit(Lit::Str(n.clone().into())),
                    _ => Expr::Template(parts),
                };
                attrs.insert(0, ("class".to_string(), AttrVal::Expr(v)));
            }
            if let Some(i) = id.take() {
                attrs.insert(0, ("id".to_string(), AttrVal::Expr(i)));
            }
        }
        // A `style`'s templates, on an element, on a component or view (its `style` prop, which its
        // body may put in a style), and as a spread's literal map's `style` (`style_values`;
        // FEEDBACK79.md, Q-1250; branch feedback72-81).
        for (n, v) in attrs.iter_mut() {
            match v {
                AttrVal::Expr(e) if n.eq_ignore_ascii_case("style") => {
                    style_values(e, line);
                    // A component's or view's `style` written here as a template or a text: trusted
                    // CSS, as css`...` is, for each value put into it is escaped now and its text is
                    // the program's (`UnOp::Css`, which no program can write). Decided here, where it
                    // is written, so that rendering the tag asks nothing (FEEDBACK79.md, Q-1250, the user's decision; branch feedback72-81).
                    if tag.starts_with(|c: char| c.is_ascii_uppercase()) && matches!(e, Expr::Template(_) | Expr::Lit(Lit::Str(_))) {
                        let written = std::mem::replace(e, Expr::Lit(Lit::Nil));
                        *e = Expr::Unary(UnOp::Css, Box::new(written), line);
                    }
                }
                AttrVal::Spread(Expr::Map(kvs)) => {
                    for (k, e) in kvs.values_mut() {
                        if k.eq_ignore_ascii_case("style") {
                            style_values(e, line);
                            // At a component's or view's tag, trusted CSS as the attribute is
                            // (FEEDBACK79.md, Q-1250, found in the review of the trusted CSS;
                            // branch feedback72-81).
                            if tag.starts_with(|c: char| c.is_ascii_uppercase()) && matches!(e, Expr::Template(_) | Expr::Lit(Lit::Str(_))) {
                                let written = std::mem::replace(e, Expr::Lit(Lit::Nil));
                                *e = Expr::Unary(UnOp::Css, Box::new(written), line);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let mut renamed: Vec<(String, String)> = Vec::new();
        if tag.starts_with(|c: char| c.is_ascii_lowercase()) {
            for (n, v) in attrs.iter_mut() {
                let lower = n.to_ascii_lowercase();
                let handler = matches!(v, AttrVal::Expr(e) if !matches!(e, Expr::Lit(_) | Expr::Template(_)));
                if handler && lower.len() > 2 && lower.starts_with("on") && lower[2..].bytes().all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_') {
                    let ev = react_event(&tag, n, &lower[2..]).map_err(|m| QuilloError::new(m, line))?;
                    renamed.push((format!("@{}", ev), n.clone()));
                    *n = format!("@{}", ev);
                }
                // What a `style` attribute's template puts in is a CSS value, as each of css`...`'s
                // and a style map's are (Q-668): `{`, `}`, `;` and `\` as CSS's escapes, so
                // `style={`color: ${c}`}` with a visitor's `red; position: fixed` is one value and
                // adds no declaration, on the server and in the browser alike. Its own text stays
                // as written; a whole value (`style={s}`) cannot be cut so (FEEDBACK79.md, Q-1250;
                // branch feedback72-81).
            }
        }
        // One of the two would be lost: in a list, `key` and a view's own
        // `key` was such a pair.
        if let Some((_, (name, _))) = attrs.iter().enumerate().find(|(i, (n, _))| n != "..." && attrs[..*i].iter().any(|(m, _)| m == n)) {
            let hint = match renamed.iter().find(|(r, _)| r == name) {
                Some((r, from)) => format!(" (`{}={{...}}` is `{}`)", from, r),
                None => String::new(),
            };
            return self.html_err(format!("attribute `{}` is written twice in <{}>{}", name, tag, hint));
        }
        // The browser decodes these attributes before it runs them, so no
        // escaping keeps a value from data from running as code.
        if let Some((name, _)) = attrs.iter().find(|(n, v)| code_from_data(&tag, &attrs, n, v)) {
            let lower = name.to_ascii_lowercase();
            let msg = match lower.strip_prefix("bind:").unwrap_or(&lower).strip_prefix("on") {
                // The handler as the guide writes it (FEEDBACK72.md, Q-1030; branch feedback72-81).
                Some(ev) if !ev.is_empty() && ev.bytes().all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_') => {
                    format!("`{}` in <{}> takes only text written here, as it runs as code: `on{}` needs a function, `on{}={{() => ...}}`", name, tag, ev, ev)
                }
                // Svelte's `on:click`, and Vue's modifiers on an event (FEEDBACK72.md, Q-1031 and
                // Q-1032; branch feedback72-81).
                Some(ev) if ev.starts_with(':') || ev.contains('.') => {
                    let ev = ev.trim_start_matches(':');
                    let (base, mods) = ev.split_once('.').unwrap_or((ev, ""));
                    match crate::check::modifier_advice(&format!("on{}", base), mods) {
                        Some(how) if !mods.is_empty() => format!("`{}` never fires: {}", name, how),
                        _ => format!("`{}` is Svelte's: write `on{}={{...}}`", name, base),
                    }
                }
                Some(_) => format!("`{}` in <{}> takes only text written here, as the browser runs it as code", name, tag),
                None => format!("`{}` in <{}> takes only text written here, unless the element also has a `sandbox` attribute without allow-same-origin", name, tag),
            };
            return Err(QuilloError::new(msg, line));
        }
        // An element marked as a component's island, `<quillo-island>` or `data-qi` (or `data-qd`,
        // one waiting for its state, and `data-qt`, what is swapped in for it), is taken up by the
        // runtime as the component its `data-c` names, with the props and state its `data-p` and
        // `data-s` say: only the server writes them, as `data-c={request.query.c}` handed the page
        // to the visitor (FEEDBACK55.md, Q-700; branch feedback55).
        if tag.eq_ignore_ascii_case("quillo-island") {
            return Err(QuilloError::new(format!("<{}> is Quillo's own element, which the server writes around a component: write the component", tag), line));
        }
        let island_mark = |n: &str| {
            let n = n.get(..5).filter(|p| p.eq_ignore_ascii_case("bind:")).map_or(n, |_| &n[5..]);
            n.eq_ignore_ascii_case("data-qi") || n.eq_ignore_ascii_case("data-qd") || n.eq_ignore_ascii_case("data-qt")
        };
        if let Some((name, _)) = attrs.iter().find(|(n, _)| island_mark(n)).filter(|_| tag.starts_with(|c: char| c.is_ascii_lowercase())) {
            return Err(QuilloError::new(format!("`{}` in <{}> is Quillo's own attribute, which marks a component's island in the page: only the server writes it", name, tag), line));
        }
        let mut children = Vec::new();
        let mut dollars = Vec::new();
        let mut joined = Vec::new();
        if !self_closing {
            let text = self.lx.text();
            let opened = OpenTag {
                tag: tag.clone(),
                line,
                end: self.lx.pos,
                end_line: self.lx.line,
                indent: text[start - col_at(text, start) as usize..].iter().take_while(|c| **c == ' ' || **c == '\t').collect(),
                xml: in_xml || xml_root(&tag, &attrs, self.open.is_empty()),
            };
            self.open.push(opened);
            let r = self.parse_html_children(&tag, line, &mut dollars, &mut joined);
            self.open.pop();
            children = r?;
        }
        // `<textarea>{text}</textarea>` follows `text` in the browser (see
        // `textareaFollows` in the runtime); with `value={...}` as well, one
        // of the two would be lost.
        if tag == "textarea" && !children.is_empty() && attrs.iter().any(|(n, _)| n == "value" || n == "bind:value") {
            return Err(QuilloError::new(
                "a <textarea> takes its text from value={...} or from what is between its tags, not both",
                line,
            ));
        }
        // `<form idempotent>`: no script is there to send a header, so a key goes
        // with the form, made as it is rendered (FEEDBACK24.md, Q-196; branch
        // feedback24-fixes).
        if tag == "form" {
            if let Some(i) = attrs.iter().position(|(n, a)| n == "idempotent" && matches!(a, AttrVal::Bool)) {
                attrs.remove(i);
                children.insert(0, HtmlChild::El(form_key_field(line)));
            }
        }
        // An element of a component or view with a style of its own.
        if let Some(s) = &mut self.styling {
            s.els += 1;
            if let Some(scope) = &s.scope {
                if !tag.starts_with(|c: char| c.is_uppercase()) {
                    attrs.push((format!("data-q-{}", scope), AttrVal::Bool));
                    s.marked += 1;
                }
            }
            // And of a component of a file with a style (FEEDBACK37.md, Q-457).
            if let (true, Some(f)) = (s.component, &self.file_style) {
                if !tag.starts_with(|c: char| c.is_uppercase()) && s.scope.as_deref() != Some(f.as_str()) {
                    attrs.push((format!("data-q-{}", f), AttrVal::Bool));
                }
            }
        }
        // In an XML answer, one with nothing in it is written `<link .../>`, one with text holds it
        // (Q-1259).
        let void = VOID_TAGS.contains(&tag.as_str()) && (!in_xml || children.is_empty());
        let mut facts = ElFacts::of(&tag, &id, &classes, &attrs, &children, void);
        // Written by the general way (`render_attrs`), which writes its `/`: an HTML page's
        // elements are written as they were, asking nothing more.
        if void && in_xml {
            facts.xml_empty = true;
            facts.plain_attrs = false;
            facts.tags_fixed = false;
            facts.pieces_root = false;
            facts.flat = false;
        }
        Ok(HtmlEl { tag, id, classes, attrs, children, line, dollars, joined, facts })
    }

    /// What is between an element's tags, up to its end tag. A missing end
    /// tag is told at the element that lacks it, with where it should go
    /// as the fix (branch editor-end-tags): before an end tag that closes
    /// an element around it, before the `}` that ends the code around it,
    /// or before the declaration that the file goes on with.
    fn parse_html_children(&mut self, tag: &str, line: u32, dollars: &mut Vec<u32>, joined: &mut Vec<(u32, String, String)>) -> PResult<Vec<HtmlChild>> {
        let mut children = Vec::new();
        let mut text = String::new();
        // In a <pre>, a <textarea> or a <listing>, text keeps its lines and spaces, as HTML has
        // it, and `//` starts no comment (FEEDBACK48.md, Q-572; branch main).
        let pre = self.open.iter().any(|o| KEEPS_SPACES.contains(&o.tag.as_str()));
        let own_pre = KEEPS_SPACES.contains(&tag);
        // The inline element just before the text being read, and the line it ended on (Q-573).
        let mut after_inline: Option<(String, u32)> = None;
        loop {
            // Text, then a line break, then this inline element; or this one's text after one.
            if text.is_empty() && matches!(self.lx.peek_char(), Some('<' | '{')) {
                after_inline = None;
            }
            if !pre {
                if let Some((el, at)) = after_inline.as_ref().filter(|_| !text.is_empty()) {
                    let next_is_text = !matches!(self.lx.peek_char(), Some('<' | '{') | None);
                    if !next_is_text {
                        if let Some(word) = text_after_break(&text) {
                            joined.push((*at, format!("<{}>", el), format!("\"{}\"", word)));
                        }
                        after_inline = None;
                    }
                }
            }
            match (self.lx.peek_char(), self.lx.peek_char_at(1)) {
                (Some('<'), Some('/')) => {
                    push_text_in(&mut children, &mut text, pre, own_pre);
                    let (at, at_line) = (self.lx.pos, self.lx.line);
                    self.lx.bump();
                    self.lx.bump();
                    let close = self.read_html_name();
                    // An end tag for an element that has none, away from it: removed by the fix,
                    // where the fix made it this element's end (Q-576).
                    if close != tag && VOID_TAGS.contains(&close.as_str()) && !self.open.last().is_some_and(|o| o.xml) {
                        let col = col_at(self.lx.text(), at);
                        self.lx.skip_inline_ws();
                        let len = if self.lx.peek_char() == Some('>') { self.lx.pos + 1 - at } else { self.lx.pos - at };
                        // Judged once the error leaves `parse_program` like the others, so a removal
                        // that leaves the element open (`<b>hi</br>`) is not offered
                        // (FEEDBACK87.md, Q-1371, round 8, found in review; branch feedback86-89).
                        if !self.trial {
                            *self.pending.borrow_mut() = Some(Box::new(Pending { line: at_line, col, at, len, put: String::new(), text_from: at, text_to: at, tag: String::new(), doubled: false }));
                        }
                        return Err(QuilloError::new(format!("`<{}>` has no end tag: remove `</{}>`", close, close), at_line)
                            .with_fix(Fix { title: format!("Remove </{}>", close), line: at_line, col, len: len as u32, text: String::new() }));
                    }
                    if close != tag {
                        let around = self.open.iter().rev().skip(1).any(|o| o.tag == close);
                        if around {
                            return Err(self.never_closed(format!("before `</{}>` on line {}", close, at_line), at, at_line));
                        }
                        let col = col_at(self.lx.text(), at) + 2;
                        let e = QuilloError::new(format!("`</{}>` does not close `<{}>` from line {}: expected `</{}>`", close, tag, line, tag), at_line);
                        // The end tag renamed to the start tag's name only where that is the
                        // likelier mistake: the start tag's name an element's and the end tag's no
                        // element's (`<button>..</buton>`). Otherwise either may be the one
                        // mistyped (`<pan>..</span>`, `<my-crad>..</my-card>`, `<u` for `<ul`); and
                        // one that is the start tag's name with more after it is its end tag run
                        // into the text by a `>` left out (`</ula > b`): no rename (rounds 7 and 8,
                        // found in review).
                        let known = |t: &str| ELEMENTS.contains(&t);
                        if !(known(tag) && !known(&close) && !close.starts_with(tag)) {
                            return Err(e);
                        }
                        // Judged once the error leaves `parse_program` (`judge_fix`; round 7).
                        if !self.trial {
                            let o = self.open.last().map_or(at, |o| o.end);
                            *self.pending.borrow_mut() = Some(Box::new(Pending { line: at_line, col, at: at + 2, len: close.chars().count(), put: tag.to_string(), text_from: o, text_to: at, tag: tag.to_string(), doubled: false }));
                        }
                        return Err(e.with_fix(Fix { title: format!("Change to </{}>", tag), line: at_line, col, len: close.chars().count() as u32, text: tag.to_string() }));
                    }
                    self.lx.skip_inline_ws();
                    if self.lx.peek_char() != Some('>') {
                        return self.html_err(format!("expected `>` to close </{}", tag));
                    }
                    self.lx.bump();
                    return Ok(children);
                }
                (Some('<'), Some(c)) if c.is_alphabetic() => {
                    let next: String = (1..).map_while(|i| self.lx.peek_char_at(i).filter(|c| c.is_alphanumeric())).collect();
                    if !pre && inline_tag(&next) {
                        if let Some(word) = text_before_break(&text) {
                            joined.push((self.lx.line, format!("\"{}\"", word), format!("<{}>", next)));
                        }
                    }
                    push_text_in(&mut children, &mut text, pre, own_pre);
                    let l = self.lx.line;
                    self.lx.bump();
                    children.push(HtmlChild::El(self.nested(|p| p.parse_html_el(l))?));
                    after_inline = inline_tag(&next).then(|| (next, self.lx.line));
                    continue;
                }
                // `<!-- a note -->`, as HTML has it: a comment, left out of the page, where it
                // showed as text (FEEDBACK36.md, Q-448; branch feedback36-39).
                (Some('<'), Some('!')) if tag != "script" && tag != "style" && self.lx.peek_char_at(2) == Some('-') && self.lx.peek_char_at(3) == Some('-') => {
                    let Some(n) = self.html_comment_len() else {
                        return self.html_err("`<!--` is never closed with `-->`");
                    };
                    push_text_in(&mut children, &mut text, pre, own_pre);
                    for _ in 0..n {
                        self.lx.bump();
                    }
                }
                // `{/* a note */}`: a comment, as in JSX.
                (Some('{'), _) if self.braced_comment_len() > 0 => {
                    for _ in 0..self.braced_comment_len() {
                        self.lx.bump();
                    }
                }
                // `{...xs}`, JSX's spread of children: a list shows each item already (Q-577).
                (Some('{'), _) if self.lx.peek_char_at(1) == Some('.') && self.lx.peek_char_at(2) == Some('.') && self.lx.peek_char_at(3) == Some('.') => {
                    return self.html_err("`{...xs}` among children: a list shows each of its items where it stands, so write `{xs}`");
                }
                (Some('{'), _) => {
                    if text.ends_with('$') {
                        dollars.push(self.lx.line);
                    }
                    push_text_in(&mut children, &mut text, pre, own_pre);
                    // JavaScript's own braces in a <script> are read as Quillo: said so, with what to
                    // write (FEEDBACK35.md, Q-428; branch feedback27-35-fixes).
                    let e = match self.parse_braced_expr() {
                        Err(e) if tag == "script" => {
                            const NOTE: &str = " (a `{` in a <script> starts a Quillo value: write the code as a string, <script>{raw(CODE)}</script>, or put it in a file of its own)";
                            let mut e2 = QuilloError::new(format!("{}{}", e.msg, NOTE), e.line);
                            // The place its message names kept, with the note after it, for a
                            // template's part around it to move (FEEDBACK87.md, Q-1371, round 11,
                            // found in review; branch feedback86-89).
                            if let Some(mut n) = e.named {
                                n.after.push_str(NOTE);
                                e2 = e2.with_named(*n);
                            }
                            return Err(e2);
                        }
                        r => r?,
                    };
                    // `{"hello"}` in a <script> is a value, written as JSON (`"hello"`), not the
                    // script's own text, which a string written so was taken for
                    // (FEEDBACK53.md, Q-682; branch main).
                    let e = match e {
                        e @ Expr::Lit(Lit::Str(_)) if tag == "script" => Expr::Template(vec![TPart::Expr(e)]),
                        e => e,
                    };
                    children.push(HtmlChild::Expr(and_as_if(e)));
                }
                // A line of markup starting with `//` is a comment, not
                // text for the page (`{"//"}` writes the characters).
                (Some('/'), Some('/')) if !pre && text.contains('\n') && text.rsplit('\n').next().map_or(false, |l| l.trim().is_empty()) => {
                    while !matches!(self.lx.peek_char(), Some('\n') | None) {
                        self.lx.bump();
                    }
                }
                (Some('}'), _) => {
                    let (at, at_line) = (self.lx.pos, self.lx.line);
                    // `<p>a } b</p>`: the end tag follows, so the `}` is
                    // meant as text.
                    let rest: String = self.lx.text()[at..].iter().take_while(|c| **c != '\n').collect();
                    if rest.contains(&format!("</{}>", tag)) {
                        return self.html_err(format!("unexpected `}}` inside <{}> (write {{\"}}\"}} for the character)", tag));
                    }
                    let mut e = self.never_closed(format!("before the `}}` on line {}", at_line), at, at_line);
                    e.msg.push_str(" (write {\"}\"} for the character)");
                    return Err(e);
                }
                (None, _) => {
                    self.unclosed_at_end = Some(self.open.clone());
                    // The file goes on with a declaration of its own: the
                    // end tag goes after the last line of markup before it.
                    let chars = self.lx.text();
                    let from = self.open.last().map_or(self.lx.pos, |o| o.end);
                    let mut l = self.open.last().map_or(line, |o| o.end_line);
                    let mut next = None;
                    for i in from..chars.len() {
                        if chars[i] == '\n' {
                            l += 1;
                            let rest = &chars[i + 1..];
                            let eol = rest.iter().position(|c| *c == '\n').unwrap_or(rest.len());
                            if starts_declaration(&rest[..eol]) {
                                next = Some((i + 1, l));
                                break;
                            }
                        }
                    }
                    return Err(match next {
                        Some((at, at_line)) => {
                            let word: String = chars[at..].iter().take_while(|c| c.is_alphabetic()).collect();
                            // Back over the blank lines before it.
                            let mut at = at;
                            let mut at_line = at_line;
                            while at > from && chars[at - 1] == '\n' && chars[..at - 1].iter().rev().take_while(|c| **c != '\n').all(|c| c.is_whitespace()) {
                                at -= chars[..at - 1].iter().rev().take_while(|c| **c != '\n').count() + 1;
                                at_line -= 1;
                            }
                            self.never_closed(format!("before `{}` on line {}", word, l), at, at_line)
                        }
                        None => {
                            let (at, at_line) = (chars.len(), self.lx.line);
                            self.never_closed("at the end of the file".to_string(), at, at_line)
                        }
                    });
                }
                (Some(c), _) => {
                    // Text, as in JSX.
                    text.push(c);
                    self.lx.bump();
                }
            }
        }
    }

    /// The innermost open element has no end tag; it goes at `at`, on its
    /// own line when `at` starts one.
    fn never_closed(&self, place: String, at: usize, at_line: u32) -> QuilloError {
        let o = self.open.last().expect("an element is open");
        let chars = self.lx.text();
        // In the file's own line ending, `\r\n` or `\r` too (round 7, found in review), as the
        // line it goes in has it where a file mixes them (round 8).
        let eol = self.lx.eol_near(at);
        let (fix, from) = if starts_line(chars, at) {
            (Fix { title: format!("Add </{}>", o.tag), line: at_line, col: 0, len: 0, text: format!("{}</{}>{}", o.indent, o.tag, eol) }, at - col_at(chars, at) as usize)
        } else if at == chars.len() {
            (Fix { title: format!("Add </{}>", o.tag), line: at_line, col: col_at(chars, at), len: 0, text: format!("{}{}</{}>", eol, o.indent, o.tag) }, at)
        } else {
            (Fix { title: format!("Add </{}>", o.tag), line: at_line, col: col_at(chars, at), len: 0, text: format!("</{}>", o.tag) }, at)
        };
        let e = QuilloError::new(format!("`<{}>` is never closed: add `</{}>` {}", o.tag, o.tag, place), o.line);
        // Judged once the error leaves `parse_program` (`judge_fix`), not where a look ahead may
        // throw it away (round 7, found in review). Inside one of its own name and holding nothing,
        // `<b>hi<b>`, is an end tag with its `/` left out, which a second would not mend.
        let n = self.open.len();
        let doubled = n >= 2 && self.open[n - 2].tag == o.tag;
        let pending = Pending { line: fix.line, col: fix.col, at: from, len: 0, put: fix.text.clone(), text_from: o.end, text_to: at, tag: o.tag.clone(), doubled };
        if !self.trial {
            *self.pending.borrow_mut() = Some(Box::new(pending));
        }
        e.with_fix(fix)
    }

    /// How many characters `{/* ... */}` takes, starting at its `{`, or 0
    /// when what is ahead is not one (only spaces may stand around the
    /// comment; the comment may hold `}`). JSX's `{// a note` and a `}` on a line after it
    /// is one too, and so are several (FEEDBACK48.md, Q-575; branch main).
    fn braced_comment_len(&self) -> usize {
        let at = |i: usize| self.lx.peek_char_at(i);
        let mut i = 1;
        let mut comments = 0;
        loop {
            while matches!(at(i), Some(' ' | '\t' | '\r' | '\n')) {
                i += 1;
            }
            match (at(i), at(i + 1)) {
                (Some('/'), Some('*')) => {
                    i += 2;
                    loop {
                        match (at(i), at(i + 1)) {
                            (Some('*'), Some('/')) => break,
                            (Some(_), _) => i += 1,
                            (None, _) => return 0,
                        }
                    }
                    i += 2;
                }
                (Some('/'), Some('/')) => {
                    while !matches!(at(i), Some('\n') | None) {
                        i += 1;
                    }
                }
                (Some('}'), _) if comments > 0 => return i + 1,
                _ => return 0,
            }
            comments += 1;
        }
    }

    fn read_interp_name(&mut self) -> PResult<Expr> {
        let mut parts = Vec::new();
        let mut buf = String::new();
        loop {
            match self.lx.peek_char() {
                Some(c) if c.is_alphanumeric() || c == '-' || c == '_' => {
                    buf.push(c);
                    self.lx.bump();
                }
                // Tailwind's variants and fractions: `<em.hover:underline>`,
                // `<div.md:flex>`, `<div.w-1/2>`. A `:` was taken for the start
                // of an attribute, silently (FEEDBACK11.md, Q-079; branch
                // shorthand-colon).
                Some(':') if !buf.is_empty() && self.lx.peek_char_at(1).is_some_and(|c| c.is_alphanumeric()) => {
                    buf.push(':');
                    self.lx.bump();
                }
                Some('/') if !buf.is_empty() && self.lx.peek_char_at(1).is_some_and(|c| c.is_ascii_digit()) => {
                    buf.push('/');
                    self.lx.bump();
                }
                Some('{') => {
                    if !buf.is_empty() {
                        parts.push(TPart::Lit(std::mem::take(&mut buf)));
                    }
                    parts.push(TPart::Expr(self.parse_braced_expr()?));
                }
                _ => break,
            }
        }
        if !buf.is_empty() {
            parts.push(TPart::Lit(buf));
        }
        match parts.len() {
            0 => self.html_err("expected a name after `.` or `#`"),
            // `.price`: a plain name, not a template to build each time.
            1 if matches!(parts[0], TPart::Lit(_)) => match parts.pop() {
                Some(TPart::Lit(s)) => Ok(Expr::Lit(Lit::Str(s.into()))),
                _ => unreachable!(),
            },
            _ => Ok(Expr::Template(parts)),
        }
    }

    /// Parses `{expr}` starting at the `{` character, inside an HTML literal.
    fn parse_braced_expr(&mut self) -> PResult<Expr> {
        debug_assert!(self.peeked.is_none());
        let open = self.lx.pos;
        self.lx.bump();
        // A `{` read, as the lexer counts its own (`Lexer::braces`; Q-1371).
        self.lx.braces = self.lx.braces.wrapping_add(1);
        // Its line and place, for a `{` left open (FEEDBACK108.md, Q-1613; branch feedback107-109).
        self.lx.stack.push(('(', self.lx.line, open));
        self.lx.last = Some(Tok::LParen);
        let e = self.parse_expr()?;
        // `@click={n += 1}`: an assignment, which a handler runs, not a value (FEEDBACK45.md,
        // Q-518; branch feedback40-43).
        if let Some(op) = match self.peek()? {
            Tok::Assign => Some("="),
            Tok::PlusAssign => Some("+="),
            Tok::MinusAssign => Some("-="),
            _ => None,
        } {
            let name = match &e {
                Expr::Ident(n, _) => n.to_string(),
                _ => "x".to_string(),
            };
            // The handler as the guide writes it (FEEDBACK72.md, Q-1030; branch feedback72-81).
            return self.err_at(format!("an assignment is not a value: a handler is a function, `onclick={{() => {{ {} {} ... }}}}`", name, op));
        }
        // Its `}` wanted where the value ends: noted for the attribute it may be (Q-1371).
        if let Err(e) = self.expect(&Tok::RBrace, "`}`") {
            self.brace_wanted = Some(open);
            return Err(e);
        }
        Ok(e)
    }
}

/// Whether an element's text, `inside`, holds `/b>` (`tag` b) with no `<` before it: its end tag
/// with the `<` left out, `<b>hi/b>`; or a `/>` outside any tag in it, its own start tag's end, the
/// tag ended early by a `>` before it (`data-y={(p) => p.n } > 5 title={...}/>`). An end tag put
/// after, or one changed, would leave that text as it is: no fix is offered (FEEDBACK87.md, Q-1371,
/// found by the fourth review's fuzzer; branch feedback86-89).
fn end_in_text(inside: &[char], tag: &str) -> bool {
    let end: Vec<char> = format!("/{}>", tag).chars().collect();
    if inside.windows(end.len()).enumerate().any(|(i, w)| w == end.as_slice() && (i == 0 || inside[i - 1] != '<')) {
        return true;
    }
    let mut in_tag = false;
    for (i, c) in inside.iter().enumerate() {
        match c {
            '<' if inside.get(i + 1).is_some_and(|d| d.is_alphabetic() || *d == '/') => in_tag = true,
            '>' if in_tag => in_tag = false,
            '/' if !in_tag && inside.get(i + 1) == Some(&'>') => return true,
            _ => {}
        }
    }
    false
}

thread_local! {
    /// How many trial parses a fix has been judged by on this thread (`takes_edit`), for the tests
    /// that a file that parses asks none.
    static TRIALS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many trial parses have judged a fix on this thread (FEEDBACK87.md, Q-1371, round 7).
#[doc(hidden)]
pub fn trial_parses() -> usize {
    TRIALS.with(|t| t.get())
}

/// A fix made with an error, judged once the error leaves `parse_program` (`Parser::judge_fix`):
/// the fix's line and column, the edit (`len` characters at `at` replaced by `put`), and for an end
/// tag, its element's text (`text_from..text_to`), name and whether it sits in one of its own name.
struct Pending {
    line: u32,
    col: u32,
    at: usize,
    len: usize,
    put: String,
    text_from: usize,
    text_to: usize,
    tag: String,
    doubled: bool,
}

/// The names of HTML's, SVG's and MathML's elements, old ones too, for which way an end tag that
/// does not match its start tag is mended (`Change to`; FEEDBACK87.md, Q-1371, rounds 7 and 8;
/// branch feedback86-89).
pub(crate) const ELEMENTS: &[&str] = &[
    // HTML's.
    "a", "abbr", "address", "area", "article", "aside", "audio", "b", "base", "bdi", "bdo", "blockquote", "body", "br", "button",
    "canvas", "caption", "cite", "code", "col", "colgroup", "data", "datalist", "dd", "del", "details", "dfn", "dialog", "div", "dl",
    "dt", "em", "embed", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header",
    "hgroup", "hr", "html", "i", "iframe", "img", "input", "ins", "kbd", "label", "legend", "li", "link", "main", "map", "mark", "menu",
    "meta", "meter", "nav", "noscript", "object", "ol", "optgroup", "option", "output", "p", "param", "picture", "pre", "progress", "q",
    "rp", "rt", "ruby", "s", "samp", "script", "search", "section", "select", "slot", "small", "source", "span", "strong", "style", "sub",
    "summary", "sup", "table", "tbody", "td", "template", "textarea", "tfoot", "th", "thead", "time", "title", "tr", "track", "u",
    "ul", "var", "video", "wbr",
    // HTML's older ones, which browsers still know.
    "acronym", "applet", "basefont", "bgsound", "big", "blink", "center", "content", "dir", "font", "frame", "frameset", "image",
    "isindex", "keygen", "listing", "marquee", "menuitem", "multicol", "nextid", "nobr", "noembed", "noframes", "plaintext", "rb",
    "rtc", "shadow", "spacer", "strike", "tt", "xmp",
    // SVG's.
    "svg", "a", "animate", "animateMotion", "animateTransform", "circle", "clipPath", "defs", "desc", "discard", "ellipse",
    "feBlend", "feColorMatrix", "feComponentTransfer", "feComposite", "feConvolveMatrix", "feDiffuseLighting", "feDisplacementMap",
    "feDistantLight", "feDropShadow", "feFlood", "feFuncA", "feFuncB", "feFuncG", "feFuncR", "feGaussianBlur", "feImage", "feMerge",
    "feMergeNode", "feMorphology", "feOffset", "fePointLight", "feSpecularLighting", "feSpotLight", "feTile", "feTurbulence",
    "filter", "foreignObject", "g", "image", "line", "linearGradient", "marker", "mask", "metadata", "mpath", "path", "pattern",
    "polygon", "polyline", "radialGradient", "rect", "set", "stop", "switch", "symbol", "text", "textPath", "tspan", "use", "view",
    // SVG 1.1's older ones.
    "altGlyph", "altGlyphDef", "altGlyphItem", "animateColor", "cursor", "font-face", "font-face-format", "font-face-name",
    "font-face-src", "font-face-uri", "glyph", "glyphRef", "hkern", "missing-glyph", "tref", "vkern",
    // MathML's.
    "math", "annotation", "annotation-xml", "maction", "menclose", "merror", "mfenced", "mfrac", "mglyph", "mi", "mlabeledtr",
    "mlongdiv", "mmultiscripts", "mn", "mo", "mover", "mpadded", "mphantom", "mprescripts", "mroot", "mrow", "ms", "mscarries",
    "mscarry", "msgroup", "msline", "mspace", "msqrt", "msrow", "mstack", "mstyle", "msub", "msubsup", "msup", "mtable", "mtd", "mtext",
    "mtr", "munder", "munderover", "none", "semantics",
];

/// Whether a tag is one of them, in any case, as HTML reads it.
pub(crate) fn is_element(tag: &str) -> bool {
    ELEMENTS.iter().any(|e| e.eq_ignore_ascii_case(tag))
}

/// Whether a block's last statement is an expression whose value is the point (`v * 2`, `p.n`,
/// `t`), not an assignment, a call or a statement: such a block is one a program compares
/// (FEEDBACK87.md, Q-1371, round 5, found in review; branch feedback86-89).
fn ends_in_value(stmts: &[Stmt]) -> bool {
    match stmts.last() {
        Some(Stmt::Expr(e)) => match e {
            Expr::Lit(_) | Expr::Template(_) | Expr::Ident(..) | Expr::List(_) | Expr::Map(_) | Expr::Unary(..) | Expr::Binary(..) | Expr::Coalesce(..) | Expr::Pipe(..) | Expr::Field(..) | Expr::Index(..) => true,
            // A ternary, not an `if` statement with blocks.
            Expr::If(_, a, Some(b)) => !matches!(**a, Expr::Block(_)) && !matches!(**b, Expr::Block(_)),
            _ => false,
        },
        _ => false,
    }
}

/// Whether a block's last statement's value is an operation at its top (`x * 2 > 5`, `n = n * 2`):
/// then a block's `}` left out of `{ x * 2 } > 5` reads as this block, and a `}` put at the tag's
/// `>` would make another program (FEEDBACK87.md, Q-1371, round 4, found in review; branch
/// feedback86-89).
fn ends_in_operation(stmts: &[Stmt]) -> bool {
    let value = match stmts.last() {
        Some(Stmt::Expr(e) | Stmt::Let(_, e, _) | Stmt::Assign(_, _, e, _) | Stmt::SetField(_, _, _, e, _) | Stmt::Return(Some(e), _)) => e,
        _ => return false,
    };
    matches!(value, Expr::Binary(..) | Expr::Coalesce(..) | Expr::Pipe(..) | Expr::If(_, _, Some(_)))
}

fn arrow(params: Vec<Param>, ret: Option<Ty>, (body, nesting): (Expr, u32), line: u32, file: Option<Arc<str>>) -> Expr {
    // A script's own carries its run, and is never made into machine code, which no limit of
    // steps reaches (jit.rs's `NEVER`; Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's
    // Q-1250; branch feedback72-81).
    let run = crate::script::parsing_run();
    Expr::Lambda(Arc::new(FnDef {
        name: "<fn>".into(),
        params,
        ret,
        err: None,
        effects: None,
        server: false,
        mcp: false,
        component: false,
        test: false,
        line,
        body,
        nesting,
        file,
        doc: None,
        hot: std::sync::atomic::AtomicU32::new(if run == 0 { 0 } else { u32::MAX }),
        request_use: Default::default(), runs_by_itself: Default::default(),
        run,
    }))
}

/// The syntax errors of `src` after the one on line `after`: each from the next line that
/// starts a top-level statement on, as a parser that stops at its first error cannot (at most
/// nine more; FEEDBACK45.md, Q-522; branch feedback40-43).
pub fn more_errors(src: &str, after: u32) -> Vec<QuilloError> {
    const STARTS: &[&str] = &[
        "let ", "fn ", "view ", "component ", "route ", "routes ", "type ", "use ", "import ", "server fn ", "service ", "mount ",
        "client ", "preload ", "preconnect ", "print(", "database ", "site ", "style ", "test ",
    ];
    let lines: Vec<&str> = src.split('\n').collect();
    // A line inside a `...` template or a string is its text, not a statement (found in
    // review): which lines start inside one, read as the lexer would, `//` comments aside.
    let mut inside = Vec::with_capacity(lines.len());
    let (mut tick, mut quote) = (false, false);
    for line in &lines {
        inside.push(tick || quote);
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if tick || quote => {
                    chars.next();
                }
                '`' if !quote => tick = !tick,
                '"' if !tick => quote = !quote,
                '/' if !tick && !quote && chars.peek() == Some(&'/') => break,
                _ => {}
            }
        }
    }
    let mut out: Vec<QuilloError> = Vec::new();
    // From where the parse stopped, which the first error may name a line before: a bracket left
    // open is said where it opened (`Parser::left_open`; FEEDBACK108.md, Q-1613; branch
    // feedback107-109).
    let after = {
        let mut p = Parser::new(src);
        p.trial = true;
        p.parse_program().err().map_or(after, |e| e.line.max(after))
    };
    let mut last = after;
    // The error's own line may start the next statement (`let a = (1` is said at the `let` of
    // the line after): look from there, and a line further each time nothing new is found.
    let mut from = (after as usize).saturating_sub(1);
    while out.len() < 9 {
        let Some(i) = (from..lines.len()).find(|&i| !inside[i] && STARTS.iter().any(|s| lines[i].starts_with(s))) else { break };
        let rest = lines[i..].join("\n");
        // Its errors' fixes are thrown away: none is judged (round 7, found in review).
        let mut p = Parser::with_line(&rest, (i + 1) as u32);
        p.trial = true;
        match p.parse_program() {
            Ok(_) => break,
            Err(e) if e.line <= last => from = i + 1,
            Err(e) => {
                last = e.line;
                from = i + 1;
                out.push(e);
            }
        }
    }
    out
}

/// The calls of a group's middleware, each answered by `__answer`, that start each of its
/// routes' bodies and its hidden guard route's.
fn guard_calls(before: &[(Expr, u32)]) -> Vec<Stmt> {
    before
        .iter()
        .map(|(m, ml)| {
            // With the request itself, which the route's patterns cannot bind: a
            // JSON field named `request` was what the middleware checked
            // (FEEDBACK47.md, Q-535; branch feedback40-43). Its name goes along,
            // for what it gave (Q-534).
            let called = Expr::Call(Box::new(m.clone()), vec![Expr::Ident("__request".into(), *ml)], *ml);
            let shown = match m {
                Expr::Ident(n, _) => n.to_string(),
                Expr::Call(f, _, _) => match &**f {
                    Expr::Ident(n, _) => format!("{}(...)", n),
                    _ => "the middleware".to_string(),
                },
                _ => "the middleware".to_string(),
            };
            let name = Expr::Lit(Lit::Str(shown.into()));
            Stmt::Expr(Expr::Call(Box::new(Expr::Ident("__answer".into(), *ml)), vec![called, name], *ml))
        })
        .collect()
}

/// The name in `{ ... } | g`, a request pattern's alternative that binds anything: written for
/// middleware, it made the pattern match every request (FEEDBACK47.md, Q-536).
fn bare_alternative(p: &Pattern) -> Option<String> {
    match p {
        Pattern::Alt(ps) => ps.iter().find_map(|p| match p {
            Pattern::Bind(n) => Some(n.to_string()),
            _ => None,
        }),
        _ => None,
    }
}

/// A route path as written: `/admin/id:int`.
fn shown_path(path: &[Seg]) -> String {
    let s: String = path
        .iter()
        .map(|seg| match seg {
            Seg::Lit(l) => format!("/{}", l),
            Seg::Param(n, t, p) => format!("/{}{}:{}", p, n, t.as_deref().unwrap_or("str")),
            Seg::Rest(n) => format!("/{}:path", n),
        })
        .collect();
    if s.is_empty() { "/".to_string() } else { s }
}

/// What to write instead of an old Wisp-era spelling.
/// What to write for what Python and JavaScript write, where a token gives it away
/// (FEEDBACK29.md, Q-359; branch feedback29-fixes).
fn habit(t: &Tok) -> Option<&'static str> {
    match t {
        Tok::Ident(k) if k == "in" => Some("there is no `in`: `contains(xs, x)`, or `has(m, k)` for a map"),
        Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge => Some("comparisons do not chain: `a < x && x < b`"),
        _ => None,
    }
}

/// The same, for a word that reads as a name until what follows it.
fn word_habit(w: &str) -> Option<&'static str> {
    Some(match w {
        "try" | "catch" | "except" => "there is no `try`: errors are values, so `?` passes one on and `??` replaces it",
        "class" => "there are no classes: `type` for a record, and functions",
        "yield" => "there are no generators: return a list",
        "throw" | "raise" => "there is no `throw`: `return err(...)`",
        "def" | "function" | "func" | "fun" => "a function is `fn name(x) = ...`",
        // Other languages' words (FEEDBACK45.md, Q-520; branch feedback40-43).
        "const" | "var" | "val" => "there is no `const` or `var`: `let x = 1`, which can be given again with `x = 2`",
        "elif" | "elsif" => "after `if`, `else if`",
        "switch" => "there is no `switch`: `match x { 1 => \"one\", _ => \"other\" }`",
        "typeof" => "`type_of(x)` gives a value's type",
        "from" => "names are taken from a file with `import lib/m.qwe use price`",
        _ => return None,
    })
}

/// What `a and b` and `a or b` are told, wherever they are written (FEEDBACK120.md, Q-1938;
/// branch feedback120).
const USE_AND_AND: &str = "use `&&` instead of `and`";
const USE_OR_OR: &str = "use `||` instead of `or`";

/// The hint for `and` or `or` written where `&&` or `||` goes, and nothing for another word.
fn and_or_hint(w: &str) -> Option<&'static str> {
    match w {
        "and" => Some(USE_AND_AND),
        "or" => Some(USE_OR_OR),
        _ => None,
    }
}

fn old_syntax_hint(t: &Tok) -> Option<&'static str> {
    match t {
        Tok::Ident(k) => match k.as_str() {
            "then" => Some("`if c then a else b` is now written `c ? a : b`"),
            w => and_or_hint(w),
        },
        _ => None,
    }
}

/// The DOM event a React handler's name (`onDoubleClick`, as `doubleclick`) listens for, where
/// the two differ: React's `onChange` on a field is every keystroke, the DOM's `input`, where
/// `change` waited for the field to lose focus; its `onFocus` and `onBlur` reach a wrapper, as
/// the DOM's `focusin` and `focusout` do (FEEDBACK48.md, Q-560 and Q-561; branch main).
///
/// Only React's own names, `on` and a capital (`onChange`): the DOM's are lower case and
/// compared as written, so `onchange` is the DOM's `change`, which waits for the field to be
/// left, as `@change` is, and `onfocus` and `onblur` are `focus` and `blur`; lower case
/// `onchange` ran at each keystroke (FEEDBACK81.md, Q-1270, and FEEDBACK73.md, Q-1025; branch
/// feedback72-81). `doubleclick` is no DOM event: `ondoubleclick` is `dblclick` in any case.
pub(crate) fn react_event(tag: &str, written: &str, ev: &str) -> Result<String, String> {
    let react = written.len() > 2 && written.starts_with("on") && written.as_bytes()[2].is_ascii_uppercase();
    Ok(match ev {
        "change" if react && (tag == "input" || tag == "textarea") => "input",
        "doubleclick" => "dblclick",
        "focus" if react => "focusin",
        "blur" if react => "focusout",
        "gotpointercapture" | "lostpointercapture" => ev,
        _ if ev.len() > "capture".len() && ev.ends_with("capture") => {
            let base = &ev[..ev.len() - "capture".len()];
            // React's name it points to, and that name's event (Q-1270).
            let name = format!("on{}{}", &written[2..3].to_ascii_uppercase(), &written[3..written.len() - "capture".len()]);
            return Err(format!(
                "`{}` listens before the element's own handlers, as React's `…Capture` does, which Quillo has no form for: write `{}` (or `@{}`), which hears it as it bubbles up",
                written,
                name,
                react_event(tag, &name, base).unwrap_or_else(|_| base.to_string())
            ));
        }
        _ => ev,
    }
    .to_string())
}

/// Text inside an element, with JSX's whitespace rules: lines are trimmed
/// (except where they touch an element or `{}` on the same line), blank
/// lines dropped, and the rest joined with single spaces. HTML entities
/// such as `&amp;` are decoded.
fn jsx_text(raw: &str) -> String {
    let lines: Vec<&str> = raw.split('\n').collect();
    let n = lines.len();
    let mut kept: Vec<String> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let l = l.trim_end_matches('\r');
        let mut t: &str = l;
        if i > 0 {
            t = t.trim_start();
        }
        if i + 1 < n {
            t = t.trim_end();
        }
        if !t.is_empty() {
            kept.push(t.to_string());
        }
    }
    decode_entities(&kept.join(" "))
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // Every name HTML has, as JSX decodes them, where ten were known and `&rarr;` showed as
        // written (FEEDBACK48.md, Q-562; branch main). The longest is 31 letters.
        let end = rest[1..].find(|c: char| !c.is_ascii_alphanumeric() && c != '#').map(|e| e + 1).filter(|&e| rest[e..].starts_with(';') && e <= 33);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name.strip_prefix('#') {
                Some(n) => n
                    .strip_prefix(['x', 'X'])
                    .map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())
                    .and_then(char::from_u32)
                    .map(String::from),
                None => crate::entities::named(name).map(String::from),
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push_str(&c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `cond && <x>` where markup goes is `if cond { <x> }`: the same value
/// (only `false` and `null` are false, and neither shows), but a branch,
/// which keeps its elements while `cond` stays true, as `if` and `? :` do.
/// As an `&&` it was a value made anew each time, so inputs in it lost
/// their focus and text on every change
/// (FEEDBACK4.md, Q-041; branch bank-fixes).
/// Looks into what puts markup where it stands: `for` bodies, branches, a
/// block's end.
fn and_as_if(e: Expr) -> Expr {
    match e {
        // The condition stays an `&&` (`cond && true` holds when `cond` does),
        // so `quillo check` still says what it says of `&&` (`count && <x>`
        // with a number) in the words of `&&`.
        Expr::Binary(BinOp::And, a, b, line) if is_markup(&b) => Expr::If(
            Box::new(Expr::Binary(BinOp::And, a, Box::new(Expr::Lit(Lit::Bool(true))), line)),
            Box::new(and_as_if(*b)),
            None,
        ),
        Expr::For(p, it, body, line) => Expr::For(p, it, Box::new(and_as_if(*body)), line),
        Expr::If(c, t, f) => Expr::If(c, Box::new(and_as_if(*t)), f.map(|f| Box::new(and_as_if(*f)))),
        Expr::Match(s, arms, line) => {
            Expr::Match(s, arms.into_iter().map(|a| Arm { body: and_as_if(a.body), ..a }).collect(), line)
        }
        Expr::Block(mut stmts) => {
            match stmts.pop() {
                Some(Stmt::Expr(last)) => stmts.push(Stmt::Expr(and_as_if(last))),
                Some(other) => stmts.push(other),
                None => {}
            }
            Expr::Block(stmts)
        }
        e => e,
    }
}

/// Whether `e` puts markup on the page: an element, or a choice of them.
fn is_markup(e: &Expr) -> bool {
    match e {
        Expr::Html(..) => true,
        Expr::Binary(BinOp::And, _, b, _) => is_markup(b),
        Expr::If(_, t, f) => is_markup(t) || f.as_deref().map_or(false, is_markup),
        _ => false,
    }
}

/// Elements shown in the line of text, where a missing space shows; a view too.
pub(crate) fn inline_tag(tag: &str) -> bool {
    tag.starts_with(|c: char| c.is_uppercase())
        || matches!(tag, "a" | "b" | "i" | "em" | "strong" | "span" | "code" | "small" | "mark" | "s" | "u" | "sub" | "sup" | "abbr" | "kbd" | "cite" | "q" | "time" | "var" | "samp" | "dfn")
}

/// The last word of text that ends with a line break, when a space would be wanted after it.
fn text_before_break(text: &str) -> Option<&str> {
    let body = text.trim_end();
    let tail = &text[body.len()..];
    if body.trim().is_empty() || !tail.contains('\n') || body.ends_with(['(', '[', '{', '"', '\'', '\u{201c}', '\u{2018}', '/', '-']) {
        return None;
    }
    body.split_whitespace().last()
}

/// The first word of text that starts after a line break, when a space would be wanted before it.
fn text_after_break(text: &str) -> Option<&str> {
    let body = text.trim_start();
    let head = &text[..text.len() - body.len()];
    if body.trim().is_empty() || !head.contains('\n') || body.starts_with(['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\'', '\u{201d}', '\u{2019}', '/', '-']) {
        return None;
    }
    body.split_whitespace().next()
}

/// What `<>`, `<Fragment>` and `<React.Fragment>` are told.
pub const FRAGMENTS: &str = "there are no `<>` fragments: wrap the elements in one, like <div>, or give a list";

/// The elements whose text keeps its layout.
const KEEPS_SPACES: &[&str] = &["pre", "textarea", "listing"];

/// Text inside a <pre> (`pre`) as written, entities decoded: only spaces across lines, as
/// between its tags in code laid out to read, are left out, as JSX leaves them, and the line
/// break right after `<pre>` (its first text, `first`) as HTML does.
fn push_text_in(children: &mut Vec<HtmlChild>, text: &mut String, pre: bool, first: bool) {
    if !pre {
        return push_text(children, text);
    }
    if text.is_empty() {
        return;
    }
    let raw = std::mem::take(text);
    if raw.trim().is_empty() && raw.contains('\n') {
        return;
    }
    let raw = if first && children.is_empty() { raw.strip_prefix("\r\n").or_else(|| raw.strip_prefix('\n')).unwrap_or(&raw) } else { &raw };
    if !raw.is_empty() {
        children.push(HtmlChild::Expr(Expr::Lit(Lit::Str(decode_entities(raw).into()))));
    }
}

fn push_text(children: &mut Vec<HtmlChild>, text: &mut String) {
    if text.is_empty() {
        return;
    }
    let t = jsx_text(text);
    text.clear();
    if !t.is_empty() {
        children.push(HtmlChild::Expr(Expr::Lit(Lit::Str(t.into()))));
    }
}

/// Whether `e` mentions `request` anywhere (closures included).
pub(crate) fn names_request(e: &Expr) -> bool {
    request_use(|f| crate::check::walk_expr(e, f)).0
}

/// What `xs[i] = v` (or `+=`, `-=`) is written as: a new list or map, assigned to the variable;
/// on a page object (an element, an event), its field set (FEEDBACK64.md, Q-934; branch
/// feedback64).
fn index_assign_advice(obj: &Expr, at: &Expr, op: AssignOp, rhs: &Expr) -> String {
    let Expr::Ident(o, _) = obj else {
        return "a list or a map does not change in place: make the new one with `set`, and assign it to its variable (`xs = set(xs, 0, v)`); a page object's field is set as `el.value = x`".to_string();
    };
    let (k, v) = (crate::ast::written(at), crate::ast::written(rhs));
    let value = match op {
        AssignOp::Set => v.clone(),
        AssignOp::Add => format!("{}[{}] + {}", o, k, v),
        AssignOp::Sub => format!("{}[{}] - {}", o, k, v),
    };
    match at {
        Expr::Lit(Lit::Str(key)) => {
            let field = |op: &str| if crate::ast::key_is_name(key) { format!("; on a page object (an element, an event), `{}.{} {} {}`", o, key, op, v) } else { String::new() };
            let op = match op {
                AssignOp::Set => "=",
                AssignOp::Add => "+=",
                AssignOp::Sub => "-=",
            };
            match crate::ast::key_written(key).filter(|_| k != "...") {
                Some(kw) => format!("a map does not change in place: `{o} = {{ ...{o}, {kw}: {value} }}` or `{o} = set({o}, {k}, {value})`{}", field(op)),
                None => format!("a map does not change in place: `{o} = set({o}, key, {value})`, the key as you wrote it"),
            }
        }
        Expr::Lit(Lit::Int(_)) | Expr::Unary(UnOp::Neg, ..) => format!("a list does not change in place: `{o} = set({o}, {k}, {value})`"),
        _ => format!("a list or a map does not change in place: `{o} = set({o}, {k}, {value})`"),
    }
}

fn pattern_names_request(p: &Pattern) -> bool {
    request_use(|f| crate::check::walk_pattern(p, f)).0
}

/// The fields of `request` that say who nobody is: what the URL says, which a cache keeps pages
/// by, and what was sent, which it does not keep. Every other one, a field added later too, is
/// the visitor's (FEEDBACK55.md, Q-886; branch feedback55).
pub(crate) const NOBODYS_FIELDS: &[&str] = &["path", "route_path", "host", "query", "query_string", "params", "method", "id", "body", "json", "form", "files"];

/// Whether the code `walk` goes over names `request`, and whether it can read the visitor from
/// it: a field of theirs (`headers`, `cookies`, `ip`), or the request itself going anywhere, to
/// a helper, a pattern, `get` or `values`, as all that is left of who reads what from there is
/// that it left. Reading it where it leaves the map, here, is one rule for every way of reading
/// it, where the fields' reads were followed one by one and `get(request.headers, "x")`, `let {
/// cookies } = request` and `request.headers["x-api-key"]` were not, and such a page was kept
/// for everyone by a cache in front (FEEDBACK55.md, Q-886; branch feedback55).
pub(crate) fn request_use(walk: impl FnOnce(&mut dyn FnMut(&Expr))) -> (bool, bool) {
    // `__request`, the request as sent that a group's middleware is given, is read as `request`
    // is: `{__request.cookies.secret}` was a page of no one's, for caches and for the offline
    // worker alike (FEEDBACK67.md, B.2, third review; branch pwa).
    let (named, nobodys) = uses_of_names(&["request", "__request"], walk);
    (named > 0, named > nobodys)
}

/// How often the code `walk` goes over names `name`, and how often as a field of nobody's.
fn uses_of(name: &str, walk: impl FnOnce(&mut dyn FnMut(&Expr))) -> (u32, u32) {
    uses_of_names(&[name], walk)
}

fn uses_of_names(names: &[&str], walk: impl FnOnce(&mut dyn FnMut(&Expr))) -> (u32, u32) {
    let (mut named, mut nobodys) = (0u32, 0u32);
    walk(&mut |x| match x {
        Expr::Ident(n, _) if names.contains(&n.as_str()) => named += 1,
        Expr::Field(o, f, _) if matches!(&**o, Expr::Ident(n, _) if names.contains(&n.as_str())) && NOBODYS_FIELDS.contains(&f.as_str()) => nobodys += 1,
        _ => {}
    });
    (named, nobodys)
}

/// Whether a group's middleware can read the visitor from the request it is given, its first
/// parameter: `request_use` of it, but that handing the request back is how it lets the route
/// go on, not the request going anywhere (FEEDBACK55.md, Q-886; branch feedback55).
pub(crate) fn middleware_reads_visitor(d: &FnDef) -> bool {
    let Some(p) = d.params.first() else { return d.request_use().1 };
    let (named, nobodys) = uses_of(p.name.as_str(), |f| crate::check::walk_fn(d, f));
    d.request_use().1 || named > nobodys + given_back(&d.body, p.name.as_str())
}

/// `middleware_reads_visitor`, for what Quillo's service worker keeps: a first parameter named
/// `request` is the request handed in, not the route's own one read anew, so only what is read of
/// it counts; a guard that reads `session()` and hands the request back reads nothing more
/// (FEEDBACK67.md, B.2, review; branch pwa).
pub(crate) fn middleware_reads_beyond(d: &FnDef) -> bool {
    let Some(p) = d.params.first() else { return d.request_use().1 };
    let (named, nobodys) = uses_of(p.name.as_str(), |f| crate::check::walk_fn(d, f));
    (p.name.as_str() != "request" && d.request_use().1) || named > nobodys + given_back(&d.body, p.name.as_str())
}

/// How often `e` gives `name` as its value, or returns it.
pub(crate) fn given_back(e: &Expr, name: &str) -> u32 {
    match e {
        Expr::Ident(n, _) if n == name => 1,
        Expr::If(_, a, b) => given_back(a, name) + b.as_ref().map_or(0, |b| given_back(b, name)),
        Expr::Match(_, arms, _) => arms.iter().map(|a| given_back(&a.body, name)).sum(),
        Expr::Block(stmts) => stmts
            .iter()
            .map(|s| match s {
                Stmt::Expr(x) | Stmt::Return(Some(x), _) => given_back(x, name),
                _ => 0,
            })
            .sum(),
        _ => 0,
    }
}

/// Whether a request pattern reads the visitor: it binds the request, or a field of theirs.
pub(crate) fn pattern_reads_visitor(p: &Pattern) -> bool {
    match p {
        Pattern::Record(fields) => fields.iter().any(|f| f.path.first().map_or(true, |n| !NOBODYS_FIELDS.contains(&n.as_str()))),
        Pattern::Wild | Pattern::Lit(_) | Pattern::Type(_) => false,
        Pattern::Bind(_) | Pattern::As(..) | Pattern::List(..) | Pattern::Alt(_) => true,
    }
}

/// The names a `let` pattern binds.
fn pattern_binds(p: &Pattern, out: &mut Vec<String>) {
    match p {
        Pattern::Bind(n) => out.push(n.to_string()),
        Pattern::As(inner, n) => {
            pattern_binds(inner, out);
            out.push(n.clone());
        }
        Pattern::Alt(ps) => ps.iter().for_each(|p| pattern_binds(p, out)),
        Pattern::List(ps, rest) => {
            ps.iter().for_each(|p| pattern_binds(p, out));
            if let Some(Some(n)) = rest {
                out.push(n.clone());
            }
        }
        Pattern::Record(fs) => fs.iter().for_each(|f| pattern_binds(&f.pat, out)),
        Pattern::Wild | Pattern::Lit(_) | Pattern::Type(_) => {}
    }
}

/// The hidden field `<form idempotent>` carries: see `idempotency::FORM_FIELD`.
fn form_key_field(line: u32) -> HtmlEl {
    let text = |s: &str| AttrVal::Expr(Expr::Lit(Lit::Str(s.into())));
    let key = Expr::Call(Box::new(Expr::Ident("uuid".into(), line)), Vec::new(), line);
    let attrs = vec![("type".to_string(), text("hidden")), ("name".to_string(), text(crate::idempotency::FORM_FIELD)), ("value".to_string(), AttrVal::Expr(key))];
    let facts = ElFacts::of("input", &None, &[], &attrs, &[], true);
    HtmlEl { tag: "input".into(), id: None, classes: Vec::new(), attrs, children: Vec::new(), line, dollars: Vec::new(), joined: Vec::new(), facts }
}
