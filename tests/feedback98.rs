//! Regression tests for FEEDBACK98 (F98-1..F98-5 and verified review leads).

mod support;

use std::path::Path;
use std::process::Command;
use support::{send, serve_with, temp_dir};

fn make_cert(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let ca_key = dir.join("ca.key");
    let ca_cert = dir.join("ca.pem");
    let srv_key = dir.join("srv.key");
    let srv_csr = dir.join("srv.csr");
    let srv_cert = dir.join("srv.pem");
    let ext = dir.join("ext.cnf");
    std::fs::write(
        &ext,
        "basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("openssl").args(args).output().unwrap();
        assert!(out.status.success(), "openssl {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    run(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=Test CA", "-addext", "basicConstraints=critical,CA:TRUE", "-keyout", ca_key.to_str().unwrap(), "-out", ca_cert.to_str().unwrap()]);
    run(&["req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost", "-keyout", srv_key.to_str().unwrap(), "-out", srv_csr.to_str().unwrap()]);
    run(&["x509", "-req", "-in", srv_csr.to_str().unwrap(), "-CA", ca_cert.to_str().unwrap(), "-CAkey", ca_key.to_str().unwrap(), "-CAcreateserial", "-days", "2", "-extfile", ext.to_str().unwrap(), "-out", srv_cert.to_str().unwrap()]);
    (ca_cert, srv_cert, srv_key)
}

