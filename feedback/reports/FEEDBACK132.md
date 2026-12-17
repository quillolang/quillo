# Feedback from the playground's "Run again": two calls that cross

| | |
|---|---|
| App | The playground's page on quillolang.org (`play.qwe` in the website's repo, 673 lines; the component `Playground`, about 440 of them), live at `/play/`. A run starts a sandbox on the server (`play_run`), then a loop asks for its output every 700 ms (`play_log`) |
| Quillo | `quillo 0.9.4 (862ecfb, 2026-12-16)`, the released macOS arm64 binary; the site runs the same release on Linux |
| Model | Claude (Fable 5.2, `claude-fable-5-2`) |
| Tested with | The public page in headless Chrome 159 (five quick re-runs); a 70-line program of the page's shape, in three forms, four cases each, in headless Chrome; the page itself against a stand-in runner whose answers take as long as a test says (`play/test/page.test.mjs` in the website's repo, eight tests); `quillo check`; the compiled bundle and `src/client/runtime.js` read for the cause |
| Q-range | Q-2170 to Q-2189 is this report's block, after FEEDBACK131's Q-2150 to Q-2169. It uses Q-2170 to Q-2172 |

What worked well. The rule that caused this is written down, precisely, in the guide ("The
latest call wins"), and so is the way out: the fix to the page is the guide's own sentence,
"an answer handed to a helper as an argument counts as plain there", and moved thirty lines
without changing one. The compiled bundle is readable: the claims are there as `W.claim`,
which is how the cause was read and not guessed. The stand-in runner for the page's test is
70 lines of Node, since the page talks to its runner through three plain `server fn`s.

**State (2026-12-17):** Q-2170 is fixed in the website's repo (`f73edcc`), not
deployed. Q-2171's guide and book text is written (this branch); its question is open.
Q-2172's message is built (this branch); its question, whether the order is lifted, is
open.

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-800 | The rule Q-800 brought in (the latest call wins) is what dropped the page's sets: see Q-2171 | 1 |
| Q-524 | "used before it is defined" is said for a top-level name, not for a component's function: see Q-2172 | 1 |

## New issues

### Q-2170. The playground stayed on the first run after a second Run, and a save lost its "Saved"

| Kind | Detected by | Attempts |
|---|---|---|
| silent | browser (the public page, then a stand-in runner) | 3 |

Pressing **Run again** while a program was running sometimes left the page on the run that
had just been ended: the button said "Run", the Preview tab said the program has no pages
or showed nothing, and Output ended with `[stopped: a newer run took its place]`. The new
program was running in its sandbox, with no page looking at it. Pressing Run once more
worked. Measured on the public page on 2026-12-16: 2 of 5 quick re-runs.

The same cause had two more faces, found by reading the page once the cause was known, and
measured on the small program below:

- **A save while a program runs lost its note.** `save` sets `note = "Saved"` from its
  answer, and each poll's call claims `note` (the loop sets it when it loses touch with the
  sandbox). A poll begun while the save was on its way took `note`: the program was saved
  and the page said nothing. Measured: the note lost in 2 of 2 orders.
- **A refused second Run could show a line twice.** `run`'s call claimed `next`, the place
  in the output the loop reads from. A poll already on its way then added its lines (a
  fold, always made) and lost `next = r.next`; when the new run was refused, the loop went
  on from the old place and read the same lines again.

What the page wrote, in short:

```quillo
fn poll(g: int) {
    if g != gen || session == "" { return null }
    let s = session
    let r = play_log(s, next)
    if g != gen || s != session { return null }
    // ... sets with the answer: lines, next, running, exit_code, note, tab,
    // and under `if r.gone == true`: running, preview, session
    if running { run_after(700, () => poll(g)) }
}

fn run() {
    let r = play_run(json.parse(ed.filesJson()))
    // ... leaves on an error
    gen += 1
    let g = gen
    session = r.session
    // ... host, preview, lines, pages, next, running, exit_code, tab
    if running { run_after(700, () => poll(g)) }
}
```

