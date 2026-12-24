# Feedback from the nightly fuzz run: a compiled call too far away

| | |
|---|---|
| App | none: the fuzz target `run` ([fuzz/fuzz_targets/run.rs](../../fuzz/fuzz_targets/run.rs)), which runs small generated programs in the JIT and in the interpreter and compares them |
| Quillo | 0.9.5 (91263ed8) |
| Model | Claude Opus 5.5 |
| Tested with | GitHub's fuzz run 50367281305 (x86_64 Linux); the new test on x86_64 (macOS, Rosetta) and ARM, with and without the fix |
| Q-range | Q-2180 |

What worked well: the fuzz target met a failure no test had asked for. It is not in the program it
was running (that one passes when run alone) but in where the system had put the machine code.

## New issues

### Q-2180. On x86_64 the JIT panics as it makes a function that calls one compiled before it, far away

| Kind | Detected by | Attempts |
|---|---|---|
| loud | the nightly fuzz run | 1 |

Numeric functions are compiled to machine code, each piece in a mapping of its own, wherever the
system puts it. Cranelift takes every function of a module to be near the others, and on x86_64 makes
the call with a distance of 32 bits. Where the two pieces are over 2 GB apart that distance does not
fit, and Cranelift panics (`compiled_blob.rs:142`, `TryFromIntError`).

Two pieces can be that far apart where a process has a few GB of addresses taken when the second
function is compiled: many threads, whose stacks and heaps are reserved, or a large file mapped. The
addresses count, not the memory used. quillolang.org's own server has 3.8 GB of them.

```quillo
fn near(n) = n * 2 + 1                     // compiled early
fn calls_near(n) = near(n) + near(n + 1)   // compiled later, over 2 GB away
```

Measured, on x86_64, with over 2 GB of addresses taken between the two compiles:

