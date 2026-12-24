/// Quillo's own messages go to stderr, and one that cannot be written is dropped: std's
/// `eprintln!` panics then, and a server whose stderr went into a pipe that closed (a `| head`,
/// a log shipper that stopped) could no longer be stopped by a signal, its handler ended by
/// the panic (FEEDBACK37.md, Q-452; branch feedback36-39).
macro_rules! eprintln {
    () => {{
        use std::io::Write as _;
        let _ = std::io::stderr().write_all(b"\n");
    }};
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use quillo::ast::Stmt;
use quillo::interp::Ctrl;
use quillo::check::SymbolKind;
use quillo::parser::Parser;
use quillo::server::{App, Loaded};
use quillo::{Interp, Value};

#[cfg(feature = "app")]
mod desktop;

const USAGE: &str = "\
Quillo — a small web language

usage:
  quillo new <folder> [--minimal]   a program to start from: the to-do app, or a
               [--binary]           page and a component; --binary copies this
                                    quillo into <folder>/.quillo/bin
  quillo run <file.qwe> [options]   run a program; serve it if it has routes
  quillo app <file.qwe> [options]   run a program in a native window (needs a
                                    build with `--features app`)
  quillo check <file.qwe>           check a program without running it, and
               [--strict-null]      warn where a value may be null and null
                                    does not work
               [--secure]           make each warning of a security risk an
                                    error
  quillo test [<file.qwe|dir>]      discover and run `test fn` cases in isolated
              [--filter PATTERN]    sandboxes (in-memory SQLite, no network)
              [--policy FILE]
  quillo test [<path>] [options]    run `test fn` tests in the program and its
               [--filter PATTERN]   `tests/` folder in isolated sandboxes
  quillo fix <file.qwe>             write the `import`s a program's files need
  quillo docs <file.qwe>            the program's API as OpenAPI 3: its routes,
              [--mcp]               and its server fns' contracts; --mcp: what an
              [--policy FILE]       AI client is told of its tools instead, as
              [--service-name N]    the MCP doors answer: server/discover on
                                    stdio and over HTTP (under N), and tools/list
  quillo build <file.qwe>           build the Rust (.qwer files) a program uses
               [--max-js BYTES]     into .quillo/native/ and cache client JS into
               [--binary] [-o FILE] .quillo/client/, printing route sizes;
               [--data DIR]         --binary seals everything into one executable
               [--target TRIPLE]    (default output `<name>`; unpacks to `<name>.data`)
               [--seed PATH]        --seed ships a file the program writes (a
               [--no-seed PATH]     database) as its starting copy; --no-seed
               [--no-pages]         starts without the copy that is here. Each
                                    GET route with no parameter is asked for
                                    its page, so that page's bundle is kept;
                                    --no-pages asks none
  quillo install <plugin>...        download Rust plugins (.qwer) from
                                    quillolang.org/plugins into this folder,
                                    their version and hash checked; --example,
                                    --update, --list (`quillo install --help`)
  quillo add <vendor> <kind> [N]    activate a license and install a paid
                                    component or plugin (.qwep)
  quillo remove <vendor> <kind> [N] release a license seat and remove a .qwep
  quillo pack <file> [options]      seal a component or plugin as a .qwep package
  quillo repl [-i]                  interactive prompt (from a pipe, the answers
                                    alone; -i keeps the prompts)
  quillo lsp                        language server for editors (stdio)
  quillo dap                        debugger for editors (the Debug Adapter
                                    Protocol, on stdio): breakpoints, stepping,
                                    variables
  quillo classes <file.qwe>         the classes the program's markup writes, one a
                                    line, for a CSS tool (Tailwind's safelist)
  quillo serve <folder> [options]   serve a folder of files as they are, as a
                                    static host does: index.html, clean URLs,
                                    404.html (the options of `run`)
  quillo fcgi <file.qwe> [options]  run it behind FastCGI (mod_fcgid starts it with
                                    its socket on file descriptor 0; or --listen
                                    unix:PATH, or --port, for nginx's fastcgi_pass)
  quillo mcp <file.qwe> [options]   serve the program's tools (`fn mcp`) to an AI
                                    client that starts it, over stdio (MCP
                                    2026-07-28): checked, its top level run, then
                                    messages on stdin and stdout; no routes,
                                    unless --serve [--port N]
  quillo policy [<file.qwe>]        the policy the program would run under: its
               [--policy FILE]      layers, the places that had none, and each
                                    setting with the file it came from (exit 1:
                                    a layer asked for is not there; 2: one is
                                    there but broken)
  quillo confirm [<file.qwe>]       what the program's files reach (hosts, paths,
               [PATH...] [--yes]    scripts, plugins) that is not confirmed yet:
               [--list]             asks, and writes quillo.confirmed, which
                                    `run` then holds the program to
  quillo migrate draft [<file.qwe>] draft the migration the program's `table`
               [--policy FILE]      declarations need: runs its top level, asks
               [--env-file F]       its database, and writes NNN_name.sql.draft
                                    in its migrations folder, to review
  quillo <file.qwe>                 same as `quillo run`

The program is the first argument that is not an option, wherever the options
stand. Left out, or a folder, it is that folder's main.qwe: `quillo run` in a
program's folder runs it. An option's value follows it, or `=`: `--port 8081`
or `--port=8081`.

options for `run`:
  --port N       port to listen on (default $PORT, then 8080)
  --host H       address to listen on (default 127.0.0.1)
  --listen unix:PATH  listen on a Unix socket, for a web server in front (mode 0600; --socket-mode 660)
  --policy FILE  narrow what it may do, after the host's layers (/etc/quillo/policy.toml, the
                 files it includes, /etc/quillo/policy.d/, $QUILLO_POLICY_PATH) and before
                 quillo.policy; `quillo policy` shows what is in force
  --env-file F   the settings from F, not the .env beside the program (F must be there)
  --no-build     load the .qwer libraries .quillo holds, as plugins.lock names them; never run cargo
  --instances N  run the program N times over, each on a core of its own
  --max-compute 2s  end a request that computes this long without letting go, as a 500
  --max-memory 512MB  end a request that would make one value bigger than this, as a 500
  --max-bodies 2GB  request bodies held at once, all told; past it an upload waits to be read
                 (default: a quarter of the machine's memory)
  --drain 30s    on a stop, cut off what is still running after this long (default: wait for it all)
  --trust-proxy A,B believe X-Forwarded-For and X-Forwarded-Proto from these addresses or networks
  --client-cert-header NAME  request.client_cert from this header of a --trust-proxy proxy
                 that ends mTLS (Envoy's x-forwarded-client-cert; --client-cert-subject
                 when it holds the certificate's subject alone, as nginx's $ssl_client_s_dn)
  --user-header NAME  request.remote_user from this header of a --trust-proxy proxy that
                 signs the user in (Kerberos by SPNEGO: Apache's mod_auth_gssapi, IIS)
  -- a b         what follows is the program's, for args()
  --allow-path DIR  read_file and write_file may use DIR too, for a script
                 used as a tool (any part of the program may then)
  --allowed-hosts A,B  under --watch, host names answered besides localhost and
                 addresses (.example.test takes its subdomains too)
  --max-connections N  connections open at once (default: what the file
                 descriptors allow, less 4,608)
  --connections-per-client N  connections one client may hold open (default
                 512; this machine and --trust-proxy's proxies are not held to it)
  --live-per-client N  pages one client may have waiting for live data (default 256)
                 (separate variables, as N processes would have; the
                 database and `publish` changes reach them all)
  --max-tool-calls N  tool calls a minute each user (a token's, a session's;
                 else the session) may make at /_quillo/mcp, then 429 (default 60)
  --workers N    requests that can wait (for a database, the network) at
                 once, each on a thread of its own (default 64)
  --watch, -w    reload when the program's files change, and refresh open pages
                 (a page whose HTML and code a change left alone stays as it is;
                 --watch=reload refreshes every page at every change)
  --reload       reload when the program's files change (in production: no
                 errors shown on pages, no page refreshes)
  --no-check     skip the static checks before running
  --secure       hold the program to its security checks: each warning of a
                 security risk stops the start, as an error (also `[run]
                 secure = true` in quillo.policy; `fcgi`, `mcp`, `build` too)
  --sandbox      on Linux, have the kernel hold the whole process, native
                 plugins too, to the policy and quillo.confirmed: the files
                 read and written, the TCP ports, the programs run (Landlock
                 and seccomp; also `[run] sandbox = true` in quillo.policy,
                 or \"strict\" to stop where the kernel cannot hold it all)
  --split        run each `service` the program declares as a process of
                 its own, on a port of its own (one process: the default)
  --service-url NAME=URL
                 where service NAME runs, when not here (also
                 QUILLO_SERVICE_<NAME>, as QUILLO_SERVICE_BILLING); calls are signed with
                 QUILLO_SERVICE_SECRET, the same on every service
  --base PATH    the path the program is served under (/shop), as a mounted
                 program is: its links and redirects carry it
  --describe     answer GET /_quillo/describe with the program's API (as
                 `quillo docs` writes it)
  --scale NAME=N with --split: run service NAME as N copies, taking calls in
                 turn (they share its database)
  --with CMD     run CMD beside the program, in its folder, its lines marked,
                 stopped with it (`--with \"npx tailwindcss -i src/app.css -o
                 public/app.css --watch\"`); may be given more than once, and is
                 started without the server's secrets and what .env set
  --with-env NAME
                 give the commands Quillo starts (--with, style_with, a
                 plugin's build) the variable NAME all the same; may be given
                 more than once
  --join URL     with --as-service: join the app at URL as one more copy of
                 this service, while it runs; leaves when stopped; signed with
                 $QUILLO_SERVICE_KEY when set, which proves it is this service
  --join-as URL  with --join: the address the app calls this copy at, such as
                 https://billing-3.internal:8443 (it must lead to where the
                 copy joined from)
  --no-join      take no copies that join; --allow-join billing,risk: only those
  --as-service   serve the program as a service: its server fns answer only
                 other services' signed calls, not pages (--split sets it)
  --service-name NAME
                 the name other programs call this service by, when it is
                 not the program's file name: calls signed for another
                 service are refused
  --no-view-cache  render views every time, instead of reusing their HTML
                 while their arguments and the globals they read are unchanged
  --no-jobs      run none of the program's `schedule`d jobs on this server
  --no-core-dumps  a crash writes no core file, which would hold the secrets
                 (on Unix; `--secure` does it too)
  --no-prefetch  pages do not prefetch the links pointed at (see Prefetching
                 in the user guide)
  --plain-http   the site is served over plain HTTP on purpose, on a network
                 you trust: cookies are not Secure (browsers drop Secure ones
                 there, so signing in would not stick)
  --max-body N   largest request body to accept, in bytes (default 10 MiB)
  --wt-port N    the UDP port pages connect to for channels over WebTransport
                 (default: the HTTP port's number)
  --https        serve HTTPS directly (TLS 1.2/1.3, HTTP/2 ALPN, HTTP/1.1,
                 and HTTP/3 over QUIC) using --tls-cert and --tls-key, or a
                 local dev certificate under --watch
  --http3        also serve HTTP/3 (QUIC) on UDP (--h3-port or --port)
  --h3-port N    the UDP port HTTP/3 listens on (default: the HTTP port)
  --no-http3     serve HTTPS without an HTTP/3 UDP listener
  --tls-min V    the least TLS version HTTPS takes: 1.2 (the default) or 1.3
                 (--secure sets 1.3)
  --post-quantum M
                 prefer (the default): a post-quantum key exchange (the hybrid
                 X25519MLKEM768, as browsers offer) where the client offers
                 one; require: no other, a client without one is refused (and
                 TLS 1.3 at least)
  --tls-cert F, --tls-key F
                 the certificate and key (PEM) WebTransport presents; without
                 them it makes its own, which pages take by its hash
  --no-wt        no WebTransport: pages' channels use a WebSocket
  --log F        the request log on stderr: text (the default), json (a JSON
                 object per line: time, method, path, status, ms, ip, tenant,
                 rid) or off
  --metrics      answer GET /_quillo/metrics: request counts and times, open
                 connections and uptime, in Prometheus's text format
  --query-stats  time database queries for GET /_quillo/health/queries: min,
                 max and average of the last 100, overall and per statement
                 (on under --watch; also QUILLO_QUERY_STATS=1, or switched on
                 while running with the health token)
  --register URL join limer's `discover` pool through its admin API (such as
                 http://127.0.0.1:2019), and share live updates with the other
                 servers there; limer's admin secret must be in
                 $LIMER_ADMIN_SECRET
  --service S    the pool's name (default: the file's name, without .qwe)

`app` takes the options of `run` except --host, --register, --service and --drain; its
port, by default one the system picks, answers only the window. `--open PATH`
is the page the window opens on (default /).

`mcp` takes --env-file, --policy, --allow-path, --no-build, --drain and `-- a b`.
Its stdout carries MCP's messages alone: `print` and the log go to stderr, and
`stdin`, `read_line` and `exit` are refused. It ends when stdin closes, or on
SIGTERM once the call in progress is answered (with --drain, at most that long).
With --serve [--port N] it serves the program's routes too, as `run` does, in the
same process; it then stops as `run` does, stdin closing as SIGTERM.";

// See quillo::alloc.
#[global_allocator]
static ALLOC: quillo::alloc::Mi = quillo::alloc::Mi;

fn main() {
    // Before anything is opened: descriptor 3 is systemd's socket, if it handed one over
    // (FEEDBACK130.md, Q-2130; branch feedback123-130).
    quillo::server::note_handed_over();
    let mut args: Vec<String> = std::env::args().collect();
    match quillo::binary::maybe_run_embedded(&mut args) {
        Ok(Some(code)) => std::process::exit(code),
        Ok(None) => {}
        Err(e) => {
            eprintln!("quillo: {}", e);
            std::process::exit(1);
        }
    }
    // `quillo run tool.qwe -- a b`: what follows is the program's, for `args()`
    // (FEEDBACK26.md, Q-202; branch feedback26-fixes).
    // `quillo mcp tool.qwe -- a b` too (FEEDBACK56.md, C.1; branch feedback56).
    if args.get(1).is_some_and(|c| c == "run" || c == "mcp" || c.ends_with(".qwe")) {
        if let Some(at) = args.iter().position(|a| a == "--") {
            let mut theirs = args.split_off(at + 1);
            args.pop();
            // `quillo run -- a.qwe x`: a `--` before the program ends the options, and the
            // program is the word after it (FEEDBACK31.md, Q-381; branch feedback27-35-fixes).
            let from = if args[1] == "run" || args[1] == "mcp" { 2 } else { 1 };
            let named = program_and_flags(&args[from..]).ok().is_some_and(|_| has_program(&args[from..]));
            if !named && !theirs.is_empty() {
                args.push(theirs.remove(0));
            }
            let _ = quillo::builtins::PROGRAM_ARGS.set(theirs);
        }
    }
    if let Some(usage) = help_asked(&args) {
        println!("{}", usage);
        std::process::exit(0);
    }
    // The window must run on the main thread (macOS requires it); the
    // program gets a thread of its own.
    if args.get(1).map(String::as_str) == Some("app") {
        std::process::exit(app(&args));
    }
    // Under `--sandbox` the program's thread asks this one to take the kernel's rules before it
    // takes them itself: a thread held by nothing would be the way out for whatever makes it run
    // a signal's handler. So this thread waits for that, and for nothing else, until the
    // program's thread ends, however it ends (FEEDBACK119.md, Q-1911; branch feedback119).
    struct Ended;
    impl Drop for Ended {
        fn drop(&mut self) {
            quillo::sandbox::main_done();
        }
    }
    let jobs = quillo::sandbox::main_waits();
    // Run on a thread with a roomy stack (see WORKER_STACK).
    let started = std::thread::Builder::new().stack_size(quillo::server::WORKER_STACK).spawn(move || {
        let _ended = Ended;
        real_main(args)
    });
    let child = match started {
        Ok(child) => child,
        // Said, rather than a panic: an account at its process limit, which counts every thread
        // of its processes, cannot start one more (found by CI, where the account had more than
        // the limit a test set; FEEDBACK41.md, Q-480).
        Err(e) => {
            eprintln!("quillo: cannot start: no thread can be made ({}){}", e, quillo::server::process_limit_note());
            std::process::exit(1);
        }
    };
    for job in jobs {
        job();
    }
    // A panic is a way out too: what runs beside the program stops with it (FEEDBACK31.md,
    // Q-382; branch feedback27-35-fixes).
    let code = child.join().unwrap_or(1);
    with::stop_all();
    std::process::exit(code);
}

/// The `.qwe` program a command names that is not there (Q-1654): `run`, `check`, `mcp`, `docs`,
/// `build`, `confirm`, `test`, `fcgi` or the program alone, its word found past the options and
/// their values.
fn missing_program(args: &[String]) -> Option<&str> {
    let cmd = args.get(1)?;
    let from = match cmd.as_str() {
        "run" | "check" | "mcp" | "docs" | "build" | "confirm" | "test" | "fcgi" => 2,
        "migrate" => 3,
        c if c.ends_with(".qwe") && !c.starts_with('-') => 1,
        _ => return None,
    };
    let mut i = from;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if a.starts_with('-') {
            i += if VALUE_OPTIONS.contains(&a) || a == "--policy" { 2 } else { 1 };
            continue;
        }
        if a.to_ascii_lowercase().ends_with(".qwe") {
            let p = std::path::Path::new(a);
            return (std::fs::symlink_metadata(p).is_err()).then_some(a);
        }
        return None;
    }
    None
}

/// Options of `run` and `app` that take a value: the word after one is its
/// value, not the program.
const VALUE_OPTIONS: &[&str] = &[
    "--host", "--port", "--listen", "--socket-mode", "--policy", "--workers", "--register", "--service", "--service-url", "--service-name", "--base",
    "--max-body", "--max-bodies", "--max-compute", "--max-memory", "--drain", "--max-tool-calls", "--allow-path", "--trust-proxy", "--live-per-client", "--max-connections", "--connections-per-client", "--allowed-hosts", "--instances", "--wt-port", "--h3-port", "--tls-cert", "--tls-key", "--tls-min", "--post-quantum", "--log", "--open", "--env-file",
    "--scale", "--join", "--with", "--with-env", "--allow-join", "--join-as", "--client-cert-header", "--user-header", "--program-root", "--max-js", "-o", "--output", "--data", "--target", "--seed", "--no-seed",
];

/// Options of `run`, `app` and `check` that take no value.
const FLAG_OPTIONS: &[&str] = &[
    "--watch", "--watch=reload", "--reload", "--no-check", "--split", "--as-service", "--no-wt", "--no-prefetch", "--no-view-cache",
    "--no-jobs", "--no-core-dumps", "--plain-http", "--https", "--http3", "--no-http3", "--metrics", "--query-stats", "--strict-null", "--describe", "--no-join", "--checked", "--no-build", "--client-cert-subject", "--binary", "--secure", "--sandbox",
];

/// What an unknown option was probably meant to be: the nearest known one
/// (FEEDBACK9.md, Q-070; branch feedback9-fixes).
fn meant(option: &str) -> String {
    if option == "-p" {
        return " (the port is `--port`)".to_string();
    }
    nearest(option, VALUE_OPTIONS.iter().chain(FLAG_OPTIONS))
}

fn nearest<'a>(option: &str, known: impl Iterator<Item = &'a &'a str>) -> String {
    // Never itself: `--strict-null` under `run` is no misspelling (FEEDBACK16.md, Q-140; branch
    // feedback20-fixes).
    let near = known
        .map(|o| (quillo::check::edit_distance(option, o), *o))
        .filter(|(d, o)| *d <= 2.max(o.len() / 4) && *o != option)
        .min();
    near.map_or_else(String::new, |(_, o)| format!(" (did you mean `{}`?)", o))
}

/// Whether `args` name a program: a word that is no option and no option's value.
fn has_program(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a.starts_with('-') {
            if VALUE_OPTIONS.contains(&a.as_str()) {
                i += 1;
            }
        } else {
            return true;
        }
        i += 1;
    }
    false
}

