# Routes

```quillo
route [offline] [writes] METHOD /path/name:type/rest:path [? { query pattern }] [{ request pattern }] [with effects] = expr
route [offline] [writes] METHOD /path [with effects] { ... block ... }
```

- **`offline`**, after `route` and before the method, keeps a `GET` route's page on the
  device for when there is no network (`route offline GET /menu = ...`); after `routes`, it
  does so for each `GET` route of the group. It is a tag only there, and a name anywhere else
  (see [Pages that work offline](#pages-that-work-offline)).
- **`writes`**, in the same place (either order with `offline`), says that a `GET` route's
  write is meant: `route writes GET /confirm/code:str = ...`; after `routes`, it does so for each
  `GET` and `ANY` route of the group *(since 0.8.7)*. A link on another site, in an email or in a chat opens a `GET` with
  the visitor's session (browsers send `SameSite=Lax` cookies when a link is followed), so
  `quillo check` warns of a `GET` (or `ANY`) route that surely writes (SQL as written in the program: SQL
  built at run time is not guessed) and reads who the visitor is (`session()`, `cookie()`, the
  request's headers or cookies, there, in a function it calls, a component it shows, or its
  middleware). A request pattern reads them when any of its `|` alternatives takes the
  headers or cookies, or one under `as`, so `route GET /seen { query: { who: str } } |
  { cookies: { who: str } } { ... }` that writes is warned of *(since 0.8.8: it was not)*.
  A write is followed through `http.stream` with a `method` that writes or a `body`,
  `http.request` whose method a `let` holds, `udp.send`, `udp.reply`, `channel.send` and
  `channel.broadcast`, SQL a `let` holds, and a function a `let` holds (`let w = save_visit`,
  then `w(session().user)`) *(since 0.8.9: these were not seen)*. Make such a route a `POST`
  (a form or a button), which Quillo refuses from other sites, or tag it where the write is
  meant, as for a confirm-your-address link, a sign-in callback or a presence ping. Three or
  more routes that warn through one write (a helper they all call, a group's middleware) are said
  once, at the write. A `GET` (or `ANY`) route that writes and reads no one is warned of too
  *(since 0.8.11)*: a hover's prefetch, or a move in place, runs it until that write is
  refused (see [Prefetching](#routes-prefetching)), where one tagged
  `writes` is refused before it runs (``main.qwe:9: warning: `GET /count` writes
  (`db.exec("insert into visits values (1)")` at line 10) but is not declared `route
  writes`: a hover's prefetch, or a move in place, runs it until that write is refused.
  Write `route writes GET /count`, or make it a `POST` ``). What it says are lasting
  writes: the database, files (`write_file`, `delete_file`, `save_upload`, an `http.*`
  answer kept with `save:`), another server (`http.post`, `notification.send`) and a
  service; a write to the visitor's own session or cookies, a program variable assigned (a
  count kept in memory) and a message (`publish`, `channel.send`, `udp.send`) are not said
  of such a route, as a `GET` is expected to make them. Only a `GET` or an `ANY` route
  takes the tag; `writes` is a name anywhere else.
- **Methods:** `GET POST PUT PATCH DELETE OPTIONS ANY`. `ANY` takes every method. A
  `HEAD` request is served by the `GET` route: the route runs (what it does, it does),
  and the body is dropped. A `route HEAD` is accepted but never matches. An `OPTIONS`
  request reaches a route declared `OPTIONS` (or `ANY`). On a path that has routes but
  none for `OPTIONS`, it is answered 204 with `Allow`, the methods the path takes (`GET,
  HEAD, OPTIONS, POST`), and so is `OPTIONS *`: a health check that sends it (HAProxy's
  `option httpchk`) finds the server up. Nothing answers CORS preflights by itself, and
  no `access-control-*` header is written for you.

  ```quillo
  route GET /items = "the list"
  route POST /items = "added"
  route ANY /echo = request.method
  ```

  ```sh
  curl -X DELETE -i localhost:8080/items    # 405, allow: GET, HEAD, OPTIONS, POST
  curl -I localhost:8080/items              # 200, content-length: 8, no body
  curl -X OPTIONS -i localhost:8080/items   # 204, allow: GET, HEAD, OPTIONS, POST
  curl -X PATCH localhost:8080/echo         # PATCH
  ```
- **Path params** become variables. A parameter is its name, `:` and its type, with no
  space, and a piece of its own: `/users/id:int`. It is written in no other way *(since
  0.9.4, FEEDBACK127: `:id(int)` and `:id` before, which are now errors that name the
  rewrite; `quillo fix` rewrites a program's paths, `:id(int)` as `id:int`, `:id` as
  `id:str` and `*rest` as `rest:path`, in every file of it, and leaves texts and comments
  alone)*. Every parameter has a type, so a piece with no `:` is text: `/users/id` takes
  the address `/users/id` and nothing else. A route that then reads the piece as a name is told
  what it is: ``unknown name `id`: the path's piece `id` is text; a parameter is written
  `id:int` or `id:str` ``. `id:int` only matches what parses as an int (also
  `float`, `dec`, `num`, `str`, and `date`: `/day/d:date` takes `2026-11-20`, not
  `2026-02-30`); `str` takes any piece, as text. A parameter takes its type written one way *(since 0.7)*: an `int`
  is an optional `-` and digits with no leading `0` (`05`, `+5` and ` 5` are not one, so a
  page has one address), a `float`, `num` or `dec` also takes a fraction and an exponent and
  is finite (`NaN`, `inf` and `1e999` are not), and nothing is trimmed, a `str` included.
  The same holds for typed fields of a query or a form. `int(x)` and `float(x)` are looser:
  they take white space at either end, a leading `+` and leading zeros (`int(" 05")` is 5;
  see [Standard library](#standard-library)). A field taken as `str` and checked by hand
  takes the pattern's rule with `re.test(s, "^(0|-?[1-9][0-9]*)$")` before `int(s)`.
  The type `path` takes the rest
  of the path, slashes included, as text (`/files/rest:path`), so it comes last: nothing can
  follow it, in the route or in its group's
  routes *(since 0.7: what followed was ignored)*, and nothing but its name is in its piece. What other frameworks write is an
  error that says what to write here: `/users/{id}` and `/users/{id:int}` (OpenAPI, ASP.NET
  Core, FastAPI), `/users/:id(\d+)` (Express), `/users/<int:id>` (Flask, Django),
  `/users/[id]` and `/files/[...rest]` (Next.js, SvelteKit), and a type's name from another
  language (`id:integer` says `id:int`). The path is split at `/`, empty pieces dropped, so `/users`,
  `/users/` and `//users` are one path; each piece is percent-decoded after the split, so
  a `%2F` stays inside its piece. `request.path` is the path as it came, undecoded.
- **What a piece may hold:** letters and digits (any script: `/café`), `- . _ ~` and the
  other characters a URL's path takes as they are, `@ + ! $ &` *(since 0.7: `@` and `+`
  were refused)*: `/u/@me`, `/c++`. A `%` escape is read as the request's is, so
  `/a%20b` takes `/a%20b` *(since 0.7: it never matched)*. `/users/${id}` and `/@{name}`,
  a template's or OpenAPI's way, are an error that says to write `id:str`. `= , ; ' ( ) *` are not, as the route line gives them
  meanings of its own, and `:` ends a parameter's name. A parameter may follow `@` or `~` in
  its piece, as profiles' addresses are written *(since 0.7)*: `route GET /@name:str` takes
  `/@ann` with `name` `"ann"` (and `/%40ann`, the same piece encoded); `/@` alone has no
  name, so a later route takes it. A route before it that takes the same requests is said
  by `quillo check`, as for any other route.

  ```quillo
  route GET /users/id:int = `user ${id + 1}`     // id is an int: arithmetic works
  route GET /day/d:date = `the ${d}`
  route GET /files/rest:path = rest
  ```

  ```sh
  curl localhost:8080/users/41              # user 42
  curl localhost:8080/users/abc             # 404: not an int, so no route matches
  curl localhost:8080/day/2026-02-30        # 404: not a date
  curl localhost:8080/files/docs/a.txt      # docs/a.txt
  ```
- **Query pattern:** `? { q: str, page: int = 1 }`. Query values are text, so `int`, `float` and `bool` patterns convert them. A blank value (`?page=`, as a search
  form sends a field left empty) is one not sent when the field has a default, so `page`
  is 1 *(since 0.7)*. `bool` takes `true`, `on`, `1` and `yes`, and `false`, `off`, `0` and
  `no`, in any case; a bare flag in the query string with no `=` (`?on`, *(since 0.8.12)*) also
  matches a `bool` field as `true`, while `?on=` stays blank text (using the default or returning
  400 when required). A list (`{ tag: [str] }`) takes every `tag`, or every `tag[]` when
  no `tag` came, as PHP- and Rails-shaped forms name them. An unchecked checkbox sends
  nothing, so its field needs a default: `{ form: { agree: bool = false } }`.
  A name sent more than once keeps its last value in `request.query` and `request.form`;
  a list in the pattern takes them all, as a group of checkboxes sends: `? { tag: [str] }`
  gives `["a", "b"]` for `?tag=a&tag=b`, one value a list of one, and none an empty list.
  So does `{ form: { tag: [str] } }`, for a urlencoded form.

  ```quillo
  route GET /search ? { q: str, page: int = 1 } = `${q}, page ${page}`
  route GET /filter ? { tag: [str] } = join(tag, ", ")
  ```

  ```sh
  curl "localhost:8080/search?q=lamp"            # lamp, page 1
  curl "localhost:8080/search?q=lamp&page=2"     # lamp, page 2
  curl "localhost:8080/search?q=lamp&page=x"     # 400: page is not an int
  curl "localhost:8080/search"                   # 400: q is missing
  curl "localhost:8080/filter?tag=a&tag=b"       # a, b
  ```
- **Request pattern:** matched against the `request` map. Its fields, and all of them:
  `method`, `path`, `route_path`, `host`, `protocol` (`"HTTP/1.0"`, `"HTTP/1.1"`, `"HTTP/2.0"` or `"HTTP/3.0"`), `scheme` (`"http"` or `"https"`), `query`, `query_string` (the query as it came), `params`, `headers`,
  `cookies`, `body`, `json`, `form`, `files`, `ip`, `id`, and `client_cert` and `remote_user`
  where `--client-cert-header` or `--user-header` names a header (see [Who a proxy says the
  visitor is](#who-a-proxy-says-the-visitor-is)) *(since 0.8.9)*. `request.tls` *(since 0.8.30)* is
  what the connection's handshake settled on, where Quillo itself ends TLS (`--https`):
  `{ version, group, cipher }`, as `{ version: "1.3", group: "X25519MLKEM768", cipher:
  "TLS13_AES_256_GCM_SHA384" }`; over HTTP/3 the version alone (`group` and `cipher` are
  `null`); and `null` over plain HTTP, also behind a proxy that ends TLS, whose handshake
  Quillo does not see. A group with `MLKEM` in its name is post-quantum (`X25519MLKEM768` is the hybrid browsers offer). The host is `request.headers.host`; the tenant and the locale
  are `tenant()` and `locale()`. JSON is matched strictly: the string `"7"` is not an
  int. Form fields, headers and cookies are converted like query values. `{ json: User }`
  takes the body as a [record](#records). A pattern on the host is a pattern on the
  headers: `{ headers: { host: "api.example.com" } }`. In a pattern, `[int]` or `[Item]`
  is a list of any length whose items are each that, as in `form` and `query`, and a
  list of inline records, `{ json: { pairs: [{ k: str, v: int }] } }`, binds `pairs` to
  the list *(since 0.8.24)*.

  ```quillo
  route POST /api/items { json: { name: str, qty: int } } = `${qty} x ${name}`
  route GET /beta { headers: { "x-beta": "yes" } } = "the new page"
  route GET /beta = "the old page"                 // the same path, for everyone else
  ```

  ```sh
  curl -H "content-type: application/json" -d '{"name":"lamp","qty":2}' localhost:8080/api/items
  # 2 x lamp
  curl -H "content-type: application/json" -d '{"name":"lamp","qty":"2"}' localhost:8080/api/items
  # 400: "2" is text, not an int
  curl -H "x-beta: yes" localhost:8080/beta      # the new page
  curl localhost:8080/beta                       # the old page
  ```
- **What the request holds.** `headers` has its names in lower case, and a header sent
  twice keeps the last; only the last `Cookie` header is read, its values
  percent-decoded. `query` and `form` keep the last of a key given twice (`a=1&a=2` is
  `{ a: "2" }`): no lists, and `a[b]` is a key named so. `json` is the body parsed when
  the content type is `application/json` (or `...+json`), or when there is none and the
  body starts with `{` or `[`; otherwise, and for JSON that does not parse, it is
  `null`. `body` is the body as text: bytes that are not UTF-8 are replaced, so a binary
  body cannot be read as it was (there is no bytes value in the language), and for a
  multipart body it is empty. `id` is the request's id (see [Services](#services)). A
  JSON body that starts with a byte-order mark is read.

  ```quillo
  route POST /show = json.stringify({ method: request.method, path: request.path,
      query: request.query, form: request.form, agent: request.headers["user-agent"] })
  ```

  ```sh
  curl -A demo/1 -d "name=Ana&name=Bo" "localhost:8080/show?a=1"
  # {"method":"POST","path":"/show","query":{"a":"1"},"form":{"name":"Bo"},"agent":"demo/1"}
  ```

  `name` was sent twice and keeps the last; a list in a pattern (`{ form: { name: [str] }
  }`) takes both.
- **What the server refuses before a route.** Two `Host` headers, an HTTP/1.1 request
  without one, or one that is not a host and a port, get 400; a method not written in
  capitals, or one HTTP does not define (`FROB`), gets 501, unless a `route ANY` takes the
  path, as `ANY` takes every method. A request target in absolute
  form (`GET http://host/path`) takes its host from the target. A `HEAD` answer carries
  the `Content-Length` the `GET` would. A body sent with `Content-Encoding: gzip` reaches
  the route decoded, [`--max-body`](#options-of-quillo-run) (`quillo run main.qwe --max-body 50MB`; 10MB unless
  given) counting what it decodes to (more is 413), and it may decode to no more than 100
  times what was sent, plus 64 KB (more is 413 too, `request body too large for what was sent
  (once decompressed, more than 100 times its size)`; real uploads compress 3 to 20 times)
  *(since 0.8.9: 10 KB sent could carry 10 MB to the route)*; one in
  another coding gets 415, and one that is not the gzip it says, 400. An `Expect` other
  than `100-continue` gets 417. An HTTP/1.0 request gets no `100 Continue` (a 1.0 client
  would take it for the answer) and no chunks: a streamed answer goes with no length and
  ends with the connection, and an `Upgrade` is ignored.

  ```sh
  curl -X FROB localhost:8080/items         # 501 unknown method
  curl -X get localhost:8080/items          # 501 unknown method (methods are written in capitals)
  printf 'GET /items HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n' | nc localhost 8080
  # 400 Bad Request: two Host headers (curl would send only one)
  ```
- **Reserved:** paths under `/_quillo/` belong to Quillo and never reach a route (what is
  there is listed under [What a route cannot do](#what-a-route-cannot-do)). A route
  written there is never called: `route GET /_quillo/stats = ...` answers 404, so put
  your own under another path (`/stats`, `/admin/stats`). `quillo check` refuses one, and
  a `route HEAD` too (a HEAD is answered by the GET route), and warns of a route an
  earlier one with no pattern always takes first *(since 0.7)*, or with the same query
  pattern, or with a type that takes every piece the later one's does (`/x:str` before
  `/x:int`, `/x:float` before `/x:int`) *(since 0.8.28: only one with no pattern and
  the same types)*.
- **Order:** routes are tried in the order they are declared, and the first whose method, path and patterns all match handles the request. A later route can be the fallback.
  Routes are declared at the top level of a file: `quillo check` refuses one inside a
  function or a block.

  ```quillo
  route GET /people/me = "you"                     // before :id, or "me" would not match
  route GET /people/id:int = `person ${id}`
  route ANY /rest:path = respond(404, `Nothing at /${rest}`)   // last: everything else
  ```

  ```sh
  curl localhost:8080/people/me             # you
  curl localhost:8080/people/7              # person 7
  curl localhost:8080/nowhere               # 404: Nothing at /nowhere
  ```

  Put the specific before the general. With the catch-all last, no path answers 405 or
  400 any more: every request reaches it.
- **What it may do:** `with`, before the body, holds the route to what it says, as for a
  function (see [Effects](#effects)):

  ```quillo
  route GET /report/day:str with db = db.query("select * from orders where day = ?", day)
  ```

  A call in it (or in a group's middleware) that needs another effect is refused by
  `quillo check` and when it runs. What the answer runs after the body is held too: the
  function given to `stream(f)` or `events(f)`, and a component's `defer(...)` parts.

If no route matches, the response is 404 for an unknown path, 405 for a known
path with the wrong method (with `Allow`, the methods it takes), and 400 when a route
matched the path and method but none of its patterns matched. The 400 is logged with the
route that came closest and its first miss (`` POST /form (main.qwe:6): `form.agree` is
missing, and must be a bool ``), and under `--watch` the answer says it too *(since 0.7)*.
Of several routes on the path, the closest is one whose body is of the kind the request's
content-type says (`json`, `form`), then the one that missed later (its body, after its
query and its group's pattern), then the one with the most fields sent that fit (a field
left to its default counts as none), and on a tie the first written. Before any route is tried, a `POST`, `PUT`, `PATCH` or
`DELETE` with a form, multipart or plain-text body (or none) that the browser marks as
coming from another site is refused with 403 (see `allow_cross_site` under
[Standard library](#standard-library)). A last `route ANY /rest:path` is a 404 page of
your own; since `ANY` matches every method, no path then answers 405 or 400.

The statuses the server answers by itself:

| Status | When |
|---|---|
| 204 | `OPTIONS` on a path no `OPTIONS` route takes, and `OPTIONS *`, with `Allow` |
| 304 | a file's, or a route's own `etag`, that the browser already holds; never in a desktop or phone app, which is sent it whole |
| 400 | a malformed request line, header or chunked body; a body that is not the gzip it says; a route matched the path and method but no pattern; a `server fn` call whose body is not a JSON array; a WebSocket handshake that is not a `GET` with `Upgrade` and `Connection` |
| 403 | a cross-site form post, `server fn` call or live connection; a phone app built the old way, on 127.0.0.1, whose launch token is missing |
| 404 | no route; an unknown `/_quillo/` path; a `file()` path refused |
| 405 | the path is known, the method is not (with `Allow`) |
| 408 | a request head not whole after 30 s, or a body of which nothing came for 30 s (logged: `POST /up HTTP/1.1 -> 408 (nothing of the body came for 30 s)`) |
| 409, 422 | an [idempotent request](#idempotent-requests) running, or sent again with another body |
| 412 | a file whose `If-Match` or `If-Unmodified-Since` it does not meet |
| 413 | a body larger than `--max-body`, sent or once decoded; a gzip body that decodes to more than 100 times its size plus 64 KB *(since 0.8.9)* |
| 414 | a request line over 64 KiB |
| 415 | a body in a coding other than gzip; a `server fn` call without `content-type: application/json` |
| 416 | a `Range` past the end of a file |
| 417 | an `Expect` other than `100-continue` |
| 426 | a WebSocket handshake of a version other than 13 |
| 431 | a request head over 64 KiB, or more than 100 headers |
| 500 | a runtime error in the route (the body is `internal error`; the message is on stderr, and on the page under [`--watch`](#options-of-quillo-run)) |
| 501 | a `transfer-encoding` other than `chunked`; a method HTTP does not define |
| 503 | the server stopping or its program failed to load (and a request still arriving 30 s after a stop *(since 0.8.9)*); a prefetch refused; too many files being sent or pages waiting (with `retry-after: 5`) |

## Route groups {#routes-route-groups}

Routes that share a start of their path, middleware or a request pattern are written once
for all of them, in a `routes` group, as Laravel's `Route::prefix()->middleware()->group()`:

```quillo
fn signed_in(r) = session().user != null ? r : reply 303 redirect(`/login?next=${url_encode(r.path)}`)
fn admins(r) = is_admin(session().user) ? r : respond(403, "admins only")

routes /admin | signed_in | admins {
    route GET / = <AdminHome/>                      // GET /admin
    route GET /users = list_users()                 // GET /admin/users
    route POST /users/id:int/ban { ban(id) }

    routes /teams/team:int {                      // groups nest: /admin/teams/7/members
        route GET /members = members(team)
    }
}

routes /api { headers: { host: "api.example.com" } } {    // Laravel's domain()
    route GET /me = me()
}

routes / | signed_in {                              // no prefix: middleware only
    route GET /settings = <Settings/>
}

routes /reports | signed_in with db {               // what its routes may do, at most
    route GET /daily = daily()
}
```

- **`offline`**, after `routes` and before the path (`routes offline /help { ... }`), keeps
  the page of each `GET` route of the group, and of the groups inside it, for when there is
  no network; its other routes are sent as ever. A group tagged so with no `GET` route is an
  error (see [Pages that work offline](#pages-that-work-offline)). A space goes between a
  tag, `offline` or `writes`, and the path: `routes offline/help { ... }` is an error that
  says so (`` `offline` is a tag, and a space goes between it and the group's path: `routes
  offline /help { ... }` ``) *(since 0.8.8: it said "`routes` is no keyword")*.
- **`with`**, after the middleware, is what every route in the group, and its middleware,
  may do. A route in it may narrow it (`route GET /status with time = ...`), a group
  inside it too, and asking for an effect it does not allow is an error (see
  [Effects](#effects)).

- **The path** goes before each route's own, parameters and types included
  (`team:int`), which the routes' bodies and patterns can use; a group's `/` alone
  adds nothing. It starts with `/`: `routes admin-tools { ... }` is an error that says so
  (`` a group's path starts with `/`: `routes /admin-tools { ... }` ``) *(since 0.8.8)*.
- **Middleware** (each after a `|`, as in a pipeline) is called with the request before
  the route's body, outer groups' first, in the order written. It lets the route go on by
  giving the request back (as `auth.required` does), or a copy of it (`merge(r, ...)`).
  **Null says the group's routes do not match**, as a request pattern that misses: the
  next route is tried, and with none the server answers as if they were not there (a 404,
  where no other route has the path). So a guard that ends with no value (`if root {
  return r }`) keeps out everyone else and tells them nothing, and a later route of the
  same path can answer them. Anything else stops it: a `reply` in it, or a response it
  gives back (`redirect(...)`, `respond(...)`), answers in the route's place; `false`
  answers 403; an error value answers as a route's error does; and any other value
  (`true`, text, another map such as `{ error: "no" }`) is a 500 that names the middleware
  *(since 0.7: these let the route run, null and maps too)*. A middleware that only logs
  ends with `r`. So a check is written `(r) => ok(r) ? r : reply 403 "..."`, not as a
  predicate, and `quillo check` says so when a middleware can only be a `bool` or text.
  It does not warn of a guard's null end (`if root { return r }`), as it does for other
  functions that return a value on one path (see [Variables, functions,
  views](#variables-functions-views)): it sees the function handed to `routes`. It sees
  that only in the file that hands it over, so a guard in a file of its own, checked
  alone (`quillo check lib/guards.qwe`), is warned of when only the file importing it
  hands it to `routes`. Check from the main file.
  What it gives does not reach the route: a route that needs the user reads it again
  (`session()`, `me()`). It is given the request as sent, whatever the route's patterns
  bind: a JSON field named `request` is the route's, not the middleware's *(since 0.7)*.
- **Before the server's own answers** *(since 0.7)*. A request under a group's path that
  no route of the group takes (another path, method or parameter type, a pattern it does
  not match, an `OPTIONS`) goes through the group's middleware first: only those it lets
  in learn what is there from a 404, a 400, a 405 and its `Allow`.
- **Middleware that takes an argument** is a function that makes one, called in the
  group's scope, where the group's own parameters are, already typed:

  ```quillo
  fn member_of(team: int) = (r) => my_teams() | contains(team) ? r : reply 403 "not your team"
  fn role(name: str) = (r) => session().role == name ? r : reply 403 "no"

  routes /teams/team:int | member_of(team) {
      route GET /board = board(team)
  }
  routes /billing | role("admin") { route GET / = <Billing/> }
  ```
- **A group guards its routes, not the `server fn`s their pages call.** Each server fn is
  its own `POST /_quillo/rpc/<name>`, which anyone can call: one a guarded page loads or
  acts through checks the caller itself (`admins(request)`, `me()`). `quillo check` warns
  of a server fn a guarded page calls that reads neither `request` nor `session`.
- **A request pattern** after the middleware is matched as well as each route's own
  (both must match), and binds the same way: a request it does not match goes on to the
  next route, as with a route's own pattern. The middleware comes first:
  `routes /api { headers: ... } | g { ... }` is an error, as `| g` there would be a
  pattern that takes any request.
- **A host** in a pattern is matched as it names a host: `headers.host`, and
  `request.host`, are lower case, without a trailing dot or the default port
  (`API.example.com:443` is `api.example.com`) *(since 0.7)*. `request.route_path` is the
  path as routes read it (`//admin/users` and `/%61dmin/users` are `/admin/users`), which
  `site_headers` and `allow_cross_site` match on too.
- A group holds only `route`s and `routes` groups, is written at the top level of a file,
  and keeps its routes in the order written, among the file's others. Outside that,
  `routes` is a name like any other (`routes / 2` divides). Routes from groups are
  routes: `quillo docs` lists them by their whole path.
- **Back where they were.** The login page sends the visitor on to `next` once signed in.
  `next` came in the address, so anyone can write a link whose `next` is another site:
  `local_path(next)` *(since 0.7)* gives `next` when it is an address on this site as a browser reads it
  (tabs and line breaks dropped, `\` read as `/`), else null. `//evil.example`,
  `/\evil.example`, `https://...` and `javascript:...` are null, and so is a path that
  starts so once its `.` and `..` are taken out, as a browser takes them out:
  `/.//evil.example`, `/%2e//evil.example`, `/a/..//evil.example`. It works on both sides
  *(since 0.8.7: the browser's `local_path` let C1 controls through)*.
  `redirect` writes a path of the site's own as the browser would go to it, its dot segments
  out, and one `/` first where that left more: `redirect("/.//evil.example")` sends the
  visitor to `/evil.example` on the site, not to `evil.example` *(since 0.8.7: it wrote
  `//evil.example`, which a browser takes to that host, and `local_path` let such paths
  through)*.

  ```quillo
  route GET /login ? { next: str = "/" } =
      <form method="post" action={`/login?next=${url_encode(next)}`}>   // next goes on with the form
          <input type="email" name="email"/>
          <input type="password" name="password"/>
          <button>Log in</button>
      </form>

  route POST /login ? { next: str = "/" } { form: { email: str, password: str } } {
      sign_in(email, password)?
      redirect(local_path(next) ?? "/")
  }
  ```

  A visitor who is not signed in and opens `/admin/users` is sent to
  `/login?next=%2Fadmin%2Fusers` by `signed_in`; the form posts to that same address, and
  once signed in they are back on `/admin/users`. A link whose `next` is
  `//evil.example` lands on `/`.

## Uploads

A form with `enctype="multipart/form-data"` sends files. Its text fields are in
`request.form`, as for any form, and each file is in `request.files` under its field's
name: `{ field, filename, type, size }`. The shape follows the count: a field that sent
one file holds its record, and a field with several, from `multiple`, a list of them. A
pattern makes it one shape: `{ files: { docs: [map] } }` takes every file of that field
as a list, one file a list of one and none an empty list, as `[str]` does for form fields:

```quillo
route GET /docs =
    <form method="post" action="/docs" enctype="multipart/form-data">
        <input type="text" name="title"/>
        <input type="file" name="docs" accept=".pdf" multiple/>
        <button>Send</button>
    </form>

route POST /docs { files: { docs: [map] } } {
    for d in docs { save_upload(d, `uploads/${uuid()}.pdf`)? }
    redirect("/docs")
}
```

A file sent in a field the pattern takes as text (`{ form: { photo: str } }`) is named as
a file in the 400 and the log: `` `form.photo` is a file (cat.png), not a str; it is in
request.files.photo ``. When the field has a default, the route runs with it, and the log
says the same, with `(the route ran with its default)`.

The whole round trip for one file: the page with its form, then the route the form posts
to. The bytes stay with the request until saved:

```quillo
route GET /avatar =
    <form method="post" action="/avatar" enctype="multipart/form-data">
        <label>Your photo <input type="file" name="photo" accept="image/*" required/></label>
        <button>Upload</button>
    </form>

route POST /avatar {
    let f = request.files.photo
    if f == null { reply 400 "Choose a photo" }
    if f.size > 2_000_000 { reply 413 "Photos up to 2 MB" }
    let path = save_upload(f, `uploads/${uuid()}.png`)?   // into the program's folder
    redirect(`/${path}`)
}

route GET /uploads/name:str = file(`uploads/${name}`)
```

The form needs `method="post"` and `enctype="multipart/form-data"`: without the enctype,
the browser sends only the file's name. Each file input's `name` is its key in
`request.files`; `accept` and `required` are the browser's own checks, which a visitor
can skip, so the route checks again (`f == null`, `f.size`). A file chosen in a component
goes to a `server fn` instead, without a form (see `save_upload` in the reference).

- `save_upload(file, path)` writes the file under the program's folder (making folders
  as needed) and gives the path back; `read_upload(file)` gives a text file's contents.
  Both give an error value when the request has no files, or the record is not one of
  this request's; a path that leads outside the folder, by `..` or through a link
  (see [Paths and links](#paths-and-links)), is a runtime error. `save_upload` needs the
  `fs` effect.
- `save_upload`, `write_file`, `delete_file` and `image.convert` refuse the program's own
  files, and give an error value saying so: the `.qwe` and Rust (`.qwer`, `.rs`) files it
  loaded (or a folder holding one), `.env` and `.env.*`, the paths given to
  [`--env-file`](#options-of-quillo-run) and [`--tls-key`](#options-of-quillo-run) (while
  nothing is there too), the SQLite databases it has open with their `-wal`, `-shm` and
  `-journal` files (or a folder holding one), a tenant's database not made yet, and
  anything in `migrations/`. Names are compared as the file system may take them, on
  every system: in any case and Unicode form (`.ENV`, `Main.QWE`), and as Windows reads
  them (cut at `:`, trailing dots and spaces dropped), so `.ENV` is not written to be
  read as the settings at the next start.
- `filename` is what the browser sent, without any folders; name saved files yourself
  (as above) rather than trusting it. Save under a folder of the program's with a name the
  program makes (`uploads/${uuid()}.pdf`), and keep the visitor's name in the database.
  `quillo check` warns on `save_upload(f, f.filename)`, and on a path that is only a form
  value, then `/`, then the filename. The record also carries `start` and `end`, the
  file's place in the body.
- A file's name and a field's name decode the three escapes HTML's multipart encoding
  writes (`%22` for `"`, `%0D`, `%0A`) and nothing else, and a quoted name keeps a `;` in it.
  Clients other than browsers are read too: a `\"` in a quoted name (Go, curl) is a `"`,
  and `filename*=UTF-8''...` (RFC 5987, UTF-8 or ISO-8859-1) gives the name when no
  `filename` is there, a browser's plain `filename` coming first.
- A multipart body may hold up to 1,000 parts, fields and files together; one with more is
  answered 413 before the route runs. A text field given twice keeps the last. The body's
  content type is read in any
  case (`Multipart/Form-Data`, `Application/X-WWW-Form-Urlencoded`), as HTTP has it.
- A request body may be up to 10MB, the files and the form's fields together; a larger one
  is answered 413. For larger files, start the program with a higher limit, the option
  [`--max-body`](#options-of-quillo-run): `quillo run main.qwe --max-body 50MB`.
  A body may take as long as it keeps coming, a photo from a phone on a weak link too; one of
  which nothing comes for 30 s is answered 408, with a line in the log. A proxy in front
  has limits of its own (nginx's `client_body_timeout`). The request's head (its line and headers) has limits of its own, 64 KiB and 100
  headers, answered 431.

From a component, a file goes to a `server fn` as an argument: pass it the input's file,
and the function gets the same `{ field, filename, type, size }` record a form's upload
is, for `save_upload`:

```quillo
server fn add_photo(file: map) -> str = save_upload(file, `photos/${uuid()}.jpg`)

component Photo() {
    state saved = null
    <input type="file" accept="image/*" onchange={(e) => { saved = add_photo(e.target.files[0]) }}/>
}
```

A file anywhere in the arguments goes as a file, inside a list or a map too, and a
`FileList` (`e.target.files`) is a list of files, so `add_photos(e.target.files)` gets a
list of records. Such a call is sent as multipart with an `X-Quillo-Rpc` header, which
pages of other sites cannot add without asking first; a form another site posts is refused.
An object of the browser's that keeps its fields in getters and has a `toJSON` (a passkey's
credential from `navigator.credentials`, a push subscription, a position) goes as what its
`toJSON` gives, as `JSON.stringify` writes it *(since 0.8.9: it went as `{}`)*.

## Checking code from a program

`check_program("main.qwe", { "plugins/x.qwe": text })` gives what `quillo check` says of
a program, as `{ file, line, severity, message }` maps, with some files' text given in
place of what is on disk: a tool that writes Quillo code can check it before writing
it. The code checked may come from users, so it reads only files inside the program's
folder: a `use`, `mount` or `service` path with `..`, starting with `/`, or leading out
of the folder through a link is reported as an error (`path must stay inside the
program's folder: data/x.qwe`), not read. It reads only Quillo's files, `.qwe` (and the
signatures of `.qwer` and `.rs` files for a `use`), no path with a dot folder or file in
it, and a link judged by where it leads, so `use .env` or `use .git/config` reads
nothing; its messages never show a file's text, a `.rs` file's line included *(since 0.8.9:
one was quoted)*. Such code may also be written to be slow to check, so the check has a
budget: a type is kept to 10,000 parts and 16 levels, what grows past them taken as unknown
(which says less, never wrongly), and past 2 s, or about a million parts kept in all, the
check gives one error in place of all else, `the code is too complex to check: its types
grew past what a check keeps, or the check took too long` *(since 0.8.9: a 699-byte program
whose types doubled on each line took the server's memory)*; it holds for a function of
100,000 `let`s too, which a check and a load read in about 0.15 s. `quillo check` itself keeps a
type to 1,000,000 parts and 64 levels, and never gives that error. `delete_file(path)`
removes a file or folder inside the program's folder, but not a folder that holds a database
the program has open.

## Scripts from users

`run_script(source, vars, { timeout })` runs code a program's users write (a rule on a
form's field, who may see a record) on the server, and gives its last expression's value, or
an error value saying what went wrong:

```quillo
run_script("value > 3 ? null : `at least 4, got ${value}`", { value: 5 })   // null
run_script("total > 100", { total: 120 }, { timeout: "1s" })               // true, given a second
```

- The script sees the values in `vars` and the builtins that only compute (`len`,
  `upper`, `map`, `filter`, ...), with the modules `math`, `stats`, `re`, `bit` and `date`
  (without its clock), `dec` and `format_number` (`en-US` unless the script names a
  locale), and spreads (`[...xs, 4]`, `{ ...m }`):
  `run_script("format_number(stats.mean(xs), \"de-DE\", 2)", { xs: [1, 2, 4] })` gives
  `"2,33"`. `db`, `now`, `random`, `range` and `vec` are not there, and saying so is the
  error (`` `range` is not available in a script: it can make a huge value from a small
  one ``). Method calls are the same: `"x".upper` works,
  `"HOME".env` and `"f".read_file` do not, nor the program's functions.
- It cannot define functions (it can write `(x) => ...`), routes, state or markup,
  `use` files or reply.
- It has no effects of its own: a builtin such as `env` passed in `vars` still cannot
  run. A function of the program passed in `vars` runs as the program's, with what the
  program may do, so it is the program's way to let a script ask for more
  (`{ taken: (code) => db.one(...) != null }`). A function the script makes may be given
  to one of the program's, whole or inside a list, a map or an error, and called back while
  the script runs: it runs as the script's, with no effects, its steps and time counted
  against the script's. Once the script has ended (it gave its value or was stopped),
  calling such a function anywhere, kept in a variable or called from a tick, gives the
  error value `a script's function runs only while its script does`, so nothing a script
  made runs past its limits. Test what such a function gives with `is_err` before acting on
  it: after its script has ended it gives an error value, which `if !deny(x)` reads as
  false. A component cannot use a global holding a function a script made: the program
  stops at start, saying so, as it never runs in the browser. `parallel` given in `vars` runs the
  script's functions one after another, under its steps and time. Trusted CSS (`` css`...` ``)
  does not pass through a script: in `vars`, from a helper, in what the script's functions give
  back to the program and in what it gives back, it is plain text. Where code is written
  decides: in a helper of the program's that the script calls, styles and css`...` are as
  they are outside a script, while a css`...` the script writes is plain text.
- It stops after 20,000 steps (calls and loop rounds). A value it makes may be up to
  1 MB (strings, and lists and maps counted with what they hold), and each KB it makes
  costs a step: doubling a string in a loop stops there, not when the memory runs out.
  The same 1 MB holds for a spread, for the text `re.replace` builds as it goes, and for
  the matches `re.find_all` and `re.split` give, their groups counted. Each KB a builtin or a comparison reads costs a step too, so `unique`, `min` or `==` on a
  list near 1 MB is many steps, not one; what a builtin only looks into (`len` of a list,
  `get`, `has`, `first`, `last`) or copies into what it gives back (`push`, `set`, `merge`,
  `sort`) is paid for as made, so `out = push(out, x)` pays for `out` once *(since 0.8.9: a
  step was one call however much it read, and a 143-byte script held its instance for
  13 s)*.
- It stops after 100 ms, with the error value `the script took longer than its 100 ms`,
  unless `timeout` gives another time: milliseconds (`250`) or text (`"250ms"`, `"2s"`), from
  1 ms to 60 s. Another option, or a time out of range, is an error (`` `run_script`:
  `timeout` is milliseconds from 1 to 60000, as 250, "250ms" or "2s", got 0 ``). The time
  starts once the script's builtins are ready, so reading its source counts. A helper of
  the program's that waits (a query) counts in that time, and a script run inside another
  ends by the outer one's time *(since 0.8.9: it had no time limit)*. [`--max-compute`](#options-of-quillo-run)
  still ends the whole request, script and all.
- Like any code, it may nest at most 256 levels deep. A name in its error is cut at 100
  characters (``int has no method `aaaa…` ``), and the method names it calls are not kept by
  the server after it ends *(since 0.8.9: each was kept for good)*.

## Images

```quillo
image.info("photos/a.jpg")              // { width, height, format, alpha }, or an error
image.convert("photos/a.jpg", "cache/a-800.jpg", {
    crop: { x: 100, y: 0, w: 1200, h: 675 },   // in the image's pixels
    width: 800,                                 // shrunk to it, never enlarged
    format: "jpeg", quality: 82,                // jpeg, png or webp (lossless)
})
```

`format` is what the target's name says unless given: `.jpg` or `.jpeg`, `.png`, `.webp`,
in any case *(since 0.7: it was JPEG whatever the name, and `out.png` held a JPEG without
its transparency)*. A name that says none of them (`.gif`, no extension), with no
`format`, is an error value, and nothing is written. A `format` given wins over the name.

A photo is read as it is shown: its EXIF orientation is applied, so `image.info`'s
`width` and `height` are those of the turned image, a `crop` is in its pixels, and the
copy is upright. JPEG has no transparency, so transparent pixels are laid on white in a
JPEG (they went black); there is no option for another colour. Each conversion writes to
a temporary file of its own and moves it in place, so two at once to one target both
finish, the last one's file kept.

JPEG, PNG, WebP and GIF are read. `image.info` reads only the header, so it is a cheap
check that an upload is an image at all, eight files at a time. A PNG's colour profile
(`iCCP`), which is compressed, is read up to 4 MiB once inflated; a larger one is an error
value (`the PNG's colour profile (iCCP) is larger than the 4 MiB read`), for `image.info`
and `image.convert` alike *(since 0.8.9: a 146 KB PNG made `image.info` take 264 MiB)*.
Decoding is limited to 12,000 pixels a side (and `image.convert` to 40 megapixels)
and 512 MiB, so a small file claiming to be enormous is refused before anything is
allocated; both run off the event loop. At most four conversions run at once (fewer on
a machine with fewer cores), so many uploads together cannot each take 512 MiB; the rest
wait their turn, and past 64 waiting `image.convert` gives an error value at once. Paths
stay inside the program's folder.

An upload made into a picture for the page: the form, the route that keeps the file and
makes an 800-pixel copy, and the page that shows it:

```quillo
route GET / =
    <form method="post" action="/photos" enctype="multipart/form-data">
        <input type="file" name="photo" accept="image/*" required/>
        <button>Upload</button>
    </form>

route POST /photos {
    let f = request.files.photo ?? reply 400 "Choose a photo"
    let id = uuid()
    let original = save_upload(f, `uploads/${id}`)?
    let info = image.info(original)
    if is_err(info) { delete_file(original); reply 415 "That file is not a JPEG, PNG, WebP or GIF image" }
    image.convert(original, `thumbs/${id}.jpg`, { width: 800, format: "jpeg", quality: 82 })?
    redirect(`/photos/${id}`)
}

route GET /photos/id:str = <figure>
    <img src={`/thumbs/${id}.jpg`} width="800" alt="The uploaded photo"/>
    <figcaption>{image.info(`uploads/${id}`).width} pixels wide, shown at 800</figcaption>
</figure>

route GET /thumbs/name:str = file(`thumbs/${name}`, { cache: "1y" })
```

A photo 1,600 pixels wide goes to its page, `1600 pixels wide, shown at 800`, with the
copy served as `image/jpeg`. A text file named `.jpg` is not kept, and the answer is
`That file is not a JPEG, PNG, WebP or GIF image` (415).

## Cookies and sessions

```quillo
route POST /login { form: { email: str, password: str } } with db {
    // stored the same way at signup: one Unicode form, trimmed, in lower case
    let user = db.one("select * from users where email = ?", lower(normalize(trim(email))))
    if !crypto.verify_password(password, user.password_hash) { reply 401 "Wrong email or password" }
    set_session({ user: user.id })
    redirect("/")
}

route GET /me with db {
    let id = session().user ?? reply 401 "Log in first"
    db.one("select name from users where id = ?", id)
}

route POST /logout { end_session(); redirect("/") }
```

The pages that call them: a form that posts the email and password, and a logout button,
which is a form too, since `/logout` takes a `POST` (a link would be a `GET`, which a
prefetch could follow):

```quillo
route GET /login =
    <html><body>
        <form method="post" action="/login">
            <label>Email <input type="email" name="email" required/></label>
            <label>Password <input type="password" name="password" required/></label>
            <button>Log in</button>
        </form>
    </body></html>

route GET / = <html><body>
    {session().user == null
        ? <a href="/login">Log in</a>
        : <form method="post" action="/logout"><button>Log out</button></form>}
</body></html>
```

A wrong password, or an email no one has (`user` is null, so its `password_hash` is null,
which `verify_password` says is false), shows the plain text `Wrong email or password`
with status 401. The right one sets the cookie and goes to `/`, which now shows the
button; `/me` then gives `{"name":"Ana"}`, and after logging out `Log in first` (401).

`verify_password` does its whole work for a null hash, or text that is no hash, and takes
as long as for a real one, so an email no one has is answered no sooner than a member's,
and the time tells no one who has an account. A null check before it,
`if user == null || !crypto.verify_password(...)`, skips that work for a stranger, who is
then answered at once. To keep one, verify every time, then decide (no stand-in hash is
needed):

```quillo
let ok = crypto.verify_password(password, user.password_hash)
if user == null || !ok { reply 401 "Wrong email or password" }
```

- `set_session(map, { max_age })` replaces the session (30 days unless given),
  `session()` gives it (`{}` when there is none) and `end_session()` forgets it.
  `max_age` is seconds or a duration (`"12h"`, as for cookies below). A session keeps
  decimals, and ints past 2^53, as they are, so `session().total + 1m` adds.
- A session ends when its time is up, however often the visitor comes back: `session()`
  reads the cookie and never sends it again. For a session that lasts while it is used,
  call `set_session` again on the requests that count as use. Once a day is enough, and
  keeps the cookie from being sent with every answer:

```quillo
fn touch() {
    let s = session()
    let day = 24 * 60 * 60 * 1000                      // now() is milliseconds
    if s.user != null && now() - (s.at ?? 0) > day {
        set_session({ ...s, at: now() }, { max_age: "30d" })
    }
}
```
- A session is a cookie signed with HMAC-SHA256: the browser can read it but not
  change it, so keep secrets out of it. Cookies hold about 4 KB; keep an id in
  the session and the rest in the database. The signature covers its expiry, its tenant
  and the program's mount point, so it is no session past its time, for another
  tenant, or in another mounted program.
- Two requests of one visitor that set the session at once each start from the cookie
  the browser sent, and the browser keeps the last cookie it is given: what the other
  added is lost. Twenty adds to a cart kept in the session, sent at once, each
  `set_session({ ...s, cart: (s.cart ?? []) + [item] })`, kept one item. Keep what must
  not be lost (a cart, a draft) in a table, keyed by an id in the session.
- `end_session()` removes the cookie from the browser, ends the session's MCP tokens
  and stops that cookie from opening `/_quillo/mcp`
  (see [Tools for AI clients](#tools-for-ai-clients)), and stops the notifications turned
  on in it (see [Notifications](#notifications)); with routes tagged `offline`, the pages
  kept for it go from the device (see [Pages that work offline](#pages-that-work-offline)).
  For routes, a copy of the cookie someone kept stays
  valid until it expires: to end sessions on routes too (log out everywhere, a stolen
  laptop), keep an id in the session and check it against the database.
- The session cookie is `__Host-quillo_session` when it is `Secure` and for the whole
  site (as in production): browsers take a cookie with that prefix only from the very
  host, over HTTPS, so a sibling subdomain (another tenant's site) cannot plant one. A
  program mounted under a path has one of its own, with the path in its name and `Path=/`:
  `__Host-shop.quillo_session` for `mount /shop`, `__Host-a.b.quillo_session` for `/a/b`
  *(since 0.8.9: `quillo_session` at `Path=/shop`, which a sibling subdomain could plant)*.
  Elsewhere ([`--watch`](#options-of-quillo-run), `quillo run main.qwe --watch` while working on a program;
  [`--plain-http`](#options-of-quillo-run); under [`--base`](#options-of-quillo-run), where the site's other paths may be
  other programs') it is `quillo_session`, with the program's path. A request with two
  session cookies that are both valid here has no session: one of them was planted.
- Set `QUILLO_SECRET` to a long random string (`crypto.token()` makes one) and use the
  same one on every server. Without it, a random key is made at start: sessions end
  when the server stops. Under `--watch` the key is kept in `.quillo/.quillo-secret`
  beside the program instead (its owner's alone, and never served), so a restart keeps
  you signed in *(since 0.8.5: a random key there too)*. The server warns when it starts if the secret is shorter than
  43 characters, as it does for `QUILLO_SERVICE_SECRET` and `LIMER_ADMIN_SECRET`: a short one
  can be guessed offline from one signed cookie. 43 characters is 32 random bytes written as
  base64url, what `crypto.token()` makes; `openssl rand -hex 32` makes the same 32 bytes as
  64 *(since 0.8.30; the limit was 32 characters, which 16 random bytes in hex pass)*. The push key of
  [notifications](#notifications) is derived from it, so changing it ends every device's
  subscription.
- `set_cookie(name, value, { max_age, path, domain, http_only, secure, same_site })` and
  `delete_cookie(name, { path, domain, http_only, secure, same_site })` add `Set-Cookie`
  to the response, whatever the route returns. Cookies are `HttpOnly`, `SameSite=Lax`,
  `Path=/` and `Secure` by default. `max_age` is seconds or a duration (`"30d"`: `s`, `m`,
  `h`, `d`, `w`, `y`); `path` starts with `/` and holds no space, `;`, control character
  or letter past ASCII (percent-encode them); `domain` takes letters, digits, `.` and `-`;
  `same_site` is `"Lax"`, `"Strict"` or `"None"`, and `"None"` makes the cookie `Secure`
  whatever was asked, since browsers take it no other way. Values are percent-encoded.
  In a mounted program, or under [`--base`](#options-of-quillo-run), the default `Path`
  is the prefix.
- An option `set_cookie` does not take is an error, when the program runs and in `quillo
  check` for one written out, and Express's and the header's spellings are told the name
  here: `` `set_cookie` has no option `sameSite`: write it `same_site` `` (`maxAge`,
  `Max-Age`, `httpOnly` alike); `expires` is told that `max_age` is how long it lasts.
  `delete_cookie` takes `max_age` only as 0.
- Names that begin with `quillo_` are Quillo's own, as `/_quillo/` is: `set_cookie` and
  `delete_cookie` refuse them, after `__Host-` or `__Secure-` and in any case too, when the
  program runs and in `quillo check` for one written out. The session is `set_session` and
  `end_session`'s *(since 0.8.26: `set_cookie(n, v)` with a visitor's `n` wrote the session
  cookie, so a link signed out whoever followed it)*.
- A cookie replaces another set in the same request only at the same name, path and
  domain (a domain in any case, with or without its leading `.`), as browsers keep them:
  `delete_cookie("theme", { path: "/old" })` and then `set_cookie("theme", "dark")` send
  both. A cookie of more than 3,900 bytes as sent (its value percent-encoded) is an
  error, as browsers drop it with its attributes.
- A name starting `__Host-` or `__Secure-` (in any case, as browsers read it) keeps its
  prefix's rules, or browsers drop the cookie: it is `Secure`, under `--watch` and
  `--plain-http` too (browsers take it from `localhost`), and a `__Host-` one is at
  `Path=/` with no `Domain`. Asking otherwise (`secure: false`, a `domain`, a `path` other
  than `/` for `__Host-`) is an error: `` a `__Host-` cookie has no domain ``.

  ```quillo
  route POST /cart/id:str { set_cookie("__Host-cart", id, { max_age: "7d" }); "kept" }
  // Set-Cookie: __Host-cart=...; Path=/; Max-Age=604800; HttpOnly; Secure; SameSite=Lax
  // set_cookie("theme", "dark", { sameSite: "Strict" }) is an error: write it `same_site`
  ```
  `Secure` is left out with `--watch` and in desktop apps, which are served
  over plain HTTP on this machine; in production, serve the site over HTTPS (a proxy
  such as limer in front). A browser drops a `Secure` cookie that comes over plain HTTP
  from anywhere but `localhost`, so a site reached as `http://10.0.0.5:8080` cannot keep
  anyone signed in: the server says so once, naming the cookie, the first time it sends
  such a cookie to a request that came straight from another machine (not through a proxy
  here, and without `x-forwarded-proto: https`). On a network you trust, start the program with
  [`--plain-http`](#options-of-quillo-run), `quillo run main.qwe --plain-http`, which leaves `Secure` out, as
  `--watch` does. `delete_cookie` is `Secure` only when the request
  came over HTTPS (a proxy [`--trust-proxy`](#options-of-quillo-run) names says `X-Forwarded-Proto: https`, or
  under `quillo fcgi` the web server's `HTTPS` is on), when the name needs it
  (`__Host-`, `__Secure-`), or when `secure: true` is given, so a cookie set with `secure:
  false` can be removed over plain HTTP. `request.cookies` has what the browser sent, and
  `cookie(name)` one of them (or null), in any function the request runs, as
  `session()` is: a helper that reads the visitor's time zone from a cookie need not be
  handed `request` by every caller. Outside a request (a job, a script), `session()` is
  `{}` and `cookie(name)` is null.
- `set_session` takes only `max_age`; `set_session(null)` ends the session too. The
  cookie's value is the session as JSON, with its expiry, base64url-encoded and signed,
  so a session over about 3,900 bytes is a runtime error, and so is one nested deeper
  than 128 levels, as deep as JSON is read back.

### Who a proxy says the visitor is

With `--https`, Quillo ends TLS itself for HTTPS and HTTP/3; it speaks no Kerberos, so behind a proxy ending mutual TLS or Kerberos, the proxy checks a client
certificate from the company's CA, or signs a person in with Kerberos (SPNEGO, Windows'
integrated sign-in), and says who it was in a header. Name that header when the program
starts, beside the proxy *(since 0.8.9: the program read the header itself)*:

```sh
quillo run main.qwe --trust-proxy 127.0.0.1 \
  --client-cert-header x-client-dn --client-cert-subject --user-header x-remote-user
```

nginx asking for a certificate, and Apache with mod_auth_gssapi for Kerberos, each setting
its header in place of any the visitor sent:

```nginx
ssl_client_certificate /etc/nginx/staff-ca.pem;
ssl_verify_client on;
location / {
    proxy_set_header X-Client-DN $ssl_client_s_dn;
    proxy_pass http://127.0.0.1:8080;
}
```

```apache
<Location />
    AuthType GSSAPI
    AuthName "Corp sign-in"
    GssapiCredStore keytab:/etc/apache2/http.keytab
    Require valid-user
    RequestHeader set X-Remote-User expr=%{REMOTE_USER}
</Location>
ProxyPass / http://127.0.0.1:8080/
```

The routes read `request.client_cert` and `request.remote_user`, and compare them with what
the program's table holds:

```quillo
db.open("app.db")
db.exec("create table if not exists staff (id integer primary key, cert_dn text unique, principal text unique)")

route GET /staff {
    let cert = request.client_cert ?? reply 401 "A staff certificate is needed"
    let row = db.one("select id from staff where cert_dn = ?", cert.subject) ?? reply 403 "Not on the staff list"
    <html><body><p>Staff member {row.id}: {cert.name}</p></body></html>
}

route GET /intranet {
    let who = request.remote_user ?? reply 401 "Sign in to Windows first"      // ada@CORP.EXAMPLE
    let row = db.one("select id from staff where principal = ?", lower(who)) ?? reply 403 "Not on the staff list"
    <html><body><p>Hello, {who}: staff member {row.id}</p></body></html>
}
```

- `request.client_cert` is `{ name, subject, uri }`: `name` the certificate's SPIFFE id
  where it has one, else its subject's CN; `subject` the subject as the proxy wrote it;
  `uri` its URI, where it has one. The header is read as `accept_calls { client_cert }`
  reads it (see [Authentication between services](#authentication-between-services)):
  Envoy's `x-forwarded-client-cert`, one proxy's element, unless `--client-cert-subject`
  says it holds the subject alone, in RFC 2253's form. Compare the whole subject, or `name`,
  never a CN picked out of the subject by hand: escapes (`CN=Acme\, Inc.`) make that easy to
  fool.
- `request.remote_user` is the user as the proxy wrote it, trimmed (`ada@CORP.EXAMPLE`,
  `CORP\ada`).
- Each option is given once (a second `--client-cert-header` or `--user-header` stops the
  program at start).
- Each is believed only on a request from an address [`--trust-proxy`](#options-of-quillo-run)
  names, and either option stops the program at start without it (`quillo:
  --client-cert-header and --user-header read a proxy's header, believed only from the
  addresses --trust-proxy names: give --trust-proxy too (any visitor can send that
  header)`). Each is null where its header is missing, comes from another address, or is not
  one value the proxy set: several elements of a certificate's header, several lines, or,
  for `--user-header`, a value with a comma in it (two joined: a proxy that appends put the
  visitor's first; a subject's own commas, `CN=Ada,OU=Staff`, are its parts). The log says
  why, once. Keep Quillo where only the proxy reaches it, on its default
  `--host`, 127.0.0.1.
- Where neither option names a header, `request` has neither field. A service
  [`--split`](#options-of-quillo-run) starts gets both from its app, signed.

## What a route returns

| Value | Response |
|---|---|
| html | 200 `text/html`; XML when its root names a namespace (`<urlset xmlns="...">`, a sitemap) or it starts `<?xml`: `application/xml`, `application/rss+xml` for `<rss>`, `application/atom+xml` for `<feed xmlns="...">`, and `image/svg+xml` for `<svg xmlns="...">` |
| str | 200 `text/plain` |
| map, list, number, bool | 200 JSON; one holding a function is a 500, its log line naming where (`the answer's value cannot be written as JSON: `f` is a function, ...`), and `quillo check` warns of a function written in the answer |
| null | 204 |
| error | 500 `{"error": ...}` |
| `respond(status, body, headers)` | exactly that |
| `redirect(url, status = 303)` | a redirect |
| `file(path, { cache })` | a file under the program's folder (see [Static files](#static-files)) |
| `files(folder, path, options)` *(since 0.7)* | a folder of files, as a static host serves it (see [Static files](#static-files)) |
| `markdown_page(text, { title, lang, html })` *(since 0.7)* | Markdown as a whole page: a doctype, a `<head>` with the title (the option's, else the first level-one heading's text, `#` or underlined with `=`), and the HTML |
| `stream(f, { type, status, headers })` | sent as `f` makes it (see [Streaming](#streaming)) |
| `events(f, { status, headers })` | Server-Sent Events, as `f` sends them |
| a runtime error | 500 `text/plain`, `internal error` |

- Inside `rss`, `feed`, `urlset`, `sitemapindex`, `entry`, `item`, `url` and `sitemap`, and
  inside a literal whose outermost element names a namespace other than XHTML's, HTML's
  empty elements are XML's: `<link>` holds text, as an RSS channel's link does, and an
  empty one is written `<link .../>`, as Atom's is (an HTML page's own elements of those
  names write `<br/>` the same, which browsers read alike). A helper whose root is
  `<link/>` cannot see the feed it goes in: write it in the entry's own literal.

  ```quillo
  route GET /rss.xml =
      <rss version="2.0">
          <channel>
              <title>Notes</title>
              <link>https://example.com/</link>
          </channel>
      </rss>
  ```
- `redirect(...)` and `respond(...)` make an answer; they do not leave. A route answers with
  its last value, or what `return` or `reply` gives, so `if no_user { redirect("/login") }`
  with more after it goes on and shows the page. To leave, write
  `reply 303 redirect("/login")`; `quillo check` warns of one nothing takes.
- An error the program wrote, `err("That name is taken")`, is sent as it is: as a route's
  value, inside a map or list, or from a `server fn`. One a builtin
  made says `internal error` instead, wherever it would reach a visitor: as a route's
  value, inside a map or list, or from a `server fn`, in what a `stream` or
  `events` answer sends *(since 0.8.9: a stream sent it as it was)*, and when it is turned
  into text: a template string, `str`, `join`, `json.stringify`. A database's has the SQL
  and the tables, an `http` call's the address with its key, a file's its path, so that
  text goes to the log with the request. `print` shows it too, as [`--watch`](#options-of-quillo-run)
  (`quillo run main.qwe --watch`) and a script
  do, and code on the server still reads it: `db.error_kind(r)`, `is_err(r)`, `error(r)`.
  What is read that way is plain text, no longer protected: `{ line: error(r) }` sends
  it. To show a visitor something, say it:
  `err("Billing is down, try again soon")`. A service's own `err` reaches its caller's
  visitors in the same way. In markup, any error value, the program's too, shows nothing
  and is logged (see [Errors](#errors)): show its words with `error(r)`.
- A failed request's line in the log names it, with the id in its `x-request-id`:
  `quillo: error: GET /checkout (rid 1cf61931): main.qwe:8: division by zero`. Under
  [`--log json`](#options-of-quillo-run) it is an object, with `level`, `request` and `error`.
- `respond(status, body, headers)` takes a status from 200 to 599. A 1xx is an interim
  answer, after which the client waits for the real one, so it is refused, when the
  program runs and in `quillo check` for a written one (`` `respond` status must be
  200-599, got 103: a 1xx is an interim answer, and the client would wait for the real
  one ``); `reply` takes 200 to 599 too. A 205 goes with no body, whatever is given, and
  each status has its reason phrase (`418 I'm a teapot`). A route's answer that carries
  an `etag` is a 304 to a `GET` or `HEAD` whose `If-None-Match` holds it, as files are:
  `` respond(200, v, { etag: `"${version}"` }) ``, and the log and the metrics count it as
  a 304. Header names are written in lower case, and a name or value with a control character (a line break) is
  a runtime error. `content-length`, `transfer-encoding`, `connection` (only `"close"` on HTTP/1.1 is acted on), `keep-alive`, `proxy-connection`, `te`, `upgrade` (outside 101) and `date` are
  the server's, whatever is given. `trailers` in the map (`respond(200, body, { trailers: { "x-checksum": sum } })`) sends HTTP/2 and HTTP/3 trailing headers after the body (ignored on HTTP/1.1, and on statuses without a body such as 204, 205 or 304). Hop-by-hop, framing, `host`, `content-length` and `content-encoding` headers cannot be sent as trailers and raise a runtime error.
- A page whose route, group middleware or server fn reads `request.headers`,
  `request.cookies` or `request.ip`, or passes `request` on, is `private`, whatever its
  status, and a translated page varies by `Accept-Language` and `Cookie`. Middleware that
  cannot be read, a factory's too, makes its pages private; it is read once.
- A header's value is text, or a number. `null` means no such header: none is sent, not
  even the one Quillo would send itself, as in `site_headers`, so `{ "cache-control": null }`
  leaves out the `private` a page with a session gets, and `{ server: null }` the
  `server: Quillo`; a header the route does not name keeps Quillo's. A list is one header
  per item for `set-cookie` alone (`{ "set-cookie": ["a=1", "b=2"] }` sends two, `[]`
  none), and is an error for any other header, as a map is (`` `respond` header `x-list`
  is a str, got list: only `set-cookie` takes a list ``). `stream` and `events` take their
  `headers` the same way. A response's `.headers` gives `set-cookie` sent several times as
  a list.
- `redirect(url, status)` takes 301, 302, 303 (the default), 307 and 308; another status
  is an error. `Location` is written as a URL holds it: what a URL cannot hold is
  percent-encoded (`/a b` is `/a%20b`, a `%XX` already there is kept), a non-ASCII host is
  written as IDNA (`bücher.de` is `xn--bcher-kva.de`), and a host IDNA cannot write, a tab
  or a line break, is an error. A `\` is read as browsers read it: in `http(s)`, `ws(s)`,
  `ftp`, `file` and relative URLs it is a `/` before the query, so a check that the URL
  starts with `https://good.com` holds for `https://good.com\@evil.com/`, which goes to
  good.com. A path of the site's own, starting with `/`, stays on the site: a `\` among its
  leading slashes is `%5C` (`/\evil.com` is `/%5Cevil.com`, so a check for `/` and not `//`
  holds), and its `.` and `..` segments (`%2e` too) are taken out before
  [`--base`](#options-of-quillo-run) is put in front, so `..` cannot climb out of it.
  A `javascript:`, `vbscript:` or `data:` location is refused, in any form browsers read
  (`JavaScript:`, a tab inside), by `redirect` and as a `location` header given to
  `respond`, `stream`, `events` or `site_headers`.
- `stream` and `events` refuse a status that has no body (204, 205, 304) and a 1xx, as
  their function would write one (`` `stream` cannot answer 204: that status has no body
  ``), and `events` refuses a `type` that is not text, as `stream` does.
- Every answer carries `server: Quillo` (unless the route or `site_headers` sets `server`), `date`,
  `x-request-id` and `x-content-type-options: nosniff`. Every HTML page carries
  `x-frame-options: SAMEORIGIN`, unless the route sets one or a
  `content-security-policy` with `frame-ancestors`. Quillo sends no `Strict-Transport-Security` by default (behind a proxy that ends TLS, the proxy sends it); under `--https` or behind TLS, a program can set it with
  `site_headers({ "strict-transport-security": "max-age=31536000" })`. A server that ends TLS itself under `--secure` (`--https --secure`) sends that header on every answer *(since 0.9.4)*: a year, for this host alone, with no `includeSubDomains` and no `preload`, which bind other hosts and are hard to take back. The program's own rule or an answer's own header is kept in its place, and `null` is none, by path as for any header. It is not sent under `--watch` (a browser would keep `localhost` to HTTPS for every other program tried there), nor over plain HTTP. Without `--secure`, a start with `--https` says where the header is set, unless a rule of the program names it (nor under `--watch`). A page made from who the visitor is
  (it called `session()` or `cookie()`, set a cookie, or read a header of the request or its
  `ip`) carries `cache-control: private` and `vary: cookie`, so a shared cache never gives
  one visitor's page to another. That holds whatever time the route gave *(since 0.8.6: the
  route's own `cache-control` went as it was, `public` included)*. A `cache-control`
  that does not say `private` or `no-store` (`public`, `s-maxage`, a `max-age` alone, or one
  with no time, which a shared cache may keep by `Expires` or its own reckoning), whether from
  `respond`, from `file`'s `cache` or from a `site_headers` rule, is sent as `private` with its
  time kept for the visitor's own browser, so a cache in front
  that ignores `vary` (Cloudflare keeps a `.pdf` or a `.png` with no rule) cannot hand Ana's
  file to the next visitor. A `cache-control: null` takes the header away, Quillo's `private`
  included, as `null` does for any header: such a cache may fill that silence. The fields a
  CDN reads before `Cache-Control`
  (any `...-Cache-Control`, such as `CDN-Cache-Control` and `Akamai-Cache-Control`, and
  `Surrogate-Control`, `Edge-Control` and nginx's `X-Accel-Expires`) are left out of such an
  answer. The log says so once for each path, and
  `quillo check` warns where a route writes such a `cache-control` itself. A route that
  reads no one keeps its `public`.
- A `content-security-policy` needs nothing added for Quillo's own scripts *(since 0.8.6: one
  that refused inline code stopped every component, and nothing said why)*. Where the
  policy refuses inline scripts (the guide's own `default-src 'self'` below does), each one
  Quillo wrote into the page is named by its hash in `script-src`, which is made from
  `default-src` when the policy has none. That covers the components' loader, the links'
  prefetch, the page's state, the development script, and waiting components' parts, which
  share one line, so the policy does not grow with them. The stream player is then loaded by
  such a script, which a policy with `'strict-dynamic'` takes. Quillo's own files (the
  bundles, the page's sheet) still need `'self'` in a policy that names sources: one that
  allows nonces alone refuses them. Where it
  refuses a `style` attribute, the islands' `display:contents` moves into a `<style>` in the
  head, hashed in `style-src`. A hash, not a nonce, so that a page kept by a cache stays
  valid. A policy that already lets inline code run (`'unsafe-inline'` with no nonce or hash)
  is left as it is, as a hash would turn that off. Under such a policy a page's links are
  prefetched with `fetch`, as in Firefox and Safari: Chrome's speculation rules, written for
  each link as the pointer comes, pass no policy that names a hash. The program's own inline
  scripts are not added: give them your own nonce
  or hash, or put them in a file the page loads. Only a policy in the answer's headers is
  read: one in the page's own `<meta http-equiv>` is the program's to keep up to date, so
  set it with `site_headers` instead.
- `site_headers(map)` *(since 0.7)* at the top level adds headers to every answer that does not set
  them itself, and `site_headers("/admin", map)` to those under a path; a longer path's
  rule wins over a shorter one's. A `null` value takes away one Quillo sends:
  `"server": null` takes away `server: Quillo`, and a text replaces it (a route's own
  `server` still wins). Names are
  checked, and values are one line; `content-length`, `transfer-encoding`, `connection`,
  `set-cookie` and `content-type` are refused, as a route sets them:

  ```quillo
  site_headers({ "content-security-policy": "default-src 'self'", "referrer-policy": "same-origin" })
  site_headers("/embed", { "x-frame-options": null, "content-security-policy": "frame-ancestors *" })
  ```

  They reach the answers of a program it mounts, and of a service it serves under a prefix,
  too, below their own rules: the mounted program's rules and its routes' headers win, and
  what they take away (`null`) stays away. A mounted program's page is written with the
  mounting program's policy as well as its own, so that Quillo's scripts in it are let
  through both; a service `--split` starts is sent the app's policy for the path with each
  request (signed) and writes its page with it the same way *(since 0.8.9: a program's CSP,
  HSTS and `Referrer-Policy` never reached `/shop/*` or a service's pages)*.
- Text answers are gzipped for browsers that accept it: a 200 with a body of 1 KiB or
  more whose type is `text/*` or names `json`, `javascript` or `svg`, with `vary:
  accept-encoding`, which the plain copy of such an answer, sent to a client that takes
  no gzip, carries too. `Accept-Encoding` is read as HTTP says: names in any case, `x-gzip`
  as `gzip`, `gzip;q=0` refusing it, and `*` standing for gzip when gzip is not named. Not when the route set `content-encoding`, not streams, not partial
  files (206). There is no brotli.
- A header cannot be added from a helper: what `respond`, `stream` and `events` are given
  is the answer's, and headers for every page are `site_headers`'. Cookies are the
  exception: `set_cookie` anywhere in the request joins it. `reply status respond(...)` keeps the `respond`'s headers and body with the new
  status.

`reply status [body]` ends the request right away, from anywhere: inside a
helper, a pipeline stage or a `??` fallback. This is how middleware works:

```quillo
let auth = {
    required: (req) =>
        req.headers.authorization == `Bearer ${env("TOKEN")}`
            ? req
            : reply 401 { error: "unauthorized" },
}

route GET /me = request | auth.required | (r) => { ip: r.ip }

route GET /users/id:int {
    let user = users | find((u) => u.id == id) ?? reply 404 { error: `no user ${id}` }
    user
}
```

## What a route cannot do

The questions that come up once an app is past its first pages, answered from the
server's code:

- **A hook before every route, or a global error handler:** the hook is a `routes /`
  group with middleware around the routes that need it (see [Route groups](#routes-route-groups));
  for one route, a pipeline stage that `reply`s (above). There is no global error
  handler: a runtime error is always the plain `internal error` 500, and a 404 page of
  your own is a last `route ANY /rest:path`.
- **`request` in a helper:** `request` is read only in a route or a `server fn`; a
  function they call gets it as an argument. `session()`, `cookie(name)`, `tenant()`
  and `locale()` work in any function the request runs.
- **A response header from a helper:** no; see [What a route returns](#what-a-route-returns).
- **HTTPS, HTTP/2, HTTP/3 for pages:** plain TCP speaks HTTP/1.1 (keep-alive, pipelining, chunked bodies, `Expect: 100-continue`), HTTP/1.0 as 1.0 frames it, and HTTP/2 prior knowledge (`h2c`). With [`--https`](#options-of-quillo-run) (and `--tls-cert` + `--tls-key`, or an auto-generated local cert under `--watch`), Quillo terminates TLS 1.2/1.3 directly, negotiates `h2` or `http/1.1` over ALPN, and starts an HTTP/3 QUIC listener on the same UDP port with `Alt-Svc` (unless `--no-http3` or WebTransport uses that UDP port; use `--http3` / `--h3-port` to run HTTP/3 on its own UDP port). You can also run Quillo behind a proxy (`limer`, Caddy, nginx).
- **A WebSocket route of your own:** no. Upgrades are taken only on Quillo's own paths
  (live data, channels, [`--watch`](#options-of-quillo-run)); a route gets a plain request. Pages hear from the
  server through `live`, `events`/`listen`, or channels.
- **Bytes:** there is no bytes value. A body arrives as text (above), a route answers
  text, HTML or JSON, and `stream` sends text or lines of JSON. Files are the way bytes
  go out: `file()` sends one as it is, so write what you made (a PDF, an image) under the
  program's folder and serve it from there. The body is read whole, up to [`--max-body`](#options-of-quillo-run),
  before the route runs: it cannot be read as it arrives.
- **A time limit on a route:** for computing, starting the program with [`--max-compute 2s`](#options-of-quillo-run) (`quillo run main.qwe --max-compute 2s`) ends a request that
  computes that long without letting go, as a 500; see
  [Concurrency](#concurrency-and-reloading). A wait is not limited: a route waiting on
  something that never comes holds its coroutine for good, and no one else. Also limited
  is the socket: a request head not whole after 30 s, or a body of which nothing has
  come for 30 s, is answered 408 and dropped (a body that keeps coming may take as long
  as it takes), a keep-alive connection is closed 60 s after its last answer ended (a pooling
  proxy in front should keep connections idle for less), and a client that
  stops reading its answer is let go after 30 s.
- **Rate limiting:** none for routes (a `rate_limit` builtin was removed). Count what
  matters in a table of your own: wrong PINs per account, uploads per hour. What is
  limited by itself: 256 large files being sent at once (8 per client), 4096 pages
  waiting for live data (256 per client), answered 503 with `retry-after: 5`.
- **The visitor behind a proxy:** `request.ip` is the TCP peer, unless [`--trust-proxy`](#options-of-quillo-run)
  names it (see [Live data](#live-data)): `X-Forwarded-For` and `X-Forwarded-Proto` are read
  from no one else. An
  `x-request-id` a proxy sends is kept and echoed.
- **Matching the host or a subdomain in the route line:** no; match the `host` header
  in a request pattern, or use `tenant_from` (see [Many tenants](#many-tenants)).
- **Logs anywhere but stderr:** the request log and errors go to stderr, text or JSON
  (see [Logs and metrics](#logs-and-metrics)); a service manager or a container collects
  them. There is no log file or syslog option.
- **Quillo's own addresses.** Under `/_quillo/` the server answers: `health`, `ready`
  and, with [`--metrics`](#options-of-quillo-run), `metrics`; `live` (the live-data WebSocket, or a long poll where
  it cannot open); `wt` and `wt-ticket` (channels; `wt-ticket` is 404 for a program that
  surely uses none: no `channel`, `media` or `js` in it, nothing mounted, no service and no
  plugin *(since 0.8.9)*); `events`, `dev` and `src/...`
  (`--watch`); `quillo.js`, `media.js`, `b/<hash>.js`, `r/<hash>.js` and
  `s/<hash>.css` (what pages load); `rpc/<name>` (`server fn` calls) and `markdown`;
  `service/<name>` and `join` (services); `announce` ([`--register`](#options-of-quillo-run)); `describe`
  ([`--describe`](#options-of-quillo-run)); `posted/<id>` (in an app, a form's answer: the last 16 are kept for an hour each and shown again on Back, and one no longer kept sends the page to its form *(since 0.9.4)*). `job/<name>`, `channel/<name>`, `udp/<port>` and `later` are the
  process's own, for its instances, and are 404 to anyone else. Anything else there is
  404. Under a mount or [`--base`](#options-of-quillo-run), `/shop/_quillo/...` serves the mounted program's
  pages' needs (its bundle, calls, live data) and its `ready`; `health` and `metrics`
  are the process's, at the root.

## Idempotent requests

A client that sent a payment and got no answer (a timeout, a dropped connection) cannot
tell whether it was made. `idempotent(f)` lets it send the request again: a request
with an `Idempotency-Key` header runs once, and the same request again with the same
key gets the first answer, without running again. It works as Stripe's API does
([idempotent requests](https://docs.stripe.com/api/idempotent_requests); the header is
the IETF's [draft](https://datatracker.ietf.org/doc/draft-ietf-httpapi-idempotency-key-header/)):

```quillo
route POST /payments { json: { to: str, amount: dec } } = idempotent(() => {
    let id = pay(to, amount)?
    respond(201, { id })
})

server fn transfer(from: str, to: str, amount: str) =
    idempotent({ isolation: "serializable", retries: 5 }, () => move(from, to, amount))
```

A client of the route sends the key in a header, and the same key again when it retries:

```sh
curl localhost:8080/payments -H "Idempotency-Key: $(uuidgen)" --json '{"to": "bob", "amount": "12.50"}'
```

A page calls the `server fn` as any other; it makes the key and sends it by itself, so
the component has nothing to add for it:

```quillo
component Pay() {
    state sent = null
    <div>
        <button onclick={() => { sent = transfer("ana", "bob", "12.50") }}>Send 12.50 to Bob</button>
        {is_err(sent) ? <p>Not sent: {error(sent)}</p> : sent && <p>Sent, transfer {sent.id}</p>}
    </div>
}
```

Sent twice with one key, the second answer is the first, with `Idempotent-Replayed: true`,
and `move` has run once:

```sh
curl localhost:8080/_quillo/rpc/transfer -H "Idempotency-Key: k-77" --json '["ana", "bob", "12.50"]'
# {"ok":{"id":1}}
curl -i localhost:8080/_quillo/rpc/transfer -H "Idempotency-Key: k-77" --json '["ana", "bob", "12.50"]'
# idempotent-replayed: true
# {"ok":{"id":1}}
```

- The client makes up the key (a UUID; 1 to 255 visible characters, else 400), and sends
  the same one when it sends the request again. A request with the key and another
  method, path, query or body is refused with 422. One that comes while the first is
  still running gets 409, and should be sent again a moment later. Neither runs.
- The answer kept is the status, the headers (not `Set-Cookie`) and the body; a request
  again gets it with `Idempotent-Replayed: true`. A streamed answer (`stream`, `events`)
  cannot be kept. Answers are kept 24 hours, then the key is new again: `{ max_age:
  "7d" }` (seconds, or a duration as for cookies, up to 366 days) keeps them longer.
  Expired ones are deleted as requests come. When the database that keeps them cannot
  be reached, the request is answered 503 with `{"error": "could not record the
  Idempotency-Key"}` (or `could not read`); the database's message goes to the log, and to
  the answer only under `--watch` *(since 0.8.7: it reached the visitor)*.
- A key runs at most once, whoever asks, within the tenant and the mount point. Who may
  see its answer is compared at the strongest level both sides have: the `user` option
  (a str or an int, as `{ user: token.owner }`), then the session (a hidden id its cookie
  carries, or an older cookie's `session().user`), then each of `Authorization`,
  `Proxy-Authorization`, `X-Api-Key`, `Api-Key`, `X-Auth-Token` and `X-Access-Token`,
  then nobody. The same gets the answer. Different, or no level in common, gets 409, with
  nothing run or shown, also after signing out or losing a cookie: the work is never done
  twice. A plain cookie is not seen. The `user` option gives each user a row of their
  own, so two accounts may use one key; clients sharing keys without it get the 409, so
  pass `{ user }` or use unique keys. A header key and a form field's key are two keys,
  and rows from before 0.8 have no owners.
- Without the header, `f` simply runs; `{ required: true }` answers 400 instead. Under
  [`--secure`](#held-to-its-security-checks---secure) *(since 0.8.30)* a request with no
  key is answered 400 unless the call says `{ required: false }`.
  Outside a request (a script, a job), `f` runs.
- **A plain form** cannot send a header, so `<form method="post" idempotent>` carries a key
  of its own, made as the page is rendered, in a hidden field (`_idempotency_key`) that
  `idempotent` reads where there is no header, `{ required: true }` included. The browser
  shows the answer to the last of two clicks, so that one waits for the first and gets
  its answer, not a 409, and the form edited and sent again is another request, not a
  422. A page with such a key is never kept by a cache.

  The whole round trip: the page with its form, and the route it posts to, which places
  the order once however many times the form is sent (a double click, the browser sending
  it again after an answer was lost):

  ```quillo
  db.open("shop.db")
  db.exec("create table if not exists orders (id integer primary key, item text not null, qty int not null)")

  route GET /order =
      <html><body>
          <form method="post" action="/order" idempotent>
              <input name="item" value="Coffee beans"/>
              <input type="number" name="qty" value="1"/>
              <button>Place the order</button>
          </form>
      </body></html>

  route POST /order { form: { item: str, qty: int } } with db = idempotent(() => {
      let o = db.one("insert into orders (item, qty) values (?, ?) returning id", item, qty)
      respond(201, <p>Order {o.id} placed: {qty} × {item}</p>)
  })
  ```

  The page the browser gets has the key in the form, a new one each time the page is made:

  ```html
  <form method="post" action="/order"><input type="hidden" name="_idempotency_key" value="5760b74f-41cb-4067-a450-986f06988301">...
  ```

  The form sent twice with that key is one order. The second answer is the first one,
  with `idempotent-replayed: true`, and the table has one row:

  ```sh
  curl -i localhost:8080/order -H "Origin: http://localhost:8080" -d item=Tea -d qty=2 -d _idempotency_key=5760b74f-...
  # HTTP/1.1 201 Created
  # <p>Order 1 placed: 2 × Tea</p>
  curl -i localhost:8080/order -H "Origin: http://localhost:8080" -d item=Tea -d qty=2 -d _idempotency_key=5760b74f-...
  # HTTP/1.1 201 Created
  # idempotent-replayed: true
  # <p>Order 1 placed: 2 × Tea</p>
  ```

  The visitor who clicked twice sees "Order 1 placed" once, as the page the second click
  brings. Loading `/order` again gives a new key, so a second order on purpose is a new
  order (2), and so is the form sent again with `qty` changed.
- In a function a service answers with, the key is the call's own id, which is the same
  for each try, so a step is one word: `server fn charge(ref: str, cents: int) =
  idempotent(() => ...)`. Its value is kept and given again, and what would refuse a
  request is a runtime error there, so the call is sent again. It holds across a crash,
  which a service's memory of its calls does not (see [Services](#services)).
- `idempotent` answers the request with what `f` gives, as the route or server fn would
  have: it ends the request, so make it the last thing. What comes before it (an
  `auth.required`, a pattern, a 400 for a bad form) runs every time and is not kept,
  as Stripe keeps nothing for a request that failed validation.
- A server fn whose body calls it gets a key from the page with each call. The page sends the
  call again, with its key, when the connection fails, or the answer is 409 or 502 to
  504: up to three more times, a quarter, half and a whole second later.

**What is guaranteed.** The answers are kept in `_quillo_idempotency`, in the program's
database (the tenant's, with a database per tenant), and `f` runs in a transaction on
that database, which `idempotent` begins (so it takes `isolation` and `retries`, and is
called outside `db.transaction`). The answer is written in that transaction, before it
commits: the work and its answer are kept together, or neither is.

- Before running, the key is claimed in a statement of its own, so that another request
  with it sees it running (409).
- When `f` returns, its answer is written and the transaction commits; then the answer
  is sent. When `f` fails, returns an error value or replies early, the transaction
  rolls back, the claim is given up, and the answer is sent but not kept: nothing
  happened, so a retry runs again. To keep a refusal ("not enough money"), return it:
  `respond(422, { error })` commits (what `f` wrote with it too) and is kept. A server
  fn's error value is not kept: the page's retry asks again.
- If the server stops (or loses the database) part way, the database rolls the
  transaction back, and the claim is left. A minute after it was made, the next request
  with the key, from the same visitor, takes it over and runs; without a transaction
  (`transaction: false`) every try gets 409 until the key expires, so keep `max_age`
  longer than such work. If the first was only slow, and is still running
  then, at most one of the two commits: the claim is taken over only while it is not
  answered, and an answer is written only by the claim's holder, in its transaction; the
  other rolls back and gets the first's answer, or 409.
- On SQLite a transaction holds the database, so a second request with the key that
  comes while the first runs waits for it, and gets its answer. On PostgreSQL and MySQL
  it gets 409.
- Work outside that database is not in the transaction: `http.post` to a payment
  provider, another `db.connect`, files. For a handler that is mostly that,
  `{ transaction: false }` runs `f` without one, and keeps every answer, failures too
  (as Stripe does), since part of the work may have happened. A server that stops there
  leaves the key running: it is not known whether the work happened, so requests with
  the key get 409 until it expires. Give the provider the same key, if it takes one,
  so that it too makes the payment once. When the run ends after a call to a Quillo
  [service](#services) that was never sent (no connection, an open circuit), with an early reply
  (`?? reply 503`), a `?` that passes its error on or a failure after it, that end is not kept
  *(since 0.8.12; it was replayed to every retry)*: nothing reached the service, so the retry
  with the key runs again. After a call that may have run (no answer in its time, a 503, a
  502 or 504 the service did not sign), after the service answered (a value, an error value,
  a 4xx; a failure further down the chain is the service's answer), and once the run has made
  any other outbound call (`http.*`, push, UDP), its end is kept. The run has no transaction,
  so what it wrote to its own database before the call is written again by the retry.
- A [service](#services)'s function that changes data commits in the service, not in this
  transaction. When its answer is lost (the service stopped part way, the network dropped
  it), the call fails, the transaction rolls back and gives the key up, and the client's
  retry calls the service again *under the same call id* *(since 0.8.12; a new one before, so
  the service changed its data twice)*: a call made inside an `idempotent` run takes its id from
  the run's key and its place in the run (the n-th call of that function), and the service
  gives the answer it kept for that id when its function uses `idempotent` too. The chain
  goes on down: the service's own calls inside its run get ids from it, signed to it in the
  `x-quillo-root` header, so shop → billing → ledger, each `idempotent`, posts once after a
  crash anywhere along it. Ids follow the key, the request and the call's place, signed
  with the program's own secret, so another request with the same key gets other ids; a
  service refuses an id it knows that comes with other arguments, from another caller or
  for another function, and never answers it from its record. Calls inside `parallel`'s
  functions get ids of their own and are not chained. A retry after a restart sends the same
  ids only with `QUILLO_SECRET` (or the services' secret) set; without one, ids last as long as
  the process. The same signed call sent again returns its remembered answer without running
  again; a call past the time window or with anything changed is refused (401). Stripping `x-quillo-root` or
  replaying a signed answer takes someone on the path between the programs: use TLS between
  them. Upgrade services before
  their callers: a 0.8.11 service remembers an error value it gave for 11 minutes, which a
  0.8.12 caller's retry then gets again.
- Work at another site is not made safe that way. `quillo check` warns where an
  `idempotent` run in its transaction reaches `http.post`, `put`, `patch`, `delete` or an
  `http.request` that is not `GET`, `HEAD` or `OPTIONS` *(since 0.8.12; before, the warning was
  for service calls)*, directly or through the program's functions: ``main.qwe:6: warning:
  `idempotent` reaches `http.post`, which may change data at another site, outside its
  transaction: ...``. Send the site a key of its own that is the same on each try (its
  `Idempotency-Key` header, made from this request's key, which silences the warning); where
  it takes none, look up whether the first request's change is there before sending it
  again; or give `idempotent` `{ transaction: false }`. A call made later
  (`billing.later.charge(...)`) waits in this transaction's database.

## Prefetching {#routes-prefetching}

Every page a route makes asks for the pages it links to before they are clicked: a
link of the same site pointed at (for 65 ms), pressed, touched or reached with Tab. By
the time the click lands, the page is there. The few lines of script that do it go only
on a page with something to follow: a link, a `<script>` (which may add links) or a
component; a page with none (a table, a receipt) is sent as the route made it. Browsers with speculation rules (Chrome,
Edge) keep the page for the navigation themselves; others get it in the background and
keep it in their cache for 30 seconds, which the server allows for this, unless someone
has logged in or out.

- **Prefetching changes nothing.** A route asked for ahead of a click may read (the
  database, files, other servers) but not write: `db.exec` or SQL that writes, assigning
  a global variable, cookies and sessions, files, `publish`, `notification.send`, `http.post` and the like,
  `http.request` with a method other than `GET`, `HEAD` or `OPTIONS`, `http.stream` with one
  or a `body`, `udp.send`, `udp.reply`, `channel.send`, `channel.broadcast` *(since 0.8.9:
  these were sent, as the visitor)*,
  and calls to services stop it, and it is answered "not prefetched" (503, which the
  browser drops; the request log shows it as any 503, with no error line). The page is
  then made, as usual, when the link is followed. So pointing at a `GET` that does something (a
  logout link, a counter) never does it; following a link does, from another site too, with the
  visitor's session: a write they would not want done for them belongs in a `POST` (see
  `writes` under [Routes](#routes)). A prefetch runs such a `GET` as far as its first write:
  `quillo check` warns of one that writes the database, a file, another server or a service
  and is not tagged `route writes` *(since 0.8.11)*, which a prefetch refuses before it runs.
  A page prerendered runs none
  of its components, `server fn`s or live updates until someone opens it.
- **Links a page's components follow** are fetched for the state of the components on the
  page they lead to, so those start with their data and no `null` first (see
  [Single-page apps](#single-page-apps)). It is kept for 30 seconds, until a `server fn` is
  called, and only for components not already on the page; the others ask as usual.
- **Keeping up with changes:** a request that changes something, or logs someone in or
  out, answers with `Clear-Site-Data: "prefetchCache", "prerenderCache"`, so a page kept
  for a click is not shown out of date; Chrome obeys it from version 138. A `GET` does not
  send it, nor a `POST` that only reads. Elsewhere, a change that is not a login can be up
  to 30 seconds old on the click.
- **When the server is busy:** with anyone waiting, a prefetch is refused before it runs,
  so prefetches never go ahead of a visitor.
- **Seeing what it does:** the log marks them, `GET /docs -> 200 (0.4ms) prefetch`, and
  `"prefetch": true` under [`--log json`](#options-of-quillo-run). Started with [`--metrics`](#options-of-quillo-run)
  (`quillo run main.qwe --log json --metrics`), `quillo_prefetches_total` counts
  those `answered`, `refused`, and `used` by a click, as a page reports in Chrome and Edge.
- **What is left alone:** links to other sites, with `target` or `download`, to the
  same page (`#section`), anything inside an element with `data-no-prefetch`, and every
  link on a connection saving data.
- A route that sets its own `cache-control` keeps it. Starting the program with
  [`--no-prefetch`](#options-of-quillo-run), `quillo run main.qwe --no-prefetch`, turns prefetching off.
- **Pages sent as written:** a file `file()` or `files()` serves (the page for a miss too), and any answer with an
  `etag` or a range, goes out as its bytes are, so its `ETag` and `Content-Range` name what
  is sent: no prefetching script is added to it, nor [`--watch`](#options-of-quillo-run)'s.

## Streaming

A route can send its answer as it makes it: a large export row by row, a job's
progress, a model's reply word by word. The client has the head at once, and each
`send` as it is made.

```quillo
route GET /orders.csv with db = stream((send) => {
    send("id,total\n")
    for o in db.query("select id, total from orders") { send(`${o.id},${o.total}\n`) }
}, { type: "text/csv", headers: { "content-disposition": "attachment" } })

route GET /jobs/id:str/progress = events((send) => {
    for step in range(10) {
        work(id, step)
        send({ done: step + 1, of: 10 }, "progress")   // a value, and an event name
    }
})

// A model's answer, passed on as it arrives.
route POST /ask with http, env = events((send) => http.stream("https://api.example.com/v1/chat", send, {
    body: { prompt: request.json.prompt, stream: true },
    headers: { authorization: `Bearer ${env("API_KEY")}` },
}))
```

- `stream(f)` sends what `send` is given: text as it is, other values as a line of
  JSON (newline-delimited JSON, with `type: "application/x-ndjson"`). `events(f)`
  sends Server-Sent Events: each value as JSON in an event's data, with a name if
  `send` is given one; `send(null)` is a comment, which keeps a quiet connection
  open. `send(value, { event, id, retry })` names the event, gives it an id, which the
  browser sends back as `Last-Event-ID` when it connects again, and says how many
  milliseconds a client waits before it does; `send(null, { id: "8" })` sends an id
  alone. Another option, or a `retry` that is not a whole number, ends the stream with
  an error. A program that goes on from the last id reads it in
  `request.headers["last-event-id"]`:

  ```quillo
  route GET /feed = events((send) => {
      let from = int(request.headers["last-event-id"] ?? "0") ?? 0
      for n in range(from + 1, from + 100) {
          send({ n }, { event: "tick", id: str(n), retry: 2000 })
          sleep(1000)
      }
  })
  ```
- `{ status, headers }` are those of [`respond`](#what-a-route-returns): a status with no
  body (204, 205, 304) or a 1xx is refused, so no function runs after a head that has no
  body to send, and a header's `null` is no such header.
- An HTTP/1.0 client, which reads no chunks, gets a stream with no length, ended by
  closing the connection.
- The rest of the server carries on meanwhile. A `send` waits only when the client
  reads slower than the program writes, and then it waits as a database call does,
  holding up no other request. Proxies are asked not to hold the answer back.
- When the client goes away (or the server stops), the next `send` ends the
  function, so a stream that runs until someone leaves stops when they do. An
  error in the function after the answer began cuts the connection, so the client
  knows the answer is incomplete.
- `http.stream(url, f, { method, body, headers })` reads another server's answer as
  it arrives: `f` gets each event (its data, parsed as JSON when it is, its name, its
  id and its `retry`: `(data, name, id, retry)`, the id being the last one the stream
  gave, as a browser keeps it), each line of newline-delimited JSON, or each piece of
  text, and may stop it by returning `false`. Given `send`, what arrives goes straight
  on. It gives `{ status, ok, headers, trailers, cookies, tls }` once the answer has ended (with the
  `body` when it is not a success), or an error value when it could not be had (also
  when one event or line goes past 16 MiB without ending). The map also takes
  `redirects`, `public_only`, `ca`, `cert`, `key`, `http` (`"auto"`, `"1"`, `"2"`, `"h2c"` or `"3"`), and *(since 0.9.4)* `tls_min` and `post_quantum` (see [HTTP client](#http-client)).
  In `stream(f, options)` and `events(f, options)`, you can pass `trailers` in `options` or inside `headers`, or pass `send(data, { trailers: { ... } })` during a `stream` to send HTTP/2 or HTTP/3 trailers at the end.

```quillo
// Serve HTTPS + HTTP/2 (ALPN) + HTTP/3 over QUIC (--https --tls-cert cert.pem --tls-key key.pem)
// Plain TCP accepts HTTP/1.0, HTTP/1.1, and HTTP/2 prior knowledge (h2c).
route GET /proto = { protocol: request.protocol, scheme: request.scheme }

route GET /digest = respond(200, "payload\n", {
    "content-type": "text/plain; charset=utf-8",
    trailers: { "x-checksum": "sha256:9f86d0", "x-done": "yes" },
})

route GET /stream-digest = stream((send) => {
    send("part 1\n")
    send("part 2\n", { trailers: { "x-stream-end": "ok" } })
})

route GET /events-digest = events((send) => {
    send({ step: 1 }, { event: "progress", id: "1" })
    send({ step: 2 }, { event: "done", id: "2", trailers: { "x-stream-end": "ok" } })
})
```
- In a page, `receive(url, f, { method, body, headers })` in a handler sends the
  request (a file from an input as `body` goes as it is) and calls `f` with what the
  answer streams, until it ends; `listen(url,
  f)` in a component's code follows a stream for as long as the code that called it
  stands, and opens it again if the connection drops, sending the last event's id as
  `Last-Event-ID` and waiting the `retry` the server gave, if it gave one:

```quillo
component Chat() {
    state answer = ""
    <div>
        <button onclick={() => receive("/ask", (part) => { answer = answer + part.text }, { body: { prompt: "hi" } })}>Ask</button>
        <p>{answer}</p>
    </div>
}

component Progress(job: int) {
    state done = 0
    listen(`/jobs/${job}/progress`, (p) => { done = p.done })
    <progress value={done} max="10" />
}
```

Each open `listen` holds one of the six connections a browser keeps to a site over
HTTP/1.1, across its tabs. That suits a job's progress or a reply being written; for
data every page follows, `live` (see [Live data](#live-data)) shares one WebSocket.
Outside the server (a program's own requests in tests), the function runs first and
the whole answer is sent at once.

## UDP

A program can take UDP packets on a port, answer them, and send its own: readings from
sensors, syslog, a game's moves, metrics.

```quillo
let readings = []

udp.listen(9000, (p) => {
    readings = readings + [json.parse(p.text)]   // pages with live(...) on it follow
    udp.reply(p, "ok")                           // sent back from port 9000
})

udp.send("10.0.0.5", 514, "<14>app started")
```

A page that shows the last readings as they come, and a sensor's packet sent from a
terminal (`nc` stands in for the device):

```quillo
server fn latest() -> list = readings | drop(len(readings) - 10)     // the last ten

component Readings() {
    state rs = live(latest)
    <ul>{for r in rs => <li>{r.sensor}: {r.c} °C</li>}</ul>
}

route GET / = <html><body><Readings/></body></html>
```

```sh
echo '{"sensor": "hall", "c": 21.5}' | nc -u -w1 127.0.0.1 9000     # prints ok, the reply
```

Each packet adds a line, `hall: 21.5 °C`, to every page open on `/`, without a reload.

- `udp.listen(port, f, { host, queue })` is written at the top of a program. The port is
  taken when the program runs, so one that is in use is an error at once. `host` is the
  address to listen on: every IPv4 address, `"0.0.0.0"`, unless given; `"::"` for IPv6
  as well. There is no multicast, and packets are plain: no DTLS.
- `f` gets each packet: `{ text, bytes, from: { host, port }, port, at }`. `text` is the
  packet as text, or `null` when it is not UTF-8; `bytes` is its bytes as a list of
  numbers; `at` is when it came, in milliseconds since 1970. A handler written with no
  parameter is called with none.
- The handler runs like a request: waiting on a database or `http.*` holds up no one, and
  it sees the program's globals, so a page following them with `live` sees each packet.
  Packets reach it in the order they came, one at a time. An error in it is logged and
  the next packet goes on.
- Packets wait in a queue while the handler is busy (10,000 unless `queue` says
  otherwise, and 64 MiB at most). A full queue drops its oldest packet, as UDP would,
  except that a sender holding more than half of it while others wait has its new packet
  dropped, so one sender cannot push out the rest *(since 0.7)*. More than half is of the
  queue's packets when it is full by count, and of its bytes when it is full by size, and a
  sender is its address, or for IPv6 its /64 *(since 0.8.9: by bytes alone, so a sender of
  empty packets filled the queue and was never held back)*. A batch the server could
  not take for five seconds is dropped with a line in the log; on a server started with
  [`--metrics`](#options-of-quillo-run) (`quillo run main.qwe --metrics`),
  `quillo_udp_received_total` and `quillo_udp_dropped_total` count them. Nothing slows
  a sender down, so where packets come in bursts faster than the handler takes them,
  give `queue` room for the largest burst.
- `udp.send(host, port, data, { from })` sends one packet; `udp.reply(packet, data)` sends
  back to where a packet came from, from the port it came to (as most protocols expect).
  `data` is text, a list of byte values, or any other value as JSON; a packet holds up to
  65,507 bytes. Both return `null`, or an error value when the host has no address or the
  system refuses the packet; a port outside `1..65535`, more than 65,507 bytes, `null` data, or a `from` port the
  program does not listen on is a runtime error. A host name with both kinds of address
  is sent to over IPv4. They need the `net` effect.
- With [`--reload`](#options-of-quillo-run) and [`--watch`](#options-of-quillo-run), a port the program still listens on stays open, and its
  packets go to the new version's handler; a port it stopped listening on is closed
  (after 3 s, in case the next version takes it back).
- One program on a machine listens on a port: run with [`--instances`](#options-of-quillo-run), the instances share
  the socket. A program mounted in another (`mount /x = "x.qwe"`) gets its own ports' packets.

## Channels

A channel carries messages between the server and its pages as they happen: moves in a
game, cursors, readings from a device, a chat. Pages send to the program, which answers
one page, all of them, or none.

```quillo
channel.on("game", (msg, peer) => {
    // Everyone else in the channel sees the move.
    channel.broadcast("game", { id: peer.id, pos: msg.pos }, { except: peer })
})

component Board() {
    state others = {}
    let game = channel.open("game", (m) => { others = set(others, m.id, m.pos) })
    <canvas onpointermove={(e) => game.send({ pos: [e.clientX, e.clientY] })}/>
}
```

- In a component, `channel.open(name, f)` opens a channel for as long as the code that
  called it stands (the component leaving the page closes it): `f` gets each message the
  server sends on it, and `.send(value)` sends one to the server. On the server, while
  the page is rendered, it opens nothing. The component loads as soon as the page is idle,
  as one with `listen` does, so it hears what comes before anyone touches the page
  *(since 0.8.5: only once someone reached for it, unless it was the page)*. `f` may
  answer on the channel it is the callback of, since it runs after the `let` is set: the
  server greets each page as it joins (again, after a drop), and the page says which room
  it shows:

  ```quillo
  channel.on("room", (msg, peer) => {
      if msg.op == "open" { channel.send("room", peer, { t: "shown", room: msg.room }) }
  }, { join: (peer) => {
      channel.send("room", peer, { t: "hello" })
      true
  } })

  component Room(id: str) {
      state shown = ""
      let room = channel.open("room", (m) => {
          if m.t == "hello" { room.send({ op: "open", room: id }) }
          if m.t == "shown" { shown = m.room }
      })
      <p>{shown}</p>
  }
  ```
- On the server, `channel.on(name, f, { join, leave, tenants })` is written at the top of a
  program, once for a name. A name is letters, digits, `_`, `-`, `.` and `:`, at most
  64 characters. `f(msg, peer)` gets each message from a page; `peer` is `{ id,
  session }`, its `id` twelve hex characters made for the connection (a page that
  reconnects has a new one), and `session()` in `f` is the page's session too, as it
  was when the page connected: someone who signs in afterwards is seen so once the page
  reconnects. So is its tenant. Messages reach `f` in the order they came, one at a time,
  as UDP packets do (see [UDP](#udp)): like a request, with waits holding up no one. An
  error in `f` is logged and the next message goes on. Each of `f`, `join` and `leave`
  is called with as many arguments as it declares.
- `join(peer, name)` decides whether a page may join (anything but `null`, `false` or an error
  says yes): anyone who can open a page can ask, so a channel whose messages are not for
  everyone has one (`(peer) => peer.session.user != null`). `name` is the channel's, as a
  media stream's rule is told its stream's (see [Media](#media)) *(since 0.8.9)*. The session
  a page brings is its own program's: in a program that mounts others, a page of one sees its
  session in that program's handlers only, and none in another's *(since 0.8.9: a session a
  visitor set in one program was taken by another's `join`)*. `leave(peer)` hears that a
  page left, or closed (for each channel it was in; not when the server itself
  stops). A channel no `channel.on` names may be joined, to hear what the program
  broadcasts on it; what pages send on it goes nowhere. There is no list of who is
  present beyond `channel.peers` and what `join` and `leave` record. What `join`
  broadcasts on its channel, or sends to the page that is joining, reaches that page
  too, right after its yes: a roster broadcast as someone enters is the first thing
  they hear. So does what is broadcast between the yes and the page hearing it. A page
  asks to join a room once at a time, and each `join` that said yes gets exactly one
  `leave`, also when the page left or closed while its `join` was still running, so a
  count kept by the two (`online += 1`, `online -= 1`) stays right.
- **Each tenant has its own room** of a channel (see [Many tenants](#many-tenants)): pages on
  `acme.example.com` and `evil.example.com` joining `lobby` are in two rooms *(since 0.7:
  one room for all)*. What code run for a page or a request broadcasts, sends or lists
  (`channel.peers`) is its tenant's room's; with no tenant, the bare domain's, the room of
  no tenant. Code run for no one, a job, a tick or the top level, reaches every tenant's
  room, and `with_tenant(name, f)` one tenant's. `{ tenants: "shared" }` makes one room
  for every tenant. Under `--split`, a service's channel is per tenant whatever it says,
  and while a service does not answer (it is starting again, or down), a page cannot join a
  channel no program claims, as it may be that service's *(since 0.8.9: it joined as no
  one's, without the service's `join`, and stayed once the service was back)*.
  Pages may ask of 4,096 channel names in all; past that a page asking to join is told no.

  A chat for people who are signed in, with both sides:

  ```quillo
  channel.on("lobby", (msg, peer) => {
      channel.broadcast("lobby", { from: peer.session.user, text: msg.text })
  }, {
      join: (peer) => {
          if peer.session.user == null { return false }      // signed-in people only
          channel.broadcast("lobby", { from: peer.session.user, text: "joined" })
          true
      },
      leave: (peer) => channel.broadcast("lobby", { from: peer.session.user, text: "left" }),
  })

  component Lobby() {
      state lines = []
      state draft = ""
      let room = channel.open("lobby", (m) => { lines = lines + [`${m.from}: ${m.text}`] })
      <div>
          <ul>{for l in lines => <li>{l}</li>}</ul>
          <form onsubmit={() => { room.send({ text: draft }); draft = "" }}>
              <input value={draft}/>
              <button>Send</button>
          </form>
      </div>
  }

  route GET / = <html><body><Lobby/></body></html>
  ```

  Ana, signed in, sees `ana: joined` first, then each line anyone sends, her own too
  (`ana: hi all`), since the broadcast has no `except`. A visitor with no session is
  refused at `join`: the list stays empty, and what they send goes nowhere.
- `channel.broadcast(name, value, { except, reliable })` sends to every page in the
  channel and gives how many took it; `channel.send(name, peer, value, { reliable })`
  sends to one (the peer, or its id, in a room the code reaches), and gives whether it was there;
  `channel.peers(name)` gives the ids of the pages in it. They need the `net` effect,
  and wait for nothing: a page that cannot keep up misses messages rather than holding
  up the program. A message is a value, as JSON, up to 1 MiB (bytes go as a list of
  numbers; there is no binary message). Each page has room for 4096 messages on their
  way to it: when it is full, a plain message is dropped and counted, and a `reliable`
  one closes the connection, so the page comes back and joins again rather than miss
  it. Nothing is kept for a page while it is away.
- **Messages from pages wait for the handler** within bounds counted in bytes: 4 MiB a page,
  an eighth of the total a client (an address, or an IPv6 /64), a quarter a channel, and
  256 MiB in all, or [`--max-memory`](#concurrency-and-reloading) when it is smaller; and
  10,000 messages a channel. A page past its share is held back, its socket not read until
  there is room, so it loses nothing; a message sent as a datagram over WebTransport is
  dropped instead (and with 10,000 waiting, the oldest goes) *(since 0.8.9: only the count
  was kept, 10,000 messages of up to 1 MiB)*. A message over 1 KiB is read within
  `--max-memory`.
- **A message must keep coming.** One a page sends in parts, or over 4 KiB, is read in 8
  KiB pieces, counted as they come against 64 MiB for all such messages at once (or
  `--max-memory`, when smaller), an eighth of it for one client, and must be whole within
  10 s, and a second more for each 16 KiB that came. Past either, the connection ends, and
  the page connects again. A message of one frame of 4 KiB or less is read at once *(since
  0.8.9: a message never finished held up to 1 MiB for good)*.
- In the page, messages sent before the join is answered, or while the connection is
  down, wait (up to 256 a channel) and go once it is joined; sent on a channel that
  refused the page, they are dropped. `.send` gives `null`.

How messages travel:

- A page opens one connection for all its channels. Where the browser has WebTransport
  (HTTP/3, over UDP), a message that fits in a datagram (about 1,100 bytes as JSON) goes
  as one: it arrives as soon as it can, may come out of order, and may be lost, as a
  game's moves or a sensor's readings can afford to be. Larger messages, and those sent
  with `{ reliable: true }` (from either side: `game.send(v, { reliable: true })`), go on
  a stream: all of them, in order.
- Where WebTransport cannot be had (the browser lacks it, UDP is blocked, the page is
  served from a name its certificate does not cover, or it is not ready within 1.5 s),
  the page uses a WebSocket for the rest of its life, which carries messages in order,
  none lost while the page keeps up, even in a burst of thousands (`reliable` changes
  nothing there but past the queue's limit: one 4,096 messages behind loses a plain
  message and is closed for a `reliable` one, as above). The connection is opened
  again when it drops (after half a second, then longer, up to 15 s), the channels
  joined again, and what was queued sent. A page that also shows live data has two
  connections, `/_quillo/live` and `/_quillo/wt`. In a phone app or `quillo app`, which
  have no socket, both go through the app's bridge instead.
- The server listens for WebTransport on the UDP port with the HTTP port's number
  (start the program with [`--wt-port`](#options-of-quillo-run) for another, `quillo run main.qwe --wt-port 4433`), from when the first page asks to connect, on every address
  of the machine unless [`--host`](#options-of-quillo-run) is a loopback address. On
  127.0.0.1 it listens on `[::1]` too, so a page at `http://localhost`, which the browser
  may dial over IPv6, uses WebTransport in development. It makes a certificate of its
  own, good for 13 days and replaced after 11, which browsers take by its hash (they
  take such certificates for two weeks at most); [`--tls-cert`](#options-of-quillo-run) and [`--tls-key`](#options-of-quillo-run), given
  together, give it a real one. A WebTransport connection is kept alive every 5 s and
  dropped after 20 s of silence. A clean stop closes each session (`server stopping`), so
  its pages notice at once and connect to the next server; a crash or a `SIGKILL` is
  noticed by the keep-alive, within about 20 s. A session counts among the connections a server keeps
  open, as a WebSocket does (see [Live data](#live-data)), opens at most 8 streams of
  media frames and 2 both ways, and may have 1 MiB a stream, and 4 MiB in all, on its way
  before the server reads it *(since 0.8.9: it was not counted, and one session could hold
  about 100 MiB)*. Behind a proxy that passes HTTP only, open the UDP
  port to the server itself, or pages use the WebSocket. [`--no-wt`](#options-of-quillo-run) turns WebTransport
  off, as does a build without the `realtime` feature. The browser's Network panel shows
  a WebTransport session open but none of its messages, so to watch a channel's messages
  there, run with `--no-wt`: each one is then a WebSocket frame (`["m","room",{...}]`)
  (FEEDBACK42.md, Q-485).
- Broadcasts reach the pages connected to this server (its [`--instances`](#options-of-quillo-run) share them;
  servers behind limer do not relay them, see [Several servers](#several-servers)).
  With [`--metrics`](#options-of-quillo-run), `quillo_channel_pages` counts them and `quillo_channel_dropped_total`
  the messages dropped because a queue was full, or because a message was too large to hand
  to the handler within [`--max-memory`](#concurrency-and-reloading) or `--max-body`, or for
  the page's own read under `--max-memory`; messages waiting for a slow handler reach it in
  batches within those limits, none lost, a service `--split` starts included *(since 0.8.9:
  a batch past them was refused whole, its messages lost and not counted)*. The server keeps channels in memory:
  after a restart, pages reconnect and join again, with new ids, and queued messages are
  what each page kept.
- There is no WebSocket or WebRTC of your own: pages talk to the server, never to each
  other directly, and a channel is the way a page's messages reach the program.

UDP and channels together pass a device's packets on to pages as they come; see
[telemetry.qwe](https://github.com/quillolang/examples/blob/main/telemetry.qwe).

## Media

A program can take a camera's or an encoder's stream as RTP, or a page's camera, and
play it in its pages, a fraction of a second behind:

```quillo
media.rtp("cam", { video: 5004, audio: 5006 })
media.on("cam", { watch: (peer) => peer.session.user != null })

route GET / = <html><body><quillo-media stream="cam" controls muted/></body></html>
```

```sh
ffmpeg -f avfoundation -framerate 30 -video_size 1280x720 -i "0:0" \
  -map 0:v -c:v libx264 -tune zerolatency -profile:v baseline -pix_fmt yuv420p -g 60 \
  -f rtp rtp://127.0.0.1:5004 -map 0:a -c:a libopus -f rtp rtp://127.0.0.1:5006
```

- `media.rtp(name, { video, audio, host })` makes a stream: at the top of a program, or
  while it runs (a route, a channel's handler: a stream for each room), once for a name
  (asked again, it is the same stream; names are as channels'). Video is
  H.264 and audio Opus, the only codecs taken, each on a port of its own (`{ port: 5004,
  codec: "h264" }` says so in full). The packets never reach Quillo code: the server puts
  them back in order (waiting 50 ms, or 256 packets, for a late one), makes frames of
  them (it reads single NAL units, STAP-A and FU-A), and passes each on to every page
  watching, without decoding or encoding anything. The ports are on this machine alone,
  `127.0.0.1`, unless `host` names another address (`host: "0.0.0.0"` for all of them, for a
  camera elsewhere on the network) *(since 0.8.9: every address, unless `host` said)*. One
  sender is taken at a time: the first, by its address and SSRC, until it has sent nothing
  for 2 s, and another's packets are dropped meanwhile *(since 0.8.9: any sender's packets
  went between the camera's)*. The payload type is not checked, and there is no RTCP and no
  SRTP: keep the ports to the network the camera is on. The server keeps at most 600 frames
  since the last keyframe, and 32 MiB of them (256 MiB for all streams: past that a stream
  keeps none, and a page that starts watching it waits for its next keyframe).
- **Who may watch** is `media.on(name, { watch })`'s `watch(peer, name)`, asked as a channel's
  `join` is, with the page's session; `name` is the stream the page asks for, which a rule
  for a name ending in `*` needs (below). A stream no `watch` names is watched by no page
  *(since 0.7: any page could watch any stream)*.
- `<quillo-media stream="cam">` in any page plays the stream: the page loads a small
  script for it (4.5 KB compressed, `/_quillo/media.js`, put into any page that writes
  the element), which decodes with the browser's own decoders (WebCodecs) and draws on a
  canvas, about 120 ms behind the frames it has. `controls` adds a button for sound, and
  `muted` starts without it (browsers play sound only after a click on the page; a muted
  player does not decode the sound at all). Its `data-state` is `connecting`,
  `waiting`, `playing`, `ended` or `unsupported` (no WebCodecs), for styling, and
  `el.mediaStats` counts what it decoded.
- Frames travel on the page's channel connection: over WebTransport, a stream per
  track; else over the WebSocket. The server keeps the video since the last keyframe, so
  a page that starts watching shows a picture at once. A page that falls behind skips
  to the next keyframe, and so does a stream that lost a packet of video.
- A connection that drops is opened again (after half a second, then longer, up to 15
  seconds) and the page goes on watching, as a page that starts does. With no frames for 3
  seconds (the camera stopped, the connection is down), `data-state` is `waiting`.
- `media.streams()` gives a list, by name: `{ name, viewers, video: { frames, fps,
  kbps, lost }, audio: { ... } }`, the viewers being this server's pages, and `fps` and
  `kbps` 0 after 3 s without frames.
- **Pages send too.** `media.on(name, { publish, watch, tenants })` lets pages send stream `name` (or
  every stream a name ending in `*` starts: `"call:*"`), and
  `<quillo-media publish="call:42">` sends the page's camera and microphone to it, for
  every `<quillo-media stream="call:42">` to play. The browser encodes them with WebCodecs
  (H.264 baseline at 1280x720, 30 frames a second and 1.5 Mbit/s with a keyframe every
  two seconds, and Opus at 64 kbit/s, what the relay passes on) and sends the frames on
  its channel connection; the server passes them on as it does RTP, decoding nothing.
  Sound needs Chromium's capture API (`MediaStreamTrackProcessor`): a browser without it
  sends the picture alone. `publish(peer, name)` says which pages may, as a channel's `join`
  does (with the page's `session()`); without it, no page may *(since 0.7: any page
  could)*.
- **A rule for a name ending in `*` checks the name.** `publish` and `watch` are called as
  `(peer, name)`, `name` being the stream asked for (`call:42:ana`); a rule written with one
  parameter is called as before. A rule that does not read `name` lets a page it lets in for one
  stream watch, or send into, every stream the name starts, and `quillo check` warns of it
  (`` `media.on("call:*")`'s `publish` never reads which stream is asked for ... ``) *(since
  0.8.9: the rules were not told the name, so the call below, written with `session().user
  != null`, let anyone signed in watch every call and send video into anyone's)*. A video
  call is a stream per person, `call:<room>:<person>`: a person sends only their own, and
  watches only the rooms they are in:

  ```quillo
  fn room_of(name: str) = split(name, ":")[1]
  fn in_room(room) = db.one("select 1 as yes from members where room = ? and user = ?", room, session().user) != null

  media.on("call:*", {
      publish: (peer, name) => name == `call:${room_of(name)}:${session().user}` && in_room(room_of(name)),
      watch: (peer, name) => in_room(room_of(name)),
  })

  component Call(room: str, me: str, others: list) {
      <div>
          <quillo-media publish={`call:${room}:${me}`}/>
          {for p in others => <quillo-media key={p} stream={`call:${room}:${p}`}/>}
      </div>
  }
  ```

  On `<quillo-media publish>`, `no-video` or `no-audio` leaves one out. Given a MediaStream as its `source` (a
  canvas's, the screen's: `el.source = js("navigator.mediaDevices.getDisplayMedia")` in
  `@mount`), it sends that instead of the camera. Its `data-state` is `starting`,
  `sending`, `refused` (no camera, or `publish` said no), `ended` or `unsupported`, and
  `el.mediaStats` counts what it encoded and sent. Each person's picture goes once to the
  server, which sends it on to everyone watching (what video services call an SFU); there
  is no TURN relay for networks that block UDP, where the WebSocket carries it.
- **Each tenant has its own streams** of a name, as it has its own rooms of a channel
  (see [Channels](#channels)): acme's `call:42` is not evil's, and a tenant's page that
  watches a name it has no stream of watches the program's own RTP stream of that name.
  `tenants: "shared"` makes one stream for all. `media.streams()` lists the tenant's and
  the program's; `media.close(name)` ends the tenant's, and from a job, a tick or the top
  level every tenant's of that name. Pages make at most 1,024 streams, 256 a tenant, and a
  page watches at most 32 at once; a stream no page sends or watches any more goes.
- `media.close(name)` ends a stream: it stops taking RTP, lets its ports go (for another
  stream to take; it waits up to a second for that), and tells its pages, whose
  `data-state` turns `ended`, and stays so until the page reconnects, even if a stream
  of that name is made again. It gives true if there was such a stream.
- Streams are not recorded: frames go to the pages watching, and nowhere else. Write
  a recording with the encoder (ffmpeg's `-f tee`) beside what it sends. A stream lives
  on the server its packets come to: pages on another server behind a balancer do not
  see it.
- Audio and video are each played as they come, so they are in step within about a
  tenth of a second. The camera's encoder decides the picture: keyframes every second
  or two (`-g 60` at 30 fps) let pages that start watching (or fall behind) catch up
  quickly; `-tune zerolatency` keeps the encoder from holding frames back.

## Static files

```quillo
route GET /assets/path:path = files("public", path)
route GET /build/path:path = files("dist", path, { cache: "1y" })   // names that change with content
route GET /report = file("exports/report.pdf")
```

- **A path from the visitor goes to `files(folder, path)`** (below), which does not serve
  `.env`, `.git/` or the program's own files. `file()` serves the one file it is given,
  whatever its name: `file("public/" + path)` gives `/assets/.env` and `/assets/main.qwe`
  away *(the guide's example until 0.7)*, and `quillo check` warns about a `file()` whose
  path is made from text (FEEDBACK51.md, Q-657).

- `file(path, options)` takes three options and refuses any other, naming those it takes:
  `cache` (below), `download`, a name, which sends `Content-Disposition: attachment` with
  that name (written so a name in any script arrives whole), and `type`, the content type
  in place of the one the extension gives: `file("exports/r.csv", { download: "rapport
  d'été.csv", type: "text/csv; charset=utf-8" })`. An empty `type` or `download` is an
  error that says so, and so is a `type` with a line break or another control character.
- Each file goes out with an `ETag` (a weak one, from the file's size, time, inode and
  change time) and `Last-Modified`, and as it is on disk: nothing is added to an HTML
  file, so a range of it is the bytes its `Content-Range` names. Conditionals are as
  RFC 9110 has them. A browser asking with a current copy (`If-None-Match`, or an
  `If-Modified-Since` the file has not changed since, in any of HTTP's three date forms)
  gets a `304` with no body, to a `GET` or a `HEAD`; another method whose `If-None-Match`
  matches gets a `412`. `If-Match` that does not name the file's `ETag`, or an
  `If-Unmodified-Since` it has changed since, gets a `412`, on a `GET` as on a write. The
  file's own weak tag, with its `W/` or without, passes `If-Match` and `If-Range`, as
  nginx has it, so a download resumed or a video sought gets its part. A file replaced by
  one of the same size and modified time (`cp -p`, `touch -t`, a build that sets every
  file's time) is a new file, in memory and to the browser.
- The type comes from the extension: `html htm css js mjs json map webmanifest xml xsl
  txt csv svg png jpg jpeg gif webp avif ico mp4 m4v webm mp3 ogg oga wav wasm woff2
  woff ttf otf pdf zip`, and `md` (`text/markdown`), `vtt` (subtitles for `<track>`),
  `ics`, `rss`, `atom`, `jsonld`, `geojson`, `yaml`, `yml`, `toml`, `m3u8`, `mpd`, `ts`,
  `m4s` (HLS and DASH), `srt`, `tsv`, `bmp`, `tif`, `tiff`, `heic`, `jxl`, `mov`, `m4a`,
  `aac`, `flac` and `opus`, text ones with `charset=utf-8`; anything else is
  `application/octet-stream`, which `nosniff` keeps a browser from guessing at (give
  `type` then). `file()` is also the only
  way to send bytes as they are: a route's other answers are text, HTML or JSON, so a
  file made in the program (a PDF, an image from `image.convert`) is written under the
  program's folder and served from there.
- `Cache-Control` is `no-cache` (keep it, but ask each time) unless `cache` is given:
  seconds, or `"10m"`, `"12h"`, `"30d"`, `"1y"`, which allows keeping it that long
  without asking (`immutable`). Use it for files whose name changes with their content.
- `Range: bytes=…` gets a `206` with only those bytes (audio and video seeking; `If-Range`
  is honoured); the unit is read in any case (`Bytes=0-1`), the numbers are digits only
  (`bytes=+2-4` is no range, and gets the whole file), an end past the file is the
  file's end, a range that starts past the end gets a `416`, and several ranges at once
  the whole file.
- Files up to 1 MiB are kept in memory (64 MiB in all) and re-read when they change on
  disk, or are replaced. A file changed in the last moment (50 ms, or 2 s where the file
  system keeps whole seconds) is read but not kept, as git does, so one being written is
  never kept half written. A file rewritten in place while it is read is served as it was
  read (a short range says what it sent), and only one replaced at every try is
  answered `503` with `Retry-After`; a busy file is never a 404. Larger ones are sent
  from disk as they are written, on a thread of their own
  with a 64 KiB buffer, so a video costs no more memory than a page, and read a few at a
  time, so many cold files at once do not fill the memory. At most 256 such
  sends run at once, 8 for one client (an IPv4 address, or an IPv6 /64 network; past
  that, a `503` with `Retry-After`); a `HEAD`, and a range of 1 MiB or less, take no place
  among them. A reader slower than 16 KiB/s is let go after 20
  seconds, and any send stops after an hour: a browser or player goes on from there
  with a `Range` request. Behind a proxy every visitor shares the proxy's address and so
  its 8 places; limit clients at the proxy instead. The gzipped copy of a text file up
  to 1 MiB is kept too (32 MiB of them in all), rather than compressed again for each
  request. Its plain copy says `Vary: accept-encoding` as the gzipped one does, so a
  shared cache keeps both, and a `HEAD` answers as a `GET` would, gzip included.
- Paths with `..`, or starting at `/`, get a `404`.

A folder of files, as a static host serves it, is `files(folder, path, options)`:

```quillo
route GET /path:path = files("site", path)
route GET /docs/p:path = files("manual", p, { index: "home.htm", extensions: ["htm"], not_found: null, cache: "1h" })
```

- `/` and `/docs/` are their folder's `index.html`, `/about` finds `about.html`, and a
  folder named without its `/` (`/docs`) is redirected to it (301), so its pages'
  relative links work (`//docs` goes to `/docs/`, never to another host). A miss is the folder's `404.html`, sent with status 404, when it
  has one; else the plain 404. The page of a miss is `no-cache`, with `cache` or without
  (a file asked for before it was deployed is not missing in caches for a year), and is
  sent whole whatever `Range` or conditional the request had, and as written: no script is
  added to it *(until 0.8.5 it was given the prefetching script and `--watch`'s,
  FEEDBACK69.md, Q-964)*. Given another status (`reply 200 files(...)`), it is the program's
  page, and gets what a route's page gets. A route's URLs are the
  program's: `files()` serves what it is asked for, `/build/a.txt/` as `a.txt`, so a
  site whose URLs end in `/` keeps them.
- Files whose names start with a dot (`.env`, `.git/`) are not served, but `.well-known/`
  is; nor are the program's own (`.qwe`, `.qwer`, `.rs`), however the name is written for
  the file system: `lib.QWE` on macOS and Windows, `lib.qwe.` and `lib.qwe::$DATA` on
  Windows *(since 0.7)*, and a Windows short name (`ENV~1`) is refused. Each file goes as `file()`
  sends it, its `ETag`, ranges and type included. A path that leads out of the program's
  folder through a link is a miss, whether what it leads to is there or not, unless it
  leads into a folder [`--allow-path`](#options-of-quillo-run) names *(since 0.8.11)* (see [Paths
  and links](#paths-and-links)). `files` and `file` need the `fs` effect.
- A file is judged by where it leads, not by the name asked for: the index, extension and
  `404.html` pages too. A link inside the folder to an ordinary file in it is served; a
  link to `.env` or `main.qwe` under a harmless name (`settings.txt -> ../.env`) is not.
  Links inside the served folder are followed only through the dot folders a build or a
  package manager makes: `.pnpm`, `.vitepress/dist`, `.output/public`, `.next/static`,
  `.svelte-kit/output/client`, `.nuxt/dist/client`, `.vercel/output/static`, `.well-known`
  at the top, and `.pnpm`, `.deno`, `.bun` and `.store` directly under `node_modules`.
  Other dot folders (`.git`, `.ssh`, `.quillo`, `.vscode`, `.docker`, `.config`, `.cache`
  and the tools' server parts) stay refused.
- The program's own files are known by their device and inode as well as by name: the
  `.env` and `.env.*` (a service's too), the [`--env-file`](#options-of-quillo-run) and
  [`--tls-key`](#options-of-quillo-run) (kept by the path given, so a key renewed through
  a link, as certbot does, stays refused), the `.qwe`, `.qwer` and `.rs` files loaded, the
  policy files the program runs under (`quillo.policy`, and one [`--policy`](#the-policy)
  names, by any name), and the databases open. So a hard link to one, or one saved anew, is
  refused too. A file named `quillo.policy` is never served *(since 0.8.9: `quillo serve DIR`
  served the folder's own, which names the secrets' variables, inner hosts and limits)*.
- No SQLite database is served by `files()` or `quillo serve`, whatever its name:
  each is known by its content (the header, a `-wal`, `-shm` or `-journal` beside it), the
  program's, a tenant's, another program's, or one no one has open. `file("backup.db")`
  sends one named on purpose, with ranges.
- Only regular files are served (not a FIFO, a device or a folder), and the file sent is
  the one judged: a file swapped for a link to a protected one between the look and the
  open is a miss, and one saved anew is served as it is now. A file kept back is the
  miss a file not there is, with the folder's `404.html`.
- The options: `index` (a file name, `index.html` unless given), `extensions` (those a
  clean URL may leave out, `["html"]` unless given), `not_found` (the page for a miss,
  `404.html` unless given; `null` for none) and `cache`, as `file()`'s. Another option is
  a runtime error that lists them.

`quillo serve site` serves a folder that way with no program at all: `index.html`, clean
URLs and `404.html`, on [`--port`](#options-of-quillo-run) (8080 unless given: `quillo serve site --port 3000`) and with
the other [options of `run`](#options-of-quillo-run), read as `run` reads them. Its URLs are
its own, so a file asked for with a `/` after it (`/a.txt/`, `/about/`) is moved to its path
without one (301, `cache-control: max-age=3600`), only when it would be served there.
A Markdown file goes out as `text/markdown`; to show one as a page,
`markdown_page(read_file("notes.md"))` gives a whole page (a doctype, a `<head>` with
`<title>`, the text of the first level-one heading unless `title` is given, and `lang` and `html` as
options; `html: true` keeps HTML written in the text, as `markdown` does).

A file the program makes as it starts, a stylesheet compiled by an engine in Rust, is
declared with `build` at the top level:

```quillo
use "tailwind.rs"

build "/app.css" = tailwind(css`@import "tailwindcss";`, classes())
```

- It is made once the port is open, beside the requests, where work at the top level
  (`let APP = tailwind(...)`) holds the port shut until it ends. A request for it that
  comes first waits for it, and is not refused. The log says when it is done: `quillo:
  built /app.css in 1.5 s`.
- It is served at its path with the type its extension names (text; markup as HTML;
  another value as JSON; a `respond(...)` as it is), an `ETag` and `cache-control:
  no-cache`, so a browser's copy is checked rather than fetched again.
- One that fails at the first start stops the program with exit 1 (`quillo: build /app.css
  failed: no engine`). After a reload ([`--watch`](#options-of-quillo-run), [`--reload`](#options-of-quillo-run)) it is made again, and while
  that fails the last good one is served.
- The path starts with `/`, and holds no `?` and no trailing `/` (`` `build` names the path
  it is served at ``). Elsewhere `build` is an ordinary name.
- Ordinary top-level code still runs before the port opens, as a route may need what it
  sets: only what is declared as a `build` moves off that path. `quillo build` does not
  make it ahead of time.

### A front end built elsewhere (React, Vite)

An app built by another tool (React, Vue or Svelte with Vite, say) is a folder: an
`index.html`, its scripts and styles under names that change with their content, and the
files of the app's `public/` folder at the top. The program serves it beside its own routes:

```quillo
route GET /api/hello = { ok: true }                                    // the program's routes first
route GET /assets/path:path = files("dist/assets", path, { cache: "1y" })   // Vite's hashed files
route GET /favicon.ico = file("dist/favicon.ico")                       // each file of public/
route GET /robots.txt = file("dist/robots.txt")
route GET /path:path = file("dist/index.html")                              // the app's own paths
```

- **A deep link** (`/products/42`, a reload, a link someone shared) gets `index.html` with
  a `200`, and the app's router shows its page; a `HEAD` gets the same, a browser with a
  current copy a `304`, and another method a `405`. The catch-all comes last, as routes are
  tried in the order they are written (see [Routes](#routes)): a route after it is never
  reached, and `quillo check` warns about one.
- **Not `files("dist", path, { not_found: "index.html" })`, and not `quillo serve dist`:**
  both send the page for a deep link, but as a miss, with a `404`, which search engines
  leave out and a browser's tools show as an error.
- **A missing script stays a `404`.** Under `/assets/` a name that is not there (a tab
  still open on the build before a deploy, asking for its old chunk) gets a `404`, not
  the app's page in place of JavaScript.
- **Caching:** the hashed files go out with `cache-control: public, max-age=31536000,
  immutable`, so a browser keeps them; `index.html` and the files at the top go out with
  `no-cache` and an `ETag`, so a deploy is seen at the next load and an unchanged page
  costs a `304`.
- **The files at the top** (Vite copies the app's `public/` there: `favicon.ico`,
  `robots.txt`, `manifest.webmanifest`, icons) each need a route before the catch-all, or
  the catch-all answers them with `index.html`. Many of them are better in a folder of
  their own: `public/static/` in the app, served with `route GET /static/path:path =
  files("dist/static", path)`. With an `app.toml` beside the program, Quillo makes the
  manifest and the icons, and answers `/manifest.webmanifest` and `/apple-touch-icon.png`
  past the catch-all, whose `index.html` is no answer for them (see [Installable
  apps](#installable-apps)).
- **The app calls the program** through routes that answer JSON (`fetch("/api/hello")`),
  or a `server fn` as a page calls one: `POST /_quillo/rpc/<name>` with `content-type:
  application/json` and the arguments as a JSON array, answered `{"ok": value}` or
  `{"err": payload}` (see [Server functions](#server-functions)). A call refused, for a
  wrong type or from another site, gets a `4xx` with `{"error": text}`:

  ```js
  const res = await fetch("/_quillo/rpc/add_note", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(["buy milk"]),
  })
  const { ok, err, error } = await res.json()
  ```

  A `server fn` takes calls from the program's own pages only, so the app is served by
  the program, on its host and port: from another host, another port or another
  subdomain of the same site, the call gets a `403`.
- **While the app is worked on**, Vite's dev server passes the program's paths on to it,
  written with `changeOrigin: false`:

  ```js
  // vite.config.js
  export default {
    server: {
      proxy: {
        "/api": { target: "http://localhost:8080", changeOrigin: false },
        "/_quillo": { target: "http://localhost:8080", changeOrigin: false },
      },
    },
  }
  ```

  Vite's short form (`"/api": "http://localhost:8080"`) sends the program's host in
  place of the browser's: a browser that says `Sec-Fetch-Site: same-origin` still gets
  through, but a client that sends only `Origin` (an older browser, a test script) gets
  a `403` from a `server fn`.
- **Rendered in the browser:** Quillo serves the build as it is and does not run its
  JavaScript on the server (`js()` is null there), so a React app's own server rendering
  (`renderToString`) needs a JavaScript server of its own. The program's components are
  rendered on the server (see [Components](#components)).

## Translations

```quillo
translations("locales")          // locales/en.json, locales/fr.json, locales/pt-BR.json

view Header(user) = <header>
    <a href="/">{t("nav.home")}</a>
    <span>{t("greeting", { name: user.name })}</span>
    <span>{t("cart.items", { count: len(user.cart) })}</span>
</header>
```

```json
{ "nav": { "home": "Accueil" },
  "greeting": "Bonjour, {name} !",
  "cart": { "items": { "one": "{count} article", "other": "{count} articles" } } }
```

- The folder holds one JSON object per locale, `<dir>/<locale>.json`, the locale named
  as `en`, `pt-BR` or `zh-Hant`. A file named with `_` (`fr_FR.json`, as other tools
  write them) is read as `fr-FR`; two files for one locale are an error. A byte-order mark
  at a file's start, as Windows editors save one, is skipped. Under a `quillo.confirmed`
  *(since 0.8.11)* the folder is a `files` entry of the file that calls `translations`, and
  in a file taken for some of its names the call is site-wide (see [What a program
  reaches](#what-a-program-reaches)).
- A request's locale is what `locale_from((request) => ...)` gives (a query parameter,
  a user's setting), else its `locale` cookie, else the best match in `Accept-Language`
  (`fr-CA` is served by `fr`, `pt` by `pt-BR`; `q` weights count, `Q=` too, `*` does not), else
  the default: `translations(dir, { default: "en" })`, or `en` when there is one, or
  else the first locale by name. `locale()` gives it. A choice of language a visitor makes
  is that cookie, set by a route the page's form posts to:

  ```quillo
  translations({ en: { hi: "Hello", lang: "Language" }, fr: { hi: "Bonjour", lang: "Langue" } })

  route GET / = <html lang={locale()}><body>
      <h1>{t("hi")}</h1>
      <form method="post" action="/lang">
          <select name="to">
              <option value="en" selected={locale() == "en"}>English</option>
              <option value="fr" selected={locale() == "fr"}>Français</option>
          </select>
          <button>{t("lang")}</button>
      </form>
  </body></html>

  route POST /lang { form: { to: str } } {
      if !contains(["en", "fr"], to) { reply 400 "No such language" }
      set_cookie("locale", to, { max_age: "1y" })     // read before Accept-Language
      redirect("/")
  }
  ```

  A browser that asks for `fr-CA` sees `Bonjour` at once; one that asks for nothing sees
  `Hello` until Français is chosen, and `Bonjour` from then on, with `<html lang="fr">`.
- The best match goes by script before language, with CLDR's likely scripts: `zh-TW`,
  `zh-HK`, `zh-MO` and `zh-Hant-*` get `zh-Hant`, and `zh-CN`, `zh-SG` and plain `zh`
  get `zh-Hans`; `sr-Latn-RS` gets `sr-Latn`, and `sr` gets `sr-Cyrl`. A locale in
  another script than the one asked is not taken over one that matches. A region takes
  CLDR's parent where there is one: `pt-AO` gets `pt-PT`, a Latin American `es-MX` gets
  `es-419`, and English outside the US gets `en-GB`.
- Nested keys are written with dots. A key missing in a locale comes from the default
  locale; a key missing there shows as itself.
- `{name}` is replaced by that value. An entry of plural forms (`zero one two few many
  other`) picks the form for `count` by the language's rules, CLDR 47's, which are built
  in, the same on the server and in the browser, for about 110 languages: English and the
  languages that count as it, French, Brazilian Portuguese and Hindi (where 0 is
  singular), European Portuguese (`pt-PT`, where only 1 is), Russian, Ukrainian and
  Belarusian, Serbian, Croatian and Bosnian, Polish, Czech and Slovak, Romanian, Lithuanian,
  Latvian, Slovenian, Icelandic, Macedonian, Danish, Sinhala, Filipino and Tagalog (`one`
  but for a last digit of 4, 6 or 9), Irish, Scottish Gaelic, Welsh, Maltese, Arabic,
  Hebrew, Lower and Upper Sorbian, Sami, and `other` alone for Japanese, Chinese, Korean,
  Thai, Vietnamese, Indonesian, Malay and their kin; old codes (`iw`, `jw`, `tl`) too.
  French, Spanish, Italian, Catalan and Portuguese take `many` for exact millions
  (`1000000`). A `zero` form, where one is written, is used for a 0 shown with no point
  (`0`, not `0.0`) in every language.
- `count` may be a number, or numeric text (`"1"`, as a query or a form gives it). The form
  is CLDR's for the number as `{count}` shows it, read from its digits (CLDR's operands:
  the whole part, and the fraction's digits with and without their trailing zeros), so a
  fraction is not one rule for all: `1.5` and `0.5` are `one` in French, `"1.0"` is `one`
  in Spanish and `other` in English ("1.0 items"), `2.0` is `two` in Arabic, and
  Slovenian's fractions are `few`. A decimal keeps its digits (`1.0m` is "1.0 items"). A
  whole float shows as a route writes it, `1.0`, so it takes `other` in English there,
  and as a component writes it, `1`, so it takes `one` there, on both sides alike (a
  float past 2^53 by the digits it shows too). `"1e3"` is 1000; `"0x1"`, `"Infinity"`
  and a full-width digit are not numbers, on either side, and take `other`. A
  `` css`...` `` value given as `count` is read as its text, on both sides.
- As it loads, a form the language never picks is warned of: ``translations (en): `a` has
  a `few` form, which en never picks (it has one, other)``.
- Translations are text, escaped in pages like any other; `raw(t(...))` for markup you
  wrote in them. In that form the values put in (`{name}`) are still escaped, on the
  server and in the browser: `raw(t("welcome", { name: user.name }))` keeps the
  translation's `<b>` and shows the name as text. (Only that form: `raw` of a variable
  holding `t(...)`'s text makes all of it HTML.) A key no locale has shows as itself, and in
  that form as text, escaped, so `` raw(t(`flash.${msg}`)) `` with a `msg` from the request
  shows a visitor's `<script>` as text *(since 0.8.9: it was put into the page as HTML)*.
  An attribute of the translation's markup that takes a URL (`href`, `src`, `action` and
  the like) and holds a value, `"Visit <a href=\"{url}\">{name}</a>"`, is
  `about:blank#blocked` where what is written there makes a `javascript:` or `vbscript:`
  URL once the values are put in, as in markup; the same value as text (`<i>{title}</i>`,
  "JavaScript: The Good Parts") shows as written. An attribute written without quotes that
  holds a value (`<a href={url}>`) is quoted, so the value cannot end it *(since 0.8.9:
  `raw(t("site", { url }))` took a visitor's `javascript:` link as it was)*. The browser
  does the same. A translation text that holds a value (`{name}`) may hold plain HTML only:
  no comment, `<!...>`, `<?...>`, `</` without a tag name, or `<script>`, `<style>`, `<xmp>`,
  `<iframe>`, `<noembed>`, `<noframes>`, `<noscript>`, `<title>`, `<textarea>`,
  `<plaintext>`, `<template>`, `<svg>` or `<math>`; `translations` refuses such a text at
  start (``translation `k` (de): a text with a value may hold plain HTML only, not `<svg>`:
  put that markup in the component around `t(...)` ``), and a text without a value is as
  before. In what is left, a value is put where the browser would read it: after a `<` that
  starts no tag (`Must be <{max}`) the `<` is written `&lt;`, after a `&` the `&` is written
  `&amp;`, so a value makes no tag and no character reference; a value in a tag's or an
  attribute's name is written as character references, its attribute's value empty; a
  character reference is read whatever its leading zeros (`&#000000058;` is a colon). As in
  templates, an SVG animation's `to`, `from`, `by` and `values` are checked, and an `on...`
  attribute or `srcdoc` that holds a value is written empty (`onclick=""`), on the server and
  in the page alike *(since 0.8.9)*.
- `with_locale("de", () => ...)` runs code in another locale (an email in the
  recipient's language).
- `translations({ en: {...}, fr: {...} })` takes the text directly instead of a folder.
- Components call `t` and `locale` too. A page with components loads its locale's text
  from `/_quillo/t/<hash>.js`, which the browser keeps, rather than carrying it in each
  page. It holds only the keys the components' code can ask for: each `t("literal")`,
  every key that starts with a template's literal start (`` t(`sec.${x}`) `` sends
  `sec.*`), and the `quillo.*` keys. A key worked out any other way (`t(k)`) sends all
  of them. A key in `raw(t(...))` counts as one in `t(...)` *(since 0.8.9: it was left out,
  and the page showed the key itself once its components took over)*. Cached views are kept
  once per locale.
- `ask()`'s buttons follow the page's locale: the program's own `quillo.ok` and
  `quillo.cancel` translations when it has them, else Quillo's own for about thirty
  languages (Spanish Aceptar and Cancelar, French, German, Japanese, Chinese, Arabic,
  ...), else English.

## Mounting programs

`mount` serves another `.qwe` program under a path prefix:

```quillo
mount /notes = "notes.qwe"
mount /shop = "shop/app.qwe"
route GET / = <a href="/notes">Notes</a>
```

The mounted program runs unchanged, with its own globals and its own database, and
sees paths without the prefix (`url().path` is `/products`, not `/shop/products`).
Its root-relative links and form actions (`href`, `src`, `action`), its redirects, its
browser bundle, its `server fn` calls, live data and page changes are all moved under the
prefix. Its cookies are set for the prefix (`Path=/shop`), its session cookie is its own,
`__Host-shop.quillo_session` at `Path=/` (`quillo_session` at `Path=/shop` over plain HTTP
and under `--base`; see [Cookies and sessions](#cookies-and-sessions)), and is signed for
that mount, so the two programs' sessions never pass for each other, in their channels'
handlers too *(since 0.8.9: `quillo_session` at `Path=/shop` whatever the scheme, and the
other program's handlers took a page's session)*. The mounting program's `site_headers` reach its
answers below its own rules (see [What a route returns](#what-a-route-returns)) *(since 0.8.9)*.
Its file paths count from its own folder; the services it declares are
shared with the program that mounts it. `/_quillo/health` and `/_quillo/metrics` are
the process's, at the root only. `mount`, like `service`, is written at the top level.
Changes to mounted files are picked up by [`--watch`](#options-of-quillo-run) (`quillo run main.qwe --watch`). See
[index.qwe](https://github.com/quillolang/examples/blob/main/index.qwe), which mounts every example.

## Services

A part of an app can run in the same process or as a server of its own, without its
code changing. `service` names a program whose `server fn`s the others call:

```quillo
// billing.qwe: the service
db.open("billing.db")
db.exec("create table if not exists invoices (id integer primary key, name text not null, cents int not null)")

server fn invoice(name: str, cents: int) -> map =
    db.one("insert into invoices (name, cents) values (?, ?) returning id", name, cents)

// shop.qwe
service billing = "billing.qwe"

route GET / =
    <form method="post" action="/buy">            // /shop/buy once served under /shop
        <input name="name" placeholder="Your name" required/>
        <button>Buy, 12.00</button>
    </form>

route POST /buy with http {
    let inv = billing.invoice(request.form.name, 1200)?    // billing's `server fn invoice`
    <p>Invoice #{inv.id}</p>
}

// app.qwe: the app, made of both
service /shop = "shop.qwe"          // named after the file; its routes under /shop
service /billing = "billing.qwe"
```

`quillo run app.qwe` serves the form at `/shop/`; sent, it shows `Invoice #1`, the row
billing wrote in its own database. The shop's own paths are written as the shop sees
them: `action="/buy"` reaches the page as `/shop/buy`, as the shop's links and redirects
do (`action="/shop/buy"` would become `/shop/shop/buy`). `quillo run app.qwe --split`
answers the same, with billing in a process of its own.

- A service's file is found as a `use`d file is: from the main file's folder (beside the
  real file when the main file is a link), and its own `use` paths with the same rules,
  a path without an extension being the `.qwe`, `.qwer` or `.rs` there. A Rust file a
  service's file uses is the service's: the service builds it, and the app passes over
  it when it reads the service's functions.
- **In one process** (the default) a service is loaded once and shared by every program
  in the process that names it: one copy of its variables and its database. A call
  goes straight to it.
- **Split**, a service runs elsewhere: the app started with the option
  [`--service-url`](#options-of-quillo-run), `quillo run app.qwe --service-url billing=http://10.0.0.5:8081` (or
  `QUILLO_SERVICE_BILLING`) sends its calls there, `POST /_quillo/service/invoice`,
  signed with HMAC-SHA256 under `QUILLO_SERVICE_SECRET` (the same on every service), or
  proven another way (see [Authentication between
  services](#authentication-between-services)). The signature covers the time (a call
  more than five minutes old is refused), the service it is for, the function, the
  tenant, the arguments, the call's id, the caller's name, its deadline and its
  contract, and the answer comes back signed with the same key. A
  service takes only calls for itself: its name is the program's file name
  (`billing.qwe` is `billing`), or [`--service-name billing`](#options-of-quillo-run) when the file is named
  otherwise. It remembers each call's id for longer than a signature lasts, so a call
  sent again, by a retry or by someone who saw it on the network, is answered as it
  was and not run again. A service with a database keeps that memory there too
  (`_quillo_calls`), so copies sharing it answer a call one of them answered, or say it
  is still running, whichever copy a balancer sends it to. Use HTTPS (or a private
  network) between services so calls cannot be seen. The tenant goes with the call. Only `server fn`s are offered. Its routes, under its prefix, are passed on to it,
  but not Quillo's own addresses there (`/billing/_quillo/rpc/...`, `.../service/...`,
  `.../job/...`). What the app passes on of a visitor's request leaves out the app's own
  session cookies (`__Host-quillo_session`, a mounted program's `__Host-<mount>.quillo_session`),
  which the service never reads; its own `quillo_session` and every other cookie go as
  before *(since 0.8.9: the app's session cookie went to whatever address `--service-url`
  names)*. The service's answer is asked for as it is (`Accept-Encoding: identity`) and the
  app compresses what it sends, as for its own; one over 1 MiB (or over `--max-memory`,
  where that is less), or with no length (a
  `stream`), goes through to the visitor as it comes, held to 5 s to connect and 60 s
  between its bytes, a large text gzipped on the way; a shorter one is read whole, within
  256 MiB or [`--max-memory`](#concurrency-and-reloading), and past it the visitor gets
  502; each header once, and the connection's own left out *(since 0.8.9: every answer was
  read whole into the app first, up to 256 MB a request, so a service's `stream` came all at
  once at its end)*. A visitor's header that is not ASCII (a cookie a page's script set to
  `ünï`, `X-Note: café`) reaches the service as sent, the other cookies staying in the
  `Cookie` line; a service run apart (`--service-url`) that shares `QUILLO_SERVICE_SECRET`
  reads them back too, from the app's signed `x-quillo-headers`. A visitor's own
  `X-Forwarded-For`, `X-Forwarded-Host`, `X-Forwarded-Prefix` and `Accept-Encoding` are not
  passed on: the service sees the app's. A service idle for minutes answers its next request
  as any other *(since 0.8.9: the first request after about two minutes idle was a 502)*.
  When the service does not answer, the visitor's 502 says only what failed
  (`this part of the site is not answering (Connection Failed: Connection refused)`), never
  a header or what the service sent *(since 0.8.9: such a header gave a 502 that repeated
  it, the service's HttpOnly session cookie with it)*. Run alone, a service is a program served as one:
  `quillo run billing.qwe --base /billing --as-service` ([`--base`](#options-of-quillo-run): the path it is
  served under, which its links and redirects carry; [`--as-service`](#options-of-quillo-run): see below).
- `quillo run app.qwe --split` runs each service the app declares (and those they
  declare) as a process of its own, on 127.0.0.1 at a port of its own (a free one; the
  same again when it is restarted), its log lines marked with its name, all signed with
  one secret (32 random bytes from the system, unless `QUILLO_SERVICE_SECRET` is set,
  so a copy started by hand elsewhere cannot join a split app unless the secret is
  set); they stop with it, after it: once the app has answered its requests in progress,
  which may still call them, each is told to stop (the pipe the app holds on its input
  closes) and finishes what it is doing as a first SIGTERM has it (a call, a call made
  later, a job), under the app's [`--drain`](#options-of-quillo-run), and the app waits for
  it. They run in a process group of their own, so a Ctrl-C in the terminal reaches the app
  alone; a service signalled itself while its app runs (systemd stops a unit by signalling
  each of its processes) says `stopping when the app stops` and serves the app until then.
  A second Ctrl-C ends them with the app, at once. When the app's process ends any other
  way (killed with SIGKILL, a crash), each stops as a first SIGTERM stops it, as the pipe
  on its input closes, so none is left serving with its port taken. A service started on its own, by hand or by systemd, serves on. Before any service starts, the app
  checks the whole tree once, its own files and every service's, and says each warning
  once; an error anywhere stops it there, before anything waits. Each is then started as
  `quillo run <file> --port P --as-service --service-name NAME`, with `--base`, [`--watch`](#options-of-quillo-run),
  [`--no-check`](#options-of-quillo-run), [`--no-build`](#options-of-quillo-run), [`--describe`](#options-of-quillo-run) and the [`--policy`](#options-of-quillo-run) files passed down, and
  [`--log`](#options-of-quillo-run), [`--workers`](#options-of-quillo-run), [`--max-body`](#options-of-quillo-run), [`--metrics`](#options-of-quillo-run), [`--no-jobs`](#options-of-quillo-run), [`--env-file`](#options-of-quillo-run) and
  `--service-url` not; it skips its own first check, which the app has made (a reload
  under `--watch` checks again). A service that is not up within 20 s stops the app with
  exit 1, and one whose process ends while starting is said at once: `service billing
  stopped at start (exit status: 1; see its lines above)`. Under `--watch` the app
  watches its services' files too, as in one process: a function added to `billing.qwe`
  reloads billing's process and the app, and the app calls it at once. A service whose process ends while the app runs is
  started again, the same way, after a second (twice as long each time it ends again
  soon, at most 30 s), with a line in the log. [`--scale risk=3`](#options-of-quillo-run) runs `risk` as three
  copies (up to 64), called in turn; they share its database, so give it one that
  several processes can open (SQLite on one machine, PostgreSQL across machines). Copies
  share only that: each has its own global variables, as [`--instances`](#options-of-quillo-run) do. A service's
  channels work apart too: pages connect to the app's process, which asks the services
  which channels their `channel.on` took, hands what pages send on one to its service
  (in order, a batch at a time, with the page's session), and passes on what the
  service broadcasts, sends or asks of `channel.peers` to its pages; all of it signed
  with `QUILLO_SERVICE_SECRET`, and none of it logged. Each crossing is a call on this
  machine (well under a millisecond): a game service ticking 20 times a second reaches
  its players 20 times a second. With `--scale`, channels go to the service's first copy
  only, so one copy holds a game's world.
- Either way, what crosses is data, as JSON: arguments and results are copied (a
  function arrives as `null`; a decimal stays a decimal, its scale and all), so a
  program behaves the same whichever way it runs. Optional arguments left out are not sent, so the service's own defaults apply. A
  call that cannot be made (the service not answering) is an error value: `?` passes
  it on, `??` replaces it.
- **Live data across services.** A page's `live` loader that gets its data from a service
  follows only what it reads itself: the service's tables and variables are the
  service's, and their changes wake no page of the caller. So such a loader `watch`es a
  topic, and the code that changes the data publishes it: the service itself
  (`publish("account:7")` in its `server fn`), or the caller after the call. A topic a
  service publishes while answering a call reaches the caller's pages in one process and
  split alike: it comes back with the answer, and the caller announces it to its own
  pages, through every service in between. What a service publishes on its own, not
  while answering a call (a call made later being delivered, a scheduled job, a channel
  handler), reaches the service's own pages: split apart, the app's pages see that
  change when they next load the data. `quillo check` warns about a loader that calls
  a service and watches nothing.

  ```quillo
  // accounts.qwe, the service
  server fn deposit(id: int, cents: int) {
      db.exec("update accounts set cents = cents + ? where id = ?", cents, id)
      publish(`account:${id}`)
  }

  // the app
  server fn load_balance(id: int) {
      watch(`account:${id}`)
      accounts.balance(id)
  }
  ```
- `quillo check` checks each call against the service's `server fn`s (their names,
  arguments and types; it may fail, so the result may be an error), the browser cannot
  call a service, and a call needs the `http` effect. Services may use one another. A
  service's name is a name of the program that declares it, so `service notify = ...`
  (or a file `notify.qwe`) hides the builtin `notify` there, with a warning; inside the
  service, a `server fn count` hides `count` the same way.
- **The service's file**, beside the app, is how the app knows what `billing.add` takes.
  As the app loads, it reads only the file's `server fn` headers (and those of the files
  it `use`s), so a mistake in one of its routes or bodies does not stop an app run with
  `--no-check` (`quillo check`, and [`--split`](#options-of-quillo-run), still check the file whole, once
  however many of the app's programs declare it *(since 0.8.12; its warnings were said twice)*;
  a call takes and gives the service's own types, even where the app has a type of the same
  name). A service
  that runs elsewhere need not be here at all: with no file and an address
  (`--service-url` or `QUILLO_SERVICE_BILLING`), the app asks the running service for its
  functions as it starts, as a call like any other (signed, each address in turn), and
  takes each one's header and contract from the answer. Only the functions this caller
  may call are given (a `for [...]` keeps the rest). A service that cannot be reached
  then stops the app: `billing.qwe is not here, and service billing did not give its
  functions: ...`. `quillo check` warns instead of failing: `service billing: billing.qwe
  is not here, so its calls are not checked; it must run elsewhere (QUILLO_SERVICE_BILLING
  or --service-url)`, and a call to it still needs the `http` effect.

  ```sh
  # on 10.0.0.5, with billing.qwe
  quillo run billing.qwe --port 8081 --as-service
  # elsewhere, with main.qwe and no billing.qwe
  quillo run main.qwe --service-url billing=http://10.0.0.5:8081
  ```
- Each service's transactions are its own: there is no transaction across services, and
  `db.atomic` spans databases of one program, not calls. A chain of calls commits step
  by step, so give each step a reference the caller makes up and keep what was done,
  so that a request sent again goes on from where it stopped rather than doing it
  twice. To undo the steps before one that fails, see [Sagas](#sagas).
- A service's `server fn`s are for other services: pages cannot call them. A service
  does not answer `/_quillo/rpc/...` (in one process, under its prefix; split, `--split`
  starts it with `--as-service`), only signed calls at `/_quillo/service/...`, whose
  arguments are checked against the parameter types all the way in, as pages' calls are.
- A program with `server fn`s and no routes is served too: a service may be only that.

When a service runs elsewhere, its calls are made to hold up:

- **Several addresses.** `--service-url billing=http://10.0.0.5:8081,http://10.0.0.6:8081`
  (or the same in `QUILLO_SERVICE_BILLING`): the same service on several servers, called
  in turn.
- **Copies that join** the app while it runs: see [Copies that join](#copies-that-join).
- **Ready.** `GET /_quillo/ready` answers 200 when what the program needs is there, 503
  when not, with each part as JSON: its database (`select 1`), each service it declares
  (one in its process asked in turn, down its own services; one elsewhere asked at each
  address, the answer kept two seconds), and checks of its own,
  `ready("ledger", () => len(accounts.problems() ?? ["down"]) == 0)`. Through the app,
  `/billing/_quillo/ready` asks a service served under `/billing`. `/_quillo/health` stays
  the process's own: up or not.
- **Contracts.** Each call to a service elsewhere carries its function's contract as the
  caller's copy of the service declares it (`assess(n: int, size?: int) -> map`); a
  service deployed apart whose own differs refuses the call and says both:
  ``service risk: 409 `assess` here is `assess(n: int, size: int) -> int`; the caller's
  copy of this service says `assess(n: int) -> int` ``.
- **Described** as OpenAPI, for a gateway: see [The program's API
  (OpenAPI)](#the-programs-api-openapi).
- **Tried again.** A call that got no connection, or a server answering 503, is tried at
  the next address, a little later each time (100 ms, doubling, with some jitter). A 502
  or 504, which a proxy gives after the copy behind it may have run the call, sends it to
  the next address only when the function is safe to run twice, as one that uses
  [`idempotent`](#idempotent-requests) (in it, or in a function it calls, as the caller's
  copy of the service's file says) is; any other call gives the error *(since 0.7: every
  call was tried again, and ran on both copies)*. A call sent but not answered in time is tried again at the same address, with
  the same call id: the service remembers the calls it answered (for eleven minutes, up
  to 100,000 of them in memory, and in `_quillo_calls` when it has a database) and gives
  the same answer, so while the service stays up the function runs once however often
  the call is sent. A call still running there is waited for (the service says `503 this
  call is still running`, and the caller asks again). Only an answer of 200 is
  remembered, so a service that refused a call may take it after the next deploy.
- **Across a crash, at least once.** A service stopped in the middle of a function cannot
  say how far it got. The call is refused as still running for eleven minutes, as long as
  a signature lasts, and then runs again, though its first run may have committed. So a
  function that must not do its work twice keeps its own record: a reference the caller
  makes up as a key, or [`idempotent`](#idempotent-requests), which commits a record with
  the work.
- **Left alone when failing.** An address that fails several calls in a row is not
  called for a while (its circuit is open), then tried with one call; the others take its
  calls meanwhile. Each time it fails again it is left alone twice as long, up to
  sixteen times the cooldown. When every address is left alone, a call fails at once:
  an error value saying so.
- **Set where it is declared**, after the file: how long a try may take, how often a
  call is tried again, after how many failures in a row an address is left alone, and
  for how long (twice as long each time after):

  ```quillo
  service billing = "billing.qwe" { timeout: "2s", retries: 2, failures: 5, cooldown: "5s" }
  ```

  Those are the defaults, except `timeout` (10 s). Durations are `"500ms"`, `"2s"`,
  `"1m"` (`ms`, `s` and `m` only), or a number of milliseconds; `timeout` is more than
  0, `retries` 0 to 10, `failures` 1 or more. A duration past a century counts as a
  century; one no duration can hold (past about 1.8e19 s, infinite, NaN or negative) is
  refused as the program loads (`` service work: `timeout` is a duration ``), as `"1.5h"`
  is. A try that runs out says so: `service
  billing: took more than 2 s (its timeout)`. They apply when a service runs elsewhere
  (`--split`, or at an address); in one process a call is a function's, which runs to
  its end.
- **A chain gives up together.** Each call carries the time its caller still waits for
  it, and the calls the service makes in turn wait no longer than that (their own
  `timeout` when it is shorter). So when the first link gives up, the ones below stop
  waiting too instead of finishing work nobody waits for; a call with no time left is
  not made. What a service is already doing runs to its end.
- **One id for a request, everywhere.** Each request has an id: the `x-request-id` it came
  with (a proxy's, a load balancer's), or one made for it. Its answer carries it, the
  JSON log shows it (`"rid"`), the code sees it (`request.id`), and every call to a
  service passes it on, so a request is followed across services. With `--log json`,
  each call to a service is a line of its own: the service, the function, the address,
  the status, how long it took, the tries and the id (a chain that failed altogether
  logs status 0). In a function a service answers with, `request.call` is the call's own
  id, the same for each try of it, and for a call made later the id `.later` gave.
- **On the wire**, for a balancer's rules, a log, or a service written in another
  language: a call is `POST <service>/_quillo/service/<fn>` with the arguments as a
  JSON array, and the headers `x-quillo-service: v=3,kid=<key's name>,t=<unix
  seconds>,sig=<hex>` (`kid` only for a key of the caller's own), `x-quillo-to` (the
  service's name), `x-quillo-call` (the call's id, up to 64 letters and digits),
  `x-quillo-caller`, `x-quillo-deadline` (milliseconds the caller still waits),
  `x-quillo-contract`, `x-quillo-tenant` and `x-request-id`, and `authorization` for a
  token and `x-quillo-forward-<name>` for each header `forward` passes on. The signature
  is HMAC-SHA256 under the key (`QUILLO_SERVICE_SECRET`'s first, or the caller's own) of
  `quillo-service-3`, the time, the service, the function, the tenant, the call id, the
  `kid`, the caller, the deadline and the contract, each on a line, then the body; the
  time must be within five minutes. Version 2 (`t=...,sig=...` over `quillo-service-2`,
  the time, the service, the function, the tenant and the call id) is still taken, with
  the caller's name then not known. The answer is `{"ok": value}` or `{"err": payload}`
  (with `"published": [...]`, the topics to announce), signed with the call's key in
  `x-quillo-answer: sig=<hex>`, HMAC-SHA256 of `quillo-answer-3`, the call id and the
  status, each on a line, then the body. A 200 without it is refused, under the shared
  secret as with a key of the caller's own *(since 0.7: under the secret it was taken)*:
  what answered at the service's address may not be the service. Under `bearer`, OAuth and
  mTLS nothing signs the answer, which is the service's as far as TLS says it is. It is 401 for a call that proves no caller (a
  bad or old signature, another service's, a key or token not taken), 403 for a caller
  `for` or `check` refuses, 404 for no such function, 409 for a contract that differs,
  503 while the call still runs. A server in another language that answers so,
  remembers call ids, and answers `GET /_quillo/ready`, is a service; its caller keeps a
  `.qwe` file with the `server fn` signatures for `quillo check` and the contract, or the
  service answers the call `_contracts` (`POST <service>/_quillo/service/_contracts`,
  signed as any call, no arguments) with `{"ok": [{"header": "server fn add(a: int, b:
  int) -> int = null", "contract": "add(a: int, b: int) -> int"}, ...]}`, as a Quillo
  service does for an app without its file. The routes under a service's prefix are passed on as they come, but not
  Quillo's own addresses there. A copy [joins](#copies-that-join) at `POST
  <app>/_quillo/join`, with `{ "service": "billing", "port": 8081, "leave": false }`
  (and `"url"` under [`--join-as`](#options-of-quillo-run)), signed as a call is to the service `_join` and the
  function `billing` (with its `QUILLO_SERVICE_KEY` as `kid=billing`, or under
  `QUILLO_SERVICE_SECRET`; a nonce in `x-quillo-call`, taken once). The answer is 200 `{
  service, at }`, the address the copy is recorded at, or 400 (no port, an address not
  known, a `url` that does not lead to where the copy joined from), 401 (a bad or old
  signature, no nonce, the shared secret where the app has the service's key, another
  service's key), 403 (the app has neither `QUILLO_SERVICE_SECRET` nor keys, or
  [`--no-join`](#options-of-quillo-run) and [`--allow-join`](#options-of-quillo-run) refuse it), 404 (no such service), 405 (not a POST),
  409 (a nonce sent before) or 413 (a body over 4 KB, refused before it is read *(since
  0.8.9: it was read whole first)*). Only copies call it, so a proxy in front of the app need not
  pass it from outside.
- **Made later.** `billing.later.invoice(name, 1200)` does not wait: the call is kept, its
  id is the result, and it is made in the background, tried every second, then a little
  later each time (up to five minutes), until it gets through. Since the service
  remembers call ids, it runs once while it stays up. Checked as the call itself is
  (`quillo check`).
  - **It goes with the transaction.** The call is kept in the database the work is in,
    the program's or the tenant's (`_quillo_later`: see [Quillo's own
    tables](#standard-library-quillos-own-tables)), so inside `db.transaction` it commits or rolls back
    with the work, on every database. It outlives a restart, and servers sharing that
    database make each once; a program with no database keeps its calls in
    `quillo-system.db` next to it.
  - **What finishes it.** A value, or an error value the function gave, finishes a call;
    its answer is kept for a day. Any other answer does not: a 401, 404 or 409 from a
    deploy gone wrong, or a 500, is tried again for about a day, and a service that does
    not answer at all is waited for however long it takes. A 400, arguments the service
    refuses, cannot work and is given up on at once. A call given up on stays in
    `_quillo_later` with `tries` -1 and why in `error`, is counted by `--metrics`, and goes
    again with `update _quillo_later set at = 0, tries = 0 where tries < 0`.
  - **Asking after one.** `later.status(id)` *(since 0.7)* gives `{ state: "waiting", tries, error }`,
    `{ state: "done", result }`, `{ state: "failed", error }`, or `null` if nothing is
    known of it: a call done over a day ago, kept in memory and done, or made in a
    transaction not committed yet. `result` is what the function gave, an error value
    if it said no. `error` is an error value, as it can name addresses, so a visitor
    is not shown it.
  - **Who delivers them.** The thread that also finishes `db.atomic`'s work, for each
    program in the process: the app and the services it runs, however the program runs.
    `--no-jobs` does not stop it. It takes 50 calls a go from each database, each second,
    and the next go at once after a full one. A call that has to wait does not hold up
    the next, so order is not kept.

See [services](https://github.com/quillolang/examples/tree/main/services): a shop that bills through a billing service.

### Authentication between services

A call signed with `QUILLO_SERVICE_SECRET` proves one thing: the caller holds the secret.
Every service holding it can sign as any other, call any function of any service, and name
any tenant, so the most exposed service in a system holds the key to all the others. A
caller can prove more than that, and a service can say whom it takes calls from *(since 0.7)*.

The caller says how it proves who it is, where it declares the service:

```quillo
service billing = "billing.qwe" { auth: { key: env("SHOP_KEY"), as: "shop" } }
```

| `auth` | The call |
|---|---|
| `"quillo"` (the default) | signed with the shared secret |
| `{ key, as }` | signed with a key of the caller's own, which the service knows it by: `as` is the name (the program's service name unless given). A key of `notify`'s cannot sign as `shop` |
| `{ bearer: f }` | `Authorization: Bearer <token>`, the token from `f` (a function, Quillo's or a Rust file's) at each call, or text |
| `{ oauth: { token_url, client_id, client_secret, scope, audience, method } }` | a token fetched by OAuth 2.0's client credentials grant (`method`: `"post"`, the client's secret in the form, or `"basic"`, in `Authorization`), kept until 30 s before it expires, and fetched again once when the service answers 401 |
| `{ mtls: { cert, key, ca } }` | a client certificate on the connection (PEM files; `ca` a file or `"system"`), alone or beside one of the others |

A call that proves itself with a token (`bearer`, `oauth`) is not also signed with the shared
secret, so the service checks the token, not the secret.

```quillo
service billing = "billing.qwe" { auth: { oauth: {
    token_url: env("IDP_TOKEN_URL"), client_id: "shop", client_secret: env("SHOP_CLIENT_SECRET"),
    scope: "billing", audience: "billing",
} }, forward: ["authorization"] }
```

`forward: ["authorization"]` passes the visitor's own headers of the request the call is
made in along with it; the service reads them in `request.forwarded`. A call signed with a key
or the secret signs them too, so they cannot be changed on the way; they are still what the
visitor sent. `quillo check` warns of a `key` or `client_secret`
written in the source, where every copy of the program has it (``service billing: its
`key` is written in the source, ... read it with env("...")``), and of a misspelt option
(`auht`: did you mean `auth`?). A wrong value stops the program as it loads, saying what
is wrong (`` service billing: `oauth` needs `client_id` ``).

The service says what it takes, once, at its top level:

```quillo
// billing.qwe
accept_calls {
    keys: { shop: [env("SHOP_KEY"), env("SHOP_KEY_OLD")], orders: env("ORDERS_KEY") },
    jwt: { issuer: env("IDP"), audience: "billing", jwks: env("IDP") + "/.well-known/jwks.json" },
    client_cert: { header: "x-forwarded-client-cert" },
    check: (caller) => caller.name != "mallory",
}

server fn refund(account: int, cents: int) for ["shop"] {
    // request.caller: { name: "shop", by: "key" }
    { refunded: cents }
}
```

- `keys`: a key for each caller, by name; a list takes any of its keys, while one is
  changed. A caller named here proves itself with its key: a call signed with the shared
  secret that says it is `shop` is refused (401 ``this service takes calls from `shop` signed
  with its key, not the shared secret``, unless a token or certificate on it names it), as a
  joining copy must use its key *(since 0.8.7: any service with the secret could be that
  caller)*.
- `shared: false`: calls signed with the shared secret are refused (`this service takes
  no calls signed with the shared secret`). Without it they are taken, and where
  `accept_calls` names callers another way (`keys`, `client_cert` or `jwt`), such a call is
  one of the system's services and no more: `request.caller` is `{ name: "", by: "quillo" }`,
  `for` refuses it (``a call signed with the shared secret names no caller here, as
  `accept_calls` takes keys, certificates or tokens: `refund` is for shop``), and
  `_contracts` lists only what has no `for`; a token or a certificate on the same call still
  names it *(since 0.8.7: such a call was the caller it signed as)*. With the shared secret alone, the name the caller signed is taken.
- `jwt: { issuer, audience, jwks, secret, algs }`: a bearer token, an OAuth 2.0 access token,
  checked against the identity provider's keys at `jwks` (a URL, kept for ten minutes,
  fetched again at most once a minute for a key it does not have: RS256, ES256, EdDSA,
  and ML-DSA-44, ML-DSA-65 and ML-DSA-87 *(since 0.8.30)*, the post-quantum signatures of
  RFC 9964) or against `secret` (HS256). `algs: ["EdDSA"]` *(since 0.8.30)* names the
  algorithms taken, so a token under an old key type still in the provider's keys is
  refused (`a token signed with ES256, which is not taken here (EdDSA)`); without it, each
  that `jwks` or `secret` can check is taken, as before. One fetch at a time, for three seconds at most; one that
  fails is not tried again for a minute, the keys fetched before are used meanwhile, and
  the URL and what went wrong go to the log, while the caller is told only `the identity
  provider's keys could not be fetched` *(since 0.7)*. `audience` is required, so a token meant for another
  service is not taken here; `exp` is required too, and `nbf`, `iss` and `aud` are
  checked, with a minute's leeway. A token that fails is a 401 that says why (`the
  bearer token: the token is not for billing (aud)`, `... has expired`, `... has no exp:
  it would be good for ever`, `an unsigned token`). The token must be the caller's own,
  from the client credentials grant: the client is named by `client_id`, `azp`, `cid`
  (Okta's) or `appid` (Entra ID v1's), else by `sub`, and a token whose `sub` is someone
  else (a user who signed in through that client) is refused (`the token is one a user
  signed in for (sub "ana@example.com"), not client "0oa1shop"'s own ...`), so a page that
  forwards its visitor's token does not call as the client *(since 0.8.9: Okta's and Entra
  ID v1's user tokens, which name the client in `cid` and `appid`, were taken as the
  client's own, named by the user's login)*.
- `client_cert: { header }`: the identity in the header a proxy that ended mutual TLS
  sets, as Envoy's `x-forwarded-client-cert` (`Subject="CN=shop,O=Acme";URI=spiffe://...`):
  the SPIFFE id whole, as Istio's policies name principals
  (`for ["spiffe://cluster.local/ns/shop/sa/shop"]`) *(since 0.8.7: its last part, so a
  workload called `shop` in any namespace was `shop`)*, else the subject's CN
  (`for ["shop"]`). Behind a proxy ending mutual TLS, the header is believed only from an
  address the option [`--trust-proxy`](#options-of-quillo-run) names
  (`quillo run billing.qwe --as-service --trust-proxy 10.0.0.2`); from anyone else it is
  a 401. More precisely:
  - Which form the header is in is the program's to say, never read from the header. By
    default it is Envoy's `x-forwarded-client-cert`, one proxy's element, set in place of any
    the client sent (Envoy's `forward_client_cert_details: SANITIZE_SET`, as a sidecar does):
    a header with several elements, or several lines of it, is a 401 *(since 0.8.7: an element
    the client wrote could name the caller)*. `client_cert: { header, chain: true }` *(since 0.8.7)*
    takes the last of several, for `APPEND_FORWARD`; use it only where the CA issues no URI
    or DNS name with a comma in it (a SPIFFE id cannot have one), as Envoy writes those bare
    and such a name would read as one more element, the last, written by the certificate's
    holder.
  - An element is read as Envoy writes it: elements by `,`, pairs by `;`, its keys only
    (`By`, `Hash`, `Cert`, `Chain`, `Subject`, `URI`, `DNS`) in that order, `Subject`, `Cert`
    and `Chain` in quotes with backslash escapes and the others bare, with no space around
    `;`, `,` or `=` and no empty part or element. Anything else (an unclosed quote, a
    backslash outside quotes, another key, a space) is a 401 that says what.
  - `client_cert: { header, subject: true }` *(since 0.8.7)* says the header is the certificate's subject
    alone, one line, as RFC 2253 writes it (nginx: `proxy_set_header X-Client-DN
    $ssl_client_s_dn;`); it does not go with `chain`, and is for a proxy that sets the header
    in place of the client's, as `proxy_set_header` does, never one that adds to it.
  - Only a `spiffe://` URI names the caller; another URI is shown in `request.caller.uri`, and
    the CN names the caller, so where a CA binds who someone is in another kind of URI and
    lets them choose the CN, use SPIFFE ids, or check `request.caller.uri` in `check`. A SPIFFE id is compared as written (not decoded, a slash at its
    end kept) and must be
    one by the SPIFFE spec (letters, digits, `.`, `-` and `_`; no empty, `.` or `..` part, no
    query or fragment, 2,048 bytes at most): another, two URIs (an SVID has one), or another
    URI with `,` `;` `=` `"` `\` or a space is a 401. Envoy writes a URI SAN that is a SPIFFE
    id followed by `;DNS=...` as it writes that id and a DNS name, so a CA that issues URI SANs
    without checking them as SPIFFE ids can give a holder the id at the start of one. A `for` written with the id's last part is refused with the id to
    write (``this caller is `spiffe://cluster.local/ns/shop/sa/shop`: write that in
    `for` ``).
  - The CN is the subject's CN attribute, read as RFC 2253 and 4514 write a subject (what
    Envoy and nginx's `$ssl_client_s_dn` send: `CN=shop,O=Acme\, Inc.`), its escapes decoded
    (`CN=Acme\, Inc.` is `Acme, Inc.`) *(since 0.8.7: the first `CN=` after any `,` or `/`, so
    an OU of `a/CN=shop` named shop)*. OpenSSL's slash form (`/O=Acme/CN=shop`, nginx's
    `$ssl_client_s_dn_legacy`) is refused, as it cannot be read one way only. Two CNs, an
    empty one, one with `:` in it, or a subject that does not parse names no caller (a 401,
    saying why). Where a SPIFFE id names the caller,
    the subject is shown in `request.caller.subject` and not read.
- `check: (caller) => ...`, run with `request.caller` before the call's arguments are
  read: `false` refuses it with 403 (and an error value, with its text), a map takes the
  caller's place, and `reply` answers the call there.
- An `accept_calls` with nothing in it is an error, and so is an option it does not have.

`server fn refund(...) for ["shop"]` takes calls from those callers only, checked before
the arguments are read: another gets 403 (`` `refund` takes calls from shop only; this is
`notify` ``). Pages cannot call it at `/_quillo/rpc/refund`, which answers 404, and their
script has no `server.refund` *(since 0.7: anyone could)*. The 404 says what it says of a
name that is no `server fn`, `` no server fn `refund` `` *(since 0.8.9: it named the callers
it takes, to anyone)*. `quillo check` refuses `for []`, `for [shop]` (a caller is named in plain
text, `"shop"`) and `for "shop"`, and `quillo docs` puts each function's callers in
`x-quillo-callers`, for a gateway to enforce too.

What the function sees, where a service runs elsewhere (in one process a call is a
function's call: `request.caller` is null, and `for` is not checked):

- `request.caller`: `{ name, by }`, `by` being `"quillo"` (the shared secret; `name` as
  the caller signed it, or `""` where `accept_calls` names callers another way), `"key"`,
  `"jwt"` (with `scopes`, from `scope` or `scp`, and the token's `claims`; `name` its
  `client_id`, `azp`, `cid`, `appid` or `sub`) or `"mtls"` (with `subject`, and `uri` for a SPIFFE id,
  which is then its `name` too). What `check` gave, when it gave a map.
- `request.user`: the claims of the visitor's token, when the caller forwarded its
  `authorization` and `accept_calls`'s `jwt` takes it; else null.
- `request.forwarded`: the headers forwarded, by name.

A call proven several ways is taken by the first that holds, in this order: a key of the
caller's own; the shared secret, where nothing else names callers; a token; a certificate;
last, the shared secret as a service without a name. A caller with `QUILLO_SERVICE_SECRET`
set signs every call with it, a bearer one too, and the token still names it. Under
`--split` the services sign with the shared secret: one whose `accept_calls` names callers
by keys, certificates or tokens takes the others as unnamed, so a `for` there needs callers
with keys of their own (`auth: { key, as }` where they declare it). A service `--split` starts takes the request's
scheme from its app: each request the app passes on carries the app's verdict (what its
`--trust-proxy` proxy said), signed with `QUILLO_SERVICE_SECRET` (`x-quillo-scheme`), so the
service's deletions are `Secure` and its writes compared by scheme as the app's are. Only a service
`--split` started reads that word, and only from this machine; the app and any other server ignore
it, and the visitor's `X-Forwarded-Proto` passed on with it is not believed *(since 0.8.7)*.
The visitor's address comes the same way (`x-quillo-client`, as the app took it with its own
`--trust-proxy`), so in such a service `request.ip`, a "this machine only" check, the limits by
client and the log are the visitor's, as its `Secure` cookies, push origins and `Origin`
check are by the scheme *(since 0.8.9: every visitor was the app's `127.0.0.1` there, so a
check that refused others let everyone in)*. A word a client sends the app is dropped.

Answers are signed back with the key the call was signed with, and a caller that signs
with a key of its own takes no answer without it (``service billing: the answer from
http://... is not signed by the service``), so a copy that only says it is the service
cannot answer for it. Signatures are now version 3, which also covers the caller's name,
the deadline and the contract; services still take version 2, so upgrade the services
before their callers.

The shared secret is changed without stopping anything: `QUILLO_SERVICE_SECRET=new,old`
(or `QUILLO_SERVICE_SECRET=new` and `QUILLO_SERVICE_SECRET_PREVIOUS=old`) signs with the
first and takes any. Set both on every machine, then drop the old one. `keys` take a list
for the same.

For a caller that is not a Quillo service (a gateway, a program in another language with
an OAuth token), `accept_calls { jwt }` takes its token at `/_quillo/service/<fn>` with
`x-quillo-to` and `x-quillo-call`. Or the service offers routes, a JSON API, checked as
middleware with the catalog's `jwt.qwer` (3.0.0: `jwt_check(token, secret, { audience,
issuer, require, leeway })`, `exp` required unless told otherwise, a token with no `aud` or
`iss` refused when an audience or an issuer is asked for, an option not known or of the
wrong type an error, and `jwt_verify_jwks` for an identity provider's keys) or `oidc.qwer` (1.1.0: `oidc_client_credentials` fetches a
token, `oidc_verify_access` checks one), and called with `http.*`. That gives up what
`service` brings: `quillo check` of each call, contracts, retries run once, deadlines,
`.later` and published topics.

```quillo
use "jwt.qwer"

route POST /api/refund {
    let token = replace(request.headers.authorization ?? "", "Bearer ", "")
    let claims = jwt_check(token, env("JWT_KEY"), { audience: "orders", issuer: "idp" })
    if is_err(claims) { reply 401 { error: error(claims) } }
    { refunded: request.json.cents, for: claims.sub }
}
```

### Copies that join

`quillo run billing.qwe --as-service --port 8081 --join http://app:8080` starts one more
copy of `billing` that joins the app while it runs: it says so, signed, every 5 s, and that
it is leaving when stopped (the app drops one it has not heard from in 15 s). Its address
is the one it connects from, with its [`--port`](#options-of-quillo-run), called over `http://`; `--join-as
https://billing-3.internal:8443` gives the address it is called at instead, which must
lead to where it joined from.

- A copy signs with `QUILLO_SERVICE_KEY`, billing's own key, when it is set (`kid` is
  its service's name), else with `QUILLO_SERVICE_SECRET`. An app whose `accept_calls`
  has a key for `billing` takes copies of `billing` only so: the shared secret is not
  enough (``this app takes copies of `billing` signed with its key (QUILLO_SERVICE_KEY on
  the copy)``), and a key of another service's never is. Without such a key, the secret
  is, as before: anyone with it can join as any service the app declares, and take its
  calls.
- [`--no-join`](#options-of-quillo-run) takes no copies, and [`--allow-join billing,risk`](#options-of-quillo-run) only those (403 to the
  others).

- When `billing` runs in the app's process, the copies that joined take every call, in
  turn, and the app runs a call itself only when no copy answers it: a monolith takes on
  copies as it gets busy, without a line of either changed.
- When the app was given addresses ([`--service-url`](#options-of-quillo-run), `QUILLO_SERVICE_<NAME>`), the given
  addresses and the joined copies are all taken in turn.
- Each copy has a circuit of its own. With several app servers, a copy joins each.
- Join the app's own address, not its public one: through a proxy the app sees the
  proxy's address, unless it runs with [`--trust-proxy`](#options-of-quillo-run) naming it. A copy behind NAT is
  recorded at an address the app cannot reach, so put such a copy behind a balancer
  instead: limer's `discover` pool with [`--register`](#options-of-quillo-run), keeping a call on one copy
  (`lb_policy hash header x-quillo-call`) or giving the copies a database to share, so a
  call sent again is not run again.

Services are found by registration: a copy joins the app ([`--join`](#options-of-quillo-run)), and any server joins
limer's pool (`--register`). A caller does not look a service up by name, so a service the
app does not run itself needs `--service-url` or `QUILLO_SERVICE_<NAME>`, and
`QUILLO_SERVICE_SECRET` is set on every machine by hand.

### The program's API (OpenAPI)

`quillo docs app.qwe` writes the program's API as OpenAPI 3, from its source (`quillo docs
--mcp app.qwe` prints what AI clients are told instead, see [Tools for AI
clients](#tools-for-ai-clients)): each
route's path, query and payload patterns, and each `server fn`'s contract
(`x-quillo-server-fns`, with `x-quillo-callers` for one declared `for [...]`), with the routes of the services it serves under their prefixes.
Started with the option [`--describe`](#options-of-quillo-run), `quillo run app.qwe --describe`, the server serves
the same at `GET /_quillo/describe`, for a gateway to import. A prefixed service's `server fn`s are not in the app's document: they are called by
other services, signed, not at `/billing/_quillo/rpc`. Under [`--split`](#options-of-quillo-run) the app's document
still holds the services' routes, read from their source, and `--describe` is passed down,
so `/billing/_quillo/describe` answers the service's own document, its paths without the
prefix.

What the document holds:

- Its title is the program file's name (`main`), both ways. Under [`--base /shop`](#options-of-quillo-run) it has
  `"servers": [{ "url": "/shop" }]`.
- Several routes on one method and path shape are one operation: their bodies a `oneOf`
  (each literal field an `enum`), or an `anyOf` when one body could fit two of them, as
  with a catch-all route after the others (`{ json: { type: str } }` after
  `{ json: { type: "order.placed", id: str } }`: an `anyOf` with it, a `oneOf` without),
  their query parameters merged (required only where every
  route requires them), the path template named as the first route names it (`/users/{id}`,
  its parameter a `oneOf` of the routes' types), and `x-quillo-at` a list of the places
  when there are several.
- A rest parameter (`/files/rest:path`) is `/files/{rest}`, with `"x-quillo-rest": true` and
  the description "the rest of the path, slashes included": an OpenAPI template matches one
  segment, so a gateway routes the rest itself.
- Each operation has one response, 200, with no content schema.
- A named type (`type Note = { ... }`, or an alias such as `type Id = int | str`) is
  written once under `components/schemas` and used with a local `$ref`; a mount's or a
  service's is named `shop.Item`, with its own name as `title`. Only the types the document
  uses are there. A record's fields carry `required` (those without `?` and without a
  default, which a call is refused without), a union of texts is an `enum`, and a written
  default is its `default`. A union that one value could fit twice (two records,
  `int | float`) is an `anyOf`, others a `oneOf`. A nullable or defaulted `$ref` is wrapped in
  `allOf`, since OpenAPI 3.0 ignores what stands beside a `$ref` (FEEDBACK56.md, Q-855).
- A map type's fields are `required` the same way, in what a call sends. A result's or an
  error's map type lists none, since the server does not check those fields of what a function
  gives back; a record does, as it is checked (FEEDBACK56.md, Q-856).
- A mount's or a service's routes and `server fn`s include those of a file it shares with the
  program (a `use`d models file), as the running server has them.
- A `server fn`'s entry has its `///` as `description`, and says what it may do: its
  `contract` ends with its `with` (`add_note(text: str) -> list ! str with db`) and
  `x-quillo-effects` lists the same, in Quillo's order. Services compare contracts without the
  `with`, so one built against an older document still matches (FEEDBACK56.md, Q-854, Q-857).

`/_quillo/describe`, when on, is public: it lists every route, those no page links to as
well, each `server fn`'s signature, the file and line of every route, and the version of
Quillo. Keep it private as `/_quillo/metrics` is, with a rule at the proxy, or do not turn
it on in production.

### Calling another Quillo site

*(since 0.7)* `site shop = "https://shop.example.com"` names a deployed Quillo site, and `shop.notes(a,
b)` calls its `server fn notes` as the site's own pages do: `POST
<url>/_quillo/rpc/notes` with the arguments as a JSON array. It gives the answer's value,
the site's error as an error value, or an error value when the site cannot be reached.
Decimals and big ints cross as they do for pages. The address is any expression:

```quillo
// shop.qwe, deployed at https://shop.example.com
server fn notes(n: int) -> list = range(1, n + 1) | map((i) => { id: i, text: `note ${i}` })

// main.qwe, elsewhere
site shop = env("SHOP_URL", "https://shop.example.com")

server fn my_notes() = shop.notes(10)

route GET / with http = <ul>{for n in my_notes() ?? [] => <li>{n.text}</li>}</ul>
```

`SHOP_URL=http://127.0.0.1:8081 quillo run main.qwe` with the shop on that port lists
`note 1` to `note 10`; with the shop down, `my_notes()` is an error value and the list is
empty.

- In an app of one person (a phone app, `quillo app`, or with `QUILLO_SITE_COOKIES=1`),
  the cookies the site sets are kept in `.quillo/sites/<name>.json` in the program's
  folder, so whoever signed in stays signed in. On a server they are not kept (a log line
  says so, once), as one visitor's session would be every visitor's.
- It runs on the server side only: `quillo check` refuses `shop.x()` in a component
  ("call it in a server fn"). `site` stays an ordinary name elsewhere (`let site = ...`).
- A call is a request to the site: it needs the `http` effect, and `quillo check` says so
  of a function `with time` that calls `shop.notes` (`` `shop.notes` needs the http
  effect ``). Only what a `site` declaration made is a site *(since 0.7)*: a map with the
  same keys, from JSON or a script, is a map, so a visitor cannot point a call elsewhere.
  The name is ASCII letters, digits and `_`.
- A call is made as `http`'s are: under a policy, `[http] hosts` must list the site and
  `private = false` keeps it off this machine and its networks (`site shop: not called:
  ...`) *(since 0.8.7: the policy did not apply)*. It goes through the proxy `HTTPS_PROXY` or `HTTP_PROXY` names: list internal sites
  in `NO_PROXY` (`NO_PROXY=shop.internal,.corp.example`), or they are asked for through the
  proxy. Redirects are followed on the site's own scheme, host and port only, up to 5 (a
  `302` after the `POST` as a `GET`, a `307` with the same body); one elsewhere, or not
  `http(s)`, is an error value naming where (``site shop: `notes` answered 302, sent on to
  http://10.0.0.5/: ...``) *(since 0.8.7: any redirect was followed, and a `file:` one was a
  500)*. A call has 10 s to connect and 30 s in all, its redirects
  included; an answer over 64 MiB is an error value; requests say
  `User-Agent: quillo/<version>`. Under [`--max-memory`](#concurrency-and-reloading) the
  answer is read no further than the limit and made into values held to it as they are
  read: past it, the request ends with a 500, as `http`'s does, and no `??` takes it. An
  answer with more values than JSON of its length may have (1,000,000, or one for each 8
  bytes of an answer over 8 MB) is an error value that quotes its start (``site shop: `notes`
  answered 200: {"ok":[0,0,...``) *(since 0.8.8: the answer was read to 64 MiB whatever
  the limit)*. The cookies of every answer from the site's own address,
  those on the way too, are kept where cookies are kept (above).
- `/_quillo/rpc/<fn>` is a stable wire for programs: a JSON array of arguments in,
  `{"ok": value}` or `{"err": error}` out. A program needs no `Origin` header; another
  site's `Origin` is refused.
- A phone app runs its services inside the app. To use a server's, call the server with
  `site`, not `service`.

### Sagas

A saga is a business operation spread over services that share no transaction. Each
service commits its own part, and if a later part cannot happen, the earlier parts are
undone by compensating steps you write: an order reserves stock, charges a card and books
a parcel, and if the parcel cannot be booked, the charge is refunded and the stock
released.

Quillo has no `saga` word. One is a table, a job that moves each row a step at a time, and
ordinary calls, and it needs nothing else. The state is written before anything else
happens, so a server that stops goes on from there:

```quillo
db.open("orders.db")
db.exec("create table if not exists sagas (id text primary key, cents int not null, state text not null, step int not null, tries int not null, next_at bigint not null, why text)")

service inventory = "inventory.qwe" { timeout: "1s", retries: 1 }
service payments = "payments.qwe" { timeout: "1s", retries: 1 }

let steps = 2

fn forward(s) = match s.step {
    0 => inventory.reserve(s.id)
    _ => payments.charge(s.id, s.cents)
}

fn undo(s) = match s.step {
    0 => inventory.release(s.id)
    _ => payments.refund(s.id)
}

fn move(s, state, step, why) -> map =
    db.exec("update sagas set state = ?, step = ?, tries = 0, next_at = 0, why = ? where id = ? and state = ? and step = ?", state, step, why, s.id, s.state, s.step)

fn try_again(s, why) -> map =
    db.exec("update sagas set tries = ?, next_at = ?, why = ? where id = ?", s.tries + 1, now() + min([1000 * pow(2, s.tries + 1), 60000]), why, s.id)

fn advance(s) {
    if s.state == "running" {
        let r = forward(s)
        if is_err(r) {
            // No answer: it may have run. Try again, then undo this step too.
            if s.tries + 1 >= 3 {
                move(s, "undoing", s.step, str(r))
            } else {
                try_again(s, str(r))
            }
        } else if !r.ok {
            move(s, "undoing", s.step - 1, r.why)
        } else if s.step + 1 == steps {
            move(s, "done", s.step, null)
        } else {
            move(s, "running", s.step + 1, null)
        }
    } else if s.step < 0 {
        move(s, "undone", s.step, s.why)
    } else {
        let r = undo(s)
        if is_err(r) {
            // An undo is never given up on: it waits for the service.
            try_again(s, str(r))
        } else {
            move(s, "undoing", s.step - 1, s.why)
        }
    }
}

fn advance_all() {
    for s in db.query("select * from sagas where state in ('running', 'undoing') and next_at <= ? order by id limit 100", now()) {
        advance(s)
    }
}

schedule("1s", advance_all)
```

And a step, the same in every service:

```quillo
server fn charge(ref: str, cents: int) -> map {
    db.transaction(() => {
        let was = db.one("select state from charges where ref = ?", ref)
        if was != null {
            return { ok: was.state == "charged", why: was.state }
        }
        if cents > 100000 {
            return { ok: false, why: "declined" }
        }
        db.exec("insert into charges (ref, cents, state) values (?, ?, 'charged')", ref, cents)
        { ok: true }
    })
}

server fn refund(ref: str) -> map {
    db.exec("insert into charges (ref, cents, state) values (?, 0, 'refunded') on conflict (ref) do update set state = 'refunded'", ref)
    { ok: true }
}
```

What starts a saga is a row: the order's route writes it and answers at once, and the
job does the rest. The visitor follows it on a page that reads the row:

```quillo
route GET /order =
    <form method="post" action="/order">
        <input type="number" name="cents" value="2500"/>
        <button>Order</button>
    </form>

route POST /order { form: { cents: int } } with db, random {
    let id = uuid()
    db.exec("insert into sagas (id, cents, state, step, tries, next_at) values (?, ?, 'running', 0, 0, 0)", id, cents)
    redirect(`/order/${id}`)
}

route GET /order/id:str with db {
    let s = db.one("select state, why from sagas where id = ?", id) ?? reply 404 "No such order"
    match s.state {
        "done" => <p>Your order is placed.</p>
        "undone" => <p>Your order could not be placed ({s.why}); nothing was charged.</p>
        _ => <p>Placing your order… <a href={`/order/${id}`}>See how it is going</a></p>
    }
}
```

An order of 2,500 shows "Placing your order…", then, a couple of seconds later, "Your
order is placed." One of 200,000 is declined at the charge: the stock is released, and
   nothing the second time. A job's tries are new calls with new ids, so `request.call`
   and `idempotent` do not do this job here, though they do for one call sent again.
2. **A "no" is an answer, not an error.** A step gives `{ ok: false, why }`. An error value
   means no answer came and the step may have run, which is a different decision.
3. **An undo works on what never happened, and leaves a mark.** A refund with no charge
   writes `refunded`, so a charge that arrives late is refused. A call that times out
   keeps running at the service, so this order really happens.
4. **A step with no answer is undone too.** It may have run, and rule 3 makes that safe.
5. **An undo never gives up.** It waits for the service. If it can never work, a person has
   to look, so a saga long in `undoing` is what to alert on.

Put the step that cannot be undone last. And sagas do not isolate each other: between
steps, other requests see the stock reserved and the charge taken, so a state such as
`held` must mean something to them.

`.later` can carry a step too, committing the move with the call: `later.status(id)` tells
how it ended, and a `server fn` with `idempotent` is safe across a crash. A job as above
stays the simpler choice when the next move depends on the answer.
