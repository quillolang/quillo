# FEEDBACK93: the network protocols, checked from the user guide alone

Date: 2026-11-29
Binary: `quillo 0.8.15 (713cc28, 2026-11-29)`, `target/release/quillo`, macOS (Darwin 25.6, arm64).
`main` is one commit later (`1f1eb17`); it was not rebuilt for this report.
Later the same day F93-1, 2, 3, 4, 9 and 10 were sent again to 0.8.16 (`ef8ebd5`) and all
still reproduce; the table is at the end of FEEDBACK96.

## How this was done

The only reference was `USERGUIDE.md`. No source file, test, example or earlier report was
opened. Every program below was written from the guide's text and examples, run against the
binary, and probed from outside with `curl 8.23` (HTTP/1.0, 1.1, 2, 3), `nc`, and small
Python scripts that write raw HTTP/1.x bytes, raw HTTP/2 frames, UDP packets and FastCGI
records.

Two servers ran the same program: one plain (`--port 18411`), one with
`--https --tls-cert cert.pem --tls-key key.pem` (`--port 18443`). A second program with
`udp.listen` and `channel.on` ran the same two ways. A third process ran `quillo fcgi`, a
fourth `--listen unix:`.

Findings are numbered `F93-n`. They carry no `Q-` number: finding the next free one would
have meant reading the other reports.

Each finding gives the four impacts: functionality, user (the visitor), requests (speed and
load), security.

## Summary

| # | Severity | Protocol | Finding |
|---|---|---|---|
| F93-1 | HIGH | HTTPS, HTTP/1.1 | An answer over 64 KiB is cut at 65,536 bytes and the connection hangs |
| F93-2 | HIGH | `--https` + channels | `POST /_quillo/wt-ticket` panics, every time: no channel can be joined |
| F93-3 | HIGH | HTTP/2, HTTP/3 | Cookies sent as several `cookie` fields: only the last is read |
| F93-4 | MEDIUM | HTTP/2, HTTP/3 | A stream that fails midway ends as if it were complete |
| F93-5 | MEDIUM | HTTP/2 | None of HTTP/1.1's time limits hold on an HTTP/2 connection |
| F93-6 | MEDIUM | HTTP client, HTTP/3 | `{ http: "3" }` to `https://localhost` times out; the guide's example fails |
| F93-7 | MEDIUM | `--https` | A program with a channel gets no HTTP/3 unless a second UDP port is named |
| F93-8 | MEDIUM | HTTP/2 | A `host` field that differs from `:authority` is accepted, and wins |
| F93-9 | MEDIUM | HTTP/2, HTTP/3 | The limit of 100 headers is not applied |
| F93-10 | LOW | HTTP/2, HTTP/3 | No `date` header |
| F93-11 | LOW | HTTP/1.1 | A program's `connection`, `keep-alive` and `upgrade` headers are sent |
| F93-12 | LOW | HTTP/2, HTTP/3 | Trailers are sent after a 204 |
| F93-13 | LOW | all | Statuses that differ from the guide's table |
| F93-14 | LOW | FastCGI | `request.protocol` is always `HTTP/1.0`; three smaller differences |
| F93-15 | LOW | HTTPS | Plain HTTP on the HTTPS port gets no answer; no HSTS, no redirect |
| F93-16 | LOW | UDP | `udp.send` to port 0 or 70000 is a runtime error the guide does not list |
| F93-17 | LOW | HTTP client | Error texts that are a library's own words |
| F93-18 | LOW | trailers | Which trailer names are refused is not in the guide |
| F93-19 | LOW | HTTP/2 | 20,000 PINGs in one write are all answered |

What held is listed at the end, and what was not tested.

---

## F93-1 (HIGH): HTTPS with HTTP/1.1 cuts an answer at 64 KiB

A route's text and a `file()` are both cut when the client speaks HTTP/1.1 over `--https`.
The head and the body together stop at exactly 65,536 bytes; the rest never comes and the
connection stays open until the client gives up.

