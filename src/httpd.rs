//! The HTTP server: one event loop (kqueue, epoll) on one thread, and each
//! request run as a coroutine.
//!
//! The loop thread reads and parses requests and runs the program on them.
//! A request that only computes runs start to finish without leaving the
//! thread. One that waits (the database, `http.*`, `sleep`: whatever goes
//! through `Interp::unlocked`) pauses its coroutine: the waiting is done on a
//! pool thread, and the loop answers other requests meanwhile, resuming the
//! coroutine when the wait is over. Quillo code is written as if it simply
//! waited, and all of it runs on one thread, as before under the interpreter
//! lock (which the loop holds, and lets go of while it sleeps, or when
//! another thread asks: a reload, `parallel`).
//!
//! Each coroutine has its own stack (16 MB of address space, used as
//! needed, reused from one request to the next). Deep recursion grows it
//! further (`stack::maybe_grow`), as on an ordinary thread.

use crate::server::{Answer, App, HttpRequest, HttpResponse, Worker};
use corosensei::stack::DefaultStack;
use corosensei::{Coroutine, CoroutineResult, Yielder};
use mio::net::{TcpListener, TcpStream};
use mio::{Events, Interest, Poll, Token, Waker};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const LISTENER: Token = Token(usize::MAX);
const WAKER: Token = Token(usize::MAX - 1);
/// Largest request line and headers.
const MAX_HEAD: usize = 64 << 10;
const MAX_HEADERS: usize = 100;
/// A kept-alive connection with nothing to do is closed after this long, counted from the end of
/// its last answer.
const IDLE: Duration = Duration::from_secs(60);

/// `IDLE`, or the shorter time QUILLO_IDLE_MS_FOR_TESTS gives, so that the tests of idleness wait
/// seconds rather than minutes (FEEDBACK65.md, Q-942; branch feedback65). Only ever shorter: it
/// cannot keep a connection longer. Nor under a second, taken as not given: with 0 a connection
/// was closed before its first request was read, `adopt`'s stamp and a sweep coming in one pass.
pub(crate) fn idle() -> Duration {
    static IDLE_FOR_TESTS: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *IDLE_FOR_TESTS.get_or_init(|| {
        let ms = std::env::var("QUILLO_IDLE_MS_FOR_TESTS").ok().and_then(|v| v.parse::<u64>().ok());
        ms.map(Duration::from_millis).filter(|d| *d >= Duration::from_secs(1) && *d < IDLE).unwrap_or(IDLE)
    })
}
/// A request head still arriving after this long, or a body that sends nothing for this
/// long, is given up on.
pub(crate) const SLOW: Duration = Duration::from_secs(30);
/// A body that keeps coming slower than this, past its first `SLOW`, is given up on: a byte
/// every 25 s held a connection for good (FEEDBACK51.md, Q-672; branch feedback51-fixes).
const MIN_BODY_RATE: u64 = 1024;
/// How long after a stop a request may go on arriving: past it, it is told 503 (see
/// `refuse_arriving`; FEEDBACK75.md, Q-1091; branch feedback75). The time a head or a silent body
/// has.
const STOP_BODY: Duration = SLOW;
/// The most a gzip body may decode to, as a multiple of what was sent (and 64 KB beside it): see
/// `parse` (FEEDBACK75.md, Q-1090; branch feedback75).
const GZIP_RATIO: usize = 100;
/// How long a connection being closed may keep sending (see `linger`).
const LINGER: Duration = Duration::from_secs(2);
/// A request's stack: address space, used only as needed.
const STACK: usize = 16 << 20;
/// Stacks kept for reuse.
const SPARE_STACKS: usize = 256;
/// A spare stack used deeper than this is given back to the system, at the next sweep: what a
/// request touches stays in memory while the stack is kept, and a burst of deep requests that wait
/// left 2,883 MB in the pool, 2,730 still after more traffic (FEEDBACK109.md, Q-1700; branch
/// feedback107-109). A shallow request touches some 33 KB of it, kept to be used again.
const DEEP_STACK: usize = 128 << 10;

/// Set to stop the server gracefully: no new connections, requests being
/// answered are finished (for up to `--drain`, when it is given), then the loops end.
static STOPPING: AtomicBool = AtomicBool::new(false);
/// Every event loop's waker, to tell them when `STOPPING` is set.
static LOOPS: Mutex<Vec<Arc<Waker>>> = Mutex::new(Vec::new());
/// How long requests in progress get to finish when the server stops, in ms (`--drain`); 0 for
/// as long as they take, the default: a stop finishes every request and transaction in progress
/// (the user's graceful stop, 2026-11-09; branch feedback56). Before, 10 s, and what ran longer
/// was cut off.
static DRAIN_MS: AtomicU64 = AtomicU64::new(0);

/// `--drain`: how long requests in progress get to finish when the server stops.
pub fn limit_drain(ms: u64) {
    DRAIN_MS.store(ms, SeqCst);
}

/// How long requests in progress get to finish when the server stops: None for as long as they
/// take.
pub fn drain() -> Option<Duration> {
    match DRAIN_MS.load(SeqCst) {
        0 => None,
        ms => Some(Duration::from_millis(ms)),
    }
}

/// What an event loop is running: when it last resumed a request (ms, 0 when it is waiting).
/// A watchdog reads these, so that a loop computing is seen from outside it (FEEDBACK20.md,
/// Q-162 and Q-163; branch feedback20-fixes).
#[derive(Default)]
struct Busy {
    since: AtomicU64,
    request: AtomicUsize,
    told: AtomicBool,
    over: AtomicBool,
    /// What each request in progress on this loop is, by its number, for the log: the loop's
    /// own, which only it changes, so taking it never waits (branch speed-bun, 2026-11-09: one map
    /// for all of them, behind one lock and hashed, was a request's 1%).
    running: Mutex<Vec<(usize, String)>>,
}

/// Each event loop's `Busy`.
static LOOPS_BUSY: Mutex<Vec<Arc<Busy>>> = Mutex::new(Vec::new());
/// The longest a request may compute without letting go, in ms; 0 for no limit.
static MAX_COMPUTE: AtomicU64 = AtomicU64::new(0);
/// Whether a request somewhere has passed it: read at each step of a loop, so it stays one load.
pub static OVER_TIME: AtomicBool = AtomicBool::new(false);
/// What each request in progress is, for the log, where a thread has no `Busy` of its own (each
/// event loop has, and keeps its requests' there).
static RUNNING: Mutex<Option<HashMap<(usize, usize), String>>> = Mutex::new(None);
/// An instance computing for this long is logged.
const STUCK: Duration = Duration::from_secs(5);
/// An instance computing for this long gets no new connections, while another is free.
/// Short, as passing one by costs nothing, and a connection put on one that goes on
/// computing waits as long as it does.
const TOO_BUSY: Duration = Duration::from_millis(50);

thread_local! {
    static OWN_BUSY: std::cell::RefCell<Option<Arc<Busy>>> = const { std::cell::RefCell::new(None) };
    static WAITING: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn clock() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Whether others are waiting behind the request starting here.
pub fn others_waiting() -> bool {
    WAITING.with(|c| c.get()) > 0
}

/// `--max-compute`.
pub fn limit_compute(ms: u64) {
    MAX_COMPUTE.store(ms, SeqCst);
}

/// The policy file the compute limit came from, when it was not `--max-compute`.
static COMPUTE_FROM: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The limit is a policy's, said in the message of a request it ends (FEEDBACK55.md, Q-849;
/// branch feedback55).
pub fn compute_limit_from(file: &std::path::Path) {
    let _ = COMPUTE_FROM.set(file.display().to_string());
}

/// How every message of a request ended for computing too long begins, wherever its limit came
/// from: what tells that stop from an error, which `??` may take and an endpoint answers 400
/// (FEEDBACK55.md, Q-849; branch feedback55).
pub const COMPUTE_STOP: &str = "this request computed for longer than ";

/// Whether `msg` is the stop of a request that computed too long (see `COMPUTE_STOP`).
pub fn is_compute_stop(msg: &str) -> bool {
    msg.contains(COMPUTE_STOP)
}

/// Why a request was ended for computing too long: the option, or the policy file, that set it.
pub fn over_compute() -> String {
    // A test's deadline, said as such where a service's log says it (FEEDBACK107.md, Q-1597,
    // found in review; branch feedback107-109).
    if crate::testing::stopped() {
        return format!("{}the test's --timeout allows", COMPUTE_STOP);
    }
    // The limit as it was set, `(300ms)` (FEEDBACK108.md, Q-1685; branch feedback107-109).
    let limit = time_said(MAX_COMPUTE.load(SeqCst));
    match COMPUTE_FROM.get() {
        Some(f) => format!("{}the policy {} allows (max_compute, {})", COMPUTE_STOP, f, limit),
        None => format!("{}--max-compute allows ({})", COMPUTE_STOP, limit),
    }
}

/// Milliseconds as `--max-compute` takes them: `300ms`, `2s`, `1m` (Q-1685).
pub fn time_said(ms: u64) -> String {
    match ms {
        0 => "0ms".to_string(),
        m if m % 60_000 == 0 => format!("{}m", m / 60_000),
        m if m % 1000 == 0 => format!("{}s", m / 1000),
        m => format!("{}ms", m),
    }
}

/// Bytes as `--max-memory` and `--max-body` take them: `1MB`, `512KB`, `2GB`, `1000 bytes`
/// (FEEDBACK108.md, Q-1685; branch feedback107-109).
pub fn size_said(n: u64) -> String {
    match n {
        0 => "0 bytes".to_string(),
        n if n % (1 << 30) == 0 => format!("{}GB", n >> 30),
        n if n % (1 << 20) == 0 => format!("{}MB", n >> 20),
        n if n % (1 << 10) == 0 => format!("{}KB", n >> 10),
        1 => "1 byte".to_string(),
        n => format!("{} bytes", n),
    }
}

/// Why a body is refused at `--max-body` (`most`): `a body of 5000 bytes, over --max-body, 1KB`
/// (Q-1685). `size` is what came, or None where only that it passed is known.
#[cold]
pub fn body_over(size: Option<usize>, most: usize, how: &str) -> String {
    match size {
        Some(n) => format!("a body of {} bytes{}, over --max-body, {}", n, how, size_said(most as u64)),
        None => format!("a body{} over --max-body, {}", how, size_said(most as u64)),
    }
}

/// `over_compute()` as a page is told it: the policy's file is the server's to know, and said in
/// its log only.
pub fn over_compute_said_to_pages() -> String {
    match COMPUTE_FROM.get() {
        Some(_) => format!("{}the server's policy allows (max_compute)", COMPUTE_STOP),
        None => over_compute(),
    }
}

/// The limit now, in milliseconds; 0 for none.
pub fn compute_limit_ms() -> u64 {
    MAX_COMPUTE.load(SeqCst)
}

/// The limit `--max-compute` set, in ms, if a policy did not set a smaller one: what a `--split`
/// service is given (FEEDBACK71.md, Q-1001; branch security).
pub fn compute_limit_of_option() -> Option<u64> {
    (COMPUTE_FROM.get().is_none() && compute_limit_ms() != 0).then(compute_limit_ms)
}

/// Whether requests are limited. Compiled code has no steps to look between, so it is
/// left out then.
pub fn compute_limited() -> bool {
    MAX_COMPUTE.load(std::sync::atomic::Ordering::Relaxed) != 0
}

/// Whether the request running here has passed `--max-compute`; it asks once.
pub fn over_time() -> bool {
    // A test past its `--timeout`, in whichever handle it runs (FEEDBACK107.md, Q-1597; branch
    // feedback107-109).
    if crate::testing::stopped() {
        return true;
    }
    let over = OWN_BUSY.with(|b| b.borrow().as_ref().is_some_and(|b| b.over.swap(false, SeqCst)));
    OVER_TIME.store(lock(&LOOPS_BUSY).iter().any(|b| b.over.load(SeqCst)), SeqCst);
    over
}

/// What the request running here may still compute before `--max-compute` ends it, by the
/// watchdog's own clock (from when its loop last resumed it): None where nothing limits it, or
/// this thread runs no request. For a builtin whose one call computes long, so that it stops in
/// time and not at the request's next step after it (FEEDBACK75.md, Q-1075; branch feedback75).
pub fn compute_left() -> Option<Duration> {
    let limit = MAX_COMPUTE.load(std::sync::atomic::Ordering::Relaxed);
    if limit == 0 {
        return None;
    }
    OWN_BUSY.with(|b| {
        let since = b.borrow().as_ref()?.since.load(SeqCst);
        (since != 0).then(|| Duration::from_millis(limit.saturating_sub(clock().saturating_sub(since))))
    })
}

/// Checks the remaining `--max-compute` budget inside long-running builtins (`Q-606`),
/// sampling the clock every 1,024 steps with zero overhead when no compute limit is active.
pub struct ComputeBudget {
    until: Option<std::time::Instant>,
    steps: u32,
}

impl ComputeBudget {
    pub fn start() -> Self {
        Self { until: compute_left().map(|d| std::time::Instant::now() + d), steps: 0 }
    }

    #[inline(always)]
    pub fn tick(&mut self) -> bool {
        let Some(u) = self.until else { return true };
        self.steps = self.steps.wrapping_add(1);
        if (self.steps & 1023) != 0 {
            return true;
        }
        std::time::Instant::now() < u && !(OVER_TIME.load(SeqCst) && over_time())
    }
}

/// `--max-memory`: the most bytes one value a request makes may take; 0 for no limit. A failed
/// allocation ends the whole process, every visitor's request with it, and nothing held memory as
/// `--max-compute` holds time. Where a builtin is about to make a value (a text, a list, a map, a
/// body read), the size it will have is compared with the limit before it is made, and a value
/// that would pass it is not made: the request making it ends alone (FEEDBACK71.md, Q-977, the
/// user's third decision, 2026-11-17: each value capped; branch security). Nothing is read from
/// the system or the allocator: a size compare at each of those places, and nothing else.
static MAX_MEMORY: AtomicU64 = AtomicU64::new(0);
/// Whether `--max-memory` is set, for what is worked out only then (a list's text, a count).
pub static MEMORY_LIMITED: AtomicBool = AtomicBool::new(false);
/// No value smaller than this is compared: the least limit is this, so none could pass it, and
/// what most of a program does pays one compare.
pub const LARGE: usize = 64 << 10;
/// The policy file the memory limit came from, when it was not `--max-memory`.
static MEMORY_FROM: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// `--max-memory`, in bytes.
pub fn limit_memory(bytes: u64) {
    MAX_MEMORY.store(bytes, SeqCst);
    MEMORY_LIMITED.store(bytes != 0, SeqCst);
}

/// The limit now, in bytes; 0 for none.
pub fn memory_limit() -> u64 {
    MAX_MEMORY.load(SeqCst)
}

/// The largest request body the server takes (`--max-body`, or a policy's), for what it sends
/// itself: a channel's batch past it was refused whole, 413, and every message in it lost (see
/// `wt::deliver_loop`; FEEDBACK75.md follow-up found by 0.8.9's coverage, Q-1172; branch
/// feedback75). None until the server serves.
static BODY_MOST: AtomicUsize = AtomicUsize::new(usize::MAX);

pub fn body_most() -> usize {
    BODY_MOST.load(std::sync::atomic::Ordering::Relaxed)
}

/// The limit `--max-memory` set, if a policy did not set a smaller one: what a `--split`
/// service is given.
pub fn memory_limit_of_option() -> Option<u64> {
    (MEMORY_FROM.get().is_none() && memory_limit() != 0).then(memory_limit)
}

/// The limit is a policy's, said in the message of a request it ends.
pub fn memory_limit_from(file: &std::path::Path) {
    let _ = MEMORY_FROM.set(file.display().to_string());
}

/// How every message of a request ended at `--max-memory` begins, wherever its limit came from.
/// Told by its kind (`QuilloError::memory_stop`), never by these words, which a program or another
/// server can write too (found in review).
pub const MEMORY_STOP: &str = "this request's value would be bigger than ";

/// Why a request was ended at the memory limit: the option, or the policy file, that set it, and
/// the limit.
pub fn over_memory() -> String {
    let most = memory_limit();
    match MEMORY_FROM.get() {
        // As it was set, `(1MB)` (FEEDBACK108.md, Q-1685; branch feedback107-109).
        Some(f) => format!("{}the policy {} allows (max_memory, {})", MEMORY_STOP, f, size_said(most)),
        None => format!("{}--max-memory allows ({})", MEMORY_STOP, size_said(most)),
    }
}

/// `over_memory()` as a page is told it: the policy's file is said in the log only.
pub fn over_memory_said_to_pages() -> String {
    match MEMORY_FROM.get() {
        Some(_) => format!("{}the server's policy allows (max_memory, {})", MEMORY_STOP, size_said(memory_limit())),
        None => over_memory(),
    }
}

/// A value refused at `--max-memory`: the request's stop, made with `at`.
#[derive(Debug, Clone, Copy)]
pub struct OverMemory;

impl OverMemory {
    /// The stop, at `line`: an error no `??` takes, told by its kind.
    pub fn at(self, line: u32) -> crate::interp::Ctrl {
        crate::interp::Ctrl::Error(Box::new(crate::error::QuilloError::memory_stop(over_memory(), line)))
    }
}

/// A value of `n` bytes is about to be made: refused (`OverMemory`) when it would be bigger than
/// `--max-memory` allows, and then it is not made. One compare for a value under `LARGE`; the
/// limit's load and a second compare for a larger one.
#[inline(always)]
pub fn making(n: usize) -> Result<(), OverMemory> {
    if n >= LARGE {
        let most = MAX_MEMORY.load(std::sync::atomic::Ordering::Relaxed);
        if most != 0 && n as u64 > most {
            return Err(OverMemory);
        }
    }
    Ok(())
}

/// The most bytes a value may take: `usize::MAX` where nothing holds it. What a `Held` text
/// compares as it grows, and only then.
#[inline]
pub fn most_bytes() -> usize {
    match MAX_MEMORY.load(std::sync::atomic::Ordering::Relaxed) {
        0 => usize::MAX,
        m => m.min(usize::MAX as u64) as usize,
    }
}

/// The most a value may take: `u64::MAX` where nothing holds it.
pub fn value_most() -> u64 {
    match MAX_MEMORY.load(std::sync::atomic::Ordering::Relaxed) {
        0 => u64::MAX,
        m => m,
    }
}

/// Remembers what this request is, until `request_done`: `GET /path (rid 1a2b...)`. Made of
/// its parts here, not by `format!`, and kept with its loop (branch speed-bun, 2026-11-09, the
/// server benchmark: the two had been 4% of a JSON request).
pub fn request_began(method: &str, url: &str, rid: &str) {
    let mut what = String::with_capacity(method.len() + url.len() + rid.len() + 8);
    for part in [method, " ", url, " (rid ", rid, ")"] {
        what.push_str(part);
    }
    let n = request_number();
    OWN_BUSY.with(|b| match b.borrow().as_ref() {
        Some(b) => lock(&b.running).push((n, what)),
        None => {
            lock(&RUNNING).get_or_insert_with(HashMap::new).insert((0, n), what);
        }
    });
}

/// See `request_began`.
pub fn request_done() {
    let n = request_number();
    OWN_BUSY.with(|b| match b.borrow().as_ref() {
        Some(b) => {
            let mut running = lock(&b.running);
            if let Some(i) = running.iter().position(|(m, _)| *m == n) {
                running.swap_remove(i);
            }
        }
        None => {
            if let Some(m) = lock(&RUNNING).as_mut() {
                m.remove(&(0, n));
            }
        }
    });
}

/// What the request running here is, if `request_began` said.
fn own_running() -> Option<String> {
    let n = request_number();
    OWN_BUSY.with(|b| match b.borrow().as_ref() {
        Some(b) => lock(&b.running).iter().find(|(m, _)| *m == n).map(|(_, w)| w.clone()),
        None => lock(&RUNNING).as_ref().and_then(|m| m.get(&(0, n)).cloned()),
    })
}

/// A line of the log for an error: with the request it belongs to, so that an id a visitor
/// reports leads to it, and as an object where the log is objects (FEEDBACK21.md, Q-175;
/// branch feedback20-fixes).
pub fn error_line(text: &str) {
    error_line_with(text, &[]);
}

/// `error_line` for an error and the calls it came through. What the error says may hold what a
/// visitor sent: its line breaks and control characters are written as `\n` and `\x1b`, so it
/// cannot add lines of its own to the log or reach a terminal (FEEDBACK31.md, Q-378; branch
/// feedback27-35-fixes).
/// A line of the log for what is no error of the program's but wants a look: a request no
/// route's pattern took, and why (FEEDBACK47.md, Q-544; branch feedback40-43).
pub fn warning_line(text: &str) {
    let what = own_running();
    if crate::metrics::LOG.load(SeqCst) == crate::metrics::JSON {
        eprintln!("{}", serde_json::json!({ "time": iso_now(), "level": "warning", "request": what, "warning": text }));
        return;
    }
    match what {
        Some(what) => eprintln!("quillo: warning: {}: {}", log_safe(&what), log_safe(text)),
        None => eprintln!("quillo: warning: {}", log_safe(text)),
    }
}

pub fn error_line_with(text: &str, calls: &[String]) {
    error_line_as(own_running(), text, calls);
}

/// `error_line_with` for what runs for no request, named by `what`: a tick, `every(300, tick)
/// (t4.qwe:5)`, or a job, whose requests to the server itself are no one's (FEEDBACK108.md,
/// Q-1681; branch feedback107-109).
pub fn error_line_as(what: Option<String>, text: &str, calls: &[String]) {
    if crate::metrics::LOG.load(SeqCst) == crate::metrics::JSON {
        // The calls it came through, as a field and not in the text (FEEDBACK21.md, Q-174; branch
        // feedback20-fixes).
        eprintln!("{}", serde_json::json!({ "time": iso_now(), "level": "error", "request": what, "error": text, "calls": calls }));
        return;
    }
    let mut line = match what {
        Some(what) => format!("quillo: error: {}: {}", log_safe(&what), log_safe(text)),
        None => format!("quillo: error: {}", log_safe(text)),
    };
    for c in calls {
        line.push_str("\n  ");
        line.push_str(&log_safe(c));
    }
    eprintln!("{}", line);
}

/// Text for a line of the log: control characters, line breaks among them, as escapes.
pub fn log_safe(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.chars().any(|c| c.is_control() && c != '\t') {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push('\t'),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// What is in progress, for a line in the log.
pub fn in_progress() -> Vec<String> {
    let mut all: Vec<String> = lock(&LOOPS_BUSY).iter().flat_map(|b| lock(&b.running).iter().map(|(_, w)| w.clone()).collect::<Vec<_>>()).collect();
    all.extend(lock(&RUNNING).as_ref().map_or_else(Vec::new, |m| m.values().cloned().collect()));
    all
}

/// Looks at the event loops from outside: says when one has been computing for a while,
/// and ends a request past `--max-compute`, at its next step. Nothing is preempted: a
/// request holds no state another could find half done.
fn watch_loops() {
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if crate::debug::on() {
            continue;
        }
        let now = clock();
        let limit = MAX_COMPUTE.load(SeqCst);
        for b in lock(&LOOPS_BUSY).iter() {
            let since = b.since.load(SeqCst);
            if since == 0 {
                b.told.store(false, SeqCst);
                continue;
            }
            let for_ms = now.saturating_sub(since);
            if for_ms >= STUCK.as_millis() as u64 && !b.told.swap(true, SeqCst) {
                let n = b.request.load(SeqCst);
                let what = lock(&b.running).iter().find(|(m, _)| *m == n).map(|(_, w)| w.clone());
                // Not `log`: that waits for its loop, and this one is not coming back.
                eprintln!("quillo: an instance has been computing for {} s without letting go: {}", for_ms / 1000, what.as_deref().unwrap_or("a request"));
            }
            if limit != 0 && for_ms >= limit {
                b.over.store(true, SeqCst);
                OVER_TIME.store(true, SeqCst);
            }
        }
    }
}

/// This thread, which runs no event loop, held to `--max-compute` and a policy's `max_compute`
/// as a loop's requests are, by the same watchdog: the MCP door's, over stdio, `begin` as a
/// message is answered and `end` once it is (FEEDBACK56.md, C.1, found in review; branch
/// feedback56).
pub struct Watched(Arc<Busy>);

pub fn watched() -> Watched {
    let busy = Arc::new(Busy::default());
    OWN_BUSY.with(|b| *b.borrow_mut() = Some(busy.clone()));
    lock(&LOOPS_BUSY).push(busy.clone());
    static WATCHING: std::sync::Once = std::sync::Once::new();
    WATCHING.call_once(|| {
        let _ = std::thread::Builder::new().name("quillo-watch".into()).spawn(watch_loops);
    });
    Watched(busy)
}

/// The thread is ending: it is looked at no more. An app's extra threads come and go
/// (FEEDBACK111.md, Q-1759; branch phone-finish).
impl Drop for Watched {
    fn drop(&mut self) {
        lock(&LOOPS_BUSY).retain(|b| !Arc::ptr_eq(b, &self.0));
    }
}

impl Watched {
    pub fn begin(&self) {
        self.0.request.store(request_number(), SeqCst);
        self.0.over.store(false, SeqCst);
        self.0.since.store(clock(), SeqCst);
    }

    pub fn end(&self) {
        self.0.since.store(0, SeqCst);
        self.0.over.store(false, SeqCst);
    }

    /// The time now, if what runs has kept the thread for long since it began or last waited.
    pub(crate) fn long(&self) -> Option<u64> {
        let (since, now) = (self.0.since.load(SeqCst), clock());
        (since != 0 && now.saturating_sub(since) >= crate::h2srv::LONG).then_some(now)
    }

    /// Runs `begin` now and `end` on drop so an unwind or early return cannot leave the thread marked busy.
    pub fn guard(&self) -> WatchedGuard<'_> {
        self.begin();
        WatchedGuard(self)
    }
}

pub struct WatchedGuard<'a>(&'a Watched);

