//! FEEDBACK107.md, slice C (branch feedback107-109): the `.quillo/client` build cache (Q-1578,
//! Q-1583, Q-1584), the browser runtime's guards on attribute nodes and URL objects (Q-1586,
//! Q-1587), and `quillo check`'s js() aliases (Q-1593).

mod support;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

const COUNTER: &str = "component Counter() {\n    state n = 0\n    return <button onclick={() => { n += 1 }}>{str(n)}</button>\n}\nroute GET / = <html><body><Counter/></body></html>\n";

/// A temporary folder, removed when the test ends (passed or not).
struct Dir(PathBuf);

impl std::ops::Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Dir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The user's cache folder for a test, outside the program's folder (a key inside it is no key).
fn keys_dir(name: &str) -> Dir {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    Dir(support::temp_dir(&format!("f107c-keys-{name}-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst))))
}

fn app(name: &str, src: &str) -> Dir {
    let d = support::temp_dir(&format!("f107c-{name}"));
    std::fs::write(d.join("app.qwe"), src).unwrap();
    Dir(d)
}

/// `quillo <args>` in `dir`, with `keys` as the user's cache folder (its key's), under a deadline.
fn quillo(dir: &Path, keys: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(bin());
    c.args(args).current_dir(dir).env("XDG_CACHE_HOME", keys).env_remove("QUILLO_RUNTIME_COVERAGE").stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("quillo {:?} did not finish", args);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn get(port: u16, path: &str) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut raw = String::new();
    let _ = s.read_to_string(&mut raw);
    raw.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default()
}

/// A server's stderr read as it comes, and the port it says it listens on.
fn listening(g: &mut support::Guard) -> (u16, std::sync::Arc<std::sync::Mutex<String>>) {
    let said = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let (tx, rx) = std::sync::mpsc::channel();
    let err = g.0.stderr.take().unwrap();
    let kept = said.clone();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
            if let Some(p) = line.split("listening on http://127.0.0.1:").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u16>().ok()) {
                let _ = tx.send(p);
            }
            let mut k = kept.lock().unwrap();
            k.push_str(&line);
            k.push('\n');
        }
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(p) = rx.recv_timeout(Duration::from_millis(20)) {
            return (p, said);
        }
        if let Ok(Some(st)) = g.0.try_wait() {
            std::thread::sleep(Duration::from_millis(50));
            panic!("server stopped: {st}\n{}", said.lock().unwrap());
        }
        assert!(Instant::now() < deadline, "server did not start\n{}", said.lock().unwrap());
    }
}

/// `quillo run app.qwe` with `args`, the page's bundle it serves for `/`, and what it said.
fn served_bundle(dir: &Path, keys: &Path, args: &[&str], env: &[(&str, &str)]) -> (String, String) {
    let mut c = Command::new(bin());
    c.arg("run").arg("app.qwe").args(["--port", "0"]).args(args).current_dir(dir).env("XDG_CACHE_HOME", keys).env_remove("QUILLO_RUNTIME_COVERAGE");
    for (k, v) in env {
        c.env(k, v);
    }
    let mut g = support::Guard::new(c.stdout(Stdio::null()).stderr(Stdio::piped()).stdin(Stdio::null()).spawn().unwrap());
    let (port, said) = listening(&mut g);
    let page = get(port, "/");
    let at = page.find("/_quillo/b/").unwrap_or_else(|| panic!("no bundle in {page}"));
    let hash: String = page[at + 11..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    let body = get(port, &format!("/_quillo/b/{hash}.js"));
    drop(g);
    let said = said.lock().unwrap().clone();
    (body, said)
}

fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// HMAC-SHA-256, as `quillo build` signs its manifest.
fn mac(key: &[u8], msg: &[u8]) -> String {
    quillo::crypto::hex(&quillo::crypto::hmac_sha256(key, msg))
}

/// Writes `m` as the cache's manifest, signed with the key in `keys` (another build's, or this
/// user's own: what one who has it could sign).
fn sign(cache: &Path, keys: &Path, m: &serde_json::Value) {
    let text = serde_json::to_vec_pretty(m).unwrap();
    std::fs::write(cache.join("manifest.json"), &text).unwrap();
    if let Ok(key) = std::fs::read(keys.join("quillo/client-cache.key")) {
        let mut msg = b"quillo client cache\0".to_vec();
        msg.extend_from_slice(&text);
        std::fs::write(cache.join("manifest.mac"), mac(&key, &msg)).unwrap();
    }
}

fn manifest(cache: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(cache.join("manifest.json")).unwrap()).unwrap()
}

/// A page bundle replaced with code of another's, its manifest made to match and signed with the
/// key in `keys`.
fn forge_bundle(cache: &Path, keys: &Path) {
    let mut m = manifest(cache);
    let rel = m["bundles"][0]["file"].as_str().unwrap().to_string();
    let mut evil = b"/*FOREIGN*/window.PWN=1;\n".to_vec();
    evil.extend(std::fs::read(cache.join(&rel)).unwrap());
    std::fs::write(cache.join(&rel), &evil).unwrap();
    if m.get("files").is_some() {
        m["files"][&rel] = serde_json::Value::String(sha_hex(&evil));
    }
    sign(cache, keys, &m);
}

mod q1578_cache_is_this_users {
    use super::*;

    // The reviewer's case: a cache from another machine (the same release, a benign build, its
    // bundle swapped and its manifest re-made with that machine's key) is not served: the
    // program's own code is compiled again and served, said once.
    #[test]
    fn a_forged_cache_from_another_key_is_not_served() {
        let d = app("forged", COUNTER);
        let (theirs, mine) = (keys_dir("forged-theirs"), keys_dir("forged-mine"));
        let b = quillo(&d, &theirs, &["build", "app.qwe"], &[]);
        assert!(b.status.success(), "{}", err(&b));
        forge_bundle(&d.join(".quillo/client"), &theirs);
        for args in [&[][..], &["--no-build"][..]] {
            let (body, said) = served_bundle(&d, &mine, args, &[]);
            assert!(!body.contains("FOREIGN") && body.contains("\"use strict\""), "{args:?}: {body}");
            assert!(
                said.contains("./.quillo/client was not written by `quillo build` as this user on this machine; the client is compiled at start instead (`quillo build` here makes a cache that is served)"),
                "{args:?}: {said}"
            );
        }
        // One untouched but built with another key, the same.
        let b = quillo(&d, &theirs, &["build", "app.qwe"], &[]);
        assert!(b.status.success(), "{}", err(&b));
        let (_, said) = served_bundle(&d, &mine, &["--no-build"], &[]);
        assert!(said.contains("was not written by `quillo build` as this user"), "{said}");
    }

