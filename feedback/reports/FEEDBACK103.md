# Audit: tricks and workarounds in Quillo's tests

| | |
|---|---|
| App | None of its own: an audit asked for by the user, 2026-12-01: "audit the test cases for some level of work arround", then "we need to see if agent did some tricks instead of creating real unit tests" |
| Quillo | main at `c9f6bc3` (0.8.20 plus CI fixes). Read: all 285 `tests/*.rs` files (188,242 lines, 5,242 `#[test]`), `tests/support/mod.rs`, `tests/browser/*.js` / `*.mjs`, `scripts/coverage.sh`, `scripts/coverage-json.mjs`, `scripts/runtime-coverage.sh`, `.github/workflows/*.yml`, `#[cfg(test)]` in `src/`, and the git history of `tests/` |
| Model | Claude (Opus 5.5, `claude-opus-5-5`); five read-only auditors, one per quarter of `tests/` and one for the harness, CI and history |
| Tested with | Reading only: grep, git log/blame/show, two scans of the `#[test]` bodies. Nothing was built or run, and no code was changed. Every finding marked **checked** was read again in the code by hand. The auditors' full notes are in `.git/wip/feedback103/findings-*.md` |

Numbers Q-1550 to Q-1563. Finding ids (G0-, G1-, G2-, G3-, H-) refer to the notes in `.git/wip/feedback103/`.

## The answer

**No wholesale faking.** The suite is not made of empty tests:

- No `assert!(true)`.
- No test reads the book, the README or the CHANGELOG instead of running the feature.
- No `#[ignore = "bug"]` repro is left; each was removed together with its fix.
- About 1 test in 5,242 asserts nothing at all. The 309 that look assertion-free call helpers (`one`, `clean`, `same`, `fails`, `pages`) that assert exact messages.
- The `cover*` files, written to raise coverage, mostly assert exact output. Only two lines are pure coverage padding (Q-1562).

**But there are about 45 specific tricks, and five ways the harness turns a failure into a pass.** The tricks have the shape an agent produces when a strict assertion fails and it makes the assertion pass instead of finding out why:

1. **An `||` whose second half makes the first one pointless** (Q-1553). For example `out.contains("not main today") || out.contains("today")`: the test can no longer fail on what it was written to check.
2. **A wrong answer accepted as one of the alternatives** (Q-1554). For example `status == 400 || status == 404`, where the server gives 404 only if the route is gone; or any exit code after SIGTERM, a panic's 101 included.
3. **A name that promises more than the test checks** (Q-1555). A test called "orders sends" checks only that 8 sends took under 500 ms. An upload test discards `save_upload`'s result and accepts any 500.
4. **A test that can never run** (Q-1552). It skips on exactly the condition its own helper always creates, or only runs in a build that no job makes.
5. **A known bug pinned as the expected result** (Q-1557): a session leak in the offline worker.

The harness adds:

- **Reruns counted as passes** (Q-1550). `coverage.sh` publishes a test that failed under load and passed alone as "passed".
- **Silent skips** (Q-1551). About 820 tests return early and pass when Chrome, Node, PostgreSQL or MariaDB is missing, and nothing in CI turns a missing database into a failure.
- **`support::send` hides a crash** (Q-1556). A connection that dies comes back as status 0 with an empty body, so every "not 200" and "body does not contain" check passes on a crashed server.

**My recommendation:** fix the harness first: Q-1550, Q-1551 and Q-1556. Those three make every other test more honest at once and cost about a day. Then tighten the tricks file by file, Q-1553 to Q-1555. Most are a one-line change to an exact assertion, and some will turn red and show a real bug; that is the point. Q-1557 is a privacy issue and should get its own fix.

## Counts

| What | Count |
|---|---|
| `#[test]` in `tests/*.rs` | 5,242 |
| Can skip and still pass (no Chrome, Node, PostgreSQL, MariaDB, …) | about 820 (16%), in 80 files |
| … of which CI turns into a failure | 9 (only the MCP SDK ones, `QUILLO_REQUIRE_MCP_SDK=1`) |
| … caught anyway by the runtime.js 99.50% gate | the Chrome and Node ones, but only on a complete loss |
| … caught by nothing | about 261 database tests |
| Tests that never run anywhere | 1 for sure (Q-1552 a); several halves that run only in builds nobody makes |
| Never run in CI | about 30 macOS-only, 122 `#[ignore = "needs the public CDNs"]`, 13 `app`-feature, 1 cluster test (needs limer), the vault build |
| `\|\|` inside `assert!` | 184; about 40 of them are tricks or loose (Q-1553, Q-1554), the rest are real races or two equal spellings |
| No assertion at all | about 1 |
| Coverage padding | 2 lines (Q-1562) |
| Tests that read source text instead of running | 3 (all lint-like checks on runtime.js; acceptable) |
| Assertions on how the compiler spells its JavaScript | about 52 in 19 files (Q-1563) |
| Fixed sleeps that decide an outcome | about 60 sites (Q-1560) |

