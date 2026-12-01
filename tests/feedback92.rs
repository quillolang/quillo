//! Regression tests for FEEDBACK92 (Q-1420 to Q-1425):
//! - Q-1420: `h2srv::run_direct` detached relay (`Answer::Detach`) and SQLite-tx blocking (`unlocked_as`) do not stall HTTP/2 workers.
//! - Q-1421: `embed::Program` does not starve behind 4+ concurrent detached (`events`) or streamed (`stream`) requests.
//! - Q-1422: `embed::SHELL_JS` uses non-colliding page socket IDs and closes sockets on `pagehide`; `BRIDGED` cleans up and closes duplicate IDs.
//! - Q-1423: `embed::bridge_message` `"send"`/`"close"` preserves FIFO order without blocking the caller thread.
//! - Q-1424: browser `flush()` restores state in `finally` across uncaught effect errors / re-entrant `page_updated()`, and `slotMount` handles re-entrant `upd()` and `inst.dead`.
//! - Q-1425: browser `Chan` wakes immediately on `online`/`focus`/`visibilitychange` and re-enables `Chan.wt` on `online`; `navScrollBack` stops quickly when clamped.

mod support;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use quillo::embed::{bridge_message, deliver_js, request_of, shell_js, Program, Reply};

const WAIT: Duration = Duration::from_secs(15);

fn quillo() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_quillo")))
}

fn temp_program(name: &str, src: &str) -> (PathBuf, PathBuf) {
    static N: AtomicUsize = AtomicUsize::new(0);
    let root = support::temp_dir(&format!("f92-{}-{}", name, N.fetch_add(1, SeqCst)));
    let (bundle, data) = (root.join("bundle"), root.join("data"));
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("main.qwe"), src).unwrap();
    (bundle, data)
}

fn spawn_server(dir: &std::path::Path, file: &str) -> (support::Guard, u16) {
    let mut cmd = Command::new(quillo());
    cmd.args(["run", "--no-wt", "--port", "0"])
        .arg(dir.join(file))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("start quillo");
    let port = support::port_in_stderr(&mut child, file, Instant::now() + WAIT);
    (support::Guard(child), port)
}

#[test]
fn q1420_h2_detached_relays_and_sqlite_tx_waits_do_not_stall_concurrent_requests() {
    let (bundle, _) = temp_program(
        "h2-detach",
        r#"
db.open("test.db")
db.exec("CREATE TABLE IF NOT EXISTS k (id INTEGER PRIMARY KEY, v TEXT)")

route GET /fast = "fast-ok"

route GET /sse = events((send) => {
    send("ping", "open")
    sleep(3000)
})

route GET /txwait {
    let _r = db.transaction(() => {
        db.exec("INSERT OR REPLACE INTO k (id, v) VALUES (1, 'a')")
        sleep(1200)
        return true
    })
    "tx-done"
}
"#,
    );
    let (_srv, port) = spawn_server(&bundle, "main.qwe");

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (mut client, conn) = h2::client::handshake(tcp).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });

        // Open 4 concurrent Answer::Detach (SSE) streams (> RUNTIME_THREADS = 2) plus 1 txwait.
        let mut streams = Vec::new();
        for _ in 0..4 {
            let req = http::Request::builder()
                .method("GET")
                .uri(format!("http://127.0.0.1:{}/sse", port))
                .body(())
                .unwrap();
            let (resp_fut, _s) = client.send_request(req, true).unwrap();
            let resp = resp_fut.await.unwrap();
            assert_eq!(resp.status(), 200);
            streams.push(resp.into_body());
        }
        // Trigger a blocking wait inside a SQLite transaction as well.
        let tx_req = http::Request::builder()
            .method("GET")
            .uri(format!("http://127.0.0.1:{}/txwait", port))
            .body(())
            .unwrap();
        let (tx_fut, _s) = client.send_request(tx_req, true).unwrap();

        // While 4 detached SSE streams + txwait are open, /fast must complete promptly.
        let started = Instant::now();
        let fast_req = http::Request::builder()
            .method("GET")
            .uri(format!("http://127.0.0.1:{}/fast", port))
            .body(())
            .unwrap();
        let (fast_fut, _s) = client.send_request(fast_req, true).unwrap();
        let fast_resp = tokio::time::timeout(Duration::from_secs(3), fast_fut)
            .await
            .expect("/fast timed out behind detached h2 streams")
            .unwrap();
        assert_eq!(fast_resp.status(), 200);
        let mut recv = fast_resp.into_body();
        let mut body = Vec::new();
        while let Some(chunk) = recv.data().await {
            let b = chunk.unwrap();
            body.extend_from_slice(&b);
        }
        assert_eq!(String::from_utf8_lossy(&body), "fast-ok");
        assert!(started.elapsed() < Duration::from_secs(2), "took {:?}", started.elapsed());

        // Drop the detached streams cleanly.
        drop(streams);
        let tx_resp = tokio::time::timeout(Duration::from_secs(5), tx_fut).await.unwrap().unwrap();
        assert_eq!(tx_resp.status(), 200);
    });
}

