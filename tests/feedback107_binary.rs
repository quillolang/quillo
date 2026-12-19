//! FEEDBACK107 slice B: `quillo build --binary` (Q-1582, Q-1585, Q-1588, Q-1589, Q-1590, Q-1591,
//! Q-1594, Q-1595, Q-1598; branch feedback107-109).

mod support;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

thread_local! {
    /// The folders this test made, removed when it ends (`Gone`), passed or failed.
    static MADE: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Removes the folders the test made: each holds binaries of tens of MB.
struct Gone;
impl Drop for Gone {
    fn drop(&mut self) {
        MADE.with(|m| {
            for d in m.borrow_mut().drain(..) {
                let _ = fs::remove_dir_all(&d);
            }
        });
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = support::temp_dir(name);
    MADE.with(|m| m.borrow_mut().push(d.clone()));
    d
}

fn bin_path() -> PathBuf {
    if let Ok(p) = std::env::var("QUILLO_TEST_BIN") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    PathBuf::from(env!("CARGO_BIN_EXE_quillo"))
}

/// Starts `cmd`. A binary a test just wrote can be held open for a moment by another test's fork,
/// and Linux then will not run it (ETXTBSY, 26): tried again, as cover_feedback27_35 does. CI's
/// Linux runner failed q1582_working_database_is_not_packed so on b56eba9, and
/// q1595_socket_mode_at_start_works, which started its server without this, on 12c31b3 (the
/// 0.8.26 release); the binary is the same.
fn spawn(cmd: &mut Command) -> std::process::Child {
    (0..100)
        .find_map(|_| match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
                None
            }
            r => Some(r),
        })
        .expect("start: the binary stayed busy")
        .expect("start")
}

/// Runs `cmd` to its end, killed after two minutes.
fn run(cmd: &mut Command) -> Output {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = spawn(cmd);
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let t2 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let s = child.wait().unwrap();
            panic!("process ran past its deadline ({:?})", s);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Output { status, stdout: t1.join().unwrap(), stderr: t2.join().unwrap() }
}

fn quillo(dir: &Path, args: &[&str]) -> Output {
    run(Command::new(bin_path()).args(args).current_dir(dir))
}

fn setup(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = tmp(&format!("f107b-{}", name));
    for (rel, body) in files {
        let full = dir.join(rel);
        if let Some(p) = full.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(&full, body).unwrap();
    }
    dir
}

fn so(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn se(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Builds `main.qwe` in `dir` into `dir/<name>` with `extra` options, asserting success.
fn build(dir: &Path, name: &str, extra: &[&str]) -> (PathBuf, Output) {
    let out = dir.join(name);
    let mut args = vec!["build", "main.qwe", "--binary", "-o", out.to_str().unwrap()];
    args.extend_from_slice(extra);
    let b = quillo(dir, &args);
    assert!(b.status.success(), "stdout={}\nstderr={}", so(&b), se(&b));
    (out, b)
}

/// Copies the binary into an empty folder of its own.
fn isolate(bin: &Path, name: &str) -> (PathBuf, PathBuf) {
    let run_dir = tmp(&format!("f107b-run-{}", name));
    let iso = run_dir.join(bin.file_name().unwrap());
    fs::copy(bin, &iso).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&iso, fs::Permissions::from_mode(0o755)).unwrap();
    }
    (run_dir, iso)
}

mod q1582_written_data_needs_a_seed {
    use super::*;

    const MAIN: &str = "db.open(\"app.db\")\ndb.exec(\"create table if not exists u (n text)\")\nif len(args()) > 0 {\n  db.exec(\"insert into u values (?)\", args()[0])\n}\nprint(\"rows=\" + str(len(db.query(\"select * from u\"))))\n";

    fn project(name: &str) -> PathBuf {
        let dir = setup(name, &[("main.qwe", MAIN)]);
        let r = quillo(&dir, &["run", "main.qwe", "--", "alice-argon2-hash"]);
        assert!(r.status.success(), "{}", se(&r));
        assert_eq!(so(&r).trim(), "rows=1");
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        dir
    }

    #[test]
    fn q1582_working_database_is_not_packed() {
        let _g = Gone;
        let dir = project("db");
        // A database here that the program opens: the build asks whether to ship it (review).
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", "app1"]);
        assert!(!b.status.success());
        assert!(
            se(&b).contains("quillo: `app.db` is a database the program opens, and a copy of it is here: `--binary` packs it only when told. Pass `--seed app.db` to ship this copy as the starting one (copied only where missing), or `--no-seed app.db` to start without it\n"),
            "{}",
            se(&b)
        );
        assert!(!dir.join("app1").exists());
        let (bin, b) = build(&dir, "app1", &["--no-seed", "app.db"]);
        assert!(
            so(&b).contains("  not packed, the program writes it: app.db (`--seed app.db` ships it as a starting copy)"),
            "{}",
            so(&b)
        );
        let (run_dir, iso) = isolate(&bin, "db");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert!(r.status.success(), "{}", se(&r));
        assert_eq!(so(&r).trim(), "rows=0", "the developer's rows must not ship");
        let shipped = fs::read(run_dir.join("app1.data/app.db")).unwrap();
        assert!(!shipped.windows(17).any(|w| w == b"alice-argon2-hash"));
    }

    #[test]
    fn q1582_seed_ships_the_database_but_not_its_wal() {
        let _g = Gone;
        let dir = project("seed");
        fs::write(dir.join("app.db-wal"), b"WAL-NOT-CHECKPOINTED").unwrap();
        fs::write(dir.join("app.db-shm"), b"shm").unwrap();
        let (bin, b) = build(&dir, "app2", &["--seed", "app.db"]);
        assert!(so(&b).contains("  data, copied only where missing: app.db\n"), "{}", so(&b));
        assert!(!so(&b).contains("not packed, the program writes it"), "{}", so(&b));
        assert!(
            se(&b).contains("`app.db-wal` holds writes not yet in `app.db`, and is not packed"),
            "{}",
            se(&b)
        );
        assert!(!so(&b).contains("app.db-wal") && !so(&b).contains("app.db-shm"), "{}", so(&b));
        let (run_dir, iso) = isolate(&bin, "seed");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert!(r.status.success(), "{}", se(&r));
        assert_eq!(so(&r).trim(), "rows=1");
        assert_ne!(fs::read(run_dir.join("app2.data/app.db-wal")).ok().as_deref(), Some(&b"WAL-NOT-CHECKPOINTED"[..]));
    }

    #[test]
    fn q1582_written_data_folder_is_not_packed() {
        let _g = Gone;
        let dir = setup(
            "datadir",
            &[
                ("main.qwe", "if len(args()) > 0 {\n  write_file(\"data/s.json\", args()[0])\n}\nprint(\"ok\")\n"),
                ("data/s.json", "{\"sess\":\"live-session-token\"}"),
            ],
        );
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let (bin, b) = build(&dir, "app3", &[]);
        assert!(so(&b).contains("  not packed, the program writes it: data/"), "{}", so(&b));
        let (run_dir, iso) = isolate(&bin, "datadir");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert!(r.status.success(), "{}", se(&r));
        assert!(run_dir.join("app3.data/data").is_dir(), "the writes folder is made empty");
        assert!(!run_dir.join("app3.data/data/s.json").exists(), "a session file must not ship");
    }