```quillo
route GET /size/:n(int) = repeat("x", n)
route GET /f = file("c1m.txt")          // 1,000,000 bytes
```

```sh
curl --http1.1 --cacert ca.pem -m 6 -o /dev/null -w '%{size_download} rc=%{exitcode}\n' https://localhost:18443/size/65200
# 65200 rc=0
curl --http1.1 --cacert ca.pem -m 6 -o /dev/null -w '%{size_download} rc=%{exitcode}\n' https://localhost:18443/size/65300
# 65280 rc=28      (timed out; 256 bytes of head + 65,280 of body = 65,536)
curl --http1.1 --cacert ca.pem -m 25 -o /dev/null -w '%{size_download} rc=%{exitcode}\n' https://localhost:18443/f
# 65143 rc=28      of 1,000,000
```

The same from Homebrew's curl (OpenSSL), the system's curl (LibreSSL), TLS 1.2 and 1.3, and
Python's `ssl` (which, sending `Connection: close`, got 65,536 bytes and then the end of the
connection: a silently short body). The log says `GET /big -> 200 (0.1ms)` each time.

Not affected: the same routes over plain HTTP/1.1, h2c, HTTP/2 over TLS and HTTP/3 (all
300,000 and 1,000,000 bytes); `stream(...)` over HTTPS HTTP/1.1 (2,000,000 bytes in 200
sends arrived); a 1 MB upload over HTTPS HTTP/1.1.

| Impact | |
|---|---|
| Functionality | Any page, bundle, image or download over 64 KiB fails for an HTTP/1.1 client of an `--https` server |
| User | A page that never finishes loading; or, with `Connection: close`, a cut file with a 200 |
| Requests | Each such request holds its connection until the client's own timeout |
| Security | None directly; a cut answer with a 200 status can be cached by a client that does not check the length |

Who speaks HTTP/1.1 over TLS: any client that does not offer `h2` in ALPN (many API
clients and monitors, older proxies, `curl --http1.1`).

Recommendation: fix before `--https` is used without a proxy in front; add a test that
downloads 64 KiB + 1, 1 MB and a file over HTTPS HTTP/1.1 and compares bytes.

## F93-2 (HIGH): under `--https`, the channel ticket panics

A program with one `channel.on`, started with `--https`:

```sh
quillo run main.qwe --port 18543 --https --tls-cert cert.pem --tls-key key.pem
curl -X POST --cacert ca.pem -i https://localhost:18543/_quillo/wt-ticket
# HTTP/2 500
# internal error
```

```
thread 'quillo-pg' panicked at .../tokio-1.53.3/src/runtime/scheduler/multi_thread/mod.rs:91:9:
Cannot start a runtime from within a runtime. This happens because a function (like `block_on`)
attempted to block the current thread while the thread is being used to drive asynchronous tasks.
quillo: internal error (a bug in Quillo) while handling POST /_quillo/wt-ticket
```

It happens on every call, not only the first. The server stays up and other routes answer.
The same program on a plain port answers 200 with `{ ticket, port, hash }` and logs
`WebTransport on UDP port 18511`.

| Started with | Ticket | HTTP/3 |
|---|---|---|
| `--https` | 500, panic | skipped (see F93-7) |
| `--https --no-wt` | 200 | yes |
| `--https --wt-port 18544` | 500, panic | yes |
| `--https --h3-port 18545` | 500, panic | yes, on 18545 |
| `--https --http3` | 500, panic | skipped |
| `--https --no-http3` | 500, panic | no |

On the plain server a WebSocket to `/_quillo/wt` without a ticket is `403 no ticket, or an
old one`. So under `--https` a page has neither way in: channels (and, by the guide, media,
which travels on the same connection) work only with `--no-wt`. This was seen from outside;
no browser was run.

| Impact | |
|---|---|
| Functionality | Channels and media do not work on an `--https` server unless `--no-wt` is given |
| User | A chat, a game, a live video that never connects; nothing on the page says why |
| Requests | A panic and a 500 for every page that asks, again at each retry (0.5 s up to 15 s) |
| Security | None found; the panic is caught and the process goes on |