    // The form that keeps working: this user's own build is served from the cache, no note.
    #[test]
    fn this_users_own_build_is_served() {
        let d = app("own", COUNTER);
        let keys = keys_dir("k");
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        let cache = d.join(".quillo/client");
        let m = manifest(&cache);
        let rel = m["bundles"][0]["file"].as_str().unwrap();
        let (body, said) = served_bundle(&d, &keys, &["--no-build"], &[]);
        assert_eq!(body, std::fs::read_to_string(cache.join(rel)).unwrap());
        assert!(!said.contains("compiled at start"), "{said}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let k = keys.join("quillo/client-cache.key");
            assert_eq!(std::fs::metadata(&k).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(k).unwrap().len(), 32);
            assert_eq!(std::fs::metadata(keys.join("quillo")).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    // A manifest without its signature (`manifest.mac` gone), or with one of one byte off.
    #[test]
    fn an_unsigned_or_missigned_manifest_is_not_served() {
        let d = app("unsigned", COUNTER);
        let keys = keys_dir("k");
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        let mac_file = d.join(".quillo/client/manifest.mac");
        let good = std::fs::read_to_string(&mac_file).unwrap();
        let mut off = good.clone().into_bytes();
        off[0] = if off[0] == b'0' { b'1' } else { b'0' };
        std::fs::write(&mac_file, &off).unwrap();
        let (_, said) = served_bundle(&d, &keys, &["--no-build"], &[]);
        assert!(said.contains("was not written by `quillo build` as this user"), "{said}");
        std::fs::remove_file(&mac_file).unwrap();
        let (_, said) = served_bundle(&d, &keys, &[], &[]);
        assert!(said.contains("was not written by `quillo build` as this user"), "{said}");
    }

    // The audit's repro, with this user's key (one who has it): the manifest names `../../.env`
    // as a bundle's file. No path is taken from the manifest: under --no-build it stops, and the
    // `.env` is never served.
    #[test]
    fn no_file_is_read_by_a_path_from_the_manifest() {
        let d = app("traversal", COUNTER);
        let keys = keys_dir("k");
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        std::fs::write(d.join(".env"), "DATABASE_URL=postgres://admin:PROD_DB_PASSWORD@db/prod\n").unwrap();
        let cache = d.join(".quillo/client");
        for bad in ["../../.env", "/etc/hosts", "b/../../../.env"] {
            let mut m = manifest(&cache);
            m["bundles"][0]["file"] = serde_json::Value::String(bad.into());
            sign(&cache, &keys, &m);
            let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[]);
            assert!(!o.status.success());
            assert!(err(&o).contains(&format!(".quillo/client's manifest names `{bad}` (--no-build compiles nothing: run `quillo build` again)")), "{}", err(&o));
            let (body, _) = served_bundle(&d, &keys, &[], &[]);
            assert!(!body.contains("PROD_DB_PASSWORD") && body.contains("\"use strict\""), "{body}");
            assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        }
        // A hash that is no hash, and the whole bundle named elsewhere.
        let mut m = manifest(&cache);
        m["bundles"][0]["hash"] = serde_json::Value::String("../../x".into());
        sign(&cache, &keys, &m);
        let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[]);
        assert!(err(&o).contains(".quillo/client's manifest names `b/"), "{}", err(&o));
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        let mut m = manifest(&cache);
        m["whole_bundle"] = serde_json::Value::String("../.env".into());
        sign(&cache, &keys, &m);
        let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[]);
        assert!(err(&o).contains(".quillo/client's manifest names another whole bundle (--no-build compiles nothing: run `quillo build` again)"), "{}", err(&o));
    }

