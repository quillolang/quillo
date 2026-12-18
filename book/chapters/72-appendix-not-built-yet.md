# Appendix B: Not built yet {#not-built-yet}

- `match` exhaustiveness in the checker for anything but a set of strings or a union of
  records
- compiling components to WebAssembly (they compile to JavaScript)
- a formatter
- a file's names under a prefix (`use lib/auth as auth`, then `auth.login()`), where `.`
  in markup is already a class
- splitting a page's bundle by route, and components loaded lazily
- a caller finding a service by name through limer's pool, and [`--join`](#options-of-quillo-run) for copies behind NAT
- `{{ ... }}` blocks of JavaScript in a component (a design only)
- Linux builds linked with musl, or static: not planned, since a static binary cannot
  load plugins. The releases from 0.7.0 on are linked against glibc 2.17 instead
- a catalog whose entries are signed, and its plugins prebuilt for Linux (a policy's
  `[plugins] catalog` pins its plugins by the hashes of an index the provider keeps, and
  the catalog's files carry `//! effects:` lines *(since 0.8.11)*)
- `quillo confirm`'s report-only page policy turned into one that blocks, and `--watch`
  reading `quillo.confirmed` again when it changes
- `quillo repl` under a policy
- under `--sandbox`: UDP and named Unix sockets held by port and by path (Landlock 9 and
  10), `--split` and its services, a port for an `http.*` call other than 80 and 443, the
  same hold on macOS; and plugins built to WebAssembly and run sandboxed
- a policy's `private = false` for `db.connect` and UDP (it covers `http.*` only)
- Passenger (cPanel's Application Manager) starting a Quillo program
- phone apps in the stores: uploads to the App Store and Google Play, HarmonyOS NEXT,
  `.qwer` plugins linked into the app, and work while the app is in the background
- `quillo app` without a socket run on Windows and Linux (the code is wry's on all three;
  only macOS has run), and a `stream` route's answer sent in parts to an app's web view
- `quillo build` making a program's `build` declarations ahead of time
- built-in gRPC server and client (Protobuf service routing and client calls; use `quillo install grpc` for external gRPC calls or `http.*` with HTTP/2 + `trailers`)
- notifications in the phone apps through Apple's and Google's push services (APNs and FCM:
  they answer `"unsupported"`), and notifications by topic for people who are not signed in
- `server fn` calls made offline kept and sent once the network is back
- a service worker of the program's own run beside Quillo's, for a program with offline
  routes
