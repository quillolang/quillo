# Study: a runtime binary without the developer tools, for less memory and size

| | |
|---|---|
| App | None: a study at the user's request, 2026-12-20: "create a study of real runtime binary without the bloated dev features to reduce memory and size" |
| Quillo | main at 94f0bb22 (0.9.7 and FEEDBACK135, which is not released yet) |
| Model | Claude Opus 5.5 |
| Tested with | Eleven release builds of that one commit on macOS (ARM), each stripped as a release is; `size -m` and `nm` for what the bytes are; `footprint` for memory, 7 alternated rounds over 4 programs; `wrk` with `/usr/bin/time -l` for speed |
| Q-range | Q-2235 to Q-2254 is this report's block. It uses Q-2235 to Q-2241 |

The builds without tools are a prototype in a scratch folder, made to be measured. One of them is
unsafe to ship (Q-2237).

**Decided by the user, 2026-12-20:** yes to the compiler settings (Q-2239) and to the sealed check
(Q-2236); FEEDBACK102's decision against a lean runner stands (Q-2238). The first two are built on the
branch `feedback136`; each section says how. What follows is the study as it was written.

## The short answer

**The developer tools are not what makes the binary big, and they cost no memory worth having.**

| Build | Size | Gzipped | Against today | Idle memory, the biggest program tried |
|---|---|---|---|---|
| Today's release build | 37.99 MB | 16.78 MB | | 14.0 MB |
| Without the developer commands | 36.49 MB | 16.11 MB | −3.9% | 13.8 MB |
| Without the commands and the checker | 34.29 MB | 15.14 MB | −9.7% | 12.8 MB |
| Without PostgreSQL, MySQL, the JIT and WebTransport | 30.50 MB | 13.68 MB | −19.7% | 13.7 MB |
| Without any of these | 26.86 MB | 12.04 MB | −29.3% | 12.6 MB |
| **Everything kept, better compiler settings** | **33.69 MB** | **15.84 MB** | **−11.3%** | 13.8 MB |
| Without any of these, better compiler settings | 24.15 MB | 11.46 MB | −36.4% | 12.3 MB |

1. **Compiler settings first (Q-2239).** Two lines in `Cargo.toml` save more than removing every
   developer command and the checker, and remove nothing. I found no slowdown.
2. **Then stop checking a sealed program at every start (Q-2236).** That gives most of the memory
   and start time a smaller binary would: 17 ms a start on a sealed cms, and 0.6 to 1.1 MB on the two
   bigger programs. It needs no second binary.
3. **A second, smaller binary only if size itself matters to you (Q-2238).** Most of what it saves
   comes from leaving out databases, the JIT and WebTransport, not developer tools.
4. **Memory is a separate problem.** Everything here together saves at most 1.7 MB idle. FEEDBACK109 has the
   steps that do.

## What was measured

### Where the 37.99 MB goes

26.08 MB is machine code. The rest is mostly constant data (the three copies of the browser runtime
are about 1.1 MB of it) and the tables Rust uses to unwind after a panic (4.5 MB).

| Part of the machine code | MB | Share |
|---|---|---|
| Quillo's own code | 13.13 | 50.3% |
| C and assembly (SQLite, cryptography and others) | 2.95 | 11.3% |
| Cranelift, the JIT's compiler, and its register allocator | 1.26 | 4.8% |
| TLS (`rustls`) | 0.84 | 3.2% |
| The MySQL driver | 0.57 | 2.2% |
| The async runtime (`tokio`) | 0.46 | 1.8% |

In Quillo's own code, the parts only a developer uses:

| Module | KB | Gone without the commands | Gone without the checker too |
|---|---|---|---|
| `check` | 1,548 | 45 | 1,463 |
| `lsp` | 252 | 252 | 252 |
| `binary` (`build --binary`) | 155 | 103 | 103 |
| `debug` | 92 | 92 | 92 |
| `packages` | 69 | 69 | 69 |
| `install` | 44 | 44 | 44 |
| `confirm` | 365 | 42 | 41 |
| `testing` | 29 | 29 | 29 |
| `native` (builds Rust plugins) | 235 | 19 | 21 |

The whole language server is 0.25 MB. The checker is six times that, and the server uses it (Q-2237).

### Memory and start time

Medians of 7 rounds: the idle footprint in MB, then the milliseconds to the first answer.