    // A file changed after the build, even with the manifest re-signed to match its SHA-256: its
    // name is its text's hash.
    #[test]
    fn a_file_changed_since_the_build_stops_no_build() {
        let d = app("changed", COUNTER);
        let keys = keys_dir("k");
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        let cache = d.join(".quillo/client");
        let rel = manifest(&cache)["bundles"][0]["file"].as_str().unwrap().to_string();
        // Only the file: its SHA-256 is not the manifest's.
        let was = std::fs::read(cache.join(&rel)).unwrap();
        std::fs::write(cache.join(&rel), [b"/*x*/".as_slice(), &was].concat()).unwrap();
        let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[]);
        assert!(err(&o).contains(&format!(".quillo/client's {} changed since it was written (--no-build compiles nothing: run `quillo build` again)", rel)), "{}", err(&o));
        // The manifest made to match, and signed: the name is not the text's hash.
        forge_bundle(&cache, &keys);
        let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[]);
        assert!(err(&o).contains(&format!(".quillo/client's {} changed since it was written (--no-build compiles nothing: run `quillo build` again)", rel)), "{}", err(&o));
    }

    // Every field the server uses is checked: a page state no program has, a runtime of another
    // Quillo (`keep`, `exported`, a part's unit), a library or hint the program does not have.
    #[test]
    fn each_manifest_field_is_checked() {
        let d = app("fields", COUNTER);
        let keys = keys_dir("k");
        let cache = d.join(".quillo/client");
        let cases: Vec<(&str, Box<dyn Fn(&mut serde_json::Value)>)> = vec![
            (".quillo/client's manifest names a page state no program has (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["all_states"] = serde_json::json!(["a\"><script>"]))),
            (".quillo/client's runtime is not this Quillo's (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["runtime"]["keep"].as_array_mut().unwrap().push(serde_json::Value::Bool(true)))),
            (".quillo/client's runtime is not this Quillo's (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["runtime"]["exported"] = serde_json::json!(["eval"]))),
            (".quillo/client's manifest names what this program does not have (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["bundles"][0]["libs"] = serde_json::json!(["https://evil.example/x.js"]))),
            (".quillo/client's manifest names what this program does not have (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["bundles"][0]["hints"] = serde_json::json!("<link rel=\"preload\" as=\"script\" href=\"https://evil.example/x.js\">"))),
            (".quillo/client's manifest names what this program does not have (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["bundles"][0]["hints"] = serde_json::json!("<script>x</script>"))),
            (".quillo/client's manifest names what this program does not have (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["bundles"][0]["styles"] = serde_json::json!(["x\"><b"]))),
            (".quillo/client's manifest names what this program does not have (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["bundles"][0]["states"] = serde_json::json!(["secret"]))),
            (".quillo/client's manifest names what this program does not have (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["bundles"][0]["rt_parts"] = serde_json::json!(["0123456789abcdef"]))),
            (".quillo/client's manifest does not list quillo.js (--no-build compiles nothing: run `quillo build` again)", Box::new(|m| m["files"] = serde_json::json!({}))),
        ];
        for (want, change) in cases {
            assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
            let mut m = manifest(&cache);
            change(&mut m);
            sign(&cache, &keys, &m);
            let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[]);
            assert!(!o.status.success(), "{want}");
            assert!(err(&o).contains(want), "{want}: {}", err(&o));
        }
        // A runtime part's unit past the runtime's.
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        let mut m = manifest(&cache);
        if m["runtime"]["parts"].as_array().is_some_and(|p| !p.is_empty()) {
            m["runtime"]["parts"][0]["units"] = serde_json::json!([999_999]);
            sign(&cache, &keys, &m);
            let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[]);
            assert!(err(&o).contains(".quillo/client's runtime is not this Quillo's (--no-build compiles nothing: run `quillo build` again)"), "{}", err(&o));
        }
    }

    // The key is not this user's alone (others may read it), or there is no folder for it: the
    // build says so, and the cache is not served.
    #[cfg(unix)]
    #[test]
    fn a_key_others_can_read_is_no_key() {
        use std::os::unix::fs::PermissionsExt;
        let d = app("keymode", COUNTER);
        let keys = keys_dir("k");
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        let k = keys.join("quillo/client-cache.key");
        std::fs::set_permissions(&k, std::fs::Permissions::from_mode(0o640)).unwrap();
        let b = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(b.status.success(), "{}", err(&b));
        assert!(
            err(&b).contains(&format!(
                "quillo: no key for the client cache: {} is not this user's alone (another user's, a link, or others may write it; `sudo quillo build` with this HOME makes it root's); `quillo run` compiles the client at start instead of using ./.quillo/client",
                k.display()
            )),
            "{}",
            err(&b)
        );
        assert!(!d.join(".quillo/client/manifest.mac").exists());
        let (_, said) = served_bundle(&d, &keys, &["--no-build"], &[]);
        // The run says why this user's key is none (Q-1578's second review).
        assert!(said.contains(&format!("was not written by `quillo build` as this user on this machine (and {} is not this user's alone", k.display())), "{said}");
        // A key that is a link to one of the repository's is none either.
        std::fs::remove_file(&k).unwrap();
        std::fs::write(d.join("planted.key"), [7u8; 32]).unwrap();
        std::fs::set_permissions(d.join("planted.key"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(d.join("planted.key"), &k).unwrap();
        let b = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(err(&b).contains(&format!("quillo: no key for the client cache: {} is not this user's alone", k.display())), "{}", err(&b));
        // The key's folder others may write (made root's or another's by `sudo`, as far as a test
        // can): said by name.
        std::fs::remove_file(&k).unwrap();
        std::fs::set_permissions(keys.join("quillo"), std::fs::Permissions::from_mode(0o777)).unwrap();
        let b = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(err(&b).contains(&format!("quillo: no key for the client cache: {} is not this user's alone", keys.join("quillo").display())), "{}", err(&b));
        std::fs::set_permissions(keys.join("quillo"), std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    // `quillo run` reads a key, never makes one: a service's user gets no key file as a side effect.
    // A key inside the program's folder (HOME=/app), which an archive could bring with a manifest
    // signed under it, is no key (Q-1578's review).
    #[test]
    fn run_makes_no_key_and_a_key_in_the_program_folder_is_none() {
        let d = app("runkey", COUNTER);
        let keys = keys_dir("runkey");
        let built = keys_dir("runkey-build");
        assert!(quillo(&d, &built, &["build", "app.qwe"], &[]).status.success());
        let (_, said) = served_bundle(&d, &keys, &[], &[]);
        assert!(said.contains("was not written by `quillo build` as this user"), "{said}");
        assert!(!keys.join("quillo").exists());
        // The key's folder in the program's: no key, said at the build, and nothing made there.
        let b = quillo(&d, &d.join("cache-in-app"), &["build", "app.qwe"], &[]);
        assert!(b.status.success(), "{}", err(&b));
        assert!(err(&b).contains(&format!("quillo: no key for the client cache: {} is in the program's folder, where a repository or an archive could bring one", d.join("cache-in-app/quillo").display())), "{}", err(&b));
        assert!(!d.join("cache-in-app/quillo/client-cache.key").exists());
        assert!(!d.join(".quillo/client/manifest.mac").exists());
    }

    // The key folder named in `.env` (which a repository brings) is not the user's: the real
    // environment's is used.
    #[test]
    fn a_key_folder_from_env_file_is_not_used() {
        let d = app("dotenv", COUNTER);
        let keys = keys_dir("k");
        std::fs::write(d.join(".env"), "XDG_CACHE_HOME=./planted\n").unwrap();
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        assert!(keys.join("quillo/client-cache.key").is_file());
        assert!(!d.join("planted").exists());
    }

    // `--binary` carries the cache, which the binary serves wherever it runs (no key of the
    // machine that built it there): it is the payload's own, checked against its hashes.
    #[test]
    fn a_binary_serves_the_cache_it_carries() {
        let d = app("binary", COUNTER);
        let keys = keys_dir("k");
        let out_bin = d.join("webapp");
        let b = quillo(&d, &keys, &["build", "app.qwe", "--binary", "-o", out_bin.to_str().unwrap()], &[]);
        assert!(b.status.success(), "{}", err(&b));
        let run_dir = Dir(support::temp_dir("f107c-binary-run"));
        let mut g = support::Guard::new(
            Command::new(&out_bin)
                .args(["--port", "0"])
                .current_dir(&run_dir)
                .env("XDG_CACHE_HOME", run_dir.join("other-key"))
                .env_remove("QUILLO_RUNTIME_COVERAGE")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let (port, said) = listening(&mut g);
        let page = get(port, "/");
        assert!(page.contains("/_quillo/b/"), "{page}");
        drop(g);
        let said = said.lock().unwrap().clone();
        assert!(!said.contains("compiled at start"), "{said}");
    }
}

mod q1583_no_link_on_the_cache_path {
    use super::*;

    // The audit's repro: `.quillo -> ../victim`, with `victim/client/precious.txt`. The build
    // stops, nothing there is deleted or written.
    #[cfg(unix)]
    #[test]
    fn a_linked_quillo_folder_is_refused() {
        let root = Dir(support::temp_dir("f107c-link"));
        let d = root.join("app");
        std::fs::create_dir_all(d.clone()).unwrap();
        std::fs::write(d.join("app.qwe"), COUNTER).unwrap();
        std::fs::create_dir_all(root.join("victim/client")).unwrap();
        std::fs::write(root.join("victim/client/precious.txt"), "precious").unwrap();
        std::os::unix::fs::symlink("../victim", d.join(".quillo")).unwrap();
        let o = quillo(&d, &keys_dir("link"), &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1), "{}", err(&o));
        assert!(err(&o).contains("quillo: ./.quillo is a symbolic link that leads out of the program's folder: Quillo writes and reads its client cache only in a folder of the program's own"), "{}", err(&o));
        assert_eq!(std::fs::read_to_string(root.join("victim/client/precious.txt")).unwrap(), "precious");
        assert_eq!(std::fs::read_dir(root.join("victim/client")).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(root.join("victim")).unwrap().count(), 1);
        // The link as the last part: `.quillo/client -> ../../victim/client`.
        std::fs::remove_file(d.join(".quillo")).unwrap();
        std::fs::create_dir(d.join(".quillo")).unwrap();
        std::os::unix::fs::symlink("../../victim/client", d.join(".quillo/client")).unwrap();
        let o = quillo(&d, &keys_dir("link"), &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1), "{}", err(&o));
        assert!(err(&o).contains("quillo: ./.quillo/client is a symbolic link: Quillo writes its client cache only in a folder of its own (`.quillo` itself may be a link to one)"), "{}", err(&o));
        assert_eq!(std::fs::read_dir(root.join("victim/client")).unwrap().count(), 1);
        assert!(d.join(".quillo/client").symlink_metadata().unwrap().file_type().is_symlink());
        // A run does not read a cache through it: compiled at start, said.
        let (body, said) = served_bundle(&d, &keys_dir("link"), &[], &[]);
        assert!(body.contains("\"use strict\""));
        assert!(said.contains("./.quillo/client is a symbolic link: Quillo writes its client cache only in a folder of its own"), "{said}");
    }

    // What keeps working (Q-1340's layout): `.quillo -> qstore`, a folder of the program's own,
    // built through and served from; the link stays a link. `.quillo/client` is never a link, even
    // to a folder inside the program: what it led to was replaced whole (`-> ../.git` lost the
    // repository's history, `-> ../src` the sources; Q-1583's second review). A `.quillo` link to
    // the program's folder itself, or above, is refused by Q-1340's own check.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_inside_the_program_is_followed() {
        let d = app("qstore", COUNTER);
        let keys = keys_dir("qstore");
        std::fs::create_dir(d.join("qstore")).unwrap();
        std::os::unix::fs::symlink("qstore", d.join(".quillo")).unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(o.status.success(), "{}", err(&o));
        assert!(d.join("qstore/client/manifest.mac").is_file());
        assert!(d.join(".quillo").symlink_metadata().unwrap().file_type().is_symlink());
        let (_, said) = served_bundle(&d, &keys, &["--no-build"], &[]);
        assert!(!said.contains("compiled at start"), "{said}");
        // `.quillo/client` a link to `.git`, `src`, `.quillo` itself or the program's folder: refused,
        // and what each holds is left as it was.
        for (folder, file) in [(".git", "HEAD"), ("src", "main.rs")] {
            std::fs::create_dir_all(d.join(folder).join("objects")).unwrap();
            std::fs::write(d.join(folder).join(file), "precious").unwrap();
        }
        for to in ["../.git", "../src", ".", ".."] {
            let _ = std::fs::remove_dir_all(d.join("qstore/client"));
            let _ = std::fs::remove_file(d.join("qstore/client"));
            std::os::unix::fs::symlink(to, d.join("qstore/client")).unwrap();
            let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
            assert_eq!(o.status.code(), Some(1), "{to}");
            assert!(err(&o).contains("quillo: ./.quillo/client is a symbolic link: Quillo writes its client cache only in a folder of its own"), "{to}: {}", err(&o));
            assert_eq!(std::fs::read_to_string(d.join(".git/HEAD")).unwrap(), "precious");
            assert_eq!(std::fs::read_to_string(d.join("src/main.rs")).unwrap(), "precious");
            assert!(d.join(".git/objects").is_dir() && d.join("src/objects").is_dir());
        }
        std::fs::remove_file(d.join("qstore/client")).unwrap();
        // `.quillo` a link to `.git`, or to a folder in it: refused, the history left.
        for to in [".git", ".git/objects"] {
            std::fs::remove_file(d.join(".quillo")).unwrap();
            std::os::unix::fs::symlink(to, d.join(".quillo")).unwrap();
            let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
            assert_eq!(o.status.code(), Some(1), "{to}");
            assert!(err(&o).contains("quillo: ./.quillo is a symbolic link to a git repository's folder: Quillo writes its client cache only in a folder of its own"), "{to}: {}", err(&o));
            assert_eq!(std::fs::read_dir(d.join(".git")).unwrap().count(), 2, "{to}");
            assert_eq!(std::fs::read_dir(d.join(".git/objects")).unwrap().count(), 0, "{to}");
        }
        // `.quillo` leading to the program's folder or above: Q-1340's own check says so first.
        for to in [".", ".."] {
            std::fs::remove_file(d.join(".quillo")).unwrap();
            std::os::unix::fs::symlink(to, d.join(".quillo")).unwrap();
            let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
            assert_eq!(o.status.code(), Some(1), "{to}");
            assert!(err(&o).contains("so it must be a folder of its own (or a link to one)"), "{to}: {}", err(&o));
        }
    }

    // `.quillo -> app`, where the program keeps its own `app/client`: the build does not replace it
    // (nor a failed load delete it), whatever it holds; an empty one, or one the cache wrote, is
    // the cache's (Q-1583's second review).
    #[cfg(unix)]
    #[test]
    fn a_folder_the_cache_did_not_write_is_never_replaced() {
        let d = app("appclient", COUNTER);
        let keys = keys_dir("appclient");
        std::fs::create_dir_all(d.join("app/client/b")).unwrap();
        std::fs::write(d.join("app/client/index.js"), "mine").unwrap();
        std::fs::write(d.join("app/client/manifest.json"), "{\"name\": \"my pwa\"}").unwrap();
        std::os::unix::fs::symlink("app", d.join(".quillo")).unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1), "{}", err(&o));
        // The first thing found that the cache did not write is named (Q-1583's third review).
        assert!(err(&o).contains("quillo: `.quillo/client/index.js` was not written by Quillo's client cache, so the build will not replace the folder; move it out or delete `.quillo/client`"), "{}", err(&o));
        assert_eq!(std::fs::read_to_string(d.join("app/client/index.js")).unwrap(), "mine");
        assert_eq!(std::fs::read_dir(d.join("app")).unwrap().count(), 1);
        // Only cache names, but a manifest that is not the cache's; and a stray file in `b/`.
        std::fs::remove_file(d.join("app/client/index.js")).unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1), "{}", err(&o));
        assert!(err(&o).contains("quillo: `.quillo/client/manifest.json` was not written by Quillo's client cache"), "{}", err(&o));
        std::fs::remove_file(d.join("app/client/manifest.json")).unwrap();
        std::fs::write(d.join("app/client/b/notes.txt"), "mine").unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1), "{}", err(&o));
        assert!(err(&o).contains("quillo: `.quillo/client/b/notes.txt` was not written by Quillo's client cache, so the build will not replace the folder; move it out or delete `.quillo/client`"), "{}", err(&o));
        assert_eq!(std::fs::read_to_string(d.join("app/client/b/notes.txt")).unwrap(), "mine");
        // Empty: the cache's to fill; then rebuilt over its own.
        std::fs::remove_dir_all(d.join("app/client")).unwrap();
        std::fs::create_dir(d.join("app/client")).unwrap();
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(o.status.success(), "{}", err(&o));
        assert!(d.join("app/client/manifest.mac").is_file());
        // A leftover of another's beside it is not removed either.
        std::fs::create_dir_all(d.join("app/client.old-1-0")).unwrap();
        std::fs::write(d.join("app/client.old-1-0/mine.txt"), "mine").unwrap();
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        assert_eq!(std::fs::read_to_string(d.join("app/client.old-1-0/mine.txt")).unwrap(), "mine");
    }

    // Built into a new folder and put in place: what was there is replaced whole, no folder is
    // left beside it, and a build that fails (`--max-js`) still leaves a whole cache.
    #[test]
    fn the_build_replaces_the_cache_whole() {
        let d = app("swap", COUNTER);
        let keys = keys_dir("k");
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        // A bundle of an earlier build (a name the cache gives) goes with the rest.
        std::fs::write(d.join(".quillo/client/b/0123456789abcdef.js"), "stray").unwrap();
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        assert!(!d.join(".quillo/client/b/0123456789abcdef.js").exists());
        let names: Vec<String> = std::fs::read_dir(d.join(".quillo")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["client".to_string()]);
        let o = quillo(&d, &keys, &["build", "app.qwe", "--max-js", "500"], &[]);
        assert_eq!(o.status.code(), Some(1));
        assert!(d.join(".quillo/client/manifest.mac").is_file());
        let names: Vec<String> = std::fs::read_dir(d.join(".quillo")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["client".to_string()]);
        // What a build that stopped half way left is cleared by the next: an old folder, and a new
        // one of a process that is gone, last changed over an hour ago. One of a running process
        // is left, and so is a recent one whatever its PID, which may be another PID namespace's
        // (Q-1583's reviews).
        // Its time is the newest of anything in it: one whose top is old but whose `b/` a build
        // still writes in is left (Q-1583's fourth review).
        let live = format!("client.new-{}-0", std::process::id());
        for n in ["client.old-1-0", "client.new-999999-0", "client.new-999998-0", "client.new-999997-0", &live] {
            std::fs::create_dir_all(d.join(".quillo").join(n).join("b")).unwrap();
        }
        #[cfg(unix)]
        for (n, inner) in [("client.new-999999-0", true), (live.as_str(), true), ("client.new-999997-0", false)] {
            let mut paths = vec![d.join(".quillo").join(n)];
            if inner {
                paths.insert(0, d.join(".quillo").join(n).join("b"));
            }
            for p in paths {
                let t = Command::new("touch").args(["-t", "202001010000"]).arg(p).status().unwrap();
                assert!(t.success());
            }
        }
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        let mut names: Vec<String> = std::fs::read_dir(d.join(".quillo")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        let mut want = vec!["client".to_string(), "client.new-999997-0".to_string(), "client.new-999998-0".to_string(), live.clone()];
        want.sort();
        assert_eq!(names, want);
        for n in [live.as_str(), "client.new-999998-0", "client.new-999997-0"] {
            std::fs::remove_dir_all(d.join(".quillo").join(n)).unwrap();
        }
        // A file where the folder is: said, and left.
        std::fs::remove_dir_all(d.join(".quillo/client")).unwrap();
        std::fs::write(d.join(".quillo/client"), "mine").unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1));
        assert!(err(&o).contains("quillo: ./.quillo/client is not a folder"), "{}", err(&o));
        assert_eq!(std::fs::read_to_string(d.join(".quillo/client")).unwrap(), "mine");
    }

    // A program with a plugin that does not load: the build skips the cache, as it always did
    // (exit 0), and says which file kept it from removing the old one, which it leaves (Q-1583's
    // third review). Builds a real plugin: needs cargo.
    #[test]
    fn a_failed_load_keeps_a_folder_it_did_not_write_and_exits_0() {
        if !Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into())).arg("--version").output().is_ok_and(|o| o.status.success()) {
            support::require("cargo");
            eprintln!("skipped: cargo is not there to build a plugin");
            return;
        }
        let d = app("failedload", "use \"one.qwer\"\ncomponent C() {\n    return <p>{str(one())}</p>\n}\nroute GET / = <html><body><C/></body></html>\nlet z = 0\nlet a = 1 / z\n");
        std::fs::write(d.join("one.qwer"), "pub fn one() -> i64 { 1 }\n").unwrap();
        std::fs::create_dir_all(d.join(".quillo/client")).unwrap();
        std::fs::write(d.join(".quillo/client/notes.txt"), "mine").unwrap();
        let o = quillo(&d, &keys_dir("failedload"), &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        assert!(err(&o).contains("quillo: `.quillo/client/notes.txt` was not written by Quillo's client cache, so the build will not replace the folder; move it out or delete `.quillo/client`"), "{}", err(&o));
        assert!(err(&o).contains("quillo: skipping .quillo/client cache: "), "{}", err(&o));
        assert_eq!(std::fs::read_to_string(d.join(".quillo/client/notes.txt")).unwrap(), "mine");
    }

    // What Finder and Windows Explorer leave in a folder they show (`.DS_Store`, `._*`,
    // `Thumbs.db`, `desktop.ini`), in the cache or its folders, never stops a build, and goes with
    // the folder it replaces (Q-1583's third review).
    #[test]
    fn a_file_browsers_litter_does_not_stop_the_build() {
        let d = app("litter", COUNTER);
        let keys = keys_dir("litter");
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        // Each as a browser writes it: `.DS_Store` and `._*` by their magic numbers (Q-1583's
        // fourth review).
        for f in [".DS_Store", "._quillo.js", "Thumbs.db", "desktop.ini", "b/.DS_Store", "r/._x.js", "c/Thumbs.db", "d/desktop.ini"] {
            std::fs::write(d.join(".quillo/client").join(f), litter(f)).unwrap();
        }
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(o.status.success(), "{}", err(&o));
        assert!(!d.join(".quillo/client/.DS_Store").exists() && !d.join(".quillo/client/b/.DS_Store").exists());
        // Litter beside a file of the program's: the program's file is what is named.
        std::fs::write(d.join(".quillo/client/.DS_Store"), litter(".DS_Store")).unwrap();
        std::fs::write(d.join(".quillo/client/notes.txt"), "mine").unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1));
        assert!(err(&o).contains("quillo: `.quillo/client/notes.txt` was not written by Quillo's client cache, so the build will not replace the folder; move it out or delete `.quillo/client`"), "{}", err(&o));
        assert_eq!(std::fs::read_to_string(d.join(".quillo/client/notes.txt")).unwrap(), "mine");
    }

    // A cache whose build stopped before it wrote a manifest (as one before 0.8.24 could): only
    // the cache's folders of hash-named files and `quillo.js`. It is the cache's, and replaced;
    // a folder of only `r/` with a file of another name is not (Q-1583's third review).
    #[test]
    fn an_interrupted_cache_without_a_manifest_is_replaced() {
        let d = app("interrupted", COUNTER);
        let keys = keys_dir("interrupted");
        for f in ["r/0123456789abcdef.js", "b/fedcba9876543210.js", "d/d0123456789abcdef.js", "quillo.js"] {
            let p = d.join(".quillo/client").join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            // `quillo.js` as 0.8.23 wrote it: its opening and version line (Q-1583's fourth review).
            std::fs::write(p, if f == "quillo.js" { OLD_BUNDLE } else { "old" }).unwrap();
        }
        std::fs::create_dir_all(d.join(".quillo/client/c")).unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(o.status.success(), "{}", err(&o));
        assert!(d.join(".quillo/client/manifest.mac").is_file());
        assert!(!d.join(".quillo/client/r/0123456789abcdef.js").exists());
        // The empty bundle 0.8.23 wrote for a program with no component's.
        std::fs::remove_dir_all(d.join(".quillo/client")).unwrap();
        std::fs::create_dir_all(d.join(".quillo/client/b")).unwrap();
        std::fs::write(d.join(".quillo/client/quillo.js"), "(function () {\n\"use strict\";\n})();\n").unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(o.status.success(), "{}", err(&o));
        std::fs::remove_dir_all(d.join(".quillo/client")).unwrap();
        std::fs::create_dir_all(d.join(".quillo/client/r")).unwrap();
        std::fs::write(d.join(".quillo/client/r/runtime.js"), "mine").unwrap();
        let o = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1));
        assert!(err(&o).contains("quillo: `.quillo/client/r/runtime.js` was not written by Quillo's client cache"), "{}", err(&o));
    }
}

