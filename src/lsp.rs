//! `quillo lsp`: a Language Server Protocol server over stdin/stdout.
//!
//! It checks documents as they change (with `crate::check`) and answers
//! hover, go-to-definition, completion and document-symbol requests from
//! what the checker records. Any LSP client can use it; the VS Code
//! extension (quillolang/editors) starts it automatically.

use crate::check::{self, Analysis, Severity, SymbolKind};
use serde_json::{json, Value as J};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const KEYWORDS: &[&str] = &[
    "let", "fn", "view", "component", "server", "route", "use", "mount", "return", "if", "else", "match", "for", "while", "in",
    "true", "false", "null", "reply", "as", "with", "state", "type", "service", "private", "public", "database",
];
/// The name in `database analytics = ...` (or `private database ...`), at the start of a line.
fn database_declared(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("private ").or_else(|| line.strip_prefix("public ")).unwrap_or(line).strip_prefix("database ")?;
    let name = rest.split('=').next()?.trim();
    (rest.contains('=') && !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(name)
}

const TYPES: &[&str] = &["int", "float", "dec", "num", "str", "money", "bool", "list", "map", "html", "fn", "any", "response", "null"];
const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "HEAD", "ANY"];
/// HTML's elements, offered after `<` with the program's views and components.
const HTML_TAGS: &[&str] = &[
    "a", "abbr", "article", "aside", "audio", "b", "blockquote", "body", "br", "button", "canvas", "caption", "code", "col",
    "colgroup", "datalist", "dd", "details", "dialog", "div", "dl", "dt", "em", "fieldset", "figcaption", "figure", "footer",
    "form", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html", "i", "iframe", "img", "input", "kbd", "label",
    "legend", "li", "link", "main", "mark", "meta", "meter", "nav", "noscript", "ol", "optgroup", "option", "output", "p",
    "picture", "pre", "progress", "q", "s", "script", "section", "select", "slot", "small", "source", "span", "strong", "style",
    "sub", "summary", "sup", "svg", "table", "tbody", "td", "template", "textarea", "tfoot", "th", "thead", "time", "title",
    "tr", "track", "u", "ul", "video",
];

struct Doc {
    text: String,
    analysis: Analysis,
}

pub struct Server {
    docs: HashMap<String, Doc>,
    out: io::Stdout,
    /// From the editor's `initializationOptions` (`{ "strictNull": true }`).
    opts: check::Options,
    /// `.qwer` files' diagnostics: Quillo's (as they are typed) and the Rust
    /// compiler's (when saved, worked out on a thread of their own).
    rust: Arc<Mutex<HashMap<String, RustDiags>>>,
    /// The editor trusts the folder (`initializationOptions.trusted`): only then does the Rust
    /// compiler look at a `.qwer`, as `cargo check` runs its dependencies' build scripts and
    /// macros. Opening a file from a cloned repository ran them (FEEDBACK51.md, Q-653; branch
    /// feedback51-fixes).
    trusted: bool,
}

#[derive(Default)]
struct RustDiags {
    quillo: Vec<J>,
    cargo: Vec<J>,
    /// A check is running; another is wanted when it ends.
    running: bool,
    again: bool,
}

/// Sends a message from any thread (stdout's lock keeps messages whole).
fn send_any(msg: &J) {
    // Private names as they were written (src/privacy.rs; branch public-private).
    let body = crate::privacy::demangle(&msg.to_string());
    let mut out = io::stdout().lock();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
    let _ = out.flush();
}

fn publish_rust(uri: &str, d: &RustDiags) {
    let all: Vec<J> = d.quillo.iter().chain(d.cargo.iter()).cloned().collect();
    send_any(&json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": uri, "diagnostics": all } }));
}

/// The next message: `None` at the end of the input, `Some(None)` for a body that is not JSON.
fn read_message(input: &mut impl BufRead) -> io::Result<Option<Option<J>>> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        // A header's name in any case, as HTTP's: `content-length: N` was read as no length, and
        // the body as headers (FEEDBACK55.md, Q-845; branch feedback55).
        if let Some((_, v)) = line.split_once(':').filter(|(n, _)| n.trim().eq_ignore_ascii_case("content-length")) {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let Some(len) = len else { return Ok(Some(Some(J::Null))) };
    let mut buf = vec![0; len];
    input.read_exact(&mut buf)?;
    Ok(Some(serde_json::from_slice(&buf).ok()))
}

/// The main file of the program `file` belongs to, when another file
/// `use`s it (directly, or through files it uses): looked for in the file's
/// folder and the folders above it, nearest first. `use` paths are from
/// the main file's folder.
pub fn program_entry(file: &Path) -> Option<PathBuf> {
    // What it reads of the folders around comes to `MOST_PROGRAM` at most (FEEDBACK71.md, Q-982,
    // found in review; branch security).
    crate::error::with_source_budget(|| entry_of(file))
}

fn entry_of(file: &Path) -> Option<PathBuf> {
    let target = file.canonicalize().ok()?;
    let mut dir = target.parent()?.to_path_buf();
    for _ in 0..4 {
        let mut candidates: Vec<PathBuf> = std::fs::read_dir(&dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "qwe") && p.as_path() != target.as_path())
            .collect();
        candidates.sort();
        for main in candidates {
            if uses_transitively(&main, &dir, &target) {
                return Some(main);
            }
        }
        // Not above the project.
        if dir.join("Cargo.toml").exists() || dir.join(".git").exists() || !dir.pop() {
            break;
        }
    }
    None
}

/// Whether `main` (in `base`) reaches `target` through its `use`s.
fn uses_transitively(main: &Path, base: &Path, target: &Path) -> bool {
    let mut todo = vec![main.to_path_buf()];
    let mut seen = std::collections::HashSet::new();
    while let Some(f) = todo.pop() {
        if !seen.insert(f.clone()) || seen.len() > 500 {
            continue;
        }
        // Read as a program's file is, a regular one of a bounded size: a `.qwe` beside the one
        // opened that links to `/dev/zero` took the machine's memory (FEEDBACK71.md, Q-982;
        // branch security).
        let Ok(src) = crate::error::read_source(&f) else { continue };
        // A line at a time, with the one before and after it that a `use` over two lines needs:
        // a list of every line took 1.4 GB for 64 MiB of line breaks (FEEDBACK71.md, Q-982, found
        // in review; branch security).
        let mut rest = lines_of(&src).peekable();
        let mut before: Option<&str> = None;
        while let Some(this) = rest.next() {
            let after = rest.peek().copied();
            let prev = before.replace(this);
            if !this.contains("use") && !crate::parser::IMPORT_WORDS.iter().any(|w| this.contains(w)) {
                continue;
            }
            let window = [prev.unwrap_or(""), this, after.unwrap_or("")];
            let from = if prev.is_some() { 0 } else { 1 };
            let to = if after.is_some() { 3 } else { 2 };
            let Some(u) = use_text(&window[from..to], 1 - from, 0).and_then(|(l, _)| use_line(&l)) else { continue };
            // A `.qwer` file uses no other.
            let path = crate::modules::resolve_use(base, &f, &u.path, u.implied);
            if crate::native::is_rust(&path) {
                continue;
            }
            let Ok(full) = base.join(&path).canonicalize() else { continue };
            if full == target {
                return true;
            }
            todo.push(full);
        }
    }
    false
}

/// A `use` line as written: the names it takes (each with the name it has
/// here, after `as`, and its column), the file it names, as the parser
/// reads it, and that file's columns on the line, in characters (branch
/// use-editor).
#[derive(Debug, Default)]
struct UseLine {
    names: Vec<(String, String, usize)>,
    path: String,
    at: (usize, usize),
    /// A first line whose `use` is on the next one, or not written yet.
    open: bool,
    /// Its path was written without an extension, as `LibOptions::implied` (FEEDBACK55.md,
    /// Q-819; branch feedback55).
    implied: bool,
}

fn use_line(src: &str) -> Option<UseLine> {
    let chars: Vec<char> = src.chars().collect();
    let skip = |mut i: usize| {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        i
    };
    let word_end = |mut i: usize| {
        while i < chars.len() && is_word(chars[i]) {
            i += 1;
        }
        i
    };
    let word = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let mut i = skip(0);
    let mut u = UseLine::default();
    // `import lib/auth.qwe use login`, `preload module "https://..." use Chart`: the file
    // first, and the `use` here or on the next line (FEEDBACK19.md, Q-156; branch
    // feedback19-fixes).
    if crate::parser::IMPORT_WORDS.contains(&word(i, word_end(i)).as_str()) {
        i = skip(word_end(i));
        let after = skip(word_end(i));
        if word(i, word_end(i)) == "module" && word(after, word_end(after)) != "use" {
            i = after;
        }
        let quoted = chars.get(i) == Some(&'"');
        let start = i + quoted as usize;
        let mut e = start;
        while e < chars.len() && (if quoted { chars[e] != '"' } else { !chars[e].is_whitespace() }) {
            e += 1;
        }
        if e == start {
            return None;
        }
        u.path = word(start, e).replace('\\', "/");
        u.at = (start, e);
        if !crate::native::ends_with_any_case(&u.path, ".qwe") && !crate::native::is_rust(&u.path) && !crate::ast::is_script(&u.path) {
            u.path.push_str(".qwer");
            u.implied = true;
        }
        i = skip((e + quoted as usize).min(chars.len()));
        if word(i, word_end(i)) != "use" {
            u.open = true;
            return (i == chars.len() || chars[i..].starts_with(&['/', '/'])).then_some(u);
        }
        i = skip(i + 3);
        while word_end(i) > i {
            let e = word_end(i);
            let (name, mut j) = (word(i, e), skip(e));
            let mut alias = name.clone();
            if word(j, word_end(j)) == "as" {
                let a = skip(word_end(j));
                j = word_end(a);
                alias = word(a, j);
                j = skip(j);
            }
            u.names.push((name, alias, i));
            if chars.get(j) != Some(&',') {
                break;
            }
            i = skip(j + 1);
        }
        return Some(u);
    }
    if word_end(i) != i + 3 || word(i, i + 3) != "use" {
        return None;
    }
    i = skip(i + 3);
    // `with module, preload`, before `from` (branch library-hints).
    let skip_with = |mut j: usize| {
        if word(j, word_end(j)) == "with" {
            while j < chars.len() && word(j, word_end(j)) != "from" {
                j = skip(if chars[j] == ',' { j + 1 } else { word_end(j).max(j + 1) });
            }
        }
        j
    };
    if chars.get(i) == Some(&'*') {
        i = skip(i + 1);
        // `use * as THREE with module from ...`.
        if word(i, word_end(i)) == "as" {
            i = skip(word_end(skip(word_end(i))));
            i = skip_with(i);
        }
        let e = word_end(i);
        if word(i, e) != "from" {
            return None;
        }
        i = skip(e);
    } else if chars.get(i) != Some(&'"') {
        // Names, then `from`: told apart as the parser does, by the words before it.
        let rest: String = chars[i..].iter().collect();
        let words: Vec<&str> = rest.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
        let ident = |w: &str| w.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && w.chars().all(is_word);
        if words.iter().position(|w| *w == "from").is_some_and(|at| at > 0 && words[..at].iter().all(|w| ident(w))) {
            loop {
                let e = word_end(i);
                let name = word(i, e);
                if name == "from" {
                    i = skip(e);
                    break;
                }
                let (col, mut j) = (i, skip(e));
                let mut alias = name.clone();
                if word(j, word_end(j)) == "as" {
                    let a = skip(word_end(j));
                    j = word_end(a);
                    alias = word(a, j);
                    j = skip(j);
                }
                j = skip_with(j);
                u.names.push((name, alias, col));
                if chars.get(j) == Some(&',') {
                    j = skip(j + 1);
                }
                if j == i {
                    return None;
                }
                i = j;
            }
        }
    }
    if chars.get(i) == Some(&'"') {
        let end = chars[i + 1..].iter().position(|c| *c == '"').map_or(chars.len(), |p| i + 1 + p);
        u.path = word(i + 1, end);
        u.at = (i + 1, end);
        return Some(u);
    }
    let mut e = i;
    while e < chars.len() && (chars[e].is_alphanumeric() || "-._~%/\\".contains(chars[e])) {
        e += 1;
    }
    if e == i {
        return None;
    }
    u.path = word(i, e).replace('\\', "/");
    if !crate::native::ends_with_any_case(&u.path, ".qwe") && !crate::native::is_rust(&u.path) && !crate::packages::is_qwep(&u.path) {
        u.path.push_str(if u.names.is_empty() { ".qwe" } else { ".qwer" });
        u.implied = true;
    }
    u.at = (i, e);
    Some(u)
}

