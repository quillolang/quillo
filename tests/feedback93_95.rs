//! Regression tests for FEEDBACK93, FEEDBACK94, and FEEDBACK95.

mod support;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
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
fn f93_https_http11_large_body_h3_wt_and_ca_error() {
    let d = temp_dir("fb93-tls");
    let (ca, cert, key) = make_cert(&d);
    let ca_lit = "\"ca.pem\"";

    // Server with HTTPS, HTTP/3, channels (F93-1, F93-2, F93-6, F93-7, F93-10, F93-12)
    let srv = d.join("srv.qwe");
    std::fs::write(
        &srv,
        r#"
channel.on("ping", (m, peer) => m)
route GET /big = repeat("a", 262144)
route GET /ok = { proto: request.protocol, scheme: request.scheme }
route GET /none204 = respond(204, "", { trailers: { "x-t": "1" } })
route GET /hdr11 = respond(200, "ok", { "keep-alive": "timeout=1", "upgrade": "foo" })
route GET /badstream = stream((send) => {
    send("one\n")
    sleep(50)
    send(str(1 / len(request.query)))
    send("two\n")
})
route GET /badstream_sync = stream((send) => {
    send("one\n")
    send(str(1 / len(request.query)))
})
"#,
    )
    .unwrap();
    let s = serve_with(&srv, &["--https", "--tls-cert", cert.to_str().unwrap(), "--tls-key", key.to_str().unwrap()]);

    // Client script exercising HTTP/1.1 >64KiB TLS, HTTP/2, HTTP/3 localhost, Alt-Svc, WT ticket (no panic!), and CA-as-end-entity error text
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
let h1 = http.get("https://127.0.0.1:{port}/big", {{}}, {{ http: "1", ca: ca, public_only: false }})
must(h1.ok && len(h1.body) == 262144, `h1 big len ${{len(h1.body)}}`)

let h1_hdr = http.get("https://127.0.0.1:{port}/hdr11", {{}}, {{ http: "1", ca: ca, public_only: false }})
must(h1_hdr.headers["keep-alive"] == null && h1_hdr.headers["upgrade"] == null, `h11 hop hdrs: ${{h1_hdr.headers}}`)

let h2 = http.get("https://127.0.0.1:{port}/ok", {{}}, {{ http: "2", ca: ca, public_only: false }})
must(h2.ok && h2.headers["date"] != null && h2.headers["alt-svc"] != null, `h2 ok: ${{h2}}`)

let h2_204 = http.get("https://127.0.0.1:{port}/none204", {{}}, {{ http: "2", ca: ca, public_only: false }})
must(h2_204.status == 204 && len(h2_204.trailers) == 0 && h2_204.headers["content-type"] == null, `h2 204: ${{h2_204}}`)

let h3 = http.get("https://localhost:{port}/ok", {{}}, {{ http: "3", ca: ca, public_only: false }})
must(h3.ok && h3.json.proto == "HTTP/3.0" && h3.headers["date"] != null, `h3 localhost: ${{h3}}`)

// F93-4: mid-stream failure over HTTP/3 must return an error/reset instead of succeeding cleanly
let h3_bad = http.get("https://localhost:{port}/badstream", {{}}, {{ http: "3", ca: ca, public_only: false }})
must(h3_bad.error != null, `h3 badstream should error: ${{h3_bad}}`)
let h3_bad_sync = http.get("https://localhost:{port}/badstream_sync", {{}}, {{ http: "3", ca: ca, public_only: false }})
must(h3_bad_sync.error != null, `h3 badstream_sync should error: ${{h3_bad_sync}}`)

let tick = http.post("https://127.0.0.1:{port}/_quillo/wt-ticket", {{}}, {{ "sec-fetch-site": "same-origin" }}, {{ http: "2", ca: ca, public_only: false }})
must(tick.ok && tick.json.port != null && tick.json.port != {port}, `wt ticket: ${{tick}}`)
print("CLIENT_OK")
"#,
            ca = ca_lit,
            port = s.port,
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", cli.to_str().unwrap()]).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && stdout.contains("CLIENT_OK"), "stdout={}\nstderr={}", stdout, stderr);

    // Server presenting CA cert as leaf -> helpful error text naming CA certificate + URL (F93-17)
    let ca_srv = d.join("ca_srv.qwe");
    std::fs::write(&ca_srv, "route GET / = \"hi\"\n").unwrap();
    let ca_key = d.join("ca.key");
    let s_ca = serve_with(&ca_srv, &["--https", "--tls-cert", ca.to_str().unwrap(), "--tls-key", ca_key.to_str().unwrap()]);
    let ca_cli = d.join("ca_cli.qwe");
    std::fs::write(
        &ca_cli,
        format!(
            "let r = http.get(\"https://127.0.0.1:{}/\", {{}}, {{ http: \"2\", ca: {}, public_only: false }})\nprint(r.error)\n",
            s_ca.port, ca_lit
        ),
    )
    .unwrap();
    let out2 = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", ca_cli.to_str().unwrap()]).output().unwrap();
    let msg = String::from_utf8_lossy(&out2.stdout);
    assert!(msg.contains("CA certificate") && msg.contains("https://127.0.0.1:"), "msg={}", msg);
}