Recommendation: fix, and add a test that takes a ticket under `--https` with each row of the
table above.

## F93-3 (HIGH): HTTP/2 and HTTP/3 read only the last `cookie` field

```quillo
route GET /req = { cookies: request.cookies, cookie: request.headers.cookie }
```

```sh
curl --http2 --cacert ca.pem -H 'cookie: a=1' -H 'cookie: b=2' https://localhost:18443/req
# {"cookies":{"b":"2"},"cookie":"b=2"}        the same over h2c and HTTP/3
```

The guide says of a request: "only the last `Cookie` header is read". That is right for
HTTP/1.1, where a client sends one. HTTP/2 and HTTP/3 allow a client to send each cookie
as a field of its own, so that header compression works on each (RFC 9113, 8.2.3; RFC 9114,
4.2.1), and say the server must join them with `; ` before use. Browsers are known to
send them split; none was run here. A single field with 20 cookies is read in full on every protocol.

| Impact | |
|---|---|
| Functionality | `request.cookies`, `cookie(name)` and the session lose every cookie but the last when a client splits them |
| User | Signed out, or a lost locale or cart, on HTTP/2 or HTTP/3, and only when they have more than one cookie |
| Requests | None |
| Security | A session that is not seen is a visitor treated as someone not signed in; with two cookies of the same name on different paths, which one wins differs from HTTP/1.1 |

Not checked here: which cookie a browser sends last. If the session's is not last, the
visitor is signed out on HTTP/2 and signed in on HTTP/1.1.

Recommendation: join `cookie` fields with `; ` for HTTP/2 and HTTP/3 before anything reads
them; test with two and with twenty fields. A browser test on `--https` would show whether
this is already what visitors meet.

## F93-4 (MEDIUM): a stream that fails midway ends cleanly on HTTP/2 and HTTP/3

The guide: "An error in the function after the answer began cuts the connection, so the
client knows the answer is incomplete."

```quillo
route GET /err-stream = stream((send) => {
    send("one\n"); sleep(100)
    send(str(1 / len(request.query)))     // division by zero at run time
    send("two\n")
})
```

| Protocol | What the client sees |
|---|---|
| HTTP/1.1 | `one`, then curl's exit 18 (the transfer closed with data outstanding) |
| h2c, HTTP/2, HTTP/3 | `one`, then a normal end of stream; curl exits 0 |

Quillo's own client agrees: `http.get(url, {}, { http: "2" })` gives `{ status: 200, body:
"one\n" }` with no error, while over HTTP/1.1 it gives an error value.

| Impact | |
|---|---|
| Functionality | A cut export, a half reply from a model, an event stream that died: all look complete |
| User | A CSV with rows missing and nothing to say so |
| Requests | None |
| Security | None directly |

Recommendation: reset the stream (`RST_STREAM` with `INTERNAL_ERROR`; in HTTP/3,
`H3_INTERNAL_ERROR`) instead of ending it.

## F93-5 (MEDIUM): HTTP/2 connections are not held to HTTP/1.1's time limits

The guide's limits: a request head not whole after 30 s and a body of which nothing came for
30 s are answered 408; a keep-alive connection closes 60 s after its last answer; a client
that stops reading is let go after 30 s. Measured on the same servers, one connection each,
with a 100 s limit in the probe:

| Connection | Result |
|---|---|
| TCP to the HTTPS port, nothing sent | closed after 10 s |
| A partial TLS hello | closed after 10 s |
| HTTP/1.1, half a head (plain and TLS) | 408 after 30 s |
| Half an HTTP/2 preface | 408 after 30 s |
| HTTP/1.1, idle after an answer | closed after 61 s |
| TLS handshake done, nothing sent | closed after 61 s |
| HTTP/2 preface and SETTINGS, then nothing (h2c) | **still open after 100 s** |
| HTTP/2 over TLS, the same | **still open after 100 s** |
| HTTP/2 `HEADERS` without `END_HEADERS` | **still open after 100 s** |
| HTTP/2 `POST` whose body never comes | **still open after 100 s** |
| HTTP/2, idle after one answered request | **still open after 100 s** |
| HTTP/2 `GET` of 5 MB with a 100-byte window never raised | **still open after 100 s** |

A second run with a 420 s limit on three of them (preface only, a `POST` whose body never
comes, the reader that stopped; all h2c) found each still open after 420 s. No upper limit
was found.

| Impact | |
|---|---|
| Functionality | The guide's limits ("the socket is limited") are true of HTTP/1.x only |
| User | None |
| Requests | A client holds connections, and up to 256 open streams on each, for as long as it likes, at no cost to itself |
| Security | The slow-request defence that HTTP/1.1 has is absent on HTTP/2, on the plain port too (h2c needs no TLS) |

Recommendation: the same limits per stream (head, body, a reader that stopped) and an idle
limit per connection, ended with `GOAWAY`. HTTP/3 was not measured for this; it should be.

## F93-6 (MEDIUM): the client's `{ http: "3" }` to `https://localhost` times out