/// A `use` as one line, though a long address left it for the next: the line, and where
/// column `col` of line `at` is in it (FEEDBACK19.md, Q-156; branch feedback19-fixes).
fn use_text(lines: &[&str], at: usize, col: usize) -> Option<(String, usize)> {
    let this = *lines.get(at)?;
    let body = this.trim_start();
    // As far as the file: a comment may follow it.
    let head = |l: &str| use_line(l).filter(|u| u.open).map(|u| l.chars().take(u.at.1 + 1).collect::<String>());
    if let Some(first) = head(this) {
        let next = lines.get(at + 1).map(|l| l.trim_start()).filter(|l| l.starts_with("use "))?;
        return Some((format!("{} {}", first, next), col));
    }
    if let Some(first) = at.checked_sub(1).and_then(|p| head(lines[p])).filter(|_| body.starts_with("use ")) {
        let indent = this.chars().count() - body.chars().count();
        let col = first.chars().count() + 1 + col.saturating_sub(indent);
        return Some((format!("{} {}", first, body), col));
    }
    Some((this.to_string(), col))
}

/// `main`, a real path, as the client reaches it: by the links `file` was opened through, so that
/// the program's files are named as the editor has them open (FEEDBACK55.md, Q-844; branch
/// feedback55).
fn as_opened(main: &Path, file: &Path) -> PathBuf {
    for dir in file.ancestors().skip(1) {
        if let Some(rest) = dir.canonicalize().ok().and_then(|real| main.strip_prefix(real).ok().map(Path::to_path_buf)) {
            return dir.join(rest);
        }
    }
    main.to_path_buf()
}

/// The folder a file's `use` paths are read from: its program's main
/// file's (branch use-editor).
fn use_base(file: &Path) -> PathBuf {
    program_entry(file).unwrap_or_else(|| file.to_path_buf()).parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
}

pub fn uri_to_path(uri: &str) -> PathBuf {
    let p = uri.strip_prefix("file://").unwrap_or(uri);
    PathBuf::from(crate::server::percent_decode(p, false))
}

pub fn path_to_uri(p: &str) -> String {
    let abs = Path::new(p).canonicalize().map(|x| x.display().to_string()).unwrap_or_else(|_| p.to_string());
    let mut out = String::from("file://");
    for b in abs.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// UTF-16 length of a prefix of `line` that is `chars` characters long.
fn utf16_col(line: &str, chars: usize) -> usize {
    line.chars().take(chars).map(char::len_utf16).sum()
}

/// Where a position (line, UTF-16 column) is in `text`, as a byte index.
fn byte_offset(text: &str, line: usize, col16: usize) -> usize {
    // Lines as the parser and the editor count them, a lone `\r` ending one too (`lines_of`).
    let mut at = 0;
    for _ in 0..line {
        match text[at..].find(['\n', '\r']) {
            Some(k) => at += k + if text[at + k..].starts_with("\r\n") { 2 } else { 1 },
            None => return text.len(),
        }
    }
    let mut n = 0;
    for (b, c) in text[at..].char_indices() {
        if n >= col16 || c == '\n' || c == '\r' {
            return at + b;
        }
        n += c.len_utf16();
    }
    text.len()
}

/// The lines of `text` as the parser counts them and an editor does: one ends at `\n`, `\r\n` or
/// a lone `\r` (an old Mac file), where `str::lines` took a lone `\r` for none, and put every
/// quick fix of such a file at its first column (FEEDBACK87.md, Q-1371, found by the fourth review;
/// branch feedback86-89).
fn lines_of(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let r = rest?;
        match r.find(['\n', '\r']) {
            Some(i) => {
                rest = Some(&r[i + if r[i..].starts_with("\r\n") { 2 } else { 1 }..]);
                Some(&r[..i])
            }
            None => {
                rest = None;
                (!r.is_empty()).then_some(r)
            }
        }
    })
}