impl Drop for WatchedGuard<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// Records the current thread-local request number on `OWN_BUSY` (`F98-2` / stuck-request logs).
pub fn note_current_request() {
    let n = request_number();
    OWN_BUSY.with(|b| {
        if let Some(b) = b.borrow().as_ref() {
            b.request.store(n, SeqCst);
        }
    });
}

/// Pauses `--max-compute` accounting on `OWN_BUSY` while a direct worker releases the GIL to wait (`sleep`, I/O).
pub struct PauseBusy(Option<Arc<Busy>>);

pub fn pause_watched() -> PauseBusy {
    let busy = OWN_BUSY.with(|b| b.borrow().clone());
    if let Some(ref b) = busy {
        if b.since.swap(0, SeqCst) == 0 {
            return PauseBusy(None);
        }
    }
    PauseBusy(busy)
}

impl Drop for PauseBusy {
    fn drop(&mut self) {
        if let Some(ref b) = self.0 {
            b.since.store(clock(), SeqCst);
        }
    }
}

/// With several instances, connections are taken on a thread that runs no program, so a
/// request computing cannot hold them up, and each goes to the next instance that is not
/// computing, or to the next in turn if all are (FEEDBACK20.md, Q-162; branch feedback20-fixes).
fn take_connections(listener: std::net::TcpListener, inboxes: Vec<Arc<Inbox>>, busy: Vec<Arc<Busy>>) {
    let mut turn = 0usize;
    let free = |b: &Busy| {
        let since = b.since.load(SeqCst);
        since == 0 || clock().saturating_sub(since) < TOO_BUSY.as_millis() as u64
    };
    while !STOPPING.load(SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let _ = stream.set_nonblocking(true);
                let n = inboxes.len();
                let to = (0..n).map(|k| (turn + k) % n).find(|i| free(&busy[*i])).unwrap_or(turn % n);
                turn = to + 1;
                lock(&inboxes[to].conns).push((TcpStream::from_std(stream), peer, false, None, None));
                let _ = inboxes[to].waker.wake();
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(1)),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => {
                log(format!("quillo: cannot accept a connection: {}\n", e));
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// Where a server's connections come from: a TCP port, or something else that makes them and
/// gives them on (a Unix socket's listener, FastCGI's), on a thread of its own.
pub enum Listener {
    Tcp(std::net::TcpListener),
    Other(Box<dyn FnOnce(Hand) + Send>),
}

/// Gives connections made elsewhere to the instances, as `take_connections` does: to the next
/// one not computing.
#[derive(Clone)]
pub struct Hand {
    inboxes: Vec<Arc<Inbox>>,
    busy: Vec<Arc<Busy>>,
    turn: Arc<AtomicUsize>,
}

impl Hand {
    /// A connection, as a `TcpStream` (a local socket's descriptor is one too: reads, writes and
    /// shutting down are the same calls), and who it is from.
    pub fn give(&self, stream: std::net::TcpStream, peer: SocketAddr) {
        self.give_conn(stream, peer, false, None, None);
    }

    /// Gives an HTTP/1.1 connection with its completed `rustls::ServerConnection` directly to `httpd`,
    /// with the place it has held since before its handshake (see `Held`).
    pub(crate) fn give_tls(&self, stream: std::net::TcpStream, tls: tokio_rustls::rustls::ServerConnection, peer: SocketAddr, held: Held) {
        self.give_conn(stream, peer, true, Some(tls), Some(held));
    }

    fn give_conn(&self, stream: std::net::TcpStream, peer: SocketAddr, https: bool, tls: Option<tokio_rustls::rustls::ServerConnection>, held: Option<Held>) {
        let _ = stream.set_nonblocking(true);
        let n = self.inboxes.len();
        let free = |b: &Busy| {
            let since = b.since.load(SeqCst);
            since == 0 || clock().saturating_sub(since) < TOO_BUSY.as_millis() as u64
        };
        let turn = self.turn.load(SeqCst);
        let to = (0..n).map(|k| (turn + k) % n).find(|i| free(&self.busy[*i])).unwrap_or(turn % n);
        self.turn.store(to + 1, SeqCst);
        lock(&self.inboxes[to].conns).push((TcpStream::from_std(stream), peer, https, tls, held));
        let _ = self.inboxes[to].waker.wake();
    }

    pub fn stopping(&self) -> bool {
        STOPPING.load(SeqCst)
    }
}

/// A server on 127.0.0.1 listens on [::1] at the same port too, as the WebTransport one does:
/// `localhost` is ::1 first on Windows, where a connection refused there takes 2 s before the
/// next address is tried (curl: 200 ms), so each page at `http://localhost:8080`, which
/// scripts/doctor.ps1 tells the user to open, began 2 s late (FEEDBACK112.md, Q-1771; branch
/// feedback112). Still this machine only. `None` on any other address, and where [::1] has no
/// room at that port (another program's, or no IPv6): the server goes on, on 127.0.0.1 alone.
pub(crate) fn loopback_twin(listener: &std::net::TcpListener) -> Option<std::net::TcpListener> {
    let at = listener.local_addr().ok()?;
    if at.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) {
        return None;
    }
    // The one `bind_tcp` kept for `--port 0`, so that nothing takes the port between its choice
    // and here (FEEDBACK112.md, Q-1771; branch flaky-tests).
    crate::server::held_twin(at.port()).or_else(|| std::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, at.port())).ok())
}

