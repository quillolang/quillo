# FEEDBACK95: the data and execution side under attack, checked from the user guide alone

Date: 2026-11-29
Binary: `quillo 0.8.16 (ef8ebd5, 2026-11-29)`, `target/release/quillo` as built at 21:06, macOS
(Darwin 25.6, arm64). (FEEDBACK93 ran earlier the same day on 0.8.15, `713cc28`.)

FEEDBACK93 checked the network protocols and FEEDBACK94 the surface a visitor reaches
(files, redirects, cookies, uploads). This report goes behind that: the database calls,
the wall between tenants, the sandbox for scripts from users, idempotent requests, what a
request may cost, and what a `--watch` server gives away.

## How this was done

The only reference was `USERGUIDE.md`. No source file, test, example or earlier report was
opened. Three programs were written from the guide and attacked with `curl 8.23`, `nc` and
Python scripts:

- a multi-tenant program (`tenant_from("example.com")`, `db.open("data/{tenant}.db")`) with
  two tenants, `acme` and `evil`, each holding a secret row; it has routes that bind their
  values, and two written carelessly on purpose, with SQL made from text (which `quillo
  check` warns about, by name: "SQL injection");
- a three-route program with one slow query;
- a small program run under `--watch`.

SQLite only. Findings are numbered `F95-n` and carry no `Q-` number, as before.

## Result

Bound values, tenants' hosts and sessions, the script sandbox, regular expressions,
recursion, JSON nesting and idempotent requests all held. Two findings matter, and both are
about SQLite: what one slow statement does to the server, and where a statement may open
files.

| # | Severity | Area | Finding |
|---|---|---|---|
| F95-1 | MEDIUM | SQLite | A slow query stops every request, and nothing ends it, `--max-compute` included |
| F95-2 | MEDIUM | SQLite, tenants | SQL can `attach` another tenant's database, and make files outside the program's folder |
| F95-3 | LOW | tenants | `new_tenant` with a name that cannot be one is a 500; the guide's signup example does that for `ACME` |
| F95-4 | LOW | the guide | `--allowed-hosts` is not in the options table |
| F95-5 | LOW | the guide | The first paragraph of Concurrency says a database query never holds the loop |

---

## F95-1 (MEDIUM): one slow SQLite query stops the server, and nothing ends it

```quillo
db.open("t.db")
route GET /slowq ? { n: int = 60000000 } with db =
    db.one("select count(*) as c from (with recursive c(x) as (select 1 union all select x+1 from c where x < ?) select x from c)", n)
route GET /fast = "ok"                      // no database
route GET /nap with time { sleep(3000); "woke" }
```

| While this runs | `GET /fast` takes |
|---|---|
| nothing | 0.0003 s |
| `/nap` (`sleep(3000)`) | 0.0004 s |
| `/slowq` (3.6 s) | **3.1 s** |
| `/slowq`, server started with `--max-compute 1s` | **3.1 s**; the query runs its full 3.6 s and answers 200 |

The guide does say this, in the SQLite notes: "its queries run under the interpreter's
lock, on the loop's thread: a SQLite query holds up the other requests of its instance
while it runs", and "A query has no limit from Quillo: give the database one", with
PostgreSQL's `statement_timeout` as the way. SQLite has no such setting a program can
reach, and `--max-compute`, which the guide offers as the limit on a request that holds
the loop, does not count a query's time. So for the default database there is no limit to
set.

What a visitor needs is any route whose query time grows with what they send: a search
with `like '%...%'` over a large table, a report over a date range, a sort without an
index. The 3.6 s here is a stand-in; the same statement with a larger `n` held the server
for as long as it ran, and the answer of an 800 MB text value was built in memory with no
complaint (the process reached 634 MB).

| Impact | |
|---|---|
| Functionality | None while queries are fast |
| User | Every page of the site waits behind one visitor's slow search |
| Requests | The whole instance answers nothing for the length of the query; a few requests in a row keep it so |
| Security | Denial of service by anyone who can reach a query whose cost they control; no injection needed |

Not tested: PostgreSQL and MySQL, which the guide says wait elsewhere; `--instances`, under
which one instance would be held, not all.

