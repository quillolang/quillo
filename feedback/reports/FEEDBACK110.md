# Feedback from a security and hardening review of Quillo 0.8.24's entry and exit points

| | |
|---|---|
| App | None: a review for the user's request of 2026-12-06 ("check all quillo entry and exit point for security and hardening, create new feedback#.md for findings") |
| Quillo | `main` at `b56eba9` (0.8.24 + its CI fixes); probes ran on `target/release/quillo`, `quillo 0.8.24 (feeeee0, 2026-12-06)` |
| Model | Claude (Opus 5.5, `claude-opus-5-5`), one session, no subagents |
| Tested with | `quillo check` and `quillo run` on small programs; curl 8.7.1 (HTTP/1.1, h2c, h2 over TLS); `h2load`; raw HTTP/2 frames from Python sockets; Python `ssl` with ALPN; a small HTTP/3 client built offline from the quinn/h3 crates Quillo pins; a self-signed certificate made with openssl. Only `127.0.0.1`, ports 5871-5875 and 19300-19900. No live server was touched |

Numbers Q-1730 to Q-1749 are this report's; it uses Q-1730 to Q-1735. No source or `feedback/INDEX.md` changed. **Every finding has a repro** in `feedback/repros/Q-NNN-…/` (`main.qwe`, with its header for `run.mjs`, and a `steps.sh` for the steps a request cannot take). All six ran through the harness on 0.8.24, `6 open, 0 fixed, 0 changed`:

```sh
QUILLO=target/release/quillo node feedback/run.mjs Q-1730 Q-1731 Q-1732 Q-1733 Q-1734 Q-1735
```

Q-1732 needs its HTTP/3 client built once: `sh feedback/repros/Q-1732-http3-is-outside-the-connection-limits/build.sh` (offline, about 30 s, into `target/repro-h3client/`). The first probes, before the repros, are in `.git/wip/audit110/work/`.

The last full audit was FEEDBACK75.md (0.8.7, Q-1050 to Q-1095); FEEDBACK104.md covered the developer tools, the supply chain and 0.8.20's package and `js()` doors. This review maps every door of 0.8.24 (below), probes what is new since 0.8.9, and re-checks the hardening defaults. The largest new door is 0.8.15's native HTTPS, HTTP/2 and HTTP/3 server (`src/h2srv.rs`, `src/h3srv.rs`, commit 713cc28), and that is where the findings are.

**What worked well.** Nothing critical, and the HTTP/1 path held everywhere it was tried:
- Path traversal was refused over both HTTP/1 and HTTP/2 in seven encodings, through both `files()` and `file("pub/" + path)`.
- `redirect`, `respond` headers and `set_cookie` names all refuse CR/LF and other control characters, and `redirect` refuses `javascript:`. `quillo check` warns about an open redirect and about `file()` with a path from the request.
- Errors reach visitors as `internal error` only. The session cookie is `__Host-`, HttpOnly, Secure and SameSite=Lax. Pages get `nosniff` and `x-frame-options: SAMEORIGIN`.
- HTTP/2 rapid reset (CVE-2023-44487) is stopped: 2,000 HEADERS+RST_STREAM pairs got a GOAWAY with ENHANCE_YOUR_CALM after stream 41, and none of the reset streams ran its route.
- A slow route over HTTP/2 (`sleep(5000)`, 16 at once) delayed no other request on either protocol.
- Outbound `http.*` re-checks the policy on every redirect, drops the program's headers when the origin changes, and follows only http(s).
- Unix sockets (`--listen unix:`, `quillo fcgi`, the private self socket) are made under umask 077, in a folder with a random name.
- FEEDBACK104's two mediums, Q-1564 and Q-1565, are fixed in the code (the slug, policy and official-build checks now run before any fetch), although no commit message names them.

**What was found** is one gap with two sides. HTTP/2 and HTTP/3 connections are never counted against `--max-connections` or `--connections-per-client`, and neither are TLS handshakes in progress. h2c is on by default on every plain HTTP port, so this reaches every Quillo server, not only those started with `--https`. One HTTP/2 connection also carries up to 256 request bodies at once (HTTP/3: 1,024), where an HTTP/1 connection carries one.

## The doors, mapped

