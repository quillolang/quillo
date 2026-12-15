//! Components' and views' own CSS (FEEDBACK8.md, Q-067 and Q-068; branch
//! feedback8-fixes).
//!
//! `style css`...`` in a component's or view's body is its CSS. The parser
//! gives each element the body writes an attribute of the component's own,
//! `data-q-<id>` (`ast::style_id`), so the server's HTML and the browser's
//! carry it alike, and here its rules are made to need it: `.title` is
//! `.title[data-q-3f9a0c12]`, so two components that style `.title` style
//! only their own. `:global(...)` keeps a selector, or the part of one, as
//! it is.
//!
//! A page is sent the CSS of the components and views on it, and of those
//! its bundle can show, as a sheet of its own, `/_quillo/s/<hash>.css`,
//! which the browser keeps for good (its address changes with it).

use crate::ast::{style_id, style_parts, Expr};
use crate::error::QuilloError;
use crate::interp::{Ctrl, Interp};
use crate::value::{scope_vars, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Sheets kept, one per set of styles pages were made of.
const KEPT: usize = 256;

#[derive(Default)]
pub struct Styles {
    /// The scoped CSS of each component and view with a style, by its id.
    by_id: BTreeMap<String, String>,
    /// Those that are files' styles: before the components' own in a sheet, so that a
    /// component's rule wins over its file's of the same weight.
    files: std::collections::HashSet<String>,
    sheets: HashMap<String, Sheet>,
    tick: u64,
    /// The ids of `by_id`, as a page's marks have them: what `ids_known` keeps of a page, taken
    /// out from under the lock that instances share, so a page is looked through without it
    /// (FEEDBACK75.md, Q-1054; branch feedback75).
    known: Arc<std::collections::HashSet<[u8; 8]>>,
}

struct Sheet {
    hash: String,
    css: Arc<String>,
    used: u64,
}

impl Styles {
    /// Every component's and view's style, taken when the program loads.
    pub fn collect(it: &mut Interp) -> Result<Styles, QuilloError> {
        // Each style's CSS as written, then made (`style_with`), then scoped
        // (or, for `style global`, kept as written), by component: its id,
        // and the style's place among the component's.
        let mut written: BTreeMap<String, (String, String, u32)> = BTreeMap::new();
        let mut files = std::collections::HashSet::new();
        let mut parts: Vec<(String, String, bool)> = Vec::new();
        let env = it.globals.clone();
        for (_, v) in scope_vars(&it.globals) {
            let Value::Func(f) = v else { continue };
            let Expr::Block(stmts) = &f.def.body else { continue };
            // A file's own style: by the file, whichever of its `style`s this is (FEEDBACK37.md,
            // Q-457; branch feedback36-39).
            let of_file = f.def.name.starts_with(crate::parser::FILE_STYLE);
            let id = if of_file { style_id(f.def.file.as_deref(), crate::parser::FILE_STYLE) } else { style_id(f.def.file.as_deref(), &f.def.name) };
            if of_file {
                files.insert(id.clone());
            }
            for (k, (e, global)) in stmts.iter().filter_map(style_parts).enumerate() {
                let css = match it.eval(e, &env) {
                    // css`...` is trusted CSS since the user's decision, the `str` it is here
                    // (FEEDBACK79.md, Q-1250; branch feedback72-81).
                    Ok(Value::Str(s) | Value::Css(s)) => s.to_string(),
                    Ok(other) => {
                        return Err(QuilloError::new(
                            format!("`style` in `{}` takes CSS text (css`...`), got {}", f.def.name, other.type_name()),
                            f.def.line,
                        ))
                    }
                    Err(Ctrl::Error(e)) => return Err(*e),
                    Err(_) => return Err(QuilloError::new(format!("`style` in `{}` must be CSS text", f.def.name), f.def.line)),
                };
                let key = if of_file { format!("{}-{}", id, f.def.name) } else { format!("{}-{:04}", id, k) };
                written.insert(key.clone(), (f.def.name.clone(), css, f.def.line));
                parts.push((key, id.clone(), global));
            }
        }
        if let Some(cmd) = it.style_with.clone() {
            made_with(&cmd, &it.base_dir, &mut written)?;
        }
        // A function, Quillo's or a `.qwer` file's: a CSS engine in Rust in the program, with no
        // Node (FEEDBACK37.md, Q-455; branch feedback36-39).
        if let Some(f) = it.style_with_fn.clone() {
            let name = match &f {
                Value::Func(c) => c.def.name.clone(),
                Value::Builtin(&(n, _)) => n.to_string(),
                _ => "a function".into(),
            };
            let mut run = |input: &str| -> Result<String, String> {
                match it.call(&f, vec![Value::str(input)], 0) {
                    // Its css`...` too (FEEDBACK79.md, Q-1250; branch feedback72-81).
                    Ok(Value::Str(s) | Value::Css(s)) => Ok(s.to_string()),
                    Ok(Value::Err(e, ..)) => Err(e.display()),
                    Ok(other) => Err(format!("it gave {}, not CSS text", other.type_name())),
                    Err(Ctrl::Error(e)) => Err(e.msg.clone()),
                    Err(_) => Err("it did not give CSS text".into()),
                }
            };
            split_made(&mut run, &format!("`{}`", name), &mut written)?;
        }
        // In the order they are written: a file's styles one after another, as a component's.
        parts.sort_by(|a, b| a.0.cmp(&b.0));
        let mut by_id: BTreeMap<String, String> = BTreeMap::new();
        for (key, id, global) in parts {
            let css = &written[&key].1;
            let out = by_id.entry(id.clone()).or_default();
            out.push_str(&if global { css.clone() } else { scope(css, &id) });
            out.push('\n');
        }
        let known = Arc::new(by_id.keys().filter_map(|id| <[u8; 8]>::try_from(id.as_bytes()).ok()).collect());
        Ok(Styles { by_id, files, known, ..Default::default() })
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// The ids a page's sheet can be made of (see `ids_known`).
    pub fn known(&self) -> Arc<std::collections::HashSet<[u8; 8]>> {
        self.known.clone()
    }

    pub fn ids(&self) -> Vec<String> {
        self.by_id.keys().cloned().collect()
    }

    /// The sheet of these styles (ids without one are left out): its hash,
    /// or none when none of them has a style.
    pub fn sheet_for(&mut self, ids: &[String]) -> Option<String> {
        let mut ids: Vec<&String> = ids.iter().filter(|i| self.by_id.contains_key(*i)).collect();
        ids.sort_by_key(|i| (!self.files.contains(*i), (*i).clone()));
        ids.dedup();
        if ids.is_empty() {
            return None;
        }
        let key = ids.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(",");
        self.tick += 1;
        if let Some(s) = self.sheets.get_mut(&key) {
            s.used = self.tick;
            return Some(s.hash.clone());
        }
        let css = unique(ids.iter().map(|i| self.by_id[*i].as_str()));
        let hash = crate::client::hash_text(&css);
        self.sheets.insert(key, Sheet { hash: hash.clone(), css: Arc::new(css), used: self.tick });
        while self.sheets.len() > KEPT {
            let Some(old) = self.sheets.iter().min_by_key(|(_, s)| s.used).map(|(k, _)| k.clone()) else { break };
            self.sheets.remove(&old);
        }
        Some(hash)
    }

    pub fn by_hash(&self, hash: &str) -> Option<Arc<String>> {
        self.sheets.values().find(|s| s.hash == hash).map(|s| s.css.clone())
    }

    /// Every style: for a page that names a sheet no longer kept.
    pub fn all(&self) -> String {
        unique(self.by_id.values().map(|s| s.as_str()))
    }
}

/// The classes the program's markup writes, sorted: the `.name` shorthand, `class="..."`, the
/// text in `class={...}` and a class map's keys there, and `class:name` toggles; for a CSS engine,
/// which a scanner of the source as text served badly (FEEDBACK37.md, Q-456; branch
/// feedback36-39). A class made from parts (`` `bg-${color}` ``) is in none of them: only whole
/// words written out are. A map held in a name is not read: only a map written somewhere in
/// `class={...}`, in a list, a choice or a call there, is taken to hold classes (FEEDBACK61.md,
/// Q-898; branch feedback61).
pub fn written_classes(files: &[&[crate::ast::Stmt]]) -> Vec<String> {
    use crate::ast::{AttrVal, Expr, HtmlChild, HtmlEl, Lit, TPart};
    fn texts(e: &Expr, out: &mut std::collections::BTreeSet<String>) {
        crate::check::walk_expr(e, &mut |x| match x {
            Expr::Lit(Lit::Str(s)) => out.extend(s.split_whitespace().map(str::to_string)),
            Expr::Map(fields) => out.extend(fields.iter().flat_map(|(k, _)| k.split_whitespace().map(str::to_string))),
            Expr::Template(parts) => {
                for (k, p) in parts.iter().enumerate() {
                    let TPart::Lit(t) = p else { continue };
                    let mut words: Vec<&str> = t.split_whitespace().collect();
                    // A word against an expression is part of a name made from parts.
                    if k > 0 && !t.starts_with(char::is_whitespace) {
                        words.drain(..words.len().min(1));
                    }
                    if parts.get(k + 1).is_some() && !t.ends_with(char::is_whitespace) {
                        words.pop();
                    }
                    out.extend(words.into_iter().map(str::to_string));
                }
            }
            _ => {}
        });
    }
    fn el(e: &HtmlEl, out: &mut std::collections::BTreeSet<String>) {
        for c in &e.classes {
            if let Expr::Lit(Lit::Str(s)) = c {
                out.insert(s.to_string());
            }
        }
        for (name, v) in &e.attrs {
            match (name.as_str(), v) {
                ("class" | "className", AttrVal::Expr(x)) => texts(x, out),
                (n, _) if n.starts_with("class:") => {
                    out.insert(n["class:".len()..].to_string());
                }
                _ => {}
            }
        }
        for c in &e.children {
            if let HtmlChild::El(c) = c {
                el(c, out);
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    let mut each = |x: &Expr| {
        if let Expr::Html(e, _) = x {
            el(e, &mut out);
        }
    };
    for stmts in files {
        let block = Expr::Block(stmts.to_vec());
        crate::check::walk_expr(&block, &mut each);
    }
    out.into_iter().filter(|c| !c.is_empty()).collect()
}

/// The program's styles passed through the command it names with
/// `style_with` (PostCSS with Tailwind's plugin, say), so `@apply` and
/// `theme()` work in a component's `style` (FEEDBACK11.md, Q-079; branch
/// feedback11-fixes). The command reads CSS and writes CSS. All the styles
/// go through it at once, each after a `/*! quillo-style <id> */` mark,
/// which such tools keep; if the marks do not come back, each style goes
/// through on its own. What it made is kept, so loading again with the same
/// CSS does not run it again.
fn made_with(cmd: &str, dir: &std::path::Path, styles: &mut BTreeMap<String, (String, String, u32)>) -> Result<(), QuilloError> {
    static MADE: std::sync::Mutex<Option<HashMap<u64, String>>> = std::sync::Mutex::new(None);
    let key = |text: &str| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (cmd, text).hash(&mut h);
        h.finish()
    };
    let run = |input: &str| -> Result<String, String> {
        if let Some(out) = MADE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashMap::new).get(&key(input)) {
            return Ok(out.clone());
        }
        use std::io::Write;
        let mut command = std::process::Command::new("sh");
        command.arg("-c").arg(cmd).current_dir(dir).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        // Without the server's secrets and what a `.env` set, as a `--with` command
        // (FEEDBACK125.md, Q-2030; branch feedback123-130).
        crate::dotenv::withhold(&mut command);
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        let text = input.to_string();
        let feeder = std::thread::spawn(move || stdin.write_all(text.as_bytes()));
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        let _ = feeder.join();
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(err.lines().filter(|l| !l.trim().is_empty()).take(6).collect::<Vec<_>>().join("\n"));
        }
        let made = String::from_utf8_lossy(&out.stdout).into_owned();
        MADE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(key(input), made.clone());
        Ok(made)
    };
    split_made(&mut |input| run(input), &format!("`{}`", cmd), styles)
}

/// All the styles through `run` at once, each after its mark, and split again where the marks
/// came back; each on its own when they did not.
fn split_made(run: &mut dyn FnMut(&str) -> Result<String, String>, what: &str, styles: &mut BTreeMap<String, (String, String, u32)>) -> Result<(), QuilloError> {
    if styles.is_empty() {
        return Ok(());
    }
    let mark = |id: &str| format!("/*! quillo-style {} */", id);
    let all: String = styles.iter().map(|(id, (_, css, _))| format!("{}\n{}\n", mark(id), css)).collect();
    let whole = run(&all).map_err(|e| QuilloError::new(format!("style_with {} failed: {}", what, e), 0))?;
    // Split where the marks are, in the order they went in.
    let ids: Vec<String> = styles.keys().cloned().collect();
    let mut at: Vec<usize> = Vec::new();
    for id in &ids {
        match whole.find(&mark(id)) {
            Some(i) if at.last().map_or(true, |l| i > *l) => at.push(i),
            _ => {
                at.clear();
                break;
            }
        }
    }
    if at.len() == ids.len() {
        for (k, id) in ids.iter().enumerate() {
            let from = at[k] + mark(id).len();
            let to = at.get(k + 1).copied().unwrap_or(whole.len());
            if let Some(s) = styles.get_mut(id) {
                s.1 = whole[from..to].to_string();
            }
        }
        return Ok(());
    }
    for (_, (name, css, line)) in styles.iter_mut() {
        *css = run(css).map_err(|e| QuilloError::new(format!("style_with {} failed on `{}`'s style: {}", what, name, e), *line))?;
    }
    Ok(())
}

/// The styles, each once: components that share a stylesheet with `style
/// global` (a library's companions: Tabs and Tab) give the same text.
fn unique<'a>(styles: impl Iterator<Item = &'a str>) -> String {
    let mut seen = std::collections::HashSet::new();
    styles.filter(|s| seen.insert(*s)).collect()
}

/// The ids of the styles whose elements are in `html` (`data-q-<id>`).
pub fn ids_in(html: &[u8]) -> Vec<String> {
    ids_where(html, |_| true)
}

/// `ids_in`, of the ids of the program's own styles (`Styles::known`), the only ones a page's
/// sheet is made of: nothing is looked for where the program has none. The others, which text a
/// visitor wrote can hold as many of as it likes, are passed over, not kept (FEEDBACK75.md,
/// Q-1054; branch feedback75).
pub fn ids_known(html: &[u8], known: &std::collections::HashSet<[u8; 8]>) -> Vec<String> {
    if known.is_empty() {
        return Vec::new();
    }
    ids_where(html, |id| known.contains(id))
}

/// What marks an element of a style's (`data-q-<id>`), and memchr's searcher for it, made once
/// (2026-11-09, the server benchmark).
const MARK: &[u8] = b"data-q-";
static FINDER: std::sync::LazyLock<memchr::memmem::Finder<'static>> = std::sync::LazyLock::new(|| memchr::memmem::Finder::new(MARK));

/// Whether `html` has a style's mark at all: a page with none is looked through no further
/// (FEEDBACK75.md, Q-1054; branch feedback75).
pub fn marked(html: &[u8]) -> bool {
    FINDER.find(html).is_some()
}

/// Each id `keep` takes, once, in the order found. Each found is looked up in a set of those kept,
/// where it was compared with each of them: 40,000 ids in a visitor's comment took 1.3 s of every
/// view of its page, past `--max-compute`, and 625,000 (a 10 MB comment) about 5 minutes
/// (FEEDBACK75.md, Q-1054; branch feedback75). The one found just before, which the next element
/// of a component nearly always has, is passed over first.
fn ids_where(html: &[u8], keep: impl Fn(&[u8; 8]) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<[u8; 8]> = std::collections::HashSet::new();
    // No id: not hex.
    let mut last = [0u8; 8];
    for at in FINDER.find_iter(html) {
        let start = at + MARK.len();
        let Some(id) = html.get(start..start + 8).filter(|id| id.iter().all(u8::is_ascii_hexdigit)) else { continue };
        let id: [u8; 8] = id.try_into().expect("8 bytes");
        if id == last {
            continue;
        }
        last = id;
        if !seen.contains(&id) && keep(&id) {
            seen.insert(id);
            // Hex digits, which are ASCII.
            out.push(String::from_utf8_lossy(&id).into_owned());
        }
    }
    out
}

/// `css` with each rule's selectors made to need `[data-q-<id>]`, in the
/// blocks of `@media`, `@supports`, `@container` and `@layer` too;
/// `@keyframes`, `@font-face` and the like as they are.
pub fn scope(css: &str, id: &str) -> String {
    let attr = format!("[data-q-{}]", id);
    let src = without_comments(css);
    let mut out = String::new();
    scope_block(&src, &attr, &mut out);
    out
}

fn scope_block(src: &str, attr: &str, out: &mut String) {
    let mut i = 0;
    while i < src.len() {
        let (end, found) = scan_to(src, i, &['{', ';']);
        let prelude = src[i..end].trim();
        if found != Some('{') {
            if !prelude.is_empty() {
                out.push_str(prelude);
                out.push_str(";\n");
            }
            i = end + 1;
            continue;
        }
        let close = closing(src, end);
        let inner = &src[end + 1..close.min(src.len())];
        if let Some(at) = prelude.strip_prefix('@') {
            let name: String = at.chars().take_while(|c| c.is_alphanumeric() || *c == '-').collect::<String>().to_ascii_lowercase();
            out.push_str(prelude);
            if matches!(name.as_str(), "media" | "supports" | "container" | "layer" | "scope" | "document") {
                out.push_str(" {\n");
                scope_block(inner, attr, out);
                out.push_str("}\n");
            } else {
                out.push_str(" {");
                out.push_str(inner);
                out.push_str("}\n");
            }
        } else {
            let sels: Vec<String> = split_top(prelude, ',').iter().map(|s| scope_selector(s.trim(), attr)).collect();
            out.push_str(&sels.join(", "));
            out.push_str(" {");
            out.push_str(inner);
            out.push_str("}\n");
        }
        i = close + 1;
    }
}

/// One selector scoped: its last compound needs the attribute, before any
/// pseudo-class or pseudo-element (`.a:hover` is `.a[data-q-…]:hover`).
/// `:global(x)` is `x`, and what follows it is not scoped.
fn scope_selector(sel: &str, attr: &str) -> String {
    if sel.is_empty() {
        return String::new();
    }
    if let Some(g) = sel.find(":global(") {
        let before = sel[..g].trim_end();
        let gap = &sel[before.len()..g];
        let rest = unwrap_globals(&sel[g..]);
        return if before.is_empty() { rest } else { format!("{}{}{}", scope_last(before, attr), gap, rest) };
    }
    scope_last(sel, attr)
}

fn unwrap_globals(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(g) = rest.find(":global(") {
        out.push_str(&rest[..g]);
        let open = g + ":global".len();
        let close = closing_paren(rest, open);
        out.push_str(&rest[open + 1..close.min(rest.len())]);
        rest = if close < rest.len() { &rest[close + 1..] } else { "" };
    }
    out.push_str(rest);
    out
}

fn scope_last(sel: &str, attr: &str) -> String {
    // Where the last compound starts: after the last combinator outside
    // brackets, parentheses and quotes.
    let (mut depth, mut quote, mut start) = (0i32, None, 0);
    for (k, c) in sel.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth -= 1,
            (None, ' ' | '\t' | '\n' | '>' | '+' | '~') if depth == 0 => start = k + c.len_utf8(),
            _ => {}
        }
    }
    let compound = &sel[start..];
    // Before its first pseudo-class or pseudo-element.
    let (mut depth, mut quote, mut at) = (0i32, None, compound.len());
    for (k, c) in compound.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth -= 1,
            (None, ':') if depth == 0 => {
                at = k;
                break;
            }
            _ => {}
        }
    }
    format!("{}{}{}{}", &sel[..start], &compound[..at], attr, &compound[at..])
}

fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        rest = rest[at + 2..].find("*/").map_or("", |e| &rest[at + 2 + e + 2..]);
    }
    out.push_str(rest);
    out
}

/// The first of `stops` at depth 0 from `i` (outside quotes, parentheses
/// and brackets), or the end.
fn scan_to(src: &str, i: usize, stops: &[char]) -> (usize, Option<char>) {
    let (mut depth, mut quote) = (0i32, None);
    for (k, c) in src[i..].char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth -= 1,
            (None, c) if depth == 0 && stops.contains(&c) => return (i + k, Some(c)),
            _ => {}
        }
    }
    (src.len(), None)
}

/// The `}` that closes the `{` at `open`.
fn closing(src: &str, open: usize) -> usize {
    let (mut depth, mut quote) = (0i32, None);
    for (k, c) in src[open..].char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '{') => depth += 1,
            (None, '}') => {
                depth -= 1;
                if depth == 0 {
                    return open + k;
                }
            }
            _ => {}
        }
    }
    src.len()
}

fn closing_paren(src: &str, open: usize) -> usize {
    let mut depth = 0;
    for (k, c) in src[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return open + k;
                }
            }
            _ => {}
        }
    }
    src.len()
}

fn split_top(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        let (end, found) = scan_to(s, i, &[sep]);
        out.push(&s[i..end]);
        if found.is_none() {
            break;
        }
        i = end + 1;
    }
    out
}

