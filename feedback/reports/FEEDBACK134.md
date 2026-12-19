# Feedback from asking whether Quillo is ready for 2038

| | |
|---|---|
| App | None: a check done at the user's request, 2026-12-19: "check if quillo is prepare for 2038 32 bit problem" |
| Quillo | 0.9.5 (91263ed8), and the next version's branch (`checked-sets`, 0bbc63f5) |
| Model | Claude Opus 5.5 |
| Tested with | Quillo, PostgreSQL 17 and MariaDB 12.3 on macOS (ARM) with the clock moved to 2038 and 2106; 104 of Quillo's own test files with the clock crossing the limit as they ran; headless Chrome 159, with the released build and the fixed one; the code read for every clock, every cast of a time and every timer a program can set; 637 plugins searched by pattern |
| Q-range | Q-2190 to Q-2209 is this report's block, after FEEDBACK133's Q-2180 to Q-2189. It uses Q-2190 to Q-2192 |

**The answer: yes.** Seconds since 1970 pass what a signed 32-bit number holds at 03:14:08 UTC on
19 January 2038. No date, session, job or record of Quillo's own broke there. The search found three
other things: a 32-bit limit in the browser's timers that is here today (Q-2190), a page that never
starts, met by the first test of that fix (Q-2191), and nothing in the guide on the columns a program
chooses for itself (Q-2192).

## What was checked

| Checked | Result |
|---|---|
| Every read of the clock | 64-bit, in seconds or milliseconds. Every released build is 64-bit |
| Quillo's own tables | Times are in `bigint` columns; `table` writes an `int` field as `bigint` |
| Dates and zones, one second before the limit, at it and after, and at the unsigned limit (7 February 2106) | Right, and summer time is right in 2038 and 2055 (Paris, New York) |
| A server running through the second itself | A session begun before it still worked after it, the `Date` header was right, and a job due every second ran at 2147483648 and 2147483649 |
| PostgreSQL 17, its clock past the limit too | `now()`, comparing a `timestamptz`, and migrations are right |
| MariaDB 12.3, its own clock at today | A `timestamp` in 2038 and 2105 is kept; one in 2107 is refused; `datetime` and `bigint` are right |
| 104 test files, the clock crossing the limit | 2,259 passed and 3 failed. One failed because a file's date on the disk stayed in 2026; the other two fail with today's date as well |
| 637 plugins | One keeps a 32-bit time, `radius`: the protocol's own, unsigned, good to 2106 |

**Not checked:** Linux and Windows with a moved clock, a real MySQL server, the phones, and a real TLS
certificate that ends after 2038.

## New issues

### Q-2191. A page whose components use `notify`, decimals or `highlight`, and little else, never starts in the browser

| Kind | Detected by | Attempts |
|---|---|---|
| loud in the browser's console, silent elsewhere | the first Chrome test of Q-2190 that used `notify` alone | 4 |

No component of the page starts, so no button does anything. The console says `RecAt is not defined`;
`quillo check` says ok, and the server's log has nothing.

```quillo
component Save() {
    state n = 0
    <button onclick={() => { n += 1; notify("Saved") }}>Saved {n}</button>
}
route GET / = <html><body><Save/></body></html>
```

Seen in Chrome with 0.9.1, 0.9.2, 0.9.3, 0.9.4 and 0.9.5. It is right in 0.8.15; 0.8.16 to 0.9.0 were
not tried. Of nineteen small programs on 0.9.5, read by a script and six of them started in Chrome:

| The component has | The page |
|---|---|
| `notify`, a decimal or `highlight`, and only buttons and text | never starts |
| one of them with a branch or a list in its markup, a form, a bound field, an effect, a call to the server, or another component in it | starts |
| `ask`, `live`, `listen`, `run_after`, `receive`, or none of them | starts |

So a large program rarely meets it, and a first small one easily does. quillolang.org does not have it.

**The cause** (read, then confirmed by the fix). The browser's code is split: the runtime, up to three
files for features with code of their own, and one more, fetched only when a component fails to draw.
That last one was made of everything not in the runtime's file, so a feature's file counted as failure
code. In a program with no failure code the runtime then set the address of that file, a name it does
not declare, and stopped as it loaded. 0.9.1 made `notify` large enough to get a file of its own.

| Impact | |
|---|---|
| **Functionality** | Such a page works. Before, nothing on it did |
| **User** | Before, a page that looked right and ignored every click, with no message outside the console |
| **Requests** | No new ones. Where a draw fails, the file fetched is smaller: 5.5 KB, from 15.8 KB, in a page with a decimal and `notify` |
| **Security** | No change |

