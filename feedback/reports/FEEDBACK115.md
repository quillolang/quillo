# Feedback from checking Quillo against a video's ticket overselling race

| | |
|---|---|
| App | None: a check done at the user's request, 2026-12-09: "check if quillo is immune to this", of the video "I Built the Same Backend in Rust, Go & TypeScript" (The Program One, https://www.youtube.com/watch?v=UetilhCSJYo). The video's ticket API was written in Quillo (a 60-line program, kept as the repro of Q-1830) |
| Quillo | `quillo 0.8.27 (ffe484d, 2026-12-09)`, the release build in `target/release`, on branch `feedback114` |
| Model | Claude (Fable 5.2, `claude-fable-5-2`) |
| Tested with | `quillo check`, `quillo run`, `wrk` (400 connections for the overselling runs; 1 and 64 connections for the cost runs, three rounds, the four ways alternated), curl, on SQLite (one process, and two processes on one file), a temporary PostgreSQL 17 and a temporary MariaDB 12.3.3 on this machine (TCP loopback); `node feedback/run.mjs Q-1830 Q-1831`. Counted: `db.transaction` in the `.qwe` files of `app/`. Read: the guide (Database, Isolation and retries), [FEEDBACK43](FEEDBACK43.md). MySQL itself is not installed here and was not run |
| Q-range | Q-1830 to Q-1849 is this report's block, after FEEDBACK114's Q-1810 to Q-1829. It uses Q-1830 to Q-1832 |

This is a report only. No source was changed and nothing is built. Two repros are saved in
`feedback/repros/` and both are open on ffe484d. `feedback/INDEX.md` is not changed, as for
the earlier studies; `run.mjs --update` was not run. The plugin catalog was not searched:
the findings are about `db.transaction` and `quillo check`, and no builtin is proposed.

**What the video shows.** A handler sells tickets: it reads the event, checks `sold <
total`, inserts an order and adds one to `sold`, all inside one database transaction. With
20,000 requests in a second for 500 tickets, the Rust backend sold 508, Go 509 and
TypeScript 505. The transaction did not help, because the read and the write are two
steps, and two requests can both read 499. The video fixes it in SQL: `update ... set sold
= sold + 1 where sold < total`.

## The answer

**Quillo is immune on SQLite and not on PostgreSQL. On MariaDB and MySQL it depends on the
server's version.** The same Quillo program, unchanged, gives a different answer on each.

One ticket, two buyers at the same moment (measured, the repro of Q-1830):

| Database | Read, check, write in `db.transaction` | `isolation: "serializable"` | `select ... for update` | `update ... where sold < total` |
|---|---|---|---|---|
| SQLite | sold 1 | sold 1 | not SQLite's | sold 1 |
| PostgreSQL 17 | **sold 2** | sold 1 | sold 1 | sold 1 |
| MariaDB 12.3 | sold 1 | sold 1 | sold 1 | sold 1 |
| MariaDB 12.3, `innodb_snapshot_isolation` off | **sold 2** | sold 1 | sold 1 | sold 1 |

500 tickets under load, 400 connections for 4 s, with no sleep in the handler (measured):

| Database | Read, check, write | The guarded update |
|---|---|---|
| SQLite, one process (88,356 requests) | 500 | 500 |
| SQLite, two Quillo processes on one file | 500 (253 + 247, no 5xx) | 500 |
| PostgreSQL 17 (11,209 and 8,363 requests) | **506, in two runs of two** | 500 |

With `{ isolation: "serializable", retries: 20 }` the unguarded code sold 500 on PostgreSQL
(21,623 requests).

- **Why SQLite holds.** `db.transaction` keeps the program's other requests out, and SQLite
  lets one process write at a time.
- **Why PostgreSQL does not.** Its default isolation is read committed. Two transactions
  both read `sold = 499`, and both write.
- **Why MariaDB 12.3 holds.** Since 11.6 it refuses an update of a row that changed after
  the transaction's first read (`innodb_snapshot_isolation`, on by default), so the second
  buyer's transaction fails and rolls back. With that setting off the second write goes
  through. MariaDB before 11.6 and MySQL have no such refusal; they were not run here, and
  the run with the setting off stands for them.

The guide already names the three ways to write it (Isolation and retries). Nothing tells
the developer that the first way they will write is wrong on PostgreSQL: `quillo check`
says `ok` (Q-1831), and the guide does not say that the same code is right on SQLite
(Q-1832).

What worked well:

- **SQLite needed nothing.** The code as the video first writes it is correct, in one
  process and in two.
- **One option fixes the unguarded code.** `{ isolation: "serializable", retries: 20 }`
  on the same function sold exactly 500.
- **No request failed without a word.** In every run each request was answered 201 or
  409; no 500 was logged.

## Seen again

