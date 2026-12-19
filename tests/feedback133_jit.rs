//! FEEDBACK133.md, Q-2180: a compiled function calls another compiled before it, whose machine
//! code is more than 2 GB away. On x86_64 that call was made as one of a 32-bit distance, and
//! making it stopped the thread with a panic inside Cranelift, at that call and at each one after
//! it: the nightly fuzz run met it. Each piece of code has a mapping of its own, so a process with
//! a few GB mapped (many threads, a large file) can have two that far apart. Branch fuzz-far-call.
#![cfg(unix)]

use quillo::value::Value;
use quillo::Interp;

/// Maps `len` bytes nothing can read or write, wherever the system puts them, and gives where. It
/// takes addresses, not memory. Never given back: the process ends with the test.
fn taken(len: usize) -> usize {
    // SAFETY: a new private mapping, at an address the system chooses.
    let at = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
    assert_ne!(at, libc::MAP_FAILED, "{} bytes of addresses: {}", len, std::io::Error::last_os_error());
    at as usize
}

/// Takes the free addresses until the next small mapping is over 2 GB from where one was before:
/// the large holes first, then smaller ones, as the system fills the nearest hole that fits.
fn far() {
    let page = 16 << 10;
    let first = taken(page);
    let is_far = || taken(page).abs_diff(first) > (1 << 31) + (64 << 20);
    for len in [1 << 30, 1 << 30, 1 << 30, 1 << 30, 256 << 20, 64 << 20, 16 << 20, 4 << 20, 1 << 20, 256 << 10, 64 << 10, page] {
        for _ in 0..2_000 {
            if is_far() {
                return;
            }
            taken(len);
            if len == 1 << 30 {
                break;
            }
        }
    }
    panic!("no mapping was over 2 GB from the first");
}

/// `name(args)`, its value as text or what it failed with.
fn call(it: &mut Interp, name: &str, args: &[Value]) -> String {
    let f = quillo::value::lookup(&it.globals, name).unwrap();
    match it.call(&f, args.to_vec(), 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR {}", e.msg),
        Err(_) => "returned".into(),
    }
}

const PROGRAM: &str = "\
fn near(n) = n * 2 + 1
fn half(x) = x / 2.0
fn down(n) = if n <= 0 { 0 } else { 1 + down(n - 1) }
fn over(n) = 9223372036854775807 + n
fn even(n) = if n == 0 { true } else { odd(n - 1) }
fn odd(n) = if n == 0 { false } else { even(n - 1) }
fn calls_near(n) = near(n) + near(n + 1)
fn calls_half(x) = half(x) + 1.0
fn calls_down(n) = down(n) + down(3)
fn calls_over(n) = near(1) + over(n)
fn calls_even(n) = if even(n) { near(n) } else { 0 }
fn sums(n) {
    let s = 0
    for i in 0..n { s = s + near(i) }
    return s
}
";

/// Every call three times: the second is where a function is compiled, the third runs its code.
fn calls_far_away() {
    let mut it = Interp::new(".");
    it.load_source(PROGRAM, "case.qwe").unwrap();
    let int = |n: i64| [Value::Int(n)];
    for _ in 0..3 {
        assert_eq!(call(&mut it, "near", &int(5)), "11");
        assert_eq!(call(&mut it, "half", &[Value::Float(5.0)]), "2.5");
        assert_eq!(call(&mut it, "down", &int(50)), "50");
        assert_eq!(call(&mut it, "even", &int(50)), "true");
        assert_eq!(call(&mut it, "over", &int(0)), "9223372036854775807");
    }
    let before = quillo::jit::compiled();
    assert!(before >= 5, "compiled: {}", before);
    far();
    for _ in 0..3 {
        assert_eq!(call(&mut it, "calls_near", &int(5)), "24");
        assert_eq!(call(&mut it, "calls_half", &[Value::Float(5.0)]), "3.5");
        // One that calls itself, from far away.
        assert_eq!(call(&mut it, "calls_down", &int(50)), "53");
        // Two that call each other.
        assert_eq!(call(&mut it, "calls_even", &int(50)), "101");
        assert_eq!(call(&mut it, "calls_even", &int(51)), "0");
        assert_eq!(call(&mut it, "sums", &int(1000)), "1000000");
        // What fails far away fails here, with its own message.
        let over = call(&mut it, "calls_over", &int(0));
        assert!(over.starts_with("ERROR integer overflow: 3 + 9223372036854775807 is past the largest int"), "{over}");
    }
    assert!(quillo::jit::compiled() >= before + 5, "compiled: {}, then {}", before, quillo::jit::compiled());
    // The code made before is still called where it is.
    assert_eq!(call(&mut it, "near", &int(6)), "13");
    assert_eq!(call(&mut it, "down", &int(7)), "7");
}

