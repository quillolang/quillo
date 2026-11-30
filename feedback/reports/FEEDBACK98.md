# FEEDBACK98: a source review, and the breaks it led to

Date: 2026-11-30
Binary: `quillo 0.8.18 (3ae5bc3, 2026-11-30)`, `target/release/quillo` as built 03:29, macOS
(Darwin 25.6, arm64). Two findings were first seen on `0.8.17` and re-checked on `0.8.18`.

The sixth report of the series, and the first with the source open. The earlier five read
only `USERGUIDE.md`; this time the user asked for a code review (no edits) followed by an
attempt to break in. The `src/` tree (~166k lines of Rust) was read by five reviews at
once — the network front ends, the auth and signing, the file/path/SSRF surface, the
`/_quillo/` dispatch, and the `unsafe`/sandbox code — and every lead they raised that looked
reachable was then fired at a running binary. This report carries only what reproduced.

## Result

Five findings reproduced against the binary, two of them a remote denial of service that
needs nothing but an ordinary request. The review also turned up many leads that read as
real but were not tested in time; they are listed, clearly marked, at the end, for whoever
fixes core.

| # | Severity | Area | Finding |
|---|---|---|---|
| F98-1 | HIGH | interpreter (JIT) | A list loop over a visitor's numbers hangs the whole instance for ever |
| F98-2 | HIGH | HTTP/2, HTTP/3 | `--max-compute` is not applied on HTTP/2 or HTTP/3 |
| F98-3 | MEDIUM | uploads, rpc | A forged file record passes a program's `size`/`type` checks while saving the real body |
| F98-4 | MEDIUM | MCP door, sessions | An `mcp_token({ user })` survives `end_session()` when the session's own user differs |
| F98-5 | MEDIUM | SQLite, tenants | A tenant's injected SQL can `attach` a shared in-folder database (an F95-2 residual) |

Also checked and now sound: every FEEDBACK93 finding re-sent (the three HIGH ones included)
and two from FEEDBACK94. See "What was fixed" below.

---

## F98-1 (HIGH): a list loop over a visitor's numbers can hang the server for ever

```quillo
route POST /sum { json: list } {
    let t = 0
    for x in json { t = t + x }
    { total: t }
}
```

Send a JSON array of 256 ones followed by one fraction:

```sh
curl -m10 localhost:PORT/sum -H 'content-type: application/json' \
     --data-binary "[$(python3 -c 'print(",".join(["1"]*256)+",0.5")')]"
```

The request never answers. While it runs, every other request to that instance hangs too:
`GET /fast` on the same server timed out. One core sits at 100%, the interpreter lock is
held, and nothing releases it — `--drain` and a second request do not help; the process
must be killed.

