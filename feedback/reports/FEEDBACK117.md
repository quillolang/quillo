# Feedback from auditing Quillo's cryptography for the post-quantum age

| | |
|---|---|
| App | None: an audit done at the user's request, 2026-12-09: "we need to harden quillo in the age of post quantum computing, audit for extreme security hardening". Four probe programs, kept as the repros of Q-1870, Q-1871, Q-1872 and Q-1877 |
| Quillo | `quillo 0.8.27 (7b229f2, 2026-12-09)`, the release build in `target/release`, on branch `feedback114-table` |
| Model | Claude (Fable 5.2, `claude-fable-5-2`) |
| Tested with | OpenSSL 4.1.0 (`s_client`, `s_server -trace`, which have ML-KEM) against `quillo run --https` on HTTP/1.1, HTTP/2 and HTTP/3: handshakes offering `X25519MLKEM768`, `SecP256r1MLKEM768`, `MLKEM768`, `X25519`, TLS 1.2 and 1.1, five TLS 1.2 cipher suites; `http.get` against an `openssl s_server` that takes `X25519MLKEM768` alone, and its ClientHello read from the trace; one start with a 32-hex-character `QUILLO_SECRET`; three handshakes and one `HEAD` to the live `quillolang.org`; `node feedback/run.mjs Q-1870 Q-1871 Q-1872 Q-1877` (4 open). Read: `Cargo.toml`, `Cargo.lock`, `deny.toml`, `src/h2srv.rs`, `h3srv.rs`, `wt.rs`, `fetch.rs`, `pg.rs`, `my.rs`, `svcauth.rs`, `session.rs`, `crypto.rs`, `push.rs`, `cluster.rs`, `install.rs`, `packages.rs`, `binary.rs`, `crates/quillo-vault` (the public stub), `.github/workflows/release.yml`, rustls 0.23.46's `crypto/ring` and `crypto/aws_lc_rs` in the cargo registry, the website's `guides/install.md` and `plugins/catalog.json` |
| Q-range | Q-1870 to Q-1889 is this report's block, after FEEDBACK116's Q-1850 to Q-1869. It uses Q-1870 to Q-1880 |

**Fixes (2026-12-11 and 12, branch `feedback117`, in 0.8.30):** the user answered the three
questions on 2026-12-11 and asked for the fixes in the suggested order. Q-1870 to Q-1877,
Q-1879 and Q-1880 are fixed, each with a note under its recommendation; Q-1878 (a plugin
set) and the audit of `quillo-vault` and Limer are their own reports, after the release.

When it was written: this is a report only. No source was changed and nothing is built. Four repros are saved in
`feedback/repros/` and all are open on 7b229f2. `feedback/INDEX.md` is not changed, as for
the earlier studies; `run.mjs --update` was not run. The plugin catalog (632 entries) was
searched before any "missing" below. Earlier decisions were searched
(`.git/wip/*/DECISIONS.md`, `CHANGELOG.md`, the reports, `feedback/INDEX.md`): nothing
speaks of post-quantum cryptography, ML-KEM, ML-DSA or the TLS groups.

Note on the gate: `main` is ahead of the last release (0.8.27) and the `table` layer is
unmerged. This audit touches no code, as FEEDBACK113 to 116 did not; its fixes should wait
for the gate.

## The answer

**Quillo's secret-key cryptography is already safe against a quantum computer. Its
public-key cryptography is not, anywhere: no TLS door offers a post-quantum key exchange,
and every signature Quillo trusts is one a quantum computer forges.**

There are two separate dangers, and they have different deadlines:

1. **Record now, decrypt later.** Someone who records today's TLS traffic can open it once
   a large quantum computer exists, because the key exchange (X25519, P-256, P-384) falls to
   Shor's algorithm. This is a danger to traffic sent **today**. The fix is a hybrid key
   exchange, `X25519MLKEM768` (X25519 and ML-KEM-768, FIPS 203, together). Quillo has none:
   Q-1870 (inbound), Q-1871 (outbound, the database links included), Q-1872 (no switch, no
   sight of it).
2. **Forged signatures.** Once that computer exists, Ed25519, ECDSA and RSA signatures can
   be forged. Nothing recorded today is harmed, but a key compiled into binaries already in
   the field cannot be changed afterwards, so the new keys must ship well before. Q-1873
   (the plugin catalog), Q-1874 (releases, which are not signed at all today), Q-1875 (JWT).

Measured on 7b229f2, the same on HTTP/1.1, HTTP/2 and HTTP/3:

| The client offers | Quillo's server answers |
|---|---|
| `X25519MLKEM768` alone | refused: `tls alert handshake failure` (alert 40) |
| `SecP256r1MLKEM768` alone, `MLKEM768` alone | refused, the same |
| `X25519MLKEM768`, then `X25519` | accepted with **X25519** (classical) |
| OpenSSL 4.1's own default order (hybrid first) | accepted, classical |
| TLS 1.2 with an ECDHE AEAD suite | accepted |
| TLS 1.1; TLS 1.2 with a CBC suite or RSA key exchange | refused |

