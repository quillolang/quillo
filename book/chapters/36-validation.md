# Validation

Write your `type` record and validation function once: the browser component runs them as the user types, and `server fn` enforces the exact same code on the server.

```quillo
type Signup = { name: str, email: str, plan: "free" | "pro" = "free", seats: int = 1 }

fn check_signup(s: map) -> list =
    (trim(s.name ?? "") == "" ? [{ field: "name", message: "Name required" }] : [])
    + (!contains(s.email ?? "", "@") ? [{ field: "email", message: "Invalid email" }] : [])

server fn sign_up(input: Signup) -> Signup ! list with db {
    let problems = check_signup(input)
    if len(problems) > 0 { return err(problems) }
    db.exec("insert into accounts (email, name, plan) values (?, ?, ?)", input.email, input.name, input.plan)
    input
}
```

## The shape: a record

A `type` says what a sign-up is: which fields, of which types, which choices, and what a
missing field defaults to.

```quillo
type Signup = {
    name: str,
    email: str,
    plan: "free" | "pro" = "free",
    seats: int = 1,
}
```

`Signup(fields)` makes one, or gives an error value saying what is wrong:
`` Signup: `plan` must be "free" | "pro", got str "gold" ``. It is the same function in
the browser and on the server, with the same message, and it keeps only the fields
`Signup` has. See [Records](#records) for everything a record checks.
A record may name itself (`type Node = { value: int, kids: list<Node> = [] }`); a type
that names itself with nothing between (`type Ab = Ab | int`) is an error, as a value of
it could be anything *(since 0.8.9)*.

## The rules: plain functions

What a type cannot say goes in functions. Each rule gives a list of problems, a field and
a message, so rules add up with `+` and an empty list means all is well:

```quillo
fn problem(field: str, message: str) -> list = [{ field, message }]
fn when(cond: bool, problems: list) -> list = cond ? problems : []

fn is_email(s: str) -> bool {
    let parts = split(s, "@")
    len(parts) == 2 && parts[0] != "" && contains(parts[1], ".") && !contains(s, " ")
}

fn check_signup(s: map) -> list =
    when(trim(s.name ?? "") == "", problem("name", "Your name, please"))
    + when(!is_email(s.email ?? ""), problem("email", "Not an email address"))
    + when(s.plan == "pro" && (s.seats ?? 1) < 2, problem("seats", "Pro is for teams of 2 or more"))
```

They only compute: they read the record and nothing else. That is what lets them run in
the browser (see [Keeping rules pure](#keeping-rules-pure)).

## In the browser: hints as you type

The form keeps what is typed in `state`, makes the record from it, and runs the rules on
it. Because a `let` follows the state it reads, `draft` and `problems` are worked out
again on every keystroke, and each hint updates on its own.

```quillo
fn message_for(problems: list, field: str) = (find(problems, (p) => p.field == field) ?? {}).message

component SignupForm() {
    state name = ""
    state email = ""
    state plan = "free"
    state seats = 1                                // a number input gives a number
    state touched = false                   // no hints before the first try
    state sent = null                       // the draft the server last answered about
    state from_server = []
    state done = null

    let draft = Signup({ name, email, plan, seats: seats ?? 0 })   // the record, in the browser
    let mine = is_err(draft) ? problem("", draft.error) : check_signup(draft)
    let problems = mine + (sent == draft ? from_server : [])          // the server's, while they apply
    let hint = (field) => touched ? message_for(problems, field) : null

    <form.signup onsubmit={() => {
        touched = true
        if len(mine) == 0 {
            let r = sign_up(draft)
            sent = draft
            if is_err(r) { from_server = r.error } else { done = r }
        }
    }}>
        <label>Name <input name="name" value={name}/></label>
        <p.hint>{hint("name")}</p>
        <label>Email <input name="email" value={email}/></label>
        <p.hint>{hint("email")}</p>
        <label>Plan <select name="plan" value={plan}><option>free</option><option>pro</option></select></label>
        <label>Seats <input name="seats" type="number" value={seats}/></label>
        <p.hint>{hint("seats")}</p>
        <p.hint>{hint("")}</p>
        <button>Sign up</button>
        {done && <p>Welcome, {done.name}.</p>}
    </form>
}

route GET / = <html><body><SignupForm/></body></html>
```

- **Hints wait for the first try.** `touched` keeps an empty form from opening with a
  list of complaints; after the first submit, hints follow every keystroke.
- **Nothing is sent that the browser already knows is wrong.** The submit calls the
  server only when the browser's own rules pass.
- **The server's answers stay as long as they apply.** A problem only the server can see
  (the address is taken) is kept with the draft it was about: `sent == draft` compares
  them by value, so typing a new address clears it, and typing the old one back shows it
  again.
- **Inputs follow their state.** `value={name}` keeps an input and `name` in step, typing
  included, when `name` is a state of the component and nothing else on the input sets
  it. It needs a state, not a field of a map, which is why each input has its own
  `state`. An `@input` of the input's own makes it one way (a transform, say); for a
  handler that runs after the state is set, write `bind:value={name} @input={...}`. Work
  out what depends on the input with `let`, as `draft` is here: an assignment written
  alone in the body (`count = len(items)`) runs once, as the component starts, and
  `quillo check` warns of one that reads a prop or another state.
- **Fields give the state's kind back.** A number input gives a number (`null` when
  empty, or only spaces, hence `seats ?? 0`), and leaves text being typed that already
  reads as the state's number as it is (`1.0`, `2.50`). A text input or a `<select>`
  bound to a state that holds a number gives a number when the text is that number's
  own form, and text otherwise (`"02"`); one bound to a float state gives floats, a
  whole number typed too. `<select value={plan}>` is written on the server as
  `selected` on the option `plan` names (by its `value`, else its text), and the
  browser shows that option again when the options change or arrive later; what a
  person picked is kept while the page updates.
- **There is no debounce.** Rules run on every keystroke, in the browser, which is cheap.
  A check only the server can make (is the address taken?) waits for the submit, as
  here, or for a pause in the typing: count the keystrokes in a state, and in
  `run_after(400, ...)` check only if the count is still the one it started with.

## On the server: the same rules decide

The browser's hints are a courtesy: anyone can call the server without the page. The
`server fn` checks the shape, runs the same rules, then checks what only the server can
know.

```quillo
db.open("app.db")
db.exec("create table if not exists accounts (email text primary key, name text, plan text)")

server fn sign_up(input: Signup) -> Signup ! list with db {
    let s = unwrap(Signup(input))           // only Signup's fields: anything else sent is dropped
    let problems = check_signup(s)
    if len(problems) > 0 { return err(problems) }
    if db.one("select 1 from accounts where email = ?", s.email) != null {
        return err(problem("email", "That address already has an account"))
    }
    db.exec("insert into accounts (email, name, plan) values (?, ?, ?)", s.email, s.name, s.plan)
    s
}
```

- **The shape is checked on the way in.** A parameter typed `Signup` is checked before
  the function runs; a call that does not fit is answered 400 with the reason, and the
  function never sees it.
- **The record is made on the way in.** A parameter typed `Signup` is made as
  `Signup(v)` makes it: missing fields with defaults get them, and fields `Signup` does
  not have are left out, so an `is_admin: true` sent by a script goes no further. The
  `unwrap(Signup(input))` above changes nothing, then; it is there for a function that
  is also called from the server's own code with a map.
- **The table must be there.** Without the `create table`, `db.one` gives an error value
  (`db: no such table: accounts`), which is not `null`, so every address would read as
  taken.
- **Errors come back in the shape the form reads.** `! list` declares that errors are a
  list of problems, so the component shows the server's under the right field, exactly as
  it shows its own. `quillo check` holds the function to it: a `?` that would pass on an
  error of another kind is reported before the program runs.

## Without JavaScript

The form above needs JavaScript: its rules run in the browser, and `sign_up` takes a record,
which a form's fields alone do not make. Give it an `action` as well, a `server fn` with one
parameter for each field, and it works in a browser that runs none *(since 0.9.13)*. The
same `sign_up` decides:

```quillo
server fn sign_up_form(name: str, email: str, plan: str = "free", seats: int = 1) {
    let draft = Signup({ name, email, plan, seats })
    if is_err(draft) { return draft }
    let r = sign_up(draft)
    if is_err(r) { return err(join(map(r.error, (p) => p.message), ". ")) }
    redirect("/")
}
```

The form's first line becomes `<form.signup action={sign_up_form} onsubmit={() => {`. With
JavaScript the `onsubmit` runs, as before. Without it the browser posts the form, and
what is wrong is said on a page with a link back. See
[Server functions](#server-functions).

## What the server answers

The page's call is `POST /_quillo/rpc/sign_up`. This is what callers that skip the page
get back:

| Sent | Answer |
|---|---|
| a sign-up without `email` | 400: `` argument `input` of `sign_up` must be Signup, got map (`email` is missing) `` |
| `plan: "gold"` | 400: `` … (`plan` must be "free" \| "pro", got str "gold") `` |
| every field, `email: "nope"` | 200: `{"err": [{"field": "email", "message": "Not an email address"}]}` |
| every field, plus `is_admin: true` | 200: the sign-up, without `is_admin` |

A call may leave out fields with defaults (`plan`, `seats`): they are filled in as
`Signup(...)` fills them. Fields without one (`name`, `email`) must be there.

A value from a request (a `server fn`'s arguments, a route pattern's `json`, `form` and
query records) is checked to its end, up to 512 levels, each type named on the way
counting one, and refused past them (`... is nested more than 512 deep`, a 400) *(since
0.8.9: it was checked 64 levels deep, and what was below went unchecked)*. A record's
default that fails as an argument is made is the function's own failure, a 500 `internal
error in sign_up`, the details in the server's log *(since 0.8.9: a 400 that gave any
caller its file, line and message)*.

## Keeping rules pure

Rules run where the component runs, so they can use what the browser has: text, numbers,
lists, maps and the standard library. A rule that reaches for the database, `http`,
`env`, files or the request cannot be compiled for the browser, and the program refuses
to start, naming it:

```
quillo: app.qwe:1: `taken` (compiled for the browser): `db` is not available in the browser; use it from a `server fn`
```

Checks like that belong in the `server fn`, after the shared rules, as the
"already has an account" check is above.

The clock and `random()` do work in the browser, but a rule that reads them can answer
differently on each side: a sign-up valid in the browser at 23:59 may be refused on the
server at 00:00. Pass such things in instead (today's date as an argument) so both sides
judge the same input the same way.

## Warnings as well as errors

Some problems are advice, not a refusal. A `level` on the problem says so, and only the
others block:

```quillo
fn warning(field: str, message: str) -> list = [{ field, message, level: "warning" }]
fn errors(problems: list) -> list = problems | filter((p) => p.level != "warning")

fn check_email(s: map) -> list = when(ends_with(s.email ?? "", ".con"), warning("email", "Did you mean .com?"))
```

Show every problem as a hint, and decide on `errors(problems)`, in the browser and on the
server alike.
