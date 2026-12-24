# Quillo on phones

A Quillo program as a phone app: the runtime runs the program inside the app's process,
with no HTTP server, and the app's own web view gets its pages from it through a scheme of
the app's (`quillo://app/` on iOS, `https://quillo.localhost/` on Android). The program
works offline, keeps its SQLite database in the app's container, and is written exactly as
it is for a server (FEEDBACK39.md, Q-465 to Q-470).

| | |
|---|---|
| `quillo-mobile/` | the runtime as a library: `quillo_open`, `quillo_request`, `quillo_bridge` and the rest for iOS (C), `Quillo.open`, `Quillo.request`, ... for Android (JNI); see [The calls into the runtime](#the-calls-into-the-runtime) |
| `ios/` | the iOS app: one screen, a WKWebView on the program; `build.sh` makes Quillo.app for the simulator |
| `android/` | the Android app: the same, with a WebView and the same `window.quilloNative`; `build.sh` makes a debug APK and runs it on an emulator or a phone |
| `harmony/PLAN.md` | how HarmonyOS NEXT would be done; not built |
| `examples/about/` | a page showing what `platform()` says |
| `examples/fieldbook/` | field notes with the place, a photo, a voice memo and the weather, and a probe of 35 things the phone can do (FEEDBACK18.md) |
| `../src/embed.rs` | the program with no socket (`Program`): requests handed in, the bridge's messages, the cookie jar, and the shell's script (`SHELL_JS`) |
| `../src/mobile.rs` | copies the bundled program into the app's container and keeps a session key there |

## The phone's own hardware

The iOS and Android apps put `window.quilloNative` on the program's pages (their own
origin and app.toml's `site` only, in the main frame), for what a web view cannot reach. A component calls it with `js()` in an inline handler or
`@mount`, which wait for its answer; a refusal is an error value.

| Call | Answer |
|---|---|
| `js("quilloNative.location")` | `{ lat, lon, accuracy, altitude, speed, course, at }` from the phone's location services, asking the person the first time |
| `js("quilloNative.haptic", "success")` | a tap felt: `light`, `medium`, `heavy`, `rigid`, `soft`, `success`, `warning`, `error`, `selection` |
| `js("quilloNative.battery")` | `{ level, state, low_power }`; `level` is null when the system does not say |
| `js("quilloNative.notify", title, body, seconds)` | a local notification, asking the person the first time; the answer is its id |
| `js("quilloNative.cancel", id)`, `("quilloNative.cancel", [id, id])` | takes back notifications that have not come yet, by the ids `notify` answered with: how many it took back (an id it does not know, or one that has come, counts for nothing; what has come stays where the phone shows it). An app built before the call was added answers an error value, `no native call cancel`; `js("quilloNative.info").calls` says which calls an app has |
| `js("quilloNative.keepAwake", true)` | the screen stays on while the app is open |
| `js("quilloNative.brightness")`, `("quilloNative.brightness", 0.8)` | the screen's brightness, read or set, 0 to 1; on Android `null` gives it back to the system, as iOS does when the app leaves the screen |
| `js("quilloNative.share", text, url)` | the system's share sheet: `{ shared, to }`, whether it was sent and where (an activity's name on iOS; both `null` on Android, which does not say) |
| `js("quilloNative.openSettings")` | the app's page in Settings, to turn on what was refused |
| `js("quilloNative.wait", ms)` | a pause of up to 60 s, which a component has no other way to take |
| `js("quilloNative.info")` | the calls this app has |

A link the web view cannot open itself, `tel:`, `sms:`, `mailto:`, a maps link (`geo:` on
Android, `maps:` on iOS) or a store's (`market:`, `itms-apps:`), goes to the app the phone
opens it with; other schemes are dropped. An `<iframe>` of another site loads where it
is, in the page, rather than sending the person to Safari or Chrome; a frame gets no
bridge (FEEDBACK33.md, Q-409). The program's pages have one origin at every launch,
`quillo://app` or `https://quillo.localhost`, so `localStorage` and IndexedDB, which go by
origin, keep what they had (Q-466).

The camera, the microphone and recording work through the web's own `getUserMedia` and
`MediaRecorder`, and photos through `<input type=file capture>`: the app grants them to
its own pages, having asked the person once (Info.plist says why). iOS suspends the app,
and the program with it, when it leaves the screen: a `schedule` job waits until it is
back. The app calls `quillo_suspend` then, which writes the cookie jar at once, as the app
may not come back.