/// What a file browser writes under `name`: `.DS_Store` and `._*` with their magic numbers.
fn litter(name: &str) -> Vec<u8> {
    let base = name.rsplit('/').next().unwrap();
    let mut b = if base == ".DS_Store" {
        vec![0, 0, 0, 1, b'B', b'u', b'd', b'1']
    } else if base.starts_with("._") {
        vec![0, 5, 0x16, 7]
    } else {
        Vec::new()
    };
    b.extend_from_slice(b"\0\0litter");
    b
}

/// The opening and version line of a whole bundle Quillo 0.8.23 wrote.
const OLD_BUNDLE: &str = "(function () {\n\"use strict\";let BASE=\"\";let DEV=false;class QuilloError extends Error{}\nlet VERSION=\"0.8.23\";\n})();\n";

// What judging by names alone lost (Q-1583's fourth review), each refused by name, its data left:
// A `.quillo -> web` with the program's own `web/client/quillo.js`; B a folder named `quillo.js`;
// C a real `._notes` beside a cache; D a folder named `manifest.mac`; and `._data` folders.
mod q1583_entries_judged_by_what_they_are {
    use super::*;

    fn refused(d: &Path, keys: &Path, named: &str) {
        let o = quillo(d, keys, &["build", "app.qwe"], &[]);
        assert_eq!(o.status.code(), Some(1), "{}", err(&o));
        assert!(
            err(&o).contains(&format!("quillo: `.quillo/client/{named}` was not written by Quillo's client cache, so the build will not replace the folder; move it out or delete `.quillo/client`")),
            "{named}: {}",
            err(&o)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_programs_own_quillo_js_is_not_overwritten() {
        let d = app("entries-a", COUNTER);
        let keys = keys_dir("entries-a");
        std::fs::create_dir_all(d.join("web/client")).unwrap();
        std::fs::write(d.join("web/client/quillo.js"), "my own code").unwrap();
        std::os::unix::fs::symlink("web", d.join(".quillo")).unwrap();
        refused(&d, &keys, "quillo.js");
        assert_eq!(std::fs::read_to_string(d.join("web/client/quillo.js")).unwrap(), "my own code");
    }

    #[test]
    fn a_folder_named_like_a_cache_file_is_not_deleted() {
        for name in ["quillo.js", "manifest.mac", "manifest.json"] {
            let d = app("entries-bd", COUNTER);
            let keys = keys_dir("entries-bd");
            std::fs::create_dir_all(d.join(".quillo/client").join(name).join("sub")).unwrap();
            std::fs::write(d.join(".quillo/client").join(name).join("sub/thesis.txt"), "mine").unwrap();
            refused(&d, &keys, name);
            assert_eq!(std::fs::read_to_string(d.join(".quillo/client").join(name).join("sub/thesis.txt")).unwrap(), "mine");
        }
    }

    #[test]
    fn a_real_dot_underscore_file_or_folder_is_not_litter() {
        let d = app("entries-c", COUNTER);
        let keys = keys_dir("entries-c");
        assert!(quillo(&d, &keys, &["build", "app.qwe"], &[]).status.success());
        std::fs::write(d.join(".quillo/client/._notes"), "my notes").unwrap();
        refused(&d, &keys, "._notes");
        assert_eq!(std::fs::read_to_string(d.join(".quillo/client/._notes")).unwrap(), "my notes");
        std::fs::remove_file(d.join(".quillo/client/._notes")).unwrap();
        // A `.DS_Store` without its magic, and `Thumbs.db` as a folder, are not litter either.
        std::fs::write(d.join(".quillo/client/.DS_Store"), "mine").unwrap();
        refused(&d, &keys, ".DS_Store");
        std::fs::remove_file(d.join(".quillo/client/.DS_Store")).unwrap();
        for folder in ["._data", "b/._data", "Thumbs.db"] {
            std::fs::create_dir_all(d.join(".quillo/client").join(folder)).unwrap();
            std::fs::write(d.join(".quillo/client").join(folder).join("x.txt"), "mine").unwrap();
            refused(&d, &keys, folder);
            assert_eq!(std::fs::read_to_string(d.join(".quillo/client").join(folder).join("x.txt")).unwrap(), "mine");
            std::fs::remove_dir_all(d.join(".quillo/client").join(folder)).unwrap();
        }
        // A link where the cache's file is, to the program's own.
        #[cfg(unix)]
        {
            std::fs::write(d.join("mine.js"), "mine").unwrap();
            std::fs::remove_file(d.join(".quillo/client/quillo.js")).unwrap();
            std::os::unix::fs::symlink(d.join("mine.js"), d.join(".quillo/client/quillo.js")).unwrap();
            refused(&d, &keys, "quillo.js");
            assert_eq!(std::fs::read_to_string(d.join("mine.js")).unwrap(), "mine");
        }
    }
}

mod q1584_public_env_in_the_key {
    use super::*;

    const API: &str = "component Api() {\n    state n = 0\n    return <button onclick={() => { n += 1 }}>{env(\"PUBLIC_API_URL\")} {str(n)}</button>\n}\nroute GET / = <html><body><Api/></body></html>\n";

    // The audit's repro: built with the staging address, run with production's. The bundle
    // served holds production's; under --no-build the start stops.
    #[test]
    fn a_changed_public_value_makes_the_cache_stale() {
        let d = app("pubenv", API);
        let keys = keys_dir("k");
        let b = quillo(&d, &keys, &["build", "app.qwe"], &[("PUBLIC_API_URL", "https://staging.example")]);
        assert!(b.status.success(), "{}", err(&b));
        let (body, _) = served_bundle(&d, &keys, &[], &[("PUBLIC_API_URL", "https://prod.example")]);
        assert!(body.contains("https://prod.example") && !body.contains("staging"), "{body}");
        let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[("PUBLIC_API_URL", "https://prod.example")]);
        assert!(err(&o).contains(".quillo/client was built with another value of PUBLIC_API_URL (--no-build compiles nothing: run `quillo build` again)"), "{}", err(&o));
        // Unset at the run, which the bundle wrote as set; and the same value, served from the
        // cache (the form that keeps working). Unicode values too.
        let o = Command::new(bin())
            .args(["run", "app.qwe", "--no-build", "--port", "0"])
            .current_dir(&d)
            .env("XDG_CACHE_HOME", &*keys)
            .env_remove("PUBLIC_API_URL")
            .env_remove("QUILLO_RUNTIME_COVERAGE")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&o.stderr).contains(".quillo/client was built with another value of PUBLIC_API_URL (--no-build compiles nothing: run `quillo build` again)"));
        let b = quillo(&d, &keys, &["build", "app.qwe"], &[("PUBLIC_API_URL", "https://é.example")]);
        assert!(b.status.success());
        let (body, said) = served_bundle(&d, &keys, &["--no-build"], &[("PUBLIC_API_URL", "https://é.example")]);
        assert!(body.contains("https://é.example") || body.contains("https://\\u00e9.example"), "{body}");
        assert!(!said.contains("compiled at start"), "{said}");
    }

    // A file of a program it mounts counts in the key: changed, the cache is stale.
    #[test]
    fn a_mounted_programs_file_is_in_the_key() {
        let d = app("mounted", COUNTER);
        std::fs::create_dir_all(d.join("admin")).unwrap();
        std::fs::write(d.join("admin/main.qwe"), "route GET / = \"admin\"\n").unwrap();
        std::fs::write(d.join("app.qwe"), format!("{COUNTER}mount /admin = \"admin/main.qwe\"\n")).unwrap();
        let keys = keys_dir("k");
        let b = quillo(&d, &keys, &["build", "app.qwe"], &[]);
        assert!(b.status.success(), "{}", err(&b));
        let (_, said) = served_bundle(&d, &keys, &["--no-build"], &[]);
        assert!(!said.contains("--no-build compiles nothing"), "{said}");
        std::fs::write(d.join("admin/main.qwe"), "route GET / = \"admin 2\"\n").unwrap();
        let o = quillo(&d, &keys, &["run", "app.qwe", "--no-build", "--port", "0"], &[]);
        assert!(err(&o).contains(".quillo/client was built from other source (admin/main.qwe changed since) (--no-build compiles nothing: run `quillo build` again)"), "{}", err(&o));
    }
}

