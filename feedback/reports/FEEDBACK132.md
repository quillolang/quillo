# Feedback from the playground's "Run again": two calls that cross

| | |
|---|---|
| App | The playground's page on quillolang.org (`play.qwe` in the website's repo, 673 lines; the component `Playground`, about 440 of them), live at `/play/`. A run starts a sandbox on the server (`play_run`), then a loop asks for its output every 700 ms (`play_log`) |
| Quillo | `quillo 0.9.4 (862ecfb, 2026-12-16)`, the released macOS arm64 binary; the site runs the same release on Linux |
| Model | Claude (Fable 5.2, `claude-fable-5-2`) |
| Tested with | The public page in headless Chrome 159 (five quick re-runs); a 70-line program of the page's shape, in three forms, four cases each, in headless Chrome; the page itself against a stand-in runner whose answers take as long as a test says (`play/test/page.test.mjs` in the website's repo, eight tests); `quillo check`; the compiled bundle and `src/client/runtime.js` read for the cause; for Q-2173, fifteen small programs through the check, a start and a request, one of them in headless Chrome, and a probe build of the check over 4,917 programs; after CI, nine more programs on the server, six of them in headless Chrome too, and the 8,803 programs written in the test files through three builds of the check |
| Q-range | Q-2170 to Q-2189 is this report's block, after FEEDBACK131's Q-2150 to Q-2169. It uses Q-2170 to Q-2174 |

