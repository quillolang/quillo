# Feedback from writing `js(...)` calls: the name of what is called must be a quoted string

| | |
|---|---|
| App | None of its own: a design request from the user, 2026-11-30: "inside js(), we dont need to put inside quote the method calls so it will become a function paramter rather than a string". In other words, `js(localStorage.getItem, k)` instead of `js("localStorage.getItem", k)` |
| Quillo | `quillo 0.8.19 (29bbd52, 2026-11-30)`, `target/release/quillo`. Read: `src/check.rs` (the `js` checks near line 12701), `src/client.rs` (`lib_path`, `lib_call`, `js_name`), `src/client/runtime.js` (`jsPath`, `B.js`, `B.js_value`, `B.js_new`), `src/builtin_docs.rs`, `book/chapters/21-components.md` |
| Model | Claude (Opus 5.5, `claude-opus-5-5`) |
| Tested with | `quillo check` on six small programs (shown below). Nothing was changed in the code |

Numbers Q-1520 to Q-1525. This is a report only: no code, `feedback/INDEX.md` or `feedback/repros/` was changed.

**How the request is read.** The first argument of `js` and `js_new` becomes a dotted name written without quotes, the way it is written in JavaScript:

```quillo
js(localStorage.setItem, "theme", "dark")           // today: js("localStorage.setItem", ...)
let w = js(window.innerWidth)                       // today: js("window.innerWidth")
let chart = js_new(Chart, el, { type: "line" })     // today: js_new("Chart", ...)
```

The user wrote "function parameter". The name should still **not** be passed as a value at run time (see Q-1521). It is a name the compiler reads, as it already reads `L.map(el)` for a library named by `client ... use L`.

## The answer

**This can be done entirely in the compiler. The JavaScript it produces is the same, so it costs nothing at run time, and the security rule that the name must be written in the code still holds.**

Most of it already exists. `client "..." use L` lets a program write `L.map(el)`, and the compiler turns that into `B.js("L.map", el)` (`lib_call`, `src/client.rs`). The request extends the same rewrite to the first argument of `js(...)`, for any dotted name.

| | Today | Proposed |
|---|---|---|
| `js("localStorage.setItem", k, v)` | works | still works |
| `js(localStorage.setItem, k, v)` | 2 errors (below) | compiled as the line above |
| `js_new(Chart, el, cfg)` | error | compiled as `js_new("Chart", el, cfg)` |
| `js(confetti, opts)` with `client ... use confetti` | error | compiled as `confetti(opts)` |
| `js(name_in_a_variable)` | error (Q-100) | still an error |
| JavaScript sent to the browser | `B.js("localStorage.setItem", ...)` | identical |

**My recommendation:** add the unquoted form inside `js(...)` and `js_new(...)` (Q-1520), keep the string form working, check the first name against the browser's standard globals and the program's `client` names (Q-1522), and keep the rule that refuses names in variables (Q-1523).

## What happens today

```quillo
// a.qwe
component Theme() {
    state dark = false
    <button onclick={() => {
        dark = !dark
        js(localStorage.setItem, "theme", dark ? "dark" : "light")
    }}>{dark ? "Dark" : "Light"}</button>
}

route GET / = <html><body><Theme/></body></html>
```

```
a.qwe:5: error: `js` needs the name of what it calls written out, like js("Chart", ...)
a.qwe:5: error: unknown name `localStorage`
quillo: 2 errors
```

| Program | Result |
|---|---|
| `a.qwe`: `js(localStorage.setItem, ...)` | 2 errors (above) |
| `b.qwe`: `js("localStorage.setItem", ...)` | `ok` |
| `c.qwe`: `client ... use confetti`, then `js(confetti, {...})` | ``error: `js` needs the name of what it calls written out`` (while `confetti({...})` works) |
| `d.qwe`: `localStorage.setItem(...)` without `js` | ``error: unknown name `localStorage` `` |
| `e.qwe`: `let localStorage = {...}`, then `js("localStorage.setItem", ...)` | `ok`; the string goes to the page's `localStorage`, not the local variable |
| `f.qwe`: `js("localStorag.setItem", ...)` (typo) | `ok`: the typo is found only in the browser, as an error value |

## New issues

### Q-1520. The first argument of `js` and `js_new` must be a quoted string, though it is always a name written in the code

| Kind | Detected by | Attempts |
|---|---|---|
| limitation, ergonomics | the user; `quillo check` on `a.qwe` | 0 |

`src/check.rs` accepts only `Expr::Lit(Lit::Str(..))` as the first argument (``Some(_) => "`js` needs the name of what it calls written out"``). Because the rule says the name must be *written in the code*, the parser already sees it. Only the quotes are left to remove.

