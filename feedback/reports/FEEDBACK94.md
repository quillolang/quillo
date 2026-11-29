# FEEDBACK94: attacks on a program's surface, checked from the user guide alone

Date: 2026-11-29
Binary: `quillo 0.8.16 (ef8ebd5, 2026-11-29)`, `target/release/quillo` as built at 21:06, macOS
(Darwin 25.6, arm64). (FEEDBACK93 ran earlier the same day on 0.8.15, `713cc28`.)

FEEDBACK93 checked the network protocols for conformance. This report tries a different
kind of test on the same servers: what an attacker sends to a program that is written the
way the guide shows, and to one written carelessly.

## How this was done

The only reference was `USERGUIDE.md`. No source file, test, example or earlier report was
opened. One program was written from the guide (static files, a redirect with `next`, a
page that shows a query value, a session, an outbound fetch with `public_only`, an upload,
a `server fn` with `live`), with secrets planted around it: a `.env`, the TLS key, a
SQLite file, links and hard links to each. It ran on a plain port and with `--https`, and
was attacked with `curl 8.23`, `openssl s_client`, `nc` and raw-socket Python scripts.

Findings are numbered `F94-n` and carry no `Q-` number, as in FEEDBACK93.

## Result

No way in was found. Several hundred attack requests in ten classes were answered as the
guide says. Seven low-severity findings came out of it, most of them places where one protection
is narrower than its neighbour.

| # | Severity | Area | Finding |
|---|---|---|---|
| F94-1 | LOW | files a program writes | A policy file that does not exist yet can be written; so can `app.toml` and the `--tls-cert` file |
| F94-2 | LOW | `quillo check` | No warning for `redirect()` of a value from the request |
| F94-3 | LOW | cross-site gate | An `Origin` of the same host with the other scheme passes |
| F94-4 | LOW | WebSocket | Frames a server must refuse are taken in silence |
| F94-5 | LOW | request id | Any client chooses the `x-request-id` that goes into the log |
| F94-6 | LOW | markup | `href` blocks `javascript:` and `vbscript:` but not `data:` |
| F94-7 | LOW | the guide | Three passages still say Quillo ends no TLS and serves plain HTTP |

---

## F94-1 (LOW): what `save_upload` will write, with a path from the visitor

The guide tells programs to name saved files themselves. This is what happens to one that
does not (`save_upload(f, request.query.to)`), on a server started with `--https
--tls-key key.pem --policy extra.toml` and a `quillo.policy` beside it:

| Target | Result |
|---|---|
| `../evil.txt`, `uploads/../../evil.txt`, `/tmp/evil.txt` | runtime error, nothing written |
| a link to `/etc/passwd` | runtime error (`leads out of it through a link`) |
| `.env`, `.ENV`, `.env.local`, `uploads/.env`, a link and a hard link to `.env` | refused |
| `main.qwe`, `Main.QWE` | refused |
| `key.pem`, `KEY.PEM`, a hard link to it | refused (`the server's TLS key`) |
| `quillo.policy`, `QUILLO.POLICY`, `extra.toml` (the `--policy` file) | refused |
| `quillo.confirmed`, `.quillo/x`, `migrations/001.sql` | refused, there or not |
| **`cert.pem`** (the `--tls-cert` file) | **written** |
| **`quillo.policy`**, on a server started without one | **written** |
| **`app.toml`** | **written** |
| `uploads/x.qwe`, `uploads/x.qwer`, `.htaccess`, `public/index.html` | written |

The three in bold are read at the next start:

- A `quillo.policy` made this way is in force from the next start. A policy only narrows,
  so it gives the attacker nothing, but `[effects] allow = []` or a line that does not
  parse stops the program (exit 2) until someone finds the file. `quillo.confirmed` and
  `migrations/` are refused whether they exist or not; the policy is refused only when
  one is already in force.
- The certificate is not a secret, but overwriting it breaks HTTPS at the next start.
- `app.toml` sets the installed app's name, icon and colours.

| Impact | |
|---|---|
| Functionality | A write that should have been refused leaves a program that does not start, or starts changed |
| User | The site is down after its next restart |
| Requests | None |
| Security | Denial of service that outlasts the request, only through a program that passes a visitor's path to a write |

Not tested: `write_file`, `image.convert` and `http.get`'s `save:`, which the guide says
refuse the same files.

Recommendation: refuse `quillo.policy` and `app.toml` beside the main file by name, there or
not, and the `--tls-cert` file as the key is.

## F94-2 (LOW): `quillo check` says nothing about `redirect(next)`

```quillo
route GET /rawgo ? { next: str = "/" } = redirect(next)
```

`quillo check` reports no warning. The route sends `location: //evil.example`,
`https://evil.example` and `///evil.example` as given (and `\\evil.example` as
`////evil.example`). With `local_path(next) ?? "/"`, all 27 forms tried went to `/` or
stayed on the site.

