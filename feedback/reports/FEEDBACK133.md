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
