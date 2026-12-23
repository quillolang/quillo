<p align="center">
  <img src=".github/quillo-logo.png" width="96" height="96" alt="Quillo logo">
</p>

<h1 align="center">Quillo</h1>

<p align="center">
  <strong>A web language where routes, HTML, components and databases are the syntax.</strong>
</p>

<p align="center">
  <a href="https://quillolang.org">Website</a> ·
  <a href="https://quillolang.org/docs/">Documentation</a> ·
  <a href="https://github.com/quillolang/examples">Examples</a> ·
  <a href="https://github.com/quillolang/editors">VS Code extension</a> ·
  <a href="https://discord.gg/XRpTQ4uTq">Discord</a> ·
  <a href="https://www.reddit.com/r/quillo/">Reddit</a>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/version-0.9.10-informational.svg" alt="Version 0.9.10">
  <img src="https://img.shields.io/badge/written_in-Rust-orange.svg" alt="Written in Rust">
</p>

---

One file holds the server and the browser: what it answers, the pages it renders, the
components that run in the page, and the database they use. Quillo reads like
JavaScript, checks your program before it runs, and serves it faster than Node and Bun.

```javascript
db.open("notes.db")
db.exec("create table if not exists notes (id integer primary key, text text)")

server fn add_note(text: str) -> list with db {
    db.exec("insert into notes (text) values (?)", text)
    db.query("select * from notes order by id")
}

component Notes(initial: list) {
    state notes = initial
    state draft = ""
    <form @submit={() => { notes = add_note(draft); draft = "" }}>
        <input value={draft}/>
        <ul>{for n in notes => <li key={n.id}>{n.text}</li>}</ul>
    </form>
}

route GET / = <html><body><Notes initial={db.query("select * from notes")}/></body></html>
```

That is a whole app. The page is rendered on the server; in the browser, the component
takes over the server's HTML as it is (nothing is drawn twice), and calling `add_note`
calls the server: no API to write, no `fetch`, no `async`/`await`.

## Contents