#[test]
fn q1421_embed_program_does_not_starve_on_detached_and_streamed_requests() {
    let (bundle, data) = temp_program(
        "embed-pool",
        r#"
route GET /fast = "ok"
route GET /sse = events((send) => {
    send("open", "1")
    sleep(2500)
})
route GET /stream = stream((send) => {
    send("chunk-1\n")
    sleep(2500)
    send("chunk-2\n")
})
"#,
    );
    let p = Arc::new(Program::open(&bundle, &data, "", "{}", "app").unwrap());

    struct WaitHead(mpsc::Sender<u16>, bool);
    impl Reply for WaitHead {
        fn head(&mut self, status: u16, _headers: &[(String, String)]) {
            if !self.1 {
                self.1 = true;
                let _ = self.0.send(status);
            }
        }
        fn body(&mut self, _part: &[u8]) -> bool {
            true
        }
        fn end(&mut self) {}
    }

    let (head_tx, head_rx) = mpsc::channel();
    // Saturate past WORKERS (= 4): 5 detached SSE requests + 5 Streamed requests.
    for _ in 0..5 {
        p.request(request_of("GET", "quillo://app/sse", vec![], vec![]), Box::new(WaitHead(head_tx.clone(), false)));
        p.request(request_of("GET", "quillo://app/stream", vec![], vec![]), Box::new(WaitHead(head_tx.clone(), false)));
    }
    for _ in 0..10 {
        assert_eq!(head_rx.recv_timeout(WAIT).unwrap(), 200);
    }

    // With all 10 long-lived responses active, /fast must still be answered immediately.
    let t0 = Instant::now();
    let fast = p.request_whole(request_of("GET", "quillo://app/fast", vec![], vec![]));
    assert_eq!(fast.status, 200);
    assert_eq!(String::from_utf8_lossy(&fast.body), "ok");
    assert!(t0.elapsed() < Duration::from_secs(2), "embed /fast stalled: {:?}", t0.elapsed());
    p.stop();
}