## No socket: how the web view reaches the program

Nothing listens, so no other app on the phone and no page in its browser can reach the
program (Q-469), iOS has no listening socket to take back from a suspended app (Q-467),
and the apps carry no exception for plain HTTP: iOS's `NSAllowsLocalNetworking` and
Android's cleartext domain for 127.0.0.1 are gone (`network_security_config.xml` now
refuses cleartext everywhere). Each request goes this way:

| What the page sends | iOS (WKWebView) | Android (WebView) |
|---|---|---|
| A `GET`: pages, scripts, images, `<video>`'s ranges, live data's long poll | the scheme (`WKURLSchemeHandler` on `quillo`) | the scheme (`shouldInterceptRequest` on `https://quillo.localhost`) |
| A body of text or bytes | the scheme | the bridge: the interceptor is given no body |
| A body that is a file, a `Blob` or a `FormData` | made bytes in the page (`new Response(body)`), then the scheme: WebKit hands the scheme none of those | made bytes, then the bridge |
| A form posted by the browser itself | the scheme; one with a file, the bridge | the bridge |
| Live data and channels | the bridge, as a numbered connection with messages each way | the bridge |

The shell's script (`quillo_shell_js`), run before every page, puts nothing on `window`: the
runtime asks for its way out (`fetch` and its sockets) with a `quillo-wire` event, and the
native side hands the page each message with a `quillo-wire-receive` event (`deliver_js`).
It also takes over the page's own `fetch` for the program's own addresses, the one global it
changes: on Android, where every body goes through the bridge, a script's own request with a
body goes the same way, and on both phones a redirect is followed as a browser follows one
(FEEDBACK123, Q-1992). No web view gives a script a redirect to follow (Android's takes no
3xx from an app, WebKit hands the 3xx over unfollowed), so the script asks with
`x-quillo-fetch: follow`, which the program never sees; a redirect is then answered as a 200
that names it (`x-quillo-redirect`, `x-quillo-location`), and the script makes the next
request by the Fetch standard's rules, at most 20 times. A form
the scheme cannot carry is sent through the bridge, its answer is kept, and the page goes
to `/_quillo/posted/<id>?from=<the form's page>`, or to its redirect: back and reload behave as
after an ordinary post and redirect. The program keeps the last 16 such answers, each for an
hour, and shows one as it was whenever it is asked for (Back, a reload, a web view restoring
its history), without running the route again; one it no longer keeps (the app was ended and
started again) answers with a redirect to the form's page, the `from` of its address
(FEEDBACK123, Q-1990). No web view follows a redirect that its app's own address answers
with: on Android an intercepted answer cannot be a 3xx at all, and WebKit shows a scheme's
3xx as the page it is (an empty one after `redirect(...)`, so a saved form left the old page
on screen). A page asked for (the request's `Accept` starts with `text/html`: a link, an
address gone to, a form, a frame) and answered by a 301, 302, 303, 307 or 308 is therefore
answered by the program with a small page that goes on to the address, by
`location.replace` and by a refresh where no script runs, under the redirect's own status
and `Location`; Android's shell sends it as a 200 (it wrote a page of its own before).
The page goes on with a GET, also after a 307 or 308. It is the one place that writes an
address into a page, and writes none that would run as script (`javascript:`, `data:`),
which `redirect` and `respond` refuse already. An image, a style sheet, a script or a video
answered by a redirect to the program's own address is answered with what that address
gives, the program asking itself, at most 20 times; one to another site is not followed
(FEEDBACK111, Q-1755). (FEEDBACK126, Q-2052; a navigation's `Accept` measured in WebKit
on the iOS 27 simulator and in WebView 124 on the Android 15 emulator).

What else differs from a server:

- **Cookies.** The web view keeps none for a custom scheme, so the runtime keeps the jar,
  in `.quillo/cookies.json` in the app's data (its owner's alone, `0600`; Q-2155), and a session key in `.quillo-secret`
  beside it (unless `QUILLO_SECRET` is set): a session lasts from one launch to the next.
  Answers reach the web view without `Set-Cookie`, and `document.cookie` is empty to the
  page's scripts.
