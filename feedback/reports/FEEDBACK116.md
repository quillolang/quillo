# Feedback from studying a `--secure` option that enforces Quillo's security measures

| | |
|---|---|
| App | None: a study done at the user's request, 2026-12-09: "study how we can implement `--secure` param to enforce security measure, including form that handles money that does not use idempotent". Five small probe programs, kept as the repros of Q-1850 to Q-1854 |
| Quillo | `quillo 0.8.27 (7b229f2, 2026-12-09)`, the release build in `target/release`, on branch `feedback114-table` |
| Model | Claude (Fable 5.2, `claude-fable-5-2`) |
| Tested with | `quillo check` and `quillo run` on the probes (curl: each form and `server fn` sent twice, the rows counted); `quillo check` on the 13 programs of `app/` that have a `main.qwe`, their warnings counted by kind; `grep` counts of the write doors in `app/`; `node feedback/run.mjs Q-1850 Q-1851 Q-1852 Q-1853 Q-1854` (5 open). Read: the guide (Checking, The policy, Idempotent requests, Money, Cookies and sessions, `quillo confirm`), `src/check.rs` (how a warning is made, what the checker knows of writes and `idempotent`), `src/policy.rs` (`[run]`), `src/main.rs` (the options) |
| Q-range | Q-1850 to Q-1869 is this report's block, after FEEDBACK115's Q-1830 to Q-1849. It uses Q-1850 to Q-1854 |

This is a report only. No source was changed and nothing is built. Five repros are saved in
`feedback/repros/` and all are open on 7b229f2. `feedback/INDEX.md` is not changed, as for
the earlier studies; `run.mjs --update` was not run. The plugin catalog was searched: it has
"Security headers", "Content-Security-Policy", "CSRF tokens" and "Rate limits" plugins, so
this study proposes no builtin for those four. Earlier decisions were searched
(`.git/wip/*/DECISIONS.md`, `CHANGELOG.md`, the reports): none speaks of `--secure` or of
warnings as errors.

Note on the gate: `main` (7430efc) is ahead of the last release (0.8.27, 13c1c2d) and the
`table` layer is unmerged. This study touches no code, as FEEDBACK113 to 115 did not; its
fixes should wait for the gate.

## The answer

**`--secure` can be built from parts Quillo already has. It needs one new check (money
doors), one fix to an existing warning, and a mark on each security warning.** Today nothing
turns a security warning into a stop: `quillo check` prints it and exits 0, and `quillo run`
starts.

The money case, measured on 7b229f2:

| Probe | `quillo check` | Sent twice | Rows |
|---|---|---|---|
| A plain form posts `amount: dec` to a route that inserts, no `idempotent` | ok, no warning | 303, 303 | **2** |
| The same route answers with `idempotent(...)`, the form has no `idempotent` attribute | ok, no warning | 303, 303 | **2** |
| A `server fn charge(to: str, price: money)` that inserts, no `idempotent` | ok, no warning | 200, 200 | **2** |
| The form with `<form method="post" idempotent>` and the route with `idempotent(...)` (the guide's example) | ok | 303, 303 (the second replayed) | 1 |

### What `--secure` would be

One switch with three parts. Each part enforces at a place Quillo already controls.

| Part | When | What it does | Built on |
|---|---|---|---|
| 1. Check | `quillo check --secure`, and the check `quillo run --secure` makes | each **security** warning is an error; the money rule (Q-1850, Q-1851) is one of them | `Severity` in `src/check.rs`; the `--strict-null` plumbing (`Options`) |
| 2. Start | `quillo run`, `fcgi`, `mcp --serve`, `build --binary` with `--secure` | the start is refused (exit 2) when it is open and weak: see the table below | the `[run]` off switches and forced values of `src/policy.rs` |
| 3. Run | each request | `idempotent` on a money door acts as `{ required: true }`: a request with no key is a 400, not a second payment | `src/idempotency.rs`, which has `required` already |

**Where it is said.** Two places, the same meaning:

- `--secure` on the command line, for `check`, `run`, `fcgi`, `mcp`, `build`.
- `[run] secure = true` in a policy file. This is a forced value, as `check = true` is: no
  later layer and no command line can turn it off. In `quillo.policy` beside `main.qwe` it is
  committed, so CI's `quillo check`, the editor and every deploy hold the program to it. In
  the host's layers a provider holds every account to it.

The policy form matters more than the flag. A flag is forgotten in one systemd unit; a
committed line is not.

**Part 1: the warnings that become errors** (each exists today as a warning; read from
`src/check.rs`):

| Warning today | Risk |
|---|---|
| SQL built from values (`db.query`, `db.exec`, a helper that joins names) | SQL injection |
| an `http.*` host from a value | reaching this machine's network (SSRF) |
| `redirect` or a `location` header from a value | open redirect (needs Q-1853 fixed first) |
| `style` or `<style>` built from values | CSS injection |
| a group guards its routes but not the `server fn`s their pages call | a call around the guard |
| a `GET` route that writes and reads who the visitor is | a write by a link on another site |
| a visitor's answer with a `cache-control` a shared cache may keep | one visitor's page given to another |
| a `media.on` rule that never reads which stream is asked for | every stream opened by one rule |
| a page state from `env`, `read_file` or a `select *` row | a secret sent to the browser |
| a global written in a tenant's request (`one copy for every tenant`) | one tenant's data seen by another |
| a `key` or `client_secret` written out in the source | a secret in the repository |
| `idempotent` reaches `http.post` or another program, outside its transaction | a payment made twice at another site |
| **new:** a money door with no `idempotent` (Q-1850), a keyless form to an `idempotent` route (Q-1851) | a payment made twice here |

Warnings that are not about security (an unused variable, a 404 link, keyboard reach) stay
warnings under `--secure`.

**Part 2: the starts that are refused.** Each line is refused only under `--secure`:

| Start | Today (0.8.27) | Under `--secure` |
|---|---|---|
| no `QUILLO_SECRET`, in a program that uses sessions, tokens, push or services | starts without a word (measured, Q-1854) | refused, naming `QUILLO_SECRET` |
| `QUILLO_SECRET` shorter than 32 bytes | a warning | refused |
| `--watch`, `--watch=reload` | errors shown on pages | refused (`--reload` is allowed) |
| `--no-check` | no check | refused, as `[run] check = true` refuses it |
| `--plain-http`, or a `--host` beyond loopback with no `--https` and no `--trust-proxy` | cookies not `Secure`; plain HTTP to the network (measured, Q-1854) | refused |
| `--describe`, `--metrics` on a `--host` beyond loopback | anyone who reaches the server reads them (the guide, of `--metrics`; not run here) | refused unless the listener is loopback or a Unix socket |
| `--allow-path /` | every file is the program's | refused |
| no `quillo.confirmed` file | asked for only under a provider's layers (FEEDBACK83's decision) | refused: the file must be there and complete |

**Part 3** is one branch inside `idempotent`, run once per call of it. No other request pays
for it. This was read from the code, not measured: by the project's rule it must be measured
(old binary against new, `hbench`) before it merges.

### What `--secure` would not do

- It would not add headers. `x-content-type-options`, `x-frame-options` and `SameSite=Lax`
  are sent already (measured on the probe). A `content-security-policy` or HSTS is the
  program's choice (`site_headers`), and the catalog has plugins for them. A forced CSP breaks
  pages that load a CDN's script.
- It would not add rate limits. The catalog's "Rate limits" plugin does that.
- It would not read names. `amount`, `price` or `pay` in a function's name is text, not a
  boundary. The money rule reads types (below).

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-196 | A form sent twice runs twice. Fixed in FEEDBACK24 by `idempotent` and `<form idempotent>`; this study finds that nothing tells a developer who used neither (Q-1850) or only one of the two (Q-1851) | 1 |
| Q-1687 | Any `QUILLO_SECRET` was accepted. Fixed in 0.8.24 by a warning for a short one; a start with none still says nothing (Q-1854) | 1 |

