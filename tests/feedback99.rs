//! Regression tests for FEEDBACK99 (F99-1..F99-5).

mod support;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use support::{send, serve_with, temp_dir};

fn decode_ticket_prefix(ticket: &str) -> String {
    let payload = ticket.split('.').next().unwrap();
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in payload.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            b'=' => break,
            _ => panic!("bad base64url byte: {}", b),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn f99_1_wt_ticket_opaque_and_closes_open_channel_on_end_session() {
    let d = temp_dir("fb99-wt");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
channel.on("chat", (msg, peer) => { channel.send("chat", peer, { t: "ok" }) })
route GET /login ? { u: str } {
    set_session({ user: u, secret_role: "admin", ssn: "123-45-6789" })
    "in"
}
route GET /logout {
    end_session()
    "out"
}
"#,
    )
    .unwrap();
    let s = serve_with(&main, &[]);

    let login = send(s.port, "GET", "/login?u=alice", &[], "");
    assert_eq!(login.status, 200);
    let cookie = login
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, v)| v.split(';').next().unwrap().to_string())
        .unwrap();

    let wt = send(s.port, "POST", "/_quillo/wt-ticket", &[("cookie", &cookie), ("sec-fetch-site", "same-origin")], "{}");
    assert_eq!(wt.status, 200, "{}", wt.body);
    let j: serde_json::Value = serde_json::from_str(&wt.body).unwrap();
    let ticket = j["ticket"].as_str().unwrap();
    let decoded = decode_ticket_prefix(ticket);
    assert!(
        !decoded.contains("secret_role") && !decoded.contains("123-45-6789") && !decoded.contains("alice"),
        "decoded ticket exposed session fields: {}",
        decoded
    );

    // Open WebSocket channel connection using the ticket and keep it open across logout.
    let mut sock = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    sock.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let ws_req = format!(
        "GET /_quillo/wt?t={} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        ticket, s.port
    );
    sock.write_all(ws_req.as_bytes()).unwrap();
    let mut head = [0u8; 512];
    let n = sock.read(&mut head).unwrap();
    assert!(String::from_utf8_lossy(&head[..n]).starts_with("HTTP/1.1 101 "), "{}", String::from_utf8_lossy(&head[..n]));

    // Calling end_session() must close the already-open WebSocket connection AND reject reuse.
    let out = send(s.port, "GET", "/logout", &[("cookie", &cookie)], "");
    assert_eq!(out.status, 200);

    let mut frame = [0u8; 64];
    let close_read = sock.read(&mut frame).unwrap();
    assert!(close_read == 0 || (frame[0] & 0x0f) == 0x8, "expected WS close/EOF after end_session(), read {} bytes: {:?}", close_read, &frame[..close_read]);

    let mut sock2 = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    sock2.write_all(ws_req.as_bytes()).unwrap();
    let n2 = sock2.read(&mut head).unwrap();
    assert!(String::from_utf8_lossy(&head[..n2]).starts_with("HTTP/1.1 403 "), "{}", String::from_utf8_lossy(&head[..n2]));
}

#[test]
fn f99_2_mount_under_guarded_route_group_runs_group_middleware() {
    let d = temp_dir("fb99-mount-guard");
    std::fs::write(
        d.join("tools.qwe"),
        r#"
route GET / = "mounted root"
route GET /secret = "MOUNTED SECRET DATA"
server fn ping() = "pong"
"#,
    )
    .unwrap();
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
let gate = { admins: (req) => req.headers["x-admin"] == "yes" ? req : reply 403 "forbidden" }
routes /admin | gate.admins {
    route GET /x = "in the guarded group"
}
mount /admin/tools = "tools.qwe"
mount /public = "tools.qwe"
"#,
    )
    .unwrap();
    let s = serve_with(&main, &[]);
    let admin = [("x-admin", "yes")];

    assert_eq!(send(s.port, "GET", "/admin/x", &[], "").status, 403);
    assert_eq!(send(s.port, "GET", "/admin/x", &admin, "").status, 200);

    for path in ["/admin/tools", "/admin/tools/", "/admin/tools/secret"] {
        let blocked = send(s.port, "GET", path, &[], "");
        assert_eq!(blocked.status, 403, "{} -> {} ({})", path, blocked.status, blocked.body);
        let ok = send(s.port, "GET", path, &admin, "");
        assert_eq!(ok.status, 200, "{} -> {} ({})", path, ok.status, ok.body);
    }
    assert_eq!(send(s.port, "GET", "/admin/tools/secret", &admin, "").body, "MOUNTED SECRET DATA");

    let rpc_blocked = send(s.port, "POST", "/admin/tools/_quillo/rpc/ping", &[("x-quillo-rpc", "1")], "[]");
    assert_eq!(rpc_blocked.status, 403, "{}", rpc_blocked.body);
    let rpc_ok = send(s.port, "POST", "/admin/tools/_quillo/rpc/ping", &[("x-admin", "yes"), ("x-quillo-rpc", "1")], "[]");
    assert_eq!((rpc_ok.status, rpc_ok.body.as_str()), (200, "{\"ok\":\"pong\"}"));

    // Sibling mount outside `/admin` remains accessible without `x-admin`.
    let pub_res = send(s.port, "GET", "/public/secret", &[], "");
    assert_eq!((pub_res.status, pub_res.body.as_str()), (200, "MOUNTED SECRET DATA"));
}

