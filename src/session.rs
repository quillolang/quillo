//! Cookies and sessions.
//!
//! ```text
//! set_cookie("theme", "dark", { max_age: "1y" })   // HttpOnly, SameSite=Lax, Path=/
//! delete_cookie("theme")
//! set_session({ user: user.id })                   // signed; 30 days unless { max_age }
//! session().user                                   // {} when there is none
//! end_session()
//! ```
//!
//! A session is a map kept in a cookie, signed (HMAC-SHA256) with the
//! `QUILLO_SECRET` environment variable, so the browser can read it but not
//! change it. Keep secrets out of it, and keep it small (cookies hold about
//! 4 KB): an id, with the rest in the database. The signature covers the
//! expiry, the tenant and the mount point, so a session from one tenant or
//! program is no session in another, and an old cookie is no session after
//! its time.
//!
//! Cookies are `Secure`, except in development (`--watch`) and in a desktop
//! app's window, which are served over plain HTTP on this machine. (The
//! request's host cannot tell: behind a proxy, every request is to
//! 127.0.0.1.) A `Secure` session cookie for the whole site is named
//! `__Host-quillo_session`, which browsers only take from this very host,
//! over HTTPS: a sibling subdomain (another tenant's) cannot plant one. A
//! program mounted under a path has its own, with the path in its name
//! (`__Host-shop.quillo_session`); under `--base` it is `quillo_session`
//! with the program's path. Two session cookies that are both valid here are
//! no session.

use crate::crypto::{b64url, hmac_sha256, unb64url};
use crate::interp::{fail, Ctrl, Interp};
use crate::value::*;
use std::sync::{Arc, OnceLock};

type R = Result<Value, Ctrl>;

pub const COOKIE: &str = "quillo_session";
/// The session cookie's name when it is `Secure` with `Path=/`.
pub const HOST_COOKIE: &str = "__Host-quillo_session";

/// Served over plain HTTP on purpose (`--watch`, desktop apps): cookies
/// are not `Secure`.
pub static PLAIN_HTTP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `--plain-http`: the site is served over plain HTTP on purpose, on a
/// network it trusts (a factory's kiosks at http://10.0.0.5:8080), so its
/// cookies are not `Secure`, which browsers would drop there (FEEDBACK13.md,
/// Q-089; branch feedback13-fixes).
pub static PLAIN_HTTP_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether the warning that browsers drop a `Secure` cookie sent over plain
/// HTTP has been given (once a process).
static WARNED_PLAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Browsers keep cookies up to about 4096 bytes, name and attributes included.
const MAX_COOKIE: usize = 3900;
const DEFAULT_AGE: u64 = 30 * 86400;

pub const BUILTINS: &[(&str, BuiltinFn)] = &[
    ("set_cookie", set_cookie),
    ("delete_cookie", delete_cookie),
    ("session", session),
    ("cookie", cookie),
    ("set_session", set_session),
    ("end_session", end_session),
];

/// The signing key, from `QUILLO_SECRET`; without it a random one, so
/// sessions end when the server restarts (and are not shared by servers).
fn key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        let secret = match std::env::var("QUILLO_SECRET") {
            Ok(s) if !s.is_empty() => s.into_bytes(),
            _ => {
                eprintln!("quillo: QUILLO_SECRET is not set; sessions use a random key and end when the server stops");
                crate::crypto::secret_bytes(32)
            }
        };
        hmac_sha256(&secret, b"quillo session")
    })
}

/// The session key itself, for what is derived from it alone: the VAPID key of
/// `notification.send`, the same wherever sessions are (FEEDBACK67.md, Q-956; branch pwa).
pub(crate) fn signing_key() -> &'static [u8; 32] {
    key()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What a signature binds a session to besides its contents.
fn context(it: &mut Interp) -> String {
    let tenant = it.tenant();
    format!("{}\0{}", it.base, tenant.as_deref().unwrap_or(""))
}

fn sign(ctx: &str, payload: &str) -> String {
    let mut msg = Vec::with_capacity(ctx.len() + payload.len() + 1);
    msg.extend_from_slice(ctx.as_bytes());
    msg.push(0);
    msg.extend_from_slice(payload.as_bytes());
    b64url(&hmac_sha256(key(), &msg))
}

/// The session in a cookie value, and its hidden id, if it is signed for here and current; and
/// when it ends, where the program gave it a `max_age` (FEEDBACK56.md, Q-859; branch feedback56).
fn open(ctx: &str, cookie: &str) -> Option<(Value, Option<String>, Option<u64>)> {
    open_until(ctx, cookie).map(|(d, id, given, _)| (d, id, given))
}

/// `open`, with when the session ends whether or not the program gave it a `max_age`.
fn open_until(ctx: &str, cookie: &str) -> Option<(Value, Option<String>, Option<u64>, u64)> {
    let (payload, sig) = cookie.split_once('.')?;
    if !crate::crypto::same(sign(ctx, payload).as_bytes(), sig.as_bytes()) {
        return None;
    }
    // At most as deep as every reader takes (FEEDBACK55.md, Q-875's second review; branch feedback55).
    let j: serde_json::Value = crate::value::json_value(&unb64url(payload)?).ok()?;
    let ends = j.get("e")?.as_u64()?;
    if ends <= now() {
        return None;
    }
    // Decimals and ints past 2^53 come back as they went, as an island's do, not as text
    // that `+` would join (FEEDBACK30.md, Q-374; branch feedback27-35-fixes).
    Some((crate::interp::from_island_json(j.get("d")?), j.get("i").and_then(|i| i.as_str()).map(str::to_string), j.get("a").is_some().then_some(ends), ends))
}

/// The session the request came with, and its hidden id. One valid among others is the session;
/// two are none, since one of them was planted (by a sibling subdomain, say).
fn arrived(it: &mut Interp) -> Option<(Value, Option<String>)> {
    arrived_whole(it).map(|(d, id, _)| (d, id))
}

/// `arrived`, with when the session ends where the program gave it a `max_age`.
fn arrived_whole(it: &mut Interp) -> Option<(Value, Option<String>, Option<u64>)> {
    let ctx = context(it);
    let mut valid: Vec<(Value, Option<String>, Option<u64>)> = cookies(it).iter().filter_map(|v| open(&ctx, v)).collect();
    if valid.len() == 1 {
        valid.pop()
    } else {
        None
    }
}