- **`request.ip` is `"app"`.** `platform().runtime` is still `"mobile"`.
- **A download goes to the share sheet**, and the page stays (FEEDBACK123, Q-1991): the
  person saves the file (Save to Files, Drive) or sends it. That is a page's address
  answered with `content-disposition: attachment` (`file(..., { download: ... })`, a CSV
  export), a link with `download`, and a file the web view cannot show (a zip, plain
  bytes). The file is written under the name the answer gives it, or its address does, in
  the app's own temporary files (iOS `tmp/downloads/`, Android `cache/downloads/`, read by
  the receiving app through the app's FileProvider, for that one file), and the one before
  it is removed. iOS: the scheme handler ends the page's request as cancelled and presents
  a `UIActivityViewController`; a `download` link is caught in the navigation's policy
  (`shouldPerformDownload`), an answer WebKit cannot show in the answer's
  (`canShowMIMEType`). Android: the interceptor answers a page's attachment with a 204 and
  starts an `ACTION_SEND` chooser; a `download` link and a file the WebView cannot show
  reach its `DownloadListener`, which hands over the answer the WebView was just given, so
  the route runs once. Not handed over: a `blob:` or `data:` link a page's script makes,
  and a download link to another site, which opens in the browser as before.
- **A page that ends without a word** (iOS ends the web view's process) leaves its connections
  open. The shell's script says which page it is as it starts, and the program closes those of
  every page before it (FEEDBACK111, Q-1754). What waits to go to the page is held to 1,024
  messages or 16 MB, and the thread that takes it sleeps until there is one (Q-1757). On
  Android `onRenderProcessGone` makes the activity again, with a new web view at the same page
  and history, where the app ended with the process; a page that ends it three times in a minute
  is not opened a fourth (Q-1754).
- **The program's `quillo.policy` holds the app**, a body over its `max_body` is a 413, and a
  request that computes for 5 s is named in the log (FEEDBACK111, Q-1750 and Q-1759).
- **Jobs, ticks and calls made later** reach the program with no connection to itself
  (Q-468).
- **An answer reaches the page in parts**, as the program makes them (FEEDBACK111, Q-1751):
  `quillo_ask`, then the head and the parts. At most 256 KB waits for a page that reads slower,
  and the program waits for the rest with its lock given up. A page's address answered by a
  file to save, or by something other than HTML or plain text, goes by way of a file in the app's
  temporary folder. The limits on large files sent to a server's visitors (eight at once each,
  a reader let go after 30 seconds) do not hold the app's own page. Android's WebView gives a
  page an answer 2 KB at a time (measured in WebView 124), so a smaller part waits for the next. So a script's `fetch` of
  an answer with no known length gets the head at once, with a key (`x-quillo-parts`), and the
  shell's script asks for each part at `/_quillo/part/<key>` as it is read; `EventSource` is made
  of that `fetch` there. Pages, images and `XMLHttpRequest` have the WebView's own way.
- **Service workers** do not run on a custom scheme. Quillo uses none.
- **The origin is new.** An app installed before kept its pages' `localStorage` and
  IndexedDB under `http://127.0.0.1:<port>`; they stay there and are not copied. The
  program's own database is the program's, and is not touched.
- Safari's and Chrome's inspectors work as before, at the new addresses: Safari's for a simulator
  build and a plain `--device` one, not for `--archive` (the App Store) or `--release` (FEEDBACK131.md,
  Q-2153). An Android release build writes nothing of its pages' console to the system's log
  (Q-2156).

## The calls into the runtime

The program runs in the app's process (`quillo::embed::Program`), answering on threads of
its own. The C calls are in `ios/Quillo/quillo.h`; Android's are the same, through JNI,
in `Quillo.kt`:

| C | Android | |
|---|---|---|
| `quillo_open(bundle, data, main, device, err, len)` | `Quillo.open(bundle, data, main, device)` | copies the bundled program into `<data>/app`, loads `main` (main.qwe when empty) and starts it; `device` is a JSON object of what the app knows of the device, for `platform()`. 0, or 1 with the reason in `err`; on Android `""`, or the reason |
| `quillo_request(method, url, headers_json, body, len)` | `Quillo.request(method, url, headersJson, body)` | one request of the web view's, answered whole: a `QuilloAnswer` (`status`, `headers` as a JSON object, `body`, `len`), freed with `quillo_free_answer`; on Android bytes: the status (4 bytes, big-endian), the length of the headers' JSON (4 bytes), the JSON, then the body |
| `quillo_ask(method, url, headers_json, body, len)` | `Quillo.ask(method, url, headersJson, body)` | the same, its answer taken in parts: a number, given at once |
| `quillo_answer_head(id, status)` | `Quillo.answerHead(id)` | waits for the answer's status and headers (a JSON object, freed with `quillo_free_text`); on Android bytes: the status (4 bytes, big-endian), 1 for an answer made as it goes or 0, then the JSON. Null once it was stopped |
| `quillo_answer_read(id, to, len, wait)` | `Quillo.answerRead(id, into, at, most)` | the next bytes of its body, as many as are there: how many, 0 at the end, or -1 for none yet when `wait` is 0; on Android it waits, and -1 is the end |
| `quillo_answer_stop(id)` | `Quillo.answerStop(id)` | the answer is done with, read to its end or not, from any thread |
| `quillo_bridge(message)` | `Quillo.bridge(message)` | a message the shell's script posted |
| `quillo_bridge_next(timeout_ms)` | `Quillo.bridgeNext(timeoutMs)` | the next message for the page, JSON to hand the page in a `quillo-wire-receive` event, or null when none came in that time; freed with `quillo_free_text` |
| `quillo_shell_js(post, bodies)` | `Quillo.shellJs(post, bodies)` | the script to run before every page: `post` names the page's way to send the app a string (`window.webkit.messageHandlers.quilloWire.postMessage`, `quilloWire.postMessage`), and `bodies` is `"bytes"` where the scheme carries bytes but not a `Blob` (WebKit) or `"bridge"` where it carries no body (Android); freed with `quillo_free_text` |
| `quillo_suspend()`, `quillo_resume()` | `Quillo.suspend()` | the app leaves the screen, and comes back |

The call before these, `quillo_start` (`Quillo.start`), served the program on 127.0.0.1 behind a
launch token. It was kept for apps built before the scheme and is gone: a launcher of your own that
still calls it does not link, and moves to `quillo_open` and the calls above.

How the shells use them: iOS registers a `WKURLSchemeHandler` for `quillo` that calls
`quillo_ask` on a thread for each request and gives the web view the parts as they come (and
stops an answer the web view gave up on), a
`WKScriptMessageHandler` named `quilloWire` that calls `quillo_bridge`, a `WKUserScript` at
document start with the shell's script, and one thread for the process that waits in `quillo_bridge_next`
and hands each message to the page in a `quillo-wire-receive` event. Android answers
`shouldInterceptRequest` for its origin with an `InputStream` over `Quillo.answerRead`, listens with
`addWebMessageListener("quilloWire", ...)` for the program's origin only, adds the script
with `addDocumentStartJavaScript`, and posts what `Quillo.bridgeNext` gives back to the page
that last wrote. `quillo app` uses the same `Program` through wry, in the same process.

## The app's name, id, version and icon: app.toml

Each program says what its app is called in an `app.toml` beside its main.qwe, which both
build scripts read (app-config.sh):

```toml
name = "Fieldbook"                  # under the icon, 30 characters at most
id = "org.quillolang.fieldbook"     # the bundle id (iOS) and application id (Android); never changed once published
version = "1.0.0"                   # what people see in the store
build = 1                           # a whole number, higher for each upload to a store
icon = "icon.png"                   # 1024 x 1024 PNG without transparency; Quillo's when left out
main = "mobile.qwe"                 # the file the app starts from, in the program's folder; main.qwe when left out
site = "https://app.example.com"    # a site of yours the web view keeps, with the bridge
env.SHOP_URL = "https://shop.example.com"   # what env("SHOP_URL") gives on the phone
bundle = ["certs/ca.pem"]           # files the build would stop at as private keys, taken in anyway
```

`env.NAME = "value"` lines are what `env("NAME")` gives on the phone: the phone has no
environment, and the app's `.env` is not read (nor bundled). Under `quillo run` the same
code takes `NAME` from `.env`. They are public, as everything in an app is: anyone can
unzip it (FEEDBACK33.md, Q-406). The build says so of one whose name has the word SECRET,
PASSWORD, TOKEN or PRIVATE, without its value, and goes on (Q-2150).

