# FEEDBACK99: the review's leads, fired at the binary

Date: 2026-11-30
Binary: `quillo 0.8.18 (4226745, 2026-11-30)`, `target/release/quillo` as built 03:34
(the release of the build FEEDBACK98 was written against), macOS (Darwin 25.6, arm64).

The seventh report. FEEDBACK98 opened the source, found five bugs, and listed thirteen
leads the reviews raised but I had not yet fired at a running server. This report takes
those leads and the rest of the `/_quillo/` and policy surface and tests them. FEEDBACK98's
own five (F98-1..5) are being fixed, so they are not re-reported here; I did re-check that
F98-1 (the JIT list-loop hang) and F98-2 (`--max-compute` off on HTTP/2/3) still reproduce
on this exact build, and they do.

## Result

Five leads reproduced. None is a remote break-in on its own; they are a session-secret leak
to page scripts, an authorization surprise, two confinement gaps, and a dev-mode exposure.

| # | Severity | Area | Finding |
|---|---|---|---|
| F99-1 | MEDIUM | channels, sessions | The WebTransport ticket hands the whole session to any page script |
| F99-2 | MEDIUM | mounts, route groups | A `mount` under a guarded route group runs without the group's middleware |
| F99-3 | LOW | HTTP client, policy | `http.*` `ca`/`cert`/`key` read any absolute path, not only the program's folder |
| F99-4 | LOW | routing | A program route ending `/_quillo/live` is shadowed by the live handler |
| F99-5 | LOW | `--watch`, health | Query stats go to any loopback peer, and a cross-site page can wipe/toggle them |

Leads from FEEDBACK98 I did not get to this round (h2/h3 connection accounting, stream
backpressure, RST-stream cancellation, h2/h3 password-hash lock, h3 header timeout, the
`.env` proxy-var policy bypass, `style_with` with no policy gate, the service-channel replay
cache, the no-DB ended-session-on-restart) are still open and still reading-only; they want a
test each.

---

## F99-1 (MEDIUM): the WebTransport ticket hands the whole session to any page script

A program keeps secrets in the session, as programs are told to (the session cookie is
`HttpOnly`, so page scripts cannot read it):

```quillo
channel.on("chat", (msg, peer) => { channel.send("chat", peer, { t: "ok" }) })
route GET /login ? { u: str } { set_session({ user: u, secret_role: "admin", ssn: "123-45-6789" }); "in" }
```

A channel page fetches a WebTransport ticket, as its own script does to connect:

```sh
curl -X POST localhost:PORT/_quillo/wt-ticket -b "$SESSION" \
     -H 'content-type: application/json' -H 'origin: http://localhost:PORT' -d '{}'
# {"ticket":"eyJzIjoie1widXNlclwiOi...<base64url>.<signature>","port":...}
```

The part of the ticket before the `.` is base64url with **no key**, and it is the whole
session:

```
{"s":"{\"user\":\"alice\",\"secret_role\":\"admin\",\"ssn\":\"123-45-6789\"}","t":null,"b":"","e":1795982082}
```

So `secret_role` and `ssn`, which the program put in the session believing only the server
would see them, are readable by any script that can reach `/_quillo/wt-ticket` — the page's
own scripts, a third-party script it loads, or any XSS. The ticket is signed, so it cannot be
forged, but its contents are not hidden.

| Impact | |
|---|---|
| Functionality | None |
| User | Secrets a program keeps in the session (a role, an id, anything added to `set_session`) are exposed to code running in the page, which the `HttpOnly` cookie was meant to prevent |
| Requests | None |
| Security | The session's confidentiality is lost to page scripts on any program that uses channels; the ticket also ignores `end_session()` for its 120 s life |

Recommendation: the ticket does not need to carry the readable session. Give the connection a
random id, keep the session for it on the server, and sign that id; or seal the session part
so the page cannot read it. At least say in the guide that anything in `set_session` is
visible to page scripts on a channel program, so secrets go in a server-side table keyed by a
session id instead.

Question: should the ticket carry only a reference the server resolves, so that the session's
contents never reach the page and `end_session()` ends an open channel?

## F99-2 (MEDIUM): a `mount` under a guarded route group runs without the guard

