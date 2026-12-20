use quillo::packages::{
    parse_lock, read_license_key, read_lock, read_qwep_header, remove_lock, upsert_lock,
    vendor_env_key, LockEntry,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

fn temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let d = std::env::temp_dir().join(format!(
        "quillo-f100-{}-{}-{}",
        tag,
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make_sample_qwep(
    vendor: &str,
    product: &str,
    kind: &str,
    components: Vec<quillo_vault::ComponentSchema>,
    exports: Vec<quillo_vault::ExportSchema>,
) -> Vec<u8> {
    let hdr = quillo_vault::PublicHeader {
        format: 1,
        secret_version: 1,
        vendor: vendor.into(),
        product: product.into(),
        kind: kind.into(),
        version: "1.2.0".into(),
        summary: "Paid test package".into(),
        effects: None,
        exports,
        components,
        sealed_build_nonce: "AAAAAAAAAAAAAAAA".into(),
        sealed_build: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
        payload_nonce: "AAAAAAAAAAAAAAAA".into(),
    };
    let hbytes = serde_json::to_vec(&hdr).unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(quillo_vault::MAGIC);
    out.extend_from_slice(&(hbytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&hbytes);
    // Opaque ciphertext bytes (never decrypted in stub build).
    out.extend_from_slice(b"\xde\xad\xbe\xef\x00\x11\x22\x33");
    out
}

#[test]
fn q1511_open_stub_reads_header_but_refuses_unlock_add_and_pack() {
    assert!(!quillo_vault::is_official());
    let dir = temp_dir("stub");
    let qwep = dir.join("charts.qwep");
    let bytes = make_sample_qwep(
        "acme",
        "charts",
        "component",
        vec![quillo_vault::ComponentSchema {
            name: "Chart".into(),
            kind: "component".into(),
            params: vec![("title".into(), "str".into())],
            ret: None,
            effects: None,
            line: 1,
        }],
        vec![],
    );
    std::fs::write(&qwep, &bytes).unwrap();

    // Public header inspection succeeds in open builds without a key or official vault.
    let hdr = read_qwep_header(&qwep).unwrap();
    assert_eq!(hdr.vendor, "acme");
    assert_eq!(hdr.product, "charts");
    assert_eq!(hdr.components.len(), 1);
    assert_eq!(hdr.components[0].name, "Chart");

    // Unlocking fails clearly telling the user an official Quillo build is required.
    let err = quillo::packages::unlock_qwep(&dir, &qwep, |_, _, _| Ok(())).unwrap_err();
    assert!(err.contains("needs an official Quillo build"), "got: {}", err);

    // `quillo pack` & `quillo add` refuse on open stub builds cleanly.
    let src = dir.join("src.qwe");
    std::fs::write(&src, "component Chart(title: str) = <div>{title}</div>\n").unwrap();
    assert_eq!(
        quillo::packages::pack_main(&[
            src.display().to_string(),
            "--vendor".into(),
            "acme".into(),
            "--product".into(),
            "charts".into(),
            "--version".into(),
            "1.0.0".into(),
        ]),
        1
    );
    // A plugin is read for what it offers first, and refused the same (FEEDBACK43.md, Q-496; branch
    // release-097).
    let plugin = dir.join("put.qwer");
    std::fs::write(&plugin, "//! effects: fs\npub fn put(v: String) -> bool { !v.is_empty() }\n").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo"))
        .arg("pack")
        .arg(&plugin)
        .args(["--vendor", "acme", "--product", "put", "--version", "1.0.0", "--out"])
        .arg(dir.join("put.qwep"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("acme/put: packing paid .qwep packages requires an official Quillo build"), "{:?}", out);
    assert!(!dir.join("put.qwep").exists());
    assert_eq!(
        quillo::packages::add_main(&[
            "acme".into(),
            "component".into(),
            "charts".into(),
            "--dir".into(),
            dir.display().to_string(),
            "--license-key".into(),
            "ql_test_1234567890abcdef".into(),
        ]),
        1
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn q1514_q1518_check_reads_qwep_headers_and_enforces_package_policy() {
    let dir = temp_dir("check-policy");
    let qwep = dir.join("widget.qwep");
    std::fs::write(
        &qwep,
        make_sample_qwep(
            "acme",
            "widget",
            "component",
            vec![quillo_vault::ComponentSchema {
                name: "PaidBadge".into(),
                kind: "component".into(),
                params: vec![("label".into(), "str".into())],
                ret: None,
                effects: None,
                line: 1,
            }],
            vec![],
        ),
    )
    .unwrap();

    let main_ok = dir.join("main.qwe");
    std::fs::write(
        &main_ok,
        "use \"widget.qwep\"\n\nroute GET / = <div><PaidBadge label=\"ok\"/></div>\n",
    )
    .unwrap();
    let ok = quillo::check::check_file(&main_ok);
    let errs: Vec<_> = ok
        .diagnostics
        .iter()
        .filter(|d| d.severity == quillo::check::Severity::Error)
        .collect();
    assert!(errs.is_empty(), "unexpected errors: {:?}", errs);

    // Calling PaidBadge without required prop reports a type/argument error.
    let main_bad = dir.join("bad.qwe");
    std::fs::write(
        &main_bad,
        "use \"widget.qwep\"\n\nroute GET / = <div><PaidBadge/></div>\n",
    )
    .unwrap();
    let bad = quillo::check::check_file(&main_bad);
    assert!(
        bad.diagnostics
            .iter()
            .any(|d| d.severity == quillo::check::Severity::Error && d.message.contains("label")),
        "expected missing prop error, got: {:?}",
        bad.diagnostics
    );

    // `[packages]` policy rules narrow across layers (`vendors`, `paid = false`).
    let mut pol = quillo::policy::Policy::default();
    pol.add(PathBuf::from("host.toml").as_path(), "[packages]\nvendors = [\"acme\", \"stripe\"]\n")
        .unwrap();
    pol.add(PathBuf::from("app.toml").as_path(), "[packages]\nvendors = [\"stripe\"]\n")
        .unwrap();
    assert!(pol.package("stripe", "pay").is_ok());
    let refused_v = pol.package("acme", "widget").unwrap_err();
    assert!(refused_v.contains("app.toml"), "{}", refused_v);

    let mut no_paid = quillo::policy::Policy::default();
    no_paid
        .add(PathBuf::from("host.toml").as_path(), "[packages]\npaid = false\n")
        .unwrap();
    let refused_p = no_paid.package("stripe", "pay").unwrap_err();
    assert!(refused_p.contains("packages.paid = false"), "{}", refused_p);
    assert!(no_paid.summary().contains("no paid packages"));
    assert!(no_paid.report().contains("packages.paid = false"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// A packed plugin's functions do what its header says, one bit for each effect as they were written
/// before a program's databases had bits of their own; one that does not say may do anything
/// (FEEDBACK43.md, Q-496; branch release-097).
#[test]
fn a_packed_plugins_effects_are_read_from_its_header() {
    let dir = temp_dir("plugin-effects");
    let export = |name: &str, effects| quillo_vault::ExportSchema { name: name.into(), params: vec![("v".into(), "str".into())], ret: "str".into(), fails: false, effects, line: 1 };
    let bits = |e: &[&str]| Some(quillo::ast::effects_packed(e.iter().fold(0, |m, e| m | quillo::ast::effect_bit(e))));
    let exports = vec![export("put", bits(&["fs"])), export("keep", bits(&["db", "http"])), export("pure", bits(&[])), export("any", None)];
    std::fs::write(dir.join("kit.qwep"), make_sample_qwep("acme", "kit", "plugin", vec![], exports)).unwrap();
    let said = |main: &str| -> Vec<String> {
        std::fs::write(dir.join("main.qwe"), format!("use \"kit.qwep\"\n{}", main)).unwrap();
        quillo::check::check_file(&dir.join("main.qwe")).diagnostics.iter().filter(|d| d.severity == quillo::check::Severity::Error).map(|d| format!("{} {}", d.line, d.message)).collect()
    };
    assert_eq!(said("fn a() with fs = put(\"x\")\nfn b() with db, http = keep(\"x\")\nfn c() with time = pure(\"x\")\nfn d() = any(\"x\")\n"), [] as [&str; 0]);
    let e = said("fn a() with time = put(\"x\")\nfn b() with db = keep(\"x\")\nfn c() with db.main = keep(\"x\")\nfn d() with time = any(\"x\")\n");
    assert_eq!(e.len(), 4, "{:?}", e);
    assert!(e[0].starts_with("2 `put` needs the fs effect, but `a` is declared `with time`"), "{:?}", e);
    assert!(e[1].starts_with("3 `keep` needs the http effect, but `b` is declared `with db`"), "{:?}", e);
    assert!(e[2].starts_with("4 `keep` needs the ") && e[2].contains("http"), "{:?}", e);
    assert!(e[3].starts_with("5 `any` ") && e[3].contains("`d`"), "{:?}", e);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn q1516_lockfile_site_env_and_leaked_key_warnings() {
    let dir = temp_dir("lock-env");
    assert_eq!(vendor_env_key("acme-labs"), "QUILLO_LICENSE_ACME_LABS");

    // Lockfile rejects embedded license keys.
    assert!(parse_lock(
        "[package.\"acme/charts\"]\nvendor = \"acme\"\nproduct = \"charts\"\nlicense_key = \"secret\"\nfile = \"charts.qwep\"\n"
    )
    .is_err());

    upsert_lock(
        &dir,
        LockEntry {
            vendor: "acme".into(),
            product: "charts".into(),
            kind: "component".into(),
            version: "1.2.0".into(),
            sha256: "a".repeat(64),
            file: "charts.qwep".into(),
            url: "https://acme.example/charts.qwep".into(),
        },
    )
    .unwrap();
    let entries = read_lock(&dir).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].product, "charts");
    assert!(remove_lock(&dir, "acme", "charts").unwrap());
    assert!(read_lock(&dir).unwrap().is_empty());

    // `.env` never provides QUILLO_LICENSE_*, while `site.env` does.
    let dot_env = dir.join(".env");
    std::fs::write(&dot_env, "QUILLO_LICENSE_ACME=ql_live_from_dotenv_123456\nOTHER_VAR=hello\n").unwrap();
    let parsed_env = quillo::dotenv::read(&dot_env).unwrap();
    assert!(!parsed_env.contains_key("QUILLO_LICENSE_ACME"));
    assert_eq!(parsed_env.get("OTHER_VAR").map(String::as_str), Some("hello"));

    assert_eq!(read_license_key(&dir, "acme"), None);
    std::fs::write(dir.join("site.env"), "QUILLO_LICENSE_ACME=ql_live_from_site_env_999\n").unwrap();
    assert_eq!(read_license_key(&dir, "acme").as_deref(), Some("ql_live_from_site_env_999"));

    // `quillo check` warns on license key in `.env` and key-shaped literal in `.qwe`.
    let main_file = dir.join("main.qwe");
    std::fs::write(
        &main_file,
        "let k = \"ql_live_0123456789abcdef\"\nroute GET / = k\n",
    )
    .unwrap();
    let a = quillo::check::check_file(&main_file);
    assert!(
        a.diagnostics.iter().any(|d| d.severity == quillo::check::Severity::Warning && d.message.contains("site.env") && d.message.contains("QUILLO_LICENSE_ACME")),
        "expected .env warning: {:?}",
        a.diagnostics
    );
    assert!(
        a.diagnostics.iter().any(|d| d.severity == quillo::check::Severity::Warning && d.message.contains("license key")),
        "expected key literal warning: {:?}",
        a.diagnostics
    );

    let _ = std::fs::remove_dir_all(&dir);
}
