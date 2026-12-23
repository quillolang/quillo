# Database

Built-in `db` supports SQLite, PostgreSQL, MySQL, and MariaDB with one API, parameterized values, typed `table` CRUD, and error values (`?`, `??`). For Redis/Mongo/other stores, see [Other stores](#other-stores) and [Standard library](#standard-library-database).

```quillo
// Quick start: open, migrate, query, typed table, retryable transaction
db.open(env("DATABASE_URL") ?? "app.db") | unwrap
db.migrate()

let r    = db.exec("insert into todos (text) values (?)", "Ship docs")   // { changes, last_id }
let rows = db.query("select * from todos where id in (?)", [1, 3, 9])    // list of maps
let one  = db.one("select * from todos where id = :id", { id: r.last_id })

type Note = { id: int, text: str, done: bool = false }
table notes: Note
let open = notes.where({ done: false }, { order: "-id", limit: 20 })
```

## Opening a database

```quillo
db.open("app.db")                                   // SQLite, a file next to the program
db.open(":memory:")                                 // SQLite, in memory
db.open("postgres://user:pass@host:5432/app")       // PostgreSQL
db.open("mysql://user:pass@host:3306/app")          // MySQL or MariaDB (also mariadb://)
db.open(env("DATABASE_URL"))                        // whatever the environment says
```

Call it once, at the top of the program. Without it, the database is `$QUILLO_DB` (a
path or a URL), or else SQLite in memory, which is handy for trying things out and for
tests.

When the database cannot be reached, `db.open` gives an error value, as every `db`
function does, and `db` stays what it was: SQLite in memory, empty. At the top of a
program nothing looks at that value, so pass it to `unwrap`, which stops the program
with the reason instead of letting it start on the wrong database:

```quillo
db.open(env("DATABASE_URL")) | unwrap
```

## Queries

Three functions do the work:

| Call | Gives |
|---|---|
| `db.query(sql, ...values)` | every row, as a list of maps |
| `db.one(sql, ...values)` | the first row as a map, or `null` |
| `db.exec(sql, ...values)` | `{ changes, last_id }` for statements that change the database |

```quillo
db.exec("create table if not exists todos (
    id integer primary key,
    text text not null,
    done int not null default 0
)")

let r = db.exec("insert into todos (text) values (?)", "Write the docs")      // { changes: 1, last_id: 1 }
let open = db.query("select id, text from todos where done = ? order by id", 0)
let todo = db.one("select * from todos where id = :id", { id: r.last_id })
let missing = db.one("select * from todos where id = ?", 999)               // null
```

Values are given after the SQL, one for each `?`, or as a map for `:name`
placeholders. PostgreSQL also takes its own `$1`, `$2`. Every `:name` needs a value, but
keys the SQL does not use are ignored, so one map can serve a query put together from
optional parts; given to SQL with no names it is no value, and given for a lone `?` it
is that value, stored as JSON. Placeholders given no values are an error. SQLite also
reads `@name`, `$name` and `#name`, and `?1` as the first value; on MySQL `@name` is a
variable of the session, so a map with that name is refused: write `:name`. Rows are
maps from column names to values, so `todo.text` reads a column, and a list of rows
goes straight into `for` in a page or out as JSON.

A list given to a placeholder that is alone in the parentheses of an `in` is its items,
the same on SQLite, PostgreSQL and MySQL *(since 0.8.28)*:

```quillo
let some = db.query("select * from todos where id in (?)", [1, 3, 9])       // as `in (?, ?, ?)`
let rest = db.exec("delete from todos where id not in (:keep)", { keep: ids })
```

Each item is a value given to the database apart from the SQL, as one value is. A list
with no item matches no row (`not in`: every row). Anywhere else a list is one value,
as before. A `server fn` parameter with a type (`id: int`) refuses a list sent in its
place; one with no type is whatever the caller sent, a list too, and `in (?)` then
matches each of its items.

`changes` and `last_id` mean the same on every database. `changes` is the rows the
statement matched: an `update` that sets a value a row already has counts that row
(MySQL's own count, of rows changed, is `?client_found_rows=false` in its URL), an
upsert's or a `replace`'s row counts once, and a read or a schema statement counts 0.
`last_id` is the id of the one row an `insert` made, on SQLite and MySQL, and `null`
after anything else: an `insert` of several rows, an upsert that updated, an `update`.
PostgreSQL has no such id, so it is always `null` there: write `insert ... returning id`
with `db.one`.

Five things that surprise people:

- **A row is a map**, so two columns with one name (`select a.id, b.id`) leave only the
  last: name them apart with `as`.
- **`db.exec` with values runs one statement.** On SQLite, what follows the first `;` is
  ignored; without values, the whole text runs (a seed file), split where the database
  would split it, so a trigger's or function's body (`begin ... end`, `$$ ... $$`) is
  one statement. A statement that gives rows (`insert ... returning id`) runs in
  `db.exec` too; its rows are `db.one`'s and `db.query`'s.
- **`db.query` gives every row at once**, in memory: page through large tables with
  `limit` and the last row's key.
- **Values are separate arguments**, `db.exec(sql, a, b)`, not a list as Python's
  `sqlite3` takes them: `db.exec("insert ... values (?)", [x])` stores the list as its
  JSON text. `quillo check` says so when the SQL is written out, but not where a list is
  PostgreSQL's array: a `?` in `any(...)` or `all(...)`, or cast to an array type
  (`?::int[]`).
- **A value is what it is on every database.** NaN and the infinities are refused,
  naming them, since SQLite keeps NaN as null and MySQL refuses both; `-0.0` is stored
  and read as `0.0`. An error value given as a value is not stored but given back as the
  error it was, so `int("4O")` never becomes a row. SQL with no statement in it (`""`,
  only comments) is an error value.

A query that fails (a syntax error, a constraint, the server unreachable) is an error
value with the database's message:

```quillo
fn add(text: str) -> int with db = db.exec("insert into todos (text) values (?)", text)?.last_id

route POST /todos { form: { text: str } } with db {
    let id = add(text) ?? reply 422 "Could not add that"
    redirect(`/todos/${id}`)
}
```

`db.error_kind(e)` says what kind of failure it was, the same on every database:
`"unique"`, `"foreign_key"`, `"not_null"`, `"check"`, `"conflict"` (another
transaction), or `null`:

```quillo
let r = db.exec("insert into seats (show, seat) values (?, ?)", show, seat)
if db.error_kind(r) == "unique" { return err("Someone has just taken that seat") }
```

On PostgreSQL, the error's text ends in its SQLSTATE, as ` [23505]`, and `db.error_kind`
reads that code first. So it gives the same word on a server whose messages are in
another language.

`` sql`...` `` writes a query over several lines and tells editors to highlight it as
SQL. It is a template string like any other, so it should hold no `${...}` values:
those go in as parameters.

```quillo
fn recent(limit: int) -> list with db = db.query(sql`
    select id, text
    from todos
    order by id desc
    limit ?`, limit)
```

## Safe SQL

Statements are prepared and values are sent apart from the SQL, so a value can never
change what a query does. `quillo check` warns where SQL is put together from values
(`${x}` or `+`): pass them as `?` parameters instead. It follows such SQL through a
function of the program's that builds and returns it (`db.query(build(request.query.n))`,
the function written before or after), through `str`, `trim`, `lower`, `upper` and
`replace`, through a map's field or a list's item it was put in, `s = s + n` and a loop
that builds an `IN (...)` list, and out of a `return` inside an `if`; a map's other
fields, a list's other items and a helper given only safe text are not said *(since
0.8.9: SQL built in a helper or passed through these was not seen)*.

