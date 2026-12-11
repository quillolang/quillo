# Feedback from a study of the phone runtime with no HTTP server: what is left to finish, and the plan

| | |
|---|---|
| App | None: a study for the user's request of 2026-12-06 ("its mobile time! we need http-less mobile runtime", then "study first create feedback#.md for plan"). The user chose to finish FEEDBACK39's no-socket runtime, not to replace it |
| Quillo | `main` at `b56eba9` (0.8.24 + its CI fixes) |
| Model | Claude (Fable 5.2, `claude-fable-5-2`), one session, no subagents |
| Tested with | **Nothing was run.** Every finding is from reading `src/embed.rs`, `src/mobile.rs`, `src/desktop.rs`, `mobile/quillo-mobile/src/lib.rs`, `mobile/ios/Quillo/App.swift`, `mobile/android/.../MainActivity.kt` and `Bridge.kt`, and the tests' names. Each is marked PLAUSIBLE, and the plan's first slice is the test that confirms or drops it |

Numbers Q-1750 to Q-1769 are this report's; it uses Q-1750 to Q-1759. Report only: no source, `feedback/INDEX.md` or `feedback/repros/` changed.

## Where the runtime stands

The no-socket runtime exists and is what all three shells use. FEEDBACK39 (Q-465, Q-469) built it in 0.7: `embed::Program` runs the program in the app's process, nothing listens, the web view asks through its own scheme (`quillo://app` on iOS and the desktop, `https://quillo.localhost` on Android), and a message bridge carries what a scheme cannot (bodies on Android, connections everywhere). FEEDBACK92 (Q-1421 to Q-1423, 0.8.17) fixed worker starvation, connection ids that collided across page loads, and starts that froze the UI thread.

Of the four bugs my review of 2026-11-02 left deferred:

| Deferred bug | Now |
|---|---|
| 1. Bridged connections never closed on a page load | Mostly fixed by Q-1422 (`pagehide`, ids seeded per page). What is left is Q-1754: a page that dies without `pagehide` |
| 2. Every shell answers whole | Half fixed by Q-1421: the core no longer pins a worker. The shells still wait for the whole answer: Q-1751 |
| 3. The bridge's `Origin` never refuses | Open: Q-1752 |
| 4. The shell's submit listener runs before a component's `@submit` | Open: Q-1753 |

The study also found that the path the shells use was never given what the old socket path got later. The largest is the policy (Q-1750).

## New issues

10 issues: 3 medium, 7 low. All PLAUSIBLE (traced in the code, not run).

