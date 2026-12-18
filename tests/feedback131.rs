//! FEEDBACK131.md's fixes (branch feedback131), each by its issue: what a phone app carries, what
//! its backup has, and who may run a script in a debug build. The shells themselves were run on
//! an emulator and a simulator (the report says how); these hold what they are built from.
#![cfg(unix)]

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{}: {}", path, e))
}

/// A program's folder with `files` beside a main.qwe, and an app.toml of `toml`.
fn program(name: &str, toml: &str, files: &[(&str, &[u8])]) -> PathBuf {
    let d = support::temp_dir(&format!("f131-{}", name)).join("prog");
    let toml = format!("icon = \"main.qwe\"\n{}", toml);
    for (f, bytes) in [("main.qwe", "route GET / = \"x\"\n".as_bytes()), ("app.toml", toml.as_bytes())].iter().chain(files) {
        let p = d.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    d
}

/// The builds' own way: app-config.sh read under `set -e`, then the copy. Whether it went on, all
/// that was said, and the files that went in.
fn copy(prog: &Path) -> (bool, String, Vec<String>) {
    let out = prog.with_file_name("out");
    std::fs::create_dir_all(&out).unwrap();
    let o = Command::new("sh")
        .args(["-c", "set -e; prog=$1; . \"$2\"; app_copy_program \"$1\" \"$3\"; echo went on", "sh"])
        .arg(prog)
        .arg(root().join("mobile/app-config.sh"))
        .arg(&out)
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let mut files = Vec::new();
    let mut todo = vec![out.clone()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                todo.push(e.path())
            } else {
                files.push(e.path().strip_prefix(&out).unwrap().display().to_string())
            }
        }
    }
    files.sort();
    assert_eq!(o.status.success(), said.contains("went on"), "{}", said);
    (o.status.success(), said, files)
}

/// A key's PEM text, made here: base64 of nothing, as long as a real one's.
fn pem(kind: &str) -> String {
    format!("-----BEGIN {0}-----\n{1}\n{1}\n-----END {0}-----\n", kind, "QUJD".repeat(16))
}

fn der(version: &[u8]) -> Vec<u8> {
    let body = [version, &[0x30, 0x0d, 0x06, 0x09][..], &[7u8; 300][..]].concat();
    [&[0x30, 0x82, (body.len() >> 8) as u8, body.len() as u8][..], &body].concat()
}

// Q-2150: a program's folder with a private key in it went into every app whole. Each kind a key
// comes in is known by what it holds, whatever its name, and nothing is copied.
#[test]
fn q2150_a_private_key_stops_the_build_by_what_it_holds() {
    let long = "x".repeat(40);
    let kinds: Vec<(&str, Vec<u8>, &str)> = vec![
        ("certs/tls.txt", pem("PRIVATE KEY").into_bytes(), "a private key"),
        ("rsa.txt", pem("RSA PRIVATE KEY").into_bytes(), "a private key"),
        ("ssh.txt", pem("OPENSSH PRIVATE KEY").into_bytes(), "a private key"),
        ("locked.txt", pem("RSA PRIVATE KEY").replacen("-----\n", "-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\n", 1).into_bytes(), "a private key"),
        ("crlf.txt", pem("EC PRIVATE KEY").replace('\n', "\r\n").into_bytes(), "a private key"),
        ("mail.asc", pem("PGP PRIVATE KEY BLOCK").replacen("-----\n", "-----\nVersion: 1\n\n", 1).into_bytes(), "a private key"),
        ("after a cert.txt", format!("{}{}", pem("CERTIFICATE"), pem("PRIVATE KEY")).into_bytes(), "a private key"),
        ("code.qwe", format!("let k = \"{}\"\n", pem("PRIVATE KEY").replace('\n', "\\n")).into_bytes(), "a private key"),
        ("pkcs8.bin", der(&[2, 1, 0]), "a private key"),
        ("store.bin", der(&[2, 1, 3]), "a PKCS#12 keystore"),
        ("store.dat", [&[0xfe, 0xed, 0xfe, 0xed][..], &[0; 30]].concat(), "a Java keystore"),
        ("cloud.json", format!("{{\n  \"type\": \"service_account\",\n  \"private_key\": \"{}\"\n}}", long).into_bytes(), "credentials with a private key"),
        ("jwk.json", format!("{{\"kty\":\"OKP\",\"d\":\"{}\"}}", long).into_bytes(), "a private key (JWK)"),
        ("größe/名前.txt", pem("PRIVATE KEY").into_bytes(), "a private key"),
        ("win.txt", format!("PuTTY-User-Key-File-3: ssh-ed25519\n{}", long).into_bytes(), "a PuTTY private key"),
    ];
    for (i, (file, bytes, why)) in kinds.iter().enumerate() {
        let (ok, said, files) = copy(&program(&format!("kind-{}", i), "", &[(file, bytes)]));
        assert!(!ok && files.is_empty(), "{}: {:?}\n{}", file, files, said);
        assert!(said.contains(&format!("\n  {}: {}\n", file, why)), "{}: {}", file, said);
        assert!(said.contains(&format!("bundle = [\"{}\"]", file)), "{}: {}", file, said);
        // What it holds is not said.
        assert!(!said.contains("QUJD") && !said.contains(&long), "{}", said);
    }
}