The cause is one choice, read from the code: every rustls configuration in Quillo names
the `ring` provider (`src/h2srv.rs:297`, `src/fetch.rs:242`, `src/pg.rs:949`,
`src/wt.rs:73`, and the `ring` features of quinn, wtransport, mysql_async, tokio-rustls and
rcgen in `Cargo.toml`). rustls 0.23.46's `ring` provider has three groups: `secp384r1`,
`x25519`, `secp256r1`. Its `aws-lc-rs` provider has `X25519MLKEM768` first in its default
list. ring has no ML-KEM and no ML-DSA.

What needs no change is at the end, under "Edge cases checked that behave well".

**Limits of this audit.** It is of the cryptography only; FEEDBACK51, 71, 75, 104, 110 and
116 cover the rest of the security surface. The private `quillo-vault` crate (leases, the
`.qwep` cipher) is not in this repository and was not read: it needs the same audit. Limer,
the proxy in front of quillolang.org, is another project; one finding below is seen on it.
Key handling in memory (wiping keys, core dumps) was not audited. Nothing here was measured
against a quantum computer: the claims about what one breaks are the published ones (NIST
FIPS 203, 204, 205 and IR 8547).

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-1687 | `QUILLO_SECRET`'s length check, fixed in 0.8.24 for a short secret, still passes a 128-bit one without a word: Q-1877 below | 1 |
| Q-1567 | The catalog's Ed25519 signature (0.8.22) is the single classical anchor of Q-1873 | – |
| Q-1564 | The empty-`sha256` skip fixed in `unlock_qwep` (0.8.22) is still in `quillo add`: Q-1880 | – |
| Q-1854 | A start with no secret says nothing (FEEDBACK116, open): `--secure` is where Q-1872 and Q-1877 would be enforced | – |

## New issues

### Q-1870. No HTTPS door takes a post-quantum key exchange: HTTP/1.1, HTTP/2 and HTTP/3 refuse `X25519MLKEM768` and settle on X25519

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security, limitation | `openssl s_client` against `quillo run --https`; reading `src/h2srv.rs` and rustls | 1 |

**Measured.** A server started with `--https --tls-cert --tls-key` refuses a handshake that
offers only `X25519MLKEM768`, on TCP and on QUIC. Offered the hybrid first and X25519
second, it picks X25519. Browsers that offer the hybrid by default (current Chrome, Firefox
and Safari; not measured here) therefore get a classical key exchange from Quillo, with no
sign of it to anyone.

```sh
echo | openssl s_client -connect 127.0.0.1:18443 -tls1_3 -groups X25519MLKEM768
#   error ... tls alert handshake failure ... SSL alert number 40
echo | openssl s_client -connect 127.0.0.1:18443 -tls1_3 -groups X25519MLKEM768:X25519
#   Peer Temp Key: X25519, 253 bits      New, TLSv1.3, Cipher is TLS_AES_256_GCM_SHA384
```

The same server config serves HTTP/3 (`src/h3srv.rs:450`). WebTransport builds its own
through wtransport with the `ring` feature (`src/wt.rs`, read, not probed).

**Also measured on the live site.** `quillolang.org` (Limer in front) refuses
`X25519MLKEM768` alone, takes X25519, takes TLS 1.2, and its answer to `HEAD /` carries no
`Strict-Transport-Security`. That is Limer's TLS, not Quillo's, but it is the user's
production door.

Repro: `feedback/repros/Q-1870-no-https-door-takes-a-post-quantum-key-exchange/` (open).

| Impact | |
|---|---|
| **Functionality** | No change to what a program does. A client that requires a post-quantum group cannot connect at all |
| **User** | A visitor's browser offers the hybrid and silently gets less. An operator has no way to know or to change it |
| **Requests** | Every HTTPS, HTTP/3 and WebTransport connection Quillo ends is keyed by X25519 or a NIST curve alone |
| **Security** | Anyone recording the traffic today (passwords at sign-in, session cookies, personal and payment data, `server fn` calls) can read it once a large quantum computer exists. Forward secrecy does not help: the recorded handshake holds what Shor's algorithm needs |

