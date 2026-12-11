# Study: cutting Quillo's runtime memory in half, safely

Date: 2026-12-03

| | |
|---|---|
| App | None: a study of the user's request of 2026-12-03, "make a study on how we can reduce the runtime memory by half safely". |
| Quillo | `quillo 0.8.23 (af1a85c, 2026-12-02)`, the release binary at `target/release/quillo` (mimalloc v2, `libmimalloc-sys 0.1.49`), macOS arm64, 10 cores, 16 GB. |
| Model | Claude (Opus 5.5, `claude-opus-5-5`). |
| Tested with | `/usr/bin/time -l` (peak footprint) on the 20 cases of `bench/vs-python/run.py` against `python3`; a server program under `wrk` (64 and 512 connections), read with `footprint(1)` on its PID; `lldb` on a sleeping deep recursion for native frame sizes. Read: `src/value.rs`, `src/alloc.rs`, `src/stack.rs`, `src/httpd.rs`, `src/re.rs`, `src/interp.rs`, indexmap 2.14.2 `src/inner.rs`. |

Report only: no source, `feedback/INDEX.md` or `feedback/repros/` changed. Q-range Q-1700..Q-1729
agreed with the sessions writing FEEDBACK107 (Q-1576..Q-1599) and FEEDBACK108 (Q-1600..Q-1699).

## The short answer

**Halving is reachable on every case measured, without a language change, in four steps that each
stand alone and each have a measurable guard.** The memory goes to five places, in this order of
size:

1. **Stacks kept after a deep request** (Q-1700, Q-1701): a server that served 256 concurrent
   requests 3,000 calls deep **holds 2.9 GB afterwards, for good**, from a 5 MB start. Each Quillo
   call takes 3.9 KB of native stack, and the spare-stack pools keep every page that was touched.
2. **Allocator retention after a burst** (Q-1702): after 512 connections the server holds 37 MB
   that it has already freed; it gets back to 6 MB only if mimalloc is told to give memory back.
3. **The 32-byte `Value`** (Q-1703): every list item, variable and map value is 32 bytes, and 16
   would hold all of them. 5M ints take 157 MB, where 80 MB would do.
4. **Maps** (Q-1704 to Q-1706): a 4-field row costs about 660 B, twice Python's dict. The map
   reserves 7 entries for 4, its keys are 24 bytes, it carries a hash index that a 4-field map does
   not need, and every row repeats its keys.
5. **Short strings and regex temporaries** (Q-1707, Q-1708): a word costs 64 B, and `re.split`
   over 1.2M words peaks at 204 MB (Python: 94 MB).

