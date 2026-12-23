# Installing {#install}

One binary: download a prebuilt [release](https://github.com/quillolang/quillo/releases) or install from source with Cargo (Rust 1.94+ and a C compiler).

```sh
# Install from source & scaffold your first app
cargo install --git https://github.com/quillolang/quillo quillo
quillo new myapp && cd myapp
quillo run main.qwe --watch     # http://127.0.0.1:8080
```

## Download

Each [release](https://github.com/quillolang/quillo/releases) has `quillo` built for:

| System | File |
|---|---|
| Linux, x86-64 | `quillo-<version>-x86_64-unknown-linux-gnu.tar.gz` |
| Linux, ARM | `quillo-<version>-aarch64-unknown-linux-gnu.tar.gz` |
| macOS, Apple silicon | `quillo-<version>-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `quillo-<version>-x86_64-apple-darwin.tar.gz` |
| Windows | `quillo-<version>-x86_64-pc-windows-msvc.zip` |

Not sure which? `uname -sm` says: `Linux x86_64`, `Linux aarch64`, `Darwin arm64` or
`Darwin x86_64`. A build for another system does not start (`cannot execute binary
file`); in Git Bash on Windows, run `quillo.exe` from the Windows zip.

On Windows, keep `quillo.exe` out of a folder OneDrive (or another sync tool) keeps:
started from one, it took 0.7 s longer each time on a company laptop. `quillo` starts in
about 10 ms on Windows itself; on a managed machine, security software that looks at each
program as it starts can add a second or more, which your IT can lift for its folder.

Unpack it and put `quillo` on your `PATH`. The Linux builds of 0.9.11 are linked against
glibc 2.17, and start on CentOS 7, CloudLinux 7 and 8, AlmaLinux 8 and anything newer (see
[Shared hosting](#shared-hosting)); 0.6.0's needed glibc 2.35 or later. They are built without `quillo app`
(desktop windows): build from source with `--features app` for that. Beside each
archive is a `.sha256` that checks the download:

```sh
shasum -a 256 -c quillo-v0.9.11-aarch64-apple-darwin.tar.gz.sha256    # macOS
sha256sum -c quillo-v0.9.11-x86_64-unknown-linux-gnu.tar.gz.sha256     # Linux
```

That says the download is whole. Who made it is said by the release's signed list
*(since 0.8.30)*: `SHA256SUMS` names the release and each archive's SHA-256, and is signed
twice with keys kept off every server, by Ed25519 (`SHA256SUMS.sig`) and by ML-DSA-65
(`SHA256SUMS.mldsa.sig`), a signature a quantum computer does not forge. The public
keys are in Quillo's source (`src/keys/`) and here:
[quillo-release-ed25519.pem](https://quillolang.org/keys/quillo-release-ed25519.pem),
[quillo-release-mldsa65.pem](https://quillolang.org/keys/quillo-release-mldsa65.pem).
To check by hand, with the three files beside the archive (OpenSSL 3.5 or later for
ML-DSA):

```sh
base64 -d < SHA256SUMS.sig > ed.bin
base64 -d < SHA256SUMS.mldsa.sig > ml.bin
openssl pkeyutl -verify -pubin -inkey quillo-release-ed25519.pem -rawin -in SHA256SUMS -sigfile ed.bin
openssl pkeyutl -verify -pubin -inkey quillo-release-mldsa65.pem -rawin -in SHA256SUMS -sigfile ml.bin
grep aarch64-apple-darwin SHA256SUMS | shasum -a 256 -c     # sha256sum -c on Linux
```

Each `openssl` line answers `Signature Verified Successfully`, and the last one `OK`.
`quillo build --binary --target` makes the same check itself before it takes another
platform's Quillo.

Releases have these two keys of their own *(since 0.9.4)*. A release of 0.8.30 to 0.9.3
is checked the same way with the two keys of then,
[quillo-ed25519.pem](https://quillolang.org/keys/quillo-ed25519.pem) and
[quillo-mldsa65.pem](https://quillolang.org/keys/quillo-mldsa65.pem), which sign the plugin catalog that
`quillo install` checks, and since 0.9.4 nothing else: a file signed with the catalog's
keys is not taken for a release.

The rest of this chapter is for building it yourself.

## What you need

| | Needed for | How to get it |
|---|---|---|
| **Rust 1.94 or later** | building Quillo | [rustup.rs](https://rustup.rs), then `rustup update stable` to stay current |
| **A C compiler** | building: a few dependencies compile C (the bundled SQLite, `aws-lc`, `ring`, mimalloc) | macOS: Xcode's command line tools. Linux: gcc or clang. Windows: Visual Studio's C++ build tools |
| **git** | getting the source | [git-scm.com](https://git-scm.com), or your package manager |
| **About 1 GB of disk** | Cargo's compiled dependencies, kept in `target/` to make the next build fast. Quillo itself is a binary of about 40 MB; the tests take about 6 GB more | `target/` can be deleted once `quillo` is installed |

## Check your machine

The repository has a script that checks all of this, says what to install for anything
missing, and with `--build` builds Quillo and runs the sample app to prove it works:

```sh
# macOS, Linux, WSL
sh scripts/doctor.sh --build

# Windows, in PowerShell
powershell -ExecutionPolicy Bypass -File scripts\doctor.ps1 -Build
```

It installs nothing: each line it marks *missing* comes with the command that fixes it.
It also points out a `quillo` on your `PATH` older than the one just built: that one runs
when you type `quillo`, and fails on newer code as if the code were wrong
(`cargo install --path .` replaces it).

```
To build and run Quillo
  ok       Rust 1.99.0
  ok       C compiler (Apple clang version 21.0.0)
  ok       17 GB free on disk
  ok       port 8080 is free (quillo run's default)

Optional: the tests, and extras
  ok       Node 24.11.0
  --       Chrome or Chromium: the browser tests are skipped without it
           install it, or set QUILLO_CHROME to its path
```

## macOS

```sh
# The C compiler, then Rust
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

git clone https://github.com/quillolang/quillo.git && cd quillo
sh scripts/doctor.sh --build
```

## Linux

The C compiler and git, from your distribution, then Rust from rustup (a distribution's
own Rust is often older than 1.94):

```sh
sudo apt-get install build-essential git curl    # Debian, Ubuntu
sudo dnf install gcc make git                    # Fedora
sudo pacman -S base-devel git                    # Arch

# Then Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
git clone https://github.com/quillolang/quillo.git && cd quillo
sh scripts/doctor.sh --build
```

## Windows

Rust's Windows toolchain links with Microsoft's C++ build tools. `rustup-init.exe` offers
to install them; with winget, all three come in a PowerShell window:

```sh
winget install Microsoft.VisualStudio.2022.BuildTools `
    --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install Rustlang.Rustup
winget install Git.Git
```

Then, in a new PowerShell window (so it sees them):

```sh
git clone https://github.com/quillolang/quillo.git; cd quillo
powershell -ExecutionPolicy Bypass -File scripts\doctor.ps1 -Build
```

Quillo is built and tested on Windows in CI; macOS and Linux are where it is used most.
In [WSL](https://learn.microsoft.com/windows/wsl/install), follow the Linux steps.

## Building

```sh
cargo build --release    # the binary is target/release/quillo
cargo install --path .   # or: build it and put quillo on your PATH
```

Without a clone, Cargo can fetch, build and install it in one step:

```sh
cargo install --git https://github.com/quillolang/quillo quillo
```

Then run the sample app in the clone, `quillo run app/main.qwe --watch`, and open
http://localhost:8080. `--watch` is an option of `quillo run`: it reloads the program
when a file changes and puts the change into the open pages, keeping what they hold. [The options](#running-quillo) lists the others.

## What Cargo downloads

The first build fetches Quillo's Rust dependencies from crates.io and builds them; none of
them is installed by hand, and none needs a library from the system:

| | Crates |
|---|---|
| HTTP and waiting | `mio`, `httparse`, `h2`, `tokio`, `ureq` (HTTP/1.1 & HTTP/2 server/client) |
| Databases | `rusqlite` with SQLite built in, `tokio-postgres` and `postgres`, `mysql_async` |
| TLS | `rustls` on `aws-lc-rs` (which brings the post-quantum key exchange and ML-DSA *(since 0.8.30)*), `tokio-rustls`, `rcgen`, and `webpki-roots`: no OpenSSL |
| Compiled numbers | `cranelift-*`, the code generator for [compiled numbers](#compiled-numbers) |
| Real time | `wtransport`, `quinn`, `h3`, `h3-quinn` for WebTransport and HTTP/3 (QUIC) |
| The rest | `image`, `pulldown-cmark` (Markdown), `argon2` and `sha2` (passwords, hashes), `serde_json`, `flate2`, `libmimalloc-sys` (the allocator) |

Four of them are features, on by default, that a smaller build can leave out:

| Feature | Brings | Without it |
|---|---|---|
| `postgres` | PostgreSQL for `db` *(since 0.9.7; always in before)* | SQLite and MySQL still work |
| `mysql` | MySQL and MariaDB for `db` | SQLite and PostgreSQL still work |
| `jit` | compiled numbers (Cranelift) | arithmetic runs in the interpreter, with the same answers |
| `realtime` | WebTransport and HTTP/3 (QUIC) | pages use a WebSocket, HTTP/3 disabled |

```sh
# For example, without MySQL and WebTransport:
cargo build --release --no-default-features --features jit,postgres
```

One more, `app`, is off by default: `cargo build --release --features app` adds
`quillo app`, a program in a native window (`wry`, `tao`, `muda`).

## Optional: the tests, and extras

| | Needed for | Found by |
|---|---|---|
| **Node 22 or later** | the component compiler's tests, the browser tests, the [VS Code extension](https://github.com/quillolang/editors); the money tests compare with Node 24's CLDR data, and skip on older ones | `node` on your PATH |
| **Chrome or Chromium** | the browser tests (skipped without it) | the usual places, or `QUILLO_CHROME` |
| **PostgreSQL** | its tests, which start a server of their own (skipped without it) | `initdb` and `pg_ctl` on your PATH or in Homebrew's folders, or `QUILLO_TEST_PG_BIN` |
| **MariaDB** | its tests, the same way | `mariadbd` and `mariadb-install-db`, or `QUILLO_TEST_MYSQL_BIN` |
| **limer** | the tests of several servers behind it | `LIMER`, or `../limer/limer` |
| **The network** | the Rust (`.qwer`) tests, whose first build fetches a crate; they are not skipped | crates.io |
| **WebKitGTK 4.1, GTK 3** (Linux) | `quillo app` | `sudo apt-get install libwebkit2gtk-4.1-dev libgtk-3-dev` |
| **WebView2** (Windows) | `quillo app` | part of Windows 11; [an installer](https://developer.microsoft.com/microsoft-edge/webview2/) for Windows 10 |

`cargo test` runs everything it can and says what it skipped; `QUILLO_TEST_LOG=1` shows
the output of the servers the tests start.

## Which systems

Releases are built for Linux and macOS, on x86-64 and ARM, and for Windows (see
[Download](#download)). On Windows, `quillo dap` (the debugger) is not there yet, and
`quillo run`'s `--with` option (`quillo run main.qwe --with "npx tailwindcss ..."`,
a command run beside the program) needs a `sh` on the `PATH`.

## Running a program

The `quillo` binary is all a program needs to run (see [Hosting](#hosting) for
putting one online): SQLite is built in. A program that
uses PostgreSQL or MySQL needs a server to connect to, like any program. One with
[Rust files](#rust) (`.qwer`) builds them with Cargo the first time it starts, so
it needs Rust there too, unless you build them beforehand with `quillo build app.qwe` and
deploy `.quillo/native/` with it (or pack everything into a single self-extracting executable with `quillo build app.qwe --binary` *(since 0.8.21)*).
