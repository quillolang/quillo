# Audit: the developer tools and the supply chain, the one area no prior audit reached

Date: 2026-12-01
Binary: `quillo 0.8.20 (0c5c001, 2026-11-30)`, the installed release, built from the source it
names. Source read from a `git archive` of `0c5c001` in `.git/wip/audit104/src`; the matching
binary is in `.git/wip/audit104/bin/quillo`. macOS (Darwin 25.6, arm64).

## Why this report

The user asked to read the code and try to break in, then write a hardening report. The
runtime's visitor-facing surface has now been audited eight times — FEEDBACK51, 71, 75, and
93 to 99 — and is very hard. The last broad audit, FEEDBACK75 (0.8.7), named one area it never
finished: **group T, the developer tools and the supply chain** (`--watch` and the dev door,
`/_quillo/mcp`, `quillo install` and native plugins, `quillo serve`, the editors). Every report
since has stayed on the runtime. So this report takes group T, plus the two newest doors that
no audit has seen at all:

- the paid-package system shipped in **0.8.20** (`FEEDBACK100`): `.qwep` packages, `quillo add`,
  `quillo.lock`, leases, the `quillo-vault` crate;
- the unquoted dotted `js(...)` names shipped in **0.8.20** (`FEEDBACK101`).

Report only: no source, `feedback/INDEX.md` or `feedback/repros/` changed. The work (programs,
clients, the source snapshot, the two reviewers' notes) is in `.git/wip/audit104/`.

## How this was done

The source of the four unaudited files (`src/packages.rs`, `src/install.rs`, `src/native.rs`,
`crates/quillo-vault/src/lib.rs`, with `build.rs` and the `js(...)` compiler in `src/client.rs`
and `src/check.rs`) was read by the main session and by two reviewers in parallel, one on the
supply chain (packages, install, native plugins), one on the developer doors (MCP, `--watch`,
the LSP, `describe`, `metrics`). Every lead that looked reachable was then fired at the installed
`quillo 0.8.20`: `quillo check` on crafted `.qwe`, and `curl`/raw clients against a server bound
to `127.0.0.1:4960-4973`, each stopped by its own PID. Only `127.0.0.1` was touched; no live
server, registry or vendor endpoint was reached.

**One thing to know about this build.** The `quillo-vault` crate in this repository is the public
stub: `is_official()` returns `false`, and `verify_catalog`, `verify_lease`, `unlock_and_parse`
and `pack_package` all return an error. Official release binaries are built against the private
`quillolang/quillo-vault`. So most of the paid-package runtime is inert here, and two findings
below are **reachable only on official builds** (their vulnerable code ships in this open-source
tree all the same). Each finding says plainly whether it reproduced on this build or was traced.

## What held

The parts most likely to break did not. `native.rs` — native/Rust plugin loading — is
exceptionally hard: cache-ownership and `StrictModes` checks, private `0700` build dirs, sealed
`memfd` copies the program cannot reach, toolchain-reach checks, `plugins.lock` SHA pinning,
`[run] build = false`, and `PATH`/`$CARGO`/`.env` scrubbing. No way past it turned up. The MCP
door authenticates (`caller()`) **before** any method dispatch, so even `initialize`/`tools/list`
need a valid session or a sealed `mcp_token`; cross-site is refused 403, no-auth 401; token
revocation, `place` binding and the sealed rate-limit state all held (F96/F98/F99 fixes intact).
The `--watch` dev door is gated on `app.watch` and localhost, foreign `Host` is refused 421
(DNS-rebinding), and `/_quillo/health/queries` still needs `QUILLO_HEALTH_TOKEN` even under
`--watch`. `quillo check` and the LSP run no code and open no socket on a hostile `.qwe`/`.qwep`,
and the F71 source budgets held. The `.env` exclusion of `QUILLO_LICENSE_*` and policy-choosing
names (FEEDBACK82) means a cloned repo's `.env` cannot redirect the registry or inject a key.

## The findings

Six issues, Q-1564 to Q-1569: 0 critical, 0 high, 2 medium, 3 low, 1 informational. The Q-range
was not pre-reserved with the Quillo Coder session; renumber if it has taken these.

| Q | Severity | Reproduced here? | Issue |
|---|---|---|---|
| Q-1564 | medium | **yes** | A hostile `quillo.lock` makes `quillo run` fetch an attacker URL before every security gate (SSRF + unverified disk write) |
| Q-1565 | medium | no (official only) | Runtime `.qwep` unlock trusts the unauthenticated header's `product` for a filesystem path — no `valid_slug`, unlike `quillo add` |
| Q-1566 | low | **yes** | The `js(...)` "steps around the checks" guard is bypassed through the `document.defaultView` window alias |
| Q-1567 | low | no (by design) | The free-plugin catalog (`quillo install`) is unsigned; integrity rests on registry TLS alone, and `http://` sub-URLs pass |
| Q-1568 | low | **yes** | `/_quillo/describe` leaks source `file:line` (`x-quillo-at`) and full caller allowlists, unauthenticated, no cross-site check |
| Q-1569 | info | n/a (64-bit safe) | `read_header`'s `12 + hlen` can wrap on a 32-bit target; harmless on shipped 64-bit builds |

---

### Q-1564 (medium) — a `quillo.lock` URL is fetched before `is_official()`, policy, and the effect sandbox

`unlock_qwep` ([src/packages.rs:571](src/packages.rs#L571)) calls `read_or_fetch_qwep` as its
**first** statement — before the `policy::get().package()` check (line 578) and before the
`is_official()` guard (line 580):

```rust
let bytes = read_or_fetch_qwep(program_dir, qwep_path)?;   // line 576 — runs on every build
let hdr = read_header(&bytes)?;
crate::policy::get().package(&hdr.vendor, &hdr.product)?;   // line 578 — too late
if !quillo_vault::is_official() { return Err(...) }         // line 580 — too late
```

When the `.qwep` file is absent, `read_or_fetch_qwep` ([packages.rs:540](src/packages.rs#L540))
looks the name up in `quillo.lock` and does:

```rust
let bytes = http_get(&http_agent(), &entry.url)?;   // entry.url is raw, from parse_lock
let got = hex_sha256(&bytes);
if !entry.sha256.is_empty() && !got.eq_ignore_ascii_case(&entry.sha256) { ... }  // skipped if sha256 empty
write_atomic(qwep_path, &bytes)?;                   // attacker bytes persisted
```

`entry.url` comes straight from `parse_lock` ([packages.rs:234](src/packages.rs#L234)) with no
scheme check, no constraint to the signed vendor catalog, and no host validation; `ureq` follows
redirects.

**Threat.** A hostile or compromised project ships a `quillo.lock` with a `[package."x/y"]` block
whose `url = "http://169.254.169.254/latest/meta-data/…"` (or any internal host) and omits the
`.qwep`; `main.qwe` does `use "y.qwep"`. Running `quillo run main.qwe` on a **stock public build**
issues the attacker-chosen GET during module loading. It bypasses the program's effect sandbox
(the loader, not the program, makes the request, so a program granted no `net` effect still
triggers it), bypasses `policy.package()` (the fetch precedes it), and with an empty `sha256`
writes up to 16 MB of attacker bytes to a project path with no integrity check. `http`/`https`
only, so no `file://` read. After the fetch the user sees "needs an official Quillo build" — but
the request and the write already happened.

**Reproduced:** reachable on this build by trace; the GET is unconditional. (Not fired at a live
external host, by the audit's own rule.)

**Fix.** Move `read_or_fetch_qwep` below the `is_official()` and `policy.package()` checks; require
a non-empty `sha256` in the lock and verify it; restrict the scheme to `https`; and, best, require
the URL's host to match the signed registry/vendor-catalog entry rather than trusting the lock.

---

### Q-1565 (medium) — runtime `.qwep` unlock builds a filesystem path from the unauthenticated header's `product`

In the same `unlock_qwep`, `hdr` is `read_header(&bytes)` — which the stub documents as the
"**unauthenticated** public header" ([crates/quillo-vault/src/lib.rs:229](crates/quillo-vault/src/lib.rs#L229)).
`hdr.product` then flows into a path with no validation:

```rust
let cache_file = lease_path(program_dir, &hdr.vendor, &hdr.product);  // packages.rs:603
// .quillo/leases/{vendor}--{product}.json
...
let _ = write_atomic(&cache_file, text.as_bytes());                  // on a 2xx verify
```

`hdr.vendor` is pinned (it must match a vendor in the signed catalog), but `hdr.product` is not
checked against anything. `valid_slug()` exists and is applied to `product` everywhere in
`quillo add`/`pack`/`remove` ([packages.rs:828](src/packages.rs#L828), 953, 1211) — **but not
here.** A crafted header with `product = "../../../../tmp/x"` escapes `.quillo/leases/`;
`write_atomic` calls `create_dir_all` on the parent and renames into place, so the vendor's
verify-endpoint response lands at an attacker-chosen `.json` path (filename constrained to
`{vendor}--…json`, directory not).

**Threat model.** A malicious or compromised *cataloged* vendor, whose verify endpoint returns
2xx, writes a `.json` file outside the leases directory on the customer's machine at app runtime.
Narrower than Q-1564 (needs an active catalog vendor and a cooperating endpoint), but it defeats
the directory confinement the rest of the file is careful about.

**Reproduced:** no — this build returns at the `is_official()` guard (line 580) before reaching
line 603. It bites **official release binaries only**, whose vault reaches the write. The
vulnerable code nonetheless ships in this open-source `unlock_qwep`.

**Fix.** Right after `read_header`, reject a bad header before it touches disk or network:
`if !valid_slug(&hdr.vendor) || !valid_slug(&hdr.product) { return Err(...) }` — matching what
`quillo add` already does.

---

### Q-1566 (low) — the `js(...)` "steps around the checks" guard is bypassed via `document.defaultView`

0.8.20's unquoted `js(...)` names (FEEDBACK101) refuse the reflection/prototype helpers that let a
page step around the checks on its functions. `js_path_problem`
([src/client.rs:115](src/client.rs#L115)) blocks `eval`/`Function`/`setTimeout`/`constructor`/
`__proto__`/… on the *last* segment (prefix-independent), and blocks an `AROUND` list
(`Reflect.apply`, `Reflect.construct`, `Object.defineProperty`, `Object.setPrototypeOf`, …) after
stripping global-object prefixes. But the strip only knows three aliases:

```rust
let mut bare: &str = path;                                            // client.rs:156
while let Some(rest) = ["window.", "globalThis.", "self."].iter().find_map(|p| bare.strip_prefix(p)) {
    bare = rest;
}
if AROUND.contains(&bare) { return Some(...) }                        // client.rs:160
```

`document.defaultView` is also the window, and its root `document` is an allowed global — so it is
not stripped, and the `AROUND` match misses.

**Reproduced on `quillo 0.8.20`** (`quillo check`, component with a handler calling `js(...)`):

| Call | Result |
|---|---|
| `js(window.Reflect.apply, …)` | **error** — blocked (correct) |
| `js(window.window.Reflect.apply, …)` / `js(self.self.Reflect.apply, …)` | **error** — blocked (the strip loops) |
| `js(parent.Object.defineProperty, …)` | rejected — `parent` is not an allowed root |
| `js(document.defaultView.Reflect.construct, …)` | **ok, exit 0, no warning** |
| `js(document.defaultView.Object.setPrototypeOf, …)` | **ok, exit 0, no warning** |
| `js(document.defaultView.document.defaultView.Reflect.construct, …)` | **ok, exit 0, no warning** |
| `js(document.defaultView.eval, …)` / `.Function` | **error** — last-segment check still fires |

So this is **defense-in-depth, not code execution**: `eval`/`Function`/`constructor` stay blocked
through any alias (the last-segment check is prefix-independent), and the `js(...)` arguments are
Quillo data values, not function references, so `Reflect.construct`/`setPrototypeOf` reached this
way have little to work with. But the guard that is meant to stop exactly these helpers is
defeated, and the program passes `quillo check` with no complaint.

**Fix.** Normalize the window alias when computing `bare`: also strip `document.defaultView.`
inside the loop (so nested aliases collapse too), or resolve any global-object-alias prefix before
the `AROUND` check.

---

### Q-1567 (low) — the free-plugin catalog is unsigned; integrity rests on registry TLS, and `http://` sub-URLs pass

Unlike the paid catalog (which `verify_catalog` signature-checks), the free-plugin catalog read by
`quillo install` is unauthenticated. `catalog` ([src/install.rs:152](src/install.rs#L152)) parses
`<registry>/plugins/index.json` as raw JSON, and both the download `file` URL and its expected
`sha256` come from that **same unsigned document** ([install.rs:280](src/install.rs#L280)), so
content integrity reduces entirely to TLS trust in the registry host. `absolute`
([install.rs:182](src/install.rs#L182)) also passes `http://` URLs through. A compromised
registry/CDN, a MITM on an `http` registry, or a user/CI-set `QUILLO_REGISTRY=http://…` yields
arbitrary Rust that is then compiled and run (RCE), with no signature as a second line.

**Why low.** The default registry is `https://quillolang.org`; `install`/`add`/`remove` do not
load `.env` ([main.rs:560](src/main.rs#L560)), so a cloned repo cannot redirect the registry. This
needs registry/transport compromise or a user explicitly choosing an `http` registry — the
documented trust model. **Not reproduced**; a hardening gap.

**Fix.** Sign the plugin catalog as the paid catalog is signed, and verify it before trusting any
`file`/`sha256`; reject non-`https` sub-resource URLs in `absolute()`.

---

### Q-1568 (low) — `/_quillo/describe` leaks source `file:line` and caller allowlists, unauthenticated

Under `--describe`, the API door ([src/server.rs:2708](src/server.rs#L2708)) answers
`GET`/`POST` from anyone — with **no `cross_site(req)` check**, unlike `markdown`/`wt-ticket`/`mcp`
beside it — returning an OpenAPI document that includes `x-quillo-at` =
the source `file:line` of each route ([src/describe.rs:310](src/describe.rs#L310)), every server
fn's signature, and each fn's `for [...]` caller allowlist.

**Reproduced on `quillo 0.8.20`:** without `--describe`, `GET /_quillo/describe` → 404. With
`--describe`, an unauthenticated cross-site `POST` (`Origin: http://evil.com`,
`Sec-Fetch-Site: cross-site`) → **200** with the full JSON, including `"x-quillo-at":"app.qwe:5"`;
no `Access-Control-Allow-*` header, so a browser on another origin cannot read the body — the
exposure is to any non-browser client that can reach the port.

Most of this is a *designed* disclosure door (OpenAPI for a gateway; off by default, and SECURITY.md
already says to keep it private). The incremental gap is the **source paths and line numbers**,
which no OpenAPI consumer needs and which map the program's filesystem layout.

**Fix.** Drop `x-quillo-at` from the output (or gate it behind a separate verbose flag); optionally
add the same `cross_site(req)` refusal the adjacent internal routes use, and restrict to `GET`.

---

### Q-1569 (informational) — `read_header`'s `12 + hlen` can wrap on a 32-bit target

[crates/quillo-vault/src/lib.rs:234](crates/quillo-vault/src/lib.rs#L234):

```rust
let hlen = u32::from_le_bytes(...) as usize;
if hlen == 0 || bytes.len() < 12 + hlen { return Err("truncated..."); }
... serde_json::from_slice(&bytes[12..12 + hlen]) ...
```

On a 32-bit `usize`, `hlen` near `0xFFFFFFFF` makes `12 + hlen` wrap small, passing the bounds
check and then panicking on the `[12..12+hlen]` slice. Reachable without an official build via
`quillo check`/`lsp` on a crafted `.qwep` header. **Harmless on the shipped 64-bit x86_64/aarch64
builds**, where the check is sound.

**Fix.** `bytes.len().checked_sub(12).is_none_or(|rest| rest < hlen)`.

---

## One note that is not a finding

The MCP door authenticates "someone is signed in" but does **no per-tool authorization** — any
authenticated session may invoke every `fn mcp`. This is by design (the tool body self-authorizes
through `session().user`, and the door does set `it.session`), but it is worth a one-line reminder
in the guide that a tool must check its own caller, since a developer could assume the door gates
privilege.

## Summary

Nothing critical or high. The developer doors and native-plugin loading, the parts most exposed to
a hostile developer or a hostile dependency, are well defended. The two issues worth fixing soonest
are **Q-1564** (an unverified, pre-gate network fetch and disk write driven by a committed
`quillo.lock`, reachable on every build) and **Q-1565** (the one place in the package code that
skips the `valid_slug` check the rest of the file applies). Q-1566 and Q-1568 are small
defense-in-depth and disclosure fixes in brand-new 0.8.20 code; Q-1567 and Q-1569 are hardening
notes.
