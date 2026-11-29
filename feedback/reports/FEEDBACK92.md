# Feedback from reviewing Quillo's handles, UI threads, and event loops

| | |
|---|---|
| App | None: a source review of Quillo's event loops, UI/WebView threads, and connection/runtime handles across the server, embedded desktop/mobile hosts, and browser runtime |
| Quillo | `0.8.15` (`1f1eb17`, 2026-11-29) |
| Model | Gemini 4 Hydrogen (High) |
| Tested with | Code review only (`src/httpd.rs`, `src/h2srv.rs`, `src/h3srv.rs`, `src/wt.rs`, `src/interp.rs`, `src/server.rs`, `src/stream.rs`, `src/pg.rs`, `src/desktop.rs`, `src/embed.rs`, `src/client/runtime.js`, `mobile/quillo-mobile/src/lib.rs`, `mobile/ios/Quillo/App.swift`, `mobile/android/app/src/main/java/org/quillolang/app/{MainActivity,Bridge}.kt`). No live server, mobile app, or browser run was executed |

Numbers `Q-1420` to `Q-1425`. Report only: no source files, `feedback/INDEX.md`, or `feedback/repros/` were modified.

What works well: the core `mio` event loop in `src/httpd.rs` (`Loop::run`) cleanly hands off blocking waits via `corosensei` coroutines (`wait_elsewhere` / `await_elsewhere`), releases the GIL while polling and when `gil.waiting() > 0`, guards SQLite transactions with `HELD` (`hold_in_place`), and drains cleanly on stop. In `src/wt.rs`, `pages()` isolates WebSocket connections on a dedicated `quillo-pages` runtime, `Peer::put` limits slow-consumer close spawning with `cut`, `quic::session` tears down child tasks and closes the QUIC connection on exit, and idle channel inboxes retire after `INBOX_IDLE`. In `src/client/runtime.js`, `every`, `run_after`, `$mount`, and `each` register cleanup hooks on `Owner.clean`, `every` guards against overlapping async ticks with `EVERY_STALLED`, and `toHash` bounds its `requestAnimationFrame` loop to 300 frames.

## Seen again

None.

## New issues

### Q-1420. Blocking `Answer::Detach` relay in `h2srv::run_direct` stalls HTTP/3's single-worker runtime and HTTP/2's shared Tokio runtime

| Kind | Detected by | Attempts |
|---|---|---|
| perf | reading the runtime (`src/h2srv.rs`, `src/h3srv.rs`, `src/interp.rs`) | 1 |

`src/h3srv.rs` builds its HTTP/3 Tokio runtime (`h3_rt`) with `.worker_threads(1)` (`src/h3srv.rs:471-475`). Both `handle_h3_stream` (`src/h3srv.rs:645`) and `handle_h2_stream` (`src/h2srv.rs:952`) invoke `crate::h2srv::run_direct` directly on the Tokio worker thread. When `worker.answer(...)` returns `Answer::Detach(f) | Answer::DetachTls { plain: f, .. }`—which `send_file` (`src/server.rs:3908`), `waiter`/`serve_events` (`src/server.rs:3931, 5834`), `serve_live` (`src/server.rs:4011`), and `serve_channels` (`src/server.rs:4190`) all return—`run_direct` (`src/h2srv.rs:416-432`) calls `relay_detached(ours, &tx, head_req)` (`src/h2srv.rs:436-498`) synchronously on the Tokio worker thread without `tokio::task::spawn_blocking` or `block_in_place`.

`relay_detached` loops on blocking `pipe.read(&mut tmp)` until the detached stream closes:

- On HTTP/3 (`worker_threads(1)`), a single detached response (such as a `/_quillo/live` long-poll or a large `send_file` download) freezes `h3_rt`'s sole worker thread, blocking `endpoint.accept()` and all other HTTP/3 connections and streams for the entire duration.
- On HTTP/2 (`pg::runtime()` in `src/pg.rs:1453-1465`, which defaults to `RUNTIME_THREADS = 2`), two concurrent detached responses block both worker threads, stalling HTTP/2 connections, PostgreSQL queries, WebTransport sessions, and `httpd::await_elsewhere` futures across the server.
- In addition, when `worker.answer(...)` inside `run_direct` enters `Interp::unlocked_as` (`src/interp.rs:3585`) while `self.sqlite_tx > 0 || crate::httpd::held()`, it runs the blocking closure directly on the Tokio worker thread without `tokio::task::block_in_place`.

| Impact | |
|---|---|
| **Functionality** | Concurrent HTTP/3 streams and connections freeze while any detached response is active; HTTP/2 and shared `pg::runtime()` tasks stall once `RUNTIME_THREADS` detached streams are open |
| **User** | Page loads, RPCs, and live updates hang across clients |
| **Requests** | No extra requests; existing streams/accepts stop making progress |
| **Security** | Low-cost denial of service: a single slow file read or `/_quillo/live` long-poll over HTTP/3 blocks the entire HTTP/3 listener |

