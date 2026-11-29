# FEEDBACK96: the doors between programs, and hostile images, checked from the user guide alone

Date: 2026-11-29
Binary: `quillo 0.8.16 (ef8ebd5, 2026-11-29)`, `target/release/quillo` as built at 21:06, macOS
(Darwin 25.6, arm64).

The fourth report of the day. FEEDBACK93 took the network protocols, FEEDBACK94 the
surface a visitor reaches, FEEDBACK95 the database and what a request may run. This one
takes the doors a program opens to other programs, which a visitor is not meant to reach:
the tools door for AI clients (`/_quillo/mcp`), signed calls between services, tokens from
an identity provider, a mounted program's session; and images, the one kind of visitor
file that the server decodes.

## How this was done

The only reference was `USERGUIDE.md`. No source file, test, example or earlier report was
opened. An app was written from the guide with two tools (`fn mcp`, `server fn mcp`), a
page-only `server fn`, a `service billing`, a `mount /notes` and an image upload route.
`billing.qwe` ran as a server of its own (`--as-service`) with `accept_calls { jwt: {
issuer, audience, secret } }` and one function `for ["shop"]`. A small relay between the
app and the service wrote down one real signed call, which was then replayed and altered.
Tokens were forged in Python; images were built byte by byte.

Findings are numbered `F96-n` and carry no `Q-` number, as before.

## Result

No way in was found, and nothing above LOW. About 120 attacks on the three doors and 14
hostile images were answered as the guide says. Five low findings, three of them the guide
and the server saying different things.

| # | Severity | Area | Finding |
|---|---|---|---|
| F96-1 | LOW | tools door | A cookie caller may send any content type; a `server fn` call must send JSON |
| F96-2 | LOW | tools door | `end_session()` ends the session's tokens, but the cookie itself still opens the door |
| F96-3 | LOW | services, the guide | A signed call sent again gets its first answer (200), where the guide says 409 |
| F96-4 | LOW | images, the guide | Conversion stops at 40 megapixels; the guide gives 12,000 pixels a side and 512 MiB |
| F96-5 | LOW | images | An error text that is a library's own structure |

A sixth point is about the earlier reports, not this one: see "FEEDBACK93 on 0.8.16" at the
end.

---

## F96-1 (LOW): the tools door takes a cookie call of any content type

A page's call to a `server fn` is refused without `content-type: application/json` (415).
That matters because a page on another site can send a JSON content type only after the
browser has asked the server's leave (a preflight), which Quillo never gives. The tools
door, which does more than a page's function may, does not ask for it:

```sh
curl -X POST localhost:18911/_quillo/mcp -H "cookie: $SESSION" -H 'content-type: text/plain' \
     -H 'MCP-Protocol-Version: 2026-07-28' -H 'Mcp-Method: tools/list' -d "$LIST"
# 200, the list of tools
```

The door is still closed to other sites by its other checks: a foreign `Origin` or
`Sec-Fetch-Site` is 403 with a cookie and with a token alike, the session cookie is
`SameSite=Lax`, and the `MCP-Protocol-Version` header cannot be sent cross-site without a
preflight either. So this is one layer missing out of four, not a hole.

| Impact | |
|---|---|
| Functionality | None |
| User | None |
| Requests | None |
| Security | None found; the door has one check fewer than the calls it is built on |

Recommendation: 415 for a body that is not `application/json`, as `/_quillo/rpc/` answers.

## F96-2 (LOW): after `end_session()`, the cookie still opens the tools door

| After `GET /logout` (`end_session()`) | Tools door |
|---|---|
| The token made in that session | 401, `it was revoked, its session ended...` |
| The session cookie itself, sent again | **200** |

The guide says both things: `end_session()` "ends the session's MCP tokens", and "a copy of
the cookie someone kept stays valid until it expires". Each is true. Together they mean the
weaker credential, a token the person pasted into one AI client, ends at sign-out, and the
stronger one, the cookie, does not: someone who copied the cookie keeps the tools for up to
30 days after the person signed out.

