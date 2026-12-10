//! The phone builds read app.toml's `background_color` (mobile/app-config.sh), which the iOS
//! shell paints behind the web view: the strip behind the status bar was the system's white
//! over a dark page. No FEEDBACK report: found building mobile/examples/calculator,
//! 2026-12-10; branch feedback114-table.

use std::path::PathBuf;
use std::process::Command;

/// What app-config.sh makes of an app.toml with this `background_color` line: `APP_BACKGROUND`,
/// what it said on stderr, and whether it went on.
fn background(line: &str) -> (String, String, bool) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("quillo-mobile-background-{}-{}", std::process::id(), n));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("main.qwe"), "route GET / = \"hi\"\n").unwrap();
    std::fs::write(d.join("app.toml"), format!("name = \"Sums\"\nid = \"org.example.sums\"\n{line}\nversion = \"1.0\"\n")).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // Sourced with `prog` set and $0 the build script, as mobile/ios/build.sh does.
    let script = format!("prog='{}'; . '{}/mobile/app-config.sh'; printf '%s|%s' \"$APP_BACKGROUND\" \"$APP_NAME\"", d.display(), root.display());
    let o = Command::new("sh").args(["-c", &script, &format!("{}/mobile/ios/build.sh", root.display())]).output().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    // The other keys are read as before, whatever the colour is.
    assert!(out.ends_with("|Sums"), "{line}: {out} {}", String::from_utf8_lossy(&o.stderr));
    (out.trim_end_matches("|Sums").to_string(), String::from_utf8_lossy(&o.stderr).to_string(), o.status.success())
}

#[test]
fn a_hex_colour_is_read_as_six_digits() {
    for (line, want) in [
        ("background_color = \"#000000\"", "000000"),
        ("background_color = \"#ffffff\"", "ffffff"),
        ("background_color = \"#1C1C1E\"", "1c1c1e"),           // capitals
        ("background_color = \"#7c4dff\"   # purple", "7c4dff"), // a comment after it
        ("background_color = '#0a0b0c'", "0a0b0c"),              // TOML's other quotes
        ("background_color = \"#abc\"", "aabbcc"),               // three digits, each doubled
        ("background_color = \"#000\"", "000000"),
        ("background_color = \"#F0f\"", "ff00ff"),
        ("background_color = \"#abcd\"", "aabbcc"),              // the alpha is not used
        ("background_color = \"#11223344\"", "112233"),
        ("background_color = \"#112233ff\"", "112233"),
    ] {
        let (got, said, ok) = background(line);
        assert!(ok, "{line}: {said}");
        assert_eq!(got, want, "{line}");
        assert_eq!(said, "", "{line}");
    }
}

#[test]
fn no_colour_leaves_the_systems_background() {
    for line in ["", "# background_color = \"#000000\"", "theme_color = \"#000000\"", "background_color = \"\""] {
        let (got, said, ok) = background(line);
        assert!(ok, "{line}: {said}");
        assert_eq!(got, "", "{line}");
        assert_eq!(said, "", "{line}");
    }
}

#[test]
fn what_is_not_a_hex_colour_is_said_and_not_used() {
    for line in [
        "background_color = \"navy\"",                 // a name: the web's manifest takes it, the phone builds do not
        "background_color = \"transparent\"",
        "background_color = \"000000\"",               // no #
        "background_color = \"#00\"",                  // two digits
        "background_color = \"#00000\"",               // five: one under six
        "background_color = \"#0000000\"",             // seven: one over
        "background_color = \"#000000000\"",           // nine: one over eight
        "background_color = \"#gggggg\"",
        "background_color = \"#12345é\"",
        "background_color = \"rgb(0, 0, 0)\"",
        "background_color = \"#000000; rm -rf x\"",    // hostile: never reaches a command or the plist
        "background_color = \"$(touch pwned)\"",
        "background_color = \"#\"",
    ] {
        let (got, said, ok) = background(line);
        assert!(ok, "{line}: the build goes on: {said}");
        assert_eq!(got, "", "{line}");
        assert!(said.contains("background_color") && said.contains("is not read by the phone builds"), "{line}: {said}");
    }
}