`site` is an https address with no path (`https://app.example.com`, a port allowed).
Pages of that origin stay in the web view, and `window.quilloNative` answers them as it
answers the program's pages. The program itself is not theirs to call: its routes answer the program's
own pages, on both systems (FEEDBACK131.md, Q-2154). The bundled program still starts first and can link or
redirect there. An app that only wraps a website is turned down by Apple's App Review
(guideline 4.2), so the app should be more than the site (Q-410).

`main` is for a program with a file for each platform: `web.qwe` and `desktop.qwe` for
`quillo run` and `quillo app`, `mobile.qwe` for the phone, over the same code. The whole
folder is bundled, so `main = "apps/phone.qwe"` may say `use ../lib/api.qwe`, as long as
`apps/` has no main.qwe of its own, which would make it a program apart.

A bad value stops the build with what is wrong. Without an `app.toml`, the app is
"Quillo" (`org.quillolang.app`) with Quillo's icon. The icon becomes an asset catalog
(iOS, compiled by `actool`) and launcher icons at every density plus an adaptive icon
(Android).

The same file makes the program installable from a browser (the guide's "Installable
apps"). The web's keys, `short_name`, `theme_color`, `display`,
`start_url` and `description`, are not read by the phone builds and change nothing in
them. `background_color` is read: the iOS app paints it behind the web view, which is the
strip behind the status bar (the system's background, white in light mode, when there is
none), and draws the clock light over a dark colour and dark over a light one. The phone
builds take it as hex digits, `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa` with the alpha
unused; a colour by name is said at the build and left to the system's background (the
Android app does not use it yet); `name` and `icon` are shared, so the app on a phone and the site installed from a
browser have one name and one icon. `id` stays the phone's bundle id: the site's manifest
never takes it. `quillo check main.qwe` reads `app.toml` too, and says its mistakes at
their lines; what the phone builds take is at most a warning there.

app-config.sh's `app_value` reads a key as Quillo reads it (src/pwa.rs), and a test
compares the two over 22 files: a `#` inside quotes is no comment, TOML's escapes are read
(`\"`, `\\`, `\n`, `\t`, `\uXXXX` and the rest), spaces and a CR at the end of a line are
left out, and so is a byte-order mark; a key given twice is read at its first line, and a
string never closed is what it holds. The `sed` it replaces gave `"Shop` for `"Shop #1"`,
kept the quotes before trailing spaces or a CR (a file saved with CRLF), gave `'A` for
`'A#B'` and kept the backslash of `"Tom\"s"` (FEEDBACK67.md, B.1).

## What goes into an app

Both systems copy the program's folder with one filter, `app_copy_program` in
app-config.sh: everything but `.env` and `.env.*`, `.git/` (the program's history, old
secrets included), `.quillo/` and any other dotfile (`.well-known/` is kept), databases
(`*.db`, `*.db-wal`, `*.db-shm`, `*.sqlite`), `uploads/`, and a subfolder with a main.qwe
of its own, which is a program apart. The build prints how many files went in and what
it left out; when that includes a `.env`, it adds "a .env is the server's: put public
values in app.toml as env.NAME" (Q-407). Android keeps folders that start with `_`:
Gradle's `ignoreAssetsPattern` is set in app/build.gradle.kts, so a program works the
same on both systems (Q-408).

**A private key stops the build**, before anything is copied or compiled: an APK opens as a
zip for anyone who has it, any app on the same Android phone included, and an IPA's
`program/` is plain files. The build names each such file and says why, never what it holds:

```
the app was not built: anyone who installs an app can read every file in it, and the program's folder holds what stays private:
  certs/tls.key: a private key
  config/credentials.json: named as credentials are
Keep such a file outside the folder. One that everyone may have goes in by its name in app.toml: bundle = ["certs/tls.key"]
```

It knows a key by what the file holds, whatever its name: PEM (encrypted too), DER, PKCS#12,
a Java keystore, PuTTY's, a JSON Web Key, a cloud account's JSON with a `private_key`, also
written into a `.qwe` file; and by the usual names whatever they hold: `*.key`, `*.p8`, `*.p12`, `*.pfx`,
`*.jks`, `*.keystore`, `*.ppk`, `id_rsa`, `id_dsa`, `id_ecdsa`, `id_ed25519`, `credentials.json`,
`service-account*.json` and `secrets.*` (but for code, styles and images). A certificate or a
public key goes in. `bundle`, a list on one line, takes a file in anyway; a name in it that is no
file of the app's stops the build too (FEEDBACK131.md, Q-2150).

