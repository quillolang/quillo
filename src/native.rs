//! Rust in a program: `.qwer` files.
//!
//! ```text
//! // imaging.qwer
//! //! [dependencies]
//! //! image = "0.25"
//!
//! /// How bright a picture is, from 0 to 255.
//! pub fn brightness(path: &str) -> Result<f64, String> { ... }
//!
//! // main.qwe
//! use "imaging.qwer"
//! route GET /b/name:str = brightness(`photos/${name}.jpg`)?
//! ```
//!
//! A `.qwer` file is Rust. Its top-level `pub fn`s become the program's
//! functions, whose parameters and results are values Quillo has: numbers,
//! text, booleans, lists, maps, `Option` (null), `Result` (an error value)
//! and `serde_json::Value` (anything). Its `//! [dependencies]` header lists
//! crates, as in Cargo.toml.
//!
//! `use` builds it (once per content: the library is kept in
//! `.quillo/native/` next to it, named by a hash of what went into it) and
//! loads it. The build is a crate made in Quillo's cache, with the file as
//! a module and the code that takes Quillo's values in and gives them back:
//! as JSON, through a C function the library exports, which also turns a
//! panic into an error. A call runs off the event loop, without the lock
//! Quillo code holds, so a slow function holds up no one, and calls from
//! several requests run on several cores.
//!
//! The checker reads the same signatures from the file, without building
//! it. `--watch` and `--reload` build a file again when it changes; a build
//! that fails leaves the program as it was.

use crate::interp::{fail, Ctrl, Interp};
use crate::value::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

type R = Result<Value, Ctrl>;

/// Bumped when the generated code changes, so libraries are built again.
const GLUE_VERSION: &str = "2";

/// Whether `path` is Rust for the program: a `.qwer` file, or a `.rs` one a `use` names, which
/// editors, `rustfmt` and clippy know as Rust (FEEDBACK37.md, Q-453; branch feedback36-39). A
/// crate's own `src/*.rs` beside the program is left alone, as nothing uses it.
pub fn is_rust(path: &str) -> bool {
    // In any case, as `is_script` reads `.JS`: `use "Tools.RS"` read the Rust as Quillo
    // (FEEDBACK55.md, Q-820; branch feedback55).
    ends_with_any_case(path, ".qwer") || ends_with_any_case(path, ".rs")
}

/// Whether `path` ends with `ext` (ASCII), whatever their case.
pub fn ends_with_any_case(path: &str, ext: &str) -> bool {
    path.len() >= ext.len() && path.as_bytes()[path.len() - ext.len()..].eq_ignore_ascii_case(ext.as_bytes())
}

// ---- reading a .qwer file ----------------------------------------------------

/// An exported function, as written.
#[derive(Clone, Debug)]
pub struct Export {
    pub name: String,
    /// Each parameter's name and Rust type.
    pub params: Vec<(String, String)>,
    /// The Rust return type; `None` for `()`.
    pub ret: Option<String>,
    pub line: u32,
    /// Its `///` comment.
    pub doc: String,
    /// What it may do, from the file's `//! effects:` line: every effect when the file
    /// declares none (FEEDBACK41.md, Q-476; FEEDBACK43.md, Q-489; branch feedback40-43).
    pub effects: crate::ast::Effects,
    /// What its `#[cfg(...)]` attributes say, each: its glue is built where it is (Q-813).
    pub cfg: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Parsed {
    /// The `[dependencies]` header's lines, as TOML.
    pub deps: String,
    pub exports: Vec<Export>,
    /// What cannot be exported, by line.
    pub problems: Vec<(u32, String)>,
    /// `//! effects: db, http` (or `none`): what its functions may do; `None` when not said.
    pub effects: Option<crate::ast::Effects>,
    /// What makes the file one Quillo does not load, by line: a function's `/// effects:` line
    /// that names an effect its file's line does not (FEEDBACK85.md, Q-1344; branch
    /// feedback82-85).
    pub errors: Vec<(u32, String)>,
}

/// A Rust file's text from where rustc starts reading it: past a byte order mark. Every reading
/// of a plugin's text starts here (its header's lines, `header_lines`; its functions, `parse`; the
/// build, which is given what `parse` read; the effects reading, `confirm::rust_code`, which skips
/// it as rustc does): the dependency lines were read on the raw text, where a mark made the first
/// line no comment and the header empty, while the build stripped the mark and built every
/// dependency, a `path` one too, under a source pin or a quillo.confirmed (FEEDBACK83.md, Q-1305,
/// found by the review of a6cee54; branch feedback82-85).
pub fn rust_text(src: &str) -> &str {
    src.strip_prefix('\u{FEFF}').unwrap_or(src)
}

/// Why what `cargo metadata` resolved for a pinned build (`metadata`, its JSON) may not be built held
/// to the plugin's SHA-256, if it may not: a package with no source (a folder) but the plugin's own
/// crate, which is the one whose manifest is `crate_dir`'s `Cargo.toml`, not one by its name; and a
/// package from git or a registry but crates.io's (FEEDBACK83.md, Q-1305, found by the review of
/// 47371f6; branch feedback82-85). Public so it is tested on its own.
pub fn packages_refused(metadata: &str, crate_dir: &Path) -> Option<String> {
    const CRATES_IO: &[&str] = &["registry+https://github.com/rust-lang/crates.io-index", "sparse+https://index.crates.io/"];
    let Ok(v) = serde_json::from_str::<serde_json::Value>(metadata) else { return Some("what cargo resolved, which cannot be read".to_string()) };
    let Some(packages) = v.get("packages").and_then(|p| p.as_array()).filter(|p| !p.is_empty()) else { return Some("no package".to_string()) };
    let root = crate_dir.join("Cargo.toml");
    let same = |a: &Path, b: &Path| a == b || a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(x, y)| x == y);
    let mut roots = 0;
    for p in packages {
        let name = crate::confirm::escaped(p.get("name").and_then(|n| n.as_str()).unwrap_or("a package with no name")).into_owned();
        match p.get("source").and_then(|s| s.as_str()) {
            None => {
                let at = p.get("manifest_path").and_then(|m| m.as_str()).unwrap_or("");
                if !same(Path::new(at), &root) {
                    return Some(format!("the package {} from a folder ({})", name, crate::confirm::escaped(at)));
                }
                roots += 1;
            }
            Some(s) if CRATES_IO.contains(&s) => {}
            Some(s) => return Some(format!("the package {} from {}", name, crate::confirm::escaped(s))),
        }
    }
    (roots != 1).then(|| "no package of the plugin's own".to_string())
}

/// Why the Cargo.lock a pinned build's cargo wrote, `lock`, may not be built held to the plugin's
/// SHA-256, if it may not: a package but the plugin's own crate (`own`) whose source is not
/// crates.io's index (`registry+https://github.com/rust-lang/crates.io-index`, or the sparse
/// index's `sparse+https://index.crates.io/`): one with no source (a folder: a `path`, a `[patch]`
/// to one), a git one, another registry. Judged where cargo acted, whatever the plugin's header
/// said and however it was read (FEEDBACK83.md, Q-1305, found by the review of a6cee54; branch
/// feedback82-85). Public so it is tested on its own.
pub fn lock_refused(lock: &str, own: &str) -> Option<String> {
    const CRATES_IO: &[&str] = &["registry+https://github.com/rust-lang/crates.io-index", "sparse+https://index.crates.io/"];
    let unquote = |v: &str| v.trim().trim_matches('"').to_string();
    let judge = |name: Option<String>, source: Option<String>| -> Option<String> {
        let name = name.unwrap_or_else(|| "a package with no name".to_string());
        match source {
            None if name == own => None,
            None => Some(format!("the package {} from a folder (it has no source in Cargo.lock)", crate::confirm::escaped(&name))),
            Some(s) if CRATES_IO.contains(&s.as_str()) => None,
            Some(s) => Some(format!("the package {} from {}", crate::confirm::escaped(&name), crate::confirm::escaped(&s))),
        }
    };
    let (mut name, mut source, mut in_package, mut packages) = (None, None, false, 0usize);
    for line in lock.lines().map(str::trim).chain(std::iter::once("[end]")) {
        if line.starts_with('[') {
            if in_package {
                packages += 1;
                if let Some(why) = judge(name.take(), source.take()) {
                    return Some(why);
                }
            }
            in_package = line == "[[package]]";
            (name, source) = (None, None);
        } else if in_package {
            if let Some(v) = line.strip_prefix("name = ") {
                name = Some(unquote(v));
            } else if let Some(v) = line.strip_prefix("source = ") {
                source = Some(unquote(v));
            }
        }
    }
    (packages == 0).then(|| "a Cargo.lock with no package in it".to_string())
}

/// The `//!` lines at the top of a file: each one's line (from 0) and its text after `//!` and one
/// space. Blank lines, plain `//` comments and block comments before and between them are passed
/// over, and in Rust (`rust`) `#![...]` and `/*! ... */` too; anything else ends them, a `///` line
/// among it, which is the first item's, and in Rust a `/** ... */`. Block comments are read as the
/// file's own lexer reads them, several on a line too: Rust's nest; Quillo's end at the first `*/`,
/// and `/**` and `/*!` are plain ones (src/lexer.rs, `skip_inline_ws`). A `.qwer` file's header,
/// and a main `.qwe` file's text for AI clients (`mcp::own_block`; FEEDBACK56.md, Part D; branch
/// feedback56; the block comments as the lexer reads them found in review, for `.qwer` files too,
/// where `/* a */ /* b` on one line left the second open unseen and `/*!` ended the header).
pub fn header_lines(src: &str, rust: bool) -> Vec<(usize, &str)> {
    // A Rust file's from where rustc starts (`rust_text`); a mark takes no line.
    let src = if rust { rust_text(src) } else { src };
    let mut out = Vec::new();
    // How deep in block comments a line starts (Quillo's: at most 1), and in an attribute.
    let (mut depth, mut attribute) = (0usize, false);
    for (n, line) in src.lines().enumerate() {
        // A licence line, a blank one or `#![allow(...)]` before it is no end of the header: Rust
        // takes `//!` lines after them, and the header was missed (FEEDBACK55.md, Q-814; branch
        // feedback55). A `///` line is the first item's.
        if attribute {
            attribute = !line.contains(']');
            continue;
        }
        let mut rest = line;
        loop {
            if depth > 0 {
                match comment_end(rest, &mut depth, rust) {
                    Some(after) => rest = after,
                    None => break,
                }
            }
            let t = rest.trim_start();
            if t.is_empty() {
                break;
            }
            if let Some(text) = t.strip_prefix("//") {
                if let Some(text) = text.strip_prefix('!') {
                    out.push((n, text.strip_prefix(' ').unwrap_or(text)));
                } else if text.starts_with('/') && !text.starts_with("//") {
                    return out;
                }
                break;
            }
            if let Some(after) = t.strip_prefix("/*") {
                // Rust's `/**` (not `/**/` or `/***`) is the first item's doc comment.
                if rust && after.starts_with('*') && !after.starts_with("*/") && !after.starts_with("**") {
                    return out;
                }
                depth = 1;
                rest = after;
                continue;
            }
            if rust && t.starts_with("#![") {
                attribute = !t[3..].contains(']');
                break;
            }
            return out;
        }
    }
    out
}

/// What of `s` follows the end of the block comment it is `depth` deep in, None when it does not
/// end there (`depth` then as deep as it is at the end of `s`). Rust's nest; Quillo's end at the
/// first `*/`.
fn comment_end<'a>(s: &'a str, depth: &mut usize, rust: bool) -> Option<&'a str> {
    let b = s.as_bytes();
    let mut i = 0;
    while i + 1 < b.len() {
        match (b[i], b[i + 1]) {
            (b'*', b'/') => {
                *depth -= 1;
                i += 2;
                if *depth == 0 {
                    return Some(&s[i..]);
                }
            }
            (b'/', b'*') if rust => {
                *depth += 1;
                i += 2;
            }
            _ => i += 1,
        }
    }
    None
}

/// Reads a `.qwer` file's header and its top-level `pub fn`s.
pub fn parse(src: &str) -> Parsed {
    let src = rust_text(src);
    let mut out = Parsed::default();
    // The header: `//!` lines at the top, from `[dependencies]` on.
    let mut in_deps = false;
    for (n, rest) in header_lines(src, true) {
        if let Some(list) = rest.trim().strip_prefix("effects:") {
            let mut mask = 0;
            for e in list.split(',').map(str::trim).filter(|e| !e.is_empty() && *e != "none") {
                // `db.analytics`: a database by its alias is the db effect.
                let base = e.split('.').next().unwrap_or(e);
                match crate::ast::effect_bit(base) {
                    0 => out.problems.push((n as u32 + 1, format!("`{}` is not an effect (they are {}, or none)", e, crate::ast::EFFECTS.join(", ")))),
                    b => mask |= b,
                }
            }
            out.effects = Some(mask);
            in_deps = false;
            continue;
        }
        if rest.trim().starts_with('[') {
            in_deps = rest.trim() == "[dependencies]";
            continue;
        }
        if in_deps {
            out.deps.push_str(rest);
            out.deps.push('\n');
        }
    }
    let b = src.as_bytes();
    let (mut i, mut depth, mut line) = (0usize, 0i32, 1u32);
    let mut doc = String::new();
    let mut cfg: Vec<String> = Vec::new();
    while i < b.len() {
        let c = b[i];
        // Comments: `///` above an item is its documentation.
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            let end = src[i..].find('\n').map_or(b.len(), |n| i + n);
            let text = &src[i..end];
            if depth == 0 && text.starts_with("///") && !text.starts_with("////") {
                doc.push_str(text[3..].strip_prefix(' ').unwrap_or(&text[3..]));
                doc.push('\n');
            }
            i = end;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let end = src[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
            line += src[i..end].matches('\n').count() as u32;
            i = end;
            continue;
        }
        if c == b'"' || raw_string_at(b, i) {
            let end = skip_string(src, i);
            line += src[i..end].matches('\n').count() as u32;
            i = end;
            continue;
        }
        if c == b'\'' {
            i = skip_char(b, i);
            continue;
        }
        // An attribute: a `pub fn`'s `#[cfg(...)]` goes on its glue too, which called a function
        // the build left out (FEEDBACK55.md, Q-813; branch feedback55).
        if depth == 0 && c == b'#' && matches!(b.get(i + 1), Some(b'[' | b'!')) {
            let open = if b[i + 1] == b'!' { i + 2 } else { i + 1 };
            if b.get(open) == Some(&b'[') {
                let end = attribute_end(src, open);
                let inner = if end > open + 1 && b[end - 1] == b']' { src[open + 1..end - 1].trim() } else { "" };
                if open == i + 1 {
                    if let Some(p) = inner.strip_prefix("cfg").map(str::trim_start).and_then(|r| r.strip_prefix('(')).and_then(|r| r.strip_suffix(')')) {
                        cfg.push(p.trim().to_string());
                    }
                }
                line += src[i..end].matches('\n').count() as u32;
                i = end;
                continue;
            }
        }
        match c {
            b'\n' => {
                line += 1;
                // A blank line between a comment and an item parts them.
                if src[i + 1..].starts_with('\n') {
                    doc.clear();
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    cfg.clear();
                }
            }
            _ => {}
        }
        if depth == 0 && c == b'p' && (i == 0 || !is_ident(b[i - 1])) && src[i..].starts_with("pub") && !b.get(i + 3).is_some_and(|x| is_ident(*x)) {
            match item(src, i + 3, line) {
                Some((Ok(mut e), end)) => {
                    e.line = line;
                    e.doc = std::mem::take(&mut doc).trim_end().to_string();
                    e.cfg = std::mem::take(&mut cfg);
                    line += src[i..end].matches('\n').count() as u32;
                    out.exports.push(e);
                    i = end;
                    continue;
                }
                Some((Err(msg), _)) => out.problems.push((line, msg)),
                None => {}
            }
            doc.clear();
            cfg.clear();
        }
        if depth == 0 && c == b';' {
            doc.clear();
            cfg.clear();
        }
        i += 1;
    }
    // What a type that cannot cross makes of an export: a problem, and not
    // exported.
    let mut keep = Vec::new();
    for e in std::mem::take(&mut out.exports) {
        if e.params.iter().any(|(_, t)| t.starts_with("&mut")) {
            out.problems.push((e.line, format!("`{}` is not exported: a `&mut` parameter would change nothing Quillo sees", e.name)));
            continue;
        }
        // What the glue cannot make from a value: a reference inside another type, or one that
        // lives longer than the call. `check` took them, and the build failed in Quillo's own
        // file (FEEDBACK55.md, Q-813 and Q-815; branch feedback55).
        if let Some((_, t)) = e.params.iter().find(|(_, t)| t.contains('\'') || t.trim_start_matches('&').contains('&')) {
            let hint = if t.contains('\'') { "take `&str` or `String`".to_string() } else { format!("take `{}`", owned(t)) };
            out.problems.push((e.line, format!("`{}` is not exported: a parameter of type `{}` cannot be made from a Quillo value: {}", e.name, t, hint)));
            continue;
        }
        // A word of Quillo's names no function a program can call (FEEDBACK55.md, Q-822; branch
        // feedback55).
        if crate::parser::KEYWORDS.contains(&e.name.as_str()) {
            out.problems.push((e.line, format!("`{}` is not exported: `{}` is a word of Quillo's, which no call can name, so rename it", e.name, e.name)));
            continue;
        }
        let bad = e.params.iter().map(|(_, t)| t.as_str()).chain(e.ret.as_deref()).find_map(|t| quillo_type(t).err());
        match bad {
            Some(msg) => out.problems.push((e.line, format!("`{}` is not exported: {}", e.name, msg))),
            None => {
                let file = out.effects.unwrap_or(crate::ast::ALL_EFFECTS);
                let (effects, doc) = own_effects(&e, file, out.effects.is_some(), &mut out);
                keep.push(Export { effects, doc, ..e });
            }
        }
    }
    out.exports = keep;
    out
}

/// A `pub fn`'s own `/// effects: fs` line: what it may do, within what its file's `//! effects:`
/// line says, and its documentation without that line. A file's line was for all of its functions,
/// so one that reached the network made every small helper beside it need `net` (FEEDBACK85.md,
/// Q-1344; branch feedback82-85). The line narrows, never widens: one that names an effect the
/// file's line does not is an error naming both, and the function keeps the file's.
fn own_effects(e: &Export, file: crate::ast::Effects, declared: bool, out: &mut Parsed) -> (crate::ast::Effects, String) {
    let mut doc = Vec::new();
    let mut own: Option<crate::ast::Effects> = None;
    for (k, l) in e.doc.lines().enumerate() {
        let Some(list) = l.trim().strip_prefix("effects:") else {
            doc.push(l);
            continue;
        };
        let at = e.line.saturating_sub(e.doc.lines().count() as u32) + k as u32;
        if own.is_some() {
            out.errors.push((at, format!("`{}` says its effects twice: one `/// effects:` line", e.name)));
            continue;
        }
        let mut mask = 0;
        for x in list.split(',').map(str::trim).filter(|x| !x.is_empty() && *x != "none") {
            match crate::ast::effect_bit(x.split('.').next().unwrap_or(x)) {
                0 => out.problems.push((at, format!("`{}` is not an effect (they are {}, or none)", x, crate::ast::EFFECTS.join(", ")))),
                b => mask |= b,
            }
        }
        let wider = mask & !file;
        if wider != 0 {
            let names = crate::ast::effect_names(wider);
            let theirs = if declared { crate::ast::effect_names(file).join(", ") } else { String::new() };
            out.errors.push((
                at,
                format!(
                    "`{}`'s `/// effects: {}` names {}, which the file's `//! effects: {}` does not: a function's line narrows its file's, never widens it",
                    e.name,
                    list.trim(),
                    names.join(", "),
                    if theirs.is_empty() { "none".to_string() } else { theirs }
                ),
            ));
            own = Some(file);
            continue;
        }
        own = Some(mask);
    }
    (own.unwrap_or(file), doc.join("\n").trim_end().to_string())
}

/// A type with each reference in it made a value of its own: `Option<&str>` is `Option<String>`,
/// `&[i64]` is `Vec<i64>` (Q-813).
fn owned(t: &str) -> String {
    let mut out = String::new();
    let mut rest = t;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = rest[at + 1..].trim_start();
        if let Some(r) = rest.strip_prefix("str").filter(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_')) {
            out.push_str("String");
            rest = r;
        } else if rest.starts_with('[') {
            // A slice, or an array, which cannot cross either: a Vec of what it holds.
            let close = matching(rest, 0).unwrap_or(rest.len() - 1);
            let inner = &rest[1..close];
            let mut depth = 0;
            let semi = inner.find(|c| {
                match c {
                    '[' | '<' | '(' => depth += 1,
                    ']' | '>' | ')' => depth -= 1,
                    _ => {}
                }
                depth == 0 && c == ';'
            });
            let item = inner[..semi.unwrap_or(inner.len())].trim();
            out.push_str(&format!("Vec<{}>", owned(&item)));
            rest = &rest[close + 1..];
        }
    }
    out.push_str(rest);
    out
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Whether a raw string starts at `i`: `r"`, `r#"` (as many `#`), or after a `b`, `br"`. `r#`
/// and a letter is a raw identifier, `r#type`, which was read as a string that never ended
/// and hid every `pub fn` after it (FEEDBACK55.md, Q-811; branch feedback55).
fn raw_string_at(b: &[u8], i: usize) -> bool {
    let starts_word = |at: usize| at == 0 || !is_ident(b[at - 1]);
    if b[i] != b'r' || !(starts_word(i) || (b[i - 1] == b'b' && starts_word(i - 1))) {
        return false;
    }
    let hashes = b[i + 1..].iter().take_while(|c| **c == b'#').count();
    b.get(i + 1 + hashes) == Some(&b'"')
}

fn skip_string(src: &str, i: usize) -> usize {
    let b = src.as_bytes();
    if b[i] == b'r' {
        let hashes = b[i + 1..].iter().take_while(|c| **c == b'#').count();
        let close = format!("\"{}", "#".repeat(hashes));
        let start = i + 1 + hashes + 1;
        return src.get(start..).and_then(|s| s.find(&close)).map_or(b.len(), |n| start + n + close.len());
    }
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'"' => return j + 1,
            _ => j += 1,
        }
    }
    b.len()
}

/// A character literal (`'a'`, `'\n'`), or a lifetime (`'a`).
fn skip_char(b: &[u8], i: usize) -> usize {
    if b.get(i + 1) == Some(&b'\\') {
        return b[i + 2..].iter().position(|c| *c == b'\'').map_or(b.len(), |n| i + 2 + n + 1);
    }
    // One character (perhaps several bytes) and a closing quote.
    let rest = std::str::from_utf8(&b[i + 1..]).ok().and_then(|s| s.chars().next());
    match rest {
        Some(ch) if b.get(i + 1 + ch.len_utf8()) == Some(&b'\'') => i + 1 + ch.len_utf8() + 1,
        _ => i + 1,
    }
}

/// After `pub` at depth 0: an exported function, a problem, or `None` for
/// other items (`pub struct`, `pub(crate) fn`, ...).
fn item(src: &str, from: usize, _line: u32) -> Option<(Result<Export, String>, usize)> {
    let rest = &src[from..];
    let words: Vec<&str> = rest.split_whitespace().take(3).collect();
    let (kind, after) = match words.as_slice() {
        ["fn", ..] => ("", rest.find("fn")? + 2),
        ["const", "fn", ..] => ("", rest.find("fn")? + 2),
        [w @ ("async" | "unsafe" | "extern"), ..] if words.contains(&"fn") => (*w, rest.find("fn")? + 2),
        _ => return None,
    };
    let at = from + after;
    let body = &src[at..];
    // `pub fn r#match()`: its name is `match` (Q-811).
    let named = body.trim_start();
    let named = named.strip_prefix("r#").unwrap_or(named);
    let name: String = named.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    if name.is_empty() {
        return None;
    }
    let name_end = at + body.find(&name)? + name.len();
    // The signature runs to the body's `{` (or a `;`), outside brackets: an
    // array type has a `;` of its own (FEEDBACK16.md, Q-142; branch feedback20-fixes).
    // Comments in it are not read: `// in cents` after a parameter, or `/* left */`, was read
    // as part of it (FEEDBACK55.md, Q-815; branch feedback55).
    let (mut depth, mut j, b) = (0, name_end, src.as_bytes());
    let mut sig = String::new();
    let sig_end = loop {
        let c = *b.get(j)?;
        if c == b'/' && b.get(j + 1) == Some(&b'/') {
            j = src[j..].find('\n').map_or(b.len(), |n| j + n);
            sig.push(' ');
            continue;
        }
        if c == b'/' && b.get(j + 1) == Some(&b'*') {
            j = src[j + 2..].find("*/").map_or(b.len(), |n| j + 2 + n + 2);
            sig.push(' ');
            continue;
        }
        match c {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b'{' | b';' if depth == 0 => break j,
            _ => {}
        }
        let ch = src[j..].chars().next()?;
        sig.push(ch);
        j += ch.len_utf8();
    };
    let end = if b[sig_end] == b'{' { block_end(src, sig_end) } else { sig_end + 1 };
    if !kind.is_empty() {
        return Some((Err(format!("`{}` is not exported: `{} fn` cannot be called from Quillo", name, kind)), end));
    }
    let sig = sig.trim();
    if sig.starts_with('<') || sig.contains(" where ") || sig.contains("impl ") {
        return Some((Err(format!("`{}` is not exported: a generic function has no one type to call it with", name)), end));
    }
    let Some(open) = sig.find('(') else { return Some((Err(format!("`{}`: cannot read its parameters", name)), end)) };
    let close = matching(sig, open)?;
    let mut params = Vec::new();
    for p in split_top(&sig[open + 1..close]) {
        let Some((pat, ty)) = p.split_once(':') else {
            return Some((Err(format!("`{}`: cannot read the parameter `{}`", name, p)), end));
        };
        let pat = pat.trim().trim_start_matches("mut ").trim();
        let pat = pat.strip_prefix("r#").unwrap_or(pat).to_string();
        params.push((pat, norm(ty)));
    }
    let ret = sig[close + 1..].trim().strip_prefix("->").map(norm).filter(|t| t != "()");
    Some((Ok(Export { name, params, ret, line: 0, doc: String::new(), effects: crate::ast::ALL_EFFECTS, cfg: Vec::new() }), end))
}

