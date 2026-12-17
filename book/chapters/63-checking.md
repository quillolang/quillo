# Checking

`quillo check app.qwe` finds mistakes without running the program, and `quillo run`
does the same first. Types are sets of possible types, and code without annotations
is `any`, so only definite mistakes are reported, and annotations make the checks
stricter. Its types are sets of twelve kinds (`null bool int float dec str list map fn
html response error`), lists with what they hold and maps with their fields. It reports
unknown names (with suggestions), names used before they are
defined (the `fn`s of a component, or of a function, may use each other whatever their
order, as the top level's do, but the body's own lines, and a lambda written in them, use a
`fn` only below it: a call above says which line the `fn` is on, *since 0.9.5*;
FEEDBACK132.md, Q-2172; branch feedback132; and inside a function or a component a name exists from its line down for a
closure too: a lambda or a local `fn` that reads or sets a `let` or a `state` written
below it is refused, and so is a `let`, written below such a function, of a name the
function already uses from outside, which the server would read as the new one and the
browser as the old one (a function in that `let`'s own value too, unless `map` and the like
run it there and then), *since 0.9.5*; FEEDBACK132.md, Q-2173; branch feedback132), names defined twice, names a file did not take, wrong argument counts and types (for builtins too), operators that can never
work, division by a written zero, return and error types, effects, view and component props,
component code that cannot run in a browser, route mistakes, and calls like `last(xs)`
where a variable of yours named `last`, known not to be a function, hides the builtin.
Also: a parameter, a record's field, or a local `fn` or `state` named twice; a pattern's
type the program has not (`Usr`); a type that names itself with nothing between (`type Ab
= Ab | int`, see [Records](#records)) *(since 0.8.9)*; a `let` or a `match` that cannot match what it is given
(`let [a, b] = [1]`, `match x { }`); a lambda called with the wrong number of arguments,
by its `let` name or given to `map`, `filter`, `reduce`, `sort_by` and the like; a list
whose item is not what `list<T>` takes (`[1, "a"]` for `list<int>`); a field `request`
does not have (`request.qurey`); top-level code calling a function that reads a
global defined further down; a name bound twice in one pattern (`[x, x]`), a name two
tested fields bind used (`{ user.id: int, order.id: int } => id`), and a route binding
one name by two of its path, query and request patterns; and `every` and `schedule` as
the start reads them, their written-out arguments (`every(0, f)`, a cron field `60`,
`@reboot`) and a job or tick named twice where both calls surely run (see [Scheduled
jobs](#scheduled-jobs)); and a page state read where no page is made: in a `server fn`, at
the top level as the program loads, in what `every`, `schedule`, `ready`, `udp.listen` and
`channel.on` run, and in a `fn mcp` tool, there or through a function or a component it
shows (see [Page state](#page-state)) *(since 0.8.28: a `server fn`'s alone)*.
When a call to a function of your own named like a builtin (`notify`, `first`) has the
wrong arguments, the error says so: this `notify` is the program's own, from line 1,
which hides the builtin `notify`.

A program source (`.qwe`, `.qwer`) is read only as a regular file of at most 16 MiB, and one
program's sources come to at most 32 MiB together for `quillo check`, the language server and
`quillo docs`; other files (`app.toml`, `quillo.policy`, `public/` style sheets and scripts)
are read up to 64 MiB, so a cloned repository's link to `/dev/zero` or a FIFO is refused
(`cannot read ...: it is not a regular file`) rather than read for ever *(since 0.8.7: a link
to `/dev/zero` ate memory)*. The program or
`--policy` named on the command line may be a pipe or device under `/dev` or `/proc`
(`quillo run <(...)`, `quillo run /dev/stdin`): it is read once *(since 0.8.7:
`quillo run <(...)` printed nothing)*. `.env` and `--env-file` are
read as they come.

A file's name and the program's text in a message (`quillo check`'s, `quillo fix`'s, a run's,
a reload's, the MCP door's) are written with the characters a terminal acts on escaped, as a
text writes them: control characters, DEL, C1, U+2028 and U+2029 and the bidi marks are
`\u{1b}` and the like *(since 0.8.11: a file named with `ESC[1A ESC[2K` in it erased the
line above)*.

Its warnings: an unused variable (name it `_x` to keep it); a function named like a
builtin, or a variable named like a module; a line starting `-x` that does nothing;
`||`, `&&`, `!`, `if` or `? :` on a value known to be a string or a number; text compared with a number
by `==` or `!=`, looked for with `contains` or `index_of` in a list of numbers, or given a
`match` arm of numbers, which is never equal *(since 0.9.4, FEEDBACK127: nothing was said,
so `id == 5` on a path's `id:str` was false for every request; the warning says how to have a
number, `` `id` is text from the path, write `id:int` in the path to have a number ``, or
`int(s)` for another text; a value that may be either, or null on both sides, is not
warned)*; SQL put
together from values, and an `http.*` host from a value (see [Standard
library](#standard-library)); a `/` result given to an `int` parameter; a helper with no
`with` that may use an effect its `with` caller lacks; `http.*` or `net` inside a
transaction that retries; a live loader fed only by a service; a class a sheet styles
that nothing writes; a `.qwer` function that cannot be exported; `sleep` given a number
written between 0 and 1 (`sleep` takes milliseconds: `` `sleep(0.2)` waits 0.2 ms; for 0.2
seconds write `sleep(200)` ``); `c.query(...)` on an untyped parameter in a `with`
function without `db`; a service whose file is not here; a name in a pattern that takes
any value and goes unused, or reads like a type (`intt =>`); an arm that never runs
after one that takes any value, or with a value an arm before it has; `xs.push(2)`,
`sort(xs)` or `i + 1` alone, which make a value and drop it, and `xs | map(f)` or
`filter(xs, f)` alone whose function does nothing else (assigns nothing, calls nothing that
acts), a chain of them (`xs | map(f) | filter(g)`) and one on a field (`m.items | map(f)`)
*(since 0.8.12)*; a component's `state` set from a state that changes (assigned,
`bind:`, `live`, loaded by a server fn) or from a `let` that reads one, which is set once and
does not follow it (write `let`), unless the component assigns or binds the state itself or
reads it beside what it was set from (a snapshot) *(since 0.8.12)*; a field read or a method
called on what a `-> T ! E` function or a service call gives, with no `?`, `??` after it,
`is_err`, `type_of`, `match`, or a test by the program's own function first (or a `let` that
holds such a test) *(since 0.8.12)*; `n && <markup>`, `!n`, `if n` or `n ? a : b` on a state
that holds a number, assigned or not, where 0 counts as true *(since 0.8.12 for an assigned
one)*; a `return` that leaves the
function from a value that is kept (a block, a `for` body, an `if` or `match` every way
of which leaves); code after a `return` or a `reply`, which never runs; a function
that returns a value on one path and gives null at its end (see [Coming from
JavaScript](#coming-from-javascript)); a `while` whose condition
nothing in it changes; `"Hello ${name}"` in a plain string; `index_of(...) == -1`, a
function used as a condition (`if ready {`), and a path's `str` parameter added to a
number; a misspelt attribute or event (`clas`, `@clik`), `className`, and `<card>` for a
view `Card`; a name imported as a builtin's; a key written twice in a map
(`{ a: 1, b: 2, a: 3 }`, `{ a, "a": 2 }`: the last value is the one kept; a spread
before it is no second key); a function written in a route's answer, which cannot be
JSON (`` this route's answer holds a function at `f` ``), the program's own or one the
route's block makes (`fn helper() = 2`, `let f = (x) => x`; a call of it is a value); a job or tick named twice where
both calls may run; a `GET` route that writes and reads who the visitor is (see `writes`
under [Routes](#routes)); a `media.on` rule *(since 0.8.9)* for a name ending in `*` whose
`publish` or `watch` never reads which stream is asked for (see [Media](#media)); a page
state *(since 0.8.9)* that a component reads and that comes from `env`, `read_file` or a
`select *` row (see [Page state](#page-state)); a stream's `send` *(since 0.8.9)* inside
`db.transaction` or `db.atomic`, which on SQLite holds every other request while the client
reads (see [Concurrency](#concurrency-and-reloading)). Warnings never make it fail.

It also warns of what a page does:

- A written `href`, `redirect` or `navigate` (or a template's written start) to a path no
  route, mount, service, file route or file under `public/` or `files()` answers, with
  the nearest one: ``no route answers `/abuot`, so this link is a 404 (did you mean
  `/about`?)``; and a redirect to a path only another method answers, as a redirect is
  followed with `GET` (a 307 or 308 keeps the method, and is not warned of). The nearest
  route is measured on the address the browser asks for: `/docs/../abuot` is `/abuot`, as
  is `/%61buot`. The same is said *(since 0.8.28)* of an element's `src` (`<img>`,
  `<script>`, `<iframe>`, `<source>`, `<video>`, `<audio>`, `<embed>`, `<track>`,
  `<input>`), which the browser asks for with `GET` (``this `src` is a 404``), and of a
  form's `action`, by the method it sends (`POST` for `method="post"`, `GET` otherwise; a
  form with a submit handler, which the page keeps from being sent, is not judged:
  ``no route answers `/sav`, so this form ends at a 404 (did you mean `/save`?)``, ``only
  `POST /save` answers `/save`, and this form sends GET, so it gets a 405``). A text
  joined of written parts (`"/ab" + "out"`) is read whole.
- A link, `src`, `navigate` or redirect written out whole whose query the route's query
  pattern refuses, as the server answers it *(since 0.8.28)*: a value missing that has no
  default, or one its type does not take. For `route GET /search ? { page: int }`:
  ``` `GET /search` takes `page` as int, and this link gives `page=abc`, so it gets a 400 ```.
  A route of that path whose pattern the query does match, a later one, is not warned of.
- Markup a keyboard can't reach: a click on an element with no role, `tabindex` or key
  handler around it (`` a `<div>` with onclick can't be reached with the keyboard: use a
  `<button>` ``), an `<img>` with no `alt` (`alt=""` for decoration), and `:focus {
  outline: none }` with no `:focus-visible` and no other ring for that selector.
- CSS built from a value in a `<style>` or in a `style=` made with `+`: write css`...`,
  or a style map, whose values are written as CSS values.
- A group that guards its routes but not the server fns their pages call, followed through
  helpers, views and components; and an effect that what a page runs while it is made (a
  component's `state` values, its markup, the helpers they call) needs and the route's
  `with` lacks: an error where it always runs, a warning where it runs under a condition,
  on the left of `??`, or in `state x = defer(...)`.
- A new value or an error dropped at the end of an `if`, `else`, `match`, `for` or `while`
  branch, or by a handler named by reference (`onclick={go}`, judged by what `go` gives).
  A `server fn`'s error dropped in a handler is not warned of: the run logs it.
- A component's plain `let` that a handler changes and its markup shows (`` `shown` is
  changed in a handler but isn't a state, so the page won't show it: write `state shown =
  0` ``).
- A value that can fail shown in markup (see [Errors](#errors)), an event attribute that
  never runs (see [Composition](#composition)), `random`, `random_int` or `uuid` drawn in
  a component's body and shown (see [Components](#components)), `pages // 2` (see
  [Values](#values)), and Vue's and Svelte's spellings (see [Coming from other
  frameworks](#coming-from-other-frameworks)).
- A sheet under `public/` has its unused classes warned of only in a program that serves
  pages, and classes written in `public/**/*.html` and in the `.html` files and scripts of
  `files()` folders count as written.
- A component inside `<head>`, an error *(since 0.8.11)*: call `page_head` from it (see [The
  page's head](#the-pages-head)); and `{json.stringify(x)}` as the whole of an
  `application/ld+json` script, a warning: it is written as a JSON string, so give the map,
  `{x}`.

And of what the program's files reach *(since 0.8.11)* (see [What a program
reaches](#what-a-program-reaches)):

- A file taken for some of its names (`import lib/geo.qwe use lookup`) that also adds a route
  or a tool, or reaches out as the program starts, a warning: ``lib/geo.qwe is taken for
  lookup, and also adds GET /x``.
- A Rust file whose `//! effects:` line leaves out what its code plainly calls, a warning
  that names the call and its line (``tools.rs says `effects: fs`, and calls
  std::process::Command::new (line 5): a reading of its text, not a proof``).
- An `http.*` call whose written host the policy's `[http] hosts` refuses, an error at the
  call, where it was an error value at run time.
- Once the program has a `quillo.confirmed`, each thing a file reaches that it does not
  confirm, an error at its line (``reaches example.com: not confirmed for this file``), and
  a Rust file that is not the one confirmed by its SHA-256. There too, a name a file uses
  from another file without taking it is an error, not the warning it is elsewhere
  (`` `price` comes from main.qwe, which this file does not take, and under quillo.confirmed
  a file uses only the names it takes ...: add `import main.qwe use price` ``), a record made
  from another file's `type` too; and so is a page state that holds a function (`state pick
  = (x) => ...`), which every file reads without taking it.
- Under a provider's policy (the host's layers and `QUILLO_POLICY_PATH`; a `--policy` file
  does not ask), a program with no `quillo.confirmed`, or one that leaves something out: a warning in 0.8.11, which says the release it stops in, and an error from
  0.8.12.
- A host that comes only from `env()` (and text written in the program, and their trims) is
  warned of as the operator's setting, not a visitor's (``the host `http.get` goes to comes
  from `API_HOST`, the operator's setting: say { public_only: false } ...``).

A type grows as the code is read (a list of maps of lists, made again on each line), so
the check keeps each to 1,000,000 parts and 64 levels, and takes what grows past them as
unknown, which says less but never wrongly: a program whose types double on each line is
checked at once, and a data table written out keeps its fields known *(since 0.8.9: such a
program took the check's memory)*. A check of code from a program's users, by
`check_program`, keeps tighter limits and a time (see [Checking code from a
program](#checking-code-from-a-program)).

[`quillo check --policy FILE`](#other-commands) (`quillo check main.qwe --policy host.toml`)
checks the program as it would run under that policy (and
the host's and the program's own, which it always reads): it names the files first
(`quillo: policy host.toml + quillo.policy (effects: db, http, time; no builds; no
private addresses)`), then what each would refuse, as errors: a builtin needing an
effect the policy does not allow (`` `udp.listen` needs the net effect, which host.toml
does not allow ``), a plugin it does not list, a Rust file with no `//! effects:` line
under a policy that narrows effects. See [The policy](#the-policy).

What it does not find, so a reader is not surprised: an unknown type name in an
annotation (`u: Usr`, when no `type Usr` exists; it fails at the first call), division
by a variable that is zero, `==` between values that can never be equal, a `match`
that misses a case (it fails when the value comes), and component code that reaches the
database through a helper between them (`quillo run` refuses that before it serves).

`quillo check` writes its findings to stderr as `file:line: error: ...` and `file:line:
warning: ...`; with errors it ends `quillo: N errors` and exits 1; else it writes
`main.qwe: ok (12 routes, 40 functions, 9 components, in 18 files)` to stdout (with the
warnings counted) and exits 0. Its two options, given after the program as `quillo run`'s are,
are [`--strict-null`](#other-commands) (below) and `--policy FILE` (above).

A `"""` or `'''`, as Python and Kotlin write text over several lines, is told what Quillo
writes *(since 0.8.11)*: ``tq.qwe:1: error: `"""` is not a string here: text over several lines
is a backtick string, `line one ...` (`${` interpolates)``.

An attribute's `{` left open, as after a handler's block (`onclick={() => { n += 1 }>`), is said
of that `{` *(since 0.8.12; it was the element's text, "unexpected character")*:
``main.qwe:3: error: `onclick={` on line 3, column 21 is never closed: add `}` before the tag's `>`;
without it, that `>` is read as greater than and the text of <button> as code``, with the `}`
as a quick fix when the handler is the attribute's whole value and holds no block of its own
(before a `/>` the same); where
it wanted a value's `}` and found something else, it names that `{`: ``main.qwe:3: error:
`title={` on line 3, column 14: expected `}` to close it, found `c` ``.

After a syntax error that a newer Quillo might accept (an unknown ASCII character or an
escape, an unexpected keyword, an unknown word; not a character such as `♥`, which no Quillo
takes outside text *(since 0.8.12)*), `quillo check`, `quillo run` and the language
server say which quillo they are (`note: this is quillo 0.6.0 (f1695a3, 2026-10-29),
built 2026-10-27 at ...`): code written for a newer Quillo fails to parse in an older
one, such as an old build left on the `PATH`. `quillo --version` names the commit too: `QUILLO_COMMIT` when
the build sets it (as for a source archive, which has no git), else the checkout's.
`scripts/doctor.sh` and `doctor.ps1` point out a `quillo` on the `PATH` older than the
checkout's own build.

It also knows what lists hold and which fields maps have, from what made them: a list
or map literal, an annotation, `split`, `range`, `merge`, `set`. A lambda given to
`map`, `filter`, `find`, `sort_by`, `reduce` and the like takes what the list holds, and
`for x in xs` too, so `[1, 2] | map((x) => x.name)` is an error; `map` gives a list of
what its function returns, `first` an item or null. A map whose fields are known has no
others: `{ title: "Hi" }.titel` is an error (`did you mean title?`), since a missing key
would read as null and nothing would fail. Maps that come from elsewhere (the database,
JSON, a parameter without an annotation) and `{}` are open: any field may be there.

`quillo check --strict-null app.qwe` also warns where a value may be null and null does
not work: an argument `str | null` for a `str` parameter, `count + 1` with `count: int |
null`, a `-> str` function that may return null. Checks narrow the type, as in
TypeScript: after `if x == null { return ... }`, in `x != null ? f(x) : ""`, `x != null &&
f(x)`, `if x { ... }`, and in the arms of a `match` after `null =>`. As in TypeScript,
Parameters with a default (`page: int = 1`) is null only if its default may be. Editors get the same warnings with the
language server's `initializationOptions: { "strictNull": true }`.

### Testing

Write in-language tests with a `test fn` head (never `@test`: Quillo has no decorators):

```quillo
fn add(a: int, b: int) = a + b

test fn adds_two() {
    assert_eq(add(1, 2), 3)
}

test fn "handles negative numbers" () {
    assert(add(-1, 1) == 0, "sum should be zero")
    assert_ne(add(-1, 1), 2)
}
```

Run `quillo test` (or `quillo test main.qwe`, `quillo test tests/math_test.qwe`, `--filter PATTERN`).
It discovers every `test fn` in the program (and `use`d files) as well as `.qwe` files inside
`tests/`, checks them statically, and runs each test in its own fresh sandbox (`server fn`s and
in-memory SQLite work; live Postgres/MySQL connections, outgoing network calls, and `exit()`/`stdin()`
are disabled by default). `assert(cond, msg?)`, `assert_eq(got, want, msg?)`, and
`assert_ne(got, want, msg?)` return marked error values on failure, and any unhandled error fails the
test. `test fn` declarations cannot take parameters, be called from non-test code, or open HTTP
routes or MCP tools, and are omitted completely from `quillo run`, `quillo serve`, `quillo build`,
and browser bundles.

## Testing {#checking-testing}

Write unit and `server fn` tests in the program's `.qwe` files or beside it in `tests/*.qwe`
using `test fn` (and optional human-readable string descriptions):

```quillo
test fn adds_two() {
    assert_eq(add(1, 2), 3)
}

test fn "handles empty input" () {
    assert(is_err(parse_id("")))
}
```

Run `quillo test` (or `quillo test path.qwe [--filter PATTERN]`) to type-check and run every
discovered `test fn` in its own fresh sandbox:

- Pure functions, `server fn`s, and local SQLite (`db.open(":memory:")` or app SQLite files
  redirected to an isolated in-memory database per test) work by default; live database
  connections (`postgres://`, `mysql://`) and network requests (`http.*`, remote services) are
  disabled in test mode.
- Assertions (`assert`, `assert_eq`, `assert_ne`) return a marked error value on failure rather
  than an exception, so any `test fn` that produces, returns, or drops an error fails cleanly.
- A failure names its line. A test that a `?` of its own ended names that `?` first, then
  where the error was made: ``tests/a.qwe:9: `rule_from(...)` gave an error, made at
  lib.qwe:4: Choose how often it comes`` *(since 0.9.4: the library's line alone was named,
  which every test of that function shares)*.
- `test fn` declarations take no arguments, cannot be called directly from non-test code, and are
  excluded from `quillo run`, `quillo serve`, `quillo build`, client bundles, and MCP doors.
- A test reads the program's own files, but writes none (`write_file` and the other writers)
  without `--allow fs`; `.git/` and the policy files are never written. `env("X")` gives null
  as if unset, so a top level's `env("API_KEY") ?? "dev"` runs; `--allow env` reads the real
  one. `notification.send`, `ATTACH` and `VACUUM INTO` reach nothing outside the test
  *(since 0.8.24)*.
- The program's policy and `quillo.confirmed` hold as `quillo run` holds them, and a Rust
  plugin (`.qwer`) is neither built nor loaded without `--build` *(since 0.8.24)*.
- Each test stops after `--timeout` (default `60s`; `0` for none), compiled loops too, and
  is reported as timed out. What a test prints is shown after `  | `, with control
  characters escaped, so no printed line reads as the runner's own *(since 0.8.24)*.
- Arguments and results are checked against `list<T>` and map shapes, item by item, as
  under `--watch`. A typed helper that returns its list plus one item re-checks the whole
  list on each call: build the list in one step (`| map`), or leave the helper untyped
  *(since 0.8.24)*.
