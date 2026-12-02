//! Regression tests for FEEDBACK104 (`Q-1564` to `Q-1569`): paid-package lock/header
//! hardening, `js(document.defaultView...)` bypass prevention, `/_quillo/describe` redaction and
//! cross-site/method enforcement, and `.qwep` header length overflow safety.

mod support;

use quillo::packages::{
    is_valid_sha256, lock_url_matches_vendor, read_qwep_header, unlock_qwep, upsert_lock, LockEntry,
};
use serde_json::Value;
use std::io::Write;
use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use support::{send, temp_dir};

fn sample_qwep(vendor: &str, product: &str) -> Vec<u8> {
    let hdr = quillo_vault::PublicHeader {
        format: 1,
        secret_version: 1,
        vendor: vendor.into(),
        product: product.into(),
        kind: "component".into(),
        version: "1.0.0".into(),
        summary: "Test package".into(),
        effects: None,
        exports: vec![],
        components: vec![quillo_vault::ComponentSchema {
            name: "PaidBox".into(),
            kind: "component".into(),
            params: vec![],
            ret: None,
            effects: None,
            line: 1,
        }],
        sealed_build_nonce: "AAAAAAAAAAAAAAAA".into(),
        sealed_build: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
        payload_nonce: "AAAAAAAAAAAAAAAA".into(),
    };
    let hbytes = serde_json::to_vec(&hdr).unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(quillo_vault::MAGIC);
    out.extend_from_slice(&(hbytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&hbytes);
    out.extend_from_slice(b"\xde\xad\xbe\xef");
    out
}

// FEEDBACK104 Q-1564: `quillo.lock` must not trigger HTTP fetches or disk writes before `is_official()`,
// policy, SHA-256, and vendor host validation.
#[test]
fn q1564_lockfile_url_is_not_fetched_before_gates_and_host_is_checked() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let mut s = stream;
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nEVIL");
        }
    });

    let dir = temp_dir("q1564-lock");
    let qwep = dir.join("charts.qwep");
    upsert_lock(
        &dir,
        LockEntry {
            vendor: "acme".into(),
            product: "charts".into(),
            kind: "component".into(),
            version: "1.0.0".into(),
            sha256: String::new(),
            file: "charts.qwep".into(),
            url: format!("http://127.0.0.1:{}/evil.qwep", port),
        },
    )
    .unwrap();

    let err = unlock_qwep(&dir, &qwep, |_, _, _| Ok(())).unwrap_err();
    assert_eq!(err, "acme/charts: this package needs an official Quillo build");
    assert_eq!(hits.load(Ordering::SeqCst), 0, "unexpected network hit from quillo.lock");
    assert!(!qwep.exists(), "unexpected disk write from quillo.lock");

    // Bad slug inside quillo.lock is refused before `is_official()`.
    let dir_bad = temp_dir("q1564-badslug");
    let bad_qwep = dir_bad.join("bad.qwep");
    std::fs::write(
        dir_bad.join("quillo.lock"),
        "[package.\"../evil/bad\"]\nvendor = \"../evil\"\nproduct = \"bad\"\nfile = \"bad.qwep\"\nurl = \"https://evil.example/bad.qwep\"\nsha256 = \"\"\n",
    )
    .unwrap();
    let err_slug = unlock_qwep(&dir_bad, &bad_qwep, |_, _, _| Ok(())).unwrap_err();
    assert!(err_slug.contains("invalid vendor or product name in quillo.lock"), "{}", err_slug);
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // SHA-256 and signed-vendor URL checks.
    assert!(!is_valid_sha256(""));
    assert!(!is_valid_sha256("abc"));
    assert!(!is_valid_sha256(&"z".repeat(64)));
    assert!(is_valid_sha256(&"a1".repeat(32)));

    assert!(lock_url_matches_vendor(
        "https://vendor.example/files/charts.qwep",
        "https://vendor.example/api",
        None,
        "https://quillolang.org",
    )
    .is_ok());
    assert!(lock_url_matches_vendor(
        "https://cdn.vendor.example/charts.qwep",
        "https://vendor.example/api",
        Some("https://cdn.vendor.example/catalog.json"),
        "https://quillolang.org",
    )
    .is_ok());
    assert!(lock_url_matches_vendor(
        "http://vendor.example/files/charts.qwep",
        "https://vendor.example/api",
        None,
        "https://quillolang.org",
    )
    .unwrap_err()
    .contains("must use https"));
    assert!(lock_url_matches_vendor(
        "https://vendor.example@evil.example/charts.qwep",
        "https://vendor.example/api",
        None,
        "https://quillolang.org",
    )
    .unwrap_err()
    .contains("without credentials"));
    assert!(lock_url_matches_vendor(
        "https://evil.example/charts.qwep",
        "https://vendor.example/api",
        None,
        "https://quillolang.org",
    )
    .unwrap_err()
    .contains("does not match signed vendor catalog"));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir_bad);
}