| Q | Severity | Issue |
|---|---|---|
| Q-1750 | medium | A phone app reads no `quillo.policy`: `embed::Program::open` never loads it. Q-1284's fix and its tests are on `mobile::start`, the socket path no shell calls |
| Q-1751 | medium | Every shell waits for the whole answer: a `stream` route shows nothing until it ends, one that never ends never answers, and a large file is held in memory two or three times |
| Q-1752 | medium | A bridge request's `Origin` is made from the URL it asks for, so the cross-site gate cannot refuse one. iOS lets the developer's `site` pages use the program's wire; the desktop checks no sender |
| Q-1753 | low | The shell's `submit` listener is in the capture phase: a `method="post"` form with `@submit` is posted before the handler can stop it |
| Q-1754 | low | A page that dies without `pagehide` (iOS ends the web view's process and the shell reloads) leaves its connections open until the app ends. Android has no `onRenderProcessGone`, so the app itself dies |
| Q-1755 | low | Android: a redirect answered to `fetch`, an image or a script arrives as a 200 HTML page |
| Q-1756 | low | Android: `fetch(new Request(url, { body }))` arrives with no body |
| Q-1757 | low | The program's messages for the page queue without bound, and both shells wake once a second forever to look for one |
| Q-1758 | low | The old socket start is still shipped and is the only one most phone tests run: `quillo_start`, `Quillo.start`, `mobile::start` |
| Q-1759 | low | A request in an app is outside the runaway watchdog and `--max-compute`: a handler that loops holds the program's lock and the app freezes, with no log line |

Each issue below carries the four impacts (functionality, user, requests, security), a recommendation, and a question where the choice is the user's.

## The plan

Branch `mobile-no-socket`, in `~/dev/quillo-app1`, one local commit per slice, fix comments naming `FEEDBACK111.md, Q-NNNN; branch mobile-no-socket`. One item at a time, this session coding.

| Slice | What | Done when |
|---|---|---|
| 0 | **Tests on the path the shells use.** One helper that opens a bundle with `embed::Program::open`, and a failing test per issue that the core can show (Q-1750, 1751, 1752, 1754, 1757, 1759). The shell script's tests (Q-1753, 1756) run `SHELL_JS` in the browser harness with a stub `post` | each test fails for its own reason on `b56eba9` |
| 1 | **Q-1750**: one `mobile::prepare` (sync, secret, policy, limits, `app.toml` env) called by `open`; `mobile::start` uses it too while it lives | the policy tests of `feedback82_85_p` pass through `open` |
| 2 | **Q-1759**: embedded requests registered with the watchdog; a limit from the policy | a looping handler is logged, and stopped under a limit |
| 3 | **Q-1754 and Q-1757**: a page id on every bridge message, `page_gone(id)` in the core, called by the shells on a new main-frame load and on a dead web process; the outbox bounded and blocking | a reload without `pagehide` leaves no connection; no wake while idle |
| 4 | **Q-1751**: answers in parts through the C ABI and JNI (a pull call: open, head, read, close); iOS feeds `didReceive(data)` per part, Android gives the WebView an `InputStream` | a `stream` route's first part reaches the page before its last is made; a 200 MB file peaks under one part's size |
| 5 | **Q-1752**: the shell says which origin and frame sent a message, the core sets `Origin` from that; the desktop passes its sender; iOS's wire takes the program's origin only | a message said to come from another origin is refused with 403 |
| 6 | **Q-1753, Q-1755, Q-1756**: the shell script and the Android interceptor | browser-harness tests; the emulator run |
| 7 | **Q-1758**: per the user's answer, remove the socket start or mark it | no shell header names it |
| 8 | **Runs**: iOS simulator, Android emulator `quillo35`, then a real iPhone (free Apple ID profile) and a real Android phone, with fieldbook: pages, a server fn, live data, a channel, a form with a file, a stream, a kill of the web process, a launch after an update | each written in the report's "Fixed" section with what was seen |
| 9 | **Words**: `mobile/README.md`, USERGUIDE, the book (`assemble.py`), CHANGELOG Unreleased, the website's phone-apps guide | the README's "leaves out" and "Not done yet" lists match the code |

Rules that apply: no change slows the server (slices 1 to 5 touch only `embed.rs`, `mobile.rs` and the shells; slice 2 is the one to measure, with hbench, old against new); tests change only with a reason (slice 7 moves `mobile_start.rs`, `feedback22` and `feedback82_85_p` from `mobile::start` to `open`, reason: the path is removed); runtime.js is not edited, so its coverage stands; every changed line covered.

Not in this plan: HarmonyOS, store signing and uploads, linking `.qwer` plugins, asking only for the permissions a program uses, copying an old install's `localStorage` to the new origin.

## Questions

1. **Q-1758: remove the socket start in this release?** Recommended: yes, from the shells' headers, the C ABI, JNI and `src/mobile.rs`. No shell calls it, and an app moving from it changes origin anyway.
2. **Q-1752: may a page of app.toml's `site` use the program's wire on iOS?** Recommended: no, as Android already has it. The site's pages keep `quilloNative` (the phone's hardware), which is what Q-410 gave them.
3. **Q-1759: what limit on a phone?** Recommended: none by default, as on a server, with the log line always; `quillo.policy`'s limit when it sets one.

## The issues in detail

### Q-1750. A phone app reads no `quillo.policy`

`mobile::start` loads the program's policy, stops on a broken one, and applies its workers, body limit, variables and limits ([src/mobile.rs:165-174](src/mobile.rs#L165-L174); FEEDBACK82, Q-1284). `embed::Program::open`, which both shells call through `quillo_open`, does the sync and the secret and then loads the program ([src/embed.rs:75-112](src/embed.rs#L75-L112)). There is no `policy::` call in `src/embed.rs`. The tests of Q-1284 call `mobile::start` ([tests/feedback82_85_p.rs:538-546](tests/feedback82_85_p.rs#L538-L546)), so they pass.

`quillo app` is not affected the same way: `src/desktop.rs` loads the program itself and hands it to `Program::of`. Its policy load was not traced here and is checked in slice 1.

| Impact | |
|---|---|
| Functionality | A program's hosts, effects, variables and limits do not follow it into its phone app. A broken policy does not stop the start |
| User | A developer who tested under `quillo run` ships an app that is held to nothing, and is not told |
| Requests | `max_body` from the policy is not applied; the app takes the default |
| Security | The policy is a boundary. On a phone it is absent, and the tests say it is there |