| Impact | |
|---|---|
| **Functionality** | `js(a.b.c, args...)` and `js_new(A.B, args...)` mean exactly what `js("a.b.c", ...)` and `js_new("A.B", ...)` mean today: the same lookup from the page's globals, the same `this` (the object before the last dot), and no arguments means a read |
| **User** | Calls read as JavaScript does, and editors highlight, complete and rename the name as code instead of as text. A developer coming from JavaScript no longer meets the 2 errors above |
| **Requests** | No change: the browser receives the same `B.js("...")` |
| **Security** | No change: the name is still written in the code and checked by `js_path_problem` the same way (`eval`, `Function` and the rest still refused) |

**Suggestion:** in `check.rs` and `client.rs`, when the first argument of `js` or `js_new` is a chain of plain names (`Ident` then `Field`s), turn it into its dotted text and continue as if it were the string literal. This happens before names are resolved, so `localStorage` is never looked up as a Quillo name (that lookup gives the second error today). The same rewrite applies in the server's renderer, where `js` gives null.

Edge tests:

- `js(window.innerWidth)` with no arguments reads the value.
- `js(document.querySelector, "#x").focus()` keeps `document` as `this`.
- `js(a.b)` through a pipe: `x | js(console.log)`.
- `js_new(Intl.DateTimeFormat, "en")`.
- A name inside a `client module ... use * as THREE` gives the module's export: `js_new(THREE.Scene)`.
- `js(eval)`, `js(Function)`, `js(window.eval)`, `js(Reflect.set, ...)` are refused, with the same messages as the string forms.
- `js(console.log.bind)` gets the same warning as `js("console.log.bind")`.
- A server render gives null for both forms.

### Q-1521. The unquoted name must not become a value at run time, or `this` is lost and the variable rule is broken

| Kind | Detected by | Attempts |
|---|---|---|
| design | design review | 0 |

Read literally, "a function parameter" means that `localStorage.setItem` is evaluated and the function is handed to `js`. That fails in two ways:

- In JavaScript, `const f = localStorage.setItem; f("a", "b")` throws `Illegal invocation`, because the method is cut off from its object. `B.js` calls `Reflect.apply(v, owner, ...)` with the owner it found while walking the path, which a bare function value no longer has.
- FEEDBACK18 Q-100 made a name in a variable an error, because a name taken from data could reach anything on the page. If `js` accepted function values, `js(f)` for any `f` would bring back what Q-100 closed.

| Impact | |
|---|---|
| **Functionality** | The unquoted name is read by the compiler only. `js(f)` where `f` holds a value stays an error |
| **User** | Writing it looks like a parameter; the message for a variable says to call it directly (`f(x)`) or write the name out |
| **Requests** | No change |
| **Security** | Keeps Q-100's rule |

**Suggestion:** the guide says "`js` takes the name of what it calls, written out, with or without quotes". It doesn't call it a parameter.

### Q-1522. `quillo check` does not catch a mistyped name in `js(...)`; the unquoted form gives a chance to check it

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | `quillo check` on `f.qwe` | 0 |

`js("localStorag.setItem", ...)` passes `quillo check`. The mistake shows up only in the browser, as the error value `js: localStorag.setItem is not defined on this page`, and only when that handler runs. Once the name is written as code, `quillo check` and the editor can look at its first part.

| Impact | |
|---|---|
| **Functionality** | The first part of the name is compared with (1) the program's `client`/`preload`/`preconnect` names and module exports, and (2) a list of the browser's standard globals (`window`, `document`, `navigator`, `localStorage`, `sessionStorage`, `location`, `history`, `console`, `Intl`, `crypto`, `performance`, `matchMedia`, ...). An unknown first part is a **warning**, not an error, because a page's own `<script>` can define anything |
| **User** | Typos are found at `quillo check` and in the editor; the warning suggests the nearest known name ("did you mean localStorage?"). A page script's global is accepted with a comment, or by naming it on a `client` line |
| **Requests** | No change |
| **Security** | No change |

**Suggestion:** keep the list of globals in one table in `src/check.rs`, also used by the LSP for completion after `js(`. The string form gets the same warning once its text is a dotted name, so both forms are checked alike.

### Q-1523. An unquoted name in `js(...)` can be the same as a Quillo variable

| Kind | Detected by | Attempts |
|---|---|---|
| design | `quillo check` on `e.qwe` | 0 |

Component code may have `let document = ...`, a parameter `el`, or a `client` name `L`. Today the string form always looks the name up on the page (`e.qwe` passes, and the local `localStorage` is ignored). In the unquoted form, `js(localStorage.setItem, ...)` *looks* as if it uses the local.

