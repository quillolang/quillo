//! `image.info` and `image.convert` when the files don't cooperate: a path
//! with nothing there, a folder for a file, a folder it can't write in, a
//! disk that stops taking bytes. What the program gets is an error
//! value saying why, and no half-made file is left.

mod support;

use quillo::Interp;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn folder(name: &str) -> PathBuf {
    let d = support::temp_dir(&format!("image-failures-{}", name));
    image::RgbImage::from_fn(8, 8, |x, y| image::Rgb([x as u8, y as u8, 128])).save(d.join("small.png")).unwrap();
    d
}

/// Far larger when encoded than a pipe holds, in every format: noise.
fn noisy(d: &Path) {
    let mut r = fastrand::Rng::with_seed(7);
    image::RgbImage::from_fn(500, 500, |_, _| image::Rgb([r.u8(..), r.u8(..), r.u8(..)])).save(d.join("noise.png")).unwrap();
}

fn run(dir: &Path, src: &str) -> String {
    let mut it = Interp::new(dir);
    it.load_source(&format!("let out = {}\n", src), "t.qwe").unwrap_or_else(|e| panic!("{}", e));
    quillo::value::lookup(&it.globals, "out").unwrap().repr()
}

fn says(got: String, what: &str) {
    // Named by the call, and in words (FEEDBACK108.md, Q-1646; branch feedback107-109).
    assert!((got.starts_with("err(\"image.info: ") || got.starts_with("err(\"image.convert: ")) && got.contains(what), "wanted {:?} in: {}", what, got);
}

