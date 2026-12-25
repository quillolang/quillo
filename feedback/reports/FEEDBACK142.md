# Feedback from CI: an HTTP/3 call lost the answer it was sent

| | |
|---|---|
| App | None: one test of the release commit's CI run, which failed once and passed when run again; then a server and a client written by hand, frame by frame, that make the same thing happen each time |
| Quillo | 0.9.13 (e843c80e) as released; the code is the same in 0.9.12 |
| Model | Claude Opus 5.6 (`claude-opus-5-6`), one session, no subagents |
| Tested with | macOS (Apple silicon), debug and release builds: GET and POST over HTTP/3 (quinn 0.11, h3 0.0.8), stopped with codes 0, 0x100 and 0x10b, at windows of one byte past the head, 4 KB and 100 KB |
| Q-range | Q-2301 to Q-2303 |

What worked well: HTTP/2 has none of this. Its client reads the answer whatever becomes of the request's
rest.

## New issues

### Q-2301. An answer over HTTP/3 is lost when the server stops reading the request

| Kind | Detected by | Attempts |
|---|---|---|
| loud: the call is an error, `Remote reset: 0x0` | a CI test, once; then every time with a server that stops early | 1 |

A server may answer before it has read all of a request, and then asks the client to stop sending. RFC
9114 (4.1) says that the client must keep the answer. Quillo's client took the stop for a failed call.

```quillo
// the server runs with --max-body 1MB
let r = http.post("https://localhost:8443/up", "x" | repeat(3000000), null, { ca: "c.pem", http: "3" })
print(r.status)      // over HTTP/2: 413. Over HTTP/3: an error, "Remote reset: 0x0"
```

- **A body that is refused**: every time, against Quillo's own server, as above. A login or an upload that a
  server answers early (401, 413, 503) reads the same.
- **A GET**: now and then. The client ends each request with a small filler frame, and Quillo's server
  answers without reading to the end. If its stop comes before that frame is written, the call fails. That
  is what CI saw.

| Impact | |
|---|---|
| **Functionality** | The call has the server's answer. With no answer it is an error still, with the server's code in it |
| **User** | Before: a wrong error, now and then, on a page that calls a service over `http: "3"`. HTTP/3 is used only where a program asks for it |
| **Requests** | No change on the wire |
| **Security** | No change |

**Recommendation:** fix it as RFC 9114 says; nothing is given up. **Fixed** (branch `h3-stop`): a stop
while sending is no error of the call, and the answer is read next.

### Q-2302. The server stops a request with code 0

| Kind | Detected by | Attempts |
|---|---|---|
| silent for the server, loud for a strict client | reading the stop's code with a client written by hand | 1 |

Quillo's server lets a request's stream go when it has answered. The QUIC library then says "stop" with
code 0, which is no HTTP/3 code. RFC 9114 names H3_NO_ERROR (0x100) for this. Measured: a GET whose end had
not come yet, and a body over `--max-body`, were both stopped with 0.

| Impact | |
|---|---|
| **Functionality** | The stop says 0x100. A request that had all come is told nothing, as before, and one refused as not taken keeps its own code (0x10b) |
| **User** | A client that takes a stop with 0 for a failure now keeps the answer. Browsers were not tried |
| **Requests** | The same frame, one byte longer. What it costs is below |
| **Security** | No change |

**Recommendation:** say the code the RFC names; nothing is given up. **Fixed** (branch `h3-stop`), in one
place, for every way a stream is let go.

### Q-2303. `timeout` does not hold while an HTTP/3 request is being sent

| Kind | Detected by | Attempts |
|---|---|---|
| silent: the call hangs | reading the code beside Q-2301, then a server that reads nothing | 1 |

`timeout` counted for connecting and for the answer, and not for the sending between them. With
`timeout: 1` and a body of 300 KB to a server that gives room for 1,000 bytes and then nothing, the call
was still going after 25 seconds, when the test ended it.

| Impact | |
|---|---|
| **Functionality** | The call ends at its `timeout`: `took more than 1 s (its timeout)` |
| **User** | Before, a page that calls such a server waited with it |
| **Requests** | No change |
| **Security** | A server that a program calls could hold one of its requests as long as it liked. It can no longer |

**Recommendation:** hold the sending to the same time; nothing is given up. **Fixed** (branch `h3-stop`).

Tests: `tests/feedback142.rs`. The client's side runs against a server that gives a request room for its
head and one byte more, so that the stop always comes while the client is still sending.

### What it costs

Old and new release builds made alike (macOS, Apple silicon), 30,000 GETs one after the other on one
HTTP/3 connection, 10 rounds in turns, the server's own instructions for one request:

| | Old | New |
|---|---|---|
| Median | 160,298 | 159,716 (-0.4%) |
| Least | 154,312 | 155,872 (+1.0%) |

The rounds of one build differ by 6%, so the two are level. Nothing that HTTP/1.1 or HTTP/2 runs was
changed.
