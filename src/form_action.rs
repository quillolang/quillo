//! `<form action={add_note}>`, where `add_note` is a `server fn`: a form that calls it, in a
//! browser that runs no script too (FEEDBACK77.md, Q-1140, decided by the user 2026-12-25; branch
//! no-js).
//!
//! The server writes the form's `action` as this door's address, `/_quillo/form/<name>`, with
//! `method="post"` and `enctype="multipart/form-data"`. The function's parameters are the form's
//! fields of the same name, each made to its parameter's type from its text, as a route's
//! `{ form: ... }` makes them. Its gate is a server fn's: the program's own pages only.
//!
//! - **With no script** the browser posts the form itself. When the function has run, the answer
//!   is a 303 to the page the form was on (its `Referer`), drawn again from the server's data; or
//!   to where the function's `redirect(...)` says. An `err(...)` it returns is a page of its own
//!   with its text; any other answer it gives (`respond`, `reply`) is sent as it is.
//! - **With one** the runtime (`$form`) posts the same fields here, with `x-quillo-form: 1`, so
//!   both ways make the same values of them, and is answered in JSON: `{"ok": true}`,
//!   `{"err": text}` or `{"go": url}`.

use crate::ast::{FnDef, Param, Ty};
use crate::interp::{escape, Ctrl, Interp};
use crate::server::{HttpRequest, HttpResponse};
use crate::value::{lookup, Body, Map, Response, Value};

/// The path under the program's own of the door of server fn `name`.
pub(crate) fn door(name: &str) -> String {
    format!("/_quillo/form/{}", name)
}

/// The header the runtime marks its own posts with. Another site's page cannot send it without the
/// browser asking first, which nothing here answers.
pub(crate) const SCRIPT: &str = "x-quillo-form";

pub(crate) fn by_script(req: &HttpRequest) -> bool {
    req.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case(SCRIPT) && v == "1")
}

fn header<'a>(req: &'a HttpRequest, name: &str) -> Option<&'a str> {
    req.headers.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

/// Whether a page's form may call server fn `name`: the program's, not one kept for services.
pub(crate) fn takes(it: &Interp, name: &str) -> bool {
    !it.is_service && it.server_fns.iter().any(|n| n == name) && !it.fn_callers.contains_key(name)
}