/// Where the attribute whose `[` is at `open` ends (past its `]`), strings and all.
fn attribute_end(src: &str, open: usize) -> usize {
    let b = src.as_bytes();
    let (mut i, mut depth) = (open, 0);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i = skip_string(src, i);
                continue;
            }
            b'r' if raw_string_at(b, i) => {
                i = skip_string(src, i);
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// Where the block opening at `open` ends (past its `}`).
fn block_end(src: &str, open: usize) -> usize {
    let b = src.as_bytes();
    let (mut i, mut depth) = (open, 0);
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = src[i..].find('\n').map_or(b.len(), |n| i + n);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = src[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
                continue;
            }
            b'"' => {
                i = skip_string(src, i);
                continue;
            }
            b'r' if raw_string_at(b, i) => {
                i = skip_string(src, i);
                continue;
            }
            b'\'' => {
                i = skip_char(b, i);
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

fn matching(s: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in s[open..].char_indices() {
        match c {
            '(' | '<' | '[' => depth += 1,
            ')' | '>' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits at commas outside `<>`, `()` and `[]`.
fn split_top(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth) = (Vec::new(), String::new(), 0);
    for c in s.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                if !cur.trim().is_empty() {
                    out.push(cur.trim().to_string());
                }
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// A type with its spaces taken out where Rust does not need them.
fn norm(t: &str) -> String {
    let mut s = t.split_whitespace().collect::<Vec<_>>().join(" ");
    for (a, b) in [(" <", "<"), ("< ", "<"), (" >", ">"), (" ,", ","), ("& ", "&"), (" ::", "::"), (":: ", "::"), ("[ ", "["), (" ]", "]")] {
        while s.contains(a) {
            s = s.replace(a, b);
        }
    }
    s.replace(",", ", ").replace(",  ", ", ")
}

/// The Quillo type a Rust type crosses as, for the checker.
pub fn quillo_type(t: &str) -> Result<String, String> {
    let t = t.trim();
    let t = t.strip_prefix('&').map_or(t, str::trim);
    // `&'static str`, as a function gives it back, is a `&str` (FEEDBACK55.md, Q-815; branch
    // feedback55); a parameter that borrows for a lifetime is refused before this.
    let t = t.strip_prefix("'static").map_or(t, str::trim);
    // `std::io::Result<String>`, `std::vec::Vec<i64>`: the type by its own name, as a type
    // without `<>` is (Q-815).
    let unpathed;
    let t = match t.find('<') {
        Some(lt) if t[..lt].contains("::") => {
            unpathed = format!("{}{}", t[..lt].rsplit("::").next().unwrap_or(""), &t[lt..]);
            unpathed.as_str()
        }
        _ => t,
    };
    let inner = |t: &str, head: &str| t.strip_prefix(head).and_then(|r| r.strip_suffix('>')).map(str::to_string);
    let last = t.rsplit("::").next().unwrap_or(t);
    Ok(match last {
        "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64" | "usize" => "int".into(),
        "f32" | "f64" => "float".into(),
        "bool" => "bool".into(),
        "String" | "str" | "char" => "str".into(),
        "()" => "null".into(),
        "Value" => "any".into(),
        // A slice is made from a list; an array has a length no list promises
        // (FEEDBACK16.md, Q-142; branch feedback20-fixes).
        _ if t.starts_with('[') && t.contains(';') => return Err(format!("the fixed-size array `{}` cannot cross between Rust and Quillo: take a slice or a Vec", t)),
        _ if t.starts_with('[') => "list".into(),
        _ => {
            if let Some(x) = inner(t, "Option<") {
                let q = quillo_type(&x)?;
                return Ok(if q == "any" || q.ends_with("| null") { q } else { format!("{} | null", q) });
            }
            if let Some(x) = inner(t, "Result<") {
                let parts = split_top(&x);
                let ok = quillo_type(parts.first().map_or("()", |s| s.as_str()))?;
                return Ok(format!("{} | error(str)", ok));
            }
            for h in ["Vec<", "VecDeque<", "std::collections::VecDeque<"] {
                if let Some(x) = inner(t, h) {
                    quillo_type(&x)?;
                    return Ok("list".into());
                }
            }
            for h in ["HashMap<", "BTreeMap<", "std::collections::HashMap<", "std::collections::BTreeMap<"] {
                if let Some(x) = inner(t, h) {
                    let parts = split_top(&x);
                    // `std::string::String` too (Q-815).
                    if parts.first().map(|k| k.rsplit("::").next().unwrap_or(k)) != Some("String") {
                        return Err(format!("a map's keys are text: {} must have String keys", t));
                    }
                    quillo_type(parts.get(1).map_or("()", |s| s.as_str()))?;
                    return Ok("map".into());
                }
            }
            return Err(format!(
                "`{}` cannot cross between Rust and Quillo (numbers, bool, String, Vec, HashMap<String, _>, Option, Result and serde_json::Value can)",
                t
            ));
        }
    })
}

// ---- the crate around it ---------------------------------------------------------

/// The Rust that turns Quillo's values (as JSON) into an exported
/// function's arguments, and its result back.
const RUNTIME: &str = r#"
mod __quillo {
    use serde_json::Value;
    use std::collections::{BTreeMap, HashMap, VecDeque};

    /// A float JSON has no number for (NaN, an infinity), as Quillo sends it, and is sent it.
    pub const SPECIAL: &str = "\u{0}f64";
    fn special(v: &Value) -> Option<f64> {
        match v {
            Value::Object(o) if o.len() == 1 => match o.get(SPECIAL)?.as_str()? {
                "NaN" => Some(f64::NAN),
                "inf" => Some(f64::INFINITY),
                "-inf" => Some(f64::NEG_INFINITY),
                _ => None,
            },
            _ => None,
        }
    }

    fn kind(v: &Value) -> &'static str {
        if special(v).is_some() {
            return "float";
        }
        match v {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(n) if n.is_f64() => "float",
            Value::Number(_) => "int",
            Value::String(_) => "str",
            Value::Array(_) => "list",
            Value::Object(_) => "map",
        }
    }

    pub trait FromQ: Sized {
        fn from_q(v: Value) -> Result<Self, String>;
    }
    pub trait ToQ {
        fn to_q(self) -> Result<Value, String>;
    }

    macro_rules! ints {
        ($($t:ty),*) => {$(
            impl FromQ for $t {
                fn from_q(v: Value) -> Result<Self, String> {
                    match &v {
                        Value::Number(n) if !n.is_f64() => n.as_i64().and_then(|i| <$t>::try_from(i).ok())
                            .or_else(|| n.as_u64().and_then(|i| <$t>::try_from(i).ok()))
                            .ok_or_else(|| format!("!does not fit in {}: {}", stringify!($t), n)),
                        _ => Err(format!("int, got {}", kind(&v))),
                    }
                }
            }
            impl ToQ for $t {
                fn to_q(self) -> Result<Value, String> {
                    i64::try_from(self).map(Value::from).map_err(|_| format!("{}, which is too large for Quillo's int: give it back as text", self))
                }
            }
        )*};
    }
    ints!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

    impl FromQ for f64 {
        fn from_q(v: Value) -> Result<Self, String> {
            if let Some(f) = special(&v) {
                return Ok(f);
            }
            v.as_f64().ok_or_else(|| format!("float, got {}", kind(&v)))
        }
    }
    impl FromQ for f32 {
        fn from_q(v: Value) -> Result<Self, String> {
            f64::from_q(v).map(|f| f as f32)
        }
    }
    impl ToQ for f64 {
        fn to_q(self) -> Result<Value, String> {
            Ok(match serde_json::Number::from_f64(self) {
                Some(n) => Value::Number(n),
                None => {
                    let mut o = serde_json::Map::new();
                    o.insert(SPECIAL.to_string(), Value::from(if self.is_nan() { "NaN" } else if self > 0.0 { "inf" } else { "-inf" }));
                    Value::Object(o)
                }
            })
        }
    }
    impl ToQ for f32 {
        fn to_q(self) -> Result<Value, String> {
            (self as f64).to_q()
        }
    }
    impl FromQ for bool {
        fn from_q(v: Value) -> Result<Self, String> {
            v.as_bool().ok_or_else(|| format!("bool, got {}", kind(&v)))
        }
    }
    impl ToQ for bool {
        fn to_q(self) -> Result<Value, String> {
            Ok(Value::Bool(self))
        }
    }
    impl FromQ for String {
        fn from_q(v: Value) -> Result<Self, String> {
            match v {
                Value::String(s) => Ok(s),
                v => Err(format!("str, got {}", kind(&v))),
            }
        }
    }
    impl FromQ for char {
        fn from_q(v: Value) -> Result<Self, String> {
            let s = String::from_q(v)?;
            let mut c = s.chars();
            match (c.next(), c.next()) {
                (Some(ch), None) => Ok(ch),
                _ => Err(format!("one character, got {:?}", s)),
            }
        }
    }
    impl ToQ for String {
        fn to_q(self) -> Result<Value, String> {
            Ok(Value::String(self))
        }
    }
    impl ToQ for &str {
        fn to_q(self) -> Result<Value, String> {
            Ok(Value::String(self.to_string()))
        }
    }
    impl ToQ for char {
        fn to_q(self) -> Result<Value, String> {
            Ok(Value::String(self.to_string()))
        }
    }
    impl ToQ for () {
        fn to_q(self) -> Result<Value, String> {
            Ok(Value::Null)
        }
    }
    impl FromQ for Value {
        fn from_q(v: Value) -> Result<Self, String> {
            Ok(v)
        }
    }
    impl ToQ for Value {
        fn to_q(self) -> Result<Value, String> {
            Ok(self)
        }
    }
    impl<T: FromQ> FromQ for Option<T> {
        fn from_q(v: Value) -> Result<Self, String> {
            if v.is_null() { Ok(None) } else { T::from_q(v).map(Some) }
        }
    }
    impl<T: ToQ> ToQ for Option<T> {
        fn to_q(self) -> Result<Value, String> {
            match self {
                Some(x) => x.to_q(),
                None => Ok(Value::Null),
            }
        }
    }
    impl<T: FromQ> FromQ for Vec<T> {
        fn from_q(v: Value) -> Result<Self, String> {
            match v {
                // "does not fit" keeps its mark in front (FEEDBACK55.md, Q-822; branch feedback55).
                Value::Array(a) => a.into_iter().enumerate().map(|(i, x)| T::from_q(x).map_err(|e| match e.strip_prefix('!') {
                    Some(e) => format!("!{} (item {})", e, i),
                    None => format!("a list of {} (item {})", e, i),
                })).collect(),
                v => Err(format!("list, got {}", kind(&v))),
            }
        }
    }
    impl<T: FromQ> FromQ for VecDeque<T> {
        fn from_q(v: Value) -> Result<Self, String> {
            Vec::from_q(v).map(VecDeque::from)
        }
    }
    impl<T: ToQ> ToQ for Vec<T> {
        fn to_q(self) -> Result<Value, String> {
            self.into_iter().map(ToQ::to_q).collect::<Result<Vec<_>, _>>().map(Value::Array)
        }
    }
    impl<T: ToQ> ToQ for VecDeque<T> {
        fn to_q(self) -> Result<Value, String> {
            self.into_iter().collect::<Vec<_>>().to_q()
        }
    }
    macro_rules! maps {
        ($($m:ident),*) => {$(
            impl<T: FromQ> FromQ for $m<String, T> {
                fn from_q(v: Value) -> Result<Self, String> {
                    match v {
                        Value::Object(o) => o.into_iter().map(|(k, x)| T::from_q(x).map(|x| (k, x))).collect(),
                        v => Err(format!("map, got {}", kind(&v))),
                    }
                }
            }
            impl<T: ToQ> ToQ for $m<String, T> {
                fn to_q(self) -> Result<Value, String> {
                    let mut o = serde_json::Map::new();
                    for (k, x) in self {
                        o.insert(k, x.to_q()?);
                    }
                    Ok(Value::Object(o))
                }
            }
        )*};
    }
    maps!(HashMap, BTreeMap);

    /// What a function gives back: a value, or (from a `Result`) an error.
    pub trait Back {
        fn back(self) -> Result<Result<Value, String>, String>;
    }
    impl<T: ToQ> Back for T {
        fn back(self) -> Result<Result<Value, String>, String> {
            self.to_q().map(Ok)
        }
    }
    impl<T: ToQ, E: std::fmt::Display> Back for Result<T, E> {
        fn back(self) -> Result<Result<Value, String>, String> {
            match self {
                Ok(x) => x.to_q().map(Ok),
                Err(e) => Ok(Err(e.to_string())),
            }
        }
    }

    pub fn arg<T: FromQ>(args: &mut Vec<Value>, i: usize, f: &str, name: &str) -> Result<T, String> {
        let v = args.get_mut(i).map(Value::take).unwrap_or(Value::Null);
        // "does not fit" reads as itself, not after "must be" (FEEDBACK27.md, Q-328; branch
        // feedback27-35-fixes).
        T::from_q(v).map_err(|e| match e.strip_prefix('!') {
            Some(e) => format!("`{}`: argument `{}` {}", f, name, e),
            None => format!("`{}`: argument `{}` must be {}", f, name, e),
        })
    }

    /// Runs a call: `{"ok": v}`, `{"err": "..."}` (an error value),
    /// `{"bad": "..."}` (arguments it cannot take) or `{"panic": "..."}`.
    pub fn run(f: impl FnOnce() -> Result<Result<Value, String>, String>) -> Vec<u8> {
        let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
            Ok(Ok(Ok(v))) => serde_json::json!({ "ok": v }),
            Ok(Ok(Err(e))) => serde_json::json!({ "err": e }),
            Ok(Err(e)) => serde_json::json!({ "bad": e }),
            Err(p) => {
                let msg = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "a panic".into());
                serde_json::json!({ "panic": msg })
            }
        };
        serde_json::to_vec(&out).unwrap_or_default()
    }
}
"#;

/// The crate's `lib.rs`: the file as a module, and a function per export.
fn glue(qwer: &Path, exports: &[Export]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(s, "// Made by Quillo from {}; changes here are lost.", qwer.display());
    s.push_str("#![allow(dead_code, unused_imports, unused_mut, clippy::all)]\n");
    let _ = writeln!(s, "#[path = {:?}]\nmod user;\n{}", qwer.display().to_string(), RUNTIME);
    s.push_str("#[no_mangle]\npub extern \"C\" fn quillo_native_abi() -> u32 { 1 }\n");
    let _ = writeln!(s, "#[no_mangle]\npub extern \"C\" fn quillo_native_count() -> u32 {{ {} }}", exports.len());
    s.push_str(
        "#[no_mangle]\npub unsafe extern \"C\" fn quillo_native_free(p: *mut u8, len: usize) {\n    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)));\n}\n",
    );
    // Its `a` is unused when no function takes anything: the warning showed in every failed
    // build of such a file (FEEDBACK55.md, Q-822; branch feedback55).
    s.push_str("#[no_mangle]\n#[allow(unused_variables)]\npub unsafe extern \"C\" fn quillo_native_call(index: u32, args: *const u8, len: usize, out_len: *mut usize) -> *mut u8 {\n");
    s.push_str("    let input = std::slice::from_raw_parts(args, len);\n");
    s.push_str("    let out = __quillo::run(|| {\n");
    s.push_str("        let mut a: Vec<serde_json::Value> = serde_json::from_slice(input).map_err(|e| e.to_string())?;\n");
    s.push_str("        match index {\n");
    for (i, e) in exports.iter().enumerate() {
        // Built where its `#[cfg(...)]` says, and said to be left out elsewhere (Q-813).
        let only = (!e.cfg.is_empty()).then(|| format!("all({})", e.cfg.join(", ")));
        if let Some(only) = &only {
            let _ = writeln!(s, "            #[cfg({})]", only);
        }
        let _ = writeln!(s, "            {} => {{", i);
        let mut call_args = Vec::new();
        for (j, (pname, ty)) in e.params.iter().enumerate() {
            // Each argument's type is the function's, which Rust infers from the call: this file
            // is outside the user's module, where its `use` lines (`use serde_json::Value`) do
            // not reach (FEEDBACK46.md, Q-530; branch feedback40-43). A reference is made from a
            // value of its own; only `&str` and `&[T]` need theirs named, and neither needs a
            // name of the file's.
            let (owned, call) = match ty.strip_prefix('&').map(str::trim) {
                Some("str") => (": String", format!("&a{}", j)),
                Some(t) if t.starts_with('[') && t.ends_with(']') => (": Vec<_>", format!("a{}.as_slice()", j)),
                Some(_) => ("", format!("&a{}", j)),
                None => ("", format!("a{}", j)),
            };
            let _ = writeln!(s, "                let a{}{} = __quillo::arg(&mut a, {}, {:?}, {:?})?;", j, owned, j, e.name, pname);
            call_args.push(call);
        }
        // By its raw name, which any function's is, `match` too (Q-811).
        let _ = writeln!(s, "                __quillo::Back::back(user::r#{}({}))", e.name, call_args.join(", "));
        s.push_str("            }\n");
        if let Some(only) = &only {
            let why = format!("`{}`: it is not in this build, as its #[cfg({})] leaves it out", e.name, e.cfg.join(")] #[cfg("));
            let _ = writeln!(s, "            #[cfg(not({}))]\n            {} => Err({:?}.to_string()),", only, i, why);
        }
    }
    s.push_str("            _ => Err(\"no such function\".to_string()),\n        }\n    });\n");
    s.push_str("    let b = out.into_boxed_slice();\n    *out_len = b.len();\n    Box::into_raw(b) as *mut u8\n}\n");
    s
}

fn manifest(crate_name: &str, deps: &str) -> String {
    format!("{}[profile.release]\npanic = \"unwind\"\n\n[workspace]\n", package(crate_name, deps, "lib.rs"))
}

/// A crate's package, library and dependencies; `lib`: where its code is. `build = false`: cargo
/// runs a `build.rs` it finds beside the manifest, and Quillo writes none (FEEDBACK71.md, Q-983;
/// branch security).
fn package(crate_name: &str, deps: &str, lib: &str) -> String {
    let mut deps = deps.to_string();
    if !deps.lines().any(|l| l.trim_start().starts_with("serde_json")) {
        deps.push_str("serde_json = \"1\"\n");
    }
    format!(
        "[package]\nname = \"{}\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\nbuild = false\n\n[lib]\ncrate-type = [\"cdylib\"]\npath = {:?}\n\n[dependencies]\n{}\n",
        crate_name, lib, deps
    )
}

// ---- building ---------------------------------------------------------------------

/// Quillo's cache: the crates it makes, and their shared build directory. Cargo runs what it
/// finds there, so no other user may write in any folder of it, nor rename a folder above it
/// (FEEDBACK71.md, Q-983; branch security):
///
/// - Every folder above the cache, to `/`, is root's or the user's, and no other user may write
///   in it unless it is sticky (`/tmp`), as OpenSSH asks of a home (`safe_above`): another account
///   that could write in `~/.cache` could rename `~/.cache/quillo` and put a link there between the
///   checks and the build. One inside HOME that the user owns has those write bits taken off;
///   HOME itself, or a folder outside it, is refused. This comes before anything is changed.
/// - Each folder Quillo names, from the cache's own (`quillo`, or `QUILLO_NATIVE_CACHE`'s) to a
///   crate's, the build's and a workspace's, is made for its user alone (0700), and is asked of
///   itself, not of where a link leads (`cache_folder`): a link is refused, as `crates/<name>`
///   leading to another folder had its files deleted and the crate written there; so is a folder
///   another user owns. `QUILLO_NATIVE_CACHE` itself may be a link the person made.
/// - Under HOME, XDG_CACHE_HOME or the temporary folder, one the user owns that others could
///   write in (a umask of 002; on macOS every account's group is `staff`) is made 0700 by Quillo,
///   and what another user may have put in it is taken away: the crates, the build and the
///   workspaces, built again once. Under `QUILLO_NATIVE_CACHE`, which may hold the person's own
///   files, nothing is changed: such a folder is refused, with the `chmod` that makes it safe.
/// - On a filesystem that keeps no permissions (exFAT, DrvFs), where a folder stays 0777 after
///   it is made 0700, nothing is taken away, which every build would otherwise do; it is said
///   once.
/// - Where neither XDG_CACHE_HOME nor HOME is set (a system service, a cleaned CGI environment), it
///   was `quillo/native` in the temporary folder, `/tmp` on Linux, which any local user could make
///   first with a `build.rs` in it; it is now `quillo-<uid>` there, and one that cannot be made is
///   refused at once, as a link there could lead somewhere by the time it is used.
/// - On Windows the folder in the temporary folder is named for the user, `quillo-<username>`: a
///   service running as SYSTEM or LocalService has `C:\Windows\Temp`, which other accounts share.
///   Its permissions are ACLs, which nothing here asks: SYSTEM's name there is `MACHINE$`, and the
///   folder's owner is not checked.
fn cache_dir() -> Result<Cache, String> {
    let absolute = |p: PathBuf| std::path::absolute(&p).unwrap_or(p);
    if let Ok(d) = std::env::var("QUILLO_NATIVE_CACHE") {
        let d = absolute(PathBuf::from(d));
        safe_above(&d)?;
        cache_folder(&d, true, Kind::Named)?;
        return Ok(Cache { native: d, kind: Kind::UnderNamed });
    }
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")));
    let (root, kind) = match base {
        Some(b) => (absolute(b.join("quillo")), Kind::Home),
        None => (absolute(std::env::temp_dir().join(temp_name())), Kind::Shared),
    };
    safe_above(&root)?;
    let opened = cache_folder(&root, true, kind)? == Made::Opened;
    let native = root.join("native");
    if cache_folder(&native, false, kind)? == Made::Opened || opened {
        empty_builds(&native)?;
    }
    Ok(Cache { native, kind: Kind::Home })
}

/// The cache's `native` folder, and how the folders under it are taken (`Kind::Home`, or
/// `Kind::UnderNamed` under `QUILLO_NATIVE_CACHE`).
struct Cache {
    native: PathBuf,
    kind: Kind,
}

/// The cache's folder in the temporary folder: the user's own by name.
fn temp_name() -> String {
    #[cfg(unix)]
    return format!("quillo-{}", unsafe { libc::geteuid() });
    #[cfg(not(unix))]
    {
        let user: String = std::env::var("USERNAME").unwrap_or_default().chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
        if user.is_empty() { "quillo".to_string() } else { format!("quillo-{}", user) }
    }
}

/// The folder `parts` under the cache, each folder on the way taken as `cache_folder` takes it,
/// and emptied when others could write in it. One that cannot be made is said, as before, by the
/// last: `cannot make <it>: <why>`.
fn cache_sub(cache: &Cache, parts: &[&str]) -> Result<PathBuf, String> {
    let mut p = cache.native.clone();
    let mut last = Made::Fine;
    for part in parts {
        p.push(part);
        last = cache_folder(&p, false, cache.kind)?;
        if last == Made::Opened {
            empty_folder(&p)?;
        }
    }
    match last {
        Made::NotMade(why) => Err(format!("cannot make {}: {}", p.display(), why)),
        _ => Ok(p),
    }
}

/// Where a folder of the cache is: named by the person (`QUILLO_NATIVE_CACHE`, which may be a
/// link of theirs) or under it, in their home, or in a temporary folder other users share.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Named,
    UnderNamed,
    Home,
    Shared,
}

/// What `cache_folder` found.
#[derive(PartialEq)]
enum Made {
    /// Made now, or there and the user's alone (or on a filesystem that keeps no permissions).
    Fine,
    /// There, and others could write in it: now the user's alone, and to be emptied.
    Opened,
    /// Not made, and why: said by what is made in it next (in a shared folder, refused at once).
    NotMade(String),
}

/// Checks the folders above the cache folder `root`, to `/`, the way OpenSSH's StrictModes checks
/// a home: each by the path given and by the real one a link leads to, root's or the user's, and
/// writable by no one else unless sticky. One inside HOME (HOME itself not) that the user owns has
/// the group's and others' write bits taken off; any other is refused (FEEDBACK71.md, Q-983, found
/// in review; branch security).
#[cfg(unix)]
fn safe_above(root: &Path) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let me = unsafe { libc::geteuid() };
    let home = std::env::var_os("HOME").and_then(|h| Path::new(&h).canonicalize().ok());
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |from: Option<&Path>| {
        for d in from.into_iter().flat_map(Path::ancestors) {
            if !d.as_os_str().is_empty() && !dirs.iter().any(|x| x == d) {
                dirs.push(d.to_path_buf());
            }
        }
    };
    let parent = root.parent();
    // Each entry of the path as given, the cache's own among them, asked without following it: a
    // link there is its owner's to point elsewhere after this check, so one another user owns
    // (made first in a sticky `/tmp`, say) is refused, whatever it leads to now (FEEDBACK71.md,
    // Q-983, found in review; branch security).
    for entry in root.ancestors().filter(|e| !e.as_os_str().is_empty()) {
        if let Ok(m) = std::fs::symlink_metadata(entry) {
            if m.file_type().is_symlink() {
                link_on_the_way(entry, m.uid(), me)?;
            }
        }
    }
    add(parent);
    add(parent.and_then(|p| p.canonicalize().ok()).as_deref());
    add(root.canonicalize().ok().as_deref().and_then(Path::parent));
    for d in dirs {
        // Not there yet: made by Quillo, for the user alone.
        let Ok(meta) = std::fs::metadata(&d) else { continue };
        if meta.uid() != 0 && meta.uid() != me {
            return Err(format!("{}, above the plugin cache, belongs to another user (uid {}): nothing is built there; set QUILLO_NATIVE_CACHE to a folder of your own", d.display(), meta.uid()));
        }
        let mode = meta.mode() & 0o7777;
        if mode & 0o022 == 0 || mode & 0o1000 != 0 {
            continue;
        }
        let real = d.canonicalize().unwrap_or_else(|_| d.clone());
        // By whichever name each is given: HOME named `/System/Volumes/Data/Users/x` was not
        // HOME to `/Users/x` (FEEDBACK82.md, Q-1285, found by the coverage tests; branch
        // feedback82-85).
        let inside_home = home.as_ref().is_some_and(|h| crate::statics::rel_in(&real, h).is_some_and(|rest| !rest.as_os_str().is_empty()));
        if !(inside_home && meta.uid() == me) {
            return Err(format!("{}, above the plugin cache, can be written by other users (mode {:o}), who could put a folder of theirs in the cache's place: nothing is built there; `chmod go-w {}` makes it safe", d.display(), mode & 0o777, d.display()));
        }
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(mode & !0o022)).map_err(|e| format!("{}, above the plugin cache, can be written by other users (mode {:o}) and cannot be changed ({}): nothing is built there", d.display(), mode & 0o777, e))?;
        if std::fs::metadata(&d).is_ok_and(|m| m.mode() & 0o022 != 0) {
            no_permissions(&d);
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn safe_above(_root: &Path) -> Result<(), String> {
    Ok(())
}

/// Whether a link at `entry` on the way to the cache, owned by `owner`, may be taken: only one
/// root or the user (`me`) owns, as no one else can point it elsewhere then.
#[cfg(any(unix, test))]
fn link_on_the_way(entry: &Path, owner: u32, me: u32) -> Result<(), String> {
    if owner == 0 || owner == me {
        return Ok(());
    }
    let to = std::fs::read_link(entry).map(|t| format!(", `{}`", t.display())).unwrap_or_default();
    Err(format!("{}, on the way to the plugin cache, is a link another user owns (uid {}), who could point it elsewhere: nothing is built there; name the folder it leads to{} instead, or set QUILLO_NATIVE_CACHE to a folder of your own", entry.display(), owner, to))
}

/// Says once that the cache is on a filesystem that keeps no permissions.
fn no_permissions(dir: &Path) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("quillo: the cache is on a filesystem without permissions: {} stays writable by every user whatever is asked of it, so what is built there is no more private than that filesystem; set QUILLO_NATIVE_CACHE to a folder on another", dir.display());
    }
}

/// Makes `dir` for its user alone (0700, the folders above it too with `parents`), or takes it
/// when it is there: refused when it is a link (but a `Named` one), not a folder, or another
/// user's. One that others could write in is made the user's alone (`Made::Opened`), but under
/// `QUILLO_NATIVE_CACHE`, where it is refused. Asked of the folder itself, so a link is never
/// followed into.
#[cfg(unix)]
fn cache_folder(dir: &Path, parents: bool, kind: Kind) -> Result<Made, String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let refuse = |why: String, then: &str| Err(format!("the plugin cache {} {}: nothing is built there{}", dir.display(), why, then));
    if let Err(e) = std::fs::DirBuilder::new().recursive(parents).mode(0o700).create(dir) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return if kind == Kind::Shared { refuse(format!("cannot be made ({})", e), "") } else { Ok(Made::NotMade(e.to_string())) };
        }
    }
    let meta = match if kind == Kind::Named { std::fs::metadata(dir) } else { std::fs::symlink_metadata(dir) } {
        Ok(m) => m,
        Err(e) if kind == Kind::Shared => return refuse(format!("cannot be read ({})", e), ""),
        Err(e) => return Ok(Made::NotMade(e.to_string())),
    };
    if meta.file_type().is_symlink() {
        // The cache's own folder in HOME, a link the person made: QUILLO_NATIVE_CACHE says where
        // it is instead.
        if kind == Kind::Home && parents {
            let to = std::fs::read_link(dir).map(|t| format!(" ({})", t.display())).unwrap_or_default();
            return refuse("is a link".into(), &format!("; set QUILLO_NATIVE_CACHE to the folder it leads to{} instead", to));
        }
        return refuse("is a link".into(), "; remove it, and a folder of your own is made");
    }
    if !meta.is_dir() {
        return refuse("is not a folder".into(), "");
    }
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me {
        return refuse(format!("belongs to another user (uid {}, this is {})", meta.uid(), me), "; set QUILLO_NATIVE_CACHE to a folder of your own");
    }
    let mode = meta.mode() & 0o777;
    if matches!(kind, Kind::Named | Kind::UnderNamed) {
        // The person's folder: what is in it is theirs, so nothing is changed or taken away.
        return if mode & 0o022 != 0 {
            refuse(format!("can be written by other users (mode {:o})", mode), &format!("; `chmod go-w {}` makes it yours alone", dir.display()))
        } else {
            Ok(Made::Fine)
        };
    }
    if mode & 0o077 == 0 {
        return Ok(Made::Fine);
    }
    // Its own, so the user may: no one else reads or enters it from now on.
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("the plugin cache {} can be written by other users (mode {:o}) and cannot be made yours alone ({}): nothing is built there", dir.display(), mode, e))?;
    // A filesystem that keeps no permissions says the same after: nothing to take away, as
    // nothing would ever stay away.
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.mode() & 0o077 != 0) {
        no_permissions(dir);
        return Ok(Made::Fine);
    }
    Ok(if mode & 0o022 != 0 { Made::Opened } else { Made::Fine })
}