Recommendation: have `--max-compute` cover a SQLite statement (SQLite can be interrupted
from a progress callback), ending it with the same 500 and line in the log; and log a
statement that held the loop for long, as "an instance computing for 5 s" is logged.

Question: should a SQLite query that passes `--max-compute` be ended, or should SQLite get
a limit of its own (for example `?statement_timeout=5s` in `db.open`)?

## F95-2 (MEDIUM): SQL can attach another tenant's database, and write outside the folder

Everything a program does to files is held inside its folder: `write_file`, `save_upload`,
`files()`. SQLite's own file statements are not, unless a `quillo.confirmed` is in force.
These went through the carelessly written routes of tenant `acme`
(`db.exec(...)` of text with a visitor's value in it; `db.exec` of text alone runs every
statement in it, as the guide says):

| Statement sent to tenant `acme` | Result |
|---|---|
| `attach database 'data/evil.db' as e` | done |
| then `select body from e.notes` | **`secret of evil`** |
| then `insert into e.notes ... 'planted by acme'` | **written; tenant `evil` now shows the row** |
| `attach database '/…/scratchpad/escaped.db' as out; create table out.t(x); insert …` | **a new file outside the program's folder** |
| `vacuum into '/…/scratchpad/dump-outside.db'` | **a full copy of the tenant's database outside the folder** |
| `attach database 'newfile.qwe' as nf; create table nf.t(x)` | a new file with a `.qwe` name (a SQLite file, not a program) |
| `attach database '.env'`, `'main.qwe'`, `'.quillo/x.db'` | refused, each with its reason |
| `select load_extension('/tmp/x')` | `not authorized` |
| `select readfile('.env')`, `writefile(...)` | no such function |
| a second statement in `db.query` | refused (`the SQL has more than one statement`) |

The attachment stays on the connection: it was there in every later request of tenant
`acme` (six of six asked), for any visitor, until the server restarted. A request for
tenant `evil` did not see it, so connections are per tenant as the guide says.

The guide promises each tenant "its own data", that "connections are never shared between
tenants", and that live updates, channels and sessions stay inside a tenant. Those all
held. This is the one path found from one tenant's request into another tenant's rows, and
it needs SQL the program did not write: an injection (which `check` warns about), or a
feature that runs a customer's own SQL, such as a report builder.

| Impact | |
|---|---|
| Functionality | None for a program that binds its values |
| User | One customer's data read and changed from another customer's site |
| Requests | None |
| Security | An injection in one tenant becomes a breach of all of them; SQL can also drop database files anywhere the process may write, and copy a database to a place that is served or shared |

Recommendation:

- Refuse `attach` and `vacuum into` of a path outside the program's folder (and
  `--allow-path`), always, as `save_upload` is refused; today that needs `quillo.confirmed`.
- With a database per tenant, refuse attaching a file that is another tenant's database.
- Consider refusing `attach` on a tenant's connection unless the program asks for it, and
  dropping what a request attached when the request ends.

Question: is `attach` across tenants something any program should be able to do from a
request, or only from code that runs for no tenant (a job, `with_tenant`)?

---

## Low

**F95-3: `new_tenant` and a bad name.** The guide's signup route is

```quillo
let made = new_tenant(name, () => ...)
if is_err(made) { reply 409 "That name is taken" }
```

and says `new_tenant` "gives an error when that tenant exists". A name that cannot be a
tenant's is not an error value but a runtime error: `ACME`, `a.b`, `-x`, `x y`, an empty
name, 64 letters and `../outside/x` all answer `500 internal error`, with
`` `new_tenant`: "ACME" cannot be a tenant's name (lowercase letters, digits, - and _) `` in
the log. Nothing is made, and no file appears outside `data/`. The form's `pattern` is the
browser's check, which a visitor can skip. Impacts: functionality, the guide's example
answers 500 to a mistyped name; user, an error page instead of "choose another name";
requests, security: none. Recommendation: an error value, as for a taken name, or a check
in the guide's example.

