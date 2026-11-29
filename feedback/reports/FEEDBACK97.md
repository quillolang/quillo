# FEEDBACK97: what the server writes, and what it reads back, checked from the user guide alone

Date: 2026-11-30
Binary: `quillo 0.8.17 (22a6ce4, 2026-11-29)`, `target/release/quillo` as built on
2026-11-30 at 00:25, macOS (Darwin 25.6, arm64).

The fifth report of the series. FEEDBACK93 took the network protocols, FEEDBACK94 the
surface a visitor reaches, FEEDBACK95 the database and what a request may run, FEEDBACK96
the doors between programs and images. This one takes two directions not yet tried:

- **outwards**: a visitor's text on its way into a page, a header, a cookie, a redirect, a
  feed, a Markdown page and the log;
- **inwards**: what the server takes from the browser's own doors (`/_quillo/rpc/`,
  `/_quillo/live`), from a proxy's headers, from the health addresses, and from another
  server when the program is the client (`http.*` against a hostile server).

## How this was done

The only file read was `USERGUIDE.md`. No source file, test, example or earlier report was
opened. Two programs were written from the guide: one with pages that put a query value
into every place markup has, `server fn`s, live loaders and helper routes; one whose routes
call `http.get` and `http.request` on an address the test gives. A hostile HTTP server was
written in Python for the second.

One thing to say plainly: to learn the address a page uses for live data, the page script
the running server sends (`/_quillo/r/<hash>.js`) was fetched over HTTP and searched for
`_quillo/live`. That is what any visitor's browser is sent; no file of the repository was
read for it.

Findings are numbered `F97-n` and carry no `Q-` number, as before.

## Result

No way in was found, and nothing above LOW. About 400 hostile values were sent; every one
that could have run script in a page, split a header, forged a log line, called a function
that is not a `server fn`, or listened to a topic no page was given was stopped. Six low
findings, the first two about one limit.

| # | Severity | Area | Finding |
|---|---|---|---|
| F97-1 | LOW | JSON, the guide | Valid JSON with many small values is "invalid JSON", silently in three places; the limit is written only under site calls |
| F97-2 | LOW | HTTP client | An answer whose JSON is refused by that limit still costs about ten times its size in memory |
| F97-3 | LOW | markup | `<script src>` refuses `javascript:` and takes `data:`; a Markdown link keeps `data:` |
| F97-4 | LOW | live data | A topic key is the same for every visitor and for ever |
| F97-5 | LOW | HTTP client | Two different `Content-Length`s, a negative one and one past 64 bits are accepted |
| F97-6 | LOW | small things | Log names, one message's wording, the `refresh` header |

Seen on the way: two FEEDBACK94 findings no longer reproduce on 0.8.17. A client's own
`X-Request-Id` is not taken (F94-5), and `href` now refuses `data:` (F94-6).

---

## F97-1 (LOW): valid JSON with many small values is called invalid, and mostly in silence