Names cannot be parameters. When a table or a column comes from a choice (a column to
sort by, say), put it in with `sql_name`, which takes only letters and digits of any
script (with the marks written on a letter) and `_`, at most 63 bytes, so a name is the
same name on every database, or a list of such names:

```quillo
fn sorted(by: "text" | "id") -> list with db = db.query(`select id, text from todos order by ${sql_name(by)}`)
```

SQL built only from text as written, `sql_name` and `sql_param`, and choices between
those, is not warned about, nor is a `map` over such pieces joined with `join`, which
`quillo check` follows through every value its function returns. So an update of the
columns the program chose passes:

```quillo
fn save(id: int, data: map) with db {
    let cols = ["title", "body"]                       // chosen here, never from the form
    let set = cols | map((c) => `${sql_name(c)} = ${sql_param(c)}`) | join(", ")
    db.exec(`update notes set ${set} where id = :id`, { ...data, id })
}
```

while `` map((c) => `${c} = 1`) `` warns. Only the builtins count: a `sql_name` the
program or the function defines for itself is followed as any other value.

`sql_name` quotes for the program's database: `"title"`, or `` `title` `` on MySQL. For
SQL sent to another database, quote with that connection's own:
`analytics.sql_name(col)`. MySQL reads `"title"` as text, so a name quoted for SQLite
gives the word `title` in every row there.

## Rows as records

A `type` names the shape of a row, and an annotation checks rows against it as they
come back. A `User(row)` call makes one, keeping only its fields, which is the way to
turn a row into what the rest of the program expects:

```quillo
type Todo = { id: int, text: str }

fn todos() -> list<Todo> with db = db.query("select id, text from todos order by id")
```

