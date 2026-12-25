# Running quillo

Quillo is a single binary, built with Cargo:

```sh
cargo build --release
./target/release/quillo new hello                        # a program to start from, in hello/
./target/release/quillo run app/main.qwe --watch        # the sample app: http://127.0.0.1:8080
./target/release/quillo check app.qwe                    # find mistakes without running
./target/release/quillo build app.qwe                    # build its Rust (.qwer files) beforehand
./target/release/quillo repl                             # try code line by line
./target/release/quillo lsp                              # language server (for editors)
./target/release/quillo dap                              # debugger (for editors)
cargo test
```

This guide is for Quillo 0.9.14, and [CHANGELOG.md](CHANGELOG.md) says what it changed.
Features marked *(since 0.8.23)* are built and not released yet: they come in the next
release, and its "Unreleased" part of the changelog lists them. Features marked *(since 0.7)* came in 0.7.0. On an older release, read that release's guide:
https://github.com/quillolang/quillo/blob/v0.7.0/USERGUIDE.md or
https://github.com/quillolang/quillo/blob/v0.6.0/USERGUIDE.md.

## Options of `quillo run`

`quillo run` checks the program, executes its top level and, if it declared routes,
`server fn`s or tools (`fn mcp`), serves them; a program with none of them ends when its top level has run
(under `--watch` it is served all the same). The program is the first argument that is
not an option, wherever it stands (`quillo run --watch main.qwe` works); left out, or
given a folder, it is that folder's `main.qwe`, so `quillo run` in a program's folder
runs it. `quillo app.qwe` alone is `quillo run app.qwe`.

Options are words starting with `--` that you add to the command line when you start the
program, and they hold for that run only; nothing is written to a file:

```sh
quillo run main.qwe --watch                          # while you work on it
quillo run main.qwe --port 8081 --max-body 50MB      # in production, on another port, larger uploads
```