// By the names such files have, whatever they hold; all of them are said, in order.
#[test]
fn q2150_the_names_keys_have_stop_it_too() {
    let names = ["App.P12", "a/id_ed25519", "b.key", "c.pfx", "config/credentials.json", "d.jks", "e.keystore", "f.p8", "id_rsa", "secrets.toml", "service-account-prod.json"];
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, &b"nothing"[..])).collect();
    let (ok, said, copied) = copy(&program("names", "", &files));
    assert!(!ok && copied.is_empty(), "{}", said);
    let mut at = 0;
    for n in names {
        let here = said.find(&format!("\n  {}: named as ", n)).unwrap_or_else(|| panic!("{}: {}", n, said));
        assert!(here > at, "{}", said);
        at = here;
    }
}

// What is public, and what only speaks of a key, goes in as before: so does a folder with neither,
// where a search that finds nothing once ended the build without a word.
#[test]
fn q2150_what_is_no_private_key_goes_in() {
    let (ok, said, files) = copy(&program("clean", "", &[]));
    assert!(ok && files == ["app.toml", "main.qwe"], "{:?} {}", files, said);
    let ok_files: Vec<(&str, Vec<u8>)> = vec![
        ("ca.pem", pem("CERTIFICATE").into_bytes()),
        ("cert.der", [&[0x30, 0x82, 1, 0, 0x30, 0x82][..], &[5; 250]].concat()),
        ("check.qwe", b"fn ok(t) {\n    return t.starts_with(\"-----BEGIN PRIVATE KEY-----\") && len(t) > 100\n}\n".to_vec()),
        ("docs/help.md", b"-----BEGIN PRIVATE KEY-----\nMIIE...\n-----END PRIVATE KEY-----\n{ \"private_key\": \"...\" }\n".to_vec()),
        ("empty.txt", Vec::new()),
        ("id_ed25519.pub", b"ssh-ed25519 AAAA ana".to_vec()),
        ("jwks.json", format!("{{\"keys\":[{{\"kty\":\"OKP\",\"x\":\"{}\"}}]}}", "x".repeat(43)).into_bytes()),
        ("keys.txt", b"0.5 is a number\n0\x02 and bytes".to_vec()),
        ("secrets.qwe", b"// A page about secrets\n".to_vec()),
        ("with space.txt", b"x".to_vec()),
    ];
    let files: Vec<(&str, &[u8])> = ok_files.iter().map(|(n, b)| (*n, &b[..])).collect();
    let (ok, said, copied) = copy(&program("public", "", &files));
    assert!(ok && !said.contains("not built"), "{}", said);
    let mut want: Vec<String> = ok_files.iter().map(|(n, _)| n.to_string()).chain(["app.toml".into(), "main.qwe".into()]).collect();
    want.sort();
    assert_eq!(copied, want);
}

// app.toml's `bundle` takes one in by its name: that one alone, said at the build. A name that is
// no file of the app's, or a list that cannot be read, stops it.
#[test]
fn q2150_bundle_takes_a_file_in_by_name() {
    let key = pem("PRIVATE KEY");
    let files: &[(&str, &[u8])] = &[("certs/demo key.pem", key.as_bytes()), ("b.key", b"x")];
    let (ok, said, copied) = copy(&program("both", "bundle = [\"./certs/demo key.pem\", 'b.key'] # for everyone\n", files));
    assert!(ok && copied == ["app.toml", "b.key", "certs/demo key.pem", "main.qwe"], "{:?} {}", copied, said);
    assert!(said.contains("taken in as app.toml's bundle says: b.key certs/demo key.pem"), "{}", said);
    let (ok, said, copied) = copy(&program("one", "bundle = \"b.key\"\n", files));
    assert!(!ok && copied.is_empty() && said.contains("\n  certs/demo key.pem: a private key\n") && !said.contains("  b.key:"), "{}", said);
    let (ok, said, _) = copy(&program("typo", "bundle = [\"b.key\", \"certs/demo.pem\"]\n", files));
    assert!(!ok && said.contains("app.toml: bundle names \"certs/demo.pem\", which is not among the files that go into the app"), "{}", said);
    for bad in ["bundle = [\"b.key\"", "bundle = [", "bundle = [b.key]", "bundle = [\"b.key\" \"c.key\"]"] {
        let (ok, said, _) = copy(&program("bad", &format!("{}\n", bad), files));
        assert!(!ok && said.contains("bundle is a list of files on one line"), "{}: {}", bad, said);
    }
    // `quillo check` knows the key, and says it among those app.toml takes.
    let d = program("check", "bundle = [\"b.key\"]\nbundel = [\"b.key\"]\n", files);
    let said: Vec<String> = quillo::pwa::check(&d, "app.toml").iter().map(|d| d.message.clone()).filter(|m| m.contains("bund")).collect();
    assert_eq!(said, ["`bundel` is read by no one: `bundle`?"]);
}