**Recommendation:** move Quillo's rustls from the `ring` provider to `aws-lc-rs`, which
gives `X25519MLKEM768` first in the server's and client's lists and keeps X25519 for old
clients. This one change also fixes Q-1871, because every outbound door shares the provider.
The trade-off, none of it measured yet: aws-lc is C and assembly (a C compiler and CMake at
build time, NASM or prebuilt objects on Windows; the iOS, Android and musl builds must be
tried), the binary grows, `deny.toml` needs aws-lc's licences added, and under the "no
change slows Quillo" rule the handshake cost and the AES-GCM/ChaCha20 record speed must be
measured old against new. The hybrid ClientHello is about 1.2 KB larger and no longer fits
one packet, which a few old middleboxes mishandle. The alternative is to keep ring and add
the hybrid group with a pure-Rust ML-KEM crate behind rustls's `SupportedKxGroup` trait: no
C, but Quillo would then own glue code for a key exchange and depend on a younger ML-KEM
implementation. I recommend aws-lc-rs: it is the provider rustls itself ships as its
default and its ML-KEM is the FIPS-validated one.

**Question:** may Quillo take a C build dependency (aws-lc-rs) to get the hybrid key
exchange, or must the build stay Rust-only (ring plus a Rust ML-KEM)?

**Answered (the user, 2026-12-11):** yes, aws-lc-rs; try the iOS, Android, musl and Windows builds, and measure old against new. **Fixed** on branch `feedback117` (1c50f22, 0a9acee, 1b97722): one provider for every door (`src/tls.rs`), `X25519MLKEM768` first, X25519 and the NIST curves for a peer without it. Built for Linux x86_64 and arm64 (glibc and musl), macOS, Windows, iOS and Android. Measured, server instructions, old against new: a start with one HTTPS request +2.0%, 300 X25519 handshakes -0.2%, 300 handshakes where the client offers both (now the hybrid) +3.1%, P-256 alone +5.8%, TLS 1.2 -7.5%; the binary is 1.8 MB larger. The repro reads fixed.

### Q-1871. Outbound TLS offers no post-quantum key exchange: `http.get`, service calls, PostgreSQL and MySQL links

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security, limitation | `http.get` against `openssl s_server -groups X25519MLKEM768 -trace`; reading the drivers | 2 |

**Measured for `http.get`.** Against a server that takes the hybrid alone, the call fails
with `received fatal alert: HandshakeFailure`. The ClientHello offers three groups:
`x25519`, `secp256r1`, `secp384r1`. The same program gets 200 when the server takes X25519.

**Read from code, not probed:** the other outbound doors use the same provider and so offer
the same groups: calls between services and the JWKS fetch (`src/svcauth.rs`, ureq),
PostgreSQL (`src/pg.rs:949`), MySQL/MariaDB (`mysql_async` with `default-rustls-ring`),
`quillo install`, `quillo add` and the runner download of `quillo build --binary --target`,
push services, HTTP/3 fetches (`src/fetch.rs:880`).

Repro: `feedback/repros/Q-1871-outbound-tls-offers-no-post-quantum-key-exchange/` (open).

| Impact | |
|---|---|
| **Functionality** | A call to a server that requires a post-quantum group fails. Everything else works as before |
| **User** | No change seen. The error for a post-quantum-only server is a bare `HandshakeFailure` that does not say why |
| **Requests** | Every outbound TLS link is classical, even to a peer that offers the hybrid (Cloudflare, Google and AWS endpoints do) |
| **Security** | The database link is the worst case: it carries every row and every query, and where the database is on another machine a recording of it is the whole database over time. Payment and identity APIs called with `http.post` are the same |

**Recommendation:** the fix of Q-1870, applied to every client config: `fetch.rs`,
`pg.rs`, and the three crates that build their own (ureq, mysql_async, wtransport), each of
which must be checked to take the new provider and not fall back to ring. Trade-off: the
same as Q-1870, plus one check per crate. Until then the guide can say what holds today: a
database on another machine should sit behind a link that is itself post-quantum
(WireGuard with a pre-shared key, or a private network), because Quillo's TLS to it is not.

**Fixed** on branch `feedback117` (1c50f22), with Q-1870: `http.*`, calls between services, push, `quillo install`, `quillo add`, the runner download, PostgreSQL and MySQL/MariaDB all offer the hybrid first; every `ureq` agent is made by `tls::agent()`. Not built: an option that *requires* the hybrid on an outbound call. The repro reads fixed.

### Q-1874. A release is checked only against a `.sha256` from the same place; nothing is signed

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | reading `.github/workflows/release.yml`, `guides/install.md`, `src/binary.rs` | 1 |

**Read from code.** The release workflow writes `<asset>.sha256` beside each asset
(`release.yml:186`) and uploads both to the GitHub release. The install guide tells the
reader to check the download with `shasum -c` against that file. `quillo build --binary
--target` downloads a runner and its `.sha256` from the same release base and compares them
(`src/binary.rs:1445-1476`). No asset carries a signature, classical or post-quantum.

A hash from the same origin proves the download was not cut short. It proves nothing about
who made it: whoever can replace the archive (a taken-over GitHub account or token, a
mirror set with `QUILLO_RELEASE_BASE`, later a forged TLS certificate) replaces the hash
with it. This is a gap **today**, with no quantum computer needed. It is in this report
because the post-quantum fix (Q-1873) and this fix are the same key and the same code.