/// When the session ends, in seconds since 1970, where the program gave it a `max_age`: one set
/// in this request, or the one the request came with. None for a session of the default 30 days
/// or none at all (FEEDBACK56.md, Q-859, found in review; branch feedback56).
pub(crate) fn given_life(it: &mut Interp) -> Option<u64> {
    match it.session_ends {
        Some(ends) => ends,
        None => arrived_whole(it).and_then(|(_, _, ends)| ends),
    }
}

/// What a session says of who the visitor is, for an `Idempotency-Key`'s owners: its hidden id,
/// which stays from the first `set_session` to `end_session`, whatever else it comes to hold. One
/// with no id (from before there were ids, or too full for one) says `user`, when that is a name,
/// and else the session itself: a false refusal is fine where `nobody` would be anyone.
fn owner_in(id: Option<&str>, data: &Value) -> Option<String> {
    if let Some(id) = id {
        return Some(format!("id {}", id));
    }
    let Value::Map(m) = data else { return None };
    match m.get("user") {
        _ if m.is_empty() => None,
        Some(u @ (Value::Str(_) | Value::Css(_) | Value::Int(_))) => Some(format!("user {}", u.display())),
        _ => Some(format!("session {}", crate::interp::island_json(data))),
    }
}

/// That, of the session the request came with.
pub(crate) fn arrived_owner(it: &mut Interp) -> Option<String> {
    arrived(it).and_then(|(data, id)| owner_in(id.as_deref(), &data))
}

/// That, of the session as it is now, which the answer's cookie will carry.
pub(crate) fn current_owner(it: &mut Interp) -> Option<String> {
    match (&it.session_id, &it.session) {
        (None, _) => arrived_owner(it),
        (Some(id), Some(data)) => owner_in(id.as_deref(), data),
        (Some(id), None) => id.as_deref().map(|id| format!("id {}", id)),
    }
}

/// `session().user` of the session the request came with, for rows from before owners.
pub(crate) fn old_user(it: &mut Interp) -> Option<Value> {
    match arrived(it) {
        Some((Value::Map(m), _)) => m.get("user").filter(|u| !matches!(u, Value::Nil)).cloned(),
        _ => None,
    }
}

/// The id `set_session` writes: the session's own, kept, or a new one for a session new in this
/// request. `session()` never shows it. It is not made anew at sign-in, from no `user` to one, as
/// a session's id usually should be: this one is no credential, the cookie's signature is, and
/// the owners kept at the end of the work already cover a work that signs in. From one `user` to
/// another it is (see `set_session`): Bob on Alice's browser is not Alice (FEEDBACK55.md, Q-887;
/// branch feedback55).
fn session_id(it: &mut Interp) -> Arc<str> {
    if let Some(Some(id)) = &it.session_id {
        return id.clone();
    }
    let id = if it.session_id.is_none() { arrived(it).and_then(|(_, id)| id) } else { None };
    let id: Arc<str> = id.unwrap_or_else(|| crate::service::new_id(32)).into();
    it.session_id = Some(Some(id.clone()));
    id
}

/// `payload`, signed with the session key for `purpose`: something the
/// server gave out and takes back, with no one able to change it between
/// (a page's ticket to join channels; see `wt`). Servers sharing
/// `QUILLO_SECRET` take each other's.
pub fn seal(purpose: &str, payload: &str) -> String {
    let body = b64url(payload.as_bytes());
    format!("{}.{}", body, sign(purpose, &body))
}

/// What `seal` signed, if `token` is unchanged.
pub fn unseal(purpose: &str, token: &str) -> Option<String> {
    let (body, sig) = token.split_once('.')?;
    if !crate::crypto::same(sign(purpose, body).as_bytes(), sig.as_bytes()) {
        return None;
    }
    String::from_utf8(unb64url(body)?).ok()
}

/// `text` signed with the session key for `purpose`, alone: what an MCP token is kept as, so that
/// no one who reads the table can use what is in it, and a token is good for as long as the key
/// that signs sessions is the same: without `QUILLO_SECRET`, until the server stops, as a session
/// is (FEEDBACK56.md, Q-859; branch feedback56).
pub(crate) fn digest(purpose: &str, text: &str) -> String {
    sign(purpose, text)
}

/// Where a session is good, as its signature binds it (`context`): the mount point and the
/// tenant, as JSON text, for what is kept of a session elsewhere (an MCP token; FEEDBACK56.md,
/// Q-859; branch feedback56).
pub(crate) fn place(it: &mut Interp) -> String {
    let tenant = it.tenant();
    serde_json::json!([it.base, tenant.as_deref()]).to_string()
}

/// The session the request came with, when someone is signed in to it (its `user` is set, as
/// a program names its caller), with who it is as `current_owner` says it (FEEDBACK56.md, Q-859;
/// branch feedback56).
pub(crate) fn signed_in(it: &mut Interp) -> Option<(Value, String)> {
    let (data, id) = arrived(it)?;
    let Value::Map(m) = &data else { return None };
    if matches!(m.get("user"), None | Some(Value::Nil)) {
        return None;
    }
    let owner = owner_in(id.as_deref(), &data)?;
    Some((data, owner))
}

/// The session a call is made in when it did not come with a cookie (an MCP token's): `data`,
/// and its hidden id when `owner` names one, so that `session()`, `set_session` and the owners
/// of an `Idempotency-Key` go by it (FEEDBACK56.md, Q-859; branch feedback56).
pub(crate) fn take_on(it: &mut Interp, data: Value, owner: &str) {
    it.session = Some(data);
    it.session_id = Some(owner.strip_prefix("id ").map(Arc::from));
}

/// The request's session, as `session()` gives it.
pub fn current(it: &mut Interp) -> Value {
    session(it, Vec::new(), 0).unwrap_or_else(|_| Value::map(Map::new()))
}

fn header(it: &mut Interp, name: &str) -> Option<String> {
    let Some(Value::Map(req)) = it.request_value() else { return None };
    let Some(Value::Map(h)) = req.get("headers") else { return None };
    h.get(name).map(|v| v.display())
}

