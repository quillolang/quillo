//! Tokenizer. The parser drives it one token at a time, and switches to
//! reading characters directly for HTML literals and route paths.

use crate::error::QuilloError;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub enum StrPart {
    Lit(String),
    /// Source of an interpolated `{expr}`, the line it starts on, and where it starts in this
    /// lexer's text: what a message's column on the part's first line counts from
    /// (FEEDBACK87.md, Q-1371, round 9, found in review; branch feedback86-89).
    Expr(String, u32, usize),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(i64),
    Float(f64),
    /// `12.50m`: an exact decimal.
    Dec(crate::decimal::Dec),
    Str(Vec<StrPart>),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semi,
    Dot,
    DotDot,
    Newline,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Assign,
    PlusAssign,
    MinusAssign,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Bar,
    OrOr,
    AndAnd,
    PipeGt,
    Question,
    QQ,
    Bang,
    FatArrow,
    Arrow,
    Tilde,
    Eof,
}

impl Tok {
    pub fn describe(&self) -> String {
        match self {
            Tok::Ident(s) => format!("`{}`", s),
            Tok::Int(n) => format!("`{}`", n),
            Tok::Float(n) => format!("`{}`", n),
            Tok::Dec(d) => format!("`{}m`", d),
            Tok::Str(_) => "a string".into(),
            Tok::Newline => "end of line".into(),
            Tok::Eof => "end of input".into(),
            other => format!("`{}`", other.symbol()),
        }
    }

    fn symbol(&self) -> &'static str {
        match self {
            Tok::LParen => "(",
            Tok::RParen => ")",
            Tok::LBrace => "{",
            Tok::RBrace => "}",
            Tok::LBracket => "[",
            Tok::RBracket => "]",
            Tok::Comma => ",",
            Tok::Colon => ":",
            Tok::Semi => ";",
            Tok::Dot => ".",
            Tok::DotDot => "..",
            Tok::Plus => "+",
            Tok::Minus => "-",
            Tok::Star => "*",
            Tok::Slash => "/",
            Tok::Percent => "%",
            Tok::Assign => "=",
            Tok::PlusAssign => "+=",
            Tok::MinusAssign => "-=",
            Tok::EqEq => "==",
            Tok::NotEq => "!=",
            Tok::Lt => "<",
            Tok::Le => "<=",
            Tok::Gt => ">",
            Tok::Ge => ">=",
            Tok::Bar => "|",
            Tok::OrOr => "||",
            Tok::AndAnd => "&&",
            Tok::PipeGt => "|>",
            Tok::Question => "?",
            Tok::QQ => "??",
            Tok::Bang => "!",
            Tok::FatArrow => "=>",
            Tok::Arrow => "->",
            Tok::Tilde => "~",
            _ => "?",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
}

thread_local! {
    /// While `quillo check` reads a file, the `//` comments right after a value that hold only a
    /// number or a name, by line (see `Lexer::note_value_comment`); none is noted otherwise
    /// (FEEDBACK72.md, Q-1016; branch feedback72-81).
    static VALUE_COMMENTS: std::cell::RefCell<Option<Vec<(u32, String, String)>>> = const { std::cell::RefCell::new(None) };
}

/// `f`, and the comments right after a value that it read holding only a number or a name, each
/// once, by line: Python's whole-number division, `pages // 2`, which is `pages` and a comment
/// (FEEDBACK72.md, Q-1016; branch feedback72-81). The text of a template's `${...}` is read by a
/// parser of its own on the same thread, so its comments are among them.
/// Each is the line, the comment's word, and the name it follows.
pub fn noting_value_comments<R>(f: impl FnOnce() -> R) -> (R, Vec<(u32, String, String)>) {
    // What was noted before, put back even when `f` panics (a parser's panic caught by a
    // server's worker would leave its thread noting, and its list growing; found in review).
    struct Outer(Option<Option<Vec<(u32, String, String)>>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            if let Some(outer) = self.0.take() {
                VALUE_COMMENTS.with(|v| *v.borrow_mut() = outer);
            }
        }
    }
    let mut outer = Outer(Some(VALUE_COMMENTS.with(|v| v.borrow_mut().replace(Vec::new()))));
    let r = f();
    let before = outer.0.take().unwrap_or_default();
    let mut noted = VALUE_COMMENTS.with(|v| std::mem::replace(&mut *v.borrow_mut(), before)).unwrap_or_default();
    noted.sort();
    noted.dedup();
    (r, noted)
}