The guide's example:

```quillo
let h3 = http.get("https://localhost:8443/digest", {}, { http: "3", ca: ca_file })
```

Against a server started as the guide says (`--https`, default host):

| Call | Result |
|---|---|
| `https://localhost:18443/proto`, `http: "2"` | 200, `HTTP/2.0` |
| `https://localhost:18443/proto`, `http: "3"` | error value `http: timed out` |
| `https://localhost:18443/proto`, `http: "3"`, `timeout: 5` | `...: took more than 5 s (its timeout)` |
| `https://127.0.0.1:18443/proto`, `http: "3"` | 200, `HTTP/3.0` |
| `curl --http3-only https://localhost:18443/proto` | 200, `HTTP/3.0` |
| `curl -6 --http3-only https://localhost:18443/proto` | cannot connect |

The server's HTTP/3 listens on `127.0.0.1` only (`lsof`: `UDP 127.0.0.1:18443`), `localhost`
gives `::1` first, and the client tries no second address over QUIC, as it does over TCP
and as curl does. The guide says WebTransport on 127.0.0.1 "listens on `[::1]` too", for
this very reason; HTTP/3 does not.

| Impact | |
|---|---|
| Functionality | The guide's own HTTP/3 examples fail; any host with both address kinds whose HTTP/3 answers on one |
| User | A page that waits the whole timeout (10 s to connect, 60 s in all, unless given) |
| Requests | A held request for that long |
| Security | None |

Also: the error is `http: timed out`, with no URL and no time, unlike the other client
errors; and `"h3"` is taken as `"3"`, but the option's error text names only `"auto"`,
`"1"`, `"2"`, `"h2c"` or `"3"`.

Recommendation: try each address in turn over QUIC within the connect time; listen on
`[::1]` too when the host is 127.0.0.1, as WebTransport does; give the error its URL.

## F93-7 (MEDIUM): with a channel in the program, `--https` serves no HTTP/3

```
quillo: 4 routes listening on https://127.0.0.1:18543
quillo: HTTP/3 skipped on UDP port 18543 (shared with WebTransport; pass --h3-port N or --wt-port N to run both)
```

The guide says so in one clause ("unless ... WebTransport uses that UDP port"), but the
options table says `--https` serves "HTTP/3 over QUIC with `Alt-Svc`", and the line above is
the only sign. No `Alt-Svc` is sent then, which is right. The UDP port is not even opened
until a page asks for a ticket, and under `--https` that panics (F93-2), so such a server
has neither.

| Impact | |
|---|---|
| Functionality | Adding one `channel.on` to a program turns its HTTP/3 off |
| User | None seen: browsers stay on HTTP/2 |
| Requests | HTTP/3's gains are lost without anyone having chosen that |
| Security | None |

