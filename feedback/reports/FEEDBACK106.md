# Study: an annotation like `@test`, and a testing story for Quillo programs

Date: 2026-12-02

| | |
|---|---|
| App | None: a design study of the user's request of 2026-12-02, "we need to support annotation like `@test`". |
| Quillo | `main` at `c9f6bc3` (0.8.20 plus CI fixes). Probes run on the installed `quillo 0.8.15`; the lexer rule tested is unchanged on `main`. |
| Model | Claude (Opus 4.8, `claude-opus-4-8`). |
| Tested with | `quillo check` on `@test` programs. Read: `src/lexer.rs`, `src/parser.rs`, `src/main.rs`, `src/builtins.rs`, `USERGUIDE.md`, `book/chapters/14-language-tour.md`, and the prior art [FEEDBACK63](FEEDBACK63.md) (decorators), [FEEDBACK103](FEEDBACK103.md) (test tricks) and [FEEDBACK105](FEEDBACK105.md) (how the Rust suite is written). |

Report only: no source, `feedback/INDEX.md` or `feedback/repros/` changed. The request bundles
two separate things, and they have opposite answers, so this study pulls them apart:

- **The spelling `@test`** — an `@`-annotation on a declaration. This runs straight into a
  documented, enforced design decision and I recommend against it.
- **The thing `@test` is for** — a way to mark functions as tests and a runner that finds and runs
  them. Quillo has **nothing** here today, and it is worth building.

## The one fact that shapes the answer