/// The program a command names and the options around it, wherever they
/// stand: the first argument that is neither an option nor an option's
/// value. A folder, or no program at all, is that folder's main.qwe, and
/// nothing else (FEEDBACK6.md, Q-058 and Q-059; branch feedback6-fixes).
fn program_and_flags(args: &[String]) -> Result<(String, Vec<String>), String> {
    let (program, flags) = word_and_flags(args)?;
    let mut named = program.unwrap_or_else(|| ".".to_string());
    // `quillo check main`: the file is `main.qwe`, as a `use` path without its extension is
    // (FEEDBACK45.md, Q-528; branch feedback40-43).
    if !Path::new(&named).exists() && Path::new(&format!("{}.qwe", named)).is_file() {
        named = format!("{}.qwe", named);
    }
    if Path::new(&named).is_dir() {
        let main = Path::new(&named).join("main.qwe");
        if !main.is_file() {
            // A folder of pages: said how to serve it (FEEDBACK36.md, Q-450; branch feedback36-39).
            let pages = Path::new(&named).join("index.html").is_file();
            let serve = if pages { format!("; to serve its files as they are, `quillo serve {}`", named) } else { String::new() };
            return Err(if named == "." {
                format!("no program: name a .qwe file, or add a main.qwe here{}", serve)
            } else {
                format!("no program: {} has no main.qwe; name a .qwe file{}", named, serve)
            });
        }
        return Ok((if named == "." { "main.qwe".to_string() } else { main.to_string_lossy().into_owned() }, flags));
    }
    // A file of another kind is said to be one, with how to serve it, rather than read as Quillo
    // and refused at its first character (FEEDBACK36.md, Q-450; branch feedback36-39).
    let ext = Path::new(&named).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let folder = Path::new(&named).parent().map(|p| p.to_string_lossy().into_owned()).filter(|p| !p.is_empty()).unwrap_or_else(|| ".".into());
    match ext.as_str() {
        "html" | "htm" => return Err(format!("{} is HTML, not a Quillo program: serve its folder as it is with `quillo serve {}`, or from a program with `route GET /file:path = files(\"{}\", file)`", named, folder, folder)),
        "md" | "markdown" => return Err(format!("{} is Markdown, not a Quillo program: show it as a page with `route GET / = markdown_page(read_file(\"{}\"))`, or serve its folder with `quillo serve {}`", named, named, folder)),
        "rs" | "qwer" => return Err(format!("{} is Rust, not a Quillo program: a program uses it with `use \"{}\"`, and calls its `pub fn`s", named, Path::new(&named).file_name().map_or(named.clone(), |n| n.to_string_lossy().into_owned()))),
        "css" | "js" | "mjs" | "json" | "txt" | "xml" | "csv" | "svg" => return Err(format!("{} is not a Quillo program (a .qwe file): serve it with `file(\"{}\")` in a route, or its folder with `quillo serve {}`", named, named, folder)),
        _ => {}
    }
    // The file the person named may be a pipe or a device of theirs, under /dev or /proc: read,
    // to the size a source may have (FEEDBACK71.md, Q-982; branch security).
    quillo::error::name_file(Path::new(&named));
    Ok((named, flags))
}

/// The first word that is neither an option nor an option's value, and the options around it
/// (the words after it among them, for the command to refuse): `program_and_flags`'s reading,
/// which `quillo serve` reads its folder by too (FEEDBACK55.md, Q-847; branch feedback55).
fn word_and_flags(args: &[String]) -> Result<(Option<String>, Vec<String>), String> {
    let mut program = None;
    let mut flags = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        // `--port=8081` is `--port 8081`, for each option that takes a value
        // (FEEDBACK9.md, Q-070; branch feedback9-fixes).
        if let Some((name, value)) = a.split_once('=').filter(|(n, _)| n.starts_with("--") && !FLAG_OPTIONS.contains(&a.as_str())) {
            if VALUE_OPTIONS.contains(&name) {
                flags.push(name.to_string());
                flags.push(value.to_string());
                i += 1;
                continue;
            }
            if FLAG_OPTIONS.contains(&name) {
                return Err(format!("`{}` takes no value: write `{}` alone", name, name));
            }
        }
        if a.starts_with('-') {
            flags.push(a.clone());
            if VALUE_OPTIONS.contains(&a.as_str()) {
                if let Some(v) = args.get(i + 1) {
                    // `--service-name --watch`: an option is no value, and would go unseen
                    // (FEEDBACK31.md, Q-381; branch feedback27-35-fixes).
                    if VALUE_OPTIONS.contains(&v.as_str()) || FLAG_OPTIONS.contains(&v.as_str()) || matches!(v.as_str(), "-w" | "-o" | "-h" | "--help") {
                        return Err(format!("`{}` needs a value, and `{}` is an option", a, v));
                    }
                    flags.push(v.clone());
                    i += 1;
                }
            }
        } else if program.is_none() {
            program = Some(a.clone());
        } else {
            flags.push(a.clone());
        }
        i += 1;
    }
    Ok((program, flags))
}

/// `quillo serve DIR`: the folder's files as they are, by a program of one route that is no file
/// in it (FEEDBACK36.md, Q-450; branch feedback36-39).
fn serve(args: &[String]) -> i32 {
    // Its options read as `run`'s are: `--port=8080`, and no option taken as a value
    // (FEEDBACK55.md, Q-847; branch feedback55).
    let (dir, flags) = match word_and_flags(args) {
        Ok(read) => read,
        Err(e) => {
            eprintln!("quillo: {}", e);
            return 2;
        }
    };
    let mut i = 0;
    while i < flags.len() {
        if VALUE_OPTIONS.contains(&flags[i].as_str()) {
            i += 1;
        } else if !flags[i].starts_with('-') {
            eprintln!("quillo: unknown argument `{}`: `serve` takes one folder", flags[i]);
            return 2;
        }
        i += 1;
    }
    let dir = dir.unwrap_or_else(|| ".".into());
    if !Path::new(&dir).is_dir() {
        eprintln!("quillo: {} is not a folder: `quillo serve` serves a folder's files", dir);
        return 2;
    }
    let program = Path::new(&dir).join(".quillo-serve.qwe");
    quillo::error::set_virtual(program.clone(), "route GET /file:path = files(\".\", file)\n".into());
    // Its URLs are its own (FEEDBACK55.md, Q-721; branch feedback55).
    quillo::builtins::SERVES_FOLDER.store(true, std::sync::atomic::Ordering::Relaxed);
    run(&program.to_string_lossy(), &flags)
}

/// `program_and_flags`, or the line that says why there is none (exit 2).
fn with_program(args: &[String], f: impl FnOnce(&str, &[String]) -> i32) -> i32 {
    match program_and_flags(args) {
        Ok((program, flags)) => f(&program, &flags),
        Err(e) => {
            eprintln!("quillo: {}", e);
            2
        }
    }
}

/// `with_program` for a command that takes one program and the options in
/// `known`. What it does not know is refused, as `run` refuses it: a misspelt
/// `--strict-null` would turn a check off, and a second program would go
/// unseen under `ok` (FEEDBACK16.md, Q-125; branch feedback20-fixes).
fn with_one_program(args: &[String], known: &[&str], f: impl FnOnce(&str, &[String]) -> i32) -> i32 {
    if args[2..].iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", USAGE);
        return 0;
    }
    with_program(&args[2..], |program, flags| {
        for a in flags {
            if known.contains(&a.as_str()) {
                continue;
            }
            if a.starts_with('-') {
                eprintln!("quillo: unknown option `{}` for `{}`{}", a, args[1], nearest(a, known.iter()));
            } else {
                eprintln!("quillo: unknown argument `{}`: `{}` takes one program", a, args[1]);
            }
            return 2;
        }
        f(program, flags)
    })
}

fn real_main(args: Vec<String>) -> i32 {
    // A program file that is not there, said one way for every command, with the folder it was
    // looked for in: four wordings, two with the OS's "(os error 2)" (FEEDBACK108.md, Q-1654;
    // branch feedback107-109).
    if let Some(p) = missing_program(&args) {
        let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_else(|_| ".".into());
        eprintln!("quillo: there is no {} here (in {})", p, cwd);
        return if args.get(1).is_some_and(|c| c == "confirm") { 2 } else { 1 };
    }
    match args.get(1).map(String::as_str) {
        Some("run") => with_program(&args[2..], run),
        // FastCGI (FEEDBACK41.md, Q-479; branch feedback40-43).
        Some("fcgi") => with_program(&args[2..], |f, flags| {
            FCGI.store(true, std::sync::atomic::Ordering::Relaxed);
            run(f, flags)
        }),
        // A debug adapter for editors, on stdin and stdout (src/debug.rs).
        Some("dap") => quillo::debug::serve(|l| run(&l.program, &l.args)),
        // The program's tools for an AI client, over stdio (FEEDBACK56.md, C.1; branch feedback56).
        Some("mcp") => with_program(&args[2..], mcp),
        // What the policy in force says, and where each value came from (FEEDBACK82.md, Q-1286;
        // branch feedback82-85).
        Some("policy") => policy_command(&args[2..]),
        Some("test") => quillo::testing::run(&args[2..]),
        Some("check") => {
            // Its terminal names the program's folder for a file not there (FEEDBACK108.md, Q-1619,
            // decided in review; branch feedback107-109).
            quillo::modules::FOLDER_SHOWN.store(true, std::sync::atomic::Ordering::Relaxed);
            // `--policy FILE`: what the program would be refused under it, said before a deploy
            // (FEEDBACK41.md, Q-478; branch feedback40-43).
            let mut rest = Vec::new();
            let mut policies = Vec::new();
            let mut i = 0;
            while i < args.len() {
                match args[i].strip_prefix("--policy=") {
                    Some(v) => policies.push(PathBuf::from(v)),
                    None if args[i] == "--policy" && i + 1 < args.len() && !args[i + 1].starts_with('-') => {
                        policies.push(PathBuf::from(&args[i + 1]));
                        i += 1;
                    }
                    // Its file left out (FEEDBACK45.md, Q-528; branch feedback40-43).
                    None if args[i] == "--policy" => {
                        eprintln!("quillo: `--policy` needs the policy's file: `quillo check main.qwe --policy policy.toml`");
                        return 2;
                    }
                    None => rest.push(args[i].clone()),
                }
                i += 1;
            }
            with_one_program(&rest, &["--strict-null", "--secure"], |f, flags| {
                if let Err(code) = with_policy(Path::new(f), &policies, !policies.is_empty()) {
                    return code;
                }
                let strict_null = flags.iter().any(|a| a == "--strict-null");
                // Each warning of a security risk is an error (FEEDBACK116.md, Q-1852; branch
                // feedback116).
                let secure = flags.iter().any(|a| a == "--secure");
                // Said to the process as `run --secure` says it, for what the check reads
                // outside the program's own text: a Rust file's reach (FEEDBACK119.md, Q-1914;
                // branch feedback119).
                if secure {
                    quillo::policy::say_secure();
                }
                check(f,quillo::check::Options { strict_null, css: true, secure, ..quillo::check::Options::plain() })
            })
        }
        // The program's API as OpenAPI, from its source (FEEDBACK10.md, Q-077;
        // branch feedback10-fixes).
        // `--mcp`: what an AI client is told of the program's tools, as its doors answer
        // (FEEDBACK56.md, Part D; branch feedback56).
        Some("docs") => docs(&args),
        // Not where the policy says `build = false`, which it did not read (FEEDBACK82.md, Q-1285,
        // found in review; branch feedback82-85).
        Some("build") => build_cmd(&args),
        // The `use`s a program's files need (src/modules.rs; branch feedback19-fixes).
        Some("fix") => with_one_program(&args, &[], |f, _| match quillo::modules::fix(Path::new(f)) {
            Ok(said) => {
                for s in &said {
                    println!("{}", s);
                }
                if said.is_empty() {
                    println!("{}: nothing to fix", f);
                }
                0
            }
            Err(e) => {
                eprintln!("quillo: {}", e);
                1
            }
        }),
        // Plugins from quillolang.org's catalog, into the program's folder.
        Some("install") => quillo::install::main(&args[2..]),
        // Paid packages (.qwep): license activation, removal, and sealing.
        Some("add") => quillo::packages::add_main(&args[2..]),
        Some("remove") => quillo::packages::remove_main(&args[2..]),
        Some("pack") => quillo::packages::pack_main(&args[2..]),
        // What the program's files reach, confirmed once per project (FEEDBACK83.md, Q-1300, Part
        // D; branch feedback82-85).
        Some("confirm") => quillo::confirm::main(&args[2..]),
        // The migration a program's declared tables need, drafted (FEEDBACK114.md, question 8;
        // branch feedback114-table).
        Some("migrate") => migrate_command(&args),
        // A program to start from (FEEDBACK34.md, Q-422; branch feedback27-35-fixes).
        Some("new") => quillo::new::main(&args[2..]),
        Some("serve") => serve(&args[2..]),
        // The classes the program writes, one a line, for a CSS tool beside it (FEEDBACK37.md,
        // Q-456; branch feedback36-39).
        Some("classes") => with_one_program(&args, &[], |f, _| {
            let mut files = Vec::new();
            match quillo::native::walk_program(Path::new(f), &mut |_, stmts| files.push(stmts.to_vec())) {
                Ok(_) => {
                    let refs: Vec<&[Stmt]> = files.iter().map(|s| s.as_slice()).collect();
                    for c in quillo::styles::written_classes(&refs) {
                        println!("{}", c);
                    }
                    0
                }
                Err(e) => {
                    eprintln!("quillo: {}", e);
                    1
                }
            }
        }),
        // `-i`: the prompts and the greeting, from a pipe too, as Python's `-i` (FEEDBACK31.md,
        // Q-388; branch feedback27-35-fixes).
        // Its one option: anything else is said, not passed over (FEEDBACK55.md, Q-852; branch
        // feedback55).
        Some("repl") => {
            if let Some(a) = args[2..].iter().find(|a| *a != "-i") {
                if a.starts_with('-') {
                    eprintln!("quillo: unknown option `{}` for `repl` (it takes -i)", a);
                } else if a.to_ascii_lowercase().ends_with(".qwe") {
                    eprintln!("quillo: unknown argument `{}`: `repl` takes no file; to run it: quillo run {}", a, a);
                } else {
                    eprintln!("quillo: unknown argument `{}`: `repl` takes no file", a);
                }
                return 2;
            }
            repl(args.len() > 2)
        }
        None => repl(false),
        Some("lsp") => quillo::lsp::Server::new().run(),
        Some("version" | "--version" | "-V") => {
            println!("quillo {}", quillo::version());
            0
        }
        Some("help" | "--help" | "-h") => {
            println!("{}", USAGE);
            0
        }
        // The same reading as `run`: `--log=off` is `--log off` here too
        // (FEEDBACK16.md, Q-139; branch feedback20-fixes).
        Some(f) if f.to_ascii_lowercase().ends_with(".qwe") => with_program(&args[1..], run),
        // A misspelt command is told the nearest, and a file given without `run` how to run it
        // (FEEDBACK31.md, Q-389; branch feedback27-35-fixes).
        Some(c) if !c.starts_with('-') => {
            let near = nearest(c, COMMANDS.iter());
            if Path::new(c).is_file() {
                eprintln!("quillo: unknown command `{}`{}; to run the file: quillo run {}", c, near, c);
            } else {
                eprintln!("quillo: unknown command `{}`{}; `quillo help` lists them", c, near);
            }
            2
        }
        // `quillo --watch main.qwe`: one line that says what to write, not the whole usage
        // (FEEDBACK55.md, Q-851; branch feedback55).
        Some(o) => {
            let name = o.split('=').next().unwrap_or(o);
            if VALUE_OPTIONS.contains(&name) || FLAG_OPTIONS.contains(&name) || name == "-w" {
                // A command written after the options is the one put first: `quillo --watch run
                // tool.qwe` is `quillo run --watch tool.qwe`, not `run` of a file named run.
                let rest = &args[1..];
                let mut i = 0;
                let mut named = None;
                while i < rest.len() {
                    let a = rest[i].as_str();
                    if VALUE_OPTIONS.contains(&a) {
                        i += 1;
                    } else if !a.starts_with('-') {
                        named = COMMANDS.contains(&a).then_some(i);
                        break;
                    }
                    i += 1;
                }
                let command = match named {
                    Some(at) => rest[at].as_str(),
                    None if name == "--strict-null" => "check",
                    None => "run",
                };
                let rest: Vec<String> = rest.iter().enumerate().filter(|(i, _)| Some(*i) != named).map(|(_, a)| shell_word(a)).collect();
                eprintln!("quillo: put the command first: `quillo {} {}`", command, rest.join(" "));
            } else {
                eprintln!("quillo: unknown option `{}`{}; `quillo help` lists the commands and their options", o, meant(name));
            }
            2
        }
    }
}

/// The options of `quillo build`.
const BUILD_OPTIONS: &[&str] = &["--max-js", "--binary", "-o", "--output", "--data", "--target", "--seed", "--no-seed", "--no-pages"];

