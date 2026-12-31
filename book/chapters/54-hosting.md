# Hosting

Production is one process: `quillo run main.qwe` behind a proxy (or direct `--https`), with `QUILLO_SECRET` and a persistent database.

```sh
quillo build main.qwe --binary -o myapp     # optional: single self-contained binary
QUILLO_SECRET=$(openssl rand -base64 32) \
  quillo run main.qwe --port 8080 --trust-proxy 127.0.0.1 --secure --log json
```

## What the server needs

| | |
|---|---|
| **The `quillo` binary** | One stripped file (~32 MB on macOS, smaller without optional features), nothing else: SQLite and the time zone database are built in (the system's copy of the zones is read first, and the built-in one for a name it leaves out, so `US/Pacific` and `EST` work on Ubuntu 24.04, which moved them to its tzdata-legacy package), and TLS is rustls, not OpenSSL. The Linux release builds from 0.7.0 on are linked against glibc 2.17, so they start on CentOS 7, CloudLinux 7 and 8, AlmaLinux 8 and anything newer (0.6.0's need glibc 2.35). They are glibc builds, not static ones, since a plugin is a library the binary loads. Build it on (or for) the same system and CPU as the server: a Linux binary built on a newer distribution than the server's may not start there. You can also pack an app and its prebuilt assets into a single executable with `quillo build main.qwe --binary` *(since 0.8.21)* |
| **The program's files** | `main.qwe` and the files it uses, `migrations/`, `public/` |
| **Rust files, built** | A program with [`.qwer` files](#rust) builds them the first time it starts, which needs Rust. Run `quillo build main.qwe` beforehand on the same kind of machine, and deploy `.quillo/` with the program: `.quillo/native/` and `.quillo/plugins.lock`, each library's SHA-256. The server then needs no Rust. With `--no-build` it never builds: a library the lock does not name is refused rather than built again. Cargo runs what is in Quillo's build cache (`~/.cache/quillo/native`, or `QUILLO_NATIVE_CACHE`), so a server that builds keeps it to the account alone *(since 0.8.7)*: each of its folders is made 700, and a folder above it that other users can write in (a home with group write, say) is refused, with the `chmod go-w` to run |
| **A long-running process** | Any VPS, cloud VM or container service. On shared hosting with `mod_fcgid` (cPanel), the web server starts it: see [Shared hosting](#shared-hosting). Hosting that runs only PHP cannot run it; see [static hosting](#static-hosting) |

Quillo needs no Node, no package install and no build step on the server.

## Running it

```sh
quillo run main.qwe --port 8080 --log json
```

The words after the program's file are options of `quillo run`, given when the program
is started. The table has the ones that matter in production; [the
options](#running-quillo) lists every one, `--watch` and `--split` included.

| Option | In production |
|---|---|
| `--port N` | the port, 0 to 65535 (default `$PORT`, then 8080); 0 takes any free port |
| `--listen unix:PATH` | a Unix socket instead of a TCP port, for a web server on the same machine: mode 0600 (`--socket-mode 660` for the web server's group), removed when the server stops, at most 100 bytes. Give `--trust-proxy 127.0.0.1` with it |
| `--no-build` | never build a `.qwer` file on the server: load only what `quillo build` made |
| `--policy FILE` | narrow what the program may do (see [the policy](#the-policy)) |
| `--host H` | the address to listen on. The default, `127.0.0.1`, takes connections from this machine only, which is right behind a proxy on the same machine; `localhost` is 127.0.0.1 too. On 127.0.0.1 the server takes `[::1]` at the same port as well, still this machine only, so a proxy or browser that dials `localhost` over IPv6 is answered at once *(since 0.8.27)*. `0.0.0.0` in a container |
| `--instances N` | the program N times over, a core each (see [several cores](#several-cores-several-servers)) |
| `--log json` | a JSON line per request, for log collectors |
| `--reload` | reload when the program's files change, without dropping requests (see [new versions](#new-versions)); with `--instances`, each instance loads the change, and `--split` passes it to its services |
| `--max-body 50MB` | the largest request body (default 10 MiB): raise it for big uploads. Past its first 30 s a body must keep coming at 1 KiB/s *(since 0.7)*, and one that sends nothing for 30 s is answered `408`, with a line in the log. A gzipped body (`Content-Encoding: gzip`) is decoded, and the limit counts what it decodes to; it may decode to no more than 100 times what was sent, plus 64 KB (and never past `--max-body`), else `413` *(since 0.8.9: 10 KB sent could carry 10 MB to the route)* |
| `--max-memory 512MB` | no one value a request makes (a text, a list, a body or file read, a fetched answer) may be bigger: a request that would make one ends with a 500 and a line in the log, while the others go on; at least `64KB`, and unset, nothing is checked *(since 0.8.7)*. A visitor's JSON (`request.json`, a form's JSON, a `server fn`'s arguments, a channel message over 1 KiB) is counted as it is made, each text, list and map at its size, so a small body that would make many empty lists stops at the limit *(since 0.8.9: it was counted in values, at least 1,000,000 whatever the limit)* |
| `--max-bodies 2GB` | the request bodies held at once, all told, from when a body begins to arrive until its request ends (default: a quarter of the machine's memory, at least 256 MB). Past it an upload waits to be read: an HTTP/1.1 connection is not read, an HTTP/2 or HTTP/3 stream is given no more room to send, and one client (an address, or an IPv6 /64) may hold an eighth of it. The memory bodies take stays within about one and a half times it (a body is copied once while less than half is held). One HTTP/2 connection may have 3 bodies waiting (HTTP/3: 7); one more is refused as not taken, which a browser sends again by itself. `quillo_request_body_bytes` on `/_quillo/metrics` shows what is held *(since 0.8.26: before, `--max-memory 64MB` let 100 uploads hold 1.4 GB, and one HTTP/2 connection 2.5 GB)* |
| `--max-connections N` | connections open at once (default: what the file descriptors allow, less 4,608); past it one more is closed as it comes *(since 0.7)*. HTTP/2 connections, on a plain port or over TLS, count for as long as they are open, a TLS connection from before its handshake, and an HTTP/3 one from the end of its QUIC handshake, when its address is proven *(since 0.8.26: before, none of these was counted, and any number got in)* |
| `--connections-per-client N` | connections one client (an address, or an IPv6 /64) may hold open (default 512), counted as `--max-connections` counts them; this machine and `--trust-proxy`'s proxies are not held to it *(since 0.7)* |
| `--base /shop` | when the program is served under a path rather than at the root: its links, redirects, scripts and cookies carry the prefix, and the proxy strips it from requests (Quillo routes the path it is given) |
| `--https` | serve HTTPS directly (TLS 1.2/1.3, HTTP/2 ALPN, HTTP/1.1, and HTTP/3 over QUIC with `Alt-Svc`) with `--tls-cert cert.pem --tls-key key.pem` (`--http3`, `--h3-port N`, `--no-http3` configure HTTP/3) |
| `--tls-min 1.3`, `--post-quantum require` *(since 0.8.30)* | with `--https`: refuse TLS 1.2; refuse a client that does not offer the post-quantum key exchange `X25519MLKEM768` (it is preferred without the option) |
| `--sandbox` *(since 0.9.2)* | on Linux: the kernel holds the whole process, Rust plugins too, to the files, TCP ports and programs the policy and `quillo.confirmed` name (see [Held by the system](#held-by-the-system---sandbox)) |
| `--secure` *(since 0.8.30)* | hold the program to Quillo's security checks: each security warning of `quillo check` is an error, a weak start is refused (a short or missing `QUILLO_SECRET`, plain HTTP that others can reach, among others), and a request that reaches `idempotent` with no key is answered 400; `--https` takes TLS 1.3 only. `[run] secure = true` in `quillo.policy` says the same, and `quillo new` writes it |
| `--http3` | also serve HTTP/3 over QUIC on UDP (same port as `--port`, or `--h3-port N`) alongside TLS |
| `--h3-port N` | bind HTTP/3 QUIC to a separate UDP port (useful when WebTransport uses `--port` / `--wt-port`) |
| `--no-http3` | with `--https`, disable the HTTP/3 QUIC UDP listener |
| `--metrics` | answer `/_quillo/metrics` (keep it private: see below) |

A program learns where it listens from `platform().server`: `{ host, port, url, base }`,
with the port it got under `--port 0`, and a `url` this machine can reach (`0.0.0.0`
becomes `127.0.0.1`). It is null in a script and while the program loads.

```quillo
route GET /about {
    let s = platform().server
    <p>Listening at {s.url}{s.base}</p>
}
```

Never `--watch` in production (`quillo run main.qwe --watch` is for your own machine,
reloading the program as it is edited): it shows errors on pages, refreshes them, and leaves
`Secure` off cookies, since it expects plain HTTP on your own machine. Under `--watch` the
server answers only `localhost`, addresses and the names `--allowed-hosts` gives
(`myapp.test`, `.dev.test` for its subdomains too), and `421` to any other name *(since
0.7)*: a page elsewhere whose name was made to point at your machine (DNS rebinding)
cannot call it.

## Environment

| Variable | What for |
|---|---|
| `QUILLO_SECRET` | the key that signs sessions. **Set it**: without it a key is made at start, and every restart signs everyone out. A long random string (`crypto.token()` makes one), the same on every server |
| `PORT` | the port, when `--port` is not given |
| `DATABASE_URL`, or any name | read with `env("DATABASE_URL")` in the program |
| `QUILLO_DB` | the database when the program does not call `db.open` |
| `QUILLO_SYSTEM_DB` | where Quillo keeps its own tables when each tenant has a database |
| `QUILLO_SERVICE_SECRET` | signs calls between [services](#microservices) split across servers: the same on all of them; `new,old` (or `QUILLO_SERVICE_SECRET_PREVIOUS`) while it is rotated: the first signs, any is taken |
| `QUILLO_SERVICE_KEY` | a service's own key, which a copy joins the app with and which proves it is that service (see [authentication between services](#microservices-authentication-between-services)) |
| `QUILLO_SERVICE_<NAME>` | where service NAME runs, as `quillo run main.qwe --service-url NAME=URL` says |
| `LIMER_ADMIN_SECRET` | for `quillo run main.qwe --register URL`, joining limer's pool |
| `PUBLIC_...` | variables components may read, written into the pages' scripts |

Keep them out of the program's files: in the service manager's environment file, or the
container platform's secrets. `quillo run` also reads a `.env` beside the program (or the file
`quillo run main.qwe --env-file prod.env` names), handy on your own machine; a variable the environment has wins over it,
so a `.env` left on a server cannot override production's. Under `--reload` and `--watch` a change of
the file loads the program again with its new values *(since 0.9.7)*. Only a `.env` that is not
there is nothing: one that cannot be read, is not UTF-8, or is a link to nothing stops
the start with exit 2, saying where and the ways out (save it as UTF-8, remove it, or
give `--env-file /dev/null`). A line that is not `KEY=value` is skipped and said at the
start; `KEY= # set me` is `""`, while `KEY=#fff` is `#fff`. The one other
configuration is a policy, which only takes away: `/etc/quillo/policy.toml`,
`--policy FILE` and `quillo.policy` beside the program (see [the
policy](#the-policy)).

## The database

```quillo
db.open("data/app.db") | unwrap         // SQLite, in a folder that lasts
db.open(env("DATABASE_URL")) | unwrap   // PostgreSQL or MySQL
db.migrate("migrations")
```

- **End `db.open` with `| unwrap`.** When a database cannot be opened, `db.open` gives an
  error value and the program goes on with SQLite in memory, empty: fine while trying
  things out, a loss of data in production. With `unwrap`, the program stops and says why.
  A program that never calls `db.open` (and has no `QUILLO_DB`) is on SQLite in memory
  too, and loses it all at each restart.
- **SQLite lives in a file**, so it must be on a disk that outlasts the process: a
  volume, in a container. The folder must exist (`mkdir -p data`); a path is counted from
  the main file's folder.
- **Back SQLite up with its own command**, not by copying the file while it runs:
  `sqlite3 data/app.db ".backup backup.db"`.
- **Migrations** run when the program starts, each once, in order.
- `:memory:` is one database per instance: with `--instances`, use a file or PostgreSQL.

## HTTPS: built in, or a proxy in front

Quillo can serve HTTPS directly with `--https` (TLS 1.2/1.3 via `rustls`, HTTP/2 via `h2` ALPN, HTTP/1.1 fallback, and HTTP/3 over QUIC on UDP with `Alt-Svc`):

```sh
# Production HTTPS + HTTP/2 (ALPN) + HTTP/3 over QUIC
quillo run main.qwe --host 0.0.0.0 --port 443 \
  --https --tls-cert /etc/letsencrypt/live/example.com/fullchain.pem \
  --tls-key /etc/letsencrypt/live/example.com/privkey.pem

# Local HTTPS + HTTP/3 with an auto-generated dev certificate
quillo run main.qwe --watch --https

# Dedicated HTTP/3 UDP port alongside WebTransport on 443
quillo run main.qwe --https --tls-cert cert.pem --tls-key key.pem --h3-port 8443
```

Plain TCP also accepts HTTP/2 prior knowledge (`h2c`) alongside HTTP/1.1 and HTTP/1.0 (for legacy clients). Routes see the negotiated wire version in `request.protocol` (`"HTTP/1.1"`, `"HTTP/2.0"`, `"HTTP/3.0"`) and scheme in `request.scheme` (`"http"` or `"https"`), and can attach HTTP/2 & HTTP/3 trailers or speak explicit protocols with `http.*`:

```quillo noexec
route GET /proto = { protocol: request.protocol, scheme: request.scheme }

route GET /digest = respond(200, "payload\n", {
    "content-type": "text/plain; charset=utf-8",
    trailers: { "x-checksum": "abc123", "x-done": "yes" },
})

route GET /stream-digest = stream((send) => {
    send("part-1\n")
    send("part-2\n", { trailers: { "x-stream-end": "ok" } })
})

// Outbound HTTP/1.1, HTTP/2 (ALPN or h2c), HTTP/3, gRPC-over-H2, and trailers:
fn check_upstreams() with http {
    let h1  = http.get("https://api.example.com/v1", {}, { http: "1" })
    let h2  = http.get("https://api.example.com/v1", {}, { http: "2", ca: "ca.pem" })
    let h3  = http.get("https://api.example.com/v1", {}, { http: "3", ca: "ca.pem" })
    let h2c = http.post("http://127.0.0.1:50051/pkg.Svc/Call", frame_bytes, {
        "content-type": "application/grpc",
        te: "trailers",
    }, { http: "h2c" })
    { h1: h1.status, h2_tr: h2.trailers, h3_tr: h3.trailers, grpc_status: h2c.trailers["grpc-status"] }
}
```

When running behind a reverse proxy instead, the proxy gets the certificate, answers HTTPS, and passes requests on. Session cookies are `Secure` and named `__Host-quillo_session` (unless `--watch`), so the site must be served over HTTPS (directly with `--https` or behind a proxy): a browser sends them to `http://localhost`, but `curl` and other cookie jars do not, so test those under `--watch`, `--https`, or through the proxy.

With [Caddy](https://caddyserver.com), which gets and renews the certificate itself and
passes WebSockets as they are:

```
example.com {
    reverse_proxy 127.0.0.1:8080
}
```

With nginx, add what WebSockets need (live data and channels use them) and the host name
(tenants are told apart by it):

```
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}

server {
    listen 443 ssl;
    server_name example.com;
    ssl_certificate     /etc/letsencrypt/live/example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/example.com/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_read_timeout 1h;
    }
}
```

- **The visitor's address.** Behind a proxy, `request.ip` is the proxy's, and every
  visitor counts as one: only 256 pages then get live updates. `--trust-proxy 127.0.0.1`
  names the proxy, and `request.ip` and each client's limits are the visitor's, from the
  `X-Forwarded-For` it adds. It is read from no other address, as a client can write it;
  a proxy named as `127.0.0.1` is trusted over `[::1]` too, where one that dials `localhost`
  arrives *(since 0.8.27)*.
- **Who the proxy says the visitor is.** A proxy that checks a client certificate, or signs
  people in with Kerberos, says who in a header: `--client-cert-header NAME` and
  `--user-header NAME` read it as `request.client_cert` and `request.remote_user`, only on
  a request from an address `--trust-proxy` names, and the program does not start with
  either and without `--trust-proxy` *(since 0.8.9)*. See [Client certificates and
  Kerberos](#client-certificates-and-kerberos).
- **The scheme.** The same goes for `X-Forwarded-Proto` *(since 0.8.7: anyone's decided
  `delete_cookie`'s `Secure` and a push subscription's origin)*: from a proxy
  `--trust-proxy` names, it is the request's scheme, so a form's `Origin` is compared with
  it (`http://` and `https://` of one host are two sites), a deleted cookie is `Secure`,
  and a [notification](#possible-or-not) opens the https address. From another address it is
  ignored, and the first time it would have counted the log says so once:

  ```text
  quillo: a request came with X-Forwarded-Proto from 127.0.0.1, which --trust-proxy does not name: if that address is your proxy, --trust-proxy 127.0.0.1; if not, a visitor sent it and it is ignored
  ```

  Quillo sends no `Strict-Transport-Security` itself, as it serves plain HTTP: the proxy
  that serves HTTPS sends it, or the program does, with
  `site_headers({ "strict-transport-security": "max-age=31536000" })`.
- **Caching at the proxy or a CDN.** A page made from who the visitor is (it called
  `session()` or `cookie()`, set a cookie, or read a header of the request or its `ip`) is
  sent with `Cache-Control: private` and `Vary: Cookie`, so a shared cache does not give one
  visitor's page to another. That holds whatever the route said *(since 0.8.6: its own
  `cache-control` went as it was)*: `public`, `s-maxage` or a time, from `respond`, `file`'s
  `cache` or a `site_headers` rule, is sent as `private`, the time kept for the visitor's
  browser, and `CDN-Cache-Control`, `Surrogate-Control` and the like are left out, as a CDN
  reads them first. Cloudflare ignores `Vary` and keeps a `.pdf` or a `.png` with no rule of
  its own, so this is what keeps one visitor's file from the next. A `cache-control: null`
  sends none at all. Every HTML page gets
  `X-Frame-Options: SAMEORIGIN`, unless the route sets one, or a
  `Content-Security-Policy` with `frame-ancestors`.
- **Headers for the whole site.** `site_headers`, at the top of the program, sets
  headers on every answer that does not set them itself, or on those under a path; a
  longer path's rule wins, and a null takes away one Quillo sends:

```quillo
site_headers({ "content-security-policy": "default-src 'self'" })
site_headers("/embed", { "x-frame-options": null })
```

  A policy like this one needs nothing added for Quillo's own scripts *(since 0.8.6: it
  stopped every component)*: they are named by their hashes in it, and the islands' style
  is a hashed rule. The rules reach the answers of a program it mounts, and of a service it
  serves under a prefix, below their own rules *(since 0.8.9: a program's CSP, HSTS and
  `Referrer-Policy` never reached `/shop/*` or a service's pages)*.

- **What `site_headers` takes.** Names are checked and values are one line.
  `content-length`, `transfer-encoding`, `connection`, `set-cookie` and `content-type`
  are refused, and so is a `location` that is a `javascript:`, `vbscript:` or `data:`
  URL.
- **WebTransport and HTTP/3** both run over UDP, which reverse proxies usually do not pass.
  Open the UDP port, the HTTP port's number unless `--wt-port 4433` or `--h3-port 4433`
  says another, to the server itself: `--tls-cert cert.pem --tls-key key.pem` supplies the
  certificate (and `--https` enables HTTP/3 on UDP alongside TLS TCP unless `--no-http3`,
  moving WebTransport to the next free UDP port automatically unless `--wt-port` or
  `--h3-port` sets them separately). Otherwise pages use a
  WebSocket, which works through the proxy; `quillo run main.qwe --no-wt` turns
  WebTransport off.

## Post-quantum *(since 0.8.30)*

Traffic recorded today can be read once a large quantum computer exists, if its key
exchange was a classical one. Where Quillo ends TLS (`--https`: HTTP/1.1, HTTP/2, HTTP/3
and WebTransport), it prefers the hybrid key exchange `X25519MLKEM768`, which current
browsers offer, and takes a classical one from a client that does not. `request.tls`
says what a connection got (`{ version, group, cipher }`), the metric
`quillo_tls_handshakes_total` counts them, and `--post-quantum require` refuses the rest
once that count says nobody is left out. Outbound connections (`http.get`, calls between
services, PostgreSQL and MySQL over TLS) offer the hybrid first too.

Behind a proxy, the visitor's handshake is the proxy's: check there that it offers
`X25519MLKEM768`; `request.tls` is `null`, because Quillo does not see it. The floor is
the proxy's to hold too: `--tls-min` and `--post-quantum` say nothing of a handshake
Quillo never sees. In [limer](https://github.com/limer-sh/limer) (built from its `main`
of 2026-12-16 or later) a site's own block says it, and `limer validate` checks that a
client could still connect:

```
example.com {
    tls {
        protocols tls1.3
        curves x25519mlkem768
    }
    reverse_proxy 127.0.0.1:8080
}
```

On the way out *(since 0.9.4)*, an `http.*` call takes `tls_min: "1.3"` and
`post_quantum: "require"`, its answer says what its connection settled on (`tls`), a
database URL takes the same two words (`?tls_min=1.3`, and `post_quantum=require` for
PostgreSQL), and under
`--secure` every call out and every database link is on TLS 1.3 unless it says
`tls_min: "1.2"` itself. See [HTTP client](#http-client) and
[TLS to the database](#tls-to-the-database).
[Cryptography](#cryptography) in the guide lists every door, what it uses and
where it stands.

What your own program encrypts or signs with a *public* key is yours to move. The catalog
has the post-quantum forms as plugins: [Post-quantum HPKE](https://quillolang.org/plugins/hpke_pq/) seals to a
public key on X-Wing (X25519 with ML-KEM-768), [ML-KEM](https://quillolang.org/plugins/ml_kem/) agrees a secret,
[ML-DSA](https://quillolang.org/plugins/ml_dsa/) and [SLH-DSA](https://quillolang.org/plugins/slh_dsa/) sign, and
[Hybrid signatures](https://quillolang.org/plugins/hybrid_sign/) sign with Ed25519 and ML-DSA-65 together, taken
only when both check. Each page names its crates; none of the post-quantum crates has had
an independent audit yet, which is why the hybrid forms are the ones to start with.

## Keeping it running

With systemd, `/etc/systemd/system/app.service`:

```
[Unit]
Description=My Quillo app
After=network.target

[Service]
User=quillo
WorkingDirectory=/srv/app
ExecStart=/usr/local/bin/quillo run main.qwe --port 8080 --log json --drain 60s
EnvironmentFile=/etc/quillo/app.env
Restart=on-failure
TimeoutStopSec=75

# What it may touch: the system read-only, two folders written, a /tmp of its own.
NoNewPrivileges=yes
ProtectSystem=strict
ReadWritePaths=/srv/app/data /srv/app/.quillo
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
# Nothing of the kernel's: its settings, modules, log, clock, control groups.
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
# No privilege to use or to gain.
CapabilityBoundingSet=
RestrictNamespaces=yes
RestrictSUIDSGID=yes
RestrictRealtime=yes
LockPersonality=yes
# The networks it speaks on, and the system calls a server makes.
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources @mount @debug @module @raw-io @reboot @swap @obsolete @keyring io_uring_setup io_uring_enter io_uring_register
SystemCallErrorNumber=EPERM

[Install]
WantedBy=multi-user.target
```

`/etc/quillo/app.env` holds the environment (`QUILLO_SECRET=...`), readable by root only
(`chmod 600`). Then `systemctl enable --now app` starts it now and at every boot, and
`journalctl -u app -f` follows its log.

The lines after `TimeoutStopSec` are systemd's own sandbox *(in this guide since 0.9.2)*:
set up before Quillo starts, at no cost to a request, and each can be left out. A Quillo
server runs under all of them (measured on systemd 257, with a SQLite database, files and
compiled functions): `systemd-analyze security app` gives the unit 9.2 (UNSAFE) without
them and 1.5 (OK) with them. What to adjust:

- `ReadWritePaths=` names the folders the program writes: the one its database is in
  (`data/`) and `.quillo/`. A program that writes elsewhere (uploads, a log of its own)
  needs that folder here too. The rest of the disk is read-only to it, and `/home` and
  `/root` are not there at all.
- `CapabilityBoundingSet=` is empty, so the process cannot listen below port 1024: it
  listens on 8080 behind the proxy, as above.
- `SystemCallFilter=` allows what services use and takes away the calls an escape makes
  (mounting, tracing another process, loading a module, `io_uring`), answered `EPERM`.

What these lines do not hold: a Rust plugin may still start a program from `/usr/bin`
(read-only is still runnable) and connect to any machine. That is what
[`--sandbox`](#held-by-the-system---sandbox) is for *(since 0.9.2)*: add it to
`ExecStart`, and the kernel holds the process to the files, ports and programs the policy
and `quillo.confirmed` name. It works inside this unit (measured), and the two add up.
*Since 0.9.3* `quillo.confirmed` names each port with its host (`db.example:5432`,
`api.example:8443`; a host alone is the web's ports, 80 and 443), and the kernel lets the
process connect to those ports only: a file written by an earlier Quillo needs one
`quillo confirm` where the program reaches a database server or a port that is not the
web's, and `quillo check` names each one. With no policy that names effects, `--sandbox`
lets a start run a program or connect to a port of its own choosing only where a Rust
plugin's `effects:` line says so.

One more line many hardening guides ask for is `MemoryDenyWriteExecute=yes`. It refuses
memory that is written and then run, which is what the JIT makes. Under it Quillo turns
the JIT off at the first refusal and says so once in the log *(since 0.9.2)*; pages, the
database and text are as fast as before, and numeric functions and loops run in the
interpreter (a recursive `fib` about 60 times slower). Add it where the program computes
little, with `Environment=QUILLO_JIT=0` beside it, which says the same from the start.

On `SIGTERM` (what `systemctl stop` and `docker stop` send), Quillo stops taking
connections, answers every request in progress however long it takes, so a transaction
under way commits whole, and exits with status 0. A request still arriving 30 s after the
stop (its head, or a body not yet whole) has had no work done, and is answered `503` (`the
server is stopping`) and closed, the log saying why *(since 0.8.9: a body trickled at a
little over 1 KiB a second held the stop for as long as it kept coming)*. The service
manager gives up on its own after its time (systemd's `TimeoutStopSec`, 90 s unless set) and kills the process without a
word, so give Quillo a little less: with `--drain 60s` a request still running at 60 s is
cut off and said in the log, before `TimeoutStopSec=75` would. Services started with
`--split` stop after the app, once its requests are answered, though systemd signals every
process of the unit.

### A restart that refuses no connection

*(since 0.9.4)* Between a stop and the next start nothing listens on the port, so a proxy
in front answers 503 for as long as the program takes to start. A socket unit beside the
service's holds the port across the restart: connections made meanwhile wait in the
socket's queue, and the new start answers them. `/etc/systemd/system/app.socket`:

```
[Socket]
ListenStream=127.0.0.1:8080
ListenStream=[::1]:8080

[Install]
WantedBy=sockets.target
```

with `Requires=app.socket` and `After=app.socket` in the service's `[Unit]`, and the same
address in its `ExecStart` (`quillo run main.qwe --port 8080`). `systemctl enable --now
app.socket`, then `systemctl restart app.service` as before. Quillo takes the socket
systemd hands it as its listener, for each instance of `--instances` and over HTTPS too,
and says so at the start: `quillo: listening on the socket systemd handed over,
127.0.0.1:8080 (and [::1]:8080)`. The socket's address must be the start's, or the start
is refused with both named. Measured behind limer with its defaults: 176 answers of 503
and 502 for one restart without the socket unit, none with it, the slowest request as
long as the start. [Stopping and health](#stopping-and-health) in the guide has the rest.

## In a container

A Dockerfile that builds `quillo` from its source, then runs the program in a small image
as a user of its own, with the database on a volume:

```
FROM rust:1-bookworm AS quillo
RUN cargo install --locked --git https://github.com/quillolang/quillo quillo

FROM debian:bookworm-slim
COPY --from=quillo /usr/local/cargo/bin/quillo /usr/local/bin/quillo
RUN useradd --system --home /app quillo \
 && mkdir -p /app/data && chown quillo /app/data
WORKDIR /app
COPY app/ .
USER quillo
VOLUME /app/data
EXPOSE 8080
CMD ["quillo", "run", "main.qwe", "--host", "0.0.0.0", \
     "--port", "8080", "--log", "json", "--drain", "60s"]
```

```sh
docker build -t my-app .
docker run -d --name my-app -p 127.0.0.1:8080:8080 -v my-app-data:/app/data \
    -e QUILLO_SECRET=... --stop-timeout 75 my-app
```

The program opens its database at `data/app.db`, on the volume, so it outlasts the
container. The first build takes a few minutes (about two on a laptop); later ones reuse
the `quillo` stage while the Dockerfile's first two lines stay the same. The image is
about 170 MB, most of it Debian; `quillo` needs only the C library from it.

## New versions

- **The program's files.** With `--reload`, copying new files over the old ones reloads
  the program: requests in progress finish on the old version, later ones get the new
  one, and none is dropped. A version that fails to load or check does not replace the
  one running; the errors are in the log. With `--instances`, each instance loads the
  change, the first checking it, so a version that does not check reaches none. Copy
  all files at once (`rsync -a --delay-updates`), so it does not load half of them. A file that the
  copy has emptied and not filled yet is waited for *(since 0.9.16)*. Global variables start
  afresh; sessions, being signed cookies, stay valid.
- **A new `quillo`.** Replace the binary and restart the service. Requests in progress
  finish first; new ones are refused for the moment it takes to start again, unless a
  socket unit holds the port meanwhile *(since 0.9.4, see [A restart that refuses no
  connection](#a-restart-that-refuses-no-connection))*. With several servers behind a load balancer, restart them one at a time. A new `quillo` whose glue changed (the
  libraries' names carry its version) loads none of the libraries an older one built:
  run `quillo build main.qwe` with the new binary as part of the deploy that brings it,
  and deploy `.quillo/` again. Under `--no-build` the server says which file was `built
  by an older Quillo`. The older libraries are kept, so going back to the old binary
  still runs.
- **The browser code cache** *(since 0.8.24)*. `quillo build` also writes the pages'
  JavaScript into `.quillo/client/`, signed with a key of the user who builds
  (`~/.cache/quillo/client-cache.key`, never in the program's folder). A server serves
  only a cache built there: one copied from another machine, a repository or an archive
  is compiled again in memory at start (slower to start, with a note in the log). Run
  `quillo build main.qwe` on the server as the user the service runs as; or as root
  (`sudo quillo build` inside the release folder), which records the cache's manifest in
  `/var/lib/quillo/caches/`, so a service user may serve a cache that is root's alone.
  The record follows the cache's contents, so a `cp -a` of a release keeps it; one no
  root build has touched for 180 days is removed by the next, so rebuild a release that
  old. A `.quillo` or `.quillo/client` link that leads out of the program's folder is
  refused, and a build replaces only a folder the cache made. The build asks each `GET`
  route with no parameter in its path for its page, as a visitor with no cookie would,
  and keeps the bundle of what each page rendered *(since 0.9.4)*, so the first visit
  after a start compiles nothing; it therefore runs those routes' code once, with the
  program's `.env` and database (`route writes GET` routes are not asked, and
  `--no-pages` asks none).
- **What a restart keeps.** The database, `quillo-system.db` beside the program, and
  sessions (with `QUILLO_SECRET`). Global variables, channels and what is cached in
  memory start empty.

## Several cores, several servers

- **`--instances N`** runs the program N times in one process, a core each. Each has its
  own variables; the database is shared, and its changes reach live pages on all of them.
- **Several servers** share a database (PostgreSQL or MySQL) and sit behind a load
  balancer. With [limer](https://limer.sh), `--register` joins its pool, so a change made
  through one server wakes live pages on all of them (see
  [Live data](#several-servers)). Use the same `QUILLO_SECRET` on all.
- **Scheduled jobs** run once per due time across servers on one database; `quillo run
  main.qwe --no-jobs` turns them off on a server.

## Health, logs and metrics

- `GET /_quillo/health` answers `200` while the server takes requests, and `503` while it
  stops or when its program failed to load: give it to the load balancer.
- A health check that sends `OPTIONS / HTTP/1.0`, as HAProxy's `option httpchk` does
  unless told otherwise, gets `204` with `Allow` on any path a route has; `/_quillo/health`
  is still the one to name. HTTP/1.0 clients (`ab`, some monitors) get no chunked
  answers and no `100 Continue`.
- `GET /_quillo/ready` also says whether what the program needs is there (its database,
  its services, checks of its own), 200 or 503: give it to an orchestrator's readiness
  probe. Each part, as JSON, is said only with the health token (`Authorization: Bearer`
  and `QUILLO_HEALTH_TOKEN`); anyone else gets `{"ready": ...}` alone *(since 0.7)*.
  With a database per tenant, the database is `"ready (per tenant)"` when a tenant can be
  opened: the tenants' folder can be written, or their server answers, and no database is
  opened or made to ask *(since 0.8.10: it was `"down"`, so the app was never ready)*.
  Neither probe is logged or counted.
- `--log json` writes a JSON line per request (time, method, path with its query, status,
  ms, ip, tenant, and `rid`, the request's id) on stderr, where systemd's journal or the
  container's log collects it. A malformed request is an object of its own,
  `{"time", "status", "error", "line"}`. `ip` is the proxy's, behind one, unless
  `--trust-proxy` names it.
- A query value whose name says a secret is written `[hidden]`, in the text line and the
  JSON one: `/reset?token=[hidden]&page=2`. The names are `password`, `passwd`, `pwd`,
  `pass`, `token`, `tokens`, `code`, `secret`, `key`, `otp`, `state`, `ticket`, `sig`,
  `signature`, `credential`, `verifier`, `jwt`, `auth`, `authorization`, session ids
  (`session`, `sessionid`, `sid`), and SAML's `SAMLRequest` and `SAMLResponse`, in any
  case and as the last word of a longer name (`access_token`, `api-key`, `clientSecret`,
  `user[password]`, `API_KEY`, `JSESSIONID`, `PHPSESSID`), and `password`, `token`,
  `secret`, `signature`, `credential`, `verifier`, `jwt`, `authorization` and `session`
  anywhere in one (`id_token_hint`, `session_id`) *(since 0.8.9: a sign-in or reset
  link's token, OAuth's `code` and `state`, a session id and a password in a URL went to
  the log as they were)*.
- Quillo's own notices (`listening on`, warnings, `stopping`) and errors are text lines
  on stderr (`quillo: ...`), with `--log json` or without. In a text line, line breaks
  and control characters inside an error's text are written as `\n` and `\x1b`, so one
  error is one line.
- `--metrics` answers `GET /_quillo/metrics` in Prometheus's text format. Anyone who can
  reach it can read it, so keep it from the public at the proxy: in nginx,
  `location /_quillo/metrics { deny all; }`; in Caddy, `respond /_quillo/metrics 403`.
- `quillo run main.qwe --describe` answers `GET /_quillo/describe` with the program's API. It is public too:
  it lists every route, those no page links to as well, each `server fn`'s signature,
  the file and line of every route, and the version. Keep it private as
  `/_quillo/metrics` is, with the same rules at the proxy, or leave it off in
  production.

## Static hosting

Quillo can be the static host too. `quillo serve site` serves a folder of files as they
are, with the options of `quillo run` (`--port`, `--host`, `--log`): a folder's
`index.html` for `/` and `/docs/`, `/about` for `about.html`, `/docs` redirected to
`/docs/`, the folder's `404.html` for a miss (sent `no-cache`), and no file whose name
starts with a dot (but `.well-known/`), no program source and no SQLite database,
whatever its name. A file asked for with a `/` after it (`/about/`) is moved to its path
without one (`301`), when it would be served there. Inside a program, `route GET /path:path
= files("site", path)` does the same beside its other routes, but serves `/about/` as
`/about`, since a program's URLs are its own. Each file goes out as it is on disk, with
its `ETag`, `Last-Modified`, ranges and gzip.

```sh
quillo serve dist --port 8080 --host 0.0.0.0
```

The other way round, a site whose components call nothing on the server (no `server fn`, database, sessions or
live data) can be rendered to files and put on any static host, shared hosting included.
quillolang.org is one: its [export script](https://github.com/quillolang/website/blob/main/export.sh)
runs it, fetches every page its sitemap lists and the component bundles they load, and
writes them to a folder that is uploaded as it is.

## Single-file binaries (`quillo build --binary`) *(since 0.8.21)*

`quillo build main.qwe --binary` packs the program's reachable files (`quillo.confirmed`-shaken, refusing symlinks, hard links, outside paths, and unconfirmed dynamic reads), prebuilt client JS bundles (`.quillo/client/`), and `.qwer` native libraries into a single self-extracting executable (`-o FILE`, defaulting to the program folder's name; `.exe` on Windows):

- **Excludes secrets & uploads:** `.env`, `.env.*`, and any directory a route marks `writes` are never packed; pass runtime secrets via environment variables or `.env` beside the binary's data directory.
- **Unpacks read-only and preserves `data/`:** on startup it unpacks under `<exe>.data/` (or `--data DIR`, refusing `/tmp`, symlinks, wrong owner UID, or group/world-writable modes; directory mode `0700` guarded by `flock`), checks and restores tampered code files, keeps `writes` directories empty (`0700`), and copies files in `data/` only if missing so databases and uploads survive binary upgrades.
- **Checked as it is built:** the check that `quillo run` makes at each start is made once, on the
  files packed, and a start does not make it again *(since 0.9.12)*, so it is quicker and says no
  warning meant for whoever wrote the program. A start under `--secure` or a `quillo.policy` still
  checks, as each may ask for more than the build did; so does one of a program that packs a `.qwe`
  under `data/`, which may change after the build.
- **Cross-target packaging:** `--target TRIPLE` (such as `x86_64-unknown-linux-gnu`) fetches the matching release runner once into `~/.cache/quillo/runners/`, and takes it only by the release's signed list *(since 0.8.30)*: `SHA256SUMS` with its Ed25519 and ML-DSA-65 signatures, both of which must hold (see [Installing](#download)). An https mirror (`QUILLO_RELEASE_URL`) serves those three files beside the archives; a mirror of your own builds names its own keys in `QUILLO_RELEASE_KEY`. `.quillo/native/<target>/` libraries are packed if `.qwer` plugins are used.
- **What it leaves out, and says so** *(since 0.8.24)*: what the program writes
  (`data/` and `writes` folders) is packed only as a starting copy you name with `--seed
  PATH`; a local database the program opens stops the build until `--seed` or
  `--no-seed` says which. `.git/`, `.ssh/` and secret-looking files (`.env*`, `*.pem`,
  `*.key`, `secrets.json`, `*.tfstate`, `.vault-token`, their backups, whatever their case)
  stay out, and the build says what it left out. `test fn` bodies are blanked,
  lines kept. `-o` never replaces the program's own files.
- **What it takes at start** *(since 0.8.24)*: the `quillo run` options for where and how
  it listens, its limits and its log (`--port`, `--host`, `--listen`, `--socket-mode`,
  `--instances`, `--base`, `--max-*`, `--log`, `--drain`, `--trust-proxy`, TLS and HTTP/3,
  `--split`, ...). Options that widen what it does (`--with`, `--env-file`, `--policy`,
  `--allow-path`, ...) are set when it is built. A relative `--data` is found from the
  working folder; a folder that holds files and was not unpacked by the binary is refused;
  so is a data folder below one anybody may write in without the sticky bit, and under
  root or sudo, below one owned by another user.
- **Packaging scope (not source encryption):** `--binary` packages your `.qwe` source and static assets cleanly into one executable for deployment, and keeps packaged files read-only; like any self-contained app bundle, `.qwe` source inside is still readable if inspected (for encrypted third-party distribution, use paid `.qwep` packages via `quillo-vault`).

## Before going live

- `quillo` built for the server's system; `.qwer` files built with `quillo build`, and
  `.quillo/plugins.lock` deployed with them (and `--no-build`)
- `QUILLO_SECRET` set, the same on every server: 32 random bytes, which is 43 characters
  or more (`openssl rand -hex 32`); a shorter one is warned of at start *(since 0.8.30)*
- `--secure`, or `[run] secure = true` in `quillo.policy` *(since 0.8.30)*: the start is
  refused where it would only have warned (see
  [Held to its security checks](#held-to-its-security-checks---secure))
- on Linux, where the program takes Rust plugins: `--sandbox`, with a `quillo.policy` that
  lists the effects it uses and a complete `quillo.confirmed` *(since 0.9.2)* (see
  [Held by the system](#held-by-the-system---sandbox)); and the hardened unit
  under [Keeping it running](#keeping-it-running)
- `db.open(...) | unwrap`, and SQLite's folder on a disk that lasts, with backups
- HTTPS from a proxy, which passes WebSockets, the `Host` header and `X-Forwarded-Proto`,
  named with `--trust-proxy`
- `--host 127.0.0.1` behind a proxy on the same machine; not `--watch`
- a service manager that restarts it, and waits 15 seconds when stopping it
- `/_quillo/health` for the load balancer, `/_quillo/ready` for readiness;
  `/_quillo/metrics` and `/_quillo/describe` kept private, or off
- `quillo run main.qwe --max-compute 2s --max-memory 512MB`, so one request that computes
  for ever, or makes one huge value, cannot hold an instance (`find_all`, `replace` and
  `split` stop at `--max-compute` too, inside a pattern that reads the text over and over
  *(since 0.8.7)*), and limits of your own where you need them: Quillo has no rate
  limiting
