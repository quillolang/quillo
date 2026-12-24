//! FEEDBACK109.md: the runtime's memory. Q-1700, a spare request stack keeps every page a deep
//! request touched; Q-1701, the native stack a Quillo call takes; Q-1702, a server keeps the heap
//! it has freed after a burst (branch feedback107-109).
//!
//! Memory is compared with the same process's own, before and after, as ratios: never absolute
//! megabytes, as machines differ, nor seconds, as CI is far slower. What a test waits for, it
//! waits for with a deadline. `QUILLO_TEST_BIN` names another quillo to serve with (the branch's
//! parent, to see a test fail there).
#![cfg(unix)]

mod support;

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn quillo() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_quillo")))
}

/// A process's memory in bytes: its footprint on macOS, which counts what the memory compressor
/// holds (its resident size does not, and keeps pages given back with MADV_FREE_REUSABLE), and its
/// resident memory elsewhere.
fn memory(pid: u32) -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut ri: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        // SAFETY: `ri` is a rusage_info_v2, as RUSAGE_INFO_V2 asks for.
        let r = unsafe { libc::proc_pid_rusage(pid as libc::c_int, libc::RUSAGE_INFO_V2, &mut ri as *mut _ as *mut libc::rusage_info_t) };
        assert_eq!(r, 0, "proc_pid_rusage of {}", pid);
        ri.ri_phys_footprint
    }
    #[cfg(not(target_os = "macos"))]
    {
        let status = std::fs::read_to_string(format!("/proc/{}/status", pid)).unwrap();
        let line = status.lines().find(|l| l.starts_with("VmRSS:")).expect("VmRSS");
        line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() * 1024
    }
}

/// A `quillo run` server, stopped when dropped, its folder removed.
struct Served {
    child: Child,
    port: u16,
    dir: PathBuf,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn served(name: &str, program: &str) -> Served {
    let dir = support::temp_dir(&format!("feedback109-{}", name));
    std::fs::write(dir.join("main.qwe"), program).unwrap();
    let log = dir.join("server.log");
    let child = Command::new(quillo())
        .arg("run")
        .arg(dir.join("main.qwe"))
        .args(["--port", "0", "--log", "off"])
        .env("QUILLO_SECRET", "test secret for the tests")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    support::stop_with_tests(&child);
    let mut s = Served { child, port: 0, dir };
    s.port = support::port_in_log(&mut s.child, &log, Duration::from_secs(60));
    s
}

/// `n` requests for `path` at once, each on a connection of its own; panics on any but a 200.
fn at_once(port: u16, path: &str, n: usize) {
    std::thread::scope(|s| {
        let all: Vec<_> = (0..n).map(|_| s.spawn(|| support::send(port, "GET", path, &[], ""))).collect();
        for h in all {
            let a = h.join().unwrap();
            assert_eq!(a.status, 200, "{}: {}", path, a.body);
        }
    });
}

/// Waits, up to `within`, for the server's memory to fall under `most`; the last seen.
fn falls_under(pid: u32, most: u64, within: Duration) -> u64 {
    let deadline = Instant::now() + within;
    loop {
        let now = memory(pid);
        if now <= most || Instant::now() >= deadline {
            return now;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The server's memory once it has answered `warm` and settled: the smallest of a few looks, as
/// what it allocates on its first requests is given back a second later.
fn settled(s: &Served, warm: &[&str]) -> u64 {
    for p in warm {
        assert_eq!(support::send(s.port, "GET", p, &[], "").status, 200, "{}", p);
    }
    let first = memory(s.child.id());
    falls_under(s.child.id(), first * 9 / 10, Duration::from_secs(5)).min(first)
}

// ---- Q-1700: a spare request stack keeps every page a deep request touched -----------------

mod q1700_spare_stacks {
    use super::*;

    // Each request waits a second at the bottom, so that all those sent at once are waiting
    // together. With 200 ms, a debug build on a busy machine had the first done before the last
    // began: their stacks were handed on, 23 mapped for 40 requests (a Linux debug run on the
    // VPS, 1 in 8) and a stack shared by a deep request and a shallow one dropped with the deep
    // (CI run 47595338457's first attempt: 30 kept of 39). The release's stacks were as kept.
    const DEEP: &str = r#"fn deepwait(n) {
    if n == 0 {
        sleep(1000)
        return 0
    }
    return 1 + deepwait(n - 1)
}
route GET /deepwait/n:int = str(deepwait(n))
route GET /hello = "hello"
"#;

    #[test]
    fn a_burst_of_deep_requests_that_wait_gives_its_stacks_back() {
        // The report's route, 3,000 calls deep, waiting at the bottom: 64 at once took 64 spare
        // stacks of some 12 MB each, kept for good (HEAD: 5 MB -> 760 MB, 145 times idle). Now
        // the deep ones are given back within a sweep or two.
        let s = served("q1700-burst", DEEP);
        let idle = settled(&s, &["/hello", "/deepwait/10"]);
        at_once(s.port, "/deepwait/3000", 64);
        let after = falls_under(s.child.id(), idle * 3, Duration::from_secs(120));
        assert!(after <= idle * 3, "Q-1700: after 64 requests 3,000 calls deep, {} bytes against {} idle ({:.1} times)", after, idle, after as f64 / idle as f64);
        // The stacks are made again as needed: the same burst answers as before.
        at_once(s.port, "/deepwait/3000", 8);
        assert_eq!(support::send(s.port, "GET", "/deepwait/2999", &[], "").body, "2999");
    }

    /// The request stacks the server has mapped, used or spare: its read-write regions of exactly
    /// 16 MiB (`httpd::STACK`; the guard page is a region of its own), from `vmmap` on macOS and
    /// /proc/PID/maps elsewhere.
    fn stack_regions(pid: u32) -> usize {
        const STACK: u64 = 16 << 20;
        let span = |r: &str| -> Option<u64> {
            let (a, b) = r.split_once('-')?;
            Some(u64::from_str_radix(b, 16).ok()? - u64::from_str_radix(a, 16).ok()?)
        };
        if cfg!(target_os = "macos") {
            let out = Command::new("vmmap").args(["-wide", &pid.to_string()]).output().expect("vmmap");
            let text = String::from_utf8_lossy(&out.stdout);
            text.lines()
                .filter(|l| l.starts_with("VM_ALLOCATE"))
                .filter(|l| l.split_whitespace().nth(1).and_then(span) == Some(STACK))
                .filter(|l| l.split(']').nth(1).is_some_and(|rest| rest.trim_start().starts_with("rw")))
                .count()
        } else {
            let maps = std::fs::read_to_string(format!("/proc/{}/maps", pid)).unwrap();
            maps.lines()
                .filter(|l| {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    f.len() == 5 && f[1].starts_with("rw") && span(f[0]) == Some(STACK)
                })
                .count()
        }
    }

    #[test]
    fn shallow_requests_keep_their_stacks() {
        // The edge: 32 requests that stay shallow (no call, then 10 calls) and 8 that go 3,000
        // calls deep, all waiting at once. Once the deep ones are given back (the memory falls),
        // the shallow ones' stacks are still mapped, kept for the next requests: a look that took
        // every stack for a deep one (macOS marks untouched pages too) dropped them all
        // (FEEDBACK109.md, Q-1700, found in review; branch feedback107-109).
        // A debug build's frames take some 20 KB a call, so that 10 calls reach 320 KB, past the
        // 128 KB a spare stack may have used (48 KB in release): there, they make none.
        let few = if cfg!(debug_assertions) { "/deepwait/0" } else { "/deepwait/10" };
        let s = served("q1700-shallow", DEEP);
        // The route once first: the first request to end runs what is run once, and in a debug
        // build that takes its stack to 160 KB.
        let idle = settled(&s, &["/hello", "/deepwait/0"]);
        let before = stack_regions(s.child.id());
        std::thread::scope(|t| {
            t.spawn(|| at_once(s.port, "/deepwait/0", 16));
            t.spawn(|| at_once(s.port, few, 16));
            t.spawn(|| at_once(s.port, "/deepwait/3000", 8));
        });
        let mapped = stack_regions(s.child.id());
        assert!(mapped >= before + 24, "Q-1700: {} stacks mapped after 40 requests at once, {} before", mapped, before);
        let after = falls_under(s.child.id(), idle * 3, Duration::from_secs(120));
        assert!(after <= idle * 3, "Q-1700: {} bytes against {} idle ({:.1} times)", after, idle, after as f64 / idle as f64);
        let kept = stack_regions(s.child.id());
        assert!(kept + 8 >= mapped && kept >= before + 16, "Q-1700: {} stacks kept of {} once the deep ones were given back ({} before)", kept, mapped, before);
        assert_eq!(support::send(s.port, "GET", "/deepwait/10", &[], "").body, "10");
    }
}

// ---- Q-1702: a server keeps the heap it has freed after a burst ----------------------------

mod q1702_heap_given_back {
    use super::*;

    const HOLD: &str = r#"route GET /hold/n:int {
    let xs = range(0, n) | map((i) => { id: i, name: "item " + str(i) })
    sleep(100)
    return str(len(xs))
}
route GET /hello = "hello"
"#;

    #[test]
    fn the_memory_of_a_burst_goes_back_once_the_server_is_quiet() {
        // 64 requests at once, each holding 5,000 records while it waits: freed as they end, but
        // kept by mimalloc while the loop sleeps (HEAD: 5 MB -> 71 MB, for good). The guard the
        // report asks for: within twice idle once it has been quiet. Idle is taken after the same
        // 64 at once holding 5 records, so that it counts the 64 shallow stacks the server keeps
        // for its next requests (Q-1700).
        let s = served("q1702", HOLD);
        at_once(s.port, "/hold/5", 64);
        let idle = settled(&s, &["/hello", "/hold/5"]);
        at_once(s.port, "/hold/5000", 64);
        let after = falls_under(s.child.id(), idle * 2, Duration::from_secs(120));
        assert!(after <= idle * 2, "Q-1702: after 64 requests holding 5,000 records, {} bytes against {} idle ({:.1} times)", after, idle, after as f64 / idle as f64);
        // And again: what was given back is taken again as needed.
        at_once(s.port, "/hold/5000", 16);
        assert_eq!(support::send(s.port, "GET", "/hold/5000", &[], "").body, "5000");
        let again = falls_under(s.child.id(), idle * 2, Duration::from_secs(120));
        assert!(again <= idle * 2, "Q-1702: the second burst, {} bytes against {} idle", again, idle);
    }
}

// ---- Q-1701: the native stack a Quillo call takes -------------------------------------------

mod q1701_stack_per_call {
    use super::*;

    /// The least of three `per_call_once`: one reading of a process's resident memory can take
    /// in more than the stack. CI's x86_64 Linux runner read 4,788 bytes a level for the ternary
    /// once on 670b65d (the 0.8.26 release), where x86_64 Linux reads 2,637 to 2,785 for 0.8.25's
    /// binary and 0.8.26's alike, five times each, and fb6b5e8, the same code, passed. Changed
    /// with a reason: the bounds are as they were; one stray reading no longer decides.
    fn per_call(name: &str, program: &str) -> u64 {
        (0..3).map(|_| per_call_once(name, program)).min().unwrap()
    }

    /// A script that waits at the bottom of `down(100)`, then of `down(1100)`, on a line of
    /// stdin: what the process grows by between them is what 1,000 calls more take.
    fn per_call_once(name: &str, program: &str) -> u64 {
        let dir = support::temp_dir(&format!("feedback109-q1701-{}", name));
        let file = dir.join("main.qwe");
        std::fs::write(&file, program).unwrap();
        let mut child = Command::new(quillo()).arg("run").arg(&file).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        support::stop_with_tests(&child);
        let mut stdin = child.stdin.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx.send(line.unwrap_or_default()).is_err() {
                    break;
                }
            }
        });
        let line = |want: &str| {
            let got = rx.recv_timeout(Duration::from_secs(120)).unwrap_or_else(|e| panic!("{}: no `{}` from the script: {}", name, want, e));
            assert_eq!(got, want, "{}", name);
        };
        line("bottom");
        let shallow = memory(child.id());
        stdin.write_all(b"\n").unwrap();
        line("100");
        line("bottom");
        let deep = memory(child.id());
        stdin.write_all(b"\n").unwrap();
        line("1100");
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        let bytes = deep.saturating_sub(shallow) / 1000;
        eprintln!("{}: {} bytes a level", name, bytes);
        bytes
    }

    /// The most a level may take, stack and heap together, for `return 1 + down(n - 1)`: HEAD
    /// took 4,227 bytes (4,016 of them stack, in eight frames: `call_closure_inner` 784,
    /// `eval_call` 736, `call` 704, ...), now 3,047 (2,848 of stack, in seven), on arm64 macOS.
    /// The report's 1.9 KB is not reached (see the slice's report): this holds what was gained,
    /// with 13% room for another machine's frames (x86_64 unmeasured).
    const MOST_RETURN: u64 = 3456;
    /// The same for `n == 0 ? bottom() : 1 + down(n - 1)`, three `eval`s a level: HEAD 4,636,
    /// now 3,440.
    const MOST_TERNARY: u64 = 3840;

    /// How many times `MOST_*` this build's debug binary may take: on arm64 macOS it took 29,786 and 34,750 bytes a level (10 times), x86_64 unmeasured.
    const DEBUG_SLACK: u64 = 24;

    /// `most` for this run: in this build's own debug binary (CI's coverage step runs the dev
    /// profile), whose unoptimised frames are far larger, `DEBUG_SLACK` times it, as
    /// feedback52_jit's `slack` does; the strict number for a release build or another binary.
    fn most(most: u64) -> u64 {
        if std::env::var_os("QUILLO_TEST_BIN").is_none() && cfg!(debug_assertions) {
            most * DEBUG_SLACK
        } else {
            most
        }
    }

    #[test]
    fn a_call_returning_one_more_takes_less_native_stack() {
        let bytes = per_call(
            "return",
            r#"fn down(n) {
    if n == 0 {
        print("bottom")
        let _l = read_line()
        return 0
    }
    return 1 + down(n - 1)
}
print(down(100))
print(down(1100))
"#,
        );
        assert!(bytes <= most(MOST_RETURN), "Q-1701: {} bytes a level for `return 1 + down(n - 1)`", bytes);
    }

    #[test]
    fn a_conditional_expression_call_takes_less_native_stack() {
        let bytes = per_call(
            "ternary",
            r#"fn down(n) {
    return n == 0 ? bottom() : 1 + down(n - 1)
}
fn bottom() {
    print("bottom")
    let _l = read_line()
    return 0
}
print(down(100))
print(down(1100))
"#,
        );
        assert!(bytes <= most(MOST_TERNARY), "Q-1701: {} bytes a level for `n == 0 ? bottom() : 1 + down(n - 1)`", bytes);
    }
}