## What a phone's backup has

A backup (iCloud's, Google's, a computer's, a move to a new phone) has the program's data: its
database and the files it wrote. It has neither the key the program's sessions are signed with
(`.quillo-secret`) nor the cookie jar (`.quillo/`), which signs the person in: whoever reads an
unencrypted backup on a computer could else be them. So on a new phone the data is there and the
person signs in again. What a program keeps in the session alone is not restored: keep it in the
database (FEEDBACK131.md, Q-2151). Android: `res/xml/data_extraction_rules.xml` and
`full_backup_content.xml`; iOS: `isExcludedFromBackup`, set by App.swift at each start.

## iOS

```sh
mobile/ios/build.sh app --run                 # the simulator
mobile/ios/build.sh app --device              # iPhones and iPads (arm64), build/iphoneos/Quillo.app
mobile/ios/build.sh app --archive             # ... and build/<Name>-<version>-<build>.ipa for App Store Connect
mobile/ios/build.sh app --device --run        # ... installed on a connected iPhone (signed only)
```

A device build is what App Store Connect expects: arm64, iOS 17 or later, built with the
installed SDK, the icon, its orientations named (an upload that names none is refused), the privacy manifest (`Quillo/PrivacyInfo.xcprivacy`: no tracking,
no data collected by the app itself, file times and disk space read inside its container)
and the build keys Xcode writes (`DTSDKName`, `DTXcode`, ...). It is signed when
`QUILLO_IOS_IDENTITY` (the certificate, as `security find-identity -v -p codesigning` names
it) and `QUILLO_IOS_PROFILE` (the provisioning profile for the app's id) are set; the
entitlements come from the profile, which must be for the app's id. Without them the
build and the .ipa are unsigned, ready to sign once an Apple Developer account is active.
A signed .ipa goes up with Apple's Transporter app or `xcrun altool --upload-app`.

### On your own iPhone, with a free Apple ID

No paid account is needed to run on your own phone; the app stops launching after 7 days,
until it is installed again.

1. Turn on Developer Mode on the phone (Settings, Privacy & Security), and connect it.
2. Make a small Xcode project with the app's id, sign in under Signing & Capabilities (Team:
   your Personal Team), and run it on the phone once. Xcode makes the certificate and a
   profile for that id and phone, in `~/Library/Developer/Xcode/UserData/Provisioning Profiles`.
3. Build with them:

```sh
QUILLO_IOS_IDENTITY="Apple Development: Your Name (ABCDE12345)" \
QUILLO_IOS_PROFILE="$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles/<uuid>.mobileprovision" \
mobile/ios/build.sh app --device --run
```

4. The phone must be unlocked. The first launch needs your developer profile trusted, once:
   Settings, General, VPN & Device Management.

`QUILLO_IOS_DEVICE` names the phone when several are connected (`xcrun devicectl list devices`).

### In the simulator

```sh
mobile/ios/build.sh app --run                 # app/main.qwe, the to-do list
xcrun simctl launch booted org.quillolang.app --eval "$(cat mobile/ios/add-todos.js)"
```

`build.sh` builds the runtime for `aarch64-apple-ios-sim` (`rustup target add
aarch64-apple-ios-sim` once), copies the program's folder into the app (see [What goes
into an app](#what-goes-into-an-app)), links it all with `swiftc` (no Xcode
project) and, with `--run`, installs and opens it on a simulator. `--eval <script>` runs a
script in the page once it has loaded, for screenshots and tests; given several times, the
scripts run in turn, one per page loaded.

What happens at launch: the program is copied into
`Library/Application Support/quillo/app`; files the program writes (its databases) are
never overwritten by an app update, while its code follows the bundle. `quillo_open`
starts it with no socket, and the web view opens `quillo://app/`. When iOS suspends the
app, the program is suspended with it (`quillo_suspend` first), and answers again when the
app comes back.

## Android

```sh
mobile/android/build.sh app --run      # a debug APK around app/, installed with adb and opened
```

