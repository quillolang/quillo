# Feedback: Quillo is slow on Windows (a viewer's report on the first lesson)

| | |
|---|---|
| App | The first lesson's app ("Your First Web Page \| Learn to Code with Quillo #1"), from a YouTube comment of 2026-12-07: "I test your example app from Github. Unfortunately, it is very slow... Windows 11 with AMD ryzen 5, 48GB of RAM" |
| Quillo | 0.8.26 (`9f441d1`), 0.8.6, and a debug build of 0.8.26 (`cargo build`, as `cargo run` makes) |
| Model | Claude (Opus 5.5, `claude-opus-5-5`), one session, no subagents |
| Tested with | GitHub's `windows-latest` and `ubuntu-latest` runners (branch `windows-measure`, run 47937974740): Python sockets, curl, a fresh headless Chrome per load through DevTools; the lesson's page under `quillo run` and `quillo run --watch` |

Numbers Q-1770 to Q-1789 are this report's; it uses Q-1770 and Q-1771. Both are fixed on branch `feedback112`, tested by `tests/feedback112.rs`, which CI runs on Windows too.

## What was measured

| | Windows 0.8.26 | Windows 0.8.6 | Windows debug | Linux 0.8.26 |
|---|---|---|---|---|
| Second request on one connection, no answer in 5 s | 19 of 40 (17 `--watch`) | 19 of 40 | 13 of 40 | 0 of 40 |
| A new connection to 127.0.0.1 | 0.6 ms | 0.5 ms | 0.4 ms | 0.24 ms |
| A new connection to `localhost` (Python) | 2,025 ms | 2,025 ms | 2,015 ms | 0.34 ms |
| `curl localhost` | 203 ms | 203 ms | 208 ms | 0.19 ms |
| Fresh Chrome, first byte | ~1,060 ms | 2-15 s | ~790 ms | 8-110 ms |
| Save to page (`--watch`) | 94 ms | 73 ms | 85 ms | 32 ms |

`cargo build` (debug) took 183 s; the debug build serves about as fast as the release one, so building from source is not the cause. Chrome's first second on Windows was not compared with another server, so how much of it is Quillo is open (to measure with a plain Python server as the control).

## Q-1770: Windows: a kept-alive connection's next request was never read (HIGH)

| | |
|---|---|
| Functionality | On Windows, about every other request on a kept-alive HTTP/1.1 connection got no answer |
| User | Pages stall on their stylesheets and scripts and on the next click; the app looks very slow or stuck |
| Requests | Every browser request after the first on a connection |
| Security | None |

mio, under the server, watches a Windows socket again only once a read on it returns `WouldBlock` ("Once a readiness event is received, the corresponding operation must be performed repeatedly until it returns WouldBlock. Unless this is done, there is no guarantee that another readiness event will be delivered"; mio 1.2.5 `src/sys/windows`). The HTTP/1 read loop in `src/httpd.rs` stopped at a short read (`n < chunk.len()`), so the socket was never watched again, and the next request on it was never seen. Linux (epoll, edge-triggered) and macOS (kqueue, `EV_CLEAR`) say so when new bytes arrive anyway. TLS was not affected: its loop reads until `WouldBlock`. Windows CI only ran `doctor.ps1`, one request a connection.

**Fixed:** on Windows the loop reads until the socket is empty (one more read a request, there only). The other stops (input at its cap, a body waiting for `--max-bodies`) are taken up again without an event already (`Loop::finish`'s `more`, `Loop::sweep`). Linux and macOS compile to the same code as before: cycles a request, old and new alternated 6 times, `/text` 30,213 and 30,164, `/fortunes` 29,392 and 29,346.

## Q-1771: `localhost` waits 2 s on Windows for [::1] to be refused (MEDIUM)

| | |
|---|---|
| Functionality | The server listened on 127.0.0.1 only; Windows tries `localhost` as `::1` first |
| User | Each connection to `http://localhost:8080` (which `scripts/doctor.ps1` says to open) began 2 s late in clients that try addresses in turn, 200 ms in curl |
| Requests | Every new connection to `localhost` |
| Security | None: [::1] is this machine alone, as 127.0.0.1 is |

**Fixed:** a server on 127.0.0.1 takes [::1] at the same port too, over HTTP (`httpd::loopback_twin`, `twin_connections`) and HTTPS (`server::https_listener_with_self`), as the WebTransport listener already did. Its connections go to the same loops, held to the same limits; a stop closes it with the rest. A proxy that `--trust-proxy 127.0.0.1` names is trusted over [::1] too (`httpd::trusted`; found in review: nginx, given `localhost`, tries both addresses, and half its visitors would have been taken for [::1], their `X-Forwarded-For` unread); a named [::1] is still itself, and no other address moves. With `--port 0` on 127.0.0.1 the port taken is one [::1] has room at too (`server::bind_tcp`; found by CI on Linux, where the system's choice was held over [::1] by an outgoing connection to `localhost`, and the server was on 127.0.0.1 alone). On any other `--host` nothing is added; where [::1] at that port is another program's, or there is no IPv6, the server serves on 127.0.0.1 alone, as before.

**Found later (2026-12-12, branch `feedback112-ready`):** with a port asked for (`--port 8080`), [::1] was bound only as the loops started, after the line that says the server is listening, so a connection to [::1] made on reading that line was refused; `--port 0` had kept [::1] from the moment the port was chosen. Seen in CI (run 48895290412, `a_stop_lets_go_of_ipv6_too`: `connect to [::1]:44913: Connection refused`) and once in 300 runs of `tests/feedback112.rs` on Linux, where both of the server's listeners were there a moment later. **Fixed:** `server::bind_tcp` keeps [::1]'s listener for a port asked for on 127.0.0.1 too, so a connection made early waits for the server.

| | |
|---|---|
| Functionality | A script that connects to `localhost` on the "listening" line could be refused on [::1] for a moment after start |
| User | Clients that try both addresses (curl, browsers) went on to 127.0.0.1; one that tries [::1] alone failed |
| Requests | The first connections after a start, with a port asked for |
| Security | No change |

Two races of the tests themselves were found in the same runs and fixed in `tests/feedback112.rs`: a port let go is still held for a moment by another test's starting server (its copy of this process's descriptors, from fork to exec), and a port between a stop and the next start can be given to another test.

## Tests

`tests/feedback112.rs`, self-contained so that it runs on Windows (`ci.yml`'s `doctor-windows`):
- Q-1770: 60 requests on one connection; a request in five pieces with pauses, two in one write, one more; bodies of 16 KiB, 16 KiB + 1, 300 KiB and 3 MiB, then a page, then one after 1.5 s that must be answered by its own bytes, not the sweep; 8 kept-alive clients in 10 rounds.
- Q-1771: a proxy named as 127.0.0.1 and arriving over [::1] names its visitor in `request.ip`, and nothing else on [::1] does (without `--trust-proxy`, or with another proxy named); the trust rule's edges as a unit test (`httpd::tests::loopback_six_is_the_named_loopback_proxy`).
- Q-1771: [::1] served (20 kept alive, 20 at once, alone and with `--instances 2`); [::1] taken by another program; `--host 0.0.0.0` gets no [::1]; HTTPS over [::1] by curl; a stop lets go of [::1] and the next server takes it.

On macOS all 11 pass (the 11th: 50 ports from `bind_tcp` with 50 connections over [::1] open, each free on [::1]); without the fix the three [::1] ones fail. The files that cover the changed code pass: 24 without Chrome (574 tests), 5 with it one test at a time (198), the library's 226. The Q-1770 ones pass on macOS either way: only Windows shows it.
