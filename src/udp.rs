//! UDP: packets in and out of the server.
//!
//! ```text
//! udp.listen(9000, (p) => { readings = readings + [json.parse(p.text)] })
//! udp.reply(p, "ok")                       // from the port it came to
//! udp.send("10.0.0.5", 514, "<14>started")
//! ```
//!
//! `udp.listen` binds its port when the program runs, so a port taken is an
//! error at once. A thread per socket receives packets into a queue; another
//! hands them to the program the way scheduled jobs are run: it asks the
//! server (`POST /_quillo/udp/<port>`, with this process's job secret) to
//! run the handler for a batch of them, one batch at a time. So the handler
//! runs like a request, on the version of the program running now, waiting
//! for the database without holding anyone up; packets reach it in the
//! order they came; and a handler that falls behind gets bigger batches,
//! not more requests. A queue that is full drops its oldest packet.
//!
//! A socket stays bound across reloads while the program still listens on
//! its port, and is closed once a reloaded program no longer does.

use crate::interp::{fail, Ctrl, Interp};
use crate::value::*;
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

type R = Result<Value, Ctrl>;

/// The largest payload one UDP packet carries (over IPv4).
const MAX_PACKET: usize = 65_507;
/// Most packets, and bytes, handed to the program at once.
const BATCH_PACKETS: usize = 4096;
const BATCH_BYTES: usize = 1 << 20;
const DEFAULT_QUEUE: usize = 10_000;
/// Most bytes a port's queue holds, whatever `queue` says of packets: 60 KB packets filled
/// 655 MB of one (FEEDBACK49.md, Q-604; branch main).
const QUEUE_BYTES: usize = 64 << 20;
/// How long a socket the running program no longer listens on is kept, in
/// case a program being loaded (which binds before it runs) wants it.
const GRACE: Duration = Duration::from_secs(3);

/// Packets dropped because a queue was full, for `--metrics`.
pub static DROPPED: AtomicU64 = AtomicU64::new(0);
/// Packets received, for `--metrics`.
pub static RECEIVED: AtomicU64 = AtomicU64::new(0);

