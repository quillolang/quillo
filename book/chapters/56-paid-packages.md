# Paid packages

Quillo lets third-party vendors distribute paid UI components and Rust plugins as encrypted `.qwep` packages that official Quillo binaries unlock at run time against a signed vendor lease.

- **Free plugins** stay plain `.qwer` files from `quillo install <name>`.
- **Paid packages** use `.qwep`, installed with `quillo add` and managed through `quillo.lock` and environment secrets.
- Interested in selling components or plugins on Quillo? See the [Vendors page](/vendors/).

## Official builds and self-built binaries

Paid `.qwep` decryption lives in the closed `quillo-vault` crate linked only into official Quillo releases (built with `--features vault` and `QUILLO_PACKAGE_SECRET`).

Public source checkouts (`cargo build` / `cargo test` from GitHub) link the open stub `crates/quillo-vault`, which:

- Still reads `.qwep` **unencrypted public headers** so `quillo check`, editors (`quillo lsp`), and CI type-checking work with no license key.
- Refuses to unlock, execute, or pack `.qwep` packages with: `this package needs an official Quillo build`.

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
| `.quillo/leases/` | No (`.gitignore`) | Machine-bound Ed25519-signed vendor lease cache (7-day offline grace default) |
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