fn build_cmd(args: &[String]) -> i32 {
    if args[2..].iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", USAGE);
        return 0;
    }
    with_program(&args[2..], |f, flags| {
        let mut max_js: Option<usize> = None;
        let mut binary = false;
        let mut output: Option<PathBuf> = None;
        let mut data_dir: Option<String> = None;
        let mut target: Option<String> = None;
        let mut seeds: Vec<String> = Vec::new();
        let mut no_seeds: Vec<String> = Vec::new();
        let mut extra_run_opts: Vec<String> = Vec::new();
        let mut pages = true;
        let mut i = 0;
        while i < flags.len() {
            let a = flags[i].as_str();
            match (a, flags.get(i + 1)) {
                // No route is asked for its page (FEEDBACK130.md, Q-2132; branch feedback123-130).
                ("--no-pages", _) => {
                    pages = false;
                    i += 1;
                }
                ("--max-js", Some(v)) => {
                    match quillo::client_cache::parse_byte_budget(v) {
                        Ok(n) => max_js = Some(n),
                        Err(e) => {
                            eprintln!("quillo: {}", e);
                            return 2;
                        }
                    }
                    i += 2;
                }
                ("--max-js", None) => {
                    eprintln!("quillo: `--max-js` needs a byte size");
                    return 2;
                }
                ("--binary", _) => {
                    binary = true;
                    i += 1;
                }
                ("-o" | "--output", Some(v)) => {
                    output = Some(PathBuf::from(v));
                    i += 2;
                }
                ("-o" | "--output", None) => {
                    eprintln!("quillo: `{}` needs a file path", a);
                    return 2;
                }
                ("--data", Some(v)) => {
                    data_dir = Some(v.clone());
                    i += 2;
                }
                ("--data", None) => {
                    eprintln!("quillo: `--data` needs a folder");
                    return 2;
                }
                ("--target", Some(v)) => {
                    target = Some(v.clone());
                    i += 2;
                }
                ("--target", None) => {
                    eprintln!("quillo: `--target` needs a platform (such as `linux-x86_64`)");
                    return 2;
                }
                // What the program writes ships only when named (FEEDBACK107.md, Q-1582; branch
                // feedback107-109).
                ("--seed", Some(v)) => {
                    seeds.push(v.clone());
                    i += 2;
                }
                ("--seed", None) => {
                    eprintln!("quillo: `--seed` needs a file or folder of the program");
                    return 2;
                }
                ("--no-seed", Some(v)) => {
                    no_seeds.push(v.clone());
                    i += 2;
                }
                ("--no-seed", None) => {
                    eprintln!("quillo: `--no-seed` needs a database file of the program");
                    return 2;
                }
                _ if VALUE_OPTIONS.contains(&a) => {
                    if matches!(a, "--policy" | "--allow-path") {
                        // accepted for `build --binary`
                    }
                    let Some(v) = flags.get(i + 1) else {
                        eprintln!("quillo: `{}` needs a value", a);
                        return 2;
                    };
                    extra_run_opts.push(a.to_string());
                    extra_run_opts.push(v.clone());
                    i += 2;
                }
                _ if FLAG_OPTIONS.contains(&a) && !matches!(a, "--strict-null" | "--checked" | "--watch" | "--watch=reload" | "--reload") => {
                    // The build's own check is held to it, and the program built starts with it
                    // (FEEDBACK116.md, Q-1852; branch feedback116).
                    if a == "--secure" {
                        quillo::policy::say_secure();
                    }
                    extra_run_opts.push(a.to_string());
                    i += 1;
                }
                _ if a.starts_with('-') => {
                    eprintln!("quillo: unknown option `{}` for `build`{}", a, nearest(a, BUILD_OPTIONS.iter()));
                    return 2;
                }
                _ => {
                    eprintln!("quillo: unknown argument `{}`: `build` takes one program", a);
                    return 2;
                }
            }
        }
        // A plain build runs no check and starts nothing: nothing there for it to hold.
        if !binary && extra_run_opts.iter().any(|o| o == "--secure") {
            eprintln!("quillo: `--secure` goes with `--binary`: the build's check is then held to it, and the program built starts with it (to check alone: quillo check {} --secure)", f);
            return 2;
        }
        if !binary && !extra_run_opts.is_empty() {
            let opt = &extra_run_opts[0];
            eprintln!("quillo: unknown option `{}` for `build`{}", opt, nearest(opt, BUILD_OPTIONS.iter()));
            return 2;
        }
        if !binary && (output.is_some() || data_dir.is_some() || target.is_some() || !seeds.is_empty() || !no_seeds.is_empty()) {
            eprintln!("quillo: `-o`/`--output`, `--data`, `--target`, `--seed` and `--no-seed` require `--binary`");
            return 2;
        }
        if !binary {
            // Leave existing non-binary behavior intact.
        } else if let Some(ref t) = target {
            if let Err(e) = quillo::binary::parse_target(t) {
                eprintln!("quillo: {}", e);
                return 2;
            }
        }
        let cross_target = target.as_deref().is_some_and(|t| {
            let spec = quillo::binary::parse_target(t).ok();
            spec.is_some() && spec != quillo::binary::host_target()
        });
        let main = Path::new(f);
        if let Err(code) = with_policy(main, &[], false).and_then(|()| match quillo::policy::get().build_from.as_ref() {
            Some(from) if !quillo::policy::get().build => {
                eprintln!("quillo: no build here: the policy {} says build = false", from.display());
                Err(2)
            }
            _ => Ok(()),
        }) {
            return code;
        }
        let libs = if cross_target {
            Vec::new()
        } else {
            match quillo::native::build_all(main) {
                Ok(libs) => libs,
                Err(e) => {
                    eprintln!("quillo: {}", e);
                    return 1;
                }
            }
        };
        for l in &libs {
            println!("built {}", l.display());
        }
        let mut has_client = false;
        if let Err(e) = quillo::native::walk_program(main, &mut |_, stmts| {
            for st in stmts {
                match st {
                    Stmt::Route(_) => has_client = true,
                    Stmt::Fn(d) if d.component => has_client = true,
                    _ => {}
                }
            }
        }) {
            eprintln!("quillo: {}", e);
            return 1;
        }
        if !has_client && !binary {
            if libs.is_empty() && max_js.is_none() {
                println!("{} uses no .qwer files: nothing to build", f);
            }
            return 0;
        }
        if has_client {
            let dir = main.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let env_file = dir.join(".env");
            if let Err(e) = quillo::dotenv::load_into_process(&env_file, false) {
                eprintln!("quillo: {}", e);
                return 2;
            }
            if let Err(code) = quillo::confirm::at_start(main, false) {
                return code;
            }
            struct RebuildReset;
            impl Drop for RebuildReset {
                fn drop(&mut self) {
                    quillo::client::REBUILD_CLIENT_CACHE.store(false, std::sync::atomic::Ordering::Relaxed);
                }
            }
            quillo::client::REBUILD_CLIENT_CACHE.store(true, std::sync::atomic::Ordering::Relaxed);
            let _reset = RebuildReset;
            if let Err(e) = quillo::builtins::quillo_layout_dir(dir) {
                eprintln!("quillo: {}", e);
                return 1;
            }
            let mut interp = Interp::new(dir);
            if let Err(e) = interp.load_file(main) {
                if !binary && max_js.is_none() && !libs.is_empty() {
                    // Not through a link `.quillo` or `.quillo/client` is (FEEDBACK107.md, Q-1583;
                    // branch feedback107-109).
                    // Said, but not a failure: the build skips the cache as before (Q-1583's
                    // third review).
                    if let Err(why) = quillo::client_cache::remove_cache(dir) {
                        eprintln!("quillo: {}", why);
                    }
                    eprintln!("quillo: skipping .quillo/client cache: {:#}", e);
                    return 0;
                }
                eprintln!("quillo: {:#}", e);
                return 1;
            }
            if let Err(e) = quillo::builtins::quillo_layout(&interp) {
                eprintln!("quillo: {}", e);
                return 1;
            }
            // Each page that can be asked for with nothing known of a visitor, so that its
            // bundle is kept under what it rendered (FEEDBACK130.md, Q-2132; branch
            // feedback123-130).
            let rendered = if pages { quillo::client_cache::render_pages(&mut interp) } else { Vec::new() };
            if let Err(e) = quillo::client_cache::build_and_write(&interp, max_js) {
                eprintln!("quillo: {}", e);
                return 1;
            }
            for line in quillo::client_cache::rendered_said(&rendered) {
                println!("{}", line);
            }
        }
        if binary {
            if let Err(e) = quillo::binary::build_binary(
                main,
                quillo::binary::BinaryBuildOptions {
                    output,
                    data_dir,
                    target,
                    run_opts: extra_run_opts,
                    has_client,
                    seeds,
                    no_seeds,
                },
            ) {
                eprintln!("quillo: {}", e);
                return 1;
            }
        }
        0
    })
}

/// The options of `quillo docs`: `--mcp`, and with it the policy and the name the doors run under.
const DOCS_OPTIONS: &[&str] = &["--mcp", "--policy", "--service-name"];

/// `quillo docs main.qwe`: the program's API as OpenAPI, from its source. With `--mcp`, what an AI
/// client is told of its tools, as its doors answer (`mcp::served`): under the policy they run
/// under, the files beside it and `--policy`'s, as `quillo check` reads them, so that it prints
/// nothing for a program they would refuse; and over HTTP under `--service-name`'s name, as
/// `quillo run --service-name` serves it (FEEDBACK56.md, Part D, found in review; branch
/// feedback56).
fn docs(args: &[String]) -> i32 {
    if args[2..].iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", USAGE);
        return 0;
    }
    with_program(&args[2..], |f, flags| {
        let (mut mcp, mut policies, mut name) = (false, Vec::new(), None);
        let mut i = 0;
        while i < flags.len() {
            let a = flags[i].as_str();
            match (a, flags.get(i + 1)) {
                ("--mcp", _) => mcp = true,
                ("--policy", Some(v)) => policies.push(PathBuf::from(v)),
                ("--service-name", Some(v)) => name = Some(v.clone()),
                ("--policy" | "--service-name", None) => {
                    eprintln!("quillo: `{}` needs a value", a);
                    return 2;
                }
                _ if a.starts_with('-') => {
                    eprintln!("quillo: unknown option `{}` for `docs`{}", a, nearest(a, DOCS_OPTIONS.iter()));
                    return 2;
                }
                _ => {
                    eprintln!("quillo: unknown argument `{}`: `docs` takes one program", a);
                    return 2;
                }
            }
            i += if a == "--mcp" { 1 } else { 2 };
        }
        if !mcp && (!policies.is_empty() || name.is_some()) {
            eprintln!("quillo: `--policy` and `--service-name` are for `quillo docs --mcp`: the OpenAPI document is the program's as written");
            return 2;
        }
        let doc = if mcp {
            if let Err(code) = with_policy(Path::new(f), &policies, !policies.is_empty()) {
                return code;
            }
            if let Some(n) = &name {
                quillo::service::serve_as(n);
            }
            quillo::mcp::served(Path::new(f))
        } else {
            quillo::describe::of_source(Path::new(f)).map_err(|e| e.to_string())
        };
        match doc {
            Ok(doc) => {
                println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
                0
            }
            Err(e) => {
                eprintln!("quillo: {}", e);
                1
            }
        }
    })
}

/// The commands, for the nearest to a misspelt one (FEEDBACK31.md, Q-389; `serve`, `classes` and
/// `fcgi` too: FEEDBACK55.md, Q-852; branch feedback55; `mcp`: FEEDBACK56.md, C.1; branch
/// feedback56).
const COMMANDS: &[&str] = &["run", "check", "test", "docs", "build", "fix", "install", "add", "remove", "pack", "repl", "lsp", "dap", "app", "new", "serve", "classes", "fcgi", "mcp", "policy", "confirm", "migrate", "version", "help"];

const MIGRATE_USAGE: &str = "\
usage: quillo migrate draft [<file.qwe>] [--policy FILE] [--env-file F] [--allow-path P] [--no-build]

Drafts the migration the program's `table` declarations need. The program is checked and its
top level run, as `quillo run` starts it (its `db.open`, and `db.migrate()` with the files that
are there); its database is then asked for each declared table. For a table that is not there
a `create table` is written, and for a field with no column an `alter table ... add column`,
in the words of that database (SQLite, PostgreSQL, MySQL or MariaDB), into the folder
`db.migrate()` reads, as NNN_name.sql.draft, numbered after the last migration.

Nothing is run: `db.migrate()` reads `.sql` files only. Read the draft, change what is not
right (a column's type and default are a guess from the field's type: int, str, bool, dec,
float; a field of another type is left as a comment), then take `.draft` off its name.

exit: 0 a draft was written, or there is nothing to draft; 1 the program does not check or
start, its database cannot be asked, or a draft is there already; 2 the command is not right";

/// The options of `quillo migrate draft`.
const MIGRATE_OPTIONS: &[&str] = &["--env-file", "--policy", "--allow-path", "--no-build"];

/// `quillo migrate draft [main.qwe]`: what the program's declared tables lack in its database,
/// written as a migration to review (`migrate::draft_to_file`). The program is started as
/// `quillo mcp` starts one: its policy, its `.env`, its quillo.confirmed, its check, then its
/// top level, which opens the database and runs the migrations that are there. It serves
/// nothing (FEEDBACK114.md, question 8, the user's decision of 2026-12-10; branch
/// feedback114-table).
fn migrate_command(args: &[String]) -> i32 {
    match args.get(2).map(String::as_str) {
        Some("draft") => {}
        // `-h` and `--help` were answered before any command is read (`help_asked`).
        Some(other) => {
            eprintln!("quillo: `migrate` has one command, `draft`, not `{}`: quillo migrate draft [<file.qwe>]", other);
            return 2;
        }
        None => {
            eprintln!("{}", MIGRATE_USAGE);
            return 2;
        }
    }
    with_program(&args[3..], |file, flags| {
        let mut i = 0;
        while i < flags.len() {
            let f = flags[i].as_str();
            if !MIGRATE_OPTIONS.contains(&f) {
                if f.starts_with('-') {
                    eprintln!("quillo: unknown option `{}` for `migrate draft`{}", f, nearest(f, MIGRATE_OPTIONS.iter()));
                } else {
                    eprintln!("quillo: unknown argument `{}`: `migrate draft` takes one program", f);
                }
                return 2;
            }
            i += if VALUE_OPTIONS.contains(&f) { 2 } else { 1 };
        }
        let mut o = match run_options(flags) {
            Ok(o) => o,
            Err(code) => return code,
        };
        if let Err(code) = with_policy(Path::new(file), &o.policies, true) {
            return code;
        }
        if let Err(code) = sandbox_not_here("quillo migrate").and_then(|()| policy_run(&mut o, flags)) {
            return code;
        }
        quillo::policy::get().hold_limits();
        if let Err(code) = before_the_program(file, &o) {
            return code;
        }
        if let Err(code) = quillo::confirm::at_start(Path::new(file), false) {
            return code;
        }
        if let Ok(files) = quillo::native::rust_files(Path::new(file)) {
            quillo::native::prebuild(&files);
        }
        let path = Path::new(file);
        let analysis = quillo::check::check_file_opts(path, Default::default(), quillo::check::Options::plain());
        for d in &analysis.diagnostics {
            eprintln!("{}", d);
        }
        if analysis.errors().next().is_some() {
            return 1;
        }
        // The folder's layout (`.quillo`) was judged by `before_the_program`.
        let base = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        // The gaps are this command's to read: they do not stop the top level's load.
        quillo::table::DRAFTING.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut interp = Interp::new(base);
        let loaded = interp.load_file(path);
        // A top level that stopped may have stopped at the table that is not there (a row it
        // puts in as it starts): what the tables declared before it lack is drafted all the same.
        match (quillo::migrate::draft_to_file(&mut interp, path), loaded) {
            (Ok((said, _)), Ok(_)) => {
                println!("{}", said);
                0
            }
            // Drafted: the stop is said, and may be the draft's to end.
            (Ok((said, true)), Err(e)) => {
                eprintln!("quillo: the program's top level stopped: {:#}", e);
                println!("{}", said);
                0
            }
            (Ok((_, false)), Err(e)) => {
                eprintln!("quillo: {:#}", e);
                1
            }
            (Err(why), Ok(_)) => {
                eprintln!("quillo: {}", why);
                1
            }
            (Err(why), Err(e)) => {
                eprintln!("quillo: {:#}", e);
                eprintln!("quillo: {}", why);
                1
            }
        }
    })
}

/// The options of `quillo policy`.
const POLICY_OPTIONS: &[&str] = &["--policy"];

/// `quillo policy [main.qwe] [--policy FILE]...`: the layers a program would run under, the places
/// that had none, and each setting in force with the file it came from, read as `quillo run` reads
/// them; a host can run it from inside an account to see that its file is seen (FEEDBACK82.md,
/// Q-1286; branch feedback82-85). Exit 1 when a layer that was asked for is not there (a file
/// `include` or `QUILLO_POLICY_PATH` names, the variable `require_path` asks for), 2 when one is
/// there but cannot be read or says what a policy does not, so that it can be a health check.
fn policy_command(args: &[String]) -> i32 {
    let mut policies = Vec::new();
    let mut program = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(v) = a.strip_prefix("--policy=") {
            policies.push(PathBuf::from(v));
        } else if a == "--policy" {
            match args.get(i + 1) {
                Some(v) if !v.starts_with('-') => {
                    policies.push(PathBuf::from(v));
                    i += 1;
                }
                _ => {
                    eprintln!("quillo: `--policy` needs the policy's file: `quillo policy main.qwe --policy policy.toml`");
                    return 2;
                }
            }
        } else if a.starts_with('-') {
            eprintln!("quillo: unknown option `{}` for `policy`{}", a, nearest(a, POLICY_OPTIONS.iter()));
            return 2;
        } else if program.is_none() {
            program = Some(a.clone());
        } else {
            eprintln!("quillo: unknown argument `{}`: `policy` takes one program", a);
            return 2;
        }
        i += 1;
    }
    // No program needed: a folder, or none, is its main.qwe's, whose folder may hold quillo.policy.
    let named = program.unwrap_or_else(|| ".".into());
    let main = if Path::new(&named).is_dir() { Path::new(&named).join("main.qwe") } else { PathBuf::from(&named) };
    match quillo::policy::load_layers(&main, &policies) {
        Ok(p) => {
            println!("the policy for {}", main.display());
            println!("{}", p.report());
            // What `--sandbox` would hold here, where a layer asks for it (FEEDBACK119.md, Q-1911;
            // branch feedback119).
            if p.run.sandbox != 0 {
                println!("{}", quillo::sandbox::here().says());
            }
            0
        }
        Err(e) => {
            eprintln!("quillo: {}", e.message);
            if e.missing {
                1
            } else {
                2
            }
        }
    }
}

/// The options of `run` that `quillo mcp` takes: those about the program, not about serving it.
const MCP_OPTIONS: &[&str] = &["--env-file", "--policy", "--allow-path", "--no-build", "--drain", "--secure"];

/// `quillo mcp main.qwe`: the program's tools (`fn mcp`, `server fn mcp`) for an AI client on this
/// machine, which starts it, over stdio (FEEDBACK56.md, C.1; branch feedback56). Checked first and
/// its top level run, as `quillo run` does it; then MCP's messages are read on stdin and answered
/// on stdout, which carries nothing else. No routes are served, and there are no tokens: the user
/// who starts it is the caller.
/// `--serve [--port N]`: the routes too, as `quillo run` serves them, in the same process, the
/// stdio door's caller still the user who started it: a tool that drives the program's own pages
/// needed a `quillo run` beside it (FEEDBACK85.md, Q-1347; branch feedback82-85).
fn mcp(file: &str, flags: &[String]) -> i32 {
    let serve = flags.iter().any(|f| f == "--serve");
    // Its check and its start are held as `quillo run --secure`'s (FEEDBACK116.md, Q-1852;
    // branch feedback116).
    if flags.iter().any(|f| f == "--secure") {
        quillo::policy::say_secure();
    }
    let flags: Vec<String> = flags.iter().filter(|f| *f != "--serve").cloned().collect();
    let flags = &flags[..];
    let mut i = 0;
    while i < flags.len() {
        let f = flags[i].as_str();
        if f == "--port" && serve {
            i += 2;
            continue;
        }
        if f == "--port" {
            eprintln!("quillo: `--port` goes with `--serve`, which serves the program's routes beside its tools: quillo mcp {} --serve --port N", file);
            return 2;
        }
        if !MCP_OPTIONS.contains(&f) {
            if VALUE_OPTIONS.contains(&f) || FLAG_OPTIONS.contains(&f) || f == "-w" {
                eprintln!("quillo: `{}` is not for `quillo mcp`: it takes --env-file, --policy, --allow-path, --no-build and --drain, and --serve [--port N] to serve its routes too", f);
            } else if f.starts_with('-') {
                eprintln!("quillo: unknown option `{}` for `mcp`{}", f, nearest(f, MCP_OPTIONS.iter()));
            } else {
                eprintln!("quillo: unknown argument `{}`: `mcp` takes one program; its own arguments go after `--`", f);
            }
            return 2;
        }
        i += if VALUE_OPTIONS.contains(&f) { 2 } else { 1 };
    }
    // First: from here on nothing but MCP's messages reaches the client's stdout.
    let mut out = quillo::mcp::take_stdout();
    // Serving, a stop is `quillo run`'s: once the requests in progress and the call in progress are
    // answered (see `serve_beside`).
    if serve {
        install_stop();
    } else {
        let _ = ctrlc::set_handler(quillo::mcp::stop_asked);
    }
    let o = match run_options(flags) {
        Ok(o) => o,
        Err(code) => return code,
    };
    if let Err(code) = with_policy(Path::new(file), &o.policies, true) {
        return code;
    }
    if let Err(code) = sandbox_not_here("quillo mcp") {
        return code;
    }
    // Its `--allow-path` held to `[fs] paths`, and `[env] set` (FEEDBACK82.md, Q-1280; branch
    // feedback82-85).
    let mut o = o;
    // Serving, held as `quillo run` is: its workers and body too (FEEDBACK85.md, Q-1347).
    if let Err(code) = if serve { policy_in_force(&mut o, flags) } else { policy_run(&mut o, flags) } {
        return code;
    }
    if serve && quillo::policy::get().run_forced("listen").is_some() {
        let f = quillo::policy::get().origin_of("run.listen").map_or_else(|| "the policy".to_string(), |f| f.display().to_string());
        eprintln!("quillo: the policy {} has the program listen on a Unix socket only (run.listen = \"unix\"), and `quillo mcp --serve` listens on a port: serve it with quillo run --listen unix:PATH", f);
        return 2;
    }
    // The policy's limits, held as `run_program` holds them: how long a call may compute, and
    // how long a message may be (found in review: they were not read here).
    let policy = quillo::policy::get();
    policy.hold_limits();
    if let Err(code) = secure_start(file, &o, flags, serve, false).and_then(|()| before_the_program(file, &o)).and_then(|()| secure_start(file, &o, flags, serve, true)) {
        return code;
    }
    // Held to its quillo.confirmed as `quillo run` is; never asked, as stdin is the client's
    // (FEEDBACK83.md, Q-1300; branch feedback82-85).
    if let Err(code) = quillo::confirm::at_start(Path::new(file), false) {
        return code;
    }
    if let Ok(files) = quillo::native::rust_files(Path::new(file)) {
        quillo::native::prebuild(&files);
    }
    let path = Path::new(file);
    // Checked as `quillo run` checks it, and a program with errors does not start the door. The
    // tools are the checker's reading of it (src/mcp.rs).
    let analysis = quillo::check::check_file_opts(path, Default::default(), quillo::check::Options::plain());
    for d in &analysis.diagnostics {
        eprintln!("{}", d);
    }
    if analysis.errors().next().is_some() {
        if !analysis.syntax_errors.is_empty() {
            eprintln!("note: {}", quillo::error::which_quillo());
        }
        return 1;
    }
    let tools = quillo::mcp::tools(&analysis);
    if tools.is_empty() {
        eprintln!("quillo: {} has no tools: a function is one when it is declared `fn mcp name(...)`", file);
    }
    // A taken file's tool, offered only where it was confirmed, as `quillo run`'s door offers it
    // (`mcp::open_door`): the door on stdio listed and ran one confirmed for nothing, on its own
    // and beside the routes (FEEDBACK83.md, Q-1301, found by the coverage tests; branch
    // feedback82-85).
    let tools: Vec<quillo::mcp::Tool> = tools.into_iter().filter(|t| quillo::confirm::tool_ok(&t.name)).collect();
    let base = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if serve {
        return serve_beside(path, stem, tools, o, out);
    }
    quillo::service::serve_as(&stem);
    // stdin is the client's from the start: `stdin`, `read_line` and `exit` are refused as in any
    // program that serves, at the top level too, where one would take the client's first message.
    quillo::value::SERVING.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Err(e) = quillo::builtins::quillo_layout_dir(base) {
        eprintln!("quillo: {}", e);
        return 1;
    }
    let mut interp = Interp::new(base);
    if let Err(e) = interp.load_file(path) {
        eprintln!("quillo: {:#}", e);
        return 1;
    }
    if let Err(e) = quillo::builtins::quillo_layout(&interp) {
        eprintln!("quillo: {}", e);
        return 1;
    }
    // What a builtin's error says is hidden from the client, as from a visitor, and logged.
    quillo::value::HIDING.store(true, std::sync::atomic::Ordering::Relaxed);
    // Its `//!` block too, told to the client after Quillo's lines (FEEDBACK56.md, Part D; branch
    // feedback56).
    let mut door = quillo::mcp::Door::of_program(path, stem, tools, false);
    if let Some(b) = policy.max_body {
        door.most = door.most.min(b);
    }
    let stdin = io::stdin();
    let mut input = stdin.lock();
    quillo::mcp::serve_stdio(&door, &mut interp, &mut input, &mut *out)
}