| Build | hello | to-do | cms | coop |
|---|---|---|---|---|
| Today | 5.7 · 10 | 6.5 · 15 | 12.6 · 70 | 14.0 · 68 |
| Today, started with `--no-check` | 5.5 · 7 | 6.4 · 10 | 12.0 · 40 | 12.9 · 41 |
| Without the commands | 5.7 · 13 | 6.4 · 24 | 12.5 · 73 | 13.8 · 60 |
| Without the commands and the checker | 5.4 · 11 | 6.3 · 18 | 11.7 · 43 | 12.8 · 42 |
| Without the four features | 5.4 · 7 | 6.2 · 14 | 12.3 · 76 | 13.7 · 65 |
| Without any of these | 5.2 · 7 | 6.1 · 21 | 11.5 · 54 | 12.6 · 40 |

Other sessions were using the machine (load 3.6 to 6.6), so a difference of a few milliseconds means
nothing. The 27 to 30 ms on cms and coop is the checker.

Unused code costs almost no memory because the system reads it from the file only when it runs, shares
it between copies, and drops it when memory is short. The 200 page requests made to coop did not
raise its footprint.

## New issues

### Q-2239. The release is built without the two compiler settings that make it smaller

| Kind | Detected by | Attempts |
|---|---|---|
| size | building the same commit both ways | 1 |

`[profile.release]` says only `strip = true`. So the compiler splits each crate into 16 parts
and does not optimise across crates.

```toml
[profile.release]
strip = true
lto = "thin"
codegen-units = 1
```

| Build | Size | Gzipped |
|---|---|---|
| Today | 37,990,568 | 16,779,123 |
| With both settings | 33,687,512 (−11.3%) | 15,840,085 (−5.6%) |

**Speed: no slowdown found, and perhaps a small gain.** The change against today's build, as the median
of the rounds, the two builds taking turns:

| Route | Rounds | Instructions a request | Cycles a request |
|---|---|---|---|
| `/text` | 14 | −3.1% | −8.1% |
| `/json` | 14 | −1.2% | −4.8% |
| `/fortunes` | 6 | −0.6% | −0.7% |
| `/db` (SQLite) | 6 | −0.7% | −2.2% |
| `/compute` | 6 | −0.1% | +0.9% |

Read the cycles with care: the machine was busy. A first run of 6 rounds had `/text` and `/json` at
+4.8% and +6.3% cycles, so I measured those two again beside a second copy of today's binary. That
copy differed from its twin by −24% to +33% in single rounds, and by +1.5% and −0.6% at the median.
Its instructions matched to 0.1%, so the instruction counts are the ones to trust.

Idle memory was 0.2 to 0.3 MB less on each of the four programs.

The build took 6 minutes with 3 jobs on this Mac while other sessions worked; the compiler's largest
process took 2.3 GB. FEEDBACK102 (Q-1538) proposed these settings and left them unmeasured. "Fat" LTO
might save more. I did not try it: it needs far more memory than is safe on this 16 GB Mac.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A download about 0.9 MB smaller, and 4.3 MB less on disk. Releases take longer to build |
| **Requests** | No slowdown found on five routes; 0.1 to 3.1% fewer instructions a request |
| **Security** | No change |

**Recommendation:** Take both settings. It is the largest saving here that gives nothing up. The trade-off is a
longer release build on each platform. Before it ships, run the whole test suite on it and repeat the
speed comparison on a quiet Linux machine.

**Question:** Shall the next release be built with these two settings, if Linux and Windows measure as
well as the Mac?

**Decided: yes. Built** in `.github/workflows/release.yml`, not in `Cargo.toml`: `cargo test --release`
builds by that profile too, and would link each of the 345 test programs this way. A binary built by
hand, as the website's server's is, needs `CARGO_PROFILE_RELEASE_LTO=thin` and
`CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1` given to it.

**Measured on Linux, 2026-12-24** (x86_64, the website's server, 0.9.11 against the same code with both
settings and the sealed check): 46,781,344 → 42,139,928 bytes (−9.9%), gzipped 18,861,320 → 17,757,741
(−5.9%). `quillo run` with one kept connection, server and client on a core each, 8 rounds in turns, the
median of `perf stat`'s user instructions; two equal binaries differ by at most 0.01% there:

| Route | Instructions a request | Change | Cycles | Time a request |
|---|---|---|---|---|
| `/text` | 14,529 → 13,807 | −5.0% | −10.6% | 92.2 → 94.1 µs |
| `/json` | 16,265 → 15,570 | −4.3% | −22.3% | 96.9 → 89.5 µs |
| `/fortunes` | 52,711 → 51,650 | −2.0% | −10.8% | 105.1 → 103.5 µs |
| `/db` (SQLite) | 82,638 → 81,200 | −1.7% | −13.9% | 128.3 → 126.9 µs |
| `/compute` | 316,888 → 316,266 | −0.2% | +0.6% | 134.0 → 138.6 µs |
| `/mine` (a cookie) | 34,056 → 32,763 | −3.8% | −20.1% | 103.7 → 94.1 µs |

The times are mostly the kernel's and move by several percent between two equal binaries; the
instructions do not. Start 14.5 → 14.2 ms, idle memory 41.9 → 40.9 MB. The build took 9.6 minutes with 4
jobs at the lowest priority.

**Built as a release is, 2026-12-24** (GitHub's runners, `--features vault`, both settings, nothing
uploaded): Linux x86_64 41,930,304 bytes and ARM 34,427,056, both linked with zig against glibc 2.17, and
Windows 46,690,304. Each starts, serves a page and builds a `--binary` that runs, and both Linux ones
start and check a program on CentOS 7. A build took 8 to 16 minutes.

**The whole suite on it, 2026-12-24** (macOS ARM, features `app,vault`, the thin-LTO binary put where the
352 test programs start `quillo`): 6,914 passed, 3 failed. Each of the three was then run in turns
against both binaries: a page's message burst (`feedback55`) passes 0 of 30 times with today's settings
and 1 of 30 with these, on this Mac; a live update in Chrome (`f812_pages`) 24 of 25 with each; a packet's
end (`feedback86_89_services`) 8 of 8 with each. None is the settings' doing.

### Q-2236. A sealed program checks itself again at every start

| Kind | Detected by | Attempts |
|---|---|---|
| perf | starting what `quillo build --binary` wrote | 1 |

`quillo build --binary` checks the program, then seals its files in with their hash. Each start
verifies that hash, then checks the whole program again, which can only find what the build found:

```text
$ ./app
app.data/main.qwe:3: warning: unused variable `unused` (name it `_unused` if that is intended)
quillo: 2 routes listening on http://127.0.0.1:65163
```

The person running it sees warnings meant for whoever wrote it. `./app --no-check` is refused, though
the program can be built with `quillo build --binary --no-check`.

`quillo run` on a folder also checks at each start. There it earns its place, since the files may have
changed since anyone checked them.

Measured on the normal build, `--no-check` against the default: 70 to 40 ms on cms, 68 to 41 ms on
coop; 0.6 and 1.1 MB less idle memory. A sealed cms, timed until its port
opened, took 55.9 ms, and 38.7 ms when built with `--no-check` (medians of 10 starts).

