// Loads a page in headless Chrome, in real time, and prints what its test
// script stored in <body data-result="...">. Talks to Chrome over the
// DevTools protocol (Node's built-in WebSocket), so pages may keep requests
// open (live updates) without stalling the test.
//
//   node run.js <chrome> <url> <profile-dir> [timeout-ms] [script.js]
//
// With a script, it is run in the page once it has loaded; it should set
// data-result itself.
//
// The page's document is read through `Document.prototype`, so that a page whose elements are
// named for its properties (`<img name="body">`) is still read (the review of slice W1;
// FEEDBACK51.md, Q-667; branch feedback86-89).

const { spawn } = require("child_process");
const fs = require("fs");
const path = require("path");
const rtcover = require("./rtcover");

const [chrome, url, profile, timeoutArg, scriptFile] = process.argv.slice(2);
const timeout = Number(timeoutArg || 20000);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function main() {
  fs.rmSync(profile, { recursive: true, force: true });
  const proc = spawn(chrome, [
    "--headless=new", "--disable-gpu", "--no-first-run", "--no-sandbox", "--disable-dev-shm-usage",
    "--remote-debugging-port=0", `--user-data-dir=${profile}`,
    // For leak tests: gc() and exact performance.memory figures.
    "--js-flags=--expose-gc", "--enable-precise-memory-info",
    // More for one test, as QUILLO_CHROME_FLAGS: a fake camera and microphone
    // for the media tests (tests/runtime_cover_media.rs), say.
    ...(process.env.QUILLO_CHROME_FLAGS || "").split(" ").filter(Boolean),
    "about:blank",
  ], { stdio: ["ignore", "ignore", "pipe"] });
  // Every wait below checks the deadline, but a reply Chrome never sends would
  // wait for good: end the run, or one lost reply holds up the whole suite.
  setTimeout(() => { console.error("Chrome stopped answering"); proc.kill(); process.exit(1); }, timeout + 10000).unref();
  // Chrome prints "DevTools listening on ws://127.0.0.1:PORT/..." when ready.
  let log = "";
  proc.stderr.on("data", (d) => { log += d; });
  const deadline = Date.now() + timeout;
  try {
    let port = null;
    while (!port) {
      if (Date.now() > deadline) throw new Error("Chrome did not start:\n" + log.slice(-2000));
      const m = log.match(/DevTools listening on ws:\/\/[^:]+:(\d+)\//);
      if (m) port = m[1];
      if (!port) {
        try { port = fs.readFileSync(path.join(profile, "DevToolsActivePort"), "utf8").split("\n")[0] || null; } catch (_) {}
      }
      await sleep(50);
    }
    // A blank tab first, so the page can be prepared before it loads.
    const target = await (await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: "PUT" })).json();
    const ws = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((ok, bad) => { ws.onopen = ok; ws.onerror = bad; });
    let id = 0;
    const pending = new Map();
    // The events Chrome sent, the last 500, for a page that asks for them with QUILLO_PAGE_CDP
    // (`["@events", { prefix }]`): a service worker's registration id, which
    // `ServiceWorker.deliverPushMessage` takes (FEEDBACK67.md, B.3; branch pwa).
    const events = [];
    ws.onmessage = (m) => {
      const msg = JSON.parse(m.data);
      if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
      else if (msg.method && events.push({ method: msg.method, params: msg.params }) > 500) events.shift();
    };
    // With a session, to a target attached with `flatten` (a service worker's: FEEDBACK67.md, B.3,
    // second review; branch pwa).
    const send = (method, params, sessionId) => new Promise((ok) => { const n = ++id; pending.set(n, ok); ws.send(JSON.stringify(sessionId ? { id: n, method, params, sessionId } : { id: n, method, params })); });
    // Errors the runtime reports (quillo's `report`) are collected from the
    // first script on, for the tests' "errors" checks.
    await send("Page.enable");
    await send("Page.addScriptToEvaluateOnNewDocument", { source: "window.__quilloErrors = [];" });
    // A test's own script that runs before the page's, from the same place, for one that changes
    // what the runtime finds as it starts (QUILLO_PAGE_FIRST, a file): the script given above runs
    // once the page is complete, and the runtime may have started before it (f812_pages, on CI).
    if (process.env.QUILLO_PAGE_FIRST) await send("Page.addScriptToEvaluateOnNewDocument", { source: fs.readFileSync(process.env.QUILLO_PAGE_FIRST, "utf8") });
    // Measuring runtime.js's coverage (rtcover.js): what ran is taken often,
    // since what a page ran before it navigates goes with it.
    const coverDir = process.env.QUILLO_RUNTIME_COVERAGE;
    const covered = new Set();
    const maps = new Map();
    const takeCoverage = async () => {
      if (!coverDir) return;
      const r = await send("Profiler.takePreciseCoverage");
      for (const s of (r.result && r.result.result) || []) {
        if (!maps.has(s.scriptId)) {
          const src = await send("Debugger.getScriptSource", { scriptId: s.scriptId });
          const source = src.result ? src.result.scriptSource : "";
          maps.set(s.scriptId, { source, map: rtcover.mapScript(source) });
        }
        const { source, map } = maps.get(s.scriptId);
        if (map) rtcover.hits(source, s.functions, map, covered);
      }
    };
    if (coverDir) {
      await send("Debugger.enable");
      await send("Debugger.setSkipAllPauses", { skip: true });
      await send("Profiler.enable");
      await send("Profiler.startPreciseCoverage", { callCount: true, detailed: true });
    }
    // A page with the focus, for a test that asks for it with QUILLO_PAGE_FOCUS: without a window,
    // Chrome gives the page none, and sends no `blur` or `focusout` (FEEDBACK61.md, Q-896; branch
    // feedback61).
    if (process.env.QUILLO_PAGE_FOCUS) await send("Emulation.setFocusEmulationEnabled", { enabled: true });
    await send("Page.navigate", { url });
    if (scriptFile) {
      for (;;) {
        if (Date.now() > deadline) throw new Error("the page did not load");
        // A new tab starts as about:blank, which is "complete" too: wait for
        // our page, or the script would run in the blank one and be lost
        // when ours replaces it (which slow machines show).
        const origin = new URL(url).origin;
        const ready = `location.origin === ${JSON.stringify(origin)} && Object.getOwnPropertyDescriptor(Document.prototype, 'readyState').get.call(document) === "complete"`;
        const r = await send("Runtime.evaluate", { expression: ready, returnByValue: true });
        if (r.result && r.result.result && r.result.result.value === true) break;
        await takeCoverage();
        await sleep(50);
      }
      await send("Runtime.evaluate", { expression: fs.readFileSync(scriptFile, "utf8") });
    }
    for (;;) {
      if (Date.now() > deadline) {
        // Say where the page was, to tell a slow machine from a stuck page.
        const r = await send("Runtime.evaluate", { expression: "JSON.stringify({ url: location.href, ready: Object.getOwnPropertyDescriptor(Document.prototype, 'readyState').get.call(document), quillo: !!window.quillo, errors: window.__quilloErrors || null, html: Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document) ? Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document).innerHTML.slice(0, 400) : null })", returnByValue: true });
        const where = r.result && r.result.result && r.result.result.value;
        throw new Error("the page did not finish its test in time: " + where);
      }
      // DevTools commands a page asks for, with QUILLO_PAGE_CDP: a JSON list of [method, params] in
      // `data-cdp`, sent in turn, then the attribute taken away, so the page knows (an input
      // method's text, which a page cannot make itself; FEEDBACK61.md, Q-939; branch feedback61).
      if (process.env.QUILLO_PAGE_CDP) {
        const q = await send("Runtime.evaluate", { expression: "Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document) && Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document).getAttribute('data-cdp')", returnByValue: true });
        const asked = q.result && q.result.result && q.result.result.value;
        if (asked) {
          const answers = [];
          for (const [method, params, sessionId] of JSON.parse(asked)) {
            if (method === "@events") { answers.push(events.filter((e) => e.method.startsWith((params && params.prefix) || ""))); continue; }
            const r = await send(method, params, sessionId);
            answers.push(r.result || { error: r.error });
          }
          // What they answered, for a page that asks for it with `data-cdp-out`: Chrome's own
          // manifest and installability checks (FEEDBACK67.md, B.1; branch pwa).
          const out = JSON.stringify(JSON.stringify(answers));
          await send("Runtime.evaluate", { expression: `Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document).hasAttribute('data-cdp-out') && Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document).setAttribute('data-cdp-out', ${out})` });
          await send("Runtime.evaluate", { expression: "Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document).removeAttribute('data-cdp')" });
          continue;
        }
      }
      const r = await send("Runtime.evaluate", { expression: "Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document) && Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.call(document).getAttribute('data-result')", returnByValue: true });
      const v = r.result && r.result.result && r.result.result.value;
      await takeCoverage();
      if (v) { process.stdout.write(v); break; }
      await sleep(process.env.QUILLO_PAGE_CDP ? 20 : 100);
    }
    if (coverDir) rtcover.record(coverDir, "chrome", covered);
    ws.close();
  } finally {
    proc.kill();
  }
}

main().catch((e) => { console.error(String(e)); process.exit(1); });