pub fn install(m: &mut Map) {
    let fns: &[(&'static str, BuiltinFn)] = &[("udp.listen", listen), ("udp.send", send), ("udp.reply", reply)];
    for d @ &(name, _) in fns {
        m.insert(name.trim_start_matches("udp.").into(), Value::Builtin(d));
    }
}

#[derive(Clone)]
pub enum DirectReply {
    Text,
    Lit(Vec<u8>),
}

/// What `udp.listen` registered: the program's handler for a port.
pub struct Listener {
    pub port: u16,
    pub f: Value,
    pub skip_bytes: bool,
    pub direct: Option<DirectReply>,
}

fn direct_reply_kind(f: &Value) -> Option<DirectReply> {
    use crate::ast::{Expr, Lit, Pattern, Stmt};
    let Value::Func(c) = f else { return None };
    if c.def.params.len() != 1
        || c.def.params[0].default.is_some()
        || c.def.params[0].ty.is_some()
        || c.def.ret.is_some()
        || c.def.server
        || c.def.effects.is_some()
    {
        return None;
    }
    let Some(Value::Map(udp_mod)) = lookup(&c.env, "udp") else { return None };
    let Some(Value::Builtin(&("udp.reply", func))) = udp_mod.get("reply") else { return None };
    if !std::ptr::fn_addr_eq(func, reply as BuiltinFn) {
        return None;
    }
    let param = c.def.params[0].name;
    let mut expr = &c.def.body;
    if let Expr::Block(stmts) = expr {
        if stmts.len() != 1 {
            return None;
        }
        expr = match &stmts[0] {
            Stmt::Expr(e) => e,
            Stmt::Let(Pattern::Wild, e, _) => e,
            Stmt::Return(Some(e), _) => e,
            _ => return None,
        };
    }
    let Expr::Call(callee, args, _) = expr else { return None };
    let Expr::Field(obj, field, _) = &**callee else { return None };
    if field != "reply" || !matches!(&**obj, Expr::Ident(u, _) if u.as_str() == "udp") {
        return None;
    }
    if args.len() != 2 || !matches!(&args[0], Expr::Ident(id, _) if *id == param) {
        return None;
    }
    match &args[1] {
        Expr::Field(recv, field, _) if field == "text" && matches!(&**recv, Expr::Ident(id, _) if *id == param) => {
            Some(DirectReply::Text)
        }
        Expr::Lit(Lit::Str(s)) if !s.is_empty() && s.len() <= MAX_PACKET => Some(DirectReply::Lit(s.as_bytes().to_vec())),
        _ => None,
    }
}

fn handler_skips_bytes(f: &Value) -> bool {
    let Value::Func(c) = f else { return false };
    if c.def.params.len() != 1 || c.def.params[0].default.is_some() {
        return false;
    }
    let param = c.def.params[0].name;
    safe_expr_no_bytes(&c.def.body, param)
}

fn safe_expr_no_bytes(e: &crate::ast::Expr, param: crate::sym::Sym) -> bool {
    use crate::ast::{Expr, Stmt, TPart};
    match e {
        Expr::Lit(_) => true,
        Expr::Ident(id, _) => *id != param,
        Expr::Field(recv, field, _) => {
            if let Expr::Ident(id, _) = &**recv {
                if *id == param {
                    return matches!(field.as_str(), "text" | "from" | "port" | "at" | "mark");
                }
            }
            safe_expr_no_bytes(recv, param)
        }
        Expr::Call(callee, args, _) => {
            let is_udp_reply = matches!(
                &**callee,
                Expr::Field(o, f, _)
                    if f == "reply" && matches!(&**o, Expr::Ident(u, _) if u.as_str() == "udp")
            );
            if is_udp_reply && !args.is_empty() {
                let first_ok = matches!(&args[0], Expr::Ident(id, _) if *id == param) || safe_expr_no_bytes(&args[0], param);
                return first_ok && args[1..].iter().all(|a| safe_expr_no_bytes(a, param));
            }
            safe_expr_no_bytes(callee, param) && args.iter().all(|a| safe_expr_no_bytes(a, param))
        }
        Expr::Template(parts) => parts.iter().all(|p| match p {
            TPart::Lit(_) => true,
            TPart::Expr(ex) => safe_expr_no_bytes(ex, param),
        }),
        Expr::List(xs) => xs.iter().all(|x| safe_expr_no_bytes(x, param)),
        Expr::Map(kvs) => kvs.iter().all(|(_, v)| safe_expr_no_bytes(v, param)),
        Expr::Unary(_, x, _) | Expr::Try(x) => safe_expr_no_bytes(x, param),
        Expr::Binary(_, a, b, _) | Expr::Coalesce(a, b) => safe_expr_no_bytes(a, param) && safe_expr_no_bytes(b, param),
        Expr::If(c, t, f) => safe_expr_no_bytes(c, param) && safe_expr_no_bytes(t, param) && f.as_ref().is_none_or(|x| safe_expr_no_bytes(x, param)),
        Expr::Block(stmts) => stmts.iter().all(|s| match s {
            Stmt::Let(pat, ex, _) => {
                (matches!(pat, crate::ast::Pattern::Wild)
                    || matches!(pat, crate::ast::Pattern::Bind(id) if *id != param))
                    && safe_expr_no_bytes(ex, param)
            }
            Stmt::Expr(ex) => safe_expr_no_bytes(ex, param),
            Stmt::Return(ex, _) => ex.as_ref().is_none_or(|x| safe_expr_no_bytes(x, param)),
            _ => false,
        }),
        _ => false,
    }
}

struct Packet {
    data: Vec<u8>,
    from: SocketAddr,
    at: u64,
}

/// A bound socket, and the packets it has received that the program has
/// not had yet.
/// What a port has received and the program has not had yet: the packets, their bytes, and
/// the packets and bytes from each sender.
#[derive(Default)]
struct Queue {
    packets: VecDeque<Packet>,
    bytes: usize,
    from: HashMap<std::net::IpAddr, Share>,
}

/// Who a packet is from, for a queue's shares: its address, or for IPv6 its /64, which one host is
/// commonly given whole, so that a sender rotating addresses within it is still one (found in
/// review of FEEDBACK75.md, Q-1094). An IPv4 address in IPv6 is the IPv4 one.
fn sender(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip {
        std::net::IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => std::net::IpAddr::V4(v4),
            None => {
                let s = a.segments();
                std::net::IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
        v4 => v4,
    }
}

/// What one sender has waiting in a queue: its bytes, and its packets too, where its bytes alone
/// were counted, so that a sender of empty packets held none of a queue its packets filled
/// (FEEDBACK75.md, Q-1094; branch feedback75). One entry for both, so a packet costs one look-up
/// of its sender, as it did.
#[derive(Default, Clone, Copy, Debug)]
struct Share {
    bytes: usize,
    packets: usize,
}

/// A share compares as its bytes, what the map held before it held packets too.
impl PartialEq<usize> for Share {
    fn eq(&self, bytes: &usize) -> bool {
        self.bytes == *bytes
    }
}

impl Queue {
    fn push(&mut self, p: Packet) {
        self.bytes += p.data.len();
        let mine = self.from.entry(sender(p.from.ip())).or_default();
        mine.bytes += p.data.len();
        mine.packets += 1;
        self.packets.push_back(p);
    }

    fn taken(&mut self, p: &Packet) {
        self.bytes -= p.data.len();
        let who = sender(p.from.ip());
        if let Some(n) = self.from.get_mut(&who) {
            n.bytes -= p.data.len();
            n.packets -= 1;
            if n.packets == 0 {
                self.from.remove(&who);
            }
        }
    }

    fn pop_front(&mut self) -> Option<Packet> {
        let p = self.packets.pop_front()?;
        self.taken(&p);
        Some(p)
    }

    /// A packet in, within `cap` packets and `bytes`: how many were dropped for it. A sender
    /// holding more than half of a full queue that others wait in has its new packet dropped,
    /// where dropping the oldest let one sender push out the rest (FEEDBACK49.md, Q-604;
    /// branch main). Alone, its oldest go, as before. More than half of what fills it: of its
    /// packets where they are at `cap`, of its bytes where they are at `bytes`. By bytes alone, a
    /// sender of empty packets filled a queue's packets, pushed out the others' and was never held
    /// back, and the others, holding all of its bytes, were (FEEDBACK75.md, Q-1094; branch
    /// feedback75).
    fn admit(&mut self, p: Packet, cap: usize, bytes: usize) -> u64 {
        let n = p.data.len();
        let full = |q: &Queue| q.packets.len() >= cap || q.bytes + n > bytes;
        let mut dropped = 0;
        if full(self) {
            let mine = self.from.get(&sender(p.from.ip())).copied().unwrap_or_default();
            let hog = (self.packets.len() >= cap && mine.packets * 2 > self.packets.len()) || (self.bytes + n > bytes && mine.bytes * 2 > self.bytes);
            if hog && self.from.len() > 1 {
                return 1;
            }
            while full(self) && self.pop_front().is_some() {
                dropped += 1;
            }
        }
        self.push(p);
        dropped
    }

    /// The first `n` packets, out of the queue.
    fn take(&mut self, n: usize) -> Vec<Packet> {
        let out: Vec<Packet> = self.packets.drain(..n).collect();
        for p in &out {
            self.taken(p);
        }
        out
    }
}

struct Bound {
    socket: UdpSocket,
    queue: Mutex<Queue>,
    arrived: Condvar,
    cap: usize,
    closed: AtomicBool,
    /// Whether its delivery has started (once the server listens).
    delivering: AtomicBool,
    /// When the running program was last seen listening on it.
    wanted: Mutex<Instant>,
}

fn sockets() -> &'static Mutex<HashMap<u16, Arc<Bound>>> {
    static S: OnceLock<Mutex<HashMap<u16, Arc<Bound>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// `udp.listen(port, f, { host, queue })`, at the top of a program.
fn listen(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let port = match args.first() {
        Some(Value::Int(n)) if (1..=65535).contains(n) => *n as u16,
        other => return fail(line, format!("`udp.listen` takes a port from 1 to 65535 first, got {}", other.map_or("nothing".into(), |v| v.repr()))),
    };
    let f = match args.get(1) {
        Some(f @ (Value::Func(_) | Value::Builtin(..))) => f.clone(),
        other => return fail(line, format!("`udp.listen` needs a function to call with each packet, got {}", other.map_or("nothing", |v| v.type_name()))),
    };
    let (mut host, mut cap) = ("0.0.0.0".to_string(), DEFAULT_QUEUE);
    match args.get(2) {
        None | Some(Value::Nil) => {}
        Some(Value::Map(o)) => {
            for (k, v) in o.iter() {
                match (k.as_str(), v) {
                    ("host", Value::Str(h) | Value::Css(h)) => host = h.to_string(),
                    ("queue", Value::Int(n)) if *n > 0 => cap = *n as usize,
                    ("host", _) | ("queue", _) => return fail(line, format!("`udp.listen`: `{}` is {}", k.as_str(), if k.as_str() == "host" { "an address, as a str" } else { "a number of packets above 0" })),
                    _ => return fail(line, format!("`udp.listen` has no option `{}` (it takes host and queue)", k.as_str())),
                }
            }
        }
        Some(v) => return fail(line, format!("`udp.listen` expects options as a map, got {}", v.type_name())),
    }
    // Others reach a port not on this machine's loopback: held to what its file was confirmed
    // for (FEEDBACK83.md, Q-1300, found in review 2; branch feedback82-85).
    if let Err(why) = crate::confirm::listen_ok(it.cur_file.as_deref(), &host, port) {
        return Ok(Value::err(Value::str(format!("udp.listen: {}", why))));
    }
    let site = Arc::make_mut(&mut it.site);
    if site.udp.iter().any(|l| l.port == port) {
        return fail(line, format!("`udp.listen`: the program already listens on UDP port {}", port));
    }
    if let Err(e) = bind(&host, port, cap) {
        return fail(line, format!("`udp.listen`: cannot listen on UDP port {}: {}", port, e));
    }
    let skip_bytes = handler_skips_bytes(&f);
    let direct = direct_reply_kind(&f);
    site.udp.push(Arc::new(Listener { port, f, skip_bytes, direct }));
    Ok(Value::Nil)
}

/// The socket for `port`, bound now unless it already is (by this program
/// before a reload, or by another instance of it).
fn bind(host: &str, port: u16, cap: usize) -> std::io::Result<()> {
    let mut all = lock(sockets());
    if let Some(b) = all.get(&port) {
        *lock(&b.wanted) = Instant::now();
        return Ok(());
    }
    let socket = UdpSocket::bind((host, port))?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    roomy(&socket);
    let b = Arc::new(Bound {
        socket,
        queue: Mutex::new(Queue::default()),
        arrived: Condvar::new(),
        cap,
        closed: AtomicBool::new(false),
        delivering: AtomicBool::new(false),
        wanted: Mutex::new(Instant::now()),
    });
    let r = b.clone();
    std::thread::Builder::new().name(format!("quillo-udp-{}", port)).spawn(move || receive(port, r))?;
    all.insert(port, b);
    Ok(())
}

/// Asks for a larger receive buffer than the system's default (a few
/// hundred KB), so a burst waits in the kernel instead of being lost
/// before the receiving thread takes it.
fn roomy(socket: &UdpSocket) {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let size: libc::c_int = 8 << 20;
        // The system may give less; any is better than the default.
        for opt in [libc::SO_RCVBUF, libc::SO_SNDBUF] {
            for want in [size, size / 2, size / 4] {
                let ok = unsafe {
                    libc::setsockopt(
                        socket.as_raw_fd(),
                        libc::SOL_SOCKET,
                        opt,
                        &want as *const libc::c_int as *const libc::c_void,
                        std::mem::size_of::<libc::socklen_t>() as libc::socklen_t,
                    )
                };
                if ok == 0 {
                    break;
                }
            }
        }
    }
}

thread_local! {
    static ACTIVE_UDP_SOCK: std::cell::Cell<Option<(u16, usize)>> = const { std::cell::Cell::new(None) };
}

struct ActiveSockGuard(Option<(u16, usize)>);
impl ActiveSockGuard {
    fn enter(port: u16, sock: &UdpSocket) -> Self {
        let prev = ACTIVE_UDP_SOCK.with(|c| c.replace(Some((port, sock as *const UdpSocket as usize))));
        Self(prev)
    }
}
impl Drop for ActiveSockGuard {
    fn drop(&mut self) {
        ACTIVE_UDP_SOCK.with(|c| c.set(self.0));
    }
}

/// Receives packets and handles stateless direct-reply listeners inline, while queueing all
/// other listeners through `Bound::queue` so socket draining never stalls behind slow handlers.
fn receive(port: u16, b: Arc<Bound>) {
    let mut buf = vec![0u8; MAX_PACKET + 1];
    let mut cached_gen = 0u64;
    let mut cached_app_gen = 0u64;
    let mut cached_apps: Option<Arc<Vec<Arc<crate::server::App>>>> = None;
    let mut cached_direct: Option<DirectReply> = None;
    let mut skip_direct_gen: Option<(u64, u64)> = None;
    let mut local_slot: Option<(usize, crate::server::DirectSlot)> = None;
    let mut pkt_cache = UdpPktCache::default();
    let _sock_guard = ActiveSockGuard::enter(port, &b.socket);
    while !b.closed.load(Relaxed) && !crate::httpd::stopping() {
        let mut pending_pkt: Option<(usize, SocketAddr)> = None;
        if let Some(mode) = cached_direct.as_ref() {
            if let Some(app) = cached_apps.as_ref().and_then(|a| a.first()) {
                if DIRECT_GEN.load(std::sync::atomic::Ordering::Acquire) == cached_gen
                    && app.gen() == cached_app_gen
                    && !crate::confirm::held()
                    && !crate::debug::on()
                {
                    #[cfg(unix)]
                    {
                        use std::os::fd::AsRawFd;
                        struct NonblockingGuard<'a>(&'a UdpSocket);
                        impl Drop for NonblockingGuard<'_> {
                            fn drop(&mut self) {
                                let _ = self.0.set_nonblocking(false);
                            }
                        }
                        let fd = b.socket.as_raw_fd();
                        let _nb = if b.socket.set_nonblocking(true).is_ok() {
                            Some(NonblockingGuard(&b.socket))
                        } else {
                            None
                        };
                        while !b.closed.load(Relaxed) && !crate::httpd::stopping() {
                            if DIRECT_GEN.load(std::sync::atomic::Ordering::Acquire) != cached_gen
                                || app.gen() != cached_app_gen
                                || crate::confirm::held()
                                || crate::debug::on()
                            {
                                cached_direct = None;
                                break;
                            }
                            let mut batch = 0u64;
                            let mut io_err: Option<std::io::Error> = None;
                            let mut need_poll = false;
                            while batch < 64 {
                                let mut storage = std::mem::MaybeUninit::<libc::sockaddr_storage>::uninit();
                                let mut addrlen = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
                                let got = unsafe {
                                    libc::recvfrom(
                                        fd,
                                        buf.as_mut_ptr() as *mut libc::c_void,
                                        buf.len(),
                                        0,
                                        storage.as_mut_ptr() as *mut libc::sockaddr,
                                        &mut addrlen,
                                    )
                                };
                                if got < 0 {
                                    let err = std::io::Error::last_os_error();
                                    match err.kind() {
                                        std::io::ErrorKind::Interrupted => continue,
                                        std::io::ErrorKind::WouldBlock => {
                                            need_poll = batch == 0;
                                            break;
                                        }
                                        _ => {
                                            io_err = Some(err);
                                            break;
                                        }
                                    }
                                }
                                let gn = got as usize;
                                match mode {
                                    DirectReply::Text => {
                                        if gn <= MAX_PACKET && std::str::from_utf8(&buf[..gn]).is_ok() {
                                            unsafe {
                                                libc::sendto(
                                                    fd,
                                                    buf.as_ptr() as *const libc::c_void,
                                                    gn,
                                                    0,
                                                    storage.as_ptr() as *const libc::sockaddr,
                                                    addrlen,
                                                );
                                            }
                                            batch += 1;
                                        } else {
                                            let sa_s = unsafe { storage.assume_init() };
                                            if let Some(sa) = sockaddr_to_std(&sa_s, addrlen) {
                                                pending_pkt = Some((gn, sa));
                                            }
                                            break;
                                        }
                                    }
                                    DirectReply::Lit(lit) => {
                                        unsafe {
                                            libc::sendto(
                                                fd,
                                                lit.as_ptr() as *const libc::c_void,
                                                lit.len(),
                                                0,
                                                storage.as_ptr() as *const libc::sockaddr,
                                                addrlen,
                                            );
                                        }
                                        batch += 1;
                                    }
                                }
                            }
                            if batch > 0 {
                                RECEIVED.fetch_add(batch, Relaxed);
                            }
                            if pending_pkt.is_some() {
                                break;
                            }
                            if let Some(e) = io_err {
                                if !matches!(
                                    e.kind(),
                                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::ConnectionReset
                                ) {
                                    eprintln!("quillo: UDP port {}: {}", b.socket.local_addr().map_or(0, |a| a.port()), e);
                                    std::thread::sleep(Duration::from_millis(100));
                                }
                            } else if need_poll {
                                let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                                let _ = unsafe { libc::poll(&mut pfd, 1, 250) };
                            }
                        }
                        if pending_pkt.is_none() {
                            continue;
                        }
                    }
                    #[cfg(not(unix))]
                    {
                        let mut batch = 0u64;
                        match b.socket.recv_from(&mut buf) {
                            Ok((n, from)) => {
                                if DIRECT_GEN.load(std::sync::atomic::Ordering::Acquire) != cached_gen
                                    || app.gen() != cached_app_gen
                                    || crate::confirm::held()
                                    || crate::debug::on()
                                {
                                    pending_pkt = Some((n, from));
                                    cached_direct = None;
                                } else {
                                    let ok = match mode {
                                        DirectReply::Text => {
                                            if n <= MAX_PACKET && std::str::from_utf8(&buf[..n]).is_ok() {
                                                let _ = b.socket.send_to(&buf[..n], from);
                                                true
                                            } else {
                                                pending_pkt = Some((n, from));
                                                false
                                            }
                                        }
                                        DirectReply::Lit(lit) => {
                                            let _ = b.socket.send_to(lit, from);
                                            true
                                        }
                                    };
                                    if ok {
                                        batch = 1;
                                    }
                                }
                            }
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    std::io::ErrorKind::WouldBlock
                                        | std::io::ErrorKind::TimedOut
                                        | std::io::ErrorKind::Interrupted
                                        | std::io::ErrorKind::ConnectionReset
                                ) => {}
                            Err(e) => {
                                eprintln!("quillo: UDP port {}: {}", b.socket.local_addr().map_or(0, |a| a.port()), e);
                                std::thread::sleep(Duration::from_millis(100));
                            }
                        }
                        if batch > 0 {
                            RECEIVED.fetch_add(batch, Relaxed);
                        }
                        if pending_pkt.is_none() {
                            continue;
                        }
                    }
                } else {
                    cached_direct = None;
                }
            } else {
                cached_direct = None;
            }
        }
        let had_pending = pending_pkt.is_some();
        let (n, from) = if let Some(p) = pending_pkt {
            p
        } else {
            match b.socket.recv_from(&mut buf) {
                Ok(x) => x,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => continue,
                // An ICMP "port unreachable" for something this socket sent shows
                // up here on some systems; it is not the socket's end.
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
                Err(e) => {
                    eprintln!("quillo: UDP port {}: {}", b.socket.local_addr().map_or(0, |a| a.port()), e);
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            }
        };
        let at = now_ms();
        let gen = DIRECT_GEN.load(std::sync::atomic::Ordering::Acquire);
        if gen != cached_gen {
            cached_apps = lock(&DIRECT_APPS).clone();
            local_slot = None;
            cached_direct = None;
            skip_direct_gen = None;
            cached_app_gen = 0;
            cached_gen = gen;
        }
        let can_inline = b.cap == DEFAULT_QUEUE && !crate::confirm::held() && !crate::debug::on();
        if can_inline {
            if let Some(apps) = cached_apps.as_ref().filter(|a| !a.is_empty()) {
                let app = &apps[0];
                let app_gen = app.gen();
                let should_probe = had_pending || skip_direct_gen != Some((gen, app_gen));
                if should_probe {
                    let ptr = Arc::as_ptr(app) as usize;
                    let (_, slot) = match &mut local_slot {
                        Some(s) if s.0 == ptr => s,
                        slot_opt => {
                            *slot_opt = Some((ptr, crate::server::DirectSlot::new(app)));
                            slot_opt.as_mut().unwrap()
                        }
                    };
                    let mut learned_direct: Option<DirectReply> = None;
                    let mut handled_one = false;
                    let found_listener = slot.run(app, |it| {
                        let Some((target_ptr, l)) = find_listener(it, port) else {
                            return None;
                        };
                        let target = unsafe { &mut *target_ptr };
                        if target.can_fast_udp() && l.direct.is_some() && lock(&b.queue).packets.is_empty() {
                            learned_direct = l.direct.clone();
                        }
                        if learned_direct.is_none() && !had_pending {
                            // General or slow handler: queue via `Bound::queue` so socket draining never stalls.
                            return Some(());
                        }
                        handled_one = true;
                        if let Some(mode) = learned_direct.as_ref() {
                            match mode {
                                DirectReply::Text if n <= MAX_PACKET && std::str::from_utf8(&buf[..n]).is_ok() => {
                                    let _ = b.socket.send_to(&buf[..n], from);
                                    return Some(());
                                }
                                DirectReply::Lit(lit) => {
                                    let _ = b.socket.send_to(lit, from);
                                    return Some(());
                                }
                                DirectReply::Text => {}
                            }
                        }
                        let no_params = matches!(&l.f, Value::Func(c) if c.def.params.is_empty());
                        let args = if no_params {
                            Vec::new()
                        } else {
                            vec![pkt_cache.make(&buf[..n], from, at, l.port, l.skip_bytes)]
                        };
                        match target.call(&l.f, args, 0) {
                            Ok(_) | Err(Ctrl::Return(_)) | Err(Ctrl::Reply(_)) => {}
                            Err(Ctrl::Error(e)) => {
                                eprintln!("quillo: error in the handler for UDP port {}: {}", l.port, e);
                            }
                        }
                        Some(())
                    });
                    if found_listener.is_some() {
                        if let Some(d) = learned_direct {
                            cached_direct = Some(d);
                            cached_app_gen = app_gen;
                            skip_direct_gen = None;
                        } else if !had_pending {
                            skip_direct_gen = Some((gen, app_gen));
                        }
                        if handled_one {
                            RECEIVED.fetch_add(1, Relaxed);
                            continue;
                        }
                    } else {
                        cached_direct = None;
                    }
                }
            }
        }
        let mut batch: Vec<Packet> = Vec::with_capacity(32);
        batch.push(Packet { data: buf[..n].to_vec(), from, at });
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let fd = b.socket.as_raw_fd();
            while batch.len() < 32 {
                let mut storage = std::mem::MaybeUninit::<libc::sockaddr_storage>::uninit();
                let mut addrlen = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
                let got = unsafe {
                    libc::recvfrom(
                        fd,
                        buf.as_mut_ptr() as *mut libc::c_void,
                        buf.len(),
                        libc::MSG_DONTWAIT,
                        storage.as_mut_ptr() as *mut libc::sockaddr,
                        &mut addrlen,
                    )
                };
                if got < 0 {
                    break;
                }
                let storage = unsafe { storage.assume_init() };
                if let Some(sa) = sockaddr_to_std(&storage, addrlen) {
                    batch.push(Packet { data: buf[..got as usize].to_vec(), from: sa, at });
                }
            }
        }
        RECEIVED.fetch_add(batch.len() as u64, Relaxed);
        let mut dropped = 0u64;
        {
            let mut q = lock(&b.queue);
            for pkt in batch.drain(..) {
                dropped += q.admit(pkt, b.cap, QUEUE_BYTES);
            }
        }
        DROPPED.fetch_add(dropped, Relaxed);
        b.arrived.notify_one();
    }
}

