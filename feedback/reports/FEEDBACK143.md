# Feedback from slow, absent and waiting clients over HTTP/2 and HTTP/3

| | |
|---|---|
| App | None: small programs and clients written for this, which ask over HTTP/2 or HTTP/3 and then read nothing, leave, wait, or stay silent |
| Quillo | 0.9.14 (232b8eac) as released |
| Model | Claude Opus 5.6 (`claude-opus-5-6`), one session, no subagents |
| Tested with | macOS (Apple silicon): `h2` 0.4 and `h3`/`quinn` clients, Node's `http2`, `h2load`; the server's memory and instructions measured from outside |
| Q-range | Q-2304 to Q-2309 |

What worked well: over HTTP/1.1 all of this was right already, except where noted. The event loops wait
for a slow client, and a `sleep` there holds no thread. HTTP/2 and HTTP/3 take a shorter way to a
program, which is what makes them quick. The waiting was missing from it.

## New issues

### Q-2304. An answer its client does not read is kept in memory, whole

| Kind | Detected by | Attempts |
|---|---|---|
| silent | one request for a large file, not read, and the server's memory | 1 |

```quillo
route GET /big = stream((send) => {
    for i in range(2000) { send(repeat("x", 65536)) }   // ran to its end, whatever the client read
})
```

| One request, not read | HTTP/1.1 | HTTP/2 | HTTP/3 |
|---|---|---|---|
| A file of 400 MB, the server's memory | 25 MB | 432 MB | 433 MB |
| A stream of 256 MB | 27 MB | 277 MB | 278 MB |

| Impact | |
|---|---|
| **Functionality** | `send` waits for the client, as over HTTP/1.1. At most 256 KB of an answer waits for the network. A client that takes nothing for 30 s is cut off |
| **User** | Before: a server that ran out of memory. A visitor who reads sees no change |
| **Requests** | The same frames. Pieces under 256 bytes sent within a millisecond of each other go out together after the first 16: some clients end a connection that sends a hundred of them unread |
| **Security** | A few requests for one large file could end the server. They no longer can |

**Recommendation:** wait, as HTTP/1.1 does. The trade-off: inside a SQLite transaction, where a wait
holds up every request, a slow client now has 1 s in all past 4 MB, and then its transaction is rolled
back. HTTP/1.1 has the same rule. **Fixed** (branch `h2-waits`).

### Q-2305. A request runs though its client has left

| Kind | Detected by | Attempts |
|---|---|---|
| silent | 40 requests to a page that computes, the connection closed after 20 ms, and a count of those that ran | 1 |

40 of 40 ran, one after another, while other visitors waited behind them. A browser leaves in this way on
each navigation.

| Impact | |
|---|---|
| **Functionality** | A request does not start when its client took it back, or when it is a `GET` or `HEAD` whose connection is lost. A `POST` whose connection is lost runs, as its client may have sent it and gone. One that has started runs on |
| **User** | Less waiting behind requests that nobody wants |
| **Requests** | No change on the wire |
| **Security** | Asking and leaving is a cheap way to keep a server busy. It now costs the server little |

**Recommendation:** as above. The trade-off: a `GET` route that writes something may not run for a client
that has left. Over HTTP/1.1 all 40 run still: a client there may close its sending side and still read
the answer, and the server cannot tell this from leaving. **Fixed** (branch `h2-waits`).

### Q-2306. Requests that wait hold a thread each, and hold up the others

| Kind | Detected by | Attempts |
|---|---|---|
| silent, then the server stops answering | event streams opened over HTTP/2 until another page no longer came | 1 |

| Measured on 0.9.14 | HTTP/1.1 | HTTP/2 | HTTP/3 |
|---|---|---|---|
| Another page, with 480 requests in `sleep` | - | 5 ms | - |
| Another page, with 700 requests in `sleep(2000)` | - | 2,440 ms | - |
| Another page, with 600 event streams open | - | no answer in 8 s | - |
| Another page, with 16 passwords being checked | 14 ms | 472 ms | 939 ms |

Each waiting request held a thread of a pool of 512. Password checks held the program's lock.

| Impact | |
|---|---|
| **Functionality** | The first 32 waiting requests hold a thread each, as before. More are given to the event loops, where a wait holds none, up to 2,048 at once for each instance, and the rest wait their turn. Password checks let the others run |
| **User** | Before: a site with a few hundred open event streams stopped answering |
| **Requests** | No change on the wire |
| **Security** | Five connections were enough to stop a server's HTTP/2 and HTTP/3. They no longer are |

**Recommendation:** as above. The trade-off: a server that has over 32 waiting requests pays for the
hand-over of each new one, and the 2,049th waits for another to end. **Fixed** (branch `h2-waits`).

### Q-2307. Idle connections are never closed, and half an HTTP/3 request is waited for without end

| Kind | Detected by | Attempts |
|---|---|---|
| silent | connections left alone after one request | 1 |

