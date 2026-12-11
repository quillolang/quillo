# Review: error messages a developer has to guess at

Date: 2026-12-03

| | |
|---|---|
| App | None: a review of every error and `quillo check` warning, at the user's request of 2026-12-03 ("review all error messages including generics if they can be more descriptive and have more context so developers will not guess"). |
| Quillo | `main` at `af1a85c` (0.8.23). Every output below comes from `target/release/quillo` built from it, except where a finding says "read from code". |
| Model | Claude (Opus 5.5, `claude-opus-5-5`), with seven review agents, one per area. The main session reproduced a sample of the high findings again before writing. |
| Tested with | About 700 small programs, run with `quillo check`, `quillo run`, `quillo build` and `--watch`. Browser runs used headless Chrome over CDP, and PostgreSQL 17 used two scratch schemas that were dropped afterwards. MySQL is read from code. |
| Q range | Q-1600 to Q-1696, agreed with the sessions writing FEEDBACK107 (Q-1576..1599) and FEEDBACK109 (Q-1700..1729). |

Report only: no source, `feedback/INDEX.md` or `feedback/repros/` changed. The repro programs are
in the session's scratch folder (`f108/<area>/`); each finding below quotes its program and the output it gave.

## What "good" means here

A message is good when the developer can act on it without opening the source. It should say:

1. what was found: the token, the type, and the value, shortened to about 40 characters;
2. what was expected;
3. where: the variable, argument, field, item, route, file and line;
4. why, when that is not obvious;
5. what to write instead, when there is a usual fix.

