# Paid packages

Quillo lets third-party vendors distribute paid UI components and Rust plugins as encrypted `.qwep` packages that official Quillo binaries unlock at run time against a signed vendor lease.

- **Free plugins** stay plain `.qwer` files from `quillo install <name>`.
- **Paid packages** use `.qwep`, installed with `quillo add` and managed through `quillo.lock` and environment secrets.
- Interested in selling components or plugins on Quillo? See the [Vendors page](https://quillolang.org/vendors/).

## Official builds and self-built binaries

Paid `.qwep` decryption lives in the closed `quillo-vault` crate linked only into official Quillo releases (built with `--features vault` and `QUILLO_PACKAGE_SECRET`).

Public source checkouts (`cargo build` / `cargo test` from GitHub) link the open stub `crates/quillo-vault`, which:

- Still reads `.qwep` **unencrypted public headers** so `quillo check`, editors (`quillo lsp`), and CI type-checking work with no license key.
- Refuses to unlock, execute, or pack `.qwep` packages with: `this package needs an official Quillo build`.

## What a paid package resists

A paid package resists casual copying: a `.qwep` file alone opens nowhere, a self-built Quillo opens none, and an official build checks a lease's signature, machine and dates at each start and again while the program runs. It does not resist a customer who holds a lease and wants the source: the code runs on the customer's machine, and both halves of a package's key are there once a lease has been (the build's half is in every official binary, the vendor's half is in the lease, and it is the same for every customer of that package version), while a lease's dates are read against that machine's own clock.

So a paid package is a license made convenient to keep, not a safe. What must stay secret belongs on the vendor's own server, behind an API the package calls.

## Installing a paid component or plugin

Activate a license with `quillo add`:

```shell
# Pass key via stdin so it stays out of shell history
printf '%s\n' "$ACME_KEY" | quillo add acme component charts --license-key -

# Or read QUILLO_LICENSE_<VENDOR> from the environment or site.env
export QUILLO_LICENSE_ACME="ql_live_..."
quillo add acme plugin pdf_pro
```

Use it in your program just like any `.qwe` or `.qwer` file:

```quillo
use "charts.qwep"

route GET /dashboard = <Chart title="Revenue"/>
```

To release a license seat and remove a package:

```shell
quillo remove acme component charts
```

`quillo remove` notifies the vendor's `/release` endpoint, deletes `.qwep` and `.quillo/leases/` state, updates `quillo.lock`, and reminds you if the key is still in `site.env`.

## Keeping secrets out of git

| Artifact | Committed? | Holds |
|---|---|---|
| `quillo.lock` | Yes | Vendor, product, kind, version, `.qwep` SHA-256, and file/download URL |
| `.quillo/leases/` | No (`.gitignore`) | The vendor's signed lease for this machine, kept for the time the vendor allows a program to run with the vendor out of reach |
| `QUILLO_LICENSE_<VENDOR>` | Never | Raw license key (read only from process environment or `site.env`) |

Quillo **never** reads `QUILLO_LICENSE_*` keys from `.env` (which teams often share or commit accidentally). `quillo check` emits a warning if a key-shaped string or `QUILLO_LICENSE_` entry appears in source files or `.env`.

On a fresh clone or deploy with `quillo.lock` and `QUILLO_LICENSE_<VENDOR>` set in the environment, `quillo run` automatically fetches missing `.qwep` files matching the lockfile SHA-256.

## Host policy (`[packages]`)

Hosting providers and server administrators can restrict or disable paid packages in `/etc/quillo/policy.toml` or `quillo.policy`:

```toml
[packages]
paid = true
vendors = ["acme", "stripe"]
```

Setting `paid = false` forbids loading or checking any `.qwep` package. Each policy layer can only narrow allowed vendors.

## For vendors: the license server

A vendor in Quillo's signed catalog (how to join it is on the [Vendors page](https://quillolang.org/vendors/)) runs an `https` server at the catalog entry's `endpoint`. Quillo reads one file from it and posts JSON to three addresses under it:

| Request | Sent by | JSON body |
|---|---|---|
| `GET <endpoint>/catalog.json` (or the entry's `catalog` address) | `quillo add` | none |
| `POST <endpoint>/activate` | `quillo add` | `vendor`, `product`, `kind`, `version`, `license_key`, `machine` |
| `POST <endpoint>/verify` | each start of a program that uses the package where the license key is set, and a running program from an hour before its lease expires | the same six |
| `POST <endpoint>/release` | `quillo remove` | `vendor`, `product`, `kind`, `license_key`, `machine` |

```json
{"vendor":"acme","product":"charts","kind":"component","version":"1.2.0","license_key":"ql_live_...","machine":"5f4dcc3b5aa765d61d8327deb882cf992b95990a9151374abd8ff8c5a7a0fe08"}
```

- `license_key` is the key as the customer holds it, which is why an `endpoint` that is not `https` is refused with the whole catalog.
- `machine` is 64 hex characters made from the system's own id of the installation. It means nothing outside Quillo: copy it into the lease as it came.
- `kind` is `component` or `plugin`. `version` is the package version the customer is installing or running.
- Quillo waits 10 seconds for a connection and 30 for the whole answer.

What the server answers:

| Answer | To `/activate` | To `/verify` |
|---|---|---|
| `2xx` with a lease | The package is downloaded and the lease kept in `.quillo/leases/` | The package opens and the lease replaces the kept one |
| `401`, `403` or `404`, with `{"error": "why"}` | `quillo add` stops and prints the status and the body | A refusal: the customer is shown `why`, the kept lease is removed, and the package does not load. In a running program it is unloaded, or the program stops, as `on_refusal` says |
| Anything else, or no answer | `quillo add` stops | Out of reach: the kept lease goes on until `expires` plus `grace_secs`, then the package is refused |

The answer to `/release` is not read.

`catalog.json` lists what the vendor sells. Quillo reads `name`, `kind`, `version`, `sha256` and `url` of each package and nothing else:

```json
{"format": 1, "packages": [
  {"name": "charts", "kind": "component", "version": "1.2.0",
   "sha256": "<64 hex characters: the SHA-256 of the .qwep file>",
   "url": "https://licenses.acme.example/quillo/charts-1.2.0.qwep"}
]}
```

A package's `url` is `https` with no user or password in it, on the host of the vendor's `endpoint` or `catalog` or of Quillo's registry. The file is at most 16 MB and must have the `sha256` the catalog states.

## The lease

What the server sends is one JSON object with three fields. *(Format 2, since 0.9.12.)*

| Field | Holds |
|---|---|
| `format` | `2` |
| `lease` | The lease itself, **as text**: a JSON object written out to a string |
| `signature` | The vendor's signature over that text, as below: 64 bytes in base64 |

The text in `lease` holds these thirteen fields, in any order:

| Field | Holds |
|---|---|
| `lease_id` | The vendor's own id for this lease |
| `license_hash` | The vendor's own reference to the license, for example the SHA-256 of the key in hex. Quillo does not read it. Never the key itself: a lease is kept in a file |
| `vendor`, `product`, `kind` | As in the request. A lease for another vendor, product or kind is refused |
| `version_range` | The package versions the lease covers: `*` (all), `=1.2.3` (that one), `^1.2` (semver's caret: `1.2.0` and up, below `2.0.0`; `^0.2` stays below `0.3.0`), or `1.2` (the versions that begin so). A pre-release such as `2.0.0-rc.1` is covered by `*` or by its own `=`. Any other form, and an empty range, covers nothing |
| `limits` | An object with `seats`, `max_pages`, `max_components` (numbers) and `tier` (text), each of which may be `null` or left out. Quillo refuses a component package that holds more components than `max_components`; the other three are the vendor's to count, carried under the signature |
| `machine` | The request's `machine`. A lease for another machine is refused |
| `issued`, `expires` | Unix seconds. A lease just received opens nothing after `expires`; a kept one still does for `grace_secs` more, while the vendor cannot be reached |
| `grace_secs` | Those seconds: `604800` is seven days offline, `0` is none. The vendor chooses; Quillo has no default |
| `on_refusal` | `unload` (the refused package's calls fail, the program goes on) or `stop` (the program stops). The catalog entry's own `on_refusal`, where it has one, is used instead |
| `key_share` | The `key_share` that `quillo pack --key-out` wrote for this package version: 32 bytes in base64 |

Base64 is read in the URL form (`-` and `_`) or the standard one (`+` and `/`), with or without `=` at the end. Every field but `limits`' four members must be there, once. Numbers are whole numbers in digits: `604800`, never `604800.0`. Fields Quillo does not know are skipped.

## What the signature covers

The signature is Ed25519 over these bytes, made with the key whose public half (32 bytes, in base64) is the vendor's `public_key` in Quillo's catalog:

1. The line `quillo-lease-v2`, ended by one newline byte (`0x0A`).
2. Then the text in `lease`, in UTF-8, exactly as it is sent.

Quillo checks the signature against the text it received and only then reads it, so any JSON writer will do: the order of the fields, the spaces and the way letters are escaped are the vendor's own. The one rule is to **write the lease out once**, and to sign and send that same text. In JavaScript:

```js
import crypto from "node:crypto";

function answer(lease, privateKey) {
  const text = JSON.stringify(lease);
  const signature = crypto.sign(null, Buffer.from("quillo-lease-v2\n" + text), privateKey).toString("base64url");
  return JSON.stringify({ format: 2, lease: text, signature });
}
```

A lease written out a second time for the answer may differ by a space, and the customer then sees "failed vendor signature check".

## Test vectors

Two answers, to check a license server against before its first customer. The key is the first test key of RFC 8032, which anyone can make again: never sign a real lease with it. Ed25519 gives one signature for a key and a message, so a server that signs the same text must produce the same signature.

| | |
|---|---|
| Private key (seed), hex | `9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60` |
| Public key, hex | `d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a` |
| Public key as the catalog holds it | `11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo` |

### Vector 1: as JavaScript writes it

The answer:

```json
{
  "format": 2,
  "lease": "{\"lease_id\":\"ls_0001\",\"license_hash\":\"78fdf025538262cd670031530d0f7d1556a6152b614e10211238f50ac2bc5fb4\",\"vendor\":\"acme\",\"product\":\"charts\",\"kind\":\"component\",\"version_range\":\"^1.0\",\"limits\":{\"seats\":5,\"tier\":\"pro\"},\"machine\":\"5f4dcc3b5aa765d61d8327deb882cf992b95990a9151374abd8ff8c5a7a0fe08\",\"issued\":1796000000,\"expires\":1796604800,\"grace_secs\":604800,\"on_refusal\":\"unload\",\"key_share\":\"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8\"}",
  "signature": "GnH8qacx24yG0OSQPKrPy6iHY89HLD_P9pHpx3n5CrOphetTQYMZ8r0wtgwAp2P8ee16gW76rFooJXghQkC0BA"
}
```

The bytes that are signed (two lines: the second has no newline after it):

```text
quillo-lease-v2
{"lease_id":"ls_0001","license_hash":"78fdf025538262cd670031530d0f7d1556a6152b614e10211238f50ac2bc5fb4","vendor":"acme","product":"charts","kind":"component","version_range":"^1.0","limits":{"seats":5,"tier":"pro"},"machine":"5f4dcc3b5aa765d61d8327deb882cf992b95990a9151374abd8ff8c5a7a0fe08","issued":1796000000,"expires":1796604800,"grace_secs":604800,"on_refusal":"unload","key_share":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"}
```

### Vector 2: as Python writes it

The text has a space after each `:` and `,` and its letters outside ASCII escaped, as Python's `json.dumps` writes them. Its fields come in another order, with a `note` Quillo does not know, and a `tier` that holds quotes, a slash, a tab and a backslash. The answer:

```json
{"signature": "kfVKJ8WGy-COp6v1Mzr7hakWfUx1HDJYHoe7JzibreXL3rsfH2TXXNQ76D0ybLwhNaMDKhITnuYd6y578IqMCw", "lease": "{\"key_share\": \"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8\", \"note\": \"signed with the rest\", \"on_refusal\": \"stop\", \"grace_secs\": 0, \"expires\": 1796003600, \"issued\": 1796000000, \"machine\": \"5f4dcc3b5aa765d61d8327deb882cf992b95990a9151374abd8ff8c5a7a0fe08\", \"limits\": {\"tier\": \"\\u00c9quipe \\\"A\\\"/\\u65e5\\u672c\\t1\\\\2\"}, \"version_range\": \"=1.2.0\", \"kind\": \"plugin\", \"product\": \"pdf_pro\", \"vendor\": \"acme\", \"license_hash\": \"\", \"lease_id\": \"ls_0002\"}", "format": 2}
```

The bytes that are signed:

```text
quillo-lease-v2
{"key_share": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8", "note": "signed with the rest", "on_refusal": "stop", "grace_secs": 0, "expires": 1796003600, "issued": 1796000000, "machine": "5f4dcc3b5aa765d61d8327deb882cf992b95990a9151374abd8ff8c5a7a0fe08", "limits": {"tier": "\u00c9quipe \"A\"/\u65e5\u672c\t1\\2"}, "version_range": "=1.2.0", "kind": "plugin", "product": "pdf_pro", "vendor": "acme", "license_hash": "", "lease_id": "ls_0002"}
```

Both are held to the letter by a test of the closed vault crate and by `tools/lease-vectors.test.mjs` in the website's repository, which signs and checks them with Node's own Ed25519 and no code of Quillo's.
