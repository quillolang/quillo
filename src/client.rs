//! Compiles components, and what they use, to JavaScript for the browser.
//!
//! The bundle served at `/_quillo/quillo.js` is the runtime (`client/runtime.js`)
//! followed by the compiled program: every `component`, the functions,
//! views and constants they reference, and a stub for each `server fn`.
//! Code that cannot run in a browser (`request`, `db`, a global the server
//! changes, ...) is a load-time error that names the component.
//!
//! A page gets a bundle of its own: the components it was rendered with,
//! those they show, and what they use (`bundle_for`), at
//! `/_quillo/b/<hash>.js`, kept by the browser for good since its address
//! changes with its content. The runtime is a file of its own beside it,
//! `/_quillo/r/<hash>.js`, the same for every page (`runtime_file`). A page with
//! no components loads no script, and one with components loads it when it
//! is needed (`island_loader` in server.rs, `island.rs`). The runtime resumes
//! each component on the server's elements (`Inst.adopt` in runtime.js):
//! it renders once from the state the server sent and takes the DOM as it
//! is, making it again only where it differs.

use crate::ast::*;
use crate::check::Why;
use crate::error::QuilloError;
use crate::interp::{not_sendable, Interp};
use crate::value::*;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;

// One copy each in the binary: as `const`s, each part of the build that read one kept its own,
// and the 648 KB runtime was there two or three times as rustc split the code (35.1 MB, 35.9 MB
// with Q-1709's code; found measuring start-up, FEEDBACK109.md, Q-1709; branch feedback107-109).
static RUNTIME: &str = include_str!("client/runtime.js");
static RUNTIME_GRAPH: &str = include_str!("client/runtime.graph");
static RUNTIME_MIN: &str = include_str!("client/runtime.min.js");

/// The object the runtime and the page's own scripts (the loader, translations, deferred
/// parts) share, under one key of `window` rather than a name each (`QW` in the runtime;
/// FEEDBACK42.md, Q-486; branch feedback40-43).
pub const HANDOFF_JS: &str = "(window[Symbol.for(\"quillo\")]||(window[Symbol.for(\"quillo\")]={}))";

/// The line that gives the runtime Quillo's version, after it as `BASE` is (`VERSION`, which
/// a developer tool's `hello` says; FEEDBACK42.md, Part C; branch feedback40-43).
fn version_line() -> String {
    format!("VERSION = {};\n", js_str(env!("CARGO_PKG_VERSION")))
}

/// Development (`--watch`, the debugger): a page's bundle is a loader for
/// the runtime and each component, view and function in a file of its own,
/// named after the `.qwe` file it is in, with a source map to its lines.
pub static DEV: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static REBUILD_CLIENT_CACHE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn runtime_sha256() -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(RUNTIME.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Collects every component name reachable from a route handler expression (`<Comp/>` and helpers).
pub(crate) fn route_component_roots(it: &Interp, body: &Expr) -> Vec<String> {
    let mut roots = HashSet::new();
    let mut visited_fns = HashSet::new();
    let mut queue = Vec::new();
    fn scan_html(it: &Interp, el: &HtmlEl, roots: &mut HashSet<String>, queue: &mut Vec<String>, visited: &HashSet<String>) {
        if let Some(Value::Func(f)) = lookup(&it.globals, &el.tag) {
            if f.def.component {
                roots.insert(el.tag.clone());
            } else if !visited.contains(&el.tag) {
                queue.push(el.tag.clone());
            }
        }
        for c in &el.children {
            if let HtmlChild::El(sub) = c {
                scan_html(it, sub, roots, queue, visited);
            }
        }
    }
    let scan_expr = |expr: &Expr, roots: &mut HashSet<String>, queue: &mut Vec<String>, visited: &HashSet<String>| {
        each_expr(expr, &mut |x| match x {
            Expr::Html(el, _) => scan_html(it, el, roots, queue, visited),
            Expr::Ident(name, _) => {
                if let Some(Value::Func(f)) = lookup(&it.globals, name) {
                    if !f.def.component && !visited.contains(name.as_str()) {
                        queue.push(name.to_string());
                    }
                }
            }
            _ => {}
        });
    };
    scan_expr(body, &mut roots, &mut queue, &visited_fns);
    while let Some(fname) = queue.pop() {
        if !visited_fns.insert(fname.clone()) {
            continue;
        }
        if let Some(Value::Func(f)) = lookup(&it.globals, &fname) {
            scan_expr(&f.def.body, &mut roots, &mut queue, &visited_fns);
        }
    }
    let mut out: Vec<String> = roots.into_iter().collect();
    out.sort();
    out
}

/// `markdown(...)` where a component is drawn, said here and by `quillo check`. Not "state x =
/// markdown(...)", which each request failed: what it gives is html, and a state is sent as data
/// (FEEDBACK76.md, Q-1136; branch open-checks).
pub(crate) fn markdown_in_render(component: &str) -> String {
    format!("`markdown` waits on the server, so <{}> cannot call it as it is drawn: write `state x = str(markdown(...))`, and show it with `{{raw(x)}}`", component)
}

/// Builtins that also exist in the browser.
pub(crate) const CLIENT_BUILTINS: &[&str] = &[
    "print", "str", "int", "float", "dec", "len", "type_of", "upper", "lower", "normalize", "local_path", "trim", "filled", "split", "join", "contains",
    "starts_with", "ends_with", "replace", "slice", "map", "filter", "find", "any", "all", "reduce", "sum", "min",
    "max", "sort", "sort_by", "reverse", "first", "last", "push", "range", "enumerate", "keys", "values", "get", "has",
    "set", "remove", "merge", "err", "is_err", "error", "unwrap", "run_after", "page_updated", "js_has", "cursor_index", "raw", "escape", "now", "random", "random_int", "uuid", "abs",
    "round", "floor", "ceil", "sqrt", "pow", "unique", "flatten", "zip", "take", "drop", "count", "group_by",
    "index_of", "repeat", "format_number", "url", "url_encode", "navigate", "page_head", "page_url", "markdown", "css", "sql", "parallel", "every", "listen", "receive", "__record", "__merge", "__concat", "__css_value", "t", "locale", "js", "js_new", "highlight", "ask", "notify",
    // FEEDBACK13.md, Q-091; branch feedback13-fixes.
    "waiting",
    // In the browser, `defer(x)` is `x` (src/defer.rs; branch defer).
    "defer",
];

pub fn bundle(it: &Interp) -> Result<String, QuilloError> {
    let (c, boots) = compiled(it, None)?;
    Ok(bundle_from(it, &c, boots))
}

/// The whole program's bundle and its runtime file from one compile. Made
/// apart, each compiled the program again: two thirds of a program's load
/// (FEEDBACK15.md, Q-098; branch dev-maps-once).
pub fn bundle_and_runtime(it: &Interp) -> Result<(String, Option<RuntimeFile>), QuilloError> {
    let (c, boots) = compiled(it, None)?;
    let js = bundle_from(it, &c, boots);
    Ok((js, (!c.dev).then(|| runtime_from(it, &c, boots))))
}

fn bundle_from(it: &Interp, c: &Compiler, boots: bool) -> String {
    if c.dev {
        return dev::bundle(it, c, boots);
    }
    assemble("(function () {", &program_text(it, c, boots, true), "})();")
}

/// The program compiled for the browser, from `roots` (all its components
/// when none), and whether it has any.
fn compiled<'a>(it: &'a Interp, roots: Option<&[String]>) -> Result<(Compiler<'a>, bool), QuilloError> {
    compiled_with(it, roots, &HashMap::new())
}

fn compiled_with<'a>(it: &'a Interp, roots: Option<&[String]>, lazy_chunks: &HashMap<String, String>) -> Result<(Compiler<'a>, bool), QuilloError> {
    let mut c = Compiler::new(it);
    c.lazy_chunks = lazy_chunks.clone();
    let mut names: Vec<(String, Arc<FnDef>)> = Vec::new();
    for (name, v) in scope_vars(&it.globals) {
        if let Value::Func(f) = v {
            if f.def.component && roots.map_or(true, |r| r.contains(&name)) {
                names.push((name, f.def.clone()));
            }
        }
    }
    // In an order that depends only on which they are (FEEDBACK7.md, Q-062;
    // branch feedback7-fixes).
    names.sort_by(|(a, x), (b, y)| (&x.file, x.line, a).cmp(&(&y.file, y.line, b)));
    for (name, _) in &names {
        c.global(name, 0)?;
    }
    debug_assert!(fact_refs_ok(&c.defs, &c.fact_refs), "a component's facts refer to one not written before it");
    // Moves in place start from the bundle, on a page with no component too (FEEDBACK84.md,
    // Q-1323; branch feedback82-85).
    Ok((c, !names.is_empty() || it.site.in_place))
}

/// The components a compile made: the roots and every one they show.
/// Names that run text as code or HTML, whatever they are reached through (`js_path_problem`).
const TEXT_AS_CODE: &[&str] = &[
    "eval",
    "Function",
    "setTimeout",
    "setInterval",
    "execScript",
    "insertAdjacentHTML",
    "setHTMLUnsafe",
    "parseHTMLUnsafe",
    "createContextualFragment",
    "write",
    "writeln",
    "constructor",
    "__proto__",
];
/// The members of any of the page's objects that the runtime does not read or call from Quillo
/// code, by name: `FOREIGN_DENY` in runtime.js, which a test here holds this list to. `quillo
/// check` says so where it knows a value is the page's (FEEDBACK124.md, Q-2016, and FEEDBACK76.md,
/// Q-1133; branch feedback123-130).
pub(crate) const PAGE_DENY: &[&str] = &[
    "eval",
    "Function",
    "setTimeout",
    "setInterval",
    "execScript",
    "execCommand",
    "insertAdjacentHTML",
    "setHTMLUnsafe",
    "parseHTMLUnsafe",
    "createContextualFragment",
    "write",
    "writeln",
    "constructor",
    "__proto__",
    "prototype",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

/// Functions that call or change another with no check of Quillo's between (`js_path_problem`).
const AROUND: &[&str] = &[
    "Reflect.apply",
    "Reflect.construct",
    "Reflect.get",
    "Reflect.set",
    "Reflect.defineProperty",
    "Reflect.setPrototypeOf",
    "Reflect.getOwnPropertyDescriptor",
    "Object.assign",
    "Object.defineProperty",
    "Object.defineProperties",
    "Object.setPrototypeOf",
    "Object.getOwnPropertyDescriptor",
    "Object.getOwnPropertyDescriptors",
    "DOMParser",
];

/// Whether a dotted name that ends in `last` may be one `js_path_problem` refuses: the quick look
/// the check takes before it writes a chain's whole name out (FEEDBACK124.md, Q-2014; branch
/// feedback123-130). True for more than are refused, never false for one.
pub(crate) fn js_last_may_be_refused(last: &str) -> bool {
    TEXT_AS_CODE.contains(&last) || matches!(last, "call" | "apply" | "bind") || AROUND.iter().any(|a| a.rsplit('.').next() == Some(last))
}

/// Why `js(path)` or `js_new(path)` is refused, if it is: what runs text as code, and the
/// ways around the checks the runtime makes on the page's functions (setting any property,
/// calling with any `this`, parsing markup). `quillo check` asks the same, so it says what
/// `quillo run` would (FEEDBACK28.md, Q-347; branch feedback29-fixes).
pub(crate) fn js_path_problem(f: &str, path: &str) -> Option<String> {
    let last = path.rsplit('.').next().unwrap_or("");
    if TEXT_AS_CODE.contains(&last) {
        let instead = match last {
            "setTimeout" => ": `run_after(ms, f)` runs a function once, later",
            "setInterval" => ": `every(ms, f)` runs a function again and again",
            _ => "",
        };
        return Some(format!("`{}` does not call {}: it runs text as code{}", f, path, instead));
    }
    // Normalize nested global/window aliases (`document.defaultView` too) before matching AROUND (FEEDBACK104, Q-1566).
    // `frames`, and on a page not in a frame `top`, `parent` and `opener`'s own, are `window` too
    // (FEEDBACK107.md, Q-1593; branch feedback107-109).
    let mut bare: &str = path;
    while let Some(rest) = ["window.", "globalThis.", "self.", "document.defaultView.", "frames.", "top.", "parent.", "opener."].iter().find_map(|p| bare.strip_prefix(p)) {
        bare = rest;
    }
    // `call`, `apply` and `bind` of a prototype's function (`Function.prototype.call.call`) are
    // the ones the runtime refuses, which call a function with any `this` (Q-1593).
    let segs: Vec<&str> = bare.split('.').collect();
    let around_call = segs.iter().position(|s| *s == "prototype").is_some_and(|at| segs[at + 1..].iter().any(|s| matches!(*s, "call" | "apply" | "bind")));
    if AROUND.contains(&bare) || around_call {
        return Some(format!("`{}` does not call {}: it steps around the checks on the page's functions", f, path));
    }
    None
}

fn components_of(it: &Interp, c: &Compiler) -> Vec<String> {
    let mut out: Vec<String> = c
        .globals
        .keys()
        .filter(|k| matches!(lookup(&it.globals, k), Some(Value::Func(f)) if f.def.component))
        .cloned()
        .collect();
    out.sort();
    out
}

/// The styles of the components and views a compile made (FEEDBACK8.md,
/// Q-068; branch feedback8-fixes): a page can come to show them.
fn styles_of(it: &Interp, c: &Compiler) -> Vec<String> {
    // A component of a file with a style carries the file's mark. First shown in the browser, from
    // a file nothing on the server's page came from, only this list brings the file's sheet
    // (FEEDBACK37.md, Q-457; branch feedback61).
    let of_files: HashSet<String> = scope_vars(&it.globals)
        .into_iter()
        .filter_map(|(_, v)| match v {
            Value::Func(f) if f.def.name.starts_with(crate::parser::FILE_STYLE) => {
                Some(style_id(f.def.file.as_deref(), crate::parser::FILE_STYLE))
            }
            _ => None,
        })
        .collect();
    let mut out: Vec<String> = Vec::new();
    for k in c.globals.keys() {
        let Some(Value::Func(f)) = lookup(&it.globals, k) else { continue };
        if matches!(&f.def.body, Expr::Block(ss) if ss.iter().any(|s| style_of(s).is_some())) {
            out.push(style_id(f.def.file.as_deref(), &f.def.name));
        }
        let of_file = style_id(f.def.file.as_deref(), crate::parser::FILE_STYLE);
        if f.def.component && of_files.contains(&of_file) {
            out.push(of_file);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A browser library a program uses: `client "...js" use Chart` (branch
/// js-libraries). `global` is what the script defines on the page, `src` where
/// it is, `order` its place among the program's (a script after the one it
/// builds on), `hint` what a page does ahead of it, `export` what it takes from an
/// ES module (a name, `default` or `*`), which then goes by `global` in the runtime
/// and not on the page (branch library-hints).
#[derive(Clone, Debug)]
pub struct JsLib {
    pub global: String,
    pub src: String,
    pub order: usize,
    pub hint: Option<LibHint>,
    pub export: Option<String>,
    /// Not confirmed for the file that takes it: left out of the pages (FEEDBACK83.md, Q-1300;
    /// branch feedback82-85).
    pub refused: bool,
    /// The integrity hash it was confirmed with, which the page loads it with (Q-1304).
    pub integrity: Option<String>,
}

/// The scripts of the libraries a compile's code uses, in the order the program
/// names them: a page loads them before its bundle (branch js-libraries).
fn libs_of(it: &Interp, c: &Compiler) -> Vec<String> {
    let mut libs: Vec<&JsLib> = c.globals.keys().filter_map(|k| it.js_libs.get(k)).filter(|l| l.export.is_none() && !l.refused).collect();
    libs.sort_by_key(|l| l.order);
    let mut out: Vec<String> = Vec::new();
    for l in libs {
        let src = script_src(it, &l.src);
        if !out.contains(&src) {
            out.push(src);
        }
    }
    out
}

/// Every library's script, for the whole program's bundle.
/// The page states any component of the program reads: what a page carries of them where it
/// loads the whole program's bundle (`/_quillo/quillo.js`), worked out once for the program as it
/// is loaded (FEEDBACK75.md, Q-1058; branch feedback75). None where it cannot be compiled: no
/// component of it runs then.
pub fn all_states(it: &Interp) -> Arc<Vec<String>> {
    if let Some(s) = it.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).all_states.clone() {
        return s;
    }
    let states = Arc::new(compiled(it, None).map(|(c, _)| c.states).unwrap_or_default());
    it.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).all_states = Some(states.clone());
    states
}

pub fn all_libs(it: &Interp) -> Vec<String> {
    let mut libs: Vec<&JsLib> = it.js_libs.values().filter(|l| l.export.is_none() && !l.refused).collect();
    libs.sort_by_key(|l| l.order);
    let mut out: Vec<String> = Vec::new();
    for l in libs {
        let src = script_src(it, &l.src);
        if !out.contains(&src) {
            out.push(src);
        }
    }
    out
}

/// The `<link>`s for a page's `<head>`, for those of these libraries named `with
/// preload` or `with preconnect`. No `crossorigin` for a script: the page's loader
/// makes a plain `<script>`, and a preload that differs from it is fetched twice. A
/// module is fetched with CORS: `modulepreload` is, and a connection needs saying so
/// (branch library-hints).
fn hint_links<'a>(it: &Interp, libs: impl Iterator<Item = &'a JsLib>) -> String {
    let mut libs: Vec<&JsLib> = libs.filter(|l| !l.refused).collect();
    libs.sort_by_key(|l| l.order);
    let mut out = String::new();
    for l in libs {
        let module = l.export.is_some();
        // Fetched as the page's loader fetches it, with its integrity hash (Q-1304).
        let sri = l.integrity.as_ref().map_or(String::new(), |h| format!(" integrity=\"{}\" crossorigin=\"anonymous\"", crate::interp::escape(h)));
        let link = match (l.hint, crate::ast::script_origin(&l.src)) {
            (Some(LibHint::Preload), _) if module => format!("<link rel=\"modulepreload\" href=\"{}\">", crate::interp::escape(&script_src(it, &l.src))),
            (Some(LibHint::Preload), _) => format!("<link rel=\"preload\" as=\"script\" href=\"{}\"{}>", crate::interp::escape(&script_src(it, &l.src)), sri),
            (Some(LibHint::Preconnect), Some(origin)) => {
                format!("<link rel=\"preconnect\" href=\"{}\"{}>", crate::interp::escape(origin), if module { " crossorigin" } else { "" })
            }
            _ => continue,
        };
        if !out.contains(&link) {
            out.push_str(&link);
        }
    }
    out
}

/// Every library's `<link>`s, for the whole program's bundle.
pub fn all_hints(it: &Interp) -> String {
    hint_links(it, it.js_libs.values())
}

/// A script's address as the page loads it: an address as written, a path from
/// the program's own (`/assets/leaflet.js`, under its base).
fn script_src(it: &Interp, src: &str) -> String {
    if crate::ast::is_address(src) {
        src.to_string()
    } else {
        format!("{}/{}", it.base, src.trim_start_matches("./").trim_start_matches('/'))
    }
}

/// What starts a page: `boot`, once the modules its code uses are in, so that a
/// component never runs ahead of one (branch library-hints).
fn boot_line(it: &Interp, c: &Compiler) -> String {
    // A prerender nobody follows must not run a page: `@mount`, live updates and `server
    // fn`s all start from here, so they wait until it is shown (FEEDBACK22.md, Q-178; branch
    // feedback22-fixes).
    // The document's own, past elements of the page named for them (runtime.js's `docGet`;
    // FEEDBACK51.md, Q-667, the review of slice W1; branch feedback86-89).
    let start = "const go = () => { if (docGet(\"readyState\") === \"loading\") docOn(\"DOMContentLoaded\", boot); else boot(); }; if (docGet(\"prerendering\")) docOn(\"prerenderingchange\", go, { once: true }); else go();";
    let mut mods: Vec<(&String, &JsLib)> = c.globals.keys().filter_map(|k| it.js_libs.get_key_value(k)).collect();
    mods.retain(|(_, l)| l.export.is_some() && !l.refused);
    mods.sort_by_key(|(_, l)| l.order);
    if mods.is_empty() {
        return format!("{}\n", start);
    }
    let list: Vec<String> = mods
        .iter()
        .map(|(name, l)| format!("[{}, {}, {}]", js_str(name), js_str(l.export.as_deref().unwrap_or_default()), js_str(&script_src(it, &l.src))))
        .collect();
    format!("W.imports([{}]).then(() => {{ {} }});\n", list.join(", "), start)
}

fn ty_needs_dm(ty: &Ty, dec: &mut bool, money: &mut bool) {
    for n in &ty.names {
        if n == "dec" { *dec = true; }
        if n == "money" { *dec = true; *money = true; }
    }
    if let Some(e) = &ty.elem { ty_needs_dm(e, dec, money); }
    if let Some(fs) = &ty.fields {
        for (_, t) in fs { ty_needs_dm(t, dec, money); }
    }
}

fn pat_needs_dm(p: &Pattern, dec: &mut bool, money: &mut bool) {
    match p {
        Pattern::Lit(Lit::Dec(_)) => *dec = true,
        Pattern::Type(n) => {
            if n == "dec" { *dec = true; }
            if n == "money" { *dec = true; *money = true; }
        }
        Pattern::Alt(ps) | Pattern::List(ps, _) => ps.iter().for_each(|q| pat_needs_dm(q, dec, money)),
        Pattern::As(q, _) => pat_needs_dm(q, dec, money),
        Pattern::Record(fs) => {
            let has = |k: &str| fs.iter().any(|f| f.path.len() == 1 && f.path[0] == k);
            if has("amount") && has("currency") {
                *dec = true;
                *money = true;
            }
            fs.iter().for_each(|f| pat_needs_dm(&f.pat, dec, money));
        }
        _ => {}
    }
}

/// Whether a decimal is anywhere in `v`, looked for with a list of what is left rather than a call
/// per level: a record 20,000 deep (`f812_values.rs`) ran the stack out in a debug build (found
/// by CI on 0.8.24).
fn val_has_dec(v: &Value) -> bool {
    let mut left = vec![v];
    while let Some(v) = left.pop() {
        match v {
            Value::Dec(..) => return true,
            Value::List(xs) => left.extend(xs.iter()),
            Value::Map(m) => left.extend(m.values()),
            Value::Err(e, _, _) => left.push(e),
            _ => {}
        }
    }
    false
}

fn db_slot_non_sqlite(slot: &crate::db::DbSlot) -> bool {
    match slot {
        crate::db::DbSlot::One(b) => !matches!(**b, crate::db::Backend::Sqlite(_)),
        crate::db::DbSlot::PerTenant(_) | crate::db::DbSlot::Shards(_) => true,
    }
}

fn fn_needs_dm(d: &FnDef, dec: &mut bool, money: &mut bool) {
    for p in &d.params {
        if let Some(ty) = &p.ty { ty_needs_dm(ty, dec, money); }
    }
    if let Some(ty) = &d.ret { ty_needs_dm(ty, dec, money); }
}

fn expr_needs_dm(e: &Expr, dec: &mut bool, money: &mut bool) {
    each_expr(e, &mut |x| match x {
        Expr::Lit(Lit::Dec(_)) => *dec = true,
        Expr::Ident(n, _) => {
            if n == "dec" { *dec = true; }
            if n == "money" { *dec = true; *money = true; }
        }
        Expr::Map(es) => {
            if es.iter().any(|(k, _)| k == "amount") && es.iter().any(|(k, _)| k == "currency") {
                *dec = true;
                *money = true;
            }
        }
        Expr::Lambda(d) => fn_needs_dm(d, dec, money),
        Expr::Match(_, arms, _) => {
            for a in arms { pat_needs_dm(&a.pat, dec, money); }
        }
        _ => {}
    });
}

/// Whether the program's own code names a decimal, and money.
fn ast_dec_money(it: &Interp) -> (bool, bool) {
    let (mut dec, mut money) = (false, false);
    for stmts in it.program.iter() {
        for st in stmts.iter() {
            match st {
                Stmt::Let(_, e, _) | Stmt::Assign(_, _, e, _) | Stmt::Expr(e) | Stmt::State(_, e, _) | Stmt::Return(Some(e), _) => expr_needs_dm(e, &mut dec, &mut money),
                Stmt::SetField(o, _, _, e, _) => { expr_needs_dm(o, &mut dec, &mut money); expr_needs_dm(e, &mut dec, &mut money); }
                Stmt::Fn(d) if !d.component && !d.test => { fn_needs_dm(d, &mut dec, &mut money); expr_needs_dm(&d.body, &mut dec, &mut money); }
                Stmt::Route(r) => expr_needs_dm(&r.body, &mut dec, &mut money),
                Stmt::Type(td) => ty_needs_dm(&td.ty, &mut dec, &mut money),
                Stmt::Use(..) | Stmt::Mount(..) | Stmt::Service(..) | Stmt::Return(None, _) | Stmt::Fn(_) => {}
            }
        }
    }
    (dec, money)
}

fn needs_dec_money(it: &Interp, known: &Known, program: &str) -> (bool, bool) {
    let mut money = program.contains("B.money") || program.contains("\"money\"") || program.contains("useMoney");
    let mut dec = money || program.contains("B.dec") || program.contains("W.Dec") || program.contains("B.format_number") || program.contains("\"dec\"") || program.contains("useDec");
    let (d, m) = *known.dec_money.get_or_init(|| ast_dec_money(it));
    dec |= d;
    money |= m;
    if !dec && it.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().is_some_and(db_slot_non_sqlite) {
        dec = true;
    }
    if !dec && scope_vars(&it.globals).into_iter().any(|(_, v)| val_has_dec(&v)) {
        dec = true;
    }
    if money { dec = true; }
    (dec, money)
}

fn ast_has_tag(it: &Interp, tags: &[&str]) -> bool {
    fn html_has_tag(el: &HtmlEl, tags: &[&str], found: &mut bool) {
        if *found { return; }
        if tags.contains(&el.tag.as_str()) { *found = true; return; }
        for c in &el.children {
            match c {
                HtmlChild::El(sub) => html_has_tag(sub, tags, found),
                HtmlChild::Expr(e) => expr_has_tag(e, tags, found),
            }
        }
    }
    fn expr_has_tag(e: &Expr, tags: &[&str], found: &mut bool) {
        if *found { return; }
        each_expr(e, &mut |x| {
            if let Expr::Html(el, _) = x {
                html_has_tag(el, tags, found);
            }
        });
    }
    let mut found = false;
    for stmts in it.program.iter() {
        for st in stmts.iter() {
            match st {
                Stmt::Let(_, e, _) | Stmt::Assign(_, _, e, _) | Stmt::Expr(e) | Stmt::State(_, e, _) | Stmt::Return(Some(e), _) => expr_has_tag(e, tags, &mut found),
                Stmt::SetField(o, _, _, e, _) => { expr_has_tag(o, tags, &mut found); expr_has_tag(e, tags, &mut found); }
                Stmt::Fn(d) if d.test => {}
                Stmt::Fn(d) => expr_has_tag(&d.body, tags, &mut found),
                Stmt::Route(r) => expr_has_tag(&r.body, tags, &mut found),
                Stmt::Type(_) | Stmt::Use(..) | Stmt::Mount(..) | Stmt::Service(..) | Stmt::Return(None, _) => {}
            }
            if found { return true; }
        }
    }
    found
}

const SELECT_TAGS: &[&str] = &["select", "option", "optgroup"];
const MARKED_TAGS: &[&str] = &["table", "thead", "tbody", "tfoot", "tr", "colgroup", "select", "datalist", "optgroup", "svg"];

fn push_feature_inits(it: &Interp, known: &Known, program: &mut String, uses_json_attr: bool, all_dom: bool) {
    let (dec, money) = needs_dec_money(it, known, program);
    if money { program.push_str("useMoney();\n"); }
    if dec { program.push_str("useDec();\n"); }
    if it.routes.iter().any(|r| r.offline) || program.contains("B.ask") || program.contains("B.notify") {
        program.push_str("useSw();\n");
    }
    if all_dom || program.contains("W.t(") || program.contains("W.frag") || program.contains("W.c(") || program.contains("W.view(") || program.contains("W.Html") || program.contains("B.html") || program.contains("\"children\"") {
        program.push_str("useHtml();\n");
    }
    if all_dom || program.contains("W.component(") || program.contains("W.c(") || program.contains("W.view(") || program.contains("W.live(") || program.contains("W.gs(") || program.contains("W.each(") || program.contains("W.klist(") || program.contains("W.choose(") {
        program.push_str("useInst();\n");
    }
    if all_dom || program.contains("W.live") { program.push_str("useLive();\n"); }
    if all_dom || program.contains("\"style\"") || program.contains("W.spread") || program.contains("W.csst") || program.contains("B.css") || program.contains("W.Html") || program.contains("B.html") {
        program.push_str("useStyle();\n");
    }
    if all_dom || program.contains("[\"select\"") || program.contains("[\"option\"") || program.contains("[\"optgroup\"") || program.contains("W.Html") || program.contains("B.html") || *known.select_tags.get_or_init(|| ast_has_tag(it, SELECT_TAGS)) {
        program.push_str("useSelect();\n");
    }
    if all_dom || program.contains("[\"table\"") || program.contains("[\"thead\"") || program.contains("[\"tbody\"") || program.contains("[\"tfoot\"") || program.contains("[\"tr\"") || program.contains("[\"colgroup\"") || program.contains("[\"select\"") || program.contains("[\"datalist\"") || program.contains("[\"optgroup\"") || program.contains("[\"svg\"") || *known.marked_tags.get_or_init(|| ast_has_tag(it, MARKED_TAGS)) {
        program.push_str("useMarked();\n");
    }
    if all_dom || program.contains("\"children\"") || program.contains("W.Html") || program.contains("B.html") {
        program.push_str("useRawHtml();\n");
    }
    if all_dom || uses_json_attr || program.contains("W.spread") {
        program.push_str("useJsonAttr();\n");
    }
}

/// The compiled program as one script: `BASE` (when `with_base`), the
/// markup blocks, the definitions, the `server fn` stubs, and the boot.
fn program_text(it: &Interp, c: &Compiler, boots: bool, with_base: bool) -> String {
    let mut program = String::new();
    if with_base && !it.base.is_empty() {
        let _ = writeln!(program, "BASE = {};", js_str(&it.base));
    }
    if with_base && boots {
        program.push_str(&version_line());
    }
    for b in &c.blocks {
        program.push_str(b);
        program.push('\n');
    }
    for d in c.defs.iter().chain(c.view_defs.iter()) {
        program.push_str(d);
        program.push('\n');
    }
    if !it.server_fns.is_empty() {
        program.push_str("const server = {};\n");
        // Not one `for` services only: no page calls it (FEEDBACK51.md, Q-641; branch
        // feedback51-fixes).
        for name in it.server_fns.iter().filter(|n| !it.fn_callers.contains_key(n.as_str())) {
            let idem = matches!(lookup(&it.globals, name), Some(Value::Func(c)) if crate::idempotency::used_by(&it.globals, &c.def));
            let _ = writeln!(program, "server[{}] = W.server({}{});", js_str(name), js_str(name), if idem { ", true" } else { "" });
        }
        program.push_str("window.quillo = { server, components: C, rpc };\n");
    }
    if it.site.in_place {
        program.push_str(IN_PLACE_LINE);
    }
    push_feature_inits(it, &c.known, &mut program, c.uses_json_attr, false);
    if boots {
        program.push_str(&boot_line(it, c));
    }
    program
}

/// What starts moves in place, for a program that says `moves_in_place()`; the runtime's code for
/// them goes only with it (FEEDBACK84.md, Q-1323; branch feedback82-85).
const IN_PLACE_LINE: &str = "W.inPlace();\n";

/// A page's bundle: the components it was rendered with, every component
/// they show (all of which it can come to show without loading more), and
/// what they use. Two pages with the same components get the same bundle,
/// whichever of them each rendered (FEEDBACK7.md, Q-062; branch
/// feedback7-fixes). With the program's runtime file, the bundle is the
/// program's code alone, which takes the runtime from it (Q-064).
pub fn bundle_for(it: &Interp, roots: &[String], rt: Option<&RuntimeFile>) -> Result<PageBundle, QuilloError> {
    bundle_for_states(it, roots, rt).map(|(b, _)| b)
}

/// `bundle_for`, and the page states its code reads (see `Compiler::states`; FEEDBACK75.md, Q-1058).
pub fn bundle_for_states(it: &Interp, roots: &[String], rt: Option<&RuntimeFile>) -> Result<(PageBundle, Arc<Vec<String>>), QuilloError> {
    bundle_for_states_with_chunks(it, roots, rt).map(|(b, s, _, _)| (b, s))
}

pub(crate) fn bundle_for_states_with_chunks(
    it: &Interp,
    roots: &[String],
    rt: Option<&RuntimeFile>,
) -> Result<(PageBundle, Arc<Vec<String>>, Vec<(String, Arc<String>)>, String), QuilloError> {
    let mut c = compiled(it, Some(roots))?;
    let set = components_of(it, &c.0);
    let mut sorted_roots = roots.to_vec();
    sorted_roots.sort();
    sorted_roots.dedup();
    let mut chunks = Vec::new();
    let mut chunk_parts: Vec<String> = Vec::new();
    let mut lazy_map = HashMap::new();
    if set != sorted_roots {
        if let Some(rt_file) = rt.filter(|_| !c.0.dev) {
            for d in set.iter().filter(|n| !sorted_roots.contains(n)) {
                if let Ok((dc, _)) = compiled(it, Some(std::slice::from_ref(d))) {
                    let sub = components_of(it, &dc);
                    if !sub.iter().any(|x| sorted_roots.contains(x)) {
                        let chunk_prog = program_text(it, &dc, false, false);
                        let own_bytes: usize = dc.blocks.iter().map(|s| s.len()).sum::<usize>() + dc.defs.last().map_or(0, |s| s.len());
                        if own_bytes >= 2048 {
                            if let Some((esm, needed_parts)) = rt_file.wrap_with_parts(&chunk_prog, true) {
                                let hash = hash_text(&esm);
                                lazy_map.insert(d.clone(), format!("{}/_quillo/c/{}.js", it.base, hash));
                                chunks.push((hash, Arc::new(esm)));
                                for p in needed_parts {
                                    if !chunk_parts.contains(&p) {
                                        chunk_parts.push(p);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        c = compiled_with(it, Some(&set), &lazy_map)?;
    }
    let (full, boots) = c;
    let lazy_key = if lazy_map.is_empty() {
        String::new()
    } else {
        let mut names: Vec<&str> = lazy_map.keys().map(String::as_str).collect();
        names.sort();
        names.join(",")
    };
    let merge_parts = |mut base: Vec<String>| -> Vec<String> {
        for p in &chunk_parts {
            if !base.contains(p) {
                base.push(p.clone());
            }
        }
        base
    };
    // Keep `<head>` styles, libs, hints, translation keys and page states from the full set even when
    // deferred subcomponents load lazily in chunks.
    let (meta_c, _) = if lazy_map.is_empty() { (full, boots) } else {
        let m = compiled(it, Some(&set))?;
        let styles = styles_of(it, &m.0);
        let libs = libs_of(it, &m.0);
        let hints = hint_links(it, m.0.globals.keys().filter_map(|k| it.js_libs.get(k)));
        let t_keys = m.0.t_keys.clone().map(Arc::new);
        let states = Arc::new(m.0.states.clone());
        if let Some(rt) = rt {
            if let Some((js, rt_parts)) = rt.wrap_with_parts(&program_text(it, &full, boots, false), false) {
                return Ok((PageBundle { js, set, split: true, rt_parts: merge_parts(rt_parts), styles, libs, hints, t_keys }, states, chunks, lazy_key));
            }
        }
        // A bundle with its own runtime holds every component: compiled as it was with the later
        // ones in files of their own (`full`), it named files nothing had kept, and each answered
        // 404 (FEEDBACK138.md, Q-2265, GitHub issue 24; branch feedback136).
        return Ok((PageBundle { js: assemble("(function () {", &program_text(it, &m.0, m.1, true), "})();"), set, split: false, rt_parts: Vec::new(), styles, libs, hints, t_keys }, states, Vec::new(), String::new()));
    };
    let (c, boots) = (meta_c, boots);
    let styles = styles_of(it, &c);
    let libs = libs_of(it, &c);
    let hints = hint_links(it, c.globals.keys().filter_map(|k| it.js_libs.get(k)));
    let t_keys = c.t_keys.clone().map(Arc::new);
    let states = Arc::new(c.states.clone());
    if c.dev {
        return Ok((PageBundle { js: dev::bundle(it, &c, boots), set, split: false, rt_parts: Vec::new(), styles, libs, hints, t_keys }, states, Vec::new(), String::new()));
    }
    if let Some(rt) = rt {
        if let Some((js, rt_parts)) = rt.wrap_with_parts(&program_text(it, &c, boots, false), false) {
            return Ok((PageBundle { js, set, split: true, rt_parts: merge_parts(rt_parts), styles, libs, hints, t_keys }, states, chunks, lazy_key));
        }
    }
    Ok((PageBundle { js: assemble("(function () {", &program_text(it, &c, boots, true), "})();"), set, split: false, rt_parts: Vec::new(), styles, libs, hints, t_keys }, states, Vec::new(), String::new()))
}

pub struct PageBundle {
    pub js: String,
    /// The components it holds, sorted: its key.
    pub set: Vec<String>,
    /// It takes the runtime from the runtime file.
    pub split: bool,
    /// Optional feature part hashes under `/_quillo/r/<hash>.js` required after the core runtime.
    pub rt_parts: Vec<String>,
    /// The styles of the components and views it holds.
    pub styles: Vec<String>,
    /// The scripts of the libraries its code uses, loaded before it.
    pub libs: Vec<String>,
    /// The `<link>`s of those named `with preload` or `with preconnect`.
    pub hints: String,
    /// The translation keys its code can ask for (see `Compiler::t_keys`).
    pub t_keys: Option<Arc<Vec<String>>>,
}

/// A page's bundle as the page names it.
#[derive(Clone)]
pub struct PageRef {
    pub hash: String,
    /// It takes the runtime from the runtime file.
    pub split: bool,
    pub rt_parts: Vec<String>,
    pub styles: Vec<String>,
    pub libs: Vec<String>,
    pub hints: String,
    pub t_keys: Option<Arc<Vec<String>>>,
    /// The page states its code reads: the only ones the page carries (FEEDBACK75.md, Q-1058).
    pub states: Arc<Vec<String>>,
}

/// Feature part loaded on demand alongside Core (`/_quillo/r/<hash>.js`, Q-1531).
#[derive(Clone)]
pub struct RuntimePart {
    pub hash: String,
    pub js: Arc<String>,
    pub(crate) units: Vec<bool>,
}

/// The runtime as a file of its own, `/_quillo/r/<hash>.js`, which every
/// page's bundle shares, so the browser downloads it once rather than once
/// for each set of components (FEEDBACK7.md, Q-064; branch feedback7-fixes).
/// It holds what the whole program uses, and hands the bundles the names
/// they take from it as `window[Symbol.for("quillo")].rt`; inside its function, they do
/// not meet the page's own scripts' names.
pub struct RuntimeFile {
    pub hash: String,
    pub js: Arc<String>,
    /// The code only a failure runs, a file of its own fetched the first time a draw fails: its
    /// hash and its code (see `recovery_file`).
    pub rec: Option<(String, Arc<String>)>,
    /// The developer tools bridge, fetched only when `<html data-quillo-devtools="1">` is set.
    pub tools: Option<(String, Arc<String>)>,
    pub(crate) parts: Vec<RuntimePart>,
    keep: Vec<bool>,
    exported: HashSet<String>,
}

/// The program's runtime file, or none in development (whose bundles load
/// the runtime as it is written).
pub fn runtime_file(it: &Interp) -> Result<Option<RuntimeFile>, QuilloError> {
    let (c, boots) = compiled(it, None)?;
    Ok((!c.dev).then(|| runtime_from(it, &c, boots)))
}

const FEATURE_PACK_FLOOR: usize = 4096;
const FEATURE_PACKS: &[&[&str]] = &[
    &["useDec", "useMoney", "B.dec", "B.money", "W.Dec", "B.format_number"],
    &["useLive", "useSw", "B.ask", "B.notify", "W.live"],
    &["useMarked", "B.markdown", "B.highlight", "useSelect", "useRawHtml", "B.html", "W.Html"],
];

fn with_core_bindings(rt: &Runtime, core: &[bool], slice_units: &[bool]) -> String {
    let members: Vec<usize> = (0..rt.units.len()).filter(|&i| slice_units[i]).collect();
    let mut used: Vec<&'static str> = Vec::new();
    for &i in &members {
        used.extend_from_slice(&rt.refs[i]);
    }
    used.sort_unstable();
    used.dedup();
    let mut with = Vec::new();
    for &n in &used {
        let Some(&i) = rt.by_name.get(n) else { continue };
        if !core[i] {
            continue;
        }
        if rt.units[i].1.starts_with("let ") {
            if members.iter().any(|&k| rt.writes[k].contains(&n)) {
                with.push(format!("get {n}() {{ return {n}; }}, set {n}(v) {{ {n} = v; }}"));
            } else {
                with.push(format!("get {n}() {{ return {n}; }}"));
            }
        } else {
            with.push(n.to_string());
        }
    }
    with.join(", ")
}

fn reach_filtered(rt: &Runtime, main: &[bool], mut todo: Vec<usize>) -> Vec<bool> {
    let mut seen = vec![false; rt.units.len()];
    while let Some(i) = todo.pop() {
        if i >= rt.units.len() || !main[i] || seen[i] {
            continue;
        }
        seen[i] = true;
        todo.extend_from_slice(&rt.deps[i]);
    }
    seen
}

fn runtime_from(it: &Interp, c: &Compiler, boots: bool) -> RuntimeFile {
    let program = program_text(it, c, boots, false);
    let rt = runtime_units();
    // `QW`, which the file hands the bundles the runtime by. What the file holds (`main`): all but
    // the code only a failure runs (FEEDBACK88.md, Q-1380, the user's decision in the thirteenth
    // review of slice C; branch feedback86-89), and the developer tools bridge. Under Quillo's
    // worker (`offline` routes), the page has the failure code's file kept (`recKeep`).
    let offline = it.routes.iter().any(|r| r.offline);
    let multi = scope_vars(&it.globals).iter().filter(|(_, v)| matches!(v, Value::Func(f) if f.def.component)).count() >= 2;
    let seed = format!("{}\nQW{}", program, if multi { " W.lazy" } else { "" });
    let (keep, keep_tools, main) = shake_split(rt, &seed, if offline { "recKeep" } else { "" });
    let wanted: HashSet<String> = names_in(&seed).into_iter().collect();
    let mut exported: Vec<String> = rt
        .by_name
        .iter()
        .filter(|(n, &i)| main[i] && !n.contains('.') && wanted.contains(**n))
        .map(|(n, _)| n.to_string())
        .collect();
    exported.sort();
    // Partition `main` into Core + up to 3 optional feature packs >= 4 KB each (skip under coverage).
    let (core_keep, parts) = if covering() {
        (main.clone(), Vec::new())
    } else {
        let pack_entries: Vec<Vec<usize>> = FEATURE_PACKS
            .iter()
            .map(|names| names.iter().filter_map(|n| rt.by_name.get(n).copied()).filter(|&i| main[i]).collect())
            .collect();
        let all_entry: HashSet<usize> = pack_entries.iter().flatten().copied().collect();
        let mut core_roots: Vec<usize> = rt.pre_deps.clone();
        for n in names_in(&seed) {
            if let Some(&i) = rt.by_name.get(n.as_str()) {
                if main[i] && !all_entry.contains(&i) {
                    core_roots.push(i);
                }
            }
        }
        if offline {
            if let Some(&i) = rt.by_name.get("recKeep") {
                if main[i] && !all_entry.contains(&i) {
                    core_roots.push(i);
                }
            }
        }
        // What this file's own lines below set is declared here, also where only a pack reads it
        // (FEEDBACK134.md, Q-2191; branch long-timers).
        core_roots.extend(["RecAt", "ToolsAt", "BASE", "VERSION"].iter().filter_map(|n| rt.by_name.get(n).copied()).filter(|&i| main[i]));
        for i in 0..rt.units.len() {
            if !main[i] && (keep[i] || keep_tools[i]) {
                core_roots.extend_from_slice(&rt.deps[i]);
            }
        }
        let mut core_mask = reach_filtered(rt, &main, core_roots);
        let pack_reaches: Vec<Vec<bool>> = pack_entries
            .iter()
            .map(|seeds| reach_filtered(rt, &main, seeds.clone()))
            .collect();
        let mut candidate_units = vec![vec![false; rt.units.len()]; FEATURE_PACKS.len()];
        for i in 0..rt.units.len() {
            if !main[i] || core_mask[i] {
                continue;
            }
            let owners: Vec<usize> = (0..FEATURE_PACKS.len()).filter(|&k| pack_reaches[k][i]).collect();
            if owners.len() == 1 {
                candidate_units[owners[0]][i] = true;
            } else {
                core_mask[i] = true;
            }
        }
        let dev = DEV.load(std::sync::atomic::Ordering::Relaxed);
        let mut active_parts: Vec<RuntimePart> = Vec::new();
        for units in candidate_units {
            if !units.iter().any(|&u| u) {
                continue;
            }
            let mut body = String::from("(function () {\nwith (window[Symbol.for(\"quillo\")].p()) return (function () {\n");
            if dev || rt.min_units.is_empty() {
                for (i, (_, text)) in rt.units.iter().enumerate() {
                    if units[i] {
                        compact_js(text, &mut body);
                    }
                }
            } else {
                for (i, &min) in rt.min_units.iter().enumerate() {
                    if units[i] {
                        body.push_str(min);
                    }
                }
            }
            let part_exp: Vec<&str> = exported
                .iter()
                .map(String::as_str)
                .filter(|n| rt.by_name.get(n).is_some_and(|&i| units[i]))
                .collect();
            if !part_exp.is_empty() {
                let _ = writeln!(body, "Object.assign(window[Symbol.for(\"quillo\")].rt, {{ {} }});", part_exp.join(", "));
            }
            body.push_str("})();\n})();\n");
            if body.len() >= FEATURE_PACK_FLOOR {
                active_parts.push(RuntimePart {
                    hash: hash_text(&body),
                    js: Arc::new(body),
                    units,
                });
            } else {
                for (i, u) in units.into_iter().enumerate() {
                    if u {
                        core_mask[i] = true;
                    }
                }
            }
        }
        (core_mask, active_parts)
    };

    let mut js = String::from("(function () {\n");
    runtime_into(rt, &core_keep, &mut js);
    if !it.base.is_empty() && rt.by_name.get("BASE").is_some_and(|&i| core_keep[i]) {
        let _ = writeln!(js, "BASE = {};", js_str(&it.base));
    }
    if rt.by_name.get("VERSION").is_some_and(|&i| core_keep[i]) {
        js.push_str(&version_line());
    }
    let rec = recovery_file(rt, &keep, &main, &core_keep);
    if let Some((hash, _, with)) = &rec {
        let _ = writeln!(js, "RecAt = {}; RecWith = () => ({{ {} }});{}", js_str(&format!("{}/_quillo/r/{}.js", it.base, hash)), with, if offline { " recKeep();" } else { "" });
    }
    let tools = devtools_file(rt, &keep_tools, &main, &core_keep);
    if let Some((hash, _, with)) = &tools {
        let _ = writeln!(js, "ToolsAt = {}; ToolsWith = () => ({{ {} }});", js_str(&format!("{}/_quillo/d/{}.js", it.base, hash)), with);
    }
    if !parts.is_empty() {
        let mut union_parts = vec![false; rt.units.len()];
        for p in &parts {
            for (i, &u) in p.units.iter().enumerate() {
                if u {
                    union_parts[i] = true;
                }
            }
        }
        let with_parts = with_core_bindings(rt, &core_keep, &union_parts);
        let _ = writeln!(js, "QW.p = () => ({{ {} }});", with_parts);
    }
    let core_exported: Vec<&str> = exported
        .iter()
        .map(String::as_str)
        .filter(|n| rt.by_name.get(n).is_some_and(|&i| core_keep[i]))
        .collect();
    let _ = writeln!(js, "QW.rt = {{ {} }};", core_exported.join(", "));
    js.push_str("})();\n");
    let hash = hash_text(&js);
    RuntimeFile {
        hash,
        js: Arc::new(js),
        rec: rec.map(|(h, js, _)| (h, Arc::new(js))),
        tools: tools.map(|(h, js, _)| (h, Arc::new(js))),
        parts,
        keep,
        exported: exported.into_iter().collect(),
    }
}

fn expand_lazy(rt: &Runtime, main: &[bool], root: Option<usize>) -> Vec<bool> {
    let mut keep = main.to_vec();
    if let Some(l) = root {
        keep[l] = true;
        let mut todo: Vec<usize> = rt.deps[l].clone();
        while let Some(i) = todo.pop() {
            if !keep[i] {
                keep[i] = true;
                todo.extend_from_slice(&rt.deps[i]);
            }
        }
    }
    keep
}

/// `shake`'s split sets for a runtime file in one walk, each unit's AST deps read once: `main`,
/// all but what only `LAZY` (failure recovery) or `TOOLS_MOD` (devtools bridge) reaches; `extra`,
/// a name the file's own line uses when there is failure code.
fn shake_split(rt: &Runtime, program: &str, extra: &str) -> (Vec<bool>, Vec<bool>, Vec<bool>) {
    let mut main = vec![false; rt.units.len()];
    let lazy = rt.by_name.get("LAZY").copied();
    let tools = rt.by_name.get("TOOLS_MOD").copied();
    let mut todo: Vec<usize> = rt.pre_deps.clone();
    todo.extend(names_in(program).into_iter().filter_map(|n| rt.by_name.get(n.as_str()).copied()));
    let (mut reached_lazy, mut reached_tools, mut added) = (false, false, false);
    loop {
        while let Some(i) = todo.pop() {
            if Some(i) == lazy {
                reached_lazy = true;
            } else if Some(i) == tools {
                reached_tools = true;
            } else if !main[i] {
                main[i] = true;
                todo.extend_from_slice(&rt.deps[i]);
            }
        }
        if reached_lazy && !added && !extra.is_empty() {
            added = true;
            if let Some(&i) = rt.by_name.get(extra) {
                todo.push(i);
                continue;
            }
        }
        break;
    }
    let keep = expand_lazy(rt, &main, reached_lazy.then_some(lazy).flatten());
    let keep_tools = expand_lazy(rt, &main, reached_tools.then_some(tools).flatten());
    (keep, keep_tools, main)
}

fn recovery_file(rt: &Runtime, keep: &[bool], main: &[bool], core: &[bool]) -> Option<(String, String, String)> {
    lazy_module(rt, keep, main, core, 'f', "recover", "LAZY")
}

fn devtools_file(rt: &Runtime, keep: &[bool], main: &[bool], core: &[bool]) -> Option<(String, String, String)> {
    lazy_module(rt, keep, main, core, 'd', "tools", "TOOLS_MOD")
}

/// Code loaded on demand (`recover` on first draw failure, `tools` for devtools): what the program
/// needs (`keep`) that the page's runtime (`main`: its file, `core`, and the packs) does not hold,
/// what it reads of `core` bound via `with`. A pack's code was taken for failure code, as it is not
/// in `core`: a program whose components had a pack (`notify`, decimals, `highlight`) and no failure
/// code was given an address for it, `RecAt = ...`, which nothing in its runtime declares, and no
/// component of its pages started (FEEDBACK134.md, Q-2191; branch long-timers).
fn lazy_module(rt: &Runtime, keep: &[bool], main: &[bool], core: &[bool], prefix: char, hook: &str, ret: &str) -> Option<(String, String, String)> {
    let lazy: Vec<usize> = (0..rt.units.len()).filter(|&i| keep[i] && !main[i]).collect();
    if lazy.is_empty() {
        return None;
    }
    // Not strict: its code reads the runtime's names through `with`.
    let mut js = format!("(function () {{\nwindow[Symbol.for(\"quillo\")].{}(function (R) {{\nwith (R) return (function () {{\n", hook);
    let cover = covering();
    let dev = DEV.load(std::sync::atomic::Ordering::Relaxed);
    let mut used: Vec<&'static str> = Vec::new();
    for &i in &lazy {
        let text = &rt.units[i].1;
        if cover {
            let _ = write!(js, "//@rt {}\n{}", rt.starts[i], text);
        } else if dev || rt.min_units.is_empty() {
            compact_js(text, &mut js);
        } else {
            js.push_str(rt.min_units[i]);
        }
        used.extend_from_slice(&rt.refs[i]);
    }
    if cover {
        js.push_str("//@rt end\n");
    }
    if hook == "tools" {
        js.push_str(&version_line());
    }
    let _ = writeln!(js, "return {};\n}})();\n}});\n}})();", ret);
    used.sort_unstable();
    used.dedup();
    let mut with = Vec::new();
    for &n in &used {
        let Some(&i) = rt.by_name.get(n) else { continue };
        if !core[i] {
            continue;
        }
        if rt.units[i].1.starts_with("let ") {
            // A setter only for one its code assigns.
            if lazy.iter().any(|&k| rt.writes[k].contains(&n)) {
                with.push(format!("get {n}() {{ return {n}; }}, set {n}(v) {{ {n} = v; }}"));
            } else {
                with.push(format!("get {n}() {{ return {n}; }}"));
            }
        } else {
            with.push(n.to_string());
        }
    }
    // Seventeen digits, where a runtime file's have sixteen: one from before a reload is told apart.
    Some((format!("{}{}", prefix, hash_text(&js)), js, with.join(", ")))
}

impl RuntimeFile {
    pub(crate) fn exported_sorted(&self) -> Vec<String> {
        let mut out: Vec<String> = self.exported.iter().cloned().collect();
        out.sort();
        out
    }

    pub(crate) fn keep_slice(&self) -> &[bool] {
        &self.keep
    }

    pub(crate) fn from_cached(
        hash: String,
        js: Arc<String>,
        rec: Option<(String, Arc<String>)>,
        tools: Option<(String, Arc<String>)>,
        parts: Vec<RuntimePart>,
        keep: Vec<bool>,
        exported: Vec<String>,
    ) -> Self {
        RuntimeFile {
            hash,
            js,
            rec,
            tools,
            parts,
            keep,
            exported: exported.into_iter().collect(),
        }
    }

    pub(crate) fn part_js(&self, hash: &str) -> Option<Arc<String>> {
        self.parts.iter().find(|p| p.hash == hash).map(|p| p.js.clone())
    }

    /// A page's program as a bundle that takes the runtime from this file,
    /// or none if it needs something the file does not have (it then
    /// carries its own runtime).
    #[allow(dead_code)]
    fn wrap(&self, program: &str) -> Option<String> {
        self.wrap_with_parts(program, false).map(|(js, _)| js)
    }

    #[allow(dead_code)]
    fn wrap_esm(&self, program: &str) -> Option<String> {
        self.wrap_with_parts(program, true).map(|(js, _)| js)
    }

    fn wrap_with_parts(&self, program: &str, esm: bool) -> Option<(String, Vec<String>)> {
        let rt = runtime_units();
        let need = shake_except(rt, program, rt.by_name.get("TOOLS_MOD").copied());
        if need.iter().zip(&self.keep).any(|(n, k)| *n && !*k) {
            return None;
        }
        // The program's own top-level names are its own.
        let declared: HashSet<String> = program
            .lines()
            .filter_map(|l| ["const ", "let ", "function ", "class ", "async function "].iter().find_map(|p| l.strip_prefix(p)))
            .map(|r| r.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect())
            .collect();
        let mut used: Vec<String> = names_in(program)
            .into_iter()
            .filter(|n| !n.contains('.') && rt.by_name.contains_key(n.as_str()) && !declared.contains(n))
            .collect();
        used.sort();
        used.dedup();
        // A name it does not have, or one the program assigns (which a copy
        // would not pass on), and the bundle carries its own runtime. Only a variable of the
        // runtime can be meant: its functions and constants are assigned by no one, and a `order =`
        // in the program is a name of its own, a parameter with its default. `view Head(order =
        // null)` made its page carry 75 KB it shares with the others (FEEDBACK138.md, Q-2266;
        // branch feedback136).
        let variable = |n: &str| rt.by_name.get(n).is_some_and(|&i| rt.units[i].1.starts_with("let "));
        if used.iter().any(|n| !self.exported.contains(n) || (variable(n) && assigns(program, n))) {
            return None;
        }
        let rt_parts: Vec<String> = self
            .parts
            .iter()
            .filter(|p| need.iter().zip(&p.units).any(|(n, u)| *n && *u))
            .map(|p| p.hash.clone())
            .collect();
        let head = if esm {
            format!("export default function ($rt) {{\n\"use strict\";\nconst {{ {} }} = $rt;\n", used.join(", "))
        } else {
            format!("(function ($rt) {{\n\"use strict\";\nconst {{ {} }} = $rt;\n", used.join(", "))
        };
        let mut out = head;
        compact_js(program, &mut out);
        out.push_str(if esm { "}\n" } else { "})(window[Symbol.for(\"quillo\")].rt);\n" });
        Some((out, rt_parts))
    }
}

/// Whether `js` assigns to the variable `name` (`name = `, `name += `...).
fn assigns(js: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    js.match_indices(name).any(|(i, _)| {
        let before = js[..i].chars().next_back();
        if before.map_or(false, |c| ident(c) || c == '.') {
            return false;
        }
        let rest = &js[i + name.len()..];
        if rest.chars().next().map_or(false, ident) {
            return false;
        }
        // `=`, `+=`, `??=`..., not `==`, `=>`, `<=`, `!=`.
        let op = rest.trim_start().trim_start_matches(|c| "+-*/%&|^?".contains(c));
        op.starts_with('=') && !op.starts_with("==") && !op.starts_with("=>")
    })
}

pub fn hash_text(js: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    js.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// What the instances of one program (`--instances N`) share of its browser code
/// (FEEDBACK130.md, Q-2131 and Q-2135; branch feedback123-130).
///
/// Each instance loaded the program alone and compiled the whole of its browser code again,
/// the same code from the same files (1.5 s of the site's 2.4 s load, four times over), and
/// each knew only the page bundles and sheets it had made itself: a page's
/// `/_quillo/b/HASH.js` that reached another instance was answered with the whole program's
/// bundle, uncached (measured with four instances: 9 answers of 12 were 15.7 MB in place of
/// 46.8 KB).
///
/// `built` is the first instance's whole bundle, runtime file and the bundles a build kept
/// (`.quillo/client`), for the instances after it whose files are the same. What is baked into
/// the whole bundle of a program's top-level values is then the first instance's; a page's own
/// bundle is still made by the instance that rendered it, with its values. `instances` is each
/// instance's bundles and sheets, asked for a name the instance a request reached has none by:
/// only then, so a request that was answered before is answered as before, at the cost it had.
/// A program it mounts has a pool of its own (`mounted`), by the path it is served under.
#[derive(Default)]
pub struct Pool {
    built: std::sync::Mutex<Option<Built>>,
    instances: std::sync::Mutex<Vec<Instance>>,
    mounted: std::sync::Mutex<HashMap<String, Arc<Pool>>>,
}

/// An instance (by its lock, which a reload keeps), and the bundles and sheets of the program
/// as it last loaded it.
type Instance = (usize, Arc<std::sync::Mutex<Bundles>>, Arc<std::sync::Mutex<crate::styles::Styles>>);

/// One instance's build: the hash of the files it is of, the whole bundle, and what its
/// `Bundles` held when it was made.
struct Built {
    source: String,
    js: Arc<String>,
    runtime: Option<Arc<RuntimeFile>>,
    all_states: Option<Arc<Vec<String>>>,
    by_roots: HashMap<String, String>,
    by_set: HashMap<String, Made>,
    chunks: HashMap<String, Arc<String>>,
    tick: u64,
}

impl Pool {
    /// The first instance's build, for a program whose files hash to `source` as its did.
    pub(crate) fn built(&self, source: &str) -> Option<(Arc<String>, Bundles)> {
        let built = self.built.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let b = built.as_ref().filter(|b| b.source == source)?;
        // Counted as the instance's own, as the ones it makes are (`Drop for Bundles`).
        crate::metrics::BUNDLES.fetch_add(b.by_set.len() as i64, std::sync::atomic::Ordering::Relaxed);
        let bundles = Bundles {
            runtime: b.runtime.clone(),
            all_states: b.all_states.clone(),
            by_roots: b.by_roots.clone(),
            by_set: b.by_set.clone(),
            chunks: b.chunks.clone(),
            tick: b.tick,
        };
        Some((b.js.clone(), bundles))
    }

    /// Keeps a build for the instances to come: the first one's, and after a reload
    /// (`--reload`) the first one's of the files as they are now.
    pub(crate) fn keep_built(&self, source: String, js: Arc<String>, bundles: &Bundles) {
        let mut built = self.built.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if built.as_ref().is_none_or(|b| b.source != source) {
            *built = Some(Built {
                source,
                js,
                runtime: bundles.runtime.clone(),
                all_states: bundles.all_states.clone(),
                by_roots: bundles.by_roots.clone(),
                by_set: bundles.by_set.clone(),
                chunks: bundles.chunks.clone(),
                tick: bundles.tick,
            });
        }
    }

    /// An instance's bundles and sheets, once it has them, for the others to ask: in place of
    /// the ones it had before a reload, which go with the program they were of.
    pub(crate) fn join(&self, instance: usize, bundles: &Arc<std::sync::Mutex<Bundles>>, styles: &Arc<std::sync::Mutex<crate::styles::Styles>>) {
        let mut all = self.instances.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        all.retain(|(of, ..)| *of != instance);
        all.push((instance, bundles.clone(), styles.clone()));
    }

    /// The pool of the program mounted under `base`, the same one for each instance.
    pub(crate) fn mounted(&self, base: &str) -> Arc<Pool> {
        self.mounted.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(base.to_string()).or_default().clone()
    }

    /// What the first instance that has it gives. One instance's lock at a time, and none of the
    /// caller's held: two instances asking each other never wait on each other.
    fn first<T>(&self, of: impl Fn(&Instance) -> Option<T>) -> Option<T> {
        let all = self.instances.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        all.iter().find_map(of)
    }

    /// A page's bundle by its hash, from whichever instance made it.
    pub(crate) fn bundle(&self, hash: &str) -> Option<Arc<String>> {
        self.first(|(_, b, _)| b.lock().unwrap_or_else(std::sync::PoisonError::into_inner).by_hash(hash))
    }

    pub(crate) fn chunk(&self, hash: &str) -> Option<Arc<String>> {
        self.first(|(_, b, _)| b.lock().unwrap_or_else(std::sync::PoisonError::into_inner).chunk_by_hash(hash))
    }

    pub(crate) fn sheet(&self, hash: &str) -> Option<Arc<String>> {
        self.first(|(_, _, s)| s.lock().unwrap_or_else(std::sync::PoisonError::into_inner).by_hash(hash))
    }
}

/// The bundles made for pages, by the set of components they hold, and the
/// runtime file they share. At most `KEPT` sets are kept, the one used
/// longest ago going first: a page that names a bundle no longer kept is
/// sent the whole program's, and one asked for again is made again
/// (FEEDBACK7.md, Q-063; branch feedback7-fixes).
#[derive(Default)]
pub struct Bundles {
    pub runtime: Option<Arc<RuntimeFile>>,
    /// The page states any component of the program reads, once worked out (`all_states`).
    all_states: Option<Arc<Vec<String>>>,
    /// The components a page rendered, sorted and joined, to its set's key.
    by_roots: HashMap<String, String>,
    by_set: HashMap<String, Made>,
    chunks: HashMap<String, Arc<String>>,
    tick: u64,
}

#[derive(Clone)]
struct Made {
    page: PageRef,
    js: Arc<String>,
    used: u64,
}

pub const KEPT: usize = 256;

impl Bundles {
    pub fn hash_for_roots(&mut self, roots: &str) -> Option<PageRef> {
        let set = self.by_roots.get(roots)?.clone();
        self.tick += 1;
        let m = self.by_set.get_mut(&set)?;
        m.used = self.tick;
        Some(m.page.clone())
    }

    pub fn keep(&mut self, roots: String, b: PageBundle) -> PageRef {
        self.keep_with(roots, b, Arc::default())
    }

    /// `keep`, with the page states the bundle's code reads (FEEDBACK75.md, Q-1058).
    pub fn keep_with(&mut self, roots: String, b: PageBundle, states: Arc<Vec<String>>) -> PageRef {
        self.keep_with_chunks(roots, b, states, Vec::new(), "")
    }

    pub(crate) fn keep_with_chunks(&mut self, roots: String, b: PageBundle, states: Arc<Vec<String>>, chunks: Vec<(String, Arc<String>)>, lazy_key: &str) -> PageRef {
        if !chunks.is_empty() {
            if self.chunks.len() > 4 * KEPT {
                self.chunks.clear();
            }
            for (h, js) in chunks {
                self.chunks.insert(h, js);
            }
        }
        // Key by both reachable component set and deferred chunk names so a route rendering a heavy
        // component eagerly never reuses a cached bundle from another route that split it into W.lazy.
        let mut set = b.set.join(",");
        if !lazy_key.is_empty() {
            set.push_str(";lazy=");
            set.push_str(lazy_key);
        }
        self.tick += 1;
        if self.by_roots.len() > 4 * KEPT {
            self.by_roots.clear();
        }
        self.by_roots.insert(roots, set.clone());
        if let Some(m) = self.by_set.get_mut(&set) {
            m.used = self.tick;
            return m.page.clone();
        }
        let page = PageRef { hash: hash_text(&b.js), split: b.split, rt_parts: b.rt_parts, styles: b.styles, libs: b.libs, hints: b.hints, t_keys: b.t_keys, states };
        self.by_set.insert(set, Made { page: page.clone(), js: Arc::new(b.js), used: self.tick });
        crate::metrics::BUNDLES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        while self.by_set.len() > KEPT {
            let Some(old) = self.by_set.iter().min_by_key(|(_, m)| m.used).map(|(k, _)| k.clone()) else { break };
            self.by_set.remove(&old);
            crate::metrics::BUNDLES.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
        page
    }

    pub fn by_hash(&self, hash: &str) -> Option<Arc<String>> {
        self.by_set.values().find(|m| m.page.hash == hash).map(|m| m.js.clone())
    }

    pub fn chunk_by_hash(&self, hash: &str) -> Option<Arc<String>> {
        self.chunks.get(hash).cloned()
    }

    pub fn len(&self) -> usize {
        self.by_set.len()
    }

    pub(crate) fn set_all_states(&mut self, states: Arc<Vec<String>>) {
        self.all_states = Some(states);
    }

    pub(crate) fn insert_chunk(&mut self, hash: String, js: Arc<String>) {
        self.chunks.insert(hash, js);
    }

    /// Every bundle kept, by what a page rendered: the page's components (its key in
    /// `by_roots`), its set's key, what a page says of it, and its code; in the keys' order.
    /// And every lazy chunk, by its hash. For `quillo build`, which keeps the bundles of the
    /// pages it rendered (FEEDBACK130.md, Q-2132; branch feedback123-130).
    pub(crate) fn kept(&self) -> (Vec<(String, String, PageRef, Arc<String>)>, Vec<(String, Arc<String>)>) {
        let mut pages: Vec<_> = self.by_roots.iter().filter_map(|(roots, set)| self.by_set.get(set).map(|m| (roots.clone(), set.clone(), m.page.clone(), m.js.clone()))).collect();
        pages.sort_by(|a, b| a.0.cmp(&b.0));
        let mut chunks: Vec<_> = self.chunks.iter().map(|(h, js)| (h.clone(), js.clone())).collect();
        chunks.sort_by(|a, b| a.0.cmp(&b.0));
        (pages, chunks)
    }

    pub(crate) fn restore_cached(&mut self, set_key: String, roots_key: String, page: PageRef, js: Arc<String>) {
        self.tick += 1;
        self.by_roots.insert(roots_key, set_key.clone());
        if self.by_set.insert(set_key, Made { page, js, used: self.tick }).is_none() {
            crate::metrics::BUNDLES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl Drop for Bundles {
    fn drop(&mut self) {
        crate::metrics::BUNDLES.fetch_sub(self.by_set.len() as i64, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Where a statement's line is written into compiled code in development:
/// `\u{1}12\u{1}`. Strings in compiled code are JSON, so the character is
/// never in them as it is.
const MARK: char = '\u{1}';

/// Development bundles (see `DEV`): the runtime as it is written, the
/// program's pieces in files of their own, and a loader that adds them to
/// the page in order. The runtime is in a function of its own, as in
/// production, and hands each piece the names it uses (see `in_scope`), so
/// none of them is the page's (FEEDBACK42.md, Q-481).
mod dev {
    use super::*;
    use std::sync::Mutex;

    /// The files of the bundles made, each by the hash of its text: its path, its script, and
    /// the bundle that last had it (by count).
    #[derive(Default)]
    struct Files {
        files: HashMap<String, (String, Arc<String>, u64)>,
        made: u64,
    }

    static FILES: Mutex<Option<Files>> = Mutex::new(None);

    /// A file of a development bundle (`/_quillo/src/<hash>/<path>`).
    pub fn file(hash: &str, path: &str) -> Option<Arc<String>> {
        let all = FILES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (p, text, _) = all.as_ref()?.files.get(hash)?;
        (p == path).then(|| text.clone())
    }

    /// A file being made: its path and code (with line marks), and where
    /// the code comes from.
    struct Piece {
        path: String,
        code: String,
        source: Option<Arc<str>>,
    }

    pub fn bundle(it: &Interp, c: &Compiler, boots: bool) -> String {
        let mut pieces: Vec<Piece> = Vec::new();
        // Room in a stack for the calls an error came through (FEEDBACK21.md, Q-173; branch
        // feedback20-fixes).
        let mut prelude = format!("DEV = true;\nError.stackTraceLimit = 64;\n{}", version_line());
        // A builtin's errors in full where the server shows them (`--watch`), and hidden where it
        // hides them, as under the debugger without `--watch` (FEEDBACK55.md, Q-773; branch
        // feedback55). Made when first asked for, once the server has said which.
        if !crate::value::HIDING.load(std::sync::atomic::Ordering::Relaxed) {
            prelude.push_str("ERRORS_SHOWN = true;\n");
            // A builtin's parameters named in its errors, as the server names them
            // (FEEDBACK108.md, Q-1653; branch feedback107-109).
            let _ = writeln!(prelude, "PARAMS = {};", js_str(crate::builtin_docs::params_table()));
        }
        if !it.base.is_empty() {
            let _ = writeln!(prelude, "BASE = {};", js_str(&it.base));
        }
        // Each file declares the blocks it uses itself (below): in the runtime's file, every new
        // block changed it (FEEDBACK54.md, Q-688; branch hmr).
        let blocks: HashMap<&str, &str> = c.blocks.iter().filter_map(|b| Some((b.strip_prefix("const ")?.split(' ').next()?, b.as_str()))).collect();
        let base = std::fs::canonicalize(&*it.base_dir).unwrap_or_else(|_| it.base_dir.to_path_buf());
        // Each function the program wrote, in a file of its own (in the order
        // they were compiled, which is the order they need); what else the
        // program defines goes in files between them.
        let mut by_name: HashMap<String, usize> = HashMap::new();
        for d in &c.defs {
            let def = defined(d).and_then(|n| match lookup(&it.globals, &n) {
                Some(Value::Func(f)) if f.def.file.is_some() && !f.def.server => Some((n, f.def.clone())),
                _ => None,
            });
            match def {
                Some((name, def)) => {
                    let file = def.file.clone().unwrap();
                    let rel = std::path::Path::new(&*file).strip_prefix(&base).map(|p| p.to_path_buf()).unwrap_or_else(|_| {
                        std::path::Path::new(&*file).file_name().map(std::path::PathBuf::from).unwrap_or_default()
                    });
                    let path = format!("{}/{}.js", url_path(&rel.to_string_lossy()), url_path(&name));
                    by_name.insert(name, pieces.len());
                    pieces.push(Piece { path, code: format!("{}\n", d), source: Some(file) });
                }
                None => match pieces.last_mut() {
                    Some(p) if p.source.is_none() => {
                        p.code.push_str(d);
                        p.code.push('\n');
                    }
                    _ => {
                        let path = loose_path(pieces.len());
                        pieces.push(Piece { path, code: format!("{}\n", d), source: None });
                    }
                },
            }
        }
        // A view's `<Name/>` form goes with it.
        for v in &c.view_defs {
            let at = v.strip_prefix("W.view(").and_then(defined).and_then(|n| by_name.get(&n).copied());
            match at {
                Some(i) => {
                    pieces[i].code.push_str(v);
                    pieces[i].code.push('\n');
                }
                None => {
                    let path = loose_path(pieces.len());
                    pieces.push(Piece { path, code: format!("{}\n", v), source: None });
                }
            }
        }
        let mut boot = String::new();
        if !it.server_fns.is_empty() {
            boot.push_str("const server = {};\n");
            for name in it.server_fns.iter().filter(|n| !it.fn_callers.contains_key(n.as_str())) {
                let _ = writeln!(boot, "server[{}] = W.server({});", js_str(name), js_str(name));
            }
            boot.push_str("window.quillo = { server, components: C, rpc };\n");
        }
        if it.site.in_place {
            boot.push_str(super::IN_PLACE_LINE);
        }
        if boots {
            boot.push_str(&super::boot_line(it, c));
        }
        pieces.push(Piece { path: "boot.js".into(), code: boot, source: None });

        prelude.push_str(&{
            let mut prog = String::new();
            for b in &c.blocks { prog.push_str(b); prog.push('\n'); }
            for d in c.defs.iter().chain(c.view_defs.iter()) { prog.push_str(d); prog.push('\n'); }
            let n = prog.len();
            super::push_feature_inits(it, &c.known, &mut prog, true, true);
            prog.split_off(n)
        });
        // The runtime and the program's blocks in one function, as in production, whose
        // names reach the program's files through one handover rather than as the page's
        // globals: a page's own `function report()` or a later script's `function run()`
        // and Quillo's no longer replace each other (FEEDBACK42.md, Q-481; branch
        // feedback40-43). The opener shares the runtime's first line, so its lines keep
        // their numbers.
        let shared = shared_names(c);
        let mut runtime = String::from("(function () { ");
        runtime.push_str(RUNTIME);
        runtime.push_str(&prelude);
        let _ = writeln!(runtime, "Object.defineProperty(window, Symbol.for({}), {{ value: {{ {} }}, configurable: true }});", js_str(HANDOVER), shared.join(", "));
        runtime.push_str("})();\n");
        let shared: HashSet<String> = shared.into_iter().collect();
        let mut files: HashMap<String, String> = HashMap::new();
        let mut order = vec!["quillo.js".to_string()];
        files.insert("quillo.js".into(), runtime);
        let mut sources: HashMap<Arc<str>, Option<String>> = HashMap::new();
        // A file's text goes into the map of the first piece made from it only;
        // the other pieces name the file and carry no copy. With it in every
        // piece, a program using a 4 MB file of 1,600 definitions (a component
        // kit) took 7 s to load under --watch, nearly all of it writing and
        // base64-encoding that file hundreds of times over (FEEDBACK15.md,
        // Q-097; branch dev-maps-once).
        let mut embedded: HashSet<Arc<str>> = HashSet::new();
        // What each file's code is, its lines and map aside: what a page compares after a save
        // to tell whether its code changed (FEEDBACK54.md, Q-685; branch hmr).
        let mut ids: Vec<(String, String)> = Vec::new();
        let id_of = |code: &str| {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            code.hash(&mut h);
            format!("{:016x}", h.finish())
        };
        ids.push(("quillo.js".into(), id_of(&files["quillo.js"])));
        for mut p in pieces {
            if p.code.trim().is_empty() {
                continue;
            }
            let mut own: Vec<&str> = names_in(&p.code).iter().filter_map(|n| blocks.get(n.as_str()).copied()).collect();
            own.sort_unstable();
            own.dedup();
            if !own.is_empty() {
                p.code = format!("{}\n{}", own.join("\n"), p.code);
            }
            ids.push((p.path.clone(), id_of(&unmarked(&p.code))));
            let mapped = p.source.is_some();
            let text = match &p.source {
                Some(src) => {
                    let content = sources.entry(src.clone()).or_insert_with(|| std::fs::read_to_string(&**src).ok());
                    let once = if embedded.insert(src.clone()) { content.as_deref() } else { None };
                    with_map(&p.path, &p.code, src, once)
                }
                None => format!("\"use strict\";\n{}", unmarked(&p.code)),
            };
            let text = in_scope(&text, mapped, &shared);
            order.push(p.path.clone());
            files.insert(p.path, text);
        }
        // Each file under a hash of its own text: one that did not change keeps its address, and
        // the browser what it has of it (FEEDBACK54.md, Q-688; branch hmr).
        let named: Vec<(String, String)> = order
            .iter()
            .map(|f| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                f.hash(&mut h);
                files[f].hash(&mut h);
                (format!("{:016x}", h.finish()), f.clone())
            })
            .collect();
        {
            let mut all = FILES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let all = all.get_or_insert_with(Default::default);
            all.made += 1;
            let made = all.made;
            for (hash, f) in &named {
                let text = files.remove(f).unwrap_or_default();
                all.files.entry(hash.clone()).or_insert_with(|| (f.clone(), Arc::new(text), made)).2 = made;
            }
            // Files no bundle of the last 256 made has.
            if all.files.len() > 4096 {
                all.files.retain(|_, (_, _, at)| *at + 256 > made);
            }
        }
        let list: Vec<String> = named.iter().map(|(hash, f)| js_str(&format!("{}/{}", hash, f))).collect();
        let ids: serde_json::Map<String, serde_json::Value> = ids.into_iter().map(|(p, i)| (p, i.into())).collect();
        format!(
            "// Quillo in development: the runtime, and each component, view and function in a file\n\
             // of its own, with a source map to the .qwe file it is in.\n\
             (function () {{\n\
             const q = Symbol.for(\"quillo\");\n\
             (window[q] || (window[q] = {{}})).ids = {};\n\
             const at = {};\n\
             for (const f of [{}]) {{\n\
             const s = document.createElement(\"script\");\n\
             s.src = at + f;\n\
             s.async = false;\n\
             document.head.appendChild(s);\n\
             }}\n\
             }})();\n",
            serde_json::Value::Object(ids),
            js_str(&format!("{}/_quillo/src/", it.base)),
            list.join(", ")
        )
    }

    /// `code` without its line marks, each with the line it names: a piece
    /// with no source file to map them to (a constant made from its
    /// definition, `let star = <svg>...</svg>`). Taking out only the marks
    /// left their numbers in the code: `59return W.t(...)` (FEEDBACK5.md,
    /// Q-047; branch stays-fixes).
    fn unmarked(code: &str) -> String {
        code.split(MARK).enumerate().filter(|(i, _)| i % 2 == 0).map(|(_, part)| part).collect()
    }

    /// The path of a file of what the program defines outside a `.qwe` file's functions
    /// (`let`s, a view's `<Name/>` form): `program.js` first, as when the blocks were in it.
    fn loose_path(n: usize) -> String {
        if n == 0 { "program.js".to_string() } else { format!("program-{}.js", n) }
    }

    /// The key under which a development runtime hands the program's files its names.
    const HANDOVER: &str = "quillo.dev";

    /// What a development runtime hands the program's files: its own top-level names (those
    /// on its `// dev` lines too, which declare one name each). The program's blocks are each
    /// file's own (FEEDBACK54.md, Q-688; branch hmr).
    fn shared_names(_c: &Compiler) -> Vec<String> {
        let decl = |line: &str| -> Option<String> {
            let rest = ["async function ", "function ", "class ", "const ", "let "].iter().find_map(|p| line.strip_prefix(p))?;
            let n: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect();
            (!n.is_empty()).then_some(n)
        };
        let mut names: Vec<String> = runtime_units().by_name.keys().filter(|n| !n.contains('.')).map(|n| n.to_string()).collect();
        names.extend(RUNTIME.lines().filter(|l| l.trim_end().ends_with("// dev")).filter_map(decl));
        names.sort();
        names.dedup();
        names
    }

    /// A program's file in a function of its own that takes what it uses from the runtime's
    /// handover, as a production bundle does (see `RuntimeFile::wrap`). The opener takes the
    /// place of the file's first line (`"use strict";`, which the source map gives nothing),
    /// so the map and the places in it stay as they are.
    /// `mapped`: the piece ends with its source map's line, which stays the last. Only such a
    /// piece is split there: one with none may hold the words in a value of the program.
    fn in_scope(text: &str, mapped: bool, shared: &HashSet<String>) -> String {
        let body = text.strip_prefix("\"use strict\";\n").unwrap_or(text);
        let (code, map) = match body.rfind("\n//# sourceMappingURL=").filter(|_| mapped) {
            Some(i) => body.split_at(i + 1),
            None => (body, ""),
        };
        let declared: HashSet<String> = code
            .lines()
            .filter_map(|l| ["const ", "let ", "function ", "class ", "async function "].iter().find_map(|p| l.strip_prefix(p)))
            .map(|r| r.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect())
            .collect();
        let mut used: Vec<String> = names_in(code).into_iter().filter(|n| shared.contains(n) && !declared.contains(n)).collect();
        used.sort();
        used.dedup();
        // Copies, which pass nothing on: compiled code sets the runtime's state through its
        // objects (`G`, `W`, `PLACES`), never by assigning one of its names. (`assigns` reads
        // text, so it cannot tell: a sample in a string, `"export A=1"`, would look like one.)
        format!(
            "(function ($rt) {{ \"use strict\"; const {{ {} }} = $rt;\n{}}})(window[Symbol.for({})]);\n{}",
            used.join(", "),
            code,
            js_str(HANDOVER),
            map
        )
    }

    /// The global `G["name"] = ...` defines, if it is one.
    fn defined(code: &str) -> Option<String> {
        let rest = code.strip_prefix("G[")?;
        let end = rest.find("]")?;
        serde_json::from_str::<String>(&rest[..end]).ok()
    }

    /// A path as it goes in a URL: what is not plain is %-escaped.
    fn url_path(p: &str) -> String {
        let mut out = String::new();
        for b in p.replace('\\', "/").bytes() {
            if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{:02X}", b));
            }
        }
        out
    }

    /// `code` without its line marks, and a source map (inline) from each
    /// mark's place to the line of `source` it names.
    fn with_map(path: &str, code: &str, source: &str, content: Option<&str>) -> String {
        let (mut out, mut map) = mapped(code, source, content);
        // The marks again, for the page itself to read an error's stack by: `report` in the
        // runtime (FEEDBACK21.md, Q-173; branch feedback20-fixes).
        let places = map.as_object_mut().and_then(|m| m.remove("x_places")).unwrap_or_default();
        let _ = writeln!(out, "PLACES[{}] = [{}, {}];", js_str(path), js_str(&crate::error::shown_path(source)), places);
        let _ = write!(out, "//# sourceMappingURL=data:application/json;charset=utf-8;base64,{}\n", crate::ws::base64(map.to_string().as_bytes()));
        out
    }

    fn mapped(code: &str, source: &str, content: Option<&str>) -> (String, serde_json::Value) {
        let mut out = String::from("\"use strict\";\n");
        // One line of the map per line of the file: (column, source line, name).
        let mut lines: Vec<Vec<(usize, u32, Option<usize>)>> = vec![Vec::new()];
        let mut names: Vec<String> = Vec::new();
        for line in code.lines() {
            let mut marks: Vec<(usize, u32)> = Vec::new();
            let mut text = String::new();
            let mut parts = line.split(MARK);
            text.push_str(parts.next().unwrap_or(""));
            while let (Some(n), Some(after)) = (parts.next(), parts.next()) {
                if let Ok(n) = n.parse::<u32>() {
                    let col = text.encode_utf16().count();
                    if marks.last().map_or(true, |&(c, _)| c != col) {
                        marks.push((col, n));
                    }
                }
                text.push_str(after);
            }
            // The program's own names (`$count_1` is `count`), for debuggers that
            // show variables by the names the source gave them; on lines that
            // come from a statement (others would gain a line they are not on).
            let mut segs: Vec<(usize, u32, Option<usize>)> = marks.iter().map(|&(c, l)| (c, l, None)).collect();
            for (col, name) in own_names(&text) {
                let at = marks.iter().rev().find(|&&(c, _)| c <= col).map(|&(_, l)| l);
                if let Some(l) = at {
                    let i = names.iter().position(|n| *n == name).unwrap_or_else(|| {
                        names.push(name);
                        names.len() - 1
                    });
                    segs.push((col, l, Some(i)));
                }
            }
            segs.sort_by_key(|s| s.0);
            segs.dedup_by_key(|s| s.0);
            out.push_str(&text);
            out.push('\n');
            lines.push(segs);
        }
        let mut mappings = String::new();
        let (mut src_line, mut src_col, mut name) = (0i64, 0i64, 0i64);
        for (i, segs) in lines.iter().enumerate() {
            if i > 0 {
                mappings.push(';');
            }
            let mut gen_col = 0i64;
            for (j, &(col, line, n)) in segs.iter().enumerate() {
                if j > 0 {
                    mappings.push(',');
                }
                vlq(col as i64 - gen_col, &mut mappings);
                vlq(0, &mut mappings);
                vlq(line as i64 - 1 - src_line, &mut mappings);
                vlq(0 - src_col, &mut mappings);
                if let Some(n) = n {
                    vlq(n as i64 - name, &mut mappings);
                    name = n as i64;
                }
                gen_col = col as i64;
                src_line = line as i64 - 1;
                src_col = 0;
            }
        }
        let url = format!("file://{}", url_path(source));
        // By the file's line, from 1, as a stack says it.
        let places: serde_json::Map<String, serde_json::Value> = lines
            .iter()
            .enumerate()
            .filter(|(_, segs)| !segs.is_empty())
            .map(|(i, segs)| ((i + 1).to_string(), serde_json::json!(segs.iter().map(|s| (s.0, s.1)).collect::<Vec<_>>())))
            .collect();
        let map = serde_json::json!({
            "version": 3,
            "sources": [url],
            "sourcesContent": [content],
            "names": names,
            "mappings": mappings,
            "x_places": places,
        });
        (out, map)
    }

    /// Where compiled code declares the program's variables: `const $count_1`
    /// (named by `fresh`), as (UTF-16 column, `count`). Only declarations: a
    /// breakpoint on a name elsewhere in a statement could be moved by the
    /// browser to the next one.
    fn own_names(line: &str) -> Vec<(usize, String)> {
        let b = line.as_bytes();
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$';
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'$' && (i == 0 || !word(b[i - 1])) {
                let start = i;
                i += 1;
                while i < b.len() && word(b[i]) && b[i] != b'$' {
                    i += 1;
                }
                let w = &line[start + 1..i];
                let declared = ["const ", "let "].iter().any(|k| line[..start].ends_with(k));
                if let (Some((name, n)), true) = (w.rsplit_once('_'), declared) {
                    if !name.is_empty() && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) {
                        out.push((line[..start].encode_utf16().count(), name.to_string()));
                    }
                }
            } else {
                i += 1;
            }
        }
        out
    }

    /// A source map number: base64 digits of 5 bits each, the sign last.
    fn vlq(n: i64, out: &mut String) {
        const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut v = if n < 0 { ((-n) << 1) | 1 } else { n << 1 } as u64;
        loop {
            let mut d = (v & 31) as usize;
            v >>= 5;
            if v > 0 {
                d |= 32;
            }
            out.push(DIGITS[d] as char);
            if v == 0 {
                break;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn numbers_in_source_maps() {
            let mut s = String::new();
            for n in [0, 1, -1, 15, 16, -16, 1000] {
                vlq(n, &mut s);
                s.push(' ');
            }
            assert_eq!(s, "A C D e gB hB w+B ");
        }

        #[test]
        fn marks_become_a_map() {
            let code = format!("{m}3{m}const a = 1;\nfoo();\nif (x) {m}5{m}b(); {m}6{m}c();\n", m = MARK);
            let (out, map) = mapped(&code, "/app/main.qwe", None);
            assert_eq!(out, "\"use strict\";\nconst a = 1;\nfoo();\nif (x) b(); c();\n");
            // Line 2 (after "use strict") col 0 → source line 3 (index 2); line 4: col 7 → 5, col 12 → 6.
            assert_eq!(map["mappings"], ";AAEA;;OAEA,KACA");
            assert_eq!(map["sources"][0], "file:///app/main.qwe");
        }

        // A piece with no file to map to loses its marks with their lines
        // (FEEDBACK5.md, Q-047; branch stays-fixes).
        #[test]
        fn marks_go_with_their_lines() {
            let code = format!("G[\"star\"] = (function () {{\n{m}59{m}return W.t($b1, []);\n}})();\n", m = MARK);
            assert_eq!(unmarked(&code), "G[\"star\"] = (function () {\nreturn W.t($b1, []);\n})();\n");
        }

        #[test]
        fn variables_keep_their_names() {
            assert_eq!(own_names("const $count_1 = $i.sig(\"count\", () => $p.start + $my_total_12.v);"), vec![(6, "count".to_string())]);
            assert_eq!(own_names("let $my_total_12 = 0;"), vec![(4, "my_total".to_string())]);
            let code = format!("{m}2{m}const $count_1 = 0;\n{m}3{m}f($count_1);\n", m = MARK);
            let (_, map) = mapped(&code, "/a.qwe", None);
            assert_eq!(map["names"], serde_json::json!(["count"]));
            assert_eq!(map["mappings"], ";AACA,MAAAA;AACA");
        }
    }
}

/// A file of a development bundle (see `DEV`).
pub fn dev_file(hash: &str, path: &str) -> Option<Arc<String>> {
    dev::file(hash, path)
}

/// The script pages with `<quillo-media>` load: the player and the
/// connection it uses, and nothing else of the runtime.
pub fn media_script(base: &str) -> String {
    let program = format!("BASE = {};\nmediaDefine();\n", js_str(base));
    assemble("(function () {", &program, "})();")
}

/// A script that runs the runtime, compiles the global function `name`,
/// calls it and prints the result's repr: for testing against the server.
pub fn test_script(it: &Interp, name: &str) -> Result<String, QuilloError> {
    let mut c = Compiler::new(it);
    let (js, is_async) = c.global(name, 0)?;
    let mut program = String::new();
    for b in &c.blocks {
        program.push_str(b);
        program.push('\n');
    }
    for d in c.defs.iter().chain(c.view_defs.iter()) {
        program.push_str(d);
        program.push('\n');
    }
    // Errors shown as the interpreter here shows them: in full, but in a server's
    // (FEEDBACK55.md, Q-773; branch feedback55); as on this thread (`value::hiding_here`), so a
    // test hides them for itself alone (found in review).
    if !crate::value::hiding() {
        program.push_str("ERRORS_SHOWN = true;\n");
        // As the development bundle names a builtin's parameters (Q-1653).
        let _ = writeln!(program, "PARAMS = {};", js_str(crate::builtin_docs::params_table()));
    }
    push_feature_inits(it, &c.known, &mut program, c.uses_json_attr, true);
    let _ = writeln!(
        program,
        "try {{ console.log(W.repr({}{}())); }} catch (e) {{ console.log(\"ERROR: \" + (e instanceof Ret ? W.repr(e.v) : e.message)); }}",
        if is_async { "await " } else { "" },
        js
    );
    Ok(assemble("(async function () {", &program, "})();"))
}

/// `code` with each wait's mark made the claims taken before it: on each state the function sets
/// after that wait, as written, with an answer. Taken there, on the way that waits, not as the
/// function begins: a scroll handler that only loads now and then took the load's states from the
/// one loading, and the feed stopped (found in review of FEEDBACK55.md, Q-800; branch feedback55).
/// A claim starts at the wait whose answer the set carries: an earlier wait is no call for that
/// state, and a later one goes on with the claim it has, or an older call that came back late took
/// the state again from the newer one (`let r = search(q); let s = polish(r); shown = s`).
fn claimed(ctx: &FnCtx, code: String) -> String {
    if !code.contains('\u{1}') {
        return code;
    }
    let mut out = code;
    for (i, m) in ctx.marks.iter().enumerate() {
        let Mark::Wait(n) = m else { continue };
        let mut states: Vec<(usize, bool)> = Vec::new();
        for later in &ctx.marks[i + 1..] {
            let Mark::Set(at, from) = later else { continue };
            if *from > i {
                continue;
            }
            match states.iter_mut().find(|s| s.0 == *at) {
                Some(s) => s.1 &= *from == i,
                None => states.push((*at, *from == i)),
            }
        }
        let claims: String = states
            .iter()
            .map(|&(at, first)| {
                let (state, c) = &ctx.claims[at];
                let claim = if first { format!("{c} = W.claim({state}), ") } else { format!("{c} = W.again({state}, {c}), ") };
                // Whose call it is, for the line a `--watch` page says (`W.gave`).
                match &ctx.who {
                    Some(who) => format!("{claim}W.claims({state}, {c}, {who}), "),
                    None => claim,
                }
            })
            .collect();
        out = out.replace(&wait_mark(*n), &claims);
    }
    out
}

/// What is run in an arrow of its own in a function that waits, waited for: the arrow gives the run
/// back as it ends, as the function does (FEEDBACK55.md, Q-800; branch feedback55).
fn waited_arrow(body: &str) -> String {
    format!("W.on($run, await W.off($run, (async () => {{\ntry {{\n{}}} finally {{ W.off($run); }}\n}})()))", body)
}

/// The start and end of a function that waits, whose run is `$run`: the one going on when it was
/// called, or a new one (see `W.run`; FEEDBACK55.md, Q-800; branch feedback55).
const RUN_OPEN: &str = "const $run = W.run();\ntry {\n";
const RUN_CLOSE: &str = "} finally { W.off($run); }\n";

/// The parts of the runtime `program` needs, then the program, minified.
fn assemble(open: &str, program: &str, close: &str) -> String {
    let rt = runtime_units();
    let keep = shake(rt, program);
    let mut out = String::with_capacity(program.len() + 16 * 1024);
    out.push_str(open);
    out.push('\n');
    runtime_into(rt, &keep, &mut out);
    compact_js(program, &mut out);
    out.push_str(close);
    out.push('\n');
    out
}

/// Whether the runtime goes out as written, to measure what of runtime.js
/// the tests run (scripts/runtime-coverage.sh sets QUILLO_RUNTIME_COVERAGE).
pub(crate) fn covering() -> bool {
    std::env::var_os("QUILLO_RUNTIME_COVERAGE").is_some_and(|v| !v.is_empty())
}

/// The runtime's preamble and the declarations `keep` says, minified. When
/// `covering`, as written instead, each after a line `//@rt N` naming the line
/// of runtime.js it starts on, and `//@rt end` after the last, so that the
/// coverage Chrome and Node record maps back to runtime.js
/// (tests/browser/rtcover.js).
fn runtime_into(rt: &Runtime, keep: &[bool], out: &mut String) {
    if !covering() {
        let dev = DEV.load(std::sync::atomic::Ordering::Relaxed);
        if dev || rt.min_units.is_empty() {
            compact_js(&rt.preamble, out);
            for (i, (_, text)) in rt.units.iter().enumerate() {
                if keep[i] {
                    compact_js(text, out);
                }
            }
        } else {
            out.push_str(rt.min_preamble);
            for (i, &min) in rt.min_units.iter().enumerate() {
                if keep[i] {
                    out.push_str(min);
                }
            }
        }
        return;
    }
    let _ = write!(out, "//@rt 1\n{}", rt.preamble);
    for (i, (_, text)) in rt.units.iter().enumerate() {
        if keep[i] {
            let _ = write!(out, "//@rt {}\n{}", rt.starts[i], text);
        }
    }
    out.push_str("//@rt end\n");
}

/// Which of the runtime's declarations `program` needs, with what they need.
fn shake(rt: &Runtime, program: &str) -> Vec<bool> {
    shake_except(rt, program, None)
}

fn shake_except(rt: &Runtime, program: &str, skip: Option<usize>) -> Vec<bool> {
    let mut keep = vec![false; rt.units.len()];
    let mut todo: Vec<usize> = rt.pre_deps.clone();
    todo.extend(names_in(program).into_iter().filter_map(|n| rt.by_name.get(n.as_str()).copied()));
    while let Some(i) = todo.pop() {
        if Some(i) != skip && !keep[i] {
            keep[i] = true;
            todo.extend_from_slice(&rt.deps[i]);
        }
    }
    keep
}

/// The runtime cut into its top-level declarations (`function f`, `const x`,
/// `class C`, `B.name = ...`, `W.name = ...`), in order, without the lines
/// for development.
struct Runtime {
    preamble: String,
    /// Each declaration's name and text: runtime.js's own lines, borrowed, where none of them is
    /// for development.
    units: Vec<(&'static str, std::borrow::Cow<'static, str>)>,
    /// The line of runtime.js each unit starts on.
    starts: Vec<usize>,
    by_name: HashMap<&'static str, usize>,
    pre_deps: Vec<usize>,
    deps: Vec<Vec<usize>>,
    refs: Vec<Vec<&'static str>>,
    writes: Vec<Vec<&'static str>>,
    min_preamble: &'static str,
    min_units: Vec<&'static str>,
}

fn parse_csv_names(s: &'static str) -> Vec<&'static str> {
    if s.is_empty() { Vec::new() } else { s.split(',').collect() }
}

fn parse_csv_indices(s: &str) -> Vec<usize> {
    if s.is_empty() {
        Vec::new()
    } else {
        s.split(',').map(|x| x.parse().expect("valid unit index in runtime.graph")).collect()
    }
}

fn apply_runtime_graph(rt: &mut Runtime, graph: &'static str) {
    let n = rt.units.len();
    rt.deps = vec![Vec::new(); n];
    rt.refs = vec![Vec::new(); n];
    rt.writes = vec![Vec::new(); n];
    let mut seen_units = 0usize;
    for line in graph.lines() {
        if let Some(rest) = line.strip_prefix("# units ") {
            let count: usize = rest.parse().expect("valid unit count in runtime.graph");
            assert_eq!(count, n, "runtime.graph unit count mismatch; run `node scripts/runtime-graph.mjs`");
        } else if let Some(rest) = line.strip_prefix("P ") {
            rt.pre_deps = parse_csv_indices(rest);
        } else if line == "P" {
            rt.pre_deps.clear();
        } else if let Some(rest) = line.strip_prefix("U ") {
            let mut parts = rest.splitn(4, ' ');
            let idx: usize = parts.next().and_then(|s| s.parse().ok()).expect("unit index");
            let start: usize = parts.next().and_then(|s| s.parse().ok()).expect("unit start line");
            let name = parts.next().expect("unit name");
            let body = parts.next().expect("unit body");
            assert_eq!(idx, seen_units, "runtime.graph order mismatch");
            assert_eq!(start, rt.starts[idx], "runtime.graph start line mismatch at {name}");
            assert_eq!(name, rt.units[idx].0, "runtime.graph unit name mismatch at {idx}");
            let mut cols = body.splitn(3, '|');
            rt.deps[idx] = parse_csv_indices(cols.next().expect("deps"));
            rt.refs[idx] = parse_csv_names(cols.next().expect("refs"));
            rt.writes[idx] = parse_csv_names(cols.next().expect("writes"));
            seen_units += 1;
        }
    }
    assert_eq!(seen_units, n, "runtime.graph missing units; run `node scripts/runtime-graph.mjs`");
}

fn apply_runtime_min(rt: &mut Runtime, min: &'static str) {
    let n = rt.units.len();
    rt.min_units = vec![""; n];
    let mut pos = 0usize;
    let mut seen_units = 0usize;
    let take_line = |pos: &mut usize| -> Option<&'static str> {
        if *pos >= min.len() {
            return None;
        }
        let rest = &min[*pos..];
        if let Some(nl) = rest.find('\n') {
            *pos += nl + 1;
            Some(rest[..nl].trim_end_matches('\r'))
        } else {
            *pos = min.len();
            Some(rest.trim_end_matches('\r'))
        }
    };
    while let Some(line) = take_line(&mut pos) {
        if let Some(rest) = line.strip_prefix("# units ") {
            let count: usize = rest.parse().expect("valid unit count in runtime.min.js");
            assert_eq!(count, n, "runtime.min.js unit count mismatch; run `node scripts/runtime-graph.mjs`");
        } else if let Some(rest) = line.strip_prefix("P ") {
            let len: usize = rest.parse().expect("preamble len in runtime.min.js");
            rt.min_preamble = &min[pos..pos + len];
            pos += len;
            if min.as_bytes().get(pos) == Some(&b'\r') {
                pos += 1;
            }
            if min.as_bytes().get(pos) == Some(&b'\n') {
                pos += 1;
            }
        } else if let Some(rest) = line.strip_prefix("U ") {
            let mut parts = rest.splitn(2, ' ');
            let idx: usize = parts.next().and_then(|s| s.parse().ok()).expect("unit index");
            let len: usize = parts.next().and_then(|s| s.parse().ok()).expect("unit len");
            assert_eq!(idx, seen_units, "runtime.min.js order mismatch");
            rt.min_units[idx] = &min[pos..pos + len];
            pos += len;
            if min.as_bytes().get(pos) == Some(&b'\r') {
                pos += 1;
            }
            if min.as_bytes().get(pos) == Some(&b'\n') {
                pos += 1;
            }
            seen_units += 1;
        }
    }
    assert_eq!(seen_units, n, "runtime.min.js missing units; run `node scripts/runtime-graph.mjs`");
}

/// How many units runtime.js has, and whether `name` is one: what a cached runtime's `keep` and
/// `exported` are checked against (FEEDBACK107.md, Q-1578; branch feedback107-109).
pub(crate) fn runtime_unit_count() -> usize {
    runtime_units().units.len()
}

pub(crate) fn runtime_has_unit(name: &str) -> bool {
    runtime_units().by_name.contains_key(name)
}

fn runtime_units() -> &'static Runtime {
    static RT: std::sync::OnceLock<Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        let mut rt = units_of(RUNTIME);
        apply_runtime_graph(&mut rt, RUNTIME_GRAPH);
        apply_runtime_min(&mut rt, RUNTIME_MIN);
        rt
    })
}

/// The length of the name at the start of `s`: letters, digits, `_` and `$` (`$` left out where
/// `dollar` is false).
fn name_len(s: &str, dollar: bool) -> usize {
    s.char_indices().find(|&(_, c)| !(c.is_alphanumeric() || c == '_' || (dollar && c == '$'))).map_or(s.len(), |(i, _)| i)
}

/// The name a line of the runtime declares, if it starts a declaration.
fn declared_by(line: &'static str) -> Option<&'static str> {
    // Most lines are indented, or a `}`: told by their first byte.
    let prefix: &[&str] = match line.as_bytes().first()? {
        b'a' => &["async function "],
        b'f' => &["function "],
        b'c' => &["class ", "const "],
        b'l' => &["let "],
        b'B' | b'W' => {
            let rest = line.get(2..).filter(|_| line.as_bytes().get(1) == Some(&b'.'))?;
            // `B.` with no name after it is none.
            let n = name_len(rest, false);
            return (n > 0).then(|| &line[..2 + n]);
        }
        _ => return None,
    };
    let rest = prefix.iter().find_map(|p| line.strip_prefix(p))?;
    let n = name_len(rest, true);
    (n > 0).then(|| &rest[..n])
}

/// `runtime_units` of `src`. Made once a process, at the program's load: it took 4.2 million
/// instructions, two fifths of what `quillo run` does for `print(0)` besides starting the process,
/// each line tried against seven prefixes and copied into its unit (7% more than 0.8.9's as
/// runtime.js grew, which made a program's start dearer). Now a line is told by its first byte and
/// a unit is runtime.js's own text, copied only where a development line comes out of it: about
/// 1.1 million (the 0.8.10 release benchmark; branch feedback72-81).
fn units_of(src: &'static str) -> Runtime {
    use std::borrow::Cow;
    let mut preamble = String::new();
    let mut units: Vec<(&'static str, Cow<'static, str>)> = Vec::with_capacity(1024);
    let mut starts = Vec::with_capacity(1024);
    // Where each unit's line starts in `src`.
    let mut offs: Vec<usize> = Vec::with_capacity(1024);
    // The unit being read: its name, where its text starts in `src`, and its text when a line has
    // come out of it (or a line that is not `src`'s as it is: one ending `\r\n`, or the last with no
    // `\n`).
    let mut open: Option<(&'static str, usize, Option<String>)> = None;
    let mut end = 0;
    let base = src.as_ptr() as usize;
    let close = |open: &mut Option<(&'static str, usize, Option<String>)>, end: usize, units: &mut Vec<(&'static str, Cow<'static, str>)>| {
        if let Some((name, from, text)) = open.take() {
            units.push((
                name,
                match text {
                    Some(t) => Cow::Owned(t),
                    None => Cow::Borrowed(&src[from..end]),
                },
            ));
        }
    };
    for (n, line) in src.lines().enumerate() {
        let at = line.as_ptr() as usize - base;
        // Lines ending `// dev` are for development bundles only, which take the runtime as it
        // is written.
        let t = line.trim_end();
        let dev = t.as_bytes().last() == Some(&b'v') && t.ends_with("// dev");
        // As `src` has it: the line and one `\n`.
        let whole = src.as_bytes().get(at + line.len()) == Some(&b'\n');
        if !dev {
            if let Some(name) = declared_by(line) {
                close(&mut open, end, &mut units);
                starts.push(n + 1);
                offs.push(at);
                open = Some((name, at, None));
                if !whole {
                    open.as_mut().unwrap().2 = Some(format!("{}\n", line));
                }
                end = at + line.len() + 1;
                continue;
            }
        }
        match &mut open {
            None => {
                if !dev {
                    preamble.push_str(line);
                    preamble.push('\n');
                }
            }
            Some((_, from, text)) => {
                if text.is_none() && (dev || !whole) {
                    *text = Some(src[*from..end].to_string());
                }
                match text {
                    Some(t) if !dev => {
                        t.push_str(line);
                        t.push('\n');
                    }
                    Some(_) => {}
                    None => end = at + line.len() + 1,
                }
            }
        }
    }
    close(&mut open, end, &mut units);
    let mut by_name: HashMap<&'static str, usize> = HashMap::with_capacity(units.len() + 64);
    for (i, (n, _)) in units.iter().enumerate() {
        by_name.insert(n, i);
    }
    // `let a = null, b = 0`: each name it declares needs it (the commas
    // between declarations, not those inside their values).
    for (i, &off) in offs.iter().enumerate() {
        // Its first line, as `src` has it, so that a name found in it is `src`'s.
        let first: &'static str = src[off..].lines().next().unwrap_or("");
        if !(first.starts_with("let ") || first.starts_with("const ")) {
            continue;
        }
        let (mut depth, mut quote) = (0i32, None);
        for (k, c) in first.char_indices() {
            match (quote, c) {
                (Some(q), _) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'' | '`') => quote = Some(c),
                (None, '(' | '[' | '{') => depth += 1,
                (None, ')' | ']' | '}') => depth -= 1,
                (None, ';') if depth == 0 => break,
                (None, ',') if depth == 0 => {
                    let rest = first[k + 1..].trim_start();
                    let n = name_len(rest, true);
                    if n > 0 && rest[n..].trim_start().starts_with('=') {
                        by_name.entry(&rest[..n]).or_insert(i);
                    }
                }
                _ => {}
            }
        }
    }
    Runtime {
        preamble,
        units,
        starts,
        by_name,
        pre_deps: Vec::new(),
        deps: Vec::new(),
        refs: Vec::new(),
        writes: Vec::new(),
        min_preamble: "",
        min_units: Vec::new(),
    }
}

/// The identifiers in some JavaScript, with `B.x` and `W.x` kept whole
/// (and also giving `B` or `W`). Strings are scanned too: that can only
/// keep more of the runtime than needed, never less.
fn names_in(js: &str) -> Vec<String> {
    // Its bytes, a character decoded only past ASCII, and a comment line skipped to its end at
    // once: copied into characters first, the runtime's comments cost a program's first page more
    // than the code (the fourteenth review of slice C; FEEDBACK88.md, Q-1380; branch feedback86-89).
    let b = js.as_bytes();
    let at = |i: usize| -> (bool, usize) {
        let c = b[i];
        if c < 0x80 {
            (c.is_ascii_alphanumeric() || c == b'_' || c == b'$', 1)
        } else {
            let ch = js[i..].chars().next().unwrap_or(' ');
            (ch.is_alphanumeric(), ch.len_utf8())
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    let mut line_start = true;
    // Whether the character before `i` is an identifier's, and how many `.` come just before it.
    let (mut prev_ident, mut dots) = (false, 0usize);
    while i < b.len() {
        let c = b[i];
        // A whole-line comment names nothing the code needs.
        if line_start && c == b'/' && b.get(i + 1) == Some(&b'/') {
            i += b[i..].iter().position(|&x| x == b'\n').unwrap_or(b.len() - i);
            prev_ident = false;
            dots = 0;
            continue;
        }
        // (Whitespace as `char::is_whitespace` has it, a vertical tab and U+00A0, U+2028... too.)
        if c == b'\n' {
            line_start = true;
        } else if if c < 0x80 { !(c as char).is_whitespace() } else { !js[i..].chars().next().is_some_and(char::is_whitespace) } {
            line_start = false;
        }
        let (id, len) = at(i);
        // (After `.` a property, except after `...`, a spread.)
        if id && !prev_ident && (dots == 0 || dots >= 3) {
            let start = i;
            while i < b.len() {
                let (id, len) = at(i);
                if !id {
                    break;
                }
                i += len;
            }
            let word = &js[start..i];
            if (word == "B" || word == "W") && b.get(i) == Some(&b'.') {
                let mut j = i + 1;
                while j < b.len() {
                    let (id, len) = at(j);
                    if !id {
                        break;
                    }
                    j += len;
                }
                out.push(format!("{}.{}", word, &js[i + 1..j]));
            }
            out.push(word.to_string());
            prev_ident = true;
            dots = 0;
        } else {
            prev_ident = id;
            dots = if c == b'.' { dots + 1 } else { 0 };
            i += len;
        }
    }
    out
}

/// `@mount` is no DOM event: the runtime's `$mount` handles it, and naming
/// it so in the program brings that part of the runtime into the bundle.
fn event_name(ev: &str) -> &str {
    if ev == "mount" {
        "$mount"
    } else {
        ev
    }
}

/// Strips comments and unnecessary horizontal whitespace from JavaScript while preserving ASI
/// newlines, strings, regexes, and template literals.
fn compact_js(js: &str, out: &mut String) {
    let b = js.as_bytes();
    let len = b.len();
    let mut i = 0;
    let mut templates: Vec<Option<u32>> = Vec::new();
    let mut prev = b'\n';
    let mut space = false;
    let mut line_nonws = false;
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    let emit_sep = |out: &mut String, prev: u8, next: u8, space: bool, is_word: &dyn Fn(u8) -> bool| {
        if space
            && ((is_word(prev) && is_word(next))
                || (prev == b'+' && next == b'+')
                || (prev == b'-' && next == b'-')
                || (prev == b'/' && matches!(next, b'/' | b'*'))
                || (prev.is_ascii_digit() && next == b'.'))
        {
            out.push(' ');
        }
    };
    while i < len {
        match templates.last_mut() {
            Some(None) => {
                let c = b[i];
                if c == b'\\' && i + 1 < len {
                    let next = i + if b[i + 1] < 0x80 { 2 } else { 1 + js[i + 1..].chars().next().map_or(1, char::len_utf8) };
                    out.push_str(&js[i..next]);
                    i = next;
                    prev = b'x';
                    continue;
                }
                if c == b'`' {
                    out.push('`');
                    templates.pop();
                    prev = b'`';
                    space = false;
                    line_nonws = true;
                    i += 1;
                    continue;
                }
                if c == b'$' && i + 1 < len && b[i + 1] == b'{' {
                    out.push_str("${");
                    *templates.last_mut().unwrap() = Some(0);
                    prev = b'{';
                    space = false;
                    line_nonws = true;
                    i += 2;
                    continue;
                }
                let ch_len = if c < 0x80 { 1 } else { js[i..].chars().next().map_or(1, char::len_utf8) };
                out.push_str(&js[i..i + ch_len]);
                if c == b'\n' {
                    line_nonws = false;
                    prev = b'\n';
                } else {
                    line_nonws = true;
                    prev = c;
                }
                i += ch_len;
                continue;
            }
            Some(Some(depth)) if b[i] == b'}' => {
                out.push('}');
                if *depth == 0 {
                    *templates.last_mut().unwrap() = None;
                    prev = b'}';
                } else {
                    *depth -= 1;
                    prev = b'}';
                }
                space = false;
                line_nonws = true;
                i += 1;
                continue;
            }
            Some(Some(depth)) if b[i] == b'{' => {
                out.push('{');
                *depth += 1;
                prev = b'{';
                space = false;
                line_nonws = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        let c = b[i];
        match c {
            b'\r' => {
                i += 1;
            }
            b'\n' => {
                if line_nonws && !matches!(prev, b';' | b'{' | b',') {
                    out.push('\n');
                    prev = b'\n';
                }
                space = false;
                line_nonws = false;
                i += 1;
            }
            b' ' | b'\t' => {
                if line_nonws {
                    space = true;
                }
                i += 1;
            }
            b'/' if i + 1 < len && b[i + 1] == b'/' => {
                i += 2;
                while i < len && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < len && b[i + 1] == b'*' => {
                let mut nl = false;
                i += 2;
                while i + 1 < len && !(b[i] == b'*' && b[i + 1] == b'/') {
                    if b[i] == b'\n' {
                        nl = true;
                    }
                    i += 1;
                }
                i = (i + 2).min(len);
                if nl && line_nonws && !matches!(prev, b';' | b'{' | b',') {
                    out.push('\n');
                    prev = b'\n';
                    space = false;
                    line_nonws = false;
                } else if line_nonws {
                    space = true;
                }
            }
            b'"' | b'\'' => {
                emit_sep(out, prev, c, space, &is_word);
                let start = i;
                i += 1;
                while i < len && b[i] != c {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                if i < len {
                    i += 1;
                }
                out.push_str(&js[start..i]);
                prev = c;
                space = false;
                line_nonws = true;
            }
            b'`' => {
                emit_sep(out, prev, b'`', space, &is_word);
                out.push('`');
                templates.push(None);
                prev = b'`';
                space = false;
                line_nonws = true;
                i += 1;
            }
            b'/' if matches!(prev, b'(' | b',' | b'=' | b':' | b'[' | b'!' | b'&' | b'|' | b'?' | b'{' | b'}' | b';' | b'+' | b'-' | b'*' | b'%' | b'<' | b'>' | b'~' | b'^' | b'\n')
                || after_keyword(out.as_bytes()) =>
            {
                emit_sep(out, prev, b'/', space, &is_word);
                let start = i;
                i += 1;
                let mut class = false;
                while i < len && (class || b[i] != b'/') {
                    if b[i] == b'\\' && i + 1 < len {
                        i += 2;
                        continue;
                    }
                    if b[i] == b'[' {
                        class = true;
                    } else if b[i] == b']' {
                        class = false;
                    }
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
                out.push_str(&js[start..i]);
                prev = b'/';
                space = false;
                line_nonws = true;
            }
            _ => {
                emit_sep(out, prev, c, space, &is_word);
                let ch_len = if c < 0x80 { 1 } else { js[i..].chars().next().map_or(1, char::len_utf8) };
                out.push_str(&js[i..i + ch_len]);
                prev = if ch_len == 1 { c } else { b'x' };
                space = false;
                line_nonws = true;
                i += ch_len;
            }
        }
    }
    if !out.is_empty() && !out.ends_with('\n') && !matches!(prev, b';' | b'}') {
        out.push('\n');
    }
}

#[cfg(test)]
mod page_deny_tests {
    /// `PAGE_DENY` is the runtime's `FOREIGN_DENY`, name for name (FEEDBACK124.md, Q-2016; branch
    /// feedback123-130).
    #[test]
    fn the_list_is_the_runtimes() {
        let from = super::RUNTIME.find("const FOREIGN_DENY = [").expect("the runtime's list");
        let list = &super::RUNTIME[from..];
        let list = &list[list.find('[').unwrap() + 1..list.find("];").unwrap()];
        let names: Vec<&str> = list.split(',').map(|n| n.trim().trim_matches('"')).filter(|n| !n.is_empty()).collect();
        assert_eq!(names, super::PAGE_DENY);
        // What `js_path_problem` refuses as text run as code is refused of any object too.
        for n in super::TEXT_AS_CODE {
            assert!(super::PAGE_DENY.contains(n), "{}", n);
        }
    }
}

/// Drops comment lines, blank lines and indentation.
#[cfg(test)]
fn minify_into(js: &str, out: &mut String) {
    let mut scan = Scan::default();
    for line in js.lines() {
        let t = line.trim();
        if scan.code() && (t.is_empty() || t.starts_with("//")) {
            continue;
        }
        out.push_str(if scan.code() { t } else { line });
        // A newline after `;`, `{` or `,` in code changes nothing: the
        // statement there is ended, or goes on, either way.
        if !(scan.line(t) && t.ends_with([';', '{', ','])) {
            out.push('\n');
        }
    }
}

/// Whether code ends with a keyword after which `/` starts a regular
/// expression (`return /x/`), not a division.
fn after_keyword(code: &[u8]) -> bool {
    let t = std::str::from_utf8(code).unwrap_or("").trim_end();
    let word = t.rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).next().unwrap_or("");
    matches!(word, "return" | "typeof" | "case" | "in" | "of" | "delete" | "void" | "throw" | "new" | "else" | "do" | "yield" | "await")
}

/// Where a scan of JavaScript is at the end of a line: in code (and how
/// many `${` of templates deep), or inside a template that goes on.
#[cfg(test)]
#[derive(Default)]
struct Scan {
    /// Template literals open, innermost last: the brace depth inside each
    /// one's current `${...}`, or None while in its text.
    templates: Vec<Option<u32>>,
}

#[cfg(test)]
impl Scan {
    fn code(&self) -> bool {
        self.templates.is_empty()
    }

    /// Scans a line; whether it ends in code, outside any string, template,
    /// regular expression or comment, and the scan is sure of it. A
    /// comment, or a `/` it cannot place, makes it unsure.
    fn line(&mut self, l: &str) -> bool {
        let b = l.as_bytes();
        let mut i = 0;
        // The last character of code before here, to tell a regular
        // expression's `/` from a division's.
        let mut prev = b' ';
        while i < b.len() {
            let c = b[i];
            match self.templates.last_mut() {
                // A template's text.
                Some(None) => {
                    match c {
                        b'\\' => i += 1,
                        b'`' => {
                            self.templates.pop();
                            prev = b'`';
                        }
                        b'$' if b.get(i + 1) == Some(&b'{') => {
                            *self.templates.last_mut().unwrap() = Some(0);
                            i += 1;
                            prev = b'{';
                        }
                        _ => {}
                    }
                    i += 1;
                    continue;
                }
                Some(Some(depth)) if c == b'}' => {
                    if *depth == 0 {
                        *self.templates.last_mut().unwrap() = None;
                    } else {
                        *depth -= 1;
                    }
                    prev = b'}';
                    i += 1;
                    continue;
                }
                Some(Some(depth)) if c == b'{' => {
                    *depth += 1;
                    prev = b'{';
                    i += 1;
                    continue;
                }
                _ => {}
            }
            match c {
                b'"' | b'\'' => {
                    i += 1;
                    while i < b.len() && b[i] != c {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    if i >= b.len() {
                        return false;
                    }
                    prev = c;
                }
                b'`' => self.templates.push(None),
                b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => return false,
                b'/' if b"(,=:[!&|?{};+-*%<>~^".contains(&prev) || prev == b' ' && i == 0 || after_keyword(&b[..i]) => {
                    // A regular expression, to its closing `/`.
                    let mut class = false;
                    i += 1;
                    while i < b.len() && (class || b[i] != b'/') {
                        match b[i] {
                            b'\\' => i += 1,
                            b'[' => class = true,
                            b']' => class = false,
                            _ => {}
                        }
                        i += 1;
                    }
                    if i >= b.len() {
                        return false;
                    }
                    prev = b'/';
                }
                b'/' if prev.is_ascii_alphanumeric() || b")]}_$\"'`".contains(&prev) => prev = b'/',
                b'/' => return false,
                b' ' | b'\t' => {}
                _ => prev = c,
            }
            i += 1;
        }
        self.code()
    }
}

/// What a name refers to inside compiled code.
#[derive(Clone)]
enum Local {
    /// A variable, with its JS name; `Some(async)` when it holds a known function.
    Var(String, Option<bool>),
    /// Component state: a signal, read `x.v` and set with `x.set(v)`.
    State(String),
    /// Slot-compiled component state: stored directly on `$s["name"]`.
    SlotState(String),
    /// What follows state (a memo, a row's item): read `x.v`.
    Reactive(String),
    /// A component's or view's parameter, read from its props: `$p.name`.
    Prop(String),
    /// A local `fn` written further down its block, kept under its name after a NUL
    /// (`later_key`), so that no read by name meets it: only the code of another local `fn`
    /// finds it (`Compiler::later_use`). Its JS name is made at its first use, or at its line
    /// (FEEDBACK132.md, Q-2172, decided 2026-12-17; branch feedback132).
    Later(Option<String>, *const FnDef),
}

/// The key a local `fn` written below is kept under in its block's scope (`Local::Later`).
fn later_key(name: &str) -> String {
    format!("\0{}", name)
}

struct FnCtx {
    scopes: Vec<HashMap<String, Local>>,
    temps: usize,
    is_async: bool,
    needs_async: bool,
    /// The component or view being compiled, for error messages and `state` rules.
    component: Option<String>,
    /// A view's code (props, no state).
    view: bool,
    /// `state` was declared ahead of the code (a body made again whole).
    hoisted: bool,
    /// A `state` initializer's code, which the server runs as it renders.
    state_init: bool,
    /// The function written in an `@event` or `@mount` attribute itself, not
    /// one inside it: a Promise its `js(...)` gives is waited for here.
    waits_js: bool,
    /// In a function that waits: the states it sets with an answer, each with the temp holding the
    /// claim it takes on that state, and its waits and those sets in the order written (see
    /// `Stmt::Assign` and `claimed`; FEEDBACK55.md, Q-800; branch feedback55).
    claims: Vec<(String, String)>,
    marks: Vec<Mark>,
    answers: Answers,
    /// A local `fn`'s own code (`Stmt::Fn`), not a lambda's: inside it, the `fn`s written below
    /// in the blocks around it are found (`Local::Later`).
    named: bool,
    /// A `fn` of this code that another used above its line turned out to wait: the code is
    /// compiled again, with that known (`Compiler::later_async`).
    redo: bool,
    /// While a local `fn` of this code is still below: each local `fn` here with the functions
    /// of this code it names, by their JS names, so that one found to give an answer makes
    /// those that name it give it too (`later_gives`).
    refs: Vec<(String, String)>,
    /// In development, the function this code is, as JavaScript: its name, or a number for one
    /// with none. Whose call has claimed a state, and whose set gives way to it (`claimed`,
    /// `W.gave`; FEEDBACK132.md, Q-2171, decided 2026-12-17; branch feedback132). No line: one
    /// added above would change this code, and `--watch` put it in the page again.
    who: Option<String>,
}

/// What a function that waits knows of the answers it waited for (see `answer_in`; FEEDBACK55.md,
/// Q-800; branch feedback55).
#[derive(Default)]
struct Answers {
    /// The variables (by their JS names) holding an answer, each with the first wait it came from.
    held: HashMap<String, usize>,
    /// This function's variables a function inside it gives an answer to, each with the marks there
    /// were when that function was written: the answer is in once a wait after that is over.
    by_closure: HashMap<String, usize>,
    /// The first wait whose answer decides the branch being compiled.
    decided: Option<usize>,
    /// The first wait whose answer may have left the function, for all that comes after.
    left: Option<usize>,
    /// The states it has folded after a wait, in order, and how many of those came before the
    /// branch being compiled, and before the last place an answer may have left the function.
    folded: Vec<String>,
    folded_before: usize,
    folded_before_left: usize,
    /// Compiling markup whose waits have been worked out first (see `html`).
    in_html: bool,
}

/// The earlier of two waits, either or both perhaps none.
fn first_of(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

/// Whether `code` uses a temp (`$t0`), not a name that starts as one (`$text_7`, `$t1_7`).
fn uses_temp(code: &str) -> bool {
    code.match_indices("$t").any(|(i, _)| {
        let rest = &code[i + 2..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        digits > 0 && !rest[digits..].starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')
    })
}

/// Whether `e` can leave its function by itself (`return`, or `?`), not counting functions in it.
fn may_leave(e: &Expr) -> bool {
    let mut found = false;
    each_expr_in(
        e,
        &mut |x| match x {
            Expr::Try(_) => found = true,
            Expr::Block(ss) if ss.iter().any(|s| matches!(s, Stmt::Return(..))) => found = true,
            _ => {}
        },
        false,
    );
    found
}

/// In a function that waits: a wait (its number, its place among the marks), or a set of a state
/// with an answer (its claim, and the first wait whose answer it carries).
enum Mark {
    Wait(usize),
    Set(usize, usize),
}

/// Whether `name = e` (or `+=`, `-=`) folds the state into its new value: reads it.
fn folds(op: AssignOp, e: &Expr, name: &str) -> bool {
    if !matches!(op, AssignOp::Set) {
        return true;
    }
    let mut reads = false;
    each_expr_in(
        e,
        &mut |x| {
            if matches!(x, Expr::Ident(n, _) if n == name) {
                reads = true;
            }
        },
        true,
    );
    reads
}

/// What stands for the claims taken before wait `n`, until the function is compiled (`claimed`).
fn wait_mark(n: usize) -> String {
    format!("\u{1}C{}\u{1}", n)
}

enum Resolved {
    Local(String, Option<bool>),
    State(String),
    SlotState(String),
    Reactive(String),
    Prop(String),
    /// JS expression and whether calling it waits on the server.
    Global(String, bool),
}

struct Compiler<'a> {
    it: &'a Interp,
    /// What each function's draw reads and does, worked out once for the program (see `draw_facts`).
    facts: Facts,
    /// A long list of page states a component reads, by the first component given it (its name and
    /// JavaScript name): one that reads the same refers to that one's (see `draw_facts`).
    fact_lists: HashMap<usize, (usize, String)>,
    /// Each reference written to another's list: where the def that refers is and where the one it
    /// names (see `fact_refs_ok`).
    fact_refs: Vec<(usize, usize, String)>,
    /// The translation keys the code can ask `t` for: each written out, or the start of one
    /// made from parts (`sec.*`); `None` when one is worked out some other way. A page then
    /// carries only those (FEEDBACK30.md, Q-372; branch feedback27-35-fixes).
    t_keys: Option<Vec<String>>,
    /// The page states the code reads, each once, in the order first read: what a page carries of
    /// them (FEEDBACK75.md, Q-1058; branch feedback75).
    states: Vec<String>,
    /// The lambda an `@event` or `@mount` attribute is, while it compiles (by
    /// its definition, which both of `function`'s passes see).
    handler: Option<*const FnDef>,
    /// Compiling what `.then`, `.catch` or `.finally` is called on: a Promise
    /// is wanted there, not what it gives.
    keep_promise: bool,
    /// Expressions already worked out, by what holds their value: a wait taken out of a fold or of
    /// markup, to come first (see `fold_parts` and `html`; FEEDBACK55.md, Q-800; branch feedback55).
    hoisted: HashMap<*const Expr, String>,
    /// `let` functions that wait for what `js(...)` gives, as a handler
    /// does: a component's own (unless its markup calls them, which cannot
    /// wait) and those written inside a handler (FEEDBACK18.md, Q-102;
    /// branch feedback18-fixes).
    waiting: HashSet<*const FnDef>,
    /// How many local `fn`s wait for their line in the code being compiled (`Local::Later`): 0
    /// in most code, and no name is asked twice (FEEDBACK132.md, Q-2172; branch feedback132).
    later: usize,
    /// Those found to wait on the server after a function above them had used them as one that
    /// does not: known from then on, wherever the code is compiled again.
    later_async: HashSet<*const FnDef>,
    /// Those a function above them used as one that does not wait, until their line says.
    later_assumed: HashSet<*const FnDef>,
    /// While one waits for its line: each local `fn` whose own code calls another of them as one
    /// that does not wait, as the called one's JS name, its own and itself. One that turns out
    /// to wait makes all of these wait, and those that call them: known at once, or a chain of
    /// 400 was compiled 400 times, 6 seconds (`later_waits`).
    later_calls: Vec<(String, String, *const FnDef)>,
    /// The local `fn`s being compiled, the outermost first: each with how many functions deep
    /// its block is (its place among `ctxs`) and its JS name.
    local_fns: Vec<(usize, String, *const FnDef)>,
    /// For each component being compiled, the names its code calls where it
    /// cannot wait: in markup, outside any function.
    sync_calls: Vec<HashSet<String>>,
    known: Arc<Known>,
    defs: Vec<String>,
    /// Templates (see `block` in the runtime), emitted before everything else.
    blocks: Vec<String>,
    /// Names the component being compiled assigns somewhere: its `let`s of
    /// them stay variables.
    mutable: HashSet<String>,
    /// Whether what was just compiled reads something that can change
    /// (state, a memo, a prop, a row's item, `url()`, the component's own
    /// functions): then it is made a memo, an effect or a hole that follows.
    reactive: bool,
    /// The row signal of the `for` row whose template is being compiled
    /// (`row` until that template takes it, `cur_row` while it is
    /// compiled), what the hole being compiled read (`read_log`: signals'
    /// JS, "*" for what may read anything), and which of the template's
    /// values read nothing but the row (`row_mask`): those the row updates
    /// itself, without an effect each (see `direct` in the runtime).
    row: Option<String>,
    cur_row: Option<String>,
    read_log: Option<Vec<String>>,
    row_mask: u32,
    /// Whether the name just resolved belongs to a component's (or view's) code.
    last_here: bool,
    /// Views whose `<Name/>` form (code once, props as getters) is made.
    views: HashSet<String>,
    view_defs: Vec<String>,
    /// Globals compiled (or being compiled): JS name and whether they are async.
    globals: HashMap<String, (String, bool)>,
    ctxs: Vec<FnCtx>,
    counter: usize,
    /// The component or the program's function being compiled, whose names `plain` reads
    /// (FEEDBACK132.md, Q-2174; branch feedback132).
    root: Option<Arc<FnDef>>,
    /// In development, the functions with no name met so far in this definition (`FnCtx::who`).
    unnamed: u32,
    line: u32,
    /// The component or function being compiled, for error messages.
    what: String,
    /// The file it is written in, so an error names that file and not the
    /// program's main one (FEEDBACK18.md, Q-101; branch feedback18-fixes).
    file: Option<std::sync::Arc<str>>,
    /// The program's own types whose shapes are in the bundle (`W.type`).
    types: HashSet<String>,
    /// Whether statements are marked with the line they come from (see `DEV`).
    dev: bool,
    /// The next `function` is a top-level one, `G[name]` (`fn_top`), and the one being compiled is
    /// (`cur_top`): its arity errors read its signature from its `W.meta` (FEEDBACK108.md, Q-1633;
    /// branch feedback107-109).
    fn_top: bool,
    cur_top: bool,
    /// The name the program calls the next `function` by, where it is not its own (`use two as
    /// one`), and the one being compiled's: its arity errors say it, as `quillo check` does
    /// (FEEDBACK108.md, Q-1633's second review; branch feedback107-109).
    fn_called: Option<String>,
    cur_called: Option<String>,
    /// The program's `let`s by name (`definition`), its files' names, and what made each value of
    /// the server's (`private_err`), found once a compile.
    let_index: std::cell::OnceCell<HashMap<String, Option<(usize, usize)>>>,
    let_files: std::cell::OnceCell<Vec<Option<Arc<str>>>>,
    traced: std::cell::RefCell<HashMap<String, (PrivateAt, Option<String>)>>,
    /// The calls that brought what is compiled to the browser, from the outermost: who called
    /// (`what` as it was then), in which file, at which line. An error in a helper says them as
    /// `quillo check` does (FEEDBACK108.md, Q-1690 and Q-1692; branch feedback107-109).
    via: Vec<(String, Option<std::sync::Arc<str>>, u32)>,
    /// What is compiled is a top-level `let`'s value, whose functions run in the browser (see
    /// `global_made`), for `reach_err` to say so.
    made: bool,
    /// Dynamic HTML attribute outside standard scalar attributes (needs `JSON_ATTR`).
    uses_json_attr: bool,
    /// Component names compiled as deferred lazy ESM chunks (`hash -> url`).
    lazy_chunks: HashMap<String, String>,
}

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn ty_js(ty: &Option<Ty>) -> String {
    match ty {
        Some(t) => format!("[{}], {}", t.names.iter().map(|n| js_str(n)).collect::<Vec<_>>().join(", "), t.optional),
        None => "null, false".into(),
    }
}

fn collect_assigned(stmts: &[Stmt], out: &mut HashSet<String>) {
    for s in stmts {
        match s {
            Stmt::Assign(n, _, e, _) => {
                out.insert(n.to_string());
                expr_assigned(e, out);
            }
            Stmt::Let(_, e, _) | Stmt::Expr(e) | Stmt::State(_, e, _) => expr_assigned(e, out),
            Stmt::SetField(o, _, _, e, _) => {
                expr_assigned(o, out);
                expr_assigned(e, out)
            }
            Stmt::Return(Some(e), _) => expr_assigned(e, out),
            Stmt::Fn(d) => expr_assigned(&d.body, out),
            Stmt::Route(r) => expr_assigned(&r.body, out),
            Stmt::Use(..) | Stmt::Mount(..) | Stmt::Service(..) | Stmt::Type(_) | Stmt::Return(None, _) => {}
        }
    }
}

fn expr_assigned(e: &Expr, out: &mut HashSet<String>) {
    let mut f = |x: &Expr| expr_assigned(x, out);
    match e {
        Expr::Block(stmts) => collect_assigned(stmts, out),
        Expr::Lambda(d) => expr_assigned(&d.body, out),
        Expr::Lit(_) | Expr::Ident(..) => {}
        Expr::Template(parts) => {
            for p in parts {
                if let TPart::Expr(x) = p {
                    f(x)
                }
            }
        }
        Expr::List(xs) => xs.iter().for_each(f),
        Expr::Map(es) => es.iter().for_each(|(_, x)| f(x)),
        Expr::Unary(_, x, _) | Expr::Try(x) | Expr::Field(x, _, _) => f(x),
        Expr::Binary(_, a, b, _) | Expr::Coalesce(a, b) | Expr::Pipe(a, b, _) | Expr::Index(a, b, _) => {
            f(a);
            f(b)
        }
        Expr::Call(c, args, _) => {
            f(c);
            args.iter().for_each(f)
        }
        Expr::If(c, a, b) => {
            f(c);
            f(a);
            if let Some(b) = b {
                f(b)
            }
        }
        Expr::Match(s, arms, _) => {
            f(s);
            for a in arms {
                if let Some(g) = &a.guard {
                    expr_assigned(g, out)
                }
                expr_assigned(&a.body, out)
            }
        }
        Expr::For(_, i, b, _) | Expr::While(i, b, _) => {
            f(i);
            f(b)
        }
        Expr::Reply(s, b, _) => {
            f(s);
            if let Some(b) = b {
                f(b)
            }
        }
        Expr::Html(el, _) => html_assigned(el, out),
    }
}

/// The names a component's code calls where it cannot wait (outside any
/// function: its markup, its state's initializers), and what the `let`
/// functions among them call in turn (FEEDBACK18.md, Q-102; branch
/// feedback18-fixes).
fn sync_called(body: &Expr) -> HashSet<String> {
    fn calls(e: &Expr, out: &mut HashSet<String>) {
        each_expr_in(e, &mut |x| match x {
            Expr::Call(c, _, _) => {
                if let Expr::Ident(n, _) = &**c {
                    out.insert(n.to_string());
                }
            }
            Expr::Pipe(_, b, _) => {
                if let Expr::Ident(n, _) = &**b {
                    out.insert(n.to_string());
                }
            }
            _ => {}
        }, false);
    }
    let mut lets: HashMap<&str, &FnDef> = HashMap::new();
    if let Expr::Block(ss) = body {
        for st in ss {
            if let Stmt::Let(Pattern::Bind(n), Expr::Lambda(d), _) = st {
                lets.insert(n.as_str(), &**d);
            }
        }
    }
    let mut out = HashSet::new();
    calls(body, &mut out);
    let mut done: HashSet<String> = HashSet::new();
    loop {
        let todo: Vec<String> = out.iter().filter(|n| lets.contains_key(n.as_str()) && !done.contains(*n)).cloned().collect();
        if todo.is_empty() {
            break;
        }
        for n in todo {
            calls(&lets[n.as_str()].body, &mut out);
            done.insert(n);
        }
    }
    out
}

/// Whether `let name = e` reads `name` only in the functions in `e`, which run after it is
/// set: a callback using the handle its call gives (FEEDBACK66.md, Q-950; branch feedback66).
/// Not when `e` reads it outside them too: that `name` is the one before (`let x = f(x, ...)`).
fn named_in_own_fns(name: &str, e: &Expr) -> bool {
    if matches!(e, Expr::Lambda(_)) {
        return false;
    }
    let reads = |fns| {
        let mut found = false;
        each_expr_in(e, &mut |x| found |= matches!(x, Expr::Ident(i, _) if i.as_str() == name), fns);
        found
    };
    reads(true) && !reads(false)
}

/// Whether a component's body is made again whole when what it read changes, its state kept
/// (`setup_inner`): it can return early (a `return` or a `?` in it, outside its functions), or it
/// changes, on a line of its own, a name that is not one of its states (a `let`, a prop). Then each
/// of its lines runs again, an assignment to a state too, which `quillo check`'s run-once warning
/// asks here, so the two cannot differ (FEEDBACK90.md, Q-1401; branch feedback86-89).
pub(crate) fn runs_again_whole(body: &Expr) -> bool {
    let mut exits = false;
    let mut changed = HashSet::new();
    each_expr_in(
        body,
        &mut |e| match e {
            Expr::Try(_) => exits = true,
            Expr::Block(ss) => {
                for st in ss {
                    match st {
                        Stmt::Return(..) => exits = true,
                        Stmt::Assign(n, ..) => {
                            changed.insert(n.clone());
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        },
        false,
    );
    let states: HashSet<&String> = match body {
        Expr::Block(ss) => ss.iter().filter_map(|st| if let Stmt::State(n, ..) = st { Some(n) } else { None }).collect(),
        _ => HashSet::new(),
    };
    exits || changed.iter().any(|n| !states.iter().any(|s| s.as_str() == n.as_str()))
}

/// Calls `f` on `e` and every expression inside it.
pub(crate) fn each_expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    each_expr_in(e, f, true)
}

/// The same; with `fns` false, not inside the functions in it.
pub(crate) fn each_expr_in(e: &Expr, f: &mut dyn FnMut(&Expr), fns: bool) {
    f(e);
    let stmts = |ss: &[Stmt], f: &mut dyn FnMut(&Expr)| {
        for st in ss {
            match st {
                Stmt::Let(_, x, _) | Stmt::Assign(_, _, x, _) | Stmt::Expr(x) | Stmt::State(_, x, _) | Stmt::Return(Some(x), _) => {
                    each_expr_in(x, f, fns)
                }
                Stmt::SetField(o, _, _, x, _) => {
                    each_expr_in(o, f, fns);
                    each_expr_in(x, f, fns)
                }
                Stmt::Fn(d) if fns => each_expr_in(&d.body, f, fns),
                Stmt::Fn(_) => {}
                Stmt::Route(r) => each_expr_in(&r.body, f, fns),
                Stmt::Use(..) | Stmt::Mount(..) | Stmt::Service(..) | Stmt::Type(_) | Stmt::Return(None, _) => {}
            }
        }
    };
    match e {
        Expr::Block(ss) => stmts(ss, f),
        Expr::Lambda(d) if fns => each_expr_in(&d.body, f, fns),
        Expr::Lambda(_) => {}
        Expr::Lit(_) | Expr::Ident(..) => {}
        Expr::Template(parts) => parts.iter().for_each(|p| if let TPart::Expr(x) = p { each_expr_in(x, f, fns) }),
        Expr::List(xs) => xs.iter().for_each(|x| each_expr_in(x, f, fns)),
        Expr::Map(es) => es.iter().for_each(|(_, x)| each_expr_in(x, f, fns)),
        Expr::Unary(_, x, _) | Expr::Try(x) | Expr::Field(x, _, _) => each_expr_in(x, f, fns),
        Expr::Binary(_, a, b, _) | Expr::Coalesce(a, b) | Expr::Pipe(a, b, _) | Expr::Index(a, b, _) => {
            each_expr_in(a, f, fns);
            each_expr_in(b, f, fns)
        }
        Expr::Call(c, args, _) => {
            each_expr_in(c, f, fns);
            args.iter().for_each(|x| each_expr_in(x, f, fns))
        }
        Expr::If(c, a, b) => {
            each_expr_in(c, f, fns);
            each_expr_in(a, f, fns);
            if let Some(b) = b {
                each_expr_in(b, f, fns)
            }
        }
        Expr::Match(x, arms, _) => {
            each_expr_in(x, f, fns);
            for a in arms {
                if let Some(g) = &a.guard {
                    each_expr_in(g, f, fns)
                }
                each_expr_in(&a.body, f, fns)
            }
        }
        Expr::For(_, i, b, _) | Expr::While(i, b, _) => {
            each_expr_in(i, f, fns);
            each_expr_in(b, f, fns)
        }
        Expr::Reply(x, b, _) => {
            each_expr_in(x, f, fns);
            if let Some(b) = b {
                each_expr_in(b, f, fns)
            }
        }
        Expr::Html(el, _) => each_html_expr(el, f, fns),
    }
}

/// Whether `body` can leave its function early (`return`, or `?` on an
/// error), which compiled code does by throwing `W.Ret`; a function whose
/// body cannot needs no catch. (Functions inside count too: it errs on the
/// side of a catch.)
fn leaves_early(body: &Expr) -> bool {
    let mut found = false;
    each_expr(body, &mut |e| match e {
        Expr::Try(_) => found = true,
        Expr::Block(ss) if ss.iter().any(|s| matches!(s, Stmt::Return(..))) => found = true,
        _ => {}
    });
    found
}

fn each_html_expr(el: &HtmlEl, f: &mut dyn FnMut(&Expr), fns: bool) {
    for x in el.id.iter().chain(el.classes.iter()) {
        each_expr_in(x, f, fns)
    }
    for (_, v) in &el.attrs {
        if let AttrVal::Expr(x) | AttrVal::Spread(x) = v {
            each_expr_in(x, f, fns)
        }
    }
    for c in &el.children {
        match c {
            HtmlChild::El(e) => each_html_expr(e, f, fns),
            HtmlChild::Expr(x) => each_expr_in(x, f, fns),
        }
    }
}

/// What `each_free` meets: an expression (an identifier only where nothing around it binds its
/// name), a name assigned that nothing binds, or an element's tag.
pub(crate) enum Met<'a> {
    Expr(&'a Expr),
    /// A name assigned, and the line of its assignment (FEEDBACK108.md, Q-1622, found in review;
    /// branch feedback107-109).
    Assigned(&'a str, u32),
    Tag(&'a str),
}

/// The names bound around an expression as `each_free` walks it: in the order bound, so that a
/// scope's are let go of at its end, and, past a few, kept by their hashes, so that whether a name
/// is bound is one look-up. Each name used was looked for among all those bound: a function of
/// 100,000 `let`s took 7.5 s to check or load, where 0.8.8 took 0.14 s, and a confined check of
/// 850 KB 23.7 s past its 2 s (FEEDBACK75.md follow-up found by 0.8.9's coverage, Q-1127; branch
/// feedback75).
#[derive(Default, Clone)]
pub(crate) struct Bound {
    names: Vec<String>,
    /// Past `BOUND_LISTED` names: the last bound of each hash of a name, and for each name the one
    /// bound before it with its hash (`NONE` for none), so that a name is looked for among those of
    /// its hash alone, and no name is kept twice.
    last: Option<HashMap<u64, u32, crate::value::BuildFx>>,
    before: Vec<u32>,
    /// How deep `each_free` is, through its helpers too (FEEDBACK113.md, Q-1793; branch
    /// feedback113).
    depth: u32,
    /// The `fn`s of the blocks being walked, each with how many local `fn`s deep its block is:
    /// bound inside a local `fn` of its block, written above it or not, as the functions of a
    /// block name each other whatever their order (FEEDBACK132.md, Q-2172; branch
    /// feedback132). Not in the block's own lines above it, nor a lambda's there.
    below: Vec<(String, u32)>,
    /// How many local `fn`s deep the walk is.
    in_fn: u32,
}

/// How many names `Bound` looks through one by one before it keeps them by their hashes.
const BOUND_LISTED: usize = 16;
const NONE: u32 = u32::MAX;

fn name_hash(n: &str) -> u64 {
    use std::hash::BuildHasher;
    crate::value::BuildFx::default().hash_one(n)
}

impl Bound {
    pub(crate) fn new() -> Bound {
        Bound::default()
    }

    /// These names bound, in order.
    pub(crate) fn of(names: impl IntoIterator<Item = String>) -> Bound {
        let mut b = Bound::default();
        names.into_iter().for_each(|n| b.push(n));
        b
    }

    /// These names bound, and `more` after them: a function's parameters where it is written
    /// (FEEDBACK113.md, Q-1792; branch feedback113).
    pub(crate) fn and(&self, more: impl IntoIterator<Item = String>) -> Bound {
        let mut b = self.clone();
        more.into_iter().for_each(|n| b.push(n));
        b
    }

    /// Whether `n` is bound.
    pub(crate) fn has(&self, n: &str) -> bool {
        if !self.below.is_empty() && self.below.iter().any(|(b, d)| *d < self.in_fn && b == n) {
            return true;
        }
        let Some(last) = &self.last else { return self.names.iter().any(|b| b == n) };
        let mut i = last.get(&name_hash(n)).copied().unwrap_or(NONE);
        while i != NONE {
            if self.names[i as usize] == n {
                return true;
            }
            i = self.before[i as usize];
        }
        false
    }

    fn len(&self) -> usize {
        self.names.len()
    }

    fn push(&mut self, n: String) {
        if self.last.is_none() && self.names.len() >= BOUND_LISTED {
            let mut last: HashMap<u64, u32, crate::value::BuildFx> = HashMap::default();
            self.before = self.names.iter().enumerate().map(|(i, m)| last.insert(name_hash(m), i as u32).unwrap_or(NONE)).collect();
            self.last = Some(last);
        }
        if let Some(last) = &mut self.last {
            self.before.push(last.insert(name_hash(&n), self.names.len() as u32).unwrap_or(NONE));
        }
        self.names.push(n);
    }

    /// The names bound since there were `at`, let go of: the last of each hash is always the one
    /// let go of first.
    fn truncate(&mut self, at: usize) {
        if let Some(last) = &mut self.last {
            while self.names.len() > at {
                let n = self.names.pop().expect("a name");
                let h = name_hash(&n);
                match self.before.pop().expect("its place") {
                    NONE => last.remove(&h),
                    i => last.insert(h, i),
                };
            }
        } else {
            self.names.truncate(at);
        }
    }
}

/// As `each_expr_in`, with the names bound around each expression: a function's and a lambda's
/// parameters, a `let`, a `state` or a `fn` in a block, a loop's and an arm's pattern. An identifier
/// one of them binds is not met, so a lambda's `args` or a loop's `me` is not the builtin or the
/// global of that name (FEEDBACK75.md, Q-1063 and Q-1058, review; branch feedback75). `bound` is
/// as it was when it returns.
pub(crate) fn each_free<'a>(e: &'a Expr, fns: bool, bound: &mut Bound, f: &mut dyn FnMut(Met<'a>, &Bound)) {
    // Every 8th level, through the helpers too (`bound` goes everywhere the walk does), goes on
    // more stack when this one runs low: a program nested as deep as the parser takes
    // (`[[...1...]][0][0]...`) overflowed 512 KiB in a debug build (FEEDBACK113.md, Q-1793; branch
    // feedback113). A thread-local counter cost 0.27% of checking the website; a field, nothing
    // measurable.
    bound.depth += 1;
    if bound.depth % 8 == 0 {
        crate::stack::maybe_grow(256 << 10, 4 << 20, || each_free_here(e, fns, bound, f));
    } else {
        each_free_here(e, fns, bound, f);
    }
    bound.depth -= 1;
}

/// `each_free`'s one level.
fn each_free_here<'a>(e: &'a Expr, fns: bool, bound: &mut Bound, f: &mut dyn FnMut(Met<'a>, &Bound)) {
    match e {
        Expr::Ident(n, _) => {
            if !bound.has(n.as_str()) {
                f(Met::Expr(e), bound)
            }
            return;
        }
        _ => f(Met::Expr(e), bound),
    }
    match e {
        Expr::Block(ss) => {
            let at = bound.len();
            free_stmts(ss, fns, bound, f);
            bound.truncate(at);
        }
        Expr::Lambda(d) if fns => free_fn(d, bound, f),
        Expr::Lambda(_) | Expr::Lit(_) | Expr::Ident(..) => {}
        Expr::Template(parts) => parts.iter().for_each(|p| if let TPart::Expr(x) = p { each_free(x, fns, bound, f) }),
        Expr::List(xs) => xs.iter().for_each(|x| each_free(x, fns, bound, f)),
        Expr::Map(es) => es.iter().for_each(|(_, x)| each_free(x, fns, bound, f)),
        Expr::Unary(_, x, _) | Expr::Try(x) | Expr::Field(x, _, _) => each_free(x, fns, bound, f),
        Expr::Binary(_, a, b, _) | Expr::Coalesce(a, b) | Expr::Pipe(a, b, _) | Expr::Index(a, b, _) => {
            each_free(a, fns, bound, f);
            each_free(b, fns, bound, f)
        }
        Expr::Call(c, args, _) => {
            each_free(c, fns, bound, f);
            let skip_js_name = matches!(&**c, Expr::Ident(n, _) if (n == "js" || n == "js_new") && !bound.has(n.as_str()))
                && args.first().and_then(crate::check::dotted_js_name).is_some_and(|(root, _)| !bound.has(root));
            for (i, x) in args.iter().enumerate() {
                if !(i == 0 && skip_js_name) {
                    each_free(x, fns, bound, f);
                }
            }
        }
        Expr::If(c, a, b) => {
            each_free(c, fns, bound, f);
            each_free(a, fns, bound, f);
            if let Some(b) = b {
                each_free(b, fns, bound, f)
            }
        }
        Expr::Match(x, arms, _) => {
            each_free(x, fns, bound, f);
            for a in arms {
                let at = bound.len();
                free_pattern(&a.pat, fns, bound, f);
                bind_pattern(&a.pat, bound);
                if let Some(g) = &a.guard {
                    each_free(g, fns, bound, f)
                }
                each_free(&a.body, fns, bound, f);
                bound.truncate(at);
            }
        }
        Expr::For(p, i, b, _) => {
            each_free(i, fns, bound, f);
            let at = bound.len();
            free_pattern(p, fns, bound, f);
            bind_pattern(p, bound);
            each_free(b, fns, bound, f);
            bound.truncate(at);
        }
        Expr::While(i, b, _) => {
            each_free(i, fns, bound, f);
            each_free(b, fns, bound, f)
        }
        Expr::Reply(x, b, _) => {
            each_free(x, fns, bound, f);
            if let Some(b) = b {
                each_free(b, fns, bound, f)
            }
        }
        Expr::Html(el, _) => free_html(el, fns, bound, f),
    }
}

/// A function's body with its parameters bound, their defaults first, as `each_free` does.
pub(crate) fn free_fn<'a>(d: &'a FnDef, bound: &mut Bound, f: &mut dyn FnMut(Met<'a>, &Bound)) {
    let at = bound.len();
    for p in &d.params {
        if let Some(x) = &p.default {
            each_free(x, true, bound, f)
        }
        bound.push(p.name.to_string());
    }
    each_free(&d.body, true, bound, f);
    bound.truncate(at);
}

fn free_stmts<'a>(ss: &'a [Stmt], fns: bool, bound: &mut Bound, f: &mut dyn FnMut(Met<'a>, &Bound)) {
    // The block's own `fn`s: bound in each other's code whatever their order (`Bound::below`).
    let below = bound.below.len();
    if fns {
        for st in ss {
            if let Stmt::Fn(d) = st {
                bound.below.push((d.name.clone(), bound.in_fn));
            }
        }
    }
    free_stmts_in(ss, fns, bound, f);
    bound.below.truncate(below);
}

fn free_stmts_in<'a>(ss: &'a [Stmt], fns: bool, bound: &mut Bound, f: &mut dyn FnMut(Met<'a>, &Bound)) {
    for st in ss {
        match st {
            Stmt::Let(p, x, _) => {
                each_free(x, fns, bound, f);
                free_pattern(p, fns, bound, f);
                bind_pattern(p, bound);
            }
            Stmt::State(n, x, _) => {
                each_free(x, fns, bound, f);
                bound.push(n.clone());
            }
            Stmt::Assign(n, _, x, line) => {
                if !bound.has(n.as_str()) {
                    f(Met::Assigned(n.as_str(), *line), bound)
                }
                each_free(x, fns, bound, f)
            }
            Stmt::SetField(o, _, _, x, _) => {
                each_free(o, fns, bound, f);
                each_free(x, fns, bound, f)
            }
            Stmt::Expr(x) | Stmt::Return(Some(x), _) => each_free(x, fns, bound, f),
            Stmt::Fn(d) => {
                bound.push(d.name.clone());
                if fns {
                    bound.in_fn += 1;
                    free_fn(d, bound, f);
                    bound.in_fn -= 1;
                }
            }
            Stmt::Route(r) => each_free(&r.body, fns, bound, f),
            Stmt::Use(..) | Stmt::Mount(..) | Stmt::Service(..) | Stmt::Type(_) | Stmt::Return(None, _) => {}
        }
    }
}

/// A pattern's names, bound (`pattern_names` keeps one of each name in its list, which would take
/// one from those bound outside).
fn bind_pattern(p: &Pattern, bound: &mut Bound) {
    // A `let`'s one name, bound as it is: its list and the set that keeps one of each were made
    // for every `let` (FEEDBACK75.md follow-up found by 0.8.9's coverage, Q-1127; branch
    // feedback75).
    if let Pattern::Bind(n) = p {
        return bound.push(n.to_string());
    }
    let mut names = Vec::new();
    pattern_names(p, &mut names);
    names.into_iter().for_each(|n| bound.push(n));
}

/// A pattern's defaults, before its names are bound.
fn free_pattern<'a>(p: &'a Pattern, fns: bool, bound: &mut Bound, f: &mut dyn FnMut(Met<'a>, &Bound)) {
    match p {
        Pattern::Record(fields) => {
            for field in fields {
                if let Some(d) = &field.default {
                    each_free(d, fns, bound, f)
                }
                free_pattern(&field.pat, fns, bound, f)
            }
        }
        Pattern::List(items, _) | Pattern::Alt(items) => items.iter().for_each(|q| free_pattern(q, fns, bound, f)),
        Pattern::As(q, _) => free_pattern(q, fns, bound, f),
        Pattern::Wild | Pattern::Bind(_) | Pattern::Lit(_) | Pattern::Type(_) => {}
    }
}

fn free_html<'a>(el: &'a HtmlEl, fns: bool, bound: &mut Bound, f: &mut dyn FnMut(Met<'a>, &Bound)) {
    f(Met::Tag(&el.tag), bound);
    for x in el.id.iter().chain(el.classes.iter()) {
        each_free(x, fns, bound, f)
    }
    for (_, v) in &el.attrs {
        if let AttrVal::Expr(x) | AttrVal::Spread(x) = v {
            each_free(x, fns, bound, f)
        }
    }
    for c in &el.children {
        match c {
            HtmlChild::El(e) => free_html(e, fns, bound, f),
            HtmlChild::Expr(x) => each_free(x, fns, bound, f),
        }
    }
}

/// What a component's draw reads and does, as the browser's runtime wants it when a draw fails
/// (`probeStopped`, `skippedRead`): the page states its code reads as it draws, and whether it
/// writes a state then, through the functions and views it calls and the markup it hands others to
/// draw (children, render props), its own inner `fn`s and the lambdas it makes, which may run as it
/// draws (`[1].map((i) => ...)`, `let g = () => pg`): their reads count, their writes only where
/// they run as it draws (render props). Its handlers' and the callbacks it gives (`every`, `js`...),
/// which run later, count for neither; a component it shows draws by itself. From the program as
/// written, once, for a scan of the compiled code took a page state a helper read for none, a
/// handler's write for the draw's, and a string's `W.put(` for a write (FEEDBACK88.md, Q-1380, the
/// thirteenth and fourteenth reviews of slice C; branch feedback86-89). `memo` holds each function's,
/// for the whole program: worked out again for each component, a chain of helpers took time
/// quadratic in its length.
fn draw_facts(globals: &Env, def: &FnDef, memo: &mut Facts) -> Arc<(Vec<String>, bool)> {
    let (reads, writes, calls) = local_facts(globals, def);
    let mut from: Vec<(usize, bool)> = Vec::new();
    let mut parts = Vec::new();
    for (n, draws) in calls {
        if let Some(f) = fn_facts(globals, &n, memo) {
            from.push((Arc::as_ptr(&f) as usize, draws));
            parts.push((f, draws));
        }
    }
    from.sort_unstable();
    from.dedup();
    // Components that read the same of their own and call into the same groups have one result:
    // forty calling into a cycle of a thousand functions each merged its thousand names (the
    // sixteenth review of slice C; FEEDBACK88.md, Q-1380; branch feedback86-89). (The groups'
    // results live as long as `memo`, so their addresses name them.)
    let key = (reads.into_iter().collect::<Vec<String>>(), writes, from);
    if let Some(f) = memo.merged.get(&key) {
        return f.clone();
    }
    let mut all: std::collections::BTreeSet<&str> = key.0.iter().map(|n| n.as_str()).collect();
    let mut w = key.1;
    for (f, draws) in &parts {
        all.extend(f.0.iter().map(|n| n.as_str()));
        w |= *draws && f.1;
    }
    // And those of the same result, however reached, one (its list then written once: see
    // `fact_lists`).
    let one: (Vec<String>, bool) = (all.into_iter().map(str::to_string).collect(), w);
    let one = match memo.same.get(&one) {
        Some(f) => f.clone(),
        None => {
            let f = Arc::new(one.clone());
            memo.same.insert(one, f.clone());
            f
        }
    };
    memo.merged.insert(key, one.clone());
    one
}

/// What each function's draw reads and does, for the whole program (see `draw_facts`): its own
/// (`local`), and with what it calls, worked out by groups of functions that call each other
/// (Tarjan's): one result for each group, kept once the group is closed, never part of one, which
/// a function read again inside a cycle was given (the fifteenth review of slice C).
#[derive(Default)]
struct Facts {
    done: HashMap<String, Arc<(std::collections::BTreeSet<String>, bool)>>,
    local: HashMap<String, OwnFacts>,
    /// A component's result by its own reads and writes and the groups it calls into (see
    /// `draw_facts`).
    merged: HashMap<(Vec<String>, bool, Vec<(usize, bool)>), Arc<(Vec<String>, bool)>>,
    /// Each result once, whichever key reached it.
    same: HashMap<(Vec<String>, bool), Arc<(Vec<String>, bool)>>,
}

/// A function's own reads, whether it writes as it draws, and what it calls (`true`: as it draws).
type OwnFacts = (std::collections::BTreeSet<String>, bool, Vec<(String, bool)>);

fn local_facts(globals: &Env, def: &FnDef) -> OwnFacts {
    let mut reads = std::collections::BTreeSet::new();
    let mut writes = false;
    let mut calls: Vec<(String, bool)> = Vec::new();
    // A component's own states, which its draw writes as it writes a page state.
    let own: Vec<String> = match &def.body {
        Expr::Block(ss) => ss.iter().filter_map(|st| if let Stmt::State(n, ..) = st { Some(n.to_string()) } else { None }).collect(),
        _ => Vec::new(),
    };
    let params: Vec<String> = def.params.iter().map(|p| p.name.to_string()).collect();
    draw_scan(&def.body, &params, globals, &own, true, &mut reads, &mut writes, &mut calls);
    (reads, writes, calls)
}

/// The program's function `n` (not a server fn or a component, which draws by itself).
fn plain_fn(globals: &Env, n: &str) -> Option<Arc<FnDef>> {
    match lookup(globals, n) {
        Some(Value::Func(f)) if !f.def.server && !f.def.component => Some(f.def.clone()),
        _ => None,
    }
}

/// `n`'s facts, with what it calls (see `Facts`); none when it is not the program's function.
fn fn_facts(globals: &Env, n: &str, memo: &mut Facts) -> Option<Arc<(std::collections::BTreeSet<String>, bool)>> {
    plain_fn(globals, n)?;
    if !memo.done.contains_key(n) {
        let mut t = Tarjan::default();
        tarjan(globals, n, memo, &mut t);
    }
    memo.done.get(n).cloned()
}

#[derive(Default)]
struct Tarjan {
    next: usize,
    index: HashMap<String, (usize, usize)>,
    stack: Vec<String>,
}

fn tarjan(globals: &Env, v: &str, memo: &mut Facts, t: &mut Tarjan) {
    let i = t.next;
    t.next += 1;
    t.index.insert(v.to_string(), (i, i));
    t.stack.push(v.to_string());
    if !memo.local.contains_key(v) {
        let l = plain_fn(globals, v).map(|d| local_facts(globals, &d)).unwrap_or_default();
        memo.local.insert(v.to_string(), l);
    }
    let calls: Vec<String> = memo.local[v].2.iter().map(|(n, _)| n.clone()).filter(|n| plain_fn(globals, n).is_some()).collect();
    for u in calls {
        if memo.done.contains_key(&u) {
            continue;
        }
        match t.index.get(&u).copied() {
            None => {
                crate::stack::maybe_grow(256 << 10, 4 << 20, || tarjan(globals, &u, memo, t));
                let lu = t.index[&u].1;
                let e = t.index.get_mut(v).unwrap();
                e.1 = e.1.min(lu);
            }
            // On the stack still (one not done is): the group's.
            Some((iu, _)) => {
                let e = t.index.get_mut(v).unwrap();
                e.1 = e.1.min(iu);
            }
        }
    }
    let (iv, lv) = t.index[v];
    if iv != lv {
        return;
    }
    // A group closed: what its functions read and do, with what they call outside it.
    let at = t.stack.iter().rposition(|n| n == v).unwrap_or(0);
    let group: Vec<String> = t.stack.split_off(at);
    let mut reads = std::collections::BTreeSet::new();
    let mut writes = false;
    let inside: HashSet<&str> = group.iter().map(|m| m.as_str()).collect();
    for m in &group {
        let (r, w, calls) = &memo.local[m];
        reads.extend(r.iter().cloned());
        writes |= *w;
        for (n, draws) in calls {
            if inside.contains(n.as_str()) {
                continue;
            }
            if let Some(f) = memo.done.get(n) {
                reads.extend(f.0.iter().cloned());
                writes |= *draws && f.1;
            }
        }
    }
    // One result for the group, shared: each member's copy of a large group's reads took time and
    // memory in its size squared (the sixteenth review of slice C).
    let one = Arc::new((reads, writes));
    for m in group {
        memo.done.insert(m, one.clone());
    }
}

/// Builtins whose lambdas are callbacks, which run later: their reads and writes are not the
/// draw's (see `draw_facts`); only where the name is the builtin, not a function, a local or a
/// parameter of the program's of that name.
const CALLBACKS: &[&str] = &["js", "js_new", "every", "run_after", "listen", "ask", "receive"];

/// Whether each reference to another component's list of facts (`fact_refs`: the def that refers,
/// the def it names, that one's JavaScript name) names a component's def written before it (see
/// `fact_lists`). From what was written, not from the text, where a program's string may say
/// anything (the seventeenth and eighteenth reviews of slice C; FEEDBACK88.md, Q-1380; branch
/// feedback86-89).
fn fact_refs_ok(defs: &[String], refs: &[(usize, usize, String)]) -> bool {
    refs.iter().all(|(at, to, js)| to < at && *at < defs.len() && defs[*to].starts_with(&format!("{} = W.component(", js)))
}

/// Builtins that give what waits (a Promise), whose `.then` callback runs later.
const WAITS: &[&str] = &["js", "js_new", "fetch", "ask", "receive", "sleep"];

/// Whether `name` is the builtin module of that name (`channel`), not a program's binding.
fn builtin_module(globals: &Env, name: &str) -> bool {
    match lookup(globals, name) {
        Some(Value::Map(m)) => m.values().any(|x| matches!(x, Value::Builtin(&(b, _)) if b.strip_prefix(name).is_some_and(|r| r.starts_with('.')))),
        _ => false,
    }
}

/// Whether component or view `tag` calls its prop `prop` as it is drawn: a lambda given to one it
/// only passes to what runs later (a handler, a callback) is not the draw's. One that is not the
/// program's (none found): taken as called.
fn called_at_draw(globals: &Env, tag: &str, prop: &str) -> bool {
    let Some(Value::Func(f)) = lookup(globals, tag) else { return true };
    let body = &f.def.body;
    let params: Vec<&str> = f.def.params.iter().map(|p| p.name.as_str()).collect();
    // What runs later: an HTML element's handlers, a builtin's callbacks, and a `let` lambda used
    // only as one of those (`let done = () => {...}`, `@click={done}`: the sixteenth review). A
    // builtin by what its name is bound to where it is called, not by the name: a local or a
    // parameter named `every` or `js` is that (the seventeenth review of slice C; FEEDBACK88.md,
    // Q-1380; branch feedback86-89).
    let mut later: HashSet<*const Expr> = HashSet::new();
    let mut handed: HashSet<*const Expr> = HashSet::new();
    let mark = |l: &Expr, later: &mut HashSet<*const Expr>| each_expr(l, &mut |x| {
        later.insert(x as *const Expr);
    });
    fn handlers(el: &HtmlEl, f: &mut dyn FnMut(&Expr), names: &mut HashSet<*const Expr>) {
        if el.tag.starts_with(|c: char| c.is_ascii_lowercase()) {
            for (name, v) in &el.attrs {
                if name.starts_with("on") || name.starts_with('@') {
                    match v {
                        AttrVal::Expr(l @ Expr::Lambda(_)) => f(l),
                        AttrVal::Expr(i @ Expr::Ident(..)) => {
                            names.insert(i as *const Expr);
                        }
                        _ => {}
                    }
                }
            }
        }
        for c in &el.children {
            if let HtmlChild::El(e) = c {
                handlers(e, f, names);
            }
        }
    }
    let mut used: Vec<*const Expr> = Vec::new();
    each_free(body, true, &mut Bound::new(), &mut |m, b| match m {
        Met::Expr(Expr::Html(el, _)) => handlers(el, &mut |l| mark(l, &mut later), &mut handed),
        Met::Expr(Expr::Call(c, args, _)) if matches!(&**c, Expr::Ident(n, _) if CALLBACKS.contains(&n.as_str()) && !b.has(n.as_str()) && !params.contains(&n.as_str()) && matches!(lookup(globals, n.as_str()), Some(Value::Builtin(..)))) => {
            for a in args {
                match a {
                    Expr::Lambda(_) => mark(a, &mut later),
                    Expr::Ident(..) => {
                        handed.insert(a as *const Expr);
                    }
                    _ => {}
                }
            }
        }
        // The prop, where its name is not bound to something else.
        Met::Expr(e @ Expr::Ident(n, _)) if n.as_str() == prop => used.push(e as *const Expr),
        _ => {}
    });
    // A `let` lambda handed only to those: each mention of its name is a handler's or a callback's
    // (a name bound again inside, mentioned elsewhere, takes it for the draw's: the safe side).
    if let Expr::Block(ss) = body {
        for st in ss {
            if let Stmt::Let(Pattern::Bind(n), l @ Expr::Lambda(_), _) = st {
                let mut all = true;
                let mut any = false;
                each_expr(body, &mut |e| {
                    if matches!(e, Expr::Ident(m, _) if m.as_str() == n.as_str()) {
                        any = true;
                        all &= handed.contains(&(e as *const Expr));
                    }
                });
                if any && all {
                    mark(l, &mut later);
                }
            }
        }
    }
    // Any mention outside them: called, handed on, kept or mapped, it may run as the draw does (the
    // safe side; the sixteenth review of slice C).
    used.iter().any(|e| !later.contains(e))
}

/// `facts_of`'s walk of one body, `params` bound: what it reads, writes (where `draws`: the body
/// runs as the draw does) and calls as it runs, and the same of what is in it that may run then:
/// render props (lambdas given to an element's attribute, but an event's), whose writes count, and
/// other lambdas and inner `fn`s, whose reads do; not handlers and callbacks.
#[allow(clippy::too_many_arguments)]
fn draw_scan(body: &Expr, params: &[String], globals: &Env, own: &[String], draws: bool, reads: &mut std::collections::BTreeSet<String>, writes: &mut bool, calls: &mut Vec<(String, bool)>) {
    // The lambdas that run later (handlers, callbacks), and the render props. A handler is an HTML
    // element's event attribute; a lambda given to a component or a view is a render prop where it
    // calls it as it is drawn, whatever its name (`only`, `onShow`), and runs later where it does
    // not (see `called_at_draw`).
    let (mut later, mut props): (Vec<*const FnDef>, Vec<*const FnDef>) = (Vec::new(), Vec::new());
    fn attrs_in(globals: &Env, el: &HtmlEl, later: &mut Vec<*const FnDef>, props: &mut Vec<*const FnDef>) {
        let html = el.tag.starts_with(|c: char| c.is_ascii_lowercase());
        for (name, v) in &el.attrs {
            if let AttrVal::Expr(Expr::Lambda(d)) = v {
                let runs_later = if html { name.starts_with("on") || name.starts_with('@') } else { !called_at_draw(globals, &el.tag, name) };
                if runs_later {
                    later.push(&**d as *const FnDef);
                } else {
                    props.push(&**d as *const FnDef);
                }
            }
        }
        for c in &el.children {
            if let HtmlChild::El(e) = c {
                attrs_in(globals, e, later, props);
            }
        }
    }
    each_expr_in(
        body,
        &mut |e| {
            if let Expr::Html(el, _) = e {
                attrs_in(globals, el, &mut later, &mut props)
            }
        },
        false,
    );
    let mut bound = Bound::default();
    for p in params {
        bound.push(p.clone());
    }
    let mut inner: Vec<(&FnDef, bool)> = Vec::new();
    each_free(body, false, &mut bound, &mut |m, b| match m {
        // A callback given to a builtin that runs it later (met before its lambdas): only the builtin,
        // not a function, a local or a parameter of that name.
        Met::Expr(Expr::Call(c, args, _)) => {
            let builtin = |n: &str| !b.has(n) && matches!(lookup(globals, n), Some(Value::Builtin(..)));
            // `.then` and the like of what a builtin that waits gives (`js`, `fetch`, `ask`...), not
            // of a program's object; `channel` the builtin module, not a program's binding of that
            // name (the sixteenth review of slice C). Unsure, its lambda's reads count.
            let cb = match &**c {
                Expr::Ident(n, _) => CALLBACKS.contains(&n.as_str()) && builtin(n.as_str()),
                Expr::Field(o, n, _) => {
                    (["then", "catch", "finally"].contains(&n.as_str()) && matches!(&**o, Expr::Call(f, _, _) if matches!(&**f, Expr::Ident(g, _) if WAITS.contains(&g.as_str()) && builtin(g.as_str()))))
                        || (["open", "on"].contains(&n.as_str()) && matches!(&**o, Expr::Ident(ch, _) if ch.as_str() == "channel" && !b.has("channel") && builtin_module(globals, "channel")))
                }
                _ => false,
            };
            if cb {
                for a in args {
                    if let Expr::Lambda(d) = a {
                        later.push(&**d as *const FnDef);
                    }
                }
            }
        }
        Met::Expr(Expr::Ident(n, _)) => {
            if crate::value::page_state_named(globals, n.as_str()) {
                reads.insert(n.to_string());
            } else {
                calls.push((n.to_string(), draws));
            }
        }
        Met::Expr(Expr::Block(ss)) => {
            for st in ss.iter() {
                match st {
                    Stmt::Assign(n, ..) if draws && own.iter().any(|o| o.as_str() == n.as_str()) => *writes = true,
                    // An inner `fn`: its reads count, as where it is called.
                    Stmt::Fn(d) => inner.push((&**d, false)),
                    _ => {}
                }
            }
        }
        Met::Expr(Expr::Lambda(d)) => {
            let p = &**d as *const FnDef;
            if !later.contains(&p) {
                inner.push((&**d, draws && props.contains(&p)));
            }
        }
        Met::Assigned(n, _) => {
            if draws && crate::value::page_state_named(globals, n) {
                *writes = true;
            }
        }
        Met::Tag(t) => calls.push((t.to_string(), draws)),
        _ => {}
    });
    for (d, d_draws) in inner {
        let ps: Vec<String> = params.iter().cloned().chain(d.params.iter().map(|p| p.name.to_string())).collect();
        crate::stack::maybe_grow(256 << 10, 4 << 20, || draw_scan(&d.body, &ps, globals, own, d_draws, reads, writes, calls));
    }
}

/// Whether `e` is markup, or may give markup (a loop, a branch).
fn has_markup(e: &Expr) -> bool {
    match e {
        Expr::Html(..) | Expr::For(..) => true,
        Expr::If(_, a, b) => has_markup(a) || b.as_deref().map_or(false, has_markup),
        Expr::Match(_, arms, _) => arms.iter().any(|a| has_markup(&a.body)),
        Expr::Block(ss) => matches!(ss.last(), Some(Stmt::Expr(x)) if has_markup(x)),
        _ => false,
    }
}

/// The `PUBLIC_...` variables a compile in this process wrote into a bundle, by name: what a
/// `.quillo/client` cache holds of the environment (FEEDBACK107.md, Q-1584; branch
/// feedback107-109).
pub(crate) static PUBLIC_READ: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// What variables named `PUBLIC_...` hold may be sent to the browser:
/// `env("PUBLIC_MAP_TOKEN")`, with the name written out, gives that name.
pub fn public_env<'a>(callee: &Expr, args: &'a [Expr]) -> Option<&'a str> {
    match (callee, args.first()) {
        (Expr::Ident(f, _), Some(Expr::Lit(Lit::Str(n)))) if f == "env" && args.len() <= 2 && n.starts_with("PUBLIC_") => Some(n),
        _ => None,
    }
}

/// Builtins whose results may be private to the server: its environment,
/// its files, its database, other services.
/// Also what reads the server's command line or input, makes a secret (`crypto`), runs another
/// program's text (`run_script`) or calls a site (`site shop = ...` is `let shop = __site(...)`); and
/// the program's plugin functions (`collect_private`'s `natives`). Their values went into the
/// public bundle: a vault's or a `.env` file's through a plugin, a generated signing key, a secret
/// on the command line (FEEDBACK75.md, Q-1063; branch feedback75).
/// And `uuid`, which makes a session id or a token as `crypto` does (Q-1063, review).
/// And a table (`table notes: Note` is `let notes = __table(...)`), whose calls ask the database
/// (FEEDBACK114.md, the `table` layer; branch feedback114-table).
pub(crate) const PRIVATE_SOURCES: &[&str] = &["env", "read_file", "file", "db", "http", "args", "read_line", "stdin", "run_script", "crypto", "__site", "__table", "uuid"];

/// What the browser's compiler has to know of the whole program, whichever components it compiles.
/// Found for each page's bundle again, it was 85% of the time a program of 878 components took to
/// answer a page whose bundle was not kept (FEEDBACK147.md, Q-2317; branch known-once).
#[derive(Default)]
pub(crate) struct Known {
    /// Globals the program changes.
    assigned: HashSet<String>,
    /// Globals read from the server's environment, files or database.
    private: HashSet<String>,
    /// What makes them so: the sources, plugin functions and services, and the program's functions
    /// that read one, for the message that names which (FEEDBACK108.md, Q-1691; branch
    /// feedback107-109).
    private_from: HashSet<String>,
    /// Whether the program's code names a decimal, and money (`needs_dec_money`).
    dec_money: std::sync::OnceLock<(bool, bool)>,
    /// Whether its markup has one of `SELECT_TAGS`, and of `MARKED_TAGS`.
    select_tags: std::sync::OnceLock<bool>,
    marked_tags: std::sync::OnceLock<bool>,
}

/// Where an interpreter keeps its `Known`, with the program it was found in.
pub(crate) type KnownOf = std::sync::Mutex<Option<(Arc<Vec<Arc<Vec<Stmt>>>>, Arc<Known>)>>;

/// `it`'s `Known`, found once for its program. Held with the program itself, so that a program
/// another file was added to is another one: what is private must never be an older program's. A
/// build of the client forgets it too (`Interp::build_client`), for the plugins `globals` names.
fn known(it: &Interp) -> Arc<Known> {
    // Held while it is found: the pages asked for meanwhile need the same.
    let mut kept = it.client_known.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, k)) = kept.as_ref().filter(|(p, _)| Arc::ptr_eq(p, &it.program)) {
        return k.clone();
    }
    let mut assigned = HashSet::new();
    for stmts in it.program.iter() {
        crate::check::global_assigned(stmts, &mut assigned);
    }
    let (private, private_from) = collect_private(&it.program, &native_names(it));
    let k = Arc::new(Known { assigned, private, private_from, ..Default::default() });
    *kept = Some((it.program.clone(), k.clone()));
    k
}

/// Top-level variables whose value comes, directly or through other such
/// variables, from `PRIVATE_SOURCES`, a service, or a function that uses
/// any of them (`let CONFIG = load_config()`). Components get other
/// globals' values written into the browser bundle, which anyone can
/// download; these they must ask a `server fn` for.
/// Also what makes them so (sources, plugin functions, services and the program's functions that
/// read one), for the message that names it (FEEDBACK108.md, Q-1691; branch feedback107-109).
fn collect_private(program: &[Arc<Vec<Stmt>>], natives: &HashSet<String>) -> (HashSet<String>, HashSet<String>) {
    let mut services: HashSet<String> = HashSet::new();
    for stmts in program {
        for st in stmts.iter() {
            if let Stmt::Service(name, ..) = st {
                services.insert(name.clone());
            }
        }
    }
    // The program's own top-level names: one that is a source's (`fn uuid() = "fixed"`, `let crypto
    // = { name: "x" }`, `let args = 5`) is the program's, not the builtin, and private only if its
    // own value is, as any other name's is (FEEDBACK75.md, Q-1063, recheck; branch feedback75).
    let mut own: HashSet<String> = HashSet::new();
    for stmts in program {
        for st in stmts.iter() {
            match st {
                Stmt::Let(p, ..) => {
                    let mut names = Vec::new();
                    pattern_names(p, &mut names);
                    own.extend(names);
                }
                Stmt::Fn(d) => {
                    own.insert(d.name.clone());
                }
                _ => {}
            }
        }
    }
    let sources: HashSet<&str> = PRIVATE_SOURCES.iter().copied().filter(|s| !own.contains(*s)).collect();
    let natives: HashSet<&str> = natives.iter().map(String::as_str).filter(|n| !own.contains(*n)).collect();
    let env_builtin = !own.contains("env");
    let mut vars: HashSet<String> = HashSet::new();
    // Functions that use what is private: calling one gives a private value.
    // They can be called as methods too (`"KEY".env`).
    let mut fns: HashSet<String> = ["env", "read_file"].iter().filter(|s| !own.contains(**s)).map(|s| s.to_string()).collect();
    // A source called as a method (`"40 + 2".run_script()`, a plugin's `x.sign()`), or on a value
    // that is no map (`"KEY".env`): `x.file` alone may be a field (Q-1063, review).
    let method = |x: &Expr, bound: &Bound| {
        let n = match x {
            Expr::Call(c, _, _) => match &**c {
                Expr::Field(_, n, _) => n,
                _ => return false,
            },
            Expr::Field(recv, n, _) if matches!(&**recv, Expr::Lit(_) | Expr::Template(_) | Expr::List(_)) => n,
            _ => return false,
        };
        (sources.contains(n.as_str()) || natives.contains(n.as_str())) && !bound.has(n)
    };
    // Whether `e` uses a private name (other than those bound around it: its function's
    // parameters, a lambda's, a `let`, a loop's), its functions' bodies included when `inside` is
    // set. `env("PUBLIC_...")` is not: each such call is one use of `env` that does not count.
    // A lambda's `args`, a local `crypto`, were the builtins of those names, and refused
    // (FEEDBACK75.md, Q-1063, review; branch feedback75).
    let uses = |e: &Expr, inside: bool, shadowed: &[String], vars: &HashSet<String>, fns: &HashSet<String>| {
        let mut found = false;
        let (mut envs, mut public) = (0, 0);
        each_free(e, inside, &mut Bound::of(shadowed.iter().cloned()), &mut |m, bound| {
            let Met::Expr(x) = m else { return };
            found |= method(x, bound);
            match x {
                Expr::Ident(n, _) if env_builtin && n == "env" => envs += 1,
                Expr::Ident(n, _) => {
                    found |= sources.contains(n.as_str()) || natives.contains(n.as_str()) || services.contains(n.as_str()) || vars.contains(n.as_str()) || fns.contains(n.as_str())
                }
                Expr::Field(_, n, _) => found |= fns.contains(n),
                Expr::Call(f, args, _) if public_env(f, args).is_some() => public += 1,
                _ => {}
            }
        });
        found || envs > public
    };
    // What a variable's functions use, as before: a function value is made
    // in the browser from its definition, and the server fns it calls stay
    // on the server.
    let uses_in_fns = |e: &Expr, vars: &HashSet<String>| {
        let mut found = false;
        let (mut envs, mut public) = (0, 0);
        each_free(e, true, &mut Bound::new(), &mut |m, bound| {
            let Met::Expr(x) = m else { return };
            found |= method(x, bound);
            match x {
                Expr::Ident(n, _) if env_builtin && n == "env" => envs += 1,
                Expr::Ident(n, _) => found |= sources.contains(n.as_str()) || natives.contains(n.as_str()) || vars.contains(n.as_str()),
                Expr::Call(f, args, _) if public_env(f, args).is_some() => public += 1,
                _ => {}
            }
        });
        found || envs > public
    };
    loop {
        let before = vars.len() + fns.len();
        for stmts in program {
            for st in stmts.iter() {
                match st {
                    Stmt::Let(p, e, _) if uses(e, false, &[], &vars, &fns) || uses_in_fns(e, &vars) => {
                        let mut names = Vec::new();
                        pattern_names(p, &mut names);
                        vars.extend(names);
                    }
                    Stmt::Fn(d) if !fns.contains(&d.name) => {
                        // Its parameters are its own, whatever their names.
                        let params: Vec<String> = d.params.iter().map(|p| p.name.to_string()).collect();
                        if uses(&d.body, true, &params, &vars, &fns) {
                            fns.insert(d.name.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        if vars.len() + fns.len() == before {
            let from = fns.into_iter().chain(sources.iter().map(|s| s.to_string())).chain(natives.iter().map(|s| s.to_string())).chain(services).collect();
            return (vars, from);
        }
    }
}

/// What makes a top-level value the server's own, found again for the message that refuses it in
/// the browser (`private_at`; FEEDBACK108.md, Q-1691; branch feedback107-109).
#[derive(Clone)]
pub(crate) enum PrivateAt {
    /// Made by a call outside its functions (`uuid()`, `crypto.token()`), and its line.
    Made(String, u32),
    /// A value of the server's it is made of, by its name (`home`), and its line: followed to what
    /// made that one (`private_traced`), else said so.
    From(String, u32),
    /// A function it holds reads it: where in the value (`check` of `{ check: (x) => … }`, empty
    /// for the value itself), the name read, and its line.
    InFn(String, String, u32),
}

/// `uuid()`, `env("KEY")`, `db.query(…)`: a call as a message says it, short.
fn call_text(x: &Expr) -> String {
    let Expr::Call(c, args, _) = x else { return crate::ast::written(x) };
    let head = match &**c {
        Expr::Ident(n, _) => n.to_string(),
        Expr::Field(o, f, _) if crate::ast::written(o) != "..." => format!("{}.{}", crate::ast::written(o), f),
        Expr::Field(_, f, _) => format!("….{}", f),
        _ => return "…".into(),
    };
    let shown: Vec<String> = args.iter().map(crate::ast::written).collect();
    let all = format!("{}({})", head, shown.join(", "));
    if shown.iter().any(|a| a == "...") || all.chars().count() > 40 {
        format!("{}(…)", head)
    } else {
        all
    }
}

/// The first use of what the server has of its own in `e` (`fns`: in the functions it holds too):
/// a call of it as written, `uuid()`, `crypto.token()`, `"HOME".env`, or a value of it by its name.
fn private_use(e: &Expr, fns: bool, private: &mut dyn FnMut(&str) -> bool) -> Option<PrivateAt> {
    let mut found: Option<PrivateAt> = None;
    let mut public: Vec<*const Expr> = Vec::new();
    each_free(e, fns, &mut Bound::new(), &mut |m, bound| {
        let Met::Expr(x) = m else { return };
        if found.is_some() {
            return;
        }
        match x {
            // `env("PUBLIC_...")` is the page's to read.
            Expr::Call(c, args, _) if public_env(c, args).is_some() => public.push(&**c as *const Expr),
            Expr::Call(c, _, l) => {
                let hit = match &**c {
                    Expr::Ident(n, _) => !bound.has(n.as_str()) && private(n),
                    // `db.query(…)`, `crypto.token()`, or a source called as a method,
                    // `"40 + 2".run_script()`.
                    Expr::Field(o, m, _) => matches!(&**o, Expr::Ident(n, _) if !bound.has(n.as_str()) && private(n)) || (!bound.has(m.as_str()) && private(m)),
                    _ => false,
                };
                if hit {
                    let made = crate::db::declared_by(x).map_or_else(|| call_text(x), |n| format!("database {}", n));
                    found = Some(PrivateAt::Made(made, *l));
                }
            }
            Expr::Ident(n, l) if !public.contains(&(x as *const Expr)) && private(n) => found = Some(PrivateAt::From(n.to_string(), *l)),
            // `"HOME".env`: a source called as a method of a value that is no map.
            Expr::Field(o, m, l) if matches!(&**o, Expr::Lit(_) | Expr::Template(_) | Expr::List(_)) && !bound.has(m.as_str()) && private(m) => {
                found = Some(PrivateAt::Made(format!("{}.{}", crate::ast::written(o).replace("...", "…"), m), *l))
            }
            _ => {}
        }
    });
    found
}

/// Where the top-level value made as `e` takes what the server has of its own, `private` saying
/// which names are that (a source, a plugin's function, a service, a private value, or a function
/// that reads one): the first such use outside its functions, else the first of a function it
/// holds, with the field it is at (FEEDBACK108.md, Q-1691; branch feedback107-109). A `From` is
/// followed by the caller (`private_traced`). Only where a message is made.
#[cold]
pub(crate) fn private_at(e: &Expr, private: &mut dyn FnMut(&str) -> bool) -> Option<PrivateAt> {
    if let Some(found) = private_use(e, false, private) {
        return Some(found);
    }
    // In a function it holds: by its field, where a map's literal says it.
    fn in_fns(e: &Expr, path: &str, private: &mut dyn FnMut(&str) -> bool) -> Option<PrivateAt> {
        match e {
            Expr::Map(es) => es.iter().find_map(|(k, v)| in_fns(v, &if path.is_empty() { k.clone() } else { format!("{}.{}", path, k) }, private)),
            Expr::List(xs) => xs.iter().find_map(|x| in_fns(x, path, private)),
            // A function it holds; else a function of its own it calls as it is made (one a block
            // declares, or a lambda given to `map`), which made it: by the call.
            Expr::Lambda(_) => match private_use(e, true, private)? {
                PrivateAt::Made(t, l) | PrivateAt::From(t, l) | PrivateAt::InFn(_, t, l) => Some(PrivateAt::InFn(path.to_string(), t, l)),
            },
            _ if !path.is_empty() => match private_use(e, true, private)? {
                PrivateAt::Made(t, l) | PrivateAt::From(t, l) | PrivateAt::InFn(_, t, l) => Some(PrivateAt::InFn(path.to_string(), t, l)),
            },
            _ => private_use(e, true, private),
        }
    }
    in_fns(e, "", private)
}

/// `private_at`, a value of the server's it is made of followed to what made that one (`def_of`
/// gives a top-level `let`'s value and its file), as far as one is found: `` `shown` is made by
/// `env("HOME")` ``, not by `home`. One made otherwise (a site, a service, a function's
/// parameter) stays `From` (FEEDBACK108.md, Q-1691's review; branch feedback107-109).
#[cold]
pub(crate) fn private_traced(
    mut at: PrivateAt,
    mut file: Option<String>,
    private: &mut dyn FnMut(&str) -> bool,
    def_of: &mut dyn FnMut(&str) -> Option<(Expr, Option<String>)>,
    memo: &mut HashMap<String, (PrivateAt, Option<String>)>,
) -> (PrivateAt, Option<String>) {
    // Each value followed once: what it leads to is what each on the way leads to (`memo`), so
    // however many read a chain of values, it is walked once (Q-1691's second review).
    let mut seen: Vec<String> = Vec::new();
    let mut seen_set: HashSet<String> = HashSet::new();
    while let PrivateAt::From(n, _) = &at {
        if let Some((a, f)) = memo.get(n.as_str()) {
            at = a.clone();
            file = f.clone();
            break;
        }
        if !seen_set.insert(n.clone()) {
            break;
        }
        seen.push(n.clone());
        let Some((e, f)) = def_of(n) else { break };
        match private_at(&e, private) {
            Some(next @ (PrivateAt::Made(..) | PrivateAt::From(..))) if !matches!(&next, PrivateAt::Made(t, _) if t.starts_with("__")) => {
                at = next;
                file = f;
            }
            _ => break,
        }
    }
    for n in seen {
        memo.insert(n, (at.clone(), file.clone()));
    }
    (at, file)
}

/// What reading the source `n` does, as a message says it.
fn source_does(n: &str) -> &'static str {
    match n {
        "read_file" | "file" => "reads a file",
        "env" => "reads the server's environment",
        "db" | "__table" => "uses the database",
        "http" | "__site" => "calls a site from the server",
        "args" | "read_line" | "stdin" => "reads the server's command line or input",
        "run_script" => "runs a script",
        "crypto" => "makes a secret",
        "uuid" => "makes an id",
        _ => "reads what the server has of its own",
    }
}

/// Why the value `name` is the server's, `at` as `private_at` found it in `file`: `` `build_id`
/// is made by `uuid()` on the server (p1.qwe:1), which would be sent to every browser ``, or
/// `` `rules.check` reads a file (`read_file`, lib.qwe:5), which the browser cannot do `` (FEEDBACK108.md,
/// Q-1691; branch feedback107-109).
pub(crate) fn private_reason(name: &str, at: &PrivateAt, file: Option<&str>) -> String {
    let place = |l: u32| match file {
        Some(f) => format!("{}:{}", f, l),
        None => format!("line {}", l),
    };
    match at {
        // A table, as its declaration is written and not as the parser passes it on
        // (FEEDBACK114.md, the `table` layer; branch feedback114-table).
        PrivateAt::Made(what, l) if what.starts_with("database ") => format!("`{}` is a database, declared on the server ({}), which would be sent to every browser", name, place(*l)),
        PrivateAt::Made(what, l) if what.starts_with("__table(") => format!("`{}` is a table of the database, declared on the server ({}), which would be sent to every browser", name, place(*l)),
        PrivateAt::Made(what, l) => format!("`{}` is made by `{}` on the server ({}), which would be sent to every browser", name, what, place(*l)),
        PrivateAt::From(what, l) => format!("`{}` comes from `{}` on the server ({}), which would be sent to every browser", name, what, place(*l)),
        PrivateAt::InFn(path, n, l) => {
            let named = if path.is_empty() { name.to_string() } else { format!("{}.{}", name, path) };
            let head = n.split(['(', '.']).next().unwrap_or(n);
            format!("`{}` {} (`{}`, {}), which the browser cannot do", named, source_does(head), n, place(*l))
        }
    }
}

/// The error for browser code that reads `name` (in <`c`>'s own code, when given): what makes it
/// the server's, where, and what to do: `` `build_id` is made by `uuid()` on the server (p1.qwe:1),
/// and <C> runs in the browser, where it would be sent to every visitor: pass … `` (FEEDBACK108.md,
/// Q-1691; branch feedback107-109).
pub(crate) fn private_said(name: &str, at: &PrivateAt, file: Option<&str>, c: Option<&str>) -> String {
    let reason = private_reason(name, at, file);
    match (at, c) {
        (PrivateAt::Made(..) | PrivateAt::From(..), Some(c)) => format!(
            "{}: pass what the page needs as a prop or read it with a `server fn`",
            reason.replacen(", which would be sent to every browser", &format!(", and <{}> runs in the browser, where it would be sent to every visitor", c), 1)
        ),
        (PrivateAt::Made(..) | PrivateAt::From(..), None) => format!(
            "{}: pass what the page needs as a prop or read it with a `server fn`",
            reason.replacen(", which would be sent to every browser", ", and would be sent to every browser", 1)
        ),
        (PrivateAt::InFn(..), _) => format!("{}: make it a `server fn`", reason),
    }
}

/// The names of the program's plugin functions (`use "x.qwer"`, `.rs` files, the catalog's
/// plugins), as it names them: what they give is the server's (see `PRIVATE_SOURCES`).
/// One whose file says it does nothing (`//! effects: none`) gives what it is given, and is not
/// (Q-1063, review).
fn native_names(it: &Interp) -> HashSet<String> {
    crate::value::scope_vars(&it.globals)
        .into_iter()
        .filter(|(_, v)| matches!(v, Value::Builtin(&(b, _)) if b.starts_with("native:") && crate::native::effects_of(b) != 0))
        .map(|(n, _)| n.to_string())
        .collect()
}

fn html_assigned(el: &HtmlEl, out: &mut HashSet<String>) {
    for (_, v) in &el.attrs {
        if let AttrVal::Expr(e) | AttrVal::Spread(e) = v {
            expr_assigned(e, out)
        }
    }
    for c in &el.children {
        match c {
            HtmlChild::El(e) => html_assigned(e, out),
            HtmlChild::Expr(e) => expr_assigned(e, out),
        }
    }
}

/// A pattern as JS testing `v` (a JS variable or path) directly, for the
/// simple kinds: names, `_`, literals and lists of them. The test ("" for
/// none) and each name's JS; None for the others, which `W.match` does.
fn simple_pattern(p: &Pattern, v: &str, out: &mut Vec<(String, String)>) -> Option<String> {
    match p {
        Pattern::Wild => Some(String::new()),
        Pattern::Bind(n) => {
            if out.iter().any(|(m, _)| m == n) {
                return None;
            }
            out.push((n.to_string(), v.to_string()));
            Some(String::new())
        }
        Pattern::Lit(l) => Some(format!("W.eq({}, {})", lit_js(l), v)),
        Pattern::List(ps, rest) => {
            let k = ps.len();
            let mut conds = vec![format!("Array.isArray({})", v), format!("{}.length {} {}", v, if rest.is_none() { "===" } else { ">=" }, k)];
            for (i, q) in ps.iter().enumerate() {
                let c = simple_pattern(q, &format!("{}[{}]", v, i), out)?;
                if !c.is_empty() {
                    conds.push(c);
                }
            }
            if let Some(Some(n)) = rest {
                if out.iter().any(|(m, _)| m == n) {
                    return None;
                }
                out.push((n.clone(), format!("{}.slice({})", v, k)));
            }
            Some(conds.join(" && "))
        }
        _ => None,
    }
}

/// Names a pattern binds, in order.
fn pattern_names(p: &Pattern, out: &mut Vec<String>) {
    match p {
        Pattern::Bind(n) => out.push(n.to_string()),
        Pattern::Alt(ps) => ps.iter().for_each(|q| pattern_names(q, out)),
        Pattern::As(q, n) => {
            pattern_names(q, out);
            out.push(n.clone())
        }
        Pattern::List(ps, rest) => {
            ps.iter().for_each(|q| pattern_names(q, out));
            if let Some(Some(n)) = rest {
                out.push(n.clone())
            }
        }
        Pattern::Record(fs) => {
            for f in fs {
                let before = out.len();
                pattern_names(&f.pat, out);
                if out.len() == before && f.pat.is_type_test() {
                    out.push(f.path.last().unwrap().clone())
                }
            }
        }
        Pattern::Wild | Pattern::Lit(_) | Pattern::Type(_) => {}
    }
    let mut seen = HashSet::new();
    out.retain(|n| seen.insert(n.clone()));
}

/// What a call of the builtin `name` with `got` arguments is told, if they are more than it takes
/// (FEEDBACK55.md, Q-786; branch feedback55).
fn too_many(name: &str, got: usize) -> Option<String> {
    crate::check::most_args(name).filter(|m| got > *m).map(|_| crate::check::too_many_args(name, got))
}

/// `js`, the builtin `name` as a value, with how many arguments it takes and its call as the
/// docs write it (runtime.js's `most`): None for one that takes any number.
fn most_js(name: &str, js: String) -> Option<String> {
    let m = crate::check::most_args(name)?;
    // With the fewest it needs, held to as on the server (FEEDBACK108.md, Q-1641; branch
    // feedback107-109).
    Some(format!("W.most({}, {}, {}, {}, {})", js, js_str(name), m, js_str(&crate::check::call_shape(name)), if crate::interp::arity_refusable(name) { crate::check::fewest_args(name) } else { 0 }))
}

fn lit_js(l: &Lit) -> String {
    match l {
        Lit::Nil => "null".into(),
        Lit::Bool(b) => b.to_string(),
        // Past 2^53 a JS number is not whole: a BigInt, as the runtime has them.
        Lit::Int(n) if n.unsigned_abs() > (1 << 53) - 1 => format!("{}n", n),
        Lit::Int(n) => n.to_string(),
        Lit::Float(f) => float_js(*f),
        Lit::Dec(d) => format!("new W.Dec({}n, {})", d.mantissa(), d.scale()),
        Lit::Str(s) => js_str(s),
    }
}

/// A float as JavaScript. JSON has no `inf`: `1e999` is inf on the server, and
/// was null here (FEEDBACK16.md, Q-120; branch feedback20-fixes). A whole one is an Fl, as the
/// runtime keeps one, or `2.0` would be the int 2 (FEEDBACK55.md, Q-775; branch feedback55).
fn float_js(f: f64) -> String {
    if f.is_finite() && f.fract() == 0.0 {
        format!("new W.Fl({:?})", f)
    } else if f.is_finite() {
        format!("{:?}", f)
    } else if f.is_nan() {
        "NaN".into()
    } else if f > 0.0 {
        "Infinity".into()
    } else {
        "-Infinity".into()
    }
}

/// Whether JavaScript puts key `k` of an object before the others, in number order: an array
/// index, "0" to "4294967294" written so (FEEDBACK55.md, Q-875; branch feedback55).
fn array_index(k: &str) -> bool {
    k.bytes().all(|b| b.is_ascii_digit()) && (k == "0" || !k.starts_with('0')) && k.parse::<u64>().is_ok_and(|n| n <= 4_294_967_294)
}

/// A map literal `js` with keys `keys` (as written, a key written twice once): with an array
/// index among them where JavaScript would not have it, made a map that keeps the order they were
/// written in, as the server's does (FEEDBACK55.md, Q-875; branch feedback55).
fn kept_in_order<'k>(js: String, keys: impl Iterator<Item = &'k str> + Clone) -> String {
    // Array indexes first, rising, are where JavaScript puts them.
    let (mut named, mut last, mut js_order) = (false, -1i64, true);
    for k in keys.clone() {
        if array_index(k) {
            let x: i64 = k.parse().unwrap_or(0);
            js_order = js_order && !named && x > last;
            last = x;
        } else {
            named = true;
        }
    }
    if js_order {
        return js;
    }
    let mut seen = HashSet::new();
    let order: Vec<String> = keys.filter(|k| seen.insert(*k)).map(js_str).collect();
    format!("W.ordered({}, [{}])", js, order.join(", "))
}

/// A top-level constant's value as JavaScript, for the bundle. JSON would
/// do but for decimals (text in JSON) and ints past 2^53 (rounded): those
/// are written as the literals `lit_js` gives, wherever they are inside
/// lists and maps (FEEDBACK5.md, Q-045; branch stays-fixes).
fn value_js(v: &Value) -> String {
    fn exact(v: &Value) -> bool {
        match v {
            Value::Dec(_) => false,
            Value::Int(n) => n.unsigned_abs() <= (1 << 53) - 1,
            Value::Float(f) => f.is_finite() && f.fract() != 0.0,
            Value::List(l) => l.iter().all(exact),
            // In a JSON literal `__proto__` sets the prototype, and the key is
            // lost (FEEDBACK16.md, Q-119; branch feedback20-fixes); an array index
            // is put first (FEEDBACK55.md, Q-875; branch feedback55).
            Value::Map(m) => m.iter().all(|(k, x)| &**k != "__proto__" && !array_index(k) && exact(x)),
            // JSON makes an error value a map (FEEDBACK55.md, Q-875's review; branch feedback55).
            // And trusted CSS a text (FEEDBACK79.md, Q-1250; branch feedback72-81).
            Value::Err(..) | Value::Css(_) => false,
            _ => true,
        }
    }
    if exact(v) {
        return v.to_json().to_string();
    }
    match v {
        Value::Dec(d) => format!("new W.Dec({}n, {})", d.mantissa(), d.scale()),
        Value::Int(n) => format!("{}n", n),
        Value::Float(f) => float_js(*f),
        Value::List(l) => format!("[{}]", l.iter().map(value_js).collect::<Vec<_>>().join(",")),
        // `"__proto__": x` in a literal would set the object's prototype.
        Value::Map(m) => kept_in_order(
            format!(
                "{{{}}}",
                m.iter()
                    .map(|(k, x)| if &**k == "__proto__" { format!("[{}]:{}", js_str(k), value_js(x)) } else { format!("{}:{}", js_str(k), value_js(x)) })
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            m.keys().map(|k| &**k),
        ),
        // An error value as the runtime's, the program's own or a builtin's, its value inside as
        // the rest: JSON wrote `{"error": ...}`, a map to the browser, `is_err` false
        // (FEEDBACK55.md, Q-875's review; branch feedback55). Markup and functions never come
        // here (`not_sendable`: they are made in the browser from their definition).
        Value::Err(e, own, _) => format!("new W.Err({}, {})", value_js(e), own),
        // Trusted CSS as the runtime's, as the server holds it: a top-level `let` of css`...`
        // went as text, and a component made in the browser escaped it (FEEDBACK79.md, Q-1250;
        // branch feedback72-81).
        Value::Css(t) => format!("W.csst({})", js_str(t)),
        other => other.to_json().to_string(),
    }
}

impl<'a> Compiler<'a> {
    fn new(it: &'a Interp) -> Self {
        Compiler {
            t_keys: Some(Vec::new()),
            states: Vec::new(),
            facts: Facts::default(),
            fact_lists: HashMap::new(),
            fact_refs: Vec::new(),
            it,
            known: known(it),
            defs: Vec::new(),
            blocks: Vec::new(),
            mutable: HashSet::new(),
            reactive: false,
            row: None,
            cur_row: None,
            read_log: None,
            row_mask: 0,
            last_here: false,
            views: HashSet::new(),
            view_defs: Vec::new(),
            globals: HashMap::new(),
            handler: None,
            keep_promise: false,
            hoisted: HashMap::new(),
            waiting: HashSet::new(),
            later: 0,
            later_async: HashSet::new(),
            later_assumed: HashSet::new(),
            later_calls: Vec::new(),
            local_fns: Vec::new(),
            sync_calls: Vec::new(),
            ctxs: Vec::new(),
            counter: 0,
            root: None,
            unnamed: 0,
            line: 0,
            what: String::new(),
            file: None,
            types: HashSet::new(),
            dev: DEV.load(std::sync::atomic::Ordering::Relaxed),
            fn_top: false,
            cur_top: false,
            fn_called: None,
            cur_called: None,
            let_index: std::cell::OnceCell::new(),
            let_files: std::cell::OnceCell::new(),
            traced: std::cell::RefCell::new(HashMap::new()),
            via: Vec::new(),
            made: false,
            uses_json_attr: false,
            lazy_chunks: HashMap::new(),
        }
    }

    /// Puts the shape of the program's own type `name` in the bundle (and
    /// of the types it names), for `User(...)`, annotations and patterns.
    fn need_type(&mut self, name: &str) -> Result<(), QuilloError> {
        let Some(td) = self.it.types.get(name).cloned() else { return Ok(()) };
        if !self.types.insert(name.to_string()) {
            return Ok(());
        }
        let shape = if td.is_record() {
            let mut fs = Vec::new();
            for (k, ft) in td.ty.fields.as_deref().unwrap_or_default() {
                let t = self.ty_shape(ft)?;
                let d = match td.defaults.iter().find(|(d, _)| d == k) {
                    // Made for each record, in the program's top-level scope.
                    Some((_, e)) => {
                        let def = FnDef {
                            name: format!("{}.{}", td.name, k),
                            params: Vec::new(),
                            ret: None,
                            err: None,
                            effects: None,
                            server: false,
                            mcp: false,
                            component: false,
                            test: false,
                            line: td.line,
                            body: e.clone(),
                            nesting: 0,
                            file: None,
                            doc: None,
                            hot: Default::default(),
                            request_use: Default::default(), runs_by_itself: Default::default(), run: 0,
                        };
                        let saved = std::mem::take(&mut self.ctxs);
                        let r = self.function(&def);
                        self.ctxs = saved;
                        let (code, is_async) = r?;
                        if is_async {
                            self.line = td.line;
                            return self.err(format!("the default of `{}` in `{}` waits on the server, which a record made in the browser cannot", k, td.name));
                        }
                        code
                    }
                    None => "null".into(),
                };
                fs.push(format!("[{}, {}, {}]", js_str(k), t, d));
            }
            format!("{{r: [{}]}}", fs.join(", "))
        } else {
            format!("{{a: {}}}", self.ty_shape(&td.ty)?)
        };
        self.defs.push(format!("W.type({}, {});", js_str(name), shape));
        Ok(())
    }

    /// A type for the runtime's record checks: names, null allowed, what a
    /// list holds and a map's fields.
    fn ty_shape(&mut self, t: &Ty) -> Result<String, QuilloError> {
        for n in &t.names {
            self.need_type(n)?;
        }
        let e = match &t.elem {
            Some(e) => self.ty_shape(e)?,
            None => "null".into(),
        };
        let f = match &t.fields {
            Some(fs) => {
                let mut out = Vec::new();
                for (k, ft) in fs {
                    out.push(format!("[{}, {}]", js_str(k), self.ty_shape(ft)?));
                }
                format!("[{}]", out.join(", "))
            }
            None => "null".into(),
        };
        Ok(format!("{{n: [{}], o: {}, e: {}, f: {}, t: {}}}", t.names.iter().map(|n| js_str(n)).collect::<Vec<_>>().join(", "), t.optional, e, f, js_str(&t.text())))
    }

    /// A `list<T>` or map shape for `W.argshape` and `W.retshape` to check to the end, in the
    /// development bundle alone (`--watch`), as the server checks it there (FEEDBACK108.md,
    /// Q-1605; branch feedback107-109).
    fn dev_shape(&mut self, ty: &Ty) -> Result<Option<String>, QuilloError> {
        if !DEV.load(std::sync::atomic::Ordering::Relaxed) || !crate::interp::shaped(&self.it.types, ty) {
            return Ok(None);
        }
        self.ty_shape(ty).map(Some)
    }

    /// The shapes of the types an annotation names.
    fn need_types_in(&mut self, t: &Ty) -> Result<(), QuilloError> {
        for n in &t.names {
            self.need_type(n)?;
        }
        Ok(())
    }

    /// `two(a: int, b: int)` as the server's arity error says it, and, in development, where it
    /// is (`, lib/m.qwe:15`): a production bundle names none of the program's files
    /// (FEEDBACK108.md, Q-1633; branch feedback107-109).
    fn sig_said(&self, def: &FnDef) -> String {
        self.sig_as(def, self.cur_called.as_deref())
    }

    /// `sig_said`, by the name `called` where the program calls it so (`use two as one`).
    fn sig_as(&self, def: &FnDef, called: Option<&str>) -> String {
        let s = crate::interp::sig_shown_with(def, &self.it.base_dir, self.dev);
        let s = s.strip_prefix(": ").unwrap_or(&s);
        // By the name the program calls it (`use two as one`; Q-1633's second review).
        let s = match (called, s.strip_prefix(def.name.as_str())) {
            (Some(called), Some(rest)) => format!("{}{}", called, rest),
            _ => s.to_string(),
        };
        crate::privacy::demangle(&s)
    }

    /// An error said as `quillo check` says it, at `line` (else the line being compiled) of the file
    /// being compiled, without the "(compiled for the browser)" of `err` (FEEDBACK108.md, Q-1692;
    /// branch feedback107-109).
    fn err_here<T>(&self, msg: &str, line: u32) -> Result<T, QuilloError> {
        let e = QuilloError::new(msg.to_string(), if line > 0 { line } else { self.line });
        Err(match &self.file {
            Some(f) => e.in_file(&crate::error::shown_path(f)),
            None => e,
        })
    }

    /// Why a function of the program cannot run in the browser, said as `quillo check` says it
    /// where a component's code brought it there, with the way: ``lib.qwe:2: `read_file` is not
    /// available in the browser, where `helper` runs for <Counter> (called at a1.qwe:9): make
    /// `helper` a `server fn` ``. In a component's own code, or a value made as the bundle loads,
    /// `alone`, as before (FEEDBACK108.md, Q-1690 and Q-1692; branch feedback107-109).
    fn reach_err<T>(&self, why: Why, alone: String, line: u32) -> Result<T, QuilloError> {
        match self.reach_way() {
            Some((inner, c, called)) => self.err_here(&crate::check::reach_text(&why, &inner, &c, &called, self.made), line),
            None => self.err(alone),
        }
    }

    /// The function being compiled, the component whose code brought it to the browser, and the
    /// way, as `quillo check` says it (`reach_called`): none outside a function a component calls.
    fn reach_way(&self) -> Option<(String, String, String)> {
        let inner = self.what.strip_prefix('`')?.strip_suffix('`')?;
        let ci = self.via.iter().rposition(|(w, _, _)| w.starts_with('<'))?;
        let c = self.via[ci].0.trim_start_matches('<').trim_end_matches('>');
        let place = |f: &Option<Arc<str>>, l: u32| match f {
            Some(f) => {
                let at = crate::error::shown_path(f);
                // Outside the folder it runs in, its name, as `quillo check` says it.
                if Path::new(&at).is_absolute() || at.starts_with("..") {
                    format!("{}:{}", Path::new(&**f).file_name().map_or_else(|| at.clone(), |n| n.to_string_lossy().into_owned()), l)
                } else {
                    format!("{}:{}", at, l)
                }
            }
            None => format!("line {}", l),
        };
        let here = place(&self.via[ci].1, self.via[ci].2);
        let calls: Vec<String> = self.via[ci + 1..].iter().rev().map(|(w, f, l)| format!("called at {} by {}", place(f, *l), w)).collect();
        // The first three and the last of a long way, as `quillo check` says it.
        let way = if calls.len() > 4 {
            let mut w: Vec<String> = calls[..3].to_vec();
            w.push(format!("… {} more", calls.len() - 4));
            w.push(calls[calls.len() - 1].clone());
            w
        } else {
            calls
        };
        Some((inner.to_string(), c.to_string(), crate::check::reach_called(&way, c, &here)))
    }

    /// A top-level value made of the server's own, read by browser code: said with what makes it
    /// so, and where (FEEDBACK108.md, Q-1691; branch feedback107-109).
    fn private_err<T>(&self, name: &str, line: u32) -> Result<T, QuilloError> {
        let generic = || {
            format!(
                "`{}` is read from the server's environment, files, database, a service, a plugin, its \
                 command line or input, a site or `crypto`, and would be sent to every browser; pass \
                 what the page needs as a prop or read it with a `server fn`",
                name
            )
        };
        let Some((e, _, file)) = self.definition(name) else { return self.err(generic()) };
        let (vars, from) = (&self.known.private, &self.known.private_from);
        let Some(at) = private_at(&e, &mut |n| vars.contains(n) || from.contains(n)) else { return self.err(generic()) };
        let file = file.as_deref().map(crate::error::shown_path);
        // What made a value it is made of, followed (Q-1691's review).
        let (at, file) = private_traced(at, file, &mut |n| vars.contains(n) || from.contains(n), &mut |n| {
            self.definition(n).filter(|_| vars.contains(n)).map(|(e, _, f)| (e, f.as_deref().map(crate::error::shown_path)))
        }, &mut self.traced.borrow_mut());
        if let Some((inner, c, called)) = self.reach_way() {
            return self.err_here(&crate::check::reach_text(&Why::Other(private_reason(name, &at, file.as_deref())), &inner, &c, &called, self.made), line);
        }
        let c = self.what.strip_prefix('<').and_then(|w| w.strip_suffix('>'));
        self.err_here(&private_said(name, &at, file.as_deref(), c), line)
    }

    /// Whether the program's function `name`, or one it calls, uses `http`: in the browser it waits
    /// on the network (`finish_call`).
    fn reads_http(&self, name: &str, seen: &mut HashSet<String>) -> bool {
        if !seen.insert(name.to_string()) {
            return false;
        }
        let Some(Value::Func(f)) = lookup(&self.it.globals, name) else { return false };
        if f.def.server || f.def.component {
            return false;
        }
        let params: Vec<String> = f.def.params.iter().map(|p| p.name.to_string()).collect();
        let mut names: Vec<String> = Vec::new();
        each_free(&f.def.body, true, &mut Bound::of(params), &mut |m, _| {
            if let Met::Expr(Expr::Ident(n, _)) = m {
                names.push(n.to_string());
            }
        });
        names.iter().any(|n| n == "http" && matches!(lookup(&self.it.globals, n), Some(Value::Map(_)))) || names.iter().any(|n| self.reads_http(n, seen))
    }

    fn err<T>(&self, msg: impl Into<String>) -> Result<T, QuilloError> {
        let msg = msg.into();
        // A function a component's code brought here says which, and where (FEEDBACK108.md,
        // Q-1690; branch feedback107-109).
        let where_ = match self.reach_way() {
            Some((inner, c, called)) => format!("`{}` (compiled for the browser, where it runs for <{}>, {}): ", inner, c, called),
            None if self.what.is_empty() => String::new(),
            None => format!("{} (compiled for the browser): ", self.what),
        };
        let e = QuilloError::new(format!("{}{}", where_, msg), self.line);
        Err(match &self.file {
            Some(f) => e.in_file(&crate::error::shown_path(f)),
            None => e,
        })
    }

    /// A new block's name, for its declaration's rest (` = W.block(...);`), which it is pushed
    /// with. In development it is named by what it holds, not by how many came before: one
    /// component's new block renamed every later component's, so each of their files changed
    /// with it (FEEDBACK54.md, Q-688; branch hmr). The same text is the same block. In
    /// production, the short name.
    fn block_name(&mut self, prefix: &str, rest: &str) -> String {
        if !self.dev {
            let name = format!("{}{}", prefix, self.blocks.len());
            self.blocks.push(format!("const {}{}", name, rest));
            return name;
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        rest.hash(&mut h);
        // `$$`: a variable's name (`$b_1`, for a state `b`) never has a second `$`.
        let mut name = format!("${}_{:012x}", prefix, h.finish() & 0xffff_ffff_ffff);
        loop {
            let decl = format!("const {}{}", name, rest);
            match self.blocks.iter().find(|b| b.starts_with(&format!("const {} ", name))) {
                Some(b) if *b == decl => return name,
                Some(_) => name.push('x'),
                None => {
                    self.blocks.push(decl);
                    return name;
                }
            }
        }
    }

    fn fresh(&mut self, name: &str) -> String {
        self.counter += 1;
        let clean: String = name.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
        format!("${}_{}", clean, self.counter)
    }

    fn ctx(&mut self) -> &mut FnCtx {
        self.ctxs.last_mut().expect("inside a function")
    }

    fn temp(&mut self) -> String {
        let c = self.ctx();
        c.temps += 1;
        format!("$t{}", c.temps - 1)
    }

    fn push_scope(&mut self) {
        self.ctx().scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.ctx().scopes.pop();
    }

    /// Declares a name in the innermost scope; returns its JS name. A second
    /// `let` of the same name in one scope reuses the variable, as on the server.
    fn declare(&mut self, name: &str, func: Option<bool>) -> String {
        if let Some(Local::Var(js, _)) = self.ctx().scopes.last().and_then(|s| s.get(name)).cloned() {
            self.ctx().scopes.last_mut().unwrap().insert(name.to_string(), Local::Var(js.clone(), func));
            return js;
        }
        let js = self.fresh(name);
        self.ctx().scopes.last_mut().unwrap().insert(name.to_string(), Local::Var(js.clone(), func));
        js
    }

    /// A block's own `fn`s, each kept until its line as one written below (`Local::Later`): the
    /// functions written in a block name each other whatever their order, as the top level's
    /// do (FEEDBACK132.md, Q-2172, decided 2026-12-17; branch feedback132).
    fn later_fns(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            let Stmt::Fn(d) = s else { continue };
            let key = later_key(&d.name);
            let scope = self.ctx().scopes.last_mut().expect("a scope");
            // (A second `fn` of the name in one block: the first is the one kept.)
            if !scope.contains_key(&key) {
                scope.insert(key, Local::Later(None, &**d as *const FnDef));
                self.later += 1;
            }
        }
    }

    /// The local `fn` `name` written below, where the code being compiled is inside another
    /// local `fn` of its block, or of a block inside that one: how many functions deep its
    /// block is, its JS name, and whether it waits, as far as is known. Such a function runs
    /// once the block has made both, and finds it then, as the server's does. The block's own
    /// lines do not find it, nor a lambda written in them, which may run at once: for those
    /// the name is what it is above (`quillo check` says "is defined below" where it is
    /// nothing). One taken here as not waiting is held to that at its line (`later_assumed`).
    fn later_use(&mut self, name: &str) -> Option<(usize, String, bool)> {
        let key = later_key(name);
        let mut hit = None;
        'outer: for (ci, ctx) in self.ctxs.iter().enumerate().rev() {
            for (si, scope) in ctx.scopes.iter().enumerate().rev() {
                // A binding of the name in its own scope, or nearer, is the one meant.
                if scope.contains_key(name) {
                    return None;
                }
                if let Some(Local::Later(_, def)) = scope.get(&key) {
                    if self.ctxs[ci + 1..].iter().any(|c| c.named) {
                        hit = Some((ci, si, *def));
                        break 'outer;
                    }
                }
            }
        }
        let (ci, si, def) = hit?;
        let js = match self.ctxs[ci].scopes[si].get(&key) {
            Some(Local::Later(Some(js), _)) => js.clone(),
            _ => {
                let js = self.fresh(name);
                self.ctxs[ci].scopes[si].insert(key, Local::Later(Some(js.clone()), def));
                js
            }
        };
        let is_async = self.later_async.contains(&def);
        if !is_async {
            self.later_assumed.insert(def);
        }
        self.later_ref(ci, &js);
        Some((ci, js, is_async))
    }

    /// The local `fn` being compiled, written in the code `ci` functions deep, names that
    /// code's function `js` (`FnCtx::refs`).
    fn later_ref(&mut self, ci: usize, js: &str) {
        if let Some(owner) = self.local_fns.iter().find(|f| f.0 == ci).map(|f| f.1.clone()) {
            if owner != js && !self.ctxs[ci].refs.iter().any(|(o, t)| *o == owner && t == js) {
                self.ctxs[ci].refs.push((owner, js.to_string()));
            }
        }
    }

    /// The local `fn` being compiled calls `name`, taken as one that does not wait, in its own
    /// code and not in a lambda's: kept (`later_calls`).
    #[cold]
    fn later_called(&mut self, name: &str) {
        let Some((_, own, ptr)) = self.local_fns.last().filter(|_| self.ctxs.last().is_some_and(|c| c.named)).cloned() else { return };
        let callee = match self.later_use(name) {
            Some((_, js, _)) => js,
            None => match self.ctxs.iter().rev().flat_map(|c| c.scopes.iter().rev()).find_map(|s| s.get(name)) {
                Some(Local::Var(js, Some(false))) => js.clone(),
                _ => return,
            },
        };
        self.later_calls.push((callee, own, ptr));
    }

    /// The local `fn` `js` waits: so does each that calls it, and each that calls those.
    #[cold]
    fn later_waits(&mut self, js: &str) {
        let mut by: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, c) in self.later_calls.iter().enumerate() {
            by.entry(&c.0).or_default().push(i);
        }
        let mut todo = vec![js];
        while let Some(t) = todo.pop() {
            for i in by.remove(t).unwrap_or_default() {
                let (_, own, ptr) = &self.later_calls[i];
                self.later_async.insert(*ptr);
                todo.push(own);
            }
        }
    }

    /// The local `fn` `js` gives the answer of wait `from`: so do the functions of this code
    /// that name it, written above it, and those that name them. In the order written a
    /// function is held to what it names when it is made (`answer_read`); one named before
    /// its line is known only now (FEEDBACK132.md, Q-2172, with FEEDBACK55.md, Q-800; branch
    /// feedback132).
    fn later_gives(&mut self, js: &str, from: usize) {
        if self.ctx().refs.is_empty() {
            return;
        }
        let mut todo = vec![js.to_string()];
        let mut seen: HashSet<String> = HashSet::new();
        while let Some(t) = todo.pop() {
            let owners: Vec<String> = self.ctx().refs.iter().filter(|(_, x)| *x == t).map(|(o, _)| o.clone()).collect();
            for o in owners {
                if seen.insert(o.clone()) {
                    self.holds_answer(&o, from);
                    todo.push(o);
                }
            }
        }
    }

    /// Whether `name` means something here already, asked without reading it: a local, or a
    /// name of the program or the language (FEEDBACK66.md, Q-950, found in review; branch
    /// feedback66).
    fn known(&self, name: &str) -> bool {
        self.ctxs.iter().any(|c| c.scopes.iter().any(|s| s.contains_key(name))) || self.globals.contains_key(name) || name == "request" || lookup(&self.it.globals, name).is_some()
    }

    /// Declares `name` as `local` in the innermost scope.
    fn declare_as(&mut self, name: &str, local: Local) {
        self.ctx().scopes.last_mut().unwrap().insert(name.to_string(), local);
    }

    /// Whether `name` here is a component's or a view's parameter, asked without reading it.
    fn is_prop(&self, name: &str) -> bool {
        for ctx in self.ctxs.iter().rev() {
            for scope in ctx.scopes.iter().rev() {
                if let Some(l) = scope.get(name) {
                    return matches!(l, Local::Prop(_));
                }
            }
        }
        false
    }

    /// Whether `name` here is a component's state, asked without reading it.
    fn is_state(&self, name: &str) -> bool {
        for ctx in self.ctxs.iter().rev() {
            for scope in ctx.scopes.iter().rev() {
                if let Some(l) = scope.get(name) {
                    return matches!(l, Local::State(_) | Local::SlotState(_));
                }
            }
        }
        false
    }

    fn resolve(&mut self, name: &str) -> Result<Resolved, QuilloError> {
        // A local `fn` written below, named from inside another (`later_use`; FEEDBACK132.md,
        // Q-2172; branch feedback132). Asked only where one waits for its line.
        if self.later != 0 {
            if let Some((ci, js, is_async)) = self.later_use(name) {
                self.last_here = self.ctxs[ci].component.is_some();
                return Ok(Resolved::Local(js, Some(is_async)));
            }
        }
        let mut found = None;
        'outer: for (ci, ctx) in self.ctxs.iter().enumerate().rev() {
            for scope in ctx.scopes.iter().rev() {
                match scope.get(name) {
                    Some(Local::Var(js, f)) => found = Some((ci, Resolved::Local(js.clone(), *f))),
                    Some(Local::State(js)) => found = Some((ci, Resolved::State(js.clone()))),
                    Some(Local::SlotState(js)) => found = Some((ci, Resolved::SlotState(js.clone()))),
                    Some(Local::Reactive(js)) => found = Some((ci, Resolved::Reactive(js.clone()))),
                    Some(Local::Prop(n)) => found = Some((ci, Resolved::Prop(n.clone()))),
                    // (Kept under another key than its name: `later_key`.)
                    Some(Local::Later(..)) | None => continue,
                }
                break 'outer;
            }
        }
        // While a `fn` of that code is still below, a function it has made may name one: kept
        // for the answer that one may turn out to give (`later_gives`).
        if self.later != 0 {
            if let Some((ci, Resolved::Local(js, Some(_)))) = &found {
                let (ci, js) = (*ci, js.clone());
                self.later_ref(ci, &js);
            }
        }
        if let Some((ci, r)) = found {
            // What it gives can change, and so can what a function reading
            // it gives (`find(xs, (x) => x.id == wanted)`), or a function of
            // the component's own.
            self.last_here = self.ctxs[ci].component.is_some();
            if matches!(r, Resolved::State(_) | Resolved::SlotState(_) | Resolved::Reactive(_) | Resolved::Prop(_)) {
                self.reactive = true;
            }
            if let Some(log) = &mut self.read_log {
                match &r {
                    Resolved::State(js) | Resolved::SlotState(js) | Resolved::Reactive(js) => log.push(js.clone()),
                    Resolved::Prop(_) => log.push("*".into()),
                    _ => {}
                }
            }
            return Ok(r);
        }
        self.last_here = false;
        // The page's state: its signal, read and set as a component's state is (FEEDBACK68.md;
        // branch global-state).
        if let Some(js) = self.page_state(name)? {
            self.reactive = true;
            if let Some(log) = &mut self.read_log {
                log.push(js.clone());
            }
            return Ok(Resolved::State(js));
        }
        let (js, is_async) = self.global(name, self.line)?;
        Ok(Resolved::Global(js, is_async))
    }

    /// The signal of the page state `name`, if it is one; its initializer goes in the bundle once,
    /// for a page the server did not make with it. One the browser cannot run starts as null
    /// there: a page the server made carries every page state's value.
    fn page_state(&mut self, name: &str) -> Result<Option<String>, QuilloError> {
        // Its slot: compiled while a page is made, a read gives that page's value.
        if !crate::value::page_state_named(&self.it.globals, name) {
            return Ok(None);
        }
        let js = format!("W.gs({})", js_str(name));
        if self.globals.contains_key(name) {
            return Ok(Some(js));
        }
        self.globals.insert(name.to_string(), (js.clone(), false));
        self.states.push(name.to_string());
        let init = self.it.page_states.iter().find(|(n, ..)| n.as_str() == name).map(|(_, e, _)| e.clone());
        let code = match init {
            Some(e) => {
                let def = FnDef {
                    name: name.to_string(),
                    params: Vec::new(),
                    ret: None,
                    err: None,
                    effects: None,
                    server: false,
                    mcp: false,
                    component: false,
                    test: false,
                    line: self.line,
                    body: e,
                    nesting: 0,
                    file: None,
                    doc: None,
                    hot: Default::default(),
                    request_use: Default::default(),
                    runs_by_itself: Default::default(), run: 0,
                };
                let saved = (std::mem::take(&mut self.ctxs), self.counter, self.reactive, self.read_log.take());
                self.counter = 0;
                let r = self.function(&def);
                (self.ctxs, self.counter, self.reactive, self.read_log) = saved;
                match r {
                    Ok((code, false)) => code,
                    _ => "() => null".to_string(),
                }
            }
            None => "() => null".to_string(),
        };
        self.defs.push(format!("W.gi({}, {});", js_str(name), code));
        Ok(Some(js))
    }

    /// A top-level name used by browser code: compiled once, on first use.
    fn global(&mut self, name: &str, line: u32) -> Result<(String, bool), QuilloError> {
        if let Some(g) = self.globals.get(name) {
            return Ok(g.clone());
        }
        // What a global reads is its own, not the code that first used it.
        let saved = std::mem::replace(&mut self.reactive, false);
        let log = self.read_log.take();
        let rows = (self.row.take(), self.cur_row.take(), std::mem::replace(&mut self.row_mask, 0));
        let r = self.global_inner(name, line);
        self.reactive = saved;
        self.read_log = log;
        (self.row, self.cur_row, self.row_mask) = rows;
        r
    }

    fn global_inner(&mut self, name: &str, line: u32) -> Result<(String, bool), QuilloError> {
        if name == "request" {
            // In a function, as `quillo check` says it: a helper has no props (FEEDBACK108.md,
            // Q-1692; branch feedback107-109).
            if self.what.starts_with('`') {
                return self.err_here("`request` only exists in routes and `server fn`s; pass what you need as an argument", line);
            }
            return self.err("`request` is only available on the server; pass what you need as a prop");
        }
        let Some(v) = lookup(&self.it.globals, name) else {
            // The browser's own, read by itself (`let d = document`): what the page has under
            // that name, as `js("document")` reads it (FEEDBACK124.md, Q-2011; branch
            // feedback123-130).
            if self.browser_root(name) {
                self.js_name("js", Some(&Expr::Lit(Lit::Str(name.into()))))?;
                let r = (format!("B.js_value({},1)", js_str(name)), false);
                self.globals.insert(name.to_string(), r.clone());
                return Ok(r);
            }
            let hint = crate::check::browser_name_hint(name).unwrap_or_default();
            return self.err(format!("unknown name `{}`{}{}", name, crate::error::removed_note(name), hint));
        };
        let js = format!("G[{}]", js_str(name));
        // A library's name: what its script defined on the page (branch js-libraries).
        if let (Value::Builtin(&("__jslib", _)), Some(lib)) = (&v, self.it.js_libs.get(name)) {
            let r = (format!("B.js_value({})", js_str(&lib.global)), false);
            self.globals.insert(name.to_string(), r.clone());
            return Ok(r);
        }
        match &v {
            Value::Builtin(&(b, _)) => {
                if CLIENT_BUILTINS.contains(&b) {
                    // `parallel` waits for what it calls, and `ask` for an
                    // answer: they are awaited.
                    let r = (format!("B.{}", b), b == "parallel" || b == "ask" || b == "receive" || b == "markdown");
                    self.globals.insert(name.to_string(), r.clone());
                    Ok(r)
                } else if b.starts_with("native:") {
                    let n = crate::native::display_name(b);
                    self.reach_err(Why::Other(format!("`{}` is Rust, which runs on the server", n)), format!("`{}` is Rust, which runs on the server, not in the browser; call it from a `server fn`", n), line)
                } else if b == "env" {
                    self.reach_err(
                        Why::Missing("`env` is not available in the browser (except `env(\"PUBLIC_…\")` written out)".into()),
                        "`env` is not available in the browser; call it from a `server fn`, or read a variable named PUBLIC_... with its name written out: env(\"PUBLIC_MAP_TOKEN\")".into(),
                        line,
                    )
                } else {
                    self.reach_err(Why::Missing(format!("`{}` is not available in the browser", b)), format!("`{}` is not available in the browser; call it from a `server fn`", b), line)
                }
            }
            // The module, not a map of the program's own by its name.
            Value::Map(m)
                if matches!(name, "json" | "math" | "bit" | "stats" | "vec" | "re" | "money" | "channel" | "http" | "date" | "notification")
                    && m.values().any(|x| matches!(x, Value::Builtin(&(b, _)) if b.strip_prefix(name).map_or(false, |r| r.starts_with('.')))) =>
            {
                let r = (format!("B.{}", name), false);
                self.globals.insert(name.to_string(), r.clone());
                Ok(r)
            }
            Value::Map(m) if matches!(name, "db" | "udp" | "media") && m.values().all(|x| matches!(x, Value::Builtin(..))) => {
                self.reach_err(Why::Missing(format!("`{}` is not available in the browser", name)), format!("`{}` is not available in the browser; use it from a `server fn`", name), line)
            }
            // A function a sandboxed script made, which a helper kept in a global: never the
            // browser's, where it would run a visitor's script in every page that loads it, nor
            // anywhere once its script has ended. Refused, as a changed value is (Q-1274, found
            // reviewing the trusted CSS of FEEDBACK79.md's Q-1250, in its review; branch
            // feedback72-81).
            Value::Func(f) if f.def.run != 0 => self.err(format!(
                "`{}` holds a function a script made (`run_script`), which runs only while its script does and never in the browser; give the page a function the program wrote",
                name
            )),
            Value::Func(f) if f.def.server => {
                let r = (js.clone(), true);
                self.globals.insert(name.to_string(), r.clone());
                let idem = if crate::idempotency::used_by(&self.it.globals, &f.def) { ", true" } else { "" };
                self.defs.push(format!("{} = W.server({}{});", js, js_str(name), idem));
                Ok(r)
            }
            Value::Func(f) if f.def.component && self.lazy_chunks.contains_key(name) => {
                let url = &self.lazy_chunks[name];
                self.globals.insert(name.to_string(), (js.clone(), false));
                self.defs.push(format!("{} = W.lazy({}, {});", js, js_str(name), js_str(url)));
                Ok((js, false))
            }
            Value::Func(f) => {
                let def = f.def.clone();
                // `User(...)`: the record's shape goes with it.
                if self.it.types.contains_key(name) {
                    self.need_type(name)?;
                }
                // Recursive references see the function as not async until
                // known. If it turns out async, it is compiled again with
                // them awaited, and so is what it compiled meanwhile, which
                // may call it back.
                let (defs_before, known): (usize, HashSet<String>) = (self.defs.len(), self.globals.keys().cloned().collect());
                let (views_before, view_defs_before) = (self.views.clone(), self.view_defs.len());
                let mut assume_async = false;
                let use_slot = def.component
                    && self.slot_eligible(&def)
                    && {
                        let f = draw_facts(&self.it.globals, &def, &mut self.facts);
                        f.0.is_empty() && !f.1
                    };
                let (code, is_async) = loop {
                    self.globals.insert(name.to_string(), (js.clone(), assume_async));
                    let saved_ctxs = std::mem::take(&mut self.ctxs);
                    let saved_what = std::mem::replace(
                        &mut self.what,
                        if def.component { format!("<{}>", def.name) } else { format!("`{}`", def.name) },
                    );
                    let saved_line = self.line;
                    let saved_file = self.file.clone();
        if def.file.is_some() {
            self.file = def.file.clone();
        }
                    // Its own line, in its own file: the larger of it and the reference's mixed
                    // two files' lines (FEEDBACK18.md, Q-101, seen again in FEEDBACK108.md; branch
                    // feedback107-109).
                    self.line = if def.line > 0 { def.line } else { line };
                    // Each definition numbers its names from 1, in a function of its own: a
                    // variable added to one renumbered every later one's (FEEDBACK54.md, Q-688;
                    // branch hmr).
                    let saved_counter = std::mem::replace(&mut self.counter, 0);
                    let saved_unnamed = std::mem::replace(&mut self.unnamed, 0);
                    let saved_root = self.root.replace(def.clone());
                    // Who brought it here, and where (FEEDBACK108.md, Q-1690; branch feedback107-109).
                    self.via.push((saved_what.clone(), saved_file.clone(), line));
                    let saved_made = std::mem::replace(&mut self.made, false);
                    let res = if use_slot {
                        self.slot_component(&def).map(|s| (s, false))
                    } else if def.component {
                        self.component(&def)
                    } else {
                        self.fn_top = true;
                        self.fn_called = (name != def.name).then(|| name.to_string());
                        self.function(&def)
                    };
                    self.via.pop();
                    self.made = saved_made;
                    self.counter = saved_counter;
                    self.unnamed = saved_unnamed;
                    self.root = saved_root;
                    self.ctxs = saved_ctxs;
                    self.what = saved_what;
                    self.line = saved_line;
                    self.file = saved_file;
                    let (code, is_async) = res?;
                    if is_async && !assume_async {
                        self.defs.truncate(defs_before);
                        self.globals.retain(|k, _| known.contains(k));
                        // With the defs they name (the seventeenth review of slice C; FEEDBACK88.md,
                        // Q-1380; branch feedback86-89).
                        self.fact_lists.retain(|_, (i, _)| *i < defs_before);
                        self.fact_refs.retain(|(i, _, _)| *i < defs_before);
                        self.views = views_before.clone();
                        self.view_defs.truncate(view_defs_before);
                        assume_async = true;
                        continue;
                    }
                    break (code, is_async);
                };
                let code = if use_slot {
                    format!("{} = {};", js, code)
                } else if def.component {
                    // What its draw reads and does, for a failed draw's probe, when it reads page
                    // states or writes (see `draw_facts`).
                    let facts = draw_facts(&self.it.globals, &def, &mut self.facts);
                    let (reads, writes) = (&facts.0, facts.1);
                    if reads.is_empty() && !writes {
                        format!("{} = W.component({}, {});", js, js_str(&def.name), code)
                    } else {
                        // A long list another component was given already is that one's: forty
                        // components calling into a cycle of a thousand functions wrote its
                        // thousand names forty times, 316 KB more to send and to compress at
                        // start (the sixteenth review of slice C; FEEDBACK88.md, Q-1380; branch
                        // feedback86-89). Only one whose def is written already, which runs before
                        // this one as the defs run in order: not this one's own, which an async
                        // retry wrote and dropped (the seventeenth review).
                        let at = Arc::as_ptr(&facts) as usize;
                        let same = (reads.len() >= 8).then(|| self.fact_lists.get(&at)).flatten().filter(|(i, j)| self.defs.get(*i).is_some_and(|d| d.starts_with(&format!("{} = W.component(", j)))).cloned();
                        let r = match &same {
                            Some((i, j)) => {
                                self.fact_refs.push((self.defs.len(), *i, j.clone()));
                                format!("{}.$f.r", j)
                            }
                            None => {
                                let r: Vec<String> = reads.iter().map(|n| js_str(n)).collect();
                                format!("[{}]", r.join(", "))
                            }
                        };
                        if same.is_none() && reads.len() >= 8 {
                            self.fact_lists.insert(at, (self.defs.len(), js.clone()));
                        }
                        format!("{} = W.component({}, {}, {{ r: {}, w: {} }});", js, js_str(&def.name), code, r, u8::from(writes))
                    }
                } else {
                    format!("{} = {};", js, code)
                };
                self.defs.push(code);
                self.globals.insert(name.to_string(), (js.clone(), is_async));
                Ok((js, is_async))
            }
            other => {
                if self.known.assigned.contains(name) {
                    return self.reach_err(
                        Why::Changed(name.to_string()),
                        format!(
                            "`{}` is a server variable that the program changes; pass it as a prop or read it with a `server fn`, or, for one each page has of its own, write `state {} = ...` at the top",
                            name, name
                        ),
                        line,
                    );
                }
                if self.known.private.contains(name) {
                    return self.private_err(name, line);
                }
                if let Some(bad) = not_sendable(other) {
                    // A constant holding functions (a table of rules, say)
                    // is made in the browser too, from its definition.
                    if let Some((e, at, file)) = self.definition(name) {
                        // Where it is defined, its file and line, not the line of the reference in
                        // the file compiled (FEEDBACK18.md, Q-101, seen again in FEEDBACK108.md;
                        // branch feedback107-109).
                        return self.global_made(name, &js, e, if at > 0 { at } else { line }, file);
                    }
                    return self.err(format!("`{}` is {}, which cannot be sent to the browser", name, bad));
                }
                // What a visitor may see of it, as the server sends a value to a page: a builtin's
                // error says `internal error` (FEEDBACK55.md, Q-875's review; branch feedback55).
                self.defs.push(format!("{} = {};", js, value_js(&crate::server::for_visitor(other.clone()))));
                let r = (js, false);
                self.globals.insert(name.to_string(), r.clone());
                Ok(r)
            }
        }
    }

    /// What `let name = ...` at the top of the program gave `name`, for a
    /// name bound once, alone; with its line, and its file as the functions of that file name it
    /// (none where the file defines no function) (FEEDBACK18.md, Q-101; branch feedback107-109).
    fn definition(&self, name: &str) -> Option<(Expr, u32, Option<Arc<str>>)> {
        // From an index of the program's `let`s made once a compile, and each file's name: each
        // look walked the whole program, which a chain of values followed for a message made
        // quadratic (FEEDBACK108.md, Q-1691's second review; branch feedback107-109).
        let index = self.let_index.get_or_init(|| {
            let mut index: HashMap<String, Option<(usize, usize)>> = HashMap::new();
            for (i, stmts) in self.it.program.iter().enumerate() {
                for (j, st) in stmts.iter().enumerate() {
                    if let Stmt::Let(Pattern::Bind(n), _, _) = st {
                        index.entry(n.to_string()).and_modify(|e| *e = None).or_insert(Some((i, j)));
                    }
                }
            }
            index
        });
        let (i, j) = (*index.get(name)?)?;
        let stmts = &self.it.program[i];
        let Stmt::Let(_, e, line) = &stmts[j] else { return None };
        let files = self.let_files.get_or_init(|| {
            // Its file, as a function of the file, or one written in a `let` of it, holds it (a
            // `let` keeps none; FEEDBACK108.md, Q-1691; branch feedback107-109).
            self.it
                .program
                .iter()
                .map(|stmts| {
                    // As it was read, else as its functions say (FEEDBACK108.md, Q-1691's third
                    // review; branch feedback107-109).
                    if let Some(f) = self.it.program_files.get(&(Arc::as_ptr(stmts) as usize)) {
                        return Some(f.clone());
                    }
                    stmts.iter().find_map(|s| match s {
                        Stmt::Fn(d) => d.file.clone(),
                        Stmt::Let(_, e, _) => {
                            let mut f = None;
                            crate::check::walk_expr(e, &mut |x| {
                                if let (None, Expr::Lambda(d)) = (&f, x) {
                                    f = d.file.clone();
                                }
                            });
                            f
                        }
                        _ => None,
                    })
                })
                .collect()
        });
        Some((e.clone(), *line, files[i].clone()))
    }

    /// A constant compiled from its definition: a function of nothing,
    /// called once when the bundle loads.
    fn global_made(&mut self, name: &str, js: &str, e: Expr, line: u32, file: Option<Arc<str>>) -> Result<(String, bool), QuilloError> {
        let def = FnDef {
            name: name.to_string(),
            params: Vec::new(),
            ret: None,
            err: None,
            effects: None,
            server: false,
            mcp: false,
            component: false,
            test: false,
            line,
            body: e,
            nesting: 0,
            file: file.clone(),
            doc: None,
            hot: Default::default(),
            request_use: Default::default(), runs_by_itself: Default::default(), run: 0,
        };
        // Until made, references to it (from functions it holds) find it.
        self.globals.insert(name.to_string(), (js.to_string(), false));
        let saved_ctxs = std::mem::take(&mut self.ctxs);
        let saved_what = std::mem::replace(&mut self.what, format!("`{}`", name));
        let saved_counter = std::mem::replace(&mut self.counter, 0);
        // Its own file and line, as a function's are (Q-101).
        let (saved_line, saved_file) = (self.line, self.file.clone());
        if file.is_some() {
            self.file = file;
        }
        self.line = line;
        // Who brought it here (`reach_err`; FEEDBACK108.md, Q-1690; branch feedback107-109).
        self.via.push((saved_what.clone(), saved_file.clone(), saved_line));
        let saved_made = std::mem::replace(&mut self.made, true);
        let res = self.function(&def);
        self.made = saved_made;
        self.via.pop();
        self.line = saved_line;
        self.file = saved_file;
        self.counter = saved_counter;
        self.ctxs = saved_ctxs;
        self.what = saved_what;
        let (code, is_async) = res?;
        if is_async {
            return self.err(format!("`{}` waits on the server to be made, so the browser cannot make it", name));
        }
        self.defs.push(format!("{} = ({})();", js, code));
        Ok((js.to_string(), false))
    }

    fn new_ctx(&mut self, component: Option<String>, is_async: bool) {
        self.ctxs.push(FnCtx { scopes: vec![HashMap::new()], temps: 0, is_async, needs_async: false, component, view: false, hoisted: false, state_init: false, waits_js: false, claims: Vec::new(), marks: Vec::new(), answers: Answers::default(), named: false, redo: false, refs: Vec::new(), who: None });
    }

    fn temps_decl(n: usize) -> String {
        if n == 0 {
            return String::new();
        }
        format!("let {};\n", (0..n).map(|i| format!("$t{}", i)).collect::<Vec<_>>().join(", "))
    }

    /// Parameter defaults and checks; returns the JS parameter names.
    fn params(&mut self, def: &FnDef, out: &mut String, check_arity: bool) -> Result<Vec<String>, QuilloError> {
        // With its signature, as the server says an arity error: a top-level function's from its
        // `W.meta` (`1`), a nested one's here; none for a lambda (FEEDBACK108.md, Q-1633; branch
        // feedback107-109).
        // By the program's name, not a private one's inner name (`two__pv…`), as `quillo check`
        // says it; its signature then here, as `G` holds it by the inner one (FEEDBACK108.md,
        // Q-1633's review; branch feedback107-109).
        let shown = crate::privacy::demangle(self.cur_called.as_deref().unwrap_or(&def.name));
        let fname = js_str(&shown);
        let called = match (def.name.starts_with('<'), self.cur_top && shown == self.cur_called.as_deref().unwrap_or(&def.name)) {
            (true, _) => fname.clone(),
            (false, true) => format!("{}, 1", fname),
            (false, false) => format!("{}, {}", fname, js_str(&self.sig_said(def))),
        };
        if check_arity {
            let n = def.params.len();
            let _ = writeln!(out, "if (arguments.length > {}) W.arity(arguments.length, {}, {});", n, n, called);
        }
        let mut names = Vec::new();
        for p in &def.params {
            let js = self.declare(&p.name, None);
            match &p.default {
                Some(d) => {
                    let dv = self.expr(d)?;
                    let _ = writeln!(out, "if ({} === undefined) {} = {};", js, js, dv);
                }
                None => {
                    let _ = writeln!(out, "if ({} === undefined) W.missing({}, {});", js, js_str(&p.name), called);
                }
            }
            if let Some(ty) = &p.ty {
                self.need_types_in(ty)?;
                // The parameter is what `argty` gives back: the float a whole number is where a
                // float is asked for (FEEDBACK128.md, Q-2091; branch feedback123-130).
                let call = format!("{0} = W.argty({0}, {1}, {2}, {3});", js, ty_js(&Some(ty.clone())), js_str(&p.name), fname);
                // The common types checked in place; `argty` says what is wrong.
                let checks: Option<Vec<String>> = ty
                    .names
                    .iter()
                    .map(|t| match t.as_str() {
                        "int" => Some(format!("Number.isInteger({})", js)),
                        // A whole float is an Fl, and a whole number an int (FEEDBACK55.md, Q-775;
                        // branch feedback55).
                        "float" => Some(format!("(typeof {0} === \"number\" ? !Number.isInteger({0}) : {0} instanceof W.Fl)", js)),
                        "num" => Some(format!("typeof {} === \"number\"", js)),
                        "str" => Some(format!("typeof {} === \"string\"", js)),
                        "date" => Some(format!("B.date.valid({}, \"date\")", js)),
                        "bool" => Some(format!("typeof {} === \"boolean\"", js)),
                        "list" => Some(format!("Array.isArray({})", js)),
                        _ => None,
                    })
                    .collect();
                match checks {
                    Some(mut cs) if ty.names.iter().all(|t| t != "any") => {
                        if ty.optional {
                            cs.push(format!("{} == null", js));
                        }
                        let _ = writeln!(out, "if (!({})) {}", cs.join(" || "), call);
                    }
                    _ => {
                        let _ = writeln!(out, "{}", call);
                    }
                }
                if let Some(shape) = self.dev_shape(ty)? {
                    let _ = writeln!(out, "W.argshape({}, {}, {}, {});", js, shape, js_str(&p.name), fname);
                }
            }
            names.push(js);
        }
        Ok(names)
    }

    /// A function or view. Compiled once synchronously; if it turns out to
    /// call the server, again as an `async function`.
    fn function(&mut self, def: &FnDef) -> Result<(String, bool), QuilloError> {
        let top = std::mem::replace(&mut self.fn_top, false);
        let saved = std::mem::replace(&mut self.cur_top, top);
        let called = self.fn_called.take();
        let saved_called = std::mem::replace(&mut self.cur_called, called);
        let r = self.function_inner(def);
        self.cur_top = saved;
        self.cur_called = saved_called;
        r
    }

    fn function_inner(&mut self, def: &FnDef) -> Result<(String, bool), QuilloError> {
        if def.effects.as_ref().map_or(false, |e| e.iter().any(|x| x != "time" && x != "random" && x != "http")) {
            let es = def.effects.as_ref().unwrap().join(", ");
            return self.reach_err(Why::With(es.clone()), format!("`{}` declares `with {}`, which the browser cannot do; make it a `server fn`", def.name, es), def.line);
        }
        let first = self.function_with(def, false)?;
        if !first.1 {
            return Ok((first.0, false));
        }
        let (code, _) = self.function_with(def, true)?;
        Ok((code, true))
    }

    fn function_with(&mut self, def: &FnDef, is_async: bool) -> Result<(String, bool), QuilloError> {
        let saved_line = self.line;
        let (later, blocks, hoisted, calls) = (self.later, self.blocks.len(), self.hoisted.clone(), self.later_calls.len());
        // Compiled again where a `fn` of its own, called above its line as one that does not
        // wait, turned out to wait (`FnCtx::redo`; FEEDBACK132.md, Q-2172; branch feedback132).
        // What the pass left unfinished has made, its templates too, goes with it.
        let (ctx, res, pre) = loop {
            self.line = def.line;
            self.new_ctx(None, is_async);
            if self.handler == Some(def as *const FnDef) || self.waiting.contains(&(def as *const FnDef)) {
                self.ctx().waits_js = true;
            }
            if self.dev {
                let unnamed = def.name.starts_with('<');
                self.unnamed += unnamed as u32;
                self.ctx().who = Some(if unnamed { self.unnamed.to_string() } else { js_str(&crate::privacy::demangle(&def.name)) });
            }
            self.ctx().named = self.local_fns.last().is_some_and(|f| f.2 == def as *const FnDef);
            let mut pre = String::new();
            let res = (|| -> Result<(Vec<String>, String), QuilloError> {
                let names = self.params(def, &mut pre, true)?;
                let body = self.body(&def.body)?;
                Ok((names, body))
            })();
            let ctx = self.ctxs.pop().unwrap();
            // (The `fn`s of its code that waited for their line went with it.)
            self.later = later;
            if !ctx.redo {
                break (ctx, res, pre);
            }
            self.blocks.truncate(blocks);
            self.hoisted.clone_from(&hoisted);
            self.later_calls.truncate(calls);
        };
        self.line = saved_line;
        // No code is around it: what called what in it is done with.
        if self.ctxs.is_empty() {
            self.later_calls.clear();
        }
        let (names, body) = res?;
        let checked = def.ret.is_some() || def.err.is_some();
        for t in def.ret.iter().chain(def.err.iter()) {
            self.need_types_in(t)?;
        }
        let body = claimed(&ctx, body);
        // A parameter's default may wait too: its mark is one to make as well, or it went to the
        // page as it is, and the page's whole script did not parse (FEEDBACK55.md, Q-800; branch
        // feedback55).
        let pre = claimed(&ctx, pre);
        // Declared before a parameter's default that uses one: after it, it threw "Cannot access
        // '$t0' before initialization" (FEEDBACK55.md, Q-800; branch feedback55). Only then: a
        // checked function's body is a function of its own, where its temps stay its own.
        let temps = Self::temps_decl(ctx.temps);
        let (head, temps) = if uses_temp(&pre) { (temps, String::new()) } else { (String::new(), temps) };
        let run = if leaves_early(&def.body) {
            format!("{}try {{\n{}}} catch ($e) {{ if ($e instanceof W.Ret) return $e.v; throw $e; }}\n", temps, body)
        } else {
            format!("{}{}", temps, body)
        };
        let ret_shape = match &def.ret {
            Some(t) => self.dev_shape(t)?,
            None => None,
        };
        let inner = if checked {
            let call = if is_async { waited_arrow(&run) } else { format!("(() => {{\n{}}})()", run) };
            let checked = format!(
                "W.retty({}, {}, {}, {})",
                call,
                ty_js(&def.ret),
                js_str(&def.name),
                match &def.err {
                    Some(t) => ty_js(&Some(t.clone())),
                    None => "null, false".into(),
                }
            );
            match ret_shape {
                Some(shape) => format!("return W.retshape({}, {}, {});\n", checked, shape, js_str(&def.name)),
                None => format!("return {};\n", checked),
            }
        } else {
            run
        };
        let func = if is_async {
            format!("async function ({}) {{\n{RUN_OPEN}{head}{}{}{RUN_CLOSE}}}", names.join(", "), pre, inner)
        } else {
            format!("function ({}) {{\n{head}{}{}}}", names.join(", "), pre, inner)
        };
        // Only named functions need their name and parameters at hand (views
        // are called with props by name); a lambda, made again on each
        // render, goes without.
        let code = if def.name == "<fn>" {
            func
        } else {
            // A top-level function's signature, for its arity errors (`params`; Q-1633).
            let sig = if self.cur_top && !def.name.starts_with('<') { format!(", {}", js_str(&self.sig_said(def))) } else { String::new() };
            format!(
                "W.meta({}, {}, [{}]{})",
                func,
                js_str(&def.name),
                def.params.iter().map(|p| js_str(&p.name)).collect::<Vec<_>>().join(", "),
                sig
            )
        };
        Ok((code, ctx.needs_async))
    }

    /// A `state`'s first value as compiled in `ctx`. One with a block whose `fn`, called above its
    /// line, turned out to wait is left there, and the component's code compiled again
    /// (`FnCtx::redo`; FEEDBACK132.md, Q-2172; branch feedback132).
    fn init_made(&mut self, made: Result<String, QuilloError>, ctx: &FnCtx) -> Result<String, QuilloError> {
        self.ctx().redo |= ctx.redo;
        made
    }

    /// A component: its parameters' names and its code.
    fn component(&mut self, def: &FnDef) -> Result<(String, bool), QuilloError> {
        let code = self.setup(def, false)?;
        Ok((format!("[{}], {}", def.params.iter().map(|p| js_str(&p.name)).collect::<Vec<_>>().join(", "), code), false))
    }

    fn slot_eligible(&self, def: &FnDef) -> bool {
        fn expr_reads_any(e: &Expr, names: &HashSet<String>) -> bool {
            let mut hit = false;
            each_expr(e, &mut |x| {
                if let Expr::Ident(n, _) = x {
                    if names.contains(n.as_str()) { hit = true; }
                }
            });
            hit
        }
        fn expr_disallowed(e: &Expr, it: &Interp, seen: &mut HashSet<String>) -> bool {
            let mut bad = false;
            each_expr(e, &mut |x| match x {
                Expr::Html(..) | Expr::Try(..) => bad = true,
                Expr::Call(callee, _, _) => {
                    if let Expr::Ident(n, _) = &**callee {
                        if matches!(n.as_str(), "live" | "every" | "run_after" | "listen" | "on_cleanup" | "channel" | "waiting" | "probe" | "ask" | "receive" | "parallel" | "markdown" | "js" | "js_new" | "html") {
                            bad = true;
                        } else {
                            match lookup(&it.globals, n) {
                                Some(Value::Func(f)) if !f.def.server && !f.def.component => {
                                    if seen.insert(n.to_string()) && expr_disallowed(&f.def.body, it, seen) {
                                        bad = true;
                                    }
                                }
                                Some(Value::Builtin(..)) => {}
                                _ => bad = true,
                            }
                        }
                    } else {
                        bad = true;
                    }
                }
                _ => {}
            });
            bad
        }
        fn html_ok(el: &HtmlEl, states: &HashSet<String>, it: &Interp, seen: &mut HashSet<String>) -> bool {
            if el.tag.starts_with(|c: char| c.is_uppercase())
                || el.tag.contains('-')
                || matches!(el.tag.as_str(), "svg" | "g" | "circle" | "ellipse" | "line" | "path" | "polygon" | "polyline" | "rect" | "text" | "tspan" | "defs" | "use" | "symbol" | "clipPath" | "mask" | "pattern" | "linearGradient" | "radialGradient" | "stop" | "image" | "select" | "option" | "optgroup" | "textarea" | "script" | "style" | "foreignObject" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "colgroup" | "datalist")
            {
                return false;
            }
            if let Some(id) = &el.id {
                if expr_disallowed(id, it, seen) { return false; }
            }
            for c in &el.classes {
                if expr_disallowed(c, it, seen) { return false; }
            }
            for (name, v) in &el.attrs {
                if name == "key" || name == "@mount" || name == "autofocus" || name.starts_with("bind:") { return false; }
                match v {
                    AttrVal::Spread(_) => return false,
                    AttrVal::Bool => if name.starts_with('@') { return false; },
                    AttrVal::Expr(e) => {
                        if name.starts_with('@') {
                            if matches!(name.as_str(), "@load" | "@error") || expr_disallowed(e, it, seen) { return false; }
                        } else if name == "style" {
                            if !matches!(fixed(e), Some(Lit::Str(_))) { return false; }
                        } else if name == "class" {
                            if expr_disallowed(e, it, seen) { return false; }
                        } else if fixed(e).is_none() {
                            if !matches!(name.as_str(), "id" | "checked" | "disabled" | "hidden" | "title" | "placeholder") {
                                return false;
                            }
                            if expr_disallowed(e, it, seen) { return false; }
                        }
                    }
                }
            }
            let all_els = el.children.iter().all(|c| match c {
                HtmlChild::El(_) => true,
                HtmlChild::Expr(Expr::Lit(Lit::Str(s))) => s.trim().is_empty(),
                _ => false,
            });
            if all_els {
                return el.children.iter().all(|c| match c {
                    HtmlChild::El(sub) => html_ok(sub, states, it, seen),
                    _ => true,
                });
            }
            el.children.iter().all(|c| match c {
                HtmlChild::El(_) => false,
                HtmlChild::Expr(e) => !has_markup(e) && !expr_disallowed(e, it, seen),
            })
        }

        if self.dev || def.effects.is_some() || def.server || def.ret.is_some() || def.err.is_some() || def.runs_by_itself() {
            return false;
        }
        if def.params.iter().any(|p| p.default.is_some() || p.name.as_ref() == "children") {
            return false;
        }
        let Expr::Block(stmts) = &def.body else { return false };
        let Some((last, head)) = stmts.split_last() else { return false };
        let root = match last {
            Stmt::Expr(Expr::Html(el, _)) | Stmt::Return(Some(Expr::Html(el, _)), _) => el,
            _ => return false,
        };
        let mut assigned = HashSet::new();
        collect_assigned(stmts, &mut assigned);
        let mut states = HashSet::new();
        let mut seen = HashSet::new();
        for s in head {
            match s {
                Stmt::State(name, init, _) => {
                    if expr_disallowed(init, self.it, &mut seen) { return false; }
                    states.insert(name.to_string());
                }
                Stmt::Let(Pattern::Bind(name), e, _) => {
                    if assigned.contains(name.as_str()) || expr_reads_any(e, &states) || expr_disallowed(e, self.it, &mut seen) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        html_ok(root, &states, self.it, &mut seen)
    }

    fn slot_compile_tree(&mut self, root: &HtmlEl, root_expr: &str, klist: bool) -> Result<(String, String, String, String), QuilloError> {
        fn esc_html(s: &str, attr: bool, out: &mut String) {
            for ch in s.chars() {
                match ch {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    '"' if attr => out.push_str("&quot;"),
                    _ => out.push(ch),
                }
            }
        }
        fn has_dyn_text(span: &[&Expr]) -> bool {
            span.iter().any(|e| !matches!(fixed(e), Some(Lit::Str(_))))
        }
        fn build_html(el: &HtmlEl, klist: bool, out: &mut String) {
            out.push('<');
            out.push_str(&el.tag);
            if let Some(id) = &el.id {
                if let Some(Lit::Str(s)) = fixed(id) {
                    out.push_str(" id=\"");
                    esc_html(&s, true, out);
                    out.push('"');
                }
            }
            if (!el.classes.is_empty() || el.attrs.iter().any(|(a, _)| a == "class"))
                && el.classes.iter().all(|e| matches!(fixed(e), Some(Lit::Str(_))))
                && !el.attrs.iter().any(|(a, v)| a == "class" && !matches!(v, AttrVal::Expr(e) if matches!(fixed(e), Some(Lit::Str(_)))))
            {
                let mut cls: Vec<&str> = el.classes.iter().filter_map(|e| match fixed(e) {
                    Some(Lit::Str(s)) if !s.is_empty() => Some(&**s),
                    _ => None,
                }).collect();
                for (a, v) in &el.attrs {
                    if a == "class" {
                        if let AttrVal::Expr(e) = v {
                            if let Some(Lit::Str(s)) = fixed(e) {
                                if !s.is_empty() { cls.push(&s); }
                            }
                        }
                    }
                }
                if !cls.is_empty() {
                    out.push_str(" class=\"");
                    esc_html(&cls.join(" "), true, out);
                    out.push('"');
                }
            }
            for (name, v) in &el.attrs {
                if name == "class" || name == "key" || name.starts_with('@') || name.starts_with("bind:") {
                    continue;
                }
                match v {
                    AttrVal::Bool if !matches!(name.as_str(), "value" | "checked" | "selected") => {
                        out.push(' ');
                        out.push_str(name);
                    }
                    AttrVal::Expr(e) if !matches!(name.as_str(), "value" | "checked" | "selected") => {
                        if let Some(l) = fixed(e) {
                            match l {
                                Lit::Nil => {}
                                Lit::Bool(false) if crate::interp::bool_attr_text(name, false).is_none() => {}
                                Lit::Bool(true) if crate::interp::bool_attr_text(name, true).is_none() => {
                                    out.push(' ');
                                    out.push_str(name);
                                }
                                Lit::Bool(b) => {
                                    if let Some(t) = crate::interp::bool_attr_text(name, *b) {
                                        out.push(' ');
                                        out.push_str(name);
                                        out.push_str("=\"");
                                        esc_html(t, true, out);
                                        out.push('"');
                                    }
                                }
                                Lit::Str(s) => {
                                    out.push(' ');
                                    out.push_str(name);
                                    out.push_str("=\"");
                                    esc_html(&s, true, out);
                                    out.push('"');
                                }
                                Lit::Int(n) => {
                                    out.push(' ');
                                    out.push_str(name);
                                    out.push_str("=\"");
                                    out.push_str(&n.to_string());
                                    out.push('"');
                                }
                                Lit::Float(f) => {
                                    out.push(' ');
                                    out.push_str(name);
                                    out.push_str("=\"");
                                    out.push_str(&f.to_string());
                                    out.push('"');
                                }
                                Lit::Dec(d) => {
                                    out.push(' ');
                                    out.push_str(name);
                                    out.push_str("=\"");
                                    esc_html(&d.to_string(), true, out);
                                    out.push('"');
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            out.push('>');
            if matches!(el.tag.as_str(), "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta" | "source" | "track" | "wbr") {
                return;
            }
            if el.children.iter().any(|c| matches!(c, HtmlChild::El(_))) {
                let mut span: Vec<&Expr> = Vec::new();
                for c in &el.children {
                    match c {
                        HtmlChild::El(sub) => {
                            if klist && !span.is_empty() && !has_dyn_text(&span) {
                                for e in &span {
                                    if let Expr::Lit(Lit::Str(s)) = e {
                                        esc_html(s, false, out);
                                    }
                                }
                            }
                            span.clear();
                            build_html(sub, klist, out);
                        }
                        HtmlChild::Expr(e) => span.push(e),
                    }
                }
                if klist && !span.is_empty() && !has_dyn_text(&span) {
                    for e in &span {
                        if let Expr::Lit(Lit::Str(s)) = e {
                            esc_html(s, false, out);
                        }
                    }
                }
            } else if el.children.iter().all(|c| matches!(c, HtmlChild::Expr(e) if matches!(fixed(e), Some(Lit::Str(_))))) {
                for c in &el.children {
                    if let HtmlChild::Expr(Expr::Lit(Lit::Str(s))) = c {
                        esc_html(s, false, out);
                    }
                }
            }
            out.push_str("</");
            out.push_str(&el.tag);
            out.push('>');
        }

        struct Walk<'a, 'b> {
            c: &'a mut Compiler<'b>,
            klist: bool,
            mis: &'static str,
            els: usize,
            texts: usize,
            vals: usize,
            walk: String,
            caches: String,
            patches: String,
        }
        fn emit_text_patch(w: &mut Walk, span: &[&Expr], tvar: &str) -> Result<(), QuilloError> {
            let mut parts = Vec::new();
            for e in span {
                if let Some(Lit::Str(s)) = fixed(e) {
                    parts.push(js_str(&s));
                } else {
                    let ej = w.c.expr(e)?;
                    parts.push(format!("W.slotText({ej})"));
                }
            }
            let txt_js = if parts.len() == 1 { parts.pop().unwrap() } else { format!("({})", parts.join(" + ")) };
            let vn = format!("_v{}", w.vals);
            let tn = format!("_n{}", w.vals);
            w.vals += 1;
            let _ = writeln!(w.caches, "let {vn},{tn};");
            let _ = writeln!(w.patches, "if({vn}!==({tn}={txt_js})){{{vn}={tn};if($c&&{tvar}.data!=={tn}){mis};else if(!$c){tvar}.data={tn};}}", mis = w.mis);
            Ok(())
        }
        fn walk_el(w: &mut Walk, el: &HtmlEl, parent_expr: &str, force_bind: bool) -> Result<bool, QuilloError> {
            let my_id = w.els;
            let my_var = format!("$e{}", my_id);
            w.els += 1;
            let mut body = String::new();
            let mut need_me = force_bind;

            if let Some(id) = &el.id {
                if fixed(id).is_none() {
                    need_me = true;
                    let expr_js = w.c.expr(id)?;
                    let vn = format!("_v{}", w.vals);
                    let tn = format!("_n{}", w.vals);
                    w.vals += 1;
                    let _ = writeln!(w.caches, "let {vn},{tn};");
                    let _ = writeln!(w.patches, "if({vn}!==({tn}=({expr_js}))){{{vn}={tn};if(!$c){{if({tn}==null||{tn}===false){my_var}.removeAttribute(\"id\");else {my_var}.setAttribute(\"id\",W.slotText({tn}));}}}}");
                }
            }
            let mut classes: Vec<&Expr> = el.classes.iter().collect();
            for (a, v) in &el.attrs {
                if let ("class", AttrVal::Expr(e)) = (a.as_str(), v) {
                    classes.push(e);
                }
            }
            if !classes.iter().all(|e| matches!(fixed(e), Some(Lit::Str(_)))) {
                need_me = true;
                let parts: Vec<String> = classes.iter().map(|e| w.c.expr(e)).collect::<Result<_, _>>()?;
                let cls_js = if parts.len() == 1 {
                    format!("W.cls1({})", parts[0])
                } else {
                    format!("W.cls([{}])", parts.join(", "))
                };
                let vn = format!("_v{}", w.vals);
                let tn = format!("_n{}", w.vals);
                w.vals += 1;
                let _ = writeln!(w.caches, "let {vn},{tn};");
                let _ = writeln!(w.patches, "if({vn}!==({tn}={cls_js})){{{vn}={tn};if(!$c){my_var}.className={tn};}}");
            }
            for (name, v) in &el.attrs {
                if name == "class" || name == "key" || name.starts_with("bind:") {
                    continue;
                }
                if let Some(ev) = name.strip_prefix('@') {
                    need_me = true;
                    let f = match v {
                        AttrVal::Expr(e @ Expr::Lambda(d)) if w.klist => {
                            let saved = w.c.handler.replace(&**d as *const FnDef);
                            let code = w.c.expr(e);
                            w.c.handler = saved;
                            code?
                        }
                        AttrVal::Expr(e) => w.c.expr(e)?,
                        _ => "true".into(),
                    };
                    if w.klist {
                        let _ = writeln!(body, "W.listen({my_var}, {}, {});", js_str(event_name(ev)), f);
                    } else {
                        let _ = writeln!(body, "W.slotOn({my_var}, {}, {}, $upd);", js_str(event_name(ev)), f);
                    }
                    continue;
                }
                if let AttrVal::Expr(e) = v {
                    if matches!(name.as_str(), "value" | "checked") || fixed(e).is_none() {
                        need_me = true;
                        let expr_js = w.c.expr(e)?;
                        match name.as_str() {
                            "value" => {
                                let vn = format!("_v{}", w.vals);
                                let tn = format!("_n{}", w.vals);
                                w.vals += 1;
                                let _ = writeln!(w.caches, "let {vn},{tn};");
                                let _ = writeln!(w.patches, "if({vn}!==({tn}=W.slotText({expr_js}))){{{vn}={tn};if(!$c&&{my_var}.value!=={tn}){my_var}.value={tn};}}");
                            }
                            "checked" if w.klist => {
                                let tn = format!("_ck{}", w.vals);
                                w.vals += 1;
                                let _ = writeln!(w.patches, "const {tn}=!!W.truthy({expr_js});if(!$c&&{my_var}.checked!=={tn}){my_var}.checked={tn};");
                            }
                            "checked" => {
                                let vn = format!("_v{}", w.vals);
                                let tn = format!("_n{}", w.vals);
                                w.vals += 1;
                                let _ = writeln!(w.caches, "let {vn},{tn};");
                                let _ = writeln!(w.patches, "if({vn}!==({tn}=!!W.truthy({expr_js}))){{{vn}={tn};if(!$c){my_var}.checked={tn};}}");
                            }
                            "disabled" | "hidden" => {
                                let vn = format!("_v{}", w.vals);
                                let tn = format!("_n{}", w.vals);
                                w.vals += 1;
                                let _ = writeln!(w.caches, "let {vn},{tn};");
                                let _ = writeln!(w.patches, "if({vn}!==({tn}=!!W.truthy({expr_js}))){{{vn}={tn};if(!$c){my_var}.{name}={tn};}}");
                            }
                            _ => {
                                let vn = format!("_v{}", w.vals);
                                let tn = format!("_n{}", w.vals);
                                w.vals += 1;
                                let _ = writeln!(w.caches, "let {vn},{tn};");
                                let _ = writeln!(w.patches, "if({vn}!==({tn}=({expr_js}))){{{vn}={tn};if(!$c){{if({tn}==null||{tn}===false){my_var}.removeAttribute({an});else {my_var}.setAttribute({an},W.slotText({tn}));}}}}", an = js_str(name));
                            }
                        }
                    }
                }
            }
            let hdr_pos = w.walk.len();
            if el.children.iter().any(|c| matches!(c, HtmlChild::El(_))) {
                let mut child_idx = 0usize;
                let mut span: Vec<&Expr> = Vec::new();
                let mut prev_el: Option<String> = None;
                let flush_span = |w: &mut Walk, span: &mut Vec<&Expr>, prev_el: &Option<String>, my_var: &str, need_me: &mut bool| -> Result<(), QuilloError> {
                    if has_dyn_text(span) {
                        *need_me = true;
                        let tid = w.texts;
                        w.texts += 1;
                        let tvar = format!("$tx{tid}");
                        let ptr = match prev_el {
                            Some(pe) => format!("{pe}.nextSibling"),
                            None => format!("{my_var}.firstChild"),
                        };
                        let _ = writeln!(w.walk, "const {tvar} = {ptr} && {ptr}.nodeType === 3 ? {ptr} : {my_var}.insertBefore(docText(\"\"), {ptr});");
                        emit_text_patch(w, span, &tvar)?;
                    }
                    span.clear();
                    Ok(())
                };
                // Walk element children and mixed dynamic text spans in source order.
                let items = &el.children;
                for i in 0..items.len() {
                    match &items[i] {
                        HtmlChild::El(sub) => {
                            if w.klist {
                                flush_span(w, &mut span, &prev_el, &my_var, &mut need_me)?;
                            } else {
                                span.clear();
                            }
                            // Force-bind this child element if a dynamic text span follows immediately.
                            let mut next_has_dyn = false;
                            if w.klist {
                                for k in (i + 1)..items.len() {
                                    match &items[k] {
                                        HtmlChild::El(_) => break,
                                        HtmlChild::Expr(e) if fixed(e).is_none() => { next_has_dyn = true; break; }
                                        _ => {}
                                    }
                                }
                            }
                            let sub_id = w.els;
                            let sub_used = walk_el(w, sub, &format!("{my_var}.children[{child_idx}]"), next_has_dyn)?;
                            need_me |= sub_used;
                            prev_el = if sub_used { Some(format!("$e{sub_id}")) } else { None };
                            child_idx += 1;
                        }
                        HtmlChild::Expr(e) => span.push(e),
                    }
                }
                if w.klist {
                    flush_span(w, &mut span, &prev_el, &my_var, &mut need_me)?;
                }
            } else if el.children.iter().any(|c| matches!(c, HtmlChild::Expr(e) if fixed(e).is_none())) {
                need_me = true;
                let tid = w.texts;
                w.texts += 1;
                let tvar = format!("$tx{tid}");
                let _ = writeln!(body, "const {tvar} = {my_var}.firstChild || {my_var}.appendChild(docText(\"\"));");
                let span: Vec<&Expr> = el.children.iter().filter_map(|c| match c {
                    HtmlChild::Expr(e) => Some(e),
                    _ => None,
                }).collect();
                emit_text_patch(w, &span, &tvar)?;
            }
            let all_els = el.children.iter().all(|c| match c {
                HtmlChild::El(_) => true,
                HtmlChild::Expr(Expr::Lit(Lit::Str(s))) => s.trim().is_empty(),
                _ => false,
            });
            if need_me {
                let mut len_chk = String::new();
                if all_els {
                    let el_count = el.children.iter().filter(|c| matches!(c, HtmlChild::El(_))).count();
                    let _ = write!(len_chk, " if ($c && {my_var}.children.length !== {el_count}) {mis};", mis = w.mis);
                }
                let hdr = if parent_expr == my_var {
                    format!("if ($c && (!{my_var} || {my_var}.localName !== {tag})) {mis};{len_chk}\n{body}", tag = js_str(&el.tag.to_ascii_lowercase()), mis = w.mis)
                } else {
                    let root_chk = if parent_expr == "$el.firstElementChild" {
                        format!(" if ($c && $el.children.length !== 1) {mis};", mis = w.mis)
                    } else {
                        String::new()
                    };
                    format!("const {my_var} = {parent_expr};{root_chk} if ($c && (!{my_var} || {my_var}.localName !== {tag})) {mis};{len_chk}\n{body}", tag = js_str(&el.tag.to_ascii_lowercase()), mis = w.mis)
                };
                w.walk.insert_str(hdr_pos, &hdr);
            }
            Ok(need_me)
        }

        let mut html_str = String::new();
        build_html(root, klist, &mut html_str);
        let mis = if klist { "W.klistMis()" } else { "W.slotMis()" };
        let mut w = Walk { c: self, klist, mis, els: 0, texts: 0, vals: 0, walk: String::new(), caches: String::new(), patches: String::new() };
        let _ = walk_el(&mut w, root, root_expr, klist)?;
        Ok((html_str, w.walk, w.caches, w.patches))
    }

    fn slot_component(&mut self, def: &FnDef) -> Result<String, QuilloError> {
        self.new_ctx(Some(def.name.clone()), false);
        let saved = (std::mem::take(&mut self.mutable), std::mem::replace(&mut self.reactive, false));
        let mut pre = String::new();
        let fname = js_str(&def.name);
        for p in &def.params {
            self.declare_as(&p.name, Local::Prop(p.name.to_string()));
            let _ = writeln!(pre, "if ($p.{} === undefined) W.missing({}, {});", p.name, js_str(&p.name), fname);
            if let Some(ty) = &p.ty {
                self.need_types_in(ty)?;
                // Checked again when a new value comes (FEEDBACK108.md, Q-1689; branch
                // feedback107-109).
                let _ = writeln!(pre, "W.propty($p, {}, {}, {}, null);", js_str(&p.name), ty_js(&Some(ty.clone())), fname);
                if let Some(shape) = self.dev_shape(ty)? {
                    let _ = writeln!(pre, "W.argshape($p.{}, {}, {}, {});", p.name, shape, js_str(&p.name), fname);
                }
            }
        }
        let Expr::Block(stmts) = &def.body else { unreachable!() };
        let (last, head) = stmts.split_last().unwrap();
        let root = match last {
            Stmt::Expr(Expr::Html(el, _)) | Stmt::Return(Some(Expr::Html(el, _)), _) => el,
            _ => unreachable!(),
        };
        for s in head {
            match s {
                Stmt::State(name, init, _) => {
                    let init_js = self.expr(init)?;
                    let k = js_str(name);
                    let _ = writeln!(pre, "if (!hasOwn($s, {k})) $s[{k}] = {init_js};");
                    self.declare_as(name, Local::SlotState(format!("$s[{k}]")));
                }
                Stmt::Let(Pattern::Bind(name), e, _) => {
                    let v = self.expr(e)?;
                    let js = self.declare(name, None);
                    let _ = writeln!(pre, "const {js} = {v};");
                }
                _ => unreachable!(),
            }
        }
        let (html_str, walk, caches, patches) = self.slot_compile_tree(root, "$el.firstElementChild", false)?;
        let ctx = self.ctxs.pop().unwrap();
        self.mutable = saved.0;
        self.reactive = saved.1;
        let params: Vec<String> = def.params.iter().map(|p| js_str(&p.name)).collect();
        Ok(format!(
            "W.slot({}, [{}], {}, function ($el, $s, $p, $upd, $c) {{\n{}{}{}{}\nreturn function ($c) {{\n{}}};\n}})",
            fname,
            params.join(", "),
            js_str(&html_str),
            Self::temps_decl(ctx.temps),
            pre,
            walk,
            caches,
            patches,
        ))
    }

    /// A component's code, or (with `view`) a view's for `<Name .../>`: it
    /// runs once, with its props as getters: `function ($i, $p)`, a view's
    /// `function ($p)`.
    fn setup(&mut self, def: &FnDef, view: bool) -> Result<String, QuilloError> {
        let (later, counter, blocks, hoisted, calls) = (self.later, self.counter, self.blocks.len(), self.hoisted.clone(), self.later_calls.len());
        // Compiled again where a `fn` of its own, called above its line as one that does not
        // wait, turned out to wait (`FnCtx::redo`; FEEDBACK132.md, Q-2172; branch feedback132).
        // Its names are numbered as in one pass: no code is around a component's or a view's.
        let (ctx, res) = loop {
            self.counter = counter;
            self.new_ctx(Some(def.name.clone()), false);
            self.ctx().view = view;
            let saved = (std::mem::take(&mut self.mutable), std::mem::replace(&mut self.reactive, false));
            self.sync_calls.push(sync_called(&def.body));
            let res = self.setup_inner(def);
            self.sync_calls.pop();
            let ctx = self.ctxs.pop().unwrap();
            self.mutable = saved.0;
            self.reactive = saved.1;
            self.later = later;
            if !ctx.redo {
                break (ctx, res);
            }
            self.blocks.truncate(blocks);
            self.hoisted.clone_from(&hoisted);
            self.later_calls.truncate(calls);
        };
        if self.ctxs.is_empty() {
            self.later_calls.clear();
        }
        let body = res?;
        Ok(format!("function ({}) {{\n{}{}}}", if view { "$p" } else { "$i, $p" }, Self::temps_decl(ctx.temps), body))
    }

    fn setup_inner(&mut self, def: &FnDef) -> Result<String, QuilloError> {
        let fname = js_str(&def.name);
        let mut out = String::new();
        let mut defaults = Vec::new();
        for p in &def.params {
            if let Some(d) = &p.default {
                let (v, _) = self.reactive_expr(d)?;
                defaults.push(format!("{}: () => ({})", js_str(&p.name), v));
            }
            self.declare_as(&p.name, Local::Prop(p.name.to_string()));
        }
        if !defaults.is_empty() {
            let _ = writeln!(out, "$p = W.props($p, {{{}}});", defaults.join(", "));
        }
        for p in &def.params {
            if p.default.is_none() {
                let _ = writeln!(out, "if ($p.{} === undefined) W.missing({}, {});", p.name, js_str(&p.name), fname);
            }
            if let Some(ty) = &p.ty {
                self.need_types_in(ty)?;
                // A component's checked again when a new value comes (FEEDBACK108.md, Q-1689; branch
                // feedback107-109). A view's too, but for a null that comes after: its failed draws
                // wait on its props as they load (FEEDBACK86-89), which was said again at each (see
                // `viewty`; branch feedback108-rest).
                if self.ctx().view {
                    // `viewty`: `argty`, and the prop read as the float a whole number is (Q-2091).
                    let _ = writeln!(out, "W.viewty($p, {}, {}, {});", js_str(&p.name), ty_js(&Some(ty.clone())), fname);
                } else {
                    let _ = writeln!(out, "W.propty($p, {}, {}, {}, $i);", js_str(&p.name), ty_js(&Some(ty.clone())), fname);
                }
                if let Some(shape) = self.dev_shape(ty)? {
                    let _ = writeln!(out, "W.argshape($p.{}, {}, {}, {});", p.name, shape, js_str(&p.name), fname);
                }
            }
        }
        // A body that can return early, or changes its own variables as it
        // runs, is made again whole when what it read changes (its state
        // stays).
        let again = runs_again_whole(&def.body);
        expr_assigned(&def.body, &mut self.mutable);
        if again {
            self.ctx().hoisted = true;
            let mut copy = String::new();
            for p in &def.params {
                let js = self.declare(&p.name, None);
                let _ = writeln!(copy, "let {} = $p.{};", js, p.name);
            }
            let body = self.body(&def.body)?;
            let _ = writeln!(
                out,
                // (`1`: a body made again whole, which a failed draw's probe tells from a place that
                // shows what it reads: FEEDBACK88.md, Q-1380, the thirteenth review of slice C;
                // branch feedback86-89.)
                "return W.frag([() => {{\n{}try {{\n{}}} catch ($e) {{ if ($e instanceof W.Ret) return $e.v; throw $e; }}\n}}], 1);",
                copy, body
            );
            return Ok(out);
        }
        match &def.body {
            Expr::Block(ss) => {
                self.push_scope();
                let r = self.setup_stmts(ss);
                self.pop_scope();
                out.push_str(&r?);
            }
            e => {
                let v = self.markup(e)?;
                let _ = writeln!(out, "return {};", v);
            }
        }
        Ok(out)
    }

    /// Statements of code that runs once: a `let` that reads what changes
    /// is a memo, a statement that does an effect, and the last value is
    /// markup.
    fn setup_stmts(&mut self, stmts: &[Stmt]) -> Result<String, QuilloError> {
        let mut body = String::new();
        let mut decls: Vec<String> = Vec::new();
        let n = stmts.len();
        self.later_fns(stmts);
        let mut pending: Option<(usize, Option<u32>)> = None;
        for (i, st) in stmts.iter().enumerate() {
            if let Some((at, line)) = pending.take() {
                self.mark(&mut body, at, line);
            }
            pending = Some((body.len(), crate::debug::stmt_line(st)));
            let last = i + 1 == n;
            match st {
                // The style is sent as the page's sheet, not in the code.
                Stmt::Expr(_) if style_of(st).is_some() => {}
                Stmt::Expr(e) if last => {
                    let v = self.markup(e)?;
                    let _ = writeln!(body, "return {};", v);
                }
                Stmt::Expr(e) => {
                    let (v, r) = self.reactive_expr(e)?;
                    if r {
                        let _ = writeln!(body, "W.effect(() => {{ {}; }});", v);
                    } else {
                        let _ = writeln!(body, "{};", v);
                    }
                }
                Stmt::Let(p, e, line) if !matches!(e, Expr::Lambda(_)) && !matches!(p, Pattern::Bind(n) if self.mutable.contains(n.as_str())) => {
                    self.line = *line;
                    // A function in the initializer may use the name it is given, as on the server:
                    // it runs after (`let room = channel.open(..., (m) => room.send(...))`). The
                    // browser's compile said "unknown name" where `quillo check` passed, and the
                    // server did not start (FEEDBACK66.md, Q-950; branch feedback66). Only a name
                    // that means nothing else here: one the function would read before the `let`
                    // is set (`map`'s, called at once) is the one before, as on the server (found
                    // in review).
                    let own = match p {
                        Pattern::Bind(n) if named_in_own_fns(n, e) && !self.known(n) => {
                            let m = self.fresh(n);
                            self.declare_as(n, Local::Reactive(m.clone()));
                            Some(m)
                        }
                        _ => None,
                    };
                    let (v, r) = self.reactive_expr(e)?;
                    if !r {
                        pending = None;
                        self.stmt(st, last, &mut body, &mut decls)?;
                        continue;
                    }
                    if let Pattern::Bind(name) = p {
                        let m = own.unwrap_or_else(|| self.fresh(name));
                        let _ = writeln!(body, "const {} = W.memo(() => ({}));", m, v);
                        self.declare_as(name, Local::Reactive(m));
                    } else {
                        let pat = self.pattern(p)?;
                        let b = self.fresh("b");
                        let _ = writeln!(
                            body,
                            "const {} = W.memo(() => {{ const $v = {}, $b = W.match({}, $v); if ($b === null) {}; return $b; }});",
                            b, v, pat, Self::nomatch_js("let", p, "$v", None)
                        );
                        let mut names = Vec::new();
                        pattern_names(p, &mut names);
                        for n in names {
                            let m = self.fresh(&n);
                            let _ = writeln!(body, "const {} = W.memo(() => {}.v[{}]);", m, b, js_str(&n));
                            self.declare_as(&n, Local::Reactive(m));
                        }
                    }
                    if last {
                        body.push_str("return null;\n");
                    }
                }
                _ => {
                    pending = None;
                    self.stmt(st, last, &mut body, &mut decls)?
                }
            }
        }
        if let Some((at, line)) = pending {
            self.mark(&mut body, at, line);
        }
        if stmts.is_empty() {
            body.push_str("return null;\n");
        }
        decls.sort();
        decls.dedup();
        let head = if decls.is_empty() { String::new() } else { format!("let {};\n", decls.join(", ")) };
        Ok(head + &body)
    }

    /// A function body as statements ending in `return`.
    fn body(&mut self, e: &Expr) -> Result<String, QuilloError> {
        match e {
            Expr::Block(stmts) => self.stmts(stmts),
            other => {
                let mut out = format!("return {};\n", self.expr(other)?);
                self.mark(&mut out, 0, Some(crate::debug::expr_line(other)).filter(|&l| l > 0));
                Ok(out)
            }
        }
    }

    /// Statements of a block, in a new scope, returning the last value.
    fn stmts(&mut self, stmts: &[Stmt]) -> Result<String, QuilloError> {
        self.push_scope();
        let res = self.stmts_inner(stmts);
        self.pop_scope();
        res
    }

    fn stmts_inner(&mut self, stmts: &[Stmt]) -> Result<String, QuilloError> {
        let mut body = String::new();
        let mut decls: Vec<String> = Vec::new();
        let n = stmts.len();
        self.later_fns(stmts);
        for (i, s) in stmts.iter().enumerate() {
            self.stmt(s, i + 1 == n, &mut body, &mut decls)?;
        }
        if stmts.is_empty() {
            body.push_str("return null;\n");
        }
        decls.sort();
        decls.dedup();
        let head = if decls.is_empty() { String::new() } else { format!("let {};\n", decls.join(", ")) };
        Ok(head + &body)
    }

    /// One statement into `body` (the last returns its value); variables it
    /// declares into `decls`.
    fn stmt(&mut self, s: &Stmt, last: bool, body: &mut String, decls: &mut Vec<String>) -> Result<(), QuilloError> {
        let start = body.len();
        self.stmt_code(s, last, body, decls)?;
        self.mark(body, start, crate::debug::stmt_line(s));
        Ok(())
    }

    /// In development, the line a statement's code comes from, where it starts.
    fn mark(&self, body: &mut String, at: usize, line: Option<u32>) {
        if let (true, Some(line)) = (self.dev, line) {
            body.insert_str(at, &format!("{}{}{}", MARK, line, MARK));
        }
    }

    fn stmt_code(&mut self, s: &Stmt, last: bool, body: &mut String, decls: &mut Vec<String>) -> Result<(), QuilloError> {
        {
            match s {
                Stmt::Expr(_) if style_of(s).is_some() => {}
                Stmt::Expr(e) => {
                    let v = self.expr(e)?;
                    if last {
                        let _ = writeln!(body, "return {};", v);
                    } else {
                        let _ = writeln!(body, "{};", v);
                    }
                }
                Stmt::Let(p, e, line) => {
                    self.line = *line;
                    if let (Pattern::Bind(n), Expr::Lambda(d)) = (p, e) {
                        let not_sync = self.sync_calls.last().map_or(false, |s| !s.contains(n.as_str()));
                        let c = self.ctx();
                        let own = c.component.is_some() && !c.view && not_sync;
                        if own || c.waits_js {
                            self.waiting.insert(&**d as *const FnDef);
                        }
                    }
                    let func = if let (Pattern::Bind(_), Expr::Lambda(d)) = (p, e) { Some(self.lambda_is_async(d)?) } else { None };
                    // Declared first when a function in it uses the name (FEEDBACK66.md, Q-950;
                    // branch feedback66).
                    let early = match p {
                        Pattern::Bind(n) if named_in_own_fns(n, e) && !self.known(n) => Some(self.declare(n, None)),
                        _ => None,
                    };
                    let before = self.ctx().marks.len();
                    let v = self.expr(e)?;
                    let answer = self.answer_in(e, before);
                    if let Pattern::Bind(n) = p {
                        let js = match early {
                            Some(js) => js,
                            None => self.declare(n, func),
                        };
                        decls.push(js.clone());
                        let _ = writeln!(body, "{} = {};", js, v);
                    } else {
                        let t = self.temp();
                        let mut names = Vec::new();
                        if let Some(cond) = simple_pattern(p, &t, &mut names) {
                            let _ = writeln!(body, "{} = {};", t, v);
                            if !cond.is_empty() {
                                let _ = writeln!(
                                    body,
                                    "if (!({})) {};",
                                    cond,
                                    Self::nomatch_js("let", p, &t, None)
                                );
                            }
                            for (n, at) in names {
                                let js = self.declare(&n, None);
                                decls.push(js.clone());
                                let _ = writeln!(body, "{} = {};", js, at);
                            }
                        } else {
                            let pat = self.pattern(p)?;
                            let _ = writeln!(body, "{} = W.match({}, {});", t, pat, v);
                            let _ = writeln!(
                                body,
                                "if ({} === null) {};",
                                t,
                                Self::nomatch_js("let", p, &v, None)
                            );
                            let mut all = Vec::new();
                            pattern_names(p, &mut all);
                            for n in all {
                                let js = self.declare(&n, None);
                                decls.push(js.clone());
                                let _ = writeln!(body, "{} = {}[{}];", js, t, js_str(&n));
                            }
                        }
                    }
                    self.bound_answer(p, answer);
                    if last {
                        body.push_str("return null;\n");
                    }
                }
                Stmt::SetField(o, name, op, e, line) => {
                    self.line = *line;
                    let o = self.expr(o)?;
                    let rhs = self.expr(e)?;
                    let op = match op {
                        AssignOp::Set => "",
                        AssignOp::Add => ", \"+\"",
                        AssignOp::Sub => ", \"-\"",
                    };
                    let _ = writeln!(body, "W.setf({}, {}, {}{});", o, js_str(name), rhs, op);
                    if last {
                        body.push_str("return null;\n");
                    }
                }
                Stmt::Assign(name, op, e, line) => {
                    self.line = *line;
                    let before = self.ctx().marks.len();
                    // A fold reads the state after its waits, not before them: three quick `n +=
                    // one()` read 0 each and counted 1. Every part still runs where it is written,
                    // so a stop in one leaves the next uncalled; only the read of the state moves
                    // (FEEDBACK55.md, Q-800; branch feedback55).
                    let first = self.fold_parts(*op, e, name, &mut *body)?;
                    let rhs = self.expr(e);
                    first.iter().for_each(|at| drop(self.hoisted.remove(at)));
                    let rhs = rhs?;
                    let answer = self.set_answer(e, before);
                    let target = self.resolve(name)?;
                    let cur = match &target {
                        Resolved::Local(js, _) | Resolved::SlotState(js) => js.clone(),
                        Resolved::State(js) => format!("{}.v", js),
                        Resolved::Reactive(_) | Resolved::Prop(_) => {
                            return self.err(format!(
                                "cannot assign to `{}`: it follows other values (a prop, a loop's item, a `let` of state); keep it in state: state {} = ...",
                                name, name
                            ))
                        }
                        Resolved::Global(..) => {
                            return self.err(format!(
                                "cannot assign to `{}` in the browser: it is a server variable (use `state {}` in the component, or a `server fn`)",
                                name, name
                            ))
                        }
                    };
                    let v = match op {
                        AssignOp::Set => rhs,
                        AssignOp::Add => format!("W.add({}, {})", cur, rhs),
                        AssignOp::Sub => format!("W.sub({}, {})", cur, rhs),
                    };
                    let fold = folds(*op, e, name);
                    if let (true, Resolved::State(js)) = (fold && !self.ctx().marks.is_empty(), &target) {
                        self.ctx().answers.folded.push(js.clone());
                    }
                    match (target, answer.filter(|_| !fold)) {
                        // The latest set of a state wins: every set claims its state, and a
                        // function that waits claims, before the wait, a state it sets after it
                        // with that wait's answer (see `claimed`). That set lands only while no
                        // other run (see `W.run`) has claimed the state since. Answers were shown
                        // in the order they came, so typing "abcd" ended on "a"'s, and clearing
                        // the field showed the answer still on its way (FEEDBACK55.md, Q-800; branch
                        // feedback55). A set with no answer in it says what the program does now,
                        // not what an old call said, and is always made: dropped, a handler's
                        // `reset(); msg = "done"` lost its own set to `reset`'s. A set an answer
                        // decides has one (see `set_answer`). So is a set that reads the state it
                        // sets (`n += 1`, `xs = xs + [x]`, `s = f(s)`), a fold, made on what the
                        // state holds: dropped, three likes counted one and an upload's `uploading
                        // -= 1` left the page busy for good (found in review).
                        (Resolved::State(js), Some(from)) => {
                            let at = match self.ctx().claims.iter().position(|(s, _)| *s == js) {
                                Some(i) => i,
                                None => {
                                    let c = self.temp();
                                    self.ctx().claims.push((js.clone(), c));
                                    self.ctx().claims.len() - 1
                                }
                            };
                            self.ctx().marks.push(Mark::Set(at, from));
                            let c = self.ctx().claims[at].1.clone();
                            // Before any wait it is a set as any other; after one, its claim's.
                            // The claim is read after the value, which may take it.
                            // In development it says when it gives way to another function's call
                            // (FEEDBACK132.md, Q-2171, decided 2026-12-17; branch feedback132).
                            let _ = match self.ctx().who.clone() {
                                Some(who) => writeln!(body, "W.gave({js}, {v}, {c}, {who}, {});", js_str(&crate::privacy::demangle(name))),
                                None => writeln!(body, "W.to({js}, {v}, {c});"),
                            };
                        }
                        (Resolved::State(js), None) => {
                            let _ = writeln!(body, "W.put({}, {});", js, v);
                        }
                        (Resolved::SlotState(js), None) => {
                            let _ = writeln!(body, "{} = {};", js, v);
                        }
                        _ => {
                            let _ = writeln!(body, "{} = {};", cur, v);
                            if let Some(from) = answer {
                                self.holds_answer(&cur, from);
                                self.closure_gave(name, &cur);
                            }
                        }
                    }
                    if last {
                        body.push_str("return null;\n");
                    }
                }
                Stmt::Fn(def) => {
                    self.line = def.line;
                    if def.test {
                        return self.err("`test fn` must be declared at the top level");
                    }
                    if def.server || def.component {
                        return self.err("`server fn` and `component` must be declared at the top level");
                    }
                    let ptr = &**def as *const FnDef;
                    // Made from this line on. A function above it that named it has given it its
                    // JS name already (`Local::Later`; FEEDBACK132.md, Q-2172; branch
                    // feedback132).
                    if self.later != 0 {
                        let key = later_key(&def.name);
                        let scope = self.ctx().scopes.last_mut().expect("a scope");
                        if matches!(scope.get(&key), Some(Local::Later(_, d)) if *d == ptr) {
                            let was = scope.remove(&key);
                            self.later -= 1;
                            if let Some(Local::Later(Some(js), _)) = was {
                                self.declare_as(&def.name, Local::Var(js, Some(false)));
                            }
                        }
                    }
                    // It can see itself, as on the server (FEEDBACK25.md, Q-316; branch
                    // feedback26-fixes).
                    let own_js = self.declare(&def.name, Some(false));
                    // Its own code finds the `fn`s written below it (`FnCtx::named`).
                    self.local_fns.push((self.ctxs.len() - 1, own_js, ptr));
                    let waits = self.lambda_is_async(def);
                    if waits.is_err() {
                        self.local_fns.pop();
                    }
                    let is_async = waits?;
                    // A function above it called it as one that does not wait, and it waits: the
                    // code they are written in is compiled again, with that known of it and of
                    // all that call it. Each time one more function is known to wait, so it ends. What is left of this pass is
                    // not compiled: the error is never said, `FnCtx::redo` is what
                    // `function_with` and `setup` read.
                    let assumed = self.later_assumed.remove(&ptr);
                    if is_async && assumed && self.later_async.insert(ptr) {
                        self.ctx().redo = true;
                        if let Some((_, js, _)) = self.local_fns.pop() {
                            self.later_waits(&js);
                        }
                        return self.err(format!("`{}` waits, and is compiled again", def.name));
                    }
                    let js = self.declare(&def.name, Some(is_async));
                    decls.push(js.clone());
                    let made = self.function(def);
                    self.local_fns.pop();
                    let (code, _) = made?;
                    let _ = writeln!(body, "{} = {};", js, code);
                    // A function reading an answer gives it (`fn g() { r }; v = g()`), and so do
                    // those above it that name it (`later_gives`).
                    let own: Vec<String> = def.params.iter().map(|p| p.name.to_string()).collect();
                    if let Some(from) = self.answer_read(&def.body, &own) {
                        self.holds_answer(&js, from);
                        self.later_gives(&js, from);
                    }
                    if last {
                        body.push_str("return null;\n");
                    }
                }
                Stmt::State(name, e, line) => {
                    self.line = *line;
                    if self.ctxs.len() != 1 || self.ctx().scopes.len() != 2 || self.ctx().component.is_none() || self.ctx().view {
                        return self.err("`state` can only be declared directly in a component's body");
                    }
                    let sig = self.fresh(name);
                    // `state x = live(load, ...args)`: a subscription.
                    if let Some((fname, args, every)) = self.live_call(e)? {
                        let mut argv = Vec::new();
                        for a in args {
                            argv.push(self.reactive_expr(a)?.0);
                        }
                        let gap = if every > 0 { format!(", {}", every) } else { String::new() };
                        let _ = writeln!(body, "const {} = W.live($i, {}, {}, () => [{}]{});", sig, js_str(name), js_str(&fname), argv.join(", "), gap);
                        self.declare_as(name, Local::State(sig));
                        if last {
                            body.push_str("return null;\n");
                        }
                        return Ok(());
                    }
                    let saved_reactive = self.reactive;
                    // The initializer may wait on the server; it runs once.
                    self.new_ctx(None, false);
                    self.ctx().state_init = true;
                    // Let the initializer see the component's names.
                    let outer = std::mem::take(&mut self.ctxs[0].scopes);
                    self.ctxs.last_mut().unwrap().scopes = outer.clone();
                    self.ctxs.last_mut().unwrap().scopes.push(HashMap::new());
                    let first = self.expr(e);
                    let mut init_ctx = self.ctxs.pop().unwrap();
                    let mut init = self.init_made(first, &init_ctx)?;
                    if init_ctx.needs_async {
                        self.ctxs.push(FnCtx { scopes: outer.clone(), temps: 0, is_async: true, needs_async: false, component: None, view: false, hoisted: false, state_init: true, waits_js: false, claims: Vec::new(), marks: Vec::new(), answers: Answers::default(), named: false, redo: false, refs: Vec::new(), who: None });
                        self.ctxs.last_mut().unwrap().scopes.push(HashMap::new());
                        let again = self.expr(e);
                        init_ctx = self.ctxs.pop().unwrap();
                        init = self.init_made(again, &init_ctx)?;
                    }
                    self.ctxs[0].scopes = outer;
                    self.reactive = saved_reactive;
                    // An initializer that reads the page runs again in the
                    // browser when the component is resumed (FEEDBACK18.md,
                    // Q-105; branch feedback18-fixes).
                    // `notification.state()` too, which the server cannot know (FEEDBACK67.md, B.3;
                    // branch pwa).
                    let page = ["B.js(", "B.js_new(", "B.js_value(", "B.notification.state("].iter().any(|f| init.contains(f));
                    let init = claimed(&init_ctx, init);
                    let (open, close) = if init_ctx.is_async { (RUN_OPEN, RUN_CLOSE) } else { ("", "") };
                    let _ = writeln!(
                        body,
                        "const {} = $i.sig({}, {}() => {{ {open}{}return {}; {close}}}{});",
                        sig,
                        js_str(name),
                        if init_ctx.is_async { "async " } else { "" },
                        Self::temps_decl(init_ctx.temps),
                        init,
                        if page { ", true" } else { "" }
                    );
                    self.declare_as(name, Local::State(sig));
                    if last {
                        body.push_str("return null;\n");
                    }
                }
                Stmt::Return(e, _) => {
                    let v = match e {
                        Some(e) => self.expr(e)?,
                        None => "null".into(),
                    };
                    let _ = writeln!(body, "throw new W.Ret({});", v);
                }
                Stmt::Route(r) => {
                    self.line = r.line;
                    return self.err("routes cannot be declared in browser code");
                }
                Stmt::Use(_, _, line, _) => {
                    self.line = *line;
                    return self.err("`use` must be at the top level");
                }
                Stmt::Mount(_, _, line) => {
                    self.line = *line;
                    return self.err("`mount` must be at the top level");
                }
                Stmt::Service(_, _, _, _, line, _) => {
                    self.line = *line;
                    return self.err("`service` must be at the top level");
                }
                Stmt::Type(td) => {
                    self.line = td.line;
                    return self.err("`type` must be at the top level");
                }
            }
        }
        Ok(())
    }

    /// `live(server_fn, ...args)`, if `e` is such a call: the function's
    /// name and the arguments.
    fn live_call<'e>(&mut self, e: &'e Expr) -> Result<Option<(String, &'e [Expr], u64)>, QuilloError> {
        let Expr::Call(callee, args, line) = e else { return Ok(None) };
        let Expr::Ident(n, _) = &**callee else { return Ok(None) };
        if n != "live" || self.ctxs.iter().any(|c| c.scopes.iter().any(|s| s.contains_key("live"))) {
            return Ok(None);
        }
        if !matches!(lookup(&self.it.globals, "live"), Some(Value::Builtin(&("live", _)))) {
            return Ok(None);
        }
        self.line = *line;
        let (every, args) = match args.first() {
            Some(o @ Expr::Map(_)) => match crate::builtins::live_every(o) {
                Ok(ms) => (ms, &args[1..]),
                Err(e) => return self.err(e),
            },
            _ => (0, &args[..]),
        };
        let fname = match args.first() {
            Some(Expr::Ident(f, _)) => match lookup(&self.it.globals, f) {
                Some(Value::Func(c)) if c.def.server => f.clone(),
                _ => return self.err(format!("`live` needs a server fn: `{}` is not one", f)),
            },
            _ => return self.err("`live` needs a server fn by name: state items = live(load_items, ...)"),
        };
        Ok(Some((fname.to_string(), &args[1..], every)))
    }

    /// Whether a function waits on the server (it calls a `server fn`, or a
    /// function that does). Compiles it in a scratch context to find out.
    fn lambda_is_async(&mut self, def: &FnDef) -> Result<bool, QuilloError> {
        let saved_counter = self.counter;
        let saved_defs = self.defs.len();
        let r = self.function_with(def, false).map(|(_, a)| a);
        self.counter = saved_counter.max(self.counter);
        let _ = saved_defs;
        r
    }

    /// The first wait whose answer `e`'s value carries, if any, `e` just compiled with `before`
    /// marks made: a wait in it, or a variable it reads that holds an answer. Read by what is
    /// written, not by what runs (FEEDBACK55.md, Q-800; branch feedback55).
    fn answer_in(&self, e: &Expr, before: usize) -> Option<usize> {
        let waited = self.ctxs.last()?.marks[before..].iter().find_map(|m| if let Mark::Wait(n) = m { Some(*n) } else { None });
        first_of(waited, self.answer_read(e, &[]))
    }

    /// The first wait whose answer a set of `e` carries: `e`'s, or the one deciding that the set is
    /// made at all, as in `if taken(q) { hint = "taken" } else { hint = "free" }` or after `if !r.ok
    /// { return }`: else the older answer decides. But a set that keeps a state in step with one
    /// folded in that same branch, before it, is made as the fold is, or the two part:
    /// infinite_feed's `heights = heights + more; tops = tops_of(heights)`, under `if page.ok`. A
    /// fold before the `if` is no such thing: there the answer decides what the set says.
    fn set_answer(&self, e: &Expr, before: usize) -> Option<usize> {
        let value = self.answer_in(e, before);
        let c = self.ctxs.last()?;
        let decided = first_of(c.answers.decided, c.answers.left);
        if value.is_some() || decided.is_none() {
            return value;
        }
        let here = &c.answers.folded[c.answers.folded_before.max(c.answers.folded_before_left)..];
        let mut follows = false;
        each_expr_in(e, &mut |x| follows |= self.state_of(x).is_some_and(|s| here.contains(&s)), false);
        if follows {
            None
        } else {
            decided
        }
    }

    /// The first wait whose answer a variable read in `e` holds; `own` are names of a function
    /// around it, its parameters, which hold none.
    fn answer_read(&self, e: &Expr, own: &[String]) -> Option<usize> {
        let mut from = None;
        each_expr_in(
            e,
            &mut |x| match x {
                Expr::Ident(n, _) if !own.iter().any(|o| o == n.as_str()) => from = first_of(from, self.answer_of(n)),
                Expr::Lambda(d) => {
                    let inner: Vec<String> = own.iter().cloned().chain(d.params.iter().map(|p| p.name.to_string())).collect();
                    from = first_of(from, self.answer_read(&d.body, &inner));
                }
                _ => {}
            },
            false,
        );
        from
    }

    /// The first wait whose answer the variable `name` holds here.
    fn answer_of(&self, name: &str) -> Option<usize> {
        let c = self.ctxs.last()?;
        let Some(Local::Var(js, _)) = self.ctxs.iter().rev().flat_map(|c| c.scopes.iter().rev()).find_map(|s| s.get(name)) else { return None };
        if let Some(&w) = c.answers.held.get(js) {
            return Some(w);
        }
        let last = self.ctxs.len() - 1;
        self.ctxs.iter().enumerate().find_map(|(i, x)| {
            let at = *x.answers.by_closure.get(js)?;
            c.marks[if i == last { at } else { 0 }..].iter().find_map(|m| if let Mark::Wait(n) = m { Some(*n) } else { None })
        })
    }

    /// A function has given the variable `name`, `js`, an answer: if it belongs to a function around
    /// this one, that one reads an answer there after it has waited (`let f = () => { r = lag() };
    /// f(); v = r`).
    fn closure_gave(&mut self, name: &str, js: &str) {
        let last = self.ctxs.len() - 1;
        let owner = self.ctxs[..last].iter().rposition(|c| c.scopes.iter().any(|s| matches!(s.get(name), Some(Local::Var(j, _)) if j == js)));
        if let Some(i) = owner {
            let at = self.ctxs[i].marks.len();
            self.ctxs[i].answers.by_closure.entry(js.to_string()).or_insert(at);
        }
    }

    /// `f` compiling what the answer of wait `from` decides.
    fn deciding<T>(&mut self, from: Option<usize>, f: impl FnOnce(&mut Self) -> T) -> T {
        let a = &mut self.ctx().answers;
        let saved = (a.decided, a.folded_before);
        a.decided = first_of(saved.0, from);
        if from.is_some() {
            a.folded_before = a.folded.len();
        }
        let r = f(self);
        let a = &mut self.ctx().answers;
        (a.decided, a.folded_before) = saved;
        r
    }

    /// What `from` decided may have left the function: all that comes after is decided by it.
    fn may_have_left(&mut self, from: Option<usize>, left: bool) {
        if left && from.is_some() {
            let a = &mut self.ctx().answers;
            a.left = first_of(a.left, from);
            a.folded_before_left = a.folded.len();
        }
    }

    /// Worked out in `body`, in the order written, the parts of the fold `name op e` other than
    /// the reads of `name` itself, if one of them waits: `n = n + a()? + b()` is `t1 = a()?`, `t2 =
    /// b()`, and only then `n + t1 + t2`. What it gives is the parts to forget once `e` is compiled.
    /// A shape where the parts cannot be told from the read stays as it is, and reads first.
    fn fold_parts(&mut self, op: AssignOp, e: &Expr, name: &str, body: &mut String) -> Result<Vec<*const Expr>, QuilloError> {
        let mut parts: Vec<&Expr> = Vec::new();
        if !self.ctx().is_async || !self.is_state(name) || !folds(op, e, name) {
            return Ok(Vec::new());
        }
        if matches!(op, AssignOp::Set) {
            self.parts_of_fold(e, name, &mut parts)?;
        } else {
            parts.push(e);
        }
        parts.retain(|p| !matches!(p, Expr::Lit(_)));
        let before = self.ctx().marks.len();
        let code = parts.iter().map(|p| self.expr(p)).collect::<Result<Vec<_>, _>>()?;
        if !self.ctx().marks[before..].iter().any(|m| matches!(m, Mark::Wait(_))) {
            return Ok(Vec::new());
        }
        let mut made = Vec::new();
        for (p, c) in parts.into_iter().zip(code) {
            let t = self.temp();
            let _ = writeln!(body, "{} = {};", t, c);
            self.hoisted.insert(p as *const Expr, t);
            made.push(p as *const Expr);
        }
        Ok(made)
    }

    /// The parts of `e`, a fold of `name`, in the order written, or none where it has another shape:
    /// a `+` or `-` chain headed by the state, a template or a spread (`{ ...s, k: v }`, `[...s, x]`)
    /// reading it, and `set` or `push` of it, called or piped.
    fn parts_of_fold<'e>(&mut self, e: &'e Expr, name: &str, out: &mut Vec<&'e Expr>) -> Result<(), QuilloError> {
        let is = |x: &Expr| matches!(x, Expr::Ident(n, _) if n == name);
        match e {
            Expr::Binary(BinOp::Add | BinOp::Sub, ..) => {
                let (mut head, mut rest) = (e, Vec::new());
                while let Expr::Binary(BinOp::Add | BinOp::Sub, a, b, _) = head {
                    rest.push(&**b);
                    head = a;
                }
                if is(head) {
                    out.extend(rest.into_iter().rev());
                }
            }
            Expr::Template(ts) => {
                let xs: Vec<&Expr> = ts.iter().filter_map(|p| if let TPart::Expr(x) = p { Some(x) } else { None }).collect();
                if xs.iter().any(|x| is(x)) {
                    out.extend(xs.into_iter().filter(|x| !is(x)));
                }
            }
            // As the parser writes `{ ...s, k: v }` and `[...s, x]`.
            Expr::Call(f, args, _) if matches!(&**f, Expr::Ident(n, _) if n == "__merge" || n == "__concat") => {
                if args.iter().any(|x| is(x)) {
                    out.extend(args.iter().filter(|x| !is(x)));
                }
            }
            Expr::Call(f, args, _) if args.first().is_some_and(|x| is(x)) && self.is_builtin(f, &["B.set", "B.push"])? => out.extend(args[1..].iter()),
            Expr::Pipe(head, f, _) if is(head) => {
                if let Expr::Call(f, args, _) = &**f {
                    if self.is_builtin(f, &["B.set", "B.push"])? {
                        out.extend(args.iter());
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether `f` names one of these builtins here.
    fn is_builtin(&mut self, f: &Expr, names: &[&str]) -> Result<bool, QuilloError> {
        let Expr::Ident(n, _) = f else { return Ok(false) };
        Ok(matches!(self.resolve(n)?, Resolved::Global(js, _) if names.contains(&js.as_str())))
    }

    /// `e` with its code in `out`, if it waits. Compiled again where it stands if not.
    fn wait_of(&mut self, e: &Expr, out: &mut Vec<(*const Expr, String)>) -> Result<(), QuilloError> {
        if matches!(e, Expr::Lit(_) | Expr::Ident(..) | Expr::Lambda(_)) {
            return Ok(());
        }
        let before = self.ctx().marks.len();
        let code = self.expr(e);
        if self.ctx().marks[before..].iter().any(|m| matches!(m, Mark::Wait(_))) {
            out.push((e as *const Expr, code?));
        }
        Ok(())
    }

    /// The waits in `el`'s holes, each a whole hole, which then shows a value worked out once: a
    /// hole is a function the page runs, and cannot wait (see `html`).
    fn waits_in_html(&mut self, el: &HtmlEl, out: &mut Vec<(*const Expr, String)>) -> Result<(), QuilloError> {
        for x in el.id.iter().chain(el.classes.iter()) {
            self.wait_of(x, out)?;
        }
        for (_, v) in &el.attrs {
            if let AttrVal::Expr(x) | AttrVal::Spread(x) = v {
                self.wait_of(x, out)?;
            }
        }
        for c in &el.children {
            match c {
                HtmlChild::El(e) => self.waits_in_html(e, out)?,
                HtmlChild::Expr(Expr::Html(e, _)) => self.waits_in_html(e, out)?,
                HtmlChild::Expr(x) => self.wait_of(x, out)?,
            }
        }
        Ok(())
    }

    /// The variable `js` holds the answer of wait `from`, or of an earlier one it held already.
    fn holds_answer(&mut self, js: &str, from: usize) {
        let held = self.ctx().answers.held.entry(js.to_string()).or_insert(from);
        *held = from.min(*held);
    }

    /// What `p` has just bound, in this scope, holds what `answer` says: a name bound again in its
    /// own scope (`let r = search(q); let r = 1`) no longer holds what it held.
    fn bound_answer(&mut self, p: &Pattern, answer: Option<usize>) {
        if answer.is_none() && self.ctx().answers.held.is_empty() {
            return;
        }
        let mut names = Vec::new();
        pattern_names(p, &mut names);
        for n in names {
            let Some(Local::Var(js, _)) = self.ctx().scopes.last().and_then(|s| s.get(&n)).cloned() else { continue };
            match answer {
                Some(from) => self.holds_answer(&js, from),
                None => {
                    self.ctx().answers.held.remove(&js);
                }
            }
        }
    }

    /// `{ ... }` in expression position.
    fn block_expr(&mut self, stmts: &[Stmt]) -> Result<String, QuilloError> {
        let inner = self.stmts(stmts)?;
        Ok(self.iife(&inner))
    }

    fn iife(&mut self, body: &str) -> String {
        // An async function always yields to whoever waits for it, and the page updates there:
        // a block is one only when something in it waits (FEEDBACK28.md, Q-415; branch
        // feedback27-35-fixes).
        if self.ctx().is_async && body.contains("await") {
            format!("({})", waited_arrow(body))
        } else {
            format!("(() => {{\n{}}})()", body)
        }
    }

    fn expr(&mut self, e: &Expr) -> Result<String, QuilloError> {
        if let Some(h) = self.hoisted.get(&(e as *const Expr)) {
            return Ok(h.clone());
        }
        Ok(match e {
            // A whole float made once, beside the markup's blocks: `if s > 1000000000.0` made an Fl
            // each time round a loop (found in review of FEEDBACK55.md's Q-775; branch feedback55).
            Expr::Lit(Lit::Float(f)) if f.is_finite() && f.fract() == 0.0 => {
                let made = format!(" = {};", float_js(*f));
                match self.blocks.iter().find(|b| b.starts_with("const $fl") && b.ends_with(&made)) {
                    Some(b) => b["const ".len()..b.find(" = ").unwrap()].to_string(),
                    None => self.block_name("$fl", &made),
                }
            }
            Expr::Lit(l) => lit_js(l),
            Expr::Template(parts) => {
                let mut out = Vec::new();
                for p in parts {
                    match p {
                        TPart::Lit(s) => out.push(js_str(s)),
                        TPart::Expr(x) => out.push(format!("W.display({})", self.expr(x)?)),
                    }
                }
                if out.is_empty() {
                    "\"\"".into()
                } else {
                    format!("({})", out.join(" + "))
                }
            }
            Expr::Ident(n, line) => {
                self.line = *line;
                match self.resolve(n)? {
                    Resolved::Local(js, _) | Resolved::SlotState(js) => js,
                    Resolved::State(js) | Resolved::Reactive(js) => format!("{}.v", js),
                    Resolved::Prop(n) => format!("$p.{}", n),
                    // Passed around, it could be called with any name.
                    Resolved::Global(js, _) if js == "B.js" || js == "B.js_new" => {
                        return self.err(format!("`{}` can only be called, with the name of what it calls written out", n));
                    }
                    // A builtin as a value: how many arguments it takes goes with it, for a call
                    // of it with more to say so, as on the server (FEEDBACK55.md, Q-786; branch
                    // feedback55).
                    Resolved::Global(js, _) => most_js(js.strip_prefix("B.").unwrap_or(""), js.clone()).unwrap_or(js),
                }
            }
            Expr::List(items) => {
                let mut out = Vec::new();
                for i in items {
                    out.push(self.expr(i)?);
                }
                format!("[{}]", out.join(", "))
            }
            Expr::Map(entries) => {
                let mut out = Vec::new();
                for (k, v) in entries {
                    // `"__proto__": v` would set the prototype; `["__proto__"]: v` is a key.
                    if k == "__proto__" {
                        out.push(format!("[{}]: {}", js_str(k), self.expr(v)?));
                    } else {
                        out.push(format!("{}: {}", js_str(k), self.expr(v)?));
                    }
                }
                kept_in_order(format!("{{{}}}", out.join(", ")), entries.iter().map(|(k, _)| k.as_str()))
            }
            Expr::Unary(op, x, line) => {
                self.line = *line;
                let v = self.expr(x)?;
                match op {
                    UnOp::Not => format!("!W.truthy({})", v),
                    UnOp::Neg => format!("W.neg({})", v),
                    // A component's `style` template the parser marked: trusted CSS, as on the
                    // server (FEEDBACK79.md, Q-1250, the user's decision; branch feedback72-81).
                    UnOp::Css => format!("W.csst({})", v),
                }
            }
            Expr::Binary(op @ (BinOp::Eq | BinOp::Ne), a, b, line) if self.state_of(a).is_some() || self.state_of(b).is_some() => {
                self.line = *line;
                // `x == state`: what reads it hears only when the state
                // becomes x or stops being it (see `is` in the runtime).
                let (s, other) = match self.state_of(a) {
                    Some(s) => {
                        let _ = self.resolve(match &**a { Expr::Ident(n, _) => n, _ => unreachable!() })?;
                        (s, self.expr(b)?)
                    }
                    None => {
                        let x = self.expr(a)?;
                        let _ = self.resolve(match &**b { Expr::Ident(n, _) => n, _ => unreachable!() })?;
                        (self.state_of(b).unwrap(), x)
                    }
                };
                format!("{}W.is({}, {})", if matches!(op, BinOp::Ne) { "!" } else { "" }, s, other)
            }
            Expr::Binary(op, a, b, line) => {
                self.line = *line;
                let before = self.ctx().marks.len();
                let x = self.expr(a)?;
                // `lag(k) == "a" && { v = "A" }`, the `if` it is (FEEDBACK55.md, Q-800; branch
                // feedback55).
                let from = if matches!(op, BinOp::And | BinOp::Or) { self.answer_in(a, before) } else { None };
                let y = self.deciding(from, |s| s.expr(b))?;
                self.may_have_left(from, from.is_some() && may_leave(b));
                match op {
                    BinOp::And => {
                        let t = self.temp();
                        format!("(W.truthy({t} = {x}) ? {y} : {t})")
                    }
                    BinOp::Or => {
                        let t = self.temp();
                        format!("(W.truthy({t} = {x}) ? {t} : {y})")
                    }
                    BinOp::Eq => format!("W.eq({}, {})", x, y),
                    BinOp::Ne => format!("!W.eq({}, {})", x, y),
                    BinOp::Add => format!("W.add({}, {})", x, y),
                    BinOp::Sub => format!("W.sub({}, {})", x, y),
                    BinOp::Mul => format!("W.mul({}, {})", x, y),
                    BinOp::Div => format!("W.div({}, {})", x, y),
                    BinOp::Mod => format!("W.mod({}, {})", x, y),
                    BinOp::Lt => format!("W.lt({}, {})", x, y),
                    BinOp::Le => format!("W.le({}, {})", x, y),
                    BinOp::Gt => format!("W.gt({}, {})", x, y),
                    BinOp::Ge => format!("W.ge({}, {})", x, y),
                    BinOp::Range => format!("W.range({}, {})", x, y),
                }
            }
            Expr::Coalesce(a, b) => {
                let t = self.temp();
                let before = self.ctx().marks.len();
                let x = self.guarded_left(a)?;
                let from = self.answer_in(a, before);
                let y = self.deciding(from, |s| s.expr(b))?;
                self.may_have_left(from, from.is_some() && may_leave(b));
                format!("((({t} = {x}) === null || {t} === undefined || {t} instanceof W.Err) ? {y} : {t})")
            }
            Expr::Pipe(lhs, rhs, line) => {
                self.line = *line;
                // `a / b | floor`, as `floor(a / b)`: in ints for two ints, however the function is
                // reached, as on the server (FEEDBACK55.md, Q-788; branch feedback55).
                if let Expr::Binary(BinOp::Div, a, b, _) = &**lhs {
                    match &**rhs {
                        Expr::Call(callee, args, l) if args.is_empty() => {
                            self.line = *l;
                            return self.call(callee, std::slice::from_ref(&**lhs), None);
                        }
                        Expr::Call(..) => {}
                        other => {
                            let f = self.callee_value(other)?;
                            self.follow_call(other, &f.0);
                            let (x, y) = (self.expr(a)?, self.expr(b)?);
                            let name = if let Expr::Ident(n, _) = other { n.to_string() } else { "this function".into() };
                            let call = match f.0.as_str() {
                                "B.floor" | "B.ceil" | "B.round" => format!("W.idiv({}, {}, {}, {})", js_str(&f.0[2..]), x, y, f.0),
                                _ => format!("W.divCall({}, {}, {}, 1)", f.0, x, y),
                            };
                            return self.finish_call(&name, f.1, call);
                        }
                    }
                }
                let v = self.expr(lhs)?;
                match &**rhs {
                    Expr::Call(callee, args, l) => {
                        self.line = *l;
                        self.call(callee, args, Some(v))?
                    }
                    // `x | save` is a call, and refused as `save(x)` is in a
                    // component's markup (FEEDBACK16.md, Q-127; branch feedback20-fixes).
                    // The `1` says a pipe made the call: a number piped into is told what `|` is
                    // (`notCallable`; FEEDBACK128.md, Q-2092; branch feedback123-130).
                    other => {
                        let f = self.callee_value(other)?;
                        // `x | show` follows what `show` reads, as `show(x)` does (found in review).
                        self.follow_call(other, &f.0);
                        self.finish_call(if let Expr::Ident(n, _) = other { n } else { "this function" }, f.1, format!("W.call({}, [{}], 1)", f.0, v))?
                    }
                }
            }
            Expr::Call(callee, args, line) => {
                self.line = *line;
                // `raw(t(key, vars))`: the values put in are escaped (as on the server).
                let is = |c: &mut Self, e: &Expr, name: &str| -> Result<bool, QuilloError> {
                    Ok(matches!(e, Expr::Ident(n, _) if n == name) && matches!(c.resolve(name)?, Resolved::Global(js, _) if js == format!("B.{}", name)))
                };
                match args.as_slice() {
                    [Expr::Call(inner, targs, _)] if is(self, callee, "raw")? && is(self, inner, "t")? => {
                        // Its key in the page's file as `t`'s is: the page showed the key once its
                        // components took over (FEEDBACK75.md, Q-1121; branch feedback75).
                        self.note_t_key(targs);
                        let vs = targs.iter().map(|a| self.expr(a)).collect::<Result<Vec<_>, _>>()?;
                        format!("B.t_html({})", vs.join(", "))
                    }
                    _ => self.call(callee, args, None)?,
                }
            }
            Expr::Field(obj, name, line) => {
                self.line = *line;
                // `Chart.defaults`: read from the library (branch js-libraries).
                if let Some(path) = self.lib_path(e)? {
                    self.js_name("js", Some(&Expr::Lit(Lit::Str(path.as_str().into()))))?;
                    // One of the browser's own: null where this browser has none (the runtime's
                    // `js_value`; FEEDBACK124.md, Q-2018; branch feedback123-130).
                    let bare = crate::check::dotted_js_name(e).is_some_and(|(root, _)| self.browser_root(root));
                    return Ok(format!("B.js_value({}{})", js_str(&path), if bare { ",1" } else { "" }));
                }
                let o = self.expr(obj)?;
                let (f, fb) = self.field_read(name);
                let read = format!("{}({}, {}, {})", f, o, js_str(name), fb);
                // `math.trunc` as a value, as a builtin's (Q-786).
                match o.strip_prefix("B.").filter(|m| crate::check::MODULES.contains(m)) {
                    Some(m) => most_js(&format!("{}.{}", m, name), read.clone()).unwrap_or(read),
                    None => read,
                }
            }
            Expr::Index(obj, idx, line) => {
                self.line = *line;
                format!("W.index({}, {})", self.expr(obj)?, self.expr(idx)?)
            }
            Expr::Try(x) => {
                let before = self.ctx().marks.len();
                let v = self.expr(x)?;
                let from = self.answer_in(x, before);
                self.may_have_left(from, true);
                format!("W.tryv({})", v)
            }
            Expr::If(c, a, b) => {
                let before = self.ctx().marks.len();
                let cv = self.expr(c)?;
                let from = self.answer_in(c, before);
                let (av, bv) = self.deciding(from, |s| {
                    let av = s.branch(a)?;
                    let bv = match b {
                        Some(b) => s.branch(b)?,
                        None => "null".into(),
                    };
                    Ok::<_, QuilloError>((av, bv))
                })?;
                self.may_have_left(from, from.is_some() && (may_leave(a) || b.as_deref().is_some_and(may_leave)));
                format!("(W.truthy({}) ? {} : {})", cv, av, bv)
            }
            Expr::Match(subj, arms, line) => {
                self.line = *line;
                let before = self.ctx().marks.len();
                let s = self.expr(subj)?;
                let mut answer = self.answer_in(subj, before);
                let mut body = format!("const $v = {};\nlet $b;\n", s);
                for arm in arms {
                    let pat = self.pattern(&arm.pat)?;
                    self.push_scope();
                    let mut names = Vec::new();
                    pattern_names(&arm.pat, &mut names);
                    let mut binds = String::new();
                    for n in &names {
                        let js = self.declare(n, None);
                        let _ = write!(binds, "const {} = $b[{}]; ", js, js_str(n));
                    }
                    self.bound_answer(&arm.pat, answer);
                    let before = self.ctx().marks.len();
                    let guard = match &arm.guard {
                        Some(g) => {
                            let v = self.expr(g)?;
                            answer = first_of(answer, self.answer_in(g, before));
                            Some(v)
                        }
                        None => None,
                    };
                    let b = self.deciding(answer, |s| s.expr(&arm.body));
                    self.pop_scope();
                    let b = b?;
                    self.may_have_left(answer, may_leave(&arm.body));
                    match guard {
                        Some(g) => {
                            let _ = writeln!(body, "if (($b = W.match({}, $v)) !== null) {{ {}if (W.truthy({})) return {}; }}", pat, binds, g, b);
                        }
                        None => {
                            let _ = writeln!(body, "if (($b = W.match({}, $v)) !== null) {{ {}return {}; }}", pat, binds, b);
                        }
                    }
                }
                body.push_str("W.noArm($v);\n");
                self.iife(&body)
            }
            Expr::For(pat, iter, body, line) => {
                self.line = *line;
                self.push_scope();
                let before = self.ctx().marks.len();
                let r = self.loop_head(pat, iter).and_then(|(head, pre, pat, elem)| {
                    let answer = self.answer_in(iter, before);
                    let binds = self.bind_pattern(pat, &elem, "for", Some("$at"))?;
                    self.bound_answer(pat, answer);
                    let b = self.deciding(answer, |s| s.expr(body))?;
                    self.may_have_left(answer, may_leave(body));
                    Ok((head, pre + &binds, b))
                });
                self.pop_scope();
                let (head, binds, b) = r?;
                // The item's place, counted only where a pattern can fail to match it (FEEDBACK108.md,
                // Q-1630; branch feedback107-109).
                let (count, step) = if binds.contains("$at") { ("let $at = -1;\n", "$at++; ") } else { ("", "") };
                let inner = format!("const $out = [];\n{}{} {{ {}{}$out.push({}); }}\nreturn $out;\n", count, head, step, binds, b);
                self.iife(&inner)
            }
            Expr::While(c, body, line) => {
                self.line = *line;
                let before = self.ctx().marks.len();
                let cv = self.expr(c)?;
                let from = self.answer_in(c, before);
                let b = self.deciding(from, |s| s.expr(body))?;
                self.may_have_left(from, may_leave(body));
                self.iife(&format!("while (W.truthy({})) {{ {}; }}\nreturn null;\n", cv, b))
            }
            Expr::Block(stmts) => self.block_expr(stmts)?,
            Expr::Lambda(def) => {
                let (code, _) = self.function(def)?;
                code
            }
            Expr::Reply(_, _, line) => {
                self.line = *line;
                // With the way out, as `quillo check` says it (FEEDBACK108.md, Q-1692; branch
                // feedback107-109).
                return self.reach_err(Why::Reply, "`reply` only works on the server".into(), *line);
            }
            Expr::Html(el, _) => self.html(el)?,
        })
    }

    /// The signal of the state `e` names, if it is a component's state.
    fn state_of(&self, e: &Expr) -> Option<String> {
        let Expr::Ident(n, _) = e else { return None };
        for ctx in self.ctxs.iter().rev() {
            for scope in ctx.scopes.iter().rev() {
                if let Some(l) = scope.get(n.as_str()) {
                    return if let Local::State(js) = l { Some(js.clone()) } else { None };
                }
            }
        }
        None
    }

    /// The head of a loop over `iter` (in the loop's scope), what its body
    /// starts with, the pattern each item is matched with, and the item's
    /// JS. `enumerate(xs)` and `range(a, b)` (or `a..b`) are looped over by
    /// number, without making the list.
    fn loop_head<'p>(&mut self, pat: &'p Pattern, iter: &Expr) -> Result<(String, String, &'p Pattern, String), QuilloError> {
        let builtin = |c: &mut Self, callee: &Expr, name: &str| -> Result<bool, QuilloError> {
            Ok(matches!(callee, Expr::Ident(n, _) if n == name) && matches!(c.resolve(name)?, Resolved::Global(js, _) if js == format!("B.{}", name)))
        };
        let plain = |c: &mut Self| -> Result<(String, String, &'p Pattern, String), QuilloError> {
            let l = c.expr(iter)?;
            Ok((format!("for (const $x of W.iter({}))", l), String::new(), pat, "$x".into()))
        };
        match iter {
            Expr::Call(callee, args, _) if args.len() == 1 && builtin(self, callee, "enumerate")? => {
                let Pattern::List(ps, None) = pat else { return plain(self) };
                let [i, x] = ps.as_slice() else { return plain(self) };
                let mut names = Vec::new();
                if simple_pattern(i, "$k", &mut names).map_or(true, |c| !c.is_empty()) {
                    return plain(self);
                }
                let l = self.expr(&args[0])?;
                let mut pre = String::new();
                for (n, at) in names {
                    let js = self.declare(&n, None);
                    let _ = write!(pre, "const {} = {}; ", js, at);
                }
                let _ = write!(pre, "const $x = $l[$k]; ");
                Ok((format!("const $l = W.enumlist({});\nfor (let $k = 0; $k < $l.length; $k++)", l), pre, x, "$x".into()))
            }
            Expr::Call(callee, args, _) if args.len() == 3 && builtin(self, callee, "range")? => {
                let (a, b, c) = (self.expr(&args[0])?, self.expr(&args[1])?, self.expr(&args[2])?);
                Ok((format!("const $r = W.stepped({}, {}, {});\nfor (let $x = $r[0]; $r[2] > 0 ? $x < $r[1] : $x > $r[1]; $x += $r[2])", a, b, c), String::new(), pat, "$x".into()))
            }
            Expr::Call(callee, args, _) if (args.len() == 1 || args.len() == 2) && builtin(self, callee, "range")? => {
                let a = self.expr(&args[0])?;
                let b = if args.len() == 2 { self.expr(&args[1])? } else { "undefined".into() };
                Ok((format!("const $r = W.span({}, {}, false);\nfor (let $x = $r[0]; $x < $r[1]; $x++)", a, b), String::new(), pat, "$x".into()))
            }
            Expr::Binary(BinOp::Range, a, b, _) => {
                let a = self.expr(a)?;
                let b = self.expr(b)?;
                Ok((format!("const $r = W.span({}, {}, true);\nfor (let $x = $r[0]; $x < $r[1]; $x++)", a, b), String::new(), pat, "$x".into()))
            }
            _ => plain(self),
        }
    }

    /// `W.nomatch(...)`, the browser's failure of a `let` or `for` pattern `p` on what `v` holds,
    /// with the pattern as written and its outer form, as the server says it; `at` the item's place
    /// in a loop (FEEDBACK108.md, Q-1630; branch feedback107-109).
    fn nomatch_js(word: &str, p: &Pattern, v: &str, at: Option<&str>) -> String {
        let form = match p {
            Pattern::List(ps, rest) => {
                format!("{{ l: {}, r: {} }}", ps.len(), u8::from(rest.is_some()))
            }
            Pattern::Record(fs) => {
                let names: Vec<String> = fs
                    .iter()
                    .filter(|f| f.default.is_none() && f.path.len() == 1 && !f.pat.is_type_test())
                    .map(|f| js_str(&f.path[0]))
                    .collect();
                format!("{{ m: [{}] }}", names.join(", "))
            }
            _ => "null".into(),
        };
        let at = at.map_or(String::new(), |a| format!(", {}", a));
        format!(
            "W.nomatch({}, {}, {}, {}{})",
            js_str(word),
            js_str(&crate::ast::pattern_written(p)),
            form,
            v,
            at
        )
    }

    /// Binds `p`'s names to what `v` (a JS variable) holds, failing with `W.nomatch` (`word` is
    /// `let` or `for`, `at` the loop's item place) when it does not match.
    fn bind_pattern(
        &mut self,
        p: &Pattern,
        v: &str,
        word: &str,
        at: Option<&str>,
    ) -> Result<String, QuilloError> {
        let mut names = Vec::new();
        let mut out = String::new();
        if let Some(cond) = simple_pattern(p, v, &mut names) {
            if !cond.is_empty() {
                let _ = write!(
                    out,
                    "if (!({})) {}; ",
                    cond,
                    Self::nomatch_js(word, p, v, at)
                );
            }
            for (n, at) in names {
                let js = self.declare(&n, None);
                let _ = write!(out, "const {} = {}; ", js, at);
            }
            return Ok(out);
        }
        let pj = self.pattern(p)?;
        let _ = write!(
            out,
            "const $b = W.match({}, {}); if ($b === null) {}; ",
            pj,
            v,
            Self::nomatch_js(word, p, v, at)
        );
        let mut all = Vec::new();
        pattern_names(p, &mut all);
        for n in all {
            let js = self.declare(&n, None);
            let _ = write!(out, "const {} = $b[{}]; ", js, js_str(&n));
        }
        Ok(out)
    }

    /// A branch of `if`: blocks become IIFEs, other expressions stay inline.
    fn branch(&mut self, e: &Expr) -> Result<String, QuilloError> {
        self.expr(e)
    }

    fn await_if(&mut self, is_async: bool, call: String) -> String {
        if !is_async {
            return call;
        }
        if self.ctx().component.is_some() {
            // Reported by `call`, which knows the name.
            return call;
        }
        let c = self.ctx();
        c.needs_async = true;
        if c.is_async {
            // The claims on what is set after this wait, taken before it (see `claimed`).
            let n = c.marks.len();
            c.marks.push(Mark::Wait(n));
            // The run is given back as it waits, and taken up again after: see `W.run`.
            format!("({}W.on($run, await W.off($run, {})))", wait_mark(n), call)
        } else {
            call
        }
    }

    /// How `x.name` is read: the runtime's function, and what it falls back on.
    fn field_read(&mut self, name: &str) -> (&'static str, String) {
        let mut fb = self.fallback(name);
        // `x.js` is no call of `js` with the name x holds.
        if fb == "B.js" || fb == "B.js_new" {
            fb = "null".into();
        }
        // Read only if the field is missing: a `let n` beside `x.n` must not
        // make this depend on `n` (FEEDBACK25.md, Q-310; branch feedback26-fixes).
        if fb.ends_with(".v") || fb.starts_with("$p.") {
            fb = format!("new W.Later(() => {})", fb);
        }
        // Names Object.prototype has need the careful check for a
        // map's own key; any other is read directly when present.
        const PROTO: &[&str] = &[
            "constructor", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable", "toLocaleString", "toString",
            "valueOf", "__proto__", "__defineGetter__", "__defineSetter__", "__lookupGetter__", "__lookupSetter__",
        ];
        (if PROTO.contains(&name) { "W.field" } else { "W.fieldp" }, fb)
    }

    /// The left of `??`, a stop anywhere in it guarded against, as on the server (FEEDBACK25.md,
    /// Q-318; branch feedback26-fixes). A name or a literal cannot stop. A field or an index read
    /// through `W.tryq`, with no function made each time, what they read guarded the same way:
    /// they were left unguarded, and `v("abc").foo ?? "none"` stopped (FEEDBACK55.md, Q-782;
    /// branch feedback55). Something that cannot wait stays without a wait, or a handler would
    /// lose its place.
    fn guarded_left(&mut self, e: &Expr) -> Result<String, QuilloError> {
        match e {
            Expr::Ident(..) | Expr::Lit(_) => self.expr(e),
            Expr::Field(obj, name, line) if self.lib_path(e)?.is_none() => {
                self.line = *line;
                let o = self.guarded_left(obj)?;
                let (f, fb) = self.field_read(name);
                Ok(format!("W.tryq({}, {}, {}, {})", f, o, js_str(name), fb))
            }
            Expr::Index(obj, idx, line) => {
                self.line = *line;
                let o = self.guarded_left(obj)?;
                let i = self.guarded_left(idx)?;
                Ok(format!("W.tryq(W.index, {}, {})", o, i))
            }
            _ => {
                let x = self.expr(e)?;
                let body = format!("try {{ return {x}; }} catch (e) {{ return W.guarded(e); }}");
                Ok(if x.contains("await ") { self.iife(&body) } else { format!("(() => {{ {body} }})()") })
            }
        }
    }

    /// What `name` means as a function for `x.name` and `x.name()`, or "null".
    fn fallback(&mut self, name: &str) -> String {
        // A local `fn` written below, from inside another (FEEDBACK132.md, Q-2172; branch
        // feedback132).
        if self.later != 0 {
            if let Some((_, js, _)) = self.later_use(name) {
                return js;
            }
        }
        for ctx in self.ctxs.iter().rev() {
            for scope in ctx.scopes.iter().rev() {
                match scope.get(name) {
                    Some(Local::Var(js, _)) => return js.clone(),
                    Some(Local::SlotState(js)) => return js.clone(),
                    Some(Local::State(js) | Local::Reactive(js)) => return format!("{}.v", js),
                    Some(Local::Prop(n)) => return format!("$p.{}", n),
                    Some(Local::Later(..)) | None => {}
                }
            }
        }
        match lookup(&self.it.globals, name) {
            Some(Value::Builtin(&(b, _))) if CLIENT_BUILTINS.contains(&b) => format!("B.{}", b),
            Some(Value::Func(f)) if !f.def.component => {
                let line = self.line;
                match self.global(name, line) {
                    Ok((js, _)) => js,
                    Err(_) => "null".into(),
                }
            }
            _ => "null".into(),
        }
    }

    /// The function value an expression names, and whether calling it waits.
    /// The function `e` names, whether it waits, and whether that is known: a function of the
    /// component's or of the program's is compiled here, so it is; a prop or a value is not.
    fn callee_value(&mut self, e: &Expr) -> Result<(String, bool, bool), QuilloError> {
        if let Expr::Ident(n, line) = e {
            self.line = *line;
            return Ok(match self.resolve(n)? {
                Resolved::Local(js, f) => (js, f.unwrap_or(false), f.is_some()),
                Resolved::SlotState(js) => (js, false, false),
                Resolved::State(js) | Resolved::Reactive(js) => (format!("{}.v", js), false, false),
                Resolved::Prop(n) => (format!("$p.{}", n), false, false),
                Resolved::Global(js, a) => {
                    let known = js.starts_with("G[");
                    // Called by another name in this file (`use two as one`): by that name, its
                    // arity said as `quillo check` says it (FEEDBACK108.md, Q-1633's second review;
                    // branch feedback107-109).
                    let js = match self.alias_of(n) {
                        Some(alias) if js == format!("G[{}]", js_str(n)) => self.alias_fn(&alias, n, &js),
                        _ => js,
                    };
                    (js, a, known)
                }
            });
        }
        Ok((self.expr(e)?, false, false))
    }

    /// The name the file being compiled gives the program's function `n`, where it gives another
    /// (`use two as one`).
    fn alias_of(&self, n: &str) -> Option<String> {
        let file = self.file.as_deref()?;
        let renames = self.it.links.renames(&crate::modules::key(Path::new(file)))?;
        // A real `as`: not a private name's inner one (`mentions__pv…`), which is no other name
        // (FEEDBACK108.md, Q-1633's third review; branch feedback107-109).
        let alias = renames.iter().find(|(a, to)| to.as_str() == n && crate::privacy::demangle(to) != a.as_str()).map(|(a, _)| a.clone())?;
        matches!(lookup(&self.it.globals, n), Some(Value::Func(f)) if !f.def.server && !f.def.component).then_some(alias)
    }

    /// `n` called as `alias`: a function that checks its arguments by that name, with the
    /// signature under it, then calls `n` (`js`), made once.
    fn alias_fn(&mut self, alias: &str, n: &str, js: &str) -> String {
        let key = format!("{} as {}", alias, n);
        let at = format!("G[{}]", js_str(&key));
        if self.globals.contains_key(&key) {
            return at;
        }
        let Some(Value::Func(f)) = lookup(&self.it.globals, n) else { return js.to_string() };
        let def = f.def.clone();
        let sig = self.sig_as(&def, Some(alias));
        let (name, sig_js) = (js_str(alias), js_str(&sig));
        let mut checks = format!("if ($a.length > {0}) W.arity($a.length, {0}, {1}, {2}); ", def.params.len(), name, sig_js);
        for (i, p) in def.params.iter().enumerate() {
            if p.default.is_none() {
                let _ = write!(checks, "if ($a[{}] === undefined) W.missing({}, {}, {}); ", i, js_str(&p.name), name, sig_js);
            }
            // Its types by that name too (Q-1633's third review); one left out takes its default.
            if let Some(ty) = &p.ty {
                if self.need_types_in(ty).is_ok() {
                    let _ = write!(checks, "if ($a[{}] !== undefined) W.argty($a[{}], {}, {}, {}); ", i, i, ty_js(&Some(ty.clone())), js_str(&p.name), name);
                }
            }
        }
        let params: Vec<String> = def.params.iter().map(|p| js_str(&p.name)).collect();
        self.defs.push(format!("{} = W.meta(function (...$a) {{ {}return {}(...$a); }}, {}, [{}], {});", at, checks, js, name, params.join(", "), sig_js));
        self.globals.insert(key, (at.clone(), false));
        at
    }

    /// The component's own functions, the program's and url() may read what changes: what calls
    /// them follows it. `f` is what `callee` was made into (`callee_value`).
    fn follow_call(&mut self, callee: &Expr, f: &str) {
        if matches!(callee, Expr::Ident(..)) && (self.last_here || f.starts_with("G[") || f == "B.url") {
            self.reactive = true;
            if let Some(log) = &mut self.read_log {
                log.push("*".into());
            }
        }
    }

    /// A translation's key the bundle's code asks for, from `t(key, ...)`'s arguments, for the file
    /// of the page's keys (`t_keys`): a key not written out (a template's rest, a variable) takes
    /// the whole locale.
    fn note_t_key(&mut self, args: &[Expr]) {
        let key = match args.first() {
            Some(Expr::Lit(Lit::Str(k))) => Some(k.to_string()),
            Some(Expr::Template(parts)) => match parts.first() {
                Some(TPart::Lit(start)) if !start.is_empty() => Some(format!("{}*", start)),
                _ => None,
            },
            _ => None,
        };
        match (key, self.t_keys.as_mut()) {
            (Some(k), Some(keys)) => keys.push(k),
            (None, _) => self.t_keys = None,
            _ => {}
        }
    }

    fn call(&mut self, callee: &Expr, args: &[Expr], pre: Option<String>) -> Result<String, QuilloError> {
        if matches!(callee, Expr::Ident(n, _) if (n == "t" || n == "t_html") && lookup(&self.it.globals, n).is_some_and(|v| matches!(v, Value::Builtin(..)))) {
            self.note_t_key(args);
        }
        if let Some(path) = self.lib_path(callee)? {
            return self.lib_call(&path, args, pre);
        }
        let mut argv: Vec<String> = pre.into_iter().collect();
        // `(a / b).floor()`: the quotient's method, in ints for two ints (Q-788).
        if let (Expr::Field(obj, name, _), [], true) = (callee, args, argv.is_empty()) {
            if let Expr::Binary(BinOp::Div, a, b, _) = &**obj {
                let fb = self.fallback(name);
                if !fb.starts_with("B.") || matches!(fb.as_str(), "B.floor" | "B.ceil" | "B.round") {
                    let (x, y) = (self.expr(a)?, self.expr(b)?);
                    return Ok(format!("W.divMethod({}, {}, {}, {})", x, y, js_str(name), fb));
                }
            }
        }
        if let Expr::Field(obj, name, _) = callee {
            // `str.upper("a")`, `int.parse("5")`, `list.len([1])`: a type's name used as a module's,
            // said as `quillo check` and the server say it. `str.` fails where it runs, as on the
            // server; `list.`, unknown here, where it is compiled, as before (FEEDBACK108.md, Q-1626;
            // branch feedback107-109).
            if let Expr::Ident(m, _) = &**obj {
                if crate::check::type_as_module(m, name, &[], false).is_some() && !self.is_local(m) {
                    let found = lookup(&self.it.globals, name).filter(|f| matches!(f, Value::Func(_) | Value::Builtin(..)));
                    let builtin = matches!(found, Some(Value::Builtin(..)));
                    match lookup(&self.it.globals, m) {
                        Some(Value::Builtin(&(b, _))) if b == m.as_str() && found.is_some() => {
                            let msg = crate::check::type_as_module(m, name, args, builtin).unwrap_or_default();
                            return Ok(format!("W.fail({})", js_str(&msg)));
                        }
                        None => return self.err(crate::check::type_as_module(m, name, args, builtin).unwrap_or_default()),
                        _ => {}
                    }
                }
            }
            let saved = std::mem::replace(&mut self.keep_promise, matches!(name.as_str(), "then" | "catch" | "finally"));
            let recv = self.expr(obj);
            self.keep_promise = saved;
            let recv = recv?;
            let mut fb = self.fallback(name);
            if fb == "B.js" || fb == "B.js_new" {
                return self.err(format!("`{}` needs the name of what it calls written out, like {}(\"Chart\", ...)", name, name));
            }
            // `math.floor(a / b)` of two ints, in ints, as on the server (FEEDBACK55.md, Q-788;
            // branch feedback55).
            if let ("B.math", true, [Expr::Binary(BinOp::Div, a, b, _)]) = (recv.as_str(), argv.is_empty(), args) {
                if matches!(name.as_str(), "floor" | "ceil" | "trunc") {
                    let (x, y) = (self.expr(a)?, self.expr(b)?);
                    return Ok(format!("W.idiv({}, {}, {}, B.math.{})", js_str(&format!("math.{}", name)), x, y, name));
                }
            }
            // `m.floor(a / b)` with `m` a map in a variable, which may hold `floor` (the `math`
            // module): in ints for two ints, as on the server (Q-788; found in review).
            let mut div_parts = None;
            if let (false, true, [Expr::Binary(BinOp::Div, a, b, _)]) = (recv.starts_with("B."), argv.is_empty(), args) {
                div_parts = Some((self.expr(a)?, self.expr(b)?));
            } else {
                for a in args {
                    argv.push(self.expr(a)?);
                }
            }
            // More arguments than the builtin takes: said where it is called, as the server says it
            // (FEEDBACK55.md, Q-786; branch feedback55). A module's function by its whole name; a
            // value's method falls back on the builtin only if the value has none of its own.
            if let Some(m) = recv.strip_prefix("B.").filter(|m| crate::check::MODULES.contains(m)) {
                if let Some(msg) = too_many(&format!("{}.{}", m, name), argv.len()) {
                    return Ok(format!("W.fail({}, {})", js_str(&msg), argv.join(", ")));
                }
            } else if let Some(msg) = fb.strip_prefix("B.").and_then(|b| too_many(b, argv.len() + 1 + div_parts.is_some() as usize)) {
                fb = format!("() => W.fail({})", js_str(&msg));
            }
            if recv == "B.http" {
                return self.http_call(name, argv);
            }
            if recv == "B.notification" {
                return self.notification_call(name, argv);
            }
            // A module's function (`date.valid`, `re.replace`) gives no Promise and is never the
            // component's own: nothing waits (FEEDBACK28.md, Q-415 and Q-417; branch
            // feedback27-35-fixes).
            let module = recv.starts_with("B.") && !recv.starts_with("B.js_value");
            let waits_here = self.ctx().waits_js || self.ctx().state_init;
            // The component's own function of that name is only what a value without the method
            // falls back to: outside code that waits it is not waited for, so a function given to
            // the page, a Promise's executor, stays one that can throw (Q-420). But for a value
            // that surely has none, where `5.load()` is `load(5)` and no other: it was not waited
            // for, so the state it set never came (FEEDBACK132.md, Q-2174, decided 2026-12-18;
            // branch feedback132).
            let own = !module && (waits_here || self.ctx().component.is_some() || (!fb.starts_with("B.") && fb != "null" && self.plain(obj)));
            let is_async = own && self.is_async_name(name);
            let call = match &div_parts {
                Some((x, y)) => format!("W.mcallDiv({}, {}, {}, {}, {})", recv, js_str(name), fb, x, y),
                None => format!("W.mcall({}, {}, {}, [{}])", recv, js_str(name), fb, argv.join(", ")),
            };
            if module {
                return self.finish_call(name, false, call);
            }
            // One rule for what waits: a call of the page's that gives a Promise, as
            // `img.decode()` and `audio.play()` do, is waited for where code can wait, as
            // `js(...)` is; `.then`, `.catch` and `.finally` keep it (FEEDBACK28.md, Q-336;
            // branch feedback29-fixes).
            if !is_async && !self.keep_promise && !matches!(name.as_str(), "then" | "catch" | "finally") && (self.ctx().waits_js || self.ctx().state_init) {
                return self.finish_wait(name, call);
            }
            return self.finish_call(name, is_async, call);
        }
        if let Some(name) = public_env(callee, args).filter(|_| !self.is_local("env")) {
            // Written into the bundle as it is now: the name says it is for
            // everyone to see.
            // Noted, for `quillo build` to key its cache by what it wrote (FEEDBACK107.md, Q-1584;
            // branch feedback107-109).
            PUBLIC_READ.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(name.to_string());
            return Ok(match std::env::var(name) {
                Ok(v) => js_str(&v),
                Err(_) => match args.get(1) {
                    Some(d) => self.expr(d)?,
                    None => "null".into(),
                },
            });
        }
        // `waiting(grid)`: whether the live state `grid` waits for the answer
        // to new arguments (or its first, in the browser): read from its
        // signal, and followed (FEEDBACK13.md, Q-091; branch feedback13-fixes).
        if let (Expr::Ident(n, _), [Expr::Ident(var, _)]) = (callee, args) {
            if n == "waiting" && argv.is_empty() && matches!(self.resolve(n)?, Resolved::Global(js, _) if js == "B.waiting") {
                if let Resolved::State(js) = self.resolve(var)? {
                    self.reactive = true;
                    if let Some(log) = &mut self.read_log {
                        log.push("*".into());
                    }
                    return Ok(format!("W.waiting({})", js));
                }
                return self.err(format!("`waiting` takes a component's live state by its name (`state {} = live(...)`)", var));
            }
        }
        // The parser's `__css_value` is the builtin's whatever the program names so, as the server
        // has it by its name (`Interp::eval`): a program's own `fn __css_value(x) = x` let a value
        // through unescaped here, now into trusted CSS (FEEDBACK79.md, Q-1250; branch
        // feedback72-81).
        if let (Expr::Ident(n, _), [a], true) = (callee, args, argv.is_empty()) {
            if n == "__css_value" {
                return Ok(format!("B.__css_value({})", self.expr(a)?));
            }
        }
        let (f, is_async, known) = self.callee_value(callee)?;
        // What it reads is followed whichever way the call is made below (found in review: the
        // `divCall` way left it out, and a component's `show(7 / 2)` kept its first unit).
        self.follow_call(callee, &f);
        // `floor(a / b)`, `ceil` and `round` of it, of two ints, in ints, as on the server
        // (FEEDBACK55.md, Q-788; branch feedback55).
        if let (true, [Expr::Binary(BinOp::Div, a, b, _)]) = (argv.is_empty(), args) {
            if matches!(f.as_str(), "B.floor" | "B.ceil" | "B.round") {
                let (x, y) = (self.expr(a)?, self.expr(b)?);
                return Ok(format!("W.idiv({}, {}, {}, {})", js_str(&f[2..]), x, y, f));
            }
            // Any callee that may hold one (`let fl = floor`, `[ceil][0]`): asked as it runs; not
            // another builtin, nor a function of the program's own (found in review).
            let own_fn = matches!(callee, Expr::Ident(n, _) if matches!(lookup(&self.it.globals, n), Some(Value::Func(_))) && f.starts_with("G["));
            if !f.starts_with("B.") && !own_fn {
                let (x, y) = (self.expr(a)?, self.expr(b)?);
                let name = if let Expr::Ident(n, _) = callee { n.to_string() } else { "this function".into() };
                return self.finish_call(&name, is_async, format!("W.divCall({}, {}, {})", f, x, y));
            }
        }
        // What `js` is given, kept for the question below of whether it may give a Promise.
        let mut js_path = None;
        if f == "B.js" || f == "B.js_new" {
            if !argv.is_empty() && args.is_empty() {
                return self.err(format!("`{}` needs the name of what it calls written out, like {}(\"Chart\", ...)", &f[2..], &f[2..]));
            }
            let path = self.resolve_js_target(&f[2..], args.first())?;
            js_path = Some(path.clone());
            let mut reordered = Vec::with_capacity(1 + argv.len() + args.len().saturating_sub(1));
            reordered.push(js_str(&path));
            reordered.extend(argv);
            for a in args.iter().skip(1) {
                reordered.push(self.expr(a)?);
            }
            argv = reordered;
        } else {
            for a in args {
                argv.push(self.expr(a)?);
            }
        }
        let name = match callee {
            Expr::Ident(n, _) => n.clone(),
            _ => "this function".into(),
        };
        // More arguments than the builtin takes (Q-786): the arguments are worked out, then the
        // call refused, as on the server. `ask` with a third is told of `about`, a tool's question
        // (`check::too_many_args`; FEEDBACK56.md, the user's decision 2026-11-09; branch
        // feedback56).
        if let Some(msg) = f.strip_prefix("B.").and_then(|b| too_many(b, argv.len())) {
            return Ok(format!("W.fail({}, {})", js_str(&msg), argv.join(", ")));
        }
        // A timer or a stream started in a component's code, its handlers and callbacks too, is the
        // component's, given after the arguments it takes: a parent's handler that a child calls
        // and closes (a modal's Save, a row's remove) kept its timer to the child, and lost it with
        // the child (FEEDBACK61.md, Q-901's second review; branch feedback61).
        if matches!(f.as_str(), "B.run_after" | "B.every" | "B.listen") && self.ctxs.iter().any(|c| c.component.is_some() && !c.view) {
            let most = crate::check::most_args(&f[2..]).unwrap_or(argv.len());
            while argv.len() < most {
                argv.push("undefined".into());
            }
            argv.push("$i".into());
        }
        let call = if f.starts_with("B.") || f.starts_with("G[") {
            format!("{}({})", f, argv.join(", "))
        } else {
            format!("W.call({}, [{}])", f, argv.join(", "))
        };
        // css`...` as the parser writes it, the builtin's: trusted CSS, as on the server
        // (`parser::css_tag_arg`; FEEDBACK79.md, Q-1250, the user's decision; branch
        // feedback72-81).
        if f == "B.css" && argv.len() == 1 && matches!(args, [a] if crate::parser::css_tag_arg(a)) {
            return Ok(format!("W.csst({})", call));
        }
        // A Promise from the page's function is waited for where code can
        // wait (an event handler, @mount, a state's initializer), as a
        // `server fn` is: its rejection an error value (FEEDBACK6.md, Q-057;
        // branch feedback6-fixes). Elsewhere, and before `.then`, it stays a
        // Promise.
        // What `js_new` makes is kept as it is, a Promise too, to be waited for where it is
        // used (FEEDBACK28.md, Q-336; branch feedback29-fixes).
        if (f == "B.js" || f == "B.page_updated") && !self.keep_promise && (self.ctx().waits_js || self.ctx().state_init) {
            if !js_path.as_deref().is_some_and(|p| self.js_gives_no_promise(p)) {
                return self.finish_wait(&name, call);
            }
        }
        // A function given as a prop may wait, or not: its Promise is waited for as a
        // `server fn`'s is (FEEDBACK28.md, Q-335; branch feedback29-fixes).
        // Not one compiled here, known to give no Promise (Q-416).
        if !is_async && !known && !self.keep_promise && self.ctx().waits_js && !f.starts_with("B.") {
            return self.finish_wait(&name, call);
        }
        self.finish_call(&name, is_async, call)
    }

    /// `call`, waited for only if it gave a Promise. A plain read does not wait, or
    /// what follows it, `e.preventDefault()` say, would run too late (FEEDBACK28.md,
    /// Q-340; branch feedback29-fixes).
    fn finish_wait(&mut self, name: &str, call: String) -> Result<String, QuilloError> {
        if self.ctx().component.is_some() {
            return self.finish_call(name, true, call);
        }
        let t = self.temp();
        let waited = self.await_if(true, format!("W.settle({})", t));
        Ok(format!("(W.waits({t} = {call}) ? {waited} : {t})"))
    }

    /// `Chart`, `L.map`, `Chart.new`: a name a browser library gives, and the
    /// fields after it, as the dotted path on the page; none for anything else
    /// (branch js-libraries).
    fn lib_path(&mut self, e: &Expr) -> Result<Option<String>, QuilloError> {
        match e {
            Expr::Ident(n, _) => {
                // One of the browser's own (`document`, `URL`), where nothing of the program's
                // or of Quillo's has the name: its own name is its path on the page
                // (FEEDBACK124.md, Q-2011 and Q-2013; branch feedback123-130).
                if self.browser_root(n) {
                    return Ok(Some(n.to_string()));
                }
                if !self.it.js_libs.contains_key(n.as_str()) {
                    return Ok(None);
                }
                Ok(match self.resolve(n)? {
                    Resolved::Global(js, _) if js.starts_with("B.js_value(") => self.it.js_libs.get(n.as_str()).map(|l| l.global.clone()),
                    _ => None,
                })
            }
            Expr::Field(obj, name, _) => Ok(self.lib_path(obj)?.map(|p| format!("{}.{}", p, name))),
            _ => Ok(None),
        }
    }

    /// `Chart.new(el, config)` is `js_new("Chart", el, config)`, and `L.map(el)`
    /// is `js("L.map", el)`: the same checks, written as JavaScript reads
    /// (branch js-libraries).
    fn lib_call(&mut self, path: &str, args: &[Expr], pre: Option<String>) -> Result<String, QuilloError> {
        let (f, path) = match path.strip_suffix(".new") {
            Some(p) => ("js_new", p),
            None => ("js", path),
        };
        // `Event("x")`: one of the browser's classes, made with `.new`, as the check says
        // (FEEDBACK124.md, Q-2011; branch feedback123-130).
        if f == "js" && path.starts_with(|c: char| c.is_ascii_uppercase()) && !path.contains('.') && crate::check::browser_root(path) && !self.it.js_libs.contains_key(path) {
            return self.err(crate::check::browser_class_called(path));
        }
        self.js_name(f, Some(&Expr::Lit(Lit::Str(path.into()))))?;
        let mut argv = vec![js_str(path)];
        argv.extend(pre);
        for a in args {
            argv.push(self.expr(a)?);
        }
        let call = format!("B.{}({})", f, argv.join(", "));
        // Its Promise is waited for where code can wait, as `js(...)`'s is; what `new`
        // makes is kept.
        if f == "js" && !self.keep_promise && (self.ctx().waits_js || self.ctx().state_init) && !self.js_gives_no_promise(path) {
            return self.finish_wait(path, call);
        }
        self.finish_call(path, false, call)
    }

    /// Whether `js(path, ...)` surely gives no Promise: one of the browser's own that the table
    /// says gives text, a number, nothing or one of its interfaces (`localStorage.getItem(k)`).
    /// Such a call is not asked whether it gave one: the test and its `await` made each call
    /// in a loop a function of its own, waited for (FEEDBACK124.md, Q-2017; branch
    /// feedback123-130). A library's name and a module's are the program's, which the table
    /// does not know: by the program's name for it and by the name its script has on the page
    /// (`use performance as perf`).
    fn js_gives_no_promise(&self, path: &str) -> bool {
        let root = path.split('.').next().unwrap_or(path);
        !self.it.js_libs.iter().any(|(name, lib)| name == root || lib.global == root) && crate::check::js_gives_no_promise(path)
    }

    /// `http.get(...)` and the rest, which the browser makes once the page
    /// has arrived: in handlers and the functions they call, not while the
    /// server renders (see src/fetch.rs).
    fn http_call(&mut self, name: &str, argv: Vec<String>) -> Result<String, QuilloError> {
        if !matches!(name, "get" | "delete" | "post" | "put" | "patch" | "request") {
            return self.err(match name {
                "stream" => "`http.stream` is the server's; in the browser, `receive(url, f, ...)` in a handler and `listen(url, f)` read a stream".to_string(),
                _ => format!("`http` has no function `{}`", name),
            });
        }
        let c = self.ctx();
        if c.component.is_some() || c.state_init {
            return self.err(format!(
                "`http.{}` in a component runs in the browser, once the page has arrived, and the server renders \
                 the component first: call it from an event handler or @mount, or from a `server fn`",
                name
            ));
        }
        let call = format!("B.http.{}({})", name, argv.join(", "));
        Ok(self.await_if(true, call))
    }

    /// `notification.ask()`, `.state()` and `.stop()`, which wait on the browser: in handlers and
    /// the functions they call, and `state` to set a state too; `send` and `user` are the
    /// server's (FEEDBACK67.md, B.3; branch pwa).
    fn notification_call(&mut self, name: &str, argv: Vec<String>) -> Result<String, QuilloError> {
        if matches!(name, "send" | "user") {
            return self.err(format!("`notification.{}` is the server's: call it from a `server fn`", name));
        }
        if !matches!(name, "ask" | "state" | "stop") {
            return self.err(format!("`notification` has no function `{}`", name));
        }
        let c = self.ctx();
        if c.component.is_some() || (c.state_init && name != "state") {
            return self.err(format!(
                "`notification.{}` in a component runs in the browser, and the server renders the component first: call it from an event handler (onclick){}",
                name,
                if name == "state" { ", or set a state with it: state on = notification.state()" } else { "" }
            ));
        }
        let call = format!("B.notification.{}({})", name, argv.join(", "));
        Ok(self.await_if(true, call))
    }

    /// Validates and resolves the target dotted name for `js` / `js_new` from either a string
    /// literal or an unquoted `a.b.c` path (FEEDBACK101 Q-1520..Q-1524).
    fn resolve_js_target(&mut self, f: &str, name: Option<&Expr>) -> Result<String, QuilloError> {
        match name {
            Some(Expr::Lit(Lit::Str(path))) => {
                self.check_js_str(f, path)?;
                Ok(path.to_string())
            }
            Some(e) => {
                let Some((root, path)) = crate::check::dotted_js_name(e) else {
                    return self.err(format!("`{}` needs the name of what it calls written out, like {}(\"Chart\", ...)", f, f));
                };
                let local = self.is_local(root);
                if !local && self.it.js_libs.contains_key(root) {
                    if let Resolved::Global(js, _) = self.resolve(root)? {
                        if js.starts_with("B.js_value(") {
                            let resolved = match (self.it.js_libs.get(root), path.strip_prefix(root)) {
                                (Some(lib), Some(rest)) => format!("{}{}", lib.global, rest),
                                _ => path,
                            };
                            self.check_js_str(f, &resolved)?;
                            return Ok(resolved);
                        }
                    }
                }
                let global_clash = if self.it.declared_services.iter().any(|s| s == root)
                    || crate::value::page_state_named(&self.it.globals, root)
                    || (crate::check::MODULES.contains(&root) && root != "crypto")
                {
                    true
                } else if let Some(v) = crate::value::lookup(&self.it.globals, root) {
                    !matches!(v, Value::Builtin(..)) || !crate::check::BROWSER_GLOBALS.contains(&root)
                } else {
                    false
                };
                if local || global_clash {
                    return self.err(format!(
                        "`{}` needs the name of what it calls written out: `{}` here is a Quillo name, not the page's; write `{}(\"{}\", ...)`",
                        f, root, f, path
                    ));
                }
                self.check_js_str(f, &path)?;
                Ok(path)
            }
            None => self.err(format!("`{}` needs the name of what it calls written out, like {}(\"Chart\", ...)", f, f)),
        }
    }

    fn check_js_str(&self, f: &str, path: &str) -> Result<(), QuilloError> {
        let ok = !path.is_empty() && path.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$'));
        if !ok {
            return self.err(format!("`{}`: {:?} is not a dotted name such as \"L.map\"", f, path));
        }
        match js_path_problem(f, path) {
            Some(why) => self.err(why),
            None => Ok(()),
        }
    }

    /// `js` and `js_new` name what they call in the code itself: a name
    /// that came from data could be anything on the page, `eval` included.
    fn js_name(&mut self, f: &str, name: Option<&Expr>) -> Result<(), QuilloError> {
        let Some(Expr::Lit(Lit::Str(path))) = name else {
            return self.err(format!("`{}` needs the name of what it calls written out, like {}(\"Chart\", ...)", f, f));
        };
        self.check_js_str(f, path)
    }

    fn is_local(&self, name: &str) -> bool {
        self.ctxs.iter().any(|c| c.scopes.iter().any(|s| s.contains_key(name)))
    }

    /// Whether `name` here is one of the browser's roots (`check::browser_root`): no local, no
    /// name of the program's or of Quillo's, no service and no page state has it (the order of
    /// FEEDBACK124.md, Q-2013; branch feedback123-130).
    fn browser_root(&self, name: &str) -> bool {
        crate::check::browser_root(name)
            && !self.is_local(name)
            && lookup(&self.it.globals, name).is_none()
            && !self.it.declared_services.iter().any(|s| s == name)
            && !crate::value::page_state_named(&self.it.globals, name)
    }

    /// Whether `e` surely has no method of its own (`crate::plain`).
    fn plain(&self, e: &Expr) -> bool {
        let Some(root) = self.root.as_ref() else { return false };
        crate::plain::plain(e, root, &|n| matches!(lookup(&self.it.globals, n), Some(Value::Builtin(..))))
    }

    fn is_async_name(&mut self, name: &str) -> bool {
        if self.later != 0 {
            if let Some((_, _, is_async)) = self.later_use(name) {
                return is_async;
            }
        }
        for ctx in self.ctxs.iter().rev() {
            for scope in ctx.scopes.iter().rev() {
                match scope.get(name) {
                    Some(Local::Var(_, f)) => return f.unwrap_or(false),
                    Some(_) => return false,
                    None => {}
                }
            }
        }
        match lookup(&self.it.globals, name) {
            Some(Value::Func(f)) if !f.def.component => {
                let line = self.line;
                self.global(name, line).map(|(_, a)| a).unwrap_or(false)
            }
            _ => false,
        }
    }

    fn finish_call(&mut self, name: &str, is_async: bool, call: String) -> Result<String, QuilloError> {
        if let (true, Some(c)) = (is_async, self.ctx().component.clone()) {
            // As `quillo check` says it: a helper that waits on `http` waits on the network, in the
            // browser, not on the server (FEEDBACK108.md, Q-1692; branch feedback107-109).
            let server = matches!(lookup(&self.it.globals, name), Some(Value::Func(f)) if f.def.server);
            if !server && self.reads_http(name, &mut HashSet::new()) {
                return self.err_here(
                    &format!(
                        "`{}` calls `http`, which in <{}> runs in the browser, once the page has arrived, and the server renders <{}> first: \
                         call it from an event handler or @mount, or make it a `server fn`",
                        name, c, c
                    ),
                    self.line,
                );
            }
            if name == "markdown" {
                return self.err_here(&markdown_in_render(&c), self.line);
            }
            return self.err_here(
                &format!(
                    "`{}` waits on the server, so <{}> can only call it from an event handler (onclick={{() => {{ ... }}}}) or to set state: state x = {}(...)",
                    name, c, name
                ),
                self.line,
            );
        }
        if self.later != 0 && !is_async {
            self.later_called(name);
        }
        Ok(self.await_if(is_async, call))
    }

    fn pattern(&mut self, p: &Pattern) -> Result<String, QuilloError> {
        Ok(match p {
            Pattern::Wild => "{k: \"w\"}".into(),
            Pattern::Bind(n) => format!("{{k: \"b\", n: {}}}", js_str(n)),
            Pattern::Lit(l) => format!("{{k: \"l\", v: {}}}", lit_js(l)),
            Pattern::Type(t) => {
                self.need_type(t)?;
                format!("{{k: \"t\", t: {}}}", js_str(t))
            }
            Pattern::Alt(ps) => {
                let mut out = Vec::new();
                for q in ps {
                    out.push(self.pattern(q)?);
                }
                format!("{{k: \"a\", ps: [{}]}}", out.join(", "))
            }
            Pattern::As(q, n) => format!("{{k: \"as\", p: {}, n: {}}}", self.pattern(q)?, js_str(n)),
            Pattern::List(ps, rest) => {
                let mut out = Vec::new();
                for q in ps {
                    out.push(self.pattern(q)?);
                }
                let rest = match rest {
                    None => "undefined".to_string(),
                    Some(None) => "\"\"".to_string(),
                    Some(Some(n)) => js_str(n),
                };
                format!("{{k: \"ls\", ps: [{}], rest: {}}}", out.join(", "), rest)
            }
            Pattern::Record(fs) => {
                let mut out = Vec::new();
                for f in fs {
                    let d = match &f.default {
                        Some(d) => {
                            let saved = self.ctx().needs_async;
                            let v = self.expr(d)?;
                            if self.ctx().needs_async && !saved {
                                return self.err("a pattern default cannot wait on the server");
                            }
                            format!("() => {}", v)
                        }
                        None => "null".into(),
                    };
                    // The same as a type test, under a name of its own (see `privacy`).
                    let named = match &f.pat {
                        Pattern::As(q, n) if q.is_type_test() => format!(", as: {}", js_str(n)),
                        _ => String::new(),
                    };
                    out.push(format!(
                        "{{path: [{}], p: {}, d: {}, ty: {}{}}}",
                        f.path.iter().map(|k| js_str(k)).collect::<Vec<_>>().join(", "),
                        self.pattern(&f.pat)?,
                        d,
                        f.pat.is_type_test(),
                        named
                    ));
                }
                format!("{{k: \"r\", fs: [{}]}}", out.join(", "))
            }
        })
    }

    /// What `e` gives, and whether it reads what changes (see `reactive`).
    fn reactive_expr(&mut self, e: &Expr) -> Result<(String, bool), QuilloError> {
        let saved = std::mem::replace(&mut self.reactive, false);
        let v = self.expr(e);
        let r = std::mem::replace(&mut self.reactive, saved);
        let mut v = v?;
        // In development, its own line: a template's code is one line however many the markup has, so
        // what failed in a row's `{helper(r)}` was said of the last handler written above it. What is
        // markup itself has its parts' lines (FEEDBACK108.md, Q-1694; branch feedback108-rest).
        if self.dev && !matches!(e, Expr::Html(..) | Expr::Lambda(_)) {
            self.mark(&mut v, 0, Some(crate::debug::expr_line(e)).filter(|l| *l > 0));
        }
        Ok((v, r))
    }

    /// A value for markup: as it is when fixed, else a function giving it,
    /// which the part of the page showing it follows.
    fn dyn_value(&mut self, e: &Expr) -> Result<String, QuilloError> {
        let (v, r) = self.reactive_expr(e)?;
        Ok(if r { format!("() => ({})", v) } else { v })
    }

    /// What is shown where `e` is in markup. `for` is a list of rows that
    /// each follow their item; `if` and `match` choose a branch, made again
    /// only when another is chosen; anything else is a value (`dyn_value`).
    fn markup(&mut self, e: &Expr) -> Result<String, QuilloError> {
        let saved = self.reactive;
        let r = self.markup_inner(e);
        self.reactive = saved;
        r
    }

    fn markup_inner(&mut self, e: &Expr) -> Result<String, QuilloError> {
        if let Some(h) = self.hoisted.get(&(e as *const Expr)) {
            return Ok(h.clone());
        }
        match e {
            Expr::Html(el, _) => self.html(el),
            Expr::For(pat, iter, body, line) => {
                self.line = *line;
                self.each(pat, iter, body)
            }
            Expr::If(c, a, b) if has_markup(e) => {
                let (cv, r) = self.reactive_expr(c)?;
                let av = self.markup(a)?;
                let bv = match b {
                    Some(b) => self.markup(b)?,
                    None => "null".into(),
                };
                Ok(self.stamped(if r {
                    format!("W.choose(() => (W.truthy({}) ? 0 : 1), [() => {}, () => {}])", cv, av, bv)
                } else {
                    format!("W.frag([W.truthy({}) ? {} : {}])", cv, av, bv)
                }))
            }
            Expr::Match(subj, arms, line) if has_markup(e) => self.choose_match(subj, arms, *line),
            Expr::Block(ss) if has_markup(e) => {
                if let [Stmt::Expr(x)] = ss.as_slice() {
                    return self.markup(x);
                }
                self.push_scope();
                let r = self.setup_stmts(ss);
                self.pop_scope();
                Ok(format!("(() => {{\n{}}})()", r?))
            }
            // A function shows nothing (see `child_hole`; FEEDBACK48.md, Q-571; branch main).
            Expr::Lambda(_) => {
                self.reactive_expr(e)?;
                Ok("null".into())
            }
            _ => {
                let (v, r) = self.reactive_expr(e)?;
                Ok(if r {
                    format!("() => ({})", v)
                } else if may_be_fn(e) {
                    format!("W.nofn({})", v)
                } else {
                    v
                })
            }
        }
    }

    /// `for` in markup: `W.each(list, key, row)`. A row is made once for
    /// its key (the `key` of its element, else its place) and gets its item
    /// as a signal, so a row whose item changed changes only where it shows
    /// what changed.
    fn each(&mut self, pat: &Pattern, iter: &Expr, body: &Expr) -> Result<String, QuilloError> {
        let (list, _) = self.reactive_expr(iter)?;
        let p = if matches!(pat, Pattern::Bind(_)) { None } else { Some(self.pattern(pat)?) };
        let mut names = Vec::new();
        pattern_names(pat, &mut names);
        // A block whose value is one element is keyed by it too, as `=>` is:
        // `for p in xs { let n = p.name; <li key={n}/> }` (FEEDBACK6.md, Q-055;
        // branch feedback6-fixes); and a choice of keyed elements (see `row_key`).
        let root = match body {
            Expr::Html(el, _) => Some(&**el),
            _ => None,
        };
        let key = row_key(body);
        // Whether the key reads state (`${ver}:${x}`): then the list follows it (FEEDBACK61.md,
        // Q-895; branch feedback61).
        let mut key_reads = false;
        let key_js = match &key {
            Some(k) => {
                self.push_scope();
                // A hidden row's key (see `row_key`; FEEDBACK61.md, Q-897's review of 06cda99; branch
                // feedback61).
                self.declare_as(HIDDEN, Local::Var("W.hidden".into(), None));
                let k = self.bind_pattern(pat, "$x", "for", None).and_then(|binds| Ok((binds, self.reactive_expr(k)?)));
                self.pop_scope();
                let (binds, (k, reads)) = k?;
                key_reads = reads;
                format!("($x) => {{ {}return {}; }}", binds, k)
            }
            None => "null".into(),
        };
        if let (false, Pattern::Bind(var_name), Some(el), Some(k_expr)) = (self.dev, pat, root, &key) {
            if !key_reads && self.klist_eligible(el, var_name) {
                let saved_r = self.reactive;
                self.push_scope();
                self.declare_as(var_name, Local::Var("$r.v".into(), None));
                let saved_row = self.row.take();
                let res = self.slot_compile_tree(el, "$e0", true);
                self.row = saved_row;
                self.pop_scope();
                self.reactive = saved_r;
                if let Ok((html_str, walk, caches, patches)) = res {
                    let klist = format!(
                        "W.klist(() => ({}), {}, {}, {}, function ($e0, $r, $c) {{\n{}{}\nreturn function ($c) {{\n{}}};\n}})",
                        list,
                        key_js,
                        js_str(&html_str),
                        js_str(&el.tag.to_ascii_lowercase()),
                        walk,
                        caches,
                        patches,
                    );
                    let _ = k_expr;
                    return Ok(self.stamped(klist));
                }
            }
        }
        let x = self.fresh("row");
        self.push_scope();
        let mut binds = String::new();
        match &p {
            None => self.declare_as(&names[0], Local::Reactive(x.clone())),
            Some(pj) => {
                let b = self.fresh("b");
                let _ = write!(
                    binds,
                    "const {} = W.memo(() => {{ const $v = {}.v, $b = W.match({}, $v); if ($b === null) {}; return $b; }}); ",
                    b, x, pj, Self::nomatch_js("for", pat, "$v", None)
                );
                for n in &names {
                    let m = self.fresh(n);
                    let _ = write!(binds, "const {} = W.memo(() => {}.v[{}]); ", m, b, js_str(n));
                    self.declare_as(n, Local::Reactive(m));
                }
            }
        }
        // The row's own template: what in it reads only the row, the row
        // updates itself.
        if root.is_some() {
            self.row = Some(x.clone());
        }
        let row = match root {
            Some(el) if key.is_some() => self.html_unkeyed(el),
            _ => self.markup(body),
        };
        self.row = None;
        self.pop_scope();
        let each = format!("W.each(() => ({}), {}, ({}) => {{ {}return {}; }}{})", list, key_js, x, binds, row?, if key_reads { ", true" } else { "" });
        Ok(self.stamped(each))
    }

    fn klist_eligible(&self, root: &HtmlEl, row_var: &str) -> bool {
        fn expr_bad(e: &Expr, it: &Interp, allow_outer: bool, compiler: &Compiler, row_var: &str) -> bool {
            let mut bad = false;
            each_expr(e, &mut |x| match x {
                Expr::Html(..) | Expr::Try(..) => bad = true,
                Expr::Ident(n, _) if !allow_outer && n.as_str() != row_var => {
                    // Disallow reading outer component state, reactive locals, or props in row DOM expressions
                    // so W.klist never misses updates when outer signals change.
                    let saved = compiler.ctxs.iter().rev().find_map(|ctx| {
                        ctx.scopes.iter().rev().find_map(|s| s.get(n.as_str()))
                    });
                    if matches!(saved, Some(Local::State(_) | Local::SlotState(_) | Local::Reactive(_) | Local::Prop(_))) {
                        bad = true;
                    }
                }
                Expr::Call(callee, _, _) if !allow_outer => {
                    if let Expr::Ident(n, _) = &**callee {
                        if matches!(n.as_str(), "live" | "every" | "run_after" | "listen" | "on_cleanup" | "channel" | "waiting" | "probe" | "ask" | "receive" | "parallel" | "markdown" | "js" | "js_new" | "html") {
                            bad = true;
                        } else {
                            match lookup(&it.globals, n) {
                                Some(Value::Func(f)) if !f.def.server && !f.def.component => {}
                                Some(Value::Builtin(..)) => {}
                                _ => bad = true,
                            }
                        }
                    } else {
                        bad = true;
                    }
                }
                _ => {}
            });
            bad
        }
        fn html_ok(el: &HtmlEl, it: &Interp, compiler: &Compiler, row_var: &str) -> bool {
            if el.tag.starts_with(|c: char| c.is_uppercase())
                || el.tag.contains('-')
                || matches!(el.tag.as_str(), "svg" | "g" | "circle" | "ellipse" | "line" | "path" | "polygon" | "polyline" | "rect" | "text" | "tspan" | "defs" | "use" | "symbol" | "clipPath" | "mask" | "pattern" | "linearGradient" | "radialGradient" | "stop" | "image" | "select" | "option" | "optgroup" | "textarea" | "script" | "style" | "foreignObject" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "colgroup" | "datalist")
            {
                return false;
            }
            if let Some(id) = &el.id {
                if expr_bad(id, it, false, compiler, row_var) { return false; }
            }
            for c in &el.classes {
                if expr_bad(c, it, false, compiler, row_var) { return false; }
            }
            for (name, v) in &el.attrs {
                if name == "key" { continue; }
                if name == "@mount" || name == "autofocus" || name.starts_with("bind:") { return false; }
                match v {
                    AttrVal::Spread(_) => return false,
                    AttrVal::Bool => if name.starts_with('@') { return false; },
                    AttrVal::Expr(e) => {
                        if name.starts_with('@') {
                            if matches!(name.as_str(), "@load" | "@error") || expr_bad(e, it, true, compiler, row_var) { return false; }
                        } else if name == "style" {
                            if !matches!(fixed(e), Some(Lit::Str(_))) { return false; }
                        } else if name == "class" {
                            if expr_bad(e, it, false, compiler, row_var) { return false; }
                        } else if fixed(e).is_none() {
                            if !matches!(name.as_str(), "id" | "value" | "checked" | "disabled" | "hidden" | "title" | "placeholder") {
                                return false;
                            }
                            if expr_bad(e, it, false, compiler, row_var) { return false; }
                        }
                    }
                }
            }
            el.children.iter().all(|c| match c {
                HtmlChild::El(sub) => html_ok(sub, it, compiler, row_var),
                HtmlChild::Expr(e) => !has_markup(e) && !expr_bad(e, it, false, compiler, row_var),
            })
        }
        html_ok(root, self.it, self, row_var)
    }

    /// `match` in markup: the arm is chosen by the subject (a memo), and
    /// an arm's names follow the subject while it stays chosen.
    fn choose_match(&mut self, subj: &Expr, arms: &[Arm], line: u32) -> Result<String, QuilloError> {
        self.line = line;
        let (s, _) = self.reactive_expr(subj)?;
        let v = self.fresh("v");
        let mut which = format!("const $v = {}.v;\nlet $b;\n", v);
        let mut branches = Vec::new();
        for (i, arm) in arms.iter().enumerate() {
            let pat = self.pattern(&arm.pat)?;
            let mut names = Vec::new();
            pattern_names(&arm.pat, &mut names);
            self.push_scope();
            let mut binds = String::new();
            for n in &names {
                let js = self.declare(n, None);
                let _ = write!(binds, "const {} = $b[{}]; ", js, js_str(n));
            }
            let guard = arm.guard.as_ref().map(|g| self.reactive_expr(g));
            self.pop_scope();
            match guard {
                Some(g) => {
                    let _ = writeln!(which, "if (($b = W.match({}, $v)) !== null) {{ {}if (W.truthy({})) return {}; }}", pat, binds, g?.0, i);
                }
                None => {
                    let _ = writeln!(which, "if (W.match({}, $v) !== null) return {};", pat, i);
                }
            }
            self.push_scope();
            let mut pre = String::new();
            if !names.is_empty() {
                let b = self.fresh("b");
                let _ = write!(pre, "const {} = W.memo(() => W.match({}, {}.v) || {{}}); ", b, pat, v);
                for n in &names {
                    let m = self.fresh(n);
                    let _ = write!(pre, "const {} = W.memo(() => {}.v[{}]); ", m, b, js_str(n));
                    self.declare_as(n, Local::Reactive(m));
                }
            }
            let body = self.markup(&arm.body);
            self.pop_scope();
            branches.push(format!("() => {{ {}return {}; }}", pre, body?));
        }
        which.push_str("W.noArm($v);\n");
        Ok(self.stamped(format!(
            "(() => {{ const {} = W.memo(() => ({})); return W.choose(() => {{\n{}}}, [{}]); }})()",
            v,
            s,
            which,
            branches.join(", ")
        )))
    }

    /// An element or component; with a `key` that changes, made afresh.
    fn html(&mut self, el: &HtmlEl) -> Result<String, QuilloError> {
        if !self.ctx().is_async || self.ctx().answers.in_html {
            return self.html_made(el);
        }
        // In a function that waits, what waits in markup comes first, and the markup is made with
        // its values: a hole is a function the page runs, where `await` is no JavaScript, and the
        // page's whole script did not parse, with nothing said (FEEDBACK55.md, Q-800; branch
        // feedback55). As parameters, each making of the markup has its own.
        let mut first = Vec::new();
        self.waits_in_html(el, &mut first)?;
        let mut names = Vec::new();
        for (at, _) in &first {
            let h = self.fresh("h");
            self.hoisted.insert(*at, h.clone());
            names.push(h);
        }
        self.ctx().answers.in_html = true;
        let made = self.html_made(el);
        self.ctx().answers.in_html = false;
        first.iter().for_each(|(at, _)| drop(self.hoisted.remove(at)));
        let made = made?;
        if names.is_empty() {
            return Ok(made);
        }
        let values: Vec<&str> = first.iter().map(|(_, code)| code.as_str()).collect();
        Ok(format!("(({}) => {})({})", names.join(", "), made, values.join(", ")))
    }

    fn html_made(&mut self, el: &HtmlEl) -> Result<String, QuilloError> {
        self.line = el.line;
        let key = el.attrs.iter().find_map(|(n, v)| match (n.as_str(), v) {
            ("key", AttrVal::Expr(k)) => Some(k),
            _ => None,
        });
        let Some(key) = key else { return self.html_unkeyed(el) };
        let (k, r) = self.reactive_expr(key)?;
        let made = self.html_unkeyed(el)?;
        Ok(if r { self.stamped(format!("W.keyed(() => ({}), () => {})", k, made)) } else { made })
    }

    fn html_unkeyed(&mut self, el: &HtmlEl) -> Result<String, QuilloError> {
        let saved = self.reactive;
        let r = if el.tag.starts_with(|c: char| c.is_uppercase()) { self.comp_call(el) } else { self.template(el) };
        self.reactive = saved;
        r
    }

    /// Markup of a fixed shape: its template is defined once (see `tmpl`
    /// in the runtime), and each use gives the values of its holes.
    fn template(&mut self, el: &HtmlEl) -> Result<String, QuilloError> {
        let row = self.row.take();
        let saved = (std::mem::replace(&mut self.cur_row, row.clone()), std::mem::replace(&mut self.row_mask, 0));
        let mut vals = Vec::new();
        let tpl = self.tpl_el(el, &mut vals);
        let mask = self.row_mask;
        (self.cur_row, self.row_mask) = saved;
        let tpl = tpl?;
        let name = self.block_name("$b", &format!(" = W.block({});", tpl));
        let t = match row {
            Some(row) if mask != 0 => format!("W.t({}, [{}], {}, {})", name, vals.join(", "), row, mask),
            _ => format!("W.t({}, [{}])", name, vals.join(", ")),
        };
        Ok(self.stamped(t))
    }

    /// `js`, markup a component's code makes, stamped with that component (`$i`): its parts, and the
    /// `@mount`s in it, are that component's code wherever the markup is made, through a function
    /// prop, as children or another prop, or in a handler (see `W.by` in src/client/runtime.js;
    /// FEEDBACK61.md, Q-901's recheck of d39aa4e; branch feedback61). A view's or a plain function's
    /// markup is its caller's.
    fn stamped(&self, js: String) -> String {
        if self.ctxs.iter().any(|c| c.component.is_some() && !c.view) {
            format!("W.by($i, {})", js)
        } else {
            js
        }
    }

    /// A hole's value in the template being compiled (see `dyn_value`),
    /// noting in `row_mask` whether it reads nothing but its row.
    fn hole_value(&mut self, e: &Expr, at: usize) -> Result<String, QuilloError> {
        let (v, reactive) = self.hole_parts(e, at)?;
        Ok(if reactive { format!("() => ({})", v) } else { v })
    }

    /// What `e` shows as a child (see `hole_value`). A function shows nothing, as on the server:
    /// as it was, the runtime took it for a value that follows what it reads and called it, a
    /// handler at once and `(x) => <p>{x}</p>` without its `x` (FEEDBACK48.md, Q-571; branch
    /// main).
    fn child_hole(&mut self, e: &Expr, at: usize) -> Result<String, QuilloError> {
        if matches!(e, Expr::Lambda(_)) {
            // Compiled all the same, so that what in it cannot run in the browser is said.
            self.reactive_expr(e)?;
            return Ok("null".into());
        }
        let (v, reactive) = self.hole_parts(e, at)?;
        Ok(if reactive {
            format!("() => ({})", v)
        } else if may_be_fn(e) {
            format!("W.nofn({})", v)
        } else {
            v
        })
    }

    /// `e`'s code, and whether it reads what changes, for a hole (see `hole_value`).
    fn hole_parts(&mut self, e: &Expr, at: usize) -> Result<(String, bool), QuilloError> {
        let Some(row) = self.cur_row.clone() else { return self.reactive_expr(e) };
        let saved = self.read_log.replace(Vec::new());
        let r = self.reactive_expr(e);
        let log = std::mem::replace(&mut self.read_log, saved).unwrap_or_default();
        if let Some(outer) = &mut self.read_log {
            outer.extend(log.iter().cloned());
        }
        let (v, reactive) = r?;
        if reactive && !log.is_empty() && log.iter().all(|s| *s == row) && at < 31 {
            self.row_mask |= 1 << at;
        }
        Ok((v, reactive))
    }

    /// `<Name .../>`: a component, a view or a function, with its props as
    /// getters where they read what changes, and its children as markup.
    fn comp_call(&mut self, el: &HtmlEl) -> Result<String, QuilloError> {
        self.line = el.line;
        let (f, _, _) = self.callee_value(&Expr::Ident(el.tag.clone().into(), el.line))?;
        if f.starts_with("G[") && matches!(lookup(&self.it.globals, &el.tag), Some(Value::Func(c)) if !c.def.component && !c.def.server) {
            self.need_view(&el.tag)?;
        }
        let mut props = Vec::new();
        let mut spreads = Vec::new();
        for (name, v) in &el.attrs {
            if name == "key" {
                continue;
            }
            match v {
                AttrVal::Bool => props.push(format!("{}: true", js_str(name))),
                AttrVal::Expr(e) => {
                    let (v, r) = self.reactive_expr(e)?;
                    if r {
                        props.push(format!("get {}() {{ return {}; }}", js_str(name), v));
                    } else {
                        props.push(format!("{}: {}", js_str(name), v));
                    }
                }
                AttrVal::Spread(e) => spreads.push(self.reactive_expr(e)?.0),
            }
        }
        let kids = if el.children.is_empty() {
            "null".to_string()
        } else {
            let mut ks = Vec::new();
            for c in &el.children {
                ks.push(match c {
                    HtmlChild::El(e) => self.html(e)?,
                    HtmlChild::Expr(x) => self.markup(x)?,
                });
            }
            self.stamped(format!("W.frag([{}])", ks.join(", ")))
        };
        let spreads = if spreads.is_empty() { String::new() } else { format!(", () => [{}]", spreads.join(", ")) };
        Ok(self.stamped(format!("W.c({}, {{{}}}, {}{})", f, props.join(", "), kids, spreads)))
    }

    /// The form of view `name` for `<Name .../>`: its code once, with its
    /// props as getters (see `W.view` in the runtime), after the bundle's
    /// definitions.
    fn need_view(&mut self, name: &str) -> Result<(), QuilloError> {
        if !self.views.insert(name.to_string()) {
            return Ok(());
        }
        let Some(Value::Func(f)) = lookup(&self.it.globals, name) else { return Ok(()) };
        let def = f.def.clone();
        let (js, _) = self.global(name, def.line)?;
        let saved_ctxs = std::mem::take(&mut self.ctxs);
        let saved_what = std::mem::replace(&mut self.what, format!("<{}>", def.name));
        let saved_line = self.line;
        let saved_file = self.file.clone();
        if def.file.is_some() {
            self.file = def.file.clone();
        }
        self.line = def.line;
        let res = self.setup(&def, true);
        self.ctxs = saved_ctxs;
        self.what = saved_what;
        self.line = saved_line;
        self.file = saved_file;
        let code = res?;
        self.view_defs.push(format!("W.view({}, {});", js, code));
        Ok(())
    }

    /// `el`'s template, `[tag, [[name, value], ...], [kid, ...], [[kind,
    /// name, i], ...]]` (see `tmpl` in the runtime), adding to `vals` the
    /// values of its holes.
    fn tpl_el(&mut self, el: &HtmlEl, vals: &mut Vec<String>) -> Result<String, QuilloError> {
        self.line = el.line;
        let mut fixed_attrs: Vec<String> = Vec::new();
        let mut holes: Vec<String> = Vec::new();
        let mut uses_json_attr = self.uses_json_attr;
        let mut hole = |holes: &mut Vec<String>, vals: &mut Vec<String>, kind: u8, name: &str, v: String| {
            if kind == 0 && !matches!(name, "id" | "class" | "style" | "value" | "checked" | "selected" | "muted" | "indeterminate" | "open" | "volume" | "currentTime" | "playbackRate" | "min" | "max" | "step" | "autofocus" | "href" | "src" | "action" | "formaction" | "poster" | "placeholder" | "disabled" | "readonly" | "type" | "name") {
                uses_json_attr = true;
            }
            holes.push(format!("[{}, {}, {}]", kind, js_str(name), vals.len()));
            vals.push(v);
        };
        let mut spread_js = Vec::new();
        let mut spread_r = false;
        for (_, v) in &el.attrs {
            if let AttrVal::Spread(e) = v {
                let (v, r) = self.reactive_expr(e)?;
                spread_js.push(v);
                spread_r |= r;
            }
        }
        if let Some(id) = &el.id {
            match fixed(id) {
                Some(l) => fixed_attrs.push(format!("[\"id\", {}]", lit_js(l))),
                None => {
                    let v = self.hole_value(id, vals.len())?;
                    hole(&mut holes, vals, 0, "id", v);
                }
            }
        }
        let mut classes: Vec<&Expr> = el.classes.iter().collect();
        for (name, v) in &el.attrs {
            if let ("class", AttrVal::Expr(e)) = (name.as_str(), v) {
                classes.push(e);
            }
        }
        if spread_js.is_empty() && classes.iter().all(|e| matches!(fixed(e), Some(Lit::Str(_)))) {
            let names: Vec<&str> = classes
                .iter()
                .filter_map(|e| match fixed(e) {
                    Some(Lit::Str(s)) if !s.is_empty() => Some(&**s),
                    _ => None,
                })
                .collect();
            if !names.is_empty() {
                fixed_attrs.push(format!("[\"class\", {}]", js_str(&names.join(" "))));
            }
        } else {
            let mut js = Vec::new();
            let mut r = spread_r;
            // One hole for all of them: only the row read, the row's.
            let row = if spread_js.is_empty() { self.cur_row.clone() } else { None };
            let saved = row.as_ref().map(|_| self.read_log.replace(Vec::new()));
            let got: Result<Vec<(String, bool)>, QuilloError> = classes.iter().map(|e| self.reactive_expr(e)).collect();
            let log = saved.map(|saved| std::mem::replace(&mut self.read_log, saved).unwrap_or_default());
            for (v, x) in got? {
                js.push(v);
                r |= x;
            }
            if let (Some(row), Some(log)) = (&row, log) {
                if r && !log.is_empty() && log.iter().all(|s| s == row) && vals.len() < 31 {
                    self.row_mask |= 1 << vals.len();
                }
                if let Some(outer) = &mut self.read_log {
                    outer.extend(log);
                }
            }
            let v = if !spread_js.is_empty() {
                js.push(format!("...W.spreadcls([{}])", spread_js.join(", ")));
                format!("W.cls([{}])", js.join(", "))
            } else if js.len() == 1 {
                format!("W.cls1({})", js[0])
            } else {
                format!("W.cls([{}])", js.join(", "))
            };
            hole(&mut holes, vals, 1, "", if r { format!("() => {}", v) } else { v });
        }
        let mut written = Vec::new();
        // Handlers (`@input`) and bindings' own (`bind:value`), joined after
        // the attributes when they listen to the same event.
        let mut ons: Vec<(String, String)> = Vec::new();
        let mut binds: Vec<(&str, String)> = Vec::new();
        // The events of a field's bindings, whose handlers run again after its form's reset (see
        // `bindReset` in the runtime; FEEDBACK80.md, Q-1269; branch feedback72-81).
        let mut resets: Vec<&str> = Vec::new();
        // `<input value={name}/>`, where `name` is the component's state and nothing on the input
        // sets it, can only mean what `bind:value` says: typing changes `name`. Held to it one way,
        // typing was undone at once, and nothing said why. A handler of its own (a transform), a
        // binding, or `readonly` keeps it one way (branch feedback40-43).
        // The same for each thing a person changes: a box ticked, a <details> opened, a player's
        // volume (see `bind_event`).
        let has = |n: &str| el.attrs.iter().any(|(a, _)| a == n);
        // `readonly` written, or `readonly={...}` that is not `false`.
        let readonly = el.attrs.iter().any(|(a, v)| a == "readonly" && !matches!(v, AttrVal::Expr(Expr::Lit(Lit::Bool(false)))));
        let type_attr = el.attrs.iter().find(|(a, _)| a == "type");
        let kind = type_attr.and_then(|(_, v)| match v {
            AttrVal::Expr(Expr::Lit(Lit::Str(t))) => Some(t.to_ascii_lowercase()),
            _ => None,
        });
        let kind = kind.as_deref();
        // A `type={...}` decided as it runs, and a spread (which may carry a handler or a
        // `readonly`), cannot be judged here: one way.
        let knowable = (type_attr.is_none() || kind.is_some()) && !has("...");
        let typed = el.tag != "input" || !matches!(kind, Some("checkbox" | "radio" | "file" | "button" | "submit" | "reset" | "image" | "hidden"));
        let implied: Vec<usize> = el
            .attrs
            .iter()
            .enumerate()
            .filter(|(_, (n, v))| {
                if !knowable || crate::ast::bind_event(&el.tag, n).is_none() || el.tag.contains('-') {
                    return false;
                }
                // Radios: unticking one fires nothing, so each cannot follow a state of its own;
                // several choices of a <select multiple> are not one value.
                let fits = match n.as_str() {
                    "value" => typed && !has("multiple"),
                    "checked" | "indeterminate" => kind == Some("checkbox"),
                    _ => true,
                };
                // A handler on any event that says it changed sets it itself (a check before it
                // takes the value, a conversion): one way.
                let own: &[&str] = match n.as_str() {
                    "value" => &["@input", "@change"],
                    "checked" | "indeterminate" => &["@change", "@input", "@click"],
                    "open" => &["@toggle", "@close"],
                    "muted" | "volume" => &["@volumechange"],
                    "currentTime" => &["@timeupdate", "@seeked"],
                    _ => &["@ratechange"],
                };
                let one_way = own.iter().any(|h| has(h)) || has(&format!("bind:{}", n)) || (readonly && matches!(n.as_str(), "value" | "checked" | "indeterminate"));
                fits && !one_way && matches!(v, AttrVal::Expr(Expr::Ident(x, _)) if self.is_state(x))
            })
            .map(|(i, _)| i)
            .collect();
        for (at, (name, v)) in el.attrs.iter().enumerate() {
            let bound;
            let name = if implied.contains(&at) {
                bound = format!("bind:{}", name);
                &bound
            } else {
                name
            };
            if matches!(v, AttrVal::Spread(_)) || name == "key" || name == "class" {
                continue;
            }
            written.push(js_str(name));
            if let Some(ev) = name.strip_prefix('@') {
                let f = match v {
                    AttrVal::Expr(e @ Expr::Lambda(d)) => {
                        let saved = self.handler.replace(&**d as *const FnDef);
                        let code = self.expr(e);
                        self.handler = saved;
                        code?
                    }
                    AttrVal::Expr(e) => {
                        let (f, r) = self.reactive_expr(e)?;
                        if r {
                            // The handler it reads when the event comes. One of the component's own
                            // props (`@click={on_save}`) is the code of the component that wrote its
                            // tag, which its instance knows: `$i` goes with it (see `W.hand` in
                            // src/client/runtime.js). Each function given as a prop was stamped
                            // instead, a field on every such closure (FEEDBACK61.md, Q-901's recheck
                            // of 0355b09; branch feedback61).
                            let prop = matches!(e, Expr::Ident(n, _) if self.is_prop(&n.to_string()));
                            if prop && self.ctxs.iter().any(|c| c.component.is_some() && !c.view) {
                                format!("($e) => W.hand({}, $e, $i)", f)
                            } else {
                                format!("($e) => W.hand({}, $e)", f)
                            }
                        } else {
                            f
                        }
                    }
                    _ => "true".to_string(),
                };
                ons.push((event_name(ev).to_string(), f));
                continue;
            }
            if let Some(prop) = name.strip_prefix("bind:") {
                let AttrVal::Expr(Expr::Ident(var, _)) = v else {
                    return self.err(format!("`bind:{}` needs a variable: bind:{}={{name}}", prop, prop));
                };
                let Some((event, field)) = crate::ast::bind_event(&el.tag, prop) else {
                    return self.err(format!("`bind:{}` is not something a person changes in <{}> (see bind in the guide: value, checked, indeterminate, open, muted, volume, currentTime, playbackRate)", prop, el.tag));
                };
                // A number input's value as a number (null when empty), not its text: `qty + 1`
                // after typing 3 is 4, not "31".
                let number = field == "value" && el.tag == "input" && matches!(kind, Some("number" | "range"));
                let read = if number { "(e.target.value === \"\" ? null : e.target.valueAsNumber)".to_string() } else { format!("e.target.{}", field) };
                let saved = self.reactive;
                let (get, set) = match self.resolve(var)? {
                    // Another field's or a select's text, as the state's own type: a number back
                    // for a number state (FEEDBACK55.md, Q-760; branch feedback55).
                    // A set as any other: it claims the state (FEEDBACK55.md, Q-800).
                    Resolved::State(js) if field == "value" && !number && !el.tag.contains('-') => (format!("() => {}.v", js), format!("W.put({}, W.typed({}, {}))", js, js, read)),
                    Resolved::State(js) => (format!("() => {}.v", js), format!("W.put({}, {})", js, read)),
                    Resolved::Local(js, _) | Resolved::SlotState(js) => (js.clone(), format!("({} = {})", js, read)),
                    _ => return self.err(format!("`bind:{}` needs component state, like `state {}`", prop, var)),
                };
                self.reactive = saved;
                hole(&mut holes, vals, 0, prop, get);
                if matches!(field, "value" | "checked") && matches!(el.tag.as_str(), "input" | "select" | "textarea") && !resets.contains(&event) {
                    resets.push(event);
                }
                binds.push((event, set));
                continue;
            }
            // value, checked and selected are the element's live state,
            // set on the element itself rather than as attributes.
            let live = matches!(name.as_str(), "value" | "checked" | "selected");
            match v {
                AttrVal::Bool if !live => fixed_attrs.push(format!("[{}, true]", js_str(name))),
                AttrVal::Expr(e) if !live && fixed(e).is_some() => match fixed(e) {
                    // `aria-expanded={false}` is there, as "false" (FEEDBACK48.md, Q-564; branch main).
                    Some(Lit::Nil) => {}
                    Some(Lit::Bool(false)) if crate::interp::bool_attr_text(name, false).is_none() => {}
                    Some(l) => fixed_attrs.push(format!("[{}, {}]", js_str(name), lit_js(l))),
                    None => unreachable!(),
                },
                // `<form action={add_note}>`: which it is, a server fn or a path, is seen in the
                // browser, as one given as a prop is known only there (see `$form` in the runtime;
                // FEEDBACK77.md, Q-1140; branch no-js). Not in a program with no server fn.
                AttrVal::Expr(e) if name == "action" && el.tag == "form" && may_be_fn(e) && !self.it.server_fns.is_empty() => {
                    let (v, _) = self.reactive_expr(e)?;
                    hole(&mut holes, vals, 2, "$form", format!("() => ({})", v));
                }
                // A function given to an attribute is not called as the page loads, taken for a
                // value that follows what it reads, as a child's was (FEEDBACK48.md, Q-571; found
                // in review).
                AttrVal::Expr(e) if !live => {
                    let v = self.child_hole(e, vals.len())?;
                    hole(&mut holes, vals, 0, name, v);
                }
                AttrVal::Expr(e) => {
                    let v = self.dyn_value(e)?;
                    hole(&mut holes, vals, 0, name, v);
                }
                _ => hole(&mut holes, vals, 0, name, "true".into()),
            }
        }
        // An element listens once to an event, so `bind:value` with `@input`
        // (or `bind:checked` with `@change`) is one handler: the binding sets
        // the state, then the handler runs and reads it. Before, the second
        // took the first one's place (FEEDBACK14.md, Q-094; branch
        // feedback14-fixes).
        // Bindings on one event (`muted` and `volume`) are one handler too.
        let sets_of = |ev: &str, binds: &mut Vec<(&str, String)>| -> Vec<String> {
            let mut sets = Vec::new();
            binds.retain(|(b, s)| if *b == ev { sets.push(s.clone()); false } else { true });
            sets
        };
        for (ev, f) in ons {
            let sets = sets_of(&ev, &mut binds);
            let f = if sets.is_empty() {
                f
            } else {
                // After a form's reset (`$reset`), the bindings alone (Q-1269).
                format!("(e) => {{ {}; const $h = {}; if (typeof $h === \"function\" && !e.$reset) return $h.length > 0 ? $h(e) : $h(); }}", sets.join("; "), f)
            };
            hole(&mut holes, vals, 2, &ev, f);
        }
        while let Some((ev, _)) = binds.first().cloned() {
            let sets = sets_of(ev, &mut binds);
            hole(&mut holes, vals, 2, ev, format!("(e) => {{ {}; }}", sets.join("; ")));
        }
        for ev in resets {
            hole(&mut holes, vals, 4, ev, "true".into());
        }
        if !spread_js.is_empty() {
            // The tag, for the names of React's handlers in it: `onChange` on an <input> is
            // `input` (FEEDBACK48.md, Q-567; branch main).
            let v = format!("W.spread([{}], [{}], {})", spread_js.join(", "), written.join(", "), js_str(&el.tag));
            hole(&mut holes, vals, 3, "", if spread_r { format!("() => {}", v) } else { v });
        }
        drop(hole);
        self.uses_json_attr |= uses_json_attr;
        // Children: fixed text and elements are in the template; anything
        // else is a value shown in its place.
        let mut kids = Vec::new();
        for c in &el.children {
            // The browser runs a script the page puts in: what fills one
            // would be code. (A view's, made on the server, takes values as
            // JSON.)
            if el.tag == "script" && !matches!(c, HtmlChild::Expr(Expr::Lit(Lit::Str(_)))) {
                // `{"console.log(1)"}`: a string in braces is a value, JSON in a script, since
                // FEEDBACK53.md's Q-682 (found in review).
                if matches!(c, HtmlChild::Expr(Expr::Template(p)) if matches!(p.as_slice(), [TPart::Expr(Expr::Lit(Lit::Str(_)))])) {
                    return self.err("a string in braces in a <script> is a value, written as JSON: write the code without the braces and quotes, as the script's own text");
                }
                return self.err("a component's <script> takes only text written in the program; pass data in a `data-` attribute, or use a view");
            }
            match c {
                // As the server writes it (FEEDBACK35.md, Q-428; branch feedback27-35-fixes).
                HtmlChild::Expr(Expr::Lit(Lit::Str(s))) if el.tag == "script" => kids.push(js_str(&crate::interp::script_text(s))),
                HtmlChild::Expr(Expr::Lit(Lit::Str(s))) => kids.push(js_str(s)),
                HtmlChild::El(e) if inlineable(e) => kids.push(self.tpl_el(e, vals)?),
                HtmlChild::El(e) => {
                    let v = self.html(e)?;
                    kids.push(vals.len().to_string());
                    vals.push(v);
                }
                HtmlChild::Expr(e) => {
                    let v = if has_markup(e) { self.markup(e)? } else { self.child_hole(e, vals.len())? };
                    kids.push(vals.len().to_string());
                    vals.push(v);
                }
            }
        }
        self.line = el.line;
        // The order the server writes its attributes in, where the browser's would be another (the
        // fixed ones, then the holes): what markup made into text writes (see `nodeHtml`; found in
        // review of FEEDBACK55.md's Q-779; branch feedback55).
        let name_of = |part: &str, at: usize| -> Option<String> { part.splitn(3, ", ").nth(at).map(|n| n.trim_matches(|c| c == '"' || c == '[').to_string()) };
        let made: Vec<String> = fixed_attrs
            .iter()
            .filter_map(|f| name_of(f, 0))
            .chain(holes.iter().filter_map(|h| match h.as_bytes().get(1) {
                Some(b'0') => name_of(h, 1),
                Some(b'1') => Some("class".into()),
                _ => None,
            }))
            .collect();
        let mut source_order: Vec<String> = Vec::new();
        if el.id.is_some() {
            source_order.push("id".into());
        }
        if !el.classes.is_empty() || el.attrs.iter().any(|(n, _)| n == "class") {
            source_order.push("class".into());
        }
        for (n, v) in &el.attrs {
            let n = n.strip_prefix("bind:").unwrap_or(n);
            if !matches!(v, AttrVal::Spread(_)) && !n.starts_with('@') && n != "key" && n != "class" && !source_order.iter().any(|w| w == n) {
                source_order.push(n.to_string());
            }
        }
        source_order.retain(|w| made.contains(w));
        let order = if made.iter().filter(|m| source_order.contains(m)).eq(source_order.iter()) {
            String::new()
        } else {
            format!(", [{}]", source_order.iter().map(|w| js_str(w)).collect::<Vec<_>>().join(", "))
        };
        Ok(format!("[{}, [{}], [{}], [{}]{}]", js_str(&el.tag), fixed_attrs.join(", "), kids.join(", "), holes.join(", "), order))
    }
}

/// The key of a `for` row: its element's `key`; in a block, the block's statements, then that
/// (they run in the key's function too, so the key may use them); in a choice (`? :`, `if`,
/// `match`) of elements that each have a `key`, the same choice of their keys, as React keys them
/// (FEEDBACK55.md, Q-759; branch feedback55). A branch that shows nothing (`if` with no `else`,
/// `null`, `cond && ...`) needs no key, and has none (see below), when another branch has one: the row
/// is keyed by that. It was kept by place, and made again on every reorder, though its element had
/// a key (FEEDBACK61.md, Q-897; branch feedback61).
///
/// Found in review of 06cda99 (FEEDBACK61.md, Q-895 and Q-897; branch feedback61): what shows
/// nothing is also `true` (as on the server) and a block of only that (`else { null }`); its key is
/// one no program can give (`HIDDEN`, `W.hidden` in the browser), where `null` was a real `null`
/// key's too; and a choice whose branches all have the same key is keyed by that alone, so that
/// what the choice reads (`x == sel ? <li key={x} class="s"/> : <li key={x}/>`) does not make the
/// list follow it (see `each`).
fn row_key(e: &Expr) -> Option<Expr> {
    fn nothing(e: &Expr) -> bool {
        match e {
            Expr::Lit(Lit::Nil | Lit::Bool(_)) => true,
            Expr::Block(stmts) => match stmts.as_slice() {
                [] => true,
                [Stmt::Expr(x)] => nothing(x),
                _ => false,
            },
            _ => false,
        }
    }
    let hidden = || Expr::Ident(Sym::new(HIDDEN), 0);
    let either = |a: &Expr, b: Option<&Expr>| -> Option<(Expr, Expr)> {
        let b_nothing = b.is_none_or(nothing);
        if nothing(a) && b_nothing {
            return None;
        }
        let ka = if nothing(a) { hidden() } else { row_key(a)? };
        let kb = match b {
            Some(b) if !nothing(b) => row_key(b)?,
            _ => hidden(),
        };
        Some((ka, kb))
    };
    match e {
        Expr::If(c, a, b) => {
            let (ka, kb) = either(a, b.as_deref())?;
            if same_expr(&ka, &kb) {
                return Some(ka);
            }
            return Some(Expr::If(c.clone(), Box::new(ka), Some(Box::new(kb))));
        }
        Expr::Binary(BinOp::And, c, a, _) => {
            let (ka, kb) = either(a, None)?;
            return Some(Expr::If(c.clone(), Box::new(ka), Some(Box::new(kb))));
        }
        Expr::Match(subj, arms, line) if arms.iter().any(|a| !nothing(&a.body)) => {
            let arms = arms.iter().map(|a| Some(Arm { body: if nothing(&a.body) { hidden() } else { row_key(&a.body)? }, ..a.clone() })).collect::<Option<Vec<_>>>()?;
            // The same key in every arm, and no name an arm's pattern gives that it could read.
            let binds = arms.iter().any(|a| {
                let mut names = Vec::new();
                pattern_names(&a.pat, &mut names);
                !names.is_empty()
            });
            if !binds && arms.iter().all(|a| same_expr(&a.body, &arms[0].body)) {
                return Some(arms[0].body.clone());
            }
            return Some(Expr::Match(subj.clone(), arms, *line));
        }
        _ => {}
    }
    match e {
        Expr::Html(el, _) => el.attrs.iter().find_map(|(n, v)| match (n.as_str(), v) {
            ("key", AttrVal::Expr(k)) => Some(k.clone()),
            _ => None,
        }),
        Expr::Block(stmts) => match stmts.split_last() {
            Some((Stmt::Expr(x), [])) => row_key(x),
            Some((Stmt::Expr(x), before)) => Some(Expr::Block(before.iter().cloned().chain(std::iter::once(Stmt::Expr(row_key(x)?))).collect())),
            _ => None,
        },
        _ => None,
    }
}

/// The name a hidden row's key is read by (see `row_key`): no name a program can write, as names
/// do not begin with `$`. `each` makes it `W.hidden`.
const HIDDEN: &str = "$hidden";

/// Whether two keys are the same expression as written, on whatever lines: names, fields,
/// indexes, operators, calls, text with holes and literals (see `row_key`). Anything else is not.
fn same_expr(a: &Expr, b: &Expr) -> bool {
    let all = |xs: &[Expr], ys: &[Expr]| xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same_expr(x, y));
    match (a, b) {
        (Expr::Lit(x), Expr::Lit(y)) => format!("{:?}", x) == format!("{:?}", y),
        (Expr::Ident(x, _), Expr::Ident(y, _)) => x == y,
        (Expr::Field(x, f, _), Expr::Field(y, g, _)) => f == g && same_expr(x, y),
        (Expr::Index(x, i, _), Expr::Index(y, j, _)) => same_expr(x, y) && same_expr(i, j),
        (Expr::Unary(o, x, _), Expr::Unary(p, y, _)) => format!("{:?}", o) == format!("{:?}", p) && same_expr(x, y),
        (Expr::Binary(o, x, u, _), Expr::Binary(p, y, v, _)) => o == p && same_expr(x, y) && same_expr(u, v),
        (Expr::Call(f, xs, _), Expr::Call(g, ys, _)) => same_expr(f, g) && all(xs, ys),
        (Expr::Template(xs), Expr::Template(ys)) => {
            xs.len() == ys.len()
                && xs.iter().zip(ys).all(|p| match p {
                    (TPart::Lit(s), TPart::Lit(t)) => s == t,
                    (TPart::Expr(s), TPart::Expr(t)) => same_expr(s, t),
                    _ => false,
                })
        }
        _ => false,
    }
}

/// Whether `el` can be part of its parent's template: an element (not a
/// component) without a `key`, which makes it start afresh when it changes.
fn inlineable(el: &HtmlEl) -> bool {
    !el.tag.starts_with(|c: char| c.is_uppercase()) && el.attrs.iter().all(|(name, _)| name != "key")
}

/// Whether `e`, shown as a child, may be a function, which shows nothing (see `child_hole`):
/// what names or gives a value, not what makes one of its own kind.
fn may_be_fn(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Ident(..)
            | Expr::Field(..)
            | Expr::Index(..)
            | Expr::Call(..)
            | Expr::Pipe(..)
            | Expr::Coalesce(..)
            | Expr::Try(..)
            | Expr::If(..)
            | Expr::Match(..)
            | Expr::Block(..)
            | Expr::Binary(BinOp::And | BinOp::Or, ..)
    )
}

/// A value fixed when the program is written: text, a number or a bool.
fn fixed(e: &Expr) -> Option<&Lit> {
    match e {
        Expr::Lit(l) => Some(l),
        _ => None,
    }
}

#[cfg(test)]
mod minify_tests {
    fn min(js: &str) -> String {
        let mut out = String::new();
        super::minify_into(js, &mut out);
        out
    }

    /// `units_of` as it was written before the 0.8.10 release benchmark (branch feedback72-81),
    /// each line copied into its unit: what the faster one must give, unit for unit.
    fn units_as_before(src: &str) -> (String, Vec<(String, String)>, Vec<usize>, std::collections::HashMap<String, usize>) {
        let mut preamble = String::new();
        let mut units: Vec<(String, String)> = Vec::new();
        let mut starts = Vec::new();
        for (n, line) in src.lines().enumerate().filter(|(_, l)| !l.trim_end().ends_with("// dev")) {
            let decl = ["async function ", "function ", "class ", "const ", "let "]
                .iter()
                .find_map(|p| line.strip_prefix(p))
                .map(|rest| rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect::<String>())
                .or_else(|| {
                    ["B.", "W."].iter().find_map(|p| {
                        line.strip_prefix(p).map(|rest| {
                            let n: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                            format!("{}{}", p, n)
                        })
                    })
                });
            match decl {
                Some(name) if !name.is_empty() && !name.ends_with('.') => {
                    units.push((name, format!("{}\n", line)));
                    starts.push(n + 1);
                }
                _ => match units.last_mut() {
                    Some(u) => {
                        u.1.push_str(line);
                        u.1.push('\n');
                    }
                    None => {
                        preamble.push_str(line);
                        preamble.push('\n');
                    }
                },
            }
        }
        let mut by_name: std::collections::HashMap<String, usize> = units.iter().enumerate().map(|(i, (n, _))| (n.clone(), i)).collect();
        for (i, (_, text)) in units.iter().enumerate() {
            let first = text.lines().next().unwrap_or("");
            if !(first.starts_with("let ") || first.starts_with("const ")) {
                continue;
            }
            let (mut depth, mut quote) = (0i32, None);
            for (k, c) in first.char_indices() {
                match (quote, c) {
                    (Some(q), _) if c == q => quote = None,
                    (Some(_), _) => {}
                    (None, '"' | '\'' | '`') => quote = Some(c),
                    (None, '(' | '[' | '{') => depth += 1,
                    (None, ')' | ']' | '}') => depth -= 1,
                    (None, ';') if depth == 0 => break,
                    (None, ',') if depth == 0 => {
                        let rest = first[k + 1..].trim_start();
                        let n: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect();
                        if !n.is_empty() && rest[n.len()..].trim_start().starts_with('=') {
                            by_name.entry(n).or_insert(i);
                        }
                    }
                    _ => {}
                }
            }
        }
        (preamble, units, starts, by_name)
    }

    fn same_units(src: &'static str) {
        let rt = super::units_of(src);
        let (preamble, units, starts, by_name) = units_as_before(src);
        assert_eq!(rt.preamble, preamble, "{:?}", src);
        let got: Vec<(String, String)> = rt.units.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
        assert_eq!(got, units, "{:?}", src);
        assert_eq!(rt.starts, starts, "{:?}", src);
        let got: std::collections::HashMap<String, usize> = rt.by_name.iter().map(|(n, &i)| (n.to_string(), i)).collect();
        assert_eq!(got, by_name, "{:?}", src);
    }

    /// The runtime cut as it was, faster: runtime.js itself, and the lines that are not its kind
    /// (FEEDBACK72-81's release benchmark; branch feedback72-81).
    #[test]
    fn the_runtime_is_cut_as_before() {
        same_units(super::RUNTIME);
        // Most units are runtime.js's own text, not copies.
        let rt = super::runtime_units();
        let borrowed = rt.units.iter().filter(|(_, t)| matches!(t, std::borrow::Cow::Borrowed(_))).count();
        assert!(borrowed * 10 > rt.units.len() * 9, "{} of {}", borrowed, rt.units.len());
        for src in [
            "",
            "\n",
            "// a preamble\nlet a = 1\n",
            "'use strict';\n// dev line // dev\nfunction f() {\n  return 1;\n}\n",
            "function f() {\n  dev(); // dev\n  return 1;\n}\nconst g = 2;\n",
            "function f() {\n  dev(); // dev   \n}\n",
            "function last() { return 1; }",
            "function f() {\n  return 1;\n}",
            "function f() {\r\n  return 1;\r\n}\r\nconst x = 1;\r\n",
            "function f() {\n  a();\r\n  b();\n}\n",
            "function (x) {}\nfunction* g() {}\nfunction $f() {}\nasync function go() {}\nasync () => 1\n",
            "class A {}\nclass {}\nconst B = 1, C = 2, D = [1, 2], E = f(1, 2), F = \"a,b\", G\nlet H = 1, I = 'x, y = 2'\nconst [J, K] = L;\n",
            "B. = 1\nB.x = 1\nB.$y = 2\nW.z_1 = 3\nBx.q = 4\nB.\nW.\n",
            "let a = 1, b = 2 // dev\nlet c = 1, c2 = 2\nconst a = 3\n",
            "function f() {}\nfunction f() {}\nlet f2 = 1, f = 2\n",
            "  function indented() {}\n}\nfunction é() {}\nfunction naïve_ü() {}\n",
            "let x = 1\n// dev\nlet y = 2 // dev\n\n\nconst z = 3\n",
        ] {
            same_units(src);
        }
    }

    /// The whole runtime, as production bundles take it (without the lines
    /// for development), minified: still JavaScript.
    #[test]
    fn the_minified_runtime_is_still_javascript() {
        if std::process::Command::new("node").arg("--version").output().is_err() {
            return;
        }
        let rt = super::runtime_units();
        let mut js = String::new();
        super::minify_into(&rt.preamble, &mut js);
        for (_, text) in &rt.units {
            super::minify_into(text, &mut js);
        }
        assert!(!js.contains("// dev"));
        let f = std::env::temp_dir().join(format!("quillo-runtime-{}.js", std::process::id()));
        std::fs::write(&f, &js).unwrap();
        let out = std::process::Command::new("node").arg("--check").arg(&f).output().unwrap();
        let _ = std::fs::remove_file(&f);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn the_compacted_runtime_is_still_javascript() {
        if std::process::Command::new("node").arg("--version").output().is_err() {
            return;
        }
        let rt = super::runtime_units();
        let mut js = String::new();
        super::compact_js(&rt.preamble, &mut js);
        for (_, text) in &rt.units {
            super::compact_js(text, &mut js);
        }
        assert!(!js.contains("// dev"));
        let f = std::env::temp_dir().join(format!("quillo-compact-{}.js", std::process::id()));
        std::fs::write(&f, &js).unwrap();
        let out = std::process::Command::new("node").arg("--check").arg(&f).output().unwrap();
        let _ = std::fs::remove_file(&f);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn newlines_go_only_where_they_change_nothing() {
        // After `;`, `{` and `,` in code: joined, indentation and comment
        // lines gone.
        assert_eq!(min("function f(a,\n    b) {\n  // why\n  let x = 1;\n  return x\n}\n"), "function f(a,b) {let x = 1;return x\n}\n");
        // A newline that may end a statement stays.
        assert_eq!(min("let a = b\n(c)\n"), "let a = b\n(c)\n");
        // A template that goes on over lines keeps its text, indentation and
        // all, and what looks like a comment in it.
        assert_eq!(min("const t = `a;\n  // b,\n  ${x};\n  c`;\nf();\n"), "const t = `a;\n  // b,\n  ${x};\n  c`;f();");
        assert_eq!(min("const t = `${ { a: 1 }.a },\n`;\ng();\n"), "const t = `${ { a: 1 }.a },\n`;g();");
        // Strings, regular expressions and comments with quotes, backticks
        // and slashes in them; a line ending in a comment keeps its newline.
        assert_eq!(min("const q = \"`\";\nconst r = /[`/]x/g;\nreturn /`;/.test(s);\nx = a / b;\nf(); // a,\ng();\n"), "const q = \"`\";const r = /[`/]x/g;return /`;/.test(s);x = a / b;f(); // a,\ng();");
    }

    #[test]
    fn runtime_graph_matches_runtime_js() {
        use sha2::{Digest, Sha256};
        let actual_sha: String = Sha256::digest(super::RUNTIME.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        for (label, text) in [("runtime.graph", super::RUNTIME_GRAPH), ("runtime.min.js", super::RUNTIME_MIN)] {
            let expected_sha = text
                .lines()
                .find_map(|l| l.strip_prefix("# sha256 "))
                .unwrap_or_else(|| panic!("missing # sha256 header in {label}"));
            assert_eq!(actual_sha, expected_sha, "src/client/{label} is stale; run `node scripts/runtime-graph.mjs`");
        }
        let rt = super::runtime_units();
        assert!(!rt.units.is_empty());
        assert_eq!(rt.deps.len(), rt.units.len());
        assert_eq!(rt.min_units.len(), rt.units.len());
        if std::process::Command::new("node").arg("--version").output().is_ok() {
            let mut js = String::from(rt.min_preamble);
            for &u in &rt.min_units {
                js.push_str(u);
            }
            let f = std::env::temp_dir().join(format!("quillo-min-{}.js", std::process::id()));
            std::fs::write(&f, &js).unwrap();
            let out = std::process::Command::new("node").arg("--check").arg(&f).output().unwrap();
            let _ = std::fs::remove_file(&f);
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
    }
}

/// `names_in` as it was, by characters, which the byte scan must equal (the fourteenth and fifteenth
/// reviews of slice C): random text of identifiers, dots, comments and Unicode spaces and letters.
#[cfg(test)]
mod names_tests {
    fn names_chars(js: &str) -> Vec<String> {
        let chars: Vec<char> = js.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let mut line_start = true;
        while i < chars.len() {
            let c = chars[i];
            // A whole-line comment names nothing the code needs.
            if line_start && c == '/' && chars.get(i + 1) == Some(&'/') {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if c == '\n' {
                line_start = true;
            } else if !c.is_whitespace() {
                line_start = false;
            }
            // (After `.` a property, except after `...`, a spread.)
            let spread = i >= 3 && chars[i - 3..i] == ['.', '.', '.'];
            if ident(c) && (i == 0 || !ident(chars[i - 1]) && (chars[i - 1] != '.' || spread)) {
                let start = i;
                while i < chars.len() && ident(chars[i]) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                if (word == "B" || word == "W") && chars.get(i) == Some(&'.') {
                    let s2 = i + 1;
                    let mut j = s2;
                    while j < chars.len() && ident(chars[j]) {
                        j += 1;
                    }
                    out.push(format!("{}.{}", word, chars[s2..j].iter().collect::<String>()));
                }
                out.push(word);
            } else {
                i += 1;
            }
        }
        out
    }

    #[test]
    fn the_byte_scan_names_what_the_char_scan_did() {
        let alpha = ["a", "B", "W", ".", "...", "/", "//", "\n", " ", "\t", "$", "_", "1", "é", "日", "\u{a0}", "\u{b}", "\u{2028}", "\u{85}", "\u{3000}", "`", "${", "}", "'", "\"", "/*", "*/", "x", "(", "\r", "\u{1d49c}", "ß", "\u{200b}", "٣", "\u{feff}", "\u{c}"];
        let mut r: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            r
        };
        for _ in 0..200_000 {
            let len = (next() % 24) as usize;
            let mut s = String::new();
            for _ in 0..len {
                s.push_str(alpha[(next() % alpha.len() as u64) as usize]);
            }
            assert_eq!(super::names_in(&s), names_chars(&s), "{:?}", s);
        }
        for s in ["\u{a0}// x\ny", "\u{b}// y\nz", "\u{2028}// z\nw", "\u{3000}//q\nr", "\u{85}//p\nq"] {
            assert_eq!(super::names_in(s), names_chars(s), "{:?}", s);
        }
    }
}

#[cfg(test)]
mod facts_tests {
    /// A cycle's members share one result, not a copy each: a thousand-function cycle held a
    /// thousand copies of its read set (+52 MB at start; the sixteenth review of slice C;
    /// FEEDBACK88.md, Q-1380; branch feedback86-89). Before the fix each member had its own.
    #[test]
    fn a_cycle_shares_one_result() {
        let mut src = String::new();
        let n = 50;
        for i in 0..n {
            src.push_str(&format!("state s{} = 0\n", i));
        }
        for i in 0..n {
            src.push_str(&format!("fn q{}(d: int) -> int {{\n    if d > 0 {{ return q{}(d - 1) + s{} }}\n    return s{}\n}}\n", i, (i + 1) % n, i, i));
        }
        let mut it = crate::interp::Interp::new(".");
        it.load_source(&src, "<input>").unwrap();
        let mut memo = super::Facts::default();
        let f0 = super::fn_facts(&it.globals, "q0", &mut memo).unwrap();
        assert_eq!(f0.0.len(), n, "{:?}", f0.0);
        for i in 1..n {
            let fi = memo.done.get(&format!("q{}", i)).unwrap();
            assert!(std::sync::Arc::ptr_eq(&f0, fi), "q{} has its own copy", i);
        }
    }
}

/// What the compiler knows of a program is found once for it, and never an older program's
/// (FEEDBACK147.md, Q-2317; branch known-once).
#[cfg(test)]
mod known_tests {
    use super::{bundle_for, known, Arc};
    use crate::interp::Interp;

    const ONE: &str = "let rate = 2\nlet total = 0\nfn add() { total = total + 1 }\ncomponent A() { <b>{rate}</b> }\ncomponent B() { <i>{rate}</i> }\n";

    fn loaded(src: &str) -> Interp {
        let mut it = Interp::new(".");
        it.load_source(src, "one.qwe").unwrap();
        it
    }

    #[test]
    fn it_is_found_once_for_every_page() {
        let it = loaded(ONE);
        let first = known(&it);
        for c in ["A", "B", "A"] {
            bundle_for(&it, &[c.to_string()], None).unwrap();
            assert!(Arc::ptr_eq(&first, &known(&it)), "found again for {}", c);
        }
        assert!(first.assigned.contains("total") && !first.assigned.contains("rate"));
        assert!(first.private.is_empty());
        // Each program has its own.
        assert!(!Arc::ptr_eq(&first, &known(&loaded(ONE))));
        // And one with nothing in it.
        let none = known(&Interp::new("."));
        assert!(none.assigned.is_empty() && none.private.is_empty());
    }

    #[test]
    fn a_file_loaded_later_counts() {
        let mut it = loaded(ONE);
        assert!(!known(&it).private.contains("key"));
        assert!(it.load_source("let key = env(\"KEY\") ?? \"none\"\nlet copy = key\n", "two.qwe").is_ok());
        let k = known(&it);
        assert!(k.private.contains("key") && k.private.contains("copy") && !k.assigned.contains("rate"));
        // Loading makes the browser's code: a file that gives a component what it may not have is
        // refused there, and so is one that takes it from a component loaded before.
        let said = it.load_source("component C() { <u>{copy}</u> }\n", "three.qwe").err().unwrap().to_string();
        assert!(said.contains("`copy`"), "{}", said);
        let mut it = loaded(ONE);
        let said = it.load_source("fn zero() { rate = 0 }\n", "two.qwe").err().unwrap().to_string();
        assert!(said.contains("`rate`"), "{}", said);
        assert!(known(&it).assigned.contains("rate"));
    }

    /// A build of the client starts again: the plugins' names are the globals', not the program's.
    #[test]
    fn a_build_of_the_client_finds_it_again() {
        let mut it = loaded(ONE);
        let before = known(&it);
        it.build_client().unwrap();
        assert!(!Arc::ptr_eq(&before, &known(&it)));
    }

    /// What the whole program names is in every page's bundle as it was, whichever is made first.
    #[test]
    fn a_bundle_is_the_same_made_first_or_last() {
        let src = "component A() { <b>{1}</b> }\ncomponent B() { <i>{2}</i> }\nfn price() = 1.50m\nfn picked() = <select><option>{1}</option></select>\n";
        let of = |it: &Interp, c: &str| bundle_for(it, &[c.to_string()], None).unwrap().js;
        let (x, y) = (loaded(src), loaded(src));
        let (a, b) = (of(&x, "A"), of(&x, "B"));
        assert_eq!((of(&y, "B"), of(&y, "A")), (b, a.clone()));
        for feature in ["useDec()", "useSelect()", "useMarked()"] {
            assert!(a.contains(feature), "{}", feature);
        }
        assert!(!a.contains("useMoney();\n"));
        // And not where nothing names it.
        let plain = of(&loaded("component A() { <b>{1}</b> }\n"), "A");
        for feature in ["useDec();\n", "useSelect();\n", "useMarked();\n"] {
            assert!(!plain.contains(feature), "{}", feature);
        }
    }
}