To discuss: WebTransport is HTTP/3. One QUIC listener could serve both on one port.
Short of that, HTTP/3 could keep the HTTP port and WebTransport take the next free one,
since pages learn WebTransport's port from the ticket and browsers learn HTTP/3's only from
`Alt-Svc`, which must match what a firewall opens.

Question: should the two share one listener, or should the default be two ports?

## F93-8 (MEDIUM): HTTP/2 accepts a `host` that differs from `:authority`

Raw frames to the plain port, read back by `route GET /req = { host: request.host, ... }`:

| Sent | `request.host` |
|---|---|
| `:authority: a.example` | `a.example` |
| `:authority: a.example`, `host: b.example` | `b.example` |
| `host: h.example` only | `h.example` |
| neither | `""`, answered 200 |

HTTP/1.1 refuses two `Host` headers and a request without one, both with 400. RFC 9113
(8.3.1) has a server ignore `host` when `:authority` is there, or treat a mismatch as
malformed.

| Impact | |
|---|---|
| Functionality | `request.host`, a pattern on `headers.host`, and `tenant_from` see `host` |
| User | None |
| Requests | None |
| Security | A proxy that routes or allows by `:authority` and passes HTTP/2 through lets a client pick another tenant or host for the program |

Recommendation: answer 400 for a mismatch and for neither, as HTTP/1.1 does. HTTP/3 could
not be probed with raw frames here and needs the same check.

## F93-9 (MEDIUM): more than 100 headers pass on HTTP/2 and HTTP/3

The guide: 431 for "a request head over 64 KiB, or more than 100 headers".

| 120 small headers | Result |
|---|---|
| HTTP/1.1 | 431 |
| h2c (raw frames) | 200, all 120 in `request.headers` |
| HTTP/2 over TLS, HTTP/3 (curl) | 200 |

The size limit does hold: `SETTINGS_MAX_HEADER_LIST_SIZE` is 65,536, a 70 KB header ends
the HTTP/2 connection and gets 431 on HTTP/3.

| Impact | |
|---|---|
| Functionality | One documented limit is per protocol |
| User | None |
| Requests | Up to 64 KiB of one-byte headers is some thousands of map entries a request |
| Security | Small; the size limit bounds it |

Recommendation: 431 on every protocol, or say in the guide that the count is HTTP/1.x's.

---

## Low

**F93-10: no `date` on HTTP/2 and HTTP/3.** HTTP/1.1 answers carry `date:`; the same route
over h2c, HTTP/2 and HTTP/3 does not (the long-poll answer of `/_quillo/live` over HTTP/2
does). Caches work out an answer's age from it. Impacts: functionality, a shared cache
falls back to its own clock; user, requests, security: none.

**F93-11: a program's connection headers go out on HTTP/1.1.** The guide: "`content-length`,
`transfer-encoding`, `connection` and `date` are the server's, whatever is given."

```quillo
route GET /hdr  = respond(200, "ok", { "connection": "close" })
route GET /hdr2 = respond(200, "ok", { "connection": "banana", "keep-alive": "timeout=1", "upgrade": "foo" })
```

`/hdr` sends `connection: close` and the connection does close (a second pipelined request
gets no answer). `/hdr2` drops `connection: banana` but sends `keep-alive: timeout=1` and
`upgrade: foo` in a 200. HTTP/2 and HTTP/3 drop all of them. Impacts: functionality, the
guide and the server differ; user, none; requests, a route can end keep-alive; security,
none found (control characters are refused).

**F93-12: trailers after a 204.** `respond(204, "", { trailers: { "x-t": "1" } })` sends a
trailer block on HTTP/2 and HTTP/3; and a 204 carries `content-type: text/plain`. Harmless
to curl. `stream` refuses a status with no body; `respond` could drop the trailers.

**F93-13: statuses that differ from the guide's table.**