**Recommendation:** built (branch `long-timers`, `src/client.rs`). Failure code is what neither the
runtime's file nor a feature's file holds, and a name the runtime's file sets is always declared in it.
Tests: nine programs, each feature alone and together, read without a browser and then started in
Chrome, and a failed draw beside a feature that recovers. The browser tests had missed it, as their
pages also have a branch, a list or an effect. The trade-off: none found. Release it soon, as
each version since 0.9.1 has it.

### Q-2190. In a component, `run_after` or `every` with more than 24.8 days fires at once

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading the runtime for 32-bit numbers, then Chrome | 1 |

A browser keeps a timer's wait in a signed 32-bit number of milliseconds, and takes a longer one as none.
Quillo passed the wait on as it was.

```quillo
run_after(2592000000, () => { expired = true })    // 30 days: ran at once
every(2592000000, refresh)                          // ran over 200 times a second
```

| Where a wait is given | With 30 days, before | Now |
|---|---|---|
| `run_after(ms, f)` | `f` ran at once | after 30 days |
| `every(ms, f)` | about 7 ticks in 30 ms | every 30 days |
| `notify(text, { seconds })` | the note went at once | after 30 days |
| `live({ every: "43200m" }, load)` | loaded again at each change | keeps the gap |
| `listen`, from a stream that sends `retry: 2592000000` and drops | asked again without a pause: 25,000 requests within half a minute | after 30 days |

`2147483647`, the most a browser holds, was right before too. The server's `every` and `schedule` count
in 64 bits and were right.

| Impact | |
|---|---|
| **Functionality** | A wait of any length is kept, for as long as the page stays open; `1e308 * 10` is no tick at all |
| **User** | Before, something meant for next month happened now; an `every` kept the page busy |
| **Requests** | Before, an `every` that calls the server, or a stream with a long `retry:`, asked hundreds or thousands of times a second |
| **Security** | Before, a stream from elsewhere that a page follows could make every visitor's browser flood it. Now it cannot in this way |

**Recommendation:** built (branch `long-timers`, `src/client/runtime.js`): a long wait is made of steps a
browser can hold. A timer under the limit is set once, as before. A page is seldom open for 24 days, so
the trade-off is a few lines of code in pages that use a timer, against a silent loop. The gap of `live`
in seconds or minutes is also refused by `quillo check` where its milliseconds pass what a number
holds: it wrapped round to a short gap. Tests move the page's clock: one under the limit, the limit,
one over, 30 and 100 days, no end, zero, less than zero, and a component that goes while it waits.

### Q-2192. The guide does not say what to keep a time in

| Kind | Detected by | Attempts |
|---|---|---|
| docs | trying the columns a program might choose | 1 |

Quillo's times are safe, and a program's own column may not be:

| Column | From 2038 |
|---|---|
| Seconds in a 32-bit `int` (PostgreSQL, MySQL, MariaDB) | refused with an error on PostgreSQL 17 and MariaDB 12.3: not a wrong date, but nothing is saved |
| `timestamp` on MySQL | the type ends that day (from MySQL's manual, not tried here) |
| `timestamp` on MariaDB 12.3 | kept, to 2106 |
| `bigint`, `datetime`, PostgreSQL's `timestamptz`, SQLite's `integer` | right |

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | A developer reads which column lasts while choosing it |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** built (branch `long-timers`): "Past 2038", under Dates in the guide and the book. A
warning from `quillo check` was not built: a program's `.sql` files do not say whether an `int` column
holds a time, so it would guess from names.

## Where the AI struggled

| What I did first | Why | What happened | Cost |
|---|---|---|---|
| Blamed my test when a page with `notify` did not answer | `click()` made by a script sends none of the events that load a page's code, so that had to be fixed as well | The page was really broken, in the released version too. Only a listener for the page's errors showed it | 3 runs |
| Kept `RecAt` in the runtime's file | It looked like the split had moved it | Nothing changed. The name was in no file, as the program had no failure code at all | 1 build |
| Took two test failures under a moved clock for faults of 2038 | They failed only with the moved clock | The tool that moves the clock breaks a program built with `--binary`, and is dropped by the system's shell; both passed without it | 2 runs |

## Edge cases checked that behave well

| Case | Result |
|---|---|
| A component that goes during the third step of a 100-day wait | nothing fires, and no timer is left |
| `run_after(0, f)` and `run_after(-5, f)` | once, as soon as the browser can |
| A short note beside a 30-day one | goes, and the long one stays |
| A draw that fails beside a feature's file, then is made again | recovers, with the decimal right |