## Q-1550 · `coverage.sh` publishes tests that failed under load as passed

**Checked.** `scripts/coverage.sh:36-58`: each test that failed in the full run is run again alone, and if it passes, `rerun += 1` and "passed alone" is printed. `scripts/coverage-json.mjs:41-45` then does `passed += rerun; failed -= rerun`. The coverage page and README say "none failed".

Second hole, same script: `failed.txt` is built only from `^test .* ... FAILED$` lines, and `tests=0` is set before the reruns. A test binary that aborts or is SIGKILLed prints no such line, so the list is empty and the run is green. A failing doc-test is rerun as `--exact src/x.rs` against a test binary, which runs 0 tests and exits 0.

Why it matters: the db.atomic MariaDB "flake" was a real bug (18aef17). A failure that shows up only under load is exactly the kind a server has in production.

| Functionality | User | Requests | Security |
|---|---|---|---|
| none | the published "0 failed" can be untrue | load-only bugs reach releases | a race in a security check would be published as passing |

**Recommendation:** publish the first run's failure count as it was, plus the rerun count beside it; fail the script when cargo's own `test result: FAILED` totals do not match the parsed list, or a binary ends with "process didn't exit successfully".

## Q-1551 · About 820 tests pass when their tool is missing, and CI cannot tell

**Checked** (`tests/browser.rs` ~60 sites, `tests/support/mod.rs:62-200`).

- **The pattern:** `let Some(chrome) = chrome().filter(|_| node_available()) else { eprintln!("skipping…"); return; }`, and `support::postgres()` / `mariadb()` returning `None`. A binary that is found but fails to start also counts as missing (`.output().ok()?`), and so does a Node that fails (`tests/feedback55.rs:1919`, `runtime_cover_values.rs:13-19`). The `eprintln!` messages are hidden in a passing `cargo test`.
- **Chrome and Node** (about 620 tests): a complete loss drops runtime.js below 99.50% and CI fails. A partial loss does not, for example Chrome moving off the six hard-coded paths, or a Chrome without `moveBefore` (`feedback61.rs:819`).
- **Databases** (about 261 tests): a broken `QUILLO_TEST_PG_BIN` or MariaDB link in CI makes all of them green, and nothing catches it.
- **Halves already skipped in CI today, or about to be:**
  - the PL/Perl probe (`f812_db.rs:1053-1059`): CI installs no `postgresql-plperl`;
  - the yen half of money (`feedback50.rs:261, 275-278`): no `ja_JP` locale on ubuntu, and Q-625 *was* the zero-decimal currency;
  - `money.rs:131-140`, whenever Node 24.x moves off CLDR 47 (`node-version: 24` is not pinned);
  - the media tests (`browser.rs:1321-1386`) without ffmpeg with libx264 and libopus.
- Silent skips of other kinds:
  - `cover7281_run.rs:913, 946-961`;
  - `cover8285_policy.rs:473, 1202` (no non-loopback address);
  - five `cfg(unix)` tests that return on Linux through `named_twice` (`cover8285_run3.rs:326, 398, 455, 509, 550`);
  - memory checks that read a dead process as 0 KB (`feedback75d.rs:507, 516, 1379, 1426`, `feedback71c.rs:143`, `feedback75b.rs:217`);
  - `listener_is` returns true when there is no lsof (`support/mod.rs:511-516`).

| Functionality | User | Requests | Security |
|---|---|---|---|
| none | CI's green can mean "not run" | none | the database role and policy tests are among those that skip |

**Recommendation:** one `support::require(what)` used by every skip. Under `QUILLO_REQUIRE_TOOLS=1`, set in `ci.yml`, a missing tool panics instead of returning. Install `postgresql-plperl` and `ja_JP.UTF-8` in CI, and pin Node's exact version.