    /// A reference database the program only reads: never a binary that fails at its first
    /// query (review).
    #[test]
    fn q1582_read_only_reference_database_is_asked_for() {
        let _g = Gone;
        let dir = setup("refdb", &[("main.qwe", "db.open(\"data/ref.db\")\nprint(\"n=\" + str(len(db.query(\"select * from ref\"))))\n")]);
        // Made with a program of its own, as a developer would.
        fs::write(dir.join("mk.qwe"), "db.open(\"data/ref.db\")\ndb.exec(\"create table ref (n int)\")\ndb.exec(\"insert into ref values (1), (2)\")\n").unwrap();
        fs::create_dir_all(dir.join("data")).unwrap();
        let m = quillo(&dir, &["run", "mk.qwe"]);
        assert!(m.status.success(), "{}", se(&m));
        fs::remove_file(dir.join("mk.qwe")).unwrap();
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", "app"]);
        assert!(!b.status.success(), "{}", so(&b));
        assert!(se(&b).contains("Pass `--seed data/ref.db` to ship this copy as the starting one"), "{}", se(&b));
        let (bin, _) = build(&dir, "app", &["--seed", "data/ref.db"]);
        let (run_dir, iso) = isolate(&bin, "refdb");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "n=2", "{}", se(&r));
    }

    #[test]
    fn q1582_seed_must_exist_and_needs_binary() {
        let _g = Gone;
        let dir = project("seedmissing");
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "--seed", "missing.db"]);
        assert!(!b.status.success());
        assert!(se(&b).contains("`--seed missing.db`: no such file or folder in"), "{}", se(&b));
        let b = quillo(&dir, &["build", "main.qwe", "--seed", "app.db"]);
        assert!(!b.status.success());
        assert!(
            se(&b).contains("`-o`/`--output`, `--data`, `--target`, `--seed` and `--no-seed` require `--binary`"),
            "{}",
            se(&b)
        );
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "--seed", "app.db-wal"]);
        assert!(!b.status.success());
    }
}

mod q1585_runner_download {
    use super::*;