/// Takes the connections of `loopback_twin`'s listener and gives them to the loops, as
/// `take_connections` does; closed as the server stops, as a loop's own listener is (`Listed`).
fn twin_connections(listener: std::net::TcpListener, hand: Hand) {
    let Some((mut poll, listener)) = twin_poll(listener) else { return };
    let listener = Some(listener);
    // Dropped before the listener: out of `LISTENING` before its descriptor is closed.
    let _listed = Listed::of(&listener);
    let Some(listener) = &listener else { return };
    let mut events = Events::with_capacity(4);
    while !hand.stopping() {
        if poll.poll(&mut events, Some(Duration::from_millis(100))).is_err() {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        // Each taken until none is left: on Windows, only then is the next one told (Q-1770).
        loop {
            match listener.accept() {
                // One taken as the server stops goes to the loops, which close it, as one from
                // their own listener.
                Ok((stream, peer)) => {
                    if let Some(stream) = into_std(stream) {
                        hand.give(stream, peer);
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                // `stop`'s stand-in listens on nothing.
                Err(_) if hand.stopping() => return,
                Err(e) => {
                    log(format!("quillo: cannot accept a connection: {}\n", e));
                    std::thread::sleep(Duration::from_millis(100));
                    break;
                }
            }
        }
    }
}

/// `loopback_twin`'s listener, non-blocking and watched by a poll of its own.
fn twin_poll(listener: std::net::TcpListener) -> Option<(Poll, TcpListener)> {
    listener.set_nonblocking(true).ok()?;
    let mut listener = TcpListener::from_std(listener);
    let poll = Poll::new().ok()?;
    poll.registry().register(&mut listener, LISTENER, Interest::READABLE).ok()?;
    Some((poll, listener))
}

/// Connections on a Unix socket (`--listen unix:PATH`), each given on as it is taken
/// (FEEDBACK41.md, Q-479; branch feedback40-43).
#[cfg(unix)]
pub fn unix_connections(listener: std::os::unix::net::UnixListener) -> Box<dyn FnOnce(Hand) + Send> {
    Box::new(move |hand: Hand| {
        use std::os::fd::AsRawFd;
        let local: SocketAddr = ([127, 0, 0, 1], 0).into();
        // Waited on a tenth of a second at a time, so that once the server stops the listener
        // goes at once, as a TCP one does: a server started meanwhile finds the socket free
        // rather than handing its connections to one that is leaving.
        let mut fds = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        while !hand.stopping() {
            // SAFETY: one live pollfd, for the listener's descriptor, which `listener` keeps open.
            let ready = unsafe { libc::poll(&mut fds, 1, 100) };
            if ready <= 0 {
                continue;
            }
            match listener.accept() {
                Ok((s, _)) => hand.give(local_as_tcp(s), local),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => {
                    log(format!("quillo: cannot accept a connection: {}\n", e));
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    })
}

/// A local socket's descriptor, as the `TcpStream` the server reads and writes.
#[cfg(unix)]
pub fn local_as_tcp(s: std::os::unix::net::UnixStream) -> std::net::TcpStream {
    use std::os::fd::{FromRawFd, IntoRawFd};
    // SAFETY: the descriptor is given up by `s`; reads, writes, shutting down and timeouts are
    // the same calls on a local socket as on a TCP one (as src/embed.rs does).
    unsafe { std::net::TcpStream::from_raw_fd(s.into_raw_fd()) }
}

/// The descriptor of each event loop's own listener, while it has one (`Listed`).
#[cfg(unix)]
static LISTENING: Mutex<Vec<i32>> = Mutex::new(Vec::new());

/// A loop's listener, in `LISTENING` until it is closed: dropped before it, so that a descriptor
/// closed, and then free for another file, is never touched by `stop`.
struct Listed(#[cfg(unix)] Option<i32>);

impl Listed {
    fn of(listener: &Option<TcpListener>) -> Listed {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let fd = listener.as_ref().map(|l| l.as_raw_fd());
            if let Some(fd) = fd {
                lock(&LISTENING).push(fd);
            }
            Listed(fd)
        }
        #[cfg(not(unix))]
        {
            let _ = listener;
            Listed()
        }
    }
}

impl Drop for Listed {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(fd) = self.0 {
            lock(&LISTENING).retain(|f| *f != fd);
        }
    }
}

/// Stops the server gracefully (see `STOPPING`). The port takes no new connection from now: an
/// event loop busy with a request (computing, or waiting in a SQLite transaction) closed its
/// listener only once it let go, and connections queued meanwhile were reset then, not refused
/// (the user's graceful stop, 2026-11-09; branch feedback56). In its place is a socket that
/// listens on nothing, closed with the loop's listener.
pub fn stop() {
    // Set under the lock: a loop that sees it closes its listener only once the lock is free,
    // and takes the stand-in's failing `accept` for the stop it is.
    #[cfg(unix)]
    let mut listening = lock(&LISTENING);
    STOPPING.store(true, SeqCst);
    #[cfg(unix)]
    for fd in std::mem::take(&mut *listening) {
        // SAFETY: `fd` is a listener's, open while it is in `LISTENING` (`Listed`), and stays
        // open, as the new socket: the loop closes it with its listener, as before.
        unsafe {
            let none = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            if none >= 0 {
                libc::dup2(none, fd);
                libc::close(none);
            }
        }
    }
    #[cfg(unix)]
    drop(listening);
    stop_notice().notify_waiters();
    for w in lock(&LOOPS).iter() {
        let _ = w.wake();
    }
}

/// Told when the server starts stopping: a wait that a stop ends (a stream's `sleep`) waits on it
/// too, rather than looking every 50 ms (the user's graceful stop, 2026-11-09; branch feedback56,
/// found in review). Register (`enable`) before reading `stopping`, so that no stop is missed.
pub fn stop_notice() -> &'static tokio::sync::Notify {
    static N: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

/// Whether the server is stopping.
pub fn stopping() -> bool {
    STOPPING.load(SeqCst)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Work a paused request hands to the pool.
type Job = Box<dyn FnOnce() + Send>;

/// What a paused request waits for: blocking work for a pool thread, or a
/// future for the async runtime (the shared Postgres connections).
enum Wait {
    /// A job for a pool thread; true for a transaction's statement (`wait_elsewhere_in_transaction`).
    Run(Job, bool),
    Spawn(std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>),
    /// Functions to run as coroutines of their own (`parallel`); the
    /// request carries on when all of them have ended.
    Children(Vec<Box<dyn FnOnce()>>),
}

/// How a coroutine ends.
enum End {
    Request(Done),
    /// One that came over HTTP/2 or HTTP/3 (`Handed`): its handle on the program.
    Handed(Box<Worker>),
    Child,
}

type Task = Coroutine<(), Wait, End, DefaultStack>;

/// What a coroutine belongs to.
enum Owner {
    Conn(usize),
    /// A connection the loop does not hold: HTTP/2's or HTTP/3's (`Handed`).
    Far,
    Parent(usize),
}

/// A child's stack: smaller than a request's (it grows when needed).
const CHILD_STACK: usize = 512 << 10;
const SPARE_CHILD_STACKS: usize = 1024;
/// `DEEP_STACK` for a child's stack: more of them are kept (Q-1700).
const DEEP_CHILD_STACK: usize = 64 << 10;

/// What a request's coroutine gives back when it ends.
struct Done {
    conn: Box<Conn>,
    worker: Box<Worker>,
    fate: Fate,
}

struct Running {
    task: Task,
    /// Where its stack ends now (it may have grown).
    limit: usize,
    owner: Owner,
    /// Children still running (`parallel`).
    children: usize,
    /// The request it works for (see `request_number`).
    request: usize,
}

enum Slot {
    Free,
    Idle(Box<Conn>),
    /// Being answered; `again` when something happened to it meanwhile.
    Busy { again: bool },
}

struct Conn {
    stream: TcpStream,
    peer: String,
    input: Vec<u8>,
    output: Vec<u8>,
    /// Registered for writability (an answer did not fit at once).
    writing: bool,
    /// Last time anything happened.
    active: Instant,
    /// When the request now arriving began to.
    receiving: Option<Instant>,
    /// Its head is read, and this is its line for the log: its body is arriving.
    body_of: Option<String>,
    /// When the body began to arrive, and how much had come on the connection then.
    body_from: Option<(Instant, u64)>,
    /// Bytes that came on the connection.
    got: u64,
    _place: Place,
    /// The request being answered came over HTTP/1.0, which has no chunks.
    http10: bool,
    /// `100 Continue` was sent for the request now arriving.
    continued: bool,
    /// Its `100 Continue` waits for the answers to the requests ahead of it (see `take_requests`).
    continue_due: bool,
    /// Close once `output` is written.
    closing: bool,
    /// An answer ended since `sweep` last looked (see there).
    answered: bool,
    /// Written and shut for writing: what still arrives is thrown away
    /// until the client closes (see `linger`).
    lingering: bool,
    /// Requests that arrived (pipelined) but wait to be answered until the
    /// answers before them are written: a client that sends and never reads
    /// cannot have its answers pile up in memory.
    pending: Vec<Item>,
    /// Output has waited to be written since then, the client taking none
    /// of it (`None`: nothing waits). See `sweep`.
    stalled: Option<Instant>,
    /// Reading stopped at `input_cap`, or was passed over for the requests
    /// in `pending`, with more perhaps waiting: read again without waiting
    /// for a new event.
    full: bool,
    /// A chunked body being received: what is decoded so far (see `dechunk`).
    chunked: Option<Dechunk>,
    /// Bridged from a TLS listener (`--https`).
    https: bool,
    /// The scheme mark of its requests: `https` and what its handshake settled on
    /// (`server::tls_said`); None for plain HTTP.
    tls_mark: Option<&'static str>,
    /// In-process TLS session when handled directly inside `httpd::Loop` (no Unix socketpair hop).
    tls: Option<tokio_rustls::rustls::ServerConnection>,
    /// Whether the connection's first bytes have been checked for HTTP/2 prior-knowledge preface.
    h2_checked: bool,
    /// What its body holds of `--max-bodies`, from when it begins to arrive until its answer is
    /// written (FEEDBACK110.md, Q-1733; branch feedback110).
    body: BodyHeld,
    /// The bytes its body waits for in `--max-bodies` (0: none): meanwhile nothing more is read from
    /// it, and its body's timers wait too (`sweep` lets it in when there is room).
    waits: usize,
}

/// Room in a connection's input past the head and the body, for chunk
/// framing and the start of a next request.
const FRAMING: usize = 64 << 10;

/// The most a connection's input holds before it stops reading (until
/// the requests there are taken out).
fn input_cap(max_body: usize) -> usize {
    MAX_HEAD.saturating_add(max_body).saturating_add(FRAMING)
}

/// Answers waiting to be written past which a connection's other requests
/// wait (see `Conn::pending`).
const OUTPUT_HIGH: usize = 256 << 10;

/// A connection given to a thread of its own, with the answers to write on
/// it before anything else (written there, never on the event loop).
pub(crate) type Detached = Box<dyn FnOnce(std::net::TcpStream, Vec<u8>) + Send>;
pub(crate) type TlsDetached = Box<dyn FnOnce(std::net::TcpStream, tokio_rustls::rustls::ServerConnection, Vec<u8>) + Send>;

enum Fate {
    Keep,
    Detach(Detached),
    DetachTls(TlsDetached),
}

/// A complete request, or one that cannot be answered.
enum Item {
    Request { req: HttpRequest, keep_alive: bool, http10: bool },
    /// Its status, what the client is told, the request's line, and for a body over `--max-body`
    /// what the log says of it: its size and the limit (FEEDBACK108.md, Q-1685, and its review;
    /// branch feedback107-109).
    Bad(u16, &'static str, String, Option<Box<str>>),
}

thread_local! {
    /// The yielder of the request coroutine running on this thread, if any.
    static YIELDER: Cell<usize> = const { Cell::new(0) };
    /// The number of the request that coroutine works for.
    static REQUEST: Cell<usize> = const { Cell::new(0) };
}

/// For `Interp::unlocked`: in a request's coroutine, runs `f` on a pool
/// thread while the server answers other requests, and gives back its
/// result. Elsewhere gives `f` back, for the caller to run.
pub fn wait_elsewhere<T: Send, F: FnOnce() -> T + Send>(f: F) -> Result<T, F> {
    wait_elsewhere_as(f, false)
}

/// `wait_elsewhere`, for a statement on a connection that a transaction of this request holds
/// (`Interp::unlocked_in_transaction`): it goes before the other jobs waiting, and gets a thread
/// even when all `max` are taken, perhaps by requests waiting on the locks it holds
/// (FEEDBACK78.md, Q-1168; branch feedback75).
pub fn wait_elsewhere_in_transaction<T: Send, F: FnOnce() -> T + Send>(f: F) -> Result<T, F> {
    wait_elsewhere_as(f, true)
}

#[inline(always)]
fn wait_elsewhere_as<T: Send, F: FnOnce() -> T + Send>(f: F, tx: bool) -> Result<T, F> {
    let y = YIELDER.with(|c| c.get());
    // Not while a SQLite transaction is open on this thread (FEEDBACK44.md, Q-579).
    if y == 0 || held() {
        return Err(f);
    }
    // SAFETY: set by the coroutine itself, whose stack holds the yielder.
    let yielder = unsafe { &*(y as *const Yielder<(), Wait>) };
    let mut out: Option<std::thread::Result<T>> = None;
    let at = &mut out as *mut Option<std::thread::Result<T>> as usize;
    let job: Box<dyn FnOnce() + Send + '_> = Box::new(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        // SAFETY: `out` is on the paused coroutine's stack (below), which is
        // resumed only after this has run.
        unsafe { *(at as *mut Option<std::thread::Result<T>>) = Some(r) };
    });
    // SAFETY: the coroutine stays paused until the job has run, so what the
    // job borrows lives long enough.
    let job: Job = unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + '_>, Job>(job) };
    yielder.suspend(Wait::Run(job, tx));
    YIELDER.with(|c| c.set(y));
    match out.take().expect("the job ran") {
        Ok(v) => Ok(v),
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// In a request's coroutine: runs each function as a coroutine of its own,
/// so that their waits overlap, and returns when all have ended.
pub fn run_children(fs: Vec<Box<dyn FnOnce()>>) {
    let y = YIELDER.with(|c| c.get());
    assert!(y != 0, "run_children outside a request");
    // SAFETY: as in `wait_elsewhere`.
    let yielder = unsafe { &*(y as *const Yielder<(), Wait>) };
    yielder.suspend(Wait::Children(fs));
    YIELDER.with(|c| c.set(y));
}

/// Whether this is a request's coroutine.
pub fn in_task() -> bool {
    YIELDER.with(|c| c.get()) != 0
}

/// In a request's coroutine: a number for the request, the same in its
/// `parallel` calls, and different for requests running at the same time
/// (they count up). The database puts a request's queries on one
/// connection with it (`pg::Lanes`).
pub fn request_number() -> usize {
    REQUEST.with(|c| c.get())
}

thread_local! {
    /// SQLite transactions open on this thread: while one is, nothing here lets the request
    /// pause, as another would run on SQLite's one connection, inside it (FEEDBACK44.md,
    /// Q-579; branch feedback40-43).
    static HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A SQLite transaction opens (`true`) or ends here.
pub fn hold_in_place(open: bool) {
    HELD.with(|h| h.set(if open { h.get() + 1 } else { h.get().saturating_sub(1) }));
}

/// Whether a wait must be done in place: a SQLite transaction is open.
pub fn held() -> bool {
    HELD.with(|h| h.get() > 0)
}

/// In a request's coroutine: runs `fut` on the async runtime while the
/// server answers other requests, and gives back its output (`Err` if it
/// failed unexpectedly). `None` outside a coroutine.
pub fn await_elsewhere<T: Send + 'static>(
    fut: std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>,
) -> Option<Result<T, String>> {
    let y = YIELDER.with(|c| c.get());
    // Not while a SQLite transaction is open: the caller waits in place (Q-579).
    if y == 0 || held() {
        return None;
    }
    // SAFETY: as in `wait_elsewhere`.
    let yielder = unsafe { &*(y as *const Yielder<(), Wait>) };
    let mut out: Option<T> = None;
    let at = &mut out as *mut Option<T> as usize;
    let fut = async move {
        let v = fut.await;
        // SAFETY: `out` is on the paused coroutine's stack, resumed only
        // after this has run (or the future has been dropped).
        unsafe { *(at as *mut Option<T>) = Some(v) };
    };
    yielder.suspend(Wait::Spawn(Box::pin(fut)));
    YIELDER.with(|c| c.set(y));
    Some(out.take().ok_or_else(|| "the database call failed unexpectedly".to_string()))
}

/// Threads that do the waiting for paused requests.
struct Pool {
    /// The jobs waiting, and the threads `claim` counts, changed under this lock (FEEDBACK78.md,
    /// Q-1168; branch feedback75).
    queue: Mutex<Queue>,
    /// Jobs waiting, readable without the lock.
    queued: AtomicUsize,
    ready: Condvar,
    /// Threads looking for work before they sleep (at most two spin): counted up as they start
    /// looking, outside the lock, and down under it, as they take a job or go to sleep.
    spinning: AtomicUsize,
    max: usize,
    done: Mutex<Vec<usize>>,
    waker: Arc<Waker>,
    /// The loop is (about to be) asleep in `poll`: wake it when a job ends.
    sleeping: AtomicBool,
    /// Jobs submitted and not yet done.
    out: AtomicUsize,
}

/// The jobs waiting for a pool thread, and the threads (see `Pool::claim`).
#[derive(Default)]
struct Queue {
    /// Each with whether it is a transaction's statement (`wait_elsewhere_in_transaction`).
    jobs: VecDeque<(usize, Job, bool)>,
    /// Transactions' statements among them: while there are, a thread may start past `max`.
    tx: usize,
    /// Threads asleep on `ready`, and those of them woken and not yet up.
    idle: usize,
    woken: usize,
    /// Threads started and not yet looking.
    starting: usize,
    threads: usize,
}

/// What `claim` asked for, done once the lock is let go.
enum Wake {
    Nothing,
    Notify,
    Start,
}

impl Pool {
    fn submit(self: &Arc<Self>, id: usize, job: Job, tx: bool) {
        self.out.fetch_add(1, SeqCst);
        let wake = {
            let mut q = lock(&self.queue);
            // A transaction's statement goes first: it holds locks and a connection that the
            // requests queued behind it may be waiting for (FEEDBACK78.md, Q-1168; branch
            // feedback75).
            if tx {
                q.tx += 1;
                q.jobs.push_front((id, job, tx));
            } else {
                q.jobs.push_back((id, job, tx));
            }
            self.queued.fetch_add(1, SeqCst);
            self.claim(&mut q)
        };
        self.wake(wake);
    }

    /// Under the lock: a thread more when jobs are waiting and none is coming for them (none
    /// looking, woken and not yet up, or started). A thread that takes a job asks again for those
    /// left, so they go to threads one after another, and a thread looking takes one without
    /// being woken, which costs the loop more than many requests. Before, a submit woke none
    /// while a thread was looking, and a thread took one job and left the rest: of three jobs
    /// submitted together the third waited for a thread to come back, and when the two taken were
    /// statements waiting on a row lock that the third's transaction held, none came back, while
    /// the other threads slept; PostgreSQL waited for good, MySQL for 50 s (FEEDBACK78.md, Q-1168;
    /// branch feedback75).
    fn claim(&self, q: &mut Queue) -> Wake {
        if q.jobs.is_empty() || self.spinning.load(SeqCst) + q.woken + q.starting > 0 {
            return Wake::Nothing;
        }
        if q.idle > q.woken {
            q.woken += 1;
            return Wake::Notify;
        }
        // Past `max` for a transaction's statement: every thread may be waiting on the locks it
        // holds, as MySQL's 100 connections let 65 requests do. As many more as transactions hold
        // connections (each runs one statement at a time): they take only transactions'
        // statements, and end once none is left (`may_take`; Q-1168).
        if q.threads < self.max || q.tx > 0 {
            q.threads += 1;
            q.starting += 1;
            return Wake::Start;
        }
        Wake::Nothing
    }

    fn wake(self: &Arc<Self>, w: Wake) {
        match w {
            Wake::Nothing => {}
            Wake::Notify => self.ready.notify_one(),
            Wake::Start => self.start(),
        }
    }

    /// A thread more, as `claim` counted.
    fn start(self: &Arc<Self>) {
        let pool = self.clone();
        let Err(e) = std::thread::Builder::new().name("quillo-wait".into()).spawn(move || pool.work()) else { return };
        let left = {
            let mut q = lock(&self.queue);
            q.threads -= 1;
            q.starting -= 1;
            q.threads
        };
        // Said once (FEEDBACK41.md, Q-480; branch feedback40-43). With no thread at all, tried
        // again a little later, a few times: another process may have ended. Not run here: the
        // loop would wait with it, and every connection with the loop.
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, SeqCst) {
            eprintln!("quillo: cannot start a thread for waiting work ({}; the account's process limit?); requests wait for the {} threads there are", e, left);
        }
        // Tried again at most once a second, so the loop does not wait each time.
        static TRIED: AtomicU64 = AtomicU64::new(0);
        let now = clock();
        if left == 0 && now.saturating_sub(TRIED.swap(now, SeqCst)) >= 1000 {
            for wait in [5, 20, 75] {
                std::thread::sleep(Duration::from_millis(wait));
                {
                    let mut q = lock(&self.queue);
                    if q.threads >= self.max && q.tx == 0 {
                        break;
                    }
                    q.threads += 1;
                    q.starting += 1;
                }
                let pool = self.clone();
                if std::thread::Builder::new().name("quillo-wait".into()).spawn(move || pool.work()).is_ok() {
                    break;
                }
                let mut q = lock(&self.queue);
                q.threads -= 1;
                q.starting -= 1;
            }
        }
    }

    /// A job, looking for one a little while before sleeping (at most two threads look at
    /// once); `fresh` for a thread's first. None: a thread started past `max` has nothing left
    /// to do.
    fn next(self: &Arc<Self>, fresh: bool) -> Option<(usize, Job)> {
        // No longer starting, before it is counted looking: in between it is neither, which may
        // wake one more thread, never one fewer.
        if fresh {
            lock(&self.queue).starting -= 1;
        }
        if self.spinning.fetch_add(1, SeqCst) < 2 {
            let start = Instant::now();
            let mut i = 0u32;
            loop {
                if self.queued.load(SeqCst) > 0 {
                    let mut q = lock(&self.queue);
                    if self.may_take(&q) {
                        let (id, job, tx) = q.jobs.pop_front().expect("a job");
                        self.spinning.fetch_sub(1, SeqCst);
                        return Some(self.taken(q, id, job, tx));
                    }
                }
                i += 1;
                if i % 64 == 0 {
                    if start.elapsed() > Duration::from_micros(200) {
                        break;
                    }
                    std::thread::yield_now();
                } else {
                    std::hint::spin_loop();
                }
            }
        }
        let mut q = lock(&self.queue);
        // Counted as idle before it stops looking, so a job submitted in
        // between is either seen here or wakes it.
        q.idle += 1;
        self.spinning.fetch_sub(1, SeqCst);
        // After a job, the heap is given back once the thread has waited a second for the next,
        // and once more a second on, as the event loop gives back its own (`Loop::give_back_heap`;
        // FEEDBACK109.md, Q-1702; branch feedback107-109): the rows a thread read stayed its
        // memory for good.
        let mut due = if fresh { 0 } else { 2 };
        loop {
            if self.may_take(&q) {
                let (id, job, tx) = q.jobs.pop_front().expect("a job");
                q.idle -= 1;
                return Some(self.taken(q, id, job, tx));
            }
            // Past `max`, a thread ends once no transaction's statement is left for it: the other
            // jobs wait for a thread within `max`, and one is asked for them.
            if q.threads > self.max {
                q.threads -= 1;
                q.idle -= 1;
                let w = self.claim(&mut q);
                drop(q);
                self.wake(w);
                return None;
            }
            if due == 0 {
                q = self.ready.wait(q).unwrap_or_else(std::sync::PoisonError::into_inner);
            } else {
                let (g, waited) = self.ready.wait_timeout(q, Duration::from_secs(1)).unwrap_or_else(std::sync::PoisonError::into_inner);
                q = g;
                // Not counted idle meanwhile: a job submitted then starts a thread, or waits for
                // this one, which looks again before it sleeps; none waits on a wake gone nowhere.
                if waited.timed_out() && !self.may_take(&q) {
                    due -= 1;
                    q.idle -= 1;
                    drop(q);
                    crate::alloc::give_back();
                    q = lock(&self.queue);
                    q.idle += 1;
                }
            }
            // Up: no longer coming. A wake no one asked for counts one down too, which only
            // wakes another sooner.
            q.woken = q.woken.saturating_sub(1);
        }
    }

    /// Whether a thread may take the job first in the queue: past `max`, only a transaction's
    /// statement (they are all first). The threads past `max` are then no more than the
    /// transactions' statements waiting, one for each connection a transaction holds; taking
    /// other jobs, which may wait as long (a MySQL connection, `http`), they had grown with
    /// every request waiting (Q-1168).
    fn may_take(&self, q: &Queue) -> bool {
        match q.jobs.front() {
            Some(&(_, _, tx)) => tx || q.threads <= self.max,
            None => false,
        }
    }

    /// A job taken, the lock still held: counted out, and one more thread asked for those left
    /// (`claim`).
    fn taken(self: &Arc<Self>, mut q: MutexGuard<'_, Queue>, id: usize, job: Job, tx: bool) -> (usize, Job) {
        self.queued.fetch_sub(1, SeqCst);
        if tx {
            q.tx -= 1;
        }
        let w = self.claim(&mut q);
        drop(q);
        self.wake(w);
        (id, job)
    }

    fn work(self: Arc<Self>) {
        let mut fresh = true;
        while let Some((id, job)) = self.next(fresh) {
            fresh = false;
            job();
            self.finish(id);
        }
    }

    /// Task `id` can carry on.
    fn finish(&self, id: usize) {
        lock(&self.done).push(id);
        self.out.fetch_sub(1, SeqCst);
        if self.sleeping.load(SeqCst) {
            let _ = self.waker.wake();
        }
    }
}

/// Connections handed to an instance by the one that accepts them
/// (`--instances`), so each instance gets its share.
struct Inbox {
    conns: Mutex<Vec<(TcpStream, SocketAddr, bool, Option<tokio_rustls::rustls::ServerConnection>, Option<Held>)>>,
    /// Requests that came over HTTP/2 or HTTP/3 (`hand_request`); None once the loop has ended.
    requests: Mutex<Option<Vec<Handed>>>,
    waker: Arc<Waker>,
}

/// Most of them (`Handed`) running or waiting as tasks of one loop; more wait in its inbox. A
/// connection brings 128, and each has a stack: address space, of which a process has only so many
/// pieces (65,530 on Linux), as HTTP/1.1's one for each connection does not use up (FEEDBACK143.md,
/// Q-2306, found in review; branch h2-waits).
const HANDED: usize = 2048;

/// A request that came over HTTP/2 or HTTP/3, to be answered as a task of an event loop.
pub(crate) type Handed = Box<dyn FnOnce(&Arc<App>, &mut Worker) + Send>;

/// The loops running, each with its instance (`hand_request`).
static HANDED_TO: Mutex<Vec<(Arc<App>, Arc<Inbox>, Arc<Busy>)>> = Mutex::new(Vec::new());

/// Gives a request to the event loop of one of `apps`, from the one at `start` on: the first not
/// computing. There it waits as one over HTTP/1.1 does, without a thread for a `sleep`, a password
/// check, a slow client or PostgreSQL. Given back where none of `apps` has a loop running
/// (FEEDBACK143.md, Q-2306; branch h2-waits).
pub(crate) fn hand_request(apps: &[Arc<App>], start: usize, f: Handed) -> Result<(), Handed> {
    let loops = lock(&HANDED_TO);
    let of = |k: usize| loops.iter().find(|(a, _, _)| Arc::ptr_eq(a, &apps[(start + k) % apps.len()]));
    let free = |b: &Busy| {
        let since = b.since.load(SeqCst);
        since == 0 || clock().saturating_sub(since) < TOO_BUSY.as_millis() as u64
    };
    let to = (0..apps.len()).filter_map(of).find(|(_, _, b)| free(b)).or_else(|| (0..apps.len()).find_map(of));
    let Some((_, inbox, _)) = to else { return Err(f) };
    let mut requests = lock(&inbox.requests);
    let Some(waiting) = requests.as_mut() else { return Err(f) };
    waiting.push(f);
    let _ = inbox.waker.wake();
    Ok(())
}

/// Marks a task's future done when the future ends, even by panicking.
struct Finish(Arc<Pool>, usize);

impl Drop for Finish {
    fn drop(&mut self) {
        self.0.finish(self.1);
    }
}

/// Serves `app` on `listener`, with up to `max_waiting` requests waiting at
/// once (each wait takes a pool thread). Does not return.
pub fn serve(app: Arc<App>, listener: std::net::TcpListener, max_waiting: usize) -> Result<(), String> {
    serve_instances(vec![app], listener, max_waiting)
}

/// Serves each app (instances of one program) with an event loop of its
/// own, on a thread of its own. The first accepts the connections and
/// hands them to each in turn. Does not return.
pub fn serve_instances(apps: Vec<Arc<App>>, listener: std::net::TcpListener, max_waiting: usize) -> Result<(), String> {
    serve_on(apps, Listener::Tcp(listener), max_waiting)
}

/// `serve_instances`, with connections from `listener`.
pub fn serve_on(apps: Vec<Arc<App>>, listener: Listener, max_waiting: usize) -> Result<(), String> {
    // What a channel's batch may be (Q-1172).
    BODY_MOST.store(apps.iter().map(|a| a.max_body).min().unwrap_or(usize::MAX), SeqCst);
    let mut polls = Vec::new();
    let mut inboxes = Vec::new();
    for _ in &apps {
        let poll = Poll::new().map_err(|e| e.to_string())?;
        let waker = Arc::new(Waker::new(poll.registry(), WAKER).map_err(|e| e.to_string())?);
        inboxes.push(Arc::new(Inbox { conns: Mutex::new(Vec::new()), requests: Mutex::new(Some(Vec::new())), waker }));
        polls.push(poll);
    }
    let all_apps = Arc::new(apps.clone());
    let h2_turn = Arc::new(AtomicUsize::new(0));
    let mut apps = apps.into_iter().zip(polls).enumerate();
    let (_, (first_app, first_poll)) = apps.next().ok_or("no instances")?;
    let busy: Vec<Arc<Busy>> = inboxes.iter().map(|_| Arc::new(Busy::default())).collect();
    lock(&LOOPS_BUSY).extend(busy.iter().cloned());
    let _ = std::thread::Builder::new().name("quillo-watch".into()).spawn(watch_loops);
    let mut others = Vec::new();
    for (i, (app, poll)) in apps {
        let inbox = inboxes[i].clone();
        let all_apps = all_apps.clone();
        let h2_turn = h2_turn.clone();
        others.push(
            std::thread::Builder::new()
                .name("quillo-instance".into())
                .stack_size(crate::server::WORKER_STACK)
                .spawn({
                    let busy = busy[i].clone();
                    move || {
                        if let Err(e) = run_loop(app, all_apps, h2_turn, poll, None, inbox, busy, max_waiting) {
                            eprintln!("quillo: {}", e);
                        }
                    }
                })
                .map_err(|e| format!("cannot start an instance: {}", e))?,
        );
    }
    let own = inboxes[0].clone();
    let first_busy = busy[0].clone();
    // On 127.0.0.1, [::1] at the same port too (FEEDBACK112.md, Q-1771; branch feedback112).
    if let Listener::Tcp(l) = &listener {
        if let Some(twin) = loopback_twin(l) {
            let hand = Hand { inboxes: inboxes.clone(), busy: busy.clone(), turn: Arc::new(AtomicUsize::new(0)) };
            let _ = std::thread::Builder::new().name("quillo-accept-v6".into()).spawn(move || twin_connections(twin, hand));
        }
    }
    let listener = match listener {
        Listener::Tcp(listener) => {
            listener.set_nonblocking(true).map_err(|e| e.to_string())?;
            if inboxes.len() > 1 {
                let (taken, all) = (busy, inboxes);
                std::thread::Builder::new().name("quillo-accept".into()).spawn(move || take_connections(listener, all, taken)).map_err(|e| e.to_string())?;
                None
            } else {
                let mut listener = TcpListener::from_std(listener);
                first_poll.registry().register(&mut listener, LISTENER, Interest::READABLE).map_err(|e| e.to_string())?;
                Some(listener)
            }
        }
        Listener::Other(take) => {
            let hand = Hand { inboxes, busy, turn: Arc::new(AtomicUsize::new(0)) };
            std::thread::Builder::new().name("quillo-accept".into()).spawn(move || take(hand)).map_err(|e| e.to_string())?;
            None
        }
    };
    let r = run_loop(first_app, all_apps, h2_turn, first_poll, listener, own, first_busy, max_waiting);
    // Stopping: the other instances finish their requests too.
    for t in others {
        let _ = t.join();
    }
    // And the large files being sent from disk, each on a thread of its own: a download had been
    // cut off as the loops ended (the user's graceful stop, 2026-11-09; branch feedback56, found in
    // review). `--drain`'s time holds here too (main.rs's `stop_asked`).
    // And the requests that came over HTTP/2 and HTTP/3, which no loop holds: they were cut off,
    // an HTTP/2 one with an empty answer (FEEDBACK143.md, Q-2308; branch h2-waits).
    while STOPPING.load(SeqCst) && (crate::statics::sending() > 0 || crate::h2srv::owed() > 0) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let answered = Instant::now();
    while STOPPING.load(SeqCst) && crate::h2srv::open() > 0 && answered.elapsed() < LINGER {
        std::thread::sleep(Duration::from_millis(5));
    }
    // A clean stop, every request answered: the pages' WebTransport sessions are told the server
    // is going, as a WebSocket's close tells them, rather than finding out from the keep-alive 20 s
    // on (FEEDBACK80.md, Q-1265); and each SQLite database is checkpointed and closed, so the file
    // is whole once the program has ended (FEEDBACK80.md, Q-1260; branch feedback72-81).
    if STOPPING.load(SeqCst) {
        crate::wt::close_all();
        crate::db::close_all(Duration::from_secs(1));
    }
    r
}

fn run_loop(
    app: Arc<App>,
    all_apps: Arc<Vec<Arc<App>>>,
    h2_turn: Arc<AtomicUsize>,
    poll: Poll,
    listener: Option<TcpListener>,
    inbox: Arc<Inbox>,
    busy: Arc<Busy>,
    max_waiting: usize,
) -> Result<(), String> {
    OWN_BUSY.with(|b| *b.borrow_mut() = Some(busy.clone()));
    let waker = inbox.waker.clone();
    lock(&LOOPS).push(waker.clone());
    let pool = Arc::new(Pool {
        queue: Mutex::new(Queue::default()),
        queued: AtomicUsize::new(0),
        ready: Condvar::new(),
        spinning: AtomicUsize::new(0),
        max: max_waiting.max(1),
        done: Mutex::new(Vec::new()),
        waker,
        sleeping: AtomicBool::new(false),
        out: AtomicUsize::new(0),
    });
    let listed = Listed::of(&listener);
    lock(&HANDED_TO).push((app.clone(), inbox.clone(), busy.clone()));
    let requests = inbox.clone();
    let mut l = Loop {
        app,
        all_apps,
        h2_turn,
        poll,
        listener,
        inbox,
        busy,
        requests: 0,
        far: 0,
        slots: Vec::new(),
        free: Vec::new(),
        ready: VecDeque::new(),
        ended: std::collections::HashSet::new(),
        tasks: Vec::new(),
        free_tasks: Vec::new(),
        workers: Vec::new(),
        stacks: Vec::new(),
        child_stacks: Vec::new(),
        checked: 0,
        checked_children: 0,
        collected: 0,
        collect_again: false,
        runnable: Vec::new(),
        pool,
        now: Instant::now(),
        chunk: vec![0u8; 16 << 10].into_boxed_slice(),
    };
    let r = l.run();
    lock(&HANDED_TO).retain(|(_, i, _)| !Arc::ptr_eq(i, &requests));
    lock(&requests.requests).take();
    drop(listed);
    drop(l);
    r
}

struct Loop {
    app: Arc<App>,
    all_apps: Arc<Vec<Arc<App>>>,
    h2_turn: Arc<AtomicUsize>,
    poll: Poll,
    /// Only the first instance listens.
    listener: Option<TcpListener>,
    /// Connections handed to this instance.
    inbox: Arc<Inbox>,
    /// Every instance's inbox, for the one that listens (empty when alone).
    busy: Arc<Busy>,
    /// Requests started, for their numbers.
    requests: usize,
    /// Tasks whose request came over HTTP/2 or HTTP/3 (`HANDED`).
    far: usize,
    slots: Vec<Slot>,
    free: Vec<usize>,
    /// Connections with something to do, oldest first.
    ready: VecDeque<usize>,
    /// Connections whose client has said it sends no more (its FIN, in the event): read to the
    /// end, as with the data that came with it nothing else will say so (FEEDBACK49.md, Q-600;
    /// branch main).
    ended: std::collections::HashSet<usize>,
    tasks: Vec<Option<Running>>,
    free_tasks: Vec<usize>,
    /// Handles on the program for requests to run with, kept for reuse.
    workers: Vec<Box<Worker>>,
    stacks: Vec<DefaultStack>,
    child_stacks: Vec<DefaultStack>,
    /// How many of the first `stacks` and `child_stacks` the last sweep found shallow, untouched
    /// since: the others are looked at by the next (`give_back_stacks`; FEEDBACK109.md, Q-1700;
    /// branch feedback107-109).
    checked: usize,
    checked_children: usize,
    /// `requests` as the heap was last given back (`give_back_heap`; FEEDBACK109.md, Q-1702;
    /// branch feedback107-109), and whether once more is due.
    collected: usize,
    collect_again: bool,
    /// Tasks whose children have all ended, to resume.
    runnable: Vec<usize>,
    pool: Arc<Pool>,
    /// The time, as of the last wait for events.
    now: Instant,
    /// Where reads land before they join a connection's input.
    chunk: Box<[u8]>,
}

impl Loop {
    fn run(&mut self) -> Result<(), String> {
        let app = self.app.clone();
        let gil = &app.shared_ref().gil;
        gil.acquire();
        let mut events = Events::with_capacity(1024);
        let mut swept = Instant::now();
        let mut draining: Option<Instant> = None;
        crate::value::defer_drops();
        loop {
            let handed = std::mem::take(&mut *lock(&self.inbox.conns));
            for (stream, peer, https, tls, held) in handed {
                self.adopt(stream, peer, https, tls, held);
            }
            if self.handed_waiting() {
                let room = HANDED - self.far;
                let handed: Vec<Handed> = lock(&self.inbox.requests).as_mut().map_or(Vec::new(), |w| w.drain(..w.len().min(room)).collect());
                for f in handed {
                    self.start_handed(f);
                }
            }
            let done = std::mem::take(&mut *lock(&self.pool.done));
            for id in done {
                self.step(id);
            }
            while !self.runnable.is_empty() {
                for id in std::mem::take(&mut self.runnable) {
                    self.step(id);
                }
            }
            let ready = self.ready.len();
            for _ in 0..ready {
                if let Some(i) = self.ready.pop_front() {
                    WAITING.with(|c| c.set(self.ready.len() + self.runnable.len()));
                    self.serve(i);
                }
            }
            WAITING.with(|c| c.set(0));
            // A reload, or threads `parallel` started, are waiting to run.
            if gil.waiting() > 0 {
                gil.hand_over();
            }
            flush_log();
            let later = crate::value::deferred_drops();
            if !later.is_empty() {
                crate::driver::runtime().spawn(async move { drop(later) });
            }
            // Sleep only when there is nothing to do.
            self.pool.sleeping.store(true, SeqCst);
            let idle = self.ready.is_empty()
                && self.runnable.is_empty()
                && lock(&self.pool.done).is_empty()
                && lock(&self.inbox.conns).is_empty()
                && !self.handed_waiting();
            let r = if idle {
                gil.release();
                let wait = if draining.is_some() { Duration::from_millis(20) } else { Duration::from_secs(1) };
                let r = self.poll.poll(&mut events, Some(wait));
                // A second with nothing to do: past mimalloc's purge delay, the memory freed since
                // the last time goes back to the system (`give_back_heap`).
                if r.is_ok() && events.is_empty() && draining.is_none() {
                    self.give_back_heap();
                }
                gil.acquire();
                r
            } else {
                self.poll.poll(&mut events, Some(Duration::ZERO))
            };
            self.pool.sleeping.store(false, SeqCst);
            self.now = Instant::now();
            if let Err(e) = r {
                if e.kind() != ErrorKind::Interrupted {
                    eprintln!("quillo: waiting for connections failed: {}", e);
                }
                continue;
            }
            let mut accept = false;
            for ev in events.iter() {
                match ev.token() {
                    LISTENER => accept = true,
                    WAKER => {}
                    Token(i) => {
                        if ev.is_read_closed() {
                            self.ended.insert(i);
                        }
                        self.ready.push_back(i)
                    }
                }
            }
            if accept {
                self.accept();
            }
            if swept.elapsed() >= Duration::from_secs(1) {
                self.sweep();
                // Scopes held from outside when they ended, looked at again a few at a time, so
                // that a server gone quiet frees them too (FEEDBACK65.md, Q-941 review 1; branch
                // feedback65).
                crate::value::look_again();
                swept = Instant::now();
            }
            if STOPPING.load(SeqCst) {
                let since = *draining.get_or_insert(self.now);
                if let Some(mut l) = self.listener.take() {
                    let _ = self.poll.registry().deregister(&mut l);
                    #[cfg(unix)]
                    {
                        use std::os::fd::AsRawFd;
                        lock(&LISTENING).retain(|f| *f != l.as_raw_fd());
                    }
                }
                self.close_idle();
                if self.now.duration_since(since) >= STOP_BODY {
                    self.refuse_arriving();
                }
                if (self.quiet() && self.none_to_come()) || drain().is_some_and(|d| self.now.duration_since(since) >= d) {
                    flush_log();
                    gil.release();
                    return Ok(());
                }
            }
        }
    }

    /// Stopping: closes the connections with nothing in progress (no
    /// request arriving, nothing left to write).
    fn close_idle(&mut self) {
        for i in 0..self.slots.len() {
            let Slot::Idle(c) = &self.slots[i] else { continue };
            if c.receiving.is_none() && c.output.is_empty() {
                if let Slot::Idle(c) = std::mem::replace(&mut self.slots[i], Slot::Free) {
                    self.close(i, c);
                }
            }
        }
    }

    /// Stopping, `STOP_BODY` after the stop: each request still arriving (its head or its body)
    /// is told 503, with `Connection: close`, and its connection closed once that is written. The
    /// stop waits, with no limit unless `--drain` sets one, for the requests being answered, which
    /// it would cut off (the user's graceful stop, 2026-11-09); one that has not yet arrived has
    /// had no work done, and a body trickled at a little over 1 KiB/s held a stop for as long as
    /// it kept coming, 78 s seen and hours possible (FEEDBACK75.md, Q-1091; branch feedback75).
    /// A connection with an answer still being written, or requests waiting their turn
    /// (`pending`), keeps its place until they are written.
    fn refuse_arriving(&mut self) {
        for i in 0..self.slots.len() {
            let Slot::Idle(c) = &self.slots[i] else { continue };
            if c.receiving.is_none() || c.lingering || !c.pending.is_empty() || !c.output.is_empty() {
                continue;
            }
            let Slot::Idle(mut c) = std::mem::replace(&mut self.slots[i], Slot::Free) else { continue };
            if let Some(line) = c.body_of.take() {
                log_refused(&line, 503, "the server is stopping, and the body had not come 30 s after");
            }
            write_response(&mut c.output, &crate::server::plain_response(503, "the server is stopping\n"), false, true);
            if let Ok(true) = flush(&mut c) {
                self.linger(i, c);
                continue;
            }
            self.close(i, c);
        }
    }

    /// The spare stacks used deeper than `DEEP_STACK` since the last sweep, given back to the
    /// system whole: a deep request's pages stayed in memory as long as its stack was kept, for
    /// good (FEEDBACK109.md, Q-1700; branch feedback107-109). Looked at here, once a second, by
    /// what is in memory (`stack::used_deeper`), not as each request ends, which would cost every
    /// request a system call; and whatever went deep, machine code too. A new stack is made when
    /// one is needed.
    fn give_back_stacks(&mut self) {
        fn shallow(stacks: &mut Vec<DefaultStack>, checked: &mut usize, deep: usize) {
            let (mut i, from) = (0, *checked);
            stacks.retain(|s| {
                i += 1;
                i <= from || !crate::stack::used_deeper(s, deep)
            });
            *checked = stacks.len();
        }
        shallow(&mut self.stacks, &mut self.checked, DEEP_STACK);
        shallow(&mut self.child_stacks, &mut self.checked_children, DEEP_CHILD_STACK);
    }

    /// The memory this loop's thread has freed, given back to the system, when the loop has had a
    /// second with nothing to do after answering requests: mimalloc gives a thread's free pages
    /// back only after its purge delay, at that thread's next call into it, and an idle loop
    /// makes none, so a server kept its busiest moment's memory, 37 MB where 6 MB was in use
    /// (FEEDBACK109.md, Q-1702; branch feedback107-109). Not as the loop goes idle: before the
    /// delay nothing was given back, and each request at one connection paid for it. Twice, a
    /// second apart: what the first frees waits out the delay too.
    fn give_back_heap(&mut self) {
        if self.requests != self.collected {
            self.collected = self.requests;
            self.collect_again = true;
        } else if !std::mem::take(&mut self.collect_again) {
            return;
        }
        crate::alloc::give_back();
    }

    /// Whether a request that came over HTTP/2 or HTTP/3 is to be started now.
    fn handed_waiting(&self) -> bool {
        self.far < HANDED && lock(&self.inbox.requests).as_ref().is_some_and(|w| !w.is_empty())
    }

    /// Stopping: takes no more of them, once none waits. One given to a loop as it ended was lost
    /// (FEEDBACK143.md, Q-2308, found in review; branch h2-waits).
    fn none_to_come(&self) -> bool {
        let mut waiting = lock(&self.inbox.requests);
        let none = waiting.as_ref().is_none_or(Vec::is_empty);
        if none {
            *waiting = None;
        }
        none
    }

    /// Nothing being answered or written any more.
    fn quiet(&self) -> bool {
        self.tasks.iter().all(Option::is_none)
            && self.slots.iter().all(|s| match s {
                Slot::Free => true,
                Slot::Busy { .. } => false,
                Slot::Idle(c) => c.output.is_empty() && c.receiving.is_none(),
            })
    }

    fn accept(&mut self) {
        loop {
            let Some(listener) = &self.listener else { return };
            match listener.accept() {
                Ok((stream, peer)) => self.adopt(stream, peer, false, None, None),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                // The stand-in `stop` put there listens on nothing.
                Err(_) if STOPPING.load(SeqCst) => return,
                Err(e) => {
                    // Out of file descriptors, for one: try again when the
                    // next connection arrives.
                    log(format!("quillo: cannot accept a connection: {}\n", e));
                    return;
                }
            }
        }
    }

    /// Takes a new connection into this loop.
    /// `held`: one already held to the limits (a TLS connection, since before its handshake).
    fn adopt(&mut self, mut stream: TcpStream, peer: SocketAddr, https: bool, tls: Option<tokio_rustls::rustls::ServerConnection>, held: Option<Held>) {
        let place = match held {
            Some(h) => h.into_place(),
            None => match place_for(&peer) {
                Some(p) => p,
                None => return,
            },
        };
        let _ = stream.set_nodelay(true);
        let i = self.free.pop().unwrap_or_else(|| {
            self.slots.push(Slot::Free);
            self.slots.len() - 1
        });
        if self.poll.registry().register(&mut stream, Token(i), Interest::READABLE).is_err() {
            self.free.push(i);
            return;
        }
        self.slots[i] = Slot::Idle(Box::new(Conn {
            stream,
            peer: ip_of(&peer),
            input: Vec::new(),
            output: Vec::new(),
            writing: false,
            active: self.now,
            receiving: None,
            body_of: None,
            body_from: None,
            got: 0,
            _place: place,
            http10: false,
            continued: false,
            continue_due: false,
            closing: false,
            answered: false,
            lingering: false,
            pending: Vec::new(),
            stalled: None,
            full: false,
            chunked: None,
            https,
            tls_mark: tls.as_ref().map(|t| crate::server::tls_said(t)).or(https.then_some("https")),
            tls,
            h2_checked: https,
            body: BodyHeld::none(),
            waits: 0,
        }));
        crate::metrics::CONNECTIONS.fetch_add(1, SeqCst);
        // Its first request has often arrived with it.
        self.ready.push_back(i);
    }

    /// Closes connections idle too long, too slow to send a request, or
    /// not reading their answers.
    fn sweep(&mut self) {
        self.give_back_stacks();
        // Handles on a version of the program loaded over: let go, with its
        // database connections (requests still running on it keep theirs).
        let app = self.app.clone();
        self.workers.retain(|w| !w.outdated(&app));
        let now = Instant::now();
        let idle = idle();
        for i in 0..self.slots.len() {
            let Slot::Idle(c) = &mut self.slots[i] else { continue };
            // A body waiting for room in --max-bodies: let in when there is some, its timers from
            // then; meanwhile none of them runs (FEEDBACK110.md, Q-1733; branch feedback110).
            if c.waits > 0 {
                if let Some(h) = take_body(c.waits, &c.peer, false) {
                    c.body = h;
                    c.waits = 0;
                    c.active = now;
                    c.body_from = Some((now, c.got));
                    self.ready.push_back(i);
                }
                continue;
            }
            // Room in an empty input past 1 MiB (a body in chunks, or one sent with the next
            // request, copied out of it), let go of after a second without a read: kept, it
            // stayed with the connection, counted nowhere in --max-bodies (FEEDBACK110.md,
            // Q-1733; branch feedback110). Let go of as each body was taken out, a connection
            // sending one after another wrote each into new pages: 2 MiB bodies 8% slower.
            if c.input.is_empty() && c.input.capacity() > 1 << 20 && now.duration_since(c.active) >= Duration::from_secs(1) {
                c.input = Vec::new();
            }
            let stale = match c.receiving {
                _ if c.lingering => now.duration_since(c.active) > LINGER,
                // A head must come whole in time; a body may take as long as it keeps coming,
                // as nginx's `client_body_timeout`: a photo from a phone on a weak link took
                // longer than 30 s and was reset (FEEDBACK36.md, Q-432; branch feedback36-39).
                Some(_) if c.body_of.is_some() => now.duration_since(c.active) > SLOW || too_slow(c, now),
                Some(since) => now.duration_since(since) > SLOW,
                // A client that takes none of its answer for this long
                // would hold the connection and the answer forever.
                None => match c.stalled {
                    Some(since) if !c.output.is_empty() || c.tls.as_ref().is_some_and(|t| t.wants_write()) => now.duration_since(since) > SLOW,
                    // Idle from the end of its last answer, as nginx's `keepalive_timeout` counts:
                    // stamped only when its request began, a connection whose answer took longer
                    // than `IDLE` (a stream, a long wait) was closed within a second of the
                    // answer's end, which had kept it alive, and the client's next request there
                    // was cut off (FEEDBACK65.md, Q-942; branch feedback65). Stamped at the first
                    // look after the answer, within two seconds of its end: the clock read as each
                    // answer ends cost a request 0.3% more instructions, and `self.now` there is
                    // from before an answer that computed all along. Not while a request arrives,
                    // whose own times are above.
                    _ if std::mem::take(&mut c.answered) => {
                        c.active = now;
                        false
                    }
                    _ => c.output.is_empty()
                        && !c.tls.as_ref().is_some_and(|t| t.wants_write())
                        && now.duration_since(c.active) > idle,
                },
            };
            if stale {
                if let Slot::Idle(mut c) = std::mem::replace(&mut self.slots[i], Slot::Free) {
                    // Told why, with a 408, and the log says so when the request was known
                    // (FEEDBACK36.md, Q-432 and Q-446; branch feedback36-39). Only when no
                    // earlier answer still waits to be written, so a 408 is never queued
                    // behind unsent bytes (or buffered into a stalled TLS session).
                    if c.receiving.is_some()
                        && !c.lingering
                        && c.output.is_empty()
                        && !c.tls.as_ref().is_some_and(|t| t.wants_write())
                    {
                        if let Some(line) = c.body_of.take() {
                            let why = if too_slow(&c, now) { "the body came at less than 1 KiB/s" } else { "nothing of the body came for 30 s" };
                            log_refused(&line, 408, why);
                        }
                        write_response(&mut c.output, &crate::server::plain_response(408, "request timeout\n"), false, true);
                        if let Ok(true) = flush(&mut c) {
                            self.linger(i, c);
                            continue;
                        }
                    }
                    self.close(i, c);
                }
            }
        }
    }

    fn close(&mut self, i: usize, mut c: Box<Conn>) {
        let _ = self.poll.registry().deregister(&mut c.stream);
        self.ended.remove(&i);
        self.slots[i] = Slot::Free;
        self.free.push(i);
        crate::metrics::CONNECTIONS.fetch_sub(1, SeqCst);
    }

    /// Ends a connection whose answers are all written. Closing it at once
    /// while the client is still sending (a body refused as too large, say)
    /// makes the system reset the connection, and the client may lose the
    /// answer; so it is shut for writing and kept until the client closes
    /// too, throwing away what arrives, for `LINGER` at most.
    fn linger(&mut self, i: usize, mut c: Box<Conn>) {
        if let Some(ref mut tls) = c.tls {
            tls.send_close_notify();
            while tls.wants_write() {
                match tls.write_tls(&mut c.stream) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        }
        if c.stream.shutdown(std::net::Shutdown::Write).is_err() {
            return self.close(i, c);
        }
        c.lingering = true;
        c.active = self.now;
        c.input = Vec::new();
        c.chunked = None;
        c.full = false;
        c.receiving = None;
        c.body_of = None;
        c.body_from = None;
        c.continued = false;
        c.continue_due = false;
        if c.writing {
            c.writing = false;
            let _ = self.poll.registry().reregister(&mut c.stream, Token(i), Interest::READABLE);
        }
        self.slots[i] = Slot::Idle(c);
        // What already arrived raises no new event.
        self.ready.push_back(i);
    }

    /// Something happened on connection `i`: write, read, and start
    /// answering what has arrived.
    fn serve(&mut self, i: usize) {
        let mut c = match self.slots.get_mut(i) {
            Some(slot @ Slot::Idle(_)) => match std::mem::replace(slot, Slot::Busy { again: false }) {
                Slot::Idle(c) => c,
                _ => unreachable!(),
            },
            Some(Slot::Busy { again }) => {
                *again = true;
                return;
            }
            _ => return,
        };
        if c.lingering {
            loop {
                match read_conn(&mut c, &mut self.chunk) {
                    Ok(0) => return self.close(i, c),
                    Ok(_) => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(_) => return self.close(i, c),
                }
            }
            self.slots[i] = Slot::Idle(c);
            return;
        }
        c.active = self.now;
        if !c.output.is_empty() || c.tls.as_ref().is_some_and(|t| t.wants_write()) {
            match flush(&mut c) {
                Err(_) => return self.close(i, c),
                // The client is not reading: read no more from it either.
                Ok(false) => return self.park(i, c),
                Ok(true) if c.closing && c.pending.is_empty() => return self.linger(i, c),
                Ok(true) => {}
            }
        }
        if !c.pending.is_empty() {
            let items = std::mem::take(&mut c.pending);
            // What arrived meanwhile is read once they are answered: the event that said so is
            // used up here, and the last bytes of a request behind them waited unread for its
            // 408 (FEEDBACK65.md, Q-949; branch feedback65).
            c.full = true;
            return self.start(i, c, items);
        }
        // A body waiting for room in --max-bodies: nothing more is read until it has some
        // (FEEDBACK110.md, Q-1733; branch feedback110).
        if c.waits > 0 {
            match take_body(c.waits, &c.peer, false) {
                Some(h) => {
                    c.body = h;
                    c.waits = 0;
                    c.body_from = Some((self.now, c.got));
                }
                None => {
                    self.slots[i] = Slot::Idle(c);
                    return;
                }
            }
        }
        let mut ended = false;
        let told_end = self.ended.remove(&i);
        let chunk = &mut self.chunk;
        let cap = input_cap(self.app.max_body);
        let is_tls = c.tls.is_some();
        c.full = false;
        loop {
            // No more than a request can take: the rest waits in the socket
            // until the requests read so far are taken out.
            if c.input.len() >= cap {
                c.full = true;
                break;
            }
            // Where a whole body might not fit in --max-bodies, no more than a head and a small
            // body before the head is read: a body that begins there is set aside, or waits,
            // before the rest is read. Read to the end at once, a fast sender's 1 MiB was all in
            // memory before it was counted (FEEDBACK110.md, Q-1733; branch feedback110). Each stop
            // takes out a request or begins a body, so it cannot come round again for nothing.
            if c.body_of.is_none() && c.input.len() >= MAX_HEAD + SMALL_BODY && bodies_tight(cap) {
                c.full = true;
                break;
            }
            match read_conn(&mut c, chunk) {
                Ok(0) => {
                    ended = true;
                    break;
                }
                Ok(n) => {
                    c.got += n as u64;
                    crate::interp::push_short_bytes(&mut c.input, &chunk[..n]);
                    // Less than asked for: that was all there was. (What
                    // arrives later raises a new event, so there is no need
                    // for another read just to be told so, unless the client
                    // has said it sends no more, which raises none: Q-600.)
                    // Not on Windows: there the socket is watched again only
                    // once a read finds nothing (mio's `WouldBlock`), and a
                    // kept-alive connection's next request was never seen: 19
                    // of 40 waited forever, and pages stalled on their CSS and
                    // the next click (FEEDBACK112.md, Q-1770; branch
                    // feedback112). One more read a request, there only.
                    if cfg!(not(windows)) && !is_tls && n < chunk.len() && !told_end {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return self.close(i, c),
            }
        }
        // Stopped at the cap with the client's end not yet read: kept for the next read, as no
        // event will say it again (Q-600; found in review).
        if told_end && c.full && !ended {
            self.ended.insert(i);
        }
        // Detect HTTP/2 prior-knowledge preface (`PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n`) on plain TCP.
        if !c.h2_checked && !c.input.is_empty() {
            let preface = crate::h2srv::H2_PREFACE;
            let n = c.input.len().min(preface.len());
            if c.input[..n] == preface[..n] {
                if c.input.len() < preface.len() {
                    if ended {
                        return self.close(i, c);
                    }
                    c.receiving.get_or_insert(self.now);
                    return self.finish(i, c, Fate::Keep);
                }
                let _ = self.poll.registry().deregister(&mut c.stream);
                self.slots[i] = Slot::Free;
                self.free.push(i);
                // Still counted, with its place, for as long as the HTTP/2 connection lasts
                // (FEEDBACK110.md, Q-1730; branch feedback110).
                let held = Held(Some(std::mem::replace(&mut c._place, Place(None))));
                let prefix = std::mem::take(&mut c.input);
                let peer = std::mem::take(&mut c.peer);
                let https = c.https;
                if let Some(stream) = into_std(c.stream) {
                    crate::h2srv::spawn_plain(stream, prefix, self.all_apps.clone(), self.h2_turn.clone(), peer, https, held);
                }
                return;
            }
            c.h2_checked = true;
        }
        // A bug in parsing costs this connection, not the server.
        let (max_body, now) = (self.app.max_body, self.now);
        let items = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| take_requests(&mut c, max_body, now))) {
            Ok(items) => items,
            Err(_) => {
                eprintln!("quillo: internal error (a bug in Quillo) while reading a request");
                return self.close(i, c);
            }
        };
        if items.is_empty() {
            // Full, and still no whole request: nothing more can arrive.
            if ended || c.input.len() >= cap {
                return self.close(i, c);
            }
            return self.finish(i, c, Fate::Keep);
        }
        if ended {
            c.closing = true;
        }
        self.start(i, c, items);
    }

    /// Answers `items` in a coroutine of their own.
    fn start(&mut self, i: usize, mut conn: Box<Conn>, items: Vec<Item>) {
        let app = self.app.clone();
        let mut worker = self.workers.pop().unwrap_or_else(|| Box::new(Worker::new(&app)));
        let Some(stack) = self.request_stack() else { return self.close(i, conn) };
        let limit = crate::stack::limit_of(&stack);
        let task = Task::with_stack(stack, move |y: &Yielder<(), Wait>, ()| {
            YIELDER.with(|c| c.set(y as *const Yielder<(), Wait> as usize));
            let fate = answer(&app, &mut worker, &mut conn, items);
            End::Request(Done { conn, worker, fate })
        });
        self.requests = self.requests.wrapping_add(1);
        let id = self.new_task(Running { task, limit, owner: Owner::Conn(i), children: 0, request: self.requests });
        self.step(id);
    }

    /// A stack for a request's coroutine; None, said in the log, when there is no memory for one.
    #[inline(always)]
    fn request_stack(&mut self) -> Option<DefaultStack> {
        match self.stacks.pop() {
            Some(s) => {
                self.checked = self.checked.min(self.stacks.len());
                Some(s)
            }
            None => match DefaultStack::new(STACK) {
                Ok(s) => Some(s),
                Err(e) => {
                    log(format!("quillo: no stack for a request: {}\n", e));
                    None
                }
            },
        }
    }

    /// Answers a request that came over HTTP/2 or HTTP/3 as a task of this loop
    /// (FEEDBACK143.md, Q-2306; branch h2-waits). Let go where there is no stack for it, which
    /// ends its stream.
    fn start_handed(&mut self, f: Handed) {
        let app = self.app.clone();
        let mut worker = self.workers.pop().unwrap_or_else(|| Box::new(Worker::new(&app)));
        let Some(stack) = self.request_stack() else { return };
        self.far += 1;
        let limit = crate::stack::limit_of(&stack);
        let task = Task::with_stack(stack, move |y: &Yielder<(), Wait>, ()| {
            YIELDER.with(|c| c.set(y as *const Yielder<(), Wait> as usize));
            f(&app, &mut worker);
            End::Handed(worker)
        });
        self.requests = self.requests.wrapping_add(1);
        let id = self.new_task(Running { task, limit, owner: Owner::Far, children: 0, request: self.requests });
        self.step(id);
    }

    fn new_task(&mut self, r: Running) -> usize {
        let id = self.free_tasks.pop().unwrap_or_else(|| {
            self.tasks.push(None);
            self.tasks.len() - 1
        });
        self.tasks[id] = Some(r);
        id
    }

    /// Starts `f` as a child of task `parent`.
    fn start_child(&mut self, parent: usize, f: Box<dyn FnOnce()>) {
        let stack = match self.child_stacks.pop() {
            Some(s) => {
                self.checked_children = self.checked_children.min(self.child_stacks.len());
                s
            }
            None => match DefaultStack::new(CHILD_STACK) {
                Ok(s) => s,
                Err(e) => {
                    // Nothing runs it: its result stays empty, which
                    // `parallel` reports as a failure.
                    log(format!("quillo: no stack for a parallel call: {}\n", e));
                    return self.child_ended(parent);
                }
            },
        };
        let limit = crate::stack::limit_of(&stack);
        let task = Task::with_stack(stack, move |y: &Yielder<(), Wait>, ()| {
            YIELDER.with(|c| c.set(y as *const Yielder<(), Wait> as usize));
            f();
            End::Child
        });
        let request = self.tasks[parent].as_ref().map_or(0, |p| p.request);
        let id = self.new_task(Running { task, limit, owner: Owner::Parent(parent), children: 0, request });
        self.step(id);
    }

    fn child_ended(&mut self, parent: usize) {
        if let Some(p) = self.tasks[parent].as_mut() {
            p.children -= 1;
            if p.children == 0 {
                self.runnable.push(parent);
            }
        }
    }

    /// Runs task `id` until it waits or ends.
    fn step(&mut self, id: usize) {
        let Some(r) = self.tasks[id].as_mut() else { return };
        let outer = crate::stack::switch(r.limit);
        REQUEST.with(|c| c.set(r.request));
        self.busy.request.store(r.request, SeqCst);
        self.busy.since.store(clock(), SeqCst);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.task.resume(())));
        self.busy.since.store(0, SeqCst);
        self.busy.over.store(false, SeqCst);
        r.limit = crate::stack::switch(outer);
        YIELDER.with(|c| c.set(0));
        match res {
            Ok(CoroutineResult::Yield(Wait::Run(job, tx))) => self.pool.submit(id, job, tx),
            Ok(CoroutineResult::Yield(Wait::Spawn(fut))) => {
                self.pool.out.fetch_add(1, SeqCst);
                let done = Finish(self.pool.clone(), id);
                crate::driver::runtime().spawn(async move {
                    let _done = done;
                    fut.await;
                });
            }
            Ok(CoroutineResult::Yield(Wait::Children(fs))) => {
                if let Some(r) = self.tasks[id].as_mut() {
                    r.children = fs.len();
                }
                if fs.is_empty() {
                    self.runnable.push(id);
                }
                for f in fs {
                    self.start_child(id, f);
                }
            }
            Ok(CoroutineResult::Return(end)) => {
                let r = self.tasks[id].take().expect("running");
                self.free_tasks.push(id);
                // Its page states go with it (FEEDBACK68.md; branch global-state).
                if matches!(r.owner, Owner::Conn(_) | Owner::Far) {
                    crate::value::page_end(r.request);
                }
                match (end, r.owner) {
                    (End::Request(done), Owner::Conn(slot)) => {
                        if self.stacks.len() < SPARE_STACKS {
                            self.stacks.push(r.task.into_stack());
                        }
                        self.workers.push(done.worker);
                        let mut conn = done.conn;
                        // Its request has ended: what its body held of --max-bodies is given
                        // back, unless the next request's body has begun, whose it then is
                        // (FEEDBACK110.md, Q-1733; branch feedback110).
                        if conn.body_of.is_none() {
                            conn.body = BodyHeld::none();
                        }
                        // A request that had partly arrived before these answers, and waited
                        // unread while they were made, is timed from their end, as its idleness
                        // is: timed from before them, a pipelined request behind an answer of over
                        // 30 s was answered 408 as that answer ended, though its rest came at once
                        // (FEEDBACK65.md, Q-942; branch feedback65). One still arriving after that
                        // keeps the times it began with.
                        if conn.receiving.is_some() {
                            let now = Instant::now();
                            conn.receiving = Some(now);
                            conn.active = now;
                            if conn.body_from.is_some() {
                                conn.body_from = Some((now, conn.got));
                            }
                        }
                        // Its `100 Continue` goes after their answers, once none waits to be
                        // made; not when the connection ends with them (FEEDBACK65.md, Q-948;
                        // branch feedback65).
                        if conn.continue_due && conn.pending.is_empty() {
                            conn.continue_due = false;
                            if !conn.closing && matches!(done.fate, Fate::Keep) {
                                conn.output.extend_from_slice(b"HTTP/1.1 100 Continue\r\n\r\n");
                            }
                        }
                        self.finish(slot, conn, done.fate);
                    }
                    (End::Handed(worker), _) => {
                        self.far -= 1;
                        if self.stacks.len() < SPARE_STACKS {
                            self.stacks.push(r.task.into_stack());
                        }
                        self.workers.push(worker);
                    }
                    (_, Owner::Parent(parent)) => {
                        if self.child_stacks.len() < SPARE_CHILD_STACKS {
                            self.child_stacks.push(r.task.into_stack());
                        }
                        self.child_ended(parent);
                    }
                    (End::Child, Owner::Conn(_)) | (_, Owner::Far) => unreachable!("a request ends with its answer"),
                }
            }
            Err(_) => {
                // A bug in the server itself: drop the connection (or end
                // the child), keep serving.
                let r = self.tasks[id].take().expect("running");
                self.free_tasks.push(id);
                if matches!(r.owner, Owner::Conn(_) | Owner::Far) {
                    crate::value::page_end(r.request);
                }
                eprintln!("quillo: internal error (a bug in Quillo) while answering a request");
                match r.owner {
                    Owner::Conn(slot) => {
                        self.slots[slot] = Slot::Free;
                        self.free.push(slot);
                        crate::metrics::CONNECTIONS.fetch_sub(1, SeqCst);
                    }
                    Owner::Parent(parent) => self.child_ended(parent),
                    // Its stream ends with what it held of it.
                    Owner::Far => self.far -= 1,
                }
            }
        }
    }

    /// After answering: write, and wait for what comes next.
    fn finish(&mut self, i: usize, mut c: Box<Conn>, fate: Fate) {
        if let Fate::DetachTls(f_tls) = fate {
            let _ = self.poll.registry().deregister(&mut c.stream);
            self.slots[i] = Slot::Free;
            self.free.push(i);
            crate::metrics::CONNECTIONS.fetch_sub(1, SeqCst);
            let before = std::mem::take(&mut c.output);
            let tls = c.tls.take();
            if let Some(stream) = into_std(c.stream) {
                if let Some(tls) = tls {
                    f_tls(stream, tls, before);
                }
            }
            return;
        }
        if let Fate::Detach(f) = fate {
            let _ = self.poll.registry().deregister(&mut c.stream);
            self.slots[i] = Slot::Free;
            self.free.push(i);
            crate::metrics::CONNECTIONS.fetch_sub(1, SeqCst);
            let before = std::mem::take(&mut c.output);
            let tls = c.tls.take();
            if let Some(stream) = into_std(c.stream) {
                if let Some(tls) = tls {
                    crate::h2srv::bridge_detached_tls(stream, tls, f, before);
                } else if stream.set_nonblocking(false).is_ok() {
                    // Earlier answers on this connection go first.
                    f(stream, before);
                }
            }
            return;
        }
        match flush(&mut c) {
            Err(_) => self.close(i, c),
            Ok(false) => self.park(i, c),
            Ok(true) if c.closing && c.pending.is_empty() => self.linger(i, c),
            Ok(true) => {
                if c.writing {
                    c.writing = false;
                    let _ = self.poll.registry().reregister(&mut c.stream, Token(i), Interest::READABLE);
                }
                let again = matches!(self.slots[i], Slot::Busy { again: true });
                // Requests that arrived whole while it was answered, or
                // input left unread when there was no room for it.
                let more = !c.input.is_empty() && c.receiving.is_none() || !c.pending.is_empty() || c.full;
                // Idle from the end of its answer, which `sweep` stamps (Q-942).
                c.answered = true;
                self.slots[i] = Slot::Idle(c);
                if again || more {
                    self.ready.push_back(i);
                }
            }
        }
    }

    /// The answer did not fit in the socket: carry on when it can take more.
    fn park(&mut self, i: usize, mut c: Box<Conn>) {
        if !c.writing {
            c.writing = true;
            let _ = self.poll.registry().reregister(&mut c.stream, Token(i), Interest::READABLE | Interest::WRITABLE);
        }
        let again = matches!(self.slots[i], Slot::Busy { again: true });
        self.slots[i] = Slot::Idle(c);
        if again {
            self.ready.push_back(i);
        }
    }
}

/// Whether a body, past its first `SLOW`, has come slower than `MIN_BODY_RATE` (Q-672).
fn too_slow(c: &Conn, now: Instant) -> bool {
    c.body_from.is_some_and(|(at, from)| {
        let t = now.duration_since(at);
        t > SLOW && c.got - from < MIN_BODY_RATE * t.as_secs()
    })
}

/// Takes the complete requests out of the connection's input.
fn take_requests(c: &mut Conn, max_body: usize, now: Instant) -> Vec<Item> {
    let mut items = Vec::new();
    while !c.input.is_empty() {
        match take_one_with(&mut c.input, &mut c.chunked, &c.peer, max_body, c.tls_mark) {
            Taken::Need { expects_continue, body } => {
                c.receiving.get_or_insert(now);
                if body && c.body_of.is_none() {
                    c.body_of = Some(request_line(&c.input));
                    c.body_from = Some((now, c.got));
                    // Its size set aside of --max-bodies before more of it is read; where it does
                    // not fit, the connection waits (`Loop::serve`, `Loop::sweep`). 100 uploads of
                    // 8 MiB held 1.4 GB under --max-memory 64MB (FEEDBACK110.md, Q-1733; the
                    // user's decision A; branch feedback110).
                    let said = said_length(&c.input);
                    let n = said.map_or(max_body, |n| n.min(max_body));
                    match take_body(n, &c.peer, false) {
                        Some(h) => c.body = h,
                        None => c.waits = n,
                    }
                    // Let in, room for the head and the length it says, at once: the input goes
                    // with a large body (`take_one_with`), and the next one's, grown by doubling,
                    // was copied as it came (FEEDBACK110.md, Q-1733; branch feedback110).
                    if let Some(n) = said.filter(|&n| c.waits == 0 && n > SMALL_BODY && n <= max_body) {
                        if let Some(p) = c.input.windows(4).position(|w| w == b"\r\n\r\n") {
                            c.input.reserve_exact((p + 4 + n).saturating_sub(c.input.len()));
                        }
                    }
                }
                if expects_continue && !c.continued {
                    c.continued = true;
                    // Behind requests read with it, after their answers (`Loop::step`): written at
                    // once, it came before them, and a client took it for the first one's
                    // (FEEDBACK65.md, Q-948; branch feedback65).
                    if items.is_empty() {
                        c.output.extend_from_slice(b"HTTP/1.1 100 Continue\r\n\r\n");
                    } else {
                        c.continue_due = true;
                    }
                }
                break;
            }
            Taken::Item(item @ Item::Bad(..)) => {
                items.push(item);
                break;
            }
            Taken::Item(item) => {
                // A body that came whole with its head, read already: counted, whatever is held.
                // One set aside as it began: given back to its size.
                if let Item::Request { req, .. } = &item {
                    let n = req.body.len();
                    if c.body.bytes() > 0 {
                        c.body.fit(n);
                    } else if n > SMALL_BODY {
                        c.body = take_body(n, &c.peer, true).unwrap_or_else(BodyHeld::none);
                    }
                }
                c.receiving = None;
                c.body_of = None;
                c.body_from = None;
                c.continued = false;
                c.continue_due = false;
                items.push(item);
            }
        }
    }
    items
}

enum Taken {
    Need { expects_continue: bool, body: bool },
    Item(Item),
}

/// The `Content-Length` the head at the start of `input` says, if it says one.
fn said_length(input: &[u8]) -> Option<usize> {
    let head = &input[..input.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(input.len())];
    head.split(|&b| b == b'\n').skip(1).find_map(|l| {
        let l = std::str::from_utf8(l).ok()?;
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
    })
}

/// A request's first line as the log writes it: at most 200 bytes, a launch token masked.
fn request_line(input: &[u8]) -> String {
    let line = input.split(|b| *b == b'\r').next().unwrap_or(&[]);
    let line = String::from_utf8_lossy(&line[..line.len().min(200)]).into_owned();
    match line.split_once(' ') {
        Some((method, rest)) => {
            let (target, version) = rest.split_once(' ').unwrap_or((rest, ""));
            let sep = if version.is_empty() { "" } else { " " };
            format!("{} {}{}{}", method, crate::server::log_url(target), sep, version)
        }
        None => line,
    }
}

/// What the client is told of a body over `--max-body`, as before; its size and the limit are the
/// log's only (`body_over_said`) (FEEDBACK108.md, Q-1685, and its review; branch feedback107-109).
pub(crate) const BODY_TOO_LARGE: &str = "request body too large";
pub(crate) const DECOMPRESSED_TOO_LARGE: &str = "request body too large (once decompressed)";

/// What the log says of a body over `--max-body` (`why`, one of the two above), read again from
/// the request's head in `input` where it was refused: "a body of 5000 bytes, over --max-body,
/// 1KB", or sent in chunks, or once decompressed. Made only for a refusal, never for a request
/// taken (Q-1685's review).
#[cold]
#[inline(never)]
fn body_over_said(why: &str, input: &[u8], max_body: usize) -> Option<Box<str>> {
    if why == DECOMPRESSED_TOO_LARGE {
        return Some(body_over(None, max_body, " once decompressed").into());
    }
    if why != BODY_TOO_LARGE {
        return None;
    }
    let head = &input[..input.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(input.len())];
    let length = head.split(|&b| b == b'\n').skip(1).find_map(|l| {
        let l = std::str::from_utf8(l).ok()?;
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
    });
    Some(match length {
        Some(n) => body_over(Some(n), max_body, ""),
        None => body_over(None, max_body, " sent in chunks"),
    }.into())
}

/// A body over `--max-body` on HTTP/2 or HTTP/3: logged as HTTP/1.1's is, `POST /up HTTP/2.0 -> 413
/// (a body over --max-body, 1KB)` (FEEDBACK108.md, Q-1685; branch feedback107-109).
#[cold]
pub(crate) fn log_refused_stream(method: &str, url: &str, proto: &str, status: u16, why: &str) {
    log_refused(&format!("{} {} {}", method, crate::server::log_url(url), proto), status, why);
}

/// Logs a request refused before it reached the program.
fn log_refused(line: &str, status: u16, why: &str) {
    // As it came, but for what would reach a terminal; an object where the log is
    // objects (FEEDBACK31.md, Q-378; branch feedback27-35-fixes).
    if crate::metrics::LOG.load(SeqCst) == crate::metrics::JSON {
        log(format!("{}\n", serde_json::json!({ "time": iso_now(), "status": status, "error": why, "line": line })));
    } else {
        log(format!("{} -> {} ({})\n", log_safe(line), status, why));
    }
}

/// The next request in `input`, taken out of it; or what is still needed,
/// with what is decoded so far of a chunked body kept in `chunked`; or why
/// the input is refused (then it is all dropped).
#[cfg_attr(not(fuzzing), allow(dead_code))]
fn take_one(input: &mut Vec<u8>, chunked: &mut Option<Dechunk>, peer: &str, max_body: usize) -> Taken {
    take_one_with(input, chunked, peer, max_body, None)
}

fn take_one_with(input: &mut Vec<u8>, chunked: &mut Option<Dechunk>, peer: &str, max_body: usize, tls: Option<&'static str>) -> Taken {
    match parse(input, peer, max_body, chunked, tls) {
        Parsed::Need { expects_continue, body } => {
            // A chunked body's bytes already decoded are not kept twice,
            // nor read again.
            if let Some(d) = chunked {
                input.drain(d.head..d.head + d.used);
                d.used = 0;
            }
            Taken::Need { expects_continue, body }
        }
        Parsed::Bad(status, why) => {
            let line = request_line(input);
            let detail = if status == 413 { body_over_said(why, input, max_body) } else { None };
            input.clear();
            *chunked = None;
            Taken::Item(Item::Bad(status, why, line, detail))
        }
        Parsed::Done { mut req, len, keep_alive, http10, body_at } => {
            *chunked = None;
            match body_at {
                // The body ends the input: the input itself, its head taken off the front, so the
                // body is in memory once and the room goes with the request.
                Some(at) if len == input.len() => {
                    input.drain(..at);
                    req.body = std::mem::take(input);
                }
                Some(at) => {
                    req.body = input[at..len].to_vec();
                    input.drain(..len);
                }
                None => {
                    input.drain(..len);
                }
            }
            Taken::Item(Item::Request { req, keep_alive, http10 })
        }
    }
}

/// For the fuzz targets (fuzz/): requests framed from bytes as they come.
#[cfg(fuzzing)]
pub mod fuzzing {
    use super::*;

    /// What a connection's input is taken as: each request (its method,
    /// URL, headers, body and whether the connection is kept), then
    /// "bad" if the rest was refused.
    fn framed(pieces: &[&[u8]], max_body: usize) -> Vec<String> {
        let (mut input, mut chunked, mut out) = (Vec::new(), None, Vec::new());
        for piece in pieces {
            input.extend_from_slice(piece);
            while !input.is_empty() {
                match take_one(&mut input, &mut chunked, "fuzz", max_body) {
                    Taken::Need { .. } => break,
                    Taken::Item(Item::Bad(..)) => {
                        out.push("bad".to_string());
                        return out;
                    }
                    Taken::Item(Item::Request { req, keep_alive, .. }) => {
                        out.push(format!("{} {} {:?} {:?} {}", req.method, req.url, req.headers, req.body, keep_alive));
                        // The answer closes a connection not kept.
                        if !keep_alive {
                            return out;
                        }
                    }
                }
            }
        }
        out
    }

    /// Frames `data` as one read, then as reads cut where `cuts` says (each
    /// byte a piece's length): a request must not be taken otherwise for
    /// coming in pieces, or the server and a proxy in front could disagree
    /// on where one request ends.
    pub fn framing(data: &[u8], cuts: &[u8], max_body: usize) {
        let whole = framed(&[data], max_body);
        let mut pieces = Vec::new();
        let mut rest = data;
        for &c in cuts.iter().cycle().take(if cuts.is_empty() { 0 } else { data.len() }) {
            if rest.is_empty() {
                break;
            }
            let (a, b) = rest.split_at((c as usize + 1).min(rest.len()));
            pieces.push(a);
            rest = b;
        }
        pieces.push(rest);
        let cut = framed(&pieces, max_body);
        assert_eq!(whole, cut, "framed otherwise in pieces of {:?}", pieces.iter().map(|p| p.len()).collect::<Vec<_>>());
    }
}

/// In the request's coroutine: answers each item, in order.
fn answer(app: &Arc<App>, worker: &mut Worker, c: &mut Conn, items: Vec<Item>) -> Fate {
    let mut items = items.into_iter();
    while let Some(item) = items.next() {
        if c.output.len() >= OUTPUT_HIGH {
            c.pending = std::iter::once(item).chain(items).collect();
            return Fate::Keep;
        }
        match item {
            Item::Bad(status, why, line, detail) => {
                log_refused(&line, status, detail.as_deref().unwrap_or(why));
                write_response(&mut c.output, &crate::server::plain_response(status, &format!("{}\n", why)), false, true);
                c.closing = true;
                return Fate::Keep;
            }
            Item::Request { req, keep_alive, http10 } => {
                let head = req.method == "HEAD";
                c.http10 = http10;
                let mut sink = ConnSink(c, keep_alive, Duration::ZERO);
                let answer = worker.answer(app, req, Some(&mut sink));
                // An answer given while the server stops closes its connection, and says so: the
                // client kept it, and its next request there was cut off when the drain closed it
                // a moment later, a reset with no answer (the user's graceful stop, 2026-11-09;
                // branch feedback56). One sent after it on the connection is not answered, which
                // `connection: close` tells the client. So does a streamed head that said it
                // (FEEDBACK65.md, Q-942; branch feedback65).
                let keep_alive = sink.1 && !STOPPING.load(SeqCst);
                match answer {
                    Answer::Streamed { close } => {
                        if close || !keep_alive {
                            c.closing = true;
                            return Fate::Keep;
                        }
                    }
                    Answer::Respond(resp) => {
                        let close = !keep_alive || resp.header("connection").map_or(false, |v| v.eq_ignore_ascii_case("close"));
                        write_response(&mut c.output, &resp, head, close);
                        if close {
                            c.closing = true;
                            return Fate::Keep;
                        }
                    }
                    Answer::Head(resp, len) => {
                        write_head(&mut c.output, &resp, len, !keep_alive);
                        if !keep_alive {
                            c.closing = true;
                            return Fate::Keep;
                        }
                    }
                    Answer::Detach(f) => return Fate::Detach(f),
                    Answer::DetachTls { plain, tls } => {
                        if c.tls.is_some() {
                            return Fate::DetachTls(tls);
                        }
                        return Fate::Detach(plain);
                    }
                }
            }
        }
    }
    Fate::Keep
}

/// A streamed answer's way onto the connection (src/stream.rs): what is
/// sent goes out at once; when the client reads slower than that, the
/// request waits (`writable`) until it takes more.
/// With whether the connection is kept after the answer: as the request asked, until a streamed
/// head says otherwise; and how long it has waited for its client in place, holding the instance
/// (`held_write`).
struct ConnSink<'a>(&'a mut Conn, bool, Duration);

impl crate::stream::Sink for ConnSink<'_> {
    fn chunked(&self) -> bool {
        !self.0.http10
    }

    /// The head says `connection: close` when the connection ends with this answer, as a whole
    /// answer's does: the client asked for that, the server is stopping, or the program's own
    /// `connection: close`, which is kept to. A chunked one never said it, though its connection
    /// was closed after it, a client that kept the connection through a stop had its next request
    /// there cut off, and the program's was dropped with the connection kept (FEEDBACK65.md,
    /// Q-942; branch feedback65).
    fn start(&mut self, resp: &HttpResponse, chunked: bool) -> bool {
        let mut head = Vec::new();
        let asked = resp.header("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
        let close = !chunked || !self.1 || asked || STOPPING.load(SeqCst);
        self.1 = !close;
        write_head_as(&mut head, resp, if chunked { None } else { Some(u64::MAX) }, close);
        self.write(&head)
    }

    fn write(&mut self, data: &[u8]) -> bool {
        let c = &mut *self.0;
        c.output.extend_from_slice(data);
        if held() {
            return held_write(c, &mut self.2);
        }
        loop {
            match flush(c) {
                Err(_) => return false,
                Ok(true) => return true,
                Ok(false) => {}
            }
            if !writable(c) {
                return false;
            }
        }
    }
}

/// What a stream sent inside a SQLite transaction (`held`) may keep waiting for its client: the
/// instance's lock is held then, so the socket is not waited on as a stream's is elsewhere, for up
/// to `SLOW`, while every other request of the instance waited; a few clients that read nothing
/// kept it stopped (FEEDBACK75.md, Q-1067; branch feedback75). No more than one value may take
/// (`--max-memory`).
pub(crate) const HELD_OUTPUT: usize = 4 << 20;

/// How long, in all, a streamed answer inside a SQLite transaction waits in place, past
/// `HELD_OUTPUT`, for its client to read, before its `send` fails as a client gone's, which ends
/// the transaction: it rolls back. In all, not for each `send`: a client that read a row a second
/// would have kept the instance as long as it liked.
pub(crate) const HELD_WAIT: Duration = Duration::from_secs(1);

/// `ConnSink::write` while a SQLite transaction holds the instance: what the socket does not take
/// now waits on the connection, as a whole answer's does, up to `HELD_OUTPUT`; past it, the socket
/// is waited on in place, for what is left of the answer's `HELD_WAIT` (`waited` so far). A client
/// that has not read enough by then is gone, its connection's output dropped.
fn held_write(c: &mut Conn, waited: &mut Duration) -> bool {
    let most = (HELD_OUTPUT as u64).min(value_most()) as usize;
    loop {
        match flush(c) {
            Err(_) => break,
            Ok(true) => return true,
            Ok(false) if c.output.len() <= most => return true,
            Ok(false) => {}
        }
        let left = HELD_WAIT.saturating_sub(*waited);
        if left.is_zero() {
            break;
        }
        let t = Instant::now();
        let ready = writable_within(&c.stream, left);
        *waited += t.elapsed();
        if !ready {
            break;
        }
    }
    c.output = Vec::new();
    c.closing = true;
    false
}

/// Whether the socket takes more within `wait`, waited on here (a request that holds the instance).
fn writable_within(s: &TcpStream, wait: Duration) -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut p = libc::pollfd { fd: s.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
        // SAFETY: one pollfd, of a socket this request holds open.
        unsafe { libc::poll(&mut p, 1, wait.as_millis().clamp(1, i32::MAX as u128) as libc::c_int) > 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = s;
        std::thread::sleep(wait.min(Duration::from_millis(5)));
        true
    }
}

/// Waits until the socket takes more (for up to `SLOW`); false if it does not. On the async
/// runtime, holding no thread: each such client held one of `--workers`', for as long as it read
/// slowly, and with 64 of them every request that waits for something else (`http.*`, MySQL, a
/// transaction) waited for a slow client to read (FEEDBACK146.md, Q-2315; branch slow-streams).
fn writable(c: &Conn) -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let fd = c.stream.as_raw_fd();
        let wait = async move {
            // SAFETY: the same open socket for as long as `s` lives: the paused request holds the
            // connection, and carries on only once this has ended and `s` is gone.
            let s = unsafe { tokio::io::unix::AsyncFd::register_with_interest(fd, tokio::io::Interest::WRITABLE) }.ok()?;
            let ready = tokio::time::timeout(SLOW, s.writable()).await;
            Some(matches!(ready, Ok(Ok(_))))
        };
        // Where the runtime cannot watch the socket, a pool thread does.
        let s = &c.stream;
        await_elsewhere(Box::pin(wait)).and_then(|r| r.ok().flatten()).unwrap_or_else(|| wait_elsewhere(|| writable_within(s, SLOW)).unwrap_or_else(|f| f()))
    }
    // Looked at again every 5 ms, each time on a pool thread and not on the loop, which every
    // other request waited for; and no longer for ever (Q-2315).
    #[cfg(not(unix))]
    {
        let look = || std::thread::sleep(Duration::from_millis(5));
        wait_elsewhere(look).unwrap_or_else(|f| f());
        c.stalled.is_none_or(|since| since.elapsed() < SLOW)
    }
}

/// Reads decrypted bytes from `Conn`, driving `rustls::ServerConnection` directly in-process when active.
fn read_conn(c: &mut Conn, buf: &mut [u8]) -> std::io::Result<usize> {
    let Some(ref mut tls) = c.tls else {
        return c.stream.read(buf);
    };
    loop {
        match tls.reader().read(buf) {
            Ok(n) if n > 0 => return Ok(n),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
        match tls.read_tls(&mut c.stream) {
            Ok(0) => return Ok(0),
            Ok(_) => {
                let state = tls.process_new_packets().map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;
                if state.tls_bytes_to_write() > 0 {
                    while tls.wants_write() {
                        match tls.write_tls(&mut c.stream) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                }
                match tls.reader().read(buf) {
                    Ok(n) if n > 0 => return Ok(n),
                    Ok(_) | Err(_) if state.peer_has_closed() => return Ok(0),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => continue,
                    Ok(_) => continue,
                    Err(e) => return Err(e),
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Err(ErrorKind::WouldBlock.into()),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Writes as much of `output` as the socket (and TLS session, if any) takes; `true` when all of it.
fn flush(c: &mut Conn) -> std::io::Result<bool> {
    if let Some(ref mut tls) = c.tls {
        let mut done = 0;
        let mut drained_any = false;
        loop {
            while done < c.output.len() {
                match tls.writer().write(&c.output[done..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        done += n;
                        drained_any = true;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
            let mut blocked = false;
            while tls.wants_write() {
                match tls.write_tls(&mut c.stream) {
                    Ok(0) => {
                        c.output.drain(..done);
                        return Err(ErrorKind::WriteZero.into());
                    }
                    Ok(_) => drained_any = true,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        blocked = true;
                        break;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => {
                        c.output.drain(..done);
                        return Err(e);
                    }
                }
            }
            if blocked || done >= c.output.len() {
                break;
            }
        }
        c.output.drain(..done);
        let empty = c.output.is_empty() && !tls.wants_write();
        c.stalled = match c.stalled {
            _ if empty => None,
            Some(since) if !drained_any => Some(since),
            _ => Some(Instant::now()),
        };
        return Ok(empty);
    }
    let mut done = 0;
    while done < c.output.len() {
        match c.stream.write(&c.output[done..]) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => done += n,
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    c.output.drain(..done);
    // When the client last took some of what waits (see `sweep`).
    c.stalled = match c.stalled {
        _ if c.output.is_empty() => None,
        Some(since) if done == 0 => Some(since),
        _ => Some(Instant::now()),
    };
    Ok(c.output.is_empty())
}

fn ip_of(a: &SocketAddr) -> String {
    a.ip().to_string()
}

/// `--max-connections`: most connections open at once; past it one more is closed as it
/// comes, rather than `accept` failing for everyone once descriptors run out (FEEDBACK51.md,
/// Q-672; branch feedback51-fixes). 0 until the server starts, which sets what its descriptors
/// allow, less some for files and databases.
pub static MAX_CONNECTIONS: AtomicUsize = AtomicUsize::new(0);

/// `--connections-per-client`: most one client holds open, an address or an IPv6 /64. This
/// machine and the proxies `--trust-proxy` names, which bring many clients, are not held to it.
pub static CONNECTIONS_PER_CLIENT: AtomicUsize = AtomicUsize::new(512);

/// Connections open, by client, of those held to `CONNECTIONS_PER_CLIENT`.
static PER_CLIENT: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

/// A connection's place among its client's, given back when it is dropped.
struct Place(Option<String>);

impl Drop for Place {
    fn drop(&mut self) {
        let Some(k) = &self.0 else { return };
        let mut all = PER_CLIENT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // A place given is counted (see `place_for`): one fewer, and none is no entry.
        let m = all.get_or_insert_with(HashMap::new);
        match m.get(k).copied().unwrap_or(1) {
            1 => m.remove(k),
            n => m.insert(k.clone(), n - 1),
        };
    }
}

/// The policy file `MAX_CONNECTIONS` and `CONNECTIONS_PER_CLIENT` came from, when its ceiling, not
/// the option, is the one in force: a connection closed under a policy's limit was said to be
/// "the most --max-connections allows", which the program was not given (FEEDBACK82.md, Q-1280,
/// found by the coverage tests; branch feedback82-85).
static MAX_CONNECTIONS_FROM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static PER_CLIENT_FROM: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The connection limit is the policy `file`'s: `per_client` for `connections_per_client`, else
/// `max_connections`.
pub fn connections_limited_by(per_client: bool, file: &std::path::Path) {
    let from = if per_client { &PER_CLIENT_FROM } else { &MAX_CONNECTIONS_FROM };
    let _ = from.set(file.display().to_string());
}

/// "the most `option` allows", or the policy's file that set the limit, as `over_compute` says it.
fn most_allowed(option: &str, key: &str, from: &std::sync::OnceLock<String>) -> String {
    match from.get() {
        Some(f) => format!("the most the policy {} allows (run.{})", f, key),
        None => format!("the most {} allows", option),
    }
}

/// A connection held to the limits outside a loop's slots: an HTTP/2 one (h2c, or h2 over TLS) or
/// a TLS handshake in progress, counted in `metrics::CONNECTIONS` with its client's place, both
/// given back when it is dropped. h2c gave its place back as its preface was read, h2 over TLS
/// and the handshakes never took one: any number of HTTP/2 connections and silent TLS ones were
/// let in under `--max-connections 4` (FEEDBACK110.md, Q-1730 and Q-1731; branch feedback110).
pub(crate) struct Held(Option<Place>);

impl Drop for Held {
    fn drop(&mut self) {
        crate::metrics::CONNECTIONS.fetch_sub(1, SeqCst);
    }
}

impl Held {
    /// Its place, for a loop's connection, which counts itself (`adopt`, `close`).
    fn into_place(mut self) -> Place {
        self.0.take().unwrap_or(Place(None))
    }
}

/// A connection from `peer` held to the limits (see `Held`), if they leave a place.
pub(crate) fn hold(peer: &SocketAddr) -> Option<Held> {
    let place = place_for(peer)?;
    crate::metrics::CONNECTIONS.fetch_add(1, SeqCst);
    Some(Held(Some(place)))
}

/// A place for a connection from `peer`, if the limits leave one.
fn place_for(peer: &SocketAddr) -> Option<Place> {
    let most = MAX_CONNECTIONS.load(SeqCst);
    if most > 0 && crate::metrics::CONNECTIONS.load(SeqCst) as usize >= most {
        refused_connection(&format!("{} connections are open, {}", most, most_allowed("--max-connections", "max_connections", &MAX_CONNECTIONS_FROM)));
        return None;
    }
    let ip = match peer.ip() {
        std::net::IpAddr::V6(a) => a.to_ipv4_mapped().map_or(peer.ip(), std::net::IpAddr::V4),
        v4 => v4,
    };
    if ip.is_loopback() || TRUSTED.get().is_some_and(|nets| trusted(ip, nets)) {
        return Some(Place(None));
    }
    let key = crate::statics::client_of(&ip.to_string());
    let mut all = PER_CLIENT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let n = all.get_or_insert_with(HashMap::new).entry(key.clone()).or_insert(0);
    if *n >= CONNECTIONS_PER_CLIENT.load(SeqCst) {
        let n = *n;
        drop(all);
        refused_connection(&format!("{} holds {} connections, {}: behind a proxy, name it with --trust-proxy", key, n, most_allowed("--connections-per-client", "connections_per_client", &PER_CLIENT_FROM)));
        return None;
    }
    *n += 1;
    Some(Place(Some(key)))
}

/// `--max-bodies`: the bytes of request bodies the server holds at once, on every protocol, from
/// when a body begins to arrive until its request ends. Past it a body waits to be read, so an
/// upload slows down rather than fails: one HTTP/2 connection held 326 MB of bodies under
/// `--max-memory 64MB`, an HTTP/3 one 679 MB, and 100 HTTP/1 uploads 1.4 GB (FEEDBACK110.md,
/// Q-1730, Q-1732 and Q-1733; the user's decision A of 2026-12-07; branch feedback110). 0 until
/// the server starts, which sets the default (`default_max_bodies`).
pub static MAX_BODIES: AtomicUsize = AtomicUsize::new(0);

/// Bodies this small are not counted: one at a time per connection, and connections are limited,
/// they are bounded already, and the ordinary request with a body (a form, some JSON) pays nothing.
pub(crate) const SMALL_BODY: usize = 64 << 10;

/// What one client (an address, or an IPv6 /64) may hold of `MAX_BODIES`: one that sends slowly
/// (1 KiB/s is allowed) holds what it has reserved for as long as it takes, and must not hold it
/// all and keep everyone's uploads waiting.
const BODIES_SHARE: usize = 8;

/// Body bytes held now, all told and by client (of those held to `BODIES_SHARE`).
struct Bodies {
    all: usize,
    by_client: Option<HashMap<String, usize>>,
}

static BODIES: Mutex<Bodies> = Mutex::new(Bodies { all: 0, by_client: None });

/// `BODIES.all` as last written, read without the lock: whether a whole body would fit anyway
/// (`bodies_tight`), as an HTTP/1 connection reads.
static BODIES_ALL: AtomicUsize = AtomicUsize::new(0);

/// HTTP/2 and HTTP/3 streams waiting in `wait_body`: none, and a give-back wakes no one.
static BODIES_WAITING: AtomicUsize = AtomicUsize::new(0);

/// Whether `n` more bytes could fail to fit in `MAX_BODIES` now: an HTTP/1 connection then stops
/// reading at a head and a small body, to set its body aside before the rest is read (`serve`).
/// With room, it reads on, as before: stopping cost a request of 256 KiB 0.8%.
fn bodies_tight(n: usize) -> bool {
    let most = MAX_BODIES.load(std::sync::atomic::Ordering::Relaxed);
    most != 0 && BODIES_ALL.load(std::sync::atomic::Ordering::Relaxed).saturating_add(n) > most
}

/// Woken each time body bytes are given back, for the HTTP/2 and HTTP/3 streams that wait; a loop's
/// waiting connections are tried again as it sweeps (`Loop::sweep`).
fn bodies_freed() -> &'static tokio::sync::Notify {
    static FREED: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    FREED.get_or_init(tokio::sync::Notify::new)
}

/// The default `--max-bodies`: a quarter of the machine's memory, at least 256 MB.
pub fn default_max_bodies() -> usize {
    (physical_memory() / 4).max(256 << 20)
}

#[cfg(unix)]
fn physical_memory() -> usize {
    // SAFETY: sysconf reads a system value and has no other effect.
    let (pages, size) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
    if pages > 0 && size > 0 { (pages as usize).saturating_mul(size as usize) } else { 0 }
}

#[cfg(not(unix))]
fn physical_memory() -> usize {
    4 << 30
}

/// The client a connection from `ip` counts for under the limits by client, or None for this
/// machine and the proxies `--trust-proxy` names, which bring many clients.
fn client_held(ip: std::net::IpAddr) -> Option<String> {
    let ip = match ip {
        std::net::IpAddr::V6(a) => a.to_ipv4_mapped().map_or(ip, std::net::IpAddr::V4),
        v4 => v4,
    };
    if ip.is_loopback() || TRUSTED.get().is_some_and(|nets| trusted(ip, nets)) {
        return None;
    }
    Some(crate::statics::client_of(&ip.to_string()))
}

/// The bytes a body holds of `MAX_BODIES`, given back when it is dropped: when its request ends,
/// or when it is refused or cut off. Dropped, never left behind: a body counted for good would
/// keep every upload after it waiting.
pub(crate) struct BodyHeld {
    n: usize,
    client: Option<String>,
}

impl Drop for BodyHeld {
    fn drop(&mut self) {
        self.give_back(self.n);
    }
}

impl BodyHeld {
    /// None held: a body too small to count.
    pub(crate) fn none() -> BodyHeld {
        BodyHeld { n: 0, client: None }
    }

    /// What it holds.
    pub(crate) fn bytes(&self) -> usize {
        self.n
    }

    /// The body ended at `real` bytes, less than it set aside (`--max-body` for one whose length
    /// was not said): the rest is given back.
    pub(crate) fn fit(&mut self, real: usize) {
        if real < self.n {
            self.give_back(self.n - real);
        }
    }

    fn give_back(&mut self, k: usize) {
        if k == 0 {
            return;
        }
        self.n -= k;
        {
            let mut b = BODIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            b.all = b.all.saturating_sub(k);
            BODIES_ALL.store(b.all, std::sync::atomic::Ordering::Relaxed);
            if let (Some(c), Some(m)) = (&self.client, b.by_client.as_mut()) {
                match m.get(c).copied().unwrap_or(0) {
                    held if held <= k => m.remove(c),
                    held => m.insert(c.clone(), held - k),
                };
            }
        }
        if BODIES_WAITING.load(SeqCst) > 0 {
            bodies_freed().notify_waiters();
        }
    }
}

/// `n` bytes of `MAX_BODIES` for a body from `peer` (an address), if they fit: in all, and in the
/// client's share. One that does not fit is let in still when nothing else is held, in all or by
/// its client, or a body larger than the budget, or than a share, would wait for good. `force`:
/// counted whatever is held (a body that arrived whole, read already).
pub(crate) fn take_body(n: usize, peer: &str, force: bool) -> Option<BodyHeld> {
    if n <= SMALL_BODY {
        return Some(BodyHeld::none());
    }
    let most = MAX_BODIES.load(SeqCst);
    let client = peer.parse::<std::net::IpAddr>().ok().and_then(client_held);
    let mut b = BODIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mine = client.as_ref().and_then(|c| b.by_client.as_ref().and_then(|m| m.get(c).copied())).unwrap_or(0);
    let fits = most == 0 || b.all == 0 || b.all.saturating_add(n) <= most;
    let in_share = most == 0 || mine == 0 || mine.saturating_add(n) <= most / BODIES_SHARE;
    if !force && !(fits && in_share) {
        return None;
    }
    b.all = b.all.saturating_add(n);
    BODIES_ALL.store(b.all, std::sync::atomic::Ordering::Relaxed);
    if let Some(c) = &client {
        *b.by_client.get_or_insert_with(HashMap::new).entry(c.clone()).or_insert(0) += n;
    }
    Some(BodyHeld { n, client })
}

/// What a body sets aside of `MAX_BODIES` before it is read: the length its head says
/// (`content-length`, as `hs` has it, lowercase), or `max_body` where it says none; never more
/// than `max_body`, past which it is refused anyway.
pub(crate) fn body_set_aside(hs: &[(String, String)], max_body: usize) -> usize {
    hs.iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .map_or(max_body, |n| n.min(max_body))
}

/// `take_body`, waiting until the bytes fit: an HTTP/2 or HTTP/3 stream, whose data meanwhile stays
/// with the connection, unread, so the client is given no more room to send.
pub(crate) async fn wait_body(n: usize, peer: &str) -> BodyHeld {
    struct Waiting;
    impl Drop for Waiting {
        fn drop(&mut self) {
            BODIES_WAITING.fetch_sub(1, SeqCst);
        }
    }
    // Counted before it looks, so a give-back after the look wakes it.
    BODIES_WAITING.fetch_add(1, SeqCst);
    let _waiting = Waiting;
    loop {
        // Asked to be woken before looking, so a give-back between the look and the wait is seen.
        let freed = bodies_freed().notified();
        tokio::pin!(freed);
        freed.as_mut().enable();
        if let Some(h) = take_body(n, peer, false) {
            return h;
        }
        freed.await;
    }
}

/// Body bytes held now, all told (the tests' and `/_quillo/metrics`' view).
pub fn bodies_held() -> usize {
    BODIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).all
}

/// Said in the log at most once a minute.
fn refused_connection(why: &str) {
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    let mut at = SAID.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if at.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
        *at = Some(Instant::now());
        log(format!("quillo: a connection is closed as it comes: {}\n", why));
    }
}

/// Set on a request that came from a proxy `--trust-proxy` names.
pub const PROXIED: &str = "x-quillo-from-trusted-proxy";

/// `--trust-proxy`: the addresses whose `X-Forwarded-For` is believed. Without it the
/// client is the connection's peer, as anyone can send that header (FEEDBACK24.md,
/// Q-189; branch feedback24-fixes).
static TRUSTED: std::sync::OnceLock<Vec<(std::net::IpAddr, u32)>> = std::sync::OnceLock::new();

/// Whether `--trust-proxy` named any.
pub fn trusts_proxies() -> bool {
    TRUSTED.get().is_some()
}

/// `--client-cert-header NAME` (with `--client-cert-subject` when it holds a subject alone), in
/// lower case: the header a proxy `--trust-proxy` names gives the client certificate it checked
/// in, read into `request.client_cert` by the parser `accept_calls { client_cert }` uses. Named by
/// the operator, as a proxy sets one header and passes any other a visitor sent (FEEDBACK78.md,
/// A.14, the user's decision; branch feedback75).
static CLIENT_CERT_HEADER: std::sync::OnceLock<(String, bool)> = std::sync::OnceLock::new();

/// `--user-header NAME`, in lower case: the header a proxy `--trust-proxy` names gives the user it
/// signed in (Kerberos by SPNEGO: Apache's mod_auth_gssapi, IIS), read into `request.remote_user`
/// (FEEDBACK78.md, A.13, the user's decision; branch feedback75).
static USER_HEADER: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Whether `name` is a header's name (RFC 9110's token), for `--client-cert-header` and
/// `--user-header`.
fn header_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// `--client-cert-header NAME`; false for no header's name.
pub fn client_cert_header(name: &str, subject: bool) -> bool {
    header_name(name) && CLIENT_CERT_HEADER.set((name.to_ascii_lowercase(), subject)).is_ok()
}

/// `--user-header NAME`; false for no header's name.
pub fn user_header(name: &str) -> bool {
    header_name(name) && USER_HEADER.set(name.to_ascii_lowercase()).is_ok()
}

/// The two headers, as named: the certificate's (and whether it is a subject alone), the user's.
pub(crate) fn identity_headers() -> (Option<&'static (String, bool)>, Option<&'static String>) {
    (CLIENT_CERT_HEADER.get(), USER_HEADER.get())
}

/// Under `quillo fcgi` the web server is the proxy: each request's `X-Forwarded-Proto` is the one
/// fcgi.rs writes from the web server's `HTTPS` parameter, a client's own dropped there, and it is
/// believed as a `--trust-proxy` proxy's is. Set once, as `quillo fcgi` starts: no connection of
/// that server comes from anywhere else (its own private socket is the process's own calls)
/// (FEEDBACK70.md, Q-987; branch security).
static WEB_SERVER_SCHEME: AtomicBool = AtomicBool::new(false);

/// `quillo fcgi`, starting: see `WEB_SERVER_SCHEME`. Nothing is said of the header then, the web
/// server having written it.
pub fn scheme_from_web_server() {
    WEB_SERVER_SCHEME.store(true, SeqCst);
    PROTO_SAID.store(true, SeqCst);
}

/// Whether `quillo fcgi` serves, its requests' scheme the web server's.
pub fn web_server_scheme() -> bool {
    WEB_SERVER_SCHEME.load(std::sync::atomic::Ordering::Relaxed)
}

/// Said once a process: a request's `X-Forwarded-Proto` would have counted (a write's `Origin`, a
/// deletion's `Secure`, a push subscription's origin) but came from a peer `--trust-proxy` does not
/// name, as the site behind a proxy it never named would not know otherwise. Looked at where the
/// header is read (`server::scheme_by`), never by the parser, which every request goes through
/// (FEEDBACK70.md, Q-986; branch security).
static PROTO_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the line of `PROTO_SAID` is said, or never to be.
pub(crate) fn proto_said() -> bool {
    PROTO_SAID.load(std::sync::atomic::Ordering::Relaxed)
}

/// Set in a service `--split` started (main.rs's `stop_with_app`): it believes its app's signed
/// word on a request's scheme (`service::scheme_of_word`), from a peer on this machine alone. Any
/// other server ignores the word, so that one a service echoed to a visitor is worth nothing
/// anywhere it could be sent (FEEDBACK70.md, Q-986, recheck; branch security).
static APP_WORD: AtomicBool = AtomicBool::new(false);

/// A service `--split` started: it takes its app's word on the scheme (`APP_WORD`), and says
/// nothing of the visitor's header, which its app sends it and no `--trust-proxy` of its own would
/// name (FEEDBACK70.md, Q-986; branch security).
pub fn started_by_app() {
    APP_WORD.store(true, SeqCst);
    PROTO_SAID.store(true, SeqCst);
}

/// Whether this process believes its app's word on the scheme (see `APP_WORD`).
pub(crate) fn takes_app_word() -> bool {
    APP_WORD.load(std::sync::atomic::Ordering::Relaxed)
}

/// See `PROTO_SAID`. The peer is the request's address, which for a peer no proxy names is the
/// connection's. On a server reached directly it is whoever sent the header first, a visitor as
/// likely as a proxy, so the line says what to do in either case: trusting a visitor would believe
/// its `X-Forwarded-For` and certificate header too (FEEDBACK70.md, Q-986, review; branch security).
#[cold]
#[inline(never)]
pub(crate) fn forwarded_proto_not_believed(peer: &str) {
    if PROTO_SAID.swap(true, SeqCst) {
        return;
    }
    let peer = named_address(peer);
    eprintln!("quillo: a request came with X-Forwarded-Proto from {}, which --trust-proxy does not name: if that address is your proxy, --trust-proxy {}; if not, a visitor sent it and it is ignored", peer, peer);
}

/// An address for the log, as `--trust-proxy` takes it: an IPv4 address in IPv6's clothes (a
/// listener on `::`) as IPv4; anything that is no address, only what an address is made of.
pub(crate) fn named_address(peer: &str) -> String {
    match peer.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(a)) => a.to_ipv4_mapped().map_or(a.to_string(), |v4| v4.to_string()),
        Ok(a) => a.to_string(),
        Err(_) => peer.chars().filter(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':')).take(45).collect(),
    }
}

/// Takes `10.0.0.0/8,127.0.0.1`; false if a part of it is neither.
pub fn trust_proxies(list: &str) -> bool {
    crate::policy::nets(list).is_some_and(trust_nets)
}

/// The networks `--trust-proxy` named, held to a policy's `[run] trust_proxy` first, or that
/// policy's own (FEEDBACK82.md, Q-1280; branch feedback82-85); false when none, or set already.
pub fn trust_nets(nets: Vec<(std::net::IpAddr, u32)>) -> bool {
    !nets.is_empty() && TRUSTED.set(nets).is_ok()
}

fn trusted(ip: std::net::IpAddr, nets: &[(std::net::IpAddr, u32)]) -> bool {
    // [::1] is the proxy that `--trust-proxy 127.0.0.1` names when it dials `localhost` and
    // reaches the server's [::1] (`loopback_twin`): a proxy that tries both, as nginx does, had
    // half its visitors taken for one, its X-Forwarded-For unread (FEEDBACK112.md, Q-1771, found
    // in review; branch feedback112). No other process is let in: any on this machine could
    // dial 127.0.0.1 too.
    if ip == std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST) && in_nets(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), nets) {
        return true;
    }
    let ip = match ip {
        std::net::IpAddr::V6(a) => a.to_ipv4_mapped().map_or(ip, std::net::IpAddr::V4),
        v4 => v4,
    };
    in_nets(ip, nets)
}

fn in_nets(ip: std::net::IpAddr, nets: &[(std::net::IpAddr, u32)]) -> bool {
    nets.iter().any(|(net, bits)| match (ip, net) {
        (std::net::IpAddr::V4(a), std::net::IpAddr::V4(n)) => u32::from(a).checked_shr(32 - bits).unwrap_or(0) == u32::from(*n).checked_shr(32 - bits).unwrap_or(0),
        (std::net::IpAddr::V6(a), std::net::IpAddr::V6(n)) => u128::from(a).checked_shr(128 - bits).unwrap_or(0) == u128::from(*n).checked_shr(128 - bits).unwrap_or(0),
        _ => false,
    })
}

/// Who sent a request: the nearest address in `X-Forwarded-For` that is not one of
/// the proxies, as those to its left are whatever the client wrote.
pub(crate) fn client_of(peer: &str, headers: &[(String, String)]) -> String {
    let Some(nets) = TRUSTED.get() else { return peer.to_string() };
    if !peer.parse().is_ok_and(|ip| trusted(ip, nets)) {
        return peer.to_string();
    }
    let mut client = peer.to_string();
    for (_, v) in headers.iter().rev().filter(|(k, _)| k.eq_ignore_ascii_case("x-forwarded-for")) {
        for hop in v.rsplit(',').map(str::trim) {
            let Ok(ip) = hop.parse::<std::net::IpAddr>() else { return client };
            client = ip.to_string();
            if !trusted(ip, nets) {
                return client;
            }
        }
    }
    client
}

/// In a service its app started: the visitor a request from the app is for, by the app's signed
/// word (`service::CLIENT_WORD`), from a peer on this machine, where every visitor was the app's
/// 127.0.0.1, so that `request.ip`, a "this machine only" check, the limits by client and the log
/// are the visitor's from the start. The request then carries the mark `server::FROM_APP`, which
/// says its peer was this machine's after all, for the app's word on its scheme
/// (`server::scheme_by`) and its policies (`service::POLICY_WORD`); a client's own word and mark go,
/// and so does a policy word that did not come from the app (FEEDBACK75.md, Q-1064 and its review;
/// branch feedback75). The connections the app holds are not one client's: loopback holds no place
/// of `CONNECTIONS_PER_CLIENT`'s (`place_for`).
/// The app's word on who the visitor is to its proxy (`service::IDENTITY_WORD`) is kept as its
/// policy word is, and the mark made of it (`server::IDENTITY_MARK`) goes from a client's request
/// (FEEDBACK78.md, A.13 and A.14).
fn from_app(peer: &str, hs: &mut Vec<(String, String)>) -> Option<String> {
    use crate::service::{CLIENT_WORD, IDENTITY_WORD, POLICY_WORD};
    let words = |k: &str| k.eq_ignore_ascii_case(POLICY_WORD) || k.eq_ignore_ascii_case(IDENTITY_WORD);
    let named = |k: &str| k.eq_ignore_ascii_case(CLIENT_WORD) || k.eq_ignore_ascii_case(crate::server::FROM_APP) || k.eq_ignore_ascii_case(crate::server::IDENTITY_MARK) || words(k);
    if !hs.iter().any(|(k, _)| named(k)) {
        return None;
    }
    let local = match peer.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(a)) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
        Ok(a) => a.is_loopback(),
        Err(_) => false,
    };
    let visitor = if local { hs.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(CLIENT_WORD)).and_then(|(_, v)| crate::service::client_of_word(v)) } else { None };
    hs.retain(|(k, _)| !named(k) || (visitor.is_some() && words(k)));
    let visitor = visitor?;
    hs.push((crate::server::FROM_APP.into(), "1".into()));
    Some(visitor.to_string())
}

#[cfg(unix)]
fn into_std(s: TcpStream) -> Option<std::net::TcpStream> {
    use std::os::fd::{FromRawFd, IntoRawFd};
    // SAFETY: the descriptor comes from a stream that gives it up.
    Some(unsafe { std::net::TcpStream::from_raw_fd(s.into_raw_fd()) })
}

#[cfg(windows)]
fn into_std(s: TcpStream) -> Option<std::net::TcpStream> {
    use std::os::windows::io::{FromRawSocket, IntoRawSocket};
    // SAFETY: the socket comes from a stream that gives it up.
    Some(unsafe { std::net::TcpStream::from_raw_socket(s.into_raw_socket()) })
}

// ---- requests ------------------------------------------------------------

enum Parsed {
    /// More is needed; `body` when the head is read.
    Need { expects_continue: bool, body: bool },
    Bad(u16, &'static str),
    /// `body_at`: where in the input its body starts, when it is left there for the caller to
    /// take out (`req.body` empty till then).
    Done { req: HttpRequest, len: usize, keep_alive: bool, http10: bool, body_at: Option<usize> },
}

/// `chunked_so_far` is what is decoded of a chunked body arriving in `buf`
/// (made here when it starts).
fn parse(buf: &[u8], peer: &str, max_body: usize, chunked_so_far: &mut Option<Dechunk>, tls: Option<&'static str>) -> Parsed {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut r = httparse::Request::new(&mut headers);
    let head = match r.parse(buf) {
        Ok(httparse::Status::Complete(n)) => n,
        Ok(httparse::Status::Partial) if buf.len() > MAX_HEAD => return too_large(buf),
        Ok(httparse::Status::Partial) => return Parsed::Need { expects_continue: false, body: false },
        Err(httparse::Error::TooManyHeaders) => return Parsed::Bad(431, "too many request headers"),
        Err(_) => return Parsed::Bad(400, "bad request"),
    };
    if head > MAX_HEAD {
        return too_large(buf);
    }
    let version = r.version.unwrap_or(1);
    let mut hs: Vec<(String, String)> = Vec::with_capacity(r.headers.len());
    let mut length: Option<usize> = None;
    let mut codings: Vec<String> = Vec::new();
    let mut te_named = false;
    let mut connection = String::new();
    let mut expects_continue = false;
    for h in r.headers.iter() {
        let value = String::from_utf8_lossy(h.value).into_owned();
        if h.name.eq_ignore_ascii_case("content-length") {
            // Digits only: a proxy in front may read `+5` or `5 5` otherwise
            // than this server does, and then the two disagree on where the
            // next request starts.
            let digits = value.trim_matches([' ', '\t']);
            match digits.parse::<usize>() {
                Ok(n) if digits.bytes().all(|b| b.is_ascii_digit()) && length.map_or(true, |m| m == n) => length = Some(n),
                _ => return Parsed::Bad(400, "bad content-length"),
            }
        } else if h.name.eq_ignore_ascii_case("transfer-encoding") {
            te_named = true;
            codings.extend(value.to_ascii_lowercase().split(',').map(|t| t.trim_matches([' ', '\t']).to_string()).filter(|t| !t.is_empty()));
        } else if h.name.eq_ignore_ascii_case("connection") {
            connection = value.to_ascii_lowercase();
        } else if h.name.eq_ignore_ascii_case("upgrade") && version == 0 {
            // HTTP/1.0 has no upgrade: ignored, as RFC 9110 §7.8 says (FEEDBACK36.md, Q-445;
            // branch feedback36-39).
            continue;
        } else if h.name.eq_ignore_ascii_case("expect") && value.eq_ignore_ascii_case("100-continue") {
            // HTTP/1.0 has no interim answers: a 1.0 client takes a `100` for the answer, so
            // the expectation is ignored, as RFC 9110 §10.1.1 says (FEEDBACK36.md, Q-434;
            // branch feedback36-39).
            expects_continue = version >= 1;
        } else if h.name.eq_ignore_ascii_case("expect") && version >= 1 {
            // An expectation this server cannot meet (FEEDBACK36.md, Q-446).
            return Parsed::Bad(417, "unknown expectation (only 100-continue is taken)");
        }
        hs.push((h.name.to_string(), value));
    }
    // A body is framed one way only, and only the way both ends of a proxy
    // read alike: `chunked` (last, and alone, since nothing else is decoded)
    // over HTTP/1.1, or a length.
    // A `Transfer-Encoding` that names nothing (`,`, empty) is no framing a proxy and this
    // server read alike: it was read by its length (FEEDBACK51.md, Q-654; branch
    // feedback51-fixes).
    if te_named && codings.is_empty() {
        return Parsed::Bad(400, "transfer-encoding names no coding");
    }
    let chunked = !codings.is_empty();
    if chunked {
        if version == 0 {
            return Parsed::Bad(400, "transfer-encoding is not HTTP/1.0");
        }
        if length.is_some() {
            return Parsed::Bad(400, "both content-length and transfer-encoding");
        }
        if codings.last().map(String::as_str) != Some("chunked") {
            return Parsed::Bad(400, "transfer-encoding does not end with chunked");
        }
        if codings.len() > 1 {
            return Parsed::Bad(501, "unsupported transfer-encoding");
        }
    }
    let keep_alive = match version {
        0 => connection.contains("keep-alive"),
        _ => !connection.contains("close"),
    };
    let mut body_at = None;
    let (body, len) = if chunked {
        let d = chunked_so_far.get_or_insert_with(|| Dechunk::new(head));
        if d.head != head {
            *d = Dechunk::new(head);
        }
        match dechunk(d, &buf[head..], max_body) {
            Chunked::Need => return Parsed::Need { expects_continue, body: true },
            Chunked::TooLarge => return Parsed::Bad(413, BODY_TOO_LARGE),
            Chunked::Bad => return Parsed::Bad(400, "bad chunked body"),
            Chunked::Done(body, used) => (body, head + used),
        }
    } else {
        let n = length.unwrap_or(0);
        if n > max_body {
            return Parsed::Bad(413, BODY_TOO_LARGE);
        }
        if buf.len() < head + n {
            return Parsed::Need { expects_continue, body: true };
        }
        // A large body not coded, with more than half of --max-bodies held, is left where it is
        // for `take_one_with` to take out of the input: copied out here, it was in memory twice
        // while its request ran, and the input's room stayed with the connection, counted nowhere
        // in --max-bodies: 100 uploads of 8 MiB under --max-bodies 128MB held 400 MB
        // (FEEDBACK110.md, Q-1733; branch feedback110). Below half, copied, as before: the input
        // taken each time, a connection sending one after another wrote each into new pages and
        // 2 MiB bodies were 8% slower.
        if n > SMALL_BODY && bodies_tight(MAX_BODIES.load(std::sync::atomic::Ordering::Relaxed) / 2) && !hs.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-encoding")) {
            body_at = Some(head);
            (Vec::new(), head + n)
        } else {
            (buf[head..head + n].to_vec(), head + n)
        }
    };
    // One `Host`, a host and a port, as RFC 9112 §3.2 asks: with two, a proxy routing by the first
    // and this server answering for the last disagree about whose site it is. A request in the
    // absolute form names its host in its target (§3.2.2). Methods are case-sensitive: `get` is
    // none this server has (FEEDBACK31.md, Q-393; branch feedback27-35-fixes).
    let method = r.method.unwrap_or("GET");
    if !method.bytes().all(|b| b.is_ascii_uppercase() || b == b'-' || b == b'_') {
        return Parsed::Bad(501, "unknown method (methods are written in capitals)");
    }
    let mut url = r.path.unwrap_or("/").to_string();
    let absolute = ["http://", "https://"].iter().find_map(|s| url.get(..s.len()).filter(|p| p.eq_ignore_ascii_case(s)).map(|p| p.len()));
    if let Some(n) = absolute {
        let rest = url[n..].to_string();
        let (authority, path) = match rest.find(['/', '?']) {
            Some(i) => (rest[..i].to_string(), rest[i..].to_string()),
            None => (rest.clone(), "/".to_string()),
        };
        hs.retain(|(k, _)| !k.eq_ignore_ascii_case("host"));
        hs.push(("host".into(), authority));
        url = if path.starts_with('?') { format!("/{}", path) } else { path };
    }
    let hosts: Vec<&str> = hs.iter().filter(|(k, _)| k.eq_ignore_ascii_case("host")).map(|(_, v)| v.as_str()).collect();
    if hosts.len() > 1 {
        return Parsed::Bad(400, "more than one host header");
    }
    if hosts.is_empty() && version == 1 {
        return Parsed::Bad(400, "no host header");
    }
    if let Some(h) = hosts.first() {
        let ok = !h.is_empty() && h.len() <= 255 && h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]%~!$&'()*+,;=".contains(&b));
        if !ok {
            return Parsed::Bad(400, "bad host header");
        }
    }
    // A body sent compressed is read as it was before: gzip decoded (with the same limit on what
    // it decodes to, so that a small body cannot grow without end), any other coding refused, as
    // RFC 9110 §8.4 asks, where the route ran on the compressed bytes (FEEDBACK36.md, Q-438;
    // branch feedback36-39).
    let body = match decode_gzip_body(&mut hs, body, max_body) {
        Ok(b) => b,
        Err((status, msg)) => return Parsed::Bad(status, msg),
    };
    let proto = if version == 0 { "HTTP/1.0" } else { "HTTP/1.1" };
    let req = finish_request(method.to_string(), url, hs, body, peer, proto, tls);
    Parsed::Done {
        req,
        len,
        keep_alive,
        http10: version == 0,
        body_at,
    }
}