#[cfg(not(unix))]
fn cache_folder(dir: &Path, parents: bool, _kind: Kind) -> Result<Made, String> {
    let made = if parents { std::fs::create_dir_all(dir) } else { std::fs::create_dir(dir) };
    match made {
        Err(e) if !dir.is_dir() => Ok(Made::NotMade(e.to_string())),
        _ => Ok(Made::Fine),
    }
}

/// Takes away the cache's crates, builds and workspaces under `native`, a folder others could
/// write in: built again once. Nothing else there is touched.
fn empty_builds(native: &Path) -> Result<(), String> {
    for name in ["crates", "target", "check-target", "workspaces"] {
        let p = native.join(name);
        let gone = match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p),
            Ok(_) => std::fs::remove_file(&p),
            Err(_) => continue,
        };
        gone.map_err(|err| format!("cannot remove {}, which another user could have written: {}", p.display(), err))?;
    }
    Ok(())
}

/// Takes away all that is in `dir`, a link as a link: what another user may have put there.
fn empty_folder(dir: &Path) -> Result<(), String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Ok(()) };
    for e in rd.flatten() {
        let p = e.path();
        let gone = if e.file_type().is_ok_and(|k| k.is_dir()) { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        gone.map_err(|err| format!("cannot remove {}, which another user could have written: {}", p.display(), err))?;
    }
    Ok(())
}

/// The cargo to run, as a whole path, since cargo runs elsewhere (`cargo_dir`): `$CARGO`, or
/// `cargo`, a bare name found on the PATH as it reads from this folder, a relative entry of it
/// among them (FEEDBACK71.md, Q-983, found in review; branch security). One not found is left
/// bare, for the start to say so.
fn cargo_program() -> PathBuf {
    let given = std::env::var_os("CARGO").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("cargo"));
    if given.components().count() > 1 {
        return std::path::absolute(&given).unwrap_or(given);
    }
    let names: Vec<PathBuf> = if cfg!(windows) && given.extension().is_none() { vec![given.with_extension("exe"), given.clone()] } else { vec![given.clone()] };
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let dir = if dir.as_os_str().is_empty() { PathBuf::from(".") } else { dir };
        for n in &names {
            let p = dir.join(n);
            if runnable(&p) {
                return std::path::absolute(&p).unwrap_or(p);
            }
        }
    }
    given
}

/// Whether `p` is a file this user may run.
fn runnable(p: &Path) -> bool {
    #[cfg(unix)]
    return std::fs::metadata(p).is_ok_and(|m| m.is_file() && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0);
    #[cfg(not(unix))]
    return p.is_file();
}

/// Where cargo runs: a folder no other user may write in. Cargo reads `.cargo/config.toml`, and
/// rustup `rust-toolchain.toml`, from the folder it runs in and every folder above it, and a
/// program in `/tmp` had `/tmp/.cargo/config.toml`, anyone's, read for its build (FEEDBACK71.md,
/// Q-983, found in review; branch security). So a program's own `.cargo/config.toml` and
/// `rust-toolchain.toml` no longer reach its plugins' builds either. `/` is root's; on Windows,
/// the user's profile.
fn cargo_dir() -> PathBuf {
    #[cfg(unix)]
    return PathBuf::from("/");
    #[cfg(not(unix))]
    return std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
}

fn stem(qwer: &Path) -> String {
    let s: String = qwer.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default().chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("q{}", s)
    } else {
        s
    }
}

/// What a file's libraries are named by: its stem, and a hash of its whole name, so `x.rs` and
/// `x.qwer`, `a-b.rs` and `a_b.rs`, or `Img.rs` and `img.rs` each keep a library and a lock line
/// of their own, where each build deleted the other's (FEEDBACK55.md, Q-812; branch feedback55).
/// And the glue's version, so a build lets go of only its own version's libraries: another
/// Quillo's stay, and run when it comes back.
fn lib_stem(qwer: &Path) -> String {
    let whole = qwer.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{}-{}-g{}", stem(qwer), &hex_hash(&[whole.as_bytes()])[..8], GLUE_VERSION)
}

/// Where a Quillo of the first glue built the library of this content, named by the stem alone.
fn first_glue_lib(qwer: &Path, src: &str) -> PathBuf {
    let abs = qwer.canonicalize().unwrap_or_else(|_| qwer.to_path_buf());
    let hash = hex_hash(&[src.as_bytes(), b"1", std::env::consts::ARCH.as_bytes()]);
    abs.parent().unwrap_or(Path::new(".")).join(".quillo").join("native").join(format!("{}{}-{}.{}", std::env::consts::DLL_PREFIX, stem(qwer), hash, std::env::consts::DLL_EXTENSION))
}

/// Whether `file` is one of the libraries named `{prefix}{16 hex digits}.{extension}`.
fn is_lib_of(file: &str, prefix: &str) -> bool {
    let tail = format!(".{}", std::env::consts::DLL_EXTENSION);
    file.strip_prefix(prefix).and_then(|r| r.strip_suffix(&tail)).is_some_and(|h| h.len() == 16 && h.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn hex_hash(parts: &[&[u8]]) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    for p in parts {
        h.update(p);
        h.update([0]);
    }
    crate::crypto::hex(&h.finalize()[..8])
}

/// The crate around a `.qwer` file, written (again) in Quillo's cache: its
/// name and folder.
fn prepare(abs: &Path, parsed: &Parsed) -> Result<(String, PathBuf), String> {
    let crate_name = format!("quillo_{}_{}", stem(abs), &hex_hash(&[abs.display().to_string().as_bytes()])[..8]);
    let dir = cache_sub(&cache_dir()?, &["crates", &crate_name])?;
    // Only what is written here, and cargo's lock, stay in the crate's folder: a `build.rs`, a
    // `src/`, a link, anything else found there was put there by someone else (FEEDBACK71.md,
    // Q-983; branch security).
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let kind = e.file_type().ok();
            let ours = matches!(e.file_name().to_str(), Some("Cargo.toml" | "lib.rs" | "Cargo.lock")) && kind.is_some_and(|k| k.is_file());
            if !ours {
                let p = e.path();
                let gone = if kind.is_some_and(|k| k.is_dir()) { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                gone.map_err(|err| format!("cannot remove {}, which Quillo did not write: {}", p.display(), err))?;
            }
        }
    }
    let write = |f: &str, text: String| {
        // Unchanged files are left alone, so cargo has nothing to redo.
        if crate::error::read_text(dir.join(f)).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(dir.join(f), text).map_err(|e| e.to_string())
        } else {
            Ok(())
        }
    };
    write("Cargo.toml", manifest(&crate_name, &parsed.deps))?;
    write("lib.rs", glue(abs, &parsed.exports))?;
    Ok((crate_name, dir))
}

/// What the Rust compiler says of a `.qwer` file (as it is on disk), for
/// editors: `cargo check` of its crate, with what it says of the file.
#[derive(Debug, Clone)]
pub struct Note {
    pub error: bool,
    /// 1-based lines, 0-based columns (in characters), as far as `end`.
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub message: String,
}

pub fn check(qwer: &Path) -> Result<Vec<Note>, String> {
    // Cargo runs a crate's build scripts even for a check: not where the policy says `build =
    // false` (FEEDBACK82.md, Q-1285, found in review; branch feedback82-85).
    let policy = crate::policy::load(qwer, &[])?;
    if !policy.build {
        return Err(format!("no cargo check here: the policy {} says build = false", policy.build_from.as_ref().map_or_else(|| "in force".to_string(), |f| f.display().to_string())));
    }
    // Read as the program's files are, for the editor (FEEDBACK71.md, Q-982; branch security).
    let src = crate::error::read_text(qwer).map_err(|e| format!("cannot read {}: {}", qwer.display(), e))?;
    let parsed = parse(&src);
    let abs = qwer.canonicalize().unwrap_or_else(|_| qwer.to_path_buf());
    let (_, dir) = prepare(&abs, &parsed)?;
    let out = cargo_unpinned()
        .args(["check", "--message-format=json", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(cache_sub(&cache_dir()?, &["check-target"])?)
        .output()
        .map_err(|e| format!("cargo did not run ({}): install Rust (https://rustup.rs) for its errors here", e))?;
    let mut notes = Vec::new();
    let here = abs.display().to_string();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(j) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if j["reason"] != "compiler-message" {
            continue;
        }
        let m = &j["message"];
        let level = m["level"].as_str().unwrap_or("");
        if !matches!(level, "error" | "warning") || m["message"].as_str().is_some_and(|t| t.starts_with("aborting due to")) {
            continue;
        }
        let mut text = m["message"].as_str().unwrap_or("").to_string();
        for c in m["children"].as_array().into_iter().flatten() {
            if let Some(t) = c["message"].as_str().filter(|t| !t.is_empty()) {
                text.push_str(&format!("\n{}: {}", c["level"].as_str().unwrap_or("note"), t));
            }
        }
        let spans = m["spans"].as_array().cloned().unwrap_or_default();
        let span = spans.iter().find(|s| s["is_primary"] == true && s["file_name"] == here.as_str()).or_else(|| spans.iter().find(|s| s["file_name"] == here.as_str()));
        let note = match span {
            Some(s) => Note {
                error: level == "error",
                line: s["line_start"].as_u64().unwrap_or(1) as u32,
                col: s["column_start"].as_u64().unwrap_or(1).saturating_sub(1) as u32,
                end_line: s["line_end"].as_u64().unwrap_or(1) as u32,
                end_col: s["column_end"].as_u64().unwrap_or(1).saturating_sub(1) as u32,
                message: text,
            },
            // In the code made around the file (a type it cannot take, a
            // crate that is not there): on its first line.
            None if level == "error" => Note { error: true, line: 1, col: 0, end_line: 1, end_col: 0, message: text },
            None => continue,
        };
        notes.push(note);
    }
    if notes.is_empty() && !out.status.success() {
        let log = String::from_utf8_lossy(&out.stderr);
        let first = log.lines().find(|l| l.contains("error")).unwrap_or("cargo check failed").trim().to_string();
        notes.push(Note { error: true, line: 1, col: 0, end_line: 1, end_col: 0, message: first });
    }
    Ok(notes)
}

/// The library for a `.qwer` file: built now unless one was built from the
/// same content, kept in `.quillo/native/` next to the file.
/// The library a `.qwer` file's content makes, in `.quillo/native/` beside it.
fn lib_path(qwer: &Path, src: &str) -> PathBuf {
    let abs = qwer.canonicalize().unwrap_or_else(|_| qwer.to_path_buf());
    let hash = hex_hash(&[src.as_bytes(), GLUE_VERSION.as_bytes(), std::env::consts::ARCH.as_bytes()]);
    let out_dir = abs.parent().unwrap_or(Path::new(".")).join(".quillo").join("native");
    out_dir.join(format!("{}{}-{}.{}", std::env::consts::DLL_PREFIX, lib_stem(qwer), hash, std::env::consts::DLL_EXTENSION))
}

/// One build at a time in this process (instances load the same files).
static BUILDING: Mutex<()> = Mutex::new(());

/// `--no-build`: libraries are loaded as built, never built here, so no crate's build script
/// runs on the server (FEEDBACK41.md, Q-477; branch feedback40-43).
pub static NO_BUILD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `quillo test` without `--build`: no Rust plugin is built or loaded, a library a repository
/// brought in its `.quillo/native` neither (FEEDBACK107.md, Q-1576, found in review; branch
/// feedback107-109).
pub static NONE_IN_TESTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn no_build() -> bool {
    NO_BUILD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Who turned building off, for a refusal's words: under `--sandbox` nothing is built at a start
/// (src/main.rs, `sandbox_asked`), with no `--no-build` given. Such a start has a complete
/// quillo.confirmed, so each of its plugins is one confirmed by its SHA-256 or pinned by the
/// policy: the two refusals that say this (FEEDBACK119.md, Q-1911; branch feedback119).
fn off_how() -> &'static str {
    if crate::policy::sandbox() != 0 {
        "--sandbox builds nothing at a start: `quillo build` does, before it"
    } else {
        "build = false or --no-build"
    }
}

// `quillo build`: a library in a folder with no lock is built again, so that the lock it writes
// names what was built, not what was found there.
thread_local! {
    static REBUILD_UNLOCKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `.quillo/plugins.lock`, beside `.quillo/native/`: each library's name and SHA-256, written as
/// it is built. A library is loaded only if it is the one built, not merely named like it.
fn lock_file(lib: &Path) -> PathBuf {
    lib.parent().and_then(Path::parent).unwrap_or(Path::new(".")).join("plugins.lock")
}

fn file_hash(p: &Path) -> Result<String, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("cannot read {}: {}", p.display(), e))?;
    Ok(crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(&bytes)))
}

/// A file Quillo keeps in a `.quillo` folder (a library, `plugins.lock`), read as its own: below
/// the `.quillo` (as it leads), no link followed and no second hard link (`statics::open_below`).
/// `Ok(None)` where it is not there; an error naming it and why where it is there but not Quillo's
/// to read: a `native` that is a link to a folder the program writes, or a library hard-linked
/// from one, had another library loaded under the lock's name (FEEDBACK85.md, Q-1340, found by
/// the review of 9da2632; branch feedback82-85). A path in no `.quillo` is read as it is.
fn quillo_read(p: &Path) -> Result<Option<Vec<u8>>, String> {
    let Some((root, rel)) = crate::statics::quillo_split(p) else {
        return match std::fs::read(p) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {}", p.display(), e)),
        };
    };
    // Nor from a `.quillo` that leads to the folder it is in, or above, where the program writes.
    if let Some(why) = crate::builtins::quillo_not_its_own(&root) {
        return Err(why);
    }
    match crate::statics::read_below(&root, &rel) {
        Ok(b) => Ok(Some(b)),
        Err(crate::statics::Below::Missing) => Ok(None),
        Err(crate::statics::Below::Refused(why) | crate::statics::Below::Unreadable(why)) => Err(why),
    }
}

/// Why `p`, kept in a `.quillo`, may not be read as Quillo's own however its bytes are: a link, a
/// file of two names, a `.quillo` that leads above its folder. What cannot be read for another
/// reason (no permission) is the reader's to say, as before (`not_as_built`'s "cannot read").
fn planted(p: &Path) -> Option<String> {
    let (root, rel) = crate::statics::quillo_split(p)?;
    if let Some(why) = crate::builtins::quillo_not_its_own(&root) {
        return Some(why);
    }
    match crate::statics::open_below(&root, &rel) {
        Err(crate::statics::Below::Refused(why)) => Some(why),
        _ => None,
    }
}

/// `file_hash` of a file Quillo keeps, read as `quillo_read` reads it.
fn quillo_hash(p: &Path) -> Result<Option<String>, String> {
    Ok(quillo_read(p)?.map(|b| crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(&b))))
}

fn lib_name(lib: &Path) -> String {
    lib.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Why `lib` is not the library its lock says was built, if it is not. Both read as Quillo's own
/// (`quillo_read`).
fn not_as_built(lib: &Path) -> Option<String> {
    let name = lib_name(lib);
    let lock = match quillo_read(&lock_file(lib)) {
        Ok(b) => String::from_utf8(b.unwrap_or_default()).unwrap_or_default(),
        Err(why) => return Some(why),
    };
    let Some(want) = lock.lines().find_map(|l| l.strip_prefix(&format!("{} ", name))) else {
        return Some(format!("{} has no line in .quillo/plugins.lock", name));
    };
    match quillo_hash(lib) {
        Ok(Some(h)) if h == want.trim() => None,
        Ok(Some(_)) => Some(format!("{} is not the library that was built (its SHA-256 differs from .quillo/plugins.lock's)", name)),
        Ok(None) => Some(format!("{} is not there", lib.display())),
        Err(e) => Some(e),
    }
}

/// Whether the folder has a lock at all: one built before there were locks has none, and its
/// libraries load as they did, with a warning, unless `--no-build` says to load only what a lock
/// names. One that is there but not Quillo's to read (a link, a second hard link) is there: what
/// it is not is said where it is read (`not_as_built`).
fn has_lock(lib: &Path) -> bool {
    !matches!(quillo_read(&lock_file(lib)), Ok(None))
}

/// Whether the library `lib` is there as Quillo's own (`quillo_read`), or why it may not load.
fn lib_there(lib: &Path) -> Result<bool, String> {
    match crate::statics::quillo_split(lib) {
        Some((root, _)) if crate::builtins::quillo_not_its_own(&root).is_some() => Err(crate::builtins::quillo_not_its_own(&root).unwrap_or_default()),
        Some((root, rel)) => match crate::statics::open_below(&root, &rel) {
            Ok(_) => Ok(true),
            Err(crate::statics::Below::Missing) => Ok(false),
            Err(crate::statics::Below::Refused(why)) => Err(why),
            // There, though not readable: judged by what reads it (`not_as_built`).
            Err(crate::statics::Below::Unreadable(_)) => Ok(true),
        },
        None => Ok(lib.is_file()),
    }
}

/// One process at a time changes a folder's lock (`--split` starts several that build).
#[cfg(unix)]
fn lock_guard(lock: &Path) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(lock.with_extension("lock.guard")).ok()?;
    // SAFETY: a descriptor of an open file, held for as long as the lock is.
    (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } == 0).then_some(f)
}

#[cfg(not(unix))]
fn lock_guard(_: &Path) -> Option<()> {
    Some(())
}

/// Puts `lib`'s line in the lock, in place of those of the same file's earlier libraries, of
/// this glue: another Quillo's lines stay, for its libraries.
fn lock_built(lib: &Path, prefixes: &[String]) -> Result<(), String> {
    let hash = file_hash(lib)?;
    let path = lock_file(lib);
    let _guard = lock_guard(&path);
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let ours = |l: &str| l.split_once(' ').is_some_and(|(f, _)| prefixes.iter().any(|p| is_lib_of(f, p)));
    let mut lines: Vec<String> = old.lines().filter(|l| !ours(l) && !l.trim().is_empty()).map(String::from).collect();
    lines.push(format!("{} {}", lib_name(lib), hash));
    lines.sort();
    let tmp = path.with_extension(format!("lock.{}.tmp", std::process::id()));
    std::fs::write(&tmp, lines.join("\n") + "\n").and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| format!("cannot write {}: {}", path.display(), e))
}

/// Every Rust file `files` names whose library is not built yet, built in one cargo call over a
/// workspace, so that cargo builds them side by side, where each `use` built its own one after
/// another (FEEDBACK37.md, Q-454; branch feedback36-39). Each member is the file's crate with a
/// manifest of its own in the workspace (a crate's own is a workspace by itself). What fails
/// here is built again, alone, by its `use`, which says why.
pub fn prebuild(files: &[PathBuf]) {
    if no_build() {
        return;
    }
    let mut todo = Vec::new();
    for f in files {
        // What the policy refuses is not built: cargo would run its build scripts first. Nor what
        // it holds to its source's hash, which `build_private` builds apart (FEEDBACK82.md,
        // Q-1285; branch feedback82-85).
        if plugin_check(f) != Ok(false) {
            continue;
        }
        // Nor what is not confirmed, nor what is built apart from its confirmed bytes
        // (FEEDBACK83.md, Q-1300, found in review; branch feedback82-85).
        // Nor one pinned by its library's SHA-256, which is never built (`build_with`).
        if crate::confirm::plugin_ok(f).is_err() || crate::confirm::pinned(f) || pinned_by_hash(f) {
            continue;
        }
        let Ok(src) = crate::error::read_text(f) else { continue };
        let lib = lib_path(f, &src);
        // One there but not Quillo's to read is left to its `use`, which says why.
        if lib_there(&lib).is_ok_and(|there| !there || (has_lock(&lib) && not_as_built(&lib).is_some())) {
            todo.push((f.clone(), src));
        }
    }
    if todo.len() < 2 {
        return;
    }
    let _one = BUILDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut members = Vec::new();
    for (f, src) in &todo {
        let abs = f.canonicalize().unwrap_or_else(|_| f.clone());
        let parsed = parse(src);
        match prepare(&abs, &parsed) {
            Ok((name, dir)) => members.push((f.clone(), name, dir, parsed.deps)),
            Err(_) => return,
        }
    }
    let names: Vec<&str> = members.iter().map(|(_, n, ..)| n.as_str()).collect();
    let Ok(cache) = cache_dir() else { return };
    let hash = hex_hash(&names.iter().map(|n| n.as_bytes()).collect::<Vec<_>>());
    let Ok(ws) = cache_sub(&cache, &["workspaces", &hash]) else { return };
    for (_, name, dir, deps) in &members {
        let Ok(m) = cache_sub(&cache, &["workspaces", &hash, "m", name]) else { return };
        let text = package(name, deps, &dir.join("lib.rs").to_string_lossy());
        if std::fs::write(m.join("Cargo.toml"), text).is_err() {
            return;
        }
    }
    let list = names.iter().map(|n| format!("\"m/{}\"", n)).collect::<Vec<_>>().join(", ");
    let root = format!("[workspace]\nresolver = \"2\"\nmembers = [{}]\n\n[profile.release]\npanic = \"unwind\"\n", list);
    if std::fs::write(ws.join("Cargo.toml"), root).is_err() {
        return;
    }
    eprintln!("quillo: building {} together", members.iter().map(|(f, ..)| f.display().to_string()).collect::<Vec<_>>().join(", "));
    let Ok(target) = cache_sub(&cache, &["target"]) else { return };
    let ok = cargo_unpinned()
        .args(["build", "--release", "--message-format=short", "--manifest-path"])
        .arg(ws.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        return;
    }
    for ((f, name, ..), (_, src)) in members.iter().zip(&todo) {
        let _ = keep_lib(f, &lib_path(f, src), name, &target);
    }
}