| Request | Guide | Got |
|---|---|---|
| `Transfer-Encoding: gzip` (HTTP/1.1) | 501 | 400 `transfer-encoding does not end with chunked` (`chunked, chunked` is 501) |
| A 70 KB URL over HTTP/3 | 414 | 431 |
| A 70 KB URL or header over HTTP/2 | 414 / 431 | the connection ends, no status |
| `get` in lower case over HTTP/2 or 3 | 501 `(methods are written in capitals)` | 501 `unknown method`, without the hint |

**F93-14: FastCGI.**

- `request.protocol` is `"HTTP/1.0"` whatever `SERVER_PROTOCOL` says (`HTTP/1.1`,
  `HTTP/2.0`, `HTTP/3.0`). The guide lists four values and no FastCGI exception.
- `REQUEST_METHOD=get` is served; HTTP/1.1 answers 501.
- `CONTENT_LENGTH=10` with 2 bytes of `STDIN` is served with the 2 bytes; HTTP/1.1 would
  wait and answer 408, HTTP/2 resets the stream.
- A `GET` has `content-length: "0"` in `request.headers`; on the other protocols it has none.

Impacts: functionality, a program that branches on the protocol is wrong behind FastCGI;
the rest none, as the web server in front is the only client.

**F93-15: the HTTPS port and plain HTTP.** `GET / HTTP/1.1` in the clear to the `--https`
port gets a TLS alert and a close (curl: exit 1), where other servers answer 400 with a
line saying the port speaks HTTPS. `--https` sends no `strict-transport-security`, and
nothing listens for `http://` to redirect it. The guide is silent on both. Impacts: user, a
visitor who types `http://host:port` sees a broken page; security, without HSTS the first
visit can be downgraded; functionality, requests: none.

**F93-16: `udp.send` to port 0 or 70000** is a runtime error (the route answers 500). The
guide lists the runtime errors (over 65,507 bytes, `null` data, a `from` port not listened
on) and the error values (no address, the system refuses); a port out of range is in
neither. A host with no address and a send to `255.255.255.255` are error values, as said.

**F93-17: the client's error texts.**

| Case | Text |
|---|---|
| A CA certificate presented as the server's own | `invalid peer certificate: Other(OtherError(CaUsedAsEndEntity))` |
| The same over `http: "2"` | `http: invalid peer certificate: ...`, with no URL |
| A stream cut midway, HTTP/1.1 | `http: Error while decoding chunks` |
| HTTP/3 that cannot connect | `http: timed out` |

The first is a Rust value printed as it is. `curl --cacert` takes that same certificate
(one self-signed file made by `openssl req -x509`, the most common local set-up), so the
text should say what to do: the server's certificate must not be a CA.

**F93-18: trailer names.** `respond(200, "ok", { trailers: { "content-length": "5" } })` is a
500 with `` `respond` trailer `content-length` cannot be sent as a trailer `` in the log, on
every protocol, HTTP/1.1 too (where trailers are otherwise ignored). The guide does not say
which names are refused. HTTP/1.1 ignores trailers even when the client sends
`TE: trailers`, as the guide says; a chunked answer could carry them.

**F93-19: PING.** 20,000 `PING` frames in one write get 20,000 acks. The same test with
5,000 `HEADERS` + `RST_STREAM` is ended with `GOAWAY too_many_resets`, and 20,000
`CONTINUATION` frames with `GOAWAY too_many_continuations`.

---

## What held

- **Versions.** `request.protocol` and `request.scheme` are right on HTTP/1.0, HTTP/1.1,
  h2c (prior knowledge), HTTP/2 over TLS (ALPN) and HTTP/3. `Upgrade: h2c` is ignored and
  answered as HTTP/1.1. TLS 1.1 is refused. `Alt-Svc` names the HTTP/3 port, `--h3-port`'s
  when given, and is absent when HTTP/3 is off.
- **Trailers.** `respond`, `stream`, `events`, in `options` and in `send`, all arrive on
  h2c, HTTP/2 and HTTP/3, and none on HTTP/1.1, as the guide says. Quillo's client reads
  them (`http: "2"`, `"h2c"`), and gives `{}` on HTTP/1.1.
