# Feedback from a study of clients that read slowly over HTTP/1.1

| | |
|---|---|
| App | A test program: a `stream` of 64 KB pieces, an `events` answer, a page that calls `http.get`, a file |
| Quillo | 0.9.16 (c6bdd8af) as released |
| Model | Claude Opus 5.6 (`claude-opus-5-6`), one session, no subagents |
| Tested with | macOS (Apple silicon), up to 200 slow clients from one machine; Windows: what 0.9.16 did is read from the code, the fix was run by CI's tests |
| Q-range | Q-2315, Q-2316 |

FEEDBACK143 did this study for HTTP/2 and HTTP/3, and left HTTP/1.1 unmeasured.

What worked well: pages that wait for nothing were answered in 1 ms throughout, `sleep` and password checks were
not held up, and 200 clients that read nothing of a 50 MB file held up no one.

## New issues

### Q-2315. Clients that read a stream slowly hold the threads other requests wait for

| Kind | Detected by | Attempts |
|---|---|---|
| silent | measuring what FEEDBACK143 had left out | 1 |

A `send` whose client has not taken what came before waited on one of the `--workers` threads (64), and that
thread did nothing but watch the socket. With 64 such clients there was none left, and a request that waits for
something else on a thread (`http.*`; by the code MySQL and a transaction's statements too) waited for a slow
client to read.

```quillo
route GET /made = stream((send) => { for i in range(1000) { send(piece) } })   // read slowly by 70
route GET /out = http.get(url).body                                            // waits
```

| `http.get` of a page on this machine, while | 0.9.16 | Now |
|---|---|---|
| nobody reads slowly | 1 to 28 ms | 1 to 3 ms |
| 70 clients read 40 KB/s each | 2.0 s, all of the minute measured | 0 to 3 ms (21 ms as they came) |
| 70 clients read 2 KB/s each | none within 6 s, for about 30 s | not measured |
| 200 clients read 40 KB/s each | not measured | 0 to 3 ms (55 ms as they came) |
| Threads of the server, with 70 | 76 | 12 |

One address may hold 512 connections, so one client was enough.

On Windows the wait was `sleep` of 5 ms on the server's own loop, again and again for each such client, with every
other request waiting meanwhile; and the 30 s after which a client that takes nothing is cut off was not kept.
This is read from the code.

| Impact | |
|---|---|
| **Functionality** | The wait is on the async runtime, as HTTP/2's and a PostgreSQL query's, and takes no thread. On Windows it is on a pool thread, 5 ms at a time, and ends after 30 s as elsewhere |
| **User** | Requests that call another server no longer wait for somebody's slow phone |
| **Requests** | No change in what is answered. The same speed (below) |
| **Security** | One client could make every request with an `http.*` call wait, for as long as it liked. Not any more |

**Recommendation:** as built. The trade-off: on Windows many slow readers still share the pool threads, 5 ms each
in turn, since its sockets cannot be watched a second time as Unix's can.
**Fixed** (branch `slow-streams`).

Tests: `tests/feedback146.rs`, 4, with `--workers 4` and up to 12 slow clients over HTTP, HTTPS and a Unix socket
(these three fail on 0.9.16, answered after 24 to 54 s), and the cut-off after 30 s.

### What it costs

Instructions for one request, the whole process, 0.9.16's code and this in turn, release builds, medians of 7:

| | 0.9.16 | New |
|---|---|---|
| `/text` | 126,905 | 127,186 |
| a stream of 2,000 pieces of 11 bytes | 27.50 million | 27.51 million |
| a stream of 20 MB | 21.38 million | 21.33 million |

(Each request on a connection of its own, which is most of `/text`.)

### Q-2316. A registry's key that begins with `--` is taken for an option

| Kind | Detected by | Attempts |
|---|---|---|
| loud | a test with a random key, in the branch's second CI run | 1 |

```
$ quillo install --registry https://plugins.example --registry-key --UUqLVQXJ94ft8zgYi_IHh2l3119LYePaJa9GKZte8 csv
quillo install: `--registry-key` needs a key, and `--UUqLVQXJ94ft8zgYi_IHh2l3119LYePaJa9GKZte8` is an option
```

One Ed25519 key in 4,096 begins so in base64url. `--registry-key=KEY` and `QUILLO_REGISTRY_KEY` took it.

| Impact | |
|---|---|
| **Functionality** | A whole key (43 characters, or that, a comma and an ML-DSA-65 key) is taken whatever it begins with. `--registry-key --force` is refused as before |
| **User** | The owner of a registry with such a key, and its users. quillolang.org's keys are built in |
| **Requests** | No change |
| **Security** | No change: the catalog is checked with the key given. It was refused, never taken unchecked |

**Recommendation:** as built.

### A test of FEEDBACK142 that failed at times

The branch's first CI run failed in one test, `an_answer_is_kept_when_the_server_stops_a_get_that_is_ending`
(`tests/feedback142.rs`, HTTP/3). The cause was in the test. A request's head goes out in two writes, and the
hand-written server stopped the request at the first byte to come: where the stop fell between the two writes, no
request was made and the call failed. With a pause of 100 ms put between the writes, it failed each time with the
same message. The server now reads the head before it stops the request, as any server with an answer does. The test
passes with the pause and without it, and fails on the code from before Q-2301's fix.

### Seen again: `any_free_port_is_free_on_ipv6_too` on Windows (Q-1771)

It failed once in CI (run 53102106150): one of 50 servers had no side on `[::1]`. The cause was not found. On a
Windows runner the test then passed 450 times of 450 (150 with its whole file, 300 alone). Windows gave free ports
in order, IPv4 and IPv6 from one count, and no choice of 15,000 made the same way took more than 2 tries of the 16
there are. Nothing in the server was changed; the test's message now says what was refused and what holds the port.