The guide has `check` warn about the two neighbours of this mistake: a `file()` whose path
is made from text, and an `http.*` call whose host comes from a value without
`public_only`.

| Impact | |
|---|---|
| Functionality | None |
| User | A link to the real site that lands on another one (phishing after a login) |
| Requests | None |
| Security | An open redirect in any program that forgets `local_path` |

Recommendation: a `check` warning for `redirect` (and a `location` header) whose value comes
from `request` or a query pattern and did not pass through `local_path`.

## F94-3 (LOW): the cross-site gate ignores the scheme of a same-host `Origin`

On the plain server at `http://127.0.0.1:18711`:

| `Origin` | `server fn` call | live WebSocket |
|---|---|---|
| none | 200 | 101 |
| `http://127.0.0.1:18711` | 200 | 101 |
| `https://127.0.0.1:18711` | **200** | **101** |
| `http://127.0.0.1:18712`, `http://localhost:18711`, `null`, `https://evil.example`, `http://127.0.0.1:18711.evil.example` | 403 | 403 |
| `Sec-Fetch-Site: cross-site` or `same-site` | 403 | 403 |

The server cannot know its own scheme behind a proxy it was not told about, which may be
why. The case that matters is the reverse one, an `http://` origin calling an `https://`
site: a network attacker can serve `http://` pages for the same host. That direction was
not tested here; it should be refused when the request came in over `--https` or with a
trusted `X-Forwarded-Proto: https`.

| Impact | |
|---|---|
| Functionality | None |
| User | None on a plain server |
| Requests | None |
| Security | If the `http` to `https` direction passes too, an attacker on the network can call server functions with the visitor's cookies, where cookies are not `Secure` (`--plain-http`) |

## F94-4 (LOW): WebSocket frames that should end the connection

On `/_quillo/live`, after the handshake:

| Frame | Result | RFC 6455 |
|---|---|---|
| Text, not masked | taken, connection stays | a server must close (5.1) |
| Reserved bits set | taken, stays | must fail (5.2) |
| Unknown opcode 3 | taken, stays | must fail (5.2) |
| Binary | taken, stays | not expected here |
| Text that is not UTF-8 | taken, stays | must fail (8.1) |
| A declared length of 2^63 or 1 GB | closed at once, code 1009 | right |
| A fragment never finished | closed after 10 s | right, as the guide says |
| 60 MB in 1,000 fragments | closed at once, 1009 | right |
| A ping of 126 bytes | closed, 1002 | right |
| 10,000 pings in one write | 10,000 pongs | allowed |
| 200,000 topics in one message | closed, 1009 | right |
| 300 sockets from one address | 256 accepted, then `503` with `retry-after: 5` | as the guide says |

The size and time limits all hold; only the framing checks are loose. Masking is there so
that a page's script cannot write bytes a proxy in between takes for a request, so the
unmasked case is the one worth closing.

Impacts: functionality, user, requests: none seen. Security: small, and only with a
proxy in front that parses the stream.

## F94-5 (LOW): the request id is anyone's to choose

`curl -H 'x-request-id: abc-123'` to a server with no `--trust-proxy` gets
`x-request-id: abc-123` back, and that is the `rid` in the error log. An id with a space,
`<`, `"` or `;`, or 5,000 characters long, is replaced by a fresh one, so nothing can be
injected. The guide says "an `x-request-id` a proxy sends is kept and echoed", and treats
every other forwarded header as believed only from a named proxy.

Impacts: functionality, two requests can carry one id, so a search of the log by `rid`
finds the attacker's lines too; user, requests: none; security: an attacker can make their
requests look like part of someone else's, in the log only.

Recommendation: keep a client's id only from a `--trust-proxy` address, like
`X-Forwarded-For`.

## F94-6 (LOW): `data:` in `href`

```quillo
route GET /hi ? { name: str = "x" } = <html><body><a href={name}>l</a></body></html>
```

| `name` | `href` written |
|---|---|
| `javascript:alert(1)`, `JaVaScRiPt:...`, a tab or `%01` first, a line break inside | `about:blank#blocked` |
| `vbscript:x` | `about:blank#blocked` |
| `data:text/html,<script>1</script>` | `data:text/html,&lt;script&gt;1&lt;/script&gt;` |

`redirect` and a `location` header refuse `data:` along with the other two. Browsers no
longer open a `data:` page from a link in the top frame, so this is a difference between
two lists more than a hole; in an `<iframe src>` or `<object data>` it would matter.
Text and attribute values were escaped in every case tried, in the 404 page too.

## F94-7 (LOW): the guide still says Quillo ends no TLS

Three passages predate `--https`:

- What a route returns: "None carries `Strict-Transport-Security` from Quillo, which serves
  plain HTTP ... the proxy in front that serves HTTPS sends it".