- **HTTP/1.x refusals.** Two `Host`s, no `Host`, `FROB`, `get`, a bad `Expect`,
  `100-continue`, `Content-Length` with `Transfer-Encoding`, two differing lengths, `+1`, a
  bad chunk size, a space before a colon, a folded header, `HTTP/2.0`, `HTTP/1.2` and
  HTTP/0.9 request lines, `OPTIONS *`, `HEAD`'s length, absolute form, pipelining, 414, 431
  (size and count), the WebSocket handshake's 400, 426 and 101, also over TLS.
- **HTTP/2 framing.** A line break or NUL in a value, in `:path` or in `:method`, an
  upper-case name, `connection`, `transfer-encoding`, `te: gzip`, a missing `:scheme`, a
  second `:path`, a pseudo-header after a regular one, an unknown pseudo-header, a
  `content-length` that disagrees with `DATA` either way, an even stream id, stream 0,
  `DATA` on an idle stream, a bad HPACK index and an oversized frame are all refused
  (`RST_STREAM` or `GOAWAY`). `:scheme: https` on the plain port leaves `request.scheme` at
  `http`. Stream 257 and on are refused while 256 are open.
- **The same on every protocol.** 413 for 11 MB and for a gzip body past 100 times its
  size, 415, the cross-site form post's 403 (by `Sec-Fetch-Site` and by `Origin`), 400 for a
  pattern miss, 405 with `Allow`, `OPTIONS`' 204, redirects, a 1 MB upload, streams as they
  are sent. `X-Forwarded-Proto` and `X-Forwarded-For` from an unnamed address change
  nothing.
- **UDP.** Text, an empty packet (`text` is `""`), bytes that are not UTF-8 (`text` is
  `null`), replies as text, bytes and JSON, an empty reply, 60,000 bytes; 65,508 bytes is
  an error in the log and the next packet goes on; IPv4 only unless `host` says otherwise.
- **FastCGI.** Paths, headers, bodies, `HTTPS=on`, the visitor's `X-Forwarded-Proto`
  dropped, a 300 KB answer, a header with a line break dropped, `FCGI_GET_VALUES`, an
  unknown record type, an unknown role, an abort, a second request on a connection refused
  (`CANT_MPX_CONN`).
- **Unix socket.** HTTP/1.1 and h2c answer; mode 0600; `--https` with it is refused at
  start with a clear line.
- **Options.** `--https` without a certificate, a certificate without its key, `--http3`
  without `--https` (plain TCP and HTTP/3 beside it) each say what they do.
- **Client.** `"auto"`, `"1"`, `"2"`, `"h2c"`, `"3"` each use what they name; `"3"` on
  `http://` and `"h2c"` on `https://` are clear errors; `public_only` holds on each;
  redirects and streams work over h2c and HTTP/2.

## Status (0.8.17 / 0.8.18)

Assigned `Q-1430`–`Q-1439` in `feedback/INDEX.md`. All code and doc findings (`F93-1`–`F93-18`, except optional HTTP-to-HTTPS redirect listener / default HSTS in `F93-15` and `PING` rate-limit note `F93-19`) resolved and verified in `tests/feedback93_95.rs` (`F93-4` HTTP/3 `stop_stream(H3_INTERNAL_ERROR)` completed in `0.8.18`).

## Not tested

- Browsers: no page was opened, so WebTransport sessions, channel messages, media and the
  browser's own cookie splitting (F93-3) were not seen first-hand.
- HTTP/3 with malformed frames, 0-RTT, connection migration, and HTTP/3's time limits.
- gRPC (the guide's example needs a gRPC server), mutual TLS (`cert`, `key`,
  `--client-cert-header`), `HTTPS_PROXY`, certificate renewal while running.
- `--watch`'s own certificate, `--instances`, `--split`, limer in front.
- Linux: everything ran on macOS.