/// Whether `name` is kept for Quillo's own cookies, as `/_quillo/` is for its paths: `quillo_` first
/// (`quillo_session`, `quillo_tag`, `quillo_launch`), after `__Host-` or `__Secure-`, or after a
/// mounted program's `name.` (`__Host-shop.quillo_session`), in any case. `set_cookie(n, v)` with a
/// visitor's `n` set the session cookie to a value no one signed: a link signed out whoever
/// followed it, and a program's own cookie of that name ended its sessions with no word
/// (FEEDBACK110.md, Q-1735, the user's decision of 2026-12-07: every Quillo name; branch
/// feedback110).
pub(crate) fn quillos_cookie(name: &str) -> bool {
    // Bytes compared in place, in any case: lower-cased into a new text first, a route setting a
    // cookie took 220 more instructions a request (0.36%).
    fn strip<'a>(b: &'a [u8], p: &[u8]) -> Option<&'a [u8]> {
        (b.len() >= p.len() && b[..p.len()].eq_ignore_ascii_case(p)).then(|| &b[p.len()..])
    }
    let b = name.as_bytes();
    let n = strip(b, b"__host-").or_else(|| strip(b, b"__secure-")).unwrap_or(b);
    let at = |i: usize| n.len() >= i + 7 && n[i..i + 7].eq_ignore_ascii_case(b"quillo_");
    at(0) || n.iter().enumerate().any(|(i, &c)| c == b'.' && at(i + 1))
}

/// What `f` says of a name `quillos_cookie` keeps.
pub(crate) fn quillos_cookie_refused(f: &str, name: &str) -> String {
    format!(
        "`{}` cannot write the cookie `{}`: names that begin with `quillo_` are Quillo's own; the session is `set_session` and `end_session`'s, and a cookie of the program's takes another name",
        f,
        name.escape_debug()
    )
}