#[test]
fn f93_h2c_protocol_checks_and_stream_reset() {
    let d = temp_dir("fb93-h2c");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
route GET /cookies = { a: request.cookies.a, b: request.cookies.b, raw: request.headers.cookie }
route GET /badstream = stream((send) => {
    send("first\n")
    sleep(25)
    let _x = 1 / len("")
})
route GET /udp0 = udp.send("127.0.0.1", 0, "hi")
"#,
    )
    .unwrap();
    let s = serve_with(&main, &[]);

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", s.port)).await.unwrap();
        let (mut send_req, conn) = h2::client::handshake(tcp).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });

        // 1. Multiple cookie headers joined cleanly (F93-3) + Date header present (F93-10)
        let mut req = http::Request::builder()
            .method("GET")
            .uri(format!("http://127.0.0.1:{}/cookies", s.port))
            .header("cookie", "a=1")
            .header("cookie", "b=2")
            .body(())
            .unwrap();
        let (resp, _) = send_req.send_request(req, true).unwrap();
        let resp = resp.await.unwrap();
        assert_eq!(resp.status(), 200);
        assert!(resp.headers().contains_key("date"), "missing date header");
        let mut body = resp.into_body();
        let mut raw = Vec::new();
        while let Some(c) = body.data().await {
            raw.extend_from_slice(&c.unwrap());
        }
        let j: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(j["a"], "1");
        assert_eq!(j["b"], "2");

        // 2. >100 headers -> 431 (F93-9)
        let mut b = http::Request::builder().method("GET").uri(format!("http://127.0.0.1:{}/cookies", s.port));
        for i in 0..105 {
            b = b.header(format!("x-h-{}", i), "v");
        }
        req = b.body(()).unwrap();
        let (resp, _) = send_req.send_request(req, true).unwrap();
        assert_eq!(resp.await.unwrap().status(), 431);

        // 3. Lowercase method -> 501 with helpful message (F93-13)
        let m = http::Method::from_bytes(b"get").unwrap();
        req = http::Request::builder().method(m).uri(format!("http://127.0.0.1:{}/cookies", s.port)).body(()).unwrap();
        let (resp, _) = send_req.send_request(req, true).unwrap();
        assert_eq!(resp.await.unwrap().status(), 501);

        // 4. Mismatched :authority vs host -> 400 (F93-8)
        req = http::Request::builder()
            .method("GET")
            .uri("http://a.example/cookies")
            .header("host", "b.example")
            .body(())
            .unwrap();
        let (resp, _) = send_req.send_request(req, true).unwrap();
        assert_eq!(resp.await.unwrap().status(), 400);

        // 5. Missing both :authority and host -> 400 (F93-8)
        req = http::Request::builder().method("GET").uri("/cookies").body(()).unwrap();
        let (resp, _) = send_req.send_request(req, true).unwrap();
        assert_eq!(resp.await.unwrap().status(), 400);

        // 6. Mid-stream error resets H2 stream instead of clean EOF (F93-4)
        req = http::Request::builder()
            .method("GET")
            .uri(format!("http://127.0.0.1:{}/badstream", s.port))
            .body(())
            .unwrap();
        let (resp, _) = send_req.send_request(req, true).unwrap();
        let resp = resp.await.unwrap();
        assert_eq!(resp.status(), 200);
        let mut body = resp.into_body();
        let mut saw_err = false;
        while let Some(chunk) = body.data().await {
            if chunk.is_err() {
                saw_err = true;
                break;
            }
        }
        assert!(saw_err, "mid-stream failure must reset HTTP/2 stream");
    });

    // udp.send to port 0 runtime error (F93-16)
    let r_udp = send(s.port, "GET", "/udp0", &[], "");
    assert_eq!(r_udp.status, 500);
}