#[cfg(unix)]
fn sockaddr_to_std(storage: &libc::sockaddr_storage, _len: libc::socklen_t) -> Option<SocketAddr> {
    match storage.ss_family as i32 {
        libc::AF_INET => {
            let sin = unsafe { &*(storage as *const libc::sockaddr_storage as *const libc::sockaddr_in) };
            let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            Some(SocketAddr::new(ip.into(), u16::from_be(sin.sin_port)))
        }
        libc::AF_INET6 => {
            let sin6 = unsafe { &*(storage as *const libc::sockaddr_storage as *const libc::sockaddr_in6) };
            let ip = std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr);
            Some(SocketAddr::new(ip.into(), u16::from_be(sin6.sin6_port)))
        }
        _ => None,
    }
}

/// Starts handing packets to the server at `addr`, and keeps the sockets
/// in step with the program: `ports` gives the ports it listens on now
/// (they change when `--watch` reloads it).
pub fn start(addr: SocketAddr, ports: impl Fn() -> Vec<u16> + Send + 'static) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Relaxed) {
        return;
    }
    let addr = crate::jobs::loopback(addr);
    let spawned = std::thread::Builder::new().name("quillo-udp".into()).spawn(move || loop {
        if crate::httpd::stopping() {
            for b in lock(sockets()).values() {
                b.closed.store(true, Relaxed);
                b.arrived.notify_all();
            }
            return;
        }
        let wanted = ports();
        let mut all = lock(sockets());
        all.retain(|port, b| {
            if wanted.contains(port) {
                *lock(&b.wanted) = Instant::now();
            } else if lock(&b.wanted).elapsed() > GRACE {
                b.closed.store(true, Relaxed);
                b.arrived.notify_all();
                return false;
            }
            true
        });
        for (port, b) in all.iter() {
            if !b.delivering.swap(true, Relaxed) {
                let (b, port) = (b.clone(), *port);
                let _ = std::thread::Builder::new()
                    .name(format!("quillo-udp-in-{}", port))
                    .spawn(move || deliver_loop(addr, port, b));
            }
        }
        drop(all);
        std::thread::sleep(Duration::from_millis(250));
    });
    if let Err(e) = spawned {
        eprintln!("quillo: cannot start UDP delivery: {}", e);
    }
}