What is **not** the problem: idle memory (5 MB footprint, 7 threads), the binary (14 MB RSS is
mostly the 34 MB binary's shared, clean pages) and the caches, which all have byte limits
(`livecache` 64 MB, `HELD_OUTPUT` 4 MB, ...).

"Safely" here means: no change to what a program means, no change that slows Quillo (the rule of
2026-11-09: measure old against new binaries, with the numbers in the commit), and `--max-memory`
still counts what a visitor makes at what it really costs (its constants `ITEM_BYTES`,
`ENTRY_BYTES`, `MAP_HEAD`, `TEXT_HEAD` in `src/value.rs` follow every layout change). One option
that looked free was measured and rejected: `MIMALLOC_PURGE_DELAY=0` returns the memory at once
but costs **10 to 20%** of requests a second on the JSON and page routes (Q-1702).

## What was measured

### Scripts: peak footprint against Python

Peak memory footprint (MB), the same programs as `bench/vs-python`, each run once.

| Case | Quillo | Python | What the memory is |
|---|---:|---:|---|
| empty program | 4.4 | 13.3 | baseline |
| sum list (5M ints) | 157.1 | 204.7 | 5M × 32 B values |
| sieve (2M bools) | 65.7 | 28.7 | 2M × 32 B; Python stores 8 B pointers to shared `True`/`False` |
| append, pipe (1M) | 66.9 | 53.7 | 32 MB list plus the copy as it doubles |
| grid writes (1000×1000) | 35.7 | 21.4 | 1M × 32 B |
| group json (300k rows) | 236.8 | 160.9 | about 660 B a row (below) |
| word frequency (1.2M words) | 204.0 | 94.5 | `re.split` temporaries (Q-1708) |
| map of lists, histogram, loops, `fib` | 4.4 to 8.3 | 13.4 to 22.3 | already below Python |

Programs written for this study (`quillo run --no-check`, peak footprint):

| Program | Quillo | Per item |
|---|---:|---:|
| `range(0, 1000000)` | 35.0 MB | 32 B an int |
| 1M strings `"w" + str(i % 5000)` | 96.3 MB | about 60 B a string, after the 32 MB `range` it maps |
| 300k rows `{ id, a, b, c }` (ints) | 202.7 MB | **660 B a row** |
| 300k rows of 8 int fields | 355.7 MB | 1,170 B a row |
| 300k rows `{ id, region, total, name }` | 221.1 MB | 720 B a row; Python: 112 MB in all (about 330 B) |

### The server

`main.qwe` with `/hello` (text), `/json` (1,000 rows), `/page` (300 `<li>`). Footprint is the
dirty memory the OS charges the process.

| State | Footprint |
|---|---:|
| idle | 5.2 MB |
| after `/hello`, `/json`, `/page` at 64 connections | 9.9 MB |
| after `/json` at 512 connections | 36 MB |
| 5 s later, no traffic | **37 MB** (kept) |
| the same, `MIMALLOC_PURGE_DELAY=0` | 6.0 MB |
| after 256 concurrent requests that `sleep(50)` 3,000 calls deep | **2,883 MB** (kept) |
| after 256 concurrent requests that sleep, then go 3,000 deep | 25 MB |
| after 256 concurrent requests 3,000 deep with no wait | 5.6 MB |

Requests a second, `wrk -t4 -c64 -d6s`, two rounds each:

| mimalloc purge delay | `/hello` | `/json` | `/page` |
|---|---:|---:|---:|
| default (10 ms, lazy) | 227k, 239k | 2,978, 2,906 | 9,584, 9,411 |
| `0` | 228k, 229k | 2,613, 2,722 (−9%) | 7,778, 7,230 (−21%) |
| `100` | 226k, 222k | 2,872, 2,932 | 9,560, 9,539 |

A delay of 100 ms costs nothing, but gives nothing back either: after 2 s quiet, and after one more
request, the footprint stays at 36 MB with 100 ms, 1,000 ms and the default. mimalloc purges a
thread's freed pages only when that thread allocates or frees again, and an event loop with no
requests does neither.

### Native stack per Quillo call

`lldb` on `d(50)` sleeping at the bottom (`if n == 0 { sleep(..) ; return 0 }; return 1 + d(n - 1)`),
interpreter thread, stack-pointer differences between frames. The same 8 frames repeat for every
Quillo call:

| Frame (as the stripped binary names it) | Bytes |
|---|---:|
| `Interp::eval` | 704 |
| `Interp::eval` (inner) | 416 |
| `Interp::run_stmt` | 416 |
| unnamed `…72086c` (the statement list) | 432 |
| unnamed `…660100` | 272 |
| unnamed `…14a6bc` | 688 |
| `Interp::call` | 272 |
| unnamed `…723e9c` (the call expression) | 688 |
| **per Quillo call** | **3,888** |

That matches the scripts: with `sleep(0)` at the bottom (so nothing is compiled by the JIT), the
footprint is 4.8 MB at 100 calls deep, 8.3 MB at 1,000, 16.1 MB at 3,000 and 39.3 MB at 9,000:
**3.8 KB a level** (3.2 KB for the tail `? :` form). A function that the JIT compiles (`deep(n)`
with no builtin call) takes almost none, so the cost is the tree-walker's frames.

## New issues

### Q-1700. A spare request stack keeps every page a deep request touched, for good

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | scale test, `footprint` | 2 |

Each request runs in a coroutine with a 16 MB stack (`httpd.rs`, `STACK`), mapped and touched only
as needed. When it ends, the stack goes to a spare pool of up to 256 per event loop
(`SPARE_STACKS`; children: 1,024 of 512 KB, `SPARE_CHILD_STACKS`), as it is, with every page it
dirtied ([src/httpd.rs:2061](src/httpd.rs#L2061)). Coroutines pile up only when requests wait
(a database, `fetch`, `sleep`), so a pool fills with whatever depth the waiting requests reached:

```quillo
fn deepwait(n) {
    if n == 0 {
        sleep(50)
        return 0
    }
    return 1 + deepwait(n - 1)
}
route GET /deepwait = str(deepwait(3000))
```

`wrk -c256` on it for 4 s: footprint 5 MB → **2,883 MB**, and still 2,730 MB after more traffic
to `/hello`. The ceiling is 256 × 16 MB = 4 GB a loop, plus the children's 512 MB. A
recursive component render or tree walk that reads the database at its leaves is the ordinary
form of this.

| Impact | |
|---|---|
| **Functionality** | No change: the answers are right. |
| **User** | No change until the host runs short of memory; then the server is killed by the OOM killer, or swaps, and every visitor waits. |
| **Requests** | Memory taken by one burst is never returned: 11 MB per spare stack at 3,000 deep. |
| **Security** | A visitor who finds a deep path that waits can make the server keep gigabytes with a few hundred requests (no `--max-memory` counts stacks). Denial of service, not data. |

**Suggestion:** when a stack goes back to a pool, give its deep part back to the OS when it was
used deeply: `madvise(MADV_DONTNEED)` on Linux, `MADV_FREE_REUSABLE` on macOS, for everything
below the top 256 KB. To keep the hello path free of a system call, decide by the request's call
depth high-water mark (the interpreter counts `depth` for its `MAX_DEPTH` of 10,000,
[src/interp.rs:664](src/interp.rs#L664); a high-water mark beside it is one compare a call): only a request that went deeper than about 64 calls
pays the `madvise`. The same for the `maybe_grow` pieces, which are freed already, and for worker
threads (`WORKER_STACK`, 16 MB) after a deep job. Guard: a test that runs the route above at 64
connections and checks the footprint returns under a fixed multiple of idle (a ratio, not absolute
MB, as CI is slower and the memory rule for tests says).

### Q-1701. One Quillo call takes 3.9 KB of native stack, in eight Rust frames

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory, speed) | `lldb` frame sizes, script footprint by depth | 3 |

Measured above: 3,888 B a call for `if … return …; return 1 + f(n - 1)`, 3.2 KB for the `? :` form.
A Quillo program 10,000 calls deep (the limit) takes 38 MB of stack. The frames are large because
`eval`, `run_stmt` and the call path are big `match`es: LLVM gives a function one frame big enough
for its largest arm's locals, so the common arm pays for the rarest. Python, for comparison, keeps
a frame on the heap at about 0.5 KB.

| Impact | |
|---|---|
| **Functionality** | No change. |
| **User** | No change, beyond the memory. |
| **Requests** | Every waiting request's stack is about 3.9 KB × its depth; with Q-1700 fixed, that is what the pools hold while requests wait. Large frames also spill more to memory, so they cost some speed. |
| **Security** | No change (the depth limit stays). |

**Suggestion:** bring a call under 1.9 KB without changing the evaluator's shape: move the rare
arms of `eval`, `run_stmt` and the call expression into `#[inline(never)]` functions (their locals
then live only while they run), and `Box` the large locals that only error paths need (error
messages, `Place`s, the values an error carries). Which frames hold what has to be read from an
unstripped build (`strip = false` in a scratch profile, or `-Z emit-stack-sizes`); the stripped
release binary names only `eval`, `run_stmt` and `call`. Guard: a test that measures the stack pointer at depth 100
and depth 1,100 inside one program (a builtin made for tests, or `stack::remaining` behind
`QUILLO_TEST`) and fails above 2,048 B a level. Measure with `bench/cyc.py` and `hbench`: outlining
cold arms usually speeds up a tree-walker, and the speed rule decides.

### Q-1702. After a burst, a server keeps the memory it has freed: 37 MB where 6 MB is live

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | `footprint` with mimalloc options | 3 |

512 connections on `/json` for 4 s: footprint 36 MB, still 37 MB 5 s later. With
`MIMALLOC_PURGE_DELAY=0` the same run settles at 6.0 MB, so 31 MB is freed memory mimalloc
keeps. mimalloc v2 purges a thread's free pages only when that thread next calls into it, and an
idle event loop does not. Purging at once costs 9% (`/json`) and 21% (`/page`) of requests a
second; a 100 ms delay costs nothing but releases nothing while the loop is idle.

| Impact | |
|---|---|
| **Functionality** | No change. |
| **User** | No change. |
| **Requests** | The process holds its busiest moment's memory: on a shared VPS (quillolang.org runs beside Limer and the playground sandboxes) that is room the others cannot use. |
| **Security** | No change. |

**Suggestion:** give the memory back where it costs nothing: when an event loop's poll times out
with no request in progress (it already wakes for timers), and it has served requests since its
last collect, call `mi_collect(false)` on that thread (in `libmimalloc-sys` with the `extended`
feature already on). Same for a worker thread before it parks. No allocation call gets slower, as
nothing changes on the request path. Guard: the 512-connection run above, then 2 s quiet,
footprint within 2× idle.

### Q-1703. A `Value` is 32 bytes; 16 holds every kind of value

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | reading `src/value.rs`, `sum list` at 31.4 B an item | 1 |

`Value` ([src/value.rs:165](src/value.rs#L165)) is 32 bytes because of two variants:
`Builtin(&'static str, BuiltinFn)` (24 B of payload) and the fat `Arc<str>` of `Str`, `Html` and
`Css` (16 B). Everything else fits in 15 bytes beside a 1-byte tag: `Int`, `Float`, the `Arc`s,
`Err(Arc<Inner>, bool, Place)` (8 + 1 + 4), and `Dec` if its four fields (`u64`, `u32`, `u8`,
`bool`) are the variant's own instead of a 16-byte struct. With:

- `Builtin(&'static BuiltinDef)`, a static `{ name, f }` per builtin (they are made with literal
  names already: `Value::Builtin("re.split", split)`),
- `Str`/`Html`/`Css` holding a thin pointer to one allocation that keeps the length in its header
  (a `ThinStr` that derefs to `str`, so most of the 571 `Str(` sites read the same),
- `Dec(lo, hi, scale, neg)` as variant fields,

`Value` is 16 bytes, checked by `const _: () = assert!(size_of::<Value>() == 16);`.

Every list item, map value, scope slot and argument halves. Measured cases this halves: `sum list`
157 → about 80 MB, sieve 66 → 33 MB, grid 36 → 18 MB, `range(0, 1000000)` 31 → 16 MB of items.

| Impact | |
|---|---|
| **Functionality** | No change: the same values, laid out smaller. |
| **User** | No change (programs, errors and output are the same). |
| **Requests** | Every request that builds lists, rows or HTML touches half as much memory for its values; the JIT reads list slots through `size_of::<Value>()` ([src/jitloop.rs:1370](src/jitloop.rs#L1370)) and its tag mapping (`tag`/`of_tag`) must be checked against the new layout. |
| **Security** | `--max-memory` counts values with `ITEM_BYTES = size_of::<Value>()`, so it follows; the text head (`TEXT_HEAD`, 16) becomes the thin header's size. A count that stayed too high would refuse programs; one too low would let a visitor's JSON exceed the limit. The layout test above, and the existing `--max-memory` tests, keep both honest. |

**Suggestion:** do it in three slices, each benchmarked old against new (`bench/cyc.py`, `hbench`,
vs-python, the server benches), each its own commit: (1) `Builtin` to one pointer, the smallest
change, which alone does not shrink `Value`; (2) `Dec` fields into the variant; (3) the thin string,
which is the wide one. A thin string costs one load more to read a length; that is the slice to
measure hardest (the `s[i]` and `while over a text` cases, Fortunes).

### Q-1704. A map is built with no size, so a 4-field row reserves 7 entries

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | reading `eval_map`, the JSON visitor and indexmap's `reserve_entries` | 1 |

A map literal starts empty and grows ([src/interp.rs:5336](src/interp.rs#L5336):
`let mut m = Map::new(); for (k, x) in entries { … m.insert(k.into(), v) }`), and so does a JSON
object (`visit_map`, [src/value.rs:2335](src/value.rs#L2335)). indexmap grows its entries to the
index's capacity (`reserve_entries`, indexmap 2.14.2 `src/inner.rs:484`): the 4th insert takes the
index to 7 and the entries to 7, so a 4-field row reserves 7 × 64 B = 448 B for 256 B of entries.
The measured 660 B a row is this, the `Arc<Map>` (96 B), the index (96 B) and the list slot (32 B).

| Impact | |
|---|---|
| **Functionality** | No change. |
| **User** | No change. |
| **Requests** | About 190 B less a row (29%) for every literal row a page builds and every JSON object a request body or `json.parse` makes. Database rows already use `with_capacity_and_hasher(n)` (`src/db.rs`) and are not affected. |
| **Security** | `--max-memory`'s JSON count already charges a map by its capacity (`grown`/`settle`), so it charges less, truly. |

**Suggestion:** `Map::with_capacity(entries.len())` in `eval_map`. For JSON, collect a map's
pairs into a reused `SmallVec<[(Key, Value); 8]>` and build the `Map` at its exact size at the end
(serde_json gives no size hint). Two small changes, one commit, benchmarked on `group json`.

### Q-1705. A small map pays 24-byte keys, a hash index and a `RandomState` it does not need

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | reading `Key` and `Map` | 1 |

Each entry is a hash (8 B), a `Key` (24 B: `Short(u8, [u8; 22])` or an `Arc<str>`) and a
`Value` (32 B): 64 B. Each map has an index table (8 buckets of 8 B plus control bytes: 96 B for
1 to 7 entries) and a std `RandomState` (16 B), in an `Arc<Map>` of 96 B. For the 2 to 8 fields
of a typical row, a linear scan over the keys finds a field as fast as SipHash does, and needs no
index or hasher.

| Impact | |
|---|---|
| **Functionality** | No change, if insertion order, lookup and equality stay as they are. |
| **User** | No change. |
| **Requests** | With Q-1703 and a 16-byte key (14 inline bytes, or a pointer for longer keys), an entry is 32 B where it was 64 B; without the index and hasher a 4-field row's map is about 16 + 24 + 4 × 32 = 168 B where it is about 470 B after Q-1704. |
| **Security** | The index is what protects a large map from hash flooding; a map past 8 entries must keep it (and its random keys). A visitor's JSON object with 10,000 keys gets the hashed form, as today. |

**Suggestion:** make `Map` two-form: up to 8 entries a plain `Vec<(Key, Value)>` searched in
order, more an `IndexMap` as now, switched once at the 9th insert. `Map` already wraps `IndexMap`
and has its own `insert`; the work is in the code that reaches `IndexMap` through its `Deref`
(entry API, `get_index`, `swap_remove`), which has to go through `Map`'s own methods. Bigger than
Q-1704, and safe to do after Q-1703. Measure field reads (`field read` case, Fortunes, the
`page` route), as they are the hot path.

### Q-1706. Rows of the same shape each carry their own keys

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | reading `Map::made_as`, the 300k-row cases | 1 |

300k rows of `{ id, region, total, name }` store the four keys 300k times. JavaScript engines
(hidden classes) and Python (key-sharing dicts, PEP 412) store a shape once, and each object holds
only its values. Quillo already marks a map with the record type that made it (`Map::mark`,
FEEDBACK75 Q-1122), so a shape is half there. A row as `{ shape: Arc<Shape>, values: [Value] }` is
about 16 + 8 + 4 × 16 = 88 B for four fields, against 660 B today and about 330 B in Python. A
database result, a JSON array of objects and a `map` that returns a literal all make rows of one
shape.

| Impact | |
|---|---|
| **Functionality** | No change in meaning: a map stays a map. Adding a key to a shaped row turns it into an ordinary map (as V8 does). |
| **User** | No change, beyond the memory: a 100k-row report would fit where it does not now. |
| **Requests** | The largest saving here for data-heavy pages: about 7× on rows. Each field read checks the shape's key list instead of hashing; that has to be measured. |
| **Security** | No change, if a shape is only shared inside one process and never from a visitor's choice of key order alone (a JSON object's keys make a shape only when it matches one already made). |

This is the one change here that is a design choice, so it is a question below.

### Q-1707. Every short string is a separate 32-byte allocation behind a 32-byte value

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | 1M strings at about 60 B each | 1 |

`Str(Arc<str>)` always allocates: `"w42"` is a 32-byte block (16 B of counts, 3 B of text, rounded
to mimalloc's bin) and a 32-byte `Value`. Words, ids, names, region codes and JSON fields are
mostly under 15 bytes. With Q-1703's 16-byte `Value`, a string of up to 14 bytes fits in the value
itself (tag, length, 14 bytes): 16 B where it is 64 B now, and no allocation or atomic count.

| Impact | |
|---|---|
| **Functionality** | No change. |
| **User** | No change. |
| **Requests** | Fewer allocations for every short string a request makes (headers read as values, query fields, row text). Cloning a short string copies 16 B instead of an atomic increment. |
| **Security** | No change; `--max-memory` charges an inline string 0 extra bytes, which is the truth. |

**Suggestion:** after Q-1703, an inline form for `Str` only (not `Html` or `Css`, which are long).
Code reads a string through one accessor that gives `&str`; the sites that need an `Arc<str>` to
keep (caches, keys) ask for one. Measure `word frequency`, `string +=`, `s[i]` and Fortunes.

### Q-1708. `re.split` and `re.find_all` hold a record of every match before making the list

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | `word frequency` at 204 MB (Python 94 MB) | 1 |

`re.split` ([src/re.rs:2697](src/re.rs#L2697)) collects every match into a `Vec<Found>` (40 B
each: start, end and an empty `groups` vector), then pushes the parts into a `Vec::new()` that grows
by doubling. For 1.2M words: about 48 MB of `Found` (96 MB while it doubles), then the 38 MB list,
while the text and its lowercase copy (7 MB each) are alive. `re.find_all` (line 2557) does the
same.

| Impact | |
|---|---|
| **Functionality** | No change. |
| **User** | No change. |
| **Requests** | A request that splits a large body peaks at about 2.5× what its answer needs. |
| **Security** | The `--max-memory` charge (`making`) is asked before the list but not for the `Found`s, so the real peak is above what was charged. Counting it right closes that gap. |

**Suggestion:** without a `groups` request, keep only `(start, end)` (16 B, not 40 B), and build
the list at `found.len() + 1` with `Vec::with_capacity`. Better, for `re.split` with no groups,
push each part as the match is found, under the same `most` and compute guards. About 100 MB less
on `word frequency`, which then sits near Python's.

### Q-1709. `range(a, b)` makes the whole list

| Kind | Detected by | Attempts |
|---|---|---|
| limitation (memory) | `sum list` 157 MB, `range(0, 1000000)` 35 MB | 1 |

`range(0, 5000000)` is a list of 5M values (157 MB today, 80 MB after Q-1703). `for i in 0..n`
does not make one (measured: 4.7 MB over 5M), but `range(...) | map(...)`, `| filter(...)`, `sum(range(...))` do. Python's
`range` is lazy and its `sum(x for x in range(n))` makes no list.

| Impact | |
|---|---|
| **Functionality** | A lazy range would read as a list everywhere a list is read (`len`, `xs[i]`, `for`, pipes), so no program changes meaning; a range that is changed (`set`, `push`) is made into a list then. |
| **User** | No change. |
| **Requests** | Pages that build a numbered list (`range(1, pages + 1) | map(...)`) skip the intermediate list. |
| **Security** | No change; the `large_range` charge ([src/interp.rs:3126](src/interp.rs#L3126)) applies when it is made into a list. |

A second representation of a list touches every list builtin, so it is a question below, and
last in the order.

### Q-1710. A connection's function taken as a value runs on the default database

| Kind | Detected by | Attempts |
|---|---|---|
| bug (correctness, data) | review of slice L2b (Q-1703), 2026-12-05; also on 0.8.23 | 1 |

`let ex = c2.exec` then `ex("insert into u …")` runs the statement on the program's default
database, not on the connection `c2`, with or without `quillo.confirmed`. With no default database it
fails with `no such table: u`; in a program that has called `db.open(...)` it writes to that file.
Calling `c2.exec(...)` directly is right; only the function taken out as a value loses its connection.

| Impact | |
|---|---|
| **Functionality** | A statement meant for one connection runs on another. |
| **User** | Rows silently land in, or are read from, the wrong database. |
| **Requests** | No change. |
| **Security** | A write meant for one database (or tenant) can reach another. |

**Fix (user, 2026-12-05: in this batch):** a connection's member taken as a value stays bound to its
connection (`exec`, `query`, `one` and the rest), the same way a direct call is; held runs
(`quillo.confirmed`) and tenants included.

## Projected effect

These estimates are from the layouts above; each slice must measure its own effect.

| Case | Now | After Q-1700 to Q-1704 | After all |
|---|---:|---:|---:|
| server after a deep, waiting burst (256 × 3,000) | 2,883 MB | under 60 MB | under 40 MB (Q-1701) |
| server 5 s after 512 connections | 37 MB | about 6 MB | about 6 MB |
| 5M ints (`sum list`) | 157 MB | about 80 MB | about 0 with a lazy range (Q-1709) |
| 2M bools (sieve) | 66 MB | about 33 MB | about 33 MB |
| 300k 4-field rows | 203 MB | about 140 MB | about 30 to 55 MB (Q-1705, Q-1706) |
| `group json` | 237 MB | about 170 MB | about 60 MB |
| 1.2M words (`word frequency`) | 204 MB | about 100 MB (with Q-1708) | about 50 MB (Q-1707) |

Q-1700 to Q-1704 together halve every measured case except rows. Rows halve with Q-1705, and
Q-1706 takes them below Python.

## The order, and how each step stays safe

| Step | Issues | Size of the change | Risk |
|---|---|---|---|
| 1 | Q-1702 `mi_collect` when idle, Q-1704 sized maps, Q-1708 regex temporaries | small, local | very low: no layout change |
| 2 | Q-1700 stacks given back after deep requests | small, `httpd.rs` and the stack pools | low: one `madvise` on a stack not in use |
| 3 | Q-1703 16-byte `Value` (three slices) | wide, mechanical | medium: the JIT's layout and `--max-memory` constants |
| 4 | Q-1701 smaller frames | medium, the evaluator | low in meaning, needs the speed benches |
| 5 | Q-1705 small maps, Q-1707 inline strings | medium | medium: hot read paths |
| 6 | Q-1706 shapes, Q-1709 lazy range | large | needs the user's decision |

For every step, before it merges:

- **A layout or memory guard in the tests**, as a ratio or a size, never seconds or absolute MB
  (CI is about 100× slower): `size_of::<Value>() == 16`, bytes a level under 2,048, footprint
  after a burst within 2× idle, bytes a row under a stated figure, from mimalloc's own count of
  allocated bytes (`mi_process_info`) before and after making 10k rows.
- **The speed rule**: old against new on `bench/cyc.py` (cycles a request), `hbench`, vs-python
  and the server benches against Bun; any loss stops the slice.
- **`--max-memory` still exact**: the existing `--max-memory` tests, plus one per layout change
  that makes the visitor JSON and lists at the limit and checks they are refused at the same
  point.
- **Coverage**: Rust 99% and `runtime.js` untouched (nothing here is browser side).

## Questions

### Shapes for rows (Q-1706)

**Rows of one shape could share their keys, which would take a 4-field row from 660 B to about
90 B.** It happens on every page that lists database rows or JSON: 300k rows take 203 MB today.

| | Shapes |
|---|---|
| **Functionality** | No change in meaning; a row given a new key becomes a plain map. |
| **User** | Reports and exports of 100k+ rows fit in a small VPS. |
| **Requests** | Rows a page builds cost about 7× less; field reads check a shared key list instead of hashing (to be measured). |
| **Security** | No change, if shapes are only made from the program's own record types, database columns and a JSON object that matches one already made. |

What today's form has that shapes lose: one representation, so every map builtin has one path.

**My recommendation:** do steps 1 to 5 first (they halve memory on their own), then build shapes
only for database rows and record types, where the shape is known before the first row.

Do you want shapes studied as a follow-up after steps 1 to 5? If not, Q-1706 stays open as a
limitation, and rows end at about 170 B (Q-1704 + Q-1705).

**Decided (user, 2026-12-03):** a follow-up study of shapes after steps 1 to 5 are built.

### A lazy `range` (Q-1709)

**`range(0, n)` could be a value that only knows its ends and makes the list when changed.** It
happens in `range(...) | map(...)` and `sum(range(...))`: 5M ints take 157 MB.

| | Lazy range |
|---|---|
| **Functionality** | No change in meaning; a second list form inside the runtime. |
| **User** | No change. |
| **Requests** | Pages that number things skip one list. |
| **Security** | No change. |

What today's form has that this loses: every list is a `Vec`, so every builtin and the JIT read
one form.

**My recommendation:** not now. After Q-1703 a range costs half, and the cases that matter are
better served by the pipe builtins recognising a `range` argument (`map`, `filter`, `sum` over
`range(a, b)`), which needs no new value kind.

Should Q-1709 be closed as "won't do: pipe builtins read a range argument instead"? If not, I
leave it open as a limitation.

**Decided (user, 2026-12-03):** no lazy range value; `map`, `filter` and `sum` read a `range(a, b)`
argument without making the list. Q-1709 is closed as a value kind and moves into step 5.

## Decided next (user, 2026-12-03)

Build steps 1 and 2 now: Q-1702 (`mi_collect` on an idle thread), Q-1704 (maps made at their
size), Q-1708 (regex temporaries), then Q-1700 (deep stacks given back). Steps 3 to 5 after, then
the shapes study.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| idle server | 5.2 MB footprint, 7 threads |
| 256 concurrent requests 3,000 deep with no wait (`/deep`, compiled by the JIT) | footprint 5.6 MB: one stack reused, frames small |
| a request that waits first and then goes deep | 25 MB after 256 at once (measured; why it stays this low was not traced) |
| `for i in 0..n` over 5M | 4.7 MB: no list is made |
| purge delay 0 with `MIMALLOC_ARENA_EAGER_COMMIT=0` and large OS pages off | RSS 22 MB against 44 MB after the burst, footprint the same as purge delay 0 alone: RSS only |
| caches (`livecache`, held output, page topics) | each has a byte limit (64 MB, 4 MB, ...) |
| scripts with no data (`fib`, loops, `return`) | 4.4 to 4.7 MB, below Python's 13.4 MB |