The page's own bookkeeping is right: `gen` counts runs, and a loop of an older run ends at
its guard. What it did not count on is Q-2171: starting a sandbox takes about a second, the
loop polls every 700 ms, so a poll's call nearly always begins while `play_run` is on its
way, and that call takes `session`, `next`, `running` and the rest from `run`. `gen += 1`
is made, `session = r.session` is not, and the new loop polls the old session.

Measured with a 70-line program of the same shape (two `server fn`s that sleep, the two
functions above, a `save`), in headless Chrome, the second press made as a poll answers:

| Form | Second Run, the poll answers after the new run | Second Run, the poll answers first | Save, poll answers first | Save, poll answers after |
|---|---|---|---|---|
| As the page was | stays on `s1` | stays on `s1` | no "Saved" | no "Saved" |
| `run` hands its answer to a helper | `s2`, polled | `s2`, polled | no "Saved" | no "Saved" |
| `run` and `poll` both do | `s2`, polled | `s2`, polled | "Saved" | "Saved" |

And on the page itself, against a stand-in runner (`play/test/page.test.mjs`). As the
page was, 3 of the 7 tests then written fail: after a second Run the second run is never
polled, in both orders (30 s waited), and after a refused second Run the output reads
`run 1 line 2 | run 1 line 3 | run 1 line 3 | run 1 line 4`. With the fix: 7 of 7 three
times in a row, then 8 of 8 with one more test added.

| Impact | |
|---|---|
| **Functionality** | A second Run now always takes over, in either order of the answers; a refused one leaves the first run and its output as they were, each line once; a save's note shows while a program runs |
| **User** | A visitor no longer sees "Run" and an empty preview after pressing Run again, and no longer has to press twice. Nothing else on the page looks different |
| **Requests** | No change: the same three calls, at the same times. Before, a sandbox was started that no page polled, and ended after the runner's idle time |
| **Security** | No change |

**Fixed** in the website's repo (`play.qwe`, commit `f73edcc`; not deployed): the answer
of `play_run` is applied by `took(r)` and each poll's by `heard(g, s, r)`, which gives back
how long until the next poll. Their sets are plain ones, so no call takes a state from
another, and `gen` and `session` decide which answer counts, as the page always meant.
Tests: `play/test/page.test.mjs`, new, eight tests in a real browser (both orders of a
second Run; a refused second Run, with no line twice; Stop; a program that ends by itself;
a poll the runner does not answer, tried again after 2 s from the same place; a poll that
does not leave the browser, an error value; a session the runner no longer has). The
playground's other tests pass as before (`examples.test.mjs` 12 of 12, `site.test.mjs` 20
of 20).

**Recommendation:** deploy it with the next website release. It changes one file the
browser gets; the trade-off is a restart of the site (about 13 s, as each deploy).

### Q-2171. A call begun later takes a state from another function's call, whose sets are then not made, and nothing says so

| Kind | Detected by | Attempts |
|---|---|---|
| silent, docs | browser, then reading the compiled bundle and the runtime | 3 |

This is the rule of Q-800, working as written: a set that carries an answer gives way when
another run has set or claimed that state since. It was made for one function called again
(`shown = search(q)` typed quickly), and there it is right. It counts calls, not what each
is for, and three things follow when two different functions share a state:

1. **A claim counts whether or not its set is ever made.** `poll` sets `session` only
   under `if r.gone == true`. Its call still claims `session`, at the call, and `run`'s
   `session = r.session` is dropped even when the poll then ends at its guard and sets
   nothing. The state keeps neither answer.
2. **The program's own guard cannot help.** `if g != gen { return null }` runs after the
   wait; the claim was made before it. A function has no way to say "my answer counts"
   except the helper form.
3. **A function's sets after a wait are made in part.** Of `run`'s sets, the folds and the
   plain ones are made (`gen += 1`, `starting = false`) and the ones with the answer are
   not. The page is left in a state no line of the program describes: run 2, session of
   run 1.