What worked well. The rule that caused this is written down, precisely, in the guide ("The
latest call wins"), and so is the way out: the fix to the page is the guide's own sentence,
"an answer handed to a helper as an argument counts as plain there", and moved thirty lines
without changing one. The compiled bundle is readable: the claims are there as `W.claim`,
which is how the cause was read and not guessed. The stand-in runner for the page's test is
70 lines of Node, since the page talks to its runner through three plain `server fn`s.

**State (2026-12-17, evening):** the four questions were answered that day. Q-2170 is
fixed in the website's repo (`f73edcc`) and live since 12:37 UTC (five of five second
presses of Run on the public page were followed by the new run's polls). Q-2171: decided,
one console line for each pair of functions, in `--watch` pages only; built on this branch
(2026-12-18), with its guide and book text. Q-2172: decided, the
order is lifted for functions only (a `let` or a `state` is still written above the
functions that read it); built on this branch (2026-12-18). Q-2173: decided, the check
refuses both forms; built on this branch.

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-800 | The rule Q-800 brought in (the latest call wins) is what dropped the page's sets: see Q-2171 | 1 |
| Q-524 | "used before it is defined" is said for a top-level name, not for a component's function: see Q-2172 | 1 |
| Q-688 (FEEDBACK54) | Under `--watch` a line added above a component changes its code when it has a named function, so hot reload puts it in the page again: the message for wrong arguments carries the function's line (`"slow(), main.qwe:8"`, since FEEDBACK108). Met in Q-2171's test; not changed here | 1 |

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

**Decided 2026-12-17: yes, one line for each pair of functions, under `--watch` only. Built
2026-12-18 (branch `feedback132`).** On this issue's repro, the second press of Run says:

```
quillo: `session = …` in `run` (main.qwe:60) was not made: `poll` made a call since, and the latest call wins. To make it whatever other functions do, hand the answer to a helper that sets it ("Two functions, one state" in the guide)
```

| In one page, a slow answer on its way, then | The console |
|---|---|
| another function's call for the same state | one line, the first time |
| the same two functions again | nothing |
| the same function again | nothing |
| a plain set (`v = "cleared"`) | nothing: no call took the state |
| a handler with no name, `onclick={() => { … }}` | one line, "the function at main.qwe:21" |

How: a `--watch` page's own code names the function at each claim (`W.claims`), and the
function and the state at each set with an answer (`W.gave`), which the runtime
compares (`src/client/runtime.js`, lines that only development bundles carry;
`FnCtx::who` and `claimed` in `src/client.rs`). The lines are read from the stack, as an
error's are (`placed`): written into the code, as a first version had them, a line added
above a component changed its code, and hot reload put it in the page again. Without
`--watch` a page is sent what it was sent, the runtime to the byte. Tests:
`tests/feedback132_page.rs`, the table above in Chrome, and the code before and after a
line added above.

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
defined" for a `let`; a closure that reads a later `let` is passed as before (what
that then does on each side is Q-2173). Tests: `tests/feedback132.rs` (a component, a function, a closure, several calls, two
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

**Recommendation:** then let the functions of a component, and of a function, see each
other whatever their order, as top-level functions do. Only functions: a `let` or a
`state` is still written above the functions that read it (Q-2173), so the rule stays one
a reader can check by eye. The trade-off: the check, the browser compiler and the server's
render all read a body in order today (`--no-check` shows the compiler refusing it too),
so all three change.

**Question:** should a component's functions be able to call each other whatever their
order, as top-level functions do?

**Decided 2026-12-17: yes, for functions only. Built 2026-12-18 (branch `feedback132`).**
The `fn`s of a component, of a function, and of a block in one, use each other whatever
their order. What runs while the body is still being made does not:

| In a body | Now |
|---|---|
| A `fn` calls one written below it, itself, from a lambda in it, from a `fn` in it, or as `x.f()`; two call each other | passed |
| The body's own line, or a lambda written in one, calls a `fn` written below | refused: `` `helper` is defined below (line 3): only another `fn` may use a `fn` written below it, so write `helper` above this line `` |
| The body's own line calls a `fn` above it which uses one still below, itself or through others | refused: `` `first` uses `second`, itself or through a function it calls, and `second` is defined below (line 6): write `second` above this line, or this line below it `` |
| A `let` or a `state` below a function that reads it | refused, as before (Q-2173) |

The server needed nothing: a local `fn` looks names up when it runs, so a forward call
always worked there under `--no-check` (11, from `second() + 1`). The check and the
browser's compiler now keep the `fn`s of a body from its first line, and find them only
from another local `fn`'s code. Measured, on the server and in headless Chrome:

| Program | The server | The browser |
|---|---|---|
| `first` calls `second` below it; two that call each other; a lambda and a `fn` inside a `fn`; `3.b()` | the same | the same |
| `go` calls `load` below it, and `load` waits on a `server fn` | | `n` 2, then "done": `go` waits for it, as in the old order |
| Twelve functions in no order, each calling another, the last one waiting | | 21, as in the old order |
| A state set from an answer through two functions, the later call answering first (Q-800) | | the later call's, as in the old order |
| A component's or a function's `fn helper`, above which another calls `helper`, and a `fn helper` at the top level | own | own (0.9.4: top, with no word from the check) |
| An inner block's `fn helper`, called in that block above its line, inside a `fn` of a body with a `helper` of its own below | outer, then inner | outer, then inner |

A function that waits makes its callers wait, and a caller above it is compiled first. So
the compiler takes it as one that does not wait, and where its line shows otherwise,
compiles that body again with it, and all that call it, known. The result has the size of
the old order's, to the byte, in the two programs compared. A first version learned one
function in each pass: 400 in a chain took 6.1 seconds to start, and take 0.09 now (0.05 in the old
order, 0.32 in a shuffled one).

Found on the way, by writing the neighbouring local functions of 31 programs in the
reverse order and comparing what the check says (it says the same of all 31 now): a closure's use of an outer `fn` still
below was not marked as one of a `fn` above is, so a `let` of that name under the closure
passed, and read "inner" on the server and "outer" in the browser. It is refused as Q-2173
has it. And the list of lines no test ran showed a
worse one before it was pushed: a `state` whose first value is a block with such a pair of
functions passed the check and did not start (`` `b` waits, and is compiled again ``, the
compiler's word to itself). Local functions are rare in what is written: about 200 in the programs looked at,
nearly all of them in Quillo's own tests.

How: `src/check.rs` (`Later`, `Fwd`, `later_named`, `later_reached`), `src/client.rs`
(`Local::Later`, `later_use`, `later_called`, `later_waits`, `later_gives`,
`FnCtx::redo`). Tests: `tests/feedback132.rs` (seven more) and
`tests/feedback132_page.rs` (five, on the server and in Chrome, each waiting shape
beside its old-order twin; with the two parts that
carry an answer and a wait to the callers above taken out, two of them fail). Nine tests
of the message built first say the new words, or pass where they were refused, by this
decision; the commit names them. The browser's code of 711 programs with components is byte for
byte what it was. Over 7,016 programs (the website with its plugins, the
components, the apps and examples on this machine, Quillo's own) and the 8,827 written in
`tests/*.rs`, the check says what it said, but for this report's own tests.

Check time, instructions, against 926ed442 (before Q-2173), on a quiet machine, a copy of
one binary within 0.03% of it on most files: the website's `main.qwe` +0.03%, inside the
noise; 3,000 `let`s holding functions -3.0%; 3,000 lambdas in one function -0.08%; 1,500
components of three local functions +0.16%. Q-2173 and its fix had cost the second and the
third 0.16% and 0.34% (its text said under 0.01%, counted by hand: wrong). They are won
back by not copying each name into the list of variables that hold a fixed address, which
in most programs is empty.

Left as it is: in production the browser's code carries one unused template for each local
function with markup in it, from the pass that finds out whether it waits. That was so
before (a component with one such function: three templates, one of them unused).

### Q-2173. A closure may read a `let` written below it on the server; the browser does not start, or silently reads the name outside

| Kind | Detected by | Attempts |
|---|---|---|
| silent | probes of Q-2172's neighbours (the check, a start, a request), then a browser | 1 |

Found after Q-2172, while probing its neighbours (a `let` or a `state` written below a
function that uses it). Inside a function, a
closure (a lambda or a local `fn`) that reads a name written below it is read in two ways:
the server looks the name up when the closure runs, in the function as it then stands; the
browser's compiler, and the check, give the name its place when the closure is written.
The check passes all of it. Measured on 0.9.4 and on this branch, the same:

| Program | `quillo check` | The server | The browser |
|---|---|---|---|
| `let total = () => base + 1`, then `let base = 10`, then `total()`, in a function only the server runs | ok | 11 | — |
| The same function, called by a component's handler | ok | — | no start: ``` `outer` (compiled for the browser, where it runs for <H>, called at h.qwe:10): unknown name `base` ``` |
| The same lines in a component's body, as a lambda or as a `fn` | ok | — | no start: ``<B> (compiled for the browser): unknown name `base` `` |
| A `base` outside as well: `let base = 1`, and inside a local function `let f = () => base`, `let base = 2`, `f()` | ok, and "unused variable `base`" for the inner one | 2 | 1 |
| On the server, a local `fn` that reads `base`, called before and after the inner `let base = 2` | ok, the same warning | "1 then 2" | — |

The fourth row is the silent one, and the repro
([Q-2173](../repros/Q-2173-a-closure-reads-a-let-written-below-it-on-the-server-and-the-one-outside-in-the-browser.qwe)):
the page as the server renders it says 2, and the same function called by a button says 1.
The compiled code shows why: `$f_5=function(){…return $base_1;};$base_6=2;`. The check's
warning is the browser's reading (the inner `base` is the one nobody reads there), and
nothing says the server reads the other.

```quillo
fn outer() {
    let base = 1
    fn pick() {
        let f = () => base
        let base = 2
        return f()          // the server: 2; the browser: 1
    }
    return pick()
}
```

How often: a probe build of the check, which prints each closure's read of a `let`
written below it, found none in 4,917 programs (the website with its plugins' examples,
the components repo, Quillo's own examples, tests and repros, the examples and starter
repos). The fourth row's form is not what the probe counts; it needs one name both outside
and below, and it draws the "unused variable" warning. That the check passes such a read
is pinned by two lines of `tests/feedback45.rs` ("it runs after it, so fine", from Q-524's
review): right for the server, and never tried in a browser then.

Quillo already says the stricter thing for a closure and its own `let`
(`let again = () => … again() …`): ``` `again` does not exist until its `let` ends: a
function that calls itself is a `fn` ```.

| Impact | |
|---|---|
| **Functionality** | Today one function can answer 2 on the server and 1 in the browser, and a program the check calls ok can fail to start. With the recommended check both are errors before anything runs; neither side's running code changes |
| **User** | A developer sees `ok` from `quillo check` (and no mark in the editor), then a start that fails on the host; or a number that changes after the first click, with no error anywhere. A visitor sees the server's value first and the browser's after |
| **Requests** | No change |
| **Security** | No change: what the server decides, it decides on its own reading; the browser's other value is what is shown |

**Recommendation:** hold one rule in the check, the one it states for a `let`'s own closure
and (since Q-2172) for a local `fn`: inside a function or a component a name exists from
its `let` down. (1) A closure's read of a `let` written below it becomes "used before it is
defined", as a plain read is. (2) A `let` that defines again a name a closure above it, in
the same function, already reads is an error naming both lines. The server and the browser
stay as they are and can no longer differ on a program the check passes. The trade-off: a
server-only program that does this (none of the 4,917) moves a `let` up; the two pinned
lines of `tests/feedback45.rs` change, by this decision; under `--no-check` the two
readings remain. The other way, the browser reading names when a closure runs as the
server does, needs every such read looked up at run time in the browser, and keeps "1 then
2" as a thing a function can say.

**Question:** should `quillo check` refuse a closure that reads a `let` written below it,
and a `let` that defines again a name a closure above it already reads, so the server and
the browser cannot differ?

**Decided 2026-12-17: yes, the check refuses both forms. Fixed (branch `feedback132`).**
Before building it, the second form was measured in one page with ten variants, the same
function called as the server renders and by a button:

| Variant | The server | The browser | The check now |
|---|---|---|---|
| The repro: the name outside is the function's around | 2 | 1 | refused |
| The name outside is the program's (`let rate = 1` at the top) | 2 | 1 | refused |
| The name outside is a parameter | 2 | 1 | refused |
| The closure and the `let` are in an `if` block of the function | 2 | 1 | refused |
| A local `fn` reads it in place of a lambda | 2 | 1 | refused |
| The closure sets the name (`b = 5`), then both are read | 5 and 1 | 2 and 5 | refused |
| A local `fn` below, of the name of a function of the program's that the closure calls | 2 | 1 | refused |
| The closure is called before the `let` and after it | 1 then 2 | 1 then 1 | refused |
| A second `let` of the name in the same scope as the first | 2 | 2 | passed: one variable on both sides |
| The `let` is in a later block, which the closure is not in | 21 | 21 | passed |

So the rule the check holds is narrower than "any `let` of that name below": a `let`, a
`state` or a local `fn` is refused when a function written above it, in its block or in a
block inside it, uses that name from outside the block.

```
main.qwe:5: error: `base` is defined here, below a function that uses `base` (line 4): that function would find this one on the server and the one from line 2 in the browser, so rename one, or write this line above the function
```

It names the line of the last such function, and what the name is outside: a line, another
file's line (`lib/m.qwe:1`), or "the builtin" (`let len = 3` below `() => len(xs)`). The
"unused variable" warning no longer comes with it. The first form is said in the words a
read in the function's own lines already had, at the closure's line:

```
main.qwe:2: error: `base` is used before it is defined (line 3)
```

A set is a use as a read is, and a `state` is held as a `let` is: a `state` written below
the functions of a component that read it or set it now says this at each of them, where
the read was ``unknown name `n` `` and the set ``cannot assign to `n`: it was never
declared (use `let n = …`)``. At the top level nothing changes: a function may read a `let`
written below it (Q-514 holds the call that comes too early). What a function the closure
calls reads is not the closure's read, and `r.total` on a record is no use of a function
named `total`.

How: `src/check.rs`. Each name a function written inside a block finds outside itself is
marked on its binding with the number of that function's own scope (`Var::cap`, four bytes
in room the struct had; `lookup`, the assignment, `closure_uses`). A `let` asks the
bindings of its name around it for a mark newer than its own scope
(`defined_under_a_reader`): a scope that was there when the function was written, and is
still there, is a scope around that function. The first form is `read_before`, which no
longer passes a closure's read. A quiet check of another function's body, and a handler's
last lines, mark nothing. Tests: `tests/feedback132.rs` (nine more: both forms, a
component's `state`, the ten variants, a function two closures deep, a called function's
own reads, another file's name, names in other letters and 300 letters long, 300
functions with one error each, 2,000 closures with none). Three existing assertions
changed, by this decision: the two lines of `tests/feedback45.rs` named above and one of
`tests/cover_check.rs` (a lambda's read of a `let` below it, there even called above it),
which pinned such a read as passed.

Measured: the old check and the new one say the same 34,974 lines over the 4,917 programs:
none has either form. The check's time in instructions, the branch's tip and this build,
built the same way and run in turn (medians of 21 to 81 runs; the same binary under two
names differs by up to 0.01% on a quiet machine, 0.06% on a busy one): the website's
`main.qwe` -0.01% to -0.06%, inside that; and files made to hurt, 3,000 handlers of one
component that read and set 40 states +0.05% to +0.11%, 3,000 lambdas in one function
+0.01% to +0.04%, 1,500 components of three local functions each +0.06% to +0.16% (about
100 instructions for each local function), the two files of Q-2172 +0.00% to +0.03%. A
first version, with a mark of eight bytes, cost 0.1% on every file; a try at paying for it
by keeping one copy of each `let`'s name where the check keeps two made the website's
program 0.05% faster and scopes of 3,000 names 0.3% to 0.6% slower, and was taken out.

**Found by CI on that commit (7735a00a), fixed in the next.** Two programs of
`tests/feedback66.rs` no longer passed: a function in a `let`'s own value is not a
function written above the `let`, and both rules took it for one (the first commit had
taken out the pass a closure's read used to have). Measured, the same lines on the server
and in headless Chrome:

| A function in the `let`'s own value | The server | The browser | The check now |
|---|---|---|---|
| Kept by the value, no such name before: `let me = { name: "me", self: () => me.name }` (FEEDBACK66's Q-950), and two functions deep | me | me | passed (the first commit refused it) |
| Run by `map` there and then, with a `k`, a parameter `p` or a global `g` before: `let k = map([1], (x) => x + k)` (FEEDBACK66's test) | 4 6 11 | 4 6 11 | passed (the first commit refused it) |
| The same with `filter`: `let rows = filter(rows, (r) => r.id != rows[0].id)` | 2 | 2 | passed |
| Kept by the value, with a `k` before: `let k = { v: 2, get: () => k }` | "the new one" | "the one before" | refused |
| The value is the function, with an `n` before: `let n = () => n` | fn | int | refused |
| A function `map` gives back, with a `k` before: `let k = map([1], (x) => () => type_of(k))` | list | int | refused |
| Run by `map` there and then, no such name before | the request fails: ``unknown name `k` `` | read before its `let` (from the compiled code's rule, Q-950) | refused: "used before it is defined" |

So a function written in the value counts as one above the `let` unless one of the list
builtins (`map`, `filter`, `find`, `any`, `all`, `sort_by`, `count`, `group_by`, `reduce`)
calls it there and then, as their argument written in place, or inside such a function. A
function given to the program's own function counts, whether that one calls it at once or
keeps it: the check cannot tell, and the words say when it differs:

```
main.qwe:4: error: `k` is defined here, and its value holds a function that uses `k` (line 4): run after this line, that function finds this `k` on the server and the one from line 2 in the browser, so rename one
```

How: `src/check.rs`, a stack of the `let`s whose value is being checked (`OwnLet`: the
name, the scope's number before the value, and the functions run at once there, which the
two call sites of a builtin's lambda mark, `runs_at_once`). Where a function in the value
marks a binding of the `let`'s name from before (`own_kept`), the `let` keeps the mark
from before it for a function run at once, and that function's own for one the value
keeps; `read_before` passes a kept function's read. `state` and a pattern's names are not
given first in the browser and stay as they were. Tests: two more in
`tests/feedback132.rs`. And before pushing this time, each of the 8,803 programs written in
`tests/*.rs` went through the check of 926ed442, of the first commit and of this one: this
one differs from 926ed442 only in the programs of this report's tests and of the three
assertions the decision changed, and in one the interpreter loads with no check
(`tests/feedback65.rs`, two lambdas that call each other, now "used before it is defined"
by the decided rule); the first commit differed in the two of `tests/feedback66.rs` as
well. The 4,917 programs: no line differs from 926ed442.
Check time on a busy machine: the website's `main.qwe` inside the noise (-0.04% least,
+0.02% median against 926ed442); files made to hurt up to 0.1% more than the first commit
(3,000 `let`s holding functions +0.16% against 926ed442), where a second run with two copies
of one build differed by 0.35%. Measured again on a quiet machine: the website's none,
3,000 `let`s holding functions +0.16%, 3,000 lambdas +0.34%; won back with Q-2172.

### Q-2174. A function that waits, called on a value in a component's function, is not waited for

| Kind | Detected by | Attempts |
|---|---|---|
| silent | a test of Q-2172, then a browser | 1 |

`x.f()` is `f(x)` for a function of the program's. In a component's own function the two
differ when `f` waits on a `server fn`. Measured on 0.9.4's code (862ecfb) and on this
branch, the same:

| In a component, `fn dbl(x) { return twice(x) }`, `twice` a `server fn` | `quillo check` | After a click |
|---|---|---|
| `fn go() { n = dbl(5) + 1 }` | ok | 11 |
| `fn go() { n = 5.dbl() + 1 }` | ok | 0, and nothing on the page says why |
| `onclick={() => { n = 5.dbl() + 1 }}` | ok | 11 |

Read from the code: a value's own method of that name comes first, so outside a handler
the compiler does not wait for the component's function (Q-420, for functions handed to
the page that must be able to throw at once).
Repro: [Q-2174](../repros/Q-2174-a-waiting-function-called-on-a-value-is-not-waited-for.qwe).

| Impact | |
|---|---|
| **Functionality** | A state is not set, in one spelling of a call that works in the other |
| **User** | A developer sees `ok` and a button that does nothing; a visitor, a button that does nothing |
| **Requests** | No change: the `server fn` is called, its answer is lost |
| **Security** | No change |

**Recommendation:** wait for it there too when the value surely has no method of its own
(a number, text, a list, a record the check knows), and let `quillo check` say "write
`dbl(x)`" where it cannot know. The trade-off: a second rule about receivers in the
compiler, against the check alone, which is simpler and asks the developer to respell it.

**Question:** should `5.dbl()` wait as `dbl(5)` does where the value is known, with the
check naming the rest?

**Decided 2026-12-18: yes. Built the same day (branch `feedback132`).** "Known" is read off the
code, by one function that the compiler and the check both ask (`src/plain.rs`), so each call
the page does not wait for is said and no other: a number, text, a template, a list, an
arithmetic result or a comparison, `null`, what `str`, `len`, `split` and the like give, a
parameter typed as one of these, and a variable of the component given nothing else in any of
its functions. Elsewhere:

```
main.qwe:17: warning: this does not wait for `save`, which waits on the server, as `row` may have a `save` of its own: if you mean yours, write `save(row)`, which waits
```

In Chrome: `5.dbl() + 1` gives 11, a variable's 62, a sum's 8; a map's own `dbl` is the one
called; and Q-420's function, given to a Promise and calling `ctx.resume()`, still waits for
nothing. The check says nothing new of 7,016 programs and of the 8,827 in `tests/*.rs`, and
the browser's code of 713 is what it was. Not covered: `5.dbl` with no brackets, and a call in a
top-level function, which the compiler waits for where the value is known and the check does not
speak of, as it may run on the server. Tests: `tests/feedback132.rs` and
`tests/feedback132_page.rs`.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| "The old loop's answer comes late and writes stale state back" | That is what the timings on the public page looked like: the old poll answered 60 ms after the new run | Wrong: the loop's guard works. The new run's own sets were the ones not made | An hour: a wrong reading in the release notes, a repro built to show the wrong thing |
| A repro whose `run` set `session = \`s${g}\`` | Shorter | It passed: a set with no answer in it is always made. Only `session = r.session` gives way | One run in Chrome |
| `fn took(r)` below `run` | It reads in the order things happen | `unknown name` (Q-2172) | One `quillo check` |
| `heard` starting the next `poll` | As the page's `poll` did | The two would call each other (Q-2172); `heard` gives back the wait | One rewrite |
| A probe that named a variable `later`, and a function `count` | Ordinary words | `later` is a builtin module and `count` a builtin: the check said other things than the one probed | Two runs |
| `lsof -i :PORT` before each server | The usual port check | It hung for minutes: another program's 1,000 stuck processes on this machine. `netstat -an` answered | Two stalled commands |
| Q-2173's first commit, tested with the report's own test files and two others | They were the files that checked the changed rule | CI: two of `tests/feedback66.rs`'s programs (a function in a `let`'s own value) no longer passed; `main` was not moved | One CI run, and a second commit |
| "Under 0.01%", for what Q-2173's fix costs the check, in a commit message | Counted by hand, as the machine was too busy to measure | 0.16% and 0.34% on two files made to hurt, once measured | A correction, and an hour to win it back |
| An exemption for every function in a `let`'s own value | Simpler | A probe in Chrome: a function the value keeps, with the name there before, reads "the new one" on the server and "the one before" in the browser | One build |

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
- A closure made outside a block does not see a `let` of the same name inside that block:
  1 on the server, which is also how the check reads it.
- A closure that calls the `let` it is the value of is refused by the check, with the way
  to write it (`fn`).
- At the top level a function reads a `let` written below it: 11 on the server, and the
  browser's code reads it by name when called (`G["base"]`, read from the bundle). A call
  that comes too early is the check's error (Q-514).