static DIRECT_APPS: std::sync::Mutex<Option<Arc<Vec<Arc<crate::server::App>>>>> = std::sync::Mutex::new(None);
static DIRECT_GEN: AtomicU64 = AtomicU64::new(0);
static DIRECT_TURN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(crate) fn set_direct_apps(apps: Arc<Vec<Arc<crate::server::App>>>) {
    *lock(&DIRECT_APPS) = Some(apps);
    DIRECT_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
}

/// Hands a socket's packets to the program, a batch at a time (directly in-process when available).
fn deliver_loop(addr: SocketAddr, port: u16, b: Arc<Bound>) {
    let mut conn: Option<Loopback> = None;
    let mut cached_gen = 0u64;
    let mut cached_apps: Option<Arc<Vec<Arc<crate::server::App>>>> = None;
    loop {
        let batch: Vec<Packet> = {
            let mut q = lock(&b.queue);
            while q.packets.is_empty() {
                if b.closed.load(Relaxed) {
                    return;
                }
                q = b.arrived.wait_timeout(q, Duration::from_millis(250)).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
            let (mut n, mut bytes) = (0, 0);
            while n < q.packets.len() && n < BATCH_PACKETS && (n == 0 || bytes + q.packets[n].data.len() <= BATCH_BYTES) {
                bytes += q.packets[n].data.len();
                n += 1;
            }
            q.take(n)
        };
        let gen = DIRECT_GEN.load(std::sync::atomic::Ordering::Acquire);
        if gen != cached_gen {
            cached_apps = lock(&DIRECT_APPS).clone();
            cached_gen = gen;
        }
        let batch = if let Some(apps) = cached_apps.as_ref().filter(|a| !a.is_empty()) {
            let idx = if apps.len() == 1 { 0 } else { DIRECT_TURN.fetch_add(1, Relaxed) % apps.len() };
            let handled = crate::server::with_direct_interp(&apps[idx], |it| {
                if answer_packets_direct(it, port, &batch) {
                    Some(())
                } else {
                    None
                }
            });
            if handled.is_some() {
                continue;
            }
            batch
        } else {
            batch
        };
        deliver_loop_http(addr, port, &b, &mut conn, batch);
    }
}

fn deliver_loop_http(addr: SocketAddr, port: u16, b: &Arc<Bound>, conn: &mut Option<Loopback>, batch: Vec<Packet>) {
        let body = encode(&batch);
        let path = format!("/_quillo/udp/{}", port);
        // A batch the server never took is said, and counted, where it went with no word (Q-604).
        let lost = |why: &str| {
            DROPPED.fetch_add(batch.len() as u64, Relaxed);
            eprintln!("quillo: UDP port {}: {} packet(s) dropped: {}", port, batch.len(), why);
        };
        // A server that is not answering yet (or any more) is tried again.
        let mut tries = 0;
        loop {
            let c = match conn.take() {
                Some(c) => c,
                None => match Loopback::connect(addr) {
                    Ok(c) => c,
                    Err(_) => {
                        tries += 1;
                        if tries > 50 || b.closed.load(Relaxed) || crate::httpd::stopping() {
                            if tries > 50 {
                                lost("the server could not be reached for 5 s");
                            }
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                },
            };
            match c.post(&path, &body) {
                Ok((c, status)) => {
                    if status >= 500 {
                        eprintln!("quillo: UDP port {}: the handler failed on a batch of {} packet(s)", port, batch.len());
                    }
                    *conn = Some(c);
                    break;
                }
                // The connection was closed (the server reloads or stops
                // keeping it): once more on a new one.
                Err(_) => {
                    tries += 1;
                    if tries > 50 || crate::httpd::stopping() {
                        if tries > 50 {
                            lost("the server closed the connection each time");
                        }
                        break;
                    }
                }
            }
        }
}

/// A batch, as the delivery request's body: for each packet, its sender
/// (address length, address bytes, port), its time and its bytes.
fn encode(batch: &[Packet]) -> Vec<u8> {
    let mut out = Vec::with_capacity(batch.iter().map(|p| p.data.len() + 32).sum());
    for p in batch {
        match p.from.ip() {
            std::net::IpAddr::V4(ip) => {
                out.push(4);
                out.extend_from_slice(&ip.octets());
            }
            std::net::IpAddr::V6(ip) => {
                out.push(16);
                out.extend_from_slice(&ip.octets());
            }
        }
        out.extend_from_slice(&p.from.port().to_be_bytes());
        out.extend_from_slice(&p.at.to_be_bytes());
        out.extend_from_slice(&(p.data.len() as u32).to_be_bytes());
        out.extend_from_slice(&p.data);
    }
    out
}

fn decode(mut b: &[u8]) -> Option<Vec<Packet>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let n = *b.first()? as usize;
        if b.len() < 1 + n + 2 + 8 + 4 {
            return None;
        }
        let ip: std::net::IpAddr = match n {
            4 => <[u8; 4]>::try_from(&b[1..5]).ok()?.into(),
            16 => <[u8; 16]>::try_from(&b[1..17]).ok()?.into(),
            _ => return None,
        };
        b = &b[1 + n..];
        let port = u16::from_be_bytes([b[0], b[1]]);
        let at = u64::from_be_bytes(b[2..10].try_into().ok()?);
        let len = u32::from_be_bytes(b[10..14].try_into().ok()?) as usize;
        b = &b[14..];
        if b.len() < len {
            return None;
        }
        out.push(Packet { data: b[..len].to_vec(), from: SocketAddr::new(ip, port), at });
        b = &b[len..];
    }
    Some(out)
}

/// The delivery thread's own connection to the server, kept open between
/// batches.
/// With no port (a program inside an app), none: each batch is answered here (FEEDBACK39.md,
/// Q-468; branch feedback36-39).
pub struct Loopback(Option<std::net::TcpStream>, Vec<u8>, SocketAddr);

impl Loopback {
    pub fn connect(addr: SocketAddr) -> std::io::Result<Loopback> {
        if crate::jobs::local() {
            return Ok(Loopback(None, Vec::new(), addr));
        }
        let s = crate::jobs::dial(addr, Duration::from_secs(5))?;
        // Not on a local socket, which has no Nagle to turn off.
        let _ = s.set_nodelay(true);
        Ok(Loopback(Some(s), Vec::new(), addr))
    }

    fn post(self, path: &str, body: &[u8]) -> std::io::Result<(Loopback, u16)> {
        self.post_for(path, body).map(|(c, status, _)| (c, status))
    }

    /// Sends the request and reads the answer (its status and body); the
    /// connection is given back for the next one.
    pub fn post_for(mut self, path: &str, body: &[u8]) -> std::io::Result<(Loopback, u16, Vec<u8>)> {
        use std::io::{Read, Write};
        let Some(stream) = self.0.as_mut() else {
            let (status, answer) = crate::jobs::post_self(self.2, path, body)?;
            return Ok((self, status, answer));
        };
        let head = format!(
            "POST {} HTTP/1.1\r\nHost: localhost\r\nX-Quillo-Job: {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            path,
            crate::jobs::token(),
            body.len()
        );
        stream.write_all(head.as_bytes())?;
        stream.write_all(body)?;
        let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "bad answer");
        let buf = &mut self.1;
        buf.clear();
        let mut chunk = [0u8; 4096];
        let end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        let head = std::str::from_utf8(&buf[..end]).map_err(|_| bad())?;
        let status = head.split(' ').nth(1).and_then(|s| s.parse::<u16>().ok()).ok_or_else(bad)?;
        let len = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length").then(|| v.trim())
            })
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let closing = head.lines().any(|l| {
            l.split_once(':')
                .is_some_and(|(k, v)| k.eq_ignore_ascii_case("connection") && v.trim().eq_ignore_ascii_case("close"))
        });
        while buf.len() - end < len {
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let answer = buf[end..end + len].to_vec();
        if closing {
            // Answered, but not to be used again: the next batch connects anew.
            return Loopback::connect(self.2).map(|c| (c, status, answer));
        }
        Ok((self, status, answer))
    }
}