/// `POST /_quillo/form/<name>`.
pub(crate) fn serve(it: &mut Interp, name: &str, req: &HttpRequest, path: &str, qs: &str) -> HttpResponse {
    let name = &*crate::server::percent_decode(name, false);
    let to = Asker { script: by_script(req), back: back(it, req) };
    if req.method != "POST" {
        let mut r = crate::server::plain(405, "method not allowed\n");
        r.headers.push(("allow".into(), "POST".into()));
        return r;
    }
    if crate::server::cross_site(req) {
        return to.said(403, "server fns can only be called from the program's own pages");
    }
    let c = match lookup(&it.globals, name) {
        Some(Value::Func(c)) if takes(it, name) => c,
        // Said alike for one kept for services, as at the call's own door (Q-1086).
        _ => return to.said(404, &format!("no server fn `{}`", name)),
    };
    let ctype = header(req, "content-type").unwrap_or("");
    let boundary = crate::upload::boundary(ctype);
    if boundary.is_none() && crate::server::essence(ctype) != "application/x-www-form-urlencoded" {
        return to.said(415, "a form is sent as multipart/form-data or application/x-www-form-urlencoded");
    }
    let query = Value::map(crate::server::parse_urlencoded(qs));
    let mut reqmap = crate::server::build_request(req, path, &query);
    if let Some(id) = &it.request_id {
        reqmap.insert("id".into(), Value::str(&**id));
    }
    let sent = |k: &str| match reqmap.get(k) {
        Some(Value::Map(m)) => (**m).clone(),
        _ => Map::new(),
    };
    let (form, files) = (sent("form"), sent("files"));
    it.upload_files = Some(std::sync::Arc::new(crate::upload::collect_files(&files)));
    let Some(all) = every_value(&c.def, req, boundary.as_deref()) else {
        return to.said(413, &format!("a form of more than {} parts", crate::upload::MAX_PARTS));
    };
    let mut args = Vec::with_capacity(c.def.params.len());
    for p in &c.def.params {
        let v = match field(p, &form, &files, &all) {
            Ok(None) => {
                args.push(None);
                continue;
            }
            Ok(Some(v)) => v,
            Err(why) => return to.said(400, &why),
        };
        let Some(ty) = &p.ty else {
            args.push(Some(v));
            continue;
        };
        // A list's texts one by one: made as a whole, a list of numbers is only checked.
        let made = match (&v, &ty.elem) {
            (Value::List(items), Some(e)) if ty.names.len() == 1 => {
                let mut out = Vec::with_capacity(items.len());
                let mut end = None;
                for x in items.iter() {
                    match crate::record::make(it, e, x, true) {
                        Ok(Ok(y)) => out.push(y),
                        Ok(Err(why)) => return to.said(400, &format!("each `{}` must be {}{}", p.name, wanted(e), crate::interp::because(&why))),
                        Err(e) => {
                            end = Some(e);
                            break;
                        }
                    }
                }
                end.map_or_else(|| Ok(Ok(Value::list(out))), Err)
            }
            _ => crate::record::make(it, ty, &v, true),
        };
        match made {
            Ok(Ok(x)) => args.push(Some(x)),
            Ok(Err(why)) => return to.said(400, &format!("`{}` must be {}{}", p.name, wanted(ty), crate::interp::because(&why))),
            // The function's own failure, its text to the log (Q-1086).
            Err(e) => {
                let e = if let Ctrl::Error(e) = e { e } else { crate::error::QuilloError::new("it could not be made", c.def.line).into() };
                crate::server::server_fn_failed(&format!("server fn `{}`, making its argument `{}`", name, p.name), &e);
                return to.said(500, &crate::server::rpc_failure(name, &e));
            }
        }
    }
    it.current_request = Some(Value::map(reqmap));
    let res = crate::mcp::call_made(it, &c, args, 0);
    it.current_request = None;
    match res {
        Ok(v) | Err(Ctrl::Return(v)) => match crate::server::for_visitor(v) {
            Value::Response(r) => to.response(&r),
            Value::Err(e, _, _) => to.said(422, &e.display()),
            _ => to.done(),
        },
        Err(Ctrl::Reply(r)) => to.response(&r),
        Err(Ctrl::Error(e)) => {
            crate::server::server_fn_failed(&format!("server fn `{}`", name), &e);
            to.said(500, &crate::server::rpc_failure(name, &e))
        }
    }
}

/// Whether a parameter takes a list: every value sent under its name.
fn takes_list(p: &Param) -> bool {
    p.ty.as_ref().is_some_and(|t| t.names.iter().any(|n| n == "list"))
}

/// Every value the form sent for each parameter that takes a list, in order: a map of a form keeps
/// the last value of a name alone. By `tag[]` too, as at a route (Q-543). `None` past the most
/// parts a form may have, which a multipart one was held to before it came here: 10 MB of `tags&`
/// is two million values. (The body's texts were held to `--max-memory` as the request was read.)
fn every_value(def: &FnDef, req: &HttpRequest, boundary: Option<&str>) -> Option<Vec<(String, Value)>> {
    let names: Vec<&str> = def.params.iter().filter(|p| takes_list(p)).map(|p| p.name.as_str()).collect();
    let mut all = Vec::new();
    if names.is_empty() {
        return Some(all);
    }
    let wanted = |k: &str| names.contains(&k) || k.strip_suffix("[]").is_some_and(|k| names.contains(&k));
    if let Some(b) = boundary {
        let _ = crate::upload::parse_each(b, &req.body, false, &mut |k, v| {
            if wanted(k) {
                all.push((k.to_string(), v.clone()));
            }
        });
        return Some(all);
    }
    for pair in String::from_utf8_lossy(&req.body).split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let k = crate::server::percent_decode(k, true);
        if wanted(&k) {
            if all.len() == crate::upload::MAX_PARTS {
                return None;
            }
            all.push((k, Value::str(crate::server::percent_decode(v, true))));
        }
    }
    Some(all)
}