An option's value follows it, or `=` (`--port 8081`, `--port=8081`); `-w` is the one
short option (`-p` is not `--port`); `-h` prints the usage; a mistyped option is told the
nearest one there is. `quillo app`, `quillo serve` and `quillo fcgi` take these options
too, but for a few each refuses ([below](#other-commands)). The options, and when to give them:

| Option | What it does, and when to give it |
|---|---|
| `--port N`, `--host H` | where to listen (default `$PORT` or 8080, on 127.0.0.1). Give `--port` when 8080 is taken or a host names the port; `--port 0` takes any free one (`platform().server.port` says which). Give `--host 0.0.0.0` to be reached from other machines without a proxy in front; `--host localhost` is 127.0.0.1. On 127.0.0.1 the server takes `[::1]` at the same port too, still this machine alone, so `http://localhost:8080` answers at once where `localhost` is IPv6 first (Windows: 2 s a connection before) *(since 0.8.27)*; where `[::1]` at that port is another program's, or there is no IPv6, it serves on 127.0.0.1 alone |
| `--listen unix:PATH` *(since 0.7)* | listen on a Unix socket instead of a TCP port, when a web server on the same machine passes requests on (on a shared server, so the neighbours cannot reach the port): made with mode 0600, removed when the server stops, and at most 100 bytes long (a short path relative to the folder `quillo` runs in). A `$PORT` that holds an absolute path (`/home/u/app.sock`, or `unix:/home/u/app.sock`) is taken the same way. Not with `--split`, `--instances`, `--register` or `--join` (see [Quillo on a shared server](#quillo-on-a-shared-server-cpanel)) |
| `--socket-mode 660` *(since 0.7)* | with `--listen`: the socket's permissions, in octal, when the web server reaches it through the owner's group; the owner must keep read and write (`600`, the default) |
| `--watch`, `-w` | while you work on the program: reload when it or a `use`d file changes (a symbolic link pointed elsewhere, to a file or a folder, counts, within a second), show errors on the page, and refresh open pages; a file the program served with `file()` that changes refreshes them too, and a stylesheet is swapped in them as they are, keeping what they show (for one another tool writes, such as Tailwind's). Started, or reloaded, while a file is broken or missing, it watches every file that load read or tried and the folders of those not there, so fixing or making one loads the program; each error is said once. A save that does not load while one that did is served is said over the open pages, which keep what they hold, until a save loads. A page whose HTML and code a change left alone (an edit to a route it never calls) is not refreshed, a component whose code changed is swapped into the open pages in place, keeping its states, and a page's own HTML is put in place without a reload (see [What a save keeps](#what-a-save-keeps)); `--watch=reload` refreshes every page at every change, and so does a page with `<html data-reload>`. The server's own data, a top-level `let` the program changes, is kept across a save too. With no `QUILLO_SECRET`, sessions are signed with a key kept in `.quillo/.quillo-secret`, so a restart does not sign you out. The folders `db.migrate` reads are watched too, so a migration that arrives is applied, and one that stopped the start is tried again once fixed *(since 0.8.6)*. With `--host` on an address beyond this machine (`0.0.0.0`, to try the program from a phone) it says so at start, as anyone on the network can then reach the program and see its errors in full *(since 0.8.6)*. A page a service worker answers from its cache cannot be refreshed: it reloads once, then stops and says so, in the page's error overlay and in the console (this page came from a service worker's cache, so `--watch` cannot refresh it: unregister the worker, or have it go to the server first for pages); so under `--watch=reload`, and after a restart *(since 0.8.7: it reloaded without end, or never showed the change)*. `app.toml` and the icon it names are watched as the program's files are (see [Installable apps](#installable-apps)), and no page registers Quillo's service worker: `/_quillo/sw.js` is then one that takes itself away, with what Quillo's worker kept (see [Pages that work offline](#pages-that-work-offline)). Not in production |
| `--reload` | in production, for a program whose files change while it runs (a deploy that copies new files, a plugin editor): reload when files change, with no errors shown on pages and no page refreshes; with `--instances`, each instance loads the change, the first checking it, so one that does not check reaches none; `--split` passes it to its services |
| `--env-file F` | when the settings are not in the `.env` beside the program: a file kept outside the site's folder, or one file per place (`--env-file prod.env`); a path from the folder `quillo` runs in, which must exist |
| `--policy FILE` *(since 0.7)* | before a deploy, or on a server you share: narrow what the program may do, after the host's layers (`/etc/quillo/policy.toml`, what it includes, `policy.d/`, `$QUILLO_POLICY_PATH`) and before the `quillo.policy` beside it; may be given more than once (see [The policy](#the-policy)). `quillo policy` shows what is in force |
| `--no-build` *(since 0.7)* | on a server with no Rust, or one that must never run cargo: load only libraries `quillo build` made, as `.quillo/plugins.lock` names them (see [Rust](#rust)) |
| `--no-check` | when the program is known to check (a deploy that ran `quillo check` already) and starting must be quick: skip the static checks |
| `--secure` *(since 0.8.30)* | in production, and in CI: each warning of a security risk stops the start as an error, a weak start is refused, a crash writes no core file *(since 0.9.4)*, with `--https` every answer says `strict-transport-security` for a year *(since 0.9.4)*, calls out are on TLS 1.3 *(since 0.9.4)*, and a request with no key does not run `idempotent`; the same as `[run] secure = true` in `quillo.policy` (see [Held to its security checks](#held-to-its-security-checks---secure)); `fcgi`, `mcp` and `build --binary` take it too |
| `--sandbox` *(since 0.9.2)* | on Linux, where the program takes Rust files or plugins you did not write: the kernel holds the whole process, their machine code too, to the policy and `quillo.confirmed`: the files read and written, the TCP ports, the programs run; the same as `[run] sandbox = true` in `quillo.policy` (see [Held by the system](#held-by-the-system---sandbox)) |
| `--max-body N` | when visitors send larger files or bodies than 10MB: the largest request body to accept, a size such as `50MB` (`KB`, `MB` and `GB`, in any case, are 1024-based) or bytes; default 10MB; a larger body gets 413 (see [Uploads](#uploads)) |
| `--max-compute 2s` *(since 0.7)* | when a request that computes for long must not hold up the others: end one that computes this long without letting go, as a 500 (see [Concurrency](#concurrency-and-reloading)) |
| `--max-memory 512MB` *(since 0.8.7)* | end a request that would make one value (a text, a list, a map, a body or file read, a fetched answer) bigger than this, as a 500; sizes as `--max-body`, at least `64KB`; unset, nothing is checked (see [Concurrency](#concurrency-and-reloading)) |
| `--max-bodies 2GB` *(since 0.8.26)* | the request bodies held at once, all told, on every protocol, from when a body begins to arrive until its request ends (default: a quarter of the machine's memory, at least 256 MB); past it an upload waits to be read rather than fails, and one client may hold an eighth of it. The memory bodies take stays within about one and a half times it (a body is copied once while less than half is held). `--max-memory` counts one value at a time, so before this, bodies in flight were bounded only by connections × `--max-body` |
| `--drain 30s` | when a stop must not wait for ever: cut off what is still running this long after the stop is asked for (500ms, 30s, 2m). Without it, a stop waits for every request in progress, a large file being sent too, however long it takes (see [Stopping and health](#stopping-and-health)); for `run` and `mcp` |
| `--max-tool-calls 60` | how many tool calls a minute each user of the MCP door may make (60 by default); one more is a `429` with `Retry-After` (see [Tools for AI clients](#tools-for-ai-clients)) |
| `--workers N` | requests that can wait at once (for a database, the network), each on a thread (default 64). Give fewer where an account limits its threads (shared hosting), more for many slow calls at once |
| `--instances N` | to use N cores on one machine: run the program N times over, one event loop each, each with its own variables (see [Concurrency](#concurrency-and-reloading)); the first loads alone, the others side by side after it, and the browser code is compiled once for all *(since 0.9.4)*; not with `--watch`, `--register` or `--split`; more than the machine's cores is warned of |
| `--trust-proxy 10.0.0.0/8` *(since 0.7)* | when a proxy (limer, nginx, Apache) is in front: believe `X-Forwarded-For` and `X-Forwarded-Proto` from these addresses, so `request.ip`, the limits per client and the request's scheme are the visitor's (see [Live data](#live-data)). The first time an `X-Forwarded-Proto` would have counted (a write with an `Origin`, a `delete_cookie`, a push subscription) but came from an address it does not name, the log says so once, with that address (`...if that address is your proxy, --trust-proxy <it>; if not, a visitor sent it and it is ignored`) *(since 0.8.7: anyone's `X-Forwarded-Proto` decided `delete_cookie`'s `Secure` and a push subscription's origin)*. A policy's `[run] trust_proxy` *(since 0.8.11)* sets it, and the option may then only name networks inside it |
| `--client-cert-header NAME` *(since 0.8.9)* | when that proxy ends mutual TLS: `request.client_cert` is the certificate it checked, from this header, Envoy's `x-forwarded-client-cert` form; with `--client-cert-subject`, the header holds the subject alone, as nginx's `$ssl_client_s_dn` (see [Who a proxy says the visitor is](#who-a-proxy-says-the-visitor-is)). Needs `--trust-proxy` |
| `--user-header NAME` *(since 0.8.9)* | when that proxy signs people in (Kerberos by SPNEGO: Apache's mod_auth_gssapi, IIS): `request.remote_user` is the user it names in this header. Needs `--trust-proxy` |
| `--live-per-client N` *(since 0.7)* | when one address is many visitors (an office behind one address): the pages one client may have waiting for live data (default 256) |
| `--plain-http` | when the site is served over plain HTTP on purpose, on a network you trust (a factory's kiosks at `http://10.0.0.5:8080`): cookies are not `Secure`, which browsers would drop there (see [Cookies and sessions](#cookies-and-sessions)) |
| `--allow-path DIR` *(since 0.7)* | when a script used as a tool must read or write files outside its folder, or a deploy links a folder from elsewhere (`uploads -> /srv/shared/uploads`): `read_file` and `write_file` may use `DIR` too, and `files()` serves a link into it; any part of the program may then, routes too (see [Paths and links](#paths-and-links)). Under a policy's `[fs] paths` *(since 0.8.11)*, `DIR` must be inside one of them |
| `-- a b` *(since 0.7)* | for a script: after the program, what follows is the program's, and `args()` gives `["a", "b"]`; before it, `--` ends the options (`quillo run -- a.qwe x`). A stray word elsewhere is told it goes after `--` (see [Scripts as tools](#scripts-as-tools)) |
| `--with CMD` | when a tool must run beside the program while you work (Tailwind's watcher): run a command (through `sh -c`, in its folder), its lines marked with its name, stopped with it however it ends, a Ctrl-C or `SIGTERM` while it loads, a panic and a `SIGKILL` too (more than once for several): `--with "npx tailwindcss -i src/app.css -o public/app.css --watch"`. The command is started without the server's secrets *(since 0.9.4)*: Quillo's own secrets (its variables and Limer's with `SECRET`, `KEY`, `TOKEN` or `PASSWORD` among their words, such as `QUILLO_SECRET`, `QUILLO_SERVICE_SECRET`, `QUILLO_APP_KEY_BILLING` and `LIMER_ADMIN_SECRET`, and `QUILLO_DB` and `QUILLO_SYSTEM_DB`, whose address holds the database's password) and every variable a `.env` set. The line that says it started names what was kept back |
| `--with-env NAME` *(since 0.9.4)* | when a command beside the program needs one of the variables it is not given (a migration watcher that reads `DATABASE_URL` from `.env`): the commands Quillo starts are given `NAME` all the same; more than once for several. For `--with` commands, a [`style_with`](#html-literals) command and a plugin's build |
| `--log F` | the request log on stderr: `text` (the default), `json` (one object per line) for a log collector, or `off` when another layer logs requests (see [Logs and metrics](#logs-and-metrics)) |
| `--metrics` | when Prometheus (or another scraper) should read the server: answer `GET /_quillo/metrics` (see [Logs and metrics](#logs-and-metrics)) |
| `--query-stats` *(since 0.7)* | to find slow queries on a running server: time database queries for `GET /_quillo/health/queries`, the last 100, overall and per statement (on under `--watch`; see [Stopping and health](#stopping-and-health)) |
| `--describe` | when a gateway imports the program's API: answer `GET /_quillo/describe` with it, as `quillo docs` writes it (see [The program's API](#the-programs-api-openapi)) |
| `--no-view-cache` | to measure, or to rule the cache out while looking for a bug: render views every time (see [Cached views](#cached-views)) |
| `--no-core-dumps` *(since 0.9.4)* | where a crash file would hold the server's secrets: a crash writes no core file, and on Linux no other process reads the server's memory; [`--secure`](#held-to-its-security-checks---secure) does it too (see there); on Unix |
| `--no-jobs` | on all but one of several servers that do not share a database, or on a copy that must not run them: run none of the program's scheduled jobs here (see [Scheduled jobs](#scheduled-jobs)) |
| `--no-prefetch` | when links must not be fetched before they are clicked (to measure, or a site whose `GET`s are counted): turn prefetching off (see [Prefetching](#routes-prefetching)) |
| `--base PATH` | when a proxy serves the program under a path (`/shop`) and takes the path off before passing a request on: the program sees `/x` for `/shop/x`, and its links and redirects carry the prefix (`/y` is written `/shop/y`) |
| `--split` | to try the app as separate processes, as it will run deployed: run each `service` as a process of its own (see [Services](#services)); with `--port 0`, the services are told the port the app was given |
| `--scale NAME=N` | with `--split`, for a service that needs more than one process: run service NAME as N copies (1 to 64), called in turn (see [Services](#services)) |
| `--service-url NAME=URL` | when service NAME runs on another machine: where it is (also `QUILLO_SERVICE_<NAME>`, the name in capitals); several addresses, comma-separated, are taken in turn (see [Services](#services)) |
| `--as-service` | to run a service on a machine of its own: serve the program as a service, its `server fn`s answering other services' signed calls, not pages (see [Services](#services)) |
| `--service-name NAME` | with `--as-service`, when the file is not named as callers call the service: the name it answers to; calls signed for another service are refused |
| `--join URL` | with `--as-service` and a `--port`, to add a copy of a service while the app runs: join the app at URL, signed with `QUILLO_SERVICE_KEY` when it is set (see [Copies that join](#copies-that-join)) |
| `--join-as URL` *(since 0.7)* | with `--join`, when the app must call the copy at another address than the one it connects from (`https://billing-3.internal:8443`); it must lead to where the copy joined from |
| `--no-join`, `--allow-join A,B` *(since 0.7)* | on the app, to take no copies that join, or only copies of these services |
| `--register URL`, `--service S` | to run several servers behind limer: join its pool at its admin address (the pool named `S`, else the file's name), and share live updates with its other servers; needs `LIMER_ADMIN_SECRET` (see [Several servers](#several-servers)) |
| `--wt-port N` | when the UDP port of the HTTP port's number is taken or not open (when `--https`/`--http3` uses that UDP port for HTTP/3 without `--wt-port`, WebTransport moves to the next free UDP port automatically): the UDP port pages connect to over WebTransport (see [Channels](#channels)) |
| `--allowed-hosts A,B` | hostnames and `.domain` suffixes the server answers for under `--watch` (besides localhost/loopback) or via `page_url()` (see [The page's address](#the-pages-address)) |
| `--https` | serve HTTPS directly (TLS 1.2/1.3, HTTP/2 ALPN, HTTP/1.1, and HTTP/3 over QUIC with `Alt-Svc`) using `--tls-cert` and `--tls-key`, or an auto-generated local dev certificate under `--watch`. The key exchange takes the post-quantum hybrid `X25519MLKEM768` from a client that offers it (current browsers do, first), another post-quantum group from a client held to one (see `--post-quantum`), and X25519 or a NIST curve from one that offers none |
| `--http3` | also listen for HTTP/3 over QUIC on UDP (`--h3-port` or `--port`, with `--tls-cert`/`--tls-key` or `--watch` dev cert) |
| `--h3-port N` | the UDP port HTTP/3 listens on (default: the HTTP port) |
| `--no-http3` | with `--https`, disable the HTTP/3 QUIC UDP listener |
| `--tls-min V` *(since 0.8.30)* | the least TLS version `--https` takes: `1.2` (the default) or `1.3`, which refuses a TLS 1.2 client in the handshake. `--secure` sets `1.3`. HTTP/3 and WebTransport are TLS 1.3 always. In a [policy](#the-policy): `[run] tls_min = "1.3"` |
| `--post-quantum M` *(since 0.8.30)* | `prefer` (the default): a post-quantum key exchange with a client that offers one, X25519 or a NIST curve with one that does not. The post-quantum groups are the hybrid `X25519MLKEM768`, which browsers offer, and *(since 0.9.4)* `secp256r1MLKEM768`, `MLKEM1024` and `MLKEM768`, for a client held to ML-KEM-1024 or to a hybrid on a NIST curve; the two groups on P-384, `secp384r1MLKEM1024` and `secp384r1`, are taken only where a policy names them. A client that lists a post-quantum group gets one, the first of them in its list, wherever in the list it stands *(since 0.9.4; before, a client that listed X25519 ahead of the hybrid got X25519)*; a client with none gets the first curve in its list that Quillo takes. `require`: a post-quantum group only, on HTTPS, HTTP/3 and WebTransport; a client without one is refused in the handshake, and so is TLS 1.2, which has no such group. Browsers since 2024 have the hybrid; older clients, and many scripts and monitoring tools, do not, so read `quillo_tls_handshakes_total` under `--metrics` before requiring it. In a policy: `[run] post_quantum = "require"`, and `[run] tls_groups` names the groups taken |
| `--tls-cert F`, `--tls-key F` | the certificate and private key (PEM) for `--https`, `--http3`, and WebTransport; the files must exist, go together and be a pair (`--tls-cert b.pem and --tls-key a.key are no pair: the key is not the certificate's`); given twice, the last wins; a key that other users of the machine can read is said at the start *(since 0.9.4)*, and refused under [`--secure`](#held-to-its-security-checks---secure) where others reach the server |
| `--no-wt` | when UDP is blocked between pages and the server: no WebTransport, so pages' channels and streams use a WebSocket at once |

## Other commands

`quillo new <folder>` *(since 0.7)* writes a program to start from. By default it is the to-do app, the
eight files of `app/`: a database with a migration, a component, files served.
`--minimal` writes three: `main.qwe`, `lib/greet.qwe` and `ui/page.qwe`, a page, a
component and a function both sides use. Both get a `.gitignore` (`*.db`, `*.db-wal`,
`*.db-shm`, `.env`, `.env.*`, `.quillo/`) and, since 0.8.30, a `quillo.policy` that says
`[run] secure = true` (see [Held to its security checks](#held-to-its-security-checks---secure)),
and `--binary` copies this `quillo` into
`<folder>/.quillo/bin/quillo`. It refuses a folder that is not empty (an empty one, or one
holding only `.git`, is used) and a name Windows refuses (`con`, `aux`, `nul`, `prn`,
`com1` to `com9`, `lpt1` to `lpt9`, any of `<>:"|?*\`, a trailing dot or space, a line
break). A new folder is written beside the target and moved in place at the end, so a
failed `new` leaves nothing half made, and it never writes an empty folder; an empty
folder that is there is built inside, so its parent need not be writable (a leftover of a
`new` whose process is gone is removed). It warns when
the folder is inside another program, and prints the next step:

```sh
quillo new hello --minimal
cd hello && quillo run --watch
```

In VS Code, *Quillo: New program* (extension 0.14.0) asks for the to-do app or the minimal
one and for a folder, runs `quillo new` and opens the folder.

The other commands: `quillo check` (below, and [Checking](#checking)), `quillo docs`
(the API as OpenAPI 3, to stdout; see [Services](#services)), `quillo build` (the Rust
files; see [Rust](#rust)), `quillo fix` *(since 0.7)* (the `import` lines a program's files need, 0.6's lines turned around, and *(since 0.9.4)* route paths written as 0.9.3 wrote them, `/users/:id(int)` as `/users/id:int`; see
[Files of a program](#files-of-a-program)), `quillo serve <folder>` *(since 0.7)* (a folder of files as
they are, as a static host serves it; see [Static files](#static-files)), `quillo classes
<file.qwe>` *(since 0.7)* (the classes the program's markup writes, one a line; see [HTML
literals](#html-literals)), `quillo fcgi <file.qwe>` *(since 0.7)* (the program behind FastCGI, for
`mod_fcgid` or nginx's `fastcgi_pass`; see [Quillo on a shared
server](#quillo-on-a-shared-server-cpanel)), `quillo policy [main.qwe]` *(since 0.8.11)* (the
policy the program would run under, layer by layer; see [The policy](#the-policy)), `quillo
confirm [main.qwe]` *(since 0.8.11)* (what the program's files reach, asked once and written to
`quillo.confirmed`; see [What a program reaches](#what-a-program-reaches)), `quillo migrate
draft [main.qwe]` (the migration the program's declared tables need, written as a file to
review; see [Tables](#standard-library-tables)), `quillo repl`, `quillo lsp`, `quillo dap`,
`quillo version` (or `--version`, `-V`), which names the commit: from a source archive
it reads the `COMMIT` file `git archive` writes, else says `(commit unknown)`. `quillo
<file.qwe>` is `quillo run <file.qwe>`, options and all, whatever the case of its
extension (`quillo MAIN.QWE`). A misspelt command is told the nearest (``unknown command
`chek` (did you mean `check`?)``), and a file of another extension given with no command is
told how to run it (`to run the file: quillo run tool`). An option given before the
command is told where it goes, in one line: ``quillo: put the command first: `quillo run
--watch main.qwe` ``. `-h` and `--help` are read first, after any command (`quillo run -h`
with no program, `quillo lsp --help`), and print to stdout. `quillo run` given a file that is
not a program says what it is and how to serve it: ``page.html is HTML, not a Quillo
program: serve its folder as it is with `quillo serve .` ``, and the same for Markdown
(with `markdown_page`), Rust (`use "t.rs"`), and `.css`, `.js`, `.json`, `.txt`, `.xml`,
`.csv` and `.svg` files (`file()`); a folder with no `main.qwe` but an `index.html` is
told `quillo serve`. `check`, `docs`, `build` and `fix` take one program, and refuse a second and an option
they do not have (`check` has `--strict-null` and `--policy FILE`). `quillo check` exits 1 when there is an error (warnings do not
fail it), `quillo run` 1 when the program does not load or the port cannot be taken, and
either 2 for a usage mistake (an unknown option, an option without its value, no program, `--register` without its
secret, options that do not go together, a `--port` outside 0 to 65535, a `--tls-cert` or
`--tls-key` file that is not there, a policy file that cannot be read or says something
a policy does not say, a `.env` that cannot be read). An option that takes a value refuses another option
in its place: `--service-name --watch` says `needs a value, and --watch is an option`. A stopped server exits 0 (see [Stopping and
health](#stopping-and-health)).

Their options, given after the command as `quillo run`'s are:

| Command and option | What it does, and when to give it |
|---|---|
| `quillo check --strict-null` | to find where a value may be null and null does not work (see [Checking](#checking)); `check` only, not `run` |
| `quillo check --secure` *(since 0.8.30)* | in CI: each warning of a security risk is an error, and the check fails (see [Held to its security checks](#held-to-its-security-checks---secure)); not needed where `quillo.policy` says `secure = true` |
| `quillo check --policy FILE` *(since 0.7)* | before a deploy to a server with a policy: check the program as it would run under it (see [The policy](#the-policy)) |
| `quillo test [<path>] [--filter PATTERN]` | discover and run `test fn` tests in the program and its `tests/` folder in fresh sandboxes (in-memory SQLite; no live DB or network; see [Testing](#testing)) |
| `quillo build --binary`, `-o FILE`, `--target TRIPLE`, `--data DIR`, `--max-js BYTES` *(since 0.8.21)*, `--no-pages` *(since 0.9.4)* | prebuild client bundles (`.quillo/client/`) and Rust plugins, or pack a single self-extracting binary; `--no-pages` asks no route for its page (see below); refuse `--binary` client JS over `--max-js`. `--target` for another platform downloads that platform's Quillo from the release, and takes it only by the release's signed manifest *(since 0.8.30)*: `SHA256SUMS`, signed with Quillo's offline keys by Ed25519 (`SHA256SUMS.sig`) and ML-DSA-65 (`SHA256SUMS.mldsa.sig`), names this release and each archive's SHA-256; both signatures must hold before anything of the archive is read. A mirror (`QUILLO_RELEASE_URL`) over https is held to the same keys, so it serves copies of the release's files with those three beside them; a mirror of your own builds names its own keys in `QUILLO_RELEASE_KEY` (as `--registry-key` takes them; `scripts/sign-release.mjs --own-keys` in Quillo's repository signs a folder and prints the value); a mirror on this machine over plain http with no key named is taken by the `.sha256` beside each archive, as before |
| `quillo new --minimal`, `--binary` | three files instead of the to-do app; a copy of this `quillo` in the new folder, for a machine that has none |
| `quillo app --open PATH` | the page the window opens on (`/` by default); `app` takes `run`'s options but `--host`, `--register`, `--service`, `--port` and `--listen`: its window asks the program directly, with no socket (see [Desktop apps](#desktop-apps)); nor `--drain`: it stops with its window. It runs under the whole policy, `--policy` too, as `run` does, and a phone app under its `quillo.policy` *(since 0.8.11: neither read one, and `--policy` was taken and ignored)* |
| `quillo serve <folder>` | `run`'s options, such as `--port` (see [Static files](#static-files)) |
| `quillo fcgi <file.qwe>` | `run`'s options but `--split`, `--instances`, `--register` and `--join`; `--listen unix:PATH` or `--port` when no FastCGI manager hands it a socket (see [Quillo on a shared server](#quillo-on-a-shared-server-cpanel)) |
| `quillo install --example`, `--update`, `--list [word]`, `--force`, `--dir DIR`, `--registry URL`, `--registry-key KEY`, `--unsigned` | a plugin's example program too; the plugins here the catalog has newer; what the catalog has; replace a file changed by hand; install elsewhere; another catalog; the key that catalog is signed with; take it unchecked (see [Plugins from the catalog](#plugins-from-the-catalog)) |
| `quillo repl -i` | keep the greeting and prompts when the input comes from a pipe (see [The REPL](#the-repl)) |
| `quillo mcp <file.qwe>` | serve the program's tools to an AI client over stdin and stdout (see [Tools for AI clients](#tools-for-ai-clients)); takes `--env-file`, `--policy`, `--allow-path`, `--no-build`, `--drain` and `-- args`, and refuses the options of serving |
| `quillo mcp <file.qwe> --serve [--port N]` *(since 0.8.11)* | when a tool uses the program's own pages: serve its routes too, in the same process, on 127.0.0.1 (`$PORT`, else 8080, unless `--port`); `--port` without `--serve` exits 2 |
| `quillo policy [<file.qwe>] [--policy FILE]` *(since 0.8.11)* | each layer of the policy in the order read, the places that had none, and each value in force with the file it came from (`env.set` by name only); exit 1 when a layer that is asked for is not there, 2 when one is there but broken (see [The policy](#the-policy)) |
| `quillo confirm [<file.qwe>] [PATH...]` *(since 0.8.11)* | list what the program's files reach that is not confirmed yet, ask, and write `quillo.confirmed`; `PATH`s take only the files in those folders, or those files (`quillo confirm lib/`) (see [What a program reaches](#what-a-program-reaches)) |
| `quillo confirm --yes`, `--list`, `--effects FILE...` | confirm the list without asking, once you have read it (in CI run `quillo check` instead); list everything each file reaches and write nothing; the `//! effects:` line a reading of each Rust file proposes, and where its own line leaves that out (exit 1 then) |

`quillo build` prebuilds client JS bundles into `.quillo/client/` and Rust files into `.quillo/native/` (printing a route byte summary, enforcing `--max-js BYTES` when set, and failing `--no-build` on stale client caches). For that cache it asks each `GET` route with no parameter in its path for its page, as a visitor with no cookie would, and keeps the bundle of what each page rendered *(since 0.9.4)*: a started server looks a page's bundle up by the components the page rendered, so the first visit to those pages after a start compiles nothing (before, a page with one component inside another compiled its bundle again at its first visit after every start, in each instance). A build therefore runs those routes' code once, with the program's `.env` and its database; a route declared `route writes GET` is not asked, a route that answers with a server error is named in the build's output and its bundle is compiled at its first visit as before, a route that never answers holds the build, and `--no-pages` asks none. It also packs everything reachable into one executable with `--binary` (`.quillo/native/`, confirmed `.qwe` files, and static assets, never `.env*` or `writes` folders), whose starts do not repeat the check made as it was built, but under `--secure` or a `quillo.policy` *(since 0.9.9)*; it builds no Rust file that the program's `quillo.confirmed` does not have at its SHA-256, and nothing under a policy's `build = false`. `fix` and `classes` take a program and no options; `quillo docs --mcp` prints what an AI client is told, `server/discover` on stdio and over HTTP and `tools/list`, as JSON (a program with no tools is refused).

## Settings and the environment

The `.env` beside the program is read into its environment as it starts: `KEY=value`
lines (`export` allowed, `#` for comments, and ` #` ends a bare value, so `KEY= # set me`
is `""` while `KEY=#fff` is `#fff`; values in `"..."`
take `\n`, `\t`, `\"` and `\\`, and `'...'` is as written; a quoted value goes on to its
closing quote across lines, as a PEM key does, and a quote never closed skips its own line
only; a byte-order mark at the start is skipped;
a key is letters, digits and `_`, and a line that is not `KEY=value`, or whose value holds
a NUL byte, is skipped and said
at the start: `quillo: .env:3: not KEY=value, skipped`), for `env("API_KEY")` and for Quillo's own
settings (`PORT`, `QUILLO_SECRET`). Only a `.env` that is not there (or a folder of that
name) is nothing: one that cannot be read, is not UTF-8, or is a link to nothing stops
the start with exit 2, saying where and the ways out (``quillo: cannot read .env: it is not
UTF-8 text: byte 0xE9 at line 1, column 9 (save it as UTF-8); to start without it, remove
it or give `--env-file /dev/null` ``), as a missing `--env-file` does, and a service's own
`.env` stops its load the same way. A variable the environment already has wins, so a
`.env` left on a server cannot override what production sets. A program started with
[`--reload`](#options-of-quillo-run) or [`--watch`](#options-of-quillo-run) is loaded again when this file
changes *(since 0.9.7)*, and `env(...)` gives what it says now, so a database declared as `database
analytics = env("ANALYTICS_URL")` moves with its URL (see [Several databases](#standard-library-several-databases)); one that
cannot be read keeps the version served. A line taken out keeps the value it had, and Quillo's own
settings (`PORT`, `QUILLO_SECRET`) are read as it starts only. Another file is
named when the program starts: `quillo run main.qwe --env-file /etc/shop/prod.env`. A service reads the `.env` beside its own file as
well, in one process and under [`--split`](#options-of-quillo-run) alike: its values come before the app's file's
(the app's reach it too), and after the environment's. Keep `.env` out of version
control.

Under a provider's policy *(since 0.8.11)*, what the host sets comes first: a policy's `[env]
set` is what `env()` gives, whatever any `.env` (a `--split` service's own too) or the shell
says, and a `.env` may not set the
variables that steer Quillo, its builds or its policy (`QUILLO_POLICY*`, `QUILLO_HOST*`,
`LD_*`, `DYLD_*`, `CARGO*`, `RUSTC*`, `RUSTUP_*`, `RUSTFLAGS`, `RUSTDOCFLAGS`,
`QUILLO_NATIVE_CACHE`, `XDG_CACHE_HOME`, `HOME`, `TMPDIR`, `TMP`, `TEMP`, `PATH`, `USER`):
one that does stops the start, naming the line. `QUILLO_POLICY_PATH` is never taken from a
`.env`, with a host layer or without.

Everything Quillo reads from the environment:

| Variable | |
|---|---|
| `PORT` | the port, when [`--port`](#options-of-quillo-run) is not given; an absolute path is a Unix socket to listen on, as [`--listen unix:`](#options-of-quillo-run) |
| `QUILLO_SECRET` | signs sessions (see [Cookies and sessions](#cookies-and-sessions)), and gives the push key of [notifications](#notifications); without it, a key made at start |
| `QUILLO_QUERY_STATS` *(since 0.7)* | `1`: query stats on from the start, as [`--query-stats`](#options-of-quillo-run) |
| `QUILLO_HEALTH_TOKEN` *(since 0.7)* | lets a request with `Authorization: Bearer <it>` see each statement's query stats and switch them on or off; 16 characters at least |
| `QUILLO_DB` | the database when the program does not call `db.open`; without it, SQLite in memory, gone at restart |
| `QUILLO_SYSTEM_DB` | where Quillo's own tables go with a database per tenant (see [Quillo's own tables](#standard-library-quillos-own-tables)) |
| `QUILLO_SERVICE_SECRET`, `QUILLO_SERVICE_<NAME>` | signs calls between services (several, comma-separated: the first signs, any is taken); where service NAME runs (see [Services](#services)) |
| `QUILLO_SERVICE_SECRET_PREVIOUS` *(since 0.7)* | a secret still taken while `QUILLO_SERVICE_SECRET` is changed (see [Authentication between services](#authentication-between-services)) |
| `QUILLO_SERVICE_KEY` *(since 0.7)* | a service's own key: a copy joins with it, and it proves the copy is that service (see [Copies that join](#copies-that-join)) |
| `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY` *(since 0.7)* | the proxy `http.*` calls go through, and the hosts that do not (see [HTTP client](#http-client)) |
| `LIMER_ADMIN_SECRET` | for [`--register`](#options-of-quillo-run) (see [Several servers](#several-servers)) |
| `QUILLO_NATIVE_CACHE`, `CARGO` | where `.qwer` files are built, and with what (see [Rust](#rust)) |
| `QUILLO_POLICY_PATH` *(since 0.8.11)* | a provider's policy files, a list as `PATH` is (`:`, `;` on Windows), read after `/etc/quillo/policy.toml` and its `policy.d/` (see [The policy](#the-policy)); never read from a `.env` |
| `QUILLO_ENV_FROM_FILE` | not a setting: Quillo's own note to the services [`--split`](#options-of-quillo-run) starts, of the names the app's `.env` gave, so a service's own `.env` comes first for those. Set anywhere else it is ignored and removed *(since 0.8.11: any process believed it, so a `.env` replaced the variables it named)*; it is never believed for a `QUILLO_POLICY*` name nor over what a policy's `[env] set` forces, and a `--with` command gets none |
| `PUBLIC_...` | any such variable may be read in a component (see [What the browser can reach](#what-the-browser-can-reach)) |
| `QUILLO_PUSH_LOCAL` | `1`: `notification.send` may post to a push service on this machine over plain http, for tests that play one (see [Notifications](#notifications)) |
| `QUILLO_CHROME`, `QUILLO_TEST_PG_BIN`, `QUILLO_TEST_MYSQL_BIN`, `QUILLO_TEST_LOG`, `LIMER` | `cargo test`: where Chrome, PostgreSQL, MariaDB and limer are; show the test servers' output |

The one other configuration is the policy, which only takes away: `/etc/quillo/policy.toml`
and the host's other layers, [`--policy FILE`](#options-of-quillo-run) and `quillo.policy`
beside the program (see [The policy](#the-policy)); and, since 0.8.11, `quillo.confirmed`
beside the program, what its files were confirmed to reach (see [What a program
reaches](#what-a-program-reaches)).
`HOST` is not read ([`--host`](#options-of-quillo-run) is), and `RUST_LOG`
and `NO_COLOR` do nothing. The program's paths (`use`, `db.open`, `read_file`, `.env`,
`quillo.policy`, `quillo-system.db`, `.quillo/native`) count from the program file's folder, whatever
folder `quillo` was started in.

## Desktop apps

`quillo app` runs a program in a native window instead of a browser tab: the
platform's own web view (WebKit on macOS and Linux, WebView2 on Windows) shows
its pages, and closing the window ends the program. It is built only on request:

```sh
cargo build --release --features app      # Linux also needs libwebkit2gtk-4.1-dev and libgtk-3-dev
./target/release/quillo app app/main.qwe --watch
```

The release downloads are built without it. It takes the [options of `run`](#options-of-quillo-run) except
[`--host`](#options-of-quillo-run), [`--register`](#options-of-quillo-run) and [`--service`](#options-of-quillo-run), reads the `.env` beside the program (or
[`--env-file`](#options-of-quillo-run)) as `run` does, keeps [`--with`](#options-of-quillo-run) commands going until the window closes, and
takes [`--open PATH`](#other-commands), the page the window opens on
(`quillo app main.qwe --open /admin`; `/` by default). The program runs in the window's process with no
HTTP server: nothing listens, and nothing else on the machine can reach it. The window
asks for its pages through a scheme of its own, `quillo://app/` (`https://quillo.localhost/`
on Windows), and the program answers each request as a server would, so routes,
sessions, `server fn`s, uploads and live data work as in a browser (Phone apps, below,
says what differs). One answer differs in every app, this window and a phone's alike: the
program never answers `304`. A file or a route's own `etag` that the web view already holds
is sent whole, as nothing is on a network for a `304` to save and an Android app cannot be
handed one (it stopped on the second page that linked a stylesheet); `If-None-Match` and
`If-Modified-Since` do not reach the program there. A route's own `3xx` with no `Location`
(`respond(304, "")`) is answered as a `500`, its reason in the log and, under `--watch`, on
the page *(since 0.9.0)*. The origin is the same at every launch, so what a page keeps in
`localStorage` and IndexedDB is there at the next one. The web view
keeps no cookies for the scheme, so the program's are kept for it in
`.quillo/app-cookies.json` beside the program, and its session key in
`.quillo/.quillo-secret` unless `QUILLO_SECRET` is set: someone signed in stays signed in
from one launch to the next. [`--port`](#options-of-quillo-run) and [`--listen`](#options-of-quillo-run) are refused, as there is no socket to give them to. Links to other sites open in the
system's browser. Only macOS has run this way; Windows and Linux take the same code
through wry, not yet run.

Editor support: [quillolang/editors](https://github.com/quillolang/editors) has a VS Code extension (highlighting,
diagnostics as you type, quick fixes, hover, go to definition, completion, outline, snippets,
end tags added as you type a start tag's `>` or `</`, and a debugger: see [Debugging](#debugging)),
which Cursor, Windsurf and VSCodium take as its `.vsix` (or from Open VSX, once a release is
published there). The same repository has a plugin for the JetBrains IDEs and Android Studio,
an extension for Zed, and support for Neovim, Helix, Emacs, Sublime Text and Vim, with Eclipse
and Visual Studio set up by hand. All but Visual Studio run `quillo lsp`, and all but Visual
Studio, Sublime Text and Vim `quillo dap`. Zed, Neovim, Helix and Emacs highlight
with tree-sitter-quillo, a tree-sitter grammar in the same repository; documentation sites can
use its Shiki, highlight.js and Prism definitions.
An element left open is reported at its start tag (`` `<li>` is never closed: add `</li>` before
`</ul>` on line 5 ``), with a quick fix that adds the end tag there. A class in markup
(`<span.chip>`, `class="chip"`) goes to its rules with Go to Definition, in `css(...)`, a
component's `style` or the CSS files under `public/`, and hover shows them; those classes
are offered after `<span.` and in `class="`. Find All References lists a class's rules and
the markup that writes it, from either side, and Rename renames it in both (a class put
together, `card-${size}`, is left as it is). A class no sheet has a rule for is marked: a
warning when a rule's class is close to it (`` no style sheet has a rule for `.chiip` (did
you mean `chip`?) ``, which `quillo check` says too), else a faint hint, as markup often
carries classes for its own sake. Neither is told when the program has no sheets of its
own or links one from another site. On a `use` line, the path goes to its file and
completes to the program's files, and the names taken from a `.qwer` file go to their
Rust functions, show their signatures (under the name after `as`) and complete to the
file's functions. Inside a call, as `(` and `,` are typed and with Ctrl+Space, it shows the
parameters, the current one marked, and a line about the function: a builtin's own, a `.qwer`
function's `///` comment, or the `//` comment above your function. Completion offers the
variables in scope at the cursor first, `mcp` after `fn `, `server fn ` and `service `, and
`offline` after `route ` and `routes `; hover on a tag says what it does (what a tool is, what
is kept for offline), and the outline shows tools. After `document.`, `URL.`, a chain of them
(`document.body.style.`) or a `let` that holds one of the page's values, completion offers the
members the browser has *(since 0.9.4)*, each with the interface it is written in and what it
gives, and hover on one says the same and names the browsers that do not have it. It runs the `quillo` it finds (its `quillo.path`
setting, the workspace's `target/release`, then the `PATH`), so stale errors on code the
build accepts come from an old binary: `quillo --version` names the commit, and
`scripts/doctor.sh` points out an old one. Other editors can run `quillo lsp` (hover,
go to definition (of names, and of classes to their CSS rules), references and rename
of classes (also from the CSS files under `public/`, when the client sends them), document symbols,
completion after `.`, `<`, `</` and `@` (and of classes after `<tag.` and in `class="`), diagnostics on
open, change and save, quick fixes as code actions, and `quillo/closeTag`: at a position
just after a start tag's `>` or after `</`, the text to insert there, or null; `initializationOptions: { "strictNull": true }` for the extra
warnings) and `quillo dap` directly. The language server reads the editor's text, not the
file on disk, and says diagnostics under every URI a file is open by, so a project opened
through a link gets them; it reads headers in any case (`content-length`), answers
`-32002` to a request before `initialize`, `-32600` after `shutdown`, and `-32700` to a
body that is not JSON.