/// Copies the library cargo built for `crate_name` to `lib`, and lets those of the file's earlier
/// contents go.
fn keep_lib(qwer: &Path, lib: &Path, crate_name: &str, target: &Path) -> Result<(), String> {
    let prefixes = [format!("{}{}-", std::env::consts::DLL_PREFIX, lib_stem(qwer))];
    let out_dir = lib.parent().unwrap_or(Path::new("."));
    let built = target
        .join("release")
        .join(format!("{}{}.{}", std::env::consts::DLL_PREFIX, crate_name, std::env::consts::DLL_EXTENSION));
    std::fs::create_dir_all(out_dir).map_err(|e| format!("cannot make {}: {}", out_dir.display(), e))?;
    // Copied, so the next build of this file does not change a library that
    // is loaded.
    let tmp = lib.with_extension("tmp");
    std::fs::copy(&built, &tmp).map_err(|e| format!("cannot copy {}: {}", built.display(), e))?;
    std::fs::rename(&tmp, lib).map_err(|e| e.to_string())?;
    lock_built(lib, &prefixes)?;
    // Libraries of this file's earlier contents go (those loaded stay loaded).
    if let Ok(rd) = std::fs::read_dir(out_dir) {
        for e in rd.flatten() {
            let p = e.path();
            let f = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            if p != lib && prefixes.iter().any(|pre| is_lib_of(&f, pre)) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    Ok(())
}

pub fn build(qwer: &Path) -> Result<(PathBuf, Parsed), String> {
    build_with(qwer, false)
}

/// `build`; `here`: only a library this process builds from the source may load (`plugin_check`),
/// whatever `.quillo/native` and its lock hold (FEEDBACK82.md, Q-1285, found in review; branch
/// feedback82-85).
fn build_with(qwer: &Path, here: bool) -> Result<(PathBuf, Parsed), String> {
    if here {
        return build_private(qwer);
    }
    let src = crate::error::read_source(qwer).map_err(|e| format!("cannot read {}: {}", qwer.display(), e))?;
    let parsed = parse(&src);
    // A plugin a layer pins by its library's SHA-256 (not its source's, which `here` builds apart)
    // is never built: only that library loads, from `.quillo/native`, its hash judged as it is
    // opened (`load_copy`). Before, a library that did not match the lock was built again, and the
    // repository's crate and its dependency's build script ran before the load was refused
    // (FEEDBACK83.md, Q-1305, found by the review of a6cee54; branch feedback82-85).
    if pinned_by_hash(qwer) {
        let lib = lib_path(qwer, &src);
        return if lib_there(&lib).map_err(|why| format!("will not load the library of {}: {}", qwer.display(), why))? {
            Ok((lib, parsed))
        } else {
            Err(format!("{} is pinned by its library's SHA-256, so only that library loads, and it is not in .quillo/native: nothing is built for it (bring the library the policy pins)", qwer.display()))
        };
    }
    let abs = qwer.canonicalize().unwrap_or_else(|_| qwer.to_path_buf());
    let lib = lib_path(qwer, &src);
    // Built, and the library that was built: loaded (Q-477).
    // Asked twice, before the build lock and under it: said once, the second time.
    let as_built = |lib: &Path, say: bool| -> Result<bool, String> {
        // There but not Quillo's to read: refused, naming it, not built again through the link.
        if !lib_there(lib).map_err(|why| format!("will not load the library of {}: {}", qwer.display(), why))? {
            return Ok(false);
        }
        if let Some(why) = planted(&lock_file(lib)) {
            return Err(format!("will not load the library of {}: {}", qwer.display(), why));
        }
        if !has_lock(lib) && !no_build() && !REBUILD_UNLOCKED.with(|r| r.get()) {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("quillo: .quillo/plugins.lock is not there, so the libraries in .quillo/native are loaded unchecked, as before; `quillo build` writes it");
            }
            return Ok(true);
        }
        match not_as_built(lib) {
            None => Ok(true),
            Some(why) if no_build() => Err(format!("will not load the library of {}: {}; build it with `quillo build`, which writes the lock, and bring .quillo along", qwer.display(), why)),
            Some(why) => {
                if say {
                    eprintln!("quillo: {}: building it again", why);
                }
                Ok(false)
            }
        }
    };
    if as_built(&lib, false)? {
        return Ok((lib, parsed));
    }
    let _one = BUILDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if as_built(&lib, true)? {
        return Ok((lib, parsed));
    }
    if no_build() {
        // A library of the same content, from a Quillo whose glue was another: said, as a deploy
        // after an upgrade meets it (FEEDBACK55.md, Q-809 and Q-812; branch feedback55).
        if first_glue_lib(qwer, &src).is_file() {
            return Err(format!("{} was built by an older Quillo, whose libraries this one cannot load, and --no-build says not to build it here: run `quillo build` once where Rust is, and bring .quillo along", qwer.display()));
        }
        return Err(format!("{} is not built, and --no-build says not to build it here: build it with `quillo build` and bring .quillo along", qwer.display()));
    }
    build_now(qwer, &abs, &parsed, &lib)?;
    Ok((lib, parsed))
}

/// Runs cargo for `qwer` and puts the library at `lib`.
fn build_now(qwer: &Path, abs: &Path, parsed: &Parsed, lib: &Path) -> Result<(), String> {
    let (crate_name, dir) = prepare(abs, parsed)?;
    let target = cache_sub(&cache_dir()?, &["target"])?;
    eprintln!("quillo: building {}", qwer.display());
    let out = cargo_unpinned()
        .args(["build", "--release", "--message-format=short", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .output()
        .map_err(|e| {
            format!(
                "cannot build {}: cargo did not run ({}). Install Rust (https://rustup.rs), or build it where Rust is with `quillo build` and bring .quillo/native along",
                qwer.display(),
                e
            )
        })?;
    if !out.status.success() {
        let log = String::from_utf8_lossy(&out.stderr);
        let errors: Vec<&str> = log
            .lines()
            .filter(|l| !l.trim_start().starts_with("Compiling") && !l.trim_start().starts_with("Updating") && !l.trim_start().starts_with("Locking"))
            .collect();
        return Err(format!("cannot build {}:\n{}", qwer.display(), errors.join("\n")));
    }
    keep_lib(qwer, lib, &crate_name, &target)
}

// ---- loading and calling ---------------------------------------------------------------

type CallFn = unsafe extern "C" fn(u32, *const u8, usize, *mut usize) -> *mut u8;
type FreeFn = unsafe extern "C" fn(*mut u8, usize);

struct Lib {
    call: CallFn,
    free: FreeFn,
    /// Kept loaded for as long as the process runs: a program of an earlier
    /// version may still be calling it.
    _lib: libloading::Library,
}

struct Function {
    /// What a `Value::Builtin` of it points to.
    def: &'static crate::value::BuiltinDef,
    lib: Arc<Lib>,
    index: u32,
    name: String,
    file: String,
    params: Vec<String>,
    /// Whether each parameter's type has a `serde_json::Value` in it, which holds no NaN.
    any: Vec<bool>,
    effects: crate::ast::Effects,
}

/// What a `.qwer` function may do, by its builtin name: every effect when its file says nothing.
pub fn effects_of(name: &str) -> crate::ast::Effects {
    functions().lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(name).map_or(crate::ast::ALL_EFFECTS, |f| f.effects)
}

fn functions() -> &'static Mutex<HashMap<&'static str, Arc<Function>>> {
    static F: OnceLock<Mutex<HashMap<&'static str, Arc<Function>>>> = OnceLock::new();
    F.get_or_init(Default::default)
}

fn libraries() -> &'static Mutex<HashMap<PathBuf, Arc<Lib>>> {
    static L: OnceLock<Mutex<HashMap<PathBuf, Arc<Lib>>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

fn open(path: &Path, count: usize) -> Result<Arc<Lib>, String> {
    let mut libs = libraries().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(l) = libs.get(path) {
        return Ok(l.clone());
    }
    let bad = |e: libloading::Error| format!("cannot load {}: {}", path.display(), e);
    // What a held or pinned library loads was judged on the bytes of its private copy, the file
    // opened here (`load_copy`); another plugin's is not judged (FEEDBACK83.md, Q-1305, found by
    // the review of 0a3aeb9; branch feedback82-85).
    // SAFETY: the library is one Quillo made, with the functions below.
    unsafe {
        let lib = libloading::Library::new(path).map_err(bad)?;
        let abi: libloading::Symbol<unsafe extern "C" fn() -> u32> = lib.get(b"quillo_native_abi").map_err(bad)?;
        let n: libloading::Symbol<unsafe extern "C" fn() -> u32> = lib.get(b"quillo_native_count").map_err(bad)?;
        if abi() != 1 || n() as usize != count {
            return Err(format!("{} was made for another version of Quillo; delete it to build it again", path.display()));
        }
        let call: CallFn = *lib.get::<CallFn>(b"quillo_native_call").map_err(bad)?;
        let free: FreeFn = *lib.get::<FreeFn>(b"quillo_native_free").map_err(bad)?;
        let l = Arc::new(Lib { call, free, _lib: lib });
        libs.insert(path.to_path_buf(), l.clone());
        Ok(l)
    }
}

/// Why the policy refuses plugin `qwer`, named by its file and its `//! version:`, if it does.
pub fn plugin_allowed(qwer: &Path) -> Result<(), String> {
    plugin_check(qwer).map(|_| ())
}

/// `plugin_allowed`, and whether only a library this process builds from the source may load:
/// when the layers that pin it by a SHA-256 hold it to its source's, a library found in
/// `.quillo/native` under the name that source's would have, with a lock line to match, was
/// loaded although nothing tied it to that source (FEEDBACK82.md, Q-1285, found in review; branch
/// feedback82-85). A prebuilt library loads only where every layer is met by that library's own
/// hash; else where every layer is met by the source's, it is built here; else it is refused.
fn plugin_check(qwer: &Path) -> Result<bool, String> {
    let p = crate::policy::get();
    if p.plugins.is_empty() {
        return Ok(false);
    }
    // `quillo check` asks this of a cloned repository's file (FEEDBACK71.md, Q-982; branch security).
    let version = crate::error::read_text(qwer).ok().and_then(|t| crate::install::header_version(&t));
    let name = stem(qwer);
    if !p.pins_by_hash() {
        return p.plugin(&name, version.as_deref(), &[]).map(|_| false);
    }
    // Held to its hash where a layer pins one: the source's SHA-256 as the catalog gives it (its
    // bytes as they are), and the library built from it, by the name `build` would load
    // (FEEDBACK82.md, Q-1285; branch feedback82-85).
    let source = crate::error::read_file(qwer).map(|b| crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(&b))).unwrap_or_default();
    let library = crate::error::read_source(qwer).ok().map(|src| lib_path(qwer, &src)).and_then(|l| quillo_hash(&l).ok().flatten());
    if let Some(l) = &library {
        if p.plugin(&name, version.as_deref(), std::slice::from_ref(l)).is_ok() {
            return Ok(false);
        }
    }
    match p.plugin(&name, version.as_deref(), std::slice::from_ref(&source)) {
        Ok(()) => Ok(true),
        Err(e) => {
            let both: Vec<String> = [Some(source), library].into_iter().flatten().collect();
            match p.plugin(&name, version.as_deref(), &both) {
                Err(e) => Err(e),
                Ok(()) => Err(format!("{}: one layer of the policy pins the plugin by its source's SHA-256 and another by its library's; the library in .quillo/native was not built here from that source", e.split(": ").next().unwrap_or(&e))),
            }
        }
    }
}

/// Where `build` looks for the library of `qwer`, as its source is now.
pub fn library_path(qwer: &Path) -> Option<PathBuf> {
    crate::error::read_source(qwer).ok().map(|src| lib_path(qwer, &src))
}

/// The libraries this process built from a source a policy pins, by the source's SHA-256: where
/// each is and its own SHA-256 as built, loaded again only while it is still that file.
static BUILT_HERE: Mutex<Option<HashMap<String, (PathBuf, String)>>> = Mutex::new(None);

/// The variables cargo is given for a pinned plugin's build, and no others: not `CARGO`, `RUSTC`,
/// `RUSTC_WRAPPER`, `RUSTFLAGS` nor any `CARGO_*` that changes what is built or where.
const BUILD_ENV: &[&str] = &["PATH", "HOME", "USER", "CARGO_HOME", "RUSTUP_HOME", "TMPDIR", "SYSTEMROOT", "USERPROFILE", "TEMP", "TMP", "APPDATA", "LOCALAPPDATA"];

/// The private folders of pinned builds, by the library opened from each: removed once it is
/// loaded, which keeps it mapped (FEEDBACK82.md, Q-1285, found in review; branch feedback82-85).
static PRIVATE_DIRS: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());

/// The library at `lib` just loaded, or not to be: its private folder goes. Asked on each way out
/// of a `use` after the build, not only once the library is open: a library refused for its
/// effects lines, or one that did not open, left its folder (its source and the library) in the
/// temporary folder, one more on each `--watch` reload (FEEDBACK83.md, Q-1305, found by the
/// coverage tests; branch feedback82-85). On Windows a loaded library cannot be removed, and its
/// folder stays.
fn loaded(lib: &Path) {
    let mut dirs = PRIVATE_DIRS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(i) = dirs.iter().position(|(l, _)| l == lib) {
        let (_, dir) = dirs.remove(i);
        if cfg!(unix) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// A folder for a pinned build that only this process writes: under the temporary folder of
/// whoever started Quillo (`TMPDIR` from `.env` is not taken), never inside the program's folder,
/// the one it ran in, or a folder `--allow-path` or `[fs] paths` lets its file builtins reach;
/// made new under a name no one can guess, and checked after it is made to be a folder, no link,
/// this user's, that no one else may enter (FEEDBACK82.md, Q-1285, found in review; branch
/// feedback82-85).
fn private_dir() -> Result<PathBuf, String> {
    let base = temp_base()?;
    if let Some(r) = reached(&base, &program_reach()) {
        return Err(format!("a pinned plugin is built apart, and the temporary folder {} is inside {}, which the program can reach", base.display(), r.display()));
    }
    private_in(&base)
}

/// The temporary folder of whoever starts Quillo, resolved: `/tmp` where `.env` set `TMPDIR`.
fn temp_base() -> Result<PathBuf, String> {
    // A start the system holds has a temporary folder of its own, the only one it may write: made
    // before the program's `.env` could name another (FEEDBACK119.md, Q-1911; branch feedback119).
    if let Some(own) = crate::sandbox::temp() {
        return Ok(own.to_path_buf());
    }
    let from_file = ["TMPDIR", "TMP", "TEMP"].iter().any(|k| crate::dotenv::set_by_file(k));
    #[cfg(unix)]
    let base = if from_file { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    #[cfg(not(unix))]
    let base = if from_file { return Err("a pinned plugin is built in the temporary folder of whoever starts Quillo, and .env set TMP or TEMP".into()) } else { std::env::temp_dir() };
    base.canonicalize().map_err(|e| format!("cannot use the temporary folder {}: {}", base.display(), e))
}

/// A new folder in `base` that only this process writes: a name no one can guess, made 0700, and
/// checked after it is made to be a folder, no link, this user's, that no one else may enter.
fn private_in(base: &Path) -> Result<PathBuf, String> {
    let dir = base.join(format!("quillo-pinned-{}", crate::service::new_id(16)));
    let mut made = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut made, 0o700);
    made.create(&dir).map_err(|e| format!("cannot make the private folder {}: {}", dir.display(), e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if !m.file_type().is_dir() || m.uid() != me || m.mode() & 0o077 != 0 {
            let _ = std::fs::remove_dir(&dir);
            return Err(format!("the private folder {} is not this user's alone", dir.display()));
        }
    }
    Ok(dir)
}

/// A folder for the private copy of a library a hold or a pin opens (`private_file`), which the
/// program cannot reach: in the temporary folder, or, where the program can reach that, in the
/// user's own temporary folder macOS keeps (`confstr(_CS_DARWIN_USER_TEMP_DIR)`). A library that
/// is not built has no build to put apart: it was refused with what is said of a pinned build's
/// folder, where 0a3aeb9 loaded it (FEEDBACK83.md, Q-1305, found by the review of ce4f15d; branch
/// feedback82-85). Where the program can reach both, refused, saying it is the copy's folder.
fn copy_dir() -> Result<PathBuf, String> {
    let reach = program_reach();
    let mut reached_too = Vec::new();
    for base in [temp_base().ok(), user_temp_dir()].into_iter().flatten() {
        match reached(&base, &reach) {
            None => return private_in(&base),
            Some(r) => reached_too.push(format!("{} (inside {})", base.display(), r.display())),
        }
    }
    Err(format!("a held or pinned library is opened as a private copy, in a folder the program cannot reach, and it can reach {}: it does not load", reached_too.join(" and ")))
}

/// The user's own temporary folder, where macOS keeps one apart from `TMPDIR` (`confstr`).
fn user_temp_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0u8; 1024];
        // SAFETY: confstr writes at most `len` bytes, NUL-ended, into the buffer given.
        let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if n == 0 || n > buf.len() {
            return None;
        }
        buf.truncate(n - 1);
        PathBuf::from(String::from_utf8(buf).ok()?).canonicalize().ok()
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// The folders the program can reach, as `reached` takes them, each with whether it counts as
/// the disk's root: the folders the program's file builtins reach do, the one it runs in and a
/// policy's ceilings do not.
fn program_reach() -> Vec<(PathBuf, bool)> {
    let mut reach: Vec<(PathBuf, bool)> = crate::builtins::allowed_paths().into_iter().map(|p| (p, true)).collect();
    reach.extend(crate::privacy::root().map(|p| (p, true)));
    reach.extend(std::env::current_dir().ok().and_then(|d| d.canonicalize().ok()).map(|p| (p, false)));
    for (_, paths) in &crate::policy::get().fs_paths {
        reach.extend(paths.iter().map(|p| (p.clone(), false)));
    }
    reach
}

/// What a pinned build of `qwer` runs and reads besides its own folder, if the program can reach
/// one of them: the cargo home (its `config.toml`, the sources in `registry/src`), rustup's home
/// (its toolchains), the `cargo` the build runs and the `rustc` beside it, the toolchain's
/// sysroot, and each folder of its PATH, each resolved as far as it is there (one not there yet
/// can be made). Under `--allow-path ~` the program could write each and steer what a source pin
/// builds, as it could the temporary folder (`private_dir`) (FEEDBACK82.md, Q-1285, found by the
/// review of 3e793e3; branch feedback82-85).
fn toolchain_reached(qwer: &Path) -> Result<(), String> {
    let real = |k: &str| std::env::var_os(k).filter(|_| !crate::dotenv::set_by_file(k)).map(PathBuf::from);
    let home = real("HOME");
    let cargo = path_cargo();
    let rustc = cargo.with_file_name(if cfg!(windows) { "rustc.exe" } else { "rustc" });
    let mut used = vec![
        ("its cargo home (CARGO_HOME)", real("CARGO_HOME").or_else(|| home.as_ref().map(|h| h.join(".cargo")))),
        ("rustup's home (RUSTUP_HOME)", real("RUSTUP_HOME").or_else(|| home.as_ref().map(|h| h.join(".rustup")))),
        ("the cargo it runs", Some(cargo.clone()).filter(|c| c.is_absolute())),
        ("the rustc beside that cargo", Some(rustc).filter(|c| c.is_absolute())),
        // Its lib/rustlib, which the build trusts (`Trusted`), not the whole sysroot: a
        // distribution's Rust has `/usr` (found by the review of a86f326).
        ("the Rust toolchain's lib/rustlib", toolchain_sysroot().map(|s| s.join("lib").join("rustlib"))),
        // macOS's developer folder (`xcode-select -p`), whose clang, ld and SDK `cc` runs (found by
        // the review of 47371f6).
        ("the developer folder its linker is taken from (xcode-select -p)", developer_dir()),
    ];
    // And each folder of its PATH, whose programs it runs: rustc's linker `cc`, and what a
    // dependency's build script runs (found getting round this check; FEEDBACK82.md, Q-1285;
    // branch feedback82-85).
    used.extend(std::env::split_paths(&real("PATH").unwrap_or_default()).filter(|d| d.is_absolute()).map(|d| ("a folder of its PATH, whose programs it runs", Some(d))));
    // And each folder its C and C++ compilers search on their own, for headers, libraries and the
    // programs they run (`compiler_folders`): a crate's C took `<string.h>` from
    // `/usr/local/include` under `--allow-path` of it (FEEDBACK82.md, Q-1285, found by the review
    // of 5aafb04; branch feedback82-85).
    used.extend(compiler_folders().into_iter().map(|d| ("a folder its C compiler searches on its own (for headers, libraries or the programs it runs)", Some(d))));
    let reach = program_reach();
    // The user's own temporary folder on macOS, where xcrun keeps the cache (`xcrun_db`) that picks
    // the clang and ld `/usr/bin/cc` runs, whatever TMPDIR says: under `--allow-path` of it, the
    // program could write that cache and steer a source pin's link (FEEDBACK82.md, Q-1285, found by
    // the review of 47371f6; branch feedback82-85). Judged one way: the cache is a file of that
    // folder itself, which a folder inside it cannot write, and a program in a folder of its own
    // there is no reach of it.
    if let Some(t) = user_temp_dir() {
        if let Some(r) = reached(&t.join("xcrun_db"), &reach) {
            return Err(format!(
                "{} is held to its source's SHA-256 and built here, and the build would use the user's temporary folder, {}, where xcrun keeps the cache that picks the linker, which is inside {}, which the program can reach and so could steer what is built: it does not load (have the policy pin its library by its own SHA-256 instead, as .quillo/plugins.lock has it)",
                qwer.display(),
                t.display(),
                r.display()
            ));
        }
    }
    for (what, p) in used {
        let Some(p) = p else { continue };
        // Each name as far as it is there, resolved, then the rest: a cargo home not made yet can
        // be made by the program.
        let mut there = p.as_path();
        let mut rest = Vec::new();
        let real = loop {
            if let Ok(r) = there.canonicalize() {
                break r;
            }
            match (there.parent(), there.file_name()) {
                (Some(up), Some(name)) => {
                    rest.push(name.to_os_string());
                    there = up;
                }
                _ => break p.clone(),
            }
        };
        let full = rest.iter().rev().fold(real, |acc, n| acc.join(n));
        if let Some(r) = reached(&full, &reach) {
            return Err(format!(
                "{} is held to its source's SHA-256 and built here, and the build would use {}, {}, which is inside {}, which the program can reach and so could steer what is built: it does not load (have the policy pin its library by its own SHA-256 instead, as .quillo/plugins.lock has it)",
                qwer.display(),
                what,
                p.display(),
                r.display()
            ));
        }
        // And the other way: a folder the program reaches inside it, `--allow-path
        // ~/.cargo/registry`, whose sources the build compiles (FEEDBACK82.md, Q-1285, found by
        // the review of a86f326; branch feedback82-85).
        if let Some((r, _)) = reach.iter().find(|(r, _)| crate::statics::holds(&full, r)) {
            return Err(format!(
                "{} is held to its source's SHA-256 and built here, and the build would use {}, {}, which holds {}, which the program can reach and so could steer what is built: it does not load (have the policy pin its library by its own SHA-256 instead, as .quillo/plugins.lock has it)",
                qwer.display(),
                what,
                p.display(),
                r.display()
            ));
        }
    }
    Ok(())
}

/// The folder of `reach` that holds `dir` (each resolved), judged by the folders themselves
/// whatever name each is given (`statics::holds`): with `--allow-path /System/Volumes/Data/x` and
/// `TMPDIR=/private/x/tmp`, one folder by its two names on macOS, the text said no, and the pinned
/// build ran in a folder the program could write (FEEDBACK82.md, Q-1285, found by the coverage
/// tests; branch feedback82-85). A folder that is the whole disk's root holds every place: as the
/// folder Quillo runs in (a unit's working folder) or a policy's ceiling (`[fs] paths = ["/"]`) it
/// is let pass, as before; as one the program's file builtins reach (`--allow-path /`, the second
/// way round, found fixing it) it is not, the second element of each pair `true`.
fn reached<'a>(dir: &Path, reach: &'a [(PathBuf, bool)]) -> Option<&'a PathBuf> {
    reach.iter().filter(|(r, at_root)| *at_root || r.parent().is_some()).map(|(r, _)| r).find(|r| crate::statics::holds(r, dir))
}

/// The memfds that hold the private copies of libraries opened (`private_library`), kept open
/// for the life of the process: a copy's path (`/proc/self/fd/N`) names it while its library is
/// loaded, and a descriptor's number given back would name another file by the same path.
#[cfg(target_os = "linux")]
static KEPT: Mutex<Vec<std::fs::File>> = Mutex::new(Vec::new());

/// `bytes`, a library already judged, put where only this process can change them, and the path
/// the system's loader is to open it by: on Linux a memfd sealed against any change
/// (`/proc/self/fd/N`), else, and where the system refuses a memfd libraries may be mapped from
/// (`vm.memfd_noexec = 2`: EACCES, found by the review of ce4f15d), a file in a private folder
/// (`private_file`).
fn private_library(bytes: &[u8], name: &str, dir: Option<&Path>) -> Result<PathBuf, String> {
    #[cfg(target_os = "linux")]
    if let Some(p) = memfd_library(bytes, name)? {
        return Ok(p);
    }
    private_file(bytes, name, dir)
}

/// `private_library` in a sealed memfd, or None where the system will not make one a library can
/// be mapped from (EACCES).
#[cfg(target_os = "linux")]
fn memfd_library(bytes: &[u8], name: &str) -> Result<Option<PathBuf>, String> {
    use std::io::Write;
    use std::os::fd::FromRawFd;
    let cname = std::ffi::CString::new(format!("quillo-{}", name.replace('\0', ""))).map_err(|e| e.to_string())?;
    // MFD_EXEC (6.3 on), where `vm.memfd_noexec` makes a memfd one no library can be mapped
    // from; an older kernel does not know it, and is asked again without it.
    const MFD_EXEC: libc::c_uint = 0x0010;
    // By the system call itself, not glibc's memfd_create: the Linux downloads are linked
    // against glibc 2.17, which has no such function (it came in 2.27), and v0.8.11's first
    // Linux builds failed to link on it; a kernel without the call (before 3.17) says ENOSYS,
    // and the copy is then a private file, as where EACCES says memfds cannot be mapped
    // (FEEDBACK83.md, Q-1305, found by the release build of ff565c6; branch feedback82-85).
    // SAFETY: the memfd_create system call takes a NUL-ended name and flags, and returns a new
    // descriptor or -1.
    let memfd = |flags: libc::c_uint| unsafe { libc::syscall(libc::SYS_memfd_create, cname.as_ptr(), flags) as libc::c_int };
    let mut fd = memfd(libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING | MFD_EXEC);
    let err = std::io::Error::last_os_error().raw_os_error();
    if fd < 0 && matches!(err, Some(libc::EACCES) | Some(libc::ENOSYS)) {
        return Ok(None);
    }
    if fd < 0 && err == Some(libc::EINVAL) {
        fd = memfd(libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING);
    }
    if fd < 0 {
        return Err(format!("cannot make a private copy of {}: {}", name, std::io::Error::last_os_error()));
    }
    // SAFETY: `fd` is a new descriptor of this process's own, owned here once.
    let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
    f.write_all(bytes).map_err(|e| format!("cannot make a private copy of {}: {}", name, e))?;
    // SAFETY: fcntl on a descriptor of this process's own; the seals are flags, no pointer.
    if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL) } != 0 {
        return Err(format!("cannot seal the private copy of {}: {}", name, std::io::Error::last_os_error()));
    }
    KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(f);
    Ok(Some(PathBuf::from(format!("/proc/self/fd/{}", fd))))
}

/// `private_library` as a new file (0600) in `dir`, a private folder this process made, or in a
/// new one of its own where the program cannot reach (`copy_dir`), which goes once the library is
/// loaded (`loaded`).
fn private_file(bytes: &[u8], name: &str, dir: Option<&Path>) -> Result<PathBuf, String> {
    let (dir, made) = match dir {
        Some(d) => (d.to_path_buf(), false),
        None => (copy_dir()?, true),
    };
    let p = dir.join(name);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    if let Err(e) = o.open(&p).and_then(|mut f| std::io::Write::write_all(&mut f, bytes)) {
        if made {
            let _ = std::fs::remove_dir_all(&dir);
        }
        return Err(format!("cannot write {}: {}", p.display(), e));
    }
    if made {
        PRIVATE_DIRS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((p.clone(), dir));
    }
    Ok(p)
}

/// The private copy of each library a hold or a pin opened in this process, by the library's
/// SHA-256: one copy per library, reused while it is loaded, as `BUILT_HERE` is for a pinned
/// source. A new copy for each use loaded a confirmed or library-pinned plugin once per instance
/// (`--instances 2`: two addresses of one static) and once per reload, its state lost and memory
/// growing (FEEDBACK83.md, Q-1305, found by the review of ce4f15d; branch feedback82-85).
static COPIES: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);

/// The copy of the library whose SHA-256 is `hash`, where one is loaded in this process.
fn loaded_copy(hash: &str) -> Option<PathBuf> {
    let copy = COPIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(|m| m.get(hash).cloned())?;
    libraries().lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&copy).then_some(copy)
}

/// The copy `copy` of the library whose SHA-256 is `hash`, to be reused (`loaded_copy`).
fn keep_copy(hash: &str, copy: &Path) {
    COPIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(hash.to_string(), copy.to_path_buf());
}

/// The library at `lib` as it is to be opened where a hold or a pin by hash holds it: its bytes
/// read once; their SHA-256 given to `accept`, which says whether that library may load; judged by
/// what it loads (`loads_refused`); and copied where only this process can change them
/// (`private_library`), that copy the one opened. Before, a library in `.quillo/native` was read
/// for its hash, read again to be judged and opened a third time by its path, and another one put
/// there between was the one loaded; and every library was judged where any layer pinned any
/// plugin by hash (FEEDBACK83.md, Q-1305, found by the review of 0a3aeb9; branch feedback82-85).
fn load_copy(lib: &Path, accept: &dyn Fn(&str) -> Result<(), String>) -> Result<PathBuf, String> {
    // Read as Quillo's own where it is in `.quillo` (`quillo_read`; FEEDBACK85.md, Q-1340, found by
    // the review of 9da2632; branch feedback82-85).
    let bytes = quillo_read(lib)?.ok_or_else(|| format!("cannot read {}: it is not there", lib.display()))?;
    let hash = crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    accept(&hash)?;
    // The copy of these bytes already loaded, judged as it was made (`COPIES`).
    if let Some(copy) = loaded_copy(&hash) {
        return Ok(copy);
    }
    if let Some(why) = loads_refused(&bytes) {
        return Err(format!("{} {}: it does not load", lib.display(), why));
    }
    let name = lib.file_name().map_or_else(|| "library".to_string(), |n| n.to_string_lossy().into_owned());
    let copy = private_library(&bytes, &name, None)?;
    keep_copy(&hash, &copy);
    Ok(copy)
}