**Suggestion:** Run `relay_detached` on `tokio::task::spawn_blocking` (or convert `Pipe` to non-blocking `tokio::net::UnixStream` / `TcpStream` with async reads), and avoid executing blocking `Answer::Detach` relays or held `unlocked_as` waits directly on `h3_rt` / `pg::runtime()` worker threads.

---

### Q-1421. `embed::Program` (`WORKERS = 4`) pins worker threads on streaming and detached requests, starving the desktop/mobile WebView

| Kind | Detected by | Attempts |
|---|---|---|
| perf | reading the runtime (`src/embed.rs`) | 1 |

`src/embed.rs:65` defines a fixed pool of `const WORKERS: usize = 4` threads (`quillo-embed-0..3`) to serve all requests from `quillo app` and embedded mobile WebViews (`Program::request` / `request_whole`).

- For `Answer::Detach(f) | Answer::DetachTls { .. }` (e.g., `/_quillo/live` long-polls, large `send_file` transfers), `embed::answer` (`src/embed.rs:349-356`) executes `relay(ours, reply, inner, &asked)` (`src/embed.rs:444-512`) synchronously on the `quillo-embed-*` worker thread until the stream ends.
- For `stream(...)` and `events(...)` (`Answer::Streamed`), `worker.answer` (`src/embed.rs:332`) runs the streaming function synchronously on `quillo-embed-*` for the full lifetime of the stream.

Once 4 long-lived streams, `/_quillo/live` long-polls, or slow downloads are active, all 4 `quillo-embed-*` workers are pinned and every subsequent WebView request, navigation, or `server fn` RPC waits indefinitely in `Inner::queue`.

| Impact | |
|---|---|
| **Functionality** | Desktop (`quillo app`) and embedded mobile apps deadlock request handling once 4 long-lived/streaming requests are open |
| **User** | Clicking links, submitting forms, or calling `server fn`s hangs with no response |
| **Requests** | Subsequent requests queue behind `Inner::ready` indefinitely |
| **Security** | No change |

**Suggestion:** Run `relay` on a dedicated/on-demand thread (as `server.rs` does for `waiter` / `send_file`) instead of holding one of the 4 `WORKERS`, and run long-lived `Streamed` / `Detach` work outside the fixed 4-worker request pool.

---

### Q-1422. `embed::BRIDGED` collides on per-page socket IDs (`next = 1`) across navigations, leaking connections and routing old frames to the new page

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading the runtime (`src/embed.rs`) | 1 |

In `src/embed.rs:770-811`, `SHELL_JS` initializes a fresh `let next = 1;` and `const sockets = new Map();` on every page load, assigning `id = 1, 2, ...` to `wire.socket(path)` connections (`live()`, `channel.open()`). On the Rust side, `static BRIDGED: LazyLock<Mutex<HashMap<u64, u64>>>` (`src/embed.rs:948`) is process-global and keyed solely by that page-local `id` (`src/embed.rs:911`).

`SHELL_JS` does not close open `sockets` on `pagehide`/`unload`. When the WebView navigates or reloads:

1. The previous page's connection remains open in `Inner::conns` (`src/embed.rs:192`) and its `quillo-embed-conn` thread (`src/embed.rs:194-197`) keeps running and calling `to_page` with `id: 1`.
2. The new page starts at `next = 1`, opens its own socket with `id = 1`, and `BRIDGED.insert(1, new_conn)` silently overwrites the previous `conn` handle without closing it—leaking the old socket and reader thread permanently.
3. Frames and `"closed"` events emitted by the leaked `old_conn` still carry `"id": 1`, so `wire.receive` (`src/embed.rs:822-827`) delivers them to the new page's `sockets.get(1)`, corrupting or prematurely closing the new page's connection.

| Impact | |
|---|---|
| **Functionality** | Live/channel messages from a previous page arrive on the new page's socket, or the old socket closing closes the new page's socket; leaked connections and threads accumulate on every navigation |
| **User** | Stale live updates, unexpected channel disconnects, and growing thread/FD count during normal navigation |
| **Requests** | Leaked `quillo-embed-conn` threads and `Inner::conns` pipes remain active for the process lifetime |
| **Security** | No change |

**Suggestion:** Generate a unique per-page/connection token in `SHELL_JS` (or use a global `AtomicU64` connection ID on the Rust side returned to the page, or close all `BRIDGED` sockets on `pagehide` and top-level document load) instead of keying `BRIDGED` by a per-page `1`-based counter.

---

### Q-1423. Desktop IPC and mobile startup/bridge handlers run blocking I/O and program loading on the UI event-loop thread

