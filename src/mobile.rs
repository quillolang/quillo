//! A program inside a phone app (branch mobile).
//!
//! The app's launcher (Swift on iOS, Kotlin on Android: see mobile/) opens the program with
//! `embed::Program::open`, given the folder it was bundled in, read-only, and a folder the app may
//! write to. What that needs is here: the program is copied into `<data>/app` and run from there,
//! so `db.open("app.db")`, uploads and `write_file` land in the app's own container, as they
//! would beside a program on a server; the key its sessions are signed with is kept there, and its
//! policy is read. Nothing listens. The start before that, a server on 127.0.0.1 behind a launch
//! token, was kept for apps built before it and is gone: no shell called it, and one that did
//! would have had a port every other app on the phone can reach (FEEDBACK111.md, Q-1758, decided
//! by the user 2026-12-25; branch app-doors).
//!
//! What a phone build leaves out: compiled numbers (no JIT on iOS), channels
//! over WebTransport (pages use the WebSocket), `.qwer` plugins built at run
//! time (no compiler on a phone), and everything that starts a process
//! (`--instances`, `--split`, `--with`).

use std::path::{Path, PathBuf};

/// Files that hold what the program wrote: copied from the bundle when missing
/// (a database the program ships with), never over what the phone has.
pub fn is_data(p: &Path) -> bool {
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    [".db", ".sqlite", ".sqlite3", ".db-wal", ".db-shm", "-wal", "-shm", "-journal"].iter().any(|x| name.ends_with(x))
}

/// Copies the bundle into `to`: the program's files follow the bundle (an app
/// update brings new code), what the program wrote stays. Nothing in `to` is
/// deleted. Returns how many files were copied.
pub fn sync(from: &Path, to: &Path) -> Result<usize, String> {
    let mut copied = 0;
    let mut todo: Vec<PathBuf> = vec![PathBuf::new()];
    while let Some(rel) = todo.pop() {
        let dir = from.join(&rel);
        std::fs::create_dir_all(to.join(&rel)).map_err(|e| format!("{}: {}", to.join(&rel).display(), e))?;
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let r = rel.join(&name);
            let src = from.join(&r);
            let dst = to.join(&r);
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                todo.push(r);
                continue;
            }
            if is_data(&src) && dst.exists() {
                continue;
            }
            let same = match (std::fs::metadata(&src), std::fs::metadata(&dst)) {
                (Ok(a), Ok(b)) if a.len() == b.len() => std::fs::read(&src).ok() == std::fs::read(&dst).ok(),
                _ => false,
            };
            if !same {
                std::fs::copy(&src, &dst).map_err(|e| format!("{}: {}", dst.display(), e))?;
                copied += 1;
            }
        }
    }
    Ok(copied)
}

/// The `env.NAME = "value"` lines of an app.toml (flat TOML, one key a line, as app-config.sh
/// reads it), read by the one reader of app.toml (src/pwa.rs; FEEDBACK67.md, B.1; branch pwa): a
/// name given twice is its last, as a `.env`'s is (src/dotenv.rs), and `env.X =` is "", as before
/// (found in review); `quillo check` warns of the first.
pub fn app_env(file: &Path) -> std::collections::HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(file) else { return Default::default() };
    let mut out = std::collections::HashMap::new();
    for e in crate::pwa::AppToml::parse(&text).entries {
        let Some(k) = e.key.strip_prefix("env.") else { continue };
        if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            out.insert(k.to_string(), e.value);
        }
    }
    out
}

