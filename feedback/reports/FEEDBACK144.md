# Feedback from tests that failed now and then

| | |
|---|---|
| App | None: four tests that failed now and then, three in CI and one on a Mac, each on code that had passed them before |
| Quillo | 0.9.15 (d918543a) as released |
| Model | Claude Opus 5.6 (`claude-opus-5-6`), one session, no subagents |
| Tested with | macOS (Apple silicon); the CI logs of runs 51942989959 and 53017155682 (Linux) |
| Q-range | Q-2310 to Q-2313 |

What worked well: a version that does not load or check never replaces the one that works, and an empty
migration waits for its first statement. Both held in every case tried here.

## New issues

### Q-2310. A program caught half saved is loaded with nothing in it

| Kind | Detected by | Attempts |
|---|---|---|
| silent | a test of `--watch` in CI, answered `not found` where the last version was due | 1 |

A copy, and most programs that write a file in place, empty it first and fill it after. `--watch` and
`--reload` wait 30 ms after a change and then load what is there. On a slow copy or a busy machine that was
the empty file. An empty program is a right one, with no routes, so it replaced the one that worked.

```quillo
route GET / = "one"     // main.qwe, under `quillo run main.qwe --reload`
```

| `main.qwe` | 0.9.15 | Now |
|---|---|---|
| as written | `one` | `one` |
| emptied, its text on the way | `404 not found` for every page | `one` |
| filled | the new version | the new version |

The same went for a `use`d file: its routes were gone until it was filled. A rule that `routes` names from an
emptied file was no way in: the program did not check, and the version before it stayed.

| Impact | |
|---|---|
| **Functionality** | A reload waits until the program's files are the same at two looks, 1 s at most. A `.qwe` or `.qwer` file that had text and has none is not loaded until it has some, and the log says so. One that never had text is loaded as it is |
| **User** | Before: a visitor could get `404` for any page while a deploy copied the files. The developer sees `main.qwe is empty now: it is loaded once it has text`, on the open page too |
| **Requests** | No change |
| **Security** | No way in was found. A deploy no longer takes a program's routes away for a moment |

**Recommendation:** as built. The trade-off: someone who empties a file on purpose has to take its `use`
away, or leave a comment in it. A copy that stops halfway, at a place where the text is still a right
program, is loaded: the guide says to copy to another name and rename, as `rsync` does.
**Fixed** (branch `half-saved`).

### Q-2311. A test of the MCP door reads the log before its last line has come

| Kind | Detected by | Attempts |
|---|---|---|
| loud: a test, now and then | CI, on 0.9.15's commit | 1 |

`e_review_a_refused_question_under_a_guard_stops_the_call` read what the server had logged once, right
after its answers. A line may come a moment after the answer it is about. Another test of the same file had
been mended for this before; four still read once.

| Impact | |
|---|---|
| **Functionality** | No change: the program was right |
| **User** | No change |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** wait for the lines, in all four. What they assert is as it was.
**Fixed** (branch `half-saved`).

Tests of Q-2310: `tests/feedback144.rs` (6; 4 fail on 0.9.15), under `--watch`, `--reload`, `--instances 2` and
`--no-check`.

### What Q-2310 costs

The time from a save to the first answer of the new version, a program of 300 functions, release builds, old
and new in turn, 120 saves each, medians (macOS, Apple silicon):

| | 0.9.15 | New |
|---|---|---|
| `--watch` | 45.5 ms | 41.9 ms |
| `--reload` | 45.6 ms | 42.9 ms |

The first version was 6 ms slower, with its second look at the files after the 30 ms wait. Both looks are
within it now. Answering a request is not touched.

### Q-2312. An HTTP/3 answer's first packets are gathered without a limit

| Kind | Detected by | Attempts |
|---|---|---|
| silent | CI, on this branch: `many_waiting_requests_hold_up_no_other`, "520 of 600 pieces made" | 1 |

Before the first write of an answer over HTTP/3, the server gathers what the program has made so far, so that
a small answer goes out in one packet. That loop took from the queue until it was empty. Taking a piece makes
room for the next, so a program that made pieces as fast as they were taken could keep it going: all of a
`stream` could end up in memory before one byte was sent, for a client that read nothing. It undid Q-2304 of
FEEDBACK143 when the timing was so. HTTP/2's loop has had a limit of 64 KB from the start.

Seen once, in CI: 520 pieces of 64 KB, about 32 MB, where a few are due. It did not come again in 48 runs of
the test on 0.9.15's code here, six at a time, so the cause is read from the code; the unit test shows the
limit itself.

| Impact | |
|---|---|
| **Functionality** | The first write of an HTTP/3 answer gathers until it has 64 KB, as over HTTP/2 |
| **User** | No change |
| **Requests** | No change in what is answered |
| **Security** | In 0.9.15 a client that reads nothing could, now and then, make the server hold a whole `stream` in memory. Not any more |

**Recommendation:** as built.
**Fixed** (branch `half-saved`).

Test: `what_an_answer_begins_with_has_an_end` in `src/h2srv.rs`, a program that never stops making pieces.

### Q-2313. `--port 0` with HTTPS picks a port whose UDP side is taken, and the server stops

| Kind | Detected by | Attempts |
|---|---|---|
| loud | `many_waiting_requests_hold_up_no_other` on a Mac: a server said where it listens and was not there | 1 |

HTTP/3 is served on the UDP port of the same number as HTTPS's. `--port 0` picked a port free for TCP, said so,
and then found that a QUIC client (a browser, another test) had it on UDP:

```
quillo: 1 route listening on https://127.0.0.1:53674
quillo: cannot listen for HTTP/3 on UDP 127.0.0.1:53674: Address already in use (os error 48)
```

Measured with every other UDP port from 49152 up held: 20 of 20 starts stopped; now 40 of 40 start.

| Impact | |
|---|---|
| **Functionality** | `--port 0` on 127.0.0.1 goes on to another port while UDP has none there, as it does for `[::1]` (Q-1771). A port asked for is bound as asked |
| **User** | A tool or a test that starts `--port 0 --https` no longer finds the server gone, now and then |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** as built. `--host 0.0.0.0 --port 0` still takes the first port it is given.
**Fixed** (branch `half-saved`).

Test: `any_port_has_room_for_http3` in `src/server.rs`.

### What the two cost

Instructions for one request over HTTP/3, the whole process, 0.9.15's code and this in turn, release builds,
medians: a small page 143,122 and 143,102; a 20 MB file 696.0 and 696.0 million; a 5 MB `stream` 187.7 and
186.8 million. The same.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| Another file saved while one is empty | held back, and loaded with it once it has text |
| A file emptied once nothing uses it | holds nothing back |
| A `.env` emptied | the program is loaded again; a line taken out keeps the value it had, as the guide says |
| A new, empty migration under `--watch` | waits, and is applied once it has a statement |
| A program that never loaded, then emptied | its page says that it is empty |