| Call | Before | Now |
|---|---|---|
| `calls_near(5)`, the first (the interpreter's) | 24 | 24 |
| `calls_near(5)`, the second and each one after | a panic, every time | 24 |
| `near(5)`, and functions that call no other | right | right |

On ARM it does not happen: a call too far goes by a veneer, which Cranelift makes (read from its
code). The test passes there, and the fix changes nothing in the code made there.

Not seen on a real server: quillolang.org's log has no such panic from 2026-11-24 to 2026-12-18.

| Impact | |
|---|---|
| **Functionality** | A function that calls an earlier one works wherever the system puts their code. Before, it failed for as long as the thread lived, and only on some threads, as each compiles its own |
| **User** | Before, a visitor got `internal error` (500) from the routes that call it, now and then or always, by the thread that answered; a program run by `quillo run` ended. Now neither |
| **Requests** | No change in speed: measured below |
| **Security** | No change: the panic was caught and no wrong code ran. A visitor could not bring it about |

**Recommendation:** built (branch `fuzz-far-call`). On x86_64 each thread's machine code goes into one
range of 16 MB of addresses (`src/jitmem.rs`), so every call is near, and made as before. A range is
addresses, not memory: only the pages written take any, and a thread that ends gives back the rest.
Where a range is nearly full, a new one is begun and functions are compiled again as they are called.
Where there is none (Windows, where a range counts as memory in use, or a system that gives none), a
function calls itself by distance and any other by its whole address. ARM is as it was.

The whole address everywhere was built first, and measured too slow, so it is only for where there is no
range. Least of 6 runs each, one core of an x86_64 Linux server, the same source with and without:

| | Before | Whole addresses | One range |
|---|---|---|---|
| a loop calling a small function 300 M times | 13,515 M instructions, 599 ms | 13,815 M, 587 ms | 13,515 M, 594 ms |
| `fib(40)`, which calls itself | 14,918 M, 783 ms | 14,918 M, 784 ms | 14,918 M, 791 ms |
| two functions calling each other, 5 M times 40 deep | 4,632 M, 416 ms | 4,837 M, **445 ms** | 4,632 M, 418 ms |
| `map` over 3 M numbers | 7,365 M, 706 ms | 7,368 M, 701 ms | 7,365 M, 706 ms |

The trade-off: on Windows two small functions that call each other are up to 7% slower than before (not
measured there), and in exchange do not fail.

---

Two sessions took the number 133 on the same day. What follows is the other one's report, as it was
written on 2026-12-19: checks of the released 0.9.5 that found nothing to fix.

# FEEDBACK133 — Blind checks of secure startup

| | |
|---|---|
| App | One temporary file, main.qwe, containing one line, `print("ready")` |
| Quillo | `quillo 0.9.5 (91263ed, 2026-12-18)` from ~/.cargo/bin |
| Model | GPT-6 Codex |
| Tested with | macOS, Python subprocess, 14 foreground CLI runs with a three-second timeout each |
| Q-range | None used or reserved. All cases passed. |

## Results

Both ways of enabling secure startup produced the expected outcome in all seven cases. The eight refusals named the relevant option or variable on stderr and printed nothing on stdout. The six successful runs printed `ready`. Expectations came from the user guide. No implementation source was read.

| Change from baseline | CLI exit | Policy exit |
|---|---:|---:|
| None | 0 | 0 |
| Add `--no-check` | 2 | 2 |
| Add `--plain-http` | 2 | 2 |
| Add `--allow-path /` | 2 | 2 |
| Set QUILLO_SECRET to 42 ASCII characters | 2 | 2 |
| Set it to 43 | 0 | 0 |
| Set it to 44 | 0 | 0 |

## Repeat the checks

In an empty temporary directory, create main.qwe as above. Pass only PATH and HOME, with HOME pointing to that directory. Run `quillo run main.qwe --secure` once for each row, applying each change separately. For the length checks use the letter a repeated the indicated number of times as disposable test data. Then create `quillo.policy` with these two lines and repeat all seven runs with `quillo run main.qwe`.

```toml
[run]
secure = true
```

## Seen again

None. The startup cases exercise the control associated with FEEDBACK116 Q-1852. They do not retest its static warning examples.

## New issues

None observed. These checks cover startup decisions and the ASCII length threshold only. They say nothing about key randomness, request handling, or network protections. The fixture opened no listener.

## Follow-up on JSON and runtime dependencies

The same installed Quillo ran a second temporary main.qwe with six print calls in one process. For each of the first five, print `is_err(json.parse(s))` with the indicated literal string. For the last, print the parsed value directly.

| Input in order | Observed stdout |
|---|---|
| 0 enclosed in 127 array levels | false |
| 0 enclosed in 128 array levels | false |
| 0 enclosed in 129 array levels | true |
| `[` | true |
| `[1,2]` | false |
| `[42]` | [42] |

Exit status was 0 with empty stderr. The result agrees with the 128-level limit in the v0.9.5 guide. Successful later calls show that ordinary parsing continued. They cannot establish memory safety.

The [Node.js advisory](https://nodejs.org/en/blog/vulnerability/december-2026-json-parse-vulnerability) identifies CVE-2026-143945 in V8 in Node 26 before 26.15.1. The [PHP changelog](https://www.php.net/ChangeLog-8.php) lists two Apache module memory errors, CVE-2026-151113 and CVE-2026-150630. No specific PHP advisory was supplied, so these two were selected for comparison.

Neither the v0.9.5 Cargo.lock package names nor the installed executable's direct dynamic libraries listed by `otool -L` showed Node, V8 or PHP. This gives no evidence of direct exposure through those components. It does not identify every statically linked component or rule out independent defects. No Apache, PHP, browser, HTTP service or exploit was run. No new issue ID.

## Blind HTTP check on a running Quillo server

**Result.** Quillo 0.9.5 (91263ed) handled nine sequential requests on one TCP connection. The incomplete JSON body produced a null field. The next request returned its own UTF-8 value. The same process remained alive until stopped by the test harness. No implementation source was read.

**Setup.** A temporary main.qwe contained these three routes.

```qwe
route GET /health = "ready"
route GET /go = redirect("/health")
route POST /read = { received: request.json }
```

After checking the port with lsof, the harness started `quillo run main.qwe --host 127.0.0.1 --port 18763` (PID 35776). Python http.client sent each POST as application/json and read each response completely before sending the next request. The client port stayed 57332 throughout.

| Order | Request | Status | Body or redirect target |
|---|---|---:|---|
| 1 | GET /health | 200 | `ready` |
| 2 | POST /read `{"id":1}` | 200 | `{"received":{"id":1}}` |
| 3 | POST /read `[` | 200 | `{"received":null}` |
| 4 | POST /read `{"id":"café"}` | 200 | `{"received":{"id":"café"}}` |
| 5 | GET /go | 303 | Location `/health`, empty body |
| 6 | GET /health | 200 | `ready` |
| 7 | GET /missing | 404 | `not found` followed by a newline |
| 8 | POST /read `[]` | 200 | `{"received":[]}` |
| 9 | GET /health | 200 | `ready` |

The 200 in row 3 reflects the route returning an object even when request.json is null. The server returned no value from the preceding body in that field. Row 5 was a client-visible redirect. It did not exercise internal redirects or aborted script cleanup. These observations establish ordinary HTTP behavior only. They cannot rule out memory corruption or establish whether analogous defects exist. No new Q-ID.