None.

## New issues

### Q-1830. A read, check and write in `db.transaction` sells one ticket twice on PostgreSQL, and once on SQLite

| Kind | Detected by | Attempts |
|---|---|---|
| silent | scale test (`wrk`, 400 connections), then two requests at once | 1 |

The handler below is correct on SQLite. On PostgreSQL it sold 506 tickets of 500 under
load, twice in two runs, and 2 of 1 with two buyers at once. Each buyer got `201`; nothing
was logged. Expected: the same program gives the same answer on each database, or Quillo
says where it does not.

```quillo
route POST /buy ? { buyer: int } {
    let r = db.transaction(() => {
        let e = db.one("select total, sold from events where id = 1")
        if e.sold >= e.total { return err("sold out") }
        db.exec("insert into orders (event_id, buyer) values (1, ?)", buyer)?
        db.exec("update events set sold = sold + 1 where id = 1")?
        return "ok"
    })
    if is_err(r) { reply 409 { error: "sold out" } }
    reply 201 { ok: true }
}
```

Repro: [Q-1830-a-read-check-write-transaction-oversells-on-postgresql/](../repros/Q-1830-a-read-check-write-transaction-oversells-on-postgresql)
(`main.qwe` and `steps.sh`). It starts its own PostgreSQL and MariaDB, and needs
`QUILLO_TEST_PG_BIN`. A 200 ms sleep between the read and the write makes the race happen
every time; the load runs above had no sleep.

**How much is exposed (read from code, not measured).** The apps in `app/` call
`db.transaction` 72 times in 31 files; 25 give `isolation`, none uses `for update`, and
all run on SQLite, where they are correct. Several of the other 47 read and then write
(`select coalesce(max(position), -1) + 1` then an insert, in `app/pm` and `app/cms`). They
would be exposed if moved to PostgreSQL. None was run there.

**What each way costs on PostgreSQL (measured).** Requests a second from `wrk` over 3 s,
three rounds, every request a purchase of the same event (the worst case: one hot row).
These are wall-clock figures and the one-connection rounds vary by 10%.

| Way | 1 connection | 64 connections |
|---|---|---|
| Read, check, write (oversells) | 3,780 / 4,188 / 3,790 | 7,539 / 7,501 / 7,569 |
| `isolation: "serializable"`, `retries: 20` | 3,753 / 4,214 / 4,186 | 3,750 / 3,893 / 3,827 |
| `select ... for update` | 3,970 / 4,060 / 4,046 | 5,053 / 5,065 / 5,037 |
| `update ... where sold < total` | 4,607 / 4,771 / 4,811 | 6,507 / 6,399 / 6,376 |

Serializable costs nothing measurable alone and about half the requests (49%) when 64
buyers want the same row. The guarded update is the fastest correct way. In a fourth
serializable run at 64 connections the log showed 12,254 answers of 201 and 44 of 503 (a
conflict after 20 tries); `wrk` counted no failed answer, so those 44 may all be requests
in flight when the load stopped. Whether serializable refuses buyers while tickets remain
is not settled by this run.

| Impact | |
|---|---|
| **Functionality** | On PostgreSQL, and on MariaDB before 11.6 or MySQL (not run), a limit checked in a transaction is passed under concurrent requests: 506 sold of 500. On SQLite and MariaDB 12.3 it holds |
| **User** | The developer tests on SQLite, or with one request at a time, and sees no fault; the video's own test sold exactly 500 when the requests were spread over 10 s. Visitors each get a ticket that does not exist |
| **Requests** | No change on the wire: every request is answered 201 or 409. The fixes cost between nothing and half the requests a second on one hot row (table above) |
| **Security** | A visitor who sends requests at once passes any limit kept this way: tickets, a balance, a quota, one coupon use. No access is gained beyond the limit |

**Recommendation:** keep each database's default isolation, and tell the developer:
build the `quillo check` warning (Q-1831) and the guide's note (Q-1832). The other choice
is to make `db.transaction` without options run serializable with retries on PostgreSQL
and MySQL. That would make the program above correct everywhere with no change, which is
what "the database layer hides driver quirks" asks for. Its price is half the requests on
a hot row, and that the function may then run more than once in every transaction, so an
`http.post` inside one that is harmless today would be sent twice.

**Question:** should PostgreSQL and MySQL keep their own default isolation, with a warning
from `quillo check` (recommended), or should `db.transaction` without options run
serializable with retries on them?

**Answered (the user, 2026-12-10):** keep each database's default isolation, with the warning and the guide's note. `db.transaction` is not made serializable.

### Q-1831. `quillo check` says nothing of a transaction that reads a row, checks it and writes it

| Kind | Detected by | Attempts |
|---|---|---|
| silent | `quillo check` | 1 |

