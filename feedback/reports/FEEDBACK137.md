# Study: encrypted SQLite databases, as GitHub issue 26 proposes

| | |
|---|---|
| App | None: a study of [GitHub issue 26](https://github.com/quillolang/quillo/issues/26), "Add SQLite encryption using rusqlite and sqlcipher", opened by frickc3 on 2026-12-14 |
| Quillo | 0.9.8 (767ec1e, 2026-12-20), the released macOS build; its source read at the same commit |
| Model | Claude Opus 5.5 |
| Tested with | `quillo check` and `quillo run`; two small Rust programs outside Quillo, one with today's SQLite and one with SQLCipher, on macOS (ARM); `cargo deny check licenses` with Quillo's `deny.toml` |
| Q-range | Q-2255 to Q-2264 is this report's block. It uses Q-2255 to Q-2257 |

**Decided by the user, 2026-12-21: yes to all three questions.** `pragma key` and the pragmas like it become
an error where they cannot encrypt (Q-2256); Quillo supports encrypted SQLite databases with
`db.open(path, { passphrase })` (Q-2255); and only in an optional build, the Cargo feature `sqlcipher`, off by
default (Q-2257). They are built on the branch `feedback137`. What follows is the study as it was written.

## The short answer

**The request is sound and the issue's key call works, but its change to `Cargo.toml` should not become
the default build.**

1. SQLCipher encrypted the database, its `-wal` and a `vacuum into` copy, and refused a wrong key.
2. As the default, it would need OpenSSL on Linux and Windows, fail the licence check, and move SQLite
   from 3.54.1 back to 3.53.4 (Q-2257).
3. Today `pragma key` does nothing and gives no error. Someone who knows SQLCipher can believe their data
   is encrypted when it is not (Q-2256). This is worth fixing whatever is decided about the rest.

**Recommended:** an optional build feature, `sqlcipher`, off by default, as `vault` is.

## What the issue proposes

- In `Cargo.toml`, rusqlite's feature `bundled` becomes `bundled-sqlcipher`.
- `connect` takes an optional passphrase and gives it to `sqlite3_key` before the first read.
- A program writes `db.open("secure.db", { passphrase: env("DB_KEY") })`. `db.open("app.db")` stays as it is.

The issue names `db_sqlite.rs`. On `main` this code is `connect` in `src/db.rs`.

## Seen again

None. No earlier report studied SQLCipher. FEEDBACK20 noted only that SQLite has no encryption at rest,
and the guide says so: "There is no SQLCipher (no encryption at rest)".

## New issues

### Q-2256. `pragma key`, SQLCipher's way to encrypt a database, does nothing and gives no error

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | a probe, then reading the file's bytes | 1 |

SQLite ignores a pragma it does not know. `quillo check` says `ok`, the query gives an empty list, and the
program goes on.

```quillo
db.open("plain.db")
db.query("pragma key = 'right'")      // [] and no error
db.exec("create table if not exists t (s text)")
db.exec("insert into t (s) values (?)", "FINDME-SECRET")
```

**Measured:** `plain.db` began with `SQLite format 3`, and `FINDME-SECRET` was readable in it.
**Expected:** an error, since the person asked for encryption and did not get it.

| Impact | |
|---|---|
| **Functionality** | The program runs as if the line were not there |
| **User** | A developer believes the database is encrypted |
| **Requests** | No change |
| **Security** | Anyone who gets the file or a backup reads all of it. It gives an attacker no new way in |

**Recommendation:** in a build without SQLCipher, refuse `pragma key`, `pragma rekey` and `pragma hexkey`
with an error that says this build cannot encrypt. Do it where SQLite compiles the statement (`authorize`
in `src/db.rs` already sees pragmas), not by searching the SQL text. The trade-off: a program that has such
a line today stops working, and learns that its data was never encrypted.

**Question:** should these pragmas become an error?

### Q-2255. A SQLite database cannot be encrypted

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | run-time error | 1 |

```quillo
db.open("secure.db", { passphrase: "right" })
```

**Measured:** `quillo check` says `ok`. The run stops with
`` `db.open` has no option `passphrase` (replicas, raw) ``, and `db.connect` says the same. Nothing is written
unencrypted by mistake.

What exists today: the disk's own encryption, and the `encrypt` plugin (AES-256-GCM), which encrypts chosen
text and files. The plugin does not cover a whole database: its tables, indexes and other columns stay
readable, and an encrypted column cannot be searched or sorted by its value.

| Impact | If `passphrase` is added |
|---|---|
| **Functionality** | A whole SQLite database can be encrypted. Programs that do not use it stay the same |
| **User** | One option to write. A lost passphrase means lost data |
| **Requests** | Slower on encrypted databases only (Q-2257 has the numbers) |
| **Security** | Protects a stolen file, disk or backup. It does not protect against someone who controls the running server, which holds the key |

**Recommendation:** accept the request, with the option name the issue uses, in the optional build of
Q-2257. A normal build should answer `passphrase` with an error that names the build that has it. The
trade-off is a second kind of build to test and document.

**Question:** should Quillo support encrypted SQLite databases?

The issue's patch is a start. These parts are missing from what it shows:

| Part | What is needed |
|---|---|
| Reading the option | `slot_for` refuses every option but `replicas` and `raw`. `db.connect`, a declared `database` and `{tenant}` files need an answer too |
| A wrong key | SQLite says "file is not a database", which Quillo reports as "enc.db is not a SQLite database". With a passphrase it should say that the key is wrong or the file is not encrypted |
| An empty passphrase | SQLCipher refuses it, with a bare error code. Say that the passphrase is empty, which is what an unset variable in `.env` often gives |
| An existing plain database | A key does not encrypt it: the open fails. The guide needs a way to move the data across |
| `attach` | A plain database attached to an encrypted one needs `key ''`, or it fails |
| PostgreSQL and MySQL | `passphrase` should be an error there, not ignored |
| `quillo test` | It opens a database in memory instead. Decide whether the passphrase is checked |
| Secrets | The passphrase must not appear in an error, a log or a development page |
| Tests and docs | Happy path and edge tests; the guide, the book and the changelog say today that this does not exist |

### Q-2257. SQLCipher in the default build would change every release

| Kind | Detected by | Attempts |
|---|---|---|
| limitation, perf | reading the build script; `cargo deny`; measurement | 2 |

| Area | What happens with `bundled-sqlcipher` | How it is known |
|---|---|---|
| macOS | Uses Apple's own cryptography; no OpenSSL | built |
| Linux | Links the system's `libcrypto`, so the binary needs a matching OpenSSL where it runs | read |
| Windows | The build stops unless OpenSSL is installed and `OPENSSL_DIR` names it | read |
| Android | Asks for a `libcrypto` too, so OpenSSL has to be supplied | read |
| SQLite's version | 3.53.4, where Quillo has 3.54.1. Updates wait for SQLCipher's | measured |
| Licences | `cargo deny` fails: `blessing` and `WTFPL` are not on the list in `deny.toml` | measured |
| Temporary tables | Kept in memory by default, not in files | measured |

`bundled-sqlcipher-vendored-openssl` builds OpenSSL into the binary. It should remove the need for a system
copy, at the cost of a second large cryptography library to build and keep patched beside `aws-lc` and
`ring`. It was not built here.

**Speed and memory,** in a Rust program that inserts 200,000 rows, makes 5,000 small writes, 300,000 cached
reads and 10 full scans:

| | Today's SQLite | SQLCipher, no key | SQLCipher, with a key |
|---|---|---|---|
| Instructions, whole run (middle of 3) | 8,343 M | 8,463 M (+1.4%) | 11,431 M (+37%) |
| Peak memory (middle of 3) | 3.6 MB | 4.2 MB | 4.3 MB |
| Opening a new database (middle of 5) | 0.49 ms | 0.63 ms | 80 ms |
| 5,000 small writes (middle of 5) | 40 ms | 45 ms | 89 ms |
| 10 full scans (middle of 5) | 120 ms | 116 ms | 307 ms |
| 300,000 cached reads (middle of 5) | 222 ms | 278 ms | 267 ms |

Trust the instruction counts first. Other work was running on the machine, and the times moved by up to
half between rounds; the cached reads show no clear difference.

| Impact | If SQLCipher became the default |
|---|---|
| **Functionality** | Encryption is available everywhere; SQLite goes back one minor version |
| **User** | A Linux user without the right OpenSSL cannot start Quillo, unless it is built in |
| **Requests** | About 1.4% more instructions in SQLite for programs that never use a key |
| **Security** | Encryption at rest for those who ask, and one more cryptography library to patch for everyone |

**Recommendation:** a Cargo feature, `sqlcipher`, off by default. Normal releases keep their speed, their
SQLite version and their dependencies, as the rule "no change slows Quillo" asks. The trade-off: someone who
wants encryption builds Quillo from source, until there is enough demand for a separate download. The licence
list needs a decision even so, because `deny.toml` checks all features.

**Question:** should encryption be an optional build, rather than part of every release?

## Where the AI struggled

| What I did first | Why | What happened | Cost |
|---|---|---|---|
| Counted instructions with the program and its argument in one variable | bash habit; the shell was zsh | The benchmark never ran, and the counts were of a failed start. The 1 M instructions gave it away | 1 rerun |
| Gave `cargo deny` the policy with `--config` | An older form of the command | It refused the option; the file had to be in the project's folder | 2 runs |

## Limitations

- SQLCipher was not built into Quillo. The numbers are SQLite's alone, so a whole request would change by
  less than they show.
- Only macOS on ARM was built and measured. Linux, Windows and Android are from reading the build script of
  `libsqlite3-sys` 0.39.1.
- Encryption was checked by looking for known text in the files. SQLCipher's cryptography was not reviewed.

## Edge cases checked that behave well

All but the last two rows are SQLCipher in the test program, with the issue's key call.

| Case | Result |
|---|---|
| The right key | the row is read back |
| The `-wal` file while the database is open | the secret text is not in it |
| `vacuum into 'copy.db'` | the copy is encrypted, and opens with the same key |
| A wrong key, or none | refused at the first read |
| A key on an existing plain database | refused |
| A key with `:memory:` | opens |
| `db.open` with `passphrase` in Quillo 0.9.8 | refused; nothing is written |
| An encrypted file opened by Quillo 0.9.8 | an error value: "enc.db is not a SQLite database" |

## Suggested order

| # | Step | Issue | Done when |
|---|---|---|---|
| 1 | Refuse `pragma key`, `rekey` and `hexkey` in a build that cannot encrypt | Q-2256 | the repro reads fixed; other pragmas still work; query speed is unchanged, old build against new |
| 2 | Decide on the optional build and the two licences | Q-2257 | the decisions are written down |
| 3 | Build `passphrase` behind the feature | Q-2255 | the missing parts above are done, with tests on Linux, macOS and Windows |
| 4 | Reply to frickc3 on issue 26 | Q-2255 | they know what was decided, and are credited for the patch |

Repros: [Q-2255](../repros/Q-2255-db-open-has-no-passphrase.qwe) and
[Q-2256](../repros/Q-2256-pragma-key-does-nothing-silently.qwe). Q-2257 is about the build, so it has none.