#[test]
fn a_file_that_is_not_there_says_so() {
    let d = folder("missing");
    says(run(&d, r#"image.info("gone.png")"#), "image.info: gone.png: no such file");
    says(run(&d, r#"image.convert("gone.png", "out.png")"#), "image.convert: the source, gone.png: no such file");
    assert!(!d.join("out.png").exists());
}

#[test]
fn a_file_it_may_not_read_says_so() {
    let d = folder("shut");
    std::fs::set_permissions(d.join("small.png"), std::fs::Permissions::from_mode(0o000)).unwrap();
    says(run(&d, r#"image.info("small.png")"#), "image.info: small.png: permission denied");
    std::fs::set_permissions(d.join("small.png"), std::fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn a_folder_is_not_an_image() {
    let d = folder("a-folder");
    std::fs::create_dir(d.join("uploads")).unwrap();
    says(run(&d, r#"image.info("uploads")"#), "image.info: uploads is a folder, not a file");
    says(run(&d, r#"image.convert("uploads", "out.png")"#), "image.convert: the source, uploads is a folder, not a file");
}

#[test]
fn a_folder_it_may_not_write_in_says_so() {
    let d = folder("read-only");
    std::fs::create_dir(d.join("cache")).unwrap();
    std::fs::set_permissions(d.join("cache"), std::fs::Permissions::from_mode(0o555)).unwrap();
    let got = run(&d, r#"image.convert("small.png", "cache/out.png")"#);
    std::fs::set_permissions(d.join("cache"), std::fs::Permissions::from_mode(0o755)).unwrap();
    says(got, "image.convert: cannot write cache/out.png: permission denied");
    assert_eq!(std::fs::read_dir(d.join("cache")).unwrap().count(), 0);
}

#[test]
fn a_file_where_the_folder_should_be_says_so() {
    let d = folder("a-file");
    std::fs::write(d.join("cache"), "a file").unwrap();
    says(run(&d, r#"image.convert("small.png", "cache/out.png")"#), "image.convert: cannot write cache/out.png: cache is a file, not a folder");
}

#[test]
fn a_finished_image_that_can_not_take_the_place_of_a_folder_says_so() {
    let d = folder("over-a-folder");
    std::fs::create_dir_all(d.join("out.png/inside")).unwrap();
    says(run(&d, r#"image.convert("small.png", "out.png")"#), "image.convert: cannot write out.png: out.png is a folder, not a file");
    assert!(d.join("out.png/inside").is_dir(), "the folder is left as it was");
}

#[test]
fn a_finished_image_that_has_nowhere_to_go_leaves_nothing_behind() {
    let d = folder("tmp-left");
    std::fs::create_dir_all(d.join("out.png/inside")).unwrap();
    says(run(&d, r#"image.convert("small.png", "out.png")"#), "image.convert: cannot write out.png: out.png is a folder, not a file");
    let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains("tmp")).collect();
    assert!(left.is_empty(), "{:?}", left);
}

/// `quillo run app.qwe` in `d` where no file may grow past a block (`ulimit -f 1`, as on a full
/// disk), under a deadline: what it printed.
fn run_with_a_full_disk(d: &Path) -> String {
    let script = format!("trap '' XFSZ; ulimit -f 1; exec '{}' run app.qwe", env!("CARGO_BIN_EXE_quillo"));
    let mut child = Command::new("sh").args(["-c", &script]).current_dir(d).env_remove("LLVM_PROFILE_FILE").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("the conversion did not end");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

/// A write that fails as the image is written, not only at the last flush. It was a pipe made
/// where the temp file goes, whose reader went away; each call now names its temp file for itself
/// (FEEDBACK55.md, Q-824; branch feedback55), so the writes fail as on a full disk instead.
fn a_write_that_fails_ends_the_conversion(format: &str) {
    let d = folder(&format!("broken-write-{}", format));
    noisy(&d);
    std::fs::write(d.join("app.qwe"), format!("print(image.convert(\"noise.png\", \"out.{}\", {{ format: \"{}\" }}))\n", format, format)).unwrap();
    let got = run_with_a_full_disk(&d);
    assert!(got.contains(&format!("image.convert: cannot write out.{}: file too large", format)), "{}", got);
    assert!(!d.join(format!("out.{}", format)).exists());
    let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains("tmp")).collect();
    assert!(left.is_empty(), "{:?}", left);
}

#[test]
fn a_jpeg_that_can_not_be_written_says_why() {
    a_write_that_fails_ends_the_conversion("jpeg");
}

#[test]
fn a_webp_that_can_not_be_written_says_why() {
    a_write_that_fails_ends_the_conversion("webp");
}

#[test]
fn a_png_that_can_not_be_written_says_why() {
    a_write_that_fails_ends_the_conversion("png");
}

#[test]
fn an_image_cut_off_by_a_full_disk_is_not_a_success() {
    let d = folder("file-limit");
    // Past a block of the limit below, and short of the 8 KB a writer holds, so that only the last
    // flush can tell: `ulimit -f` counts 512 bytes under dash and 1024 under macOS's sh.
    image::RgbImage::from_fn(48, 48, |x, y| image::Rgb([(x * x + y * 7) as u8, (y * y + x * 13) as u8, (x * y) as u8])).save(d.join("mid.png")).unwrap();
    std::fs::write(d.join("app.qwe"), "print(image.convert(\"mid.png\", \"out.jpeg\", { format: \"jpeg\" }))\n").unwrap();
    let whole = run(&d, r#"image.convert("mid.png", "whole.jpeg", { format: "jpeg" })"#);
    assert!(whole.contains("width: 48"), "{}", whole);
    let size = std::fs::metadata(d.join("whole.jpeg")).unwrap().len();
    assert!((1100..8000).contains(&size), "{} bytes", size);
    // Files past a block refused, as on a full disk (a coverage file wouldn't fit either).
    let script = format!("trap '' XFSZ; ulimit -f 1; exec '{}' run app.qwe", env!("CARGO_BIN_EXE_quillo"));
    let out = Command::new("sh").args(["-c", &script]).current_dir(&d).env_remove("LLVM_PROFILE_FILE").stdin(Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("image.convert: cannot write out.jpeg: file too large"), "{}\n{}", said, String::from_utf8_lossy(&out.stderr));
    assert!(!d.join("out.jpeg").exists(), "{} bytes", std::fs::metadata(d.join("out.jpeg")).unwrap().len());
    let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains("tmp")).collect();
    assert!(left.is_empty(), "{:?}", left);
}