/// Whether a layer of the policy pins the plugin `qwer` by a SHA-256 (its source's or its
/// library's): only such a plugin's library, or one a quillo.confirmed holds, is judged by what it
/// loads (`load_copy`), never another's (found by the review of 0a3aeb9).
fn pinned_by_hash(qwer: &Path) -> bool {
    let name = stem(qwer);
    crate::policy::get().plugins.iter().any(|(_, allow)| allow.iter().any(|a| a.split_once('@').is_some_and(|(n, v)| n == name && v.starts_with("sha256:"))))
}

/// `cargo` on the PATH, never `$CARGO`, and that PATH not one `.env` gave.
fn path_cargo() -> PathBuf {
    let name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    on_path(name).unwrap_or_else(|| PathBuf::from(name))
}

/// The program `name` in the first folder of the PATH of whoever started Quillo (not `.env`'s)
/// that has it, as a pinned build's cargo and what it runs find it.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").filter(|_| !crate::dotenv::set_by_file("PATH")).unwrap_or_default()).filter(|d| d.is_absolute()).map(|d| d.join(name)).find(|p| runnable(p))
}

/// A plugin a policy holds to its source's SHA-256, built from exactly the bytes judged: read
/// once, hashed, judged, and written into a folder this process makes for it alone (0700, a name
/// no one can guess), where its crate, a target of its own (no cache another may have filled) and
/// the library loaded are; cargo runs with the variables of `BUILD_ENV` alone. Before, `$CARGO`
/// from `.env` ran the developer's cargo, the target was a reused cache under the developer's
/// home, and the library was opened again by its name in `.quillo/native` (FEEDBACK82.md, Q-1285,
/// found in review; branch feedback82-85). What is left is the account's own toolchain: its
/// `CARGO_HOME` (config, registry sources) and rustup's toolchains, which only a pin by the
/// library's own SHA-256, built by the host, holds; the program itself may reach none of them
/// (`toolchain_reached`).
fn build_private(qwer: &Path) -> Result<(PathBuf, Parsed), String> {
    let bytes = crate::error::read_file(qwer).map_err(|e| format!("cannot read {}: {}", qwer.display(), e))?;
    let hash = crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    // The bytes built are the ones quillo.confirmed holds it to, read once here: the file was read
    // apart where it was judged (`confirm::plugin_ok`), and one put in its place since was built
    // (FEEDBACK83.md, Q-1305, found by the review of 152bc1b; branch feedback82-85).
    if let Some(want) = crate::confirm::confirmed_sha(qwer) {
        if want != hash {
            return Err(format!("{} changed since it was read: its SHA-256 is {} now, not the one confirmed; it does not load", qwer.display(), hash));
        }
    }
    let src = String::from_utf8(bytes.clone()).map_err(|_| format!("{} is not UTF-8 text", qwer.display()))?;
    // Nothing that builds another file in, which the hash does not cover and rustc's list of what
    // it read (`read_in`) does not show: `global_asm!(".include \"/x/evil.s\"")`, under a provider's
    // source pin with no quillo.confirmed, built the other file's code in and loaded it, as
    // `include!`, `#[link]` and the like would (FEEDBACK82.md Q-1285, FEEDBACK83.md Q-1305, found
    // by the coverage tests of 3117dea; branch feedback82-85). Judged before anything is built.
    // Where no linker's list of what it read judges the build (`linked_in`), the reading refuses
    // too what can make a `#[link]` it does not see (FEEDBACK83.md, Q-1305, found by the review
    // of e181c7e; branch feedback82-85).
    if let Some(why) = crate::confirm::built_in_refused(&qwer.display().to_string(), &src, !LINK_LISTED) {
        return Err(why);
    }
    let version = crate::install::header_version(&src);
    crate::policy::get().plugin(&stem(qwer), version.as_deref(), std::slice::from_ref(&hash))?;
    let parsed = parse(&src);
    // Loaded already (an instance, a reload): the library in memory, whose file is gone.
    let kept = BUILT_HERE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(|m| m.get(&hash).cloned());
    if let Some((lib, _)) = kept {
        if libraries().lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&lib) {
            return Ok((lib, parsed));
        }
    }
    if no_build() {
        return Err(format!(
            "the policy holds {} to its source's SHA-256, so only a library built here from that source may load, and building is off ({}); a pin by the library's own SHA-256 (as .quillo/plugins.lock has it) lets the one in .quillo/native load",
            qwer.display(),
            off_how()
        ));
    }
    let _one = BUILDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // The environment of whoever started Quillo, never what `.env` gave: a `HOME` of the program's
    // own led rustup to a toolchain the developer wrote, whose cargo ran (FEEDBACK82.md, Q-1285,
    // found in review; branch feedback82-85).
    let real = |k: &str| std::env::var_os(k).filter(|_| !crate::dotenv::set_by_file(k));
    if real("HOME").is_none() && real("CARGO_HOME").is_none() {
        return Err(format!("{} is held to its source's SHA-256 and is built here, which needs HOME (or CARGO_HOME) from whoever starts Quillo, not from .env", qwer.display()));
    }
    // Nor with a cargo home, a toolchain or a cargo the program can write (`toolchain_reached`).
    toolchain_reached(qwer)?;
    let dir = private_dir()?;
    let mut made = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut made, 0o700);
    let write = |f: &Path, b: &[u8]| -> Result<(), String> {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(f).and_then(|mut file| std::io::Write::write_all(&mut file, b)).map_err(|e| format!("cannot write {}: {}", f.display(), e))
    };
    let result = (|| {
        let src_file = dir.join(format!("{}.qwer", stem(qwer)));
        write(&src_file, &bytes)?;
        let crate_name = format!("quillo_{}_pinned", stem(qwer));
        let crate_dir = dir.join("crate");
        made.create(&crate_dir).map_err(|e| e.to_string())?;
        write(&crate_dir.join("Cargo.toml"), manifest(&crate_name, &parsed.deps).as_bytes())?;
        write(&crate_dir.join("lib.rs"), glue(&src_file, &parsed.exports).as_bytes())?;
        let target = dir.join("target");
        eprintln!("quillo: building {} (held to its SHA-256: from its source, apart)", qwer.display());
        // cargo, with the variables of `BUILD_ENV` alone, for the resolution and the build alike.
        let cargo = || {
            let mut cmd = std::process::Command::new(path_cargo());
            cmd.current_dir(cargo_dir()).env_clear();
            for k in BUILD_ENV {
                if let Some(v) = real(k) {
                    cmd.env(k, v);
                }
            }
            // Where cargo keeps what it builds on the way, its build dir, set here, in the private
            // folder: cargo 1.100 keeps it apart from the target, and a crate's dep-info is no
            // longer in `release/deps` (`read_in`). Set, not taken from whoever starts Quillo
            // (FEEDBACK83.md, Q-1305, found by CI run 45354741594 on Rust 1.100; branch
            // feedback82-85).
            cmd.env("CARGO_BUILD_BUILD_DIR", target.join("build"));
            cmd
        };
        // Resolved first, before anything is built, and judged by what cargo resolved: every
        // package but the plugin's own crate, which is the one at this manifest's path, from
        // crates.io (`packages_refused`, then `lock_refused` of the lock it wrote). The lock was
        // judged after the build, when a path dependency's build script had run, and one rewrote
        // its own block of the lock to read as crates.io's; and the plugin's crate was taken by its
        // name, which a folder's package can have (FEEDBACK83.md, Q-1305, found by the review of
        // 47371f6; branch feedback82-85). No build script runs before this; the build then takes
        // that lock as it is (`--locked`), and is refused where it changed.
        let manifest_file = crate_dir.join("Cargo.toml");
        let host = host_triple();
        let metadata = |offline: bool| {
            let mut c = cargo();
            c.args(["metadata", "--format-version", "1", "--manifest-path"]).arg(&manifest_file).stdin(std::process::Stdio::null());
            // The packages built for this host alone (`--filter-platform`), which the build
            // takes: cargo metadata wants every platform's, and where only the host's were
            // fetched (`cargo fetch --target <host>`), offline, it failed where the build works,
            // and a pinned jwt was refused (FEEDBACK82.md, Q-1285, found by the review of 5aafb04;
            // branch feedback82-85). The lock it writes is the whole resolve, judged whole.
            if let Some(h) = &host {
                c.args(["--filter-platform", h]);
            }
            if offline {
                c.arg("--offline");
            }
            c.output()
        };
        let mut resolved = metadata(false).map_err(|e| format!("cannot resolve the dependencies of {}: cargo did not run ({})", qwer.display(), e))?;
        if !resolved.status.success() {
            // Where the index cannot be reached, what it has kept.
            resolved = metadata(true).map_err(|e| format!("cannot resolve the dependencies of {}: cargo did not run ({})", qwer.display(), e))?;
        }
        if !resolved.status.success() {
            return Err(format!("cannot resolve the dependencies of {}:\n{}", qwer.display(), String::from_utf8_lossy(&resolved.stderr).trim()));
        }
        let lock_bytes = std::fs::read(crate_dir.join("Cargo.lock")).map_err(|e| format!("{} is held to its SHA-256, and the Cargo.lock its dependencies resolve to cannot be read ({}): it does not load", qwer.display(), e))?;
        let resolve_refused = packages_refused(&String::from_utf8_lossy(&resolved.stdout), &crate_dir).or_else(|| lock_refused(&String::from_utf8_lossy(&lock_bytes), &crate_name));
        if let Some(why) = resolve_refused {
            return Err(format!(
                "{} is held to its SHA-256, and its dependencies resolve to {}, whose code that hash does not cover: it does not load, and nothing was built (take each dependency from crates.io by its version)",
                qwer.display(),
                why
            ));
        }
        let mut cmd = cargo();
        // The plugin's own crate is built with its LLVM IR beside it, and the linker lists each
        // file it reads (`judged_args`), so the build is judged where the assembler and the linker
        // act, as `read_in` judges it where rustc reads (FEEDBACK83.md, Q-1305, found by the
        // review of e181c7e; branch feedback82-85).
        // In the target, among what the linker may write (`link_args_refused` judges its name).
        let list = target.join("linked.list");
        let out = cmd
            .args(["rustc", "--release", "--lib", "--locked", "--message-format=short", "--manifest-path"])
            .arg(crate_dir.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .arg("--")
            .args(judged_args(&list))
            .output()
            .map_err(|e| format!("cannot build {}: cargo did not run ({})", qwer.display(), e))?;
        if !out.status.success() {
            let log = String::from_utf8_lossy(&out.stderr);
            // A linker that does not list what it reads (`judged_args`): said so, and the build is
            // refused (FEEDBACK83.md, Q-1305, found by the review of a86f326; branch feedback82-85).
            if let Some(line) = linker_lists_not(&log).filter(|_| cfg!(target_os = "linux")) {
                return Err(no_link_list(qwer, line.trim()));
            }
            let errors: Vec<&str> = log.lines().filter(|l| !l.trim_start().starts_with("Compiling") && !l.trim_start().starts_with("Updating") && !l.trim_start().starts_with("Locking")).collect();
            return Err(format!("cannot build {}:\n{}", qwer.display(), errors.join("\n")));
        }
        // The lock it built with is the one judged, byte for byte: a build script that wrote it
        // after the judge is no change that passes.
        if std::fs::read(crate_dir.join("Cargo.lock")).ok().as_deref() != Some(lock_bytes.as_slice()) {
            return Err(format!("{} is held to its SHA-256, and its Cargo.lock changed while it was built: it does not load, and what was built is not kept", qwer.display()));
        }
        // Judged by what the compiler read: nothing but its source and Quillo's glue. Else its
        // library is not kept, nor recorded, and the private folder goes (`result`).
        if let Some(other) = read_in(&target, &crate_name, &crate_dir, &[crate_dir.join("lib.rs"), src_file.clone()])? {
            return Err(format!(
                "{} is held to its SHA-256, and building it read {}, which that hash does not cover: it does not load, and what was built is not kept (put that code in {})",
                qwer.display(),
                other.display(),
                qwer.display()
            ));
        }
        // Nor any assembly of its own crate: the assembler reads what `.include` and `.incbin`
        // name, and no list says so. A spelling the reading of its text did not see,
        // `m!(! core::arch::global_asm)` with `$($p)* $b (".incbin ...")`, built another file's
        // bytes in, which changed under the same SHA-256.
        if let Some(line) = assembled_in(&target, &crate_name)? {
            return Err(format!(
                "{} is held to its SHA-256, and building it assembled code of its own (`{}` in rustc's IR), whose `.include` and `.incbin` read files that hash does not cover: it does not load, and what was built is not kept (write that code in Rust, without assembly)",
                qwer.display(),
                crate::confirm::escaped(&line)
            ));
        }
        // Nor a linker's command line that names a library, a search folder or a file elsewhere
        // than the build's own folder, the Rust toolchain's lib/rustlib or the system's library
        // folders, or names one with `..` (`link_args_refused`), judged as it was given: lld lists
        // what it read with `..` taken out by its text (FEEDBACK83.md, Q-1305, found by the review
        // of a86f326; branch feedback82-85).
        let trusted = Trusted::of(&target);
        let printed = String::from_utf8_lossy(&out.stdout);
        let line = printed.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        if let Some(why) = link_args_refused(line, &crate_dir, &|p: &Path| trusted.may_read(p)) {
            return Err(format!(
                "{} is held to its SHA-256, and its linker was given {}, which that hash does not cover: it does not load, and what was built is not kept (link only the system's libraries and what its crates build)",
                qwer.display(),
                why
            ));
        }
        // Nor a library or an object file the linker read from elsewhere than the build's own
        // folder, the Rust toolchain or the system: `m!(/// x\n[link(name = "evil", kind =
        // "static")])`, a doc comment's `#` handed to a macro, linked libevil.a.
        if let Some(other) = linked_in(&list, &crate_dir, &target)? {
            return Err(format!(
                "{} is held to its SHA-256, and its linker read {}, which is not the build's own, the Rust toolchain's or the system's, and which that hash does not cover: it does not load, and what was built is not kept (link only the system's libraries and what its crates build)",
                qwer.display(),
                other.display()
            ));
        }
        let built = target.join("release").join(format!("{}{}.{}", std::env::consts::DLL_PREFIX, crate_name, std::env::consts::DLL_EXTENSION));
        let lib = dir.join(format!("{}{}-{}.{}", std::env::consts::DLL_PREFIX, lib_stem(qwer), &hash[..16], std::env::consts::DLL_EXTENSION));
        let built_bytes = std::fs::read(&built).map_err(|e| format!("cannot read {}: {}", built.display(), e))?;
        // Nor a library that has the system's loader load another one than the system's
        // (`loads_refused`): what was linked is judged, and what the library loads by name too.
        if let Some(why) = loads_refused(&built_bytes) {
            return Err(format!("{} is held to its SHA-256, and the library built from it {}: it does not load, and what was built is not kept (link only the system's libraries)", qwer.display(), why));
        }
        let want = crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(&built_bytes));
        // Its crate and target go; the library is opened as the bytes judged, a private copy only
        // this process can change (`private_library`; found by the review of 0a3aeb9).
        let _ = std::fs::remove_dir_all(&target);
        let _ = std::fs::remove_dir_all(&crate_dir);
        let lib = private_library(&built_bytes, &lib.file_name().map_or_else(|| "library".to_string(), |n| n.to_string_lossy().into_owned()), Some(&dir))?;
        // The copy a later use of these bytes reuses: a confirmed plugin's reload reads them from
        // `.quillo/native` (`load_copy`), and was loaded again, its state lost.
        keep_copy(&want, &lib);
        BUILT_HERE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(hash.clone(), (lib.clone(), want));
        PRIVATE_DIRS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((lib.clone(), dir.clone()));
        Ok(lib)
    })();
    match result {
        Ok(lib) => Ok((lib, parsed)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

/// The first file the compiler read to build the crate `crate_name` in `target` that is not one of
/// `own`, if it read one: its dep-info, `release/deps/<crate_name>.d` (`-<hash>.d` but for a
/// cdylib), each name in it from `crate_dir`, where cargo runs rustc, which rustc writes
/// with every source file it read for the crate itself (an out-of-line module, `#[path]`,
/// `include!`, `include_str!`, `include_bytes!`, and what a proc macro tells it it reads), not
/// those of its dependencies, which cargo's own `.d` beside the library lists too. A list that is
/// not there, or not one, refuses the build. A reading of the plugin's tokens says such a file
/// before it is built (`confirm::builds_in`), but a hand-written lexer reads otherwise than rustc
/// somewhere: a shebang line, a byte order mark, an escape read a few characters ahead each put
/// it out of step, and a dependency's macro (`doc_comment::doctest!("x")`) includes a file with
/// no word of it in the plugin. So a pinned build is judged where the compiler read
/// (FEEDBACK83.md, Q-1305, found by the review of 152bc1b; branch feedback82-85). A proc macro that
/// reads a file without telling rustc is not seen.
fn read_in(target: &Path, crate_name: &str, crate_dir: &Path, own: &[PathBuf]) -> Result<Option<PathBuf>, String> {
    let lists = dep_info_of(target, crate_name);
    let [list] = lists.as_slice() else {
        return Err(format!("the compiler's list of what it read to build {} is not in {}, or is not one ({} found): it does not load", crate_name, target.display(), lists.len()));
    };
    let text = std::fs::read_to_string(&list).map_err(|e| format!("cannot read {}: {}", list.display(), e))?;
    // Each name as rustc wrote it, a relative one from the crate's folder as rustc reads it, and
    // never resolved through the links there are now: compared so, a link swapped back after
    // the build read as the source (FEEDBACK83.md, Q-1305, found by the review of 0009010; branch
    // feedback82-85). The private folder is made at its real path (`private_dir`), and `own` are
    // the paths Quillo wrote into it, so the source and the glue are named as they are.
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let names = make_names(line);
        // `out: a b c` lists what `out` was made of; `a:` names `a` alone.
        let read: &[String] = if names.len() > 1 { &names[1..] } else { &names[..] };
        for r in read {
            let p = crate_dir.join(r);
            if !own.contains(&p) {
                return Ok(Some(p));
            }
        }
    }
    Ok(None)
}

/// What is said where the linker does not list what it reads.
fn no_link_list(qwer: &Path, line: &str) -> String {
    format!(
        "{} is held to its SHA-256 and built here, and this build's linker does not take `--dependency-file`, the list of what it reads that judging the build needs ({}): it does not load (use lld, as Rust does by default on x86_64 Linux since 1.90, or GNU ld from binutils 2.35 on)",
        qwer.display(),
        crate::confirm::escaped(line)
    )
}

/// Whether the linker of a pinned build lists what it read (`judged_args`): Apple's ld and the
/// GNU ld (2.35 on), lld and mold of Linux do. Elsewhere the reading judges alone, and refuses
/// more (`confirm::built_in_refused`'s `strict`).
const LINK_LISTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

/// What `cargo rustc` is given past `--` for the plugin's own crate in a pinned build: its LLVM IR
/// beside the library (`assembled_in`), and the linker's list of each file it read, written to
/// `list` (`linked_in`): Apple's ld's `-dependency_info`, Linux's linkers' `--dependency-file`
/// (FEEDBACK83.md, Q-1305, found by the review of e181c7e; branch feedback82-85).
fn judged_args(list: &Path) -> Vec<String> {
    // And the linker's command line on stdout (`link_args_refused`).
    let mut args = vec!["--emit=llvm-ir,link".to_string(), "--print".to_string(), "link-args".to_string()];
    let linker = |a: &str| ["-C".to_string(), format!("link-arg={}", a)];
    if cfg!(target_os = "macos") {
        for a in ["-Xlinker", "-dependency_info", "-Xlinker", &list.display().to_string()] {
            args.extend(linker(a));
        }
    } else if cfg!(target_os = "linux") {
        for a in ["-Xlinker", &format!("--dependency-file={}", list.display())] {
            args.extend(linker(a));
        }
    }
    args
}

/// The first line of the LLVM IR of the crate `crate_name` built in `target` that assembles: a
/// `module asm` (`global_asm!`) or a call of inline assembly (`asm!`, `naked_asm!`), whose
/// `.include` and `.incbin` have the assembler read a file no list names. The IR is the crate's
/// own: what Quillo's glue and std put in it has none (a plugin of Rust alone, with serde_json,
/// has no line of it), and a dependency's own assembly is in its own crate, built from crates.io's
/// bytes. IR that is not there, one file per codegen unit or `<crate>.ll`, refuses the build
/// (FEEDBACK83.md, Q-1305, found by the review of e181c7e; branch feedback82-85).
fn assembled_in(target: &Path, crate_name: &str) -> Result<Option<String>, String> {
    let files = ir_of(target, crate_name);
    if files.is_empty() {
        return Err(format!("the compiler's IR of {} is not in {}: it does not load", crate_name, target.display()));
    }
    for f in files {
        let text = std::fs::read_to_string(&f).map_err(|e| format!("cannot read {}: {}", f.display(), e))?;
        if let Some(line) = ir_assembly(&text) {
            return Ok(Some(line.chars().take(160).collect()));
        }
    }
    Ok(None)
}

/// The `.ll` files of the crate `crate_name` in `target`: `<crate>.ll`, and `<crate>.<..>.ll` for
/// each codegen unit, in the folder rustc wrote its dep-info to (`dep_info_of`), as it writes all
/// it emits there: `release/deps` up to cargo 1.99, a folder of 1.100's build dir after.
fn ir_of(target: &Path, crate_name: &str) -> Vec<PathBuf> {
    let (alone, dotted, dashed) = (format!("{}.ll", crate_name), format!("{}.", crate_name), format!("{}-", crate_name));
    let ours = |p: &Path| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".ll") && (n == alone || n.starts_with(&dotted) || n.starts_with(&dashed)));
    let mut found: Vec<PathBuf> = dep_info_of(target, crate_name)
        .iter()
        .filter_map(|d| d.parent())
        .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()))
        .filter(|p| p.is_file() && ours(p))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// The first line of LLVM IR `text` that assembles: `module asm "..."`, or a call of inline
/// assembly, the word `asm` outside its strings and its comment after `call`, `invoke` or
/// `callbr` (`call void asm sideeffect "nop", ""()`), each with a template that is not empty. An
/// empty one is no assembly: rustc writes `asm sideeffect "", "~{memory}"()` and `"", "r,~{memory}"`
/// for `black_box` and the fences std's and tokio's code reach, which read nothing (found
/// building the catalog's amqp.qwer). A string of the plugin's that says `asm` is a constant's
/// `c"..."`, never a call.
fn ir_assembly(text: &str) -> Option<&str> {
    for line in text.lines() {
        if !line.contains("asm") {
            continue;
        }
        // The line as words and strings (`"..."`, whose `"` is written `\22`), to its comment.
        let mut toks: Vec<(bool, String)> = Vec::new();
        let mut cur = String::new();
        let mut quoted = false;
        for c in line.chars() {
            match c {
                '"' if quoted => {
                    toks.push((true, std::mem::take(&mut cur)));
                    quoted = false;
                }
                '"' => {
                    if !cur.is_empty() {
                        toks.push((false, std::mem::take(&mut cur)));
                    }
                    quoted = true;
                }
                ';' if !quoted => break,
                c if quoted => cur.push(c),
                c if c.is_whitespace() || c == ',' || c == '(' => {
                    if !cur.is_empty() {
                        toks.push((false, std::mem::take(&mut cur)));
                    }
                }
                c => cur.push(c),
            }
        }
        if !cur.is_empty() && !quoted {
            toks.push((false, cur));
        }
        let word = |k: usize, w: &str| toks.get(k).is_some_and(|(q, t)| !q && t == w);
        let at = if word(0, "module") && word(1, "asm") {
            Some(1)
        } else {
            toks.iter().position(|(q, t)| !q && t == "asm").filter(|i| toks[..*i].iter().any(|(q, t)| !q && matches!(t.as_str(), "call" | "invoke" | "callbr")))
        };
        // Its template: the first string after `asm`.
        if let Some(i) = at {
            if toks[i + 1..].iter().find(|(q, _)| *q).is_some_and(|(_, t)| !t.is_empty()) {
                return Some(line);
            }
        }
    }
    None
}

/// The first file the linker of a pinned build read, as its list (`list`, `judged_args`) has
/// them, that is not one it may read (`trusted`): a library a `#[link]` named, from its search
/// paths or a path, which its SHA-256 does not cover, however the attribute was made. A list that
/// is not there, or has nothing in it, refuses the build. Where no list is known, nothing
/// (`LINK_LISTED`) (FEEDBACK83.md, Q-1305, found by the review of e181c7e; branch feedback82-85).
fn linked_in(list: &Path, crate_dir: &Path, target: &Path) -> Result<Option<PathBuf>, String> {
    if !LINK_LISTED {
        return Ok(None);
    }
    let bytes = std::fs::read(list).map_err(|e| format!("the linker's list of what it read is not in {} ({}): it does not load", list.display(), e))?;
    let trusted = Trusted::of(target);
    linked_from(&bytes, crate_dir, &|p: &Path| trusted.may_read(p)).map_err(|e| format!("{}, {}: it does not load", e, list.display()))
}

/// `linked_in` of a list's bytes, judged as a pinned build in `target` is (`Trusted`). Public so
/// the folders a build may read from are tested on their own.
pub fn linked_judged(bytes: &[u8], crate_dir: &Path, target: &Path) -> Result<Option<PathBuf>, String> {
    let trusted = Trusted::of(target);
    linked_from(bytes, crate_dir, &|p: &Path| trusted.may_read(p))
}

/// `linked_in`, of a list's bytes as this system's linker writes them (`link_inputs`): the first
/// file it names that `may_read` does not take, as it is resolved through every link
/// (`resolved_strict`). One that cannot be resolved is that file: before, it was taken as its
/// text, and a framework named `<sdk>/System/Library/Frameworks/../../(x40)/w/s/E`, past what
/// `realpath` reads, passed as inside the SDK (FEEDBACK83.md, Q-1305, found by the review of
/// a86f326; branch feedback82-85). Public so its reading of a list is tested on its own.
pub fn linked_from(bytes: &[u8], crate_dir: &Path, may_read: &dyn Fn(&Path) -> bool) -> Result<Option<PathBuf>, String> {
    let inputs = link_inputs(bytes, crate_dir);
    if inputs.is_empty() {
        return Err("the linker's list of what it read has nothing in it".to_string());
    }
    Ok(inputs.into_iter().find(|p| !resolved_strict(p).is_some_and(|r| may_read(&r))))
}