fn token_ok(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Cookie values are percent-encoded where needed (and decoded when read).
fn encode(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        match b {
            b'!' | b'#'..=b'+' | b'-'..=b':' | b'<'..=b'[' | b']'..=b'~' if b != b'%' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// The options `set_cookie` takes; `delete_cookie` takes them but `max_age`, a deletion's being 0
/// (FEEDBACK55.md, Q-712; branch feedback55).
const OPTIONS: &[&str] = &["max_age", "path", "domain", "http_only", "secure", "same_site"];

/// What is said of an option `f` does not take: the name to write for Express's and the
/// browser's spellings (`sameSite`, `httpOnly`, `Max-Age`), else the options it takes, where it
/// was let go, and `sameSite: "Strict"` left the cookie `Lax` (FEEDBACK55.md, Q-712; branch
/// feedback55).
fn unknown_option(f: &str, k: &str) -> String {
    let bare = |s: &str| s.chars().filter(|c| *c != '_' && *c != '-').collect::<String>().to_ascii_lowercase();
    if let Some(known) = OPTIONS.iter().find(|o| bare(o) == bare(k)) {
        if *known == "max_age" && f == "delete_cookie" {
            return format!("`delete_cookie` has no option `{}` but 0: a deleted cookie's age is 0", k);
        }
        return format!("`{}` has no option `{}`: write it `{}`", f, k, known);
    }
    let taken = if f == "delete_cookie" { "`path`, `domain`, `http_only`, `secure` and `same_site`" } else { "`max_age`, `path`, `domain`, `http_only`, `secure` and `same_site`" };
    let hint = if k.eq_ignore_ascii_case("expires") && f != "delete_cookie" { " (`max_age` is how long it lasts, as seconds or a duration like \"30d\")" } else { "" };
    format!("`{}` has no option `{}`: it takes {}{}", f, k, taken, hint)
}

/// What `f` (`set_cookie`, `delete_cookie`) says of option `k`, if it does not take it: when it
/// runs, and in `quillo check` for one written out (FEEDBACK55.md, Q-712; branch feedback55).
/// `zero`: its value is 0 or null, which a deletion's `max_age` may be, as it is that anyway.
pub(crate) fn option_refused(f: &str, k: &str, zero: bool) -> Option<String> {
    (!OPTIONS.contains(&k) || (f == "delete_cookie" && k == "max_age" && !zero)).then(|| unknown_option(f, k))
}

/// The prefix a cookie's name has, which browsers hold it to (any case, as they read it): None,
/// `__Secure-` or `__Host-` (FEEDBACK55.md, Q-713; branch feedback55).
fn prefix(name: &str) -> Option<&'static str> {
    ["__Host-", "__Secure-"].into_iter().find(|p| name.get(..p.len()).is_some_and(|n| n.eq_ignore_ascii_case(p)))
}

/// The `Set-Cookie` line, with the defaults and whatever `opts` changes.
fn cookie_line(it: &mut Interp, name: &str, value: &str, age: Option<u64>, opts: Option<&Map>, f: &str, line: u32) -> Result<String, Ctrl> {
    if let Some(why) = opts.and_then(|m| m.iter().find_map(|(k, v)| option_refused(f, k, matches!(v, Value::Int(0) | Value::Nil)))) {
        return fail(line, why);
    }
    let opt = |k: &str| opts.and_then(|m| m.get(k)).filter(|v| !matches!(v, Value::Nil)).cloned();
    // A prefixed cookie that breaks its prefix's rules is dropped by the browser, and was sent so:
    // a `__Host-` one with a path but `/`, or a domain, and either without `Secure` (FEEDBACK55.md,
    // Q-713; branch feedback55).
    let prefixed = prefix(name);
    if let Some(p) = prefixed {
        if opt("secure").is_some_and(|v| !v.truthy()) {
            return fail(line, format!("`{}`: a `{}` cookie is `Secure`, as browsers take it no other way; leave `secure` out", f, p));
        }
        if p == "__Host-" && opt("domain").is_some() {
            return fail(line, format!("`{}`: a `__Host-` cookie has no domain, as browsers take it only from the host that sets it; leave `domain` out", f));
        }
        if p == "__Host-" && opt("path").is_some_and(|v| !matches!(v, Value::Str(p) | Value::Css(p) if &*p == "/")) {
            return fail(line, format!("`{}`: a `__Host-` cookie's path is /, as browsers take it no other way, got {}", f, opt("path").map_or(String::new(), |v| v.repr())));
        }
    }
    // What is wrong with a path, said: "starts with /" was said of `/a b` (FEEDBACK55.md, Q-726;
    // branch feedback55).
    let path = match opt("path") {
        Some(Value::Str(p) | Value::Css(p)) if !p.starts_with('/') => return fail(line, format!("`{}`'s path starts with /, got {}", f, Value::Str(p).repr())),
        // Visible characters only: a line break would start another header.
        Some(Value::Str(p) | Value::Css(p)) if p.bytes().all(|b| (b'!'..=b'~').contains(&b) && b != b';') => p.to_string(),
        Some(v @ (Value::Str(_) | Value::Css(_))) => {
            return fail(line, format!("`{}`'s path cannot hold a space, a `;`, a control character or a letter past ASCII (percent-encode them), got {}", f, v.repr()))
        }
        Some(v) => return fail(line, format!("`{}`'s path is a str that starts with /, got {}", f, v.type_name())),
        None if it.base.is_empty() || prefixed == Some("__Host-") => "/".into(),
        None => it.base.clone(),
    };
    let pair = format!("{}={}", name, encode(value));
    // As `set_session`'s: a browser drops a cookie larger than about 4 KB with its attributes, and
    // nothing said so (FEEDBACK55.md, Q-726; branch feedback55).
    if f == "set_cookie" && pair.len() > MAX_COOKIE {
        return fail(
            line,
            format!("`{}`: the cookie `{}` is {} bytes as sent (its value percent-encoded), more than a browser keeps with its attributes ({}); keep an id in it and the rest in the database", f, name, pair.len(), MAX_COOKIE),
        );
    }
    let mut s = format!("{}; Path={}", pair, path);
    if let Some(d) = opt("domain") {
        match d {
            Value::Str(d) | Value::Css(d) if !d.is_empty() && d.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') => {
                s.push_str("; Domain=");
                s.push_str(&d);
            }
            v => return fail(line, format!("`{}`'s domain is a host name, got {}", f, v.repr())),
        }
    }
    let age = match opt("max_age") {
        Some(v) => match crate::builtins::duration_seconds(&v) {
            Some(n) => Some(n),
            None => return fail(line, format!("`{}`'s max_age is seconds or a duration like \"30d\", got {}", f, v.repr())),
        },
        None => age,
    };
    if let Some(a) = age {
        s.push_str(&format!("; Max-Age={}", a));
    }
    if opt("http_only").map_or(true, |v| v.truthy()) {
        s.push_str("; HttpOnly");
    }
    let same_site = match opt("same_site") {
        None => "Lax".to_string(),
        Some(Value::Str(v) | Value::Css(v)) => match v.to_ascii_lowercase().as_str() {
            "lax" => "Lax".into(),
            "strict" => "Strict".into(),
            "none" => "None".into(),
            _ => return fail(line, format!("`{}`'s same_site is \"Lax\", \"Strict\" or \"None\", got {:?}", f, &*v)),
        },
        Some(v) => return fail(line, format!("`{}`'s same_site is a str, got {}", f, v.type_name())),
    };
    // SameSite=None is only kept by browsers on Secure cookies.
    let plain = PLAIN_HTTP.load(std::sync::atomic::Ordering::Relaxed);
    // A deletion carries nothing to keep from a plain connection, and one marked `Secure` is
    // dropped by a browser there: a cookie set with `secure: false` could never be taken away.
    // It is `Secure` where the request came over HTTPS, or the name needs it (FEEDBACK34.md,
    // Q-425; branch feedback27-35-fixes).
    let default_secure = if f == "delete_cookie" { came_over_https(it) } else { !plain };
    // A prefixed name is `Secure` under `--watch` too, where it went without (FEEDBACK55.md,
    // Q-713; branch feedback55).
    let secure = prefixed.is_some() || same_site == "None" || opt("secure").map_or(default_secure, |v| v.truthy());
    if secure {
        s.push_str("; Secure");
        warn_if_dropped(it, name);
    }
    s.push_str("; SameSite=");
    s.push_str(&same_site);
    Ok(s)
}

/// A `Secure` cookie on a request that came straight from another machine
/// over plain HTTP (no proxy here, no `x-forwarded-proto: https`, a host that
/// is not this machine's) is dropped by the browser: signing in there never
/// sticks, and nothing else would say so. Said once (FEEDBACK13.md, Q-089;
/// branch feedback13-fixes).
/// Whether the request came over HTTPS, as far as this server can tell: a proxy `--trust-proxy`
/// names says so, or under `quillo fcgi` the web server, by the rule a form's gate reads the scheme
/// by (`server::scheme_by`). Anyone's header was believed, where the gate believed only such a
/// proxy's (FEEDBACK70.md, Q-986, Q-987; branch security).
pub(crate) fn came_over_https(it: &mut Interp) -> bool {
    let Some(Value::Map(req)) = it.request_value() else { return false };
    https_by(&req)
}

/// `came_over_https` of the request map, its headers and address read in place: nothing is made
/// (FEEDBACK70.md, Q-986, review; branch security).
fn https_by(req: &Map) -> bool {
    if text_of(req.get("scheme")) == Some("https") {
        return true;
    }
    let Some(Value::Map(h)) = req.get("headers") else { return false };
    crate::server::scheme_by(|name| text_of(h.get(name)), text_of(req.get("ip")).unwrap_or("")) == Some("https")
}

/// A value of the request map as the text it is.
fn text_of(v: Option<&Value>) -> Option<&str> {
    match v {
        Some(Value::Str(s) | Value::Css(s)) => Some(s),
        _ => None,
    }
}

fn warn_if_dropped(it: &mut Interp, cookie: &str) {
    if WARNED_PLAIN.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    // Read in place: behind a proxy every `Secure` cookie comes this way until the line is said,
    // which there it never is (FEEDBACK70.md, Q-986, review; branch security).
    let Some(Value::Map(req)) = it.request_value() else { return };
    let Some(Value::Map(h)) = req.get("headers") else { return };
    let ip = text_of(req.get("ip")).unwrap_or("");
    let host = text_of(h.get("host")).unwrap_or("");
    let name = host.rsplit_once(':').filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(h, _)| h);
    let local = |h: &str| h == "localhost" || h.ends_with(".localhost") || h.starts_with("127.") || h == "::1" || h == "[::1]";
    if ip.is_empty() || local(ip) || local(name) {
        return;
    }
    // Anyone's word that it came over HTTPS keeps this quiet, believed or not, by its last item as
    // the gate reads it: where no proxy `--trust-proxy` names sent it, reading it as
    // `came_over_https` does says once which address to name (FEEDBACK70.md, Q-986; branch
    // security).
    if text_of(req.get("scheme")) == Some("https")
        || crate::server::forwarded_scheme(text_of(h.get("x-forwarded-proto")).unwrap_or("")) == Some("https")
    {
        https_by(&req);
        return;
    }
    if !WARNED_PLAIN.swap(true, std::sync::atomic::Ordering::Relaxed) {
        // A proxy's word counts from one `--trust-proxy` names (FEEDBACK70.md, Q-986, review;
        // branch security).
        eprintln!(
            "quillo: warning: the Secure cookie `{}` was sent to http://{} over plain HTTP, which browsers drop{}. \
             Serve the site over HTTPS (a proxy with TLS in front, named with --trust-proxy, sending x-forwarded-proto: https), or run with --plain-http on a network you trust",
            cookie,
            host,
            if is_session_cookie(cookie) { ": sessions will not stick there" } else { "" }
        );
    }
}