/// `quillo mcp --serve`: the program loaded once, as `quillo run` loads it, its routes served on a
/// thread of their own, and its tools answered on stdio by an interpreter of the same program, as
/// a request's is: one program's data, one top level run. stdin closing stops it as SIGTERM stops
/// `quillo run`: once the requests in progress are answered (`--drain` gives that a limit), and
/// the call in progress (FEEDBACK85.md, Q-1347; branch feedback82-85).
fn serve_beside(path: &Path, stem: String, tools: Vec<quillo::mcp::Tool>, mut o: RunOptions, mut out: Box<dyn std::io::Write + Send>) -> i32 {
    // Checked once, above.
    o.checked = true;
    o.tools = Some(tools.clone());
    let host = o.host.clone().unwrap_or_else(|| "127.0.0.1".into());
    let port = o.port.clone().unwrap_or_else(|| std::env::var("PORT").unwrap_or_else(|_| "8080".into()));
    // stdin is the client's from the start, as on the door alone.
    quillo::value::SERVING.store(true, std::sync::atomic::Ordering::Relaxed);
    let app = match load(path, &o) {
        Ok(Some(app)) => app,
        Ok(None) => return 0,
        Err(code) => return code,
    };
    let Some(mut interp) = app.fork_loaded() else { return 1 };
    let listener = match quillo::server::bind_tcp(&format!("{}:{}", host, port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("quillo: {}", quillo::server::listen_failed(&format!("{}:{}", host, port), &e));
            return 1;
        }
    };
    stop_on_signal_with(None, None);
    let workers = o.workers;
    let shown = path.display().to_string();
    // The server ends once a stop has drained it; the process with it, once the door has answered
    // the call in progress.
    std::thread::Builder::new()
        .name("quillo-serve".into())
        .stack_size(quillo::server::WORKER_STACK)
        .spawn(move || {
            // What failed is said, as `quillo run` says it: "Too many open files" alone named
            // neither the server nor the program (FEEDBACK85.md, Q-1347, found by the coverage
            // tests; branch feedback82-85).
            let code = match quillo::server::serve_bound(app, listener, workers) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("quillo: cannot start the server for {}: {}", shown, e);
                    1
                }
            };
            quillo::mcp::stop_after_call();
            while quillo::mcp::busy() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            with::stop_all();
            std::process::exit(code.max(DOOR_CODE.load(std::sync::atomic::Ordering::SeqCst)));
        })
        .expect("a thread for the server");
    quillo::value::HIDING.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut door = quillo::mcp::Door::of_program(path, stem, tools, false);
    if let Some(b) = quillo::policy::get().max_body {
        door.most = door.most.min(b);
    }
    // Its calls take the routes' lock, which the server's start gives up (FEEDBACK85.md, Q-1347,
    // found by the coverage tests; branch feedback82-85).
    door.beside = true;
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let code = quillo::mcp::serve_stdio(&door, &mut interp, &mut input, &mut *out);
    DOOR_CODE.store(code, std::sync::atomic::Ordering::SeqCst);
    // The client is gone: the routes stop as at SIGTERM, and the server's thread ends the process.
    begin_stop(false);
    loop {
        std::thread::park();
    }
}

/// How `quillo mcp --serve`'s stdio door ended, for the process's exit status.
static DOOR_CODE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// `-h` or `--help` after a command (or a program's file), wherever it stands: the command's usage,
/// on stdout, read before anything else, so that `run -h` needs no main.qwe and `lsp --help` starts
/// no server (FEEDBACK55.md, Q-851; branch feedback55).
fn help_asked(args: &[String]) -> Option<&'static str> {
    let c = args.get(1)?.as_str();
    if !COMMANDS.contains(&c) && !c.to_ascii_lowercase().ends_with(".qwe") {
        return None;
    }
    args[2..].iter().any(|a| a == "-h" || a == "--help").then(|| match c {
        "install" => quillo::install::USAGE,
        "add" => quillo::packages::ADD_USAGE,
        "remove" => quillo::packages::REMOVE_USAGE,
        "pack" => quillo::packages::PACK_USAGE,
        "new" => quillo::new::USAGE,
        "confirm" => quillo::confirm::USAGE,
        "test" => quillo::testing::USAGE,
        "migrate" => MIGRATE_USAGE,
        _ => USAGE,
    })
}