fn find_listener(it: &mut Interp, port: u16) -> Option<(*mut Interp, Arc<Listener>)> {
    if let Some(l) = it.site.udp.iter().find(|l| l.port == port).cloned() {
        return Some((it as *mut Interp, l));
    }
    for (_, sub) in it.mounts.iter_mut() {
        if let Some(found) = find_listener(sub, port) {
            return Some(found);
        }
    }
    None
}

fn answer_packets_direct(it: &mut Interp, port: u16, batch: &[Packet]) -> bool {
    let Some((target_ptr, l)) = find_listener(it, port) else {
        return false;
    };
    let target = unsafe { &mut *target_ptr };
    for p in batch {
        let args = match &l.f {
            Value::Func(c) if c.def.params.is_empty() => Vec::new(),
            _ => vec![packet_value(p, l.port)],
        };
        match target.call(&l.f, args, 0) {
            Ok(_) | Err(Ctrl::Return(_)) | Err(Ctrl::Reply(_)) => {}
            Err(Ctrl::Error(e)) => {
                eprintln!("quillo: error in the handler for UDP port {}: {}", l.port, e);
            }
        }
    }
    true
}

/// `POST /_quillo/udp/<port>`: the delivery thread's batch, each packet given
/// to the handler in turn.
pub fn answer(it: &mut Interp, port: &str, body: &[u8]) -> crate::server::HttpResponse {
    let plain = crate::server::plain;
    let Ok(port) = port.parse::<u16>() else {
        return plain(404, "not listening on that port\n");
    };
    let Some(l) = it.site.udp.iter().find(|l| l.port == port).cloned() else {
        // A mounted program's port.
        for (_, sub) in it.mounts.iter_mut() {
            if ports(sub).contains(&port) {
                return answer(sub, &port.to_string(), body);
            }
        }
        return plain(404, "not listening on that port\n");
    };
    let Some(batch) = decode(body) else {
        return plain(400, "bad batch\n");
    };
    let mut failed = 0;
    for p in &batch {
        let args = match &l.f {
            Value::Func(c) if c.def.params.is_empty() => Vec::new(),
            _ => vec![packet_value(p, l.port)],
        };
        match it.call(&l.f, args, 0) {
            Ok(_) | Err(Ctrl::Return(_)) | Err(Ctrl::Reply(_)) => {}
            Err(Ctrl::Error(e)) => {
                eprintln!("quillo: error in the handler for UDP port {}: {}", l.port, e);
                failed += 1;
            }
        }
    }
    if failed > 0 {
        plain(500, &format!("{} packet(s) failed\n", failed))
    } else {
        plain(200, "ok\n")
    }
}

