# Feedback from studying a built-in ORM that a component can call

| | |
|---|---|
| App | None: a study done at the user's request, 2026-12-09: "Study about the Quillo Built-in ORM that can be called from component". Small programs were written for it (`.git/wip/feedback114/p1` to `p8`), and the apps in `app/` were counted |
| Quillo | `quillo 0.8.27 (7560229, 2026-12-08)`, the release build in `target/release`, on branch `feedback113` |
| Model | Claude (Fable 5.2, `claude-fable-5-2`) |
| Tested with | `quillo check`, `quillo run`, curl against `POST /_quillo/rpc/<name>` and the page's HTML; timings in scripts on SQLite in memory and on a temporary PostgreSQL 17 on this machine (TCP loopback), the shapes alternated, the least of 5 or 7 rounds; `node feedback/run.mjs` for the five repros. Counted: the 178 `.qwe` files of `app/` (23,354 lines), the website and the starter. Read: the guide (Records, Database, Several databases, Live data, Server functions, What the browser can reach, Possible or not), [FEEDBACK43](FEEDBACK43.md), [FEEDBACK62](FEEDBACK62.md), [FEEDBACK74](FEEDBACK74.md), and the 632 entries of the plugin catalog |
| Q-range | Q-1810 to Q-1829 is this report's block, after FEEDBACK113's Q-1790 to Q-1809. It uses Q-1810 to Q-1819 (Q-1817 was found while fixing Q-1816; Q-1818 and Q-1819 while testing Q-1810's fix) |

This is a report only. No source was changed and nothing is built. Five repros are saved in
`feedback/repros/` and all five are open on 7560229. `feedback/INDEX.md` is not changed, as
for the earlier studies; `run.mjs --update` was not run.

**Fixed since (2026-12-09, on `main`, not released):** Q-1816 and Q-1817 in 767615b, Q-1814
in bc9f6ab. **On branch `feedback114-q1810` (c880551):** Q-1810. **On branch
`feedback114-q1818`:** Q-1818 and Q-1819, found while testing Q-1810. The six repros read
`fixed` on that build. Each section below says what was built.

**How the request is read.**

- **An ORM** is three things together: the program declares its tables, a row comes back as
  a typed record, and common queries are written as calls, not as SQL text.
- **Called from a component** means a component reads and writes rows without the developer
  writing a `server fn` for each query.

Quillo has neither today. The guide says so: "use an ORM or a query builder? No: SQL with
parameters, rows as maps, records to check their shape" (USERGUIDE.md, Possible or not). A
component that uses `db` is refused when the program loads: `` `db.query` is not available
in the browser, where <Notes> also runs; use a `server fn` `` (measured, `p1`).

No plugin fills the gap. The catalog has SQL parsing, SQL formatting, a Supabase client and
PoloDB, and no ORM. A plugin could not be one: a `.qwer` function is refused in a component
too, and it cannot see the program's types.

What worked well:

- **Live data already follows SQL that is built at run time.** A loader that built its
  `select` from a table's name still gave the page the topic `db:notes`, and an insert woke
  it.
- **Names are safe.** `sql_name("users; drop table notes")` stopped the call, and the
  visitor saw `internal error`.
- **Arguments are already narrowed.** A `server fn`'s record parameter drops the fields the
  record does not have. Only returns are not (Q-1810).
- **`quillo check` counts placeholders.** It said `this SQL has 3 ?, and db.query is given 1
  value` before the program ran.

## The answer

**Yes to a model layer built into Quillo. Yes to calling it from a component, in one form
only: each call in a component is turned into a server-side door when the program loads,
with its SQL fixed. The browser must never send the query. And a table can be called from
a component only when it declares who may read and write its rows.**

A model layer written in Quillo itself, with one door for the browser, takes about 10
lines today and works, live updates included (`p5`). That same door gave any visitor the
`users` table with its password hashes, the whole schema, and a write into `users`
(Q-1811). That is what "an ORM a component can call" becomes when the browser chooses the
table and the filter.

There are three ways to build it:

| | A. The browser sends the query | B. Each call becomes a door | C. Server only |
|---|---|---|---|
| **What a component writes** | `notes.where({ done: false })`, any table, any filter | The same call | A `server fn`, as today |
| **What travels** | Table, columns, filter and values | The door's name and the values | The function's name and its arguments |
| **Who decides the SQL** | The visitor, within the rules | The source, at load | The source |
| **What holds it** | A rule for every table and every column. One rule missing is a leak | A rule for each table a component calls. No rule: `quillo check` refuses the call | Each `server fn`'s own checks |
| **Known from** | Firebase, Supabase, PostgREST | Server actions in Next.js | Rails, Django, Prisma |

The comparison with other systems is from reading, not measured here.

**My recommendation: C first, then B. Not A.**

Why C first: the apps do not have many doors that an ORM could replace. Of the 264
`server fn`s in `app/`, 224 use the database directly, and only 17 (6%) are one database
call and nothing else. The other 207 check who is asking, check the values, run several
statements or publish. A component-callable ORM would remove those 17. A server-side model
layer helps all 880 `db.*` calls in the apps: typed rows, columns checked before the
program runs, a narrowed answer, one form for a list of ids, and relations without a query
per row.

### A sketch of it

The names here are a start, not a decision.

```quillo
type Note = { id: int, owner: int, text: str, done: bool = false }

table notes: Note {
    read:  { owner: session().user }      // the rows a visitor may read
    write: { owner: session().user }      // the rows a visitor may change; also filled in on insert
}

// On the server: calls, checked against Note by quillo check.
fn open_notes() -> list<Note> with db = notes.where({ done: false })

// In a component: the same calls. Each one is a door made at load.
component Notes() {
    state mine = live(notes.where({ done: false }))
    state draft = ""
    <div>
        <ul>{for n in mine => <li key={n.id}>{n.text}</li>}</ul>
        <form onsubmit={() => { notes.insert({ text: draft }); draft = "" }}>
            <input value={draft}/><button>Add</button>
        </form>
    </div>
}
```

- **A small set of calls:** `find(id)`, `where(filter)`, `count(filter)`, `insert(row)`,
  `update(id, fields)`, `delete(id)`, and `with` to bring related rows. Anything else stays
  SQL: `db.query` is not replaced.
- **The SQL is made once, when the program loads,** one text per call site, for the
  database that is open. SQL built on every call in Quillo cost 1.56 µs a call against
  0.655 µs written out, 2.4 times (measured, `p8`, SQLite point read, 200,000 calls). So
  this cannot be a library written in Quillo: the request path must stay `db.query`'s.
- **The rule is part of the statement.** `read: { owner: session().user }` is added to the
  `where` of every statement a component's call makes, so a row the rule excludes never
  leaves the database. The values are read on the server at each request.
- **A component's call is a door like any `server fn`:** the same address
  (`POST /_quillo/rpc/...`), the same check of where the request comes from, the same
  typed arguments. Anyone can still send it any values. They cannot change its table, its
  columns or its filter's shape.
- **The driver hides the differences.** A list in a filter (`{ id: ids }`) is `= any(?)` on
  PostgreSQL and whatever SQLite and MySQL need (Q-1814). `insert` gives the new row on all
  three, where `last_id` is null on PostgreSQL today.
- **Live data knows its tables exactly,** where today it reads them out of the SQL text.

The four impacts of the whole proposal:

| Impact | A model layer, and component calls as doors |
|---|---|
| **Functionality** | A table is declared once. Rows come back as records. A misspelt column, a missing table and a field the record lacks are errors in `quillo check`. A component can read and write a declared table with no `server fn`. No change for a program that declares no table |
| **User** | Developers write a call where they wrote SQL and a wrapper, and find mistakes before running. Visitors see no change, except that a typed answer no longer carries columns the page did not ask for |
| **Requests** | The same request as a `server fn` today: one POST a call. The SQL is the same text on every call, so it stays prepared. `with` makes two queries where a loop made one a row: 0.44 ms against 7.74 ms a page on PostgreSQL (Q-1815) |
| **Security** | The new risk is a door the developer did not write. It is held by three things: the SQL is fixed in the source, a table with no rule cannot be called from a component, and the rule is in the statement. What stays the program's: checks a rule cannot say, such as "a thread that is not locked" |

What today's way gives that the proposal would lose:

- **One way in.** Today every door is a `server fn` that a person wrote and can read. With
  B there are doors nobody wrote. `quillo confirm`, the policy and the OpenAPI description
  would have to list them.
- **Plain SQL.** A call hides the statement. `quillo check --sql` or a log line would have
  to show it.
- **No new word.** `table` at the top level is a new word in every editor's grammar.

## Questions for the user

**Decided 2026-12-09: the user said yes to all five recommendations.** Server side first;
doors made at load only; no rule, no call from a component; declarations checked, never
changing the database; a return type narrows at the door first, with a warning for one
release, then everywhere. The questions are kept below as they were asked.

### 1. Should the server-side model layer come first, and component calls second?

**Yes. 17 of the apps' 264 `server fn`s are thin enough for a component call to replace.
All 880 `db.*` calls gain from typed rows and checked columns.**

| Impact | Server side first |
|---|---|
| **Functionality** | `table`, typed rows and the calls work in routes and `server fn`s first. Components keep calling `server fn`s until the second step |
| **User** | Developers get checked columns and narrowed answers at once. The "no `server fn`" part comes later |
| **Requests** | No change in the first step |
| **Security** | The first step adds no door. The risky part is built on a layer that has already been used |

What is lost: the part asked for by name arrives second.

**My recommendation:** C, then B.

**The question:** shall I plan the server-side layer first, or do you want the component
calls in the first step?

### 2. Should a component's call be a door made at load, and never a query the browser sends?

**Yes. The browser-sent form read `users` and wrote to it through a door meant for `notes`
(Q-1811).**

| Impact | Doors made at load (B) |
|---|---|
| **Functionality** | A component can make only the calls written in the source. It cannot build a filter from text at run time; the values of a filter can change, its columns cannot |
| **User** | Developers write the same call either way. A search page with optional filters needs a `server fn`, or one call per shape |
| **Requests** | A door's name and its values travel. No table or column names are in the request or the bundle |
| **Security** | A visitor cannot choose a table, a column or an operator. With A, a filter on any readable column is a way to guess its value: filtering `users` by `password_hash` gave the row back (measured) |

What is lost: the freedom of Supabase's client, where any query can be written in the page.

**My recommendation:** B only.

**The question:** is B the form you meant, or do you want queries composed in the browser?

### 3. Should a table with no rule be refused in a component?

**Yes. It is the same choice as middleware that fails closed (FEEDBACK44).**

| Impact | No rule, no call from a component |
|---|---|
| **Functionality** | `notes.where(...)` in a component is an error in `quillo check` until `notes` has a `read` rule. On the server the call needs no rule |
| **User** | Developers write one line more per table, once. `read: all` says a table is public on purpose |
| **Requests** | No change |
| **Security** | A table cannot become readable by forgetting something. The rule reads `session().user`, as decided on 2026-11-07, and adds no user table or sign-in of Quillo's own |

What is lost: the shortest first example is two lines longer.

**My recommendation:** refuse, and say what to write.

**The question:** refuse the call, or allow it with a warning?

### 4. Should a declared table change the database, or only be checked against it?

**Only checked. Migrations stay SQL files, as FEEDBACK62 left them.**

| Impact | Checked at start, never changed |
|---|---|
| **Functionality** | After `db.migrate()`, Quillo compares each declared table with the database's own catalog and stops the start with what differs (`notes.done is declared bool; the database has no such column`). A command can write the missing migration as a draft |
| **User** | Developers still write or accept each migration. Nothing alters a production table by itself |
| **Requests** | One catalog read a table at start. None while serving |
| **Security** | No change. A program gets no new way to run schema statements |

What is lost: the "declare it and it exists" first minute that Django and Rails give. A
flag for development could give it back for SQLite in memory.

**My recommendation:** check only, with a command that drafts the file.

**The question:** check only, or shall a declaration create and alter tables?

### 5. Q-1810: should a return type narrow what is sent, as a parameter's type does?

**Yes. `-> Public` on a `server fn` sent `email` and `password_hash` to the page.**

| Impact | A named record as a return type keeps only its fields |
|---|---|
| **Functionality** | A function declared `-> Public` gives a value with `Public`'s fields. A program that reads an extra field from such an answer gets an error in `quillo check`, where it reads the value today |
| **User** | Developers can write `select *` behind a typed door safely. Some programs must add a field to a type |
| **Requests** | Smaller answers. The cost of narrowing must be measured before it ships, old against new, since it is on the request path |
| **Security** | A column added to a table later does not reach the browser until the type names it |

What is lost: today's behaviour, which some programs may rely on. One release with a
warning, as for `quillo confirm`, would find them.

**My recommendation:** narrow at the door first (a `server fn`'s answer and a component's
props), warn for one release, then narrow everywhere.

**The question:** narrow at the door only, everywhere, or leave it and keep the guide's
"select the columns the page shows"?

## The `table` layer as built: questions for the user

Built 2026-12-09 on branch `feedback114-table` (e4f8bca, 7b229f2), merged to `main`
2026-12-10 on the user's word, not released. What is
there: `table notes: Note`; `find`, `where`, `count`, `insert`, `update`, `delete` on
SQLite, PostgreSQL and MariaDB; `quillo check`'s rules; the check against the database's
catalog at start. Measured: a call costs 11 to 13% more instructions than the statement
written out (SQLite), and nothing that existed is slower. Three things need a decision.

### 6. Are the names and the choices I made the ones you want?

**They follow the sketch, which said its names were "a start, not a decision".**

What I chose, each measured or tested as said in the commits:

- `table notes: Note` on one line; the table's name in the database is the name written.
- `find(id)`, `update(id, fields)` and `delete(id)` go by the column `id`.
- `where(filter, { order: "-id", limit: 20, offset: 40 })`: `"-id"` is newest first.
- In a filter a list is `in (...)`, null is `is null`, parts are joined by `and`.
- `insert` and `update` give the row back; `delete` gives true or false.
- A filter's columns may come from a variable on the server (each is still held to the
  record's fields), so the SQL is made at the first call of each shape and kept, not at
  load.
- A table's call in a component is an error until the doors are built.

| Impact | Keeping them as built |
|---|---|
| **Functionality** | The six calls and their options as above. No `or`, no `>` or `like` in a filter: those stay `db.query` |
| **User** | Developers learn six calls. A rename later is a breaking change once released |
| **Requests** | No change |
| **Security** | A filter built from a request may name any field of the record, never another column. A program that must not let a visitor search by a field should not pass the request's map |

**My recommendation:** keep them. Change a name now if one reads wrong to you, before a
release carries it.

**The question:** keep the names and choices as built, or change which? Answered by the
user, 2026-12-10: keep them as built.

### 7. How should related rows be asked for (`with`, Q-1815)?

**It needs a way to say how two tables are related, which the sketch did not have.**

Two forms that fit what is built:

| | A. In the call | B. In the declaration |
|---|---|---|
| **Written** | `authors.where({}, { with: { books: books.of("author_id") } })` | `table books: Book { author: authors }`, then `authors.where({}, { with: "books" })` |
| **Where the relation lives** | At each call | Once, beside the table |
| **New surface** | One option and one call | A block on `table` (which the rules for components also need) |

Either way it is two statements: the authors, then their books by a list of ids (Q-1814),
put under each author as a list. Measured in the study: 0.44 ms against 7.74 ms a page on
PostgreSQL for 200 authors.

| Impact | B, the relation in the declaration |
|---|---|
| **Functionality** | A relation is declared once and `quillo check` knows it. The block on `table` is the same one that will hold `read:` and `write:` |
| **User** | Developers write the relation once. The record type gains a field for the related rows, or the answer is a wider record: this needs settling with the form |
| **Requests** | Two statements where a loop made one a row |
| **Security** | No change on the server. For components, a related table's own `read` rule must hold for the rows brought with it |

**My recommendation:** B, built together with the block for `read:` and `write:`, so the
declaration's block is designed once.

**The question:** A, B, or leave `with` until the component doors are designed? Answered
by the user, 2026-12-10: B, built together with the block for `read:` and `write:`.

### 8. Should a command draft the missing migration?

**Decision 4 said a command could. It needs a place and a name.**

At start a missing table or column now stops the program and says what the database has.
The command would write the `create table` or `alter table ... add column` for it into the
folder `db.migrate()` reads, as a file to review, never run by itself.

| Impact | A drafting command |
|---|---|
| **Functionality** | `quillo` writes a migration file from the declared records. Column types are chosen per database from the field's type (`int`, `str`, `bool`, `dec`, `float`); anything else is left as a comment to fill in |
| **User** | Developers review a file where they wrote one. A wrong guess of a column type is theirs to catch |
| **Requests** | No change |
| **Security** | No change: nothing runs schema statements that the developer did not accept |

**My recommendation:** build it after question 7, as a subcommand of the existing
migration tooling, so there is one place for migrations.

**The question:** build it now, after `with`, or not at all? Answered by the user,
2026-12-10: after `with`, as a subcommand of the existing migration tooling.

## Built on 2026-12-10: questions for the user

Questions 6 to 8 were answered ("yes to all 3 recommendations"). Building them needed five
more choices. Each is built and tested as described, on branch `feedback114-table`, not
merged. What is said below was run or measured unless a line says otherwise.

### 9. Are the block's words for a relation the ones you want?

**Built: `table books: Book { author: authors, editor: authors by edited_by }`.**

The relation's column is its name and `_id` (`author_id`) unless `by` names another.
`books.where({}, { with: "author" })` gives each book its author; `authors.where({}, {
with: "books" })` gives each author their books; where two relations lead to one table,
`with: "books.author"` says which. It is one more statement for each relation: 200 authors
with their 1,000 books cost 6.9 million instructions a page, against 21.9 million for a
query in a loop (SQLite).

| Impact | As built |
|---|---|
| **Functionality** | `with` is on `where` only, one level deep. `find` has none, and no related rows of related rows |
| **User** | Three things to learn: `by`, the `_id` default, and the dotted name for the rare table with two relations to one table |
| **Requests** | Calls without `with` cost the same as before (within 0.4% both ways) |
| **Security** | No change: a relation's column is a field of the record, checked by `quillo check` and again before any statement runs |

**My recommendation:** keep them. `_id` is what most schemas already use, and `by` covers
the rest.

**The question:** keep `by`, the `_id` default and `"books.author"`, or change one?

### 10. Should a null in a rule mean "no row"?

**Built: `read: { owner: session().user }` gives a visitor who is not signed in nothing.**

A rule is a map made on the server at each call. Where a value in it is null, the call
reads no row and runs no statement, and an `insert` is refused. It is never `owner is
null`. Run over HTTP as two signed-in visitors and one not signed in, on the three
databases.

| Impact | Null is no row (built) | Null is `is null` |
|---|---|---|
| **Functionality** | A visitor not signed in sees an empty list | They see every row whose owner is null |
| **User** | Rows with no owner are reached only by a `server fn` | Rows with no owner are public by accident |
| **Requests** | One statement fewer for such a visitor | No change |
| **Security** | Fails closed, as middleware does on null (FEEDBACK51) | A forgotten sign-in check leaks the unowned rows |

**My recommendation:** keep it. It is the same rule as "null in middleware is no match".
The cost: an `insert` by a visitor not signed in is an error to handle, not an empty answer.

**The question:** null in a rule is no row, and an `insert` under it is refused: yes or no?

### 11. May a component call only a table declared above it in its own file?

**Built: the door is made by the parser, so it needs the declaration before the call.**

`table notes: Note { ... }` and then `component Notes() { ... notes.where(...) ... }` in the
same file works. A table declared in another file, or below the component, is refused by
`quillo check` with a message that says to declare it above. A component's own value with
the table's name (`state notes = live(notes.where({}))`) is that value from its
declaration on (70f179c).

| Impact | Same file, above (built) | Any file, any order |
|---|---|---|
| **Functionality** | Models in `models.qwe` cannot be called from a component in `ui/notes.qwe` | They can |
| **User** | Tables used by components live in the component's file, or behind a `server fn` | The layout most projects want |
| **Requests** | No change | No change |
| **Security** | The door's statement is fixed where the developer can read it, in one file | The same, if the door is made after all files are read |

**My recommendation:** lift it before release. The door would be made after the imports
are resolved, which is a change in the checker and loader, about one slice.

**The question:** lift the same-file rule before the release, or ship with it and say so?

**Answered 2026-12-10: lift it before the release.** Built on branch `feedback114-q11`: a
component calls a table declared below it (the file is read a second time with its tables
known) or taken from another file (the linker tells each file's parser the tables with a
rule that it takes, by the names it writes them). Tests in `tests/feedback114_q11.rs`.

### 12. Is `quillo migrate draft`, writing a `.sql.draft` file, the command you meant?

**Built: there was no `quillo migrate` command, so "a subcommand of the existing
migration tooling" had no place to go. I made one.**

`quillo migrate draft main.qwe` runs the program's top level as `quillo run` does, asks
its database, and writes `migrations/003_notes_tags.sql.draft`, numbered after the last
migration. `db.migrate()` reads `.sql` files only, so nothing runs the draft until
`.draft` is taken off its name. Run the whole way on SQLite, PostgreSQL and MariaDB.

| Impact | `.sql.draft` (built) | A plain `.sql` file |
|---|---|---|
| **Functionality** | Taking the draft is a rename. A second draft is refused while one is there | The next start runs it; under `--watch`, at once |
| **User** | One step more, and the file was read first | A wrong guess of a column type is applied before anyone reads it |
| **Requests** | No change | No change |
| **Security** | No schema statement runs that the developer did not accept (question 8's row) | A schema change runs on the developer's database unread |

**My recommendation:** keep both the name and the ending. `quillo migrate` leaves room
for `status` later, which FEEDBACK62 asked for.

**The question:** keep `quillo migrate draft` and `.sql.draft`, or another name or ending?

### 13. Are the drafted column types the ones you want?

**Built: one column type for each of `int`, `str`, `bool`, `dec`, `float` on each
database, and nothing else.**

| field | SQLite | PostgreSQL | MySQL, MariaDB |
|---|---|---|---|
| `int` | `integer` | `bigint` | `bigint` |
| `str` | `text` | `text` | `text` |
| `bool` | `boolean` | `boolean` | `boolean` |
| `dec` | `decimal_text` | `numeric` | `decimal(38, 10)` |
| `float` | `real` | `double precision` | `double` |

Each was written, taken and read back through the table's calls as its type on the three
databases. A record's plain default is the column's default: the MariaDB test showed an
`insert` that leaves a field out is refused without it. No foreign key, index or
`unique` is drafted. A list, a map, a date, a union or a record is left as a comment.

| Impact | As built |
|---|---|
| **Functionality** | `dec` on SQLite keeps every digit (17 digits read back equal, tested) but sorts as text, as the guide says of `decimal_text` (not rerun here). On MySQL the column holds ten decimals; `12.50m` reads back equal (tested), how it prints was not looked at |
| **User** | Developers change a type in the draft where the guess is wrong. `date` and `money` fields are theirs to write |
| **Requests** | No change: the command is not on the request path. Table calls measured within 0.3% of the commit before |
| **Security** | No change. A column's name read from the database is kept on its comment's line in the draft |

**My recommendation:** keep the table, and add `date` and `money` in a later slice, with
foreign keys for a block's relations as comments to accept.

**The question:** are these types right, and should relations draft a foreign key?

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-494 | The same row reads differently on each database; a model layer is where this would be hidden | 0 |
| Q-662 | Columns taken from a visitor's map: the model layer in `p5` inserts any column the visitor names | 1 |

Read, not run again: FEEDBACK62's Q-922 (a program cannot ask for its tables) is why a
model layer written in Quillo could not check itself against the schema.

## New issues

### Q-1810. A `server fn` declared `-> Public` sends every column of the row it returns

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | the page's HTML and curl | 1 |

`Public` has `id` and `name`. The page's HTML and the door's answer both held `email` and
`password_hash`. A parameter of type `Public` drops such fields; a return type only checks
that the named ones are there. The guide says to select the columns the page shows, so
this is as documented, but the type reads as a promise. Measured (`p3`).

```quillo
type Public = { id: int, name: str }
server fn me() -> Public = db.one("select * from users where id = 1")
component Card() {
    state u = me()
    <p>{u.name}</p>
}
// GET /: data-s="{"u":{"id":1,"name":"Ada","email":"ada@example.com","password_hash":"argon2-SECRET"}}"
```

Repro: [Q-1810](../repros/Q-1810-a-return-type-does-not-narrow-a-row.qwe). The apps have
101 `select *`, the website 30.

| Impact | |
|---|---|
| **Functionality** | The value has more fields than its type says |
| **User** | A developer who typed the answer believes it is narrowed. A visitor's page source holds the extra columns |
| **Requests** | Larger answers and larger page HTML |
| **Security** | Hashes, emails and any column added later reach the browser through a typed door |

**Suggestion:** question 5. An ORM needs this in any case: a row made from a declared
table must be its record and nothing more.

**Fixed on branch `feedback114-q1810` (decision 5: at the door first).** The answer of a
`server fn` or a tool (`fn mcp`) whose type names a record keeps the record's fields and
loses the others. So does a component's prop declared a record, which the page's HTML
carries.

- **Where a record is found:** `-> Public`, `list<Public>`, `Public?`, a union, a record's
  field, a map shape's field (the shape keeps its own other keys), a type that names
  another.
- **What does not change:** no default is put in, no number is made another kind, a null
  stays, and an answer that is not the type is refused as before. My first version used
  the walk that makes a parameter's records; it turned `5` into `"5"` for a `dec` and made
  some answers stricter, and an existing test (`feedback56`, Q-856) caught it. The fix now
  only drops fields.
- **In the program too:** the function gives the same narrowed value to code that calls
  it, so the page's HTML and the browser's call agree.
- **Not narrowed:** a function that is no door, a door with no return type, `-> map`, and
  a component's `state` set from a query in the component itself.
- **`quillo check`** already refused `me().email` on a declared record. No new warning was
  added; a read through an index (`me()["email"]`) now finds nothing.

| Security of the fix | |
|---|---|
| **A list's item that is not the record** | A list's items are not checked. Such an item still loses its other fields, so no map goes out whole because it is wrong |
| **A union** | The name the value fits says which record. Where none fits, the first record named |
| **Depth** | Narrowed at every level, past the 64 an answer is checked to. Past 10,000 levels the answer is refused; the visitor gets `internal error` |
| **A made record** | One made by the record's constructor is sent as it is, by its mark |
| **More than 64 keys** | Counted without the shortcut, and narrowed |

Measured on this Mac, instructions retired, old and new built the same way, best of
alternating rounds:

| Case | Old | New | Change |
|---|---|---|---|
| 6 million calls of typed functions that are no door | 14,318.7 M | 14,314.9 M | none |
| A served call, `-> int` (20,000 calls) | 2,160.4 M | 2,165.5 M | +0.2%, within the runs' spread |
| A served call, `-> Public` over the record's own columns | 2,440.0 M | 2,458.7 M | +0.8% |
| A served call, `-> Public` over `select *` (4 columns to 2) | 2,579.7 M | 2,526.7 M | −2.1% |
| A served call, `-> list<Public>`, 10 rows of `select *` | 4,716.4 M | 4,157.2 M | −11.9% |

Called in the program with no request around it, a door's call costs 54 instructions more
where its type has no record, about 780 where the value is the record already, and about
1,270 where two of four fields are dropped.

Tests: `tests/feedback114.rs`, 10 tests for Q-1810; all 119 changed lines run. Also run:
60 related test files without Chrome, three with Chrome one at a time, and
`tests/security.rs` with `tests/feedback114.rs` in a debug build. The full suite and
`scripts/coverage.sh` are for the end of the batch.

### Q-1811. A `server fn` whose parameter names the table reads every table, and `quillo check` says nothing

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | curl | 1 |

This is the model layer a developer would write today to call the database from a
component. It works, and `live` follows it. Measured (`p5`):

```quillo
server fn rows_of(table: str, filter: map) -> list with db {
    let w = keys(filter) | map((c) => `${sql_name(c)} = ${sql_param(c)}`) | join(" and ")
    db.query(`select * from ${sql_name(table)} where 1 = 1` + (w == "" ? "" : " and " + w), filter)
}
component Notes() {
    state notes = live(rows_of, "notes", {})
    ...
}
```

| Sent to `/_quillo/rpc/rows_of` or `add_row` | Answer |
|---|---|
| `["users", {}]` | `[{"id":1,"name":"Ada","password_hash":"argon2-SECRET"}]` |
| `["sqlite_master", {}]` | every table's `create` statement |
| `["users", {"password_hash":"argon2-SECRET"}]` | the row: a guess is confirmed |
| `add_row` with `["users", {"name":"Eve","password_hash":"mine"}]` | `{"changes":1,"last_id":2}` |
| `["users; drop table notes", {}]` | `internal error`: `sql_name` refused it |

`quillo check` passes it with no warning. There is no injection, so the injection warning
is rightly silent; what is wrong is that the caller chooses the table.

Repro: [Q-1811](../repros/Q-1811-a-door-that-takes-the-table-gives-every-table.qwe).

| Impact | |
|---|---|
| **Functionality** | No change: it does what it was written to do |
| **User** | A developer sees a working page and a clean check |
| **Requests** | Any visitor can read or write any table with one POST |
| **Security** | Every table, the schema and writes are open to anyone. This is design A, built by hand |

**Suggestion:** `quillo check` warns when a `server fn`'s parameter reaches `sql_name` as a
table's name: ``the caller chooses the table `rows_of` reads: anyone can name `users` ``.
It is a warning from reading code, so it is advice, not the boundary. The boundary is
design B, where no door takes a table.

**Fixed** on branch `feedback114-table`, 2026-12-10: `quillo check` says ``the caller
chooses the table `rows_of` reads or writes: its parameter `table` is the table's name in
the SQL ...`` at the call of `sql_name`. Not said where the function tests the parameter
against what it may be, binds the name again, or goes through a helper of its own. The
repro reports fixed.

### Q-1812. `quillo check` knows no table or column, so a misspelt column is a 500 at the request

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | run-time error | 1 |

`db.one("select id, nmae from users where id = 1")` in a function declared `-> Public`
passes `quillo check`. The request answers 500 and the log says `db: no such column: nmae`.
A table that does not exist is found the same way. Measured (`p3`).

Repro: [Q-1812](../repros/Q-1812-check-knows-no-table-or-column.qwe).

| Impact | |
|---|---|
| **Functionality** | A mistake in SQL is found by the first request that runs it |
| **User** | A visitor gets `internal error`. The developer finds it in the log |
| **Requests** | A 500 where a check would have stopped the start |
| **Security** | No change |

**Suggestion:** this is what a `table` declaration is for: a call names fields the checker
knows. For SQL text, no reading of it is proposed; question 4's comparison at start covers
the declared tables.

**Built 2026-12-09 (branch `feedback114-table`, e4f8bca), for declared tables:** `table
users: Public` and `users.find(1)`, `users.where({ nmae: "a" })` is an error in `quillo
check` (`the filter's `nmae` is not a field of Public, which has id, name`), and so is a
misspelt column in a row, the fields to change and `order`, and a field a row has not. SQL
text is still not read: the repro, which is SQL text, stays open as written. The comparison
with the database's catalog at start is the next slice.

### Q-1813. A program cannot read a record type's fields, so a model layer in Quillo repeats every column list

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | run-time error | 2 |

`keys(Note)` is `` `keys`'s `m` must be map | null, got fn `` and `Note.fields` is `fn has
no field fields`. A type is a function that makes a record and nothing else. So a helper
cannot write `select id, owner, text` from `Note`: the list is written again beside the
type, and the two drift apart. Measured (`p6`).

| Impact | |
|---|---|
| **Functionality** | A model layer written in Quillo uses `select *` or a second list of columns |
| **User** | A developer keeps a type and a column list in step by hand |
| **Requests** | `select *` sends every column (Q-1810) |
| **Security** | A hand-kept list that falls behind sends or stores a column nobody meant |

**Suggestion:** none by itself. A built-in layer reads the type inside the compiler. A
`fields(T)` builtin would invite more layers like Q-1811's.

**Built 2026-12-09 (branch `feedback114-table`, e4f8bca):** a table's statements name the
record's fields themselves (`select "id", "owner", "text" from "notes"`), so no list is
written beside the type. No `fields(T)` builtin was added.

### Q-1814. A list of values for `in (...)` has no form that every database takes

| Kind | Detected by | Attempts |
|---|---|---|
| limitation | run-time error | 3 |

A spread in a call is refused: `a spread goes in a list or a map, not in a call: pass the
list`. Passing the list gives `db: the query has 3 parameters, got 1`. What works differs:
`= any(?)` on PostgreSQL (in the guide), `in (select value from json_each(?))` on SQLite
(not in the guide), and something else on MySQL (not tried). The program chooses by
database, which is the driver's job by the rule of 2026-11-05. Measured (`p7`).

Repro: [Q-1814](../repros/Q-1814-a-list-for-in-is-written-per-database.qwe).

| Impact | |
|---|---|
| **Functionality** | Loading rows for a list of ids is written once per database |
| **User** | A developer who follows the error's advice gets a second error |
| **Requests** | Without it, people write one query per id (Q-1815) |
| **Security** | No change. A list joined into the SQL as text would be warned of |

**Suggestion:** a list given for one `?` inside `in (?)` is spread by the driver, on all
three. The spread's error then stops saying "pass the list" where that fails. The model
layer's `{ id: ids }` would use the same path.

**Fixed in bc9f6ab (branch `feedback114`).** A list given to a placeholder alone in `in (?)`
or `not in (:ids)` is its items on SQLite, PostgreSQL and MySQL/MariaDB, in `db.query`,
`db.one`, `db.exec`, each row of `db.exec_many` and a connection's calls. The same 14 tests
pass on all three databases. What was decided while building it, for security:

| | |
|---|---|
| **Values** | Every item is bound apart from the SQL. Only placeholders are written into the text. Tested with quotes and with text written to end the statement |
| **No item** | No row for `in`, every row for `not in`, in each database's own form |
| **Too many** | Past 32,766 values (SQLite) or 65,535 (the others) the call is an error value of one line, before the database is asked |
| **Errors** | A failure that quotes the statement quotes the SQL as written. Before this, SQLite's quoted a `?` for each item: 15,082 characters for 5,000 items |
| **A list a caller chose** | A typed `server fn` parameter refuses a list (400). An untyped one takes it, and `in (?)` then matches each item. The guide and the changelog's Upgrading say so |
| **Memory** | Each length of list is its own prepared statement. PostgreSQL's kept statements are now let go at 8 MB of SQL on a connection, as at 256 of them |

Found on the way: PostgreSQL and MySQL read a statement in time that grew with the square
of its placeholders. A query with 65,535 items took 3,802 ms on PostgreSQL and takes 31 ms
now. Calls with no list cost the same as before (900,000 SQLite statements, best of 8
alternating runs: 17,968.4 M instructions before, 17,963.7 M after).

Left as it was: `in (?, ?)`, `= any(?)`, `json_each(?)`, and a statement that numbers its
values (`$1`, `?2`). The spread's error still says "pass the list", which is now right for
`in (?)`.

### Q-1815. One query per row is 17.6 times slower on PostgreSQL, and nothing says so

| Kind | Detected by | Attempts |
|---|---|---|
| perf | scale test | 1 |

A page of 200 authors with their 5 books each, least of 7 rounds (`p7`):

| Shape | SQLite in memory | PostgreSQL 17, loopback |
|---|---|---|
| One query an author (201 queries) | 0.915 ms | 7.74 ms |
| Two queries: authors, then their books by a list of ids | 0.345 ms | 0.44 ms |
| One join, grouped in Quillo | 0.325 ms | 0.58 ms |

The apps have at least 8 loops that query once per item, written out in the loop; loops
that call a helper which queries were not counted. A database on another machine adds its
round trip 200 times.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A list page is slower as it grows |
| **Requests** | 201 statements where 2 do |
| **Security** | A page that costs one query a row is cheaper to overload |

**Suggestion:** the model layer's `with` loads related rows as the second shape. It needs
Q-1814 first. A check warning for `db.one` or `db.query` inside a `for` would find the
ones written out.

### Q-1816. `quillo check` warns of SQL injection when the `map` of `sql_name` and `sql_param` is in a helper

| Kind | Detected by | Attempts |
|---|---|---|
| loud | `quillo check` | 2 |

The same SQL written inside the function is not warned of. Moved into
`fn where_sql(cols: list) -> str = cols | map((c) => ...) | join(" and ")` and called, it
is: `` `db.query` with SQL built from values: a value containing a quote can change the
query ``. The guide says a program's own function that only returns such text is not
warned of. Measured (`p5/v2.qwe`).

Repro: [Q-1816](../repros/Q-1816-injection-warning-for-names-joined-in-a-helper.qwe).

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A developer is told of an injection that is not there, and may stop reading the warning |
| **Requests** | No change |
| **Security** | No change. A false warning beside a true one hides it |

**Suggestion:** follow a helper's `map` and `join` as the caller's own are followed.

**Fixed in 767615b (branch `feedback114`).** A helper whose whole body is the guide's `map`
and `join` of `sql_name` and `sql_param` is followed. Checked over every `.qwe` file in the
apps, the website and the plugins: only this repro's messages changed (4,799 to 4,798), and
`quillo check` takes the same time (0.59 s and 0.60 s).

### Q-1817. SQL built from a value through a helper that calls the program's own `sql_name` is not warned of

| Kind | Detected by | Attempts |
|---|---|---|
| silent | writing Q-1816's tests | 1 |

`quillo check` trusts a helper by the names it calls. A program that defines its own
`sql_name` (`fn sql_name(x) = x`), or a helper that takes `sql_name` as a parameter, was
trusted as if it called the builtin:

```quillo
fn sql_name(x) = x
fn t(id) = sql_name(id)
fn q(x: str) -> list with db = db.query("select * from " + t(x))   // no warning
```

The program's own `join` and `map` were trusted the same way. Measured on 7560229.

Repro: [Q-1817](../repros/Q-1817-a-helper-calling-the-programs-own-sql-name-is-trusted.qwe).

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A developer sees a clean check for SQL built from a visitor's value |
| **Requests** | No change |
| **Security** | A true SQL injection is not warned of. It needs a program that names its own function `sql_name`, `sql_param`, `join` or `map`, so it is unlikely by accident |

**Fixed in 767615b and bc9f6ab (branch `feedback114`).** A helper is not followed when a
trusted name it calls is the program's own: defined at the top, or bound in the helper (a
parameter, a `let`, an inner function). The first form of the fix also stopped following a
helper that calls any name it binds, such as an inner `fn shout` used for logging; an
existing test caught that, and bc9f6ab narrows it to the names the rules trust.

### Q-1818. A `server fn` that answers a value nested very deep stops the server

| Kind | Detected by | Attempts |
|---|---|---|
| crash, security | Q-1810's depth test in a debug build | 1 |

A `server fn` returned 20,000 maps, each in the list of the one above (40,000 levels). The
server ended with a bus error (exit 138), and every later request was refused. Measured on
bc9f6ab, a release build, before Q-1810's change:

| Answer | Result |
|---|---|
| 9,000 maps deep | 200 |
| 15,000, 20,000, 30,000, 40,000 | the server stops |
| 40,000 and 200,000 with `--max-memory 512MB` | 200 |
| The same value returned by a route | 500, the server lives |
| A debug build, 3,000 deep | the server stops |

Read from the code: with no `--max-memory`, the door writes its answer through
`island_json`, which builds a tree with no look at the stack. With the option it uses the
writer that looks. The same tree is built for sessions, live answers, idempotent answers,
push messages and service calls; those were not run.

Repro: [Q-1818](../repros/Q-1818-a-server-fn-answering-a-very-deep-value-stops-the-server/main.qwe).
A program reaches this only if it nests a value as deep as a request asks; none of the apps
does.

| Impact | |
|---|---|
| **Functionality** | The server process ends; every visitor is cut off until it is started again |
| **User** | A developer sees exit 138 and no error line |
| **Requests** | No change for answers of ordinary depth |
| **Security** | One request stops the server where a program nests by a visitor's number or data. `--max-memory` closes it for this door |

**My recommendation:** write the door's answer with the writer that looks at the stack in
both cases (`Value::island_text`), then walk the other callers of `island_json` the same
way. It is on the request path, so old and new are measured first. The trade-off is one
more slice before the `table` layer.

**The question:** fix Q-1818 before the `table` layer, or after it? Answered by the user,
2026-12-09: now, with Q-1819.

**Fixed on branch `feedback114-q1818`.** What was measured to stop the server, and what it
does now:

| Path | Before | Now |
|---|---|---|
| A `server fn`'s answer, no `--max-memory` | stops at 15,000 maps | answered at any depth (200,000 tried), the same text byte for byte |
| An answer `idempotent` keeps | the same tree | the same writer; held to `--max-memory` too, which it was not |
| `set_session` with a deep value | stops at 20,000 maps | refused as any session nested past 128 levels, before its tree is made |
| A `live` answer (a browser's refresh, and a page's first render) | stops at 20,000 maps | answered up to 10,000 levels; past it a runtime error, `internal error` to the visitor |

The `live` limit is new behaviour: its tree is kept for patches, and serde drops a tree
with no look at the stack, so a bound was needed. 10,000 is the depth a value is shown and
compared to elsewhere (`value::DEEPEST`).

Also changed, read from the code and not run with deep values: the callers that only
wanted the text (a push subscription's owner, an MCP token's user and session, a site
call's arguments, a page's state script) now use the same writer, and the tree itself is
built with a look at the stack. **Still through the tree:** a service call's arguments and
answer, a stored session's offline tag, and a component's state that still holds its
prop. A session is bounded to 128 levels; the other two were not tried.

| Speed, 20,000 served calls, instructions retired | Before | After | Change |
|---|---|---|---|
| `-> int` | 2,153.5 M | 2,135.1 M | −0.9% |
| `-> Public`, exact columns | 2,450.3 M | 2,367.3 M | −3.4% |
| `-> Public` over `select *` | 2,515.9 M | 2,434.0 M | −3.3% |
| `-> list<Public>`, 10 rows | 4,158.3 M | 3,413.4 M | −17.9% |
| A `live` call | 2,244.4 M | 2,248.6 M | +0.2%, within the spread |
| A route that calls `set_session` | 3,501.5 M | 3,511.8 M | +0.3% |

Tests: `tests/feedback114.rs`, module `q1818` (4 tests); every changed line runs. A
debug build passes them with `tests/security.rs`.

### Q-1819. A wrong return's message writes the whole value to show its first 40 characters

| Kind | Detected by | Attempts |
|---|---|---|
| slow, memory | Q-1810's depth test in a debug build | 1 |

`fn given(x) -> Node = x` was given a list of 3,000,000 texts. The error says ``` `given`
must return Node, but returned list ["item 0 of a long list", "item 1 of a l… ```. To show
those 40 characters the whole value is written as text first: peak memory was 370 MB with
the failing call and 187 MB for the list alone, on bc9f6ab. Read from the code: `short`
calls `repr` and then cuts. The same helper is in other messages that show a value.

In a debug build a wrong return of a value 10,000 levels deep overflowed the stack of a
test thread (2 MB). A release build said the error at 100,000 levels.

Repro: [Q-1819](../repros/Q-1819-a-wrong-return-writes-the-whole-value-to-show-its-start.qwe).

| Impact | |
|---|---|
| **Functionality** | No change: the message is right |
| **User** | A developer's failing call takes twice the value's memory for a moment |
| **Requests** | A request that fails on a large value holds a second copy of it as text; `--max-memory` was not tried against it |
| **Security** | Low. A failing request costs more memory than its value |

**My recommendation:** write at most the characters shown, then stop. Small, and off the
path of a call that succeeds. No decision is needed; I would do it with Q-1818.

**Fixed on branch `feedback114-q1818`.** A message's value is written until it holds 164
bytes (41 characters at most), then nothing more. The repro's message costs 0 MB more
where it cost 183 MB. The messages read the same: tested at 39, 40 and 41 characters,
with characters of two and four bytes, and for a list of 200,000 texts.

## Proposed order of work

Nothing starts until `main` is released and in sync, and FEEDBACK113's branch is merged.

1. **Q-1814 and Q-1816.** Small, and useful with no ORM at all. Done on branch
   `feedback114` (with Q-1817), 2026-12-09.
2. **Q-1810,** after question 5. It is measured on the request path first. Done on branch
   `feedback114-q1810`, 2026-12-09, at the door (a `server fn`'s and a tool's answer, a
   component's props). "Everywhere" (any function's typed return) is left for a later
   release, as decided.
3. **`table` and the server-side calls** (Q-1812, Q-1813, Q-1815), after questions 1 and 4.
   The SQL is made at load; old and new binaries are compared with `hbench`. First slice
   done on branch `feedback114-table` (e4f8bca), 2026-12-09: the declaration, `find`,
   `where`, `count`, `insert`, `update`, `delete` on the three databases, and `quillo
   check`'s rules. As built, the SQL is made once for each shape of call the first time it
   is made, and kept, not at load: a filter's columns may then come from a variable on the
   server, and each is still held to the record's fields. A call costs 11 to 13% more
   instructions than the statement written out (measured, SQLite); nothing else is slower.
   Then, on the same branch: the comparison with the catalog at start (7b229f2, question
   4); the block with relations and `with` (b18742e, question 7, Q-1815), 2026-12-10; the
   command that drafts a migration, `quillo migrate draft` (e21c837, question 8),
   2026-12-10.
4. **Component calls as doors** (the request itself), after questions 2 and 3. Done on
   branch `feedback114-table` (2cdf704), 2026-12-10: the block's `read:` and `write:`
   rules, and a door made by the parser for each call a component writes; a component's
   own value with a table's name hides the table, and a door follows its component
   (70f179c); Q-1811's warning. Left: `quillo docs` lists no door (it lists no `server fn`); the editors' grammars
   do not know the block.

What was built on 2026-12-10 holds five choices of mine: questions 9 to 13 below.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| `db.query("... in (" + marks + ")", ...ids)` | JavaScript habit | `a spread goes in a list or a map, not in a call: pass the list`, then the list counted as one value | 3 runs (Q-1814) |
| `server fn find(...)` | An ORM's usual name | `find` hides the builtin; the warning said so | 1 check |
| `route GET /typo = json(typo())` | Expected a `json(...)` builtin | `cannot call json: it is map, not a function`; a route returns the value itself | 1 check |
| `$H` holding two `-H` options for curl | bash habit, in zsh | `bad request` on every call: one word, not four. My mistake, not Quillo's | 1 run |

## Limitations

- **MySQL and MariaDB were not run.** The `in` list there is from reading only.
- **PostgreSQL was on this machine.** A real network makes Q-1815's first row worse; it was
  not measured.
- **The sketch was not built,** so nothing is known of its cost on the request path. The
  2.4 times in `p8` is the cost of the wrong way to build it.
- **The rule's form is not settled.** A filter map says "the owner is the visitor". It
  cannot say "a member of the project", which most of the apps' checks are. Those stay
  `server fn`s, or the rule needs a subquery form; this is for the plan, after question 3.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| `db` used in a component | Refused at load and in the editor, naming the component and the fix |
| A table's name with `; drop table` through `sql_name` | Refused; the visitor sees `internal error`, the log the reason |
| `live` over a loader whose SQL is built at run time | The topic is `db:notes`; an insert wakes the page |
| Three `?` given one list | `quillo check` warns of the count before the run |
| A misspelt column | An error value with the database's message in the log; nothing of it reaches the visitor |
| A door called with no `sec-fetch-site` header (curl) | Answered, as the guide says: the gate stops other sites' pages, not people |