## New issues

### Q-1850. A door that takes money and writes it needs no `idempotent`, and `quillo check` says nothing

| Kind | Detected by | Attempts |
|---|---|---|
| silent | run: the form and the `server fn` sent twice, rows counted | 1 |

A plain form posts an amount to a route that inserts a payment. A visitor who clicks twice,
or whose browser sends the form again after a timeout, pays twice. The same holds for a
`server fn` that takes `money`. `quillo check` says `ok` for both. Measured: two posts, 303
and 303, two rows; two calls of `charge`, `{"ok":"paid"}` twice, two rows.

```quillo
route POST /pay { form: { to: str, amount: dec } } = {
    db.exec("insert into payments (who, amount) values (?, ?)", to, str(amount))
    redirect("/")
}

server fn charge(to: str, price: money) = {
    db.exec("insert into payments (who, amount) values (?, ?)", to, str(price.amount))
    "paid"
}
```

Repro: `feedback/repros/Q-1850-a-door-that-takes-money-and-writes-needs-no-idempotent.qwe`.

**How the rule can tell a money door, from types and not from names.** The checker already
knows, for each route and `server fn`, whether it writes and whether it reaches `idempotent`
(`reach_all` in `src/check.rs`, built for Q-965 and Q-1392). A door is a money door when it
writes and one of these holds:

1. a parameter or a field of its body pattern is typed `money` or `dec`;
2. its code, or a function it calls, calls `money.*` or `dec(...)`;
3. it writes a declared table (`table payments: Payment`, FEEDBACK114) whose record has a
   `money` or `dec` field.

Counted in `app/` (13 programs, 307 write doors): none has a parameter typed `dec` or
`money`. The bank and the coop take `amount: str` and `cents: int` (21 doors named for money).
So case 1 alone finds 0 of them. Case 2 finds those that turn the text into money
(`money.of(amount, ...)`); a door that takes `cents: int` and never touches `money` or `dec`
is found only by case 3, once its table is declared. `idempotent` is used once in `app/`
(`app/coop/main.qwe:389`), and no form there has the `idempotent` attribute, of 36 forms that
post.

| Impact | |
|---|---|
| **Functionality** | With the rule: a money door with no `idempotent` is a warning from `quillo check`, and an error under `--secure`. Programs run as before without `--secure` |
| **User** | A developer is told at check time, with the door's name and the fix. A visitor is no longer charged twice by a second click in a program checked with `--secure` |
| **Requests** | No change without `--secure`. Under it (part 3), a money door's request with no key gets a 400 |
| **Security** | A payment made twice is a loss of money, and a replay an attacker on the path can cause on purpose. The rule closes it for the doors the types reach; a door that takes `cents: int` and writes with plain SQL stays unseen until its table is declared |

**Recommendation:** build the rule with cases 1 to 3, as a warning by default and an error
under `--secure`. Trade-off: `dec` is not always money (a weight, a rating), so some doors
will be named that hold none. The way out for those is `quillo confirm`, which writes the
door into `quillo.confirmed` (a new `not_money` list), reviewed in the commit like its other
answers; no comment in the source turns the rule off.