Many messages already meet this, and those set the style the proposals follow. Some examples:
``there is no `++`: `n += 1` ``, ``argument `x` of `f` must be int, got str "s"``, the record checks
(``Tt: `xs[1][1]` must be int, got str "z"``), `sum`'s ``got the str "1" at item 1: use `float(...)` ``,
the dotenv and app.toml checks, and the run-option errors that say ``got "..."``. The JIT gives the same text,
line and call chain as the interpreter for every mistake tried (overflow, `%` by 0, NaN, deep recursion,
writing past a list's end), so it has no finding.

## Six causes behind most findings

1. **The checker never prints a type as it was written** (Q-1601, Q-1602, Q-1604, Q-1606). Two printers exist: `bits_text` gives only the kind (`map`, `list`), and `t_text` gives an internal form (fields sorted by name, records spelled out, `date` as `str`, literal sets as `str`, `T?` as `T | null`). The runtime prints the written type (`must be User`, `must be "a" | "b"`). Keeping the written type next to the checked one fixes this group.
2. **The type syntax with parameters is checked only for `list`** (Q-1600, Q-1605, Q-1608 to Q-1612). An unknown type in an annotation becomes `any`, `map<...>` and `Box<int>` give errors that depend on where they are written, and `list<T>` parameters are not checked when the program runs.
3. **An error value loses where it was made** (Q-1634, Q-1636, Q-1673, Q-1688). Builtins and typed arguments already say ``got error (it failed before this call, main.qwe:3: ...)``. Operators, calls and the production browser runtime say ``cannot multiply error and int`` or `internal error`.
4. **Errors from a library or the OS are passed through unchanged** (Q-1645 to Q-1647, Q-1654, Q-1658, Q-1660, Q-1675). Examples: `(os error 17)`, `UnknownIssuer`, `no items found`, a byte array, `EOF`, and PostgreSQL's hint dropped. One helper that turns an `io::ErrorKind` into words and adds the path would cover most of them.
5. **The checker misses what the browser compiler and the runtime refuse** (Q-1622, Q-1628, Q-1641, Q-1650, Q-1689). A program that checks clean can still fail to start or show wrong output, and the editor shows nothing, because the language server publishes only the checker's messages.
6. **Short, generic messages** (Q-1635, Q-1637, Q-1643, Q-1657): `integer overflow`, `division by zero`, `range is too large`, `not an int`, `cannot compare float with float`. These leave out the operation, the values and the limit.

## Summary

97 new issues, Q-1600 to Q-1696: 23 high, 52 medium and 22 low. Another 3 are already in INDEX and seen again.
**High** means the message misleads or points at the wrong place, or the mistake is silent where the runtime then fails.
**Medium** means the developer has to guess which value, name or place.
**Low** means the wording or consistency is off.

| Q | Sev | Kind | Issue |
|---|---|---|---|
| **Types: annotations, records, `list<T>`, shapes and unions** | | | |
| Q-1600 | high | silent | An unknown type in an annotation (`x: Usr`, `-> Nothing`, `list<Lin>`) passes `check` as `any` |
| Q-1601 | high | loud | The checker prints a record as its spelled-out, re-sorted shape or as bare `map`, never by name; `T?` and `! E` come out in internal form |
| Q-1602 | high | silent | A union of strings (`"a" \| "b"`, `type Role`) is just `str` to the checker: a wrong string passes |
| Q-1603 | high | silent | A return value is checked only for its kind: shapes, list items and record fields are not checked on return |
| Q-1604 | medium | silent | Component and view props are checked only for their kind, and a record is printed as `map` |
| Q-1605 | medium | silent | `list<T>` and map-shape parameters and results are not checked when the program runs, though record fields are |
| Q-1606 | low | loud | A deep mismatch reads as a "has `a` that has `b` that holds an item…" chain, and only the first missing field is named |
| Q-1607 | low | loud | Item numbers (from 0 or from 1) and record names differ between check, run and builtins |
| Q-1608 | high | loud | A mistake in the result type (`-> int[]`, `-> map<str,int>`, `=> int`) is reported as a missing body |
| Q-1609 | medium | loud | `<...>` on a type other than `list`, tuples, and type forms from other languages: errors that depend on position and say nothing to write |
| Q-1610 | medium | loud | A list type is `list<str>` in types and `[str]` in route patterns, and neither error points to the other |
| Q-1611 | medium | loud | Unknown-type suggestions guess wrong (`set`→`dec`, `enum`→`num`), the words of a union are not told to be quoted, and the path-parameter hint is itself refused |
| Q-1612 | high | loud | A `!` with no error type makes the body read as a map type |
| **Parsing** | | | |
| Q-1613 | high | loud | An unclosed `(`, `[` or `{` is reported where the parser gave up, sometimes past the last line, and never where it opened |
| Q-1614 | high | loud | A `{` left open in a parameter list is read as a destructured parameter, and the fix it offers uses made-up names |
| Q-1615 | high | loud | A C-style `for (;;)` is said to be a JavaScript `for (x, i)`; `for x of`, `a if c else b` and `new` get no hint |
| Q-1616 | medium | loud/silent | Mistakes in a map literal are read as a block, and `{a => 1}` passes as a function |
| Q-1617 | medium | loud | An attribute's `{` left open (no lambda) points at the next line and names no attribute |
| Q-1618 | medium | loud | Taking a `.qwe` file under one name (`use x.qwe as m`) gets no hint, and `import` inside a function is called `use` |
| Q-1619 | medium | loud | A missing imported file shows the OS's error, an unrelated "did you mean", and different paths in `run` and `check` |
| Q-1620 | low | loud | `#`, `^`, `$` and `~` from other languages, and a number run into letters (`3x`, `1.5e`), get no hint |
| Q-1621 | low | loud | "number is too large" gives no limit or way out, and the `let x: T` hint always says `int(...)` |
| **`quillo check`** | | | |
| Q-1622 | high | silent | Browser code that `run` and `build` refuse (a helper using `db`, `read_file` or `reply`, or a server value) checks clean, in the editor too |
| Q-1623 | high | loud | A missing field on a known shape adds a second, wrong error: "must return str, but this returns null" |
| Q-1624 | medium | loud | "this map has no field" does not say which map, or which record it is |
| Q-1625 | high | loud | A missing return path is reported on a line that does return, and a `for` is said to "return list" |
| Q-1626 | high | loud | A type name used like a module (`str.upper`, `int.parse`, `list.len`) gets wrong errors |
| Q-1627 | medium | loud | `5 \| 3` gives "cannot call `this value`" |
| Q-1628 | medium | silent | A lambda passed through a pipe is not checked against what the builtin gives it |
| Q-1629 | medium | loud | Builtin argument numbers count the piped or receiver value; the parameters' names are known but not used |
| Q-1630 | medium | loud | A destructuring `let`/`for` that fails, in check or at run time, does not say which part is missing or the sizes |
| Q-1631 | medium | loud | `--strict-null`: "the left side may be null here" names no expression, operator or fix |
| Q-1632 | low | loud | Operator, index and loop errors name only the kinds, and give no fix |
| Q-1633 | low | loud | The arity error for a program's own function shows no signature, where builtins show one |
| **Runtime** | | | |
| Q-1634 | high | loud | An operator, a call or an index given an error value hides the error's text and where it was made |
| Q-1635 | high | loud | Ordering NaN says "cannot compare float with float" |
| Q-1636 | medium | loud | Arithmetic on null gives no hint about where null comes from, though `<` does |
| Q-1637 | medium | loud | "integer overflow", "decimal overflow" and "division by zero" (about 40 sites, server and browser) name no operation, values or builtin |
| Q-1638 | medium | loud | Lambdas are called `` `<fn>` `` in messages, even when held in a named variable or field |
| Q-1639 | medium | loud | At run time, calling a value that is not a function names neither the call nor the value |
| Q-1640 | medium | loud | "cannot compare list with list" and `sort`/`sort_by`/`min`/`max` name no item and no value |
| Q-1641 | medium | silent | A builtin called through a variable with too few arguments runs on nothing |
| Q-1642 | low | loud | A misspelled method gets no "did you mean" |
| Q-1643 | low | loud | `range`, `repeat`, `..`, bool ordering and `match` give no value, no limit and no fix |
| **Standard library** | | | |
| Q-1644 | high | loud | `int("99999999999999999999")` says "not an int", and the whole text goes into the error |
| Q-1645 | high | loud | A file that stands where a folder is needed gives "File exists (os error 17)" |
| Q-1646 | medium | loud | `image.*` errors never name the file, and the decoder's text is passed on unchanged |
| Q-1647 | medium | loud | `http.*`, service and cluster errors pass the HTTP and TLS libraries' text on (`UnknownIssuer`, Unix seconds, `Dns Failed`) |
| Q-1648 | medium | silent | Misspelled or mistyped option keys of `markdown`, `image.convert`, `every`/`schedule` and `http.stream` are ignored without a word |
| Q-1649 | medium | silent | `http.get(url, {timeout: 5})` sends the options as headers |
| Q-1650 | medium | silent | `js(...)` in a route, a script or a server fn gives null, with no error or warning |
| Q-1651 | medium | loud | A `re.*` pattern from data that does not compile: the error shows neither the pattern nor the place in it |
| Q-1652 | medium | loud | `schedule("5 minutes")` is read as a cron line, and `every("5s")` gets two errors, the first of them wrong |
| Q-1653 | low | loud | Builtin argument errors give the type but never the value, in other words than `check` |
| Q-1654 | low | loud | The OS's "(os error N)" text in file builtins, missing-program messages (worded four ways) and listen errors |
| Q-1655 | low | silent | A cron line that can never run (`* * 31 2 *`) is accepted |
| Q-1656 | low | silent | `t(key, values)` leaves `{name}` in the text when the value is missing, and says nothing |
| Q-1657 | low | loud | `json.parse("")` gives "EOF while parsing a value at line 1 column 0" |
| **Database** | | | |
| Q-1658 | high | loud | PostgreSQL's hint and error position are dropped |
| Q-1659 | medium | loud | A failed migration names the file but not the statement or line in it |
| Q-1660 | medium | loud | A connection failure does not say where it tried (host, port, database, file, `$QUILLO_DB`) |
| Q-1661 | medium | loud | SQLite's constraint and type errors name no value, and its foreign-key error names nothing |
| Q-1662 | medium | loud | `db.exec_many` does not say which row failed |
| Q-1663 | medium | loud/silent | PostgreSQL's parameter-type error counts from 0 and names a server type; SQLite stores the same value without a word |
| Q-1664 | medium | loud | `no value for :id` does not say what the map held; `no value for ?` does not say which `?` |
| Q-1665 | medium | loud | The parameter-count message misleads for `$1` mixed with `?`, and for `?2` |
| Q-1666 | low | loud | Several statements in a query get Quillo's message on SQLite but the server's raw one on PostgreSQL |
| Q-1667 | medium | silent | SQLite takes `"a"` as text where PostgreSQL takes it as a column: tests pass, production fails |
| Q-1668 | medium | loud | Database URL errors do not name the bad part; MySQL's `pool_size` refusal does not say `pool_max` |
| Q-1669 | low | loud | MySQL errors are the driver's text, shaped differently from PostgreSQL's |
| Q-1670 | low | silent | `check` passes SQL-call mistakes it could see in the program's own text (count, `:name`, isolation) |
| Q-1671 | low | loud | `idempotent`: a failure in the key table's query becomes "the database failed" |
| **Server, CLI and config** | | | |
| Q-1672 | high | loud | A route's `{ json: ... }` pattern says "`json` is missing" when the body is not JSON or has another content type |
| Q-1673 | high | silent | Under `--watch`, a builtin error that a route returns gets no log line, and the page shows it with no file or line |
| Q-1674 | high | loud | `service x = "http://..."` or a missing service file: `check` and `run` disagree, and `run` stops on `cannot read ./http://...` |
| Q-1675 | medium | loud | TLS file errors pass the PEM library's text on ("no items found", a byte array) |
| Q-1676 | medium | silent | `--tls-cert`/`--tls-key` without `--https`, and `--h3-port` without `--http3`, are accepted; a bad PEM is not checked at start |
| Q-1677 | medium | loud | A request-pattern 400 does not name the failing list item; a body that is not a map gets the generic line |
| Q-1678 | medium | loud | The policy file says "has the wrong kind of value", and an unknown key lists 34 names with none suggested |
| Q-1679 | medium | loud/silent | `quillo.lock`'s "incomplete entry" names no entry, line or key, and a misspelled key is dropped |
| Q-1680 | medium | loud | A missing `.qwep` gives the OS's error, and the lock lookup says "file not found" |
| Q-1681 | medium | loud | Errors in `every`/`schedule` jobs are logged as requests to `/_quillo/tick/...?at=<ms>`, on every run |
| Q-1682 | medium | loud/silent | A route that answers a function is logged with no file or line, and `check` passes it |
| Q-1683 | medium | loud | 20 `quillo run` option errors do not say what was given, and "given twice" reads as a bad value |
| Q-1684 | medium | silent | `redirect("")` answers 303 with an empty Location |
| Q-1685 | low | loud | The limit errors (`--max-compute`, `--max-memory`, `--max-body`) do not give the limit as it was set |
| Q-1686 | low | loud | The same 500 reads three ways, and the log lines for server fns and 400s are shaped differently |
| Q-1687 | low | silent | Any `QUILLO_SECRET` is accepted, even one character, while `LIMER_ADMIN_SECRET` must be at least 32 bytes |
| **Browser and client compiler** | | | |
| Q-1688 | high | loud | In production, a failed server fn call says only `internal error`: no function, status or request id |
| Q-1689 | high | silent | A prop's type is not checked when an existing child gets a new value in the browser |
| Q-1690 | medium | loud | A browser compile error in a helper names the helper, not the component or call that brought it to the browser |
| Q-1691 | medium | loud | "is read from the server's environment, files, database, …" never says which source, and is wrong for `uuid()` and for functions |
| Q-1692 | medium | loud | The browser compiler words the same mistake differently from the checker, and some of its words are wrong for a helper |
| Q-1693 | medium | loud | In production, a browser runtime error names no component, handler or line |
| Q-1694 | medium | loud | Under `--watch`, the browser's call chain repeats a function, points it at itself, never names the component, and says a failed call twice |
| Q-1695 | low | loud | `--no-build` gives "source or build version mismatch" for five different causes |
| Q-1696 | low | loud | A refused channel join gives no reason |

**Seen again** (no new number):

- **Q-008:** the "written for a newer Quillo" note on simple typos (an unclosed `(`, `{name str}`, `with dbx`).
- **Q-101:** a browser compile error naming the wrong file or line, on two paths the fix did not cover.
- **Q-1390:** an error value read as a row (`u.email` after a failed `db.one` held in a `let`).

The details are at the end.

---

## Types: annotations, records, `list<T>`, shapes and unions

### Q-1600 (high, silent): an unknown type in an annotation passes `check` as `any`

**Source.**
- `src/parser.rs:2165` takes any capitalised word as a type.
- `src/check.rs:8508-8527` refuses only a fixed list (`Int`, `String`, `List`, …).
- `name_bits` (`src/check.rs:770-806`) turns an unknown name into `any`.

Q-504 fixed this for patterns only (`src/check.rs:10226`), which is why `match`, and a route's `? { q: Usr }`, do catch it.

**Now.**
```quillo
type User = { name: str }
fn f(x: Usr) -> int { return 1 }
print(f(5))
```
```
$ quillo check v1.qwe
v1.qwe: ok (0 routes, 1 function, 0 components)
$ quillo run v1.qwe
quillo: v1.qwe:3: argument `x` of `f` must be Usr, got int 5
```
The same happens with `-> Nothing` (`` `f` must return Nothing, but returned int 1 ``) and with a record field `lines: list<Lin>` (``err("Order: `lines[0]` must be Lin, got int 1")``).

**Guess.** Nothing is said until a call fails, and then the run names the misspelled type as if it existed. No value can ever pass.

**Proposed.** A check error at the parameter, the result or the field:
``there is no type `Usr` (did you mean `User`?): a type is a builtin (`int`, `str`, …) or one of the program's `type`s, or one taken with `import lib/x.qwe use Usr` ``

### Q-1601 (high, loud): the checker prints a record as its spelled-out, re-sorted shape or as `map`, never by name

**Source.**
- `t_text`/`t_text_in`, `src/check.rs:678-736`
- `bits_text`, `src/check.rs:738-760`
- `ty_t`, `src/check.rs:696-722`, which keeps the shape and drops the name

They are used at `src/check.rs:14803, 14836, 14838, 15556, 16678, 16687, 16689, 8591, 8593, 10781, 14847`.

**Now.**
```quillo
type Order = { id: int, customer: str, total: dec, status: "open" | "paid",
               lines: list<{ sku: str, qty: int }>, note: str?, placed: date, ship_to: str }
fn save(o: Order) -> int = o.id
fn many(os: list<Order>) -> int = 1
print(save({ id: 1 }))
print(many([1]))
print(many({ id: 1 }))
```
```
rec.qwe:4: error: argument `o` of `save` has no field `customer`, which { customer: str, id: int, lines: list<{ qty: int, sku: str }>, note: str | null, placed: str, ship_to: str, … } needs
rec.qwe:7: error: argument `os` of `many` must be list<{ customer: str, id: int, lines: list<{ qty: int, sku: str }>, note: str | null, placed: str, ship_to: str, … }>, got list<int>
rec.qwe:8: error: argument `os` of `many` must be list, got map
```
In the first two messages, `placed` is shown as `str` (it is a `date`), `total` and `status` are missing, the fields are re-sorted, and `…` hides the rest. In the last, `list` means `list<Order>`. `fn deep(u: User)` called with `[1]` gives ``must be map, got list``, where `quillo run` says ``must be User``.

The same printers give `str?` as ``must be str | null``, and `! { code: int }` as ``declares errors as `! map` ``.

**Guess.** Which type is meant, whether `placed` really is a str, and where `total` went. The same mistake reads three ways.

**Proposed.** Keep the written type next to the checked one, and print that:
- ``argument `os` of `many` must be list<Order>, got list<int>``
- ``argument `os` of `many` must be list<Order>, got map: a list of them is `[{ … }]` ``
- ``argument `u` of `deep` must be User, got list``
- ``argument `x` of `opt` must be str?, got int``
- ``` `b` declares errors as `! { code: int }`, but this returns err(str)```

When a shape has to be printed, keep the fields in the order they were written.

### Q-1602 (high, silent): a union of strings is only `str` to the checker

**Source.** `name_bits`, `src/check.rs:770-773` (`starts_with('"')` → STR). The messages are at `src/check.rs:14803` and `15556`.

**Now.**
```quillo
type Role = "admin" | "member"
type User = { name: str, role: "admin" | "member" = "member" }
fn pick(r: "a" | "b") -> str = r
fn setrole(r: Role) -> str = r
fn deep(u: User) -> str = u.name
let a = pick("c")
let b = setrole("owner")
let e = deep({ name: "x", role: "boss" })
let d = pick(5)
```
`check` reports only line 9, as ``argument `r` of `pick` must be str, got int``. Lines 6 to 8 pass, and so does `<Card role="boss"/>` for a `view Card(role: Role)`. At run time, line 6 gives ``argument `r` of `pick` must be "a" | "b", got str "c"``.

**Guess.** That the string is never compared with the union, and that "str" means one of two given strings.

**Proposed.**
- ``argument `r` of `pick` must be "a" | "b", got "c"``
- ``argument `r` of `setrole` must be Role ("admin" | "member"), got "owner"``
- ``argument `u` of `deep` has `role` as "boss", but it must be "admin" | "member"``

### Q-1603 (high, silent): a return value is checked only for its kind

**Source.** `check_return_value`, `src/check.rs:8587-8600`, compares kinds only and never calls `mismatch` (`src/check.rs:16675`), which arguments go through.

**Now.**
```quillo
type Address = { city: str, zip: str? }
type User = { name: str, address: Address? }
fn r2() -> list<int> = ["s"]
fn r3() -> { id: int } = { id: "s" }
fn r4() -> User = { name: 5 }
fn r5() -> User = { name: "x", address: { city: 5 } }
```
`check` reports none of these, while ``fn r1() -> int = "s"`` is reported. At run time `r4` gives ``must return User, but returned map { name: 5 } (`name` must be str, got int 5)``, and `r2` returns `["s"]` without a word (Q-1605).

**Guess.** Nothing is said until a call runs. The same value given as an argument would be an error.

**Proposed.**
- ``` `r4` must return User, but this has `name` as int, and it must be str```
- ``` `r5` must return User, but this has `address.city` as int```
- ``` `r2` must return list<int>, but `[0]` is str```

### Q-1604 (medium, silent): component and view props are checked only for their kind

**Source.** `src/check.rs:15554-15557` checks only `a.bits & p.ty == 0` and prints with `bits_text`. Function arguments go through `mismatch` (`src/check.rs:14836`).

**Now.**
```quillo
type Item = { id: int, title: str }
view Card(n: int, item: Item, tags: list<str>) = <p>{n}{item.title}</p>
<Card n={5} item={{ id: "x", title: "t" }} tags={[1, 2]} />
<Card n={5} item={[1]} tags={["a"]} />
```
The first `<Card>` gets nothing. The second gets ``` `item` of <Card> must be map, got list```. The same values given to a fn are reported as ``has `id` as str, but it must be int`` and ``must be list<str>, but its item 1 is int``.

**Proposed.**
- ``prop `item` of <Card> has `id` as str, but it must be int``
- ``prop `tags` of <Card> must be list<str>, but `[0]` is int``
- ``prop `item` of <Card> must be Item, got list``

### Q-1605 (medium, silent): `list<T>` and map-shape parameters and results are not checked when the program runs

**Source.** The annotation checks at `src/interp.rs:7627` and `7676` treat these types as plain `list` and `map`. Record fields go through `src/record.rs`, which checks them all the way down. USERGUIDE says so ("at run time they are `list` and `map`"), so this needs a decision, not only a message.

**Now.**
- `fn f(x: list<Uu>)`, with `type Uu = {n: int}`, given `[{n:1},{n:"x"}]` from JSON, runs without a word.
- A record field `xs: list<list<int>>` refuses the same kind of data: ``Tt: `xs[1][1]` must be int, got str "z"``.
- `fn f(xs: list<int>) -> list<int> = xs | map((x) => str(x))` returns `["1"]`, and neither `check` nor `run` says anything.

**Guess.** Whether a `list<T>` annotation is checked at all, since inside a record it is.

**Proposed.** Check these the way record fields are checked, and print the same text:
- ``argument `x` of `f` must be list<Uu>, but `x[1].n` is str "x", not int``
- ``` `f` must return list<int>, but `[0]` is str "1"```

If the cost is a concern, do it only under `--watch` and `quillo test`, and say in the guide that this is the rule.

### Q-1606 (low, loud): a deep mismatch reads as a chain, and only the first missing field is named

**Source.** `mismatch`, `src/check.rs:16675-16700`.

**Now.**
- ``fn nest(m: { a: { b: list<{ c: int }> } })`` called with ``{ a: { b: [{ c: "z" }] } }`` gives ``argument `m` of `nest` has `a` that has `b` that holds an item that has `c` as str, but it must be int``.
- `save({ id: 1 })` (from Q-1601) names only `customer`, the first missing field alphabetically, of six. The others show up one per run.

**Proposed.**
- ``argument `m` of `nest` has `m.a.b[0].c` as str, but it must be int``
- ``argument `o` of `save` is missing `customer`, `total`, `status`, `lines`, `placed` and `ship_to`, which Order needs``

### Q-1607 (low, loud): item numbers and record names differ between check, run and builtins

**Source.**
- `src/check.rs:14838` counts items from 1, and `src/check.rs:16687` and `16689` spell the record out.
- `src/record.rs` writes `[i]`, counting from 0.
- `src/numeric.rs:191` (`stats.mean`) counts from 0 but writes "item".

**Now.**

| Where | Message | About |
|---|---|---|
| check | ``argument `xs` of `f` must be list<int>, but its item 3 is str, not int`` | `xs[2]` |
| record check | ``` `tags[1]` must be str, got int 2``` | `tags[1]` |
| `stats.mean` | `but item 2 is str` | `xs[2]` |
| check | ``has no field `email`, which { email: str, name: str } needs`` | a `User` |
| run | ``must be User … (`email` is missing)`` | the same `User` |

**Guess.** Whether "item 3" means `xs[3]` or the third item, and which record a spelled-out shape is.

**Proposed.** The record checker's form everywhere: an index as written in code (`` `xs[2]` ``), counting from 0, and the record by name. For example: ``argument `xs` of `f` must be list<int>, but `xs[2]` is str "three"``.

### Q-1608 (high, loud): a mistake in the result type is reported as a missing body

**Source.** `src/parser.rs:1925`, ``expected `=` or `{` to start the body of `{}` ``. It is reached after `parse_type` stops early at `[`, `<` or `=>`.

**Now.** Each of these gives ``expected `=` or `{` to start the body of `f` ``:
```quillo
fn f() -> int[] { … }
fn f() -> list[int] { … }
fn f() -> map<str, int> { … }
fn f() -> Result<int, str> { … }
fn f() -> Promise<int> { … }
fn f(x: int) => int { … }
```
`int[]` as a parameter's type already gets ``a list's item type goes in `<>`: `xs: list<str>` ``.

**Guess.** The `{` is there, so the message looks wrong. It names neither the type nor what was found.

**Proposed.**
- `-> int[]` and `-> list[int]`: ``a list's item type goes in `<>`: `fn f() -> list<int>` ``
- `-> map<str, int>`: ``only `list` takes a type in `<>`: `-> map`, or the map's fields, `-> { name: str }` ``
- `-> Result<int, str>`: ``an error type goes after `!`: `-> int ! str` ``
- `-> Promise<int>`: ``a function that waits gives its value: `-> int` ``
- `=> int`: ``the result type follows `->`, not `=>`: `fn f(x: int) -> int { … }` ``
- Everything else: ``expected `=` or `{` to start the body of `f`, found `<` ``, always naming what was found.

### Q-1609 (medium, loud): `<...>` on a type other than `list`, tuples, and type forms from other languages

**Source.**
- `expect`, `src/parser.rs:763`, called from `src/parser.rs:1876`
- `src/parser.rs:2150`, `2152`, `2273` (map type), `3535`, `4114` (record pattern)

Type parsing takes `<` only after `list`.

**Now.**

| Written | Error |
|---|---|
| `fn f(xs: map<str, int>)`, `Box<int>`, `Optional<int>`, `List<int>` | ``expected `)`, found `<` `` |
| `type User = { tags: map<str, int> }` | ``expected `,` or `}` in a map type, found `<` `` |
| `route GET /x ? { p: map<str,int> }` | ``expected `,` or `}` in record pattern, found `<` `` |
| `list<int, str>` | ``expected `>` after the list's type, found `,` `` |
| `list<>` | ``expected a type, found `>` `` |
| `fn f(x: fn(int) -> int)` | ``expected `)`, found `(` `` |
| `x: (int, str)`, `-> (int, str)` | ``expected a type, found `(` `` |
| `let x = (1, 2)` | ``expected `)`, found `,` `` |
| `x: number` | ``unknown type `number`: did you mean `int`?`` (`num` is closer) |

**Guess.** Whether a map or one of the program's types can take parameters, how to write a map from str to int, an optional value, a list of two kinds, or a function's type, and whether tuples exist.

**Proposed.**
- `map<…>`: ``only `list` takes a type in `<>`: a map is `map`, or its fields, `{ name: str }` ``
- `Box<int>`: ``` `Box` takes no type in `<>`: write `Box` ```
- `Optional<int>`: ``there is no `Optional`: `int?` is an int or null``
- `list<int, str>`: ``a list takes one item type: `list<int | str>` ``
- `list<>`: ``a list's item type goes in `<>`: `list<int>`, or `list` for any items``
- `fn(int) -> int`: ``a function's type is written `fn`, without its parameters``
- `List<int>`: ``there is no type `List`: the builtin types are written in small letters, `list<int>` ``
- `(int, str)` and `(1, 2)`: ``there are no tuples: a list, `[1, 2]`, or a map, `{ a: 1, b: 2 }` (type `{ a: int, b: int }`)``
- `number`: ``unknown type `number`: did you mean `num` (an int or a float)?``

### Q-1610 (medium, loud): `list<str>` in types but `[str]` in route patterns, and neither error points to the other

**Source.** `src/parser.rs:2147` and `4114`.

**Now.**
- `fn f(xs: [str])` gives ``expected a type, found `[` ``.
- `route GET /x ? { q: list<str> }` gives ``expected `,` or `}` in record pattern, found `<` ``.
- `? { n: int? }` gives the same with `` `?` ``.
- `? { tags: [str] }` is accepted.

**Proposed.**
- In a type: ``a list type is `list<str>` (`[str]` is how a route pattern writes it)``
- In a pattern: ``a list in a pattern is `[str]`: `? { q: [str] }` ``
- For `?` in a pattern: ``a field that may be left out takes a default in a pattern: `n: int = 0` ``

### Q-1611 (medium, loud): unknown-type suggestions guess wrong, and union words are not told to be quoted

**Source.**
- The edit-distance fallback over `TYPE_NAMES`, `src/parser.rs:2170-2186`
- Path parameters, `src/parser.rs:2451` and `2525`

**Now.**
- `set<int>` gives ``unknown type `set`: did you mean `dec`?``.
- `type Rec = enum { A, B }` gives ``did you mean `num`?``, and `unit` gives ``did you mean `int`?``.
- `type Status = active | inactive` gives ``unknown type `active` (known types: int, float, …)``, with no hint to quote the words.
- `route GET /users/{id:integer}` suggests ``path parameters are written `:id(integer)` ``. That form is then refused with ``path parameter types are written :name(int), …``.

**Proposed.**
- `set`: ``there is no `set` type: a `list<int>`, or a map with the items as keys``
- `enum`: ``there is no `enum`: a union of strings, `type Status = "active" | "inactive"` ``
- `void` and `unit`: ``there is no `void` or `unit`: a function that gives nothing has no `->` ``
- A word in a union: ``unknown type `active`: the words of a union are quoted, `"active" | "inactive"` ``
- `{id:integer}`: ``path parameters are written `:id(int)`, as in `/users/:id(int)` ``

Suggest a near name only when it is one edit away and means something close.

### Q-1612 (high, loud): a `!` with no error type makes the body read as a map type

**Source.** `src/parser.rs:1882` (`if self.eat(&Tok::Bang)? { Some(self.parse_type()?) }`). In `parse_type_union` (`src/parser.rs:2138`), a `{` starts a map shape.

**Now.** `fn f() -> int ! { return 1 }` gives ``expected `:` and a type after `return`, found `1` ``.

**Guess.** The message treats `return 1` as a field with no type.

**Proposed.** ``a `!` after the result type names the error's type: `fn f() -> int ! str { … }`; drop the `!` if `f` gives no error``

## Parsing

### Q-1613 (high, loud): an unclosed `(`, `[` or `{` is reported where the parser gave up, not where it opened

**Source.**
- `expect`, `src/parser.rs:763`
- `src/parser.rs:2072`, `3156` (``unexpected end of input: missing `}` ``), `3471` and `3556`

An unclosed `/*` (`src/lexer.rs:549`) and an unclosed HTML tag (``` `<p>` is never closed: add `</p>` before `</div>` on line 4 ```) already say where they opened.

**Now.**
```quillo
fn a() {
  if true {
    print(1)

fn b() { return 2 }
```
gives ``v7.qwe:6: error: unexpected end of input: missing `}` ``, but the file has 5 lines. Other cases:
- `let x = (1 + 2⏎print(x)` gives ``expected `)`, found `print` ``, at line 2.
- `let x = 1 +` as the last line of a 2-line file gives ``e07.qwe:3: expected an expression, found end of input``.

**Guess.** Which bracket is open. In a long file the error lands at the end, or in the next function.

**Proposed.** Keep a stack of opened brackets, with their lines:
- ``the `{` of `if` on line 2 is never closed: add `}` where its block ends``
- ``the `(` on line 1 is never closed: add `)` before `print` on line 2``
- ``line 2 ends with `+`, and nothing follows it``

Never point past the last line.

### Q-1614 (high, loud): a `{` left open in a parameter list is read as a destructured parameter

**Source.** `destructured_params`, `src/parser.rs:3945-3955`. When it finds no names it uses `"title, body"`, and it drops the earlier parameters.

**Now.**
- `fn broken( {⏎print(1)` gives ``a parameter is a name, not a `{ … }` pattern: write `broken(title, body)`, or take the map and read its fields``.
- `fn f(a, {b})` gives ``write `f(b)` ``, which drops `a`.
- In an imported 1-line file, the error is at `./lib/bad.qwe:2`.

**Guess.** Where `title` and `body` come from. Following the second fix removes `a` without a word.

**Proposed.**
- With no names found: ``the `(` of `broken` on line 1 is never closed: add `)` before `{` ``
- Otherwise, keep the parameters before the pattern: ``write `f(a, b)` ``

### Q-1615 (high, loud): a C-style `for` is said to be a JavaScript `for (x, i)`; other forms get no hint

**Source.** `src/parser.rs:3961` (any `for (`), `3965` and `1267`.

**Now.**
- `for (let i = 0; i < 3; i += 1) { … }` gives ``` `for (x, i)`: a pattern takes no parentheses; for each item with its index, write `for [i, x] in enumerate(xs)` ```.
- `for x of xs` and `for i = 0; …` give ``expected `in` after the `for` pattern``.
- `let y = x if x > 0 else 0` gives ``expected end of statement, found `if` ``.
- `new Map()` gives ``expected end of statement, found `Map` ``.

**Proposed.**
- `for (` with `let`, `var` or `;`: ``there is no `for (…; …; …)`: `for i in range(0, 3) { … }` ``
- `of`: ``expected `in` after the `for` pattern, found `of`: `for x in xs` ``
- `a if c else b`: ``there is no `a if c else b`: `c ? a : b` ``
- `new`: ``there is no `new`: a map is `{}`, a list `[]`, and a type is made by calling it, `User({ … })` ``

### Q-1616 (medium, loud/silent): mistakes in a map literal are read as a block, or pass as a function

**Source.** `brace_is_map`, `src/parser.rs:3680-3712`, and `src/parser.rs:3775` and `2240`.

**Now.**

| Written | Result |
|---|---|
| `{a 1}`, `{"a" 1}` | ``expected end of statement, found `1` `` |
| `{a = 1}` | ``cannot assign to `a`: it was never declared (use `let a = …`)`` |
| `{a => 1}` | `check` says ok, and `type_of` gives `fn` |
| `{a: 1, 3: 4}` | ``expected a map key, found `3` `` |

A mistake in a later entry is reported well: ``expected `,` or `}` in map, found `=` ``.

**Proposed.**
- ``a map's key and value are joined by `:`: `{ a: 1 }` `` (adding ``, not `=` `` for `=`)
- A check warning for `{a => 1}`: ``this `{ … }` is a block that gives a function; a map is `{ a: 1 }` ``
- A number key: ``a map's key is a name or text: `"3": 4` ``

### Q-1617 (medium, loud): an attribute's `{` left open points at the next line and names no attribute

**Source.** The attribute-value path, around `src/parser.rs:4225-4290`. Q-1371's fix covers only a lambda's block.

**Now.**
```quillo
view Home() {
  <input type="text" value={x>
}
```
gives ``h04.qwe:3: error: expected an expression, found `}` ``.

**Proposed.** ``` `value={` on line 2 is never closed: add `}` before the tag's `>`; without it, that `>` is read as greater-than```. This is the text Q-1371 gives for a lambda.

### Q-1618 (medium, loud): taking a `.qwe` file under one name gets no hint

**Source.** `src/parser.rs:1140` and `1267`, and `src/check.rs:9138`.

**Now.**
- `use lib/m.qwe as m` gives ``expected end of statement, found `as` ``.
- `import lib/m.qwe use * as m` gives ``` `* as m` takes a whole ES module, not `lib/m.qwe` ```.
- `m.price()` then gives ``unknown name `m` ``.
- `import` inside a function gives ``` `use` must be at the top level```, naming `use` when `import` was written.

**Proposed.**
- ``a file's names are taken one by one, not under one name: `import lib/m.qwe use price, rate`, or `use lib/m.qwe` for all of them``
- ``` `import` must be at the top level```

### Q-1619 (medium, loud): a missing imported file shows the OS's error and an unrelated suggestion

**Source.**
- `missing_file` and `closest`, `src/check.rs:5215-5243`
- `src/interp.rs:4613`
- `src/modules.rs:639` and `681`

**Now.**

| Written | Error |
|---|---|
| `import lib/missing.qwe use price` | ``cannot read lib/missing.qwe: No such file or directory (os error 2)`` |
| the same under `run --no-check` | ``cannot read ./lib/missing.qwe: …`` |
| `use lib` (lib is a folder) | ``cannot read lib.qwe: No such file or directory (os error 2) (did you mean l01.qwe?)`` |
| `import lib use price` | ``cannot read lib.qwer: …`` |
| an unreadable file | ``Permission denied (os error 13)`` |

**Proposed.**
- ``there is no file lib/missing.qwe (paths count from the program's folder, /path/to/app)``
- ``lib is a folder: name a file in it, `use lib/m.qwe` ``
- ``there is no file lib.qwe, lib.qwer or lib.rs``

Suggest a file only when its name is close, and use the same path in `run` and `check`.

### Q-1620 (low, loud): characters from other languages, and a number run into letters

**Source.** `src/lexer.rs:688` and `695-790`, and `src/parser.rs:763` and `1267`.

**Now.**
- `# comment`, `5 ^ 2` and `$y` each give ``unexpected character `…` ``, and `1 ~ 2` gives ``expected end of statement, found `~` ``.
- `let 3x = 3` gives ``expected `=`, found `x` ``, blaming `x`, not the `3`.
- `12abc`, `1.5e` and `1m2` each give ``found `abc` ``, ``found `e` `` and ``found `m2` ``.

`&`, `@`, `===` and `++` already have hints.

**Proposed.**
- `#`: ``unexpected character `#`: a comment starts with `//` ``
- `^`: ``unexpected character `^`: a power is `pow(5, 2)`; for bits, `bit.xor(a, b)` ``
- `$`: ``unexpected character `$`: a name has no `$`; to put a value in text, `${y}` inside backticks``
- `3x`: ``` `3x` is not a name: a name starts with a letter or `_` ```
- `1.5e`: ``` `1.5e` has no exponent: `1.5e3` ```

### Q-1621 (low, loud): "number is too large" gives no limit, and the `let x: T` hint always says `int(...)`

**Source.** `src/lexer.rs:717` and `790`, and `src/parser.rs:1352`.

**Now.**
- `99999999999999999999` gives ``number `99999999999999999999` is too large``.
- `let g: list<int> = […]` and `let x: Rec = [1]` give ``a `let` takes no type, but its value's: `let x = …`, or `int(...)` to make one``.

**Proposed.**
- ``number `99999999999999999999` is past an int (at most 9223372036854775807): `99999999999999999999.0` is a float, `99999999999999999999m` a decimal``
- ``a `let` takes no type, but its value's: `let x = …` ``, mentioning `int(...)` only when `int` was written.

---

## `quillo check`

### Q-1622 (high, silent): browser code that `run` and `build` refuse passes `check`, and the editor shows nothing

**Source.**
- The checker's browser rule (`src/check.rs:14955-14990`) covers code written inside the component. It also covers builtins, `.qwer` functions and server fns.
- It does not follow a call into the program's own helper `fn`s or top-level values.
- The browser compiler refuses those at these sites in `src/client.rs`:
  - `4562`: server builtins
  - `4575`: `db`, `udp` and `media`
  - `4705`: a server variable that the program changes
  - `4711`: a value read from env, files and the like
  - `4864`: `with db`
  - `6623`: `reply`
- `src/check.rs` never calls `client::compiled`.
- `src/lsp.rs:751-760` publishes only `check_file_opts`.

The guide's "Checking" section promises that `check` reports "component code that cannot run in a browser".

**Now.**
```quillo
fn rows() -> list { return db.query("select 1") }
component C() {
  state s = []
  <button onclick={() => { s = rows() }}>{len(s)}</button>
}
route GET / = <html><body><C/></body></html>
```
```
$ quillo check v10.qwe
v10.qwe: ok (1 route, 1 function, 1 component)
$ quillo build v10.qwe          # quillo run stops the same way
quillo: v10.qwe:1: `rows` (compiled for the browser): `db` is not available in the browser; use it from a `server fn`
```
The same happens when a helper uses `read_file` or `reply`, when a helper does `hits += 1` on a top-level `let`, and when a handler reads `let conn = db.open(…)`, `let build_id = uuid()`, a `fn … with db` from a library, or a map of lambdas that call `sleep`. The same `read_file` written in the handler itself is caught by `check`.

**Guess.** Nothing shows until the program runs. CI passes and the deploy fails at start.

**Proposed.** Have `check`, and so the language server, follow calls from component code into helpers and top-level values, or run the browser compile. Report the problem in the checker's form, with the chain from Q-1690:
``v10.qwe:1: error: `db` is not available in the browser, where `rows` runs for <C> (called at v10.qwe:4): make `rows` a `server fn` ``

### Q-1623 (high, loud): a missing field on a known shape adds a second, wrong error

**Source.** `src/check.rs:15054-15055` and `15071-15072` return `T::of(NIL)` after the error, which then sets off the return check at `8591`.

**Now.**
```quillo
type User = { name: str, email: str }
fn g(u: User) -> str = u.nmae
```
```
v2.qwe:2: error: this map has no field `nmae` (did you mean `name`?)
v2.qwe:2: error: `g` must return str, but this returns null
```

**Guess.** Whether there are two problems, and where a null comes from.

**Proposed.** After the first error the read gives `any`, so only the first error is said: ``` `u` (a User) has no field `nmae` (did you mean `name`?)```

### Q-1624 (medium, loud): "this map has no field" does not say which map

**Source.** `src/check.rs:15054` and `15071`. Compare `13039`, which names the value.

**Now.**
- `let w = { a: { b: 1 } }` then `w.a.c` gives ``this map has no field `c` (did you mean `b`?)``.
- With `fn k() -> User`, `k().emial` gives ``this map has no field `emial` (did you mean `email`?)``.

**Proposed.**
- ``` `w.a` has no field `c` (did you mean `b`?)```
- ``a User (from `k()`) has no field `emial` (did you mean `email`?)``

### Q-1625 (high, loud): a missing return path is reported on a line that does return

**Source.** `check_return_expr` and `check_return_value`, `src/check.rs:8560-8600`.

**Now.**
```quillo
fn f(x: int) -> str = if x > 1 { "a" }
fn g(x: int) -> str {
  if x > 1 { return "a" }
}
fn h(x: int) -> str {
  for i in range(0, x) { return "a" }
}
```
```
rn.qwe:1: error: `f` must return str, but this returns null
rn.qwe:3: error: `g` must return str, but this returns null
rn.qwe:6: error: `h` must return str, but this returns list
```
Line 3 is `return "a"`.

**Guess.** That the fault is the path that runs off the end, and why a `for` "returns list".

**Proposed.**
- ``` `f` must return str, but this `if` has no `else`, so it gives null when `x > 1` is false: add `else { … }` ```
- ``` `g` must return str, but it can reach its end after the `if` on line 3 and give null: add a `return` after it```
- ``` `h` must return str, but it ends with a `for`, whose value is a list: add a `return` after the loop```

### Q-1626 (high, loud): a type name used like a module gets wrong errors

**Source.** `src/check.rs:14767` and `14803` (`str.upper(x)` becomes `upper(str, x)`), `13192` and `7709`.

**Now.**
```
str.upper("a")  -> `upper` takes 1 argument, got 2: upper(s)
                   argument 1 of `upper` must be str, got fn
int.parse("5")  -> fn has no method `parse`
list.len([1])   -> unknown name `list` (did you mean `last`?)
```

**Proposed.**
- ``` `str` is a function, not a module: `upper("a")` or `"a".upper()` ```
- ``` `int` is a function, not a module: `int("5")` reads a number from text```
- ``` `list` is a type, not a value: `len([1])` ```

### Q-1627 (medium, loud): `5 | 3` gives "cannot call `this value`"

**Source.** `callee_name`, `src/check.rs:17415`, falls back to `"this value"`; see also `src/check.rs:14734`.

**Now.** `let x = 5 | 3` gives ``cannot call `this value`: it is int, not a function``.

**Proposed.** ``` `|` passes a value into a function, `x | f`, and `3` is an int: for bits, `bit.or(5, 3)`; for or, `||` ```. In general, print the expression's own text in place of `this value`.

### Q-1628 (medium, silent): a lambda passed through a pipe is not checked against what the builtin gives it

**Source.** `lambda_arity` (`src/check.rs:10331`) is called only at `13180` (`xs.f(…)`) and `14855` (`f(xs, …)`), not for the pipe form.

**Now.** Both `filter(xs, (x, i) => x > 1)` and `xs.filter(…)` get ``` `filter` passes its function one item, but this one takes 2```. The pipe forms get nothing: `xs | filter((x, i) => x > 1)` and `xs | sort_by((p, q) => p - q)`. At run time the latter gives ``missing argument `q` in call to `<fn>` `` (see Q-1638).

**Proposed.** The pipe form gets the call form's message: ``` `sort_by` gives its function one item, not two to compare: say what to sort by, `sort_by((x) => x.n)` ```

### Q-1629 (medium, loud): builtin argument numbers count the piped or receiver value

**Source.** `src/check.rs:14781` (`"argument {i+1}"`), `14767` (the count includes the receiver) and `14803`. The parameter names are already in `PSig.name`, from builtin_docs (`src/check.rs:2771-2779`).

**Now.**
```
"a,b".split(5)      -> argument 2 of `split` must be str, got int
xs | map(5)         -> argument 2 of `map` must be fn, got int
n.split(",")        -> argument 1 of `split` must be str, got int      (n is 5)
xs | join(1, 2)     -> `join` takes 2 arguments, got 3: join(xs, sep)
```

**Guess.** `.split(5)` has one argument, yet the message says "argument 2". In the third case, "argument 1" is `n`, before the dot.

**Proposed.** Name the parameter, and count only what was written in the parentheses:
- ``` `split`'s `sep` must be str, got int```
- ``` `split` works on text, but `n` is int: `str(n).split(",")` ```
- ``` `map`'s `f` must be a function, got int: `map((x) => …)` ```
- ``` `join` takes 1 argument after the piped list, got 2: xs | join(sep)```

### Q-1630 (medium, loud): a destructuring `let` or `for` that fails does not say which part

**Source.** Check: `src/check.rs:5539` and `8853`. Run: `src/interp.rs:4322`, `6321` and `8073`.

**Now.**
- Check: both `let [a, b] = { x: 1 }` and `let { x } = [1, 2]` give ``this `let` never matches the value it is given, so it fails every time it runs``.
- Run: ``` `let` pattern does not match { a: 1 }``` (for `let { a, b }`), ``` `let` pattern does not match [1]``` (for `let [a, b]`), and ``` `for` pattern does not match [1]```.

**Proposed.**
- ``` `let [a, b]` takes a list, but the value is a map: `let { x } = …` takes its fields```
- ``` `let { a, b }` does not match { a: 1 }: `b` is missing```
- ``` `let [a, b]` does not match [1]: the list has 1 item, and the pattern takes 2```
- ``` `for [a, b]` does not match item 0, [1]: the list has 1 item, and the pattern takes 2```

### Q-1631 (medium, loud): `--strict-null` names no expression, operator or fix

**Source.** `src/check.rs:13405` and `13407`. Compare `14847`, which names the argument.

**Now.** `fn l(m: { a: int? }) -> int = m.a * 2` gives ``warning: the left side may be null here (it is int | null)``.

**Proposed.** ``` `m.a` may be null here (it is int?), and `*` does not take null: `(m.a ?? 0) * 2`, or test `m.a != null` first```

### Q-1632 (low, loud): operator, index and loop errors name only the kinds

**Source.** `src/check.rs:9075`, `10519`, `10589`, `10759` and `10909`.

**Now.**
- `xs["k"]` gives `cannot index list with str`.
- `{a: 1} + 1` gives `cannot add map and int`.
- `for x in 5` gives `cannot loop over int`.
- `xs += 1` gives `cannot add list and int`.

**Proposed.** Name the operand, and add the usual fix:
- ``cannot loop over `x`, an int: `for i in range(0, x)` ``
- ``cannot add list and int: `xs + [1]` adds an item``
- ``cannot index list with str: a list takes a place, `xs[0]`; a map takes a key``

### Q-1633 (low, loud): the arity error for a program's own function shows no signature

**Source.** `src/check.rs:14767` and `14793`.

**Now.** With `fn two(a: int, b: int)`, `two(1)` gives ``missing argument `b` in call to `two` ``, and `two(1, 2, 3)` gives ``` `two` takes 2 arguments, got 3```. A builtin shows its signature: ``` `len` takes 1 argument, got 2: len(x)```.

**Proposed.** Add the signature and where the function is defined: ``` `two` takes 2 arguments, got 3: two(a: int, b: int), lib/m.qwe:15```

## Runtime

### Q-1634 (high, loud): an operator, call or index given an error value hides the error's text and where it was made

**Source.** `src/interp.rs:2893`, `3072`, `3109`, `3116`, `5792`, `6151`, `6252`, `6903` and `8105`. In the browser, `runtime.js:332`, `368`, `973`, `983` and `1016` do the same.

**Now.**
```quillo
fn f(s) -> int = int(s)? + 1
let v = json.parse("[\"a\"]")
let r = f(v[0])
print(r * 2)
```
gives ``quillo: v5.qwe:4: cannot multiply error and int``. The same pattern gives `cannot compare error with int`, `cannot index list with error` and `cannot negate error`, and `int("abc") + 1` in a browser handler gives `quillo: cannot add error and int`.

Builtins and typed arguments already say ``got error (it failed before this call, main.qwe:3: …)``.

**Guess.** Which call failed, what its error said, and where.

**Proposed.** The same tail the builtins use: ``cannot multiply error and int: the left side failed before this, v5.qwe:1: not an int: "a" (pass it on with `?`, or give a value with `??`)``

### Q-1635 (high, loud): ordering NaN says "cannot compare float with float"

**Source.** `src/interp.rs:3116`, together with `src/value.rs:2878` (`partial_cmp` gives None). `sort` says the same.

**Now.** `let n = v[0] / 0.0 - v[0] / 0.0` then `n < 1.0` gives ``quillo: v6.qwe:3: cannot compare float with float``.

**Guess.** That one side is NaN, and which one.

**Proposed.** ``cannot compare NaN with 1.0: NaN has no order (it comes from 0.0 / 0.0, or inf - inf): test it first: `n != n` is true only for NaN``

### Q-1636 (medium, loud): arithmetic on null gives no hint, though `<` does

**Source.** `src/interp.rs:3072`, `3109` and `5792`. The hint (`compare_hint`/`NIL_COMPARED`, `src/interp.rs:2876`) is used for `<` only.

**Now.** `v.user.age * 2` gives `cannot multiply null and int`. `xs[i]` past the end, plus 1, gives `cannot add int and null`.

**Proposed.** ``cannot multiply null and int: a missing map key, a field of null and `xs[i]` past the end are null; give a default with `x ?? 0` ``

### Q-1637 (medium, loud): "integer overflow", "decimal overflow" and "division by zero" name no operation, values or builtin

**Source.** About 40 sites, one text each:

| Message | Server | Browser (`runtime.js`) |
|---|---|---|
| integer overflow | `src/interp.rs:3005`, `5788`; `src/builtins.rs:5028` (`abs`), `5128` (`floor`/`ceil`/`round` of `a / b`), `5205` (`round(n, -d)`), `5310`, `5320` (`pow`); `src/numeric.rs:255`, used at `1071`, `1120` (`math.factorial`), `1141`, `1155`, `1156`, `1172`, `1184`, `1235`, `1275`; `src/jitloop.rs:1068` | `351`, `2732`, `4474`, `4547`, `4630`, `4631`, `4636`, `4644`, `4651` |
| decimal overflow | `src/decimal.rs:44` (via `src/interp.rs:2902` and `src/money.rs:528`) | `225` (`decOk`) |
| division by zero | `src/interp.rs:3079`, `src/decimal.rs:45`, `src/builtins.rs:5118` | `240`, `253`, `357`, `984`, `1211` |

**Now.**
- `v.n + 1`, `sum([9223372036854775807, 1])`, `abs(-9223372036854775808)`, `pow(10, 30)` and `math.factorial(30)` all give `integer overflow`.
- `79228162514264337593543950335m * 2` gives `decimal overflow`.
- `7 % v.z` gives `division by zero`.

In a production browser these come with no line (Q-1693), so the text is all there is.

**Guess.** Which operation on the line, with which numbers, whether it was `/` or `%`, and what to use instead.

**Proposed.**
- ``integer overflow: 9223372036854775807 + 1 is past the largest int; use a float (`float(a) + b`) or a dec``
- ``` `pow(10, 30)` is past the largest int: `pow(10.0, 30)` gives a float, `pow(dec(10), 30)` a dec```
- ``` `math.factorial(30)` is past the largest int: 20 is the largest that fits```
- ``` `abs(-9223372036854775808)` has no positive int```
- ``` `sum`: integer overflow at item 1: use `float(...)` or `dec(...)` items```
- ``` `7 % 0`: an int `%` by 0 is an error: test `d != 0` first```

### Q-1638 (medium, loud): lambdas are called `` `<fn>` `` in messages

**Source.** `src/interp.rs:7335`, `7360`, `7369`, `7627`, `7668` and `7676`. The name comes from `src/parser.rs:5237`; only the call chain turns it into "a function" (`src/error.rs:133`).

**Now.** `let h = { go: (a, b) => a + b }` then `h.go(1)` gives ``missing argument `b` in call to `<fn>` ``. The same name shows up for `xs | map((a, b) => a + b)`, for a recursive lambda (``too much recursion (…) in `<fn>` ``), and for a typed lambda (``argument `x` of `<fn>` must be int, got str "s"``).

**Guess.** Which function failed. `<fn>` reads like a bug in Quillo.

**Proposed.** Name a lambda after where it was put (`h.go`, `let f = …`), or else by its line:
- ``missing argument `b` in call to `h.go` (the function made at line 2)``
- ``the function given to `map` takes 2 arguments (a, b), but `map` gives it 1: the item``

### Q-1639 (medium, loud): at run time, calling a value that is not a function names neither the call nor the value

**Source.** `src/interp.rs:6903`. `check` already says ``cannot call `f`: it is int, not a function``.

**Now.** `let g = v.n` then `g(1)` gives `cannot call int: it is not a function`, and `v.nul(1)` gives `cannot call null: it is not a function`.

**Proposed.** ``cannot call `g`: it is int 5, not a function``, adding ``(a missing map key is null)`` for a null field.

### Q-1640 (medium, loud): "cannot compare list with list" and `sort`/`sort_by`/`min`/`max` name no item

**Source.**
- `src/interp.rs:3116`
- `src/value.rs:2877` and `2892` (`compare_lists` gives None without saying where)
- `extreme`, `src/builtins.rs:1021` (`min`/`max`)
- `sort_values`, `src/builtins.rs:1055` (`sort`/`sort_by`)

**Now.**
- `sort_by(v, (r) => [r.age, r.name])`, with one age null, gives ``` `sort_by` cannot compare list with list```.
- `sort_by(v, (r) => r.age)` gives ``` `sort_by` cannot compare str with null```.
- `min([3, "1", 2])` gives ``` `min` cannot compare str with int```.

`sum` on the same data already says ``got the str "1" at item 1``.

**Guess.** Which rows have the missing or mistyped key, out of possibly thousands, and that the null comes from a missing field.

**Proposed.**
- ``` `sort_by` cannot compare the str "7" (item 2) with null (item 1): an item without that field gives null; give one with `?? 0` ```
- ``` `sort_by` cannot compare list with list: at place 0 of each, null (item 1) with int (item 0)```

### Q-1641 (medium, silent): a builtin called through a variable with too few arguments runs on nothing

**Source.** `src/interp.rs:6824` refuses only more than `most_args`; nothing refuses too few. `check` catches direct calls only.

**Now.**
```quillo
let fs = [len, split]
print(fs[0]())
print(fs[1]("a"))
```
prints `0` and `["a"]`, with no error.

**Proposed.** ``` `split` takes 2 arguments, got 1: split(s, sep)```, the text a direct call gets.

### Q-1642 (low, loud): a misspelled method gets no "did you mean"

**Source.** `src/interp.rs:6564`; `check` uses the same text.

**Now.** `v[0].uper()` gives ``str has no method `uper` ``, and `xs.lenght()` gives ``list has no method `lenght` ``. An unknown plain name already gets ``(did you mean `upper`?)``.

**Proposed.** ``str has no method `uper` (did you mean `upper`?)``

### Q-1643 (low, loud): `range`, `repeat`, `..`, bool ordering and `match` give no value, limit or fix

**Source.** `src/interp.rs:3116`, `3128`, `3129` and `6183`; `src/builtins.rs:1140` (`range`) and `5540` (`repeat`); `runtime.js:1048`, `1053` and `2212`.

**Now.**
- `0..20000000` and `range(0, v.big * 10, 1)` give `range is too large`.
- Both `repeat("ab", v.big * 10)` and `repeat("ab", -10)` give ``` `repeat` count is negative or too large```.
- `0..2.5` and `"1"..5` give ``` `..` needs two ints```.
- `false < true` gives `cannot compare bool with bool`.
- A `match` with no `_` gives ``no `match` arm matches 3``.

**Proposed.**
- ``` `0..20000000` is too large: a range holds at most 10,000,000 ints; loop with `for i in a..b` without making the list```
- ``` `repeat` count is -10: it is 0 or more```
- ``` `repeat`: "ab" 500000000 times is 1,000,000,000 bytes, more than 100,000,000```
- ``` `..` needs two ints, got float 2.5 on the right: `floor(x)` makes an int```
- ``cannot compare bool with bool: booleans have no order``
- ``no `match` arm matches 3: add `_ => …` for the rest``

---

## Standard library

### Q-1644 (high, loud): `int("99999999999999999999")` says "not an int", and the whole text goes into the error

**Source.** `src/builtins.rs:465` (`not an int: {:?}`), `476` (`not a number`) and `495` (`not a decimal`).

**Now.**
```
int("99999999999999999999")  -> err("not an int: \"99999999999999999999\"")
int("3.5")                   -> err("not an int: \"3.5\"")
int(repeat("x", 300))        -> err("not an int: \"xxxx…(all 300)…\"")
int(9.9e30)                  -> err("9900000000000000000000000000000 is too large for an int")
```

**Guess.** Whether the digits are wrong or just too many: the float of the same size says "too large". And that `"3.5"` needs `int(float(s))`. A request body given to `int()` goes into the error, and into the log, whole.

**Proposed.**
- ``` `int`: "99999999999999999999" is too large for an int (at most 9223372036854775807): use `dec(...)` ```
- ``` `int`: "3.5" is not a whole number: `int(float(s))` drops the fraction, `round(float(s))` rounds it```
- ``` `int`: "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx…" (300 characters) is not an int```, shortening the text to its first 40 characters.

### Q-1645 (high, loud): a file that stands where a folder is needed gives "File exists (os error 17)"

**Source.** `src/imaging.rs:377` (`create_dir_all(dir).map_err(|e| e.to_string())`, with no path) and `src/fetch.rs:1628-1630` (the `save:` option of `http.*`).

**Now.** `red.png` is a file:
```
image.convert("red.png", "red.png/x.png")                -> err("image: File exists (os error 17)")
http.get(url, null, {save: "red.png/x.bin"})             -> err("http: save: red.png/x.bin: File exists (os error 17)")
```

**Guess.** Which path, and that the problem is a file standing where a folder is needed, not a file that "exists".

**Proposed.**
- `image.convert: cannot write red.png/x.png: red.png is a file, not a folder`
- `http: save: cannot write red.png/x.bin: red.png is a file, not a folder`

### Q-1646 (medium, loud): `image.*` errors never name the file, and the decoder's text is passed on unchanged

**Source.**
- `reader`, `src/imaging.rs:57`
- `friendly_image_err`, `src/imaging.rs:200-205`
- `err_value`, `src/imaging.rs:259`, which adds only `image:`
- `src/imaging.rs:377`, `395` and `402-418`
- `src/builtins.rs:2745` (`save_upload: {}`, without the target; read from code)

This is related to Q-1473, which removed only the debug-struct text.

**Now.**
```
image.info("nope.png")    -> err("image: No such file or directory (os error 2)")
image.info("fake.png")    -> err("image: Format error decoding Png: Invalid PNG signature.")
image.info("short.gif")   -> err("image: Format error decoding Gif: Unexpected End of File")
image.convert("nope.jpg", "o6.png") -> err("image: No such file or directory (os error 2)")
image.info(".")           -> err("image: Is a directory (os error 21)")
```

**Guess.** Which file, the source or the target of `convert`, and what "Format error decoding Png" means for them.

**Proposed.**
- `image.info: nope.png: no such file`
- `image.info: fake.png is not a PNG image (its first bytes are not a PNG's), though its name ends in .png`
- `image.info: short.gif: the GIF ends early (cut off or damaged)`
- `image.convert: the source, nope.jpg: no such file`
- `save_upload: cannot write uploads/a.png: <reason>`

### Q-1647 (medium, loud): `http.*`, service and cluster errors pass the HTTP and TLS libraries' text on

**Source.**
- `src/fetch.rs:232`, `683`, `719`, `721`, `858`, `866`, `886`, `959`, `992`, `1037` and `1967-1969` (`e.to_string()`)
- `src/service.rs:363`, `2032`, `2466-2475`, `2597` and `3974`
- `src/cluster.rs:77` and `111`

**Now.**
```
http: http://127.0.0.1:47123/: Connection Failed: Connect error: Connection refused (os error 61)
http: http://no-such-host-zz.invalid/: Dns Failed: resolve dns name 'no-such-host-zz.invalid:80': failed to lookup address information: nodename nor servname provided, or not known
http: https://self-signed.badssl.com/: Connection Failed: tls connection init failed: invalid peer certificate: UnknownIssuer
http: https://expired.badssl.com/: … certificate expired: verification time 1796255925 (UNIX), but certificate is not valid after 1428883199 (367372726 seconds ago)
http: ca ./nope.pem: I/O error: No such file or directory (os error 2)
quillo: app2.qwe:1: risk.qwe is not here, and service risk did not give its functions: service risk: unreachable at http://127.0.0.1:47997 (http://127.0.0.1:47997/_quillo/service/_contracts: Connection Failed: Connect error: Connection refused (os error 61))
quillo: cannot register with http://127.0.0.1:47998: http://127.0.0.1:47998/register?service=a&port=47268&ttl=15: Connection Failed: Connect error: Connection refused (os error 61) (trying again)
```
The URL is there, which is good.

**Guess.**
- `UnknownIssuer` is a Rust name, and the fix, the `ca:` option, is not mentioned.
- The expiry time is in Unix seconds.
- The address appears twice in the service and cluster errors.

**Proposed.** Turn each kind of failure into words once, in one place:
- `http: http://127.0.0.1:47123/: connection refused: nothing listens at 127.0.0.1:47123`
- `http: http://no-such-host-zz.invalid/: no address found for the host no-such-host-zz.invalid`
- ``http: https://self-signed.badssl.com/: its certificate is not signed by an authority this machine trusts: give the issuer's PEM as `ca:` ``
- `http: https://expired.badssl.com/: its certificate expired on 2015-04-12 23:59:59 UTC`
- `app2.qwe:1: service risk: risk.qwe is not here, and nothing answers at http://127.0.0.1:47997 (connection refused) to give its functions`
- `cannot register with limer at http://127.0.0.1:47998: connection refused (trying again)`

### Q-1648 (medium, silent): misspelled or mistyped option keys are ignored without a word

**Source.**
- `markdown`, `src/builtins.rs:5627-5631`, reads only `html` and `inline`. `markdown_page` (`src/builtins.rs:5559`) refuses unknown keys.
- `job_of`, `src/imaging.rs:321-357`, ignores unknown keys and values of the wrong type, and clamps `quality` to 100.
- `name_opt`, `src/jobs.rs:122-131`, reads only `name`.
- `http.stream`, `src/fetch.rs:2418-2430`: a `method` that is not text is taken as GET, and `headers` that is not a map is dropped.

These already refuse bad keys, and are the model: `http.get` (`src/fetch.rs:382`), `file`, `files`, `navigate`, `page_head`, `media.*` and `notification.send`.

**Now.** `quillo check` says ok for each of these:
```quillo
markdown("# x", {inlin: true})                             // <h1>x</h1>
image.convert("red.png", "o1.png", {widht: 10})            // full size
image.convert("red.png", "o2.png", {width: "10"})          // full size
image.convert("red.png", "o3.jpg", {quality: 500})         // written at 100
schedule("1h", () => print(1), {nme: "x"})                 // unnamed
http.stream(url, (c) => print(c), {headers: "x-a: 1", method: 5})   // a GET with no x-a
```

**Proposed.**
- ``` `markdown` has no option `inlin`: it takes `html` and `inline` ```
- ``` `image.convert` has no option `widht`: it takes `width`, `crop`, `format` and `quality` ```
- ``` `image.convert`: `width` is a whole number of pixels, got "10"```
- ``` `image.convert`: `quality` is from 1 to 100, got 500```
- ``` `schedule` has no option `nme`: it takes `name` ```
- ``` `http.stream`: `headers` is a map of header names to text, got str```

The literal cases should be check errors too.

### Q-1649 (medium, silent): `http.get(url, {timeout: 5})` sends the options as headers

**Source.** `src/fetch.rs`: the second argument of `http.get` and `http.delete`, and the third of `http.post`/`put`/`patch`, is the headers. The options come after them. `src/check.rs` has no rule for this.

**Now.** Against a server that echoes the headers it gets, `http.get("http://127.0.0.1:47312/", {timeout: 5, redirects: 0})` sends
`{'Host': …, 'timeout': '5', 'redirects': '0', …}`. No timeout applies, redirects are followed, and `check` says ok. `fetch`, axios and `requests` all take options in that place, which is where the mistake comes from.

**Proposed.** A check warning, and the same message at run time, when every key of the headers map is the name of an option:
``` `http.get`'s second argument is the headers, and `timeout` and `redirects` are options: http.get(url, null, { timeout: 5, redirects: 0 })```

### Q-1650 (medium, silent): `js(...)` in a route, a script or a server fn gives null without a word

**Source.** `src/builtins.rs:5985-5992`: `js` gives `Nil` whenever the name is a string. This is not Q-105, which was about `state x = js(...)` in a component.

**Now.**
```quillo
route GET / = {
  let n = js("Date.now")
  return `n=${n}`
}
```
`check` says ``ok (1 route, 0 functions, 0 components)``, and the page is `n=null`. A script's `print(js("Math.max", 1, 2))` prints `null`.

**Proposed.** A check error, and the same message at run time:
``` `js` calls the browser's JavaScript, and a route runs on the server: call it in a component's event handler or @mount```

### Q-1651 (medium, loud): a `re.*` pattern from data that does not compile shows neither the pattern nor the place

**Source.** `src/re.rs:420` (``fail(line, format!("`{}`: {}", f, e))``).

**Now.** A pattern read from JSON, `^[a-z]+@[a-z]+\.(com|org`, gives ``` `re.find`: `(` without its `)` ```. Other compile errors say ``in {n,m}, n is more than m`` and ``a range in […] goes from the lower character to the higher``. When the pattern is written in the call, `check` shows the line, so this matters for patterns that come from config, a row or a visitor.

**Proposed.** ``` `re.find`: the pattern "^[a-z]+@[a-z]+\.(com|org" has a `(` at character 16 without its `)` ```, shortening the pattern to 40 characters and counting the place in characters.

### Q-1652 (medium, loud): `schedule("5 minutes")` is read as a cron line, and `every("5s")` gets two errors

**Source.** `src/jobs.rs:112` reads any text with a space as a cron line. `every_ms`, `src/jobs.rs:100-106`, has one message for anything that is not a number, and the signature check adds a second error.

**Now.**
```
schedule("5 minutes", f)  -> `schedule`: a cron line has 5 fields (minute hour day month weekday), got "5 minutes"
every("5s", f)            -> `every` on the server takes at least 1 millisecond: every(50, step)
                             argument 1 of `every` must be num, got str
```

**Proposed.**
- ``` `schedule`: "5 minutes" is neither a duration nor a cron line: write "5m" (s, m, h, d, w, y), or 5 fields, "*/5 * * * *"```
- ``` `every` takes milliseconds as a number, got "5s": every(5000, step), or schedule("5s", f)```, as one error, not two.

### Q-1653 (low, loud): builtin argument errors give the type, never the value, and in other words than `check`

**Source.** `want`, `src/builtins.rs:243-247`, behind `s_arg`, `l_arg`, `i_arg`, `m_arg` and `f_arg`, which most builtins use. Also `src/crypto.rs:38`, `src/imaging.rs:241` and `src/i18n.rs:443` and `448`.

**Now.**
- At run time: ``` `upper` expects a str as argument 1, got int```, and ``` `join` expects a list as argument 1, got map```.
- In check: ``argument 1 of `upper` must be str, got int``.

**Guess.** Which value came in, from JSON or a row. "got map" does not say which map.

**Proposed.** Add the value, shortened to 40 characters as `sum` and `exit` already do, and use one wording for check and run: ``argument 1 of `join` must be a list, got the map { a: 5 }``.

### Q-1654 (low, loud): the OS's "(os error N)" text in file builtins, missing-program messages and listen errors

**Source.**

| Area | Sites |
|---|---|
| File builtins | `src/builtins.rs:4695` (`read_file`), `4720` (`write_file`), `4794` and `4801` (`delete_file`); `src/i18n.rs:76` and `86` (`translations`) |
| A missing program file, worded four ways | `src/check.rs:3483` (run, check, mcp), `src/describe.rs:166` (docs), `src/confirm.rs:4622` and `4776`, `src/testing.rs:108` |
| Listen errors | `src/main.rs:1159`, `2586` and `2685`; `src/server.rs:7147`, `7155`, `7168` and `7626` |

**Now.**
```
err("read_file: .: Is a directory (os error 21)")
err("write_file: red.png/x.txt: Not a directory (os error 20)")
`translations`: cannot read ./nolocales: No such file or directory (os error 2)
quillo run nope.qwe     -> nope.qwe: error: cannot read file: No such file or directory (os error 2)
quillo docs nope.qwe    -> quillo: cannot read nope.qwe: No such file or directory (os error 2)
quillo confirm nope.qwe -> quillo confirm: no program: nope.qwe is not a file (name the main .qwe file first)
quillo test nope.qwe    -> quillo: cannot find `nope.qwe`
cannot listen on 127.0.0.1:47123: Address already in use (os error 48)
cannot listen on 127.0.0.1:80: Permission denied (os error 13)
cannot listen on 999.1.1.1:47124: failed to lookup address information: nodename nor servname provided, or not known
```

**Proposed.** One helper that turns an `io::ErrorKind` into words, and then:
- `read_file: . is a folder, not a file`
- `write_file: red.png/x.txt: red.png is a file, not a folder`
- `quillo: there is no nope.qwe here (in /path/to/cwd)`, the same for every command
- `cannot listen on 127.0.0.1:47123: another program has that port: give another with --port, or --port 0 for any free one`
- `cannot listen on 127.0.0.1:80: ports below 1024 need root here: use --port 8080 behind a proxy`
- `--host 999.1.1.1 is not an address or a host name this machine knows`

### Q-1655 (low, silent): a cron line that can never run is accepted

**Source.** `Cron::parse`, `src/jobs.rs:199-223`, checks each field on its own.

**Now.** `schedule("* * 31 2 *", f)` checks and runs, and the job never runs. The same holds for `30 2`, `31 4`, `31 6`, `31 9` and `31 11`.

**Proposed.** ``` `schedule`: "* * 31 2 *" never runs: February has no day 31```

### Q-1656 (low, silent): `t(key, values)` leaves `{name}` when the value is missing

**Source.** The `t` builtin, `src/i18n.rs` around lines 440-470. `check` does not compare a translation's placeholders with the values given.

**Now.** With `translations({en: {hi: "Hi {name}"}})`, `t("hi", {nam: "x"})` gives `Hi {name}`, with no warning in check or at run time.

**Proposed.** A check warning when both are written in the program, and otherwise a log line once per key:
``translation `hi` (en) uses {name}, and `t("hi", …)` gives no `name` (it gives `nam`)``

### Q-1657 (low, loud): `json.parse("")` gives "EOF while parsing a value at line 1 column 0"

**Source.** `src/builtins.rs:3256` (``invalid JSON: {}`` of serde_json's error).

**Now.**
- `json.parse("")` gives `invalid JSON: EOF while parsing a value at line 1 column 0`.
- `"[1,2"` gives `EOF while parsing a list at line 1 column 4`.
- `"{bad"` gives `key must be a string at line 1 column 2`.

**Proposed.**
- `invalid JSON: the text is empty`
- `invalid JSON: the text ends inside a list, at line 1, column 4`
- `invalid JSON: a key is written in double quotes, at line 1, column 2: {"bad": …}`

## Database

### Q-1658 (high, loud): PostgreSQL's hint and error position are dropped

**Source.** `describe`, `src/pg.rs:1069-1080`, keeps `message`, `detail` and `code`, and drops `hint()` and `position()`.

**Now.** On PostgreSQL 17:
```
select nme from users      -> db: column "nme" does not exist [42703]
select lenght(name) …      -> db: function lenght(text) does not exist [42883]
… where name = 1           -> db: operator does not exist: text = integer [42883]
selct * from users         -> db: syntax error at or near "selct" [42601]
```
psql shows `HINT: Perhaps you meant to reference the column "users.name".` and the place. SQLite does give the place: `… at offset 7`.

**Proposed.**
- `db: column "nme" does not exist, at character 8 (Perhaps you meant to reference the column "users.name".) [42703]`
- `db: syntax error at or near "selct", at character 1 [42601]`

### Q-1659 (medium, loud): a failed migration names the file but not the statement or line

**Source.** `src/migrate.rs:270`, `276`, `464`, `470`, `520` and `526` (`migration {} failed: {}`).

**Now.** In a 4-statement file whose third statement fails: `db.migrate: migration 002_b.sql failed: no such table: bb`. A SQLite syntax error prints the whole statement, a line break, and an offset into the statement rather than the file.

**Proposed.**
- ``db.migrate: migrations/002_b.sql:3: no such table: bb (in `insert into bb (id) values (2)`; the file was rolled back)``
- `db.migrate: migrations/002_b.sql:1:8: near "tabel": syntax error`

### Q-1660 (medium, loud): a connection failure does not say where it tried

**Source.** `src/pg.rs:1081-1090`, `src/my.rs:208-241` and `571`, `db_err` (`src/db.rs:783`), and `src/db.rs:3803`, where `$QUILLO_DB` is opened on first use.

**Now.**
```
db.open("postgres://me@localhost:47991/app") -> db: error connecting to server: Connection refused (os error 61)
db.open("postgres://me@nohost.invalid/app")  -> db: error connecting to server: failed to lookup address information: …
db.open("mysql://root@localhost:47992/app")  -> db: Input/output error: Input/output error: Connection refused (os error 61)
db.open("notdb.db") (a text file)            -> db: file is not a database
```
With `QUILLO_DB=postgres://…:47995/app`, every call fails the same way, and nothing names `$QUILLO_DB`. A replica is named (`db.open: replica postgres://…: …`), which is the model to follow.

**Proposed.**
- `db: cannot connect to PostgreSQL at localhost:47991 (database app): connection refused: is the server running, on that port?`
- `db: notdb.db is not a SQLite database`
- `db: the program's database ($QUILLO_DB, PostgreSQL at localhost:47995) cannot be opened: connection refused`

### Q-1661 (medium, loud): SQLite's constraint and type errors name no value, and its foreign-key error names nothing

**Source.** `db_err`, `src/db.rs:783`, passes SQLite's text on as it is.

**Now.**

| Mistake | SQLite | PostgreSQL |
|---|---|---|
| a duplicate email | `db: UNIQUE constraint failed: users.email` | `… (Key (email)=(a@x) already exists.) [23505]` |
| `age` -1 | `db: CHECK constraint failed: age > 0` | `… (Failing row contains (…).) [23514]` |
| `team` 99 | `db: FOREIGN KEY constraint failed` | `… (Key (team)=(99) is not present in table "teams".) [23503]` |
| 1.5 into an `integer primary key` | `db: datatype mismatch` | |

SQLite is what `quillo test` uses, so this is the text most developers see first. The driver has the statement and the values, so it can add them.

**Proposed.**
- `db: UNIQUE constraint failed: users.email (the value "a@x" is there already)`
- `db: FOREIGN KEY constraint failed: users.team = 99 is not an id in teams`
- `db: datatype mismatch: users.id is an integer primary key, got 1.5`

### Q-1662 (medium, loud): `db.exec_many` does not say which row failed

**Source.** `src/db.rs:5949-6025`: a row's error is given back as it is (`err => return Ok(err)`).

**Now.** `db.exec_many("insert into u (id, n) values (?, ?)", [[5, 1], [6, 2], [5, 3]])` gives `db: UNIQUE constraint failed: u.id`. A row of the wrong size is already named: `db: row 2 has 1 value, the first has 2`.

**Proposed.** `db: row 3 of 3: UNIQUE constraint failed: u.id (the value 5 is there already); nothing was inserted`

### Q-1663 (medium, loud/silent): PostgreSQL's parameter-type error counts from 0; SQLite stores the value without a word

**Source.** `bad`, `src/pg.rs:2181-2183`, wrapped by tokio_postgres's "error serializing parameter N".

**Now.** `insert into users (name, n) values (?, ?)` with `"a", "b"`, where `n` is an `int` column:
- PostgreSQL: `db: error serializing parameter 1: cannot send str "b" as int4`
- SQLite: `{ changes: 1, last_id: 1 }`, and the row holds `n: "b"`.

Elsewhere Quillo counts values from 1 (`db: value 1 is NaN…`).

**Proposed.** ``db: value 2 is the str "b", and n is an int column (int4): pass `int("b")`, or a number``. Optionally, warn once per column on SQLite, as Q-628 does for money.

### Q-1664 (medium, loud): `no value for :id` does not say what the map held; `no value for ?` does not say which `?`

**Source.** `src/sql.rs:1651-1652` and `src/db.rs:4595`.

**Now.** `db.one("… where id = :id", {idd: 1})` gives `db: no value for :id`. `db.query("… id = :id and name = ?", {id: 1})` gives `db: no value for ?`.

**Proposed.**
- ``db: no value for `:id`: the map has `idd` (did you mean `id`?)``
- ``db: the 2nd placeholder is `?`, which takes no value from a map: name it (`:name`), or give the values in order after the SQL``

### Q-1665 (medium, loud): the parameter-count message misleads for `$1` mixed with `?`, and for `?2`

**Source.** `wrong_count`, `src/sql.rs:1957`.

**Now.**
- `… id = $1 and name = ?` with `1, "a"` gives `db: the query has 1 parameter, got 2`.
- `… id = ?2` with `1` gives `db: the query has 2 parameters, got 1`.

**Proposed.**
- ``db: `$1` and `?` do not mix in one statement (with `$1`, a `?` is jsonb's operator): write `$2` for the second value``
- ``db: `?2` takes value 2, and 1 value was given``

### Q-1666 (low, loud): several statements in a query: Quillo's message on SQLite, the server's raw one on PostgreSQL

**Source.** `MORE_THAN_ONE`, `src/db.rs:4615` and `4621`, is used only for SQLite.

**Now.** On SQLite, `db.one("select 1; select 2")` gives a good message (`the SQL has more than one statement: …`). On PostgreSQL it gives `db: cannot insert multiple commands into a prepared statement [42601]`.

**Proposed.** The `MORE_THAN_ONE` text on PostgreSQL and MySQL too, keeping the `[42601]` code.

### Q-1667 (medium, silent): SQLite takes `"a"` as text where PostgreSQL takes it as a column

**Source.** The SQLite connection setup in `src/db.rs`. There is no `SQLITE_DBCONFIG_DQS_DML`/`_DDL` anywhere in `src/`, so double-quoted text stays on.

**Now.** On SQLite, `db.exec("insert into users (name) values (\"zz\")")` works, and so does `where name = "zz"`. PostgreSQL says `column "zz" does not exist [42703]`. Code tested on SQLite, the default and what `quillo test` uses, then fails in production. Per the project's rule, differences between databases are the driver's job.

**Proposed.** Turn double-quoted text off on SQLite, and say: `db: no such column: zz (in SQL, "zz" is a column's name: write 'zz' for text)`

### Q-1668 (medium, loud): database URL errors do not name the bad part

**Source.** `src/pg.rs:40`, `548` and `601`; `src/my.rs:86`. A good port message already exists at `src/db.rs:4013`.

**Now.**
- `postgres://me@localhost:notaport/app` and `…/postgres?foo=1` both give `db: bad Postgres URL: invalid connection string`.
- `mysql://u@localhost/app?pool_size=8` gives ``db: Unknown connection URL parameter `pool_size'``. MySQL uses `pool_max`, as the guide says.

**Proposed.**
- ``db: the port in the PostgreSQL URL, `notaport`, is not a number from 0 to 65535``
- ``db: the PostgreSQL URL has no option `foo` (it takes sslmode, schema, pool_size, options, …)``
- ``db: `pool_size` is PostgreSQL's: on MySQL write `pool_max=8` ``

### Q-1669 (low, loud): MySQL errors are the driver's text, shaped differently from PostgreSQL's

**Source.** `failed`, `src/my.rs:565-571`, and `src/my.rs:208-241`. Read from code, and from the test samples at `src/db.rs:7867-7891`.

**Now.** ``Server error: `ERROR 23000 (1452): Cannot add or update a child row: …'``: the code comes first, the quotes do not match, and the "Input/output error" is doubled (Q-1660).

**Proposed.** The PostgreSQL shape: `db: Cannot add or update a child row: a foreign key constraint fails [23000, 1452]`

### Q-1670 (low, silent): `check` passes SQL-call mistakes it could see in the program's own text

**Source.** `src/check.rs`: its database rules only warn about a list given as a parameter (Q-629). The isolation message is at `src/txn.rs:95-108`.

**Now.** `check` says ok for each of these, and each fails when it runs:
- `db.exec("… values (?, ?)", "d@x")`
- `db.one("… :id", {idd: 1})`
- `db.query("select 1; select 2")`
- `db.transaction({ isolation: "serialisable" }, …)`

`check` already refuses a misspelled option key (`isolaton`).

**Proposed.**
- ``this SQL has 2 `?`, and `db.exec` is given 1 value``
- ``the SQL names `:id`, and the map has no `id` (did you mean `idd`?)``
- The isolation message as it is now, plus ``(did you mean "serializable"?)``

### Q-1671 (low, loud): `idempotent`: a failure in the key table's query becomes "the database failed"

**Source.** `src/idempotency.rs:716` (`Err(_) => return Err("the database failed".into())`), shown through `db_failed` at line 358. Read from code.

**Now.** When the key table's query fails before any SQL is sent, for example with no tenant database or a `quillo confirm` refusal, the message is `could not record the Idempotency-Key: the database failed`, and the reason is lost from the log too.

**Proposed.** Keep the reason: `could not record the Idempotency-Key: there is no tenant "acme": new_tenant("acme", …) makes its database`.

## Server, CLI and config

### Q-1672 (high, loud): a route's `{ json: ... }` pattern says "`json` is missing" when the body is not JSON or has another content type

**Source.** `src/interp.rs:8164` (``` `{}` is missing, and must be {}{}```). "what its pattern takes" comes from `src/interp.rs:8150`, and the line is logged at `src/server.rs:1966`.

**Now.** With `route POST /form { json: { name: str, tags: [int] } } { … }`, three different bodies give the same line under `--watch`:
- `notjson` sent as application/json
- the cut-off JSON `{"name":"x","tags":[1],`
- valid JSON sent with curl's default form content type

```
POST /form (r.qwe:1): `json` is missing, and must be what its pattern takes
```

**Guess.** Whether the body arrived at all, whether the JSON is broken or the content type is wrong, and what shape is wanted.

**Proposed.**
- ``POST /form (r.qwe:1): `json` is missing: the body came as application/x-www-form-urlencoded, not application/json (send `content-type: application/json`, or take `form: {…}`)``
- ``POST /form (r.qwe:1): `json` is missing: the body is not JSON (line 1, column 24: it ends early)``
- In place of "what its pattern takes": `must be a map with name: str, tags: [int]`

### Q-1673 (high, silent): under `--watch`, a builtin error that a route returns gets no log line

**Source.** `value_response`, `src/server.rs:5056-5060`, logs only `Value::Err(e, true, _)`. `hidden` (`src/server.rs:4890-4894`) returns None under SHOW_ERRORS, so `log_hidden` (`src/server.rs:4857`) never runs. A body value takes the same path at `src/server.rs:5125`.

**Now.** For `route GET /q { let n = int("abc")?  return `${n}` }`:
- Production log: `quillo: error: GET /q (rid ebdc8e5b233bca38): h.qwe:11: not an int: "abc"`, and the page gets `internal error`. This is right.
- `--watch` log: only `GET /q -> 500 (0.0ms)`, and the page gets `{"error":"not an int: \"abc\""}`, with no file or line.

So the mode meant for development says less than production. Q-161 covered the production side.

**Proposed.** Log it in both modes, as production does, and under `--watch` add the place to the page: `{"error":"h.qwe:11: not an int: \"abc\""}`.

### Q-1674 (high, loud): `service x = "http://..."` or a missing service file: `check` and `run` disagree

**Source.** `src/service.rs:569` (`cannot read {}: {}`) and `3977`; `src/check.rs:4825`.

**Now.**
```
$ quillo check app.qwe       # service risk = "http://127.0.0.1:47997"
app.qwe:1: warning: service risk: http://127.0.0.1:47997 is not here, so its calls are not checked; it must run elsewhere (QUILLO_SERVICE_RISK or --service-url)
$ quillo run app.qwe
quillo: app.qwe:1: cannot read ./http://127.0.0.1:47997: No such file or directory (os error 2)
```
With `"risk.qwe"` and no such file, the run says `cannot read ./risk.qwe: No such file or directory (os error 2)`.

**Guess.** That the string always names the service's file, and that its address goes in `--service-url`.

**Proposed.**
- A URL, as an error in `check` too: ``` `service risk` names its file, not its address: write `service risk = "risk.qwe"`, and give the address with `--service-url risk=http://127.0.0.1:47997` (or QUILLO_SERVICE_RISK)```
- A missing file: `service risk: risk.qwe is not here: put it beside app2.qwe, or say where it runs with --service-url risk=http://host:port`

### Q-1675 (medium, loud): TLS file errors pass the PEM library's text on

**Source.** `src/h2srv.rs:207-209`, `214` and `227` (the last with no paths), and `src/wt.rs:2726` (with no path).

**Now.**
```
--https --tls-cert c1.pem --tls-key c1.pem   -> quillo: cannot read --tls-key c1.pem: no items found
--https --tls-cert trunc.pem --tls-key k1.pem -> quillo: cannot read --tls-cert trunc.pem: missing section end marker: [67, 69, 82, 84, 73, 70, 73, 67, 65, 84, 69]
```
The byte array is "CERTIFICATE" in ASCII.

**Proposed.**
- `--tls-key c1.pem holds no private key (it holds a certificate: was the certificate given twice?)`
- `--tls-cert trunc.pem is cut short: its -----BEGIN CERTIFICATE----- has no -----END CERTIFICATE-----`
- Name both paths at `src/h2srv.rs:227`, and the path at `src/wt.rs:2726`.

### Q-1676 (medium, silent): options that need another option are accepted, and a bad PEM is not checked at start

**Source.**
- `src/main.rs:1451-1457`, together with `2217`: `--h3-port` is used only with `--https` or `--http3`.
- `src/main.rs:1785`, together with `src/wt.rs:60-66`: `tls_pair_problem` returns None when a file does not parse. The failure only shows later, at `src/wt.rs:2613`.

**Now.**
- `quillo run a.qwe --tls-cert a.qwe --tls-key a.qwe` starts plain http: `1 route listening on http://…`.
- `--h3-port 0` without `--http3` does the same.

**Proposed.**
- `--tls-cert and --tls-key are used for WebTransport only here: add --https to serve pages over TLS`, with the same PEM checks `--https` makes, at start.
- `--h3-port goes with --http3 or --https: quillo run app.qwe --https --h3-port 8443`

### Q-1677 (medium, loud): a request-pattern 400 does not name the failing item

**Source.** `src/interp.rs:8133`, `8180-8186` and `8192`.

**Now.**
- The body `{"name":"x","tags":[1,"a"]}` gives ``POST /form (r.qwe:1): `json.tags` is a list, not a list of int``.
- The body `[1]` gives `the request does not match its pattern`.

The rpc and MCP doors already say ``` `tags[0]` must be str, got int 1```. The values are left out on purpose, but the place and the type are not values.

**Proposed.**
- ``POST /form (r.qwe:1): `json.tags[1]` is text, not an int``
- ``POST /form (r.qwe:1): `json` is a list, not a map with name: str, tags: [int]``

### Q-1678 (medium, loud): the policy file says "the wrong kind of value", and an unknown key lists 34 names

**Source.** `src/policy.rs:1007`; `src/confirm.rs:3422` for quillo.confirmed.

**Now.**
- `[limits] workers = "x"`, `[run] watch = "yes"` and `[plugins] build = 1` each give ``p.toml:2: `limits.workers` has the wrong kind of value`` (with their own key).
- `[run] max_compute = 5` gives ``` `run.max_compute` is not something a policy says (it says plugins.build, … 34 names …)```.
- In quillo.confirmed, `htp = […]` gives ``./quillo.confirmed: error: ./quillo.confirmed: line 2: `htp` is not something …``, with the path twice.

**Proposed.**
- ``p.toml:2: `limits.workers` is a positive number, as `--workers` takes, not "x"``
- ``p.toml:2: `run.max_compute` is not something a policy says: `max_compute` goes under `[limits]` ``
- ``quillo.confirmed:2: `htp` is not something quillo.confirmed says (did you mean `http`?)``

### Q-1679 (medium, loud/silent): `quillo.lock`'s "incomplete entry" names nothing, and a misspelled key is dropped

**Source.** `src/packages.rs:197` (the incomplete entry), `222` (no line number), `226` (keys before the first section are dropped) and `239` (`_ => {}` drops unknown keys).

**Now.**
- `fle = "widgets.qwep"` gives `quillo remove: quillo.lock has an incomplete [package] entry`.
- `product "widgets"` gives ``quillo.lock: expected `key = "value"`, got `product "widgets"` ``, with no line.

**Proposed.**
- ``quillo.lock:1: [package.acme] has no `product` or `file` (`fle` on line 3 is not a key: did you mean `file`?)``
- ``quillo.lock:3: expected `key = "value"`, got `product "widgets"` ``

### Q-1680 (medium, loud): a missing `.qwep` gives the OS's error, and the lock lookup says "file not found"

**Source.** `src/check.rs:4945`, and `src/packages.rs:588` (`cannot read {}: file not found`; read from code, since only an official build reaches it).

**Now.** `import "acme/widgets.qwep" use Thing` gives ``m.qwe:1: error: cannot read ./acme/widgets.qwep: No such file or directory (os error 2)``, from both `check` and `run`. `check` does not look in quillo.lock.

**Proposed.**
- ``m.qwe:1: acme/widgets.qwep is not here, and quillo.lock does not list it: `quillo add acme/widgets` fetches it``
- At `src/packages.rs:588`: `acme/widgets.qwep is not here, and quillo.lock has no entry with file = "acme/widgets.qwep"`

### Q-1681 (medium, loud): errors in `every`/`schedule` jobs are logged as requests to `/_quillo/tick/...`

**Source.** `src/jobs.rs:439`, logged by `src/server.rs:4913` and the access line. `src/server.rs:6925` hides only the 200s.

**Now.** `every(300, tick)`, where `tick` fails, logs both of these every 300 ms:
```
quillo: error: POST /_quillo/tick/tick?at=1796255906100 (rid 3ea303f3d5c76e6e): t4.qwe:2: not an int: "x"
POST /_quillo/tick/tick?at=1796255906100 -> 500 (0.1ms)
```

**Proposed.** `quillo: error: every(300, tick) (t4.qwe:5): t4.qwe:2: not an int: "x"`, with no access line. Print a repeated error once, with a count.

### Q-1682 (medium, loud/silent): a route that answers a function is logged with no file or line, and `check` passes it

**Source.** `src/server.rs:5135`.

**Now.** `route GET /fn = f`, where `f` is a fn, checks clean. The visitor gets `internal error`, and the log says `the answer's value cannot be written as JSON: a function cannot be written as JSON`.

**Proposed.** A check error: ``s.qwe:4: the answer of GET /fn is the function `f`, not its result: call it, `f(…)` ``. At run time, name the path: ``` `answer.items[2].handler` is a function, which JSON cannot hold```.

### Q-1683 (medium, loud): 20 `quillo run` option errors do not say what was given

**Source.** `src/main.rs:1406`, `1417`, `1423`, `1429`, `1447`, `1454`, `1523`, `1583`, `1602`, `1623`, `1631`, `1642`, `1649`, `1664`, `1671`, `1678`, `1685`, `1692`, `1707`, `1714` and `1763`. The good ones, to copy, are at `1537`, `1545`, `1553`, `1563` and `1593`, which say `got "…"`.

**Now.**
- `--workers 0` gives `--workers needs a positive number`.
- `--max-compute 5x` gives `--max-compute needs a length of time: 500ms, 2s or 1m`.
- `--trust-proxy 1.2.3.4 --trust-proxy 1.2.3.5` gives `--trust-proxy needs addresses or networks, as …`, though both values are good: the option was just given twice.

**Proposed.**
- `--workers is a positive number, got "0"`
- `--max-compute is a length of time such as 500ms, 2s or 1m, got "5x"`
- `--trust-proxy is given twice: give it once, with the addresses joined by commas: --trust-proxy 1.2.3.4,1.2.3.5`

### Q-1684 (medium, silent): `redirect("")` answers 303 with an empty Location

**Source.** `src/builtins.rs:2931-2952` checks the status, control characters, `javascript:` and `data:`, but not an empty URL.

**Now.** `route GET /r = redirect("")` answers `303 See Other` with an empty `location:` header, with no log line, and `check` passes it.

**Proposed.** An error, like the `javascript:` one: ``` `redirect` is given an empty URL: give a path such as "/"```

### Q-1685 (low, loud): the limit errors do not give the limit as it was set

**Source.** `src/httpd.rs:169`, `305`, `3052` and `3059`; `src/h2srv.rs:1056`; `src/h3srv.rs:642`.

**Now.** With `--max-compute 300ms --max-memory 1MB --max-body 1KB`:
- `this request computed for longer than --max-compute allows`
- `… bigger than --max-memory allows (1048576 bytes)`
- `POST /form HTTP/1.1 -> 413 (request body too large)`

**Proposed.**
- `… longer than --max-compute allows (300ms)`
- `… bigger than --max-memory allows (1MB)`
- `POST /form -> 413 (a body of 5000 bytes, over --max-body, 1KB)`

### Q-1686 (low, loud): the same 500 reads three ways, and the log lines are shaped differently

**Source.**
- `src/server.rs:4920` answers `internal error` as text.
- `src/server.rs:4876` and `5136` answer it as JSON.
- `src/server.rs:3037` and `3093` log server fn errors with no rid.
- `src/server.rs:1966` names the route twice.

**Now.**
- A thrown error answers the text `internal error`, and a returned one answers JSON.
- ``quillo: error in server fn `save`: t3.qwe:8: division by zero`` has no rid.
- ``quillo: warning: POST /form (rid …): 400: POST /form (r.qwe:14): …`` names the route twice.

**Proposed.** One shape for every log line:
- ``quillo: error: POST /_quillo/rpc/save (rid …): server fn `save`: t3.qwe:8: division by zero``
- ``quillo: warning: POST /form (rid …): 400 (r.qwe:14): `json.name` is an int, not a str``

### Q-1687 (low, silent): any `QUILLO_SECRET` is accepted, even one character

**Source.** `src/session.rs:69-76` refuses only an empty value. Read from code.

**Now.** `LIMER_ADMIN_SECRET=x` gives ``LIMER_ADMIN_SECRET is 1 bytes; a signing secret should be at least 32 random bytes (`openssl rand -hex 32` makes one)``. `QUILLO_SECRET`, which signs every session, gets no such check.

**Proposed.** The same warning for `QUILLO_SECRET`.

## Browser and client compiler

### Q-1688 (high, loud): in production, a failed server fn call says only `internal error`

**Source.**
- `runtime.js:6366` builds a good text, ``server fn `boom` failed (500): internal error in `boom` ``, but as an error the program did not write.
- `errShown` (`runtime.js:7502`), `repr` (`843`) and `1610` show any such error as `internal error` unless `ERRORS_SHOWN` is set.
- The answer's `x-request-id` header is not read.

**Now.** Clicking a button whose handler calls a failing `boom` in headless Chrome:
```
[console.error] quillo: an error no statement took, shown in <Panel> as nothing: internal error (give a value for it with `??`, …)
```
When the handler keeps the value instead, the page shows `err("internal error")`, and the console says nothing. Meanwhile the server answered `500 {"error":"internal error in `boom`"}` with `x-request-id: 0121c42c05f2318b`, and logged the real error. Under `--watch` the same click is reported well.

**Guess.** Which call failed (a handler may make several), whether it was the network, a 403, 413 or 429, or the function, and which line of the server log is this one.

**Proposed.** Keep what the browser knows itself, and hide only the server's message:
- ``server fn `boom` failed (500, request 0121c42c05f2318b): its error is in the server's log``
- ``server fn `boom` could not be reached: Failed to fetch``

### Q-1689 (high, silent): a prop's type is not checked when an existing child gets a new value in the browser

**Source.** `src/client.rs:5468` and `5548` emit `W.argty(…)` only when a component is made. `argty` (`runtime.js:1296`) also calls a prop an "argument".

**Now.** `component Child(n: int, …)` shows `{n + 1}`. When its parent's state changes to the string `"5"`, the child shows `51`, and no error is raised anywhere. When the child is first made with the same value, it is refused (``argument `n` of `Child` must be int, got str "5"``), and the server refuses it too.

**Proposed.** Check typed props on every update, as on creation: ``prop `n` of <Child> must be int, got str "5" (given by <Panel>, main.qwe:22)``.

### Q-1690 (medium, loud): a browser compile error in a helper names the helper, not what brought it to the browser

**Source.** `err`, `src/client.rs:4311-4318`, adds only `self.what`, the definition being compiled. `src/client.rs:4620-4623` keeps no record of the caller.

**Now.** ``a1.qwe:2: `helper` (compiled for the browser): `read_file` is not available in the browser; call it from a `server fn` ``. With the helper in lib.qwe, nothing mentions main.qwe or `<Counter>`.

**Guess.** Why a plain `fn` is compiled for the browser at all, and which of the dozens of places that call it did that.

**Proposed.** ``a1.qwe:2: `read_file` is not available in the browser, where `helper` runs for <Counter> (called at a1.qwe:9): make `helper` a `server fn`, or call it from one``. For longer chains, add one line per step.

### Q-1691 (medium, loud): "is read from the server's environment, files, database, …" never says which source

**Source.** `src/client.rs:4710-4716`. `collect_private` (`src/client.rs:3850-3960`) keeps only a set of names, with no reason and no line. `PRIVATE_SOURCES` (`src/client.rs:3843`) includes `uuid` and `http`, which the message's list does not name.

**Now.** `let build_id = uuid()`, read in a handler, gives ``` `build_id` is read from the server's environment, files, database, a service, a plugin, its command line or input, a site or `crypto`, and would be sent to every browser; pass what the page needs as a prop or read it with a `server fn` ```.
- An `env(...)` value read through a fn is pointed at the fn's line, not the line where it was made.
- A map holding a function that reads a file gets the same text, though "pass it as a prop" cannot help there.

**Proposed.** Record the source and its line:
- ``` `build_id` is made by `uuid()` on the server (p1.qwe:1), and would be sent to every browser: …```
- ``` `rules.check` reads a file (`read_file`, lib.qwe:5), which the browser cannot do: make it a `server fn` ```

### Q-1692 (medium, loud): the browser compiler words the same mistake differently from the checker

**Source.** `src/client.rs:4537`, `4562`, `4575`, `4705-4708`, `6623` and `7266-7272` (`finish_call`). These are seen in `quillo build`, which does not run the checker, under `--no-check`, and in every helper case of Q-1622.

**Now.**

| Mistake | `check` says | `build` says |
|---|---|---|
| `request` read in a helper | ``` `request` only exists in routes and `server fn`s; pass what you need as an argument``` | ``` `request` is only available on the server; pass what you need as a prop```, though a helper has no props |
| a helper that calls `http.get` | ``… calls `http`, which in <C> runs in the browser …`` | ``` `ask_server` waits on the server …```, though it waits on the network, in the browser |
| `reply` in a helper | | ``` `reply` only works on the server```, with no fix |
| a helper that changes a server variable | | ``write `state hits = …` at the top``, though `state` cannot go in a helper |

**Proposed.** Share one wording with the checker. For example: ``` `reply` answers a request, and `go` runs in the browser for <C>: make `go` a `server fn`, or return a value and let <C> show it```.

### Q-1693 (medium, loud): in production, a browser runtime error names no component, handler or line

**Source.** `report`, `runtime.js:10717-10723`, adds `placed(e)` only in DEV. The runtime does know the component (`errShown`, `runtime.js:7499-7501`; `TOOLS.owner()`) and the event being handled (`fire`, `9121`). Q-173 fixed this for `--watch` only.

**Now.** `quillo: unwrap of an error: bad input`, `quillo: cannot add null and int`, and `quillo: cannot call null: it is not a function`, each alone, in a console whose code is one minified file.

**Proposed.** ``quillo: in <Panel>, onclick on <button id="b6">: cannot add null and int (run with --watch for the .qwe line)``. Saying which component and event does not reveal anything of the server.

### Q-1694 (medium, loud): under `--watch`, the browser's call chain repeats a function, never names the component, and says a failed call twice

**Source.** `placed`, `runtime.js:10697-10713`: a compiled fn has two stack frames (its body and the `Object.helper` wrapper), and the outermost frame is used only as a "called at" place. `runtime.js:6356` and `7508` each report a failed call.

**Now.**
```
quillo: main.qwe:11: cannot add null and int
      in helper, called at main.qwe:11
      in helper, called at main.qwe:24
```
After a failed server fn call:
```
quillo: server fn `boom` failed: main.qwe:3: unwrap of an error: db is down
quillo: an error no statement took, shown in <Panel> as nothing: server fn `boom` failed (500): main.qwe:3: …
```
The server prints each function once.

**Proposed.**
```
quillo: main.qwe:11: cannot add null and int
  in helper, called at main.qwe:24
  in <Panel>, onclick
```
and one message for the failed call: ``main.qwe:21: state `n` of <Panel> holds an error, shown as nothing: server fn `boom` failed (500): main.qwe:3: unwrap of an error: db is down; give a value for it with `??` ``.

### Q-1695 (low, loud): `--no-build` gives one reason for five different causes

**Source.** `src/client_cache.rs:414-420`, and `424-488`, whose "missing cached runtime file" and the like name no file.

**Now.** ``.quillo/client is not up to date (source or build version mismatch) under --no-build; run `quillo build` again``. The same text covers the manifest version, the Quillo version, the runtime's hash, `base` and the source's hash.

**Proposed.** One reason per cause:
- `.quillo/client was built by quillo 0.8.22, and this is 0.8.23`
- `.quillo/client was built from other source (main.qwe changed since)`
- `.quillo/client is missing r/d624dda5281f3b3c.js`

### Q-1696 (low, loud): a refused channel join gives no reason

**Source.** `runtime.js:5840` (``quillo: the server did not let this page join channel <name>``). The server sends only `["j", ch, false]` (`src/wt.rs:753` and `3291`). Read from code.

**Proposed.** Send the reason with the refusal:
- ``channel `room:5` refused this page: its `join` returned false``
- ``… its `join` failed (see the server's log)``
- ``… no `channel room` is declared``

---

## Seen again

- **Q-008, the "newer Quillo" note, on typos.** `may_be_newer_syntax` (`src/error.rs:233-268`) adds the note to any ``expected …, found `word` ``. It is still added for:
  - an unclosed `(` before `let` (``expected `)` after arguments, found `let` ``)
  - `{name str}` (``expected `:` and a type after `name`, found `str` ``)
  - `with dbx`

  The function's own comment says an unclosed bracket should not get the note. Suggestion: no note when the word found is a statement keyword or a builtin type name, or is within two edits of what was expected, and ``(did you mean `db`?)`` for an effect.
- **Q-101, the wrong file or line for a browser compile error, on two more paths.**
  - `global_made` (`src/client.rs:4757-4790`) gives a top-level value `file: None`. So a value defined at lib.qwe:5 is reported as ``r7/main.qwe:5: `rules` …``, and main.qwe:5 is `state count = start`.
  - `self.line = def.line.max(line)` (`src/client.rs:4630`) reports a `with db` helper defined at lib.qwe:1 as `r6/lib.qwe:7`, in a 3-line file.
- **Q-1390, an error value read as a row.**
  - `let u = db.one("select * from userz …")`, then `u.email`, logs ``error has no field `email` ``. "no such table: userz" is lost, and `check` passes it.
  - The same happens with `let a = db.connect(bad)`, then `a.query(…)`.
  - Q-1390's warning covers a field read straight off the call, but not off a value held in a `let`.

  Suggestion: ``` `u` is an error, not a row, so it has no field `email`: db: no such table: userz (made at r1.qwe:12; take it with `?` or `??`)```

## Not followed up

While running `quillo build` on a program whose top level has `let conn = db.open("sqlite::memory:")`, a file named `sqlite::memory:` appeared in the folder. This was not looked into. Two questions are open: whether `build` runs top-level code, and whether `sqlite::memory:` is meant to be an in-memory database. This may belong in a report of its own.

## Order of work

1. **The type printer** (Q-1601, Q-1602, Q-1604, Q-1606, Q-1607). Keep the written type and print that. This clears the most confusing messages in `check`, and Q-1600, Q-1603 and Q-1605 build on it.
2. **Where an error value was made** (Q-1634, Q-1688, Q-1673, Q-1693). Use the tail the builtins already have everywhere. These are the messages developers meet most in production.
3. **`check` follows browser code** (Q-1622, Q-1689, Q-1690, Q-1692, and Q-101 seen again). This removes the "checks clean, fails at start" case.
4. **Brackets and the result type in the parser** (Q-1608, Q-1612 to Q-1615): high, and each is local to the parser.
5. **One helper for OS and library errors** (Q-1645 to Q-1647, Q-1654, Q-1658, Q-1660, Q-1661, Q-1675).
6. The rest, area by area. Each message change needs a test of its exact text. Per the project's rules, no existing test's expected text should change without the reason being named in the commit.
