# Feedback: `quillo check`: a page state read where no page is made, and addresses and routes no request reaches

| | |
|---|---|
| App | None: the user's requests of 2026-12-08, "quillo check should also check if component accessing page state can actually access the state" and "Check unreachable route as well by typos and types"; small programs written for them (feedback/repros/Q-1790..Q-1796) |
| Quillo | 0.8.27 (`13c1c2d`) |
| Model | Claude (Opus 5.5, `claude-opus-5-5`), one session, no subagents |
| Tested with | `quillo check`, `quillo run` and `quillo run --no-check` (what each refused program does when run), `quillo mcp` over stdin, curl; `quillo check` old against new on 2,690 `.qwe` files (the website, the plugin catalog, the kit, the starter, the examples, the repros), and on 2,719 after Q-1794..Q-1796; `quillo run --no-check` and curl for what the server answers each link, form and route |

Numbers Q-1790 to Q-1809 are this report's; it uses Q-1790 to Q-1797. Q-1790 to Q-1792 and Q-1794 to Q-1796 are fixed on branch `feedback113`, tested by `tests/feedback113.rs`; Q-1793 is fixed too; Q-1797 is closed without a change to Quillo (the user, 2026-12-24).

A page state (`state cart = []` at the top) is one visitor's page's. Where a component can reach one, it can: in the browser, each page carries every page state its components read, through functions, other files, views and handlers alike (measured: `<ViaFn/>`, `<ViaOtherFile/>`, `<ViaHandler/>` and a component that only sets one each got theirs in the page's `.g`). On the server, `quillo check` already refused a `server fn` that read one, itself or through a function or a component it shows. Every other place that runs with no page passed the check and failed when it ran.

## Q-1790: code that runs for no page read a page state, and `quillo check` said nothing (MEDIUM)

| Kind | Detected by | Attempts |
|---|---|---|
| loud (at run time, not at check) | `quillo check` against `quillo run` | 1 |

```quillo
state cart = []

component Badge() {
    <span>{len(cart)}</span>
}

fn tick() { print(str(<Badge/>)) }
every(1000, tick)                                   // fails each second
let n = len(cart)                                   // stops quillo run at its start
ready("cart", () => len(cart) == 0)                 // /_quillo/ready answers 503, no log line
channel.on("room", (msg, peer) => { print(msg) }, { join: (peer) => len(cart) == 0 })

route GET / = <html><body><Badge/></body></html>
```

Measured on 0.8.27: `quillo check` says `ok`. `quillo run` stops at once with `` `cart` is the page's state, and this runs for no page `` (line 9). Without that line, it starts, and the log gets `quillo: error: every(1000, tick) (b.qwe:22): b.qwe:4: ... in Badge, called at b.qwe:20, in tick` each second, and so on for each of `every`, `schedule`, `udp.listen` and `channel.on` (handler, `join`, `leave`), directly, through a function (`schedule("5m", () => print(reads()))`) or through a component the code shows. A `ready` check that failed made `/_quillo/ready` answer 503 `{"ready":false}` with nothing in the log, which reads as the program not being ready rather than as a mistake.

**Fixed:** the check reads, for each statement at the top: the code it runs as the program loads (not a lambda it only keeps: `let pick = () => cart` runs where it is called), and the functions it gives `every`, `schedule`, `ready`, `udp.listen` and `channel.on` (its `join` and `leave` options too). Each page state read or set there, or reached through a function or a component (the call graph `server fn`s were already checked with), is an error at its line:

```
main.qwe:9: error: `cart` is the page's state, and the top level runs for no page as the program loads: read it in a route, a component or another page state's initializer
main.qwe:8: error: `cart` is the page's state, and `every`'s function `tick` runs for no page (it reads it through `Badge`): keep what it needs in a `let` or the database
main.qwe:11: error: `cart` is the page's state, and `channel.on`'s `join` runs for no page: have the page send what it needs, or keep it in a `let` or the database
```

Each state is said once for each place; a `server fn` given to `every` is said once, as a `server fn`; a name the code binds (a parameter, a `let`) is its own; a program's own `every` (one that hides the builtin) is not read as the builtin; a component's `every` is the browser's and is not looked at. `tests/feedback113.rs` checks each form, and runs three of them with `--no-check` to show the error is what running them meets.

| Impact | |
|---|---|
| **Functionality** | A program that reads a page state where no page is made no longer starts: `quillo check` and `quillo run` stop on it. Each such read failed whenever it ran, so no working code changes. |
| **User** | The developer is told at the line, with the function or component it goes through and what to do, before the program runs, in place of an error each tick in the log or a health check that says "not ready". |
| **Requests** | No change. |
| **Security** | No change. |

**Recommendation:** keep it an error, as the `server fn` rule is (the user's choice of 2026-11-15, FEEDBACK68): the code cannot work. Not followed: options given through a variable (`channel.on("r", f, opts)`), and a function passed as a value other than to these builtins.

## Q-1791: a `fn mcp` tool that reads a page state answered `internal error` (MEDIUM)

| Kind | Detected by | Attempts |
|---|---|---|
| loud (at run time, to the AI client) | `quillo mcp` over stdin | 1 |

```quillo
state cart = []

/// How many items are in the cart.
fn mcp cart_size() -> int {
    return len(cart)
}
```

Measured: `quillo check` said `ok`; a `tools/call` of `cart_size` answered `{"content":[{"type":"text","text":"internal error"}],"isError":true}`, and stderr said `` error in tool `cart_size`: m.qwe:5: `cart` is the page's state, and this runs for no page ``. A tool's call comes to `/_quillo/mcp`, one of Quillo's own addresses, which have no page. A `server fn mcp` was refused already, as a `server fn`.

**Fixed:** `` `cart` is the page's state, and tool `cart_size` (`fn mcp`) runs for no page when an AI client calls it: pass it as an argument ``, read through its calls as a `server fn`'s are.

| Impact | |
|---|---|
| **Functionality** | Such a tool is refused at check, as a `server fn` is. It always failed when a client called it. |
| **User** | The developer learns it before an AI client gets `internal error`. |
| **Requests** | No change. |
| **Security** | No change. |

**Recommendation:** as done.

## Q-1792: a component's handler was counted as what it does when drawn (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| loud (a working program refused) | `quillo check` against `quillo run` | 1 |

```quillo
state cart = []

component Clear() {
    <button onclick={() => { cart = [] }}>clear</button>
}

server fn clear_html() { return str(<Clear/>) }
```

Measured on 0.8.27: `` error: `cart` is the page's state, and server fn `clear_html` runs for no page (it sets it through `Clear`) ``, so `quillo run` refused it; the same component rendered by a tick (`print(str(<Clear/>))`) runs and prints `<button>clear</button>`. The call graph took every function written in a component as its code, its handlers too, which run in the browser. Found when Q-1790's first build refused that tick.

**Fixed:** for code that runs for no page, a component reads and calls what it runs as it is drawn: its body and the functions it runs then (`map`'s), each with the names bound around it, and not its handlers, `@mount` or what `every`, `channel.open`, `listen`, `run_after` and `receive` are given there (`each_later`, as the debugger and the check's other rules tell them). A `map` lambda that reads `cart` still makes `<Rows/>` an error under a tick and in a `server fn` (tested, and run: it fails as said). The walk into nested lambdas guards its stack (`stack::maybe_grow` every 8th level), tested as deep as the parser allows on a 512 KB thread, in release and debug.

| Impact | |
|---|---|
| **Functionality** | A `server fn` or tick that renders a component whose handlers alone touch a page state now passes the check, and runs as it always could. |
| **User** | No error where there is no mistake. |
| **Requests** | No change. |
| **Security** | No change: what is refused still is wherever the server runs it. |

**Recommendation:** as done. Still counted: a handler kept in a component's `let` (`let clear = () => { cart = [] }`, then `onclick={clear}`), which the browser's compiler tells apart (`called_at_draw`) and this does not; as before 0.8.28 for a `server fn`.

## Q-1793: a program nested as deep as the parser takes overflowed 512 KiB in a debug build (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| crash (debug builds only) | `cargo test --test security` (debug) on macOS; then each shape alone, in its own process | 2 |

`source_nested_as_deep_as_allowed_runs_and_checks_on_a_small_stack` aborted with `thread '<unknown>' has overflowed its stack` in a debug build on this Mac (arm64), on `main` (`13c1c2d`) as on this branch. CI runs the tests in a debug build on Linux and passed it, and release builds passed it here. Run one shape and one step at a time (each in a process of its own, so one abort does not hide the rest), on a 512 KiB thread in debug, two failed, and macOS's crash reports named the code:

- `index`, `[[...1...]][0][0]...` 256 deep, which parsed and checked but overflowed as it ran: `client::each_free`, the walk of an expression with the names bound around it, which `quillo check` and the page's client code both use, had no guard on its stack.
- A route's query pattern of records 256 deep (`? { q: { a: { a: ... } } }`, found while testing Q-1796), which overflowed as it was parsed: the route's query and request patterns were copied (`Pattern`'s derived `Clone`) only to look at them together for a name bound twice.

**Fixed:** `each_free` takes the depth through its helpers (`free_stmts`, `free_fn_at`, `free_html`, `free_pattern`) and goes on more stack every 8th level when this one runs low (`crate::stack::maybe_grow`). A thread-local counter first did it, and cost 0.27% of checking the website; passed down, the cost is within noise (`quillo check`, instructions, min of 7 interleaved: the website +0.01%, the starter's SPA +0.06%, the kit's gallery +0.08%). The route's patterns are moved in and back out, not copied. Every shape now reaches the parser's limit in a debug build, parsed, checked and run; `tests/security.rs` passes in debug on macOS (33 of 33), and `tests/feedback113.rs` takes record query patterns to the parser's limit (it went to 200 before).

| Impact | |
|---|---|
| **Functionality** | No change in release builds; a debug build no longer aborts on such programs. |
| **User** | No change; a developer's debug test run on a Mac passes. |
| **Requests** | No change: `each_free` runs as a program is loaded and checked, not per request. |
| **Security** | Bounded recursion holds where it did not in debug builds (AGENTS.md: a recursive walk guards its stack). |

**Recommendation:** none further; any new recursive walk takes its depth and guards it.

## Q-1794: an `src` or a form's `action` to an address no route answers, and `quillo check` said nothing (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| silent (a 404 or 405 in the browser) | `quillo check` against `quillo run --no-check` and curl | 1 |

```quillo
fn home() {
    return <html><body>
        <img src="/logo.pnj" alt="Logo"/>                               // 404
        <form method="post" action="/sav"><button>Save</button></form>   // 404
        <form action="/save"><button>Save</button></form>                // 405: sent with GET
        <iframe src={"/ab" + "out"}></iframe>                            // 404
    </body></html>
}
route GET / = home()
route GET /logo.png = file("logo.png")
route POST /save = "saved"
route GET /abuot = "about"
```

Measured on 0.8.27: `quillo check` says `ok`, and the server answers `/logo.pnj` 404, `POST /sav` 404, `GET /save` 405, `/about` 404. The check read `href` (on any element), `redirect` and `navigate` as links since FEEDBACK79 (Q-1251), but not `src`, which the browser asks for as the page loads, nor a form's `action`, and it read only a text written in one piece.

**Fixed:** an element's `src` on `img`, `script`, `iframe`, `source`, `video`, `audio`, `embed`, `track` and `input` is read as a link asked for with `GET`, and a form's `action` as one sent with its method (`POST` for `method="post"`, `GET` otherwise; not `method="dialog"`, a method that is not written out, or a form with a submit handler, a spread or a button's own `formaction` or `formmethod`). A text joined of written parts with `+` is read whole. Each says what the browser gets, with the nearest route:

```
main.qwe:12: warning: no route answers `/logo.pnj`, so this `src` is a 404 (did you mean `/logo.png`?)
main.qwe:13: warning: no route answers `/sav`, so this form ends at a 404 (did you mean `/save`?)
main.qwe:14: warning: only `POST /save` answers `/save`, and this form sends GET, so it gets a 405
```

On 2,719 real `.qwe` files it found four such places: the Q-1019 repro's `<img src="/logo.png">`, and three demo forms in the component kit's gallery (`/notifications`, `/reviews/helpful` twice) that post to routes the gallery does not have. A fourth, `<form method="post" action="/cart" @submit={(e) => { e.preventDefault() }}>`, was said at first and is not now: a form with a submit handler (`@submit`, `onsubmit`), a spread, or a button with its own `formaction` or `formmethod` does not go where its `action` and `method` say, so it is not judged (found in review). Four existing tests' programs did the same and asserted no warning: `tests/programs/f45_valid.qwe` (`<img src="/a.png">`), `feedback46`'s form to `/x`, and two Q-1019 tests in `feedback72_81_check2` (`/logo.png`, `/a.png` to `/d.png`); each was given the route it lacked, and its assertion is unchanged.

| Impact | |
|---|---|
| **Functionality** | New warnings only; nothing that ran stops running. |
| **User** | A misspelt image, script or form address is said at its line with the route meant, before a visitor meets a broken image or a 404 after submitting a form. |
| **Requests** | No change. |
| **Security** | No change. |

**Recommendation:** keep these warnings, as links' are: a program may be served behind a proxy that answers some addresses, so they cannot be errors.

## Q-1795: a link whose query its route refuses with a 400, and `quillo check` said nothing (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| silent (a 400 in the browser) | `quillo check` against `quillo run --no-check` and curl | 1 |

```quillo
route GET / = <html><body>
    <a href="/search?page=abc">next</a>       // 400
    <a href="/search?q=kites">kites</a>       // 400: no `page`
    {false ? <p/> : redirect("/day?when=tomorrow")}
</body></html>
route GET /search ? { page: int } = `page ${page}`
route GET /day ? { when: date } = `${when}`
```

Measured on 0.8.27: `quillo check` says `ok`; the server answers each with 400. A link was matched to its route by its path alone.

**Fixed:** a link, `src`, `navigate` or redirect written out whole is held to its route's query pattern as the server holds a request to it (`interp::coerce`, so `05`, `+5` and ` 5` are refused as `int` there too): a field of one type with no default that the query lacks, and a value none of its types takes. A field of several types left out (`int | null`, which the server also answers 400) is not judged, so the check says less than the server, never more. A bare `?on` is `true` for `bool`; a name given twice, a list, a pattern of any other shape, and a form (whose query is its fields) are not judged. A route of that path whose pattern the query matches is not warned of, nor one with no pattern.

```
main.qwe:10: warning: `GET /search` takes `page` as int, and this link gives `page=abc`, so it gets a 400
main.qwe:11: warning: `GET /search` needs `page` (int), and this link has none, so it gets a 400
```

`tests/feedback113.rs` runs every case it says and every case it is quiet about through `quillo run --no-check` and compares the status the server answers.

| Impact | |
|---|---|
| **Functionality** | New warnings only. |
| **User** | A link with a value its route cannot read is said at its line, with the type expected, in place of a 400 page. |
| **Requests** | No change. |
| **Security** | No change. |

**Recommendation:** keep it to queries written out whole; a template's values are not known until the page is drawn.

## Q-1796: a route never reached because an earlier one's type or query pattern takes it, and `quillo check` said nothing (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| silent (the later route never answers) | `quillo check` against `quillo run --no-check` and curl | 1 |

```quillo
route GET /item/:x(str) = `text ${x}`
route GET /item/:id(int) = `number ${id}`        // never: /item/5 is "text 5"
route GET /price/:p(float) = `float ${p}`
route GET /price/:n(int) = `int ${n}`            // never: /price/5 is "float 5"
route GET /find ? { q: str } = `first ${q}`
route GET /find ? { q: str } = `second ${q}`     // never
```

Measured on 0.8.27: `quillo check` warned only where the earlier route had no pattern and its typed parameters had the same type as the later one's (`/item/:x` before `/item/:id(int)` was said). The server takes the first route that matches, so each later route above never answers.

**Fixed:** a typed parameter covers another where its type takes all the text the other's does: `str` takes any piece, `float`, `num` and `dec` take every `int`, and `float` and `num` each other's (`check::type_covers`, which a test holds to `interp::coerce` on 44 texts at each type's edges). An earlier route with a query pattern covers a later one with the same pattern (with no defaults), as a request the first refuses goes on to the next. The message is the one routes already had:

```
main.qwe:11: warning: this route is never reached: `GET /item/:x(str)` (line 10) takes every request it would
```

Each route is now held only against the earlier routes that can take its first piece (the same word, or a parameter, a rest or nothing), and the one named is still the first of all. Holding it against every earlier route, with query patterns now compared, made checking a program of 2,000 routes 3.4% slower; with the index it takes 34% fewer instructions than before this change (`quillo check` of 2,000 routes: 308,938,690 to 203,309,343 instructions; the website: 7,930,356,695 to 7,929,547,860).

| Impact | |
|---|---|
| **Functionality** | New warnings only. |
| **User** | A route that a typed or patterned route before it always takes is said, with the line of the one that takes it. |
| **Requests** | No change. |
| **Security** | No change. |

**Recommendation:** keep "never reached" a warning: the earlier route's body may answer null to pass a request on only with middleware, which this rule already leaves out.

## Q-1797: `quillo` takes 1 to 2 s to start on a managed Windows laptop (LOW, closed)

| Kind | Detected by | Attempts |
|---|---|---|
| slow (every start, not the REPL alone) | the user, on a company Windows laptop in PowerShell; timed there, in the Windows 11 VM, on a GitHub Windows runner and on Linux | 1 |

The user's report, 2026-12-08: "Quillo repl in windows takes to long to start". Measured with the 0.8.27 release (`13c1c2d`):

| Where | `quillo --version` | `quillo repl`, `1+1` piped in | for comparison |
|---|---:|---:|---|
| the user's laptop, quillo.exe in a OneDrive folder | 1,903 ms | 1,944 ms | curl.exe 84 ms |
| the same laptop, quillo.exe copied to `C:\quillo` | 1,120 to 1,210 ms (3,087 the first time) | | `Unblock-File` changed nothing: the file had no download mark |
| GitHub's Windows Server 2025 runner (Defender off), median of 10 | 10.1 ms | 10.8 ms | curl.exe 8.9 ms; an unsigned tiny program 4.6 ms, an unsigned 47 MB one 5.3 ms |
| the Windows 11 VM on this Mac (x64 under emulation, Defender on) | 86 to 170 ms | 115 to 270 ms | curl.exe 52 to 67 ms |
| CentOS 7 (kernel 3.10), median of 10 | 3.2 ms | about 2.8 ms (5.1 through `sh -c`, which alone takes 2.3) | curl 3.8 ms |
| macOS (M-series) | under 10 ms | under 10 ms | |

The REPL adds under 1 ms to `--version`, which does almost nothing in Quillo, and quillo.exe imports only Windows' own DLLs. So the time is spent before Quillo runs, on that laptop: about 0.7 s from running out of a OneDrive folder, and about 1 s more on every start that a clean Windows machine does not have. curl.exe there is signed; quillo.exe is not.

**Closed, 2026-12-24 (the user):** running Quillo from a synced cloud folder is not a case to support, and the Windows downloads stay unsigned. The install guide says to keep `quillo.exe` out of such a folder and what security software may add. The other second on that laptop was never explained: the timings asked for below were never reported.

As it stood before: the user was timing the runner's two unsigned programs (`hello.exe`, 130 KB, and `big.exe`, 47 MB, from run 48041582908 on branch `windows-measure2`, which is deleted after) on the laptop. If the tiny one is as slow, the laptop's security software holds every unsigned program; if only the large ones are, the scan grows with size.

| Impact | |
|---|---|
| **Functionality** | No change: Quillo runs, late. |
| **User** | 1 to 2 s before every `quillo` command on such a machine (the REPL, `run`, `check`), where a lesson types them over and over. |
| **Requests** | No change once a server runs. |
| **Security** | Signing would let Windows and company tools check who built the binary. |

**Recommendation:** say in the install guide to keep `quillo.exe` out of a synced folder (OneDrive), at no cost; and, if the tiny unsigned program is slow on the laptop too, sign the Windows releases (Azure Trusted Signing, about $10 a month, or SignPath, free for open source). Decided: the first is done, and the releases are not signed.