/// The classes Quillo sets itself, which a program styles without
/// writing (FEEDBACK8.md, Q-066): `ask`'s and `notify`'s (`q-`, and the
/// places `data-notices` names, `dialog-...` and `toasts-...`, which a
/// sheet styles for whichever a page picks) and `highlight`'s (`hl-`).
pub fn set_by_quillo(class: &str) -> bool {
    ["q-", "hl-", "dialog-", "toasts-"].iter().any(|p| class.starts_with(p))
}

/// The classes `css`'s selectors style, each with the lines before it; not
/// those in `:global(...)`, which are the page's (FEEDBACK8.md, Q-065;
/// branch feedback8-fixes).
pub fn classes_in(css: &str) -> Vec<(String, u32)> {
    let src = blank_comments(css);
    let mut at = Vec::new();
    classes_in_block(&src, &mut at);
    // Each class's line from the newlines since the one before it, as they come in order: each
    // was counted from the start of the sheet, so a sheet of 2 MiB took 38 s to check
    // (FEEDBACK71.md, Q-991; branch feedback86-89). Counted as bytes, with no list of the lines,
    // so a small sheet costs no more than before.
    let (mut from, mut line) = (0, 0);
    at.into_iter()
        .map(|(name, k)| {
            if k < from {
                (from, line) = (0, 0);
            }
            line += src.as_bytes()[from..k].iter().filter(|&&b| b == b'\n').count();
            from = k;
            (name, line as u32)
        })
        .collect()
}

