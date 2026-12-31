# Feedback from two tests that failed now and then in CI

| | |
|---|---|
| App | None: two tests of 0.9.15's CI, each on code that had passed them before |
| Quillo | 0.9.15 (d918543a) as released |
| Model | Claude Opus 5.6 (`claude-opus-5-6`), one session, no subagents |
| Tested with | macOS (Apple silicon); the CI log of run 51942989959 (Linux) |
| Q-range | Q-2310 to Q-2311 |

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

Tests: `tests/feedback144.rs` (6; 4 fail on 0.9.15), under `--watch`, `--reload`, `--instances 2` and
`--no-check`.

### What it costs

The time from a save to the first answer of the new version, a program of 300 functions, release builds, old
and new in turn, 120 saves each, medians (macOS, Apple silicon):

| | 0.9.15 | New |
|---|---|---|
| `--watch` | 45.5 ms | 41.9 ms |
| `--reload` | 45.6 ms | 42.9 ms |

The first version was 6 ms slower, with its second look at the files after the 30 ms wait. Both looks are
within it now. Answering a request is not touched.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| Another file saved while one is empty | held back, and loaded with it once it has text |
| A file emptied once nothing uses it | holds nothing back |
| A `.env` emptied | the program is loaded again; a line taken out keeps the value it had, as the guide says |
| A new, empty migration under `--watch` | waits, and is applied once it has a statement |
| A program that never loaded, then emptied | its page says that it is empty |
