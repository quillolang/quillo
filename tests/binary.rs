mod support;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};

fn bin_path() -> PathBuf {
    if let Ok(p) = std::env::var("QUILLO_TEST_BIN") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    PathBuf::from(env!("CARGO_BIN_EXE_quillo"))
}

fn quillo(dir: &Path, args: &[&str]) -> Output {
    Command::new(bin_path())
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run quillo")
}

fn setup(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = support::temp_dir(&format!("bin-{}", name));
    for (rel, body) in files {
        let full = dir.join(rel);
        if let Some(p) = full.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(&full, body).unwrap();
    }
    dir
}

fn out_str(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err_str(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn make_tar_gz(file_name: &str, content: &[u8]) -> Vec<u8> {
    let mut header = [0u8; 512];
    let name_bytes = file_name.as_bytes();
    header[..name_bytes.len()].copy_from_slice(name_bytes);
    header[100..108].copy_from_slice(b"0000755\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_oct = format!("{:011o}\0", content.len());
    header[124..136].copy_from_slice(size_oct.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let csum: u32 = header.iter().map(|&b| b as u32).sum();
    let csum_oct = format!("{:06o}\0 ", csum);
    header[148..156].copy_from_slice(csum_oct.as_bytes());

    let mut tar = Vec::new();
    tar.extend_from_slice(&header);
    tar.extend_from_slice(content);
    let rem = content.len() % 512;
    if rem != 0 {
        tar.extend_from_slice(&vec![0u8; 512 - rem]);
    }
    tar.extend_from_slice(&[0u8; 1024]);

    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

/// Minimal valid ELF64 LSB header + PT_LOAD segment for testing ELF injection.
fn minimal_elf64(machine: u16) -> Vec<u8> {
    let mut buf = vec![0u8; 4096];
    buf[0..4].copy_from_slice(b"\x7fELF");
    buf[4] = 2; // 64-bit
    buf[5] = 1; // little endian
    buf[6] = 1; // ELF version
    buf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    buf[18..20].copy_from_slice(&machine.to_le_bytes()); // e_machine
    buf[20..24].copy_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    buf[24..32].copy_from_slice(&0x400000u64.to_le_bytes()); // e_entry
    buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
    buf[40..48].copy_from_slice(&0u64.to_le_bytes()); // e_shoff
    buf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    buf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum
    // Program header: PT_LOAD
    buf[64..68].copy_from_slice(&1u32.to_le_bytes()); // p_type = PT_LOAD
    buf[68..72].copy_from_slice(&5u32.to_le_bytes()); // p_flags = PF_R | PF_X
    buf[72..80].copy_from_slice(&0u64.to_le_bytes()); // p_offset
    buf[80..88].copy_from_slice(&0x400000u64.to_le_bytes()); // p_vaddr
    buf[88..96].copy_from_slice(&0x400000u64.to_le_bytes()); // p_paddr
    buf[96..104].copy_from_slice(&4096u64.to_le_bytes()); // p_filesz
    buf[104..112].copy_from_slice(&4096u64.to_le_bytes()); // p_memsz
    buf[112..120].copy_from_slice(&0x1000u64.to_le_bytes()); // p_align
    buf
}

/// Starts a program copied a moment ago. On Linux another test's process, started while the copy was
/// being written, holds it open for an instant, and starting it is "Text file busy" (CI, 2026-12-17).
fn not_busy<T>(mut start: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut tries = 0;
    loop {
        match start() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 200 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            r => return r,
        }
    }
}

#[test]
fn cli_binary_unpacks_runs_passes_args_and_excludes_env() {
    let dir = setup(
        "cli",
        &[
            ("main.qwe", "use \"greet.qwe\"\nprint(hello(args().join(\",\")))\n"),
            ("greet.qwe", "fn hello(who) = \"hi \" + who\n"),
            (".env", "SECRET_TOKEN=must_not_travel\n"),
            ("unused_note.txt", "do not include\n"),
        ],
    );
    let out_bin = dir.join("mycli");
    let build = quillo(&dir, &["build", "main.qwe", "--binary", "-o", out_bin.to_str().unwrap()]);
    assert!(build.status.success(), "stdout={}\nstderr={}", out_str(&build), err_str(&build));
    assert!(out_bin.exists());

    #[cfg(target_os = "macos")]
    {
        let cs = Command::new("codesign").args(["-v"]).arg(&out_bin).output().unwrap();
        assert!(cs.status.success(), "codesign -v failed: {}", err_str(&cs));
    }

    // Move binary into an isolated runner dir so it has NO access to source tree.
    let run_dir = support::temp_dir("bin-cli-run");
    let isolated_bin = run_dir.join("mycli");
    fs::copy(&out_bin, &isolated_bin).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&isolated_bin, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let run = not_busy(|| Command::new(&isolated_bin).args(["--", "world", "42"]).current_dir(&run_dir).output())
        .unwrap();
    assert!(run.status.success(), "stderr={}", err_str(&run));
    assert_eq!(out_str(&run).trim(), "hi world,42");

    let data_dir = run_dir.join("mycli.data");
    assert!(data_dir.is_dir());
    assert!(data_dir.join(".quillo-binary-sha256").is_file());
    assert!(data_dir.join("greet.qwe").is_file());
    assert!(!data_dir.join(".env").exists(), ".env must never be packed");
    assert!(!data_dir.join("unused_note.txt").exists(), "unused file must be shaken out");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dmode = fs::metadata(&data_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dmode, 0o700, "data dir must be 0700, got {:o}", dmode);
        let qmode = fs::metadata(data_dir.join("main.qwe")).unwrap().permissions().mode() & 0o777;
        assert_eq!(qmode & 0o222, 0, "unpacked code must be read-only, got {:o}", qmode);
    }

    // Mutate unpacked code on disk and verify startup notices and restores it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let main_copy = data_dir.join("greet.qwe");
        fs::set_permissions(&main_copy, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&main_copy, "fn hello(who) = \"tampered\"\n").unwrap();
    }
    let rerun = Command::new(&isolated_bin)
        .args(["--", "again"])
        .current_dir(&run_dir)
        .output()
        .unwrap();
    assert!(rerun.status.success(), "stderr={}", err_str(&rerun));
    assert_eq!(out_str(&rerun).trim(), "hi again");
    assert!(err_str(&rerun).contains("restoring from binary"), "expected restore notice: {}", err_str(&rerun));
}

#[test]
fn web_binary_packs_client_cache_and_baked_options() {
    let port = support::free_port();
    let dir = setup(
        "web",
        &[(
            "app.qwe",
            "component Badge(name) {\n  <span class=\"b\">{name}</span>\n}\nroute GET / {\n  <!doctype html><html><body><Badge name=\"live\"/></body></html>\n}\n",
        )],
    );
    let out_bin = dir.join("webapp");
    let build = quillo(
        &dir,
        &[
            "build",
            "app.qwe",
            "--binary",
            "--port",
            &port.to_string(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    );
    assert!(build.status.success(), "stdout={}\nstderr={}", out_str(&build), err_str(&build));

    let run_dir = support::temp_dir("bin-web-run");
    let isolated = run_dir.join("webapp");
    fs::copy(&out_bin, &isolated).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&isolated, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut child = not_busy(|| Command::new(&isolated).current_dir(&run_dir).stdout(Stdio::null()).stderr(Stdio::piped()).spawn())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !support::listening(port) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(support::listening(port), "web binary failed to start on port {}", port);

    let url = format!("http://127.0.0.1:{}/", port);
    let resp = ureq::get(&url).call().expect("GET /").into_string().unwrap();
    let _ = child.kill();
    let _ = child.wait();

    assert!(resp.contains("live"), "unexpected body: {}", resp);
    assert!(run_dir.join("webapp.data/.quillo/client/manifest.json").is_file());
}

#[test]
fn binary_refuses_symlinks_hardlinks_outside_paths_and_unsafe_data_dirs() {
    // 1. Refuse outside file read.
    let dir_out = setup(
        "outside",
        &[("main.qwe", "print(read_file(\"../outside.txt\"))\n")],
    );
    let b = quillo(&dir_out, &["build", "main.qwe", "--binary"]);
    assert!(!b.status.success());
    assert!(
        err_str(&b).contains("outside") || err_str(&b).contains("quillo check"),
        "{}",
        err_str(&b)
    );

    // 2. Refuse dynamic read path without quillo.confirmed.
    let dir_dyn = setup(
        "dyn",
        &[
            ("main.qwe", "fn load(name) = read_file(\"assets/\" + name)\nprint(load(\"a.txt\"))\n"),
            ("assets/a.txt", "ok\n"),
        ],
    );
    let b = quillo(&dir_dyn, &["build", "main.qwe", "--binary"]);
    assert!(!b.status.success());
    assert!(err_str(&b).contains("quillo.confirmed"), "{}", err_str(&b));

    // Confirming files lets build succeed and packs assets/.
    let conf = quillo(&dir_dyn, &["confirm", "main.qwe", "--yes"]);
    assert!(conf.status.success(), "{}", err_str(&conf));
    let out_dyn = dir_dyn.join("dynapp");
    let b2 = quillo(&dir_dyn, &["build", "main.qwe", "--binary", "-o", out_dyn.to_str().unwrap()]);
    assert!(b2.status.success(), "{}", err_str(&b2));
    assert!(dir_dyn.join("dynapp").exists());

    // Purely variable dynamic read_file(name) is also refused without quillo.confirmed.
    let dir_pure_dyn = setup("pure_dyn", &[("main.qwe", "fn load(p) = read_file(p)\nprint(load(\"a.txt\"))\n")]);
    let b_pd = quillo(&dir_pure_dyn, &["build", "main.qwe", "--binary"]);
    assert!(!b_pd.status.success());
    assert!(err_str(&b_pd).contains("quillo.confirmed"), "{}", err_str(&b_pd));

    // 3. Refuse --data /tmp and chmod 0777 data directory.
    let run_tmp = Command::new(&out_dyn).args(["--data", "/tmp"]).output().unwrap();
    assert!(!run_tmp.status.success());
    assert!(err_str(&run_tmp).contains("/tmp"), "{}", err_str(&run_tmp));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let bad_dir = dir_dyn.join("world_writable_data");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::set_permissions(&bad_dir, fs::Permissions::from_mode(0o777)).unwrap();
        let run_bad = Command::new(&out_dyn)
            .args(["--data", bad_dir.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(!run_bad.status.success());
        assert!(
            err_str(&run_bad).contains("writable by group or others"),
            "{}",
            err_str(&run_bad)
        );
    }

    // 4. Refuse symlinked & hard-linked asset files at build time.
    #[cfg(unix)]
    {
        let dir_sym = setup(
            "sym",
            &[("main.qwe", "print(read_file(\"assets/link.txt\"))\n"), ("target.txt", "hi\n")],
        );
        fs::create_dir_all(dir_sym.join("assets")).unwrap();
        std::os::unix::fs::symlink(dir_sym.join("target.txt"), dir_sym.join("assets/link.txt")).unwrap();
        let b_sym = quillo(&dir_sym, &["build", "main.qwe", "--binary"]);
        assert!(!b_sym.status.success());
        assert!(err_str(&b_sym).contains("symlink"), "{}", err_str(&b_sym));

        let dir_hl = setup(
            "hl",
            &[("main.qwe", "print(read_file(\"assets/dup.txt\"))\n"), ("orig.txt", "hi\n")],
        );
        fs::create_dir_all(dir_hl.join("assets")).unwrap();
        fs::hard_link(dir_hl.join("orig.txt"), dir_hl.join("assets/dup.txt")).unwrap();
        let b_hl = quillo(&dir_hl, &["build", "main.qwe", "--binary"]);
        assert!(!b_hl.status.success());
        assert!(err_str(&b_hl).contains("hard-linked"), "{}", err_str(&b_hl));
    }
}

#[test]
fn binary_excludes_writes_and_preserves_data_dir_across_upgrades() {
    let dir = setup(
        "persist",
        &[
            (
                "main.qwe",
                "write_file(\"uploads/out.txt\", \"runtime\")\nprint(read_file(\"data/seed.txt\"))\n",
            ),
            ("uploads/secret_dev.txt", "do not pack"),
            ("data/seed.txt", "seed-v1"),
        ],
    );
    let bin = dir.join("persist");
    let b1 = quillo(&dir, &["build", "main.qwe", "--binary", "-o", bin.to_str().unwrap()]);
    assert!(b1.status.success(), "{}", err_str(&b1));

    let data_dir = dir.join("persist-data");
    let r1 = Command::new(&bin)
        .args(["--data", data_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(r1.status.success(), "{}", err_str(&r1));
    assert_eq!(out_str(&r1).trim(), "seed-v1");
    assert!(!data_dir.join("uploads/secret_dev.txt").exists(), "writes contents must not be packed");
    assert!(data_dir.join("uploads").is_dir(), "writes dir must be created empty");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let umode = fs::metadata(data_dir.join("uploads")).unwrap().permissions().mode() & 0o777;
        assert_eq!(umode, 0o700, "writes dir must be 0700, got {:o}", umode);
    }

    // User modifies data/seed.txt; upgrade binary should keep user's data/seed.txt while updating code!
    fs::write(data_dir.join("data/seed.txt"), "user-preserved").unwrap();
    fs::write(
        dir.join("main.qwe"),
        "write_file(\"uploads/out.txt\", \"runtime\")\nprint(\"v2:\" + read_file(\"data/seed.txt\"))\n",
    )
    .unwrap();
    fs::write(dir.join("data/seed.txt"), "seed-v2").unwrap();

    let b2 = quillo(&dir, &["build", "main.qwe", "--binary", "-o", bin.to_str().unwrap()]);
    assert!(b2.status.success(), "{}", err_str(&b2));
    let r2 = Command::new(&bin)
        .args(["--data", data_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(r2.status.success(), "{}", err_str(&r2));
    assert_eq!(out_str(&r2).trim(), "v2:user-preserved");
}

#[test]
fn target_downloads_verifies_sha256_caches_and_rejects_bad_hash() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let dir = setup("cross", &[("main.qwe", "print(1 + 1)\n")]);
    let cache = support::temp_dir("bin-runner-cache");
    let ver = env!("CARGO_PKG_VERSION");
    let (alias, target, machine) = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("linux-arm64", "aarch64-unknown-linux-gnu", 183u16)
    } else {
        ("linux-x86_64", "x86_64-unknown-linux-gnu", 62u16)
    };
    let asset = format!("quillo-v{}-{}.tar.gz", ver, target);
    let sha_asset = format!("{}.sha256", asset);

    let elf = minimal_elf64(machine);
    let tgz = make_tar_gz("quillo", &elf);
    let good_sha = format!("{}  {}\n", crate::Sha256::digest(&tgz).iter().map(|b| format!("{:02x}", b)).collect::<String>(), asset);
    let bad_sha = format!("{}  {}\n", "0".repeat(64), asset);

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let tgz_clone = tgz.clone();
    let sha_good = good_sha.clone();
    let asset_path = format!("/{}", asset);
    let sha_path = format!("/{}", sha_asset);
    let stop1 = Arc::new(AtomicBool::new(false));
    let stop1_srv = stop1.clone();

    let srv = std::thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            if stop1_srv.load(Ordering::Relaxed) {
                break;
            }
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let path = first.split_whitespace().nth(1).unwrap_or("");
            let (status, body): (&str, Vec<u8>) = if path == sha_path {
                ("200 OK", sha_good.as_bytes().to_vec())
            } else if path == asset_path {
                ("200 OK", tgz_clone.clone())
            } else {
                ("404 Not Found", b"not found".to_vec())
            };
            let hdr = format!(
                "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                status,
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&body);
        }
    });

    let out_elf = dir.join("app-linux");
    let res = Command::new(bin_path())
        .args(["build", "main.qwe", "--binary", "--target", alias, "-o", out_elf.to_str().unwrap()])
        .env("QUILLO_RELEASE_URL", format!("http://127.0.0.1:{}", port))
        .env("QUILLO_RUNNER_CACHE", &cache)
        .current_dir(&dir)
        .output()
        .unwrap();
    stop1.store(true, Ordering::Relaxed);
    let _ = std::net::TcpStream::connect(("127.0.0.1", port));
    let _ = srv.join();
    assert!(res.status.success(), "stdout={}\nstderr={}", out_str(&res), err_str(&res));
    let built = fs::read(&out_elf).unwrap();
    assert!(built.starts_with(b"\x7fELF"));
    assert!(built.windows(b"__quillo_app".len()).any(|w| w == b"__quillo_app"));

    // Verify cached copy works completely offline (unreachable port).
    let out_elf2 = dir.join("app-linux-cached");
    let cached_res = Command::new(bin_path())
        .args(["build", "main.qwe", "--binary", "--target", alias, "-o", out_elf2.to_str().unwrap()])
        .env("QUILLO_RELEASE_URL", "http://127.0.0.1:1")
        .env("QUILLO_RUNNER_CACHE", &cache)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(cached_res.status.success(), "{}", err_str(&cached_res));

    // Fresh cache + tampered .sha256 must be rejected.
    let listener2 = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port2 = listener2.local_addr().unwrap().port();
    let asset_path2 = format!("/{}", asset);
    let sha_path2 = format!("/{}", sha_asset);
    let stop2 = Arc::new(AtomicBool::new(false));
    let stop2_srv = stop2.clone();
    let srv2 = std::thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener2.accept() else { break };
            if stop2_srv.load(Ordering::Relaxed) {
                break;
            }
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
            let body = if path == sha_path2 { bad_sha.as_bytes().to_vec() } else if path == asset_path2 { tgz.clone() } else { Vec::new() };
            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    let cache2 = support::temp_dir("bin-runner-cache-bad");
    let bad_res = Command::new(bin_path())
        .args(["build", "main.qwe", "--binary", "--target", alias])
        .env("QUILLO_RELEASE_URL", format!("http://127.0.0.1:{}", port2))
        .env("QUILLO_RUNNER_CACHE", &cache2)
        .current_dir(&dir)
        .output()
        .unwrap();
    stop2.store(true, Ordering::Relaxed);
    let _ = std::net::TcpStream::connect(("127.0.0.1", port2));
    let _ = srv2.join();
    assert!(!bad_res.status.success());
    assert!(err_str(&bad_res).contains("SHA-256 mismatch"), "{}", err_str(&bad_res));

    // Cross-target .qwer without prebuilt native library must explain cleanly.
    let dir_qwer = setup(
        "cross-qwer",
        &[
            ("hi.qwer", "//! effects: none\npub fn add(a: i64, b: i64) -> i64 { a + b }\n"),
            ("main.qwe", "use \"hi.qwer\"\nprint(add(1, 2))\n"),
        ],
    );
    let _ = quillo(&dir_qwer, &["confirm", "main.qwe", "--yes"]);
    let cross_qwer = quillo(&dir_qwer, &["build", "main.qwe", "--binary", "--target", alias]);
    assert!(!cross_qwer.status.success());
    assert!(err_str(&cross_qwer).contains("cannot cross-compile Rust"), "{}", err_str(&cross_qwer));
}

#[test]
fn qwer_binary_runs_offline_without_cargo_and_ignores_bogus_child_env() {
    let dir = setup(
        "qwer-bin",
        &[
            ("mathx.qwer", "//! effects: none\npub fn triple(n: i64) -> i64 { n * 3 }\n"),
            ("main.qwe", "use \"mathx.qwer\"\nprint(triple(7))\n"),
        ],
    );

    let out_bin = dir.join("qwerapp");
    let built = quillo(&dir, &["build", "main.qwe", "--binary", "-o", out_bin.to_str().unwrap()]);
    assert!(built.status.success(), "stdout={}\nstderr={}", out_str(&built), err_str(&built));

    let run_dir = support::temp_dir("bin-qwer-run");
    let isolated = run_dir.join("qwerapp");
    fs::copy(&out_bin, &isolated).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&isolated, fs::Permissions::from_mode(0o755)).unwrap();
    }

    // Even with a wrong QUILLO_BINARY_CHILD value, empty PATH (no cargo), and fresh HOME,
    // the binary unpacks .quillo/native + .quillo/plugins.lock and runs via --no-build.
    let empty_home = support::temp_dir("bin-qwer-home");
    let res = not_busy(|| Command::new(&isolated)
        .env("QUILLO_BINARY_CHILD", "not-the-right-sha256")
        .env("HOME", &empty_home)
        .env("XDG_CACHE_HOME", empty_home.join("xdg"))
        .env("QUILLO_BUILT_RECORD_DIR", empty_home.join("built"))
        .env("PATH", "")
        .current_dir(&run_dir)
        .output())
        .unwrap();
    assert!(res.status.success(), "stdout={}\nstderr={}", out_str(&res), err_str(&res));
    assert_eq!(out_str(&res).trim(), "21");
    assert!(run_dir.join("qwerapp.data/.quillo/plugins.lock").is_file());
}
