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

    const DEEP: &str = r#"fn deepwait(n) {
    if n == 0 {
        sleep(200)
        return 0
    }
    return 1 + deepwait(n - 1)
}
route GET /deepwait/:n(int) = str(deepwait(n))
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
        let s = served("q1700-shallow", DEEP);
        let idle = settled(&s, &["/hello"]);
        let before = stack_regions(s.child.id());
        std::thread::scope(|t| {
            t.spawn(|| at_once(s.port, "/deepwait/0", 16));
            t.spawn(|| at_once(s.port, "/deepwait/10", 16));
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

    const HOLD: &str = r#"route GET /hold/:n(int) {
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

    /// A script that waits at the bottom of `down(100)`, then of `down(1100)`, on a line of
    /// stdin: what the process grows by between them is what 1,000 calls more take.
    fn per_call(name: &str, program: &str) -> u64 {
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