/// On x86_64 a thread's code is in one range of addresses, so what is mapped between does nothing.
#[test]
fn a_function_calls_one_compiled_before_it_whatever_is_mapped_between() {
    calls_far_away();
}

/// Where the system gives no range, each piece is wherever it is put, and is called there.
#[cfg(target_arch = "x86_64")]
#[test]
fn with_no_range_a_function_calls_one_far_away() {
    quillo::jitmem::range_for_tests(0);
    calls_far_away();
}

/// More code than a range holds, in ranges of 1 to 64 pages: a new one is begun, what was made is
/// called still, and made again where a new function calls it. One page holds no compile at all.
#[cfg(target_arch = "x86_64")]
#[test]
fn code_past_its_range_goes_on_in_a_new_one() {
    let mut src = String::from("fn base(n) = n + 1\nfn text(n) = str(n)\n");
    for k in 0..200 {
        src.push_str(&format!("fn f{k}(n) = base(n) * {k} + base(n + {k})\nfn g{k}(n) {{\n    let s = 0\n    for i in 0..n {{ s = s + f{k}(i) }}\n    return s\n}}\n"));
    }
    for pages in [1, 2, 3, 4, 8, 64] {
        quillo::jitmem::range_for_tests(pages * 4096);
        let mut it = Interp::new(".");
        it.load_source(&src, "case.qwe").unwrap();
        let mut most = 0;
        for round in 0..2 {
            for k in 0..200i64 {
                for _ in 0..3 {
                    assert_eq!(call(&mut it, &format!("f{k}"), &[Value::Int(5)]), (6 * k + 6 + k).to_string(), "{pages} pages, round {round}");
                }
                assert_eq!(call(&mut it, &format!("g{k}"), &[Value::Int(300)]), (0..300).map(|i| (i + 1) * k + i + k + 1).sum::<i64>().to_string(), "{pages} pages, round {round}");
                assert_eq!(call(&mut it, "base", &[Value::Int(k)]), (k + 1).to_string());
                assert_eq!(call(&mut it, "text", &[Value::Int(k)]), format!("\"{k}\""));
                most = most.max(quillo::jit::compiled());
            }
        }
        // Those of one range, not all 401: the ranges did end.
        assert!(most < 401, "{pages} pages: {most} at once");
        assert!(most > 0 || pages < 4, "{pages} pages: none compiled");
    }
}

/// A thread that ends gives back the addresses its code did not use: 4,000 threads of 16 MB each
/// would be 64 GB. In a process of its own: the tests beside it take the addresses that are free,
/// terabytes of them, which were counted as left by these threads.
#[cfg(target_os = "linux")]
#[test]
fn a_thread_that_ends_leaves_no_range_behind() {
    if std::env::var_os("F133_ALONE").is_none() {
        let name = "a_thread_that_ends_leaves_no_range_behind";
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name]).env("F133_ALONE", "1").output().unwrap();
        let said = String::from_utf8_lossy(&o.stdout);
        assert!(o.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&o.stderr));
        return;
    }
    let taken = || std::fs::read_to_string("/proc/self/statm").unwrap().split(' ').next().unwrap().parse::<usize>().unwrap() * 4096;
    let one = || {
        let mut it = Interp::new(".");
        it.load_source("fn near(n) = n * 2 + 1\n", "case.qwe").unwrap();
        for _ in 0..3 {
            assert_eq!(call(&mut it, "near", &[Value::Int(5)]), "11");
        }
        assert_eq!(quillo::jit::compiled(), 1);
    };
    std::thread::spawn(one).join().unwrap();
    let before = taken();
    for _ in 0..200 {
        std::thread::spawn(one).join().unwrap();
    }
    let more = taken().saturating_sub(before);
    assert!(more < 200 * (16 << 20) / 4, "200 threads left {} MB of addresses", more >> 20);
}
