//! Answers sent as they are made: `stream` and `events`.
//!
//! ```text
//! route GET /export = stream((send) => {
//!     for row in db.query("select * from orders") { send(csv_line(row)) }
//! }, { type: "text/csv" })
//!
//! route GET /progress = events((send) => {
//!     for step in range(10) { work(step); send({ done: step + 1, of: 10 }) }
//! })
//! ```
//!
//! The route gives back the answer's status and headers at once, and its
//! function then runs with `send`: each call goes to the client as it is
//! made (a chunk of a chunked answer), and waits only when the client reads
//! slower than it is written. When the client goes away (or the server
//! stops), the next `send` ends the function. `events` sends Server-Sent
//! Events: each value as JSON in an event's data, so pages (`listen`,
//! `receive`) get back the same value.
//!
//! Outside the server (a program's own `Interp::handle`, as in tests) the
//! whole answer is made first and sent as one.

use crate::interp::{fail, Ctrl, Interp};
use crate::value::*;
use std::cell::RefCell;
use std::sync::Arc;

type R = Result<Value, Ctrl>;

pub const BUILTINS: &[(&str, BuiltinFn)] = &[("stream", stream), ("events", events), ("listen", listen), ("receive", receive)];

/// The header that marks a response as one to stream (taken off before it is sent).
pub const MARK: &str = "x-quillo-stream";

/// What `send`'s writes go to: the connection, or a buffer.
pub trait Sink {
    /// Writes and sends `data`; false when the client is gone.
    fn write(&mut self, data: &[u8]) -> bool;

    /// Whether the client reads chunks: an HTTP/1.0 one does not (FEEDBACK36.md, Q-434;
    /// branch feedback36-39).
    fn chunked(&self) -> bool {
        true
    }

    /// Sends the answer's head: as HTTP, for a connection; an app's reply takes it as it is
    /// (src/embed.rs).
    fn start(&mut self, resp: &crate::server::HttpResponse, chunked: bool) -> bool {
        let mut head = Vec::new();
        crate::httpd::write_stream_head(&mut head, resp, chunked);
        self.write(&head)
    }

    /// Queues or writes HTTP/2 / HTTP/3 trailers at the end of a stream.
    fn trailers(&mut self, _t: &[(String, String)]) {}

    /// Signals that the stream aborted due to an error before finishing normally.
    fn abort(&mut self) {}
}

/// The stream a function is sending on.
pub(crate) struct Out {
    sink: SinkPtr,
    events: bool,
    chunked: bool,
    gone: bool,
}

/// Set only while the request's function runs, on the thread running it
/// (a fork for `parallel` starts without one).
struct SinkPtr(*mut dyn Sink);
unsafe impl Send for SinkPtr {}
unsafe impl Sync for SinkPtr {}

/// A response's function, made when the route's answer was (`render_response`).
pub(crate) struct Pending {
    pub f: Value,
    pub events: bool,
    /// A page whose waiting components follow it, instead of a function
    /// (src/defer.rs; branch defer).
    pub page: Option<crate::defer::Page>,
    /// A split service's answer, passed on as it comes, instead of a function (FEEDBACK75.md,
    /// Q-1071; branch feedback75).
    pub reader: Option<Box<dyn std::io::Read + Send + Sync>>,
}