// `env.NAME` is public by design: one whose name says it is a secret is taken, and said, without
// its value. KEY alone is not such a name.
#[test]
fn q2150_an_env_named_as_a_secret_is_said() {
    let (ok, said, _) = copy(&program("env", "env.STRIPE_SECRET_KEY = \"sk_live_123\"\n  env.db_password= \"hunter2\"\nenv.MAPS_KEY = \"abc\"\nenv.TOKENIZER = \"t\"\nenv.API_URL = \"https://x\"\n# env.OLD_TOKEN = \"x\"\n", &[]));
    assert!(ok, "{}", said);
    let named: Vec<&str> = said.lines().filter_map(|l| l.strip_prefix("app.toml: env.")?.split(' ').next()).collect();
    assert_eq!(named, ["STRIPE_SECRET_KEY", "db_password"], "{}", said);
    assert!(!said.contains("sk_live_123") && !said.contains("hunter2"), "{}", said);
}

// Both builds copy the program before the runtime is compiled, so a stop comes at once.
#[test]
fn q2150_both_builds_look_before_they_compile() {
    for (script, compile) in [("mobile/ios/build.sh", "cargo build --release"), ("mobile/android/build.sh", "cargo ndk -t")] {
        let s = read(script);
        let (copy, build) = (s.find("\napp_copy_program \"$prog\"").expect("the copy"), s.find(compile).expect("the compile"));
        assert!(copy < build, "{}", script);
    }
}

// Q-2151: the key and the cookie jar stay out of a backup, at the paths the runtime writes them
// at, and the database stays in.
#[test]
fn q2151_a_backup_has_the_data_and_neither_the_key_nor_the_jar() {
    let (mobile, embed, main) = (read("src/mobile.rs"), read("src/embed.rs"), read("mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt"));
    assert!(mobile.contains("data.join(\".quillo-secret\")") && embed.contains("data.join(\".quillo\").join(\"cookies.json\")"));
    assert!(main.contains("File(filesDir, \"quillo\")") && main.contains("File(filesDir, \"bundle\")"));
    let manifest = read("mobile/android/app/src/main/AndroidManifest.xml");
    assert!(manifest.contains("android:dataExtractionRules=\"@xml/data_extraction_rules\"") && manifest.contains("android:fullBackupContent=\"@xml/full_backup_content\""));
    for (file, parts) in [("data_extraction_rules", vec!["cloud-backup", "device-transfer"]), ("full_backup_content", vec!["full-backup-content"])] {
        let x = read(&format!("mobile/android/app/src/main/res/xml/{}.xml", file));
        for part in parts {
            let at = x.find(&format!("<{}>", part)).unwrap_or_else(|| panic!("{}: {}", part, x));
            let inside = &x[at..x[at..].find(&format!("</{}>", part)).unwrap() + at];
            let out: Vec<&str> = inside.lines().filter_map(|l| l.trim().strip_prefix("<exclude domain=\"file\" path=\"")?.strip_suffix("\" />")).collect();
            assert_eq!(out, ["quillo/.quillo-secret", "quillo/.quillo/", "bundle/"], "{}", part);
            assert!(!inside.contains("<include"), "{}", inside);
        }
    }
    let swift = read("mobile/ios/Quillo/App.swift");
    assert!(swift.contains("isExcludedFromBackup = true") && swift.contains("stayHere(jar)") && swift.contains("stayHere(data.appendingPathComponent(\".quillo-secret\"))"));
}

