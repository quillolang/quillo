# Headers, cookies and sessions {#headers-cookies-sessions}

Read `request.headers`, set response headers with `respond(...)`, store cookies with `set_cookie` (HttpOnly + Secure + SameSite=Lax by default), and keep signed sessions with `set_session` / `session()`.

```quillo
// Quick start: headers, cookies, signed sessions
route GET /me {
    let lang = request.headers["accept-language"] ?? "en"
    let theme = cookie("theme") ?? "dark"
    { user: session().user, lang, theme }
}

route POST /theme { form: { theme: str } } {
    set_cookie("theme", theme, { max_age: "1y" })
    redirect("/")
}

route POST /login { set_session({ user: 42 }); redirect("/me") }
route POST /logout { end_session(); redirect("/") }
```

## Reading request headers

`request.headers` is a map of the request's headers, names in lower case. A header
sent twice keeps the last. It is read in a route or a `server fn`; a helper gets
`request` as an argument.

```quillo
route GET /whoami {
    let lang = request.headers["accept-language"] ?? "en"
    {
        host: request.headers.host,
        language: trim(first(split(lang, ","))),
        agent: request.headers["user-agent"],
        ip: request.ip,
    }
}
```

- Names with a `-` are read as `request.headers["user-agent"]`; the others as fields,
  `request.headers.host`.
- Values are text. A pattern (next section) converts them, as it does query values.
- `request.ip` is the TCP peer. Behind a proxy that is the proxy, and Quillo never
  reads `X-Forwarded-For` by itself, since anyone can send one. When the proxy is the
  only way in, read it yourself:

```quillo
fn visitor(req: map) -> str = trim(first(split(req.headers["x-forwarded-for"] ?? req.ip, ",")))

route GET /ip = visitor(request)
```

- An `x-request-id` the proxy sends is kept and echoed on the answer; without one,
  Quillo makes one.
- A request head over 64 KiB, or with more than 100 headers, is answered 431 before any
  route runs.

## Choosing a route by its headers

A route line can carry a request pattern. The route matches only when the headers fit;
otherwise matching goes on to the next route, so a last route can answer the rest:

```quillo
route GET /api/users { headers: { host: "api.example.com" } } = all_users()

route POST /hooks { headers: { "x-hub-signature-256": str } } {
    let sig = request.headers["x-hub-signature-256"]
    if !crypto.equal(sig, `sha256=${crypto.hmac(env("HOOK_SECRET"), request.body)}`) { reply 401 { error: "bad signature" } }
    handle_hook(request.json)
    { ok: true }
}
route POST /hooks = reply 401 { error: "no signature" }
```