#[derive(Clone)]
pub struct Lexer {
    chars: Arc<Vec<char>>,
    pub pos: usize,
    pub line: u32,
    /// Open brackets. Newlines are ignored inside `(` and `[`. Each with the line it opened on
    /// and where it is in the text: what a bracket left open is told by (FEEDBACK108.md, Q-1613;
    /// branch feedback107-109).
    pub stack: Vec<(char, u32, usize)>,
    /// The line of the last token produced: where a statement left unfinished at the end of the
    /// input ends (FEEDBACK108.md, Q-1613; branch feedback107-109).
    pub last_line: u32,
    /// The last open bracket a closing bracket of another kind took off `stack`: the `(` of
    /// `f() {⏎ let a = (1⏎}`, which the `}` closed with its block (FEEDBACK108.md, Q-1613, found in
    /// review; branch feedback107-109). Only code that does not parse has one.
    pub dropped: Option<(char, u32, usize)>,
    /// How many `{` have been read, as tokens and by the parser at a markup value's `{`: whether
    /// a handler's block holds a block or a map of its own (FEEDBACK87.md, Q-1371; branch
    /// feedback86-89).
    pub braces: u32,
    /// The file's line ending, as its first line has it: what a fix puts at the end of a line it
    /// adds (FEEDBACK87.md, Q-1371, round 7, found in review; branch feedback86-89).
    pub eol: &'static str,
    /// The line breaks whose ending is not `eol`, by where their `\n` is in `chars`, in a file
    /// with mixed endings only: what a fix puts at the end of a line it adds there
    /// (FEEDBACK87.md, Q-1371, round 8, found in review; branch feedback86-89).
    odd_eols: Option<Arc<Vec<(usize, &'static str)>>>,
    /// The last token produced, used to decide whether a newline ends a statement.
    pub last: Option<Tok>,
    /// A `/* ... */` comment just skipped held a line break (on this line):
    /// it ends a statement as that line break would have.
    comment_newline: Option<u32>,
    /// A `/*` never closed: the line it opened on, said at the end of the input rather than
    /// the rest of the file being taken for the comment (FEEDBACK45.md, Q-503; branch
    /// feedback40-43).
    unclosed: Option<u32>,
    /// `"Hello ${name}"` in a plain string, which is not a template: the string's text and
    /// the name, for `quillo check` to say so when the name is one the program has. A `\$`
    /// is text meant, and not noted (FEEDBACK45.md, Q-510; branch feedback40-43). Shared, not
    /// copied, by the lexer's clones, which a parser makes to look ahead.
    pub plain_dollars: Arc<std::sync::Mutex<std::collections::HashSet<(String, String)>>>,
    /// Each line a `//` comment starts (after its indentation), and a `///` one's text: what a
    /// function declared under them says it does (see `doc_above`; FEEDBACK56.md, Q-854; branch
    /// feedback56). Shared by the lexer's clones, as `plain_dollars` is.
    comments: Arc<std::sync::Mutex<std::collections::HashMap<u32, Option<String>>>>,
    /// The line of a string begun right after an empty one, `"""` or `'''`, Python's text over
    /// several lines, which is `""` and then another: for the parser to say what is meant
    /// (FEEDBACK85.md, Q-1345; branch feedback82-85).
    pub triple: Option<u32>,
}

impl Lexer {
    /// A file is read as Windows, Linux and the shell write one: a byte-order mark at its start
    /// is skipped, as Python, Node and rustc do (FEEDBACK31.md, Q-386); a first line `#!` is the
    /// shell's, so `./tool.qwe` runs (Q-387); and a CRLF is a line break, so a string over two
    /// lines is the same text from a file git checked out on Windows (Q-385; branch
    /// feedback27-35-fixes). A `\r` written as `\r` stays.
    pub fn new(src: &str, line: u32) -> Self {
        let src = if line == 1 { src.strip_prefix('\u{FEFF}').unwrap_or(src) } else { src };
        let eol = match src.find(['\n', '\r']) {
            Some(i) if src[i..].starts_with("\r\n") => "\r\n",
            Some(i) if src.as_bytes()[i] == b'\r' => "\r",
            _ => "\n",
        };
        let mut chars: Vec<char> = Vec::with_capacity(src.len());
        let mut it = src.chars().peekable();
        if line == 1 && src.starts_with("#!") {
            // Its line ends at a lone `\r` too, as the file's others do (FEEDBACK87.md, Q-1371,
            // round 9, found in review; branch feedback86-89).
            while let Some(c) = it.next() {
                if c == '\n' || c == '\r' {
                    if c == '\r' && it.peek() == Some(&'\n') {
                        it.next();
                    }
                    chars.push('\n');
                    break;
                }
            }
        }
        let mut odd = Vec::new();
        // A lone CR, as old Mac files end lines, is a line break too (FEEDBACK45.md, Q-529; branch
        // feedback40-43). A break unlike the first is noted; a `\n` is one only where the first
        // is not, which a file of `\n` (the loop most files take) never asks (rounds 9 and 12).
        fn cr(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> &'static str {
            if it.peek() == Some(&'\n') {
                it.next();
                "\r\n"
            } else {
                "\r"
            }
        }
        if eol == "\n" {
            while let Some(c) = it.next() {
                if c == '\r' {
                    odd.push((chars.len(), cr(&mut it)));
                    chars.push('\n');
                } else {
                    chars.push(c);
                }
            }
        } else if eol == "\r\n" {
            // Each ending its own loop, so no break compares its ending with the file's
            // (FEEDBACK87.md, Q-1371, round 12, found in review; branch feedback86-89).
            while let Some(c) = it.next() {
                if c == '\r' {
                    if it.peek() == Some(&'\n') {
                        it.next();
                    } else {
                        odd.push((chars.len(), "\r"));
                    }
                    chars.push('\n');
                } else {
                    if c == '\n' {
                        odd.push((chars.len(), "\n"));
                    }
                    chars.push(c);
                }
            }
        } else {
            while let Some(c) = it.next() {
                if c == '\r' {
                    if it.peek() == Some(&'\n') {
                        it.next();
                        odd.push((chars.len(), "\r\n"));
                    }
                    chars.push('\n');
                } else {
                    if c == '\n' {
                        odd.push((chars.len(), "\n"));
                    }
                    chars.push(c);
                }
            }
        }
        let odd_eols = if odd.is_empty() { None } else { Some(Arc::new(odd)) };
        Lexer { chars: Arc::new(chars), pos: 0, line, stack: Vec::new(), last_line: line, dropped: None, last: None, comment_newline: None, unclosed: None, plain_dollars: Default::default(), comments: Default::default(), triple: None, braces: 0, eol, odd_eols }
    }