| Choice | Result |
|---|---|
| A. A Quillo name in scope is an error inside `js(...)` | No silent surprises; the message says to rename it or quote the name |
| B. The page's name always wins | Same as the string form, but code that reads one way does another |
| C. The Quillo value is used | Brings back Q-100 (Q-1521) |

| Impact (choice A) | |
|---|---|
| **Functionality** | `js(x.y)` where `x` is a local, a parameter, a constant or a function: error ``"x" here is your variable; js(...) takes a name from the page: call x.y(...) directly, or write js("x.y", ...)``. A `client ... use` name is not a clash: `js(L.map, el)` is `L.map(el)` |
| **User** | One clear rule; the error says what to write |
| **Requests** | No change |
| **Security** | No change |

**Suggestion:** choice A.

### Q-1524. `js(confetti, ...)` is refused although `confetti(...)` works, for a name given by `client ... use`

| Kind | Detected by | Attempts |
|---|---|---|
| ergonomics | `quillo check` on `c.qwe` | 0 |

A developer who has named a library on a `client` line, and then reaches for `js` out of habit, gets "`js` needs the name of what it calls written out", which is confusing because the name *is* written out.

| Impact | |
|---|---|
| **Functionality** | With Q-1520, `js(confetti, opts)` is `confetti(opts)` and `js_new(Chart, el, cfg)` is `Chart.new(el, cfg)` |
| **User** | Both habits work; `quillo fix` may rewrite `js(L.map, el)` as `L.map(el)` |
| **Requests** | No change |
| **Security** | No change |

**Suggestion:** handled by Q-1520's rewrite; a hint (not a warning) suggests the shorter form.

### Q-1525. Some JavaScript names cannot be written without quotes, so the string form must stay

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | `quillo check` on `g.qwe` | 0 |

`$` is not a Quillo character (`g.qwe: error: unexpected character '$'`), so jQuery's `$.ajax` cannot be written unquoted. Names that are Quillo keywords (`default`, `match`, `in`, ...) may not parse as field names in every position. Names with `$` inside (`$store`, `_$x`), which `js("...")` accepts today, have the same problem.

| Impact | |
|---|---|
| **Functionality** | The string form stays a full, permanent form, not deprecated |
| **User** | The guide shows the unquoted form first and says when the quotes are needed |
| **Requests** | No change |
| **Security** | No change |

**Suggestion:** keep both forms. `quillo fix` rewrites `js("a.b", ...)` to `js(a.b, ...)` only when each part is a plain Quillo name and no Quillo variable in scope has the first part's name (Q-1523), and only if the user wants that (question 2).

## What changes besides the compiler

- **Book:** `book/chapters/21-components.md` (the `js` paragraphs and JavaScript libraries), `book/chapters/13-possible-or-not.md` (the `localStorage` row), `book/chapters/14-language-tour.md` where `js(...)` appears; then `assemble.py`.
- **Docs:** `src/builtin_docs.rs` (`js`, `js_new`), the `check.rs` signature (`"str, any..."` becomes "name or str"), `llms.txt` / `llms-full.txt` and the website reference pages at release.
- **Editors:** no grammar change, since the unquoted form is an ordinary expression. Completion after `js(` uses Q-1522's list.
- **Tests:** new tests only. No existing test needs to change, because the string form keeps its behaviour.
- **Speed:** one extra pattern match per `js` call at compile time; the JavaScript produced is byte-for-byte the same. Benchmark old and new binaries on the kit's compile time to confirm.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| Read "function parameter" as passing the function value | The user's wording | Found that it loses `this` and reopens Q-100; changed to a name read by the compiler (Q-1521) | none |
| Ran `quillo check` by a relative path from another folder | Wrong working directory | Rerun with the absolute path | 1 rerun |

## Limitations

- Nothing was built; the rewrite and the warning list are proposals.
- The standard-globals list in Q-1522 can never be complete; that is why an unknown name only warns.
- Keyword names as fields (Q-1525) were only partly tested: `$` was confirmed; `m.default` and similar need a check while building.

## Questions for the user

| # | Question | Recommendation |
|---|---|---|
| 1 | When an unquoted name in `js(...)` has the same name as a Quillo variable in scope, which should happen (Q-1523)? | Error with the fix in the message (choice A) |
| 2 | Should `quillo fix` rewrite existing `js("a.b", ...)` calls into the unquoted form? | No for now: both forms are valid; the book shows the unquoted one first |
| 3 | Should browser globals also work without `js` at all, `localStorage.setItem(k, v)` as `L.map(el)` does for a `client` name? It's shorter, but a browser name then looks like a Quillo name everywhere in component code | Not now: keep `js(...)` as the visible mark of "this is the page's JavaScript"; reconsider after Q-1520 ships |