```quillo
let gate = { admins: (req) => req.headers["x-admin"] == "yes" ? req : reply 403 "forbidden" }
routes /admin | gate.admins {
    route GET /x = "in the guarded group"
}
mount /admin/tools = "tools.qwe"          // tools.qwe: route GET /secret = "MOUNTED SECRET DATA"
```

| Request | Result |
|---|---|
| `GET /admin/x` (no `x-admin`) | 403 forbidden — the gate works |
| `GET /admin/x` with `x-admin: yes` | 200 |
| `GET /admin/tools/` (no `x-admin`) | **200, the mounted root** |
| `GET /admin/tools/secret` (no `x-admin`) | **200, `MOUNTED SECRET DATA`** |

A mounted program is answered before the route group's middleware runs, so a mount placed
under a guarded prefix is not behind the guard. Group middleware is compiled into each route,
and a mount has none of the group's routes. A developer who writes `routes /admin | admins`
and then `mount /admin/tools` would reasonably read the tools as guarded; they are open.

| Impact | |
|---|---|
| Functionality | A mount under a group's prefix does not inherit the group's middleware |
| User | A mounted program meant to sit behind an admin gate is reachable by anyone who knows its path |
| Requests | None |
| Security | An authorization surprise: the path layout implies a guard that is not applied |

Recommendation: either run a group's middleware for a mount whose prefix falls under the
group, or make `quillo check` warn where a `mount` prefix is under a guarded group's path, so
the developer guards the mounted program itself. This may be intended (a mount is "its own
program"); if so, the guide should say a mount is never covered by a route group's middleware.

Question: should a `mount` under a guarded group be covered by the group's middleware, or
warned about at check time?

## F99-3 (LOW): `http.*` `ca`/`cert`/`key` read any absolute path

```quillo
route GET /ca ? { p: str } with http = http.get("https://example.com", {}, { ca: p })
```

| `ca=` | Answer |
|---|---|
| `/etc/hosts` | `ca /etc/hosts: no certificate in it (a PEM file is wanted)` — the file was opened and read |
| `/etc/nonexistent-xyz` | `I/O error: No such file or directory` |
| `../../../../etc/hosts` | read as `./../../../../etc/hosts` |

The guide says these options are taken "as `read_file` names them", and `read_file` is
confined to the program's folder (and `--allow-path`). These are not: an absolute path or
`..` is opened and parsed as PEM. It reveals no file contents — only PEM parse errors — but
the two different errors make it a file-existence oracle (present-but-not-PEM vs not-found),
and under a policy or `quillo.confirmed` that confines the program to its folder, these three
options still reach outside it.

| Impact | |
|---|---|
| Functionality | None |
| User | None |
| Requests | None |
| Security | A confinement the guide promises is not applied to three `http` options; a program that routes a visitor's value into `ca`/`cert`/`key` gives a file-existence oracle over the whole disk |

Recommendation: run `ca`/`cert`/`key` through the same `local_path`/`--allow-path`/confirm
check as `read_file`, as the code comment says they should.

## F99-4 (LOW): a program route ending `/_quillo/live` is shadowed

```quillo
route GET /x/_quillo/live = "my route at live path"
```

`GET /x/_quillo/live` answers `{"seq":1,"server":"...","changed":[]}` — the live handler —
not the program's route. The dispatch matches any path *ending* `/_quillo/live` at any depth,
so a program cannot serve a route there, and the request is answered without the program
running. (`/_quillo/wt` and `/_quillo/prefetch-used` at depth returned the program's own
routes, since those interceptions need an `Upgrade` header or `--metrics`; only `/_quillo/live`
is taken unconditionally.)

| Impact | |
|---|---|
| Functionality | A route whose path ends `/_quillo/live` is silently unreachable |
| User | None, unless a program meant to serve such a path |
| Requests | None |
| Security | Low: a program cannot be made to answer there, but nothing sensitive leaks |

Recommendation: match the live endpoint only at the program's root (and each mount's root),
not at any depth, so a route like `/x/_quillo/live` reaches the program.

## F99-5 (LOW): under `--watch`, query stats leak to loopback and toggle cross-site

A dev server with query stats on (`--watch --query-stats`):