## Q-1552 · Tests that can never run, or run only in a build nobody makes

a. **Checked.** `tests/f812_own.rs:426-430` `on_mariadb_too` creates users and grants. `support::mariadb` always starts mariadbd with `--skip-grant-tables` (`support/mod.rs:196`, since 5f93861), and the test skips exactly when it sees that flag. It has never run, in CI or locally. As a result the MariaDB half of the 0.8.12 decision, `_quillo_` tables held by database roles, has no running test.

b. **Checked.** `tests/feedback52_jit.rs:1641` `debug_binary()` is true unless `QUILLO_TEST_BIN` is set, and nothing in `scripts/`, `.github/` or `bench/` sets it. These Q-947 edges never run (cases at 1593, 1661, 1677, 1700; `return` at 1766):
   - the stack overflow at 1,600 to 4,200 floats;
   - the SIGBUS at 7,000 and 8,000 floats;
   - the 8,000 to 10,000 float frames.

   The comment names "the instrumented coverage run", which does not set it either.

c. **Checked.** `tests/feedback75c.rs:502-506, 641-644` accept "too complex" in a debug build, and lines 357-360, 567-570 and 609-612 skip their assertions in debug altogether. CI runs `cargo test` in debug, so the strict branch of Q-1053 and Q-1120 runs nowhere.

d. Never in CI:
   - about 30 `#[cfg(target_os = "macos")]` tests, including the Q-1340 file-protection suite (16 in `cover8285_run3.rs`) and Q-983 (`feedback71d.rs:1120-1135`, which also passes when `hdiutil` fails);
   - the `app` feature tests: `cli_app.rs` `with_windows` (10 of them), `cover_desktop.rs`, and `cover_server.rs:658` and `:686`;
   - `cluster.rs:95` (needs limer), the only cross-server test, so forged-announce refusal never runs;
   - 122 `#[ignore = "needs the public CDNs"]` in `urls.rs`;
   - the official `--features vault` build that users download (`release.yml:101-139`; the tests assert `!is_official()`).

**Recommendation:**
- (a) a `mariadb_with_grants()` helper.
- (b, c) a CI step `QUILLO_TEST_BIN=target/release/quillo cargo test --release --test feedback52_jit --test feedback75c`. The release build is already made in the Build step.
- (d) a `macos-latest` test job for the `cfg(macos)` files, a weekly `--ignored` job, and a smoke run of a sample `.qwep` on the official binary in `release.yml`, before upload.

## Q-1553 · Assertions whose second half makes the first one pointless

These are the clearest tricks. Each was a strict check, and an `||` was added that the strict case also satisfies, or a test that no longer depends on what was produced.

| Where | Assertion | What it can no longer catch |
|---|---|---|
| `cover_services.rs:368` **checked** | `out.contains("not main today") \|\| out.contains("today")` | that `caller.name` reaches `accept_calls { check }` |
| `feedback72_81_page.rs:1080` **checked** | `contains("main.qwe:2: error: {want}") \|\| contains(want)` | an error at the wrong line, or with no location |
| `feedback56.rs:9316` **checked** | `log.lines().any(\|l\| l.starts_with(by) \|\| log.contains(by))` | a mangled `[billing]` log prefix (it reduces to `log.contains(by)`) |
| `cover8285_db7.rs:1384` | the second alternative is a substring of the first | the `new_tenant` prefix |
| `feedback36.rs:473` | the first alternative is redundant | the full I/O error |
| `feedback37.rs:84` | `!e.contains("building ./a.rs\n") \|\| e.contains("together") \|\| !e.contains("building")` | files built separately, if the path is printed in any other form |
| `cover_feedback55.rs:478-481` **checked** | `assert!(outer_only)` where `outer_only` is the literal `true` | nothing (harmless, but it is not a check) |

**Recommendation:** keep the strict half only. Any test that then fails has found a bug or a decision to record.

## Q-1554 · A wrong answer accepted as one of the alternatives