/// Decodes a `content-encoding: gzip` / `x-gzip` request body up to `max_body` and `GZIP_RATIO`.
pub(crate) fn decode_gzip_body(hs: &mut Vec<(String, String)>, mut body: Vec<u8>, max_body: usize) -> Result<Vec<u8>, (u16, &'static str)> {
    if let Some(i) = hs.iter().position(|(k, _)| k.eq_ignore_ascii_case("content-encoding")) {
        let coding = hs[i].1.trim().to_ascii_lowercase();
        match coding.as_str() {
            "identity" | "" => {}
            "gzip" | "x-gzip" => {
                use std::io::Read;
                // No more than `GZIP_RATIO` times what was sent, and 64 KB: decoded only to
                // `--max-body`, 10 KB on the wire carried 10 MB to the route, the JSON reader and
                // every other limit after it, which saw only the decoded size, so each cost a byte
                // there took a thousandth of a byte to send (FEEDBACK75.md, Q-1090; branch
                // feedback75). Real uploads compress 3 to 20 times.
                let most = max_body.min(body.len().saturating_mul(GZIP_RATIO).saturating_add(64 << 10));
                let mut out = Vec::new();
                let read = flate2::read::MultiGzDecoder::new(&body[..]).take(most as u64 + 1).read_to_end(&mut out);
                match read {
                    Err(_) => return Err((400, "the body is not gzip, as its content-encoding says")),
                    // Over the limit as it was set (FEEDBACK108.md, Q-1685; branch feedback107-109).
                    Ok(_) if out.len() > max_body => return Err((413, DECOMPRESSED_TOO_LARGE)),
                    Ok(_) if out.len() > most => return Err((413, "request body too large for what was sent (once decompressed, more than 100 times its size)")),
                    Ok(_) => body = out,
                }
            }
            _ => return Err((415, "a body in a coding this server cannot read (it takes gzip)")),
        }
        hs.remove(i);
        let n = body.len().to_string();
        match hs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("content-length")) {
            Some((_, v)) => *v = n,
            None => hs.push(("content-length".into(), n)),
        }
    }
    Ok(body)
}

