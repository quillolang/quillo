//! Quillo: a small web language where routes, payload patterns and HTML are syntax.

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

pub mod alloc;
pub mod ast;
pub mod builtin_docs;
pub mod builtins;
pub mod check;
pub mod client;
pub mod client_cache;
mod plain;
pub mod cluster;
pub mod crypto;
pub mod dates;
pub mod db;
pub mod debug;
pub mod decimal;
pub mod defer;
pub mod describe;
pub mod dotenv;
pub mod embed;
pub mod entities;
pub(crate) mod dialect;
pub mod driver;
pub mod error;
pub mod fcgi;
pub mod fetch;
pub mod foreign;
mod form_action;
pub mod h2srv;
pub mod h3srv;
pub mod head;
pub mod highlight;
pub mod httpd;
pub mod i18n;
pub mod idempotency;
pub mod imaging;
pub mod install;
pub mod island;
pub mod jobs;
pub mod modules;
pub mod policy;
pub mod svcauth;
pub mod table;
pub mod txn;
// What a program's files reach, and what was confirmed of it (FEEDBACK83.md, Q-1300; branch
// feedback82-85).
pub mod confirm;

/// Standard base64, padded (`btoa`'s).
pub fn crypto_b64(bytes: &[u8]) -> String {
    let mut s: String = crypto::b64url(bytes)
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
    while s.len() % 4 != 0 {
        s.push('=');
    }
    s
}
pub mod binary;
pub mod interp;
#[cfg(feature = "jit")]
pub mod jit;
#[cfg(feature = "jit")]
pub mod jitloop;
#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
pub mod jitmem;
pub mod lexer;
pub mod livecache;
pub mod lsp;
pub mod mcp;
pub mod media;
pub mod metrics;
pub mod migrate;
pub mod mobile;
pub mod money;
#[cfg(feature = "mysql")]
pub mod my;
pub mod native;
pub mod new;
pub mod numeric;
pub mod packages;
pub mod par;
pub mod parser;
#[cfg(feature = "postgres")]
pub mod pg;
pub mod platform;
pub mod privacy;
pub mod push;
pub mod pwa;
pub mod querystats;
pub mod re;
pub mod ready;
pub mod record;
pub mod sandbox;
pub mod script;
pub mod server;
pub mod service;
pub mod session;
pub mod shared;
pub mod site;
pub mod sites;
pub mod sql;
pub mod sqlinfo;
pub mod stack;
pub mod statics;
pub mod stream;
pub mod styles;
pub mod sym;
pub mod testing;
pub mod udp;
pub mod upload;
pub mod web_map;
pub mod thin;
pub mod signed;
pub mod tls;
pub mod value;
pub mod viewcache;
pub mod ws;
pub mod wt;

pub use error::QuilloError;
pub use interp::Interp;
pub use value::Value;

/// This build's version, and the commit it was built from when known
/// (build.rs): "0.5.0 (d2c2aa4, 2026-10-27)".
pub fn version() -> String {
    match env!("QUILLO_COMMIT") {
        // FEEDBACK31.md, Q-389; branch feedback27-35-fixes.
        "" => format!("{} (commit unknown)", env!("CARGO_PKG_VERSION")),
        commit => format!("{} ({})", env!("CARGO_PKG_VERSION"), commit),
    }
}

/// Runs a snippet and returns the value of its last statement.
pub fn eval_str(src: &str) -> Result<Value, QuilloError> {
    Interp::new(".").load_source(src, "<input>")
}