/// The files a linker's list (`judged_args`) names as read: Apple's ld writes records of an
/// opcode byte and a path ended by a NUL (`0x10` a file read; `0x11` one looked for and not
/// found, `0x40` the output and `0x00` the linker's version, not read); Linux's linkers a make
/// rule (`dep_file_inputs`). A relative name is from the crate's folder, where cargo runs rustc.
fn link_inputs(bytes: &[u8], crate_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(target_os = "macos") {
        let mut i = 0;
        while i < bytes.len() {
            let op = bytes[i];
            let end = bytes[i + 1..].iter().position(|b| *b == 0).map_or(bytes.len(), |e| i + 1 + e);
            if op == 0x10 {
                out.push(crate_dir.join(String::from_utf8_lossy(&bytes[i + 1..end]).as_ref()));
            }
            i = end + 1;
        }
    } else {
        out.extend(dep_file_inputs(&String::from_utf8_lossy(bytes)).into_iter().map(|n| crate_dir.join(n)));
    }
    out
}

/// The files a `--dependency-file` names as read, as lld and GNU ld write it: the output, `:`, each
/// file read (` \` then a line break between them), then a rule of each file alone; in a name a
/// space is `\ `, a `#` is `\#` and a `$` is `$$` (lld's `printFilename`), which a reading that
/// undid only `\ ` took for other names. Each name but the output's, once. lld writes each name
/// with its `..` taken out by its text (`remove_dots`), not as it was read through a link, so the
/// list is the second judge; the first is the linker's command line (`link_args_refused`)
/// (FEEDBACK83.md, Q-1305, found by the review of a86f326; branch feedback82-85). Public so it is
/// tested on every system.
pub fn dep_file_inputs(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    let push = |cur: &mut String, names: &mut Vec<String>| {
        let n = std::mem::take(cur);
        let n = n.strip_suffix(':').map(str::to_string).unwrap_or(n);
        if !n.is_empty() && !names.contains(&n) {
            names.push(n);
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.peek() {
                Some(' ' | '#') => cur.push(chars.next().unwrap_or(' ')),
                Some('\n') => {
                    chars.next();
                    push(&mut cur, &mut names);
                }
                Some('\r') => {
                    chars.next();
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    push(&mut cur, &mut names);
                }
                _ => cur.push('\\'),
            },
            '$' if chars.peek() == Some(&'$') => {
                chars.next();
                cur.push('$');
            }
            c if c.is_whitespace() => push(&mut cur, &mut names),
            c => cur.push(c),
        }
    }
    push(&mut cur, &mut names);
    // The first is the output.
    if !names.is_empty() {
        names.remove(0);
    }
    names
}

/// Where `p` is, resolved through every link: by `canonicalize`; for a path that is not there now
/// (rustc's temporary folder, gone once it has linked), by its longest part that is there, resolved,
/// and the rest, in which no `..` may be. None where it cannot be told (a path past what the system
/// resolves, any other error), which refuses it: never its text (FEEDBACK83.md, Q-1305, found by
/// the review of a86f326; branch feedback82-85).
fn resolved_strict(p: &Path) -> Option<PathBuf> {
    match p.canonicalize() {
        Ok(r) => return Some(r),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return None,
        Err(_) => {}
    }
    let mut rest = Vec::new();
    let mut there = p;
    loop {
        // A last part that is `..` (or none) has no name: refused.
        let (up, name) = (there.parent()?, there.file_name()?);
        rest.push(name.to_os_string());
        there = up;
        match there.canonicalize() {
            Ok(r) => return Some(rest.iter().rev().fold(r, |acc, n| acc.join(n))),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return None,
            Err(_) => {}
        }
    }
}

/// What a pinned build's compiler and linker may read, and its library load (FEEDBACK83.md,
/// Q-1305, found by the reviews of e181c7e and a86f326; branch feedback82-85): its own folder (the
/// target), the Rust toolchain's `lib/rustlib` (its rlibs, its self-contained linker and C
/// runtime), not the whole sysroot, which is `/usr` for a distribution's Rust; and the system's
/// library folders, of each file that is root's alone (`system_owned`): `/usr/lib`, `/lib`,
/// `/usr/lib64`, `/lib64`, `/usr/lib32`, `/lib32`, `/System/Library`, and on macOS the developer
/// folder whose SDK the linker takes (`developer_dir`). Never what the program can reach
/// (`program_reach`), whoever owns it: under `--allow-path /usr/share/nginx/html` that folder's
/// files were root's.
struct Trusted {
    own: Vec<PathBuf>,
    system: Vec<PathBuf>,
    reach: Vec<(PathBuf, bool)>,
}

impl Trusted {
    fn of(target: &Path) -> Trusted {
        let own: Vec<PathBuf> = [target.canonicalize().ok(), toolchain_sysroot().and_then(|s| s.join("lib").join("rustlib").canonicalize().ok()), developer_dir()].into_iter().flatten().collect();
        let mut system: Vec<PathBuf> = Vec::new();
        for d in ["/usr/lib", "/lib", "/usr/lib64", "/lib64", "/usr/lib32", "/lib32", "/System/Library"] {
            if let Some(r) = Path::new(d).canonicalize().ok().filter(|r| system_owned(r) && !system.contains(r)) {
                system.push(r);
            }
        }
        Trusted { own, system, reach: program_reach() }
    }

    /// Whether the resolved path `p` (`resolved_strict`) may be read.
    fn may_read(&self, p: &Path) -> bool {
        if reached(p, &self.reach).is_some() {
            return false;
        }
        self.own.iter().any(|r| crate::statics::holds(r, p)) || (self.system.iter().any(|r| crate::statics::holds(r, p)) && system_owned(p))
    }
}

/// The arguments of the linker rustc ran for the plugin's crate, as `--print link-args` prints
/// them (`env -u X NAME="..." "cc" "-arg" ...`): each word, its quotes taken off (`\` keeps the
/// character after it), past `env`, its `-u NAME` and the variables it sets, from the program on.
pub fn printed_args(line: &str) -> Vec<String> {
    let mut words: Vec<(String, bool)> = Vec::new();
    let (mut cur, mut quoted, mut any, mut was_quoted) = (String::new(), false, false, false);
    let mut chars = line.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
                was_quoted = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    words.push((std::mem::take(&mut cur), was_quoted));
                }
                any = false;
                was_quoted = false;
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any || !cur.is_empty() {
        words.push((cur, was_quoted));
    }
    let mut i = 0;
    if words.first().is_some_and(|(w, q)| !q && w == "env") {
        i = 1;
        while words.get(i).is_some_and(|(w, q)| !q && w == "-u") {
            i += 2;
        }
    }
    let assignment = |w: &str| w.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && !n.as_bytes()[0].is_ascii_digit());
    while words.get(i).is_some_and(|(w, _)| assignment(w)) {
        i += 1;
    }
    words.into_iter().skip(i).map(|(w, _)| w).collect()
}

/// Why the linker's command line `printed` (`--print link-args`) may not build a pinned plugin, if
/// it may not, judged as it was given, before the list of what the linker read, which lld writes
/// with `..` taken out by its text (`/srv/app/S/../../../bin/sh` with `S` a link listed as
/// `/bin/sh`): a search folder (`-L`, `-F`), a library (`-l`, `-l:`, a path), a framework named
/// by a path, a folder its tools are taken from (`-B`, `-fuse-ld=`), and each other argument that
/// names a file, inside `-Wl,` and `-Xlinker` too, each refused where it has a `..` or, resolved
/// through every link (`resolved_strict`), `may_read` does not take it; and an `-rpath` or a
/// linker plugin outright. A relative name is from `crate_dir`. The program itself (`cc`) is the
/// one on PATH, which `toolchain_reached` judges (FEEDBACK83.md, Q-1305, found by the review of
/// a86f326; branch feedback82-85). Public so it is tested on every system.
pub fn link_args_refused(printed: &str, crate_dir: &Path, may_read: &dyn Fn(&Path) -> bool) -> Option<String> {
    let words = printed_args(printed);
    if words.len() < 2 {
        return Some("rustc printed no linker command for it".to_string());
    }
    // The linker's own arguments, `-Wl,a,b` and `-Xlinker a`, among the driver's, each with
    // whether it is the linker's (whose `-Bstatic` is no folder, where the driver's `-B` is one).
    let mut args: Vec<(String, bool)> = Vec::new();
    let mut i = 1;
    while i < words.len() {
        let w = &words[i];
        if let Some(rest) = w.strip_prefix("-Wl,") {
            args.extend(rest.split(',').map(|a| (a.to_string(), true)));
        } else if w == "-Xlinker" {
            args.extend(words.get(i + 1).map(|a| (a.clone(), true)));
            i += 1;
        } else {
            args.push((w.clone(), false));
        }
        i += 1;
    }
    let path = |p: &str| -> Option<String> {
        let pb = Path::new(p);
        if pb.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Some(format!("`{}`, a path with `..`", p));
        }
        let at = crate_dir.join(pb);
        match resolved_strict(&at) {
            Some(r) if may_read(&r) => None,
            Some(r) => Some(format!("`{}` ({}), which is not the build's own, the Rust toolchain's or the system's", p, r.display())),
            None => Some(format!("`{}`, which cannot be resolved", p)),
        }
    };
    // Flags whose next argument is a path, a framework's name, or nothing to judge.
    const PATH_NEXT: &[&str] = &["-L", "-F", "-B", "-o", "-isysroot", "-syslibroot", "-force_load", "-filelist", "-exported_symbols_list", "-unexported_symbols_list", "-dependency_info", "-order_file", "-map", "-T", "--version-script", "--dependency-file", "-reexport_library", "-weak_library", "-lazy_library", "-upward_library", "-sectcreate"];
    const FRAMEWORK: &[&str] = &["-framework", "-weak_framework", "-needed_framework", "-reexport_framework", "-lazy_framework", "-upward_framework"];
    let mut k = 0;
    while k < args.len() {
        let (a, linker) = (args[k].0.as_str(), args[k].1);
        let next = args.get(k + 1).map(|(n, _)| n.as_str());
        let plugin = ["-plugin", "--plugin", "-fplugin", "-lto_library", "--load-pass-plugin"].iter().any(|f| a == *f || a.starts_with(&format!("{}=", f)));
        let why = if a == "-rpath" || a.starts_with("-rpath=") || a.starts_with("--rpath") || a == "-R" || plugin {
            Some(format!("`{}`, which the reading of a pinned build takes from no one", a))
        } else if FRAMEWORK.contains(&a) {
            k += 1;
            next.filter(|n| n.contains('/') || n.contains("..")).map(|n| format!("the framework `{}`, named by a path", n))
        } else if PATH_NEXT.contains(&a) && !(linker && a == "-B") {
            k += 1;
            // `-sectcreate seg sect file`: its file is the third.
            let n = if a == "-sectcreate" {
                k += 2;
                args.get(k).map(|(n, _)| n.as_str())
            } else {
                next
            };
            n.and_then(path)
        } else if let Some(v) = ["-L", "-F", "-B"].iter().filter(|f| !(linker && **f == "-B")).find_map(|f| a.strip_prefix(f)).filter(|v| !v.is_empty()) {
            path(v)
        } else if let Some(v) = a.strip_prefix("-l") {
            let v = v.strip_prefix(':').unwrap_or(v);
            if v.contains('/') || v.contains("..") {
                path(v)
            } else {
                None
            }
        } else if let Some(v) = a.strip_prefix('@') {
            path(v)
        } else if let Some((_, v)) = a.split_once('=').filter(|(_, v)| v.contains('/')) {
            path(v)
        } else if a.contains('/') {
            path(a)
        } else {
            None
        };
        if let Some(why) = why {
            return Some(why);
        }
        k += 1;
    }
    None
}

/// Whether a failed pinned build's log says its linker does not take `--dependency-file` (GNU ld
/// before binutils 2.35: RHEL 8, Ubuntu 20.04, Amazon Linux 2), which judging it needs: the line
/// that says so (FEEDBACK83.md, Q-1305, found by the review of a86f326; branch feedback82-85).
/// Only the linker's own line: one that starts with its name (`/usr/bin/ld:`, `ld.lld:`,
/// `mold:`), after rustc's `= note:`, and says the option is not known. A line of a plugin's
/// `compile_error!` or a build script's warning that held those words refused every later pinned
/// build of the run (found by the review of 0a3aeb9); nor is what is found remembered past its build.
pub fn linker_lists_not(log: &str) -> Option<&str> {
    log.lines().find(|l| {
        let t = l.trim_start();
        let t = t.strip_prefix("= note:").unwrap_or(t).trim_start();
        let Some((who, what)) = t.split_once(": ") else { return false };
        let name = who.rsplit('/').next().unwrap_or(who);
        let linker = matches!(name, "ld" | "ld.bfd" | "ld.gold" | "ld.lld" | "lld" | "rust-lld" | "mold" | "ld.mold") || (name.ends_with("-ld") && !name.contains(' '));
        linker && what.contains("--dependency-file") && ["unrecognized option", "unrecognised option", "unknown option", "unknown argument", "unknown command line option"].iter().any(|w| what.contains(w))
    })
}

/// Why the library `bytes` may not load where a hold or a pin by hash holds it, if it may not: what
/// it has the system's loader load besides it, which its SHA-256 does not cover. Mach-O (thin, or
/// each slice of a fat one): each library it loads by its install name (`LC_LOAD_DYLIB`, weak,
/// re-exported, lazy, upward) must be under `/usr/lib/` or `/System/Library/` (the dyld shared
/// cache's), and it may have no `LC_RPATH`, no `@rpath`, `@loader_path` or `@executable_path`, no
/// `..` and no `LC_DYLD_ENVIRONMENT`. ELF: each `DT_NEEDED` the C runtime's (libc, libm, libdl,
/// libpthread, librt, libutil, libgcc_s, the dynamic loader), by its name alone, and no
/// `DT_RPATH`, `DT_RUNPATH`, `DT_AUXILIARY` or `DT_FILTER`. Before, a plugin linked against a
/// library by a framework's path loaded `rt/libE.dylib` by its install name, never judged, and a
/// new libE.dylib ran under the same SHA-256; a library pinned by its own hash loads others by
/// theirs too (FEEDBACK83.md, Q-1305, found by the review of a86f326; branch feedback82-85).
/// Public so it is tested on every system.
pub fn loads_refused(bytes: &[u8]) -> Option<String> {
    let at = |o: usize, n: usize| bytes.get(o..o.checked_add(n)?);
    let unreadable = || Some(NOT_A_LIBRARY.to_string());
    match at(0, 4) {
        Some([0xcf, 0xfa, 0xed, 0xfe]) | Some([0xce, 0xfa, 0xed, 0xfe]) => macho_loads(bytes),
        Some([0xca, 0xfe, 0xba, 0xbe]) | Some([0xca, 0xfe, 0xba, 0xbf]) => {
            let wide = bytes[3] == 0xbf;
            let be = |o: usize, n: usize| -> Option<u64> { at(o, n).map(|b| b.iter().fold(0u64, |acc, x| (acc << 8) | *x as u64)) };
            let Some(n) = be(4, 4) else { return unreadable() };
            if n == 0 || n > 64 {
                return unreadable();
            }
            // Each slice judged, and one for this machine, the one dyld loads, there (found by
            // the review of 0a3aeb9).
            let mut mine = false;
            for i in 0..n as usize {
                let e = 8 + i * if wide { 32 } else { 20 };
                let (cpu, off, size) = if wide { (be(e, 4), be(e + 8, 8), be(e + 16, 8)) } else { (be(e, 4), be(e + 8, 4), be(e + 12, 4)) };
                let (Some(cpu), Some(off), Some(size)) = (cpu, off, size) else { return unreadable() };
                let Some(slice) = usize::try_from(off).ok().zip(usize::try_from(size).ok()).and_then(|(o, s)| at(o, s)) else { return unreadable() };
                mine |= Some(cpu as u32) == host_cpu();
                if let Some(why) = macho_loads(slice) {
                    return Some(why);
                }
            }
            if mine || host_cpu().is_none() {
                None
            } else {
                Some("has no slice for this machine's processor".to_string())
            }
        }
        Some([0x7f, b'E', b'L', b'F']) => elf_loads(bytes),
        _ if cfg!(any(target_os = "macos", target_os = "linux")) => unreadable(),
        _ => None,
    }
}

/// Whether the folders of the install name `n` are the system's alone, as dyld reads them: the
/// nearest one there, resolved, and each above it, root's, that no one else may write in (a folder
/// with the sticky bit lets no one rename what is root's in it). One not there yet is judged by
/// its nearest folder that is, in which only root could make it.
fn system_folders(n: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mut at = Path::new(n).parent();
        while let Some(d) = at {
            if d.exists() {
                break;
            }
            at = d.parent();
        }
        let Some(real) = at.and_then(|d| d.canonicalize().ok()) else { return false };
        real.ancestors().all(|a| std::fs::symlink_metadata(a).is_ok_and(|m| m.uid() == 0 && (m.mode() & 0o022 == 0 || (m.is_dir() && m.mode() & 0o1000 != 0))))
    }
    #[cfg(not(unix))]
    {
        let _ = n;
        true
    }
}

/// Whether dyld's shared cache holds the library `n` (macOS 11 on keeps the system's libraries
/// there, not as files): `_dyld_shared_cache_contains_path`, asked by its name, so a macOS without
/// it is asked nothing (false).
fn in_shared_cache(n: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        static ASK: OnceLock<usize> = OnceLock::new();
        let f = *ASK.get_or_init(|| {
            // SAFETY: dlsym with RTLD_DEFAULT and a NUL-ended name only looks the name up.
            unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"_dyld_shared_cache_contains_path".as_ptr()) as usize }
        });
        let Ok(c) = std::ffi::CString::new(n) else { return false };
        if f == 0 {
            return false;
        }
        // SAFETY: the symbol is dyld's `bool _dyld_shared_cache_contains_path(const char*)`, given
        // a NUL-ended path.
        let ask: unsafe extern "C" fn(*const libc::c_char) -> bool = unsafe { std::mem::transmute(f) };
        // SAFETY: that function, given a NUL-ended path it only reads.
        unsafe { ask(c.as_ptr()) }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = n;
        false
    }
}

/// The system's page size, which a loader maps a library's segments by.
fn page_size() -> u64 {
    #[cfg(unix)]
    {
        // SAFETY: sysconf takes a name and returns a number, -1 where it has none.
        let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if n > 0 {
            return n as u64;
        }
    }
    4096
}

/// This machine's processor as Mach-O names it (`CPU_TYPE_ARM64`, `CPU_TYPE_X86_64`).
fn host_cpu() -> Option<u32> {
    if cfg!(target_arch = "aarch64") {
        Some(0x0100_000c)
    } else if cfg!(target_arch = "x86_64") {
        Some(0x0100_0007)
    } else {
        None
    }
}

/// What `loads_refused` says of bytes that are no library this system loads, or not one it reads.
const NOT_A_LIBRARY: &str = "is not a library this system loads";

/// `loads_refused` of one Mach-O image (little-endian, 32 or 64 bits), its load commands read as
/// dyld reads them: `ncmds` of them inside `sizeofcmds`, each inside the file. And its own install
/// name (`LC_ID_DYLIB`) may be no system library's: dyld takes a library loaded once for every
/// later load of its install name, and one named `/usr/lib/libqprobe.dylib` stood for that library
/// to a library loaded after it (FEEDBACK83.md, Q-1305, found by the review of 0a3aeb9; branch
/// feedback82-85).
fn macho_loads(b: &[u8]) -> Option<String> {
    let u32_at = |o: usize| b.get(o..o + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    let unreadable = || Some(NOT_A_LIBRARY.to_string());
    let header = if b.first() == Some(&0xcf) { 32 } else { 28 };
    let (Some(ncmds), Some(sizeofcmds)) = (u32_at(16), u32_at(20)) else { return unreadable() };
    let cmds_end = header + sizeofcmds as usize;
    if cmds_end > b.len() {
        return unreadable();
    }
    let mut off = header;
    for _ in 0..ncmds {
        let (Some(cmd), Some(size)) = (u32_at(off), u32_at(off + 4)) else { return unreadable() };
        let size = size as usize;
        if size < 8 || off + size > cmds_end {
            return unreadable();
        }
        let name = |name_at: usize| -> Option<String> {
            let o = u32_at(off + name_at)? as usize;
            let s = b.get(off + o..off + size)?;
            let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
            Some(String::from_utf8_lossy(&s[..end]).into_owned())
        };
        let system = |n: &str| (n.starts_with("/usr/lib/") || n.starts_with("/System/")) && !n.split('/').any(|c| c == "..");
        match cmd {
            // LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB, LC_LAZY_LOAD_DYLIB, LC_LOAD_UPWARD_DYLIB
            0xc | 0x8000_0018 | 0x8000_001f | 0x20 | 0x8000_0023 => {
                let Some(n) = name(8) else { return unreadable() };
                if !(system(&n) && (n.starts_with("/usr/lib/") || n.starts_with("/System/Library/"))) {
                    return Some(format!("loads {} by its install name, which is not the system's (/usr/lib, /System/Library)", crate::confirm::escaped(&n)));
                }
                // Its folders the system's alone: `/System/Library/AssetsV2/downloadDir` is root's
                // and anyone may write in it, and a library weak-loaded from there passed
                // (FEEDBACK83.md, Q-1305, found by the review of a6cee54; branch feedback82-85).
                if !system_folders(&n) {
                    return Some(format!("loads {} by its install name, whose folder others than the system may write in", crate::confirm::escaped(&n)));
                }
                // A weak load of a file that is not there, nor in dyld's shared cache: a file put
                // there later is loaded.
                if cmd == 0x8000_0018 && !Path::new(&n).exists() && !in_shared_cache(&n) {
                    return Some(format!("weak-loads {}, which is not there: a file put there later would be loaded", crate::confirm::escaped(&n)));
                }
            }
            // LC_ID_DYLIB
            0xd => {
                let Some(n) = name(8) else { return unreadable() };
                if n.starts_with("/usr/lib/") || n.starts_with("/System/") {
                    return Some(format!("names itself {} (its LC_ID_DYLIB), a system library's install name, for which it would stand to what loads after it", crate::confirm::escaped(&n)));
                }
            }
            // LC_RPATH
            0x8000_001c => return Some(format!("has an LC_RPATH ({}), where the loader looks for libraries", crate::confirm::escaped(&name(8).unwrap_or_default()))),
            // LC_DYLD_ENVIRONMENT
            0x27 => return Some("has an LC_DYLD_ENVIRONMENT".to_string()),
            _ => {}
        }
        off += size;
    }
    None
}

/// Whether `n` is the exact soname of one of the C runtime's libraries, which a Rust library needs
/// (glibc's libc, libm, libdl, libpthread, librt, libutil, libgcc_s, its dynamic loader
/// `ld-linux-<arch>.so.<n>`, musl's `libc.so`): no `$` (which glibc expands, `$ORIGIN` into a path
/// from the working folder) and no `/` can be in one. Before, a name was taken by its part before
/// `.so`, and `libc.so$ORIGIN` passed (FEEDBACK83.md, Q-1305, found by the review of 0a3aeb9;
/// branch feedback82-85).
fn runtime_soname(n: &str) -> bool {
    const EXACT: &[&str] = &["libc.so.6", "libm.so.6", "libdl.so.2", "libpthread.so.0", "librt.so.1", "libutil.so.1", "libgcc_s.so.1", "libc.so", "ld-linux.so.2", "ld64.so.1", "ld64.so.2"];
    if EXACT.contains(&n) {
        return true;
    }
    let plain = n.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'));
    // `ld-linux-<arch>.so.<n>`, and musl's `libc.musl-<arch>.so.1` and `ld-musl-<arch>.so.1`
    // (Alpine), which the exact list left out (found by the review of ce4f15d).
    let arch_so = |prefix: &str| n.strip_prefix(prefix).and_then(|r| r.split_once(".so.")).is_some_and(|(arch, v)| !arch.is_empty() && !arch.contains('.') && !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()));
    plain && (arch_so("ld-linux-") || arch_so("libc.musl-") || arch_so("ld-musl-"))
}

/// Whether a library of the system's library folders has the file name `n` (a soname another
/// library would be loaded by).
fn system_soname(n: &str) -> bool {
    !n.is_empty() && !n.contains('/') && ["/usr/lib", "/lib", "/usr/lib64", "/lib64", "/usr/lib/x86_64-linux-gnu", "/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu", "/lib/aarch64-linux-gnu"].iter().any(|d| Path::new(d).join(n).exists())
}

