//! `--sandbox`: the system's own hold on a start (FEEDBACK119.md, Q-1911; branch feedback119).
//!
//! The policy, `quillo.confirmed` and the effects are held by Quillo, in its builtins. A native
//! plugin is machine code in the same process: one that says `effects: none` and reads a file
//! through a crate the reading does not know (Q-1910), starts a shell or opens a socket is held
//! by nothing of that. Here the kernel is asked to hold the whole process, plugin and all, to
//! what the start was confirmed for:
//!
//! - **Landlock** for files (which may be read, written, run) and, from its ABI 4, the TCP ports
//!   bound and connected to; from ABI 6, no signal to a process outside and no abstract Unix
//!   socket of one. Asked through the `landlock` crate, at the ABI this code was tested with
//!   (`TESTED_ABI`) or the kernel's, whichever is less.
//! - **seccomp**, a deny-list: the calls no Quillo program makes and an escape would (`REFUSED`),
//!   answered `EPERM`; and `execve` where nothing may be run. Never an allow-list: which calls
//!   glibc makes changes with its version and the kernel's, and one wrong entry stops a server.
//!   Never W^X either: the JIT makes code (Q-1912 is the answer where a host refuses that).
//! - **no new privileges**, which both need.
//!
//! The rules are worked out from what is known before the program runs (`rules`): the policy's
//! effects, the options, and the lists of `quillo.confirmed`, which must be complete (the user's
//! decision 2 of 2026-12-13). They are put on the main thread and on the program's thread
//! (`hold`), before any other thread is started and before a plugin is loaded, so that every
//! thread has them from its first instruction: Landlock before its ABI 8 holds only the thread
//! that asks and those it starts.
//!
//! What a kernel cannot hold is said, and the start goes on; `sandbox = "strict"` stops it
//! there (decision 3). Linux only: elsewhere nothing is held, which is said the same way.
//!
//! What stays Quillo's: Landlock knows ports, not addresses, so `[http] hosts` and `[http]
//! private` are the builtins' still; and it has no say over `env()`, a database's rows, CPU or
//! memory.

use crate::ast::{effect_bit, Effects};
use std::path::{Path, PathBuf};

/// The highest Landlock ABI these rules were tested on. A newer kernel's is used as this one:
/// ABI 9 holds named Unix sockets and ABI 10 UDP ports, which a resolver, a database's socket and
/// HTTP/3 use, and nothing here was run where they are held.
pub const TESTED_ABI: i32 = 8;

/// What a start may reach, as the kernel is asked to hold it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Rules {
    /// Read: a file, or a folder with all that is under it.
    pub read: Vec<PathBuf>,
    /// Read and written, and for a folder, made and removed in.
    pub write: Vec<PathBuf>,
    /// Run. None where nothing may be run (`run` is false).
    pub exec: Vec<PathBuf>,
    /// The TCP ports listened on.
    pub bind: Vec<u16>,
    /// The TCP ports connected to; None for any, where the policy allows `net`.
    pub connect: Option<Vec<u16>>,
    /// Whether another program may be started: the policy allows `run`.
    pub run: bool,
    /// No policy names effects: `run` and `connect` are as the program's Rust files say
    /// (`Start::said`), and the start's line says that of them.
    pub said: bool,
    /// What is said of the rules themselves, each a line of the start.
    pub notes: Vec<String>,
}

/// What a start is, as far as the rules go: read before the program runs.
#[derive(Debug, Default, Clone)]
pub struct Start {
    /// The running binary.
    pub exe: PathBuf,
    /// The program's folder.
    pub dir: PathBuf,
    /// The effects the policy allows.
    pub effects: Effects,
    /// Where no policy names effects (all are allowed): the effects the program's Rust files say
    /// they have (`confirm::rust_said`). A program is then started, and a port of any number
    /// connected to, only where one of them says `run` or `net`: with every effect allowed the
    /// hold was the files' alone for a plugin that starts a program or opens a port
    /// (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports).
    pub said: Option<Effects>,
    /// What `quillo.confirmed` lists.
    pub reach: crate::confirm::Reach,
    /// `--allow-path`'s folders, as the policy held them.
    pub allow_paths: Vec<PathBuf>,
    /// The TCP port listened on (0: one the system gives), or the Unix socket.
    pub port: Option<u16>,
    pub socket: Option<PathBuf>,
    /// The TLS certificate and key.
    pub tls: Vec<PathBuf>,
    /// The databases the settings name: `QUILLO_DB`, `QUILLO_SYSTEM_DB`.
    pub dbs: Vec<String>,
    /// Quillo's folder in the user's cache: the record of what this machine built, read as a
    /// held plugin is loaded.
    pub cache: Vec<PathBuf>,
    /// The start's own temporary folder (`private_temp`).
    pub temp: Option<PathBuf>,
    /// The ports of what the options name beside the program: none in this version.
    pub ports: Vec<u16>,
}

/// What every Quillo process reads of the system (the report's census of a server under load,
/// `strace -f`): the loader's and the C library's files, the count of processors, the clock's
/// zone. Folders are read with all under them.
const SYSTEM_READ: &[&str] = &[
    "/lib",
    "/lib64",
    "/usr/lib",
    "/usr/lib64",
    "/usr/local/lib",
    "/etc/ld.so.cache",
    "/etc/ld.so.preload",
    "/sys/devices/system/cpu",
    // How many processors and how much memory the process may use: the allocator's and the
    // standard library's readings, and a container's limits.
    "/proc/sys/vm/overcommit_memory",
    "/proc/meminfo",
    "/proc/cpuinfo",
    "/proc/stat",
    "/sys/fs/cgroup",
    "/dev/urandom",
    "/dev/random",
    "/etc/localtime",
    "/usr/share/zoneinfo",
    // Root's record of the caches it built (src/client_cache.rs).
    "/var/lib/quillo/caches",
];

/// What a name is looked up with (glibc's resolver, and the services it asks), read where the
/// start may reach another machine.
const RESOLVER_READ: &[&str] = &["/etc/resolv.conf", "/etc/hosts", "/etc/nsswitch.conf", "/etc/gai.conf", "/etc/host.conf", "/etc/services", "/run/systemd/resolve"];

/// The system's certificates, for a TLS connection out (`rustls-native-certs`).
const CERTS_READ: &[&str] = &["/etc/ssl/certs", "/etc/ssl/cert.pem", "/etc/pki/tls/certs", "/etc/pki/ca-trust/extracted", "/etc/ca-certificates", "/usr/share/ca-certificates", "/usr/local/share/ca-certificates"];

/// Where the system's programs are, run from where the policy allows `run`.
const SYSTEM_RUN: &[&str] = &["/bin", "/sbin", "/usr/bin", "/usr/sbin", "/usr/local/bin", "/usr/libexec", "/lib", "/lib64", "/usr/lib", "/usr/lib64"];

fn push(list: &mut Vec<PathBuf>, p: PathBuf) {
    if !list.contains(&p) {
        list.push(p);
    }
}

/// A database the settings name, as the rules need it: the port of a server's address, or the
/// folder of a file (SQLite makes its `-wal`, `-shm` and `-journal` beside it).
#[derive(Debug, PartialEq)]
enum Db {
    Port(u16),
    /// A server reached by a socket in a folder, or with no port to tell: no rule.
    Other,
    File(PathBuf),
    Memory,
}

/// The files a database's address names for its TLS (`sslrootcert`, `sslcert`, `sslkey` of
/// PostgreSQL's, `ssl_ca` of MySQL's): read as the connection is made.
fn db_files(target: &str) -> Vec<PathBuf> {
    let Ok(u) = url::Url::parse(target.trim()) else { return Vec::new() };
    u.query_pairs().filter(|(k, v)| matches!(k.as_ref(), "sslrootcert" | "sslcert" | "sslkey" | "ssl_ca") && Path::new(v.as_ref()).is_absolute()).map(|(_, v)| PathBuf::from(v.as_ref())).collect()
}

fn db_of(target: &str, dir: &Path) -> Db {
    let t = target.trim();
    if t.is_empty() || t == ":memory:" {
        return Db::Memory;
    }
    if let Some((scheme, _)) = t.split_once("://") {
        let default = match scheme.to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" => 5432,
            "mysql" | "mariadb" => 3306,
            _ => return Db::Other,
        };
        return match url::Url::parse(t) {
            // A socket's folder as the host (`postgres://%2Fvar%2Frun%2Fpostgresql/db`).
            Ok(u) if u.host_str().is_some_and(|h| h.starts_with('/') || h.starts_with("%2F") || h.starts_with("%2f")) => Db::Other,
            Ok(u) => Db::Port(u.port().unwrap_or(default)),
            Err(_) => Db::Other,
        };
    }
    let file = t.strip_prefix("file:").map_or(t, |f| f.split('?').next().unwrap_or(f));
    let full = if Path::new(file).is_absolute() { PathBuf::from(file) } else { dir.join(file) };
    match full.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => Db::File(folder.to_path_buf()),
        _ => Db::Other,
    }
}