/// What the form sent for parameter `p`: its value, `None` for its default, or why there is none.
fn field(p: &Param, form: &Map, files: &Map, all: &[(String, Value)]) -> Result<Option<Value>, String> {
    let name = p.name.as_str();
    let optional = p.ty.as_ref().is_some_and(|t| t.optional || t.names.iter().any(|n| n == "null"));
    let missing = || match &p.default {
        Some(_) => Ok(None),
        None if optional => Ok(Some(Value::Nil)),
        // An unticked box, and a list with nothing ticked, send nothing.
        None if takes_list(p) => Ok(Some(Value::list(Vec::new()))),
        None if p.ty.as_ref().is_some_and(|t| t.names.len() == 1 && t.names[0] == "bool") => Ok(Some(Value::Bool(false))),
        None => Err(format!("the form sends no `{}`", name)),
    };
    if takes_list(p) {
        let of = |key: &str| all.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect::<Vec<_>>();
        let mut got = of(name);
        if got.is_empty() {
            got = of(&format!("{}[]", name));
        }
        if !got.is_empty() {
            return Ok(Some(Value::list(got)));
        }
        return match files.get(name) {
            Some(l @ Value::List(_)) => Ok(Some(l.clone())),
            Some(one) => Ok(Some(Value::list(vec![one.clone()]))),
            None => missing(),
        };
    }
    match form.get(name) {
        // A field left empty is one not filled in, where the function says what that is.
        Some(Value::Str(s)) if s.is_empty() && (p.default.is_some() || optional) => missing(),
        Some(v) => Ok(Some(v.clone())),
        None => files.get(name).map_or_else(missing, |f| Ok(Some(f.clone()))),
    }
}

/// A parameter's type in a visitor's words.
fn wanted(ty: &Ty) -> String {
    match ty.names.as_slice() {
        [n] => match n.as_str() {
            "int" => "a whole number".into(),
            "float" | "num" | "dec" => "a number".into(),
            "date" => "a date".into(),
            "bool" => "yes or no".into(),
            _ => ty.text(),
        },
        _ => ty.text(),
    }
}

/// The page the form was on, as its `Referer` says, from the program's own root: only an address of
/// this site, so that the answer leads nowhere else. `/` where none is told (`Referrer-Policy:
/// no-referrer`).
fn back(it: &Interp, req: &HttpRequest) -> String {
    let own = || {
        let r = header(req, "referer")?;
        let (_, rest) = r.split_once("://")?;
        let at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (host, path) = rest.split_at(at);
        // The browser says the request is this site's own, whose name a proxy may have changed on
        // the way here; else the host must be the one asked for.
        let same = header(req, "sec-fetch-site").is_some_and(|s| s.eq_ignore_ascii_case("same-origin"))
            || header(req, "host").is_some_and(|h| h.eq_ignore_ascii_case(host));
        if !same {
            return None;
        }
        let path = path.split('#').next().unwrap_or("");
        // As the answer's address goes out, with the mount's prefix put on.
        let path = path.strip_prefix(it.base.as_str()).filter(|p| p.is_empty() || p.starts_with(['/', '?']))?;
        let path = if path.starts_with('/') { path.to_string() } else { format!("/{}", path) };
        let plain = !path.starts_with("//") && !path.starts_with("/_quillo/") && path.bytes().all(|b| (0x21..=0x7e).contains(&b) && b != b'\\');
        plain.then_some(path)
    };
    own().unwrap_or_else(|| "/".into())
}