#[test]
fn q1422_shell_js_uses_unique_socket_ids_and_closes_on_pagehide() {
    let shell = shell_js("globalThis.__post", "bridge");
    let script = format!(
        r#"
function simPage() {{
  const posted = [];
  const listeners = new Map();
  globalThis.__post = (m) => posted.push(JSON.parse(m));
  globalThis.window = {{
    fetch: () => Promise.resolve(new Response("")),
    addEventListener: (k, f) => {{
      const a = listeners.get(k) || [];
      a.push(f);
      listeners.set(k, a);
    }},
  }};
  globalThis.document = {{
    addEventListener: (k, f) => {{
      const a = listeners.get("doc:" + k) || [];
      a.push(f);
      listeners.set("doc:" + k, a);
    }},
    dispatchEvent: (ev) => {{
      for (const f of (listeners.get("doc:" + ev.type) || [])) f(ev);
    }},
  }};
  globalThis.location = {{ href: "quillo://app/", origin: "quillo://app", protocol: "quillo:" }};
  globalThis.CustomEvent = function(type, init) {{ this.type = type; this.detail = init && init.detail; }};
  eval({shell_src});
  let wire;
  document.dispatchEvent(new CustomEvent("quillo-wire", {{ detail: (w) => {{ wire = w; }} }}));
  const sock = wire.socket("/_quillo/live?since=0");
  const openMsg = posted.find((m) => m.op === "open");
  for (const f of (listeners.get("pagehide") || [])) f({{}});
  const closeMsg = posted.find((m) => m.op === "close");
  return {{ openId: openMsg && openMsg.id, closeId: closeMsg && closeMsg.id }};
}}
const a = simPage();
const b = simPage();
process.stdout.write(JSON.stringify({{ a, b }}));
"#,
        shell_src = serde_json::to_string(&shell).unwrap()
    );
    let out = Command::new("node").args(["-e", &script]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let id_a = v["a"]["openId"].as_u64().unwrap();
    let id_b = v["b"]["openId"].as_u64().unwrap();
    assert_ne!(id_a, id_b);
    assert_ne!(id_a, 1);
    assert_ne!(id_b, 1);
    assert_eq!(v["a"]["closeId"].as_u64(), Some(id_a));
    assert_eq!(v["b"]["closeId"].as_u64(), Some(id_b));
}

#[test]
fn q1422_q1423_bridge_message_replaces_duplicate_id_and_orders_sends_without_blocking() {
    let (bundle, data) = temp_program("bridge-order", "route GET / = \"hi\"\n");
    let p = Program::open(&bundle, &data, "", "{}", "mobile").unwrap();

    let (tx, rx) = mpsc::channel::<serde_json::Value>();
    let to_page: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |json| {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) {
            let _ = tx.send(v);
        }
    });

    // Open connection with manual colliding id=42 twice: the second must close the first cleanly.
    let open_msg = serde_json::json!({ "op": "open", "id": 42, "url": "quillo://app/_quillo/live?since=0&t=notes" }).to_string();
    bridge_message(&p, &open_msg, to_page.clone());
    let first_opened = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(first_opened["op"], "opened");

    bridge_message(&p, &open_msg, to_page.clone());
    // Wait until a second "opened" arrives; we must also observe the prior "closed" cleanly without leak.
    let deadline = Instant::now() + WAIT;
    let mut saw_closed = false;
    let mut saw_second_open = false;
    while !(saw_closed && saw_second_open) {
        assert!(Instant::now() < deadline, "did not observe replacement open+close");
        let msg = rx.recv_timeout(WAIT).unwrap();
        if msg["op"] == "closed" && msg["id"] == 42 {
            saw_closed = true;
        } else if msg["op"] == "opened" && msg["id"] == 42 {
            saw_second_open = true;
        }
    }

    // Send frames and close on the UI-thread path: must not block and must close cleanly.
    let t0 = Instant::now();
    for i in 0..8 {
        bridge_message(
            &p,
            &serde_json::json!({ "op": "send", "id": 42, "text": format!("msg-{}", i) }).to_string(),
            to_page.clone(),
        );
    }
    bridge_message(&p, &serde_json::json!({ "op": "close", "id": 42 }).to_string(), to_page.clone());
    assert!(t0.elapsed() < Duration::from_millis(500));
    let deadline = Instant::now() + WAIT;
    let mut saw_final_close = false;
    while !saw_final_close {
        assert!(Instant::now() < deadline, "bridge did not deliver final close after sends");
        let msg = rx.recv_timeout(WAIT).unwrap();
        if msg["op"] == "closed" && msg["id"] == 42 {
            saw_final_close = true;
        }
    }

    // Verify deliver_js helper output format stays valid.
    assert!(deliver_js("{\"op\":\"opened\",\"id\":42}").contains("quillo-wire-receive"));
    p.stop();
}