/// Queues the cookie for the response, replacing one queued under its name, path and domain,
/// which a browser keeps it by: `/old`'s deletion and `/`'s cookie were one, and the first not
/// sent (FEEDBACK55.md, Q-714; branch feedback55).
fn queue(it: &mut Interp, line: String) {
    let key = cookie_key(&line);
    let key = (key.0.to_string(), key.1.to_string(), key.2);
    it.set_cookies.retain(|c| {
        let (n, p, d) = cookie_key(c);
        (n, p, d.as_str()) != (key.0.as_str(), key.1.as_str(), key.2.as_str())
    });
    it.set_cookies.push(line);
}

/// What a `parallel` function queued, taken by the request it ran for (the functions in their
/// order): its cookies, each replacing one of its name, path and domain as `queue` does, and the
/// session, when it set one or the request has not read it yet (FEEDBACK55.md, Q-796; branch
/// feedback55).
pub(crate) fn take_back(it: &mut Interp, cookies: Vec<String>, session: Option<Value>, session_id: Option<Option<Arc<str>>>) {
    let name = cookie_name(it);
    let mut set = false;
    for c in cookies {
        set |= cookie_key(&c).0 == name.as_ref();
        queue(it, c);
    }
    if session.is_some() && (set || it.session.is_none()) {
        it.session = session;
    }
    // The hidden id of a session it set or ended, which names it for Quillo's service worker
    // (FEEDBACK67.md, B.2, second review; branch pwa).
    if set {
        it.session_id = session_id;
    }
}

/// A `Set-Cookie` line's name, path and domain (lower case, without a leading `.`), which a
/// browser keeps it by (FEEDBACK55.md, Q-714; branch feedback55).
fn cookie_key(line: &str) -> (&str, &str, String) {
    let mut parts = line.split("; ");
    let name = parts.next().and_then(|p| p.split_once('=')).map_or("", |(n, _)| n);
    let (mut path, mut domain) = ("", String::new());
    for p in parts {
        if let Some(v) = p.strip_prefix("Path=") {
            path = v;
        } else if let Some(v) = p.strip_prefix("Domain=") {
            domain = v.trim_start_matches('.').to_ascii_lowercase();
        }
    }
    (name, path, domain)
}

fn opts(args: &[Value], i: usize, f: &str, line: u32) -> Result<Option<Map>, Ctrl> {
    match args.get(i) {
        None | Some(Value::Nil) => Ok(None),
        Some(Value::Map(m)) => Ok(Some((**m).clone())),
        Some(v) => fail(line, format!("`{}` expects options as a map, got {}", f, v.type_name())),
    }
}

fn name_arg(args: &[Value], f: &str, line: u32) -> Result<String, Ctrl> {
    match args.first() {
        Some(Value::Str(n) | Value::Css(n)) if quillos_cookie(n) => fail(line, quillos_cookie_refused(f, n)),
        Some(Value::Str(n) | Value::Css(n)) if token_ok(n) => Ok(n.to_string()),
        Some(v) => fail(line, format!("`{}` needs a cookie name of letters, digits and -_.!#$%&'*+^`|~, got {}", f, v.repr())),
        None => fail(line, format!("`{}` needs a cookie name", f)),
    }
}

/// Whether the code of `it` may set `item` of the visitor's (`set_session`, `set_cookie theme`):
/// in the main file's requests, a file taken for some of its names sets only what was confirmed
/// for it, said once where it is not, as what it sets for the whole site is held
/// (`builtins::site_wide`). A kit's component taken for `Badge` called `set_session({ user: { role:
/// "admin" } })`, and every visitor of the page was the main file's admin, `session().user` being
/// the program's word for who someone is (FEEDBACK83.md, Q-1301, found by the review of bc460fd;
/// branch feedback82-85). One look at the hold where none is.
fn visitors(it: &Interp, item: impl FnOnce() -> String) -> bool {
    crate::builtins::site_wide(it, item)
}

/// `set_cookie(name, value, { max_age, path, domain, http_only, secure,
/// same_site })`: sent with the response, whatever the route returns.
fn set_cookie(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let name = name_arg(&args, "set_cookie", line)?;
    if !visitors(it, || format!("set_cookie {}", name)) {
        return Ok(Value::Nil);
    }
    let value = match args.get(1) {
        Some(Value::Str(s) | Value::Css(s)) => s.to_string(),
        Some(Value::Nil) | None => String::new(),
        Some(v) => v.display(),
    };
    let o = opts(&args, 2, "set_cookie", line)?;
    let l = cookie_line(it, &name, &value, None, o.as_ref(), "set_cookie", line)?;
    queue(it, l);
    Ok(Value::Nil)
}

/// `delete_cookie(name, { path, domain })`: the path and domain it was set with.
fn delete_cookie(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let name = name_arg(&args, "delete_cookie", line)?;
    if !visitors(it, || format!("delete_cookie {}", name)) {
        return Ok(Value::Nil);
    }
    let o = opts(&args, 1, "delete_cookie", line)?;
    let l = cookie_line(it, &name, "", Some(0), o.as_ref(), "delete_cookie", line)?;
    queue(it, l);
    Ok(Value::Nil)
}

/// The session cookie's name here: `__Host-` when the cookie is `Secure` and for the whole site,
/// as browsers require of that prefix. A program mounted under a path in this process has the path
/// in the name, `__Host-shop.quillo_session` for `/shop`, with `Path=/`, where it had
/// `quillo_session` with `Path=/shop`, which a sibling subdomain could set with `Domain=` to its own
/// valid session: the visitor signed in as the attacker, or with two sessions, none. Every path of
/// the site is this process's, so `Path=/` sends it nowhere new (FEEDBACK75.md, Q-1077, the
/// coordinator's decision of 2026-11-19: mounts only; branch feedback75). Under `--base` the site's
/// other paths may be other programs' behind the same proxy: every program there keeps
/// `quillo_session` with its own path, as over plain HTTP (`--watch`, a desktop app,
/// `--plain-http`), where a cookie is not `Secure`.
pub(crate) fn cookie_name(it: &Interp) -> std::borrow::Cow<'static, str> {
    if it.base.is_empty() && !PLAIN_HTTP.load(std::sync::atomic::Ordering::Relaxed) {
        HOST_COOKIE.into()
    } else if it.base.is_empty() || PLAIN_HTTP.load(std::sync::atomic::Ordering::Relaxed) || UNDER_BASE.get().is_some() {
        COOKIE.into()
    } else {
        format!("__Host-{}.{}", mount_in_name(&it.base), COOKIE).into()
    }
}