A pattern on the host is the way to serve several hosts from one program; for one
database per host, see [Many tenants](#many-tenants).

## Header checks as middleware

A check is a function that gives the request back or ends it with `reply`. It goes
in a route as a pipeline stage, or before a whole set of routes as the middleware of a
`routes` group, which also gives them a shared prefix (see [Route
groups](#routes-route-groups)). `reply` ends the request from anywhere, a helper
included.

```quillo
let api = {
    key: (req) =>
        req.headers.authorization == `Bearer ${env("API_TOKEN")}`
            ? req
            : reply 401 { error: "unauthorized" },
    json: (req) =>
        starts_with(req.headers["content-type"] ?? "", "application/json")
            ? req
            : reply 415 { error: "send JSON" },
}

route GET /api/private = request | api.key | (r) => { ok: true, from: r.ip }
route POST /api/items = request | api.key | api.json | (r) => add_item(r.json)
```

The same checks once, for every route under `/api`:

```quillo
routes /api | api.key {
    route GET /private = { ok: true, from: request.ip }
    routes /items | api.json {                       // groups nest: one more check for these
        route POST / = add_item(request.json)
    }
}
```

As a group's middleware, a check that gives back a map of its own, `{ error:
"unauthorized" }`, rather than replying it, is a 500 that names it *(since 0.7: the
route ran)*.

For a page rather than an API, the check redirects instead: a `reply` with a status and
a `redirect` goes to the login page from inside the helper (see
[Sessions](#sessions)).

## Setting response headers

A route sets headers by returning `respond(status, body, headers)`. Streams and events
take theirs in their options.

```quillo
route GET /api/stats = respond(200, site_stats(), { "cache-control": "public, max-age=60" })

route GET /export.csv = respond(200, csv_text(), {
    "content-type": "text/csv; charset=utf-8",
    "content-disposition": "attachment; filename=\"export.csv\"",
})

route GET /log = stream((out) => { for line in tail_log() { out(line) } },
    { type: "text/plain", headers: { "cache-control": "no-store" } })
```

- Header names are lower case. A name or value with a line break is a runtime error,
  so text from a request cannot add headers of its own.
- A header's value is text, or a number. `null` means no such header: none is sent, not
  even the one Quillo would send itself, so `{ "cache-control": null }` leaves out the
  `private` a page with a session gets. A header the route does not name keeps Quillo's.
  A list is one header per item for `set-cookie` alone (`{ "set-cookie": ["a=1", "b=2"]
  }` sends two), and an error for any other header, as a map is.
- `content-length`, `transfer-encoding`, `connection` (only `"close"` on HTTP/1.1 is acted on),
  `keep-alive`, `proxy-connection`, `te`, `upgrade` (outside 101) and `date` are the server's,
  whatever is given. `server: Quillo` is sent unless the route or `site_headers` sets
  `server` (`null` for none, a text in its place; the route's own wins) *(since 0.8.10:
  `site_headers` could not take it away)*; `x-request-id` and
  `x-content-type-options: nosniff` are added unless the route names them.
- A `location` that is a `javascript:`, `vbscript:` or `data:` URL is refused, in
  `respond`, `stream`, `events` and `site_headers` as in `redirect`.
- `stream` and `events` refuse a status that has no body (204, 205, 304), so no
  function runs after a head that says nothing follows.
- Setting `content-encoding` turns off Quillo's gzip for that answer.
- A plain value (html, a map, a str) gets the default headers and no way to add one:
  switch that route to `respond` when it needs a header.
- A helper cannot add a header: only what the final `respond`, `stream` or `events` is
  given goes out. The exception is cookies, below.

`reply status respond(...)` keeps the headers and body of the `respond` with the new
status, so a helper can answer with headers too:

```quillo
fn open_for_business() {
    if env("MAINTENANCE") == "1" {
        reply 503 respond(503, "Back in a minute", { "retry-after": "60" })
    }
}

route GET /checkout { open_for_business(); <CheckoutPage/> }
```

**CORS.** Browsers ask with an `OPTIONS` request before a cross-site call. Quillo
answers an `OPTIONS` on a path a route has with `204` and `Allow`, but writes no
`access-control-*` header, so the browser refuses the call. Declare the route and send
the headers on the answers too:

```quillo
let CORS = {
    "access-control-allow-origin": "https://app.example.com",
    "access-control-allow-methods": "GET, POST",
    "access-control-allow-headers": "content-type, authorization",
}

route OPTIONS /api/rest:path = respond(204, null, CORS)
route GET /api/items = respond(200, items(), CORS)
```

**Content Security Policy.** A header on the page's route, or set by the proxy in front,
decides where the page may load from:

```quillo
route GET /app = respond(200, <Page><Home/></Page>, { "content-security-policy": "default-src 'self'; img-src 'self' data:" })
```

Quillo's own inline scripts pass such a policy *(since 0.8.6: they were refused, and no
component ran)*: each is named by its hash in `script-src` (made from `default-src` when the
policy has none), an island's `display:contents` is a hashed `<style>`, and links are
prefetched with `fetch`. The program's own inline scripts are not added: give them a hash or
a nonce of yours, or put them in a file. A policy in a `<meta http-equiv>` is not read: send
it as a header.

## Cookies

`set_cookie(name, value, options)` adds a `Set-Cookie` to the answer, whatever the route
returns, from anywhere in the request. `cookie(name)` reads one the browser sent, or
null; `request.cookies` is all of them. A page that reads either, or the `cookie` or
`authorization` header, is the visitor's: it goes out with `Cache-Control: private` and
`Vary: Cookie`, as one made with `session()` does, so a cache in front keeps it for no
one else *(since 0.7: one that read `request.cookies` or the headers was not)*. A route
that sets `cache-control` itself has it made `private`, its time kept for the browser
*(since 0.8.6: it kept its own, `public` included)*, and `quillo check` says so where it
is written.

```quillo
route POST /theme { form: { theme: str } } {
    set_cookie("theme", theme, { max_age: "1y" })
    redirect("/")
}

route GET / = <Page theme={cookie("theme") ?? "light"}><Home/></Page>

route POST /theme/reset { delete_cookie("theme"); redirect("/") }
```

The options, and what a cookie is without them:

| option | default | takes |
|---|---|---|
| `max_age` | none: the cookie lasts until the browser closes | seconds, or a duration: `"30d"` with `s`, `m`, `h`, `d`, `w`, `y` |
| `path` | `/` (or the prefix the program is served under: `quillo run main.qwe --base /shop`, or a mounted program's path) | a path starting with `/`, with no space, `;`, control character or letter past ASCII (percent-encode them) |
| `domain` | the host only | a host name, letters, digits, `.` and `-` |
| `http_only` | `true`: the page's scripts cannot read it | `false` to let them |
| `secure` | `true`: sent over HTTPS only | `false` |
| `same_site` | `"Lax"` | `"Lax"`, `"Strict"` or `"None"` |

- Values are percent-encoded on the way out and decoded when read, so any text fits.
  A cookie of more than 3,900 bytes as sent is an error, as browsers drop it with its
  attributes.
- Another option is an error, when the program runs and in `quillo check` for one
  written out; Express's and the header's spellings are told the name here:
  `` `set_cookie` has no option `sameSite`: write it `same_site` `` (`maxAge`,
  `Max-Age`, `httpOnly` alike).
- `same_site: "None"` makes the cookie `Secure` whatever was asked: browsers take it
  no other way.
- A name starting `__Host-` or `__Secure-` (in any case) keeps its prefix's rules, or
  browsers drop the cookie: it is `Secure`, with `--watch` and `--plain-http` too, and
  a `__Host-` one is at `Path=/` with no `Domain`. Asking otherwise (`secure: false`, a
  `domain`) is an error: `` a `__Host-` cookie has no domain ``.
- `delete_cookie(name, { path, domain })` must name the path and domain the cookie was
  set with, or the browser keeps it. It takes `http_only`, `secure` and `same_site` too,
  and `max_age` only as 0. It is `Secure` when the request came over HTTPS (a proxy
  `--trust-proxy` names says `X-Forwarded-Proto: https`, or under `quillo fcgi` the web
  server's `HTTPS` is on), when the name needs it, or with `secure: true`, so a cookie set
  with `secure: false` can be removed over plain HTTP *(since 0.8.7: anyone's
  `X-Forwarded-Proto` decided it)*.
- A cookie replaces another set in the same request only at the same name, path and
  domain, as browsers keep them: `delete_cookie("theme", { path: "/old" })` and then
  `set_cookie("theme", "dark")` send both.
- The `Cookie` header is read as browsers send it: a name sent twice gives the first
  (the cookie of the longer path), spaces around `=` belong to neither side, and one
  pair of quotes around a value is taken off.
- `cookie(name)` works in any function the request runs, so a helper that reads the
  visitor's time zone from a cookie need not be handed `request`. Outside a request (a
  job, a script) it is null.
- `Secure` is left out in desktop apps, and when the program is started with `quillo run
  main.qwe --watch` or `quillo run main.qwe --plain-http` (options of `quillo run`; see
  [the options](#running-quillo)), where the site is served over plain HTTP. In production a browser drops a `Secure` cookie
  that comes over plain HTTP from anywhere but `localhost`, so a site reached as
  `http://10.0.0.5:8080` cannot keep anyone signed in; the server says so once when it
  happens. Serve the site over HTTPS (a proxy in front, sending
  `x-forwarded-proto: https`, and named with `--trust-proxy`: that header is believed from
  its address alone *(since 0.8.7)*, and the first time one from another address would have
  counted, the log says so once, with that address).

A cookie the page's script reads, for a preference the browser applies before the page
is rendered again:

```quillo
route POST /tz { form: { tz: str } } {
    set_cookie("tz", tz, { max_age: "1y", http_only: false })
    { ok: true }
}
```

Keep secrets out of plain cookies: the browser, and anything on the machine, can read
them. For "remember me", store a random token in the database and put only the token in
the cookie:

```quillo
route POST /remember with db, random, time {
    let id = session().user ?? reply 401 "Log in first"
    let token = crypto.token()
    db.exec("insert into remember (token, user_id, expires) values (?, ?, ?)", token, id, now() + 90 * 24 * 60 * 60 * 1000)
    set_cookie("remember", token, { max_age: "90d", same_site: "Strict" })
    { ok: true }
}

fn user_from_remember() {
    let token = cookie("remember") ?? return null
    let row = db.one("select user_id from remember where token = ? and expires > ?", token, now())
    row.user_id
}
```

## Sessions

A session is a map the server keeps for a visitor, in a cookie it signs with
HMAC-SHA256. The browser holds it and sends it back; it can read it, so keep secrets
out, but it cannot change it, since the signature would no longer match.

```quillo
route POST /login { form: { email: str, password: str } } with db {
    let user = db.one("select * from users where email = ?", email)
    let ok = crypto.verify_password(password, user.password_hash)   // as long for a stranger's null
    if user == null || !ok { reply 401 "Wrong email or password" }
    set_session({ user: user.id })
    redirect("/")
}

route GET /me with db {
    let id = session().user ?? reply 401 "Log in first"
    db.one("select id, name from users where id = ?", id)
}

route POST /logout { end_session(); redirect("/") }
```

- `set_session(map, { max_age })` replaces the session. It lasts 30 days unless
  `max_age` says otherwise, in seconds or a duration (`"12h"`).
- `session()` gives the map, or `{}` when there is none, in any function the request
  runs: a route, a `server fn` a component calls, a helper, a pipeline stage. Outside a
  request it is `{}`.
- `end_session()` and `set_session(null)` forget it: the cookie is removed from the
  browser.
- The cookie holds the whole session as JSON, with its expiry, signed; one over about
  3,900 bytes signed is a runtime error. Keep an id in the session and the rest in the
  database.
- Two requests of one visitor that set the session at once each start from the cookie
  the browser sent, and the browser keeps the last cookie it is given: what the other
  added is lost. Twenty adds to a cart kept in the session, sent at once, each
  `set_session({ ...s, cart: (s.cart ?? []) + [item] })`, kept one item. Keep what must
  not be lost (a cart, a draft) in a table, keyed by an id in the session.

**Requiring a session.** One helper, used by every page that needs a visitor. `reply`
with a status and a `redirect` ends the request from inside it:

```quillo
fn me() -> map? = session().user == null ? null : db.one("select id, name from users where id = ?", session().user)

fn me_or_login(back: str) = me() ?? reply 303 redirect(`/login?next=${url_encode(back)}`)

route GET /account with db = <AccountPage me={me_or_login("/account")}/>
route GET /orders with db = <OrdersPage me={me_or_login("/orders")}/>
```

For a `server fn`, which a component calls from the browser, answer with an error value
the page can show instead of a redirect:

```quillo
server fn save_note(text: str) -> map {
    let id = session().user ?? return err("Sign in first")
    db.exec("insert into notes (user_id, text) values (?, ?)", id, text)
}
```

**Signing in from a component.** A `server fn` can call `set_session` too: the cookie
is set on the answer to the call, and the pages the visitor opens next carry it.

```quillo
server fn sign_in(email: str, password: str) -> map {
    let user = db.one("select * from users where email = ?", email)
    let ok = crypto.verify_password(password, user.password_hash)
    if user == null || !ok { return err("Wrong email or password") }
    set_session({ user: user.id })
    { name: user.name }
}

component LoginForm() {
    state email = ""
    state password = ""
    state problem = null
    <form onsubmit={() => {
        let r = sign_in(email, password)
        if is_err(r) { problem = r.error } else { navigate("/") }
    }}>
        <input name="email" value={email}/>
        <input name="password" type="password" value={password}/>
        <p.hint>{problem}</p>
        <button>Sign in</button>
    </form>
}
```

**How long it lasts, and renewing.** A session ends when its time is up, however often
the visitor comes back: `session()` reads the cookie and never sends it again. For a
session that lasts while it is used, call `set_session` again on the requests that
count as use. Once a day is enough, and keeps the cookie from being sent with every
answer. Renewing on a `GET` is a write `quillo check` warns of (see [Requests from other
sites](#requests-from-other-sites)); here it is meant, and `writes` says so:

```quillo
fn touch() {
    let s = session()
    let day = 24 * 60 * 60 * 1000                      // now() is milliseconds
    if s.user != null && now() - (s.at ?? 0) > day {
        set_session({ ...s, at: now() }, { max_age: "30d" })
    }
}

route writes GET /dashboard { touch(); <Dashboard me={me_or_login("/dashboard")}/> }
```

**Signing out everywhere.** `end_session()` removes the cookie from one browser; a copy
someone kept stays valid until it expires. To end sessions on the server (a stolen
laptop, a password change), keep a session id in the session and check it against the
database:

```quillo
route POST /login/anywhere { form: { email: str, password: str } } with db, random, time {
    let user = check_password(email, password) ?? reply 401 "Wrong email or password"
    let sid = crypto.token()
    db.exec("insert into sessions (id, user_id, created) values (?, ?, ?)", sid, user.id, now())
    set_session({ user: user.id, sid })
    redirect("/")
}

fn me_checked() -> map? {
    let s = session()
    if s.sid == null { return null }
    db.one("select u.id, u.name from sessions s join users u on u.id = s.user_id where s.id = ?", s.sid)
}

route POST /logout/everywhere with db {
    let id = session().user ?? reply 401 "Log in first"
    db.exec("delete from sessions where user_id = ?", id)
    end_session()
    redirect("/")
}
```

**The key.** Set `QUILLO_SECRET` to a long random string (`crypto.token()` makes one)
and use the same one on every server behind a load balancer. Without it a random key is
made at start, so sessions end when the server restarts; under `--watch` the key is kept in
`.quillo/.quillo-secret` beside the program, so a restart while you work keeps you signed in
*(since 0.8.5)*. The server warns at start when
the secret is shorter than 32 bytes: a short one can be guessed offline from one signed
cookie.

**The cookie itself.** In production the session cookie is `__Host-quillo_session`:
browsers take a cookie with that prefix only from the very host, over HTTPS, so a
sibling subdomain (another tenant's site) cannot plant one. A program mounted under a path
has one of its own, with the path in its name and `Path=/`: `__Host-shop.quillo_session`
for `mount /shop` *(since 0.8.9: it was `quillo_session` at `Path=/shop`, which a sibling
subdomain could plant)*. With `--watch`, `--plain-http` or under `--base` it is
`quillo_session`, with the program's path. The signature covers the expiry, the tenant and
the program's mount point, so a session is no session past its time, for another tenant, or
in another mounted program, its channels' handlers included. A request with two session
cookies that are both valid here has no session: one of them was planted.

## Requests from other sites

The browser sends the session cookie with every request to the site, from a page of
another site too. Quillo tells them apart, so that a page elsewhere cannot act as the
visitor:

- **A form from another site is refused.** A `POST`, `PUT`, `PATCH` or `DELETE` with a
  form, multipart or plain-text body that the browser marks as cross-site
  (`Sec-Fetch-Site`, or an `Origin` naming another host) gets a 403 before any route runs.
  JSON from another site needs the browser to ask first, which nothing here answers. A
  path that must take such posts (a payment provider's return, a single sign-on callback)
  is named at the top of the program: `allow_cross_site("/sso")`.
- **The scheme counts too** *(since 0.8.7: the hosts alone were compared)*. Where a proxy
  `--trust-proxy` names says the scheme (`X-Forwarded-Proto`), or under `quillo fcgi` the
  web server does, an `Origin` alone must name it as well: `http://example.com` and
  `https://example.com` are two sites. A write refused for the scheme alone is said once
  in the log.
- **A `GET` that writes is warned of** *(since 0.8.7)*. A link on another site, in an email
  or in a chat opens a `GET` with the visitor's session (browsers send `SameSite=Lax`
  cookies when a link is followed). So `quillo check` warns of a `GET` (or `ANY`) route
  that surely writes (the database, a global, the session or a cookie, a file, `publish`,
  `notification.send`, a service) and reads who the visitor is (`session()`, `cookie()`,
  the request's headers), there or in a function, component or middleware it goes
  through. A request pattern reads them when any of its `|` alternatives takes the
  headers or cookies, or one under `as`, so `route GET /seen { query: { who: str } } |
  { cookies: { who: str } } { ... }` that writes is warned of *(since 0.8.8: it was not)*.
  A write is followed through `http.stream` with a `method` that writes or a `body`,
  `http.request` whose method a `let` holds, `udp.send`, `udp.reply`, `channel.send` and
  `channel.broadcast`, SQL a `let` holds, and a function a `let` holds (`let w =
  save_visit`, then `w(session().user)`) *(since 0.8.9: these were not seen)*.

The renewal of a session above, written without `writes`, is warned of so:

```text
main.qwe:9: warning: `GET /dashboard` writes (`set_session`, in `touch`) and reads who the visitor is (`session()`, in `touch`): a link on another site, in an email or in a chat runs it with their session (`SameSite=Lax` cookies go with a followed link). Make it a `POST`, or, if the write is meant (a confirm-your-address link, a sign-in callback, a presence ping), tag it: `route writes GET ...`
```

Make such a route a `POST`, from a form or a button. Where the write is meant, say so
after `route`: `route writes GET /confirm/code:str = ...`; after `routes`, `writes` tags each
`GET` and `ANY` route of the group. Three or more routes warned of through one write (a
helper they all call) are said once, at the write.

## Putting it together

A small program with a sign-in, a theme cookie, a sliding session and an API behind a
token. Run it, then `curl -c jar -b jar` through the routes.

```quillo
db.open("app.db")
db.migrate("migrations")

let api = {
    key: (req) => req.headers.authorization == `Bearer ${env("API_TOKEN")}` ? req : reply 401 { error: "unauthorized" },
}

// Only a path on this site: "//evil.example" starts with "/" too, and is another site.
fn local(next: str) -> str = starts_with(next, "/") && !starts_with(next, "//") && !contains(next, "\\") ? next : "/"

fn me() -> map? = session().user == null ? null : db.one("select id, name from users where id = ?", session().user)
fn me_or_login(back: str) = me() ?? reply 303 redirect(`/login?next=${url_encode(back)}`)

fn touch() {
    let s = session()
    let day = 24 * 60 * 60 * 1000
    if s.user != null && now() - (s.at ?? 0) > day { set_session({ ...s, at: now() }, { max_age: "30d" }) }
}

view Page(theme: str, children) =
    <html><body class={`theme-${theme}`}>{children}</body></html>

route writes GET / with db, time {
    touch()
    <Page theme={cookie("theme") ?? "light"}>
        {me() != null ? <p>Hello, {me().name}. <a href="/account">Account</a></p> : <a href="/login">Sign in</a>}
        <form method="post" action="/theme">
            <select name="theme"><option>light</option><option>dark</option></select>
            <button>Change theme</button>
        </form>
        {me() != null && <form method="post" action="/logout"><button>Sign out</button></form>}
    </Page>
}

route GET /login ? { next: str = "/" } =
    <Page theme={cookie("theme") ?? "light"}>
        <form method="post" action="/login">
            <input type="hidden" name="next" value={next}/>
            <input name="email"/> <input name="password" type="password"/>
            <button>Sign in</button>
        </form>
    </Page>

route POST /login { form: { email: str, password: str, next: str = "/" } } with db, time {
    let user = db.one("select * from users where email = ?", email)
    let ok = crypto.verify_password(password, user.password_hash)
    if user == null || !ok { reply 401 "Wrong email or password" }
    set_session({ user: user.id, at: now() })
    redirect(local(next))
}

route GET /account with db = <Page theme={cookie("theme") ?? "light"}><p>Account of {me_or_login("/account").name}</p></Page>

route POST /theme { form: { theme: str } } { set_cookie("theme", theme, { max_age: "1y" }); redirect("/") }

route POST /logout { end_session(); redirect("/") }

route GET /api/me = request | api.key | (r) => respond(200, { ip: r.ip, user: session().user }, { "cache-control": "no-store" })
```

The `next` a login form carries is checked by `local` before it is followed, so a link
from elsewhere cannot send a visitor to another site after signing in: starting with
`/` is not enough, since a browser takes `//evil.example` as another host, and
`redirect` sends a URL to another host as it is given (encoded where a URL must be). It
refuses only a `javascript:`, `vbscript:` or `data:` URL, and keeps a path of the site's
own on the site: `/\evil.example` is written `/%5Cevil.example`, and `..` is taken out.
`/.//evil.example`, which `local` lets through, goes to `/evil.example` on the site
*(since 0.8.7: it was written `//evil.example`, which a browser takes to that host)*; the
builtin `local_path(next)` gives null for it.
Signing out and the theme are
forms too, posting to their routes: a link cannot log anyone out, since a `GET` would
let any page do it. The `migrations/` folder holds the `users` table,
`migrations/001_users.sql`:

```sql
create table users (id integer primary key, name text, email text unique, password_hash text);
```

A user to sign in as, made with a script beside it (`quillo run seed.qwe`), and the
routes followed with `curl` (`--plain-http`, so the session cookie is not `Secure`):

```quillo
db.open("app.db")
db.migrate("migrations")
db.exec("insert into users (name, email, password_hash) values (?, ?, ?)", "Ann", "ann@example.com", crypto.hash_password("pw"))
```

```sh
quillo run main.qwe --port 8080 --plain-http
curl -c jar -b jar localhost:8080/login -H "Origin: http://localhost:8080" -d "email=ann@example.com&password=no"
# 401 Wrong email or password
curl -c jar -b jar localhost:8080/login -H "Origin: http://localhost:8080" -d "email=ann@example.com&password=pw&next=/account"
# 303 to /account, with the session cookie
curl -c jar -b jar localhost:8080/account                # Account of Ann
curl -c jar -b jar -X POST localhost:8080/logout -H "Origin: http://localhost:8080"
curl -c jar -b jar -i localhost:8080/account             # 303 to /login?next=%2Faccount
```

See [Database](#database) for how
migrations run.