/// `loads_refused` of an ELF image (32 or 64 bits, either byte order), read where its loader
/// reads it: the dynamic table at its `p_vaddr`, mapped to the file through the loaded
/// segments (`PT_LOAD`), which must be where its `p_offset` says too, and its strings through
/// the segment that holds `DT_STRTAB`. Before, the table was read at `p_offset`, where ld.so does
/// not look (FEEDBACK83.md, Q-1305, found by the review of 0a3aeb9; branch feedback82-85).
fn elf_loads(b: &[u8]) -> Option<String> {
    let unreadable = || Some(NOT_A_LIBRARY.to_string());
    let (wide, big) = (b.get(4) == Some(&2), b.get(5) == Some(&2));
    let num = |o: usize, n: usize| -> Option<u64> {
        let s = b.get(o..o.checked_add(n)?)?;
        Some(if big { s.iter().fold(0u64, |a, x| (a << 8) | *x as u64) } else { s.iter().rev().fold(0u64, |a, x| (a << 8) | *x as u64) })
    };
    let word = if wide { 8 } else { 4 };
    let (phoff, phentsize, phnum) = if wide { (num(32, 8), num(54, 2), num(56, 2)) } else { (num(28, 4), num(42, 2), num(44, 2)) };
    let (Some(phoff), Some(phentsize), Some(phnum)) = (phoff, phentsize, phnum) else { return unreadable() };
    let mut loads: Vec<(u64, u64, u64)> = Vec::new();
    let mut spans: Vec<(u64, u64)> = Vec::new();
    let mut dynamic: Option<(u64, u64, u64)> = None;
    for i in 0..phnum {
        let Some(h) = i.checked_mul(phentsize).and_then(|x| phoff.checked_add(x)).and_then(|h| usize::try_from(h).ok()) else { return unreadable() };
        let Some(kind) = num(h, 4) else { return unreadable() };
        let (offset, vaddr, filesz, memsz) = if wide { (num(h + 8, 8), num(h + 16, 8), num(h + 32, 8), num(h + 40, 8)) } else { (num(h + 4, 4), num(h + 8, 4), num(h + 16, 4), num(h + 20, 4)) };
        let (Some(offset), Some(vaddr), Some(filesz), Some(memsz)) = (offset, vaddr, filesz, memsz) else { return unreadable() };
        match kind {
            1 => {
                loads.push((vaddr, offset, filesz));
                // The pages its loader maps it to.
                let page = page_size();
                let Some(end) = vaddr.checked_add(memsz.max(filesz)).and_then(|e| e.checked_add(page - 1)) else { return unreadable() };
                spans.push((vaddr / page * page, end / page * page));
            }
            2 if dynamic.is_some() => return Some("has two dynamic tables (PT_DYNAMIC)".to_string()),
            2 => dynamic = Some((offset, vaddr, filesz)),
            _ => {}
        }
    }
    // No two loaded segments on one page: ld.so maps each over the one before it (MAP_FIXED), and
    // an address read through the first was another segment's bytes (found by the review of
    // ce4f15d).
    spans.sort_unstable();
    if spans.windows(2).any(|w| w[1].0 < w[0].1) {
        return Some("has loaded segments (PT_LOAD) on the same pages, which its loader maps one over the other".to_string());
    }
    // Where an address of the loaded image is in the file, `len` bytes of it in one segment.
    let mapped = |va: u64, len: u64| -> Option<u64> { loads.iter().find(|(l_va, _, l_sz)| va >= *l_va && va.checked_add(len).is_some_and(|e| e <= l_va + l_sz)).map(|(l_va, l_off, _)| va - l_va + l_off) };
    let Some((dyn_off, dyn_va, dyn_size)) = dynamic else { return None };
    match mapped(dyn_va, dyn_size) {
        Some(at) if at == dyn_off => {}
        _ => return Some("has a dynamic table (PT_DYNAMIC) whose place in the file is not where its loader reads it".to_string()),
    }
    // Its entries read as the loader reads them, from its start to its DT_NULL, whatever its
    // `p_filesz` says, inside the segment that holds it: glibc and musl read on past a table of 16
    // bytes to a DT_RUNPATH and a DT_NEEDED after it, which this reading never saw. One with no
    // DT_NULL in its segment is no library this reading takes (FEEDBACK83.md, Q-1305, found by the
    // review of a6cee54; branch feedback82-85).
    let entry = 2 * word as u64;
    let Some(seg_end) = loads.iter().find(|(l_va, _, l_sz)| dyn_va >= *l_va && dyn_va < l_va + l_sz).map(|(_, l_off, l_sz)| l_off + l_sz) else { return unreadable() };
    let _ = dyn_size;
    let mut entries: Vec<(u64, u64)> = Vec::new();
    let mut strtab = None;
    let mut o = dyn_off;
    loop {
        if o + entry > seg_end {
            return unreadable();
        }
        let (Some(tag), Some(val)) = (num(o as usize, word), num(o as usize + word, word)) else { return unreadable() };
        if tag == 0 {
            break;
        }
        if tag == 5 {
            strtab = Some(val);
        }
        entries.push((tag, val));
        o += entry;
    }
    const STRINGS: &[u64] = &[1, 14, 15, 29, 0x7fff_fffd, 0x7fff_ffff];
    if !entries.iter().any(|(t, _)| STRINGS.contains(t)) {
        return None;
    }
    let Some(strtab) = strtab.filter(|v| mapped(*v, 1).is_some()) else { return unreadable() };
    // Each string read where its loader reads it: at `DT_STRTAB` plus its offset, an address,
    // through the segment that holds it, to its NUL inside that segment. Before, it was read in the
    // file at the string table's place plus its offset, where another segment's bytes could be.
    let string = |at: u64| -> Option<String> {
        let va = strtab.checked_add(at)?;
        let (l_va, l_off, l_sz) = loads.iter().find(|(l_va, _, l_sz)| va >= *l_va && va < l_va + l_sz)?;
        let (start, end) = (usize::try_from(va - l_va + l_off).ok()?, usize::try_from(l_off.checked_add(*l_sz)?).ok()?);
        let s = b.get(start..end.min(b.len()))?;
        let nul = s.iter().position(|c| *c == 0)?;
        Some(String::from_utf8_lossy(&s[..nul]).into_owned())
    };
    for (tag, val) in entries {
        if !STRINGS.contains(&tag) {
            continue;
        }
        let Some(n) = string(val) else { return unreadable() };
        match tag {
            1 if !runtime_soname(&n) => return Some(format!("needs {}, which is not the C runtime's", crate::confirm::escaped(&n))),
            14 if runtime_soname(&n) || n.contains('/') || n.contains('$') || system_soname(&n) => {
                return Some(format!("names itself {} (its DT_SONAME), a system library's name, for which it would stand to what loads after it", crate::confirm::escaped(&n)));
            }
            15 | 29 => return Some(format!("has a {} ({}), where the loader looks for libraries", if tag == 15 { "DT_RPATH" } else { "DT_RUNPATH" }, crate::confirm::escaped(&n))),
            0x7fff_fffd | 0x7fff_ffff => return Some(format!("has a {} ({})", if tag == 0x7fff_fffd { "DT_AUXILIARY" } else { "DT_FILTER" }, crate::confirm::escaped(&n))),
            _ => {}
        }
    }
    None
}

/// The sysroot of the Rust toolchain a pinned build used: what the `rustc` beside its cargo says
/// (`--print sysroot`), run as cargo is, in the same folder with the same variables, so rustup
/// picks the same toolchain. Asked once a run.
fn toolchain_sysroot() -> Option<PathBuf> {
    static SYSROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    SYSROOT.get_or_init(sysroot_asked).clone()
}

fn sysroot_asked() -> Option<PathBuf> {
    PathBuf::from(rustc_says(&["--print", "sysroot"])?.trim()).canonicalize().ok()
}

/// The triple of the host the `rustc` beside a pinned build's cargo builds for (`-vV`'s `host:`),
/// asked as `toolchain_sysroot` is, once a run.
fn host_triple() -> Option<String> {
    static HOST: OnceLock<Option<String>> = OnceLock::new();
    HOST.get_or_init(|| rustc_says(&["-vV"])?.lines().find_map(|l| l.strip_prefix("host:")).map(|h| h.trim().to_string()).filter(|h| !h.is_empty())).clone()
}

/// What the `rustc` beside the build's cargo prints given `args`, run as cargo is, in the same
/// folder with the same variables, so rustup picks the same toolchain; None where it fails.
fn rustc_says(args: &[&str]) -> Option<String> {
    let cargo = path_cargo();
    let rustc = cargo.with_file_name(if cfg!(windows) { "rustc.exe" } else { "rustc" });
    let mut cmd = as_built(&if rustc.is_absolute() { rustc } else { PathBuf::from("rustc") });
    cmd.args(args).stderr(std::process::Stdio::null());
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// cargo for a plugin no policy pins, in `cargo_dir`: with the environment of whoever started
/// Quillo, but for the server's secrets and what a `.env` set, which a crate's `build.rs` and
/// its macros read as cargo does (FEEDBACK125.md, Q-2030; branch feedback123-130). `--with-env`
/// names one to give it all the same. A pinned build is given a short list and no more
/// (`as_built`).
fn cargo_unpinned() -> std::process::Command {
    let mut cmd = std::process::Command::new(cargo_program());
    cmd.current_dir(cargo_dir());
    crate::dotenv::withhold(&mut cmd);
    cmd
}

/// `program`, to run as a pinned build runs what it runs: in `cargo_dir`, with the variables of
/// `BUILD_ENV` alone, as whoever started Quillo has them, and nothing to read on its input.
fn as_built(program: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.current_dir(cargo_dir()).env_clear().stdin(std::process::Stdio::null());
    for k in BUILD_ENV {
        if let Some(v) = std::env::var_os(k).filter(|_| !crate::dotenv::set_by_file(k)) {
            cmd.env(k, v);
        }
    }
    cmd
}

/// The folders the C and C++ compilers of a pinned build search on their own: `cc` and `c++` of
/// its PATH, which cc-rs runs where no variable names another (a build is given none), and which,
/// with no `-isysroot` (cc-rs gives one only for a toolchain under `.xctoolchain` or another
/// target), take `<string.h>` from `/usr/local/include` first where a file is there: ring's C
/// (jwt) built so under `--allow-path /usr/local/include` (FEEDBACK82.md, Q-1285, found by the
/// review of 5aafb04; branch feedback82-85). What each lists for `#include` (`-E -v`) and for its
/// programs and libraries (`-print-search-dirs`), with `/usr/local/include`, `/usr/include` and
/// `/usr/local/lib`, which macOS's and Linux's compilers and linkers search though a compiler does
/// not list one that is not there yet. Asked once a run.
fn compiler_folders() -> Vec<PathBuf> {
    static FOLDERS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    FOLDERS
        .get_or_init(|| {
            let mut all: Vec<PathBuf> = Vec::new();
            if cfg!(unix) {
                all.extend(["/usr/local/include", "/usr/include", "/usr/local/lib"].iter().map(PathBuf::from));
                for (name, lang) in [("cc", "c"), ("c++", "c++")] {
                    let Some(cc) = on_path(name) else { continue };
                    let said = |args: &[&str], err: bool| {
                        let out = as_built(&cc).args(args).output().ok();
                        out.map(|o| String::from_utf8_lossy(if err { &o.stderr } else { &o.stdout }).into_owned()).unwrap_or_default()
                    };
                    for p in compiler_folders_said(&said(&["-E", "-v", "-x", lang, "/dev/null"], true), &said(&["-print-search-dirs"], false)) {
                        if !all.contains(&p) {
                            all.push(p);
                        }
                    }
                }
            }
            all
        })
        .clone()
}

/// The folders a C compiler says it searches: those of `-E -v`'s lists of where `#include` looks
/// (`verbose`, what it writes to its standard error; a framework folder's mark taken off), and of
/// `-print-search-dirs`'s `programs:` and `libraries:` (`dirs`). Each absolute; the disk's root is
/// none of them.
pub fn compiler_folders_said(verbose: &str, dirs: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut listing = false;
    for l in verbose.lines() {
        if l.contains("search starts here:") {
            listing = true;
        } else if l.trim() == "End of search list." {
            listing = false;
        } else if listing {
            let t = l.trim();
            found.push(PathBuf::from(t.strip_suffix(" (framework directory)").or_else(|| t.strip_suffix(" (headermap)")).unwrap_or(t)));
        }
    }
    for l in dirs.lines() {
        if let Some(rest) = l.strip_prefix("programs: =").or_else(|| l.strip_prefix("libraries: =")) {
            found.extend(std::env::split_paths(rest.trim()));
        }
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for p in found {
        if p.is_absolute() && p.parent().is_some() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// The developer folder macOS's linker takes its SDK from, as `xcode-select -p` says with no
/// variable of the environment (a pinned build passes it no `DEVELOPER_DIR` or `SDKROOT`).
fn developer_dir() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("/usr/bin/xcode-select").arg("-p").env_clear().stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success())?;
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).canonicalize().ok()
}

/// Whether the file `p` (resolved) is the system's: it and each folder of its path are root's,
/// and no one else may write in them (a folder with the sticky bit, `/tmp`, lets no one rename
/// what is root's in it).
fn system_owned(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        p.ancestors().filter(|a| !a.as_os_str().is_empty()).all(|a| std::fs::symlink_metadata(a).is_ok_and(|m| m.uid() == 0 && (m.mode() & 0o022 == 0 || (m.is_dir() && m.mode() & 0o1000 != 0))))
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        false
    }
}

/// The dep-info files rustc wrote for the crate `crate_name` built in `target`, the build dir
/// being `target/build` (`build_private`): `<crate>.d` (`<crate>-<hash>.d` but for a cdylib) in
/// `release/deps` as cargo up to 1.99 lays it out, or in `release/build/<crate>/<hash>/out` as
/// 1.100 does, and in `release/deps` of the target itself, for a cargo that has no build dir.
/// Never cargo's own `.d` beside the library in `release/`, which lists the dependencies' files
/// too. Looked for a few folders deep (FEEDBACK83.md, Q-1305, found by CI run 45354741594 on Rust
/// 1.100; branch feedback82-85).
fn dep_info_of(target: &Path, crate_name: &str) -> Vec<PathBuf> {
    let (alone, prefix) = (format!("{}.d", crate_name), format!("{}-", crate_name));
    let ours = |p: &Path| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == alone || (n.starts_with(&prefix) && n.ends_with(".d")));
    let mut found = Vec::new();
    let mut todo = vec![(target.join("build").join("release"), 0u32)];
    while let Some((dir, depth)) = todo.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (p, kind) = (e.path(), e.file_type().ok());
            if kind.is_some_and(|k| k.is_dir()) && depth < 4 {
                todo.push((p, depth + 1));
            } else if kind.is_some_and(|k| k.is_file()) && ours(&p) {
                found.push(p);
            }
        }
    }
    let flat = target.join("release").join("deps");
    found.extend(std::fs::read_dir(&flat).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && ours(p)));
    found
}

/// A dep-info line's names, as rustc writes them: its target before its `:`, then each name it
/// was made of; a space in a name is `\ `.
fn make_names(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars().peekable();
    let mut target = true;
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&' ') => {
                out.last_mut().unwrap().push(' ');
                chars.next();
            }
            ':' if target && matches!(chars.peek(), None | Some(' ')) => {
                target = false;
                out.push(String::new());
            }
            ' ' => {
                if !out.last().unwrap().is_empty() {
                    out.push(String::new());
                }
            }
            c => out.last_mut().unwrap().push(c),
        }
    }
    out.retain(|n| !n.is_empty());
    if target {
        out.clear();
    }
    out
}

/// A Rust file `quillo.confirmed` holds to its SHA-256: only a library this machine built from those
/// bytes loads, never one a cloned or unpacked `.quillo/native` brought along (FEEDBACK83.md,
/// Q-1300, found in review; branch feedback82-85). What it built is kept in a record outside
/// any project (`built_record`): the library in `.quillo/native` loads when its SHA-256 is the
/// one recorded for this source, at the cost of hashing it; else it is built apart, as a source
/// pin is (`build_private`), copied there and recorded, so a change is built once and later
/// starts are as fast as before. With building off and no such record, it is refused.
/// Whether a layer of the policy pins plugin `qwer` by the SHA-256 of the library in
/// `.quillo/native` that it would load.
fn library_pin_met(qwer: &Path) -> bool {
    let p = crate::policy::get();
    if !p.pins_by_hash() {
        return false;
    }
    let name = stem(qwer);
    let Some(have) = library_path(qwer).and_then(|l| quillo_hash(&l).ok().flatten()) else { return false };
    // Only the host's layers: the program's own quillo.policy, or a --policy its developer gives,
    // is in the repository's hands, and named the library it brought along (found in review 3).
    let host = |f: &Path| p.files.iter().zip(p.kinds.iter()).any(|(lf, k)| lf == f && k.is_providers());
    p.plugins.iter().filter(|(f, _)| host(f)).any(|(_, allow)| allow.iter().any(|a| a.split_once('@').is_some_and(|(n, v)| n == name && v.strip_prefix("sha256:").is_some_and(|h| h.eq_ignore_ascii_case(&have)))))
}

fn build_confirmed(qwer: &Path, program: &Path) -> Result<(PathBuf, Parsed), String> {
    let bytes = crate::error::read_file(qwer).map_err(|e| format!("cannot read {}: {}", qwer.display(), e))?;
    let source = crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    let src = String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8 text", qwer.display()))?;
    let lib = lib_path(qwer, &src);
    // Recorded as judged by what the compiler read (`read_in`): one recorded before is built again
    // once (FEEDBACK83.md, Q-1305, found by the review of 152bc1b; branch feedback82-85).
    // And by what its assembler and linker read (`assembled_in`, `linked_in`): one recorded as
    // judged before them is built and judged again once (FEEDBACK83.md, Q-1305, found by the
    // review of e181c7e; branch feedback82-85).
    // And by its linker's command line and the libraries it loads (`link_args_refused`,
    // `loads_refused`; found by the review of a86f326).
    let key = format!("{} {} {}-{} read-asm-link-load-judged", source, lib_name(&lib), std::env::consts::ARCH, std::env::consts::OS);
    let record = built_record(program);
    if lib_there(&lib).unwrap_or(false) {
        // Opened as what was hashed and judged, a private copy of it (`load_copy`; found in review
        // 2, and by the review of 0a3aeb9: it was opened by its path three times).
        if let Some(want) = record.as_ref().and_then(|r| record_get(r, &key)) {
            let same = |h: &str| if h == want { Ok(()) } else { Err(format!("{} is not the library built here", lib.display())) };
            if let Ok(checked) = load_copy(&lib, &same) {
                return Ok((checked, parse(&src)));
            }
        }
    }
    if no_build() {
        return Err(format!(
            "{} is confirmed by its SHA-256, so only a library this machine built from it loads, and building is off ({}): {}; start it once where building is on, or have the policy pin its library by its own SHA-256",
            qwer.display(),
            off_how(),
            if lib.is_file() { "the one in .quillo/native was not built here" } else { "none is built" }
        ));
    }
    let (private, parsed) = build_private(qwer)?;
    // Kept for the next start, and recorded; a library that cannot be kept is built again then.
    if let Some(dir) = lib.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // The bytes copied are the ones recorded, never what is at the path after the rename.
    let tmp = lib.with_extension(format!("part{}", std::process::id()));
    let copied = std::fs::read(&private).ok().filter(|b| std::fs::write(&tmp, b).is_ok());
    match copied {
        Some(b) if std::fs::rename(&tmp, &lib).is_ok() => {
            if let Some(r) = record.as_ref() {
                record_put(r, &key, &crate::crypto::hex(&<sha2::Sha256 as sha2::Digest>::digest(&b)));
            }
        }
        _ => {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    Ok((private, parsed))
}

/// The record of the libraries this machine built from confirmed sources: in the user's cache
/// (`$XDG_CACHE_HOME/quillo/built.txt`, else `~/.cache/quillo/built.txt`), never from what `.env`
/// set, nor in the program's folder or one it may reach, which a repository or an archive could
/// bring; `QUILLO_BUILT_RECORD_DIR` names another folder for the tests. None where there is no
/// such place, or it is not this user's alone: then every start builds apart.
fn built_record(program: &Path) -> Option<PathBuf> {
    let real = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty() && !crate::dotenv::set_by_file(k)).map(PathBuf::from);
    let dir = real("QUILLO_BUILT_RECORD_DIR").or_else(|| real("XDG_CACHE_HOME").map(|c| c.join("quillo"))).or_else(|| real("HOME").map(|h| h.join(".cache").join("quillo")))?;
    let dir = std::path::absolute(&dir).ok()?;
    let mut made = std::fs::DirBuilder::new();
    made.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut made, 0o700);
    made.create(&dir).ok()?;
    let dir = dir.canonicalize().ok()?;
    // In the program's folder, or one it may reach, it is the program's to write: not where it is
    // started from, which may be the home the cache is in (found in review 2).
    // Judged by the folders themselves, as the private folder is (`reached`; FEEDBACK82.md, Q-1285,
    // found by the coverage tests; branch feedback82-85).
    let mut reach: Vec<(PathBuf, bool)> = crate::builtins::allowed_paths().into_iter().map(|p| (p, true)).collect();
    reach.extend(program.canonicalize().ok().map(|p| (p, true)));
    if reached(&dir, &reach).is_some() {
        return None;
    }
    let file = dir.join("built.txt");
    (own_alone(&dir) && (!file.exists() || own_alone(&file))).then_some(file)
}

/// Whether `p` is this user's, no link, and no one else may write it.
pub(crate) fn own_alone(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        std::fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink() && m.uid() == me && m.mode() & 0o022 == 0)
    }
    #[cfg(not(unix))]
    {
        std::fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink())
    }
}

/// The library's SHA-256 recorded for `key`.
fn record_get(record: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(record).ok()?;
    text.lines().rev().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(' ')).map(|h| h.trim().to_string()))
}

/// Records `hash` for `key`, the file written apart and renamed into place, 0600; the last 1,000.
fn record_put(record: &Path, key: &str, hash: &str) {
    let _one = BUILDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let old = std::fs::read_to_string(record).unwrap_or_default();
    let mut lines: Vec<&str> = old.lines().filter(|l| !l.starts_with(&format!("{} ", key))).collect();
    let line = format!("{} {}", key, hash);
    lines.push(&line);
    let keep = &lines[lines.len().saturating_sub(1000)..];
    let tmp = record.with_extension(format!("{}.{}", std::process::id(), crate::service::new_id(8)));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let written = o.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, format!("{}\n", keep.join("\n")).as_bytes()));
    if written.is_err() || std::fs::rename(&tmp, record).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// `use "x.qwer"`: builds and loads it, and defines its functions.
/// `renames`: what the file that takes them defines the names it takes as, where another file
/// has the same spelling for another function, or (`None`) that it does not, as a name it takes
/// from elsewhere wins (src/modules.rs; FEEDBACK55.md, Q-816).
pub fn use_file(it: &mut Interp, qwer: &Path, only: Option<&[(String, String)]>, renames: Option<&HashMap<String, Option<String>>>, line: u32) -> Result<(), Ctrl> {
    let path = qwer.to_path_buf();
    if it.test_mode && NONE_IN_TESTS.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(Ctrl::Error(Box::new(crate::error::QuilloError::new(
            format!("{} is a Rust plugin, which `quillo test` neither builds nor loads unless it is given `--build` (its code, and its crate's build, run natively): pass `--build`", qwer.display()),
            line,
        ))));
    }
    // A plugin the policy names, at a version it names (FEEDBACK41.md, Q-478; branch feedback40-43).
    let here = plugin_check(qwer).map_err(|e| Ctrl::Error(Box::new(crate::error::QuilloError::new(e, line))))?;
    // Only the file confirmed, by its SHA-256, where the program has a `quillo.confirmed`
    // (FEEDBACK83.md, Q-1300 and Q-1307; branch feedback82-85).
    crate::confirm::plugin_ok(qwer).map_err(|e| Ctrl::Error(Box::new(crate::error::QuilloError::new(e, line))))?;
    // And confirmed by its SHA-256, only a library built here from those bytes loads, never one a
    // cloned `.quillo/native` brought along: with building off, only one this machine's record
    // knows, else the start is refused (FEEDBACK83.md, Q-1300, found in review; branch
    // feedback82-85).
    // A pin of this plugin's own library by its SHA-256, met: that library is the one meant, as
    // before; a pin of another plugin's is not this one's (found in review 2).
    let confirmed = !here && !library_pin_met(qwer) && crate::confirm::pinned(qwer);
    let program = it.base_dir.to_path_buf();
    // A build takes seconds: other requests go on meanwhile (on a reload,
    // with the version that runs now).
    let built = it.unlocked(move || if confirmed { build_confirmed(&path, &program) } else { build_with(&path, here) });
    let (lib_path, parsed) = built.map_err(|e| Ctrl::Error(Box::new(crate::error::QuilloError::new(e, line))))?;
    // A library pinned by its own SHA-256 (in `.quillo/native`) is opened as a private copy of the
    // bytes whose hash the policy allows, judged by what they load (`load_copy`): its file read
    // once, never again by its path. A source pin's and a confirmed one's are such copies already
    // (`build_private`, `build_confirmed`) (FEEDBACK83.md, Q-1305, found by the review of 0a3aeb9;
    // branch feedback82-85).
    let lib_path = if !here && !confirmed && pinned_by_hash(qwer) {
        let (name, version) = (stem(qwer), crate::error::read_text(qwer).ok().and_then(|t| crate::install::header_version(&t)));
        let allowed = |h: &str| crate::policy::get().plugin(&name, version.as_deref(), &[h.to_string()]);
        load_copy(&lib_path, &allowed).map_err(|e| Ctrl::Error(Box::new(crate::error::QuilloError::new(e, line))))?
    } else {
        lib_path
    };
    // Not loaded with a function's effects wider than its file's, as `quillo check` says
    // (FEEDBACK85.md, Q-1344; branch feedback82-85). Said once, at the plugin's own line, with the
    // `use` that took it as where: it was `./hi.qwer:1: hi.qwer:4:`, the use's line given to the
    // plugin's file (FEEDBACK83.md, Q-1305, found by the coverage tests; branch feedback82-85).
    if let Some((l, msg)) = parsed.errors.first() {
        loaded(&lib_path);
        let by = it.cur_file.as_deref().map_or_else(|| format!("line {}", line), |f| format!("{}:{}", Path::new(f).strip_prefix(&*it.base_dir).map_or_else(|_| f.to_string(), |r| r.display().to_string()), line));
        return Err(Ctrl::Error(Box::new(crate::error::QuilloError::new(format!("{} (the `use` at {})", msg, by), *l).in_file(&qwer.display().to_string()))));
    }
    // Opened where it was judged: a library in `.quillo` reached through no link, of one name
    // (`lib_there`), looked at again as it is opened (FEEDBACK85.md, Q-1340, found by the review of
    // 9da2632; branch feedback82-85).
    if let Err(why) = lib_there(&lib_path) {
        loaded(&lib_path);
        return Err(Ctrl::Error(Box::new(crate::error::QuilloError::new(format!("will not load the library of {}: {}", qwer.display(), why), line))));
    }
    let lib = open(&lib_path, parsed.exports.len()).map_err(|e| {
        loaded(&lib_path);
        Ctrl::Error(Box::new(crate::error::QuilloError::new(e, line)))
    })?;
    loaded(&lib_path);
    let file = qwer.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    // `import "x.qwer" use a, b as c`: each must be one of its functions (branch imports).
    if let Some(only) = only {
        for (name, _) in only {
            if !parsed.exports.iter().any(|e| e.name == *name) {
                return Err(Ctrl::Error(Box::new(crate::error::QuilloError::new(missing_export(&file, name, &parsed.exports), line))));
            }
        }
    }
    for (i, e) in parsed.exports.iter().enumerate() {
        let names: Vec<&str> = match only {
            Some(only) => only.iter().filter(|(n, _)| *n == e.name).map(|(_, a)| a.as_str()).collect(),
            None => vec![e.name.as_str()],
        };
        if names.is_empty() {
            continue;
        }
        // The builtin's name says which function it is: one per library, so
        // a version loaded later has names of its own.
        // Its name and its value's name and function, made once for the process with its entry
        // and taken again at a reload (FEEDBACK109.md, Q-1703, found in review; branch
        // feedback107-109).
        let key = format!("native:{}:{}", lib_path.display(), e.name);
        let mut known = functions().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let def = match known.get(key.as_str()) {
            Some(f) => f.def,
            None => {
                let key: &'static str = Box::leak(key.into_boxed_str());
                let def: &'static crate::value::BuiltinDef = Box::leak(Box::new((key, call_placeholder as crate::value::BuiltinFn)));
                known.insert(key, Arc::new(Function {
                    def,
                    lib: lib.clone(),
                    index: i as u32,
                    name: e.name.clone(),
                    file: file.clone(),
                    params: e.params.iter().map(|(n, _)| n.clone()).collect(),
                    any: e.params.iter().map(|(_, t)| holds_any(t)).collect(),
                    effects: e.effects,
                }));
                def
            }
        };
        drop(known);
        for n in names {
            let n = match renames.and_then(|r| r.get(n)) {
                Some(Some(other)) => other.as_str(),
                // Of a file taken whole: another of that name wins.
                Some(None) if only.is_none() => continue,
                _ => n,
            };
            define(&it.globals, n, Value::Builtin(def));
        }
    }
    Ok(())
}