/// Applies trusted-proxy/app-word attribution and records internal protocol/scheme marks.
pub(crate) fn finish_request(
    method: String,
    url: String,
    mut hs: Vec<(String, String)>,
    body: Vec<u8>,
    peer: &str,
    proto: &'static str,
    tls: Option<&'static str>,
) -> HttpRequest {
    // Whether it came through a proxy `--trust-proxy` names: what such a proxy says of the client
    // (the certificate it checked) is believed then only. A client's own such header is dropped
    // (FEEDBACK38.md, Q-462; branch feedback36-39).
    let mut proto_out = proto;
    if web_server_scheme() {
        if let Some((_, p)) = hs.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-quillo-fcgi-proto")) {
            proto_out = match p.as_str() {
                "HTTP/1.0" => "HTTP/1.0",
                "HTTP/1.1" => "HTTP/1.1",
                "HTTP/2.0" => "HTTP/2.0",
                "HTTP/3.0" => "HTTP/3.0",
                _ => proto_out,
            };
        }
    }
    hs.retain(|(k, _)| {
        !k.eq_ignore_ascii_case(PROXIED)
            && !k.eq_ignore_ascii_case(crate::server::PROTO_MARK)
            && !k.eq_ignore_ascii_case(crate::server::SCHEME_MARK)
            && !k.eq_ignore_ascii_case("x-quillo-fcgi-proto")
    });
    if TRUSTED.get().is_some_and(|nets| peer.parse().is_ok_and(|ip| trusted(ip, nets))) {
        hs.push((PROXIED.into(), "1".into()));
    }
    let mut remote = client_of(peer, &hs);
    if takes_app_word() {
        if let Some(visitor) = from_app(peer, &mut hs) {
            remote = visitor;
        }
    }
    hs.push((crate::server::PROTO_MARK.into(), proto_out.into()));
    // Last, where `request.tls` looks for it: `https`, and what the handshake settled on
    // where it is known (`server::tls_said`).
    if let Some(mark) = tls {
        hs.push((crate::server::SCHEME_MARK.into(), mark.into()));
    }
    HttpRequest {
        method,
        url,
        headers: hs,
        body,
        remote,
    }
}