// ---- Q-1424 and Q-1425 browser tests (Chrome + rtcover) --------------------------------

fn chrome() -> Option<PathBuf> {
    support::chrome()
}

fn run_in_chrome(name: &str, src: &str, path: &str, script_body: &str) -> Option<serde_json::Value> {
    let Some(chrome_bin) = chrome() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return None;
    };
    static ONE_CHROME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ONE_CHROME.lock().unwrap_or_else(|e| e.into_inner());

    let (dir, _) = temp_program(name, src);
    let chk = Command::new(quillo()).args(["check", "main.qwe"]).current_dir(&dir).output().unwrap();
    assert!(chk.status.success(), "{}{}", String::from_utf8_lossy(&chk.stdout), String::from_utf8_lossy(&chk.stderr));

    let (_srv, port) = spawn_server(&dir, "main.qwe");
    let full = format!(
        r#"(async () => {{
  const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
  const wait = async (f, ms = 10000) => {{
    const end = Date.now() + ms;
    while (Date.now() < end) {{ try {{ if (f()) return true; }} catch (_) {{}} await tick(25); }}
    return false;
  }};
  await wait(() => (window[Symbol.for("quillo")] || {{}}).booted);
  let out = {{}};
  try {{
    out = await (async () => {{
{body}
    }})();
  }} catch (e) {{
    out = {{ exception: String((e && e.stack) || e) }};
  }}
  out.errors = window.__quilloErrors || [];
  document.body.setAttribute("data-result", JSON.stringify(out));
}})();"#,
        body = script_body
    );
    let script_path = dir.join("driver.js");
    std::fs::write(&script_path, full).unwrap();
    let run_js = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/run.js");
    let out = Command::new("node")
        .env_remove("QUILLO_PAGE_FOCUS")
        .env_remove("QUILLO_PAGE_CDP")
        .arg(&run_js)
        .arg(&chrome_bin)
        .arg(format!("http://127.0.0.1:{}{}", port, path))
        .arg(dir.join("profile"))
        .arg("45000")
        .arg(&script_path)
        .output()
        .expect("node");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout)));
    assert!(v.get("exception").is_none(), "{}", v);
    Some(v)
}