/// A word as a shell takes it back.
fn shell_word(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./=:,@".contains(&b)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(feature = "app")]
fn app(args: &[String]) -> i32 {
    with_program(&args[2..], desktop::main)
}

#[cfg(not(feature = "app"))]
fn app(_: &[String]) -> i32 {
    eprintln!("quillo: this quillo was built without windows; build it with `cargo build --release --features app`");
    2
}

/// The options of `run` (and of `app`, which takes some of them).
struct RunOptions {
    host: Option<String>,
    port: Option<String>,
    /// `--policy FILE`s, layers between the host's and the program's (FEEDBACK41.md, Q-478).
    policies: Vec<PathBuf>,
    /// `--listen unix:PATH` (FEEDBACK41.md, Q-479; branch feedback40-43).
    listen: Option<PathBuf>,
    socket_mode: u32,
    workers: usize,
    watch: bool,
    https: bool,
    http3: bool,
    no_http3: bool,
    h3_port: Option<u16>,
    reload: bool,
    static_check: bool,
    /// The whole program, services and all, was checked before `--split` started them: the
    /// first load does not check it again (FEEDBACK40.md, Q-473; branch feedback40-43).
    checked: bool,
    register: Option<String>,
    service: Option<String>,
    max_body: usize,
    instances: usize,
    /// What the instances of this start share of the program's browser code: one build, and each
    /// page's bundle and sheet by its name (FEEDBACK130.md, Q-2131 and Q-2135; branch
    /// feedback123-130). None for one instance.
    client_pool: Option<std::sync::Arc<quillo::client::Pool>>,
    /// Where services run that do not run here (`--service-url name=url`).
    service_urls: Vec<(String, String)>,
    /// The path the program is served under (`--base /shop`), as a mounted one is.
    base: Option<String>,
    /// Each service its own process (`--split`).
    split: bool,
    /// Run as a service (`--as-service`): server fns only for other services.
    as_service: bool,
    /// `--program-root DIR`, from the app that starts a service apart: its folder, where its
    /// `quillo.confirmed` and its private names' tags are; taken only with `--as-service`, and
    /// never from the environment, which `.env` can set (FEEDBACK83.md, Q-1300, found in review 2;
    /// branch feedback82-85).
    program_root: Option<PathBuf>,
    /// The service this is, when not its file's name (`--service-name`).
    service_name: Option<String>,
    /// The `.env` to read, when not the one beside the program (`--env-file`).
    env_file: Option<String>,
    /// Copies of a service under `--split` (`--scale risk=3`).
    scale: Vec<(String, usize)>,
    /// The app this copy of a service joins (`--join http://app:8080`).
    join: Option<String>,
    /// Commands run beside the program and stopped with it (`--with`).
    with: Vec<String>,
    /// The program's tools, when `--split` checked it before its services started (FEEDBACK56.md,
    /// C.2; branch feedback56).
    tools: Option<Vec<quillo::mcp::Tool>>,
    /// A flag that answers over HTTP was given (`--metrics`, `--describe`, `--query-stats`): the
    /// program listens, whatever else it serves (FEEDBACK72.md, Q-1011; branch feedback72-81).
    asks_port: bool,
    /// `--trust-proxy`'s networks and `--allow-path`'s folders (links followed), put in force once
    /// the policy has held them to its own (`policy_run`), and whether `--client-cert-header` or
    /// `--user-header` was given, which need a proxy trusted (FEEDBACK82.md, Q-1280; branch
    /// feedback82-85).
    trust_proxy: Option<Vec<quillo::policy::Net>>,
    allow_paths: Vec<PathBuf>,
    identity_named: bool,
}

fn run_options(flags: &[String]) -> Result<RunOptions, i32> {
    let mut o = RunOptions {
        host: None,
        port: None,
        listen: None,
        socket_mode: 0o600,
        policies: Vec::new(),
        workers: 64,
        watch: false,
        https: false,
        http3: false,
        no_http3: false,
        h3_port: None,
        reload: false,
        static_check: true,
        checked: false,
        register: None,
        service: None,
        max_body: quillo::server::MAX_BODY,
        instances: 1,
        client_pool: None,
        service_urls: Vec::new(),
        base: None,
        program_root: None,
        split: false,
        as_service: false,
        service_name: None,
        env_file: None,
        scale: Vec::new(),
        join: None,
        with: Vec::new(),
        tools: None,
        asks_port: false,
        trust_proxy: None,
        allow_paths: Vec::new(),
        identity_named: false,
    };
    let mut tls: (Option<PathBuf>, Option<PathBuf>) = (None, None);
    // `--client-cert-header`, `--client-cert-subject`, and whether either identity header is named.
    let (mut cert_header, mut cert_subject, mut identity_named): (Option<String>, bool, bool) = (None, false, false);
    // The first `--trust-proxy` and whether `--user-header` was given, for one given twice (Q-1683).
    let (mut trust_given, mut user_header_given): (Option<String>, bool) = (None, false);
    let mut i = 0;
    while i < flags.len() {
        let value = flags.get(i + 1);
        match (flags[i].as_str(), value) {
            ("--watch" | "-w", _) => {
                o.watch = true;
                i += 1;
                continue;
            }
            // Every change reloads the open pages, as before a page kept what it could
            // (FEEDBACK54.md, Q-685; branch hmr).
            // Each security warning of its check is an error, and a weak start is refused
            // (FEEDBACK116.md, Q-1852; branch feedback116).
            ("--secure", _) => {
                quillo::policy::say_secure();
                i += 1;
                continue;
            }
            // The system's own hold on the start (FEEDBACK119.md, Q-1911; branch feedback119).
            ("--sandbox", _) => {
                quillo::policy::say_sandbox();
                i += 1;
                continue;
            }
            ("--watch=reload", _) => {
                o.watch = true;
                quillo::server::PLAIN_RELOAD.store(true, std::sync::atomic::Ordering::Relaxed);
                i += 1;
                continue;
            }
            ("--reload", _) => {
                o.reload = true;
                i += 1;
                continue;
            }
            ("--no-check", _) => {
                o.static_check = false;
                i += 1;
                continue;
            }
            ("--split", _) => {
                o.split = true;
                i += 1;
                continue;
            }
            ("--as-service", _) => {
                o.as_service = true;
                i += 1;
                continue;
            }
            ("--no-build", _) => {
                quillo::native::NO_BUILD.store(true, std::sync::atomic::Ordering::Relaxed);
                i += 1;
                continue;
            }
            // Given by `--split` to the services it starts, once it has checked them itself.
            ("--checked", _) => {
                o.checked = true;
                i += 1;
                continue;
            }
            ("--service-url", Some(v)) => match v.split_once('=') {
                Some((name, url)) if !name.is_empty() && (url.starts_with("http://") || url.starts_with("https://")) => {
                    o.service_urls.push((name.to_string(), url.to_string()))
                }
                _ => {
                    eprintln!("quillo: --service-url is name=http://host:port (billing=http://10.0.0.5:8081), {}", got_said(v));
                    return Err(2);
                }
            },
            ("--service-name", Some(v)) => o.service_name = Some(v.clone()),
            ("--program-root", Some(v)) => o.program_root = Some(PathBuf::from(v)),
            ("--env-file", Some(v)) => o.env_file = Some(v.clone()),
            ("--with", Some(v)) if !v.trim().is_empty() => o.with.push(v.clone()),
            // A name the commands beside the program are given all the same (FEEDBACK125.md,
            // Q-2030; branch feedback123-130).
            ("--with-env", Some(v)) => {
                if v.is_empty() || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    eprintln!("quillo: --with-env is the name of a variable the commands beside the program are given all the same: --with-env DATABASE_URL, {}", got_said(v));
                    return Err(2);
                }
                quillo::dotenv::pass_on(v);
            }
            ("--scale", Some(v)) => match v.split_once('=').map(|(n, c)| (n, c.parse::<usize>())) {
                Some((name, Ok(n))) if !name.is_empty() && (1..=64).contains(&n) => o.scale.push((name.to_string(), n)),
                _ => {
                    eprintln!("quillo: --scale is a service and how many copies of it, 1 to 64: --scale risk=3, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--join", Some(v)) if v.starts_with("http://") || v.starts_with("https://") => o.join = Some(v.trim_end_matches('/').to_string()),
            ("--join", Some(v)) => {
                eprintln!("quillo: --join is the address of the app to join: --join http://app:8080, {}", got_said(v));
                return Err(2);
            }
            ("--base", Some(v)) => {
                let b = v.trim_end_matches('/');
                if !b.starts_with('/') || b.contains("//") || b.contains('?') {
                    eprintln!("quillo: --base is a path such as /shop, {}", got_said(v));
                    return Err(2);
                }
                o.base = Some(b.to_string());
                // Behind a proxy that may serve other programs at the site's other paths: the
                // session cookies keep their paths (FEEDBACK75.md, Q-1077; branch feedback75).
                quillo::session::serving_under(b);
            }
            ("--no-wt", _) => {
                quillo::wt::DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                i += 1;
                continue;
            }
            ("--wt-port", Some(v)) => match v.parse::<u16>() {
                Ok(n) if n > 0 => {
                    quillo::wt::PORT.store(n, std::sync::atomic::Ordering::Relaxed);
                }
                _ => {
                    eprintln!("quillo: --wt-port is a port number from 1 to 65535, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--h3-port", Some(v)) => match v.parse::<u16>() {
                Ok(p) => o.h3_port = Some(p),
                Err(_) => {
                    eprintln!("quillo: --h3-port is a port number from 0 to 65535, {}", got_said(v));
                    return Err(2);
                }
            },
            // The last given, as for every option, and the one checked (FEEDBACK55.md, Q-852;
            // branch feedback55).
            ("--tls-cert", Some(v)) => tls.0 = Some(PathBuf::from(v)),
            ("--tls-key", Some(v)) => tls.1 = Some(PathBuf::from(v)),
            ("--no-prefetch", _) => {
                quillo::server::PREFETCH.store(false, std::sync::atomic::Ordering::Relaxed);
                i += 1;
                continue;
            }
            // FEEDBACK13.md, Q-089; branch feedback13-fixes.
            ("--plain-http", _) => {
                quillo::session::PLAIN_HTTP_ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
                i += 1;
                continue;
            }
            ("--https", _) => {
                o.https = true;
                i += 1;
                continue;
            }
            ("--http3", _) => {
                o.http3 = true;
                i += 1;
                continue;
            }
            ("--no-http3", _) => {
                o.no_http3 = true;
                i += 1;
                continue;
            }
            ("--no-view-cache", _) => {
                quillo::viewcache::DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                i += 1;
                continue;
            }
            ("--no-jobs", _) => {
                quillo::jobs::DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                i += 1;
                continue;
            }
            // A crash leaves no core file (FEEDBACK125.md, Q-2036; branch feedback123-130).
            ("--no-core-dumps", _) => {
                NO_CORE_DUMPS.store(true, std::sync::atomic::Ordering::Relaxed);
                i += 1;
                continue;
            }
            ("--describe", _) => {
                quillo::describe::ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                o.asks_port = true;
                i += 1;
                continue;
            }
            ("--query-stats", _) => {
                quillo::querystats::ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                o.asks_port = true;
                i += 1;
                continue;
            }
            ("--metrics", _) => {
                quillo::metrics::ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                quillo::metrics::start();
                o.asks_port = true;
                i += 1;
                continue;
            }
            // What an HTTPS handshake may end on (FEEDBACK117.md, Q-1872; branch feedback117).
            ("--tls-min", Some(v)) => match v.as_str() {
                "1.3" => quillo::tls::say_min13(),
                "1.2" => {}
                _ => {
                    eprintln!("quillo: --tls-min is 1.2 or 1.3, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--post-quantum", Some(v)) => match v.as_str() {
                "require" => quillo::tls::say_pq_required(),
                "prefer" => {}
                _ => {
                    eprintln!("quillo: --post-quantum is prefer or require, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--log", Some(v)) => {
                let format = match v.as_str() {
                    "text" => quillo::metrics::TEXT,
                    "json" => quillo::metrics::JSON,
                    "off" => quillo::metrics::OFF,
                    _ => {
                        eprintln!("quillo: --log is text, json or off, {}", got_said(v));
                        return Err(2);
                    }
                };
                quillo::metrics::LOG.store(format, std::sync::atomic::Ordering::Relaxed);
            }
            // `localhost` is both loopbacks to whoever calls it, and its first address is `::1` on
            // macOS: the one the guide and the tools call, 127.0.0.1, is listened on
            // (FEEDBACK31.md, Q-384; branch feedback27-35-fixes).
            ("--host", Some(v)) if v.eq_ignore_ascii_case("localhost") => o.host = Some("127.0.0.1".into()),
            ("--host", Some(v)) => o.host = Some(v.clone()),
            ("--listen", Some(v)) => match v.strip_prefix("unix:").filter(|p| !p.is_empty()) {
                Some(p) => o.listen = Some(PathBuf::from(p)),
                None => {
                    eprintln!("quillo: --listen takes unix:PATH, a socket to make (for a TCP port, --host and --port), got {:?}", v);
                    return Err(2);
                }
            },
            ("--policy", Some(v)) => o.policies.push(PathBuf::from(v)),
            ("--socket-mode", Some(v)) => match u32::from_str_radix(v, 8) {
                Ok(m) if m <= 0o777 && m & 0o600 == 0o600 => o.socket_mode = m,
                _ => {
                    eprintln!("quillo: --socket-mode is octal permissions the owner can read and write, such as 600 or 660, got {:?}", v);
                    return Err(2);
                }
            },
            // A port is checked with the options, a usage mistake (FEEDBACK31.md, Q-381).
            ("--port", Some(v)) => match v.parse::<u16>() {
                Ok(_) => o.port = Some(v.clone()),
                Err(_) => {
                    eprintln!("quillo: --port is a number from 1 to 65535 (or 0 for any free one), got {:?}", v);
                    return Err(2);
                }
            },
            ("--register", Some(v)) => o.register = Some(v.clone()),
            ("--service", Some(v)) => o.service = Some(v.clone()),
            // `--max-body 50MB`, as the policy writes a size, or plain bytes.
            ("--max-body", Some(v)) => match quillo::policy::size(v) {
                Some(n) if n > 0 => o.max_body = n,
                _ => {
                    eprintln!("quillo: --max-body is a size such as 50MB, 512KB or 2GB (or a number of bytes), got {:?}", v);
                    return Err(2);
                }
            },
            // Put in force after the policy is read, which may hold it to its `[fs] paths`
            // (FEEDBACK82.md, Q-1280; branch feedback82-85).
            ("--allow-path", Some(v)) => match Path::new(v).canonicalize() {
                Ok(real) if real.is_dir() => o.allow_paths.push(real),
                Ok(_) => {
                    eprintln!("quillo: --allow-path needs a folder that is there: {} is not a folder", v);
                    return Err(2);
                }
                Err(e) => {
                    eprintln!("quillo: --allow-path needs a folder that is there: {}: {}", v, e);
                    return Err(2);
                }
            },
            ("--max-compute", Some(v)) => match compute_limit(v) {
                Some(ms) => quillo::httpd::limit_compute(ms),
                None => {
                    eprintln!("quillo: --max-compute is a length of time such as 500ms, 2s or 1m, {}", got_said(v));
                    return Err(2);
                }
            },
            // A size, as `--max-body` takes one, that no one value a request makes may pass
            // (FEEDBACK71.md, Q-977; branch security). Less than a large value is refused: it would
            // refuse every one, whatever it said.
            // FEEDBACK110.md, Q-1730, Q-1732 and Q-1733 (the user's decision A; branch feedback110).
            ("--max-bodies", Some(v)) => match quillo::policy::size(v) {
                Some(n) if n >= 1 << 20 => quillo::httpd::MAX_BODIES.store(n, std::sync::atomic::Ordering::SeqCst),
                _ => {
                    eprintln!("quillo: --max-bodies is a size of 1MB or more, such as 512MB or 2GB (or a number of bytes), got {:?}", v);
                    return Err(2);
                }
            },
            ("--max-memory", Some(v)) => match quillo::policy::size(v) {
                Some(n) if n >= quillo::httpd::LARGE => quillo::httpd::limit_memory(n as u64),
                _ => {
                    eprintln!("quillo: --max-memory is a size of 64KB or more, such as 512MB or 1GB (or a number of bytes), got {:?}", v);
                    return Err(2);
                }
            },
            // How long a stop waits for what is in progress; without it, for as long as that
            // takes (the user's graceful stop, 2026-11-09; branch feedback56).
            ("--drain", Some(v)) => match compute_limit(v) {
                Some(ms) => quillo::httpd::limit_drain(ms),
                None => {
                    eprintln!("quillo: --drain is a length of time such as 500ms, 30s or 2m, {}", got_said(v));
                    return Err(2);
                }
            },
            // Which copies may join, and where a copy is called (FEEDBACK38.md, Q-459; branch
            // feedback36-39).
            ("--no-join", _) => {
                quillo::service::set_join_policy(Some(Vec::new()));
                i += 1;
                continue;
            }
            ("--allow-join", Some(v)) => {
                let names: Vec<String> = v.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
                if names.is_empty() {
                    eprintln!("quillo: --allow-join names the services whose copies may join: --allow-join billing,risk, {}", got_said(v));
                    return Err(2);
                }
                quillo::service::set_join_policy(Some(names));
            }
            ("--join-as", Some(v)) if v.starts_with("http://") || v.starts_with("https://") => quillo::service::join_as(v),
            ("--join-as", Some(v)) => {
                eprintln!("quillo: --join-as is the address this copy is called at: --join-as https://billing-3.internal:8443, {}", got_said(v));
                return Err(2);
            }
            // Once, as before; held to the policy's `[run] trust_proxy` before it is believed
            // (FEEDBACK82.md, Q-1280; branch feedback82-85).
            // Given twice, it says so, with the two joined, rather than that good addresses were
            // none (FEEDBACK108.md, Q-1683; branch feedback107-109).
            ("--trust-proxy", Some(v)) => match (quillo::policy::nets(v), &trust_given) {
                (Some(nets), None) => {
                    o.trust_proxy = Some(nets);
                    trust_given = Some(v.clone());
                }
                (Some(_), Some(first)) => {
                    eprintln!("quillo: --trust-proxy is given twice: give it once, with the addresses joined by commas: --trust-proxy {},{}", first, v);
                    return Err(2);
                }
                (None, _) => {
                    eprintln!("quillo: --trust-proxy is addresses or networks, as 127.0.0.1 or 10.0.0.0/8,192.168.0.0/16, {}", got_said(v));
                    return Err(2);
                }
            },
            // Who the visitor is to a proxy that ended mTLS or signed them in, from the header the
            // operator names (FEEDBACK78.md, A.13 and A.14, the user's decision; branch feedback75).
            // Once, as `--user-header` is: given twice, the last was taken and a first that named
            // no header was dropped without a word (FEEDBACK75.md follow-up found by 0.8.9's
            // coverage, Q-1128; branch feedback75).
            ("--client-cert-header", Some(v)) => {
                if cert_header.is_some() {
                    eprintln!("quillo: --client-cert-header is given twice: give it once");
                    return Err(2);
                }
                cert_header = Some(v.to_string())
            }
            ("--user-header", Some(v)) => {
                if user_header_given {
                    eprintln!("quillo: --user-header is given twice: give it once");
                    return Err(2);
                }
                if !quillo::httpd::user_header(v) {
                    eprintln!("quillo: --user-header is a header's name, as x-remote-user, {}", got_said(v));
                    return Err(2);
                }
                user_header_given = true;
                identity_named = true;
            }
            ("--client-cert-subject", _) => {
                cert_subject = true;
                i += 1;
                continue;
            }
            // Tool calls a minute each caller may make at the MCP door (FEEDBACK56.md, C.4, Q-860; branch
            // feedback56).
            ("--max-tool-calls", Some(v)) => match v.parse::<usize>() {
                Ok(n) if n > 0 => quillo::mcp::MAX_TOOL_CALLS.store(n, std::sync::atomic::Ordering::Relaxed),
                _ => {
                    eprintln!("quillo: --max-tool-calls is a positive number, the tool calls a minute each caller may make at /_quillo/mcp, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--live-per-client", Some(v)) => match v.parse::<usize>() {
                Ok(n) if n > 0 => quillo::server::LIVE_PER_CLIENT.store(n, std::sync::atomic::Ordering::Relaxed),
                _ => {
                    eprintln!("quillo: --live-per-client is a positive number, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--allowed-hosts", Some(v)) => {
                let names: Vec<String> = v.split(',').map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase()).filter(|h| !h.is_empty()).collect();
                if names.is_empty() {
                    eprintln!("quillo: --allowed-hosts is host names, as myapp.test or .myapp.test, {}", got_said(v));
                    return Err(2);
                }
                if quillo::server::ALLOWED_HOSTS.set(names).is_err() {
                    eprintln!("quillo: --allowed-hosts is given twice: give it once, with the names joined by commas");
                    return Err(2);
                }
            }
            ("--max-connections", Some(v)) => match v.parse::<usize>() {
                Ok(n) if n > 0 => quillo::httpd::MAX_CONNECTIONS.store(n, std::sync::atomic::Ordering::SeqCst),
                _ => {
                    eprintln!("quillo: --max-connections is a positive number, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--connections-per-client", Some(v)) => match v.parse::<usize>() {
                Ok(n) if n > 0 => quillo::httpd::CONNECTIONS_PER_CLIENT.store(n, std::sync::atomic::Ordering::SeqCst),
                _ => {
                    eprintln!("quillo: --connections-per-client is a positive number, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--instances", Some(v)) => match v.parse::<usize>() {
                Ok(n) if n > 0 => {
                    // Each is a copy of the program and a thread: past the cores they only cost
                    // (FEEDBACK31.md, Q-381; branch feedback27-35-fixes).
                    let cores = std::thread::available_parallelism().map_or(1, |c| c.get());
                    if n > cores {
                        eprintln!("quillo: --instances {} is more than the {} cores here: each is a copy of the program, and they take turns", n, cores);
                    }
                    o.instances = n
                }
                _ => {
                    eprintln!("quillo: --instances is a positive number, {}", got_said(v));
                    return Err(2);
                }
            },
            ("--workers", Some(v)) => match v.parse::<usize>() {
                Ok(n) if n > 0 => o.workers = n,
                _ => {
                    eprintln!("quillo: --workers is a positive number, {}", got_said(v));
                    return Err(2);
                }
            },
            ("-h" | "--help", _) => {
                println!("{}", USAGE);
                return Err(0);
            }
            // Known, and with nothing after it (FEEDBACK16.md, Q-140; branch feedback20-fixes).
            (other, None) if VALUE_OPTIONS.contains(&other) => {
                eprintln!("quillo: `{}` needs a value", other);
                return Err(2);
            }
            ("--with", Some(v)) => {
                eprintln!("quillo: --with is a command to run, {}", got_said(v));
                return Err(2);
            }
            ("--open", Some(_)) => {
                eprintln!("quillo: --open is for `quillo app`, which opens a window on that page");
                return Err(2);
            }
            ("--binary" | "-o" | "--output" | "--data" | "--target" | "--seed" | "--no-seed", _) => {
                eprintln!("quillo: `{}` is for `quillo build --binary`", flags[i]);
                return Err(2);
            }
            (other, _) if !other.starts_with('-') => {
                eprintln!("quillo: unknown argument `{}`: a program's own arguments go after `--`, as `quillo run tool.qwe -- {}`", other, other);
                return Err(2);
            }
            (other, _) => {
                eprintln!("quillo: unknown option `{}`{}", other, meant(other.split('=').next().unwrap_or(other)));
                return Err(2);
            }
        }
        i += 2;
    }
    if let Some(c) = tls.0 {
        let _ = quillo::wt::TLS_CERT.set(c);
    }
    if let Some(k) = tls.1 {
        let _ = quillo::wt::TLS_KEY.set(k);
    }
    if quillo::wt::TLS_CERT.get().is_some() != quillo::wt::TLS_KEY.get().is_some() {
        eprintln!("quillo: --tls-cert and --tls-key go together");
        return Err(2);
    }
    match cert_header {
        Some(h) => {
            if !quillo::httpd::client_cert_header(&h, cert_subject) {
                eprintln!("quillo: --client-cert-header is a header's name, as x-forwarded-client-cert, {}", got_said(&h));
                return Err(2);
            }
            identity_named = true;
        }
        None if cert_subject => {
            eprintln!("quillo: --client-cert-subject says how the header --client-cert-header names is written: give that too");
            return Err(2);
        }
        None => {}
    }
    // Believed from a proxy only, never from a visitor, who can send any header (FEEDBACK78.md,
    // A.13 and A.14): asked once the proxies are known, a policy's among them (`policy_run`).
    o.identity_named = identity_named;
    // The files are there, said with the other options (FEEDBACK31.md, Q-381; branch
    // feedback27-35-fixes).
    for (flag, f) in [("--tls-cert", quillo::wt::TLS_CERT.get()), ("--tls-key", quillo::wt::TLS_KEY.get())] {
        if let Some(f) = f.filter(|f| !f.is_file()) {
            eprintln!("quillo: {} {}: there is no such file", flag, f.display());
            return Err(2);
        }
    }
    if let Some(why) = quillo::wt::TLS_CERT.get().zip(quillo::wt::TLS_KEY.get()).and_then(|(c, k)| quillo::wt::tls_pair_problem(c, k)) {
        eprintln!("quillo: {}", why);
        return Err(2);
    }
    // The key is not served under any name, nor written over; the certificate is public
    // but cannot be overwritten (FEEDBACK55.md, Q-701; FEEDBACK94, F94-1).
    if let Some(key) = quillo::wt::TLS_KEY.get() {
        quillo::builtins::protect_named(key, quillo::builtins::OWN_TLS_KEY);
    }
    if let Some(cert) = quillo::wt::TLS_CERT.get() {
        quillo::builtins::protect_named(cert, quillo::builtins::OWN_TLS_CERT);
    }
    if o.http3 && o.no_http3 {
        eprintln!("quillo: --http3 and --no-http3 cannot both be set");
        return Err(2);
    }
    // An option that needs another: said, where it was taken without a word and did nothing
    // (FEEDBACK108.md, Q-1676; branch feedback107-109).
    if o.h3_port.is_some() && !(o.https || o.http3) {
        eprintln!("quillo: --h3-port goes with --http3 or --https: quillo run app.qwe --https --h3-port {}", o.h3_port.unwrap_or(8443));
        return Err(2);
    }

    if (o.http3 || o.h3_port.is_some()) && cfg!(not(feature = "realtime")) {
        eprintln!("quillo: HTTP/3 is not built into this binary (`realtime` feature is disabled)");
        return Err(2);
    }
    if o.https || o.http3 {
        if let Err(why) = serve_tls_for(&o) {
            return Err(why);
        }
    }
    // Query stats: on in development, else when asked (branch query-stats).
    if o.watch || std::env::var("QUILLO_QUERY_STATS").is_ok_and(|v| v == "1" || v == "true") {
        quillo::querystats::ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    Ok(o)
}

/// TLS files without --https serve WebTransport alone, which is a way to run: said as a warning,
/// not refused, once the program is loaded and serves, with the files' PEM checked now, as
/// --https checks them, rather than when WebTransport starts (FEEDBACK108.md, Q-1676; branch
/// feedback107-109).
fn warn_tls_alone(o: &RunOptions) {
    let (Some(c), Some(k), false) = (quillo::wt::TLS_CERT.get(), quillo::wt::TLS_KEY.get(), o.https || o.http3) else { return };
    if quillo::wt::DISABLED.load(std::sync::atomic::Ordering::Relaxed) {
        eprintln!("quillo: warning: --tls-cert and --tls-key are used for nothing here, with --no-wt: add --https to serve pages over TLS");
        return;
    }
    eprintln!("quillo: warning: --tls-cert and --tls-key are used for WebTransport only here: add --https to serve pages over TLS");
    if let Some(why) = quillo::h2srv::pem_problem("--tls-cert", c).or_else(|| quillo::h2srv::pem_problem("--tls-key", k)) {
        eprintln!("quillo: warning: {}: WebTransport is off, and pages use a WebSocket", why);
    }
}

/// What an option was given, for a message that refuses it: `got "0"`, quoted, cut at 40
/// characters, and a URL's `user:password@` left out (FEEDBACK108.md, Q-1683; branch
/// feedback107-109).
fn got_said(v: &str) -> String {
    let v = quillo::fetch::url_shown(v);
    let n = v.chars().count();
    if n <= 40 {
        return format!("got {:?}", v);
    }
    let q = format!("{:?}", v.chars().take(40).collect::<String>());
    format!("got {}…\" ({} characters)", &q[..q.len() - 1], n)
}

/// Whether `before_the_program` judged the layout of the program's folder (`quillo_layout_dir`)
/// for the first `load` of this start, which then asks no more.
static LAYOUT_JUDGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Checks and loads the program, ready to serve. `Ok(None)`: it ran and
/// declared no routes, so there is nothing to serve. `Err` is the exit code.
fn load(path: &Path, o: &RunOptions) -> Result<Option<App>, i32> {
    // Components in files of their own, for the browser's debugger.
    quillo::client::DEV.store(o.watch || quillo::debug::on(), std::sync::atomic::Ordering::Relaxed);
    // `platform().dev` (FEEDBACK62.md, Q-920; branch cache-and-migrate).
    quillo::platform::DEV.store(o.watch, std::sync::atomic::Ordering::Relaxed);
    // And its functions' `list<T>` and map shapes checked, as the browser's are where its bundle
    // is a development one (FEEDBACK108.md, Q-1605; branch feedback107-109).
    quillo::interp::SHAPES.store(o.watch || quillo::debug::on(), std::sync::atomic::Ordering::Relaxed);
    let base = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    // Signed service calls name the service they are for (see `service::answer`).
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    quillo::service::serve_as(o.service_name.as_deref().unwrap_or(&stem));
    // The files read or tried, watched under --watch while the program does not load
    // (FEEDBACK55.md, Q-836; branch feedback55).
    // A program built with `--binary` was checked as it was built, and is not again
    // (FEEDBACK136.md, Q-2236; branch feedback136). Its tools, if any, `open_door` reads.
    let check = o.static_check && !o.checked && (o.watch || !quillo::binary::checked_as_built(path));
    // The files as they are read here are what the watcher compares them with: as the check read
    // them where it stops the load, else as the load itself does (FEEDBACK15.md, Q-098; branch
    // release-0912).
    let note = o.watch || o.reload;
    if note {
        quillo::error::note_texts();
    }
    let (checked, mut tried) = quillo::error::noting_reads(|| if check { static_errors(path).map(Some) } else { Ok(o.tools.clone()) });
    if note && check && checked.is_ok() {
        quillo::error::note_texts_again();
    }
    // Under a policy's `check = true`, errors stop the start under --watch too (FEEDBACK82.md,
    // Q-1280, found in review; branch feedback82-85).
    if checked.is_err() && (!o.watch || quillo::policy::get().run.check) {
        return Err(1);
    }
    // A service the app started apart: the app's folder (Q-807).
    if o.as_service {
        if let Some(dir) = o.program_root.as_ref() {
            quillo::privacy::set_root(Path::new(&dir));
        }
        // Its app's files' `.quillo` folders, kept from this service's writes as the app keeps
        // the service's (FEEDBACK85.md, Q-1340, found by the re-review of 00e83c3; branch
        // feedback82-85), and the app's files themselves, its sources and databases, but this
        // service's own databases, which are its own to write (found by the review of 8989870).
        if let Some(main) = std::env::var_os(quillo::service::APP_MAIN) {
            quillo::builtins::note_program_folders(Path::new(&main), Some(path));
        }
    }
    let mut interp = Interp::new(base);
    let shared = interp.shared.clone();
    shared.service_urls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).extend(o.service_urls.iter().cloned());
    interp.base = o.base.clone().unwrap_or_default();
    interp.is_service = o.as_service;
    interp.client_pool = o.client_pool.clone();
    // Judged by `before_the_program` a moment ago, for this start, and taken whether this load
    // gets that far or not: one that failed its check under --watch left it, and the load after
    // the fix ran unjudged (found by the verdict review of 0cc8547; FEEDBACK85.md, Q-1340; branch
    // feedback82-85). Asked again at each reload (found measuring the review of efd9b8e).
    let judged = LAYOUT_JUDGED.swap(false, std::sync::atomic::Ordering::Relaxed);
    let loaded = match checked.and_then(|tools| {
        // And laid out so Quillo's own files are not the program's to write: a `.quillo` that leads
        // to the program's folder or above stops the start (FEEDBACK85.md, Q-1340, found by the
        // review of 9da2632; branch feedback82-85).
        let (r, read) = quillo::error::noting_reads(|| {
            let r = if judged { Ok(()) } else { quillo::builtins::quillo_layout_dir(base) };
            let r = r.and_then(|_| interp.load_file(path).map_err(|e| format!("{:#}", e)));
            r.and_then(|_| quillo::builtins::quillo_layout(&interp))
        });
        tried.extend(read);
        r.map(|_| tools)
    }) {
        Ok(tools) => {
            tried.clear();
            // An installable app, when an app.toml is beside it (FEEDBACK67.md, B.1; branch pwa).
            if !o.as_service {
                quillo::pwa::attach(&mut interp, base);
            }
            // Its MCP door, when it has tools (FEEDBACK56.md, C.2; branch feedback56).
            quillo::mcp::open_door(&mut interp, path, tools);
            Loaded::Ready(interp)
        }
        Err(e) => {
            if !e.is_empty() {
                eprintln!("quillo: {}", e);
            }
            if !o.watch {
                return Err(1);
            }
            Loaded::Failed(if e.is_empty() { "the program has errors (see the terminal)".into() } else { e })
        }
    };
    if let Loaded::Ready(it) = &loaded {
        // A program with server fns and no routes may be a service: served.
        // So is one whose routes are its services' (`service /shop = ...`), or
        // that only listens, ticks or runs jobs (FEEDBACK12.md, Q-088; branch
        // feedback12-fixes).
        let site = &it.site;
        // And a service whose only offer is its tools, which its app's door calls, and a program
        // whose only offer is its tools, at its MCP door (FEEDBACK56.md, Part F, second review, and
        // C.2; branch feedback56).
        let serves = !it.routes.is_empty() || !it.server_fns.is_empty() || !it.mounts.is_empty() || !it.remote_mounts.is_empty()
            || !site.channels.is_empty() || !site.udp.is_empty() || !site.jobs.is_empty() || !site.ticks.is_empty() || it.offers_tools() || it.has_door();
        if !serves && !o.watch {
            return Ok(None);
        }
    }
    let mut app = App::new(loaded, shared, path, base, o.watch);
    app.tried(tried);
    app.static_check = o.static_check;
    app.max_body = o.max_body;
    app.reload = o.reload;
    app.env_file = Some(o.env_file.as_ref().map_or_else(|| path.parent().unwrap_or(Path::new(".")).join(".env"), std::path::PathBuf::from));
    app.base = o.base.clone().unwrap_or_default();
    app.is_service = o.as_service;
    Ok(Some(app))
}

/// `n` more instances of the program, loaded at once on threads with a handler's stack, in
/// their order. What a load says of its own failure it says itself; a load that panics ends the
/// start as it did on this thread.
fn load_beside(path: &Path, o: &RunOptions, n: usize) -> Vec<Result<Option<App>, i32>> {
    std::thread::scope(|s| {
        let loads: Vec<_> = (0..n)
            .map(|i| std::thread::Builder::new().name(format!("quillo-load-{}", i + 1)).stack_size(quillo::server::WORKER_STACK).spawn_scoped(s, || load(path, o)).expect("a thread to load an instance on"))
            .collect();
        loads.into_iter().map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    })
}

/// `--instances N`: the program N times over, one event loop each, so a
/// server uses N cores. Each instance has its own variables, as N
/// processes would; changes to the database and `publish` reach them all.
/// The first Ctrl-C or SIGTERM stops the server gracefully: it leaves the
/// pool it joined, finishes the requests in progress and exits; a second
/// one exits at once.
/// Commands run beside the program (`quillo run main.qwe --watch --with
/// "npx tailwindcss -i src/app.css -o public/app.css --watch"`): each in the
/// program's folder, in a process group of its own, its lines marked with
/// its first word; stopped, group and all, when the program stops
/// (FEEDBACK11.md, Q-079; branch feedback11-fixes).
mod with {
    use std::io::{BufRead, Read};
    use std::path::Path;
    use std::sync::Mutex;

    static RUNNING: Mutex<Vec<std::process::Child>> = Mutex::new(Vec::new());
    /// The pipe to each command's watcher, and the watcher, kept open while `quillo` runs.
    static WATCHED: Mutex<Vec<(std::process::ChildStdin, std::process::Child)>> = Mutex::new(Vec::new());

    /// What a command was not given, for the line that says it started: the first names, and
    /// how to give it one.
    fn without(kept_back: &[String]) -> String {
        if kept_back.is_empty() {
            return String::new();
        }
        let more = if kept_back.len() > 8 { format!(" and {} more", kept_back.len() - 8) } else { String::new() };
        format!(", without the server's secrets and what .env set ({}{}; --with-env NAME gives it one)", kept_back.iter().take(8).map(String::as_str).collect::<Vec<_>>().join(", "), more)
    }

    pub fn start(cmd: &str, dir: &Path) -> Result<(), String> {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(cmd).current_dir(dir).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        // Without the names a `.env` gave (`QUILLO_ENV_FROM_FILE`), which are for a Quillo service
        // its app starts: a service that believed them passed them on to its commands, where a
        // `quillo run` would be told which of its variables a file had set (FEEDBACK82.md, Q-1281,
        // found by the review of bf40063; branch feedback82-85).
        c.env_remove(quillo::dotenv::FROM_FILE_VAR);
        // Nor the server's secrets and what a `.env` set: the command, and each package `npx`
        // runs for it, held the key that signs every session (FEEDBACK125.md, Q-2030; branch
        // feedback123-130).
        let kept_back = quillo::dotenv::withhold(&mut c);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            c.process_group(0);
        }
        let mut child = c.spawn().map_err(|e| e.to_string())?;
        // Whatever way `quillo` ends, SIGKILL included, the pipe a watcher reads closes, and the
        // watcher ends the command's group (FEEDBACK31.md, Q-382; branch feedback27-35-fixes).
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let watcher = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("read _; kill -TERM -{} 2>/dev/null", child.id()))
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .process_group(0)
                .spawn();
            if let Some((pipe, w)) = watcher.ok().and_then(|mut w| w.stdin.take().map(|p| (p, w))) {
                WATCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((pipe, w));
            }
        }
        let tag = cmd.split_whitespace().find(|w| !w.contains('=') && *w != "npx" && *w != "bunx").unwrap_or("with").rsplit('/').next().unwrap_or("with").to_string();
        eprintln!("quillo: started `{}` beside the program{}", cmd, without(&kept_back));
        for out in [child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>)].into_iter().flatten() {
            let tag = tag.clone();
            std::thread::spawn(move || {
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    eprintln!("[{}] {}", tag, l);
                }
            });
        }
        RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(child);
        Ok(())
    }

    /// Stops each command and what it started.
    pub fn stop_all() {
        let mut running = RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for child in running.iter_mut() {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGTERM);
            }
            #[cfg(not(unix))]
            let _ = child.kill();
            let _ = child.wait();
        }
        running.clear();
        for (pipe, mut w) in WATCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).drain(..) {
            drop(pipe);
            let _ = w.wait();
        }
    }
}

/// The options of `run` among `flags` (each value skipped): the first of `names` given, with its
/// value when it takes one.
fn given<'a>(flags: &'a [String], names: &[&str]) -> Option<(&'a str, Option<&'a str>)> {
    let mut i = 0;
    while i < flags.len() {
        let f = flags[i].as_str();
        let takes = VALUE_OPTIONS.contains(&f);
        if names.contains(&f) {
            return Some((f, if takes { flags.get(i + 1).map(String::as_str) } else { None }));
        }
        i += if takes { 2 } else { 1 };
    }
    None
}

/// What the policy says of `run`'s options, put in force (FEEDBACK82.md, Q-1280, Part D, as the
/// user decided it 2026-11-22; branch feedback82-85): an option a switch turned off, or one that
/// changes a forced value, stops the start (exit 2) naming the file; a ceiling holds the option to
/// the least; `--trust-proxy` may name only networks inside the policy's, and without it the
/// policy's are believed; `--allow-path` only folders inside `[fs] paths`; `[env] set`'s values
/// are put in the environment before `.env` is read. Before, a provider could not write any of
/// these down, and `--trust-proxy 0.0.0.0/0` made `request.ip` what a visitor wrote.
fn policy_run(o: &mut RunOptions, flags: &[String]) -> Result<(), i32> {
    use std::sync::atomic::Ordering::SeqCst;
    let p = quillo::policy::get();
    let refuse = |why: String| {
        eprintln!("quillo: {}", why);
        Err(2)
    };
    let from = |key: &str| p.origin_of(key).map_or_else(|| "the policy".to_string(), |f| f.display().to_string());
    for k in quillo::policy::SWITCHES {
        if let (Some(f), Some((option, _))) = (p.switched_off(k), given(flags, quillo::policy::switch_options(k))) {
            return refuse(format!("{} is turned off by the policy {} (run.{} = false)", option, f.display(), k));
        }
    }
    if p.run.check && given(flags, &["--no-check"]).is_some() {
        return refuse(format!("--no-check is refused by the policy {} (run.check = true)", from("run.check")));
    }
    // `--checked` skips the check too: it is what `--split` gives the services it starts, which
    // it checked itself. Given by hand under `check = true` it is refused; given by the app, it is
    // not taken, and the service checks again (FEEDBACK82.md, Q-1280, found in review; branch
    // feedback82-85).
    if p.run.check && given(flags, &["--checked"]).is_some() {
        if !WITH_APP.load(SeqCst) {
            return refuse(format!("--checked is refused by the policy {} (run.check = true)", from("run.check")));
        }
        o.checked = false;
    }
    // A service `--split` starts is served under its path below the app's (`--base /billing`),
    // which a forced base would refuse in it: refused here, before any starts.
    if let (Some(b), Some(_)) = (p.run_forced("base"), given(flags, &["--split"])) {
        return refuse(format!("--split does not go with the base the policy {} forces (run.base = \"{}\"): each service is served under a path of its own", from("run.base"), b));
    }
    if let Some(want) = p.run_forced("log") {
        match given(flags, &["--log"]) {
            Some((_, Some(v))) if v != want => return refuse(format!("--log {} is not the request log the policy {} sets (run.log = \"{}\")", v, from("run.log"), want)),
            _ => quillo::metrics::LOG.store(
                match want {
                    "json" => quillo::metrics::JSON,
                    "off" => quillo::metrics::OFF,
                    _ => quillo::metrics::TEXT,
                },
                std::sync::atomic::Ordering::Relaxed,
            ),
        }
    }
    if let Some(want) = p.run_forced("base") {
        match &o.base {
            Some(b) if b != want => return refuse(format!("--base {} is not the path the policy {} serves the program under (run.base = \"{}\")", b, from("run.base"), want)),
            Some(_) => {}
            None => {
                o.base = Some(want.to_string());
                quillo::session::serving_under(want);
            }
        }
    }
    if let Some(n) = p.run_ceiling("instances") {
        o.instances = o.instances.min(n as usize);
    }
    // Where the policy's ceiling is the one in force, a connection it closes names its file
    // (FEEDBACK82.md, Q-1280, found by the coverage tests; branch feedback82-85).
    if let Some(n) = p.run_ceiling("max_connections") {
        let now = quillo::httpd::MAX_CONNECTIONS.load(SeqCst);
        if now == 0 || (n as usize) < now {
            quillo::httpd::MAX_CONNECTIONS.store(n as usize, SeqCst);
            if let Some(f) = p.origin_of("run.max_connections") {
                quillo::httpd::connections_limited_by(false, f);
            }
        }
    }
    if let Some(n) = p.run_ceiling("connections_per_client") {
        if quillo::httpd::CONNECTIONS_PER_CLIENT.fetch_min(n as usize, SeqCst) > n as usize {
            if let Some(f) = p.origin_of("run.connections_per_client") {
                quillo::httpd::connections_limited_by(true, f);
            }
        }
    }
    if let Some(n) = p.run_ceiling("live_per_client") {
        quillo::server::LIVE_PER_CLIENT.fetch_min(n as usize, std::sync::atomic::Ordering::Relaxed);
    }
    if let Some(ms) = p.run_ceiling("drain") {
        if quillo::httpd::drain().map_or(true, |d| d.as_millis() as u64 > ms) {
            quillo::httpd::limit_drain(ms);
        }
    }
    if let Some(m) = p.run.socket_mode {
        o.socket_mode &= m;
    }
    let nets = match (o.trust_proxy.take(), &p.run.trust_proxy) {
        (Some(given), Some(allowed)) => {
            if let Some(wide) = p.wider_proxy(&given) {
                let theirs: Vec<String> = allowed.iter().map(quillo::policy::net_shown).collect();
                let what = if theirs.is_empty() { "trusts no proxy (run.trust_proxy = [])".to_string() } else { format!("trusts: {}", theirs.join(", ")) };
                return refuse(format!("--trust-proxy {} is not among the proxies the policy {} {}", quillo::policy::net_shown(wide), from("run.trust_proxy"), what));
            }
            Some(given)
        }
        (given, None) => given,
        (None, Some(allowed)) => Some(allowed.clone()),
    };
    if let Some(n) = nets.filter(|n| !n.is_empty()) {
        quillo::httpd::trust_nets(n);
    }
    // Believed from a proxy only, never from a visitor, who can send any header (FEEDBACK78.md,
    // A.13 and A.14).
    if o.identity_named && !quillo::httpd::trusts_proxies() {
        return refuse("--client-cert-header and --user-header read a proxy's header, believed only from the addresses --trust-proxy names: give --trust-proxy too (any visitor can send that header)".into());
    }
    // The folder as judged, not read again by its name, which may lead elsewhere by then (found
    // in review).
    for dir in std::mem::take(&mut o.allow_paths) {
        if let Err(why) = p.allows_path(&dir) {
            return refuse(why);
        }
        quillo::builtins::allow_real_path(dir);
    }
    p.put_env();
    Ok(())
}

/// The policy in force for `run` and `app`: its options (`policy_run`), then its limits, each the
/// least of the option's and the policy's.
fn policy_in_force(o: &mut RunOptions, flags: &[String]) -> Result<(), i32> {
    policy_run(o, flags)?;
    let p = quillo::policy::get();
    if let Some(w) = p.workers {
        o.workers = o.workers.min(w);
    }
    if let Some(b) = p.max_body {
        o.max_body = o.max_body.min(b);
    }
    // The policy narrows the option, as for the others (FEEDBACK56.md, C.4; branch feedback56).
    p.hold_limits();
    Ok(())
}

/// A length of time for `--max-compute` and `--drain`, in ms.
fn compute_limit(v: &str) -> Option<u64> {
    let (n, unit) = v.find(|c: char| !c.is_ascii_digit()).map_or((v, ""), |at| v.split_at(at));
    let n: u64 = n.parse().ok().filter(|n| *n > 0)?;
    n.checked_mul(match unit {
        "ms" => 1,
        "s" => 1000,
        "m" => 60_000,
        _ => return None,
    })
}

fn stop_on_signal(member: Option<quillo::cluster::Membership>) {
    stop_on_signal_with(member, None)
}

fn stop_on_signal_with(member: Option<quillo::cluster::Membership>, joining: Option<std::sync::Arc<quillo::service::Joining>>) {
    install_stop();
    let mut stop = STOP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    stop.serving = true;
    stop.member = member;
    stop.joining = joining;
}

fn serve_tls_for(o: &RunOptions) -> Result<Option<quillo::server::ServeTls>, i32> {
    if !(o.https || o.http3) {
        return Ok(None);
    }
    let ck = match quillo::h2srv::load_certified_key(
        quillo::wt::TLS_CERT.get().map(PathBuf::as_path),
        quillo::wt::TLS_KEY.get().map(PathBuf::as_path),
        o.watch,
    ) {
        Ok(ck) => ck,
        Err(e) => {
            let msg = if !o.https && o.http3 {
                e.replace("--https", "--http3")
            } else {
                e
            };
            eprintln!("quillo: {}", msg);
            return Err(2);
        }
    };
    let tcp = if o.https {
        match quillo::h2srv::server_config_with_alpn(&ck, &[b"h2", b"http/1.1"]) {
            Ok(cfg) => Some(cfg),
            Err(e) => {
                eprintln!("quillo: {}", e);
                return Err(2);
            }
        }
    } else {
        None
    };
    let want_h3 = (o.http3 || (o.https && !o.no_http3)) && cfg!(feature = "realtime");
    let h3 = want_h3.then_some((ck, o.h3_port));
    Ok(Some(quillo::server::ServeTls { tcp, h3 }))
}

fn run_instances(path: &Path, mut o: RunOptions, addr: &str) -> i32 {
    if o.watch || o.register.is_some() {
        eprintln!("quillo: --instances does not go with --watch or --register");
        return 2;
    }
    let tls = match serve_tls_for(&o) {
        Ok(t) => t,
        Err(code) => return code,
    };
    let n = o.instances;
    o.client_pool = Some(Default::default());
    quillo::driver::RUNTIME_THREADS.store(n.max(2), std::sync::atomic::Ordering::Relaxed);
    // The first alone: what a start does once is done before the others begin (the program
    // checked, a database made and brought up to date by its top level, the browser code they
    // all take). Then the others side by side, a thread each, where they loaded one after
    // another: each runs the program's top level for itself, and four instances of a program
    // whose top level takes a while started four times as slowly as one (FEEDBACK130.md, Q-2131;
    // branch feedback123-130).
    let first = load(path, &o);
    // Checked once is enough.
    o.static_check = false;
    let rest = if matches!(first, Ok(Some(_))) { load_beside(path, &o, n - 1) } else { Vec::new() };
    let mut apps = Vec::with_capacity(n);
    for loaded in std::iter::once(first).chain(rest) {
        match loaded {
            Ok(Some(app)) => apps.push(app),
            Ok(None) => return 0,
            Err(code) => return code,
        }
    }
    warn_tls_alone(&o);
    let shared: Vec<_> = apps.iter().map(|a| a.shared()).collect();
    quillo::shared::Shared::link(&shared);
    stop_on_signal(None);
    let served = match tls {
        Some(t) => quillo::server::serve_many_tls(apps, addr, o.workers, t),
        None => quillo::server::serve_many(apps, addr, o.workers),
    };
    match served {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("quillo: {}", e);
            1
        }
    }
}

/// Whether `host` is this machine alone: a loopback address or its name.
fn loopback_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Whether what is sent to `url` crosses a network unencrypted: plain `http://` to a host that
/// is not this machine (FEEDBACK125.md, Q-2031; branch feedback123-130). An address that does
/// not parse is not judged here: the call to it says what is wrong with it.
fn in_the_clear_beyond(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| u.scheme() == "http" && u.host_str().is_some_and(|h| !loopback_host(h)))
}

/// A start that is open and weak (FEEDBACK116.md, part 2 and Q-1854; branch feedback116). In
/// every mode, one that listens beyond this machine over plain HTTP, or with no `QUILLO_SECRET`
/// in a program that needs one, is said once: the log was `2 routes listening on
/// http://0.0.0.0:PORT` and nothing else. Under `--secure` (the option, or a policy's `[run]
/// secure = true`) such a start is refused, exit 2, naming the option or the variable and who
/// asked: `--no-check`, `--plain-http`, `--allow-path /`, a `QUILLO_SECRET` shorter than 43
/// characters (FEEDBACK117.md, Q-1877: it was 32); and, where others can reach it (a host beyond loopback, a proxy trusted, a Unix
/// socket, FastCGI), `--watch`, plain HTTP with no `--https` and no `--trust-proxy` (the user's
/// decision 3 of 2026-12-11: `--trust-proxy` alone is enough, judged here and not on each
/// request), `--describe` and `--metrics` beyond loopback, no `QUILLO_SECRET` where the program
/// needs one, and no complete `quillo.confirmed`. A start on loopback with no proxy is the
/// developer's own machine: `--watch` and a key made at start stay allowed there, so a program
/// `quillo new` made with `secure = true` can be worked on. `listens`: it serves on a port
/// (`quillo run`, `quillo mcp --serve`), not stdio alone. Called twice: before the program's
/// `.env` is read, for its options, so that nothing is made or started for a run that is refused;
/// and after (`env_read`), for its secret.
fn secure_start(file: &str, o: &RunOptions, flags: &[String], listens: bool, env_read: bool) -> Result<(), i32> {
    // A service its app started apart: the app was held, and it listens where the app says.
    // Only one the app started (as `--checked` is believed only from it): `--as-service` given
    // by hand is judged as any start, or it would be the way around every refusal here (found
    // in this branch's review).
    if o.as_service && WITH_APP.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    let secure = quillo::policy::secure();
    let fcgi = FCGI.load(std::sync::atomic::Ordering::Relaxed);
    let host = o.host.as_deref().unwrap_or("127.0.0.1");
    // A socket's path in `$PORT`, as a process manager passes it, is a socket too (as `run`
    // reads it; found in this branch's review: such a start was taken for a developer's).
    let port_socket = o.port.is_none() && std::env::var("PORT").is_ok_and(|p| p.starts_with("unix:") || p.starts_with('/'));
    let socket = o.listen.is_some() || port_socket || fcgi;
    let beyond = listens && !socket && !loopback_host(host);
    let proxied = quillo::httpd::trusts_proxies();
    let open = beyond || socket || (listens && proxied);
    let plain = beyond && !o.https && !proxied;
    let no_secret = std::env::var("QUILLO_SECRET").map_or(true, |s| s.is_empty());
    // What the program needs a secret for: read only where it matters, a start with none that
    // others reach.
    let needs = || {
        let mut why = None;
        let _ = quillo::native::walk_program(Path::new(file), &mut |_, stmts| {
            if why.is_none() {
                why = quillo::check::needs_secret(stmts);
            }
        });
        why
    };
    let needs = if env_read && no_secret && (beyond || (secure && open)) { needs() } else { None };
    // The two files of secrets an operator gives, where other users of the machine can read
    // them: the TLS key (said at every start; a key is no file to leave open) and the env file
    // (where others reach the server: a `.env` of mode 644 on a developer's own machine is
    // what an editor makes). Refused under `--secure` where others reach the server
    // (FEEDBACK125.md, Q-2035; branch feedback123-130).
    let loose = |what: &str, p: &Path| quillo::tls::read_by_others(p).map(|mode| (format!("{} {}", what, p.display()).trim_start().to_string(), quillo::tls::read_by_others_words(p, mode)));
    let loose_key = quillo::wt::TLS_KEY.get().and_then(|k| loose("--tls-key", k));
    let loose_env = match &o.env_file {
        Some(f) => loose("--env-file", Path::new(f)),
        None => loose("", &Path::new(file).parent().unwrap_or(Path::new(".")).join(".env")),
    }
    .filter(|_| open);
    if !secure {
        if !env_read {
            return Ok(());
        }
        for (what, why) in loose_key.iter().chain(&loose_env) {
            eprintln!("quillo: {}: {} (refused under --secure)", what, why);
        }
        if plain && given(flags, &["--plain-http"]).is_none() {
            eprintln!("quillo: --host {} serves plain HTTP beyond this machine: anyone on the network reads what is sent, a session's cookie too; give --https, or --trust-proxy with the address of the proxy that ends TLS (refused under --secure)", host);
        }
        if let (true, Some(why)) = (beyond, needs) {
            eprintln!("quillo: QUILLO_SECRET is not set, and {}: the key is made at this start, so a restart signs everyone out and two servers do not share it; set QUILLO_SECRET (`openssl rand -hex 32` makes one; refused under --secure)", why);
        }
        return Ok(());
    }
    let from = quillo::policy::secure_from();
    let refuse = |what: &str, why: &str| {
        eprintln!("quillo: {} is refused under {}: {}", what, from, why);
        Err(2)
    };
    if !env_read && given(flags, &["--no-check"]).is_some() {
        return refuse("--no-check", "the check is what holds the program to it");
    }
    if !env_read && given(flags, &["--plain-http"]).is_some() {
        return refuse("--plain-http", "cookies would be sent without `Secure`; give --https, or --trust-proxy for the proxy that ends TLS");
    }
    let mut i = if env_read { flags.len() } else { 0 };
    while i < flags.len() {
        if flags[i] == "--allow-path" && flags.get(i + 1).is_some_and(|v| Path::new(v).canonicalize().is_ok_and(|p| p.parent().is_none())) {
            return refuse("--allow-path /", "every file of the machine would be the program's; name the folders it reads");
        }
        i += if VALUE_OPTIONS.contains(&flags[i].as_str()) { 2 } else { 1 };
    }
    if !env_read {
        for (what, why) in loose_key.iter().chain(&loose_env) {
            if open {
                return refuse(what, why);
            }
            eprintln!("quillo: {}: {}", what, why);
        }
    }
    // Once the program's `.env` is read: its secret.
    if env_read {
        if let Some(short) = quillo::crypto::secret_problems(|k| if k == "QUILLO_SECRET" { std::env::var(k).ok() } else { None }).first() {
            return refuse("this start", short);
        }
        if let (true, Some(why)) = (open, needs) {
            return refuse("a start with no QUILLO_SECRET", &format!("{}, and a key made at start signs everyone out at a restart; set QUILLO_SECRET (`openssl rand -hex 32` makes one)", why));
        }
        if open {
            quillo::confirm::secure_asks();
        }
        return Ok(());
    }
    // Before it, so that nothing is made or started for a run that does not start: its options.
    if !open {
        return Ok(());
    }
    if o.watch {
        return refuse("--watch", "it shows the program's errors on its pages, and this start can be reached by others (--reload is allowed)");
    }
    if plain {
        return refuse(&format!("--host {}", host), "it would serve plain HTTP beyond this machine; give --https, or --trust-proxy with the address of the proxy that ends TLS");
    }
    if beyond {
        if let Some((option, _)) = given(flags, &["--describe", "--metrics"]) {
            return refuse(option, &format!("anyone who reaches --host {} would read it; listen on loopback or a Unix socket", host));
        }
    }
    Ok(())
}

/// What `--sandbox` rules out in this version, each said before anything is started: what would
/// run beside the program held by nothing, and what the kernel cannot be told of before the
/// program runs. And what it asks for: no build at the start (cargo, and each crate's build
/// script, would run before the hold, and nothing is run after it), and a complete
/// `quillo.confirmed`, which the rules are worked out from (FEEDBACK119.md, Q-1911, the user's
/// decision 2 of 2026-12-13; branch feedback119).
fn sandbox_asked(o: &RunOptions) -> Result<(), i32> {
    let refuse = |option: &str, why: &str| -> Result<(), i32> {
        eprintln!("quillo: {} refuses {}: {}", quillo::policy::sandbox_from(), option, why);
        Err(2)
    };
    if !o.with.is_empty() {
        return refuse("--with", "what it starts would be held by nothing; start it beside quillo, as a unit of its own");
    }
    if o.split || !o.scale.is_empty() {
        return refuse("--split", "each service is a process on a port of its own, which the rules cannot name before it starts; run the program as one process (not in this version)");
    }
    if o.as_service || o.join.is_some() {
        return refuse("--as-service", "a service started apart is not held in this version; run the program as one process");
    }
    if o.register.is_some() {
        return refuse("--register", "the ports of the other servers are not known at the start (not in this version)");
    }
    quillo::native::NO_BUILD.store(true, std::sync::atomic::Ordering::Relaxed);
    quillo::confirm::sandbox_asks();
    Ok(())
}

/// Has the system hold the process to what this start may reach, and says what holds
/// (src/sandbox.rs). `port`: the TCP port listened on; `listen`: the Unix socket. Where the
/// kernel cannot hold it all, that is said and the start goes on, unless the policy says
/// `sandbox = "strict"` (FEEDBACK119.md, Q-1911, the user's decision 3 of 2026-12-13; branch
/// feedback119).
fn sandbox_hold(path: &Path, port: Option<u16>, listen: Option<&Path>) -> Result<(), i32> {
    let strict = quillo::policy::sandbox() == quillo::policy::SANDBOX_STRICT;
    // Asked by a layer that is not the program's own: a test's word on the kernel is not taken.
    let p = quillo::policy::get();
    if p.origin_of("run.sandbox").is_some_and(|from| p.files.iter().zip(p.kinds.iter()).any(|(f, k)| *f == from && k.is_providers())) {
        quillo::sandbox::asked_by_host();
    }
    let stop = |not: &[String]| -> Result<(), i32> {
        eprintln!("quillo: sandbox: not held here: {}", not.join("; "));
        if strict {
            eprintln!("quillo: {} asks for all of it: so it does not start", quillo::policy::sandbox_from());
            return Err(2);
        }
        Ok(())
    };
    // Before anything is put in force: a strict start that cannot be held is not half held.
    let here = quillo::sandbox::here().not_held();
    if strict && !here.is_empty() {
        return stop(&here);
    }
    #[allow(unused_mut)]
    let mut start = quillo::sandbox::Start {
        exe: std::env::current_exe().unwrap_or_default(),
        dir: quillo::confirm::dir_of(path),
        effects: quillo::policy::get().effects,
        // No layer says which effects are allowed, so all are: `run` and `net` are then what the
        // program's Rust files say they have (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports).
        said: if quillo::policy::get().effects_from.is_none() { Some(quillo::confirm::rust_said().unwrap_or(0)) } else { None },
        reach: quillo::confirm::reach().unwrap_or_default(),
        allow_paths: quillo::builtins::allowed_paths(),
        port,
        socket: listen.map(Path::to_path_buf),
        tls: [quillo::wt::TLS_CERT.get(), quillo::wt::TLS_KEY.get()].into_iter().flatten().cloned().collect(),
        dbs: ["QUILLO_DB", "QUILLO_SYSTEM_DB"].iter().filter_map(|k| std::env::var(k).ok()).collect(),
        cache: quillo::sandbox::cache_dirs(),
        temp: None,
        ports: Vec::new(),
    };
    #[cfg(target_os = "linux")]
    match quillo::sandbox::private_temp() {
        Ok(t) => start.temp = Some(t),
        Err(e) => {
            eprintln!("quillo: sandbox: {}: so it does not start", e);
            return Err(1);
        }
    }
    let rules = quillo::sandbox::rules(&start);
    let held = match quillo::sandbox::hold(&rules) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("quillo: sandbox: {}: so it does not start", e);
            return Err(1);
        }
    };
    if held.any() {
        eprintln!("quillo: {}", held.line(&rules));
    }
    // What the rules on files leave to say, where the kernel holds files: elsewhere nothing is
    // refused, so nothing of it is true.
    if held.abi >= 1 {
        for note in &rules.notes {
            eprintln!("quillo: sandbox: {}", note);
        }
    }
    // No layer says which effects are allowed: said, with what `run` and `net` then are.
    if held.any() && rules.said {
        eprintln!("quillo: sandbox: {}", quillo::sandbox::said_note(&rules));
    }
    let not = held.not_held();
    if !not.is_empty() {
        stop(&not)?;
    }
    Ok(())
}

/// A command the sandbox does not hold in this version (`quillo mcp`, `quillo migrate draft`),
/// where the policy asks for it: said, and under `sandbox = "strict"` not started (FEEDBACK119.md,
/// Q-1911; branch feedback119).
fn sandbox_not_here(command: &str) -> Result<(), i32> {
    match quillo::policy::sandbox() {
        0 => Ok(()),
        quillo::policy::SANDBOX_STRICT => {
            eprintln!("quillo: {} asks for the sandbox, which holds `quillo run` and `quillo fcgi`, not `{}`, in this version: so it does not start", quillo::policy::sandbox_from(), command);
            Err(2)
        }
        _ => {
            eprintln!("quillo: sandbox: not held here: `{}` (it holds `quillo run` and `quillo fcgi` in this version)", command);
            Ok(())
        }
    }
}

/// Signing secrets too short to be safe are warned about.
fn warn_of_secrets() {
    for w in quillo::crypto::secret_problems(|k| std::env::var(k).ok()) {
        eprintln!("quillo: {}", w);
    }
}

/// What `run` and `app` do before the program: `app` used to skip it
/// (FEEDBACK16.md, Q-124; branch feedback20-fixes).
/// `--no-core-dumps` was given (`server::no_core_dumps`).
static NO_CORE_DUMPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn before_the_program(file: &str, o: &RunOptions) -> Result<(), i32> {
    // Before any secret is in this process: a start held to `--secure`, or told so, leaves no
    // core file for a crash to write them into (FEEDBACK125.md, Q-2036; branch
    // feedback123-130).
    if NO_CORE_DUMPS.load(std::sync::atomic::Ordering::Relaxed) || quillo::policy::secure() {
        quillo::server::no_core_dumps();
    }
    // A policy's `tls_groups` and `--post-quantum require` that leave HTTPS no key-exchange
    // group: said here, where no door is open yet (FEEDBACK125.md, Q-2037; branch
    // feedback123-130).
    if let Err(e) = quillo::tls::server_groups() {
        eprintln!("quillo: {}", e);
        return Err(2);
    }
    // The program's `.env`, before anything reads the environment
    // (FEEDBACK9.md, Q-071; branch feedback9-fixes).
    let env_file = match &o.env_file {
        Some(f) => (std::path::PathBuf::from(f), true),
        None => (Path::new(file).parent().unwrap_or(Path::new(".")).join(".env"), false),
    };
    // The names the app's `.env` gave, believed only where the process was given `--as-service`
    // and its environment had QUILLO_STOP_WITH_APP (`stop_with_app`), as `--split` starts a
    // service: that is what is checked, not who started it, and it is enough, as believing it
    // gives that starter nothing it could not set itself (`dotenv::take_marker`). Anywhere else
    // `QUILLO_ENV_FROM_FILE` dropped the provider's QUILLO_POLICY_PATH and let `.env` beat what
    // the environment set (FEEDBACK82.md, Q-1281 and Q-1280, found by the coverage tests; said as
    // what is checked since the review of bf40063; branch feedback82-85).
    quillo::dotenv::take_marker(o.as_service && WITH_APP.load(std::sync::atomic::Ordering::SeqCst));
    if let Err(e) = quillo::dotenv::load_into_process(&env_file.0, env_file.1) {
        eprintln!("quillo: {}", e);
        return Err(2);
    }
    // Under --watch, with no key given, sessions are signed with one kept beside the program, so
    // a restart does not sign the developer out; without --watch a server never uses a file it was
    // not told of (FEEDBACK54.md, Q-689; branch hmr).
    // Not when --watch is refused below (with --instances): nothing is made for a run that does not
    // start.
    let refused = o.instances > 1;
    // A `.quillo` that leads to the program's folder or above stops the start before anything is
    // kept there (FEEDBACK85.md, Q-1340, found by the review of 9da2632; branch feedback82-85).
    if let Err(why) = quillo::builtins::quillo_layout_dir(Path::new(file).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))) {
        eprintln!("quillo: {}", why);
        return Err(1);
    }
    LAYOUT_JUDGED.store(true, std::sync::atomic::Ordering::Relaxed);
    if o.watch && !refused && std::env::var("QUILLO_SECRET").map_or(true, |s| s.is_empty()) {
        let kept = Path::new(file).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).join(".quillo");
        match quillo::embed::keep_secret(&kept) {
            Ok(()) => eprintln!("quillo: sessions are signed with .quillo/.quillo-secret (development only; set QUILLO_SECRET in production)"),
            Err(e) => eprintln!("quillo: cannot keep a session key in .quillo ({}); sessions use a random key and end when the server stops", e),
        }
    }
    // Known by identity, so a second hard link to one is not served (FEEDBACK55.md, Q-701; branch
    // feedback55).
    quillo::builtins::protect_settings(Path::new(file).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")), Some(&env_file.0));
    // What runs beside the program (FEEDBACK11.md, Q-079; branch
    // feedback11-fixes): started in its folder, stopped with it.
    let dir = Path::new(file).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    for cmd in &o.with {
        if let Err(e) = with::start(cmd, dir) {
            eprintln!("quillo: --with {:?}: {}", cmd, e);
            return Err(1);
        }
    }
    warn_of_secrets();
    Ok(())
}