/// A head over `MAX_HEAD`: 414 when the request line alone is that long, as RFC 9110 §15.5.15
/// asks, else 431 (FEEDBACK36.md, Q-446; branch feedback36-39).
fn too_large(buf: &[u8]) -> Parsed {
    match buf.windows(2).position(|w| w == b"\r\n") {
        Some(end) if end <= MAX_HEAD => Parsed::Bad(431, "request headers too large"),
        _ => Parsed::Bad(414, "request target too long"),
    }
}

enum Chunked {
    Need,
    TooLarge,
    Bad,
    Done(Vec<u8>, usize),
}

/// Longest chunk-size line.
const MAX_CHUNK_LINE: usize = 1024;
/// Most bytes of chunk extensions and trailers in one body, together.
const MAX_CHUNK_EXTRA: usize = 8 << 10;

/// A chunked body as it arrives: what is decoded so far, and where the
/// decoding is. Kept with the connection between reads, so each byte is
/// looked at once.
struct Dechunk {
    /// Where the body starts in the connection's input (the head's length).
    head: usize,
    /// The body so far.
    body: Vec<u8>,
    /// Bytes after the head already decoded. They are dropped from the
    /// input when it waits for more (see `take_requests`).
    used: usize,
    step: Step,
    /// Bytes of chunk extensions and trailers so far.
    extra: usize,
}