No repro: the finding is the absence of a signature in the release, which a program cannot
show.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A developer who follows the guide believes the download is verified. A `--binary --target` build embeds a downloaded runner into the developer's own product |
| **Requests** | No change |
| **Security** | A replaced release runs as the server, with the database and every secret. A replaced runner ships inside every binary a developer builds for another platform, a supply-chain step from one account to many products |

**Recommendation:** sign every release asset with an offline release key and have Quillo
verify the signature where it downloads its own parts (`--binary --target`); publish the
public key in the guide and in the binary. Use the hybrid of Q-1873 from the first day so
it is done once. GitHub's artifact attestations can be added as well for provenance, but
they are classical (ECDSA) and tie trust to GitHub. Trade-off: the release needs a signing
step that CI cannot do alone if the key stays offline, so each release gains one manual
step on the user's machine (as the catalog has had since Q-1567).

**Fixed** on branch `feedback117` (99dd64d), with Q-1873 and by the same keys: each release has `SHA256SUMS`, signed by Ed25519 and ML-DSA-65; `quillo build --binary --target` takes a runner only when both hold, the manifest is this version's and names the archive. `scripts/sign-release.mjs` is the release's one manual step; `QUILLO_RELEASE_KEY` names a mirror's own keys. The public keys are `src/keys/*.pem`.

**Changed (2026-12-16), by the user's decision of 2026-12-15 (separate keys; see Q-1873):** on branch `feedback123-130` (a7a0cf1) a release is signed with two keys of its own, `~/.config/quillo/release-signing.pem` and `~/.config/quillo/release-mldsa65.pem` on the release machine, made on 2026-12-16 and in no repository. `quillo build --binary --target` holds a manifest to `Keys::releases()` (`src/keys/quillo-release-ed25519.pem`, `src/keys/quillo-release-mldsa65.pem`); what the catalog's keys signed is refused as a release, by each scheme (measured with the manifest of 0.9.3 as published: its signatures hold by the keys of then and are refused by the releases' keys). `scripts/sign-release.mjs` refuses the catalog's keys. A Quillo takes a runner of its own version only, so 0.9.3 and before are as they were. The website's side (the two key files at `/keys/`, the install guide, the plugin CI's choice of keys by version) is its branch `feedback117-release-keys` (9ae958d), to merge with the 0.9.4 release.

### Q-1873. The plugin catalog's trust is one Ed25519 key compiled into the binary, with no second key and no way to rotate it

| Kind | Detected by | Attempts |
|---|---|---|
| security, limitation | reading `src/install.rs` | 1 |

**Read from code.** `quillo install` checks `plugins/index.json.sig` against `CATALOG_KEY`,
one Ed25519 public key in the source (`src/install.rs:34`, `signed_by` at `:199`). The
catalog then names each plugin's SHA-256. A plugin is Rust that cargo builds and the
program loads, so the catalog decides what code runs on a developer's machine and server.

Ed25519 is forged by a quantum computer from the public key alone, and this public key is
in every binary. Three things make it worse than its one line suggests:

- there is **one** key, a constant: a release cannot name a second key, so the key cannot
  be rotated without stranding every older binary, and a lost or stolen key has no
  revocation;
- binaries already installed keep trusting it for as long as they run, so the replacement
  must ship long before the old key is unsafe;
- the vendors index of paid packages is root-signed with Ed25519 too (Q-1512), inside the
  private vault, which this audit did not read.

What already holds: a plugin pinned by hash (`name@sha256:…` in the policy, `quillo.lock`)
stays safe, because SHA-256 is not broken by a quantum computer. The exposure is the
catalog, which is where new hashes come from.

No repro: forging the signature needs the computer that does not exist yet.

| Impact | |
|---|---|
| **Functionality** | No change today |
| **User** | No change today. After a key change with no overlap, older `quillo` binaries could not install plugins |
| **Requests** | `quillo install` fetches one more `.sig` if a second signature is added |
| **Security** | Today: safe against classical attackers, as FEEDBACK104 found. Later: whoever can forge Ed25519 and stand between a developer and the registry (or take the registry) decides the code every `quillo install` builds and runs |

**Recommendation:** make the catalog doubly signed and the key a list. (1) `CATALOG_KEY`
becomes a small set of accepted keys, so a release can add the next key while the old one
still works. (2) Add a second signature file with a post-quantum scheme and require **both**
to verify: ML-DSA-65 (FIPS 204; 3.3 KB signatures, fast) or SLH-DSA (FIPS 205; hash-based,
the most conservative assumption, 8 to 30 KB signatures and slow signing, which does not
matter for one file a day). Trade-off: ring has neither, so this rides on Q-1870's choice
(aws-lc-rs carries ML-DSA; its API should be checked at build time) or needs a Rust crate
for verification only, which is small. The signing tool on the website
(`tools/sign-catalog.mjs`) needs the same scheme.