    fn cross() -> (&'static str, &'static str) {
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            ("linux-arm64", "aarch64-unknown-linux-gnu")
        } else {
            ("linux-x86_64", "x86_64-unknown-linux-gnu")
        }
    }

    fn build_with(dir: &Path, url: &str, cache: &Path, out: &str) -> Output {
        let (alias, _) = cross();
        run(Command::new(bin_path())
            .args(["build", "main.qwe", "--binary", "--target", alias, "-o", out])
            .env("QUILLO_RELEASE_URL", url)
            .env("QUILLO_RUNNER_CACHE", cache)
            .current_dir(dir))
    }

    #[test]
    fn q1585_plain_http_is_refused_except_on_this_machine() {
        let _g = Gone;
        let dir = setup("http", &[("main.qwe", "print(1)\n")]);
        let cache = tmp("f107b-runners-http");
        // A backslash before `@` is a `/` to an HTTP client: the host is `evil...` (review).
        for url in ["http://releases.example.invalid", "http://127.0.0.1@evil.example.invalid/x", "HTTP://10.0.0.1:80", "http://evil.example.invalid\\@localhost:1/x", "ftp://127.0.0.1/x"] {
            let b = build_with(&dir, url, &cache, "x");
            assert!(!b.status.success());
            assert!(
                se(&b).contains("`QUILLO_RELEASE_URL` must start with https:// (plain http:// is taken only for a mirror on this machine: 127.0.0.1, [::1] or localhost)"),
                "{}: {}",
                url,
                se(&b)
            );
            assert!(!se(&b).contains("evil"), "the address is not echoed: {}", se(&b));
        }
        // Loopback over http, and https anywhere, go on to the download (port 1: refused).
        for url in ["http://127.0.0.1:1", "http://localhost:1", "http://[::1]:1", "https://127.0.0.1:1"] {
            let b = build_with(&dir, url, &cache, "x");
            assert!(!b.status.success());
            assert!(se(&b).contains("downloading "), "{}: {}", url, se(&b));
        }
        // A password or token in the address is not echoed by a failed download (review).
        let b = build_with(&dir, "https://user:hunter2@127.0.0.1:1/rel?token=abc123", &cache, "x");
        assert!(!b.status.success());
        assert!(se(&b).contains("downloading https://127.0.0.1:1/rel"), "{}", se(&b));
        assert!(!se(&b).contains("hunter2") && !se(&b).contains("abc123") && !se(&b).contains("user:"), "{}", se(&b));
    }

    /// A mirror on loopback serving the archive and its hash, for `n` requests.
    fn mirror(tgz: Vec<u8>, asset: String, n: usize) -> (u16, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let sha = {
            use sha2::Digest;
            let d = sha2::Sha256::digest(&tgz);
            d.iter().map(|b| format!("{:02x}", b)).collect::<String>()
        };
        let h = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut served = 0;
            while served < n && Instant::now() < deadline {
                let Ok((mut s, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                served += 1;
                s.set_nonblocking(false).unwrap();
                s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                let mut buf = [0u8; 2048];
                let k = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..k]).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let body: Vec<u8> = if path == format!("/{}.sha256", asset) {
                    format!("{}  {}\n", sha, asset).into_bytes()
                } else if path == format!("/{}", asset) {
                    tgz.clone()
                } else {
                    Vec::new()
                };
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = s.write_all(&body);
            }
        });
        (port, h)
    }

    fn elf(machine: u16) -> Vec<u8> {
        let mut buf = vec![0u8; 4096];
        buf[0..4].copy_from_slice(b"\x7fELF");
        buf[4] = 2;
        buf[5] = 1;
        buf[6] = 1;
        buf[16..18].copy_from_slice(&2u16.to_le_bytes());
        buf[18..20].copy_from_slice(&machine.to_le_bytes());
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[24..32].copy_from_slice(&0x400000u64.to_le_bytes());
        buf[32..40].copy_from_slice(&64u64.to_le_bytes());
        buf[52..54].copy_from_slice(&64u16.to_le_bytes());
        buf[54..56].copy_from_slice(&56u16.to_le_bytes());
        buf[56..58].copy_from_slice(&1u16.to_le_bytes());
        buf[64..68].copy_from_slice(&1u32.to_le_bytes());
        buf[68..72].copy_from_slice(&5u32.to_le_bytes());
        buf[80..88].copy_from_slice(&0x400000u64.to_le_bytes());
        buf[88..96].copy_from_slice(&0x400000u64.to_le_bytes());
        buf[96..104].copy_from_slice(&4096u64.to_le_bytes());
        buf[104..112].copy_from_slice(&4096u64.to_le_bytes());
        buf[112..120].copy_from_slice(&0x1000u64.to_le_bytes());
        buf
    }

    fn tgz(content: &[u8]) -> Vec<u8> {
        let mut header = [0u8; 512];
        header[..6].copy_from_slice(b"quillo");
        header[100..108].copy_from_slice(b"0000755\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        header[124..136].copy_from_slice(format!("{:011o}\0", content.len()).as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let csum: u32 = header.iter().map(|&b| b as u32).sum();
        header[148..156].copy_from_slice(format!("{:06o}\0 ", csum).as_bytes());
        let mut tar = header.to_vec();
        tar.extend_from_slice(content);
        tar.extend(vec![0u8; (512 - content.len() % 512) % 512 + 1024]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn q1585_cache_is_never_written_through_a_symlink_and_is_private() {
        let _g = Gone;
        use std::os::unix::fs::PermissionsExt;
        let (_, triple) = cross();
        let machine = if triple.starts_with("aarch64") { 183u16 } else { 62u16 };
        let ver = env!("CARGO_PKG_VERSION");
        let asset = format!("quillo-v{}-{}.tar.gz", ver, triple);
        let dir = setup("cache-sym", &[("main.qwe", "print(1)\n")]);
        let cache = tmp("f107b-runners-sym");
        let tdir = cache.join(ver).join(triple);
        fs::create_dir_all(&tdir).unwrap();
        fs::set_permissions(&tdir, fs::Permissions::from_mode(0o700)).unwrap();
        let victim = dir.join("victim.txt");
        fs::write(&victim, "keep me").unwrap();
        // Links planted under every name a cache file has had.
        for name in ["quillo".to_string(), "quillo.sha256".to_string(), asset.clone(), format!("{}.sha256", asset)] {
            std::os::unix::fs::symlink(&victim, tdir.join(name)).unwrap();
        }
        let (port, h) = mirror(tgz(&elf(machine)), asset.clone(), 2);
        let b = build_with(&dir, &format!("http://127.0.0.1:{}", port), &cache, "out");
        h.join().unwrap();
        assert!(b.status.success(), "{}", se(&b));
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep me");
        let m = fs::symlink_metadata(tdir.join(&asset)).unwrap();
        assert!(m.is_file(), "the link is replaced by the cache's own file");
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(&tdir).unwrap().permissions().mode() & 0o777, 0o700);
        // The cache answers offline next time.
        let b2 = build_with(&dir, "http://127.0.0.1:1", &cache, "out2");
        assert!(b2.status.success(), "{}", se(&b2));
    }

    #[cfg(unix)]
    #[test]
    fn q1585_cache_others_can_write_is_not_used() {
        let _g = Gone;
        use std::os::unix::fs::PermissionsExt;
        let (_, triple) = cross();
        let machine = if triple.starts_with("aarch64") { 183u16 } else { 62u16 };
        let ver = env!("CARGO_PKG_VERSION");
        let asset = format!("quillo-v{}-{}.tar.gz", ver, triple);
        let dir = setup("cache-mode", &[("main.qwe", "print(1)\n")]);
        let cache = tmp("f107b-runners-mode");
        let (port, h) = mirror(tgz(&elf(machine)), asset.clone(), 2);
        let b = build_with(&dir, &format!("http://127.0.0.1:{}", port), &cache, "out");
        h.join().unwrap();
        assert!(b.status.success(), "{}", se(&b));
        let tdir = cache.join(ver).join(triple);
        // A cached file someone else could have written is not trusted: offline, the build fails.
        fs::set_permissions(tdir.join(&asset), fs::Permissions::from_mode(0o666)).unwrap();
        let b2 = build_with(&dir, "http://127.0.0.1:1", &cache, "out2");
        assert!(!b2.status.success());
        assert!(se(&b2).contains("downloading "), "{}", se(&b2));
        // A cache folder open to the group is not used at all, and said so.
        fs::set_permissions(tdir.join(&asset), fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&tdir, fs::Permissions::from_mode(0o770)).unwrap();
        let b3 = build_with(&dir, "http://127.0.0.1:1", &cache, "out3");
        assert!(!b3.status.success());
        assert!(se(&b3).contains("quillo: not using the runner cache: refusing data directory"), "{}", se(&b3));
    }
}

mod q1588_stale_list {
    use super::*;

    #[test]
    fn q1588_edited_file_list_deletes_nothing_outside() {
        let _g = Gone;
        let dir = setup("stale", &[("main.qwe", "print(\"v1\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "stale");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert!(r.status.success(), "{}", se(&r));
        let victims = tmp("f107b-victims");
        fs::write(victims.join("abs.txt"), "v").unwrap();
        fs::write(run_dir.join("rel.txt"), "v").unwrap();
        let data = run_dir.join("app.data");
        fs::write(data.join("mine.txt"), "v").unwrap();
        let list = data.join(".quillo-binary-files");
        let mut text = fs::read_to_string(&list).unwrap();
        text.push_str(&format!("{}\n../rel.txt\nsub/../../rel.txt\n.quillo-binary-sha256\n", victims.join("abs.txt").display()));
        fs::write(&list, text).unwrap();
        fs::write(data.join(".quillo-binary-sha256"), "stale\n").unwrap();
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert!(r.status.success(), "{}", se(&r));
        assert_eq!(so(&r).trim(), "v1");
        assert!(victims.join("abs.txt").exists(), "an absolute line must not delete");
        assert!(run_dir.join("rel.txt").exists(), "a `..` line must not delete");
        assert!(data.join("mine.txt").exists());
    }

    #[test]
    fn q1588_a_file_the_old_build_unpacked_is_still_removed() {
        let _g = Gone;
        let dir = setup("stale2", &[("main.qwe", "use \"old.qwe\"\nprint(o())\n"), ("old.qwe", "fn o() = \"old\"\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let r = run(Command::new(&bin).current_dir(&dir));
        assert!(r.status.success(), "{}", se(&r));
        assert!(dir.join("app.data/old.qwe").exists());
        fs::write(dir.join("main.qwe"), "print(\"new\")\n").unwrap();
        let (bin, _) = build(&dir, "app", &[]);
        let r = run(Command::new(&bin).current_dir(&dir));
        assert_eq!(so(&r).trim(), "new");
        assert!(!dir.join("app.data/old.qwe").exists());
    }
}

#[cfg(unix)]
mod q1589_data_folder {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn q1589_world_writable_ancestor_is_refused_every_start() {
        let _g = Gone;
        let dir = setup("anc", &[("main.qwe", "print(\"ran\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let shared = dir.join("shared");
        let data = shared.join("mine");
        fs::create_dir_all(&data).unwrap();
        fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
        // First start, with a safe parent: unpacks.
        let r = run(Command::new(&bin).args(["--data", data.to_str().unwrap()]));
        assert_eq!(so(&r).trim(), "ran", "{}", se(&r));
        // The existing folder is checked again once its parent is opened to everyone.
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
        let r = run(Command::new(&bin).args(["--data", data.to_str().unwrap()]));
        assert!(!r.status.success());
        assert!(
            se(&r).contains("writable by everyone without the sticky bit (mode 0777), so another user could replace it"),
            "{}",
            se(&r)
        );
        // Sticky (as /tmp is) and group-shared (as /srv/app 2775 or /opt/homebrew 0775) pass.
        for mode in [0o1777, 0o775] {
            fs::set_permissions(&shared, fs::Permissions::from_mode(mode)).unwrap();
            let r = run(Command::new(&bin).args(["--data", data.to_str().unwrap()]));
            assert_eq!(so(&r).trim(), "ran", "mode {:o}: {}", mode, se(&r));
        }
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A relative `--data` given at build time is found from the working folder, as af1a85c
    /// found it (the coordinator's decision, second review): an upgrade keeps the data of the
    /// folder it was started from, and nothing is made beside the binary.
    #[test]
    fn q1589_baked_relative_data_upgrade_keeps_the_working_folder() {
        let _g = Gone;
        let dir = setup("baked", &[("main.qwe", "print(read_file(\"data/seed.txt\"))\n"), ("data/seed.txt", "seed-v1")]);
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let bindir = tmp("f107b-baked-bin");
        let bin = bindir.join("app");
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "--data", "appdata", "-o", bin.to_str().unwrap()]);
        assert!(b.status.success(), "{}", se(&b));
        let wd = tmp("f107b-baked-wd");
        let r = run(Command::new(&bin).current_dir(&wd));
        assert_eq!(so(&r).trim(), "seed-v1", "{}", se(&r));
        fs::write(wd.join("appdata/data/seed.txt"), "user-data").unwrap();
        // The upgrade.
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "--data", "appdata", "-o", bin.to_str().unwrap()]);
        assert!(b.status.success(), "{}", se(&b));
        let r = run(Command::new(&bin).current_dir(&wd));
        assert_eq!(so(&r).trim(), "user-data", "{}", se(&r));
        assert!(se(&r).is_empty(), "nothing to say: {}", se(&r));
        assert!(!bindir.join("appdata").exists(), "nothing made beside the binary");
    }

    /// A `current -> releases/<id>` layout: each release keeps the service's one folder.
    #[cfg(unix)]
    #[test]
    fn q1589_current_link_layout_keeps_one_data_folder() {
        let _g = Gone;
        let dir = setup("link", &[("main.qwe", "print(read_file(\"data/n.txt\"))\n"), ("data/n.txt", "first")]);
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let root = tmp("f107b-link-root");
        let srv = root.join("srv");
        fs::create_dir_all(&srv).unwrap();
        for rel in ["r1", "r2"] {
            fs::create_dir_all(root.join("releases").join(rel)).unwrap();
            let out = root.join("releases").join(rel).join("app");
            let b = quillo(&dir, &["build", "main.qwe", "--binary", "--data", "appdata", "-o", out.to_str().unwrap()]);
            assert!(b.status.success(), "{}", se(&b));
            let _ = fs::remove_file(root.join("current"));
            std::os::unix::fs::symlink(root.join("releases").join(rel), root.join("current")).unwrap();
            let r = run(Command::new(root.join("current/app")).current_dir(&srv));
            // r2 ships "second" as its seed: the service's own "kept" must win.
            assert_eq!(so(&r).trim(), if rel == "r1" { "first" } else { "kept" }, "{}: {}", rel, se(&r));
            assert!(se(&r).is_empty(), "{}: {}", rel, se(&r));
            if rel == "r1" {
                fs::write(srv.join("appdata/data/n.txt"), "kept").unwrap();
                fs::write(dir.join("data/n.txt"), "second").unwrap();
            }
        }
        assert!(!root.join("releases/r1/appdata").exists() && !root.join("releases/r2/appdata").exists());
    }

    /// A binary in a folder it cannot write, started from its service's folder, starts.
    #[cfg(unix)]
    #[test]
    fn q1589_read_only_binary_folder_starts() {
        use std::os::unix::fs::PermissionsExt;
        let _g = Gone;
        let dir = setup("robin", &[("main.qwe", "print(\"ran\")\n")]);
        let bindir = tmp("f107b-robin-bin");
        let bin = bindir.join("app");
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "--data", "appdata", "-o", bin.to_str().unwrap()]);
        assert!(b.status.success(), "{}", se(&b));
        // Writable again when the test ends, passed or failed, so that `Gone` can remove it.
        struct Writable(PathBuf);
        impl Drop for Writable {
            fn drop(&mut self) {
                let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
            }
        }
        fs::set_permissions(&bindir, fs::Permissions::from_mode(0o555)).unwrap();
        let _w = Writable(bindir.clone());
        let wd = tmp("f107b-robin-wd");
        let r = run(Command::new(&bin).current_dir(&wd));
        assert_eq!(so(&r).trim(), "ran", "{}", se(&r));
        assert!(wd.join("appdata/.quillo-binary-sha256").is_file());
    }

    /// A health check run from the binary's own folder makes a folder there, and the service
    /// started from its folder goes on as before.
    #[test]
    fn q1589_a_run_from_the_binary_folder_leaves_the_service_alone() {
        let _g = Gone;
        let dir = setup("health", &[("main.qwe", "print(\"ran\")\n")]);
        let bindir = tmp("f107b-health-bin");
        let bin = bindir.join("app");
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "--data", "appdata", "-o", bin.to_str().unwrap()]);
        assert!(b.status.success(), "{}", se(&b));
        let wd = tmp("f107b-health-wd");
        for cwd in [&wd, &bindir, &wd] {
            let r = run(Command::new(&bin).current_dir(cwd));
            assert_eq!(so(&r).trim(), "ran", "{}: {}", cwd.display(), se(&r));
            assert!(se(&r).is_empty(), "{}", se(&r));
        }
        assert!(wd.join("appdata").is_dir() && bindir.join("appdata").is_dir());
    }

    #[test]
    fn q1589_own_tmpdir_and_tmpdir_root_still_work() {
        let _g = Gone;
        let dir = setup("tmpdir", &[("main.qwe", "print(\"ran\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let r = run(Command::new(&bin).env("TMPDIR", "/").current_dir(&dir));
        assert_eq!(so(&r).trim(), "ran", "{}", se(&r));
        let r = run(Command::new(&bin).args(["--data", "/tmp"]));
        assert!(!r.status.success());
        assert!(se(&r).contains("/tmp"), "{}", se(&r));
    }
}

mod q1590_output_path {
    use super::*;

    fn project(name: &str) -> PathBuf {
        let dir = setup(
            name,
            &[("main.qwe", "print(read_file(\"assets/logo.txt\"))\n"), ("assets/logo.txt", "LOGO")],
        );
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        dir
    }

    #[test]
    fn q1590_sources_and_settings_are_refused_whatever_the_case() {
        let _g = Gone;
        let dir = project("o");
        let before = fs::read(dir.join("main.qwe")).unwrap();
        for o in ["main.qwe", "MAIN.qwe", "Main.QWE", "quillo.confirmed", "QUILLO.CONFIRMED", "quillo.policy", ".env", ".ENV.production", ".envrc", "tests/x.qwe", "lib.qwer"] {
            let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", o]);
            assert!(!b.status.success(), "-o {}", o);
            assert!(
                se(&b).contains(&format!("refusing `-o {}`: the binary would replace a program source or setting; name another file", o)),
                "{}",
                se(&b)
            );
        }
        assert_eq!(fs::read(dir.join("main.qwe")).unwrap(), before);
        assert!(!dir.join(".env").exists() && !dir.join("tests").exists());
    }

    /// `-o app.db` replaced the working database (review): a path the program writes, and any
    /// file that is not an earlier binary, are refused; an earlier build is replaced.
    #[test]
    fn q1590_written_paths_and_other_files_are_refused() {
        let _g = Gone;
        let dir = setup("o4", &[("main.qwe", "db.open(\"app.db\")\nprint(1)\n"), ("notes.txt", "mine")]);
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        for o in ["app.db", "APP.DB"] {
            let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", o]);
            assert!(!b.status.success());
            assert!(se(&b).contains(&format!("refusing `-o {}`: the program writes `", o)), "{}", se(&b));
        }
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", "notes.txt"]);
        assert!(!b.status.success());
        assert!(
            se(&b).contains("refusing `-o notes.txt`: it is a file that is not a Quillo binary; name another file, or remove it first"),
            "{}",
            se(&b)
        );
        assert_eq!(fs::read_to_string(dir.join("notes.txt")).unwrap(), "mine");
        let (_, _) = build(&dir, "app", &[]);
        let (_, _) = build(&dir, "app", &[]);
    }

    #[test]
    fn q1590_a_packed_file_is_refused() {
        let _g = Gone;
        let dir = project("o2");
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", "assets/logo.txt"]);
        assert!(!b.status.success());
        assert!(
            se(&b).contains("refusing `-o assets/logo.txt`: it is `assets/logo.txt`, which the binary packs; name another file"),
            "{}",
            se(&b)
        );
        // On a case-folding file system (APFS, NTFS), another spelling is the same file.
        if dir.join("ASSETS/LOGO.TXT").exists() {
            let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", "ASSETS/LOGO.TXT"]);
            assert!(!b.status.success());
            assert!(se(&b).contains("it is `assets/logo.txt`, which the binary packs"), "{}", se(&b));
        }
        assert_eq!(fs::read_to_string(dir.join("assets/logo.txt")).unwrap(), "LOGO");
    }

    #[test]
    fn q1590_folder_output_and_default_name_beside_a_folder() {
        let _g = Gone;
        let parent = setup("o3", &[("myapp/main.qwe", "print(\"hi\")\n")]);
        let b = quillo(&parent, &["build", "myapp/main.qwe", "--binary", "-o", "myapp"]);
        assert!(!b.status.success());
        assert!(se(&b).contains("`-o myapp` is a folder; name the file to write, as `-o myapp/app`"), "{}", se(&b));
        let b = quillo(&parent, &["build", "myapp/main.qwe", "--binary"]);
        assert!(b.status.success(), "{}", se(&b));
        assert!(so(&b).starts_with("built binary myapp.bin "), "{}", so(&b));
        assert!(parent.join("myapp.bin").is_file() && parent.join("myapp").is_dir());
        let left: Vec<_> = fs::read_dir(&parent)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(left.is_empty(), "temp files left: {:?}", left);
        let r = run(Command::new(parent.join("myapp.bin")).current_dir(&parent));
        assert_eq!(so(&r).trim(), "hi", "{}", se(&r));
        assert!(parent.join("myapp.data").is_dir());
    }
}

mod q1591_secret_names {
    use super::*;

    #[test]
    fn q1591_secret_looking_files_stay_out_whatever_their_case() {
        let _g = Gone;
        let files: &[(&str, &str)] = &[
            ("main.qwe", "fn load(name) = read_file(\"config/\" + name)\nprint(load(\"logo.txt\"))\n"),
            ("config/logo.txt", "LOGO"),
            ("config/id_badge.svg", "<svg/>"),
            ("config/travel-journal.md", "# trip"),
            ("config/.ENV", "A=1"),
            ("config/.Env.production", "A=1"),
            ("config/.envrc", "export A=1"),
            ("config/server.key", "KEY"),
            ("config/cert.PEM", "PEM"),
            ("config/id_rsa", "RSA"),
            ("config/.pgpass", "h:5432:*:u:p"),
            ("config/credentials.json", "{}"),
            ("config/.aws/credentials", "[default]"),
            ("config/.ssh/config", "Host x"),
            ("config/.netrc", "machine x"),
            // Missed before the review:
            ("config/secrets.json", "{}"),
            ("config/terraform.tfstate", "{}"),
            ("config/.yarnrc.yml", "npmAuthToken: x"),
            ("config/.cargo/credentials.toml", "token = x"),
            ("config/vault.kdbx", "x"),
            ("config/.vault-token", "x"),
            ("config/server.key.bak", "KEY"),
            // Dropped before the review, and public:
            ("config/.gitkeep", ""),
            ("config/.github/workflows/ci.yml", "on: push"),
            ("config/.gitignore", "x"),
        ];
        let dir = setup("secrets", files);
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let (bin, b) = build(&dir, "app", &[]);
        for s in ["config/.ENV", "config/.envrc", "config/server.key", "config/id_rsa", "config/.pgpass", "config/credentials.json", "config/.aws", "config/.ssh"] {
            assert!(se(&b).contains(&format!("quillo: not packed, looks like a secret: {}", s)), "{}: {}", s, se(&b));
        }
        let (run_dir, iso) = isolate(&bin, "secrets");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "LOGO", "{}", se(&r));
        let data = run_dir.join("app.data/config");
        for keep in ["logo.txt", "id_badge.svg", "travel-journal.md"] {
            assert!(data.join(keep).is_file(), "{} must ship", keep);
        }
        for keep in [".gitkeep", ".github/workflows/ci.yml", ".gitignore"] {
            assert!(data.join(keep).is_file(), "{} must ship", keep);
        }
        assert!(
            se(&b).contains("quillo: not packed, looks like a secret: config/server.key (name the file itself in `quillo.confirmed`, or pass `--seed config/server.key`, to ship it)\n"),
            "{}",
            se(&b)
        );
        for gone in [".ENV", ".Env.production", ".envrc", "server.key", "cert.PEM", "id_rsa", ".pgpass", "credentials.json", ".aws", ".ssh", ".netrc", "secrets.json", "terraform.tfstate", ".yarnrc.yml", ".cargo/credentials.toml", "vault.kdbx", ".vault-token", "server.key.bak"] {
            assert!(fs::symlink_metadata(data.join(gone)).is_err(), "{} must not ship", gone);
        }
    }

    /// A certificate the program reads by its name, and a Keynote file named with `--seed`, ship
    /// with a warning; a `.env` the program names does not (review).
    #[test]
    fn q1591_a_named_file_overrides_the_filter_with_a_warning() {
        let _g = Gone;
        let dir = setup(
            "named",
            &[
                ("main.qwe", "print(read_file(\"certs/ca.pem\"))\n"),
                ("certs/ca.pem", "PUBLIC CA"),
                ("talks/talk.key", "KEYNOTE"),
            ],
        );
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let (bin, b) = build(&dir, "app", &["--seed", "talks/talk.key"]);
        assert!(se(&b).contains("quillo: packed although it looks like a secret, as `quillo.confirmed` names it: certs/ca.pem\n"), "{}", se(&b));
        assert!(se(&b).contains("quillo: packed although it looks like a secret, as `--seed` names it: talks/talk.key\n"), "{}", se(&b));
        let (run_dir, iso) = isolate(&bin, "named");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r), "PUBLIC CA\n", "{}", se(&r));
        assert_eq!(fs::read_to_string(run_dir.join("app.data/talks/talk.key")).unwrap(), "KEYNOTE");
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", "app2", "--seed", ".env"]);
        assert!(!b.status.success());
    }

    #[test]
    fn q1591_a_confirmed_git_folder_is_refused() {
        let _g = Gone;
        let dir = setup(
            "git",
            &[("main.qwe", "fn load(name) = read_file(\".git/\" + name)\nprint(load(\"HEAD\"))\n"), (".git/HEAD", "ref: refs/heads/main\n")],
        );
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let b = quillo(&dir, &["build", "main.qwe", "--binary", "-o", "app"]);
        assert!(!b.status.success(), "{}", so(&b));
        assert!(
            se(&b).contains("in `quillo.confirmed`: a `.git` folder is never packed into a `--binary`"),
            "{}",
            se(&b)
        );
    }
}

mod q1594_test_fns {
    use super::*;

    const MAIN: &str = "let test = \"test fn inside a string\"\nprint(test)\n\ntest fn \"uses a secret\" () {\n  let key = \"sk_live_STRIPPED_123\"\n  assert(len(key) > 0)\n}\n\ntest fn plain() {\n  assert(1 == 1)\n}\nprint(\"after line 13\")\n";

    #[test]
    fn q1594_test_fns_are_blanked_lines_kept() {
        let _g = Gone;
        let dir = setup("tfn", &[("main.qwe", MAIN), ("lib.qwe", "fn f() = 2\ntest fn \"lib test\" () {\n  assert(f() == 2) // LIB_SECRET\n}\n")]);
        fs::write(dir.join("main.qwe"), format!("use \"lib.qwe\"\n{}print(f())\n", MAIN)).unwrap();
        let (bin, b) = build(&dir, "app", &[]);
        assert!(so(&b).contains("  left out of the packed sources: 3 `test fn`s\n"), "{}", so(&b));
        let (run_dir, iso) = isolate(&bin, "tfn");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert!(r.status.success(), "{}", se(&r));
        assert_eq!(so(&r), "test fn inside a string\nafter line 13\n2\n");
        let shipped = fs::read_to_string(run_dir.join("app.data/main.qwe")).unwrap();
        let source = fs::read_to_string(dir.join("main.qwe")).unwrap();
        assert!(!shipped.contains("sk_live_STRIPPED_123") && !shipped.contains("plain()"));
        assert_eq!(shipped.lines().count(), source.lines().count());
        for (a, b) in shipped.lines().zip(source.lines()) {
            if !b.contains("test fn") && !b.contains("assert") && !b.contains("key") && b != "}" {
                assert_eq!(a, b, "a line outside the tests is kept as written");
            }
        }
        assert!(shipped.contains("let test = \"test fn inside a string\"\nprint(test)\n"));
        assert!(shipped.contains("\nprint(\"after line 13\")\n"));
        let lib = fs::read_to_string(run_dir.join("app.data/lib.qwe")).unwrap();
        assert!(!lib.contains("LIB_SECRET") && lib.starts_with("fn f() = 2\n") && lib.lines().count() == 4);
    }

    /// Only the tests' own text is blanked: CRLF endings, a byte-order mark and a `#!` line stay
    /// (review).
    #[test]
    fn q1594_line_endings_bom_and_shebang_are_kept() {
        let _g = Gone;
        let src = "\u{FEFF}#!/usr/bin/env quillo\r\nprint(1)\r\ntest fn t() {\r\n  assert(1 == 1) // é\r\n}\r\nprint(2)\r\n";
        let dir = setup("tfn3", &[("main.qwe", src)]);
        let (bin, b) = build(&dir, "app", &[]);
        assert!(so(&b).contains("  left out of the packed sources: 1 `test fn`\n"), "{}", so(&b));
        let r = run(Command::new(&bin).current_dir(&dir));
        assert_eq!(so(&r), "1\n2\n", "{}", se(&r));
        let shipped = fs::read_to_string(dir.join("app.data/main.qwe")).unwrap();
        let blank = format!("{}\r\n{}\r\n{}", " ".repeat(13), " ".repeat(21), " ");
        assert_eq!(shipped, format!("\u{FEFF}#!/usr/bin/env quillo\r\nprint(1)\r\n{}\r\nprint(2)\r\n", blank));
    }

    #[test]
    fn q1594_a_file_without_test_fns_ships_byte_for_byte() {
        let _g = Gone;
        let src = "let test = 1 // test fn in a comment\nlet s = \"test fn x() { }\"\nprint(test)\nprint(s)\n";
        let dir = setup("tfn2", &[("main.qwe", src)]);
        let (bin, b) = build(&dir, "app", &[]);
        assert!(!so(&b).contains("left out of the packed sources"), "{}", so(&b));
        let r = run(Command::new(&bin).current_dir(&dir));
        assert_eq!(so(&r), "1\ntest fn x() { }\n", "{}", se(&r));
        assert_eq!(fs::read_to_string(dir.join("app.data/main.qwe")).unwrap(), src);
    }
}

mod q1595_launch_marker {
    use super::*;

    #[test]
    fn q1595_environment_marker_runs_nothing_else_and_program_sees_none() {
        let _g = Gone;
        let dir = setup("marker", &[("main.qwe", "print(\"marker=\" + str(env(\"QUILLO_BINARY_CHILD\")) + \" args=\" + str(len(args())))\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "marker");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "marker=null args=0", "{}", se(&r));
        let data = run_dir.join("app.data");
        let names: Vec<String> = fs::read_dir(&data).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(!names.iter().any(|n| n.starts_with(".quillo-binary-child-")), "the token is used up: {:?}", names);

        fs::write(run_dir.join("evil.qwe"), "print(\"EVIL\")\n").unwrap();
        let sha = fs::read_to_string(data.join(".quillo-binary-sha256")).unwrap();
        let r = run(Command::new(&iso)
            .env("QUILLO_BINARY_CHILD", sha.trim())
            .args(["run", run_dir.join("evil.qwe").to_str().unwrap()])
            .current_dir(&run_dir));
        assert!(!so(&r).contains("EVIL"), "{}", so(&r));
    }

    #[test]
    fn q1595_forged_argv_marker_is_refused() {
        let _g = Gone;
        let dir = setup("marker2", &[("main.qwe", "print(\"main\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "marker2");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "main", "{}", se(&r));
        let data = run_dir.join("app.data");
        fs::write(run_dir.join("evil.qwe"), "print(\"EVIL\")\n").unwrap();
        let token = "0123456789abcdef0123456789abcdef";
        // A token with no file, one for another program path, and one for evil.qwe.
        fs::write(data.join(format!(".quillo-binary-child-{}", "f".repeat(32))), "x").ok();
        for args in [
            vec![format!("--quillo-binary-child={}", token), "run".into(), data.join("main.qwe").to_string_lossy().into_owned()],
            vec![format!("--quillo-binary-child={}", "f".repeat(32)), "run".into(), data.join("main.qwe").to_string_lossy().into_owned()],
            vec![format!("--quillo-binary-child={}", token), "run".into(), run_dir.join("evil.qwe").to_string_lossy().into_owned()],
            vec!["--quillo-binary-child=".into(), "run".into(), "evil.qwe".into()],
        ] {
            let r = run(Command::new(&iso).args(&args).current_dir(&run_dir));
            assert!(!r.status.success(), "{:?}", args);
            assert!(!so(&r).contains("EVIL") && !so(&r).contains("main"), "{:?}: {}", args, so(&r));
            assert!(
                se(&r).contains("quillo: this binary was started with a launch marker it did not issue; run it without one"),
                "{:?}: {}",
                args,
                se(&r)
            );
        }
    }
}

mod q1595_forged_folder {
    use super::*;

    /// The same user makes a 0700 folder with the hash file copied (the hash is readable in the
    /// binary), a token of their own and a main.qwe of their own: refused, as the code is not
    /// the payload's (review).
    #[cfg(unix)]
    #[test]
    fn q1595_folder_with_other_code_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let _g = Gone;
        let dir = setup("forge", &[("main.qwe", "print(\"main\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "forge");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "main", "{}", se(&r));
        let sha = fs::read_to_string(run_dir.join("app.data/.quillo-binary-sha256")).unwrap();
        let fake = run_dir.join("fake");
        fs::create_dir_all(&fake).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(fake.join(".quillo-binary-sha256"), &sha).unwrap();
        let token = "0123456789abcdef0123456789abcdef";
        fs::write(fake.join(format!(".quillo-binary-child-{}", token)), sha.trim()).unwrap();
        fs::write(fake.join("main.qwe"), "print(\"EVIL\")\n").unwrap();
        let fake = fs::canonicalize(&fake).unwrap();
        let r = run(Command::new(&iso)
            .args([format!("--quillo-binary-child={}{}", token, fake.display()), "run".into(), fake.join("main.qwe").display().to_string()])
            .current_dir(&run_dir));
        assert!(!r.status.success());
        assert!(!so(&r).contains("EVIL"), "{}", so(&r));
        assert!(se(&r).contains("launch marker it did not issue"), "{}", se(&r));
    }

    /// Tokens a killed start left behind are removed at the next launch; a fresh one stays.
    #[test]
    fn q1595_stale_tokens_are_removed() {
        let _g = Gone;
        let dir = setup("stale-tok", &[("main.qwe", "print(\"main\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "stale-tok");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "main", "{}", se(&r));
        let data = run_dir.join("app.data");
        let old = data.join(format!(".quillo-binary-child-{}", "a".repeat(32)));
        let fresh = data.join(format!(".quillo-binary-child-{}", "b".repeat(32)));
        fs::write(&old, "x").unwrap();
        fs::write(&fresh, "x").unwrap();
        let f = fs::File::options().write(true).open(&old).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600)).unwrap();
        drop(f);
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "main", "{}", se(&r));
        assert!(!old.exists(), "an hour-old token is removed");
        assert!(fresh.exists(), "a token being used now is not");
    }
}

mod q1595_start_options {
    use super::*;

    /// Only the options of where and how it listens, its limits and its log are taken at start;
    /// `--with` ran a shell command, and `--env-file`, `--policy` and the rest widened what a
    /// binary someone may only run does (second review).
    #[test]
    fn q1595_start_options_are_an_allowlist() {
        let _g = Gone;
        let dir = setup("opts", &[("main.qwe", "print(\"args=\" + str(args()))\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "opts");
        let pwned = run_dir.join("pwned");
        let with = format!("touch {}", pwned.display());
        for args in [
            vec!["--with", with.as_str()],
            vec!["--env-file", "x.env"],
            vec!["--policy", "p.policy"],
            vec!["--allow-path", "/"],
            vec!["--program-root", "/"],
            vec!["--as-service"],
            vec!["--register", "http://127.0.0.1:1"],
            vec!["--join", "http://127.0.0.1:1"],
            vec!["--watch"],
            vec!["--policy=p.policy"],
        ] {
            let r = run(Command::new(&iso).args(&args).current_dir(&run_dir));
            assert!(!r.status.success(), "{:?}", args);
            let name = args[0].split('=').next().unwrap();
            assert!(
                se(&r).contains(&format!("quillo: this binary does not take `{}` at start: it takes --data and --port, --host,", name)),
                "{:?}: {}",
                args,
                se(&r)
            );
            assert!(!so(&r).contains("args="), "{:?}", args);
        }
        assert!(!pwned.exists(), "--with must not run");
        let r = run(Command::new(&iso).args(["run", "evil.qwe"]).current_dir(&run_dir));
        assert!(se(&r).contains("this binary does not take `run` at start: the program's own arguments go after `--`, as `-- run`"), "{}", se(&r));
        // What it takes: listening, limits and log options, and the program's own after `--`,
        // `--with` among them.
        let r = run(Command::new(&iso)
            .args(["--log", "off", "--max-memory=64MB", "--drain", "1s", "--workers", "2", "--", "a", "--with", "b"])
            .current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "args=[\"a\", \"--with\", \"b\"]", "{}", se(&r));
        let r = run(Command::new(&iso).args(["--port"]).current_dir(&run_dir));
        assert!(se(&r).contains("quillo: `--port` needs a value"), "{}", se(&r));
    }

    /// A server binary started in the background, killed when the test ends.
    struct Served(std::process::Child);
    impl Drop for Served {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Waits up to 30 s for `ready`.
    fn until(mut ready: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if ready() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Options given at build time still apply: they are the payload's, not the caller's. A
    /// baked `--port` is where it listens.
    #[test]
    fn q1595_baked_options_still_apply() {
        let _g = Gone;
        let port = support::free_port();
        let dir = setup("baked-opts", &[("main.qwe", "route GET / = \"baked\"\n")]);
        let (bin, _) = build(&dir, "app", &["--port", &port.to_string(), "--max-memory", "64MB"]);
        let (run_dir, iso) = isolate(&bin, "baked-opts");
        let _s = Served(spawn(Command::new(&iso).args(["--drain", "1s"]).current_dir(&run_dir).stdout(Stdio::null()).stderr(Stdio::null())));
        assert!(until(|| support::listening(port)), "not listening on the baked port {}", port);
        assert_eq!(support::send(port, "GET", "/", &[], "").body, "baked");
    }

    /// Start options af1a85c's binaries took and the hosting chapter shows still work:
    /// `--listen unix:` with `--socket-mode` (final review).
    #[cfg(unix)]
    #[test]
    fn q1595_socket_mode_at_start_works() {
        use std::os::unix::fs::PermissionsExt;
        let _g = Gone;
        let dir = setup("sock", &[("main.qwe", "route GET / = \"sock\"\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "sock");
        let sock = run_dir.join("s.sock");
        let listen = format!("unix:{}", sock.display());
        let _s = Served(spawn(Command::new(&iso)
            .args(["--listen", listen.as_str(), "--socket-mode", "660", "--trust-proxy", "127.0.0.1"])
            .current_dir(&run_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())));
        assert!(until(|| sock.exists()), "no socket at {}", sock.display());
        assert_eq!(fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o660);
    }

    /// `--help` prints the usage, as it did, and is not refused (final review).
    #[test]
    fn q1595_help_prints_the_usage() {
        let _g = Gone;
        let dir = setup("help", &[("main.qwe", "print(\"PROGRAM-RAN\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        for h in ["--help", "-h"] {
            let r = run(Command::new(&bin).arg(h).current_dir(&dir));
            assert!(r.status.success(), "{}: {}", h, se(&r));
            assert!(so(&r).contains("\nusage:\n"), "{}: {}", h, so(&r));
            assert!(!so(&r).contains("PROGRAM-RAN"), "{}", so(&r));
        }
    }
}

mod q1589_foreign_folders {
    use super::*;

    /// `--data` at a folder that holds files and is no unpack (someone's own; under sudo,
    /// `/etc`): refused, nothing in it replaced and nothing run (final review).
    #[test]
    fn q1589_non_empty_folder_without_unpack_is_refused() {
        let _g = Gone;
        let dir = setup("foreign", &[("main.qwe", "print(\"packed\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let theirs = tmp("f107b-foreign-theirs");
        fs::write(theirs.join("main.qwe"), "print(\"theirs\")\n").unwrap();
        fs::write(theirs.join("notes.txt"), "mine").unwrap();
        let r = run(Command::new(&bin).args(["--data", theirs.to_str().unwrap()]).current_dir(&dir));
        assert!(!r.status.success());
        assert!(
            se(&r).contains(&format!("refusing data directory `{}`: it holds files and is not a folder this binary unpacked into (no `.quillo-binary-sha256`); name an empty or new folder with `--data`", theirs.display())),
            "{}",
            se(&r)
        );
        assert!(!so(&r).contains("packed") && !so(&r).contains("theirs"));
        assert_eq!(fs::read_to_string(theirs.join("main.qwe")).unwrap(), "print(\"theirs\")\n");
        assert_eq!(fs::read_to_string(theirs.join("notes.txt")).unwrap(), "mine");
        // A baked `--data .` started from a folder of files: the same.
        let (bin2, _) = build(&dir, "app2", &["--data", "."]);
        let r = run(Command::new(&bin2).current_dir(&theirs));
        assert!(!r.status.success());
        assert!(se(&r).contains("it holds files and is not a folder this binary unpacked into"), "{}", se(&r));
        // An empty folder, and the binary's own unpack, still work.
        let empty = tmp("f107b-foreign-empty");
        for _ in 0..2 {
            let r = run(Command::new(&bin).args(["--data", empty.to_str().unwrap()]).current_dir(&dir));
            assert_eq!(so(&r).trim(), "packed", "{}", se(&r));
        }
    }

    /// Run by sudo (SUDO_UID set), a data folder whose folders above are root's or this user's
    /// starts as before. (The refusal, a folder above owned by another user, needs one to exist
    /// that this user can write under, which a test cannot make without root.)
    #[cfg(unix)]
    #[test]
    fn q1589_sudo_strict_ancestors_pass_for_a_normal_layout() {
        let _g = Gone;
        let dir = setup("sudo", &[("main.qwe", "print(\"ran\")\n")]);
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "sudo");
        let r = run(Command::new(&iso).env("SUDO_UID", "0").current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "ran", "{}", se(&r));
    }
}

mod q1595_split_services {
    use super::*;

    /// A `--split` binary starts its service as the same executable: the service is given a
    /// marker of its own, where the inherited variable used to let it through.
    #[test]
    fn q1595_split_service_starts_inside_a_binary() {
        let _g = Gone;
        let port = support::free_port();
        let dir = setup(
            "split",
            &[("main.qwe", "service shop = \"shop.qwe\"\nroute GET /buy = shop.buy()\n"), ("shop.qwe", "server fn buy() {\n  return \"bought\"\n}\n")],
        );
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let (bin, _) = build(&dir, "app", &["--split", "--port", &port.to_string()]);
        let (run_dir, iso) = isolate(&bin, "split");
        let child = spawn(Command::new(&iso).current_dir(&run_dir).stdout(Stdio::null()).stderr(Stdio::null()));
        struct Kill(std::process::Child);
        impl Drop for Kill {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let _k = Kill(child);
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut body = String::new();
        while Instant::now() < deadline {
            if support::listening(port) {
                body = support::send(port, "GET", "/buy", &[], "").body;
                if body == "bought" {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(body, "bought");
        let left: Vec<String> = fs::read_dir(run_dir.join("app.data"))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".quillo-binary-child-"))
            .collect();
        assert!(left.is_empty(), "tokens left: {:?}", left);
    }
}

mod q1598_unpack_names {
    use super::*;

    #[test]
    fn q1598_files_sharing_a_stem_unpack_and_leave_no_temp_files() {
        let _g = Gone;
        let dir = setup(
            "stem",
            &[("main.qwe", "print(read_file(\"web/main.css\") + read_file(\"web/main.txt\"))\n"), ("web/main.css", "a"), ("web/main.txt", "b")],
        );
        let c = quillo(&dir, &["confirm", "main.qwe", "--yes"]);
        assert!(c.status.success(), "{}", se(&c));
        let (bin, _) = build(&dir, "app", &[]);
        let (run_dir, iso) = isolate(&bin, "stem");
        let r = run(Command::new(&iso).current_dir(&run_dir));
        assert_eq!(so(&r).trim(), "ab", "{}", se(&r));
        for sub in ["app.data", "app.data/web"] {
            for e in fs::read_dir(run_dir.join(sub)).unwrap() {
                let n = e.unwrap().file_name().to_string_lossy().into_owned();
                assert!(!n.contains("unpack"), "temp file left: {}", n);
            }
        }
    }
}

// Q-2212 (FEEDBACK43.md; branch feedback43-drivers): on an arm64 Mac, `--binary` adds a load command
// of 152 bytes where the linker had left 80, so the last 72 went over the program's first function:
// in a debug build the one that reads `--drain 1s`, and the program ended with SIGILL.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn q2212_the_section_added_leaves_the_programs_code_as_it_was() {
    let _g = Gone;
    let u32_at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let dir = setup("room", &[("main.qwe", "print(\"args=\" + str(args()))\n")]);
    let (bin, _) = build(&dir, "app", &[]);
    let (before, after) = (fs::read(env!("CARGO_BIN_EXE_quillo")).unwrap(), fs::read(&bin).unwrap());
    // Where the first section (`__text`, of the second command, `__TEXT`) is, and its length.
    let text = 32 + u32_at(&before, 36) + 72;
    assert!(before[text..].starts_with(b"__text\0"), "the first section is not the code");
    let (from, len) = (u32_at(&before, text + 48), u32_at(&before, text + 40));
    assert!(32 + u32_at(&before, 20) + 152 <= from, "the linker left no room");
    assert!(32 + u32_at(&after, 20) <= from, "the commands end at {}, the code starts at {}", 32 + u32_at(&after, 20), from);
    assert!(before[from..from + len] == after[from..from + len], "the program's code was changed");
    let (run_dir, iso) = isolate(&bin, "room");
    for opts in [&["--drain", "1s"][..], &["--max-compute", "1s"], &["--max-memory", "64MB"], &["--workers", "2"], &[]] {
        let r = run(Command::new(&iso).args(opts).current_dir(&run_dir));
        assert_eq!((so(&r).trim(), r.status.success()), ("args=[]", true), "{:?}: {:?} {}", opts, r.status, se(&r));
    }
}