| Kind | Door | Looked at here |
|---|---|---|
| **In: transport** | HTTP/1.1 (`src/httpd.rs`), h2c prior knowledge on the same port, HTTPS with ALPN h2 / http/1.1 (`src/h2srv.rs`), HTTP/3 over QUIC (`src/h3srv.rs`), `--listen unix:`, `quillo fcgi`, the private self socket | all |
| **In: Quillo's own paths** | `/_quillo/` `rpc/`, `markdown`, `mcp`, `live`, `wt`, `wt-ticket`, `channel/`, `udp/`, `later`, `tick/`, `job/`, `join`, `service/`, `service-channel(s)`, `channel-relay`, `announce`, `health`, `health/queries`, `ready`, `metrics`, `describe`, `push`, `sw.js`, `sw-session`, `prefetch-used`, `events`, `dev`, and the hashed files `s/ t/ d/ r/ c/ b/ i/ src/`, `quillo.js`, `media.js` | the dispatch read whole; the token, cross-site and `--watch` gates traced for each |
| **In: sockets** | channel WebSocket and WebTransport (`src/wt.rs`), live (`src/ws.rs`), `udp.listen`, `media.rtp` | the new inline channel path (713cc28) compared with the batched one |
| **In: files and config** | `quillo.policy`, `quillo.confirmed`, `app.toml`, `quillo.lock`, `.qwep`, `.env`, `.quillo/client/` (signed manifest), `quillo build --binary` payload | binary.rs and the package gates read; the rest left to FEEDBACK104/107 |
| **Out: answers** | headers, cookies, redirects, error text, `page_head`, the client bundle, logs | probed with visitor-chosen values |
| **Out: calls** | `http.*` (`src/fetch.rs`), site calls, databases (`src/db.rs`, `own_tables.rs`), Web Push, UDP send | redirects and the policy re-check read |

## New issues

6 issues: 1 high, 2 medium, 3 low, all CONFIRMED: each repro ran on 0.8.24 and shows the issue open.