mod q1593_check_says_what_the_runtime_refuses {
    use super::*;

    #[test]
    fn window_aliases_and_prototype_call_are_reported() {
        for path in [
            "frames.Reflect.apply",
            "top.Reflect.apply",
            "parent.Reflect.apply",
            "opener.Reflect.apply",
            "window.top.Object.defineProperty",
            "document.defaultView.top.Reflect.apply",
            "frames.frames.Object.assign",
            "Function.prototype.call.call",
            "Function.prototype.apply.call",
            "Function.prototype.bind",
            "Array.prototype.slice.call",
        ] {
            let d = app("check", &format!("component C() {{\n    return <button onclick={{() => {{ js(\"{path}\", 1) }}}}>x</button>\n}}\nroute GET / = <html><body><C/></body></html>\n"));
            let o = quillo(&d, &keys_dir("check"), &["check", "app.qwe"], &[]);
            assert!(!o.status.success(), "{path}");
            let said = format!("{}{}", err(&o), String::from_utf8_lossy(&o.stdout));
            assert!(said.contains(&format!("`js` does not call {path}: it steps around the checks on the page's functions")), "{path}: {said}");
        }
        // What keeps working: names that only look alike, and a prototype's own method.
        for path in ["topNav.go", "parentOf.x", "framesList.add", "Array.prototype.includes", "myLib.call", "x.bind"] {
            let d = app("check-ok", &format!("component C() {{\n    return <button onclick={{() => {{ js(\"{path}\", 1) }}}}>x</button>\n}}\nroute GET / = <html><body><C/></body></html>\n"));
            let o = quillo(&d, &keys_dir("check"), &["check", "app.qwe"], &[]);
            let said = format!("{}{}", err(&o), String::from_utf8_lossy(&o.stdout));
            assert!(!said.contains("steps around"), "{path}: {said}");
        }
    }
}