/// Each `{`'s `}` (as `closing` finds it), or the end, by where the `{` is: one pass over the
/// sheet, as `closing` from each `{` ends where this does.
fn brace_pairs(src: &str) -> Vec<(usize, usize)> {
    let (mut pairs, mut open, mut quote) = (Vec::new(), Vec::new(), None);
    for (k, c) in src.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '{') => {
                open.push(pairs.len());
                pairs.push((k, src.len()));
            }
            (None, '}') => {
                if let Some(p) = open.pop() {
                    pairs[p].1 = k;
                }
            }
            _ => {}
        }
    }
    pairs
}

/// The classes of `src`'s rules, and of those in the at-rules that hold rules. Read with a list of
/// the blocks it is in, each `}` found once: it called itself for each `@media` inside another and
/// looked for each one's `}` from its `{`, so a sheet of 120,000 `@media x{` (1 MiB) overflowed
/// the stack and ended `quillo check` and the language server, and 20,000 took 1.1 s
/// (FEEDBACK71.md, Q-991, found testing its fix; branch feedback86-89).
fn classes_in_block(src: &str, out: &mut Vec<(String, usize)>) {
    const DEEP: usize = 8;
    // Made once a sheet nests at-rules this deep: up to there each block's `}` is looked for
    // from its `{`, within the block it is in, as before, so a sheet that nests no deeper pays
    // for no list.
    let mut pairs = None;
    // Where each block being read ends: the one being read in `upto`, those it is in below it, the
    // first `DEEP` in place and the rest in `deeper` (a list made for each sheet with an `@media`
    // cost a sheet of 115 bytes 4% more instructions than 0.8.11).
    let (mut near, mut deeper, mut depth) = ([0usize; DEEP], Vec::new(), 0);
    let mut upto = src.len();
    let mut i = 0;
    loop {
        if i >= upto {
            i = upto + 1;
            if depth == 0 {
                break;
            }
            depth -= 1;
            upto = if depth < DEEP { near[depth] } else { deeper.pop().unwrap_or(src.len()) };
            continue;
        }
        let (end, found) = scan_to(&src[..upto], i, &['{', ';']);
        if found != Some('{') {
            i = end + 1;
            continue;
        }
        let close = if depth + 1 < DEEP {
            closing(&src[..upto], end)
        } else {
            let pairs = pairs.get_or_insert_with(|| brace_pairs(src));
            // Always there, as the two read quotes alike; `closing` if not, rather than a panic.
            match pairs.get(pairs.partition_point(|&(a, _)| a < end)) {
                Some(&(a, z)) if a == end => z.min(upto),
                _ => closing(&src[..upto], end),
            }
        };
        let prelude = &src[i..end];
        if let Some(at) = prelude.trim_start().strip_prefix('@') {
            let name: String = at.chars().take_while(|c| c.is_alphanumeric() || *c == '-').collect::<String>().to_ascii_lowercase();
            if matches!(name.as_str(), "media" | "supports" | "container" | "layer" | "scope" | "document") {
                if depth < DEEP {
                    near[depth] = upto;
                } else {
                    deeper.push(upto);
                }
                depth += 1;
                upto = close;
                i = end + 1;
                continue;
            }
        } else {
            let mut globals: Vec<(usize, usize)> = Vec::new();
            let mut from = 0;
            while let Some(g) = prelude[from..].find(":global(") {
                let open = from + g + ":global".len();
                let close = closing_paren(prelude, open);
                globals.push((open, close));
                from = close.min(prelude.len());
            }
            let (mut depth, mut quote) = (0i32, None);
            for (k, c) in prelude.char_indices() {
                match (quote, c) {
                    (Some(q), _) if c == q => quote = None,
                    (Some(_), _) => {}
                    (None, '"' | '\'') => quote = Some(c),
                    (None, '[') => depth += 1,
                    (None, ']') => depth -= 1,
                    // `globals` are in order and apart: the last that starts before `k` is the
                    // only one `k` can be in (FEEDBACK71.md, Q-991; branch feedback86-89).
                    (None, '.') if depth == 0 && !globals[..globals.partition_point(|(a, _)| *a < k)].last().map_or(false, |(_, z)| k < *z) => {
                        let name: String = prelude[k + 1..].chars().take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
                        let starts = name.chars().next().map_or(false, |c| c.is_alphabetic() || c == '_' || c == '-');
                        // `.sm\:p-2`: a name with escapes, which this does not read.
                        let escaped = prelude[k + 1 + name.len()..].starts_with('\\');
                        if starts && !escaped {
                            out.push((name, i + k));
                        }
                    }
                    _ => {}
                }
            }
        }
        i = close + 1;
    }
}