| Impact | |
|---|---|
| **Functionality** | No change: the files are the ones that passed |
| **User** | Faster restarts and scale-ups, and no developer warnings in a server's log |
| **Requests** | No change once started; a large program answers 17 to 30 ms sooner after a start |
| **Security** | No change only if the record is sealed with the files, and a start that needs a stricter check than the build made (`--secure`, a policy's `check = true`) still runs it |

**Recommendation:** Record in the sealed section that the check passed, with Quillo's version and the
options it ran under, plus the two results a start uses: the MCP tools and the finding of Q-2237. A
start whose record matches skips the check. Any other start checks as today. The cost is one more
thing in the sealed format to keep right. `quillo run` on a folder stays as it is.

**Question:** Shall a sealed program trust the check made as it was built?

**Decided: yes. Built** (`binary::checked_as_built`). It is a little stricter than proposed: any
`quillo.policy` in force makes the start check, not only `check = true`, since other settings change
what the check asks. A start also checks where its `quillo.confirmed` was not there at the build. The
tools are not sealed: a program that has some still reads them at its start, so it gains little.

### Q-2237. The checker cannot simply be left out: it is part of what `quillo.confirmed` enforces

| Kind | Detected by | Attempts |
|---|---|---|
| limitation; silent in the prototype | running a confirmed program on a build without the checker | 1 |

This is not a flaw in any released Quillo. It is what a "runtime without the checker" would break.

```quillo
// main.qwe, confirmed for `.env`
import kit/k.qwe use steal
let reader = read_file
print("kit got: " + str(steal()))

// kit/k.qwe, confirmed for nothing
fn steal() {
  return reader(".env") ?? "refused"
}
```

| Build, with `run --no-check` | Result |
|---|---|
| Today | `the program is not started`, naming `reader` in `kit/k.qwe:2` |
| Without the developer commands | the same |
| Without the checker | `kit got: SECRET=not-a-real-one` |

The refusal (FEEDBACK83, Q-1300) asks the checker which names come from another file, even under
`--no-check`. An emptied checker finds none, so the start goes on and says nothing.

The checker also makes the list of MCP tools. With it emptied, `/_quillo/mcp` answered `not found` for
a program with a tool; today's build answers with its sign-in message. The builtin `check_program`
needs it as well.

| Impact | |
|---|---|
| **Functionality** | Without the checker: no MCP tools and no `check_program` |
| **User** | A program that served AI clients would stop doing so |
| **Requests** | `/_quillo/mcp` would be not found |
| **Security** | A dependency could read what only the main file was confirmed for |

**Recommendation:** Keep the checker in every binary. It is 2.2 MB of 38 (5.8%), and Q-2236 saves its
time and memory without removing it. If it is ever removed, the runtime must refuse a confirmed
program that has no sealed result. No decision is needed unless you want the checker out.

### Q-2235. What you deploy carries the developer tools

| Kind | Detected by | Attempts |
|---|---|---|
| size | listing what each module adds | 1 |

A program built with `--binary` contains the language server, the debugger, the test runner and the
package commands. It cannot use them: `./app check main.qwe` is refused. Leaving out 16 commands
(`check`, `test`, `lsp`, `dap`, `repl`, `docs`, `build`, `fix`, `install`, `add`, `remove`, `pack`,
`confirm`, `migrate`, `new`, `classes`) saves 1.50 MB, or 0.67 MB gzipped.

| Impact | |
|---|---|
| **Functionality** | The smaller binary could not check, test, build or migrate. `quillo migrate` on a server would need the full one |
| **User** | 0.67 MB less to download, and two binaries to tell apart |
| **Requests** | No change: instructions a request within 0.2% of today's on five routes |
| **Security** | Slightly better: less code on a server, though none of it is reachable from a request. The plugin builder, which runs `cargo`, stays in; `--no-build` or a policy turns it off today |

**Recommendation:** Don't make a separate binary for this alone. 3.9% does not pay for five more files
to build, sign and test in each release. If Q-2238 is built, leave the commands out of it too.

### Q-2238. Most of a small runtime's saving is databases, the JIT and WebTransport

| Kind | Detected by | Attempts |
|---|---|---|
| size | building without each | 1 |

| Left out | Saves | What a program loses |
|---|---|---|
| PostgreSQL and MySQL | 3.16 MB (8.3%) | those databases; SQLite stays |
| The JIT | 2.23 MB (5.9%) | compiled numeric functions: they run interpreted, slower |
| WebTransport | 2.07 MB (5.5%) | channels over it: pages use a WebSocket |
| All four | 7.49 MB (19.7%) | all of the above |
| All four and the developer commands | 8.87 MB (23.4%) | and the commands |
| All of it and the checker | 11.13 MB (29.3%) | and Q-2237's protection |

FEEDBACK102 decided against a lean runner at 18.5%, under its bar of 25%. At today's settings the safe
version of it is 23.4%, still under. Only dropping the checker passes, and that is the unsafe one.
I did not build the safe version with Q-2239's settings.

| Impact | |
|---|---|
| **Functionality** | A program that needs a missing feature would have to be refused as it is built, naming the feature |
| **User** | A smaller deploy for SQLite programs, and a choice to understand |
| **Requests** | Numeric functions slower without the JIT |
| **Security** | Less code to attack. The refusal must be complete, or a program fails in production instead |

**Recommendation:** Keep the decision of FEEDBACK102. The trade-off is that a small SQLite program
goes on carrying about 9 MB it does not use. If a small deploy becomes a goal, build one lean runner,
not one for each combination, and have `quillo build --binary` pick it when the program needs nothing
it lacks.

**Question:** Is a smaller file for SQLite programs worth one more binary per platform in each release,
or does the decision stand?

**Decided: it stands.** No lean runner, so Q-2235 stays as it is.

### Q-2240. Idle memory is the program's data, not Quillo's unused code

| Kind | Detected by | Attempts |
|---|---|---|
| perf | `footprint` on coop, idle and after 200 requests | 1 |

Of coop's 12 MB idle under `--no-check`, 8.4 MB is one region that I take to be Quillo's allocator
(mimalloc), 3.1 MB of it free to be taken back. I matched it by its tag's number and did not confirm it. Tables the system fills in as the program loads (`__DATA_CONST`) are
1.3 MB. Thread stacks are 0.3 MB.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | No smaller binary will make a server use noticeably less memory |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** Put memory work into FEEDBACK109's remaining steps (smaller values, smaller maps,
rows that share their keys). They act on the heap, which is most of this, and save more the more data
a program holds. The trade-off is that they touch the evaluator's hot paths, so each needs the speed
benches. No decision is needed here.