- Cookies and sessions, under mutual TLS: "Quillo ends no TLS itself and speaks no
  Kerberos."
- Services, `client_cert`: "Quillo ends no TLS itself, so the header is believed only from
  an..."

With `--https` the first leaves a gap no proxy fills (FEEDBACK93, F93-15), and the other
two leave open whether a client certificate presented to Quillo's own TLS is ever seen
(`request.client_cert` is described only as read from a proxy's header).

---

## What held

- **Path traversal on `files()`.** 50 paths: `..` plain, `%2e%2e`, `..%2f`, doubly encoded,
  `..%5c`, `..;/`, overlong UTF-8, `%00`, `....//`, a leading `/` and `%2f`. All 404.
  `.env`, `.hidden`, `.git/config`, `main.qwe` and `main.QWE` are not served;
  `.well-known/` is. A link to `.env`, to `main.qwe`, to `/etc/passwd`, a hard link to
  `.env`, a SQLite file named `data.bin`, and a hard link to the `--tls-key` file are all
  misses. A folder's 301 never names another host (`//evil.example/...`).
- **Open redirect through `local_path`.** 27 forms (`//`, `/\`, `%09`, `/.//`, `/%252e//`,
  `/a/..//`, `http:evil`, a fullwidth dot, line breaks): none leaves the site.
- **Header injection.** A line break, NUL, vertical tab or DEL in a header value is a 500
  and nothing is sent; in a cookie value and in a download name they are percent-encoded.
  A download name of `../../etc/passwd` is sent as `passwd`.
- **The session cookie.** A changed payload with the old signature, no signature, a cut
  one, a case-flipped one, extra bytes after it, and the value under another cookie name
  all give `{}`. Two valid copies give no session, as the guide says.
- **Forwarded headers.** Without `--trust-proxy`, `X-Forwarded-For`, `X-Forwarded-Proto`,
  `Forwarded` and `X-Real-IP` change nothing. With `--trust-proxy 127.0.0.1`,
  `1.1.1.1, 2.2.2.2` gives `2.2.2.2` (the last one the proxy added, not the visitor's
  claim), and a value that is no address is ignored.
- **`public_only`.** Over 30 ways to write an inner address were refused: decimal, hex, octal
  and short forms of 127.0.0.1, `0`, `[::]`, IPv4-mapped and IPv4-compatible IPv6, NAT64,
  6to4, `localhost.`, user info before the host, circled and fullwidth digits, public
  names that resolve to 127.0.0.1 (`localtest.me`, `127.0.0.1.nip.io`), the metadata
  address, private and carrier-grade ranges, `file:` and `gopher:`. Under a policy, a host
  not listed is refused by name.
- **Quillo's own addresses.** `job/`, `channel/`, `udp/`, `later`, `events`, `dev`,
  `src/`, `metrics`, `describe`, `announce` and `posted/` are 404 from outside; `service/`
  and `join` are 403 without the secret. `/_quillo/markdown` escapes HTML, refuses another
  origin, and answered 200 KB of nested quotes in 10 ms.
- **Server functions.** Wrong types, extra and missing arguments, a number past an int,
  20,000 and 2,000,000 levels of JSON nesting: all 400 at once, the server unharmed.
- **Uploads.** File names arrive without folders. More than 1,000 parts is a 413. A part
  with a 100 KB header, no closing boundary, an empty boundary and a nested multipart did
  no harm. `filename*` is not used to smuggle a path.
- **The log.** An escape character in a path is written as `\x1b`, so a request cannot
  paint or forge lines in a terminal.
- **TLS.** 1.0 and 1.1 are refused. TLS 1.2 takes three suites, all ECDHE with AES-GCM or
  ChaCha20; no CBC, no RSA key exchange, no compression; extended master secret is on. No
  early data is offered in TLS 1.3 tickets.

## Status (0.8.17)

Assigned `Q-1450`–`Q-1452` in `feedback/INDEX.md`. All findings (`F94-1`–`F94-7`) addressed in `0.8.17` (`src/builtins.rs`, `src/main.rs`, `src/check.rs`, `src/ws.rs`, `src/server.rs`, `src/interp.rs`, `src/client/runtime.js`, `USERGUIDE.md`) and covered in `tests/feedback93_95.rs`.

## Not tested

- A redirect from a public host to an inner one (needs a public server to send it); DNS
  rebinding between the check and the connection.
- The `http://` origin against an `https://` server (F94-3), and browsers in general.
- `write_file`, `image.convert`, `save:`, SQL through `db.query`, `scripts from users`,
  the MCP door, services' signed calls, `--watch`'s error pages, tenants.
- HTTP/3 and QUIC as an attack surface (address validation, amplification).
- Linux and Windows file-name tricks (`::$DATA`, short names) on their own systems.
