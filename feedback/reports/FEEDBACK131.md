# Feedback from checking the phone apps: can other apps see the program's data and keys?

| | |
|---|---|
| App | None: an audit done at the user's request, 2026-12-16: "check the mobile app if other apps can see sensitive data including keys". The iOS and Android shells (`mobile/ios`, `mobile/android`), the runtime's phone side (`src/mobile.rs`, `src/embed.rs`), the build scripts (`mobile/app-config.sh`, both `build.sh`), and the apps already installed on the iOS simulator |
| Quillo | `main` at d831f51 (0.9.3 and one commit), pushed, CI green. The findings are in the shells and the build scripts, not the binary; every line cited is d831f51's (the working tree's uncommitted edits to `App.swift` and `MainActivity.kt` change none of them). `run.mjs` named `target/release/quillo`, `0.9.1 (1110d0c)`, which the seven script repros do not use |
| Model | Claude (Opus 5.5, `claude-opus-5-5`) |
| Tested with | The builds' copy filter (`app_copy_program`) on a folder holding ten kinds of key file; the merged Android manifest of the last debug build (`app/build/intermediates/merged_manifests/debug`); the files of 7 Quillo apps on the booted iOS 27.0 simulator (modes, extended attributes, the cookie jar's shape, values not printed); `node feedback/run.mjs Q-2150 … Q-2156` (7 open). No Android device or emulator was attached, so nothing ran on Android |
| Q-range | Q-2150 to Q-2169 is this report's block, after FEEDBACK130's Q-2130 to Q-2149. It uses Q-2150 to Q-2156 |

**State (2026-12-18):** Q-2150, Q-2151 and Q-2152 were decided on 2026-12-17, Q-2153 to Q-2156 on
2026-12-18, and all are fixed on branch `feedback131`, each under its question.

As first written, this was a report only: no source was changed. Seven repros are saved in `feedback/repros/`
and all read open. `feedback/INDEX.md` is not changed, as for the earlier studies, and
`run.mjs --update` was not run. The gate holds: `main` is pushed and its CI run is green.
Branch `feedback123-130` (unmerged) touches none of the files read here.

## The answer

**No other app on the phone can read the program's files, its session key or its pages'
storage. Both systems' app sandboxes hold, and Quillo opens no door through them. The data
gets out another way: in what the build packs into the app, in the phone's backups, through
a debug build on Android, and through tools on a computer the phone trusts.**

What holds (details under "Edge cases checked that behave well"):

| Door another app might use | Result |
|---|---|
| The app's files: database, `.quillo-secret`, cookie jar | in the app's private storage (Android `filesDir`, iOS `Library/Application Support`); the key is `0600`, made with `create_new` and a rename, and a link in its place is refused (measured on the simulator, read for Android) |
| A port on 127.0.0.1 | none: the shells use `quillo_open`; the old `quillo_start` server is still in the library, behind a launch token, and no shell calls it (Q-469) |
| A URL scheme or an intent another app can send | iOS registers no URL type; Android's one exported activity is the launcher, and its launch scripts are refused in a release build |
| A content provider | Android's `FileProvider` is not exported and covers `cache/captures/` only |
| Broadcasts and pending intents | `NotifyReceiver` is not exported; every `PendingIntent` is explicit and immutable |
| The page's bridge from another origin or a frame | Android: the program's origin (and `site` for `quilloNative`), main frame only. iOS: see Q-2154 |
| The clipboard | the runtime never touches it |

Where the data does get out, most serious first:

| ID | Level | In one line | How known |
|---|---|---|---|
| Q-2150 | HIGH | The build puts the program folder's private keys, keystores and credential files into the app, without a word | measured |
| Q-2151 | MEDIUM | The session key, the cookie jar and the database go into the phone's backups | measured (iOS simulator, Android manifest) |
| Q-2152 | MEDIUM | Any app on the phone can run its own script in an Android **debug** build's pages | read |
| Q-2153 | LOW | The iOS web view is inspectable in every build, App Store builds too | read |
| Q-2154 | LOW | On iOS the pages of app.toml's `site` get the program's wire, with the person's session; Android does not allow it | read |
| Q-2155 | LOW | The cookie jar is written `0644`, the key beside it `0600`; on a computer, `quillo app` keeps it in the program's folder | measured (simulator), read (desktop) |
| Q-2156 | LOW | Android sends every console message of the pages to the system log, release builds too | read |

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-406 | app.toml's `env.NAME` values are public "as everything in an app is". The build still takes `env.STRIPE_SECRET_KEY = "sk_live_…"` without a word: see Q-2150's second part | 0 |
| Q-407 | Its fix (one filter for both builds, leaving out `.env`, `.git/` and dotfiles) holds. Q-2150 is what that filter does not cover | 0 |

## New issues

### Q-2150. A phone app carries the program folder's private keys, keystores and credential files, without a word (HIGH)

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | the builds' copy filter run on a folder of key files | 1 |

**Measured.** Both builds copy the program folder with `app_copy_program`
(`mobile/app-config.sh:155`). It leaves out dotfiles (except `.well-known/`), `*.db`,
`*.sqlite`, `uploads/` and nested programs. Nothing else is filtered, by name or by
content. Run on a folder holding the files a server program often keeps beside its code:

```
10 files, leaving out: .env
   a .env is the server's: put public values in app.toml as env.NAME = "..."
in the app: server.key
in the app: certs/tls.key
in the app: signing.pem
in the app: id_ed25519
in the app: keystore.jks
in the app: app.p12
in the app: config/credentials.json
in the app: service-account.json
in the app: secrets.toml
bundled key files: 9
```

The only warning is about `.env`, which was left out anyway. All nine files go into the
IPA's `program/` folder and the APK's `assets/program/`, and on Android they are unpacked
again into `filesDir/bundle` at each launch.