/// The rules of a start. Only what is there can be named to the kernel: a confirmed path that
/// is not there yet is said (`Rules::notes`), and is not reachable later.
pub fn rules(s: &Start) -> Rules {
    let has = |e: &str| s.effects & effect_bit(e) != 0;
    // `run` and `net`, which no builtin needs to start a program or to dial a port: as the Rust
    // files say, where no policy says.
    let says = |e: &str| has(e) && s.said.map_or(true, |said| said & effect_bit(e) != 0);
    let there = |p: &Path| std::fs::symlink_metadata(p).is_ok();
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let dir = real(&s.dir);
    let mut r = Rules { run: says("run"), said: s.said.is_some(), ..Default::default() };
    for p in SYSTEM_READ {
        if there(Path::new(p)) {
            push(&mut r.read, PathBuf::from(p));
        }
    }
    // Its own state, as the kernel shows it (`/proc/self` is the process's own folder there).
    if let Ok(own) = Path::new("/proc/self").canonicalize() {
        push(&mut r.read, own);
    }
    if there(Path::new("/dev/null")) {
        push(&mut r.write, PathBuf::from("/dev/null"));
    }
    // The program: read, never written, so that what runs cannot rewrite what is run next, its
    // quillo.confirmed and its policy among it.
    push(&mut r.read, dir.clone());
    // What Quillo keeps beside it, and the built plugins: read, and `.quillo` written.
    let kept = dir.join(".quillo");
    if there(&kept) {
        push(&mut r.write, real(&kept));
    }
    for c in s.cache.iter().filter(|c| there(c)) {
        push(&mut r.read, real(c));
    }
    // What is not there at the start, to read and to write: said at the end, unless a rule for a
    // folder above it reaches it once it is made.
    let (mut absent_read, mut absent_write): (Vec<PathBuf>, Vec<PathBuf>) = (Vec::new(), Vec::new());
    let mut writable_program = false;
    let mut writes: Vec<PathBuf> = Vec::new();
    for (p, folder) in &s.reach.write {
        // A file: its folder, where the system makes what goes with it (a database's journal),
        // and where a file not there yet is made.
        match if *folder { Some(p.as_path()) } else { p.parent() } {
            Some(f) if there(f) => push(&mut writes, real(f)),
            _ => push(&mut absent_write, p.clone()),
        }
    }
    for folder in &s.allow_paths {
        if there(folder) {
            push(&mut writes, real(folder));
        }
    }
    for target in &s.dbs {
        if let Db::File(folder) = db_of(target, &dir) {
            if there(&folder) {
                push(&mut writes, real(&folder));
            } else {
                push(&mut absent_write, folder);
            }
        }
    }
    // The system database, `quillo-system.db` beside the program where no setting names one:
    // written there only if it is there already. A program that makes it later is told to name a
    // folder for it (`refusal`).
    if there(&dir.join("quillo-system.db")) {
        push(&mut writes, dir.clone());
    }
    for w in writes {
        writable_program |= dir.starts_with(&w);
        push(&mut r.write, w);
    }
    for (p, _) in &s.reach.read {
        if there(p) {
            push(&mut r.read, real(p));
        } else {
            push(&mut absent_read, p.clone());
        }
    }
    for f in s.tls.iter().cloned().chain(s.dbs.iter().flat_map(|d| db_files(d))) {
        if there(&f) {
            push(&mut r.read, real(&f));
        }
    }
    // Its own temporary folder: a held plugin's private copy, a database's sorting, the socket
    // of its own calls where it listens on none.
    if let Some(t) = s.temp.as_ref().filter(|t| there(t)) {
        push(&mut r.write, real(t));
    }
    // The port, or the socket's folder: a socket is made in it, and an old one removed.
    if let Some(p) = s.port {
        r.bind.push(p);
    }
    if let Some(folder) = s.socket.as_ref().and_then(|p| p.parent()).filter(|f| there(f)) {
        let folder = real(if folder.as_os_str().is_empty() { Path::new(".") } else { folder });
        writable_program |= dir.starts_with(&folder);
        push(&mut r.write, folder);
    }
    // Out: any port where the policy allows `net`; else the web's and the databases'.
    let mut ports: Vec<u16> = s.ports.clone();
    // Its own port: its jobs, ticks and packets reach it as requests to itself (src/jobs.rs).
    ports.extend(s.port.filter(|p| *p != 0));
    let own = ports.len();
    if has("http") {
        ports.extend([80, 443]);
    }
    if has("db") {
        for target in &s.dbs {
            if let Db::Port(p) = db_of(target, &dir) {
                ports.push(p);
            }
        }
    }
    // The ports `quillo.confirmed` names with its hosts: a database's the program writes the
    // address of, an API's own. Before, only the web's two and the settings' databases were
    // known, and `db.open("postgres://db:5433/app")` was refused by the system unless the policy
    // allowed `net`, which opens every port (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports).
    if has("http") || has("db") {
        ports.extend(&s.reach.ports);
    }
    let out = has("net") || ports.len() > own || (has("db") && s.dbs.iter().any(|d| db_of(d, &dir) == Db::Other));
    if out {
        // A name's lookup: the resolver's files, and its answer over TCP when it is long.
        ports.push(53);
        for p in RESOLVER_READ.iter().chain(CERTS_READ) {
            if there(Path::new(p)) {
                push(&mut r.read, PathBuf::from(p));
            }
        }
    }
    ports.sort_unstable();
    ports.dedup();
    r.connect = if says("net") { None } else { Some(ports) };
    if r.run {
        push(&mut r.exec, real(&s.exe));
        for p in SYSTEM_RUN {
            if there(Path::new(p)) {
                push(&mut r.exec, PathBuf::from(p));
            }
        }
    }
    if writable_program {
        r.notes.push("the program's own folder is written to (a database, a socket or a confirmed path is in it), so what runs can change the program's files: keep what is written in a folder of its own (data/)".to_string());
    }
    // A path under a folder the rules name is reached when it is made: a file read in the
    // program's own folder, one written in a folder that is written. The rest is said. (A rule to
    // write is one to read too.)
    let under = |p: &Path, rules: &[PathBuf]| rules.iter().any(|f| p.starts_with(f));
    let mut absent: Vec<String> = s.reach.unreal.clone();
    absent.extend(absent_write.iter().filter(|p| !under(p, &r.write)).map(|p| p.display().to_string()));
    absent.extend(absent_read.iter().filter(|p| !under(p, &r.read) && !under(p, &r.write)).map(|p| p.display().to_string()));
    absent.sort();
    absent.dedup();
    if !absent.is_empty() {
        r.notes.push(format!("not there at the start, so not reached later: {}", absent.join(", ")));
    }
    r
}

/// The start's note where no policy names effects (`Rules::said`): what `run` and `net` are held
/// to, and how to say otherwise (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports).
pub fn said_note(r: &Rules) -> String {
    let run = if r.run { "a program is started, as one says `run`" } else { "no program is started" };
    let net = if r.connect.is_none() { "any port is connected to, as one says `net`" } else { "only the ports named are connected to" };
    format!("no policy says which effects are allowed, so `run` and `net` are what the program's Rust files say: {}; {} (`[effects] allow = [...]` in quillo.policy says it for the start)", run, net)
}

/// What holds, once `hold` has asked.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Held {
    /// The kernel's Landlock ABI (0: none), and the one used: the least of it, `TESTED_ABI` and
    /// what a test asks for.
    pub kernel: i32,
    pub abi: i32,
    /// Why there is no Landlock, where there is none.
    pub no_landlock: Option<String>,
    /// How many calls seccomp refuses (0: no seccomp).
    pub refused: usize,
    pub no_new_privs: bool,
}

/// Linux's name for each ABI's first kernel, for what an older one does not hold.
fn since(abi: i32) -> &'static str {
    match abi {
        1 => "Linux 5.13",
        4 => "Linux 6.7",
        6 => "Linux 6.12",
        _ => "a newer Linux",
    }
}

impl Held {
    /// What the rules ask for that is not held here, each said in a few words; none where all is.
    pub fn not_held(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.abi < 1 {
            out.push(match &self.no_landlock {
                Some(why) => format!("files and TCP ports ({})", why),
                None => format!("files and TCP ports (Landlock, {})", since(1)),
            });
        } else {
            if self.abi < 4 {
                out.push(format!("TCP ports (Landlock 4, {})", since(4)));
            }
            if self.abi < 6 {
                out.push(format!("signals and abstract sockets kept inside (Landlock 6, {})", since(6)));
            }
        }
        if self.refused == 0 {
            out.push("the system calls an escape makes (seccomp)".to_string());
        }
        if !self.no_new_privs {
            out.push("no new privileges".to_string());
        }
        out
    }

    /// Whether anything holds at all: where nothing does, what is not held says it all.
    pub fn any(&self) -> bool {
        self.abi >= 1 || self.refused > 0 || self.no_new_privs
    }

    /// What this system holds and what it does not, with no rules named: for `quillo policy`.
    pub fn says(&self) -> String {
        let mut parts = Vec::new();
        if self.abi >= 1 {
            let of = if self.kernel > self.abi { format!(" of the kernel's {}", self.kernel) } else { String::new() };
            parts.push(format!("Landlock {}{}", self.abi, of));
        }
        if self.refused > 0 {
            parts.push("seccomp".to_string());
        }
        if self.no_new_privs {
            parts.push("no new privileges".to_string());
        }
        let not = self.not_held();
        format!("the sandbox on this system: {}{}", if parts.is_empty() { "nothing".to_string() } else { parts.join(", ") }, if not.is_empty() { String::new() } else { format!("; not held: {}", not.join("; ")) })
    }