Nothing is said anywhere: not by `quillo check`, not in the browser's console under
`--watch`. Read from the runtime (`W.claim`, `W.latest`, `W.put` in `src/client/runtime.js`)
and the compiler (`claimed`, `set_answer` in `src/client.rs`); measured with the repro
[Q-2171](../repros/Q-2171-a-call-begun-later-takes-a-state-from-another-function-s-call.qwe):
after the second Run, `session s1, run 2`, in both orders of the two answers.

```quillo
fn poll(g: int) {
    if g != gen || session == "" { return null }
    let s = session
    let r = log(s, next)
    if g != gen || s != session { return null }
    next = r.next
    if r.gone == true { session = "" }
    run_after(50, () => poll(g))
}

fn run() {
    let r = start(count)
    gen += 1                 // made
    session = r.session      // not made: a poll's call began while start() was on its way
    next = r.next            // not made
}
```

Could the rule be made to get this right? Three narrower rules were weighed against the
two orders the answers can come in (A: the poll answers after the new run; B: before it),
and against the cases the guide promises:

| Rule | Order A | Order B | What it costs |
|---|---|---|---|
| As today | wrong | wrong | — |
| Only a set made since voids an answer, not a claim | right | wrong: the poll did set `next` and `running` | answers show in the order they come until the newest lands (the flicker Q-800 removed) |
| A claim counts only among calls of the same function | right | right | two handlers that load one state (`rows = all()`, `rows = mine()`) no longer order each other: the older answer lands last |
| A handler's call outranks a timer's | right | right | a push or a poll that brought newer data is overwritten by a handler's older answer |

No rule gets every case, because "which answer is newer" is here a fact about the program
(a run counter), not about time. So the rule stays, and the program says it: the helper
form, which the guide already had as one sentence.

| Impact | |
|---|---|
| **Functionality** | No change in what Quillo does. The guide and the book now show the case and the way to write it |
| **User** | A developer whose loop and handler share a state reads why a set was not made, and what to write, where before nothing pointed at the rule: here it took reading the runtime |
| **Requests** | No change |
| **Security** | No change. (A dropped set is no door: it leaves a state as it was) |

**Done:** USERGUIDE.md ("Two functions, one state", under "The latest call wins"), book
chapters 21 and 23, and the website's `guides/async.md` carry the example and the helper
form.

**Recommendation:** also say it where it happens. Under `--watch`, when a set that carries
an answer gives way to a claim made by a *different function*, the browser's console says
so once per pair: ``run: `session = …` (play.qwe:367) was not made: `poll`'s call began
since (the latest call wins; hand the answer to a helper to make it always)``. Typing
quickly in a search box stays quiet (the same function). The trade-off: `W.claim` has to
keep which function claimed, in a `--watch` page only, and a page that relies on the rule
across two functions on purpose sees a line it does not need. A `quillo check` warning was
weighed and is not recommended: it would have to fire on every page where a timer and a
handler load the same state, most of which are fine.

**Question:** should a `--watch` page say in the console when one function's set gave way
to another function's call?

### Q-2172. In a component, a function cannot call one written below it, and the error does not say that is why

| Kind | Detected by | Attempts |
|---|---|---|
| loud, limitation | `quillo check` | 1 |

Moving `run`'s sets into `took` and writing `took` below `run` gave:

```
main.qwe:44: error: unknown name `took`
```

`took` was there, six lines down. At the top level a function may call one written below
it; in a component it may not, and the message is the one for a name that does not exist
(Q-524 made it "used before it is defined" for top-level names only). It also means two
functions of a component cannot call each other: `poll` calling `heard`, and `heard`
starting the next `poll`, had to be written with `heard` giving back the wait and `poll`
starting the timer.

```quillo
component A() {
    state n = 0
    fn first() {
        second()
    }
    fn second() {
        n += 1
    }
    <button onclick={first}>{n}</button>
}
```