/// The starts of classes a sheet says scripts outside the program set,
/// in a comment: `/* set elsewhere: leaflet-, mapbox- */`.
pub fn set_elsewhere(css: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        let end = rest[at..].find("*/").map_or(rest.len(), |e| at + e);
        let comment = &rest[at + 2..end];
        if let Some(list) = comment.trim().strip_prefix("set elsewhere:") {
            // Each start is its first word: what follows may say why (FEEDBACK8.md,
            // Q-065; branch set-elsewhere-words).
            out.extend(list.split(',').filter_map(|s| s.split_whitespace().next()).map(|s| s.trim_start_matches('.').to_string()).filter(|s| !s.is_empty()));
        }
        rest = &rest[(end + 2).min(rest.len())..];
    }
    out
}

/// Comments as spaces, their lines kept.
fn blank_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        let end = rest[at..].find("*/").map_or(rest.len(), |e| at + e + 2);
        out.extend(rest[at..end].chars().map(|c| if c == '\n' { '\n' } else { ' ' }));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_need_the_components_attribute() {
        let s = |css: &str| scope(css, "ab12cd34").split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(s(".title { color: red }"), ".title[data-q-ab12cd34] { color: red }");
        assert_eq!(s(".a .b, .c > .d:hover { x: 1 }"), ".a .b[data-q-ab12cd34], .c > .d[data-q-ab12cd34]:hover { x: 1 }");
        assert_eq!(s("li:nth-child(2n+1)::before { content: \"a, b {\" }"), "li[data-q-ab12cd34]:nth-child(2n+1)::before { content: \"a, b {\" }");
        assert_eq!(s(":hover { x: 1 }"), "[data-q-ab12cd34]:hover { x: 1 }");
        assert_eq!(s("@media (max-width: 600px) { .a { x: 1 } } /* note */"), "@media (max-width: 600px) { .a[data-q-ab12cd34] { x: 1 } }");
        assert_eq!(s("@keyframes spin { from { a: 0 } to { a: 1 } }"), "@keyframes spin { from { a: 0 } to { a: 1 } }");
        assert_eq!(s(":global(body.dark) .a { x: 1 }"), "body.dark .a { x: 1 }");
        assert_eq!(s(".card :global(.leaflet-pane) { x: 1 }"), ".card[data-q-ab12cd34] .leaflet-pane { x: 1 }");
        assert_eq!(s("@import url(\"x.css\");"), "@import url(\"x.css\");");
    }

    #[test]
    fn the_classes_a_sheet_styles() {
        let css = ".a, .b:hover { x: 1 }\n/* .c */\n@media (x) {\n  .d .e[title=\".f\"] { y: 1.5em }\n}\n:global(.g) .h { }";
        assert_eq!(classes_in(css), vec![("a".into(), 0), ("b".into(), 0), ("d".into(), 3), ("e".into(), 3), ("h".into(), 5)]);
        // With its `{ }`: a selector with no block styles nothing, so without it this gave [] (the
        // line is new in this branch's Q-991 change, and failed as first written).
        assert_eq!(classes_in(":global(.a) .b :global(.c .d) .e, .f:global(.g) { }"), vec![("b".into(), 0), ("e".into(), 0), ("f".into(), 0)]);
    }

    /// A sheet's classes and their lines are found in linear time: each line was counted from
    /// the sheet's start, so 2 MiB took 38 s of `quillo check` (FEEDBACK71.md, Q-991; branch
    /// feedback86-89); and a selector of many `:global(...)` is looked through once.
    #[test]
    fn a_large_sheets_classes_are_found_in_linear_time() {
        let mut css = String::new();
        for i in 0..60_000 {
            css.push_str(&format!(".c{} {{ x: 1 }}\n/* a */\n", i));
        }
        let t = std::time::Instant::now();
        let got = classes_in(&css);
        assert!(t.elapsed().as_secs_f64() < 20.0, "{:?}", t.elapsed());
        assert_eq!(got.len(), 60_000);
        assert_eq!((got[0].1, got[1].1, got[59_999].1), (0, 2, 119_998));
        assert_eq!(got[59_999].0, "c59999");
        let wide: String = (0..40_000).map(|i| format!(":global(.g{}) .l{} ", i, i)).collect::<String>() + "{ }";
        let t = std::time::Instant::now();
        let got = classes_in(&wide);
        assert!(t.elapsed().as_secs_f64() < 20.0, "{:?}", t.elapsed());
        assert_eq!((got.len(), got[0].0.as_str(), got[39_999].0.as_str()), (40_000, "l0", "l39999"));
        assert_eq!(set_elsewhere("/* set elsewhere: leaflet-, .mapbox */ .x {}"), vec!["leaflet-", "mapbox"]);
        assert_eq!(set_elsewhere("/* set elsewhere: leaflet- (Leaflet's script sets them) */"), vec!["leaflet-"]);
    }

    #[test]
    fn styles_go_through_the_command_named() {
        let styles = || {
            let mut m = BTreeMap::new();
            m.insert("aaaa0001".to_string(), ("Card".to_string(), ".t { @apply bold; }\n".to_string(), 1));
            m.insert("bbbb0002".to_string(), ("Panel".to_string(), ".u { @apply bold; color: red }\n".to_string(), 5));
            m
        };
        let dir = std::env::temp_dir();
        for cmd in ["sed 's/@apply bold;/font-weight: 700;/'", "sed 's/@apply bold;/font-weight: 700;/' | grep -v quillo-style"] {
            let mut s = styles();
            made_with(cmd, &dir, &mut s).unwrap();
            assert_eq!(s["aaaa0001"].1.trim(), ".t { font-weight: 700; }", "{}", cmd);
            assert_eq!(s["bbbb0002"].1.trim(), ".u { font-weight: 700; color: red }", "{}", cmd);
        }
        let mut s = styles();
        let e = made_with("echo 'no @apply here' >&2; exit 1", &dir, &mut s).unwrap_err();
        assert!(e.msg.contains("no @apply here"), "{}", e.msg);
    }

    #[test]
    fn a_page_says_which_styles_it_shows() {
        assert_eq!(ids_in(b"<p data-q-ab12cd34 class=x><b data-q-ab12cd34 data-q-00ff00ff>"), vec!["ab12cd34", "00ff00ff"]);
        // By memchr's search (2026-11-09): an id cut short at the end, one that is not hex, the
        // mark alone, nothing, and one right at the end.
        assert_eq!(ids_in(b"<p data-q-ab12cd"), Vec::<String>::new());
        assert_eq!(ids_in(b"<p data-q-zz12cd34 data-q-"), Vec::<String>::new());
        assert_eq!(ids_in(b""), Vec::<String>::new());
        assert_eq!(ids_in(b"data-q-0123abcd"), vec!["0123abcd"]);
        assert_eq!(ids_in(b"data-q-data-q-0123abcd"), vec!["0123abcd"]);
    }
}