**Question 1:** should a `dec` count as money for this rule (wider, some false alarms,
answered once by `quillo confirm`), or only the `money` type and `money.*` calls (exact, and
it finds none of today's sample apps)?

**Answered (the user, 2026-12-11):** `dec` counts; a door that moves no money is answered once, in `quillo.confirmed`. **Fixed** on branch `feedback116` (e0cbee1, and 8e8f554 for the answer): `quillo confirm --not-money "POST /weigh"`. A plain `quillo confirm --yes` adds no such answer. In `app/` the rule names 24 doors.

### Q-1851. A form without the `idempotent` attribute posts to an `idempotent` route: no key is sent, and the route runs each time

| Kind | Detected by | Attempts |
|---|---|---|
| silent | run: the form posted twice, rows counted | 1 |

The developer did the server half: the route answers with `idempotent(...)`. The form is
written `<form method="post" action="/pay">`, without the attribute, so the page has no
`_idempotency_key` field (measured: none in the HTML). With no key, `idempotent` simply runs
its function, as the guide says. Two posts give two rows. `quillo check` says `ok`.

```quillo
<form method="post" action="/pay"> ... </form>

route POST /pay { form: { to: str, amount: dec } } = idempotent(() => {
    db.exec("insert into payments (who, amount) values (?, ?)", to, str(amount))
    redirect("/")
})
```

Repro: `feedback/repros/Q-1851-a-form-with-no-key-posts-to-an-idempotent-route.qwe`.

The checker already matches a form's `action` to its route by method (since 0.8.28, the 404
and 405 warnings), and it knows which routes answer with `idempotent`. The new warning joins
the two. This one needs no money type: a route written with `idempotent` and a form that
cannot send a key is a mistake in any program.

| Impact | |
|---|---|
| **Functionality** | With the warning: the form is named, with the fix (`add the idempotent attribute`). Under `--secure` it is an error |
| **User** | The developer learns that half the pair is missing. Today nothing shows it until a double charge |
| **Requests** | No change by the warning. Under `--secure`, part 3 answers a keyless request to a money door with 400, so a client outside the program's own pages (curl, another site's form) cannot skip the key either |
| **Security** | Without part 3 the key is optional, so anyone can replay a payment by leaving it out. With it the key is required where money is written |

**Recommendation:** add the warning for every program, not only under `--secure`: it has no
false alarm known to this study. Trade-off for part 3: an API client that sends no
`Idempotency-Key` today starts to get 400 from a money door once `--secure` is on; that is
the point of the switch, and the 400's text must name the header.

**Fixed** on branch `feedback116` (e0cbee1): a warning on the form's line, for every program; an error under `--secure`.

### Q-1852. No switch makes a security warning fail `quillo check` or stop a start

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | `quillo check --secure`; reading `src/check.rs` | 1 |

`quillo check --secure main.qwe` answers ``unknown option `--secure` for `check` `` (exit 2).
A program with SQL built from a visitor's text gets one warning, `ok`, and `quillo check` exits 0:

```quillo
route GET /find ? { q: str } = db.query("select body from notes where body like '%" + q + "%'")
```

```
main.qwe:10: warning: `db.query` with SQL built from values: a value containing a quote can change the query (SQL injection); ...
main.qwe: ok (1 route, 0 functions, 0 components), 1 warning
```

Repro: `feedback/repros/Q-1852-no-switch-makes-a-security-warning-stop-the-program.qwe`.

Read from the code: a `Diagnostic` has a file, a line, a severity and a message, and no kind.
106 places call `self.warn(...)`. Nothing can pick "the security ones" except by reading the
message's text, which the project's rule forbids. So the first slice is a mark, not a flag.

**How to build it, in slices:**

1. `Diagnostic` gets a `kind` (`Security` or none). The security warnings of the table in
   "The answer" are made by a new `warn_security(...)`. No message changes; no behaviour
   changes. Tests: each marked warning keeps its text and its line.
2. `Options::secure`. With it, `warn_security` makes an `Error` whose text ends `(--secure)`.
   `quillo check --secure` and the language server (when the policy says so) use it.
3. The money rule (Q-1850) and the form rule (Q-1851), as `warn_security`.
4. `[run] secure = true` in `src/policy.rs`, a forced value beside `check`; `--secure` on
   `run`, `fcgi`, `mcp`, `build` sets the same. `quillo policy` shows which file said it.
5. The start refusals of part 2, each naming the option or the variable and the file that
   asked for `secure`.
