# Study: `quillo build` with tree shaking, for the browser and as one binary

| | |
|---|---|
| App | None of its own: a design request from the user, 2026-11-30: "create study about quillo build with tree shaking", then "and quillo build to binary with tree sharing" (read as shaking; Part B). Measured on three small programs written for this study (a static page, a counter, a todo form) and ten programs of `~/dev/quillo-examples` |
| Quillo | `quillo 0.8.19 (29bbd52, 2026-11-30)`, `target/release/quillo`. Read: `src/client.rs` (`runtime_file`, `runtime_from`, `shake_split`, `units_of`, `names_in`, `compact_js`, `bundle_for_states_with_chunks`), `src/client/runtime.js`, `src/main.rs` (`build`), `src/native.rs` (`build_all`), `book/chapters/31-routes.md`, `53-rust.md`, `61-running-quillo.md`, `72-appendix-not-built-yet.md`, `feedback/reports/FEEDBACK59.md`; for Part B `src/embed.rs`, `src/mobile.rs` (`sync`), `src/desktop.rs`, `src/confirm.rs`, `Cargo.toml`, `.github/workflows/release.yml` |
| Model | Claude (Opus 5.5, `claude-opus-5-5`) |
| Tested with | Pages fetched from `quillo run`; runtime coverage from headless Chrome (`tests/browser/run.js` with `QUILLO_RUNTIME_COVERAGE`); a scope-aware model of the shaker (acorn 8.14.0 and eslint-scope 8.2.0, in a scratch folder only); `bun build --minify` as a reference minifier; for Part B, `strip`, `size -m`, `nm`, `codesign` on a copy of the binary, a payload appended to it, and a release build with `--no-default-features` in a scratch target folder. The scripts are kept in `.git/wip/feedback102/`. Nothing in the code was changed |

Numbers Q-1530 to Q-1534 (Part A, the browser) and Q-1535 to Q-1541 (Part B, one binary).