/// The ports a program listens on, with those of the programs it mounts.
pub fn ports(it: &Interp) -> Vec<u16> {
    let mut out: Vec<u16> = it.site.udp.iter().map(|l| l.port).collect();
    for (_, sub) in &it.mounts {
        out.extend(ports(sub));
    }
    out
}

fn format_ip_value(ip: std::net::IpAddr) -> Value {
    match ip {
        std::net::IpAddr::V4(v4) => {
            use std::io::Write;
            let [a, b, c, d] = v4.octets();
            let mut buf = [0u8; 16];
            let mut cur = &mut buf[..];
            let _ = write!(cur, "{}.{}.{}.{}", a, b, c, d);
            let len = 16 - cur.len();
            Value::str(std::str::from_utf8(&buf[..len]).unwrap_or(""))
        }
        std::net::IpAddr::V6(v6) => Value::str(v6.to_string()),
    }
}

fn ip_value(ip: std::net::IpAddr) -> Value {
    thread_local! {
        static LAST_IP: std::cell::RefCell<Option<(std::net::IpAddr, Value)>> = const { std::cell::RefCell::new(None) };
    }
    LAST_IP.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some((cached_ip, cached_val)) = slot.as_ref() {
            if *cached_ip == ip {
                return cached_val.clone();
            }
        }
        let val = format_ip_value(ip);
        *slot = Some((ip, val.clone()));
        val
    })
}

#[derive(Default)]
struct UdpPktCache {
    pkt: Option<Arc<Map>>,
    from: Option<Arc<Map>>,
    bytes: Option<Arc<Items>>,
    last_ip: Option<(std::net::IpAddr, Value)>,
}

impl UdpPktCache {
    fn ip(&mut self, ip: std::net::IpAddr) -> Value {
        if let Some((cached_ip, cached_val)) = self.last_ip.as_ref() {
            if *cached_ip == ip {
                return cached_val.clone();
            }
        }
        let val = format_ip_value(ip);
        self.last_ip = Some((ip, val.clone()));
        val
    }

    /// Builds a UDP packet `Value`, reusing exclusively owned `Map`/`Items` allocations across
    /// packets when handlers do not retain references beyond the call (while keeping `strong_count >= 2`
    /// during the call so any copy-on-write mutation remains isolated).
    fn make(&mut self, data: &[u8], sender: SocketAddr, at: u64, port: u16, skip_bytes: bool) -> Value {
        if crate::confirm::held() {
            if let Some(mark) = crate::confirm::udp_mark(port, &sender) {
                let mut from = Map::with_capacity(2);
                from.insert("host".into(), self.ip(sender.ip()));
                from.insert("port".into(), Value::Int(sender.port() as i64));
                let mut m = Map::with_capacity(6);
                m.insert("text".into(), std::str::from_utf8(data).map_or(Value::Nil, Value::str));
                m.insert("from".into(), Value::map(from));
                m.insert("port".into(), Value::Int(port as i64));
                m.insert("at".into(), Value::Int(at as i64));
                if !skip_bytes {
                    m.insert("bytes".into(), Value::list(data.iter().map(|&b| Value::Int(b as i64)).collect()));
                }
                m.insert("mark".into(), Value::str(mark));
                return Value::map(m);
            }
        }
        let host_val = self.ip(sender.ip());
        // Clear `from` (1) and `bytes` (4) slots inside exclusively-owned `pkt` FIRST so
        // `self.from` and `self.bytes` also drop to strong_count == 1 and reuse in place.
        let want_len = if skip_bytes { 4 } else { 5 };
        let mut reuse_m = self.pkt.as_mut().and_then(Arc::get_mut).filter(|m| m.len() == want_len);
        if let Some(m) = reuse_m.as_deref_mut() {
            if let Some((_, v)) = m.get_index_mut(1) {
                *v = Value::Nil;
            }
            if !skip_bytes {
                if let Some((_, v)) = m.get_index_mut(4) {
                    *v = Value::Nil;
                }
            }
        }
        let port_sender = Value::Int(sender.port() as i64);
        let from_val = if let Some(from_map) = self.from.as_mut().and_then(Arc::get_mut) {
            if let Some((_, v)) = from_map.get_index_mut(0) {
                *v = host_val;
            }
            if let Some((_, v)) = from_map.get_index_mut(1) {
                *v = port_sender;
            }
            Value::Map(self.from.as_ref().unwrap().clone())
        } else {
            let mut from = Map::with_capacity(2);
            from.insert("host".into(), host_val);
            from.insert("port".into(), port_sender);
            let arc = Arc::new(from);
            self.from = Some(arc.clone());
            Value::Map(arc)
        };
        let bytes_val = if skip_bytes {
            Value::Nil
        } else if let Some(items) = self.bytes.as_mut().and_then(Arc::get_mut) {
            items.clear();
            items.extend(data.iter().map(|&b| Value::Int(b as i64)));
            Value::List(self.bytes.as_ref().unwrap().clone())
        } else {
            let arc = Arc::new(Items::new(data.iter().map(|&b| Value::Int(b as i64)).collect()));
            self.bytes = Some(arc.clone());
            Value::List(arc)
        };
        let text_val = std::str::from_utf8(data).map_or(Value::Nil, Value::str);
        let port_val = Value::Int(port as i64);
        let at_val = Value::Int(at as i64);
        if let Some(m) = reuse_m {
            if let Some((_, v)) = m.get_index_mut(0) {
                *v = text_val;
            }
            if let Some((_, v)) = m.get_index_mut(1) {
                *v = from_val;
            }
            if let Some((_, v)) = m.get_index_mut(2) {
                *v = port_val;
            }
            if let Some((_, v)) = m.get_index_mut(3) {
                *v = at_val;
            }
            if !skip_bytes {
                if let Some((_, v)) = m.get_index_mut(4) {
                    *v = bytes_val;
                }
            }
            Value::Map(self.pkt.as_ref().unwrap().clone())
        } else {
            let mut m = Map::with_capacity(want_len);
            m.insert("text".into(), text_val);
            m.insert("from".into(), from_val);
            m.insert("port".into(), port_val);
            m.insert("at".into(), at_val);
            if !skip_bytes {
                m.insert("bytes".into(), bytes_val);
            }
            let arc = Arc::new(m);
            self.pkt = Some(arc.clone());
            Value::Map(arc)
        }
    }
}

