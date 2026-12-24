# Study: rows that share their keys

| | |
|---|---|
| App | None: the follow-up study of FEEDBACK109's Q-1706 that the user asked for on 2026-12-03 |
| Quillo | 0.9.11 (db13485f) |
| Model | Claude Opus 5.6 |
| Tested with | A prototype in a scratch folder, and 0.9.11 built the same way, on macOS (ARM): peak footprint and instructions of 10 programs that hold 300,000 rows, 12 short programs that read, copy and write maps, and six routes in process. The unit tests and three test files ran on the prototype |
| Built | 2026-12-24 on branch `shared-keys`, all three sources: see [As built](#as-built) |
| Q-range | None used: this is about Q-1706. The next free one is still Q-2300 |

## As built

The user chose A on 2026-12-24: all three sources, merged only if ordinary pages stay level. They do.

Instructions a request, 0.9.11 with FEEDBACK136's smaller build against the same with shared keys,
both built alike with the release's settings:

| Page | macOS (ARM) | Linux (x86_64), in process | Linux, over HTTP |
|---|---|---|---|
| `/text` | −0.1% | −0.2% | −0.4% |
| `/json` | 0.0% | −0.1% | −0.3% |
| `/fortunes` | −0.1% | +0.2% | 0.0% |
| `/db` | 0.0% | −0.1% | +0.1% |
| `/compute` | 0.0% | 0.0% | 0.0% |
| `/mine` (reads a cookie) | +0.3% | +0.3% | +0.2% |

The cycles are the same within the noise: over 80 rounds on macOS the medians are within 1.3% of the
old build's, where a copy of the old build is within 0.9% of it.

| 300,000 rows | Before | After | Memory | Instructions |
|---|---|---|---|---|
| A literal of 4 whole numbers | 80.7 MB | 51.6 MB | −36% | −14% |
| A literal of 8 | 129.4 MB | 70.1 MB | −46% | −25% |
| A literal of 12 | 298.8 MB | 90.4 MB | −70% | −50% |
| `{ id, region, total, name }`, one text made for each | 90.3 MB | 61.2 MB | −32% | −10% |
| A record type, `Row({ … })` | 80.7 MB | 51.6 MB | −36% | −6% |
| Four columns from SQLite | 101.7 MB | 69.4 MB | −32% | −8% |
| The same four fields from `json.parse` | 121.2 MB | 98.7 MB | −19% | −6% |

Rows from PostgreSQL: a query of 1 to 16 rows is level (+0.1 to +0.4%), one of 17 takes 2.9% fewer
instructions, one of 500 takes 10% fewer.

**What still costs more:** a loop that does nothing but `r = set(r, "a", r.a + 1)` takes 2.5% more
instructions, a call for each write; one that only reads two fields of a row, 0.9% more. Reading a row
of 12 fields takes 14% fewer, `{ ...r, a: n }` 8% fewer.

**What changed since the prototype**

- Records, PostgreSQL and MySQL rows share their keys too.
- A visitor's JSON rows are counted under `--max-memory`, at what they now take.
- A literal's keys are kept for as long as the program runs, and no request counts their holders. A
  script given to `run_script` may be a visitor's, so nothing of it is kept: its maps have keys of
  their own.
- A map is still asked one question first, "is it a small one", as before. Told from three forms at
  once, every map of a page took a few instructions more.
- The keys of a wide row are searched in order (up to 16) or by halves, not in a hash table. A second
  kind of table of keys made the compiler turn the hashing in every page's own maps into a call:
  `/mine` took 2.2% more instructions on Linux, and none on macOS showed it.

## The short answer

This is the study as it was written, before the build.

**Sharing keys cuts the peak memory of programs that hold 300,000 rows by 19% to 69%, and makes
most of them do less work. Ordinary pages gain nothing, and the prototype still costs them 0.1 to 1% more
instructions.** I recommend building it, and merging it only if that cost is gone.

| 300,000 rows | 0.9.11 | Keys shared | Memory | Instructions to make them |
|---|---|---|---|---|
| A literal of 4 whole numbers | 81.0 MB | 52.0 MB | −36% | −10% |
| A literal of 8 | 129.7 MB | 70.5 MB | −46% | −21% |
| A literal of 12 | 295.2 MB | 90.8 MB | −69% | −50% |
| `{ id, region, total, name }`, one text made for each | 90.6 MB | 61.7 MB | −32% | −7% |
| The same four columns read from SQLite | 102.0 MB | 69.7 MB | −32% | −6% |
| The same four fields from `json.parse` | 121.5 MB | 99.0 MB | −19% | +1% |
| Made by a record type, `Row({ … })` | 81.0 MB | 81.1 MB | none | −2% |

The JSON figure includes the text that was parsed. The prototype does not share the keys of record
types, nor of PostgreSQL and MySQL rows. Both could be.

Q-1706 was written when a row of four fields took about 660 bytes. FEEDBACK109's other steps have
since brought the map itself to 208 bytes; shared keys bring it to 112.

## Seen again

### Q-1706. Rows of the same shape each carry their own keys

| Kind | Detected by | Attempts |
|---|---|---|
| perf (memory) | the prototype, measured against 0.9.11 | 5 builds |

```quillo
let rows = range(0, 300000) | map((i) => { id: i, a: i, b: i, c: i })
```

Every one of these rows holds its own copy of `id`, `a`, `b` and `c`. In the prototype the four keys
are held once, and a row is a pointer to them and its four values. A key that is not there yet turns
the row back into an ordinary map, so a program cannot tell the two apart: the answers, and the order
of the keys, were the same in every program tried.

**Where a row starts to share**

| Source | Rule in the prototype | Why |
|---|---|---|
| A database result | from its 17th row | on a few rows they save little, and they are work to make: the first build, which shared from the first row, was 3.3% slower on `/db` (12 rows) |
| A JSON array | from its 17th object, and only one with exactly the keys of the 17th, in its order | a visitor cannot make the server keep more key lists than there are arrays being read |
| A literal of 3 fields or more | always, its keys kept with the literal | its keys are known before the program runs |

**What it costs**

| What | Instructions | Cycles |
|---|---|---|
| `/text`, `/compute` | +0.1%, level | level |
| `/json` | +1.0% | +0.7%, within the noise |
| `/fortunes` (12 rows, no database) | +0.3% | +1.7% |
| `/db` (12 rows from SQLite) | +0.4% | about +1.5% in repeated runs |
| `/mine` (reads a cookie) | +0.4% to +1.2% | level in repeated runs |
| Reading two fields of a 4-field row | +1.7% | level |
| Reading two fields of a 12-field row | +0.8% | **−11%** |
| `{ ...r, a: n }` | **−8% to −11%** | **−14%** |
| `set(r, "a", …)` | +3.7% | +1% |
| `json.stringify` of 1,000 rows | +1.9% | +3% |
| `json.parse` of a small object | +2.4% | level |

Another program was using this computer during the later runs, so trust the instruction counts more
than the cycles. Two copies of the same 0.9.11 binary differed by up to 0.2% in instructions and
3% in cycles.

Three causes of slowness were found and removed on the way. A real build should start from them:

1. `Map::insert` is written into each caller, and the case for a row made every copy larger. Moved out
   of line, a literal that shares nothing went from +5.9% to about +1.5%.
2. The loop over a database row was there twice, so the compiler stopped writing `from_sql` into it.
   Forced to, `/db` went from +1.5% to about +0.4%.
3. A walk over a map asked at each step which of three forms it was. One iterator of two pointers and
   their strides serves small maps and rows alike.

**What the tests say.** The 362 unit tests and all of `tests/security.rs` pass. Five tests of
`tests/feedback109.rs` fail, for two reasons:

- They compare exact bytes a map, which this changes on purpose: 112 where 208 was.
- **The prototype does not count shared JSON rows against `--max-memory`**, so a visitor could send
  more rows than the limit allows. A real build must count them. It could then let in more rows
  under the same limit, since each takes less.

`tests/feedback75c.rs` passes; one of its tests failed once under load, then passed five times of
five alone and in the last full run of the file. The rest of the suite was not run on the prototype.

| Impact | |
|---|---|
| **Functionality** | No change. A row stays a map, with the same keys in the same order. |
| **User** | Programs that hold many rows need 19% to 69% less memory at their peak: exports, reports, imports, data work. A page of 12 rows sees no difference. |
| **Requests** | Large results are made with 6% less work. Small pages cost 0.1 to 1% more instructions in the prototype, which has to go before a merge. |
| **Security** | No change once JSON rows are counted against `--max-memory`. Without that it would be a hole in the limit. |

## The choice

| | Gains | Costs |
|---|---|---|
| **A. All three sources, as a real build** | the whole table above | a third form of map in `src/value.rs` with `unsafe` code of its own; pages must be brought back to level first |
| **B. Database rows only** | SQLite −32% now, PostgreSQL and MySQL to add | the same third form, for one source: maps that share nothing still pay 1 to 2% |
| **C. Leave it** | nothing to maintain | a wide row stays about three times as large as it needs to be |

**Recommendation: A, on a branch, with a condition.** It is merged only if `/text`, `/json`,
`/fortunes`, `/db` and `/mine` are level with the release before it, measured on a quiet computer and
on Linux. Inline short texts (Q-1707) were dropped for +0.9% on Fortunes, and the same rule should
hold here. If it cannot be brought level, it stays unmerged and Q-1706 is closed as measured and
dropped. B is not worth it: it carries nearly all of A's cost for one of its three gains.

The trade-off is a more complex map, the type everything in Quillo goes through, for programs that
hold thousands of rows. If you expect Quillo to serve mostly ordinary pages, C is a fair answer too.

**Question: should I build A, to be merged only if ordinary pages stay as fast as they are?**