**Quillo has deliberately no decorators, and `@` is already refused for exactly this.** The lexer
rejects `@` outside markup with a message that names the reason
([src/lexer.rs:654](src/lexer.rs#L654)):

```
unexpected character `@`: there are no decorators, and in markup it starts an event, as `@click`
```

Confirmed on the current binary — both `@test\nfn add(...)` and `@test\nserver fn ping(...)` fail
at line 1 with that error. The "no decorators" rule is stated in three more places: the guide
([USERGUIDE.md:1049](USERGUIDE.md#L1049), "There are no classes, interfaces, enums …, decorators or
…"), the book ([book/chapters/14-language-tour.md:151](book/chapters/14-language-tour.md#L151)), and
FEEDBACK29's design table. And `@` is already taken in markup for events (`@click`, `@submit`,
`@mount`), with further uses in route params (`/@:name`) and CDN URLs (`chart@4`).

This exact question was decided eleven months of releases ago. **FEEDBACK63** (2026-11-09) weighed
`@mcp("…")` against the word-in-the-head form and chose the word: Quillo says what a function is
with a word in its head — `private fn`, `server fn`, `fn mcp`, `service mcp`, `route mcp` — not with
a decorator. Its warning about allowing one `@` applies unchanged to `@test`
([FEEDBACK63 line 92](FEEDBACK63.md)): *"Once `@mcp` parses, `@cache` stops being 'no decorators'
and becomes 'no decorator named cache'. That reads as a gap, and plugin decorators are what it asks
for."* `@test` is the first domino; `@bench`, `@skip`, `@only`, `@fixture` are the rest.

So the recommendation on spelling writes itself from the existing design.

## What is actually missing

Quillo cannot test a Quillo program today. There is **no `test` subcommand** — the command list is
`run, check, docs, build, fix, install, add, remove, pack, repl, lsp, dap, app, new, serve, classes,
fcgi, mcp, policy, confirm, version, help` ([src/main.rs:932](src/main.rs#L932)) — and **no `assert`
or `expect` builtin** in `src/builtins.rs`. The project's own tests (FEEDBACK105) are Rust
integration tests that drive the `quillo` binary from the outside; a *user* writing a Quillo app has
no in-language way to write or run a test. That is the real gap behind the request, and it is a good
one to close: the whole FEEDBACK series shows how much depends on tests being real, and FEEDBACK103
shows how easily an out-of-band harness hides a failure.

## Recommendation

**Do not add `@test`. Add a testing story in Quillo's own grammar: a `test fn` head, a `quillo test`
runner that discovers and runs them, and a small set of assertion builtins whose failure is a marked
error value.** This gives the user everything `@test` was for, keeps the one form that says what a
function is, and reverses no stated design.

| | A. `test fn name()` + `quillo test` **(recommended)** | B. `@test` annotation (as asked) | C. No syntax: test files are plain programs |
|---|---|---|---|
| **Functionality** | A new head `test`, parsed exactly like `private`/`server`/`fn mcp`; `quillo test` finds every `test fn` in the program (and in a `tests/` dir), runs each in a fresh sandbox, reports pass/fail. Assertions are builtins. | Marks the same functions, but needs the lexer to accept `@` as a prefix token, a new annotation node in the AST, and a rule for which annotations exist. Everything past marking is identical to A. | No new grammar: a `tests/*.qwe` program `run`s and exits non-zero on failure. No discovery of individual cases, no per-test isolation, no assertion vocabulary. |
| **User** | Reads like the rest of the language: `test fn adds_two() { … }` next to `server fn`. One word to learn, consistent with every other head. | Familiar to Python/Rust/JS readers at a glance — the one real draw. But it sits beside `server fn` and `fn mcp`, so the reader asks why *this* tag is an `@` and the others are words (FEEDBACK63's "two syntaxes" cost). And it re-opens "what other `@`s exist?". | Nothing new to read, but also nothing that says "this is a test"; a reader cannot tell a test program from an app. |
| **Requests** | None at runtime: `test fn` is dev-only, never served, never a route or door. The runner runs offline. | Same, once built. | Same. |
| **Security** | `test fn` is never a door and takes no `for […]`; the checker can forbid it from being called as a route or server fn. Tests run in the same sandbox as `run_script`, so a test cannot reach more than the program can. A clear, closed surface. | Same intent, but a *legal* `@` is the thing FEEDBACK63 flagged: it invites `@`-annotations from plugins next, and a plugin `@` that changed behaviour would hide it from the checker (FEEDBACK63 Part C). The annotation mechanism is the risk, not `@test` itself. | A test program is an ordinary program with full program powers; nothing marks it as test-only, so "a test" and "an app that writes to the database" look the same to the tools. |

A, B and C all need the same runner and assertions; the only axis they differ on is the *mark*, and
on that axis Quillo already has an answer.

## The recommended design, sketched

Four pieces, each matching something Quillo already does:

1. **`test fn` — a head, not a tag.** `test fn adds_two() { … }`. Parsed where `private`/`server`
   are, so it costs the editors one grammar addition (the measured price of a new head is ~28
   `quillo-editors` files, FEEDBACK63 line 28 — the known, bounded cost). `test fn` takes no
   arguments, is never a route or server fn, and `quillo check` says so if one is called like a
   door. A `test fn "handles an empty cart" ()` string gives a human name, reusing the `fn mcp
   "name"` form from Q-928.

2. **`quillo test` — discovery + isolation.** A new subcommand that loads the program, finds every
   `test fn` (in the program and a conventional `tests/` folder beside it), and runs each in its own
   fresh `run_script` sandbox so one test cannot leak state into the next. It prints one line per
   test, a summary, and exits non-zero if any failed — the shape CI needs. It never starts the
   server or binds a port.

3. **Assertions as marked error values, not exceptions.** Quillo has no exceptions; an error is a
   `Value::Err` that carries whether the program wrote it ([memory: Errors are marked]). So
   `assert(cond, "message")` and `assert_eq(got, want)` return a marked error on failure, and a
   `test fn` fails iff it produces (or returns) a program error. This fits the language's grain and
   means the FEEDBACK105 rule — *assert the one exact answer* — is expressible: `assert_eq(add(1,
   2), 3)`, not a range or a "did not error".

4. **What a test may reach.** A test runs the program's pure and `server fn` logic in-process. It
   does **not** get a live database or network by default; a test that needs data uses the same
   fixtures a program does (an in-memory SQLite, say). This keeps tests fast and deterministic and
   keeps the sandbox boundary where `run_script` already draws it.

This is the smallest thing that gives real tests: a mark the tools understand, a runner CI can gate
on, and assertions that fail honestly.

## What `@test` specifically would cost, if chosen anyway

If the user wants the `@` spelling despite the above, the study should name the full bill, because
it is not one line:

- **Reverse a documented rule** in three files (guide, book, lexer message) and FEEDBACK29's table,
  and soften the lexer refusal at [src/lexer.rs:654](src/lexer.rs#L654) that today gives a helpful
  error.
- **A new AST + parser path** for a prefix annotation, plus a decision for *every* future `@name`:
  which exist, what each means, what the checker says to an unknown one. FEEDBACK63 chose not to open
  this; `@test` opens it.
- **Collision with markup `@`.** `@click` is an event; `@test` would be an annotation; the grammar
  must keep them apart by context. Workable (Vue lives with it) but it is real surface.
- **The plugin question returns.** A legal `@` is what plugin decorators (FEEDBACK63 Part C) asked
  for, and the answer there was "stages only, never a door." `@test` would need the same fence drawn
  again.

None of this is needed to let people write tests. The mark is the only thing in dispute, and the
language already marks kinds with a word.

## Open questions for the user

- **Q-1570** — The mark: **`test fn`** (recommended, Quillo-consistent) or `@test` (reverses the
  no-decorators rule)? Everything else is the same either way.
- **Q-1571** — The subcommand name: `quillo test`? (Fits `run`/`check`/`build`.)
- **Q-1572** — Assertions: builtins `assert` / `assert_eq` returning a marked error (recommended,
  matches "errors are marked"), or a bare `test fn` that fails only if its body returns an error (no
  new builtins, but no message on failure)?
- **Q-1573** — Discovery scope: only `test fn` inside the program's own files, or also a conventional
  `tests/*.qwe` folder beside it? And should a `test fn` be allowed in a shipped program at all, or
  only in files `quillo test` loads (so a production `run` never carries test code)?
- **Q-1574** — What a test may reach by default: pure + `server fn` logic with no live db/network
  (recommended), or a test opts into a fixture database?
- **Q-1575** — Is this wanted now, or is it a study to hold? Per [memory: No next FEEDBACK until
  synced], no new build starts until `main` is released and in sync; this report is report-only and
  assigns Q-1570–Q-1575 without reserving them with the Quillo Coder session — renumber if taken.

## Summary

The spelling `@test` conflicts with a decision Quillo has already made and documented four times, and
FEEDBACK63 already walked this exact path for `@mcp` and chose the word in the head. The need behind
the request — writing and running tests for a Quillo program — is real and currently unmet. Build it
as **`test fn` + `quillo test` + `assert`/`assert_eq`**, and the user gets the capability `@test`
was reaching for without reopening the decorators question or touching the markup `@`.