`quillo check` answers `ok (1 route, 0 functions, 0 components)` for the handler of
Q-1830 (measured). It already reads the SQL inside `db.transaction`: it warns of an
`http.*` call there, counts placeholders, and warns of SQL built from text.

Repro: [Q-1831-check-says-nothing-of-a-read-then-write-transaction.qwe](../repros/Q-1831-check-says-nothing-of-a-read-then-write-transaction.qwe).

| Impact | |
|---|---|
| **Functionality** | No change: the program runs as before |
| **User** | The developer gets no word before production. With a warning they would be told at the line, with the three ways to write it |
| **Requests** | No change |
| **Security** | No change by itself; it is the only place the race of Q-1830 could be seen before an attacker finds it |

**Suggestion:** warn when, inside a `db.transaction` that gives no `isolation`, a `select`
without `for update` reads a table that a later `update` or `delete` in the same function
writes. The warning names the three ways: the guarded update, `for update`, or
`isolation`. It is a warning read from the SQL's text, not a proof, like the injection
warning: it will miss SQL built at run time and a write made in a helper, and it will
fire in programs that only ever run on SQLite, where the code is correct. How often it
would fire on the 47 transactions in `app/` was not counted.

**Question:** should the warning show in every program, or only when asked for (a flag,
as `--strict-null` is), so that SQLite-only programs stay quiet?

**Answered (the user, 2026-12-10):** wherever the program can reach PostgreSQL or MySQL: every program except one whose every `db.open` is written out as a SQLite file. Not behind a flag. **Fixed** on branch `feedback115` (e4eb167): on `app/` it fires on 4 of 72 transactions (pm, bank, cms, shifts). The repro now has no `db.open`, as with `db.open(":memory:")` the fixed check is quiet by this decision.

### Q-1832. The guide does not say that the same transaction is safe on SQLite and unsafe on PostgreSQL

| Kind | Detected by | Attempts |
|---|---|---|
| docs | reading the guide | 1 |

The guide's "Isolation and retries" gives each database's default, and says "Under read
committed ... lock what is read before writing it". It does not say that a transaction
with no options, written and tested on SQLite, starts overselling when the URL is changed
to PostgreSQL. It also does not say that MariaDB 11.6 and later refuse the second write
where earlier ones and MySQL let it through (measured on 12.3 with the setting on and off).
No repro: nothing to run.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A developer moving from SQLite to PostgreSQL reads nothing that tells them to look at their transactions again |
| **Requests** | No change |
| **Security** | No change |

**Suggestion:** add the first table of this report to the guide's "Isolation and
retries", with one sentence before it: "A transaction that reads a value, checks it and
writes it is safe on SQLite as written; on PostgreSQL and MySQL give it `isolation`, lock
the read, or put the check in the `update`." The same in `book/` and the website's
database guide.

**Fixed** on branch `feedback115` (e4eb167): the guide's "Isolation and retries" and book chapter 62; the website's database guide has the note, not committed until the release that carries the warning.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| `fn buy(...) -> str with db` with a `sleep` in it | forgot the time effect | `` `sleep` needs the time effect, but `buy` is declared `with db` ``, clear at once | 1 check |
| `orders (id integer primary key, ...)` with no id given, on PostgreSQL | SQLite fills such a column, PostgreSQL does not | changed the table before the first PostgreSQL run | 0 runs |
| Assumed MariaDB would oversell as PostgreSQL does | repeatable read does not stop a lost update in InnoDB's older behaviour | it sold 1 of 1; MariaDB 11.6 changed the default | 1 run |

## Limitations

The video has two more traps. Neither is a fault of a language, and neither was run in
Quillo:

- **A count kept in the program's memory.** The video keeps the remaining tickets in
  memory to save a database call, then starts a second server: each thinks 250 are left
  when the database says none. A top-level `let` in Quillo is per process in the same way
  (read from the guide). The database must stay the judge, as it does in the video.
- **Answering before the order is saved.** The video answers `202` and saves in the
  background; killing the process lost the order in nine tests of nine. A Quillo handler
  that answered before its write was durable would lose it the same way. The guide
  describes `later` calls that are kept in the database with the transaction; that was
  read, not measured.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| SQLite, 88,356 requests in 4 s for 500 tickets, unguarded code | 500 sold, 500 orders |
| SQLite, two Quillo processes on one file, 200 connections each | 500 sold (253 + 247), no 5xx in either log |
| PostgreSQL, the guarded update, 400 connections | 500 sold |
| PostgreSQL, unguarded code with `isolation: "serializable"`, `retries: 20`, 400 connections | 500 sold, 500 answers of 201 |
| PostgreSQL and MariaDB, `select ... for update`, two buyers at once | 1 sold of 1 |
| Every run | `sold` equalled the number of orders: no half-written purchase |