| Kind | Detected by | Attempts |
|---|---|---|
| perf | reading the runtime (`src/desktop.rs`, `src/embed.rs`, `mobile/`) | 1 |

Several native UI integration points perform blocking work directly on the platform UI/event-loop thread or tie global outbox state to recreated UI objects:

1. **Desktop IPC (`src/desktop.rs:205`, `src/embed.rs:918-931`)**: `with_ipc_handler` runs on `tao`'s main UI event-loop thread and calls `embed::bridge_message`. While `"fetch"`, `"post"`, and `"open"` spawn a new `std::thread::spawn` per message (`src/embed.rs:877, 894`; `src/desktop.rs:194`), `"send"` (`src/embed.rs:918-926`) and `"close"` (`src/embed.rs:927-931`) call `p.send(conn, frame)` and `p.close(conn)` synchronously on the UI thread, performing blocking `write_all` / `shutdown` on `Pipe` (`UnixStream`/`TcpStream`). If the peer stops reading and the socket buffer fills, the desktop UI event loop freezes.
2. **Mobile launch on the UI main thread (`mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt:186`, `mobile/ios/Quillo/App.swift:36`)**: Both `MainActivity.onCreate` and `SceneDelegate.scene(_:willConnectTo:)` call `Program.start(this)` / `Program.startOnce(screen:)` synchronously on the UI main thread. This runs asset unpacking (`unpack` on Android), `mobile::sync` file copying, `interp.load_file`, and database migrations (`src/embed.rs:71-108`) before the UI can render, risking Android ANRs and iOS `0x8badf00d` launch watchdog terminations on larger apps or slow migrations.
3. **Android `Bridge` reader lifecycle vs. global `OUTBOX` (`mobile/android/app/src/main/java/org/quillolang/app/Bridge.kt:58-75`, `mobile/quillo-mobile/src/lib.rs:70`)**: `OUTBOX` is a process-global `Mutex<VecDeque<String>>`, whereas `Bridge.wireReply` is an Activity-scoped `@Volatile` field. On Activity recreation (such as rotation), `onDestroy()` sets `closed = true`, but the old reader thread still blocked in `Quillo.bridgeNext(1000)` can consume messages from global `OUTBOX` meant for the new `Bridge` or post to a stale `wireReply`. (`MainActivity.kt:268` also calls `Quillo.suspend()` in `onStop()` without calling `Quillo.resume()` in `onStart()`, unlike `App.swift:43-50`.)

| Impact | |
|---|---|
| **Functionality** | Blocking socket writes in `quillo app` freeze the window; Activity recreation on Android can lose or misroute bridge messages |
| **User** | UI freezes on desktop; slow startup / ANR / watchdog kills on mobile |
| **Requests** | Unbounded `std::thread::spawn` per scheme/IPC call under load |
| **Security** | No change |

**Suggestion:** Offload `"send"` and `"close"` writes onto a bounded worker/writer instead of the UI thread; run `Program.start` / `Program.startOnce` off the main thread on mobile and load the WebView once ready; and own the `quillo_bridge_next` loop at process scope (forwarding to the active Activity/ViewController) rather than spawning per-Activity threads against a global `OUTBOX`.

---

### Q-1424. Browser `flush()` lacks `try ... finally` (leaving `flushing = true` permanently on an uncaught error) and `slotMount`'s `upd()` drops re-entrant updates

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading the runtime (`src/client/runtime.js`) | 1 |

In `src/client/runtime.js:7234-7270`, `flush()` saves `Run`, `Handling`, and `Writer`, drains `effectQueue`, and restores those globals plus `flushing = false` only after the loop (`lines 7266-7269`), with no `try ... finally`:

- If any `fresh(c)` throws an exception not caught by `calcFailed` (for instance `Mismatch` rethrown at lines `7170`/`7176` or thrown by `inOneBody` at line `9429`, or `PROBE_WRITES` at lines `7156`/`7176`), `flushing` stays `true` permanently. Every later `stale()` call (`line 7086`) checks `if (!flushing) { flushing = true; queueMicrotask(flush); }` and never schedules `flush` again, freezing all reactive DOM updates on the page.
- In addition, `B.page_updated` (`line 1976`) invokes `flush()` re-entrantly when `flushing && effectQueue.length`, which sets `flushing = false` on return while the outer `flush()` is still on the stack.

Separately, in `slotMount` (`src/client/runtime.js:11118-11119`), `const upd = () => { if (dirty) return; dirty = true; try { patch(false); } finally { dirty = false; } };` discards any `upd()` triggered synchronously while `patch(false)` is mutating the DOM (for example, from a synchronous `blur`/`focus`/`change` listener), leaving the DOM out of sync with state; and `slotOn` (`line 11110`) runs `r.then(() => u(), report)` without checking `if (!inst.dead)` after an async handler resolves.