// Q-2152: the one way a launch script is taken, and the helper that gives it. (On an emulator: one
// with no token, a wrong one, and one used twice are refused.)
#[test]
fn q2152_a_launch_script_needs_the_token_adb_wrote() {
    let k = read("mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt");
    assert_eq!(k.matches("pendingEvals.add(").count(), 1);
    let f = &k[k.find("private fun launchScripts").unwrap()..];
    let at = |what: &str| f.find(what).unwrap_or_else(|| panic!("{}", what));
    assert!(at("if (!debuggable) return") < at("file.delete()"));
    assert!(at("file.delete()") < at("token.length < 16 || !java.security.MessageDigest.isEqual"));
    assert!(at("MessageDigest.isEqual") < at("pendingEvals.add("));

    // The helper, with an adb that writes down what it was given.
    let d = support::temp_dir("f131-adb");
    let adb = d.join("adb");
    std::fs::write(&adb, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{0}/said'\ncase \"$*\" in *run-as*) cat > '{0}/token' ;; esac\n", d.display())).unwrap();
    std::fs::set_permissions(&adb, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let launch = |args: &[&str]| Command::new("sh").arg(root().join("mobile/android/launch.sh")).args(args).env("ADB", &adb).output().unwrap();
    let o = launch(&["org.example.notes", "document.title = 'é \"x\"'", "go()"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let token = std::fs::read_to_string(d.join("token")).unwrap();
    assert!(token.len() == 32 && token.bytes().all(|b| b.is_ascii_alphanumeric()), "{}", token);
    let said = std::fs::read_to_string(d.join("said")).unwrap();
    let start = said.lines().last().unwrap();
    assert_eq!(start, format!("shell am start -n org.example.notes/org.quillolang.app.MainActivity --es token {} --es eval base64:ZG9jdW1lbnQudGl0bGUgPSAnw6kgIngiJw== --es eval2 base64:Z28oKQ==", token));
    // Another launch, another token.
    launch(&["org.example.notes"]);
    assert_ne!(std::fs::read_to_string(d.join("token")).unwrap(), token);
    let before = std::fs::read_to_string(d.join("said")).unwrap();
    for bad in [&["x; reboot"][..], &[""], &["org.example.notes", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10"], &[]] {
        assert_eq!(launch(bad).status.code(), Some(2), "{:?}", bad);
    }
    assert_eq!(std::fs::read_to_string(d.join("said")).unwrap(), before);
}

// Q-2153: Safari's inspector opens an iOS app's pages in what is built to work on, not in a build
// for the App Store or `--release`; the app reads which from its Info.plist, closed when it says
// nothing.
#[test]
fn q2153_a_store_build_is_closed_to_the_inspector() {
    let swift = read("mobile/ios/Quillo/App.swift");
    assert!(swift.contains("web.isInspectable = (Bundle.main.object(forInfoDictionaryKey: \"QuilloInspectable\") as? Bool) ?? false"));
    assert!(!swift.contains("isInspectable = true"));
    let b = read("mobile/ios/build.sh");
    assert!(b.contains("--release) device=1; release=1 ;;") && b.contains("--archive) device=1; archive=1; release=1 ;;"));
    assert!(b.contains("if [ -n \"$release\" ]; then plutil -replace QuilloInspectable -bool NO \"$plist\"; else plutil -replace QuilloInspectable -bool YES \"$plist\"; fi"));
}

// Q-2154: on iOS the wire is the program's pages' alone, as on Android: its messages are taken from
// `quillo://app` only, sent to it only, and the shell's script does nothing on another page; the
// site keeps `window.quilloNative`.
#[test]
fn q2154_the_wire_is_the_programs_pages_alone() {
    let s = read("mobile/ios/Quillo/App.swift");
    let wire = &s[s.find("final class Wire").unwrap()..];
    let wire = &wire[..wire.find("\n}\n").unwrap()];
    assert!(wire.contains("programItself(message.frameInfo.securityOrigin)") && !wire.contains("programOwns("), "{}", wire);
    assert!(wire.contains("web.url?.scheme == \"quillo\", web.url?.host == \"app\""), "{}", wire);
    assert!(s.contains("return \"if (location.protocol === \\\"quillo:\\\" && location.host === \\\"app\\\") {\\n\\(String(cString: js))\\n}\""));
    let item = &s[s.find("func programItself").unwrap()..];
    assert!(item[..item.find("\n}").unwrap()].contains("o.protocol == \"quillo\" && o.host == \"app\""));
    // The bridge still answers the site.
    assert!(s.contains("guard message.frameInfo.isMainFrame, programOwns(message.frameInfo.securityOrigin) else { return replyHandler(nil, \"not from the program\") }"));
}

// Q-2156: Android's pages' console goes to the system's log in a debug build only.
#[test]
fn q2156_a_release_builds_console_stays_out_of_the_log() {
    let k = read("mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt");
    let f = &k[k.find("override fun onConsoleMessage").unwrap()..];
    let f = &f[..f.find("return true").unwrap()];
    assert!(f.contains("FLAG_DEBUGGABLE") && f.contains("if (debuggable) Log.i(\"quillo-page\""), "{}", f);
}