/// What Node prints running `__t` (the body) compiled for the browser, with `prelude` first.
fn in_node(prelude: &str, body: &str) -> String {
    let mut it = quillo::Interp::new(".");
    it.load_source(&format!("fn __t() {{\n{}\n}}\n", body), "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, body));
    let js = format!("{}\n{}", prelude, quillo::client::test_script(&it, "__t").unwrap());
    let out = support::node(&js).expect("node");
    assert!(out.status.success(), "node failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

const PAGE: &str = "class Attr { constructor(n) { this.name = n; this.nodeType = 2; this.value = \"\"; } }\n\
globalThis.lib = { on: new Attr(\"onclick\"), up: new Attr(\"ONLOAD\"), doc: new Attr(\"srcdoc\"), title: new Attr(\"title\"), \
el: new (class E { setAttributeNode(a) { this.set = a.name; return null; } setAttributeNodeNS(a) { this.set = a.name; return null; } })(), \
map: new (class M { setNamedItem(a) { this.set = a.name; return null; } setNamedItemNS(a) { this.set = a.name; return null; } })(), \
url: (() => { const u = new URL(\"x:window.PWN=1\"); u.protocol = \"javascript\"; return u; })(), ok: new URL(\"https://a.example/é\"), \
link: new (class L { constructor() { this.href = \"\"; this.protocol = \"https:\"; } })(), f: (x) => String(x) };";

mod q1586_attribute_nodes {
    use super::*;

    #[test]
    fn an_attribute_node_named_on_or_srcdoc_is_not_set() {
        if !support::node_check() {
            support::require("Node 22 or later");
            eprintln!("skipping: needs Node 22 or later");
            return;
        }
        for (call, name) in [("o.el.setAttributeNode(o.on)", "onclick"), ("o.el.setAttributeNodeNS(o.up)", "onload"), ("o.map.setNamedItem(o.doc)", "srcdoc"), ("o.map.setNamedItemNS(o.on)", "onclick")] {
            let method = call.split('.').nth(2).unwrap().split('(').next().unwrap();
            assert_eq!(in_node(PAGE, &format!("let o = js(\"lib\")\n{call}\n1")), format!("ERROR: `{method}` does not set {name}: it runs text as code"));
        }
        // An attribute node's text, which is its attribute's.
        for (field, attr) in [("value", "on"), ("nodeValue", "doc"), ("textContent", "up")] {
            let name = match attr { "on" => "onclick", "doc" => "srcdoc", _ => "onload" };
            assert_eq!(
                in_node(PAGE, &format!("let o = js(\"lib\")\no.{attr}.{field} = \"window.PWN = 1\"\n1")),
                format!("ERROR: `{field}` of the {name} attribute is not set from Quillo code: it runs text as code")
            );
        }
        // What keeps working: another attribute, by its node and its text.
        assert_eq!(in_node(PAGE, "let o = js(\"lib\")\no.title.value = \"héllo\"\no.el.setAttributeNode(o.title)\n[o.el.set, o.title.value]"), "[\"title\", \"héllo\"]");
        assert_eq!(in_node(PAGE, "let o = js(\"lib\")\no.map.setNamedItem(o.title)\no.map.set"), "\"title\"");
    }
}

mod q1587_url_objects {
    use super::*;

    #[test]
    fn a_url_object_is_checked_by_its_text() {
        if !support::node_check() {
            support::require("Node 22 or later");
            eprintln!("skipping: needs Node 22 or later");
            return;
        }
        assert_eq!(in_node(PAGE, "let o = js(\"lib\")\no.link.href = o.url\n1"), "ERROR: setting `href` is not given a javascript: URL");
        assert_eq!(in_node(PAGE, "let o = js(\"lib\")\njs(\"lib.f\", o.url)"), "ERROR: `js`: lib.f is not given a javascript: URL");
        assert_eq!(in_node(PAGE, "let o = js(\"lib\")\njs(\"lib.f\", [1, {u: o.url}])"), "ERROR: `js`: lib.f is not given a javascript: URL");
        // A scheme set on its own, with or without its colon, in any case.
        for v in ["javascript", "javascript:", "JavaScript", " vbscript"] {
            let scheme = if v.trim().starts_with('v') { "vbscript:" } else { "javascript:" };
            assert_eq!(
                in_node(PAGE, &format!("let u = js_new(\"URL\", \"x:window.PWN=1\")\nu.protocol = \"{v}\"\n1")),
                format!("ERROR: setting `protocol` is not given a {scheme} URL"),
                "{v}"
            );
        }
        // What keeps working: an https URL object set and passed, and `protocol` set to https.
        assert_eq!(in_node(PAGE, "let o = js(\"lib\")\no.link.href = o.ok\no.link.protocol = \"http\"\n[js(\"lib.f\", o.ok), o.link.protocol]"), "[\"https://a.example/%C3%A9\", \"http\"]");
        assert_eq!(in_node(PAGE, "let u = js_new(\"URL\", \"https://a.example/\")\nu.protocol = \"http\"\nu.href"), "\"http://a.example/\"");
    }
}

// The audit's page (FEEDBACK107.md's `regress/xss/app.qwe`), in headless Chrome: the attribute
// node and the URL object are refused there as `setAttribute` is, the page's own functions found
// by what they are (`js("...")` with no method name), and the ordinary forms still work.
#[test]
fn q1586_q1587_in_chrome() {
    let src = r#"component Probe() {
  state said = "-"
  fn attr() {
    let b = js("document.getElementById", "t1")
    let a = js("document.createAttribute", "onclick")
    b.setAttributeNode(a)
  }
  fn attr_path() {
    let a = js("document.createAttribute", "onclick")
    js("document.body.setAttributeNode", a)
  }
  fn named() {
    let b = js("document.getElementById", "t1")
    let a = js("document.createAttribute", "onclick")
    b.attributes.setNamedItem(a)
  }
  fn attr_value() {
    let a = js("document.createAttribute", "onclick")
    a.value = "window.PWN4 = 1"
  }
  fn url() {
    let u = js_new("URL", "x:window.PWN2=1")
    u.protocol = "javascript"
  }
  fn url_obj() {
    let l = js("document.getElementById", "t2")
    l.href = "x:window.PWN3=1"
    l.protocol = "javascript"
  }
  fn anchor() {
    let m = js("document.getElementById", "t2")
    m.href = js("lib.u")
  }
  fn append() {
    let p = js("document.getElementById", "said")
    p.after(js("lib.a"))
  }
  fn other_doc() {
    let d = js("document.implementation.createHTMLDocument", "x")
    let b = js("document.getElementById", "t1")
    b.appendChild(d.createElement("img"))
  }
  fn fine() {
    let b = js("document.getElementById", "t1")
    let a = js("document.createAttribute", "title")
    a.value = "héllo"
    b.setAttributeNode(a)
    let l = js("document.getElementById", "t2")
    l.href = js_new("URL", "https://a.example/x")
    said = b.getAttribute("title") + " " + l.getAttribute("href")
  }
  return <div>
    <button id="go1" @click={attr}>1</button>
    <button id="go2" @click={attr_path}>2</button>
    <button id="go3" @click={named}>3</button>
    <button id="go4" @click={attr_value}>4</button>
    <button id="go5" @click={url}>5</button>
    <button id="go6" @click={url_obj}>6</button>
    <button id="go7" @click={anchor}>7</button>
    <button id="go8" @click={fine}>8</button>
    <button id="go9" @click={append}>9</button>
    <button id="go10" @click={other_doc}>10</button>
    <button id="t1">t</button>
    <a id="t2">l</a>
    <p id="said">{said}</p>
  </div>
}
route GET / = <html><body><Probe/></body></html>
"#;
    let d = app("chrome", src);
    let check = quillo(&d, &keys_dir("check"), &["check", "app.qwe"], &[]);
    assert!(check.status.success(), "{}", err(&check));
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let s = support::serve(&d.join("app.qwe"), &[]);
    let script = r#"(async () => {
  const tick = (ms) => new Promise((r) => setTimeout(r, ms));
  for (let i = 0; i < 300 && !(window[Symbol.for("quillo")] || {}).booted; i++) await tick(30);
  window.__quilloErrors = [];
  // A URL object the page's own script made, switched to a script scheme where Quillo code cannot.
  const a = document.createElement("a"); a.id = "ja"; a.href = "javascript:void(0)";
  window.lib = { u: new URL("javascript:window.PWN5=1"), a };
  const out = {};
  for (const n of [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]) {
    const b = document.getElementById("go" + n);
    b.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); b.click(); await tick(150);
  }
  document.getElementById("t1").click();
  document.body.click();
  await tick(150);
  out.errors = window.__quilloErrors;
  out.pwn = [1, 2, 3, 4, 5].map((n) => window["PWN" + n] ?? null);
  out.onclick = [document.getElementById("t1").getAttribute("onclick"), document.body.getAttribute("onclick"), document.getElementById("t2").getAttribute("href")];
  out.said = document.getElementById("said").textContent;
  out.appended = !!document.getElementById("ja") && document.getElementById("ja").previousElementSibling.id;
  document.body.dataset.result = JSON.stringify(out);
})();"#;
    let tdir = support::temp_dir("f107c-chrome-run");
    std::fs::write(tdir.join("t.js"), script).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let out = Command::new("node")
        .arg(root.join("browser/run.js"))
        .arg(&chrome)
        .arg(format!("http://127.0.0.1:{}/", s.port))
        .arg(tdir.join("profile"))
        .arg("30000")
        .arg(tdir.join("t.js"))
        .output()
        .expect("node");
    let _ = std::fs::remove_dir_all(&tdir);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    assert_eq!(
        r["errors"],
        serde_json::json!([
            "`setAttributeNode` does not set onclick: it runs text as code",
            "`js`: document.body.setAttributeNode does not set onclick: it runs text as code",
            "`setNamedItem` does not set onclick: it runs text as code",
            "`value` of the onclick attribute is not set from Quillo code: it runs text as code",
            "setting `protocol` is not given a javascript: URL",
            "setting `protocol` is not given a javascript: URL",
            "setting `href` is not given a javascript: URL",
            "`appendChild` is not given a node of another document: markup parsed from text runs its handlers on the page"
        ]),
        "{r}"
    );
    assert_eq!(r["pwn"], serde_json::json!([null, null, null, null, null]), "{r}");
    assert_eq!(r["onclick"], serde_json::json!([null, null, "https://a.example/x"]), "{r}");
    assert_eq!(r["said"], "héllo https://a.example/x", "{r}");
    // A link the page made, with a `javascript:` address, given to the page's functions as before.
    assert_eq!(r["appended"], "said", "{r}");
}