    /// The start's line: what holds.
    pub fn line(&self, r: &Rules) -> String {
        let mut parts = Vec::new();
        if self.abi >= 1 {
            let files = r.read.len() + r.write.len() + r.exec.len();
            let mut inside = format!("files: {} {}", files, if files == 1 { "rule" } else { "rules" });
            if self.abi >= 4 {
                let ports = |p: &[u16]| if p.is_empty() { "none".to_string() } else { p.iter().map(u16::to_string).collect::<Vec<_>>().join(", ") };
                let connect = match &r.connect {
                    None if r.said => "any port (a Rust file says `net`)".to_string(),
                    None => "any port (the policy allows `net`)".to_string(),
                    Some(p) => ports(p),
                };
                inside.push_str(&format!("; TCP: bind {}, connect {}", ports(&r.bind), connect));
            }
            let of = if self.kernel > self.abi { format!(" of the kernel's {}", self.kernel) } else { String::new() };
            parts.push(format!("Landlock {}{} ({})", self.abi, of, inside));
        }
        if self.refused > 0 {
            parts.push(format!("seccomp ({} calls refused, {})", self.refused, match (r.run, r.said) {
                (true, true) => "programs run as a Rust file says `run`",
                (true, false) => "programs run as the policy allows `run`",
                (false, _) => "no program run",
            }));
        }
        if self.no_new_privs {
            parts.push("no new privileges".to_string());
        }
        if parts.is_empty() {
            return "sandbox: nothing is held".to_string();
        }
        format!("sandbox: {}", parts.join(", "))
    }
}

/// What is in force in this process, for `--metrics` and for a refusal's words.
static IN_FORCE: std::sync::OnceLock<Held> = std::sync::OnceLock::new();

/// The Landlock ABI this process is held at: 0 where it is not held by Landlock.
pub fn abi_in_force() -> i32 {
    IN_FORCE.get().map_or(0, |h| h.abi)
}

/// How this process is held, for `--metrics`: 0 by no sandbox, 1 in part (the start said what is
/// not held), 2 in all that was asked.
pub fn held_in_force() -> u8 {
    match IN_FORCE.get() {
        Some(h) if h.any() => 1 + h.not_held().is_empty() as u8,
        _ => 0,
    }
}

/// What to add to an error of the system's that the sandbox may be the cause of (`EACCES`,
/// `EPERM`), so that a refusal names it: the log said `Permission denied (os error 13)` of a
/// file every user may read. Empty where no sandbox holds the process, or the error is another.
pub fn refusal(e: &std::io::Error) -> &'static str {
    if !IN_FORCE.get().is_some_and(Held::any) || e.kind() != std::io::ErrorKind::PermissionDenied {
        return "";
    }
    " (--sandbox holds this start to the policy and quillo.confirmed: a path or a port they do not name is refused by the system; `quillo policy` and `quillo confirm --list` show them)"
}

// ---- the start's own temporary folder ---------------------------------------------------------

/// The temporary folder of a held start, once made (`private_temp`).
static TEMP: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The held start's own temporary folder, where it has one: what `std::env::temp_dir` gives it
/// too, as `TMPDIR` names it.
pub fn temp() -> Option<&'static Path> {
    TEMP.get().map(PathBuf::as_path)
}

/// Makes the start's own temporary folder, and has the process use it (`TMPDIR`): a held start
/// writes nowhere else that is temporary, and reads no other process's files there. In the
/// temporary folder of whoever starts Quillo (`/tmp` where `.env` set it, as a pinned build's
/// folder is taken; src/native.rs). Call before the hold, and before any other thread reads the
/// environment.
#[cfg(target_os = "linux")]
pub fn private_temp() -> Result<PathBuf, String> {
    let from_file = ["TMPDIR", "TMP", "TEMP"].iter().any(|k| crate::dotenv::set_by_file(k));
    let base = if from_file { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    let base = base.canonicalize().map_err(|e| format!("cannot use the temporary folder {}: {}", base.display(), e))?;
    let dir = private_temp_in(&base, std::process::id())?;
    std::env::set_var("TMPDIR", &dir);
    let _ = TEMP.set(dir.clone());
    Ok(dir)
}

/// The start's folder in `base`, `quillo-sbx-PID-...`: this user's alone, under a name no one can
/// guess. The kernel's rules let a held start empty its folder and not remove it (that is asked
/// of the folder above, which it may not write), so the folders of starts that have ended are
/// removed here first, by the next one: those named for a process that is no more, this user's.
#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn private_temp_in(base: &Path, pid: u32) -> Result<PathBuf, String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    const NAME: &str = "quillo-sbx-";
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(of) = name.to_str().and_then(|n| n.strip_prefix(NAME)).and_then(|n| n.split('-').next()).and_then(|n| n.parse::<i32>().ok()) else { continue };
        let ours = std::fs::symlink_metadata(entry.path()).is_ok_and(|m| m.file_type().is_dir() && m.uid() == me);
        // SAFETY: signal 0 sends nothing: it asks whether the process is there.
        let gone = of > 0 && unsafe { libc::kill(of, 0) } != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if ours && gone {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let dir = base.join(format!("{}{}-{}", NAME, pid, crate::service::new_id(12)));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|e| format!("cannot make the start's temporary folder {}: {}", dir.display(), e))?;
    alone_or_removed(&dir, me)?;
    Ok(dir)
}

/// The folder just made is a folder, no link, user `me`'s, that no one else may enter: one that
/// is not (a folder above it whose rules give its group a way in) is removed, and said.
#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn alone_or_removed(dir: &Path, me: u32) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if !m.file_type().is_dir() || m.uid() != me || m.mode() & 0o077 != 0 {
        let _ = std::fs::remove_dir(dir);
        return Err(format!("the start's temporary folder {} is not this user's alone", dir.display()));
    }
    Ok(())
}

// ---- the main thread ---------------------------------------------------------------------------

/// Something for the main thread to do, which waits for the program's thread (src/main.rs).
pub type Job = Box<dyn FnOnce() + Send>;

static MAIN: std::sync::Mutex<Option<std::sync::mpsc::Sender<Job>>> = std::sync::Mutex::new(None);

/// The main thread takes jobs from here on (`main_does`), until `main_done`.
pub fn main_waits() -> std::sync::mpsc::Receiver<Job> {
    let (tx, rx) = std::sync::mpsc::channel();
    *MAIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
    rx
}

/// The program's thread has ended: the main thread stops waiting for jobs.
pub fn main_done() {
    MAIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
}

/// `f` on the main thread, and what it gave; None where the main thread takes no jobs (a test
/// in its own process, a program embedded in another).
pub fn main_does<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Option<R> {
    let (tx, rx) = std::sync::mpsc::channel();
    let job: Job = Box::new(move || {
        let _ = tx.send(f());
    });
    MAIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref()?.send(job).ok()?;
    rx.recv().ok()
}

// ---- the hold ----------------------------------------------------------------------------------

/// `QUILLO_SANDBOX_ABI_FOR_TESTS`: a Landlock ABI to use in place of the kernel's when it is
/// less, as an older kernel has, for a test of what is said and held there. Read once, by
/// `read_test_abi`, before the program's `.env` is: a program's own file cannot lower it.
static TEST_ABI: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();

pub fn read_test_abi() {
    let _ = TEST_ABI.set(std::env::var("QUILLO_SANDBOX_ABI_FOR_TESTS").ok().and_then(|v| v.parse().ok()));
}

/// The sandbox is asked for by a layer of the policy that is not the program's own (the host's
/// file, a provider's): the test's word is not taken then, as whoever starts the program is the
/// one held, and the environment is theirs.
static HOSTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn asked_by_host() {
    HOSTS.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn test_abi() -> Option<i32> {
    if HOSTS.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    TEST_ABI.get().copied().flatten()
}

/// Quillo's folders in the user's cache, as the start names them: read under the hold, for the
/// record of what this machine built (src/native.rs, `built_record`). Never from what the
/// program's `.env` set: a line of it would open any folder to be read.
pub fn cache_dirs() -> Vec<PathBuf> {
    let real = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty() && !crate::dotenv::set_by_file(k)).map(PathBuf::from);
    [real("QUILLO_BUILT_RECORD_DIR"), real("QUILLO_NATIVE_CACHE"), real("XDG_CACHE_HOME").map(|c| c.join("quillo")), real("HOME").map(|h| h.join(".cache").join("quillo"))].into_iter().flatten().collect()
}

/// Holds this process to `r`: the main thread first, then the calling thread, which must be the
/// only other one. What holds is kept (`abi_in_force`) and given.
pub fn hold(r: &Rules) -> Result<Held, String> {
    let cap = test_abi();
    let waits = MAIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some();
    // A thread started before this is held by nothing, whatever is put on the two here; a signal
    // handled on it, or a job given to it, would run outside. So it is counted, not assumed.
    if let Some(n) = threads().filter(|n| *n > 1 + waits as usize) {
        return Err(format!("{} threads run already, and the rules hold only those started after them", n));
    }
    let on_main = {
        let r = r.clone();
        main_does(move || hold_thread(&r, cap))
    };
    if let Some(Err(e)) = on_main {
        return Err(e);
    }
    let held = hold_thread(r, cap)?;
    let _ = IN_FORCE.set(held.clone());
    Ok(held)
}

/// What this system could hold, with no rule put: for `quillo policy`.
pub fn here() -> Held {
    let cap = test_abi();
    probe(cap)
}

/// How many threads this process has, where the system tells (Linux's `/proc/self/task`).
fn threads() -> Option<usize> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::fs::read_dir("/proc/self/task").ok().map(Iterator::count)
}

#[cfg(not(target_os = "linux"))]
fn probe(_cap: Option<i32>) -> Held {
    Held { no_landlock: Some("this system has no Landlock: Linux only".to_string()), ..Default::default() }
}

#[cfg(not(target_os = "linux"))]
fn hold_thread(_r: &Rules, cap: Option<i32>) -> Result<Held, String> {
    Ok(probe(cap))
}

#[cfg(target_os = "linux")]
fn probe(cap: Option<i32>) -> Held {
    let (kernel, no_landlock) = linux::kernel_abi();
    let abi = kernel.min(TESTED_ABI).min(cap.unwrap_or(i32::MAX)).max(0);
    Held { kernel, abi, no_landlock, refused: linux::filter(true).1, no_new_privs: true }
}

