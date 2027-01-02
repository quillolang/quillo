# Feedback from a study of slow first visits on quillolang.org

| | |
|---|---|
| App | quillolang.org, whose kit has a page for each of its 878 components, and the same site on this machine |
| Quillo | 0.9.17 (55b5029a) as released |
| Model | Claude Opus 5.6 (`claude-opus-5-6`), one session, no subagents |
| Tested with | Linux x86_64 (the site's server, 8 cores) and macOS (Apple silicon) |
| Q-range | Q-2317 |

Found while 0.9.17 was released: the slowest pages of the check of all public pages took up to 8.9 s. 0.9.16 and
0.9.17 take the same time (50 pages, in turn), so the release was not the cause.

What worked well: a page whose bundle is kept is answered in 2 to 4 ms, 290 KB of it, and `quillo build` leaves
nothing to compile for a route that names its components.

## New issues

### Q-2317. The whole program is read again for each page bundle that is made

| Kind | Detected by | Attempts |
|---|---|---|
| perf | the release's check of every public page | 1 |

A page's bundle is made the first time a page shows its set of components. Making one asks which top-level values the
program changes, and which come from the server and must not reach a browser. Both are questions about the whole
program, and both were answered again for each compile, by going through all of its code, several times until nothing
new is found. One bundle takes one compile, and more where a component shows others.

On this machine it was a flat 0.5 s, whatever the component's size (3.6 KB or 22 KB of source), and a page whose
components add no JavaScript took 10 to 30 ms. In a profile of 40 pages, `Compiler::new` was 85% of all the time
spent answering.

`quillo build` does not help here: it makes the bundles of the components a route names, and of the pages without a
parameter, while these pages (`/components/slug:str`) take their component from a list.

**It was not only after a restart.** A server keeps 256 bundles, the kit has more, and so a visitor or a crawler that
goes through it pushes out the ones made before. Of 12 pages visited minutes earlier, 8 took 1.8 s again on the
site's server.

| First visit to a page, 40 pages in turn, this machine | 0.9.17 | Now |
|---|---|---|
| Median | 514 and 534 ms | 42 and 34 ms |
| Slowest | 669 and 733 ms | 247 and 192 ms |
| Processor time for all 40 | 14.6 and 15.5 s | 2.1 and 1.7 s |

The pages' scripts are the same to the byte, and so was the HTML of the page compared, but for its nonce.

| Impact | |
|---|---|
| **Functionality** | The program is read once, at its first bundle, and the answer is kept with the program it was found in (`client::known`). A program that another file is loaded into, or a client that is built again, is read again. Whether the program names a decimal, money or a `<select>` is kept with it |
| **User** | A large program's pages come sooner at their first visit, and when a crawler is about. Under `--watch` too, by the code (not measured) |
| **Requests** | No change in what is answered |
| **Security** | The list of what is private decides what reaches the browser, so it is never taken from an older program: it is held with that program itself, not by a number or a time. A page that made a server compile for 0.5 s was also a cheap way to keep it busy |

**Recommendation:** as built. The trade-off: the names found stay in memory, not measured apart. The limit of 256 bundles stays: it bounds what a visitor can make a server hold, and a bundle made again
now costs about 16 ms here.
**Fixed** (branch `known-once`).

Tests: `tests/feedback147.rs` (3) and `known_tests` in `src/client.rs` (4): found once for every page and again for a
program with another file; the same bundles whichever page comes first, and when made again after 259 others; a value
that a reload makes private stays on the server, under `--watch`, `--reload`, two instances and `--no-check`.

### What it costs

Instructions a request, the whole process, over HTTP/1.1 keep-alive, 0.9.17's code and this in turn, both built
alike, medians of 5:

| | 0.9.17 | New |
|---|---|---|
| `/text` | 51,674 | 50,896 |
| a page with a component, its bundle kept | 84,236 | 84,179 |
