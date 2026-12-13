//! FEEDBACK119.md, Q-1912: where the system refuses executable memory (systemd's
//! `MemoryDenyWriteExecute=yes`, SELinux's `deny_execmem`, a seccomp filter), machine code is off
//! for the whole process, as `QUILLO_JIT=0` turns it off, and one line says so. Before, each
//! call looked for code that was never made, each thread tried each function again, and the log
//! said nothing. Branch feedback119.
//!
//! Machine code goes off for a process for good, so each case runs in a process of its own: a
//! test here starts this file's own program again for that one test (`alone`), and reads what
//! it wrote. On Linux the refusal is the kernel's own too, by a seccomp filter.

#[cfg(target_os = "linux")]
#[allow(dead_code)]
mod support;

use quillo::Interp;
use std::process::Command;

/// What is said, once a process.
const SAID: &str = "quillo: the system refuses executable memory (MemoryDenyWriteExecute, SELinux execmem): the JIT is off, and compute runs in the interpreter. QUILLO_JIT=0 says so at the start.";

const ALONE: &str = "QUILLO_F119_ALONE";

/// Whether this process is the one started for the test `name`. If not, starts it, with `env`,
/// and gives what it wrote to its error output: the test's case ran there, and passed.
fn alone(name: &str, env: &[(&str, &str)]) -> Option<String> {
    if std::env::var(ALONE).as_deref() == Ok(name) {
        return None;
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(ALONE, name)
        .env_remove("QUILLO_JIT")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    let (said, shown) = (String::from_utf8_lossy(&out.stderr).into_owned(), String::from_utf8_lossy(&out.stdout).into_owned());
    assert!(out.status.success() && shown.contains("1 passed"), "{} in a process of its own:\n{}\n{}", name, shown, said);
    Some(said)
}

/// `call`, of the functions in `defs`, three times (the second is where a function is compiled):
/// its value each time.
fn calls(defs: &str, call: &str) -> String {
    let mut it = Interp::new(".");
    it.load_source(&format!("{}\nfn __c() = {}\n", defs, call), "case.qwe").unwrap_or_else(|e| panic!("{}: {}", defs, e));
    let f = quillo::value::lookup(&it.globals, "__c").unwrap();
    let once = |it: &mut Interp| match it.call(&f, vec![], 0) {
        Ok(v) => v.repr(),
        Err(quillo::interp::Ctrl::Error(e)) => format!("ERROR {}: {}", e.line, e.msg),
        Err(_) => "returned".into(),
    };
    let first = once(&mut it);
    for _ in 0..2 {
        assert_eq!(once(&mut it), first, "{}", call);
    }
    first
}

/// `r`, of a program whose loop is long enough to go to machine code.
fn looped(src: &str) -> String {
    let mut it = Interp::new(".");
    it.load_source(src, "main.qwe").unwrap_or_else(|e| panic!("{}: {}", src, e));
    quillo::value::lookup(&it.globals, "r").map_or("no r".to_string(), |v| v.display())
}

const FIB: &str = "fn fib(n) {\n    if n < 2 { return n }\n    return fib(n - 1) + fib(n - 2)\n}";
const TRI: &str = "fn tri(n) {\n    if n == 0 { return 0 }\n    return n + tri(n - 1)\n}";
const SUM: &str = "let s = 0\nfor i in 0..200000 { s = s + i * 2 }\nlet r = s";
const SUM_IS: &str = "39999800000";

#[test]
fn q1912_a_refusal_at_a_function_turns_machine_code_off_for_the_process() {
    if let Some(said) = alone("q1912_a_refusal_at_a_function_turns_machine_code_off_for_the_process", &[]) {
        // Once, for the functions, the loop and the threads of the whole case.
        assert_eq!(said.matches(SAID).count(), 1, "{}", said);
        assert_eq!(said.matches("executable memory").count(), 1, "{}", said);
        return;
    }
    // Before: machine code is made, for a function and for a loop.
    assert!(quillo::jit::enabled());
    assert_eq!(calls(FIB, "fib(20)"), "6765");
    assert_eq!(looped(SUM), SUM_IS);
    let (functions, loops) = (quillo::jit::compiled(), quillo::jitloop::compiled());
    assert!(functions > 0 && loops > 0, "{} functions, {} loops", functions, loops);
    // The system refuses the memory of the next function's code.
    quillo::jit::refuse_memory_for_tests(true);
    assert_eq!(calls(TRI, "tri(100)"), "5050");
    assert!(!quillo::jit::enabled());
    assert_eq!(quillo::jit::compiled(), functions);
    // From here nothing asks for code: another function, a loop, a function given to `map`,
    // `filter` and `count`, and what was compiled before. Each answer is the interpreter's.
    assert_eq!(calls("fn sq(n) = n * n", "sq(12)"), "144");
    assert_eq!(looped(SUM), SUM_IS);
    assert_eq!(looped("let t = 0\nlet k = 0\nwhile k < 100000 { t = t + k\n k = k + 1 }\nlet r = t"), "4999950000");
    assert_eq!(calls("fn dbl(n) = n * 2\nfn odd(n) = n % 2 == 1", "[sum(map(range(0, 1000), dbl)), len(filter(range(0, 1000), odd)), count(range(0, 1000), odd)]"), "[999000, 500, 500]");
    assert_eq!(calls(FIB, "fib(20)"), "6765");
    assert_eq!((quillo::jit::compiled(), quillo::jitloop::compiled()), (functions, loops));
    // A refusal that lifts is not looked for: it stays off.
    quillo::jit::refuse_memory_for_tests(false);
    assert_eq!(calls("fn cube(n) = n * n * n", "cube(7)"), "343");
    assert!(!quillo::jit::enabled());
    assert_eq!(quillo::jit::compiled(), functions);
    // Another thread, as a server's worker is: it asks for no code of its own.
    let made = std::thread::spawn(|| {
        assert_eq!(calls(FIB, "fib(21)"), "10946");
        assert_eq!(looped(SUM), SUM_IS);
        (quillo::jit::compiled(), quillo::jitloop::compiled())
    })
    .join()
    .unwrap();
    assert_eq!(made, (0, 0));
}

#[test]
fn q1912_a_refusal_at_a_loop_turns_machine_code_off_too() {
    if let Some(said) = alone("q1912_a_refusal_at_a_loop_turns_machine_code_off_too", &[]) {
        assert_eq!(said.matches(SAID).count(), 1, "{}", said);
        return;
    }
    // The first code this process asks for is a loop's.
    quillo::jit::refuse_memory_for_tests(true);
    assert_eq!(looped(SUM), SUM_IS);
    assert!(!quillo::jit::enabled());
    assert_eq!(quillo::jitloop::compiled(), 0);
    // Functions after it are the interpreter's, and so is the next loop, over a list too.
    assert_eq!(calls(FIB, "fib(20)"), "6765");
    assert_eq!(looped("let xs = range(0, 50000)\nlet s = 0\nfor x in xs { s = s + x }\nlet r = s"), "1249975000");
    assert_eq!((quillo::jit::compiled(), quillo::jitloop::compiled()), (0, 0));
}

#[test]
fn q1912_with_the_jit_off_at_the_start_nothing_is_refused_and_nothing_is_said() {
    if let Some(said) = alone("q1912_with_the_jit_off_at_the_start_nothing_is_refused_and_nothing_is_said", &[("QUILLO_JIT", "0")]) {
        assert!(!said.contains("executable memory") && !said.contains("JIT"), "{}", said);
        return;
    }
    // `QUILLO_JIT=0`: no code is asked for, so the system refuses none.
    quillo::jit::refuse_memory_for_tests(true);
    assert!(!quillo::jit::enabled());
    assert_eq!(calls(FIB, "fib(20)"), "6765");
    assert_eq!(looped(SUM), SUM_IS);
    assert_eq!((quillo::jit::compiled(), quillo::jitloop::compiled()), (0, 0));
}

#[test]
fn q1912_where_nothing_is_refused_nothing_is_said() {
    if let Some(said) = alone("q1912_where_nothing_is_refused_nothing_is_said", &[]) {
        assert!(!said.contains("executable memory") && !said.contains("the JIT is off"), "{}", said);
        return;
    }
    // A function that is never compiled (it takes a text) is no refusal, and nothing goes off.
    assert_eq!(calls("fn hi(s) = \"hi \" + s", "hi(\"é\")"), "\"hi é\"");
    assert_eq!(calls(FIB, "fib(20)"), "6765");
    assert_eq!(looped(SUM), SUM_IS);
    assert!(quillo::jit::enabled());
    assert!(quillo::jit::compiled() > 0 && quillo::jitloop::compiled() > 0);
}

/// The kernel's own refusal: `quillo` started under a seccomp filter that answers EPERM to
/// `mprotect` with `PROT_EXEC`, and to `mmap` asking for write and execute at once, which is
/// what `MemoryDenyWriteExecute=yes` does.
#[cfg(target_os = "linux")]
mod linux {
    use super::{support, SAID};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    fn filter(nr: u16, jt: u8, jf: u8, k: u32) -> libc::sock_filter {
        libc::sock_filter { code: nr, jt, jf, k }
    }

    /// `cmd`, held by the filter from before it is `quillo`.
    fn without_executable_memory(cmd: &mut Command) -> &mut Command {
        const LOAD: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
        const EQ: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
        const SET: u16 = 0x45; // BPF_JMP | BPF_JSET | BPF_K
        const AND: u16 = 0x54; // BPF_ALU | BPF_AND | BPF_K
        const RET: u16 = 0x06; // BPF_RET | BPF_K
        const ALLOW: u32 = 0x7fff_0000;
        const EPERM: u32 = 0x0005_0000 | libc::EPERM as u32;
        // seccomp_data: nr at 0, args[2] (the protection asked for) at 16 + 2 * 8.
        let wx = (libc::PROT_WRITE | libc::PROT_EXEC) as u32;
        let program = vec![
            filter(LOAD, 0, 0, 0),
            filter(EQ, 0, 3, libc::SYS_mprotect as u32),
            filter(LOAD, 0, 0, 32),
            filter(SET, 0, 6, libc::PROT_EXEC as u32),
            filter(RET, 0, 0, EPERM),
            filter(EQ, 0, 4, libc::SYS_mmap as u32),
            filter(LOAD, 0, 0, 32),
            filter(AND, 0, 0, wx),
            filter(EQ, 0, 1, wx),
            filter(RET, 0, 0, EPERM),
            filter(RET, 0, 0, ALLOW),
        ];
        // SAFETY: between fork and exec only `prctl` is called, on memory made before the fork.
        unsafe {
            cmd.pre_exec(move || {
                let prog = libc::sock_fprog { len: program.len() as u16, filter: program.as_ptr() as *mut libc::sock_filter };
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 || libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog as *const libc::sock_fprog) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            })
        }
    }

    const PROGRAM: &str = "fn fib(n: int) -> int {\n    if n < 2 { return n }\n    return fib(n - 1) + fib(n - 2)\n}\nlet s = 0\nfor i in 0..200000 { s = s + i * 2 }\nprint(fib(24))\nprint(s)\n";

    /// The program run as a script: what it printed, and what it said.
    fn script(name: &str, held: bool, env: &[(&str, &str)]) -> (String, String) {
        let d = support::temp_dir(&format!("f119-jit-{}", name));
        std::fs::write(d.join("main.qwe"), PROGRAM).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_quillo"));
        cmd.args(["run", "main.qwe"]).current_dir(&d).env_remove("QUILLO_JIT").envs(env.iter().copied()).stdin(Stdio::null());
        if held {
            without_executable_memory(&mut cmd);
        }
        let out = cmd.output().unwrap();
        let (shown, said) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
        assert!(out.status.success(), "{}: {}\n{}", name, shown, said);
        (shown, said)
    }

    #[test]
    fn q1912_under_a_kernel_that_refuses_executable_memory_a_script_says_it_once_and_is_right() {
        let (shown, said) = script("held", true, &[]);
        assert_eq!(shown, "46368\n39999800000\n", "{}", said);
        assert_eq!(said.matches(SAID).count(), 1, "{}", said);
        assert_eq!(said.matches("executable memory").count(), 1, "{}", said);
        // With the JIT off at the start nothing is asked of the kernel, and nothing is said.
        let (shown, said) = script("held-off", true, &[("QUILLO_JIT", "0")]);
        assert_eq!(shown, "46368\n39999800000\n", "{}", said);
        assert!(!said.contains("executable memory"), "{}", said);
        // Not held: the same answers, and nothing said.
        let (shown, said) = script("free", false, &[]);
        assert_eq!(shown, "46368\n39999800000\n", "{}", said);
        assert!(!said.contains("executable memory"), "{}", said);
    }

    #[test]
    fn q1912_a_server_says_it_once_for_all_its_workers() {
        let d = support::temp_dir("f119-jit-server");
        std::fs::write(d.join("main.qwe"), "fn fib(n: int) -> int {\n    if n < 2 { return n }\n    return fib(n - 1) + fib(n - 2)\n}\nroute GET /compute = str(fib(22))\nroute GET /loop {\n    let s = 0\n    for i in 0..200000 { s = s + i * 2 }\n    return str(s)\n}\n").unwrap();
        let log = d.join("log");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_quillo"));
        cmd.args(["run", "main.qwe", "--port", "0", "--workers", "4"]).current_dir(&d).env_remove("QUILLO_JIT").env_remove("QUILLO_POLICY").stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&log).unwrap());
        let child = without_executable_memory(&mut cmd).spawn().unwrap();
        support::stop_with_tests(&child);
        let mut g = support::Guard::new(child);
        let port = support::port_in_log(&mut g.0, &log, std::time::Duration::from_secs(30));
        // Each worker meets the functions: requests at once, several times over.
        for _ in 0..4 {
            let threads: Vec<_> = (0..8).map(|i| std::thread::spawn(move || support::send(port, "GET", if i % 2 == 0 { "/compute" } else { "/loop" }, &[], "").body)).collect();
            for (i, t) in threads.into_iter().enumerate() {
                assert_eq!(t.join().unwrap(), if i % 2 == 0 { "17711" } else { "39999800000" });
            }
        }
        let said = std::fs::read_to_string(&log).unwrap();
        assert_eq!(said.matches(SAID).count(), 1, "{}", said);
    }
}