#[cfg(target_os = "linux")]
fn hold_thread(r: &Rules, cap: Option<i32>) -> Result<Held, String> {
    let mut held = probe(cap);
    linux::no_new_privs()?;
    if held.abi >= 1 {
        linux::landlock(r, held.abi)?;
    }
    held.refused = linux::seccomp(r.run)?;
    Ok(held)
}

/// The calls refused, by name, in the order of the list: for `quillo policy`.
pub fn refused_calls() -> Vec<&'static str> {
    REFUSED.iter().map(|(name, _)| *name).collect()
}

/// The calls no Quillo program makes, and an escape or an attack on the kernel would: each
/// answered `EPERM` (the playground's groups, less what Quillo uses). Another process's memory
/// and registers; the mount table and the root; the kernel's own programs, events, keys and
/// modules; a kernel to boot; namespaces; faults handled by the process; `io_uring`, which runs
/// calls no filter sees; swap, reboot, accounting; a file opened by its handle, around every
/// path rule. With its number where this build's target has the call.
const REFUSED: &[(&str, Option<i64>)] = &[
    ("ptrace", nr::PTRACE),
    ("process_vm_readv", nr::PROCESS_VM_READV),
    ("process_vm_writev", nr::PROCESS_VM_WRITEV),
    ("mount", nr::MOUNT),
    ("umount2", nr::UMOUNT2),
    ("pivot_root", nr::PIVOT_ROOT),
    ("fsopen", nr::FSOPEN),
    ("fsconfig", nr::FSCONFIG),
    ("fsmount", nr::FSMOUNT),
    ("fspick", nr::FSPICK),
    ("move_mount", nr::MOVE_MOUNT),
    ("open_tree", nr::OPEN_TREE),
    ("mount_setattr", nr::MOUNT_SETATTR),
    ("chroot", nr::CHROOT),
    ("bpf", nr::BPF),
    ("perf_event_open", nr::PERF_EVENT_OPEN),
    ("add_key", nr::ADD_KEY),
    ("request_key", nr::REQUEST_KEY),
    ("keyctl", nr::KEYCTL),
    ("init_module", nr::INIT_MODULE),
    ("finit_module", nr::FINIT_MODULE),
    ("delete_module", nr::DELETE_MODULE),
    ("kexec_load", nr::KEXEC_LOAD),
    ("kexec_file_load", nr::KEXEC_FILE_LOAD),
    ("unshare", nr::UNSHARE),
    ("setns", nr::SETNS),
    ("userfaultfd", nr::USERFAULTFD),
    ("io_uring_setup", nr::IO_URING_SETUP),
    ("io_uring_enter", nr::IO_URING_ENTER),
    ("io_uring_register", nr::IO_URING_REGISTER),
    ("swapon", nr::SWAPON),
    ("swapoff", nr::SWAPOFF),
    ("reboot", nr::REBOOT),
    ("acct", nr::ACCT),
    ("open_by_handle_at", nr::OPEN_BY_HANDLE_AT),
];

#[cfg(target_os = "linux")]
mod nr {
    pub const PTRACE: Option<i64> = Some(libc::SYS_ptrace as i64);
    pub const PROCESS_VM_READV: Option<i64> = Some(libc::SYS_process_vm_readv as i64);
    pub const PROCESS_VM_WRITEV: Option<i64> = Some(libc::SYS_process_vm_writev as i64);
    pub const MOUNT: Option<i64> = Some(libc::SYS_mount as i64);
    pub const UMOUNT2: Option<i64> = Some(libc::SYS_umount2 as i64);
    pub const PIVOT_ROOT: Option<i64> = Some(libc::SYS_pivot_root as i64);
    pub const FSOPEN: Option<i64> = Some(libc::SYS_fsopen as i64);
    pub const FSCONFIG: Option<i64> = Some(libc::SYS_fsconfig as i64);
    pub const FSMOUNT: Option<i64> = Some(libc::SYS_fsmount as i64);
    pub const FSPICK: Option<i64> = Some(libc::SYS_fspick as i64);
    pub const MOVE_MOUNT: Option<i64> = Some(libc::SYS_move_mount as i64);
    pub const OPEN_TREE: Option<i64> = Some(libc::SYS_open_tree as i64);
    pub const MOUNT_SETATTR: Option<i64> = Some(libc::SYS_mount_setattr as i64);
    pub const CHROOT: Option<i64> = Some(libc::SYS_chroot as i64);
    pub const BPF: Option<i64> = Some(libc::SYS_bpf as i64);
    pub const PERF_EVENT_OPEN: Option<i64> = Some(libc::SYS_perf_event_open as i64);
    pub const ADD_KEY: Option<i64> = Some(libc::SYS_add_key as i64);
    pub const REQUEST_KEY: Option<i64> = Some(libc::SYS_request_key as i64);
    pub const KEYCTL: Option<i64> = Some(libc::SYS_keyctl as i64);
    pub const INIT_MODULE: Option<i64> = Some(libc::SYS_init_module as i64);
    pub const FINIT_MODULE: Option<i64> = Some(libc::SYS_finit_module as i64);
    pub const DELETE_MODULE: Option<i64> = Some(libc::SYS_delete_module as i64);
    pub const KEXEC_LOAD: Option<i64> = Some(libc::SYS_kexec_load as i64);
    pub const KEXEC_FILE_LOAD: Option<i64> = Some(libc::SYS_kexec_file_load as i64);
    pub const UNSHARE: Option<i64> = Some(libc::SYS_unshare as i64);
    pub const SETNS: Option<i64> = Some(libc::SYS_setns as i64);
    pub const USERFAULTFD: Option<i64> = Some(libc::SYS_userfaultfd as i64);
    pub const IO_URING_SETUP: Option<i64> = Some(libc::SYS_io_uring_setup as i64);
    pub const IO_URING_ENTER: Option<i64> = Some(libc::SYS_io_uring_enter as i64);
    pub const IO_URING_REGISTER: Option<i64> = Some(libc::SYS_io_uring_register as i64);
    pub const SWAPON: Option<i64> = Some(libc::SYS_swapon as i64);
    pub const SWAPOFF: Option<i64> = Some(libc::SYS_swapoff as i64);
    pub const REBOOT: Option<i64> = Some(libc::SYS_reboot as i64);
    pub const ACCT: Option<i64> = Some(libc::SYS_acct as i64);
    pub const OPEN_BY_HANDLE_AT: Option<i64> = Some(libc::SYS_open_by_handle_at as i64);
}

/// Elsewhere the list is its names: nothing is asked of a system that has no seccomp.
#[cfg(not(target_os = "linux"))]
mod nr {
    macro_rules! none {
        ($($name:ident),*) => { $(pub const $name: Option<i64> = None;)* };
    }
    none!(
        PTRACE, PROCESS_VM_READV, PROCESS_VM_WRITEV, MOUNT, UMOUNT2, PIVOT_ROOT, FSOPEN, FSCONFIG, FSMOUNT, FSPICK, MOVE_MOUNT, OPEN_TREE, MOUNT_SETATTR, CHROOT, BPF, PERF_EVENT_OPEN, ADD_KEY, REQUEST_KEY, KEYCTL, INIT_MODULE, FINIT_MODULE, DELETE_MODULE, KEXEC_LOAD,
        KEXEC_FILE_LOAD, UNSHARE, SETNS, USERFAULTFD, IO_URING_SETUP, IO_URING_ENTER, IO_URING_REGISTER, SWAPON, SWAPOFF, REBOOT, ACCT, OPEN_BY_HANDLE_AT
    );
}

/// One instruction of a seccomp filter (classic BPF), as the kernel reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct Ins {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

const LOAD: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
const JEQ: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
const JGE: u16 = 0x35; // BPF_JMP | BPF_JGE | BPF_K
const JSET: u16 = 0x45; // BPF_JMP | BPF_JSET | BPF_K
const RET: u16 = 0x06; // BPF_RET | BPF_K
const ALLOW: u32 = 0x7fff_0000; // SECCOMP_RET_ALLOW
const ERRNO: u32 = 0x0005_0000; // SECCOMP_RET_ERRNO
const EPERM: u32 = 1;
const ENOSYS: u32 = 38;
/// The flags of `clone` that make a namespace: `CLONE_NEWNS`, `NEWCGROUP`, `NEWUTS`, `NEWIPC`,
/// `NEWUSER`, `NEWPID`, `NEWNET`, and `CLONE_NEWTIME`.
const NAMESPACES: u32 = 0x0002_0000 | 0x0200_0000 | 0x0400_0000 | 0x0800_0000 | 0x1000_0000 | 0x2000_0000 | 0x4000_0000 | 0x80;

/// What a filter is made for: the build's own architecture, and the calls judged by more than
/// their number.
#[derive(Debug, Clone, Copy)]
pub struct Target {
    /// `AUDIT_ARCH_*` of the binary: a call made the way of another architecture (32-bit calls
    /// on x86-64) has other numbers, and would pass a list of these.
    pub arch: u32,
    /// x86-64 only: its x32 calls, numbered from here, are another table too.
    pub x32_from: Option<u32>,
    pub execve: i64,
    pub execveat: i64,
    pub clone: i64,
    pub clone3: i64,
}