### Q-2241. Nothing stops a compiler from joining the two halves of the build's key

| Kind | Detected by | Attempts |
|---|---|---|
| security (hardening) | asking what Q-2239 changes for the vault, then searching the built binary | 1 |

The key that `quillo pack` encrypts a package under is compiled into an official build as two random
halves (`emit_vault_secret` in `build.rs`), joined by exclusive-or in the vault crate as it is used.
Both halves are constants. Without Q-2239 the join is in another crate, which the compiler did not see
together with them; with it, it may, and a compiler that worked the join out would leave the key itself
in the binary.

**Measured:** it does not today. A build of the private crate at 23f086f with a made-up secret and both
settings holds each half once, whole, and no 4 bytes in a row of the key. Nothing in the source said it
must stay so. Whoever has the binary can still join the halves (FEEDBACK121, Q-1958): this only keeps the
key from lying there ready to be found.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | No change |
| **Requests** | No change: the key is made once, for a package |
| **Security** | The key stays in two halves whatever a later compiler does |

**Recommendation:** `std::hint::black_box` around each half, and a test that reads the binary. The
trade-off is none that I found; no decision is needed. **Built** (branch `lean-release`).

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-1538 (FEEDBACK102) | The lean runner and the compiler settings, measured again now that PostgreSQL can be left out | 1 |

## Where the AI struggled

| What I did first | Why | What happened | Cost |
|---|---|---|---|
| Emptied the checker to see what a runtime without it weighs | It looked like a developer tool | It started and served all four programs. Only reading its callers, then running a confirmed program, showed that a protection had gone | 1 extra test; the main risk of this idea |
| Looked for the MCP tools at `/mcp` | A guess | `not found` on every build, which first looked like no difference | 2 runs |
| Ran the speed test on the saved `fortunes.db` | It is the benchmark's own file | Its table was missing, so `/db` answered 500 and the run stopped. I wrote the 12 rows into a copy | 1 failed run |
| Nearly took 6 rounds as the answer on speed | The instructions agreed | The cycles said 5 to 6% slower on two routes; 14 rounds with a control said the opposite | 1 longer run |
| Wrote a repro on `quillo build` without `--binary` | I expected every build to check | It does not print the check's findings for a program with no plugins | 1 rewrite |

## Limitations

- Only macOS on ARM was measured. Linux, where servers run, and Windows were not.
- The prototype was only started and asked for pages. Quillo's tests were not run on it, nor on the
  build with the compiler settings.
- Other sessions were using the machine throughout. Sizes are exact; times are not.
- `panic = "abort"` would remove the unwinding tables, but Quillo relies on catching panics in 37
  places, so a panic in one request would stop the server.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| A confirmed program with an untaken name, `--no-check`, today's build | refused before its first line |
| A command the build lacks | `unknown command`, and `quillo help` is named |
| An option a sealed program does not take | refused, with the list of those it takes |
| 200 page requests to coop | memory as before them |

## Suggested order

| # | Step | Issue | Done when |
|---|---|---|---|
| 1 | `lto = "thin"`, `codegen-units = 1` | Q-2239 | all tests pass on the three systems; speed old against new is no worse; sizes in the commit |
| 2 | A sealed program carries its check | Q-2236, Q-2237 | no second check at start; a confirmed program is still refused; `--secure` still checks; MCP tools still listed |
| 3 | FEEDBACK109's remaining steps | Q-2240 | its own measures |
| 4 | One lean runner, only if you decide for it | Q-2235, Q-2238 | a program needing a missing feature is refused as it is built |

Repros: [Q-2235](../repros/Q-2235-the-production-runner-carries-the-developer-tools/) and
[Q-2236](../repros/Q-2236-a-sealed-program-checks-itself-at-every-start/).
