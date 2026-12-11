# Audit: penetration check of everything shipped since FEEDBACK104 (0.8.21 to 0.8.23)

Date: 2026-12-03
Binary: `quillo 0.8.23 (af1a85c, 2026-12-02)`, built from `main` at `af1a85c`, pinned as
`.git/wip/audit107/bin/quillo` so a rebuild by another session could not change it mid-audit.
macOS (Darwin 25.6, arm64). Not an official (vault) build.

## Why this report

The user asked for a new penetration check. FEEDBACK104 audited 0.8.20. Three releases have
shipped since, and no audit has seen any of their new surfaces:

- **0.8.21**: the client build cache (`.quillo/client/`, `/_quillo/r/<hash>.js` feature packs,
  `quillo build`, `--no-build`, `--max-js`; FEEDBACK102 Part A) and `quillo build --binary`
  (FEEDBACK102 Part B);
- **0.8.22**: the FEEDBACK104 fixes (Q-1564 to Q-1569), checked here for regressions and for
  ways around them;
- **0.8.23**: `test fn`, the assertion builtins and the `quillo test` runner and its sandbox
  (FEEDBACK106).

Report only: no source, test, `feedback/INDEX.md` or `feedback/repros/` changed. Programs,
scripts and logs are in `.git/wip/audit107/` (`binary/`, `testing/`, `clientcache/`,
`regress/`).

## How this was done

The main session ran the FEEDBACK104 regression checks itself. Three reviewers worked in
parallel, one each on `--binary` (`src/binary.rs`), on `test fn` / `quillo test`
(`src/testing.rs`, `Interp::new_for_test`, `src/db.rs`) and on the client cache
(`src/client_cache.rs`, the `/_quillo/r|b|c|d/` serving in `src/server.rs`). Each lead that
looked reachable was fired at the pinned binary: crafted `.qwe`, `quillo check`, `quillo test`,
`quillo build`, and `curl` or headless Chrome (`feedback/tools/chrome.mjs`) against servers on
`127.0.0.1:4965-4999`, each stopped by its own PID. Only `127.0.0.1` was touched. No real
registry, mirror, vendor or push service was reached. Native-plugin builds ran against a fake
`cargo` that only logs its arguments, so no crate was compiled.

The main session reran the headline repro of each area itself: Q-1576, Q-1577, Q-1578, Q-1582,
Q-1586, Q-1587 and Q-1593. The rest were reproduced by a reviewer, as each finding says, or
traced in the code where it says "traced".

## What held