#[test]
fn f94_security_hardening_and_f95_sqlite_isolation() {
    let d = temp_dir("fb94-95");
    let (_, cert, key) = make_cert(&d);

    // F94-2: redirect check warning without local_path, quiet with local_path
    let c_warn = quillo::check::check_source("route GET /go ? { next: str = \"/\" } = redirect(next)\n", "test.qwe", &d);
    assert!(c_warn.diagnostics.iter().any(|x| x.message.contains("open redirect")), "{:?}", c_warn.diagnostics);
    let c_ok = quillo::check::check_source("route GET /go ? { next: str = \"/\" } = redirect(local_path(next) ?? \"/\")\n", "test.qwe", &d);
    assert!(!c_ok.diagnostics.iter().any(|x| x.message.contains("open redirect")), "{:?}", c_ok.diagnostics);

    // F94-6: data: in <a href> blocked, <img src> allowed
    let c_markup = "route GET / ? { u: str = \"x\" } = <html><body><a href={u}>a</a><img src={\"data:image/png;base64,AA==\"}/></body></html>\n";
    let mut it = quillo::Interp::new(&d);
    let mpath = d.join("m.qwe");
    std::fs::write(&mpath, c_markup).unwrap();
    it.load_file(&mpath).unwrap();
    let req = quillo::server::HttpRequest {
        method: "GET".into(),
        url: "/?u=data%3Atext/html%2C%3Cscript%3E1%3C/script%3E".into(),
        headers: Vec::new(),
        body: Vec::new(),
        remote: "127.0.0.1".into(),
    };
    let ans = it.handle(&req);
    let body = String::from_utf8_lossy(&ans.body);
    assert!(body.contains("href=\"about:blank#blocked\"") && body.contains("src=\"data:image/png;base64,AA==\""), "{}", body);

    // F94-1, F94-3, F94-4, F94-5 on --https server
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
route POST /up ? { to: str } {
    let r = save_upload(request.files.f, to)
    is_err(r) ? respond(403, r.error) : "saved"
}
route GET /rid = request.id
server fn ping() = "pong"
route GET /page = <html><body><h1>hi</h1></body></html>
"#,
    )
    .unwrap();
    let s_tls = serve_with(&main, &["--https", "--tls-cert", cert.to_str().unwrap(), "--tls-key", key.to_str().unwrap()]);
    let ca_lit = "\"ca.pem\"";
    let cli = d.join("check_tls.qwe");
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
// F94-3: http:// Origin against --https -> 403
let cs = http.post("https://127.0.0.1:{port}/_quillo/rpc/ping", [], {{ "origin": "http://127.0.0.1:{port}", "x-quillo-live": "1" }}, {{ http: "2", ca: ca, public_only: false }})
must(cs.status == 403, `origin http->https expected 403, got ${{cs.status}}`)