The cause (from the review of `src/interp.rs` and `src/jitloop.rs`): a `for x in xs` over a
list hands itself to compiled code once it has run 256 rounds. When the compiled code gives
the round back at the same round it was entered (which happens when an item's type differs
from the first item's — here item 257 is a float where the rest are ints), the loop
re-enters the compiled path at the same index and does so again without end. The range loop
next to it counts rounds to avoid exactly this; the list loop does not, and nothing in the
cycle checks the compute limit.

Confirmed:

| Run | Result |
|---|---|
| `quillo run` (JIT on, the default) | hangs for ever (killed at 10 s) |
| `QUILLO_JIT=0` | prints `256.5` at once |
| as a route, 256×`1` then `0.5` in the body | the request and the whole instance hang |
| first item a float, a later one an int; or `"x"`, or `true` at 257 | the same |

| Impact | |
|---|---|
| Functionality | An ordinary loop over a list gives a wrong-shaped answer — a hang — on real data (a list of amounts whose 257th has a decimal; a list of ids with one string) |
| User | The whole site stops answering, for everyone, until the process is restarted |
| Requests | One request takes the instance down; `--instances` loses one worker per such request until all are gone |
| Security | Denial of service by any visitor who can reach a route that sums, totals or folds a list they send; no size needed, 257 items is enough |

Recommendation: count rounds in the list-loop's `Resume` path as the range loop does, and
check the compute budget there, so the loop cannot re-enter at the same index and so
`--max-compute` can end it. Until then, `QUILLO_JIT=0` avoids it, at the cost of the
compiled-loop speed.

Note: setting `--max-compute` turns the JIT off, so a server started with it does not hang
here — but then it meets F98-2 instead on HTTP/2 and HTTP/3.

## F98-2 (HIGH): `--max-compute` is not applied on HTTP/2 or HTTP/3

A route that computes for about 8 seconds, server started with `--max-compute 500ms`:

| Protocol | Result |
|---|---|
| HTTP/1.1 (plain and TLS) | **500 at 0.56 s** — the limit works |
| HTTP/2 (h2c, prior knowledge) | **200 at 13.8 s** — ran to the end |
| HTTP/2 (TLS, ALPN) | **200 at 7.6 s** |
| HTTP/3 (QUIC) | **200 at 7.9 s** |

`--max-compute` is the guide's answer for "a request that computes for long must not hold
up the others" (and FEEDBACK95's F95-1 recommended it as the fix for the SQLite-loop block).
It is enforced by a watchdog that only watches the HTTP/1.1 event-loop threads; HTTP/2 and
HTTP/3 requests run on other threads (`h2srv::run_direct`, the QUIC workers) that the
watchdog never marks, so `over_time()` is always false there. The review flagged the same
for the regex and highlight budgets on those threads.

This matters because a browser reaching the server over TLS negotiates HTTP/2 by itself, and
`--https` turns on HTTP/2 and HTTP/3. So the protocol that bypasses the limit is the usual
one, not an odd one.

`--max-memory` was tested the same way and **holds** on HTTP/2 (both paths answered 500), so
the gap is specific to the compute watchdog, not to every limit.

| Impact | |
|---|---|
| Functionality | None while requests are quick |
| User | A compute-bound request on HTTP/2 or HTTP/3 holds its instance for its full length, where the operator set a limit meant to stop that |
| Requests | The limit the operator relied on is off for most real traffic; one slow HTTP/2 request blocks the others |
| Security | A documented DoS protection is bypassed by the client's choice of protocol, which a browser makes on its own over TLS |

Recommendation: mark the HTTP/2 and HTTP/3 worker threads busy the way the HTTP/1.1 loop is,
or carry the compute deadline into `run_direct` and the QUIC path, so the same 500 and log
line apply. Until then, the guide should say `--max-compute` covers HTTP/1.1 only.

Question: should `--max-compute` also end a compiled loop (F98-1) and a SQLite statement
(F95-1), so that one limit covers every way a request holds the loop, on every protocol?

## F98-3 (MEDIUM): a forged file record passes `size`/`type` checks, saving the real body

A `server fn` that guards an upload before saving it:

```quillo
server fn add_photo(file: map) -> str {
    if file.size > 1000 { return "too big" }
    if file.type != "image/png" { return "not png" }
    save_upload(file, `uploads/out.bin`)
}
```

A `server fn` call is multipart when an argument is a file; the `args` part is JSON, and a
real file is the marker `{"$quillo_file": i}`. But a plain JSON map is left a map, and
`save_upload` reads the bytes to write from the map's own `start` and `end` offsets into the
request body (`upload::bytes`). So a caller can send, as the argument, a map with a chosen
`size`, `type` and `filename` but `start`/`end` spanning the body:

```
args part: [{"field":"file","filename":"x.png","type":"image/png","size":5,"start":0,"end":40000}]
file0 part: 40000 bytes of anything
```

Result: `add_photo` sees `size` 5 and `type` `image/png`, passes both guards, and writes
**40,000 bytes** of attacker content to `out.bin` (confirmed: the saved file was 40,000
bytes). The bytes must be a real slice of the request body, so this cannot read a server
file; what it defeats is the program's own check of `size`, `type` and `filename` before
`save_upload` — the values a program is told to trust (`if f.size > 2_000_000 { reply 413 }`
is the guide's own example).

| Impact | |
|---|---|
| Functionality | A program's size, type and name checks on an upload are not binding; the saved bytes need not match the record |
| User | A file far larger or of another kind than the program meant to allow is stored and later served, under a name the program derived from the forged `filename`/`type` |
| Requests | Bounded by `--max-body`, so not an amplification |
| Security | A content filter keyed on `size`/`type` (reject non-images, cap at N bytes) is bypassed; a filename-derived extension is attacker-chosen |

Recommendation: have `save_upload`/`read_upload` take only a record the multipart parser
produced (a real `$quillo_file`), or require `end - start == size` and that the range is one
the parser recorded, so a hand-written map cannot stand in for a file.

## F98-4 (MEDIUM): `mcp_token({ user })` survives `end_session()`

FEEDBACK96's F96-2 was fixed: after `end_session()`, the session cookie is now refused at
the tools door (confirmed — 401). But a token minted with an explicit `{ user }` that is not
the session's own `session().user` is not revoked:

```quillo
route GET /login  { set_session({ account: 7 }); "in" }   // no `user` key
route GET /mint   = mcp_token({ user: 7 })
route GET /logout { end_session(); "out" }
```

| After `/logout` | Tools door |
|---|---|
| the session cookie | 401 (fixed) |
| the token minted with `{ user: 7 }` | **200, the tool list** |

`end_session()` ends "the tokens made in that session for its user" — it passes
`session().user`, which is null here (the session is `{ account: 7 }`), so a token whose
user is `7` never matches and is not deleted, and the ended-session record is not consulted
for it. The guide says a token lasts "until `end_session()`".

| Impact | |
|---|---|
| Functionality | Signing out does not end a token the same session minted, when the program names its users by something other than `session().user` |
| User | A person who signs out, on a shared machine or after a token leak, still has tools reachable by that token |
| Requests | None |
| Security | A token that `end_session()` is documented to end outlives sign-out; the tools can change data |

Recommendation: in the token check, refuse a token whose owner's session has been ended
(the same ended-session record F96-2 added for the cookie), rather than matching only on the
token's `{ user }`. The same gap was noted by review for `set_session` that switches user
without ending the old session's tokens at the door — not separately tested.

## F98-5 (MEDIUM): a tenant's injected SQL can attach a shared in-folder database

FEEDBACK95's F95-2 was fixed for the two cases it named: from tenant `acme`, `attach
database 'data/evil.db'`, an absolute path outside the folder, `vacuum into` outside, and
`migrations/`, `public/` and `pragma lock_proxy_file` are all refused now (confirmed —
each is an `internal error`/refusal). But a database the program opened for all tenants with
`db.connect` (not a per-tenant template) sits in the folder and is neither "another tenant's"
nor "outside", so it is still attachable:

```quillo
tenant_from("example.com")
db.open("data/{tenant}.db")
let acc = db.connect("accounts.db")        // shared across all tenants
route writes GET /run ? { q: str } with db = str(db.exec(q))   // careless: SQL from text
```

From `Host: acme.example.com`:

| SQL through the careless route | Result |
|---|---|
| `attach database 'accounts.db' as a` | **done** |
| `select * from a.users` | **`admin` row returned** |
| `insert into a.users values ('mallory','x')` | **written** |

So an injection in one tenant's request reaches the shared accounts database — the same
widening F95-2 is about (one tenant's injection becomes a breach beyond that tenant), through
the path the fix does not cover. It needs SQL the program did not write (an injection, which
`quillo check` warns about, or a feature that runs a customer's SQL).

| Impact | |
|---|---|
| Functionality | None for a program that binds its values |
| User | Through an injection in one tenant, a shared store (accounts, billing) is read and changed |
| Requests | None |
| Security | The tenant wall holds for per-tenant files; a shared in-folder database is reachable across it by injected SQL |

Recommendation: decide whether a request's SQL may `attach` any database but its own
connection's. If not, refuse `attach` of a file the program has open as a *different*
connection (the shared one), not only another tenant's, on a request's SQL.

Question: should a request's SQL be allowed to `attach` at all, or only code that runs for no
tenant (a job, `with_tenant`), as F95-2's question already asked for the cross-tenant case?

---

## What was fixed (re-verified on 0.8.18)

Every FEEDBACK93 finding re-sent now passes:

| Finding | 0.8.18 |
|---|---|
| F93-1 HTTPS HTTP/1.1 cut at 64 KiB | fixed: 100,000 and 1,000,000-byte answers arrive whole |
| F93-2 `wt-ticket` panic under `--https` | fixed: 200 on h1/h2/h3, no panic in the log |
| F93-3 only the last `cookie` field read | fixed: both fields read on h2 and h3 |
| F93-4 a failing stream ended cleanly | fixed: HTTP/3 now resets the stream (curl exits 18); successful streams still end clean (exit 0) |
| F93-8 `host` ≠ `:authority` accepted | fixed: refused, `mismatched host and :authority` |
| F93-9 100-header limit off on h2 | fixed: 120 headers → 431 |

From FEEDBACK94: F94-5 (a client's `X-Request-Id` is ignored — the server makes its own)
and F94-6 (`href` refuses `data:`) both now hold.

## Leads from the review not yet tested

These read as real in the source but were not fired at the binary in time. Listed for
whoever fixes core; each is "reported by reading", not confirmed by me.

- **HTTP/2, h2c and QUIC are not counted** against `--max-connections` / per-client limits;
  only HTTP/1.1 goes through the accounting. One address could hold far more than the
  documented 512, each with 256 streams. (front-end review)
- **Streamed answers on HTTP/2 and HTTP/3 have no backpressure**: a client that opens the
  window to 0 (or never reads, on h3) makes the server buffer the whole output in memory.
  (front-end review)
- **RST_STREAM does not cancel the running route on HTTP/2**; a rapid open/reset loop runs
  every request while freeing the stream slot. (front-end review)
- **Password hashing on HTTP/2/HTTP/3 runs inline with the instance lock** held, where
  HTTP/1.1 offloads it; many parallel logins on one h2 connection would serialise the
  instance. (front-end review)
- **HTTP/3 has no header-read timeout and no idle cap** of its own; half-sent HEADERS on
  1024 streams tie up a connection. (front-end review)
- **Proxy env vars (`HTTP_PROXY`…) in a program's `.env` are not on the host-policy block
  list**, so a program under a policy with `[http] private = false`/`hosts` could route its
  `http.*` through a proxy the policy never judges (SSRF / exfiltration). (files review)
- **`style_with("cmd")` runs `sh -c` with no effect and no policy gate**; a host policy that
  forbids starting processes does not stop it. (files review)
- **`http.*` options `ca`/`cert`/`key` are not confined** to the program folder as the
  comment says — absolute paths and `..` are read as PEM. (files review)
- **`/_quillo/health/queries` under `--watch` decides "local" by peer address** and has no
  same-origin check, so behind a same-machine proxy every visitor looks local, and a page
  the developer visits can toggle/clear stats. (dispatch review)
- **`ends_with` path matching** takes `/anything/_quillo/live`, `/_quillo/wt` and
  `/_quillo/prefetch-used` at any depth, shadowing program routes there. (dispatch review)
- **`mount`/`service /prefix` under a guarded route group are answered before the group's
  middleware**, so the guard may not cover the mounted app. (dispatch review)
- **Signed channel hops between services have no replay cache** (unlike `answer`/`join`), so
  a captured `service-channel`/`channel-relay` call replays for 300 s. (auth review)
- **The channel ticket (`wt-ticket`) carries the whole session** base64url and ignores
  logout for 120 s, so any XSS can read the HttpOnly session's contents. (auth review)
- **A no-database program forgets ended sessions on restart**, since F96-2's record falls
  back to memory; the cookie stays valid via `QUILLO_SECRET`. (auth review)

## What held (tested)

- `--max-memory` is enforced on HTTP/2, not only HTTP/1.1.
- The F95-2 fix blocks, from a tenant's injected SQL: `attach` of another tenant's database,
  of an absolute path outside the folder, of `migrations/` and `public/`, `vacuum into`
  outside, and `pragma lock_proxy_file`.
- F96-2's fix: the session cookie is refused at the tools door after `end_session()`.
- The forged-file range must be real bytes of the request body; it cannot name a server path.

## Not tested

- Everything in "Leads not yet tested" above.
- The `unsafe` clusters beyond the one bug they led to (the review read them and found them
  sound, but reading is not running); no fuzzing was done.
- PostgreSQL and MySQL (F98-5 was SQLite); `--instances` and `--split`.
- A real browser; the h2/h3 memory and connection leads under sustained load.

## Status (0.8.19)

Assigned `Q-1490`–`Q-1495` in `feedback/INDEX.md`. All five confirmed findings (`F98-1`–`F98-5`) plus the high-signal source-review leads (`wt-ticket` encryption & logout revocation, `.env` proxy vars under host policy, `style_with` `run.with = false` gate, `/_quillo/health/queries` CSRF/proxy checks, exact mount-prefix matching for `/_quillo/live`/`/_quillo/wt`/`/_quillo/prefetch-used`, and `service::signed_for` channel nonce replay cache) are fixed and verified in `tests/feedback98.rs`. Remaining H2/H3 DoS leads (H2/H3 per-client connection accounting, streaming backpressure, H2 `RST_STREAM` route cancellation, H3 header timeout, offloaded password hashing on H2/H3) remain tracked as architectural follow-ups.