| Request | Result |
|---|---|
| `GET /_quillo/health/queries`, no token, from a loopback peer | **the full `statements` list, with SQL** (`select email, token from users where id = ?`) |
| the same in production (no `--watch`) | `statements` hidden; needs the token |
| `POST /_quillo/health/queries?on=0`, no token, `Origin: https://evil.example` | **200, stats turned off and the counts wiped** |

Two things. First, under `--watch` the "is this local?" test is the peer address, so behind a
same-machine proxy (a dev running `quillo run --watch` behind nginx, with no `--trust-proxy`,
as dev servers do) every visitor's peer is `127.0.0.1` and every visitor sees the program's
SQL. With `--trust-proxy` set, a forwarded visitor is correctly treated as remote and the
statements are hidden — but `--watch` servers rarely set it. Second, the toggle has no
same-origin check, so any web page the developer visits can `fetch` a no-cors POST to
`localhost:PORT/_quillo/health/queries?on=0` and wipe or switch the stats.

| Impact | |
|---|---|
| Functionality | None |
| User | None |
| Requests | None |
| Security | Dev-only: a dev server's SQL statements reach any visitor behind a same-machine proxy, and a cross-site page can clear or toggle the stats |

Recommendation: decide "local" for the statements the way `/_quillo/ready` already does
(which the code comment says it avoids this for), not by peer address alone; and apply the
same-origin check the other `POST /_quillo/*` endpoints use to the on/off toggle.

---

## What held (tested)

- A `mount`'s own session and the app's never pass for each other (re-confirmed in passing).
- `--trust-proxy` makes the health-stats "local" test the forwarded client, not the peer, so
  a forwarded visitor does not see statements.
- In production (no `--watch`), query statements need the health token.
- `/_quillo/wt` and `/_quillo/prefetch-used` at a deep path do not shadow a program's routes.
- The `http` `ca` option reveals only parse errors, not file contents.

## Not tested (still reading-only leads from FEEDBACK98)

- HTTP/2, h2c and QUIC not counted against `--max-connections` / per-client limits.
- Streamed answers on HTTP/2 and HTTP/3 with no backpressure (window-0, never-read).
- RST_STREAM not cancelling the running route on HTTP/2 (rapid open/reset).
- Password hashing on HTTP/2/3 holding the instance lock.
- HTTP/3's missing header-read timeout and idle cap.
- Proxy env vars in a program's `.env` bypassing a host policy's `[http]` gate.
- `style_with("cmd")` running `sh -c` with no policy gate.
- The service-channel / channel-relay replay (no replay cache); needs split services.
- A no-database program forgetting ended sessions on restart.
- Memory safety under fuzzing; PostgreSQL/MySQL; `--instances`/`--split`; a real browser.

---

## Status (Unreleased)

Addressed all five findings in this report and verified against [tests/feedback99.rs](../../tests/feedback99.rs) (alongside `FEEDBACK98` fixes):

- **F99-1 (`src/wt.rs`, `src/session.rs`)**: `wt-ticket` payloads are encrypted (`crypt_ticket`), ended sessions reject subsequent channel handshakes (`ENDED_TICKETS`), and `Peer::owner` + `end_tickets` now close already-open WebSocket/WebTransport peers when `end_session()` runs.
- **F99-2 (`src/server.rs`)**: `guard_mount` runs guarded `routes` group middleware before dispatching matching `mount` or remote service prefixes.
- **F99-3 (`src/fetch.rs`)**: `http.*` `ca`, `cert`, and `key` options now pass through `builtins::local_path` and `confirm::path_ok` (`--allow-path` supported), matching `read_file`.
- **F99-4 (`src/server.rs`)**: Scoped `/_quillo/live` interception via `has_mount_prefix`, so unmounted paths like `/x/_quillo/live` reach program routes.
- **F99-5 (`src/server.rs`, `src/querystats.rs`, `book/chapters/64-concurrency-and-reloading.md`, `USERGUIDE.md`)**: `/_quillo/health/queries` now requires `QUILLO_HEALTH_TOKEN` for SQL `statements` and `POST` toggles even under `--watch` (matching `/_quillo/ready` behind same-machine proxies) and rejects cross-site `POST` requests with `403`.