// F94-5: untrusted x-request-id ignored without --trust-proxy
let rid = http.get("https://127.0.0.1:{port}/rid", {{ "x-request-id": "spoof-123" }}, {{ http: "1", ca: ca, public_only: false }})
must(rid.body != "spoof-123" && len(rid.body) == 16, `expected fresh rid, got ${{rid.body}}`)
print("TLS_CHECKS_OK")
"#,
            port = s_tls.port,
            ca = ca_lit,
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", cli.to_str().unwrap()]).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && stdout.contains("TLS_CHECKS_OK"), "stdout={}\nstderr={}", stdout, stderr);

    // F94-1: cert.pem, quillo.policy, and app.toml writes refused even when policy/app.toml don't exist
    let orig_srv = std::fs::read(&cert).unwrap();
    let up_log = d.join("up.log");
    let up_err = std::fs::File::create(&up_log).unwrap();
    let mut up_child = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "--no-wt", "--port", "0", "--tls-cert", cert.to_str().unwrap(), "--tls-key", key.to_str().unwrap()])
        .arg(&main)
        .current_dir(&d)
        .env("QUILLO_SECRET", "test-secret-key-for-feedback93-test")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(up_err)
        .spawn()
        .expect("start quillo");
    let up_port = support::port_in_log(&mut up_child, &up_log, std::time::Duration::from_secs(15));
    let _up_guard = support::Guard::new(up_child);
    let boundary = "----q94";
    let body = format!(
        "--{b}\r\nContent-Disposition: form-data; name=\"f\"; filename=\"x.txt\"\r\nContent-Type: text/plain\r\n\r\nbad\r\n--{b}--\r\n",
        b = boundary
    );
    let ctype = format!("multipart/form-data; boundary={}", boundary);
    for target in ["srv.pem", "quillo.policy", "app.toml"] {
        let r = send(up_port, "POST", &format!("/up?to={}", target), &[("content-type", &ctype)], &body);
        assert_eq!(r.status, 403, "overwrite of {} must be refused: {}", target, r.body);
        assert!(r.body.contains("save_upload"), "{}: {}", target, r.body);
    }
    assert_eq!(std::fs::read(&cert).unwrap(), orig_srv);
    assert!(!d.join("quillo.policy").exists() && !d.join("app.toml").exists());
    // Control: a normal path succeeds.
    let ok_up = send(up_port, "POST", "/up?to=ok.txt", &[("content-type", &ctype)], &body);
    assert_eq!((ok_up.status, ok_up.body.as_str()), (200, "saved"));
    assert_eq!(std::fs::read_to_string(d.join("ok.txt")).unwrap(), "bad");

    // F94-4: WebSocket unmasked frame gets close frame 1002 + EOF
    let mut ws = TcpStream::connect(("127.0.0.1", up_port)).unwrap();
    let hs = format!(
        "GET /_quillo/live HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        up_port
    );
    ws.write_all(hs.as_bytes()).unwrap();
    let mut buf = [0u8; 512];
    let n = ws.read(&mut buf).unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 101"));
    // Unmasked text frame ("hi")
    ws.write_all(&[0x81, 0x02, b'h', b'i']).unwrap();
    ws.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    let mut got = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        match ws.read(&mut chunk) {
            Ok(0) => break,
            Ok(m) => {
                got.extend_from_slice(&chunk[..m]);
                if got.windows(4).any(|w| w[0] == 0x88 && w[1] >= 2 && u16::from_be_bytes([w[2], w[3]]) == 1002) {
                    break;
                }
            }
            Err(e) => panic!("expected ws close 1002, got {:?}: {}", got, e),
        }
    }
    assert!(
        got.windows(4).any(|w| w[0] == 0x88 && w[1] >= 2 && u16::from_be_bytes([w[2], w[3]]) == 1002),
        "expected close 1002 in {:?}",
        got
    );

    // F95-1 & F95-2: SQLite --max-compute interruption + cross-tenant / outside-folder ATTACH refusal
    let td = temp_dir("fb95-tenants");
    let tmain = td.join("main.qwe");
    std::fs::create_dir_all(td.join("data")).unwrap();
    std::fs::write(
        &tmain,
        r#"
tenant_from("example.com")
db.open("data/{tenant}.db")
route POST /init = new_tenant(tenant(), () => {
    db.exec("create table if not exists notes (body text)")
    db.exec("insert into notes values (?)", `secret of ${tenant()}`)
    "ok"
})
route GET /run ? { q: str } with db = str(db.exec(q))
route GET /slow with db = db.one("with recursive c(x) as (select 1 union all select x+1 from c where x < 80000000) select count(*) as c from c")
route GET /fast = "ok"
"#,
    )
    .unwrap();
    // Made by a server with no limit: `--max-compute` counts a statement's wait for the disk too, and
    // making the first tenant's file took over 250 ms on CI once (run 50159436803), a 500 as it should
    // be. The tenants stay in their files.
    {
        let making = serve_with(&tmain, &["--watch", "--allowed-hosts", "acme.example.com,evil.example.com"]);
        for host in ["acme.example.com", "evil.example.com"] {
            let made = send(making.port, "POST", "/init", &[("host", host)], "");
            assert_eq!((made.status, made.body.as_str()), (200, "ok"), "{}", host);
        }
    }
    let s_t = serve_with(&tmain, &["--max-compute", "250ms", "--watch", "--allowed-hosts", "acme.example.com,evil.example.com"]);

    // Cross-tenant attach refused (F95-2)
    let evil_path = td.join("data").join("evil.db");
    let q_evil = format!("attach '{}' as e", evil_path.to_str().unwrap()).replace('/', "%2F").replace(' ', "%20").replace('\'', "%27");
    let att_tenant = send(s_t.port, "GET", &format!("/run?q={}", q_evil), &[("host", "acme.example.com")], "");
    assert!(att_tenant.body.contains("cannot attach another tenant"), "{}", att_tenant.body);

    // Outside-folder attach and vacuum refused without quillo.confirmed (F95-2)
    let att_out = send(s_t.port, "GET", "/run?q=attach%20%27..%2Foutside.db%27%20as%20o", &[("host", "acme.example.com")], "");
    assert!(att_out.body.contains("outside the program's folder"), "{}", att_out.body);
    let vac_out = send(s_t.port, "GET", "/run?q=vacuum%20into%20%27..%2Fdump.db%27", &[("host", "acme.example.com")], "");
    assert!(vac_out.body.contains("outside the program's folder"), "{}", vac_out.body);

    // Slow query hits --max-compute -> 500 (F95-1)
    let started = std::time::Instant::now();
    let slow = send(s_t.port, "GET", "/slow", &[("host", "acme.example.com")], "");
    assert_eq!(slow.status, 500);
    assert!(started.elapsed() < std::time::Duration::from_secs(3), "took {:?}", started.elapsed());
    assert_eq!(send(s_t.port, "GET", "/fast", &[("host", "acme.example.com")], "").body, "ok");
}