/// The way out of a stop: during the load, at once and with what runs beside the program;
/// while serving, once the requests are answered (FEEDBACK31.md, Q-382; branch
/// feedback27-35-fixes). Set once, before anything starts, as a handler can be set only once.
struct Stop {
    serving: bool,
    member: Option<quillo::cluster::Membership>,
    joining: Option<std::sync::Arc<quillo::service::Joining>>,
}

static STOP: std::sync::Mutex<Stop> = std::sync::Mutex::new(Stop { serving: false, member: None, joining: None });

fn install_stop() {
    let _ = ctrlc::set_handler(stop_asked);
}

/// Whether a stop was asked for already: the next one exits at once.
static STOP_AGAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A service `--split` started, whose app holds its input (`stop_with_app`).
static WITH_APP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Its app is gone, or has told it to stop: its input closed.
static APP_GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Such a service was asked to stop while its app ran: it stops with its app.
static WAITS_FOR_APP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A stop asked for: by Ctrl-C or SIGTERM, or for a service `--split` started, by its app
/// ending (`stop_with_app`).
fn stop_asked() {
    use std::sync::atomic::Ordering::SeqCst;
    // A service `--split` started, signalled while its app runs (systemd signals each process of a
    // unit at once), stops when its app tells it to, once the app's requests in progress are
    // answered: they may still call it. Before, it stopped taking calls at once, and those
    // requests failed (the user's graceful stop, 2026-11-09; branch feedback56).
    if WITH_APP.load(SeqCst) && !APP_GONE.load(SeqCst) && !quillo::httpd::stopping() {
        if WAITS_FOR_APP.swap(true, SeqCst) {
            with::stop_all();
            std::process::exit(130);
        }
        let _ = std::io::Write::write_all(&mut std::io::stderr(), b"quillo: stopping when the app stops: its requests in progress may still call this service (again to stop now)\n");
        return;
    }
    // One signal waited for the app already: this is the second.
    let again = STOP_AGAIN.swap(true, SeqCst) || WAITS_FOR_APP.load(SeqCst);
    begin_stop(again);
}