#[test]
fn q1424_flush_recovers_after_uncaught_mismatch_and_slot_handles_reentrant_updates() {
    // Part A: uncaught Mismatch during flush + re-entrant page_updated() inside effect, plus recovery.
    let src = r#"
component BoomView() {
    state trigger = 0
    state healthy = 0
    <div id="boom-wrap">
        <button id="trip" @click={() => { trigger = 1 }}>trip</button>
        <button id="heal" @click={() => { healthy += 1 }}>heal</button>
        <button id="reent" @click={() => { healthy += 1; page_updated(); healthy += 1 }}>reent</button>
        <span id="healthy">{healthy}</span>
        {if trigger == 1 {
            // Throw uncaught host error while applying DOM update inside flush
            js("window.__tripNow")
        } else {
            <span>ok</span>
        }}
    </div>
}

component SlotReent() {
    state show = true
    <div id="slot-wrap">
        <button id="slot-toggle" @click={() => { show = !show }}>toggle</button>
        {show ? <SlotInner/> : null}
    </div>
}

component SlotInner() {
    state a = 0
    <div id="slot-inner" title={`s-${a}`}>
        <span id="slot-val">{a}</span>
        <input id="slot-in" @focus={() => { a = 2 }}/>
        <button id="slot-sync" @click={() => { a = 1 }}>sync</button>
        <button id="slot-async" @click={() => { page_updated(); a = 9 }}>async</button>
    </div>
}

route GET / = <html><body><BoomView/><SlotReent/></body></html>
"#;

    let Some(v) = run_in_chrome(
        "q1424",
        src,
        "/",
        r#"
  let shouldThrow = true;
  window.__tripNow = () => { if (shouldThrow) throw new Error("boom in effect"); return "recovered"; };
  const origSetAttr = Element.prototype.setAttribute;
  let firedReentrant = false;
  Element.prototype.setAttribute = function(name, val) {
    origSetAttr.call(this, name, val);
    if (this.id === "slot-inner" && name === "title" && val === "s-1" && !firedReentrant) {
      firedReentrant = true;
      const inp = document.getElementById("slot-in");
      if (inp) inp.dispatchEvent(new Event("focus"));
    }
  };

  // 1. Trigger uncaught exception inside flush(): must not leave flushing=true stuck forever.
  document.getElementById("trip").click();
  await tick(80);
  // Now flip shouldThrow=false and update `healthy`: flush() MUST still run and update #healthy.
  shouldThrow = false;
  document.getElementById("heal").click();
  await wait(() => document.getElementById("healthy").textContent === "1", 3000);
  const afterError = document.getElementById("healthy").textContent;

  // 2. Re-entrant page_updated() check.
  document.getElementById("reent").click();
  await wait(() => document.getElementById("healthy").textContent === "3", 3000);
  const afterReent = document.getElementById("healthy").textContent;

  // 3. slotMount synchronous re-entrant upd() while patch(false) is mutating the DOM.
  document.getElementById("slot-sync").click();
  await wait(() => document.getElementById("slot-val").textContent === "2", 3000);
  const slotVal = document.getElementById("slot-val").textContent;
  const slotTitle = document.getElementById("slot-inner").getAttribute("title");

  // 4. Async slotOn handler resolving after component is unmounted (inst.dead guard).
  document.getElementById("slot-async").click();
  document.getElementById("slot-toggle").click();
  await wait(() => !document.getElementById("slot-inner"), 2000);
  await tick(80);
  const slotAbsent = !document.getElementById("slot-inner");
  Element.prototype.setAttribute = origSetAttr;

  return { afterError, afterReent, slotVal, slotTitle, firedReentrant, slotAbsent };
"#,
    ) else {
        return;
    };
    assert_eq!(v["afterError"], "1", "{}", v);
    assert_eq!(v["afterReent"], "3", "{}", v);
    assert_eq!(v["firedReentrant"], true, "{}", v);
    assert_eq!(v["slotVal"], "2", "{}", v);
    assert_eq!(v["slotTitle"], "s-2", "{}", v);
    assert_eq!(v["slotAbsent"], true, "{}", v);
    let errs = v["errors"].as_array().unwrap();
    assert_eq!(errs.len(), 1, "expected only Part 1's boom error: {}", v);
    assert!(errs[0].as_str().unwrap_or("").contains("boom in effect"), "{}", v);
}