**Question:** one offline key pair per scheme for both the catalog and the releases
(Q-1874), or separate keys for each?

**Answered (the user, 2026-12-11):** one key pair per scheme for both. **Fixed** on branch `feedback117` (99dd64d): `src/signed.rs` is the one verification path; each scheme has a list of accepted keys; the catalog needs `index.json.sig` (Ed25519) and `index.json.mldsa.sig` (ML-DSA-65, verified by aws-lc-rs); `--registry-key` takes one key or two. The ML-DSA-65 private key was made on the user's machine on 2026-12-12 and is in no repository. Left as it was: a catalog has no date in it, so an older signed catalog is still taken (its hashes are of files that were once the registry's).

**Answered again (the user, 2026-12-15, decision 14 of the FEEDBACK123-130 batch):** separate. The catalog keeps the two keys it has; releases get a new pair. Built on branch `feedback123-130` (a7a0cf1), see Q-1874. Why it matters: the catalog is signed after every change to a plugin and at least every 30 days (FEEDBACK125, Q-2032), a release a few times a year, so the keys in daily use no longer sign a runner.

### Q-1872. No option sets the least TLS version or the key-exchange groups, and nothing tells a program or the log what a connection settled on

| Kind | Detected by | Attempts |
|---|---|---|
| limitation, security | `openssl s_client -tls1_2`; `quillo run --help`; `quillo check` | 1 |

**Measured.** TLS 1.2 is accepted (three ECDHE AEAD suites; CBC and RSA key exchange are
refused, which is right). TLS 1.2 has no post-quantum key exchange at all, so a client that
speaks only 1.2 is classical whatever Q-1870 does. `quillo run --help` has no option that
names a TLS version or a group. `request` has `protocol` and `scheme` and no TLS field
(`request.tls` is a check error). The log and `/metrics` say nothing of the handshake.

So after Q-1870 is fixed an operator still could not (a) refuse classical-only clients on a
site that needs it, (b) count how many visitors still connect classically before deciding,
or (c) let a program refuse a sensitive route over a classical connection.

Repro: `feedback/repros/Q-1872-no-option-sets-the-least-tls-version-or-group/` (open).

| Impact | |
|---|---|
| **Functionality** | No change today; three missing controls |
| **User** | An operator cannot see or set the strength of the door they run |
| **Requests** | With a "require" setting, a client without the hybrid is refused at the handshake |
| **Security** | Without a floor, the weakest thing a client offers is what it gets. Without counts, nobody can tell when requiring the hybrid became safe to switch on |

**Recommendation:** three small parts. (1) `--tls-min 1.3` and policy `[run] tls_min`.
(2) `--post-quantum prefer|require` (policy `[run] post_quantum`), `prefer` being the
default once Q-1870 is in; outbound, the same word as an option of `http.*` and of the
database URL for links that must not fall back. (3) `request.tls` (`version`, `cipher`,
`group`) and a `quillo_tls_handshakes_total{version,group}` metric. FEEDBACK116's
`--secure` should then imply `--tls-min 1.3`; whether it implies `require` is a call
about old clients. Trade-off: `require` locks out browsers from before 2024-2025 and most
non-browser clients (curl with an old TLS library, older SDKs); the metric is what tells
the operator how many.

**Question:** should `--secure` (FEEDBACK116) require the post-quantum key exchange, or
only prefer it and require TLS 1.3?

**Answered (the user, 2026-12-11):** `--secure` prefers the post-quantum key exchange and requires TLS 1.3; it does not require post-quantum. **Fixed** on branch `feedback117` (d71daeb, 5bc56ef): `request.tls` (`{ version, group, cipher }`), `quillo_tls_handshakes_total{version,group}`, `--tls-min 1.2|1.3`, `--post-quantum prefer|require` (HTTPS, HTTP/3 and WebTransport), the policy's `[run] tls_min` and `[run] post_quantum` as forced values, and TLS 1.3 only under `--secure`. HTTP/3 says the version alone: quinn does not give the group. The repro reads fixed.

### Q-1875. A service's JWT rules take RS256, ES256 and EdDSA, with no way to name which, and no post-quantum algorithm

| Kind | Detected by | Attempts |
|---|---|---|
| limitation, security | reading `src/svcauth.rs` | 1 |

**Read from code.** `verify_jwt` (`src/svcauth.rs:788`) takes `HS256` with the rules'
secret, and `RS256`, `ES256`, `EdDSA` with a key from the rules' JWKS. The token's own
header chooses among them. `JwtRules` has `issuer`, `audience`, `jwks`, `secret` and no
list of algorithms. Any other algorithm is refused with "a token signed with X, which is
not taken".