| Q | Severity | Issue | Repro |
|---|---|---|---|
| Q-1730 | high | HTTP/2 connections (h2c on every plain port, h2 over TLS) are outside `--max-connections` and `--connections-per-client`, and each holds 256 bodies at once: one connection took the server from 15 MB to 470-561 MB | `repros/Q-1730-http2-is-outside-the-connection-limits/` |
| Q-1731 | medium | TLS handshakes in progress are not counted: 2,000 silent TCP connections were all held for 10 s each under `--max-connections 4` (Q-672's descriptor exhaustion, back on the HTTPS port) | `repros/Q-1731-tls-handshakes-are-not-counted/` |
| Q-1732 | medium | HTTP/3 connections are outside every connection limit too (20 of 20 under a limit of 4), with 1,024 bodies per connection: one took the server to 181-566 MB | `repros/Q-1732-http3-is-outside-the-connection-limits/` |
| Q-1733 | low | No process-wide bound on request bodies held: 100 HTTP/1 uploads took 957-1,375 MB under `--max-memory 64MB` (per value, as documented), and one address may hold 512 × 10 MB | `repros/Q-1733-no-bound-on-bodies-in-flight/` |
| Q-1734 | low | `print` writes a visitor's text to stdout raw: a newline forges an access-log line (text and JSON), and an ESC sequence reaches the operator's terminal | `repros/Q-1734-print-forges-log-lines/` |
| Q-1735 | low | `set_cookie` takes Quillo's own cookie names: a link naming `__Host-quillo_session` signs the visitor out | `repros/Q-1735-set-cookie-takes-quillos-own-names/` |

Memory figures are ranges over the runs: the peak depends on how much the client gets sent within the 10 s sampled.

## Order of work

1. **Q-1730 and Q-1731 together.** Both are the HTTPS/h2 accept path never calling `place_for`, and both are fixed there.
2. **Q-1732**, the same fix on QUIC's `Incoming`, before the handshake.
3. **Q-1733, Q-1734, Q-1735**: small, independent hardening.

## The issues in detail

### Q-1730. HTTP/2 connections are outside `--max-connections` and `--connections-per-client`, and each carries 256 request bodies at once

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading `src/httpd.rs` and `src/h2srv.rs`, then a socket test and a memory test | 3 |

HTTP/1 connections take a place (`place_for`, [src/httpd.rs:2892](src/httpd.rs#L2892)) when `adopt` takes them in. That place holds them to `--max-connections` (all clients) and `--connections-per-client` (512 per address or IPv6 /64). HTTP/2 escapes both ways:

- **h2c on a plain port**, which is on by default. The connection is accepted as an HTTP/1 one, so it *is* held to the limits at that moment. Then, when the preface `PRI * HTTP/2.0` is seen ([src/httpd.rs:2040-2062](src/httpd.rs#L2040-L2062)), the loop frees the slot, subtracts the connection from `metrics::CONNECTIONS`, and drops the `Conn`, and its `Place` with it. The socket then lives on in `h2srv::spawn_plain`, counted nowhere. So h2c connections opened one after another are all let in, and an established one never takes a place from anyone; only one arriving while the server is already at the limit is refused.
- **h2 over TLS** (`--https`). `https_connections` ([src/h2srv.rs:634](src/h2srv.rs#L634)) serves an ALPN `h2` connection itself and never calls `place_for`. Only http/1.1 goes on to `hand.give_tls` → `adopt` and is counted.

**Each connection also carries many bodies.** `configured_h2_server` allows 256 concurrent streams ([src/h2srv.rs:315](src/h2srv.rs#L315)). Each stream reads its body whole, up to `--max-body`, before it waits for an instance ([src/h2srv.rs:1101-1140](src/h2srv.rs#L1101-L1140)), and capacity is released after every chunk, so the client can keep sending. One connection can therefore hold 256 × 10 MB = 2.5 GB, and with the limits gone there is no bound on connections. Over HTTP/1, one connection holds one body: the same 480 MiB needs 60 connections, which `--connections-per-client` counts (see Q-1733 for what it still allows).

**Repro:** `feedback/repros/Q-1730-http2-is-outside-the-connection-limits/`. The program:

```quillo
route GET / { "hello" }
route POST /up { "never reached: the bodies are not finished" }
```

`steps.sh` serves it with `--max-connections 4 --max-memory 64MB`, then:
1. opens 20 h2c connections one after another and holds them, then opens 20 HTTP/1.1 ones;
2. sends 60 bodies of 8 MiB on one h2c connection, never ending them, while sampling the server's memory;
3. serves it again with `--https` and opens 20 TLS connections with ALPN http/1.1, then 20 with ALPN h2.

The clients are standard-library Python (`h2.py` beside it, a raw HTTP/2 client with flow control). Loopback is exempt from `--connections-per-client`, so the repro uses `--max-connections`; the per-client side is the same missing `place_for`. Output on 0.8.24:

```
h2c: 20 of 20 connections answered or open
with those 20 h2c connections still open, h1: 4 of 20 connections answered or open
h2c one connection sent: 480 MiB on 60 streams (goaway: None)
server RSS at start: 14 MB, peak while one h2c connection sends: 470 MB (--max-memory 64MB)
log lines refusing a connection: 1
TLS http/1.1: 4 of 20 connections served
TLS h2: 20 of 20 connections served
```

So 24 connections were open under a limit of 4, and the one log line refusing a connection came from the HTTP/1 step. The memory peak was 470-561 MB over three runs; the first probe, with `h2load -n 100 -m 100` and 8 MB bodies, reached 539 MB.

| Impact | |
|---|---|
| **Functionality** | `--max-connections`, `--connections-per-client` and a provider policy's `run.max_connections` / `run.connections_per_client` (FEEDBACK82) do nothing for HTTP/2, which every browser uses over TLS and any client can use on a plain port |
| **User** | Visitors see no difference until the server runs out of memory or descriptors. Then every visitor's requests fail, and an operator who set the limits sees nothing about HTTP/2 in the log |
| **Requests** | A client that sends the h2 preface may open any number of connections, each with up to 256 streams whose bodies are buffered whole |
| **Security** | A single address can exhaust the process's memory (measured: 539 MB from one connection) or its file descriptors (each connection is one), which is the denial of service the limits exist to stop. A provider's policy ceiling is bypassed |

**Suggestion:**
- **h2c:** move the `Conn`'s `Place` into the task `spawn_plain` starts (pass it through `serve_h2_io`, dropped when the connection ends), and keep it counted in `metrics::CONNECTIONS` until then.
- **TLS:** take the place in `https_connections` right after `accept`, before the handshake (that also fixes Q-1731), and carry it into `serve_h2_io` or `give_tls`.
- **Bodies per connection:** cap the bytes buffered by one connection's streams at once, e.g. a per-connection budget of `4 × --max-body`. Past it, refuse new streams with REFUSED_STREAM, or stop releasing flow-control capacity until a body is handed on. Lowering `max_concurrent_streams` to 100-128 (nginx: 128) also helps.
- Keep the limits' log line ("a connection is closed as it comes") for h2 refusals too.

### Q-1731. TLS handshakes in progress are not counted against any limit, so a few thousand silent connections exhaust descriptors on the HTTPS port

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading `https_connections`, then a socket test | 1 |

`https_connections` ([src/h2srv.rs:656-687](src/h2srv.rs#L656-L687)) accepts every TCP connection and spawns a task that waits up to 10 s for the TLS handshake ([line 675](src/h2srv.rs#L675)). Nothing counts these connections, so `--max-connections` (which FEEDBACK51's Q-672 added to stop descriptor exhaustion "rather than `accept` failing for everyone once descriptors run out") does not apply until a handshake finishes and ALPN picks http/1.1:

**Repro:** `feedback/repros/Q-1731-tls-handshakes-are-not-counted/`. The program is `route GET / { "hello" }`. `steps.sh` serves it with `--https --no-http3 --max-connections 4` and a self-signed certificate, opens 2,000 TCP connections that never send a ClientHello, and after 3 s counts the server's established sockets on the port with `lsof`. Output on 0.8.24:

```
silent connections held by the server: 2000 of 2000 (--max-connections 4)
log lines refusing a connection: 0
```

With the usual soft limit of 1,024 descriptors (systemd's default), about 1,000 such connections every 10 s keep the HTTPS port refusing everyone. It costs the client one SYN/ACK each and no TLS work.

| Impact | |
|---|---|
| **Functionality** | `--max-connections` leaves out the HTTPS port's handshakes |
| **User** | While it lasts, new visitors cannot connect (an accept error), and the database and file opens that need a descriptor fail too |
| **Requests** | None from the attacker: TCP connections that send nothing |
| **Security** | A cheap denial of service against any `--https` server: Q-672's case, back on the native TLS port |

**Suggestion:** take a `place_for` place right after `listener.accept()`, before the handshake, and drop it if the handshake fails or times out (see Q-1730). A shorter handshake deadline (10 s → 5 s) also halves what a fixed rate holds.

### Q-1732. HTTP/3 connections are outside every connection limit, with 1,024 bodies per connection

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading `src/h3srv.rs`, then an HTTP/3 client built for it (curl 8.7.1 here has no HTTP/3) | 2 |

`serve_h3_endpoint` ([src/h3srv.rs:563-609](src/h3srv.rs#L563-L609)) accepts every `Incoming`, waits up to 10 s for its handshake, and serves it. It calls neither `place_for` nor `incoming.refuse()`, and the QUIC endpoint keeps quinn's defaults for how many connections it takes at once. The transport allows 1,024 concurrent bidirectional streams ([line 457](src/h3srv.rs#L457)), and `handle_h3_stream` reads each body whole up to `--max-body` before it waits for an instance ([lines 630-667](src/h3srv.rs#L630-L667)): up to 10 GB per connection. HTTP/3 is on by default with `--https` (`--no-http3` turns it off). All HTTP/3 I/O also runs on a runtime with one worker thread (`worker_threads(1)`, [line 476](src/h3srv.rs#L476)), so whatever slows that thread slows every HTTP/3 visitor.

**Repro:** `feedback/repros/Q-1732-http3-is-outside-the-connection-limits/`, with the same two-route program as Q-1730. `h3client/` is a 150-line Rust client on quinn 0.11.12, h3 0.0.8 and h3-quinn 0.0.10, with Quillo's `Cargo.lock`; `build.sh` builds it offline into `target/repro-h3client/`. `steps.sh` serves the program with `--https --max-connections 4 --max-memory 64MB`, opens 20 HTTP/3 connections (each a `GET /`, held), then sends 60 bodies of 8 MiB on one connection, never finished, while sampling the server's memory. Output on 0.8.24:

```
h3 connections served: 20 of 20
server RSS at start: 21 MB, peak while one HTTP/3 connection sends: 566 MB (--max-memory 64MB)
```

The peak was 181 MB on the first run and 566 MB on the second: QUIC's congestion control decides how much arrives within the 10 s sampled.

| Impact | |
|---|---|
| **Functionality** | As Q-1730: no connection limit applies to HTTP/3 |
| **User** | As Q-1730, for visitors on HTTP/3 (browsers move to it after the first `Alt-Svc`) |
| **Requests** | Any number of QUIC connections, each with 1,024 streams whose bodies are buffered whole |
| **Security** | Memory exhaustion from one address, as Q-1730 but four times the bodies per connection. QUIC's address validation (amplification limit) is quinn's; no `retry()` is asked for |

**Suggestion:**
- Hold each `Incoming` to `place_for` on its remote address before accepting it (`incoming.refuse()` past the limit), with the place living as long as the connection.
- Give HTTP/3 the same per-connection body budget as Q-1730, and lower `max_concurrent_bidi_streams` to the HTTP/2 figure.
- Consider `incoming.retry()` when many handshakes are pending.

### Q-1733. No process-wide bound on request bodies held: 100 HTTP/1 uploads took 957 MB under `--max-memory 64MB`

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | memory test | 1 |

`--max-memory` is documented as a per-value limit ("end a request that would make one value … bigger than this"), and it works as documented. What bounds memory across requests is then connections × `--max-body`: a body is buffered whole as it arrives, and kept until its request runs. With HTTP/1 and the defaults, one address may hold 512 connections × 10 MB = 5 GB, and `--max-connections` (derived from descriptors) multiplies that for many addresses.

**Repro:** `feedback/repros/Q-1733-no-bound-on-bodies-in-flight/`. The program:

```quillo
route POST /slowpost { sleep(8000); "ok" }
```

`steps.sh` serves it with `--max-memory 64MB` and sends 100 bodies of 8 MiB at once with curl, over 100 HTTP/1.1 connections (loopback is exempt from the per-client limit; 100 is under it anyway), while sampling the server's memory. Output on 0.8.24:

```
server RSS at start: 17 MB, peak while 100 uploads wait: 1375 MB (--max-memory 64MB)
```

The peak was 957-1,375 MB over three runs.

| Impact | |
|---|---|
| **Functionality** | No change to what programs do |
| **User** | An operator who sets `--max-memory 64MB` can still see the process take gigabytes from bodies in flight, and the docs say nothing about that |
| **Requests** | Large bodies from many connections are all buffered whole, each waiting for an instance |
| **Security** | A client with bandwidth can push the process into the kernel's OOM killer, within the per-client limit (5 GB per address by default) |

**Suggestion:** keep one atomic count of body bytes buffered across all connections, all three protocols, with a ceiling (by default a fraction of `--max-memory × instances`, or an option of its own). Past it, stop reading from connections with a body in progress (backpressure) rather than refusing them. At least, say in the `--max-memory` row and under Concurrency that request bodies in flight are outside it, and that connections × `--max-body` is what bounds them.

### Q-1734. `print` writes a visitor's text raw: a newline forges an access-log line, and an ESC sequence reaches the terminal

| Kind | Detected by | Attempts |
|---|---|---|
| silent | probe | 2 |

Quillo's own log lines escape what they show (`log_safe`, `log_url`), but `print` writes its values to stdout as they are. A program that logs a visitor's value in the most natural way lets the visitor write whole lines. `print` goes to stdout and the access log to stderr; under systemd (as on quillolang.org), Docker and most process managers both land in one journal, where the forged line looks like Quillo's.

**Repro:** `feedback/repros/Q-1734-print-forges-log-lines/`. The program:

```quillo
route GET /log ? { v: str } { print(v); "ok" }
```

`steps.sh` runs it twice, with stdout and stderr together as a journal has them: with the text log it asks `/log?v=a%0aGET%20/admin%20-%3E%20200%20(0.1ms)` and `/log?v=%1b%5b31mRED%1b%5b0m`, and with `--log json` it asks `/log` with a whole JSON access line as `v`. Output on 0.8.24 (`cat -v` shows the ESC bytes as `^[`):

```
--- text journal (control characters shown by cat -v) ---
quillo: 1 route listening on http://127.0.0.1:19713
a
GET /admin -> 200 (0.1ms)
GET /log?v=a%0aGET%20/admin%20-%3E%20200%20(0.1ms) -> 200 (0.5ms)
^[[31mRED^[[0m
GET /log?v=%1b%5b31mRED%1b%5b0m -> 200 (0.0ms)
--- JSON journal ---
quillo: 1 route listening on http://127.0.0.1:19813
{"time":"2026-01-01T00:00:00Z","method":"GET","path":"/admin","status":200}
{"time":"2026-12-06T01:20:08.359Z","method":"GET","path":"/log?v=%7B%22time%22…","status":200,"ms":0.19,"ip":"127.0.0.1","rid":"fd3221aa0661b377"}
---
forged text line: present
forged JSON line: present
raw ESC: present
```

| Impact | |
|---|---|
| **Functionality** | Text with control characters is printed differently (escaped) if fixed |
| **User** | An operator reading the log, or a tool parsing it, cannot tell a forged access line from a real one, and a terminal tailing the log can be recoloured, have its title set, or be cleared |
| **Requests** | No change |
| **Security** | Log forging (hiding or inventing requests in the audit trail) and terminal escape injection (CWE-117, CWE-150) |

**Suggestion:** when `print` runs in a server (a route, server fn, channel, job), write `\n`, `\r` and other C0/C1 controls (ESC above all) as `\n`, `\r`, `\x1b`, as `log_safe` does, and keep a value's own newlines only under `quillo run` of a script, where stdout is the program's output. Under `--log json`, also refuse to emit a printed line that parses as a JSON object (wrap it as `{"print": "..."}`).

### Q-1735. `set_cookie` takes Quillo's own cookie names, so a program's cookie can replace the session

| Kind | Detected by | Attempts |
|---|---|---|
| silent | probe | 1 |

`set_cookie` checks a name's characters (it refused `a=b;`), but not whether the name is one of Quillo's own.

**Repro:** `feedback/repros/Q-1735-set-cookie-takes-quillos-own-names/`. The program:

```quillo
route POST /in { set_session({ user: "bob" }); "signed in" }
route GET /who { `user: ${session().user ?? "none"}` }
route GET /c2 ? { n: str } { set_cookie(n, "1"); "ok" }
```

`steps.sh` signs in with `POST /in`, asks `/who`, follows `GET /c2?n=__Host-quillo_session` with the session cookie, then asks `/who` with the cookie that answer set. Output on 0.8.24:

```
before: user: bob
HTTP/1.1 200 OK
set-cookie: __Host-quillo_session=1; Path=/; HttpOnly; Secure; SameSite=Lax
after the link: user: none
refused: 0
```

The value is not signed, so the visitor is signed out, never signed in as anyone. A program that names cookies from input (`set_cookie("pref_" + k, v)` is safe, `set_cookie(k, v)` is not) therefore gives any link a way to sign out whoever follows it, and a program's own cookie of that name silently breaks sessions.

| Impact | |
|---|---|
| **Functionality** | A program could no longer write a cookie named as Quillo's |
| **User** | A visitor following a crafted GET link is signed out (logout CSRF); a developer who picks the name by accident sees sessions vanish with no error |
| **Requests** | No change |
| **Security** | Sign-out of a victim, and an easy footgun. No sign-in as another user (the session stays HMAC-signed) |

**Suggestion:** reserve Quillo's cookie names as `/_quillo/` is reserved. `set_cookie` refuses `__Host-quillo_*`, `__Secure-quillo_*` and `quillo_*` with an error that names `set_session`, and `quillo check` says so for a literal name.

## Seen again

None of the earlier security findings came up again here. Rechecked: FEEDBACK104's Q-1564 and Q-1565 are fixed in `unlock_qwep` (src/packages.rs:669-677). Q-1566, Q-1567 and Q-1569 were not rechecked.

## Checked and sound

| Door / case | Result |
|---|---|
| Path traversal, HTTP/1 and h2: `../`, `..%2f`, `%2e%2e/`, `..\`, deep `..%2f` to `/etc/passwd`, through `files()` and `file("pub/" + path)` | all 404 |
| `redirect` with `//evil.example` | 303 as written, and `quillo check` warns (open redirect; the program's choice) |
| `redirect` with `javascript:` or CR/LF | refused (500, reason in the log) |
| `respond` header values with CR/LF or LF | refused |
| `set_cookie` value with `;` or CR/LF | percent-encoded, no attribute injection |
| `set_cookie` name `a=b;` | refused |
| `respond(400, "<script>…")` | `text/plain` with `nosniff` |
| Errors (`10 / 0`, a failed `db.open`) | `internal error` only; detail in the log with the request id |
| Session cookie | `__Host-`, HttpOnly, Secure, SameSite=Lax, `cache-control: private`, `vary: Cookie`. Its payload is readable base64 JSON, documented (USERGUIDE line 5300) |
| HSTS under `--https` | not sent by default, documented as the program's (`site_headers`, USERGUIDE line 5570) |
| `/_quillo/health/queries` without the token | counts only; statements hidden; POST needs the token (16+ characters, compared in constant time) and the same origin |
| `/_quillo/metrics`, `/_quillo/describe`, `/_quillo/mcp` when off | 404 |
| `/_quillo/src/…` outside `--watch` | nothing stored, 404 |
| `x-request-id` from a client | taken only from trusted sources, at most 64 of `[A-Za-z0-9-_.:]` |
| HTTP/2 rapid reset (2,000 HEADERS+RST pairs) | GOAWAY ENHANCE_YOUR_CALM after stream 41; no reset stream ran its route |
| HTTP/2 header limits | 64 KB header list, 100 headers (431), `:authority` and `host` must agree, methods in capitals |
| HTTP/2 slow body | 30 s per chunk and at least 1 KB/s after 30 s, else 408 (same in HTTP/3) |
| HTTP/2 gzip bodies | the shared `decode_gzip_body` with its ratio limit (Q-1090) |
| 16 slow routes over h2 at once | no delay for other h1 or h2 requests (`sleep` yields) |
| HTTP/2 access log | lines buffered and flushed within about a second, as HTTP/1's |
| `page_head` | every value escaped on the server; `image` and `canonical` through `wholeAddress` in the browser |
| Inline channel messages (713cc28) | same session, tenant and mount choice as the batched path. Only cheap builtins, no loops, messages of at most 4 KB, so bounded without `--max-compute` |
| Outbound `http.*` redirects | policy and `quillo.confirmed` re-checked per hop; headers dropped across origins; http(s) only; one timeout for all hops |
| MCP over HTTP | Origin checked, one content type, caller before anything else, tool calls rate-limited |
| Unix sockets | umask 077 while binding, then the asked mode; the self socket in a 0700 folder with a random name |
| `quillo build --binary` unpack | `..`, root and prefix components refused; symlinks refused; `O_EXCL` files, 0700/0600 |

## Not covered

- **Long-polls and WebSockets carried over HTTP/2** (`Answer::Detach` → `spawn_blocking` relay): whether 256 `/_quillo/live` waits on one h2 connection each hold a blocking thread of the shared runtime. That needs a page's signed topics. Worth one test after Q-1730's fix.
- `quillo.confirmed` and provider-policy bypasses beyond reading (confirm.rs is 5,050 new lines; reviewed in FEEDBACK83 and the 0.8.24 rebuild).
- `own_tables.rs`'s definer functions on a real PostgreSQL/MySQL.
- Q-1566, Q-1567 and Q-1569 of FEEDBACK104.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| `session().user = "bob"` | habit from other frameworks | `quillo check`: a map does not change in place; `set_session({ user })` is the way | 1 check |
| `respond 200 "x" {…}` | read `respond` as a statement like `reply` | parse error; it is `respond(status, body, headers)` | 1 check |
| "HTTP/2 requests are not logged" | the line was missing right after the request | it is buffered and flushed within a second; dropped as a finding after a second test | 1 run |
| "bodies outside `--max-memory` on every protocol" | 957 MB under a 64 MB cap | `--max-memory` is per value by its own docs; reworded as Q-1733 (hardening) and kept the connection limits as the bug | 1 docs read |
| Q-1730's repro ran HTTP/1 first, then h2c | the order of the first probe | h2c got 5 of 20: the HTTP/1 sockets were still counted, and an h2c connection is held to the limit as it is accepted. The repro now runs h2c first on a clean server and holds those connections open while HTTP/1 is tried, and the issue explains the accept-time check | 1 run |
| Q-1735's "refused" counted any log line naming the cookie | a quick grep | the access log's `?n=__Host-quillo_session` matched; it now counts `error:` lines from `set_cookie` only | 1 run |
| Q-1732 was left PLAUSIBLE | no QUIC client on the machine | built one from the quinn/h3 crates already in Quillo's `Cargo.lock`, offline, rather than installing a Python package; confirmed | 1 build |