/// Character index for a UTF-16 column.
fn char_col(line: &str, utf16: usize) -> usize {
    let mut n = 0;
    for (i, c) in line.chars().enumerate() {
        if n >= utf16 {
            return i;
        }
        n += c.len_utf16();
    }
    line.chars().count()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `word` appears as a whole word in `line`, as character columns.
fn find_word(line: &str, word: &str) -> Option<(usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let w: Vec<char> = word.chars().collect();
    if w.is_empty() || w.len() > chars.len() {
        return None;
    }
    for i in 0..=chars.len() - w.len() {
        if chars[i..i + w.len()] == w[..]
            && (i == 0 || !is_word(chars[i - 1]))
            && (i + w.len() == chars.len() || !is_word(chars[i + w.len()]))
        {
            return Some((i, i + w.len()));
        }
    }
    None
}

/// Where `name` is written on the line that defines it: past the tag of `fn mcp mcp()`, a tool
/// named `mcp` (FEEDBACK56.md, Q-853; branch feedback56).
fn find_name(line: &str, name: &str) -> Option<(usize, usize)> {
    let (a, b) = find_word(line, name)?;
    let chars: Vec<char> = line.chars().collect();
    if name == "mcp" && crate::highlight::mcp_tag(&chars, a, b) {
        let rest: String = chars[b..].iter().collect();
        return Some(find_word(&rest, name).map_or((a, b), |(x, y)| (b + x, b + y)));
    }
    Some((a, b))
}

/// The range a diagnostic underlines: the first `name` in backticks that
/// appears on the line, else the line's text.
fn diag_range(text: &str, line: u32, msg: &str) -> J {
    let l = line.saturating_sub(1) as usize;
    let src = lines_of(&text).nth(l).unwrap_or("");
    let mut span = None;
    for part in msg.split('`').skip(1).step_by(2) {
        let word = part.trim_start_matches('~').trim_start_matches('<').trim_start_matches('.').trim_end_matches('>');
        if let Some(s) = find_word(src, word) {
            span = Some(s);
            break;
        }
    }
    let (a, b) = span.unwrap_or_else(|| {
        let start = src.chars().take_while(|c| c.is_whitespace()).count();
        (start, src.chars().count().max(start + 1))
    });
    json!({
        "start": { "line": l, "character": utf16_col(src, a) },
        "end": { "line": l, "character": utf16_col(src, b) }
    })
}

fn word_at(text: &str, line: usize, col16: usize) -> Option<(String, usize)> {
    let src = lines_of(&text).nth(line)?;
    let chars: Vec<char> = src.chars().collect();
    let col = char_col(src, col16).min(chars.len());
    let mut a = col;
    while a > 0 && is_word(chars[a - 1]) {
        a -= 1;
    }
    let mut b = col;
    while b < chars.len() && is_word(chars[b]) {
        b += 1;
    }
    (a < b).then(|| (chars[a..b].iter().collect(), a))
}

fn is_class_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

/// Text before a class name that makes it one: `.` in a tag (`<span.chip`,
/// `<a.btn.primary`), or an open `class="...` (or `class={...` with a
/// string open in it).
fn before_class(pre: &[char]) -> bool {
    if pre.last() == Some(&'.') {
        let mut i = pre.len() - 1;
        while i > 0 && (is_class_char(pre[i - 1]) || pre[i - 1] == '.' || pre[i - 1] == '#') {
            i -= 1;
        }
        return i > 0 && pre[i - 1] == '<' && pre[i].is_alphabetic();
    }
    let pre: String = pre.iter().collect();
    let Some(at) = pre.rfind("class=") else { return false };
    let rest = &pre[at + "class=".len()..];
    if let Some(r) = rest.strip_prefix('"') {
        return !r.contains('"');
    }
    rest.starts_with('{') && (rest.matches('"').count() % 2 == 1 || rest.matches('`').count() % 2 == 1)
}

/// The class name at a position (UTF-16 column) and its first column, in
/// characters, when it is in a place that names a class.
fn class_at(src: &str, col16: usize) -> Option<(String, usize)> {
    let chars: Vec<char> = src.chars().collect();
    let col = char_col(src, col16).min(chars.len());
    let mut a = col;
    while a > 0 && is_class_char(chars[a - 1]) {
        a -= 1;
    }
    let mut b = col;
    while b < chars.len() && is_class_char(chars[b]) {
        b += 1;
    }
    (a < b && before_class(&chars[..a])).then(|| (chars[a..b].iter().collect(), a))
}

/// Where `.class` is on a line of CSS, as character columns of the name.
fn find_class(line: &str, class: &str) -> Option<(usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let w: Vec<char> = class.chars().collect();
    (0..chars.len()).find_map(|i| {
        let end = i + 1 + w.len();
        (chars[i] == '.' && end <= chars.len() && chars[i + 1..end] == w[..] && chars.get(end).map_or(true, |c| !is_class_char(*c)))
            .then(|| (i + 1, end))
    })
}

fn symbol_kind(k: SymbolKind) -> u32 {
    match k {
        SymbolKind::Function | SymbolKind::ServerFn | SymbolKind::TestFn => 12,
        SymbolKind::View | SymbolKind::Component => 5,
        SymbolKind::Variable => 13,
        SymbolKind::Route => 6,
    }
}

impl Server {
    pub fn new() -> Self {
        Server { docs: HashMap::new(), out: io::stdout(), opts: check::Options { classes: true, ..Default::default() }, rust: Default::default(), trusted: false }
    }

    fn send(&mut self, msg: J) {
        // Private names as they were written (src/privacy.rs; branch public-private).
        let body = crate::privacy::demangle(&msg.to_string());
        let mut out = self.out.lock();
        let _ = write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
        let _ = out.flush();
    }

    fn reply(&mut self, id: J, result: J) {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    pub fn run(&mut self) -> i32 {
        crate::error::note_start();
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let mut shutdown = false;
        let mut initialized = false;
        loop {
            let msg = match read_message(&mut input) {
                Ok(Some(Some(m))) => m,
                // The protocol's answers to what it does not allow (FEEDBACK55.md, Q-852; branch
                // feedback55): a body that is not JSON...
                Ok(Some(None)) => {
                    self.send(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "the message is not JSON" } }));
                    continue;
                }
                Ok(None) | Err(_) => return if shutdown { 0 } else { 1 },
            };
            let method = msg["method"].as_str().unwrap_or("").to_string();
            let id = msg.get("id").cloned();
            let params = &msg["params"];
            // ...a request before `initialize`, and one after `shutdown`; a notification then is
            // dropped, but `exit`.
            if method != "exit" && ((!initialized && method != "initialize") || shutdown) {
                if let Some(id) = id {
                    let (code, message) = if shutdown { (-32600, "the server has been shut down") } else { (-32002, "the server is not initialized yet") };
                    self.send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }));
                }
                continue;
            }
            match method.as_str() {
                "initialize" => {
                    initialized = true;
                    self.opts.strict_null = params["initializationOptions"]["strictNull"].as_bool().unwrap_or(false);
                    self.trusted = params["initializationOptions"]["trusted"].as_bool().unwrap_or(false);
                    let caps = json!({
                        "capabilities": {
                            "textDocumentSync": { "openClose": true, "change": 1, "save": { "includeText": false } },
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "documentSymbolProvider": true,
                            "completionProvider": { "triggerCharacters": [".", "<", "@", "/"] },
                            "signatureHelpProvider": { "triggerCharacters": ["(", ","], "retriggerCharacters": [")"] },
                            "codeActionProvider": { "codeActionKinds": ["quickfix"] },
                            "referencesProvider": true,
                            "renameProvider": { "prepareProvider": true },
                            // CSS files are welcome: their classes (an
                            // older server would read them as Quillo).
                            "experimental": { "cssClasses": true }
                        },
                        "serverInfo": { "name": "quillo", "version": env!("CARGO_PKG_VERSION") }
                    });
                    self.reply(id.unwrap_or(J::Null), caps);
                }
                "shutdown" => {
                    shutdown = true;
                    self.reply(id.unwrap_or(J::Null), J::Null);
                }
                "exit" => return if shutdown { 0 } else { 1 },
                "textDocument/didOpen" => {
                    let uri = params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
                    let text = params["textDocument"]["text"].as_str().unwrap_or("").to_string();
                    // Quillo's own diagnostics only: the compiler's wait for a save (Q-653).
                    self.update(uri, text);
                }
                "textDocument/didChange" => {
                    let uri = params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
                    if let Some(text) = params["contentChanges"].as_array().and_then(|c| c.last()).and_then(|c| c["text"].as_str()) {
                        self.update(uri, text.to_string());
                    }
                }
                "textDocument/didSave" => {
                    let uri = params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
                    if self.trusted && crate::native::is_rust(&uri) {
                        self.check_rust(uri);
                    }
                    // Other open files may `use` the saved one.
                    let open: Vec<(String, String)> = self.docs.iter().map(|(u, d)| (u.clone(), d.text.clone())).collect();
                    for (u, t) in open {
                        self.update(u, t);
                    }
                }
                "textDocument/didClose" => {
                    let uri = params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
                    self.docs.remove(&uri);
                    self.rust.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&uri);
                    self.send(json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": uri, "diagnostics": [] } }));
                }
                "textDocument/hover" => {
                    let r = self.hover(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                "textDocument/definition" => {
                    let r = self.definition(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                "textDocument/completion" => {
                    let r = self.completion(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                "textDocument/signatureHelp" => {
                    let r = self.signature_help(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                "textDocument/codeAction" => {
                    let r = self.code_actions(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                "textDocument/references" => {
                    let r = self.class_references(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                "textDocument/prepareRename" => {
                    let r = self.prepare_rename(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                "textDocument/rename" => match self.rename(params) {
                    Ok(r) => self.reply(id.unwrap_or(J::Null), r),
                    Err(message) => self.send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": message } })),
                },
                "quillo/closeTag" => {
                    let r = self.close_tag(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                "textDocument/documentSymbol" => {
                    let r = self.document_symbols(params);
                    self.reply(id.unwrap_or(J::Null), r);
                }
                _ => {
                    if let Some(id) = id {
                        self.send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("unsupported: {}", method) } }));
                    }
                }
            }
        }
    }

    fn update(&mut self, uri: String, text: String) {
        if crate::native::is_rust(&uri) {
            return self.update_rust(uri, text);
        }
        // An app's style sheet: kept for its classes' rules, as typed.
        if uri.ends_with(".css") {
            self.docs.insert(uri, Doc { text, analysis: Analysis::default() });
            return;
        }
        let path = uri_to_path(&uri);
        let file = path.display().to_string();
        let base = path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        // A file another one `use`s is part of that program: checked as the
        // program, from its main file, with what is open in the editor.
        // The open documents by their real paths as well as the client's, and the main file
        // reached the way this one was opened, through its links: a project opened by a link
        // got its errors under the real path, of the file on disk, and none here (FEEDBACK55.md,
        // Q-844; branch feedback55).
        let analysis = match program_entry(&path) {
            Some(main) => {
                let mut open: HashMap<PathBuf, String> = HashMap::new();
                for (p, t) in self.docs.iter().map(|(u, d)| (uri_to_path(u), &d.text)).chain([(path.clone(), &text)]) {
                    if let Ok(real) = p.canonicalize() {
                        open.insert(real, t.clone());
                    }
                    open.insert(p, t.clone());
                }
                check::check_file_opts(&as_opened(&main, &path), open, secure_of(&main, self.opts))
            }
            None => check::check_source_opts(&text, &file, &base, secure_of(&path, self.opts)),
        };
        // Which open document a file is, by its real path.
        let real = |f: &str| Path::new(f).canonicalize().ok();
        // Every URI each real file is open by: one file open through two links is told under both.
        let mut opened: HashMap<PathBuf, Vec<String>> = HashMap::new();
        for u in self.docs.keys() {
            if let Ok(p) = uri_to_path(u).canonicalize() {
                opened.entry(p).or_default().push(u.clone());
            }
        }
        let here = real(&file);
        let aliases: Vec<String> = here.as_ref().and_then(|h| opened.get(h)).map(|us| us.iter().filter(|u| **u != uri).cloned().collect()).unwrap_or_default();
        let mut by_file: HashMap<String, Vec<J>> = HashMap::new();
        for u in std::iter::once(&uri).chain(&aliases) {
            by_file.insert(u.clone(), Vec::new());
        }
        for d in &analysis.diagnostics {
            // A file that does not parse may be for a newer Quillo than
            // this server: say which it is.
            let message = if d.severity == Severity::Error && analysis.syntax_errors.contains(&(d.file.clone(), d.line)) {
                format!("{}\n({})", d.message, crate::error::which_quillo())
            } else {
                d.message.clone()
            };
            // A GET write said once for its routes: where each of them is (FEEDBACK70.md, Q-965,
            // second review; branch security).
            let related: Vec<J> = analysis
                .related
                .iter()
                .filter(|(f, l, _)| *f == d.file && *l == d.line && (d.message.starts_with("this write (") || d.message.starts_with("these writes (")))
                .flat_map(|(_, _, routes)| routes.iter())
                .map(|(f, l, what)| {
                    let text = if *f == file { text.clone() } else { crate::error::read_text(f).unwrap_or_default() };
                    json!({ "location": { "uri": path_to_uri(f), "range": diag_range(&text, *l, "") }, "message": what })
                })
                .collect();
            let said = |range: J| {
                let mut j = json!({
                    "range": range,
                    "severity": match d.severity { Severity::Error => 1, Severity::Warning => 2, Severity::Hint => 4 },
                    "source": "quillo",
                    "message": message,
                });
                if !related.is_empty() {
                    j["relatedInformation"] = J::Array(related.clone());
                }
                j
            };
            let theirs = if d.file == file { None } else { real(&d.file) };
            if d.file == file || (theirs.is_some() && theirs == here) {
                let range = diag_range(&text, d.line, &d.message);
                for u in std::iter::once(&uri).chain(&aliases) {
                    by_file.entry(u.clone()).or_default().push(said(range.clone()));
                }
                continue;
            }
            // Problems in a `use`d file are shown there only if it is not
            // open (it is checked on its own when open).
            if theirs.as_ref().is_some_and(|t| opened.contains_key(t)) {
                continue;
            }
            let other = crate::error::read_text(&d.file).unwrap_or_default();
            let duri = path_to_uri(&d.file);
            if duri != uri && self.docs.contains_key(&duri) {
                continue;
            }
            by_file.entry(duri).or_default().push(said(diag_range(&other, d.line, &d.message)));
        }
        for (u, diags) in by_file {
            self.send(json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": u, "diagnostics": diags } }));
        }
        // While the text does not parse (mid-edit), keep what was known.
        let mut analysis = analysis;
        if analysis.symbols.is_empty() && analysis.references.is_empty() {
            if let Some(old) = self.docs.remove(&uri) {
                analysis.symbols = old.analysis.symbols;
                analysis.references = old.analysis.references;
                analysis.classes = old.analysis.classes;
                analysis.locals = old.analysis.locals;
                analysis.files = old.analysis.files;
            }
        }
        self.docs.insert(uri, Doc { text, analysis });
    }

    /// A `.qwer` file: what Quillo makes of it (its exports, and what it
    /// cannot export), as it is typed.
    fn update_rust(&mut self, uri: String, text: String) {
        let path = uri_to_path(&uri);
        let file = path.display().to_string();
        let parsed = crate::native::parse(&text);
        let quillo: Vec<J> = parsed
            .problems
            .iter()
            .map(|(line, msg)| json!({ "range": diag_range(&text, *line, msg), "severity": 2, "source": "quillo", "message": msg }))
            .collect();
        let symbols = parsed
            .exports
            .iter()
            .map(|e| {
                let mut detail = check::native_signature(e);
                if !e.doc.is_empty() {
                    detail = format!("{}\n\n{}", detail, e.doc);
                }
                check::Symbol { name: e.name.clone(), kind: SymbolKind::Function, file: file.clone(), line: e.line, detail }
            })
            .collect();
        {
            let mut all = self.rust.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let d = all.entry(uri.clone()).or_default();
            d.quillo = quillo;
            publish_rust(&uri, d);
        }
        self.docs.insert(uri, Doc { text, analysis: check::Analysis { symbols, ..Default::default() } });
    }

    /// The Rust compiler's view of a `.qwer` file as saved, on a thread of
    /// its own (`cargo check` takes a moment); one at a time per file.
    fn check_rust(&mut self, uri: String) {
        {
            let mut all = self.rust.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let d = all.entry(uri.clone()).or_default();
            if d.running {
                d.again = true;
                return;
            }
            d.running = true;
        }
        let rust = self.rust.clone();
        std::thread::spawn(move || loop {
            let path = uri_to_path(&uri);
            let text = crate::error::read_text(&path).unwrap_or_default();
            let cargo: Vec<J> = match crate::native::check(&path) {
                Ok(notes) => notes
                    .iter()
                    .map(|n| {
                        let col = |line: u32, c: u32| {
                            let src = lines_of(&text).nth(line.saturating_sub(1) as usize).unwrap_or("");
                            utf16_col(src, c as usize)
                        };
                        let range = if n.end_line == n.line && n.end_col == n.col {
                            diag_range(&text, n.line, "")
                        } else {
                            json!({
                                "start": { "line": n.line.saturating_sub(1), "character": col(n.line, n.col) },
                                "end": { "line": n.end_line.saturating_sub(1), "character": col(n.end_line, n.end_col) }
                            })
                        };
                        json!({ "range": range, "severity": if n.error { 1 } else { 2 }, "source": "rustc", "message": n.message })
                    })
                    .collect(),
                Err(e) => vec![json!({ "range": diag_range(&text, 1, ""), "severity": 3, "source": "quillo", "message": e })],
            };
            let mut all = rust.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(d) = all.get_mut(&uri) else { return };
            d.cargo = cargo;
            publish_rust(&uri, d);
            if !std::mem::take(&mut d.again) {
                d.running = false;
                return;
            }
        });
    }

    fn position(params: &J) -> (String, usize, usize) {
        (
            params["textDocument"]["uri"].as_str().unwrap_or("").to_string(),
            params["position"]["line"].as_u64().unwrap_or(0) as usize,
            params["position"]["character"].as_u64().unwrap_or(0) as usize,
        )
    }

    fn reference_at(&self, params: &J) -> Option<(&Doc, check::Reference)> {
        let (uri, line, col) = Self::position(params);
        let doc = self.docs.get(&uri)?;
        let (word, _) = word_at(&doc.text, line, col)?;
        let file = uri_to_path(&uri).display().to_string();
        // The name as used on this line, or defined on it: the same word
        // elsewhere (text in markup, `<h1>Notes</h1>`, beside `<Notes/>`)
        // is not it.
        let here = |l: u32| l as usize == line + 1;
        let r = doc
            .analysis
            .references
            .iter()
            // A private name is found by what was written (branch public-private).
            .find(|r| (r.name == word || crate::privacy::private_name(&r.name) == Some(word.as_str())) && here(r.line) && r.file == file)
            .cloned()
            .or_else(|| {
                doc.analysis.symbols.iter().find(|s| (s.name == word || crate::privacy::private_name(&s.name) == Some(word.as_str())) && here(s.line) && s.file == file).map(|s| check::Reference {
                    file: s.file.clone(),
                    line: s.line,
                    name: s.name.clone(),
                    def: Some((s.file.clone(), s.line)),
                    detail: s.detail.clone(),
                })
            })?;
        Some((doc, r))
    }

    fn hover(&self, params: &J) -> J {
        // In a .qwer file: what Quillo sees of an exported function.
        let (uri, _, _) = Self::position(params);
        if crate::native::is_rust(&uri) {
            let Some((_, r)) = self.reference_at(params) else { return J::Null };
            let (sig, doc) = r.detail.split_once("\n\n").unwrap_or((&r.detail, ""));
            return json!({ "contents": { "kind": "markdown", "value": format!("```quillo\n{}\n```\n{}\n\n*Exported to the programs that `use` this file.*", sig, doc) } });
        }
        if let Some(h) = self.use_hover(params) {
            return h;
        }
        if let Some(h) = self.class_hover(params) {
            return h;
        }
        if self.on_mcp_tag(params) {
            return json!({ "contents": { "kind": "markdown", "value": MCP_DOC } });
        }
        if let Some(tag) = self.on_route_tag(params) {
            return json!({ "contents": { "kind": "markdown", "value": if tag == "writes" { WRITES_DOC } else { OFFLINE_DOC } } });
        }
        if let Some(h) = self.page_hover(params) {
            return h;
        }
        if let Some((doc, r)) = self.reference_at(params) {
            let mut text = format!("```quillo\n{}\n```", private_detail(&r.name, &r.detail));
            if let (None, Some(d)) = (&r.def, builtin_doc(&r.name)) {
                text = format!("{}\n{}", text, d.2);
            }
            // A `let` set from the page: what the table says it holds (FEEDBACK124.md, step 3;
            // branch feedback123-130).
            let (uri, line, _) = Self::position(params);
            if let Some(Some(p)) = Self::page_held(doc, &uri_to_path(&uri).display().to_string(), line, &r.name) {
                text = format!("{}\nIt holds {}.", text, check::page_held_said(p));
            }
            return json!({ "contents": { "kind": "markdown", "value": text } });
        }
        let (uri, line, col) = Self::position(params);
        if let Some((w, _)) = self.docs.get(&uri).and_then(|d| word_at(&d.text, line, col)) {
            if let Some(text) = keyword_doc(&w) {
                return json!({ "contents": { "kind": "markdown", "value": text } });
            }
        }
        J::Null
    }

    /// What the name `root` is on `line` to the table of the browser's interfaces: `Some(Some(p))`
    /// a `let` in scope that holds a value of the page's, `Some(None)` no name of the program's
    /// (so one of the browser's roots, if it is one), None a name of the program's that holds
    /// nothing the table knows (FEEDBACK124.md, step 3; branch feedback123-130).
    fn page_held(doc: &Doc, file: &str, line: usize, root: &str) -> Option<Option<check::Page>> {
        let (_, depths) = read_open(&doc.text);
        // The nearest `let`, parameter or state of the name hides the others.
        if let Some(l) = doc.analysis.locals.iter().filter(|l| l.name == root && l.file == file && in_scope(l, line, &depths)).max_by_key(|l| l.line) {
            return l.page.map(Some);
        }
        let taken = doc.analysis.taken.iter().filter(|(f, _)| f == file).map(|(_, s)| s);
        (!taken.chain(&doc.analysis.symbols).any(|s| s.name == root)).then_some(None)
    }

    /// What a chain written on `line` is, by the table: its first name a `let` that holds one
    /// of the page's values, or one of the browser's roots where the program has no such name.
    fn page_value(doc: &Doc, file: &str, line: usize, parts: &[(String, bool)]) -> Option<check::Page> {
        let held = Self::page_held(doc, file, line, &parts.first()?.0)?;
        let parts: Vec<(&str, bool)> = parts.iter().map(|(n, c)| (n.as_str(), *c)).collect();
        check::page_chain(held, &parts)
    }

    /// On a member of one of the page's values (`document.querySelector`, `el.focus` of a `let`
    /// that holds an element), or on one of the browser's roots: what the table says of it
    /// (FEEDBACK124.md, step 3; branch feedback123-130). Only where the check read the chain's
    /// first name on this line: a word of a page's text is not it (`<p>Order history</p>`).
    fn page_hover(&self, params: &J) -> Option<J> {
        let (uri, line, col) = Self::position(params);
        if !uri.ends_with(".qwe") {
            return None;
        }
        let doc = self.docs.get(&uri)?;
        let (word, a) = word_at(&doc.text, line, col)?;
        let chars: Vec<char> = lines_of(&doc.text).nth(line)?.chars().collect();
        let file = uri_to_path(&uri).display().to_string();
        let read_here = |name: &str| doc.analysis.references.iter().any(|r| r.name == name && r.line as usize == line + 1 && r.file == file);
        let text = if a > 0 && chars[a - 1] == '.' {
            let parts = chain_before(&chars[..a - 1])?;
            if !read_here(&parts[0].0) {
                return None;
            }
            check::page_member_doc(Self::page_value(doc, &file, line, &parts)?, &word)?
        } else {
            if !read_here(&word) || Self::page_held(doc, &file, line, &word) != Some(None) {
                return None;
            }
            check::page_root_doc(&word)?
        };
        Some(json!({ "contents": { "kind": "markdown", "value": text } }))
    }

    /// Whether the cursor is on the tag of a tool, `fn mcp total()`, and not on a name `mcp`
    /// (FEEDBACK56.md, Q-853; branch feedback56).
    fn on_mcp_tag(&self, params: &J) -> bool {
        let (uri, line, col) = Self::position(params);
        let Some(src) = self.docs.get(&uri).and_then(|d| lines_of(&d.text).nth(line)) else { return false };
        let Some((w, a)) = word_at(src, 0, col) else { return false };
        let chars: Vec<char> = src.chars().collect();
        w == "mcp" && crate::highlight::mcp_tag(&chars, a, a + 3)
    }

    /// The tag the cursor is on, of `route offline GET /menu` or `routes offline /docs` (FEEDBACK67.md,
    /// B.2; branch pwa), or of `route writes GET /confirm/code:str` (FEEDBACK70.md, Q-965; branch
    /// security), and not a name `offline` or `writes`.
    fn on_route_tag(&self, params: &J) -> Option<&'static str> {
        let (uri, line, col) = Self::position(params);
        let src = self.docs.get(&uri).and_then(|d| lines_of(&d.text).nth(line))?;
        let (w, a) = word_at(src, 0, col)?;
        let tag = ["offline", "writes"].into_iter().find(|t| w == *t)?;
        let chars: Vec<char> = src.chars().collect();
        crate::highlight::route_tag(&chars, a, a + tag.len()).then_some(tag)
    }

    /// What the cursor is on in a `use` line: the file it names (no name),
    /// or a name it takes and the name it has here (branch use-editor).
    fn use_here(&self, params: &J) -> Option<(UseLine, PathBuf, Option<(String, String)>)> {
        let (uri, line, col) = Self::position(params);
        if !uri.ends_with(".qwe") {
            return None;
        }
        let doc = self.docs.get(&uri)?;
        let lines: Vec<&str> = lines_of(&doc.text).collect();
        let (src, at) = use_text(&lines, line, char_col(lines.get(line)?, col))?;
        let u = use_line(&src)?;
        let base = use_base(&uri_to_path(&uri));
        let full = base.join(crate::modules::resolve_use(&base, &uri_to_path(&uri), &u.path, u.implied));
        if at >= u.at.0 && at <= u.at.1 {
            return Some((u, full, None));
        }
        let (w, _) = word_at(&doc.text, line, col)?;
        let taken = u.names.iter().find(|(n, a, _)| *n == w || *a == w).map(|(n, a, _)| (n.clone(), a.clone()))?;
        Some((u, full, Some(taken)))
    }

    /// What a `.qwe` file defines under `name`, for the `use` line that takes it
    /// (FEEDBACK19.md, Q-154; branch feedback19-fixes).
    fn defined_in(&self, uri: &str, full: &Path, name: &str) -> Option<check::Symbol> {
        let key = crate::modules::key(full);
        self.docs.get(uri)?.analysis.symbols.iter().find(|s| s.name == name && crate::modules::key(Path::new(&s.file)) == key).cloned()
    }

    /// A `.qwer` file's exported functions, as open in the editor or saved.
    fn exports_of(&self, full: &Path) -> Vec<crate::native::Export> {
        crate::native::parse(&self.text_of(&full.display().to_string())).exports
    }

    /// On a `use` line: the functions a `.qwer` file gives (those the line
    /// takes), or one of them with the name it has here; a `.qwe` file's
    /// path (branch use-editor).
    fn use_hover(&self, params: &J) -> Option<J> {
        let (u, full, taken) = self.use_here(params)?;
        let short = full.file_name().map_or(String::new(), |f| f.to_string_lossy().to_string());
        let (uri, _, _) = Self::position(params);
        let found = taken.as_ref().and_then(|(n, a)| Some((self.defined_in(&uri, &full, n)?, n != a, a)));
        let text = if !full.exists() {
            format!("`{}`: no such file", u.path)
        } else if let Some((s, other, alias)) = found {
            let called = if other { format!(", called `{}` here", alias) } else { String::new() };
            format!("```quillo\n{}\n```\n*From {}{}.*", s.detail, short, called)
        } else if let Some((name, alias)) = taken {
            let e = self.exports_of(&full).into_iter().find(|e| e.name == name)?;
            let called = if alias != name { format!(", called `{}` here", alias) } else { String::new() };
            let doc = if e.doc.is_empty() { String::new() } else { format!("{}\n\n", e.doc) };
            format!("```quillo\n{}\n```\n{}*From {}{}.*", check::native_signature(&crate::native::Export { name: alias, ..e }), doc, short, called)
        } else if crate::native::is_rust(&u.path) {
            let sigs: Vec<String> = self
                .exports_of(&full)
                .iter()
                .filter(|e| u.names.is_empty() || u.names.iter().any(|(n, _, _)| *n == e.name))
                .map(|e| match u.names.iter().find(|(n, a, _)| *n == e.name && a != n) {
                    Some((_, a, _)) => check::native_signature(&crate::native::Export { name: a.clone(), ..e.clone() }),
                    None => check::native_signature(e),
                })
                .collect();
            format!("`{}`: Rust, {}\n```quillo\n{}\n```", u.path, if u.names.is_empty() { "every function it exports" } else { "the functions taken" }, sigs.join("\n"))
        } else {
            format!("`{}`: run once, its public names this file's to use", u.path)
        };
        Some(json!({ "contents": { "kind": "markdown", "value": text } }))
    }

    /// On a `use` line: the file it names, or where a `.qwer` file defines
    /// a name the line takes (branch use-editor).
    fn use_definition(&self, params: &J) -> Option<J> {
        let (_, full, taken) = self.use_here(params)?;
        if !full.exists() {
            return None;
        }
        let file = full.display().to_string();
        let Some((name, _)) = taken else { return Some(self.location(&file, 0, 0, 0)) };
        let (uri, _, _) = Self::position(params);
        let line = match self.defined_in(&uri, &full, &name) {
            Some(s) => s.line,
            None => self.exports_of(&full).into_iter().find(|e| e.name == name)?.line,
        };
        let l = line.saturating_sub(1) as usize;
        let text = self.text_of(&file);
        let (a, b) = find_word(lines_of(&text).nth(l).unwrap_or(""), &name).unwrap_or((0, 0));
        Some(self.location(&file, l, a, b))
    }

    /// The program's files that `wanted` accepts, from its main file's folder.
    fn use_files(&self, uri: &str, wanted: &dyn Fn(&str) -> bool) -> Vec<String> {
        let base = use_base(&uri_to_path(uri));
        let here = uri_to_path(uri).canonicalize().ok();
        let mut files = Vec::new();
        let mut todo = vec![(base.clone(), 0)];
        while let Some((dir, depth)) = todo.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if p.is_dir() {
                    if depth < 4 && !name.starts_with('.') && name != "target" && name != "node_modules" {
                        todo.push((p, depth + 1));
                    }
                } else if wanted(&name) && p.canonicalize().ok() != here && files.len() < 500 {
                    files.push(p.strip_prefix(&base).unwrap_or(&p).to_string_lossy().replace('\\', "/"));
                }
            }
        }
        files.sort();
        files
    }

    /// Completions that put a file in place of what is typed from column `a`.
    fn file_items(&self, files: &[String], src: &str, line: usize, a: usize, col16: usize) -> Vec<J> {
        let range = json!({ "start": { "line": line, "character": utf16_col(src, a) }, "end": { "line": line, "character": col16 } });
        files.iter().map(|f| json!({ "label": f, "kind": 17, "filterText": f, "textEdit": { "range": range, "newText": f } })).collect()
    }

    /// The names a file gives, but for those `u` takes elsewhere than column `a`.
    fn names_of(&self, doc: &Doc, uri: &str, u: &UseLine, a: usize) -> Vec<J> {
        let base = use_base(&uri_to_path(uri));
        let full = base.join(crate::modules::resolve_use(&base, &uri_to_path(uri), &u.path, u.implied));
        // A `.qwe` file: its public names, of those not yet taken (FEEDBACK19.md,
        // Q-154; branch feedback19-fixes).
        if full.extension().is_some_and(|e| e == "qwe") {
            let key = crate::modules::key(&full);
            let of = |s: &&check::Symbol| s.kind != SymbolKind::Route && crate::modules::key(Path::new(&s.file)) == key;
            let mut symbols: Vec<&check::Symbol> = doc.analysis.symbols.iter().filter(of).collect();
            // A file the program does not take yet: a new `import x.qwe use ` line does not
            // parse until a name follows, so the file is read on its own (branch
            // runtime-coverage).
            let alone;
            if symbols.is_empty() {
                let name = full.display().to_string();
                alone = check::check_source_opts(&self.text_of(&name), &name, full.parent().unwrap_or(Path::new(".")), secure_of(&full, self.opts));
                symbols = alone.symbols.iter().filter(of).collect();
            }
            return symbols
                .into_iter()
                .filter(|s| crate::privacy::private_name(&s.name).is_none() && !u.names.iter().any(|(n, _, c)| *n == s.name && *c != a))
                .map(|s| json!({ "label": s.name, "kind": 3, "detail": s.detail }))
                .collect();
        }
        self.exports_of(&full)
            .iter()
            .filter(|e| !u.names.iter().any(|(n, _, c)| *n == e.name && *c != a))
            .map(|e| json!({ "label": e.name, "kind": 3, "detail": check::native_signature(e), "documentation": e.doc }))
            .collect()
    }

    /// On a line that starts with the file: the file, then `use`, then the names that
    /// file gives, which is why it comes first (FEEDBACK19.md, Q-156; branch
    /// feedback19-fixes). Nothing to say when the line is something else.
    fn import_completion(&self, doc: &Doc, uri: &str, line: usize, col16: usize) -> Option<J> {
        let lines: Vec<&str> = lines_of(&doc.text).collect();
        let src = *lines.get(line)?;
        let chars: Vec<char> = src.chars().collect();
        let col = char_col(src, col16).min(chars.len());
        let mut a = col;
        while a > 0 && (chars[a - 1].is_alphanumeric() || "-._~%/\\".contains(chars[a - 1])) {
            a -= 1;
        }
        let before: String = chars[..a].iter().collect();
        let words: Vec<&str> = before.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
        let first = *words.first()?;
        let browser = first != "import";
        let word = |label: &str| json!({ "label": label, "kind": 14 });
        if first == "use" && use_line(lines.get(line.checked_sub(1)?)?).is_none_or(|u| !u.open) {
            return None;
        }
        if first != "use" && !words.contains(&"use") {
            let starts = crate::parser::IMPORT_WORDS.contains(&first) && (words.len() == 1 || crate::parser::import_line(&before));
            if !starts {
                return None;
            }
            // Where the file goes: at the start, after `module`, or inside its quotes.
            if words.len() == 1 || (browser && words.len() == 2 && words[1] == "module") || before.matches('"').count() % 2 == 1 {
                let mut items = Vec::new();
                if browser && words.len() == 1 {
                    items.push(word("module"));
                }
                let ours = |n: &str| if browser { n.ends_with(".js") || n.ends_with(".mjs") } else { n.ends_with(".qwe") || crate::native::is_rust(&n) };
                // What `public/` holds is served from the site's root.
                let files: Vec<String> = self.use_files(uri, &ours).iter().map(|f| f.strip_prefix("public/").map_or(f.clone(), |r| format!("/{}", r))).collect();
                items.extend(self.file_items(&files, src, line, a, col16));
                return Some(json!(items));
            }
            return Some(json!([word("use")]));
        }
        let prev = *words.last()?;
        if prev == "as" {
            return Some(json!([]));
        }
        if prev == "*" {
            return Some(json!([word("as")]));
        }
        let (text, at) = use_text(&lines, line, a)?;
        let u = use_line(&text)?;
        let mut items = if prev == "use" { vec![word("*")] } else { Vec::new() };
        if crate::ast::is_script(&u.path) {
            items.push(word("default"));
        } else {
            items.extend(self.names_of(doc, uri, &u, at));
        }
        Some(json!(items))
    }

    /// On a `use` line: the program's files where a path goes, and a
    /// `.qwer` file's functions where names go (branch use-editor).
    fn use_completion(&self, doc: &Doc, uri: &str, line: usize, col16: usize) -> Option<J> {
        if let Some(items) = self.import_completion(doc, uri, line, col16) {
            return Some(items);
        }
        let src = lines_of(&doc.text).nth(line)?;
        let chars: Vec<char> = src.chars().collect();
        let col = char_col(src, col16).min(chars.len());
        let before: String = chars[..col].iter().collect();
        let words: Vec<&str> = before.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
        if words.first() != Some(&"use") || !before.trim_start()[3..].starts_with(char::is_whitespace) {
            return None;
        }
        let mut a = col;
        while a > 0 && (chars[a - 1].is_alphanumeric() || "-._~%/\\".contains(chars[a - 1])) {
            a -= 1;
        }
        let typed = a < col;
        // The word before the one being typed.
        let prev = words.get(words.len() - 1 - typed as usize).copied().unwrap_or("");
        let quoted = a > 0 && chars[a - 1] == '"';
        let from_at = words.iter().position(|w| *w == "from");
        let names = from_at.is_some_and(|f| f > 1 && words[1] != "*");
        if prev == "*" {
            return Some(json!([{ "label": "as", "kind": 14 }, { "label": "from", "kind": 14 }]));
        }
        if prev == "as" {
            return Some(json!([]));
        }
        // What `with` takes for a browser library, then `from` (branch library-hints).
        if words.contains(&"with") && from_at.is_none() {
            let head: String = chars[..a].iter().collect();
            let head = head.trim_end();
            if head.ends_with("with") || head.ends_with(',') {
                return Some(json!([{ "label": "module", "kind": 14 }, { "label": "preload", "kind": 14 }, { "label": "preconnect", "kind": 14 }]));
            }
            if matches!(prev, "module" | "preload" | "preconnect") {
                return Some(json!([{ "label": "from", "kind": 14 }]));
            }
        }
        let path_here = quoted || prev == "from" || (prev == "use" && !src[before.len()..].contains(" from "));
        if !path_here {
            // A name: the functions of the file after `from`, not yet taken.
            // With no name yet, the line is not a `use` of names: its file is read alone.
            let from = &src[src.find(" from ")?..];
            let ours = |u: &UseLine| !u.names.is_empty() && !crate::ast::is_script(&u.path);
            let u = use_line(src).filter(ours).or_else(|| use_line(&format!("use x{}", from)).filter(ours))?;
            return Some(json!(self.names_of(doc, uri, &u, a)));
        }
        let files = self.use_files(uri, &|name: &str| crate::native::is_rust(&name) || !names && name.ends_with(".qwe"));
        Some(json!(self.file_items(&files, src, line, a, col16)))
    }

    /// What a name called here is: its signature, its parameters' names where
    /// the signature has none, and a line about it: a builtin's from
    /// `builtin_docs`, a function's from the comment above it (branch
    /// signature-help).
    fn callee(&self, doc: &Doc, uri: &str, name: &str) -> Option<(String, Vec<String>, String)> {
        let file = uri_to_path(uri).display().to_string();
        let mine = doc.analysis.symbols.iter().filter(|s| {
            let private = crate::privacy::private_name(&s.name);
            matches!(s.kind, SymbolKind::Function | SymbolKind::ServerFn | SymbolKind::View | SymbolKind::Component)
                && (s.name == name || private == Some(name))
                && (private.is_none() || s.file == file)
        });
        let taken = doc.analysis.taken.iter().find(|(f, s)| *f == file && s.name == name).map(|(_, s)| s);
        if let Some(s) = taken.or_else(|| mine.min_by_key(|s| s.file != file)) {
            let text = self.text_of(&s.file);
            let (sig, about) = s.detail.split_once("\n\n").unwrap_or((&s.detail, ""));
            if !crate::native::is_rust(&s.file) {
                return Some((sig.to_string(), Vec::new(), comment_above(&text, s.line)));
            }
            let export = crate::native::parse(&text).exports.into_iter().find(|e| e.line == s.line);
            let names = export.map(|e| e.params.into_iter().map(|(n, _)| n).collect()).unwrap_or_default();
            return Some((sig.to_string(), names, about.to_string()));
        }
        let (_, sig) = check::builtin_signatures().into_iter().find(|(n, _)| n == name)?;
        let d = builtin_doc(name);
        let names = d.map_or(Vec::new(), |d| d.1.split(", ").filter(|n| !n.is_empty()).map(String::from).collect());
        Some((sig, names, d.map_or(String::new(), |d| d.2.to_string())))
    }

    /// In a call: its signature with the argument the cursor is at, and a
    /// line about it (branch signature-help).
    fn signature_help(&self, params: &J) -> J {
        let (uri, line, col) = Self::position(params);
        if !uri.ends_with(".qwe") {
            return J::Null;
        }
        let Some(doc) = self.docs.get(&uri) else { return J::Null };
        let at = byte_offset(&doc.text, line, col);
        let Some((name, arg)) = call_at(&doc.text[..at]) else { return J::Null };
        let Some((sig, names, about)) = self.callee(doc, &uri, &name) else { return J::Null };
        let Some((head, types, tail)) = split_signature(&sig) else { return J::Null };
        let mut label = format!("{}(", head);
        let mut parameters = Vec::new();
        for (i, p) in types.iter().enumerate() {
            if i > 0 {
                label.push_str(", ");
            }
            let a = label.encode_utf16().count();
            match (names.get(i), p.strip_prefix("...")) {
                (Some(n), Some(t)) => label.push_str(&format!("...{}: {}", n, t)),
                (Some(n), None) => label.push_str(&format!("{}: {}", n, p)),
                _ => label.push_str(p),
            }
            parameters.push(json!({ "label": [a, label.encode_utf16().count()] }));
        }
        label.push(')');
        label.push_str(tail);
        // Every argument past a `...` parameter is that parameter's.
        let active = if types.last().is_some_and(|p| p.starts_with("...")) { arg.min(types.len() - 1) } else { arg };
        let mut one = json!({ "label": label, "parameters": parameters, "activeParameter": active });
        if !about.is_empty() {
            one["documentation"] = json!({ "kind": "markdown", "value": about });
        }
        json!({ "signatures": [one], "activeSignature": 0, "activeParameter": active })
    }

    fn definition(&self, params: &J) -> J {
        if let Some(found) = self.use_definition(params) {
            return found;
        }
        if let Some(found) = self.class_definition(params) {
            return found;
        }
        let Some((_, r)) = self.reference_at(params) else { return J::Null };
        let Some((file, line)) = r.def else { return J::Null };
        let (uri, _, _) = Self::position(params);
        let text = if uri_to_path(&uri).display().to_string() == file {
            self.docs.get(&uri).map(|d| d.text.clone()).unwrap_or_default()
        } else {
            crate::error::read_text(&file).unwrap_or_default()
        };
        let l = line.saturating_sub(1) as usize;
        let src = lines_of(&text).nth(l).unwrap_or("");
        // A `.qwer` function taken under another name (`use brightness as bright`)
        // is found by its own (branch use-editor).
        let own = || {
            let at = src.find("fn ")? + 3;
            find_word(src, &src[at..].chars().take_while(|c| is_word(*c)).collect::<String>())
        };
        let (a, b) = find_name(src, crate::privacy::private_name(&r.name).unwrap_or(&r.name)).or_else(own).unwrap_or((0, 0));
        json!({
            "uri": path_to_uri(&file),
            "range": {
                "start": { "line": l, "character": utf16_col(src, a) },
                "end": { "line": l, "character": utf16_col(src, b) }
            }
        })
    }

    /// A class in markup (`<span.chip>`, `class="chip"`): the rules the
    /// program's style sheets have for it (branch class-links).
    fn class_definition(&self, params: &J) -> Option<J> {
        let (uri, line, col) = Self::position(params);
        if !uri.ends_with(".qwe") {
            return None;
        }
        let doc = self.docs.get(&uri)?;
        let (class, _) = class_at(lines_of(&doc.text).nth(line)?, col)?;
        let found: Vec<J> = self.rule_spans(&doc.analysis, &class).into_iter().map(|(f, l, a, b)| self.location(&f, l, a, b)).collect();
        (!found.is_empty()).then(|| json!(found))
    }

    /// The text of a file: as open in the editor, else as saved.
    fn text_of(&self, file: &str) -> String {
        match self.docs.iter().find(|(u, _)| uri_to_path(u).display().to_string() == file) {
            Some((_, d)) => d.text.clone(),
            None => crate::error::read_text(file).unwrap_or_default(),
        }
    }

    /// A location from character columns on a line (from 0).
    fn location(&self, file: &str, line: usize, a: usize, b: usize) -> J {
        let text = self.text_of(file);
        let src = lines_of(&text).nth(line).unwrap_or("");
        json!({ "uri": path_to_uri(file), "range": {
            "start": { "line": line, "character": utf16_col(src, a) },
            "end": { "line": line, "character": utf16_col(src, b) }
        } })
    }

    /// The class at a position, in markup or in a rule (in a `.css` file
    /// or in a sheet in a `.qwe` file), and the characters it spans.
    fn class_here(&self, params: &J) -> Option<(String, usize, usize)> {
        let (uri, line, col) = Self::position(params);
        let doc = self.docs.get(&uri)?;
        let src = lines_of(&doc.text).nth(line)?;
        let chars: Vec<char> = src.chars().collect();
        let col = char_col(src, col).min(chars.len());
        let (mut a, mut b) = (col, col);
        while a > 0 && is_class_char(chars[a - 1]) {
            a -= 1;
        }
        while b < chars.len() && is_class_char(chars[b]) {
            b += 1;
        }
        if a == b {
            return None;
        }
        let class: String = chars[a..b].iter().collect();
        let dot = a > 0 && chars[a - 1] == '.';
        let here = uri_to_path(&uri).display().to_string();
        let found = if uri.ends_with(".css") {
            dot
        } else if uri.ends_with(".qwe") {
            before_class(&chars[..a])
                || (dot && doc.analysis.classes.iter().any(|(n, f, l)| *n == class && *f == here && *l as usize == line + 1))
        } else {
            false
        };
        found.then_some((class, a, b))
    }

    /// The program a document is part of: a `.qwe` file's own; for a CSS
    /// file, that of an open `.qwe` file whose sheets include it, else the
    /// `main.qwe` in the folder above its `public/`.
    fn with_program<R>(&self, uri: &str, f: impl FnOnce(&Analysis) -> R) -> Option<R> {
        if !uri.ends_with(".css") {
            return self.docs.get(uri).map(|d| f(&d.analysis));
        }
        let path = uri_to_path(uri);
        let file = path.display().to_string();
        if let Some(d) = self.docs.values().find(|d| d.analysis.classes.iter().any(|(_, f, _)| *f == file)) {
            return Some(f(&d.analysis));
        }
        let base = path.ancestors().find(|a| a.file_name().is_some_and(|n| n == "public"))?.parent()?;
        let main = base.join("main.qwe");
        if !main.exists() {
            return None;
        }
        let open: HashMap<PathBuf, String> = self.docs.iter().map(|(u, d)| (uri_to_path(u), d.text.clone())).collect();
        Some(f(&check::check_file_opts(&main, open, secure_of(&main, self.opts))))
    }

    /// Every `.class` in the rules for it: file, line (from 0) and the
    /// name's characters. A CSS file is read as it is now, open or saved.
    fn rule_spans(&self, a: &Analysis, class: &str) -> Vec<(String, usize, usize, usize)> {
        let mut lines: Vec<(String, usize)> = Vec::new();
        let mut sheets: Vec<&String> = Vec::new();
        for (name, file, line) in &a.classes {
            if file.ends_with(".css") {
                if !sheets.contains(&file) {
                    sheets.push(file);
                }
            } else if name == class {
                lines.push((file.clone(), line.saturating_sub(1) as usize));
            }
        }
        for file in sheets {
            for (name, k) in crate::styles::classes_in(&self.text_of(file)) {
                if name == class {
                    lines.push((file.clone(), k as usize));
                }
            }
        }
        lines.dedup();
        let mut out = Vec::new();
        let mut texts: HashMap<String, String> = HashMap::new();
        for (file, l) in lines {
            let text = texts.entry(file.clone()).or_insert_with(|| self.text_of(&file));
            let src = lines_of(&text).nth(l).unwrap_or("");
            let mut from = 0;
            let chars: Vec<char> = src.chars().collect();
            while let Some((x, y)) = find_class(&chars[from..].iter().collect::<String>(), class) {
                if !out.contains(&(file.clone(), l, from + x, from + y)) {
                    out.push((file.clone(), l, from + x, from + y));
                }
                from += y;
            }
        }
        out
    }

    /// Where the program's markup writes `class`, as written.
    fn use_spans(&self, a: &Analysis, class: &str) -> Vec<(String, usize, usize, usize)> {
        let mut out = Vec::new();
        for file in &a.files {
            for (l, src) in lines_of(&self.text_of(file)).enumerate() {
                let chars: Vec<char> = src.chars().collect();
                let mut i = 0;
                while i < chars.len() {
                    if !is_class_char(chars[i]) || (i > 0 && is_class_char(chars[i - 1])) {
                        i += 1;
                        continue;
                    }
                    let mut j = i;
                    while j < chars.len() && is_class_char(chars[j]) {
                        j += 1;
                    }
                    if chars[i..j].iter().copied().eq(class.chars()) && before_class(&chars[..i]) {
                        out.push((file.clone(), l, i, j));
                    }
                    i = j;
                }
            }
        }
        out
    }

    /// A class: its rules, as CSS (branch class-tools).
    fn class_hover(&self, params: &J) -> Option<J> {
        let (uri, line, _) = Self::position(params);
        let (class, a, b) = self.class_here(params)?;
        let rules = self.with_program(&uri, |p| self.rule_spans(p, &class))?;
        let mut shown: Vec<(String, usize)> = rules.iter().map(|(f, l, _, _)| (f.clone(), *l)).collect();
        shown.dedup();
        let mut value = if shown.is_empty() {
            format!("`.{}`: no style sheet of the program has a rule for it", class)
        } else {
            format!("`.{}`: {} rule{}", class, shown.len(), if shown.len() == 1 { "" } else { "s" })
        };
        for (file, l) in shown.iter().take(5) {
            let text = self.text_of(file);
            // The rule, to the `}` that ends it.
            let mut rule = Vec::new();
            let mut depth = 0i32;
            for src in lines_of(&text).skip(*l).take(12) {
                rule.push(src);
                depth += src.matches('{').count() as i32 - src.matches('}').count() as i32;
                if depth <= 0 && src.contains('}') {
                    break;
                }
            }
            let short = Path::new(file).file_name().map_or(file.clone(), |f| f.to_string_lossy().into_owned());
            value.push_str(&format!("\n\n{}:{}\n```css\n{}\n```", short, l + 1, rule.join("\n")));
        }
        if shown.len() > 5 {
            value.push_str(&format!("\n\n… and {} more", shown.len() - 5));
        }
        let src = lines_of(&self.docs.get(&uri)?.text).nth(line).unwrap_or("").to_string();
        Some(json!({
            "contents": { "kind": "markdown", "value": value },
            "range": { "start": { "line": line, "character": utf16_col(&src, a) }, "end": { "line": line, "character": utf16_col(&src, b) } }
        }))
    }

    /// A class's rules (when asked for) and everywhere markup writes it
    /// (branch class-tools).
    fn class_references(&self, params: &J) -> J {
        let (uri, _, _) = Self::position(params);
        let Some((class, _, _)) = self.class_here(params) else { return json!([]) };
        let rules = params["context"]["includeDeclaration"].as_bool().unwrap_or(true);
        let spans = self.with_program(&uri, |p| {
            let mut all = if rules { self.rule_spans(p, &class) } else { Vec::new() };
            all.extend(self.use_spans(p, &class));
            all
        });
        json!(spans.unwrap_or_default().into_iter().map(|(f, l, a, b)| self.location(&f, l, a, b)).collect::<Vec<_>>())
    }

    fn prepare_rename(&self, params: &J) -> J {
        let (uri, line, _) = Self::position(params);
        let Some((class, a, b)) = self.class_here(params) else { return J::Null };
        let src = self.docs.get(&uri).and_then(|d| lines_of(&d.text).nth(line)).unwrap_or("").to_string();
        json!({
            "range": { "start": { "line": line, "character": utf16_col(&src, a) }, "end": { "line": line, "character": utf16_col(&src, b) } },
            "placeholder": class
        })
    }

    /// A class renamed in its rules and in the markup that writes it as
    /// written; one put together (`card-${size}`) is left as it is (branch
    /// class-tools).
    fn rename(&self, params: &J) -> Result<J, String> {
        let (uri, _, _) = Self::position(params);
        let Some((class, _, _)) = self.class_here(params) else { return Err("only a class can be renamed here".into()) };
        let name = params["newName"].as_str().unwrap_or("").trim().trim_start_matches('.');
        if !name.chars().all(is_class_char) || !name.trim_start_matches('-').starts_with(|c: char| c.is_alphabetic() || c == '_') {
            return Err(format!("`{}` is not a class name", name));
        }
        let spans = self
            .with_program(&uri, |p| {
                let mut all = self.rule_spans(p, &class);
                all.extend(self.use_spans(p, &class));
                all
            })
            .unwrap_or_default();
        let mut changes: serde_json::Map<String, J> = serde_json::Map::new();
        for (f, l, a, b) in spans {
            let mut loc = self.location(&f, l, a, b);
            let edits = changes.entry(loc["uri"].as_str().unwrap_or("").to_string()).or_insert_with(|| json!([]));
            edits.as_array_mut().unwrap().push(json!({ "range": loc["range"].take(), "newText": name }));
        }
        Ok(json!({ "changes": changes }))
    }

    fn completion(&self, params: &J) -> J {
        let (uri, line, col) = Self::position(params);
        // Rust or CSS: Quillo's names would only be in the way.
        if !uri.ends_with(".qwe") {
            return json!([]);
        }
        let Some(doc) = self.docs.get(&uri) else { return json!([]) };
        if let Some(items) = self.use_completion(doc, &uri, line, col) {
            return items;
        }
        if let Some(items) = Self::class_completion(doc, line, col) {
            return items;
        }
        if let Some(items) = Self::markup_completion(doc, params, line, col) {
            return items;
        }
        let src = lines_of(&doc.text).nth(line).unwrap_or("");
        let before: String = src.chars().take(char_col(src, col)).collect();
        let mut items = Vec::new();
        // Inside `js(` / `js_new(` first argument: browser globals and imported `client` libraries.
        let trimmed = before.trim_end_matches(is_word);
        let word_prefix = &before[trimmed.len()..];
        let call_head = trimmed.trim_end_matches([' ', '\t']);
        let is_js_call = ["js(", "js_new("].iter().any(|p| {
            call_head.strip_suffix(p).is_some_and(|rest| !rest.ends_with(is_word))
        });
        if is_js_call {
            let mut seen = std::collections::HashSet::new();
            for l in lines_of(&doc.text) {
                if let Some(u) = use_line(l).filter(|u| crate::ast::is_script(&u.path)) {
                    for (_, name, _) in u.names {
                        if name != "*" && name.to_ascii_lowercase().starts_with(&word_prefix.to_ascii_lowercase()) && seen.insert(name.clone()) {
                            items.push(json!({ "label": name, "kind": 6, "detail": format!("JavaScript, in the browser: {}", u.path), "sortText": format!("0{:04}", items.len()) }));
                        }
                    }
                }
            }
            for s in &doc.analysis.symbols {
                if s.detail.contains("(JavaScript, in the browser:") && s.name.to_ascii_lowercase().starts_with(&word_prefix.to_ascii_lowercase()) && seen.insert(s.name.clone()) {
                    items.push(json!({ "label": s.name, "kind": 6, "detail": s.detail, "sortText": format!("0{:04}", items.len()) }));
                }
            }
            for &g in check::BROWSER_GLOBALS {
                if g.to_ascii_lowercase().starts_with(&word_prefix.to_ascii_lowercase()) && seen.insert(g.to_string()) {
                    items.push(json!({ "label": g, "kind": 6, "detail": "browser global", "sortText": format!("1{:04}", items.len()) }));
                }
            }
            return json!(items);
        }
        // After `document.`, `URL.`, a chain of them (`document.body.style.`) or a `let` that
        // holds one of the page's values: its members, by the table of the browser's interfaces,
        // its own before those from above (FEEDBACK124.md, step 3; branch feedback123-130).
        if let Some(chain) = trimmed.strip_suffix('.') {
            let chars: Vec<char> = chain.chars().collect();
            let file = uri_to_path(&uri).display().to_string();
            if let Some(page) = chain_before(&chars).and_then(|parts| Self::page_value(doc, &file, line, &parts)) {
                let members = check::page_members(page);
                return json!(members
                    .iter()
                    .enumerate()
                    .map(|(n, m)| {
                        let kind = match m.kind {
                            check::PageMemberKind::Method => 2,
                            check::PageMemberKind::Property => 10,
                            check::PageMemberKind::Constant => 21,
                            check::PageMemberKind::Class => 7,
                        };
                        json!({ "label": m.name, "kind": kind, "detail": m.detail, "sortText": format!("{:04}", n) })
                    })
                    .collect::<Vec<_>>());
            }
        }
        // After `db.`, `udp.` or any module's name: its functions.
        if let Some(prefix) = trimmed.strip_suffix('.') {
            let module: String = prefix.chars().rev().take_while(|c| is_word(*c)).collect::<Vec<_>>().into_iter().rev().collect();
            for (name, sig) in check::builtin_signatures() {
                if let Some(f) = name.strip_prefix(&format!("{}.", module)) {
                    items.push(json!({ "label": f, "kind": 3, "detail": sig, "documentation": builtin_doc(&name).map(|d| d.2) }));
                }
            }
            if !items.is_empty() {
                return json!(items);
            }
        }
        // `fn `, `server fn `, `service `: the tag of a tool, there only, as `mcp` is a name
        // elsewhere (FEEDBACK56.md, Q-853; branch feedback56).
        let head = before.trim_start();
        let head = head.strip_prefix("public ").map_or(head, str::trim_start);
        let lead = head.trim_end_matches(is_word);
        let words: Vec<&str> = lead.split_whitespace().collect();
        if lead.ends_with([' ', '\t']) && matches!(words[..], ["fn"] | ["server", "fn"] | ["service"]) && "mcp".starts_with(&head[lead.len()..]) {
            items.push(json!({ "label": "mcp", "kind": 14, "detail": "a tool, for AI clients (MCP)", "documentation": MCP_DOC, "sortText": "0" }));
        }
        // `route `, `routes `: the tag of a page kept for offline (FEEDBACK67.md, B.2; branch pwa),
        // and of a GET whose write is meant, each after the other too (FEEDBACK70.md, Q-965;
        // branch security).
        if lead.ends_with([' ', '\t']) && matches!(words[..], ["route" | "routes"] | ["route" | "routes", "writes"]) && "offline".starts_with(&head[lead.len()..]) {
            items.push(json!({ "label": "offline", "kind": 14, "detail": "a page kept for when there is no network", "documentation": OFFLINE_DOC, "sortText": "0" }));
        }
        if lead.ends_with([' ', '\t']) && matches!(words[..], ["route" | "routes"] | ["route" | "routes", "offline"]) && "writes".starts_with(&head[lead.len()..]) {
            items.push(json!({ "label": "writes", "kind": 14, "detail": "a GET whose write is meant", "documentation": WRITES_DOC, "sortText": "0" }));
        }
        let file = uri_to_path(&uri).display().to_string();
        let mut seen = std::collections::HashSet::new();
        // What is in scope here (parameters, `let`s, state), nearest first and
        // above other names; a `let` hides an outer one of its name (branch
        // signature-help).
        let (_, depths) = read_open(&doc.text);
        let mut here: Vec<&check::Local> = doc.analysis.locals.iter().filter(|l| l.file == file && in_scope(l, line, &depths)).collect();
        here.sort_by(|a, b| b.line.cmp(&a.line).then_with(|| a.name.cmp(&b.name)));
        for l in here {
            if seen.insert(l.name.clone()) {
                items.push(json!({ "label": l.name, "kind": 6, "detail": l.detail, "sortText": format!("0{:04}", items.len()) }));
            }
        }
        let taken = doc.analysis.taken.iter().filter(|(f, _)| *f == file).map(|(_, s)| s);
        // What this file took only `as` another name (`use price as p`): offered as `p`, by the
        // taken list, and not by the other file's name, which this file does not have; the check
        // says which from the file's parsed `use`s (FEEDBACK45.md, Q-523, found in review; branch
        // feedback86-89).
        let only_as: std::collections::HashSet<&str> = doc.analysis.taken_only_as.iter().filter(|(f, _)| *f == file).map(|(_, n)| n.as_str()).collect();
        for s in taken.chain(&doc.analysis.symbols) {
            // Another file's private names are not this file's to use (branch public-private).
            if crate::privacy::private_name(&s.name).is_some() && s.file != file {
                continue;
            }
            if s.file != file && only_as.contains(s.name.as_str()) {
                continue;
            }
            if !matches!(s.kind, SymbolKind::Route | SymbolKind::TestFn) && seen.insert(s.name.clone()) {
                let kind = match s.kind {
                    SymbolKind::Variable => 6,
                    SymbolKind::View | SymbolKind::Component => 7,
                    _ => 3,
                };
                items.push(json!({ "label": s.name, "kind": kind, "detail": s.detail }));
            }
        }
        for (name, sig) in check::builtin_signatures() {
            if !name.contains('.') && seen.insert(name.clone()) {
                items.push(json!({ "label": name, "kind": 3, "detail": sig, "documentation": builtin_doc(&name).map(|d| d.2) }));
            }
        }
        for m in check::MODULES {
            if seen.insert(m.to_string()) {
                items.push(json!({ "label": m, "kind": 9, "detail": format!("module {}", m) }));
            }
        }
        for k in KEYWORDS {
            items.push(json!({ "label": k, "kind": 14 }));
        }
        // Names too, so only where a line starts (FEEDBACK19.md, Q-156; branch feedback19-fixes).
        if before.trim_start().chars().all(is_word) {
            items.extend(crate::parser::IMPORT_WORDS.iter().map(|k| json!({ "label": k, "kind": 14 })));
        }
        for t in TYPES {
            if seen.insert(t.to_string()) {
                items.push(json!({ "label": t, "kind": 25, "detail": "type" }));
            }
        }
        if before.trim_start().starts_with("route") {
            for m in METHODS {
                items.push(json!({ "label": m, "kind": 14, "detail": "HTTP method" }));
            }
        }
        if before.contains(" with ") {
            for e in crate::ast::EFFECTS {
                items.push(json!({ "label": e, "kind": 14, "detail": "effect" }));
            }
            // Each database the file declares (FEEDBACK43.md, Q-496; branch feedback43-drivers).
            for n in lines_of(&doc.text).filter_map(database_declared) {
                items.push(json!({ "label": format!("db.{}", n), "kind": 14, "detail": "one database" }));
            }
        }
        json!(items)
    }

    /// After `<span.` or in `class="...`: the classes the program's style
    /// sheets have rules for (branch class-links).
    fn class_completion(doc: &Doc, line: usize, col: usize) -> Option<J> {
        let src = lines_of(&doc.text).nth(line)?;
        let chars: Vec<char> = src.chars().collect();
        let col = char_col(src, col).min(chars.len());
        let mut a = col;
        while a > 0 && is_class_char(chars[a - 1]) {
            a -= 1;
        }
        if !before_class(&chars[..a]) {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        let items: Vec<J> = doc
            .analysis
            .classes
            .iter()
            .filter(|(name, _, _)| seen.insert(name.clone()))
            .map(|(name, file, l)| {
                let short = Path::new(file).file_name().map_or(file.clone(), |f| f.to_string_lossy().into_owned());
                json!({ "label": name, "kind": 7, "detail": format!("{}:{}", short, l) })
            })
            .collect();
        Some(json!(items))
    }

    /// After `</`: the end tag of the element open there. After a `<` that
    /// starts markup: the program's views and components, and HTML's
    /// elements (branch editor-end-tags).
    fn markup_completion(doc: &Doc, params: &J, line: usize, col: usize) -> Option<J> {
        let at = byte_offset(&doc.text, line, col);
        let head = &doc.text[..at];
        let partial = head.len() - head.trim_end_matches(|c: char| c.is_alphanumeric() || c == '-' || c == '_').len();
        let head = &head[..head.len() - partial];
        let typed = doc.text[at - partial..at].encode_utf16().count();
        let range = json!({ "start": { "line": line, "character": col - typed }, "end": { "line": line, "character": col } });
        if let Some(rest) = head.strip_suffix("</") {
            let Some(open) = crate::parser::open_tags_at_end(rest) else { return Some(json!([])) };
            let o = open.last()?;
            let text = if doc.text[at..].starts_with('>') { o.tag.clone() } else { format!("{}>", o.tag) };
            return Some(json!([{
                "label": format!("</{}>", o.tag),
                "kind": 10,
                "detail": format!("ends <{}> from line {}", o.tag, o.line),
                "filterText": o.tag,
                "preselect": true,
                "textEdit": { "range": range, "newText": text },
            }]));
        }
        // `/` is division or a comment anywhere else.
        if params["context"]["triggerCharacter"].as_str() == Some("/") {
            return Some(json!([]));
        }
        let rest = head.strip_suffix('<')?;
        // `a < b`, `xs[i] <`: a comparison.
        if rest.trim_end().ends_with(|c: char| is_word(c) || c == ')' || c == ']' || c == '<') {
            return None;
        }
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let file = uri_to_path(params["textDocument"]["uri"].as_str().unwrap_or("")).display().to_string();
        let taken = doc.analysis.taken.iter().filter(|(f, _)| *f == file).map(|(_, s)| s);
        for s in taken.chain(&doc.analysis.symbols) {
            // Another file's private views are not this file's (branch public-private-editor).
            let theirs = crate::privacy::private_name(&s.name).is_some() && s.file != file;
            if matches!(s.kind, SymbolKind::View | SymbolKind::Component) && !theirs && seen.insert(s.name.clone()) {
                items.push(json!({ "label": s.name, "kind": 7, "detail": s.detail, "sortText": format!("0{}", s.name) }));
            }
        }
        for t in HTML_TAGS {
            items.push(json!({ "label": t, "kind": 10, "detail": "HTML element", "sortText": format!("1{}", t) }));
        }
        Some(json!(items))
    }

    /// `quillo/closeTag`, asked by the editor as `>` or `</` is typed: what
    /// to put at the cursor. After the `>` of a start tag whose element has
    /// no end tag yet, that end tag after the cursor (a snippet,
    /// `$0</li>`); after `</`, the name of the element open there and `>`;
    /// else null (branch editor-end-tags).
    fn close_tag(&self, params: &J) -> J {
        let (uri, line, col) = Self::position(params);
        let Some(doc) = self.docs.get(&uri) else { return J::Null };
        if !uri.ends_with(".qwe") {
            return J::Null;
        }
        let at = byte_offset(&doc.text, line, col);
        let (head, after) = doc.text.split_at(at);
        if let Some(rest) = head.strip_suffix("</") {
            let Some(o) = crate::parser::open_tags_at_end(rest).and_then(|mut o| o.pop()) else { return J::Null };
            return json!(if after.starts_with('>') { o.tag } else { format!("{}>", o.tag) });
        }
        if !head.ends_with('>') {
            return J::Null;
        }
        // A `>` typed again in a start tag that has its end tag already.
        if crate::parser::Parser::new(&doc.text).parse_program().is_ok() {
            return J::Null;
        }
        let Some(o) = crate::parser::open_tags_at_end(head).and_then(|mut o| o.pop()) else { return J::Null };
        if o.end != head.chars().count() || after.trim_start().starts_with(&format!("</{}>", o.tag)) {
            return J::Null;
        }
        json!(format!("$0</{}>", o.tag))
    }

    /// Quick fixes: the change a syntax error comes with, such as the end
    /// tag an element is missing (branch editor-end-tags).
    fn code_actions(&self, params: &J) -> J {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(doc) = self.docs.get(uri) else { return json!([]) };
        if !uri.ends_with(".qwe") {
            return json!([]);
        }
        let Err(e) = crate::parser::Parser::new(&doc.text).parse_program() else { return json!([]) };
        let Some(fix) = e.fix else { return json!([]) };
        let l = e.line.saturating_sub(1) as u64;
        let (first, last) = (params["range"]["start"]["line"].as_u64().unwrap_or(0), params["range"]["end"]["line"].as_u64().unwrap_or(0));
        let diags: Vec<J> = params["context"]["diagnostics"]
            .as_array()
            .map(|d| d.iter().filter(|d| d["source"] == "quillo" && d["range"]["start"]["line"].as_u64() == Some(l)).cloned().collect())
            .unwrap_or_default();
        if diags.is_empty() && !(first..=last).contains(&l) {
            return json!([]);
        }
        let fl = fix.line.saturating_sub(1) as usize;
        let src = lines_of(&doc.text).nth(fl).unwrap_or("");
        let range = json!({
            "start": { "line": fl, "character": utf16_col(src, fix.col as usize) },
            "end": { "line": fl, "character": utf16_col(src, (fix.col + fix.len) as usize) }
        });
        json!([{
            "title": fix.title,
            "kind": "quickfix",
            "isPreferred": true,
            "diagnostics": diags,
            "edit": { "changes": { uri: [{ "range": range, "newText": fix.text }] } },
        }])
    }

    fn document_symbols(&self, params: &J) -> J {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(doc) = self.docs.get(uri) else { return json!([]) };
        let file = uri_to_path(uri).display().to_string();
        let lines: Vec<&str> = lines_of(&doc.text).collect();
        let out: Vec<J> = doc
            .analysis
            .symbols
            .iter()
            .filter(|s| s.file == file)
            .map(|s| {
                let l = s.line.saturating_sub(1) as usize;
                let src = lines.get(l).copied().unwrap_or("");
                let (a, b) = find_name(src, crate::privacy::private_name(&s.name).unwrap_or(&s.name)).unwrap_or((0, src.chars().count()));
                let full = json!({ "start": { "line": l, "character": 0 }, "end": { "line": l, "character": utf16_col(src, src.chars().count()) } });
                let sel = json!({ "start": { "line": l, "character": utf16_col(src, a) }, "end": { "line": l, "character": utf16_col(src, b) } });
                json!({ "name": s.name, "detail": private_detail(&s.name, &s.detail), "kind": symbol_kind(s.kind), "range": full, "selectionRange": sel })
            })
            .collect();
        json!(out)
    }
}

/// A private name's signature says so: `private fn page_of(...)` (branch
/// public-private-editor).
fn private_detail(name: &str, detail: &str) -> String {
    match crate::privacy::private_name(name) {
        Some(_) if !detail.starts_with("param ") => format!("private {}", detail),
        _ => detail.to_string(),
    }
}

fn builtin_doc(name: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    crate::builtin_docs::DOCS.iter().find(|d| d.0 == name)
}

/// What is open at a point in a file.
enum Open {
    /// `name(` (no name for a group, or a definition's parameters), and the
    /// argument reached.
    Call(Option<String>, usize),
    Bracket,
    Brace,
    Template,
    Interpolation,
}

/// What is open at the end of the text, and how much is, at the start and
/// the end of each line. Read forward, as a string is only known from its
/// start; a declaration at the start of a line begins again, so text in
/// markup that leaves a `(` open stays there (branch signature-help).
fn read_open(text: &str) -> (Vec<Open>, Vec<(usize, usize)>) {
    let c: Vec<char> = text.chars().collect();
    let mut open: Vec<Open> = Vec::new();
    let mut depths = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\n' {
            depths.push((start, open.len()));
            let next = &c[i + 1..];
            let end = next.iter().position(|x| *x == '\n').unwrap_or(next.len());
            if !matches!(open.last(), Some(Open::Template)) && crate::parser::starts_declaration(&next[..end]) {
                open.clear();
            }
            start = open.len();
            i += 1;
            continue;
        }
        if matches!(open.last(), Some(Open::Template)) {
            match c[i] {
                '\\' if c.get(i + 1) != Some(&'\n') => i += 1,
                '`' => drop(open.pop()),
                '$' if c.get(i + 1) == Some(&'{') => {
                    open.push(Open::Interpolation);
                    i += 1;
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        match c[i] {
            // An apostrophe in a word (`don't`, in markup) starts no string.
            q @ ('"' | '\'') if q == '"' || i == 0 || !is_word(c[i - 1]) => {
                i += 1;
                while i < c.len() && c[i] != q && c[i] != '\n' {
                    i += if c[i] == '\\' && c.get(i + 1) != Some(&'\n') { 2 } else { 1 };
                }
                if c.get(i) == Some(&'\n') {
                    continue;
                }
            }
            '/' if c.get(i + 1) == Some(&'/') => {
                while i + 1 < c.len() && c[i + 1] != '\n' {
                    i += 1;
                }
            }
            '`' => open.push(Open::Template),
            '[' => open.push(Open::Bracket),
            '{' => open.push(Open::Brace),
            '(' => {
                let mut a = i;
                while a > 0 && (is_word(c[a - 1]) || c[a - 1] == '.') {
                    a -= 1;
                }
                let mut b = a;
                while b > 0 && c[b - 1].is_whitespace() {
                    b -= 1;
                }
                let piped = b > 0 && c[b - 1] == '|' && (b < 2 || c[b - 2] != '|');
                let mut w = b;
                while w > 0 && is_word(c[w - 1]) {
                    w -= 1;
                }
                let before: String = c[w..b].iter().collect();
                let name: String = c[a..i].iter().collect();
                // `fn mcp total(`: a definition's parameters too, past the tag (FEEDBACK56.md,
                // Q-853, found in review; branch feedback56).
                let tag = before == "mcp" && crate::highlight::mcp_tag(&c, w, b);
                let call = !name.is_empty() && !KEYWORDS.contains(&name.as_str()) && !matches!(before.as_str(), "fn" | "view" | "component") && !tag;
                open.push(Open::Call(call.then_some(name), piped as usize));
            }
            ')' if matches!(open.last(), Some(Open::Call(..))) => drop(open.pop()),
            ']' if matches!(open.last(), Some(Open::Bracket)) => drop(open.pop()),
            '}' if matches!(open.last(), Some(Open::Brace | Open::Interpolation)) => drop(open.pop()),
            ',' => {
                if let Some(Open::Call(_, n)) = open.last_mut() {
                    *n += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    depths.push((start, open.len()));
    (open, depths)
}

/// Whether a local can be used on `at` (a line, from 0): within its scope's
/// code, or on a line typed after it while its block is still open, which
/// the last check may not have seen.
fn in_scope(l: &check::Local, at: usize, depths: &[(usize, usize)]) -> bool {
    let (line, end) = (l.line.saturating_sub(1) as usize, l.end.saturating_sub(1) as usize);
    if at < line || (at == line && l.statement) {
        return false;
    }
    if at <= end {
        return true;
    }
    let Some(&(start, stop)) = depths.get(line) else { return false };
    let block = if l.statement {
        start
    } else if stop > start {
        // `fn f(a) {`, `(x) => {`: the block it opens on its line.
        start + 1
    } else {
        return false;
    };
    depths.get(end..at).is_some_and(|lines| lines.iter().all(|d| d.1 >= block))
}

/// The chain of names `text` ends with, first name first, each with whether it is called:
/// `[("document", false), ("querySelector", true)]` for `x = document.querySelector("#a")`.
/// A call's arguments are passed over whole, text in quotes too. None where the text does not
/// end with a name or a call of one, or the chain is longer than any the check follows
/// (FEEDBACK124.md, step 3; branch feedback123-130).
fn chain_before(text: &[char]) -> Option<Vec<(String, bool)>> {
    let mut parts = Vec::new();
    let mut at = text.len();
    loop {
        let called = at > 0 && text[at - 1] == ')';
        if called {
            // Back to the `(` that opens it.
            let mut depth = 0usize;
            loop {
                at = at.checked_sub(1)?;
                match text[at] {
                    ')' => depth += 1,
                    '(' if depth == 1 => break,
                    '(' => depth -= 1,
                    // Text in quotes, a `)` in it too: back to the quote that opens it.
                    q @ ('"' | '`') => loop {
                        at = at.checked_sub(1)?;
                        if text[at] == q && (at == 0 || text[at - 1] != '\\') {
                            break;
                        }
                    },
                    _ => {}
                }
            }
        }
        let end = at;
        while at > 0 && is_word(text[at - 1]) {
            at -= 1;
        }
        if at == end || parts.len() > 64 {
            return None;
        }
        parts.push((text[at..end].iter().collect(), called));
        if at == 0 || text[at - 1] != '.' {
            break;
        }
        at -= 1;
    }
    parts.reverse();
    Some(parts)
}

/// The call the text ends inside: its name and the argument reached, from 0
/// (`xs | map(f` is at the second: the pipe gave the first).
fn call_at(text: &str) -> Option<(String, usize)> {
    let (open, _) = read_open(text);
    for o in open.iter().rev() {
        match o {
            Open::Call(Some(name), arg) => return Some((name.clone(), *arg)),
            Open::Call(None, _) | Open::Bracket | Open::Template => {}
            // A body or a map is its own place.
            Open::Brace | Open::Interpolation => return None,
        }
    }
    None
}

/// `head(a, b) tail` taken apart, at its first parentheses, its parameters
/// split at the commas between them.
fn split_signature(sig: &str) -> Option<(&str, Vec<String>, &str)> {
    let start = sig.find('(')?;
    let mut parts = Vec::new();
    let mut part = String::new();
    let (mut depth, mut quote) = (0, None);
    for (i, ch) in sig[start + 1..].char_indices() {
        match (quote, ch) {
            (Some(q), _) if q == ch => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(ch),
            (None, '(' | '[' | '{' | '<') => depth += 1,
            (None, ')') if depth == 0 => {
                if !part.trim().is_empty() {
                    parts.push(part.trim().to_string());
                }
                return Some((&sig[..start], parts, &sig[start + 1 + i + 1..]));
            }
            (None, ')' | ']' | '}' | '>') => depth -= 1,
            (None, ',') if depth == 0 => {
                parts.push(part.trim().to_string());
                part.clear();
                continue;
            }
            _ => {}
        }
        part.push(ch);
    }
    None
}

/// The `//` comment right above the definition on `line` (from 1), as one line.
fn comment_above(text: &str, line: u32) -> String {
    let lines: Vec<&str> = lines_of(&text).collect();
    let mut above = Vec::new();
    for l in lines[..(line as usize).saturating_sub(1).min(lines.len())].iter().rev() {
        match l.trim().strip_prefix("//") {
            Some(c) => above.push(c.trim_start_matches('/').trim()),
            None => break,
        }
    }
    above.reverse();
    above.join(" ")
}

/// The hover of a tool's tag (FEEDBACK56.md, Q-853; branch feedback56).
const OFFLINE_DOC: &str = "`route offline GET /menu = ...`, `routes offline /docs { ... }`\n\nA page kept for when there is no network: Quillo's service worker goes to the server first, keeps the page it answers, and shows that copy, marked `data-kept` on its `<html>`, when the server cannot be reached. Routes with no parameter are kept as the worker installs, opened or not. A visitor's page (one that reads the session) is dropped when the session ends or changes. Only a GET can be kept.";
const MCP_DOC: &str = "`fn mcp name(params) with db = ...`, `server fn mcp name(params) = ...`\n\nA tool, for AI clients that speak MCP: they are told its name, its `///` comment, its parameters' types and its `with`. To the program it is a function as any other; `server fn mcp` is also a page's to call.\n\n`service mcp /billing = \"billing.qwe\"` offers billing's tools here, as `billing.<name>`.";
/// The hover of `writes` (FEEDBACK70.md, Q-965; branch security).
const WRITES_DOC: &str = "`route writes GET /confirm/code:str = ...`, `routes writes /p { ... }`\n\nA GET whose write is meant. A link on another site, in an email or in a chat runs a GET with the visitor's session, so `quillo check` warns of a GET route that writes and reads who the visitor is; `writes` says the write is meant there (a confirm-your-address link, a sign-in callback, a presence ping). Otherwise make it a `POST`, which Quillo refuses from other sites. Only a GET takes it, and an ANY route, which answers a GET.";

// The handlers it shows are written as the guide writes them, `onclick`, not `@click`
// (FEEDBACK72.md, Q-1030; branch feedback72-81).
fn keyword_doc(w: &str) -> Option<String> {
    let text = match w {
        "route" => "`route METHOD /path/name:type ? { query } { request pattern } = expr`\n\nDeclares an HTTP route. Routes are tried in order; the first whose method, path and patterns match handles the request.",
        "component" => "`component Name(props) { state count = 0 ... <html/> }`\n\nA view that also runs in the browser: rendered on the server, then interactive. Assigning to its state re-renders it. Handlers: `onclick={() => { count += 1 }}`.",
        "server" => "`server fn name(params) = ...`\n\nA function the browser can call. Component code awaits it automatically.",
        "test" => "`test fn name() { ... }` or `test fn \"description\" () { ... }`\n\nDeclares a test case run by `quillo test` in an isolated sandbox (in-memory SQLite; no live database or network). Never served or included in production runs or builds.",
        "view" => "`view Name(params, children) = <html/>`\n\nA function returning HTML, used as `<Name .../>`.",
        "reply" => "`reply status [body]`\n\nEnds the current request immediately with that response, from anywhere.",
        "with" => "`fn f() with db, http = ...`, `route GET /x with db = ...`, `routes /admin with db { ... }`\n\nDeclares the effects a function, a route or a group's routes may use: db, http, net, fs, env, time, random. Nothing called inside may do more.",
        "match" => "`match value { pattern [if guard] => result ... }`",
        "use" => "`use lib/auth.qwe` (or `use lib/auth`, or `use \"lib/auth.qwe\"`) runs another file once: its public names are this file's to use.\n\nTo take some of its names, the file comes first: `import redis.qwer use cache_get as redis_get, cache_set`.",
        "import" => "`import lib/auth.qwe use login, logout as bye` takes names from a file, each under the name after `as`; `use *` takes them all. The file comes first, so the editor can offer its names. Works for `.qwe` and `.qwer` files.",
        "client" => "`client /assets/leaflet.js use L` takes what a script defines, for the browser, from your own file or an address. A long address may leave its `use` to the next line. `client module ...` takes an ES module's exports.",
        "preload" => "`preload \"https://...\" use Chart` is `client` that also has the page's `<head>` fetch the script, for a library used as soon as the page opens.",
        "preconnect" => "`preconnect \"https://...\" use L` is `client` that also opens the connection to the script's host, for a library a click may need.",
        "mount" => "`mount /prefix = \"app.qwe\"` serves another program under a path prefix, with its own globals and database.",
        "state" => "`state count = 0` in a component: state, set on the first render and kept between renders (`~count = 0` is the short form). Assigning to `count` re-renders the component.",
        "private" => "`private fn helper() = ...` (also `view`, `component`, a top-level `let`)\n\nA name for this file only: other files cannot use it, and each file may have its own `helper`. Not for a `server fn` or a `type`.",
        "public" => "`public fn name() = ...`\n\nThe default, said out loud: every file of the program may use the name.",
        "type" => "`type User = { name: str, role: \"admin\" | \"member\" = \"member\" }`\n\nA record (or another name for a type). `User({ ... })` makes one, or gives an error value; in annotations and patterns it is checked field by field.",
        "service" => "`service billing = \"billing.qwe\"` (or `service /shop = \"shop.qwe\"`): a part of the app that runs here or as a server of its own; its `server fn`s are called as `billing.invoice(...)`.",
        _ => return None,
    };
    Some(text.to_string())
}

/// `opts` for the program whose main file is `main`: with `secure` where a policy that applies
/// to it says `[run] secure = true`, so the editor shows as errors what `quillo check` and the
/// start refuse (FEEDBACK116.md, Q-1852; branch feedback116). A policy that does not read says
/// nothing here: `quillo check` says why.
fn secure_of(main: &Path, mut opts: check::Options) -> check::Options {
    opts.secure |= crate::policy::load(main, &[]).is_ok_and(|p| p.run.secure);
    opts
}
