# Feedback from what FEEDBACK43's release left: a migration, a name and a union

| | |
|---|---|
| App | None: three small flaws found while 0.9.7 was tested, written up and fixed at the user's request, 2026-12-20: "write the report and fix the three flaws" |
| Quillo | 0.9.7 (a8c75b05); each of the five is in it |
| Model | Claude Opus 5.5 |
| Tested with | PostgreSQL 17, MariaDB 12.3 and SQLite on macOS (ARM); `quillo check` of 12,166 programs with the build before and the one after |
| Q-range | Q-2215 to Q-2234 is this report's block. It uses Q-2215 to Q-2219 |

Four are fixed on the branch `feedback135`: the three asked for, and Q-2218, met in the same lines as
Q-2217. Q-2219 needs a decision, at the end.

The first was noted as a wrong line number. It was more than that: the error hid that a migration with
`set search_path` in it, as every file `pg_dump` writes has, could not be applied at all.

## New issues

### Q-2215. A PostgreSQL migration that sets `search_path` always fails, and the error names a statement that worked

| Kind | Detected by | Attempts |
|---|---|---|
| loud, and misleading; silent in one case | the tests written for 0.9.7's coverage, then three real databases | 1 |

```sql
-- migrations/002_shop.sql
create schema shop;
set search_path to shop;
create table b (id int);
```

0.9.7 says, at each start:

```text
db.migrate: migrations/002_shop.sql:1: relation "_quillo_migrations" does not exist (in `create schema shop`; the file was rolled back) [42P01]
```

Nothing is wrong with line 1, and the file is right. Quillo ran it, then wrote it down as applied with
`insert into _quillo_migrations`, under the settings the file had left, so PostgreSQL looked in `shop`.
The place it gave was in Quillo's statement, and Quillo read it as one in the file.

| What the file does | 0.9.7 | Now |
|---|---|---|
| `set search_path to shop`; `set_config('search_path', '', false)`, as `pg_dump` writes | fails at each start, line 1 named | applied |
| `use other;` on MariaDB | fails, after its tables are made | applied |
| The same, where that schema has a `_quillo_migrations` of another program | recorded in the other program's table; the next start runs the file again, and stops (`duplicate key value`) | recorded in its own, and run once |
| `drop table _quillo_migrations`, or a `set role` that may not write it | fails, line 1 named for the first | fails: `its statements ran, but recording it in _quillo_migrations failed: ...` |

Each row was run on both builds. SQLite never named a line, but its message did not say that the
file itself had worked; it does now.

**The fix.** Quillo asks where its table is before any file runs, and names it with its schema (or its
database, on MySQL) from then on. Where Quillo's tables are held by a role of their own, the place was
always that role's, and nothing changes.

| Impact | |
|---|---|
| **Functionality** | Files that set their own place are applied. The others are applied as before |
| **User** | A `pg_dump` file can be a migration. An error says what failed |
| **Requests** | No change. One more short query each time `db.migrate` runs |
| **Security** | One program's migrations are no longer recorded in another's table |