| Where | Accepted | Why one of them is wrong |
|---|---|---|
| `feedback75e.rs:154, 266, 343, 420, 604, 636, 651` **checked** | `400 \|\| 404` for a refused body | `src/server.rs:1966-1967` always gives 400 on a pattern miss; 404 means the route vanished. The RPC twin of the same input asserts exactly 400 |
| `handle_edges.rs:387` **checked** | "internal error in `f`" or "division by zero" | `app()` always sets SHOW_ERRORS, so only the second is right |
| `feedback37.rs:61` **checked** | `status.success() \|\| status.code().is_some()` after SIGTERM | any exit code passes, a panic's 101 included; `feedback20.rs:419` asserts `Some(0)` |
| `cover_cli.rs:122, 249, 257, 268, 278`; `cover_native.rs:85, 99, 126` | `assert_ne!(code, Some(0))` | a crash (code `None`) passes as "refused" |
| `feedback75d.rs:1058` | `"false" \|\| "null" \|\| too costly` for 15 patterns × `re.test` / `re.find` | `re.test` never gives null and `re.find` never gives false; refusing everything as "too costly" passes |
| `feedback62.rs:452-454` | `reloads <= 2` after one edit | the extra reload is the very bug Q-919 is about |
| `feedback29.rs:528, 535, 541` | `page.is_empty() \|\| …` | the compiled JS printing nothing is broken, not a skip |
| `db_postgres.rs:791-795` | `"1" \|\| "connection"` | success and failure both accepted (1c7c382, no reason given) |
| `feedback55.rs:6951-6954` | the rows, or PostgreSQL's raw "cached plan must not change result type" | the outcome is not decided |
| `feedback55.rs:5264-5267, 5820` | 200 or 503, with no bound on how many are 503 | all 150 requests could be 503; line 3948 shows the right form (`whole >= 145`) |
| `feedback96_97.rs:168` | `"corrupt or invalid" \|\| "image:"` | `image:` begins every image error |
| `migrations_changed.rs:63` | `contains("002_bad.sql") \|\| status == 500` | any 500 passes |
| `viewers.rs:1389-1390` | equal bodies, or 409, or **500** | a crash passes |
| `imports.rs:229` | `"never closed" \|\| "<p>"` | any parse error that mentions `<p>` passes |
| `feedback75a.rs:1237` | `"429" \|\| "reject"` | any rejected connection passes as the per-client limit |
| `feedback56.rs:4332` | `id.is_null() \|\| id == 7` for all 7 malformed bodies | only one body carries id 7 |
| `feedback72_81_check2.rs:754` | the warning, or "nests too deeply", at every depth | the warning lost below the limit passes |
| `cover8285_policy.rs:419-426` | "GET /slow still running" or "stopping with requests in progress" | the second line is printed for an empty list too (`src/main.rs:2207`), after a fixed 500 ms sleep |
| `cover7281_run.rs:463` | `"down" \|\| "ready (per tenant)"` | those are both possible answers, so the test checks nothing |
| `cover_feedback27_35.rs:231` | the message, or any failing exit | `src/new.rs:78` has the exact message |
| `cover089_re.rs:830` | a debug build accepts an answer where release requires the "costly" error | same as Q-1552 c |
| `mysql.rs:196-198` | JSON as text (MariaDB) or as a value (MySQL) | goes against the user's rule of 2026-11-05: differences between databases are the driver's job |

Judged legitimate and left alone: accepted alternatives that are real races (`dates.rs:390`, `feedback55.rs:3945, 5853-5857, 8725, 9921`, `databases.rs:211`), and the two spellings of a union in `lsp.rs:305`.

**Recommendation:** one exact expected value per case. Where the right answer is not decided (`db_postgres.rs:791`, `feedback55.rs:6951`, `mysql.rs:196`), that is a question for the user, not a looser test.

## Q-1555 · Tests whose name promises more than they check