// ---- what this thread allocates (Q-1704, Q-1708) -------------------------------------------

/// The system's allocator, counting what each thread has allocated and not freed, and the most it
/// has held at once (as tests/feedback75b.rs counts): in-process values are measured by the bytes
/// they were given, exactly, on every machine and in every build.
struct Counting;

thread_local! {
    static NOW: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    static PEAK: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

fn count(d: isize) {
    let _ = NOW.try_with(|n| {
        let v = n.get() + d;
        n.set(v);
        let _ = PEAK.try_with(|p| {
            if v > p.get() {
                p.set(v)
            }
        });
    });
}

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        count(l.size() as isize);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        count(l.size() as isize);
        unsafe { std::alloc::System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        count(-(l.size() as isize));
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, new: usize) -> *mut u8 {
        // Both blocks are held while one is copied to the other.
        count(new as isize);
        let q = unsafe { std::alloc::System.realloc(p, l, new) };
        count(-(l.size() as isize));
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// `f`'s value, the bytes this thread holds for it once made, and the most it held at once while
/// it was made, both past what it held before.
fn made<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let start = NOW.with(|n| n.get());
    PEAK.with(|p| p.set(start));
    let r = f();
    let held = (NOW.with(|n| n.get()) - start).max(0) as usize;
    (r, held, (PEAK.with(|p| p.get()) - start).max(0) as usize)
}

/// The bytes `v` holds: what is freed when it goes.
fn held(v: quillo::Value) -> usize {
    let before = NOW.with(|n| n.get());
    drop(v);
    (before - NOW.with(|n| n.get())).max(0) as usize
}

/// `src` loaded in-process, its functions to call.
fn loaded(src: &str) -> quillo::Interp {
    let mut it = quillo::Interp::new(".");
    it.load_source(src, "case.qwe").unwrap_or_else(|e| panic!("{}\n--- source ---\n{}", e, src));
    it
}

/// What `name` gives, called with `args`.
fn called(it: &mut quillo::Interp, name: &str, args: Vec<quillo::Value>) -> quillo::Value {
    let f = quillo::value::lookup(&it.globals, name).unwrap();
    match it.call(&f, args, 0) {
        Ok(v) | Err(quillo::interp::Ctrl::Return(v)) => v,
        Err(quillo::interp::Ctrl::Error(e)) => panic!("{}: {}", name, e.msg),
        Err(quillo::interp::Ctrl::Reply(_)) => panic!("{}: a reply", name),
    }
}

/// `quillo run FILE ARGS` in `dir`, ended after a minute at the most: whether it succeeded, its
/// output and its errors.
fn script(dir: &std::path::Path, file: &str, args: &[&str]) -> (bool, String, String) {
    let mut child = Command::new(quillo()).current_dir(dir).arg("run").arg(file).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    support::stop_with_tests(&child);
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("{}: still running after a minute", file);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// What a value made past `--max-memory 1MB` ends a script with.
const STOP_1MB: &str = "this request's value would be bigger than --max-memory allows (1MB)";

// ---- Q-1704: a map is built with no size ----------------------------------------------------

mod q1704_sized_maps {
    use super::*;
    use quillo::value::Map;
    use quillo::Value;

    /// `v` made again with each map at its size, made as a database row is
    /// (`Map::with_capacity`), each key anew: what `v` should hold. With `grown`, a map of more than
    /// 8 keys grown from none, as a JSON map of more than 8 entries is.
    fn at_size(v: &Value, grown: bool) -> Value {
        match v {
            Value::Map(m) => {
                let mut out = if grown && m.len() > 8 { Map::new() } else { Map::with_capacity(m.len()) };
                for (k, x) in m.iter() {
                    out.insert(k.as_str().into(), at_size(x, grown));
                }
                Value::map(out)
            }
            Value::List(l) => Value::list(l.iter().map(|x| at_size(x, grown)).collect()),
            x => x.clone(),
        }
    }

    #[test]
    fn a_json_map_is_made_at_its_size() {
        // Each map of up to 8 entries read from JSON holds what the same map made at its size
        // holds, to the byte: grown as its entries came, `{"a":1,"b":2,"c":3,"d":4}` held room for
        // 7 and 8 keys room for 14. The edges: no key, one, exactly 8, maps in maps, a list of 4,
        // unicode and long keys, a key given twice (where it came first, with its last value:
        // room for the keys it has). Past 8 entries (9, 100, keys given twice), a map is grown as
        // it was, so that its entries and the map are never held at once (FEEDBACK109.md, Q-1704's
        // review).
        let cases: [(&str, &str); 12] = [
            ("{}", "{}"),
            (r#"{"a":1}"#, "{ a: 1 }"),
            (r#"{"a":1,"b":2,"c":3,"d":4}"#, "{ a: 1, b: 2, c: 3, d: 4 }"),
            (r#"{"a":1,"b":2,"c":3,"d":4,"e":5,"f":6,"g":7,"h":8}"#, "{ a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8 }"),
            (r#"{"a":1,"b":2,"c":3,"d":4,"e":5,"f":6,"g":7,"h":8,"i":null}"#, "{ a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: null }"),
            (r#"{"a":{"b":{"c":true,"d":{}}},"e":{"f":1}}"#, "{ a: { b: { c: true, d: {} } }, e: { f: 1 } }"),
            (r#"{"l":[1,{"x":1,"y":2},3,4]}"#, "{ l: [1, { x: 1, y: 2 }, 3, 4] }"),
            (r#"{"é":1,"ß":2,"😀":3}"#, r#"{ é: 1, ß: 2, "😀": 3 }"#),
            (r#"{"a key that is longer than 22 bytes":1,"b":2}"#, "{ \"a key that is longer than 22 bytes\": 1, b: 2 }"),
            (r#"{"a":1,"b":2,"c":3,"a":4}"#, "{ a: 4, b: 2, c: 3 }"),
            (r#"{"k0":0,"k1":1,"k2":2,"k3":3,"k4":4,"k5":5,"k6":6,"k7":7,"k8":8,"k3":9,"k9":10}"#, "{ k0: 0, k1: 1, k2: 2, k3: 9, k4: 4, k5: 5, k6: 6, k7: 7, k8: 8, k9: 10 }"),
            (r#"{"a":1,"a":2,"a":3,"a":4,"a":5,"a":6,"a":7,"a":8,"a":9}"#, "{ a: 9 }"),
        ];
        for (text, shown) in cases {
            let v = Value::parse_json(text).unwrap();
            assert_eq!(v.repr(), shown, "{}", text);
            // Nine entries of one key: grown from none, as before.
            let exact = if text.matches("\"a\":").count() == 9 { Value::map({ let mut m = Map::new(); m.insert("a".into(), Value::Int(9)); m }) } else { at_size(&v, true) };
            assert_eq!(held(v), held(exact), "Q-1704: bytes held by {} against the same map made at its size", text);
        }
        let hundred = format!("{{{}}}", (0..100).map(|i| format!("\"k{}\":{}", i, i)).collect::<Vec<_>>().join(","));
        let v = Value::parse_json(&hundred).unwrap();
        let exact = at_size(&v, true);
        assert_eq!(held(v), held(exact), "Q-1704: 100 keys");
    }

    /// What a map takes besides its entries: its `Arc`'s two counts and its own four words.
    const ROW_HEAD: usize = 2 * std::mem::size_of::<usize>() + std::mem::size_of::<Map>();

    /// Bytes a row, over 10,000 rows of `fields` int fields, read from JSON.
    fn json_row(fields: usize) -> usize {
        let row = |i: usize| format!("{{{}}}", (0..fields).map(|f| format!("\"f{}\":{}", f, i)).collect::<Vec<_>>().join(","));
        let text = format!("[{}]", (0..10_000).map(row).collect::<Vec<_>>().join(","));
        held(Value::parse_json(&text).unwrap()) / 10_000
    }

    /// Bytes a row, over 10,000 rows of `fields` int fields, each a map literal.
    fn literal_row(fields: usize) -> usize {
        let src = format!("fn rows(n) {{\n    return range(0, n) | map((i) => {{ {} }})\n}}\n", (0..fields).map(|f| format!("f{}: i", f)).collect::<Vec<_>>().join(", "));
        let mut it = loaded(&src);
        drop(called(&mut it, "rows", vec![Value::Int(10)]));
        held(called(&mut it, "rows", vec![Value::Int(10_000)])) / 10_000
    }

    #[test]
    fn a_row_of_four_fields_takes_less_than_one_of_seven() {
        // Grown from none, a map of 4 fields kept room for 7: a row of 4 took what a row of 7
        // takes (HEAD: 1.00 times, read from JSON and as a literal). Made at its size, under 0.85
        // times (0.71 on arm64 macOS: 484 bytes against 676); and a row of exactly 8 under 1.4
        // times one of 7 (HEAD: 1.77, room for 14).
        for (how, row) in [("JSON", json_row as fn(usize) -> usize), ("a literal", literal_row)] {
            let (four, seven, eight) = (row(4), row(7), row(8));
            eprintln!("{}: bytes a row of 4, 7 and 8 fields: {} {} {}", how, four, seven, eight);
            assert!((four as f64) < seven as f64 * 0.85, "Q-1704: read from {}, a row of 4 fields takes {} bytes, one of 7 {}", how, four, seven);
            assert!((eight as f64) < seven as f64 * 1.4, "Q-1704: read from {}, a row of 8 fields takes {} bytes, one of 7 {}", how, eight, seven);
        }
    }

    #[test]
    fn a_map_literal_is_made_at_its_size() {
        // As a database row is: no field, one, 4, exactly 8, 9, a unicode key, a long one, maps
        // in maps; what it shows, as before.
        let mut it = loaded(
            "fn none(i) {\n    return {}\n}\nfn one(i) {\n    return { a: i }\n}\nfn four(i) {\n    return { id: i, name: \"x\", total: i * 2, paid: true }\n}\nfn eight(i) {\n    return { a: i, b: i, c: i, d: i, e: i, f: i, g: i, h: i }\n}\nfn nine(i) {\n    return { a: i, b: i, c: i, d: i, e: i, f: i, g: i, h: i, j: i }\n}\nfn wide(i) {\n    return { \"é😀\": i, \"a key that is longer than 22 bytes\": i }\n}\nfn nested(i) {\n    return { a: { b: { c: i } }, d: {} }\n}\n",
        );
        for (name, shown) in [
            ("none", "{}"),
            ("one", "{ a: 3 }"),
            ("four", "{ id: 3, name: \"x\", total: 6, paid: true }"),
            ("eight", "{ a: 3, b: 3, c: 3, d: 3, e: 3, f: 3, g: 3, h: 3 }"),
            ("nine", "{ a: 3, b: 3, c: 3, d: 3, e: 3, f: 3, g: 3, h: 3, j: 3 }"),
            ("wide", "{ \"é😀\": 3, \"a key that is longer than 22 bytes\": 3 }"),
            ("nested", "{ a: { b: { c: 3 } }, d: {} }"),
        ] {
            drop(called(&mut it, name, vec![Value::Int(3)]));
            let v = called(&mut it, name, vec![Value::Int(3)]);
            assert_eq!(v.repr(), shown, "{}", name);
            // One of three fields or more holds its values alone, its keys shared with the others
            // the literal makes (FEEDBACK140.md, Q-1706; branch shared-keys).
            let Value::Map(m) = &v else { panic!("{}", name) };
            let exact = if m.len() > 2 { ROW_HEAD + m.len() * std::mem::size_of::<Value>() } else { held(at_size(&v, false)) };
            assert_eq!(held(v), exact, "Q-1704: bytes held by `{}` against the same map made at its size", name);
        }
    }

    /// An object of `n` keys, `{"k0":0,...}`.
    fn object(n: usize) -> String {
        format!("{{{}}}", (0..n).map(|i| format!("\"k{}\":{}", i, i)).collect::<Vec<_>>().join(","))
    }

    #[test]
    fn a_visitors_json_rows_at_the_memory_limit_are_counted_at_their_size() {
        // A request's JSON body under --max-memory 1MB, counted with all it makes: 2,000 rows of
        // 4 fields were a 500 on HEAD (1,498 fit, each counted at room for 7), and are read now
        // (2,205 fit; 2,792 with a value of 16 bytes, Q-1703; 4,410 kept as lists, Q-1705); 4,411
        // are the request's stop. The 17th row has a key of its own, so that none shares its keys,
        // and is counted as less (FEEDBACK140.md, Q-1706, and tests/feedback140.rs for those that
        // do; branch shared-keys).
        // A map of more than 8 entries is grown and counted as before: 14,336 keys fit and 14,337
        // do not (7,168 and 7,169 with a value of 32 bytes), and a key given 20,000 times is one
        // entry (FEEDBACK109.md, Q-1704 and its review).
        let dir = support::temp_dir("feedback109-q1704-body");
        std::fs::write(dir.join("main.qwe"), "route POST /n = `${len(request.json ?? [])}`\n").unwrap();
        let log = dir.join("server.log");
        let child = Command::new(quillo())
            .arg("run")
            .arg(dir.join("main.qwe"))
            .args(["--port", "0", "--log", "off", "--max-memory", "1MB"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        support::stop_with_tests(&child);
        let mut s = Served { child, port: 0, dir };
        s.port = support::port_in_log(&mut s.child, &log, Duration::from_secs(60));
        let json = [("Content-Type", "application/json")];
        let rows = |n: usize| format!("[{}]", (0..n).map(|i| format!("{{\"id\":{},\"a\":1,\"b\":2,\"{}\":3}}", i, if i == 16 { "d" } else { "c" })).collect::<Vec<_>>().join(","));
        let a = support::send(s.port, "POST", "/n", &json, &rows(2_000));
        assert_eq!((a.status, a.body.as_str()), (200, "2000"), "Q-1704: 2,000 rows of 4 fields under 1MB");
        assert_eq!(support::send(s.port, "POST", "/n", &json, &rows(4_411)).status, 500);
        assert_eq!(support::send(s.port, "POST", "/n", &json, &object(14_336)).body, "14336");
        assert_eq!(support::send(s.port, "POST", "/n", &json, &object(14_337)).status, 500);
        let twice = format!("{{{}}}", vec!["\"a\":1"; 20_000].join(","));
        assert_eq!(support::send(s.port, "POST", "/n", &json, &twice).body, "1");
        assert_eq!(support::send(s.port, "POST", "/n", &json, r#"{"a":1,"b":2,"a":3}"#).body, "2");
        assert_eq!(support::send(s.port, "POST", "/n", &json, "{}").body, "0");
    }

    #[test]
    fn a_compiled_count_loop_grows_a_map_made_at_its_size_as_set_does() {
        // A map made at its size (14,000 groups) has room in its table for 14,336: a counting loop
        // that adds a key to it under --max-memory 1MB is asked about that room, compiled or not.
        // The compiled loop asked about twice the map and stopped where `set` did not
        // (FEEDBACK109.md, Q-1704's review); a key past the table's room still stops both. With a
        // value of 32 bytes the same held at 7,000 groups and 7,168 (Q-1703: an entry takes less,
        // and the table's next size fits).
        let d = support::temp_dir("feedback109-q1704-count");
        std::fs::write(
            d.join("count.qwe"),
            "let n = int(args()[0])\nlet m = group_by(range(0, n), (i) => str(i))\nfor k in keys(m) {\n    m = set(m, k, 1)\n}\nfor i in range(0, n + 1) {\n    m = set(m, i, get(m, i, 0) + 1)\n}\nprint(len(m))\n",
        )
        .unwrap();
        for jit in ["1", "0"] {
            for (n, fits) in [(14_000, true), (14_335, true), (14_336, false)] {
                let mut child = Command::new(quillo())
                    .current_dir(&d)
                    .args(["run", "count.qwe", "--max-memory", "1MB", "--"])
                    .arg(n.to_string())
                    .env("QUILLO_JIT", jit)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                support::stop_with_tests(&child);
                let deadline = Instant::now() + Duration::from_secs(60);
                while child.try_wait().unwrap().is_none() {
                    assert!(Instant::now() < deadline, "still running after a minute");
                    std::thread::sleep(Duration::from_millis(5));
                }
                let out = child.wait_with_output().unwrap();
                let (said, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                if fits {
                    assert_eq!(said, format!("{}\n", n + 1), "Q-1704: {} groups and one more, QUILLO_JIT={}: {}", n, jit, err);
                } else {
                    assert!(!out.status.success() && err.contains(STOP_1MB), "{} groups, QUILLO_JIT={}: {} {}", n, jit, said, err);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

// ---- Q-1708: re.split and re.find_all hold a record of every match --------------------------

mod q1708_matches {
    use super::*;
    use quillo::Value;

    /// `words` words of 30 letters, a space between each: the number of each, its digits as
    /// letters.
    fn text(words: usize) -> String {
        (0..words).map(|i| format!("{:0>30}", i).bytes().map(|d| (b'a' + d - b'0') as char).collect::<String>()).collect::<Vec<_>>().join(" ")
    }

    /// What a match leaves while the list is made, at the most: its start and end (16 bytes) in
    /// a buffer grown twice at a time, so under twice that. HEAD kept 40 bytes a match (start,
    /// end and a groups vector) and grew its parts' list from none, copying it as it grew.
    const MOST_A_MATCH: usize = 2 * std::mem::size_of::<[usize; 2]>();

    #[test]
    fn re_split_keeps_no_record_of_each_match() {
        let mut it = loaded("fn parts(t, p) {\n    return re.split(t, p)\n}\n");
        // The text made before, and kept after: only what the call makes is counted.
        let (t, p) = (Value::str(text(100_000)), Value::str(" "));
        drop(called(&mut it, "parts", vec![Value::str("a b"), p.clone()]));
        let (v, kept, peak) = made(|| called(&mut it, "parts", vec![t.clone(), p.clone()]));
        let Value::List(l) = &v else { panic!("{}", v.repr()) };
        assert_eq!(l.len(), 100_000);
        // The list at its size: what the same parts, each a text of its own, in a list made at
        // its size, hold.
        let same = Value::list(l.iter().map(|p| Value::str(p.display())).collect());
        let over = (peak - kept) / 100_000;
        eprintln!("re.split: {} bytes a match held while the list was made, {} kept", over, kept / 100_000);
        assert_eq!(kept, held(same), "Q-1708: the parts' list is made at its size");
        assert!(over < MOST_A_MATCH, "Q-1708: re.split held {} bytes a match more than its list ({} kept a part)", over, kept / 100_000);
        drop(v);
        // What it gives, as before: empty parts at the start and end and between two matches, a
        // pattern that matches nothing, unicode, a group (not given), an empty pattern.
        for (s, p, shown) in [
            (",a,,b,", ",", r#"["", "a", "", "b", ""]"#),
            ("abc", "x", r#"["abc"]"#),
            ("", ",", r#"[""]"#),
            ("", "", r#"["", ""]"#),
            ("abc", "", r#"["", "a", "b", "c", ""]"#),
            ("abc", "x*", r#"["", "a", "b", "c", ""]"#),
            ("héllo wörld 😀 ok", "\\s+", r#"["héllo", "wörld", "😀", "ok"]"#),
            ("a1b22c333d", "(\\d+)", r#"["a", "b", "c", "d"]"#),
            ("aXbXc", "X|", r#"["", "a", "", "b", "", "c", ""]"#),
        ] {
            assert_eq!(called(&mut it, "parts", vec![Value::str(s), Value::str(p)]).repr(), shown, "re.split({:?}, {:?})", s, p);
        }
    }

    #[test]
    fn re_find_all_keeps_no_record_of_each_match() {
        let mut it = loaded("fn every(t, p) {\n    return re.find_all(t, p)\n}\n");
        let (t, p) = (Value::str(text(100_000)), Value::str("[a-z]+"));
        drop(called(&mut it, "every", vec![Value::str("a b"), p.clone()]));
        let (v, kept, peak) = made(|| called(&mut it, "every", vec![t.clone(), p.clone()]));
        let Value::List(l) = &v else { panic!("{}", v.repr()) };
        assert_eq!(l.len(), 100_000);
        let over = (peak - kept) / 100_000;
        eprintln!("re.find_all: {} bytes a match held while the list was made, {} kept", over, kept / 100_000);
        assert!(over < MOST_A_MATCH, "Q-1708: re.find_all held {} bytes a match more than its list ({} kept a match)", over, kept / 100_000);
        drop(v);
        for (s, p, shown) in [
            ("abc", "x", "[]"),
            ("", "x", "[]"),
            ("a1b22", "\\d+", r#"[{ text: "1", start: 1, end: 2, groups: [], named: {} }, { text: "22", start: 3, end: 5, groups: [], named: {} }]"#),
            ("a1b22", "(\\d)(\\d)?", r#"[{ text: "1", start: 1, end: 2, groups: ["1", null], named: {} }, { text: "22", start: 3, end: 5, groups: ["2", "2"], named: {} }]"#),
            ("ab", "(?<x>a)|b", r#"[{ text: "a", start: 0, end: 1, groups: ["a"], named: { x: "a" } }, { text: "b", start: 1, end: 2, groups: [null], named: { x: null } }]"#),
            ("é😀a", "", r#"[{ text: "", start: 0, end: 0, groups: [], named: {} }, { text: "", start: 1, end: 1, groups: [], named: {} }, { text: "", start: 2, end: 2, groups: [], named: {} }, { text: "", start: 3, end: 3, groups: [], named: {} }]"#),
            ("wörld 😀 ok", "\\S+", r#"[{ text: "wörld", start: 0, end: 5, groups: [], named: {} }, { text: "😀", start: 6, end: 7, groups: [], named: {} }, { text: "ok", start: 8, end: 10, groups: [], named: {} }]"#),
        ] {
            assert_eq!(called(&mut it, "every", vec![Value::str(s), Value::str(p)]).repr(), shown, "re.find_all({:?}, {:?})", s, p);
        }
    }

    /// Whether the script `src` runs under --max-memory 1MB; else, that it stopped there.
    fn fits(d: &std::path::Path, name: &str, src: &str) -> bool {
        std::fs::write(d.join(name), src).unwrap();
        let (ok, _, err) = script(d, name, &["--max-memory", "1MB"]);
        assert!(ok || err.contains(STOP_1MB), "{}: {}", name, err);
        ok
    }

    #[test]
    fn at_the_memory_limit_the_list_is_what_is_refused() {
        // Under --max-memory 1MB, the most items a list may have (found as `range` is refused,
        // whatever a value takes on this build): `re.split` into that many parts and
        // `re.find_all` of that many matches run, one more is refused, as the list is. HEAD
        // refused them at half as many, where its records of the matches grew past the limit
        // first. Without a limit, a script's most parts are as before.
        let d = support::temp_dir("feedback109-q1708-limit");
        let list_fits = |n: usize| fits(&d, &format!("range{}.qwe", n), &format!("print(len(range(0, {}, 1)))\n", n));
        let (mut lo, mut hi) = (1usize, 1usize << 22);
        assert!(list_fits(lo) && !list_fits(hi));
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if list_fits(mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let most = lo;
        eprintln!("the most items a list may have under 1MB: {}", most);
        for (n, want) in [(most, true), (most + 1, false)] {
            let split = format!("let t = repeat(\"x,\", {} - 1) + \"x\"\nprint(len(re.split(t, \",\")))\n", n);
            assert_eq!(fits(&d, &format!("split{}.qwe", n), &split), want, "Q-1708: re.split into {} parts under 1MB (a list may have {})", n, most);
            let all = format!("let t = repeat(\"x,\", {} - 1) + \"x\"\nprint(len(re.find_all(t, \"x\")))\n", n);
            assert_eq!(fits(&d, &format!("all{}.qwe", n), &all), want, "Q-1708: re.find_all of {} matches under 1MB (a list may have {})", n, most);
        }
        // A sandboxed script's `most` (FEEDBACK72.md, Q-1013), as before: 131,072 parts of one
        // byte's separators are made, one more is the script's error; a pattern with a group too.
        std::fs::write(
            d.join("most.qwe"),
            r#"for n in [131071, 131072] {
    let t = repeat(",", n)
    print(run_script("len(re.split(t, \",\"))", { t: t }, { timeout: 60000 }))
}
print(run_script("re.split(\"a1b2c\", \"(\\\\d)\")", {}, { timeout: 60000 }))
"#,
        )
        .unwrap();
        let (ok, out, err) = script(&d, "most.qwe", &[]);
        assert!(ok, "{}", err);
        assert_eq!(out, "131072\nerr(\"line 1: the script made a value larger than 1 MB\")\n[\"a\", \"b\", \"c\"]\n");
        let _ = std::fs::remove_dir_all(&d);
    }
}


// ---- Q-1703: a `Value` is 32 bytes (step 1 of 3: a builtin is one word) ---------------------

mod q1703_builtin_pointer {
    use super::*;
    use quillo::Value;

    /// The words a pointer takes.
    const WORD: usize = std::mem::size_of::<usize>();

    #[test]
    fn a_builtin_is_one_word_and_a_value_two() {
        // A builtin's value points to its name and function, made once where it is defined: one
        // word, where the name and function were three and made the variant the widest; a text
        // is one word too (`ThinStr`) and a decimal sits beside the tag. A value takes two words,
        // 16 bytes, where it took four (FEEDBACK109.md, Q-1703).
        assert_eq!(std::mem::size_of::<&'static quillo::value::BuiltinDef>(), WORD);
        assert_eq!(std::mem::size_of::<quillo::thin::ThinStr>(), WORD);
        assert_eq!(std::mem::size_of::<Value>(), 2 * WORD);
        assert_eq!(quillo::value::ITEM_BYTES, 2 * WORD);
        let it = loaded("fn f() = 1\n");
        let named = |name: &str| quillo::value::lookup(&it.globals, name).unwrap();
        let (Value::Builtin(a), Value::Builtin(b)) = (named("len"), named("len")) else { panic!("len is not a builtin") };
        // Read twice, the one made where it is defined, its name as it was.
        assert!(std::ptr::eq(a, b));
        assert_eq!(a.0, "len");
        let Value::Map(re) = named("re") else { panic!("re is not a module") };
        let Some(Value::Builtin(split)) = re.get("split") else { panic!("re.split is not a builtin") };
        assert_eq!(split.0, "re.split");
    }

    #[test]
    fn a_rust_plugins_function_is_made_once_for_the_process() {
        // Loaded again (a second program, a --watch reload), a `.qwer` file's function is the
        // value made at its first load: one name and function for the process, not one more at
        // each load (FEEDBACK109.md, Q-1703, found in review). Builds the plugin with cargo, as
        // tests/native.rs does, in the same cache.
        let d = support::temp_dir("feedback109-q1703-native");
        std::fs::write(d.join("hello.qwer"), "pub fn greet(name: &str) -> String { format!(\"Hello, {}!\", name) }\n").unwrap();
        let src = "use \"hello.qwer\"\nfn hi() = greet(\"Ana\")\n";
        std::env::set_var("QUILLO_NATIVE_CACHE", PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("native-cache"));
        let load = || {
            let mut it = quillo::Interp::new(&d);
            it.load_source(src, d.join("main.qwe").to_str().unwrap()).unwrap_or_else(|e| panic!("{}", e));
            it
        };
        let (mut one, mut two) = (load(), load());
        let greet = |it: &quillo::Interp| match quillo::value::lookup(&it.globals, "greet") {
            Some(Value::Builtin(d)) => d,
            other => panic!("greet: {:?}", other.map(|v| v.repr())),
        };
        assert!(std::ptr::eq(greet(&one), greet(&two)), "Q-1703: a second load made the function's value again");
        assert_eq!(called(&mut one, "hi", vec![]).repr(), "\"Hello, Ana!\"");
        assert_eq!(called(&mut two, "hi", vec![]).repr(), "\"Hello, Ana!\"");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_decimal_fits_beside_a_tag() {
        // A decimal's 14 bytes, aligned as a u16, go beside a value's tag: a variant of 16 bytes,
        // where its 16-byte struct, aligned as a u64, took 24, the tag apart (FEEDBACK109.md,
        // Q-1703, step 2 of 3). Shown with a value's other widest kind at 16 bytes, a pointer.
        use quillo::decimal::Dec;
        assert_eq!((std::mem::size_of::<Dec>(), std::mem::align_of::<Dec>()), (14, 2));
        #[allow(dead_code)]
        enum Beside {
            Nil,
            Dec(Dec),
            Shared(std::sync::Arc<u8>),
        }
        assert_eq!(std::mem::size_of::<Beside>(), 2 * WORD);
        // As it was: what one is, and its text.
        let d = Dec::parse("-12.50").unwrap();
        assert_eq!(Value::Dec(d).repr(), "-12.50m");
    }

    #[test]
    fn decimals_are_as_they_were() {
        // Arithmetic, rounding, text, JSON, lists, maps, money and the limits of a decimal, as
        // they were before it was 14 bytes (FEEDBACK109.md, Q-1703, step 2).
        let d = support::temp_dir("feedback109-q1703-dec");
        std::fs::write(
            d.join("d.qwe"),
            r#"let a = 12.50m
let b = 0.1m
print(a + b)
print(a - b * 3)
print(a * b)
print(a / 3m)
print(1m / 3m)
print(-a)
print(-0.00m)
print(round(2.345m, 2))
print(round(2.355m, 2, "half_up"))
print(round(-2.5m, 0, "floor"))
print(dec("123.4500"))
print(dec("-0.000001"))
print(dec(2.5))
print(dec("abc"))
print([a, b, 3m] | sort)
print(json.stringify({ total: a, items: [b, 1.10m] }))
print(a == 12.5m)
print(79228162514264337593543950335m)
print(-79228162514264337593543950335m)
print(0.0000000000000000000000000001m)
print(float(a))
print(sum([a, b, 1m]))
let m = { p: 9.99m }
print(m.p * 3)
print(money.add(money.of(1.10m, "USD"), money.of(2.20m, "USD")))
print(money.allocate(money.of(10m, "USD"), [1, 1, 1]))
print(money.to_minor(money.of(10.05m, "USD")))
print(unique([1.0m, 1.00m, 2m]))
print(group_by([1.5m, 2.5m, 1.5m], (x) => str(x)))
print(79228162514264337593543950335m + 1m)
"#,
        )
        .unwrap();
        let (ok, out, err) = script(&d, "d.qwe", &[]);
        assert!(!ok);
        assert_eq!(
            out,
            r#"12.60
12.20
1.250
4.1666666666666666666666666667
0.3333333333333333333333333333
-12.50
0.00
2.34
2.36
-3
123.4500
-0.000001
2.5
err("`dec`: \"abc\" is not a decimal")
[0.1m, 3m, 12.50m]
{"total":"12.50","items":["0.1","1.10"]}
true
79228162514264337593543950335
-79228162514264337593543950335
0.0000000000000000000000000001
12.5
13.60
29.97
{ amount: 3.30m, currency: "USD" }
[{ amount: 3.34m, currency: "USD" }, { amount: 3.33m, currency: "USD" }, { amount: 3.33m, currency: "USD" }]
1005
[1.0m, 2m]
{ "1.5": [1.5m, 1.5m], "2.5": [2.5m] }
"#
        );
        assert!(err.contains("quillo: d.qwe:32: decimal overflow: 79228162514264337593543950335m + 1m is past the largest dec, 79228162514264337593543950335; a float holds numbers this large"), "{}", err);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_text_is_one_word_in_its_value() {
        // 9,000 texts of 8 bytes in a list: each a value of two words, and its own block of the
        // same 24 bytes as before (16 of counts and length, 8 of text), where a text's value
        // took the four words of a value (FEEDBACK109.md, Q-1703).
        let mut it = loaded("fn texts(n) = range(0, n) | map((i) => \"abcd\" + str(1000 + i))\n");
        let n = 9_000;
        let (v, _, _) = made(|| called(&mut it, "texts", vec![Value::Int(n as i64)]));
        assert_eq!(v.repr().len(), n * 10 + (n - 1) * 2 + 2);
        let bytes = held(v);
        assert_eq!(bytes / n, 2 * WORD + 24, "Q-1703: {} bytes for {} texts", bytes, n);
        assert!(bytes - n * (2 * WORD + 24) < 128, "Q-1703: {} bytes for {} texts", bytes, n);
    }

    #[test]
    fn texts_are_as_they_were() {
        // Empty, unicode and long texts; read by index from both ends and past it, added to in a
        // loop (compiled or not), split, joined, keyed, sorted, as JSON, markup and CSS: the same
        // as before a text was one word (FEEDBACK109.md, Q-1703).
        let d = support::temp_dir("feedback109-q1703-texts");
        std::fs::write(d.join("s.qwe"), r#"let e = ""
let u = "héllo wörld 😀 語"
let long = repeat("ab", 64)
print(len(e), len(u), e == "", u[0], u[1], u[12], u[-1], u[100])
print(upper(u), lower("ÀÉÎ"), u + e, e + e, len(e + e))
let big = repeat("xyz", 100000)
print(len(big), big[299999], big[0], len(big + big))
let s = ""
for i in range(0, 1000) {
    s += str(i % 10)
}
print(len(s), s[0], s[999])
let t = ""
let i = 0
while i < len(u) {
    t = t + u[i]
    i += 1
}
print(t == u, t)
let w = "x"
for c in u {
    w += c
}
print(w)
print(split(u, " "), join(["a", "", "b"], "-"), replace(u, "ö", "o"), trim("  a  "))
print(json.stringify({ k: u, e: e, list: [u, e] }))
print(json.parse("\"\\u00e9\\ud83d\\ude00\""))
let m = {}
m = set(m, u, 1)
m = set(m, e, 2)
m = set(m, repeat("k", 40), 3)
print(m, keys(m), m[u], m[""])
print(sort(["b", "a", "é", "", "B", "😀"]))
print(unique(["a", "a", "", ""]))
print(u == "héllo wörld 😀 語", "a" < "b", "" < "a", long[127])
print(slice(u, 2, 7), starts_with(u, "hé"), ends_with(u, "語"), contains(u, "😀"))
print(index_of(u, "w"), str(12) + "x", `${u}|${e}|${1 + 2}`)
print(<p>{u}</p>, raw("<b>" + u + "</b>"))
print(css`color: red`)
print(type_of(u), type_of(<i>x</i>))
let rows = [{ name: "Ann", city: "Zürich" }, { name: "", city: "東京" }]
print(rows | map((r) => r.name + "@" + r.city))
print(group_by(["aa", "b", "cc", ""], (x) => len(x)))
print(re.split("a1b22c", "\\d+"), re.find_all("aéa", "a"), re.replace("hello", "l", "L"))
"#).unwrap();
        let want = r#"0 15 true h é 😀 語 null
HÉLLO WÖRLD 😀 語 àéî héllo wörld 😀 語  0
300000 z x 600000
1000 0 9
true héllo wörld 😀 語
xhéllo wörld 😀 語
["héllo", "wörld", "😀", "語"] a--b héllo world 😀 語 a
{"k":"héllo wörld 😀 語","e":"","list":["héllo wörld 😀 語",""]}
é😀
{ "héllo wörld 😀 語": 1, "": 2, kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk: 3 } ["héllo wörld 😀 語", "", "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk"] 1 2
["", "B", "a", "b", "é", "😀"]
["a", ""]
true true true b
llo w true true true
6 12x héllo wörld 😀 語||3
<p>héllo wörld 😀 語</p> <b>héllo wörld 😀 語</b>
color: red
str html
["Ann@Zürich", "@東京"]
{ "2": ["aa", "cc"], "1": ["b"], "0": [""] }
["a", "b", "c"] [{ text: "a", start: 0, end: 1, groups: [], named: {} }, { text: "a", start: 2, end: 3, groups: [], named: {} }] heLLo
"#;
        for jit in ["1", "0"] {
            let out = Command::new(quillo()).current_dir(&d).args(["run", "s.qwe"]).env("QUILLO_JIT", jit).stdin(Stdio::null()).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout), want, "QUILLO_JIT={}", jit);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_list_takes_a_value_for_each_item() {
        // 100,000 ints: what the list holds is its items, two words each, and its head.
        let mut it = loaded("fn ints(n) = range(0, n)\n");
        let n = 100_000;
        let (v, _, _) = made(|| called(&mut it, "ints", vec![Value::Int(n as i64)]));
        let bytes = held(v);
        assert_eq!(bytes / n, 2 * WORD, "Q-1703: {} bytes for {} ints", bytes, n);
        assert!(bytes - n * 2 * WORD < 128, "Q-1703: {} bytes for {} ints", bytes, n);
    }

    #[test]
    fn a_builtin_as_a_value_is_as_it_was() {
        // Passed, compared, printed, kept in a list and a map, hashed, sorted, called through a
        // variable and a pipe, refused as JSON: the same as before the builtin was a pointer.
        let d = support::temp_dir("feedback109-q1703-values");
        std::fs::write(
            d.join("b.qwe"),
            r#"fn ap(f, x) = f(x)
print(ap(len, [1, 2, 3]))
print([1, 22, 333] | map(str))
print(len == len)
print(len == upper)
let f = len
print(f == len)
print(f("abcd"))
print(len)
print(re.split)
print(str(len))
print([len, upper])
print({ f: len })
print({ f: len }.f("abc"))
print([len, upper][1]("a"))
let s = re.split
print(s("a,b", ","))
print(s == re.split)
print(len(unique([len, upper, len])))
print(json.stringify({ f: len }))
print(type_of(len))
print("abc" | f)
print("a,b" | split(","))
let m = { a: json.parse }
print(m.a("[1]"))
print(values(re) | map((x) => str(x)))
print(len != str)
print(sort_by([upper, len, lower], (x) => str(x)))
print(json.parse == json.parse)
print(contains([len, upper], upper))
print(index_of([len, upper], upper))
print(len == (x) => len(x))
"#,
        )
        .unwrap();
        let (ok, out, err) = script(&d, "b.qwe", &[]);
        assert!(ok, "{}", err);
        assert_eq!(
            out,
            r#"3
["1", "22", "333"]
true
false
true
4
<builtin len>
<builtin re.split>
<builtin len>
[<builtin len>, <builtin upper>]
{ f: <builtin len> }
3
A
["a", "b"]
true
2
err("json.stringify: `f` is a function, which cannot be written as JSON")
fn
3
["a", "b"]
[1]
["<builtin re.test>", "<builtin re.valid>", "<builtin re.find>", "<builtin re.find_all>", "<builtin re.replace>", "<builtin re.split>"]
true
[<builtin len>, <builtin lower>, <builtin upper>]
true
true
1
false
"#
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_builtin_held_to_its_file_keeps_its_name() {
        // While a `quillo.confirmed` holds the run, a builtin taken as a value is held to the file
        // that took it, with a stand-in for its function: its name, equality and printing are the
        // builtin's, and each file's refusal its own; a connection's functions too (`held_to`).
        let d = support::temp_dir("feedback109-q1703-held");
        std::fs::write(d.join("a.txt"), "hello").unwrap();
        std::fs::write(d.join("lib.qwe"), "fn apply(f, x) = f(x)\nfn rd() = read_file\n").unwrap();
        std::fs::write(
            d.join("main.qwe"),
            r#"import lib.qwe use apply, rd
let r = read_file
print(r)
print(r == read_file)
print(apply(read_file, "a.txt"))
let g = rd()
print(g)
print(g == r)
print(g("a.txt"))
let h = http
print(h.get)
print(h.get == http.get)
print([r, g, read_file] | map((x) => str(x)))
print(len(unique([r, g, read_file])))
let c = db.connect(":memory:")?
print(c.exec)
print(c.exec("create table t (a)"))
"#,
        )
        .unwrap();
        let confirm = Command::new(quillo()).current_dir(&d).args(["confirm", "--yes"]).stdin(Stdio::null()).output().unwrap();
        assert!(confirm.status.success(), "{}", String::from_utf8_lossy(&confirm.stderr));
        let (ok, out, err) = script(&d, "main.qwe", &[]);
        assert!(ok, "{}", err);
        assert_eq!(
            out,
            r#"<builtin read_file>
true
err("read_file: a.txt is not confirmed for main.qwe (quillo confirm)")
<builtin read_file>
true
err("read_file: a.txt is not confirmed for lib.qwe (quillo confirm)")
<builtin http.get>
true
["<builtin read_file>", "<builtin read_file>", "<builtin read_file>"]
1
<builtin db.exec>
{ changes: 0, last_id: null }
"#
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_builtin_as_a_value_in_the_browser_is_the_same() {
        // Sent to the browser, a builtin named as a value is the runtime's (`B.len`): kept in a
        // list and a map, passed and called, compared, as the server does.
        if !support::node_check() {
            eprintln!("skipped: needs Node 22+ (QUILLO_REQUIRE_TOOLS=1 makes it a failure)");
            return;
        }
        let src = r#"fn ap(f, x) = f(x)
fn __t() {
    let f = len
    let fs = [len, upper]
    let m = { u: upper }
    return [ap(len, [1, 2, 3]), f("abcd"), fs[1]("a"), m.u("b"), f == len, f == upper, ["a", "bb"] | map(len)]
}
"#;
        let it = loaded(src);
        let server = called(&mut loaded(src), "__t", vec![]).repr();
        assert_eq!(server, r#"[3, 4, "A", "B", true, false, [1, 2]]"#);
        let js = quillo::client::test_script(&it, "__t").unwrap();
        assert!(js.contains("B.len") && js.contains("B.upper"), "{}", js);
        let out = support::node(&js).expect("node");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), server);
    }

    #[test]
    fn at_the_memory_limit_a_list_and_a_visitors_json_follow_the_value() {
        // Under --max-memory 1MB a list's items are counted at a value's size, which is what they
        // take: `range` makes 65,536 items (1MB / 16 bytes; 32,768 at 32) and is refused at one
        // more; a visitor's JSON list takes 32,768 ints (16,384 at 32) and is refused at one
        // more, which grows it to twice (FEEDBACK109.md, Q-1703).
        let d = support::temp_dir("feedback109-q1703-limit");
        let fits = |n: usize| {
            let name = format!("range{}.qwe", n);
            std::fs::write(d.join(&name), format!("print(len(range(0, {}, 1)))\n", n)).unwrap();
            let (ok, _, err) = script(&d, &name, &["--max-memory", "1MB"]);
            assert!(ok || err.contains(STOP_1MB), "{}: {}", name, err);
            ok
        };
        let most = (1 << 20) / (2 * WORD);
        assert!(fits(most), "Q-1703: {} items under 1MB", most);
        assert!(!fits(most + 1), "Q-1703: {} items under 1MB", most + 1);
        let _ = std::fs::remove_dir_all(&d);
        let dir = support::temp_dir("feedback109-q1703-body");
        std::fs::write(dir.join("main.qwe"), "route POST /n = `${len(request.json ?? [])}`\n").unwrap();
        let log = dir.join("server.log");
        let child = Command::new(quillo())
            .arg("run")
            .arg(dir.join("main.qwe"))
            .args(["--port", "0", "--log", "off", "--max-memory", "1MB"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        support::stop_with_tests(&child);
        let mut s = Served { child, port: 0, dir };
        s.port = support::port_in_log(&mut s.child, &log, Duration::from_secs(60));
        let json = [("Content-Type", "application/json")];
        let ints = |n: usize| format!("[{}]", (0..n).map(|i| i.to_string()).collect::<Vec<_>>().join(","));
        let a = support::send(s.port, "POST", "/n", &json, &ints(32_768));
        assert_eq!((a.status, a.body.as_str()), (200, "32768"), "Q-1703: a JSON list of 32,768 ints under 1MB");
        assert_eq!(support::send(s.port, "POST", "/n", &json, &ints(32_769)).status, 500);
    }
}

// ---- Q-1705: a small map pays a hash table and a hasher it does not need --------------------

mod q1705_small_maps {
    use super::*;
    use quillo::value::{Key, Map};
    use quillo::Value;

    const WORD: usize = std::mem::size_of::<usize>();

    /// Bytes a map value of `n` entries kept as a list holds, its keys short and its values ints:
    /// its `Arc` (two counts and the map's four words) and the `n` keys and values, nothing more.
    fn listed(n: usize) -> usize {
        2 * WORD + std::mem::size_of::<Map>() + n * std::mem::size_of::<(Key, Value)>()
    }

    /// An object of `n` keys, `{"k0":0,...}`, and how a map of it shows.
    fn object(n: usize) -> (String, String) {
        let text = format!("{{{}}}", (0..n).map(|i| format!("\"k{}\":{}", i, i)).collect::<Vec<_>>().join(","));
        let shown = if n == 0 { "{}".to_string() } else { format!("{{ {} }}", (0..n).map(|i| format!("k{}: {}", i, i)).collect::<Vec<_>>().join(", ")) };
        (text, shown)
    }

    fn keys(m: &Map) -> Vec<String> {
        m.keys().map(|k| k.as_str().to_string()).collect()
    }

    #[test]
    fn a_map_of_up_to_eight_entries_is_its_entries_and_no_table() {
        // A map is four words, where it was ten (an `IndexMap` and its hasher in place); up to 8
        // entries its keys and values are a list, 40 bytes an entry with no hash, and no table: a
        // row of 4 int fields read from JSON takes 208 bytes (HEAD: 484). A literal of three or
        // more shares its keys and holds its values alone, past 8 too: 112 bytes
        // (FEEDBACK140.md, Q-1706; branch shared-keys).
        // The edges: none, one, 4, exactly 8; 9 and 100 have a table, as before.
        assert_eq!(std::mem::size_of::<Map>(), 4 * WORD, "Q-1705: a map's size");
        let mut src = String::new();
        for n in [0usize, 1, 4, 8, 9, 100] {
            src += &format!("fn lit{}(i) {{\n    return {{ {} }}\n}}\n", n, (0..n).map(|f| format!("k{}: i * 0 + {}", f, f)).collect::<Vec<_>>().join(", "));
        }
        let mut it = loaded(&src);
        for n in [0usize, 1, 4, 8, 9, 100] {
            let (text, shown) = object(n);
            let v = Value::parse_json(&text).unwrap();
            assert_eq!(v.repr(), shown, "{} keys from JSON", n);
            let name = format!("lit{}", n);
            drop(called(&mut it, &name, vec![Value::Int(1)]));
            let lit = called(&mut it, &name, vec![Value::Int(1)]);
            assert_eq!(lit.repr(), shown, "{} keys as a literal", n);
            for (how, v) in [("JSON", v), ("a literal", lit)] {
                let bytes = held(v);
                if n > 2 && how == "a literal" {
                    assert_eq!(bytes, listed(0) + n * std::mem::size_of::<Value>(), "Q-1706: bytes held by a literal of {} keys", n);
                } else if n <= 8 {
                    assert_eq!(bytes, listed(n), "Q-1705: bytes held by a map of {} keys read from {}", n, how);
                } else {
                    // Its entries with their hashes and a table beside them, in a box of its own.
                    assert!(bytes > listed(n) + n * WORD + 9 * WORD, "Q-1705: {} keys from {} take {} bytes: no table?", n, how, bytes);
                }
            }
        }
        assert_eq!(listed(4), 208, "a row of 4 fields");
    }

    #[test]
    fn the_ninth_key_makes_a_table_once_and_taking_keys_out_keeps_it() {
        let k = |i: usize| Key::new(&format!("k{}", i));
        let mut m = Map::new();
        for i in 0..8 {
            m.insert(k(i), Value::Int(i as i64));
            // A list's room: 4, then 8, and no more (HEAD: a table's 3, 7, then 14).
            assert_eq!(m.capacity(), if i < 4 { 4 } else { 8 }, "Q-1705: room for {} keys", i + 1);
        }
        assert_eq!(held(Value::map(m.clone())), listed(8), "Q-1705: 8 keys");
        // A key it has, given again at 8: its value replaced where it is, still a list.
        assert_eq!(m.insert(k(3), Value::Int(33)).map(|v| v.repr()), Some("3".into()));
        assert_eq!((m.len(), m.capacity()), (8, 8));
        assert_eq!(keys(&m), ["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7"]);
        // The 9th key: a table, with the room a map grown key by key had then (14), so that it
        // grows on, and is counted under --max-memory, as before.
        assert!(m.insert(k(8), Value::Int(8)).is_none());
        assert_eq!((m.len(), m.capacity()), (9, 14), "Q-1705: the 9th key");
        assert_eq!(keys(&m), ["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8"]);
        assert_eq!(m.get("k3").map(|v| v.repr()), Some("33".into()));
        // Taken back under 8, it keeps its table (no going back and forth at the edge), in order.
        for i in 0..6 {
            assert_eq!(m.shift_remove(&format!("k{}", i) as &str).map(|v| v.repr()), Some(if i == 3 { "33".into() } else { i.to_string() }));
        }
        assert_eq!(keys(&m), ["k6", "k7", "k8"], "Q-1705: under 8 again");
        // Still a table: its bytes, as for 9 and more keys above. Not its capacity(), which after
        // removals depends on where the keys hashed (each table has a random seed): a freed slot is
        // free again or a tombstone, so it was 14, or 8 about one run in ten (FEEDBACK109, Q-1705;
        // flaky on main 667d313).
        let bytes = held(Value::map(m.clone()));
        assert!(bytes > listed(3) + 3 * WORD + 9 * WORD, "Q-1705: under 8 again, {} bytes: no table?", bytes);
        assert!(m.capacity() >= 3 && m.capacity() <= 14, "Q-1705: under 8 again, room {}", m.capacity());
        m.insert(k(0), Value::Int(0));
        assert_eq!(keys(&m), ["k6", "k7", "k8", "k0"]);
        // Each removal as it was, in both forms: `swap_remove` puts the last in its place,
        // `shift_remove` moves the rest up; a key it does not have changes nothing.
        let mut small: Map = (0..5).map(|i| (k(i), Value::Int(i as i64))).collect();
        let mut big: Map = (0..12).map(|i| (k(i), Value::Int(i as i64))).collect();
        assert_eq!((small.capacity(), big.capacity()), (5, 12));
        for m in [&mut small, &mut big] {
            let last = m.len() - 1;
            assert_eq!(m.swap_remove("k1").map(|v| v.repr()), Some("1".into()));
            assert_eq!(m.get_index(1).map(|(k, _)| k.as_str().to_string()), Some(format!("k{}", last)));
            assert_eq!(m.shift_remove("k2").map(|v| v.repr()), Some("2".into()));
            assert_eq!(m.get_index(1).map(|(k, _)| k.as_str().to_string()), Some(format!("k{}", last)));
            assert_eq!(m.get_index(2).map(|(k, _)| k.as_str().to_string()), Some("k3".into()));
            assert!(m.shift_remove("nope").is_none() && m.swap_remove("nope").is_none());
            assert_eq!(m.get_index_of("k3"), Some(2));
        }
        // A key given twice where it came first, with its last value; unicode keys and long ones.
        let twice: Map = [("é", 1), ("😀", 2), ("a key that is longer than 22 bytes", 3), ("é", 4)].into_iter().map(|(k, v)| (Key::new(k), Value::Int(v))).collect();
        assert_eq!(Value::map(twice).repr(), "{ é: 4, \"😀\": 2, \"a key that is longer than 22 bytes\": 3 }");
    }

    #[test]
    fn maps_read_and_change_as_before_in_both_forms() {
        // What a program sees of a map is as it was, whichever form it has: the order keys came in,
        // after removals too; a key given again; ints as keys (their text); a map as a key (its
        // text) and in `unique`; a map of 8 against the same of more than 8 taken down to 8,
        // compared both ways; JSON's order; a count loop that goes past 8 keys, compiled or not.
        // The rows it makes take their values' bytes (HEAD: a table's; a list's, until they shared
        // their keys: FEEDBACK140.md, Q-1706; branch shared-keys).
        let src = r#"fn grown(n) {
    let m = {}
    for i in 0..n {
        m = set(m, "k" + str(i), i)
    }
    return m
}
fn taken() {
    let m = grown(12)
    for i in 0..6 {
        m = remove(m, "k" + str(i * 2))
    }
    return m
}
fn same() {
    let big = grown(20)
    for i in 8..20 {
        big = remove(big, "k" + str(i))
    }
    let small = { k7: 7, k6: 6, k5: 5, k4: 4, k3: 3, k2: 2, k1: 1, k0: 0 }
    return [big == small, small == big, big == grown(8), set(big, "k3", 33) == small, keys(set(big, "new", 1))]
}
fn ints() {
    let m = {}
    for i in 0..12 {
        m = set(m, 11 - i, i)
    }
    return [m, m[3], set({}, { a: 1 }, 2), [{ a: 1, b: 2 }, { b: 2, a: 1 }, { a: 1 }] | unique()]
}
fn tally(n, by) {
    let c = {}
    for i in 0..n {
        let k = i % by
        c = c | set(k, get(c, k, 0) + 1)
    }
    return c
}
fn shown() {
    let u = { "😀": 1, "é": 2, "日本": 3 }
    return [json.stringify(u), u["é"], has(u, "日本"), remove({ a: 1, b: 2, c: 3, d: 4 }, "b"), merge({ a: 1, b: 2 }, { b: 3, c: 4 }), json.parse("{\"a\":1,\"b\":2,\"a\":3}")]
}
fn row(i) {
    return { id: i, total: i * 2, paid: 1, n: 0 }
}
"#;
        let mut it = loaded(src);
        let r = |it: &mut quillo::Interp, f: &str, args: Vec<Value>| called(it, f, args).repr();
        assert_eq!(r(&mut it, "grown", vec![Value::Int(12)]), "{ k0: 0, k1: 1, k2: 2, k3: 3, k4: 4, k5: 5, k6: 6, k7: 7, k8: 8, k9: 9, k10: 10, k11: 11 }");
        assert_eq!(r(&mut it, "taken", vec![]), "{ k1: 1, k3: 3, k5: 5, k7: 7, k9: 9, k11: 11 }");
        assert_eq!(r(&mut it, "same", vec![]), "[true, true, true, false, [\"k0\", \"k1\", \"k2\", \"k3\", \"k4\", \"k5\", \"k6\", \"k7\", \"new\"]]");
        assert_eq!(
            r(&mut it, "ints", vec![]),
            r#"[{ "11": 0, "10": 1, "9": 2, "8": 3, "7": 4, "6": 5, "5": 6, "4": 7, "3": 8, "2": 9, "1": 10, "0": 11 }, 8, { "{ a: 1 }": 2 }, [{ a: 1, b: 2 }, { a: 1 }]]"#
        );
        assert_eq!(r(&mut it, "shown", vec![]), r#"["{\"😀\":1,\"é\":2,\"日本\":3}", 2, true, { a: 1, c: 3, d: 4 }, { a: 1, b: 3, c: 4 }, { a: 3, b: 2 }]"#);
        assert_eq!(r(&mut it, "tally", vec![Value::Int(100), Value::Int(8)]), r#"{ "0": 13, "1": 13, "2": 13, "3": 13, "4": 12, "5": 12, "6": 12, "7": 12 }"#);
        assert_eq!(r(&mut it, "tally", vec![Value::Int(100), Value::Int(9)]), r#"{ "0": 12, "1": 11, "2": 11, "3": 11, "4": 11, "5": 11, "6": 11, "7": 11, "8": 11 }"#);
        drop(called(&mut it, "row", vec![Value::Int(1)]));
        assert_eq!(held(called(&mut it, "row", vec![Value::Int(1)])), listed(0) + 4 * std::mem::size_of::<Value>(), "Q-1705: bytes a row of 4 fields");
        // The count loop compiled and not, across 8 keys: the same counts.
        let d = support::temp_dir("feedback109-q1705-count");
        std::fs::write(d.join("count.qwe"), format!("{}print(tally(1000, 13))\nprint(tally(1000, 8))\nprint(tally(1000, 9))\n", &src[src.find("fn tally").unwrap()..src.find("fn shown").unwrap()])).unwrap();
        let mut said = Vec::new();
        for jit in ["1", "0"] {
            let mut child = Command::new(quillo()).current_dir(&d).args(["run", "count.qwe"]).env("QUILLO_JIT", jit).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            support::stop_with_tests(&child);
            let deadline = Instant::now() + Duration::from_secs(60);
            while child.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline, "still running after a minute");
                std::thread::sleep(Duration::from_millis(5));
            }
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "QUILLO_JIT={}: {}", jit, String::from_utf8_lossy(&out.stderr));
            said.push(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        assert_eq!(said[0], said[1], "compiled and not");
        assert!(said[0].starts_with("{ \"0\": 77, \"1\": 77, \"2\": 77,") && said[0].contains("\"12\": 76 }\n{ \"0\": 125,"), "{}", said[0]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_visitors_json_rows_at_the_memory_limit_are_counted_as_lists() {
        // A request's JSON body under --max-memory 1MB, counted at what it makes: a row of up to 8
        // fields is its map and its entries, 40 bytes each, with no table: rows of 4 fields fit
        // up to 4,410 (HEAD: 2,792), of one field 8,936 (5,734), empty maps 16,383 (8,192), and
        // one more is the request's stop. A row of 9 fields has its table in a box of its own
        // (72 bytes) and its map is smaller (48): 1,015 fit (1,024). An object of more than 8 keys
        // grows and is counted as before: 14,336 keys fit and 14,337 do not (FEEDBACK109.md,
        // Q-1705). A number in the 17th place, so that no row shares its keys and is counted as
        // less (FEEDBACK140.md, Q-1706, and tests/feedback140.rs for those that do; branch
        // shared-keys).
        let dir = support::temp_dir("feedback109-q1705-body");
        std::fs::write(dir.join("main.qwe"), "route POST /n = `${len(request.json ?? [])}`\n").unwrap();
        let log = dir.join("server.log");
        let child = Command::new(quillo())
            .arg("run")
            .arg(dir.join("main.qwe"))
            .args(["--port", "0", "--log", "off", "--max-memory", "1MB"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        support::stop_with_tests(&child);
        let mut s = Served { child, port: 0, dir };
        s.port = support::port_in_log(&mut s.child, &log, Duration::from_secs(60));
        let json = [("Content-Type", "application/json")];
        let rows = |n: usize, fields: usize| {
            let mut rows: Vec<String> = (0..n).map(|i| format!("{{{}}}", (0..fields).map(|f| format!("\"f{}\":{}", f, i + f)).collect::<Vec<_>>().join(","))).collect();
            rows.insert(16, "0".into());
            format!("[{}]", rows.join(","))
        };
        for (fields, most) in [(4, 4_410), (1, 8_936), (0, 16_383), (9, 1_015)] {
            let a = support::send(s.port, "POST", "/n", &json, &rows(most, fields));
            assert_eq!((a.status, a.body.as_str()), (200, (most + 1).to_string().as_str()), "Q-1705: {} rows of {} fields under 1MB", most, fields);
            assert_eq!(support::send(s.port, "POST", "/n", &json, &rows(most + 1, fields)).status, 500, "Q-1705: {} rows of {} fields under 1MB", most + 1, fields);
        }
        assert_eq!(support::send(s.port, "POST", "/n", &json, &object(14_336).0).body, "14336");
        assert_eq!(support::send(s.port, "POST", "/n", &json, &object(14_337).0).status, 500);
    }
}

// ---- Q-1709: `range(a, b)` makes the whole list ---------------------------------------------

mod q1709_range_read {
    use super::*;
    use quillo::Value;

    /// Bytes a list of `n` ints holds: the user's decision kept no lazy range value, so this is
    /// what reading a range without its list saves (FEEDBACK109.md, Q-1709).
    fn list_of(n: usize) -> usize {
        n * std::mem::size_of::<Value>()
    }

    #[test]
    fn sum_map_and_filter_of_a_range_in_a_pipe_make_no_list_of_it() {
        // A pipe whose functions are not compiled (texts), or that runs uncompiled (`--watch`,
        // `quillo test`), made the range's list first: 1,000,000 ints took 16 MB at once. Now the
        // most held while each runs is what its result holds, not the range. Written as a call,
        // `sum(range(0, n))` makes the list as before (user, 2026-12-05: a test for it made every
        // builtin method call slower).
        let n = 1_000_000usize;
        let mut it = loaded(
            "fn piped(n) {
    return range(0, n) | sum
}
fn few(n) {
    return range(0, n) | filter((x) => `${x}`.len() == 3) | len
}
fn few_op(n) {
    return (0..n) | filter((x) => `${x}`.len() == 3) | map((x) => x * 2) | sum
}
fn texts(n) {
    return range(0, n, 1000) | map((x) => `n${x}`)
}
fn called_form(n) {
    return sum(range(0, n))
}
",
        );
        drop(called(&mut it, "piped", vec![Value::Int(10)]));
        for (name, want) in [("piped", "499999500000"), ("few", "900"), ("few_op", "989100")] {
            let (v, _, peak) = made(|| called(&mut it, name, vec![Value::Int(n as i64)]));
            assert_eq!(v.repr(), want, "{}", name);
            assert!(peak < list_of(n) / 8, "Q-1709: {}(range(0, {})) held {} bytes at once, its list is {}", name, n, peak, list_of(n));
        }
        // A step: the range's 1,000 ints are no list, the 1,000 texts are.
        let (v, kept, peak) = made(|| called(&mut it, "texts", vec![Value::Int(n as i64)]));
        let Value::List(l) = &v else { panic!("{}", v.repr()) };
        assert_eq!((l.len(), l[0].repr().as_str(), l[999].repr().as_str()), (1000, "\"n0\"", "\"n999000\""));
        // Its list would be 16,000 bytes more.
        assert!(peak < kept + list_of(1000) / 8, "Q-1709: map of a range held {} bytes at once for a result of {}", peak, kept);
        // The call form, as it was: its list made.
        let (v, _, peak) = made(|| called(&mut it, "called_form", vec![Value::Int(n as i64)]));
        assert_eq!(v.repr(), "499999500000");
        assert!(peak >= list_of(n), "sum(range(0, {})) as a call held {} bytes at once", n, peak);
    }

    /// `quillo run` of `src` with the JIT on or off, ended after a minute at the most: its output,
    /// then its errors.
    fn ran(d: &std::path::Path, name: &str, src: &str, jit: bool) -> String {
        std::fs::write(d.join(name), src).unwrap();
        let mut child = Command::new(quillo())
            .current_dir(d)
            .arg("run")
            .arg(name)
            .env("QUILLO_JIT", if jit { "1" } else { "0" })
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        support::stop_with_tests(&child);
        let deadline = Instant::now() + Duration::from_secs(60);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!("{}: still running after a minute", name);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let out = child.wait_with_output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    #[test]
    fn a_range_read_in_place_gives_what_its_list_gave() {
        let d = support::temp_dir("feedback109-q1709-same");
        let src = "fn dbl(x) {
    return x * 2
}
fn loud(x) {
    print(`f ${x}`)
    return x + 1
}
print(sum(range(0, 10)))
print(sum(range(5)))
print(sum(range(10, 0, -3)))
print(sum(range(0, 0)))
print(sum(range(3, 1)))
print(range(0, 10) | sum)
print((0..10) | sum)
print(sum(0..10))
print(map(range(0, 5), dbl))
print(range(0, 20, 7) | map((x) => x * 3))
print(filter(range(0, 20), (x) => x % 2 == 1))
print(range(0, 40) | filter((x) => x % 3 == 0) | map(dbl) | sum)
print(range(0, 3) | map(loud) | filter((x) => x % 2 == 1))
print(range(0, 20) | map((x) => `n${x}`) | len)
print(range(-5, 5) | map((x) => x * x) | sum)
print(range(9223372036854775806, 9223372036854775807) | map((x) => x))
print(range(-9223372036854775807, 9223372036854775807, 9223372036854775807) | map((x) => x))
let f = map
print(f(range(0, 3), dbl))
print(range(0, 3) | map((x) => [x, x]))
print(range(0, 100) | map((x) => float(x)) | sum)
";
        let want = "45\n10\n22\n0\n0\n45\n45\n45\n[0, 2, 4, 6, 8]\n[0, 21, 42]\n[1, 3, 5, 7, 9, 11, 13, 15, 17, 19]\n\
            546\nf 0\nf 1\nf 2\n[1, 3]\n20\n85\n[9223372036854775806]\n\
            [-9223372036854775807, 0]\n[0, 2, 4]\n[[0, 0], [1, 1], [2, 2]]\n4950.0\n";
        for jit in [true, false] {
            assert_eq!(ran(&d, "same.qwe", src, jit), want, "JIT {}", jit);
        }
        // A `range`, `map` or `sum` of the program's own is called as it is.
        let own = "let range = (a, b) => [a, b]
let map = (xs, f) => \"mine\"
print(range(0, 30) | map((x) => x))
fn sum(xs) {
    return \"own sum\"
}
print(sum(range(0, 5)))
";
        for jit in [true, false] {
            assert_eq!(ran(&d, "own.qwe", own, jit), "mine\nown sum\nown.qwe:4: warning: `sum` hides the builtin `sum`: the program's own is used everywhere, so pick another name\n", "JIT {}", jit);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_ranges_bounds_are_worked_out_once() {
        // Where the pipe was not compiled (a text made in it), its range's arguments ran again:
        // `n()` said "n ran" twice (FEEDBACK109.md, Q-1709, found while building it).
        let d = support::temp_dir("feedback109-q1709-once");
        let src = "fn n() {
    print(\"n ran\")
    return 20
}
print(range(0, n()) | map((x) => `t${x}`) | len)
print(range(0, n()) | filter((x) => x > 2) | map((x) => `t${x}`) | len)
print(sum(range(0, n())))
";
        for jit in [true, false] {
            assert_eq!(ran(&d, "once.qwe", src, jit), "n ran\n20\nn ran\n17\nn ran\n190\n", "JIT {}", jit);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_total_that_passes_an_int_on_the_way_is_refused_as_its_list_is() {
        // -8e18, -3e18, 2e18, 7e18: the total (-2e18) is an int, but the second item's running
        // total is past the smallest. `sum` of the list says so at `[1]`; the compiled pipe worked
        // the total out and gave -2e18 (FEEDBACK109.md, Q-1709).
        let d = support::temp_dir("feedback109-q1709-past");
        let want = "integer overflow in `sum` at `[1]`: the total is past the smallest int";
        for (name, src) in [
            ("pipe.qwe", "print(range(-8000000000000000000, 8000000000000000000, 5000000000000000000) | sum)\n"),
            ("call.qwe", "print(sum(range(-8000000000000000000, 8000000000000000000, 5000000000000000000)))\n"),
        ] {
            for jit in [true, false] {
                let out = ran(&d, name, src, jit);
                assert!(out.contains(want), "{} JIT {}: {}", name, jit, out);
            }
        }
        // Errors as `range` and `..` give them.
        for (src, want) in [
            ("print(range(0, 3, 0) | sum)\n", "a step of 0 never gets anywhere"),
            ("print(sum(range(0, 20000000)))\n", "range(0, 20000000)"),
            ("print(range(\"a\", 3) | map((x) => x))\n", "`range`"),
            ("print(map(range(3), 5))\n", "a function"),
        ] {
            for jit in [true, false] {
                let out = ran(&d, "err.qwe", src, jit);
                assert!(out.contains(want), "{} JIT {}: {}", src, jit, out);
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn at_the_memory_limit_a_range_read_in_place_is_refused_where_its_list_was() {
        // Under --max-memory 1MB a range's list of 65,536 ints is made and one of 65,537 is not;
        // read in place, the same counts run and are refused (FEEDBACK109.md, Q-1709).
        let d = support::temp_dir("feedback109-q1709-limit");
        let most = 1_048_576 / std::mem::size_of::<Value>();
        for form in ["sum(range(0, N))", "range(0, N) | map((x) => x) | len", "(0..N) | filter((x) => x > 0) | len", "len(map(range(0, N, 1), (x) => x))"] {
            for (n, fits) in [(most, true), (most + 1, false)] {
                let src = format!("print({})\n", form.replace('N', &n.to_string()));
                std::fs::write(d.join("limit.qwe"), &src).unwrap();
                let (ok, _, err) = script(&d, "limit.qwe", &["--max-memory", "1MB"]);
                assert_eq!(ok, fits, "Q-1709: {} under 1MB: {}", src.trim(), err);
                assert!(ok || err.contains(STOP_1MB), "{}", err);
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
