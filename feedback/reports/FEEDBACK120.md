# Feedback from building the post-quantum plugin set

| | |
|---|---|
| App | None: five plugins for the catalog, the set FEEDBACK117's Q-1878 asked for, in `~/dev/quillo-website/plugins`: [ML-DSA](https://quillolang.org/plugins/ml_dsa/), [ML-KEM](https://quillolang.org/plugins/ml_kem/), [SLH-DSA](https://quillolang.org/plugins/slh_dsa/), [Hybrid signatures](https://quillolang.org/plugins/hybrid_sign/) and [Post-quantum HPKE](https://quillolang.org/plugins/hpke_pq/). 1,309 lines of Rust in five `.qwer` files (56 functions), 794 lines of Quillo in five example programs (39 routes), four fixture files. The existing `hpke` plugin went to 1.0.1 on the way (Q-1932) |
| Quillo | `quillo 0.8.30 (098900e, 2026-12-12)`, the released macOS arm64 binary from the GitHub release, not a local build |
| Model | Claude (Fable 5.2, `claude-fable-5-2`) |
| Tested with | `quillo check` and `quillo run` on each example; `plugins/test.mjs` on the six plugins (53 tries: 6 passed, 0 failed); OpenSSL 4.1.0 in both directions (its keys and signatures read here, this side's read by it) at every ML-DSA level, every ML-KEM level and all twelve SLH-DSA sets; Node 24 for ML-DSA; Quillo 0.8.30's own `SHA256SUMS`, `SHA256SUMS.sig` and `SHA256SUMS.mldsa.sig` from the release; the eight vectors of draft-ietf-hpke-pq for the KEMs built (80 ciphertexts, 40 exports, sender and receiver); RFC 9180's 28 vectors again on `hpke` 1.0.1; `quillo install hybrid_sign` against the live, twice-signed catalog |
| Q-range | Q-1930 to Q-1949 is this report's block, after FEEDBACK119's Q-1910 to Q-1929. It uses Q-1930 to Q-1938 |

What worked well: a plugin is one Rust file with its crates in the header, and the example
beside it is its test. All five were written, built and checked against another
implementation in one sitting, with no change to Quillo. A first build takes 8 s (SLH-DSA)
to 16 s (HPKE, 140 suites) on an M-series Mac; after that the server starts at once. The
`.error` form on a call made the failure tests one line each (91 of them across the five
examples). A panic inside a crate (Q-1931) reached the visitor as `internal error`, the log
named the plugin, the function and the line of the program, and the server went on: that
is what found the upstream bug in minutes.

**State (2026-12-12):** the five plugins and `hpke` 1.0.1 are in the catalog (637 entries),
signed with both keys, pushed (website `e994613`, `80a870e`) and live on quillolang.org
(release `20261212-040000`, the binary unchanged). In this repository: this report, three
repros, the index rows, and two sentences in the guide and the book (Q-1930, Q-1933). No
Rust source of Quillo changed, so nothing was benchmarked and no coverage moved. Three
questions are open for the user: under Q-1931, Q-1936 and Q-1937.

Gate: `main` equals the 0.8.30 release and the site, CI on `main` was green at the tag,
the docs were aligned in the release. Earlier decisions were searched
(`.git/wip/*/DECISIONS.md`, `CHANGELOG.md`, FEEDBACK117): the user's decisions of
2026-12-11 fix the release's two signatures and one key pair per scheme; nothing speaks of
which crates a plugin should use or of a hybrid signature's format. The catalog was
searched before writing each plugin (`post-quantum`, `ml-kem`, `ml-dsa`, `kyber`,
`dilithium`, `sphincs`, `x-wing`): no entry, which is Q-1878.

## The set

| Plugin | What it gives | Crates (as each crate's own README says) | Checked against |
|---|---|---|---|
| `ml_dsa` 1.0.0 | ML-DSA (FIPS 204) at 44, 65, 87: key pairs kept as the 32-byte seed, text and bytes signed (hedged or deterministic) and checked, contexts to 255 bytes, PEM both ways | RustCrypto `ml-dsa` 0.1.3, pure Rust, "never been independently audited" | OpenSSL 4.1 both ways at each level, with and without a context; Node 24; Quillo 0.8.30's release signature |
| `ml_kem` 1.0.0 | ML-KEM (FIPS 203) at 512, 768, 1024: key pairs as the 64-byte seed, encapsulate, decapsulate, PEM both ways | RustCrypto `ml-kem` 0.3.7, pure Rust, never audited | OpenSSL 4.1 both ways at each level: the same 32-byte secret |
| `slh_dsa` 1.0.0 | SLH-DSA (FIPS 205) in the twelve sets, contexts, PEM both ways | RustCrypto `slh-dsa` 0.2.0, pure Rust, never audited | OpenSSL 4.1 both ways in all twelve sets |
| `hybrid_sign` 1.0.0 | Ed25519 and ML-DSA-65 together, taken only when both check; halves split and joined | `ed25519-dalek` 3.0.0 and `ml-dsa` 0.1.3 | OpenSSL 4.1 checks each half; its two signatures check here as one; Quillo 0.8.30's release, both signatures |
| `hpke_pq` 1.0.0 | HPKE on X-Wing, ML-KEM-768/1024, ML-KEM-768 with P-256, ML-KEM-1024 with P-384; base and PSK modes; seven KDFs; exports | `hpke` 0.15.2 (no paid audit; Cloudflare reviewed 0.8), with `ml-kem` and `x-wing` 0.1.1 (never audited) | The draft's eight vectors for these KEMs, to the byte, on both sides |

Each catalog summary says the same about its crates, so the plugin's page does too.

What SLH-DSA costs, measured through the plugin on an M-series Mac (one call each, the
request's whole time; signing includes working the public half out again, about a tenth):

| Set | Signature | Key pair | Sign | Verify |
|---|---|---|---|---|
| sha2-128s | 7,856 bytes | 10 ms | 88 ms | 1 ms |
| sha2-128f | 17,088 | under 1 ms | 4 ms | under 1 ms |
| sha2-192s | 16,224 | 15 ms | 165 ms | under 1 ms |
| sha2-256s | 29,792 | 10 ms | 143 ms | under 1 ms |
| sha2-256f | 49,856 | 1 ms | 14 ms | 1 ms |
| shake-128s | 7,856 | 39 ms | 369 ms | 1 ms |
| shake-192s | 16,224 | 59 ms | 645 ms | 1 ms |
| shake-256s | 29,792 | 40 ms | 554 ms | 1 ms |
| shake-256f | 49,856 | 3 ms | 55 ms | 2 ms |

An ML-DSA-65 signature is 3,309 bytes and a hybrid one 3,373; an X-Wing public key is
1,216 bytes and its `enc` 1,120, against 32 and 32 for X25519.

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-943 | No builtin turns base64 into bytes or hex: the first ML-DSA example called `base64.decode`. The Encoding plugin has it; the examples here avoid a second plugin by asking the plugin for its sizes (`mldsa_sizes`) | 1 |

## New issues

### Q-1932. The `hpke` plugin 1.0.0 took any length for an exported secret, and one too large for memory ended the whole server

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reviewing the new plugin's copy of the same line, then a run | 1 |

Measured on 0.8.30 with the catalog's `hpke.qwer` as it was (website `652ad8e`):
`hpke_export(suite, private, enc, "k", 1000000000000000, {})` printed
`memory allocation of 1000000000000000 bytes failed` and the server exited with 134. Every
request in progress was lost and the next one found no server. The same line was in
`hpke_seal_many` and `hpke_open_many` (`exports: [{ length }]`). 8,161 was already an
error, from the crate; the plugin made room for the bytes before asking it.

```quillo
use "hpke.qwer"
route GET /export/:n(int) {
    let k = hpke_keygen("x25519-sha256-aes128gcm")?
    let s = hpke_seal_many("x25519-sha256-aes128gcm", k.public_key, [], {})?
    { got: hpke_export("x25519-sha256-aes128gcm", k.private_key, s.enc, "k", n, {}).error }
}
```

| Impact | |
|---|---|
| **Functionality** | A program that passed a number from outside as the length could be stopped by it. One that wrote the length itself (the usual case: 16, 32, 64) was never affected |
| **User** | Every visitor of that server: requests in progress cut off, then nothing until the service manager starts it again |
| **Requests** | One request ends the process; with `--instances`, one instance per request sent |
| **Security** | A denial of service by one request, where the length comes from the request. No data is read or changed |

**Fixed** in `hpke` 1.0.1 and written the same way in `hpke_pq` 1.0.0: a length is 0 to
65,535 bytes (what the two-byte length field can say) or an error value, before any room
is made. Eight new checks in `hpke.qwe`'s `/failures` and nine in `hpke_pq.qwe`'s: the
limit and one past it, the KDF's own limit (8,160 for HKDF-SHA256) and one past it, 0, -1,
a length that is not a number, 10^15. RFC 9180's 28 vectors still pass. The general case
is Q-1933, which has the runnable repro.

### Q-1931. The `hpke` crate 0.15.2 panics when an export-only suite is set up on a SHAKE KDF

| Kind | Detected by | Attempts |
|---|---|---|
| loud | the example's first run | 1 |

Not Quillo's bug. Measured: `setup_sender::<ExportOnlyAead, KdfShake256, XWing>` panics at
`src/kdf/one_stage_kdf.rs:143`, "range end index 192 out of range for slice of length
108". Read from the crate: the key schedule for one-stage KDFs writes the key, the nonce
and the exporter secret into a buffer of 32 + 12 + 64 bytes, and the export-only AEAD's
sizes do not fit it. The crate's own tests do not pair the two. Any KEM with any of the
four SHAKE KDFs and `export` reaches it; the HKDF ones do not.

Quillo held it as it should: the visitor got `internal error` with status 500, the log
said `` `hpkepq_seal_many` (hpke_pq.qwer) panicked: range end index 192 ... `` with the
program's line, and the next request was answered.

Repro: [Q-1931-hpke-crate-panics-on-an-export-only-suite-with-a-shake-kdf](../repros/Q-1931-hpke-crate-panics-on-an-export-only-suite-with-a-shake-kdf)
(a 12-line plugin; open on 098900e; it stays open while its pin is `=0.15.2`).

| Impact | |
|---|---|
| **Functionality** | `xwing-shake256-export` and the like cannot be used. `xwing-sha512-export` works, and so does every suite that seals |
| **User** | With the plugin as shipped: an error value naming the KDFs an export-only suite takes. Without the guard it would be `internal error` |
| **Requests** | No change: one failed request, the server goes on |
| **Security** | No change: a panic, not memory read or written out of bounds (the slice index is checked) |

**Done here:** `hpke_pq` refuses the pair before the crate is reached, by name and by
number (`export_only_shake`, `export_only_shake_by_id` in its `/failures`). It refuses the
auth modes the same way: the crate's post-quantum KEMs `assert!` there, by design, and the
plugin says "post-quantum KEMs have no auth mode: prove the sender with a psk, or sign the
message".

**Recommendation:** report it upstream (rozbb/rust-hpke) with the three-line call, and move
the plugin's pin when a fixed version is out. Trade-off: none for Quillo; an issue under
the project's name is public.

**Question 1:** may I open that issue on the crate's repository, from the quillolang
account?

**Outcome (2026-12-14):** no issue was needed. The crate's 0.15.3 sets the context up for
this pair. Measured on Quillo 0.9.2 with the repro's pin moved to `=0.15.3`: `GET /shake`
answers `{"enc_bytes":1120}` with 200, twice, and `/alive` answers. `hpke_pq` 1.0.1 in the
catalog is on `=0.15.3` and has no guard for the pair: its `/many` derives the same 48
bytes on both sides for `xwing-shake128-export`, `mlkem768-shake256-export`,
`mlkem1024p384-turboshake128-export` and the suite written by its numbers (KEM 25722, KDF
19, AEAD 65535), another secret for another context, none for another key; sealing on such
a suite is still refused ("an export-only suite seals nothing: use hpkepq_export"). The
draft's 8 setups, 80 ciphertexts and 40 exports still pass. The repro's pin is `=0.15.3`
now, so it reads fixed.

### Q-1933. A plugin that asks for more memory than there is ends the whole server, and the guide says "an abort" without saying this is one

| Kind | Detected by | Attempts |
|---|---|---|
| docs | Q-1932 | 1 |

Measured: a plugin function `vec![0u8; n]` with n = 10^15 ends the process (`Abort trap:
6`, exit 134); the request after it finds no server. A panic in the same place is one
failed request (Q-1931). The difference is Rust's: a failed allocation does not unwind,
and a plugin is its own library with its own allocator, so Quillo cannot turn it into an
error. The guide's Rust chapter said that `std::process::exit`, an abort or a stack
overflow ends the server; it did not say that running out of memory is such an abort, or
what a plugin's author does about it. The catalog's test harness never passes a huge
size, so it finds none of these.

Repro: [Q-1933-a-plugin-allocation-that-fails-ends-the-server](../repros/Q-1933-a-plugin-allocation-that-fails-ends-the-server)
(open on 098900e, and it stays so: it shows the behaviour the sentence now states).

| Impact | |
|---|---|
| **Functionality** | No change in Quillo. A plugin that sizes a buffer from an argument can end the program |
| **User** | As Q-1932 where a plugin has the flaw |
| **Requests** | As Q-1932 |
| **Security** | A plugin author who reads the sentence caps the size. Under `--secure` nothing more is checked: `quillo check` reads a plugin's text for what it reaches, not for what it allocates |

**Fixed in the guide and the book** (the Rust chapter): "an abort, which is also what Rust
does when memory cannot be had: check a size that comes from the caller before making
room for it". **Not done, and not proposed without a decision:** searching the other 631
plugins for a length taken from an argument. A text search for `vec![0; ` and
`with_capacity(` over the catalog is an afternoon and belongs to a plugin audit of its
own.

### Q-1938. `a and b` is told "use `&&`" only at the top of a statement: inside a call, a list, a map, brackets or an `if` it is a message about a bracket

| Kind | Detected by | Attempts |
|---|---|---|
| loud | `quillo check` | 2 |

Measured on 0.8.30, one line each after `let a = true`, `let b = false`:

| Written | `quillo check` says |
|---|---|
| `let c = a and b` | use `&&` instead of `and` |
| `let c = f(a) or b` | use `||` instead of `or` |
| `let c = not a` | use `!x` instead of `not x` |
| `print(a and b)` | expected `)` after arguments, found `and` |
| `let c = [a and b]` | expected `]` to close the list, found `and` |
| `let c = { k: a and b }` | expected `,` or `}` in map, found `and` |
| `let c = (a and b)` | expected `)`, found `and` |
| `if a and b { print(1) }` | expected `{` after the `if` condition (or write `cond ? a : b`) |

Read from `src/parser.rs`: the hint (`old_syntax_hint`) is asked where a statement ends
with a word left over; the places that expect a closing bracket or a `{` report what they
expected first. Not in the index and not in FEEDBACK108's review of the messages
(searched: ``instead of `and` ``, ``found `and` ``).

Repro: [Q-1938-and-inside-brackets-gets-no-hint.qwe](../repros/Q-1938-and-inside-brackets-gets-no-hint.qwe)
(open on 098900e).

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A writer from Python, SQL, Lua or Ruby reads a message about a bracket in the places where a condition is most often written: an `if`, and an argument. The model wrote `and` in two of five examples, both inside a map |
| **Requests** | No change |
| **Security** | No change |

**Suggestion:** where one of those five places finds the word `and`, `or` or `not` in
place of what it expected, give `old_syntax_hint`'s text as the error. Trade-off: five
call sites in the parser's error path and a test for each; nothing on the path of a
correct program. Not built here: this report changes no Rust.

**Fixed (branch `feedback120`):** the hint is given by the expression itself, in the one
look it already takes at what follows it for a `?`, so it holds wherever an expression is
written and not at five call sites: a call's arguments, a list, a map, brackets, an index, a
lambda, markup (a child and an attribute's value), and the condition of an `if`, an
`else if`, a `while`, a `for` or a match arm's guard. Three more places found while
testing it say the same: a line that begins with the word (`unexpected keyword`), the word
as a map's entry on a line of its own (the next word was "found" where a `,` was wanted),
and a branch of `c ? a and b : 2` (`?` needs a `:`). Between a pattern's alternatives,
`1 or 2 =>` is told `|`, which is the pattern's word. `not` and `then` already said theirs
everywhere. Measured, old against new binary built the same way, the least of ten runs in
turn: `quillo check` of 170,782 lines 6,621.7 M instructions before and 6,610.9 M after;
of a 35-line program 54.45 M and 54.40 M. Tests: `tests/feedback120.rs`. One existing test
row changed: `tests/feedback86_89_parse.rs` held `<p hidden={n > 0 and n > 1>` to the
message about the `}`, which is this issue; it is now held to the hint.

### Q-1934. The RustCrypto crates read a private key only in the seed-only form, and OpenSSL writes the seed with the expanded key by default

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | reading OpenSSL's key with the crate | 2 |

Measured: `openssl genpkey -algorithm ML-DSA-65` writes PKCS#8 whose key is `SEQUENCE {
seed, expanded }` (RFC 9881's "both"); `ml-dsa` 0.1.3's `from_pkcs8_pem` refuses it and
takes only `[0] seed`. The same holds for `ml-kem` 0.3.7 and ML-KEM keys (RFC 9935). A
plugin built on the crate's reader alone would not read the key most people have.

| Impact | |
|---|---|
| **Functionality** | Both plugins read the seed-only form and the "both" form, and check in the second that the expanded key is the seed's own (a damaged or spliced key is an error: `seed_and_key_differ`). A key with the expanded form only is refused with the OpenSSL command that writes the seed |
| **User** | `openssl genpkey` output works as it comes |
| **Requests** | No change |
| **Security** | The consistency check closes a key whose two halves disagree; without it, which half signs would depend on the reader |

**Done in the plugins** (a 14-line DER reader in each, since the forms are three fixed
shapes). Nothing for Quillo to do.

### Q-1935. The `slh-dsa` crate takes a private key whose public half is not its own

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading the crate | 1 |

Read from `slh-dsa` 0.2.0 (`signing_key.rs`, `TryFrom<&[u8]>` and the PKCS#8 reader): the
four parts of a private key are split by length and kept; the public root is not worked
out again. A key with a wrong last part signs, and the signatures check under no public
key. Measured through the plugin, which does work the root out again: a private key with
its last byte changed, and a PEM spliced from two keys, are each the error "this private
key's public half is not the one its secret half gives".

| Impact | |
|---|---|
| **Functionality** | The plugin refuses the key at once; with the crate alone the failure shows only when someone checks a signature |
| **User** | An error at signing in place of signatures nobody can verify |
| **Requests** | Signing does one more tree: about a tenth more time (in the table above) |
| **Security** | No forgery either way. It is a guard against a damaged key being used for months |

**Done in the plugin.** The cost is stated in its doc line.

### Q-1930. The catalog has the post-quantum set (Q-1878's answer), and the guide said every public-key plugin is classical

| Kind | Detected by | Attempts |
|---|---|---|
| docs | reading the Cryptography section after the deploy | 1 |

The guide's "what to do meanwhile" ended: data encrypted to a public key in your own
program "is classical today". With the set live that sentence was out of date.

| Impact | |
|---|---|
| **Functionality** | No change in Quillo |
| **User** | A reader is told where the post-quantum forms are and which to start with |
| **Requests** | No change |
| **Security** | The advice names the hybrid forms first, because no post-quantum crate in the set has had an independent audit |

**Fixed:** the guide's Cryptography section and the book's copy name the five plugins;
the website's Hosting guide does the same in its post-quantum section.

## Two decisions

### Q-1936. Which crates the post-quantum plugins rest on

**Verdict:** the set is on RustCrypto's pure-Rust crates, and every one of their READMEs
says "never been independently audited". Quillo itself uses `aws-lc-rs` for TLS and for
checking the release's ML-DSA signature; `aws-lc-rs` 1.19 has ML-KEM and ML-DSA with a
FIPS-validated module behind them. Read from its documentation, not built here: no context
strings for ML-DSA, no SLH-DSA, no X-Wing, and a C build (a compiler and CMake on the
machine that first builds the plugin, which on Windows is a real step).

| Impact | Pure Rust, as shipped | `aws-lc-rs` for ML-KEM and ML-DSA |
|---|---|---|
| **Functionality** | All five plugins; contexts, deterministic signing, all twelve SLH-DSA sets | Two of five; no contexts; `slh_dsa`, `hpke_pq` stay on RustCrypto anyway |
| **User** | `quillo install` and a Rust toolchain; 8 to 16 s first build | A C toolchain too; a longer first build |
| **Requests** | No change | No change |
| **Security** | Unaudited code doing the post-quantum half; checked here against OpenSSL and the standard's vectors, which finds wrong answers and not side channels | An audited module for two primitives |

**Recommendation:** keep the pure-Rust set, with the notice on each page, and point users
to the hybrid forms (`hybrid_sign`, X-Wing in `hpke_pq`), where the classical half is
audited code and an attacker must break both. Trade-off: until RustCrypto's crates are
audited, a pure ML-DSA or ML-KEM plugin is only as good as its tests.

**Question 2:** keep the pure-Rust crates with the audit notice, or do you want ML-KEM and
ML-DSA built a second time on `aws-lc-rs`?

### Q-1937. What a hybrid signature is: two plain signatures, or the IETF's composite

**Verdict:** `hybrid_sign` 1.0.0 signs the text twice, as it is, and joins the two
signatures (ML-DSA-65 first, then Ed25519): exactly what Quillo's release does in two
files, and each half checks with `openssl pkeyutl -verify`. The IETF's composite ML-DSA
(draft-ietf-lamps-pq-composite-sigs, in IESG evaluation at revision 18 or 19 by a search
on 2026-12-12; no RFC number found) signs a prefixed, hashed form of the text with both,
so that neither half is a valid signature of the text on its own.

| Impact | Two plain signatures, as shipped | Composite, from the draft |
|---|---|---|
| **Functionality** | Checks Quillo's own release and anything signed twice by standard tools | Checks nothing that exists outside its own tests until other tools ship it |
| **User** | Halves can be made and checked with OpenSSL today | One opaque signature; needs the same draft on the other side |
| **Requests** | 3,373 bytes a signature | The same size |
| **Security** | A half can be lifted out and shown as a plain Ed25519 or ML-DSA signature of the same text, if the same keys are also accepted alone somewhere. The plugin's doc says a pair's keys are for the pair only | Halves cannot be reused apart; this is the property the draft exists for |

**Recommendation:** keep 1.0.0 as it is, and add the composite form as new functions when
the RFC is published, checked against its vectors. Trade-off: until then the separation is
a rule the program keeps, not one the format enforces.

**Question 3:** wait for the RFC before adding the composite form, or build it now from
the draft and mark it experimental?

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| `a and b` in two examples, inside a map | Python habit | parse error about a `,` or `}` (Q-1938) | 2 checks |
| `base64.decode(x)` | assumed a builtin beside `json.` | unknown name (Q-943 again) | 1 check |
| `now_ms()`, `body()` in probe programs | guessed names | unknown name, clearly said; found `now()` and `{ json: Type }` in the guide | 2 checks |
| A search and replace of `and` by `&&` over an example | fixing the first row quickly | it also rewrote the comments' prose, and I then copied that style into three new examples; found on rereading the published pages, fixed and redeployed (website `80a870e`) | one extra deploy |
| A damaged-key test that changed the last four base64 characters to `AAA=` | forgot that 64 bytes end in `==` | the test failed on length, not on the damage it meant to make | 1 run |
| `vec![0u8; n]` in the Q-1933 repro, with only its length read | the smallest thing that allocates | the optimizer made nothing and the repro reported "fixed"; `black_box` made it real | 1 run |
| The repros in `serve` mode | the usual mode | `run.mjs` waits five seconds for the server, and a plugin's first build is longer: `script` mode with a wait | 2 runs |
| `tar ... $F` in zsh for the deploy | bash habit | zsh does not split the variable: the first archive held one file. Caught by listing the staged release before the trial | 1 upload |
| Published before rereading | the trial checked status codes and one phrase | the `&&` comments went live for some minutes | see above |

## Limitations

- **ML-KEM gives no error for a changed ciphertext.** By the standard (implicit
  rejection), decapsulating a changed ciphertext, or one meant for another key, gives a
  different 32-byte secret, the same each time. The plugin's doc and its `/changed` route
  say so and show the tag check that then fails. Nothing to fix.
- **The post-quantum KEMs have no auth mode** in HPKE. The plugin names the two
  replacements: a PSK, or a signature.
- **draft-ietf-hpke-pq is not an RFC.** The KEM and KDF numbers may still change; the
  plugin pins `hpke = "=0.15.2"` and says so in its summary.
- **A plugin's `HashMap` comes back with its keys sorted**, not in the order written
  (`{ both, ed25519, mldsa }`). The tries are written to that order. `serde_json` with
  `preserve_order` keeps the order, as `hpke_pq` does.
- **Not tested:** side channels, and the FIPS 204/205 known-answer files (the cross-checks
  with OpenSSL stand in for them). **Linux, tested 2026-12-14 (branch `feedback120`):** on
  aarch64 (Debian trixie in a container, Rust 1.100, a build of 0.9.2) `ml_dsa`, `ml_kem`,
  `slh_dsa`, `hybrid_sign`, `hpke_pq` and `hpke` 1.0.1 build and every request of their
  examples in `plugins/test.mjs` passes, 6 of 6, as on macOS arm64. **Windows, tested
  2026-12-14 (the user's decision of that day: a CI workflow in the website's
  repository):** `.github/workflows/plugins.yml` there builds each plugin a push changes
  and runs its example on Linux, macOS and Windows with the released Quillo, whose
  manifest's two signatures and archive's hash it checks first (`tools/ci-plugins.mjs`).
  Its run 49174065157 (website 8de6801, Quillo 0.9.2): the same six pass, 6 of 6, on
  Windows x64, Linux x64 and macOS arm64.
- **The fixtures hold private keys.** They are throwaway keys made by OpenSSL for the
  tests and say so in their `about` line. The offline signing keys were used only by
  `tools/sign-catalog.mjs`, on the real catalog.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| Context of 255 bytes, 256 bytes (ML-DSA, SLH-DSA) | signs and checks at 255; an error to sign at 256; a check at 256 is false |
| Empty text, unicode text, bytes that are not text, base64url in place of base64 | all sign and check |
| A signature of another level or set, of the same size under another hash (SLH-DSA sha2 against shake) | false, no error |
| A public key of another level | an error naming both sizes |
| Empty, junk, cut-off and all-zero signatures | false |
| A private PEM given as a public one and the reverse | an error naming what was wanted |
| Hybrid: one good half with another signer's other half, both ways | `both: false`, and `hybrid_verify` false |
| Hybrid: an all-zero Ed25519 public key (which passes forged signatures) | refused as a key |
| Hybrid: Ed25519 half of the same text and key | byte for byte OpenSSL's |
| ML-KEM public key with a number out of range | an error, at each level |
| HPKE: wrong info, aad, key, PSK; a changed `enc`; a changed ciphertext; messages out of order | "the message cannot be opened" |
| HPKE: one suite's ciphertext opened under another KDF | cannot be opened |
| HPKE: export of 0, 65,535 and 65,536 bytes; half a PSK; an export-only suite asked to seal | "", 65,535 bytes, an error; an error; an error |
| Two signatures of one text (hedged) | differ, both check; the deterministic form gives the same twice |
| `quillo install hybrid_sign` with the released binary | installs, both catalog signatures checked |