#[test]
fn f98_1_jit_list_loop_mismatch_and_f98_2_max_compute_h2_h3() {
    // F98-1: list loop with type mismatch at index 256 (after WARM=256) must not hang under JIT.
    let d = temp_dir("fb98-jit-compute");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
route POST /sum { json: list } {
    let t = 0
    for x in json { t = t + x }
    { total: t }
}
route POST /sumf { json: list } {
    let t = 0.0
    for x in json { t = t + x }
    { total: t }
}
route GET /fast = "ok"
"#,
    )
    .unwrap();
    let s = serve_with(&main, &[]);
    let mut ints_plus_float: Vec<serde_json::Value> = vec![serde_json::json!(1); 256];
    ints_plus_float.push(serde_json::json!(0.5));
    let body1 = serde_json::to_string(&ints_plus_float).unwrap();
    let r1 = send(s.port, "POST", "/sum", &[("content-type", "application/json")], &body1);
    assert_eq!(r1.status, 200, "{}", r1.body);
    assert!(r1.body.contains("256.5"), "{}", r1.body);

    let mut floats_plus_int: Vec<serde_json::Value> = vec![serde_json::json!(1.0); 256];
    floats_plus_int.push(serde_json::json!(2));
    let body2 = serde_json::to_string(&floats_plus_int).unwrap();
    let r2 = send(s.port, "POST", "/sumf", &[("content-type", "application/json")], &body2);
    assert_eq!(r2.status, 200, "{}", r2.body);
    assert!(r2.body.contains("258"), "{}", r2.body);

    let mut ints_plus_str: Vec<serde_json::Value> = vec![serde_json::json!(1); 256];
    ints_plus_str.push(serde_json::json!("x"));
    let body3 = serde_json::to_string(&ints_plus_str).unwrap();
    let r3 = send(s.port, "POST", "/sum", &[("content-type", "application/json")], &body3);
    assert_eq!(r3.status, 200, "{}", r3.body);
    assert!(r3.body.contains("256x"), "{}", r3.body);
    assert_eq!(send(s.port, "GET", "/fast", &[], "").status, 200);
    drop(s);

    // F98-2: --max-compute applies on HTTP/1.1, HTTP/2 (TLS + h2c), and HTTP/3, while sleeping stays allowed.
    let (_ca, cert, key) = make_cert(&d);
    let slow_srv = d.join("slow.qwe");
    std::fs::write(
        &slow_srv,
        r#"
route GET /slow {
    let s = 0
    for i in 0..80000000 { s = s + i }
    str(s)
}
route GET /sleep_ok {
    sleep(400)
    "slept"
}
route GET /fast = "ok"
"#,
    )
    .unwrap();
    let s_tls = serve_with(
        &slow_srv,
        &["--https", "--tls-cert", cert.to_str().unwrap(), "--tls-key", key.to_str().unwrap(), "--max-compute", "250ms"],
    );
    let s_plain = serve_with(&slow_srv, &["--max-compute", "250ms"]);
    let cli = d.join("cli.qwe");
    std::fs::write(
        &cli,
        format!(
            r#"
fn must(ok, msg) {{
    if !ok {{
        print("FAIL: " + msg)
        exit(1)
    }}
}}
let ca = {ca}
let t0 = now()
let r1 = http.get("https://127.0.0.1:{tls_port}/slow", {{}}, {{ http: "1", ca: ca, public_only: false }})
must(r1.status == 500, `h1 status ${{r1.status}}`)
let r2 = http.get("https://127.0.0.1:{tls_port}/slow", {{}}, {{ http: "2", ca: ca, public_only: false }})
must(r2.status == 500, `h2 status ${{r2.status}}`)
let r3 = http.get("https://localhost:{tls_port}/slow", {{}}, {{ http: "3", ca: ca, public_only: false }})
must(r3.status == 500, `h3 status ${{r3.status}}`)
let rh2c = http.get("http://127.0.0.1:{plain_port}/slow", {{}}, {{ http: "h2c", public_only: false }})
must(rh2c.status == 500, `h2c status ${{rh2c.status}}`)
must(now() - t0 < 5000, `compute limit took too long: ${{now() - t0}}`)

let rsleep = http.get("https://127.0.0.1:{tls_port}/sleep_ok", {{}}, {{ http: "2", ca: ca, public_only: false }})
must(rsleep.status == 200 && rsleep.body == "slept", `sleep_ok failed: ${{rsleep}}`)
print("COMPUTE_OK")
"#,
            ca = "\"ca.pem\"",
            tls_port = s_tls.port,
            plain_port = s_plain.port,
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", cli.to_str().unwrap()]).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && stdout.contains("COMPUTE_OK"), "stdout={}\nstderr={}", stdout, stderr);
}

#[test]
fn f98_3_forged_upload_record_rejected() {
    let d = temp_dir("fb98-upload");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
server fn add_photo(file: map) -> str {
    if file.size > 1000 { return "too big" }
    if file.type != "image/png" { return "not png" }
    let r = save_upload(file, "uploads/out.bin")
    r.error ?? str(r)
}
server fn peek_photo(file: map) -> str {
    let r = read_upload(file)
    r.error ?? str(r)
}
route POST /up {
    let f = request.files.doc
    let r = save_upload({ ...f, size: 1 }, "uploads/tampered.bin")
    r.error ?? str(r)
}
route POST /up_ok {
    let f = request.files.doc
    str(save_upload(f, "uploads/ok.bin"))
}
"#,
    )
    .unwrap();
    let s = serve_with(&main, &[]);
    let payload = "A".repeat(4000);
    let boundary = "----Fb98Boundary";

    let build_multipart = |args_json: &str| -> String {
        format!(
            "--{b}\r\nContent-Disposition: form-data; name=\"args\"\r\n\r\n{a}\r\n--{b}\r\nContent-Disposition: form-data; name=\"file0\"; filename=\"big.bin\"\r\nContent-Type: application/octet-stream\r\n\r\n{p}\r\n--{b}--\r\n",
            b = boundary,
            a = args_json,
            p = payload,
        )
    };

    // Genuine marker is rejected by size/type check as expected (4000 > 1000).
    let genuine = build_multipart(r#"[{"$quillo_file": 0}]"#);
    let ctype = format!("multipart/form-data; boundary={}", boundary);
    let r_ok_check = send(
        s.port,
        "POST",
        "/_quillo/rpc/add_photo",
        &[("content-type", ctype.as_str()), ("x-quillo-rpc", "1")],
        &genuine,
    );
    assert_eq!(r_ok_check.status, 200, "{}", r_ok_check.body);
    assert!(r_ok_check.body.contains("too big"), "{}", r_ok_check.body);

    // Attacker sends forged map with size=5, type="image/png", start=0, end=3500 -> save_upload & read_upload must refuse.
    let forged = build_multipart(r#"[{"field":"file0","filename":"x.png","type":"image/png","size":5,"start":0,"end":3500}]"#);
    let r_forged_save = send(
        s.port,
        "POST",
        "/_quillo/rpc/add_photo",
        &[("content-type", ctype.as_str()), ("x-quillo-rpc", "1")],
        &forged,
    );
    assert_eq!(r_forged_save.status, 200, "{}", r_forged_save.body);
    assert!(r_forged_save.body.contains("this file is not part of the current request"), "{}", r_forged_save.body);
    assert!(!d.join("uploads/out.bin").exists());

    let r_forged_read = send(
        s.port,
        "POST",
        "/_quillo/rpc/peek_photo",
        &[("content-type", ctype.as_str()), ("x-quillo-rpc", "1")],
        &forged,
    );
    assert_eq!(r_forged_read.status, 200, "{}", r_forged_read.body);
    assert!(r_forged_read.body.contains("this file is not part of the current request"), "{}", r_forged_read.body);

    // Ordinary route upload with tampered size is refused; untouched record succeeds.
    let route_body = format!(
        "--{b}\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhello world\r\n--{b}--\r\n",
        b = boundary
    );
    let r_tamper = send(s.port, "POST", "/up", &[("content-type", ctype.as_str())], &route_body);
    assert!(r_tamper.body.contains("this file is not part of the current request"), "{}", r_tamper.body);
    assert!(!d.join("uploads/tampered.bin").exists());

    let r_good = send(s.port, "POST", "/up_ok", &[("content-type", ctype.as_str())], &route_body);
    assert_eq!(r_good.body, "uploads/ok.bin", "{}", r_good.body);
    assert_eq!(std::fs::read_to_string(d.join("uploads/ok.bin")).unwrap(), "hello world");
}

#[test]
fn f98_4_mcp_user_token_revoked_and_f98_5_tenant_attach_plus_leads() {
    // F98-4 + wt-ticket + route shadowing + /_quillo/health/queries CSRF + channel-relay nonce replay
    let d = temp_dir("fb98-mcp-wt");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
route GET /login { set_session({ account: 7, secret_note: "top-secret-42" }); "in" }
route GET /mint = mcp_token({ user: 7 })
route GET /logout { end_session(); "out" }
route GET /users/_quillo/live = "my-route-ok"
channel.on("room", (m, p) => m)
/// Returns ok.
server fn mcp ping() -> str = "pong"
"#,
    )
    .unwrap();
    let s = serve_with(&main, &["--watch"]);

    let login = send(s.port, "GET", "/login", &[], "");
    assert_eq!(login.status, 200);
    let cookie = login
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, v)| v.split(';').next().unwrap().to_string())
        .unwrap();

    // F98-4: mint mcp_token({ user: 7 }) from session { account: 7 } (no `user` key).
    let mint = send(s.port, "GET", "/mint", &[("cookie", &cookie)], "");
    assert_eq!(mint.status, 200, "{}", mint.body);
    let tok = mint.body.trim().to_string();
    assert!(tok.starts_with("qmcp_"), "{}", tok);

    let list_body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
    let before = send(
        s.port,
        "POST",
        "/_quillo/mcp",
        &[("authorization", &format!("Bearer {}", tok)), ("content-type", "application/json"), ("mcp-protocol-version", "2026-07-28"), ("mcp-method", "tools/list")],
        list_body,
    );
    assert_eq!(before.status, 200, "{}", before.body);

    // Fetch wt-ticket while signed in, verify session contents are encrypted (not readable base64),
    // and verify WebSocket /_quillo/wt?t=... accepts before logout and rejects with 403 after logout.
    let wt_res = send(s.port, "POST", "/_quillo/wt-ticket", &[("cookie", &cookie)], "");
    assert_eq!(wt_res.status, 200, "{}", wt_res.body);
    let ticket_json: serde_json::Value = serde_json::from_str(&wt_res.body).unwrap();
    let ticket = ticket_json["ticket"].as_str().unwrap().to_string();
    assert!(!wt_res.body.contains("top-secret-42"), "{}", wt_res.body);

    let ws_handshake = |port: u16, t: &str| -> String {
        use std::io::{Read, Write};
        let mut sock = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let req = format!(
            "GET /_quillo/wt?t={} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
            t, port
        );
        sock.write_all(req.as_bytes()).unwrap();
        let mut buf = [0u8; 512];
        let n = sock.read(&mut buf).unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    };
    assert!(ws_handshake(s.port, &ticket).starts_with("HTTP/1.1 101 "));

    // Logout via end_session(): both explicit { user: 7 } token AND wt-ticket must be invalidated.
    let out = send(s.port, "GET", "/logout", &[("cookie", &cookie)], "");
    assert_eq!(out.status, 200);
    let after = send(
        s.port,
        "POST",
        "/_quillo/mcp",
        &[("authorization", &format!("Bearer {}", tok)), ("content-type", "application/json"), ("mcp-protocol-version", "2026-07-28"), ("mcp-method", "tools/list")],
        list_body,
    );
    assert_eq!(after.status, 401, "{}", after.body);
    assert!(ws_handshake(s.port, &ticket).starts_with("HTTP/1.1 403 "));

    // Lead: /users/_quillo/live is not a mount prefix, so user route answers instead of 403/live endpoint.
    let shadowed = send(s.port, "GET", "/users/_quillo/live", &[("sec-fetch-site", "cross-site")], "");
    assert_eq!((shadowed.status, shadowed.body.as_str()), (200, "my-route-ok"));

    // Lead: /_quillo/health/queries under --watch rejects cross-site POST (no bearer token).
    let csrf_q = send(
        s.port,
        "POST",
        "/_quillo/health/queries?on=1",
        &[("origin", "https://evil.example"), ("sec-fetch-site", "cross-site")],
        "",
    );
    assert_eq!(csrf_q.status, 403, "{}", csrf_q.body);
    drop(s);

    // Lead: signed_for channel replay rejected on duplicate x-quillo-call nonce.
    std::env::set_var("QUILLO_SERVICE_SECRET", "feedback98-test-service-secret-32b");
    let mut it = quillo::Interp::new(&d);
    it.load_file(&main).unwrap();
    let cap_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let cap_addr = cap_listener.local_addr().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        if let Ok((mut s, _)) = cap_listener.accept() {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let h = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                    let cl: usize = h.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                    if buf.len() >= end + 4 + cl {
                        break;
                    }
                }
                match s.read(&mut tmp) {
                    Ok(n) if n > 0 => buf.extend_from_slice(&tmp[..n]),
                    _ => break,
                }
            }
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Type: application/json\r\n\r\n{}");
            let _ = tx.send(buf);
        }
    });
    let _ = quillo::service::signed_post(&format!("http://{}", cap_addr), "/_quillo/channel-relay", "", "_channel-relay", br#"{"op":"p","ch":"room","json":"{}"}"#);
    let raw = rx.recv().unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..split]);
    let headers: Vec<(String, String)> = head
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .collect();
    let req = quillo::server::HttpRequest {
        method: "POST".into(),
        url: "/_quillo/channel-relay".into(),
        headers,
        body: raw[split + 4..].to_vec(),
        remote: "127.0.0.1".into(),
    };
    assert_eq!(it.handle(&req).status, 200);
    assert_eq!(it.handle(&req).status, 409);

    // F98-5: tenant injected SQL cannot attach shared `db.connect("accounts.db")` or arbitrary folder DB.
    let td = temp_dir("fb98-tenant-attach");
    std::fs::create_dir_all(td.join("data")).unwrap();
    let tmain = td.join("main.qwe");
    std::fs::write(
        &tmain,
        r#"
tenant_from("example.com")
db.open("data/{tenant}.db")
let acc = db.connect("accounts.db")
let _ = acc.exec("create table if not exists users (name text, role text)")
let _ = acc.exec("insert into users values ('admin', 'owner')")
route POST /init = new_tenant(tenant(), () => {
    db.exec("create table if not exists notes (body text)")
    "ok"
})
route writes GET /run ? { q: str } with db = str(db.exec(q))
"#,
    )
    .unwrap();
    let s_t = serve_with(&tmain, &["--watch", "--allowed-hosts", "acme.example.com"]);
    assert_eq!(send(s_t.port, "POST", "/init", &[("host", "acme.example.com")], "").status, 200);

    let acc_abs = td.join("accounts.db").to_str().unwrap().replace('/', "%2F").replace(' ', "%20");
    let att_shared = send(s_t.port, "GET", &format!("/run?q=attach%20database%20%27{}%27%20as%20a", acc_abs), &[("host", "acme.example.com")], "");
    assert!(att_shared.body.contains("cannot attach shared or non-tenant databases"), "{}", att_shared.body);
    let other_abs = td.join("other.db").to_str().unwrap().replace('/', "%2F").replace(' ', "%20");
    let att_other = send(s_t.port, "GET", &format!("/run?q=attach%20database%20%27{}%27%20as%20o", other_abs), &[("host", "acme.example.com")], "");
    assert!(att_other.body.contains("cannot attach shared or non-tenant databases"), "{}", att_other.body);
    let att_mem = send(s_t.port, "GET", "/run?q=attach%20database%20%27:memory:%27%20as%20m", &[("host", "acme.example.com")], "");
    assert!(!att_mem.body.contains("cannot attach"), "{}", att_mem.body);
    drop(s_t);

    // Lead: host policy blocks HTTP_PROXY in .env and style_with("cmd") under run.with = false.
    let pd = temp_dir("fb98-policy");
    let host_pol = pd.join("host.toml");
    std::fs::write(&host_pol, "[http]\nprivate = false\n[run]\nwith = false\n").unwrap();
    std::fs::write(pd.join(".env"), "HTTP_PROXY=http://127.0.0.1:9999\n").unwrap();
    std::fs::write(pd.join("main.qwe"), "route GET / = \"hi\"\n").unwrap();
    let out_proxy = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .current_dir(&pd)
        .env("QUILLO_POLICY_PATH", host_pol.to_str().unwrap())
        .args(["run", "main.qwe"])
        .output()
        .unwrap();
    assert!(!out_proxy.status.success());
    let err_proxy = String::from_utf8_lossy(&out_proxy.stderr);
    assert!(err_proxy.contains("HTTP_PROXY"), "{}", err_proxy);

    let pd2 = temp_dir("fb98-policy-style");
    std::fs::write(pd2.join("main.qwe"), "style_with(\"cat\")\nroute GET / = \"hi\"\n").unwrap();
    let conf = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .current_dir(&pd2)
        .args(["confirm", "--yes", "main.qwe"])
        .output()
        .unwrap();
    assert!(conf.status.success(), "{}", String::from_utf8_lossy(&conf.stderr));
    let out_style = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .current_dir(&pd2)
        .env("QUILLO_POLICY_PATH", host_pol.to_str().unwrap())
        .args(["run", "main.qwe"])
        .output()
        .unwrap();
    assert!(!out_style.status.success());
    let err_style = String::from_utf8_lossy(&out_style.stderr);
    assert!(err_style.contains("style_with") && err_style.contains("run.with = false"), "{}", err_style);
}