enum Step {
    /// A chunk-size line.
    Size,
    /// The data of a chunk: this many bytes still to come.
    Data(usize),
    /// The line end after a chunk's data.
    DataEnd,
    /// After the last chunk: trailer lines, then an empty line.
    Trailers,
}

impl Dechunk {
    fn new(head: usize) -> Self {
        Dechunk { head, body: Vec::new(), used: 0, step: Step::Size, extra: 0 }
    }
}

/// Goes on decoding a `transfer-encoding: chunked` body from `buf` (all of
/// the input after the head). Done: the data, and how many bytes of `buf` it
/// took.
fn dechunk(d: &mut Dechunk, buf: &[u8], max_body: usize) -> Chunked {
    loop {
        let Some(rest) = buf.get(d.used..) else { return Chunked::Bad };
        match d.step {
            Step::Size => {
                let Some(eol) = find_crlf(rest) else {
                    return if rest.len() > MAX_CHUNK_LINE { Chunked::Bad } else { Chunked::Need };
                };
                let line = &rest[..eol];
                // No control character in it: a proxy that ends the line at a bare LF (or
                // reads a CR or NUL otherwise) saw one request where this server saw two
                // (FEEDBACK51.md, Q-654; branch feedback51-fixes).
                if line.iter().any(|&b| is_ctl(b)) {
                    return Chunked::Bad;
                }
                let size_text = line.split(|b| *b == b';').next().unwrap_or(&[]);
                d.extra += line.len() - size_text.len();
                if eol > MAX_CHUNK_LINE || d.extra > MAX_CHUNK_EXTRA {
                    return Chunked::Bad;
                }
                // Hex digits only (spaces or tabs only before a `;`), at
                // most 16: a size that fits, however large, and that a proxy
                // in front reads as this server does.
                let size_text = if size_text.len() < line.len() {
                    let end = size_text.iter().rposition(|b| !matches!(b, b' ' | b'\t')).map_or(0, |i| i + 1);
                    &size_text[..end]
                } else {
                    size_text
                };
                if size_text.is_empty() || size_text.len() > 16 || !size_text.iter().all(u8::is_ascii_hexdigit) {
                    return Chunked::Bad;
                }
                let size_text = std::str::from_utf8(size_text).unwrap_or("");
                let Ok(size) = usize::from_str_radix(size_text, 16) else { return Chunked::Bad };
                d.used += eol + 2;
                d.step = if size == 0 {
                    Step::Trailers
                } else if size > max_body.saturating_sub(d.body.len()) {
                    return Chunked::TooLarge;
                } else {
                    Step::Data(size)
                };
            }
            Step::Data(left) => {
                let n = left.min(rest.len());
                d.body.extend_from_slice(&rest[..n]);
                d.used += n;
                if n < left {
                    d.step = Step::Data(left - n);
                    return Chunked::Need;
                }
                d.step = Step::DataEnd;
            }
            Step::DataEnd => match rest.get(..2) {
                None => return Chunked::Need,
                Some(b"\r\n") => {
                    d.used += 2;
                    d.step = Step::Size;
                }
                Some(_) => return Chunked::Bad,
            },
            Step::Trailers => {
                let Some(eol) = find_crlf(rest) else {
                    return if d.extra + rest.len() > MAX_CHUNK_EXTRA { Chunked::Bad } else { Chunked::Need };
                };
                if rest[..eol].iter().any(|&b| is_ctl(b)) {
                    return Chunked::Bad;
                }
                d.used += eol + 2;
                if eol == 0 {
                    return Chunked::Done(std::mem::take(&mut d.body), d.used);
                }
                d.extra += eol + 2;
                if d.extra > MAX_CHUNK_EXTRA {
                    return Chunked::Bad;
                }
            }
        }
    }
}