    /// The ending of the line a fix adds text to at `at`: the line break after it, or, on a last
    /// line with none, the one before; `eol` in a file with one ending (FEEDBACK87.md, Q-1371,
    /// round 8, found in review; branch feedback86-89).
    #[cold]
    pub fn eol_near(&self, at: usize) -> &'static str {
        let Some(odd) = &self.odd_eols else { return self.eol };
        let at = at.min(self.chars.len());
        let brk = self.chars[at..].iter().position(|c| *c == '\n').map(|i| at + i).or_else(|| self.chars[..at].iter().rposition(|c| *c == '\n'));
        brk.and_then(|b| odd.iter().find(|(i, _)| *i == b)).map_or(self.eol, |(_, e)| *e)
    }

    /// A `//` comment just read, from `start` to here on `line`: noted when it starts its line
    /// (see `comments`), with its text after `///` and one space when it is a `///` one. `////`
    /// is a line of slashes, as in Rust (FEEDBACK56.md, Q-854; branch feedback56).
    fn note_comment(&self, start: usize, line: u32) {
        if !self.chars[..start].iter().rev().take_while(|c| **c != '\n').all(|c| matches!(c, ' ' | '\t')) {
            self.note_value_comment(start, line);
            return;
        }
        let text = &self.chars[start..self.pos];
        let doc = (text.get(2) == Some(&'/') && text.get(3) != Some(&'/')).then(|| {
            let t: String = text[3..].iter().collect();
            t.strip_prefix(' ').unwrap_or(&t).trim_end().to_string()
        });
        self.comments.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(line, doc);
    }

    /// A `//` comment just read after code on its line: noted, while `quillo check` asks
    /// (`noting_value_comments`), when it follows a value and holds only a number or a name, as
    /// `pages // 2` does, Python's whole-number division (FEEDBACK72.md, Q-1016; branch
    /// feedback72-81). `///` and words are not.
    fn note_value_comment(&self, start: usize, line: u32) {
        const NOT_VALUES: &[&str] = &[
            "else", "in", "return", "let", "fn", "if", "for", "while", "match", "route", "routes", "component", "view", "state", "use",
            "import", "server", "service", "mount", "type", "with", "true", "false", "null", "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD",
            "OPTIONS", "ANY",
        ];
        // Right after a name only (`pages // 2`, `n // k`): after `)`, `]`, a string or a number
        // the comment says what the line gives (`print(f(2)) // 4`, `60 * 60 // 3600`), as the
        // guide's examples do (found in review).
        let Some(Tok::Ident(name)) = &self.last else { return };
        if NOT_VALUES.contains(&name.as_str()) || !VALUE_COMMENTS.with(|v| v.borrow().is_some()) {
            return;
        }
        // A bare name: not a field's, `settings.timeout // 30` (found in review).
        let end = self.chars[..start].iter().rposition(|c| !matches!(c, ' ' | '\t')).map_or(0, |i| i + 1);
        let from = end.saturating_sub(name.chars().count());
        if from > 0 && self.chars[from - 1] == '.' {
            return;
        }
        // Nor on a line that takes names from a file or a script (`use b  // two`).
        let from = self.chars[..start].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
        let first: String = self.chars[from..start].iter().skip_while(|c| matches!(c, ' ' | '\t')).take_while(|c| c.is_alphabetic()).collect();
        if matches!(first.as_str(), "use" | "import" | "client" | "preload" | "preconnect") {
            return;
        }
        let text: String = self.chars[(start + 2).min(self.pos)..self.pos].iter().collect();
        if text.starts_with('/') {
            return;
        }
        let w = text.trim();
        // A whole number, or a name.
        let number = !w.is_empty() && w.bytes().all(|c| c.is_ascii_digit());
        let word = w.starts_with(|c: char| c.is_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || c == '_');
        if number || word {
            VALUE_COMMENTS.with(|v| {
                if let Some(noted) = v.borrow_mut().as_mut() {
                    noted.push((line, w.to_string(), name.clone()));
                }
            });
        }
    }

    /// What the `///` lines right above `line` say, one line each, a `//` line among them
    /// passed over: a function's doc comment, which the program keeps (FEEDBACK56.md, Q-854;
    /// branch feedback56). A blank line or code above ends it; empty `///` lines at either end
    /// are left out.
    pub fn doc_above(&self, line: u32) -> Option<String> {
        let comments = self.comments.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut lines = Vec::new();
        let mut l = line;
        while l > 1 {
            l -= 1;
            match comments.get(&l) {
                Some(Some(t)) => lines.push(t.as_str()),
                Some(None) => {}
                None => break,
            }
        }
        lines.reverse();
        let first = lines.iter().position(|t| !t.is_empty())?;
        let last = lines.iter().rposition(|t| !t.is_empty())?;
        Some(lines[first..=last].join("\n"))
    }