/// A stop begun: at once when `again` (a second signal) or while the program loads; else once the
/// requests in progress are answered. The app closing a service's input begins it as no signal:
/// the service's own first signal after it is a first one, which a service with a call in
/// progress had taken for a second, and ended there (found in review).
fn begin_stop(again: bool) {
    let stop = STOP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if again || !stop.serving {
        // The services first: `--with`'s commands are waited for (found in review).
        quillo::service::kill_split_now();
        with::stop_all();
        // FEEDBACK72.md, Q-1011, found in review; branch feedback72-81.
        quillo::server::leave_private();
        std::process::exit(130);
    }
    // A message that cannot be written never panics, so the handler goes on to stop the server
    // (FEEDBACK37.md, Q-452; branch feedback36-39).
    let _ = std::io::Write::write_all(&mut std::io::stderr(), b"quillo: stopping once the requests in progress are answered (again to stop now)\n");
    if quillo::httpd::stopping() {
        return;
    }
    if let Some(m) = &stop.member {
        m.leave();
    }
    if let Some(j) = &stop.joining {
        j.leave();
    }
    with::stop_all();
    quillo::httpd::stop();
    // A request computing never comes back to its loop, so the time is kept from here
    // (FEEDBACK20.md, Q-164; branch feedback20-fixes). The stop waits for every request in
    // progress, saying every 5 s which are still running, unless `--drain` gives it a time
    // (the user's graceful stop, 2026-11-09; branch feedback56; before, 10 s, then cut off).
    std::thread::spawn(|| {
        let began = std::time::Instant::now();
        let limit = quillo::httpd::drain().map(|d| d + std::time::Duration::from_millis(500));
        loop {
            let every = std::time::Duration::from_secs(5);
            std::thread::sleep(limit.map_or(every, |l| every.min(l.saturating_sub(began.elapsed()))));
            let mut running = quillo::httpd::in_progress();
            // The large files being sent from disk too (found in review).
            match quillo::statics::sending() {
                0 => {}
                1 => running.push("1 file being sent".into()),
                n => running.push(format!("{} files being sent", n)),
            }
            if limit.is_some_and(|l| began.elapsed() >= l) {
                let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("quillo: stopping with requests in progress: {}\n", running.join(", ")));
                // As a stop that waited does: pages told, and each database not in a transaction
                // whole (FEEDBACK80.md, Q-1260 and Q-1265; branch feedback72-81).
                quillo::wt::close_all();
                quillo::db::close_all(std::time::Duration::from_millis(200));
                quillo::server::leave_private();
                quillo::service::kill_split_now();
                std::process::exit(0);
            }
            if !running.is_empty() {
                let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("quillo: still waiting for {} (again to stop now)\n", running.join(", ")));
            }
        }
    });
}

/// A service `--split` started stops when its app ends, whatever way it ends (SIGKILL and a
/// crash included): the app holds the other end of the service's stdin, which closes then. A
/// stop under way already goes on as it was asked (found in review of FEEDBACK55.md's Q-807;
/// branch feedback55). The app closes it too once its own requests in progress are answered,
/// to stop the service as a first SIGTERM does (the user's graceful stop, 2026-11-09; branch
/// feedback56).
fn stop_with_app() {
    if std::env::var_os(quillo::service::STOP_WITH_APP).is_none() {
        return;
    }
    std::env::remove_var(quillo::service::STOP_WITH_APP);
    WITH_APP.store(true, std::sync::atomic::Ordering::SeqCst);
    // The visitor's X-Forwarded-Proto comes to it from its app, and it is given no --trust-proxy
    // of its own: it takes its app's signed word on the scheme, and says nothing of that header
    // (FEEDBACK70.md, Q-986, recheck; branch security).
    quillo::httpd::started_by_app();
    std::thread::spawn(|| {
        use std::io::Read;
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 64];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        APP_GONE.store(true, std::sync::atomic::Ordering::SeqCst);
        if !quillo::httpd::stopping() {
            begin_stop(false);
        }
    });
}

/// Runs the program. Whichever way it ends, a program that fails to load, has
/// nothing to serve or cannot listen included, what runs beside it stops
/// with it (FEEDBACK16.md, Q-123; branch feedback20-fixes).
/// `quillo fcgi`: the program answers FastCGI, not HTTP.
static FCGI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn run(file: &str, flags: &[String]) -> i32 {
    let code = run_program(file, flags);
    with::stop_all();
    code
}