| Impact | |
|---|---|
| Functionality | Signing out does not close the door it appears to close |
| User | A person who signs out on a shared machine has not ended tool access from a copied cookie |
| Requests | None |
| Security | A stolen cookie outlives sign-out at the tools door, which can change data |

Recommendation: the door could refuse a cookie whose session was ended, by the hidden id
the guide says a session cookie carries, kept where ended tokens are kept. The guide's advice (keep
an id in the session and check it in the database) covers routes, not the door, which
checks the cookie before any of the program's code runs.

Question: should `end_session()` end the cookie at the tools door, as it ends the tokens?

## F96-3 (LOW): a signed service call sent again is answered, not refused

One real call from the app to the service was captured on the wire:

```
POST /_quillo/service/invoice
x-quillo-to: billing
x-quillo-call: cc2551a3e0af7527
x-quillo-caller: app
x-quillo-service: v=3,kid=,t=1795964663,sig=f99c72…
["first",1200]
```

Sent again exactly, it answers `200` with the first answer (`"n":1`), at once and again 15
minutes later. The function did not run again: the service's counter did not move. The
guide says, under Idempotent requests, "The same signed call sent again is refused (409)".

Every change to it was refused with 401: a new call id, another body, another function,
`x-quillo-caller: shop`, another `x-quillo-to`, a later timestamp, a raised deadline, `v=1`
and `v=2` with the same signature, no signature, and the same call sent to the app's own
port. So the signature covers the id, the body, the function, the caller, the target and
the time.

| Impact | |
|---|---|
| Functionality | The guide and the server differ on a replay |
| User | None |
| Requests | None |
| Security | Someone on the path between two programs can ask for an answer they already saw; over plain `http://`, which is what `--service-url http://…` and `--join` use, they saw it the first time |

Recommendation: decide which it is and say so in the guide. Giving the kept answer is what
makes a retry safe; a 409 would be right for a call whose timestamp is past its window.
How long the answer is kept was not measured beyond 15 minutes.

## F96-4 (LOW): the conversion limit is 40 megapixels

The guide: "Decoding is limited to 12,000 pixels a side and 512 MiB". An 11,000 × 11,000
PNG (a 120 KB file) is inside both, and `image.info` reads it, but:

```
image.convert: the image is 11000×11000, more than the 40 megapixels converted
```

A 6,300 × 6,300 one (39.7 megapixels, a 154 KB file) converts in 0.2 s. The tighter limit
is the better one: twelve of those sent at once took 722 MB at the peak and 0.65 s in all,
four at a time as the guide says, and a plain page answered in 0.4 ms meanwhile. The guide
should give the number the server uses, since a program that takes photos from phones
(48 and 50 megapixel cameras are common) will meet it.

## F96-5 (LOW): a library's own words in an error

A file that starts with a PNG signature and goes on as HTML gives this from `image.info`:

```
image: Format error decoding Png: ChunkType { type: ipt>, critical: false, private: true,
reserved: true, safecopy: true } chunk appeared before IHDR chunk
```

The guide's upload example answers such a file with its own sentence, so a visitor does
not see this; a program that shows `error(info)` does. FEEDBACK93 (F93-17) has the same
kind of text from the HTTP client.

---

## What held

- **The tools door, who may call.** No credentials, a session with no `user`, `Basic` in
  place of `Bearer`, a token in the query string, the session cookie's value sent as a
  token, a token with one character changed and one cut short: all 401. A foreign `Origin`
  or `Sec-Fetch-Site`: 403, with a cookie and with a token. `GET`: 405.
- **The tools door, what may be called.** A page's `server fn`, a plain `fn`, a builtin
  (`env`) and the service's function (`billing.refund`) are each `Unknown tool`. Wrong
  types and an argument the tool does not have (`__proto__`) are errors that name them. A
  batch of two messages, a missing version header, and an `Mcp-Name` or `Mcp-Method` that
  differs from the body are refused. `resources/read` of `file:///etc/passwd` is `Method
  not found`.