Repro: [Q-2172](../repros/Q-2172-a-component-s-function-cannot-call-one-written-below-it.qwe).
Read from the compiled bundle: the browser's code declares every function of a component
first (`let $poll_5,$run_15;`) and fills them in order, so a call to a later one would
work there; it is the check, and the server's render, that take them in order.

| Impact | |
|---|---|
| **Functionality** | No change today. With the message: none either. With the order lifted: two functions of a component may call each other |
| **User** | A developer reads "unknown name" for a name they can see, and looks for a typo; the fix (move it up) is one guess away, the reason is not said |
| **Requests** | No change |
| **Security** | No change |

**Fixed (the message; branch `feedback132`):** `quillo check` now says, at each call above
the function, a closure's call too:

```
main.qwe:44: error: `took` is defined below (line 50): a `fn` inside a component or a function is written above what calls it
```

It is `Checker::read_before` in `src/check.rs`, which already said "used before it is
defined" for a `let`; a closure that reads a later `let` stays fine, since it runs after
it. Tests: `tests/feedback132.rs` (a component, a function, a closure, several calls, two
functions that call each other, names in other letters and 300 letters long, and the
orders and names that must read as before). The browser compiler's own message, seen only
with `--no-check`, is as it was. A `state` written below a function that sets it still
says `cannot assign to n: it was never declared (use let n = …)`: the same family, not
changed here.

Measured: the old check and the new one, over 4,917 programs (the website with its
plugins' examples, the components repo, Quillo's own examples, tests and repros, the
examples and starter repos), say the same 34,974 lines but one, this repro's. The check's
time, in instructions, old and new built the same way and run in turn: the same on real
programs (the website's `main.qwe` +0.01%, inside the noise), and less on two files made
to hurt (3,000 unknown names above 3,000 local functions, -0.65%; 3,000 calls each above
its function, -3.84%). The numbers are in the commit.

**Recommendation:** then let a component's functions see each other whatever their order,
as top-level functions do, with the rule Q-514 has for a top-level `let`: a function that
reads a state or a `let` written below it is an error at the call that comes too early.
The trade-off: the check, the browser compiler and the server's render all read a
component's body in order today (`--no-check` shows the compiler refusing it too), so all
three change.

**Question:** should a component's functions be able to call each other whatever their
order, as top-level functions do?

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| "The old loop's answer comes late and writes stale state back" | That is what the timings on the public page looked like: the old poll answered 60 ms after the new run | Wrong: the loop's guard works. The new run's own sets were the ones not made | An hour: a wrong reading in the release notes, a repro built to show the wrong thing |
| A repro whose `run` set `session = \`s${g}\`` | Shorter | It passed: a set with no answer in it is always made. Only `session = r.session` gives way | One run in Chrome |
| `fn took(r)` below `run` | It reads in the order things happen | `unknown name` (Q-2172) | One `quillo check` |
| `heard` starting the next `poll` | As the page's `poll` did | The two would call each other (Q-2172); `heard` gives back the wait | One rewrite |
| `lsof -i :PORT` before each server | The usual port check | It hung for minutes: another program's 1,000 stuck processes on this machine. `netstat -an` answered | Two stalled commands |

## Limitations

- The public page's fault was measured five times, by hand timing; the two orders were then
  made on purpose only in the small program and against the stand-in runner, never against
  the real sandbox.
- The save's lost note was measured on the small program, not on the page: saving needs a
  sign-in, and a local save answers in a few milliseconds, too fast for a poll to begin
  meanwhile.
- All browser runs were on one machine, under heavy load from another program; times in
  the tests have margins of 300 ms or more for that reason.

## Edge cases checked that behave well

- A poll that is on its way when a new run takes over ends at its guard and sets nothing.
- A second Run that is refused leaves the first run's loop going, with each output line
  once.
- A program that ends by itself ends its loop: no poll after the one that said so.
- A session the runner no longer has ends the run on the page, with no poll after.
- A poll the runner fails to answer is tried again after 2 s, and no line is lost.