Repro: [Q-2215](../repros/Q-2215-a-migration-not-recorded-names-its-first-line) (SQLite's form);
tests: [feedback135.rs](../../tests/feedback135.rs), on the three databases.

### Q-2216. A component's table call is named by Quillo's own names, and a page that always fails is only warned of

| Kind | Detected by | Attempts |
|---|---|---|
| loud, and misleading | a test written for 0.9.7's coverage | 1 |

```quillo
component Shows() {
    state n = notes.count()
    <p>{n}</p>
}
route GET / with time = <main><Shows/></main>
```

`quillo check` said ``warning: `notes.count` needs the db effect (it calls `notes.$count`)``, and the
server's log `` `db.table_read` needs the db effect ... in __notes_count_93e73eef53c54f2c``. The parser
makes a `server fn` of such a call, and these are its names. The page was a 500 at each request, while
the same call in a view was already an error.

**The fix.** The check and the log say `notes.count`. The check says it as an error where the component
is always shown, and as a warning where it is shown on a condition.

| Impact | |
|---|---|
| **Functionality** | `quillo run` refuses to start a program whose page would be a 500 each time |
| **User** | The developer reads the call they wrote. A visitor sees no change: `internal error` |
| **Requests** | No change |
| **Security** | No change. The names were in the developer's log only |

Repro: [Q-2216](../repros/Q-2216-a-components-table-call-by-an-internal-name.qwe).

### Q-2217. A field no record of a union has is null, and nothing says so

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading `checked_sets.rs` while testing 0.9.7 | 1 |

```quillo
type Cat = { kind: "cat", name: str, lives: int }
type Dog = { kind: "dog", name: str, tricks: int }
type Pet = Cat | Dog
fn label(p: Pet) { return p.nmae }
```

On a `Cat` alone this was an error, with `name` offered. On a `Pet` it was null, so the page showed
nothing. 0.9.6 began to say when only *some* of the records have a field (Q-1043); this is the case where
none has.

**The fix.** It is an error: `` `p` (a Pet) has no field `nmae` in any of its records (did you mean
`name`?)``. The check keeps the fields of a union's records with the value, so it is said of a parameter,
an item of a `list<Pet>`, a loop's variable, a field and a function's result. A value that may be anything
else too (`Pet | map`, `any`), or a map made from one (`set(p, "nmae", 1)`), is let be.

| Impact | |
|---|---|
| **Functionality** | A program that reads such a field no longer starts, until the name is corrected |
| **User** | The developer is told at the check; the visitor no longer gets an empty place |
| **Requests** | No change |
| **Security** | No change |

Of the 12,166 programs checked (Quillo's tests, examples and repros, the website, the starter and the
component kit), none is said anything new of. Few of them have such a union, so this says that the
change is quiet, not that no program will meet it.

**Left as it is:** `let { nmae } = p` and `p["nmae"]` on a union say nothing.

Repro: [Q-2217](../repros/Q-2217-a-field-no-record-of-a-union-has.qwe).

### Q-2218. `Cat | map` is refused a field a Cat does not have

| Kind | Detected by | Attempts |
|---|---|---|
| loud, and wrong | a test of Q-2217 | 1 |

`fn size_of(p: Cat | map) { return p.size }` was an error, though the type says the value may be any map.
Now its fields are not held to the record's.

| Impact | |
|---|---|
| **Functionality** | A right program that was refused is accepted |
| **User** | No false error |
| **Requests** | No change |
| **Security** | No change |

Repro: [Q-2218](../repros/Q-2218-a-record-or-any-map-is-held-to-the-record.qwe).

## For the user to decide

### Q-2219. What one migration sets stays for the next, but only in the same start

| Kind | Detected by | Attempts |
|---|---|---|
| silent | a probe while fixing Q-2215 | 1 |

`001_shop.sql` ends with `set search_path to shop, public`, and `002_tags.sql` is
`create table tags (id int)`. Measured on PostgreSQL 17, the same on 0.9.7 and on the fixed build:

| The two files are applied | `tags` is made in |
|---|---|
| in one start, as a new database does | `shop` |
| in two starts, as a developer's does when the second file is written later | `public` |

So a new production database differs from the one the program was written on, and nothing says so. The
guide now asks for the schema to be named in the files that follow. Quillo could instead give each file
the session a new start would.

| Impact of resetting between files | |
|---|---|
| **Functionality** | Both ways give the same database. A file that counts on the one before it (a `set role` in `001` for all the rest) fails, or makes its tables elsewhere, on a new database |
| **User** | A developer finds the missing `set` on their own machine, not at a deploy |
| **Requests** | No change |
| **Security** | A `set role` in one file no longer lowers, or raises, the rights of the next |

**Recommendation:** reset between files. The order in which a developer happened to start the program
should not decide where a table goes, and a file that needs a setting can say it. The trade-off is that
a program that relies on it today must add the line to each file that needs it; databases already made
are not touched.

**Question:** should each migration file start with a fresh session, so that nothing set in one file
reaches the next?

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| "The error names line 1", as the whole flaw | It was noted from a test that dropped the table | Trying the files a person would write showed that they never apply | 1 round |
| The union's fields read from the declared type of a parameter | The checks of 0.9.6 beside it do that | It would have missed `for p in pets`, the usual case, so the fields go with the value instead | 1 design |
| Tests sharing one folder | Habit | They run side by side and read each other's program | 1 run |