JSON stops parsing at 1,000,000 values, or at one value for each 8 bytes when the text is
over 8 MB. The numbers come from one sentence in the guide, under site calls ("more values
than JSON of its length may have (1,000,000, or one for each 8 bytes of an answer over
8 MB)"). The limit holds everywhere JSON is read, and nowhere else does the guide say so:
`json.parse`'s row lists bad JSON, `1e400`, half characters and 128 levels.

| Where | 1,000,000 values (`[0,0,…]`, 2 MB) | 1,000,001 values |
|---|---|---|
| `json.parse(s)` | a list | `invalid JSON: more values than JSON of its length may have at line 1 column 2000003` |
| `route POST /body { json: list }` | matches | **no match**: the next route answers (here a 422), nothing in the log |
| `http.get(url).json` | a list | **`null`**, the same as for a body that is not JSON |
| `POST /_quillo/rpc/total` (`xs: list<int>`) | runs | `400 the body must be a JSON array of arguments`, which it is |

By value size, for a text under 8 MB: 1,500,001 values of `10`, of `[]` or of `null` are
refused; for a larger one, 2,000,001 values of `1000` (10 MB) are refused and 3,000,001 of
`12345678` (27 MB) parse. So what is refused is long lists of short things: a bitmap, a
series of small counts, pairs of small coordinates, a sparse matrix.

| Impact | |
|---|---|
| Functionality | A valid document is refused; in a route and in `.json` nothing says why, and a program cannot tell "too many values" from "not JSON" |
| User | An import or a sync of a large dense list fails with "no match" or does nothing |
| Requests | None; the limit is what keeps one body from costing gigabytes |
| Security | None; it is a protection |

Recommendation: keep the limit; say it in `json.parse`'s row and under Routes and the HTTP
client; make the words say it is a limit, not bad JSON (`too many values for JSON of this
length: 1,000,001, the most is 1,000,000`); log once when a route's `json` pattern or an
answer's `.json` is given up for it; and have the `server fn` door answer with that reason.

## F97-2 (LOW): a refused answer still costs about ten times its size

`http.get` on a server that answers one list of small values, then `r.json`:

| Answer | `r.json` | Server's memory after the call |
|---|---|---|
| 60 MB of `x`, `text/plain` | `null` | 123 MB → 241 MB |
| 40 MB, `[0,0,…]` (20,000,001 values), `text/plain` | `null` | 241 → 679 MB |
| the same, `application/json` | `null` | 679 → 863 MB |
| 60 MB, `[{},{},…]` (another run) | `null` | 540 → 1,022 MB |

Each such call adds 400 to 480 MB while it runs, whatever the content type, and gives
`null`. Called again and again the memory levels off (1.2 GB after six calls in a row,
1.36 GB with six at once) and was not given back in the seconds watched after. Other requests
were answered in under a millisecond throughout. `--max-memory` was not set; the guide says
it holds the values as they are read.

For comparison, a 2 GB gzip bomb, an endless body and an endless chunked body were each
ended at 64 MiB with an error value and under 90 MB of memory.

| Impact | |
|---|---|
| Functionality | None |
| User | None |
| Requests | None seen; the loop stayed free |
| Security | A server the program fetches from (a webhook's address, a feed a user names) can make each call cost half a gigabyte with a 40 MB answer, inside every documented limit |

Recommendation: count the values before making them (one pass over the bytes is enough to
know the count will pass the limit), so that a refused text costs nothing; and give a
figure in the guide for what an answer's JSON may cost, next to the 64 MiB and 256 MiB
ones.

## F97-3 (LOW): `data:` where `javascript:` is refused

| Written | `javascript:alert(1)` | `data:…` |
|---|---|---|
| `<a href={v}>`, `<form action>`, `<iframe src>`, `<object data>`, `<embed src>`, `<use href>` | `about:blank#blocked` | `about:blank#blocked` |
| `<img src={v}>` | `about:blank#blocked` | kept (right: an image) |
| `<script src={v}>` | `about:blank#blocked` | **kept**: `src="data:text/javascript,alert(1)"` |
| `markdown_page("[x](…)")` | `about:blank#blocked` | **kept**: `href="data:text/html,%3Cscript%3E…"` |

In a `<script src>`, `javascript:` does nothing in a browser and `data:` runs. So the check
there stops the harmless one. A program that puts a visitor's value in a script's `src` has
other troubles (`//evil.example/x.js` passes too, as it must), so this is a gap in a net,
not a hole. The Markdown link is the same gap FEEDBACK94 found in `href`, left in the other
writer of links; current browsers refuse to open a `data:` page from a link.

Impacts: functionality, user, requests: none. Security: two places where the list of
refused schemes is shorter than elsewhere. Recommendation: one list for every writer of a
link, Markdown's included; in `<script src>`, refuse `data:` (and `blob:`).

## F97-4 (LOW): a topic key is the same for everyone, for ever

A page's live topics are signed: `/_quillo/live` answers `403 these live topics are not
signed for this page` to a topic with no key, a wrong key, another topic under a good key,
a topic added to a signed list, `db:*`, `*` and `room:*`. That held in every form tried.

The key itself is made from the topics alone, as far as can be seen from outside:

| Asked by | Key for `db:notes` |
|---|---|
| a visitor with no session | `7XCycBbKxxz7qB5q` |
| a signed-in visitor | `7XCycBbKxxz7qB5q` |
| a request with another `Host` | `7XCycBbKxxz7qB5q` |
| anyone, after the server restarted (same `QUILLO_SECRET`) | `7XCycBbKxxz7qB5q` |

So whoever once saw a page keeps, after signing out and for as long as the secret lasts,
the means to be told when its topics change: `{"seq":14,"changed":["room:vip"]}`. They are
told when, never what: the loader still runs with their own cookies. The guide says why a
page's marks are hashes ("so that a page kept by a cache stays valid"), and this may be the
same choice.

| Impact | |
|---|---|
| Functionality | None |
| User | None |
| Requests | None |
| Security | Someone who has left (signed out, removed from a room) can still watch how often and when a topic they knew changes |

Recommendation: say in the guide that a topic's name and its changes' times are not secret
from anyone who once had the page, so that topics are not named after private things
(`user:ana@example.com`).

Question: should a key for a topic watched in a run that read the visitor (`session()`)
be tied to that session, so that it ends with it?

## F97-5 (LOW): the HTTP client and a wrong `Content-Length`

| The hostile server answers | `http.get` gives |
|---|---|
| `Content-Length: 2` and `Content-Length: 5`, then `okXXX` | 200, body `ok` |
| `Content-Length: -1`, then `ok` | 200, body `ok` |
| `Content-Length: 99999999999999999999`, then `ok` and a close | 200, body `ok` |
| `Transfer-Encoding: chunked` with `Content-Length: 2` | 200, the chunked body (right) |
| 5,000 `100 Continue` answers, then a 200 | 200 |
| `HTTP/1.1 999 Weird` | status 999 |

HTTP says an answer with two lengths that differ, or a length that is no number, must be
refused, because two readers of one connection may then cut it at different places.
Impacts: functionality, user, requests: none seen. Security: low; it matters where the
client's connection to a server is shared or kept, which was not tested. Recommendation: an
error value for these three, as a cut chunked body already is (`server ended the chunked
response early`).

## F97-6 (LOW): small things

- **Names the log hides.** `password`, `token`, `api_key`, `apikey`, `access-token`,
  `user[password]` and percent-encoded spellings (`pass%77ord`, `%74oken`) are written
  `[hidden]`, in the text log and the JSON one. `passphrase`, `pin` and `csrf` are written
  out. Recommendation: add them to the list.
- **One message.** `the arguments' JSON it nests more than 128 deep` has a word too many.
- **The `refresh` header.** `respond` refuses a `location` of `javascript:`, as the guide
  says; `{ refresh: "0;url=javascript:alert(1)" }` goes out as written, and so does
  `<meta http-equiv="refresh" content={v}>`. Current browsers are understood to refuse
  script there; no browser was run to confirm it. Recommendation: treat the URL in a
  `refresh` as `location`'s.

---

## What held

- **Text into a page.** 22 values (tags, quotes, `</script>`, `</style>`, `</textarea>`,
  `</title>`, `<!--`, `]]>`, a NUL, U+2028, entities, `javascript:` with capitals, a
  leading space, a tab inside and a control character in front) into 17 places: text, a
  title, `id`, `class`, the `#id` shorthand, `title`, `data-*`, `href`, `src`, `srcset`,
  `action`, `formaction`, `style`, a `<textarea>`, a `<script>`, a `<style>`, SVG and
  MathML links, and a component's props and state. Nothing left its place.
- **Spread attributes.** From a visitor's JSON: `onclick`, `ONCLICK`, `onMouseOver`,
  `@click`, `srcdoc`, `data-qi`, `data-c`, `DATA-C`, `data-q-x`, keys with spaces, quotes,
  `>`, `/` or `=`, and an empty key are all left out; `href`, `src`, `formaction` and
  `xlink:href` are checked as written ones are; `name: "cookie"` is dropped on `<img>`.
- **Markdown.** Raw HTML (`<script>`, `<img onerror>`, `<svg onload>`, `<iframe srcdoc>`,
  `<details ontoggle>`) comes out as text; `javascript:` and `vbscript:` links, images,
  reference links and autolinks are blocked; a heading cannot end the `<title>`; a `lang`
  that is not a language tag is a 500 with the reason in the log.
- **Headers, redirects, cookies.** A line break, a lone CR or a NUL in a header's name or
  value, in a `content-type`, a `set-cookie`, a redirect or a download's file name is a
  runtime error, never a second header. `content-length` and `transfer-encoding` given by
  the program are not sent. `redirect` refuses `javascript:`, `data:` and a tab inside a
  scheme, and writes `/\evil.example` as `/%5Cevil.example`. A cookie's value is
  percent-encoded (`; Domain=…` and a line break included), and a name with `;`, `=`, a NUL
  or nothing in it is refused.
- **Errors and feeds.** An `err("<script>…")` goes out as JSON; a runtime error says
  `internal error`; a 404 does not repeat the path. A value in an RSS feed is escaped,
  `]]>` and `&ent;` included.
- **The log.** A line break or a terminal escape in a request line is written `\x1b`, `\n`;
  in the JSON log each request stayed one valid object, with quotes and braces in the path
  escaped.
- **The `server fn` door.** A plain `fn`, a builtin (`env`, `db.query`, `session`), a
  component, a type, `__proto__` and a name with `/../` are each `no server fn`. Any content
  type but JSON is 415, multipart included for a function with no file. A foreign `Origin`,
  `Origin: null`, a host that only starts with the server's, and `Sec-Fetch-Site:
  cross-site` and `same-site` are 403. `GET`, `PUT` and `OPTIONS` are 405, and a method
  override header is ignored. Arguments are checked all the way in (`"2"`, `2.5`, `1.0`,
  `true` and `null` are no `int`); a record takes its own fields and drops `admin`, `id` and
  `__proto__`; a role outside its list is a 400. 200 levels and 100,000 open brackets are
  refused at once; integer overflow is a 500 that says only `internal error`.
- **Compressed bodies.** A gzip body of 1 GB of text (4 MB sent) is a 413 in 0.03 s; one
  that grows more than 100 times is a 413; `deflate`, `br` and `gzip, gzip` are 415.
- **Live data.** As in F97-4: nothing unsigned is followed. A subscriber to `room:*` hears
  only a publish of `room:*`, not of `room:vip`. A topic holding a comma cannot be split
  into two. A loader that reads a header through a helper function, or the session, was
  not shared between visitors, and its answer is `private`. One client holds 256 live
  connections, as sockets or as plain waits, and the rest get 503 while pages answer.
- **Proxy headers.** Without `--trust-proxy`, `X-Forwarded-For`, `X-Forwarded-Proto`,
  `Forwarded`, `X-Real-IP` and `X-Forwarded-Host` change nothing. With it, the client is the
  nearest address that is not the proxy (`6.6.6.6, 1.2.3.4` is `1.2.3.4`), mapped IPv6
  forms of the proxy are passed over, and an entry that is no address (a port, brackets,
  markup, `999.1.1.1`) falls back to the peer. `X-Forwarded-Host` is never read.
- **Health addresses.** `/_quillo/health/queries` shows statements only with the token; a
  wrong, empty, lower-case-scheme, `Basic` or query-string token shows totals only;
  switching needs the token and a `POST`. `/_quillo/metrics` and `/_quillo/describe` are
  404 unless asked for; `/_quillo/src/`, `/_quillo/announce` and the service doors are 404
  or 403 with their reason.
- **The HTTP client.** A header field of 5 MB and 20,000 header fields are errors; a
  redirect loop ends at five; a redirect to `file:`, `ftp:`, `gopher:`, `javascript:`,
  `data:` or `unix:` is not followed (the 302 is the answer); a body sent a byte a second
  and a head sent slowly end at the call's `timeout`. A line break in a header's name or
  value, or in the method, is an error value before anything is sent; in a URL it is
  percent-encoded; the program's `content-length` and `transfer-encoding` are not sent.
  `file:` and `unix:` URLs are refused.

## Not tested

- A browser: every page was read as text, so what a browser does with `refresh` and with
  `data:` links is as understood, not as seen.
- Components made in the browser (after `navigate`), where escaping is the page script's.
- `raw()`, `page_head`, `site_headers` with a visitor's value, translations.
- `--max-memory`, which the guide says would hold F97-2.
- `http.stream`, `save:`, `cache:` and `public_only` against the hostile server (the last
  was covered in FEEDBACK94), and the client over HTTP/2 and HTTP/3.
- `--register` and `/_quillo/announce` with a signed message; `--instances`.

---

## Status

Assigned `Q-1480`–`Q-1484` in `feedback/INDEX.md`. Findings `F97-1`–`F97-6` resolved in `src/value.rs`, `src/builtins.rs`, `src/interp.rs`, `src/client/runtime.js`, `src/server.rs`, `src/fetch.rs`, `USERGUIDE.md`, and `book/` (and covered in `tests/feedback96_97.rs`).