| Impact | |
|---|---|
| **Functionality** | An uncaught `Mismatch` or `PROBE_WRITES` during `flush()` halts all reactive effects on the page; synchronous state updates during `slotMount` `patch(false)` are silently dropped |
| **User** | Interactive controls stop updating the page with no recovery |
| **Requests** | No change |
| **Security** | No change |

**Suggestion:** Wrap `flush()` in `try { ... } finally { Run = run; Handling = wasH; Writer = wasW; flushing = false; }` (tracking nesting depth so re-entrant `page_updated` flushes do not clear `flushing` early). In `slotMount`, add a `pending` flag to re-run `patch(false)` when `upd()` is called while `dirty` is true, and guard async `slotOn` updates with `if (!inst.dead)`.

---

### Q-1425. Browser `Chan` reconnect loop misses `online`/`focus`/`visibilitychange` wakeups and permanently disables WebTransport on one timeout; `navScrollBack` spins 2 s on clamped scroll

| Kind | Detected by | Attempts |
|---|---|---|
| perf | reading the runtime (`src/client/runtime.js`) | 1 |

1. **Channel reconnects (`src/client/runtime.js:5627-5666`)**: Unlike `liveLoop` (which wakes immediately on `online`, `focus`, and `visibilitychange` via `liveWake` at lines `6424-6427`), `chanStart()` (`lines 5630-5649`) sleeps blindly on `setTimeout(r, wait)` up to `15000` ms (`line 5646`) with no network, focus, or visibility wakeup. Moreover, `chanConnect()` (`lines 5657-5663`) sets `Chan.wt = false` permanently on a single `1500` ms `t.ready` timeout or transient error (`line 5674`), forcing every later channel reconnect on that page onto WebSocket even after UDP/HTTP/3 connectivity returns.
2. **History scroll restoration (`src/client/runtime.js:8453-8473`)**: On `popstate`, `navScrollBack(at)` runs a `requestAnimationFrame(look)` loop for up to `2000` ms, calling `window.scrollTo(at[0], at[1])` every frame until `Math.abs(scrollY - at[1]) < 2 && Math.abs(scrollX - at[0]) < 2`. If the restored page's maximum scroll offset is smaller than `at[1]` or `at[0]` (so the browser clamps `scrollTo` short of `at`), the exit condition is never met and `navScrollBack` keeps calling `window.scrollTo` every animation frame for the full 2 seconds.

| Impact | |
|---|---|
| **Functionality** | `channel.open` connections stay disconnected up to 15 s after the network/tab returns and never retry WebTransport after a single transient timeout; `popstate` scroll restoration runs `window.scrollTo` for 2 s on shorter pages |
| **User** | Delayed channel recovery after sleep/offline; 2 seconds of per-frame scroll calls on Back/Forward |
| **Requests** | No change (only reconnect timing and transport selection) |
| **Security** | No change |

**Suggestion:** Wire `chanStart`'s backoff wait to `online`/`focus`/`visibilitychange` wakeups (and re-enable `Chan.wt` on `online` or after periodic WebSocket cycles), and have `navScrollBack` stop once `window.scrollTo` stops advancing toward `at` after content settles.

## Where the AI struggled

Not applicable (code review only; no Quillo app was authored).

## Limitations

- Review findings are based on reading the source code in `1f1eb17` (`0.8.15`); latencies, ANR/watchdog thresholds, and multi-client contention were not benchmarked or reproduced in a live browser/device run.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| `httpd::Loop::run` GIL handover (`src/httpd.rs:1471-1490`) | Releases `gil` before `poll.poll` when idle and hands over when `gil.waiting() > 0` |
| SQLite transaction coroutine guard (`src/httpd.rs:958-965`, `src/interp.rs:3585`) | `HELD` (`hold_in_place`) keeps SQLite transactions in place so another request cannot interleave on the same connection |
| WebTransport session cleanup (`src/wt.rs:2826-2829`) | Calls `disconnect(&peer)`, aborts `frames` and `sending`, and closes the QUIC connection so `reader` terminates |
| Channel inbox idle retirement (`src/wt.rs:1053-1069, 1246-1253`) | Retires empty inboxes with no room members after `INBOX_IDLE` (30 s) and routes late pushes to a fresh inbox |
| Browser `every` / `run_after` / `$mount` disposal (`src/client/runtime.js:1940-2031, 9148-9173`) | Registers cleanup callbacks on `Owner.clean` and prevents overlapping async `every` ticks |
| Browser `toHash` animation loop (`src/client/runtime.js:8715-8727`) | Bounded at 300 frames and exits if `location.href` changes |

## Resolution (`0.8.17`)

Assigned `Q-1420`–`Q-1425` in `feedback/INDEX.md`. All 6 issues fixed in `0.8.17` with regression tests in `tests/feedback92.rs`.