fn packet_value(p: &Packet, port: u16) -> Value {
    packet_value_parts(&p.data, p.from, p.at, port)
}

fn packet_value_parts(data: &[u8], sender: SocketAddr, at: u64, port: u16) -> Value {
    let mut from = Map::with_capacity(2);
    from.insert("host".into(), ip_value(sender.ip()));
    from.insert("port".into(), Value::Int(sender.port() as i64));
    let mut m = Map::with_capacity(6);
    m.insert("text".into(), std::str::from_utf8(data).map_or(Value::Nil, Value::str));
    m.insert("bytes".into(), Value::list(data.iter().map(|&b| Value::Int(b as i64)).collect()));
    m.insert("from".into(), Value::map(from));
    m.insert("port".into(), Value::Int(port as i64));
    m.insert("at".into(), Value::Int(at as i64));
    // Where the run is held, the mark that lets `udp.reply` answer this sender, which no map
    // the program makes has (FEEDBACK83.md, Q-1300, found in review 2; branch feedback82-85).
    if let Some(mark) = crate::confirm::udp_mark(port, &sender) {
        m.insert("mark".into(), Value::str(mark));
    }
    Value::map(m)
}

/// What a value sends: text as it is, a list of byte values as those
/// bytes, anything else as JSON. Calls `f` with the payload slice (avoiding a `Vec` copy for `Str`/`Css`).
fn with_payload<R2>(v: &Value, f_name: &str, line: u32, use_bytes: impl FnOnce(&[u8]) -> R2) -> Result<R2, Ctrl> {
    match v {
        Value::Str(s) | Value::Css(s) => {
            let b = s.as_bytes();
            if b.len() > MAX_PACKET {
                return fail(line, format!("`{}`: {} bytes is more than a UDP packet holds ({})", f_name, b.len(), MAX_PACKET)).map(|_: Value| unreachable!());
            }
            Ok(use_bytes(b))
        }
        Value::List(xs) if !xs.is_empty() && xs.iter().all(|x| matches!(x, Value::Int(0..=255))) => {
            if xs.len() > MAX_PACKET {
                return fail(line, format!("`{}`: {} bytes is more than a UDP packet holds ({})", f_name, xs.len(), MAX_PACKET)).map(|_: Value| unreachable!());
            }
            let out: Vec<u8> = xs.iter().map(|x| if let Value::Int(n) = x { *n as u8 } else { 0 }).collect();
            Ok(use_bytes(&out))
        }
        Value::Nil => fail(line, format!("`{}` has nothing to send", f_name)).map(|_: Value| unreachable!()),
        v => {
            let out = v.json_text().into_bytes();
            if out.len() > MAX_PACKET {
                return fail(line, format!("`{}`: {} bytes is more than a UDP packet holds ({})", f_name, out.len(), MAX_PACKET)).map(|_: Value| unreachable!());
            }
            Ok(use_bytes(&out))
        }
    }
}

/// A socket for sending from no port in particular.
fn any_socket(v6: bool) -> std::io::Result<&'static UdpSocket> {
    static V4: OnceLock<UdpSocket> = OnceLock::new();
    static V6: OnceLock<UdpSocket> = OnceLock::new();
    let (cell, at) = if v6 { (&V6, "[::]:0") } else { (&V4, "0.0.0.0:0") };
    if let Some(s) = cell.get() {
        return Ok(s);
    }
    let s = UdpSocket::bind(at)?;
    Ok(cell.get_or_init(|| s))
}

fn with_cached_socket<T>(port: u16, f: impl FnOnce(Option<&UdpSocket>) -> T) -> T {
    if let Some((ap, ptr)) = ACTIVE_UDP_SOCK.with(|c| c.get()) {
        if ap == port {
            // SAFETY: `ActiveSockGuard` is only set for `b.socket` while `receive()` is running.
            return f(Some(unsafe { &*(ptr as *const UdpSocket) }));
        }
    }
    thread_local! {
        static FAST: std::cell::RefCell<Option<(u16, Arc<Bound>)>> = const { std::cell::RefCell::new(None) };
    }
    FAST.with(|cell| {
        let mut slot = cell.borrow_mut();
        let valid = slot.as_ref().is_some_and(|(p, b)| *p == port && !b.closed.load(Relaxed));
        if !valid {
            *slot = lock(sockets()).get(&port).cloned().map(|b| (port, b));
        }
        f(slot.as_ref().map(|(_, b)| &b.socket))
    })
}

fn parse_ip_fast(host: &str) -> Option<std::net::IpAddr> {
    if host == "127.0.0.1" {
        return Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    }
    if host == "::1" {
        return Some(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST));
    }
    host.parse::<std::net::IpAddr>().ok()
}

fn send_from(it: &mut Interp, from: Option<u16>, host: &str, port: u16, data: &[u8], f: &str, line: u32) -> R {
    // The hosts its file was confirmed for (FEEDBACK83.md, Q-1300, found in review; branch
    // feedback82-85); a reply to a packet's own sender is judged by its mark (`reply`).
    if crate::confirm::held() && f != "udp.reply.marked" {
        if let Err(why) = crate::confirm::host_ok(it.cur_file.as_deref(), host) {
            return Ok(Value::err(Value::str(format!("{}: {}", f.trim_end_matches(".marked"), why))));
        }
    }
    // An address as written needs no lookup; a name may wait on DNS.
    let to = match parse_ip_fast(host) {
        Some(ip) => Some(SocketAddr::new(ip, port)),
        None => {
            let h = format!("{}:{}", host, port);
            // IPv4 first: most UDP services listen on it alone, and
            // `localhost` is often ::1 before 127.0.0.1.
            it.unlocked(move || h.to_socket_addrs().ok().and_then(|a| {
                let all: Vec<SocketAddr> = a.collect();
                all.iter().find(|a| a.is_ipv4()).or(all.first()).copied()
            }))
        }
    };
    let Some(to) = to else {
        return Ok(Value::err(Value::str(format!("cannot find the address of {}", host))));
    };
    let sent = match from {
        Some(p) => match with_cached_socket(p, |opt| opt.map(|s| s.send_to(data, to))) {
            Some(res) => res,
            None => return fail(line, format!("`{}`: the program does not listen on UDP port {}", f.trim_end_matches(".marked"), p)),
        },
        None => any_socket(to.is_ipv6()).and_then(|s| s.send_to(data, to)),
    };
    Ok(match sent {
        Ok(_) => Value::Nil,
        Err(e) => Value::err(Value::str(format!("cannot send to {}: {}", to, e))),
    })
}

/// `udp.send(host, port, data, { from })`.
fn send(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let host = match args.first() {
        Some(Value::Str(h) | Value::Css(h)) => h.clone(),
        other => return fail(line, format!("`udp.send` takes a host first, got {}", other.map_or("nothing", |v| v.type_name()))),
    };
    let port = match args.get(1) {
        Some(Value::Int(n)) if (1..=65535).contains(n) => *n as u16,
        other => return fail(line, format!("`udp.send` takes a port from 1 to 65535 second, got {}", other.map_or("nothing".into(), |v| v.repr()))),
    };
    let from = match args.get(3) {
        None | Some(Value::Nil) => None,
        Some(Value::Map(o)) => match o.get("from") {
            None | Some(Value::Nil) => None,
            Some(Value::Int(p)) if (1..=65535).contains(p) => Some(*p as u16),
            Some(v) => return fail(line, format!("`udp.send`'s `from` is a port the program listens on, got {}", v.repr())),
        },
        Some(v) => return fail(line, format!("`udp.send` expects options as a map, got {}", v.type_name())),
    };
    let val = args.get(2).cloned().unwrap_or(Value::Nil);
    with_payload(&val, "udp.send", line, |data| send_from(it, from, &host, port, data, "udp.send", line))?
}