/// A control character, which a chunk's line or a trailer may not hold (but a tab).
fn is_ctl(b: u8) -> bool {
    b < 0x20 && b != b'\t' || b == 0x7f
}

fn find_crlf(b: &[u8]) -> Option<usize> {
    b.windows(2).position(|w| w == b"\r\n")
}

// ---- answers -------------------------------------------------------------

/// The answer as HTTP/1.1 bytes, appended to `out`. The program's own
/// `content-length`, `transfer-encoding`, `connection` and `date` are
/// replaced by the server's.
pub(crate) fn write_response(out: &mut Vec<u8>, resp: &HttpResponse, head: bool, close: bool) {
    let bodyless = write_head(out, resp, resp.body.len() as u64, close);
    if !head && !bodyless {
        out.extend_from_slice(&resp.body);
    }
}

/// The status line and headers for a body `len` long (written by the
/// caller, if at all); whether the status has no body.
pub(crate) fn write_head(out: &mut Vec<u8>, resp: &HttpResponse, len: u64, close: bool) -> bool {
    write_head_as(out, resp, Some(len), close)
}

/// The head of an answer sent as it is made: in chunks, or, to an HTTP/1.0 client, which
/// cannot read chunks, with no length and the connection closed at its end, as 1.0 frames
/// it (FEEDBACK36.md, Q-434; branch feedback36-39).
pub(crate) fn write_stream_head(out: &mut Vec<u8>, resp: &HttpResponse, chunked: bool) {
    write_head_as(out, resp, if chunked { None } else { Some(u64::MAX) }, !chunked);
}

/// With `len` None, the body is chunked; `u64::MAX`, it is as long as the connection.
fn write_head_as(out: &mut Vec<u8>, resp: &HttpResponse, len: Option<u64>, close: bool) -> bool {
    out.extend_from_slice(b"HTTP/1.1 ");
    push_num(out, resp.status as u64);
    out.push(b' ');
    out.extend_from_slice(reason(resp.status).as_bytes());
    out.extend_from_slice(b"\r\n");
    let mut server = false;
    let mut has_alt_svc = false;
    for (k, v) in &resp.headers {
        let skip = ["content-length", "transfer-encoding", "connection", "keep-alive", "proxy-connection", "te", "date"]
            .iter()
            .any(|h| k.eq_ignore_ascii_case(h))
            || (resp.status != 101 && k.eq_ignore_ascii_case("upgrade"))
            || (resp.status == 204 && k.eq_ignore_ascii_case("content-type"))
            || k.starts_with(crate::server::TRAILER_PREFIX);
        // Nor one the program named `null`, `server: null` taking Quillo's away too (FEEDBACK55.md,
        // Q-710; branch feedback55).
        server |= k.eq_ignore_ascii_case("server");
        has_alt_svc |= k.eq_ignore_ascii_case("alt-svc");
        if skip || v == crate::server::DROPPED {
            continue;
        }
        if !crate::server::valid_header(k, v) {
            log(format!("quillo: header `{}` not sent: its name or value has characters headers cannot have\n", k.escape_debug()));
            continue;
        }
        // Without a call to `memmove` for each (branch speed-fortunes).
        crate::interp::push_short_bytes(out, k.as_bytes());
        out.extend_from_slice(b": ");
        crate::interp::push_short_bytes(out, v.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    let bodyless = resp.status < 200 || resp.status == 204 || resp.status == 304;
    // A 205 "must not generate content" (RFC 9110 §15.3.6): it says so, and its body is not
    // sent (FEEDBACK36.md, Q-446; branch feedback36-39).
    if resp.status == 205 {
        out.extend_from_slice(b"content-length: 0\r\n");
    } else if !bodyless {
        match len {
            Some(u64::MAX) => {}
            Some(len) => {
                out.extend_from_slice(b"content-length: ");
                push_num(out, len);
                out.extend_from_slice(b"\r\n");
            }
            None => out.extend_from_slice(b"transfer-encoding: chunked\r\n"),
        }
    }
    if !server {
        out.extend_from_slice(b"server: Quillo\r\n");
    }
    if !has_alt_svc && crate::server::serving_https() {
        let h3p = crate::h3srv::port();
        if h3p != 0 {
            out.extend_from_slice(b"alt-svc: h3=\":");
            push_num(out, h3p as u64);
            out.extend_from_slice(b"\"; ma=86400\r\n");
        }
    }
    out.extend_from_slice(b"date: ");
    let date = current_date_string();
    crate::interp::push_short_bytes(out, date.as_bytes());
    out.extend_from_slice(b"\r\n");
    if close {
        out.extend_from_slice(b"connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
    bodyless || resp.status == 205
}

thread_local! {
    static DATE: RefCell<(u64, String)> = const { RefCell::new((u64::MAX, String::new())) };
}

pub(crate) fn current_date_string() -> String {
    DATE.with(|d| {
        let mut d = d.borrow_mut();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if d.0 != now {
            *d = (now, http_date(now));
        }
        d.1.clone()
    })
}

fn push_num(out: &mut Vec<u8>, mut n: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[i..]);
}

/// `Thu, 23 Oct 2026 08:44:04 GMT`.
/// The time now as ISO 8601 in UTC, to the millisecond (for `--log json`).
pub(crate) fn iso_now() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = t.as_secs();
    let (year, month, day) = civil((secs / 86400) as i64);
    let (h, m, s) = ((secs % 86400) / 3600, (secs % 3600) / 60, secs % 60);
    format!("{}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", year, month, day, h, m, s, t.subsec_millis())
}

/// Year, month and day of a day counted from 1970-01-01 (Howard Hinnant's
/// algorithm).
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if month <= 2 { 1 } else { 0 }, month, day)
}

pub(crate) fn http_date(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let (h, m, s) = ((secs % 86400) / 3600, (secs % 3600) / 60, secs % 60);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{}, {:02} {} {} {:02}:{:02}:{:02} GMT", weekday, day, months[(month - 1) as usize], year, h, m, s)
}

/// A status's words, as the status line says them; the MCP door says them for a `reply` with no
/// body (FEEDBACK56.md, A.1; branch feedback56).
pub(crate) fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non-Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        207 => "Multi-Status",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        402 => "Payment Required",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        418 => "I'm a teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        507 => "Insufficient Storage",
        508 => "Loop Detected",
        511 => "Network Authentication Required",
        _ => "",
    }
}

// ---- the request log -----------------------------------------------------

static LOG: Mutex<String> = Mutex::new(String::new());

/// Adds a line to the request log, written out in batches (each line a
/// separate write would cost more than many requests).
pub(crate) fn log(line: String) {
    log_fmt(format_args!("{}", line));
}

/// `log`, writing straight into the log without a string of its own.
pub(crate) fn log_fmt(line: std::fmt::Arguments) {
    use std::fmt::Write as _;
    let mut l = lock(&LOG);
    let _ = l.write_fmt(line);
    if l.len() > 32 << 10 {
        let _ = std::io::stderr().write_all(l.as_bytes());
        l.clear();
    }
}

pub(crate) fn flush_log() {
    let mut l = lock(&LOG);
    if !l.is_empty() {
        let _ = std::io::stderr().write_all(l.as_bytes());
        l.clear();
    }
}

#[cfg(test)]
mod tests {
    // Q-986: the address the once-line names, as --trust-proxy takes it: IPv4 and IPv6 as they
    // are, an IPv4 address in IPv6's clothes as IPv4, and what is no address cut to what an
    // address is made of (FEEDBACK70.md, review; branch security).
    #[test]
    fn the_address_named_for_trust_proxy() {
        assert_eq!(super::named_address("203.0.113.9"), "203.0.113.9");
        assert_eq!(super::named_address("2001:db8::1"), "2001:db8::1");
        assert_eq!(super::named_address("::1"), "::1");
        assert_eq!(super::named_address("::ffff:192.168.1.48"), "192.168.1.48");
        assert_eq!(super::named_address("::ffff:7f00:1"), "127.0.0.1");
        assert_eq!(super::named_address("10.0.0.1\u{1b}\n<xyz>"), "10.0.0.1");
        assert_eq!(super::named_address("[::1]"), "::1");
        assert_eq!(super::named_address(""), "");
        assert_eq!(super::named_address(&"1".repeat(100)).len(), 45);
    }

    // Q-1771 (FEEDBACK112.md, review; branch feedback112): a proxy that --trust-proxy names as
    // 127.0.0.1 is trusted from [::1] too, where the server now listens as well; nothing else
    // moves: a named [::1] is still itself, 127.0.0.1 is not [::1]'s, and others stay out.
    #[test]
    fn loopback_six_is_the_named_loopback_proxy() {
        let ip = |a: &str| a.parse::<std::net::IpAddr>().unwrap();
        let nets = |l: &str| crate::policy::nets(l).unwrap();
        assert!(super::trusted(ip("::1"), &nets("127.0.0.1")));
        assert!(super::trusted(ip("::1"), &nets("127.0.0.0/8")));
        assert!(super::trusted(ip("127.0.0.1"), &nets("127.0.0.1")));
        assert!(super::trusted(ip("::1"), &nets("::1")));
        assert!(!super::trusted(ip("127.0.0.1"), &nets("::1")));
        assert!(!super::trusted(ip("::1"), &nets("127.0.0.2")));
        assert!(!super::trusted(ip("::1"), &nets("10.0.0.0/8")));
        assert!(!super::trusted(ip("::2"), &nets("127.0.0.1")));
        assert!(!super::trusted(ip("2001:db8::1"), &nets("127.0.0.1")));
        assert!(super::trusted(ip("::ffff:127.0.0.1"), &nets("127.0.0.1")));
    }

    // Q-672: a client holds so many connections, all clients so many, this machine and the
    // proxies --trust-proxy names no limit of the first.
    #[test]
    fn connections_have_places() {
        use std::sync::atomic::Ordering::SeqCst;
        let at = |a: &str| a.parse::<std::net::SocketAddr>().unwrap();
        let before = super::CONNECTIONS_PER_CLIENT.swap(2, SeqCst);
        let (a, b) = (super::place_for(&at("203.0.113.7:1000")), super::place_for(&at("203.0.113.7:1001")));
        assert!(a.is_some() && b.is_some());
        assert!(super::place_for(&at("203.0.113.7:1002")).is_none());
        // One of an IPv6 /64 is the same client as another of it.
        let v6 = [super::place_for(&at("[2001:db8:1:2::1]:1")), super::place_for(&at("[2001:db8:1:2::9]:1"))];
        assert!(v6.iter().all(Option::is_some) && super::place_for(&at("[2001:db8:1:2::5]:1")).is_none());
        // A place given back is another's.
        drop(a);
        assert!(super::place_for(&at("203.0.113.7:1003")).is_some());
        for _ in 0..5 {
            assert!(super::place_for(&at("127.0.0.1:1")).is_some());
        }
        super::CONNECTIONS_PER_CLIENT.store(before, SeqCst);
        // All of them: past --max-connections, none.
        let most = super::MAX_CONNECTIONS.swap(1, SeqCst);
        crate::metrics::CONNECTIONS.fetch_add(1, SeqCst);
        assert!(super::place_for(&at("127.0.0.1:2")).is_none());
        crate::metrics::CONNECTIONS.fetch_sub(1, SeqCst);
        super::MAX_CONNECTIONS.store(most, SeqCst);
        drop((b, v6));
    }

    /// What a request is, kept with its loop (branch speed-bun, 2026-11-09): read back by the
    /// request itself and by `in_progress`, two of one loop told apart by their numbers, gone when
    /// done, and on a thread with no loop as before.
    #[test]
    fn a_request_in_progress_is_known_by_its_loop() {
        use super::{in_progress, own_running, request_began, request_done, REQUEST};
        let set = |n: usize| REQUEST.with(|c| c.set(n));
        let mine = |w: &str| in_progress().iter().filter(|x| x.as_str() == w).count();
        std::thread::spawn(move || {
            let _w = super::watched();
            set(7);
            request_began("GET", "/one?x=1", "rid-ka-1");
            set(8);
            request_began("POST", "/two", "rid-ka-2");
            assert_eq!(own_running().as_deref(), Some("POST /two (rid rid-ka-2)"));
            set(7);
            assert_eq!(own_running().as_deref(), Some("GET /one?x=1 (rid rid-ka-1)"));
            assert_eq!((mine("GET /one?x=1 (rid rid-ka-1)"), mine("POST /two (rid rid-ka-2)")), (1, 1));
            request_done();
            assert_eq!(own_running(), None);
            assert_eq!((mine("GET /one?x=1 (rid rid-ka-1)"), mine("POST /two (rid rid-ka-2)")), (0, 1));
            // Done again, or for a number never begun: nothing.
            request_done();
            set(9);
            request_done();
            set(8);
            request_done();
            assert_eq!(mine("POST /two (rid rid-ka-2)"), 0);
        })
        .join()
        .unwrap();
        // A thread with no loop.
        std::thread::spawn(move || {
            set(3);
            request_began("GET", "/", "rid-ka-3");
            assert_eq!(own_running().as_deref(), Some("GET / (rid rid-ka-3)"));
            assert_eq!(mine("GET / (rid rid-ka-3)"), 1);
            request_done();
            assert_eq!((own_running(), mine("GET / (rid rid-ka-3)")), (None, 0));
            // Empty parts.
            request_began("", "", "");
            assert_eq!(own_running().as_deref(), Some("  (rid )"));
            request_done();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn dates() {
        assert_eq!(super::http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(super::http_date(1792716244), "Fri, 23 Oct 2026 00:44:04 GMT");
    }

    use super::{dechunk, Chunked, Dechunk};

    fn whole(b: &[u8], max: usize) -> Chunked {
        dechunk(&mut Dechunk::new(0), b, max)
    }

    #[test]
    fn chunked_bodies() {
        let b = b"4\r\nWiki\r\n5;x=1\r\npedia\r\n0\r\nX-T: 1\r\n\r\nNEXT";
        match whole(b, 100) {
            Chunked::Done(body, used) => {
                assert_eq!(body, b"Wikipedia");
                assert_eq!(&b[used..], b"NEXT");
            }
            _ => panic!("not parsed"),
        }
        assert!(matches!(whole(b"4\r\nWi", 100), Chunked::Need));
        assert!(matches!(whole(b"ff\r\n", 10), Chunked::TooLarge));
        assert!(matches!(whole(b"zz\r\n", 100), Chunked::Bad));
        // Sizes that would overflow, or are longer than any size can be.
        assert!(matches!(whole(b"1\r\nA\r\nffffffffffffffff\r\nBB", 100), Chunked::TooLarge));
        assert!(matches!(whole(b"00000000000000001\r\nA\r\n", 100), Chunked::Bad));
        // Sizes as the review sent them: a sign, or spaces around.
        for b in [&b"+5\r\nhello\r\n0\r\n\r\n"[..], b" 5 \r\nhello\r\n0\r\n\r\n", b"5 \r\nhello\r\n0\r\n\r\n", b"0x5\r\nhello\r\n0\r\n\r\n"] {
            assert!(matches!(whole(b, 100), Chunked::Bad), "{}", String::from_utf8_lossy(b));
        }
        assert!(matches!(whole(b"5 ;x=1\r\nhello\r\n0\r\n\r\n", 100), Chunked::Done(..)));
    }

    #[test]
    fn chunked_bodies_arriving_a_byte_at_a_time() {
        let b = b"4\r\nWiki\r\n5;x=1\r\npedia\r\n0\r\nX-T: 1\r\n\r\nNEXT";
        let mut d = Dechunk::new(0);
        for n in 1..=b.len() {
            match dechunk(&mut d, &b[..n], 100) {
                Chunked::Need => {}
                Chunked::Done(body, used) => {
                    assert_eq!(body, b"Wikipedia");
                    assert_eq!(used, b.len() - 4);
                    return;
                }
                _ => panic!("refused at {}", n),
            }
        }
        panic!("never done");
    }

    #[test]
    fn chunk_extensions_and_trailers_are_limited() {
        let mut long = b"1\r\nA\r\n0\r\n".to_vec();
        for _ in 0..100 {
            long.extend_from_slice(format!("X-T: {}\r\n", "y".repeat(200)).as_bytes());
        }
        assert!(matches!(whole(&long, 100), Chunked::Bad));
        let mut ext = Vec::new();
        for _ in 0..100 {
            ext.extend_from_slice(format!("1;{}\r\nA\r\n", "e".repeat(200)).as_bytes());
        }
        assert!(matches!(whole(&ext, 1000), Chunked::Bad));
    }
}
