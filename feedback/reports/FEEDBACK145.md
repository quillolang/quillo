# Feedback from a live-update test that missed the page's first socket

| | |
|---|---|
| App | None: a test that failed now and then in CI, on code that had passed it |
| Quillo | 0.9.16 (c6bdd8af) as released |
| Model | Claude Opus 5.6 (`claude-opus-5-6`), one session, no subagents |
| Tested with | macOS (Apple silicon), headless Chrome; the CI log of run 53048630585 (Linux) |
| Q-range | Q-2314 |

What worked well: the page itself. In every failed run it followed its table and showed the new number.

## New issues

### Q-2314. A test of live updates starts to listen after the page has opened its socket

| Kind | Detected by | Attempts |
|---|---|---|
| loud: a test, now and then | CI, on 0.9.16's tag; the same commit had passed on `main` | 1 |

`live_updates_and_islands_keep_working_in_chrome` notes what the page sends the live endpoint, to see that
each topic goes signed. It put its wrapper of `WebSocket` in once the page was complete. Where the runtime had
opened its socket by then, the test noted nothing: `"before":"0","after":"1","ts":[]`.

Measured here, the test's script held back 2 s:

| | Wrapper put in by the script | Wrapper put in before the page's scripts |
|---|---|---|
| Script 2 s late | 5 of 5 fail, with CI's result | 5 of 5 pass |
| As it is | fails about 1 in 25 in CI | 20 of 20 pass |

| Impact | |
|---|---|
| **Functionality** | No change: the program was right |
| **User** | No change |
| **Requests** | No change |
| **Security** | No change. That topics go signed is still checked, and now on every run |

**Recommendation:** as built: the wrapper goes in before the page's scripts, as in
`bare_topics_are_refused_so_an_old_page_says_so`. What the test asserts is as it was. The other tests that wrap
`WebSocket` or `fetch` from a late script were read: they count what the test itself sets off afterwards.
**Fixed** (branch `early-socket`).