6. Part 3 in `src/idempotency.rs`, measured old against new.
7. `quillo confirm` learns the answers `--secure` may need (`not_money`), and the guide, the
   book, `CHANGELOG.md` and the website's guides get the new section.

| Impact | |
|---|---|
| **Functionality** | Without `--secure`: no change. With it: a program with a security warning does not pass `quillo check` and does not start |
| **User** | A developer or a provider says once, in a committed file, that the program must be clean. An AI model that writes a Quillo app gets an error it must fix, not a warning it may skip |
| **Requests** | No change, but part 3's 400 on a money door with no key |
| **Security** | The measures Quillo already knows become a gate. It adds no new protection to a program that already has no warnings |

**Recommendation:** build slices 1 to 7 in that order; slices 1 to 3 are useful alone
(`quillo check --secure` in CI). Trade-off: every later security warning must be precise
before it ships, since under `--secure` a false alarm stops a deploy (see Q-1853).

**Question 2:** should `quillo new` write `[run] secure = true` into the new program's
`quillo.policy`, so that new programs are secure by default and old ones opt in? The
alternative is opt-in for all.

**Answered (the user, 2026-12-11):** `quillo new` writes it; old programs opt in. **Fixed** on branch `feedback116`: slices 1 and 2 (5a0c78f), 4 (f0a30aa), 5 (b39fbe7), 6 (1356606) and 7 (8e8f554). Three warnings beyond the table of "The answer" are marked as security too: a table's name from a value (Q-1811), `file` with a request's path, an upload saved under the visitor's name. Part 3 was built wider than written here (confirmed by the user, 2026-12-11): a running server does not know which doors the check classed as money, so under `--secure` every `idempotent` that does not say `{ required: false }` refuses a request with no key.

### Q-1853. The open-redirect warning is given for the program's own helper that returns `local_path(...)`

| Kind | Detected by | Attempts |
|---|---|---|
| loud | `quillo check` on the 13 programs of `app/` | 1 |

The warning says: pass the target through `local_path(...) ?? "/"`. The bank does that, in
a helper, and is still warned:

```quillo
fn safe_next(next) -> str = local_path(next) ?? "/"
fn home_of(role: str) -> str = match role { "manager" => "/manpower", _ => "/me" }

route POST /sign-in { form: { next: str } } = redirect(safe_next(next))   // warning: open redirect
route POST /home { form: { role: str } } = redirect(home_of(role))       // warning: open redirect
```

Repro: `feedback/repros/Q-1853-open-redirect-warning-for-a-helper-that-returns-local-path.qwe`.

Counted: the 13 programs of `app/` have 82 warnings; 16 are security warnings, all of this
kind, in 8 programs (bank, clinic, cms, coop, forum, pm, shifts, stays). Four were read
(`app/bank/main.qwe:84` and `:128`, `app/forum/main.qwe:165`, `app/shifts/main.qwe:44`): all
four are safe. The other 12 were not read one by one.

| Impact | |
|---|---|
| **Functionality** | Today: noise. Under `--secure` as an error: 8 of 13 sample programs would not start, for code that is right |
| **User** | A developer who followed the warning's own advice is warned again, and under `--secure` must inline the call in every route |
| **Requests** | No change |
| **Security** | No change today. A gate that fails correct code is soon turned off, which costs the whole switch |

**Recommendation:** before slice 2, let the warning follow the program's own function: a
target is safe when every value the helper can return is `local_path(...)` with a written
fallback, or a written path. The checker reads function bodies for other rules already
(`reach_all`). Trade-off: a helper that returns a parameter unchanged on one path must still
warn, so each return is judged, with tests for the mixed case.

**Fixed** on branch `feedback116` (70b522e): a call of the program's own function is followed (8 functions deep at most), and is quiet where each value it can answer is a path of this site. The 16 open-redirect warnings in `app/` were all of this kind and are gone.

### Q-1854. A start that listens on every address, over plain HTTP, with no `QUILLO_SECRET`, says nothing

