//! Regression tests for FEEDBACK96 and FEEDBACK97.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;
use support::{free_port, send, serve_with, temp_dir};

fn run_script(src: &str) -> String {
    let d = temp_dir("fb96-97-run");
    let main = d.join("main.qwe");
    std::fs::write(&main, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", main.to_str().unwrap()]).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "stdout={}\nstderr={}", stdout, stderr);
    stdout
}

#[test]
fn f96_mcp_content_type_session_revocation_and_image_errors() {
    for (label, with_db) in [("sqlite", true), ("memory", false)] {
        let d = temp_dir(&format!("fb96-mcp-{}", label));
        let main = d.join("main.qwe");
        let db_line = if with_db { "db.open(\"app.db\")\n" } else { "" };
        std::fs::write(
            &main,
            format!(
                r#"{db}
/// Adds two numbers.
fn mcp ping(x: int) -> int = x + 1
route POST /login {{
    set_session({{ user: "alice" }})
    "ok"
}}
route POST /token {{
    let t = mcp_token()
    if is_err(t) {{ reply 500 error(t) }}
    t
}}
route GET /logout {{
    end_session()
    "bye"
}}
route GET /me = session().user ?? "none"
"#,
                db = db_line,
            ),
        )
        .unwrap();
        let s = serve_with(&main, &[]);
        let login = send(s.port, "POST", "/login", &[], "");
        assert_eq!(login.status, 200);
        let set_cookie = login.header("set-cookie").expect("session cookie");
        let cookie = set_cookie.split(';').next().unwrap().to_string();

        let tok_r = send(s.port, "POST", "/token", &[("cookie", &cookie)], "");
        assert_eq!(tok_r.status, 200, "{}", tok_r.body);
        let token = tok_r.body.trim().to_string();

        let mcp_body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
        let mcp_headers = [
            ("cookie", cookie.as_str()),
            ("content-type", "application/json"),
            ("MCP-Protocol-Version", "2026-07-28"),
            ("Mcp-Method", "tools/list"),
        ];

        // F96-1: missing, non-JSON, and duplicate Content-Type rejected with 415
        {
            use std::io::{Read, Write};
            let mut raw = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
            let head = format!(
                "POST /_quillo/mcp HTTP/1.1\r\nHost: localhost\r\nCookie: {}\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/list\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                cookie, mcp_body.len(), mcp_body
            );
            raw.write_all(head.as_bytes()).unwrap();
            let mut resp = String::new();
            raw.read_to_string(&mut resp).unwrap();
            assert!(resp.starts_with("HTTP/1.1 415"), "missing Content-Type must return 415: {}", resp);
        }

        let r_txt = send(
            s.port,
            "POST",
            "/_quillo/mcp",
            &[
                ("cookie", cookie.as_str()),
                ("content-type", "text/plain"),
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "tools/list"),
            ],
            mcp_body,
        );
        assert_eq!(r_txt.status, 415, "{}", r_txt.body);

        let r_dup = send(
            s.port,
            "POST",
            "/_quillo/mcp",
            &[
                ("cookie", cookie.as_str()),
                ("content-type", "application/json"),
                ("content-type", "text/plain"),
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "tools/list"),
            ],
            mcp_body,
        );
        assert_eq!(r_dup.status, 415, "{}", r_dup.body);

        // Before logout: cookie opens MCP door
        let r_ok = send(s.port, "POST", "/_quillo/mcp", &mcp_headers, mcp_body);
        assert_eq!(r_ok.status, 200, "{}", r_ok.body);
        assert!(r_ok.body.contains("\"ping\""), "{}", r_ok.body);

        // Logout with end_session()
        let lo = send(s.port, "GET", "/logout", &[("cookie", &cookie)], "");
        assert_eq!(lo.status, 200);

        // F96-2: copied cookie AND MCP token must both be rejected (401) at /_quillo/mcp
        let after_cookie = send(s.port, "POST", "/_quillo/mcp", &mcp_headers, mcp_body);
        assert_eq!(after_cookie.status, 401, "{}: {}", label, after_cookie.body);

        let auth = format!("Bearer {}", token);
        let after_tok = send(
            s.port,
            "POST",
            "/_quillo/mcp",
            &[
                ("authorization", auth.as_str()),
                ("content-type", "application/json"),
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "tools/list"),
            ],
            mcp_body,
        );
        assert_eq!(after_tok.status, 401, "{}: {}", label, after_tok.body);

        // A new login issues a fresh hidden session id and works cleanly
        let login2 = send(s.port, "POST", "/login", &[], "");
        let cookie2 = login2.header("set-cookie").unwrap().split(';').next().unwrap().to_string();
        let ok2 = send(
            s.port,
            "POST",
            "/_quillo/mcp",
            &[
                ("cookie", cookie2.as_str()),
                ("content-type", "application/json"),
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "tools/list"),
            ],
            mcp_body,
        );
        assert_eq!(ok2.status, 200, "{}", ok2.body);
    }

    // F96-5: malformed PNG does not leak ChunkType { ... } debug formatting
    let img_dir = temp_dir("fb96-img");
    let bad_png = img_dir.join("bad.png");
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(b"ipt>");
    bytes.extend_from_slice(&0u32.to_be_bytes());
    std::fs::write(&bad_png, bytes).unwrap();
    let img_qwe = img_dir.join("main.qwe");
    std::fs::write(
        &img_qwe,
        r#"
let r = image.info("bad.png")
print(error(r))
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", img_qwe.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let msg = String::from_utf8_lossy(&out.stdout);
    assert!(!msg.contains("ChunkType {"), "leaked debug struct: {}", msg);
    // FEEDBACK108.md, Q-1646 (branch feedback107-109): the decoder's text is said in plain words,
    // naming the file, where it was the library's "corrupt or invalid".
    assert!(msg.contains("bad.png: the PNG is damaged, or of a kind this does not read"), "{}", msg);
}

