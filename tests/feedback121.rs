//! FEEDBACK121.md, Q-1959: a release is built with the private vault crate at the commit this
//! source names, in `.github/vault-commit`, and not at whatever that crate's default branch
//! holds the minute a tag is pushed. The tests read the file and the release workflow, and on
//! Unix run the workflow's two steps as GitHub runs them (`bash -eo pipefail`) on files that
//! are right and files that are not.
//!
//! The other findings of the report are tested where their code is: the catalog's addresses
//! and a kept lease (Q-1954, Q-1955), the build secret, a version range and the machine id
//! (Q-1957, Q-1956, Q-1952) in src/packages.rs, and in the private crate's own tests.

mod support;

use std::path::{Path, PathBuf};

const NAMED: &str = "${{ env.VAULT_COMMIT }}";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn workflow() -> String {
    std::fs::read_to_string(root().join(".github/workflows/release.yml")).unwrap().replace("\r\n", "\n")
}

/// The steps of the workflow, each as its own lines: a step starts at `      - `.
fn steps(text: &str) -> Vec<Vec<&str>> {
    let mut all: Vec<Vec<&str>> = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("      - ") {
            all.push(vec![line]);
            inside = true;
        } else if inside && (line.starts_with("        ") || line.trim().is_empty()) {
            all.last_mut().unwrap().push(line);
        } else if !line.trim_start().starts_with('#') {
            inside = false;
        }
    }
    all
}

/// The script of the step called `name`: the lines under its `run: |`, without their indent.
fn script(text: &str, name: &str) -> String {
    let head = format!("      - name: {}", name);
    let all = steps(text);
    let step = all.iter().find(|s| s[0] == head).unwrap_or_else(|| panic!("no step named {:?}", name));
    let at = step.iter().position(|l| l.trim() == "run: |").unwrap_or_else(|| panic!("{:?} has no script", name));
    let mut out = String::new();
    for line in &step[at + 1..] {
        if line.trim().is_empty() {
            out.push('\n');
            continue;
        }
        assert!(line.starts_with("          "), "{:?}: a line of the script is not under run: {:?}", name, line);
        out.push_str(&line[10..]);
        out.push('\n');
    }
    assert!(!out.trim().is_empty(), "{:?} has an empty script", name);
    out
}

#[test]
fn q1959_this_source_names_one_whole_commit_of_the_private_vault() {
    let text = std::fs::read_to_string(root().join(".github/vault-commit")).unwrap();
    let commit = text.strip_suffix('\n').expect("the file ends its one line");
    let commit = commit.strip_suffix('\r').unwrap_or(commit);
    assert_eq!(commit.len(), 40, "a whole commit id, not a short one: {:?}", commit);
    assert!(commit.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "lower-case hex only: {:?}", commit);
}

#[test]
fn q1959_every_checkout_of_the_private_vault_takes_the_named_commit() {
    let text = workflow();
    let all = steps(&text);
    let names = all.iter().position(|s| s[0] == "      - name: The private vault's commit").expect("the step that reads the file");
    let checks = all.iter().position(|s| s[0] == "      - name: Mark official vault status").expect("the step that checks it");
    let mut checkouts = 0;
    for (at, step) in all.iter().enumerate() {
        if !step.iter().any(|l| l.contains("quillolang/quillo-vault")) {
            continue;
        }
        checkouts += 1;
        let refs: Vec<&str> = step.iter().map(|l| l.trim()).filter(|l| l.starts_with("ref:")).collect();
        assert_eq!(refs, [format!("ref: {}", NAMED).as_str()], "{}", step[0]);
        assert!(names < at && at < checks, "{} is between the step that reads the file and the one that checks", step[0]);
    }
    // Two doors to the private repository (a deploy key, a token): both are held, and a third
    // one added later is held by the loop above.
    assert!(checkouts >= 2, "{} checkouts of the private crate", checkouts);
    // Nothing else in the workflow fetches that repository by a command of its own.
    for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
        assert!(!(line.contains("git clone") && line.contains("quillo-vault")), "{}", line);
    }
}