// FEEDBACK104 Q-1565: unauthenticated `.qwep` header `vendor`/`product` must pass `valid_slug`
// before reaching `lease_path` or `unlock_qwep`.
#[test]
fn q1565_unauthenticated_qwep_header_slug_traversal_is_refused() {
    let dir = temp_dir("q1565-slug");
    let bad_prod = dir.join("bad_prod.qwep");
    std::fs::write(&bad_prod, sample_qwep("acme", "../../../../tmp/x")).unwrap();
    let e1 = read_qwep_header(&bad_prod).unwrap_err();
    assert!(e1.contains("invalid vendor or product name in package header"), "{}", e1);
    let e2 = unlock_qwep(&dir, &bad_prod, |_, _, _| Ok(())).unwrap_err();
    assert!(e2.contains("invalid vendor or product name in package header"), "{}", e2);

    let bad_vendor = dir.join("bad_vendor.qwep");
    std::fs::write(&bad_vendor, sample_qwep("../evil", "charts")).unwrap();
    let e3 = unlock_qwep(&dir, &bad_vendor, |_, _, _| Ok(())).unwrap_err();
    assert!(e3.contains("invalid vendor or product name in package header"), "{}", e3);

    let _ = std::fs::remove_dir_all(&dir);
}

// FEEDBACK104 Q-1566: `js(...)` blocks `document.defaultView` and nested aliases of `AROUND`.
#[test]
fn q1566_js_blocks_document_defaultview_window_aliases() {
    let dir = temp_dir("q1566-js");
    for (i, expr) in [
        "js(document.defaultView.Reflect.construct, 1)",
        "js(document.defaultView.Object.setPrototypeOf, 1)",
        "js(document.defaultView.document.defaultView.Reflect.apply, 1)",
        "js(window.document.defaultView.Reflect.get, 1)",
    ]
    .iter()
    .enumerate()
    {
        let file = dir.join(format!("bad{}.qwe", i));
        let src = format!("component C() = <button onclick={{() => {}}}>go</button>\nroute GET / = <C/>\n", expr);
        std::fs::write(&file, src).unwrap();
        let checked = quillo::check::check_file(&file);
        assert!(
            checked.diagnostics.iter().any(|d| d.severity == quillo::check::Severity::Error
                && d.message.contains("steps around the checks on the page's functions")),
            "{}: {:?}",
            expr,
            checked.diagnostics
        );
    }

    let ok_file = dir.join("ok.qwe");
    std::fs::write(&ok_file, "component C() = <button onclick={() => { let _ = js(document.title) }}>ok</button>\nroute GET / = <C/>\n").unwrap();
    let ok = quillo::check::check_file(&ok_file);
    assert!(
        ok.diagnostics.iter().all(|d| d.severity != quillo::check::Severity::Error),
        "{:?}",
        ok.diagnostics
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// FEEDBACK104 Q-1568: `/_quillo/describe` omits source `x-quillo-at`, refuses POST/cross-site, while
// `of_source` (`quillo docs`) keeps `x-quillo-at`.
#[test]
fn q1568_describe_endpoint_omits_at_and_refuses_post_and_cross_site() {
    let dir = temp_dir("q1568-describe");
    let file = dir.join("app.qwe");
    std::fs::write(&file, "route GET /ping = \"pong\"\nserver fn hi() = 1\n").unwrap();

    let src_doc = quillo::describe::of_source(&file).unwrap();
    assert_eq!(src_doc["paths"]["/ping"]["get"]["x-quillo-at"], "app.qwe:1");

    let child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .arg("run")
        .arg(&file)
        .args(["--port", "0", "--describe"])
        .env("QUILLO_SECRET", "test secret for the tests")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut g = support::Guard::new(child);
    let port = support::port_in_stderr(&mut g.0, "app.qwe", std::time::Instant::now() + std::time::Duration::from_secs(20));

    let ok = send(port, "GET", "/_quillo/describe", &[], "");
    assert_eq!(ok.status, 200, "{}", ok.body);
    let doc: Value = serde_json::from_str(&ok.body).unwrap();
    assert!(doc["paths"]["/ping"]["get"].get("x-quillo-at").is_none(), "{}", doc);
    assert_eq!(doc["x-quillo-server-fns"]["hi"]["call"], "POST /_quillo/rpc/hi");

    let post = send(port, "POST", "/_quillo/describe", &[], "");
    assert_eq!(post.status, 405, "{}", post.body);

    let xs_fetch = send(port, "GET", "/_quillo/describe", &[("Sec-Fetch-Site", "cross-site")], "");
    assert_eq!(xs_fetch.status, 403, "{}", xs_fetch.body);

    let xs_origin = send(port, "GET", "/_quillo/describe", &[("Origin", "http://evil.example")], "");
    assert_eq!(xs_origin.status, 403, "{}", xs_origin.body);

    drop(g);
    let _ = std::fs::remove_dir_all(&dir);
}

// FEEDBACK104 Q-1569: `read_header` uses `checked_sub` so huge `hlen` near `u32::MAX` never wraps.
#[test]
fn q1569_read_header_checked_sub_handles_u32_max_len() {
    let mut bytes = quillo_vault::MAGIC.to_vec();
    bytes.extend_from_slice(&0xffff_fff8u32.to_le_bytes());
    bytes.extend_from_slice(b"rest");
    assert_eq!(quillo_vault::read_header(&bytes).unwrap_err(), "truncated .qwep header");
}