Two consequences. First, a program cannot say "EdDSA only": if the identity provider's JWKS
holds an old RSA key beside the new one, tokens under the old key are still taken. (The
classic confusion attack does not work here: HS256 is checked against the secret only,
never against a JWKS key. That part behaves well.) Second, all three public-key algorithms
are forged by a quantum computer, and when identity providers move to ML-DSA tokens, Quillo
will refuse them until a release adds it.

No repro: it needs a JWKS server and signed tokens; the behaviour is read from the match
arms.

| Impact | |
|---|---|
| **Functionality** | Tokens signed with a post-quantum algorithm are refused |
| **User** | A developer cannot narrow what their service takes |
| **Requests** | No change |
| **Security** | Today: no way to retire a weak key type on Quillo's side. Later: a forged token is a forged caller identity for `accept_calls`, so one service can be made to act for any other |

**Recommendation:** add `algs: ["EdDSA"]` to the `jwt { }` rules now (default: what is
taken today, so nothing breaks), and add the ML-DSA JOSE algorithms when the provider
chosen in Q-1870 has them. For calls between a system's own services, the guide should
prefer what is already quantum-safe: the shared-secret and per-caller-key signatures are
HMAC-SHA256. Trade-off: one more option to document; none at run time.

**Fixed** on branch `feedback117` (76b7112): `algs` in the `jwt` rules, checked before a token's signature; ML-DSA-44, ML-DSA-65 and ML-DSA-87 tokens (RFC 9964, `AKP` keys) are verified.

### Q-1877. A `QUILLO_SECRET` of 32 hex characters (128 bits) passes the length check, which counts characters and asks for "32 random bytes"

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | a start with `QUILLO_SECRET=$(openssl rand -hex 16)` | 1 |

**Measured.** `secret_problems` (`src/crypto.rs:124`) warns when the secret's text is
shorter than 32 characters. Its message asks for "at least 32 random bytes" and suggests
`openssl rand -hex 32`, which is 64 characters. A secret of 32 hex characters is 16 random
bytes, 128 bits, and starts with no warning. A UUID (36 characters, 122 bits) passes too.

Against a quantum computer the working rule for secret keys is 256 bits, because Grover's
search halves the exponent. A 128-bit key is still far out of reach in practice, so this is
low. But it is the one key everything hangs from: session cookies, seals, MCP token
digests and the VAPID key are all derived from it, and one signed cookie is enough to test
guesses offline. The check and its own message also disagree.

Repro: `feedback/repros/Q-1877-a-128-bit-secret-passes-the-length-check/` (open).

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | An operator who made a 128-bit secret is told nothing |
| **Requests** | No change |
| **Security** | The master key can be at half the intended strength without a word. A short secret (under 32 characters) is a warning only and the server starts |

**Recommendation:** warn below 43 characters (32 bytes as base64url; 64 as hex), say
"characters" where characters are counted, and have `--secure` refuse instead of warn. The
same for `QUILLO_SERVICE_SECRET` and `LIMER_ADMIN_SECRET`, which the function already
covers. Trade-off: deployments with a 32-to-42-character secret get a new warning; changing
the secret ends every session once.