#[cfg(unix)]
fn bash(dir: &Path, script: &str, env: &[(&str, &str)]) -> (bool, String, String) {
    let file = dir.join("step.sh");
    std::fs::write(&file, script).unwrap();
    let kept = dir.join("github-env");
    let _ = std::fs::remove_file(&kept);
    let mut c = std::process::Command::new("bash");
    c.args(["--noprofile", "--norc", "-eo", "pipefail"]).arg(&file).current_dir(dir);
    c.env_remove("VAULT_COMMIT").env_remove("HAS_PACKAGE_SECRET").env("TAG", "v9.9.9").env("GITHUB_ENV", &kept);
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().expect("bash runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.success(), std::fs::read_to_string(&kept).unwrap_or_default(), said)
}

#[cfg(unix)]
#[test]
fn q1959_the_step_takes_one_whole_commit_or_stops_the_release() {
    let step = script(&workflow(), "The private vault's commit");
    let d = support::temp_dir("feedback121-commit");
    std::fs::create_dir_all(d.join(".github")).unwrap();
    let file = d.join(".github/vault-commit");
    let good = "83e90f0d27404742fd4529c708142584cace4370";

    // No file (a tag from before it): the default branch, said in the log.
    let (ok, kept, said) = bash(&d, &step, &[]);
    assert!(ok, "{}", said);
    assert_eq!(kept, "VAULT_COMMIT=\n");
    assert!(said.contains("no .github/vault-commit in v9.9.9") && said.contains("default branch"), "{}", said);

    // The commit, with the line ends an editor or Windows leaves, or with none.
    for text in [format!("{}\n", good), format!("{}\r\n", good), good.to_string(), format!("  {} \n\n", good), "0".repeat(40), "f".repeat(40)] {
        std::fs::write(&file, &text).unwrap();
        let (ok, kept, said) = bash(&d, &step, &[]);
        assert!(ok, "{:?}: {}", text, said);
        assert_eq!(kept, format!("VAULT_COMMIT={}\n", text.split_whitespace().next().unwrap()), "{:?}", text);
    }

    // Anything else stops the release and names no commit: an empty file, a short or long id,
    // a branch or tag name, upper case, two ids, and text a shell would run.
    let hostile = format!("{}; touch {}", good, d.join("ran").display());
    let long = format!("{}0", good);
    let two = format!("{}\n{}\n", good, good);
    let upper = good.to_uppercase();
    for text in ["", "\n", " \r\n", "83e90f0", &good[..39], long.as_str(), "main", "v1.0.0", upper.as_str(), two.as_str(), "g3e90f0d27404742fd4529c708142584cace4370", "$(touch ran)", "`touch ran`", hostile.as_str(), "-n", "83e90f0d27404742fd4529c708142584cace437\u{e9}"] {
        std::fs::write(&file, text).unwrap();
        let (ok, kept, said) = bash(&d, &step, &[]);
        assert!(!ok, "{:?} is no commit, and the step went on: {}", text, said);
        assert_eq!(kept, "", "{:?}", text);
        assert!(said.contains(".github/vault-commit is not a"), "{:?}: {}", text, said);
    }
    assert!(!d.join("ran").exists(), "the file's text was run");
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
#[test]
fn q1959_the_release_stops_when_the_vault_it_holds_is_not_the_one_named() {
    let step = script(&workflow(), "Mark official vault status");
    let d = support::temp_dir("feedback121-status");
    let other = "83e90f0d27404742fd4529c708142584cace4370";

    // The public stand-in (no checkout happened): said, and no official mark even with a secret.
    std::fs::create_dir_all(d.join("crates/quillo-vault/src")).unwrap();
    let (ok, kept, said) = bash(&d, &step, &[("VAULT_COMMIT", other), ("HAS_PACKAGE_SECRET", "true")]);
    assert!(ok, "{}", said);
    assert_eq!(kept, "");
    assert!(said.contains("the public stand-in"), "{}", said);

    // A checkout of the private crate: a repository with the admin tool's folder.
    let vault = d.join("crates/quillo-vault");
    std::fs::create_dir_all(vault.join("src/bin")).unwrap();
    std::fs::write(vault.join("src/bin/vault-admin.rs"), "fn main() {}\n").unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(&vault)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q", "."]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "one"]);
    let held = git(&["rev-parse", "HEAD"]);
    assert_eq!(held.len(), 40);
    assert_ne!(held, other);

    // The one named: the log says which, and the build is official when it has the secret.
    let (ok, kept, said) = bash(&d, &step, &[("VAULT_COMMIT", &held), ("HAS_PACKAGE_SECRET", "true")]);
    assert!(ok, "{}", said);
    assert_eq!(kept, "OFFICIAL_VAULT=true\n");
    assert!(said.contains(&format!("quillo-vault at {}", held)), "{}", said);
    // ... and is not official without it.
    let (ok, kept, _) = bash(&d, &step, &[("VAULT_COMMIT", &held)]);
    assert!(ok);
    assert_eq!(kept, "");

    // Another commit than the one named, by one character or wholly: the release stops, and
    // the log names both.
    let mut near = held.clone().into_bytes();
    near[39] = if near[39] == b'0' { b'1' } else { b'0' };
    let near = String::from_utf8(near).unwrap();
    for named in [other, near.as_str(), &held[..39]] {
        let (ok, kept, said) = bash(&d, &step, &[("VAULT_COMMIT", named), ("HAS_PACKAGE_SECRET", "true")]);
        assert!(!ok, "{} is not {}: {}", named, held, said);
        assert_eq!(kept, "", "no official mark on a build that stopped");
        assert!(said.contains(&held) && said.contains(named), "{}", said);
    }

    // A tag from before the file names none: its build goes on with the commit it got, logged.
    let (ok, kept, said) = bash(&d, &step, &[("VAULT_COMMIT", ""), ("HAS_PACKAGE_SECRET", "true")]);
    assert!(ok, "{}", said);
    assert_eq!(kept, "OFFICIAL_VAULT=true\n");
    assert!(said.contains(&format!("quillo-vault at {}", held)), "{}", said);
    let _ = std::fs::remove_dir_all(&d);
}