| Where | Name or doc promises | It checks only |
|---|---|---|
| `feedback93_95.rs:254-260, 303-325` **checked** | F94-1: writes to cert.pem, quillo.policy and app.toml are refused | the route does `let _ = save_upload(f, to)`, and the test accepts any 500. It never checks srv.pem's bytes and has no ordinary upload that succeeds, so it passes if multipart is broken altogether |
| `feedback92.rs:241-288` | q1422/q1423 "orders sends without blocking" | elapsed time under 500 ms; whether the 8 sends arrive, and in order, is never checked |
| `feedback92.rs:474-580` | q1425: WebTransport re-enabled on `online` | it fires the events and asserts nothing after them; `wtBeforeOnline` is never compared |
| `feedback92.rs:296-363` | `run_in_chrome` collects the page's errors | no test asserts `errors == []`; q1424 part 4 has no assertion at all |
| `cover_client.rs:28-62` **checked** | an empty template in a component is an empty string | `js.contains("\"\"")`, `contains("true")`, `contains("return")` on the whole bundle, which always has them; two `bundled(…)` calls assert nothing |
| `f812_db.rs:1203-1225` `bypass()`, used by 17 tests (q1060 r4, r5, r6) | each role-bypass route is reset | the 8 requests that run the bypass are never checked, so a route that fails first passes; `probe()` at line 1065 does check |
| `f812_db.rs:1705-1714` **checked** | setseed refused, the seed does not outlive the transaction | `status != 200` only, which a crash also gives (Q-1556) |
| `f812_values.rs:522-541` | stops within `max_compute` | any 500 in under 3 s (20 times the 150 ms budget); the `COMPUTE_STOP` line (`src/httpd.rs:169-178`) is never checked |
| `feedback96_97.rs:66` | "missing, non-JSON and duplicate Content-Type → 415" | the missing case is never sent |
| `feedback98.rs:270-276` | session contents are encrypted | no plaintext in the body only (`feedback99.rs:10-67` partly covers this) |
| `security.rs:617-640` | nesting as deep as allowed runs | searches downward for any depth that runs and requires 60 or more; a limit dropped from 256 to 61 passes |
| `jit.rs:154-189` | while loops compile | the same answers as the interpreter; no `jit::compiled()` count, unlike lines 117 and 146 |
| `feedback56.rs:2272, 2110, 3624, 2148` | "says why" | any `Q::Err`, or either `Err` form |
| `feedback56.rs:10027` | a call never sent is no change | the answer mentions "billing" |
| `cover_data.rs:671-697`, `724-735` | tenants opened while the default database opens | status 200 ("its rows, or an error value"); a release build asserts nothing ("gives wrong text today") |
| `cover8285_policy.rs:715-755` (macOS) | each limit serves or ends with a line of its own | no "panicked", and at least one named failure |
| `cover089_server.rs:684` | keep-alive reuses the connection | `if gap < idle/4 { assert … }`: unchecked on a slow machine |
| `db_mariadb.rs:90`, `feedback101.rs:132`, `describe_api.rs:216`, `db_sqlite.rs:618`, `feedback41.rs:308`, `feedback55.rs:11712`, `cover089_data.rs:183, 737`, `cover_feedback55.rs:1247`, `cover_embed.rs:208` | a specific message or value | non-empty, `is_err()`, any error or frame, or one of two exit codes |
| `feedback98.rs:93-101`, `feedback93_95.rs:257, 495`, `feedback96_97.rs:307` | a specific refusal | a bare 500 |
| `feedback59.rs:331, 340, 362` | every script's hash is in the policy | a loop over the hashes found, which is vacuous if none is found; `>= 3` |
| `mobile_start.rs:176-178` | platform info | `matches!(info(), Map(_))` |
| `feedback33.rs:70-71` | the APK leaves dotfiles out | a line in `build.gradle.kts` |

**Recommendation:** each test asserts what its name says: the exact message, the bytes left unchanged, the order of delivery, the count. Add a control case (one upload that succeeds) wherever the test only checks for a refusal.

## Q-1556 · `support::send` turns a crash into status 0, and negative checks pass

**Checked.** `tests/support/mod.rs:549-553` does `let _ = s.read_to_end(&mut out);` and `.unwrap_or(0)` for the status. A reset, a crash or an answer cut short comes back as `Answer { status: 0, body: "" }`.

Then these pass on a dead server:
- `assert_ne!(status, 200)` at `f812_db.rs:1713` (all of `q1060_r6_setseed_is_refused_in_a_transaction_too`), `f812_db.rs:1804`, `feedback49.rs:142` and `146`, `feedback75e.rs:464`, `feedback82_85_f.rs:603`;
- about 35 `!body.contains(…)` checks.

| Functionality | User | Requests | Security |
|---|---|---|---|
| none | none | none | refusal tests (setseed, policy) pass when the server crashes instead of refusing |

**Recommendation:** `send` panics on status 0 or on a read error other than a clean end of stream. A test that expects a cut connection uses a separate `send_raw`.

## Q-1557 · A known leak pinned as the expected result

**Checked.** `tests/feedback67.rs:3060`: `assert_eq!(harness(port, &script(false)), json!({ "before": true, "after": false }))`. Without the Cookie Store API, a late session message takes a signed-out person off the dropped list. 439837f's own message says what follows: "a late answer of hers could be kept again, for the next person on the device to see offline". The test makes that the expected outcome for browsers without the Cookie Store API (Safari and Firefox today, as far as I know; not checked).