An HTTP/1.1 connection was closed after 61 s. An HTTP/2 one that had asked once was open still at 150 s,
when the test ended. The server's own pings kept HTTP/3's open. An HTTP/3 request whose head stops
half-way was waited for without end.

| Impact | |
|---|---|
| **Functionality** | A connection with nothing to answer is closed after 60 s to 2 minutes, with a GOAWAY first. A head has 30 s to come |
| **User** | No change: a browser opens another connection when it next asks |
| **Requests** | One GOAWAY for each idle connection |
| **Security** | Connections could be held for nothing, up to `--max-connections`. They no longer can |

**Recommendation:** close them, as HTTP/1.1 does. The trade-off: a visitor who comes back after two
minutes pays for one more handshake. **Fixed** (branch `h2-waits`).

### Q-2308. A stop cuts off the requests in progress

| Kind | Detected by | Attempts |
|---|---|---|
| silent for the server, an empty answer for the visitor | a stop during a request of 3 s | 1 |

Over HTTP/1.1 the request was answered after 3,014 ms. Over HTTP/2 it had an empty answer at 513 ms.

| Impact | |
|---|---|
| **Functionality** | A stop waits for these requests too. `--drain` holds for them. A stream's `send` fails, and a page waiting for a change is not waited for, both as over HTTP/1.1 |
| **User** | Before: each restart of a server could cut off a visitor's request over HTTP/2 or HTTP/3 |
| **Requests** | The connection is told with a GOAWAY and takes no new requests |
| **Security** | No change. A client that takes nothing holds a stop for at most five minutes, or `--drain` |

**Recommendation:** wait, as already decided for HTTP/1.1. The trade-off: a stop may take longer.
**Fixed** (branch `h2-waits`). The first version waited for too much: with one page waiting for a change
over HTTP/2, a stop took 23.6 s. No test failed. It was found by asking why some of the new lines ran in no
test.

### Q-2309. A test of the offline pages fails on a busy machine

| Kind | Detected by | Attempts |
|---|---|---|
| loud: a test, now and then | CI, on 0.9.14's commit | 1 |

`b2_review2_the_precache_changes_nothing_and_gives_up_after_five_tries` counts how often the server was
asked for each page. A server under load refuses a prefetch as busy, by design, and the worker asks again
at once. The test counted that as one more try.

| Impact | |
|---|---|
| **Functionality** | No change: the program was right |
| **User** | No change |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** leave those out of the count, in the test. The five tries are still counted
exactly. **Fixed** (branch `h2-waits`).

Tests: `tests/feedback143.rs`, over HTTP/2 and HTTP/3 (17 tests; 10 of the
first 11 fail on 0.9.14), and one in `src/h2srv.rs`. The stand-in server of a TLS test in
`tests/feedback123_130.rs` closed its socket too early, and failed 28 runs of 480 on a busy machine, on
0.9.14 as well. It waits for its client now: 0 of 480.

### What it costs

Old and new release builds made alike (macOS, Apple silicon, a busy machine), in turns, the server's own
instructions for one request, medians. Two runs of one build differ by about 2%:

| | 0.9.14 | New |
|---|---|---|
| HTTP/3, a small page | 158,549 | 149,127 (-5.9%) |
| HTTP/2, a small page | 73,080 | 73,784 (+1.0%) |
| HTTP/3, a file of 20 MB | 844 million | 759 million (-10%) |
| HTTP/3, a stream of 5 MB in pieces of 1,000 bytes | 200 million | 199 million |
| HTTP/2, the same stream | 39.0 million | 37.6 million (-3.5%) |
| HTTP/2, the same, 64 at once | 36.8 million | 37.8 million (+2.8%) |
| HTTP/1.1, `/text`, `/json`, `/fortunes`, `/db` | 41,098, 42,480, 82,033, 124,878 | 41,346, 42,813, 81,978, 124,262 |

A file of 20 MB over one HTTP/2 connection: 0.54 to 0.87 GB/s before, 0.85 to 1.35 GB/s now. The first
version was slower than 0.9.14 in three of these. Files went through a pipe of 8 KB. Each HTTP/3 request's
task had grown past 8 KB, all of it copied as the task starts. And small pieces were counted one by one.
Each was found by measuring, and is won back.

## Limitations

- Over HTTP/1.1, each reader of a streamed answer that is slow holds one of the `--workers` threads. What
  65 of them do to the others was not measured.
- A program that computes over HTTP/3 with several instances uses one core, as HTTP/3 has one thread. Two
  threads were tried and cost 20% more instructions for each request.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| Streams of no pieces, one, 4, and 20,000 of six bytes | whole, over both |
| An unread stream inside a SQLite transaction | rolled back after 1 s, and other requests go on |
| 2,250 requests waiting at once | each has its own answer |
| Two visitors' page state, with their requests waiting at once | kept apart |
| A connection used once a second past its idle time | stays open |