/// `udp.reply(packet, data)`: back to where the packet came from, from the
/// port it came to.
fn reply(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let bad = || fail(line, "`udp.reply` takes a packet that `udp.listen` gave, then what to send".to_string());
    let Some(Value::Map(p)) = args.first() else { return bad() };
    let fast = if let (Some((kf, Value::Map(from_m))), Some((kp, Value::Int(port_v)))) = (p.get_index(1), p.get_index(2)) {
        if kf.is("from") && kp.is("port") {
            if let (Some((kh, Value::Str(host) | Value::Css(host))), Some((kpt, Value::Int(to_v)))) = (from_m.get_index(0), from_m.get_index(1)) {
                if kh.is("host") && kpt.is("port") {
                    Some((*port_v as u16, host.as_ref(), *to_v as u16))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let (port, host_str, to) = match fast {
        Some(v) => v,
        None => {
            let (Some(Value::Int(port)), Some(Value::Map(from))) = (p.get("port"), p.get("from")) else { return bad() };
            let (Some(Value::Str(host) | Value::Css(host)), Some(Value::Int(to))) = (from.get("host"), from.get("port")) else { return bad() };
            (*port as u16, host.as_ref(), *to as u16)
        }
    };
    // A packet the program was handed, unchanged where it says who sent it: back to that sender,
    // whatever its file was confirmed for. Any other map is judged by its host, as `udp.send` is
    // (FEEDBACK83.md, Q-1300, found in review 2; branch feedback82-85).
    let marked = crate::confirm::held()
        && matches!(p.get("mark"), Some(Value::Str(m)) if host_str.parse::<std::net::IpAddr>().is_ok_and(|ip| crate::confirm::udp_marked(port, &SocketAddr::new(ip, to), m)));
    let fname = if marked { "udp.reply.marked" } else { "udp.reply" };
    let val = args.get(1).unwrap_or(&Value::Nil);
    with_payload(val, "udp.reply", line, |data| send_from(it, Some(port), host_str, to, data, fname, line))?
}

#[cfg(test)]
mod tests {
    use super::*;

    // FEEDBACK49.md, Q-604: a queue counted packets, not bytes, and a full one let one sender
    // push out the others.
    #[test]
    fn a_queue_is_held_to_its_bytes_and_one_sender_cannot_push_out_the_rest() {
        let p = |from: &str, n: usize| Packet { data: vec![1; n], from: from.parse().unwrap(), at: 0 };
        let mut q = Queue::default();
        // Bytes: ten packets of 100 in 500 bytes keep the last five.
        let dropped: u64 = (0..10).map(|_| q.admit(p("10.0.0.1:1", 100), 1000, 500)).sum();
        assert_eq!((dropped, q.packets.len(), q.bytes), (5, 5, 500));
        // One sender alone: its oldest go, as before.
        assert_eq!(q.admit(p("10.0.0.1:1", 100), 1000, 500), 1);
        // Another arrives: room is made for it from the first one's oldest.
        assert_eq!(q.admit(p("10.0.0.2:9", 100), 1000, 500), 1);
        assert_eq!(q.from.len(), 2);
        // The first, holding more than half, now has its new packets dropped, and the
        // second's stay.
        for _ in 0..20 {
            assert_eq!(q.admit(p("10.0.0.1:2", 100), 1000, 500), 1);
        }
        assert_eq!(q.from[&"10.0.0.2".parse::<std::net::IpAddr>().unwrap()], 100);
        // The second still gets in, and the packet limit counts as the byte limit does.
        assert_eq!(q.admit(p("10.0.0.2:9", 100), 1000, 500), 1);
        assert_eq!(q.from[&"10.0.0.2".parse::<std::net::IpAddr>().unwrap()], 200);
        let mut few = Queue::default();
        let dropped: u64 = (0..5).map(|_| few.admit(p("10.0.0.1:1", 1), 3, 1 << 20)).sum();
        assert_eq!((dropped, few.packets.len()), (2, 3));
        // Taken out, the counts follow, and a sender with none left is forgotten.
        let all = q.packets.len();
        assert_eq!(q.take(all).len(), all);
        assert_eq!((q.bytes, q.from.len()), (0, 0));
        // An empty packet is let in, and a packet larger than the whole limit empties the queue
        // for it.
        assert_eq!(q.admit(p("10.0.0.3:1", 0), 1000, 500), 0);
        assert_eq!(q.admit(p("10.0.0.3:1", 600), 1000, 500), 1);
        assert_eq!(q.packets.len(), 1);
    }

    /// Senders within one IPv6 /64 are one sender for a queue's shares, so rotating addresses does
    /// not get round the rule; another /64, and an IPv4 address in IPv6, are others; IPv4 is by
    /// address (FEEDBACK75.md, Q-1094's review; branch feedback75)
    #[test]
    fn senders_in_one_ipv6_64_are_one() {
        let p = |from: &str| Packet { data: vec![], from: from.parse().unwrap(), at: 0 };
        let mut q = Queue::default();
        // Ten addresses of one /64 fill a queue of ten; one of another /64 still gets in, and the
        // eleventh of the first /64 holding them all is held back.
        for i in 0..10 {
            assert_eq!(q.admit(p(&format!("[2001:db8:1:2::{:x}]:9", i + 1)), 10, 1 << 20), 0);
        }
        assert_eq!(q.from.len(), 1);
        assert_eq!(q.admit(p("[2001:db8:1:3::1]:9"), 10, 1 << 20), 1);
        assert_eq!(q.from.len(), 2);
        assert_eq!(q.admit(p("[2001:db8:1:2::ff]:9"), 10, 1 << 20), 1);
        assert_eq!(q.packets.len(), 10);
        // IPv4 in IPv6 is that IPv4 address; IPv4 is by address.
        assert_eq!(sender("::ffff:10.0.0.1".parse().unwrap()), "10.0.0.1".parse::<std::net::IpAddr>().unwrap());
        assert_ne!(sender("10.0.0.1".parse().unwrap()), sender("10.0.0.2".parse().unwrap()));
        assert_eq!(sender("2001:db8:1:2:aaaa::1".parse().unwrap()), sender("2001:db8:1:2:bbbb::2".parse().unwrap()));
    }

    #[test]
    fn batches_round_trip() {
        let batch = vec![
            Packet { data: b"hello".to_vec(), from: "127.0.0.1:5000".parse().unwrap(), at: 7 },
            Packet { data: vec![], from: "[::1]:6000".parse().unwrap(), at: 8 },
            Packet { data: vec![0, 255, 10], from: "10.1.2.3:1".parse().unwrap(), at: u64::MAX },
        ];
        let back = decode(&encode(&batch)).unwrap();
        assert_eq!(back.len(), 3);
        for (a, b) in batch.iter().zip(&back) {
            assert_eq!((&a.data, a.from, a.at), (&b.data, b.from, b.at));
        }
        assert!(decode(&encode(&batch)[..10]).is_none());
    }

    #[test]
    fn direct_reply_text_detects_wildcard_let_reply() {
        let mut it = crate::Interp::new(".");
        let f = it
            .load_source(
                "(pkt) => {\n    let _ = udp.reply(pkt, pkt.text)\n}\n",
                "t.qwe",
            )
            .unwrap();
        assert!(matches!(direct_reply_kind(&f), Some(DirectReply::Text)));
    }
}