/// The filter: its instructions, and how many calls it refuses by their number alone (the list,
/// and the two of `execve`). A call of another architecture
/// is refused whole; each of `refused` by its number; `execve` and `execveat` where nothing may
/// be `run`; `clone3`, whose flags are behind a pointer no filter reads, as a kernel without it
/// answers (`ENOSYS`: the C library then uses `clone`, as it does in every container), and
/// `clone` where it makes a namespace.
pub fn filter_for(t: &Target, refused: &[i64], run: bool) -> (Vec<Ins>, usize) {
    let ins = |code, jt, jf, k| Ins { code, jt, jf, k };
    let deny = ins(RET, 0, 0, ERRNO | EPERM);
    // seccomp_data: nr at 0, arch at 4, args[0] at 16 (its low half first on these targets).
    let mut f = vec![ins(LOAD, 0, 0, 4), ins(JEQ, 1, 0, t.arch), deny, ins(LOAD, 0, 0, 0)];
    if let Some(from) = t.x32_from {
        f.extend([ins(JGE, 0, 1, from), deny]);
    }
    let mut count = 0;
    let mut one = |f: &mut Vec<Ins>, n: i64| {
        f.extend([ins(JEQ, 0, 1, n as u32), deny]);
        count += 1;
    };
    for n in refused {
        one(&mut f, *n);
    }
    if !run {
        one(&mut f, t.execve);
        one(&mut f, t.execveat);
    }
    f.extend([ins(JEQ, 0, 1, t.clone3 as u32), ins(RET, 0, 0, ERRNO | ENOSYS)]);
    // Last, as it reads an argument over the number.
    f.extend([ins(JEQ, 0, 3, t.clone as u32), ins(LOAD, 0, 0, 16), ins(JSET, 0, 1, NAMESPACES), deny, ins(RET, 0, 0, ALLOW)]);
    (f, count)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Ins, Rules, Target, REFUSED};
    use landlock::{Access, AccessFs, AccessNet, NetPort, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope, ABI};

    /// The kernel's Landlock ABI, or 0 and why there is none.
    pub fn kernel_abi() -> (i32, Option<String>) {
        // landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)
        // SAFETY: no memory is given to the call.
        let v = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<libc::c_void>(), 0usize, 1u32) };
        if v >= 1 {
            return (v as i32, None);
        }
        let why = match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EOPNOTSUPP) => "Landlock is in this kernel and not turned on: `landlock` is not in its `lsm=`",
            // Not the kernel's answer: a filter put on the process before it started.
            Some(libc::EPERM) | Some(libc::EACCES) => "the Landlock calls are refused to this process: a seccomp filter of its container's or its unit's (systemd: `SystemCallFilter=@sandbox` allows them)",
            _ => "this kernel has no Landlock: Linux 5.13 has",
        };
        (0, Some(why.to_string()))
    }

    pub fn no_new_privs() -> Result<(), String> {
        // SAFETY: a call that takes numbers only.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return Err(format!("no new privileges could not be set ({})", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    /// The rules, on the calling thread, at `abi` (1 or more, and no more than the kernel's).
    pub fn landlock(r: &Rules, abi: i32) -> Result<(), String> {
        let at = ABI::from(abi);
        let err = |what: &str, e: &dyn std::fmt::Display| format!("Landlock: {} ({})", what, e);
        let mut set = Ruleset::default().handle_access(AccessFs::from_all(at)).map_err(|e| err("the file rights were not taken", &e))?;
        if abi >= 4 {
            // Where the policy allows `net`, connections out are not held: a right that is handled
            // is refused for every port with no rule, so that one is left unhandled.
            let mut net = AccessNet::BindTcp | AccessNet::ConnectTcp;
            if r.connect.is_none() {
                net &= !AccessNet::ConnectTcp;
            }
            set = set.handle_access(net).map_err(|e| err("the TCP rights were not taken", &e))?;
        }
        if abi >= 6 {
            set = set.scope(Scope::from_all(at)).map_err(|e| err("the scopes were not taken", &e))?;
        }
        let mut made = set.create().map_err(|e| err("no ruleset was made", &e))?;
        let read = AccessFs::from_read(at) & !AccessFs::Execute;
        let all = AccessFs::from_all(at) & !AccessFs::Execute;
        for (paths, access) in [(&r.read, read), (&r.write, all), (&r.exec, read | AccessFs::Execute)] {
            for p in paths {
                // What went away since the rules were worked out is no rule.
                let Ok(fd) = PathFd::new(p) else { continue };
                let folder = std::fs::metadata(p).is_ok_and(|m| m.is_dir());
                let access = if folder { access } else { access & AccessFs::from_file(at) };
                made = made.add_rule(PathBeneath::new(fd, access)).map_err(|e| err(&format!("{} was not taken", p.display()), &e))?;
            }
        }
        if abi >= 4 {
            for p in &r.bind {
                made = made.add_rule(NetPort::new(*p, AccessNet::BindTcp)).map_err(|e| err(&format!("port {} was not taken", p), &e))?;
            }
            for p in r.connect.iter().flatten() {
                made = made.add_rule(NetPort::new(*p, AccessNet::ConnectTcp)).map_err(|e| err(&format!("port {} was not taken", p), &e))?;
            }
        }
        let status = made.restrict_self().map_err(|e| err("the rules were not put in force", &e))?;
        all_in_force(status.ruleset, abi)
    }

    /// The kernel's own word on the rules it took: anything less than all of them, at an ABI it
    /// said it has, is no hold to go on with.
    pub fn all_in_force(took: RulesetStatus, abi: i32) -> Result<(), String> {
        if took != RulesetStatus::FullyEnforced {
            return Err(format!("Landlock: the rules are not all in force at ABI {} ({:?})", abi, took));
        }
        Ok(())
    }

    #[cfg(target_arch = "x86_64")]
    const ARCH: (u32, Option<u32>) = (0xc000_003e, Some(0x4000_0000));
    #[cfg(target_arch = "aarch64")]
    const ARCH: (u32, Option<u32>) = (0xc000_00b7, None);

    /// The filter of this build, and how many calls it refuses.
    pub fn filter(run: bool) -> (Vec<Ins>, usize) {
        let target = Target { arch: ARCH.0, x32_from: ARCH.1, execve: libc::SYS_execve as i64, execveat: libc::SYS_execveat as i64, clone: libc::SYS_clone as i64, clone3: libc::SYS_clone3 as i64 };
        let refused: Vec<i64> = REFUSED.iter().filter_map(|(_, n)| *n).collect();
        super::filter_for(&target, &refused, run)
    }

    /// The filter, on the calling thread: how many calls it refuses.
    pub fn seccomp(run: bool) -> Result<usize, String> {
        let (program, count) = filter(run);
        let prog = libc::sock_fprog { len: program.len() as u16, filter: program.as_ptr() as *mut libc::sock_filter };
        // SAFETY: `prog` and what it points to outlive the call, which copies them; `Ins` is laid
        // out as `sock_filter` is.
        if unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog as *const libc::sock_fprog) } != 0 {
            return Err(format!("the seccomp filter was not taken ({})", std::io::Error::last_os_error()));
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(dir: &Path, effects: &[&str]) -> Start {
        Start { exe: PathBuf::from("/usr/local/bin/quillo"), dir: dir.to_path_buf(), effects: effects.iter().fold(0, |m, e| m | effect_bit(e)), ..Default::default() }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("quillo-sandbox-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    #[test]
    fn a_database_is_its_port_or_its_folder() {
        let dir = Path::new("/srv/app");
        assert_eq!(db_of("postgres://u:p@db.internal/app", dir), Db::Port(5432));
        assert_eq!(db_of("postgresql://db.internal:6432/app", dir), Db::Port(6432));
        assert_eq!(db_of("mysql://root@127.0.0.1/app", dir), Db::Port(3306));
        assert_eq!(db_of("mariadb://h:3307/app", dir), Db::Port(3307));
        assert_eq!(db_of("postgres://%2Fvar%2Frun%2Fpostgresql/app", dir), Db::Other);
        assert_eq!(db_of("redis://h/0", dir), Db::Other);
        assert_eq!(db_of("postgres://[bad", dir), Db::Other);
        assert_eq!(db_of("data/app.db", dir), Db::File(PathBuf::from("/srv/app/data")));
        assert_eq!(db_of("app.db", dir), Db::File(PathBuf::from("/srv/app")));
        assert_eq!(db_of("/var/lib/app/app.db", dir), Db::File(PathBuf::from("/var/lib/app")));
        assert_eq!(db_of("file:/var/lib/app/app.db?mode=ro", dir), Db::File(PathBuf::from("/var/lib/app")));
        assert_eq!(db_of(":memory:", dir), Db::Memory);
        assert_eq!(db_of("  ", dir), Db::Memory);
        // A file with no folder to name: the root itself, a name under no folder.
        assert_eq!(db_of("/", dir), Db::Other);
        assert_eq!(db_of("app.db", Path::new("")), Db::Other);
    }

    #[test]
    fn the_program_is_read_and_only_what_is_named_is_written() {
        let d = temp("named");
        std::fs::create_dir_all(d.join("data")).unwrap();
        std::fs::create_dir_all(d.join("uploads")).unwrap();
        std::fs::create_dir_all(d.join(".quillo")).unwrap();
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        let mut s = start(&d, &["db", "fs"]);
        s.reach.write = vec![(d.join("data/app.db"), false), (d.join("uploads"), true)];
        // Not there: a file in the program's folder, one in a folder that is written, and one
        // under no rule.
        let outside = d.parent().unwrap().join(format!("quillo-sandbox-{}-nowhere", std::process::id())).join("x.txt");
        s.reach.read = vec![(d.join("notes.txt"), false), (d.join("gone.txt"), false), (d.join("uploads/later.png"), false), (outside.clone(), false)];
        s.reach.unreal = vec!["link/".to_string()];
        s.port = Some(8080);
        let r = rules(&s);
        assert!(r.read.contains(&d) && r.read.contains(&d.join("notes.txt")));
        assert!(r.write.contains(&d.join("data")) && r.write.contains(&d.join("uploads")) && r.write.contains(&d.join(".quillo")));
        // The program's own folder is not written, and nothing is run.
        assert!(!r.write.contains(&d) && r.exec.is_empty() && !r.run);
        assert_eq!(r.bind, vec![8080]);
        // No `http`, no `net`, a database that is a file: no connection out but to its own port
        // (its jobs and ticks), and no resolver.
        assert_eq!(r.connect, Some(vec![8080]));
        assert!(!r.read.iter().any(|p| p.starts_with("/etc/ssl") || p.starts_with("/etc/resolv.conf")));
        // What is not there and under no rule is said, once, in order: `gone.txt` is read in the
        // program's folder when it is made, `uploads/later.png` in a folder that is written.
        assert_eq!(r.notes, vec![format!("not there at the start, so not reached later: {}, link/", outside.display())]);
        // The same path asked for twice, to read and to write: once.
        s.reach.write.push((outside.clone(), false));
        assert_eq!(rules(&s).notes, vec![format!("not there at the start, so not reached later: {}, link/", outside.display())]);
    }

    #[test]
    fn what_is_written_in_the_programs_folder_is_said() {
        let d = temp("own");
        let mut s = start(&d, &["db"]);
        s.dbs = vec!["app.db".to_string()];
        let r = rules(&s);
        assert!(r.write.contains(&d));
        assert_eq!(r.notes.len(), 1);
        assert!(r.notes[0].starts_with("the program's own folder is written to"), "{:?}", r.notes);
        // A system database that is there already is one too; one not there is no rule.
        let d = temp("own-system");
        assert!(rules(&start(&d, &["db"])).notes.is_empty());
        std::fs::write(d.join("quillo-system.db"), "").unwrap();
        let r = rules(&start(&d, &["db"]));
        assert!(r.write.contains(&d) && r.notes.len() == 1);
        // A socket in it, and an allowed path above it.
        let d = temp("own-socket");
        let mut s = start(&d, &[]);
        s.socket = Some(d.join("app.sock"));
        assert!(rules(&s).write.contains(&d));
        let mut s = start(&d, &["fs"]);
        s.allow_paths = vec![d.parent().unwrap().to_path_buf()];
        let r = rules(&s);
        assert!(r.write.contains(&d.parent().unwrap().to_path_buf()) && r.notes.len() == 1);
        // A database's folder that is not there is said, not made.
        let mut s = start(&d, &["db"]);
        s.dbs = vec!["nowhere/app.db".to_string()];
        let r = rules(&s);
        assert!(!d.join("nowhere").exists());
        assert_eq!(r.notes, vec![format!("not there at the start, so not reached later: {}", d.join("nowhere").display())]);
    }

    #[test]
    fn the_ports_out_follow_the_effects_and_the_databases() {
        let d = temp("ports");
        let mut s = start(&d, &["http", "db"]);
        s.dbs = vec!["postgres://db.internal/app".to_string(), "mysql://m:3307/x".to_string(), "data.db".to_string()];
        assert_eq!(rules(&s).connect, Some(vec![53, 80, 443, 3307, 5432]));
        // No `db`: its ports are not opened by the settings alone.
        s.effects = effect_bit("http");
        assert_eq!(rules(&s).connect, Some(vec![53, 80, 443]));
        // No `http`: the databases' alone, and the resolver's.
        s.effects = effect_bit("db");
        assert_eq!(rules(&s).connect, Some(vec![53, 3307, 5432]));
        // A database on a socket: names may be looked up, no port is known.
        s.dbs = vec!["postgres://%2Frun%2Fpg/app".to_string()];
        assert_eq!(rules(&s).connect, Some(vec![53]));
        // `net`: any port.
        s.effects = effect_bit("net");
        assert_eq!(rules(&s).connect, None);
        // Nothing: none.
        s.effects = 0;
        assert_eq!(rules(&s).connect, Some(vec![]));
        // A Unix socket: no port bound.
        assert!(rules(&s).bind.is_empty());
        // A port the system gives is bound; no port is known to connect to.
        s.port = Some(0);
        assert_eq!((rules(&s).bind, rules(&s).connect), (vec![0], Some(vec![])));
        // Its own port, with the web's: once, in order.
        s.port = Some(443);
        s.effects = effect_bit("http");
        assert_eq!((rules(&s).bind, rules(&s).connect), (vec![443], Some(vec![53, 80, 443])));
        // Ports the options name are connected to, with no resolver for them alone.
        s.effects = 0;
        s.port = None;
        s.ports = vec![9000];
        let r = rules(&s);
        assert_eq!(r.connect, Some(vec![9000]));
        assert!(!r.read.iter().any(|p| p.starts_with("/etc/resolv.conf")));
    }

    /// (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports.)
    #[test]
    fn the_ports_quillo_confirmed_names_are_connected_to_where_http_or_db_is_allowed() {
        let d = temp("confirmed-ports");
        let mut s = start(&d, &["http"]);
        s.reach.ports = vec![443, 5432, 8443];
        assert_eq!(rules(&s).connect, Some(vec![53, 80, 443, 5432, 8443]));
        // `db` alone: a database's address written in the program is one of them.
        s.effects = effect_bit("db");
        assert_eq!(rules(&s).connect, Some(vec![53, 443, 5432, 8443]));
        // With the settings' own, and the start's port: each once, in order.
        s.dbs = vec!["postgres://db.internal:5432/app".to_string(), "mysql://m/x".to_string()];
        s.port = Some(8443);
        assert_eq!(rules(&s).connect, Some(vec![53, 443, 3306, 5432, 8443]));
        // Neither effect: a list confirmed under a wider policy opens nothing.
        s.dbs.clear();
        s.port = None;
        s.effects = effect_bit("fs") | effect_bit("env") | effect_bit("time") | effect_bit("random") | effect_bit("run");
        assert_eq!(rules(&s).connect, Some(vec![]));
        // `net`: any port, whatever is named.
        s.effects = effect_bit("net") | effect_bit("http");
        assert_eq!(rules(&s).connect, None);
        // None named, one named, the two ends of the range.
        s.effects = effect_bit("http");
        s.reach.ports.clear();
        assert_eq!(rules(&s).connect, Some(vec![53, 80, 443]));
        s.reach.ports = vec![1];
        assert_eq!(rules(&s).connect, Some(vec![1, 53, 80, 443]));
        s.reach.ports = vec![1, 65535];
        assert_eq!(rules(&s).connect, Some(vec![1, 53, 80, 443, 65535]));
    }

    /// (FEEDBACK119.md, Q-1911, the user's decision of 2026-12-14; branch feedback119-ports.)
    #[test]
    fn with_no_policy_run_and_net_are_what_the_programs_rust_files_say() {
        let d = temp("said");
        let all = ["db", "http", "fs", "env", "time", "random", "net", "run"];
        let (run, net) = (effect_bit("run"), effect_bit("net"));
        let held = Held { kernel: 8, abi: 8, no_landlock: None, refused: 35, no_new_privs: true };
        // A policy names the effects: as it allows, and nothing is said of Rust files.
        let r = rules(&start(&d, &all));
        assert!(r.run && r.connect.is_none() && !r.said);
        assert!(held.line(&r).contains("connect any port (the policy allows `net`)), seccomp (35 calls refused, programs run as the policy allows `run`)"), "{}", held.line(&r));
        // No policy, so every effect, and no Rust file (or none that says either): neither.
        let mut s = start(&d, &all);
        s.said = Some(0);
        let r = rules(&s);
        assert!(!r.run && r.exec.is_empty() && r.said);
        assert_eq!(r.connect, Some(vec![53, 80, 443]));
        assert!(held.line(&r).contains("connect 53, 80, 443), seccomp (35 calls refused, no program run)"), "{}", held.line(&r));
        assert_eq!(said_note(&r), "no policy says which effects are allowed, so `run` and `net` are what the program's Rust files say: no program is started; only the ports named are connected to (`[effects] allow = [...]` in quillo.policy says it for the start)");
        // The other words a file says open neither.
        s.said = Some(crate::ast::ALL_EFFECTS & !run & !net);
        let r = rules(&s);
        assert!(!r.run && r.connect.is_some());
        // `run` alone: programs, and the ports named.
        s.said = Some(run);
        let r = rules(&s);
        assert!(r.run && r.exec.contains(&PathBuf::from("/usr/local/bin/quillo")));
        assert_eq!(r.connect, Some(vec![53, 80, 443]));
        assert!(held.line(&r).contains("connect 53, 80, 443), seccomp (35 calls refused, programs run as a Rust file says `run`)"), "{}", held.line(&r));
        assert!(said_note(&r).contains("say: a program is started, as one says `run`; only the ports named are connected to ("), "{}", said_note(&r));
        // `net` alone: any port, and no program.
        s.said = Some(net);
        let r = rules(&s);
        assert!(!r.run && r.connect.is_none());
        assert!(held.line(&r).contains("connect any port (a Rust file says `net`)), seccomp (35 calls refused, no program run)"), "{}", held.line(&r));
        assert!(said_note(&r).contains("say: no program is started; any port is connected to, as one says `net` ("), "{}", said_note(&r));
        // Both, as a file with no `effects:` line says.
        s.said = Some(crate::ast::ALL_EFFECTS);
        let r = rules(&s);
        assert!(r.run && r.connect.is_none() && r.said);
        assert!(said_note(&r).contains("say: a program is started, as one says `run`; any port is connected to, as one says `net` ("), "{}", said_note(&r));
        // What a file says never opens what the effects in force do not allow.
        let mut s = start(&d, &["fs", "http"]);
        s.said = Some(run | net);
        let r = rules(&s);
        assert!(!r.run && r.exec.is_empty());
        assert_eq!(r.connect, Some(vec![53, 80, 443]));
    }

    #[test]
    fn a_databases_tls_files_and_the_starts_own_folders_are_in_the_rules() {
        let d = temp("files");
        let ca = d.join("ca.pem");
        std::fs::write(&ca, "x").unwrap();
        assert_eq!(db_files(&format!("postgres://u@h/db?sslmode=verify-ca&sslrootcert={}&sslcert=/c.pem&sslkey=/k.pem&connect_timeout=5", ca.display())), vec![ca.clone(), PathBuf::from("/c.pem"), PathBuf::from("/k.pem")]);
        assert_eq!(db_files("mysql://u@h/db?ssl_ca=/etc/my/ca.pem"), vec![PathBuf::from("/etc/my/ca.pem")]);
        // A name that is not a whole path, an address with none, and what is no address.
        assert!(db_files("postgres://u@h/db?sslrootcert=ca.pem").is_empty());
        assert!(db_files("postgres://u@h/db").is_empty() && db_files("data/app.db").is_empty() && db_files("").is_empty());
        let mut s = start(&d, &["db"]);
        s.dbs = vec![format!("postgres://u@h/db?sslrootcert={}&sslcert=/nowhere/c.pem", ca.display())];
        let tmp = temp("files-tmp");
        let cache = temp("files-cache");
        s.temp = Some(tmp.clone());
        s.cache = vec![cache.clone(), d.join("no-cache")];
        s.tls = vec![d.join("no-cert.pem")];
        let r = rules(&s);
        // What is there is read or written; what is not is no rule.
        assert!(r.read.contains(&ca) && r.read.contains(&cache) && r.write.contains(&tmp));
        assert!(!r.read.iter().chain(&r.write).any(|p| p.ends_with("c.pem") || p.ends_with("no-cache") || p.ends_with("no-cert.pem")));
        // The cache is read, never written: the record of what this machine built is in it.
        assert!(!r.write.contains(&cache));
        s.temp = Some(d.join("no-tmp"));
        assert!(!rules(&s).write.iter().any(|p| p.ends_with("no-tmp")));
    }

    #[cfg(unix)]
    #[test]
    fn the_starts_temporary_folder_is_its_own_and_those_of_ended_starts_go() {
        use std::os::unix::fs::MetadataExt;
        let base = temp("private");
        // A start that has ended (no process has this number), one that runs (this one), another
        // user's kind of name, and a file under such a name.
        let ended = base.join("quillo-sbx-2147483646-aaaa");
        let running = base.join(format!("quillo-sbx-{}-bbbb", std::process::id()));
        let other = base.join("quillo-sbx-notanumber-cccc");
        let unlike = base.join("quillo-pinned-2147483646");
        let file = base.join("quillo-sbx-2147483645-dddd");
        for d in [&ended, &running, &other, &unlike] {
            std::fs::create_dir_all(d.join("inside")).unwrap();
        }
        std::fs::write(&file, "x").unwrap();
        let mine = private_temp_in(&base, 4242).unwrap();
        assert!(mine.file_name().unwrap().to_string_lossy().starts_with("quillo-sbx-4242-"));
        let m = std::fs::symlink_metadata(&mine).unwrap();
        assert!(m.is_dir() && m.mode() & 0o777 == 0o700);
        assert!(!ended.exists(), "the folder of a start that ended is still there");
        assert!(running.exists() && other.exists() && unlike.exists() && file.exists());
        // Another one for the same process is another folder; a base that is not there is said.
        assert_ne!(private_temp_in(&base, 4242).unwrap(), mine);
        let e = private_temp_in(&base.join("nowhere"), 1).unwrap_err();
        assert!(e.starts_with("cannot make the start's temporary folder "), "{}", e);
        // No held start has made one in this process.
        assert!(super::temp().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_not_this_users_alone_is_removed_and_said() {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        let base = temp("alone");
        let me = std::fs::symlink_metadata(&base).unwrap().uid();
        let make = |name: &str, mode: u32| {
            let d = base.join(name);
            std::fs::DirBuilder::new().mode(0o700).create(&d).unwrap();
            // Set outright: the mode a folder is made with is less what the process masks.
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(mode)).unwrap();
            d
        };
        // This user's, entered by no one else: kept.
        let own = make("own", 0o700);
        assert_eq!(alone_or_removed(&own, me), Ok(()));
        assert!(own.is_dir());
        // The limit and one past it: a group that may only look it up, others that may.
        for (name, mode) in [("group", 0o710), ("others", 0o701), ("all", 0o777)] {
            let d = make(name, mode);
            assert_eq!(alone_or_removed(&d, me), Err(format!("the start's temporary folder {} is not this user's alone", d.display())), "{:o}", mode);
            assert!(!d.exists(), "{} is still there", name);
        }
        // Another user's.
        let d = make("theirs", 0o700);
        assert!(alone_or_removed(&d, me.wrapping_add(1)).is_err());
        assert!(!d.exists());
        // A file, or a link, where the folder should be: said, and what is there is no folder to remove.
        let file = base.join("file");
        std::fs::write(&file, "x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(alone_or_removed(&file, me).is_err());
        assert!(file.exists());
        let link = base.join("link");
        std::os::unix::fs::symlink(&own, &link).unwrap();
        assert!(alone_or_removed(&link, me).is_err());
        assert!(own.is_dir());
        // Nothing there.
        assert!(alone_or_removed(&base.join("nowhere"), me).is_err());
    }

    #[test]
    fn a_path_to_write_whose_folder_is_not_there_is_said() {
        let d = temp("absent-write");
        std::fs::create_dir_all(d.join("out")).unwrap();
        let mut s = start(&d, &["fs"]);
        // A file in a folder that is there (its folder is the rule), one in a folder that is not,
        // a folder that is not.
        s.reach.write = vec![(d.join("out/a.txt"), false), (d.join("gone/b.txt"), false), (d.join("later"), true)];
        let r = rules(&s);
        assert!(r.write.contains(&d.join("out")), "{:?}", r.write);
        assert!(!r.write.iter().any(|p| p.starts_with(d.join("gone")) || p.starts_with(d.join("later"))), "{:?}", r.write);
        assert!(!d.join("gone").exists() && !d.join("later").exists());
        assert_eq!(r.notes, vec![format!("not there at the start, so not reached later: {}, {}", d.join("gone/b.txt").display(), d.join("later").display())]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rules_the_kernel_took_in_part_are_no_hold() {
        use landlock::RulesetStatus;
        assert_eq!(linux::all_in_force(RulesetStatus::FullyEnforced, 8), Ok(()));
        assert_eq!(linux::all_in_force(RulesetStatus::PartiallyEnforced, 6), Err("Landlock: the rules are not all in force at ABI 6 (PartiallyEnforced)".to_string()));
        assert_eq!(linux::all_in_force(RulesetStatus::NotEnforced, 1), Err("Landlock: the rules are not all in force at ABI 1 (NotEnforced)".to_string()));
    }

    /// A process with threads the hold did not start is not held: said, and nothing is put in
    /// force (this test's process goes on unheld, as its other tests need it).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_with_other_threads_is_not_held() {
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
        // Three more than this one and the one that runs the tests: past the two the hold allows,
        // whether or not another test has a main thread waiting.
        let others: Vec<_> = (0..3)
            .map(|_| {
                let wait = wait.clone();
                std::thread::spawn(move || {
                    let _ = wait.lock().unwrap().recv();
                })
            })
            .collect();
        // What the kernel says of this process's hold, before and after.
        let status = || std::fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l| l.starts_with("NoNewPrivs:") || l.starts_with("Seccomp")).collect::<Vec<_>>().join("; ");
        let before = status();
        assert!(before.contains("NoNewPrivs:"), "{}", before);
        let e = hold(&Rules::default()).unwrap_err();
        assert!(e.ends_with(" threads run already, and the rules hold only those started after them"), "{}", e);
        assert!(e.split(' ').next().unwrap().parse::<usize>().unwrap() >= 4, "{}", e);
        assert_eq!((abi_in_force(), held_in_force()), (0, 0));
        // Nothing was put on this process.
        assert_eq!(status(), before);
        drop(stop);
        for t in others {
            t.join().unwrap();
        }
    }

    #[test]
    fn the_cache_folders_are_the_starts_own_words() {
        // As the environment has them (whatever it has), each ends as Quillo's own folder does or
        // is one the start named outright.
        for d in cache_dirs() {
            assert!(d.ends_with("quillo") || std::env::var_os("QUILLO_BUILT_RECORD_DIR").is_some() || std::env::var_os("QUILLO_NATIVE_CACHE").is_some(), "{}", d.display());
        }
        // A thread count is read only where the system tells one.
        assert_eq!(threads().is_some(), cfg!(target_os = "linux"));
    }

    #[test]
    fn programs_are_run_only_where_the_policy_allows_run() {
        let d = temp("run");
        let r = rules(&start(&d, &["run"]));
        assert!(r.run && r.exec.contains(&PathBuf::from("/usr/local/bin/quillo")));
        let r = rules(&start(&d, &["fs", "db", "http", "net", "env", "time", "random"]));
        assert!(!r.run && r.exec.is_empty());
    }

    #[test]
    fn what_holds_is_said_and_what_does_not() {
        let r = Rules { read: vec![PathBuf::from("/a"), PathBuf::from("/b")], write: vec![PathBuf::from("/c")], bind: vec![8080], connect: Some(vec![443, 5432]), ..Default::default() };
        let all = Held { kernel: 8, abi: 8, no_landlock: None, refused: 37, no_new_privs: true };
        assert_eq!(all.line(&r), "sandbox: Landlock 8 (files: 3 rules; TCP: bind 8080, connect 443, 5432), seccomp (37 calls refused, no program run), no new privileges");
        assert!(all.not_held().is_empty());
        // A newer kernel is held at the tested ABI, and that is said.
        let newer = Held { kernel: 10, ..all.clone() };
        assert!(newer.line(&r).starts_with("sandbox: Landlock 8 of the kernel's 10 (files: 3 rules; TCP"));
        assert!(newer.not_held().is_empty());
        // Older ones.
        let v5 = Held { kernel: 5, abi: 5, ..all.clone() };
        assert!(v5.line(&r).starts_with("sandbox: Landlock 5 (files: 3 rules; TCP: bind 8080, connect 443, 5432), seccomp"));
        assert_eq!(v5.not_held(), vec!["signals and abstract sockets kept inside (Landlock 6, Linux 6.12)"]);
        let v3 = Held { kernel: 3, abi: 3, ..all.clone() };
        assert!(v3.line(&r).starts_with("sandbox: Landlock 3 (files: 3 rules), seccomp"));
        assert_eq!(v3.not_held(), vec!["TCP ports (Landlock 4, Linux 6.7)", "signals and abstract sockets kept inside (Landlock 6, Linux 6.12)"]);
        let none = Held { kernel: 0, abi: 0, no_landlock: Some("this kernel has no Landlock: Linux 5.13 has".into()), refused: 37, no_new_privs: true };
        assert_eq!(none.line(&r), "sandbox: seccomp (37 calls refused, no program run), no new privileges");
        assert_eq!(none.not_held(), vec!["files and TCP ports (this kernel has no Landlock: Linux 5.13 has)"]);
        // Lowered for a test, with a kernel that has more.
        let asked = Held { kernel: 8, abi: 1, ..all.clone() };
        assert!(asked.line(&r).starts_with("sandbox: Landlock 1 of the kernel's 8 (files: 3 rules), "));
        // Nothing at all, as on another system.
        let nothing = Held::default();
        assert_eq!(nothing.line(&r), "sandbox: nothing is held");
        assert_eq!(nothing.not_held(), vec!["files and TCP ports (Landlock, Linux 5.13)", "the system calls an escape makes (seccomp)", "no new privileges"]);
        // One rule, no port, any port, programs run.
        let one = Rules { read: vec![PathBuf::from("/a")], connect: None, run: true, ..Default::default() };
        assert_eq!(all.line(&one), "sandbox: Landlock 8 (files: 1 rule; TCP: bind none, connect any port (the policy allows `net`)), seccomp (37 calls refused, programs run as the policy allows `run`), no new privileges");
        let closed = Rules { connect: Some(vec![]), ..Default::default() };
        assert!(all.line(&closed).contains("files: 0 rules; TCP: bind none, connect none"));
        assert_eq!(since(2), "a newer Linux");
        // With no rules named, for `quillo policy`.
        assert_eq!(all.says(), "the sandbox on this system: Landlock 8, seccomp, no new privileges");
        assert_eq!(newer.says(), "the sandbox on this system: Landlock 8 of the kernel's 10, seccomp, no new privileges");
        assert_eq!(v3.says(), "the sandbox on this system: Landlock 3, seccomp, no new privileges; not held: TCP ports (Landlock 4, Linux 6.7); signals and abstract sockets kept inside (Landlock 6, Linux 6.12)");
        assert_eq!(nothing.says(), "the sandbox on this system: nothing; not held: files and TCP ports (Landlock, Linux 5.13); the system calls an escape makes (seccomp); no new privileges");
        assert!(all.any() && none.any() && !nothing.any());
    }

    /// The filter, run as the kernel runs it, on a call: what it answers.
    fn answer(f: &[Ins], arch: u32, call: i64, arg0: u32) -> u32 {
        let (mut a, mut pc) = (0u32, 0usize);
        loop {
            let i = f[pc];
            pc += 1;
            match i.code {
                LOAD => {
                    a = match i.k {
                        0 => call as u32,
                        4 => arch,
                        16 => arg0,
                        other => panic!("load of {}", other),
                    }
                }
                JEQ => pc += if a == i.k { i.jt } else { i.jf } as usize,
                JGE => pc += if a >= i.k { i.jt } else { i.jf } as usize,
                JSET => pc += if a & i.k != 0 { i.jt } else { i.jf } as usize,
                RET => return i.k,
                other => panic!("instruction {:#x}", other),
            }
        }
    }

    #[test]
    fn the_filter_refuses_its_list_and_nothing_else() {
        let t = Target { arch: 0xc000_003e, x32_from: Some(0x4000_0000), execve: 59, execveat: 322, clone: 56, clone3: 435 };
        let refused = [101i64, 165, 321];
        let (f, count) = filter_for(&t, &refused, false);
        assert_eq!(count, 5);
        let deny = ERRNO | EPERM;
        for n in [101, 165, 321, 59, 322] {
            assert_eq!(answer(&f, t.arch, n, 0), deny, "call {}", n);
        }
        // The limit and one each side; the first call and a far one.
        for n in [0, 1, 58, 60, 100, 102, 164, 166, 320, 323, 434, 436, 9999] {
            assert_eq!(answer(&f, t.arch, n, 0), ALLOW, "call {}", n);
        }
        // Another architecture's call, whatever its number; an x32 call, from its first.
        assert_eq!(answer(&f, 0x4000_0003, 1, 0), deny);
        assert_eq!(answer(&f, 0xc000_00b7, 1, 0), deny);
        assert_eq!(answer(&f, t.arch, 0x4000_0000, 0), deny);
        assert_eq!(answer(&f, t.arch, 0x4000_0001, 0), deny);
        assert_eq!(answer(&f, t.arch, 0x3fff_ffff, 0), ALLOW);
        // clone3 as a kernel without it; clone for a thread passes, for a namespace does not.
        assert_eq!(answer(&f, t.arch, 435, 0), ERRNO | ENOSYS);
        assert_eq!(answer(&f, t.arch, 56, 0x003d_0f00), ALLOW);
        assert_eq!(answer(&f, t.arch, 56, 0), ALLOW);
        for flag in [0x0002_0000u32, 0x0200_0000, 0x0400_0000, 0x0800_0000, 0x1000_0000, 0x2000_0000, 0x4000_0000, 0x80, 0x1000_0000 | 0x003d_0f00] {
            assert_eq!(answer(&f, t.arch, 56, flag), deny, "clone with {:#x}", flag);
        }
        // Where programs may be run, `execve` passes, and the count says so.
        let (f, count) = filter_for(&t, &refused, true);
        assert_eq!(count, 3);
        assert_eq!(answer(&f, t.arch, 59, 0), ALLOW);
        assert_eq!(answer(&f, t.arch, 322, 0), ALLOW);
        assert_eq!(answer(&f, t.arch, 101, 0), deny);
        // No x32 table (arm64), and an empty list: the fixed part alone.
        let arm = Target { arch: 0xc000_00b7, x32_from: None, execve: 221, execveat: 281, clone: 220, clone3: 435 };
        let (f, count) = filter_for(&arm, &[], true);
        assert_eq!(count, 0);
        assert_eq!(answer(&f, arm.arch, 0x4000_0000, 0), ALLOW);
        assert_eq!(answer(&f, arm.arch, 220, 0x1000_0000), deny);
        assert_eq!(answer(&f, 0xc000_003e, 1, 0), deny);
        // Every jump lands inside the filter, and it ends by allowing.
        for (at, i) in f.iter().enumerate() {
            if matches!(i.code, JEQ | JGE | JSET) {
                assert!(at + 1 + (i.jt.max(i.jf) as usize) < f.len());
            }
        }
        assert_eq!(f.last(), Some(&Ins { code: RET, jt: 0, jf: 0, k: ALLOW }));
    }

    #[test]
    fn the_list_is_named_and_this_system_is_said() {
        let names = refused_calls();
        assert_eq!(names.len(), REFUSED.len());
        assert!(names.contains(&"ptrace") && names.contains(&"io_uring_setup") && names.contains(&"open_by_handle_at"));
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "a call named twice");
        let here = here();
        if cfg!(target_os = "linux") {
            assert!(REFUSED.iter().all(|(_, n)| n.is_some()));
            assert!(here.refused > 0 && here.no_new_privs);
        } else {
            assert!(REFUSED.iter().all(|(_, n)| n.is_none()));
            assert_eq!(here.line(&Rules::default()), "sandbox: nothing is held");
            assert_eq!(here.not_held(), vec!["files and TCP ports (this system has no Landlock: Linux only)", "the system calls an escape makes (seccomp)", "no new privileges"]);
        }
    }

    #[test]
    fn the_main_thread_does_what_it_is_asked_until_the_program_ends() {
        // Nobody waits: nothing is done, and that is told.
        main_done();
        assert_eq!(main_does(|| 1), None);
        let jobs = main_waits();
        let main = std::thread::spawn(move || {
            let mut done = 0;
            for job in jobs {
                job();
                done += 1;
            }
            done
        });
        let on = main.thread().id();
        assert_eq!(main_does(move || std::thread::current().id() == on), Some(true));
        assert_eq!(main_does(|| "second"), Some("second"));
        main_done();
        assert_eq!(main.join().unwrap(), 2);
        assert_eq!(main_does(|| 1), None);
        // No sandbox is in force in this process: an error of the system's is left as it is.
        assert_eq!(refusal(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)), "");
        assert_eq!((abi_in_force(), held_in_force()), (0, 0));
    }
}