- **The tools door, how often.** 70 calls in a row from one user: 60 answered, 10 with
  429. A new session for the same user is still limited. Listing the tools is not counted.
- **Signed service calls.** As in F96-3: nothing but the exact bytes passes. A page cannot
  call a service's functions (`/_quillo/rpc/` on the service is 404, with the reason).
  With `accept_calls` naming callers by token, a call signed with the shared secret has no
  name (`{ name: "", by: "quillo" }`), as the guide says.
- **Tokens from an identity provider.** `alg: none`, `None`, HS384, a wrong key, an empty
  key, a stripped signature, no `exp`, expired by two minutes, another audience, another
  issuer, `nbf` an hour ahead: each 401 with its reason. Expired by 30 s passes, inside the
  minute's leeway the guide states. An `aud` list holding the service passes. `jku` and a
  `kid` of `../../etc/passwd` in the header are ignored. A good token whose `sub` is
  `mallory` reaches a function `for ["shop"]` as 403.
- **A mounted program.** Its session cookie is `__Host-notes.quillo_session`. Its value
  under the app's cookie name is no session in the app, and the app's under its name is
  none in it. `/notes/../me`, an encoded slash and `/NOTES/me` are 404.
- **Images.** A PNG that claims 60,000 × 60,000 in a 100-byte file, one 12,001 wide, and a
  GIF of 65,535 × 65,535 are refused in under a millisecond before anything is allocated.
  A text file named `.jpg` and an SVG are not images. A truncated PNG fails at conversion
  with an error value, and so does a malformed GIF of 50,000 frames. PNGs carrying 200 MB of
  compressed text (`zTXt`, `iTXt`) convert normally and the text is never inflated: memory
  did not move.
- **The channel ticket.** A foreign `Origin` is 403.

## Not tested

- OAuth and `jwks` over the network (RS256, ES256, EdDSA keys fetched from a provider),
  mutual TLS between services, `keys` in `accept_calls`, `--join` and `--split`.
- A bearer token replayed with a new call id: the replays here reused one call id, and were
  answered from the service's record without running again.
- `confirm` and `about` in tools, tools of a `service mcp`, `quillo mcp` over stdio.
- Channel messages themselves: the guide gives one frame's shape, not the protocol.
- EXIF in converted images (whether a photo's location survives `image.convert`); no tool
  here could write EXIF.
- WebP and JPEG bombs; only PNG and GIF were built by hand.

## FEEDBACK93 on 0.8.16

During the day another session rebuilt the binary from 0.8.15 to 0.8.16. FEEDBACK93 ran on
0.8.15; FEEDBACK94, 95 and this report ran on 0.8.16 (the headers of 94 and 95 said 0.8.15
at first and were corrected). The main FEEDBACK93 findings were sent again to 0.8.16:

| Finding | On 0.8.16 |
|---|---|
| F93-1, HTTPS HTTP/1.1 cuts at 64 KiB | same: 65,279 of 100,000 bytes; 65,143 of a 1 MB file |
| F93-2, `wt-ticket` panics under `--https` | same: 500 and a panic in the log |
| F93-3, only the last `cookie` field is read | same, on HTTP/2 and HTTP/3 |
| F93-4, a failing stream ends cleanly | same: curl exits 0 on HTTP/2 and HTTP/3, 18 on HTTP/1.1 |
| F93-9, 120 headers on HTTP/2 | same: answered |
| F93-10, no `date` on HTTP/2 | same |

The others in FEEDBACK93 were not sent again.

---

## Status

Assigned `Q-1470`–`Q-1473` in `feedback/INDEX.md`. Findings `F96-1`–`F96-5` resolved in `src/mcp.rs`, `src/session.rs`, `src/imaging.rs`, `src/builtin_docs.rs`, `USERGUIDE.md`, and `book/` (and covered in `tests/feedback96_97.rs`).
