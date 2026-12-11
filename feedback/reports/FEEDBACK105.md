# Study: how to add a test to Quillo

Date: 2026-12-01
Quillo: `main` at `c9f6bc3` (0.8.20 plus CI fixes), 285 `tests/*.rs` files, 5,242 `#[test]`,
`tests/support/mod.rs` (742 lines).
Scope: a working guide for adding a new test — which kind, which file, the harness, the
conventions it must obey, and how to run and verify it. Grounded in the suite as it is;
every mechanism below cites the file it lives in. No source or test changed by this study.

This pairs with [FEEDBACK103](FEEDBACK103.md), the audit that read all 285 test files and
found ~45 tricks and five harness holes. Where this guide says "do not", it is naming a
pattern that audit caught; follow this and a new test will not add to that list.

---

## 1. The shape of the suite

Quillo has two test layers:

- **Unit tests inside `src/`**, `#[cfg(test)]` modules, for a function that is awkward to reach
  from the outside (a parser corner, a decimal rounding path). Few, and close to the code.
- **Integration tests in `tests/`**, one file per `cargo test` binary, 285 of them. This is where
  almost every test goes. A file in `tests/` compiles against the public crate (`use quillo::…`)
  and, for anything server-shaped, runs the built `quillo` binary
  (`env!("CARGO_BIN_EXE_quillo")`, [support/mod.rs:420](../../tests/support/mod.rs)).

Within `tests/`, there are four kinds, by how the test reaches the behaviour:

| Kind | How it runs the feature | Example file | Marker |
|---|---|---|---|
| **A. Evaluator** | `eval_str(src)` in-process; no server, no I/O | `tests/amounts.rs` | a local `ev()`/`fails()` helper over `eval_str` |
| **B. Server (HTTP)** | `support::serve(file, env)` then `support::send(...)` | `tests/cover_server.rs` | `mod support;` + `serve`/`send` |
| **C. Browser** | a headless Chrome + Node drive the page's JS | `tests/app_window.rs`, `tests/browser/*` | `support::chrome()` / `node_check()` |
| **D. External service** | spins up a real PostgreSQL/MariaDB on a temp dir | `tests/mysql.rs`, `tests/cover_db.rs` | `support::postgres()` / `mariadb()`, feature-gated |

Pick the **lowest** kind that can actually exercise the behaviour. An evaluator test (A) that
can prove the point is worth more than a server test (B) that proves the same thing more slowly
and more flakily. Reach for B only when the thing under test is a route, a header, a status, or
anything that only exists once a request is served; C only for behaviour that is the browser
runtime's; D only for the database drivers themselves.

---

## 2. The harness: `tests/support/mod.rs`

A test file opts in with `mod support;` at the top. The pieces you will use most:

**Starting a server**
- `serve(file: &Path, env: &[(&str,&str)]) -> Server` — runs `quillo run <file> --port 0 --workers 8`,
  waits for the "listening on" line, and returns a `Server` whose `.port` is the chosen port
  ([mod.rs:383](../../tests/support/mod.rs)). The system picks the port, not the test — a port
  chosen in the test and bound in the child can be stolen in between on a loaded machine, and then
  one test's requests hit another's server (the FEEDBACK55 lesson, in the comment at
  [mod.rs:398](../../tests/support/mod.rs)).
- `serve_with(file, opts)` — same, with extra `quillo run` flags.
- `serve_unchecked(file)` — skips `quillo check` first, for programs `check` would refuse.
- `Server` kills its child on `Drop`, and `stop_with_tests` registers it to die with the test
  process, so a panicking test never leaks a server. `QUILLO_SECRET` is fixed to a test value so
  signatures are stable.

**Making requests**
- `send(port, method, path, headers, body) -> Answer` — one HTTP/1.1 request, `Connection: close`.
  `Answer { status, headers, body }`, with `answer.header("name")`.
- `send_raw(...)` — the same but returns `status: 0` on a dropped/!reset connection instead of
  panicking. **Use `send`, not `send_raw`, unless the test is deliberately about a dropped
  connection.** `send_raw` is how a crashed server slips through as "not 200" (Q-1556): the socket
  dies, you get status 0 and an empty body, and every `!= 200` and `!body.contains(...)` check
  passes on a server that fell over. `send` panics on that case on purpose.