fn chrome_bin() -> Option<PathBuf> {
    support::chrome()
}

#[test]
fn f94_client_runtime_blocks_data_urls() {
    let Some(chrome) = chrome_bin() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let d = temp_dir("fb94-chrome");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
component Home() {
    state link = "https://example.com"
    state frame = "/ok"
    state obj = "/obj"
    state img = "/pic.png"
    <div>
        <a id="lnk" href={link}>go</a>
        <iframe id="frm" src={frame}></iframe>
        <object id="obj" data={obj}></object>
        <img id="pic" src={img}/>
        <a id="jsl" href={"javascript:alert(1)"}>js</a>
        <button id="go" @click={() => {
            link = "  data:text/html,<script>1</script>"
            frame = "data:text/html,hi"
            obj = "data:application/x-test,1"
            img = "data:image/png;base64,AA=="
        }}>swap</button>
    </div>
}
route GET / = <html><body><Home/></body></html>
route GET /ok = "ok"
"#,
    )
    .unwrap();
    let s = serve_with(&main, &[]);
    let driver = d.join("driver.js");
    std::fs::write(
        &driver,
        r#"(async () => {
  const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
  const wait = async (f, ms = 10000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) { try { if (f()) return true; } catch (_) {} await tick(25); }
    return false;
  };
  await wait(() => (window[Symbol.for("quillo")] || {}).booted);
  document.getElementById("go").click();
  await tick(80);
  document.body.setAttribute("data-result", JSON.stringify({
    lnk: document.getElementById("lnk").getAttribute("href"),
    frm: document.getElementById("frm").getAttribute("src"),
    obj: document.getElementById("obj").getAttribute("data"),
    pic: document.getElementById("pic").getAttribute("src"),
    jsl: document.getElementById("jsl").getAttribute("href"),
  }));
})();"#,
    )
    .unwrap();
    let run_js = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/run.js");
    let out = Command::new("node")
        .env_remove("QUILLO_PAGE_FOCUS")
        .env_remove("QUILLO_PAGE_CDP")
        .arg(&run_js)
        .arg(&chrome)
        .arg(format!("http://127.0.0.1:{}/", s.port))
        .arg(d.join("profile"))
        .arg("45000")
        .arg(&driver)
        .output()
        .expect("node");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["lnk"], "about:blank#blocked", "{}", v);
    assert_eq!(v["frm"], "about:blank#blocked", "{}", v);
    assert_eq!(v["obj"], "about:blank#blocked", "{}", v);
    assert_eq!(v["jsl"], "about:blank#blocked", "{}", v);
    assert_eq!(v["pic"], "data:image/png;base64,AA==", "{}", v);
}
