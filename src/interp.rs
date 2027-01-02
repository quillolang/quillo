//! Tree-walking evaluator: expressions, patterns and HTML rendering.

use crate::ast::*;
use crate::decimal::Dec;
use crate::error::QuilloError;
use crate::foreign::Ns;
use crate::parser::Parser;
use crate::shared::Shared;
use crate::value::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Non-local exits: runtime errors, `return` (and `?`), and `reply`. An error is boxed: every
/// expression's result is a `Result<Value, Ctrl>`, and it is a third smaller so, where an
/// error is rare (FEEDBACK29.md; branch feedback29-fixes).
pub enum Ctrl {
    Error(Box<QuilloError>),
    Return(Value),
    Reply(Arc<Response>),
}

/// `e`, the scope it leaves (a call's, a loop's) ended first: a lambda kept in it held it for
/// ever (FEEDBACK65.md, Q-941; branch feedback65). Apart, so that the way on pays nothing for it.
#[cold]
#[inline(never)]
fn ended(scope: Option<Env>, e: Ctrl) -> Ctrl {
    if let Some(s) = scope {
        Scope::done(s);
    }
    e
}

/// What a call changes as it starts, kept to be put back after one that panicked
/// (`Interp::entered`).
pub(crate) struct Entered {
    depth: usize,
    cur_file: Option<Arc<str>>,
    caller_file: Option<Arc<str>>,
    in_component: bool,
    allowed: crate::ast::Effects,
    restrictor: Option<Arc<FnDef>>,
}

impl From<QuilloError> for Ctrl {
    fn from(e: QuilloError) -> Self {
        Ctrl::Error(Box::new(e))
    }
}

impl From<Box<QuilloError>> for Ctrl {
    fn from(e: Box<QuilloError>) -> Self {
        Ctrl::Error(e)
    }
}

static NEXT_CODE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Builtins that change something: a page prefetched does not call them
/// (see `Interp::no_writes`).
pub(crate) const CHANGES: &[&str] = &[
    "db.exec",
    "db.migrate",
    "db.atomic",
    "idempotent",
    "set_cookie",
    "delete_cookie",
    "set_session",
    "end_session",
    // A token kept, or taken away (FEEDBACK56.md, Q-859; branch feedback56).
    "mcp_token",
    "revoke_mcp_token",
    "write_file",
    "delete_file",
    "save_upload",
    "publish",
    "http.post",
    "http.put",
    "http.patch",
    "http.delete",
    "image.convert",
    "__service",
    "__service_later",
    // A message to someone's devices (FEEDBACK67.md, B.3; branch pwa).
    "notification.send",
    // A packet, or a message to a channel's pages: a hover sent them as the visitor
    // (FEEDBACK75.md, Q-1062; branch feedback75). `http.request` and `http.stream` change
    // something by how they are called (`changes_as_called`).
    "udp.send",
    "udp.reply",
    "channel.send",
    "channel.broadcast",
];

/// Whether `http.request` or `http.stream` changes something, as called: a method other than
/// GET, HEAD or OPTIONS, or for `http.stream` a `body` (which makes it a POST). A prefetch ran
/// `http.request("POST", ...)` and `http.stream(url, f, { method: "POST" })` as the visitor,
/// where `http.post` was refused (FEEDBACK75.md, Q-1062; branch feedback75).
pub(crate) fn changes_as_called(name: &str, args: &[Value]) -> bool {
    let reads = |m: &Value| matches!(m, Value::Str(m) if ["GET", "HEAD", "OPTIONS"].iter().any(|r| m.trim().eq_ignore_ascii_case(r)));
    match name {
        // An answer saved writes a file, as `write_file` does: a prefetch, a hover's guess or a
        // move in place saved it as the visitor (FEEDBACK85.md, Q-1342, found in review; branch
        // feedback82-85).
        "http.get" | "http.request" if crate::fetch::saves(name, args) => true,
        "http.request" => !args.first().is_some_and(reads),
        // As `fetch::stream` reads it: the method given, else POST with a body, else GET.
        "http.stream" => match args.get(2) {
            Some(Value::Map(o)) => match o.get("method") {
                Some(m @ Value::Str(_)) => !reads(m),
                _ => !matches!(o.get("body"), None | Some(Value::Nil)),
            },
            _ => false,
        },
        _ => false,
    }
}

/// Whether a call of the builtin `name` with fewer arguments than its signature needs is refused
/// as it runs (`Interp::builtin_too_few`): not one that changes something, which would have run
/// first, nor `about` and `ask`, whose last argument a tool's call may leave out (FEEDBACK108.md,
/// Q-1641; branch feedback107-109). The browser holds to the same (client.rs `most_js`).
pub(crate) fn arity_refusable(name: &str) -> bool {
    !CHANGES.contains(&name) && !matches!(name, "about" | "ask")
}

/// A run-time error, told the file it happened in (as the program was
/// given it: relative to the folder it runs in, when it is inside it)
/// unless it knows already.
pub(crate) fn in_file<T>(r: Result<T, Ctrl>, file: &Option<Arc<str>>) -> Result<T, Ctrl> {
    match (r, file) {
        (Err(Ctrl::Error(e)), Some(f)) if e.wants_file() => Err(Ctrl::Error(Box::new(e.in_file(&crate::error::shown_path(f))))),
        (r, _) => r,
    }
}

pub fn fail<T>(line: u32, msg: impl Into<String>) -> Result<T, Ctrl> {
    Err(Ctrl::Error(Box::new(QuilloError::new(msg, line))))
}

/// Whether a builtin's refusal is of an error value it was given.
fn refused_an_error(msg: &str) -> bool {
    msg.contains("got error") || msg.contains("convert error") || msg.contains("got an error")
}

/// What an error given to a builtin was: `it failed before: read_file: cannot read x.json`.
fn earlier((inner, at): &(Arc<crate::value::Inner>, Place)) -> String {
    let text = crate::value::told(|| inner.display());
    format!("it failed before this call, {}", place_before(*at, &text))
}

/// Where an error value was made, as a message says it: `main.qwe:3`, or the file's name alone
/// where its path is not under the folder Quillo runs in, never a server's absolute path
/// (FEEDBACK108.md, Q-1634 and Q-1638; branch feedback107-109).
#[cold]
pub(crate) fn place_said(at: Place) -> String {
    // A line of no file (a source given as text, not a file) says nothing the message's own line
    // does not, and the browser, which knows no place, says the same.
    let (Some(file), line) = at.file_line() else { return String::new() };
    let shown = in_program(Path::new(&*file));
    match line {
        0 => shown,
        l => format!("{}:{}", shown, l),
    }
}

/// The program's folder, as the first interpreter of this process was given it: what a message's
/// file is said relative to, whatever folder Quillo was started in (`place_said`; slice G's review).
static PROGRAM_DIR: OnceLock<PathBuf> = OnceLock::new();

/// `file` relative to the program's folder, `lib/m.qwe`, or its name alone outside it: never a
/// server's path, with or without its first `/` (FEEDBACK108.md, slice G's review; branch
/// feedback107-109).
#[cold]
pub(crate) fn in_program(file: &Path) -> String {
    let name = || file.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let Some(base) = PROGRAM_DIR.get() else { return name() };
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let inside = file.strip_prefix(base).ok().map(Path::to_path_buf).or_else(|| real(file).strip_prefix(real(base)).ok().map(Path::to_path_buf));
    match inside {
        Some(r) if !r.as_os_str().is_empty() && r.is_relative() => r.display().to_string(),
        _ => name(),
    }
}

/// `text`, after where it was made (`Place::before`, said as `place_said` says it).
fn place_before(at: Place, text: &str) -> String {
    match place_said(at).as_str() {
        "" => text.to_string(),
        p => format!("{}: {}", p, text),
    }
}

thread_local! {
    /// In a test, the last `?` that gave up: its expression's address and its line (0, 0 for
    /// none), for `run_test_case`. Written in tests only, and kept out of `Interp`, whose
    /// layout every request reads (FEEDBACK126.md, Q-2051; branch feedback123-130).
    static TEST_TRY: std::cell::Cell<(usize, u32)> = const { std::cell::Cell::new((0, 0)) };
}

/// Notes the `?` after `x` as the last that gave up (`TEST_TRY`). Apart and cold: `eval` has a
/// test of `in_test` and a call here on the way out with an error, and nothing else.
#[cold]
#[inline(never)]
fn note_test_try(x: &Expr) {
    TEST_TRY.with(|t| t.set((x as *const Expr as usize, crate::debug::expr_line(x))));
}

/// The `?` of `test`'s own body that `tried` names (the last `?` that gave up as the test ran,
/// by its expression's address and line): where it is, and what it follows, for the failure's
/// message. None when that `?` is another function's, or a lambda's in the test (it ended the
/// lambda, not the test), or its line is not known (FEEDBACK126.md, Q-2051; branch
/// feedback123-130).
fn test_own_try(test: &FnDef, tried: (usize, u32)) -> Option<(crate::value::Place, String)> {
    let (at, line) = tried;
    if at == 0 || line == 0 {
        return None;
    }
    let mut what = None;
    let mut bound = crate::client::Bound::of(std::iter::empty::<String>());
    crate::client::each_free(&test.body, false, &mut bound, &mut |m, _| {
        let crate::client::Met::Expr(Expr::Try(x)) = m else { return };
        if &**x as *const Expr as usize == at {
            what = Some(match &**x {
                Expr::Call(c, ..) => match &**c {
                    Expr::Ident(n, _) => format!("`{}(...)`", n),
                    Expr::Field(o, f, _) => match &**o {
                        Expr::Ident(m, _) => format!("`{}.{}(...)`", m, f),
                        _ => format!("`.{}(...)`", f),
                    },
                    _ => "the call before `?`".to_string(),
                },
                Expr::Pipe(_, c, _) => match &**c {
                    Expr::Ident(n, _) => format!("`| {}`", n),
                    Expr::Call(f, ..) => match &**f {
                        Expr::Ident(n, _) => format!("`| {}(...)`", n),
                        _ => "the pipe before `?`".to_string(),
                    },
                    _ => "the pipe before `?`".to_string(),
                },
                Expr::Ident(n, _) => format!("`{}`", n),
                _ => "the value before `?`".to_string(),
            });
        }
    });
    what.map(|w| (crate::value::Place::new(test.file.as_ref(), line), w))
}

impl Interp {
    /// A request's page states, each from its initializer, in order (one may read another): a
    /// request to Quillo's own addresses (a `server fn`'s call, live data) is for no page and has
    /// none. A program with none pays one test (FEEDBACK68.md; branch global-state).
    pub(crate) fn page_start(&mut self, req: &crate::server::HttpRequest) {
        // Where the browser's parser is starts at HTML for each request: a page whose markup lost
        // it keeps it lost to its end (`foreign::LOST`), and the worker's next page is another
        // document (coverage of 0.8.7, Q-1116; branch coverage-087).
        self.ns = crate::foreign::At::default();
        self.literals = 0;
        if self.page_states.is_empty() {
            return;
        }
        let path = req.url.split('?').next().unwrap_or("");
        if path.strip_prefix(self.base.as_str()).unwrap_or(path).starts_with("/_quillo/") {
            crate::value::page_begin(None);
            return;
        }
        crate::value::page_begin(Some(Vec::new()));
        let globals = self.globals.clone();
        // What they read of the request (`session()`, `url()`) is the request's: its path and
        // query, as a route's before its own parameters (FEEDBACK68.md, Q-985; branch pwa).
        self.pending_request = Some(crate::server::PendingRequest::of_url(&req.url));
        for (name, e, file) in self.page_states.clone().iter() {
            let was = std::mem::replace(&mut self.cur_file, file.clone());
            let v = self.eval(e, &globals);
            self.cur_file = was;
            let v = match v {
                Ok(v) if crate::confirm::held() && holds_function(&v) => {
                    eprintln!("quillo: the page's state `{}`: {}", name, PAGE_STATE_FN);
                    Value::Nil
                }
                Ok(v) => v,
                Err(Ctrl::Error(e)) => {
                    eprintln!("quillo: the page's state `{}`: {}", name, e);
                    Value::Nil
                }
                Err(_) => Value::Nil,
            };
            crate::value::page_put(&globals, *name, v);
        }
        self.pending_request = None;
        self.current_request = None;
    }
}

/// Under a `quillo.confirmed`, a page's state holds no function. Every file reads it without taking
/// it (a page state is the page's, not a file's name to take), so the main file's `state reader =
/// read_file` was called by a taken file confirmed for nothing, and read `.env` as the main file,
/// as its `let reader` was before a name had to be taken (FEEDBACK83.md, Q-1300, found fixing the
/// review of 2a1d3f7; branch feedback82-85). Its value goes to the browser as data anyway, where a
/// function is a text. Said where it is set, and the state is null.
const PAGE_STATE_FN: &str = "under quillo.confirmed a page's state holds no function (every file reads it without taking it, and a function in it would reach what the file that wrote it was confirmed for): keep the function in a `let` or `fn`, and take it by name where it is used";

/// Whether `v` is or holds a function: a closure, a component, a builtin. Without recursion, as a
/// value may be nested deeper than a stack goes.
fn holds_function(v: &Value) -> bool {
    let mut todo: Vec<&Value> = vec![v];
    while let Some(v) = todo.pop() {
        match v {
            Value::Func(_) | Value::Builtin(..) => return true,
            Value::List(xs) => todo.extend(xs.iter()),
            Value::Map(m) => todo.extend(m.values()),
            Value::Err(inner, ..) => todo.push(inner),
            _ => {}
        }
    }
    false
}

/// A page state read or set where no page is being made: a job, a timer, a channel's handler, a
/// `server fn` (FEEDBACK68.md; branch global-state).
fn no_page(name: &str, line: u32) -> Ctrl {
    Ctrl::Error(Box::new(QuilloError::new(format!("`{}` is the page's state, and this runs for no page: pass it as an argument", name), line)))
}

/// A name read that gives no value: unknown, or a page state where no page is made.
#[cold]
#[inline(never)]
fn name_missing(name: &str, line: u32, page_state: bool) -> Ctrl {
    if page_state {
        no_page(name, line)
    } else {
        undefined(name, line)
    }
}

fn undefined(name: &str, line: u32) -> Ctrl {
    Ctrl::Error(Box::new(QuilloError::new(format!("unknown name `{}`{}", name, crate::error::removed_note(name)), line)))
}

/// How strictly a pattern compares values. Query strings, form fields and
/// headers arrive as text, so `Lenient` lets `int` match "42" (binding 42).
/// `Request` is lenient for every request field except `json`.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Strict,
    Lenient,
    Request,
    /// A request's `json` field: strict as `Strict` is, and a record in it made by the request's
    /// walk (`record::make`, held to its limit), where `Strict` alone is the program's own `match`,
    /// made as 0.8.8 made it (`record::make_program`) (FEEDBACK75.md, Q-1080's review; branch
    /// feedback75).
    Json,
}

pub struct Interp {
    pub globals: Env,
    // Set while the program loads, then only read: shared by every handle
    // on the program (`fork`), which is then a few reference counts.
    pub routes: Arc<Vec<Arc<RouteDef>>>,
    pub base_dir: Arc<Path>,
    /// What `use`, `mount` and `service` paths count from, for a main file that is a link: the
    /// folder of the file it leads to; empty, `base_dir` (see `src_dir()`).
    src_dir: Arc<Path>,
    pub(crate) loaded: Arc<HashSet<PathBuf>>,
    /// The Rust files a `use` has taken every name of, where the names are the program's
    /// (FEEDBACK55.md, Q-816; branch feedback55).
    rust_whole: Arc<HashSet<PathBuf>>,
    /// What each file's names are called in the program (src/modules.rs).
    pub(crate) links: Arc<crate::modules::Links>,
    /// Files of programs this one mounts or calls as services: watched
    /// with its own (`--watch`), but not its own, so a file both `use`
    /// is still run here (FEEDBACK4.md, Q-040; branch bank-fixes).
    pub(crate) watched: Arc<HashSet<PathBuf>>,
    /// The program's files as written, where a link is on their way (see `note_link`).
    pub(crate) via_links: Arc<HashSet<PathBuf>>,
    pub shared: Arc<Shared>,
    /// The services this version of the program loaded (see `shared::Services`).
    pub(crate) services: Arc<crate::shared::Services>,
    /// The chained retries this interpreter's code runs in (`service::ChainCell`): none until it enters
    /// one (FEEDBACK89.md, Q-1394; branch feedback86-89).
    pub(crate) chain: Option<Arc<crate::service::ChainCell>>,
    /// Calls in progress on this thread, to stop runaway recursion cleanly.
    pub(crate) depth: usize,
    /// The quotient of two ints a pipe is passing on, for `floor` to make in ints (`eval_pipe`):
    /// for the pipe's own call to take as it begins (`pipe_div`), then for the call itself, set
    /// just before it and taken by it (`exact_div`), so that no argument, inner or later call
    /// sees it (found in review).
    pipe_div: Option<Box<ExactDiv>>,
    exact_div: Option<Box<ExactDiv>>,
    /// The `range(...)` a call of `map`, `filter` or `sum` reads in place of its list: set just
    /// before that call, taken by the builtin as it begins (FEEDBACK109.md, Q-1709; branch
    /// feedback107-109).
    pub(crate) range_arg: Option<Box<Ints>>,
    /// The file of the function running, and of the one that called it:
    /// a run-time error is told where it happened (see `enter_call`).
    pub(crate) cur_file: Option<Arc<str>>,
    caller_file: Option<Arc<str>>,
    /// Calls and loop steps left before a sandboxed script is stopped
    /// (`run_script`); `u64::MAX` everywhere else.
    pub(crate) fuel: u64,
    /// Effects the running code may use, and the `with` function that limited them.
    pub(crate) allowed: crate::ast::Effects,
    /// While a sandboxed script runs: its outermost scope, the effects
    /// the program had (see `script_mask`), and when it is stopped with the
    /// milliseconds that says (`run_script`'s `timeout`; FEEDBACK75.md, Q-1055;
    /// branch feedback75).
    pub(crate) script: Option<(Env, crate::ast::Effects, std::time::Instant, u64)>,
    /// The runs of the sandboxed scripts this handle is running, the innermost last (each its
    /// world's address, `script::run_of`): a function one made runs only while its run is here.
    /// On the handle, a request's own: requests take turns on a thread, and a list kept for the
    /// thread let one request's script end another's run (Q-1274, found reviewing the trusted CSS
    /// of FEEDBACK79.md's Q-1250, in its review; branch feedback72-81).
    pub(crate) script_runs: Vec<u64>,
    /// Whether the code running is a helper the program gave a script (`helper_called`), not the
    /// script's own: what a script's function gives back to it is made plain (`script_call`)
    /// (Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's Q-1250, in its review; branch
    /// feedback72-81).
    pub(crate) in_helper: bool,
    pub(crate) restrictor: Option<Arc<FnDef>>,
    /// The running request's route's `with`, for what its answer runs after the body: a
    /// stream's function, deferred parts (branch feedback40-43).
    pub(crate) route_limit: Option<Arc<FnDef>>,
    /// Names of `server fn`s, callable from the browser.
    pub server_fns: Arc<Vec<String>>,
    /// What the program set about its site (see `site::Site`).
    pub site: Arc<crate::site::Site>,
    /// The current request's tenant, once worked out (`None` until then).
    pub tenant: Option<Option<Arc<str>>>,
    /// The current request's id (`x-request-id`, given or made), which calls
    /// to services pass on (src/service.rs).
    pub request_id: Option<Arc<str>>,
    /// When the service call being answered must be done by: its caller's
    /// time left, which calls it makes in turn may wait no longer than
    /// (FEEDBACK6.md, Q-056; branch feedback6-fixes).
    pub deadline: Option<std::time::Instant>,
    /// Whether the program named the tenant (`with_tenant`), rather than a
    /// request's host: only then may its database be made.
    pub tenant_named: bool,
    /// This request asked a tenant's database that is not there (see `tenant_backend`).
    pub no_such_tenant: bool,
    /// The current request's body when it carries files (see `upload`).
    pub upload_body: Option<Arc<[u8]>>,
    /// Authentic multipart file records parsed for the current request (`F98-3`).
    pub upload_files: Option<Arc<Vec<Value>>>,
    /// `Set-Cookie` lines for the response being made (see `session`).
    pub set_cookies: Vec<String>,
    /// The request's session, once read or set.
    pub session: Option<Value>,
    /// Its hidden id, once read or made; `Some(None)` once it ended (see `session::session_id`).
    pub(crate) session_id: Option<Option<Arc<str>>>,
    /// When the session set in this request ends, where the program gave it a `max_age`; None
    /// until one is set here (see `session::given_life`; FEEDBACK56.md, Q-859; branch feedback56).
    pub(crate) session_ends: Option<Option<u64>>,
    /// The answer read who the visitor is, from a cookie: one visitor's, for caches to keep
    /// apart (FEEDBACK31.md, Q-391; branch feedback27-35-fixes).
    pub visitor_read: bool,
    /// The route that answered is tagged `offline` (`route offline GET /menu`): its page is marked
    /// for Quillo's service worker to keep; taken by `handle` (FEEDBACK67.md, B.2; branch pwa).
    pub(crate) offline_page: bool,
    /// The answer read who the visitor is other than through the session (`cookie()`, the
    /// request's headers or cookies, a program's own rule): an offline route's page is then not
    /// kept for offline at all, where one that read only `session()` is kept for that session
    /// alone (FEEDBACK67.md, B.2, review; branch pwa).
    pub(crate) visitor_other: bool,
    /// The session `session()` read, named for Quillo's service worker, and when it ends, taken
    /// while the request is there to read it from: in a program with offline routes only
    /// (`session::offline_tag`; FEEDBACK67.md, B.2, review; branch pwa).
    pub(crate) offline_seen: Option<(Option<String>, Option<u64>)>,
    /// The answer was made in the visitor's language: it varies by what chose it
    /// (FEEDBACK55.md, Q-886; branch feedback55).
    pub locale_read: bool,
    /// A request is being answered, the parts made after its route (a stream, a deferred
    /// part) included: code here runs for someone (see `wt::reach`).
    pub answering: bool,
    /// The locale the code runs in, once worked out (see `i18n`).
    pub locale: Option<Arc<str>>,
    /// Every statement the program has loaded, for the browser compiler.
    pub program: Arc<Vec<Arc<Vec<Stmt>>>>,
    /// The file each of `program`'s statement lists was read from, by the list's address: a
    /// `let` keeps none, and a file of `let`s alone names no file otherwise (FEEDBACK108.md,
    /// Q-1691's third review; branch feedback107-109).
    pub(crate) program_files: Arc<std::collections::HashMap<usize, Arc<str>>>,
    /// The browser bundle (`/_quillo/quillo.js`), built after loading; in
    /// development, made when first asked for (see `client_js`).
    pub client_js: Arc<String>,
    client_lazy: Arc<std::sync::OnceLock<Arc<String>>>,
    /// What the browser's compiler knows of the whole program, found once (`client::known`;
    /// FEEDBACK147.md, Q-2317; branch known-once).
    pub(crate) client_known: Arc<crate::client::KnownOf>,
    /// A hash of the bundle's text, kept with it (see `client_js_hash`).
    client_hash: Arc<std::sync::OnceLock<String>>,
    /// Whether the program names `db.atomic` (then transactions it left
    /// prepared are looked after: see `db::recover`). Noted as the files are
    /// read: it was found by printing the whole program as text and searching
    /// that, 17 ms of every reload (FEEDBACK15.md, Q-098; branch dev-maps-once).
    pub uses_atomic: bool,
    /// The request being handled, visible as `request` inside `server fn`s.
    pub current_request: Option<Value>,
    /// The request being handled, when its map has not been made yet (see
    /// `RouteDef::uses_request`): made on first use by `request_value`.
    pub(crate) pending_request: Option<crate::server::PendingRequest>,
    /// The request being answered, and whose a kept value of it is once that was asked (see
    /// `Asked`, `Interp::who`).
    pub(crate) asked: Option<crate::server::Asked>,
    pub(crate) who: Option<u64>,
    /// State of the components being rendered, innermost last, with the
    /// `live(...)` subscriptions of each.
    islands: Vec<(Map, Map)>,
    /// The program's page states (`state cart = []` at the top) and their initializers, in
    /// order: each request for a page starts with its own (FEEDBACK68.md; branch global-state).
    /// Each with the file it is written in, which its initializer runs as: a taken file's
    /// reached what the main file was confirmed for (FEEDBACK83.md, Q-1300, found in review 2;
    /// branch feedback82-85).
    pub(crate) page_states: Arc<Vec<(Sym, Expr, Option<Arc<str>>)>>,
    /// The value of the `<select>` whose start tag is being written, then what its options are
    /// rendered against (see `render_option_into`; FEEDBACK55.md, Q-758; branch feedback55).
    select_pending: Option<Value>,
    select_want: Option<SelectWant>,
    /// Where each component being rendered keeps its states, innermost last, to read them as its
    /// first render leaves them; and the states a second render of one starts with, with how deep
    /// it is (see `render_again`; FEEDBACK55.md, Q-770; branch feedback55).
    island_scopes: Vec<(usize, Env, Option<Value>)>,
    island_scopes_at: Vec<usize>,
    /// Rendering inside `<svg>` (and not in a `<foreignObject>` there): a component's root is its
    /// own island (see `island_wrap`; FEEDBACK55.md, Q-763; branch feedback55).
    in_svg: bool,
    /// Where the browser's parser is as the page is written, HTML, SVG or MathML (see
    /// `crate::foreign`): followed only inside `<svg>` and `<math>`, for a `<script>` whose text
    /// the parser reads as markup there. Not `in_svg`, which is where a component stands
    /// (FEEDBACK71.md, Q-969; branch security).
    ns: crate::foreign::At,
    /// How many HTML literals are being rendered, one in another: none around the page's own, at
    /// whose end a page that lost the parser's place goes back to HTML (`page_back_to_html`;
    /// coverage of 0.8.7, Q-1116; branch coverage-087).
    literals: u32,
    /// An error value shown in markup was said in the log for this request (`error_shown`; again
    /// after each request and each top-level `print`, not each literal: a list of rows made by a
    /// helper said it once a row, found in review), and the component being rendered, which the
    /// log names (FEEDBACK81.md, Q-1272; branch feedback72-81).
    pub(crate) err_shown: bool,
    rendering: Option<Arc<FnDef>>,
    /// Components marked by comments so far (see `island_wrap`), and those of them that run by
    /// themselves: what an island around them says (FEEDBACK61.md, Q-892; branch feedback61).
    marked: (usize, usize),
    state_again: Option<(usize, Map)>,
    /// While the server renders a component: its code also runs in the
    /// browser, where `http.*` calls are made (see src/fetch.rs). A
    /// `server fn` it calls runs on the server, and clears it.
    pub(crate) in_component: bool,
    /// The next call's arguments were made from a request to its parameters' types
    /// (`server::take_args`, the request's full walk): that call's `bind_args` takes this and does
    /// not check them again, 0.8.8's walk of a deep valid union being exponential. Its defaults
    /// are checked as ever. Set just before the call and cleared after it, so a call that binds
    /// nothing leaves no other call unchecked (FEEDBACK75.md, Q-1080, found in review; branch
    /// feedback75).
    pub(crate) args_made: bool,
    /// While a `live` loader runs: the topics (tables, globals) it reads.
    pub reads: Option<std::collections::HashSet<String>>,
    /// The code read the request (its session, cookies, headers): what it
    /// made is this viewer's (FEEDBACK2.md, Q-028; branch feedback6-fixes).
    pub read_request: bool,
    /// A `live` run is under way, in `unwatched` too; and it acted (see `viewcache::Kind::Acts`):
    /// what it made goes to no one else (FEEDBACK55.md, Q-888; branch feedback55).
    pub in_run: bool,
    pub acted: bool,
    /// The subscription the last `live(...)` call set up, for `state`.
    pub last_live: Option<Value>,
    /// Open `db.transaction`s, and changes to announce when they commit.
    pub tx_depth: usize,
    pub pending: Vec<String>,
    /// The same topics as `pending`, as the program wrote them (before the
    /// tenant and mount point are added): what a service sends back.
    pub(crate) pending_raw: Vec<String>,
    /// While answering another service's call: the topics announced, sent
    /// back with the answer for the caller to announce to its own pages
    /// (FEEDBACK4.md, Q-038; branch bank-fixes).
    pub(crate) published: Option<Vec<String>>,
    /// Open SQLite transactions. SQLite has one connection, shared by every
    /// request, so while one is open the lock is kept (see `unlocked`).
    pub sqlite_tx: usize,
    /// Transactions running here that take an error a statement drops: the first such
    /// error, which rolls the innermost back (FEEDBACK27.md, Q-332; branch feedback27-35-fixes).
    pub catching_drops: usize,
    pub dropped: Option<Value>,
    /// The Postgres connection this request's `db.transaction` holds.
    pub pg_tx: std::sync::Mutex<Vec<crate::db::TxConn>>,
    /// This program's database (SQLite or a Postgres pool), opened on first use.
    pub db: Arc<std::sync::Mutex<Option<crate::db::DbSlot>>>,
    /// Bumped whenever `db` changes, so `backend(it)` avoids locking `db` on every SQL call.
    pub(crate) db_gen: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) db_fast: (u64, Option<Arc<crate::db::Backend>>),
    pub(crate) scan_fast: Option<(crate::sql::Dialect, ThinStr, Arc<crate::sql::Scan>)>,
    db_default_ptr: usize,
    /// Databases besides `db` (`db.connect`): each with its label for live
    /// updates, shared by the program's forks.
    pub(crate) db_conns: Arc<std::sync::Mutex<Vec<(String, crate::db::DbSlot)>>>,
    /// The ones of them the program declares (`database analytics = ...`), shared as they are.
    pub(crate) declared: Arc<crate::db::Declared>,
    /// The databases of the transactions open in this request (`db::TxOn`).
    pub(crate) tx_on: Vec<crate::db::TxOn>,
    /// The connection a `db` function was just called on (`analytics.query`),
    /// taken by the function as it starts.
    pub(crate) db_on: Option<usize>,
    /// The request (its number) that last wrote to a database: its reads go
    /// to the primary, not a replica, so it sees what it wrote.
    pub(crate) wrote_req: Option<usize>,
    /// While a page is prefetched (a link pointed at, before it is clicked):
    /// set when the code tried to change something, which stopped it (see
    /// `no_writes`). Shared with what it runs in parallel.
    pub(crate) prefetching: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Its requests run as prefetches do, changing nothing: the version a save replaced, rendering
    /// a page for the print it is compared by (FEEDBACK54.md, found in review; branch hmr).
    pub(crate) read_only: bool,
    /// Set when a request that may change something does: the guard's own list of what
    /// changes things, so that a page kept for a click can be let go (FEEDBACK22.md, Q-177;
    /// branch feedback22-fixes).
    pub(crate) changed: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Tenant databases whose function (`db.open((tenant) => ...)`) is
    /// running, which may not use them itself.
    pub(crate) db_resolving: Vec<usize>,
    /// Why the function picking a tenant's database failed, when it was by
    /// using that database (said even if the function went on regardless).
    pub(crate) db_loop: Option<String>,
    /// Where this program is mounted ("" at the root, "/notes" under `mount`).
    /// Root-relative links, redirects and browser URLs get it as a prefix.
    pub base: String,
    /// Programs mounted under a path prefix: `mount /notes = "notes.qwe"`.
    pub mounts: Vec<(String, Interp)>,
    /// Services with a prefix that run elsewhere: their routes are passed
    /// on to them (`service /shop = "shop.qwe"`, src/service.rs).
    pub remote_mounts: Vec<(String, String)>,
    /// The files of those services, for the program's API to describe their routes
    /// (FEEDBACK32.md, Q-397; branch feedback27-35-fixes).
    pub remote_sources: Vec<(String, PathBuf)>,
    /// Loaded as a service (src/service.rs): its server fns are called by
    /// other services, signed, never by browsers (`/_quillo/rpc`).
    pub is_service: bool,
    /// Set when a reload has replaced this version of the program (shared by
    /// its forks): a job of it still running ends at its next `sleep`, so the
    /// new version's starts (FEEDBACK12.md, Q-082; branch feedback12-fixes).
    pub(crate) retired: Arc<std::sync::atomic::AtomicBool>,
    /// The sequence numbers the running live loader's own writes were given:
    /// what it wrote and also read does not wake it again (FEEDBACK13.md,
    /// Q-090; branch feedback13-fixes).
    pub(crate) own_seqs: Vec<u64>,
    /// In a template string written straight in `print(...)`.
    printing: bool,
    /// What `in_place_call` gave back is already where it goes.
    stored: bool,
    /// Statement position `db.exec(...)` whose `{ changes, last_id }` result is discarded.
    pub(crate) exec_discard: bool,
    /// This program's, for compiled loops (src/jitloop.rs): new for each one loaded, the
    /// same in a fork, so code made for one program's loop is never another's.
    pub(crate) code_id: u64,
    /// Whether a program's last statement gives its value, as `load_source` returns it.
    keep_last: bool,
    /// The long text last read by index, and what a short one needed.
    text: Option<TextIndex>,
    text_small: Option<Vec<u32>>,
    /// Running a scheduled job or a tick, not a request: its `sleep` ends at a
    /// stop or a reload (FEEDBACK12.md, Q-081 and Q-082; branch feedback12-sleep).
    pub(crate) in_job: bool,
    /// The `parallel` call this runs a function of, once another of its functions failed: this
    /// one stops at its next step (see `Stop`).
    pub(crate) stop: Option<Arc<Stop>>,
    /// A service's own `.env`, beside its file (FEEDBACK9.md, Q-071; branch
    /// feedback9-fixes). The app's is in the process's environment.
    pub env_file: Arc<std::collections::HashMap<String, String>>,
    /// The services the program declares, and the checks it adds with
    /// `ready`, for `/_quillo/ready` (FEEDBACK10.md, Q-076; branch
    /// feedback10-fixes).
    pub declared_services: Arc<Vec<String>>,
    /// How calls from other services are taken (`accept_calls`), and which callers each
    /// `server fn ... for [...]` takes (FEEDBACK38.md, Q-458 and Q-460; branch feedback36-39).
    pub accept: Option<crate::svcauth::Shared>,
    pub fn_callers: Arc<std::collections::HashMap<String, Vec<String>>>,
    /// The program's MCP door over HTTP, `/_quillo/mcp`, when it has tools and is not run as a
    /// service: its tools as the checker read them, shared by its forks (FEEDBACK56.md, C.2;
    /// branch feedback56).
    pub(crate) mcp: Option<Arc<crate::mcp::Door>>,
    /// A tool's call at the MCP door that may ask its user (`confirm`, `about`), while it runs:
    /// what was answered, and what it changed, so that a question after a change is refused
    /// (FEEDBACK56.md, Part E; branch feedback56). None everywhere else.
    pub(crate) asking: Option<Box<crate::mcp::Asking>>,
    /// A tool's call runs (`mcp::answer_tool`), here or in a fork of it. With no `asking`, a
    /// question its code reaches anyway, through a function `quillo check` cannot follow (a
    /// `locale_from` rule), is refused: it had been answered as outside any tool's call, `confirm`
    /// true, a yes nobody gave (FEEDBACK56.md, found in the coverage review; branch feedback56).
    pub(crate) in_tool: bool,
    /// The request is a call's on stdio (`quillo mcp`): `request` for its code, and nothing that
    /// a request from a browser would run, a `locale_from` rule (FEEDBACK63.md, Q-927; branch
    /// cache-and-migrate).
    pub(crate) stdio_request: bool,
    /// Run as a service (`--as-service`): its tools, which its app's door lists as its own and
    /// passes the calls of on to it, signed (FEEDBACK56.md, Part F; branch feedback56). None
    /// everywhere else, and for a service with none.
    pub(crate) offered_tools: Option<Arc<Vec<crate::mcp::Tool>>>,
    pub ready_checks: Arc<Vec<(String, Value)>>,
    /// The command components' styles go through (`style_with`; FEEDBACK11.md,
    /// Q-079; branch feedback11-fixes).
    pub style_with: Option<String>,
    /// Or the function they go through (FEEDBACK37.md, Q-455; branch feedback36-39).
    pub style_with_fn: Option<Value>,
    /// The stream `send` writes to, while a `stream`'s function runs.
    pub(crate) stream_out: Option<crate::stream::Out>,
    /// The function of the streamed answer `handle` just made, for the
    /// server to run once it has sent the head (see `streams_direct`).
    pub(crate) pending_stream: Option<crate::stream::Pending>,
    /// Set by the server: `handle` leaves a streamed answer's function to it,
    /// rather than make the whole answer first.
    pub(crate) streams_direct: bool,
    /// For a mounted program, set by the program mounting it for each request: the headers that
    /// program's `site_headers` give the path, below its own rules, so that its page lets Quillo's
    /// scripts through the mounting program's policy too (FEEDBACK75.md, Q-1087, review; branch
    /// feedback75).
    pub(crate) parent_rules: Option<Arc<Vec<(String, Option<String>)>>>,
    /// What each program it mounts is given (`parent_rules`), kept by its prefix where no rule of
    /// this program's lies deeper than the prefix, so the same for every path under it: made once,
    /// not for each request (FEEDBACK75.md, Q-1087, review; branch feedback75).
    pub(crate) mount_rules: Vec<(String, Arc<Vec<(String, Option<String>)>>)>,
    /// The program's own types (`type User = { ... }`: src/record.rs).
    pub(crate) types: Arc<crate::record::Types>,
    /// Browser libraries, by the name the program calls each: `client
    /// "https://.../chart.umd.min.js" use Chart` (branch js-libraries).
    pub(crate) js_libs: Arc<std::collections::BTreeMap<String, crate::client::JsLib>>,
    /// Whether a method's receiver may be the page's: the program has a `client` library, or a
    /// file of it names one of the browser's roots bare (`localStorage`, `URL`;
    /// `check::names_browser_root`). Set as each file is loaded, before it runs; where it is not
    /// set, a method call asks nothing more than it did (FEEDBACK124.md, Q-2014; branch
    /// feedback123-130).
    pub(crate) page_names: bool,
    /// Whether the response being made has a component island, and so
    /// needs the browser bundle.
    pub rendered_island: bool,
    /// This answer's nonce, written on each island the server writes and in the page's loader: the
    /// runtime takes up only islands that carry it, so markup a program or a visitor put in with a
    /// `data-qi` is no island (FEEDBACK51.md, Q-667; branch feedback86-89). Kept as the attribute,
    /// ` data-qn="…"` (`server::island_nonce`); made at the answer's first island, let go as the next
    /// request starts.
    pub island_nonce: Option<crate::server::IslandNonce>,
    /// The markup the program made while it loaded with an island in it (`server::LoadKept`), whose
    /// load nonce each answer writes as its own; `None` for a program with none, which pays nothing
    /// for it. The interpreter's own, made again at each load, copied by a fork, so the answer
    /// making it, and no other, is the one it writes for (the fourth review of slice W1;
    /// FEEDBACK51.md, Q-667; branch feedback86-89).
    pub(crate) load_kept: Option<Arc<crate::server::LoadKept>>,
    /// And one whose component listens to scrolls (`data-sc`), which the page's loader takes up on
    /// a scroll (FEEDBACK72.md, Q-1010; branch feedback72-81).
    pub scroll_island: bool,
    /// What the page's `page_head` calls said, for its head once it is made, and how deep the
    /// render is for them (see src/head.rs; FEEDBACK84.md, Q-1320, Q-1321; branch feedback82-85).
    pub(crate) page_head: Option<Box<crate::head::Head>>,
    /// The head the page went out with, for a part sent later (src/defer.rs).
    pub(crate) head_sent: Option<Box<crate::head::Head>>,
    pub(crate) head_depth: i32,
    /// The components this request's page was rendered with: the browser
    /// loads a bundle of those (and what they use) alone.
    pub island_names: Vec<String>,
    /// Styles that ran with no element to carry their mark (see `style_noop`).
    pub styles_used: Vec<String>,
    /// The page's waiting components, rendered again after it (src/defer.rs;
    /// branch defer), the deferred states of the island rendering now, and the
    /// states a second render takes as they were.
    pub(crate) deferred: Vec<crate::defer::Deferred>,
    island_defers: Vec<String>,
    state_preset: Option<Map>,
    /// Bundles for sets of components, by their names: (hash, script).
    /// Shared by every handle on the program, made again when it loads.
    pub bundles: Arc<std::sync::Mutex<crate::client::Bundles>>,
    /// What the instances of this program share of its browser code, when it runs as several
    /// (`--instances`; FEEDBACK130.md, Q-2131 and Q-2135; branch feedback123-130). Given before
    /// the program is loaded.
    pub client_pool: Option<Arc<crate::client::Pool>>,
    /// A service loaded by one of several instances: its parse is that instance's, as the
    /// program's is (`parse_owner`; FEEDBACK130.md, Q-2136; branch feedback123-130).
    pub(crate) of_several: bool,
    /// Components' and views' own CSS, and the pages' sheets made of it.
    pub styles: Arc<std::sync::Mutex<crate::styles::Styles>>,
    /// A buffer lent to the renderer for building attribute values.
    spare: Held,
    /// What views rendered, shared by the workers (see `viewcache`).
    pub view_cache: Option<Arc<Mutex<crate::viewcache::ViewCache>>>,
    /// The renders being cached, innermost last: what each has read.
    tracks: Vec<crate::viewcache::Track>,
    /// The calls in progress, while a debugger is attached (src/debug.rs).
    pub(crate) trace: crate::debug::Trace,
    /// Running under `quillo test`: collects `test fn` declarations into `tests`, skips browser
    /// bundle compilation, disables network and live databases (`FEEDBACK106`).
    pub test_mode: bool,
    /// Currently executing inside a `test fn` body.
    pub in_test: bool,
    /// Collected `test fn` closures when `test_mode` is true, in declaration order.
    pub tests: Vec<Arc<Closure>>,
}

/// Deepest call nesting allowed before a "too much recursion" error.
pub const MAX_DEPTH: usize = 10_000;

/// What stops a prefetched page that would change something; the server
/// answers it "not prefetched" and does not log it.
pub const PREFETCH_REFUSED: &str = "not while the page is prefetched";

/// What a `parallel` function is stopped with once another has failed (see `Stop`).
pub const PARALLEL_STOPPED: &str = "stopped: another function given to `parallel` failed";

/// A `parallel` call, for its functions: once one fails, the others stop at their next step (a
/// call, a loop's round, the end of a `sleep`), as the guide says, where they all ran to their
/// end and kept what they wrote (FEEDBACK55.md, Q-804; branch feedback55). Inside another
/// `parallel`'s function, that call's stop is this one's too.
pub(crate) struct Stop {
    now: std::sync::atomic::AtomicBool,
    up: Option<Arc<Stop>>,
}

impl Stop {
    pub(crate) fn stopped(&self) -> bool {
        self.now.load(std::sync::atomic::Ordering::Relaxed) || self.up.as_ref().is_some_and(|u| u.stopped())
    }
}

/// A test's deadline (`Interp::test_deadline`), ended as it drops: its watchdog stops waiting
/// (FEEDBACK107.md, Q-1597; branch feedback107-109).
pub struct TestDeadline {
    done: Arc<(Mutex<bool>, std::sync::Condvar)>,
    timed_out: Arc<std::sync::atomic::AtomicBool>,
}

impl TestDeadline {
    /// Whether the test ran past its deadline, and was stopped.
    pub fn timed_out(&self) -> bool {
        // And stopped by it: a test that returned as the watchdog fired is its own result.
        self.timed_out.load(std::sync::atomic::Ordering::SeqCst) && crate::testing::STOP_SEEN.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for TestDeadline {
    fn drop(&mut self) {
        let (lock, cv) = &*self.done;
        *lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        cv.notify_all();
        crate::testing::TEST_STOPPED.store(false, std::sync::atomic::Ordering::SeqCst);
        crate::testing::STOP_SEEN.store(false, std::sync::atomic::Ordering::SeqCst);
        crate::httpd::OVER_TIME.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A source file's absolute path, as the parser records it on what it
/// parses (see `FnDef::file`).
/// Programs parsed, by file, with a hash of the text each was parsed from: a
/// reload under --watch parses only the files that changed, not a 4 MB kit
/// file again (FEEDBACK15.md, Q-098; branch dev-maps-once). One parse is kept
/// per file: a file's new text replaces its old parse.
///
/// And per instance, where a program runs as several (`Interp::parse_owner`; FEEDBACK130.md,
/// Q-2136; branch feedback123-130): the third field is whose the parse is, 0 for anyone's.
/// One parse for all the instances was one count of references for each function and each
/// shared piece of the program, written by every instance's thread at every call, so the
/// instances took turns at the memory it is in: a request that computes took twice as long
/// with two instances busy as with one (measured: 27 ms alone, 54 ms each with two at once,
/// 77 ms with four).
static PARSED: Mutex<Vec<(Arc<str>, u64, usize, Arc<Vec<Stmt>>)>> = Mutex::new(Vec::new());

/// A file parsed, its names as `names` says they are called in the program (src/modules.rs).
/// And the tables with a rule it takes from other files (`tables`; FEEDBACK114.md, question 11;
/// branch feedback114-q11): part of what a kept parse is kept by, as a table that gains or
/// loses a rule in its own file changes the doors of the files that take it.
///
/// `owner` is the instance the parse is for (0 where a program is not run as several): it takes
/// a parse made for no one (the first to ask does: `parse_kept`'s, read before any load), and
/// no other instance's.
fn parse_cached(owner: usize, src: &str, abs: Option<Arc<str>>, file: &str, names: Option<&std::collections::HashMap<String, String>>, tables: Option<&std::collections::HashMap<String, (bool, bool)>>) -> Result<Arc<Vec<Stmt>>, QuilloError> {
    let hash = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        src.hash(&mut h);
        let mut renamed: Vec<_> = names.iter().flat_map(|m| m.iter()).collect();
        renamed.sort();
        renamed.hash(&mut h);
        if let Some(tables) = tables {
            let mut seen: Vec<_> = tables.iter().collect();
            seen.sort();
            seen.hash(&mut h);
        }
        h.finish()
    };
    if let Some(abs) = &abs {
        let mut kept = PARSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let own = kept.iter().position(|(p, h, of, _)| p == abs && *h == hash && *of == owner);
        if let Some(at) = own.or_else(|| kept.iter().position(|(p, h, of, _)| p == abs && *h == hash && *of == 0)) {
            let stmts = kept[at].3.clone();
            if kept[at].2 != owner {
                // Anyone's parse becomes this instance's, in place of the one it had of the
                // file: a reload's scan parses for no one again, and what each instance took
                // at the load before would stay otherwise, one more parse at every reload.
                kept[at].2 = owner;
                kept.retain(|(p, h, of, _)| p != abs || *of != owner || *h == hash);
            }
            return Ok(stmts);
        }
    }
    let mut stmts = Parser::new(src).in_file(abs.clone()).with_tables(tables).parse_program().map_err(|e| e.in_file(file))?;
    if let Some(names) = names {
        crate::privacy::rename_as(&mut stmts, names, "a name another file has too").map_err(|e| e.in_file(file))?;
    }
    let stmts = Arc::new(stmts);
    if let Some(abs) = abs {
        let mut kept = PARSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        kept.retain(|(p, _, of, _)| *p != abs || *of != owner);
        kept.push((abs, hash, owner, stmts.clone()));
    }
    Ok(stmts)
}

/// A file parsed as a program's load parses it, and kept for that load: what `quillo run` reads
/// of a program's reach before it loads is not parsed twice (FEEDBACK83.md, Q-1300; branch
/// feedback82-85).
pub(crate) fn parse_kept(src: &str, full: &Path) -> Option<Arc<Vec<Stmt>>> {
    parse_cached(0, src, source_path(full), &full.display().to_string(), None, None).ok()
}

fn source_path(file: &Path) -> Option<Arc<str>> {
    let p = std::fs::canonicalize(file).ok()?;
    Some(Arc::from(p.display().to_string()))
}

pub fn lit_value(l: &Lit) -> Value {
    match l {
        Lit::Nil => Value::Nil,
        Lit::Bool(b) => Value::Bool(*b),
        Lit::Int(n) => Value::Int(*n),
        Lit::Float(f) => Value::Float(*f),
        Lit::Dec(d) => Value::Dec(*d),
        Lit::Str(s) => Value::Str(s.clone()),
    }
}

pub fn type_name_matches(t: &str, v: &Value) -> bool {
    match t {
        "any" => true,
        "int" => matches!(v, Value::Int(_)),
        "float" => matches!(v, Value::Float(_)),
        "dec" => matches!(v, Value::Dec(_)),
        "num" => matches!(v, Value::Int(_) | Value::Float(_)),
        // Trusted CSS is a `str` (FEEDBACK79.md, Q-1250; branch feedback72-81).
        "str" => matches!(v, Value::Str(_) | Value::Css(_)),
        // Text that is a date, not a date-time (FEEDBACK13.md, Q-093; branch open-fixes).
        "date" => matches!(v, Value::Str(s) | Value::Css(s) if crate::dates::parse_date(s).is_some()),
        // Money every `money` function takes (FEEDBACK50.md, Q-621; branch feedback50-fixes).
        "money" => crate::money::is_money(v),
        "bool" => matches!(v, Value::Bool(_)),
        "list" => matches!(v, Value::List(_)),
        "map" => matches!(v, Value::Map(_)),
        "html" => matches!(v, Value::Html(_)),
        "fn" => matches!(v, Value::Func(_) | Value::Builtin(..)),
        "response" => matches!(v, Value::Response(_)),
        _ => false,
    }
}

/// Whether `v` is of type `ty`, as a builtin type: the program's own types
/// are known to `Interp::fits`.
pub fn type_matches(ty: &Ty, v: &Value) -> bool {
    (ty.optional && matches!(v, Value::Nil)) || ty.names.iter().any(|n| type_name_matches(n, v))
}

/// `list<T>` and map shapes in a function's parameters and result are checked to the end as it
/// runs, as a record's fields are: under `--watch` (set with `platform::DEV`) and `quillo test`
/// (`Interp::new_for_test`) alone, so that a plain run pays a test of this for each typed
/// parameter and result. A flag of the process's, as `platform::DEV` and `db::TESTING` are: one
/// more field of `Interp`'s made every call slower (FEEDBACK108.md, Q-1605, the user's decision;
/// branch feedback107-109).
pub static SHAPES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether `ty` holds a `list<T>` or a map shape that `fits` takes as any list or map at the top
/// of an annotation (through the names it gives other types, not into records, which are checked
/// whole already): those `fits(.., true)` checks too, under `--watch` and `quillo test`
/// (FEEDBACK108.md, Q-1605; branch feedback107-109).
#[cold]
pub(crate) fn shaped(types: &crate::record::Types, ty: &Ty) -> bool {
    fn at(types: &crate::record::Types, ty: &Ty, depth: usize) -> bool {
        ty.elem.is_some()
            || ty.fields.is_some()
            || (depth < 8 && ty.names.iter().any(|n| types.get(n).map_or(false, |td| !td.is_record() && at(types, &td.ty, depth + 1))))
    }
    at(types, ty, 0)
}

/// A list or map a function's annotation was checked against to the end (`SHAPES`), known by
/// where it is held: the same list given again to the same parameter, or given back unchanged as
/// the same result, is not walked again. A loop calling `fn at(xs: list<Row>, i: int)` over 20,000
/// rows walked them at each call, 38 s where a plain run took 0.01 s (FEEDBACK108.md, Q-1605,
/// found in review; branch feedback107-109).
///
/// Held weakly, the list, the function and the type table alike: kept, 16 lists of 200,000 rows
/// stayed in memory (91 MB became 1.1 GB, found in the second review). A weak hold keeps the
/// place, so no other list is made there while it is here; a list freed is a miss (`alive`). And
/// a list is never changed in place while one is held: `Arc::get_mut` gives none, and
/// `Arc::make_mut` moves the list to a new place, which is checked again.
struct Shaped {
    value: Weakly,
    ty: *const Ty,
    def: std::sync::Weak<FnDef>,
    types: std::sync::Weak<crate::record::Types>,
}

/// A list or a map, held weakly (`Shaped`).
enum Weakly {
    List(std::sync::Weak<Items>),
    Map(std::sync::Weak<Map>),
}

impl Shaped {
    fn alive(&self) -> bool {
        let value = match &self.value {
            Weakly::List(w) => w.strong_count(),
            Weakly::Map(w) => w.strong_count(),
        };
        value > 0 && self.def.strong_count() > 0 && self.types.strong_count() > 0
    }

    fn is(&self, v: &Value, ty: &Ty, def: &Arc<FnDef>, types: &Arc<crate::record::Types>) -> bool {
        let same = match (&self.value, v) {
            (Weakly::List(w), Value::List(l)) => std::ptr::eq(w.as_ptr(), Arc::as_ptr(l)),
            (Weakly::Map(w), Value::Map(m)) => std::ptr::eq(w.as_ptr(), Arc::as_ptr(m)),
            _ => false,
        };
        same && std::ptr::eq(self.ty, ty) && std::ptr::eq(self.def.as_ptr(), Arc::as_ptr(def)) && std::ptr::eq(self.types.as_ptr(), Arc::as_ptr(types)) && self.alive()
    }
}

/// How many `Shaped` a thread keeps, the newest first.
const SHAPED_KEPT: usize = 16;

thread_local! {
    static SHAPED: std::cell::RefCell<Vec<Shaped>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// " (`email` is missing)": what a record lacks, after a mismatch.
pub(crate) fn because(why: &crate::record::Why) -> String {
    why.text().map_or(String::new(), |t| format!(" ({})", t))
}

impl Interp {
    /// Whether `v` is of type `ty`, records (src/record.rs) included.
    pub(crate) fn fits(&self, ty: &Ty, v: &Value) -> bool {
        crate::record::fits(&self.types, ty, v, false).is_ok()
    }
}

fn ty_text(ty: &Ty) -> String {
    ty.text()
}

/// A value as a decimal, for a `dec` pattern or record field: a decimal,
/// an int, numeric text ("12.50", from a query, a form or JSON) or a float
/// (a JSON number, through its shortest text).
pub fn as_dec(v: &Value) -> Option<Dec> {
    match v {
        Value::Dec(d) => Some(*d),
        Value::Int(n) => Some(Dec::from_i64(*n)),
        Value::Float(f) => Dec::from_f64(*f),
        Value::Str(s) | Value::Css(s) => Dec::parse(s.trim()),
        _ => None,
    }
}

/// A value of `n` bytes, a large one, about to be made: compared with `--max-memory`, out of the
/// way of every small one, which pays one compare; past it, the request's stop (FEEDBACK71.md,
/// Q-977; branch security).
#[cold]
#[inline(never)]
pub(crate) fn large(n: usize, line: u32) -> Result<(), Ctrl> {
    crate::httpd::making(n).map_err(|s| s.at(line))
}

/// The room a `Vec` or `String` of `cap` grows to when it must hold `need`: what it then makes.
pub(crate) fn room_for(cap: usize, need: usize) -> usize {
    need.max(cap.saturating_mul(2))
}

/// Whether a list may take `added` more items where it is: the room it grows to, where it must,
/// compared with `--max-memory` first.
#[cold]
#[inline(never)]
fn list_may_extend(l: &Arc<crate::value::Items>, added: usize) -> bool {
    let need = l.len() + added;
    need <= l.capacity() || crate::httpd::making(room_for(l.capacity(), need).saturating_mul(crate::value::ITEM_BYTES)).is_ok()
}

/// The line of a template's part, where it has one.
fn part_line(x: &Expr) -> u32 {
    match x {
        Expr::Ident(_, l) | Expr::Call(_, _, l) | Expr::Binary(_, _, _, l) | Expr::Field(_, _, l) | Expr::Index(_, _, l) | Expr::Pipe(_, _, l) | Expr::Unary(_, _, l) => *l,
        _ => 0,
    }
}

/// Converts request text to the type a pattern asks for.
/// Whether `??` may take a stop: not one that means the request must end, the compute limit's
/// whether `--max-compute` or a policy set it (FEEDBACK55.md, Q-849; branch feedback55).
fn guardable(msg: &str) -> bool {
    // Nor a tool's stop to ask its user, which `x ?? y` would take for null and go on
    // (FEEDBACK56.md, Part E; branch feedback56).
    !msg.contains(PREFETCH_REFUSED) && !crate::httpd::is_compute_stop(msg) && !msg.contains("the script ") && msg != PARALLEL_STOPPED && msg != crate::mcp::ASKING
}

/// What a `parallel` function did to the answer being made (see `Interp::back`).
#[derive(Default)]
struct Back {
    cookies: Vec<String>,
    session: Option<Value>,
    visitor_read: bool,
    visitor_other: bool,
    /// What it read of the session, named for Quillo's service worker, and the hidden id of one it
    /// set: a page whose `parallel` read the session went to the worker's shared cache as no one's
    /// (FEEDBACK67.md, B.2, second review; branch pwa).
    offline_seen: Option<(Option<String>, Option<u64>)>,
    session_id: Option<Option<Arc<str>>>,
    locale_read: bool,
    read_request: bool,
    acted: bool,
    /// What it announced while answering another service's call, and whether it wrote to the
    /// database (FEEDBACK55.md, Q-796, found in review; branch feedback55).
    published: Option<Vec<String>>,
    wrote_req: Option<usize>,
    /// A question refused in a tool's call with no asking (`Interp::in_tool`): the call stops,
    /// though the function that reached it went on (FEEDBACK56.md, the coverage review's security
    /// review; branch feedback56).
    refused: Option<Box<crate::mcp::Asking>>,
}

/// A text shorter than this is looked at each time it is read by index, not kept.
const TEXT_SMALL: usize = 64;

/// What is known of a text read by index.
struct TextIndex {
    text: ThinStr,
    chars: usize,
    /// Where each character starts, unless each is a byte.
    offsets: Option<Vec<u32>>,
}

/// A character as text, shared for the ASCII ones: a loop over a text makes one each
/// round.
fn one_char(c: char) -> Value {
    static ASCII: OnceLock<Vec<Value>> = OnceLock::new();
    if c.is_ascii() {
        let all = ASCII.get_or_init(|| (0u8..128).map(|b| Value::str((b as char).to_string())).collect());
        return all[c as usize].clone();
    }
    Value::str(c.to_string())
}

/// Text from a URL, a query or a form as the type a pattern names, written one way: an int is
/// an optional `-` and digits with no leading `0`, a float or a decimal also with a fraction and
/// an exponent and finite, and nothing is trimmed. `/n/05`, `/n/+5` and `/n/%205` were 5 (one
/// page at many addresses), and `NaN`, `inf` and `1e999` were floats a JSON answer wrote as
/// null (FEEDBACK47.md, Q-542; branch feedback40-43). `bool` reads any case (Q-543).
pub fn coerce(t: &str, s: &str) -> Option<Value> {
    match t {
        "int" => plain_int(s).then(|| s.parse::<i64>().ok().map(Value::Int)).flatten(),
        "float" => plain_number(s).then(|| s.parse::<f64>().ok().filter(|f| f.is_finite()).map(Value::Float)).flatten(),
        "num" => coerce("int", s).or_else(|| coerce("float", s)),
        "dec" => plain_number(s).then(|| Dec::parse(s).map(Value::Dec)).flatten(),
        "date" => crate::dates::parse_date(s).map(|_| Value::str(s)),
        "bool" => match s.to_ascii_lowercase().as_str() {
            "true" | "on" | "1" | "yes" => Some(Value::Bool(true)),
            "false" | "off" | "0" | "no" => Some(Value::Bool(false)),
            _ => None,
        },
        "str" | "any" => Some(Value::str(s)),
        _ => None,
    }
}

/// `-12`, `0`, `7`: not `05`, `+5`, ` 5` or `-0`.
fn plain_int(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) && (digits == "0" || !digits.starts_with('0')) && s != "-0"
}

/// `-1.5`, `2e3`, `0.25`: an int as above, then a fraction and an exponent, each optional.
fn plain_number(s: &str) -> bool {
    let (mantissa, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let (whole, frac) = match mantissa.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (mantissa, None),
    };
    // `-0.5` has a whole part of `-0`; `-0` alone is no number of its own.
    let whole_ok = plain_int(whole) || (whole == "-0" && (frac.is_some() || exp.is_some()));
    let frac_ok = frac.map_or(true, |f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()));
    let exp_ok = exp.map_or(true, |e| {
        let d = e.strip_prefix(['-', '+']).unwrap_or(e);
        !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
    });
    whole_ok && frac_ok && exp_ok
}

/// What `int(s)` and `float(s)` take, as Python's do: around spaces, a `+`, and for a float
/// `nan` and `inf` too.
pub fn coerce_loose(t: &str, s: &str) -> Option<Value> {
    let s = s.trim();
    match t {
        "int" => s.parse::<i64>().ok().map(Value::Int),
        "float" => s.parse::<f64>().ok().map(Value::Float),
        _ => coerce(t, s),
    }
}

fn get_path(v: &Value, path: &[String]) -> Option<Value> {
    let mut cur = v.clone();
    for k in path {
        cur = match &cur {
            Value::Map(m) => m.get(k.as_str())?.clone(),
            _ => return None,
        };
    }
    Some(cur)
}

/// The file the request sent in place of the form field `name` (`form.name`): its name, as
/// `request.files.name` holds it, the first of several, without control characters and cut to
/// 80 characters, as the log and the 400 under `--watch` say it (FEEDBACK79.md, Q-1252; branch
/// feedback72-81). None when the field is not a form's or no file came under its name.
fn file_in_form(files: Option<&Value>, name: &str) -> Option<String> {
    let field = name.strip_prefix("form.")?;
    let Some(Value::Map(fs)) = files else { return None };
    let f = match fs.get(field)? {
        Value::List(l) => l.first()?.clone(),
        f => f.clone(),
    };
    let named = match &f {
        Value::Map(m) => match m.get("filename") {
            Some(Value::Str(s)) => s.to_string(),
            _ => String::new(),
        },
        _ => return None,
    };
    Some(named.chars().filter(|c| !c.is_control()).take(80).collect())
}

/// A type's article: `an Outer`, not `a Outer`, and still `a User`, as a U says "you" (found by
/// the tests of 0.8.6's coverage; branch pwa).
fn article_of(t: &str) -> &'static str {
    if t.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O']) { "an" } else { "a" }
}

/// What a request's value is, for a field that does not match: `text`, `an int`, `a list`.
/// `[T]`, one pattern in brackets, which a request's `json` takes as a list of T of any length
/// (FEEDBACK108.md, Q-1677; branch feedback107-109; user decision 2026-12-04).
fn any_length(p: &Pattern) -> bool {
    matches!(p, Pattern::List(items, None) if items.len() == 1)
}

#[cold]
fn kind_said(x: &Value) -> String {
    match x {
        Value::Str(_) | Value::Css(_) => "text".to_string(),
        // "is null", not "is a null" (FEEDBACK108.md, Q-1677's review; branch feedback107-109).
        Value::Nil => "null".to_string(),
        other => format!("{} {}", article_of(other.type_name()), other.type_name()),
    }
}

/// What a route's pattern field must be, in words: `an int`, `a list of int`, `a map with name:
/// str, tags: [int]`, `the value the route asks for`; a literal of the pattern's is never said, as
/// it may be a webhook's secret (FEEDBACK108.md, Q-1672; branch feedback107-109).
#[cold]
fn pattern_wanted(p: &Pattern) -> String {
    match p {
        Pattern::Type(t) => format!("{} {}", article_of(t), t),
        Pattern::List(items, None) if items.len() == 1 => match &items[0] {
            Pattern::Type(t) => format!("a list of {}", t),
            item => format!("a list of {}", pattern_shape(item, 0)),
        },
        Pattern::Lit(_) => "the value the route asks for".to_string(),
        Pattern::Record(_) => format!("a map with {}", pattern_shape(p, 0).trim_start_matches("{ ").trim_end_matches(" }")),
        Pattern::As(q, _) => pattern_wanted(q),
        // `str | null`: a str or null.
        Pattern::Alt(ps) if ps.iter().all(|q| matches!(q, Pattern::Lit(l) if !matches!(l, crate::ast::Lit::Nil))) => "one of the values the route asks for".to_string(),
        Pattern::Alt(ps) => ps.iter().map(|q| if matches!(q, Pattern::Lit(crate::ast::Lit::Nil)) { "null".to_string() } else { pattern_wanted(q) }).collect::<Vec<_>>().join(" or "),
        other => pattern_shape(other, 0),
    }
}

/// A pattern as it is written, its literals left out (`pattern_wanted`): `str`, `[int]`,
/// `{ name: str, tags: [int] }`, `int | null`; past 8 fields or 3 levels, `…`.
fn pattern_shape(p: &Pattern, depth: usize) -> String {
    if depth > 3 {
        return "…".to_string();
    }
    match p {
        Pattern::Wild | Pattern::Bind(_) => "any".to_string(),
        Pattern::Lit(crate::ast::Lit::Nil) => "null".to_string(),
        Pattern::Lit(_) => "(a set value)".to_string(),
        Pattern::Type(t) => t.clone(),
        Pattern::Alt(ps) => ps.iter().map(|q| pattern_shape(q, depth + 1)).collect::<Vec<_>>().join(" | "),
        Pattern::As(q, _) => pattern_shape(q, depth),
        Pattern::List(items, rest) => {
            let mut parts: Vec<String> = items.iter().map(|q| pattern_shape(q, depth + 1)).collect();
            if rest.is_some() {
                parts.push("..".to_string());
            }
            format!("[{}]", parts.join(", "))
        }
        Pattern::Record(fields) => {
            let mut parts: Vec<String> = fields.iter().take(8).map(|f| format!("{}: {}", f.path.join("."), pattern_shape(&f.pat, depth + 1))).collect();
            if fields.len() > 8 {
                parts.push("…".to_string());
            }
            format!("{{ {} }}", parts.join(", "))
        }
    }
}

/// Why a request's `json` is missing when a body came: it came as another type, or is no JSON,
/// with where it stops being JSON; never a word of the body itself, which is the visitor's. None
/// when no body came, or it is JSON (FEEDBACK108.md, Q-1672; branch feedback107-109).
#[cold]
#[inline(never)]
fn json_body_missing(request: &Value) -> Option<String> {
    let ctype = match get_path(request, &["headers".to_string(), "content-type".to_string()]) {
        Some(Value::Str(s)) => s.to_string(),
        _ => String::new(),
    };
    let essence = crate::server::essence(&ctype);
    let json = essence == "application/json" || (essence.starts_with("application/") && essence.ends_with("+json"));
    if !essence.is_empty() && !json {
        let shown: String = essence.chars().filter(|c| !c.is_control()).take(40).collect();
        return Some(format!("the body came as {}, not application/json (send `content-type: application/json`, or take `form: {{…}}`)", shown));
    }
    let body = match get_path(request, &["body".to_string()]) {
        Some(Value::Str(s)) => s,
        _ => return None,
    };
    let text = body.strip_prefix('\u{FEFF}').unwrap_or(&body);
    if text.trim().is_empty() {
        return None;
    }
    let e = serde_json::from_str::<serde::de::IgnoredAny>(text).err()?;
    // serde counts the column in bytes: said in characters, as a reader counts them.
    let line = e.line().max(1);
    let row = text.split('\n').nth(line - 1).unwrap_or("");
    let mut cut = e.column().min(row.len());
    while !row.is_char_boundary(cut) {
        cut -= 1;
    }
    let column = row[..cut].chars().count();
    if e.is_eof() {
        return Some(format!("the body is not JSON (line {}, column {}: it ends early)", line, column + 1));
    }
    let what = e.to_string();
    let what = match what.rsplit_once(" at line ").map_or(what.as_str(), |(w, _)| w) {
        // serde's words for a value that is none: `notjson` was "expected ident".
        "expected ident" | "expected value" => "not a JSON value; text is written in double quotes",
        w => w,
    };
    Some(format!("the body is not JSON (line {}, column {}: {})", line, column.max(1), what))
}

/// What is said of a form field that came as a file (FEEDBACK79.md, Q-1252; branch feedback72-81).
fn file_said(name: &str, file: &str, wanted: &str) -> String {
    let field = name.strip_prefix("form.").unwrap_or(name);
    let file = if file.is_empty() { String::new() } else { format!(" ({})", file) };
    format!("`{}` is a file{}, not {}; it is in request.files.{}", name, file, wanted, field)
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    escape_into(s, &mut out);
    out
}

/// `escape`, appending to `out`: runs without special characters are
/// copied whole. The HTML parser makes a CR a newline and drops a NUL from text, so the page
/// said otherwise than the browser's own text, and it made the component again on every load: a
/// CR is `&#13;`, which the parser keeps, and a NUL U+FFFD, as the parser makes it in an attribute
/// and the browser writes it (FEEDBACK55.md, Q-772; branch feedback55). In an attribute too, as
/// Q-312 had it there (FEEDBACK25.md; branch feedback26-fixes).
pub fn escape_into<O: Text>(s: &str, out: &mut O) {
    let b = s.as_bytes();
    let (mut done, mut i) = (0, 0);
    loop {
        i = next_special(b, i);
        let Some(e) = b.get(i).and_then(|&c| entity(c)) else { break };
        push_short(out, &s[done..i]);
        push_short(out, e);
        i += 1;
        done = i;
    }
    push_short(out, &s[done..]);
}

/// What `escape_into` writes for a byte, if it is one it changes.
#[inline]
fn entity(b: u8) -> Option<&'static str> {
    Some(match b {
        b'&' => "&amp;",
        b'<' => "&lt;",
        b'>' => "&gt;",
        b'"' => "&quot;",
        b'\'' => "&#39;",
        b'\r' => "&#13;",
        0 => "\u{FFFD}",
        _ => return None,
    })
}

/// Where the next byte `escape_into` changes is in `b`, from `i`; `b.len()` if none. Sixteen bytes
/// at a time where the processor compares sixteen at once (NEON on 64-bit ARM, SSE2 on x86-64,
/// both always there): eight at a time with seven checks each had been 6.5% of the Fortunes
/// page's time (branch speed-fortunes). The last bytes too: those of a text of 16 or more as the
/// last sixteen, overlapping, and a shorter text's from a copy padded with a byte not looked
/// for; a byte at a time, the texts of a page (most shorter than 80 bytes) spent there what the
/// sixteen at a time saved. The bytes looked for are ASCII, so `i` is always on a character's
/// start.
#[inline]
fn next_special(b: &[u8], i: usize) -> usize {
    next_special_in::<false>(b, i)
}

/// `next_special`, and with `CSS` the bytes `css_escape_into` writes otherwise too, in the same
/// pass (FEEDBACK79.md, Q-1250, speed check; branch feedback72-81).
#[inline(always)]
fn next_special_in<const CSS: bool>(b: &[u8], i: usize) -> usize {
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    {
        let n = b.len();
        let mut i = i;
        while i + 16 <= n {
            // SAFETY: 16 bytes from `i` are inside `b`.
            let bits = unsafe { specials16::<CSS>(b.as_ptr().add(i)) };
            if bits != 0 {
                return i + (bits.trailing_zeros() / STRIDE) as usize;
            }
            i += 16;
        }
        if i >= n {
            return n;
        }
        let rem = n - i;
        let bits = if n >= 16 {
            // The last sixteen, of which the first `16 - rem` were looked at already.
            // SAFETY: `n >= 16`, so 16 bytes from `n - 16` are inside `b`.
            (unsafe { specials16::<CSS>(b.as_ptr().add(n - 16)) }) >> (STRIDE as usize * (16 - rem))
        } else {
            let mut pad = [b'x'; 16];
            pad[..rem].copy_from_slice(&b[i..]);
            // SAFETY: `pad` is 16 bytes.
            unsafe { specials16::<CSS>(pad.as_ptr()) }
        };
        if bits != 0 {
            i + (bits.trailing_zeros() / STRIDE) as usize
        } else {
            n
        }
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        let mut i = i;
        while i < b.len() && entity(b[i]).is_none() && !(CSS && css_byte(b[i])) {
            i += 1;
        }
        i
    }
}

/// Bits of `specials16` a byte: NEON has no byte mask, so it gives four (`shrn`).
#[cfg(target_arch = "aarch64")]
const STRIDE: u32 = 4;
#[cfg(target_arch = "x86_64")]
const STRIDE: u32 = 1;

/// `STRIDE` bits for each of the 16 bytes at `p`, set for those `escape_into` changes, the first
/// byte's lowest.
///
/// # Safety
/// `p` must be valid for reads of 16 bytes.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
unsafe fn specials16<const CSS: bool>(p: *const u8) -> u64 {
    use std::arch::aarch64::*;
    let v = vld1q_u8(p);
    let mut m = vorrq_u8(
        vorrq_u8(vorrq_u8(vceqq_u8(v, vdupq_n_u8(b'&')), vceqq_u8(v, vdupq_n_u8(b'<'))), vorrq_u8(vceqq_u8(v, vdupq_n_u8(b'>')), vceqq_u8(v, vdupq_n_u8(b'"')))),
        vorrq_u8(vorrq_u8(vceqq_u8(v, vdupq_n_u8(b'\'')), vceqq_u8(v, vdupq_n_u8(b'\r'))), vceqzq_u8(v)),
    );
    // CSS's `;`, `{`, `}` and `\` (its `&` is HTML's).
    if CSS {
        m = vorrq_u8(m, vorrq_u8(vorrq_u8(vceqq_u8(v, vdupq_n_u8(b';')), vceqq_u8(v, vdupq_n_u8(b'{'))), vorrq_u8(vceqq_u8(v, vdupq_n_u8(b'}')), vceqq_u8(v, vdupq_n_u8(b'\\')))));
    }
    // Four bits a byte (0 or 0xF), in order.
    vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(m))))
}

/// See the aarch64 `specials16`.
///
/// # Safety
/// `p` must be valid for reads of 16 bytes.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn specials16<const CSS: bool>(p: *const u8) -> u64 {
    use std::arch::x86_64::*;
    let v = _mm_loadu_si128(p.cast());
    let c = |x: u8| _mm_set1_epi8(x as i8);
    let mut m = _mm_or_si128(
        _mm_or_si128(_mm_or_si128(_mm_cmpeq_epi8(v, c(b'&')), _mm_cmpeq_epi8(v, c(b'<'))), _mm_or_si128(_mm_cmpeq_epi8(v, c(b'>')), _mm_cmpeq_epi8(v, c(b'"')))),
        _mm_or_si128(_mm_or_si128(_mm_cmpeq_epi8(v, c(b'\'')), _mm_cmpeq_epi8(v, c(b'\r'))), _mm_cmpeq_epi8(v, _mm_setzero_si128())),
    );
    // As on aarch64.
    if CSS {
        m = _mm_or_si128(m, _mm_or_si128(_mm_or_si128(_mm_cmpeq_epi8(v, c(b';')), _mm_cmpeq_epi8(v, c(b'{'))), _mm_or_si128(_mm_cmpeq_epi8(v, c(b'}')), _mm_cmpeq_epi8(v, c(b'\\')))));
    }
    _mm_movemask_epi8(m) as u32 as u64
}

/// Attributes whose value the browser may load or run as a URL.
pub const URL_ATTRS: &[&str] =
    &["href", "src", "action", "formaction", "poster", "xlink:href", "cite", "background", "data", "codebase"];

/// Whether an attribute is one of `URL_ATTRS`, however it is written
/// (HTML attribute names ignore case: `HREF` is `href`).
pub fn url_attr(name: &str) -> bool {
    URL_ATTRS.iter().any(|a| a.eq_ignore_ascii_case(name))
}

/// What a `javascript:` URL in one of `URL_ATTRS` becomes.
pub const BLOCKED_URL: &str = "about:blank#blocked";

/// Whether an attribute of an SVG animation gives its value to another
/// attribute (`<set attributeName="href" to={u}>`), which may be a URL one:
/// `to`, `from`, `by`, and `values`, a list split by `;`. Their values are
/// checked as URLs whatever the attribute animated, since a `javascript:`
/// value means nothing anywhere else.
pub fn anim_value_attr(tag: &str, name: &str) -> bool {
    (tag.eq_ignore_ascii_case("set") || tag.eq_ignore_ascii_case("animate"))
        && ["to", "from", "by", "values"].iter().any(|a| a.eq_ignore_ascii_case(name))
}

/// Whether any of an animation's `;`-separated values is a script URL.
fn script_url_in_list(text: &str) -> bool {
    text.split(';').any(script_url)
}

/// Like `shows_script_url`, for an animation's values.
fn shows_script_url_in_list(v: &Value) -> bool {
    match v {
        Value::Str(s) => script_url_in_list(s),
        Value::Nil | Value::Bool(_) | Value::Int(_) | Value::List(_) | Value::Map(_) => false,
        other => script_url_in_list(&other.display()),
    }
}

/// Like `shows_script_url`, including `data:` on navigational/frame attributes (`href`, `action`, etc.).
fn shows_unsafe_attr_url(tag: &str, name: &str, v: &Value) -> bool {
    match v {
        Value::Str(s) => unsafe_attr_url(tag, name, s),
        Value::Nil | Value::Bool(_) | Value::Int(_) | Value::List(_) | Value::Map(_) => false,
        other => unsafe_attr_url(tag, name, &other.display()),
    }
}

/// A `<style>` child's text: a list's items a line each; nothing for null and false. Held to
/// `--max-memory` as it is written (FEEDBACK71.md, Q-977, found in review: a list of 200 long
/// texts made 593 MB; branch security).
fn sheet_text(v: &Value) -> Result<String, crate::httpd::OverMemory> {
    match v {
        Value::Nil | Value::Bool(false) => Ok(String::new()),
        Value::List(items) => {
            let mut out = Held::new();
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                x.display_into(&mut out);
                if out.is_over() {
                    break;
                }
            }
            out.into_text()
        }
        other => other.display_held(),
    }
}

/// The builtins that make a quotient of two ints whole in ints (`floor(a / b)`; FEEDBACK55.md,
/// Q-788; branch feedback55).
const ROUNDERS: &[&str] = &["floor", "ceil", "round", "math.floor", "math.ceil", "math.trunc"];

/// A quotient of two ints a pipe passes on as a float (`eval_pipe`): its bits, the ints, and its
/// line.
#[derive(Clone, Copy)]
pub struct ExactDiv {
    bits: u64,
    a: i64,
    b: i64,
    line: u32,
}

/// The ints of a `range(...)` or `a..b` (the builtin's, not a variable of that name), its bounds
/// worked out once: what `map`, `filter` and `sum` read without its list being made
/// (FEEDBACK109.md, Q-1709; branch feedback107-109).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ints {
    pub(crate) first: i64,
    pub(crate) step: i64,
    pub(crate) count: u64,
}

impl Ints {
    /// Its items in order; the next past the last is never made, so none overflows.
    pub(crate) fn iter(self) -> impl Iterator<Item = i64> {
        let mut cur = self.first;
        (0..self.count).map(move |i| {
            if i > 0 {
                cur = cur.wrapping_add(self.step);
            }
            cur
        })
    }

    /// Its list, as `range` makes it.
    pub(crate) fn list(self) -> Value {
        Value::list(self.iter().map(Value::Int).collect())
    }
}

/// Whether a URL would run code when followed: `javascript:` or `vbscript:`,
/// however browsers would read it (they skip leading spaces and control
/// characters and ignore tabs and line breaks inside).
pub fn script_url(url: &str) -> bool {
    script_scheme(url).is_some()
}

/// Whether `url` uses a `data:` scheme (ignoring leading whitespace and ASCII control chars).
pub fn data_url(url: &str) -> bool {
    url_scheme_of(url) == Some("data:")
}

/// Whether `url` uses a `blob:` scheme (ignoring leading whitespace and ASCII control chars).
pub fn blob_url(url: &str) -> bool {
    url_scheme_of(url) == Some("blob:")
}

/// Navigational/active attributes where `data:` (and for `<script src>`, `blob:`) URLs are blocked alongside script URLs (`F94-6`, `F97-3`).
pub fn unsafe_attr_url(tag: &str, name: &str, url: &str) -> bool {
    if script_url(url) {
        return true;
    }
    let k = name.to_ascii_lowercase();
    let t = tag.to_ascii_lowercase();
    if blob_url(url) && k == "src" && t == "script" {
        return true;
    }
    if data_url(url) {
        return matches!(k.as_str(), "href" | "action" | "formaction" | "xlink:href")
            || (k == "src" && matches!(t.as_str(), "iframe" | "embed" | "script"))
            || (k == "data" && t == "object");
    }
    false
}

/// Extracts and validates the redirect target in an HTTP `refresh` header or `<meta http-equiv="refresh" content>` (`F97-6`).
pub(crate) fn unsafe_refresh_scheme(v: &str) -> Option<&'static str> {
    let (_, rest) = v.split_once([';', ','])?;
    let rest = rest.trim_start();
    let tail = rest.get(..3).filter(|s| s.eq_ignore_ascii_case("url")).map(|_| rest[3..].trim_start())?;
    let mut url = tail.strip_prefix('=')?.trim();
    if (url.starts_with('"') && url.ends_with('"')) || (url.starts_with('\'') && url.ends_with('\'')) {
        if url.len() >= 2 {
            url = &url[1..url.len() - 1];
        }
    }
    match url_scheme_of(url) {
        Some(s @ ("javascript:" | "vbscript:" | "data:")) => Some(s),
        _ => None,
    }
}

fn shows_unsafe_refresh(tag: &str, name: &str, v: &Value) -> bool {
    tag.eq_ignore_ascii_case("meta")
        && name.eq_ignore_ascii_case("content")
        && matches!(v, Value::Str(s) | Value::Css(s) if unsafe_refresh_scheme(s).is_some())
}

/// Scans the leading scheme of `url` for `javascript:`, `vbscript:`, `data:`, or `blob:`.
fn url_scheme_of(url: &str) -> Option<&'static str> {
    // Paths and fragments, the usual case, have no scheme.
    if matches!(url.as_bytes().first(), Some(b'/' | b'#' | b'?')) {
        return None;
    }
    let mut scheme = [0u8; 11];
    let mut n = 0;
    for c in url.trim_start_matches(|c: char| c <= ' ').chars() {
        if matches!(c, '\t' | '\n' | '\r') {
            continue;
        }
        // Neither scheme has other characters in its first 11.
        if n == scheme.len() || !c.is_ascii() {
            break;
        }
        scheme[n] = c.to_ascii_lowercase() as u8;
        n += 1;
    }
    let scheme = &scheme[..n];
    if scheme.starts_with(b"javascript:") {
        Some("javascript:")
    } else if scheme.starts_with(b"vbscript:") {
        Some("vbscript:")
    } else if scheme.starts_with(b"data:") {
        Some("data:")
    } else if scheme.starts_with(b"blob:") {
        Some("blob:")
    } else {
        None
    }
}

/// The scheme of a URL that would run code when followed, as `script_url` reads it:
/// `javascript:` or `vbscript:`, for a refusal to name the one given (`redirect("vbscript:...")`
/// was told of javascript:; FEEDBACK55.md; branch feedback55).
pub fn script_scheme(url: &str) -> Option<&'static str> {
    match url_scheme_of(url) {
        Some("data:" | "blob:") => None,
        other => other,
    }
}

/// `out.push_str(s)`, a short `s` copied in place by overlapping loads and stores rather than by a
/// call to the C library's `memmove`: a page is made of many short pieces (a row's tags, a field's
/// text, a number), and the calls had been 6% of the Fortunes page's time (branch speed-fortunes).
///
/// Into a `Held` text too, which makes the room first, where `--max-memory` lets it (FEEDBACK71.md,
/// Q-977; branch security): a `String` reserves it, as before.
#[inline(always)]
pub(crate) fn push_short<O: Text>(out: &mut O, s: &str) {
    let n = s.len();
    if n > 64 {
        out.push_str(s);
        return;
    }
    if !out.room(n) {
        return;
    }
    // SAFETY: `room` made room for `n` more bytes, and the bytes are a whole `str`, so `out` stays
    // UTF-8.
    unsafe { copy_short(out.text().as_mut_vec(), s.as_bytes()) }
}

/// `out.extend_from_slice(s)`, as `push_short` copies: up to 64 bytes in place, more by `memmove`.
#[inline(always)]
pub fn push_short_bytes(out: &mut Vec<u8>, s: &[u8]) {
    let n = s.len();
    if n > 64 {
        out.extend_from_slice(s);
        return;
    }
    out.reserve(n);
    // SAFETY: `reserve` made room for `n` more bytes.
    unsafe { copy_short(out, s) }
}

/// `s`, 64 bytes at most, copied after the end of `out`, which has room for it.
///
/// # Safety
/// `out` has room for `s.len()` more bytes.
#[inline(always)]
unsafe fn copy_short(out: &mut Vec<u8>, s: &[u8]) {
    let n = s.len();
    debug_assert!(n <= 64 && out.capacity() - out.len() >= n);
    // SAFETY: there is room for `n` more bytes after `len`; each load reads inside `s` and each
    // store writes inside that room: the loads and stores of a size overlap when `n` is under
    // twice their size, and together cover all `n` bytes.
    unsafe {
        let len = out.len();
        let (src, dst) = (s.as_ptr(), out.as_mut_ptr().add(len));
        let w16 = |at: usize| dst.add(at).cast::<u128>().write_unaligned(src.add(at).cast::<u128>().read_unaligned());
        if n >= 32 {
            w16(0);
            w16(16);
            w16(n - 32);
            w16(n - 16);
        } else if n >= 16 {
            w16(0);
            w16(n - 16);
        } else if n >= 8 {
            dst.cast::<u64>().write_unaligned(src.cast::<u64>().read_unaligned());
            dst.add(n - 8).cast::<u64>().write_unaligned(src.add(n - 8).cast::<u64>().read_unaligned());
        } else if n >= 4 {
            dst.cast::<u32>().write_unaligned(src.cast::<u32>().read_unaligned());
            dst.add(n - 4).cast::<u32>().write_unaligned(src.add(n - 4).cast::<u32>().read_unaligned());
        } else {
            for i in 0..n {
                *dst.add(i) = *src.add(i);
            }
        }
        out.set_len(len + n);
    }
}

/// An integer's digits, appended to `out` (without `fmt`'s machinery).
fn push_int<O: Text>(out: &mut O, n: i64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let mut m = n.unsigned_abs();
    loop {
        i -= 1;
        buf[i] = b'0' + (m % 10) as u8;
        m /= 10;
        if m == 0 {
            break;
        }
    }
    if n < 0 {
        out.push('-');
    }
    // SAFETY: ASCII digits.
    push_short(out, unsafe { std::str::from_utf8_unchecked(&buf[i..]) });
}

/// A value's text, escaped, appended to `out`: a list's or a map's text held, and none made past
/// `--max-memory`, where the page stops (FEEDBACK71.md, Q-977; branch security).
fn display_escaped(v: &Value, out: &mut Held) {
    match v {
        Value::Str(s) | Value::Css(s) => escape_into(s, out),
        Value::Int(n) => push_int(out, *n),
        other => match other.display_held() {
            Ok(t) => escape_into(&t, out),
            Err(_) => out.stop(),
        },
    }
}

/// What `__css_value(v)` gives, escaped, appended to `out`: a value in a `style` attribute's
/// template, as a CSS value, `{`, `}`, `;`, `\` and `&` as CSS's escapes (`css_escape_into`).
/// Written straight into the page, the HTML's escapes with them: three texts were made for a value
/// with `;` (FEEDBACK79.md, Q-1250; branch feedback72-81). A text with nothing to escape (found in
/// one pass) as it is; null, a bool, a number and an error as a template writes them, as
/// `__css_value` gives them back.
#[inline(always)]
fn css_escaped_into(v: &Value, out: &mut Held) {
    match v {
        Value::Int(n) => push_int(out, *n),
        // Trusted CSS with nothing to escape too, as it is (FEEDBACK79.md, Q-1250; branch
        // feedback72-81).
        Value::Str(s) | Value::Css(s) if next_special_in::<true>(s.as_bytes(), 0) == s.len() => push_short(out, s),
        Value::Nil | Value::Bool(_) | Value::Float(_) | Value::Dec(_) => display_escaped(v, out),
        other => css_other_into(other, out),
    }
}

#[inline(never)]
fn css_other_into(v: &Value, out: &mut Held) {
    match v {
        Value::Str(s) => css_escape_into(s, out, true),
        // Trusted CSS, a css`...` of the program's (whose values were escaped where it was made):
        // as it is, escaped for HTML alone (FEEDBACK79.md, Q-1250, the user's decision; branch
        // feedback72-81).
        Value::Css(s) => escape_into(s, out),
        // An error, its contents escaped, as `__css_value` gives it (`builtins::css_value_of`).
        Value::Err(..) => match crate::builtins::css_value_of(v.clone(), 0) {
            Ok(e) => display_escaped(&e, out),
            Err(_) => out.stop(),
        },
        other => match other.display_held() {
            Ok(t) => css_escape_into(&t, out, true),
            Err(_) => out.stop(),
        },
    }
}

/// A builtin's arguments with trusted CSS made plain text, but where the builtin is `__css_value`,
/// which writes it as it is, or `push` or `set`, which hold it (FEEDBACK79.md, Q-1250; branch
/// feedback72-81).
#[inline]
fn plain_args(name: &str, args: &mut [Value]) {
    if args.iter().any(|a| matches!(a, Value::Css(_))) {
        plain_css_args(name, args);
    }
}

#[cold]
#[inline(never)]
fn plain_css_args(name: &str, args: &mut [Value]) {
    if matches!(name, "__css_value" | "push" | "set") {
        return;
    }
    for a in args.iter_mut() {
        if let Value::Css(s) = a {
            *a = Value::Str(s.clone());
        }
    }
}

/// `a + b` with trusted CSS on a side, as the text it is: plain text (FEEDBACK79.md, Q-1250; branch
/// feedback72-81). Out of `binop`'s way, as `large_plus` is.
#[cold]
#[inline(never)]
fn css_plus(a: Value, b: Value, line: u32) -> Result<Value, Ctrl> {
    binop(BinOp::Add, a.plain(), b.plain(), line)
}

/// The parser's `__css_value`, as a callee: its name's length first, which most callees' is not.
#[inline(always)]
fn css_value_call(callee: &Expr) -> bool {
    matches!(callee, Expr::Ident(n, _) if n.len() == 11 && &**n == "__css_value")
}

/// A call of a function named `css`, which css`...` is (`Interp::css_tagged`): its first letter
/// first, as many builtins' names are three long (`len`, `str`, `get`) (FEEDBACK79.md, Q-1250;
/// branch feedback72-81).
#[inline(always)]
fn css_named(callee: &Expr) -> bool {
    matches!(callee, Expr::Ident(n, _) if n.len() == 3 && n.as_bytes()[0] == b'c' && &**n == "css")
}


/// Whether `s` has a byte `css_escape_into` writes otherwise.
#[inline]
pub(crate) fn css_special(s: &str) -> bool {
    s.bytes().any(css_byte)
}

/// `{`, `}`, `;`, `\` and `&`, by two masks of the bytes below 128: a test and a shift a byte.
#[inline(always)]
fn css_byte(b: u8) -> bool {
    const LO: u64 = (1 << b'&') | (1 << b';');
    const HI: u64 = (1 << (b'\\' - 64)) | (1 << (b'{' - 64)) | (1 << (b'}' - 64));
    match b {
        0..=63 => (LO >> b) & 1 != 0,
        64..=127 => (HI >> (b - 64)) & 1 != 0,
        _ => false,
    }
}

/// `s` as one CSS value: `{`, `}`, `;`, `\` and `&` as CSS's escapes, which make them part of a
/// word (`builtins::css_value`, Q-668 and Q-707), the rest HTML-escaped with `html` (an attribute's
/// text) or as it is, written into `out` with no text made between (FEEDBACK79.md, Q-1250; branch
/// feedback72-81).
pub(crate) fn css_escape_into<O: Text>(s: &str, out: &mut O, html: bool) {
    // From one byte either changes to the next, sixteen at a time (`next_special_in`).
    let b = s.as_bytes();
    let (mut done, mut i) = (0, 0);
    loop {
        i = next_special_in::<true>(b, i);
        let Some(&c) = b.get(i) else { break };
        let e = match c {
            b'{' => "\\7b ",
            b'}' => "\\7d ",
            b';' => "\\3b ",
            b'\\' => "\\5c ",
            b'&' => "\\26 ",
            c => match entity(c).filter(|_| html) {
                Some(e) => e,
                None => {
                    i += 1;
                    continue;
                }
            },
        };
        push_short(out, &s[done..i]);
        push_short(out, e);
        i += 1;
        done = i;
    }
    push_short(out, &s[done..]);
}

/// Whether a name can be written as an HTML attribute as it is.
pub fn attr_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| !c.is_control() && !matches!(c, ' ' | '"' | '\'' | '>' | '<' | '/' | '=' | '`' | '{' | '}'))
}

/// An attribute's name as the browser compares it: lower case, without the
/// `bind:` of `bind:value`.
fn attr_key(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    match lower.strip_prefix("bind:") {
        Some(rest) => rest.to_string(),
        None => lower,
    }
}

/// Whether a key of a `{...map}` spread may become an attribute. The name
/// that would be written is checked: `bind:onclick` is `onclick`. Names
/// with `:` (but `xlink:href`) and `@` handlers come only from the program.
fn spread_attr_allowed(name: &str) -> bool {
    let key = attr_key(name);
    attr_name_ok(name)
        && !code_attr(&key)
        && !runtime_attr(&key)
        && !name.starts_with("__")
        && !name.starts_with('@')
        && (!name.contains(':') || key == "xlink:href")
}

/// Whether a spread's `name` (or `id`) on an element whose names `document` takes as its own
/// properties says one of `document`'s properties: `<img name="createElement">` made
/// `document.createElement` that element, and the page's loader, and so every component on it,
/// stopped for whoever was shown that data. Dropped, as DOMPurify's `SANITIZE_DOM` drops it. The
/// document takes the `name` of an `<img>` (and `<image>`, which the parser reads as one),
/// `<form>`, `<iframe>`, `<embed>` or `<object>`, the `id` of an `<object>`, and the `id` of an
/// `<img>` that has a `name` too; what the program writes out is its own. The browser's runtime
/// asks its own `document` (`spreadAttrs`; FEEDBACK71.md, Q-979; branch security).
fn document_takes(tag: &str) -> Option<DocumentTakes> {
    let is = |t: &str| tag.eq_ignore_ascii_case(t);
    if is("img") || is("image") {
        Some(DocumentTakes::IdWithName)
    } else if is("object") {
        Some(DocumentTakes::Id)
    } else if is("form") || is("iframe") || is("embed") {
        Some(DocumentTakes::Name)
    } else {
        None
    }
}

/// What of an element's attributes `document` takes as its own names (see `document_takes`).
#[derive(Clone, Copy, PartialEq)]
enum DocumentTakes {
    Name,
    Id,
    IdWithName,
}

/// Whether `v`, a text, is a property of `document` (`DOCUMENT_NAMES`).
fn names_document(v: &Value) -> bool {
    // Trusted CSS too, whose text a visitor's value may be (FEEDBACK79.md, Q-1250; branch
    // feedback72-81).
    matches!(v, Value::Str(s) | Value::Css(s) if DOCUMENT_NAMES.binary_search(&&**s).is_ok())
}

/// The names of `document`'s properties, its prototypes' and its own (`location`), as Chrome 157
/// has them, sorted (see `document_takes`; FEEDBACK71.md, Q-979; branch security).
const DOCUMENT_NAMES: &[&str] = &[
    "ATTRIBUTE_NODE", "CDATA_SECTION_NODE", "COMMENT_NODE", "DOCUMENT_FRAGMENT_NODE",
    "DOCUMENT_NODE", "DOCUMENT_POSITION_CONTAINED_BY", "DOCUMENT_POSITION_CONTAINS",
    "DOCUMENT_POSITION_DISCONNECTED", "DOCUMENT_POSITION_FOLLOWING",
    "DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC", "DOCUMENT_POSITION_PRECEDING",
    "DOCUMENT_TYPE_NODE", "ELEMENT_NODE", "ENTITY_NODE", "ENTITY_REFERENCE_NODE", "NOTATION_NODE",
    "PROCESSING_INSTRUCTION_NODE", "TEXT_NODE", "URL", "__defineGetter__", "__defineSetter__",
    "__lookupGetter__", "__lookupSetter__", "__proto__", "activeElement", "activeViewTransition",
    "addEventListener", "adoptNode", "adoptedStyleSheets", "alinkColor", "all", "anchors",
    "append", "appendChild", "applets", "ariaNotify", "baseURI", "bgColor", "body",
    "browsingTopics", "captureEvents", "caretPositionFromPoint", "caretRangeFromPoint",
    "characterSet", "charset", "childElementCount", "childNodes", "children", "clear", "cloneNode",
    "close", "compareDocumentPosition", "compatMode", "constructor", "contains", "contentType",
    "cookie", "createAttribute", "createAttributeNS", "createCDATASection", "createComment",
    "createDocumentFragment", "createElement", "createElementNS", "createEvent",
    "createExpression", "createNSResolver", "createNodeIterator", "createProcessingInstruction",
    "createRange", "createTextNode", "createTreeWalker", "currentScript", "customElementRegistry",
    "defaultView", "designMode", "dir", "dispatchEvent", "doctype", "documentElement",
    "documentURI", "domain", "elementFromPoint", "elementsFromPoint", "embeds", "evaluate",
    "execCommand", "exitFullscreen", "exitPictureInPicture", "exitPointerLock", "featurePolicy",
    "fgColor", "firstChild", "firstElementChild", "fonts", "forms", "fragmentDirective",
    "fullscreen", "fullscreenElement", "fullscreenEnabled", "getAnimations", "getElementById",
    "getElementsByClassName", "getElementsByName", "getElementsByTagName",
    "getElementsByTagNameNS", "getRootNode", "getSelection", "hasChildNodes", "hasFocus",
    "hasOwnProperty", "hasPrivateToken", "hasRedemptionRecord", "hasStorageAccess",
    "hasUnpartitionedCookieAccess", "head", "hidden", "images", "implementation", "importNode",
    "inputEncoding", "insertBefore", "isConnected", "isDefaultNamespace", "isEqualNode",
    "isPrototypeOf", "isSameNode", "lastChild", "lastElementChild", "lastModified", "linkColor",
    "links", "location", "lookupNamespaceURI", "lookupPrefix", "moveBefore", "nextSibling",
    "nodeName", "nodeType", "nodeValue", "normalize", "onabort", "onanimationcancel",
    "onanimationend", "onanimationiteration", "onanimationstart", "onauxclick", "onbeforecopy",
    "onbeforecut", "onbeforeinput", "onbeforematch", "onbeforepaste", "onbeforetoggle",
    "onbeforexrselect", "onblur", "oncancel", "oncanplay", "oncanplaythrough", "onchange",
    "onclick", "onclose", "oncommand", "oncontentvisibilityautostatechange", "oncontextlost",
    "oncontextmenu", "oncontextrestored", "oncopy", "oncuechange", "oncut", "ondblclick", "ondrag",
    "ondragend", "ondragenter", "ondragleave", "ondragover", "ondragstart", "ondrop",
    "ondurationchange", "onemptied", "onended", "onerror", "onfocus", "onformdata", "onfreeze",
    "onfullscreenchange", "onfullscreenerror", "ongotpointercapture", "oninput", "oninvalid",
    "onkeydown", "onkeypress", "onkeyup", "onload", "onloadeddata", "onloadedmetadata",
    "onloadstart", "onlostpointercapture", "onmousedown", "onmouseenter", "onmouseleave",
    "onmousemove", "onmouseout", "onmouseover", "onmouseup", "onmousewheel", "onpaste", "onpause",
    "onplay", "onplaying", "onpointercancel", "onpointerdown", "onpointerenter", "onpointerleave",
    "onpointerlockchange", "onpointerlockerror", "onpointermove", "onpointerout", "onpointerover",
    "onpointerrawupdate", "onpointerup", "onprerenderingchange", "onprogress", "onratechange",
    "onreadystatechange", "onreset", "onresize", "onresume", "onscroll", "onscrollend",
    "onscrollsnapchange", "onscrollsnapchanging", "onsearch", "onsecuritypolicyviolation",
    "onseeked", "onseeking", "onselect", "onselectionchange", "onselectstart", "onslotchange",
    "onstalled", "onsubmit", "onsuspend", "ontimeupdate", "ontoggle", "ontransitioncancel",
    "ontransitionend", "ontransitionrun", "ontransitionstart", "onvisibilitychange",
    "onvolumechange", "onwaiting", "onwebkitanimationend", "onwebkitanimationiteration",
    "onwebkitanimationstart", "onwebkitfullscreenchange", "onwebkitfullscreenerror",
    "onwebkittransitionend", "onwheel", "open", "ownerDocument", "parentElement", "parentNode",
    "pictureInPictureElement", "pictureInPictureEnabled", "plugins", "pointerLockElement",
    "prepend", "prerendering", "previousSibling", "propertyIsEnumerable", "queryCommandEnabled",
    "queryCommandIndeterm", "queryCommandState", "queryCommandSupported", "queryCommandValue",
    "querySelector", "querySelectorAll", "readyState", "referrer", "releaseEvents", "removeChild",
    "removeEventListener", "replaceChild", "replaceChildren", "requestStorageAccess",
    "rootElement", "scripts", "scrollingElement", "startViewTransition", "styleSheets",
    "textContent", "timeline", "title", "toLocaleString", "toString", "valueOf", "visibilityState",
    "vlinkColor", "wasDiscarded", "webkitCancelFullScreen", "webkitCurrentFullScreenElement",
    "webkitExitFullscreen", "webkitFullscreenElement", "webkitFullscreenEnabled", "webkitHidden",
    "webkitIsFullScreen", "webkitVisibilityState", "when", "write", "writeln", "xmlEncoding",
    "xmlStandalone", "xmlVersion",
];

/// Whether `key`, an attribute's name in lower case, is one the runtime or the page's loader
/// reads to take an element up as a component (see `island_attr`), or Quillo's own
/// `data-q-<style>` and `data-quillo-…`. Visitor JSON in a spread wrote them, and the element became a component of
/// the visitor's choosing, with a string `children` put in as HTML (FEEDBACK55.md, Q-700;
/// branch feedback55).
fn runtime_attr(key: &str) -> bool {
    island_attr(key) || key.starts_with("data-q-") || key.starts_with("data-quillo-")
}

/// Whether `key`, an attribute's name in lower case, is one the server writes on a component's
/// island: its mark, `data-qd` while it waits and `data-qt` on what is swapped in for it
/// (src/defer.rs), its component, props, state, live data and whether it starts by itself.
pub(crate) fn island_attr(key: &str) -> bool {
    // `data-qm`: an island holding some marked by comments (FEEDBACK61.md, Q-892; branch feedback61).
    // `data-qn`: the answer's nonce, `data-qh`: a `children` that is the server's HTML
    // (FEEDBACK51.md, Q-667; branch feedback86-89).
    matches!(key, "data-qi" | "data-qd" | "data-qt" | "data-c" | "data-p" | "data-s" | "data-l" | "data-v" | "data-e" | "data-qm" | "data-qn" | "data-qh")
}

/// A list's or map's JSON as an attribute's value: a builtin's error in it says `internal error`
/// where the server hides them, as `json.stringify` does (FEEDBACK55.md, Q-773; branch
/// feedback55).
///
/// Held to `--max-memory` as it is written, as the page is (FEEDBACK71.md, Q-977; branch
/// security): `None` past it.
fn attr_json(v: &Value) -> Option<String> {
    let hidden = if crate::value::hiding() { crate::server::hidden(v) } else { None };
    let mut out = Vec::new();
    if !hidden.as_ref().unwrap_or(v).json_into_bounded(&mut out) {
        return None;
    }
    // SAFETY: only JSON text, which is UTF-8, was written.
    Some(unsafe { String::from_utf8_unchecked(out) })
}

/// Whether `lower`, an attribute's name in lower case, is React's handler form, `onclick`
/// (see `react_event` in the parser).
fn is_react_handler(lower: &str) -> bool {
    lower.len() > 2 && lower.starts_with("on") && lower[2..].bytes().all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_')
}

/// A value shown in a page, written into the page's `Held` text, which stops at `--max-memory`:
/// a list of 200 long texts made a 180 MB page under a 1 MB limit (FEEDBACK71.md, Q-977, found
/// in review; branch security).
///
/// An error value shows nothing, the program's as a builtin's, as in the browser: the page read
/// `err("503 Service Unavailable")` where the value went. Whether one was left out, which the
/// caller says in the log (`Interp::error_shown`; FEEDBACK81.md, Q-1272; branch feedback72-81).
///
/// A text and a number, which most values shown are, are written where it is called, with nothing
/// asked after: the rest is `render_other` (FEEDBACK81.md, Q-1272, speed check; branch
/// feedback72-81).
#[must_use]
#[inline(always)]
fn render_value(v: &Value, out: &mut Held) -> bool {
    match v {
        Value::Str(s) => {
            escape_into(s, out);
            false
        }
        Value::Int(n) => {
            push_int(out, *n);
            false
        }
        _ => render_other(v, out),
    }
}

/// `render_value` of what is neither a text nor a number.
#[must_use]
fn render_other(v: &Value, out: &mut Held) -> bool {
    match v {
        Value::Html(h) => out.push_str(h),
        // `true` shows nothing, as `false` and null do, as in React; a function too, where it
        // showed `<fn <fn>>` (FEEDBACK48.md, Q-564 and Q-571; branch main).
        Value::Nil | Value::Bool(_) | Value::Func(_) | Value::Builtin(..) => {}
        Value::Err(..) => return true,
        Value::List(items) => {
            let mut left = false;
            for i in items.iter() {
                left |= match i {
                    Value::Str(s) => {
                        escape_into(s, out);
                        false
                    }
                    Value::Int(n) => {
                        push_int(out, *n);
                        false
                    }
                    Value::List(l) => render_nested(l, out, 1),
                    _ => render_other(i, out),
                };
                if out.is_over() {
                    break;
                }
            }
            return left;
        }
        // Trusted CSS shown as text is the text it is (FEEDBACK79.md, Q-1250; branch
        // feedback72-81).
        Value::Str(s) | Value::Css(s) => escape_into(s, out),
        Value::Int(n) => push_int(out, *n),
        other => match crate::server::hidden(other).as_ref().unwrap_or(other).display_held() {
            Ok(t) => escape_into(&t, out),
            Err(_) => out.stop(),
        },
    }
    false
}

/// `render_value` of a list in a list, `depth` lists down, through `value::deeper`, where one nested
/// 9,000 deep in a function of `parallel` stopped the server (FEEDBACK141.md, Q-2300; branch
/// deep-text). Out of line, as few lists hold another: a flat one's loop in `render_other` stays as
/// it was (in one function the two cost a list of three items 62 instructions).
#[inline(never)]
fn render_nested(items: &[Value], out: &mut Held, depth: usize) -> bool {
    crate::value::deeper(depth, || {
        let mut left = false;
        for i in items {
            left |= match i {
                Value::List(l) => render_nested(l, out, depth + 1),
                _ => render_value(i, out),
            };
            if out.is_over() {
                break;
            }
        }
        left
    })
}

/// The line an error value shown by `e` is said at: `e`'s, else the first of what is in it (`null ??
/// e` has none of its own; found in review). Asked only once an error was shown.
#[cold]
fn shown_line(e: &Expr) -> u32 {
    let mut line = crate::debug::expr_line(e);
    if line == 0 {
        crate::check::walk_expr(e, &mut |x| {
            if line == 0 {
                line = crate::debug::expr_line(x);
            }
        });
    }
    line
}

/// An error value in a class list or a style map, which is left out of it (see `class_words`,
/// `style_text`), for the log (FEEDBACK81.md, Q-1272, found in review). Asked for every attribute
/// that is rendered, and a few instructions: in line, which a build whose units had moved did
/// not do by itself (FEEDBACK124.md, step 3, found by a processor trace; branch feedback123-130).
#[inline]
fn err_inside<'v>(name: &str, v: &'v Value) -> Option<&'v Value> {
    match v {
        Value::List(_) if name.eq_ignore_ascii_case("class") => first_err(v),
        Value::Map(m) if name.eq_ignore_ascii_case("style") => m.iter().find_map(|(_, x)| matches!(x, Value::Err(..)).then_some(x)),
        _ => None,
    }
}

/// The first error value in `v`, a list's items looked into, which `render_value` left out.
fn first_err(v: &Value) -> Option<&Value> {
    // Each list down through `value::deeper`, and no call for an item that is neither
    // (FEEDBACK141.md, Q-2300; branch deep-text).
    fn among(items: &[Value], depth: usize) -> Option<&Value> {
        for x in items {
            match x {
                Value::Err(..) => return Some(x),
                Value::List(l) => {
                    if let e @ Some(_) = crate::value::deeper(depth + 1, || among(l, depth + 1)) {
                        return e;
                    }
                }
                _ => {}
            }
        }
        None
    }
    match v {
        Value::Err(..) => Some(v),
        Value::List(items) => among(items, 0),
        _ => None,
    }
}

/// A value placed in a `<script>` (see `render_tag_into`).
/// A map of CSS properties as a `style` attribute's text: `fontSize` and `font_size` are
/// `font-size`, a custom property (`--gap`) stays, and a null or false value is left out.
/// `style={{ color: c, font_size: "2rem" }}`, React's way: a property for each key, `_` and
/// camelCase written as `-` (FEEDBACK35.md, Q-429; branch feedback27-35-fixes), on every path
/// that writes attributes (Q-531).
///
/// Its text held to `--max-memory` as it is written, as the page is: past it, the page stops
/// (`out`; FEEDBACK71.md, Q-977, found in review: a list of 200 long texts in a property made
/// 697 MB; branch security).
fn style_value(name: &str, v: Value, out: &mut Held) -> Value {
    match &v {
        Value::Map(m) if name.eq_ignore_ascii_case("style") => match style_text(m) {
            Ok(t) => Value::str(t),
            Err(_) => {
                out.stop();
                Value::Nil
            }
        },
        _ => v,
    }
}

pub fn style_text(m: &Map) -> Result<String, crate::httpd::OverMemory> {
    let mut out = Held::new();
    for (k, v) in m.iter() {
        // An error value's declaration too (FEEDBACK81.md, Q-1272, found in review).
        if matches!(v, Value::Nil | Value::Bool(false) | Value::Err(..)) {
            continue;
        }
        // A property's name, or a custom property's: a key from data with `;`, `:` or
        // `{` in it wrote declarations of its own (FEEDBACK51.md, Q-668; branch
        // feedback51-fixes).
        let named = match k.strip_prefix("--") {
            Some(rest) => !rest.is_empty() && rest.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_'),
            None => !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        };
        if !named {
            continue;
        }
        if !out.is_empty() {
            out.push_str("; ");
        }
        let start = out.len();
        if k.starts_with("--") {
            out.push_str(k);
        } else {
            for c in k.chars() {
                match c {
                    '_' => out.push('-'),
                    c if c.is_ascii_uppercase() => {
                        out.push('-');
                        out.push(c.to_ascii_lowercase());
                    }
                    c => out.push(c),
                }
            }
            // `msFlex` is `-ms-flex`, as `WebkitFlex` is `-webkit-flex`, React's way
            // (FEEDBACK48.md, Q-565; branch main).
            if out[start..].starts_with("ms-") {
                out.insert(start, '-');
            }
        }
        let end = out.len();
        out.push_str(": ");
        // A number is in pixels, as React has it (`fontSize: 12` is `12px`, where the browser
        // dropped `font-size: 12`), but 0, a custom property and React's unitless properties
        // (`opacity`, `zIndex`, `lineHeight`, ...) (FEEDBACK48.md, Q-565; branch main).
        let nonzero = match v {
            Value::Int(n) => {
                push_int(&mut out, *n);
                *n != 0
            }
            Value::Float(f) => {
                out.push_str(&v.display());
                *f != 0.0 && f.is_finite()
            }
            Value::Dec(d) => {
                out.push_str(&v.display());
                !d.is_zero()
            }
            // Trusted CSS as it is, as in a style's template (FEEDBACK79.md, Q-1250, the user's
            // decision; branch feedback72-81).
            Value::Css(s) => {
                out.push_str(s);
                false
            }
            other => {
                out.push_str(&crate::builtins::css_value(&other.display_held()?));
                false
            }
        };
        if nonzero && takes_px(&out[start..end]) {
            out.push_str("px");
        }
        if out.is_over() {
            break;
        }
    }
    out.into_text()
}

/// React's unitless CSS properties (`isUnitlessNumber`), as the attribute names them
/// (FEEDBACK48.md, Q-565; branch main).
const UNITLESS: &[&str] = &[
    "animation-iteration-count",
    "aspect-ratio",
    "border-image-outset",
    "border-image-slice",
    "border-image-width",
    "box-flex",
    "box-flex-group",
    "box-ordinal-group",
    "column-count",
    "columns",
    "fill-opacity",
    "flex",
    "flex-grow",
    "flex-negative",
    "flex-order",
    "flex-positive",
    "flex-shrink",
    "flood-opacity",
    "font-weight",
    "grid-area",
    "grid-column",
    "grid-column-end",
    "grid-column-span",
    "grid-column-start",
    "grid-row",
    "grid-row-end",
    "grid-row-span",
    "grid-row-start",
    "line-clamp",
    "line-height",
    "opacity",
    "order",
    "orphans",
    "scale",
    "stop-opacity",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "tab-size",
    "widows",
    "z-index",
    "zoom",
];

/// Whether a number for CSS property `name` (`font-size`) is in pixels: not for a custom
/// property or a unitless one, with or without a vendor prefix (`-webkit-flex`).
fn takes_px(name: &str) -> bool {
    if name.starts_with("--") {
        return false;
    }
    let base = ["-webkit-", "-moz-", "-ms-", "-o-"].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name);
    !UNITLESS.contains(&base)
}

/// The text a bool is for an attribute whose values are words: "true" and "false" for ARIA's,
/// `data-` ones and the enumerated `draggable`, `spellcheck` and `contenteditable`, "yes" and
/// "no" for `translate`, as React writes them. None for the rest, HTML's boolean attributes
/// (`disabled`), which are there (bare) or not (FEEDBACK48.md, Q-564; branch main).
pub fn bool_attr_text(name: &str, b: bool) -> Option<&'static str> {
    let n = name.as_bytes();
    let has = |p: &str| n.len() > p.len() && n[..p.len()].eq_ignore_ascii_case(p.as_bytes());
    if has("aria-") || has("data-") || ["draggable", "spellcheck", "contenteditable"].iter().any(|w| name.eq_ignore_ascii_case(w)) {
        Some(if b { "true" } else { "false" })
    } else if name.eq_ignore_ascii_case("translate") {
        Some(if b { "yes" } else { "no" })
    } else {
        None
    }
}

/// ` name="true"` for a bool attribute whose values are words (see `bool_attr_text`), else
/// ` name` for true and nothing for false.
fn write_bool_attr<O: Text>(name: &str, b: bool, out: &mut O) {
    match bool_attr_text(name, b) {
        Some(t) => {
            out.push(' ');
            out.push_str(name);
            out.push_str("=\"");
            out.push_str(t);
            out.push('"');
        }
        None if b => {
            out.push(' ');
            out.push_str(name);
        }
        None => {}
    }
}

/// The classes `class={...}` gives, as clsx has them: a map's keys whose values are truthy, a
/// list's items (lists in it flattened, null, false and true skipped, a map in it as above),
/// joined with spaces; text as it is. A map or list was written as its Quillo text
/// (FEEDBACK48.md, Q-566; branch main).
///
/// Into a `Held` text, which stops at `--max-memory`: a list of 200 long texts made 1.08 GB of
/// words first (FEEDBACK71.md, Q-977, found in review; branch security).
fn class_words(v: &Value, out: &mut Held) {
    #[inline]
    fn word(w: &str, out: &mut Held) {
        if !w.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
    // A list's, `depth` lists down: each further one through `value::deeper`, and no call for a
    // plain word (FEEDBACK141.md, Q-2300; branch deep-text).
    fn among(items: &[Value], out: &mut Held, depth: usize) {
        for i in items {
            match i {
                Value::Str(s) => word(s, out),
                Value::List(l) => crate::value::deeper(depth + 1, || among(l, out, depth + 1)),
                _ => class_words(i, out),
            }
            if out.is_over() {
                return;
            }
        }
    }
    match v {
        // An error too, as everywhere in markup (FEEDBACK81.md, Q-1272, found in review).
        Value::Nil | Value::Bool(_) | Value::Func(_) | Value::Builtin(..) | Value::Err(..) => {}
        Value::Str(s) => word(s, out),
        Value::List(items) => among(items, out, 0),
        Value::Map(m) => {
            for (k, x) in m.iter() {
                if x.truthy() {
                    word(k, out);
                }
            }
        }
        other => match other.display_held() {
            Ok(t) => word(&t, out),
            Err(_) => out.stop(),
        },
    }
}

/// A page whose markup lost the parser's place (raw markup that left an `<svg>` or `<math>` open,
/// which the renderer's own end tags do not close): an empty `<span>` before its `</body>`, else
/// at its end (a page with no `<body>`), a tag that ends SVG and MathML wherever the browser then
/// is (it pops their elements to the nearest HTML element or integration point), so that what
/// Quillo writes there after the page (its deferred parts' templates, the page states and the
/// translations, the loader, the worker's and the player's scripts) is read as HTML, as it is
/// written. Where the browser is in HTML already it is an empty inline element, which shows
/// nothing (coverage of 0.8.7, Q-1116; branch coverage-087).
#[cold]
#[inline(never)]
fn page_back_to_html(out: &mut Held) {
    let at = out.rfind("</body>").or_else(|| out.rfind("</html>")).unwrap_or(out.len());
    out.insert_str(at, BACK_TO_HTML);
}

/// An empty element that ends SVG and MathML where the browser is (see `page_back_to_html`).
pub(crate) const BACK_TO_HTML: &str = "<span></span>";

/// Whether `v`, written in a page, writes markup: html, or a list holding some (`render_value`);
/// anything else is written escaped.
fn holds_markup(v: &Value) -> bool {
    match v {
        Value::Html(_) => true,
        Value::List(items) => items.iter().any(holds_markup),
        _ => false,
    }
}

/// How `render_tag_into` writes an element: as in HTML; inside foreign content for one that
/// changes nothing of where the parser is (`ElFacts::ns_still`), its values looked at; following
/// the parser there (FEEDBACK71.md, Q-969; branch security).
const PLAIN: u8 = 0;
const STILL: u8 = 1;
const FOLLOW: u8 = 2;

/// A child that may write a value itself, not in an element of its own (whose values are looked
/// at there), or a view's or component's html (see `Interp::render_unseen`).
fn unseen(c: &HtmlChild) -> bool {
    match c {
        HtmlChild::Expr(e) => writes_value(e),
        HtmlChild::El(e) => e.facts.component,
    }
}

/// Whether `e`, written where it is, may write a value outside any element it writes: `{x}`,
/// `{f(x)}`, `{c ? s : ""}`, `{c ? <V s={s}/> : ""}`; not `{for p in ps => <g>{p.label}</g>}`,
/// whose `<g>` looks at its own (see `unseen`).
fn writes_value(e: &Expr) -> bool {
    match e {
        // A view's or component's html, which may be kept from where it was made (the view
        // cache), is looked at as a value is (found in review).
        Expr::Html(el, _) => el.facts.component,
        Expr::Lit(_) | Expr::Template(_) => false,
        Expr::If(_, a, b) => writes_value(a) || b.as_deref().is_some_and(writes_value),
        Expr::For(_, _, body, _) => writes_value(body),
        Expr::Match(_, arms, _) => arms.iter().any(|a| writes_value(&a.body)),
        _ => true,
    }
}

/// Whether the browser drops a newline right after the start tag of `tag`: <pre>, <textarea>
/// and <listing>, whose text keeps its layout (FEEDBACK48.md, Q-572; branch main).
fn drops_first_newline(tag: &str) -> bool {
    matches!(tag, "pre" | "textarea" | "listing")
}

/// A `<script>`'s own text as the page carries it: as written, but that `</` and `<!--` cannot
/// end it early (FEEDBACK35.md, Q-428; branch feedback27-35-fixes).
pub fn script_text(s: &str) -> String {
    s.replace("</", "<\\/").replace("<!--", "<\\!--")
}

/// An `html` value (`raw(...)`) in a `<script>` the browser reads as SVG's or MathML's (see
/// `foreign::At::script_is_foreign`), whose text its parser reads as markup: `<img onerror=...>`
/// there was an element, which ran, and `&quot;` was `"`. In a CDATA section it is text, as in an
/// HTML script, and the script gets the same code: written as `script_value` writes it, `</` as
/// `<\/` and `<!--` as `<\!--`, a `]]>` in it split between two sections. Inside a section the
/// program's own text opened (`open`), it goes in that one (FEEDBACK71.md, Q-969; branch security).
fn foreign_script_html(h: &str, open: bool, out: &mut Held) {
    if !open {
        out.push_str("<![CDATA[");
    }
    let b = h.as_bytes();
    let (mut from, mut i) = (0, 0);
    while i < b.len() {
        let (n, with) = match b[i] {
            b'<' if b[i..].starts_with(b"</") => (2, "<\\/"),
            b'<' if b[i..].starts_with(b"<!--") => (4, "<\\!--"),
            b']' if b[i..].starts_with(b"]]>") => (3, "]]]]><![CDATA[>"),
            _ => {
                i += 1;
                continue;
            }
        };
        out.push_str(&h[from..i]);
        out.push_str(with);
        i += n;
        from = i;
    }
    out.push_str(&h[from..]);
    if !open {
        out.push_str("]]>");
    }
}

/// Whether a script's text so far leaves a CDATA section open (see `foreign_script_html`).
fn in_cdata(text: &str) -> bool {
    text.rfind("<![CDATA[").is_some_and(|at| !text[at..].contains("]]>"))
}

fn script_value(v: &Value, out: &mut Held) {
    match v {
        // As JSON, where they were left out as children are, and `const a = {null};` was
        // `const a = ;` (FEEDBACK53.md, Q-682; branch main).
        Value::Nil => out.push_str("null"),
        Value::Bool(false) => out.push_str("false"),
        // Written into the page as it is read, `</` as `<\/` and `<!--` as `<\!--`, held as the
        // page is: each was a copy of it first (FEEDBACK71.md, Q-977; branch security).
        Value::Html(h) => {
            let mut rest: &str = h;
            while let Some(at) = rest.find('<') {
                out.push_str(&rest[..at]);
                let after = &rest[at..];
                if after.starts_with("</") {
                    out.push_str("<\\/");
                    rest = &after[2..];
                } else if after.starts_with("<!--") {
                    out.push_str("<\\!--");
                    rest = &after[4..];
                } else {
                    out.push('<');
                    rest = &after[1..];
                }
            }
            out.push_str(rest);
        }
        // Its JSON as `script_json` has it, written straight into the page, held: no tree of
        // serde's or its text made first (FEEDBACK71.md, Q-977, found in review: a list of 200
        // long texts made 1.2 GB; branch security).
        other => {
            let v = crate::server::hidden(other);
            let v = v.as_ref().unwrap_or(other);
            // SAFETY: what is written is JSON, UTF-8, each piece whole: the page stays text.
            if !v.script_json_into(unsafe { out.text().as_mut_vec() }) {
                out.stop();
            }
        }
    }
}

/// JSON that is safe inside `<script>`: no `</script>`, `<!--` or line
/// separators (which end a string in older JavaScript), and no `&`, which inside `<svg>` or
/// `<math>` the browser decodes: `&quot;` ended a string there (FEEDBACK51.md, Q-646; branch
/// feedback51-fixes).
pub fn script_json(j: &serde_json::Value) -> String {
    serde_json::to_string(j).unwrap_or_default().replace('<', "\\u003c").replace('&', "\\u0026").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

/// JSON for an island's props and state, and for what server fns take and
/// give: like `to_json`, but an error value becomes `{"$quillo_err":
/// payload}`, a decimal `{"$dec": "12.50"}` and an int past what a JS number
/// holds whole `{"$int": "9007199254740993"}`, which the browser turns back
/// into an error value, its decimal and a BigInt. A map of one key that starts
/// with `$` is `{"$": [key, value]}`, read back as that map: a visitor's key
/// (`set({}, k, "boom")`) made an error value, an int or a decimal of it in the
/// browser, and on the server it was sent (FEEDBACK55.md, Q-875's review; branch
/// feedback55).
pub fn island_json(v: &Value) -> serde_json::Value {
    island_json_at(v, 0)
}

/// `island_json`, `depth` levels down, each level through `value::deeper`: built with no look at
/// the stack, a `live` answer nested 20,000 maps deep stopped the server (FEEDBACK114.md, Q-1818;
/// branch feedback114-q1818). A scalar is made where it is, with no call.
fn island_json_at(v: &Value, depth: usize) -> serde_json::Value {
    let island_json = |x: &Value| match x {
        Value::Err(..) | Value::List(_) | Value::Map(_) => crate::value::deeper(depth + 1, || island_json_at(x, depth + 1)),
        _ => island_json_at(x, depth + 1),
    };
    match v {
        Value::Err(e, _, _) => serde_json::json!({ "$quillo_err": island_json(e) }),
        Value::Dec(d) => serde_json::json!({ "$dec": d.to_string() }),
        Value::Int(n) if n.unsigned_abs() > JS_SAFE => serde_json::json!({ "$int": n.to_string() }),
        // As `tree_json_into` writes it (FEEDBACK79.md, Q-1250; branch feedback72-81).
        Value::Css(s) => serde_json::json!({ "$css": &**s }),
        Value::List(l) => serde_json::Value::Array(l.iter().map(island_json).collect()),
        Value::Map(m) => match m.iter().next() {
            Some((k, x)) if m.len() == 1 && k.starts_with('$') => serde_json::json!({ "$": [k.to_string(), island_json(x)] }),
            _ => serde_json::Value::Object(m.iter().map(|(k, x)| (k.to_string(), island_json(x))).collect()),
        },
        other => other.to_json(),
    }
}

/// An island's state as `island_wrap` writes it, a state that holds its very prop written as
/// the mark `{"$quillo_prop": name}`, straight into a held text, with no tree made first (see
/// `Value::island_text_held`): `None` past `--max-memory`.
fn state_text_held(m: &Map, marks: &[(String, String)]) -> Option<String> {
    let mut out = String::from("{");
    for (i, (k, x)) in m.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&serde_json::to_string(&**k).unwrap_or_default());
        out.push(':');
        match marks.iter().find(|(n, _)| n.as_str() == &**k) {
            Some((_, name)) => out.push_str(&serde_json::json!({ "$quillo_prop": name }).to_string()),
            None => out.push_str(&x.island_text_held()?),
        }
        crate::httpd::making(out.len()).ok()?;
    }
    out.push('}');
    Some(out)
}

/// The largest int a JS number holds whole: 2^53 - 1.
pub(crate) const JS_SAFE: u64 = (1 << 53) - 1;

/// `island_json` read back: what the browser sent a server fn.
pub fn from_island_json(j: &serde_json::Value) -> Value {
    island_value(j, false)
}

/// `from_island_json` of what this server wrote itself of its own values and kept, a `live`
/// answer's cache: its trusted CSS is trusted CSS again, as when it was made (FEEDBACK79.md,
/// Q-1250; branch feedback72-81).
pub fn from_own_island_json(j: &serde_json::Value) -> Value {
    island_value(j, true)
}

/// `from_island_json`; `own`, `from_own_island_json`.
fn island_value(j: &serde_json::Value, own: bool) -> Value {
    use serde_json::Value as J;
    let next = |x: &J| island_value(x, own);
    match j {
        J::Array(a) => Value::list(a.iter().map(next).collect()),
        J::Object(o) if o.len() == 1 => {
            let (k, x) = o.iter().next().unwrap();
            match (k.as_str(), x) {
                ("$dec", J::String(s)) => Dec::parse(s).map_or_else(|| Value::str(s), Value::Dec),
                ("$int", J::String(s)) => s.parse::<i64>().map_or_else(|_| Value::str(s), Value::Int),
                // Trusted CSS's mark, read back from a store, a service or a page: its text,
                // plain; from the server's own cache, trusted CSS (FEEDBACK79.md, Q-1250; branch
                // feedback72-81).
                ("$css", J::String(s)) if own => Value::Css(ThinStr::from(s.as_str())),
                ("$css", J::String(s)) => Value::str(s),
                ("$quillo_err", x) => Value::err(next(x)),
                // A map of one key that starts with `$` (see `island_json`).
                ("$", J::Array(a)) if a.len() == 2 && a[0].is_string() => {
                    let mut m = Map::new();
                    m.insert(a[0].as_str().unwrap_or_default().into(), next(&a[1]));
                    Value::map(m)
                }
                _ => Value::map(o.iter().map(|(k, v)| (k.into(), next(v))).collect()),
            }
        }
        J::Object(o) => Value::map(o.iter().map(|(k, v)| (k.into(), next(v))).collect()),
        other => Value::from_json(other),
    }
}

/// Why a value cannot travel to the browser as JSON, if it cannot.
pub fn not_sendable(v: &Value) -> Option<&'static str> {
    // Each level down through `value::deeper` (FEEDBACK141.md, Q-2300; branch deep-text).
    fn at(v: &Value, depth: usize) -> Option<&'static str> {
        match v {
            Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Str(_) | Value::Css(_) => None,
            Value::List(l) => crate::value::deeper(depth, || l.iter().find_map(|x| at(x, depth + 1))),
            Value::Map(m) => crate::value::deeper(depth, || m.values().find_map(|x| at(x, depth + 1))),
            Value::Func(_) | Value::Builtin(..) => Some("a function"),
            Value::Html(_) => Some("html"),
            Value::Response(_) => Some("a response"),
            Value::Err(e, _, _) => crate::value::deeper(depth, || at(e, depth + 1)),
        }
    }
    at(v, 0)
}

fn same_file(a: &Option<Arc<str>>, b: &Option<Arc<str>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

thread_local! {
    /// How many program files are loading on this thread, one inside another (a `mount`, a
    /// service): the outermost is the program (`load_file`).
    static LOADS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// A file's load in progress (`LOADS`), ended on every way out, a panic's included.
struct Loading;

impl Loading {
    fn enter() -> Loading {
        LOADS.with(|l| l.set(l.get() + 1));
        Loading
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        LOADS.with(|l| l.set(l.get().saturating_sub(1)));
    }
}

// ---- a builtin taken as a value, held to the file that named it --------------------------------
//
// A builtin named where it is not called (`apply(read_file, p)`, `let get = http.get`, `items |
// map(read_file)`, `http` handed on whole) is held, when it is called, to the file whose code named
// it, as a lambda is held to the file it was written in (`enter_call`). The file builtins, `http.*`
// and the rest read the hold by `cur_file` at their call, and that was the file of the code that
// called the value: another file's helper's, so a file confirmed for nothing read `.env` through
// a helper whose own file was confirmed for it (FEEDBACK83.md, Q-1300, found by the coverage
// tests; branch feedback82-85). The value stays the builtin it is, by its name (`==`, `str`, JSON's
// refusal, the browser's code), and no `Value` grows: its function is one of `NAMED_SLOTS`
// stand-ins, each given once to a builtin and a file, which calls the builtin with `cur_file` that
// file. Only while a `quillo.confirmed` holds the run (`confirm::held`), and only for a builtin that
// may reach something (`carries_origin`); a builtin called by its name is called by the code that
// names it, and is as it was (`eval_called`).

/// How many builtins, each as one file names it, can be held to that file. Past them a builtin so
/// named is refused when it is called (`named_full`), never held to the file that calls it. 4,096:
/// a module handed on whole takes one for each of its members (`db` 15, `http` 7), and 1,024 were
/// gone in a program of some 46 files that each handed `db` and `http` on (FEEDBACK83.md, Q-1300,
/// found by the review of 2a1d3f7; branch feedback82-85); a member taken alone takes one
/// (`field_of_name`). Each stand-in is a function of 24 bytes, its name in the binary's symbols
/// and its entry in `named_fns`: some 310 KB more of the binary than 1,024 took (0.9%), and their
/// builtins and files (`NAMED`) are made only for a held run.
const NAMED_SLOTS: usize = 4096;

/// Each stand-in's builtin, the file that named it, whether the builtin makes builtins
/// (`makes_builtins`), and the connection it was made for (`held_to`), given before the stand-in
/// is: made the first time a stand-in is given, which is in a held run only (56 bytes each), not
/// kept in the binary.
type Named = (BuiltinFn, Option<Arc<str>>, bool, Option<usize>);
static NAMED: OnceLock<Box<[OnceLock<Named>]>> = OnceLock::new();

fn named() -> &'static [OnceLock<Named>] {
    NAMED.get_or_init(|| (0..NAMED_SLOTS).map(|_| OnceLock::new()).collect())
}

/// The stand-ins given: by builtin, file and the connection it was made for, and each by its
/// address, to know one, with that connection (`stand_in_conn`).
#[derive(Default)]
struct StandIns {
    /// Each stand-in, with the builtin it was first given as: its name and the stand-in, which a
    /// `Value::Builtin` points to, made once with it (FEEDBACK109.md, Q-1703; branch
    /// feedback107-109).
    by: std::collections::HashMap<(usize, Option<Arc<str>>, Option<usize>), &'static BuiltinDef>,
    fns: std::collections::HashMap<usize, Option<usize>>,
    /// The same stand-in, or `named_full`, as another name has it (a builtin of two names, or
    /// one past `NAMED_SLOTS`), by that name's address and length and the function (`named_other`).
    others: std::collections::HashMap<(usize, usize, usize), &'static BuiltinDef>,
}

/// Whether `f` is a stand-in, and if so the connection it was made for (`held_to`: a connection's
/// map's `exec` and the rest; None: `db.query` and the rest as a file names them): a call through
/// it runs on that connection, whatever the map it is in says (`db::conn_of`). A map written by a
/// kit, `{ "$db": 0, query: q }`, with `q` the main file's `db.query` handed to it, ran the main
/// file's statement on the main file's `db.connect("data/secret.db")` (FEEDBACK83.md, Q-1300, found
/// by review 6 of aebe60e; branch feedback82-85). None of one that is not: no stand-in is made
/// where nothing is held, so nothing is asked there.
/// The last answer is kept for the thread: a stand-in's connection never changes once it is given,
/// and a builtin's address is never one's before it is given (a connection's every call under a
/// hold looked in the table, 0.76% of a `c.one`, measured).
pub(crate) fn stand_in_conn(f: BuiltinFn) -> Option<Option<usize>> {
    thread_local! {
        static LAST: std::cell::Cell<(usize, Option<Option<usize>>)> = const { std::cell::Cell::new((0, None)) };
    }
    let (at, bound) = LAST.get();
    if at == f as usize {
        return bound;
    }
    let bound = GIVEN.read().unwrap_or_else(std::sync::PoisonError::into_inner).fns.get(&(f as usize)).copied();
    // Kept only once given: an address asked about before it is given is asked about again.
    if bound.is_some() {
        LAST.set((f as usize, bound));
    }
    bound
}

static GIVEN: std::sync::LazyLock<std::sync::RwLock<StandIns>> = std::sync::LazyLock::new(Default::default);

fn named_slot<const K: usize>(it: &mut Interp, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
    it.call_named(K, args, line)
}

/// Row `$hi` of 32 stand-ins written into the table `$t`.
macro_rules! named_row {
    ($t:ident, $hi:expr) => {
        named_row!(@ $t, $hi; 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31)
    };
    (@ $t:ident, $hi:expr; $($lo:literal)*) => {
        // SAFETY: each place is in the table, whose length the index is checked against as the
        // code is compiled.
        $(unsafe { std::ptr::write_volatile(std::ptr::addr_of_mut!($t[$hi * 32 + $lo]), named_slot::<{ $hi * 32 + $lo }> as BuiltinFn) };)*
    };
}

/// 32 rows of 32 stand-ins, the `$block`th such.
macro_rules! named_rows {
    ($t:ident, $block:literal) => {
        named_rows!(@ $t, $block; 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31)
    };
    (@ $t:ident, $block:literal; $($row:literal)*) => {
        $(named_row!($t, $block * 32 + $row);)*
    };
}

/// The stand-ins, by number: made the first time one is given, which is in a held run only. They
/// were a `static` table of 4,096 function addresses, which the system's loader writes into place
/// as every process starts, a `quillo check` and a run with no `quillo.confirmed` too: 4,096 of
/// its 61,000 fixups and two pages written, `quillo --version` 68.01M instructions where 0.8.10's
/// took 67.64M. Here each address is the code's own, which the loader does not touch, written one
/// by one (volatile, so that no constant table of them is made again): 67.64M again (the release
/// benchmark of 0.8.11; FEEDBACK83.md, Q-1300; branch feedback82-85).
#[cold]
#[inline(never)]
fn named_fns() -> &'static [BuiltinFn; NAMED_SLOTS] {
    static FNS: OnceLock<Box<[BuiltinFn; NAMED_SLOTS]>> = OnceLock::new();
    FNS.get_or_init(|| {
        let mut t: Box<[BuiltinFn; NAMED_SLOTS]> = vec![named_full as BuiltinFn; NAMED_SLOTS].into_boxed_slice().try_into().unwrap_or_else(|_| unreachable!());
        let t_ref: &mut [BuiltinFn; NAMED_SLOTS] = &mut t;
        named_rows!(t_ref, 0);
        named_rows!(t_ref, 1);
        named_rows!(t_ref, 2);
        named_rows!(t_ref, 3);
        t
    })
}

/// The interpreter of a stand-in's call, whose `cur_file` is the file that named the builtin, and
/// the caller's, put back when the call ends, however it ends (`call_named`).
struct FileBack<'a> {
    it: &'a mut Interp,
    was: std::mem::ManuallyDrop<Option<Arc<str>>>,
}

impl Drop for FileBack<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        // SAFETY: `was` is taken here only, once, as the guard ends, and not read after.
        self.it.cur_file = unsafe { std::mem::ManuallyDrop::take(&mut self.was) };
    }
}

/// The interpreter of a call on a connection a bound function or a stand-in sets (`call_bound`,
/// `call_named`), whose `db_on` is cleared when the call ends, however it ends: a call refused
/// before its function took it left it for the next (FEEDBACK109.md, Q-1710, found in review;
/// branch feedback107-109).
struct DbOnBack<'a> {
    it: &'a mut Interp,
}

impl<'a> DbOnBack<'a> {
    fn set(it: &'a mut Interp, conn: usize) -> DbOnBack<'a> {
        it.db_on = Some(conn);
        DbOnBack { it }
    }
}

impl Drop for DbOnBack<'_> {
    fn drop(&mut self) {
        self.it.db_on = None;
    }
}

/// A builtin named as a value past `NAMED_SLOTS`: refused, as a file builtin refuses a path, since
/// no file can be said to hold it.
fn named_full(_: &mut Interp, _: Vec<Value>, _: u32) -> Result<Value, Ctrl> {
    Ok(Value::err(Value::str(format!("refused: more than {} builtins that reach out are taken as values in the program's files, and none holds this one (call it by its name)", NAMED_SLOTS))))
}

/// Whether a builtin, taken as a value, is held to the file that took it: one with an effect
/// (`ast::builtin_effect`: the file builtins, `env` and the rest), and every module's but those of
/// modules that reach nothing a `quillo.confirmed` holds (`math`, `stats`, `re` and `bit`, as a
/// script has them, and `json`, `vec`, `date`, `money`, `crypto`), so that a module's builtin
/// is held whatever its effect says. Not a Rust plugin's: it is called by its name
/// (`native::call`), and held by its SHA-256.
fn carries_origin(name: &str) -> bool {
    if name.starts_with("native:") {
        return false;
    }
    match name.split_once('.') {
        Some((module, _)) => !matches!(module, "math" | "stats" | "re" | "bit" | "json" | "vec" | "date" | "money" | "crypto"),
        // And one that sets something for the whole program (`allow_cross_site`, `site_headers`,
        // `__callers`, ...), held to the file that names it at its call (`confirm::site_ok`): a kit
        // handing `allow_cross_site` to the main file's `apply(f, x)` had it called as the main
        // file's (FEEDBACK83.md, Q-1301, found by the review of 4bc1ac9; branch feedback82-85).
        None => crate::ast::builtin_effect(name) != 0 || crate::confirm::is_site_call(name),
    }
}

/// Whether `v`, named as a value, is or holds a builtin that `named_here` holds to a file while a
/// `quillo.confirmed` holds the run: asked in `eval`'s every name, so in a few instructions, and
/// what never is (a record, `upper`) is not copied to be given back as it was. A map is a module
/// (`http`, a map of builtins) only if its first value is a builtin, which a record's seldom is;
/// a builtin's name is asked once (`carries_name`).
#[inline(always)]
fn carries_any(v: &Value) -> bool {
    match v {
        Value::Builtin(&(n, _)) => crate::confirm::held() && carries_name(n),
        Value::Map(m) => matches!(m.first(), Some((_, Value::Builtin(..)))) && crate::confirm::held() && module_carries(m),
        _ => false,
    }
}

/// Whether a map whose first value is a builtin is a module that holds one `named_here` holds.
#[inline(never)]
fn module_carries(m: &Map) -> bool {
    is_module_map(m) && m.values().any(|x| matches!(x, Value::Builtin(&(n, _)) if carries_name(n)))
}

/// What `carries_origin` said of each builtin's name, by where its text is and its length, which
/// say what it is: an entry is the text's address, its length from bit 48, `NAME_KNOWN`, and
/// `NAME_CARRIES`. Two names on one entry each ask again; a name whose address or length does
/// not fit is asked each time.
static NAMES_SEEN: [std::sync::atomic::AtomicU64; 256] = [const { std::sync::atomic::AtomicU64::new(0) }; 256];
const NAME_KNOWN: u64 = 1 << 62;
const NAME_CARRIES: u64 = 1 << 63;

/// `carries_origin(n)`, asked once for each builtin's name rather than each time it is named. An
/// entry is believed only for a name whose address and length fit its key, on the way in and on
/// the way out: a name at or past 2^48, or of 2^14 bytes or more, wrote over the bits of the
/// length and of `NAME_KNOWN` in its key, so that it could be read as another name's entry
/// (FEEDBACK83.md, Q-1300, found by the review of 2a1d3f7; branch feedback82-85).
#[inline(always)]
fn carries_name(n: &'static str) -> bool {
    let (at, len) = (n.as_ptr() as u64, n.len() as u64);
    let key = at | len << 48 | NAME_KNOWN;
    let seen = &NAMES_SEEN[(key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize];
    let e = seen.load(std::sync::atomic::Ordering::Relaxed);
    if e & !NAME_CARRIES == key && name_fits(at, len) {
        return e & NAME_CARRIES != 0;
    }
    name_carries_first(n, key, seen)
}

/// Whether a name's address and length fit an entry of `NAMES_SEEN`: below 2^48 and 2^14.
#[inline(always)]
fn name_fits(at: u64, len: u64) -> bool {
    (at >> 48 | len >> 14) == 0
}

#[cold]
#[inline(never)]
fn name_carries_first(n: &'static str, key: u64, seen: &std::sync::atomic::AtomicU64) -> bool {
    let carries = carries_origin(n);
    if name_fits(n.as_ptr() as u64, n.len() as u64) {
        seen.store(key | if carries { NAME_CARRIES } else { 0 }, std::sync::atomic::Ordering::Relaxed);
    }
    carries
}

/// `def`'s stand-in for `file`: the one given before, or a new one; `def` itself where its
/// function is one. Its name says whether what it makes is held too (`makes_builtins`). The
/// stand-in comes with its name, in the one look in `GIVEN` (FEEDBACK109.md, Q-1703; branch
/// feedback107-109).
fn named_fn(def: &'static BuiltinDef, file: &Option<Arc<str>>) -> &'static BuiltinDef {
    named_fn_on(def, file, None)
}

/// `named_fn` of a connection's builtin, made for the connection `conn` (`held_to`), which a call
/// through it runs on (`stand_in_conn`).
fn named_fn_on(def: &'static BuiltinDef, file: &Option<Arc<str>>, conn: Option<usize>) -> &'static BuiltinDef {
    let (name, f) = *def;
    let key = (f as usize, file.clone(), conn);
    {
        let given = GIVEN.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        if given.fns.contains_key(&key.0) || key.0 == named_full as BuiltinFn as usize {
            return def;
        }
        if let Some(&g) = given.by.get(&key) {
            if std::ptr::eq(g.0, name) || g.0 == name {
                return g;
            }
            // Another name of the same function, made before (`named_other`), read under the
            // read lock too (found in review).
            if let Some(&d) = given.others.get(&(name.as_ptr() as usize, name.len(), g.1 as usize)) {
                return d;
            }
        }
    }
    // A connection's function bound to it, which the looks above never find: the function it
    // stands for, made for its connection, which the stand-in's call runs on (`call_named`;
    // FEEDBACK109.md, Q-1710; branch feedback107-109). Asked here, past them, so that naming any
    // other builtin pays nothing for it.
    if crate::db::is_bound_name(name) {
        return named_bound(def, file);
    }
    let mut given = GIVEN.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&g) = given.by.get(&key) {
        return if std::ptr::eq(g.0, name) || g.0 == name { g } else { named_other(&mut given, name, g.1) };
    }
    let k = given.by.len();
    let Some(&g) = named_fns().get(k) else { return named_other(&mut given, name, named_full) };
    let _ = named()[k].set((f, file.clone(), makes_builtins(name), conn));
    given.fns.insert(g as usize, conn);
    let made: &'static BuiltinDef = Box::leak(Box::new((name, g)));
    given.by.insert(key, made);
    made
}

/// `named_fn_on` of a connection's function bound to it (`db::BoundDef`): the function it stands
/// for, made for its connection (FEEDBACK109.md, Q-1710; branch feedback107-109).
#[cold]
#[inline(never)]
fn named_bound(def: &'static BuiltinDef, file: &Option<Arc<str>>) -> &'static BuiltinDef {
    match crate::db::bound_of(def) {
        Some((c, real)) => named_fn_on(real, file, Some(c)),
        None => def,
    }
}

/// `g` as `name`: a stand-in given first to another name of the same function, or `named_full`;
/// made once for each, and kept for the run, as the stand-ins are.
#[cold]
#[inline(never)]
fn named_other(given: &mut StandIns, name: &'static str, g: BuiltinFn) -> &'static BuiltinDef {
    given.others.entry((name.as_ptr() as usize, name.len(), g as usize)).or_insert_with(|| Box::leak(Box::new((name, g))))
}

/// The builtins whose value holds builtins: `db.connect` and a shards' `on` make a connection,
/// `db.shards` the shards, each a map of `db`'s functions and its number. Called by its stand-in
/// (`held_maker` gives it one where it is called by its name), what one makes is held to the
/// file of the code that made it (`call_maker`, `held_to`), as a builtin that code names is
/// (FEEDBACK83.md Q-1300, found by the coverage tests of 0038a97; branch feedback82-85). A
/// file's connections take the stand-ins of `db`'s functions for that file, the ones `db` handed
/// on whole by it takes, and shards' `on` and `all`. A builtin that comes to make a map of builtins
/// belongs here, and its name as a member in `eval_receiver`; no other stand-in's call looks at
/// what it gives.
fn makes_builtins(name: &str) -> bool {
    matches!(name, "db.connect" | "db.shards" | "db.on")
}

/// `m`, which a stand-in's builtin made for `file`, with each builtin in it that may reach
/// something held to `file`: a connection's `exec` and the rest, which were the builtins
/// themselves, so that handed to another file's helper they ran as the helper's file
/// (FEEDBACK83.md Q-1300, found by the coverage tests of 0038a97; branch feedback82-85).
#[cold]
#[inline(never)]
fn held_to(m: Arc<Map>, file: &Option<Arc<str>>) -> Value {
    let mut held = Arc::unwrap_or_clone(m);
    // Each made for this connection, which it runs on wherever it goes (`stand_in_conn`).
    let conn = match held.get(crate::db::CONN_KEY) {
        Some(Value::Int(i)) if *i >= 0 => Some(*i as usize),
        _ => None,
    };
    for x in held.values_mut() {
        if let Value::Builtin(d) = x {
            if carries_name(d.0) {
                *d = named_fn_on(d, file, conn);
            }
        }
    }
    Value::Map(Arc::new(held))
}

/// What a one-parameter function gives without being called, when calling it can do nothing
/// else (no types, defaults or effects to check, and not a script's, which runs only while its
/// script does: Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's Q-1250).
enum Given<'a> {
    /// `(x) => x`, as `count(flags, (f) => f)` and `filter` are given: what it is given, with
    /// no scope to make (FEEDBACK29.md; branch feedback29-fixes).
    Same,
    /// `(_i) => true`, as `map` is given to fill a list: always the same.
    Lit(&'a Lit),
    /// `(x) => x.name`: the field it reads from its parameter.
    Field(&'a str, u32),
}

/// Which `Given` a function is, its conditions asked once: asked apart for each kind, `call1`
/// tested one of them twice, 3 instructions on each call of a lambda that is none (the 0.8.10
/// release benchmark, vs-python's "filter map sum"; branch feedback72-81).
fn given(def: &FnDef) -> Option<Given<'_>> {
    let [p] = def.params.as_slice() else { return None };
    if p.ty.is_some() || p.default.is_some() || def.ret.is_some() || def.err.is_some() || def.effects.is_some() || def.server || def.run != 0 {
        return None;
    }
    match &def.body {
        Expr::Ident(n, _) if *n == p.name && !def.component => Some(Given::Same),
        Expr::Lit(l) if !def.component => Some(Given::Lit(l)),
        Expr::Field(obj, field, at) => match &**obj {
            Expr::Ident(n, _) if *n == p.name => Some(Given::Field(field, *at)),
            _ => None,
        },
        _ => None,
    }
}

/// The field a function only reads from its one parameter (`Given::Field`).
fn projection(def: &FnDef) -> Option<(&str, u32)> {
    match given(def) {
        Some(Given::Field(field, at)) => Some((field, at)),
        _ => None,
    }
}

/// A component called as a function, by another name than its own (`let make = Dead`, then
/// `make()`) or given to `map`: its HTML would come with nothing in the page to run it, so
/// its clicks would do nothing, with no word (FEEDBACK28.md, Q-345; branch feedback29-fixes).
fn component_called(name: &str) -> String {
    format!("`{}` is a component, which the page runs from its tag: write <{} ... />, as a function it would show and never answer", name, name)
}

/// What `children` is in a view or component: null for a tag given none, as the browser has
/// it, so `children == null` is the same on both sides and the page takes up the server's
/// HTML (FEEDBACK28.md, Q-345; branch feedback29-fixes).
fn children_of(el: &HtmlEl, kids: String) -> Value {
    if el.children.is_empty() {
        Value::Nil
    } else {
        Value::html(kids)
    }
}

/// The names of the builtins an assignment can do where it is.
fn update_names() -> (Sym, Sym, Sym, Sym) {
    static NAMES: OnceLock<(Sym, Sym, Sym, Sym)> = OnceLock::new();
    *NAMES.get_or_init(|| (Sym::new("set"), Sym::new("push"), Sym::new("merge"), Sym::new("remove")))
}

/// `f(x, a)`, `x | f(a)` or `x.f(a)`: the function's name, `x`, the rest and the line.
#[inline(always)]
pub(crate) fn call_on(e: &Expr) -> Option<(Sym, &Expr, &[Expr], u32)> {
    match e {
        Expr::Call(f, args, line) => match (&**f, args.split_first()) {
            (Expr::Ident(f, _), Some((first, rest))) => Some((*f, first, rest, *line)),
            // Looked up, not made: a name no program has is none of the names the callers
            // look for, and a visitor's script made each of its method names a name kept for
            // good, 1 MB a request (FEEDBACK75.md, Q-1076; branch feedback75).
            (Expr::Field(o, f, _), _) => Sym::known(f).map(|f| (f, &**o, args.as_slice(), *line)),
            _ => None,
        },
        Expr::Pipe(lhs, rhs, _) => match &**rhs {
            Expr::Call(f, args, line) => match &**f {
                Expr::Ident(f, _) => Some((*f, lhs, args, *line)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// An expression that calls nothing, so it does the same worked out twice, or earlier.
pub(crate) fn quiet(e: &Expr) -> bool {
    match e {
        Expr::Lit(_) | Expr::Ident(..) => true,
        Expr::Unary(_, x, _) | Expr::Field(x, _, _) => quiet(x),
        Expr::Binary(_, a, b, _) | Expr::Index(a, b, _) => quiet(a) && quiet(b),
        Expr::List(xs) => xs.iter().all(quiet),
        Expr::Map(xs) => xs.iter().all(|(_, x)| quiet(x)),
        _ => false,
    }
}

/// An expression that cannot fail, whatever is in scope.
fn constant(e: &Expr) -> bool {
    match e {
        Expr::Lit(_) => true,
        Expr::List(xs) => xs.iter().all(constant),
        Expr::Map(xs) => xs.iter().all(|(_, x)| constant(x)),
        _ => false,
    }
}

fn const_value(e: &Expr) -> Option<Value> {
    Some(match e {
        Expr::Lit(l) => lit_value(l),
        Expr::List(xs) => Value::list(xs.iter().map(const_value).collect::<Option<Vec<_>>>()?),
        Expr::Map(xs) => {
            let mut m = Map::with_capacity(xs.len());
            for (k, x) in xs {
                m.insert(k.into(), const_value(x)?);
            }
            Value::map(m)
        }
        _ => return None,
    })
}

/// An int's text, as `str` and a map's key have it, written into `buf` with nothing made
/// (FEEDBACK55.md, string speed; branch feedback55). Written into its callers in any unit
/// (`#[inline]`): where this file's code moved, a histogram's count took 15 instructions more
/// (FEEDBACK108.md, slice G's speed review; branch feedback107-109).
#[inline]
pub(crate) fn int_text(i: i64, buf: &mut [u8; 20]) -> &str {
    let mut n = i.unsigned_abs();
    let mut at = buf.len();
    loop {
        at -= 1;
        buf[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if i < 0 {
        at -= 1;
        buf[at] = b'-';
    }
    // SAFETY: ASCII digits and a sign, written just above.
    unsafe { std::str::from_utf8_unchecked(&buf[at..]) }
}

/// Whether two quiet expressions are written the same.
pub(crate) fn same_expr(a: &Expr, b: &Expr) -> bool {
    match (a, b) {
        (Expr::Ident(x, _), Expr::Ident(y, _)) => x == y,
        (Expr::Lit(Lit::Int(x)), Expr::Lit(Lit::Int(y))) => x == y,
        (Expr::Lit(Lit::Str(x)), Expr::Lit(Lit::Str(y))) => x == y,
        (Expr::Field(x, f, _), Expr::Field(y, g, _)) => f == g && same_expr(x, y),
        (Expr::Index(x, i, _), Expr::Index(y, j, _)) => same_expr(x, y) && same_expr(i, j),
        (Expr::Binary(p, x, i, _), Expr::Binary(q, y, j, _)) => p == q && same_expr(x, y) && same_expr(i, j),
        (Expr::Call(f, xs, _), Expr::Call(g, ys, _)) => {
            same_expr(f, g) && xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same_expr(x, y))
        }
        _ => false,
    }
}

/// Builtins that only compute from what they are given: called twice, the same.
const PURE: &[&str] = &["str", "int", "float", "lower", "normalize", "upper", "trim", "len", "abs", "round", "floor", "ceil"];

/// `quiet`, or calls of those builtins, as they are in `env`: `set(m, str(i % 10), get(m,
/// str(i % 10), []) | push(i))` works its key out once, where it is written twice, and that
/// is the same (FEEDBACK29.md, Q-352; branch feedback29-fixes).
fn pure(e: &Expr, env: &Env) -> bool {
    match e {
        Expr::Call(f, args, _) => {
            let Expr::Ident(n, _) = &**f else { return false };
            PURE.contains(&n.as_str())
                && matches!(crate::value::builtin_named(env, *n), Some(&(b, _)) if b == n.as_str())
                && args.iter().all(|a| pure(a, env))
        }
        Expr::Lit(_) | Expr::Ident(..) => true,
        Expr::Unary(_, x, _) | Expr::Field(x, _, _) => pure(x, env),
        Expr::Binary(_, a, b, _) | Expr::Index(a, b, _) => pure(a, env) && pure(b, env),
        Expr::List(xs) => xs.iter().all(|x| pure(x, env)),
        Expr::Map(xs) => xs.iter().all(|(_, x)| pure(x, env)),
        _ => false,
    }
}

/// A field's or a method's name as a message says it: past 100 characters, cut there. A
/// visitor's script wrote a 1 MB name, and its error wrote it to the log with every request
/// (FEEDBACK75.md, Q-1076; branch feedback75).
pub(crate) fn said_name(name: &str) -> std::borrow::Cow<'_, str> {
    match name.char_indices().nth(100) {
        Some((at, _)) => format!("{}…", &name[..at]).into(),
        None => name.into(),
    }
}

/// `str` in `str.upper("a")`: the builtin a type's name holds, called as a module
/// (FEEDBACK108.md, Q-1626; branch feedback107-109).
#[inline]
fn type_named(obj: &Expr, recv: &Value) -> bool {
    matches!((obj, recv), (Expr::Ident(m, _), Value::Builtin(&(b, _))) if matches!(b, "str" | "int" | "float" | "dec") && b == m.as_str())
}

/// `: two(a: int, b: int), lib/m.qwe:15`: a function as it is declared and where, for an arity
/// error, as `quillo check` says it. The file as the run shows files, never an absolute path: one
/// outside the folder it runs in by its name alone (FEEDBACK108.md, Q-1633; branch
/// feedback107-109).
#[cold]
fn sig_shown(def: &FnDef, base: &Path) -> String {
    sig_shown_with(def, base, true)
}

/// `sig_shown`, with its place only if `place`: the browser's production bundle names none of
/// the program's files (FEEDBACK108.md, Q-1633's browser twin; branch feedback107-109).
#[cold]
pub(crate) fn sig_shown_with(def: &FnDef, base: &Path, place: bool) -> String {
    let ps: Vec<String> = def
        .params
        .iter()
        .map(|p| {
            let mut t = p.name.to_string();
            if let Some(ty) = &p.ty {
                t.push_str(&format!(": {}", ty.text()));
            }
            if let Some(e) = &p.default {
                t.push_str(&format!(" = {}", crate::ast::written(e)));
            }
            t
        })
        .collect();
    // A lambda's place is in its name already (`fn_said`; FEEDBACK108.md, Q-1638; branch
    // feedback107-109).
    if def.name.starts_with('<') {
        return format!(": ({})", ps.join(", "));
    }
    // Where only a file says it, as before.
    let at = fn_place(def, base).filter(|_| place && def.file.is_some()).map_or(String::new(), |at| format!(", {}", at));
    format!(": {}({}){}", def.name, ps.join(", "), at)
}

/// Where a function is written, `lib/m.qwe:15`: relative to the program's folder (`base`), or the
/// file's name alone outside it, never a server's path, whatever folder Quillo was started in
/// (FEEDBACK108.md, Q-1633 and Q-1638; branch feedback107-109). Only where a message is made.
#[cold]
#[inline(never)]
fn fn_place(def: &FnDef, base: &Path) -> Option<String> {
    match (&def.file, def.line) {
        (Some(f), l) if l > 0 => {
            let file = Path::new(&**f);
            let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
            let inside = file.strip_prefix(base).ok().map(Path::to_path_buf).or_else(|| real(file).strip_prefix(real(base)).ok().map(Path::to_path_buf));
            let shown = match inside {
                Some(r) if !r.as_os_str().is_empty() && r.is_relative() => r.display().to_string(),
                _ => file.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            };
            if shown.is_empty() { None } else { Some(format!("{}:{}", shown, l)) }
        }
        (None, l) if l > 0 => Some(format!("line {}", l)),
        _ => None,
    }
}

/// A function as a message names it: `` `total` ``, or a lambda, whose name `<fn>` reads like a
/// fault of Quillo's, by where it was made, `the function made at main.qwe:2` (FEEDBACK108.md,
/// Q-1638; branch feedback107-109). Only where a message is made.
#[cold]
#[inline(never)]
pub(crate) fn fn_said(def: &FnDef, base: &Path) -> String {
    if !def.name.starts_with('<') {
        return format!("`{}`", def.name);
    }
    match fn_place(def, base) {
        Some(at) => format!("the function made at {}", at),
        None => "a function".to_string(),
    }
}

/// `fn_said`, with the name a lambda is held by where it was made, `h.go` or `f`, when it is held
/// by one: `` `h.go` (the function made at main.qwe:2) `` (Q-1638).
#[cold]
#[inline(never)]
fn closure_said(c: &Closure, base: &Path) -> String {
    let said = fn_said(&c.def, base);
    if !c.def.name.starts_with('<') {
        return said;
    }
    match held_as(&c.env, &|v| matches!(v, Value::Func(f) if Arc::ptr_eq(&f.def, &c.def))) {
        Some(n) => format!("`{}` ({})", n, said),
        None => said,
    }
}

/// A `let` or `for` pattern that does not match its value: the pattern as written, the value,
/// and which part does not fit (`ast::pattern_miss`), with the item's place for a loop
/// (FEEDBACK108.md, Q-1630; branch feedback107-109).
#[cold]
fn pattern_failed(word: &str, pat: &Pattern, v: &Value, item: Option<usize>) -> String {
    let kind = match v {
        Value::Nil => "null".to_string(),
        other => {
            let n = other.type_name();
            format!("{} {}", crate::ast::article(n), n)
        }
    };
    let items = match v {
        Value::List(l) => Some(l.len()),
        _ => None,
    };
    let has = |k: &str| matches!(v, Value::Map(m) if m.get(k).is_some());
    let at = item.map_or(String::new(), |i| format!("item {}, ", i));
    let head = format!("`{} {}` does not match {}{}", word, crate::ast::pattern_written(pat), at, short(v));
    match crate::ast::pattern_miss(pat, &kind, items, &has) {
        Some(why) if why.starts_with("takes") => format!("{}: it {}", head, why),
        Some(why) => format!("{}: {}", head, why),
        None => head,
    }
}

pub(crate) fn short(v: &Value) -> String {
    // 41 characters are 164 bytes at most: enough to tell whether there are more than the 40
    // shown, with the rest of the value not written (FEEDBACK114.md, Q-1819; branch
    // feedback114-q1818).
    let r = v.repr_start(164);
    if r.chars().count() > 40 {
        format!("{}…", r.chars().take(40).collect::<String>())
    } else {
        r
    }
}

fn verb(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "add",
        BinOp::Sub => "subtract",
        BinOp::Mul => "multiply",
        BinOp::Div => "divide",
        _ => "take the remainder of",
    }
}

/// What an error value given to an operator, an index or a call was: where it was made and its
/// text, as a builtin given one says it (`earlier`), or None for any other value (FEEDBACK108.md,
/// Q-1634; branch feedback107-109).
#[cold]
pub(crate) fn failed_before(v: &Value) -> Option<String> {
    let Value::Err(inner, _, at) = v else { return None };
    let text = crate::value::told(|| inner.display());
    Some(place_before(*at, &text))
}

/// The way out, said after an error value's text (Q-1634).
pub(crate) const PASS_ON: &str = " (pass it on with `?`, or give a value with `??`)";

/// What null in arithmetic comes from, and the fix (FEEDBACK108.md, Q-1636; branch
/// feedback107-109).
const NIL_IN_ARITHMETIC: &str = ": a missing map key, a field of null and `xs[i]` past the end are null; give a default with `x ?? 0`";

/// Said of NaN where it is ordered (FEEDBACK108.md, Q-1635; branch feedback107-109).
pub(crate) const NAN_NO_ORDER: &str = "NaN has no order (it comes from 0.0 / 0.0, or inf - inf): test it first: `x != x` is true only for NaN";

pub(crate) fn is_nan(v: &Value) -> bool {
    matches!(v, Value::Float(f) if f.is_nan())
}

/// A value as a message names it: NaN by that name, any other cut as `short` cuts it (Q-1635).
pub(crate) fn said_value(v: &Value) -> String {
    if is_nan(v) {
        "NaN".to_string()
    } else {
        short(v)
    }
}

/// The error `a op b` gives where the two cannot go together, built once it failed: an error
/// value's own text and where it was made (Q-1634), what null comes from (Q-1636), NaN named
/// (Q-1635), booleans' lack of order and `..`'s operands (Q-1643), a decimal with a float
/// (FEEDBACK108.md; branch feedback107-109). Out of `binop`'s way, which pays nothing for it.
#[cold]
#[inline(never)]
fn op_failed(op: BinOp, a: &Value, b: &Value, line: u32) -> Ctrl {
    let errs = match (failed_before(a), failed_before(b)) {
        (Some(t), _) => Some(format!(": the left side failed before this, {}{}", t, PASS_ON)),
        (None, Some(t)) => Some(format!(": the right side failed before this, {}{}", t, PASS_ON)),
        _ => None,
    };
    let msg = match op {
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            if errs.is_none() && (is_nan(a) || is_nan(b)) {
                format!("cannot compare {} with {}: {}", said_value(a), said_value(b), NAN_NO_ORDER)
            } else {
                let hint = match (&errs, a, b) {
                    (Some(t), ..) => t.clone(),
                    (None, Value::Bool(_), Value::Bool(_)) => ": booleans have no order".to_string(),
                    _ => compare_hint(a, b).to_string(),
                };
                format!("cannot compare {} with {}{}", a.type_name(), b.type_name(), hint)
            }
        }
        BinOp::Range => {
            let (side, v) = if matches!(a, Value::Int(_)) { ("right", b) } else { ("left", a) };
            if let Some(t) = failed_before(v) {
                format!("`..` needs two ints, got an error on the {}: it failed before this, {}{}", side, t, PASS_ON)
            } else {
                let kind = match v {
                    Value::Nil => "null".to_string(),
                    other => format!("{} {}", other.type_name(), said_value(other)),
                };
                let fix = match v {
                    Value::Float(_) | Value::Dec(_) => ": `floor(x)` makes an int",
                    Value::Str(_) => ": `int(s)` makes an int of text",
                    Value::Nil => NIL_IN_ARITHMETIC,
                    _ => "",
                };
                format!("`..` needs two ints, got {} on the {}{}", kind, side, fix)
            }
        }
        _ => {
            let hint = match &errs {
                Some(t) => t.clone(),
                None if matches!(a, Value::Nil) || matches!(b, Value::Nil) => NIL_IN_ARITHMETIC.to_string(),
                None => dec_hint(a, b).to_string(),
            };
            format!("cannot {} {} and {}{}", verb(op), a.type_name(), b.type_name(), hint)
        }
    };
    Ctrl::Error(Box::new(QuilloError::new(msg, line)))
}

/// An int operator's overflow, said with the numbers once it is known (FEEDBACK108.md, Q-1637;
/// branch feedback107-109): `integer overflow: 9223372036854775807 + 1 is past the largest int`.
#[cold]
#[inline(never)]
pub(crate) fn int_overflow(op: BinOp, x: i64, y: i64, line: u32) -> Ctrl {
    let (sym, r) = match op {
        BinOp::Add => ("+", x as i128 + y as i128),
        BinOp::Sub => ("-", x as i128 - y as i128),
        BinOp::Mul => ("*", x as i128 * y as i128),
        BinOp::Div => ("/", x as i128 / y as i128),
        _ => ("%", 0),
    };
    let end = if r < 0 { "smallest" } else { "largest" };
    let y = if y < 0 { format!("({})", y) } else { y.to_string() };
    Ctrl::Error(Box::new(QuilloError::new(
        format!("integer overflow: {} {} {} is past the {} int; use a float (`float(a) {} b`) or a dec", x, sym, y, end, sym),
        line,
    )))
}

/// `-x` of the smallest int, which has no positive (Q-1637); the interpreter's and the compiled
/// code's words (jitloop.rs `plain_failed`).
pub(crate) const NEG_OVERFLOW: &str = "integer overflow: -(-9223372036854775808) is past the largest int; use a float (`-float(x)`) or a dec";

/// An int `/` or `%` by 0, said with the numbers (FEEDBACK108.md, Q-1637; branch feedback107-109).
#[cold]
#[inline(never)]
pub(crate) fn int_div_zero(op: BinOp, x: &dyn std::fmt::Display, line: u32) -> Ctrl {
    let sym = if op == BinOp::Div { "/" } else { "%" };
    Ctrl::Error(Box::new(QuilloError::new(
        format!("division by zero: `{} {} 0`: an int `{}` by 0 is an error, so test `d != 0` first", x, sym, sym),
        line,
    )))
}

/// The name a value is held by where `env` reads it, found by what it is (`same`): a variable, or
/// a map's key one level in, `h.go`. Only once something failed: a message's name for what the
/// program calls it, at no cost to a run that does not fail (FEEDBACK108.md, Q-1638; FEEDBACK89.md,
/// Q-1390; branch feedback107-109).
#[cold]
#[inline(never)]
fn held_as(env: &Env, same: &dyn Fn(&Value) -> bool) -> Option<String> {
    let mut cur = Some(env);
    let mut scopes = 0;
    while let Some(e) = cur {
        let vars = crate::value::scope_vars(e);
        if let Some((n, _)) = vars.iter().find(|(n, v)| !n.starts_with('_') && same(v)) {
            return Some(n.clone());
        }
        for (n, v) in vars.iter().filter(|(n, _)| !n.starts_with('_')) {
            if let Value::Map(m) = v {
                if m.len() <= 64 {
                    if let Some((k, _)) = m.iter().find(|(_, x)| same(x)) {
                        return Some(format!("{}.{}", n, k));
                    }
                }
            }
        }
        scopes += 1;
        if scopes > 64 {
            return None;
        }
        cur = crate::value::scope_parent(e);
    }
    None
}

/// `u.email` or `a.query(...)` where `u` is an error value: what the error was, where it was made,
/// and the way out, not "error has no field" (FEEDBACK89.md, Q-1390; FEEDBACK108.md; branch
/// feedback107-109). `held` names the variable read, when it is one.
#[cold]
#[inline(never)]
fn error_read(held: Option<&str>, v: &Value, name: &str, method: bool) -> String {
    let who = held.map_or("this value".to_string(), |n| format!("`{}`", n));
    let what = if method { format!("no method `{}`", said_name(name)) } else { format!("no field `{}`", said_name(name)) };
    let Value::Err(inner, _, at) = v else { return format!("{} has {}", who, what) };
    let text = crate::value::told(|| inner.display());
    let made = place_said(*at);
    let made = if made.is_empty() { String::new() } else { format!("made at {}; ", made) };
    format!("{} is an error, not a row, so it has {}: {} ({}take it with `?` or `??`)", who, what, text, made)
}

/// The name an error value is held by, for `error_read`.
#[cold]
#[inline(never)]
fn error_held(env: &Env, v: &Value) -> Option<String> {
    let Value::Err(inner, ..) = v else { return None };
    held_as(env, &|x| matches!(x, Value::Err(i, ..) if Arc::ptr_eq(i, inner)))
}

/// `recv.name(...)` where nothing has that method: a near name (FEEDBACK108.md, Q-1642), and on an
/// error value, the error (FEEDBACK89.md, Q-1390; branch feedback107-109).
#[cold]
#[inline(never)]
fn no_method(obj: &Expr, recv: &Value, name: &str) -> String {
    if matches!(recv, Value::Err(..)) {
        let held = match obj {
            Expr::Ident(n, _) => Some(n.as_str()),
            _ => None,
        };
        return error_read(held, recv, name, true);
    }
    format!("{} has no method `{}`{}", recv.type_name(), said_name(name), crate::check::method_near(name))
}

/// `g(1)` where `g` is no function: the callee as written, when it is a name or a field, and the
/// value with its kind; a null field is said to be a missing key, and an error value its own text
/// (FEEDBACK108.md, Q-1639 and Q-1634; branch feedback107-109).
#[cold]
#[inline(never)]
fn not_callable(callee: Option<&Expr>, v: &Value) -> String {
    let written = callee.and_then(|e| match e {
        Expr::Ident(..) | Expr::Field(..) => Some(crate::ast::written(e)).filter(|w| w.chars().count() <= 40),
        _ => None,
    });
    let what = match v {
        Value::Nil => "null".to_string(),
        Value::Err(..) => "an error".to_string(),
        other => format!("{} {}", other.type_name(), short(other)),
    };
    let tail = match (v, callee) {
        (Value::Err(..), _) => format!(": it failed before this, {}{}", failed_before(v).unwrap_or_default(), PASS_ON),
        (Value::Nil, Some(Expr::Field(..))) => " (a missing map key is null)".to_string(),
        _ => String::new(),
    };
    match written {
        Some(w) => format!("cannot call `{}`: it is {}, not a function{}", w, what, tail),
        None => format!("cannot call {}: it is not a function{}", what, tail),
    }
}

/// `a | b` where `b` is a number or a boolean: what `|` does, and the bits and the or other
/// languages mean by it, as `quillo check` says where it knows the types. A page object's field
/// or an untyped value has none there, and the run said only "cannot call int 256"
/// (FEEDBACK128.md, Q-2092; branch feedback123-130).
#[cold]
#[inline(never)]
fn piped_into_no_function(v: &Value, rhs: &Expr, f: &Value) -> String {
    if !matches!(f, Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Bool(_)) {
        return not_callable(None, f);
    }
    let written = match rhs {
        Expr::Ident(..) | Expr::Field(..) => Some(crate::ast::written(rhs)).filter(|w| w.chars().count() <= 40),
        _ => None,
    };
    let tail = match (v, f) {
        (Value::Int(_), Value::Int(_)) => ": for bits, `bit.or(a, b)`; for or, `||`",
        (Value::Bool(_), Value::Bool(_)) => ": for or, `||`",
        _ => "",
    };
    match written {
        Some(w) => format!("`|` passes a value into a function, `x | f`, and `{}` is {} {}{}", w, f.type_name(), short(f), tail),
        None => format!("`|` passes a value into a function, `x | f`, and what it is passed into is {} {}{}", f.type_name(), short(f), tail),
    }
}

/// A `match` that no arm takes: its value, and the way to take the rest (FEEDBACK108.md, Q-1643;
/// branch feedback107-109).
#[cold]
#[inline(never)]
fn no_arm(v: &Value) -> String {
    match failed_before(v) {
        Some(t) => format!("no `match` arm matches an error ({}): add `_ => …` for the rest", t),
        None => format!("no `match` arm matches {}: add `_ => …` for the rest", short(v)),
    }
}

/// `-x` of what is no number: an error value with its text and where it was made (FEEDBACK108.md,
/// Q-1634; branch feedback107-109).
#[cold]
#[inline(never)]
fn cannot_negate(v: &Value) -> String {
    match failed_before(v) {
        Some(t) => format!("cannot negate error: it failed before this, {}{}", t, PASS_ON),
        None if matches!(v, Value::Nil) => format!("cannot negate null{}", NIL_IN_ARITHMETIC),
        None => format!("cannot negate {}", v.type_name()),
    }
}

/// `o[i]` that cannot be: an error value on either side with its text and where it was made
/// (FEEDBACK108.md, Q-1634; branch feedback107-109).
#[cold]
#[inline(never)]
pub(crate) fn cannot_index(o: &Value, i: &Value) -> String {
    let head = format!("cannot index {} with {}", o.type_name(), i.type_name());
    match (failed_before(o), failed_before(i)) {
        (Some(t), _) => format!("{}: the value indexed failed before this, {}{}", head, t, PASS_ON),
        (None, Some(t)) => format!("{}: the index failed before this, {}{}", head, t, PASS_ON),
        _ => head,
    }
}

/// Said after "expects a number, got dec" from what works on floats.
pub const FLOAT_ONLY: &str = " (this works on floats: convert a dec with float(x))";

/// What to do about a decimal met with a float, said after the error.
pub(crate) fn dec_hint(a: &Value, b: &Value) -> &'static str {
    match (a, b) {
        (Value::Dec(_), Value::Float(_)) | (Value::Float(_), Value::Dec(_)) => {
            ": a dec is exact and a float is not, so convert one with dec(x) or float(x)"
        }
        _ => "",
    }
}

/// `dec_hint`, and for `<` and the rest, `i < 0` after `index_of`, as from JavaScript
/// (FEEDBACK28.md, Q-347; branch feedback29-fixes).
fn compare_hint(a: &Value, b: &Value) -> &'static str {
    match (a, b) {
        (Value::Nil, b) if !matches!(b, Value::Nil) => NIL_COMPARED,
        (a, Value::Nil) if !matches!(a, Value::Nil) => NIL_COMPARED,
        _ => dec_hint(a, b),
    }
}

const NIL_COMPARED: &str = ": what is not found is null, not -1, from `index_of`, `find` and `get` too, so ask `x == null` first";

/// Arithmetic with a decimal: with another, or an int, it is exact and
/// gives a decimal; with a float it is an error, never a silent float.
fn dec_op(op: BinOp, a: &Value, b: &Value, line: u32) -> Result<Value, Ctrl> {
    let (x, y) = match (a, b) {
        (Value::Dec(x), Value::Dec(y)) => (*x, *y),
        (Value::Dec(x), Value::Int(y)) => (*x, Dec::from_i64(*y)),
        (Value::Int(x), Value::Dec(y)) => (Dec::from_i64(*x), *y),
        _ => return Err(op_failed(op, a, b, line)),
    };
    let r = match op {
        BinOp::Add => x.add(y),
        BinOp::Sub => x.sub(y),
        BinOp::Mul => x.mul(y),
        BinOp::Div => x.div(y),
        _ => x.rem(y),
    };
    r.map(Value::Dec).map_err(|e| dec_failed(op, a, b, e, line))
}

/// A decimal operation's overflow or division by zero, said with its numbers (FEEDBACK108.md,
/// Q-1637; branch feedback107-109).
#[cold]
#[inline(never)]
fn dec_failed(op: BinOp, a: &Value, b: &Value, e: crate::decimal::DecError, line: u32) -> Ctrl {
    let sym = crate::check::binop_sym(op);
    let msg = match e {
        crate::decimal::DecError::Overflow => {
            format!("decimal overflow: {} {} {} is past the largest dec, 79228162514264337593543950335; a float holds numbers this large", short(a), sym, short(b))
        }
        crate::decimal::DecError::DivByZero => format!("division by zero: `{} {} 0`: a dec `{}` by 0 is an error, so test `d != 0` first", short(a), sym, sym),
    };
    Ctrl::Error(Box::new(QuilloError::new(msg, line)))
}

/// `a..b` of more ints than a range holds (FEEDBACK108.md, Q-1643; branch feedback107-109).
#[cold]
#[inline(never)]
pub(crate) fn range_too_large(written: &str, count: i128) -> String {
    format!("range is too large: `{}` would hold {} ints, and a range holds at most 10,000,000; `for i in a..b` loops without making the list", written, grouped(count))
}

/// A count with commas, `20,000,000`.
pub(crate) fn grouped(n: i128) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{}", out) } else { out }
}

/// Two ints, for the operators where nothing can go otherwise: None for all else, which
/// `binop` works out or refuses. Inside `eval`, it is a third of what a loop's sum costs.
#[inline(always)]
pub(crate) fn int_op(op: BinOp, x: i64, y: i64) -> Option<Value> {
    Some(match op {
        BinOp::Add => Value::Int(x.checked_add(y)?),
        BinOp::Sub => Value::Int(x.checked_sub(y)?),
        BinOp::Mul => Value::Int(x.checked_mul(y)?),
        BinOp::Mod if x >= 0 && y > 0 => Value::Int(x % y),
        BinOp::Lt => Value::Bool(x < y),
        BinOp::Le => Value::Bool(x <= y),
        BinOp::Gt => Value::Bool(x > y),
        BinOp::Ge => Value::Bool(x >= y),
        BinOp::Eq => Value::Bool(x == y),
        BinOp::Ne => Value::Bool(x != y),
        _ => return None,
    })
}

/// `text + other` (`first`) or `other + text` where the limit is set: the other's text written
/// where it goes, through a `Held` text, which stops at `--max-memory`: an error's list too, where
/// `"a" + err(list)` made 410 MB first (FEEDBACK71.md, Q-977, found in review; branch security).
/// Out of `binop`'s way, which makes it as before where the limit is not set: in place, its frame
/// took a register more for every call (found in review).
#[cold]
#[inline(never)]
fn text_plus(text: &str, other: &Value, first: bool, line: u32) -> Result<Value, Ctrl> {
    let mut s = Held::with_capacity(text.len() + 8);
    if first {
        s.push_str(text);
        other.display_into(&mut s);
    } else {
        other.display_into(&mut s);
        s.push_str(text);
    }
    Ok(Value::str(s.into_text().map_err(|o| o.at(line))?))
}

/// `+` of two texts, two pieces of markup or two lists, of a size that may pass `--max-memory`:
/// compared with it first, and made as `binop` makes a smaller one (FEEDBACK71.md, Q-977; branch
/// security).
#[cold]
#[inline(never)]
fn large_plus(a: Value, b: Value, line: u32) -> Result<Value, Ctrl> {
    use Value::*;
    match (a, b) {
        (Str(x), Str(y)) => {
            large(x.len() + y.len(), line)?;
            let mut s = String::with_capacity(x.len() + y.len());
            s.push_str(&x);
            s.push_str(&y);
            Ok(Value::str(s))
        }
        (Html(x), Html(y)) => {
            large(x.len() + y.len(), line)?;
            Ok(Value::html(format!("{}{}", x, y)))
        }
        (List(x), List(y)) => {
            large((x.len() + y.len()).saturating_mul(std::mem::size_of::<Value>()), line)?;
            let mut v = match Arc::try_unwrap(x) {
                std::result::Result::Ok(v) => {
                    let mut v = v.into_vec();
                    v.reserve_exact(y.len());
                    v
                }
                std::result::Result::Err(x) => {
                    let mut v = Vec::with_capacity(x.len() + y.len());
                    v.extend(x.iter().cloned());
                    v
                }
            };
            v.extend(y.iter().cloned());
            Ok(Value::list(v))
        }
        _ => unreachable!("`binop` sends only these"),
    }
}

/// Whether `e` is written as a range: `a..b`, or a call of `range` with 1 to 3 arguments (that
/// name's being the builtin is for `Interp::range_src` to see) (FEEDBACK109.md, Q-1709; branch
/// feedback107-109).
#[inline]
fn range_source(e: &Expr) -> bool {
    match e {
        Expr::Binary(BinOp::Range, ..) => true,
        Expr::Call(callee, args, _) => (1..=3).contains(&args.len()) && matches!(&**callee, Expr::Ident(n, _) if n == "range"),
        _ => false,
    }
}

/// `x..y` of more than 2,048 ints, as `large_plus` is.
#[cold]
#[inline(never)]
fn large_range(x: i64, y: i64, line: u32) -> Result<Value, Ctrl> {
    large((y.saturating_sub(x).max(0) as usize).saturating_mul(std::mem::size_of::<Value>()), line)?;
    Ok(Value::list((x..y).map(Value::Int).collect()))
}

/// `map + map` where the limit is set, held as it grows, as `merge` is (FEEDBACK71.md, Q-977;
/// branch security).
#[cold]
#[inline(never)]
fn map_plus(x: Arc<Map>, y: &Map, line: u32) -> Result<Value, Ctrl> {
    let mut m = Arc::unwrap_or_clone(x);
    for (k, v) in y.iter() {
        crate::value::insert_held(&mut m, k.clone(), v.clone()).map_err(|o| o.at(line))?;
    }
    Ok(Value::map(m))
}

pub fn binop(op: BinOp, a: Value, b: Value, line: u32) -> Result<Value, Ctrl> {
    use Value::*;
    // Two money values add up, and subtract (FEEDBACK50.md, Q-620; branch feedback50-fixes).
    if matches!((op, &a, &b), (BinOp::Add | BinOp::Sub, Map(_), Map(_))) {
        if let Some(r) = crate::money::op(&a, &b, op == BinOp::Sub, line) {
            return r;
        }
    }
    // A large value is compared with `--max-memory` before it is made, out of the way of every
    // small one, which pays one compare and goes on as before (FEEDBACK71.md, Q-977; branch
    // security): a text doubled 23 times took the whole server down at its heap's cap. The large
    // ones are made elsewhere (`large_plus`), so that `binop`'s frame is what it was (found in
    // review: a `?` on the check here took a slot of the stack, and an instruction a call).
    match op {
        BinOp::Add => match (a, b) {
            // Its numbers said once it overflows (FEEDBACK108.md, Q-1637; branch feedback107-109).
            (Int(x), Int(y)) => x.checked_add(y).map(Int).ok_or_else(|| int_overflow(BinOp::Add, x, y, line)),
            (Str(x), Str(y)) if x.len() + y.len() >= crate::httpd::LARGE => large_plus(Str(x), Str(y), line),
            (Str(x), Str(y)) => {
                let mut s = String::with_capacity(x.len() + y.len());
                s.push_str(&x);
                s.push_str(&y);
                Ok(Value::str(s))
            }
            // The other's text written where it goes, through a `Held` text, which stops at
            // `--max-memory`: an error's list too, where `"a" + err(list)` made 410 MB first
            // (FEEDBACK71.md, Q-977, found in review; branch security).
            (Str(x), y) if crate::httpd::MEMORY_LIMITED.load(std::sync::atomic::Ordering::Relaxed) => text_plus(&x, &y, true, line),
            (x, Str(y)) if crate::httpd::MEMORY_LIMITED.load(std::sync::atomic::Ordering::Relaxed) => text_plus(&y, &x, false, line),
            (Str(x), y) => Ok(Value::str(format!("{}{}", x, y.display()))),
            (x, Str(y)) => Ok(Value::str(format!("{}{}", x.display(), y))),
            (Html(x), Html(y)) if x.len() + y.len() >= crate::httpd::LARGE => large_plus(Html(x), Html(y), line),
            (Html(x), Html(y)) => Ok(Value::html(format!("{}{}", x, y))),
            (List(x), List(y)) if (x.len() + y.len()).saturating_mul(std::mem::size_of::<Value>()) >= crate::httpd::LARGE => large_plus(List(x), List(y), line),
            (List(x), List(y)) => {
                // Made to size at once (not grown as it is filled).
                let mut v = match Arc::try_unwrap(x) {
                    std::result::Result::Ok(v) => {
                        let mut v = v.into_vec();
                        v.reserve_exact(y.len());
                        v
                    }
                    std::result::Result::Err(x) => {
                        let mut v = Vec::with_capacity(x.len() + y.len());
                        v.extend(x.iter().cloned());
                        v
                    }
                };
                v.extend(y.iter().cloned());
                Ok(Value::list(v))
            }
            (Map(x), Map(y)) if crate::httpd::MEMORY_LIMITED.load(std::sync::atomic::Ordering::Relaxed) => map_plus(x, &y, line),
            (Map(x), Map(y)) => {
                let mut m = Arc::unwrap_or_clone(x);
                for (k, v) in y.iter() {
                    m.insert(k.clone(), v.clone());
                }
                Ok(Value::map(m))
            }
            // Trusted CSS adds as the text it is, and what `+` makes of it is plain text; with text
            // on the other side, as above (FEEDBACK79.md, Q-1250, the user's decision; branch
            // feedback72-81). Looked for where nothing else is, out of the way of the rest.
            (x @ Dec(_), y) | (x, y @ Dec(_)) => match (&x, &y) {
                (Css(_), _) | (_, Css(_)) => css_plus(x, y, line),
                _ => dec_op(op, &x, &y, line),
            },
            (x, y) => match (x.as_f64(), y.as_f64()) {
                (Some(p), Some(q)) => Ok(Float(p + q)),
                _ if matches!(x, Css(_)) || matches!(y, Css(_)) => css_plus(x, y, line),
                // What failed before, null's cause (FEEDBACK108.md, Q-1634 and Q-1636; branch
                // feedback107-109).
                _ => std::result::Result::Err(op_failed(op, &x, &y, line)),
            },
        },
        BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
            if let (Int(x), Int(y)) = (&a, &b) {
                let (x, y) = (*x, *y);
                if y == 0 && matches!(op, BinOp::Div | BinOp::Mod) {
                    return std::result::Result::Err(int_div_zero(op, &x, line));
                }
                // `/` divides exactly, as in JavaScript: 6 / 2 is 3, 7 / 2 is 3.5.
                // (The browser cannot tell 2 from 2.0, so this is also the
                // only rule that gives the same answer on both sides.)
                if op == BinOp::Div && x.checked_rem(y) != Some(0) {
                    return Ok(Float(x as f64 / y as f64));
                }
                let r = match op {
                    BinOp::Sub => x.checked_sub(y),
                    BinOp::Mul => x.checked_mul(y),
                    BinOp::Div => x.checked_div(y),
                    // Nothing is left over from dividing the smallest int by -1,
                    // which `checked_rem` calls an overflow (FEEDBACK16.md, Q-146;
                    // branch feedback20-fixes).
                    _ => Some(x.wrapping_rem(y)),
                };
                return r.map(Int).ok_or_else(|| int_overflow(op, x, y, line));
            }
            if matches!(a, Dec(_)) || matches!(b, Dec(_)) {
                return dec_op(op, &a, &b, line);
            }
            match (a.as_f64(), b.as_f64()) {
                (Some(x), Some(y)) => Ok(Float(match op {
                    BinOp::Sub => x - y,
                    BinOp::Mul => x * y,
                    BinOp::Div => x / y,
                    _ => x % y,
                })),
                _ => std::result::Result::Err(op_failed(op, &a, &b, line)),
            }
        }
        BinOp::Eq => Ok(Bool(equal(&a, &b))),
        BinOp::Ne => Ok(Bool(!equal(&a, &b))),
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            let Some(ord) = compare(&a, &b) else {
                return std::result::Result::Err(op_failed(op, &a, &b, line));
            };
            Ok(Bool(match op {
                BinOp::Lt => ord.is_lt(),
                BinOp::Le => ord.is_le(),
                BinOp::Gt => ord.is_gt(),
                _ => ord.is_ge(),
            }))
        }
        BinOp::Range => match (a, b) {
            (Int(x), Int(y)) if y.saturating_sub(x) > (crate::httpd::LARGE / std::mem::size_of::<Value>()) as i64 && y.saturating_sub(x) <= 10_000_000 => large_range(x, y, line),
            (Int(x), Int(y)) if y.saturating_sub(x) <= 10_000_000 => Ok(Value::list((x..y).map(Int).collect())),
            (Int(x), Int(y)) => fail(line, range_too_large(&format!("{}..{}", x, y), y as i128 - x as i128)),
            (a, b) => std::result::Result::Err(op_failed(op, &a, &b, line)),
        },
        BinOp::And | BinOp::Or => unreachable!("handled in eval"),
    }
}

impl Interp {
    /// A new interpreter. The calling thread holds its lock (see `shared`).
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self::with_shared(base_dir, Arc::new(Shared::new()))
    }

    /// An isolated interpreter for `quillo test`: collects `test fn`s, disables network effects
    /// (`http`, `net`), and restricts databases to in-memory SQLite (`FEEDBACK106`).
    pub fn new_for_test(base_dir: impl Into<PathBuf>) -> Self {
        let mut it = Self::new(base_dir);
        it.test_mode = true;
        // Its functions' `list<T>` and map shapes checked (FEEDBACK108.md, Q-1605; branch
        // feedback107-109).
        SHAPES.store(true, std::sync::atomic::Ordering::Relaxed);
        // `run_script`'s effects (`testing::effects`; FEEDBACK107.md, Q-1581; branch
        // feedback107-109).
        it.allowed = crate::testing::effects();
        // Its SQLite attaches no file (`db::authorize`; FEEDBACK107.md, Q-1580; branch
        // feedback107-109).
        crate::db::TESTING.store(true, std::sync::atomic::Ordering::Relaxed);
        it
    }

    /// A deadline for the test, from now: past it, the test stops at its next step, in any handle
    /// on the program (a local service's too), its `sleep`, its SQL and its loops in machine code
    /// with it (`testing::TEST_STOPPED`), and `timed_out` says so. Past it by `grace` more, a test
    /// that has still not stopped (a builtin that waits on nothing it can be woken from) ends the
    /// whole run with `said` (FEEDBACK107.md, Q-1597; branch feedback107-109).
    pub fn test_deadline(limit: std::time::Duration, grace: std::time::Duration, said: String) -> TestDeadline {
        let done = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let timed_out = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (d, t) = (done.clone(), timed_out.clone());
        std::thread::spawn(move || {
            let (lock, cv) = &*d;
            let mut over = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let until = std::time::Instant::now() + limit;
            while !*over {
                let left = until.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    break;
                }
                over = cv.wait_timeout(over, left).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
            if *over {
                return;
            }
            t.store(true, std::sync::atomic::Ordering::SeqCst);
            crate::testing::TEST_STOPPED.store(true, std::sync::atomic::Ordering::SeqCst);
            crate::httpd::OVER_TIME.store(true, std::sync::atomic::Ordering::SeqCst);
            let until = std::time::Instant::now() + grace;
            while !*over {
                let left = until.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    use std::io::Write;
                    let _ = std::io::stdout().lock().write_all(said.as_bytes());
                    let _ = std::io::stdout().lock().flush();
                    std::process::exit(1);
                }
                over = cv.wait_timeout(over, left).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
        });
        TestDeadline { done, timed_out }
    }

    /// Runs a single `test fn` closure inside this interpreter, failing if it hits a runtime error,
    /// returns an error value, or drops an unhandled error (`dropped`).
    pub fn run_test_case(&mut self, c: &Arc<Closure>) -> Result<(), String> {
        let outer_dropped = self.dropped.take();
        let outer_catching = self.catching_drops;
        let outer_in_test = self.in_test;
        self.catching_drops += 1;
        self.in_test = true;
        TEST_TRY.with(|t| t.set((0, 0)));
        let res = self.call(&Value::Func(c.clone()), Vec::new(), c.def.line);
        let tried = TEST_TRY.with(|t| t.replace((0, 0)));
        self.in_test = outer_in_test;
        self.catching_drops = outer_catching;
        let dropped = std::mem::replace(&mut self.dropped, outer_dropped);
        if let Some(Value::Err(e, _, at)) = dropped {
            let text = crate::value::told(|| e.display());
            return Err(at.before(&text));
        }
        match res {
            Ok(Value::Err(e, _, at)) | Err(Ctrl::Return(Value::Err(e, _, at))) => {
                let text = crate::value::told(|| e.display());
                // Ended by a `?` of the test's own: its line first, then where the error was
                // made, which every test of that function shares. The message named that
                // place alone, and the test by its name only (FEEDBACK126.md, Q-2051; branch
                // feedback123-130).
                let own = test_own_try(&c.def, tried).filter(|(here, _)| *here != at);
                Err(match own {
                    Some((here, what)) => match at.to_string().as_str() {
                        "" => here.before(&format!("{} gave an error: {}", what, text)),
                        made => here.before(&format!("{} gave an error, made at {}: {}", what, made, text)),
                    },
                    None => at.before(&text),
                })
            }
            Ok(_) | Err(Ctrl::Return(_)) => Ok(()),
            Err(Ctrl::Error(e)) => Err(format!("{:#}", e)),
            Err(Ctrl::Reply(_)) => Err("`reply` cannot be used inside a `test fn`".to_string()),
        }
    }

    /// A new interpreter using an existing lock, for reloading a program
    /// while other threads keep serving. The caller must hold the lock.
    pub fn with_shared(base_dir: impl Into<PathBuf>, shared: Arc<Shared>) -> Self {
        let base_dir = base_dir.into();
        // What messages name files relative to (`place_said`; slice G's review).
        PROGRAM_DIR.get_or_init(|| base_dir.clone());
        let globals = Scope::root();
        crate::builtins::install(&globals);
        let db_default_ptr = match lookup(&globals, Sym::new("db")) {
            Some(Value::Map(m)) => Arc::as_ptr(&m) as usize,
            _ => 0,
        };
        Interp {
            globals,
            routes: Arc::new(Vec::new()),
            base_dir: Arc::from(base_dir.as_path()),
            src_dir: Arc::from(Path::new("")),
            loaded: Arc::new(HashSet::new()),
            rust_whole: Arc::new(HashSet::new()),
            links: Default::default(),
            watched: Arc::new(HashSet::new()),
            via_links: Arc::new(HashSet::new()),
            shared,
            services: Default::default(),
            chain: None,
            depth: 0,
            pipe_div: None,
            exact_div: None,
            range_arg: None,
            cur_file: None,
            caller_file: None,
            fuel: u64::MAX,
            allowed: crate::policy::ceiling(),
            script: None,
            script_runs: Vec::new(),
            in_helper: false,
            restrictor: None,
            route_limit: None,
            server_fns: Arc::new(Vec::new()),
            site: Arc::new(crate::site::Site::default()),
            tenant: None,
            tenant_named: false,
            no_such_tenant: false,
            request_id: None,
            deadline: None,
            upload_body: None,
            upload_files: None,
            set_cookies: Vec::new(),
            session: None,
            session_id: None,
            session_ends: None,
            visitor_read: false,
            offline_page: false,
            visitor_other: false,
            offline_seen: None,
            locale_read: false,
            answering: false,
            locale: None,
            program: Arc::new(Vec::new()),
            program_files: Default::default(),
            client_js: Arc::new(String::new()),
            client_lazy: Default::default(),
            client_known: Default::default(),
            client_hash: Default::default(),
            uses_atomic: false,
            bundles: Default::default(),
            client_pool: None,
            of_several: false,
            styles: Default::default(),
            current_request: None,
            pending_request: None,
            asked: None,
            who: None,
            islands: Vec::new(),
            page_states: Default::default(),
            select_pending: None,
            select_want: None,
            island_scopes: Vec::new(),
            island_scopes_at: Vec::new(),
            in_svg: false,
            ns: Default::default(),
            literals: 0,
            err_shown: false,
            rendering: None,
            marked: (0, 0),
            state_again: None,
            in_component: false,
            args_made: false,
            pg_tx: std::sync::Mutex::new(Vec::new()),
            reads: None,
            read_request: false,
            in_run: false,
            acted: false,
            last_live: None,
            tx_depth: 0,
            pending: Vec::new(),
            pending_raw: Vec::new(),
            published: None,
            sqlite_tx: 0,
            catching_drops: 0,
            dropped: None,
            db: Arc::new(std::sync::Mutex::new(None)),
            db_gen: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            db_fast: (0, None),
            scan_fast: None,
            db_default_ptr,
            db_conns: Arc::new(std::sync::Mutex::new(Vec::new())),
            declared: Default::default(),
            db_on: None,
            tx_on: Vec::new(),
            wrote_req: None,
            prefetching: None,
            read_only: false,
            changed: None,
            db_resolving: Vec::new(),
            db_loop: None,
            base: String::new(),
            mounts: Vec::new(),
            remote_mounts: Vec::new(),
            remote_sources: Vec::new(),
            is_service: false,
            retired: Default::default(),
            own_seqs: Vec::new(),
            printing: false,
            stored: false,
            exec_discard: false,
            keep_last: true,
            code_id: NEXT_CODE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            text: None,
            text_small: None,
            in_job: false,
            stop: None,
            env_file: Default::default(),
            declared_services: Default::default(),
            accept: None,
            fn_callers: Default::default(),
            mcp: None,
            asking: None,
            in_tool: false,
            stdio_request: false,
            offered_tools: None,
            ready_checks: Default::default(),
            style_with: None,
            style_with_fn: None,
            types: Arc::new(Default::default()),
            js_libs: Arc::new(Default::default()),
            page_names: false,
            stream_out: None,
            pending_stream: None,
            streams_direct: false,
            parent_rules: None,
            mount_rules: Vec::new(),
            rendered_island: false,
            island_nonce: None,
            load_kept: None,
            scroll_island: false,
            page_head: None,
            head_sent: None,
            head_depth: 0,
            island_names: Vec::new(),
            styles_used: Vec::new(),
            deferred: Vec::new(),
            island_defers: Vec::new(),
            state_preset: None,
            spare: Held::new(),
            view_cache: crate::viewcache::enabled().then(Default::default),
            tracks: Vec::new(),
            trace: Default::default(),
            test_mode: false,
            in_test: false,
            tests: Vec::new(),
        }
    }

    /// Another handle on the same program for a worker thread: globals,
    /// routes and the lock are shared.
    pub fn fork(&self) -> Interp {
        Interp {
            globals: self.globals.clone(),
            routes: self.routes.clone(),
            base_dir: self.base_dir.clone(),
            src_dir: self.src_dir.clone(),
            loaded: self.loaded.clone(),
            rust_whole: self.rust_whole.clone(),
            links: self.links.clone(),
            watched: self.watched.clone(),
            via_links: self.via_links.clone(),
            shared: self.shared.clone(),
            services: self.services.clone(),
            chain: crate::service::forked(&self.chain),
            depth: 0,
            pipe_div: None,
            exact_div: None,
            range_arg: None,
            cur_file: None,
            caller_file: None,
            fuel: u64::MAX,
            // A test's handle, a local service's a test calls among them, keeps a test's effects:
            // it had the policy's all, and a service's server fn wrote and fetched with no
            // `--allow` (FEEDBACK107.md, Q-1581, found in review; branch feedback107-109).
            allowed: if self.test_mode { crate::testing::effects() } else { crate::policy::ceiling() },
            script: None,
            script_runs: Vec::new(),
            in_helper: false,
            restrictor: None,
            route_limit: None,
            server_fns: self.server_fns.clone(),
            site: self.site.clone(),
            tenant: None,
            tenant_named: false,
            no_such_tenant: false,
            request_id: None,
            deadline: None,
            upload_body: None,
            upload_files: None,
            set_cookies: Vec::new(),
            session: None,
            session_id: None,
            session_ends: None,
            visitor_read: false,
            offline_page: false,
            visitor_other: false,
            offline_seen: None,
            locale_read: false,
            answering: false,
            locale: None,
            program: self.program.clone(),
            program_files: self.program_files.clone(),
            client_js: self.client_js.clone(),
            client_lazy: self.client_lazy.clone(),
            client_known: self.client_known.clone(),
            client_hash: self.client_hash.clone(),
            uses_atomic: self.uses_atomic,
            bundles: self.bundles.clone(),
            client_pool: self.client_pool.clone(),
            of_several: self.of_several,
            styles: self.styles.clone(),
            current_request: None,
            pending_request: None,
            asked: None,
            who: None,
            islands: Vec::new(),
            page_states: self.page_states.clone(),
            select_pending: None,
            select_want: None,
            island_scopes: Vec::new(),
            island_scopes_at: Vec::new(),
            in_svg: false,
            ns: Default::default(),
            literals: 0,
            err_shown: false,
            rendering: None,
            marked: (0, 0),
            state_again: None,
            in_component: false,
            args_made: false,
            pg_tx: std::sync::Mutex::new(Vec::new()),
            reads: None,
            read_request: false,
            in_run: false,
            acted: false,
            last_live: None,
            tx_depth: 0,
            pending: Vec::new(),
            pending_raw: Vec::new(),
            published: None,
            sqlite_tx: 0,
            catching_drops: 0,
            dropped: None,
            db: self.db.clone(),
            db_gen: self.db_gen.clone(),
            db_fast: (0, None),
            scan_fast: None,
            db_default_ptr: self.db_default_ptr,
            db_conns: self.db_conns.clone(),
            declared: self.declared.clone(),
            db_on: None,
            tx_on: Vec::new(),
            wrote_req: None,
            prefetching: None,
            read_only: false,
            changed: None,
            db_resolving: Vec::new(),
            db_loop: None,
            base: self.base.clone(),
            mounts: self.mounts.iter().map(|(p, m)| (p.clone(), m.fork())).collect(),
            remote_mounts: self.remote_mounts.clone(),
            remote_sources: self.remote_sources.clone(),
            is_service: self.is_service,
            retired: self.retired.clone(),
            own_seqs: Vec::new(),
            printing: false,
            stored: false,
            exec_discard: false,
            keep_last: true,
            code_id: self.code_id,
            text: None,
            text_small: None,
            in_job: self.in_job,
            stop: None,
            env_file: self.env_file.clone(),
            declared_services: self.declared_services.clone(),
            accept: self.accept.clone(),
            fn_callers: self.fn_callers.clone(),
            mcp: self.mcp.clone(),
            asking: None,
            in_tool: self.in_tool,
            stdio_request: self.stdio_request,
            offered_tools: self.offered_tools.clone(),
            ready_checks: self.ready_checks.clone(),
            style_with: self.style_with.clone(),
            style_with_fn: self.style_with_fn.clone(),
            types: self.types.clone(),
            js_libs: self.js_libs.clone(),
            page_names: self.page_names,
            stream_out: None,
            pending_stream: None,
            streams_direct: false,
            parent_rules: None,
            mount_rules: Vec::new(),
            rendered_island: false,
            island_nonce: self.island_nonce,
            load_kept: self.load_kept.clone(),
            scroll_island: false,
            page_head: None,
            head_sent: None,
            head_depth: 0,
            island_names: Vec::new(),
            styles_used: Vec::new(),
            deferred: Vec::new(),
            island_defers: Vec::new(),
            state_preset: None,
            spare: Held::new(),
            view_cache: self.view_cache.clone(),
            tracks: Vec::new(),
            trace: Default::default(),
            test_mode: self.test_mode,
            in_test: false,
            tests: Vec::new(),
        }
    }

    /// The source files this program has loaded (the main file and `use`d
    /// files), and those of the programs it mounts or calls as services.
    pub fn files(&self) -> Vec<PathBuf> {
        self.loaded.iter().chain(self.watched.iter()).chain(self.via_links.iter()).cloned().collect()
    }

    /// A file reached through a symbolic link, of its own or of a folder on its way, is watched
    /// by that way too, so a link pointed elsewhere (`ln -sfn`, a `current` release) is seen
    /// (FEEDBACK31.md, Q-383; branch feedback27-35-fixes).
    /// What `use`, `mount` and `service` paths count from: the program's folder, or for a main
    /// file that is a link, the folder of the file it leads to, where they were looked for
    /// beside the link (FEEDBACK55.md, Q-817; branch feedback55). The policy, `.env` and data
    /// count from `base_dir`, as given.
    pub(crate) fn src_dir(&self) -> &Path {
        if self.src_dir.as_os_str().is_empty() {
            &self.base_dir
        } else {
            &self.src_dir
        }
    }

    fn note_link(&mut self, path: &Path) {
        let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf()) };
        if abs.ancestors().any(|a| a.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink())) {
            Arc::make_mut(&mut self.via_links).insert(abs);
        }
    }

    /// Announces changes to `topics`, after the current transaction commits.
    pub fn publish(&mut self, topics: Vec<String>) {
        self.mark_impure();
        // Each program has its own topics (two mounted apps may both have
        // a `notes` table).
        let raw = topics.clone();
        let topics: Vec<String> = topics.into_iter().map(|t| self.scope_topic(t)).collect();
        if self.tx_depth > 0 {
            // Once each: 100,000 inserts in a transaction are one change to their table, not
            // 100,000 to announce when it commits. The two lists stay the same length, as a
            // rollback cuts both at one place.
            for (t, r) in topics.into_iter().zip(raw) {
                if !self.pending.iter().rev().take(64).any(|p| *p == t) {
                    self.pending.push(t);
                    self.pending_raw.push(r);
                }
            }
        } else {
            let seq = self.shared.publish(&topics);
            if self.reads.is_some() {
                self.own_seqs.push(seq);
            }
            self.note_published(raw);
        }
    }

    /// As `publish`, for database table writes (`db:t` or `db@label:t`): inside a transaction where
    /// the table is already pending, avoids allocating topic strings on every statement.
    pub(crate) fn publish_db_writes(&mut self, label: Option<&str>, writes: &[String]) {
        self.mark_impure();
        if self.tx_depth > 0 && self.base.is_empty() && self.site.tenant_rule.is_none() && self.tenant.is_none() {
            for w in writes {
                let seen = self.pending.iter().rev().take(64).any(|p| match label {
                    None => p.strip_prefix("db:") == Some(w.as_str()),
                    Some(l) => p.strip_prefix("db@").and_then(|rest| rest.strip_prefix(l)).and_then(|rest| rest.strip_prefix(':')) == Some(w.as_str()),
                });
                if !seen {
                    let s = match label {
                        None => format!("db:{}", w),
                        Some(l) => format!("db@{}:{}", l, w),
                    };
                    self.pending.push(s.clone());
                    self.pending_raw.push(s);
                }
            }
            return;
        }
        let topics: Vec<String> = writes
            .iter()
            .map(|w| match label {
                None => format!("db:{}", w),
                Some(l) => format!("db@{}:{}", l, w),
            })
            .collect();
        self.publish(topics);
    }

    /// While answering a service call, keeps the topics just announced
    /// that the caller's pages may watch: those the program names itself,
    /// not its own tables (`db:`) or variables (`var:`), which the caller
    /// does not share (FEEDBACK4.md, Q-038; branch bank-fixes).
    pub(crate) fn note_published(&mut self, raw: Vec<String>) {
        if let Some(out) = &mut self.published {
            for t in raw {
                if !(t.starts_with("db:") || t.starts_with("db@") || t.starts_with("var:")) && !out.contains(&t) {
                    out.push(t);
                }
            }
        }
    }

    /// Notes that the running `live` loader depends on `topic`.
    pub fn watch(&mut self, topic: String) {
        let topic = self.scope_topic(topic);
        self.note_dep(topic);
    }

    /// Records a topic (already prefixed) for the running `live` loader and
    /// the renders being cached.
    fn note_dep(&mut self, topic: String) {
        if let Some(t) = self.tracks.last_mut() {
            t.deps.push(topic.clone());
        }
        if let Some(r) = &mut self.reads {
            r.insert(topic);
        }
    }

    /// The renders being cached used the locale: they are kept per locale.
    pub fn note_locale(&mut self) {
        self.locale_read = true;
        // A rule of the program's can read anything of the visitor's (FEEDBACK55.md, Q-886; branch
        // feedback55).
        if self.site.locale_rule.is_some() {
            self.visitor_read = true;
        }
        for t in &mut self.tracks {
            t.locale = true;
        }
    }

    /// The renders being cached did something that cannot be.
    pub(crate) fn mark_impure(&mut self) {
        for t in &mut self.tracks {
            t.impure = true;
        }
    }

    /// What a builtin called in a render being kept or a `live` run does to it (see
    /// `viewcache::Kind`).
    fn note_builtin(&mut self, name: &'static str) {
        use crate::viewcache::Kind;
        match crate::viewcache::kind_of(name) {
            Kind::Pure => {}
            Kind::Reads => self.mark_impure(),
            Kind::Acts => {
                self.mark_impure();
                self.acted = true;
            }
        }
    }

    /// Hits and misses of the view cache so far.
    pub fn view_cache_stats(&self) -> (u64, u64) {
        match &self.view_cache {
            Some(c) => {
                let c = c.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                (c.hits, c.misses)
            }
            None => (0, 0),
        }
    }

    /// A root-relative URL ("/x") as seen from outside this program.
    pub fn with_base(&self, url: &str) -> String {
        if !self.base.is_empty() && url.starts_with('/') && !url.starts_with("//") {
            format!("{}{}", self.base, url)
        } else {
            url.to_string()
        }
    }

    #[cold]
    fn note_global_read(&mut self, env: &Env, name: &str) {
        if let Some((v, true)) = lookup_global(env, name) {
            let module = matches!(&v, Value::Map(m) if is_module_map(m));
            if !module && !matches!(v, Value::Func(_) | Value::Builtin(..)) {
                self.watch(format!("var:{}", name));
            }
        }
    }

    /// Runs `f` without holding the interpreter lock, so other requests can
    /// run while this one waits. `f` must not touch Quillo values.
    pub fn unlocked<T: Send>(&mut self, f: impl FnOnce() -> T + Send) -> T {
        self.unlocked_as(f, false)
    }

    /// `unlocked`, for a statement on a connection that a transaction of this request holds, with
    /// its locks: in a request it goes before the other waits and gets a thread when all are
    /// taken, perhaps by requests waiting on those locks. Queued behind them, its statement or its
    /// commit waited for good: 50 to 100 requests at once on one row stopped every database route
    /// on PostgreSQL, and MySQL's for 50 s (FEEDBACK78.md, Q-1168; branch feedback75).
    pub(crate) fn unlocked_in_transaction<T: Send>(&mut self, f: impl FnOnce() -> T + Send) -> T {
        self.unlocked_as(f, true)
    }

    #[inline(always)]
    fn unlocked_as<T: Send>(&mut self, f: impl FnOnce() -> T + Send, tx: bool) -> T {
        fn block_here<T>(work: impl FnOnce() -> T) -> T {
            if tokio::runtime::Handle::try_current().is_ok_and(|h| matches!(h.runtime_flavor(), tokio::runtime::RuntimeFlavor::MultiThread)) {
                tokio::task::block_in_place(work)
            } else {
                work()
            }
        }
        // Inside a SQLite transaction, another request would run its SQL in
        // this one's transaction: committed or rolled back with it, and
        // seeing what it has not committed. So the wait holds everyone up.
        // The thread's hold too: a service's code runs on an interpreter of its own, here
        // (FEEDBACK44.md, Q-579; found in review).
        if self.sqlite_tx > 0 || crate::httpd::held() {
            return block_here(f);
        }
        // A request in the server is a coroutine: it pauses, `f` runs on
        // another thread, and the server answers other requests meanwhile.
        let waited = if tx { crate::httpd::wait_elsewhere_in_transaction(f) } else { crate::httpd::wait_elsewhere(f) };
        let f = match waited {
            Ok(v) => return v,
            Err(f) => f,
        };
        // Takes the lock back even if `f` panics, so the worker that
        // catches the panic gives back a lock it holds.
        struct Relock<'a>(&'a crate::shared::Gil);
        impl Drop for Relock<'_> {
            fn drop(&mut self) {
                self.0.acquire();
            }
        }
        crate::h2srv::flush_active_sink();
        // Declare `_pause_busy` before `_relock` so Drop restores `since` only after GIL re-acquisition.
        let _pause_busy = crate::httpd::pause_watched();
        self.shared.gil.release();
        let _relock = Relock(&self.shared.gil);
        block_here(f)
    }

    /// The request being handled, as the `request` map (made now if needed).
    pub fn request_value(&mut self) -> Option<Value> {
        self.read_request = true;
        if self.current_request.is_none() {
            if let (Some(p), Some(req)) = (&self.pending_request, self.asked()) {
                let mut r = p.make(req);
                // `request.id`: the id calls to services pass on.
                if let (Value::Map(m), Some(id)) = (&mut r, &self.request_id) {
                    Arc::make_mut(m).insert("id".into(), Value::str(&**id));
                }
                self.current_request = Some(r);
            }
        }
        self.current_request.clone()
    }

    /// While a page is prefetched, the code may read but not change
    /// anything (a database, a global, a cookie, a file, another server):
    /// what would stops it here, and the prefetch is answered "not
    /// prefetched" (the page is made when the link is followed).
    pub(crate) fn no_writes(&mut self, what: &str, line: u32) -> Result<(), Ctrl> {
        if let Some(flag) = &self.changed {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        match &self.prefetching {
            Some(flag) => {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
                fail(line, format!("{}: {}", PREFETCH_REFUSED, what))
            }
            None => Ok(()),
        }
    }

    /// Whether what changes something matters to this request (see `no_writes`).
    #[inline]
    pub(crate) fn writes_noted(&self) -> bool {
        self.prefetching.is_some() || self.changed.is_some()
    }

    /// Whether direct UDP dispatch can execute without tracking, fuel, debugging, or effect restrictions.
    #[inline]
    pub(crate) fn can_fast_udp(&self) -> bool {
        self.fuel == u64::MAX
            && self.allowed == ALL_EFFECTS
            && self.stop.is_none()
            && !self.in_run
            && self.tracks.is_empty()
            && self.asking.is_none()
            && self.chain.is_none()
            && self.exact_div.is_none()
            && !self.writes_noted()
    }

    /// `parallel(f, g, ...)`: calls the functions at once and gives back
    /// their results, in order. Each runs on a thread of its own with its own
    /// handle on the program; since waiting (for the database, HTTP, `sleep`)
    /// lets other Quillo code run, their waits overlap. The first failure,
    /// in order, is the result; error values are results like any other.
    ///
    /// Where other threads would change what the code means, the functions
    /// run one after another instead: inside a transaction (their SQL would
    /// run outside it), and while what is read is being recorded (a `live`
    /// loader, a cached view, a component's state).
    pub fn run_parallel(&mut self, fs: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        for (i, f) in fs.iter().enumerate() {
            if !matches!(f, Value::Func(_) | Value::Builtin(..)) {
                return fail(
                    line,
                    format!("`parallel` takes functions to call, like parallel(() => a(), () => b()); argument {} is {}", i + 1, f.type_name()),
                );
            }
        }
        let in_tx = self.tx_depth > 0
            || self.sqlite_tx > 0
            || !self.pg_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty();
        // And in a tool's call that may ask its user: its questions come in the order its code
        // asks them, on this handle (FEEDBACK56.md, Part E; branch feedback56).
        // And in a script: its functions under its steps, time and world, where a fork's had none of
        // them (Q-1274, found in the second review of the trusted CSS of FEEDBACK79.md's Q-1250; branch feedback72-81).
        if fs.len() < 2 || in_tx || self.reads.is_some() || !self.tracks.is_empty() || !self.islands.is_empty() || self.asking.is_some() || self.fuel != u64::MAX {
            let mut out = Vec::with_capacity(fs.len());
            for f in &fs {
                out.push(self.call(f, Vec::new(), line)?);
            }
            return Ok(Value::list(out));
        }
        // In the server: each function as a coroutine on the event loop, so
        // their waits (queries, `http.*`) overlap without threads.
        let stop = Arc::new(Stop { now: Default::default(), up: self.stop.clone() });
        // The answer's nonce made before the functions are forked, so that islands they render carry
        // it, where each made its own and none was taken up (the third review of slice W1;
        // FEEDBACK51.md, Q-667; branch feedback86-89).
        if self.current_request.is_some() || self.pending_request.is_some() {
            self.island_nonce.get_or_insert_with(crate::server::island_nonce);
        }
        if crate::httpd::in_task() {
            let mut results: Vec<Option<(Result<Value, Ctrl>, Back)>> = (0..fs.len()).map(|_| None).collect();
            let base = results.as_mut_ptr() as usize;
            let children: Vec<Box<dyn FnOnce()>> = fs
                .into_iter()
                .enumerate()
                .map(|(i, f)| {
                    let mut it = self.task_fork();
                    it.stop = Some(stop.clone());
                    Box::new(move || {
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| it.call(&f, Vec::new(), line)))
                            .unwrap_or_else(|_| fail(line, "a function given to `parallel` failed unexpectedly"));
                        it.failed(&r);
                        let back = it.back();
                        // SAFETY: `results` is not touched (or moved) while
                        // the children run; the request waits for them.
                        unsafe { *(base as *mut Option<(Result<Value, Ctrl>, Back)>).add(i) = Some((r, back)) };
                    }) as Box<dyn FnOnce()>
                })
                .collect();
            crate::httpd::run_children(children);
            return self.parallel_results(results.into_iter().map(|r| r.unwrap_or_else(|| (fail(line, "a function given to `parallel` failed unexpectedly"), Back::default()))));
        }
        let tasks: Vec<(Interp, Value)> = fs
            .into_iter()
            .map(|f| {
                let mut it = self.task_fork();
                it.stop = Some(stop.clone());
                (it, f)
            })
            .collect();
        let shared = self.shared.clone();
        let loading = crate::value::loading();
        let results: Vec<(Result<Value, Ctrl>, Back)> = self.unlocked(|| {
            std::thread::scope(|s| {
                let running: Vec<_> = tasks
                    .into_iter()
                    .map(|(mut it, f)| {
                        let shared = &shared;
                        std::thread::Builder::new().name("quillo-parallel".into()).stack_size(8 << 20).spawn_scoped(s, move || {
                            shared.gil.acquire();
                            // Loading where the program is: an island rendered carries the load
                            // nonce, as the program's own would (the fourth review of slice W1;
                            // FEEDBACK51.md, Q-667; branch feedback86-89).
                            crate::value::set_loading(loading);
                            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| it.call(&f, Vec::new(), line)))
                                .unwrap_or_else(|_| fail(line, "a function given to `parallel` failed unexpectedly"));
                            it.failed(&r);
                            let back = it.back();
                            shared.gil.release();
                            (r, back)
                        })
                    })
                    .collect();
                running
                    .into_iter()
                    .map(|t| match t {
                        Ok(h) => h.join().unwrap_or_else(|_| (fail(line, "a function given to `parallel` failed unexpectedly"), Back::default())),
                        Err(e) => (fail(line, format!("`parallel` could not start a thread: {}", e)), Back::default()),
                    })
                    .collect()
            })
        });
        self.parallel_results(results.into_iter())
    }

    /// The functions' results in order, the first failure being the call's; what each did to the
    /// answer is the request's, in their order, as if they had run one after another
    /// (FEEDBACK55.md, Q-796; branch feedback55).
    /// A function stopped because another failed is not the failure (Q-804), unless that is all
    /// there is: a `parallel` around this one was stopped.
    fn parallel_results(&mut self, results: impl Iterator<Item = (Result<Value, Ctrl>, Back)>) -> Result<Value, Ctrl> {
        let mut out = Vec::with_capacity(results.size_hint().0);
        let (mut first, mut stopped): (Option<Ctrl>, Option<Ctrl>) = (None, None);
        for (r, back) in results {
            self.take_back(back);
            match r {
                Ok(v) => out.push(v),
                Err(Ctrl::Error(e)) if e.msg == PARALLEL_STOPPED => {
                    stopped.get_or_insert(Ctrl::Error(e));
                }
                Err(e) => {
                    first.get_or_insert(e);
                }
            }
        }
        match first.or(stopped) {
            Some(e) => Err(e),
            None => Ok(Value::list(out)),
        }
    }

    /// A `parallel` function that failed stops the others (Q-804).
    fn failed(&self, r: &Result<Value, Ctrl>) {
        if let (Err(_), Some(s)) = (r, &self.stop) {
            s.now.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// What a `parallel` function did to the answer being made: the cookies it queued and the
    /// session it set, which a function's own handle on the program dropped (a logout with
    /// `end_session()` in one left the visitor signed in), and whether it read who the visitor
    /// is, which makes the answer theirs (FEEDBACK55.md, Q-796; branch feedback55).
    /// What it announced while answering another service's call goes back with that answer, and
    /// a write makes the request's reads go to the primary, after `parallel` as in it (found in
    /// review).
    fn back(&mut self) -> Back {
        Back {
            cookies: std::mem::take(&mut self.set_cookies),
            session: self.session.take(),
            visitor_read: self.visitor_read,
            visitor_other: self.visitor_other,
            offline_seen: self.offline_seen.take(),
            session_id: self.session_id.clone(),
            locale_read: self.locale_read,
            read_request: self.read_request,
            acted: self.acted,
            published: self.published.take(),
            wrote_req: self.wrote_req,
            refused: self.asking.take(),
        }
    }

    fn take_back(&mut self, b: Back) {
        if self.asking.is_none() {
            self.asking = b.refused;
        }
        self.visitor_read |= b.visitor_read;
        self.visitor_other |= b.visitor_other;
        if self.offline_seen.is_none() {
            self.offline_seen = b.offline_seen;
        }
        self.locale_read |= b.locale_read;
        self.read_request |= b.read_request;
        self.acted |= b.acted;
        if let Some(p) = b.published {
            self.note_published(p);
        }
        if b.wrote_req.is_some() {
            self.wrote_req = b.wrote_req;
        }
        if !b.cookies.is_empty() || self.session.is_none() {
            crate::session::take_back(self, b.cookies, b.session, b.session_id);
        }
    }

    /// A handle for a `parallel` task: the program, and what the caller may
    /// do (effects, the request being handled).
    fn task_fork(&self) -> Interp {
        let mut it = self.fork();
        it.depth = self.depth;
        it.allowed = self.allowed;
        it.restrictor = self.restrictor.clone();
        it.in_component = self.in_component;
        it.current_request = self.current_request.clone().or_else(|| self.pending_request.as_ref().zip(self.asked()).map(|(p, req)| p.make(req)));
        it.in_run = self.in_run;
        it.tenant = self.tenant.clone();
        it.tenant_named = self.tenant_named;
        it.request_id = self.request_id.clone();
        it.prefetching = self.prefetching.clone();
        it.changed = self.changed.clone();
        it.upload_body = self.upload_body.clone();
        it.upload_files = self.upload_files.clone();
        it.locale = self.locale.clone();
        // The session as the request has it now: one it set before is the one a function reads
        // (FEEDBACK55.md, Q-796; branch feedback55). What it announces for a calling service is
        // gathered as the request's is, and a write the request made before sends its reads to
        // the primary (found in review).
        it.session = self.session.clone();
        it.published = self.published.as_ref().map(|_| Vec::new());
        it.wrote_req = self.wrote_req;
        it
    }

    /// The tenant the code is running for: the request's (see `tenant_from`),
    /// or the one `with_tenant` set; none outside a request.
    pub fn tenant(&mut self) -> Option<Arc<str>> {
        if let Some(t) = &self.tenant {
            return t.clone();
        }
        let Some(rule) = self.site.tenant_rule.clone() else {
            self.tenant = Some(None);
            return None;
        };
        // Told by the program's own rule, from anything in the request, the page is the visitor's.
        // A run is kept by the tenant in force, whoever told it (see `run_scope`; FEEDBACK55.md,
        // Q-879; branch feedback55).
        self.visitor_read |= matches!(rule, crate::site::TenantRule::Function(_));
        self.visitor_other |= matches!(rule, crate::site::TenantRule::Function(_));
        let Some(Value::Map(req)) = self.request_value() else { return None };
        let found = match rule {
            crate::site::TenantRule::Subdomain(domain) => {
                let host = match req.get("headers") {
                    Some(Value::Map(h)) => match h.get("host") {
                        Some(Value::Str(s)) => s.to_ascii_lowercase(),
                        _ => String::new(),
                    },
                    _ => String::new(),
                };
                let host = host.rsplit_once(':').filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit())).map_or(host.as_str(), |(h, _)| h);
                host.strip_suffix(domain.as_str()).and_then(|s| s.strip_suffix('.')).map(str::to_string)
            }
            crate::site::TenantRule::Function(f) => match self.call(&f, vec![Value::Map(req)], 0) {
                // Trusted CSS too, which is the `str` it is (FEEDBACK79.md, Q-1250; branch
                // feedback72-81).
                Ok(Value::Str(s) | Value::Css(s)) => Some(s.to_string()),
                _ => None,
            },
        };
        // A name that could not be a tenant's is no tenant.
        let t: Option<Arc<str>> = found.filter(|n| crate::site::tenant_name_ok(n)).map(Arc::from);
        self.tenant = Some(t.clone());
        t
    }

    /// A topic as this program and tenant see it: a tenant's own unless it
    /// is a global variable's (`var:`), which all tenants share.
    fn scope_topic(&mut self, topic: String) -> String {
        let topic = if topic.starts_with("var:") || self.site.tenant_rule.is_none() && self.tenant.is_none() {
            topic
        } else {
            match self.tenant() {
                Some(t) => format!("{}@{}", t, topic),
                None => topic,
            }
        };
        if self.base.is_empty() { topic } else { format!("{}|{}", self.base, topic) }
    }

    /// Whose a parse of this program's files is (`PARSED`): this instance's, where the program
    /// runs as several (the programs it mounts and the services it loads have its lock, and so
    /// are its), and anyone's otherwise, as a reload of the one program there is takes the
    /// parses of the load before.
    pub(crate) fn parse_owner(&self) -> usize {
        if self.client_pool.is_some() || self.of_several { Arc::as_ptr(&self.shared) as usize } else { 0 }
    }

    /// Parses and runs a program's top level, registering its routes.
    pub fn load_source(&mut self, src: &str, file: &str) -> Result<Value, QuilloError> {
        let abs = source_path(Path::new(file));
        self.uses_atomic |= src.contains(".atomic");
        let owner = self.parse_owner();
        let mut stmts = parse_cached(owner, src, abs.clone(), file, None, None)?;
        let src_dir = self.src_dir().to_path_buf();
        if self.test_mode {
            crate::check::apply_test_prelude(Arc::make_mut(&mut stmts), Path::new(file), &src_dir);
        }
        // What each file sees, before any of them runs (src/modules.rs).
        if stmts.iter().any(|s| matches!(s, Stmt::Use(p, ..) if !crate::ast::is_script(p))) {
            let links = crate::modules::link(Path::new(file), stmts.clone(), &src_dir, &mut |_, full| {
                let src = crate::error::read_source(full).ok()?;
                parse_cached(owner, &src, source_path(full), &full.display().to_string(), None, None).ok()
            });
            if let Some(p) = links.problems.first() {
                return Err(QuilloError::new(p.message.clone(), p.line).in_file(&p.file.display().to_string()));
            }
            let key = crate::modules::key(Path::new(file));
            let (names, tables) = (links.renames(&key), links.tables(&key));
            if names.is_some() || tables.is_some() {
                stmts = parse_cached(owner, src, abs.clone(), file, names, tables)?;
                if self.test_mode {
                    crate::check::apply_test_prelude(Arc::make_mut(&mut stmts), Path::new(file), &src_dir);
                }
            }
            self.links = Arc::new(links);
        }
        self.page_names = self.page_names || crate::check::names_browser_root(&stmts);
        Arc::make_mut(&mut self.program).push(stmts.clone());
        if let Some(f) = &abs {
            Arc::make_mut(&mut self.program_files).insert(Arc::as_ptr(&stmts) as usize, f.clone());
        }
        let env = self.globals.clone();
        let mut last = Value::Nil;
        let debugging = crate::debug::on();
        if debugging {
            crate::debug::enter(self, "<main>", abs, 1);
        }
        let loading = crate::value::set_loading(true);
        let r = self.load_stmts(&stmts, &env, file, &mut last);
        crate::value::set_loading(loading);
        if debugging {
            crate::debug::leave(self);
        }
        r?;
        // The markup it made at load with islands in it, kept, for answers to give them their nonce;
        // this load's, in place of any before (`server::LoadKept`; the fourth review of slice W1;
        // FEEDBACK51.md, Q-667; branch feedback86-89).
        if !self.test_mode {
            self.load_kept = crate::server::LoadKept::of(&self.globals, &self.island_names);
            self.build_client().map_err(|e| e.in_file(file))?;
        }
        Ok(last)
    }

    fn load_stmts(&mut self, stmts: &[Stmt], env: &Env, file: &str, last: &mut Value) -> Result<(), QuilloError> {
        // Top-level code is in its file, so an error it makes or drops names it (FEEDBACK27.md,
        // Q-332 and Q-333; branch feedback27-35-fixes).
        let was = self.cur_file.replace(Arc::from(file));
        let r = self.load_stmts_in(stmts, env, file, last);
        self.cur_file = was;
        r
    }

    fn load_stmts_in(&mut self, stmts: &[Stmt], env: &Env, file: &str, last: &mut Value) -> Result<(), QuilloError> {
        let n = stmts.len();
        for (i, s) in stmts.iter().enumerate() {
            // What gives a value no one takes: a loop in it makes no list. The last statement
            // gives the program's value, which only a program loaded from text is asked for
            // (FEEDBACK29.md, Q-356; branch feedback29-fixes).
            let r = match s {
                Stmt::Expr(e) if (i + 1 < n || !self.keep_last) && !crate::debug::on() => self.eval_unused(e, env),
                s => self.exec_stmt(s, env),
            };
            match r {
                Ok(v) => *last = v,
                Err(Ctrl::Error(e)) => return Err(e.in_file(file)),
                // An error that reaches the top has no one left to hand it to: the
                // program failed, and says so (FEEDBACK29.md, Q-350; branch
                // feedback29-fixes).
                Err(Ctrl::Return(Value::Err(e, _, at))) => {
                    let text = crate::value::told(|| e.display());
                    return Err(QuilloError::new(at.before(&text), 0).in_file(file));
                }
                Err(Ctrl::Return(v)) => {
                    *last = v;
                    break;
                }
                Err(Ctrl::Reply(_)) => return Err(QuilloError::new("`reply` used outside of a route", 0).in_file(file)),
            }
        }
        Ok(())
    }

    /// Compiles the program's components (and what they use) for the browser.
    pub fn build_client(&mut self) -> Result<(), QuilloError> {
        self.client_known = Default::default();
        let Some(pool) = self.client_pool.clone() else { return self.build_client_alone() };
        // One build for the instances of a program (`client::Pool`; FEEDBACK130.md, Q-2131;
        // branch feedback123-130): the first one's, where this instance's files are the same.
        // Not in development, where the bundle is made when it is asked for.
        let source = (!crate::client::DEV.load(std::sync::atomic::Ordering::Relaxed)).then(|| crate::client_cache::source_hash(self));
        match source.as_deref().and_then(|s| pool.built(s)) {
            Some((js, bundles)) => {
                self.client_hash = Default::default();
                self.client_js = js;
                self.bundles = Arc::new(std::sync::Mutex::new(bundles));
                self.styles = Arc::new(std::sync::Mutex::new(crate::styles::Styles::collect(self)?));
            }
            None => {
                self.build_client_alone()?;
                if let Some(source) = source {
                    pool.keep_built(source, self.client_js.clone(), &self.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
                }
            }
        }
        // And what each makes from here on, by its name, for a request that reaches another
        // (Q-2135).
        pool.join(Arc::as_ptr(&self.shared) as usize, &self.bundles, &self.styles);
        Ok(())
    }

    fn build_client_alone(&mut self) -> Result<(), QuilloError> {
        // In development the whole program's bundle is made when first asked
        // for: each page compiles its own components, and a reload is a
        // third quicker without it (FEEDBACK15.md, Q-098; branch dev-maps-once).
        self.client_hash = Default::default();
        if crate::client_cache::try_load_cached(self)? {
            self.styles = Arc::new(std::sync::Mutex::new(crate::styles::Styles::collect(self)?));
            return Ok(());
        }
        let runtime = if crate::client::DEV.load(std::sync::atomic::Ordering::Relaxed) {
            self.client_js = Arc::new(String::new());
            self.client_lazy = Default::default();
            None
        } else {
            let (js, runtime) = crate::client::bundle_and_runtime(self)?;
            self.client_js = Arc::new(js);
            runtime.map(Arc::new)
        };
        let mut bundles = crate::client::Bundles::default();
        bundles.runtime = runtime;
        self.bundles = Arc::new(std::sync::Mutex::new(bundles));
        self.styles = Arc::new(std::sync::Mutex::new(crate::styles::Styles::collect(self)?));
        Ok(())
    }

    /// The whole program's bundle: `/_quillo/quillo.js`, and a page's bundle
    /// no longer kept. In development it is made here, the first time; a
    /// component that cannot run in the browser then says so in the
    /// browser's console instead of at load.
    /// A hash of the bundle `client_js` gives, made once for it, for a page that moves in place
    /// (`server::in_place_key`; review of slice H).
    pub(crate) fn client_js_hash(&self) -> String {
        self.client_hash.get_or_init(|| crate::client::hash_text(&self.client_js())).clone()
    }

    pub fn client_js(&self) -> Arc<String> {
        if !self.client_js.is_empty() {
            return self.client_js.clone();
        }
        self.client_lazy
            .get_or_init(|| {
                Arc::new(crate::client::bundle(self).unwrap_or_else(|e| {
                    eprintln!("quillo: {}", e);
                    format!("console.error({});\n", serde_json::json!(e.to_string()))
                }))
            })
            .clone()
    }

    /// The bundle for a page with these components: its address's hash,
    /// whether it takes the runtime file, and the styles it can show. None
    /// when it cannot be made (the full bundle serves).
    pub fn bundle_for_page(&self, names: &[String]) -> Option<crate::client::PageRef> {
        let mut sorted = names.to_vec();
        sorted.sort();
        sorted.dedup();
        let key = sorted.join(",");
        let runtime = {
            let mut b = self.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(hash) = b.hash_for_roots(&key) {
                return Some(hash);
            }
            b.runtime.clone()
        };
        // With the page states its code reads, the only ones its page carries (FEEDBACK75.md,
        // Q-1058; branch feedback75).
        let (made, states, chunks, lazy_key) = crate::client::bundle_for_states_with_chunks(self, &sorted, runtime.as_deref()).ok()?;
        Some(self.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keep_with_chunks(key, made, states, chunks, &lazy_key))
    }

    /// A page's bundle by its hash: this instance's, or the one another instance of the program
    /// made (`client::Pool`; FEEDBACK130.md, Q-2135; branch feedback123-130). This instance's
    /// lock is let go before another's is taken.
    pub fn bundle_by_hash(&self, hash: &str) -> Option<Arc<String>> {
        let own = self.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).by_hash(hash);
        own.or_else(|| self.client_pool.as_ref()?.bundle(hash))
    }

    pub fn chunk_by_hash(&self, hash: &str) -> Option<Arc<String>> {
        let own = self.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).chunk_by_hash(hash);
        own.or_else(|| self.client_pool.as_ref()?.chunk(hash))
    }

    /// The sheet of the styles a page shows (FEEDBACK8.md, Q-068; branch
    /// feedback8-fixes): its hash, or none when none of them has a style.
    pub fn sheet_for_page(&self, ids: &[String]) -> Option<String> {
        self.styles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).sheet_for(ids)
    }

    /// A page's sheet by its hash, or, for one no longer kept, every style.
    pub fn sheet_by_hash(&self, hash: &str) -> (Arc<String>, bool) {
        let own = self.styles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).by_hash(hash);
        // Another instance's, as a bundle's is (`bundle_by_hash`).
        match own.or_else(|| self.client_pool.as_ref()?.sheet(hash)) {
            Some(css) => (css, true),
            None => (Arc::new(self.styles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).all()), false),
        }
    }

    /// The runtime file pages' bundles share, when there is one: its hash
    /// and its code.
    pub fn runtime_file(&self) -> Option<(String, Arc<String>)> {
        self.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).runtime.as_ref().map(|r| (r.hash.clone(), r.js.clone()))
    }

    pub fn runtime_part(&self, hash: &str) -> Option<Arc<String>> {
        self.bundles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .runtime
            .as_ref()
            .and_then(|r| r.part_js(hash))
    }

    /// The runtime file's code only a failure runs, by its hash (FEEDBACK88.md, Q-1380; branch
    /// feedback86-89).
    pub fn recovery_file(&self, hash: &str) -> Option<Arc<String>> {
        let b = self.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        b.runtime.as_ref().and_then(|r| r.rec.as_ref()).filter(|(h, _)| h == hash).map(|(_, js)| js.clone())
    }

    pub fn devtools_file(&self, hash: &str) -> Option<Arc<String>> {
        let b = self.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        b.runtime.as_ref().and_then(|r| r.tools.as_ref()).filter(|(h, _)| h == hash).map(|(_, js)| js.clone())
    }

    pub fn load_file(&mut self, path: &Path) -> Result<Value, QuilloError> {
        let src = crate::error::read_source(path)
            .map_err(|e| QuilloError::new(format!("cannot read {}: {}", path.display(), crate::builtins::io_words(&e)), 0))?;
        if let Ok(p) = path.canonicalize() {
            // Its private names' tags count from its folder, wherever it was started from
            // (FEEDBACK55.md, Q-807; branch feedback55).
            crate::privacy::set_root(p.parent().unwrap_or(Path::new("/")));
            // Known by identity too, as a second hard link to it is it (FEEDBACK55.md, Q-701;
            // branch feedback55).
            crate::builtins::protect(&p, crate::builtins::OWN_SOURCE);
            Arc::make_mut(&mut self.loaded).insert(p);
        }
        self.note_link(path);
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            self.src_dir = Arc::from(crate::modules::source_dir(path).as_path());
        } else {
            self.src_dir = Arc::from(Path::new(""));
        }
        // Under a `quillo.confirmed`, a file that uses a name another file defines and does not
        // take is refused as the program loads, `--no-check` or not, as `quillo check` says it is
        // an error: the value under the name carries what the other file was confirmed for
        // (`check::untaken_at_load`; FEEDBACK83.md, Q-1300, found by the review of 2a1d3f7;
        // decided by the user 2026-11-24; branch feedback82-85). Once, for the program: a program
        // it mounts or a service it loads is read with it, by its check.
        let outermost = LOADS.with(|l| l.get()) == 0;
        if outermost && !self.test_mode && crate::confirm::held() {
            crate::check::untaken_at_load(path).map_err(|e| QuilloError::new(e, 0))?;
        }
        let _loading = Loading::enter();
        // Nothing asks a program run from its file for its value.
        let keep = std::mem::replace(&mut self.keep_last, false);
        let r = self.load_source(&src, &path.display().to_string());
        self.keep_last = keep;
        // Each `table` the program declared is held to the database it opened, once its top
        // level has run (FEEDBACK114.md, the user's decision 4; branch feedback114-table).
        if outermost && r.is_ok() {
            crate::table::at_start(self).map_err(|e| e.in_file(&path.display().to_string()))?;
        }
        r
    }

    #[inline]
    pub fn exec_stmt(&mut self, s: &Stmt, env: &Env) -> Result<Value, Ctrl> {
        if crate::debug::on() {
            return crate::debug::stmt(self, s, env);
        }
        self.run_stmt(s, env)
    }

    pub(crate) fn run_stmt(&mut self, s: &Stmt, env: &Env) -> Result<Value, Ctrl> {
        match s {
            Stmt::Expr(e) => self.eval(e, env),
            Stmt::Let(Pattern::Bind(n), e, _) => {
                let v = self.eval(e, env)?;
                define(env, *n, v);
                Ok(Value::Nil)
            }
            Stmt::Let(p, e, line) => self.let_pattern(p, e, env, *line),
            Stmt::SetField(o, name, _, e, line) => self.set_field(o, name, e, env, *line),
            // `i += 1` on a local number, a loop's commonest statement, here and at once.
            Stmt::Assign(name, op @ (AssignOp::Add | AssignOp::Sub), e, line) if !self.writes_noted() => {
                let rhs = self.eval(e, env)?;
                if crate::value::bump_local(env, *name, &rhs, matches!(op, AssignOp::Sub)) {
                    return Ok(Value::Nil);
                }
                self.exec_assign(name, op, e, line, env, Some(rhs))
            }
            Stmt::Assign(name, op, e, line) => self.exec_assign(name, op, e, line, env, None),
            Stmt::Return(e, _) => {
                let v = match e {
                    Some(e) => self.eval(e, env)?,
                    None => Value::Nil,
                };
                Err(Ctrl::Return(v))
            }
            // Declarations, run once: out of line, so that their frames are not every statement's
            // (`run_decl`).
            _ => self.run_decl(s, env),
        }
    }

    /// `let` of a pattern. Out of `run_stmt`, whose frame every statement takes, and each level of
    /// a Quillo call: its list of bindings and its message made it larger (FEEDBACK109.md, Q-1701;
    /// branch feedback107-109).
    #[inline(never)]
    fn let_pattern(&mut self, p: &Pattern, e: &Expr, env: &Env, line: u32) -> Result<Value, Ctrl> {
        let v = self.eval(e, env)?;
        let mut binds = Vec::new();
        if self.match_pat(p, &v, Mode::Strict, env, &mut binds)?.is_none() {
            return fail(line, pattern_failed("let", p, &v, None));
        }
        for (n, v) in binds {
            define(env, &n, v);
        }
        Ok(Value::Nil)
    }

    /// `m.name = v`: the server has none of the page's objects: a map's fields are made with `set`
    /// or `{ ...m, name: v }`, never changed in place. Out of `run_stmt`, as `let_pattern` is
    /// (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[cold]
    #[inline(never)]
    fn set_field(&mut self, o: &Expr, name: &str, e: &Expr, env: &Env, line: u32) -> Result<Value, Ctrl> {
        let o = self.eval(o, env)?;
        self.eval(e, env)?;
        let why = match o {
            Value::Map(_) => format!("a map's fields are not set in place: write `m = set(m, \"{}\", …)`", said_name(name)),
            _ => format!("{} has no field `{}` to set: only the page's objects (an element, an event) do, in a component", o.type_name(), said_name(name)),
        };
        fail(line, why)
    }

    /// `run_stmt` for a declaration: a function, route, `use`, type, service, mount or state.
    /// Out of line: in `run_stmt`, what their code needs set up made each statement's frame, and
    /// as other code moved, LLVM inlined a table's `insert` there or not, and a loop of `t += x`
    /// took 0.8% more instructions with one build than another (FEEDBACK52.md, Q-947 review 9;
    /// branch feedback52).
    #[cold]
    #[inline(never)]
    fn run_decl(&mut self, s: &Stmt, env: &Env) -> Result<Value, Ctrl> {
        match s {
            Stmt::Fn(def) if def.test => {
                if self.test_mode {
                    self.tests.push(Arc::new(Closure { def: def.clone(), env: env.clone() }));
                }
                Ok(Value::Nil)
            }
            Stmt::Fn(def) => {
                define(env, &def.name, Value::Func(Arc::new(Closure { def: def.clone(), env: env.clone() })));
                // A taken file's `server fn`, called from the browser only where it was confirmed
                // (FEEDBACK83.md, Q-1301, found in review; branch feedback82-85).
                let offered = || !crate::confirm::held() || crate::confirm::route_ok(self.cur_file.as_deref(), &format!("server fn {}", def.name));
                if def.server && !self.server_fns.contains(&def.name) && offered() {
                    Arc::make_mut(&mut self.server_fns).push(def.name.clone());
                }
                Ok(Value::Nil)
            }
            Stmt::Route(r) => {
                // A taken file's route, served only where it was confirmed (FEEDBACK83.md, Q-1301;
                // branch feedback82-85).
                if crate::confirm::held() && !crate::confirm::route_ok(self.cur_file.as_deref(), &r.shown()) {
                    return Ok(Value::Nil);
                }
                Arc::make_mut(&mut self.routes).push(r.clone());
                Ok(Value::Nil)
            }
            // A browser library: its names, for components' code; on the server
            // they give null, as `js(...)` does (branch js-libraries).
            Stmt::Use(path, Some(names), line, options) if crate::ast::is_script(path) => self.use_script(path, names, line, options, env),
            // Out of line: inlined, its lookups made every statement's frame save registers,
            // and a loop of `t += x` was 4% slower (found in review of FEEDBACK55.md, string
            // speed; branch feedback55).
            Stmt::Use(path, names, line, options) => self.run_use(path, names, line, options),
            Stmt::Type(td) => {
                if !Arc::ptr_eq(env, &self.globals) {
                    return fail(td.line, "`type` must be at the top level");
                }
                Arc::make_mut(&mut self.types).insert(td.name.clone(), td.clone());
                // `User(fields)` makes one (`__record`, src/record.rs).
                let line = td.line;
                let def = Arc::new(FnDef {
                    name: td.name.clone(),
                    params: vec![Param { name: "fields".into(), ty: None, default: Some(Expr::Lit(Lit::Nil)) }],
                    ret: None,
                    err: None,
                    effects: None,
                    server: false,
                    mcp: false,
                    component: false,
                    test: false,
                    line,
                    body: Expr::Call(
                        Box::new(Expr::Ident("__record".into(), line)),
                        vec![Expr::Lit(Lit::Str(td.name.as_str().into())), Expr::Ident("fields".into(), line)],
                        line,
                    ),
                    nesting: 0,
                    file: None,
                    doc: None,
                    hot: Default::default(),
                    request_use: Default::default(), runs_by_itself: Default::default(), run: 0,
                });
                define(env, &td.name, Value::Func(Arc::new(Closure { def, env: env.clone() })));
                Ok(Value::Nil)
            }
            Stmt::Service(name, prefix, file, options, line, mcp) => {
                if !Arc::ptr_eq(env, &self.globals) {
                    return fail(*line, "`service` must be at the top level");
                }
                // `service mcp crm = "https://..."`: kept for later, said as `quillo check` says it
                // (FEEDBACK56.md, Q-853; branch feedback56). `service mcp /billing` runs as
                // `service /billing` does.
                if *mcp && prefix.is_none() {
                    return fail(*line, &crate::service::mcp_calls_later(name));
                }
                let options = match options {
                    Some(e) => Some(self.eval(e, env)?),
                    None => None,
                };
                // A taken file's `service /x`, served at /x only where it was confirmed; its calls
                // are made as a service's with no path are (FEEDBACK83.md, Q-1301, found by the
                // coverage tests; branch feedback82-85).
                let served = |p: &String| !crate::confirm::held() || crate::confirm::route_ok(self.cur_file.as_deref(), &format!("service {}", p));
                let prefix = prefix.as_ref().filter(|p| served(p));
                crate::service::declare(self, name, prefix.map(String::as_str), file, options.as_ref(), *line)?;
                // Its tools' calls are signed both ways (FEEDBACK56.md, Part F, security review).
                if let Some(how) = mcp.then(|| crate::service::unsigned_auth(name)).flatten() {
                    return fail(*line, &crate::service::tools_unsigned(name, how));
                }
                Ok(Value::Nil)
            }
            Stmt::Mount(prefix, file, line) => {
                if !Arc::ptr_eq(env, &self.globals) {
                    return fail(*line, "`mount` must be at the top level");
                }
                // A taken file's mount, loaded only where it was confirmed (FEEDBACK83.md, Q-1301,
                // found by the coverage tests; branch feedback82-85).
                if crate::confirm::held() && !crate::confirm::route_ok(self.cur_file.as_deref(), &format!("mount {}", prefix)) {
                    return Ok(Value::Nil);
                }
                let full = self.src_dir().join(file);
                let dir = full.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.base_dir.to_path_buf());
                let mut sub = Interp::with_shared(dir, self.shared.clone());
                // As a reload read them again (FEEDBACK43.md, Q-494; branch feedback43-drivers).
                if !self.is_service {
                    sub.env_file = self.env_file.clone();
                }
                sub.test_mode = self.test_mode;
                sub.allowed = self.allowed;
                sub.services = self.services.clone();
                sub.base = format!("{}{}", self.base, prefix);
                // A mounted program's instances share theirs too (FEEDBACK130.md, Q-2131 and
                // Q-2135; branch feedback123-130).
                sub.client_pool = self.client_pool.as_ref().map(|p| p.mounted(&sub.base));
                // What a service mounts is part of the service.
                sub.is_service = self.is_service;
                sub.of_several = self.of_several;
                sub.load_file(&full).map_err(|e| Ctrl::Error(Box::new(e.in_file(&full.display().to_string()))))?;
                // Watch the mounted program's files too: watched, not loaded,
                // so a file both `use` still runs here (FEEDBACK4.md, Q-040;
                // branch bank-fixes).
                Arc::make_mut(&mut self.watched).extend(sub.files());
                self.mounts.retain(|(p, _)| p != prefix);
                self.mounts.push((prefix.clone(), sub));
                Ok(Value::Nil)
            }
            _ => {
                let Stmt::State(name, e, _) = s else { return Ok(Value::Nil) };
                // At the top: the page's, never the globals' (FEEDBACK68.md; branch global-state).
                if self.islands.is_empty() && Arc::ptr_eq(env, &self.globals) {
                    let mut all = (*self.page_states).clone();
                    all.retain(|(n, ..)| n.as_str() != name.as_str());
                    all.push((Sym::from(name.as_str()), e.clone(), self.cur_file.clone()));
                    self.page_states = Arc::new(all);
                    define(env, name, crate::value::page_state_marker());
                    return Ok(Value::Nil);
                }
                self.last_live = None;
                // A component placed in the page (the only island rendering) defers
                // `defer(...)`: null now, worked out after the page. Its second
                // render takes the other states as they were (src/defer.rs; branch defer).
                let top = self.islands.len() == 1;
                let given = self.state_preset.as_ref().filter(|_| top).and_then(|m| m.get(name.as_str()).cloned());
                let again = || self.state_again.as_ref().filter(|(d, _)| *d == self.islands.len()).and_then(|(_, m)| m.get(name.as_str()).cloned());
                let v = match given.or_else(again) {
                    Some(v) => v,
                    None if top && self.state_preset.is_none() && defer_call(e, env) => {
                        self.island_defers.push(name.clone());
                        Value::Nil
                    }
                    None => match self.eval(e, env)? {
                        // A server fn's redirect: the error value the page's call is given
                        // (FEEDBACK88.md, Q-1381; branch feedback86-89).
                        Value::Response(r) if crate::server::redirects(&r) => {
                            crate::server::redirect_in_state(&crate::server::said_of(&self.base_dir, &self.base), name, self.rendering.as_ref().map_or("?", |d| &*d.name), &r)
                        }
                        v => v,
                    },
                };
                let live = self.last_live.take();
                if let Some((state, subs)) = self.islands.last_mut() {
                    let (at, _) = state.insert_full(name.into(), v.clone());
                    if let Some(l) = live {
                        subs.insert(name.into(), l);
                    }
                    self.island_scopes.push((at, env.clone(), None));
                }
                define(env, name, v);
                Ok(Value::Nil)
            }
        }
    }

    /// A browser library's `use` (`run_stmt`). Out of line, as `run_use` is: inlined, a call of
    /// the table's `insert` it makes, once inlined and once not as other code moved, gave every
    /// statement's frame 3 instructions more, a loop of `t += x` 0.8% (FEEDBACK52.md, Q-947
    /// review 9; branch feedback52).
    #[cold]
    #[inline(never)]
    fn use_script(&mut self, path: &str, names: &[(String, String)], line: &u32, options: &LibOptions, env: &Env) -> Result<Value, Ctrl> {
        // A script from another host, as it was confirmed for this file: left out of the pages
        // when it was not, loaded with its integrity hash when it was confirmed with one
        // (FEEDBACK83.md, Q-1300 and Q-1304; branch feedback82-85).
        let (refused, integrity) = if crate::ast::is_address(path) { crate::confirm::script(self.cur_file.as_deref(), path) } else { (false, None) };
        for (global, name) in names {
            // A module's exports go by the program's name for them, in the
            // runtime (branch library-hints).
            let (page_name, export) = if options.module { (name.clone(), Some(global.clone())) } else { (global.clone(), None) };
            // One name from two scripts: refused, as `check` refuses it, where the last
            // was every file's (FEEDBACK55.md, Q-808; branch feedback55).
            if let Some(l) = self.js_libs.get(name).filter(|l| l.src != *path || l.global != page_name || l.export != export) {
                return fail(*line, format!("`{}` is taken from {} already, and here from {}: a page has one `{}`, so take one of them under another name (`use {} as ...`)", name, l.src, path, name, global));
            }
            self.page_names = true;
            let libs = Arc::make_mut(&mut self.js_libs);
            let order = libs.get(name).map_or(libs.len(), |l| l.order);
            libs.insert(name.clone(), crate::client::JsLib { global: page_name, src: path.to_string(), order, hint: options.hint, export, refused, integrity: integrity.clone() });
            define(env, name, Value::Builtin(&("__jslib", crate::builtins::js_lib)));
        }
        Ok(Value::Nil)
    }

    /// `use`: a file's statements run, or a Rust file built and its functions defined, once
    /// (see `run_stmt`).
    #[cold]
    #[inline(never)]
    fn run_use(&mut self, path: &str, names: &Option<Vec<(String, String)>>, line: &u32, options: &LibOptions) -> Result<Value, Ctrl> {
        let src_dir = self.src_dir().to_path_buf();
        let from = self.cur_file.as_deref().map_or_else(|| src_dir.join("main.qwe"), PathBuf::from);
        // A path without its extension that two files could be: said, not one taken
        // (FEEDBACK55.md, Q-819; branch feedback55).
        if options.implied {
            let could = crate::modules::implied_files(&src_dir, &from, path);
            if could.len() > 1 {
                return fail(*line, crate::modules::two_files(&could));
            }
        }
        let written = path;
        let path = &crate::modules::resolve_use(&src_dir, &from, path, options.implied);
        let full = src_dir.join(path);
        // A file not there, of any kind, as `check` says it (FEEDBACK108.md, Q-1619; branch
        // feedback107-109).
        if let Err(e) = std::fs::metadata(&full) {
            // A package: whether quillo.lock lists it, and how to fetch it, as `check` says it
            // (FEEDBACK108.md, Q-1680; branch feedback107-109).
            if crate::packages::is_qwep(path) {
                return fail(*line, crate::packages::qwep_missing(&src_dir, path));
            }
            return fail(*line, crate::modules::unread_use(&src_dir, path, options.implied, &e, None, names.as_deref(), (written, &from)));
        }
        let key = full.canonicalize().unwrap_or_else(|_| full.clone());
        self.note_link(&full);
        // The file's names for a Rust file's functions, its own (FEEDBACK55.md, Q-816;
        // branch feedback55).
        let links = self.links.clone();
        let renames = if crate::native::is_rust(path) { links.rust_names(&crate::modules::key(&from)) } else { None };
        // A `.qwer` file's names are defined for each `use` that takes some, or that
        // calls them its own way, or the first that takes them all, after one that took
        // some (its library is built and opened once); anything else runs once. A file
        // taken whole after another took names of it had none (Q-816).
        let first = Arc::make_mut(&mut self.loaded).insert(key.clone());
        if crate::native::is_rust(path) {
            if names.is_none() && renames.is_none() && !Arc::make_mut(&mut self.rust_whole).insert(key.clone()) {
                return Ok(Value::Nil);
            }
        } else if !first {
            return Ok(Value::Nil);
        }
        // By identity too (FEEDBACK55.md, Q-701; branch feedback55).
        crate::builtins::protect(&key, crate::builtins::OWN_SOURCE);
        // Paid `.qwep` package: verified and unlocked inside `quillo-vault`.
        if crate::packages::is_qwep(&path) {
            return crate::packages::use_qwep(self, &full, names.as_deref(), renames, *line).map(|_| Value::Nil);
        }
        // Rust: built, loaded, and its functions defined (see `native`).
        if crate::native::is_rust(&path) {
            let fname = full.display().to_string();
            return match crate::native::use_file(self, &full, names.as_deref(), renames, *line) {
                Err(Ctrl::Error(e)) => Err(Ctrl::Error(Box::new(e.in_file(&fname)))),
                other => other.map(|_| Value::Nil),
            };
        }
        // Said as `check` says it, with the path as written from the program's folder
        // (FEEDBACK108.md, Q-1619; branch feedback107-109).
        let src = crate::error::read_source(&full).map_err(|e| QuilloError::new(crate::modules::unread_use(&src_dir, path, options.implied, &e, None, names.as_deref(), (written, &from)), *line))?;
        let fname = full.display().to_string();
        let abs = source_path(&full);
        self.uses_atomic |= src.contains(".atomic");
        let links = self.links.clone();
        let stmts = parse_cached(self.parse_owner(), &src, abs.clone(), &fname, links.renames(&key), links.tables(&key))?;
        self.page_names = self.page_names || crate::check::names_browser_root(&stmts);
        Arc::make_mut(&mut self.program).push(stmts.clone());
        if let Some(f) = &abs {
            Arc::make_mut(&mut self.program_files).insert(Arc::as_ptr(&stmts) as usize, f.clone());
        }
        let g = self.globals.clone();
        let debugging = crate::debug::on();
        if debugging {
            crate::debug::enter(self, path, abs, 1);
        }
        let mut r = Ok(Value::Nil);
        // Its statements are in its file: a `use ./x.qwe` in it counts from there
        // (FEEDBACK25.md, Q-325; branch feedback27-35-fixes).
        let was_file = self.cur_file.replace(Arc::from(fname.as_str()));
        for s in stmts.iter() {
            // A used file's statements give nothing to anyone.
            let ran = match s {
                Stmt::Expr(node @ Expr::For(pat, iter, body, line)) if !crate::debug::on() => self.eval_for(node, pat, iter, body, &g, *line, false),
                s => self.exec_stmt(s, &g),
            };
            match ran {
                Ok(_) => {}
                // An error is the program's failure from a used file too, and
                // the file it came from says so (FEEDBACK29.md, Q-350; branch
                // feedback29-fixes).
                Err(Ctrl::Return(Value::Err(e, _, at))) => {
                    let text = crate::value::told(|| e.display());
                    r = Err(Ctrl::Error(Box::new(QuilloError::new(at.before(&text), 0).in_file(&fname))));
                    break;
                }
                // `return` at a file's top level leaves that file, not the one
                // that used it (FEEDBACK16.md, Q-109; branch feedback20-fixes).
                Err(Ctrl::Return(_)) => break,
                Err(e) => {
                    r = Err(match e {
                        Ctrl::Error(e) => Ctrl::Error(Box::new(e.in_file(&fname))),
                        other => other,
                    });
                    break;
                }
            }
        }
        self.cur_file = was_file;
        if debugging {
            crate::debug::leave(self);
        }
        r
    }

    /// `name = e`, `+=` and `-=`: out of `run_stmt`, whose frame every statement pays for and
    /// deeply nested code stacks (FEEDBACK29.md; branch feedback29-fixes).
    #[inline(never)]
    fn exec_assign(&mut self, name: &Sym, op: &AssignOp, e: &Expr, line: &u32, env: &Env, given: Option<Value>) -> Result<Value, Ctrl> {
        if self.writes_noted() && lookup_global(env, name).map_or(false, |(_, global)| global) {
            self.no_writes(&format!("assigning `{}`", name), *line)?;
        }
        let name = *name;
        let v = match op {
            AssignOp::Set => {
                // `x = x + e` as `x += e`: a number in place, a list or text grown where
                // it is. `e` first, as `+=` has it, when that cannot change `x`.
                let grown = match e {
                    Expr::Binary(bop @ (BinOp::Add | BinOp::Sub), a, b, _) if self.fuel == u64::MAX && matches!(&**a, Expr::Ident(n, _) if *n == name) => {
                        let sub = *bop == BinOp::Sub;
                        let list_or_text = !sub && crate::value::growable(env, name);
                        if list_or_text || quiet(b) {
                            let more = self.eval(b, env)?;
                            if crate::value::bump_local(env, name, &more, sub) {
                                return Ok(Value::Nil);
                            }
                            if list_or_text {
                                match self.grown(name, more, env, *line)? {
                                    Some(v) => Some(v),
                                    None => return Ok(Value::Nil),
                                }
                            } else {
                                let old = lookup(env, name).ok_or_else(|| undefined(&name, *line))?;
                                Some(binop(*bop, old, more, *line)?)
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                match grown {
                    Some(v) => v,
                    None => match self.in_place_call(Some(name), e, env)? {
                        Some(_) if std::mem::take(&mut self.stored) => return Ok(Value::Nil),
                        Some(v) => v,
                        None => self.eval(e, env)?,
                    },
                }
            }
            AssignOp::Add | AssignOp::Sub => {
                // `run_stmt` may have worked it out already.
                let rhs = match given {
                    Some(v) => v,
                    None => self.eval(e, env)?,
                };
                let sub = matches!(op, AssignOp::Sub);
                if crate::value::bump_local(env, name, &rhs, sub) {
                    return Ok(Value::Nil);
                }
                if !sub && self.fuel == u64::MAX && crate::value::growable(env, name) {
                    match self.grown(name, rhs, env, *line)? {
                        Some(v) => v,
                        None => return Ok(Value::Nil),
                    }
                } else {
                    let old = lookup(env, name).ok_or_else(|| undefined(&name, *line))?;
                    // A script's limit on what it makes holds here as for `+`: `a += a`
                    // went past it, as far as memory goes (FEEDBACK29.md; branch
                    // feedback29-fixes).
                    let op = if sub { BinOp::Sub } else { BinOp::Add };
                    if self.fuel != u64::MAX {
                        self.script_binop(op, old, rhs, *line)?
                    } else {
                        binop(op, old, rhs, *line)?
                    }
                }
            }
        };
        // A local has nothing following it, and nor has a global while the program
        // loads: a statement should not cost five looks at the same name
        // (FEEDBACK29.md; branch feedback29-fixes).
        let v = match crate::value::assign_local(env, name, v) {
            Ok(()) => return Ok(Value::Nil),
            Err(v) => v,
        };
        if crate::value::loading() && assign(env, name, v.clone()) {
            return Ok(Value::Nil);
        }
        // A page's state holds no function under a quillo.confirmed, set later as at its start
        // (`PAGE_STATE_FN`; FEEDBACK83.md, Q-1300; branch feedback82-85).
        if crate::confirm::held() && holds_function(&v) && self.page_states.iter().any(|(n, ..)| n.as_str() == name.as_str()) {
            return fail(*line, format!("`{}` is the page's state, and {}", name, PAGE_STATE_FN));
        }
        let function = matches!(v, Value::Func(_)) || matches!(lookup(env, name), Some(Value::Func(_)));
        // Which fields of a global map changed, for what follows
        // one field (FEEDBACK12.md, Q-084; branch open-fixes).
        let followed = self.shared.field_reads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(name.as_str());
        let fields = match lookup_global(env, name) {
            Some((old, true)) if followed => changed_fields(&old, &v),
            _ => Vec::new(),
        };
        match assign_global(env, name, v) {
            None if lookup(env, name).is_some_and(|v| crate::value::is_page_state(&v)) => Err(no_page(name.as_str(), *line)),
            None => fail(
                *line,
                format!("cannot assign to `{}`: it was never declared (use `let {} = …`)", name, name),
            ),
            Some(global) => {
                if global {
                    // A change a tool's question must come before (FEEDBACK56.md, Part E; branch
                    // feedback56).
                    if self.asking.is_some() {
                        crate::mcp::assigned(self, name.as_str());
                    }
                    let mut topics = vec![format!("var:{}", name)];
                    topics.extend(fields.into_iter().map(|k| format!("var:{}.{}", name, k)));
                    self.publish(topics);
                    // Cached renders do not record the functions
                    // they called, so a new one starts afresh.
                    if function {
                        if let Some(c) = &self.view_cache {
                            c.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
                        }
                    }
                }
                Ok(Value::Nil)
            }
        }
    }

    /// Evaluates an expression. Only the cheap cases are handled inline; the
    /// rest live in separate functions so that each nested call uses little
    /// stack (deep recursion in Quillo is deep recursion here).
    pub fn eval(&mut self, e: &Expr, env: &Env) -> Result<Value, Ctrl> {
        match e {
            Expr::Lit(l) => Ok(lit_value(l)),
            Expr::Ident(n, line) => {
                if self.reads.is_some() || !self.tracks.is_empty() {
                    self.note_global_read(env, n);
                }
                // The miss out of line: in line, the page state's check made every `eval` frame
                // 16 bytes larger, and a 3,000-deep walk ran out of stack on Linux (CI run
                // 43733282629, feedback52_jit).
                match lookup(env, *n) {
                    // What is named most, a value that is no map, function or builtin, in one look
                    // at its kind, as in 0.8.10: asked `carries_any` and then `is_page_state`
                    // first, each name cost 3 instructions more, 6 a round of `for x in xs { t +=
                    // x }` (bench/vs-python's `sum by loop` +1%) (the release benchmark of 0.8.11;
                    // FEEDBACK83.md, Q-1300; branch feedback82-85).
                    Some(v) if matches!(v, Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Str(_) | Value::List(_)) => Ok(v),
                    // A builtin or a module named as a value where a `quillo.confirmed` holds the
                    // run: held to this file when it is called, wherever that is (`named_here`;
                    // FEEDBACK83.md, Q-1300, found by the coverage tests; branch feedback82-85). A
                    // call by its name does not come here (`eval_called`).
                    Some(ref v) if carries_any(v) => self.named_ident(v, n, *line),
                    Some(v) if !crate::value::is_page_state(&v) => Ok(v),
                    found => self.missing_name(n, *line, found.is_some()),
                }
            }
            // As in JavaScript: the operand that decided the result.
            Expr::Binary(BinOp::And, a, b, _) => {
                let x = self.eval(a, env)?;
                if !x.truthy() {
                    return Ok(x);
                }
                self.eval(b, env)
            }
            Expr::Binary(BinOp::Or, a, b, _) => {
                let x = self.eval(a, env)?;
                if x.truthy() {
                    return Ok(x);
                }
                self.eval(b, env)
            }
            Expr::Binary(op, a, b, line) => {
                let x = self.eval(a, env)?;
                let y = self.eval(b, env)?;
                if let (Value::Int(p), Value::Int(q)) = (&x, &y) {
                    if let Some(v) = int_op(*op, *p, *q) {
                        // Ints have nothing to let go of.
                        std::mem::forget((x, y));
                        return Ok(v);
                    }
                }
                if self.fuel != u64::MAX {
                    return self.script_binop(*op, x, y, *line);
                }
                binop(*op, x, y, *line)
            }
            Expr::Coalesce(a, b) => {
                // What the left side could not work out is a value to guard against
                // too: bad input stops a decimal's `/`, `date.of` or a pattern, and
                // there is no `try` (FEEDBACK25.md, Q-318; branch feedback26-fixes).
                // Nor any error once a tool's call stopped at a question or refused one: what
                // follows the `??` would act on a yes nobody gave (FEEDBACK56.md, Part E, found in
                // review; branch feedback56).
                let v = match self.eval(a, env) {
                    // Nor `--max-memory`'s, told by its kind (FEEDBACK71.md, Q-977; branch security).
                    Err(Ctrl::Error(e)) if guardable(&e.msg) && !e.memory_stop && !self.asking.as_ref().is_some_and(|a| a.stopped()) => Value::Nil,
                    other => other?,
                };
                if matches!(v, Value::Nil | Value::Err(..)) {
                    self.eval(b, env)
                } else {
                    Ok(v)
                }
            }
            Expr::Pipe(lhs, rhs, line) => self.eval_pipe(lhs, rhs, env, *line),
            // `__css_value(v)`, which the parser puts around a style template's values: worked out
            // here, with no call made, as each costs a call's ~750 instructions (FEEDBACK79.md,
            // Q-1250, third review's speed check; branch feedback72-81).
            Expr::Call(callee, args, line) if args.len() == 1 && css_value_call(callee) => {
                let v = self.eval(&args[0], env)?;
                crate::builtins::css_value_of(v, *line)
            }
            Expr::Call(callee, args, line) => self.eval_call(callee, args, None, env, *line),
            Expr::Field(obj, name, line) => {
                // A local map's field, without a copy of the map.
                if let Expr::Ident(var, _) = &**obj {
                    let found = with_local(env, var, |v| match v {
                        // In order up to 8 fields, the map's own look-up (FEEDBACK109.md, Q-1705;
                        // branch feedback107-109).
                        Value::Map(m) => m.get(name.as_str()).cloned(),
                        _ => None,
                    });
                    if let Some(Some(x)) = found {
                        return Ok(x);
                    }
                }
                // A field of a global map, read by a live loader or a cached
                // view: what it follows is that field (`var:world.scores`),
                // not every write to the map (FEEDBACK12.md, Q-084; branch
                // open-fixes). A name the map lacks may be a method
                // (`world.len`), which reads all of it.
                if let Expr::Ident(var, _) = &**obj {
                    if self.reads.is_some() || !self.tracks.is_empty() {
                        if let Some(r) = self.global_field_read(var, name, env, *line) {
                            return r;
                        }
                    }
                    // Under a quillo.confirmed, a module's member alone is held (`field_of_name`).
                    if crate::confirm::held() {
                        return self.field_of_name(obj, name, env, *line);
                    }
                }
                let v = self.eval(obj, env)?;
                self.get_field(v, name, env, *line)
            }
            Expr::Try(x) => {
                let v = self.eval(x, env)?;
                if let Value::Err(..) = v {
                    // In a test, which `?` gave up last: a test it ends names its own line
                    // (`run_test_case`; FEEDBACK126.md, Q-2051; branch feedback123-130).
                    if self.in_test {
                        note_test_try(x);
                    }
                    Err(Ctrl::Return(v))
                } else {
                    Ok(v)
                }
            }
            Expr::If(c, a, b) => {
                if self.eval(c, env)?.truthy() {
                    self.eval(a, env)
                } else if let Some(b) = b {
                    self.eval(b, env)
                } else {
                    Ok(Value::Nil)
                }
            }
            Expr::Block(stmts) => self.eval_block(stmts, env, true),
            Expr::Lambda(def) => Ok(Value::Func(Arc::new(Closure { def: def.clone(), env: env.clone() }))),
            Expr::Template(parts) => self.eval_template(parts, env),
            Expr::List(items) => self.eval_list(items, env),
            Expr::Map(entries) => self.eval_map(entries, env),
            Expr::Unary(op, x, line) => self.eval_unary(*op, x, env, *line),
            Expr::Index(obj, idx, line) => self.eval_index(obj, idx, env, *line),
            Expr::Match(subj, arms, line) => self.eval_match(subj, arms, env, *line),
            Expr::For(pat, iter, body, line) => self.eval_for(e, pat, iter, body, env, *line, true),
            // Apart, so that ending its scope on the way out costs `eval` nothing (FEEDBACK65.md,
            // Q-941; branch feedback65).
            Expr::While(cond, body, line) => self.eval_while(e, cond, body, env, *line),
            Expr::Reply(status, body, line) => self.eval_reply(status, body.as_deref(), env, *line),
            Expr::Html(el, _) => self.eval_html(el, env),
        }
    }

    /// `var.name` of a global map, read by a live loader or a cached view: what it follows is that
    /// field. Out of `eval`, whose frame every expression takes (FEEDBACK109.md, Q-1701; branch
    /// feedback107-109). None where `var` is no such map, or lacks `name`.
    #[inline(never)]
    fn global_field_read(&mut self, var: &Sym, name: &str, env: &Env, line: u32) -> Option<Result<Value, Ctrl>> {
        let Some((Value::Map(m), true)) = lookup_global(env, var) else { return None };
        if !m.contains_key(name) || is_module_map(&m) {
            return None;
        }
        {
            let mut f = self.shared.field_reads.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !f.contains(var.as_str()) {
                f.insert(var.to_string());
            }
        }
        self.watch(format!("var:{}.{}", var, name));
        Some(self.get_field(Value::Map(m), name, env, line))
    }

    /// `while`.
    #[inline(never)]
    fn eval_while(&mut self, e: &Expr, cond: &Expr, body: &Expr, env: &Env, line: u32) -> Result<Value, Ctrl> {
        // A body that declares has one scope for all its rounds, unless one of them
        // leaves something holding it, as a `for` has.
        let stmts = match body {
            Expr::Block(stmts) if !stmts.iter().all(|s| matches!(s, Stmt::Expr(_) | Stmt::Assign(..) | Stmt::Return(..))) => Some(stmts),
            _ => None,
        };
        let mut scope: Option<Env> = None;
        // A round's lambda held from outside: the later rounds are not looked at (FEEDBACK65.md,
        // Q-941 review 2; branch feedback65).
        let mut outside = false;
        let mut rounds = 0u64;
        loop {
            // A long loop goes on in machine code from here (src/jitloop.rs).
            #[cfg(feature = "jit")]
            if rounds == crate::jitloop::WARM && self.loops_compile() {
                if let Some(s) = scope.take() {
                    Scope::done(s);
                }
                match crate::jitloop::run(self, e, env, None) {
                    Some(crate::jitloop::Ran::Done) => break,
                    Some(crate::jitloop::Ran::Failed(err)) => return Err(err),
                    Some(crate::jitloop::Ran::Resume(_)) | None => {}
                }
            }
            rounds += 1;
            // Left by an error or `return`, its scope is ended first (FEEDBACK65.md,
            // Q-941; branch feedback65).
            match self.eval(cond, env) {
                Ok(c) if c.truthy() => {}
                Ok(_) => break,
                Err(x) => return Err(ended(scope, x)),
            }
            if let Err(x) = self.within_limit(line) {
                return Err(ended(scope, x));
            }
            if self.fuel != u64::MAX {
                if let Err(x) = self.burn(line) {
                    return Err(ended(scope, x));
                }
            }
            match stmts {
                Some(stmts) => {
                    if !scope.as_mut().map_or(false, |s| Scope::reuse_step(s, &mut outside)) {
                        scope = Some(Scope::child(env));
                    }
                    if let Err(x) = self.block_in(stmts, scope.as_ref().expect("set above"), false) {
                        return Err(ended(scope, x));
                    }
                }
                None => {
                    self.eval_unused(body, env)?;
                }
            }
        }
        if let Some(s) = scope {
            Scope::done(s);
        }
        Ok(Value::Nil)
    }

    #[inline(never)]
    fn eval_pipe(&mut self, lhs: &Expr, rhs: &Expr, env: &Env, line: u32) -> Result<Value, Ctrl> {
        // `a / b | floor` of two ints, in ints, as `floor(a / b)` is, however the function is
        // reached (`m.floor`, `[floor][0]`, `floor()`): the quotient goes on as the float it is,
        // and `floor` given that float alone, here, makes it from the ints (FEEDBACK55.md,
        // Q-788; found in review).
        let discard = std::mem::take(&mut self.exec_discard);
        // A pipe from a range: its bounds worked out once, its list not made where `map`,
        // `filter` or `sum` reads it (FEEDBACK109.md, Q-1709; branch feedback107-109). Its source
        // looked at here, `range_pipe` called only for a range.
        let mut src = lhs;
        while let Expr::Pipe(a, _, _) = src {
            src = a;
        }
        if range_source(src) {
            if let Some(r) = self.range_pipe(src, lhs, rhs, env, line, discard) {
                return r;
            }
        }
        let v = match lhs {
            Expr::Binary(BinOp::Div, a, b, at) => {
                let x = self.eval(a, env)?;
                let y = self.eval(b, env)?;
                let ints = match (&x, &y) {
                    (Value::Int(p), Value::Int(q)) if *q != 0 && p.checked_rem(*q) != Some(0) => Some((*p, *q)),
                    _ => None,
                };
                let v = if self.fuel != u64::MAX { self.script_binop(BinOp::Div, x, y, *at)? } else { binop(BinOp::Div, x, y, *at)? };
                // Boxed: the interpreter carries a pointer's room for it, not its own (a call does
                // not notice either).
                let pending = match (ints, &v) {
                    (Some((p, q)), Value::Float(f)) => Some(Box::new(ExactDiv { bits: f.to_bits(), a: p, b: q, line: *at })),
                    _ => None,
                };
                self.exec_discard = discard;
                return self.pipe_into(v, rhs, env, line, pending);
            }
            _ => self.eval(lhs, env)?,
        };
        self.exec_discard = discard;
        self.pipe_into(v, rhs, env, line, None)
    }

    /// `v | rhs`. `pending`, a quotient of two ints `v` is, goes to the call the pipe makes with
    /// `v` alone, and to no other.
    fn pipe_into(&mut self, v: Value, rhs: &Expr, env: &Env, line: u32, pending: Option<Box<ExactDiv>>) -> Result<Value, Ctrl> {
        match rhs {
            Expr::Call(callee, args, l) => {
                if args.is_empty() {
                    self.pipe_div = pending;
                }
                let r = self.eval_call(callee, args, Some(v), env, *l);
                self.pipe_div = None;
                r
            }
            // `sql | analytics.one`: on that connection.
            Expr::Field(obj, name, l) => {
                let discard = std::mem::take(&mut self.exec_discard);
                // `x | read_file.curry` hands `read_file` on, to `curry` (`get_field`).
                let recv = if let Expr::Ident(..) = &**obj { self.eval_receiver(obj, name, env)? } else { self.eval(obj, env)? };
                let mut db_on = if let Value::Map(m) = &recv {
                    crate::db::conn_of_method(m, m.get(name.as_str()))
                } else {
                    None
                };
                let mut f = Some(self.get_field(recv, name, env, *l)?);
                // A connection's own function, piped to on it: itself (FEEDBACK109.md, Q-1710;
                // branch feedback107-109).
                if db_on.is_some() {
                    crate::db::direct_member(&mut f, &mut db_on);
                }
                let f = f.unwrap_or(Value::Nil);
                self.db_on = db_on;
                self.exact_div = pending;
                self.piped_site(rhs);
                self.exec_discard = discard && matches!(f, Value::Builtin(&("db.exec", _)));
                let r = self.call_or(&f, vec![v], line, |f, piped| piped_into_no_function(&piped[0], rhs, f));
                self.exec_discard = false;
                if db_on.is_some() {
                    self.db_on = None;
                }
                r
            }
            other => {
                let discard = std::mem::take(&mut self.exec_discard);
                let f = self.eval_called(other, env)?;
                self.exact_div = pending;
                self.piped_site(rhs);
                self.exec_discard = discard && matches!(f, Value::Builtin(&("db.exec", _)));
                let r = self.call_or(&f, vec![v], line, |f, piped| piped_into_no_function(&piped[0], rhs, f));
                self.exec_discard = false;
                r
            }
        }
    }

    /// `x | confirm`: where a tool's question is, this pipe's right side, as a call's is its
    /// callee (`eval_call`; FEEDBACK56.md, Part E, second review; branch feedback56).
    #[inline]
    fn piped_site(&mut self, rhs: &Expr) {
        if let Some(a) = self.asking.as_mut() {
            a.site = rhs as *const Expr as usize;
        }
    }

    /// A block, and its value if `keep`. One frame for each block nested, as deeply nested
    /// source is run on the stack `stack::for_nesting` makes room for.
    #[inline(never)]
    fn eval_block(&mut self, stmts: &[Stmt], env: &Env, keep: bool) -> Result<Value, Ctrl> {
        // One statement that declares nothing, as `if c { t += 1 }` has: that statement.
        if let ([s @ (Stmt::Expr(_) | Stmt::Assign(..))], false) = (stmts, crate::debug::on()) {
            return match s {
                Stmt::Expr(e) if keep => self.eval(e, env),
                Stmt::Expr(e) => self.eval_unused(e, env),
                s => self.run_stmt(s, env),
            };
        }
        // A block that declares nothing (including `let _ = ...`) runs in the scope around it: the
        // same names mean the same, with no scope to make (a loop's body).
        if stmts.iter().all(|s| matches!(s, Stmt::Expr(_) | Stmt::Assign(..) | Stmt::Return(..) | Stmt::Let(crate::ast::Pattern::Wild, _, _))) {
            return self.block_in(stmts, env, keep);
        }
        let scope = Scope::child(env);
        // Ended however it is left, by `return` or an error too: a function's body ends so, and a
        // lambda kept in it held it for ever (FEEDBACK65.md, Q-941; branch feedback65).
        let last = match self.block_in(stmts, &scope, keep) {
            Ok(v) => v,
            Err(x) => return Err(ended(Some(scope), x)),
        };
        Scope::done(scope);
        Ok(last)
    }

    /// `e` for what it does, its value not used: a loop in it, in an `if`'s branch or a
    /// block, makes no list of what each round gave, and so may go to machine code
    /// (FEEDBACK29.md; branch feedback29-fixes).
    fn eval_unused(&mut self, e: &Expr, env: &Env) -> Result<Value, Ctrl> {
        match e {
            Expr::For(pat, iter, body, line) => self.eval_for(e, pat, iter, body, env, *line, false),
            Expr::If(c, a, b) => {
                if self.eval(c, env)?.truthy() {
                    self.eval_unused(a, env)?;
                } else if let Some(b) = b {
                    self.eval_unused(b, env)?;
                }
                Ok(Value::Nil)
            }
            Expr::Block(stmts) => self.eval_block(stmts, env, false),
            e => {
                let prev = self.exec_discard;
                self.exec_discard = matches!(e, Expr::Call(..) | Expr::Pipe(..));
                let v = self.eval(e, env);
                self.exec_discard = prev;
                let v = v?;
                if let Value::Err(err, ..) = &v {
                    // A `db.open` that failed as the program starts, its error taken by nothing
                    // (alone on a line, or given back by a function called so): the program
                    // stops, where it ran on a database in memory, answered writes, and lost
                    // them at the next start (FEEDBACK49.md, Q-602; branch main). Taken (`let r
                    // = ...`, `| is_err`, `??`), it is a value, as before.
                    if crate::value::loading() && crate::db::open_failed(err) {
                        let why = crate::value::told(|| err.display());
                        return Err(Ctrl::Error(Box::new(QuilloError::new(
                            format!("db.open: {}: the program's database cannot be opened, so the program does not start (take the error, `let r = db.open(...)`, to go on without it)", why.trim_start_matches("db: ")),
                            crate::debug::expr_line(e),
                        ))));
                    }
                    self.dropped_error(&v, crate::debug::expr_line(e));
                }
                Ok(v)
            }
        }
    }

    /// An error a statement gave and no one took: inside a transaction, it rolls that back and
    /// is its value; anywhere else it goes to the log, with its place and the request, so a
    /// failed write is not silent (FEEDBACK27.md, Q-332; branch feedback27-35-fixes). `let _ =`
    /// takes a value, so it is the way to say an error is not wanted.
    #[cold]
    #[inline(never)]
    fn dropped_error(&mut self, v: &Value, line: u32) {
        if self.catching_drops > 0 {
            if self.dropped.is_none() {
                self.dropped = Some(v.clone());
            }
            return;
        }
        if let Value::Err(e, _, at) = v {
            let text = crate::value::told(|| e.display());
            let here = Place::new(self.cur_file.as_ref(), line);
            let made = if at.to_string().is_empty() || at.to_string() == here.to_string() { String::new() } else { format!(", made at {}", at) };
            crate::httpd::error_line(&here.before(&format!("an error no statement took{}: {} (pass it on with `?`, give a value with `??`, or take it with `let _ =`)", made, text)));
        }
    }

    /// An error value shown in markup, which shows nothing (`render_value`): said in the log as an
    /// error no statement took, once a render, with where it is shown and the component around it
    /// (FEEDBACK81.md, Q-1272; branch feedback72-81).
    #[cold]
    #[inline(never)]
    fn error_shown(&mut self, v: &Value, line: u32) {
        if std::mem::replace(&mut self.err_shown, true) {
            return;
        }
        let Some(Value::Err(e, _, at)) = first_err(v) else { return };
        let text = crate::value::told(|| e.display());
        let here = Place::new(self.cur_file.as_ref(), line);
        let made = if at.to_string().is_empty() || at.to_string() == here.to_string() { String::new() } else { format!(", made at {}", at) };
        let inside = self.rendering.as_ref().map_or(String::new(), |d| format!(" in <{}>", d.name));
        crate::httpd::error_line(&here.before(&format!(
            "an error no statement took{}, shown{} as nothing: {} (give a value for it with `??`, or show something else with `is_err` or `match`)",
            made, inside, text
        )));
    }

    #[inline]
    /// The statements of a block in `scope`, and the last one's value, if `keep`: a loop's
    /// body has none that is used, unless its loop's list is (FEEDBACK29.md, Q-356; branch
    /// feedback29-fixes).
    fn block_in(&mut self, stmts: &[Stmt], scope: &Env, keep: bool) -> Result<Value, Ctrl> {
        let mut last = Value::Nil;
        let n = stmts.len();
        for (i, s) in stmts.iter().enumerate() {
            last = match s {
                // What nobody takes the value of: a loop in it makes no list.
                Stmt::Expr(e) if (i + 1 < n || !keep) && !crate::debug::on() => self.eval_unused(e, scope)?,
                // The block's value, with no statement's frame between: a block in a block
                // nests one frame deeper, not three.
                Stmt::Expr(e) if !crate::debug::on() => self.eval(e, scope)?,
                s => self.exec_stmt(s, scope)?,
            };
        }
        Ok(last)
    }

    #[inline(never)]
    fn eval_template(&mut self, parts: &[TPart], env: &Env) -> Result<Value, Ctrl> {
        // Short templates without `--max-memory` limits format on the stack so `Value::str` makes
        // one `Arc<str>` allocation instead of allocating and freeing a `String` first.
        if !self.printing && self.fuel == u64::MAX && parts.len() <= 4 && crate::httpd::most_bytes() >= 96 {
            let mut buf = [0u8; 96];
            let mut len = 0usize;
            let mut fast = true;
            for p in parts {
                match p {
                    TPart::Lit(t) => {
                        let b = t.as_bytes();
                        if len + b.len() <= buf.len() {
                            buf[len..len + b.len()].copy_from_slice(b);
                            len += b.len();
                        } else {
                            fast = false;
                            break;
                        }
                    }
                    TPart::Expr(x) => {
                        if parts.len() > 2 || !matches!(x, Expr::Ident(..) | Expr::Lit(..)) {
                            fast = false;
                            break;
                        }
                        match self.eval(x, env)? {
                            Value::Int(n) => {
                                let mut nbuf = [0u8; 21];
                                let mut i = nbuf.len();
                                let mut m = n.unsigned_abs();
                                loop {
                                    i -= 1;
                                    nbuf[i] = b'0' + (m % 10) as u8;
                                    m /= 10;
                                    if m == 0 {
                                        break;
                                    }
                                }
                                if n < 0 {
                                    i -= 1;
                                    nbuf[i] = b'-';
                                }
                                let s = &nbuf[i..];
                                if len + s.len() <= buf.len() {
                                    buf[len..len + s.len()].copy_from_slice(s);
                                    len += s.len();
                                } else {
                                    fast = false;
                                    break;
                                }
                            }
                            Value::Str(t) | Value::Css(t) => {
                                let b = t.as_bytes();
                                if len + b.len() <= buf.len() {
                                    buf[len..len + b.len()].copy_from_slice(b);
                                    len += b.len();
                                } else {
                                    fast = false;
                                    break;
                                }
                            }
                            _ => {
                                fast = false;
                                break;
                            }
                        }
                    }
                }
            }
            if fast {
                // SAFETY: all slices pushed are valid UTF-8 (`&str` literals, `Str`/`Css`, ASCII digits).
                let s = unsafe { std::str::from_utf8_unchecked(&buf[..len]) };
                return Ok(Value::str(s));
            }
        }
        let mut s = Held::new();
        self.template_into(parts, env, &mut s)?;
        // Stopped, `template_into` said so: none is left.
        let s = s.into_text().map_err(|o| o.at(0))?;
        self.script_made(Value::str(s), 0)
    }

    #[inline(never)]
    fn eval_list(&mut self, items: &[Expr], env: &Env) -> Result<Value, Ctrl> {
        let mut v = Vec::with_capacity(items.len());
        for i in items {
            v.push(self.eval(i, env)?);
        }
        self.script_made(Value::list(v), 0)
    }

    #[inline(never)]
    fn eval_map(&mut self, entries: &crate::ast::Fields, env: &Env) -> Result<Value, Ctrl> {
        // One of three fields or more shares its keys with the others it makes (FEEDBACK140.md,
        // Q-1706; branch shared-keys).
        if let Some(keys) = entries.keys() {
            return self.eval_row(keys, entries, env);
        }
        // At its size: grown from none, a row of 4 fields kept room for 7, 192 bytes more
        // (FEEDBACK109.md, Q-1704; branch feedback107-109).
        let mut m = Map::with_capacity(entries.len());
        for (k, x) in entries {
            let v = self.eval(x, env)?;
            m.insert(k.into(), v);
        }
        self.script_made(Value::map(m), 0)
    }

    /// `eval_map` of a literal whose maps share `keys`: only its values are made. A function of its
    /// own, so that maps nested one in another take no more of the stack for it (tests/security.rs
    /// in a debug build; FEEDBACK140.md, Q-1706; branch shared-keys).
    #[inline(never)]
    fn eval_row(&mut self, keys: crate::value::KeysRef, entries: &[(String, Expr)], env: &Env) -> Result<Value, Ctrl> {
        let mut vals = Vec::with_capacity(entries.len());
        for (_, x) in entries {
            vals.push(self.eval(x, env)?);
        }
        self.script_made(Value::map(Map::row(keys, vals)), 0)
    }

    /// Whether a loop may go on in machine code: nothing watches what it does there.
    #[cfg(feature = "jit")]
    fn loops_compile(&self) -> bool {
        self.fuel == u64::MAX && self.reads.is_none() && self.tracks.is_empty() && !crate::debug::on() && !crate::httpd::compute_limited() && crate::jit::enabled()
    }

    /// Whether a pure builtin batch (`map`, `filter`, `count`, fused pipelines) can bypass per-call
    /// interpreter checks and invoke compiled unary functions directly.
    #[inline]
    pub(crate) fn can_fast_call(&self) -> bool {
        let ok = self.fuel == u64::MAX
            && self.reads.is_none()
            && self.tracks.is_empty()
            && !crate::debug::on()
            && !crate::httpd::compute_limited()
            && !self.writes_noted()
            && self.allowed == ALL_EFFECTS
            && self.chain.is_none()
            && self.stop.is_none()
            && self.asking.is_none()
            && !self.in_run
            && self.exact_div.is_none();
        #[cfg(feature = "jit")]
        return ok && crate::jit::enabled();
        #[cfg(not(feature = "jit"))]
        return ok;
    }

    /// `range(...) | ...` or `a..b | ...` (`src`, written as a range): None, having evaluated
    /// nothing, where `range` is another's. The bounds are worked out
    /// once; the pipe is fused where it can be (`try_fused_range_pipe`); otherwise a first step
    /// of `map`, `filter` or `sum` reads the ints as they are, with no list made of them, and
    /// the steps after it run as written (FEEDBACK109.md, Q-1709; branch feedback107-109).
    #[inline(never)]
    fn range_pipe(&mut self, src: &Expr, lhs: &Expr, rhs: &Expr, env: &Env, line: u32, discard: bool) -> Option<Result<Value, Ctrl>> {
        let ints = match self.range_src(src, env) {
            Ok(None) => return None,
            Ok(Some(ints)) => ints,
            Err(e) => return Some(Err(e)),
        };
        let mut chain = vec![(rhs, line)];
        let mut cur = lhs;
        while let Expr::Pipe(a, b, l) = cur {
            chain.push((&**b, *l));
            cur = a;
        }
        chain.reverse();
        Some(self.range_chain(ints, src, &chain, env, discard))
    }

    /// The pipe `range_pipe` found, from its ints.
    fn range_chain(&mut self, ints: Ints, src: &Expr, chain: &[(&Expr, u32)], env: &Env, discard: bool) -> Result<Value, Ctrl> {
        if crate::httpd::value_most() == u64::MAX && self.can_fast_call() {
            if let Some(r) = self.try_fused_range_pipe(ints, chain, env, part_line(src)) {
                return r;
            }
        }
        let mut v = Value::Nil;
        for (k, &(e, l)) in chain.iter().enumerate() {
            if k + 1 == chain.len() {
                self.exec_discard = discard;
            }
            v = if k == 0 {
                match self.range_step(e, ints, env, l) {
                    Some(r) => r?,
                    None => self.pipe_into(ints.list(), e, env, l, None)?,
                }
            } else {
                self.pipe_into(std::mem::replace(&mut v, Value::Nil), e, env, l, None)?
            };
        }
        Ok(v)
    }

    /// A range's ints, `src` being `a..b` or a call of the builtin `range` with 1 to 3 arguments,
    /// as many and as checked as `range` makes them, and asked about under `--max-memory` as its
    /// list is; None where `range` is another's. What is no clean range (a step of 0, more than
    /// 10,000,000, a text) fails as `range` or `..` fails (Q-1709).
    fn range_src(&mut self, src: &Expr, env: &Env) -> Result<Option<Ints>, Ctrl> {
        const BIG: i64 = (crate::httpd::LARGE / std::mem::size_of::<Value>()) as i64;
        match src {
            Expr::Binary(BinOp::Range, ea, eb, l) => {
                let a = self.eval(ea, env)?;
                let b = self.eval(eb, env)?;
                match (&a, &b) {
                    (Value::Int(x), Value::Int(y)) if y.saturating_sub(*x) <= 10_000_000 => {
                        let n = y.saturating_sub(*x).max(0);
                        // As `large_range` asks.
                        if n > BIG {
                            large(n as usize * std::mem::size_of::<Value>(), *l)?;
                        }
                        Ok(Some(Ints { first: *x, step: 1, count: n as u64 }))
                    }
                    // Its error, as `..` gives it.
                    _ => binop(BinOp::Range, a, b, *l).and_then(|_| fail(*l, "a range that is no list of ints")),
                }
            }
            Expr::Call(_, args, l) => {
                let Some(f @ Value::Builtin(&("range", _))) = lookup(env, "range") else { return Ok(None) };
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(self.eval(a, env)?);
                }
                let ints = match vals.as_slice() {
                    [Value::Int(b)] => Some((0, *b, 1)),
                    [Value::Int(a), Value::Int(b)] => Some((*a, *b, 1)),
                    [Value::Int(a), Value::Int(b), Value::Int(s)] if *s != 0 => Some((*a, *b, *s)),
                    _ => None,
                };
                match ints {
                    Some((a, b, 1)) if vals.len() < 3 && b.saturating_sub(a) <= 10_000_000 => {
                        let n = b.saturating_sub(a).max(0);
                        // As `range` asks of its list, through `..`.
                        if n > BIG {
                            large(n as usize * std::mem::size_of::<Value>(), *l)?;
                        }
                        Ok(Some(Ints { first: a, step: 1, count: n as u64 }))
                    }
                    Some((a, b, s)) if vals.len() == 3 && crate::builtins::range_count(a, b, s) <= 10_000_000 => {
                        let n = crate::builtins::range_count(a, b, s);
                        // As `range` asks of its list with a step.
                        crate::builtins::made((n as usize).saturating_mul(crate::value::ITEM_BYTES), *l)?;
                        Ok(Some(Ints { first: a, step: s, count: n }))
                    }
                    // Its error, as `range` gives it.
                    _ => self.call(&f, vals, *l).and_then(|_| fail(*l, "a range that is no list of ints")),
                }
            }
            _ => Ok(None),
        }
    }

    /// The first step of a pipe from a range, where it is `map(f)`, `filter(f)`, `sum()` or `sum`
    /// (the builtins): the call it makes, given the ints in place of their list (`range_into`).
    /// None for any other step. Only in a pipe: `sum(range(0, n))` written as a call makes the
    /// list as before, since a test for it in `eval_call` made every builtin method call 0.5 to
    /// 0.85% slower (user, 2026-12-05).
    fn range_step(&mut self, e: &Expr, ints: Ints, env: &Env, line: u32) -> Option<Result<Value, Ctrl>> {
        let (n, args, at, site) = match e {
            Expr::Call(callee, args, l) => match &**callee {
                Expr::Ident(n, _) => (n, args.as_slice(), *l, &**callee),
                _ => return None,
            },
            Expr::Ident(n, _) => (n, &[][..], line, e),
            _ => return None,
        };
        let f @ Value::Builtin(&("map" | "filter" | "sum", _)) = lookup(env, *n)? else { return None };
        Some(self.range_into(&f, ints, args, env, at, site))
    }

    /// The call of `f` (`map`, `filter` or `sum`) with `ints` first and `rest` after, as
    /// `eval_call` makes it: the ints go to the builtin by `range_arg`, set just before the call
    /// and cleared after it, however it ends.
    fn range_into(&mut self, f: &Value, ints: Ints, rest: &[Expr], env: &Env, line: u32, site: &Expr) -> Result<Value, Ctrl> {
        let mut argv = Vec::with_capacity(rest.len() + 1);
        argv.push(Value::Nil);
        for a in rest {
            argv.push(self.eval(a, env)?);
        }
        self.db_on = None;
        if let Some(a) = self.asking.as_mut() {
            a.site = site as *const Expr as usize;
        }
        self.exec_discard = false;
        self.range_arg = Some(Box::new(ints));
        let r = self.call(f, argv, line);
        self.range_arg = None;
        r
    }

    /// Fuses `range(a, b[, step]) | (filter/map)* | (sum/count/list)` without allocating intermediate lists.
    /// Given the range's ints, worked out once by `range_pipe`: None where this does not apply,
    /// having evaluated nothing but the functions written as a lambda or a name, so that what
    /// runs the pipe next runs nothing twice (FEEDBACK109.md, Q-1709; branch feedback107-109).
    #[inline(never)]
    fn try_fused_range_pipe(&mut self, ints: Ints, chain: &[(&Expr, u32)], env: &Env, range_line: u32) -> Option<Result<Value, Ctrl>> {
        enum Step<'a> {
            Filter(&'a Expr),
            Map(&'a Expr),
        }
        enum Reduce<'a> {
            List,
            Sum,
            Count(Option<&'a Expr>),
        }
        let pure = |e: &Expr| matches!(e, Expr::Lambda(_) | Expr::Ident(..));
        let mut steps = Vec::new();
        let mut reducer = Reduce::List;
        for (idx, (expr, _)) in chain.iter().enumerate() {
            let last = idx + 1 == chain.len();
            let (name, args) = match expr {
                Expr::Call(f, args, _) => {
                    let Expr::Ident(n, _) = &**f else { return None };
                    if !matches!(lookup(env, *n), Some(Value::Builtin(&(b, _))) if b == n.as_str()) {
                        return None;
                    }
                    (n.as_str(), args.as_slice())
                }
                Expr::Ident(n, _) => {
                    if !matches!(lookup(env, *n), Some(Value::Builtin(&(b, _))) if b == n.as_str()) {
                        return None;
                    }
                    (n.as_str(), &[][..])
                }
                _ => return None,
            };
            match (name, args, last) {
                ("filter", [arg], _) if pure(arg) => steps.push(Step::Filter(arg)),
                ("map", [arg], _) if pure(arg) => steps.push(Step::Map(arg)),
                ("sum", [], true) => reducer = Reduce::Sum,
                ("count", [], true) => reducer = Reduce::Count(None),
                ("count", [arg], true) if pure(arg) => reducer = Reduce::Count(Some(arg)),
                _ => return None,
            }
        }
        let Ints { first: a, step, count } = ints;
        // O(1) arithmetic series sum for `range(...) | sum()`: where no total on the way could
        // pass an int, as `sum` of the list would say at which item (FEEDBACK109.md, Q-1709;
        // branch feedback107-109).
        if steps.is_empty() {
            if let Reduce::Sum = reducer {
                return crate::builtins::ints_total(ints).map(|t| Ok(Value::Int(t)));
            }
        }
        // Fast constant-literal `range(...) | map((_i) => lit)`.
        if steps.len() == 1 {
            if let (Step::Map(arg), Reduce::List) = (&steps[0], &reducer) {
                if matches!(arg, Expr::Lambda(_) | Expr::Ident(..)) {
                    if let Ok(Value::Func(c)) = self.eval(arg, env) {
                        if crate::builtins::plain_untyped_unary(&c) {
                            if let Some(lit) = crate::builtins::const_lit_expr(&c.def.body) {
                                return Some(Ok(Value::list(vec![lit; count as usize])));
                            }
                        }
                    }
                }
            }
        }
        #[cfg(feature = "jit")]
        {
            use crate::jit::{self, Ctx, FastUnary, T};
            enum PipeOp {
                Filter(FastUnary, bool),
                Map(FastUnary),
            }
            let mut cur_t = T::I;
            let mut ops = Vec::with_capacity(steps.len());
            let mut closures = Vec::new();
            for s in &steps {
                let (expr, is_filter) = match s {
                    Step::Filter(e) => (*e, true),
                    Step::Map(e) => (*e, false),
                };
                let v = match self.eval(expr, env) {
                    Ok(v) => v,
                    Err(e) => return Some(Err(e)),
                };
                let Value::Func(c) = v else { return None };
                let sample = match cur_t {
                    T::I => Value::Int(a),
                    T::F => Value::Float(0.0),
                    T::B => Value::Bool(false),
                };
                let u = jit::fast_unary(&c, &sample, self.depth)?;
                if is_filter {
                    if !matches!(u.ret, T::B | T::I) {
                        return None;
                    }
                    ops.push(PipeOp::Filter(u, matches!(u.ret, T::B)));
                } else {
                    cur_t = u.ret;
                    ops.push(PipeOp::Map(u));
                }
                closures.push(c);
            }
            let count_pred = match reducer {
                Reduce::Count(Some(expr)) => {
                    let v = match self.eval(expr, env) {
                        Ok(v) => v,
                        Err(e) => return Some(Err(e)),
                    };
                    let Value::Func(c) = v else { return None };
                    let sample = match cur_t {
                        T::I => Value::Int(a),
                        T::F => Value::Float(0.0),
                        T::B => Value::Bool(false),
                    };
                    let u = jit::fast_unary(&c, &sample, self.depth)?;
                    if !matches!(u.ret, T::B | T::I) {
                        return None;
                    }
                    closures.push(c);
                    Some((u, matches!(u.ret, T::B)))
                }
                _ => None,
            };
            let _keep_closures = closures;
            if matches!(reducer, Reduce::Sum) && !matches!(cur_t, T::I | T::F) {
                return None;
            }
            let mut max = MAX_DEPTH.saturating_sub(self.depth) as u64;
            for op in &ops {
                let u = match op { PipeOp::Filter(u, _) | PipeOp::Map(u) => u };
                max = max.min(u.max_depth(self.depth)?);
            }
            if let Some((u, _)) = &count_pred {
                max = max.min(u.max_depth(self.depth)?);
            }
            let mut ctx = Ctx::new(max);
            let mut i_acc = 0i64;
            let mut f_acc = 0.0f64;
            let mut had_any = false;
            let mut cnt = 0i64;
            let mut out = if matches!(reducer, Reduce::List) {
                Vec::with_capacity(if ops.iter().all(|o| matches!(o, PipeOp::Map(_))) { count as usize } else { 0 })
            } else {
                Vec::new()
            };
            let mut cur_val = a;
            for iter_idx in 0..count {
                if (iter_idx & 4095) == 0 {
                    if let Err(e) = self.within_limit(range_line) {
                        return Some(Err(e));
                    }
                }
                let mut val_bits = cur_val as u64;
                let mut keep = true;
                for op in &ops {
                    match op {
                        PipeOp::Filter(u, check_nz) => {
                            // SAFETY: `u` compiled for 1 arg of `cur_t`.
                            let Some(r) = (unsafe { u.call_bits(val_bits, &mut ctx) }) else {
                                return None;
                            };
                            if *check_nz && r == 0 {
                                keep = false;
                                break;
                            }
                        }
                        PipeOp::Map(u) => {
                            // SAFETY: `u` compiled for 1 arg of `cur_t`.
                            let Some(r) = (unsafe { u.call_bits(val_bits, &mut ctx) }) else {
                                return None;
                            };
                            val_bits = r;
                        }
                    }
                }
                if keep {
                    had_any = true;
                    match reducer {
                        Reduce::Sum => match cur_t {
                            T::I => match i_acc.checked_add(val_bits as i64) {
                                Some(s) => i_acc = s,
                                None => return None,
                            },
                            T::F => f_acc += f64::from_bits(val_bits),
                            T::B => unreachable!(),
                        },
                        Reduce::Count(None) => cnt += 1,
                        Reduce::Count(Some(_)) => {
                            let (u, check_nz) = count_pred.as_ref().unwrap();
                            // SAFETY: `u` compiled for 1 arg of `cur_t`.
                            let Some(r) = (unsafe { u.call_bits(val_bits, &mut ctx) }) else {
                                return None;
                            };
                            if !*check_nz || r != 0 {
                                cnt += 1;
                            }
                        }
                        Reduce::List => out.push(match cur_t {
                            T::I => Value::Int(val_bits as i64),
                            T::F => Value::Float(f64::from_bits(val_bits)),
                            T::B => Value::Bool(val_bits != 0),
                        }),
                    }
                }
                cur_val = cur_val.wrapping_add(step);
            }
            return Some(Ok(match reducer {
                Reduce::Sum => match cur_t {
                    T::I => Value::Int(i_acc),
                    T::F => if had_any { Value::Float(f_acc) } else { Value::Int(0) },
                    T::B => unreachable!(),
                },
                Reduce::Count(..) => Value::Int(cnt),
                Reduce::List => Value::list(out),
            }));
        }
        #[cfg(not(feature = "jit"))]
        None
    }

    /// A step of a loop or a call: `--max-compute` ends a request here, between statements,
    /// so nothing is left half done (FEEDBACK20.md, Q-163; branch feedback20-fixes). Always in
    /// place: with the stop's branch it was no longer inlined, and calls took 4% longer (found
    /// in review of FEEDBACK55.md, Q-804; branch feedback55).
    #[inline(always)]
    pub(crate) fn within_limit(&mut self, line: u32) -> Result<(), Ctrl> {
        if crate::httpd::OVER_TIME.load(std::sync::atomic::Ordering::Relaxed) && crate::httpd::over_time() {
            // Naming the policy file when its limit is the one (FEEDBACK55.md, Q-849; branch
            // feedback55).
            return fail(line, crate::httpd::over_compute());
        }
        // Another function of its `parallel` failed (FEEDBACK55.md, Q-804; branch feedback55).
        if self.stop.is_some() {
            return self.stopped_here(line);
        }
        Ok(())
    }

    /// In a `parallel` function: stopped, once another has failed (see `Stop`). Out of the way of
    /// every other step, which a check in place slowed by a tenth.
    #[cold]
    #[inline(never)]
    fn stopped_here(&self, line: u32) -> Result<(), Ctrl> {
        match &self.stop {
            Some(s) if s.stopped() => fail(line, PARALLEL_STOPPED),
            _ => Ok(()),
        }
    }

    /// `s[n]`: a character, from the end when negative. A long text is indexed once
    /// and kept, so a loop over it is not quadratic (FEEDBACK29.md, Q-355; branch
    /// feedback29-fixes).
    fn char_at(&mut self, s: &ThinStr, n: i64) -> Value {
        let (chars, offsets) = self.text_index(s);
        let n = if n < 0 { chars as i64 + n } else { n };
        if n < 0 || n >= chars as i64 {
            return Value::Nil;
        }
        let n = n as usize;
        match offsets {
            None => one_char(s.as_bytes()[n] as char),
            Some(o) => {
                let at = o[n] as usize;
                one_char(s[at..].chars().next().expect("the offset of a character"))
            }
        }
    }

    /// How many characters `s` has, and where each is unless each is a byte.
    fn text_index(&mut self, s: &ThinStr) -> (usize, Option<&[u32]>) {
        const SMALL: usize = TEXT_SMALL;
        let kept = matches!(&self.text, Some(t) if ThinStr::ptr_eq(&t.text, s));
        if !kept {
            let plain = s.is_ascii();
            if s.len() < SMALL {
                // Too short to be worth keeping: looked at each time.
                let offsets = (!plain).then(|| s.char_indices().map(|(i, _)| i as u32).collect::<Vec<u32>>());
                self.text_small = offsets;
                let chars = self.text_small.as_ref().map_or(s.len(), Vec::len);
                return (chars, self.text_small.as_deref());
            }
            let offsets = (!plain && s.len() <= u32::MAX as usize).then(|| s.char_indices().map(|(i, _)| i as u32).collect::<Vec<u32>>());
            let chars = offsets.as_ref().map_or(s.len(), Vec::len);
            self.text = Some(TextIndex { text: s.clone(), chars, offsets });
        }
        let t = self.text.as_ref().expect("kept above");
        (t.chars, t.offsets.as_deref())
    }

    /// `len(s)`, with what `s[i]` keeps: `while i < len(s)` asks each round.
    pub(crate) fn text_len(&mut self, s: &ThinStr) -> usize {
        self.text_index(s).0
    }

    /// What `text_index` knows of `s`, for a compiled loop that reads it or adds to it
    /// (src/jitloop.rs): what was kept of it is taken, as holding it would make the loop's
    /// first `+=` a copy; worked out when nothing was and `want` says to (FEEDBACK55.md,
    /// string speed; branch feedback55).
    pub(crate) fn text_index_take(&mut self, s: &ThinStr, want: bool) -> Option<(usize, Option<Vec<u32>>)> {
        if let Some(t) = self.text.take_if(|t| ThinStr::ptr_eq(&t.text, s)) {
            return Some((t.chars, t.offsets));
        }
        if !want {
            None
        } else if s.is_ascii() {
            Some((s.len(), None))
        } else {
            let o = s.char_indices().map(|(i, _)| i as u32).collect::<Vec<u32>>();
            Some((o.len(), Some(o)))
        }
    }

    /// What `text_index_take` took, back after the loop, so the interpreter reading on does not
    /// work it out again.
    pub(crate) fn text_index_back(&mut self, s: ThinStr, chars: usize, offsets: Option<Vec<u32>>) {
        if s.len() >= TEXT_SMALL {
            self.text = Some(TextIndex { text: s, chars, offsets });
        }
    }

    /// `v`, unless a sandboxed script made it too big; a script also pays
    /// for what it makes, a step for each 1 KB (src/script.rs).
    #[inline]
    fn script_made(&mut self, v: Value, line: u32) -> Result<Value, Ctrl> {
        if self.fuel != u64::MAX {
            self.pay_for(&v, line)?;
        }
        Ok(v)
    }

    #[cold]
    fn pay_for(&mut self, v: &Value, line: u32) -> Result<(), Ctrl> {
        let n = crate::script::too_big(v).or_else(|why| fail(line, why))?;
        let cost = (n / 1024) as u64;
        if cost > self.fuel {
            return fail(line, "the script took too many steps");
        }
        self.fuel -= cost;
        // A KB made is as long as a KB read: the clock is looked at (FEEDBACK75.md, Q-1055;
        // branch feedback75).
        if cost > 0 {
            self.script_clock(line)?;
        }
        Ok(())
    }

    /// An operator in a sandboxed script: a range it may not make is
    /// refused before it is made, what a comparison reads is paid for
    /// (FEEDBACK75.md, Q-1055; branch feedback75), and the result is paid for.
    #[cold]
    fn script_binop(&mut self, op: BinOp, x: Value, y: Value, line: u32) -> Result<Value, Ctrl> {
        if let (BinOp::Range, Value::Int(a), Value::Int(b)) = (op, &x, &y) {
            if b.saturating_sub(*a).saturating_mul(8) > crate::script::SCRIPT_BYTES as i64 {
                return fail(line, "the script made a value larger than 1 MB");
            }
        }
        if matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
            self.script_read([&x, &y], line)?;
        }
        let v = binop(op, x, y, line)?;
        self.script_made(v, line)
    }

    #[inline(never)]
    fn eval_unary(&mut self, op: UnOp, x: &Expr, env: &Env, line: u32) -> Result<Value, Ctrl> {
        let v = self.eval(x, env)?;
        match op {
            UnOp::Not => Ok(Value::Bool(!v.truthy())),
            UnOp::Neg => match v {
                // Said with its number, and an error value given with its text (FEEDBACK108.md,
                // Q-1637 and Q-1634; branch feedback107-109).
                Value::Int(n) => n.checked_neg().map(Value::Int).ok_or_else(|| Ctrl::Error(Box::new(QuilloError::new(NEG_OVERFLOW, line)))),
                Value::Float(f) => Ok(Value::Float(-f)),
                Value::Dec(d) => Ok(Value::Dec(d.neg())),
                o => fail(line, cannot_negate(&o)),
            },
            // A component's `style` the parser marked: trusted CSS (FEEDBACK79.md, Q-1250, the
            // user's decision; branch feedback72-81). The program's wherever it runs: markup, and
            // so this mark, is never a script's (`script::forbidden`), and the program's helper a
            // script calls made it text, which its component then escaped again (`\5c 3b`) where
            // the same call outside a script wrote it once (found by the coverage tests of
            // feedback72-81; branch feedback72-81).
            UnOp::Css => Ok(match v {
                Value::Str(s) => Value::Css(s),
                v => v,
            }),
        }
    }

    /// `m = set(m, k, v)` (or `push`, `merge`, `remove`), as in a loop that
    /// builds a map: the variable lets go of the value while the builtin
    /// runs, which then changes it rather than copying it, so the loop
    /// costs its length and not its square. Not when the other arguments
    /// read the variable, nor for a global, which other requests read.
    /// `xs += ys` and `xs = xs + ys` on a list, which grow it as `push` does (FEEDBACK29.md,
    /// Q-352; branch feedback29-fixes), and `s += t` on a text, added to where it is when
    /// nothing else holds it (Q-354): None when that is done, or else the value to assign,
    /// as `+` has it.
    fn grown(&mut self, name: Sym, more: Value, env: &Env, line: u32) -> Result<Option<Value>, Ctrl> {
        if let Value::Str(t) = &more {
            if self.text_added(name, t, env) {
                return Ok(None);
            }
        }
        let mut more = Some(more);
        let done = crate::value::with_slot(env, name, |slot| match (slot, more.as_ref()) {
            (Value::List(l), Some(Value::List(add))) => {
                // What a list grown where it is takes, asked about first under `--max-memory`
                // once it is large: one it refuses is left to `+`, which says so (FEEDBACK71.md,
                // Q-977; branch security).
                if (l.len() + add.len()) * crate::value::ITEM_BYTES >= crate::httpd::LARGE && !list_may_extend(l, add.len()) {
                    return false;
                }
                let Some(Value::List(items)) = more.take() else { unreachable!("looked at above") };
                let l = crate::value::sole(l);
                match Arc::try_unwrap(items) {
                    Ok(items) => l.extend(items.into_vec()),
                    Err(shared) => l.extend_from_slice(&shared),
                }
                true
            }
            _ => false,
        });
        if done == Some(true) {
            return Ok(None);
        }
        let old = lookup(env, name).ok_or_else(|| undefined(&name, line))?;
        binop(BinOp::Add, old, more.unwrap_or(Value::Nil), line).map(Some)
    }

    /// `t` added to the text a variable holds where it is, if nothing else holds it. What
    /// `s[i]` keeps of it stays right, so `while len(s) < n { s += "x" }` stays linear.
    /// What it grows by is asked about first under `--max-memory`, once the text is large
    /// (`append_text`): one it refuses is not added to, and `+` then makes the text, which it
    /// refuses, saying so (FEEDBACK71.md, Q-977; branch security).
    fn text_added(&mut self, name: Sym, t: &str, env: &Env) -> bool {
        let mut kept = self.text.take();
        let mut index = None;
        let added = crate::value::with_slot(env, name, |slot| {
            let Value::Str(s) = slot else { return false };
            let mut own = kept.take_if(|k| ThinStr::ptr_eq(&k.text, s));
            if let Some(k) = &mut own {
                k.text = ThinStr::from("");
            }
            if !crate::value::append_text(s, t) {
                return false;
            }
            // Letters of one byte each so far, by no list of where they start: the first
            // that is longer starts one.
            if let Some(mut k) = own.filter(|k| k.offsets.is_some() || t.is_ascii()) {
                let start = s.len() - t.len();
                k.chars += t.chars().count();
                if let Some(o) = &mut k.offsets {
                    o.extend(t.char_indices().map(|(i, _)| (start + i) as u32));
                }
                k.text = s.clone();
                index = Some(k);
            }
            true
        });
        self.text = index.or(kept);
        added == Some(true)
    }

    /// The same for a call that is a function's whole body, on one of its
    /// own parameters, as in `reduce(xs, {}, (m, x) => set(m, x.id, x))`
    /// (`name` is None: the caller has checked it is a parameter).
    fn in_place_call(&mut self, name: Option<Sym>, e: &Expr, env: &Env) -> Result<Option<Value>, Ctrl> {
        // The same call, however it is written: `set(m, k, v)`, `m | set(k, v)` and
        // `m.set(k, v)` (FEEDBACK29.md, Q-352; branch feedback29-fixes).
        let Some((fname, Expr::Ident(first, _), args, line)) = call_on(e) else { return Ok(None) };
        let first = *first;
        let (set, push, merge, remove) = update_names();
        if name.is_some_and(|n| n != first) || !(fname == set || fname == push || fname == merge || fname == remove) {
            return Ok(None);
        }
        let stored = name.is_some();
        let name = first;
        // `m.set(...)` is a function a map holds, if it does.
        if matches!(e, Expr::Call(f, ..) if matches!(&**f, Expr::Field(..))) && !matches!(lookup(env, name), Some(Value::List(_))) && !matches!(lookup(env, name), Some(Value::Map(m)) if !m.contains_key(fname.as_str())) {
            return Ok(None);
        }
        // The builtin of that name, unless something nearer has it; no copy of it is made
        // to ask.
        let Some(def) = crate::value::builtin_named(env, fname) else { return Ok(None) };
        if def.0 != fname.as_str() {
            return Ok(None);
        }
        let b = Value::Builtin(def);
        // The other arguments are worked out first, so they may read it: what they
        // keep of it holds it, and it is then copied (FEEDBACK25.md, Q-314; branch
        // feedback26-fixes). A global too while nothing is being served, as nothing
        // else can read it: a script's top level is where most of it is (FEEDBACK29.md,
        // Q-353; branch feedback29-fixes).
        if !crate::value::takable(env, name) {
            return Ok(None);
        }
        if fname == set && self.fuel == u64::MAX {
            if let [key, Expr::Binary(bop @ (BinOp::Add | BinOp::Sub | BinOp::Mul), read, more, line)] = args {
                if let Some(v) = self.in_place_counted(name, key, *bop, read, more, *line, env, stored)? {
                    return Ok(Some(v));
                }
            } else if let Some(v) = self.in_place_nested(name, args, env, stored)? {
                return Ok(Some(v));
            }
        }
        // Where it is, with no call to make, when that is all it takes.
        if self.fuel == u64::MAX && (fname == push && args.len() == 1 || fname == set && args.len() == 2) {
            let mut few = [Value::Nil, Value::Nil, Value::Nil];
            for (i, a) in args.iter().enumerate() {
                few[i + 1] = self.eval(a, env)?;
            }
            let few = &mut few[..=args.len()];
            let done = crate::value::with_slot(env, name, |slot| crate::value::update(slot, few));
            if done == Some(true) {
                // An assignment has nothing left to do.
                self.stored = stored;
                return Ok(if stored { Some(Value::Nil) } else { take_local(env, name) });
            }
            // What `update` does not change where it is, `set` or `push` refuses, or has
            // nothing to copy (null, an error for a key): the builtin is given the value, and the
            // variable keeps it, as the long way keeps it. Taken, a refusal caught by `??` left
            // the variable null (found in review of FEEDBACK55.md, string speed; branch
            // feedback55). The arguments are not worked out again.
            let Some(old) = lookup(env, name) else { return Ok(None) };
            few[0] = old;
            return self.call(&b, few.iter_mut().map(|v| std::mem::replace(v, Value::Nil)).collect(), line).map(Some);
        }
        let mut vals = Vec::with_capacity(args.len() + 1);
        vals.push(Value::Nil);
        for a in args {
            vals.push(self.eval(a, env)?);
        }
        // Taken, to be changed where it is, only where the builtin cannot refuse it (a map
        // merged with a map, a key removed from a list or a map); anything else is given the
        // value, which the variable keeps if the call fails (the same review).
        let sure = self.fuel == u64::MAX
            && vals.len() == 2
            && crate::value::with_var(env, name, |v| {
                if fname == merge {
                    matches!(v, Value::Map(_) | Value::Nil) && matches!(vals[1], Value::Map(_) | Value::Nil)
                } else {
                    fname == remove && matches!(v, Value::List(_) | Value::Map(_) | Value::Nil)
                }
            }) == Some(true);
        let Some(old) = (if sure { take_local(env, name) } else { lookup(env, name) }) else { return Ok(None) };
        vals[0] = old;
        self.call(&b, vals, line).map(Some)
    }

    /// `m = set(m, k, get(m, k, []) | push(x))` and `g = set(g, y, set(g[y], x, v))`, which
    /// is what a list of lists or a map of lists is written with: what is in `m` is read,
    /// changed and put back, and read out of `m` it has two owners, so each round copied
    /// all of it (FEEDBACK29.md, Q-352; branch feedback29-fixes). Here it is changed where
    /// it is. The value, or None to do it the long way: anything that could fail or
    /// surprise is left to that, which is why all that is worked out here has no effect
    /// and may be worked out again.
    fn in_place_nested(&mut self, name: Sym, args: &[Expr], env: &Env, stored: bool) -> Result<Option<Value>, Ctrl> {
        let [key, inner] = args else { return Ok(None) };
        let Some((op, recv, rest, _)) = call_on(inner) else { return Ok(None) };
        let fits = match (op.as_str(), rest.len()) {
            ("push", 1) | ("set", 2) => true,
            _ => false,
        };
        if !fits || !pure(key, env) || !rest.iter().all(|x| pure(x, env)) {
            return Ok(None);
        }
        // What was read: `m[k]`, or `get(m, k)` with what to start from.
        let (same_key, start) = match recv {
            Expr::Index(o, k, _) if matches!(&**o, Expr::Ident(n, _) if *n == name) => (&**k, None),
            r => match call_on(r) {
                Some((f, Expr::Ident(n, _), [k, more @ ..], _)) if f == "get" && *n == name && more.len() < 2 && more.iter().all(constant) => {
                    if !matches!(lookup(env, f), Some(Value::Builtin(&("get", _)))) {
                        return Ok(None);
                    }
                    (k, more.first())
                }
                _ => return Ok(None),
            },
        };
        if !same_expr(key, same_key) || !matches!(lookup(env, op), Some(Value::Builtin(&(b, _))) if b == op.as_str()) {
            return Ok(None);
        }
        let key = self.eval(key, env)?;
        let mut vals = [Value::Nil, Value::Nil];
        for (i, a) in rest.iter().enumerate() {
            vals[i] = self.eval(a, env)?;
        }
        let slice = &mut vals[..rest.len()];
        let done = crate::value::with_slot(env, name, |whole| crate::value::update_inside_lazy(whole, &key, || start.and_then(const_value), slice));
        if done == Some(true) {
            self.stored = stored;
            return Ok(if stored { Some(Value::Nil) } else { take_local(env, name) });
        }
        Ok(None)
    }

    /// `m = set(m, k, get(m, k, d) + e)` (or `-`, `*`), a count kept in a map, as word
    /// frequencies and histograms are written: the key is looked for once, where `get` and
    /// then `set` looked for it twice, and with no call made (FEEDBACK55.md, string speed; branch
    /// feedback55). All that can send it the long way is asked before anything is worked out;
    /// then the key, what to start from and `e` are each worked out once, in the long way's
    /// order (the key is pure, so `get`'s, written again, is the same), and what fails fails as
    /// the long way fails, with the same values at the same line. A key is read as `get` and
    /// `set` read it: a text as it is, anything else as its text, an int with no text made; an
    /// error is no key, and both give it back (found in review: int keys went the long way, after
    /// their key had been worked out, and a histogram was 5% slower). `stored`: an assignment's,
    /// whose map stays where it is, as `in_place_call` leaves one.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn in_place_counted(&mut self, name: Sym, key: &Expr, op: BinOp, read: &Expr, more: &Expr, line: u32, env: &Env, stored: bool) -> Result<Option<Value>, Ctrl> {
        static GET: OnceLock<Sym> = OnceLock::new();
        let Some((f, Expr::Ident(n, _), [k, start @ ..], _)) = call_on(read) else { return Ok(None) };
        if f != *GET.get_or_init(|| Sym::new("get")) || *n != name || start.len() > 1 || !start.iter().all(constant) || !same_expr(key, k) || !pure(key, env) || !pure(more, env) {
            return Ok(None);
        }
        // `m.get(k)` is a function the map holds, if it does.
        let field = matches!(read, Expr::Call(g, ..) if matches!(&**g, Expr::Field(..)));
        if !matches!(lookup(env, f), Some(Value::Builtin(&("get", _)))) || crate::value::with_var(env, name, |v| matches!(v, Value::Map(m) if !(field && m.contains_key("get")))) != Some(true) {
            return Ok(None);
        }
        let kv = self.eval(key, env)?;
        let start = match start.first() {
            Some(d) => self.eval(d, env)?,
            None => Value::Nil,
        };
        let more = self.eval(more, env)?;
        let mut digits = [0u8; 20];
        let owned;
        let k: &str = match &kv {
            Value::Str(s) => s,
            Value::Int(i) => int_text(*i, &mut digits),
            // `get` gives the error back, and `+` of it fails, or else `set` gives it back too,
            // which the variable then holds (builtins.rs: `get`, `set_of`).
            Value::Err(..) => {
                binop(op, kv.clone(), more, line)?;
                return Ok(Some(kv));
            }
            v => {
                owned = v.key_text_held().map_err(|o| o.at(line))?;
                &owned
            }
        };
        let done = crate::value::with_slot(env, name, |whole| -> Result<bool, Ctrl> {
            let Value::Map(m) = whole else { return Ok(false) };
            // The commonest, a key it has in a map no one else holds: its value's place found
            // once, the map's form looked at once, the count read and written there
            // (FEEDBACK109.md, Q-1705's review; branch feedback107-109). Else, as below.
            if let Some(mm) = std::sync::Arc::get_mut(m) {
                if let Some(slot) = mm.slot_apart(k) {
                    let ints = match (&*slot, &more) {
                        (Value::Int(x), Value::Int(y)) => int_op(op, *x, *y),
                        _ => None,
                    };
                    *slot = match ints {
                        Some(v) => {
                            // An int has nothing to let go of.
                            std::mem::forget(more);
                            v
                        }
                        None => binop(op, slot.clone(), more, line)?,
                    };
                    return Ok(true);
                }
            }
            // Read and written by its place, the map's form looked at once each time
            // (FEEDBACK109.md, Q-1705; branch feedback107-109).
            let at = m.get_index_of(k);
            let old = match at.and_then(|i| m.get_index(i)) {
                Some((_, x)) => x.clone(),
                None => start,
            };
            // Two ints as `eval` takes them first (`int_op`; `binop` where it has no answer): the
            // map's look-up took 16 instructions more since indexmap's table code went to a unit
            // of its own, which 75 of `binop`'s fewer make up (bench/vs-python's `word frequency`;
            // the speed round 2 of 0.8.11; FEEDBACK83.md, Q-1300; branch feedback82-85).
            let ints = match (&old, &more) {
                (Value::Int(x), Value::Int(y)) => int_op(op, *x, *y),
                _ => None,
            };
            let now = match ints {
                Some(v) => {
                    // Ints have nothing to let go of.
                    std::mem::forget((old, more));
                    v
                }
                None => binop(op, old, more, line)?,
            };
            let m = crate::value::sole(m);
            match at.and_then(|i| m.get_index_mut(i)) {
                Some((_, slot)) => *slot = now,
                // A new key where the map has no room left: the room it grows to compared with
                // `--max-memory` first, as `set` compares it (FEEDBACK71.md, Q-977, found in
                // review: `m = set(m, k, get(m, k, 0) + 1)` went past it; branch security).
                None => crate::value::insert_held(m, crate::value::Key::new(k), now).map_err(|o| o.at(line))?,
            }
            Ok(true)
        });
        match done {
            // An assignment has nothing left to do: the map is where it goes.
            Some(Ok(true)) if stored => {
                self.stored = true;
                Ok(Some(Value::Nil))
            }
            Some(Ok(true)) => Ok(take_local(env, name)),
            Some(Err(e)) => Err(e),
            // Asked above: it is a map.
            _ => Ok(None),
        }
    }

    #[inline(never)]
    fn eval_index(&mut self, obj: &Expr, idx: &Expr, env: &Env, line: u32) -> Result<Value, Ctrl> {
        // `xs[i]` of a variable reads the item where the list is, without a hold on all of
        // it to let go of after; the index first, which reads and calls nothing, so the order
        // changes nothing (FEEDBACK29.md; branch feedback29-fixes).
        if let Expr::Ident(var, _) = obj {
            if self.reads.is_none() && self.tracks.is_empty() && quiet(idx) {
                let i = self.eval(idx, env)?;
                if let Value::Int(n) = i {
                    let found = crate::value::with_var(env, *var, |v| match v {
                        Value::List(l) => {
                            let at = if n < 0 { l.len() as i64 + n } else { n };
                            Some(if at >= 0 { l.get(at as usize).cloned().unwrap_or(Value::Nil) } else { Value::Nil })
                        }
                        Value::Str(s) => Some(self.char_at(s, n)),
                        _ => None,
                    });
                    if let Some(Some(v)) = found {
                        return Ok(v);
                    }
                }
                let o = self.eval(obj, env)?;
                return self.index_value(o, i, line);
            }
        }
        let o = self.eval(obj, env)?;
        let i = self.eval(idx, env)?;
        self.index_value(o, i, line)
    }

    fn index_value(&mut self, o: Value, i: Value, line: u32) -> Result<Value, Ctrl> {
        match (&o, &i) {
            (Value::List(l), Value::Int(n)) => {
                let n = if *n < 0 { l.len() as i64 + n } else { *n };
                Ok(if n >= 0 { l.get(n as usize).cloned().unwrap_or(Value::Nil) } else { Value::Nil })
            }
            // Trusted CSS indexes and is indexed as the text it is (FEEDBACK79.md, Q-1250; branch
            // feedback72-81).
            (Value::Map(m), Value::Str(k) | Value::Css(k)) => Ok(m.get(&**k).cloned().unwrap_or(Value::Nil)),
            // Keys are text: a number is the key it is written as, as for
            // `set` and `get`.
            // Its digits written on the stack, nothing made (FEEDBACK108.md, slice G's speed
            // review: through `to_string` an int key's read took 19 instructions more once this
            // file's code moved; branch feedback107-109).
            (Value::Map(m), Value::Int(n)) => {
                let mut digits = [0u8; 20];
                Ok(m.get(int_text(*n, &mut digits)).cloned().unwrap_or(Value::Nil))
            }
            (Value::Str(s) | Value::Css(s), Value::Int(n)) => Ok(self.char_at(s, *n)),
            (Value::Nil, _) => Ok(Value::Nil),
            _ => fail(line, cannot_index(&o, &i)),
        }
    }

    #[inline(never)]
    fn eval_match(&mut self, subj: &Expr, arms: &[Arm], env: &Env, line: u32) -> Result<Value, Ctrl> {
        let v = self.eval(subj, env)?;
        for arm in arms {
            let mut binds = Vec::new();
            if self.match_pat(&arm.pat, &v, Mode::Strict, env, &mut binds)?.is_none() {
                continue;
            }
            let scope = Scope::child(env);
            for (n, x) in binds {
                define(&scope, &n, x);
            }
            // The arm's scope ended however it is left: a lambda assigned to one of its names held
            // it for ever (FEEDBACK65.md, Q-941 review 4; branch feedback65).
            if let Some(g) = &arm.guard {
                match self.eval(g, &scope) {
                    Ok(t) if t.truthy() => {}
                    Ok(_) => {
                        Scope::done(scope);
                        continue;
                    }
                    Err(x) => return Err(ended(Some(scope), x)),
                }
            }
            let r = self.eval(&arm.body, &scope);
            Scope::done(scope);
            return r;
        }
        fail(line, no_arm(&v))
    }

    #[inline(never)]
    /// `for`: the list of what the body gave for each item (`keep`), or
    /// nothing when no one takes it.
    #[allow(clippy::too_many_arguments)]
    fn eval_for(&mut self, node: &Expr, pat: &Pattern, iter: &Expr, body: &Expr, env: &Env, line: u32, keep: bool) -> Result<Value, Ctrl> {
        let mut out = Vec::new();
        let mut scope = None;
        // A step's lambda held from outside: the later steps are not looked at (FEEDBACK65.md,
        // Q-941 review 2; branch feedback65).
        let mut outside = false;
        // `range(a, b)` and `a..b`: counted, without making the list.
        if let Some((a, b, step)) = self.counted(iter, env, line, keep)? {
            if keep {
                // A script stops after its steps: no room for more.
                out.reserve(crate::builtins::range_count(a, b, step).min(self.fuel) as usize);
            }
            let mut i = a;
            let mut rounds = 0u64;
            while if step > 0 { i < b } else { i > b } {
                // A long loop goes on in machine code from here (src/jitloop.rs).
                #[cfg(feature = "jit")]
                if !keep && rounds == crate::jitloop::WARM && self.loops_compile() {
                    if let Some(s) = scope.take() {
                        Scope::done(s);
                    }
                    match crate::jitloop::run(self, node, env, Some((i, b, step))) {
                        Some(crate::jitloop::Ran::Done) => break,
                        Some(crate::jitloop::Ran::Resume(k)) => {
                            i = k;
                            rounds += 1;
                            continue;
                        }
                        Some(crate::jitloop::Ran::Failed(e)) => return Err(e),
                        None => {}
                    }
                }
                rounds += 1;
                // Left by an error or `return`, its scope is ended first (FEEDBACK65.md, Q-941;
                // branch feedback65).
                let v = match self.for_step(pat, Value::Int(i), body, env, &mut scope, &mut outside, line, keep, rounds.saturating_sub(1) as usize) {
                    Ok(v) => v,
                    Err(x) => return Err(ended(scope, x)),
                };
                if keep {
                    out.push(v);
                }
                // Past the last int there is nothing to count to.
                let Some(next) = i.checked_add(step) else { break };
                i = next;
            }
        } else {
            let it = self.eval(iter, env)?;
            let made: Vec<Value>;
            let items: &[Value] = match &it {
                Value::List(l) => l,
                Value::Map(m) => {
                    made = m.iter().map(|(k, v)| Value::list(vec![Value::str(k), v.clone()])).collect();
                    &made
                }
                // Trusted CSS's characters, plain text each (FEEDBACK79.md, Q-1250; branch
                // feedback72-81).
                Value::Str(s) | Value::Css(s) => {
                    made = s.chars().map(|c| Value::str(c.to_string())).collect();
                    &made
                }
                Value::Nil => &[],
                other => return fail(line, format!("cannot loop over {}", other.type_name())),
            };
            if keep {
                out.reserve(items.len());
            }
            let mut idx = 0usize;
            let mut tried_jit = false;
            while idx < items.len() {
                #[cfg(feature = "jit")]
                if !keep && !tried_jit && idx as u64 == crate::jitloop::WARM && matches!(it, Value::List(_)) && self.loops_compile() {
                    tried_jit = true;
                    if let Some(s) = scope.take() {
                        Scope::done(s);
                    }
                    match crate::jitloop::run_list(self, node, env, &it, idx as i64, items.len() as i64) {
                        Some(crate::jitloop::Ran::Done) => break,
                        Some(crate::jitloop::Ran::Resume(k)) => {
                            idx = k as usize;
                            continue;
                        }
                        Some(crate::jitloop::Ran::Failed(e)) => return Err(e),
                        None => {}
                    }
                }
                let item = &items[idx];
                let v = match self.for_step(pat, item.clone(), body, env, &mut scope, &mut outside, line, keep, idx) {
                    Ok(v) => v,
                    Err(x) => return Err(ended(scope, x)),
                };
                if keep {
                    out.push(v);
                }
                idx += 1;
            }
        }
        if let Some(s) = scope {
            Scope::done(s);
        }
        if keep {
            self.script_made(Value::list(out), line)
        } else {
            Ok(Value::Nil)
        }
    }

    /// One step of a loop: `item` bound by `pat` in a scope of its own (the
    /// last step's again, when nothing kept it), and the body's value.
    #[allow(clippy::too_many_arguments)]
    fn for_step(&mut self, pat: &Pattern, item: Value, body: &Expr, env: &Env, scope: &mut Option<Env>, outside: &mut bool, line: u32, keep: bool, idx: usize) -> Result<Value, Ctrl> {
        self.within_limit(line)?;
        if self.fuel != u64::MAX {
            self.burn(line)?;
        }
        // The loop's variable given its next value where it is, when the last round left
        // nothing else in its scope (FEEDBACK29.md; branch feedback29-fixes).
        let rebound = match (pat, scope.as_mut()) {
            (Pattern::Bind(n), Some(sc)) => Scope::rebind(sc, *n, item),
            _ => Err(item),
        };
        if let Err(item) = rebound {
            if !scope.as_mut().map_or(false, |s| Scope::reuse_step(s, outside)) {
                *scope = Some(Scope::child(env));
            }
            let sc = scope.as_ref().expect("set above");
            if let Pattern::Bind(n) = pat {
                define(sc, *n, item);
            } else {
                let mut binds = Vec::new();
                if self.match_pat(pat, &item, Mode::Strict, env, &mut binds)?.is_none() {
                    return fail(line, pattern_failed("for", pat, &item, Some(idx)));
                }
                for (n, x) in binds {
                    define(sc, &n, x);
                }
            }
        }
        let sc = scope.as_ref().expect("set above");
        // The body's own variables can go in this scope: it is new each round.
        match body {
            Expr::Block(stmts) => self.block_in(stmts, sc, keep),
            body if keep => self.eval(body, sc),
            body => self.eval_unused(body, sc),
        }
    }

    /// The bounds of `range(a, b)`, `range(a, b, step)`, `range(n)` or `a..b` (the
    /// builtin, not a variable of that name), checked as those check them; None for
    /// anything else.
    fn counted(&mut self, iter: &Expr, env: &Env, line: u32, keep: bool) -> Result<Option<(i64, i64, i64)>, Ctrl> {
        let (a, b, step, f) = match iter {
            Expr::Binary(BinOp::Range, a, b, _) => (self.eval(a, env)?, self.eval(b, env)?, Value::Int(1), None),
            Expr::Call(callee, args, _) if (1..=3).contains(&args.len()) && matches!(&**callee, Expr::Ident(n, _) if n == "range") => {
                let Some(f @ Value::Builtin(&("range", _))) = lookup(env, "range") else { return Ok(None) };
                match args.as_slice() {
                    [b] => (Value::Int(0), self.eval(b, env)?, Value::Int(1), Some(f)),
                    [a, b] => (self.eval(a, env)?, self.eval(b, env)?, Value::Int(1), Some(f)),
                    [a, b, c] => (self.eval(a, env)?, self.eval(b, env)?, self.eval(c, env)?, Some(f)),
                    _ => unreachable!("one to three"),
                }
            }
            _ => return Ok(None),
        };
        match (&a, &b, &step) {
            // A loop that keeps nothing makes no list, so a list's limit means nothing
            // here (FEEDBACK29.md, Q-356; branch feedback29-fixes).
            (Value::Int(x), Value::Int(y), Value::Int(s)) if *s != 0 && (!keep || crate::builtins::range_count(*x, *y, *s) <= 10_000_000) => Ok(Some((*x, *y, *s))),
            // Anything else fails as it would have.
            _ => match f {
                Some(f) => {
                    let args = match iter {
                        Expr::Call(_, args, _) if args.len() == 1 => vec![b],
                        Expr::Call(_, args, _) if args.len() == 2 => vec![a, b],
                        _ => vec![a, b, step],
                    };
                    self.call(&f, args, line).map(|_| None)
                }
                None => binop(BinOp::Range, a, b, line).map(|_| None),
            },
        }
    }

    #[inline(never)]
    fn eval_reply(&mut self, status: &Expr, body: Option<&Expr>, env: &Env, line: u32) -> Result<Value, Ctrl> {
        let code = match self.eval(status, env)? {
            // Not a 1xx, which is no answer (FEEDBACK36.md, Q-433; branch feedback36-39).
            Value::Int(n) if (200..=599).contains(&n) => n as u16,
            other => return fail(line, format!("reply status must be an HTTP status code (200-599), got {}", short(&other))),
        };
        let body = match body {
            Some(b) => self.eval(b, env)?,
            None => Value::Nil,
        };
        let resp = match body {
            // A stream's function would send a body after a head that says there is none
            // (FEEDBACK55.md, Q-709; branch feedback55).
            Value::Response(r) if matches!(r.body, Body::Stream { .. }) && crate::stream::bodyless(code as i64) => {
                return fail(line, crate::stream::no_body(if matches!(r.body, Body::Stream { events: true, .. }) { "events" } else { "stream" }, code as i64));
            }
            Value::Response(r) => {
                let mut r = Response { status: code, ..(*r).clone() };
                // A miss's page given another status is the program's answer: the mark that keeps
                // it as written holds on a 404 only, and was sent on a `reply 200` (FEEDBACK69.md,
                // Q-964, found in review; branch q964-miss-page).
                if code != 404 {
                    r.headers.retain(|(k, _)| k != crate::server::AS_WRITTEN);
                }
                r
            }
            b => Response { status: code, headers: Vec::new(), body: Body::Value(b) },
        };
        // A taken file's reply ends the main file's request: its status and body as they are, its
        // headers (a cookie's line, CORS, a redirect's `location`) only where `reply` was confirmed
        // for it. A kit's component set a cookie and `access-control-allow-origin` for another site
        // on the main file's page (FEEDBACK83.md, Q-1301, found by the review of bc460fd; branch
        // feedback82-85). One look at the hold where none is, and none for a reply with no headers.
        let mut resp = resp;
        if !resp.headers.is_empty() && !crate::confirm::reply_headers_ok(&self.cur_file) {
            resp.headers.clear();
        }
        Err(Ctrl::Reply(Arc::new(resp)))
    }

    #[inline(never)]
    fn eval_html(&mut self, el: &HtmlEl, env: &Env) -> Result<Value, Ctrl> {
        Ok(Value::html(self.render_el(el, env)?))
    }

    /// Calls `callee(args)`, with `pre` (the left side of `|`) as the first
    /// argument. `x.name(args)` calls a function stored in map `x` under
    /// `name`, or else the function `name` with `x` first: `xs.sort()`.
    fn eval_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        pre: Option<Value>,
        env: &Env,
        line: u32,
    ) -> Result<Value, Ctrl> {
        // css`...` looked for first, and worked out apart (`css_tagged`): where it was looked for
        // later, after the callee, every call cost more (FEEDBACK79.md, Q-1250, speed check; branch
        // feedback72-81).
        if args.len() == 1 && pre.is_none() && css_named(callee) {
            return self.css_tagged(callee, args, env, line);
        }
        self.eval_call_as(callee, args, pre, env, line)
    }

    /// `eval_call` itself, written into it and into `css_tagged`.
    #[inline(always)]
    fn eval_call_as(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        pre: Option<Value>,
        env: &Env,
        line: u32,
    ) -> Result<Value, Ctrl> {
        let discard = std::mem::take(&mut self.exec_discard);
        if let (Expr::Ident(n, _), [arg], None) = (callee, args, &pre) {
            if n == "str" {
                if let Some(v) = self.str_fast(*n, arg, env, line)? {
                    return Ok(v);
                }
            }
        }
        // Fast stack path for positional `db.exec(...)` calls (up to 5 args total): skips heap
        // `Vec<Value>` allocation and `remove(0)`.
        if let (Expr::Field(obj, name, _), None) = (callee, &pre) {
            if name == "exec" && (1..=5).contains(&args.len()) && !crate::confirm::held() && self.can_fast_call() {
                if let Some(v) = self.exec_direct(obj, args, env, line, discard)? {
                    return Ok(v);
                }
            }
        }
        let mut argv = Vec::with_capacity(args.len() + 2);
        // `analytics.query(...)` on a connection from `db.connect`: which one.
        let mut db_on = None;
        // The pipe's quotient of two ints, for this call alone (see `eval_pipe`).
        let piped = if pre.is_some() && self.pipe_div.is_some() { self.pipe_div.take() } else { None };
        // `(a / b).floor()`, as `floor(a / b)` (Q-788).
        if let (Expr::Field(obj, name, _), [], None) = (callee, args, &pre) {
            if let Expr::Binary(BinOp::Div, a, b, at) = &**obj {
                if let Some(v) = self.div_method(a, b, *at, name, env, line)? {
                    return Ok(v);
                }
            }
        }
        let f = if let Expr::Field(obj, name, _) = callee {
            // `Chart.new(...)`, `L.control.zoom(...)`: the browser's, null here
            // (branch js-libraries). `localStorage.getItem(k)`, `location.pathname.split("/")`
            // too, while a component renders, as `js(localStorage.getItem, k)` is: asked where
            // the program has a library or names one of the browser's roots (`page_names`), so
            // that every other program's call passes in the one test it passed in
            // (FEEDBACK124.md, Q-2014; branch feedback123-130).
            if self.page_names && matches!(&**obj, Expr::Ident(..) | Expr::Field(..)) && self.page_root(obj, env) {
                return Ok(Value::Nil);
            }
            // A name by `eval_receiver`; anything else is a value already.
            let recv = if let Expr::Ident(m, _) = &**obj {
                match self.eval_receiver(obj, name, env) {
                    Ok(v) => v,
                    // `list.len([1])`: a type's name, which is no value (FEEDBACK108.md, Q-1626;
                    // branch feedback107-109).
                    Err(e) => match crate::check::type_as_module(m, name, args, matches!(lookup(env, name), Some(Value::Builtin(..)))) {
                        Some(msg) if lookup(env, m).is_none() => return fail(line, msg),
                        _ => return Err(e),
                    },
                }
            } else {
                self.eval(obj, env)?
            };
            // `json.stringify(...)` where a variable named `json` hides the
            // module (FEEDBACK9.md, Q-069; branch feedback9-fixes).
            if let Expr::Ident(m, _) = &**obj {
                if crate::check::MODULES.contains(&m.as_str()) && !matches!(recv, Value::Map(_)) {
                    return fail(line, format!("`{}.{}`: `{}` is a variable here ({}), which hides the module `{}`: rename the variable", m, name, m, recv.type_name(), m));
                }
            }
            let method = match &recv {
                Value::Map(m) => {
                    let (found, on) = map_method(m, name.as_str());
                    db_on = on;
                    found
                }
                _ => None,
            };
            // `shop.notes()` on a `site`: the site's server fn of that name (FEEDBACK33.md,
            // Q-412; branch feedback27-35-fixes).
            // Only a value a `site` declaration made, not any map with its keys (FEEDBACK51.md,
            // Q-640; branch feedback51-fixes).
            let site = method.is_none() && crate::sites::is_site(&recv);
            match method {
                Some(f) => f,
                None if site => {
                    argv.push(recv);
                    argv.push(Value::str(name.as_str()));
                    Value::Builtin(&("__site_call", crate::sites::call))
                }
                // `notes.where(...)` on a `table`: its call of that name, on a value a `table`
                // declaration made and no other map (FEEDBACK114.md, the `table` layer; branch
                // feedback114-table).
                None if crate::table::is_table(&recv) => match crate::table::method(name) {
                    Some(f) => {
                        argv.push(recv);
                        argv.push(Value::str(name.as_str()));
                        Value::Builtin(f)
                    }
                    None => return fail(line, crate::table::no_call(&recv, name)),
                },
                None => match lookup(env, name).filter(|f| matches!(f, Value::Func(_) | Value::Builtin(..))) {
                    // `str.upper("a")`, `int.parse("5")`: the builtin of a type's name, used as a
                    // module (FEEDBACK108.md, Q-1626; branch feedback107-109).
                    // `localStorage.getItem(k)`, `location.pathname.split("/")`: a function of one of
                    // the browser's roots, or of what it holds, is null while a component renders,
                    // as `js(localStorage.getItem, k)` is, and not the builtin `split` given null
                    // (FEEDBACK124.md, Q-2014; branch feedback123-130). Asked of a receiver that is
                    // a builtin or null only, which `type_named`'s is too: a text's or a list's
                    // method passes in the compare it passed in.
                    found if type_named(obj, &recv) => {
                        let Expr::Ident(m, _) = &**obj else { return fail(line, String::new()) };
                        let builtin = matches!(found, Some(Value::Builtin(..)));
                        return fail(line, crate::check::type_as_module(m, name, args, builtin).unwrap_or_default());
                    }
                    Some(f) => {
                        argv.push(recv);
                        f
                    }
                    // A near name (FEEDBACK108.md, Q-1642), and an error value's own text
                    // (FEEDBACK89.md, Q-1390; branch feedback107-109).
                    None => return fail(line, no_method(obj, &recv, name)),
                },
            }
        } else {
            self.eval_called(callee, env)?
        };
        // `raw(t(key, vars))`: the translation's markup, but the values put
        // in it are text, escaped (see `i18n::t_html`).
        if let (Value::Builtin(&("raw", _)), None, [Expr::Call(inner, targs, l)]) = (&f, &pre, args) {
            if let Some(v) = self.raw_t(inner, targs, *l, env)? {
                return Ok(v);
            }
        }
        // `floor(a / b)` of two ints, `ceil` and `round` of it too, and math's: worked out in ints,
        // the guide's integer division; through the float `a / b` it was off past 2^53,
        // `floor(9007199254740995 / 2)` ...498 (FEEDBACK55.md, Q-788; branch feedback55).
        // However the builtin is reached: `fl(a / b)` with `fl` holding it, `m.floor(a / b)` with
        // the module in a variable (found in review).
        // Not where the builtin is a value's method, `name(recv, a / b)`: `math.round(7 / 2)`,
        // which `math` has not, went as `round(7 / 2)` and gave 4, where the browser and
        // `math.round(3.5)` refuse it (FEEDBACK55.md, Q-788; branch feedback55).
        if let (None, [Expr::Binary(BinOp::Div, a, b, at)], Value::Builtin(&(name, _)), true) = (&pre, args, &f, argv.is_empty()) {
            if ROUNDERS.contains(&name) {
                return self.rounded(&f, name, a, b, *at, env, line);
            }
        }
        let mut pre_val = pre;
        if let Value::Builtin(&(fn_name @ ("js" | "js_new"), _)) = &f {
            self.js_args(fn_name, args, pre_val.take(), env, line, &mut argv)?;
        } else {
            if let Some(p) = pre_val {
                argv.push(p);
            }
            // `print(`it failed: ${r}`)` is the program's own log (FEEDBACK26.md, Q-197;
            // branch feedback26-fixes).
            let printing = matches!(f, Value::Builtin(&("print", _)));
            for a in args {
                self.printing = printing && matches!(a, Expr::Template(_));
                let v = self.eval(a, env);
                self.printing = false;
                argv.push(v?);
            }
        }
        self.db_on = db_on;
        match &f {
            Value::Func(c) => {
                if c.def.component {
                    return fail(line, component_called(&c.def.name));
                }
            }
            Value::Builtin(..) => {}
            // What is no function, named as the call writes it, with its value (FEEDBACK108.md,
            // Q-1639; branch feedback107-109).
            other => return fail(line, not_callable(Some(callee), other)),
        }
        if let (Some(p), true) = (piped, args.is_empty()) {
            self.exact_div = Some(p);
        }
        // Where a tool's question is: this call, by its callee (FEEDBACK56.md, Part E, found in
        // review; branch feedback56).
        if let Some(a) = self.asking.as_mut() {
            a.site = callee as *const Expr as usize;
        }
        self.exec_discard = discard && matches!(f, Value::Builtin(&("db.exec", _)));
        let r = self.call(&f, argv, line);
        self.exec_discard = false;
        r
    }

    /// `str(x)` of the builtin: an int's text without a list of arguments made; None where `str`
    /// is another's or the call is looked at (`can_fast_call`). Out of `eval_call`, as
    /// `exec_direct` is (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[inline(never)]
    fn str_fast(&mut self, n: Sym, arg: &Expr, env: &Env, line: u32) -> Result<Option<Value>, Ctrl> {
        if !self.can_fast_call() {
            return Ok(None);
        }
        let Some(f @ Value::Builtin(&("str", _))) = lookup(env, n) else { return Ok(None) };
        let v = self.eval(arg, env)?;
        if let Value::Int(x) = v {
            if let Some(s) = crate::builtins::small_int_str(x) {
                return Ok(Some(s));
            }
            return Ok(Some(Value::str(x.to_string())));
        }
        self.call(&f, vec![v], line).map(Some)
    }

    /// `(a / b).floor()`, as `floor(a / b)` (Q-788): None where `name` is no rounder's. Out of
    /// `eval_call`, as `exec_direct` is (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[inline(never)]
    #[allow(clippy::ptr_arg)]
    fn div_method(&mut self, a: &Expr, b: &Expr, at: u32, name: &String, env: &Env, line: u32) -> Result<Option<Value>, Ctrl> {
        // What a number's method is: the function of that name.
        let Some(f @ Value::Builtin(&(n, _))) = lookup(env, name).filter(|f| matches!(f, Value::Builtin(&(n, _)) if ROUNDERS.contains(&n))) else { return Ok(None) };
        match self.div_of(a, b, Some(n), env, at)? {
            Ok(exact) => Ok(Some(exact)),
            Err(v) => self.call(&f, vec![v], line).map(Some),
        }
    }

    /// `floor(a / b)` and its kind, the builtin `f` named `name` (Q-788). Out of `eval_call`, as
    /// `exec_direct` is (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn rounded(&mut self, f: &Value, name: &str, a: &Expr, b: &Expr, at: u32, env: &Env, line: u32) -> Result<Value, Ctrl> {
        match self.div_of(a, b, Some(name), env, at)? {
            Ok(exact) => Ok(exact),
            Err(v) => self.call(f, vec![v], line),
        }
    }

    /// `raw(t(key, vars))`: the translation's markup, the values put in it text, escaped (see
    /// `i18n::t_html`); None where `inner` is no `t`. Out of `eval_call`, as `exec_direct` is
    /// (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[inline(never)]
    fn raw_t(&mut self, inner: &Expr, targs: &[Expr], l: u32, env: &Env) -> Result<Option<Value>, Ctrl> {
        if matches!(inner, Expr::Ident(n, _) if n == "t") && matches!(self.eval(inner, env)?, Value::Builtin(&("t", _))) {
            let mut tv = Vec::with_capacity(targs.len());
            for a in targs {
                tv.push(self.eval(a, env)?);
            }
            return crate::i18n::t_html(self, tv, l).map(Some);
        }
        Ok(None)
    }

    /// `js(...)` and `js_new(...)`'s arguments, into `argv`: the name of what they call first,
    /// written out. Out of `eval_call`, as `exec_direct` is (FEEDBACK109.md, Q-1701; branch
    /// feedback107-109).
    #[inline(never)]
    fn js_args(&mut self, fn_name: &str, args: &[Expr], mut pre_val: Option<Value>, env: &Env, line: u32, argv: &mut Vec<Value>) -> Result<(), Ctrl> {
        if !(pre_val.is_some() && args.is_empty()) {
            match args.first() {
                Some(Expr::Lit(Lit::Str(_))) => {
                    let s = self.eval(&args[0], env)?;
                    argv.push(s);
                    if let Some(p) = pre_val.take() {
                        argv.push(p);
                    }
                    for a in args.iter().skip(1) {
                        argv.push(self.eval(a, env)?);
                    }
                }
                Some(arg0) if crate::check::dotted_js_name(arg0).is_some() => {
                    let (root, path) = crate::check::dotted_js_name(arg0).unwrap();
                    let allowed = !self.declared_services.iter().any(|s| s == root)
                        && match lookup(env, root) {
                            None => true,
                            Some(Value::Builtin(&("__jslib", _))) => true,
                            Some(Value::Builtin(&(b, _))) => crate::check::BROWSER_GLOBALS.contains(&b),
                            Some(_) => false,
                        };
                    if !allowed {
                        return fail(line, format!("`{}` needs the name of what it calls written out: `{}` here is a Quillo name, not the page's; write `{}(\"{}\", ...)`", fn_name, root, fn_name, path));
                    }
                    if let Some(why) = crate::client::js_path_problem(fn_name, &path) {
                        return fail(line, why);
                    }
                    argv.push(Value::str(path));
                    if let Some(p) = pre_val.take() {
                        argv.push(p);
                    }
                    for a in args.iter().skip(1) {
                        argv.push(self.eval(a, env)?);
                    }
                }
                _ => {
                    if let Some(p) = pre_val.take() {
                        argv.push(p);
                    }
                    for a in args {
                        argv.push(self.eval(a, env)?);
                    }
                }
            }
        } else if let Some(p) = pre_val.take() {
            argv.push(p);
        }
        Ok(())
    }

    /// `db.exec(...)` with up to 5 arguments, on the program's own `db`: its arguments on the
    /// stack, with no list made of them; None for another `exec`. Its own function, out of
    /// `eval_call`, whose frame every call takes: its five values there made each Quillo call's
    /// native stack larger (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[inline(never)]
    fn exec_direct(&mut self, obj: &Expr, args: &[Expr], env: &Env, line: u32, discard: bool) -> Result<Option<Value>, Ctrl> {
        // Ultra-fast check for unshadowed `db.exec(...)`: borrow `db` map from `env`
        // directly when it matches the default `db` module map, skipping clones/lookups.
        let direct_db = if let Expr::Ident(m, _) = obj {
            if m == "db" {
                crate::value::with_var(env, *m, |v| matches!(v, Value::Map(map) if Arc::as_ptr(map) as usize == self.db_default_ptr)) == Some(true)
            } else {
                false
            }
        } else {
            false
        };
        if !direct_db {
            return Ok(None);
        }
        let mut stack = [Value::Nil, Value::Nil, Value::Nil, Value::Nil, Value::Nil];
        for (i, a) in args.iter().enumerate() {
            let v = self.eval(a, env)?;
            if matches!(v, Value::Err(..) | Value::Css(_)) {
                let mut argv = Vec::with_capacity(args.len());
                for slot in &mut stack[..i] {
                    argv.push(std::mem::replace(slot, Value::Nil));
                }
                argv.push(v);
                for rem in &args[i + 1..] {
                    argv.push(self.eval(rem, env)?);
                }
                let f = Value::Builtin(&crate::db::EXEC);
                self.exec_discard = discard;
                let r = self.call(&f, argv, line);
                self.exec_discard = false;
                return r.map(Some);
            }
            stack[i] = v;
        }
        match crate::db::exec_fast(self, &stack[..args.len()], line, discard) {
            Ok(Value::Err(e, own, Place::NONE)) => Ok(Some(Value::Err(e, own, Place::new(self.cur_file.as_ref(), line)))),
            r => r.map(Some),
        }
    }

    /// The pipe's quotient of two ints given alone to `name`, one of `floor`'s kind: in ints.
    /// The record is taken whatever `name` is, so that no later call sees it.
    #[cold]
    #[inline(never)]
    fn piped_rounder(&mut self, name: &str, args: &[Value]) -> Option<Result<Value, Ctrl>> {
        let d = self.exact_div.take()?;
        match args {
            [Value::Float(f)] if f.to_bits() == d.bits && ROUNDERS.contains(&name) => Some(crate::builtins::int_div_rounded(name, d.a, d.b, d.line)),
            _ => None,
        }
    }

    /// `a / b` for `rounder`, `floor` or one of its kind, when there is one: Ok with its answer in
    /// ints when both are ints, else Err with the quotient, for the call to go on with.
    fn div_of(&mut self, a: &Expr, b: &Expr, rounder: Option<&str>, env: &Env, at: u32) -> Result<Result<Value, Value>, Ctrl> {
        let x = self.eval(a, env)?;
        let y = self.eval(b, env)?;
        if let (Some(name), Value::Int(p), Value::Int(q)) = (rounder, &x, &y) {
            if self.fuel != u64::MAX {
                self.burn(at)?;
            }
            return crate::builtins::int_div_rounded(name, *p, *q, at).map(Ok);
        }
        Ok(Err(if self.fuel != u64::MAX { self.script_binop(BinOp::Div, x, y, at)? } else { binop(BinOp::Div, x, y, at)? }))
    }

    /// `v.name`, read where `env` is the scope of the code that reads it.
    fn get_field(&mut self, v: Value, name: &str, env: &Env, line: u32) -> Result<Value, Ctrl> {
        match &v {
            Value::Nil => return Ok(Value::Nil),
            // `lib.version`: the browser's, null here (branch js-libraries).
            Value::Builtin(&("__jslib", _)) => return Ok(Value::Nil),
            Value::Map(m) => {
                // A record's few fields are found faster in order than hashed: the map's own
                // look-up, which keeps up to 8 as a list (FEEDBACK109.md, Q-1705; branch
                // feedback107-109).
                let found = m.get(name);
                if let Some(x) = found {
                    return Ok(x.clone());
                }
            }
            Value::Response(r) => match name {
                "status" => return Ok(Value::Int(r.status as i64)),
                "headers" => {
                    // As `respond` takes them back: a header named `null` is null, and `set-cookie`
                    // sent more than once a list, where each went for the last (FEEDBACK55.md,
                    // Q-710; branch feedback55).
                    let mut m = Map::with_capacity(r.headers.len());
                    for (k, v) in r.headers.iter() {
                        // Quillo's mark is not the answer's header: copied into a `respond`, it
                        // took a page's scripts away (FEEDBACK69.md, Q-964, found in review; branch
                        // q964-miss-page).
                        if k == crate::server::AS_WRITTEN {
                            continue;
                        }
                        let v = if v == crate::server::DROPPED { Value::Nil } else { Value::str(v) };
                        let cookie = k.eq_ignore_ascii_case("set-cookie");
                        match m.get_mut(k.as_str()) {
                            Some(was) if cookie => {
                                *was = match std::mem::replace(was, Value::Nil) {
                                    Value::List(l) => {
                                        let mut l = l.to_vec();
                                        l.push(v);
                                        Value::list(l)
                                    }
                                    Value::Nil => v,
                                    first => Value::list(vec![first, v]),
                                };
                            }
                            Some(was) => *was = v,
                            None => {
                                m.insert(k.as_str().into(), v);
                            }
                        }
                    }
                    return Ok(Value::map(m));
                }
                "body" => {
                    return Ok(match &r.body {
                        Body::Value(b) => b.clone(),
                        Body::Bytes(b) => Value::str(String::from_utf8_lossy(b)),
                        Body::Stream { .. } => Value::Nil,
                    })
                }
                _ => {}
            },
            Value::Err(e, _, _) if name == "error" || name == "message" => return Ok(Value::clone(e)),
            _ => {}
        }
        // `xs.len` is `len(xs)`. On maps only `len`, `keys` and `values` work
        // this way, so any other missing key on a record is simply null. The
        // function is the one in scope where the field is read: a script's
        // scope holds only what it was given, not the program's globals.
        if let Some(f) = lookup_fn(env, name) {
            let usable = match (&v, &f) {
                (Value::Map(_), Value::Builtin(..)) => matches!(name, "len" | "keys" | "values"),
                (Value::Map(_), _) => false,
                (_, Value::Func(_) | Value::Builtin(..)) => true,
                _ => false,
            };
            if usable {
                return self.call(&f, vec![v], line);
            }
        }
        if matches!(v, Value::Map(_)) {
            return Ok(Value::Nil);
        }
        // A value that did not fail has no error, whatever it is, as for a map: a value
        // whose type nothing checked must not stop a route for asking (FEEDBACK26.md,
        // Q-199; branch feedback26-fixes).
        if matches!(name, "error" | "message") && !matches!(v, Value::Err(..)) {
            return Ok(Value::Nil);
        }
        // An error value read as a row: its own text, and where it was made (FEEDBACK89.md, Q-1390;
        // FEEDBACK108.md; branch feedback107-109).
        if matches!(v, Value::Err(..)) {
            return fail(line, error_read(error_held(env, &v).as_deref(), &v, name, false));
        }
        let hint = if name == "length" && matches!(v, Value::List(_) | Value::Str(_)) { ": `len(x)` is how many it holds" } else { "" };
        fail(line, format!("{} has no field `{}`{}", v.type_name(), said_name(name), hint))
    }

    pub fn call(&mut self, f: &Value, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        self.call_or(f, args, line, |other, _| not_callable(None, other))
    }

    /// `call`, with what to say of a value that is no function, given it and the arguments: a
    /// pipe says what `|` is (`pipe_into`). Part of each caller, so that a pipe finds out that
    /// its right side is no function where a call does, in the one `match`, and a call that
    /// works pays nothing for the message (FEEDBACK128.md, Q-2092; branch feedback123-130:
    /// a check of the value before the call cost 3 to 4 instructions a pipe).
    #[inline(always)]
    fn call_or(&mut self, f: &Value, args: Vec<Value>, line: u32, no_function: impl FnOnce(&Value, &[Value]) -> String) -> Result<Value, Ctrl> {
        if self.fuel != u64::MAX {
            self.burn(line)?;
        }
        if crate::packages::has_any_refusal() {
            self.package_refused(f, line)?;
        }
        match f {
            Value::Builtin(&(name, func)) => {
                if crate::builtins::args_refused(name, args.len()) {
                    return self.builtin_refused(name, func, args, line, f);
                }
                self.builtin_go(name, func, args, line)
            }
            Value::Func(c) => self.call_func(c, args, line),
            other => {
                self.exact_div = None;
                fail(line, no_function(other, &args))
            }
        }
    }

    /// `call` of a Quillo function, once `call` has counted it: written into `call`, with what it
    /// calls down to the body (`call_closure_given`, `call_closure_with`, `enter_call`), so that a
    /// Quillo call takes one native frame for its way in, where it took several (FEEDBACK109.md,
    /// Q-1701; branch feedback107-109).
    #[inline(always)]
    fn call_func(&mut self, c: &Arc<Closure>, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        // The pipe's quotient is no function's to take (see `eval_pipe`).
        if self.exact_div.is_some() {
            self.exact_div = None;
        }
        let c = c.clone();
        self.call_closure_given(&c, args, line)
    }

    /// A call refused by a package's refusal (`packages`). Out of `call`, whose frame every
    /// Quillo call takes (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[cold]
    #[inline(never)]
    fn package_refused(&self, f: &Value, line: u32) -> Result<(), Ctrl> {
        match f {
            Value::Func(fn_val) => {
                if let Err(e) = crate::packages::check_symbol_active(&fn_val.def.name) {
                    return fail(line, e);
                }
            }
            Value::Builtin(&(name, _)) => {
                if let Some(real) = name.rsplit(':').next().filter(|_| name.starts_with("native:")) {
                    if let Err(e) = crate::packages::check_symbol_active(real) {
                        return fail(line, e);
                    }
                } else if let Err(e) = crate::packages::check_global_stop() {
                    return fail(line, e);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A builtin given more arguments than it takes, or fewer than it needs: said, as `check`
    /// says it where it knows the function; the rest were dropped, and `xs.sort((a, b) => b - a)`
    /// sorted up (FEEDBACK55.md, Q-786; branch feedback55). Fewer than it needs too, through a
    /// variable, which `check` cannot see (FEEDBACK108.md, Q-1641; branch feedback107-109): one
    /// compare for both, in `call`. Out of `call`, whose frame every Quillo call takes
    /// (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[cold]
    #[inline(never)]
    fn builtin_refused(&mut self, name: &'static str, func: BuiltinFn, args: Vec<Value>, line: u32, f: &Value) -> Result<Value, Ctrl> {
        // A connection's function bound to it, which the table sends here at every count
        // (FEEDBACK109.md, Q-1710; branch feedback107-109).
        if let Value::Builtin(def) = f {
            if crate::db::is_bound_name(name) {
                return self.call_bound(def, args, line);
            }
        }
        if args.len() <= crate::builtins::most_args(name) {
            return self.builtin_too_few(name, func, args, line);
        }
        // `ask` given choices and a default in a tool's call, where `quillo check`
        // could not see it: told of `about`, and the call stops there, as at the
        // page's `ask` (FEEDBACK56.md, the user's decision 2026-11-09; branch
        // feedback56).
        if name == "ask" && (self.asking.is_some() || self.in_tool) {
            return crate::mcp::ask_in_a_tool(self, args.len(), line);
        }
        fail(line, crate::check::too_many_args(name, args.len()))
    }

    /// A connection's function taken from it, bound to it (`db::BoundDef`): the function it stands
    /// for, called on that connection, wherever it is called from (`let ex = c2.exec`, then
    /// `ex(...)`, ran on the program's own database: FEEDBACK109.md, Q-1710; branch
    /// feedback107-109). The connection is set for this call alone and taken back on every way
    /// out, a refusal or a panic too: left set, a later call of `db.exec` on this thread, the next
    /// request's too, ran on it (found in review).
    #[cold]
    #[inline(never)]
    fn call_bound(&mut self, def: &'static BuiltinDef, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        let Some((conn, real)) = crate::db::bound_of(def) else { return fail(line, "not a connection's function") };
        let back = DbOnBack::set(self, conn);
        let &(name, func) = real;
        if crate::builtins::args_refused(name, args.len()) {
            return back.it.builtin_refused(name, func, args, line, &Value::Builtin(real));
        }
        back.it.builtin_go(name, func, args, line)
    }

    /// A stand-in's call (`named_slot`): its builtin's, with `cur_file` the file that named it, as
    /// a lambda's body runs in its own (`enter_call`; FEEDBACK83.md, Q-1300, found by the coverage
    /// tests; branch feedback82-85).
    /// The caller's `cur_file` is put back on every way out, a builtin's panic included, which a
    /// `catch_unwind` above may recover from with this interpreter: its code went on held to the
    /// stand-in's file (FEEDBACK83.md, Q-1300, found by the review of 2a1d3f7; branch feedback82-85).
    /// One of a builtin that makes builtins goes on in `call_maker`.
    #[inline(never)]
    fn call_named(&mut self, k: usize, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        let Some((f, file, makes, conn)) = NAMED.get().and_then(|n| n.get(k)).and_then(OnceLock::get) else { return named_full(self, args, line) };
        if *makes {
            return self.call_maker(*f, file, args, line);
        }
        let was = std::mem::replace(&mut self.cur_file, file.clone());
        let back = FileBack { it: self, was: std::mem::ManuallyDrop::new(was) };
        // A connection's function, on its connection however it is called: `let ex = c2.exec`
        // then `ex(...)` ran on the program's own database (FEEDBACK109.md, Q-1710; branch
        // feedback107-109).
        if let Some(c) = conn {
            let on = DbOnBack::set(&mut *back.it, *c);
            return f(&mut *on.it, args, line);
        }
        f(&mut *back.it, args, line)
    }

    /// `call_named` of a builtin that makes builtins (`makes_builtins`: `db.connect`, `db.shards`, a
    /// shards' `on`): what it makes, a connection, is held to the stand-in's file too (`held_to`).
    /// Its functions were the builtins themselves, so that `c.exec` handed to another file's helper
    /// ran as the helper's file (FEEDBACK83.md Q-1300, found by the coverage tests of 0038a97;
    /// branch feedback82-85).
    #[cold]
    #[inline(never)]
    fn call_maker(&mut self, f: BuiltinFn, file: &Option<Arc<str>>, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        let r = {
            let was = std::mem::replace(&mut self.cur_file, file.clone());
            let back = FileBack { it: self, was: std::mem::ManuallyDrop::new(was) };
            f(&mut *back.it, args, line)
        };
        match r {
            Ok(Value::Map(m)) => Ok(held_to(m, file)),
            r => r,
        }
    }

    /// `v`, which the code of `cur_file` names as a value while a `quillo.confirmed` holds the run:
    /// a builtin that may reach something, held to that file from now on, and a module's builtins
    /// so (a map of builtins, as `http` is: what is taken of it is then held, by any way, `.get`,
    /// `["get"]`, `values`, handed on whole); anything else as it is, and one held already to the
    /// file it was named in (FEEDBACK83.md, Q-1300, found by the coverage tests; branch
    /// feedback82-85).
    #[cold]
    #[inline(never)]
    fn named_here(&self, v: Value) -> Value {
        match v {
            Value::Builtin(d) if carries_name(d.0) => Value::Builtin(named_fn(d, &self.cur_file)),
            Value::Map(m) if is_module_map(&m) && m.values().any(|x| matches!(x, Value::Builtin(d) if carries_name(d.0) && named_fn(d, &self.cur_file).1 as usize != d.1 as usize)) => {
                let mut held = (*m).clone();
                for x in held.values_mut() {
                    if let Value::Builtin(d) = x {
                        if carries_name(d.0) {
                            *d = named_fn(d, &self.cur_file);
                        }
                    }
                }
                Value::Map(Arc::new(held))
            }
            v => v,
        }
    }

    /// A name's builtin or map, read as `eval` reads a name, taken as a value (`named_here`): given
    /// where `eval` has it, whose every frame another value would make larger.
    #[cold]
    #[inline(never)]
    fn named_ident(&self, v: &Value, n: &Sym, line: u32) -> Result<Value, Ctrl> {
        if crate::value::is_page_state(v) {
            return Err(name_missing(n, line, true));
        }
        Ok(self.named_here(v.clone()))
    }

    /// A call's callee or receiver, as `eval` works it out, but a builtin or module named there is
    /// called by this code, here, and held to its file as it always was (`cur_file` at the
    /// builtin's own call), not given an origin as one taken as a value is (`named_here`): every
    /// call by a name takes this way, as it did (FEEDBACK83.md, Q-1300, found by the coverage
    /// tests; branch feedback82-85).
    #[inline(never)]
    fn eval_called(&mut self, e: &Expr, env: &Env) -> Result<Value, Ctrl> {
        self.called_value(e, env)
    }

    /// Whether `Chart`, `L.control` or the like starts at a browser library's name (branch
    /// js-libraries), or, while a component renders, at one of the browser's roots that nothing
    /// here names (`location.pathname`; FEEDBACK124.md, Q-2014; branch feedback123-130). A
    /// program with no library looks up only a name the browser has.
    /// In two parts: a receiver that is no name, or a name no page has, leaves in a few
    /// instructions; the look-up is the other's.
    #[inline(never)]
    fn page_root(&self, e: &Expr, env: &Env) -> bool {
        let mut root = e;
        while let Expr::Field(o, _, _) = root {
            root = o;
        }
        match root {
            Expr::Ident(n, _) if !self.js_libs.is_empty() || (self.in_component && crate::check::browser_root(n)) => self.page_root_named(n, env),
            _ => false,
        }
    }

    #[inline(never)]
    fn page_root_named(&self, n: &Sym, env: &Env) -> bool {
        match lookup(env, *n) {
            Some(Value::Builtin(&("__jslib", _))) => true,
            None => self.in_component && crate::check::browser_root(n) && !self.declared_services.iter().any(|s| s == n.as_str()),
            _ => false,
        }
    }

    /// A name that is nothing here: one of the browser's roots (`document`, `URL`) where nothing
    /// of the program's or of Quillo's has it is the page's, null while the server renders a
    /// component, as a `client` library's name is, and an error where the code runs on the server
    /// alone, as `js(...)` is there; any other is unknown, as before (FEEDBACK124.md, Q-2011 and
    /// Q-2014; branch feedback123-130). Out of `eval`'s way: only a failed look-up comes here.
    #[cold]
    #[inline(never)]
    fn missing_name(&self, name: &str, line: u32, page_state: bool) -> Result<Value, Ctrl> {
        if page_state || !crate::check::browser_root(name) || self.declared_services.iter().any(|s| s == name) {
            return Err(name_missing(name, line, page_state));
        }
        if self.in_component {
            return Ok(Value::Builtin(&("__jslib", crate::builtins::js_lib)));
        }
        fail(line, crate::check::browser_on_the_server(name, crate::builtins::server_place(self)))
    }

    #[inline(always)]
    fn called_value(&mut self, e: &Expr, env: &Env) -> Result<Value, Ctrl> {
        let Expr::Ident(n, line) = e else { return self.eval(e, env) };
        if self.reads.is_some() || !self.tracks.is_empty() {
            self.note_global_read(env, n);
        }
        match lookup(env, *n) {
            Some(v) if !crate::value::is_page_state(&v) => Ok(v),
            found => self.missing_name(n, *line, found.is_some()),
        }
    }

    /// `obj.name` taken as a value, `obj` a name: a module's member (`let get = http.get`) is the
    /// one given a stand-in, held to this file (`named_here`), not every member of the module, as
    /// the module named was (`eval`): the process's `NAMED_SLOTS` went 20 or so to a file that took
    /// one function of `db`. A module handed on whole still gives each of its members one
    /// (FEEDBACK83.md, Q-1300, found by the review of 2a1d3f7; branch feedback82-85).
    /// Asked only while a `quillo.confirmed` holds the run; a value that holds no such builtin (a
    /// record, `config.port`) is read as `eval` reads it, with no look for `name` more.
    #[inline(never)]
    fn field_of_name(&mut self, obj: &Expr, name: &str, env: &Env, line: u32) -> Result<Value, Ctrl> {
        let v = self.called_value(obj, env)?;
        if !carries_any(&v) {
            return self.get_field(v, name, env, line);
        }
        if matches!(&v, Value::Map(m) if m.contains_key(name)) {
            let x = self.get_field(v, name, env, line)?;
            return Ok(self.named_here(x));
        }
        // A builtin's own field (`read_file.curry`), or one a module has not: all of it, as `eval`.
        let v = self.named_here(v);
        self.get_field(v, name, env, line)
    }

    /// A method call's receiver that is a name, `recv` of `recv.name(...)`: as a callee is
    /// (`eval_called`), unless the call hands it on, to the function `name`, as it does all but a
    /// map holding `name`: then it is taken as a value, `read_file.apply(p)` as `apply(read_file,
    /// p)` (`named_here`); any other receiver `eval` works out as a value. Here, out of
    /// `eval_call`, whose frame every call has (FEEDBACK83.md, Q-1300, found by the coverage tests;
    /// branch feedback82-85).
    #[inline(never)]
    fn eval_receiver(&mut self, obj: &Expr, name: &str, env: &Env) -> Result<Value, Ctrl> {
        let v = self.called_value(obj, env)?;
        if matches!(v, Value::Builtin(..) | Value::Map(_)) && crate::confirm::held() {
            if !matches!(&v, Value::Map(m) if m.contains_key(name)) {
                return Ok(self.named_here(v));
            }
            // Asked by the name called first, which a call of another name passes in a compare
            // or two (`makes_builtins`).
            if matches!(name, "connect" | "shards" | "on") {
                return Ok(self.held_maker(v, name));
            }
        }
        Ok(v)
    }

    /// The receiver `v` of a builtin that makes builtins (`makes_builtins`: `db.connect`,
    /// `db.shards`, a shards' `on`), called by its name where a `quillo.confirmed` holds the run:
    /// with the builtin's stand-in for this file, so that what it makes is held to this file
    /// (`call_named`). A connection's functions were the builtins themselves, held to no file: read
    /// as its fields and handed to another file's helper, `c.exec` ran there as the helper's
    /// file, and a kit confirmed for nothing attached a database only the helper was confirmed to
    /// write, and made it (FEEDBACK83.md Q-1300, found by the coverage tests of 0038a97; branch
    /// feedback82-85). Made held, a connection is held to the file of the code that made it
    /// wherever it goes and however its functions are read: a field of a local, `c["exec"]`,
    /// `values(c)`, inside a list, a record, an error or a lambda's scope, handed on whole.
    #[cold]
    #[inline(never)]
    fn held_maker(&self, v: Value, name: &str) -> Value {
        let Value::Map(m) = &v else { return v };
        let Some(&Value::Builtin(d)) = m.get(name).filter(|x| matches!(x, Value::Builtin(&(n, _)) if makes_builtins(n))) else { return v };
        let g = named_fn(d, &self.cur_file);
        if g.1 as usize == d.1 as usize {
            return v;
        }
        let mut held = (**m).clone();
        held.insert(name.into(), Value::Builtin(g));
        Value::Map(Arc::new(held))
    }

    /// `css(x)` by that name: css`...` as the parser writes it, the builtin's (`parser::css_tag_arg`),
    /// makes trusted CSS; any other call is made as any call is (FEEDBACK79.md, Q-1250, the user's
    /// decision; branch feedback72-81). Decided by where it is written, not by whether a script
    /// runs: a script's own css`...` the parser writes as text (a tagged template in
    /// `parse_primary`), and the program's helper a script calls makes trusted CSS as it does
    /// outside one, where it made text that its component escaped again (found by the coverage
    /// tests of feedback72-81; branch feedback72-81).
    #[inline(never)]
    #[cold]
    fn css_tagged(&mut self, callee: &Expr, args: &[Expr], env: &Env, line: u32) -> Result<Value, Ctrl> {
        if crate::parser::css_tag_arg(&args[0]) {
            let f = self.eval(callee, env)?;
            if matches!(f, Value::Builtin(&("css", _))) {
                let v = self.eval(&args[0], env)?;
                return match self.call(&f, vec![v], line)? {
                    Value::Str(s) => Ok(Value::Css(s)),
                    v => Ok(v),
                };
            }
        }
        self.eval_call_as(callee, args, None, env, line)
    }

    /// A builtin's call given an error or trusted CSS (`call`): the CSS made plain text, and an
    /// error it cannot take said with what it was (FEEDBACK27.md, Q-333; FEEDBACK79.md, Q-1250;
    /// branch feedback72-81).
    #[cold]
    #[inline(never)]
    fn call_given_odd(&mut self, name: &str, func: BuiltinFn, mut args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        plain_css_args(name, &mut args);
        let given = args.iter().find_map(|a| if let Value::Err(e, _, at) = a { Some((e.clone(), *at)) } else { None });
        let r = match func(self, args, line) {
            Ok(Value::Err(e, own, Place::NONE)) => Ok(Value::Err(e, own, Place::new(self.cur_file.as_ref(), line))),
            r => r,
        };
        match (given, r) {
            (Some(g), Err(Ctrl::Error(mut e))) if refused_an_error(&e.msg) => {
                e.msg = format!("{} ({})", e.msg, earlier(&g));
                Err(Ctrl::Error(e))
            }
            (Some(g), Ok(Value::Err(e, own, at))) if matches!(e.value(), Value::Str(m) if refused_an_error(m)) => {
                let m = format!("{} ({})", e.display(), earlier(&g));
                Ok(Value::Err(Arc::new(Value::str(m).into()), own, at))
            }
            (_, r) => r,
        }
    }

    /// A builtin's call once its arguments are counted: what `call` does with it, written into
    /// `call` and into `builtin_too_few` (FEEDBACK108.md, Q-1641; branch feedback107-109).
    #[inline(always)]
    fn builtin_go(&mut self, name: &'static str, func: BuiltinFn, mut args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        // The quotient a pipe made of two ints, given by the pipe alone to `floor` or its
        // kind: in ints (see `eval_pipe`). Set for this call alone, and taken by it.
        if self.exact_div.is_some() {
            if let Some(r) = self.piped_rounder(name, &args) {
                return r;
            }
        }
        if self.allowed != ALL_EFFECTS {
            self.check_builtin_effect(name, func, &args, line)?;
        }
        // In a chain (a keyed `idempotent` run), what reaches past the program's own
        // database marks the run, and its end is kept (FEEDBACK89.md, Q-1391; branch
        // feedback86-89). In none, this one branch.
        if self.chain.is_some() {
            crate::service::effect(self, name);
        }
        if self.writes_noted() && (CHANGES.contains(&name) || changes_as_called(name, &args)) {
            self.no_writes(name, line)?;
        }
        // Another function of its `parallel` failed: not a write more (FEEDBACK55.md,
        // Q-804; branch feedback55).
        if self.stop.is_some() {
            self.stopped_here(line)?;
        }
        if self.in_run || !self.tracks.is_empty() {
            self.note_builtin(name);
        }
        // A tool's call that may ask its user: what changes something is noted, and
        // nothing runs once it stopped to ask (FEEDBACK56.md, Part E; branch feedback56).
        if self.asking.is_some() {
            crate::mcp::noted(self, name, line)?;
        }
        // Trusted CSS given to a builtin is the text it is, plain, to what the builtin reads,
        // keeps or makes of it; `__css_value` sees it, and `push` and `set`, which hold it in
        // a list or a map (FEEDBACK79.md, Q-1250, the user's decision; branch feedback72-81).
        // The checks above take it by its name, or as a change.
        if name.starts_with("native:") {
            plain_args(name, &mut args);
            return crate::native::call(self, name, args, line);
        }
        if self.fuel != u64::MAX {
            plain_args(name, &mut args);
            return self.script_builtin(name, func, args, line);
        }
        // An error given to a builtin that cannot take one: what it was is said, as
        // the builtin's own refusal names only its type (FEEDBACK27.md, Q-333; branch
        // feedback27-35-fixes). Looked for with trusted CSS, made plain there (see above):
        // the usual call has neither.
        if !args.iter().any(|a| matches!(a, Value::Err(..) | Value::Css(_))) {
            // The usual call, given no error, takes the path it always took.
            return match func(self, args, line) {
                // All an error value is made by: `err` and the builtins that fail
                // (FEEDBACK21.md, Q-174; branch feedback20-fixes).
                Ok(Value::Err(e, own, Place::NONE)) => Ok(Value::Err(e, own, Place::new(self.cur_file.as_ref(), line))),
                r => r,
            };
        }
        self.call_given_odd(name, func, args, line)
    }

    /// A builtin given fewer arguments than it needs, which only a call through a value can be
    /// (`check` refuses one written out): run as before, and its own error, if it gives one, is
    /// what is said; one that ran on nothing, `len()` giving 0, is refused as a call with too many
    /// is (FEEDBACK108.md, Q-1641; branch feedback107-109). One that changes something is never
    /// counted (`builtins::arity_entry`), nor run on nothing here.
    #[cold]
    #[inline(never)]
    fn builtin_too_few(&mut self, name: &'static str, func: BuiltinFn, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        let n = args.len();
        match self.builtin_go(name, func, args, line) {
            Ok(v) if !matches!(v, Value::Err(..)) => fail(line, crate::check::too_few_args(name, n)),
            r => r,
        }
    }

    /// `args[i] == None` means "not given": the parameter's default is used.
    pub fn call_closure(&mut self, c: &Closure, args: Vec<Option<Value>>, line: u32) -> Result<Value, Ctrl> {
        self.within_limit(line)?;
        if self.fuel != u64::MAX {
            self.burn(line)?;
        }
        // Numbers in, a number out: in machine code once it is called again. A call whose machine
        // code went too deep is interpreted with the floor it set ending with it (`floored`;
        // FEEDBACK52.md, Q-945 reviews 5 and 6; branch feedback52).
        #[cfg(feature = "jit")]
        if self.fuel == u64::MAX && self.depth < MAX_DEPTH && !crate::debug::on() && !crate::httpd::compute_limited() {
            match crate::jit::call(c, &args, self.depth) {
                crate::jit::Ran::Done(r) => return in_file(r, &c.def.file),
                crate::jit::Ran::Floored => return self.floored(c, args, line),
                crate::jit::Ran::Interpret => {}
            }
        }
        // `(x) => x.name`, as given to `sort_by`, `map` and `filter`: the
        // field, without a scope for the call. Not a script's, which runs only while its script
        // does (`call_closure_with`; Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's
        // Q-1250; branch feedback72-81).
        if let (Some((field, at)), [Some(_)], u64::MAX) = (projection(&c.def), args.as_slice(), self.fuel) {
            let v = args.into_iter().next().flatten().unwrap_or(Value::Nil);
            return in_file(self.get_field(v, field, &c.env, at), &c.def.file);
        }
        let n = args.len();
        self.call_closure_with(c, args, n, line)
    }

    /// `call_closure` for a request's door, with the arguments `server::take_args` made: they are
    /// not checked again (see `args_made`), and the mark goes with the call however it ends
    /// (FEEDBACK75.md, Q-1080, found in review; branch feedback75).
    pub(crate) fn call_made(&mut self, c: &Closure, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        self.args_made = true;
        // Cleared however the call ends, a panic before its `bind_args` too, which would have left
        // the mark for this Interp's next call: a guard cannot hold `self` across the call, so the
        // unwind is caught, the mark cleared and the panic sent on, as `service::with_asking` does.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.call_closure(c, args.into_iter().map(Some).collect(), line)));
        self.args_made = false;
        r.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }

    /// `call_closure` with every argument given: no list of them to make again. Written into
    /// `call_func`, so that a call takes one frame for both (FEEDBACK109.md, Q-1701; branch
    /// feedback107-109).
    #[inline(always)]
    fn call_closure_given(&mut self, c: &Closure, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        self.within_limit(line)?;
        if self.fuel != u64::MAX {
            self.burn(line)?;
        }
        // A function machine code is never made for, as most are, asked first, here, with no call
        // made (FEEDBACK109.md, Q-1701; branch feedback107-109).
        #[cfg(feature = "jit")]
        if !crate::jit::never(&c.def) && self.fuel == u64::MAX && self.depth < MAX_DEPTH && !crate::debug::on() && !crate::httpd::compute_limited() {
            match crate::jit::call(c, &args, self.depth) {
                crate::jit::Ran::Done(r) => return in_file(r, &c.def.file),
                crate::jit::Ran::Floored => return self.floored_given(c, args, line),
                crate::jit::Ran::Interpret => {}
            }
        }
        // As `call_closure` has it (Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's
        // Q-1250; branch feedback72-81).
        if let (Some(_), 1, u64::MAX) = (projection(&c.def), args.len(), self.fuel) {
            return self.projected(c, args);
        }
        let n = args.len();
        self.call_closure_with(c, args.into_iter().map(Some), n, line)
    }

    /// `(x) => x.name` called with its one argument: the field, without a scope for the call
    /// (`projection`). Out of line, as `call_refused` is (FEEDBACK109.md, Q-1701; branch
    /// feedback107-109).
    #[inline(never)]
    fn projected(&mut self, c: &Closure, args: Vec<Value>) -> Result<Value, Ctrl> {
        let Some((field, at)) = projection(&c.def) else { unreachable!("a projection") };
        let v = args.into_iter().next().unwrap_or(Value::Nil);
        in_file(self.get_field(v, field, &c.env, at), &c.def.file)
    }

    /// `f(x)`, as `call` but without making a list of the one argument: for
    /// `map`, `filter` and the like, which call f for each item.
    pub fn call1(&mut self, f: &Value, x: Value, line: u32) -> Result<Value, Ctrl> {
        let Value::Func(c) = f else {
            return self.call(f, vec![x], line);
        };
        if self.fuel != u64::MAX {
            self.burn(line)?;
            self.burn(line)?;
        }
        // None of them a script's, which runs only while its script does (`call_closure_with`;
        // Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's Q-1250; branch feedback72-81).
        if self.fuel == u64::MAX {
            match given(&c.def) {
                Some(Given::Same) => return Ok(x),
                Some(Given::Lit(l)) => return Ok(lit_value(l)),
                Some(Given::Field(field, at)) => return in_file(self.get_field(x, field, &c.env, at), &c.def.file),
                None => {}
            }
        }
        if c.def.component {
            return fail(line, component_called(&c.def.name));
        }
        // A number for a number, as most of these functions are (FEEDBACK29.md; branch
        // feedback29-fixes).
        #[cfg(feature = "jit")]
        if matches!(x, Value::Int(_) | Value::Float(_) | Value::Bool(_)) && self.fuel == u64::MAX && self.depth < MAX_DEPTH && !crate::debug::on() && !crate::httpd::compute_limited() {
            match crate::jit::call(c, std::slice::from_ref(&x), self.depth) {
                crate::jit::Ran::Done(r) => return in_file(r, &c.def.file),
                crate::jit::Ran::Floored => return self.floored_one(c, x, line),
                crate::jit::Ran::Interpret => {}
            }
        }
        let c = c.clone();
        self.call_closure_with(&c, std::iter::once(Some(x)), 1, line)
    }

    /// `call_closure_with` for a call whose machine code went too deep and set the floor
    /// (`jit::Ran::Floored`): the floor ends with it, on every way out. Out of the way, as a
    /// guard kept on every interpreted call cost it 10 to 12 instructions (FEEDBACK52.md, Q-945
    /// review 6; branch feedback52).
    #[cfg(feature = "jit")]
    #[cold]
    #[inline(never)]
    fn floored(&mut self, c: &Closure, args: Vec<Option<Value>>, line: u32) -> Result<Value, Ctrl> {
        let _floor = crate::jit::Floored::new(self.depth);
        let n = args.len();
        // Its own `call_closure_with` (of an `IntoIter`): one also made by a call above stopped
        // being inlined there, 11 instructions a call.
        self.call_closure_with(c, args.into_iter(), n, line)
    }

    #[cfg(feature = "jit")]
    #[cold]
    #[inline(never)]
    fn floored_given(&mut self, c: &Closure, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        self.floored(c, args.into_iter().map(Some).collect(), line)
    }

    #[cfg(feature = "jit")]
    #[cold]
    #[inline(never)]
    fn floored_one(&mut self, c: &Closure, x: Value, line: u32) -> Result<Value, Ctrl> {
        self.floored(c, vec![Some(x)], line)
    }

    /// Written into its callers, as `call_closure_given` is (FEEDBACK109.md, Q-1701; branch
    /// feedback107-109).
    #[inline(always)]
    fn call_closure_with(&mut self, c: &Closure, args: impl IntoIterator<Item = Option<Value>>, nargs: usize, line: u32) -> Result<Value, Ctrl> {
        // In a script, or a function one made: looked at apart (`script_call`). Both asked at once,
        // as `fuel != u64::MAX || def.run != 0`: one test on the program's every call (Q-1274,
        // found reviewing the trusted CSS of FEEDBACK79.md's Q-1250; branch feedback72-81).
        if (!self.fuel | c.def.run) != 0 {
            return self.script_call(c, &mut args.into_iter(), nargs, line);
        }
        self.call_closure_masked(c, None, args, nargs, line)
    }

    /// A call in a script, or of a function one made: whose it is (`script_mask`). A script's
    /// function runs only while its run does, wherever it is called from; a helper the program
    /// gave a script, called from it, is looked at apart (`helper_called`). Out of the way of the
    /// program's calls, which took up to 0.4% more instructions with this in `call_closure_with`;
    /// given the arguments as they come, as a list of them made a script's calls 12% dearer, and a
    /// copy of this for each kind of argument list made the program's `map` 1% dearer (Q-1274,
    /// found reviewing the trusted CSS of FEEDBACK79.md's Q-1250; branch feedback72-81).
    #[cold]
    #[inline(never)]
    fn script_call(&mut self, c: &Closure, args: &mut dyn Iterator<Item = Option<Value>>, nargs: usize, line: u32) -> Result<Value, Ctrl> {
        match self.script_mask(c) {
            Some((_, true)) => self.helper_called(c, args.into_iter().collect(), line),
            None => Ok(self.run_ended(line)),
            mask => {
                // What it gives back to a helper is plain, as what the script hands one is: a
                // helper's trusted CSS, handed back by `() => getc()`, was written as it was in the
                // helper's style (Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's
                // Q-1250, in its review; branch feedback72-81).
                let from_helper = std::mem::replace(&mut self.in_helper, false);
                let r = self.call_closure_masked(c, mask, args, nargs, line);
                self.in_helper = from_helper;
                match r {
                    Ok(v) if from_helper => Ok(Value::plain_deep(&v).unwrap_or(v)),
                    r => r,
                }
            }
        }
    }

    /// A helper the program gave a script, called from the script: what the script hands it is
    /// plain, its functions too, which the helper may call back while the script runs, as the
    /// script's (`script_mask`); kept, they run no more once it has ended (Q-1274, found reviewing
    /// the trusted CSS of FEEDBACK79.md's Q-1250; branch feedback72-81).
    #[cold]
    #[inline(never)]
    fn helper_called(&mut self, c: &Closure, args: Vec<Option<Value>>, line: u32) -> Result<Value, Ctrl> {
        // Trusted CSS the script hands a helper is text to it, as to a builtin (Q-1274, found in the second review of the trusted CSS of FEEDBACK79.md's Q-1250; branch feedback72-81).
        let args: Vec<Option<Value>> = args.into_iter().map(|a| a.map(|v| Value::plain_deep(&v).unwrap_or(v))).collect();
        let n = args.len();
        let mask = self.script_mask(c);
        let outer = std::mem::replace(&mut self.in_helper, true);
        let r = self.call_closure_masked(c, mask, args.into_iter(), n, line);
        self.in_helper = outer;
        r
    }

    /// A function a script made, called after its run ended: an error value, not run. Kept by a
    /// helper, it ran later with no limit of steps or time, 100,000 steps and more past the
    /// script's 20,000 (Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's Q-1250; branch
    /// feedback72-81).
    fn run_ended(&self, line: u32) -> Value {
        Value::Err(Arc::new(Value::str("a script's function runs only while its script does").into()), false, Place::new(self.cur_file.as_ref(), line))
    }

    #[inline(always)]
    fn call_closure_masked(&mut self, c: &Closure, mask: Option<(crate::ast::Effects, bool)>, args: impl IntoIterator<Item = Option<Value>>, nargs: usize, line: u32) -> Result<Value, Ctrl> {
        let def = c.def.clone();
        let outer = mask.map(|(m, _)| std::mem::replace(&mut self.allowed, m));
        let r = self.enter_call(&def, nargs, line, |this| this.call_closure_inner(c, &def, args, line));
        if let Some(a) = outer {
            self.allowed = a;
        }
        let r = r?;
        // A helper the program passed in may wait (a query, a call): the script's clock is looked
        // at as it returns (FEEDBACK75.md, Q-1055; branch feedback75).
        if let Some((_, true)) = mask {
            self.script_clock(line)?;
        }
        if let (Some(ety), Value::Err(payload, _, _)) = (&def.err, &r) {
            if !self.fits(ety, payload) {
                return Err(self.wrong_error(&def, ety, payload));
            }
        }
        Ok(r)
    }

    /// A function's error value that is not of the type it declares. Out of the way of every
    /// call, as `call_refused` is (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[cold]
    #[inline(never)]
    fn wrong_error(&self, def: &FnDef, ety: &Ty, payload: &Value) -> Ctrl {
        let msg = format!("{} declares errors as `! {}`, but returned err({})", fn_said(def, &self.base_dir), ety.text(), short(payload));
        match in_file::<()>(fail(def.line, msg), &def.file) {
            Err(e) => e,
            Ok(()) => unreachable!("an error"),
        }
    }

    /// What every call of a Quillo function goes through: the argument
    /// count, the recursion limit, `with` effects and stack growth, around
    /// `body`. Written into its callers, so that a Quillo call takes one native frame for it and
    /// for them (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[inline(always)]
    fn enter_call<R>(
        &mut self,
        def: &Arc<FnDef>,
        nargs: usize,
        line: u32,
        body: impl FnOnce(&mut Self) -> Result<R, Ctrl>,
    ) -> Result<R, Ctrl> {
        if nargs > def.params.len() || self.depth >= MAX_DEPTH {
            return Err(self.call_refused(def, nargs, line));
        }
        // `with` narrows what the call may do; it cannot widen it.
        let saved = match &def.effects {
            Some(effs) => {
                let mask = self.allows(effs);
                if mask & !self.allowed != 0 {
                    return fail(line, self.effect_denied(&def.name, mask & !self.allowed));
                }
                let prev_mask = std::mem::replace(&mut self.allowed, mask);
                Some((prev_mask, std::mem::replace(&mut self.restrictor, Some(def.clone()))))
            }
            None => None,
        };
        self.depth += 1;
        // A call within its file, as most are, has nothing to change here (FEEDBACK29.md;
        // branch feedback29-fixes).
        let same = same_file(&self.cur_file, &def.file) && same_file(&self.caller_file, &def.file);
        let swapped = (!same).then(|| {
            let caller = std::mem::replace(&mut self.cur_file, def.file.clone());
            let outer = std::mem::replace(&mut self.caller_file, caller.clone());
            (caller, outer)
        });
        let was_component = def.server && std::mem::replace(&mut self.in_component, false);
        let debugging = crate::debug::on();
        if debugging {
            crate::debug::enter(self, &def.name, def.file.clone(), def.line);
        }
        // Grow the stack on demand, so deep recursion works on any thread,
        // and so that a body that nests deeply has room for it.
        let r = crate::stack::for_nesting(def.nesting, || body(self));
        if debugging {
            crate::debug::leave(self);
        }
        self.depth -= 1;
        let r = match in_file(r, &def.file) {
            // On the way out: a call that succeeds pays nothing (FEEDBACK21.md, Q-174; branch
            // feedback20-fixes).
            Err(Ctrl::Error(e)) => {
                let caller = swapped.as_ref().map_or(&self.cur_file, |(c, _)| c);
                Err(self.error_called(e, def, caller, line))
            }
            r => r,
        };
        if let Some((caller, outer)) = swapped {
            self.cur_file = caller;
            self.caller_file = outer;
        }
        if was_component {
            self.in_component = true;
        }
        if let Some((mask, who)) = saved {
            self.allowed = mask;
            self.restrictor = who;
        }
        r
    }

    /// An error coming out of a call of `def`, told the call (`QuilloError::called`). Out of the
    /// way of every call, as `call_refused` is: the error moved through the frame of each
    /// (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[cold]
    #[inline(never)]
    fn error_called(&self, e: Box<QuilloError>, def: &FnDef, caller: &Option<Arc<str>>, line: u32) -> Ctrl {
        // A lambda by where it was made (FEEDBACK108.md, Q-1638; branch feedback107-109).
        let e = if def.name.starts_with('<') { e.called(&fn_said(def, &self.base_dir), caller.as_ref(), line) } else { e.called(&def.name, caller.as_ref(), line) };
        Ctrl::Error(Box::new(e))
    }

    /// Why `enter_call` refuses a call: too many arguments, or too deep. Out of the way of every
    /// call, whose native stack its texts made larger (FEEDBACK109.md, Q-1701; branch
    /// feedback107-109).
    #[cold]
    #[inline(never)]
    fn call_refused(&self, def: &FnDef, nargs: usize, line: u32) -> Ctrl {
        let msg = if nargs > def.params.len() {
            format!(
                "{} takes {} argument{}, got {}{}",
                fn_said(def, &self.base_dir),
                def.params.len(),
                if def.params.len() == 1 { "" } else { "s" },
                nargs,
                sig_shown(def, &self.base_dir)
            )
        } else {
            format!("too much recursion (more than {} nested calls) in {}", MAX_DEPTH, fn_said(def, &self.base_dir))
        };
        Ctrl::Error(Box::new(QuilloError::new(msg, line)))
    }

    /// What `enter_call` changes on the way in and puts back on the way out, as it is now: a call
    /// that panics never comes back to put it back, and the MCP door, which answers the next
    /// message after one, puts it back itself (`put_back`; FEEDBACK56.md, C.1, found in review;
    /// branch feedback56). Left as it was, a `with db` narrowed every tool after it.
    pub(crate) fn entered(&self) -> Entered {
        Entered {
            depth: self.depth,
            cur_file: self.cur_file.clone(),
            caller_file: self.caller_file.clone(),
            in_component: self.in_component,
            allowed: self.allowed,
            restrictor: self.restrictor.clone(),
        }
    }

    pub(crate) fn put_back(&mut self, e: Entered) {
        self.depth = e.depth;
        self.cur_file = e.cur_file;
        self.caller_file = e.caller_file;
        self.in_component = e.in_component;
        self.allowed = e.allowed;
        self.restrictor = e.restrictor;
    }

    /// "`http.get` needs the http effect, but `load` is declared `with db`".
    /// `f` under the route's `with`, as its body ran: narrowed, never widened (branch
    /// feedback40-43).
    pub(crate) fn under_route<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let Some(def) = self.route_limit.clone() else { return f(self) };
        let mask = self.allows(def.effects.as_deref().unwrap_or_default()) & self.allowed;
        let allowed = std::mem::replace(&mut self.allowed, mask);
        let who = std::mem::replace(&mut self.restrictor, Some(def));
        let r = f(self);
        self.allowed = allowed;
        self.restrictor = who;
        r
    }

    /// What a `with` allows in this program: `db.analytics` is its database of that name
    /// (FEEDBACK43.md, Q-496; branch feedback43-drivers).
    #[inline]
    pub(crate) fn allows(&self, names: &[String]) -> crate::ast::Effects {
        crate::ast::allowed_by(names, |d| self.declared.allows(d))
    }

    fn effect_denied(&self, what: &str, missing: crate::ast::Effects) -> String {
        let decl = self.restrictor.as_ref().and_then(|f| f.effects.as_deref()).unwrap_or_default();
        let names = crate::ast::missing_names(missing, decl, |i| self.declared.name(i));
        let need = format!("the {} effect{}", names.join(", "), if names.len() == 1 { "" } else { "s" });
        // An effect the `with` names but the policy took away (a route's, narrowed by the
        // policy rather than refused) is the policy's to explain (branch feedback40-43).
        match self.restrictor.as_ref().filter(|_| crate::ast::says_not(self.allows(decl), missing)) {
            Some(f) => format!(
                "`{}` needs {}, but `{}` is declared `with {}`",
                what,
                need,
                f.name,
                f.effects.as_deref().unwrap_or_default().join(", ")
            ),
            None if self.test_mode && (missing & (crate::ast::effect_bit("http") | crate::ast::effect_bit("net")) != 0) => {
                format!("`{}` needs {}, which tests disable by default (no network in `quillo test`)", what, need)
            }
            None if crate::policy::ceiling() != ALL_EFFECTS => format!("`{}` needs {}, which {} does not allow", what, need, crate::policy::get().effects_source()),
            None => format!("`{}` needs {}, which is not allowed here", what, need),
        }
    }

    /// In a sandboxed script, the effects function `c` may use: none for the
    /// script's own, those the program had for a helper it passed in. A script's own is told by
    /// its run (`FnDef::run`), which must be one this handle is running (`script_runs`), under
    /// whose limits it runs: an outer script's too, as a helper calling a
    /// script of its own may call it back, still with none; one whose run has ended gives None,
    /// and is not run (`run_ended`; Q-1274, found reviewing the trusted CSS of
    /// FEEDBACK79.md's Q-1250; branch feedback72-81).
    #[cold]
    fn script_mask(&self, c: &Closure) -> Option<(crate::ast::Effects, bool)> {
        let (root, outer, ..) = self.script.as_ref()?;
        if c.def.run != 0 {
            // The innermost script's at a glance: its run is its world's address (`script::run_of`).
            let here = c.def.run == crate::script::run_of(root) || self.script_runs.contains(&c.def.run);
            return here.then_some((0, false));
        }
        Some((*outer, true))
    }

    /// One step of a sandboxed script's budget, and every 256th its clock: a step reads less than
    /// 1 KB unless it pays for more, which looks at the clock itself, as a helper's call does as it
    /// returns (FEEDBACK75.md, Q-1055; branch feedback75).
    #[cold]
    fn burn(&mut self, line: u32) -> Result<(), Ctrl> {
        if self.fuel == 0 {
            return fail(line, "the script took too many steps");
        }
        self.fuel -= 1;
        if self.fuel & 255 == 0 {
            self.script_clock(line)?;
        }
        Ok(())
    }

    /// A sandboxed script stopped at its time, `run_script`'s `timeout` (100 ms unless it says):
    /// a step of a script that only computes keeps its instance's loop, and 20,000 of them each
    /// reading a list of 90,000 items held every other request for 13 s (FEEDBACK75.md, Q-1055;
    /// branch feedback75).
    #[cold]
    fn script_clock(&self, line: u32) -> Result<(), Ctrl> {
        match &self.script {
            Some((_, _, until, ms)) if std::time::Instant::now() >= *until => fail(line, format!("the script took longer than its {} ms", ms)),
            _ => Ok(()),
        }
    }

    /// Steps for what a builtin or an operator in a sandboxed script reads, one for each KB, as
    /// what it makes costs (`pay_for`): `unique`, `min` or `==` on a list near 1 MB cost one step
    /// whatever they read (FEEDBACK75.md, Q-1055; branch feedback75). Counted no further than the
    /// steps left, so the count costs no more than the steps would.
    #[cold]
    pub(crate) fn script_read<'a>(&mut self, read: impl IntoIterator<Item = &'a Value>, line: u32) -> Result<(), Ctrl> {
        if self.fuel == u64::MAX {
            return Ok(());
        }
        let most = (self.fuel as usize).saturating_add(1).saturating_mul(1024);
        let mut n = 0usize;
        for v in read {
            n = n.saturating_add(crate::script::read_size(v, most.saturating_sub(n)));
            if n >= most {
                break;
            }
        }
        let cost = (n / 1024) as u64;
        if cost == 0 {
            return Ok(());
        }
        if cost > self.fuel {
            return fail(line, "the script took too many steps");
        }
        self.fuel -= cost;
        self.script_clock(line)
    }

    /// A builtin called by a sandboxed script: one that would make a value
    /// over the limit is refused before it runs, and what it reads is paid
    /// for (`script_read`), but the list or map that `len`, `get`, `has`,
    /// `first`, `last` and the like look into without reading it.
    #[cold]
    fn script_builtin(&mut self, name: &str, func: BuiltinFn, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
        if crate::script::would_be_too_big(name, &args) {
            return fail(line, "the script made a value larger than 1 MB");
        }
        let skip = usize::from(crate::script::looks_into(name, &args));
        self.script_read(args.iter().skip(skip), line)?;
        let v = func(self, args, line)?;
        self.script_made(v, line)
    }

    #[cold]
    fn check_builtin_effect(&self, name: &str, func: BuiltinFn, args: &[Value], line: u32) -> Result<(), Ctrl> {
        let mut need = builtin_effect(name);
        // The database it is asked of: the connection's it is called on, a stand-in's own first (as
        // `conn_of_method`) (FEEDBACK43.md, Q-496; branch feedback43-drivers).
        if need == crate::ast::DB_MAIN && name.starts_with("db.") {
            let on = if crate::confirm::held() { stand_in_conn(func).unwrap_or(self.db_on) } else { self.db_on };
            need = self.declared.need(on);
        }
        // In `quillo test`, local in-process services run without HTTP while remote services are
        // refused cleanly inside `service::remote_hop` (FEEDBACK106, Q-1574).
        if self.test_mode && self.restrictor.is_none() && matches!(name, "__service" | "__service_later") {
            need &= !crate::ast::effect_bit("http");
        }
        // In `quillo test`, `fs` reads the program's files; a write needs `--allow fs`
        // (FEEDBACK107.md, Q-1581; branch feedback107-109).
        if self.test_mode && crate::builtins::test_write(name) && !crate::testing::allows(crate::testing::ALLOW_FS) {
            return fail(line, format!("`{}` writes files, which tests do not by default: pass `--allow fs` to `quillo test`", name));
        }
        // A Rust plugin's `fs` or `env` is all of it, not `read_file`'s alone: given in a test only
        // by `--allow` (FEEDBACK107.md, Q-1576, found in review; branch feedback107-109).
        if self.test_mode && need != ALL_EFFECTS && name.starts_with("native:") {
            let over = [("fs", crate::testing::ALLOW_FS), ("env", crate::testing::ALLOW_ENV)]
                .into_iter()
                .filter(|(e, a)| need & crate::ast::effect_bit(e) != 0 && !crate::testing::allows(*a))
                .map(|(e, _)| e)
                .collect::<Vec<_>>();
            if !over.is_empty() {
                return fail(line, format!("`{}` (a Rust plugin) needs the {} effect, which tests give it only with `--allow {}`", crate::native::display_name(name), over.join(", "), over.join(",")));
            }
        }
        // An answer saved to a file writes one (FEEDBACK85.md, Q-1342; branch feedback82-85).
        if name.starts_with("http.") && crate::fetch::saves(name, args) {
            need |= crate::ast::effect_bit("fs");
        }
        if need & !self.allowed != 0 {
            if need == ALL_EFFECTS && name.starts_with("native:") {
                return fail(line, crate::native::undeclared(crate::native::display_name(name), &crate::native::file_of(name), self.restrictor.as_ref().map(|f| f.name.as_str())));
            }
            // A site's function as it is written, `shop.notes` (FEEDBACK51.md, Q-640; branch
            // feedback51-fixes).
            if let ("__site_call", [Value::Map(m), Value::Str(f), ..]) = (name, args) {
                return fail(line, self.effect_denied(&format!("{}.{}", m.get("$site").map_or(String::new(), |s| s.display()), f), need));
            }
            // A table's call as it is written, `notes.count`, not `db.table_read` (FEEDBACK135.md,
            // Q-2216; branch feedback135).
            if let Some(said) = crate::table::call_said(name, args) {
                return fail(line, self.effect_denied(&said, need));
            }
            // A plugin's function by its name, and what is missing of what it needs: since a
            // function may say less than its file, `with fs` around one that needs `fs, net` is
            // told of `net` (FEEDBACK85.md, Q-1342 and Q-1344; branch feedback82-85).
            if name.starts_with("native:") {
                return fail(line, self.effect_denied(crate::native::display_name(name), need & !self.allowed));
            }
            return fail(line, self.effect_denied(name, if name.starts_with("http.") { need & !self.allowed } else { need }));
        }
        Ok(())
    }

    /// Written into the closure `enter_call` runs it in, which then takes one native frame for
    /// both (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[inline(always)]
    fn call_closure_inner(&mut self, c: &Closure, def: &FnDef, args: impl IntoIterator<Item = Option<Value>>, line: u32) -> Result<Value, Ctrl> {
        let scope = self.bind_args(c, def, args, line).or_else(|e| in_file(Err(e), &self.caller_file))?;
        if crate::debug::on() {
            crate::debug::body(self, &def.body, &scope);
        }
        let own_param = matches!(&def.body, Expr::Call(_, a, _) if matches!(a.first(), Some(Expr::Ident(n, _)) if def.params.iter().any(|p| p.name == *n)));
        let in_place = if own_param { self.in_place_call(None, &def.body, &scope)? } else { None };
        let mut r = match in_place.map(Ok).unwrap_or_else(|| self.eval(&def.body, &scope)) {
            Ok(v) | Err(Ctrl::Return(v)) => v,
            Err(Ctrl::Error(e)) if crate::debug::on() => {
                crate::debug::failed(self, &e, &scope);
                return Err(Ctrl::Error(e));
            }
            Err(e) => return Err(e),
        };
        Scope::done(scope);
        if let Some(ty) = &def.ret {
            if !matches!(r, Value::Err(..)) {
                if let Err(why) = crate::record::fits(&self.types, ty, &r, false) {
                    // A whole number where a float is declared is that float (FEEDBACK128.md,
                    // Q-2091; branch feedback123-130).
                    match crate::record::widened(&self.types, ty, &r) {
                        Some(float) => r = float,
                        None => return Err(self.wrong_return(def, ty, &r, &why)),
                    }
                }
                if SHAPES.load(std::sync::atomic::Ordering::Relaxed) {
                    self.result_shape(c, &r)?;
                }
                // A door's answer declared a record is that record: its fields and no other
                // (FEEDBACK114.md, Q-1810; branch feedback114-q1810).
                if def.server | def.mcp {
                    return self.door_answer(def, ty, r);
                }
            }
        }
        Ok(r)
    }

    /// The answer of a `server fn` or a tool (`fn mcp`) whose type has a record in it: `-> Public`
    /// over `select *` gives `Public`'s fields, not the row's every column, as a parameter of that
    /// type takes them from a caller (`record::narrowed`). In the page that calls it too, so that
    /// the page's HTML and the door say the same. A function that is no door answers as before
    /// (FEEDBACK114.md, Q-1810, the user's decision 5; branch feedback114-q1810).
    #[inline(never)]
    fn door_answer(&self, def: &FnDef, ty: &Ty, r: Value) -> Result<Value, Ctrl> {
        // `int`, `str`, `list<int>`: nothing to look at.
        if !crate::record::may_narrow(ty) {
            return Ok(r);
        }
        match crate::record::narrowed(&self.types, ty, &r) {
            Ok(None) => Ok(r),
            Ok(Some(x)) => Ok(x),
            // Nested past the most a value is walked. Said without the value's start, which
            // `wrong_return` shows by writing the value whole first.
            Err(why) => fail(def.line, format!("{} must return {}, but returned {}{}", fn_said(def, &self.base_dir), ty_text(ty), r.type_name(), because(&why))),
        }
    }

    /// A function's result that is not of the type it declares. Out of the way of every call, as
    /// `call_refused` is (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[cold]
    #[inline(never)]
    fn wrong_return(&self, def: &FnDef, ty: &Ty, r: &Value, why: &crate::record::Why) -> Ctrl {
        let msg = format!("{} must return {}, but returned {} {}{}", fn_said(def, &self.base_dir), ty_text(ty), r.type_name(), short(r), because(why));
        Ctrl::Error(Box::new(QuilloError::new(msg, def.line)))
    }

    /// `v` checked against `ty`'s `list<T>` and map shapes to the end, unless it was already
    /// (`Shaped`). `def` holds `ty`, kept with it so that its address is no other type's.
    fn shape_fits(&self, def: &Arc<FnDef>, ty: &Ty, v: &Value) -> Result<(), crate::record::Why> {
        if !shaped(&self.types, ty) {
            return Ok(());
        }
        let held = match v {
            Value::List(l) => Some(Weakly::List(Arc::downgrade(l))),
            Value::Map(m) => Some(Weakly::Map(Arc::downgrade(m))),
            _ => None,
        };
        if held.is_some() && SHAPED.with(|k| k.borrow().iter().any(|e| e.is(v, ty, def, &self.types))) {
            return Ok(());
        }
        crate::record::fits(&self.types, ty, v, true)?;
        if let Some(value) = held {
            SHAPED.with(|k| {
                let mut k = k.borrow_mut();
                // Those freed first, then the oldest.
                k.retain(Shaped::alive);
                k.truncate(SHAPED_KEPT - 1);
                k.insert(0, Shaped { value, ty, def: Arc::downgrade(def), types: Arc::downgrade(&self.types) });
            });
        }
        Ok(())
    }

    /// An argument's `list<T>` or map shape, checked to the end under `--watch`, the debugger and
    /// `quillo test` (`SHAPES`), once it is bound, a default too: "argument `x` of `f` must be
    /// list<Uu>, but `x[1].n` is str \"x\", not int" (FEEDBACK108.md, Q-1605; branch
    /// feedback107-109). Only a typed parameter's check comes here: an untyped call pays nothing.
    #[cold]
    #[inline(never)]
    fn arg_shape(&self, c: &Closure, name: &str, ty: &Ty, v: &Value, line: u32) -> Result<(), Ctrl> {
        match self.shape_fits(&c.def, ty, v) {
            Ok(()) => Ok(()),
            Err(why) => fail(line, format!("argument `{}` of {} must be {}, but {}", name, closure_said(c, &self.base_dir), ty_text(ty), why.shape_text(Some(name)))),
        }
    }

    /// A result's `list<T>` or map shape, as `arg_shape` checks an argument's: "`f` must return
    /// list<int>, but `[0]` is str \"1\"" (FEEDBACK108.md, Q-1605; branch feedback107-109).
    #[cold]
    #[inline(never)]
    fn result_shape(&self, c: &Closure, r: &Value) -> Result<(), Ctrl> {
        let def = &c.def;
        let Some(ty) = &def.ret else { return Ok(()) };
        match self.shape_fits(def, ty, r) {
            Ok(()) => Ok(()),
            Err(why) => fail(def.line, format!("{} must return {}, but {}", fn_said(def, &self.base_dir), ty_text(ty), why.shape_text(None))),
        }
    }

    /// A scope for a call of `c` with its parameters set from `args` (and
    /// defaults), checked against their types.
    fn bind_args(&mut self, c: &Closure, def: &FnDef, args: impl IntoIterator<Item = Option<Value>>, line: u32) -> Result<Env, Ctrl> {
        let scope = Scope::child(&c.env);
        // Arguments a request's door made to their types already (see `args_made`; FEEDBACK75.md,
        // Q-1080, found in review; branch feedback75).
        let made = self.args_made;
        if made {
            self.args_made = false;
        }
        if def.server {
            self.server_fn_args(def, &scope);
        }
        let mut it = args.into_iter();
        for p in &def.params {
            let (mut v, given) = match it.next().flatten() {
                Some(v) => (v, true),
                None => match &p.default {
                    Some(d) => (self.eval(d, &scope)?, false),
                    None => return Err(self.arg_missing(c, def, p, line)),
                },
            };
            if let (Some(ty), false) = (&p.ty, made && given) {
                if let Err(why) = crate::record::fits(&self.types, ty, &v, false) {
                    // A whole number where a float is asked for is that float (FEEDBACK128.md,
                    // Q-2091; branch feedback123-130): read only once the value did not fit.
                    match crate::record::widened(&self.types, ty, &v) {
                        Some(float) => v = float,
                        None => return Err(self.wrong_arg(c, def, p, ty, &v, &why, line)),
                    }
                }
                if SHAPES.load(std::sync::atomic::Ordering::Relaxed) {
                    self.arg_shape(c, p.name.as_str(), ty, &v, line)?;
                }
            }
            define(&scope, p.name, v);
        }
        Ok(scope)
    }

    /// A server fn's `request`, in its scope. Out of `bind_args`, as `call_refused` is
    /// (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[inline(never)]
    fn server_fn_args(&mut self, def: &FnDef, scope: &Env) {
        let was = self.read_request;
        if let Some(req) = self.request_value() {
            define(scope, "request", req.clone());
            self.mark_impure();
        }
        // `request` given to a server fn is read only if its code names
        // it: a live loader that does not is shared between viewers
        // (FEEDBACK2.md, Q-028; branch feedback6-fixes). Its code is all of it, the
        // defaults of its parameters too (FEEDBACK55.md, Q-880; branch feedback55).
        let (names, visitor) = def.request_use();
        if self.reads.is_some() && !was && !names {
            self.read_request = false;
        }
        self.visitor_read |= visitor;
        self.visitor_other |= visitor;
    }

    /// A call's argument not given, with no default. Out of the way of every call, as
    /// `call_refused` is (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[cold]
    #[inline(never)]
    fn arg_missing(&self, c: &Closure, def: &FnDef, p: &crate::ast::Param, line: u32) -> Ctrl {
        let msg = format!("missing argument `{}` in call to {}{}", p.name, closure_said(c, &self.base_dir), sig_shown(def, &self.base_dir));
        Ctrl::Error(Box::new(QuilloError::new(msg, line)))
    }

    /// A call's argument not of its parameter's type. Out of the way of every call, as
    /// `call_refused` is (FEEDBACK109.md, Q-1701; branch feedback107-109).
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn wrong_arg(&self, c: &Closure, def: &FnDef, p: &crate::ast::Param, ty: &Ty, v: &Value, why: &crate::record::Why, line: u32) -> Ctrl {
        // A component's is a prop, as the browser says it (FEEDBACK108.md, Q-1689; branch
        // feedback107-109).
        let (kind, of) = if def.component { ("prop", format!("<{}>", def.name)) } else { ("argument", closure_said(c, &self.base_dir)) };
        let msg = format!("{} `{}` of {} must be {}, got {} {}{}", kind, p.name, of, ty_text(ty), v.type_name(), short(v), because(why));
        Ctrl::Error(Box::new(QuilloError::new(msg, line)))
    }

    /// Calls `c` and renders what it returns into `out`, writing its HTML
    /// as it goes (see `render_expr_into`).
    /// How many components the render is inside, for `page_head` (src/head.rs).
    pub(crate) fn islands_open(&self) -> usize {
        self.islands.len()
    }

    /// A view's or component's body, called from a tag, one deeper for `page_head` than what calls
    /// it; one that takes `children`, a layout, one less deep, outside its caller (src/head.rs;
    /// FEEDBACK84.md, Q-1321; branch feedback82-85).
    fn render_body_into(&mut self, c: &Closure, args: Vec<Option<Value>>, line: u32, out: &mut Held, layout: bool) -> Result<(), Ctrl> {
        let step = if layout { -1 } else { 1 };
        self.head_depth += step;
        let r = self.render_call_into(c, args, line, out);
        self.head_depth -= step;
        r
    }

    /// `render_value`, in this answer: markup the program made while it loaded with an island in it
    /// (`server::LoadKept`) has the load nonce written as this answer's, and the render showing it
    /// is not kept, as a view's would give the first answer's nonce to every later one (the fourth
    /// review of slice W1; FEEDBACK51.md, Q-667; branch feedback86-89). A program with none pays a
    /// look at one field.
    #[must_use]
    #[inline(always)]
    fn render_shown(&mut self, v: &Value, out: &mut Held) -> bool {
        if self.load_kept.is_none() {
            return render_value(v, out);
        }
        self.render_kept(v, out)
    }

    #[must_use]
    fn render_kept(&mut self, v: &Value, out: &mut Held) -> bool {
        match v {
            Value::Html(h) if self.load_kept.as_ref().is_some_and(|k| k.holds(h)) => {
                self.mark_impure();
                // Its islands need the page's loader and their components, as the page's own do.
                self.rendered_island = true;
                if let Some(k) = self.load_kept.clone() {
                    for n in &k.names {
                        if !self.island_names.contains(n) {
                            self.island_names.push(n.clone());
                        }
                    }
                }
                let now = *self.island_nonce.get_or_insert_with(crate::server::island_nonce);
                crate::server::push_kept(h, now, out);
                false
            }
            Value::List(items) => crate::stack::maybe_grow(64 << 10, 1 << 20, || {
                let mut left = false;
                for i in items.iter() {
                    left |= self.render_kept(i, out);
                    if out.is_over() {
                        break;
                    }
                }
                left
            }),
            _ => render_value(v, out),
        }
    }

    /// A route's answer that is markup the program made while it loaded (`route GET /bare = nav`),
    /// `respond(200, nav)`, or `reply 200 nav`, with this answer's nonce, as `render_shown` writes
    /// it in a page (the fourth review of slice W1; FEEDBACK51.md, Q-667; branch feedback86-89).
    pub(crate) fn kept_answer(&mut self, ran: Result<Value, Ctrl>) -> Result<Value, Ctrl> {
        let Some(kept) = self.load_kept.clone() else { return ran };
        let nonce = &mut self.island_nonce;
        let names = &mut self.island_names;
        let rendered = &mut self.rendered_island;
        let mut rewrite_html = |h: &ThinStr| {
            *rendered = true;
            for n in &kept.names {
                if !names.contains(n) {
                    names.push(n.clone());
                }
            }
            let mut out = Held::with_capacity(h.len());
            crate::server::push_kept(h, *nonce.get_or_insert_with(crate::server::island_nonce), &mut out);
            out.into_text().ok().map(|t| Value::Html(ThinStr::from(t)))
        };
        let mut mine = |v: &mut Value| match v {
            Value::Html(h) if kept.holds(h) => {
                if let Some(new_h) = rewrite_html(h) {
                    *v = new_h;
                }
            }
            Value::Response(r) => {
                if let Body::Value(Value::Html(h)) = &r.body {
                    if kept.holds(h) {
                        if let Some(new_h) = rewrite_html(h) {
                            Arc::make_mut(r).body = Body::Value(new_h);
                        }
                    }
                }
            }
            _ => {}
        };
        match ran {
            Ok(mut v) => {
                mine(&mut v);
                Ok(v)
            }
            Err(Ctrl::Return(mut v)) => {
                mine(&mut v);
                Err(Ctrl::Return(v))
            }
            Err(Ctrl::Reply(mut r)) => {
                if let Body::Value(Value::Html(h)) = &r.body {
                    if kept.holds(h) {
                        if let Some(new_h) = rewrite_html(h) {
                            Arc::make_mut(&mut r).body = Body::Value(new_h);
                        }
                    }
                }
                Err(Ctrl::Reply(r))
            }
            other => other,
        }
    }

    fn render_call_into(&mut self, c: &Closure, args: Vec<Option<Value>>, line: u32, out: &mut Held) -> Result<(), Ctrl> {
        // A declared result type is checked on the value. A script's function as a tag: called as
        // it is anywhere, under its script's limits while it runs, an error after (Q-1274, found
        // reviewing the trusted CSS of FEEDBACK79.md's Q-1250; branch feedback72-81).
        if c.def.ret.is_some() || c.def.err.is_some() || c.def.run != 0 {
            let v = self.call_closure(c, args, line)?;
            if self.render_shown(&v, out) {
                self.error_shown(&v, line);
            }
            return Ok(());
        }
        // Views defined at the top level are cached (a nested one would
        // depend on the variables around it too).
        // Kept as made in HTML: inside `<svg>` or `<math>` only one whose markup is the same
        // there and leaves the parser where it was (FEEDBACK71.md, Q-969; branch security).
        if let (Some(cache), false, true) = (&self.view_cache, c.def.component, Arc::ptr_eq(&c.env, &self.globals)) {
            // Its markup the program's own and nothing more, which no value can hold a script in:
            // `view V(s) = <g>{s}</g>` was served in `<svg>` as made in HTML, a `<script>` in `s`
            // as HTML's (found in review).
            if self.ns.now == Ns::Html || matches!(&c.def.body, Expr::Html(el, _) if el.facts.ns_free && !el.facts.breaks) {
                return self.render_cached(cache.clone(), c, args, line, out);
            }
        }
        self.render_call_plain(c, args, line, out)
    }

    /// A view call through the cache (see `viewcache`).
    fn render_cached(
        &mut self,
        cache: Arc<Mutex<crate::viewcache::ViewCache>>,
        c: &Closure,
        args: Vec<Option<Value>>,
        line: u32,
        out: &mut Held,
    ) -> Result<(), Ctrl> {
        use crate::viewcache::Found;
        let locale = if self.site.i18n.is_some() { self.locale() } else { None };
        let found = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).lookup(&c.def, &args, &self.shared, locale.as_ref());
        match found {
            Found::Hit(entry) => {
                out.push_str(&entry.html);
                if entry.locale.is_some() {
                    self.note_locale();
                }
                if self.reads.is_some() || !self.tracks.is_empty() {
                    for d in &entry.deps {
                        self.note_dep(d.clone());
                    }
                }
                Ok(())
            }
            Found::Uncacheable => self.render_call_plain(c, args, line, out),
            Found::Miss => {
                let seq = self.shared.live_seq();
                self.tracks.push(Default::default());
                let start = out.len();
                // Where the browser's parser is, before: a render that leaves it elsewhere (raw
                // markup in it that lost it) is not kept, as a hit writes the html and leaves the
                // place as it was (coverage of 0.8.7, Q-1116; branch coverage-087).
                let ns = self.ns;
                let page_reads = crate::value::page_reads();
                let r = self.render_call_plain(c, args.clone(), line, out);
                let mut track = self.tracks.pop().unwrap_or_default();
                // A page state is one visitor's page's: a view that read one is that page's alone
                // (FEEDBACK68.md, Q-963; branch global-state).
                track.impure |= crate::value::page_reads() != page_reads;
                if let Some(outer) = self.tracks.last_mut() {
                    outer.deps.extend(track.deps.iter().cloned());
                    outer.impure |= track.impure;
                    outer.locale |= track.locale;
                }
                r?;
                if !track.impure {
                    self.shared.track(&track.deps);
                }
                let mut cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if track.impure {
                    cache.forbid(&c.def);
                } else if self.ns == ns {
                    cache.store(&c.def, args, &out[start..], track.deps, seq, if track.locale { locale } else { None });
                }
                Ok(())
            }
        }
    }

    fn render_call_plain(&mut self, c: &Closure, args: Vec<Option<Value>>, line: u32, out: &mut Held) -> Result<(), Ctrl> {
        let def = c.def.clone();
        self.enter_call(&def, args.len(), line, |this| {
            let scope = this.bind_args(c, &def, args, line).or_else(|e| in_file(Err(e), &this.caller_file))?;
            if crate::debug::on() {
                crate::debug::body(this, &def.body, &scope);
            }
            let start = out.len();
            match this.render_expr_into(&def.body, &scope, out) {
                Ok(()) => Ok(()),
                Err(Ctrl::Error(e)) if crate::debug::on() => {
                    crate::debug::failed(this, &e, &scope);
                    Err(Ctrl::Error(e))
                }
                // `return` (or `?`) part-way: the result is that value alone.
                Err(Ctrl::Return(v)) => {
                    out.truncate(start);
                    if this.render_shown(&v, out) {
                        this.error_shown(&v, line);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        })
    }

    // ---- rendering straight into the page -----------------------------
    //
    // `render_expr_into(e)` writes what `render_value(eval(e))` would, without
    // building the value first: elements, loops, conditionals and view calls
    // write their HTML into one buffer as they go, instead of each becoming
    // a string that is copied into its parent's.

    fn render_expr_into(&mut self, e: &Expr, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        match e {
            Expr::Html(el, _) => self.render_el_into(el, env, out),
            Expr::If(c, a, b) => {
                if self.eval(c, env)?.truthy() {
                    self.render_expr_into(a, env, out)
                } else if let Some(b) = b {
                    self.render_expr_into(b, env, out)
                } else {
                    Ok(())
                }
            }
            Expr::Binary(BinOp::And, a, b, _) => {
                let x = self.eval(a, env)?;
                if !x.truthy() {
                    if self.render_shown(&x, out) {
                        self.error_shown(&x, shown_line(a));
                    }
                    return Ok(());
                }
                self.render_expr_into(b, env, out)
            }
            Expr::Binary(BinOp::Or, a, b, _) => {
                let x = self.eval(a, env)?;
                if x.truthy() {
                    if self.render_shown(&x, out) {
                        self.error_shown(&x, shown_line(a));
                    }
                    return Ok(());
                }
                self.render_expr_into(b, env, out)
            }
            Expr::For(pat, iter, body, line) => self.render_for_into(pat, iter, body, env, *line, out),
            Expr::Template(parts) => {
                for p in parts {
                    match p {
                        TPart::Lit(t) => escape_into(t, out),
                        TPart::Expr(x) => {
                            let v = self.eval(x, env)?;
                            display_escaped(&v, out);
                        }
                    }
                }
                Ok(())
            }
            Expr::Match(subj, arms, line) => {
                let v = self.eval(subj, env)?;
                for arm in arms {
                    let mut binds = Vec::new();
                    if self.match_pat(&arm.pat, &v, Mode::Strict, env, &mut binds)?.is_none() {
                        continue;
                    }
                    let scope = Scope::child(env);
                    for (n, x) in binds {
                        define(&scope, &n, x);
                    }
                    // Ended however it is left, as `eval_match`'s (FEEDBACK65.md, Q-941 review 4;
                    // branch feedback65).
                    if let Some(g) = &arm.guard {
                        match self.eval(g, &scope) {
                            Ok(t) if t.truthy() => {}
                            Ok(_) => {
                                Scope::done(scope);
                                continue;
                            }
                            Err(x) => return Err(ended(Some(scope), x)),
                        }
                    }
                    let r = self.render_expr_into(&arm.body, &scope, out);
                    Scope::done(scope);
                    return r;
                }
                fail(*line, no_arm(&v))
            }
            Expr::Block(stmts) => match stmts.split_last() {
                Some((end @ Stmt::Expr(last), rest)) => {
                    let scope = Scope::child(env);
                    // Ended however it is left: a view's body with a lambda kept in it was held
                    // by it for ever (FEEDBACK65.md, Q-941; branch feedback65).
                    for s in rest {
                        if let Err(x) = self.exec_stmt(s, &scope) {
                            return Err(ended(Some(scope), x));
                        }
                    }
                    // A component's body that declared its states here: its markup starts.
                    if self.island_scopes.last().is_some_and(|(_, e, _)| Arc::ptr_eq(e, &scope)) {
                        self.markup_starts();
                    }
                    let r = if crate::debug::on() {
                        crate::debug::around(self, end, &scope, |it| it.render_expr_into(last, &scope, out))
                    } else {
                        self.render_expr_into(last, &scope, out)
                    };
                    Scope::done(scope);
                    r
                }
                _ => {
                    let v = self.eval_block(stmts, env, true)?;
                    if self.render_shown(&v, out) {
                        self.error_shown(&v, shown_line(e));
                    }
                    Ok(())
                }
            },
            _ => {
                let v = self.eval(e, env)?;
                if self.render_shown(&v, out) {
                    self.error_shown(&v, shown_line(e));
                }
                Ok(())
            }
        }
    }

    fn render_for_into(
        &mut self,
        pat: &Pattern,
        iter: &Expr,
        body: &Expr,
        env: &Env,
        line: u32,
        out: &mut Held,
    ) -> Result<(), Ctrl> {
        let it = self.eval(iter, env)?;
        // One scope for the rows, emptied for each, unless a row kept it.
        let mut scope: Option<Env> = None;
        // The item's place, for a pattern that does not match it (FEEDBACK108.md, Q-1630; branch
        // feedback107-109).
        let mut k: usize = 0;
        let mut each = |this: &mut Self, item: &Value| -> Result<(), Ctrl> {
            k += 1;
            let k = k - 1;
            if !scope.as_mut().map_or(false, Scope::reuse) {
                scope = Some(Scope::child(env));
            }
            let scope = scope.as_ref().expect("set above");
            // `for p in items`: nothing to match.
            if let Pattern::Bind(n) = pat {
                define(scope, n, item.clone());
                this.render_expr_into(body, scope, out)?;
            } else {
                let mut binds = Vec::new();
                if this.match_pat(pat, item, Mode::Strict, env, &mut binds)?.is_none() {
                    return fail(line, pattern_failed("for", pat, item, Some(k)));
                }
                for (n, x) in binds {
                    define(scope, &n, x);
                }
                this.render_expr_into(body, scope, out)?;
            }
            // The page stopped at `--max-memory`: the loop ends here (FEEDBACK71.md, Q-977; branch
            // security).
            if out.is_over() {
                return Err(crate::httpd::OverMemory.at(line));
            }
            Ok(())
        };
        match &it {
            Value::List(l) => {
                for item in l.iter() {
                    each(self, item)?;
                }
            }
            Value::Map(m) => {
                for (k, v) in m.iter() {
                    each(self, &Value::list(vec![Value::str(k), v.clone()]))?;
                }
            }
            // As `for` has it (FEEDBACK79.md, Q-1250; branch feedback72-81).
            Value::Str(s) | Value::Css(s) => {
                for c in s.chars() {
                    each(self, &Value::str(c.to_string()))?;
                }
            }
            Value::Nil => {}
            other => return fail(line, format!("cannot loop over {}", other.type_name())),
        }
        if let Some(s) = scope {
            Scope::done(s);
        }
        Ok(())
    }

    // ---- patterns ------------------------------------------------------

    /// Returns the matched (possibly coerced) value, or `None` on no match.
    /// Bindings are appended to `binds`.
    /// Why `v` does not match `p`, a route's query or request pattern: the first field missing
    /// or of another kind, as the 400 under `--watch` and the log say (FEEDBACK47.md, Q-544;
    /// branch feedback40-43). `place` is what the fields are under: `query`, or none for a
    /// request pattern, whose fields name `form`, `json` or `headers` themselves.
    pub fn why_no_match(&mut self, p: &Pattern, v: &Value, place: &str, mode: Mode) -> String {
        // The request's files, for a form field that came as one (FEEDBACK79.md, Q-1252; branch
        // feedback72-81).
        let files = if place.is_empty() { get_path(v, &["files".to_string()]) } else { None };
        self.why_no_match_in(p, v, place, mode, files.as_ref())
    }

    fn why_no_match_in(&mut self, p: &Pattern, v: &Value, place: &str, mode: Mode, files: Option<&Value>) -> String {
        // Neither a value sent (a token in a header, a password) nor a pattern's own literal
        // (a webhook's secret) is said: this goes to the log, and under `--watch` to whoever
        // sent the request. Nothing is evaluated either: a default is code of the program's
        // (found in review).
        let Pattern::Record(fields) = p else { return "the request does not match its pattern".to_string() };
        for f in fields {
            let name = if place.is_empty() { f.path.join(".") } else { format!("{}.{}", place, f.path.join(".")) };
            let sub = match mode {
                Mode::Request if f.path[0] == "json" => Mode::Json,
                Mode::Request => Mode::Lenient,
                m => m,
            };
            // The shape it takes, `a map with name: str, tags: [int]`, in place of "what its
            // pattern takes" (FEEDBACK108.md, Q-1672; branch feedback107-109).
            // Made only where it is said: a field that fits made it for nothing.
            let wanted = || pattern_wanted(&f.pat);
            match get_path(v, &f.path) {
                None | Some(Value::Nil) if f.default.is_none() => {
                    // Sent, as a file: in `request.files`, not missing (FEEDBACK79.md, Q-1252;
                    // branch feedback72-81).
                    if let Some(file) = file_in_form(files, &name) {
                        return file_said(&name, &file, &wanted());
                    }
                    // A body that came but is no JSON, or came as another type: why `json` is
                    // missing, not only that it is (FEEDBACK108.md, Q-1672; branch feedback107-109).
                    if place.is_empty() && f.path[0] == "json" {
                        if let Some(why) = json_body_missing(v) {
                            return format!("`{}` is missing: {}", name, why);
                        }
                    }
                    let checkbox = name.starts_with("form.") && matches!(&f.pat, Pattern::Type(t) if t == "bool");
                    let hint = if checkbox {
                        format!(" (an unchecked checkbox sends nothing: give it a default, `{}: bool = false`)", f.path.last().map_or("", |s| s.as_str()))
                    } else {
                        String::new()
                    };
                    return format!("`{}` is missing, and must be {}{}", name, wanted(), hint);
                }
                // `{ form: { agree: bool } }`: the field inside, by its whole name.
                Some(x @ Value::Map(_)) if matches!(f.pat, Pattern::Record(_)) => {
                    let inner = self.why_no_match_in(&f.pat, &x, &name, sub, files);
                    if inner != "the request does not match its pattern" {
                        return inner;
                    }
                }
                // Money says which of `money.of`'s rules it fails (FEEDBACK50.md, Q-621; branch
                // feedback50-fixes).
                Some(x) if matches!(&f.pat, Pattern::Type(t) if t == "money") && !matches!(x, Value::Nil) => {
                    if let Err(why) = crate::money::from_data(&x) {
                        return format!("`{}` {}", name, why);
                    }
                }
                // A JSON list against a list pattern: `[T]` of a type, a list of any length, names its
                // first item that is not a T, by its place, inside nested lists too
                // (`json.grid[1][0]`); another, which takes as many items as it names
                // (`[int, str]`, `[int, ..]`), its length, else its first item that does not fit. It
                // was "the request does not match its pattern" (FEEDBACK108.md, Q-1677; branch
                // feedback107-109; user decision 2026-12-04).
                Some(x @ Value::List(_)) if sub == Mode::Json && any_length(&f.pat) => {
                    if let Some(why) = self.list_item_said(&f.pat, &x, &name) {
                        return why;
                    }
                }
                Some(Value::List(l)) if sub != Mode::Lenient && matches!(&f.pat, Pattern::List(..)) => {
                    let Pattern::List(items, rest) = &f.pat else { unreachable!() };
                    if l.len() < items.len() || (rest.is_none() && l.len() != items.len()) {
                        let n = |k: usize| if k == 1 { "1 item".to_string() } else { format!("{} items", k) };
                        let takes = if rest.is_some() { format!("at least {}", n(items.len())) } else { format!("exactly {}", n(items.len())) };
                        return format!("`{}` holds {}, and its pattern {} takes {}", name, n(l.len()), pattern_shape(&f.pat, 0), takes);
                    }
                    if let Some((i, (_, y))) = items.iter().zip(l.iter()).enumerate().find(|(_, (q, y))| !self.pattern_fits(q, y, false)) {
                        return format!("`{}[{}]` is {}, not {}", name, i, kind_said(y), pattern_wanted(&items[i]));
                    }
                }
                // `json` sent as a list where the route takes a map (FEEDBACK108.md, Q-1677; branch
                // feedback107-109).
                Some(x) if matches!(f.pat, Pattern::Record(_)) && !matches!(x, Value::Nil | Value::Map(_)) => {
                    return format!("`{}` is {}, not {}", name, kind_said(&x), wanted());
                }
                Some(x) if !matches!(x, Value::Nil) && !self.pattern_fits(&f.pat, &x, sub == Mode::Lenient) => {
                    // A list of the wrong items names the first item that is not of the type, by
                    // its place: `json.tags[1]` is text, not an int (FEEDBACK108.md, Q-1677; branch
                    // feedback107-109).
                    if let (Pattern::List(items, None), Value::List(l)) = (&f.pat, &x) {
                        if items.len() == 1 {
                            if let Some((i, y)) = l.iter().enumerate().find(|(_, y)| !self.pattern_fits(&items[0], y, sub == Mode::Lenient)) {
                                return format!("`{}[{}]` is {}, not {}", name, i, kind_said(y), pattern_wanted(&items[0]));
                            }
                        }
                    }
                    return format!("`{}` is {}, not {}", name, kind_said(&x), wanted());
                }
                _ => {}
            }
        }
        "the request does not match its pattern".to_string()
    }

    /// How many of a route's pattern's fields `v` holds as the pattern takes them, by type and
    /// shape as `why_no_match` reads them, counting only what was sent: how close a route that
    /// missed came, for the 400 (FEEDBACK79.md, Q-1257; branch feedback72-81).
    pub fn fields_matched(&self, p: &Pattern, v: &Value, mode: Mode) -> usize {
        let Pattern::Record(fields) = p else { return 0 };
        let mut n = 0;
        for f in fields {
            let sub = match mode {
                Mode::Request if f.path[0] == "json" => Mode::Json,
                Mode::Request => Mode::Lenient,
                m => m,
            };
            // Only what the request sent and fits: a field left to its default is not sent, and a
            // route with three such fields came before one whose sent field was of another type
            // (found in review).
            n += match get_path(v, &f.path) {
                None | Some(Value::Nil) => 0,
                Some(x @ Value::Map(_)) if matches!(f.pat, Pattern::Record(_)) => self.fields_matched(&f.pat, &x, sub),
                Some(x) => usize::from(self.pattern_fits(&f.pat, &x, sub == Mode::Lenient)),
            };
        }
        n
    }

    /// For a route that matched: each field of its pattern's `form` the request left out, so that
    /// the route ran with its default, and that came as a file, which only `request.files` holds
    /// (FEEDBACK79.md, Q-1252; branch feedback72-81).
    pub fn files_in_form(&self, p: &Pattern, request: &Value) -> Vec<String> {
        let files = get_path(request, &["files".to_string()]);
        let mut out = Vec::new();
        let Pattern::Record(fields) = p else { return out };
        let mut look = |path: &[String], f: &RecField| {
            if f.default.is_none() || !matches!(get_path(request, path), None | Some(Value::Nil)) {
                return;
            }
            let name = path.join(".");
            if let Some(file) = file_in_form(files.as_ref(), &name) {
                let wanted = pattern_wanted(&f.pat);
                out.push(format!("{} (the route ran with its default)", file_said(&name, &file, &wanted)));
            }
        };
        for f in fields {
            match (f.path.first().map(String::as_str), &f.pat) {
                // `{ form: { name: str = "" } }`
                (Some("form"), Pattern::Record(inner)) if f.path.len() == 1 => {
                    for g in inner {
                        let path: Vec<String> = std::iter::once("form".to_string()).chain(g.path.iter().cloned()).collect();
                        look(&path, g);
                    }
                }
                // `{ form.name: str = "" }`
                (Some("form"), _) if f.path.len() > 1 => look(&f.path, f),
                _ => {}
            }
        }
        out
    }

    /// Whether `x` is of the program's type `t`, one that is not a record, as a form's or a
    /// query's text is read when `lenient`; a record inside it is taken as fitting.
    fn named_fits(&self, t: &str, x: &Value, lenient: bool, depth: usize) -> bool {
        let Some(td) = self.types.get(t) else { return true };
        if td.is_record() || depth > 8 {
            return true;
        }
        (td.ty.optional && matches!(x, Value::Nil))
            || td.ty.names.iter().any(|n| {
                if n.starts_with('"') {
                    // Trusted CSS is the text it is (FEEDBACK79.md, Q-1250; branch feedback72-81).
                    matches!(x, Value::Str(s) | Value::Css(s) if crate::record::is_choice(n, s))
                } else if self.types.contains_key(n) {
                    self.named_fits(n, x, lenient, depth + 1)
                } else {
                    self.pattern_fits(&Pattern::Type(n.clone()), x, lenient)
                }
            })
    }

    /// The first item of `x` that is not of `[T]` (`p`, a list of any length), by its place under
    /// `name`, and what is wrong inside it: a field of a record written in place
    /// (`json.pairs[1].v`), of a type of the program's (`json.items[1].qty`), an item of a nested
    /// `[[T]]` (`json.grid[1][0]`) (Q-1677). Nothing sent is said. None where none is found.
    #[cold]
    #[inline(never)]
    fn list_item_said(&mut self, p: &Pattern, x: &Value, name: &str) -> Option<String> {
        let (Pattern::List(items, None), Value::List(l)) = (p, x) else { return None };
        let item = &items[0];
        let record = |it: &Self, t: &str| it.types.get(t).is_some_and(|td| td.is_record());
        for (i, y) in l.iter().enumerate() {
            let here = format!("{}[{}]", name, i);
            match (item, y) {
                (Pattern::Record(_), Value::Map(_)) => {
                    let why = self.why_no_match_in(item, y, &here, Mode::Json, None);
                    if why != "the request does not match its pattern" {
                        return Some(why);
                    }
                }
                (Pattern::Record(_), _) => return Some(format!("`{}` is {}, not {}", here, kind_said(y), pattern_wanted(item))),
                // Not a map at all: what it is, as for a record written in place, `is null, not an
                // Item` (Q-1677's review).
                (Pattern::Type(t), _) if record(self, t) && !matches!(y, Value::Map(_)) => {
                    return Some(format!("`{}` is {}, not {}", here, kind_said(y), pattern_wanted(item)));
                }
                (Pattern::Type(t), _) if record(self, t) => {
                    let ty = Ty { names: vec![t.clone()], optional: false, elem: None, fields: None };
                    if let Err(why) = crate::record::fits(&self.types, &ty, y, true) {
                        return Some(why.place_said(&here, t));
                    }
                }
                (Pattern::List(..), Value::List(_)) if any_length(item) => {
                    if let Some(why) = self.list_item_said(item, y, &here) {
                        return Some(why);
                    }
                }
                _ if !self.pattern_fits(item, y, false) => {
                    return Some(format!("`{}` is {}, not {}", here, kind_said(y), pattern_wanted(item)));
                }
                _ => {}
            }
        }
        None
    }

    /// Whether `x` could match `p`, by its type and shape only: what `why_no_match` reads.
    fn pattern_fits(&self, p: &Pattern, x: &Value, lenient: bool) -> bool {
        match p {
            // A type of the program's that is not a record (a set of strings, another name for a
            // scalar): read as `make` reads it, so the field it misses is the one said
            // (FEEDBACK58.md, Q-874; branch cache-and-migrate). A record is taken as fitting, as
            // its defaults are code of the program's, not run here.
            Pattern::Type(t) if self.types.get(t).is_some_and(|td| !td.is_record()) => self.named_fits(t, x, lenient, 0),
            Pattern::Type(t) if self.types.contains_key(t) => true,
            Pattern::Type(t) if t == "dec" => as_dec(x).is_some(),
            Pattern::Type(t) if t == "money" => crate::money::from_data(x).is_ok(),
            Pattern::Type(t) => type_name_matches(t, x) || (lenient && matches!(x, Value::Str(s) if coerce(t, s).is_some())),
            Pattern::Lit(l) => {
                let lv = lit_value(l);
                equal(&lv, x) || (lenient && matches!(x, Value::Str(s) if coerce(lv.type_name(), s).is_some_and(|c| equal(&c, &lv))))
            }
            Pattern::Alt(ps) => ps.iter().any(|q| self.pattern_fits(q, x, lenient)),
            Pattern::As(q, _) => self.pattern_fits(q, x, lenient),
            Pattern::List(items, None) if items.len() == 1 => matches!(x, Value::List(l) if l.iter().all(|y| self.pattern_fits(&items[0], y, lenient))),
            _ => true,
        }
    }

    /// Each item of a JSON list against `item`, the one pattern of a `[T]` (see `match_pat`): the
    /// list kept as it came, as a list of one was, and the names an item binds bound as a form's
    /// list binds them (Q-1677).
    #[inline(never)]
    fn json_items_match(&mut self, item: &Pattern, l: &[Value], v: &Value, env: &Env, binds: &mut Vec<(String, Value)>) -> Result<Option<Value>, Ctrl> {
        for x in l {
            if self.match_pat(item, x, Mode::Json, env, binds)?.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(v.clone()))
    }

    pub fn match_pat(
        &mut self,
        p: &Pattern,
        v: &Value,
        mode: Mode,
        env: &Env,
        binds: &mut Vec<(String, Value)>,
    ) -> Result<Option<Value>, Ctrl> {
        let lenient = mode == Mode::Lenient;
        Ok(match p {
            Pattern::Wild => Some(v.clone()),
            Pattern::Bind(n) => {
                binds.push((n.to_string(), v.clone()));
                Some(v.clone())
            }
            Pattern::Lit(l) => {
                let lv = lit_value(l);
                if equal(&lv, v) {
                    Some(v.clone())
                } else if let (true, Value::Str(s)) = (lenient, v) {
                    coerce(lv.type_name(), s).filter(|c| equal(c, &lv))
                } else {
                    None
                }
            }
            // A record: the value made as `User(v)` makes it. A request's (a route's `json`, `form`
            // and query fields) by the request's walk, held to its limit; the program's own `match`
            // as 0.8.8 made it, where a value the program built 600 deep was refused and a match in
            // a loop took time in its square (FEEDBACK75.md, Q-1080's review; branch feedback75).
            Pattern::Type(t) if self.types.contains_key(t) => {
                let ty = Ty { names: vec![t.clone()], optional: false, elem: None, fields: None };
                if mode == Mode::Strict { crate::record::make_program(self, &ty, v, lenient)? } else { crate::record::make(self, &ty, v, lenient)? }.ok()
            }
            // A decimal from an int, numeric text or a JSON number, in
            // any pattern: what it is given is converted.
            Pattern::Type(t) if t == "dec" => as_dec(v).map(Value::Dec),
            // Money from data, held to `money.of`'s rules (FEEDBACK50.md, Q-621; branch
            // feedback50-fixes).
            Pattern::Type(t) if t == "money" => crate::money::from_data(v).ok(),
            Pattern::Type(t) => {
                if type_name_matches(t, v) {
                    Some(v.clone())
                } else if let (true, Value::Str(s)) = (lenient, v) {
                    coerce(t, s)
                } else {
                    None
                }
            }
            Pattern::Alt(ps) => {
                let mut found = None;
                for q in ps {
                    let mark = binds.len();
                    if let Some(x) = self.match_pat(q, v, mode, env, binds)? {
                        found = Some(x);
                        break;
                    }
                    binds.truncate(mark);
                }
                found
            }
            Pattern::As(q, n) => match self.match_pat(q, v, mode, env, binds)? {
                Some(x) => {
                    binds.push((n.clone(), x.clone()));
                    Some(x)
                }
                None => None,
            },
            // `{ tag: [str] }` in a query or a form: every value of that name
            // (FEEDBACK26.md, Q-200; branch feedback26-fixes).
            Pattern::List(items, None) if lenient && items.len() == 1 => {
                let Value::List(l) = v else { return Ok(None) };
                let mut out = Vec::with_capacity(l.len());
                for x in l.iter() {
                    let Some(y) = self.match_pat(&items[0], x, mode, env, binds)? else { return Ok(None) };
                    out.push(y);
                }
                Some(Value::list(out))
            }
            Pattern::List(items, rest) => {
                let Value::List(l) = v else { return Ok(None) };
                if l.len() < items.len() || (rest.is_none() && l.len() != items.len()) {
                    // In a request's `json`, `[T]` is a list of T of any length, as in a form or a
                    // query, where it took exactly one item: `[]` and `[1, 2, 3]` are `tags:
                    // [int]`, and so for a type of the program's, a record written in place, a
                    // list (FEEDBACK108.md, Q-1677; branch feedback107-109; user decision
                    // 2026-12-04). Asked only of a list of another length than the pattern's, so
                    // that one that fits, and the program's own `match [x]`, pay nothing more.
                    if mode == Mode::Json && rest.is_none() && items.len() == 1 {
                        return self.json_items_match(&items[0], &l[..], v, env, binds);
                    }
                    return Ok(None);
                }
                for (q, x) in items.iter().zip(l.iter()) {
                    if self.match_pat(q, x, mode, env, binds)?.is_none() {
                        return Ok(None);
                    }
                }
                if let Some(Some(n)) = rest {
                    // In a script, the rest is a list made, paid for as one: `let [h, ..t] = huge`
                    // copied a list of 3 million for nothing, past the script's time
                    // (FEEDBACK75.md, Q-1055, found in review; branch feedback75).
                    if self.fuel != u64::MAX && (l.len() - items.len()).saturating_mul(8) > crate::script::SCRIPT_BYTES {
                        return fail(0, "the script made a value larger than 1 MB");
                    }
                    let tail = Value::list(l[items.len()..].to_vec());
                    let tail = if self.fuel != u64::MAX { self.script_made(tail, 0)? } else { tail };
                    binds.push((n.clone(), tail));
                }
                Some(v.clone())
            }
            Pattern::Record(fields) => {
                if !matches!(v, Value::Map(_)) {
                    return Ok(None);
                }
                for f in fields {
                    let sub_mode = match mode {
                        Mode::Request if f.path[0] == "json" => Mode::Json,
                        Mode::Request => Mode::Lenient,
                        m => m,
                    };
                    let found = get_path(v, &f.path);
                    // A blank field of a query or a form, as a search form sends one left empty,
                    // is one not sent when there is a default: `?page=` was a 400 (FEEDBACK47.md,
                    // Q-543; branch feedback40-43).
                    // Not a `str` field: there blank text is text, a password of spaces included
                    // (found in review).
                    let text_field = matches!(&f.pat, Pattern::Type(t) if t == "str" || t == "any");
                    let blank = sub_mode == Mode::Lenient && f.default.is_some() && !text_field && matches!(&found, Some(Value::Str(s)) if s.trim().is_empty());
                    let val = match (found, &f.default) {
                        (Some(x), _) if !matches!(x, Value::Nil) && !blank => x,
                        (_, Some(d)) => {
                            // A default is taken as written: `limit: int = null`
                            // binds null when the field is missing.
                            let d = self.eval(d, env)?;
                            if f.pat.is_type_test() {
                                binds.push((f.path.last().unwrap().clone(), d));
                                continue;
                            }
                            // The same, under a name of its own (see `privacy`).
                            if let Pattern::As(q, n) = &f.pat {
                                if q.is_type_test() {
                                    binds.push((n.clone(), d));
                                    continue;
                                }
                            }
                            d
                        }
                        (Some(x), None) => x,
                        (None, None) => return Ok(None),
                    };
                    let mark = binds.len();
                    let Some(x) = self.match_pat(&f.pat, &val, sub_mode, env, binds)? else {
                        return Ok(None);
                    };
                    // `pairs: [{ k: str, v: int }]` in a request's `json` binds `pairs`, the list
                    // as it came, each item held to the record; never `k` and `v`, which no one
                    // item of a list of any length can give (FEEDBACK108.md, Q-1677; branch
                    // feedback107-109; user decision 2026-12-04).
                    if sub_mode == Mode::Json {
                        let named = match &f.pat {
                            Pattern::As(q, n) if q.is_json_item_list() => Some(n.clone()),
                            p if p.is_json_item_list() => f.path.last().cloned(),
                            _ => None,
                        };
                        if let Some(n) = named {
                            binds.truncate(mark);
                            binds.push((n, x));
                            continue;
                        }
                    }
                    // `{ limit: int }` binds `limit`.
                    if binds.len() == mark && f.pat.is_type_test() {
                        binds.push((f.path.last().unwrap().clone(), x));
                    }
                }
                Some(v.clone())
            }
        })
    }

    // ---- HTML ----------------------------------------------------------

    /// A tag's attributes: what `{...map}` spreads, and the ones written out.
    fn eval_attrs(&mut self, el: &HtmlEl, env: &Env) -> Result<(Vec<(String, Value)>, Vec<(String, Value)>), Ctrl> {
        let mut spread = Vec::new();
        let mut explicit = Vec::new();
        for (name, val) in &el.attrs {
            match val {
                AttrVal::Bool => explicit.push((name.clone(), Value::Bool(true))),
                // Refused when the program is loaded; never written all the same.
                AttrVal::Expr(_) if code_from_data(&el.tag, &el.attrs, name, val) => {}
                AttrVal::Expr(e) => explicit.push((name.clone(), self.eval(e, env)?)),
                AttrVal::Spread(e) => match self.eval(e, env)? {
                    Value::Map(m) => spread.extend(m.iter().map(|(k, v)| (k.to_string(), v.clone()))),
                    Value::Nil => {}
                    other => {
                        return fail(el.line, format!("`{{...}}` in <{}> needs a map, got {}", el.tag, other.type_name()))
                    }
                },
            }
        }
        Ok((spread, explicit))
    }

    fn render_el(&mut self, el: &HtmlEl, env: &Env) -> Result<String, Ctrl> {
        // Room for what it made last time, at once.
        use std::sync::atomic::Ordering::Relaxed;
        // Written through a `Held` text: the page stops at `--max-memory`, as any text a request
        // makes, and is not made past it (FEEDBACK71.md, Q-977, found in review: a list of 200
        // long texts made a 1.26 GB page under a 1 MB limit; branch security).
        let mut out = Held::with_capacity(el.facts.last_len.load(Relaxed));
        self.literals += 1;
        let r = self.render_el_into(el, env, &mut out);
        self.literals -= 1;
        r?;
        // The page's place lost (see `page_back_to_html`): at the end of the outermost literal
        // outside a component, the page with its layout, `<html>` or not, as the place stays lost
        // to the request's end; never in a value made inside it, which may be written anywhere
        // in the page, or kept (coverage of 0.8.7, Q-1116; branch coverage-087).
        if self.ns == crate::foreign::LOST && self.literals == 0 && !self.in_component {
            page_back_to_html(&mut out);
        }
        let out = out.into_text().map_err(|o| o.at(el.line))?;
        el.facts.last_len.store(out.len(), Relaxed);
        Ok(out)
    }

    fn render_el_into(&mut self, el: &HtmlEl, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        let f = &el.facts;
        if f.component {
            return self.render_component_into(el, env, out);
        }
        if self.select_want.is_some() && (el.tag == "option" || el.tag == "optgroup") {
            return self.render_option_into(el, env, out);
        }
        // Inside `<svg>` or `<math>`, or at one, where the parser is is followed (see
        // `render_el_ns`): a page without them asks this, and nothing more; nor does one in HTML
        // in which nothing depends on it (`ElFacts::ns_free`; FEEDBACK71.md, Q-969; branch
        // security).
        if self.ns.now != Ns::Html || (f.ns_opens && !f.ns_free) {
            // Inside `<svg>`, one in which nothing depends on where the parser is, and nothing
            // ends foreign content, writes the same and leaves the parser where it was: written
            // as in HTML, where the parser is set aside (a chart's `<circle cx={x}/>`).
            if f.ns_free && !f.breaks {
                let here = std::mem::take(&mut self.ns);
                let r = self.render_el_into(el, env, out);
                self.ns = here;
                return r;
            }
            // One whose tag, and those its pieces hold, change nothing of where the parser is
            // there (`ElFacts::ns_still`): written as in HTML, where the parser stays, its values
            // looked at (a chart's `<text x={x}>{label}</text>`).
            if f.ns_still && matches!(self.ns.now, Ns::Svg | Ns::Math | Ns::Unsure) {
                if f.pieces_root {
                    self.make_pieces(el, env)?;
                    return self.render_pieces::<STILL>(el, env, out);
                }
                return self.render_tag_into::<STILL>(el, env, out);
            }
            return self.render_el_ns(el, env, out);
        }
        // An element whose HTML never changes is made once.
        if f.fixed {
            if let Some(h) = f.html_once.get() {
                out.push_str(h);
                return Ok(());
            }
            let start = out.len();
            self.render_tag_into::<PLAIN>(el, env, out)?;
            let _ = f.html_once.set(Arc::from(&out[start..]));
            return Ok(());
        }
        // Tags that never change: their HTML is in pieces, made once. Not a <pre>, whose text,
        // known only as it is written, may need a newline before it (FEEDBACK48.md, Q-572;
        // branch main). Worked out when it was parsed (`ElFacts::pieces_root`), where its tag was
        // read for it on each render (FEEDBACK71.md, Q-969; branch security).
        if f.pieces_root {
            self.make_pieces(el, env)?;
            return self.render_pieces::<PLAIN>(el, env, out);
        }
        self.render_tag_into::<PLAIN>(el, env, out)
    }

    /// A child the renderer writes as a value (`{raw(x)}`, `{children}`, a view's or a
    /// component's html), inside foreign content: what the parser makes of it there, read from
    /// what was written (`foreign::written`). A script in it that was made for HTML (`let s =
    /// <script>{raw(x)}</script>`, then `<svg>{s}</svg>`; markup given to a view's attribute)
    /// has its text put in CDATA sections there; and a `<p>` in it, which ends foreign content,
    /// is followed (FEEDBACK71.md, Q-969, found in review; branch security).
    fn render_unseen(&mut self, out: &mut Held, line: impl FnOnce() -> u32, f: impl FnOnce(&mut Self, &mut Held) -> Result<(), Ctrl>) -> Result<(), Ctrl> {
        let at = out.len();
        let here = self.ns;
        let r = f(self, out);
        if here.now != Ns::Html {
            let (after, fixed, ended) = crate::foreign::written(here, out.get(at..).unwrap_or(""));
            self.ns = after;
            if let Some(t) = fixed {
                out.truncate(at);
                out.push_str(&t);
            }
            if let Some(e) = ended {
                self.ending_written(line(), e);
            }
        }
        r
    }

    /// Raw markup that stopped inside a comment, a tag, ... whose end `foreign::written` wrote:
    /// said once for each line of the program that wrote it, with the program's file and line
    /// (the value's, else its element's), in the log as other warnings are (coverage of 0.8.7,
    /// Q-1116; the user, 2026-11-19: the endings written, a line the first time).
    #[cold]
    #[inline(never)]
    fn ending_written(&self, line: u32, e: crate::foreign::Ending) {
        static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        let at = Place::new(self.cur_file.as_ref(), line).to_string();
        {
            let mut said = SAID.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if said.contains(&at) {
                return;
            }
            said.push(at.clone());
        }
        let words = e.words();
        crate::httpd::warning_line(&if at.is_empty() { words } else { format!("{}: {}", at, words) });
    }

    /// A child that may write a value, inside foreign content: a value that holds no markup (a
    /// text, a number, a map, all written escaped) as it is, with nothing more; html, a list
    /// holding some, and what a branch or a loop wrote, read again (`render_unseen`), as only
    /// those can hold a `<script>` (FEEDBACK71.md, Q-969, found in review; branch security).
    fn render_value_ns(&mut self, e: &Expr, env: &Env, out: &mut Held, el_line: u32) -> Result<(), Ctrl> {
        // The value's line for the log, else its element's (see `ending_written`).
        let line = || match crate::debug::expr_line(e) {
            0 => el_line,
            l => l,
        };
        match e {
            Expr::If(..) | Expr::For(..) | Expr::Match(..) | Expr::Block(_) | Expr::Binary(BinOp::And | BinOp::Or, ..) => {
                self.render_unseen(out, line, |this, out| this.render_expr_into(e, env, out))
            }
            _ => {
                let v = self.eval(e, env)?;
                if holds_markup(&v) {
                    self.render_unseen(out, line, |this, out| {
                        if this.render_shown(&v, out) {
                            this.error_shown(&v, line());
                        }
                        Ok(())
                    })
                } else {
                    if self.render_shown(&v, out) {
                        self.error_shown(&v, line());
                    }
                    Ok(())
                }
            }
        }
    }

    /// `el`'s pieces, made on its first render (see `ElFacts::pieces`).
    #[inline]
    fn make_pieces(&mut self, el: &HtmlEl, env: &Env) -> Result<(), Ctrl> {
        if el.facts.pieces.get().is_none() {
            self.build_pieces(el, env)?;
        }
        Ok(())
    }

    #[cold]
    fn build_pieces(&mut self, el: &HtmlEl, env: &Env) -> Result<(), Ctrl> {
        let mut pieces = Vec::new();
        let mut html = Held::new();
        self.pieces_into(el, env, &mut pieces, &mut html)?;
        let html = html.into_text().map_err(|o| o.at(el.line))?;
        if !html.is_empty() {
            pieces.push(Piece::Html(html.into()));
        }
        let _ = el.facts.pieces.set(pieces);
        Ok(())
    }

    /// `el` written from its pieces (`M`: see `render_tag_into`).
    #[inline]
    fn render_pieces<const M: u8>(&mut self, el: &HtmlEl, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        let f = &el.facts;
        // In an `<svg>` (or out of it, in a `<foreignObject>`): see `in_svg`.
        let outer = f.svg.map(|v| std::mem::replace(&mut self.in_svg, v));
        let r = (|| {
            for p in f.pieces.get().expect("set above") {
                match p {
                    Piece::Html(h) => push_short(out, h),
                    Piece::Expr(e) if M != PLAIN && writes_value(e) => self.render_value_ns(e, env, out, el.line)?,
                    Piece::Expr(e) => self.render_expr_into(e, env, out)?,
                    Piece::El(e) if M != PLAIN && e.facts.component => self.render_unseen(out, || e.line, |this, out| this.render_el_into(e, env, out))?,
                    Piece::El(e) => self.render_el_into(e, env, out)?,
                }
            }
            Ok(())
        })();
        if let Some(v) = outer {
            self.in_svg = v;
        }
        r
    }

    /// An element inside `<svg>` or `<math>`, or one that opens them: written as in HTML, where
    /// the browser's parser will be is followed as it goes (`crate::foreign`), for a `<script>`
    /// it reads as SVG's or MathML's (FEEDBACK71.md, Q-969; branch security).
    #[cold]
    fn render_el_ns(&mut self, el: &HtmlEl, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        let f = &el.facts;
        // Its HTML, made once, is the same wherever it stands; but where one in it may end
        // foreign content (`<p>`), which the parser is then out of, it is written as it goes.
        if f.fixed && (!f.breaks || matches!(self.ns.now, Ns::Html | Ns::Unsure)) {
            if let Some(h) = f.html_once.get() {
                out.push_str(h);
                return Ok(());
            }
            let start = out.len();
            self.render_tag_into::<FOLLOW>(el, env, out)?;
            let _ = f.html_once.set(Arc::from(&out[start..]));
            return Ok(());
        }
        // Its pieces, where what their tags open changes nothing of where the parser is: what is
        // in an HTML element, or in SVG's or MathML's elements that are none of `foreign::Kind`'s.
        if f.pieces_root {
            let outer = self.ns;
            let inner = crate::foreign::enter(outer, f.ns);
            let plain = match inner.now {
                Ns::Html | Ns::Unsure => true,
                Ns::Svg | Ns::Math => f.pieces_plain,
                _ => false,
            };
            if plain {
                self.make_pieces(el, env)?;
                self.ns = inner;
                let r = self.render_pieces::<FOLLOW>(el, env, out);
                self.ns = crate::foreign::leave(outer, inner, self.ns);
                return r;
            }
        }
        self.render_tag_into::<FOLLOW>(el, env, out)
    }

    /// An option (or a group of them) of a `<select value={...}>`, made each time: ` selected` on
    /// the first the value names, as the browser shows a select given that value; for a list
    /// (`<select multiple>`), on each it names. An option's value is its `value`, else its text,
    /// spaces trimmed and run together, as the browser reads it; one marked `selected` already
    /// stays as written (FEEDBACK55.md, Q-758 and Q-761; branch feedback55).
    fn render_option_into(&mut self, el: &HtmlEl, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        let start = out.len();
        let option = el.tag == "option";
        // An option whose HTML never changes is made once, as elsewhere, and marked here.
        match el.facts.html_once.get() {
            Some(h) if option && el.facts.fixed => out.push_str(h),
            _ => {
                // Where the parser is, inside `<svg>` (see `render_el_ns`; FEEDBACK71.md, Q-969;
                // branch security).
                if self.ns.now != Ns::Html {
                    self.render_tag_into::<FOLLOW>(el, env, out)?;
                } else {
                    self.render_tag_into::<PLAIN>(el, env, out)?;
                }
                if option && el.facts.fixed {
                    let _ = el.facts.html_once.set(Arc::from(&out[start..]));
                }
            }
        }
        let html = &out[start..];
        let (Some(want), Some(end), true) = (self.select_want.as_mut(), html.find('>'), option) else { return Ok(()) };
        let tag = &html[..end];
        if want.done || start_tag_attr(tag, "selected").is_some() {
            return Ok(());
        }
        let named = match start_tag_attr(tag, "value") {
            Some(v) => want.values.iter().any(|w| w == v),
            None => {
                let text = html[end + 1..html.len() - "</option>".len()].split_ascii_whitespace().collect::<Vec<_>>().join(" ");
                want.values.iter().any(|w| *w == text)
            }
        };
        if named {
            want.done = !want.many;
            out.insert_str(start + "<option".len(), " selected");
        }
        Ok(())
    }

    /// `el` as pieces (see `ElFacts::pieces`): its tags and those of the
    /// elements in it like it as HTML, the rest as it is, to render each time.
    fn pieces_into(&mut self, el: &HtmlEl, env: &Env, pieces: &mut Vec<Piece>, html: &mut Held) -> Result<(), Ctrl> {
        html.push('<');
        html.push_str(&el.tag);
        self.render_attrs_fast(el, env, html)?;
        html.push('>');
        if el.facts.void {
            return Ok(());
        }
        for c in &el.children {
            match c {
                // Not an `<svg>` or a `<foreignObject>`, which change what is in them (`in_svg`),
                // nor a `<math>` (`ElFacts::flat`; FEEDBACK71.md, Q-969; branch security).
                HtmlChild::El(e) if e.facts.flat => self.pieces_into(e, env, pieces, html)?,
                HtmlChild::Expr(e @ Expr::Lit(Lit::Str(_))) => self.render_expr_into(e, env, html)?,
                _ => {
                    if !html.is_empty() {
                        pieces.push(Piece::Html(std::mem::take(html).into_text().map_err(|o| o.at(el.line))?.into()));
                    }
                    pieces.push(match c {
                        HtmlChild::El(e) => Piece::El(e.clone()),
                        HtmlChild::Expr(e) => Piece::Expr(e.clone()),
                    });
                }
            }
        }
        html.push_str("</");
        html.push_str(&el.tag);
        html.push('>');
        Ok(())
    }

    /// `el`'s tags and contents, as `M` says: `PLAIN` in HTML; `FOLLOW`, inside `<svg>` or
    /// `<math>` or at one, following where the browser's parser will be (see `render_el_ns`);
    /// `STILL` there for an element that changes nothing of it (`ElFacts::ns_still`), its values
    /// looked at as `FOLLOW` looks at them.
    fn render_tag_into<const M: u8>(&mut self, el: &HtmlEl, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        let f = &el.facts;
        if f.html {
            out.push_str("<!doctype html>");
        }
        let tag_start = out.len();
        out.push('<');
        out.push_str(&el.tag);
        // Most elements have no spread, no `class=` and are no <textarea>:
        // their attributes are written as they are evaluated.
        let select = el.tag == "select";
        if select {
            // Only its own value (one left by a select whose attributes failed is not).
            self.select_pending = None;
        }
        let text_value = if f.plain_attrs { self.render_attrs_fast(el, env, out)?; None } else { self.render_attrs(el, env, out)? };
        out.push('>');
        // Where its contents are to the parser, inside `<svg>` or `<math>` or at one: its
        // attributes, written, say it for an `<annotation-xml>`'s `encoding` and a `<font>`'s
        // `color`, `face` and `size` (FEEDBACK71.md, Q-969; branch security).
        let ns = (M == FOLLOW).then(|| {
            let outer = self.ns;
            let kind = match f.ns {
                crate::foreign::Kind::AnnotationAsk | crate::foreign::Kind::FontAsk => crate::foreign::kind_written(f.ns, &out[tag_start..]),
                k => k,
            };
            let inner = crate::foreign::enter(outer, kind);
            self.ns = inner;
            (outer, inner)
        });
        if f.void {
            if let Some((outer, inner)) = ns {
                self.ns = crate::foreign::leave(outer, inner, inner);
            }
            return Ok(());
        }
        let r = if select {
            // Its options, against its value (see `render_option_into`).
            match self.select_pending.take().map(|v| SelectWant::of(&v)).transpose().map_err(|o| o.at(el.line)) {
                Ok(want) => {
                    let outer = std::mem::replace(&mut self.select_want, want);
                    let r = self.render_contents::<M>(el, env, text_value, out);
                    self.select_want = outer;
                    r
                }
                Err(e) => Err(e),
            }
        } else if let Some(v) = f.svg {
            let outer = std::mem::replace(&mut self.in_svg, v);
            let r = self.render_contents::<M>(el, env, text_value, out);
            self.in_svg = outer;
            r
        } else {
            self.render_contents::<M>(el, env, text_value, out)
        };
        // Back where it was, its error too.
        if let Some((outer, inner)) = ns {
            self.ns = crate::foreign::leave(outer, inner, self.ns);
        }
        r?;
        out.push_str("</");
        out.push_str(&el.tag);
        out.push('>');
        Ok(())
    }

    /// An element's contents (`M`: see `render_tag_into`).
    fn render_contents<const M: u8>(&mut self, el: &HtmlEl, env: &Env, text_value: Option<String>, out: &mut Held) -> Result<(), Ctrl> {
        let f = &el.facts;
        match text_value {
            Some(t) => {
                // The browser drops a first newline here: one more keeps the text's own
                // (FEEDBACK48.md, Q-572; branch main).
                if t.starts_with('\n') {
                    out.push('\n');
                }
                out.push_str(&escape(&t))
            }
            // A script is code to the browser, where HTML escaping means
            // nothing: a value goes in as JSON (a JS value, `<` escaped), and
            // HTML (`raw(...)`) as it is, but without `</` or `<!--`, so
            // neither can end the element early.
            None if el.tag == "script" => {
                // One the parser reads as SVG's or MathML's, its text markup: HTML in it goes in a
                // CDATA section (`foreign_script_html`; FEEDBACK71.md, Q-969; branch security).
                let foreign = M == FOLLOW && self.ns.script_is_foreign();
                let start = out.len();
                for c in &el.children {
                    match c {
                        // Its own text is code, which the browser does not unescape: written as it
                        // is, but for `</` and `<!--` (FEEDBACK35.md, Q-428; branch feedback27-35-fixes).
                        HtmlChild::Expr(Expr::Lit(Lit::Str(s))) => out.push_str(&script_text(s)),
                        HtmlChild::Expr(e) => {
                            let v = self.eval(e, env)?;
                            // `{dev && raw(x)}`, `{if dev { raw(x) }}`: what puts something in or
                            // not, which nothing then, where `false` or `null` was left in the
                            // script (FEEDBACK53.md, Q-682; found in review).
                            let maybe = matches!(e, Expr::Binary(BinOp::And, ..) | Expr::If(_, _, None));
                            if !(maybe && matches!(v, Value::Nil | Value::Bool(false))) {
                                match &v {
                                    Value::Html(h) if foreign => {
                                        let open = in_cdata(&out[start..]);
                                        foreign_script_html(h, open, out);
                                    }
                                    _ => script_value(&v, out),
                                }
                            }
                        }
                        c => self.render_child(c, env, out)?,
                    }
                }
            }
            // A style sheet is raw text to the browser: `.a > b` must stay as written. Each `<` is
            // CSS's `\3c `, the same character to CSS: in HTML the text cannot end the element
            // early, and inside `<svg>` or `<math>`, where it is markup, it cannot start an
            // element, wherever the `<style>` was made (FEEDBACK51.md, Q-646; branch
            // feedback51-fixes).
            None if f.style => {
                for c in &el.children {
                    if let HtmlChild::Expr(e) = c {
                        let v = self.eval(e, env)?;
                        // Nothing, as elsewhere in markup (FEEDBACK81.md, Q-1272, found in review).
                        if let Value::Err(..) = v {
                            self.error_shown(&v, el.line);
                            continue;
                        }
                        // Each `<` written as it is reached, into the page, held.
                        match sheet_text(&v) {
                            Ok(t) => {
                                let mut parts = t.split('<');
                                out.push_str(parts.next().unwrap_or(""));
                                for p in parts {
                                    out.push_str("\\3c ");
                                    out.push_str(p);
                                }
                            }
                            Err(_) => out.stop(),
                        }
                    }
                }
            }
            None => {
                let start = out.len();
                for c in &el.children {
                    if M != PLAIN && unseen(c) {
                        match c {
                            HtmlChild::Expr(e) => self.render_value_ns(e, env, out, el.line)?,
                            c => self.render_unseen(
                                out,
                                || match c {
                                    HtmlChild::El(x) => x.line,
                                    HtmlChild::Expr(_) => el.line,
                                },
                                |this, out| this.render_child(c, env, out),
                            )?,
                        }
                    } else {
                        self.render_child(c, env, out)?;
                    }
                }
                // A <pre>, <textarea> or <listing> whose text starts with a newline: the browser
                // drops the first one after the start tag, so one more is written, and the text
                // the page shows is the one written (FEEDBACK48.md, Q-572; branch main).
                if out.as_bytes().get(start) == Some(&b'\n') && drops_first_newline(&el.tag) {
                    out.insert(start, '\n');
                }
            }
        }
        Ok(())
    }

    /// Attributes in general: spread maps, `class=` merged with `.classes`,
    /// a <textarea>'s value as its text (returned).
    fn render_attrs(&mut self, el: &HtmlEl, env: &Env, out: &mut Held) -> Result<Option<String>, Ctrl> {
        // Each value's text held as the page is (FEEDBACK71.md, Q-977; branch security).
        let held = |v: &Value, out: &mut Held| match v.display_held() {
            Ok(t) => t,
            Err(_) => {
                out.stop();
                String::new()
            }
        };
        if let Some(id) = &el.id {
            let v = self.eval(id, env)?;
            let t = held(&v, out);
            out.push_str(" id=\"");
            escape_into(&t, out);
            out.push('"');
        }
        let mut classes = Vec::new();
        for c in &el.classes {
            let v = self.eval(c, env)?;
            classes.push(held(&v, out));
        }
        let mut rest = String::new();
        // Written-out attributes win over spread ones, except `class`,
        // where both count.
        let (spread, explicit) = self.eval_attrs(el, env)?;
        // Spread keys are data, often from outside: only plain attribute
        // names, and no event handlers (`onclick`) or `srcdoc`, which run
        // the value as code or as a page.
        // Names are compared as the browser does (`ACTION` is `action`), so
        // a spread key cannot stand in for a written attribute.
        // A spread's keys follow the rules of the same ones written out: `className` is `class`
        // and `htmlFor` is `for`, as React's, and `onClick: f` a handler, which only the browser
        // has (its `…Capture` refused, as written out), where they were written as they were or
        // dropped (FEEDBACK48.md, Q-567; branch main).
        let mut kept = Vec::with_capacity(spread.len());
        for (n, v) in spread {
            let lower = n.to_ascii_lowercase();
            if matches!(v, Value::Func(_) | Value::Builtin(..)) && is_react_handler(&lower) {
                if let Err(m) = crate::parser::react_event(&el.tag, &n, &lower[2..]) {
                    return fail(el.line, m);
                }
                continue;
            }
            let n = match lower.as_str() {
                "classname" => "class".to_string(),
                "htmlfor" => "for".to_string(),
                _ => n,
            };
            if spread_attr_allowed(&n) {
                kept.push((n, v));
            }
        }
        let spread = kept;
        let mut written: HashSet<String> = explicit.iter().map(|(n, _)| attr_key(n)).collect();
        // Written classes first, then the spread's.
        let (spread_class, spread): (Vec<_>, Vec<_>) = spread.into_iter().partition(|(n, _)| attr_key(n) == "class");
        let mut entries: Vec<(String, Value)> = Vec::new();
        for (n, v) in spread {
            // Once each: the first of `href` and `HREF` in a spread.
            if !(attr_key(&n) == "id" && el.id.is_some()) && written.insert(attr_key(&n)) {
                entries.push((n, v));
            }
        }
        // A spread's `name` or `id` that `document` would take for one of its own properties
        // (see `document_takes`; FEEDBACK71.md, Q-979; branch security).
        if let Some(takes) = document_takes(&el.tag) {
            entries.retain(|(n, v)| !(attr_key(n) == "name" && names_document(v)));
            let named = || {
                explicit.iter().any(|(n, _)| attr_key(n) == "name")
                    || entries.iter().any(|(n, v)| {
                        attr_key(n) == "name"
                            && match v {
                                Value::Str(s) | Value::Css(s) => !s.is_empty(),
                                Value::Html(h) => !h.is_empty(),
                                Value::Nil | Value::Bool(_) => false,
                                _ => true,
                            }
                    })
            };
            if takes == DocumentTakes::Id || (takes == DocumentTakes::IdWithName && named()) {
                entries.retain(|(n, v)| !(attr_key(n) == "id" && names_document(v)));
            }
        }
        entries.extend(explicit.iter().cloned());
        entries.extend(spread_class);
        // A textarea's value is its text, not an attribute.
        let mut text_value: Option<String> = None;
        for (name, v) in entries {
            // `@click` handlers only exist in the browser; `bind:value={x}`
            // renders as `value`.
            if name.starts_with('@') || name == "key" {
                continue;
            }
            let name = name.strip_prefix("bind:").unwrap_or(&name).to_string();
            let name = name.as_str();
            if !attr_name_ok(name) {
                continue;
            }
            // Here too: an element with `class=`, a spread or a textarea (FEEDBACK46.md, Q-531;
            // branch feedback40-43).
            let v = style_value(name, v, out);
            // An error value is no attribute's, as a child's shows nothing (FEEDBACK81.md, Q-1272;
            // branch feedback72-81).
            if let Value::Err(..) = v {
                self.error_shown(&v, el.line);
                continue;
            }
            if let Some(e) = err_inside(name, &v) {
                self.error_shown(e, el.line);
            }
            let v = match (&v, name) {
                _ if url_attr(name) && shows_unsafe_attr_url(&el.tag, name, &v) => Value::str(BLOCKED_URL),
                _ if anim_value_attr(&el.tag, name) && shows_script_url_in_list(&v) => Value::str(BLOCKED_URL),
                _ if shows_unsafe_refresh(&el.tag, name, &v) => Value::str(BLOCKED_URL),
                (Value::Str(s) | Value::Css(s), "href" | "src" | "action" | "formaction" | "poster") if !self.base.is_empty() => {
                    Value::str(self.with_base(s))
                }
                _ => v,
            };
            if name == "value" && el.tag == "textarea" {
                text_value = Some(if matches!(v, Value::Nil) {
                    String::new()
                } else {
                    match v.display_held() {
                        Ok(t) => t,
                        Err(_) => {
                            out.stop();
                            String::new()
                        }
                    }
                });
                continue;
            }
            // Browsers ignore `value` on a select: its options show it (FEEDBACK55.md, Q-758;
            // branch feedback55).
            if name == "value" && el.tag == "select" {
                self.select_pending = Some(v);
                continue;
            }
            if name.eq_ignore_ascii_case("class") {
                match &v {
                    Value::Nil | Value::Bool(false) | Value::Func(_) | Value::Builtin(..) => {}
                    Value::Str(s) | Value::Css(s) => classes.push(s.to_string()),
                    // A map's keys that are true and a list's words, as clsx gives them
                    // (FEEDBACK48.md, Q-566; branch main).
                    Value::List(_) | Value::Map(_) | Value::Bool(true) => {
                        let mut words = Held::new();
                        class_words(&v, &mut words);
                        match words.into_text() {
                            Ok(w) if !w.is_empty() => classes.push(w),
                            Ok(_) => {}
                            Err(_) => out.stop(),
                        }
                    }
                    other => classes.push(held(other, out)),
                }
                continue;
            }
            match v {
                // Written out, not a spread's: the browser takes none from one.
                Value::Func(c) if name == "action" && el.tag == "form" && el.attrs.iter().any(|(n, _)| n == "action") => rest.push_str(&self.form_door(el, &c)),
                Value::Bool(b) => write_bool_attr(name, b, &mut rest),
                // A function, as in `write_attr` (found in review).
                Value::Nil | Value::Func(_) | Value::Builtin(..) => {}
                // A builtin's error in it says `internal error`, as `json.stringify` has it: its
                // text went out in the attribute (FEEDBACK55.md, Q-773; branch feedback55).
                // Held as the page is: past `--max-memory`, the page stops (FEEDBACK71.md, Q-977;
                // branch security).
                Value::List(_) | Value::Map(_) => match attr_json(&v) {
                    Some(j) => rest.push_str(&format!(" {}=\"{}\"", name, escape(&j))),
                    None => out.stop(),
                },
                other => match other.display_held() {
                    Ok(t) => rest.push_str(&format!(" {}=\"{}\"", name, escape(&t))),
                    Err(_) => out.stop(),
                },
            }
        }
        // Written into the page, escaped, as it is read: the classes joined, escaped and quoted were
        // three copies of them first (FEEDBACK71.md, Q-977; branch security).
        if !classes.is_empty() {
            out.push_str(" class=\"");
            for (i, c) in classes.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                escape_into(c, out);
            }
            out.push('"');
        }
        out.push_str(&rest);
        // `<link .../>` in an XML answer, which is written this way alone (`ElFacts::xml_empty`), so
        // that an HTML page's elements ask nothing more (FEEDBACK79.md, Q-1259; branch
        // feedback72-81).
        if el.facts.xml_empty {
            out.push('/');
        }
        Ok(text_value)
    }

    /// Attributes of an element without spreads or `class=`, written into
    /// `out` as they are evaluated.
    fn render_attrs_fast(&mut self, el: &HtmlEl, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        if let Some(id) = &el.id {
            let v = self.eval(id, env)?;
            out.push_str(" id=\"");
            display_escaped(&v, out);
            out.push('"');
        }
        if !el.classes.is_empty() {
            out.push_str(" class=\"");
            for (i, c) in el.classes.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                let v = self.eval(c, env)?;
                display_escaped(&v, out);
            }
            out.push('"');
        }
        for (name, val) in &el.attrs {
            // `@click` handlers only exist in the browser, `key` only matters
            // there; `bind:value={x}` renders as `value`.
            if name.starts_with('@') || name == "key" {
                continue;
            }
            if code_from_data(&el.tag, &el.attrs, name, val) {
                continue;
            }
            let name = name.strip_prefix("bind:").unwrap_or(name);
            if !attr_name_ok(name) {
                continue;
            }
            // As in `render_attrs` (FEEDBACK55.md, Q-758; branch feedback55).
            if el.facts.select_value && name == "value" {
                self.select_pending = Some(match val {
                    AttrVal::Expr(Expr::Template(parts)) => {
                        // Held as a template's value is (FEEDBACK71.md, Q-977; branch security).
                        let mut t = Held::new();
                        self.template_into(parts, env, &mut t)?;
                        Value::str(t.into_text().map_err(|o| o.at(el.line))?)
                    }
                    AttrVal::Expr(e) => match self.eval(e, env)? {
                        // An error chooses no option, and is said, as everywhere in markup
                        // (FEEDBACK81.md, Q-1272, found in review; branch feedback72-81).
                        v @ Value::Err(..) => {
                            self.error_shown(&v, el.line);
                            Value::Nil
                        }
                        v => v,
                    },
                    _ => Value::Bool(true),
                });
                continue;
            }
            match val {
                // `<div aria-hidden>` is `aria-hidden="true"`, as `aria-hidden={true}` is
                // (FEEDBACK48.md, Q-564; branch main).
                AttrVal::Bool => write_bool_attr(name, true, out),
                // A template outside URL attributes goes straight in, part by part.
                AttrVal::Expr(Expr::Template(parts)) if !url_attr(name) && !anim_value_attr(&el.tag, name) => {
                    out.push(' ');
                    out.push_str(name);
                    out.push_str("=\"");
                    for p in parts {
                        match p {
                            TPart::Lit(t) => escape_into(t, out),
                            // A value in a `style` template, which the parser gave to
                            // `__css_value`: escaped for CSS and for HTML as it is written, with
                            // no text made between (FEEDBACK79.md, Q-1250; branch feedback72-81).
                            TPart::Expr(Expr::Call(f, args, _)) if args.len() == 1 && matches!(&**f, Expr::Ident(n, _) if &**n == "__css_value") => {
                                let v = self.eval(&args[0], env)?;
                                css_escaped_into(&v, out);
                            }
                            TPart::Expr(x) => {
                                let v = self.eval(x, env)?;
                                display_escaped(&v, out);
                            }
                        }
                    }
                    out.push('"');
                }
                // In a URL attribute, the whole value is checked first.
                AttrVal::Expr(Expr::Template(parts)) => {
                    // A `Held` text kept for the next, held as a template's value is: 200 long texts
                    // in one made 460 MB (FEEDBACK71.md, Q-977, found in review; branch security).
                    let mut url = std::mem::take(&mut self.spare);
                    url.clear();
                    let r = self.template_into(parts, env, &mut url);
                    if r.is_ok() {
                        self.write_url_attr(&el.tag, name, &url, out);
                    }
                    self.spare = url;
                    r?;
                }
                AttrVal::Expr(e) => {
                    let v = self.eval(e, env)?;
                    // As in `render_attrs` (FEEDBACK81.md, Q-1272; branch feedback72-81).
                    match &v {
                        Value::Err(..) => {
                            self.error_shown(&v, el.line);
                            continue;
                        }
                        Value::Map(_) => {
                            if let Some(e) = err_inside(name, &v) {
                                self.error_shown(e, el.line);
                            }
                        }
                        Value::Func(c) if name == "action" && el.tag == "form" => {
                            out.push_str(&self.form_door(el, c));
                            continue;
                        }
                        _ => {}
                    }
                    self.write_attr(&el.tag, name, v, out);
                }
                AttrVal::Spread(_) => unreachable!("render_attrs handles spreads"),
            }
        }
        Ok(())
    }

    /// A template's text, appended to `out` (unescaped).
    fn template_into<O: Text>(&mut self, parts: &[TPart], env: &Env, out: &mut O) -> Result<(), Ctrl> {
        // Into a `Held` text, a template's value, which stops at `--max-memory` as it grows: a
        // template can double a text as `+` can, and a list's text in it is written where it goes
        // (FEEDBACK71.md, Q-977; branch security). The stop is said at the line of the part that
        // made it, or of the part before a quoted one (found in review: line 0).
        let mut at = 0;
        for p in parts {
            match p {
                TPart::Lit(t) => out.push_str(t),
                TPart::Expr(x) => {
                    at = part_line(x).max(at);
                    let v = match x {
                        // A style template's value (`__css_value`), with no level of `eval` more:
                        // a number as it is (FEEDBACK79.md, Q-1250, third review's speed check).
                        Expr::Call(f, args, line) if args.len() == 1 && css_value_call(f) => match self.eval(&args[0], env)? {
                            n @ Value::Int(_) => n,
                            v => crate::builtins::css_value_of(v, *line)?,
                        },
                        x => self.eval(x, env)?,
                    };
                    match v {
                        // Trusted CSS a style's value gave back too (FEEDBACK79.md, Q-1250; branch
                        // feedback72-81).
                        Value::Str(t) | Value::Css(t) => out.push_str(&t),
                        Value::Int(n) => push_int(out, n),
                        v if self.printing => out.push_str(&crate::value::told(|| v.display())),
                        v => v.display_into(out),
                    }
                }
            }
            if out.is_over() {
                return Err(crate::httpd::OverMemory.at(at));
            }
            if self.fuel != u64::MAX && out.len() > crate::script::SCRIPT_BYTES {
                return fail(0, "the script made a value larger than 1 MB");
            }
        }
        Ok(())
    }

    /// ` name="url"` for a URL attribute of a `tag` (see `write_attr`).
    fn write_url_attr(&self, tag: &str, name: &str, url: &str, out: &mut Held) {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        if unsafe_attr_url(tag, name, url) || (anim_value_attr(tag, name) && script_url_in_list(url)) {
            out.push_str(BLOCKED_URL);
        } else if !self.base.is_empty() && matches!(name, "href" | "src" | "action" | "formaction" | "poster") {
            escape_into(&self.with_base(url), out);
        } else {
            escape_into(url, out);
        }
        out.push('"');
    }

    /// `<form action={add_note}>`, `add_note` a `server fn`: the attributes that post the form to
    /// it (see `form_action`), without those the form has written out; nothing for any other
    /// function, as before (FEEDBACK77.md, Q-1140; branch no-js).
    #[cold]
    #[inline(never)]
    fn form_door(&self, el: &HtmlEl, c: &Closure) -> String {
        let name = &c.def.name;
        if !c.def.server || !crate::form_action::takes(self, name) {
            return String::new();
        }
        let mut s = format!(" action=\"{}\"", escape(&self.with_base(&crate::form_action::door(name))));
        for (n, v) in [("method", "post"), ("enctype", "multipart/form-data")] {
            if !el.attrs.iter().any(|(a, _)| a.eq_ignore_ascii_case(n)) {
                s.push_str(&format!(" {}=\"{}\"", n, v));
            }
        }
        s
    }

    /// ` name="value"`, or ` name` for true, nothing for false and null.
    /// URLs that would run script are blocked; site paths get the mount's
    /// prefix.
    fn write_attr(&self, tag: &str, name: &str, v: Value, out: &mut Held) {
        let v = style_value(name, v, out);
        let v = match (&v, name) {
            _ if url_attr(name) && shows_unsafe_attr_url(tag, name, &v) => Value::str(BLOCKED_URL),
            _ if anim_value_attr(tag, name) && shows_script_url_in_list(&v) => Value::str(BLOCKED_URL),
            _ if shows_unsafe_refresh(tag, name, &v) => Value::str(BLOCKED_URL),
            (Value::Str(s) | Value::Css(s), "href" | "src" | "action" | "formaction" | "poster") if !self.base.is_empty() => {
                Value::str(self.with_base(s))
            }
            _ => v,
        };
        match &v {
            // `aria-expanded={false}` is `aria-expanded="false"`, `disabled={false}` nothing
            // (FEEDBACK48.md, Q-564; branch main).
            Value::Bool(b) => write_bool_attr(name, *b, out),
            // A function, as a child is: nothing, where it was `<fn <fn>>` here and the browser
            // called it as the page loaded (FEEDBACK48.md, Q-571; found in review).
            Value::Nil | Value::Func(_) | Value::Builtin(..) => {}
            Value::List(_) | Value::Map(_) => {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                // As in `render_attrs` (FEEDBACK55.md, Q-773; branch feedback55).
                match attr_json(&v) {
                    Some(j) => escape_into(&j, out),
                    None => out.stop(),
                }
                out.push('"');
            }
            // The HTML parser folds a CR, so `value={s}` would read otherwise here than
            // after an update (FEEDBACK25.md, Q-312; branch feedback26-fixes): `escape_into`
            // writes it `&#13;` (FEEDBACK55.md, Q-772; branch feedback55).
            other => {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                display_escaped(other, out);
                out.push('"');
            }
        }
    }

    fn render_child(&mut self, c: &HtmlChild, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        match c {
            HtmlChild::El(el) => self.render_el_into(el, env, out),
            HtmlChild::Expr(e) => self.render_expr_into(e, env, out),
        }
    }

    /// Where the view `c`, called by `el` here, puts the children it is given, as the parser will
    /// read them (`foreign::children_at`): `None` where it writes them nowhere. The answer is kept
    /// on `el` with the view's definition and where it was called, which it is the answer for:
    /// the same element can call another view (`<Box>`, `Box` a parameter), and an answer kept
    /// for `<div>` had a later `<svg>` view's script written for HTML (FEEDBACK71.md, Q-969, found
    /// in review; branch security). HTML is one place to it: what a run in HTML had before does
    /// not change where children go.
    fn children_place(&self, el: &HtmlEl, c: &Closure) -> Option<crate::foreign::At> {
        use crate::foreign::HTML_PLACE;
        use std::sync::atomic::Ordering::Relaxed;
        let def = Arc::as_ptr(&c.def) as usize;
        // Called in HTML, answered HTML or nowhere, as kept: as here, at one look.
        if self.ns.now == Ns::Html {
            let word = el.facts.kids_at.load(Relaxed);
            if word >> 8 == ((def as u64) << 8 | HTML_PLACE as u64) && matches!(word as u8, 1 | HTML_PLACE) && Arc::ptr_eq(&c.env, &self.globals) {
                return None;
            }
        }
        let at = if self.ns.now == Ns::Html { Default::default() } else { self.ns };
        let keep = Arc::ptr_eq(&c.env, &self.globals);
        if keep {
            if let Some(answer) = crate::foreign::kept_answer(el.facts.kids_at.load(Relaxed), def, at) {
                return answer;
            }
        }
        let answer = crate::foreign::children_at(c, at);
        if let (true, Some(word)) = (keep, crate::foreign::kept(def, at, answer)) {
            el.facts.kids_at.store(word, Relaxed);
        }
        answer
    }

    /// `<Card user={u}>"kids"</Card>` calls view `Card` with its parameters
    /// taken from attributes by name; a `children` parameter gets the body.
    fn render_component_into(&mut self, el: &HtmlEl, env: &Env, out: &mut Held) -> Result<(), Ctrl> {
        let line = el.line;
        if crate::packages::has_any_refusal() {
            if let Err(e) = crate::packages::check_symbol_active(&el.tag) {
                return fail(line, e);
            }
        }
        let Some(f) = lookup(env, &el.tag) else {
            return fail(line, format!("unknown view <{}>", el.tag));
        };
        let Value::Func(c) = f else {
            return fail(line, format!("<{}> is not a view", el.tag));
        };
        // The body is only rendered for a view that takes it.
        let takes_children = c.def.params.iter().any(|p| p.name == "children");
        // Held as the page is (FEEDBACK71.md, Q-977; branch security).
        let mut held = Held::new();
        if takes_children {
            // As where the view puts them, which they are rendered before: `view Icon(children) =
            // <svg>{children}</svg>` has them in an `<svg>`, where a `<script>` among them is
            // read as SVG's. Asked only where what they write depends on it (FEEDBACK71.md,
            // Q-969; branch security).
            let at = if el.facts.kids_sensitive { self.children_place(el, &c) } else { None };
            // HTML where it is HTML already: as here.
            let at = at.filter(|a| a.now != Ns::Html || self.ns.now != Ns::Html);
            let outer = at.map(|a| std::mem::replace(&mut self.ns, a));
            // Inside the view they are given to, for `page_head` (src/head.rs; FEEDBACK84.md,
            // Q-1321; branch feedback82-85).
            self.head_depth += 1;
            let r = el.children.iter().try_for_each(|ch| self.render_child(ch, env, &mut held));
            self.head_depth -= 1;
            if let Some(o) = outer {
                self.ns = o;
            }
            r?;
        }
        let mut kids = held.into_text().map_err(|o| o.at(line))?;
        // A view called without spreads takes its arguments straight from
        // the attributes, in parameter order.
        if !c.def.component && !el.attrs.iter().any(|(_, a)| matches!(a, AttrVal::Spread(_))) {
            let params = &c.def.params;
            if let Some((n, _)) =
                el.attrs.iter().find(|(n, _)| n != "key" && (n == "children" || !params.iter().any(|p| p.name == *n)))
            {
                return fail(line, format!("<{}> has no parameter `{}`", el.tag, n));
            }
            let mut args = Vec::with_capacity(params.len());
            for p in params {
                if p.name == "children" {
                    args.push(Some(children_of(el, std::mem::take(&mut kids))));
                    continue;
                }
                args.push(match el.attrs.iter().find(|(n, _)| *n == p.name) {
                    Some((_, AttrVal::Bool)) => Some(Value::Bool(true)),
                    Some((_, AttrVal::Expr(e))) => Some(self.eval(e, env)?),
                    _ => None,
                });
            }
            return self.render_body_into(&c, args, line, out, takes_children);
        }
        let (spread, explicit) = self.eval_attrs(el, env)?;
        let mut given: Vec<(String, Value)> = explicit.into_iter().filter(|(n, _)| n != "key").collect();
        // Spread values fill parameters not written out; other spread keys
        // (extra fields of the data) are ignored.
        for (k, v) in spread {
            if k != "key" && k != "children" && !given.iter().any(|(n, _)| *n == k) && c.def.params.iter().any(|p| p.name == k) {
                given.push((k, v));
            }
        }
        let component = c.def.component;
        let mut args = Vec::with_capacity(c.def.params.len());
        // Props travel to the browser with a component; a view needs none.
        let mut props = Map::new();
        for p in &c.def.params {
            if p.name == "children" {
                if component {
                    props.insert(p.name.as_str().into(), if el.children.is_empty() { Value::Nil } else { Value::str(&kids) });
                }
                args.push(Some(children_of(el, std::mem::take(&mut kids))));
                continue;
            }
            let pos = given.iter().position(|(n, _)| n == &p.name);
            let v = pos.map(|i| given.remove(i).1);
            // A component's prop declared a record travels as that record, its fields and no
            // other: the page's HTML holds its props (FEEDBACK114.md, Q-1810; branch
            // feedback114-q1810).
            let v = match (&p.ty, v) {
                (Some(ty), Some(v)) if component && crate::record::may_narrow(ty) => match crate::record::narrowed(&self.types, ty, &v) {
                    Ok(None) => Some(v),
                    Ok(Some(x)) => Some(x),
                    Err(why) => return fail(line, format!("prop `{}` of <{}> cannot be sent to the browser{}", p.name, el.tag, because(&why))),
                },
                (_, v) => v,
            };
            if let (true, Some(v)) = (component, &v) {
                props.insert(p.name.as_str().into(), v.clone());
            }
            args.push(v);
        }
        if let Some((n, _)) = given.first() {
            return fail(line, format!("<{}> has no parameter `{}`", el.tag, n));
        }
        if !component {
            return self.render_body_into(&c, args, line, out, takes_children);
        }
        // A component renders inside an island that carries its props and
        // state to the browser, which takes over from there. A component
        // inside another one gets its props from its parent in the browser
        // too, so only its state travels: its props may be anything,
        // callbacks and HTML included.
        let nested = !self.islands.is_empty();
        self.rendered_island = true;
        if !self.island_names.contains(&el.tag) {
            self.island_names.push(el.tag.clone());
        }
        self.mark_impure();
        // A component whose render reads a page state starts with the page, to follow it before
        // anyone reaches for it (FEEDBACK68.md, the user's choice of 2026-11-15; branch
        // global-state).
        let page_reads = crate::value::page_reads();
        self.islands.push((Map::new(), Map::new()));
        self.island_scopes_at.push(self.island_scopes.len());
        // A component placed in the page may defer: what renders it again (branch defer).
        let again = (!nested).then(|| args.clone());
        // What renders it once more (see `render_again`), but inside another's second render, and
        // the options of a select it is in, as they were before it.
        let twice = self.state_again.is_none().then(|| (args.clone(), self.select_want.clone()));
        let mut held = Held::new();
        let was = std::mem::replace(&mut self.in_component, true);
        let marked = self.marked;
        // The component an error shown in it is said in (Q-1272).
        let outer = std::mem::replace(&mut self.rendering, Some(c.def.clone()));
        let r = crate::value::js_numbers(true, || self.render_body_into(&c, args, line, &mut held, takes_children));
        self.rendering = outer;
        self.in_component = was;
        let (mut state, mut live) = self.islands.pop().unwrap_or_default();
        let now = self.states_now(&state);
        let defers = if nested { Vec::new() } else { std::mem::take(&mut self.island_defers) };
        r?;
        let mut body = held.into_text().map_err(|o| o.at(line))?;
        if let (Some(now), Some((args, options))) = (now, twice) {
            let after = std::mem::replace(&mut self.select_want, options);
            match self.render_again(&c, args, line, now)? {
                Some((b, s, l)) => {
                    body = b;
                    state = s;
                    for (k, v) in l {
                        live.insert(k, v);
                    }
                }
                None => self.select_want = after,
            }
        }
        let props = if nested { Map::new() } else { props };
        for (what, m) in [("prop", &props), ("state", &state)] {
            for (k, x) in m.iter() {
                if let Some(bad) = not_sendable(x) {
                    return fail(
                        line,
                        if what == "prop" {
                            format!(
                                "prop `{}` of <{}> is {}, which cannot be sent to the browser; \
                                 pass it from inside another component, or use a server fn",
                                k, el.tag, bad
                            )
                        } else {
                            format!("{} `{}` of <{}> is {}, which cannot be sent to the browser", what, k, el.tag, bad)
                        },
                    );
                }
            }
        }
        // Waiting: registered, and marked for the browser to leave alone until it comes.
        let mut extra = String::new();
        if !defers.is_empty() {
            let id = self.deferred.len();
            let mut kept = state.clone();
            for n in &defers {
                kept.shift_remove(n.as_str());
            }
            self.deferred.push(crate::defer::Deferred {
                id, c: c.clone(), args: again.unwrap_or_default(), tag: el.tag.clone(), props: props.clone(), state: kept, live: live.clone(), line,
                svg: self.in_svg,
            });
            extra = format!(" data-qd=\"{}\"", id);
        }
        // One marked by comments inside it is found only where this one says so (`data-qm`), and
        // one of those that runs by itself starts this one with the page (FEEDBACK61.md, Q-892;
        // branch feedback61).
        if self.marked.0 > marked.0 {
            extra.push_str(" data-qm");
        }
        // One that listens to scrolls says so, for the page's loader (FEEDBACK72.md, Q-1010; branch
        // feedback72-81).
        if c.def.listens_to_scroll() {
            extra.push_str(" data-sc");
            self.scroll_island = true;
        }
        let eager = c.def.runs_by_itself() || self.marked.1 > marked.1 || crate::value::page_reads() != page_reads;
        let by_itself = eager || !live.is_empty();
        if self.island_wrap(&el.tag, props, state, live, eager, &extra, &body, self.in_svg, nested, out) {
            self.marked.0 += 1;
            if by_itself {
                self.marked.1 += 1;
            }
        }
        Ok(())
    }

    /// A component whose state changed while its markup was rendered, after what was rendered
    /// before showed it (a child calling back `on_ready(5)` as it starts): rendered again, its
    /// states as declared but those, which start as the first render left them, so that its page
    /// shows one value, and its island carries it, as the browser ends up showing. What its own
    /// statements set before the markup (`user = "ana"`, `n += 1`) is no reason: the browser runs
    /// them as the server did. Kept only when the second render's markup changes nothing again
    /// (`count += n` from the child does, and keeps the first, as before); at most once each, and
    /// not inside another's second render, so that what is below is not rendered over and over
    /// (FEEDBACK55.md, Q-770; branch feedback55).
    fn render_again(&mut self, c: &Closure, args: Vec<Option<Value>>, line: u32, now: Map) -> Result<Option<(String, Map, Map)>, Ctrl> {
        self.islands.push((Map::new(), Map::new()));
        self.island_scopes_at.push(self.island_scopes.len());
        let outer = self.state_again.replace((self.islands.len(), now));
        let mut body = Held::new();
        let was = std::mem::replace(&mut self.in_component, true);
        let r = crate::value::js_numbers(true, || self.render_call_into(c, args, line, &mut body));
        self.in_component = was;
        self.state_again = outer;
        let (state, live) = self.islands.pop().unwrap_or_default();
        let again = self.states_now(&state);
        // Stopped at `--max-memory`, by what it ran (a `push` loop the child's state made longer)
        // or by what it wrote: the request's stop, at the line that made the value, as the first
        // render's would be; the first was kept, stale, with a 200. Any other error keeps the
        // first, as before (FEEDBACK71.md, Q-977, found in review; branch security).
        let r = match r {
            Err(Ctrl::Error(e)) if e.memory_stop => return Err(Ctrl::Error(e)),
            r => r,
        };
        let body = body.into_text().map_err(|o| o.at(line))?;
        Ok((r.is_ok() && again.is_none()).then_some((body, state, live)))
    }

    /// The states of the component just rendered (its island's `state`, as declared), those that
    /// changed while its markup was rendered as the render left them, when there are any, else
    /// none; their places are let go of either way (see `render_again`).
    fn states_now(&mut self, state: &Map) -> Option<Map> {
        let from = self.island_scopes_at.pop().unwrap_or(0).min(self.island_scopes.len());
        let mut now: Option<Map> = None;
        for (at, env, seen) in self.island_scopes.drain(from..) {
            let found = if seen.is_some() { state.get_index(at).and_then(|(name, _)| Some((name, lookup(&env, name.as_str())?))) } else { None };
            // Its hold on the component's scope ends that scope, the last one with a lambda kept in
            // it too (FEEDBACK65.md, Q-941; branch feedback65).
            Scope::done(env);
            let (Some(was), Some((name, v))) = (seen, found) else { continue };
            let same = match (&was, &v) {
                (Value::List(a), Value::List(b)) => Arc::ptr_eq(a, b) || crate::value::equal(&was, &v),
                (Value::Map(a), Value::Map(b)) => Arc::ptr_eq(a, b) || crate::value::equal(&was, &v),
                _ => crate::value::equal(&was, &v),
            };
            if !same {
                now.get_or_insert_with(|| state.clone()).insert(name.clone(), v);
            }
        }
        now
    }

    /// A component's markup starts (its body's statements are done): its states as they are now,
    /// which a change while the markup renders is told by (see `states_now`).
    fn markup_starts(&mut self) {
        let from = self.island_scopes_at.last().copied().unwrap_or(0).min(self.island_scopes.len());
        let Some((state, _)) = self.islands.last() else { return };
        for (at, env, seen) in &mut self.island_scopes[from..] {
            if let Some((name, _)) = state.get_index(*at) {
                *seen = lookup(env, name.as_str());
            }
        }
    }

    /// A component's island: its HTML in a `<quillo-island>` carrying its props and
    /// state (or, inside a table or a select, its own root element carrying them, or comments
    /// around it). Whether it was marked by comments.
    #[allow(clippy::too_many_arguments)]
    fn island_wrap(&mut self, tag: &str, props: Map, mut state: Map, live: Map, eager: bool, extra: &str, body: &str, svg: bool, nested: bool, out: &mut Held) -> bool {
        // A state that still holds its very prop, as `state items = initial` does, is written as
        // a reference to it, not as a second copy of the list (FEEDBACK30.md, Q-371; branch
        // feedback27-35-fixes).
        // Written into the state's JSON as it is, after `island_json`, which writes a map the
        // program made of that shape as one, not as the mark (FEEDBACK55.md, Q-875's review;
        // branch feedback55).
        let mut marks: Vec<(String, String)> = Vec::new();
        for (k, v) in state.iter_mut() {
            let same = |p: &Value| match (p, &*v) {
                (Value::List(a), Value::List(b)) => Arc::ptr_eq(a, b) && !a.is_empty(),
                (Value::Map(a), Value::Map(b)) => Arc::ptr_eq(a, b) && !a.is_empty(),
                (Value::Str(a), Value::Str(b)) => crate::thin::ThinStr::ptr_eq(a, b) && a.len() > 64,
                _ => false,
            };
            if let Some((name, _)) = props.iter().find(|(_, p)| same(p)) {
                marks.push((k.to_string(), name.to_string()));
                *v = Value::Nil;
            }
        }
        // Its props, state and live data as JSON, and the attributes that carry them, written held
        // as the page is, with no tree of serde's made first: past `--max-memory` the page stops
        // (FEEDBACK71.md, Q-977, found in review: the trees of a list of 200 long texts took 228
        // MB before their text was held; branch security).
        let state = crate::server::for_visitor(Value::map(state));
        let state_text = match &state {
            Value::Map(m) if !marks.is_empty() && !(m.len() == 1 && m.keys().all(|k| k.starts_with('$'))) => state_text_held(m, &marks),
            Value::Map(_) if !marks.is_empty() => {
                // A one-key map that starts with `$`, written `{"$": [k, v]}`, the marks beside it.
                let mut j = island_json(&state);
                if let serde_json::Value::Object(o) = &mut j {
                    for (k, name) in marks {
                        o.insert(k, serde_json::json!({ "$quillo_prop": name }));
                    }
                }
                serde_json_held(&j)
            }
            other => other.island_text_held(),
        };
        // A `children` given as text is the HTML the server made of the element's children (a
        // program cannot pass one as a prop): marked so, the runtime puts in as HTML only that
        // (FEEDBACK51.md, Q-667; branch feedback86-89).
        let html_children = matches!(props.get("children"), Some(Value::Str(_)));
        let props_json = crate::server::for_visitor(Value::map(props)).island_text_held();
        let live_json = (!live.is_empty()).then(|| {
            let mut j = Vec::new();
            Value::map(live).json_into_bounded(&mut j).then(|| unsafe { String::from_utf8_unchecked(j) })
        });
        let (Some(props_json), Some(state_text), None | Some(Some(_))) = (props_json, state_text, &live_json) else {
            out.stop();
            return false;
        };
        // A component that runs by itself (timers, live data, `@mount`, the
        // page's JavaScript) is started as soon as the page is idle; others
        // when someone reaches for them (see the loader in server.rs).
        // Room for all of it at once, where it grew a step at a time and copied itself at each, the
        // answer's nonce one step more on a small page (the speed review of slice W1; FEEDBACK51.md,
        // Q-667; branch feedback86-89).
        let mut data = Held::with_capacity(64 + tag.len() + props_json.len() + state_text.len() + live_json.as_ref().and_then(|l| l.as_ref()).map_or(0, String::len));
        data.push_str(" data-c=\"");
        escape_into(tag, &mut data);
        data.push_str("\" data-p=\"");
        escape_into(&props_json, &mut data);
        data.push_str("\" data-s=\"");
        escape_into(&state_text, &mut data);
        data.push('"');
        if let Some(Some(l)) = &live_json {
            data.push_str(" data-l=\"");
            escape_into(l, &mut data);
            data.push_str(&format!("\" data-v=\"{}:{}\"", self.shared.live_seq(), self.shared.id));
        }
        if eager {
            data.push_str(" data-e");
        }
        data.push_str(extra);
        if html_children {
            data.push_str(" data-qh");
        }
        // This answer's nonce, which the page's loader carries: only an island with it is taken up
        // (FEEDBACK51.md, Q-667; branch feedback86-89).
        // One rendered while the program loads carries the load nonce, written as the answer's where
        // the page shows it (`server::LoadKept`; the third review of slice W1); any other, the
        // answer's, as a waiting component's part made after the answer's head is.
        if crate::value::loading() {
            data.push_str(crate::server::load_nonce().attr());
        } else {
            data.push_str(self.island_nonce.get_or_insert_with(crate::server::island_nonce).attr());
        }
        let Ok(data) = data.into_text() else {
            out.stop();
            return false;
        };
        // Inside a table or a select the browser's parser moves any other
        // element out, island and all: there the component's own root
        // element is its island. So it is inside an `<svg>` (`svg`), whatever
        // it is, as SVG draws no `<quillo-island>` (FEEDBACK55.md, Q-763; branch
        // feedback55).
        if let Some(at) = crate::island::own_root_in(body, svg) {
            out.push_str(&body[..at]);
            out.push_str(" data-qi");
            out.push_str(&data);
            crate::island::root_without_island_attrs(&body[at..], out);
            return false;
        }
        // Not one element, inside another component: in an `<svg>`, or of a table's or a select's
        // parts only (or nothing, which may stand there), between two comments carrying what the
        // island would, which the parser leaves where they are, and which the browser takes up and
        // takes away. In a `<quillo-island>` there, the parser moved it out of the table, and the
        // browser made the whole page again (FEEDBACK61.md, Q-892 and Q-936; branch feedback61).
        if nested && (svg || crate::island::parts_only(body)) {
            out.push_str("<!--q");
            out.push_str(&data);
            out.push_str("-->");
            out.push_str(body);
            out.push_str("<!--/q-->");
            return true;
        }
        out.push_str("<quillo-island style=\"display:contents\"");
        out.push_str(&data);
        out.push('>');
        out.push_str(body);
        out.push_str("</quillo-island>");
        false
    }

    /// Whether the page's markup lost the parser's place (`foreign::LOST`), so far: after a
    /// deferred part, whether that part ends with the browser in a place not known (src/defer.rs
    /// `resolve`; coverage of 0.8.7, Q-1116; branch coverage-087).
    pub(crate) fn place_lost(&self) -> bool {
        self.ns == crate::foreign::LOST
    }

    /// A waiting component rendered again (src/defer.rs; branch defer): the states it
    /// had as they were, its deferred ones worked out now. Its island, and what it shows alone,
    /// for a browser that runs no script (FEEDBACK77.md, Q-1141; branch no-js).
    pub(crate) fn render_deferred(&mut self, d: &crate::defer::Deferred) -> Result<(String, String), Ctrl> {
        self.state_preset = Some(d.state.clone());
        let page_reads = crate::value::page_reads();
        self.islands.push((Map::new(), Map::new()));
        self.island_scopes_at.push(self.island_scopes.len());
        let mut body = Held::new();
        let was = std::mem::replace(&mut self.in_component, true);
        // Where it stands, in an `<svg>` or not (see `in_svg`).
        let outer = std::mem::replace(&mut self.in_svg, d.svg);
        // Its part is read in a `<template>`, as HTML, wherever it then goes (FEEDBACK71.md,
        // Q-969; branch security); but after a page that lost the parser's place (raw markup that
        // left an `<svg>` open), the template may be read inside that `<svg>`, an SVG element
        // whose scripts are SVG's: the part is written as it is safe in both (coverage of 0.8.7,
        // Q-1116; branch coverage-087).
        let outer_ns = self.ns;
        self.ns = if outer_ns == crate::foreign::At::default() { outer_ns } else { crate::foreign::LOST };
        let marked = self.marked;
        // Its component, as a component placed in the page has it (`render_component_into`): a
        // deferred state given a server fn's redirect was said as of `<?>`, and the second
        // component's not at all (FEEDBACK88.md, Q-1381, the review of slice C; branch feedback86-89).
        let named = std::mem::replace(&mut self.rendering, Some(d.c.def.clone()));
        let r = crate::value::js_numbers(true, || self.render_call_into(&d.c, d.args.clone(), d.line, &mut body));
        self.rendering = named;
        self.in_component = was;
        let (state, mut live) = self.islands.pop().unwrap_or_default();
        let _ = self.states_now(&state);
        self.in_svg = outer;
        // A part whose own raw markup lost the place (a `</template>` in it ends its template in
        // the browser, and an `<svg>` after it stays open) leaves it lost for the page's later
        // parts, which are written as safe in both; `defer::resolve` puts the way back to HTML
        // after it (coverage of 0.8.7, Q-1116; branch coverage-087).
        if r.is_err() || self.ns != crate::foreign::LOST {
            self.ns = outer_ns;
        }
        self.state_preset = None;
        r?;
        let body = body.into_text().map_err(|o| o.at(d.line))?;
        // What it followed the first time, it follows still.
        for (k, v) in d.live.iter() {
            if !live.contains_key(k) {
                live.insert(k.clone(), v.clone());
            }
        }
        for (k, x) in state.iter() {
            if let Some(bad) = not_sendable(x) {
                return fail(d.line, format!("state `{}` of <{}> is {}, which cannot be sent to the browser", k, d.tag, bad));
            }
        }
        let mut out = Held::new();
        // As a component placed in the page says it (see `render_component_into`; FEEDBACK61.md, Q-892;
        // branch feedback61).
        let extra = match (self.marked.0 > marked.0, d.c.def.listens_to_scroll()) {
            (false, false) => "",
            (true, false) => " data-qm",
            (false, true) => " data-sc",
            (true, true) => " data-qm data-sc",
        };
        let eager = d.c.def.runs_by_itself() || self.marked.1 > marked.1 || crate::value::page_reads() != page_reads;
        self.island_wrap(&d.tag, d.props.clone(), state, live, eager, extra, &body, d.svg, false, &mut out);
        Ok((out.into_text().map_err(|o| o.at(d.line))?, body))
    }
}

/// Attribute `name`'s value (as written, escaped) in a start tag the server wrote (`<option a="x"
/// b`, its `>` left out): `name="..."`, or a bare `name`.
fn start_tag_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag.split_once(' ')?.1;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        // (At least the `=` of one written without a name, so each turn moves on.)
        let n = rest.find(['=', ' ']).unwrap_or(rest.len()).max(1);
        let (here, after) = rest.split_at(n);
        let (value, after) = match after.strip_prefix("=\"") {
            Some(v) => v.split_once('"').unwrap_or((v, "")),
            None => ("", after),
        };
        if here == name {
            return Some(value);
        }
        rest = after;
    }
}

/// What a `<select>`'s options are rendered against: the texts its value names (escaped, as its
/// options' are written), all of them for a list, else the first (see `render_option_into`).
#[derive(Clone)]
struct SelectWant {
    values: Vec<String>,
    many: bool,
    done: bool,
}

impl SelectWant {
    /// Its values' texts, escaped, held to `--max-memory` all together, as one value: a list of
    /// 200 long texts made 212 MB of them, with no stop (FEEDBACK71.md, Q-977, found in review;
    /// branch security).
    fn of(v: &Value) -> Result<SelectWant, crate::httpd::OverMemory> {
        let mut total = 0usize;
        let mut text = |v: &Value| -> Result<String, crate::httpd::OverMemory> {
            if matches!(v, Value::Nil) {
                return Ok(String::new());
            }
            let t = v.display_held()?;
            let mut e = Held::with_capacity(t.len());
            escape_into(&t, &mut e);
            let e = e.into_text()?;
            total = total.saturating_add(e.len());
            crate::httpd::making(total)?;
            Ok(e)
        };
        Ok(match v {
            Value::List(xs) => SelectWant { values: xs.iter().map(&mut text).collect::<Result<_, _>>()?, many: true, done: false },
            v => SelectWant { values: vec![text(v)?], many: false, done: false },
        })
    }
}

/// A module (`date`, `json`): a map of builtins, which no write changes.
fn is_module_map(m: &Map) -> bool {
    !m.is_empty() && m.values().all(|x| matches!(x, Value::Builtin(..)))
}

/// The top-level keys whose values differ between a global's old value and
/// its new one, when either is a map: what a loader that read one field of it
/// follows. Values the new map shares with the old (`{ ...world, tick: n }`
/// keeps `scores` as it was) are the same at once; others are compared when
/// small, and taken as changed when large (FEEDBACK12.md, Q-084; branch
/// open-fixes).
fn changed_fields(old: &Value, new: &Value) -> Vec<String> {
    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Map(x), Value::Map(y)) => Arc::ptr_eq(x, y) || (x.len() <= 32 && crate::value::equal(a, b)),
            (Value::List(x), Value::List(y)) => Arc::ptr_eq(x, y) || (x.len() <= 32 && crate::value::equal(a, b)),
            (Value::Str(x), Value::Str(y)) => crate::thin::ThinStr::ptr_eq(x, y) || x == y,
            (Value::Func(x), Value::Func(y)) => Arc::ptr_eq(x, y),
            // Trusted CSS and text are written apart in a style, however equal (FEEDBACK79.md,
            // Q-1250; branch feedback72-81).
            (Value::Css(_), Value::Str(_)) | (Value::Str(_), Value::Css(_)) => false,
            _ => crate::value::equal(a, b),
        }
    }
    let empty = Map::new();
    let (o, n) = match (old, new) {
        (Value::Map(o), Value::Map(n)) => (&**o, &**n),
        (Value::Map(o), _) => (&**o, &empty),
        (_, Value::Map(n)) => (&empty, &**n),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for (k, v) in n {
        if o.get(k).map_or(true, |w| !same(w, v)) {
            out.push(k.to_string());
        }
    }
    for k in o.keys() {
        if !n.contains_key(k) {
            out.push(k.to_string());
        }
    }
    out
}

/// `defer(x)`, the builtin (not a function of the program's own of that name).
fn defer_call(e: &Expr, env: &Env) -> bool {
    matches!(e, Expr::Call(f, args, _) if args.len() == 1
        && matches!(&**f, Expr::Ident(n, _) if n == "defer" && matches!(lookup(env, "defer"), Some(Value::Builtin(&("defer", _))))))
}

#[cfg(test)]
mod named_tests {
    /// An entry of `NAMES_SEEN` is believed only for a name whose address and length fit its key,
    /// below 2^48 and 2^14, the limit and one past it each way (FEEDBACK83.md, Q-1300, found by the
    /// review of 2a1d3f7; branch feedback82-85).
    #[test]
    fn a_name_fits_its_key_only_below_its_limits() {
        assert!(super::name_fits(0, 0));
        assert!(super::name_fits((1 << 48) - 1, (1 << 14) - 1));
        assert!(!super::name_fits(1 << 48, 1));
        assert!(!super::name_fits(1, 1 << 14));
        assert!(!super::name_fits(u64::MAX, u64::MAX));
        // A name the program has is below them.
        let n: &'static str = "read_file";
        assert!(super::name_fits(n.as_ptr() as u64, n.len() as u64));
    }
}

#[cfg(test)]
mod parsed_tests {
    use super::{parse_cached, Stmt, PARSED};
    use std::sync::Arc;

    const SRC: &str = "let a = 1\nfn f(x) = x + a\n";

    fn parse(owner: usize, src: &str, file: &str) -> Arc<Vec<Stmt>> {
        parse_cached(owner, src, Some(Arc::from(file)), file, None, None).expect("it parses")
    }

    /// Whose the parses kept of `file` are, in order.
    fn kept(file: &str) -> Vec<usize> {
        let all = PARSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut of: Vec<usize> = all.iter().filter(|(p, ..)| &**p == file).map(|(_, _, of, _)| *of).collect();
        of.sort();
        of
    }

    /// Where a program runs as several, each instance has a parse of its own, and has it again
    /// when it asks again (FEEDBACK130.md, Q-2136; branch feedback123-130).
    #[test]
    fn each_instance_has_a_parse_of_its_own() {
        let f = "/q2136/own.qwe";
        let (one, two) = (parse(1, SRC, f), parse(2, SRC, f));
        assert!(!Arc::ptr_eq(&one, &two), "two instances, one parse");
        assert!(Arc::ptr_eq(&one, &parse(1, SRC, f)));
        assert!(Arc::ptr_eq(&two, &parse(2, SRC, f)));
        assert_eq!(kept(f), [1, 2]);
        // One instance is the least there is, and the largest name an instance can have.
        let lone = parse(usize::MAX, SRC, f);
        assert!(!Arc::ptr_eq(&lone, &one) && Arc::ptr_eq(&lone, &parse(usize::MAX, SRC, f)));
        assert_eq!(kept(f), [1, 2, usize::MAX]);
    }

    /// A program that does not run as several keeps one parse, as before: a reload takes the
    /// parse of the load before, and of the scan that read the program first.
    #[test]
    fn a_program_run_once_keeps_one_parse() {
        let f = "/q2136/once.qwe";
        let first = parse(0, SRC, f);
        assert!(Arc::ptr_eq(&first, &parse(0, SRC, f)));
        assert_eq!(kept(f), [0]);
        // Its text changes: the new parse replaces the old one.
        let second = parse(0, "let a = 2\n", f);
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(kept(f), [0]);
    }

    /// The parse made for no one (the scan before a load) goes to the first instance that asks,
    /// and to no other.
    #[test]
    fn a_parse_made_for_no_one_goes_to_the_first_instance_that_asks() {
        let f = "/q2136/first.qwe";
        let anyone = parse(0, SRC, f);
        let one = parse(1, SRC, f);
        assert!(Arc::ptr_eq(&anyone, &one), "the first instance parsed again");
        let two = parse(2, SRC, f);
        assert!(!Arc::ptr_eq(&one, &two), "the second instance took the first's parse");
        assert_eq!(kept(f), [1, 2]);
        // And it stays the first's: asked for no one again, it is parsed again.
        let again = parse(0, SRC, f);
        assert!(!Arc::ptr_eq(&again, &one) && !Arc::ptr_eq(&again, &two));
        assert_eq!(kept(f), [0, 1, 2]);
    }

    /// An instance's reload replaces its own parse of a file and leaves the others' alone; and
    /// however many reloads there are, each instance keeps one parse of a file, also when a scan
    /// parses the new text for no one first, as a reload's does.
    #[test]
    fn a_reload_replaces_an_instances_own_parse_only() {
        let f = "/q2136/reload.qwe";
        let (one, two) = (parse(1, SRC, f), parse(2, SRC, f));
        let newer = parse(1, "let a = 2\n", f);
        assert!(!Arc::ptr_eq(&newer, &one));
        assert_eq!(kept(f), [1, 2]);
        assert!(Arc::ptr_eq(&two, &parse(2, SRC, f)), "the other instance lost its parse");
        for n in 3..40 {
            let src = format!("let a = {}\n", n);
            let scanned = parse(0, &src, f);
            assert!(Arc::ptr_eq(&scanned, &parse(1, &src, f)));
            assert_eq!(kept(f), [1, 2], "after reload {}", n);
            assert!(!Arc::ptr_eq(&scanned, &parse(2, &src, f)));
            assert_eq!(kept(f), [1, 2], "after reload {}", n);
        }
    }

    /// A service has the parse of the instance that loads it: two instances of a program
    /// share no parse of a service's file either, nor of a service that service loads, and a
    /// program run once keeps one parse of them for its reloads.
    #[test]
    fn a_service_is_parsed_for_the_instance_that_loads_it() {
        let dir = std::env::temp_dir().join(format!("quillo-q2136-service-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.qwe"), "service billing = \"billing.qwe\"\nroute GET / = billing.total(2)\n").unwrap();
        std::fs::write(dir.join("billing.qwe"), "service tax = \"tax.qwe\"\nserver fn total(n: int) = n * 3 + tax.of(n)\n").unwrap();
        std::fs::write(dir.join("tax.qwe"), "server fn of(n: int) = n\n").unwrap();
        let load = |pool: Option<&Arc<crate::client::Pool>>| {
            let mut it = super::Interp::new(&dir);
            it.client_pool = pool.cloned();
            it.load_file(&dir.join("main.qwe")).unwrap_or_else(|e| panic!("{}", e));
            it
        };
        // The parses of every service an interpreter has loaded, the ones they load too.
        fn parses(it: &super::Interp, into: &mut Vec<Arc<Vec<Stmt>>>) {
            let loaded: Vec<super::Interp> = it.services.loaded.lock().unwrap().values().map(|(_, s)| s.fork()).collect();
            for s in loaded {
                into.extend(s.program.iter().cloned());
            }
        }
        let of = |it: &super::Interp| {
            let mut all = Vec::new();
            parses(it, &mut all);
            all
        };
        let pool = Arc::new(crate::client::Pool::default());
        let (a, b) = (load(Some(&pool)), load(Some(&pool)));
        let (pa, pb) = (of(&a), of(&b));
        assert_eq!((pa.len(), pb.len()), (2, 2), "billing and tax, each loaded once");
        assert!(pa.iter().all(|x| pb.iter().all(|y| !Arc::ptr_eq(x, y))), "two instances, one parse of a service");
        // Run once, and loaded again as a reload does: the same parses.
        let once = load(None);
        let mut again = super::Interp::with_shared(&dir, once.shared.clone());
        again.load_file(&dir.join("main.qwe")).unwrap_or_else(|e| panic!("{}", e));
        let (po, pg) = (of(&once), of(&again));
        assert_eq!(po.len(), 2);
        assert!(po.iter().all(|x| pg.iter().any(|y| Arc::ptr_eq(x, y))), "a program run once parsed its services again");
        assert!(po.iter().all(|x| pa.iter().all(|y| !Arc::ptr_eq(x, y))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file with no path of its own (a program given as text) is not kept, whoever asks.
    #[test]
    fn text_with_no_file_is_not_kept() {
        let a = parse_cached(1, SRC, None, "q2136-none.qwe", None, None).expect("it parses");
        let b = parse_cached(1, SRC, None, "q2136-none.qwe", None, None).expect("it parses");
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(kept("q2136-none.qwe"), [0usize; 0]);
        // And one that does not parse is an error for each, kept by none.
        assert!(parse_cached(1, "let = ", Some(Arc::from("/q2136/bad.qwe")), "/q2136/bad.qwe", None, None).is_err());
        assert_eq!(kept("/q2136/bad.qwe"), [0usize; 0]);
    }
}

#[cfg(test)]
mod page_names_tests {
    /// Whether loading `src` sets `Interp::page_names`: only then does a method call ask whether
    /// its receiver is the page's (FEEDBACK124.md, Q-2014; branch feedback123-130).
    fn named(src: &str) -> bool {
        let mut it = super::Interp::new(".");
        it.test_mode = true;
        it.load_source(src, "page-names.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
        it.page_names
    }

    #[test]
    fn a_program_that_names_none_of_the_browsers_roots_asks_nothing_more() {
        assert!(!named("fn f(xs) {\n    return xs.len()\n}\nroute GET / = `${f([1])}`"));
        // Text, a comment, markup and a field that spell one are no names.
        assert!(!named("// document.title\nlet m = { location: \"here\", history: [1] }\nroute GET / = <p class=\"window\">document {m.location} {m.history.len()}</p>"));
        // A name near one, and JavaScript's own objects, which are no roots.
        assert!(!named("let documents = [1]\nlet locations = 2\nroute GET / = `${documents.len()} ${locations}`"));
    }

    #[test]
    fn a_name_of_the_programs_own_with_a_roots_spelling_asks_nothing_more() {
        // Top-level names: a value, a function, a type; an import by name is one too.
        assert!(!named("let history = [1]\nfn console() {\n    return 1\n}\ntype Event = { at: int }\nroute GET / = `${history.len()} ${console()} ${Event({ at: 1 }).at}`"));
        // A parameter, a lambda's, a `let`, a `state`, a `for`'s and a `match` arm's name, each
        // read in its reach.
        assert!(!named("fn f(location) {\n    return location.len()\n}\nroute GET / = `${f(\"x\")}`"));
        assert!(!named("let g = (document) => document.len()\nroute GET / = `${g(\"x\")}`"));
        assert!(!named("fn f() {\n    let screen = \"x\"\n    return screen.len()\n}\nroute GET / = `${f()}`"));
        assert!(!named("component C() {\n    state history = [1]\n    <p>{history.len()}</p>\n}\nroute GET / = <html><body><C/></body></html>"));
        assert!(!named("fn f(xs) {\n    return for window in xs { window.len() }\n}\nroute GET / = `${f([\"a\"])}`"));
        assert!(!named("fn f(x) {\n    return match x {\n        { navigator } => navigator.len()\n        _ => 0\n    }\n}\nroute GET / = `${f({ navigator: \"n\" })}`"));
        assert!(!named("route GET /at/location:str = location.len()"));
    }

    #[test]
    fn what_js_names_is_no_name_read() {
        let page = |body: &str| format!("component C() {{\n    <button onclick={{() => {{ {} }}}}>a</button>\n}}\nroute GET / = <html><body><C/></body></html>", body);
        // `js(localStorage.setItem, ...)` and `js_new(URL, ...)`, as programs wrote them before
        // bare names: nothing more is asked of their method calls.
        assert!(!named(&page("js(localStorage.setItem, \"k\", \"v\")")));
        assert!(!named(&page("let u = js_new(URL, \"https://example.org/\")")));
        assert!(!named(&page("let w = js(window.innerWidth)")));
        assert!(!named(&page("js(\"localStorage.setItem\", \"k\", \"v\")")));
        // What comes after the name is read: an argument that is one of the browser's.
        assert!(named(&page("js(console.log, document.title)")));
        // A `js` of the program's own takes a value there.
        assert!(named("fn js(x) {\n    return 1\n}\ncomponent C() {\n    <p>{js(location.href)}</p>\n}\nroute GET / = <html><body><C/></body></html>"));
    }

    #[test]
    fn one_read_where_nothing_has_the_name_is_asked_about() {
        let page = |body: &str| format!("component C() {{\n{}\n}}\nroute GET / = <html><body><C/></body></html>", body);
        assert!(named(&page("    <button onclick={() => localStorage.setItem(\"k\", \"v\")}>a</button>")));
        assert!(named(&page("    let parts = location.pathname.split(\"/\")\n    <p>{parts}</p>")));
        assert!(named(&page("    <button onclick={() => { let u = URL.new(\"https://example.org/\") }}>a</button>")));
        // Out of its declaration's reach: a block that ended, a function's own parameter read
        // in another function, a handler's `let` read in the body.
        assert!(named(&page("    if true { let location = 1 }\n    <p>{location.pathname.split(\"/\")}</p>")));
        assert!(named("fn f(history) {\n    return 1\n}\ncomponent C() {\n    <p>{history.length}</p>\n}\nroute GET / = <html><body><C/>{f(1)}</body></html>"));
        assert!(named(&page("    <div><button onclick={() => { let location = \"mine\" }}>a</button><p>{location.pathname.split(\"/\")}</p></div>")));
        // A type's default, read whole.
        assert!(named("type At = { href: str? = location.href }\nroute GET / = \"x\""));
        // A `client` library sets it as before.
        assert!(named("client \"/chart.js\" use Chart\nroute GET / = \"x\""));
    }

    /// What is nothing at all is unknown as it was, at the start and in a component, and a name
    /// near a root is no root (`Interp::missing_name`).
    #[test]
    fn a_name_that_is_nothing_is_unknown_as_before() {
        for (src, name) in [
            ("let a = nope\n", "nope"),
            ("let a = documents\n", "documents"),
            ("let a = [nope2()]\n", "nope2"),
            ("component C() {\n    <p>{windows}</p>\n}\nlet a = `${<C/>}`\n", "windows"),
        ] {
            let mut it = super::Interp::new(".");
            it.test_mode = true;
            let e = it.load_source(src, "page-names.qwe").err().unwrap_or_else(|| panic!("no error: {}", src));
            assert!(e.msg.contains(&format!("unknown name `{}`", name)), "{}: {}", src, e.msg);
            assert!(!e.msg.contains("the browser's"), "{}: {}", src, e.msg);
        }
    }
}

/// `m.name`'s function for a call `m.name(...)` on a map, and the connection it is a member of, if
/// one is: out of `eval_call`, where the map's search in line (a list's, since a small map is one)
/// grew its code and frame, and every call paid for it, `s.lower()` too: 100 method calls took
/// 980 instructions more (FEEDBACK109.md, Q-1705's review; branch feedback107-109).
#[inline(never)]
fn map_method(m: &Map, name: &str) -> (Option<Value>, Option<usize>) {
    let mut found = m.get(name).cloned();
    let mut db_on = crate::db::conn_of_method(m, found.as_ref());
    // A connection's own function, called on it: itself (FEEDBACK109.md, Q-1710; branch
    // feedback107-109).
    if db_on.is_some() {
        crate::db::direct_member(&mut found, &mut db_on);
    }
    (found, db_on)
}