/// Set by `--base`: the site is served under a path behind a proxy (see `cookie_name`).
static UNDER_BASE: OnceLock<String> = OnceLock::new();

/// `--base`: this process serves the site under `base`, behind a proxy that may serve other
/// programs at the site's other paths.
pub fn serving_under(base: &str) {
    let _ = UNDER_BASE.set(base.to_string());
}

/// A mount point as part of a cookie's name, one name for each: its `/`s as `.`, past the first,
/// and a byte a name cannot hold, or a `.` of its own, as `%XX` (`/a/b`: `a.b`, `/a.b`: `a%2Eb`).
fn mount_in_name(base: &str) -> String {
    let mut out = String::with_capacity(base.len());
    for b in base.strip_prefix('/').unwrap_or(base).bytes() {
        match b {
            b'/' => out.push('.'),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Whether `name` is a session cookie's, here or in any program (see `cookie_name`).
pub(crate) fn is_session_cookie(name: &str) -> bool {
    name == COOKIE || name == HOST_COOKIE || name.strip_prefix("__Host-").is_some_and(|n| n.ends_with(".quillo_session"))
}

/// Every value the request has for the session cookie: a program mounted
/// under a path gets its own and its parent's.
pub(crate) fn cookies(it: &mut Interp) -> Vec<String> {
    let name = cookie_name(it);
    let raw = header(it, "cookie").unwrap_or_default();
    // Each, read as `request.cookies` reads one (FEEDBACK55.md, Q-718; branch feedback55).
    raw.split(';').filter_map(crate::server::cookie_pair).filter(|(k, _)| *k == name).map(|(_, v)| v.to_string()).collect()
}

/// Queues the session cookie (empty with age 0: removes it).
pub(crate) fn send_cookie(it: &mut Interp, value: &str, age: Option<u64>, line: u32) -> Result<(), Ctrl> {
    let name = cookie_name(it);
    let l = cookie_line(it, &name, value, age, None, "set_session", line)?;
    queue(it, l);
    Ok(())
}

/// `session()`: the map `set_session` stored, or `{}`.
fn session(it: &mut Interp, _: Vec<Value>, _: u32) -> R {
    it.visitor_read = true;
    // Marked here, not only on the way to the cookie: a second `live` loader of a page, or one
    // after a route that read the session, takes the kept copy, and its run went to every
    // viewer as nobody's (FEEDBACK55.md, Q-876; branch feedback55).
    it.read_request = true;
    if let Some(s) = &it.session {
        return Ok(s.clone());
    }
    // Its name, for a page of the visitor's that Quillo's service worker keeps, and when it ends,
    // from the one reading of the cookie (FEEDBACK67.md, B.2 and its reviews; branch pwa).
    // Not once the request is gone (a waiting part made after the page): what it finds then says
    // nothing of the session the request came with.
    let came = if it.site.offline.is_some() && it.request_value().is_some() {
        let ctx = context(it);
        let mut valid: Vec<(Value, Option<String>, Option<u64>, u64)> = cookies(it).iter().filter_map(|v| open_until(&ctx, v)).collect();
        let came = if valid.len() == 1 { valid.pop() } else { None };
        it.offline_seen = Some(match &came {
            None => (Some("-".to_string()), None),
            Some((d, Some(id), _, ends)) => (Some(tag_of(id, d)), Some(*ends)),
            Some((_, None, _, ends)) => (None, Some(*ends)),
        });
        came.map(|(d, id, _, _)| (d, id))
    } else {
        arrived(it)
    };
    let found = came.map_or_else(|| Value::map(Map::new()), |(d, _)| d);
    it.session = Some(found.clone());
    Ok(found)
}

/// `cookie(name)`: the request's cookie of that name, as `request.cookies`
/// has it, or null (also outside a request). It works in any function the
/// request runs, as `session()` does, so a helper need not be handed
/// `request` by each caller.
fn cookie(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let name = match args.first() {
        Some(Value::Str(s) | Value::Css(s)) => s.clone(),
        other => return fail(line, format!("`cookie` expects a cookie's name, got {}", other.map_or("nothing", |v| v.type_name()))),
    };
    it.visitor_read = true;
    // Not the session: a page that reads it is kept for offline by no one (FEEDBACK67.md, B.2,
    // review; branch pwa).
    it.visitor_other = true;
    let Some(Value::Map(req)) = it.request_value() else { return Ok(Value::Nil) };
    Ok(match req.get("cookies") {
        Some(Value::Map(c)) => c.get(&*name).cloned().unwrap_or(Value::Nil),
        _ => Value::Nil,
    })
}

/// What `set_session` says of a map nested deeper than a request could read back.
#[cold]
fn too_deep() -> String {
    format!("`set_session`'s map nests more than {} deep as it is stored, which no request could read back: keep it flatter, or the rest in the database", crate::value::JSON_NESTING)
}

/// `set_session(map, { max_age })`: replaces the session.
fn set_session(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let data = match args.first() {
        // Trusted CSS in it kept as the text it is: read back from the cookie it is text, and so
        // it is for the rest of this request (FEEDBACK79.md, Q-1250; branch feedback72-81).
        Some(v @ Value::Map(_)) => Value::plain_deep(v).unwrap_or_else(|| v.clone()),
        Some(Value::Nil) if !visitors(it, || "set_session".into()) => return Ok(Value::Nil),
        Some(Value::Nil) => return ended(it, line),
        other => return fail(line, format!("`set_session` expects a map, got {}", other.map_or("nothing", |v| v.type_name()))),
    };
    if !visitors(it, || "set_session".into()) {
        return Ok(Value::Nil);
    }
    let o = opts(&args, 1, "set_session", line)?;
    let given = o.as_ref().and_then(|m| m.get("max_age")).filter(|v| !matches!(v, Value::Nil));
    let age = match given {
        None => DEFAULT_AGE,
        Some(v) => match crate::builtins::duration_seconds(v) {
            Some(n) if n > 0 => n,
            _ => return fail(line, format!("`set_session`'s max_age is seconds or a duration like \"30d\", got {}", v.repr())),
        },
    };
    // Told before its tree is made: one nested 20,000 deep stopped the server as it was built
    // and counted (FEEDBACK114.md, Q-1818; branch feedback114-q1818).
    if data.nests_past(crate::value::JSON_NESTING) {
        return fail(line, too_deep());
    }
    let mut stored = serde_json::json!({ "e": now() + age, "d": crate::interp::island_json(&data) });
    // The program said how long it lasts: an MCP token made from it lasts as long (FEEDBACK56.md,
    // Q-859, found in review; branch feedback56).
    if given.is_some() {
        stored["a"] = serde_json::json!(1);
    }
    // Read back as JSON at most `JSON_NESTING` deep: one deeper was stored, and the next request
    // had no session (FEEDBACK55.md, Q-875's second review; branch feedback55).
    if crate::value::json_value_depth(&stored) > crate::value::JSON_NESTING {
        return fail(line, too_deep());
    }
    let ctx = context(it);
    let seal = |stored: &serde_json::Value| {
        let mut json = Vec::new();
        serde_json::to_writer(&mut json, stored).ok();
        let payload = b64url(&json);
        let signed = sign(&ctx, &payload);
        format!("{}.{}", payload, signed)
    };
    let bare = seal(&stored);
    let user_of = |v: &Value| match v {
        Value::Map(m) => m.get("user").filter(|u| !matches!(u, Value::Nil)).cloned(),
        _ => None,
    };
    let was = it.session.clone().or_else(|| arrived(it).map(|(d, _)| d));
    // Another person on this browser, or no one now, or someone where there was no one: the
    // notifications turned on in the session before stop coming here, as at `end_session`. A cart
    // set between Alice and Bob kept Alice's coming to Bob (FEEDBACK67.md, B.3, and its review;
    // branch pwa).
    let (before, after) = (was.as_ref().and_then(user_of), user_of(&data));
    let same = match (&before, &after) {
        (Some(a), Some(b)) => crate::value::equal(a, b),
        (None, None) => true,
        _ => false,
    };
    if it.site.notification && !same {
        if let Some(o) = current_owner(it) {
            if let Err(why) = crate::push::unbind_sessions(it, &[o]) {
                return fail(line, format!("`set_session`: the notifications of the person before could not be turned off on this device, so the session was not changed: {}", why));
            }
        }
    }
    if let (Some(a), Some(b)) = (before, after) {
        if !crate::value::equal(&a, &b) {
            it.session_id = Some(None);
        }
    }
    stored["i"] = serde_json::json!(&*session_id(it));
    let mut value = seal(&stored);
    // What a program can keep in a session is what it always was: an id that does not fit is left
    // out, and an `Idempotency-Key` goes by what else says who this is (FEEDBACK55.md, Q-887; branch
    // feedback55).
    if value.len() > MAX_COOKIE {
        value = bare;
        it.session_id = Some(None);
    }
    if value.len() > MAX_COOKIE {
        return fail(
            line,
            format!("the session is {} bytes signed, more than a cookie holds ({}); keep an id in it and the rest in the database", value.len(), MAX_COOKIE),
        );
    }
    send_cookie(it, &value, Some(age), line)?;
    // Named for Quillo's service worker beside it, by its hidden id, which a cart or a message in
    // it does not change; none for one too full for an id (FEEDBACK67.md, B.2, review; branch pwa).
    if it.site.offline.is_some() {
        let tag = match &it.session_id {
            Some(Some(id)) => Some(tag_of(id, &data)),
            _ => None,
        };
        tag_cookie(it, tag.as_deref(), age);
    }
    it.session = Some(data);
    it.session_ends = Some(given.map(|_| now() + age));
    Ok(Value::Nil)
}

/// `end_session()`: forgets the session (logging out).
/// Its MCP tokens end with it, first, whenever there are any kept, whether or not the program has
/// its door now (a reload without tools): a logout that could not end them fails, rather than
/// leave them good; one with no table of them never makes one, and never fails for it
/// (FEEDBACK56.md, Q-859, found in review; branch feedback56).
/// The tokens it ends are those made in it for its user, the session the request came with and
/// the one it has now each with its own: its id alone is no one's, as it stays from no user to a
/// user (FEEDBACK56.md, Q-859, second review; branch feedback56).
fn end_session(it: &mut Interp, _: Vec<Value>, line: u32) -> R {
    if !visitors(it, || "end_session".into()) {
        return Ok(Value::Nil);
    }
    ended(it, line)
}

/// The session ended, its tokens and devices' notifications with it (`end_session`).
fn ended(it: &mut Interp, line: u32) -> R {
    let user_in = |d: &Value| match d {
        Value::Map(m) => m.get("user").filter(|u| !matches!(u, Value::Nil)).cloned(),
        _ => None,
    };
    let came = arrived(it);
    let mut sessions: Vec<(String, Option<Value>)> = came.as_ref().and_then(|(d, id)| owner_in(id.as_deref(), d).map(|o| (o, user_in(d)))).into_iter().collect();
    if let Some(o) = current_owner(it) {
        let user = it.session.as_ref().or(came.as_ref().map(|(d, _)| d)).and_then(user_in);
        if !sessions.iter().any(|(k, u)| *k == o && u.as_ref().map(crate::interp::island_json) == user.as_ref().map(crate::interp::island_json)) {
            sessions.push((o, user));
        }
    }
    if let Err(why) = crate::mcp::end_tokens(it, &sessions) {
        // A program with no door now, whose database cannot be asked: nothing says it has any, and
        // its logouts do not wait on that database.
        if it.mcp.is_some() {
            return fail(line, format!("`end_session`: the session's MCP tokens could not be ended, so it was not: {}", why));
        }
    }
    #[cfg(feature = "realtime")]
    {
        let ended_ids: Vec<String> = sessions.iter().map(|(o, _)| o.clone()).collect();
        crate::wt::end_tickets(&ended_ids);
    }
    if it.mcp.is_some() {
        if let Err(why) = crate::mcp::record_ended_sessions(it, &sessions) {
            return fail(line, format!("`end_session`: the session could not be ended at the MCP door: {}", why));
        }
    }
    // Its notifications stop coming to this device, as its tokens end (FEEDBACK67.md, B.3; branch
    // pwa): a sign-out that could not unbind them fails, rather than leave the next person on the
    // device someone else's.
    if it.site.notification {
        let owners: Vec<String> = sessions.iter().map(|(o, _)| o.clone()).collect();
        if let Err(why) = crate::push::unbind_sessions(it, &owners) {
            return fail(line, format!("`end_session`: this device's notifications could not be turned off, so the session was not ended: {}", why));
        }
    }
    send_cookie(it, "", Some(0), line)?;
    if it.site.offline.is_some() {
        tag_cookie(it, None, 0);
    }
    it.session = Some(Value::map(Map::new()));
    it.session_ends = Some(None);
    it.session_id = Some(None);
    Ok(Value::Nil)
}

/// The cookie that names the session for Quillo's service worker, in a program with routes
/// tagged `offline`: `quillo_tag`, readable by the page's scripts, as the worker's gate on a
/// visitor's kept page reads it before showing it. It proves nothing and opens nothing: it only
/// names the session, by a digest of its hidden id (FEEDBACK67.md, B.2, review; branch pwa).
pub const TAG_COOKIE: &str = "quillo_tag";

/// A session, named for the worker: its hidden id and all it holds (canonical JSON, keys sorted),
/// signed with the session key for that purpose alone. Any change to the session is another name,
/// so that its pages kept for offline are dropped: the hidden id stays across a change of person
/// where either side has no `user` (a sign-in in two steps, `{ user: null }`, a cart and then a
/// sign-in, a session keyed by something else), and a page kept for the one would have passed the
/// gate for the other (FEEDBACK67.md, B.2, second review; branch pwa). The name tells nothing of
/// the session, and servers that share `QUILLO_SECRET` say the same.
fn tag_of(id: &str, data: &Value) -> String {
    fn canonical(v: &serde_json::Value, out: &mut String) {
        match v {
            serde_json::Value::Object(m) => {
                let mut ks: Vec<(&String, &serde_json::Value)> = m.iter().collect();
                ks.sort_by(|a, b| a.0.cmp(b.0));
                out.push('{');
                for (i, (k, v)) in ks.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::Value::String(k.clone()).to_string());
                    out.push(':');
                    canonical(v, out);
                }
                out.push('}');
            }
            serde_json::Value::Array(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    canonical(v, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut text = format!("{}\0", id);
    canonical(&crate::interp::island_json(data), &mut text);
    sign("quillo offline tag", &text).chars().take(16).collect()
}

/// The session the browser holds once this answer is sent, named so: `-` for none; none for one
/// with no hidden id (too full for one, or from before ids), whose pages are not kept, and for
/// an answer that neither read the session (`session()`) nor set or ended it.
pub(crate) fn offline_tag(it: &Interp) -> Option<String> {
    match (&it.session_id, &it.session) {
        (Some(Some(id)), Some(data)) => Some(tag_of(id, data)),
        (Some(Some(_)), None) => None,
        (Some(None), Some(Value::Map(m))) if m.is_empty() => Some("-".into()),
        (Some(None), _) => None,
        (None, _) => it.offline_seen.as_ref().and_then(|(t, _)| t.clone()),
    }
}

/// Queues `quillo_tag` for `tag`, living `age` seconds as the session's cookie does, or takes it
/// away (none): its path, `Secure` and `SameSite` as the session's.
fn tag_cookie(it: &mut Interp, tag: Option<&str>, age: u64) {
    let mut o = Map::new();
    o.insert("http_only".into(), Value::Bool(false));
    let age = if tag.is_some() { age } else { 0 };
    if let Ok(l) = cookie_line(it, TAG_COOKIE, tag.unwrap_or(""), Some(age), Some(&o), "set_session", 0) {
        queue(it, l);
    }
}

/// `quillo_tag` set again or taken away, from what is known of the session alone (FEEDBACK67.md,
/// B.2, second review; branch pwa): set where the request has a valid session that `session()`
/// read and the cookie (`had`) does not name it (a session from before the program's offline
/// routes, a cookie lost); taken away only where the request has no valid session (`session()`
/// found none, or there is no session cookie at all). A page that read a cookie, a header or the
/// locale says nothing of the session, and leaves it as it is: it took the cookie away before.
/// Queued cookies go out before this is asked: the line, for the answer's headers.
pub(crate) fn tag_again(it: &mut Interp, had: Option<&str>, session_cookie: bool) -> Option<String> {
    let (want, ends) = match &it.offline_seen {
        Some((Some(t), ends)) if t != "-" => (Some(t.clone()), *ends),
        Some((Some(_), _)) => (None, None),
        Some((None, _)) => return None,
        None if !session_cookie => (None, None),
        None => return None,
    };
    if had == want.as_deref() || (had.is_none() && want.is_none()) {
        return None;
    }
    let mut o = Map::new();
    o.insert("http_only".into(), Value::Bool(false));
    let age = match want {
        Some(_) => ends?.saturating_sub(now()),
        None => 0,
    };
    cookie_line(it, TAG_COOKIE, want.as_deref().unwrap_or(""), Some(age), Some(&o), "set_session", 0).ok()
}


/// Whether the session cookie `req` came with opens (signed for here, not expired), read from the
/// request as sent, the request's map gone: for a page that did not read the session, whose
/// cookie may be one the server no longer takes (its key changed, its time ran out). None where it
/// cannot be told (a program's tenant rule not worked out), and none without a cookie
/// (FEEDBACK67.md, B.2, third review; branch pwa).
pub(crate) fn cookie_opens(it: &mut Interp, req: &crate::server::HttpRequest) -> Option<bool> {
    if it.site.tenant_rule.is_some() && it.tenant.is_none() {
        return None;
    }
    let name = cookie_name(it);
    let values: Vec<&str> = req
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, v)| v.split(';'))
        .filter_map(crate::server::cookie_pair)
        .filter(|(k, _)| *k == name.as_ref())
        .map(|(_, v)| v)
        .collect();
    if values.is_empty() {
        return None;
    }
    let ctx = context(it);
    // Each cookie opened is kept, by a digest of it and its place, until its own end: the key is the
    // process's for its life, so one that opened opens until then. A browser sends the same cookie
    // on each page; its signature checked on each was 24,000 instructions a page (measured).
    thread_local! {
        static OPENED: std::cell::RefCell<std::collections::VecDeque<(u64, u64)>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    }
    let now = now();
    let opens = |v: &str| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&ctx, v).hash(&mut h);
        let key = h.finish();
        if OPENED.with(|o| o.borrow().iter().any(|(k, ends)| *k == key && *ends > now)) {
            return true;
        }
        match open_until(&ctx, v) {
            Some((_, _, _, ends)) => {
                OPENED.with(|o| {
                    let mut o = o.borrow_mut();
                    if o.len() >= 256 {
                        o.pop_front();
                    }
                    o.push_back((key, ends));
                });
                true
            }
            None => false,
        }
    };
    Some(values.iter().filter(|v| opens(v)).count() == 1)
}
