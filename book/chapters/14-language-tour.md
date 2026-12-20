# Language tour

## Values

| Kind | Written |
|---|---|
| Null and booleans | `null`, `true`, `false` |
| Numbers | `42`, `3.14`, `1e-9`, `6.02e23` |
| Decimals | `12.50m`, `5m`: exact, for money (see [Decimals](#decimals)) |
| Strings | `"strings"` or `'strings'`: plain text, so JSON is easy to write: `'{"a": 1}'`. Escapes: `\n \t \r \0 \\ \" \' \` \$ \{ \}`, and `\u00e9` or `\u{1F600}` for any character |
| Template strings | `` `Hello, ${name}` ``: the only strings that interpolate; they can span lines |
| Lists | `[1, 2, 3]` |
| Maps | `{ name: "Ada", "content-type": "text/plain" }`; `{ id }` is short for `{ id: id }` |
| Others | functions, HTML and error values |

| Expression | Gives |
|---|---|
| `xs[0]` | the first item; `first(xs)` says the same in words |
| `xs[-1]` | the last item (`last(xs)`): negative indexes count from the end |
| `xs[99]`, a missing map key, a field of `null` | `null` |
| `"héllo"[1]` | `"é"`: strings index by character |
| `"abc".foo`, `5.foo`, `xs[1.5]` | runtime errors: only maps have fields, and lists index by int |

A name right before a template calls it with the text: `` shout`hi ${name}` `` is
`` shout(`hi ${name}`) ``. The builtins `css` and `sql` return the text as it is, and
tell editors to highlight it as CSS or SQL; `` css`...` `` escapes its values and makes
trusted CSS (see [HTML literals](#html-literals)).

Operators are as in JavaScript, with these meanings:

| Operator | Means |
|---|---|
| `+` | numbers add; a string with anything is text (`"n=" + 1` is `"n=1"`, `"a" + null` is `"anull"`); two lists join; two maps merge, the right one's values winning; `true + 1` and `null + 1` are errors |
| `- * %` | as in JavaScript on numbers; nothing else is converted (`"5" * 2` is an error) |
| `/` | exact division: `7 / 2` is `3.5`, and a whole result stays an integer (`6 / 2` is `3`); `floor(7 / 2)` is integer division, done in ints past 2^53 too: `floor`, `ceil`, `round`, `math.floor`, `math.ceil` and `math.trunc` of an int divided by an int, written in the call (`floor(a / b)`, `a / b \| floor`, `(a / b).floor()`, `math.floor(a / b)`, a builtin held in a variable), give the exact int, as Python's `a // b` does (here `//` starts a comment, so `pages // 2` is `pages`, and `quillo check` says so); a quotient kept in a variable first (`let q = a / b`) is a float, and its digits past 2^53 are gone; `math` has no `round` (write `round(a / b)`), on both sides |
| `== !=` | deep equality, like comparing JSON: `1 == 1.0` and `0.1m == 0.1`, but `1 == "1"` is false (nothing is converted); an int and a float compare exactly, as in Python (`9007199254740993 == 9007199254740992.0` is false), in compiled code and in the browser too; functions are equal only to themselves |
| `< <= > >=` | comparison of two numbers (ints, floats and decimals mix, exactly; not a decimal and a float), or two strings by code point; a string and a number, booleans, or NaN is an error |
| `!`, `&&`, `\|\|` | not, and, or; `a && b` and `a \|\| b` give back one of their operands, so `{loading && <Spinner/>}` works |
| `??` | the right side when the left is `null` or an error value |
| `cond ? a : b` | `a` if `cond` is truthy, else `b` |
| `a..b` | the ints from `a` up to, not including, `b` (both ints; at most ten million) |

| Falsy | Truthy |
|---|---|
| `null`, `false` and error values | everything else, `0` and `""` included |

Because `""` is truthy, `name || "anonymous"` keeps an empty name: write
`filled(name) ?? "anonymous"` *(since 0.7)* to replace a blank or a missing name, or
`name ?? "anonymous"` to replace only null (`quillo check` points these out).

Ints are 64-bit: `+`, `-`, `*` and unary `-` past their range are a runtime error
(`integer overflow`), never a wrap. The smallest, `-9223372036854775808`, can be written,
in a pattern too; `-` comes after a call, so a method on it takes brackets,
`(-9223372036854775808).str()`, as `quillo check` says. An int divided by int 0, or `%` 0, is an error;
a float divided by zero is `inf` or `NaN`, written so, and ordering either is an error.
There is no `**`, no bitwise `& | ^ << >>`, no `++`, no `*=` or `/=` (only `=`, `+=`,
`-=`), no `?.`, no `===`, no `in`; `pow(a, b)` and `math.*` do the arithmetic, and
[`bit.*`](#numbers-and-data) the bits (`|` is the pipe; `a | b` with two numbers is said as one,
by `quillo check` where it knows them and at the run where it does not *(since 0.9.4,
FEEDBACK128: a page object's fields, WebGL's `gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT`, said
only "cannot call int 256")*: ``` `|` passes a value into a function, `x | f`, and `gl.DEPTH` is
int 256: for bits, `bit.or(a, b)`; for or, `||` ```).
Comparisons do not chain: `1 < x < 3` is a syntax error.

From loosest to tightest: `? :`, `??`, `|` (a pipe), `||`, `&&`, comparisons, `..`,
`+ -`, `* / %`, unary `-` and `!`, then calls, `.field`, `[index]` and `?`. So a pipe
binds looser than everything but `??` and `? :`: `xs | find(f) != null` is `xs |
(find(f) != null)`, and `(xs | find(f)) != null` is what was meant; `xs | len ?? 0` is
`(xs | len) ?? 0`. `??` and pipes group to the left.

## Coming from JavaScript

Most expressions read as they would in JavaScript. The differences:

- `let` declares a variable (there is no `const` or `var`); values are immutable, so
  `push`, `set` and `+` return new lists and maps, and `m.name = v` is a runtime error
  outside a component (there it sets an element's property; see [JavaScript
  libraries](#javascript-libraries)). Spread works in literals as in JavaScript:
  `{ ...m, name: v }`, `[...xs, 3]`; `...null` spreads nothing.
- Named functions are `fn name(params) = expr` or `fn name(params) { ... }`; anonymous
  ones are arrows, which may declare a return type too (`(x: int): int => x * 2`).
  Blocks give back their last expression, so `return` is only for leaving early (at the
  top level of a `use`d file it leaves that file). Of two elements side by side, the
  first goes nowhere and `quillo check` warns: wrap them in one element. A call
  gives every parameter without a default, and no more: `f(1, 2)` for a one-parameter
  `f` is an error, as is a missing one, and so is a builtin given more than it takes
  (`split(s, ",", 2)`). A default is worked out at each call, in order,
  and may use the parameters before it (`fn page(n, size = n * 10)`).
- `==` compares values deeply (`[1, 2] == [1, 2]`); there is no `===`.
- The browser's objects and classes are written as in JavaScript, in a component's
  handlers: `localStorage.setItem(k, v)`, `document.title = t`, `URL.new(href)` for
  `new URL(href)` *(since 0.9.4)*. The window's own functions take `window.`
  (`window.alert("hi")`), and `Math`, `JSON` and `Date` are Quillo's `math`, `json` and
  `date`. `quillo check` knows what each has: a misspelt member is said with a near
  name (`document.querySelecter`), and one that a browser lacks is warned of where it is
  used with no test. See [JavaScript libraries](#javascript-libraries).
- A map keeps its keys in the order they were set, where a JavaScript object lists keys
  like `"1"` first: `keys({ b: 1, "1": 2 })` is `["b", "1"]`, in the browser too.
- There are no semicolons to forget (`;` does separate statements on one line): a line
  break ends a statement unless the next line continues it (`|`, `.method`, `&&`,
  `||`, `??`, `?`, `:`, `else`, `*`, `%`, `==`, `!=`, or `- b` and `+ b` with a
  space), or the line before ends with something that needs more (`+`, `=`, `,`), or
  the break is inside `(...)` or `[...]` (not `{...}`). A line starting `-b` is a new
  statement; `quillo check` warns when one does nothing. A `/* */` comment over several
  lines ends a statement as a line break does.
- Names may use any letter (`let café = 1`). Reserved, so not a name anywhere: `let fn
  view route use return if else match for in as reply component while true false null`
  (and the old `then and or not nil`, refused with a hint). `with type state service
  mount server style` and the type names (`int`, `str`, ...) are words only where they
  mean something, so `let state = 1` and `let int = 5` are allowed (see [Files of a
  program](#files-of-a-program) for what hiding a builtin costs).
- Numbers are written `42`, `1_000_000`, `3.14`, `2.5e-3`, `6E+23`, `0xFF`,
  `0xFFFF_0000`: no octal or binary, no `.5`. A `_` goes between two digits (`1__000` and
  `1_` are errors), a number does not start with `0` before more digits (`08` and `010`
  are errors: write `8`, `10`), nor end with `.` (`1.`: write `1` or `1.0`), and there is
  no `--` (`--n` is an error: `n -= 1`, or `-(-n)`). An int past 64 bits is a parse error
  (`0x8000000000000000` too: a hex literal is an int, and does not wrap to a negative
  one); a float past `f64` is `inf`.
- Only `null`, `false` and error values are falsy: `0` and `""` are truthy. Code
  written by JavaScript habit then runs without failing but means something else:
  `name || "anonymous"` keeps an empty name, and `count && <Badge/>` shows the badge
  for 0. Where a value is known to be a string or a number, the checker warns about
  `||`, `&&`, `!`, `if` and `? :` on it and suggests the explicit form
  (`name != "" ? name : "anonymous"`, `count != 0 && <Badge/>`). It warns too where only
  the fallback says so, as with what comes from a request or a row: `request.query.name
  || "anonymous"`, `row.n || 10`. `filled(x) ?? "anonymous"` replaces `null` and `""`;
  `x || ""`, `x || 0` and `x || []` are left alone, as they mean the same in both
  languages.
- `match`, `|`, patterns, `route`, `reply`, `state` and `with` effects have no
  JavaScript equivalent.
- There is no `break` or `continue` (each is an ordinary name, and an error that says
  this where nothing defines it): `return` leaves the function, from a loop too, and
  from a `for … =>` that makes a list; to skip items, `filter` first. `return` is
  also an expression, like `reply`: `let m = find(xs) ?? return null`, `"a" => return 1`.
- `quillo check` warns of three mistakes `return` makes easy (FEEDBACK52.md, Q-678 to
  Q-680). The first is a `return` in a value that is kept, given to a `let`, an argument
  or an operator. In a block or a `for` body it is always said: `let ys = for x in xs {
  return x }` leaves in the first round and makes no list. In an `if` or a `match` it is
  said when every way leaves: in `let x = if c {
  return 1 } else { return 2 }`, `x` is never given a value (to give it, write `1`; to
  leave, write the `if` as a statement). A guard is not said: `let r = if b == 0 { return
  0 } else { a / b }`, nor an `if` or `match` in one of its ways whose every way leaves
  (`else { if a > 0 { return 1 } else { return -1 } }`): only the outermost decides. The
  second is code after a `return`, a `reply`, or an `if` or
  `match` whose every way leaves: it never runs. The third is a function that returns a
  value on one path and gives null at its end (see [Variables, functions,
  views](#variables-functions-views)).
- A `return` at the end of a line takes no value from the next one: it gives null, as a
  line break ends the statement, and the line after it never runs. `quillo check` says
  so: `` this never runs: a `return` at the end of a line gives null, so the one on line 2
  leaves `f` before this ``. Write the value on the line of the `return`.
- Arguments are worked out eagerly, left to right, before the call; only `&&`, `||`,
  `??`, `? :`, `if` and `match` skip what they do not need. A lambda sees the variables
  around it as they are now, not as they were when it was made, and may assign them
  (`count += 1` inside a handler changes the outer `count`). An assignment may be an
  arrow's whole body, as in JavaScript: `() => count += 1` is `() => { count += 1 }`, and
  gives null. A handler is a function, so `@click={count += 1}` is an error that says so. A block that declares a
  name makes a scope: `let x` inside `{ }` hides the outer `x` until the block ends.
  `fn` inside a function is a local closure. The `fn`s of one body may call each other
  whatever their order (*since 0.9.5*); the body's own lines use one only below it. There is no tail-call optimisation: 10,000
  calls deep is the limit, in a tail position or not.
- There are no classes, interfaces, enums (a `"a" | "b"` type, checked when the program
  runs, is the nearest), generics (beyond `list<T>` and map shapes), decorators (tests use
  `test fn`, tools `fn mcp`, routes `server fn`) or
  exceptions. A file sees its own names and what it takes with `use`, without a prefix:
  `import lib/auth use login`, then `login()`, not `auth.login()` (see [Files of a
  program](#files-of-a-program)). `mount` and `service` are the boundaries.
- Regular expressions are strings given to `re.*` (`re.find_all(text, "@(\\w+)")`), not
  `/.../` literals, and take only the syntax both sides read alike (see the standard
  library).

The built-in functions are free functions taking the list, map or string first (so
`xs | map(f)` reads left to right), and some differ from JavaScript's methods:

| JavaScript | Quillo |
|---|---|
| `xs.map(f)`, `xs.filter(f)`, `xs.find(f)` | `map(xs, f)`, `filter(xs, f)`, `find(xs, f)` (`null` when nothing matches) |
| `xs.reduce(f, init)` | `reduce(xs, init, f)`: the start value comes before the function |
| `Math.max(a, b)` | `max([a, b])`: `max`, `min` and `sum` take one list; `max([])` is `null` |
| `s.replaceAll(a, b)` | `replace(s, a, b)` replaces every occurrence |
| `s.indexOf(x)` | `index_of(s, x)`: `null`, not `-1`, when it is not there |
| `parseInt(s)` | `int(s)`: an error value, not `NaN`, for text that is not a number |
| `s.length` | `len(s)` counts characters: `len("é")` and `len("😀")` are 1 |
| `xs.sort((a, b) => a.n - b.n)` | `sort_by(xs, (x) => x.n)`; `sort(xs)` sorts numbers as numbers |
| `x.toFixed(2)` | `round(x, 2)` gives a number |
| `s.match(/re/g)`, `s.replace(/re/g, ...)` | `re.find_all(s, "re")`, `re.replace(s, "re", ...)`; `re.test`, `re.find`, `re.split` |
| `encodeURIComponent(s)` | `url_encode(s)`, which also encodes `!'()*`; `url_encode(map)` gives a query string |
- Text in HTML follows JSX, but `class` (not `className`), and a handler is `@click={...}`
  or `onclick={...}`, which on an element mean the same.

## Variables, functions, views

```quillo
let todos = []
todos = todos | push("x")        // reassign with =, += or -=

fn add(a: int, b: int = 10) -> int = a + b
fn area(w, h) {                   // block body: the last expression is the result
    let a = w * h
    a
}
let double = (x) => x * 2          // arrow functions, as in JavaScript
let triple = x => x * 3
let point = (x: int, y: int = 0) => { x, y }      // `{ x, y }` here is a map,
let same = (x) => { x }                           // but `{ x }` alone is a block

view Card(title: str, children) = <section.card><h2>{title}</h2>{children}</section>
```

A lambda shares the variables around it (`let inc = () => { n = n + 1 }` changes `n`), and a
lambda kept in a variable is freed with them: when its block, call, loop step, view or route
ends, or once whatever it was given to lets it go. Kept, as in 0.8.2, are a scope whose
lambdas form a ring of more than 8 functions, scopes or lists, a list past 128 items holding
one, a list of lambdas also given out, a loop step's lambda that something outside holds, and
a failing call's default-parameter lambda (FEEDBACK65.md, Q-941).

Type annotations are checked when the function is called and when it returns, and
`quillo check` checks them before the program runs: `int float dec num str date bool list map
html fn response any` (`num` is `int | float`, not `dec`). Unions are written `int | str`; add `?` or `| null` to also allow null
(`str?`, `int | null`). `list<int>` says what a list holds, and `{ title: str, tags:
list<str>, note: str? }` a map's fields; `quillo check` holds the program to them (a
call with a map missing `title`, a list of strings for `list<int>`). At run time a plain
`quillo run` takes them as `list` and `map`; under `--watch`, `quillo test` and the
debugger each item and field is checked too, as a record's fields are *(since 0.8.24)*.
A whole number given where a `float` is asked for is made that float: an argument, a
component's or a view's prop, a parameter's default and a function's result, on the server
and in the browser, and `quillo check` takes it. `fn half(x: float)` takes `half(3)` and a
`3` that `js(...)` gave, and works with `3.0`; `float?`, `float | str` and a name for a float
(`type Ratio = float`) ask for one too. An `int | float` or `num` parameter keeps the int,
an `int` parameter still refuses `3.0`, and a number past 2^53 is rounded as `float(n)`
rounds it. Only the value itself: a list's items and a map's fields are not gone through at
a call (`list<float>` given `[1, 2]` is said by `quillo check`), where a value made into a
type (`Reading({ at: 1 })`, a request's) has them made floats *(since 0.9.4: a call refused
the int, "argument `x` of `half` must be float, got int 3", and `quillo check` refused
`Reading({ at: 1 })` and a field's default `at: float = 0`, which the run made;
FEEDBACK128.md, Q-2091)*.
A capitalised name in an annotation is a record's (below); one that no `type` declares
is an error in `quillo check`, with the nearest declared name *(since 0.8.24)*.
A function with a capital first letter (`fn Card()`) is taken for a view. A list's item
type goes in `<>` in a map's or a record's fields too: `quillo check` says so for
`tags: list[str]?`, with the fix `` `tags: list<str>?` `` (FEEDBACK56.md, Q-861).

A function that returns a value on one path and reaches its end on another gives null
there, and `quillo check` warns (FEEDBACK52.md, Q-679):

```quillo
fn sign(n) {
    if n > 0 {
        return 1
    }
}
```

`` `sign` returns a value on line 3 but gives null when it reaches its end: end it with a
value too, or `null` if null is meant ``. A last `for` whose rounds give nothing (`for x in
xs { let y = x * 2 }`) gives a list of nulls there, and is said too. So is a last `if` with
no `else` whose way is a value, with a `return` or not (`if n > 10 { "big" }`). An `else {
null }`, or `null` as the last line, says null is meant. Not said: a function with a
return type (`quillo check` holds it to that type), a view, a component, an arrow, a
function handed to other code (a middleware, a callback), a helper whose `return`s give
markup (null shows nothing), and a last `for` whose rounds end in a call (`for x in xs {
print(x) }`: a call may give a value).

`///` lines right above a function, a `server fn` or a component are its description: the
editor shows them on hover, and the program keeps them, so `quillo docs` writes them as the
function's `description` ([The program's API](#the-programs-api-openapi)). A `//` line is a
comment only, `////` is not a description, a `//` line among `///` lines is skipped, and a
blank line ends one (FEEDBACK56.md, Q-854).

```quillo
/// Adds a note and gives back all notes.
server fn add_note(text: str) -> list with db {
    db.exec("insert into notes (text) values (?)", text)
    db.query("select text from notes")
}
```

```
fn titles(posts: list<{ id: int, title: str }>) = posts | map((p) => p.title)
```

## Records

`type` names a shape, so it can be used by name, checked when the program runs, and
made from what a client sends:

```quillo
type Address = { city: str, zip: str? }
type User = {
    name: str,
    email: str,
    role: "admin" | "member" = "member",    // one of these strings; a default
    address: Address?,
    tags: list<str> = [],
}
type Id = int | str                         // another name for a type

let ada = User({ name: "Ada", email: "ada@example.com" })
// { name: "Ada", email: "ada@example.com", role: "member", tags: [] }

fn greet(u: User) -> str = `Hi ${u.name}`

route POST /users { json: User } = save(json)    // the body, made a User; else no match
route POST /users = respond(422, "not a user")

match v {
    User as u => u.role
    _ => "not a user"
}
```

- A record is a map: JSON, the browser and every map function see it as one. What its
  name adds is checking.
- `User(fields)` makes one: each field is checked, records in it are made the same way
  (and lists of them, item by item), missing fields get their defaults (made afresh
  for each record), and fields the record does not have are left out, so what a client
  sends cannot add any (`is_staff: true` in a body does not get through). It gives an
  error value saying what is wrong, as `int("x")` does: `User({ name: "Ada" })` is
  `err("User: `email` is missing")`, and a deeper mistake names its place
  (`` `address.city` is missing ``, `` `tags[1]` must be str, got int 2 ``). So
  `User(request.json)?` passes it on, and `?? reply 400` answers it.
- In an annotation, a record is checked field by field when the function is called or
  returns: `greet({ name: "Ada" })` fails with `` argument `u` of `greet` must be User,
  got map { name: "Ada" } (`email` is missing) ``. A field with a default must be
  there too; `User(...)` is what puts it in. A `server fn`'s arguments from the browser
  (or another service) are made as `User(v)` makes them: checked the same way, with
  defaults put in and fields the record does not have left out, so a page cannot add
  `is_admin` to the profile it saves.
- What a `server fn` (or a tool, `fn mcp`) declared `-> User` answers is a `User` and no
  more *(since 0.8.28)*: fields the record does not have are left out, so
  `server fn me() -> Public = db.one("select * from users where id = ?", id)` sends
  `Public`'s fields and not `password_hash`. The same in `list<User>`, `User?`, a union,
  a record's field and a map shape's field (`-> { user: Public, n: int }`; the shape's own
  other keys stay). So is a component's prop declared a record (`component Card(u: Public)`),
  since the page's HTML holds its props. Only fields are dropped: no default is put in
  and no number changed, and an answer that is not the type is refused as before. The
  function gives the same narrowed value to code that calls it in the program, so the
  page and the browser's call agree. A function that is not a `server fn` or a tool
  returns its value whole, as before, and so does a door with no return type, `-> map`
  or `-> list`.
- A field the record does not have, read on a value `User(...)` makes or a function
  declared `-> User` returns, is an error in `quillo check` *(since 0.8.12; it read null)*,
  as it is on a parameter typed `User`; so is one read on any map whose fields are known
  (the program's own function that gives a map or `err(...)`), except `.len`, `.keys`,
  `.values`, `.error` and `.message`.
- In a pattern, a record matches what `User(v)` would make, and binds that: in a route,
  `{ json: User }` takes the body as a User, and `{ form: Signup }` a form, its text
  converted to the numbers and booleans the record asks for, as query values are. A
  field limited to a set of strings takes the form's or the query's text as it is *(since
  0.8.6: it refused every value from a form or a query)*: with
  `type Service = "oil_change" | "tire_rotation"`, `? { service: Service }` and a
  record's `service: Service` take `tire_rotation` from a `<select>`, and refuse
  anything else with `` `form.service` is text, not a Service ``, the value sent left
  out. A set written out in the pattern, `{ form: { service: "oil_change" | "tire_rotation" } }`,
  checks the field and binds no name, as a literal in a pattern does. `quillo check`
  says so where `service` is used: name the set as a type to have the name, or read
  `request.form.service`.
- `quillo check` holds code to the fields: `u.nmae` (did you mean `name`?), a field
  `User` does not have in `User({ ... })`, a missing field or one of the wrong type,
  and a default that is not of its field's type.
- A type is named like `User` or `OrderLine` (a capital letter first, and small ones),
  which keeps it apart from constants such as `MAX` or `DAY`; `type ID = int` is
  refused. A record may name itself (`type Node = { value: int, kids: list<Node> = [] }`).
  A type that names itself with nothing between is an error, as a value of it could be
  anything (`` type Ab names itself with nothing between: put a record, a list or a map
  shape in the way (`type Ab = list<Ab> | int`) `` for `type Ab = Ab | int`) *(since 0.8.9)*.
  `type`, like `service` and `mount`, is written at the top level. A field that is
  there but `null` counts as missing: its default fills it, or it is reported.
- **How deep a record is checked.** A value from a request (a `server fn`'s arguments, a
  route pattern's `json`, `form` and query records) is checked to its end, up to 512 levels,
  each type named on the way counting as one, and refused past them (`... is nested more
  than 512 deep`, a 400 for a `server fn`). A union of records (`type Tt = Aa | Bb`) is
  tried once for each value, so a deep valid one is made in time in proportion to its size.
  What the program builds itself (`Node(v)`, an annotation, a `match`) is checked 64 levels
  deep, as before *(since 0.8.9: a request's value was checked 64 levels deep too, and what
  was below went unchecked)*.
- **A record in a request is made, however it is reached.** A `server fn`'s parameter of a
  map shape that holds one (`fn f(x: { owner: Account })`), a list of such shapes, or a record
  behind any number of types naming types, gets the record as `f(a: Account)` would: fields
  it does not have left out, defaults put in. A whole number where a float goes, however the
  float is reached (`x: { p: float }` given `{"p": 1}`), comes as a float, and a `dec` or
  `money` in a shape, a list or behind a type's name takes what the parameter of its type
  takes (`"1.50"`, `1.5`, `3` for a `dec`); an int stays an int where the union names `int`,
  itself or through types naming it (`int | float`, `Num | int` with `type Num = float`,
  `float | Cnt` with `type Cnt = int`). MCP tools and calls to services take
  their arguments the same way
  *(since 0.8.9: a record inside a map shape, or behind eight or more types naming types, was
  checked but not made, so `is_admin` reached the function and a default was refused)*.
- `date` is text that is a calendar date (`YYYY-MM-DD`, a real day): `type Leave = {
  start: date, end: date }` refuses `"2026-02-30"` and a date-time, in a record, an
  annotation (`fn next(d: date)`), a pattern (`match x { date => ... }`, a query's `?
  { from: date }`) and a `server fn`'s arguments from a page, so the `date` module's
  functions, which fail on anything else, are safe on what got through. It is a `str` to
  `quillo check` and to JSON (OpenAPI's `format: date`); as a variable's name, `date`
  still hides the module.
- Strings in a type (`"admin" | "member"`) are checked when the program runs, and
  `quillo check` refuses one written out that the set does not have, as an argument or a
  result. *(since 0.9.6)* Of a parameter, a record's field or a function's result whose type
  is such a set, it also says when a comparison can never be true (`s == "aproved"`), and
  when a `match` has an arm for a string the set lacks, or none for one it has:
  ``this `match` has no arm for `"cancelled"` of Leave``. A union of records
  (`type Load = Idle | Done`) is held the same way, by its records' names; and `s.rows`,
  where only Done has `rows`, is said when the function never asks which one `s` is. A
  field none of them has (`s.rwos`) is an error wherever the value is read, in a loop over a
  `list<Load>` too, as it is on one record *(since 0.9.8: it was null, and nothing said so)*.

## Pipelines and method calls

`a | f(b)` is `f(a, b)`. `x.f(y)` calls `f(x, y)` when `x` has no field `f`,
and `x.len` is `len(x)`:

```quillo
orders
    | filter((o) => o.total > 100)
    | sort_by((o) => o.total)
    | map((o) => o.id)

orders.filter(o => o.paid).map(o => o.id)
[3, 1, 2].sort().first()
```

A line starting with `|`, `??`, `&&`, `||`, `?`, `:`, `.method`, `else`, `*`, `%`, `==` or `!=`
continues the previous line, and so does one starting with `+` or `-` and a space: `- 2` takes 2
from the line above, where `-2` is a statement of its own. To break a line at `/`, `<`, `>`, `<=` or
`>=`, end it with the operator: a line that starts with one is an error.

## Control flow

```quillo
n > 0 ? "pos" : "neg"
if n > 0 { "pos" } else if n == 0 { "zero" } else { "neg" }   // also a value
for x in [1, 2, 3] => x * x                 // a list: [1, 4, 9]
for [key, value] in { a: 1 } => `${key}=${value}`
while i < n { i += 1 }                      // null; `return` leaves it early
match value { ... }
return x
```

`while` runs its block for as long as the condition holds (anything but `null`, `false`
or an error, as with `if`). Numeric functions with `while` loops are compiled to machine
code like those with `for` (see [Compiled numbers](#compiled-numbers)).

Everything is an expression: `if` without `else` is `null` when the condition fails,
`while` is `null`, `for` is the list of its body's values (with a block body too:
`for i in 0..3 { i * i }` is `[0, 1, 4]`), and `match` is its arm's. A body in braces
ends at its `}`, after `=>` too, so what follows takes the list: `for n in ns => { ...
} | flatten()` flattens the list of every round's values. `for` runs over a
list, a map (as `[key, value]` pairs), a string (character by character), a range (not
made into a list first) or `null` (no rounds); anything else is an error. A `match`
that no arm takes is a runtime error, and so is a `let` pattern that does not match.

## Patterns

The same patterns work in `match`, `let`, `for`, and route declarations:

| Pattern | Matches |
|---|---|
| `_`, `name` | anything (`name` binds it) |
| `42`, `"order"`, `true`, `null` | that literal |
| `int`, `str`, `list`, ... | any value of that type (`dec` also takes an int, numeric text or a JSON number, made a decimal; `date` takes text that is a date, `"2026-11-20"`, not a date-time) |
| `"order" \| "refund"` | either alternative |
| `int as n` | binds what matched |
| `[first, second, ..rest]` | lists |
| `{ type: "user", name, customer.id: id, limit: int = 20 }` | maps (extra keys are allowed); `a.b` looks inside nested maps; `= default` fills a missing field |
| `User`, `User as u` | what `User(v)` makes of it (see [Records](#records)) |

In a map pattern, `key: int` (a bare type) also binds `key`, and `= default` fills a
field that is `null` as well as one that is missing. A name written like a type
(`Item`, `Max`: a capital letter, then a small one) is always a type test, never a
binding: `let Max = 1` fails, and `match x { Foo => ... }` with no type `Foo` never
matches. In `"a" | "b"` alternatives, a name bound in one alternative only is unbound
when the other matched.

A name binds once in a pattern: `[x, x]`, `{ p: a, q: a }` and `let [y, y] = ...` are
errors, in `quillo check` and as the program runs (`` `x` is bound twice in this pattern:
to test that two parts are equal, use `[x, x2] if x == x2` ``), where they matched
anything and kept the last part. Each alternative of `|` binds its own. A tested field
binds its last name by itself, so `{ user.id: int, order.id: int }` may test two ids;
but using `id` there is an error, since two fields bind it: name the one you mean,
`user.id: int as user_id`. A route that binds one name by two of its path, its query
pattern and its request pattern (`/a/id:str ? { id: str }`) is an error too.

```quillo
match event {
    { type: "click", x: int, y: int } => `click at ${x},${y}`
    { type: "key", key: "Enter" | "Return" } => "enter"
    int as n if n < 0 => "negative"
    _ => "other"
}
```

## Errors

`err(x)` makes an error value. Builtins such as `int("abc")` and `json.parse`
return errors instead of crashing. `?` after an expression returns the error from
the current function, and `??` falls back when the left side is null or an error, or
could not be worked out: `1m / 0m ?? 0m`, `date.of(y, m, d) ?? today`,
`re.test(s, typed) ?? false`, `v.foo ?? "none"` for a `v` that is text, `xs[i] ?? 0` for
an `i` that is not an int, in the browser as on the server. Without `??`, such a stop ends the request with a 500, so
a total that overflows cannot go on as a value and reach the database unseen; with it,
you have said what to do. An element is never null, whatever its view gives, so
`<AccountPage id={id}/> ?? reply 404 "no such account"` never runs its right side and
`quillo check` warns of it: check before the element, `let a = find(id) ?? reply 404 "no
such account"` *(since 0.9.0)* (FEEDBACK122.md, Q-1971). `is_err(r)` asks whether a value failed and `error(r)` (or
`r.error`, `r.message`) what it says, and on any other value that is null. Field access
on null gives null (so there is no need for `?.`):

```quillo
fn parse_age(s: str) -> int ! str =
    match int(s) {
        int as n if n >= 0 => n
        _ => err(`bad age: ${s}`)
    }
fn next_year(s) = parse_age(s)? + 1         // err("bad age: x") for "x"
let age = int(request.query.age) ?? 18
```

At the top of a program, or of a file it uses, an error that `?` passes on has no one to
take it: the program stops, saying what it was, with status 1, and a server does not start
half made (FEEDBACK29.md, Q-350).

An error value a statement gives and nothing takes, as a call alone on a line whose value
is an error, is not lost: the log says where it was dropped, where it was made and the
request it was in, and the program goes on.

```
main.qwe:10: an error no statement took, made at main.qwe:6: odd (pass it on with ?, give a value with ??, or take it with let _ =)
```

In a script it goes to stderr, and the script goes on. `f()?` passes it on, `f() ?? x`
gives a value in its place, and `let _ = f()` takes it and says it is not wanted. Inside
`db.transaction(() => ...)`, a dropped error rolls the transaction back (see
[Database](#standard-library-database)). `quillo check` warns when a call of one of the program's own
functions that can fail is dropped: one that declares `! T`, or whose body calls `err(`
or uses `?`. A builtin's dropped error (`db.exec(...)` alone on a line) is not warned of;
it is logged when it happens (FEEDBACK27.md, Q-332, Q-333).

A builtin given an error where it wants something else says what the error was:

```
json.parse expects a str as argument 1, got error (it failed before this call, main.qwe:3: read_file: does-not-exist.json: No such file or directory)
```

`int(r)` of an error says `cannot convert error to int (...)` with the same reason.

`?` leaves the function it is written in, and in a lambda that is the lambda:
`map(xs, (x) => f(x)?)` gives a list with the errors in it and goes on, and `quillo
check` says so. To stop at the first failure, use a `for` loop, where `?` leaves the
function around it. `filter`, `find`, `any`, `all` and `count` give back an error their
function gives, since it has said neither yes nor no, so `filter(xs, f)?` stops there;
`map` keeps each result, an error too. An error is never made into text where a value
is wanted: `get`, `has`, `set` and `remove` given one as the key, `group_by` and
`re.replace` given one by their function, and `url_encode` given one or a value holding
one at any depth (a list, a map in a list) give that error back, the first in order, where
its text became a key, a part of the text or of the URL. In a component's body, `?` and `return` are ways
out of it, so a body with one is made again whole on each change, which loses the focus
of an input; `x?.y` is such a `?`, and `quillo check` says so. A field of null is null, so
write `x.y`.

`! T` in a signature declares what the function's errors contain. It is checked: a
function declared `! str` that returns `err(42)` is a runtime error, and `quillo check`
reports it, and a `?` that would pass on the wrong kind of error, before the program runs.
A field read or a method called on what such a function gives (or a service call), straight
off the call or kept in a `let` or `state`, with no `?`, `is_err`, `type_of`, `match` or test of
it first, is warned of *(since 0.8.12)*: an error has none of its fields. `inv.id ?? 0` is
fine: `??` takes a read that failed.

Mistakes in the code itself (calling a non-function, adding a map to an int, a
failed type check, recursion more than 10,000 calls deep) are runtime errors. In a
route they become a 500 response, and the server logs them.

A runtime error says where it happened and how it got there, in the terminal, the log and,
under [`--watch`](#options-of-quillo-run) (the option you start a program with while working on it,
`quillo run main.qwe --watch`), on the page: a route's page, and the error value a page's call of a
`server fn` gives, which the browser's console shows too. A visitor sees only `internal error`:

```
quillo: price.qwe:2: division by zero
  in share, called at main.qwe:4
  in split_bill, called at main.qwe:7
```

A deep recursion keeps its first and last five calls. Under [`--log json`](#options-of-quillo-run) the calls are a
`calls` field beside `error`. The chain is built as the error leaves each call, so calls
that succeed pay nothing, and a function in machine code gives the same chain, as what
fails there runs again in the interpreter. An error value is not a failure yet and has no chain, but
the log says where one was made when it ends a request: `main.qwe:8: db: no such column:
nope`. A program does not see that place: two errors with the same contents are equal
wherever they were made.

In a page under `--watch`, the browser's console says the same, from the error's stack:
the `.qwe` file and line, and the calls. In production it says the message alone, and
where *(since 0.8.24)*: a handler's error with its component, event and element
(`quillo: in <Panel>, onclick on <button id="b6">: ... (run with --watch for the .qwe
line)`), any other error with the component whose code failed *(since 0.9.6)* (as it draws, in a
row, an effect, a timer, a stream or an `@mount`: `quillo: in <Panel>: ...`), and a failed call of a `server fn` with its status and the request's id, which
the server's log line has (``server fn `save` failed (500, request 3f2a…)``), never the
server's own text.
The browser hides a builtin's error in production as the server does (see [What a route
returns](#what-a-route-returns)): made into text, in a template or by `str`, or written by
`json.stringify`, it is `internal error`, so a component made again in the browser shows
no more than the server's page did; so are a builtin's errors in attribute JSON and in
channel messages. Errors the program wrote, a `server fn`'s errors (which the server has
judged already) and the page's own JavaScript's are made into text as they are.

An error value shown in markup, any error, shows nothing: as a child, an attribute, a
class, a style map's value or a `<style>`'s text, on the server and in the browser alike.
The log says so once a request (``main.qwe:6: an error no statement took, made at
main.qwe:1, shown in <News> as nothing: 503 Service Unavailable``), and `quillo check`
warns where a value that can fail is shown with no `??`, `?`, `match` or `is_err` test: one
from a function that declares `! E`, uses `?` or `err(...)`, or a `let` or `state` set from
one. Give it a fallback, or show its words with `error(r)`:

```quillo
server fn load_news() -> str ! str = err("503 Service Unavailable")

component News() {
    state news = load_news()
    <div>
        <p>{news ?? "No news today"}</p>
        <p>{is_err(news) ? `No news: ${error(news)}` : news}</p>
    </div>
}
```

The page shows `No news today` and `No news: 503 Service Unavailable`.

## Effects

`with` declares what a function may do besides computing a value:

```quillo
fn load_user(id: int) -> map? with db = db.one("select * from users where id = ?", id)
fn fetch_avatar(url: str) with http = http.get(url).body
fn profile(id: int) -> map with db, http = { user: load_user(id), avatar: fetch_avatar(...) }
```

The effects, and the builtins behind each:

| Effect | Builtins |
|---|---|
| `db` | every `db.*` but `db.error_kind` and `db.sql_name`, and the same on a connection from `db.connect` (`analytics.query`); `idempotent`, `later.status` |
| `db.analytics` *(since 0.9.7)* | the calls of that one database, of those the program declares (`database analytics = ...`); `db.main` is the program's own |
| `http` | `http.*`, and calls to services |
| `fs` | `file`, `files`, `read_file`, `write_file`, `delete_file`, `save_upload`, `check_program`, `image.info`, `image.convert`; an `http.*` call with `save:` too |
| `env` | `env`, `args`, `stdin`, `read_line`, `exit` |
| `time` | `now`, `sleep`, `date.today`, `date.now` |
| `random` | `random`, `random_int`, `uuid`, `crypto.token`, `crypto.hash_password` (its salt) |
| `net` | `udp.listen`, `udp.send`, `udp.reply`, `media.rtp`, `channel.send`, `channel.broadcast` |
| `run` *(since 0.8.11)* | none: starting another program (ffmpeg, a converter), which only a Rust file does, and says in its `//! effects:` line (the catalog's `cli_run` and `ffmpeg_cli`) |

Inside a `with` function, a builtin that needs another effect,
or a function declared with more effects, is an error, both at runtime and in
`quillo check` (which also warns when an undeclared helper may use one). The limit holds
for everything the function calls, including the lambdas it passes to `map`: the
effects allowed are narrowed on the way in, and nothing called can widen them.
Functions without `with` may do anything.

Routes and route groups take `with` too *(since 0.7)*, written before the body, after the patterns. It
holds for everything the route runs: its body, what it calls, and the middleware of its
groups. A group's `with` is what its routes may use at most; a route in it may narrow it,
and one that asks for more is an error:

```quillo
route GET /report/day:str with db = db.query("select * from orders where day = ?", day)
route POST /notes ? { text: str } with db {
    db.exec("insert into notes (text) values (?)", text)
    redirect("/notes")
}

routes /admin | signed_in with db, time {
    route GET /users = list_users()                  // db and time, as the group allows
    route GET /status with time = str(now())         // narrower: no database here
}
```

A read-only page declared `with db` cannot post to another site by mistake, and a check
in its middleware is held to the same: `` `http.post` needs the http effect, but `route
GET /report/day:str` is declared `with db` ``. A route without `with` may do anything, as
a function without it may. A job is a function given to `schedule`, so it takes `with`
as a function does (see [Scheduled jobs](#scheduled-jobs)).

- **One database of several** *(since 0.9.7)*: `with db.analytics` lets a function ask the
  database declared as `analytics` and no other, `with db.main` the program's own (`db`, and
  `idempotent` and tables, which use it), `with db.main, db.analytics` both. `with db` is
  still every database, and only it allows `db.open`, `db.connect` and what they give. It
  holds for what the function calls, as any effect does: `` `stats.query` needs the db.stats
  effect, but `report` is declared `with db.main` ``. A name the program declares no
  database by is an error of `quillo check`, which says the nearest one.
- **A connection's calls** need `db` as `db`'s do: `analytics.query(...)` in a `with
  http` function is an error. On a parameter with no type, `c.query(...)` (or `.one`,
  `.exec`, `.transaction`) is a warning, since `c` may be a connection: `` `c.query` reads
  like a database call, which needs the db effect ``. A warning that what a page runs
  while it is made needs `db` names a connection's call as it names `db.query`: `` `visits`
  needs the db effect (it calls `analytics.query`), but `route GET /` is declared `with
  time` ``.
- **A Rust function** (a `.qwer` or `.rs` file) has the effects its file declares in
  its header, `//! effects: db, http` *(since 0.7)* (or `//! effects: none`). A file without that line
  may do anything, so its functions run outside any `with` as before, and are refused
  inside one, at run time and by `quillo check`: `` `hi` is Rust whose file does not say
  what it does, so it may do anything and is refused in `greet` ``. An editor's hover
  shows `(effects: not declared)` for them. Quillo cannot see inside the Rust: the line
  is the file's word, not a proof (see [Rust](#rust)). A `pub fn`'s own `/// effects: fs`
  line *(since 0.8.11)* narrows the file's for that function, so a file whose one function
  starts programs can still offer small file helpers to a `with fs` caller; a line that
  names more than the file's is an error, at check and at load.
- **The policy** sets a `with` on the whole program from outside it: its `[effects]
  allow` is what every route, job and function may use at most, and a Rust file with no
  `//! effects:` line is refused anywhere under it (see [The policy](#the-policy)).

```quillo noexec
use "store.qwer"            // //! effects: fs
use "hi.qwer"               // no effects line

fn keep(text: str) with fs = store_put(text)        // allowed: store.qwer says fs
fn stamp() with time = store_put(str(now()))        // error: store_put needs fs
fn greet() with time = hi("Ana")                    // error: hi.qwer says nothing
print(hi("Ana"))                                    // outside any `with`: runs
```

A Rust file whose functions do different things, `tools.rs`:

```rust
//! effects: fs, run

/// Starts ffprobe on a clip, and gives what it prints.
pub fn probe(path: &str) -> Result<String, String> {
    let out = std::process::Command::new("ffprobe").arg(path).output().map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The size of a file, in bytes.
/// effects: fs
pub fn size_of(path: &str) -> i64 {
    std::fs::metadata(path).map(|m| m.len() as i64).unwrap_or(-1)
}
```

```quillo noexec
import tools.rs use size_of, probe

fn clip_size(name: str) -> int with fs = size_of(`clips/${name}`)      // allowed: size_of says fs
fn clip_info(name: str) -> str with fs = probe(`clips/${name}`) ?? ""  // error: probe needs the run effect
```

The `/// effects:` line is taken out of the function's documentation, so an editor's hover
shows the rest. A line `/// effects: fs, http` under `//! effects: fs` is told
`` `size_of`'s `/// effects: fs, http` names http, which the file's `//! effects: fs` does not:
a function's line narrows its file's, never widens it ``.

## HTML literals

HTML is a value, not a string. It is written like JSX, with no `<>` fragments: text goes in as it is,
expressions go in `{...}`, and everything is escaped unless it is already HTML:

```quillo
<li.todo #todo-{t.id} class={t.done && "done"} data-id={t.id}>
    {t.done ? <s>{t.text}</s> : t.text}
    <button disabled={!editable}>Edit</button>
    Added {t.age} days ago &mdash; {t.owner}
</li>
```

- Text follows JSX's rules: each line is trimmed, blank lines are dropped and the rest
  are joined with a space. So text and an element on lines of their own touch, as in JSX
  (`Hello,` then `<b>{name}</b>` on the next line is "Hello,Ann"), and `quillo check` says
  so for an inline element or a view *(since 0.7)*: write `{" "}` at the end of the line.
  A view or component whose markup is a block element starts a line of its own, and is
  not warned of: one that ends in `return <ul>...</ul>` counts as `= <ul>...</ul>` does.
  In a `<pre>`, a `<textarea>` and a `<listing>`, text keeps its lines and spaces as HTML
  has them, and a `//` line in it is text *(since 0.7)*; only the line break right after the
  start tag is dropped, and spaces alone across lines, between its tags, as code laid out
  to read has them. Every named entity HTML has (`&amp;`, `&mdash;`, `&rarr;`, `&times;`,
  `&rsquo;`) and numeric ones (`&#8594;`, `&#x2192;`) work, in text and in attribute values
  *(since 0.7: ten names, and none in attributes)*; a name HTML has not stays as written. Write `{"{"}`
  for a brace. A `$` is text too, so `${name}` shows a `$` before the value, and
  `quillo check` asks: write `{name}`, or `{"$"}{name}` for a price. Braces in text are
  code, so a `return` in them leaves the function: `<pre>f() { return 1 }</pre>` answers
  `1`, not the page, and `quillo check` warns (`` `{ return ... }` in <pre> leaves the
  function, and its value is the answer, not the page ``).
- `.class` and `#id` shorthand, with `{}` interpolation in the name. A class may hold
  `:` before a letter or digit and `/` before a digit, as Tailwind's do:
  `<em.hover:underline>`, `<div.md:flex.w-1/2>`. On a view or component's tag they are its
  `class` and `id` parameters *(since 0.7: they were dropped)*, so `<Card.big #main/>` needs
  a `Card(class, id)`, and one without is told so. There are no member tags:
  `<Card.Header/>` is an error that says to import `Header` by its own name.
- `{name}` is short for `name={name}`, and `{...map}` spreads a map's keys as attributes
  (or as a view's props): `<a {...link}>`, `<Card {...node.props}/>`. On an element they
  follow the rules of the same keys written out *(since 0.7)*: a key `onClick` whose value
  is a function is a handler, as `onClick={f}` is (`"@click"` too), `className` is `class`
  and `htmlFor` is `for`, and booleans and style numbers are written as below. Attributes written
  out win over spread ones, whatever the case of the key (`ACTION` is `action`); classes
  from both are kept. On a view or component, spread
  keys that are not parameters are ignored, so data with extra fields can be passed
  straight through; a misspelled attribute written out is still an error.
  A spread never writes an attribute Quillo's runtime or loader reads: `data-qi`,
  `data-qd`, `data-qt`, `data-c`, `data-p`, `data-s`, `data-l`, `data-v`, `data-e`, and
  names starting `data-q-` or `data-quillo-`, in any case, are left out, on the server and
  in the browser, so a visitor's JSON spread on an element cannot make it a component of
  the visitor's choosing. On `<img>` (`<image>`), `<form>`, `<iframe>`, `<embed>` and
  `<object>`, a spread `name` that is one of `document`'s own properties is dropped, and such
  an `id` on `<object>` or on an `<img>` with a name: the browser would make
  `document.createElement` that element and stop every component *(since 0.8.7: they were
  written)*. What the program writes
  out is kept. The marks of an island are the server's alone: `data-qi`,
  `data-qd` and `data-qt` written out, and a `<quillo-island>` tag, are errors when the
  program loads and in `quillo check` (`` `data-qi` in <div> is Quillo's own attribute ``).
  The other names written out are the program's, but on a component whose root is its own
  island (a table's row, below), where the island's attributes are the server's.
- Attributes: `"text"` (plain, as in JSX) or `{expr}`, for example
  ``href={`/todos/${id}`}``. `"text"` is plain as HTML's is: a backslash is a backslash
  (`title="C:\new"`, `pattern="\d{3}"`) and entities are decoded (`href="?a=1&amp;b=2"`)
  *(since 0.7: `\n` and `\t` were escapes)*. So a `\"` would end it: it is an error that
  says to write `&quot;`, or the value as a Quillo string, `title={"say \"hi\""}`.
  HTML's other two ways are taken too, as text with no `{...}`
  in them: `'single quotes'` and an unquoted value, `<p class='a b' id=top>`, which go
  out double-quoted. On HTML's boolean attributes (`disabled`, `hidden`, `checked`...)
  `true` renders a bare attribute and `false`/`null` leaves it out. On `aria-*`, `data-*`,
  `draggable`, `spellcheck` and `contenteditable`, whose value is the text, `true` and
  `false` are written `"true"` and `"false"`, and `translate` gets `"yes"`/`"no"`, as React
  writes them *(since 0.7: `aria-hidden={true}` was bare, which hides nothing, and
  `aria-expanded={false}` was left out)*; written bare, `<div aria-hidden>`, it is `"true"`.
  `null` leaves any attribute out. A name may hold `-`, `_`, `:`, `@` and `.` (`data-id`, `bind:value`, `@click`),
  the `{name}` shorthand takes a bare name, and an attribute written twice is an error.
- An event attribute given an expression, `onclick={() => ...}` or `onClick={save}`, is a
  handler *(since 0.7)*, the same as `@click={...}` (both on one element is an error).
  Where React's camel-case name means another DOM event, it is that one: `onChange` on an
  `<input>` or a `<textarea>` is `@input`, each keystroke; `onDoubleClick` is `@dblclick`;
  `onFocus` and `onBlur` are `@focusin` and `@focusout`, which a wrapper around fields hears.
  A lower-case name is the DOM's own event: `onchange` is `change`, which waits until the
  field is left (as `@change`), `oninput` comes at each keystroke, and `onfocus` and
  `onblur` are `focus` and `blur`.
  `onClickCapture` and React's other `…Capture` names are an error, as there is no capture
  phase here. The DOM's names are lower case and compared as written, so `quillo check`
  warns of `@mouseEnter`, which never fires. Given text,
  `onclick="..."`, it is HTML's own and runs in the browser as written, so it takes only
  `"text"` written in the program: the browser decodes the value and runs it, and escaping
  cannot keep data out of code. Text made from values, ``onmouseover={`go('${u}')`}``, is
  an error when the program loads (and in `quillo check`), and a handler given text
  (`onclick={u}` with `u` a str) is an error in `quillo check` and does nothing in the page.
  `srcdoc` takes only text too. An `<iframe>`
  with a written `sandbox` attribute that does not say `allow-same-origin` may take
  `srcdoc={...}`: its page cannot reach the site. A view's or component's attributes
  are its parameters, so `on_change={...}` there is fine.
- `null`, `false` and `true` children render nothing, as in React *(since 0.7: `true` showed
  "true")*, so `{admin && " (admin)"}` is the way to show something for a flag; list children
  render each item, so `{for ... => <li/>}` works. A function where markup goes renders
  nothing too, on the server and in the browser.
  `{...xs}` among children is an error that says to write `{xs}`. A function where markup
  goes is a mistake, `{onClick}` for `{label}`, or React's function as children: `quillo
  check` warns (call it, `{render(x)}`, or give it to a view as an attribute).
  A map as a child is shown as Quillo writes it, which is seldom meant: `quillo check`
  warns on `<p>{{ name }}</p>` (`` shows the map `{ name: ... }`: to show `name`, write
  `{name}` ``), and on any map or `{{ ... }}` block as an element's child. A map as an
  attribute (`Prop={{ k: v }}`) is as before.
- Void tags (`<br>`, `<img ...>`, `<input ...>`) need no closing tag. Any tag can self-close with `/>`.
  An end tag right after one, `<img src="a.png"></img>`, as JSX and XHTML write it, is
  passed over *(since 0.7)*; one anywhere else is an error whose fix removes it.
- `<html>` gets `<!doctype html>`. A `<!DOCTYPE html>` written before `<html>`, as an HTML
  file has it, is passed over; before another element it is an error (`` `<!DOCTYPE html>`
  goes before an <html> element, which gets one by itself ``).
- `<style>{style}</style>` takes a style sheet as it is (no escaping, so `a > b` works),
  but for each `<`, written as CSS's own `\3c ` (the same character to CSS), so the text
  cannot end the element, nor start one inside `<svg>` or `<math>`, where a browser reads
  a `<style>`'s text as markup *(since 0.7)*. A `<script>`'s values are JSON with `&` as
  `\u0026` for the same reason.
  Write it as `` css`...` ``: a template string (braces are plain text, `${...}` fills in
  values) that editors highlight as CSS. Each `${...}` is a CSS value: its `{`, `}`, `;`
  and `\` are written as CSS's escapes, so `` css`p { color: ${c} }` `` with
  `c = "red} input[value^=a]{background:url(//evil)}"` adds no rule *(since 0.7)*, and
  so is its `&`, as `\26 `, since inside `<svg>` and `<math>` a browser reads a
  `<style>`'s `&#125` as a `}`.
  `` sql`...` `` does the same for queries. What `` css`...` `` makes is trusted CSS: a
  `style` writes it as written wherever it reaches one (through a name, a prop, a list or
  a function's answer), so a component takes its caller's declarations with
  `` style={`padding: 8px; ${style}`} ``, and everywhere else it is the `str` it says (see
  Safety built in, under [Standard library](#standard-library)).
- A component's or view's own CSS is `style` at the start of its body, before its markup
  (from the start, with what the page is sent: [Styling a component](#styling-a-component)):

  ```quillo
  component Card() {
      style css`
        .title { color: darkred }
        .title:hover { text-decoration: underline }
      `
      state open = false
      <div.card><h2.title>{...}</h2></div>
  }
  ```

  It styles only the elements the component writes, so another component's `.title`, or
  the page's, is left alone. Each element written in its body (in helpers written there
  too, and in markup it passes to other components) carries an attribute of its own,
  `data-q-<id>`, and each rule is made to need it: `.title` is `.title[data-q-3f9a0c12]`,
  the same on the server and in the browser. `:global(...)` keeps a selector, or the start
  of one, for the page: `:global(body.dark) .title`, `.map :global(.leaflet-pane)`.
  `@media`, `@supports`, `@container` and `@layer` are scoped inside; `@keyframes` and
  `@font-face` are kept as they are. The style is the same for every use of the component,
  so it cannot read its parameters (set a class or `style=` on an element for that).
- A `style` at a file's top level styles the components that file declares, and nothing
  else: not the markup of its routes, views or top-level `fn`s (even one its component
  calls), not other files' components, not the page. It is scoped as a component's own
  style is, with an attribute of the file's (from its path, the same on the server and in
  the browser) on every element its components write, and sent once for the file rather
  than once for each component that shares it:

  ```quillo
  // lib/cards.qwe
  style css`.title { color: darkred }`
  component Card(t) {
      style css`.title { color: navy }`        // a component's own rule wins over the file's
      <div.card><h2.title>{t}</h2></div>
  }
  component Badge(t) { <span.title>{t}</span> }   // darkred
  ```

  It comes before the file's first component (``a file's `style` comes before its
  components``), and the file must declare one (``a file's `style` styles the components
  declared in it, and this file has none``). Several are joined in order. Its rules come
  before the components' own, with the same specificity, so a component's own rule wins.
  `import cards use Card` takes Card with its file's style. `style global` at the top
  level does the same with the selectors as written, not scoped.
- `style_with("npx postcss")`, at the top level, passes every component's and view's
  `style` through a command that reads CSS and writes CSS, as the program loads and before
  the styles are scoped: PostCSS with Tailwind's plugin (and its config beside the
  program) makes `@apply`, `theme()` and nesting work in a component's own CSS. All the
  styles go through it at once; what it made is kept while the CSS is the same, and a
  command that fails stops the program loading, with what it said. The command is not
  given the server's secrets or what a `.env` set *(since 0.9.4)*, as a
  [`--with`](#options-of-quillo-run) command is not; `--with-env NAME` gives it one. `style_with(f)` takes
  a function instead, Quillo's or a Rust file's (see [Rust](#rust)): it is called once
  with all the styles, each after a `/*! quillo-style <id> */` mark, and gives them back
  with the marks. One that fails, or gives something other than text, stops the program
  as a command does (``style_with `engine` failed: it gave int, not CSS text``):

  ```quillo
  fn engine(css) -> str { replace(css, "@apply m-2;", "margin: .5rem;") }
  style_with(engine)
  ```
- With Tailwind's CLI for the page's own sheet: `quillo run main.qwe --watch --with
  "npx tailwindcss -i src/app.css -o public/app.css --watch"`, the sheet served with
  `file()`. Tailwind finds classes written out in strings and attributes (`class="px-3"`,
  `ok ? "text-green-700" : "text-red-700"`); a class made from parts (`` `bg-${color}` ``)
  is found by neither it nor Quillo. Under [`--watch`](#options-of-quillo-run), each time it writes the sheet the
  open pages take it as they are. Tailwind's scanner reads the shorthand too
  (`<div.flex.p-4.md:flex-row>`), but a fraction right before `/>` is read with the
  slash (`<i.w-1/3/>`): put a space before `/>`. `classes()` *(since 0.7)* gives the classes the
  program's markup writes, sorted, for a CSS engine called from the program, and `quillo
  classes app.qwe` prints them one a line, for a tool beside it (Tailwind's `@source
  inline(...)`, or a safelist file). Both read the source: the `.class` shorthand,
  `class="..."`, `class:name`, and the whole words in the text of `class={...}`; a class
  made from parts (`` `bg-${color}` ``) is in neither. For
  production, build the sheet once (the same command without `--watch`) as a deploy
  step, and serve it under a name that changes with its content, with `file(..., {
  cache: "1y" })`: Quillo does not do that step. A CSS engine the program calls (a Rust
  crate in a `.rs` file) can make the sheet as the program starts, with `build "/app.css"
  = ...` (see [Static files](#static-files)).
- `style global card_css` is the component's CSS with its selectors as written, not made to
  need its attribute: for a library whose classes are its own already (the UI kit's are all
  `ui-...`), whose rules may reach into what the caller passes in (`.ui-card-body >
  :first-child`). It is still sent only to pages that show the component, and companions
  that share one stylesheet (`Tabs` and `Tab`, each `style global tabs_css`) send it once,
  also from a view whose body is only another component's tag (FEEDBACK28.md, Q-345).
- A page is sent the styles of the components and views on it, and of those its bundle can
  show, as a sheet of its own in its `<head>`, `/_quillo/s/<hash>.css`, which the browser
  keeps for good. A `<style>` the page writes is for what is not a component's.
- `quillo check` warns of a class a sheet styles (`` css`...` ``, a `style`, or a `.css`
  file under `public/`) that nothing in the program writes: "`.never-used` is styled here,
  but nothing in the program writes it". Text anywhere in the program counts, and so do
  its services', the scripts and `.html` files under `public/`, and the `.html` files and
  scripts of the folders it serves with `files()`, links followed as the server follows
  them. A `public/` sheet's unused classes are warned of only in a program that serves
  pages, so a script beside a site's sheets gets no such warning. A template's start counts for every class
  that begins with it (`` `card-${size}` `` writes any `card-...`), and so do the classes
  Quillo sets (below). For classes a library's script sets, name their starts in a comment
  in the sheet: `/* set elsewhere: leaflet- */`. A file that does not parse counts as
  writing every class its text holds, so its one error is not followed by a warning for
  each of them.
- `<script>{x}</script>` writes `x` as JSON, a JavaScript value (`<` written `\u003c`,
  so it cannot end the script): `<script>const user = {user};</script>`. `null` and
  `false` are `null` and `false` there, and a string written in the braces, `{"hello"}`,
  is `"hello"` *(since 0.7: they wrote nothing, or the text bare, and the script did not
  parse)*. What puts something in or not, `{dev && raw(x)}` or an `if` with no `else`,
  writes nothing when it gives `false` or `null`. HTML in it
  (`raw(code)`) goes in as it is, except that `</` becomes `<\/` and `<!--` becomes
  `<\!--`, which mean the same inside JavaScript strings and cannot end the element
  early, so `raw(json.stringify(x))` there is safe too. Inside `<svg>` or `<math>`, where the
  browser reads a script's text as markup, such HTML goes in a CDATA section, a `]]>` in it
  split between two, so the script gets the same code *(since 0.8.7: its markup reached the
  page)*; where HTML is read again (SVG's
  `<foreignObject>`, `<desc>`, `<title>`, MathML's `<mi>` to `<mtext>`, `<annotation-xml
  encoding="text/html">`, after a tag such as `<p>` that ends SVG) nothing is added. A view's
  children count as where it puts them; where Quillo cannot tell and the view can reach an
  `<svg>` or `<math>`, the CDATA form is used, which an HTML script refuses, so nothing gets
  out. Markup made apart and placed in `<svg>` later (`let s = <script>{raw(x)}</script>`,
  then `<svg>{s}</svg>`, or given to a view's attribute) has its script text put in CDATA
  there too; a `<![CDATA[ ... ]]>` that a value in it holds is then taken by the browser as a
  section, so those characters are left out of the value (nothing else changes). Markup
  given as text (`raw(...)`) is read as the browser reads it, to tell whether a script after
  it is in SVG or MathML or in HTML. Attributes may be unquoted or quoted either way
  (`<font size=1>` ends SVG, as `<p>` does). A `/>` closes only a void element (`<br/>`) or
  an SVG or MathML one (`<circle/>`): `<div/>` stays open as `<div>` does, and a
  `</foreignObject>` after it ends nothing. In `<svg width=10/>` the `/` is the value's, so
  the `<svg>` stays open. A comment ends at the first `-->` or `--!>`, and `<!-->` and
  `<!--->` end at once. `<!x>`, `<!DOCTYPE x>`, `<?x>` and `</ x>` end at their first `>`.
  `<![CDATA[ ... ]]>` is a section where the element around it is SVG's or MathML's (a
  `<foreignObject>` too), and a comment to its first `>` inside an HTML element. An end tag
  ends the element it names and those open inside it, as the browser's parser does. Where
  Quillo cannot tell where the browser is (a `</div>` that names nothing open, one that walks
  past a `<p>`, `<li>`, `<a>`, `<form>` or the like, a `<table>`, a `<select>`, a
  `<template>`, an `<svg>` or `<math>` left open, a second `<li>` or `<p>` that closes the
  first), every later script on that page, after the page's own `</svg>` too, is written in
  the form safe in both readings, the page's deferred parts' too, and an empty
  `<span></span>`, which ends SVG and MathML wherever the browser is, goes before its
  `</body>` (and after a deferred part that lost the place), so that what Quillo writes after
  the page is read as HTML. A script inside `<svg>` ends where the browser
  ends it, after a CDATA section in it. Markup inside `<svg>` or `<math>` that stops partway
  (`raw("<!-- x")`, `raw("<a href='x")`, a `<script>` with no `</script>`, a last `<`) has
  its end written (`-->`, `'>`, `</script>`, `&lt;`), so the browser never reads on into the
  page's next markup. A comment, tag or script split over two `raw` values is therefore
  ended after the first, and the server log says so once for each line: give the whole of
  it in one `raw` *(since 0.8.8: Quillo read such markup otherwise than the browser in
  places, and a script the browser reads as SVG could be written for HTML)*. Write `<script>` and `<style>` in lower case: `<sCript>` is refused, as the
  browser takes it as a script *(since 0.8.7: it was written as any element, and the browser
  ran it)*. The script's own text goes in the
  same way: as written, quotes included, with only `</` and `<!--` escaped; code kept in
  a string goes in as code with `raw`, `<script>{raw("if (a < b) go('x')")}</script>`. A `{` in a script's text
  starts a Quillo value, so JavaScript with braces is a parse error that says what to
  do: ``a `{` in a <script> starts a Quillo value: write the code as a string,
  <script>{raw(CODE)}</script>, or put it in a file of its own``. A component's `<script>` (made
  in the browser, which runs it) takes only text written in the program. Script built
  as text outside a `<script>` element (`raw("<script>" + ... )`) is not looked at.
- `raw(s)` marks trusted HTML. *(Since 0.8.12, Quillo signs each answer's components with a
  per-answer nonce `data-qn` and marks server-rendered `children` HTML with `data-qh`, so
  injected `<quillo-island>` or `data-*` elements without that answer's nonce are ignored by the
  runtime.)* Still strip `data-qi`, `data-qd`, `data-qt`, `data-c`, `data-p`, `data-s`, `data-l`,
  `data-v`, `data-e`, `data-qn`, `data-qh` and `<quillo-island>` from untrusted HTML before `raw()`:
  DOMPurify keeps `data-*` unless told not to (`ALLOW_DATA_ATTR: false`).
- A capitalized tag calls a view: attributes fill parameters by name, and the element's body is passed as `children`.
  A view with no `children` parameter given a body is an error *(since 0.7: the body was
  dropped)*, as an attribute it has no parameter for is; spaces alone are no body.
  An HTML tag written in capitals (`<DIV>`) is taken for a view, and the error says to
  write it in lowercase, `<div>`.
- Comments: in markup, a line starting with `//` is a comment, and so are `{/* ... */}`
  and `{// ...` with its `}` on a later line, as in JSX, and `<!-- ... -->`, as in HTML;
  none of them reaches the page. Between a tag's attributes, a `//` line and `{/* ... */}`
  are comments too. A `<!--` with
  no `-->` is an error. In code, `//` to the end of the line and `/* ... */` anywhere; a
  `/*` never closed is an error at its line, not the rest of the file left out. `//` after
  other text on a line is text (`https://...`), and `{"//"}` writes the characters.
- `<textarea>{text}</textarea>`: the box shows `text`, and shows it again whenever
  `text` changes, even after someone has typed in it; while `text` stays the same,
  what was typed stays (a starting text from a prop). `<textarea value={text}>` holds
  the box to `text` instead, as with any input: typing that the state does not take is
  undone. Write one or the other, not both.
- The browser re-parses what the server sends, and some markup does not survive that:
  it ends a `<p>` before a `<div>`, `<ul>`, `<section>` or other block, ends a link
  before an `<a>` inside it, and drops a `<form>` inside a `<form>`. The page is then
  not what was written, and its components are made again in the browser. `quillo check`
  reports these as errors, a view or component counting as its outer element
  (`<p><Presence/></p>` when `Presence` is a `<div>`); one that may be either
  (`link ? <a> : <span>`) is let through.

### From HTML

HTML pasted into a literal mostly stays as it is: entities, bare attributes,
`onclick="..."`, SVG's `viewBox`, custom elements, `<template>`, `<!-- comments -->`,
`'single-quoted'` and unquoted attribute values, and a `<!DOCTYPE html>` before `<html>`.
A `<template>`'s markup is its content (`tpl.content` in the page's JavaScript), from the
server and made in the browser alike. A form's reset brings the fields a component made in
the browser back to their first values, as it does the server's. What to change:

| HTML as written | In Quillo |
|---|---|
| `<p>one<p>two`, `<li>one<li>two`, closed by what follows | close each one: the error says where (`` `<p>` is never closed: add `</p>` before `</div>` on line 1 ``) |
| `<style>body { color: red }</style>` | `` <style>{css`body { color: red }`}</style> ``: braces in markup are code |
| `<script>if (a < b) { go() }</script>` | the code in a string, `<script>{raw(CODE)}</script>`, or in a file of its own |
| `<DIV CLASS="a">` | lowercase, `<div class="a">`: a capital starts a view's name |
| `{` and `}` in text, as a code sample in a `<pre>` has them | `{"{"}` and `{"}"}`, or the sample in a string, `<pre>{SAMPLE}</pre>` |
| a `$` before a `{` in text | `{"$"}` |
| text and an inline element on lines of their own, `Hello,` then `<b>Ann</b>` | `{" "}` at the end of the line, as HTML's space between them is none here (`quillo check` says where) |

### From JSX

Markup is written like JSX, and React's habits mostly work: `className` is told,
`onClick={f}` is a handler, `{cond && <p/>}`, `xs.map(x => <li/>)`, `style={{ fontSize: 12 }}`,
`{/* comments */}`, `<img></img>`. What to change, where `quillo check` or the error says it too:

| JSX as written | In Quillo |
|---|---|
| `className="a"`, `htmlFor="n"` | `class="a"`, `for="n"` |
| `<>...</>`, `<Fragment>`, `<React.Fragment>` | one element around them, like `<div>`, or a list |
| `function Card(props)`, `props.title`; `function Card({ title })` | `view Card(title)`: a view's props are its parameters, by name |
| `<Card.Header/>`, a member tag | `<Header/>`, imported by its own name |
| `const Tag = "h1"; <Tag/>`, a dynamic tag | a `match` choosing between written tags, or a view per tag |
| `{children}` without declaring it | a `children` parameter: a body given to a view without one is an error |
| `xs.map((x, i) => ...)` | `for [i, x] in enumerate(xs) => ...`, as `map` passes one item |
| `{...xs}` among children | `{xs}`: a list shows each item |
| `ref={el}` | `@mount={(el) => ...}`, given the element |
| `dangerouslySetInnerHTML={{ __html: s }}` | `{raw(s)}` between the tags |
| `defaultValue`, `defaultChecked` | `value`, `checked`: a field with no state keeps what is typed |
| `onClickCapture` | `onClick` (or `@click`): there is no capture phase |
| SVG's `strokeWidth`, `fillRule` | SVG's own `stroke-width`, `fill-rule` |
| `{cond && " (admin)"}` with `0` or `""` | `0` and `""` are truthy in Quillo: compare, `{n > 0 && ...}` |
| `<input value={x} onChange={(e) => setX(e.target.value)}/>` | works as is; or `value={x}` alone, which follows typing by itself |

To send an HTML file unchanged, serve it with `file()` or `files()`, or a whole folder with
`quillo serve` (see [Static files](#static-files)); `raw(read_file("page.html"))` puts it
in a page of the program's, with Quillo's scripts.