#[test]
fn f97_json_budget_http_content_length_and_log_redaction() {
    // F97-1 & F97-2: JSON pre-scan & distinct error messages + empty-container handling
    let ok_dense = format!("[{}]", std::iter::repeat("0").take(1_000_000).collect::<Vec<_>>().join(","));
    let over_dense = format!("[{}]", std::iter::repeat("0").take(1_000_001).collect::<Vec<_>>().join(","));
    let ok_empty = format!("[{}]", std::iter::repeat("{}").take(1_000_000).collect::<Vec<_>>().join(","));

    let d = temp_dir("fb97-json");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
server fn tally(xs: list<int>) -> int = len(xs)
route POST /parse {
    let r = json.parse(request.body)
    is_err(r) ? error(r) : "parsed"
}
route POST /route ? { json: list } = `matched:${len(json)}`
route POST /route = "missed"
"#,
    )
    .unwrap();
    let s = serve_with(&main, &[]);

    assert_eq!(send(s.port, "POST", "/parse", &[], &ok_dense).body, "parsed");
    assert_eq!(send(s.port, "POST", "/parse", &[], &ok_empty).body, "parsed");
    let over_msg = send(s.port, "POST", "/parse", &[], &over_dense).body;
    assert!(over_msg.starts_with("too many values:") && over_msg.contains("more values than JSON of its length may have"), "{}", over_msg);

    let rpc = send(s.port, "POST", "/_quillo/rpc/tally", &[("content-type", "application/json")], &format!("[{}]", over_dense));
    assert_eq!(rpc.status, 400);
    assert!(rpc.body.contains("more values than JSON of its length may have"), "{}", rpc.body);

    // F97-2: 40 MB dense list rejected via pre-scan quickly without large heap allocation
    let mut big = String::with_capacity(40_000_005);
    big.push('[');
    for i in 0..20_000_001usize {
        if i > 0 {
            big.push(',');
        }
        big.push('0');
    }
    big.push(']');
    let t0 = std::time::Instant::now();
    let res = quillo::value::Value::parse_json(&big);
    assert!(res.is_err() && t0.elapsed() < std::time::Duration::from_secs(2), "{:?}", t0.elapsed());

    // F97-5: HTTP client Content-Length validation (hostile mock HTTP/1.1 server)
    let cl_port = free_port();
    let listener = TcpListener::bind(("127.0.0.1", cl_port)).unwrap();
    std::thread::spawn(move || {
        for _ in 0..5 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            let _ = reader.read_line(&mut req_line);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let reply = if req_line.contains("/dup-mismatch") {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 5\r\nConnection: close\r\n\r\nokXXX"
            } else if req_line.contains("/negative") {
                "HTTP/1.1 200 OK\r\nContent-Length: -1\r\nConnection: close\r\n\r\nok"
            } else if req_line.contains("/overflow") {
                "HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999\r\nConnection: close\r\n\r\nok"
            } else if req_line.contains("/chunked-cl") {
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 2\r\nConnection: close\r\n\r\n2\r\nok\r\n0\r\n\r\n"
            } else {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            };
            let _ = stream.write_all(reply.as_bytes());
            let _ = stream.flush();
        }
    });

    let out = run_script(&format!(
        r#"
let opts = {{ public_only: false }}
for p in ["/dup-mismatch", "/negative", "/overflow"] {{
    let r = http.get("http://127.0.0.1:{port}" + p, {{}}, opts)
    print(p + ":" + (is_err(r) ? "ERR" : "OK:" + r.body))
}}
let c = http.get("http://127.0.0.1:{port}/chunked-cl", {{}}, opts)
let d = http.get("http://127.0.0.1:{port}/dup-same", {{}}, opts)
print("chunked:" + c.body)
print("dup-same:" + d.body)
"#,
        port = cl_port
    ));
    for p in ["/dup-mismatch:ERR", "/negative:ERR", "/overflow:ERR", "chunked:ok", "dup-same:ok"] {
        assert!(out.contains(p), "missing {} in:\n{}", p, out);
    }

    // F97-6: log redaction covers passphrase, pin, csrf
    let redacted = quillo::server::log_url("/reset?passphrase=s1&pin=1234&csrf=c1&csrf_token=c2&user_passphrase=s2&q=ok");
    assert_eq!(redacted, "/reset?passphrase=[hidden]&pin=[hidden]&csrf=[hidden]&csrf_token=[hidden]&user_passphrase=[hidden]&q=ok");
}