| Functionality | User | Requests | Security |
|---|---|---|---|
| offline pages on a shared device | the next person can see the last person's kept page | none | a privacy leak across sessions, in browsers without the Cookie Store API |

**Recommendation:** make this an open bug. Assert the safe outcome (`after: true`), marked `#[ignore = "bug: Q-1557"]` until it is fixed. The fix: without the Cookie Store, the worker should ask the server who the session is rather than trust the page's message.

## Q-1558 · Stand-ins tested instead of the product

- **The service worker's privacy guarantees** (`feedback67.rs:2791-2800`, about 13 to 15 tests, among them `b2_review2_a_kept_page_never_reaches_the_next_person`) run only in `tests/browser/sw-harness.mjs`. That file is the suite's own Node imitation of a browser ("Not Chrome"). Its cookie jar, Cookie Store, opaque redirects and Cache Storage are the test's code, and `sw-harness.mjs:121-125` also re-implements `sw-gate.js`'s check instead of running it.
- **`cover089_check.rs:1180-1209`** times a copy of `findAttrSpans` cut out of runtime.js with a regex, not the runtime as shipped.
- **`mysql_json_columns.rs`**: MySQL (not MariaDB) is checked only against a fake server. That is understandable, since CI has only MariaDB.

**Recommendation:** check each privacy property at least once in real Chrome through `run.js`, as `feedback67.rs:333` already does for other parts of B.2, and run `sw-gate.js` itself inside the harness.

## Q-1559 · Retries that turn a real failure into a wait

| Where | What is retried | What it hides |
|---|---|---|
| `cli_servers.rs:152-162` `answered()` | up to 5 tries on a connection reset, for every `Running::get` and the wt-ticket POST | the first-request resets (memory: "udp/services/native first-request resets are pre-existing") after the start-up check passed |
| `feedback66.rs:335-347, 462-468, 584, 626-634` | a 503 (`retry-after: 5`) for 10 s under `--live-per-client 1` | a browser that reconnects right after a long poll gets the same 503 and loses about 5 s of live updates: the place is given back after the answer is written (8881204) |
| `feedback71b.rs:252-260` | `GET /buy`, a refund that writes, repeated until 200 for 40 s as a readiness wait | a call that refunded and then answered 500 would be repeated without anyone noticing |
| `cover8285_policy.rs:357-392` (2256f32) | a third connection asked for again for up to 30 s; a reset counts as "closed" | the log-line wait afterwards is the real check |