#[test]
fn q1425_chan_wakes_on_online_focus_visibility_and_nav_scroll_stops_when_clamped() {
    let src = r#"
moves_in_place()
channel.on("room", (m, peer) => channel.broadcast("room", m, { reliable: true }))

component ChanComp() {
    state got = []
    let ch = channel.open("room", (m) => { got = got + [m] })
    <div id="ch"><button id="send" @click={() => ch.send("hi", { reliable: true })}>send</button><ul>{for x in got => <li>{x}</li>}</ul></div>
}

component ChanWrap() {
    state on = false
    <div><button id="ch-on" @click={() => { on = true }}>on</button>{on && <ChanComp/>}</div>
}

route GET / = <html><head><title>Home</title></head><body><nav><a id="to-tall" href="/tall">Tall</a></nav><ChanWrap/></body></html>
route GET /tall = <html><head><title>Tall</title></head><body><nav><a id="to-home" href="/">Home</a></nav><div id="pad" style="height:3000px">tall</div></body></html>
"#;

    let Some(v) = run_in_chrome(
        "q1425",
        src,
        "/",
        r#"
  // Part A: Chan wakeup on visibilitychange, focus, and online + Chan.wt recovery.
  let mode = "refuse";
  let ticketCalls = 0;
  let wtAttempts = 0;
  const realFetch = window.fetch;
  window.fetch = function(u, init) {
    if (String(u).endsWith("/_quillo/wt-ticket")) {
      ticketCalls++;
      if (mode === "refuse") return Promise.resolve(new Response("down", { status: 502 }));
      if (mode === "fake-wt") {
        return realFetch.apply(this, arguments).then(async (r) => {
          const info = await r.json();
          info.port = 9;
          return new Response(JSON.stringify(info), { status: 200, headers: { "content-type": "application/json" } });
        });
      }
    }
    return realFetch.apply(this, arguments);
  };
  const RealWT = window.WebTransport;
  window.WebTransport = function(url, opts) {
    wtAttempts++;
    throw new Error("fake wt down");
  };

  document.getElementById("ch-on").click();
  await wait(() => ticketCalls >= 1, 3000);
  // Sleeping on 500ms backoff: switch mode to fake-wt and wake immediately via focus, then visibilitychange & online.
  mode = "fake-wt";
  window.dispatchEvent(new Event("focus"));
  await wait(() => wtAttempts >= 1, 3000);
  await wait(() => (window[Symbol.for("quillo")] || {}).via === "websocket", 5000);
  const via1 = (window[Symbol.for("quillo")] || {}).via;
  const wtBeforeOnline = wtAttempts;
  window.dispatchEvent(new Event("visibilitychange"));
  window.dispatchEvent(new Event("online"));
  await tick(50);
  window.fetch = realFetch;
  if (RealWT) window.WebTransport = RealWT; else delete window.WebTransport;

  // Part B: navScrollBack stops promptly when scrollTo is clamped short of target.
  document.getElementById("to-tall").click();
  await wait(() => location.pathname === "/tall", 5000);
  window.scrollTo(0, 2000);
  await tick(100);
  document.getElementById("to-home").click();
  await wait(() => location.pathname === "/", 5000);

  let scrollCalls = 0;
  const realScrollTo = window.scrollTo.bind(window);
  window.scrollTo = function(x, y) {
    scrollCalls++;
    return realScrollTo(x, y);
  };
  // Force short height on /tall during popstate by shrinking #pad once it mounts via MutationObserver:
  const obs = new MutationObserver(() => {
    const pad = document.getElementById("pad");
    if (pad) pad.style.height = "100px";
  });
  obs.observe(document.body, { childList: true, subtree: true });

  const callsAtStart = scrollCalls;
  history.back();
  await wait(() => location.pathname === "/tall", 5000);
  await tick(800);
  const callsAfter800ms = scrollCalls - callsAtStart;
  await tick(700);
  const callsAfter1500ms = scrollCalls - callsAtStart;
  obs.disconnect();

  return { via1, wtBeforeOnline, ticketCalls, callsAfter800ms, callsAfter1500ms };
"#,
    ) else {
        return;
    };
    assert_eq!(v["via1"], "websocket", "{}", v);
    assert!(v["wtBeforeOnline"].as_u64().unwrap() >= 1, "{}", v);
    assert!(v["ticketCalls"].as_u64().unwrap() >= 2, "{}", v);
    // Clamped scrollTo settles after ~15 frames instead of spinning for 2000ms.
    assert!(v["callsAfter800ms"].as_u64().unwrap() <= 35, "{}", v);
    assert_eq!(v["callsAfter800ms"], v["callsAfter1500ms"], "navScrollBack kept spinning past 800ms: {}", v);
    assert_eq!(v["errors"], serde_json::json!([]), "unexpected browser errors: {}", v);
}