| Kind | Detected by | Attempts |
|---|---|---|
| silent | `quillo run --host 0.0.0.0`, the start's log read | 1 |

A program that signs visitors in, started with `--host 0.0.0.0` and no `QUILLO_SECRET`:

```
quillo: 2 routes listening on http://0.0.0.0:PORT
```

That is the whole log. The session key is made at start, so every restart signs everyone
out and two servers do not share sessions; the page is served over plain HTTP to the
network. Quillo warns of a short secret (Q-1687) and of nothing here.

Repro: `feedback/repros/Q-1854-a-start-open-to-the-network-with-no-secret-says-nothing/`.

| Impact | |
|---|---|
| **Functionality** | With a warning: none. Under `--secure`: this start is refused, naming `QUILLO_SECRET` and the missing `--https` or `--trust-proxy` |
| **User** | The person who deploys learns it at the start, not from visitors signed out after a restart |
| **Requests** | No change |
| **Security** | A key made at start is strong, so sessions are not forgeable; the loss is availability and, over plain HTTP, a session cookie anyone on the network can read |

**Recommendation:** warn once at such a start in every mode, and refuse it under `--secure`
(part 2). Trade-off: a kiosk network that runs plain HTTP on purpose has `--plain-http`
today; under `--secure` it would need a policy without `secure`, so the two cannot be
combined.

**Question 3:** under `--secure`, should a start behind a proxy be accepted on
`--trust-proxy` alone (Quillo trusts that the proxy ends TLS), or only when the proxy's
`X-Forwarded-Proto` says `https` on the requests themselves, with plain ones refused?

**Answered (the user, 2026-12-11):** `--trust-proxy` alone is enough, judged at the start; no request is checked. **Fixed** on branch `feedback116` (b39fbe7): an open start over plain HTTP, or with no `QUILLO_SECRET` in a program that uses sessions, `notification` or a `service`, says so once in every mode, and is refused under `--secure`. Built so (confirmed by the user, 2026-12-11): `--watch`, a missing secret and a missing `quillo.confirmed` are refused only where others can reach the start (a host beyond loopback, a proxy trusted, a Unix socket, FastCGI), so that a program `quillo new` made with `secure = true` can be worked on under `--watch`.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| A money rule on the parameter's type alone | the guide's payment examples take `amount: dec` | the count in `app/` showed 0 of 307 write doors typed `dec` or `money`; the bank takes `amount: str` and `cents: int` | 1 count; cases 2 and 3 added |
| "Make every security warning an error" as the whole design | it is what `-Werror` does | the count of today's warnings showed 16 false alarms in 8 of 13 apps (Q-1853) | 1 run of `quillo check` over `app/` |

## Limitations

- Part 3's cost and the checker's added time were not measured: nothing is built.
- The start refusals of part 2 were read from the guide and the option list; only the
  no-secret, plain-HTTP start was run.
- 12 of the 16 open-redirect warnings in `app/` were not read one by one.
- Not studied: `quillo app` and the phone shells (FEEDBACK111 found that the policy is not
  read on the shells' path, Q-1750 and after), and `--split` services, which would need
  `secure` passed to each.
- A door that moves money as `int` through plain SQL on an undeclared table is not found by
  any type. Only the `table` layer (FEEDBACK114, unmerged) makes it visible.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| The form and the route both `idempotent` (the guide's example) | the second post is the first's answer, one row |
| A post with another site's `Origin` to the probe's `/pay` | 403, no row: the cross-site gate holds with no option |
| The probe's page headers with no option | `x-content-type-options: nosniff`, `x-frame-options: SAMEORIGIN`, `x-request-id` |
| `quillo check --secure`, `quillo run --secure` today | refused as an unknown option, exit 2: no silent acceptance to migrate from |
| A `server fn` that calls `idempotent`, from a page | the page makes and sends the key itself (guide; Q-196's repro), so Q-1851's gap is the plain form's only |