**Decided (the user, 2026-12-01):** "drop the client tree shaking first and proceed with binary recomendation". Part A is deferred: Q-1530 to Q-1534 stay open, with questions 1 to 4. Part B is built as recommended, so questions 5 to 9 are decided as their recommendations say. Status: Q-1535 to Q-1541 built on branch `binary` (`src/binary.rs`, `tests/feedback102.rs`), see `feedback/INDEX.md`. Decisions made while building, for the user to confirm before a release, are in `.git/wip/feedback102/DECISIONS.md` (D1 to D4: written paths never carried, a file outside the folder refused, the section's name, how the binary runs `quillo run`).

**Found while building, beyond the study:** a runner from before `--binary` (every release up to 0.8.20) cannot start a program inside it, so `--target` works from the first release that has it; such a runner is refused at build, by a marker every new `quillo` carries. On macOS arm64 the output passes `codesign -v` (an appended payload did not). Speed: the same per request (text 38,160 against 38,146 instructions, fortunes 77,840 against 77,821); a start of `quillo run` of `print(0)` takes 1.2% more instructions (55.2M to 55.9M), a codegen effect of the new library code, not work it does (an empty module costs nothing; without libsui it is the same 1.2%).

# Part A: the browser

## The answer

**Quillo already shakes the browser runtime, at every program load. What it lacks is precision and an output on disk. Precision is the cheap win: for a small island the runtime gets 62% smaller (gzip, measured), and real apps get an estimated 13% to 20% smaller. `quillo build` should write what `quillo run` would make, never different code.**

What happens today, measured:

- `quillo build main.qwe` builds only the `.qwer` Rust files (`native::build_all`). Nothing for the browser is written to disk. The book's appendix lists "`quillo build` making a program's `build` declarations ahead of time" as not built.
- At load, `runtime_from` cuts `runtime.js` (11,685 lines, 1,093 top-level units) and keeps the units the compiled program names, plus what those name (`shake_split`). The code only a failure runs (Q-1380) and the devtools bridge are split into files of their own. Each page gets a bundle of only its components, and a component of 2 KB or more that the page shows later becomes a lazy chunk.
- The shaker matches **words**, not references (`names_in`). A local variable, a parameter or an object key with the same name as a top-level unit keeps that unit, and everything it names.

| Program | Runtime file today (raw / gzip) | Lines of it that ran in Chrome¹ |
|---|---|---|
| a static page | none (no script) | — |
| counter (one `state`, one button) | 51,971 / 17,752 | 21.2% (277 of 1,306) |
| todo form (`server fn`, list, input) | 87,023 / 28,565 | — |
| examples: reactive_demo | 71,718 | — |
| examples: layout, media, compose | 93,179 to 94,700 | — |
| examples: life | 101,892 | 41.0% |
| examples: notes | 104,357 / 34,175 | 41.0% |
| examples: virtual | 115,124 | — |
| examples: spa | 123,650 / 40,440 | 28.5% |
| examples: storm | 125,370 | 50.9% |

¹ Load, a hover, and up to three button clicks. Code that did not run is not necessarily unneeded: spa's never-run lines include live data, `navigate` and `rpcSend`, which the program uses later. This column is an upper bound on what lazy loading could save, not on what shaking can remove.

What a more precise shaker and a minifier would give, measured on the same programs:

| | Counter (gzip) | notes (gzip) | spa (gzip) |
|---|---|---|---|
| Today | 17,752 | 34,175 | 40,440 |
| Scope-aware shaking (Q-1530) | 10,048² | −7.8% of source | −0.7% of source |
| Names mangled (Q-1533), as `bun build --minify` | 15,648 (−11.9%) | 30,011 (−12.2%) | 35,319 (−12.7%) |
| Both | **6,715 (−62%)**, works in Chrome | not run | not run |

² Without compaction, so this number is an upper bound. With the runtime cut this way, the counter booted in Chrome, three clicks showed 3, and no errors were logged. Minified after that, it gave the same result.

**My recommendation:** in this order: make the shaker follow references, using a graph made when Quillo itself is built (Q-1530); mangle local names in the runtime at the same time (Q-1533); let `quillo build` write the client files and a manifest that `quillo run` serves from (Q-1534, which also closes FEEDBACK59's Q-909); then split the runtime into a core and feature parts (Q-1531). The two parts that need the server's help (Q-1532) come last.

## What "tree shaking" covers here, and what it does not

| Area | In this study | Why |
|---|---|---|
| The browser runtime (`runtime.js`) | yes | It is most of what a page downloads: 52 to 125 KB, against bundles of 0.9 to 14.5 KB |
| A page's own bundle | yes, already per page | Already only the page's components, with lazy chunks; nothing new found |
| Third-party `client "..."` libraries | no | They are whole UMD files from a CDN. Shaking them needs a bundler over their source, or a service like esm.sh's `?exports=` (an outside dependency for every page). Not proposed |
| The server | no | The server is one binary. An unused builtin costs nothing per request, and `.qwer` libraries already go through rustc's dead-code removal |
| CSS | no | `quillo classes` already lists the classes the markup writes, for purge tools, and a component's styles ship only with that component. Not measured |
| An outside tool (esbuild, bun, terser) at `quillo build` | rejected | Quillo is one binary and deploys need no Node. bun was used only to measure what is possible |

## New issues

### Q-1530. The runtime shaker keeps units named by words that are not references to them

| Kind | Detected by | Attempts |
|---|---|---|
| size, performance | a scope-aware model of `shake_split`, checked against what Quillo serves | 0 |

`names_in` (`src/client.rs`) gives every identifier that does not follow a `.`, so a unit is kept whenever any kept unit has the same word in it: a `const`, a parameter, a destructured name, an object key. The model reproduces Quillo's choice exactly enough to trust it (237 units for the counter, against 238 in the file Quillo serves). With references resolved by scope, there are **207 such false edges, to 68 names**: `own`×15, `sub`×11, `neg`×8, `M`×8, `put`×7, `back`×7, `live`×7, `div`×6, `link`×6, `add`×5, `run`×5 and more.

One of them costs the counter most of its runtime. `numText` has a local `const [whole, part = ""] = ...`. The word `part` keeps the top-level function `part`, then `frag`, `dyn`, `dynApply`, `morph`, `setProp` (8.6 KB), `fire`, `runCalc`, `imeHear` and others: the whole list-diffing engine, for a button that shows a number.

| Program | Units kept, by word (today) | Units kept, by reference | Source bytes saved |
|---|---|---|---|
| counter | 237 | 102 | **68.0%** |
| todo form | 373 | 345 | 7.1% |
| notes | 428 | 394 | 7.8% |
| compose | 409 | 383 | 8.8% |
| media | 389 | 364 | 6.5% |
| layout | 419 | 407 | 1.9% |
| life | 449 | 443 | 1.1% |
| virtual | 484 | 478 | 1.0% |
| spa | 516 | 508 | 0.7% |
| reactive_demo | 339 | 334 | 0.6% |
| storm | 524 | 517 | 0.5% |

| Impact | |
|---|---|
| **Functionality** | No change: the same code runs, with less code around it. The counter on the cut runtime behaves the same in Chrome |
| **User** | A page with small islands (a like button, a counter, a menu) loads about half the script: 17.7 KB → 10.0 KB gzip for the counter, before compaction. Real apps gain 0.5% to 9% |
| **Requests** | The same requests, smaller. If the graph is made when Quillo is built (below), each program load also skips cutting and scanning 600 KB of runtime: `units_of` alone is about 1.1 million instructions (its own comment, 0.8.10 benchmark) |
| **Security** | No change. A missed reference would mean a `ReferenceError` in the browser, not a leak. The one name looked up at run time, `B[name]` in `field` (runtime.js:1145), is safe: the compiler passes the builtin itself as the third argument (`W.fieldp(v,"upper",B.upper)`), so the shaker sees it; checked with `{s.upper} {xs.sort}` |

There are two ways to fix it:

- **A. A graph made when Quillo is built** *(recommended)*. A script, Node with acorn like the other browser tools, writes `src/client/runtime.graph`: each unit's name, its byte range, and the top-level names it really references. `build.rs` embeds it. A test fails when the graph's hash does not match `runtime.js`, with the command that remakes it. At load, `shake_split` walks the graph and no longer scans the runtime. The program side needs no scan either: the compiler knows every `W.x`/`B.x` it writes and can list them.
- **B. Rename the 68 locals, and guard against new ones.** This needs no new tool, but the guard has to see scopes to be right. Without them it raises false alarms (a rename asked for no reason) or misses some.

Edge tests: the counter, a component with `{x.upper}` (the `fb` path), a page with a failure (recovery file still complete, see below), `@mount`, devtools on, `--watch` (development bundles take the runtime as written, unchanged), `QUILLO_RUNTIME_COVERAGE` (still `//@rt` lines), and the whole `tests/browser` suite on the new shaker. Runtime coverage stays at 99.50%.

Watch out: the recovery file's `RecWith = () => ({ ... })` lists names it borrows from the main file. Under a finer shaker, more of those stay out of the main file, so the recovery file must carry them itself. `lazy_module` already computes "what `keep` needs that `main` does not hold"; it must run on the new graph too.

### Q-1531. Every page gets the runtime the whole program needs

| Kind | Detected by | Attempts |
|---|---|---|
| size | `quillo run` on notes.qwe with the counter added at `/counter` | 0 |

The runtime file is one per program (`runtime_from`, made from `program_text` of every component), so every page shares one cached file. The cost is that a small page pays for the biggest one:

| The counter page | Runtime file |
|---|---|
| alone (counter.qwe) | 51,971 bytes |
| in the same program as the notes app | **105,312 bytes** |

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A landing page with one island in a site that also has an admin app downloads the admin's runtime: double here, more on a bigger site. Later pages are already in the cache, which is the good part of today's design |
| **Requests** | A page would load one or two more files (the core, and the feature parts its components need) where it loads one today, and they stay cached across pages as today |
| **Security** | No change |

**Suggestion:** a core, and feature parts. The core holds the units every component needs. The rest is grouped by the set of components that needs it, the way a bundler splits shared chunks: a group under 4 KB goes back into the core, and a page loads at most three parts. Each part is hashed and kept for good, like `/_quillo/r/`. Components are known at load, so this needs no `quillo build`, but Q-1534 makes it testable ahead of time.

Good about today's design, and lost in part: one file, one request, perfect cache sharing. With the 4 KB floor and the cap of three parts, a site whose pages all use the same features still gets one file.

### Q-1532. Code for rare data is kept in every page, though the server knows whether a page needs it

| Kind | Detected by | Attempts |
|---|---|---|
| size | runtime coverage in Chrome, five programs | 0 |

Some units are kept because a kept unit *could* meet a rare value. The clearest is `jsonShape` (82 lines). It keeps the order of a map whose keys look like array indexes in the state the server sends. It was kept in all five programs measured and ran in none. With it come `jsonWalk`, `numKey`, `keyOrder` and `parseNums`, about 9 KB of source in all (counted from the source, not measured as bytes sent). They run while the page boots, so they cannot be fetched lazily the way the recovery code is.

The server writes that state (`data-s`, `data-p`), so it knows whether a page holds such a map, a decimal, money or a big integer. A page whose data has none could leave that code out. Arithmetic is different: an `int` can overflow into a big integer in the browser at any time, so `bigArith` must stay wherever `W.add` is.

| Impact | |
|---|---|
| **Functionality** | No change, provided that whatever can arrive later (a `server fn` answer or live data that holds a decimal) also brings the part. Otherwise a value arrives with no code to read it. This is the risk, and why this issue comes last |
| **User** | A few KB less on pages whose data is plain. Estimated, not measured |
| **Requests** | Unknown until built: possibly one more small part on pages with rare data |
| **Security** | No change |

**Suggestion:** do not build this until Q-1530 and Q-1531 are in. Then measure the gain on the kit before deciding. If it is under 3% gzip on real apps, drop it.

### Q-1533. The runtime is compacted but its local names are not shortened

| Kind | Detected by | Attempts |
|---|---|---|
| size | `bun build --minify` on the runtime files Quillo serves | 0 |

`compact_js` removes comments and spaces. Local names inside functions stay as written (`claimText`, `inst`, `changed`). A minifier that shortens them saves 11.9% to 12.7% gzip, and the minified runtime still ran the counter in Chrome.

| Impact | |
|---|---|
| **Functionality** | No change. Only names local to a function are shortened. Top-level unit names stay, because `QW.rt = { ... }` and the bundles use them |
| **User** | About 12% less script on every page with a component |
| **Requests** | Smaller. No cost per request or per load if it is done when Quillo is built (with Q-1530's graph); done at load, it would cost every start, and the speed rule forbids that |
| **Security** | No change |

**Suggestion:** shorten local names when Quillo is built, with the same script as Q-1530's graph. `QUILLO_RUNTIME_COVERAGE` and development bundles keep the runtime as written, as they do today. Error messages are unaffected because they are strings.

### Q-1534. `quillo build` writes nothing for the browser, so the bundles exist only inside the process that made them

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | reading `main.rs` and `native::build_all`; FEEDBACK59's Q-909 | 0 |

Bundles are made at load or at a page's first render, and kept in memory. As FEEDBACK59 measured (Q-909, still open), a second instance asked for a bundle it has not made answers with the whole program's bundle: 111,756 bytes instead of 678. There is no file a CDN or a static host can take ahead of time, no list of what each page sends, and no way to fail a CI build when a page grows past a budget.

| Impact | |
|---|---|
| **Functionality** | `quillo build main.qwe` also writes `.quillo/client/`: the runtime file (and Q-1531's parts), the recovery and devtools files, each known page's bundle and lazy chunks, and `manifest.json` (Quillo's version and commit, a hash of the program's sources, each route and the files it loads). `quillo run` serves from it when the manifest matches. If it does not match, it says so in one line and makes them as today. The rule: **what `quillo build` writes is byte for byte what `quillo run` would make**. It is a cache, never a second compiler |
| **User** | `quillo build` prints a table, one row per route: script bytes raw and gzip, and the files loaded. `--max-js 30k` fails the build when a page loads more. "Why is my page big" gets an answer before deploying |
| **Requests** | Every instance knows every bundle from its first request (closes Q-909). The files can go to an asset host as they are (FEEDBACK59 Part C). The first page after a start no longer waits for its bundle to be made |
| **Security** | The manifest names only public files that are already served. A stale `.quillo/client/` is never served, because of the hash check. With `--no-build`, a manifest that does not match is an error rather than a rebuild, as `.quillo/plugins.lock` is for `.qwer` files |

**Suggestion:** pages are found from the routes whose answer shows components. A route that shows different components by data (a page that picks a component at run time) gets its other bundles made at run as today, and the table marks it "made at first request". `build` declarations ahead of time (the appendix item) can join the same command later. They are a separate feature and not part of this study.

Edge tests: build, then run with the same sources (every bundle served from disk, none made); build, edit one component, run (one line said, made as today); `--no-build` with a stale manifest (error naming the changed file); two instances behind one address answering the same bundle hash; `--base /app`; a program with `offline` routes (the worker's list matches the manifest); a program with no components (no `.quillo/client/` at all); `--max-js` just under and just over.

# Part B: `quillo build --binary`, one file to deploy

## The answer

**This can be built without a new compiler. `quillo build main.qwe --binary` copies a Quillo binary that the release already ships, puts the program inside it, and on start unpacks the program into a folder and runs it as `quillo run` would. Phone apps already work this way (`mobile::sync`). Shaking applies to two things. The program's files are shaken exactly, keeping only what the program reaches, a list `quillo confirm` already makes. Quillo's own code can only be shaken by choosing between binaries built with fewer Cargo features, because only the Rust compiler can remove machine code.**

What happens today:

- Deploying is several things: the `quillo` binary, the program's folder, `.quillo/native/` with `.quillo/plugins.lock` for Rust files, and `site.env` (book: `54-hosting.md`, `55-shared-hosting.md`).
- `quillo app` (`desktop.rs`) and the phone builds (`embed.rs`, `mobile.rs`) run a program inside another process, but they still read it from a folder. Nothing packs a program into one file.
- Every release binary has every feature, `--features vault` included (`release.yml`). `Cargo.toml` has no `[profile.release]`: no `strip`, no LTO, 16 codegen units.

Measured on `target/release/quillo` (macOS arm64, built from the working tree; it says 0.8.20 at 29bbd52):

| | Bytes | |
|---|---|---|
| The binary as built | 41,055,712 | |
| After `strip` | 33,030,504 | **−19.5%**, with no rebuild |
| After `strip`, gzip -9 (what a download weighs) | 14,391,154 | |
| Machine code (`__text`) | 22,550,716 | about 47% of it is Quillo's own code, by a rough count of symbols (`nm`); the rest is the dependencies |
| Unwind tables (`__eh_frame`, `__gcc_except_tab`) | 3,681,252 | needed while Quillo catches panics |
| Read-only data (`__const`, both segments) | 5,015,168 | runtime.js, time zones, certificate roots, Unicode tables |
| Built with `--no-default-features` (no `mysql`, `jit`, `realtime`), stripped | 26,919,240 | **−18.5%** against the stripped full binary (gzip 11,847,215, −17.7%); together with `strip`, −34.4% against the binary as built. Release build in 1 min 32 s on 10 cores. The tree had moved on to 0c5c001 by then, so the two builds are a few commits apart |

Appending a 1 MB payload to a copy of the binary, measured on macOS arm64:

| | Result |
|---|---|
| The appended binary runs | yes: `quillo version` answers, exit 0 |
| `codesign -v` (strict validation) | **fails**: "main executable failed strict validation" |
| `codesign -s - -f` (sign again, ad hoc) | **fails** the same way; the binary still runs on this machine |

So on a Mac, data appended to the end of the file can run where it was made, but can't be signed with a Developer ID or notarized, and a downloaded copy would be stopped by Gatekeeper. The program has to go into a Mach-O section of its own instead.

**My recommendation:** build `--binary` on the binaries a release already ships ("runners"). Shake the program's files by what it reaches. Put the program in a section of its own on every system. Add `strip = true` to the release profile now. Don't add a lean runner yet: it saves 18.5% (measured), under the quarter that would justify five more release files.

## How it would work

```
quillo build main.qwe --binary -o shop             # this machine's system
quillo build main.qwe --binary --target linux-x86_64 -o shop
./shop                                               # = quillo run main.qwe, with the options given at build
./shop --port 9000                                   # run's options still work
```

1. `quillo build` does what it does today (`.qwer` files, and Part A's `.quillo/client/`), then collects the program's files (Q-1536).
2. It takes a runner: itself for its own system, or the release's binary for `--target`, downloaded once into `~/.cache/quillo/runners/` and checked against the release's SHA-256 list (Q-1540). A runner of a different Quillo version than the one building is refused, since the client files and the payload format belong to one version.
3. It writes the runner with the program in a section of its own (Q-1537): an archive of the files, the options given at build (`--port`, `--workers`...), and the archive's SHA-256.
4. On start, the binary finds its section. If the section is absent, it is plain `quillo`. If present, it unpacks the program when the folder's hash differs (Q-1539), then runs it as `quillo run` does, with the same policy layers from the machine (FEEDBACK82). A host's provider policy is never loosened by what is inside the binary.

## New issues

### Q-1535. A program can't be deployed as one file

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | reading `main.rs`, `release.yml` and the hosting chapters | 0 |

| Impact | |
|---|---|
| **Functionality** | New: `quillo build --binary`. Nothing else changes, and `quillo run` is the same |
| **User** | One file to copy and start (`scp shop server: && ./shop`), with no Quillo install, no folder to keep in step with the binary, and no `.quillo/` to remember. A desktop app (`quillo app` inside it) and a CLI tool (`quillo run` of a program with no routes) become possible later the same way |
| **Requests** | No change once started. The first start after a new build unpacks the program: time not measured, and expected to be small next to loading the program |
| **Security** | The program can't be changed beside the binary without the hash catching it (Q-1539). The binary is as trusted as whoever built it: the same as a program folder today |

### Q-1536. What goes inside: only the files the program reaches

| Kind | Detected by | Attempts |
|---|---|---|
| design | reading `confirm.rs`, `modules.rs` | 0 |

This is shaking for the program. The archive holds:

- every `.qwe` file the main file takes (`import`), as `quillo confirm` reads them;
- the paths `quillo.confirmed` lists under `files` (read only), such as `public/` for `file("public/" + path)`;
- `.quillo/native/` and `plugins.lock` for this target, and `.qwep` paid packages, still encrypted (FEEDBACK100);
- Part A's `.quillo/client/`, so the first page needs no compile;
- `app.toml`, and the program's `policy` file if it has one.

It never holds `.git`, tests, `.env`, `site.env`, or any file the program does not reach. Secrets come from the environment where it runs, as FEEDBACK100's Q-1516 rule says for license keys. Paths listed under `writes` hold data, and their files are copied only when missing (Q-1539).

A path built at run time (`read_file(name)`) can't be known at build. When the program has one and `quillo.confirmed` does not cover it, `--binary` stops and names the call, the same way `quillo confirm` names it today.

| Impact | |
|---|---|
| **Functionality** | A file the program reaches but that is not listed is missing in the binary. The stop at build prevents this, rather than a failure in production |
| **User** | A smaller file than zipping the folder, and no secret baked in by mistake. Programs without `quillo.confirmed` need one first, if they build paths at run time |
| **Requests** | No change |
| **Security** | Better than copying a folder: `.env` and data that is not listed can't travel with it |

### Q-1537. On a Mac, data appended to a binary can't be signed

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | `codesign` on a copy of the binary with 1 MB appended (measured above) | 1 |

**Suggestion:** a section of its own on every system: `__QUILLO,__app` in Mach-O, a resource in PE (Windows) and a note or section in ELF (Linux). Then sign ad hoc on macOS, so the binary runs, and let the developer sign it with their own Developer ID afterwards. Deno's `libsui` crate does this for `deno compile` on all three systems and handles the Mac signature. It is the first thing to try, but it has not been tried here. Linux would accept appended data, and Windows was not tested.

| Impact | |
|---|---|
| **Functionality** | The same program inside on every system |
| **User** | A Mac binary that can be signed and notarized and passes Gatekeeper once the developer signs it. Without this, only the machine that built it runs it |
| **Requests** | No change |
| **Security** | Signing becomes possible, which the appended form rules out on a Mac |

### Q-1538. Quillo's own code: smaller only by building it with fewer features

| Kind | Detected by | Attempts |
|---|---|---|
| size | `strip`, `size -m`, a release build with `--no-default-features` | 1 |

Machine code can't be shaken after linking. The ways to make the binary smaller are:

| Way | Saves | Cost |
|---|---|---|
| `strip = true` in `[profile.release]` | 19.5% (measured) | panics show addresses instead of function names in backtraces; Quillo's own error messages are unchanged |
| `lto = "thin"`, `codegen-units = 1` | not measured | a much longer release build; the speed rule requires a benchmark (it often makes Quillo faster, but that must be shown) |
| A lean runner without `mysql`, `jit`, `realtime` | 18.5% after `strip` (measured) | one more binary per target in each release (5 more files). `jit` and `realtime` are only speed and transport: a program runs without them (pages fall back to WebSocket). `mysql` is needed only by a program that connects to MySQL, which `quillo check` can see from `db.connect` |
| Making more always-on dependencies optional (Postgres, SQLite, `image`, HTTP/2 and HTTP/3) | not measured | as many runners as combinations; each feature off must be tested. Not proposed |
| Building Quillo from source for each program with only the features it uses | the most | **rejected**: it needs Rust and Quillo's source on the building machine, takes minutes per target, and can't link the closed `quillo-vault` (FEEDBACK100), so paid packages would no longer open |

| Impact | |
|---|---|
| **Functionality** | `strip`: no change. Lean runner: a program that needs a missing feature is refused at build, naming the feature |
| **User** | A smaller download and deploy. 14.4 MB gzipped today |
| **Requests** | No change (`strip`); without `jit`, numeric functions run interpreted, which is slower |
| **Security** | No change. Less code in the lean runner, so less to attack, but that is not a reason by itself |

### Q-1539. Where the binary unpacks and writes

| Kind | Detected by | Attempts |
|---|---|---|
| design | reading `mobile.rs` (`sync`, `is_data`) | 0 |

The phone build already settled this: the program's files follow the bundle (a new build brings new code), and the files the program wrote stay (a database the program ships with is copied only when missing, never over the phone's copy). The binary does the same, in a folder beside it, `shop.data/` by default, or `--data DIR`. Relative paths (`db.open("app.db")`, uploads) land there as they do beside a program today.

- Unpacked code is made read-only for the account, and checked against the section's hash on every start (a few MB of SHA-256: about a millisecond, not measured). Code changed by hand is unpacked again, and the start says so.
- Never in `/tmp`, which other accounts share and a reboot clears.
- Two copies of the same binary started on one folder: the second waits for the first's unpack (a lock file), as `--instances` workers share one folder today.

| Impact | |
|---|---|
| **Functionality** | The same as running from a folder |
| **User** | Data survives a new binary, as it survives a new deploy today |
| **Requests** | No change |
| **Security** | Code can't be changed quietly beside the binary, and data is never overwritten by a build |

### Q-1540. Another system's binary, and Rust files

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | reading `native.rs`, `55-shared-hosting.md` | 0 |

A binary for another system (`--target linux-x86_64` on a Mac) needs that system's runner (downloaded and checked, see step 2) and, for a program with `.qwer` files, libraries built on that system. As today, they are built "on the same kind of machine" and brought in `.quillo/native/`. `--binary --target` takes them from there, and stops with today's message when they are missing. It never tries to cross-compile Rust.

| Impact | |
|---|---|
| **Functionality** | Programs without Rust files build for any of the five release targets from one machine |
| **User** | Build on a Mac, deploy to a Linux VPS, with no Quillo on the VPS |
| **Requests** | No change |
| **Security** | A runner is used only when its SHA-256 matches the release's list. The download comes from GitHub releases, and building offline works for this machine's system only |

### Q-1541. The source is readable inside the binary

| Kind | Detected by | Attempts |
|---|---|---|
| design | — | 0 |

The archive holds `.qwe` files as written. Anyone with the binary can read them, as they can read a folder deployed today. Paid packages stay encrypted (FEEDBACK100), and only their vendor's key opens them. Encrypting the rest would hide nothing from someone who runs the binary, since the binary itself must hold the key.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | Should be said plainly in the book: one binary is packaging, not protection |
| **Requests** | No change |
| **Security** | No new protection is claimed. That is why the book must say so |

## Plan in slices (Part B)

| # | Slice | Issues | Check |
|---|---|---|---|
| B1 | `strip = true` in `[profile.release]` | Q-1538 | release workflow green; sizes of the five assets before and after; a panic's message still readable |
| B2 | The section on macOS, Linux and Windows (try `libsui` first); `quillo` finds its own section | Q-1537 | the binary runs on all three CI systems; `codesign -v` passes on the Mac |
| B3 | The file list from `confirm`; refusing secrets and unknown paths | Q-1536 | a program with `read_file(name)` stops; `.env` never inside |
| B4 | Unpacking into `<name>.data/`, the hash check, data copied only when missing (`mobile::sync`) | Q-1539 | edit an unpacked file and start (unpacked again); a new build keeps `app.db` |
| B5 | `--target`: runners downloaded and checked; `.qwer` from `.quillo/native/` | Q-1540 | build for Linux on the Mac, run on the VPS's kind of machine |
| B6 | A lean runner: not now (18.5% measured, under 25%); measure again if Postgres, SQLite or `image` become optional | Q-1538 | sizes per target |

# For both parts

## What changes besides the compiler

- **Book:** `61-running-quillo.md` (`quillo build` now builds the client too; the table it prints; `--max-js`), `53-rust.md` and `54-hosting.md` (what to deploy: `.quillo/client/` beside `.quillo/native/`), `21-components.md` (what a page downloads, in a few lines), `72-appendix-not-built-yet.md` (unchanged: `build` declarations still not ahead of time). Then `assemble.py`.
- **Website:** the hosting guide and `llms.txt` / `llms-full.txt` at release; the coverage page shows the same runtime.js lines (the graph and mangling do not change what is counted).
- **Tests:** new tests only; no existing test should need a change, since the code that runs is the same. Size tests take a ratio against today's file, not a fixed byte count, because the runtime grows with every release.
- **Speed:** Q-1530 and Q-1533 move work from every program load to Quillo's own build, so a start should get faster. Measure `quillo run` to the first page with old and new binaries, and the full kit's bundle sizes, and put the numbers in the commit.

## Plan in slices (Part A)

| # | Slice | Issues | Check |
|---|---|---|---|
| 1 | `runtime.graph` script, embed, freshness test; `shake_split` walks the graph; the compiler lists its runtime names | Q-1530 | full `tests/browser`; runtime coverage 99.50%; sizes for the kit before and after |
| 2 | Shorten locals in the same script | Q-1533 | the same, plus `node --check` on the minified runtime (the existing test) |
| 3 | `.quillo/client/` + manifest + table + `--max-js`; `run` serves from it | Q-1534, Q-909 | the edge tests above; two instances |
| 4 | Core and feature parts | Q-1531 | a page's request count and bytes on the kit; the 4 KB floor |
| 5 | Measure, then build or drop | Q-1532 | kit gzip gain over 3%, or drop |

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| Matched units in the served file by their first line | The served runtime is compacted, so lines are joined | Compared without whitespace | 1 rerun |
| The first reachability model reached 313 units, not 238 | It read comment lines, and walked into `TOOLS_MOD` and `LAZY`, which the real shaker splits off | Skipped both; the model then matched Quillo's count | 2 reruns |
| The cut runtime failed with `RecAt is not defined` | The names the tail of the file sets were not in the seed | Seeded the four tail names, not the recovery file's `with` list (which Quillo computes after shaking) | 2 reruns |
| Counted crate sizes from `nm` symbols | No `cargo-bloat` installed, and generic code is named for the crate that uses it | Kept only the rough "about 47% is Quillo's own", and measured the features with a real build instead | 1 build (1 min 32 s) |

## Limitations

- The scope-aware runtime was run in Chrome for the counter only. For the other programs, only the sizes were computed. Slice 1 runs the whole browser suite before anything is claimed.
- The "Both" column was measured on the counter only. The 13% to 20% for real apps adds Q-1530's and Q-1533's separate numbers, and is an estimate.
- Coverage came from a light interaction (a hover and three clicks), not from using each app fully.
- The model's program seed was the page bundle, not the whole program's text. For these one-page programs that is the same set of components.
- Q-1532's 9 KB was counted from the source, not as bytes sent.
- No real CDN or second instance was run for Q-1534. Its "Requests" row relies on FEEDBACK59's measurement of Q-909.
- Part B: nothing was built. Only macOS arm64 was measured: the appended payload and `codesign` on a Mac, the sizes from this machine's build. Linux and Windows signing and sections were not tried, and neither was `libsui`.
- The unpack time and the per-start hash check (Q-1539) are estimates, not measured.
- The lean build and the full build are a few commits apart (29bbd52 and 0c5c001), which can move the 18.5% a little.

## Questions for the user

| # | Question | Recommendation |
|---|---|---|
| 1 | How should the shaker learn real references (Q-1530): a graph made by a Node script when `runtime.js` changes, checked by a test (A), or renaming the 68 locals with a guard (B)? | A: it is exact, and it removes the runtime scan from every start |
| 2 | Should the runtime be split into a core and feature parts (Q-1531), at the cost of one or two more requests on some pages? | Yes, with a 4 KB floor and at most three parts a page. If no: slices 1 to 3 still stand |
| 3 | When `.quillo/client/` matches, should `quillo run` serve from it on its own, or only with a flag (Q-1534)? | On its own, as `.quillo/plugins.lock` works today; `--no-build` makes a mismatch an error |
| 4 | Should `quillo build` take a size budget (`--max-js`), and should `quillo check` warn about a page over it? | `--max-js` on `quillo build` only; `check` stays about correctness |
| 5 | `--binary`: one runner per target (the release binary) plus `strip`, with no lean runner for now (Q-1538)? | Yes: the lean one saves 18.5% (measured), under the 25% bar for five more release files |
| 6 | Must a program whose paths are built at run time have `quillo.confirmed` before `--binary` (Q-1536)? | Yes: otherwise a file is missing only in production. A program with only fixed paths needs nothing |
| 7 | Where does the binary keep the program and its data (Q-1539)? | `<name>.data/` beside the binary, or `--data DIR`; never `/tmp` |
| 8 | Is it fine that the `.qwe` source is readable inside the binary (Q-1541)? | Yes, and the book says so: packaging, not protection. Paid packages stay encrypted |
| 9 | May `--target` download runners from the GitHub release, checked by SHA-256 (Q-1540)? | Yes; offline, only this machine's system |