**Fixtures on disk**
- `temp_dir("name") -> PathBuf` — a fresh, emptied `quillo-<name>-<pid>` dir under the system temp
  ([mod.rs:92](../../tests/support/mod.rs)). Write the `.qwe` program and its files there, then
  `serve` it.

**External services (kind D)**
- `postgres("name") -> Option<Pg>`, `mariadb("name") -> Option<Maria>`,
  `mariadb_with_grants(...)` — start a private server in a temp data dir, or `None` when the binary
  is absent. Each stops and removes its dir on `Drop`.

**Capability probes**
- `chrome() -> Option<PathBuf>`, `node_check() -> bool` — present-or-absent.
- `require(what)` — call this on the absent branch: it panics **only** when `QUILLO_REQUIRE_TOOLS`
  is set ([mod.rs:40](../../tests/support/mod.rs)). This is how CI can force a skip to become a
  failure. A new skip that does not call `require` is invisible to CI (see §4).

**Shared program text**
- Constants like `EXEC_MANY` / `EXEC_MANY_WANT` ([mod.rs:664](../../tests/support/mod.rs)) hold a
  program and its exact expected output, reused across SQLite/PostgreSQL/MariaDB so the three
  drivers are checked against the *same* answer. Add a shared constant when a behaviour must read
  identically on more than one backend.

---

## 3. Where the test goes, and what to call it

The file names carry meaning; match the existing scheme rather than inventing one.

- **`feedbackNN_*.rs` / `coverNNMM_*.rs`** — a test tied to a specific FEEDBACK report or Q-number
  batch (`feedback72_81_server.rs`, `cover8285_confirm.rs`). If your test is the repro for a finding
  you are fixing, add it to that report's file, or a new `feedbackNN_<area>.rs`.
- **`core_*.rs`** — language/interpreter/JIT/numeric internals (kind A, mostly).
- **`cover_*.rs`** — files written to reach lines the feature tests missed. These still assert exact
  output; they are not allowed to be padding (only two padding lines survived the FEEDBACK103 audit,
  Q-1562).
- **`<feature>.rs`** — a whole subsystem: `mysql.rs`, `cluster.rs`, `client.rs`, `check.rs`.

**Rule of thumb:** a fix gets its repro in the FEEDBACK file for its Q-number; a new feature gets
tests in the subsystem file; a coverage gap gets a `cover*` test. Per the project rule
([memory: Fix comments name the branch]), the fix's source comment names `FEEDBACKn`, the Q-number
and the branch — the test should name the same Q-number in a comment so the two are findable
together.

**The file header.** Every test file opens with a `//!` doc comment saying what it covers and any
precondition (see `mysql.rs:1-4`, `app_window.rs:1-4`). Write one; it is how the next person knows
whether your file is where their case belongs.

---

## 4. Feature gates and honest skips

**Feature gate.** If the behaviour needs a Cargo feature, gate the whole file:
`#![cfg(feature = "mysql")]`, `#![cfg(all(feature = "app", target_os = "macos"))]`. The default
features are `mysql`, `jit`, `realtime` ([Cargo.toml features]); `app` and `vault` are off by
default. A test behind a feature **no CI job builds** never runs anywhere — FEEDBACK103 Q-1552
found tests gated into builds nobody makes. Before you gate, confirm a job builds that feature:
`app` runs in `ci.yml:107` (`--features app`), the default set runs everywhere, `vault` is
official-build-only (so a `vault`-gated test runs in no CI job — do not gate a test you want run on
`vault` alone).

**Skips.** ~820 tests (16%) return early and pass when Chrome, Node, PostgreSQL or MariaDB is
absent (FEEDBACK103 Q-1551), and CI turns almost none of those into failures. A new skip must be
honest:

```rust
let Some(pg) = support::postgres("my_case") else { support::require("postgres"); return; };
```

- `require(...)` on the skip branch means that when `QUILLO_REQUIRE_TOOLS=1` (or the service-specific
  flag), a missing tool is a **failure**, not a silent pass.