#[test]
fn f99_3_http_tls_paths_confined_to_program_folder_and_allow_path() {
    let d = temp_dir("fb99-http-ca");
    let ext = temp_dir("fb99-http-ca-ext");
    std::fs::write(ext.join("ext.pem"), "not a pem\n").unwrap();
    let prog = d.join("main.qwe");
    std::fs::write(
        &prog,
        format!(
            r#"
fn msg(v) = is_err(v) ? v.error : "ok"
print("CA_ABS=" + msg(http.get("https://example.com", {{}}, {{ ca: "/etc/hosts" }})))
print("CA_MISS=" + msg(http.get("https://example.com", {{}}, {{ ca: "/etc/quillo-nonexistent-xyz" }})))
print("CA_TRAV=" + msg(http.get("https://example.com", {{}}, {{ ca: "../../../../etc/hosts" }})))
print("CERT_ABS=" + msg(http.get("https://example.com", {{}}, {{ cert: "/etc/hosts", key: "/etc/hosts" }})))
print("EXT=" + msg(http.get("https://example.com", {{}}, {{ ca: "{ext_ca}" }})))
"#,
            ext_ca = ext.join("ext.pem").display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", prog.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = |prefix: &str| stdout.lines().find_map(|l| l.strip_prefix(prefix)).unwrap().to_string();

    for key in ["CA_ABS=", "CA_MISS=", "CA_TRAV=", "CERT_ABS=", "EXT="] {
        let msg = line(key);
        assert!(msg.contains("path must stay inside the program's folder"), "{} -> {}", key, msg);
        assert!(!msg.contains("no certificate") && !msg.contains("No such file"), "existence oracle in {}: {}", key, msg);
    }

    // With `--allow-path ext`, `ext.pem` IS allowed past local_path and fails only at PEM parsing.
    let allowed = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--allow-path", ext.to_str().unwrap(), prog.to_str().unwrap()])
        .output()
        .unwrap();
    let allowed_out = String::from_utf8_lossy(&allowed.stdout);
    let ext_msg = allowed_out.lines().find_map(|l| l.strip_prefix("EXT=")).unwrap();
    assert!(ext_msg.contains("no certificate in it"), "{}", ext_msg);
}

#[test]
fn f99_4_and_f99_5_live_route_and_watch_query_stats() {
    let d = temp_dir("fb99-live-queries");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
db.open("app.db")
db.exec("create table if not exists items (v int)")
route GET /x/_quillo/live = "my route at live path"
route GET /items = str(len(db.query("select * from items")))
"#,
    )
    .unwrap();

    let token = "feedback99-health-token-long-enough";
    // On --port 0, the port read from its own log line: with support::free_port() and a connect
    // as the sign it was up, CI twice reached another process on that port (the test ended in
    // 0.06 s, before a debug --watch server could answer; reset on connect on a96d74e, on read
    // on f762c63, the 0.8.26 release). Changed with a reason: what the test asks of the server
    // is as before.
    let log = std::fs::File::create(d.join("server.log")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args([
            "run",
            main.to_str().unwrap(),
            "--watch",
            "--query-stats",
            "--plain-http",
            "--port",
            "0",
            "--host",
            "127.0.0.1",
            "--log",
            "off",
        ])
        .env("QUILLO_HEALTH_TOKEN", token)
        .current_dir(&d)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::from(log))
        .spawn()
        .unwrap();
    let port = support::port_in_log(&mut child, &d.join("server.log"), std::time::Duration::from_secs(60));
    struct Kill(std::process::Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _guard = Kill(child);

    // F99-4: program route `/x/_quillo/live` answers the route, while `/_quillo/live` still works.
    let shadowed = send(port, "GET", "/x/_quillo/live", &[], "");
    assert_eq!((shadowed.status, shadowed.body.as_str()), (200, "my route at live path"));
    let root_live = send(port, "GET", "/_quillo/live?since=0", &[], "");
    assert_eq!(root_live.status, 200);
    assert!(root_live.body.contains("\"seq\""), "{}", root_live.body);

    // Run a query so statements are populated.
    assert_eq!(send(port, "GET", "/items", &[], "").body, "0");

    // F99-5: even under --watch and on 127.0.0.1, statements require QUILLO_HEALTH_TOKEN.
    let anon = send(port, "GET", "/_quillo/health/queries", &[], "");
    assert_eq!(anon.status, 200);
    let anon_j: serde_json::Value = serde_json::from_str(&anon.body).unwrap();
    assert_eq!(anon_j["enabled"], true);
    assert!(anon_j["statements"].is_string(), "{}", anon.body);

    // Cross-site POST without token, and direct 127.0.0.1 POST without token, are both 403.
    let csrf = send(port, "POST", "/_quillo/health/queries?on=0", &[("Origin", "https://evil.example")], "");
    assert_eq!(csrf.status, 403);
    let no_tok = send(port, "POST", "/_quillo/health/queries?on=0", &[], "");
    assert_eq!(no_tok.status, 403);

    // Cross-site POST even with token is refused (403); authorized same-origin GET/POST succeed.
    let auth = format!("Bearer {}", token);
    let csrf_auth = send(
        port,
        "POST",
        "/_quillo/health/queries?on=0",
        &[("Authorization", auth.as_str()), ("Origin", "https://evil.example")],
        "",
    );
    assert_eq!(csrf_auth.status, 403);

    let with_tok = send(port, "GET", "/_quillo/health/queries", &[("Authorization", auth.as_str())], "");
    assert_eq!(with_tok.status, 200);
    let with_j: serde_json::Value = serde_json::from_str(&with_tok.body).unwrap();
    let stmts = with_j["statements"].as_array().unwrap();
    assert!(stmts.iter().any(|s| s["sql"].as_str().unwrap().contains("from items")), "{}", with_tok.body);

    let toggle = send(port, "POST", "/_quillo/health/queries?on=0", &[("Authorization", auth.as_str())], "");
    assert_eq!(toggle.status, 200);
    let toggle_j: serde_json::Value = serde_json::from_str(&toggle.body).unwrap();
    assert_eq!(toggle_j["enabled"], false);
}