Who can read them (from the platforms' documentation, not measured on a device):

- **Any app on the same Android phone.** An installed APK is world-readable. An app that
  declares the package in its manifest's `<queries>` (no permission, no prompt) gets its
  path from `getApplicationInfo(...).sourceDir` and opens it as a zip.
- **Anyone with the package.** An APK from Google Play or from a site unzips. In an App
  Store IPA, FairPlay encrypts the executable only. The `program/` folder's files are plain.

The same program run as a server keeps these files on the server. Built as an app, it sends
a copy to every install. A developer who keeps `certs/` or a service-account JSON in the
project, as a server project usually does, ships them on the first `build.sh`. A key that
has shipped cannot be called back: it has to be rotated everywhere it is used.

**Second part, app.toml.** `env.NAME = "…"` is public by design (Q-406, written in
app-config.sh's header). The build still takes `env.STRIPE_SECRET_KEY = "sk_live_123"` and
puts it in the app with no remark. A name like that is almost always a mistake. A public
key with `KEY` in its name, such as a browser maps key, is the exception.

Repro: `feedback/repros/Q-2150-a-phone-app-carries-the-programs-key-files/` (open).

| Impact | |
|---|---|
| **Functionality** | No change for a program with no key files. After a fix, a program that reads a private file at run time has to name it to take it into the app |
| **User** | The developer is told nothing today. After a fix, the build names the file and says why it stopped |
| **Requests** | No change |
| **Security** | Anyone who installs or downloads the app, and any app beside it on an Android phone, gets the server's TLS key, SSH key, signing key or cloud credentials. With them they can impersonate the server, sign as the developer, or reach the cloud account |

**Recommendation:** stop the build when the folder holds a private key, found by what the
file *is* and not only by its name: a PEM block `-----BEGIN … PRIVATE KEY-----` or
`OPENSSH PRIVATE KEY`, a PKCS#12 or JKS file by its first bytes, a JSON object with
`"private_key"`. Also stop on the common names whatever their content (`*.key`, `*.p12`,
`*.pfx`, `*.jks`, `*.keystore`, `id_rsa`, `id_ed25519`, `credentials.json`,
`service-account*.json`, `secrets.*`). An app.toml list (`bundle = ["certs/ca.pem"]`) takes
a file in anyway. Warn, without stopping, on an `env.NAME` whose words include `SECRET`,
`PASSWORD`, `TOKEN` or `PRIVATE`. A test compares the filter with the same fixture as the
repro. Trade-off: reading each file's first bytes adds a few milliseconds to a build. A
public certificate named `*.key` would stop the build until it is listed. The stronger
boundary is to bundle only what the program reaches (FEEDBACK102's tree shaking), which is a
larger change and could come later.

**Question:** when the program folder holds a private key, should the build stop and name
it (with an app.toml list to take a file in anyway), or leave it out with a warning and go
on?

**Decided 2026-12-17: stop, and name the file. Built 2026-12-18 (branch `feedback131`).**
`app_copy_program` looks through the files it is about to copy and, at the first folder with
a key in it, copies nothing and stops, before the runtime is compiled:

```
the app was not built: anyone who installs an app can read every file in it, and the program's folder holds what stays private:
  certs/tls.key: a private key
  config/credentials.json: named as credentials are
Keep such a file outside the folder. One that everyone may have goes in by its name in app.toml: bundle = ["certs/tls.key"]
```

By content: PEM of every kind (encrypted, OpenSSH's, PGP's, with CRLF, after a certificate in
one file, written with `\n` in a `.qwe` string), DER, PKCS#12, a Java keystore, PuTTY's, a
JSON Web Key, credentials with a `private_key`; tried with nine files made by `openssl` and
`ssh-keygen`. By name: the recommendation's, and `*.p8`, `*.ppk`, `id_dsa`, `id_ecdsa`;
`secrets.*` but for code, styles and images (`secrets.qwe` is a page). What only speaks of a
key goes in: a certificate, a public key, code that tests for `-----BEGIN PRIVATE KEY-----`, a
guide with `MIIE...`. A name in `bundle` that is no file of the app's stops the build.
`env.NAME` with the word SECRET, PASSWORD, TOKEN or PRIVATE is said, with no value, and taken.
The first version stopped every folder that had **no** key, without a word (a search that
finds nothing is a failure under the builds' `set -e`); a run over a clean folder found it, and
is now a test. 600 files are copied in 0.8 s, where it took 2.1 (a process or two for each
file, before). Tests: `tests/feedback131.rs` (six).

### Q-2151. The session key, the cookie jar and the database go into the phone's backups (MEDIUM)

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | the merged Android manifest; the simulator's app containers | 1 |

**Measured.**

- **Android.** The merged manifest of the last debug build has no `android:allowBackup`, no
  `android:dataExtractionRules` and no `android:fullBackupContent`. With target SDK 36 that
  means Auto Backup to the person's Google account and device-to-device transfer, each
  covering all of `filesDir`: `quillo/.quillo-secret`, `quillo/.quillo/cookies.json`, the
  program's database under `quillo/app/`, and the unpacked bundle. A debuggable build also
  answers `adb backup`.
- **iOS.** The data is in `Library/Application Support/quillo` (`App.swift:132`), which
  iCloud Backup and a computer's backup (Finder, Apple Devices on Windows) both take. On the
  simulator, none of the 7 Quillo apps' `.quillo-secret` files carries the backup-exclusion
  attribute, and nothing in `App.swift`, `src/mobile.rs` or `src/embed.rs` sets one or uses
  the keychain. The Ahead app's jar (`org.quillolang.ahead`) holds
  `__Host-quillo_session`, 255 characters, valid until 2027-01-12. No file protection class
  is set, so the default applies (readable whenever the phone has been unlocked once since
  it started).

Who can read what is in a backup:

- **An unencrypted computer backup.** Finder's default is unencrypted. Any program running
  as the person on that computer can read it: the database, the key and the session cookie.
  So can backup-browsing tools.
- **A restore onto another phone.** The new phone holds the same key and the same session
  cookie, so the person is still signed in there. Anyone who gets a restore from the account
  is signed in too.
- **Google's and Apple's backup services.** These are end-to-end encrypted only when the
  phone has a screen lock (Android 9+) or Advanced Data Protection is on (iCloud).

The database being backed up is usually what the person wants, since their notes come back
on a new phone. The key that signs sessions and a live session cookie are not data the
person owns. They are credentials, and they should stay with one device.

Repro: `feedback/repros/Q-2151-the-session-key-and-cookie-jar-go-into-backups/` (open).

| Impact | |
|---|---|
| **Functionality** | After a fix, a phone restored from a backup has the program's data but a new session key: the person signs in again. Data the program keeps in the session alone is lost |
| **User** | The person signs in again once after moving to a new phone |
| **Requests** | No change |
| **Security** | Today the session key and a session valid for about a year leave the phone in every backup. Any program that can read an unencrypted computer backup can sign itself in as the person, and with the key it can forge any session the program would accept |

**Recommendation:** keep the key and the jar out of backups on both systems and leave the
database in. On Android, add `data_extraction_rules.xml` (cloud backup and device transfer)
and `full_backup_content.xml` (Android 11 and below), each excluding
`file/quillo/.quillo-secret` and `file/quillo/.quillo/`. On iOS, have the shell set
`isExcludedFromBackup` on both after `quillo_open`, or better, keep the key in the keychain
with `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, which also stays out of encrypted
backups restored to another phone. An app.toml `backup = false` could let a program keep its
database out as well. Trade-off: a person who moves to a new phone signs in again, and a
key-in-keychain change needs a step that moves an existing file key into the keychain.

**Question:** after a restore onto a new phone, should the person still be signed in, as
today, or sign in again (key and cookie jar kept out of backups, database still restored)?

**Decided 2026-12-17: sign in again. Built 2026-12-18 (branch `feedback131`).** Android:
`data_extraction_rules.xml` (cloud and device transfer) and `full_backup_content.xml` (Android
11 and before) leave out `quillo/.quillo-secret`, `quillo/.quillo/` and the unpacked program.
iOS: `App.swift` marks the jar's folder before the program starts and the key after, at each
start.

Measured on Android 15 (emulator, the system's local backup transport), an app with a sign-in
in its session and a note in its database: backed up, its data wiped, restored.

| | Before | Wiped | Restored |
|---|---|---|---|
| Signed in as | ana | nobody | nobody |
| Notes | 1 | 0 | 1 |
| Session key | 8881… | | another |

On the iOS 27 simulator, after a first start with a sign-in and again after a second start, the
key and the jar's folder carry the exclusion and the database does not. The folder's mark covers
the jar each time it is written anew (measured with a file made in a marked folder). A
simulator makes no backup, so a restore was not tried on iOS.

Not changed: what a web view itself keeps (the cookies of app.toml's `site`, a page's
`localStorage`) is in a backup as any app's is. Test: `tests/feedback131.rs`, which holds the
rules to the paths the runtime writes.

### Q-2152. Any app on the phone can run its own script in an Android debug build's pages (MEDIUM)

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security, debug builds only | reading `MainActivity.kt` | 1 |

**Read.** `MainActivity` is exported, because it is the launcher. When the app is
debuggable it runs the `eval` to `eval9` extras of whatever intent started it as scripts in
the program's pages (`MainActivity.kt:93-99`). The comment above it says why it is limited
to debug builds: "the activity is open to other apps, which could otherwise start it with a
script of their own". That holds for release builds. But `mobile/android/build.sh` makes a
debug APK unless given `--release`, and `build.sh app --run` installs it on a connected
phone. That is how a developer runs an app on their own phone, with their real data, while
building it.

On such a phone, any installed app can call
`startActivity(Intent().setClassName("<id>", "org.quillolang.app.MainActivity").putExtra("eval", "…"))`.
No permission is needed and nothing is shown beyond the app coming to the front. The script
runs in the program's origin. It can read every page and `localStorage`, call every route
and server fn with the person's session (the cookie jar adds it), and send what it finds to
the internet. The `site` page, if one is set, also gets `quilloNative`. Eleven repros and
scripts in `feedback/` and `mobile/` use these extras through adb.

Repro: `feedback/repros/Q-2152-any-app-can-run-a-script-in-an-android-debug-build/` (open;
reads the guard, since no device was attached).

| Impact | |
|---|---|
| **Functionality** | No change for release builds. After a fix, the repros that pass `--es eval` add one step |
| **User** | No change |
| **Requests** | No change |
| **Security** | On a phone with a debug build installed, another app reads everything the program shows the person and acts as them, without a prompt. Release builds are not affected |

**Recommendation:** take launch scripts only with a token that only adb can place. The
repro scripts write a random token into the app's own files with
`adb shell run-as <id> sh -c 'echo … > files/.quillo-eval'` and pass it as `--es token …`.
The activity compares the two, deletes the file, and refuses on a mismatch or no file.
`run-as` works only for a debuggable app, from the shell user. Another app cannot write
into this app's files. Trade-off: one more line in each of the eleven scripts, best shared
as a helper. A second choice is a separate `build.sh --test` build that alone takes launch
scripts, which keeps the plain debug build clean but doubles what is built and installed.

**Question:** launch scripts behind a token written with `run-as` (the repros change one
line), or only in a separate test build?

**Decided 2026-12-17: behind a token written with `run-as`. Built 2026-12-18 (branch
`feedback131`).** `MainActivity.launchScripts` takes scripts in a debug build only with the
extra `token` equal to what `files/.quillo-eval` holds, 16 characters at least, and deletes the
file whatever the launch is. `mobile/android/launch.sh <id> "<js>" …` writes one and starts the
app. On the emulator:

| Launch | The script |
|---|---|
| No token; a made-up one; an empty one | refused, and said in the app's log |
| `launch.sh`; the right token by hand | ran |
| The same token a second time | refused |

The scripts in `feedback/repros` that pass `--es eval` themselves (Q-1970, Q-1990 to Q-1993)
call `launch.sh` instead from now on; they are in no commit yet. Test: `tests/feedback131.rs`
(what `launch.sh` hands to adb).

### Q-2153. The iOS web view is inspectable in every build, App Store builds too (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | reading `App.swift` | 1 |

**Read.** `App.swift:323` sets `web.isInspectable = true` with no condition. This has been
the case since the first phone commit (0307b92). Since iOS 16.4 an app's web view is not
inspectable unless the app says so. A Quillo app always says so, in a simulator build and
in an App Store build alike. With the phone connected to a Mac it trusts and Web Inspector
turned on in the phone's Safari settings, Safari's Develop menu on that Mac can open the
program's pages. From there it can read the DOM, `localStorage` and IndexedDB, and run
scripts, which reach every route with the person's session. Android's WebView is
inspectable only in a debuggable build, by the platform's own default. The guide says
"Safari's and Chrome's inspectors work as before" (`USERGUIDE.md:413`) without saying this
holds for release builds as well.

Repro: `feedback/repros/Q-2153-ios-web-view-is-inspectable-in-every-build/` (open).

| Impact | |
|---|---|
| **Functionality** | After a fix, a release build on a phone cannot be inspected. Simulator builds, `--dev` and `--eval` runs still can |
| **User** | A developer debugging an App Store build on a phone would use a device build from `build.sh --device` instead |
| **Requests** | No change |
| **Security** | Whoever has the unlocked phone and a Mac it trusts reads and acts in the app as the person. This needs physical access, so it is LOW, but App Review and security scanners flag it |

**Recommendation:** have `build.sh` write `QuilloInspectable` into Info.plist, true for
simulator builds and for `--device` builds unless a `--release` (or `--store`) flag is
given. `App.swift` then sets `isInspectable` from that key. The guide says which builds can
be inspected. Trade-off: a store build can no longer be inspected to debug a problem seen
only in production.

**Decided 2026-12-18: as recommended. Built (branch `feedback131`).** `build.sh` writes
`QuilloInspectable` into Info.plist: on for simulator and plain `--device` builds, off for
`--archive` and the new `--release`, and `App.swift` reads it, off when it says nothing. Checked
in the two builds' Info.plist. Test: `tests/feedback131.rs`.

### Q-2154. On iOS the pages of app.toml's `site` get the program's wire, with the person's session (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security, iOS only | reading `App.swift` and `src/embed.rs` | 1 |

**Read.** The wire's handler accepts a message when
`message.frameInfo.isMainFrame && programOwns(securityOrigin)` (`App.swift:228`).
`programOwns` is also true for `https://<site>` (`App.swift:589-591`). The shell's script
is added to every main frame, with no origin filter (`App.swift:309`). In the runtime, a
`fetch` or `post` message carries its own URL. The request's origin is set from that URL
(`src/embed.rs:979-980`), so the program sees `quillo://app/notes` coming from
`quillo://app` and it passes the CSRF gate. The cookie jar adds the session, and the answer
is handed back to the main frame, which is the site's page.

So a script on the developer's site can read any route of the program in the app as the
person: its own code, a third-party script the site loads, or an injection into it. That
covers the on-device database, which may hold what the person never sent to the site.
Android does not allow this: its wire listener and its shell script are limited to
`https://quillo.localhost` (`Bridge.kt:55-62`), and `site` gets only `quilloNative`.

Not measured: whether a Quillo site's own runtime, run on its page inside the iOS app,
sends its live data over this wire to the local program instead of to its server.

Repro: `feedback/repros/Q-2154-ios-gives-the-sites-pages-the-programs-wire/` (open).

| Impact | |
|---|---|
| **Functionality** | After a fix, the site's pages in the iOS app talk only to the site, as on Android |
| **User** | No change |
| **Requests** | No change for the program's own pages |
| **Security** | Whoever can run a script on the developer's site (an XSS, a compromised analytics script) reads the person's local data in the app. This needs `site` set and a flaw on that site, so it is LOW |

**Recommendation:** accept wire messages only from `quillo://app` (the dev server's origin
under `--dev`), as Android does. Start the shell script with an origin check so it does
nothing on other pages. Keep `programOwns` for `quilloNative`. Trade-off: none known. No
program is meant to reach the local program from its site.

**Decided 2026-12-18: as recommended. Built (branch `feedback131`).** The wire takes messages
from `quillo://app` only (`programItself`), sends the program's messages to that page only, and
the shell's script starts with the same test, so it does nothing on the site's pages. The site
keeps `window.quilloNative` (`programOwns`). Run on the iOS simulator: the program's pages sign in
and post as before. Test: `tests/feedback131.rs`.

### Q-2155. The cookie jar is written `0644`, the session key beside it `0600` (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| silent, security | the simulator's files; reading `src/embed.rs` and `src/desktop.rs` | 1 |

**Measured.** On the simulator, 6 of the 7 Quillo apps have `.quillo/cookies.json` as
`-rw-r--r--`, while their `.quillo-secret` is `-rw-------`. A seventh app's key, from an
older build, is still `-rw-r--r--`; the runtime narrows it at that app's next start.
`Jar::keep` writes with `std::fs::write`, which takes the process's umask. On a phone this
changes nothing, since the sandbox keeps other apps out. But `quillo app` on a computer
uses the same jar (`src/desktop.rs:162`), as `.quillo/app-cookies.json` **in the program's
folder**. A program folder under a home directory is usually readable by the computer's
other users, so they could read the session cookie.

Repro: `feedback/repros/Q-2155-the-cookie-jar-is-written-readable-by-others/` (open).

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | No change |
| **Requests** | No change |
| **Security** | Another user of a shared computer can take the `quillo app` session cookie. On phones, no change |

**Recommendation:** write the jar as the key is written: a temporary file opened with mode
`0600` and `create_new`, then renamed into place. Fix an existing jar's mode once, as
`keep_secret` does. Trade-off: none.

**Decided 2026-12-18: as recommended. Built (branch `feedback131`).** `Jar::keep` writes a new
file with mode `0600` (`create_new`, so a file or a link left where it is made takes nothing) and
renames it into place; `Program::of` makes an existing jar `0600`, a plain file only. Test: the
unit test `embed::jar_mode_tests`.

### Q-2156. Android sends every console message of the pages to the system log, release builds too (LOW)

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading `MainActivity.kt` | 1 |

**Read.** `onConsoleMessage` logs each message with `Log.i("quillo-page", …)`
(`MainActivity.kt:180-183`), whether or not the build is debuggable. Since Android 4.1
other apps cannot read logcat. But `adb logcat` can, and so can a bug report the person
sends to the developer or to the phone's maker. A `console.log` of a token or a record,
left in from development, stays there. The iOS shell sends the page's console nowhere.

Repro: `feedback/repros/Q-2156-android-page-console-goes-to-the-system-log/` (open).

| Impact | |
|---|---|
| **Functionality** | After a fix, a release build's page console is silent in logcat. The repros, which read it, use debug builds |
| **User** | No change |
| **Requests** | No change |
| **Security** | What a page logs reaches anyone the person sends a bug report to. No other app sees it |

**Recommendation:** log console messages only when the app is debuggable, as launch scripts
already are. Trade-off: a problem on a store build can no longer be read from logcat.

**Decided 2026-12-18: as recommended. Built (branch `feedback131`).** `onConsoleMessage` writes
to the log in a debug build only. Test: `tests/feedback131.rs`.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| Sourced all of `app-config.sh` to call `app_copy_program` | it is one file of functions | it reads app.toml when sourced and stopped on the missing icon, so nothing was copied and the output was empty. I cut the one function out with `sed` | 2 runs |
| Wrote seven repros in one shell heredoc with nested quotes | to save calls | Q-2154's `site's` broke the quoting: its `main.qwe` was cut to 4 lines and its `steps.sh` to one word. run.mjs called it **changed**, not open. Rewrote both files directly | 1 run |
| `cat -A` to show a header's hidden characters | GNU habit | macOS `cat` has no `-A` | 1 call |

## Limitations

- **Nothing ran on Android.** No device or emulator was attached. The Android findings come
  from the source and the merged manifest. Q-2152 in particular was not shown with a second
  app. Its repro reads the guard.
- **Requests from a cross-origin frame to the program's scheme** (`<img src="quillo://app/…">`,
  or Android's interceptor answering a frame of another site) carry the jar's session cookie,
  because the jar is added to every request. This is another origin inside the app, not
  another app, and it needs its own study: what the interceptor's headers say, and what the
  CSRF gate sees.
- **Outside Quillo's reach:** the app switcher's snapshot, a notification's text on the lock
  screen (the program chooses that text), accessibility services and screen recording (the
  person grants those), and third-party keyboards (iOS gives a password field the system
  keyboard). None of these lets another app read files.
- **A jailbroken or rooted phone** reads everything. Nothing here could change that.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| The session key's file | `0600`, made with `create_new` and renamed; a symbolic link or hard link in its place is refused; a looser mode is narrowed at start (measured on the simulator, read) |
| Where the data lives | Android `filesDir` (private, per-app SELinux category); iOS `Library/Application Support`, not `Documents`, so not in the Files app (read, simulator) |
| A listening port | none in either shell; the old `quillo_start` is unused and needs its launch token (read) |
| Cleartext | refused everywhere on Android (`network_security_config.xml`); iOS has no ATS exception (read) |
| Android launch scripts in a release build | refused (read) |
| iOS `--eval` and `--dev` | launch arguments only, which only Xcode, `simctl` or `devicectl` can pass (read) |
| URL schemes, intent filters, exported components | no URL type on iOS; only the launcher is exported on Android; `NotifyReceiver` and `FileProvider` are not (merged manifest) |
| Pending intents | explicit and `FLAG_IMMUTABLE` (read) |
| `FileProvider` paths | `cache/captures/` only, granted to the camera app for one photo (read) |
| The bridges on Android | origin rules from `WebViewCompat`, main frame only; the wire limited to the program's origin (read) |
| `document.cookie` | empty to the page's scripts: the session cookie lives in the runtime's jar (README, Q-466) |
| The bundle | `.env`, `.env.*`, `.git/`, `.quillo/`, every dotfile, `*.db`, `uploads/` left out (measured) |
| The clipboard | never read or written by the runtime (`grep`) |

## Suggested order

1. Q-2150 first: a key that has shipped can only be rotated. It is a change to the build
   script plus a test, after the question.
2. Q-2151 and Q-2155 together: where the key and the jar live and how they are written.
3. Q-2152 with the eleven scripts that use launch scripts.
4. Q-2153, Q-2154 and Q-2156: small shell changes, one slice per system.
