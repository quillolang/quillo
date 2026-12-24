# Feedback from auditing quillo-vault and Limer for post-quantum hardening

| | |
|---|---|
| App | None: an audit of two things FEEDBACK117 left out. The private `quillo-vault` crate (leases, the vendor catalog, the `.qwep` cipher) at `6f35276`, with the code in Quillo that calls it (`src/packages.rs`, `build.rs`, `.github/workflows/release.yml`); and Limer, the proxy in front of quillolang.org, at `df66bde` (source) and as it runs on the VPS |
| Quillo | `quillo 0.8.30 (098900e, 2026-12-12)`, the released macOS arm64 binary, which links the private vault (its text holds the vault's messages, not the stub's); source read at `3e1d1a6` |
| Model | Claude (Fable 5.2, `claude-fable-5-2`) |
| Tested with | A probe program built against the private crate (machine ids under four environments, version ranges, the bytes a lease is signed over, a header length of 2^32 - 1); OpenSSL 4.1.0 `s_client` against `quillolang.org:443` (eight groups, four TLS versions, the certificate, the answer's headers); Limer `df66bde` built from `git archive` against OpenSSL 3.6.4 and run on `localhost:18931` with `tls internal`, seven group offers; on the VPS, read only: `openssl version`, `ldd /usr/local/bin/limer`, `limer version`, and the lines of `/etc/limer/Limerfile` that name TLS, headers or the admin API |
| Q-range | Q-1950 to Q-1969 is this report's block, after FEEDBACK120's Q-1930 to Q-1949. It uses Q-1950 to Q-1964 (Q-1964 added 2026-12-16, found while fixing Q-1961) |

What is already right. The vault's secret-key parts need nothing for a quantum computer:
ChaCha20-Poly1305 with 256-bit keys, SHA-256 for the two key derivations, 96-bit random
nonces under keys that are themselves random per package. The package's header is the
cipher's associated data, so a changed header fails the unlock. Limer's admin secret is at
least 16 characters, compared in constant time, with bans for wrong ones; its upstream TLS
checks the server's name; its certificates' keys are written with mode 0600. Quillo's own
outbound TLS, which carries a lease from the vendor, has offered the hybrid key exchange
since 0.8.30 (FEEDBACK117, Q-1871).

**State (2026-12-12):** the three questions were answered by the user the same day ("proceed
with your recommendations") and their three items are done: Q-1950's two signatures (branch
`feedback121`, the site's files live), Q-1960's OpenSSL under Limer (live), Q-1962's HSTS
(live). Since then, on branch `feedback123-130` (the user's decision 19 of 2026-12-15: one
at a time, each with tests): Q-1951, Q-1954, Q-1955, then Q-1952, Q-1956, Q-1957 and Q-1959
(the private crate's branch `feedback121` and Quillo's side), then Q-1953's first step and
Q-1958 (the website's branch `feedback121-lease-format`, not live), each recorded under
its finding, then Limer's Q-1963 and Q-1961, with Q-1964 found beside it (Limer's branch
`feedback121`, `8fb876d`: on Limer's `main` since 2026-12-16, by the user's answer under
Q-1964; not deployed). Q-1953's second step is built too
(branch `lease-format-2`, on main since 2026-12-24, by the user's answer of that day).
The other findings are open. At the time of the audit nothing had been changed in
`quillo-vault`, in Limer, on the VPS or in Quillo's source. The live vendor catalog
(`https://quillolang.org/vendors/index.json`) lists no vendor today, so every vault finding
is before the first paid package, not a live exposure.

Gate: `main` (`3e1d1a6`) is pushed and CI on it is green. It is two commits ahead of the
0.8.30 release (FEEDBACK120's report; FEEDBACK112's Q-1771 start-up fix); the user said to
proceed with this audit before a release. Earlier decisions were searched
(`.git/wip/*/DECISIONS.md`, `CHANGELOG.md`, FEEDBACK100, FEEDBACK104, FEEDBACK117): the
user's decision 2 of 2026-12-11 gives the plugin catalog and the releases one offline key
pair per scheme, both signatures required; nothing speaks of the vendor catalog's key, of
Limer's OpenSSL, or of HSTS on the live site. No plugin is involved: neither part is
something a program does.

No `run.mjs` repro is filed. The vault findings need the private crate or a catalog signed
by Quillo's root key, and the Limer findings need the live site or a Limer build, none of
which `feedback/run.mjs` has. The commands are given with each finding.

## The two parts at a glance

| Part | Signatures | Key exchange | Secret-key parts | Post-quantum today |
|---|---|---|---|---|
| Vendor catalog (`/vendors/index.json`) | Ed25519, one key compiled into the vault | Fetched over Quillo's TLS (hybrid offered) | none | No: one classical signature (Q-1950) |
| Lease (from the vendor's `/verify`) | Ed25519, the vendor's key from the catalog | Quillo's TLS to the vendor (hybrid if the vendor's server has it) | carries `key_share`, 32 bytes, in the clear inside the lease | No: one classical signature (Q-1950) |
| `.qwep` package | none of its own; SHA-256 from the vendor's catalog (Q-1880) | none | ChaCha20-Poly1305, SHA-256 | Yes |
| Limer on quillolang.org | ECDSA P-256 certificate (Let's Encrypt) | X25519, P-256, P-384, ffdhe2048; every ML-KEM group refused | AES-256-GCM | No (Q-1960) |

## Seen again

**Q-1569** (FEEDBACK104): the stub's `read_header` was changed to `checked_sub` so that a
header length near 2^32 cannot wrap `12 + hlen` on a 32-bit target. The private crate's
`split_qwep` (`src/lib.rs:400-403`) still has `bytes.len() < 12 + hlen`. Measured on
64-bit: a length of 2^32 - 1 answers `truncated .qwep header`, which is right; the wrap
needs a 32-bit build, and no release target is one. The private crate should take the
stub's line.

## New issues

### Q-1950: the vendor catalog and every lease rest on one Ed25519 signature (MEDIUM)

**Category:** security.

0.8.30 gave the plugin catalog and each release a second signature, ML-DSA-65, both
required (FEEDBACK117, Q-1873 and Q-1874). The vendor catalog did not get one:
`verify_catalog_with_key` (`quillo-vault/src/lib.rs:416-434`) checks one Ed25519 signature
against `OFFICIAL_ROOT_PUBKEY`, a single key compiled into the vault with no second key
and no way to change it but a release. A lease is checked the same way against the
vendor's Ed25519 key from that catalog (`lib.rs:467-474`). Read from the code; the live
catalog's signature is 86 characters, one Ed25519 signature.

What a forged catalog can do, read from `src/packages.rs`:

- name any `endpoint` for a vendor: the customer's license key is posted there
  (`/verify`, `/activate`, `/release`, lines 530, 739, 1095, 1218);
- mark a vendor other than `active`, or leave it out: within five minutes
  (`REFRESH_TICK_SECS`) every running server unloads that vendor's packages, or stops
  answering altogether where the refusal action is `stop` (lines 509-520, 579-589).

A forged lease alone opens nothing: the package's key needs the vendor's `key_share`.

| | |
|---|---|
| **Functionality** | No change today. With the fix a catalog needs both signatures, as the plugin catalog does |
| **User** | No change for a developer. The person signing the vendor catalog signs with both offline keys |
| **Requests** | No change: the catalog is checked at start and every five minutes, not per request |
| **Security** | Today whoever can forge one Ed25519 signature (a quantum computer, or the one private key) can take license keys and stop customers' servers. No vendor is listed yet, so nothing is exposed now |

**Recommendation:** check the vendor catalog with `src/signed.rs`'s two signatures before
it reaches the vault, and give vendors an ML-DSA-65 key beside the Ed25519 one for
leases. The trade-off: the vault stays Ed25519 inside until the private crate is changed
too, and a vendor's lease server must sign twice. Whether `OFFICIAL_ROOT_PUBKEY` is the
same key as the plugin catalog's was not compared.

**Question 1:** should the vendor catalog be signed by the same two offline keys as the
plugin catalog and the releases (the user's decision 2 of 2026-12-11, extended), or keep a
key of its own? **Decided 2026-12-12: the same two.**

**Fixed (branch `feedback121`):** `src/packages.rs` fetches `/vendors/index.json.sig` and
`/vendors/index.json.mldsa.sig` with the catalog and checks both with `crate::signed`'s
built-in keys before the vault is asked; the two are kept beside the cached catalog and
asked of it again when it is read, so a catalog kept by an earlier Quillo is fetched once
more. On the site: `tools/sign-vendors.mjs` signs the file as it is, two routes serve the
signatures, live since 2026-12-12 (release `20261212-050000`). Tests in
`packages::feedback121_tests` with keys made in the test: both good; each one missing,
by another key, junk, empty, or of another catalog; a byte changed; not text; the vault
refusing; an empty catalog; the kept copy with a signature gone or a byte changed. Not
done: the vault's own signature inside the file is still Ed25519 alone, and a vendor's
lease is still signed once; both need the private crate. The lines in
`refresh_active_leases` run only in an official build with a package loaded, which no
test here has.

### Q-1951: the catalog's `issued` is never read, so an older signed catalog is taken (MEDIUM)

**Category:** security.

`CatalogPayload.issued` is signed and then used nowhere: `grep issued src/packages.rs`
finds nothing, and the vault only copies it. `fetch_or_cached_catalog`
(`packages.rs:446-470`) writes whatever verifies over the cached copy. So a catalog signed
last month, in which a vendor since revoked is still `active`, is accepted and replaces a
newer one. The server is the customer's choice: `QUILLO_REGISTRY` or `--registry` names it
(`packages.rs:372-379`). Read from the code, not run: it needs a catalog signed by the
root key.

| | |
|---|---|
| **Functionality** | A revocation holds only while the customer's Quillo asks quillolang.org |
| **User** | No change for an honest customer |
| **Requests** | No change |
| **Security** | A customer, or anyone on the path who can replay, undoes a vendor's revocation with a saved file. Classical: no forgery needed |

**Recommendation:** keep the highest `issued` seen beside the cached catalog and refuse an
older one; refuse a catalog older than some age (30 days) so a missing file does not reset
it. The trade-off: a clock set far forward once would lock a machine out until the cache
is removed.

**Decided (the user, 2026-12-15, with FEEDBACK125's Q-2032): 30 days, as a warning; an
older catalog than the newest read is refused. Built (branch `feedback123-130`, 6d4e285).**
The vendor catalog's `issued` is held by the function that holds the plugin catalog's
(`signed::catalog_fresh`), in the same record in the user's cache folder (`catalogs.txt`, a
line for `vendors`):

- a fetched catalog older than the newest read from the same registry is refused, as one
  wrongly signed is, and the kept copy stays;
- the kept copy (`.quillo/vendors-index.json`, a folder a repository can bring) older than
  that is not used when the registry is out of reach;
- one signed more than 30 days ago is taken, with a warning, said once by a running program.

This differs from the recommendation above in one point, for the user to confirm: a catalog
older than 30 days is **not** refused. Refusing it would stop every customer's paid packages
on the day the root key had not signed for a month; the decision for the plugin catalog was
a warning, and the same is built here. So what the recommendation wanted from the age (a
record that is missing does not reset the hold) is not had: a machine with no record (a
fresh container, no cache folder, a registry never read before) takes an old catalog with
at most the warning. The clock is not part of the hold: the record keeps the catalogs'
times, not the machine's, so a clock set forward locks nothing out.

No `kind` is asked of the vendor catalog (the vault takes a vendor catalog alone); nothing
changed in the vault. Tests: 2 in `src/packages.rs` (a registry whose catalog goes newer,
the same, and older by a second, a month and to 1970; the kept copy; the records of another
registry and of the plugin catalog; 30 days to the second). Read from tests with a stand-in
vault and keys of the test's own: a catalog signed by the root key is still not at hand.

### Q-1952: the machine a lease is bound to is read from environment variables (MEDIUM)

**Category:** silent.

`machine_id()` (`lib.rs:337-362`) hashes the OS, the architecture, `HOSTNAME` or
`COMPUTERNAME` from the environment, `/etc/machine-id` on Linux, and on macOS `USER` and
`HOME`. Measured with the probe on one Mac, four ids:

| Run as | Id begins |
|---|---|
| the shell | `a0a0d7af` |
| `HOSTNAME=other-host` | `23ded939` |
| `USER=someone HOME=/Users/someone` | `697d23a0` |
| `env -i` (no environment, as a service manager may start it) | `3ed2ebf9` |

So a lease taken with `quillo add` in a terminal is "bound to another machine" when the
same program is started by launchd or under another account; and on macOS and Windows the
binding is three strings anyone can set on another machine.

| | |
|---|---|
| **Functionality** | A paid package that loaded in the terminal can refuse to load under a service, on the same machine |
| **User** | The message is `lease ... is bound to another machine`, which is not what happened |
| **Requests** | No change once loaded; a refused package fails its calls |
| **Security** | The machine binding does not bind on macOS or Windows: copy the lease, set three variables |

**Recommendation:** read the operating system's own id and no environment variable:
`/etc/machine-id` on Linux, `IOPlatformUUID` on macOS, `MachineGuid` on Windows. The
trade-off: every lease issued under the old id is refused once and must be fetched again.

**Fixed (2026-12-16; the private crate's branch `feedback121`, commit `83e90f0`; the user's
decision 19 of 2026-12-15):** `machine_id()` reads the system's id and no environment
variable: `/etc/machine-id` (or `/var/lib/dbus/machine-id`) on Linux, `kern.uuid` on macOS
(measured equal to `IOPlatformUUID` on the Mac of this report, and read by `sysctlbyname`,
so no other program is started), `MachineGuid` on Windows (`RegGetValueW`, the 64-bit view
of the registry whatever the binary is). It is hashed with the OS and the architecture
under a new domain (`quillo-machine-v2`), once per process. The refusal now reads
`is bound to another machine (<8 characters>, and this one is <8 characters>): it is
fetched again with the license key`. Measured on the same Mac with the four runs of the
table above: one id. The vault's tests hold the function to it
(`q1952_the_machine_id_is_the_systems_own_and_reads_no_environment`,
`q1952_the_same_machine_under_any_environment`, which starts itself under `env -i` and
under other `HOSTNAME`/`USER`/`HOME`/`COMPUTERNAME`), on macOS here and on Linux and
Windows in the vault's CI (run 49669915429, green); Quillo's test
`q1952_the_machine_id_is_one_for_the_process` in `src/packages.rs` holds either crate.
Read from code, not run: the Windows registry call's value on a real install (the CI run
shows it gives an id, not which). **A choice of mine to confirm:** a system that keeps no
id (an empty `/etc/machine-id` in a container image, an OS other than the three) gets the
id of "none", shared with every system like it, so a lease moves freely between such
systems; refusing to bind there would refuse every paid package in a minimal container.
The trade-off the recommendation named holds: a lease from before is refused once and
fetched again, and a vendor that counts machines sees each once more under its new id (the
old id cannot be made again, so the old activation cannot be released by the client). The
signed catalog holds no vendor today, so no lease in use is touched.

### Q-1953: a lease is signed over serde_json's exact output, and no page tells a vendor what that is (MEDIUM)

**Category:** docs.

`lease_signing_bytes` (`lib.rs:328-334`) signs `quillo-lease-v1\n` followed by the lease
serialized again by `serde_json` from the struct. Measured, the bytes for a small lease:

```
quillo-lease-v1
{"format":1,"lease_id":"ls_1","license_hash":"h","vendor":"acme","product":"charts","kind":"component","version_range":"^1.0","limits":{"seats":null,"tier":null,"max_pages":null,"max_components":null},"machine":"m","issued":1,"expires":2,"grace_secs":3,"on_refusal":"unload","key_share":"k"}
```

A vendor's license server must produce exactly that: this field order, no spaces, all
four `limits` written as `null` when unset, non-ASCII text not escaped. The Paid packages
guide (69 lines) names the lease as "Ed25519-signed" and says nothing more: not the
prefix, not the field order, not the endpoints' requests and answers, not `key_share`.
Python's `json.dumps` with its defaults writes `", "` and `": "` and escapes non-ASCII, so
its signature would fail with `failed vendor signature check`.

| | |
|---|---|
| **Functionality** | No vendor can write a license server from the public pages |
| **User** | A vendor's first leases fail with a signature message that does not say why |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** publish the format with test vectors (a key, a lease, its signature)
in the Paid packages guide, before the first vendor. Later, sign the lease's bytes as the
vendor sent them, so no second serializer has to agree. The trade-off of the second step:
a new lease format number.

**Fixed, its first step (2026-12-16; the website's branch `feedback121-lease-format`,
commit `0028e17`, not live; the private crate's `feedback121`, `23f086f`):** the Paid
packages guide has four new sections for a vendor: the license server (the four requests,
their bodies, what each answer means to `quillo add`, to a start and to a running
program, the vendor's `catalog.json`), the lease (fourteen fields and the signature),
what the signature covers (the first line, one line of JSON with no spaces, the field
order, the four limits always written, what is escaped, whole numbers, and what
JavaScript's and Python's JSON writers need), and two test vectors under RFC 8032's
first test key: a plain lease, and one sent in another order with an unknown field and
text with marks. Three parties are held to the same bytes: the vault
(`q1953_the_published_leases_are_signed_over_the_published_bytes`,
`q1953_text_in_a_lease_is_escaped_as_the_guide_says`), the page, and an independent
writer (the site's `tools/lease-vectors.test.mjs`: Node's own Ed25519 and JSON, no code
of Quillo's, run by the site's new `guides` workflow). Measured: Node signs the
published bytes to the published signatures; Python's `json.dumps` writes those bytes
with `separators=(",", ":")` and `ensure_ascii=False`, and not with its defaults (the
report's guess, now run); both write control characters as the vault does. Writing the
page down found three things the pages had wrong or left out: `/vendors/` said Quillo
sends "a hashed license check" (it posts the license key, which is why Q-1954 matters);
both pages said the offline grace is 7 days by default (the vendor sets `grace_secs`,
Quillo has none); and of a lease's four limits Quillo reads one (`max_components`) and
carries three (`seats`, `tier`, `max_pages`), which the guide now says. **Not done, and
not decided:** the second step, signing the bytes as the vendor sent them (a new lease
format number). The guide's version ranges are the ones of Q-1956, so the page goes live
with the release that holds them.

**Fixed, its second step (2026-12-24, the user's decision; branch `lease-format-2`, the private crate's
`lease-format-2`, `62fd129`):** a lease of format 2 is `{ format, lease, signature }`, where `lease` is
the lease as text, and the signature covers `quillo-lease-v2`, a newline and that text as it was
sent. The signature is checked before the text is read, and nothing is written again. Format 1 is
refused by its number: the live catalog has no vendor, so no lease of it exists. The guide's two
vectors are new ones, made with Node's JSON and Ed25519; the second is written as Python's
`json.dumps` writes it, which format 1 refused.

### Q-1954: a vendor's endpoint is not required to be https (LOW)

**Category:** security.

`lock_url_matches_vendor` requires `https` for a package's download URL
(`packages.rs:618`). Nothing requires it of `endpoint`, to which the license key is
posted (lines 530, 739, 1095, 1218). The catalog is Quillo's to sign, so this is a guard
against Quillo's own mistake, read from the code.

| | |
|---|---|
| **Functionality** | No change |
| **User** | No change |
| **Requests** | No change |
| **Security** | A catalog entry with `http://` would send license keys in the clear |

**Recommendation:** refuse a catalog whose `endpoint` or `catalog` is not https without
credentials, where the catalog is verified. No trade-off found.

**Fixed (2026-12-16, branch `feedback123-130`; the user's decision 19 of 2026-12-15):**
`endpoints_are_https` in `src/packages.rs`, asked after the two signatures and the vault's
check, for a catalog fetched and for the kept one. A catalog with one vendor whose `endpoint`
or `catalog` is not https, names a user or a password, is no address or is no text is refused
whole, as one wrongly signed is: the kept copy stays, and its issue time is not recorded as
the newest read (Q-1951). The message names the vendor and the scheme and host, not the
credentials. Mine, to confirm: `website` is not held to it (no key goes there); a registry on
this machine over plain http may name vendors on this machine over plain http, as
`install.rs` allows a test registry's files (FEEDBACK104, Q-1567); a running program whose
catalog refresh reads such a catalog has its paid packages refused, as with any catalog that
fails its check. Tests: 3 in `src/packages.rs` (9 good forms, 14 bad addresses in each field
with the message whole, the second vendor's, what is no text, the loopback rule from each
side, and a signed catalog over a registry: refused forced or not, the kept one untouched and
still taken after). Read from tests with a stand-in vault and keys of the test's own.

### Q-1955: a lease is written to the cache before it is checked (LOW)

**Category:** silent.

`unlock_qwep` writes the vendor's answer to `.quillo/leases/` (`packages.rs:750`) and then
verifies it; the file is removed on `LicenseRefused` and `LicenseExpired`, not on
`Tampered` (lines 785-791). An answer with a bad signature stays on disk. It is verified
again whenever it is read, so it opens nothing; it replaces a good cached lease, and the
offline grace then has nothing to fall back on. Read from the code.

| | |
|---|---|
| **Functionality** | One bad answer from the vendor's server ends the offline grace for that package |
| **User** | The next offline start fails where it would have run |
| **Requests** | No change |
| **Security** | No change: the cached file is always verified |

**Recommendation:** verify, then write. No trade-off found.

**Fixed (2026-12-16, branch `feedback123-130`):** `unlock_qwep` no longer writes the
vendor's answer where it receives it; `keep_checked` writes it when `unlock_and_parse` has
opened the package with it. An answer that does not hold (tampered, unreadable, for a newer
Quillo) leaves the kept lease as it is, and the start fails with the vault's message as
before; a lease refused or expired is removed, as before. The two other places a lease is
written (`quillo add`, the refresh while running) checked first already. Test: 1 in
`src/packages.rs` (nothing written with none kept; a fresh one kept as the bytes sent; each
of four failures leaving the good one; the kept one not rewritten; refused and expired
removing it, fresh or kept; a link in the lease's place not written through). The vault's
answer is the test's own value: the round trip with a real lease needs the private crate.

### Q-1956: version ranges take versions a vendor would not expect (LOW)

**Category:** silent.

Measured with the probe (`version_matches`, `lib.rs:364-394`):

| Version | Range | Result | Expected by semver |
|---|---|---|---|
| `0.9.0` | `^0.1` | covered | not covered |
| `1` | `^1.0` | not covered | covered |
| `1.2-3` | `=1.2.3` | covered | not covered |
| `1.2.0` | (empty) | covered | a vendor's forgotten field covers every version |

| | |
|---|---|
| **Functionality** | A lease for `^0.1` opens every 0.x version of the product |
| **User** | No change |
| **Requests** | No change |
| **Security** | A vendor sells more than it meant to; no key is exposed |

**Recommendation:** semver's caret rule for 0.x, and refuse an empty range. The trade-off:
a lease already issued with an empty range stops working.

**Fixed (2026-12-16; the private crate's `feedback121`, `83e90f0`; Quillo's branch
`feedback123-130`):** `version_matches` parses both sides (one to three numbers after an
optional `v`, a pre-release after `-`, build metadata dropped) and reads a range as `*`,
`=1.2.3`, semver's caret (`^0.1` is `0.1.x`, `^0.0.3` is `0.0.3`, `^0` is `0.x`) or a bare
prefix (`1.2` is `1.2.x`). The table's four rows now read: not covered, covered, not
covered, not covered. A pre-release is covered only by `*` or by its own `=`.
**Choices of mine to confirm:** every other form (`~1.2`, `>=1.0`, `1.x`, `a || b`) and an
empty range cover nothing, so a vendor's typing mistake sells nothing instead of
everything; a number may carry leading zeros (`2026.01`), which strict semver refuses and
date-like versions need. The public stand-in's `version_matches` (which opens no package)
takes an empty range for nothing too. Tests: the vault's
`q1956_a_range_covers_what_semver_says_it_covers` (32 ranges with what each covers and
does not, the largest number and one more, unicode digits, what is no version), and
Quillo's `q1956_an_empty_range_covers_no_version_in_any_build`.

### Q-1957: key bytes left in memory, and the build secret prints itself (LOW)

**Category:** security.

Read from the code, one part measured. `unlock_impl` wipes its arrays, but the `Vec`s the
keys arrive in are dropped unwiped (`r_build_vec` and `r_vendor_vec` at `lib.rs:634-637`),
and the growing `plain` buffer leaves earlier copies behind. `BuildSecret` derives `Debug`
and `Clone`: the probe's `format!("{:?}", secret)` shows both shares (measured).
`BuildSecret::from_raw` ignores a failed random fill, which leaves one share all zero and
the other the secret itself. `build.rs` makes the mask from the process id and the time,
not from random bytes.

| | |
|---|---|
| **Functionality** | No change |
| **User** | No change |
| **Requests** | No change |
| **Security** | Small beside Q-1958: both shares are in the binary whatever the mask is. A `{:?}` of the secret in a log line would print it |

**Recommendation:** drop `Debug` and `Clone` from `BuildSecret`, wipe the `Vec`s, fail on a
failed fill. No trade-off found.

**Fixed (2026-12-16; the private crate's `feedback121`, `83e90f0`; Quillo's branch
`feedback123-130`):** `BuildSecret` has neither `Clone` nor a derived `Debug` (its `Debug`
prints `BuildSecret { version: N, .. }`), in the private crate and in the public stand-in,
so code written against either cannot print or copy it. `from_raw` returns a `Result` and
fails where the system gives no random bytes. In `unlock_impl` the keys are moved out of
their `Vec`s into arrays and the `Vec`s wiped, the plain text grows through a helper that
wipes the buffer it leaves at each growth, and every exit wipes what it held. `build.rs`
makes the mask from 32 bytes of `/dev/urandom` (on Unix), the hashes of four threads'
`RandomState`, the process id and the time, in place of the process id and the time alone.
The report's judgement stands: both shares are in the binary whatever the mask is
(Q-1958). Tests: the vault's
`q1957_the_build_secret_does_not_print_itself_and_its_mask_is_random` and
`q1957_a_key_is_taken_out_of_its_vec_and_a_growing_text_keeps_what_it_held`; Quillo's
`q1957_the_build_secret_is_masked_and_does_not_print_itself`. Not measured: that no copy
of a key stays in freed memory (a test cannot read freed memory soundly); the wipes are
read from code.

### Q-1958: what the vault can hold is less than the pages say (MEDIUM)

**Category:** docs.

Read from the code. The key of a package is `SHA-256(r_build, r_vendor)`. `r_build` is
sealed under a key derived from the build secret, and the build secret is in every
official binary as two shares to be joined by exclusive-or. `r_vendor` is the lease's
`key_share`: it is in the clear inside the lease, it is cached in `.quillo/leases/`, and
it is the same for every customer of that package version, since `pack_package` makes it
once. So anyone who has an official binary and has once held a lease can open that
package version for good, on any machine, whatever the lease's expiry, machine or
revocation says. The expiry also follows the machine's clock.

This is the limit of any scheme that runs the code on the customer's machine. The guide
says the decryption "lives in the closed vault", which a vendor will read as more.

| | |
|---|---|
| **Functionality** | No change |
| **User** | A vendor decides what to ship as a paid package knowing what it resists: casual copying, not a customer who wants the source |
| **Requests** | No change |
| **Security** | No change in the code; the claim matches it |

**Recommendation:** say so in the Paid packages guide in two sentences. A lease-specific
key share (the vendor wraps the content key per lease) would stop one customer's lease
opening the package for others, at the cost of a new lease format; it would not stop the
customer who holds the lease.

**Fixed (2026-12-16; the website's branch `feedback121-lease-format`, `0028e17`, not
live):** the guide has a section "What a paid package resists" after the one on official
builds: casual copying, and not a customer who holds a lease and wants the source, with
the reason in one sentence (both halves of the key are on that machine once a lease has
been; the dates follow its clock) and the consequence in another (a license made
convenient to keep, not a safe: what must stay secret stays on the vendor's server).
`/vendors/` said "buyers cannot bypass a license by editing Quillo's public MIT source
or copying files between machines"; it now says what the mechanism does and has the same
section, "What it does not hold". Checked by rendering both pages from a scratch copy of
the site with Quillo 0.9.3. No code changed; the lease-specific key share stays a
proposal.

### Q-1959: a release takes the vault's `main` as it is that minute, and the vault has one test (LOW)

**Category:** limitation.

`.github/workflows/release.yml` (lines 93-106) checks out `quillolang/quillo-vault` with
no `ref`: whatever `main` holds when the tag is pushed goes into the signed binaries, and
nothing in Quillo's repository records which commit that was. The private crate has one
test, the round trip; no test changes a header byte, a catalog signature, a lease field
or a nonce. It builds on `ring` 0.17.

| | |
|---|---|
| **Functionality** | No change |
| **User** | No change |
| **Requests** | No change |
| **Security** | A release cannot be rebuilt from its tag alone, and a push to the private `main` reaches the next release unreviewed by Quillo's CI |

**Recommendation:** pin the vault's commit in the workflow and print it in the release's
log; add the failure-side tests. The trade-off: one more line to change at a vault update.

**Fixed (2026-12-16; Quillo's branch `feedback123-130`, the private crate's `feedback121`,
`83e90f0`):** the tagged source names the vault's commit in `.github/vault-commit` (one
line, 40 hex characters), and `release.yml` reads it before the checkouts: both doors to
the private repository (deploy key, token) take `ref: ${{ env.VAULT_COMMIT }}`, the status
step prints `quillo-vault at <commit>` in each build's log and stops the release when the
checkout is another commit. A file that is there and is not one whole lower-case commit id
(empty, a short id, a branch name, two lines) stops the release; a tag from before the
file has none, is built with the default branch as it was, and says so. The private crate
went from 1 test to 17: a package changed by one byte or cut short, each nonce and the
sealed key changed, a catalog or a lease changed after signing or signed by another key,
a lease rightly signed for another product, version, vendor or machine, a lease at its
last second and its grace at its last, a package larger unpacked than the limit, and two
for the admin tool. Those found one fault: `vault-admin keygen` wrote the private key and
then set its mode, and wrote over a key that was there; it now creates the file new with
mode 0600 and refuses when one exists. The vault's CI ran on its `main` and on Linux only;
it runs on every branch, on Linux and Windows. Quillo's tests: `tests/feedback121.rs` (the
file's form, both checkouts held to it, and on Unix the two steps' scripts run as GitHub
runs them on right and wrong files). Not changed: the crate builds on `ring` 0.17. **To
know at a release:** the named commit must be reachable in the private repository (today
it is on its branch `feedback121`, not merged into its `main`), and an update of the vault
is now a change of that one line in Quillo. (The line has since moved to `23f086f`, the
vault's commit with Q-1953's two tests: 19 tests.)

### Q-1960: quillolang.org refuses every post-quantum key exchange, and the cause is the VPS's OpenSSL (MEDIUM)

**Category:** limitation.

Measured with OpenSSL 4.1.0 against `quillolang.org:443`:

| Offered | Result |
|---|---|
| `X25519MLKEM768`, `SecP256r1MLKEM768`, `SecP384r1MLKEM1024`, `MLKEM768` | handshake failure (alert 40) |
| `X25519`, `P-256`, `P-384`, `ffdhe2048` | TLS 1.3, `TLS_AES_256_GCM_SHA384` |
| TLS 1.0, 1.1 | refused |
| TLS 1.2 | `ECDHE-ECDSA-AES256-GCM-SHA384` |

The VPS runs Ubuntu 24.04 with OpenSSL 3.0.13, which has no ML-KEM, and Limer links the
system's `libssl.so.3`. Limer sets no group list (`src/tls.c` has no
`SSL_CTX_set1_groups`), so it takes the library's. The same Limer source (`df66bde`) built
against OpenSSL 3.6.4 and run on `localhost:18931`:

| Offered | Result |
|---|---|
| `X25519MLKEM768` | `X25519MLKEM768` |
| `X25519:X25519MLKEM768` (classical first) | `X25519MLKEM768` |
| `X25519` | X25519 |
| `SecP256r1MLKEM768`, `SecP384r1MLKEM1024`, `MLKEM768` | handshake failure |

So Limer needs no code change for the hybrid group browsers offer: it needs OpenSSL 3.5 or
newer under it.

| | |
|---|---|
| **Functionality** | No change in what the site serves |
| **User** | Browsers that offer the hybrid exchange (Chrome and Firefox do by default) would use it with no setting |
| **Requests** | A hybrid handshake carries about 1.1 KB more each way and costs more CPU; FEEDBACK117 measured +3% a handshake in Quillo. Not measured in Limer |
| **Security** | Today a recorded session to quillolang.org, a license key in it included, can be opened later by a quantum computer. With the fix it cannot |

**Recommendation:** build Limer on the VPS against an OpenSSL 3.5 or newer of its own
(statically, beside the system's 3.0), staged and switched with `limer upgrade` as its
earlier builds were. The trade-off: Limer then carries its own OpenSSL, whose security
updates no longer come from Ubuntu. The other way is to wait for an OS release whose
OpenSSL is 3.5 or newer; which Ubuntu release that is was not checked.

**Question 2:** build Limer against its own newer OpenSSL now, or wait for an OS upgrade
of the VPS? Limer also fronts RC Tuners there. **Decided 2026-12-12: now.**

**Done on the VPS (2026-12-12):** OpenSSL 3.5.10 (the release's SHA-256 checked), static,
in `/usr/local/openssl-3.5.10`; the live Limer commit `8854694` built against it in
`/usr/local/src/limer-8854694-ossl35` (unit 1991, integration 98, features 266, security
101, accesslog 32, admin 27 pass; reload 21 of 21 twice and 20 of 21 once, the check that
also fails on the live build there, 2 runs of 2); switched with `limer upgrade`, the
master kept. Measured after: quillolang.org and rctuners.com settle on `X25519MLKEM768`
when it is offered and on X25519 when it is not; every site answers. Rollback:
`/usr/local/bin/limer.8854694`. Limer's OpenSSL updates are now ours to follow.

### Q-1961: Limer has no setting for the least TLS version, the groups or the ciphers (LOW)

**Category:** limitation.

`src/tls.c` sets TLS 1.2 as the least version and nothing else; `grep` finds no
`set1_groups`, `set_cipher_list`, `set_ciphersuites` or version option in `config.c`.
Quillo has `--tls-min 1.3` and `--post-quantum require` since 0.8.30 (FEEDBACK117,
Q-1872); behind Limer they have no effect, since Limer ends TLS.

| | |
|---|---|
| **Functionality** | A site behind Limer cannot ask for TLS 1.3 only, or for the hybrid exchange only |
| **User** | `--secure` in Quillo cannot hold the TLS it does not end; nothing says so at the proxy |
| **Requests** | No change |
| **Security** | No change today; needed the day a site must refuse classical exchanges |

**Recommendation:** `tls { protocols tls1.3; curves x25519mlkem768 x25519 }` in the
Limerfile, as Caddy spells it, passed to OpenSSL. The trade-off: a wrong list locks
clients out, so `limer validate` must check it against the linked OpenSSL.

**Fixed in Limer (2026-12-16, `8fb876d`, on its `main` since that day; not deployed):** a site's `tls` block takes `protocols <least> [<highest>]` (`tls1.2`,
`tls1.3`), `curves <group>...` and `ciphers <suite>...`. What was built, and what turned
out to matter:

- **The limits are a site's, not a port's.** Sites share a listener and so the OpenSSL
  context a connection starts in. Set there, a neighbour without limits would inherit
  them. They are kept beside the site's context and put on each connection at its
  ClientHello, once the name it asks for says which site it is, before the version, the
  group or the suite is chosen. A connection that names no site gets the port's default
  site's. Measured with Python's `ssl` module as the client (OpenSSL 4.1.0, not the 3.6.4
  Limer links): a `protocols tls1.3` site refuses TLS 1.2 by the version alert while its
  neighbour on the same port takes it; a `curves x25519mlkem768` site settles on
  X25519MLKEM768 and refuses a client with X25519 alone, which its neighbour takes.
- **`limer validate` checks the lists against the linked library**, as the report asked:
  a group or a suite the library does not know is named in the error, OpenSSL's list
  syntax (`:`, `?`, `!`, `DEFAULT`, `ALL`) is no name, and only suites among the library's
  defaults can be named (measured: `SSL_CTX_set1_groups_list` takes `?x`, `*x`, `-x` and
  `DEFAULT`, and `SSL_CTX_set_ciphersuites` returns 1 for a TLS 1.2 name, so neither call
  could be the check).
- **Then it makes a handshake with itself over each version the site allows**, since lists
  of known names can still let nobody in. A version that is allowed and that no client
  could use is an error where it is written: `curves x25519mlkem768` alone leaves TLS 1.2
  no key exchange, and the message says to add `protocols tls1.3` or a classic group. A
  site whose certificate Limer makes or orders is checked with a P-256 certificate, a site
  with certificate files with its own (ciphers for an RSA certificate on a P-256 site are
  refused).
- **With `curves`, TLS 1.2's exchange with the certificate's RSA key is left out.** It
  uses no group at all, so a site with an RSA certificate that named the hybrid group
  would have gone on serving TLS 1.2 clients with no group and no forward secrecy
  (measured before the change: `AES256-GCM-SHA384` accepted on such a site).
- **The limits would have been walked around through a neighbour**, which is Q-1964 below,
  found by these tests and fixed in the same commit.

Additions of mine to confirm: the three directive names and `tls1.2`/`tls1.3` as Caddy
spells them; ciphers only from the library's defaults; `curves` leaving out the RSA
exchange; a version allowed and unusable is an error, not a warning; the tls-alpn-01
validation handshake is answered whatever the limits; a site with limits is not served
over HTTP/3 (Q-1964).

Tests in Limer: `tests/unit.c` `test_tls_limits` (2672 checks in all, 0 failures; 1991
before the branch) and the new `tests/tls_test.py` (`make tls`, in `make check` and its CI:
122 passed, 0 failed, 0 skipped), both clean under `SAN=1`; integration 99, features 248,
security 101, status 10, reload 21, admin 18, accesslog 32, roll 33 and rollback 13 pass
unchanged. Speed, `main` against the branch, alternated, three rounds: 10,000 new
connections with one request each cost 1.56 to 1.59 s of CPU on `main` and 1.57 to 1.58 s
on the branch; 200,000 keep-alive requests over TLS, 0.45 to 0.47 s user on both. Not run:
HTTP/3 (this machine has no ngtcp2 GnuTLS backend and Limer's CI builds none; the HTTP/3
build of `proxy.c` passes a syntax check). Limer's guide has the section "TLS versions,
curves and ciphers". Quillo's `--tls-min` and `--post-quantum` still mean nothing behind
Limer by themselves: the Limerfile has to say it, and now can.

### Q-1962: quillolang.org sends no Strict-Transport-Security (MEDIUM)

**Category:** security.

Measured: `curl -sI https://quillolang.org/` answers `x-frame-options`,
`x-content-type-options`, `x-request-id` and `server`, and no
`strict-transport-security`. The Limerfile has a `header { ... }` block for the site
(line 52); Limer's guide and source have no HSTS of their own. Plain `http://` is
redirected, but a first visit over http can be intercepted before the redirect.

| | |
|---|---|
| **Functionality** | No change |
| **User** | A browser that has seen the header goes to https by itself for the stated time |
| **Requests** | No change |
| **Security** | Without it, a visitor's first plain request can be answered by someone on the path. With it, every subdomain must serve https for as long as the header says if `includeSubDomains` is set |

**Recommendation:** add `Strict-Transport-Security "max-age=31536000"` to the site's
`header` block, without `includeSubDomains` at first (`play.quillolang.org` and the
`s01` to `s20` previews are subdomains). The trade-off: it cannot be taken back sooner
than `max-age`. One line in a production file that also serves RC Tuners, so it needs the
user's word.

**Question 3:** may I add the HSTS line for quillolang.org to the live Limerfile (one
year, no subdomains), validate and reload? **Decided 2026-12-12: yes.**

**Done on the VPS (2026-12-12):** `header Strict-Transport-Security "max-age=31536000"`
in the `quillolang.org` block, validated and reloaded; the answer carries it, and RC
Tuners' sites answer as before. The file before it is
`/etc/limer/Limerfile.bak-20261212-hsts`.

### Q-1963: Limer's ACME account key is created before its mode is set (LOW)

**Category:** security.

`src/acme.c:603-608` opens the account key with `fopen(keypath, "w")` and then calls
`fchmod(..., 0600)`: for a moment the file has the process's default mode. The
certificate keys go through `write_file_tmp(..., 0600)` and do not have the gap. Read from
the code.

| | |
|---|---|
| **Functionality** | No change |
| **User** | No change |
| **Requests** | No change |
| **Security** | Another local account could open the file in that moment, on a machine where the storage folder is readable by others |

**Recommendation:** create it with `open(..., 0600)` as the other keys are. No trade-off
found.

**Fixed in Limer (2026-12-16, `7c598de`, on its `main` since that day; not deployed):** the account key goes through `write_file_atomic(..., 0600)` as the certificate
keys do, and `write_file_tmp` itself now removes a left-over temporary file and creates
its own with `O_CREAT|O_EXCL|O_NOFOLLOW` (before, a `.tmp` file left from an earlier run
kept the mode it had, and a symlink at that name was followed). `acme_account_key()` is
the function, tested in
`tests/unit.c` `test_acme_account_key`: the mode of a new key and of one written over a
file with mode 0644, a kept key read back, a symlink at the temporary name not followed,
and a watcher thread that never sees the file with another mode. On the old code the test
fails 6 checks and the watcher saw the wide mode in 5 runs of 5.

### Q-1964: on Limer, a site's client certificates are walked around through a neighbour on the same port (HIGH)

**Category:** security. Found on 2026-12-16 while testing Q-1961's fix; older than it
(Limer `main`, `df66bde`).

Limer's guide says of `tls { client_auth { ... } }`: "The settings are per site, so sites
sharing a listener each enforce their own." Measured on `main` with two sites on one port,
`plain.test` (`tls internal`) and `mtls.test` (`client_auth { mode require }`), and a
client with no certificate:

| What the client does | `main` | Branch `feedback121` |
|---|---|---|
| Connects for `mtls.test` | refused: "certificate required" | the same |
| Connects for `plain.test`, sends `Host: mtls.test` | `200`, the page of `mtls.test` | `421 Misdirected Request` |
| Connects naming no site, sends `Host: mtls.test` | `200`, the page of `mtls.test` | `421` |
| Resumes a TLS 1.2 session from `plain.test` at `mtls.test` | resumed, `200`, the page | refused |
| Resumes a TLS 1.3 session from `plain.test` at `mtls.test` | resumed, `200`, the page | refused: "certificate required" |

Two causes. A request is for the site its `Host` names (`proxy.c` chooses the site again
for every request), whatever site the connection's handshake was for, and nothing compared
the two. And a session belongs to the listener's first context, with no session id
context, so one begun at any site was resumed at any other, where no certificate is asked
for on a resumption. Over HTTP/3 the guide already said client certificates are not asked
for ("sites that require them should leave `http3` off"), and `http3` is one setting for
all sites.

| | |
|---|---|
| **Functionality** | `client_auth` in every mode did not hold beside another site on the same port: the site answered whoever could reach a neighbour |
| **User** | An operator who put an admin or partner site behind client certificates, next to a public site, had it open to anyone, with nothing in the log saying so (the request is logged as an ordinary 200) |
| **Requests** | After the fix a request for such a site on a connection made for another gets 421, and a browser connects again by itself; sites with no client certificates and no TLS limits answer as before. Measured: no cost (see Q-1961's numbers) |
| **Security** | Authentication bypass: no certificate needed. quillolang.org's live Limerfile has no `client_auth` and no `http3` (counted on the VPS, read only, 2026-12-16), so the live sites were not exposed. Any other Limer with `client_auth` beside a second site is |

**Fixed in Limer (2026-12-16, `8fb876d`, on its `main` since that day; not deployed):** a site's *terms* are its client certificates and its TLS limits (Q-1961). A
digest names them, alike for sites whose terms are alike (the same mode and trusted CA
files, the same versions, groups and suites). The ClientHello puts the terms of the site
it names on the connection: the session id context (so a session is resumed only under
the terms it began under), the client certificate request, the limits; the certificate
shown is that site's. Before a request is answered, Limer asks whether the connection was
made under the terms of the site the `Host` names, and answers 421 if not, for HTTP/1.1,
HTTP/2 and HTTP/3 alike (one code path). HTTP/3 ends its TLS with another library under no
site's terms, so a site with terms is not served over HTTP/3 and no longer advertises it.
Sites without terms answer on each other's connections and resume each other's sessions
as before.

Tests: `tests/tls_test.py` sections "a request names its site" and "sessions" (the Host
cases over HTTP/1.1 and, with curl, HTTP/2; a 421 leaving the connection usable; sites
with the same terms; other trusted CA files; a required but unverified certificate against
a verified one; a first site that requires certificates; sessions over TLS 1.2 and 1.3),
and `tests/unit.c` (which sites have terms, which connections hold them, 12 sites against
12). On `main` the five rows above are as its column says.

**Recommendation:** merge Limer's branch and, when a Limer with these changes is wanted
live, deploy it as a new Limer (it needs the user's "deploy"). The trade-off: a client that
relied on naming one site in the handshake and another in `Host` (a health check with
`curl -k https://127.0.0.1/ -H 'Host: site'`) gets 421 for a site with client certificates
or TLS limits, and must name the site (`curl --resolve`); for sites without either,
nothing changes.

**Question:** may I merge Limer's branch `feedback121` into its `main` (two commits:
Q-1963, then Q-1961 with Q-1964), without deploying it?

**Answered (the user, 2026-12-16): yes.** Limer's `main` went from `df66bde` to `8fb876d`
that day, a fast-forward, and is pushed; the live Limer on the VPS is the build it was. A
deploy of this Limer is a question of its own, not asked yet.

## Three decisions (all decided 2026-12-12 as recommended)

1. **Q-1950:** the vendor catalog under the same two offline keys as the plugin catalog
   and the releases, or a key of its own? Recommended: the same two.
2. **Q-1960:** Limer on its own OpenSSL 3.5 or newer now, or wait for an OS upgrade?
   Recommended: its own, staged and switched as before.
3. **Q-1962:** add HSTS (one year, no subdomains) to the live Limerfile? Recommended: yes.

## Where the AI struggled

- I expected the live site's refusal of the hybrid group to be Limer's code. Building the
  same source against a newer OpenSSL showed it is the library, in ten minutes; reading
  `tls.c` alone would have left it a guess.
- The scratch Limer with a `localhost` site also listened on port 80 for its redirect,
  which I had not asked for. It was stopped by its PID a few seconds later.

## Limitations

- The vault's findings marked "read from the code" were not run: a catalog that verifies
  needs Quillo's root private key, which this audit did not touch.
- The build secret was not taken out of the released binary. Q-1958 is from the source.
- Limer's HTTP/3 was not measured: the VPS's build is `(tls, http/2)`.
- The production Limerfile was read only for its TLS, header and admin lines.
- RC Tuners' sites behind the same Limer were not measured.
- Whether `ureq` follows a redirect from a vendor's endpoint with the license key in the
  body was not checked.

## Edge cases checked that behave well

- A `.qwep` header length of 2^32 - 1 on 64-bit: `truncated .qwep header`.
- `version_matches`: `2.0.0` is outside `^1.0`; `1.10.0` is outside `1.1`; a version that
  is not a number is outside every range but `*`.
- Limer with OpenSSL 3.6.4 prefers the hybrid group even when the client lists X25519
  first.
- quillolang.org refuses TLS 1.0 and 1.1.
- Limer's admin API on the VPS listens on `127.0.0.1:2020` only.
