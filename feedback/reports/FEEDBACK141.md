# Feedback from a full test run on a Mac: a deeply nested value stops the server

| | |
|---|---|
| App | None: the full test suite, run on a Mac for the dependency updates of 2026-12-24; then small programs that send a value nested deep through each builtin and each kind of markup |
| Quillo | 0.9.11 (db13485f) as released, and main at db1f1cef |
| Model | Claude Opus 5.6 (`claude-opus-5-6`), one session, no subagents |
| Tested with | macOS (Apple silicon), debug and release builds: 28 ways to use a value (as text, JSON, markup, a database's parameter, compared, matched), each on a request's stack and in a function of `parallel`, 31 to 1,000,000 levels deep |
| Q-range | Q-2300 |

What worked well: equality, `unique`, `contains`, `json.stringify`, typed arguments and letting go of a
value looked at their stack already, and hold at a million levels.

## New issues

### Q-2300. A value nested deep stops the server where it is written as text, put in markup or given to a database

| Kind | Detected by | Attempts |
|---|---|---|
| loud: the process ends (a stack overflow), with no line in the log | two tests on macOS, then a run of each way | 1 |

Some walks over a value call themselves once a level and did not look at how much stack was left. A
request has 16 MB of it and a function of `parallel` 512 KB (in a server; a script has more), so the depth that ends the process
depends on where the walk runs.

```quillo
let v = "x"
for i in 0..9000 { v = [v] }
parallel([() => len(str(v)), () => len(`${v}`)])    // in a route: the server ends
```

Measured on the released 0.9.11 (macOS, one request each, then a second one to see whether the server is
there):

| Where | Stops at | What does |
|---|---|---|
| In `parallel` | 6,500 to 6,531 levels for `str` | `str`, a template, `join`, `print`, a map's key, `group_by`, an error that shows the value, `<p>{v}</p>`, `class`, `style` and other attributes, a database's parameter, `url_encode`, `crypto.sha256` |
| In a request | between 9,000 and 1,000,000 | `<p>{v}</p>`, `class`, an island's props, a database's parameter |

JSON from outside cannot do it: it is read to 128 levels at most. The program has to nest the value itself,
as one that makes a tree of a chain of replies does, where each reply answers the one before.

**How it was found.** Rows that share their keys (FEEDBACK140) made one level of the text writer a little
larger in a debug build: 1,856 bytes, so 10,000 levels took more than 16 MB, and two tests failed on macOS
(`the_walks_over_a_deep_value_answer_and_the_server_stays_up` and
`deep_values_compare_and_show_without_stopping_the_server`). CI runs them on Linux alone, where they
passed. A release build's level is far smaller, but nothing held it to the stack either.

| Impact | |
|---|---|
| **Functionality** | Each of these ways gives an answer now, to the same text as before; past 10,000 levels a text says `…` and JSON null, as they did |
| **User** | Before, every visitor lost the server at once, until it was started again. Now a deep value costs its own request alone |
| **Requests** | No change on the wire. Costs are measured below |
| **Security** | Closes a way to stop a server whose program nests a visitor's data thousands of levels deep, mostly inside `parallel`. No data was exposed |

**Fixed** (branch `deep-text`): each of these walks goes down through `value::deeper`, which looks at the
stack from 256 levels on (32 in a debug build) and goes on on a new piece where little is left, as the
others did. A list given to PostgreSQL is written into one text now, where each level copied all that is in
it. Tests: `tests/feedback141.rs`, on both stacks, around each of those depths and at 400,000, and
`a_list_nested_deep_is_an_error_of_its_own_query` in `tests/db_postgres.rs`.

### What it costs

Old and new release builds made alike (macOS, Apple silicon), in turns, the least of 5 to 12 rounds:

| What | Instructions | Cycles |
|---|---|---|
| A request in process: text, JSON, Fortunes, database, compute | -0.1% to +0.0%; text +72 of 7,081 | -2.6% to +0.0% |
| A page of components (`/mine`) | +0.4% | +0.5% |
| `str` of rows | -1.1% | -4.1% |
| `json.stringify` of rows | +0.1% | -1.0% |
| Markup: 200 `<li>`, a class list with a list in it, a list shown | +0.7% | -1.9% |
| A list or a map given to SQLite as JSON | -35.6% | -34.7% |
| A value 200 levels deep, as text and JSON | -1.1% | -1.9% |
| A value 1,500 levels deep, as text and JSON | +7.0% | +11.9% |

The one that costs more is the value that is deep enough to be looked after. Database JSON is faster
because its numbers and texts are written with no copy made first.