fn run_program(file: &str, flags: &[String]) -> i32 {
    // Before the program's `.env` is read (src/sandbox.rs).
    quillo::sandbox::read_test_abi();
    let mut o = match run_options(flags) {
        Ok(o) => o,
        Err(code) => return code,
    };
    stop_with_app();
    // What whoever runs it allows (FEEDBACK41.md, Q-478; branch feedback40-43).
    if let Err(code) = with_policy(Path::new(file), &o.policies, true) {
        return code;
    }
    // A stop is waited for on a thread of its own. Under `--sandbox` (the option, or the policy
    // just read) that thread is started once the process is held (`sandbox_hold`), as every
    // thread must be: so the wait starts here, after the policy, where it started before it
    // (FEEDBACK119.md, Q-1911; branch feedback119).
    let sandbox = quillo::policy::sandbox() != 0;
    if !sandbox {
        install_stop();
    }
    if let Err(code) = policy_in_force(&mut o, flags) {
        return code;
    }
    if sandbox {
        if let Err(code) = sandbox_asked(&o) {
            return code;
        }
    }
    if let Err(code) = secure_start(file, &o, flags, true, false).and_then(|()| before_the_program(file, &o)).and_then(|()| secure_start(file, &o, flags, true, true)) {
        return code;
    }
    // Held to its quillo.confirmed, asked on a terminal, before any plugin is built
    // (FEEDBACK83.md, Q-1300, D.2; branch feedback82-85).
    let ask = std::io::IsTerminal::is_terminal(&std::io::stdin()) && std::io::IsTerminal::is_terminal(&std::io::stderr()) && !o.as_service && !FCGI.load(std::sync::atomic::Ordering::Relaxed);
    // A service its app started apart: the app's quillo.confirmed, in the app's folder, which the
    // app passes on (FEEDBACK83.md, Q-1300, found in review; branch feedback82-85).
    if o.program_root.is_some() && !o.as_service {
        eprintln!("quillo: `--program-root` is for a service its app starts apart (with --as-service)");
        return 2;
    }
    let app_dir = o.program_root.clone().filter(|_| o.as_service);
    let held = match &app_dir {
        Some(dir) => quillo::confirm::at_start_in(Path::new(file), dir, false),
        None => quillo::confirm::at_start(Path::new(file), ask),
    };
    if let Err(code) = held {
        return code;
    }
    // The Rust files not built yet, in one cargo call before the program runs, rather than one
    // `use` after another (FEEDBACK37.md, Q-454; branch feedback36-39).
    if let Ok(files) = quillo::native::rust_files(Path::new(file)) {
        // A prompt waited on the terminal, or a build ran: the layout is judged again as the
        // program loads (`load`), as a `.quillo` made meanwhile stopped the start only after the
        // top level ran (found by the verdict review of 0cc8547; FEEDBACK85.md, Q-1340; branch
        // feedback82-85).
        if ask || !files.is_empty() {
            LAYOUT_JUDGED.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        quillo::native::prebuild(&files);
    } else if ask {
        LAYOUT_JUDGED.store(false, std::sync::atomic::Ordering::Relaxed);
    }
    let host = o.host.clone().unwrap_or_else(|| "127.0.0.1".into());
    let port = o.port.clone().unwrap_or_else(|| std::env::var("PORT").unwrap_or_else(|_| "8080".into()));
    // A process manager may pass a socket's path in $PORT.
    let listen = o.listen.clone().or_else(|| {
        let p = port.strip_prefix("unix:");
        (o.port.is_none() && (p.is_some() || port.starts_with('/'))).then(|| PathBuf::from(p.unwrap_or(&port)))
    });
    let fcgi = FCGI.load(std::sync::atomic::Ordering::Relaxed);
    // A Unix socket only, where the policy says so: `--listen unix:PATH`, a socket's path in
    // `$PORT`, or `quillo fcgi` on the socket its web server gives (FEEDBACK82.md, Q-1280; branch
    // feedback82-85).
    if quillo::policy::get().run_forced("listen").is_some() && listen.is_none() && !(fcgi && o.port.is_none()) {
        let f = quillo::policy::get().origin_of("run.listen").map_or_else(|| "the policy".to_string(), |f| f.display().to_string());
        eprintln!("quillo: the policy {} has the program listen on a Unix socket only (run.listen = \"unix\"): give --listen unix:PATH", f);
        return 2;
    }
    // Nor a UDP port for WebTransport: none is opened on a Unix socket already (`start_jobs`);
    // said here, so that it stays so.
    if quillo::policy::get().run_forced("listen").is_some() {
        quillo::wt::DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if (listen.is_some() || fcgi) && (o.https || o.http3) {
        eprintln!("quillo: --https / --http3 listens on a network port, not a Unix socket or FastCGI");
        return 2;
    }
    // Nor one that tells others its port, which it does not listen on (`--join`).
    if (listen.is_some() || fcgi) && (o.split || o.instances > 1 || o.register.is_some() || o.join.is_some() || cfg!(not(unix))) {
        eprintln!("quillo: {} is for one process (not with --split, --instances, --register or --join), on Unix", if fcgi { "quillo fcgi" } else { "--listen unix:" });
        return 2;
    }
    if listen.as_ref().is_some_and(|l| l.as_os_str().len() <= 100) && !fcgi && !quillo::httpd::trusts_proxies() {
        eprintln!("quillo: every visitor through unix:{} is 127.0.0.1 to the program (one rate limit, one IP for all): give --trust-proxy 127.0.0.1 so that the web server's X-Forwarded-For is believed", listen.as_ref().unwrap().display());
    }
    let path = Path::new(file);
    // Announcements are signed with a key made from limer's secret: without
    // one, anyone who can reach a server could make its pages reload.
    let limer_secret = std::env::var("LIMER_ADMIN_SECRET").ok().filter(|s| !s.is_empty());
    if o.register.is_some() && limer_secret.is_none() {
        eprintln!("quillo: --register needs limer's admin secret in $LIMER_ADMIN_SECRET (and limer configured with it)");
        return 2;
    }
    // The secret goes with every heartbeat: over plain HTTP to another machine, in the clear.
    // Said at the start, which went on without a word; not refused, as limer's admin address
    // is plain HTTP on a network of its own in the guide's own setup (FEEDBACK125.md, Q-2031;
    // branch feedback123-130).
    if let Some(to) = o.register.as_deref().filter(|to| in_the_clear_beyond(to)) {
        eprintln!(
            "quillo: --register {} sends limer's admin secret over plain HTTP to another machine, every few seconds: anyone on the network between reads it, and with it puts a server of their own in the pool; register at an https:// address, or keep that network to these servers alone",
            quillo::fetch::url_shown(to)
        );
    }
    if !o.scale.is_empty() && !o.split {
        eprintln!("quillo: --scale goes with --split: quillo run app.qwe --split --scale risk=3");
        return 2;
    }
    let mut bound = None;
    // Held by the system from here, before the program is loaded and any plugin with it
    // (FEEDBACK119.md, Q-1911; branch feedback119). `--port 0`: bound first, as the rules name
    // the port the system gave; kept for the listen, but where each instance or FastCGI binds
    // its own.
    let mut port = port;
    if sandbox {
        let tcp = listen.is_none() && !(fcgi && o.port.is_none());
        if tcp && port.parse::<u16>() == Ok(0) {
            let listener = match quillo::server::bind_tcp(&format!("{}:{}", host, port)) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("quillo: {}", quillo::server::listen_failed(&format!("{}:{}", host, port), &e));
                    return 1;
                }
            };
            port = listener.local_addr().map_or_else(|_| port.clone(), |a| a.port().to_string());
            if o.instances <= 1 && !fcgi {
                bound = Some(listener);
            }
        }
        if let Err(code) = sandbox_hold(path, if tcp { port.parse().ok() } else { None }, listen.as_deref()) {
            return code;
        }
        install_stop();
    }
    // Each service its own process: started first, told where the others are.
    let _split = if o.split {
        if o.instances > 1 || o.register.is_some() {
            eprintln!("quillo: --split does not go with --instances or --register");
            return 2;
        }
        // Where the app listens, for its services' channels (FEEDBACK12.md,
        // Q-087; branch open-fixes). `--port 0`: bound before they start, so that they are told
        // the port the system gave, not 0 (FEEDBACK55.md, Q-843; branch feedback55).
        let port = if port.parse::<u16>() == Ok(0) {
            let listener = match quillo::server::bind_tcp(&format!("{}:{}", host, port)) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("quillo: {}", quillo::server::listen_failed(&format!("{}:{}", host, port), &e));
                    return 1;
                }
            };
            let given = listener.local_addr().map_or_else(|_| port.clone(), |a| a.port().to_string());
            bound = Some(listener);
            given
        } else {
            port.clone()
        };
        let reach = if host == "0.0.0.0" || host == "::" { "127.0.0.1" } else { host.as_str() };
        let app_url = if reach.contains(':') { format!("http://[{}]:{}", reach, port) } else { format!("http://{}:{}", reach, port) };
        // The whole tree checked once, here, before any service starts: an error in a service is
        // found before anything waits for it, and each warning is said once, not once a level.
        // The services started skip their own check (FEEDBACK40.md, Q-473; branch feedback40-43).
        // A file that is not there is said as it was, by `split` (`cannot read ...`).
        if o.static_check && path.exists() {
            // Under --watch an error does not stop it: the app then checks again as it loads, to
            // show the error on its pages.
            match static_errors(path) {
                Ok(tools) => {
                    o.checked = true;
                    o.tools = Some(tools);
                }
                Err(_) => o.checked = false,
            }
            if !o.checked && (!o.watch || quillo::policy::get().run.check) {
                return 1;
            }
        }
        // The services' processes count their private names' tags from the app's folder, as
        // they do in its process (FEEDBACK55.md, Q-807; branch feedback55).
        match quillo::service::split(path, o.watch, o.reload, o.static_check, o.checked, &o.scale, &app_url) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("quillo: {}", e);
                return 1;
            }
        }
    } else {
        None
    };
    if o.instances > 1 {
        return run_instances(path, o, &format!("{}:{}", host, port));
    }
    let tls = match serve_tls_for(&o) {
        Ok(t) => t,
        Err(code) => return code,
    };
    // A port asked for: `--port`, `--host`, `--listen`, `$PORT` (a platform that sets it, as Cloud
    // Run, Heroku and Render do, probes there), a flag or setting that answers over HTTP
    // (`--metrics`, `--describe`, `--query-stats`, `QUILLO_QUERY_STATS`), `--reload` (a program it
    // loads again may gain routes), a way of running that others reach it by (`--watch`'s pages,
    // `--split`'s services calling back, `--register`, `--join`, `--as-service`, `quillo fcgi`):
    // taken, it is an error, as it was (FEEDBACK72.md, Q-1011; branch feedback72-81).
    let port_env = std::env::var_os("PORT").is_some_and(|p| !p.is_empty());
    let stats_env = std::env::var("QUILLO_QUERY_STATS").is_ok_and(|v| v == "1" || v == "true");
    let asked = o.port.is_some() || o.host.is_some() || o.listen.is_some() || port_env || stats_env || o.asks_port || o.reload || o.watch || o.https || o.http3 || o.split || o.register.is_some() || o.join.is_some() || o.as_service || fcgi;
    let mut app = match load(path, &o) {
        Ok(Some(app)) => app,
        Ok(None) => return 0,
        Err(code) => return code,
    };
    warn_tls_alone(&o);
    let mut member = None;
    if let Some(admin) = o.register {
        let Ok(port) = port.parse::<u16>() else {
            eprintln!("quillo: --register needs a numeric --port");
            return 2;
        };
        let service = o.service.unwrap_or_else(|| {
            path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "app".into())
        });
        let Some(secret) = limer_secret else { return 2 };
        let m = quillo::cluster::Membership { admin, service, port, secret };
        member = Some(m.clone());
        app.cluster_key = Some(m.key());
        quillo::cluster::join(app.shared(), m);
    }
    // One more copy of a service, joining an app as it runs (FEEDBACK10.md,
    // Q-074; branch feedback10-fixes).
    let joining = match &o.join {
        Some(url) if o.as_service => {
            let Ok(port) = port.parse::<u16>() else {
                eprintln!("quillo: --join needs a numeric --port");
                return 2;
            };
            let service = o.service_name.clone().unwrap_or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
            Some(quillo::service::Joining::start(url.clone(), service, port))
        }
        Some(_) => {
            eprintln!("quillo: --join is for a copy of a service: quillo run risk.qwe --as-service --join http://app:8080");
            return 2;
        }
        None => None,
    };
    stop_on_signal_with(member, joining);
    #[cfg(unix)]
    if fcgi {
        let source = match (&listen, &o.port) {
            (Some(sock), _) => quillo::server::fcgi_unix(sock, o.socket_mode),
            (None, Some(_)) => quillo::server::bind_tcp(&format!("{}:{}", host, port)).map(quillo::fcgi::Source::Tcp).map_err(|e| quillo::server::listen_failed(&format!("{}:{}", host, port), &e)),
            (None, None) => quillo::fcgi::from_fd0(),
        };
        return match source.and_then(|s| quillo::server::serve_fcgi(app, s, listen.as_deref(), o.workers)) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("quillo: {}", e);
                1
            }
        };
    }
    // Nothing to serve over HTTP and no port asked for: the default port all the same while it is
    // free, as 0.8.9 had it, so health and metrics are where a deployment's probe looks
    // (Kubernetes, Docker's HEALTHCHECK, Fly.io and ECS set no `$PORT`); taken, the program runs
    // without one, where it stopped at once beside the app on 8080 it fed (FEEDBACK72.md, Q-1011,
    // the decision after review; branch feedback72-81).
    if !asked && listen.is_none() && bound.is_none() && !app.serves_http() {
        match quillo::server::bind_tcp(&format!("{}:{}", host, port)) {
            Ok(listener) => bound = Some(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                eprintln!("quillo: {} is taken; this program serves nothing over HTTP, so it runs without a port (give --port for /_quillo/health)", port);
                return match quillo::server::serve_portless(app, o.workers) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("quillo: {}", e);
                        1
                    }
                };
            }
            // Said as before, by the listen below.
            Err(_) => {}
        }
    }
    #[cfg(unix)]
    if let Some(sock) = &listen {
        return match quillo::server::serve_unix(app, sock, o.socket_mode, o.workers) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("quillo: {}", e);
                1
            }
        };
    }
    let served = match (bound, tls) {
        (Some(listener), Some(t)) => quillo::server::serve_tls_bound(app, listener, o.workers, t),
        (None, Some(t)) => quillo::server::serve_tls(app, &format!("{}:{}", host, port), o.workers, t),
        (Some(listener), None) => quillo::server::serve_bound(app, listener, o.workers),
        (None, None) => quillo::server::serve(app, &format!("{}:{}", host, port), o.workers),
    };
    match served {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("quillo: {}", e);
            1
        }
    }
}

/// Prints the checker's findings; `Err` when there are errors. The error
/// text is empty because everything has been printed already.
/// Its tools as the checker read them, for the MCP door (FEEDBACK56.md, C.2; branch feedback56).
fn static_errors(path: &Path) -> Result<Vec<quillo::mcp::Tool>, String> {
    let analysis = quillo::check::check_file_opts(path, Default::default(), quillo::check::Options::plain());
    for d in &analysis.diagnostics {
        eprintln!("{}", d);
    }
    if analysis.errors().next().is_some() {
        if !analysis.syntax_errors.is_empty() {
            eprintln!("note: {}", quillo::error::which_quillo());
        }
        return Err(String::new());
    }
    Ok(quillo::mcp::tools(&analysis))
}


/// Reads the policy that applies to `main` and puts it in force; `say` prints what it is.
fn with_policy(main: &Path, extra: &[PathBuf], say: bool) -> Result<(), i32> {
    match quillo::policy::load(main, extra) {
        Ok(p) => {
            if say && !p.files.is_empty() {
                eprintln!("quillo: {}", p.summary());
            }
            if !p.build {
                quillo::native::NO_BUILD.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            // Each policy file is the program's own, served by no name, a hard link's included:
            // known by its identity, as the settings are (FEEDBACK75.md, Q-1088, found in review;
            // branch feedback75).
            for f in &p.files {
                quillo::builtins::protect_named(f, quillo::builtins::OWN_POLICY);
            }
            quillo::policy::set(p);
            Ok(())
        }
        Err(e) => {
            eprintln!("quillo: {}", e);
            Err(2)
        }
    }
}

fn check(file: &str, opts: quillo::check::Options) -> i32 {
    let mut analysis = quillo::check::check_file_opts(Path::new(file), Default::default(), opts);
    // What its files reach: against the policy's hosts and its quillo.confirmed (FEEDBACK83.md,
    // Q-1300 to Q-1305; branch feedback82-85).
    let reach = quillo::confirm::for_check(Path::new(file), &analysis.parsed);
    analysis.diagnostics.extend(reach);
    for d in &analysis.diagnostics {
        eprintln!("{}", d);
    }
    let errors = analysis.errors().count();
    let warnings = analysis.diagnostics.len() - errors;
    if errors > 0 {
        if !analysis.syntax_errors.is_empty() {
            eprintln!("note: {}", quillo::error::which_quillo());
        }
        eprintln!("quillo: {} error{}{}", errors, if errors == 1 { "" } else { "s" }, plural_warnings(warnings));
        return 1;
    }
    // The whole program: the file and those it `use`s.
    let count = |k: SymbolKind| analysis.symbols.iter().filter(|s| s.kind == k).count();
    let files = analysis.symbols.iter().map(|s| s.file.as_str()).chain([file]).collect::<std::collections::HashSet<_>>().len();
    // "1 route", not "1 routes" (FEEDBACK45.md, Q-528; branch feedback40-43).
    let some = |n: usize, what: &str| format!("{} {}{}", n, what, if n == 1 { "" } else { "s" });
    let tests = count(SymbolKind::TestFn);
    println!(
        "{}: ok ({}, {}, {}{}{}{}){}",
        file,
        some(count(SymbolKind::Route), "route"),
        some(count(SymbolKind::Function) + count(SymbolKind::ServerFn) + count(SymbolKind::View), "function"),
        some(count(SymbolKind::Component), "component"),
        if tests > 0 { format!(", {}", some(tests, "test")) } else { String::new() },
        String::new(),
        if files > 1 { format!(", in {} files", files) } else { String::new() },
        plural_warnings(warnings)
    );
    0
}

fn plural_warnings(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => ", 1 warning".into(),
        n => format!(", {} warnings", n),
    }
}

/// Whether the REPL shows a bare expression's null as `null`, as it shows `true` or `"Rex"`: a
/// missing field (`p.age`) printed nothing, like a line that did nothing (FEEDBACK73.md, Q-1023;
/// branch feedback72-81). Only where null is what was asked for: a name, a field (`p.age`), an
/// index (`xs[9]`), a literal. A call whose value is null shows nothing, as before (`null` after
/// each `print(...)` or `db.open("app.db")` would be noise, as FEEDBACK73 warns, and the guide
/// counts on the silence), nor does an `if`, a `match` or a block. A statement (`let`, `fn`, an
/// assignment) is no expression, and shows nothing.
fn shows_null(e: &quillo::ast::Expr) -> bool {
    use quillo::ast::Expr;
    matches!(e, Expr::Lit(_) | Expr::Ident(..) | Expr::Field(..) | Expr::Index(..))
}

fn repl(prompts: bool) -> i32 {
    let mut interp = Interp::new(".");
    let stdin = io::stdin();
    let mut buf = String::new();
    let mut kept: Vec<Vec<Stmt>> = Vec::new();
    // From a pipe, the output is the answers alone, as Python's REPL does, and input that ends
    // with a statement open is an error (FEEDBACK31.md, Q-388; branch feedback27-35-fixes).
    #[cfg(unix)]
    let terminal = prompts || unsafe { libc::isatty(0) } == 1;
    #[cfg(not(unix))]
    let terminal = { let _ = prompts; true };
    if terminal {
        println!("Quillo {} — enter expressions; Ctrl-D exits", quillo::version());
        // The program here, which `quillo run` serves (FEEDBACK6.md, Q-059; branch feedback6-fixes).
        if Path::new("main.qwe").is_file() {
            println!("main.qwe is here: `quillo run` serves it");
        }
    }
    let mut line_no = 0usize;
    let mut began = 0usize;
    let mut failed = false;
    loop {
        if terminal {
            print!("{}", if buf.is_empty() { "quillo> " } else { "....> " });
            let _ = io::stdout().flush();
        }
        // Read as bytes: a line that is not UTF-8 is said and skipped, and the input goes on, where
        // it was taken for the end, with exit 0 (FEEDBACK55.md, Q-848; branch feedback55).
        let mut bytes = Vec::new();
        let read = stdin.lock().read_until(b'\n', &mut bytes).unwrap_or(0);
        let line = match String::from_utf8(bytes) {
            Ok(l) => l,
            Err(e) => {
                line_no += 1;
                let ok = &e.as_bytes()[..e.utf8_error().valid_up_to()];
                let col = String::from_utf8_lossy(ok).chars().count() + 1;
                eprintln!("error: line {} is not UTF-8 text (byte 0x{:02X} at column {}): skipped", line_no, e.as_bytes()[ok.len()], col);
                failed = true;
                continue;
            }
        };
        if read == 0 {
            if !buf.trim().is_empty() {
                let what = Parser::new(&buf).parse_program().err().map_or_else(String::new, |e| format!(": {}", e.msg));
                eprintln!("error: the input ended inside the statement that began on line {}{}", began, what);
                return 1;
            }
            if terminal {
                println!();
            }
            return if failed && !terminal { 1 } else { 0 };
        }
        line_no += 1;
        if buf.is_empty() {
            began = line_no;
        }
        buf.push_str(&line);
        let stmts = match Parser::new(&buf).parse_program() {
            Ok(s) => s,
            // A bracket left open is said by where it opened (FEEDBACK108.md, Q-1613; branch
            // feedback107-109).
            Err(e) if quillo::parser::wants_more(&e.msg) => continue,
            Err(e) => {
                eprintln!("error: {}", e);
                failed = true;
                buf.clear();
                continue;
            }
        };
        buf.clear();
        let globals = interp.globals.clone();
        // Kept for the session: a compiled loop's code goes by where its loop is (src/jitloop.rs).
        kept.push(stmts);
        let stmts = kept.last().expect("just pushed");
        for s in stmts {
            match interp.exec_stmt(s, &globals) {
                Ok(v) => {
                    if let Stmt::Expr(e) = s {
                        if !matches!(v, Value::Nil) || shows_null(e) {
                            println!("{}", v.repr());
                        }
                    }
                }
                Err(Ctrl::Return(v)) => println!("{}", v.repr()),
                Err(Ctrl::Reply(r)) => println!("<reply {}>", r.status),
                Err(Ctrl::Error(e)) => {
                    eprintln!("error: {}", e);
                    failed = true;
                    break;
                }
            }
        }
    }
}