`MainActivity` unpacks the program from the APK's assets into the app's files (assets are
not files), gathers the device's facts (`Build`, the display, memory, locale), starts the
runtime through JNI (`Quillo.open`, `Java_org_quillolang_app_Quillo_open` in quillo-mobile)
and shows a WebView on `https://quillo.localhost/`, whose requests it answers with
`Quillo.ask`: a `.localhost` name never leads to the network. Links to other sites
open in the browser, but for app.toml's `site`, whose pages stay in the web view, and
frames, which load where they are; the back button goes back in the program's pages first.
The web view may use cleartext HTTP nowhere (res/xml/network_security_config.xml); the
runtime's own sockets are not the web view's. `onStop` calls `Quillo.suspend`.

- **The bridge** (Bridge.kt): `window.quilloNative` with the same calls as on iOS, put on
  the program's pages before their own scripts and answering only the program's origin
  (`WebViewCompat.addWebMessageListener`, `addDocumentStartJavaScript`), and beside it
  `quilloWire`, the program's own way out for bodies, forms and connections. Haptics go
  through the view (no vibration permission); a notification in N seconds is an alarm,
  delivered while the app is away.
- **Permissions**: the camera, the microphone, location and notifications are asked of the
  person the first time a page or the bridge needs them, with the system's own prompt. The
  page's `navigator.geolocation` is granted with the app's location permission: the person
  is asked once, not twice as on iOS.
- **Files**: `<input type="file">` opens the system's picker; with `capture` and images
  accepted, the camera, whose photo reaches the page through a FileProvider.
- **Edge to edge**: Android 15 draws apps under the system bars; the page is kept clear of
  them and of the keyboard.
- **Back**: back goes back in the program's pages, then leaves the app; on Android 13 and
  later through the system's back callback (predictive back, the only way from Android 16).
- **Tests**: `mobile/android/launch.sh <id> "<js>" "<js for the next page>"` starts a debug
  build with scripts that run in the pages as they load, as `--eval` does on iOS. The
  activity is open to other apps, which must not run scripts in it, on a developer's own phone
  either: they are taken in a debug build only, and only with a token that `launch.sh` writes
  into the app's own files through adb's `run-as`, good for one launch (the extras `token`,
  `eval`, `eval2` ... `eval9`; FEEDBACK131.md, Q-2152).
  An emulator can be tapped (`adb shell input tap`), so the system's prompts can be
  answered in a test, which the iOS simulator cannot do.

Releases:

```sh
mobile/android/build.sh app --release         # build/outputs/<Name>-<version>-<build>.apk (signed) and .aab for Google Play
```