#[test]
fn f97_data_and_blob_url_blocking_plus_refresh_and_client_runtime() {
    // F97-3 & F97-6 server-side HTML + Markdown + headers + <meta refresh>
    let d = temp_dir("fb97-xss");
    let main = d.join("main.qwe");
    std::fs::write(
        &main,
        r#"
route GET /page ? { u: str = "" } = <html>
    <head>
        <meta http-equiv="refresh" content={u}/>
    </head>
    <body>
        <script src={u}></script>
        <img src={"data:image/png;base64,AA=="}/>
    </body>
</html>
route GET /md ? { u: str = "" } = markdown(`[go](${u}) ![img](data:image/png;base64,AA==)`)
route GET /mdpage ? { u: str = "" } = markdown_page(`[go](${u})`)
route GET /hdr ? { u: str = "" } = respond(200, "ok", { refresh: u })
"#,
    )
    .unwrap();
    let s = serve_with(&main, &[]);

    let r_data = send(s.port, "GET", "/page?u=data%3Atext%2Fjavascript%2Calert(1)", &[], "");
    assert!(r_data.body.contains("src=\"about:blank#blocked\""), "{}", r_data.body);
    assert!(r_data.body.contains("src=\"data:image/png;base64,AA==\""), "{}", r_data.body);

    let r_blob = send(s.port, "GET", "/page?u=blob%3Ahttps%3A%2F%2Fexample.com%2F1", &[], "");
    assert!(r_blob.body.contains("src=\"about:blank#blocked\""), "{}", r_blob.body);

    let r_meta = send(s.port, "GET", "/page?u=0%3Burl%3Djavascript%3Aalert(1)", &[], "");
    assert!(r_meta.body.contains("content=\"about:blank#blocked\""), "{}", r_meta.body);

    let r_md = send(s.port, "GET", "/md?u=data%3Atext%2Fhtml%2Chi", &[], "");
    assert!(r_md.body.contains("href=\"about:blank#blocked\"") && r_md.body.contains("src=\"data:image/png;base64,AA==\""), "{}", r_md.body);

    let r_mdp = send(s.port, "GET", "/mdpage?u=data%3Atext%2Fhtml%2Chi", &[], "");
    assert!(r_mdp.body.contains("href=\"about:blank#blocked\""), "{}", r_mdp.body);

    let r_hdr = send(s.port, "GET", "/hdr?u=0%3Burl%3Djavascript%3Aalert(1)", &[], "");
    assert_eq!(r_hdr.status, 500, "{}", r_hdr.body);

    let r_hdr_ok = send(s.port, "GET", "/hdr?u=5%3Burl%3D%2Fnext", &[], "");
    assert_eq!(r_hdr_ok.status, 200, "{}", r_hdr_ok.body);

    // Chrome check covering changed runtime.js lines (script[src] blob:/data:, meta[content] refresh)
    let Some(chrome) = chrome_bin() else {
        eprintln!("skipping browser check: needs Chrome and Node 22+");
        return;
    };
    let bd = temp_dir("fb97-chrome");
    let bmain = bd.join("main.qwe");
    std::fs::write(
        &bmain,
        r#"
component App() {
    state js_src = "/ok.js"
    state ref = "10; url=/ok"
    <div>
        <meta id="m" http-equiv="refresh" content={ref}/>
        <script id="sc" src={js_src}></script>
        <button id="swap1" @click={() => {
            js_src = "blob:https://example.com/abc"
            ref = "0; url=\"javascript:alert(1)\""
        }}>s1</button>
        <button id="swap2" @click={() => {
            js_src = "data:text/javascript,alert(1)"
            ref = "0; url='data:text/html,hi'"
        }}>s2</button>
        <button id="swap3" @click={() => {
            ref = "no-url-here"
        }}>s3</button>
    </div>
}
route GET / = <html><body><App/></body></html>
route GET /ok.js = respond(200, "//ok", { "content-type": "application/javascript" })
route GET /ok = "ok"
"#,
    )
    .unwrap();
    let bs = serve_with(&bmain, &[]);
    let driver = bd.join("driver.js");
    std::fs::write(
        &driver,
        r#"(async () => {
  const tick = (ms = 35) => new Promise((r) => setTimeout(r, ms));
  const wait = async (f, ms = 10000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) { try { if (f()) return true; } catch (_) {} await tick(25); }
    return false;
  };
  await wait(() => (window[Symbol.for("quillo")] || {}).booted);
  document.getElementById("swap1").click();
  await tick(60);
  const s1_src = document.getElementById("sc").getAttribute("src");
  const s1_ref = document.getElementById("m").getAttribute("content");
  document.getElementById("swap2").click();
  await tick(60);
  const s2_src = document.getElementById("sc").getAttribute("src");
  const s2_ref = document.getElementById("m").getAttribute("content");
  document.getElementById("swap3").click();
  await tick(60);
  const s3_ref = document.getElementById("m").getAttribute("content");
  document.body.setAttribute("data-result", JSON.stringify({ s1_src, s1_ref, s2_src, s2_ref, s3_ref }));
})();"#,
    )
    .unwrap();
    let run_js = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/run.js");
    let out = Command::new("node")
        .env_remove("QUILLO_PAGE_FOCUS")
        .env_remove("QUILLO_PAGE_CDP")
        .arg(&run_js)
        .arg(&chrome)
        .arg(format!("http://127.0.0.1:{}/", bs.port))
        .arg(bd.join("profile"))
        .arg("45000")
        .arg(&driver)
        .output()
        .expect("node");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["s1_src"], "about:blank#blocked", "{}", v);
    assert_eq!(v["s1_ref"], "about:blank#blocked", "{}", v);
    assert_eq!(v["s2_src"], "about:blank#blocked", "{}", v);
    assert_eq!(v["s2_ref"], "about:blank#blocked", "{}", v);
    assert_eq!(v["s3_ref"], "no-url-here", "{}", v);
}

fn chrome_bin() -> Option<PathBuf> {
    support::chrome()
}