**Recommendation:** slice 1. One function prepares a phone start, and both starts call it.

### Q-1751. Every shell waits for the whole answer

The core can answer in parts: `Reply` has `head`, `body`, `end` ([src/embed.rs:29-33](src/embed.rs#L29-L33)), and Q-1421 moved long answers to their own threads. The only `Reply` is `Whole`. `quillo_request` and `Quillo.request` call `request_whole` ([mobile/quillo-mobile/src/lib.rs:113](mobile/quillo-mobile/src/lib.rs#L113)), and so does the desktop ([src/desktop.rs:195](src/desktop.rs#L195)).

| Impact | |
|---|---|
| Functionality | `stream(...)` arrives at its end. `listen` on a stream that does not end gets nothing. mobile/README.md lists this under "leaves out" |
| User | A progress stream or an AI answer written as it comes shows a blank until done |
| Requests | A file sent from disk is read into `Whole.body`, copied to the answer, and copied again into `Data` or a Java array. Each waiting request holds a GCD thread on iOS and a WebView IO thread on Android |
| Security | None found |

**Recommendation:** slice 4. A pull call fits both systems: Android's `WebResourceResponse` takes an `InputStream`, and iOS's task takes `didReceive(data)` many times. `stop` from the web view closes it, which ends the route as a visitor leaving does.

### Q-1752. A bridge request's `Origin` is made from the URL it asks for

`bridge_message` drops the page's `origin` header and writes `origin_of(url)`, the origin of the target ([src/embed.rs:931-932](src/embed.rs#L931-L932), and [954](src/embed.rs#L954) for a connection). `request_of` sets `host` from the same URL, so `server::cross_site` always sees a match. The gate is then the shell's:

- **Android** registers `quilloWire` for the program's origin only, main frame only. Sound.
- **iOS** checks `isMainFrame` and `programOwns` ([mobile/ios/Quillo/App.swift:230](mobile/ios/Quillo/App.swift#L230)). `programOwns` is also true for app.toml's `site`. The shell script is added to every main-frame page, so a page of the site can post `fetch`, `post` and `open` to the program, with the person's cookies from the jar.
- **Desktop** passes every IPC message to `bridge_message` with no sender check ([src/desktop.rs:205](src/desktop.rs#L205)). It relies on the navigation handler keeping other origins out of the window.

| Impact | |
|---|---|
| Functionality | None while only the program's pages are in the web view |
| User | None seen |
| Requests | None |
| Security | The CSRF gate (FEEDBACK70) does not exist for bridge requests. On iOS with `site` set, the site's pages, and anything injected into them, act as the program's own page |

**Recommendation:** slice 5, and question 2.

### Q-1753. The shell's `submit` listener runs first

`document.addEventListener("submit", ..., true)` ([src/embed.rs:903-916](src/embed.rs#L903-L916)) is a capture listener on the document, so it runs before any listener on the form. `e.defaultPrevented` is always false there. It applies to every post form on Android, and to post forms with a file on iOS and the desktop.

| Impact | |
|---|---|
| Functionality | `<form method="post" @submit={...}>` whose handler prevents the post is posted anyway in an app, and not in a browser |
| User | A form validated in `@submit` sends invalid data; the page then leaves to the posted answer |
| Requests | One the program did not expect |
| Security | None |

**Recommendation:** slice 6: listen in the bubble phase on `window`, where `defaultPrevented` says what the page decided.

### Q-1754. A page that dies without `pagehide` keeps its connections

Connections are closed by the page's own `pagehide` listener ([src/embed.rs:824-829](src/embed.rs#L824-L829)). When iOS ends the web content process, the shell reloads ([mobile/ios/Quillo/App.swift:345](mobile/ios/Quillo/App.swift#L345)) and no script of the old page ran. Its entries stay in `BRIDGED`, each with a reader thread, a writer thread and a socket pair, and the program still counts the page in live data and channels. On Android, `MainActivity` has no `onRenderProcessGone`: the system ends the app when the renderer dies.

| Impact | |
|---|---|
| Functionality | A channel shows a member who has gone; live data is made for a page that is not there |
| User | iOS: slow growth over a long session with many background kills. Android: the app closes instead of reloading |
| Requests | Frames for the dead page are queued and delivered to the new page, which drops them by id |
| Security | None |

**Recommendation:** slice 3. The shell script puts its page id on each message; the shells call `page_gone` on a main-frame commit and on a dead process; Android reloads as iOS does.

### Q-1755. Android: a redirect to anything but a navigation becomes a page

`WebResourceResponse` cannot carry a 3xx, so `answer` returns a 200 HTML page with a meta refresh ([MainActivity.kt:224-228](mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt#L224-L228)) for every request, not only navigations.

| Impact | |
|---|---|
| Functionality | `fetch("/old")` of a route that redirects resolves with the stub's HTML and status 200. An `<img>` or script behind a redirect breaks |
| User | Works in a browser and on iOS, fails on Android |
| Requests | The redirect's target is never asked |
| Security | None |

**Recommendation:** slice 6: for a request that is not a main-frame navigation, the shell follows the redirect inside the program (same origin only, a few hops) and answers with the final answer.

### Q-1756. Android: a `Request` object with a body loses it

`wire.fetch` hands a `Request` to the real `fetch` unchanged ([src/embed.rs:846](src/embed.rs#L846)). On Android the interceptor is given no body.

| Impact | |
|---|---|
| Functionality | A page's own script using `fetch(new Request(...))` with a body posts nothing. Quillo's runtime does not call it this way |
| User | A JS library that builds `Request` objects fails on Android only |
| Requests | Arrives with an empty body |
| Security | None |

**Recommendation:** slice 6: read the `Request` (method, headers, `arrayBuffer()`) and send it as any other.

### Q-1757. The outbox has no bound, and the shells poll it

`OUTBOX` is a global `VecDeque` ([mobile/quillo-mobile/src/lib.rs:70](mobile/quillo-mobile/src/lib.rs#L70)). Both shells loop on `quillo_bridge_next(1000)` for the life of the process, and iOS runs one `evaluateJavaScript` per message on the main thread.

| Impact | |
|---|---|
| Functionality | None |
| User | A wake each second while the app is open and idle. A page that stops taking messages lets memory grow |
| Requests | None |
| Security | None |

**Recommendation:** slice 3: wait with no timeout and wake on stop; bound the queue per connection and close a connection that falls behind, as the writer side does since Q-1422; hand iOS several waiting messages in one script.

### Q-1758. The old socket start is still shipped

`quillo_start` and `Java_..._start` are exported, `quillo.h` and `Quillo.kt` declare them "for apps built before", and `mobile::start` is their body. Info.plist and `Bridge.kt` still describe 127.0.0.1. `tests/mobile_start.rs`, `tests/feedback22.rs` and `tests/feedback82_85_p.rs` test the phone only through it, which is how Q-1750 went unseen.

| Impact | |
|---|---|
| Functionality | None |
| User | A developer reading the header may pick the old start and get a port other apps can reach (Q-469) |
| Requests | None |
| Security | A second door kept open and less looked at |

**Recommendation:** question 1.

### Q-1759. A request in an app is outside the runaway guards

The watchdog reads each HTTP event loop's `Busy` ([src/httpd.rs:101-118](src/httpd.rs#L101-L118)). `embed`'s threads are not event loops and register nothing; `src/embed.rs` has no call into it.

| Impact | |
|---|---|
| Functionality | A handler that never returns holds the program's lock: every later request waits, jobs and ticks too |
| User | The app freezes. Nothing in the log says which route |
| Requests | All queue behind the one |
| Security | None on a one-person app |

**Recommendation:** slice 2, and question 3.

## Checked and sound

- Nothing listens: `Program::open` and `of` open no port, and `start_embedded` gives the scheduler `127.0.0.1:0` as a name only.
- Connection ids are seeded per page and cleaned by tag (Q-1422), so a new page cannot take an old page's connection.
- The cookie jar is read and written through no link and kept by name, path and domain (Q-714, Q-1340).
- A posted form's kept answer is shown once and refuses a `Location` that runs code (Q-719).
- Both phone shells take bridge messages from the main frame only, and Android's wire from the program's origin only.
- Starts are off the UI thread on both phones (Q-1423).

## Not covered

- Nothing was built or run, on a simulator, an emulator or a phone. The last runs were FEEDBACK39's (2026-11-02) and a real iPhone on the socket path (2026-10-30).
- What a long suspension does to jobs, ticks and `every` when the app returns (`Program::resume` is empty). To be watched in slice 8.
- Whether WebKit sends `Origin` or `Sec-Fetch-Site` on a scheme request from a frame of another origin. Slice 5 measures it before fixing.
- `quillo app` on Windows and Linux.