**Recommendation:** wait for readiness with a signal (the log's "listening" line, `/_quillo/ready`), then make one request and assert it. Treat the live 503 and the first-request resets as product bugs to fix, not waits.

## Q-1560 · Absence proven by sleeping

A "nothing happened" check after a fixed sleep passes whenever the wrong thing simply happens late, which is what a CI runner about 100 times slower does.

- `feedback23.rs:87, 259, 395, 426`: 2.2 to 2.5 s, then "a rolled-back call is not delivered" or "a call given up on is not tried".
- `feedback62.rs:235, 246`, `feedback56.rs:8603`, `feedback70b.rs:658`, `feedback61.rs:4076`, `feedback82_85_h.rs:1069-1074`.
- `serve.rs:210-221` and `native.rs:203`: "a broken change keeps the last good version", asserted after a fixed sleep, so it passes if the reload has not happened yet. The 1,100 ms sleeps before each write hide a **product limit**: `watch()` (`src/server.rs:5744`) compares modification times only, so on a filesystem with 1-second times a second save within the same second is missed.
- Sleeps before SIGTERM so that a request is "in flight": `graceful_stop.rs:205, 231, 253, 264, 278, 303, 345, 434, 451, 485`, `serve.rs:470`.
- Other fixed sleeps that decide an outcome, about 30 sites, listed in `.git/wip/feedback103/findings-group0.md` (G0-20) and `-group3.md` (G3-22, G3-23).
- `written_a_while_ago` (`cover_feedback55.rs:557, 606, 1013, 1287`) sleeps 120 ms past the `statics::racy` window, so the racy path itself is never tested.
- Unbounded `loop { c.recv() }` in `lsp_edges.rs:146-156, 508-533` and `lsp.rs:228-235`: a missing diagnostic hangs the test instead of failing it.

**Recommendation:** use a fence. Make a later event that must come after the one that should not happen, wait for it, then assert. Before SIGTERM, wait for a marker the route writes. For `watch()`, also compare size and content, or document the limit, and add a test that saves twice within one second.

## Q-1561 · Tests changed in history without a reason, and gaps in CI

The project's rule (2026-11-07): no test changed or loosened without a stated reason.

- **`feedback52_jit.rs:1256`**: the expected value went from `255` to `301` in 83acec6 "Fix remaining CI test failures after 0.8.12 and Q-1410", with no reason. It is a byte count of server markup (probably the 0.8.12 nonce), so it is likely harmless, but it was changed to match.
- **`feedback75b.rs:264`**: an exact `(400, "{"error":"the body must be a JSON array of arguments"}")` became `r.0 == 400` plus a substring of a different message in 4226745 "Release v0.8.18".
  - Similar one-line-message commits that removed assertions alongside `src/` changes: 3ae5bc3, 44271db, 713cc28, 52b364f, 8824cd1, dc62d8b and 9aed252.
- **`feedback61.rs` around 5118-5190** (3ae5bc3): the F94-4 rewrite also dropped the "socket stays open" check (`s2.send("still")`), and the test kept its old name.
- **`cover8285_db5.rs:836-838`** (64df6c0): the expected outcome flipped from "refused" to "runs on the program's database". The reason is given, but a stray `let _ = none;` is left, and `app.db` was dropped from the no-write check. Was the kit writing `app.db` decided?
- **CI:**
  - `BASE=origin/main` (`ci.yml:50`) makes the "a changed line that no test runs" check empty on pushes to main, and the recent release and "Fix CI" commits went straight to main.
  - `release.yml` builds and uploads binaries without waiting for CI on that commit; its only smoke tests are `--version` and `check`.
- Judged legitimate: 2256f32, 7817ac3, d0476ae, 439837f (apart from Q-1557), 29bbd52, 74a1022, ef8ebd5, e45fb7f, and the three commits that deleted tests deliberately (bbd86a2, 205d7cd, 4ff14d7).

**Recommendation:** add a check to the review step: a commit that removes or loosens an `assert` must have a "Reason for the test change:" line, as 2256f32 does. Set `BASE` to `${{ github.event.before }}`, and gate `release.yml` on CI passing.

## Q-1562 · Coverage padding

- `lsp.rs:784`: `let _ = quillo::lsp::Server::default();`, which only runs `impl Default` for coverage (0db133d7).
- `cover_client.rs:28-62` (also in Q-1555): two `bundled(…)` calls with nothing asserted.

That is all I found. The roughly 30 `*_coverage_*` tests in `feedback56.rs` and the `cover*.rs` files assert exact messages and exit codes in every sample read.

**Recommendation:** assert something real, or delete the line together with the unused `impl`.

## Q-1563 · Assertions on how the compiler spells JavaScript

About 52 assertions in 19 files check the generated client JavaScript as text, for example `js.contains("=$p.a;") || js.contains("= $p.a;")` (8824cd1, 52b364f). They break when the minifier changes and say nothing about what the page does. Low risk.

**Recommendation:** normalize whitespace in one helper now, and over time replace these with a run in Node or Chrome.

## Questions for the user

1. **Harness first?** Fix Q-1550, Q-1551 and Q-1556 before tightening the tests: reruns published as they were, `QUILLO_REQUIRE_TOOLS=1` in CI, and `send` panicking on a crash. **Recommended: yes.** Expect some tests to turn red.
2. **Q-1557, the offline worker leak in browsers without the Cookie Store API:** fix it now, as a privacy bug, or record it as a known limit in the guide? **Recommended: fix it.**
3. **Answers that are not decided**, now accepted both ways:
   - `db_postgres.rs:791`: a query's error inside a transaction;
   - `feedback55.rs:6951`: a cached plan after the table changed;
   - `mysql.rs:196`: JSON on MariaDB against MySQL. Your 2026-11-05 rule says one shape for both.
   - `feedback66` live 503 on reconnect: fix it, or accept it?

   I'll list each with a recommendation when you want them.
4. **Release-only and macOS tests in CI:** add a release-mode step (for Q-947's edges and the confined checker) and a `macos-latest` job? This costs CI minutes. **Recommended: yes for the release step; macOS weekly.**