    pub fn peek_char(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    /// The text being read, for messages that point back into it.
    pub fn text(&self) -> &[char] {
        &self.chars
    }

    pub fn peek_char_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    pub fn bump(&mut self) -> Option<char> {
        let c = self.peek_char()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn starts_with(&self, s: &str) -> bool {
        s.chars().enumerate().all(|(i, c)| self.peek_char_at(i) == Some(c))
    }

    /// Skips spaces, tabs, `//` comments and `/* ... */` comments, but not
    /// newlines (a `/* */` comment over several lines is noted in
    /// `comment_newline`).
    pub fn skip_inline_ws(&mut self) {
        loop {
            match self.peek_char() {
                Some(' ' | '\t' | '\r') => {
                    self.bump();
                }
                Some('/') if self.peek_char_at(1) == Some('/') => {
                    let (start, line) = (self.pos, self.line);
                    while let Some(c) = self.peek_char() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                    self.note_comment(start, line);
                }
                Some('/') if self.peek_char_at(1) == Some('*') => {
                    let line = self.line;
                    self.bump();
                    self.bump();
                    // Up to `*/`, or the end of the text (then what was
                    // being parsed is reported unfinished).
                    while self.peek_char().is_some() && !(self.peek_char() == Some('*') && self.peek_char_at(1) == Some('/')) {
                        self.bump();
                    }
                    if self.peek_char().is_some() {
                        self.bump();
                        self.bump();
                    } else {
                        self.unclosed = Some(line);
                    }
                    if self.line != line && self.comment_newline.is_none() {
                        self.comment_newline = Some(line);
                    }
                }
                _ => break,
            }
        }
    }

    /// Skips spaces and tabs only: before a path, where `/*` starts a
    /// wildcard (`route GET /*rest`), not a comment.
    pub fn skip_spaces(&mut self) {
        while matches!(self.peek_char(), Some(' ' | '\t' | '\r')) {
            self.bump();
        }
    }

    pub fn skip_all_ws(&mut self) {
        loop {
            self.skip_inline_ws();
            if self.peek_char() == Some('\n') {
                self.bump();
            } else {
                break;
            }
        }
        self.comment_newline = None;
    }

    pub fn word_ahead(&self) -> String {
        let mut s = String::new();
        let mut i = 0;
        while let Some(c) = self.peek_char_at(i) {
            if c.is_alphanumeric() || c == '_' {
                s.push(c);
                i += 1;
            } else {
                break;
            }
        }
        s
    }

    /// A newline ends a statement only when the previous token could end an
    /// expression and the next line does not obviously continue it
    /// (`|`, `??`, `.method`, `else`, `- x`, ...).
    fn newline_significant(&self) -> bool {
        if matches!(self.stack.last(), Some(('(' | '[', _, _))) {
            return false;
        }
        let value_like = match &self.last {
            None => false,
            Some(Tok::Ident(k)) => !matches!(k.as_str(), "else" | "in"),
            Some(
                Tok::Int(_)
                | Tok::Float(_)
                | Tok::Dec(_)
                | Tok::Str(_)
                | Tok::RParen
                | Tok::RBrace
                | Tok::RBracket
                | Tok::Question,
            ) => true,
            _ => false,
        };
        if !value_like {
            return false;
        }
        // `|` pipes, `||`, `&&`, `??`, and `? a : b` split over lines.
        if self.starts_with("|") || self.starts_with("&&") || self.starts_with("?") || self.starts_with(":") {
            return false;
        }
        if self.starts_with(".") && !self.starts_with("..") {
            return false;
        }
        if self.word_ahead() == "else" {
            return false;
        }
        // Operators that cannot start a statement, and `- b` or `+ b` with a
        // space (`-b` alone starts a new statement, as in `{ x\n -y }`).
        if ["*", "%", "==", "!="].iter().any(|op| self.starts_with(op)) {
            return false;
        }
        if matches!(self.peek_char(), Some('-' | '+')) && matches!(self.peek_char_at(1), Some(' ' | '\t')) {
            return false;
        }
        self.peek_char().is_some()
    }

    /// Takes the innermost open bracket off `stack` for a closing one of `open`'s kind, noting one
    /// of another kind (`dropped`; FEEDBACK108.md, Q-1613, found in review; branch feedback107-109).
    fn pop_bracket(&mut self, open: char) {
        if let Some(top) = self.stack.pop() {
            if self.chars.get(top.2) != Some(&open) {
                self.dropped = Some(top);
            }
        }
    }

    pub fn next_token(&mut self) -> Result<Token, QuilloError> {
        loop {
            self.skip_inline_ws();
            let crossed = self.comment_newline.take();
            if crossed.is_some() || self.peek_char() == Some('\n') {
                let line = crossed.unwrap_or(self.line);
                self.skip_all_ws();
                if self.newline_significant() {
                    self.last = Some(Tok::Newline);
                    return Ok(Token { tok: Tok::Newline, line });
                }
                continue;
            }
            break;
        }
        let line = self.line;
        let c = match self.peek_char() {
            None => {
                if let Some(at) = self.unclosed {
                    return Err(QuilloError::new(format!("`/*` on line {} is never closed: add `*/` where the comment ends", at), at));
                }
                return Ok(Token { tok: Tok::Eof, line });
            }
            Some(c) => c,
        };
        let tok = if c.is_ascii_digit() {
            self.lex_number()?
        } else if c.is_alphabetic() || c == '_' {
            let w = self.word_ahead();
            for _ in 0..w.chars().count() {
                self.bump();
            }
            Tok::Ident(w)
        } else if c == '"' || c == '\'' {
            if self.pos >= 2 && self.chars[self.pos - 1] == c && self.chars[self.pos - 2] == c && matches!(&self.last, Some(Tok::Str(p)) if matches!(p.as_slice(), [StrPart::Lit(t)] if t.is_empty())) {
                self.triple = Some(line);
            }
            Tok::Str(self.lex_string()?)
        } else if c == '`' {
            Tok::Str(self.lex_template()?)
        } else {
            self.bump();
            let n = self.peek_char();
            let two = |lx: &mut Lexer, t: Tok| {
                lx.bump();
                t
            };
            match c {
                '(' => {
                    self.stack.push(('(', line, self.pos - 1));
                    Tok::LParen
                }
                ')' => {
                    self.pop_bracket('(');
                    Tok::RParen
                }
                '{' => {
                    self.stack.push(('{', line, self.pos - 1));
                    self.braces = self.braces.wrapping_add(1);
                    Tok::LBrace
                }
                '}' => {
                    self.pop_bracket('{');
                    Tok::RBrace
                }
                '[' => {
                    self.stack.push(('[', line, self.pos - 1));
                    Tok::LBracket
                }
                ']' => {
                    self.pop_bracket('[');
                    Tok::RBracket
                }
                // `++`, `*=`, `/=`, `.5` (FEEDBACK45.md, Q-520): before the arms that take `+`, `*`, `/`, `.`.
                '+' if n == Some('+') => return Err(QuilloError::new("there is no `++`: `n += 1`", line)),
                '*' if n == Some('=') => return Err(QuilloError::new("there is no `*=`: `n = n * 2`", line)),
                '/' if n == Some('=') => return Err(QuilloError::new("there is no `/=`: `n = n / 2`", line)),
                '.' if n.map_or(false, |d| d.is_ascii_digit()) && !matches!(self.last, Some(Tok::Ident(_) | Tok::RParen | Tok::RBracket | Tok::RBrace | Tok::Int(_) | Tok::Float(_) | Tok::Dec(_) | Tok::Str(_) | Tok::Dot | Tok::DotDot)) => {
                    // After what a field may follow (`}.0`, `"ab".0`), or a range or spread's dots
                    // (`[...1]`), it is not a number (found by the suite).
                    return Err(QuilloError::new("a number starts with a digit: `0.5`, not `.5`", line));
                }
                ',' => Tok::Comma,
                ':' => Tok::Colon,
                ';' => Tok::Semi,
                '.' if n == Some('.') => two(self, Tok::DotDot),
                '.' => Tok::Dot,
                '+' if n == Some('=') => two(self, Tok::PlusAssign),
                '+' => Tok::Plus,
                '-' if n == Some('=') => two(self, Tok::MinusAssign),
                '-' if n == Some('>') => two(self, Tok::Arrow),
                // `--n`, JavaScript's decrement, read as `n` (FEEDBACK45.md, Q-529; branch
                // feedback40-43).
                '-' if n == Some('-') => {
                    return Err(QuilloError::new("there is no `--`: to take one away, `n -= 1`; for minus a negative, `-(-n)`", line));
                }
                '-' => Tok::Minus,
                '*' => Tok::Star,
                '/' => Tok::Slash,
                '%' => Tok::Percent,
                // `===`, `!==`, `++`, `*=`: JavaScript's, which Quillo has not (FEEDBACK45.md,
                // Q-520; branch feedback40-43).
                '=' if n == Some('=') && self.peek_char_at(1) == Some('=') => {
                    return Err(QuilloError::new("there is no `===`: `==` compares values, lists and maps by what they hold", line));
                }
                '!' if n == Some('=') && self.peek_char_at(1) == Some('=') => {
                    return Err(QuilloError::new("there is no `!==`: `!=` compares values, lists and maps by what they hold", line));
                }
                '=' if n == Some('=') => two(self, Tok::EqEq),
                '=' if n == Some('>') => two(self, Tok::FatArrow),
                '=' => Tok::Assign,
                '!' if n == Some('=') => two(self, Tok::NotEq),
                '!' => Tok::Bang,
                '<' if n == Some('=') => two(self, Tok::Le),
                '<' => Tok::Lt,
                '>' if n == Some('=') => two(self, Tok::Ge),
                '>' => Tok::Gt,
                '|' if n == Some('>') => two(self, Tok::PipeGt),
                '|' if n == Some('|') => two(self, Tok::OrOr),
                '|' => Tok::Bar,
                '&' if n == Some('&') => two(self, Tok::AndAnd),
                '?' if n == Some('?') => two(self, Tok::QQ),
                '?' => Tok::Question,
                '~' => Tok::Tilde,
                '@' => {
                    let after: String = self.text().get(self.pos..).unwrap_or_default().iter().take(5).collect();
                    if after.starts_with("test") && !after.chars().nth(4).is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        return Err(QuilloError::new("unexpected character `@`: there are no decorators (to write a test, use `test fn name() { ... }`), and in markup it starts an event, as `@click`", line));
                    }
                    let word: String = self.text().get(self.pos..).unwrap_or_default().iter().take(60).take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.')).collect();
                    if let Some(how) = decorator_advice(&word) {
                        return Err(QuilloError::new(format!("unexpected character `@`: there are no decorators: {}", how), line));
                    }
                    return Err(QuilloError::new("unexpected character `@`: there are no decorators, and in markup it starts an event, as `@click`", line));
                }
                // One that cannot be seen is named by its code (FEEDBACK31.md, Q-386; branch
                // feedback27-35-fixes).
                other if other.is_control() || other.is_whitespace() || matches!(other, '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}' | '\u{00AD}') => {
                    let what = match other {
                        '\u{FEFF}' => " (a byte-order mark)",
                        '\u{00A0}' => " (a no-break space)",
                        '\u{200B}' => " (a zero-width space)",
                        _ => "",
                    };
                    return Err(QuilloError::new(format!("unexpected character U+{:04X}{}, which cannot be seen: delete it", other as u32, what), line));
                }
                // What a word processor or another language put there (FEEDBACK45.md, Q-520;
                // branch feedback40-43).
                '&' => return Err(QuilloError::new("unexpected character `&`: `&&` is and; for bits, `bit.and(a, b)`", line)),
                '\u{201C}' | '\u{201D}' | '\u{2018}' | '\u{2019}' | '\u{00AB}' | '\u{00BB}' => {
                    return Err(QuilloError::new(format!("unexpected character `{}`, a curly quote: write `\"`", c), line));
                }
                '\u{2013}' | '\u{2014}' | '\u{2212}' => {
                    return Err(QuilloError::new(format!("unexpected character `{}`, a dash or a minus sign: write `-`", c), line));
                }
                '\u{FF08}' | '\u{FF09}' | '\u{FF0C}' | '\u{FF1A}' | '\u{FF1B}' | '\u{FF1D}' => {
                    let ascii = char::from_u32(c as u32 - 0xFEE0).unwrap_or('?');
                    return Err(QuilloError::new(format!("unexpected character `{}`, a full-width one: write `{}`", c, ascii), line));
                }
                '\\' if matches!(n, Some('\n') | None) || self.text().get(self.pos..).map_or(false, |r| r.iter().take_while(|c| **c != '\n').all(|c| c.is_whitespace())) => {
                    return Err(QuilloError::new("unexpected character `\\`: a line goes on by itself after an operator, so end it with `+` (or `,`, `(`), not `\\`", line));
                }
                // Other languages' comment, power and variable marks (FEEDBACK108.md, Q-1620;
                // branch feedback107-109). Inside a string or a template each is text.
                // Not inside an attribute's `{...}` in markup, `hidden={n > 0 #main>`, where it is
                // the tag's text read as code (found in review).
                '#' | '^' | '$' if !self.stack.iter().any(|s| s.0 == '(' && self.chars.get(s.2) == Some(&'{')) => {
                    return Err(QuilloError::new(
                        match c {
                            '#' => "unexpected character `#`: a comment starts with `//`",
                            '^' => "unexpected character `^`: a power is `pow(5, 2)`; for bits, `bit.xor(a, b)`",
                            _ => "unexpected character `$`: a name has no `$`; to put a value in text, `${y}` inside backticks",
                        },
                        line,
                    ))
                }
                other => return Err(QuilloError::new(format!("unexpected character `{}`", other), line)),
            }
        };
        self.last = Some(tok.clone());
        self.last_line = line;
        Ok(Token { tok, line })
    }

    fn lex_number(&mut self) -> Result<Tok, QuilloError> {
        let line = self.line;
        let mut s = String::new();
        // `0xFF`, `0xFFFF_0000`: masks and flags, for the `bit` module. As with
        // any int, one past 64 bits is an error, not a wrap (FEEDBACK19.md,
        // Q-153; branch feedback19-fixes).
        // `0b101`, `0o17`: no binary or octal (FEEDBACK45.md, Q-520).
        if self.peek_char() == Some('0') && matches!(self.peek_char_at(1), Some('b' | 'B' | 'o' | 'O')) && self.peek_char_at(2).map_or(false, |c| c.is_ascii_digit()) {
            return Err(QuilloError::new("there are no binary or octal numbers: write it in hex, `0x5`, or as it is, `5`", line));
        }
        if self.peek_char() == Some('0') && matches!(self.peek_char_at(1), Some('x' | 'X')) {
            self.bump();
            self.bump();
            while let Some(c) = self.peek_char().filter(|c| c.is_ascii_hexdigit() || *c == '_') {
                self.bump();
                if c != '_' {
                    s.push(c);
                }
            }
            if s.is_empty() {
                return Err(QuilloError::new("expected hex digits after `0x`", line));
            }
            // Its limit said (FEEDBACK108.md, Q-1621; branch feedback107-109).
            return i64::from_str_radix(&s, 16).map(Tok::Int).map_err(|_| QuilloError::new(format!("number `0x{}` is past an int (at most 0x7FFFFFFFFFFFFFFF)", s), line));
        }
        // A `_` goes between two digits: `1__000` and `1_` are refused, as JavaScript and Rust
        // refuse them (FEEDBACK45.md, Q-529; branch feedback40-43).
        let digits = |lx: &mut Lexer, s: &mut String| -> Result<(), QuilloError> {
            while let Some(c) = lx.peek_char() {
                if c.is_ascii_digit() {
                    s.push(c);
                    lx.bump();
                } else if c == '_' {
                    if !lx.peek_char_at(1).map_or(false, |d| d.is_ascii_digit()) {
                        return Err(QuilloError::new("a `_` in a number goes between two digits, as in `1_000`", line));
                    }
                    lx.bump();
                } else {
                    break;
                }
            }
            Ok(())
        };
        digits(self, &mut s)?;
        // `08`, `010`: no octal, and a zero in front is no number's (old JavaScript read `010`
        // as 8). Said once the whole number is read, so `007.25` says `7.25`.
        let leading_zero = s.len() > 1 && s.starts_with('0');
        // `let x = 1.` at a line's end: the next line was read as a method of the number.
        if self.peek_char() == Some('.') && self.peek_char_at(1).map_or(true, |c| c == '\n' || c == ' ' || c == '\t' || c == ')' || c == ',' || c == ']') {
            return Err(QuilloError::new(format!("a number does not end with `.`: write `{}` or `{}.0`", s, s), line));
        }
        let mut float = false;
        if self.peek_char() == Some('.') && self.peek_char_at(1).map_or(false, |c| c.is_ascii_digit()) {
            s.push('.');
            self.bump();
            digits(self, &mut s)?;
            float = true;
        }
        // An exponent: 1e9, 2.5e-3, 6E+23.
        if matches!(self.peek_char(), Some('e' | 'E')) {
            let signed = matches!(self.peek_char_at(1), Some('+' | '-'));
            if self.peek_char_at(if signed { 2 } else { 1 }).map_or(false, |c| c.is_ascii_digit()) {
                s.push('e');
                self.bump();
                if signed {
                    s.push(self.bump().unwrap());
                }
                digits(self, &mut s)?;
                float = true;
            }
        }
        if leading_zero {
            let int_len = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
            let int = s[..int_len].trim_start_matches('0');
            let suffix = if self.peek_char() == Some('m') { "m" } else { "" };
            let fixed = format!("{}{}{}", if int.is_empty() { "0" } else { int }, &s[int_len..], suffix);
            return Err(QuilloError::new(format!("a number does not start with `0`: write `{}`", fixed), line));
        }
        // `12.50m`: a decimal, kept as written (C#'s suffix).
        if self.peek_char() == Some('m') && !self.peek_char_at(1).map_or(false, |c| c.is_alphanumeric() || c == '_') {
            self.bump();
            return crate::decimal::Dec::parse(&s).map(Tok::Dec).ok_or_else(|| {
                QuilloError::new(format!("decimal `{}m` does not fit: at most 28 digits after the point, 29 in all", s), line)
            });
        }
        if float {
            return s.parse::<f64>().map(Tok::Float).map_err(|_| QuilloError::new("bad number", line));
        }
        // After a `-`, 2^63 is the smallest int, -9223372036854775808, which the parser takes
        // (as Rust, Java and Python do): it stands for itself here, as no int literal is below 0
        // (FEEDBACK55.md, Q-795; branch feedback55). Anywhere else it is too large.
        if s == "9223372036854775808" && matches!(self.last, Some(Tok::Minus)) {
            return Ok(Tok::Int(i64::MIN));
        }
        // Its limit, and the float and the decimal it can be (a decimal where it fits one)
        // (FEEDBACK108.md, Q-1621; branch feedback107-109).
        s.parse::<i64>().map(Tok::Int).map_err(|_| {
            let dec = if crate::decimal::Dec::parse(&s).is_some() { format!(", `{}m` a decimal", s) } else { String::new() };
            QuilloError::new(format!("number `{0}` is past an int (at most 9223372036854775807): `{0}.0` is a float{1}", s, dec), line)
        })
    }

    fn escape(&mut self, unterminated: &dyn Fn() -> QuilloError) -> Result<char, QuilloError> {
        let e = self.bump().ok_or_else(unterminated)?;
        Ok(match e {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            '"' | '\'' | '`' | '\\' | '{' | '}' | '$' => e,
            'u' => return self.unicode_escape(unterminated),
            // A regular expression's (`\s`, `\d`, `\w`, `\.`), as written for JavaScript: what to
            // write, where the note said newer Quillo might know it (FEEDBACK53.md, Q-008; branch
            // main).
            // Not `\/` or `\-`, which are not always a regular expression's, and `<\/script>`
            // in a string is JavaScript's habit, not one (found in review).
            other if "sdwbSDWB.()[]+*?^|".contains(other) => {
                return Err(QuilloError::new(
                    format!("unknown escape `\\{0}` in string: a regular expression's `\\{0}` is written `\\\\{0}` in a Quillo string", other),
                    self.line,
                ))
            }
            other => return Err(QuilloError::new(format!("unknown escape `\\{}` in string", other), self.line)),
        })
    }

    /// `\u{1F600}` (1 to 6 hex digits) or `\u00e9` (exactly 4), after the `u`.
    fn unicode_escape(&mut self, unterminated: &dyn Fn() -> QuilloError) -> Result<char, QuilloError> {
        let line = self.line;
        let bad = || QuilloError::new("bad escape: write `\\u{1F600}` or `\\u00e9`, in hex", line);
        let mut hex = String::new();
        if self.peek_char() == Some('{') {
            self.bump();
            loop {
                match self.bump().ok_or_else(unterminated)? {
                    '}' => break,
                    c if c.is_ascii_hexdigit() && hex.len() < 6 => hex.push(c),
                    _ => return Err(bad()),
                }
            }
        } else {
            for _ in 0..4 {
                match self.bump().ok_or_else(unterminated)? {
                    c if c.is_ascii_hexdigit() => hex.push(c),
                    _ => return Err(bad()),
                }
            }
        }
        let n = u32::from_str_radix(&hex, 16).map_err(|_| bad())?;
        char::from_u32(n).ok_or_else(|| QuilloError::new(format!("`\\u{{{}}}` is not a Unicode character", hex), line))
    }

    /// Lexes a "..." or '...' string, starting at the opening quote. Its
    /// text is taken as it is; `${}` interpolation needs a `template`.
    pub fn lex_string(&mut self) -> Result<Vec<StrPart>, QuilloError> {
        self.lex_quoted(false).map(|buf| vec![StrPart::Lit(buf)])
    }

    /// Lexes an attribute's "...", starting at the opening quote: plain text up to the next
    /// `"`, as in HTML and JSX, so `title="C:\new"` and `pattern="\d{3}"` keep their
    /// backslashes, where they were Quillo's escapes (FEEDBACK48.md, Q-563; branch main).
    /// A `\"`, an escape before, would now end the string: refused, with what to write.
    pub fn lex_attr_string(&mut self) -> Result<String, QuilloError> {
        self.lex_quoted(true)
    }

    fn lex_quoted(&mut self, plain: bool) -> Result<String, QuilloError> {
        let start = self.line;
        let unterminated = || QuilloError::new("unexpected end of input: unterminated string", start);
        let quote = self.bump().unwrap_or('"');
        let mut buf = String::new();
        let mut dollars = Vec::new();
        loop {
            let c = self.bump().ok_or_else(unterminated)?;
            match c {
                '\\' if plain && self.peek_char() == Some(quote) => {
                    return Err(QuilloError::new(
                        "`\\\"` in an attribute: its text is plain, as in HTML, so a backslash is a backslash and this `\"` ends it; write `&quot;` for a quote (or the value as {\"...\"})",
                        self.line,
                    ));
                }
                c if c == quote => break,
                '\\' if !plain => buf.push(self.escape(&unterminated)?),
                '$' if self.peek_char() == Some('{') => {
                    let mut name = String::new();
                    let mut n = 1;
                    while let Some(c) = self.peek_char_at(n).filter(|c| c.is_alphanumeric() || *c == '_') {
                        name.push(c);
                        n += 1;
                    }
                    if !name.is_empty() && matches!(self.peek_char_at(n), Some('}' | '.')) {
                        dollars.push(name);
                    }
                    buf.push(c);
                }
                _ => buf.push(c),
            }
        }
        if !dollars.is_empty() {
            let mut set = self.plain_dollars.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            for name in dollars {
                set.insert((buf.clone(), name));
            }
        }
        Ok(buf)
    }

    /// Lexes a `template ${with} interpolation`, starting at the backtick.
    /// `${...}` parts are kept as source and parsed later.
    pub fn lex_template(&mut self) -> Result<Vec<StrPart>, QuilloError> {
        let start = self.line;
        let unterminated = || QuilloError::new("unexpected end of input: unterminated template string", start);
        self.bump();
        let mut parts = Vec::new();
        let mut buf = String::new();
        loop {
            let c = self.bump().ok_or_else(unterminated)?;
            match c {
                '`' => break,
                '\\' => buf.push(self.escape(&unterminated)?),
                '$' if self.peek_char() == Some('{') => {
                    self.bump();
                    if !buf.is_empty() {
                        parts.push(StrPart::Lit(std::mem::take(&mut buf)));
                    }
                    let line = self.line;
                    let at = self.pos;
                    let open = || QuilloError::new("unexpected end of input: `${` in a template is never closed", line);
                    let mut depth = 1;
                    let mut src = String::new();
                    loop {
                        let c = self.bump().ok_or_else(open)?;
                        match c {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            '"' | '\'' | '`' => {
                                // A string nested inside the interpolation.
                                src.push(c);
                                loop {
                                    let d = self.bump().ok_or_else(open)?;
                                    src.push(d);
                                    if d == '\\' {
                                        if let Some(x) = self.bump() {
                                            src.push(x);
                                        }
                                    } else if d == c {
                                        break;
                                    }
                                }
                                continue;
                            }
                            _ => {}
                        }
                        src.push(c);
                    }
                    if src.trim().is_empty() {
                        return Err(QuilloError::new("empty `${}` in template", line));
                    }
                    parts.push(StrPart::Expr(src, line, at));
                }
                _ => buf.push(c),
            }
        }
        if !buf.is_empty() || parts.is_empty() {
            parts.push(StrPart::Lit(buf));
        }
        Ok(parts)
    }
}

/// What Quillo writes for a decorator of another language's (`@mcp.tool()`, `@app.route("/")`),
/// which all had one sentence that named none of its forms (FEEDBACK63.md, Q-929; branch
/// open-checks).
fn decorator_advice(word: &str) -> Option<&'static str> {
    let last = word.rsplit('.').next().unwrap_or(word);
    let of_app = word.split_once('.').is_some_and(|(a, _)| matches!(a, "app" | "router" | "api" | "bp" | "blueprint" | "server"));
    Some(match last {
        "tool" | "mcp" => "a tool is `fn mcp name(...)`, with a `///` comment above it for its description",
        "route" => "a route is `route GET /path { ... }`",
        "get" | "post" | "put" | "patch" | "delete" if of_app => "a route is `route GET /path { ... }`",
        "login_required" | "requires_auth" | "auth_required" | "auth" => "a check before routes is middleware, `routes / | signed_in { ... }`",
        "cache" | "lru_cache" | "cached" | "memoize" => "keep the value in a variable at the top level, or use the plugin `memory_cache.qwer`",
        "property" | "staticmethod" | "classmethod" | "dataclass" => "there are no classes: a `type` says what a record holds, and functions take it",
        _ => return None,
    })
}