/// Who asked: a browser that posts the form itself, or the runtime.
struct Asker {
    script: bool,
    back: String,
}

impl Asker {
    fn json(&self, status: u16, j: serde_json::Value) -> HttpResponse {
        self.answer(HttpResponse { status, headers: vec![("content-type".into(), "application/json".into())], body: j.to_string().into_bytes() })
    }

    /// Kept by no cache; and marked as the server's own to the runtime, as a server fn's answer is.
    fn answer(&self, mut r: HttpResponse) -> HttpResponse {
        if !r.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cache-control")) {
            r.headers.push(("cache-control".into(), "no-store".into()));
        }
        if self.script {
            r.headers.push(("x-quillo-answer".into(), "1".into()));
        }
        r
    }

    /// It ran: back to the page, drawn again.
    fn done(&self) -> HttpResponse {
        if self.script {
            return self.json(200, serde_json::json!({ "ok": true }));
        }
        self.go(&self.back, Vec::new())
    }

    /// To `url`, with a GET whatever redirect was asked for: a 307 would post the form again.
    fn go(&self, url: &str, mut headers: Vec<(String, String)>) -> HttpResponse {
        headers.retain(|(k, _)| !k.eq_ignore_ascii_case("location"));
        headers.push(("location".into(), url.to_string()));
        self.answer(HttpResponse { status: 303, headers, body: Vec::new() })
    }

    /// It did not: `why`, in the program's words or the door's.
    fn said(&self, status: u16, why: &str) -> HttpResponse {
        if self.script {
            return self.json(status, serde_json::json!({ "err": why }));
        }
        // No style of its own, which a page's policy may refuse.
        let page = format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><title>Not sent</title></head><body><main><p>{}</p><p>Your browser's Back button returns to the form with what you wrote, or <a href=\"{}\">open the page again</a>.</p></main></body></html>",
            escape(why),
            escape(&self.back)
        );
        self.answer(HttpResponse { status, headers: vec![("content-type".into(), "text/html; charset=utf-8".into())], body: page.into_bytes() })
    }

    /// What the function answered itself: `redirect`, `respond`, `reply`, or what `idempotent` kept.
    fn response(&self, r: &Response) -> HttpResponse {
        if crate::server::redirects(r) {
            let to = r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("location")).map_or("/", |(_, v)| v.as_str());
            if self.script {
                return self.json(200, serde_json::json!({ "go": to }));
            }
            return self.go(to, r.headers.clone());
        }
        // `idempotent` gives the answer it kept, written as a call's is and marked as the server's
        // own (`server::MARKED`), which no program can write; and refuses in JSON.
        let own = r.headers.iter().any(|(k, _)| k == crate::server::MARKED);
        let kept = match &r.body {
            Body::Bytes(b) if own || r.status >= 400 => serde_json::from_slice::<serde_json::Value>(b).ok(),
            _ => None,
        };
        let text = |v: &serde_json::Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
        if let Some(serde_json::Value::Object(o)) = &kept {
            match (o.get("err").filter(|_| own), o.get("error")) {
                (Some(e), _) => return self.said(422, &text(e)),
                (None, Some(e)) if !own => return self.said(r.status, &text(e)),
                _ if own => return self.done(),
                _ => {}
            }
        }
        if !self.script {
            return self.answer(crate::server::render_response(r));
        }
        let mut a = match &r.body {
            _ if r.status < 400 => self.done(),
            Body::Value(Value::Str(s)) => self.said(r.status, s),
            _ => self.said(r.status, &format!("the form was refused ({})", r.status)),
        };
        // Its own headers (a cookie), but what says what the body is.
        let about_body = |k: &str| ["content-type", "content-length", "content-disposition", "cache-control"].iter().any(|h| k.eq_ignore_ascii_case(h));
        a.headers.extend(r.headers.iter().filter(|(k, _)| !about_body(k)).cloned());
        a
    }
}