thread_local! {
    /// Set by `render_response` and taken at once by `Interp::handle`, with
    /// nothing in between that could let another request run on the thread.
    static MADE: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

pub(crate) fn made(f: Value, events: bool) {
    MADE.with(|m| *m.borrow_mut() = Some(Pending { f, events, page: None, reader: None }));
}

pub(crate) fn take_made() -> Option<Pending> {
    MADE.with(|m| m.borrow_mut().take())
}

/// What `send` says when the client is gone, ending the function.
const GONE: &str = "the client went away";

/// A stream's `sleep` ended by a stop: the stream ends there as at its next `send`, quietly, as a
/// client gone does, so that a stream sending now and then does not hold a stop until it wakes
/// (the user's graceful stop, 2026-11-09; branch feedback56). None outside a stream.
pub(crate) fn ended_by_stop(it: &mut crate::interp::Interp, line: u32) -> Option<R> {
    let out = it.stream_out.as_mut()?;
    out.gone = true;
    Some(fail(line, GONE))
}

fn response(args: &[Value], name: &str, events: bool, line: u32) -> R {
    let f = match args.first() {
        Some(f @ (Value::Func(_) | Value::Builtin(..))) => f.clone(),
        other => {
            return fail(
                line,
                format!("`{}` takes a function that sends, as in {}((send) => send(\"...\")), got {}", name, name, other.map_or("nothing", |v| v.type_name())),
            )
        }
    };
    let opts = match args.get(1) {
        None | Some(Value::Nil) => Map::new(),
        Some(Value::Map(m)) => (**m).clone(),
        Some(other) => return fail(line, format!("`{}` takes options as a map, got {}", name, other.type_name())),
    };
    let status = match opts.get("status") {
        None | Some(Value::Nil) => 200,
        // A 204, 205 or 304 has no body: what the function sent was read as the start of the next
        // answer on the connection (FEEDBACK55.md, Q-709; branch feedback55).
        Some(Value::Int(n)) if bodyless(*n) => return fail(line, no_body(name, *n)),
        Some(Value::Int(n)) if (200..600).contains(n) => *n as u16,
        Some(other) => return fail(line, format!("`{}`: status must be an int from 200 to 599, got {}", name, other.repr())),
    };
    // A type that is no str, or that a header cannot hold, is an error, as `respond`'s is, where
    // the first was let go and the second dropped as the head was written (FEEDBACK55.md, Q-726;
    // branch feedback55).
    let ctype = match opts.get("type") {
        Some(Value::Str(t) | Value::Css(t)) if !events => crate::builtins::content_type(t, name, line)?,
        None | Some(Value::Nil) => if events { "text/event-stream" } else { "text/plain; charset=utf-8" }.into(),
        // `events`' type is its own, but a type that is no str is refused there too.
        Some(Value::Str(_) | Value::Css(_)) => "text/event-stream".into(),
        Some(other) => return fail(line, format!("`{}`'s type is a str, like \"text/csv\", got {}", name, other.type_name())),
    };
    let mut headers = vec![("content-type".to_string(), ctype)];
    if events {
        headers.push(("cache-control".into(), "no-cache".into()));
    }
    // Proxies such as nginx would otherwise hold the answer back until it ends.
    headers.push(("x-accel-buffering".into(), "no".into()));
    match opts.get("headers") {
        // As `respond` takes them (FEEDBACK55.md, Q-710; branch feedback55).
        Some(Value::Map(h)) => {
            for (k, v) in crate::builtins::answer_headers(h, name, line)? {
                if k != "set-cookie" {
                    headers.retain(|(n, _)| *n != k);
                }
                headers.push((k, v));
            }
        }
        None | Some(Value::Nil) => {}
        Some(other) => return fail(line, format!("`{}`'s headers are a map, got {}", name, other.type_name())),
    }
    match opts.get("trailers") {
        Some(Value::Map(tm)) => {
            for (tk, tv) in crate::builtins::trailer_headers(tm, name, line)? {
                headers.push((format!("{}{}", crate::server::TRAILER_PREFIX, tk), tv));
            }
        }
        None | Some(Value::Nil) => {}
        Some(other) => return fail(line, format!("`{}`'s trailers are a map, got {}", name, other.type_name())),
    }
    Ok(Value::Response(Arc::new(Response { status, headers, body: Body::Stream { f, events } })))
}

/// A status whose answer has no body (RFC 9110 §15.3.5, §15.3.6 and §15.4.5; FEEDBACK55.md, Q-709;
/// branch feedback55).
pub(crate) fn bodyless(status: i64) -> bool {
    matches!(status, 204 | 205 | 304)
}

/// What `stream` and `events` (and `reply` with one) say of a status with no body (FEEDBACK55.md,
/// Q-709; branch feedback55).
pub(crate) fn no_body(name: &str, status: i64) -> String {
    format!("`{}` cannot answer {}: that status has no body, and what it sends would be read as the next answer; give respond({}, null)", name, status, status)
}

/// `stream(f, { type, status, headers })`: an answer sent as `f` makes it.
fn stream(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    response(&args, "stream", false, line)
}

/// `events(f, { status, headers })`: Server-Sent Events, as `f` sends them.
fn events(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    response(&args, "events", true, line)
}

/// `listen(url, f)` and `receive(url, f, opts)` read streams in the
/// browser (src/client/runtime.js); rendering on the server, they do nothing.
fn listen(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    match (args.first(), args.get(1)) {
        (Some(Value::Str(_) | Value::Css(_)), Some(Value::Func(_) | Value::Builtin(..))) => Ok(Value::Nil),
        _ => fail(line, "`listen` takes a URL and a function: listen(\"/progress\", (p) => { done = p.done })"),
    }
}

fn receive(_: &mut Interp, args: Vec<Value>, line: u32) -> R {
    match (args.first(), args.get(1)) {
        (Some(Value::Str(_) | Value::Css(_)), Some(Value::Func(_) | Value::Builtin(..))) => Ok(Value::Nil),
        _ => fail(line, "`receive` takes a URL and a function: receive(\"/reply\", (t) => { text = text + t })"),
    }
}

/// The bytes `send(v, event)` puts on the wire. A stream: text as it is,
/// other values as a line of JSON. Events: the value as JSON, as an event's
/// data (named `event` if given); `send(null)` is a comment, which keeps a
/// quiet connection open.
/// A value's JSON written held to `--max-memory` as it grows (FEEDBACK71.md, Q-977; branch
/// security): `None` where it would pass it.
fn encode(v: &Value, event: Option<&Value>, events: bool) -> Option<Vec<u8>> {
    if !events {
        return Some(match v {
            // Trusted CSS is the text it is (FEEDBACK79.md, Q-1250; branch feedback72-81).
            Value::Str(s) | Value::Css(s) => s.as_bytes().to_vec(),
            Value::Html(h) => h.as_bytes().to_vec(),
            Value::Nil => Vec::new(),
            other => {
                let mut out = Vec::new();
                if !other.json_into_bounded(&mut out) {
                    return None;
                }
                out.push(b'\n');
                out
            }
        });
    }
    let mut out = Vec::new();
    // `send(v, { event, id, retry })`: the event's name, an id the browser sends back as
    // `Last-Event-ID` when it connects again, and how long it waits first (FEEDBACK36.md,
    // Q-444; branch feedback36-39). A name alone is `send(v, "name")`, as before.
    let (event, id, retry) = match event {
        Some(Value::Map(m)) => (m.get("event"), m.get("id"), m.get("retry")),
        other => (other, None, None),
    };
    fn given(v: Option<&Value>) -> Option<&Value> {
        v.filter(|v| !matches!(v, Value::Nil))
    }
    let one_line = |v: &Value| -> String { v.display().chars().filter(|c| !matches!(c, '\n' | '\r' | '\0')).collect() };
    if matches!(v, Value::Nil) && given(event).is_none() && given(id).is_none() && given(retry).is_none() {
        out.extend_from_slice(b":\n\n");
        return Some(out);
    }
    if let Some(r) = given(retry) {
        out.extend_from_slice(format!("retry: {}\n", one_line(r)).as_bytes());
    }
    if let Some(i) = given(id) {
        out.extend_from_slice(format!("id: {}\n", one_line(i)).as_bytes());
    }
    if matches!(v, Value::Nil) && given(event).is_none() {
        out.push(b'\n');
        return Some(out);
    }
    if let Some(e) = given(event) {
        // One line: a name with a line break in it would end the field.
        let name = one_line(e);
        out.extend_from_slice(b"event: ");
        out.extend_from_slice(name.as_bytes());
        out.push(b'\n');
    }
    // JSON has no raw line breaks, so the data is one line.
    out.extend_from_slice(b"data: ");
    if !v.json_into_bounded(&mut out) {
        return None;
    }
    out.extend_from_slice(b"\n\n");
    Some(out)
}

/// `send(value, event = null)`, given to a stream's function; for events, `send(value, { event,
/// id, retry })` too.
fn send(it: &mut Interp, args: Vec<Value>, line: u32) -> R {
    let Some(out) = it.stream_out.as_mut() else {
        return fail(line, "`send` works while a `stream` or `events` answer is being sent");
    };
    if let Some(Value::Map(m)) = args.get(1) {
        if let Some(k) = m.keys().find(|k| !["event", "id", "retry", "trailers"].contains(&&***k)) {
            return fail(line, format!("`send`: unknown option `{}` (an event takes event, id, retry and trailers)", k));
        }
        if let Some(r) = m.get("retry").filter(|r| !matches!(r, Value::Nil | Value::Int(0..))) {
            return fail(line, format!("`send`: retry is milliseconds, a whole number, got {}", r.repr()));
        }
        if let Some(tv) = m.get("trailers") {
            match tv {
                Value::Nil => {}
                Value::Map(tm) => {
                    let ts = crate::builtins::trailer_headers(tm, "send", line)?;
                    if !ts.is_empty() {
                        // SAFETY: as below, `out.sink` outlives `send` while streaming.
                        unsafe { (*out.sink.0).trailers(&ts) };
                    }
                }
                other => return fail(line, format!("`send` trailers are a map, got {}", other.type_name())),
            }
        }
    }
    if out.gone {
        return fail(line, GONE);
    }
    // What it makes held to `--max-memory`: anything but a text written as JSON held as it grows
    // (FEEDBACK71.md, Q-977, found in review; branch security).
    let v = args.first().unwrap_or(&Value::Nil);
    // A builtin's error in it says `internal error`, its text to the log, as a route's answer, a
    // server fn's and a channel's message do: a stream sent a database's error or an internal
    // address with its key whole (FEEDBACK75.md, Q-1068; branch feedback75).
    let hidden = if crate::value::hiding() { crate::server::hidden(v) } else { None };
    let v = hidden.as_ref().unwrap_or(v);
    let Some(data) = encode(v, args.get(1), out.events) else {
        return Err(crate::httpd::OverMemory.at(line));
    };
    if data.is_empty() {
        return Ok(Value::Bool(true));
    }
    let framed = if out.chunked {
        let mut f = format!("{:x}\r\n", data.len()).into_bytes();
        f.extend_from_slice(&data);
        f.extend_from_slice(b"\r\n");
        f
    } else {
        data
    };
    // SAFETY: the sink outlives the function's run (`run`), which is when `out` is set.
    let ok = unsafe { (*out.sink.0).write(&framed) };
    if !ok || crate::httpd::stopping() {
        out.gone = true;
        return fail(line, GONE);
    }
    Ok(Value::Bool(true))
}

/// How a stream's function ended.
pub(crate) enum Ended {
    Done,
    /// The client went away: nothing more can be sent.
    Gone,
    /// The function failed, after the answer had begun.
    Failed,
}

/// Runs a stream's function with `send`, writing to `sink` (in chunks, for
/// a connection), and ends the answer.
/// One piece of an answer, framed as a chunk when the answer is chunked; false when the
/// client is gone.
fn piece(sink: &mut dyn Sink, data: &[u8], chunked: bool) -> bool {
    if data.is_empty() {
        return true;
    }
    if !chunked {
        return sink.write(data);
    }
    let mut f = format!("{:x}\r\n", data.len()).into_bytes();
    f.extend_from_slice(data);
    f.extend_from_slice(b"\r\n");
    sink.write(&f) && !crate::httpd::stopping()
}

/// A page with waiting components: the page, then each component's part as it is
/// rendered, then the end of the page (src/defer.rs; branch defer).
fn run_page(it: &mut Interp, page: crate::defer::Page, sink: &mut dyn Sink, chunked: bool) -> Ended {
    if !piece(sink, &page.first, chunked) {
        return Ended::Gone;
    }
    let mut any = false;
    for d in &page.jobs {
        let part = crate::defer::resolve(it, d, (page.plain_islands, page.one_swap));
        any |= !part.is_empty();
        if !piece(sink, part.as_bytes(), chunked) {
            return Ended::Gone;
        }
    }
    let end = crate::defer::no_script_end(any);
    if !piece(sink, end.as_bytes(), chunked) || !piece(sink, &page.tail, chunked) || (chunked && !sink.write(b"0\r\n\r\n")) {
        return Ended::Gone;
    }
    Ended::Done
}

pub(crate) fn run(it: &mut Interp, mut p: Pending, sink: &mut dyn Sink, chunked: bool) -> Ended {
    if let Some(page) = p.page.take() {
        return run_page(it, page, sink, chunked);
    }
    if let Some(reader) = p.reader.take() {
        return run_reader(it, reader, sink, chunked);
    }
    // SAFETY (lifetime): `stream_out` is cleared below, before `sink` goes.
    let sink: *mut (dyn Sink + '_) = sink;
    let sink: *mut dyn Sink = unsafe { std::mem::transmute(sink) };
    let saved = it.stream_out.replace(Out { sink: SinkPtr(sink), events: p.events, chunked, gone: false });
    // Under the route's `with`, as its body was (branch feedback40-43).
    let r = it.under_route(|it| it.call(&p.f, vec![Value::Builtin(&("send", send))], 0));
    let out = std::mem::replace(&mut it.stream_out, saved).expect("set above");
    match r {
        _ if out.gone => Ended::Gone,
        Ok(_) | Err(Ctrl::Return(_)) | Err(Ctrl::Reply(_)) => {
            // SAFETY: as in `send`.
            if chunked && !unsafe { (*out.sink.0).write(b"0\r\n\r\n") } {
                return Ended::Gone;
            }
            Ended::Done
        }
        Err(Ctrl::Error(e)) => {
            eprintln!("quillo: error while streaming an answer: {}", e);
            Ended::Failed
        }
    }
}

/// A split service's answer, passed on as it comes, 64 KiB at a time, each read waited for away
/// from the requests (`Interp::unlocked`): nothing of it is held but the piece on its way
/// (FEEDBACK75.md, Q-1071; branch feedback75). An answer that stops coming ends the connection,
/// as a stream that fails does.
fn run_reader(it: &mut Interp, mut reader: Box<dyn std::io::Read + Send + Sync>, sink: &mut dyn Sink, chunked: bool) -> Ended {
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match it.unlocked(|| reader.read(&mut buf)) {
            Ok(0) => break,
            Ok(n) => {
                if !piece(sink, &buf[..n], chunked) || crate::httpd::stopping() {
                    return Ended::Gone;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                eprintln!("quillo: a service's answer stopped coming: {}", e);
                return Ended::Failed;
            }
        }
    }
    if chunked && !sink.write(b"0\r\n\r\n") {
        return Ended::Gone;
    }
    Ended::Done
}

/// A sink that keeps what is sent: the answer made whole, outside the server.
pub(crate) struct Buffer(pub Vec<u8>);

impl Sink for Buffer {
    fn write(&mut self, data: &[u8]) -> bool {
        self.0.extend_from_slice(data);
        true
    }
}