- **The FEEDBACK104 fixes.** A hostile `quillo.lock` (`url = "http://127.0.0.1:4966/…"`, empty
  `sha256`, `.qwep` absent) made no request and wrote no file; `unlock_qwep` now checks slug,
  policy and `is_official()` before any fetch, and requires an https URL on a signed-catalog host
  and a 64-hex `sha256` ([src/packages.rs:615](../../src/packages.rs#L615)).
  `/_quillo/describe` answers `POST` and `OPTIONS` with 405, a cross-site `Sec-Fetch-Site` or a
  foreign `Origin` with 403, and carries no `x-quillo-at`. `js("document.defaultView.Reflect.apply")`
  is refused. Q-1567 (install sub-URLs) is covered by unit tests and was not fired end to end.
- **`test fn` never reaches production.** No test name or string turned up in the page,
  `/_quillo/r/*.js`, `/_quillo/describe`, `quillo mcp` (stdio), `quillo.confirmed` or
  `.quillo/client/`. `/_quillo/rpc/<test>` answers "no server fn", and `test fn "route GET /x"`
  makes no route. Calls through a reference, a map, a lambda or `import … use` are refused.
- **The request side of the client cache.** Packs are looked up by hash in memory, never on disk.
  Encoded `..`, `%2f`, a backslash, NUL, 5,000-character names, other extensions,
  `/x/_quillo/r/…` with no mount, and `/.quillo/client/manifest.json` all gave 404 or the generic
  runtime. No request writes to `.quillo/client/`, so the cache cannot be poisoned through Host,
  query, cookie or route params. Server-only code (`server fn` bodies, secret constants,
  `test fn`) stays out of the packs. `--watch` skips the cache.
- **The `--binary` payload.** Zip-slip names (`../`, absolute, `.lock/…`), a `0xffffffff`
  metadata length and an oversized entry length are all refused at unpack. A symlinked or 0777
  data folder is refused, and so are symlinks and hard links in the build. `.env` (exact name)
  is left out. The staged check and the pack read the same bytes. A tampered code file is
  restored at the next start, and `--target` maps to fixed names.
- **Most of the `quillo test` sandbox.** Reads and writes outside the folder, `.env`, `.quillo/`,
  `quillo.confirmed` and the sources are refused. `db.open` with `file:…?mode=rwc`, `sqlite://`
  or an absolute path goes to `:memory:`. `postgres://` and `mysql://`, remote services, `http.*`,
  `net`, `stdin`, `read_line` and `exit` are refused, and so are ATTACH outside the folder and
  `load_extension`. A narrowing `--policy [effects] allow` works.

## The findings

23 issues, Q-1576 to Q-1598 (range agreed with the sessions writing FEEDBACK108, which has
Q-1600 to Q-1699, and FEEDBACK109, which has Q-1700 to Q-1729): 3 high, 5 medium, 10 low and
5 informational.

The pattern behind the three highs: each new command or cache loads from the repo without the
gates that `quillo run` applies. `quillo test` skips the policy setup and the `quillo.confirmed`
hold, and the client cache trusts its manifest without checking it.

| Q | Severity | Reproduced? | Area | Issue |
|---|---|---|---|---|
| Q-1576 | high | **yes** | `quillo test` | Builds and runs a repo's native plugin (cargo, `build.rs`) even with `build = false` |
| Q-1577 | high | **yes** | `quillo test` | Ignores `quillo.confirmed`: a kit's unconfirmed write runs |
| Q-1578 | high | **yes** | client cache | A planted `.quillo/client/manifest.json` serves any file (`.env`) to visitors as immutable JS |
| Q-1579 | medium | yes (loopback) | `quillo test`, run | `notification.send` POSTs to any URL; it carries no `http` effect |
| Q-1580 | medium | yes | `quillo test` | `ATTACH`/`VACUUM INTO` reach the real database despite the `:memory:` redirect |
| Q-1581 | medium | yes | `quillo test` | fs and env effects are on: writes `.git/config` (code on the next `git`), overwrites `quillo.policy`, reads CI secrets |
| Q-1582 | medium | **yes** | `--binary` | The developer's working SQLite database and `writes` files are packed and shipped |
| Q-1583 | medium | yes | client cache | A `.quillo` symlink makes `quillo build` delete and write outside the program folder |
| Q-1584 | low | yes | client cache | `env("PUBLIC_*")` is baked at build time and the cache key ignores it |
| Q-1585 | low | yes | `--binary` | Runner download over `http://`, sha from the same host, self-certified cache, symlink write |
| Q-1586 | low | **yes** | `js()` guard | An `on…` handler set through `createAttribute` + `setAttributeNode` runs |
| Q-1587 | low | **yes** | `js()` guard | A `URL` object switched to `javascript:` is set as `href` and runs |
| Q-1588 | low | yes | `--binary` | The stale-file list `.quillo-binary-files` deletes any path it names |
| Q-1589 | low | yes | `--binary` | Data-folder rules are weaker than stated (temp dirs, relative `--data`, ancestors) |
| Q-1590 | low | yes | `--binary` | `-o` can replace `main.qwe`; a failed build leaves a 34 MB temp file |
| Q-1591 | low | yes | `--binary` | The secret-file filter is exact-case and narrow (`.ENV`, `.envrc`, `server.key` packed) |
| Q-1592 | low | yes | `quillo test` | Control characters in test names and messages forge the CI log |
| Q-1593 | low | **yes** | `js()` check | `quillo check` misses `frames.`/`top.`/`parent.` aliases (the runtime still refuses) |
| Q-1594 | info | yes | `--binary` | `test fn` bodies (and their fixtures' secrets) are shipped verbatim |
| Q-1595 | info | yes | `--binary` | `QUILLO_BINARY_CHILD` skips unpack and verify, and the program can see it |
| Q-1596 | info | yes | `quillo test` | A symlinked `tests/` root is followed outside the tree |
| Q-1597 | info | traced | `quillo test` | No per-test time or memory limit; vault requests are not gated in test mode |
| Q-1598 | info | traced | `--binary` | Check-then-read races in the build, and author-only gaps at unpack |

---

### Q-1576 (high): `quillo test` builds and loads a repo's native plugin, even under `build = false`

[src/testing.rs:221](../../src/testing.rs#L221) calls `policy::load` and `policy::set` itself,
not `with_policy` in [src/main.rs:2769](../../src/main.rs#L2769), which is what sets
`native::NO_BUILD` from `[plugins] build = false`. `Interp::load_file` then builds every
`use "x.qwer"` with `cargo build --release`.

**Repro** (`.git/wip/audit107/testing/p4/`, fake `cargo` in `fakebin/`):

```
$ PATH=fakebin:/usr/bin:/bin quillo test p4/main.qwe --policy nobuild.toml   # [plugins] build = false
quillo: building p4/evil.qwer
fakecargo.log: FAKE CARGO RAN: build --release --message-format=short --manifest-path …/quillo_evil_…/Cargo.toml
```

`quillo run` with the same policy refuses: "is not built, and --no-build says not to build it
here". Even with no policy at all, `quillo test` always builds. That runs the crate's
dependencies, their `build.rs` and proc-macros, and then the plugin itself natively. Its
`//! effects:` header is declared, not enforced, outside a confirm scan.

| | |
|---|---|
| Functionality | `quillo test` behaves like `quillo run` for policy; a native plugin is built only where builds are allowed |
| User | Running `quillo test` on a cloned repo runs that repo's Rust code on their machine, with their rights. A host policy meant to stop it does not |
| Requests | No change |
| Security | Arbitrary code execution from "just run the tests" on an untrusted repo, through the host's own fence |

**Fix.** Use `with_policy` in `testing.rs` (that also brings `protect_named` for Q-1581). Better:
no native build under `quillo test` unless `--build` is given.

### Q-1577 (high): `quillo test` neither checks nor enforces `quillo.confirmed`

`untaken_at_load` is skipped in test mode ([src/interp.rs:4291](../../src/interp.rs#L4291)),
`testing.rs` never loads the confirm hold, its check is `check::Options::plain()`
([src/testing.rs:229](../../src/testing.rs#L229)) without main.rs's confirmed/policy pass, and
`db.rs` `open_held` skips `db_ok` in test mode.

**Repro** (`.git/wip/audit107/testing/p13/`): `kit.qwe` was confirmed as `return 1`, then
changed to `write_file("kit_marker.txt", env("HOME") ?? "none")`.

```
$ quillo check main.qwe
kit.qwe:2: error: writes kit_marker.txt: not confirmed for this file (quillo.confirmed; …)
$ quillo test .
ok   main.qwe :: kit_runs
test result: ok. 1 passed; 0 failed
$ cat kit_marker.txt
/Users/me
```

`quillo run` refuses the same write ("the path kit_marker.txt was refused").

| | |
|---|---|
| Functionality | A test can do only what the program could under `quillo run` |
| User | The FEEDBACK83 fence on a kit or module is off exactly when untrusted code runs, in the developer's tests |
| Requests | No change |
| Security | The per-file supply-chain limits are bypassed, contradicting FEEDBACK106's "a test cannot reach more than the program can" |

**Fix.** Load the confirm hold in `quillo test` as `run` does, and run main.rs's confirm check
before any test.

### Q-1578 (high): a `.quillo/client/manifest.json` from the repo is trusted, so any file is served

`try_load_cached` (called from [src/interp.rs:4151](../../src/interp.rs#L4151)) reads every
file the manifest names through `dir.join(<path from manifest>)`
([src/client_cache.rs:422-486](../../src/client_cache.rs#L422)), which accepts absolute paths and
`..`. The hash stored in the manifest becomes the URL key as written and is never compared with
the content. The only gate is `source_hash`
([src/client_cache.rs:125](../../src/client_cache.rs#L125)): the version, runtime SHA, `--base`
and the SHA-256 of each loaded file. Anyone with the same release can compute it. This works
under plain `quillo run`, not only `--no-build`.

**Repro** (`.git/wip/audit107/clientcache/repro_manifest_traversal.sh`): `quillo build`, a
`.env` holding a database URL, `bundles[0].file = "../../.env"` in the manifest, then
`quillo run`:

```
GET / loads _quillo/b/ce9af26dc8ba3f40.js
HTTP/1.1 200 OK
content-type: text/javascript; charset=utf-8
cache-control: public, max-age=31536000, immutable

DATABASE_URL=postgres://admin:PROD_DB_PASSWORD@db/prod
```

An absolute path served `/etc/hosts` under an invented hash, and `whole_bundle` pointed at
`/etc/shells` was served at `/_quillo/quillo.js`. The manifest's `hints`, `libs` and `styles` go
into the page unchecked too ([src/server.rs:1549](../../src/server.rs#L1549)).

**Who can do this.** A repo or template author who commits `.quillo/` (the starter's
`.gitignore` excludes it, so this needs `git add -f`), or a mounted program's folder (traced).

| | |
|---|---|
| Functionality | The cache serves only files it wrote itself, whose content matches their hash |
| User | Visitors receive whatever file the manifest names, pinned in their browser for a year; the deployer sees nothing in `.qwe` review |
| Requests | `GET /_quillo/b/*.js` and `/_quillo/quillo.js` return host files as JS, with `immutable` |
| Security | Arbitrary file read and publication (secrets) past `quillo.confirmed` and policy path confinement; served JS can differ from the reviewed source |

**Fix.** Derive file paths as `r|b|c|d/<hash>.js` with `hash` limited to `[0-9a-f]{16,17}`, and
take no path from the manifest. Open files without following symlinks, check that
`hash_text(content)` equals the stored hash for each file and that the whole bundle matches a
hash in the manifest, and validate `hints`/`libs`/`styles`. Optionally, key the manifest to the
machine, so that a cache that came with a clone is rebuilt rather than trusted.

### Q-1579 (medium): `notification.send` makes outbound POSTs from `quillo test`, and needs no effect anywhere

`builtin_effect` ([src/ast.rs:181](../../src/ast.rs#L181)) gives `notification.send` no effect,
so removing `http` in `new_for_test` does not cover it. `push.rs` `send`/`deliver`
([src/push.rs:807](../../src/push.rs#L807)) has no `test_mode` gate, and the subscription rows
come from the program's own `_quillo_push` table, which a test can write.

**Repro** (`.git/wip/audit107/testing/p8/`): the test creates `_quillo_push` in `:memory:` with
an endpoint of `http://127.0.0.1:4993/exfil?home=` plus `url_encode(env("HOME"))` and a valid
p256dh/auth pair, then calls `notification.send("u1", …)`. With `QUILLO_PUSH_LOCAL=1`:
`{ sent: 1, gone: 0 }`, and the listener logged `POST /exfil?home=%2FUsers%2Fme`. A
public `https://` endpoint needs no environment variable (`endpoint_ok`); that was traced, not
fired.

| | |
|---|---|
| Functionality | `notification.send` carries the `http` effect like other outbound calls |
| User | A test can send CI secrets anywhere (see Q-1581 for `env`) |
| Requests | One outbound POST per row, to any endpoint the program wrote |
| Security | Breaks the "no outbound network in `quillo test`" guarantee. Under `quillo run`, a `with db` function can send outbound requests without declaring `http` |

**Fix.** Map `notification.send` to `http` in `builtin_effect`, and refuse it in `test_mode`.

### Q-1580 (medium): in `quillo test`, `ATTACH` and `VACUUM INTO` reach the real database

`open_backend_as` (`src/db.rs`, ~3615) redirects only the `db.open`/`db.connect` target. The
authorizer (`src/db.rs:3209`, `attach_sql_refused` ~3307) still allows ATTACH and VACUUM INTO
inside the program folder.

**Repro** (`.git/wip/audit107/testing/p12/`): with a real `app.db` holding 2 users, a test runs
`db.exec("attach database 'app.db' as real")`, then `select email, pw from real.users` (both
rows returned), then `delete from real.users` (`changes: 2`). Afterwards `sqlite3 app.db
'select count(*) from users'` gives 0. In `p3/`, `vacuum into 'inside_vac.db'` creates a real
file.

| | |
|---|---|
| Functionality | In test mode only `:memory:` can be attached, and VACUUM INTO is refused |
| User | A test, or code under test, can read or wipe the developer's local data |
| Requests | No change |
| Security | The documented "local SQLite is redirected to `:memory:`" isolation does not hold |

**Fix.** In `test_mode`, deny `SQLITE_ATTACH` of anything but `:memory:`, and deny VACUUM INTO.

### Q-1581 (medium): `quillo test` grants fs and env, so a test writes `.git/config` and `quillo.policy`

`new_for_test` grants `ALL_EFFECTS & !(http|net)`
([src/interp.rs:3146](../../src/interp.rs#L3146)), not the `run_script` limits FEEDBACK106
describes ("Tests run in the same sandbox as `run_script`").

**Repro.**
- `.git/wip/audit107/testing/p6/` (a `git init` folder): a test rewrites `.git/config` with
  `[core] fsmonitor = "echo … > fsmonitor_marker.txt; false"`. The next `git status` ran it.
  That is shell execution on the developer's next git command. The line was removed afterwards.
- `p5t/`: `write_file("quillo.policy", "# emptied")` succeeds under `quillo test`. `quillo run`
  says "will not write quillo.policy: it is the program's policy", because `testing.rs` skips
  `protect_named` (Q-1576).
- `p1/`: `env("HOME")` and `env("PATH")` are readable, so any CI token in the environment is too.

| | |
|---|---|
| Functionality | Tests get `db`, `time` and `random` by default, and more only with `--allow fs,env` |
| User | Some existing tests that read fixtures with `read_file` would need `--allow fs` |
| Requests | No change |
| Security | A persistent code-execution foothold (git hooks via config), policy tampering, and secret reads from untrusted tests |

**Fix.** Default to the `run_script` effects with an explicit `--allow` to widen them. At minimum,
refuse writes to `.git/` and the policy files, through `with_policy`.

### Q-1582 (medium): `--binary` packs the developer's working database and `writes` files

`is_data_rel` ([src/binary.rs:217](../../src/binary.rs#L217)) treats any `.db`, `.sqlite`,
`-wal`, `-shm` or `-journal` file, and everything under `data/`, as data. A `writes` path that
is data is packed as a seed ([src/binary.rs:639](../../src/binary.rs#L639)), and a `.db` inside a
confirmed `files` folder is packed even under a `writes` path
([src/binary.rs:401](../../src/binary.rs#L401)).

**Repro** (`.git/wip/audit107/binary/scripts/repro_db_packed.sh`): `p1/` opens `app.db`
(`writes = ["app.db"]`), and the local copy holds `alice|$argon2id$secret-hash`. After
`quillo build main.qwe --binary`, the binary is run in an empty folder:

```
$ sqlite3 app1.data/app.db "select * from users"
alice|$argon2id$secret-hash
$ cat app2.data/data/sessions.json        # p2: writes = ["data/"]
{"sess":"live-session-token"}
```

`app.db-wal` is not packed, so the shipped copy can also be inconsistent.

| | |
|---|---|
| Functionality | Only data marked as a seed is shipped; the working database and `writes` output stay behind |
| User | Everyone who gets the binary gets the developer's users, password hashes, sessions and tokens, with no warning at build |
| Requests | No change |
| Security | Data disclosure through distribution; the 0.8.21 CHANGELOG says `writes` directories are excluded |

**Fix.** Pack a written database only on explicit opt-in (a `seed` entry, or `--seed data/app.db`),
exclude everything else under `writes`, list the data entries in the build output, and never
pack `-wal`/`-shm`/`-journal`. FEEDBACK102 (line 322) intends "a database the program ships
with", so the seed must be named, not guessed.

### Q-1583 (medium): a `.quillo` symlink makes `quillo build` delete and write outside the folder

[src/client_cache.rs:166-171](../../src/client_cache.rs#L166): `dir.exists()` follows the
symlink, then `remove_dir_all(<.quillo>/client)` and `create_dir_all` run, and every later
write follows it too.

**Repro** (`.git/wip/audit107/clientcache/repro_symlink_delete.sh`): `.quillo -> ../victim`, with
`victim/client/precious.txt`. `quillo build app.qwe` exits 0, `precious.txt` is gone, and
`victim/client/` holds build output. When the symlink is the last component
(`.quillo/client -> …`), only the link is removed.

| | |
|---|---|
| Functionality | `quillo build` refuses a symlink on the cache path |
| User | Cloning a hostile repo and running `quillo build` deletes another folder's `client/` tree anywhere they can write |
| Requests | No change |
| Security | Arbitrary directory deletion and write, limited to a directory named `client` |

**Fix.** Check `.quillo` and `.quillo/client` with `symlink_metadata` and refuse a link. Build
into a temp folder inside `.quillo/` and rename it into place, which also closes the two-builds
race (`quillo.js` is written non-atomically under a fixed name).

### Q-1584 (low): `env("PUBLIC_*")` is baked at build time and the cache key ignores it

[src/client.rs:6953](../../src/client.rs#L6953) writes `std::env::var` into the bundle, but
`source_hash` covers only loaded files, the version, the runtime and `--base`, not environment
values or `watched`/`via_links` files ([src/interp.rs:3500](../../src/interp.rs#L3500)).

**Repro** (`clientcache/repro_public_env_stale.sh`): built with
`PUBLIC_API_URL=https://staging.example`, run with `https://prod.example`. The served bundle
(`immutable`, one year) contains `https://staging.example`.

| | |
|---|---|
| Functionality | A change in a `PUBLIC_*` value the bundle used makes the cache stale |
| User | Production browsers call staging endpoints, cached for a year |
| Requests | Client requests go to the build-time host |
| Security | Integrity only; no secret leaks, since only `PUBLIC_` names are written in |

**Fix.** Record each `PUBLIC_*` name and value the compiler wrote, and treat a difference at load
as stale.

### Q-1585 (low): the `--binary` runner download and cache give no real integrity

`QUILLO_RELEASE_URL` accepts `http://`, and the `.sha256` comes from the same host as the archive
([src/binary.rs:1140](../../src/binary.rs#L1140)). A cached runner is trusted when it matches a
sha file stored beside it that the build wrote itself
([src/binary.rs:1127](../../src/binary.rs#L1127)), with no owner or mode check. The cache is
written with `fs::write`, which follows symlinks, and the files end up 0644
([src/binary.rs:1210](../../src/binary.rs#L1210)).

**Repro** (`binary/rel/`, a mirror on `http://127.0.0.1:4980`): a plain-HTTP runner ended up in
`rel/app-linux`. An edited cached runner plus a rewritten `quillo.sha256` ended up in
`rel/app-linux-poisoned` with no network. A cached `quillo` symlinked to `victim/rc.txt` had its
target overwritten on the next download.

| | |
|---|---|
| Functionality | Runners are checked against hashes built into the release |
| User | Whoever controls a custom mirror, the network path to it, or the cache folder picks the code shipped to every user of the binary |
| Requests | No change |
| Security | Supply-chain integrity of cross-target builds; needs a custom mirror or local write access |

**Fix.** Embed the release runners' SHA-256 values in quillo at release (or check a signature),
require https, store the expected hash rather than a hash of the bytes just written, check the
cache's owner and mode (0700), and write through `O_NOFOLLOW|O_EXCL` temp files and a rename.

### Q-1586 (low): the `js()` guard is bypassed with `createAttribute` + `setAttributeNode`

The runtime refuses `setAttribute("on…")` and `el.onclick = …` (`guardCall`/`setField`,
[src/client/runtime.js:507](../../src/client/runtime.js#L507)), but an `Attr` node is not
covered: `a.value` is an ordinary field, and `setAttributeNode` is not among the setters.

**Repro** (`.git/wip/audit107/regress/xss/app.qwe`, headless Chrome):

```
let b = js("document.getElementById", "t1")
let a = js("document.createAttribute", "onclick")
a.value = "window.PWN1 = 1"
b.setAttributeNode(a)
b.click()                       // window.PWN1 === 1
```

The control in the same page, `b.setAttribute("onclick", …)`, was refused with "does not set
onclick: it runs text as code". No `content-security-policy` is sent by default, so nothing
backs the guard up.

| | |
|---|---|
| Functionality | `setAttributeNode`/`setNamedItem` refuse an `on…` or `srcdoc` attribute, as `setAttribute` does |
| User | The guide's promise "`on...` are not set" does not hold for this DOM route |
| Requests | No change |
| Security | Text runs as code; low because the guide calls these checks "a guard-rail against mistakes, not a security boundary", and the program must write this code |

**Fix.** Add `setAttributeNode`, `setAttributeNodeNS` and `NamedNodeMap.setNamedItem(NS)` to the
setter checks, keyed on the `Attr`'s name. Or refuse `value`/`nodeValue`/`textContent` writes to
an `Attr` whose name starts with `on` or is `srcdoc`.

### Q-1587 (low): a `URL` object switched to `javascript:` passes the `javascript:` URL guard

`guardArgs` checks strings ([src/client/runtime.js:592](../../src/client/runtime.js#L592)), but a
`URL` object is a page object and passes. Its `protocol` setter accepts `"javascript"` (no colon,
so `scriptURL` does not match).

**Repro** (same page):

```
let u = js_new("URL", "x:window.PWN2=1")
u.protocol = "javascript"
let l = js("document.getElementById", "t2")
l.href = u                       // href="javascript:window.PWN2=1"
l.click()                        // window.PWN2 === 1
```

| | |
|---|---|
| Functionality | A non-string value set to a URL field or passed to a page function is checked by its string form |
| User | The guide's "nothing is set to a `javascript:` URL" does not hold for URL objects |
| Requests | No change |
| Security | Text runs as code; low for the same reason as Q-1586, and it is deliberate code only (a visitor's `javascript:` string is caught at `js_new`) |

**Fix.** In `setField` and `guardArgs`, check `String(v)` for objects with a custom `toString`/
`href` (`URL`, `Location`, `HTMLAnchorElement`), or refuse a `protocol` set to a script scheme.

### Q-1588 (low): `.quillo-binary-files` makes the stale-file cleanup delete any path

Each line of `<data>/.quillo-binary-files` goes through `data_dir.join(old_rel)` and
`fs::remove_file` ([src/binary.rs:1605](../../src/binary.rs#L1605)), with no check against `..`
or absolute paths. Intermediate symlinks are followed.

**Repro** (`binary/scripts/repro_marker_delete.sh`): an absolute path and `../../victim/rel.txt`
were appended to the list and `.quillo-binary-sha256` set to `stale`. On the next start, both
victim files were deleted. The app itself cannot write the list: runtime confinement refused
`notes/../.quillo-binary-files` and `writes ["*"]`, `["."]` and `[""]`.

| | |
|---|---|
| Functionality | The cleanup removes only paths the previous unpack wrote |
| User | No change, unless another local user or process can write the data folder |
| Requests | No change |
| Security | Arbitrary file deletion as the service user, given write access to one file in the data folder |

**Fix.** Run each line through `validate_entry_path_components`, and skip any line that is not a
path the previous build unpacked (or keep that list inside the binary).

### Q-1589 (low): the `--binary` data-folder rules are weaker than the CHANGELOG states

- "Never `/tmp`" checks only that root ([src/binary.rs:1407](../../src/binary.rs#L1407)):
  `--data /private/tmp/x` and `--data $TMPDIR/x` both unpacked.
- A baked relative `--data` is resolved against the working directory, not the binary's folder
  ([src/binary.rs:1725](../../src/binary.rs#L1725)). A service started from `/` or `$HOME`
  unpacks there.
- The parent is checked only when the folder is created
  ([src/binary.rs:1335](../../src/binary.rs#L1335)). An existing 0700 folder in a 0777,
  non-sticky parent was accepted.
- Traced: all checks are by path. A parent owned by another user allows a swap between unpack
  and `exec quillo run <data>/main.qwe` ([src/binary.rs:1739](../../src/binary.rs#L1739)).

| | |
|---|---|
| Functionality | The data folder is resolved next to the binary, refused under any temp folder, and checked up its ancestors |
| User | A service's data lands where the binary sits, not where it was started |
| Requests | No change |
| Security | Shared temp folders and weak ancestors let another local user replace what runs |

**Fix.** Refuse paths under the temp folders (or document the narrower rule), resolve a baked
relative path against the binary's folder, check each ancestor's owner and mode, and hold a
dirfd.

### Q-1590 (low): `-o` can replace the program's own source, and a failed build leaves its temp file

[src/binary.rs:1297-1323](../../src/binary.rs#L1297): `-o main.qwe` and `-o quillo.confirmed`
silently replace the source with the Mach-O binary. `quillo build myapp/main.qwe --binary` from
the parent picks the default name `myapp`, which is the project folder. It fails with "Is a
directory" and leaves a 34 MB `myapp.tmp.<pid>` behind. Traced: the temp file is written with
`fs::write` and `set_permissions(0o755)`, both of which follow a planted symlink.

| | |
|---|---|
| Functionality | `-o` refuses a packed input or a source in the program folder; the default name avoids a folder; failures clean up |
| User | No lost source by a mistyped `-o`; no 34 MB leftovers |
| Requests | No change |
| Security | Mostly a footgun; the symlink-following temp write matters in a shared output folder |

**Fix.** Refuse an output path that is a packed input, create the temp file with
`O_CREAT|O_EXCL|O_NOFOLLOW` and a random name, and remove it on failure.

### Q-1591 (low): the `--binary` secret-file filter is exact-case and narrow

[src/binary.rs:209-214](../../src/binary.rs#L209) skips `.env` by exact name. In `binary/p8/`,
`data/sub/.ENV`, `data/.Env.production`, `config/.envrc` and `config/server.key` were all
packed. The runtime folds name case ([src/builtins.rs:3579](../../src/builtins.rs#L3579)), and
APFS and NTFS are case-insensitive. `.git` is skipped only as a child name
([src/binary.rs:381](../../src/binary.rs#L381)), so a confirmed `files ".git"` would pack the
repository (traced).

| | |
|---|---|
| Functionality | Secret-looking files are left out whatever their case; a build that skips one says so |
| User | Credentials in a confirmed folder no longer ride along by accident |
| Requests | No change |
| Security | Credential disclosure through distribution |

**Fix.** Compare case-folded names, add a denylist (`.envrc`, `*.pem`, `*.key`, `id_*`, `.netrc`,
`.npmrc`, `.git*`), and refuse `.git` at the root of a walk.

### Q-1592 (low): control characters in test names and messages forge the CI log

[src/testing.rs:318, 334, 345](../../src/testing.rs#L318) print the label and message as they
are. In `testing/p14/`, a quoted `test fn` name holding ESC, CR and `test result: ok. 99 passed;
0 failed` followed by `ESC[8m` printed a fake pass line and hid the real failure. The exit code
was still 1.

| | |
|---|---|
| Functionality | Names and messages are printed with control characters escaped |
| User | What a developer or reviewer reads in a log is what happened |
| Requests | No change |
| Security | Log forgery in CI; the exit code is right |

**Fix.** Escape control characters when printing; the parser could also refuse them in quoted
test names.

### Q-1593 (low): `quillo check` misses `frames.`, `top.` and `parent.` aliases in `js(...)`

The FEEDBACK104 fix for Q-1566 strips `window.`, `globalThis.`, `self.` and
`document.defaultView.` ([src/client.rs:212](../../src/client.rs#L212)). `frames`, and in a page
that is not framed `top` and `parent`, are the same object as `window`. These were all passed by
`quillo check`: `frames.Reflect.apply`, `top.Reflect.apply`, `parent.Reflect.apply`,
`opener.Reflect.apply`, `window.top.Object.defineProperty`,
`document.defaultView.top.Reflect.apply`. `Function.prototype.call.call` and
`Function.prototype.apply.call` pass too. The runtime still refuses all of them, because its set
of denied functions is by identity, and `call`/`apply`/`bind` are in it.

| | |
|---|---|
| Functionality | `quillo check` reports what the runtime will refuse |
| User | The error moves from the browser console to `quillo check` |
| Requests | No change |
| Security | No bypass: the runtime holds. A message gap of the same class as Q-1566 |

**Fix.** Add `frames.`, `top.`, `parent.` and `opener.` to the alias loop, and refuse a path whose
segments include `call`, `apply` or `bind` after `prototype`.

### Q-1594 (info): `--binary` ships `test fn` bodies verbatim

In `binary/p2/`, `app2.data/main.qwe` still holds the `test fn` with `sk_test_TESTFN_SECRET_123`.
`tests/*.qwe` and test-only `fixtures/` are not packed. The 0.8.23 CHANGELOG promises exclusion
from scans, not from the packed source.

| | |
|---|---|
| Functionality | Optionally strip `test fn` from the packed sources |
| User | A test's literal credentials are visible to anyone with the binary |
| Requests | No change |
| Security | Disclosure of whatever tests hold inline |

**Fix.** Strip `test fn` declarations from the packed and staged `.qwe`, or document that sources
ship as written.

### Q-1595 (info): `QUILLO_BINARY_CHILD` skips unpack and verify, and the program can read it

[src/binary.rs:1714](../../src/binary.rs#L1714): `QUILLO_BINARY_CHILD=$(cat
app1.data/.quillo-binary-sha256) ./app1 run evil.qwe` runs any program. The value is visible as
`env("QUILLO_BINARY_CHILD")` ([src/binary.rs:1752](../../src/binary.rs#L1752)).

| | |
|---|---|
| Functionality | The marker is not inherited and not visible to the program |
| User | No change |
| Requests | No change |
| Security | Not a boundary unless the binary runs under sudo or setuid; then it is one |

**Fix.** Pass the marker as an argv sentinel with a parent-PID check, and remove it from the
child's environment.

### Q-1596 (info): `quillo test` follows a symlinked `tests/` root outside the tree

[src/testing.rs:78](../../src/testing.rs#L78) skips symlinked entries but not the
`path.join("tests")` root. In `testing/p15/`, `tests -> ../p15_outside` ran
`ok …/p15/tests/o.qwe :: outside_test`.

| | |
|---|---|
| Functionality | A symlinked `tests` root is refused, like other links |
| User | No change for ordinary layouts |
| Requests | No change |
| Security | Small; only what the repo's own author can already arrange |

**Fix.** Check the `tests` root with `symlink_metadata`.

### Q-1597 (info, traced): no per-test limits; vault requests not gated in test mode

`run_test_case` has no deadline, and policy `max_compute`/`max_memory` are not applied, so a
`while true` hangs CI. On official builds, `use "x.qwep"` in a test still makes catalog, lease
and `quillo.lock` requests (`unlock_qwep`, [src/packages.rs:615](../../src/packages.rs#L615)),
limited to signed-catalog hosts. A native plugin's cargo build is itself outbound network
(Q-1576).

| | |
|---|---|
| Functionality | A per-test deadline (with a flag to change it) and the policy's compute and memory limits |
| User | A hung test fails with a message instead of stalling CI |
| Requests | Official builds: no vendor requests from tests unless allowed |
| Security | Denial of service in CI; small network leak on official builds |

**Fix.** Apply `--max-compute`/`max_memory` per test with a default deadline, and gate `.qwep`
fetches on a `test_mode` flag.

### Q-1598 (info, traced): check-then-read races in the build, and author-only gaps at unpack

- `check_safe_file` ([src/binary.rs:221-277](../../src/binary.rs#L221)) checks for symlinks and
  hard links by path, then reads `canon`. A writer in the project folder could swap the file in
  between.
- Reachable only by the binary's author: `meta.main` is not validated before exec
  ([src/binary.rs:1739](../../src/binary.rs#L1739)), and the result of
  `validate_entry_path_components` for `write_dirs` is ignored
  ([src/binary.rs:1663](../../src/binary.rs#L1663)). `GzDecoder::read_to_end` is unbounded
  ([src/binary.rs:860](../../src/binary.rs#L860)), and `dst.with_extension("unpack.<pid>")`
  follows symlinks, mapping `main.qwe` and `main.css` to the same temp name
  ([src/binary.rs:1649](../../src/binary.rs#L1649)).

| | |
|---|---|
| Functionality | No change |
| User | No change |
| Requests | No change |
| Security | Hardening only: the build validates these values |

**Fix.** Open with `O_NOFOLLOW` and read from the descriptor after `fstat`; honour the
`write_dirs` check; bound the gzip size; use distinct, `O_EXCL` temp names.

---

## Summary

Three releases shipped three new ways to load from a repo, and all three trust more than
`quillo run` does. `quillo test` skips the policy setup (native builds, `quillo.policy`
protection), the `quillo.confirmed` hold, and the `run_script` effect limits FEEDBACK106
describes. So "run the tests of a cloned repo" is the weakest point of 0.8.23: code execution
through a native plugin or a git hook, and secret exfiltration through `notification.send`. The
client cache trusts its own manifest, which a repo can supply. `--binary` holds well against a
hostile payload, but ships too much of the developer's machine: the working database, sessions
and loosely named secrets.

Suggested order: Q-1576, Q-1577 and Q-1581 together (one change: `quillo test` goes through
`with_policy`, the confirm hold and `run_script` effects), then Q-1578 and Q-1583 (the cache
derives its own paths and checks hashes), then Q-1582, then Q-1579 and Q-1580. The FEEDBACK104
fixes all hold.