**Fixed** on branch `feedback117` (76b7112): the limit is 43 characters, counted and said as characters, for the three secrets; under `--secure` the same limit refuses (FEEDBACK116's Q-1854 had 32, not yet released). To confirm with the user: a deployment whose secret has 32 to 42 characters now gets the warning at each start. The repro reads fixed.

### Q-1876. Web Push is classical by its standard: a notification's text can be read later, and the guide does not say so

| Kind | Detected by | Attempts |
|---|---|---|
| docs, limitation | reading `src/push.rs` | 1 |

**Read from code.** `notification.send` follows RFC 8291 and RFC 8292 as it must: an
ephemeral ECDH on P-256 with the browser's key, HKDF, AES-128-GCM, and a VAPID token signed
with ES256 (`src/push.rs:1087-1101`, `:1117`). Quillo cannot change this; the browsers and
push services define it. So a push message recorded in transit, or kept by the push
service, can be read once P-256 is broken, and AES-128 is the one place Quillo uses a
128-bit cipher.

One part behaves well: the VAPID private key is made from the session key through
HKDF-SHA256, so recovering it from its public key (which every subscribed browser holds)
gives nothing about `QUILLO_SECRET`.

No repro: a documentation finding.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A developer may put an account number or a one-time code in a notification believing it end-to-end safe for good |
| **Requests** | No change |
| **Security** | The text of notifications is long-term readable by whoever stored them, the push service first. A forged VAPID token lets someone else send through the site's subscriptions at the push service |

**Recommendation:** two sentences in the guide's notification section and the book: a
notification should carry "you have a new message" and a link, not the secret itself; the
page it opens is fetched over Quillo's own TLS. Trade-off: none.

**Fixed** on branch `feedback117` (3cd385a): "What a notification should say" in the guide's Notifications section and the book.

### Q-1878. The catalog has no post-quantum plugin: every public-key plugin is classical

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | searching `plugins/catalog.json` (632 entries) and the plugin sources | 1 |

**Measured by search.** Nothing in the catalog, the plugin sources or the guides matches
ML-KEM, Kyber, ML-DSA, Dilithium, SLH-DSA, SPHINCS or "post-quantum". The public-key
plugins are Signatures (Ed25519), age (X25519), HPKE (RFC 9180's classical KEMs), Crypto
box (X25519), RSA, PASETO (v4.public is Ed25519), OpenPGP, Passkeys and HTTP Signatures.
The secret-key ones are fine as they are: Encrypt is AES-256-GCM, Hashes has SHA-2, SHA-3
and BLAKE2, and the builtins `crypto.hmac`, `crypto.sha256` and `crypto.token` (32 bytes by
default) need no change.

So a program that must keep data confidential for many years (health, legal, identity
documents shared between users) can do it with a shared secret key today, and cannot do it
with public keys.

No repro: an absence.

**Answered (2026-12-12):** the set is in the catalog and live: ML-DSA, ML-KEM, SLH-DSA,
Hybrid signatures and Post-quantum HPKE, each checked against OpenSSL 4.1 or the
standard's vectors. Its report is [FEEDBACK120](FEEDBACK120.md).

| Impact | |
|---|---|
| **Functionality** | No post-quantum signing or public-key encryption is available to a program |
| **User** | A developer with a compliance deadline (the US and EU timelines ask for migration plans now and completion around 2030-2035) has nothing to point to |
| **Requests** | No change |
| **Security** | Data encrypted to an X25519 or RSA key with these plugins and stored is in the record-now-decrypt-later set, at rest, for as long as it is kept |

**Recommendation:** plugins, not builtins, in a set with its own report as the plugin rule
asks: `ml-kem` (keys, encapsulate, decapsulate), `ml-dsa` and `slh-dsa` (keys, sign,
verify), and a hybrid mode for the two that people will reach for first: HPKE with X-Wing
(X25519 with ML-KEM-768) and Signatures with Ed25519 and ML-DSA together. Trade-off: the
Rust crates for these are young; each plugin's page should name its crate and whether it
has been audited.

**Open:** a plugin set with its own report, after the 0.8.30 release (the gate: no next report before `main` is released).

### Q-1879. Nothing in the guide, the book or the website says what cryptography Quillo uses or where it stands on post-quantum

| Kind | Detected by | Attempts |
|---|---|---|
| docs | `grep` over `USERGUIDE.md`, `book/chapters`, the website's guides | 1 |

There is no single place that lists Quillo's algorithms. An operator answering a security
questionnaire, or planning a migration, has to read the source as this audit did. The table
under "Edge cases checked that behave well" and the findings above are that list.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | An operator cannot answer "is it quantum-safe?" or "which algorithms?" from the documentation |
| **Requests** | No change |
| **Security** | No change in itself. Without the list, a weak spot behind a proxy or a database link is not noticed |

**Recommendation:** a "Cryptography" section in the guide and the book: each door, its
algorithm, whether a quantum computer breaks it, and what the operator should do meanwhile
(a proxy that offers `X25519MLKEM768` in front, TLS 1.3, HSTS through `site_headers`, a
256-bit secret, hash-pinned plugins, nothing secret in a notification). Kept in step with
each release, as the coverage figure is. Trade-off: one more page to keep in sync.

**Fixed** on branch `feedback117` (3cd385a): "Cryptography" in the guide and the book's chapter 64; the website's guides follow with the 0.8.30 release.

### Q-1880. `quillo add` takes a package whose vendor catalog entry has no `sha256`

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | reading `src/packages.rs` | 1 |

**Read from code.** In `add_main`, the download is compared with the vendor catalog's
hash only when the entry has one: `if !sha_expected.is_empty() && !got_sha.eq_…`
(`src/packages.rs:1127`). An entry with no `sha256`, or a vendor catalog changed in
transit to drop it, is written and locked under whatever hash the download has. The vendor
catalog itself (`catalog.json` at the vendor's endpoint) is fetched over TLS and, as far as
the public code shows, not signed; the lease is checked by the vault. FEEDBACK104's Q-1564
closed the same skip in `unlock_qwep` and left this one. Official builds only (the stub
returns before this line), so it was not run.

| Impact | |
|---|---|
| **Functionality** | No change for a vendor that states hashes |
| **User** | A developer's `quillo.lock` records a hash nobody vouched for |
| **Requests** | No change |
| **Security** | The package's integrity rests on TLS to the vendor alone (classical, Q-1871) and on whatever the private vault checks inside the `.qwep`. If the vault authenticates the payload under the lease, this is low; that could not be confirmed here |

**Recommendation:** refuse an entry with no valid `sha256` (`is_valid_sha256` is already
there), as `unlock_qwep` does. Trade-off: a vendor whose catalog omits the hash must add
it.

**Fixed** on branch `feedback117` (76b7112): `package_sha_problem`; an entry with no SHA-256 is refused and nothing is written. The call sits past the public build's stub, so only the function is tested here.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| `route GET "/" { return "hello" }` | habit from other frameworks | "expected a path starting with `/` after the method"; the form is `route GET / = "hello"` | 1 check |
| `fetch("https://…", { ca: … })` | JavaScript habit | "unknown name `fetch`"; it is `http.get(url, headers, options)` | 1 check |
| A self-signed certificate as both CA and server certificate for the outbound probe | the shortest openssl line | the classical control failed with "the server's certificate is a CA certificate", which would have made the repro unfixable; the repro now makes a CA and a leaf | 1 run |
| `ca:` pointing into `/tmp` | `mktemp` habit | "ca: path must stay inside the program's folder" (a good refusal); the repro keeps its CA in its own folder | 1 run |
| `request.tls ?? "nothing"` in the Q-1872 probe | to show the field is absent | a check error, so the server never started and the script printed "TLS 1.2: refused" for a server that was not there | 1 run |

## Limitations

- **Certificates stay classical for now.** A post-quantum key exchange fixes the recording
  danger, which is the urgent one. Post-quantum certificates (ML-DSA in X.509) are not yet
  issued by public CAs, so the server's own signature in the handshake stays ECDSA or RSA
  whatever Quillo does. That is a forgery danger for later, not a reading danger for now.
  The `--watch` certificate (rcgen, ECDSA) is local and short-lived and needs no change.
- **Behind a proxy, the proxy decides.** Where Limer, nginx, Caddy or a CDN ends TLS,
  Q-1870 is that proxy's to fix. Limer needs its own item (the live site shows it).
- **SCRAM and the database passwords** are hash-based and not at risk from Shor; the link
  they travel on is Q-1871.
- **Password hashing** (Argon2id, 19 MiB, 2 passes, the library's default and OWASP's
  minimum) is not a quantum concern: a memory-hard function is not sped up usefully by
  Grover. The parameters are fixed in the code; raising them is ordinary hardening, outside
  this report.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| TLS 1.1 and older | refused (measured) |
| TLS 1.2 with CBC (`ECDHE-ECDSA-AES128-SHA`) or RSA key exchange (`AES128-GCM-SHA256`) | refused (measured); only ECDHE with AES-GCM or ChaCha20-Poly1305 is taken |
| TLS 1.3 cipher | `TLS_AES_256_GCM_SHA384` chosen (measured): 256-bit, quantum-safe once the key exchange is |
| 0-RTT early data | off (rustls's default, `max_early_data_size` 0; read): no replay door |
| Session cookie | HMAC-SHA256 under a 256-bit key derived from `QUILLO_SECRET`, compared in constant time, bound to mount and tenant (read; cookie seen: `__Host-` prefix, `HttpOnly; Secure; SameSite=Lax`). Not broken by a quantum computer |
| Calls between services, cluster announcements, seals, MCP token digests | HMAC-SHA256 (read): quantum-safe |
| JWT `HS256` against a JWKS key (algorithm confusion) | not possible: HS256 uses the rules' secret only (read) |
| JWT with `alg: none`, no `exp`, RSA under 2048 bits | refused (read) |
| Plugin and package pins, `quillo.lock`, `quillo.confirmed`, the runner cache | SHA-256 (read): quantum-safe as hashes |
| `crypto.token()` | 32 bytes from the operating system by default (read): 256 bits |
| Request and call ids | the system's generator, each byte used once and wiped (read) |
| The VAPID key's derivation | HKDF-SHA256 from the session key: breaking the P-256 key reveals nothing of the secret (read) |
| PostgreSQL on another machine | `verify-full` by default, so the link is at least authenticated and encrypted classically (read) |
| MySQL/MariaDB on another machine | TLS required by default (read, and the driver's own tests) |
| A `ca:` file outside the program's folder | refused with the option that allows it (measured, by accident) |
| The catalog's own Encrypt plugin | AES-256-GCM: quantum-safe for data kept under a secret key |

## Suggested order

1. Q-1870 with Q-1871 (one provider change, measured old against new), then Q-1872's
   `request.tls` and metric so its effect can be seen.
2. Q-1874 with Q-1873 (one signing scheme, one verification path), before the next
   release that people will keep for years.
3. Q-1877 and Q-1880 (a few lines each), Q-1875's `algs:`.
4. Q-1876 and Q-1879 (documentation), Q-1878 (a plugin set with its own report).
5. The same audit for the private `quillo-vault` crate and for Limer.
