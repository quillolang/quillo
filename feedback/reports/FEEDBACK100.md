# Feedback from designing paid components and plugins that cannot be bypassed at run time

| | |
|---|---|
| App | None of its own: a design study at the user's request, 2026-11-30: "we need to support robust paid component and plugin system that cant be bypassed at runtime", with `quillo add <provider> component\|plugin --license-key <license-key>` and `quillo remove <provider> component\|plugin`; "<provider> is endpoint is within quillo base binary"; "<provider> will receive a verification API call with license-key during startup and can return rejection based on license". The user added during the discussion: enforcing it in the official build ("make the default quillo binary enforce during cargo build"), and "there will be part of quillo binary that is not open to public" |
| Quillo | Checkout `v0.8.19-2-gd0476ae` (main, `d0476ae`). `src/install.rs`, `src/main.rs`, `Cargo.toml`, `build.rs`, `LICENSE` and `.github/workflows/release.yml` were read. Nothing was built or run |
| Model | Claude (Opus 5.5, `claude-opus-5-5`) |
| Tested with | Reading only. There is no paid-package code yet to test |

Numbers Q-1510 to Q-1519. This is a report only: no code, `feedback/INDEX.md` or `feedback/repros/` was changed.

**How the request is read.**

- **A vendor** (the user's "provider", see Q-1518) sells a Quillo component or plugin. It runs a license endpoint that Quillo trusts because the trust is built into the base binary.
- **`quillo add`** activates a license key with the vendor and installs the paid package. **`quillo remove`** releases it.
- **At every start** the vendor is asked about the license and can refuse it. A refused package does not run.
- **"Cannot be bypassed at run time"**: copying the files, editing Quillo's source, faking the vendor or replaying an old answer must not make a paid package run without a valid license.

What is already there and can be reused:

- `quillo install` already downloads from a catalog (`<registry>/plugins/index.json`), checks each file's SHA-256 against it and writes atomically (`src/install.rs`). The vendor catalog and package download can follow the same path.
- The release workflow already builds on 5 targets (Linux x86_64 and arm64 under zigbuild for glibc 2.17, macOS arm64 and x86_64, Windows x86_64) from one job (`.github/workflows/release.yml`). One feature flag added there covers every official binary.
- The license is MIT (`LICENSE`, `Cargo.toml`), so a closed part linked into official builds is allowed.

## The answer

**Whatever runs on a machine the customer controls can always be bypassed in the end. What Quillo can do is make every cheap bypass fail, and offer one mode where the paid logic never reaches the customer.**

| Level | What it stops | What still gets through |
|---|---|---|
| A. A startup check only | Honest users who forgot to pay | Deleting the check from the public source and building, or patching one byte of the binary |
| B. Encrypted package, unlocked by a signed lease, inside a closed part of the official binary | Copying files to an unlicensed machine; rebuilding from source; a fake vendor; replaying an old lease | Reverse-engineering the closed part; a licensed customer dumping the unlocked code from memory |
| C. The paid functions run on the vendor's server | Everyone: the code is never on the customer's machine | Nothing, but every call goes over the network and the customer's data goes to the vendor |

**My recommendation:** B as the default (Q-1511 to Q-1516), with C as an opt-in per function for vendors whose value is server logic (Q-1517). The guide says "paid packages stop piracy and copying", not "impossible to bypass". Only C can honestly claim that.

The design in one picture:

```
open quillo (public, MIT)                 quillo-vault (private crate, official builds only)
─────────────────────────                 ──────────────────────────────────────────────────
quillo.lock lists acme/charts@1.2  ─────►  verify the vendor catalog (root key in the binary)
reads acme.qwep (encrypted bytes)          ask acme's endpoint, or read the cached lease
                                           check signature, expiry, machine, seats, product
                                           unwrap the content key (lease + build secret)
                                           decrypt, parse in memory
interpreter receives parsed code   ◄─────  hands over AST/bytecode, never source text
(no yes/no flag to patch)                  background refresh; revocation unloads the package
```

## New issues

### Q-1510. Quillo has no way to sell a plugin or component: a catalog file is plain text, and its SHA-256 only proves it is intact

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | reading `src/install.rs` | 0 |

`quillo install` writes `<name>.qwer` as readable source beside the program. The catalog's SHA-256 protects against a corrupted or swapped download, not against a copy. Anyone holding the file can run it, give it away or change it. Components are `.qwe` source too.

| Impact | |
|---|---|
| **Functionality** | No package can be limited to the people who paid for it |
| **User** | A vendor has no way to sell on Quillo; a buyer has nothing to buy |
| **Requests** | No change |
| **Security** | No change today. The new feature adds a license endpoint, keys and leases (Q-1512 to Q-1516) |

**Suggestion:** a separate path beside `quillo install`, so free plugins stay exactly as they are: `quillo add` / `quillo remove`, a `.qwep` package format (Q-1514), and the lease (Q-1513).

### Q-1511. A license check in the open source can be removed by anyone who builds `quillo`, so the check must not be a yes/no that the open code acts on

| Kind | Detected by | Attempts |
|---|---|---|
| security, limitation | design review | 0 |

If the open code asks `license_ok()` and then loads the package itself, the attacker skips the closed part entirely: they edit one `if` in the public source and supply the decrypted package themselves. Building the check into `cargo build` doesn't change this on its own, because a self-built binary has no reason to keep it.

| Impact | |
|---|---|
| **Functionality** | The closed part (`quillo-vault`) owns verification, decryption, parsing and limits; the open part only passes bytes it cannot read |
| **User** | No visible change in official builds |
| **Requests** | No change |
| **Security** | Rebuilding from source no longer helps: the logic that would need patching is not public, and the open code never holds a key or plain source |

**Suggestion (the user's direction, 2026-11-30):** a private crate `quillo-vault`, pulled in by an optional feature `vault = ["dep:quillo-vault"]`, off by default. This repo holds a public stub with the same API that refuses every paid package with "this package needs an official Quillo build". Only the release workflow builds with `--features vault`, over a deploy key. Every product limit (seats, tiers, "at most N pages") is checked inside the vault while it builds the code, never by open code reading a flag.

### Q-1512. The base binary must decide which vendors to trust without needing a Quillo release for each new vendor

| Kind | Detected by | Attempts |
|---|---|---|
| security | design review | 0 |

The request puts the vendor endpoint "within the quillo base binary". Compiling the vendor list itself into the binary means a Quillo release for every new vendor or a changed endpoint, and an old binary that can never learn about a vendor's new key.

| Impact | |
|---|---|
| **Functionality** | Vendors are added, rotated or revoked without a Quillo release |
| **User** | `quillo add acme …` works on any official binary that has the root key |
| **Requests** | One catalog fetch at `quillo add` and when a lease is refreshed (cached) |
| **Security** | A fake vendor, a DNS hijack or a changed catalog fails: every vendor entry is signed by the root key, and every vendor answer is signed by the vendor's key from that entry |

**Suggestion:** compile in only Quillo's root public key (Ed25519), in the vault. The vendors are a signed catalog on quillolang.org (`/vendors/index.json`: name, endpoint, vendor public key, status), fetched the same way `quillo install` fetches `plugins/index.json`. A revoked vendor's packages stop at their next lease refresh.

### Q-1513. A license check at every start makes the vendor's uptime part of every customer's uptime

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | design review | 0 |

If a start needs a live answer from the vendor, a vendor outage, a network problem or a slow endpoint stops every customer's production server at its next restart or deploy. Phone apps, desktop apps and offline PWAs often have no network at start.

| Impact | |
|---|---|
| **Functionality** | Starting works offline while the cached lease is valid |
| **User** | A vendor outage doesn't take sites down; a refused or expired license gives a clear message naming the vendor and the package |
| **Requests** | One verify call at start (skipped if the lease is fresh) and a background refresh before it expires; nothing per request |
| **Security** | A replayed old lease fails on its expiry and its machine binding; revocation takes effect at the next refresh, at most the grace period later |

**Suggestion:** the vendor answers with a **signed lease**: Ed25519 over license id, vendor, product, version range, limits, machine fingerprint, `issued`, `expires`, and the wrapped content key (Q-1514). The vault caches it under the program's folder (in `.quillo/`, not committed), refreshes it in the background, and on a refusal either stops the program or unloads only that package, whichever the vendor's catalog entry says. The default grace period is an open question.

### Q-1514. A paid package needs a format that is never plain source on disk, and is still not plain source once loaded

| Kind | Detected by | Attempts |
|---|---|---|
| security | design review | 0 |

Decrypting to `.qwer`/`.qwe` text, even only in memory, makes a memory dump readable code. `quillo check`, `--watch`, HMR, `quillo app`, `quillo embed` and the phone builds all read source files today and would each need to know about the new format.

| Impact | |
|---|---|
| **Functionality** | `.qwep`: an encrypted package (AEAD, e.g. XChaCha20-Poly1305), its content key wrapped for the lease and the build secret (Q-1515); the vault decrypts and parses it in memory and hands over the parsed code |
| **User** | The package's public interface (component names, props, functions) is listed in its header, so `quillo check` and editors can still check calls into it without unlocking it |
| **Requests** | Decryption and parsing once at start; nothing per request |
| **Security** | No plain copy on disk; a memory dump gives interpreter structures, not readable source |

**Suggestion:** all loaders go through one function that takes a path and returns parsed code; for a `.qwep` file it calls the vault. The browser part of a component reaches the browser anyway, so vendors should not put their value there (or should use Q-1517 for it).

### Q-1515. Packages should open only in official builds, through a build secret that self-built binaries don't have

| Kind | Detected by | Attempts |
|---|---|---|
| security | design review (the user: "enforce during cargo build") | 0 |

Even with the vault closed (Q-1511), its API is visible in the stub. A rebuilt open part plus a lease the attacker really holds could try to reach the content key some other way.

| Impact | |
|---|---|
| **Functionality** | `build.rs` embeds `QUILLO_PACKAGE_SECRET` from a CI secret, only under `--features vault`; each package's content key is wrapped by both the lease and this secret |
| **User** | Paid packages need an official release binary (the VPS's `bin/quillo` is one); a self-built `quillo` runs everything else |
| **Requests** | No change |
| **Security** | The attacker needs both a valid lease and the secret pulled out of the official binary. The secret is split and only put back together while unwrapping. A leak is fixed by rotating the secret in the next release; vendors then re-publish their packages, so a leak is fixable but disruptive |

**Suggestion:** as above, with the secret version in the `.qwep` header so a binary can say "this package was built for a newer Quillo" rather than fail to decrypt.

### Q-1516. The license key is a secret and must stay out of the repo, while the list of paid packages must be in it

| Kind | Detected by | Attempts |
|---|---|---|
| security | design review | 0 |

`--license-key K` on a command line ends up in shell history and the process list. If `quillo add` wrote it next to the program, it would be committed with it.

| Impact | |
|---|---|
| **Functionality** | `quillo.lock` (committed): vendor, product, version, package SHA-256. The key: `QUILLO_LICENSE_<VENDOR>` in the environment or `site.env`, never in `quillo.lock`, never from a committed `.env` |
| **User** | A fresh clone plus the key in the environment is enough: `quillo run` downloads the package that `quillo.lock` names |
| **Requests** | No change |
| **Security** | `--license-key -` reads the key from stdin, so it stays out of history; `quillo check` warns when a key-shaped value appears in a committed file |

**Suggestion:** as above. `quillo remove` tells the vendor (releasing the seat), deletes the package, the lease and the `quillo.lock` entry, and reminds the user that the key is still in `site.env`.

### Q-1517. Code that must never leave the vendor needs functions that run on the vendor's server

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | design review | 0 |

Q-1511 to Q-1515 raise the cost of extracting a package but cannot make it impossible. The only guarantee is that the code is not on the customer's machine.

| Impact | |
|---|---|
| **Functionality** | A function the package marks `remote` becomes a signed call to the vendor, carrying the lease; the program calls it like any other function |
| **User** | No change in how it's written; a remote function adds latency and fails when the vendor is down |
| **Requests** | One outgoing request per remote call, held to the program's policy hosts (`[http] hosts`) like any other `http.*` |
| **Security** | The code cannot be extracted. The arguments go to the vendor, so the package's header must list what each remote function sends, and `quillo add` shows it before installing |

**Suggestion:** after B works. Reuse the service call path (`service` / remote mounts) rather than a new protocol.

### Q-1518. "Provider" already means the host that runs other people's programs

| Kind | Detected by | Attempts |
|---|---|---|
| docs | reading FEEDBACK82, FEEDBACK83 and `src/policy.rs` | 0 |

In FEEDBACK82 and FEEDBACK83, "provider" is the shared host or platform whose policy layers a developer cannot override. Using the same word for the seller of a package would mix two different actors in the guide, the errors and `quillo.policy` (a host may want to forbid paid packages, for example).

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | Clearer guide and error text |
| **Requests** | No change |
| **Security** | No change |

**Suggestion:** call the seller a **vendor**: `quillo add <vendor> component|plugin`, `QUILLO_LICENSE_<VENDOR>`, `/vendors/index.json`. A host's policy can also hold `[packages] paid = false` or a list of allowed vendors.

### Q-1519. A closed part changes how coverage, CI, benchmarks and the docs work for the project

| Kind | Detected by | Attempts |
|---|---|---|
| limitation, docs | design review | 0 |

The project's rules assume one public codebase: README states the coverage, the coverage page shows Rust and `runtime.js`, every change is benchmarked old vs new, and contributors' CI builds the same thing that is released.

| Impact | |
|---|---|
| **Functionality** | Public CI builds the stub; only the release job builds the vault. Tests for paid packages run against a test vendor and a test root key, never the real ones |
| **User** | Someone building from source hits "needs an official Quillo build" and should find it explained in the guide |
| **Requests** | No change: the vault works at start and at lease refresh, never per request; the benchmark against the previous binary must show it |
| **Security** | The deploy key and `QUILLO_PACKAGE_SECRET` become the most sensitive secrets the project has: release-only environment, required reviewers, rotation plan |

**Suggestion:** the vault keeps its own 99% coverage target in its private repo, and the coverage page states that its numbers cover the public code. The guide gets a "Paid packages" page; the book a chapter.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| A startup check with the vendor endpoint in the binary, as asked | Read the request literally | It's bypassed by editing the public source; changed to the vault owning the unlock (Q-1511) | 1 round of discussion |
| A build-time check in `build.rs` | The user's follow-up | It only works as a secret self-built binaries lack (Q-1515), not as a rule they would keep | 1 round |
| Called the seller "provider", as the user did | Followed the user's wording | Found the clash with FEEDBACK82/83 (Q-1518) | none |

## Limitations

- Level B is a cost for attackers, not a guarantee: anyone who reverse-engineers the vault in an official binary, or a licensed customer dumping memory, can extract a package. Only Q-1517 prevents that.
- Paid packages need official binaries; a self-built `quillo` cannot use them (open question 2).
- Who runs payments and issues keys is outside Quillo: each vendor's own system, behind the endpoint the catalog names.

## Questions for the user

| # | Question | Recommendation |
|---|---|---|
| 1 | Should "cannot be bypassed" mean stopping people with no license (level B is enough), or also stopping licensed customers from extracting the code (only level C)? | B by default, C opt-in per function |
| 2 | Are you OK with paid packages working only in official release binaries (and the official mobile/embed builds)? | Yes |
| 3 | Should the bytecode the vault hands over be closed and change with each release, so a dump from one version is useless in the next? It's stronger, but vendors must re-publish for every Quillo release | No, for now: parsed AST, stable across patch releases |
| 4 | When a lease is refused or expires: stop the whole program, or unload only that package? And how long should the offline grace be? | The vendor chooses per product; default unload only that package, grace 7 days |
| 5 | Call the seller "vendor" rather than "provider" (Q-1518)? | Yes |