/// A key for signing sessions, made once and kept in the app's container, so
/// a visitor stays signed in when the app is opened again.
pub(crate) fn keep_secret(data: &Path) -> Result<(), String> {
    if std::env::var("QUILLO_SECRET").map_or(false, |s| !s.is_empty()) {
        return Ok(());
    }
    let file = data.join(".quillo-secret");
    let at = |e: std::io::Error| format!("{}: {}", file.display(), e);
    // Not through a link: one planted there would have the key written, or read, elsewhere
    // (FEEDBACK54.md, Q-689, found in review; branch hmr).
    let meta = std::fs::symlink_metadata(&file);
    if meta.as_ref().is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{} is a link: remove it, and a key is made there", file.display()));
    }
    // Read as Quillo's own: no link on the way below the folder, and of one name only, as a key
    // hard-linked from a file the program writes was the program's to choose (FEEDBACK85.md,
    // Q-1340, found by the review of 9da2632; branch feedback82-85).
    let kept = match meta {
        Ok(m) if m.is_file() => match crate::statics::read_below(data, Path::new(".quillo-secret")) {
            Ok(b) => String::from_utf8(b).ok().map(|s| s.trim().to_string()).filter(|s| s.len() >= 32),
            Err(crate::statics::Below::Missing | crate::statics::Below::Unreadable(_)) => None,
            Err(crate::statics::Below::Refused(why)) => return Err(format!("{}: remove it, and a key is made there", why)),
        },
        _ => None,
    };
    let secret = match kept {
        Some(s) => {
            // Its owner's alone, as it was made: one that others could read is made so, and said.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&file).map_err(at)?.permissions().mode();
                if mode & 0o077 != 0 {
                    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).map_err(at)?;
                    eprintln!("quillo: {} could be read by others; it is its owner's alone now", file.display());
                }
            }
            s
        }
        None => {
            let s = crate::server::new_secret()?;
            // Written whole to a file of its own, its owner's alone from the start, then put in
            // place: a short one there before was rewritten and kept its looser mode.
            let tmp = data.join(format!(".quillo-secret.{}", std::process::id()));
            let _ = std::fs::remove_file(&tmp);
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let written = o.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, s.as_bytes()));
            if let Err(e) = written.and_then(|_| std::fs::rename(&tmp, &file)) {
                let _ = std::fs::remove_file(&tmp);
                return Err(at(e));
            }
            s
        }
    };
    std::env::set_var("QUILLO_SECRET", secret);
    Ok(())
}

/// The program's own policy follows it into its phone app: its hosts, effects, variables and
/// limits, which it ran without (FEEDBACK82.md, Q-1284; branch feedback82-85). A phone has no
/// host's file nor a provider's environment, so only `quillo.policy` is read; one there but
/// broken stops the start, as under `quillo run` (Q-1283). Only the old socket start had it, which no
/// shell called any more, so every phone app was held to nothing (FEEDBACK111.md, Q-1750; branch
/// phone-finish).
pub(crate) fn hold_policy(main: &Path) -> Result<(), String> {
    let policy = crate::policy::load_program(main)?;
    policy.put_env();
    policy.hold_limits();
    crate::policy::set(policy);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_is_copied_and_what_the_program_wrote_stays() {
        let root = std::env::temp_dir().join(format!("quillo-mobile-{}", std::process::id()));
        let (from, to) = (root.join("bundle"), root.join("data"));
        std::fs::create_dir_all(from.join("lib")).unwrap();
        std::fs::write(from.join("main.qwe"), "route GET / = \"one\"\n").unwrap();
        std::fs::write(from.join("lib/x.qwe"), "fn x() = 1\n").unwrap();
        std::fs::write(from.join("seed.db"), "seed").unwrap();
        assert_eq!(sync(&from, &to).unwrap(), 3);
        assert_eq!(sync(&from, &to).unwrap(), 0, "nothing changed, nothing copied");
        // The program wrote its database; an app update changes the code.
        std::fs::write(to.join("seed.db"), "the user's rows").unwrap();
        std::fs::write(from.join("main.qwe"), "route GET / = \"two\"\n").unwrap();
        assert_eq!(sync(&from, &to).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(to.join("main.qwe")).unwrap(), "route GET / = \"two\"\n");
        assert_eq!(std::fs::read_to_string(to.join("seed.db")).unwrap(), "the user's rows");
        let _ = std::fs::remove_dir_all(&root);
    }
}