See [Records](#records) for what a record checks and how it reports
what is wrong.

## Tables

*(Since 0.8.28.)* `table` says that a table of the database holds one record, and gives it
six calls, the same on SQLite, PostgreSQL and MySQL/MariaDB. Anything else stays SQL:
`db.query` is not replaced.

```quillo
type Note = { id: int, owner: int, text: str, done: bool = false }
table notes: Note

notes.find(7)                                  // the row with that id as a Note, or null
notes.where({ owner: 1, done: false }, { order: "-id", limit: 20 })
notes.where({ id: [1, 3, 9] })                 // a list is its items: in (?, ?, ?)
notes.count({ done: false })                   // an int
notes.insert({ owner: 1, text: "milk" })       // the new row, with the id the database made
notes.update(7, { done: true })                // the row after the change, or null
notes.delete(7)                                // true when a row went
```

- The declaration creates nothing: the table is made by a migration, as before. As the
  program starts, each declared table is held to the database's own list of tables and
  columns, and a table that is not there, or a field with no column, stops the start and
  says what the database has.
- A row is the record: the statement asks for the record's fields and no other, so a
  column the type does not name (`password_hash`) is never read.
- `quillo check` knows the columns: `notes.where({ dne: 1 })` and `n.txt` on a row are
  errors before the program runs. A column's name reaches the SQL only when it is a field
  of the record.
- `find`, `update` and `delete` go by the column `id`.

A table's block says what its rows belong to, and `where`'s `with` brings the related rows
in one more statement for each relation, where a query in a loop makes one for every row:

```quillo
type Author = { id: int, name: str }
type Book = { id: int, author_id: int, edited_by: int?, title: str }

table authors: Author
table books: Book {
    author: authors                 // books.author_id holds an author's id
    editor: authors by edited_by    // another column to the same table
}

books.where({}, { with: "author" })             // each book, and its author under `author` (or null)
authors.where({}, { with: "books.author" })     // each author, and the books they wrote under `books`
```

A component calls a table with no `server fn` between, once the table's block says who may
read and write its rows:

```quillo
table notes: Note {
    read:  { owner: session().user }      // the rows a visitor is given
    write: { owner: session().user }      // the rows a visitor may make, change and remove
}

component Notes() {
    state mine = live(notes.where({ done: false }, { order: "-id" }))
    state draft = ""
    <div>
        <ul>{for n in mine ?? [] => <li key={n.id}>{n.text}</li>}</ul>
        <form onsubmit={() => { notes.insert({ text: draft }); draft = "" }}>
            <input value={draft}/><button>Add</button>
        </form>
    </div>
}
```

- A rule is `all`, or the columns a row must have, a map made on the server at each call.
  `read:` holds `find`, `where` and `count`; `write:` holds `insert`, `update` and
  `delete`. A table with no rule cannot be called from a component: nothing is public by
  leaving a line out.
- Each call is a door made as the program loads, a function on the server whose statement
  is fixed in the source. The browser sends the door's name and the values, never a table,
  a column or a filter, and the rule is part of the statement, so a row the rule excludes
  never leaves the database.
- A null in a rule is no row: a visitor who is not signed in reads nothing, and an
  `insert` is refused.
- The table is declared anywhere the component's file sees it: above or below the
  component, or in another file it is taken from (`import models.qwe use notes`).
- On the server (a route, a `server fn`) a table's calls have no rule: there the code that
  calls it is the rule.

The whole of it, with what each call checks and costs, is under
[Tables](#standard-library-tables).

## Transactions

`db.transaction(f)` runs `f` and commits what it did, all or nothing:

```quillo
fn transfer(from: int, to: int, amount: int) -> map with db =
    db.transaction(() => {
        db.exec("update accounts set balance = balance - ? where id = ?", amount, from)?
        db.exec("update accounts set balance = balance + ? where id = ?", amount, to)?
        { moved: amount }
    })
```

- It rolls back if the function fails, returns an error value (as `?` does here) or
  replies early. Otherwise it commits, and gives what the function gave.
- Transactions nest, as savepoints: one inside another that fails undoes only its own
  part, and the outer one goes on.
- `db.transaction({ isolation, retries }, f)` takes those two options; another is an
  error, when it runs and in `quillo check` (`` `db.transaction` has no option
  `isolaton` (did you mean `isolation`?) ``).
- A transaction with no options that reads a value, tests it and writes it (`select
  sold, total ...`, `if sold >= total`, `update ... set sold = sold + 1`) is right on
  SQLite, where one transaction writes at a time, and not on PostgreSQL or MySQL: two
  requests at once both read the row before either writes, and 500 tickets became 506
  sold on PostgreSQL 17 (measured). Put the test in the write (`update events set sold
  = sold + 1 where id = ? and sold < total`, then look at `changes`), which is the
  fastest and the same on every database; or give `{ isolation: "serializable",
  retries: 5 }`; or lock the read (`select ... for update`) where the database is never
  SQLite. `quillo check` warns of such a transaction at its read, unless every `db.open`
  of the program is written out as a SQLite file *(since 0.8.29)*.
- On MySQL and MariaDB a statement that commits by itself (`truncate`, `create table`,
  `alter`, `drop`) is refused inside a transaction and in `db.exec_many`, before it
  runs, so what ran before it can still be rolled back: run it before or after.
  PostgreSQL and SQLite roll their schema statements back, and take them in a
  transaction.
- On PostgreSQL and MySQL a transaction keeps one connection until it ends, so other
  requests never see its changes early. On SQLite, `sleep` and `http` calls inside a
  transaction hold up other requests rather than let them write into it.
- A stream's `send` inside a SQLite transaction does not wait for its client: what the
  client has not read yet is kept, up to 4 MiB (less under `--max-memory`); past that the
  transaction waits a second in all, then `send` fails as for a client gone, and the
  transaction rolls back. Read the rows inside the transaction and send them after it;
  `quillo check` warns of a `send` inside `db.transaction` or `db.atomic` *(since 0.8.9: a
  client that read nothing held every request of the instance for up to 30 s at each
  `send`)*.
- Transactions on one row at once all end, on PostgreSQL and MySQL: a statement of a
  transaction goes before other waits, and takes a thread past `--workers` when all are
  taken, so the transaction that holds the row's lock always finishes, however many
  requests wait on that row *(since 0.8.9: with every thread waiting on the lock,
  PostgreSQL waited for good, and MariaDB 50 s, then error 1205)*.
- `parallel` inside a transaction runs its functions one after another, since queries
  on other threads would not be part of it.
- Live pages hear of its changes to tables when it commits, and not at all if it rolls
  back. A global variable it changes keeps its new value either way (variables are not
  rolled back), so pages showing it hear of it when the outermost transaction ends,
  whatever its outcome.

## Migrations

`db.migrate()` brings the schema up to date from SQL files in a folder, `migrations`
unless another is given, applied in name order:

```
migrations/
    001_todos.sql
    002_tags.sql
    003_todo_due_date.sql
```

```quillo
db.open(env("DATABASE_URL"))
db.migrate()
```

- Each file runs once, in its own transaction, and is recorded in the table
  `_quillo_migrations` with its SHA-256. Only `.sql` files directly in the folder count,
  sorted by name as text: pad the numbers (`002`, not `2`), since `10_x.sql` sorts
  before `2_x.sql`. A file renamed is a new file, and runs again.
- A file that fails is rolled back and stops the program from starting, with the file's
  name, the failed statement with its line *(since 0.9.6)* and the database's message.
- A recorded file whose text changed afterwards gets a warning, not a second run: add a
  new file to change the schema again. So does a file that runs after one whose name comes
  later (a branch's `005_five.sql`, merged once `006_six.sql` had run), as a new database
  runs the two the other way round *(since 0.9.6)*.
- A file may set the place its tables go (`set search_path`, as each file `pg_dump` writes
  does, or MySQL's `use`), and is recorded where the others are *(since 0.9.8: such a file
  failed, whatever it held)*.
- Each file starts with a fresh session on PostgreSQL and MySQL: nothing one sets
  (`search_path`, a role, a variable, a temporary table) reaches the next, so a file that
  needs a setting sets it *(since 0.9.8: it reached the files applied in the same start, and
  not those of a later one)*. On SQLite, whose one connection is the program's, a `pragma`
  stays.
- **Past 2038:** keep `now()` in a `bigint`, as [tables](#tables) does for an `int` field.
  Seconds since 1970 in a 32-bit `int` (PostgreSQL, MySQL, MariaDB) are refused from 19
  January 2038, as `now()` already is. MySQL's `timestamp` ends on that day too, and
  MariaDB's, since 11.5, in 2106: use `datetime` there. PostgreSQL's `timestamptz` and
  SQLite's `integer` have no such end.
- Servers that start together take turns (an advisory lock on PostgreSQL, a named lock
  on MySQL, an immediate transaction on SQLite), so each file still runs once.
- MySQL commits a schema change at once, so a file that fails part way keeps what it did
  before the failure (a migration may hold one, which `db.transaction` refuses). Put one
  change in each file.
- On SQLite, a table that cannot change in place is rebuilt as SQLite's page says: a new
  table, the rows copied, the old one dropped, the new one renamed. When other tables point
  at it, write `pragma foreign_keys = off` in that file *(since 0.8.6: the pragma did
  nothing, and the drop deleted or blanked their rows)*. Quillo turns foreign keys off for
  that file, checks them before it commits (a row the file leaves pointing at nothing rolls
  it back), and turns them on again. Without the pragma, dropping a table others point at
  with `on delete cascade` or `set null` is warned of.
- A file with no statement yet, as an editor's new file is, waits until it has one
  *(since 0.8.6)*.
- Under `--watch`, the folders `db.migrate` reads are watched *(since 0.8.6)*: a migration
  that arrives with a `git pull` is applied by the reload, and one that stopped the start is
  tried again once fixed.
- `quillo migrate draft main.qwe` writes the migration that the program's declared
  [tables](#tables) lack, as `migrations/003_notes_tags.sql.draft` *(since 0.8.28)*: a
  `create table` for a table that is not there, an `alter table ... add column` for a field
  with no column, in the words of the database the program opened. Nothing runs it:
  `db.migrate()` reads `.sql` files only. Read it, change what is not right (a column's
  type is a guess from the field's type), then take `.draft` off its name.

## Live data {#database-live-data}

A page can follow the database. `live(load)` in a component runs a `server fn` again
whenever a table it read changes, through Quillo, for anyone:

```quillo
server fn load_todos() -> list = db.query("select id, text from todos order by id")
server fn add_todo(text: str) -> map = db.exec("insert into todos (text) values (?)", text)

component Todos() {
    state todos = live(load_todos)      // every open page sees new todos
    state draft = ""
    <div>
        <ul>{for t in todos => <li key={t.id}>{t.text}</li>}</ul>
        <form onsubmit={() => { add_todo(draft); draft = "" }}>
            <input value={draft} placeholder="Add a todo"/>
        </form>
    </div>
}

route GET / = <html><body><Todos/></body></html>
```

The form calls `add_todo` and does not touch `todos` itself: the insert announces the
table, and `live` runs `load_todos` again, on this page and on every other page showing
the list.

The tables a loader reads are found in its SQL (`from`, `join`), and every `insert`,
`update` and `delete` through `db` announces the tables it writes. This works the same on
SQLite, PostgreSQL and MySQL. Changes made by other programs (`psql`, a script) are not
seen, nor what a trigger or a stored procedure writes, nor writes to the tables behind a
view a loader reads: `publish` a topic for those.

A write wakes every loader that read the table, whatever rows it read: a reply in one
thread runs `load_posts` again on every open thread page. To follow one thread only,
read the table inside `unwatched` and watch a topic of your own, which the writer
publishes:

```quillo
server fn load_posts(thread: int) -> list {
    watch(`thread:${thread}`)
    unwatched(() => db.query("select * from posts where thread = ?", thread))
}

server fn reply_to(thread: int, text: str) {
    db.exec("insert into posts (thread, text) values (?, ?)", thread, text)
    publish(`thread:${thread}`)
}
```

A topic is any text of 1 to 256 bytes, commas included; `watch` and `publish` stop on an
empty or a longer one. One that ends in `:*` is a
wildcard: `publish("thread:*")` wakes every page watching a `thread:` topic. So a topic
built from what a visitor typed must not end in `:*`; one built from an int, as here,
cannot.

What a loader's helpers read counts too: a `me()` that looks up `sessions` makes every
loader calling it run again when anyone signs in, so call it as `unwatched(() => me())`.
Keep what changes often but is not shown (view counts, last-seen times) in a table of
its own. See [Live data](#live-data), and
[Several servers](#several-servers) for apps on more than one server.

## Several databases

`db` is the program's database. A program with more than one declares each by a name
*(since 0.9.7)*, at the top level of a file:

```quillo
database main = env("DATABASE_URL")                  // `db` is this one
database analytics = env("ANALYTICS_URL")            // any kind: SQLite, PostgreSQL, MySQL

db.migrate()                                         // main's
analytics.migrate("migrations/analytics")
server fn sales() with db.analytics = analytics.query("select day, sum(total) as total from sales group by day")
```

- **Which one is `db`:** the one named `main`; else what `db.open` or `$QUILLO_DB` says; else
  the only one declared. With several and none of these, `db.query(...)` is an error that
  names them, and `quillo check` warns of it.
- One that cannot be opened stops the program as it starts, and so does one whose
  environment variable is not set, so its value is never an error.
- `with db.analytics` lets a function, a route or a group of routes ask that database and no
  other; `with db.main` is the program's own, and `with db` is all of them.
- Live updates follow the name, the same on every server, so a new host or password changes
  nothing a page follows.
- **Moving one while the program runs:** [`db.switch("analytics", url)`](https://quillolang.org/docs/reference/db.switch/),
  or a changed `ANALYTICS_URL` in the program's `.env` under `--reload`. The new one is
  opened and migrated first, and a failure leaves the old one in place. Then open pages ask
  again by themselves. The data is not copied.

`db.connect(target)` opens one only known as the program runs, with the same functions and
its own transactions, migrations and live updates:

```quillo
let analytics = db.connect(env("ANALYTICS_URL"))
analytics.migrate("migrations/analytics")
```

- Call its functions on it (`analytics.query(...)`): that is how they know which
  database. Connect at the top of the program; the same target again is the same
  connection, not a new pool. A SQLite file is the same by any spelling:
  `"analytics.db"` and `"./analytics.db"` are one connection.
- Its calls need the `db` effect, as `db`'s do: `analytics.query(...)` in a function
  declared `with http` is an error.
- A transaction belongs to its database: one inside another on a different database
  commits or rolls back on its own.
- Live updates tell the databases apart, and a connection never reaches the browser
  (its URL may hold a password). A server's live topics leave out the user, the password
  and the options, so servers on one database agree on them, during a password's
  rotation too.
- `db.open` called again while the program runs replaces its database, and open pages
  showing the old one's rows are told, every tenant's.
- Mounted programs and services have their own `db`, so one Quillo can serve programs
  on different databases side by side.

## Read replicas

A PostgreSQL or MySQL database's replicas can take its reads:

```quillo
db.open(env("DATABASE_URL"), { replicas: [env("REPLICA_1"), env("REPLICA_2")] }) | unwrap
```

- Reads (`select`, and `with` that writes nothing) go to the replicas in turn. Only pure
  reads do: a `select` that calls a function that may write (`nextval`, `setval`, or one
  made in the database with `create function`) goes to the primary; built-in functions
  that only compute (`lower`) do not. A replica's read-only refusal sends that
  statement to the primary without taking the replica out of use.
- Writes, reads that lock (`for update`, `for share`), everything in a transaction, and
  every read a request makes after it wrote go to the primary: a request always reads
  what it wrote.
- A replica that fails is left out for ten seconds, and its reads go to the primary
  meanwhile. Every replica must be reachable when the program opens the database:
  otherwise `db.open` gives an error value, which `unwrap` turns into a stop. The error
  names the replica without its user and password *(since 0.7: the URL went to the log
  whole)*.
- Another request may still read from a replica that has not caught up with a write made
  just before. Reads that cannot wait for that belong in a transaction.
- `db.connect(url, { replicas: [...] })` takes them too. Replicas are for one database
  given by its URL: not SQLite, and not a database per tenant.

## Shards

When one database is not enough, `db.shards` splits data over several by a key, such
as a customer or an account:

```quillo
let users = db.shards([env("SHARD_1"), env("SHARD_2"), env("SHARD_3")])
users.migrate()                                            // each shard

users.on(id).exec("insert into users (id, name) values (?, ?)", id, name)
users.on(id).one("select * from users where id = ?", id)  // the shard for the key

let total = users.all("select count(*) as n from users") | map((r) => r.n) | sum
```

- `.on(key)` is the shard for a key: a connection, as `db.connect` gives, with its own
  transactions.
- `.all(sql, ...values)` asks every shard and gives their rows together, in shard order.
  An aggregate comes back once per shard (`count(*)` above gives a row from each), so
  combine them in the program.
- `.migrate()` brings every shard up to date, and `.count` is how many there are.
  `query`, `one`, `exec` and `transaction` on the shards themselves give an error that
  says to use `.on` or `.all`: a query has to know where to go.
- Keys are placed by jump consistent hashing of their text, the same on every server.
  A shard added at the end of the list takes its share of keys from each of the others
  and moves no other key; those are the rows to copy over.
- Shards may be any kind of database, mixed, but each is one database: no `{tenant}`.

## Joining across databases

One SQL query cannot join tables in two databases. `join_on` puts their rows together in
the program:

```quillo
let orders = db.query("select * from orders where day = ?", today)
let people = accounts.query("select * from users where id in (?)", orders | map((o) => o.user_id))

join_on(orders, people, "user_id", "id")    // each order with `user`: its user, or null
    | filter((o) => o.user != null)          // only orders whose user was found
```

`join_on(rows, others, key, other_key = key, as)` gives each row its first match in
`others` (the same value, of the same type) under `as`. Unless given, `as` is `key`
without `_id` (`user` here), else `joined`.

## One transaction over several databases

`db.transaction` is all or nothing on one database. `db.atomic` is all or nothing over
several:

```quillo
fn pay(from: int, n: int) -> int =
    db.atomic([db, ledger], () => {
        db.exec("update accounts set balance = balance - ? where id = ?", n, from)?
        ledger.exec("insert into entries (account, amount) values (?, ?)", from, -n)?
        n
    })
```

- It commits in two phases: each PostgreSQL and MySQL database prepares its part
  (prepared transactions, XA), the decision is recorded in Quillo's own tables, then
  every part commits. A part that cannot prepare rolls every part back, as does a
  function that fails, returns an error value or replies early.
- At most one SQLite database can take part, since SQLite cannot prepare a
  transaction: it commits last. Naming two is an error, not an error value.
- A server that stops part way leaves prepared parts holding their locks. Recovery
  finishes them a minute later, from any server of the program: it commits those
  decided and rolls back the rest.
- PostgreSQL needs `max_prepared_transactions` above 0, and it is 0 by default.
- `db.transaction` inside it nests as usual; `db.atomic` cannot begin inside a
  transaction on one of its databases.

## Quillo's own tables

Quillo keeps a few tables of its own in the program's database: scheduled jobs
(`_quillo_jobs`, each run once, whichever server it is due on), the decisions of
`db.atomic` (`_quillo_atomic`) and the migrations applied (`_quillo_migrations`). A program
that names `notification` keeps the devices that turned notifications on in
`_quillo_push`, with the jobs *(since 0.8.7)*: see [Installable apps, offline pages and
notifications](#possible-or-not).

With a database per tenant there is no one program database to keep them in, so the
first two go to a system database: `db.system(target)` (one every server of the program
shares, when there are several), else `$QUILLO_SYSTEM_DB`, else a SQLite file
`quillo-system.db` next to the program. `db.system` also keeps them out of the program's
own tables when there is one database.

Calls made later (`_quillo_later`, see
[Microservices](#calls-made-later)) stay with the work wherever the
others go, in the program's database or the tenant's, so they commit or roll back with it.
With a database per tenant, the system database only notes which tenants have some.

*(Since 0.8.12)* On PostgreSQL and MySQL/MariaDB, you can isolate Quillo's own tables under a
dedicated database role that the program's SQL cannot use or read directly by calling
[`db.own_setup`](https://quillolang.org/docs/reference/db.own_setup/) once with `QUILLO_SECRET` set.

## A database per tenant

One program can serve many tenants (customers, teams, sites), each with a database of
its own:

```quillo
tenant_from("example.com")          // acme.example.com is tenant "acme"
db.open("data/{tenant}.db")         // a SQLite file per tenant
db.migrate()                        // run for each tenant's database when it is made

route POST /signup { form: { name: str } } with db {
    if !re.test(name, "^[a-z0-9][a-z0-9_-]{0,62}$") { reply 400 "Choose a lowercase name (a-z, 0-9, -, _)" }
    let made = new_tenant(name, () => db.exec("insert into settings (plan) values ('free')"))   // makes acme.db
    if is_err(made) { reply 409 "That name is taken" }
    redirect(`https://${name}.example.com/`)
}
```

| Target | One per tenant |
|---|---|
| `data/{tenant}.db` | SQLite file |
| `postgres://host/app?schema=t_{tenant}` | PostgreSQL schema, in one database |
| `postgres://host/app_{tenant}` | PostgreSQL database, made by you beforehand |
| `mysql://host/app_{tenant}` | MySQL or MariaDB database |
| a function of the tenant's name | whatever it gives, or `null` for no such tenant |

- `new_tenant(name, f)` makes a tenant's database, migrates it and runs `f` for it, or
  gives an error when that tenant exists, in one step on the database, so a second
  signup for a name cannot land in a customer's data. `with_tenant(name, f)` runs code for
  a tenant, making its database if there is none: for scripts and jobs.
- Requests only open databases that exist, and no file or schema is made for a made-up
  host. Where a route needs its database, it answers 404, unless the route answers for
  itself; a route that needs no database answers as usual, so `www.example.com` can be a
  page of its own.
- `db.tenant_exists(name)` says whether a tenant has a database, without making one.
  `db.tenants()` lists the tenants whose databases exist, for a SQLite, PostgreSQL schema
  or MySQL template; where a function says where tenants are, keep the list yourself.
- Live updates stay within a tenant: a page follows only its own tenant's topics and
  those of no tenant *(since 0.7)*. Channels and media streams are each tenant's own too
  (see [Real time](#realtime)), unless `tenants: "shared"`. Global variables are
  shared by every tenant, so keep a tenant's data in its database.

[Many tenants](#many-tenants) has the rest: tenant names, schema
prefixes, and how many databases stay open at once.

## Engines

A row reads the same from each of them *(since 0.9.7)*: a column declared `json` is the map or
list it holds, not its text (do not `json.parse` it: that is refused, as it is read already),
and one declared `decimal(10, 2)` has its two decimals, `9.90m`. What SQL works out
(`max(price)`) is a plain number or text on SQLite, which does not say what it is. A
`timestamp` reads as its database gives it, `2026-11-02T15:00:00` from PostgreSQL and
`2026-11-02 15:00:00` from the others: SQLite compares times as text, so keep to one form in a
column, and format a time before you show it. `{ raw: true }`, given to `db.open`,
`db.connect`, `database` or `db.switch`, gives each database's own forms, as before 0.9.7.

### SQLite

Built in, nothing to install: the database runs inside the server process, in a file
next to the program or in memory, with foreign keys on and WAL mode. It is SQLite 3.46,
with JSON and FTS5 full-text search, and without math functions (`sin`, `radians`).
Booleans are stored as `0` and `1`, and a column declared `boolean` reads them back as
`true` and `false`. Queries run under the interpreter's lock on the server's thread, stop
at `--max-compute`, and log a warning past 5 s. SQLite `attach` and `vacuum into` are confined
to the program's folder (and `--allow-path`) and cannot attach another tenant's database.
Several processes may share the file: readers do not wait, writers take turns, for up to 5
seconds before a write fails as a conflict.

### PostgreSQL

- Placeholders: `?`, `:name` with a map, or `$1`. The first two are translated, skipping
  quotes (`U&"..."` names too), comments (nested, as the server reads them) and `$$`
  strings; `?|`, `?&` and `@?` are operators.
- Values convert both ways: numbers, text, booleans, `json` and `jsonb` as maps and
  lists, arrays as lists, `numeric` as [decimals](#money) with their scale (an int
  when it has none), `money` as a decimal with its `lc_monetary` currency's decimals (no
  currency comes with it: `numeric(p, s)` and a currency column say more), `xid` and
  `xid8` as ints, `bit(n)` and `varbit` as their digits (`"00000101"`, kept at their
  length); `inet`, `cidr`, `macaddr`, `uuid`, `date`, `time`, `timetz`, `timestamptz`
  (ISO 8601, in UTC), `timestamp` (as stored, no zone), `interval` (PostgreSQL's own
  text) and `pg_lsn` as text. A BC date is ISO 8601's, `-0043-03-15` for 44 BC, and a
  `real` reads as the shortest float that prints the same (`0.1`). A type with no reader
  of its own (ranges, `hstore`, composites, `tsvector`) is its bytes in hex (`\x...`):
  cast it in the query (`r::text`). An array whose lower bound is not 1
  (`'[0:2]={1,2,3}'`) comes back as its text.
- JSON is read cell by cell: a whole number past an int is a decimal, past a decimal a
  float, so two large ids stay two; a value that cannot be read is an error value in
  its own cell, and the other cells read. A text given as a `json` or `jsonb` column's
  value is the JSON it holds, as MySQL's JSON column takes it: `json.stringify(m)`
  stores an object, not a string.
- Parameters are typed by the column, and those of other types are sent as text for
  PostgreSQL to convert. A float past `real`'s or `double precision`'s range is
  refused, and a value where nothing in the SQL says its type (`select greatest(?, ?)`)
  is sent as an `int8`, a `float8` or text, by what it is, so `greatest(10, 9)` is `10`
  as on the others.
- `last_id` is `null`: use `insert ... returning id` with `db.one`. `db.one` fetches the
  whole answer and keeps the first row, so write `limit 1`.
- Connections come from a pool, 8 unless the URL says `?pool_size=N`, and queries outside
  transactions share a second set, pipelined: plan for about twice `pool_size` per
  server. A query lets other requests run while it waits.
- A statement that would change the shared connection's session for later visitors
  (`set` without `local`, `set_config(..., false)`, `update pg_settings set setting =
  ...`) is refused outside a transaction, which resets its connection as it ends;
  `query_to_xml` and its kin (`cursor_to_xml`, `table_to_xml`, `schema_to_xml`,
  `database_to_xml`), `ts_stat` and `ts_rewrite`, which run SQL Quillo cannot read, run on
  a connection of their own, reset after them, as a `do` block does *(since 0.8.9: `update
  pg_settings` was not seen, and those functions ran on the shared connection)*.
- TLS is required for a server on another machine, with its certificate and name
  checked (`sslmode=verify-full`); on this machine it is used when the server offers it.
  A hosted database with a CA of its own (Amazon RDS, Cloud SQL) names it with
  `?sslrootcert=/path/ca.pem`. `?tls_min=1.3` holds the link to TLS 1.3 and
  `?post_quantum=require` to post-quantum key exchange *(since 0.9.4)*; under `--secure` a
  link is on TLS 1.3 unless its URL says `tls_min=1.2`. See [TLS to the database](#tls-to-the-database).

### MySQL and MariaDB

- Placeholders: `?`, or `:name` with a map (translated, skipping quotes, backticks and
  comments; `/*! */` and MariaDB's `/*M! */`, which the server runs, are read as SQL).
- Values convert both ways: numbers, text, `tinyint(1)` as booleans when it holds 0 or 1
  (another value is an int), `decimal` as decimals, `json` as maps and lists
  (MariaDB's too *(since 0.9.7; from 10.4.3 on)*), `BIT(n)` as its digits (`"00000101"`),
  which it takes back, dates and times as text (`2026-10-27 14:30:00`). An unsigned
  value or an id past 2^63 is a decimal (`9223372036854775808m`), and a `FLOAT` reads
  as the shortest float that prints the same. `last_id` is the new row's
  `auto_increment` id when one row was inserted, else `null`.
- `db.open` of a database that is not there is an error (`Unknown database 'shop'`), as
  on PostgreSQL, so a typo in a URL makes no empty database; a tenant's is made by the
  driver. A host may be an IPv6 address, `mysql://app@[::1]:3306/app`.
- A `||` joins text, as on the other two: on MariaDB, whose `||` is `or` by default, the
  driver sets `PIPES_AS_CONCAT` for SQL that has one, migrations and scripts too.
- A statement larger than the server's `max_allowed_packet`, its values included, is
  refused, saying so and how big it is.
- Connections come from the driver's pool, and a query lets other requests run while it
  waits. `pool_size` is PostgreSQL's: in a MySQL URL it stops the database from opening;
  the driver's own `pool_min` and `pool_max` set the pool. An idle connection is kept a
  minute, and `inactive_connection_ttl` (seconds) sets that *(since 0.8.9: the driver
  closed every connection handed back past ten idle ones, so a busy program opened
  thousands a second and ran out of ports)*.
- `use other` holds for the rest of its own `db.exec` (`use other; insert ...`) or for the
  transaction it is in, and the next statement is in the URL's database again. Alone and
  outside a transaction it is refused, as it would do nothing *(since 0.9.8: it stayed on
  that connection, and another request then asked the other database)*. For a second
  database, name it (`select * from other.t`) or open it with `db.connect`.
- A transaction waits up to 30 s for a connection when all of the pool's are in use,
  holding no thread meanwhile, then gets `` no MySQL connection free after 30 s: all the
  pool's are in use (`?pool_max=N` in the URL allows more) `` *(since 0.8.9: it waited on a
  thread with no limit, taking the threads other requests needed)*.
- TLS is required for a server on another machine, as for PostgreSQL; `?ssl_ca=` names a
  CA of its own, and `?tls_min=1.3` holds the link to TLS 1.3 *(since 0.9.4;
  `post_quantum=require` is refused here, as no server says which key exchange a link
  settled on)*.
- Both servers' drivers are built in. `cargo build --no-default-features` leaves them out,
  and `--features postgres` or `--features mysql` puts one back *(since 0.9.7; PostgreSQL's
  was always in before)*.

## Reference

| Function | Does |
|---|---|
| `db.open(target)` | Opens the program's database: a path, `:memory:`, a URL, a template with `{tenant}`, or a function of the tenant |
| `database name = target` | Declares a database by name, with these same functions |
| `db.switch(name, target)` | Moves a declared database to another target as the program runs |
| `db.connect(target)` | Opens another database, with these same functions |
| `db.query(sql, ...values)` | Every row, as a list of maps |
| `db.one(sql, ...values)` | The first row, or `null` |
| `db.exec(sql, ...values)` | `{ changes, last_id }` |
| `db.error_kind(e)` | `"unique"`, `"foreign_key"`, `"not_null"`, `"check"`, `"conflict"` or `null` |
| `db.transaction(f)` | Runs `f`; commits, or rolls back on failure, error value or early reply |
| `db.migrate(folder = "migrations")` | Applies the SQL files not yet applied, in name order |
| `table name: Record` | Declares a table whose rows are a record: `find`, `where`, `count`, `insert`, `update`, `delete` |
| `db.open(url, { replicas })` | Sends reads to replicas (also `db.connect`) |
| `db.shards([target, ...])` | Data split by key: `.on(key)`, `.all(sql, ...)`, `.migrate()`, `.count` |
| `db.atomic([db, ...], f)` | Runs `f` as one transaction over several databases |
| `db.system(target)` | Where Quillo keeps its own tables |
| `db.tenants()` | The tenants that have a database |
| `db.tenant_exists(name)` | Whether a tenant has a database, without making one |
| `sql_name(name)` | A table or column name, safe to put into SQL |
| `conn.sql_name(name)`, `db.sql_name(name)` | The same, quoted for that database |
| `sql_param(name)` | A `:name` placeholder, safe to put into SQL |
| `join_on(rows, others, key, other_key, as)` | Each row with its first match from another list of rows |

A function declared with effects may use the database only if `db` is among them: one
declared `with http` cannot query, on `db` or on a connection, and `quillo check` says so
before the program runs.
Functions without `with` may do anything.

## What it does not do

- **Other databases.** SQLite, PostgreSQL, MySQL and MariaDB only; any other text given
  to `db.open` is taken for a SQLite file. Redis, MongoDB, SQL Server and the rest come
  in through [Rust](#other-stores).
- **An ORM or a query builder.** SQL with parameters; [records](#records)
  check the shape of what comes back.
- **Bytes.** There is no bytes value: a BLOB comes back as text, `bytea` as hex. Keep
  files on disk, or base64 text. `files()` and `quillo serve` never send a SQLite file,
  whatever its name; `file("app.db")` sends one on purpose.
- **Streaming, `COPY`, `LISTEN`/`NOTIFY`.** Page with `limit`; insert many rows with
  `values (?, ?), (?, ?)`; use `publish` for notifications.
- **Per-query time limits, read-only connections, encryption at rest.** With `--max-compute`,
  long SQLite statements are interrupted and answered as a 500; for PostgreSQL or MySQL,
  use the database server's settings (`statement_timeout`, a read-only role, the disk's
  encryption). A Quillo built with `--features sqlcipher` encrypts a SQLite file:
  `db.open(path, { passphrase: env("DB_PASSPHRASE") })` *(since 0.9.10)*. Released builds do not.

The [reference](#standard-library-database) has the rest: parameters and their
traps, type conversions in full, pools and connections, tenants' schemas.