**F95-4: `--allowed-hosts`.** A `--watch` server answers a request whose `Host` is not
localhost or an address with `421`: "this server, run with --watch, answers localhost and
addresses; name another host with --allowed-hosts". That stops a page on another site from
reading a development server through a name it points at 127.0.0.1, and it works. The
option is named once in the guide, in passing, and is not in the table of `quillo run`'s
options, so someone who opens their dev server through a tunnel or a `.local` name meets
the 421 with nowhere to read about it.

**F95-5: the Concurrency section's first paragraph.** It says: "a database query, `http.*`
or `sleep` pauses it, the waiting is done elsewhere ... and the loop answers other requests
meanwhile." For SQLite, the default, the same guide says the opposite 900 lines earlier and
100 lines later (F95-1). The first paragraph is the one people read.

---

## What held

- **Bound values.** `?` and `:name` took `' or '1'='1`, a stacked `drop table`, a `union`
  on `sqlite_master`, a NUL, `?` and `:q` as plain text: no rows, no error. A `like` of
  5,000 `%` signs answered at once.
- **The checker.** Both careless routes got ``SQL built from values: a value containing a
  quote can change the query (SQL injection)``, and the `GET` that writes got its warning.
- **Tenants by host.** `ACME.example.com`, a trailing dot and a port all name `acme`.
  `a.acme.example.com`, `acme.example.com.evil.net`, `acmeexample.com`, `..example.com` and
  an encoded `acme%2f..%2fevil` name no tenant. `acme@evil.example.com` and two hosts in
  one header are 400. A tenant that was never made opens nothing (`there is no tenant
  "nosuch"`), and no file is made for it.
- **Sessions across tenants.** A session cookie set on `acme` is no session on `evil` or
  on the bare domain.
- **Scripts from users.** `env`, `read_file`, `db`, `http`, `session`, `tenant`, `json`,
  `print`, `sleep`, `now`, `crypto`, `platform`, `args`, `run_script` and `check_program`
  are each refused by name; the program's own functions and globals are unknown to a
  script; `"X".env` is no field. `while true`, a function that calls itself through its
  own argument, 300 nested brackets, a 4.5 MB source and `repeat("x", 100000000)` each end
  in under 25 ms with an error value. A function passed in `vars` runs.
- **Regular expressions from a visitor.** `(a+)+$`, `(a|aa)+$`, `(.*a){25}$` and 500
  copies of `(a*)*` against 5,000 to 30,000 letters each answer in about a millisecond.
  Counts that multiply into a huge pattern (`(a{1000}){1000}`), look-around and
  back-references are refused when the pattern is read.
- **Recursion and nesting.** A function that calls itself without end is a 500 in 12 ms,
  the server unharmed. JSON nested 200 to 3,000,000 deep is refused (`it nests more than
  128 deep`) in at most 11 ms.
- **Idempotent requests.** The same key again replays the answer. Another body is 422.
  Another user's session, no session, and an `Authorization` header in place of the session
  each get 409 with nothing run and nothing shown. The same key on another tenant runs
  there on its own. A key with spaces or quotes, an empty one and one of 20,000 characters
  are 400. Twenty requests at once with one key gave twenty identical answers and one row.
- **`--watch`.** Its error page gives the file, line and message, not the source or the
  settings. A request with a foreign `Host` gets 421 on every address, the error page
  included. The reload socket refuses another origin. Source paths under `/_quillo/src/`
  with `..` are 404.

## Status (0.8.17)

Assigned `Q-1460`–`Q-1462` in `feedback/INDEX.md`. Findings `F95-1`–`F95-5` resolved in `0.8.17` (`src/db.rs`, `src/builtins.rs`, `USERGUIDE.md`, `book/`) and covered in `tests/feedback93_95.rs`.

## Not tested

- PostgreSQL and MySQL: every database test here ran on SQLite.
- `quillo.confirmed`, under which the guide says `attach` and `vacuum into` are held.
- `--instances` and `--split`, where F95-1 would hold one instance or one service.
- `check_program` with hostile code, `db.migrate` with hostile files, plugins.
- The MCP door, services' signed calls, `--watch` reached through `--allowed-hosts`.
- Memory: `--max-memory` was not set in any run, so its limits were not tried.