- Never skip on a condition your own setup always creates — that is a test that cannot run
  (Q-1552). If the helper you call always returns `Some`, the `else` is dead and the test is not
  really conditional; if it always returns `None` in CI, the body never runs.
- A skip is a last resort. An evaluator or server test with no external dependency never skips, and
  is therefore always real in CI. Prefer that shape.

---

## 5. The assertions: the rules a new test must obey

This is the heart of it. FEEDBACK103's ~45 tricks are all assertion shortcuts. A real test asserts
the **one** answer the feature must give, and fails on anything else.

**Assert the exact answer.**
```rust
assert_eq!(ev("1.5m + -2.25m"), "-0.75m");        // amounts.rs — exact string
assert_eq!(a.status, 200);
assert_eq!(a.header("cache-control"), Some("private"));
```
Not a range, not a substring that a wrong answer also contains, not "did not error".

**Do not widen an assertion to make it pass.** The audit's catalogue of what not to write:
- **`A || B` where B makes A pointless** (Q-1553): `out.contains("not main today") || out.contains("today")`
  — "today" is in both, so the check can no longer fail. If you reach for `||` in an assert, one of
  the two sides is usually the bug you are hiding.
- **A wrong answer accepted as an alternative** (Q-1554): `status == 400 || status == 404`. Decide
  which one is correct and assert that one. 404 "route is gone" and 400 "bad request" are different
  outcomes; accepting either means the test passes when routing breaks.
- **Any exit code after SIGTERM** (Q-1554): `status.code()` after a kill accepts a panic's 101 too.
  Assert the signal/clean-exit you expect.
- **A name that over-promises** (Q-1555): a test called `orders_are_sent` that only checks 8 sends
  took under 500 ms is testing timing, not sending. Name the test for what it asserts, and assert
  what the name says.
- **Pinning a known bug as the expected value** (Q-1557). If the current output is wrong, the test
  must fail — that is the signal. Do not write `assert_eq!(got, <the wrong value>)` to get green;
  fix the bug or leave the test red with a comment on the Q-number.

**No fixed sleep decides an outcome** (Q-1560; ~60 sites already). A `sleep(300ms)` then "it must be
done" is a race that fails under CI load. CI is ~100× slower than this Mac
([memory: Flaky tests under load]). Poll a condition with a generous deadline instead — the suite's
own pattern is an `until(|| cond)` loop with a 20 s deadline (`app_window.rs:51`,
[mod.rs:454](../../tests/support/mod.rs) `port_in_stderr`). Never assert on wall-clock seconds or on
an absolute megabyte count; both move with the machine ([memory: Flaky tests under load]).

**Assert on behaviour, not on how the compiler spells its JavaScript** where you can (Q-1563: ~52
such assertions in 19 files). A test that pins the exact emitted JS breaks on every harmless
codegen change. Assert what the page *does* (kind B/C) when that is what you mean.

**`send`, not `send_raw`** (Q-1556), so a crash is a failure, not a quiet "not 200".

---

## 6. Coverage: a new line needs a test that hits it

The project rules ([memory: README shows coverage], [memory: Rust coverage recipe],
[memory: runtime.js coverage]):

- Every changed line is covered. The target is **99%** by `cargo llvm-cov`'s total, and
  `src/client/runtime.js` holds **99.50%** on every change (`scripts/runtime-coverage.sh`).
- Coverage is produced by `scripts/coverage.sh` (Rust) → the website's `tools/coverage.mjs`, and
  shown on `quillolang.org/coverage/`. README states the current %.
- A `cover*` test exists to reach a specific uncovered line — but it still asserts the real output
  of that line, never just calls it (Q-1562). If you add a branch, add the test that takes it and
  checks what it produces.

So: write the feature, run coverage, and for each line llvm-cov shows red, add a test that drives it
and asserts its result. That is the loop, in that order.

---

## 7. Running and verifying — in that order

Per [memory: Incremental testing] and [memory: Fast, mistake-free dev], do not run the whole suite
to check one test:

1. **Compile and run just your file:**
   `cargo test --test <file_stem>` (e.g. `cargo test --test amounts`). Add `--features mysql,app`
   if the file is gated. One binary, so it is fast and the failure is yours.
2. **Run a single test by name:** `cargo test --test <file> <test_fn_substring>`.
3. **Force skips to fail**, to prove the test really ran: `QUILLO_REQUIRE_TOOLS=1 cargo test --test <file>`
   (and the service flag for D). If it still passes with that set, your skip branch is honest.
4. **The full run is the *last* step, once**, after all fixes
   ([memory: Incremental testing]): `scripts/coverage.sh` builds `--release --all-features` and runs
   everything, producing the coverage number. Note that `coverage.sh` currently re-runs a
   load-failing test alone and counts the pass (Q-1550) — so a test that only passes in isolation
   is hiding a real flake. Make the test pass *in the full run*, not just `--exact`.

One `cargo` and one Chrome at a time on this 16 GB Mac; a reboot wipes `/private/tmp`
([memory: Scratch dies on reboot]).

---

## 8. A worked example

Say a fix makes `money.of(10, "usd")` accept a lower-case currency and normalise it to `USD`.
The behaviour is pure evaluation, so it is a **kind A** test, and it belongs with the other money
cases in `tests/amounts.rs`, which already has the `ev()` and `fails()` helpers.

```rust
// FEEDBACK<NN> Q-<NNNN>: a currency code is accepted in any case and normalised to upper.
#[test]
fn currency_code_is_case_insensitive() {
    assert_eq!(ev(r#"money.of(10, "usd").currency"#), "\"USD\"");
    assert_eq!(ev(r#"money.of(10, "Usd") == money.of(10, "USD")"#), "true");
    // and a code that is not a currency still fails, with the message that says so:
    fails(r#"money.of(10, "zz")"#, "not a currency");
}
```

Why this is a real test, point by point against §5: it asserts the **exact** normalised string
(`"USD"`, not "contains USD"); it checks the *equality* the fix promises, not just that no error was
raised; it keeps the negative case (`fails(... "not a currency")`) so the change did not widen what
is accepted; the name matches what it checks; there is no `||`, no sleep, no range. It names its
Q-number in a comment so it sits next to the source comment the fix carries
([memory: Fix comments name the branch]). Run it with `cargo test --test amounts
currency_code_is_case_insensitive`; then let coverage tell you whether the new normalisation branch
in `src/money.rs` is now green, and if a branch is still red, add the case that takes it.

For a **kind B** version (say the fix were a response header), the skeleton is:

```rust
mod support;
use support::{serve, send, temp_dir};

#[test]
fn private_pages_are_not_cached() {
    let dir = temp_dir("private_cache");
    std::fs::write(dir.join("app.qwe"),
        "route GET / {\n  session()\n  \"hi\"\n}\n").unwrap();
    let s = serve(&dir.join("app.qwe"), &[]);
    let a = send(s.port, "GET", "/", &[], "");
    assert_eq!(a.status, 200);
    assert_eq!(a.header("cache-control"), Some("private"));
    assert_eq!(a.header("vary"), Some("Cookie"));
}
```

The `Server` stops itself on `Drop`; `send` (not `send_raw`) means a crash is a red test; the port
comes from `s.port`, never a number the test chose.

---

## 9. Checklist

- [ ] Lowest kind that proves it (A over B over C over D).
- [ ] Right file, by the §3 scheme; `//!` header; Q-number in a comment.
- [ ] If gated, a CI job builds that feature; if it can skip, the skip calls `require(...)`.
- [ ] Asserts the one exact answer. No `A || B` escape, no accepted-wrong-answer, no range, no
      "did not error", no pinned bug.
- [ ] No fixed sleep, no wall-clock seconds, no absolute MB deciding the outcome — poll a condition.
- [ ] `send`, not `send_raw` (unless the test is about a dropped connection).
- [ ] Every new source line it is meant to cover is green under coverage; the test asserts that
      line's real output.
- [ ] Verified with `cargo test --test <file>`, and once more that it fails when it should (break the
      code, see red), before the single full run at the end.
```