A release targets Android 16 (API 36), as Google Play requires, and runs from Android 8
(API 26); its native library is aligned for 16 KB pages, as Play also requires. It is
signed with the upload key in `QUILLO_ANDROID_KEYSTORE` (with `QUILLO_ANDROID_KEY_ALIAS`
and `QUILLO_ANDROID_STORE_PASSWORD`); without them, a key is made once for the app's id in
`~/.quillo/android/<id>-upload.jks`, its password beside it, and used from then on. Keep
that key backed up: Google Play knows the app by it (with Play App Signing, a lost upload
key can be reset through Play's support).

It needs the Android SDK (platform 36, build-tools, the NDK), a JDK 17, `cargo-ndk` and
the Rust targets `aarch64-linux-android` and `x86_64-linux-android`; Gradle comes from
the wrapper. On a Mac: `brew install --cask android-commandlinetools`, then
`sdkmanager "platform-tools" "platforms;android-36" "build-tools;36.0.0" "ndk;27.2.12479018"`
(and `"emulator" "system-images;android-35;google_apis;arm64-v8a"` for an emulator). Tried
on the Android 15 emulator: Fieldbook's probe, notes with the place, a photo from the
camera and a voice memo, the share sheet, the location prompt refused and allowed.

In the background Android does not stop the app at once, as iOS does: the program went on
answering, and a `schedule` job ran each minute while the app sat behind the home screen
(on the emulator, plugged in, measured when the program was served on 127.0.0.1). The system may still stop the process later to save
battery or memory; the program starts again from its database when the app is opened.

| When | Runs of the minute job |
|---|---|
| start | 7 |
| 70 s on the screen | 8 |
| 150 s behind the home screen | 11 |
| 70 s after coming back | 12 |

## Calling a server

A page's `http.*` to another site meets CORS, and the page's origin, `quillo://app` or
`https://quillo.localhost`, is not one a site can safely allow. When it fails, it says so: `http: no answer from <host>: it
may not allow this page (CORS), or be plain http, or be unreachable; a server fn can call
it from the server` (Q-411). So the program reaches a server from a `server fn`, with the
program's own `http.*`, not from the page.

A deployed Quillo site is declared with `site` and its `server fn`s are called as the
program's own (src/sites.rs, Q-412):

```quillo
site shop = env("SHOP_URL", "https://shop.example.com")   // env.SHOP_URL in app.toml

server fn latest(n: int) = shop.notes(n)                  // the site's `server fn notes`

component Notes() {
    state notes = latest(20)
    <ul>{for n in notes => <li key={n.id}>{n.text}</li>}</ul>
}
```

- `shop.notes(a, b)` is `POST <url>/_quillo/rpc/notes` with a JSON array of the
  arguments. It gives the answer's value, the site's error as an error value, or an
  error value when the site cannot be reached (`site shop: no answer from ...`).
  Decimals and big ints cross as they do for pages.
- The address is any expression. `site` stays an ordinary name elsewhere: `let site =
  ...` works.
- In an app of one person (a phone app, `quillo app`, or with `QUILLO_SITE_COOKIES=1`)
  the cookies the site sets are kept in `.quillo/sites/<name>.json` in the program's
  folder, so whoever signed in stays signed in across launches. On a server they are
  not kept, and a log line says so once: one visitor's session would be every
  visitor's.
- It runs on the server side only: `quillo check` refuses `shop.x()` in a component
  (call it in a server fn).
- `/_quillo/rpc/<fn>` is a stable wire for programs: a JSON array in, `{"ok": v}` or
  `{"err": e}` out. A program sends no `Origin` header and needs none; a request with
  another site's `Origin` is refused.
- A `service` on a phone always runs inside the app. To use a server's, call the server
  with `site`, not `service` (Q-413).

Reaching a server (Q-414):

- Info.plist has `NSLocalNetworkUsageDescription`: a real iPhone asks the person before
  the app reaches a computer on the local network. The simulator shares the Mac's
  network, so `127.0.0.1` reaches a server on the Mac there.
- The runtime's `http.*` and `site` calls trust the certificate roots built into the
  binary, not the phone's, so a company's CA installed on the phone is not trusted by
  them. A call can name its own with `ca`, a PEM file in the program's folder (`ca:
  "system"`, the machine's store, has not been tried on a phone).
- App Transport Security does not cover the runtime's own sockets, so the program can
  reach plain `http://`. Prefer https.

## What a phone build leaves out

- Compiled numbers: iOS forbids writable code, so there is no JIT (built without the `jit`
  feature); the interpreter runs everything.
- Channels over WebTransport: pages use the app's bridge.
- Service workers: none runs on the app's scheme.
- `.qwer` plugins built at run time: there is no compiler on a phone. Linking plugins into
  the app at build time is planned.
- Anything that starts a process: `--instances`, `--split`, `--with`, `--watch`.
- A host's policy: the program's own `quillo.policy` is read, and held to, with no other.
- MySQL and PostgreSQL clients are there, but a phone app keeps its data in SQLite.

## Not done yet

- iOS: signing and an upload, waiting on an Apple Developer account; tried on a real iPhone
  when the program was served on 127.0.0.1.
- The shells without a socket on a real phone: run on the iOS simulator and the Android
  emulator (pages, a server fn, live data, a form with a file, and `localStorage` and the
  session kept from one launch to the next), not yet on a real device.
- Copying an old install's `localStorage` to the new origin.
- Android: an upload to Google Play; tried on real phones.
- Only the permissions a program uses (both apps ask for camera, microphone and location).
- HarmonyOS NEXT: see harmony/PLAN.md.
- Linking `.qwer` plugins into the app.

## Where the program runs: `platform()`

A program can ask: `platform()` gives the system, its version, the device, the hardware
model, simulator or not, the processor, the screen, the locale and time zone, the app's
version, and whether it runs in a phone app, `quillo app` or as a server. The iOS launcher
hands over what only it knows (`Program.device` in ios/Quillo/App.swift) when it starts the
program; the runtime reads the rest. `examples/about/` is a page that shows it all:

```sh
mobile/ios/build.sh mobile/examples/about --run
```