- [Features](#features)
- [Performance](#performance)
- [Getting started](#getting-started)
- [Repository layout](#repository-layout)
- [Documentation](#documentation)
- [Community](#community)
- [Contributing](#contributing)
- [Acknowledgements](#acknowledgements)
- [License](#license)

## Features

### The web is the syntax

Routes match paths, query strings and JSON bodies by pattern, with types; requests flow
through pipelines; HTML is a value.

```quillo
route POST /orders { json: { type: "order" | "refund", customer.id: int as id } } {
    reply 201 { accepted: true, customer: id }
}

route GET /feed ? { page: int = 1 } = request | auth.required | load_feed(page) | render_feed
```

### Fine-grained components

A component's code runs once; its state is signals, and each place in the page that
shows a value follows that value alone. Rendered on the server, resumed in the browser
on the server's own HTML. A page loads only what it uses, when someone reaches for it:
39 KB compressed for a simple component, 45 KB for the benchmark's table, the runtime
included.

### Exact money

`0.1m + 0.2m == 0.3m`: decimals are a type of their own, exact from PostgreSQL's
`numeric` to the page, never mixed with floats by accident; `money` keeps amounts in
their currency's minor units, splits them without losing a cent, and writes them as
each locale does.

```quillo
let total = money.mul(money.of(19.99m, "USD"), 3)       // 59.97
money.allocate(total, [1, 1, 1]) | map((m) => money.format(m, "de-DE"))
// ["19,99 $", "19,99 $", "19,99 $"]
```

### Databases, all of them, at once

SQLite built in, PostgreSQL and MySQL with the same functions; migrations; pages that
follow the data live as it changes, for everyone. Then, when it grows: a database per
tenant, read replicas, shards, and one transaction over several databases.

```quillo
db.open(env("DATABASE_URL"), { replicas: [env("REPLICA")] })
let users = db.shards([env("SHARD_1"), env("SHARD_2")])
let ledger = db.connect(env("LEDGER_URL"))

fn pay(id, n) = db.atomic([users.on(id), ledger], () => {
    users.on(id).exec("update users set balance = balance - ? where id = ?", n, id)
    ledger.exec("insert into entries (user_id, amount) values (?, ?)", id, -n)
})
```

### Services that hold up

Part of an app can run in the same process or as a server of its own without its code
changing. Calls between them are retried without running twice, spread over several
addresses, kept away from one that is failing, traced by one request id, or made later
in the background until they get through. A program is described as OpenAPI for a
gateway (`quillo docs`), and a service is given more copies while it runs (`--join`).

```quillo
service billing = "billing.qwe" { timeout: "2s", retries: 2 }

route POST /buy = billing.invoice(request.form.name, 1200)?
route POST /remind = billing.later.send_reminder(request.form.name)
```

### Rust when you want it

A `.qwer` file is Rust: `use "imaging.qwer"` builds it, and its `pub fn`s are the
program's functions, checked against their Rust types, running off the event loop on
every core, built again when they change.

```rust
// imaging.qwer
pub fn brightness(path: &str) -> Result<f64, String> { /* any crate you like */ }
```

### Checked before it runs

`quillo check` knows types, records, effects, routes, components and services, and finds
mistakes without running anything. The language server brings that, with completion and
go-to-definition, to your editor; `quillo dap` adds breakpoints and stepping.

### Real time, over UDP too

A program takes UDP packets on a port, and pages get messages as they happen over
WebTransport, as datagrams that wait for nothing (or reliably, when they must). A
camera's RTP stream plays in any page with `<quillo-media>`, a fraction of a second
behind.

```quillo
udp.listen(9000, (p) => channel.broadcast("readings", json.parse(p.text)))
media.rtp("cam", { video: 5004, audio: 5006 })
media.on("cam", { watch: (peer) => peer.session.user != null })

component Gauge() {
    state last = null
    channel.open("readings", (r) => { last = r })
    <p>{last.v} <quillo-media stream="cam"/></p>
}
```

### Everything else, in the box

Links prefetched as you point at them (and never doing anything by it), sessions,
uploads, images, translations, streaming, scheduled jobs, metrics, a JavaScript bridge
for browser libraries, multi-tenant hosting, graceful reloads that let requests in
progress finish, desktop apps in a native window (`quillo app`), and, in preview, the
same program inside an iOS app, served on the phone to the app's own web view (`mobile/`).

## Performance

Measured with 0.8.27 (`13c1c2d`) on an Apple M-series laptop, December 2026
([quillolang/benchmarks](https://github.com/quillolang/benchmarks) has the programs and
every figure).

**Components.** On js-framework-benchmark's operations, against plain JavaScript (1.00,
the fastest):

| Quillo | Solid | Svelte 5 | Vue 3 | Preact | React 19 |
|---:|---:|---:|---:|---:|---:|
| **1.07** | 1.06 | 1.17 | 1.75 | 1.92 | 2.03 |

**Server.** One process each, requests a second:

| | Quillo | Bun 1.4 | Node 24 |
|---|---:|---:|---:|
| text | **247k** | 225k | 153k |
| JSON | **243k** | 230k | 152k |
| fortunes (sort, escape, render HTML) | **179k** | 171k | 86k |
| fortunes read from SQLite | **125k** | 115k | 55k |
| arithmetic loop | **26.1k** | 23.6k | 24.1k |

0.8.30 (`e90a837`) costs a request what the build before it did: measured on 2026-12-12 by
instructions a request, which the machine's other work does not move, text 39.4k, JSON
41.0k and fortunes 78.9k, each within 0.2% of the build before 0.8.30's TLS change
(`8cd9159`), old and new run in turn. The table's requests a second are 0.8.27's: on the
day 0.8.30 was measured the machine was not idle, and every runtime, the older Quillo
included, read about a fifth under its figure above. 0.9.0 changes nothing on a server's
request path: its fixes are where a port is bound, in `quillo check`, and in the request of
a program inside an app, which took 6.4 µs before and after (20,000 requests in process,
old and new builds in turn). 0.9.1 changes nothing on a server's request path either: its
changes are in the browser's runtime (`ask` and `notify`) and in the development script.
The whole browser runtime is 0.9% larger (359,261 B minified from 356,035; 117,949 B from
116,780 gzipped). 0.9.2 changes nothing on a server's request path either: `--sandbox` has
the kernel take its rules once, at the start. In process, a text request is 7,293
instructions against 7,362 before it, inside the 150 that a build's layout moves. On Linux
(aarch64, kernel 7.0), a start held by `--sandbox` against an open one of the same build,
3,000 requests on one connection, the least of six runs in turn: a text route 33.6 µs
against 33.7, a file read 40.9 against 40.1, an SQLite insert 273.5 against 275.2, a
computation (`fib(22)`) 131.6 against 130.5. And where the system refuses executable
memory (`MemoryDenyWriteExecute=yes`), a computation now costs what `QUILLO_JIT=0` costs,
and the log says so once: `fib(32)` in 1.35 s, against 1.38 s with the JIT off and 23 ms
with it. 0.9.3 changes nothing on a server's request path either. In process, old and new
builds in turn, the least of ten runs: a text request is 7,140 instructions against 7,240,
JSON 10,389 against 10,339, the Fortunes page 49,094 against 49,042, a computation 281,015
against 281,254, all inside the 150 that a build's layout moves. The check of a call a
held program makes out (`http.*` under a `quillo.confirmed`) keeps the port now and costs
less than before: 5,529 instructions against 7,401 for a host on the web's port, 5,925
against 10,876 for one on a port of its own (200,000 calls in process, the least of four
rounds). 0.9.4 leaves the request path where it was: 0.9.3 and 0.9.4 built the same way,
in turn, the least of ten runs of 2,000 requests in process: a text request is 7,285
instructions against 7,358, JSON 10,390 against 10,463, the Fortunes page 49,083 against
49,007, a computation 280,782 against 280,858, a cookie read 37,839 against 37,908, all
inside the 150 that a build's layout moves. What it speeds up is beside that path: with
`--instances`, requests that compute no longer take turns at one count,
a start with `--instances N` takes about the time of two, and a call of
the browser's own costs about half; [CHANGELOG.md](CHANGELOG.md)
has each measurement. 0.9.5 leaves it there too: 0.9.4 and 0.9.5 built the same way, in turn,
the least of ten runs of 2,000 requests in process, a text request is 7,280 instructions
against 7,247, JSON 10,384 against 10,424, the Fortunes page 49,031 against 48,972, a
computation 280,796 against 280,843, a cookie read 37,916 against 37,791: all inside the 150
that a build's layout moves, and none of 0.9.5's changes is on that path.
0.9.6 leaves it there as well: 0.9.5 and 0.9.6 built the same way, in turn, the least of
ten runs of 2,000 requests in process, a text request is 7,201 instructions against 7,136,
JSON 10,377 against 10,456, the Fortunes page 49,132 against 49,023, the same from SQLite
105,891 against 105,925, a computation 280,795 against 280,799, a cookie read 37,760
against 37,899: all inside the 150 that a build's layout moves.
0.9.7, whose databases are each behind one interface, leaves it there too: 0.9.6 and 0.9.7
built the same way, in turn, the least of their runs in process, a text request is 7,146
instructions against 7,201, JSON 10,395 against 10,377, the Fortunes page 48,974 against
49,195, the same from SQLite 105,984 against 105,834.
0.9.8 leaves it there again: 0.9.7 and 0.9.8 built the same way, in turn, the least of ten
runs of 2,000 requests in process, a text request is 7,160 instructions against 7,146, JSON
10,339 against 10,327, the Fortunes page 49,113 against 49,024, the same from SQLite 106,000
against 106,146, a computation 281,495 against 281,629, a cookie read 37,828 against 37,810.
0.9.9, whose changes are in the phone apps, leaves it there too: 0.9.8 and 0.9.9 built the
same way, the least of ten or twelve runs in process three times over, a text request is 7,088 to 7,160
instructions against 7,249, JSON 10,336 to 10,408 against 10,425, the Fortunes page 48,895 to
48,900 against 49,001 to 49,153, the same from SQLite 105,877 to 105,941 against 105,869 to
105,952. Counted one instruction at a time, a request runs 17 (text) and 34 (Fortunes) more
instructions of Quillo's own; the rest moves with macOS's allocator, which ran 360 fewer for
the Fortunes page and 318 more for text.
0.9.10 leaves it there again: 0.9.9 and 0.9.10 built the same way, in turn, the least of
twelve runs in process twice over, a text request is 7,249 to 7,321 instructions against 7,249
to 7,252, JSON 10,392 to 10,448 against 10,452 to 10,497, the Fortunes page 48,946 to 48,983
against 49,018 to 49,091, the same from SQLite 106,161 to 106,214 against 106,133 to 106,228, a
computation 281,675 to 282,126 against 281,663 to 281,978. A cookie read is 37,926 to 37,986
against 38,220 to 38,260, up to 0.8% more: none of its code changed, but the compiler laid the
whole program out anew.

Waiting (on a database, another server, `sleep`) never blocks other requests, and code
is written as if it simply waited.

**Numbers.** A function doing arithmetic is compiled to machine code with Cranelift the
second time it is called, for the types it gets. `fib(32)` takes 11 ms (as in Node;
Bun 21), and a ten-million-step loop 29 ms (Node and Bun: about 280), with the
interpreter's exact answers and errors.

[quillolang/benchmarks](https://github.com/quillolang/benchmarks) has how the benchmarks run, and every number.

## Getting started

Each [release](https://github.com/quillolang/quillo/releases) has `quillo` built for
Linux (x86-64 and ARM), macOS (Apple silicon and Intel) and Windows: unpack it and put
`quillo` on your `PATH`. A `.sha256` beside each archive checks the download. The Linux
builds need glibc 2.34 or later (Ubuntu 22.04, Debian 12, RHEL 9 or newer); on an older
system, build from source.

Start a program of your own with `quillo new`:

```sh
quillo new hello                  # the to-do app; --minimal for a page, a component and a function
cd hello && quillo run --watch    # http://127.0.0.1:8080
```

To build it yourself: Quillo builds with a stable Rust toolchain, 1.94 or later ([rustup](https://rustup.rs)),
and a C compiler ([what to install](https://quillolang.org/docs/install/) on macOS, Linux and
Windows). `scripts/doctor.sh` checks for both, says what to install for anything
missing, and lists what the tests use (Node, Chrome, PostgreSQL, MariaDB):

```sh
git clone https://github.com/quillolang/quillo.git
cd quillo
sh scripts/doctor.sh            # add --build to also build and run the sample app
cargo build --release
```

On Windows, in PowerShell, the check is `scripts\doctor.ps1`:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\doctor.ps1 -Build
```

In a clone, run the sample app in [`app/`](app), the program `quillo new` writes, then
check it without running it:

```sh
./target/release/quillo run app/main.qwe --watch   # http://127.0.0.1:8080
./target/release/quillo check app/main.qwe
```

`app/` is a small to-do app laid out the way larger programs are; edit it while it runs
to start your own:

```
app/
  main.qwe              the program: its database, the files it uses, its routes
  lib/todos.qwe         the Todo record, queries and server functions
  ui/page.qwe           the frame every page uses
  ui/todos.qwe          a component, rendered on the server and run in the browser
  migrations/           SQL, run once, in order
  public/               served under /static/: css/, js/ (called from the component), icons/
```
 More programs, each showing one part of
Quillo, are in [quillolang/examples](https://github.com/quillolang/examples).

`cargo install --path .` puts `quillo` on your `PATH` instead.

For your editor, install the [VS Code extension](https://github.com/quillolang/editors): highlighting,
diagnostics, completion, go to definition and debugging.

## Repository layout

| Path | What it holds |
|---|---|
| [`src/`](src) | The `quillo` binary: interpreter, number compiler, HTTP server, checker, component compiler, database drivers, language server and debug adapter |
| [`app/`](app) | A sample app to start from: several files, migrations, CSS, JavaScript and an icon |
| [`scripts/`](scripts) | `doctor.sh` (macOS, Linux) and `doctor.ps1` (Windows): check that a machine can build and run Quillo |
| [`tests/`](tests) | Integration and browser tests; [`tests/programs`](tests/programs) holds the programs they run |

Everything else has a repository of its own:

| Repository | What it holds |
|---|---|
| [quillolang/examples](https://github.com/quillolang/examples) | Small programs, each showing one part of Quillo: routes, a todo app, live notes, a single-page app, infinite scroll, a virtual list of a million rows, the Game of Life, UDP telemetry, a camera stream, Rust in a program, services |
| [quillolang/editors](https://github.com/quillolang/editors) | The VS Code extension |
| [quillolang/website](https://github.com/quillolang/website) | [quillolang.org](https://quillolang.org), written in Quillo, with the logo and banners |
| [quillolang/benchmarks](https://github.com/quillolang/benchmarks) | The browser and server benchmarks |

## Documentation

The [user guide](USERGUIDE.md), also at [quillolang.org/docs](https://quillolang.org/docs/),
has all of it: [the language](USERGUIDE.md#language-tour),
[components](USERGUIDE.md#components), [routes](USERGUIDE.md#routes),
[the standard library](USERGUIDE.md#standard-library) and
[databases](USERGUIDE.md#database), [services](USERGUIDE.md#services),
[checking](USERGUIDE.md#checking), and
[running in production](USERGUIDE.md#concurrency-and-reloading). The site also has
[Installing](https://quillolang.org/docs/install/) and
[Hosting](https://quillolang.org/docs/hosting/): built-in HTTPS/HTTP/2/HTTP/3 or a proxy in front, systemd, Docker,
the database, and a checklist before going live.

## Community

- **[Discord](https://discord.gg/XRpTQ4uTq)**: questions, help, and what people are building
- **[r/quillo](https://www.reddit.com/r/quillo/)**: news, show and tell, longer discussions
- **[GitHub issues](https://github.com/quillolang/quillo/issues)**: bugs and feature requests

## Contributing

Quillo is young, and the language may still change before 1.0. Issues and pull
requests are welcome. Before sending a change:

```sh
cargo test
for f in app/*.qwe tests/programs/*.qwe; do ./target/release/quillo check "$f"; done
```

### Test coverage

**Rust: 95.53% of lines** run under the tests (140,624 lines, 6,283 not run), **94.80% of
regions** (336,152, 17,466 not run).
**Browser runtime (`src/client/runtime.js`): 99.70% of lines** (8,197 lines, 25 not run).
Both were measured together on 2026-12-23 on the code 0.9.10 releases, on macOS, from 6,887
tests with Chrome, PostgreSQL and MariaDB included; twelve failed under the run's load and
passed run alone. The code of the optional `sqlcipher` build is not in these numbers: CI tests
it apart. Rust is where 0.9.9 had it. It is under the 97.90% floor below, as 0.8.23 to 0.9.9
already were: the files with the most lines not run are `src/packages.rs` (643),
`src/binary.rs` (507), `src/h2srv.rs` (418), `src/check.rs` (350), `src/h3srv.rs` (327) and `src/udp.rs` (287).

Rust must stay at **97.90% of lines or above** (the aim is 99%), and runtime.js at
**99.50% or above** on every change, and every line a change
touches must run in some test: `sh scripts/runtime-coverage.sh` runs the tests and checks
both, and CI runs it on each push. `sh scripts/coverage.sh` measures Rust and runtime.js in
one run and writes `target/coverage/coverage.json`, which
[quillolang.org/coverage/](https://quillolang.org/coverage/) shows with every run before it.

## Acknowledgements

Quillo stands on ideas others worked out first.

**Events made before a page's code comes.** A page's components load their code only
when someone reaches for one, and what is clicked, pressed or sent meanwhile is kept
and done again once the code runs. Others did this before us:

- **Flickr's `actionQueue`**, which kept the clicks made before a page's scripts had
  loaded, and replayed them once they had.
- **Google's [JSAction](https://github.com/google/jsaction)**, a small event contract
  on the page that queues events and hands them to their handlers once these have
  loaded; Angular's event replay
  ([`withEventReplay`](https://angular.dev/api/platform-browser/withEventReplay)) is
  built on it.
- **Angular Universal's [preboot](https://github.com/angular/preboot)**, which recorded
  what people did on a server-rendered page and played it back in the client app once
  that had started.
- **Qwik's [Qwikloader](https://qwik.dev/docs/advanced/qwikloader/)**, an inline
  script that listens for every event the page uses and loads only the handler that
  is needed.
- **React 18's selective hydration**, which hydrates the part of a page that was
  clicked first and replays the event to it.

## License

Quillo is released under the [MIT License](LICENSE).

The table of the browser's interfaces that `quillo check` reads (`src/web_map_data.rs`) is made
from the Web IDL of the web platform's specifications as collected by
[webref](https://github.com/w3c/webref) (MIT License, Copyright (c) 2020 World Wide Web
Consortium) and from MDN's [browser-compat-data](https://github.com/mdn/browser-compat-data)
(CC0-1.0). The file carries the notice, and `scripts/web-map.mjs` writes it from the two
packages, each held to its version and SHA-512.