/// Builds and loads unlocked Rust plugin source from a `.qwep` package in a private 0700 folder
/// without leaving permanent source files on disk, returning the bound Quillo global names.
pub(crate) fn use_unlocked_rust(
    it: &mut Interp,
    qwep_label: &Path,
    src: &str,
    only: Option<&[(String, String)]>,
    renames: Option<&HashMap<String, Option<String>>>,
    line: u32,
) -> Result<Vec<String>, Ctrl> {
    if no_build() || !crate::policy::get().build {
        return Err(Ctrl::Error(Box::new(crate::error::QuilloError::new(
            format!("cannot build paid plugin {}: building plugins is off (--no-build or policy build = false)", qwep_label.display()),
            line,
        ))));
    }
    let parsed = parse(src);
    if let Some((l, msg)) = parsed.errors.first() {
        return Err(Ctrl::Error(Box::new(crate::error::QuilloError::new(msg.clone(), *l).in_file(&qwep_label.display().to_string()))));
    }
    if let Some(only) = only {
        let short = qwep_label.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        for (name, _) in only {
            if !parsed.exports.iter().any(|e| e.name == *name) {
                return Err(Ctrl::Error(Box::new(crate::error::QuilloError::new(missing_export(&short, name, &parsed.exports), line))));
            }
        }
    }
    let _one = BUILDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let priv_dir = private_dir().map_err(|e| Ctrl::Error(Box::new(crate::error::QuilloError::new(e, line))))?;
    let stem_name = stem(qwep_label);
    let src_file = priv_dir.join(format!("{}.qwer", stem_name));
    let build_res: Result<PathBuf, String> = (|| {
        std::fs::write(&src_file, src).map_err(|e| format!("cannot write ephemeral plugin source: {}", e))?;
        let crate_name = format!("quillo_qwep_{}_{}", stem_name, std::process::id());
        let crate_dir = priv_dir.join("crate");
        std::fs::create_dir_all(&crate_dir).map_err(|e| e.to_string())?;
        std::fs::write(crate_dir.join("Cargo.toml"), manifest(&crate_name, &parsed.deps)).map_err(|e| e.to_string())?;
        std::fs::write(crate_dir.join("lib.rs"), glue(&src_file, &parsed.exports)).map_err(|e| e.to_string())?;
        let target = cache_sub(&cache_dir()?, &["target"])?;
        let out = cargo_unpinned()
            .args(["build", "--release", "--message-format=short", "--manifest-path"])
            .arg(crate_dir.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .output()
            .map_err(|e| format!("cannot build {}: cargo did not run ({})", qwep_label.display(), e))?;
        if !out.status.success() {
            let log = String::from_utf8_lossy(&out.stderr);
            return Err(format!("cannot build {}:\n{}", qwep_label.display(), log));
        }
        let lib_file = target.join("release").join(format!("{}{}.{}", std::env::consts::DLL_PREFIX, crate_name, std::env::consts::DLL_EXTENSION));
        let lib_bytes = std::fs::read(&lib_file).map_err(|e| format!("cannot read built library {}: {}", lib_file.display(), e))?;
        let _ = std::fs::remove_file(&lib_file);
        private_library(&lib_bytes, &format!("{}.{}", crate_name, std::env::consts::DLL_EXTENSION), None)
    })();
    let _ = std::fs::remove_dir_all(&priv_dir);
    let lib_path = build_res.map_err(|e| Ctrl::Error(Box::new(crate::error::QuilloError::new(e, line))))?;
    let lib = open(&lib_path, parsed.exports.len()).map_err(|e| {
        loaded(&lib_path);
        Ctrl::Error(Box::new(crate::error::QuilloError::new(e, line)))
    })?;
    loaded(&lib_path);
    let file = qwep_label.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let mut defined_names = Vec::new();
    for (i, e) in parsed.exports.iter().enumerate() {
        let names: Vec<&str> = match only {
            Some(only) => only.iter().filter(|(n, _)| *n == e.name).map(|(_, a)| a.as_str()).collect(),
            None => vec![e.name.as_str()],
        };
        if names.is_empty() {
            continue;
        }
        // Its name and its value's name and function, made once for the process with its entry
        // and taken again at a reload (FEEDBACK109.md, Q-1703, found in review; branch
        // feedback107-109).
        let key = format!("native:{}:{}", lib_path.display(), e.name);
        let mut known = functions().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let def = match known.get(key.as_str()) {
            Some(f) => f.def,
            None => {
                let key: &'static str = Box::leak(key.into_boxed_str());
                let def: &'static crate::value::BuiltinDef = Box::leak(Box::new((key, call_placeholder as crate::value::BuiltinFn)));
                known.insert(key, Arc::new(Function {
                    def,
                    lib: lib.clone(),
                    index: i as u32,
                    name: e.name.clone(),
                    file: file.clone(),
                    params: e.params.iter().map(|(n, _)| n.clone()).collect(),
                    any: e.params.iter().map(|(_, t)| holds_any(t)).collect(),
                    effects: e.effects,
                }));
                def
            }
        };
        drop(known);
        for n in names {
            let n = match renames.and_then(|r| r.get(n)) {
                Some(Some(other)) => other.as_str(),
                Some(None) if only.is_none() => continue,
                _ => n,
            };
            define(&it.globals, n, Value::Builtin(def));
            defined_names.push(n.to_string());
        }
    }
    Ok(defined_names)
}

/// What a `use` is told when it takes a name the file does not have: the nearest of
/// those it has.
pub fn missing_export(file: &str, name: &str, exports: &[Export]) -> String {
    let mut have: Vec<&str> = exports.iter().map(|e| e.name.as_str()).collect();
    have.sort();
    let near = have.iter().min_by_key(|h| edit_distance(name, h)).filter(|h| edit_distance(name, h) <= 2);
    match near {
        Some(n) => format!("{} has no function `{}` (did you mean `{}`?)", file, name, n),
        None => format!("{} has no function `{}`; it has {}", file, name, have.iter().map(|h| format!("`{}`", h)).collect::<Vec<_>>().join(", ")),
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let cur = row[j];
            row[j] = (row[j] + 1).min(row[j - 1] + 1).min(prev + if a[i - 1] == b[j - 1] { 0 } else { 1 });
            prev = cur;
        }
    }
    row[b.len()]
}

/// Never called: `Interp::call` sends a `native:` builtin to `call`.
fn call_placeholder(_: &mut Interp, _: Vec<Value>, line: u32) -> R {
    fail(line, "a Rust function was called without its library")
}

/// A call of a `.qwer` function, off the event loop.
pub fn call(it: &mut Interp, key: &str, args: Vec<Value>, line: u32) -> R {
    let Some(f) = functions().lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(key).cloned() else {
        return fail(line, "a Rust function was called without its library");
    };
    // Each argument as the plugin reads it: a float as it is, NaN and the infinities too, where
    // they were null; an error value is given back, as the function cannot take it, where it
    // was a map of its message (FEEDBACK55.md, Q-809 and Q-810; branch feedback55).
    let mut json: Vec<serde_json::Value> = Vec::with_capacity(args.len());
    for (i, a) in args.iter().enumerate() {
        let name = || f.params.get(i).cloned().unwrap_or_else(|| format!("{}", i + 1));
        match crossing(a, f.any.get(i).copied().unwrap_or(true), 1) {
            Ok(j) => json.push(j),
            Err(Refused::Error(e)) => return Ok(e),
            Err(Refused::NoNumber(x)) => {
                return fail(line, format!("`{}`: argument `{}` holds {}, which a serde_json::Value cannot: give it as text, or take an f64", f.name, name(), x));
            }
            // The plugin reads its arguments with serde_json, which stops past 128 levels with a
            // line and column of a text the program never wrote: said here, by the argument's
            // name (FEEDBACK27.md, Q-328; branch feedback27-35-fixes).
            Err(Refused::Deep) => {
                return fail(line, format!("`{}`: argument `{}` is nested too deeply: a plugin takes values at most {} levels deep", f.name, name(), MAX_DEPTH));
            }
        }
    }
    let input = serde_json::to_vec(&serde_json::Value::Array(json)).unwrap_or_default();
    let lib = f.lib.clone();
    let index = f.index;
    let out = it.unlocked(move || {
        let mut len = 0usize;
        // SAFETY: the library's own functions, with its own buffer freed by it.
        unsafe {
            let p = (lib.call)(index, input.as_ptr(), input.len(), &mut len);
            let bytes = std::slice::from_raw_parts(p, len).to_vec();
            (lib.free)(p, len);
            bytes
        }
    });
    // An answer too deep for serde_json is said as that, not as a panic that did not happen
    // (FEEDBACK27.md, Q-329; branch feedback27-35-fixes).
    let parsed = serde_json::from_slice::<serde_json::Value>(&out);
    if parsed.as_ref().is_err_and(|e| e.to_string().contains("recursion limit")) {
        return fail(line, format!("`{}` ({}) gave back a value nested too deeply: Quillo takes a plugin's answer at most {} levels deep", f.name, f.file, MAX_DEPTH));
    }
    let j = parsed.unwrap_or(serde_json::Value::Null);
    if let Some(v) = j.get("ok") {
        // A u64 past i64 inside a value would become a float, a different number that looks
        // right: refused as the same number alone is (FEEDBACK27.md, Q-327; branch
        // feedback27-35-fixes).
        if let Some((at, n)) = too_large(v, String::new()) {
            return fail(line, format!("`{}` ({}) gave back {} at {}, which is too large for Quillo's int: give it back as text", f.name, f.file, n, if at.is_empty() { "the top".to_string() } else { at }));
        }
        return Ok(answer(v));
    }
    if let Some(e) = j.get("err") {
        return Ok(Value::err(Value::from_json(e)));
    }
    // What the glue could not give back is said with the function's name, as what it could
    // not take is (FEEDBACK55.md, Q-822; branch feedback55).
    if let Some(e) = j.get("bad").and_then(|e| e.as_str()) {
        if e.starts_with(&format!("`{}`", f.name)) {
            return fail(line, e.to_string());
        }
        return fail(line, format!("`{}` ({}) gave back {}", f.name, f.file, e));
    }
    let why = j.get("panic").and_then(|e| e.as_str()).unwrap_or("it gave back nothing");
    fail(line, format!("`{}` ({}) panicked: {}", f.name, f.file, why))
}

/// Why an argument does not go to a plugin: an error, given back; a float a
/// `serde_json::Value` cannot hold; or a value nested past `MAX_DEPTH`.
enum Refused {
    Error(Value),
    NoNumber(String),
    Deep,
}

/// The key of the map that carries a float JSON has no number for: the glue's `SPECIAL`.
const SPECIAL: &str = "\u{0}f64";

/// Whether a Rust type has a `serde_json::Value` in it.
fn holds_any(t: &str) -> bool {
    t.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':')).any(|w| w.rsplit("::").next() == Some("Value"))
}

/// `v` as JSON for a plugin, as `Value::to_json` writes it but for what `Refused` names. A NaN or
/// an infinity is a map the glue reads as that float, unless `any` (Q-809).
fn crossing(v: &Value, any: bool, depth: usize) -> Result<serde_json::Value, Refused> {
    use serde_json::Value as J;
    if depth > MAX_DEPTH {
        return Err(Refused::Deep);
    }
    Ok(match v {
        Value::Float(x) if !x.is_finite() => {
            let text = if x.is_nan() { "NaN" } else if *x > 0.0 { "inf" } else { "-inf" };
            if any {
                return Err(Refused::NoNumber(if x.is_nan() { "NaN".into() } else { format!("{}inf", if *x > 0.0 { "" } else { "-" }) }));
            }
            J::Object(std::iter::once((SPECIAL.to_string(), J::from(text))).collect())
        }
        Value::List(l) => J::Array(l.iter().map(|x| crossing(x, any, depth + 1)).collect::<Result<_, _>>()?),
        Value::Map(m) => J::Object(m.iter().map(|(k, x)| Ok((k.to_string(), crossing(x, any, depth + 1)?))).collect::<Result<_, _>>()?),
        Value::Err(..) => return Err(Refused::Error(v.clone())),
        other => other.to_json(),
    })
}

/// A plugin's answer as Quillo's value: `crossing`'s map of a NaN or an infinity is that float.
fn answer(v: &serde_json::Value) -> Value {
    fn special(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(o) if o.len() == 1 && o.contains_key(SPECIAL) => true,
            serde_json::Value::Object(o) => o.values().any(special),
            serde_json::Value::Array(a) => a.iter().any(special),
            _ => false,
        }
    }
    fn go(v: &serde_json::Value) -> Value {
        match v {
            // The float's map alone: any other map of one key is gone inside, as one of two is;
            // `{"k": NaN}` was read as a map of the glue's own (FEEDBACK55.md, Q-809; branch
            // feedback55).
            serde_json::Value::Object(o) if o.len() == 1 && o.contains_key(SPECIAL) => match o.get(SPECIAL).and_then(|t| t.as_str()) {
                Some("NaN") => Value::Float(f64::NAN),
                Some("inf") => Value::Float(f64::INFINITY),
                Some("-inf") => Value::Float(f64::NEG_INFINITY),
                _ => Value::from_json(v),
            },
            serde_json::Value::Object(o) if o.values().any(special) => Value::map(o.iter().map(|(k, x)| (k.into(), go(x))).collect()),
            serde_json::Value::Array(a) if a.iter().any(special) => Value::list(a.iter().map(go).collect()),
            _ => Value::from_json(v),
        }
    }
    // The usual answer has none, and is read as it always was.
    if special(v) { go(v) } else { Value::from_json(v) }
}

/// How deep a value may go across a plugin's edge: serde_json's own limit is 128, counting
/// the list the arguments come in and the answer's `{"ok": ...}`.
const MAX_DEPTH: usize = 126;

/// The first whole number in `v` past i64's range, and where it is (`.id`, `[2].n`).
fn too_large(v: &serde_json::Value, at: String) -> Option<(String, String)> {
    match v {
        serde_json::Value::Number(n) if n.as_i64().is_none() && n.as_u64().is_some() => Some((at, n.to_string())),
        serde_json::Value::Array(a) => a.iter().enumerate().find_map(|(i, x)| too_large(x, format!("{}[{}]", at, i))),
        serde_json::Value::Object(o) => o.iter().find_map(|(k, x)| too_large(x, format!("{}.{}", at, k))),
        _ => None,
    }
}

/// What a `native:` builtin is called, for messages: its function's name.
/// Why a `.qwer` function whose file declares no effects is refused inside a `with`.
/// `file`: its file, named in the message by its own name (`n.rs`), not as a `.qwer` file
/// (FEEDBACK55.md, Q-814; branch feedback55).
pub fn undeclared(name: &str, file: &str, within: Option<&str>) -> String {
    let at = within.map_or("here".to_string(), |f| format!("in `{}`, whose `with` limits what it may do", f));
    let file = Path::new(file).file_name().map_or(file.to_string(), |f| f.to_string_lossy().into_owned());
    let file = if file.is_empty() { "its file".to_string() } else { file };
    format!("`{}` is Rust whose file does not say what it does, so it may do anything and is refused {}: put `//! effects: ...` (or `//! effects: none`) at the top of {}", name, at, file)
}

/// A name to take `export` of `file` as, which parses: `my-tools.rs` and `len` are
/// `my_tools_len`, where the warnings wrote `my-tools.rs_len` (FEEDBACK55.md, Q-816; branch
/// feedback55).
pub fn other_name(file: &str, export: &str) -> String {
    let short = Path::new(file).file_name().map_or(file.to_string(), |f| f.to_string_lossy().into_owned());
    let stem = if ends_with_any_case(&short, ".qwer") { &short[..short.len() - 5] } else if ends_with_any_case(&short, ".rs") { &short[..short.len() - 3] } else { &short };
    let mut name: String = stem.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, '_');
    }
    format!("{}_{}", name, export)
}

/// The file of a `native:` builtin, by its key.
pub fn file_of(key: &str) -> String {
    functions().lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(key).map_or(String::new(), |f| f.file.clone())
}

pub fn display_name(key: &str) -> &str {
    key.rsplit(':').next().unwrap_or(key)
}

/// `quillo build`: every `.qwer` file a program uses, built now.
pub fn build_all(main: &Path) -> Result<Vec<PathBuf>, String> {
    REBUILD_UNLOCKED.with(|r| r.set(true));
    let built = build_all_now(main);
    REBUILD_UNLOCKED.with(|r| r.set(false));
    built
}

fn build_all_now(main: &Path) -> Result<Vec<PathBuf>, String> {
    let files = rust_files(main)?;
    // Nothing is built that the program's quillo.confirmed does not have at its SHA-256: a
    // build runs the crates' build scripts (FEEDBACK83.md, Q-1300, found in review; branch
    // feedback82-85). What it has is built as a start builds it, apart and recorded, so a
    // `quillo run --no-build` after it loads it (found in review 2).
    if crate::confirm::rust_confirmed(main, &files)? {
        let program = crate::confirm::dir_of(main);
        return files
            .iter()
            .map(|f| {
                let (l, _) = build_confirmed(f, &program)?;
                // Nothing is loaded here: the private folder of a build apart goes now.
                loaded(&l);
                Ok(library_path(f).unwrap_or(l))
            })
            .collect();
    }
    prebuild(&files);
    files.iter().map(|f| build(f).map(|(l, _)| l)).collect()
}

/// The Rust files a program uses, in its files and those it mounts.
pub fn rust_files(main: &Path) -> Result<Vec<PathBuf>, String> {
    walk_program(main, &mut |_, _| {})
}

/// `rust_files`, calling `visit` with each Quillo file read and its statements.
pub fn walk_program(main: &Path, visit: &mut dyn FnMut(&Path, &[crate::ast::Stmt])) -> Result<Vec<PathBuf>, String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    // A `use` counts from its program's folder, in every file; a mounted program is
    // one of its own (FEEDBACK19.md, Q-154; branch feedback19-fixes).
    // Through a link, from the folder of the file it leads to (FEEDBACK55.md, Q-817).
    let mut todo = vec![(main.to_path_buf(), crate::modules::source_dir_or(main, main.parent().unwrap_or(Path::new("."))))];
    // The main file's own name is asked for only once another file is to be told from it: a
    // program of one file costs no realpath here, which each start paid (found measuring the
    // review of efd9b8e; FEEDBACK85.md, Q-1340; branch feedback82-85).
    let mut first: Option<PathBuf> = None;
    while let Some((f, base)) = todo.pop() {
        if seen.is_empty() && first.is_none() {
            first = Some(f.clone());
        } else {
            if let Some(m) = first.take() {
                seen.insert(m.canonicalize().unwrap_or(m));
            }
            let key = f.canonicalize().unwrap_or_else(|_| f.clone());
            if !seen.insert(key) {
                continue;
            }
        }
        // In any case (Q-820).
        if is_rust(&f.to_string_lossy()) {
            out.push(f);
            continue;
        }
        // Where a file that is not UTF-8 is not, as `check` and `run` say it (FEEDBACK55.md,
        // Q-852; branch feedback55).
        let src = crate::error::read_source(&f).map_err(|e| format!("cannot read {}: {}", f.display(), e))?;
        let prog = crate::parser::Parser::new(&src).parse_program().map_err(|e| e.in_file(&f.display().to_string()).to_string())?;
        visit(&f, &prog);
        for s in prog {
            match s {
                crate::ast::Stmt::Use(p, _, _, o) if !crate::ast::is_script(&p) => todo.push((base.join(crate::modules::resolve_use(&base, &f, &p, o.implied)), base.clone())),
                crate::ast::Stmt::Mount(_, p, _) => {
                    let full = base.join(p);
                    let dir = full.parent().unwrap_or(&base).to_path_buf();
                    todo.push((full, dir));
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build's dep-info is read by its names as rustc wrote them: the source and the glue as
    /// Quillo wrote them pass, a link to the source, or the source named through a link to its
    /// folder, does not, though it leads to it (FEEDBACK83.md, Q-1305, found by the review of
    /// 0009010; branch feedback82-85).
    #[cfg(unix)]
    #[test]
    fn dep_info_names_are_read_as_rustc_wrote_them() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("quillo-depinfo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (crate_dir, deps) = (dir.join("crate"), dir.join("target/release/deps"));
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::create_dir_all(&deps).unwrap();
        let src = dir.join("hi.qwer");
        std::fs::write(&src, "pub fn hi() {}\n").unwrap();
        std::fs::write(crate_dir.join("lib.rs"), "").unwrap();
        std::os::unix::fs::symlink(&src, dir.join("link.qwer")).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("again")).unwrap();
        let own = [crate_dir.join("lib.rs"), src.clone()];
        let judged = |named: &str| {
            std::fs::write(deps.join("quillo_hi_pinned.d"), format!("{out}: lib.rs {named}\n\nlib.rs:\n{named}:\n", out = deps.join("libquillo_hi_pinned.dylib").display(), named = named)).unwrap();
            read_in(&dir.join("target"), "quillo_hi_pinned", &crate_dir, &own).unwrap()
        };
        assert_eq!(judged(&src.display().to_string()), None);
        assert_eq!(judged(&dir.join("link.qwer").display().to_string()), Some(dir.join("link.qwer")));
        assert_eq!(judged(&dir.join("again/hi.qwer").display().to_string()), Some(dir.join("again/hi.qwer")));
        // A name with a space in it, as rustc escapes it.
        assert_eq!(judged(&format!("{}/other\\ file.rs", dir.display())), Some(dir.join("other file.rs")));
        // No list, or two: refused.
        std::fs::write(deps.join("quillo_hi_pinned-abc.d"), "").unwrap();
        assert!(read_in(&dir.join("target"), "quillo_hi_pinned", &crate_dir, &own).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The crate's own dep-info is found as each cargo lays its build dir out: `release/deps` up to
    /// 1.99, `release/build/<crate>/<hash>/out` from 1.100; never cargo's own `.d` beside the
    /// library, nor a dependency's; two are refused (FEEDBACK83.md, Q-1305, found by CI run
    /// 45354741594 on Rust 1.100; branch feedback82-85).
    #[test]
    fn dep_info_is_found_as_each_cargo_lays_it_out() {
        let dir = std::env::temp_dir().join(format!("quillo-depinfo-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = dir.join("target");
        let put = |rel: &str| {
            let p = target.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "").unwrap();
            p
        };
        // Cargo's own, beside the library, and a dependency's: neither.
        put("release/libquillo_hi_pinned.d");
        put("build/release/build/serde_json/0123456789abcdef/out/serde_json-0123456789abcdef.d");
        put("build/release/deps/serde_json-0123456789abcdef.d");
        assert!(dep_info_of(&target, "quillo_hi_pinned").is_empty());
        assert!(read_in(&target, "quillo_hi_pinned", &dir, &[]).is_err());
        // 1.99, a build dir set.
        let old = put("build/release/deps/quillo_hi_pinned.d");
        assert_eq!(dep_info_of(&target, "quillo_hi_pinned"), vec![old.clone()]);
        std::fs::remove_file(&old).unwrap();
        // 1.100.
        let new = put("build/release/build/quillo_hi_pinned/4684cd1d2bcf5e8f/out/quillo_hi_pinned.d");
        assert_eq!(dep_info_of(&target, "quillo_hi_pinned"), vec![new.clone()]);
        assert_eq!(read_in(&target, "quillo_hi_pinned", &dir, &[]).unwrap(), None);
        // Two: refused.
        put("build/release/build/quillo_hi_pinned/fedcba9876543210/out/quillo_hi_pinned.d");
        assert!(read_in(&target, "quillo_hi_pinned", &dir, &[]).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// FEEDBACK71.md, Q-983 (branch security): a link on the way to the cache is taken only when
    /// root or the user owns it, whatever it leads to; one another user owns is refused, naming
    /// where it leads. A link of another user's cannot be made without root, so its owner is given
    /// to the check here, as `safe_above` gives it from `symlink_metadata`.
    #[cfg(unix)]
    #[test]
    fn a_link_another_user_owns_on_the_way_to_the_cache_is_refused() {
        let d = std::env::temp_dir().join(format!("quillo-native-link-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        let link = d.join("link");
        std::os::unix::fs::symlink(d.join("real"), &link).unwrap();
        assert!(link_on_the_way(&link, 0, 501).is_ok());
        assert!(link_on_the_way(&link, 501, 501).is_ok());
        assert_eq!(
            link_on_the_way(&link, 12345, 501).unwrap_err(),
            format!("{}, on the way to the plugin cache, is a link another user owns (uid 12345), who could point it elsewhere: nothing is built there; name the folder it leads to, `{}` instead, or set QUILLO_NATIVE_CACHE to a folder of your own", link.display(), d.join("real").display())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    const SRC: &str = r##"//! Pictures.
//!
//! [dependencies]
//! image = { version = "0.25", default-features = false }

use std::collections::HashMap;

/// How bright it is.
/// From 0 to 255.
pub fn brightness(path: &str) -> Result<f64, String> {
    let s = "pub fn not_this() {}";
    let r = r#"} pub fn nor_this() {"#;
    let c = '}';
    Ok(0.0)
}

fn private(x: i64) -> i64 { x }

pub fn stats(xs: Vec<f64>, names: &[String]) -> HashMap<String, f64> {
    HashMap::new()
}

pub fn maybe(n: Option<i64>, mut flag: bool) -> Option<String> { None }

pub fn nothing() {}

pub struct Point { pub x: i64 }

impl Point {
    pub fn inside(&self) -> i64 { self.x }
}

pub fn generic<T: Clone>(x: T) -> T { x }

pub fn point() -> Point { Point { x: 1 } }

pub async fn later() {}

pub fn lifetimes<'a>(s: &'a str) -> &'a str { s }
"##;

    #[test]
    fn exports_and_their_types() {
        let p = parse(SRC);
        assert_eq!(p.deps.trim(), "image = { version = \"0.25\", default-features = false }");
        let names: Vec<&str> = p.exports.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["brightness", "stats", "maybe", "nothing"]);
        let b = &p.exports[0];
        assert_eq!((b.line, b.doc.as_str()), (10, "How bright it is.\nFrom 0 to 255."));
        assert_eq!(b.params, vec![("path".to_string(), "&str".to_string())]);
        assert_eq!(b.ret.as_deref(), Some("Result<f64, String>"));
        assert_eq!(p.exports[1].params[1], ("names".to_string(), "&[String]".to_string()));
        assert_eq!(p.exports[2].params[1].0, "flag");
        assert_eq!(p.exports[3].ret, None);
        let problems: Vec<String> = p.problems.iter().map(|(l, m)| format!("{} {}", l, m)).collect();
        assert!(problems.iter().any(|m| m.contains("`generic` is not exported: a generic")), "{:?}", problems);
        assert!(problems.iter().any(|m| m.contains("`point` is not exported: `Point` cannot cross")), "{:?}", problems);
        assert!(problems.iter().any(|m| m.contains("`later` is not exported: `async fn`")), "{:?}", problems);
        assert!(problems.iter().any(|m| m.contains("`lifetimes` is not exported")), "{:?}", problems);
        assert!(!problems.iter().any(|m| m.contains("not_this") || m.contains("nor_this") || m.contains("inside")), "{:?}", problems);
    }

    #[test]
    fn types_as_quillo_sees_them() {
        for (rust, q) in [
            ("i64", "int"),
            ("u8", "int"),
            ("f32", "float"),
            ("&str", "str"),
            ("Vec<Vec<i64>>", "list"),
            ("&[f64]", "list"),
            ("HashMap<String, Vec<f64>>", "map"),
            ("Option<i64>", "int | null"),
            ("Result<f64, String>", "float | error(str)"),
            ("Result<Option<String>, std::io::Error>", "str | null | error(str)"),
            ("serde_json::Value", "any"),
            ("Option<serde_json::Value>", "any"),
        ] {
            assert_eq!(quillo_type(rust).unwrap(), q, "{}", rust);
        }
        assert!(quillo_type("HashMap<i64, f64>").unwrap_err().contains("String keys"));
        assert!(quillo_type("Point").is_err());
    }
}
