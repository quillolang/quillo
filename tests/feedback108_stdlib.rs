//! FEEDBACK108.md, slice H (branch feedback107-109): the standard library's messages, Q-1644 to
//! Q-1657. `int` says too many digits or a fraction, and cuts what it was given at 40 characters;
//! a file where a folder is needed, an image the decoder refuses, a call that finds nothing
//! listening, a misspelled option, options where the headers go, `js` on the server, a pattern from
//! data, `schedule`'s words, a builtin's argument, the OS's errors, a cron line that never runs, a
//! translation's missing value and JSON's mistakes are each said in words, with what and where.
//! The browser says what the server says, where it has the builtin.

mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use quillo::Interp;

fn bin() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into())
}

/// A child under a deadline: (success, stdout, stderr).
fn waited(mut cmd: Command, what: &str) -> (bool, String, String) {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("{} passed its deadline", what);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// A folder of files, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &[u8])]) -> Dir {
        let d = support::temp_dir(&format!("f108h-{}", name));
        for (f, bytes) in files {
            if let Some(p) = Path::new(f).parent() {
                std::fs::create_dir_all(d.join(p)).unwrap();
            }
            std::fs::write(d.join(f), bytes).unwrap();
        }
        Dir(d)
    }

    fn quillo(&self, args: &[&str]) -> (bool, String, String) {
        self.quillo_env(args, &[])
    }

    fn quillo_env(&self, args: &[&str], env: &[(&str, &str)]) -> (bool, String, String) {
        let mut c = Command::new(bin());
        c.args(args).current_dir(&self.0).envs(env.iter().copied());
        waited(c, &format!("quillo {:?}", args))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `quillo run --no-check main.qwe` on `src`, with other files: (stdout, stderr).
fn run_in(name: &str, src: &str, files: &[(&str, &[u8])]) -> (String, String) {
    let mut all: Vec<(&str, &[u8])> = vec![("main.qwe", src.as_bytes())];
    all.extend_from_slice(files);
    let d = Dir::new(name, &all);
    let (_, out, err) = d.quillo(&["run", "--no-check", "main.qwe"]);
    (out, err)
}

/// What `src` printed, line by line.
fn printed(name: &str, src: &str) -> Vec<String> {
    run_in(name, src, &[]).0.lines().map(String::from).collect()
}

/// `quillo check main.qwe`'s diagnostics on `src`.
fn check(name: &str, src: &str) -> String {
    let d = Dir::new(name, &[("main.qwe", src.as_bytes())]);
    let (_, out, err) = d.quillo(&["check", "main.qwe"]);
    format!("{}{}", out, err)
}

/// An error value as `print` writes it.
fn err_of(text: &str) -> String {
    format!("err({:?})", text)
}

/// The run stopped with exactly this message.
#[track_caller]
fn stops(name: &str, src: &str, want: &str) {
    let (out, err) = run_in(name, src, &[]);
    assert!(err.contains(&format!("quillo: {}\n", want)), "want\n  quillo: {}\ngot\n{}{}", want, out, err);
}

// ---- the browser --------------------------------------------------------------------------

fn loaded(src: &str) -> Interp {
    let mut it = Interp::new(".");
    it.load_source(src, "case.qwe").unwrap_or_else(|e| panic!("{}\n{}", e, src));
    it
}

/// What Node prints running `__t` compiled for the browser (stdout and stderr), or None without
/// Node, which is said.
fn browser(body: &str) -> Option<String> {
    browser_with("", body)
}

/// `browser`, after `defs` at the top of the program.
fn browser_with(defs: &str, body: &str) -> Option<String> {
    if !support::node_check() {
        eprintln!("this test needs Node 22+ for the browser's half; only the server's was run");
        return None;
    }
    let it = loaded(&format!("{}\nfn __t() {{\n{}\n}}\n", defs, body));
    let js = quillo::client::test_script(&it, "__t").unwrap_or_else(|e| panic!("{}", e));
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let file = support::temp_dir(&format!("f108h-node-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst))).join("t.cjs");
    std::fs::write(&file, js).unwrap();
    let mut c = Command::new("node");
    c.arg(&file);
    let (_, out, err) = waited(c, "node");
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
    Some(format!("{}{}", out, err).trim().to_string())
}

/// The server prints `want` for `print(<expr>)`, and the browser gives it for `return <expr>`.
#[track_caller]
fn both_say(name: &str, expr: &str, want: &str) {
    let got = printed(name, &format!("print({})\n", expr));
    assert_eq!(got, vec![want.to_string()], "server: {}", expr);
    if let Some(b) = browser(&format!("    return {}", expr)) {
        assert_eq!(b, want, "browser: {}", expr);
    }
}

/// A small HTTP server on 127.0.0.1 that answers each request with `body`, and the headers it was
/// sent (lower case), for each request, through the returned list. Its port.
fn http_server(body: &'static str) -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line.to_ascii_lowercase());
            }
            // The body read, so that closing sends no reset while it is still sent.
            let n = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            let mut body_in = vec![0u8; n];
            let _ = r.read_exact(&mut body_in);
            kept.lock().unwrap().push(head);
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            let _ = s.flush();
        }
    });
    (port, seen)
}

/// A `quillo run` of a folder's main.qwe (`--port 0`, and `opts`), killed when dropped, with
/// what it says on stdout and stderr, line by line.
struct Served {
    _child: support::Guard,
    port: u16,
    lines: std::sync::mpsc::Receiver<String>,
    said: String,
    // Lines said before the port's, which `until` looks at first: a line printed before the
    // listening line (the Limer registration's, from its own thread) was taken while new() waited
    // for the port, and `until` then waited 30 s for one that is said once (a CI race on a96d74e,
    // the 0.8.26 release; branch main).
    early: std::collections::VecDeque<String>,
}

impl Served {
    fn new(dir: &Path, opts: &[&str]) -> Served {
        let mut child = Command::new(bin())
            .args(["run", "main.qwe", "--port", "0"])
            .args(opts)
            .current_dir(dir)
            // For `--register`, which asks for it first.
            .env("LIMER_ADMIN_SECRET", "a secret for the tests, long enough to be one")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let guard = support::Guard::new(child);
        let (tx, rx) = std::sync::mpsc::channel();
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines() {
                let Ok(line) = line else { return };
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { return };
                if tx2.send(line).is_err() {
                    return;
                }
            }
        });
        let mut s = Served { _child: guard, port: 0, lines: rx, said: String::new(), early: Default::default() };
        let mut early = std::collections::VecDeque::new();
        s.port = s
            .until(|l| {
                let port = support::port_said(l);
                if port.is_none() {
                    early.push_back(l.to_string());
                }
                port.is_some()
            })
            .and_then(|l| support::port_said(&l))
            .unwrap_or_else(|| panic!("no port: {}", s.said));
        s.early = early;
        s
    }

    /// The first line `want` takes, within 30 s, or None.
    fn until(&mut self, mut want: impl FnMut(&str) -> bool) -> Option<String> {
        while let Some(l) = self.early.pop_front() {
            if want(&l) {
                return Some(l);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match self.lines.recv_timeout(left) {
                Ok(l) => {
                    self.said.push_str(&l);
                    self.said.push('\n');
                    if want(&l) {
                        return Some(l);
                    }
                }
                Err(_) => return None,
            }
        }
        None
    }
}

/// A port nothing listens on.
fn closed_port() -> u16 {
    loop {
        let p = support::free_port();
        if !support::listening(p) {
            return p;
        }
    }
}

/// A 4×4 red PNG.
fn png() -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for b in bytes {
            c ^= *b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn adler(bytes: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for x in bytes {
            a = (a + *x as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }
    let raw: Vec<u8> = (0..4).flat_map(|_| std::iter::once(0u8).chain([255u8, 0, 0].repeat(4))).collect();
    // Stored (not compressed) deflate: one block.
    let mut z = vec![0x78, 0x01, 1];
    z.extend_from_slice(&(raw.len() as u16).to_le_bytes());
    z.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
    z.extend_from_slice(&raw);
    z.extend_from_slice(&adler(&raw).to_be_bytes());
    let chunk = |t: &[u8], d: &[u8]| {
        let mut c = (d.len() as u32).to_be_bytes().to_vec();
        let mut td = t.to_vec();
        td.extend_from_slice(d);
        c.extend_from_slice(&td);
        c.extend_from_slice(&crc(&td).to_be_bytes());
        c
    };
    let mut ihdr = 4u32.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&4u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(chunk(b"IHDR", &ihdr));
    out.extend(chunk(b"IDAT", &z));
    out.extend(chunk(b"IEND", b""));
    out
}

mod q1644_int_says_why {
    use super::*;

    #[test]
    fn too_many_digits_a_fraction_and_no_number() {
        both_say("q1644-large", "int(\"99999999999999999999\")", &err_of("`int`: \"99999999999999999999\" is too large for an int (at most 9223372036854775807): use `dec(...)`"));
        both_say("q1644-small", "int(\"-99999999999999999999\")", &err_of("`int`: \"-99999999999999999999\" is too small for an int (at least -9223372036854775808): use `dec(...)`"));
        both_say("q1644-frac", "int(\"3.5\")", &err_of("`int`: \"3.5\" is not a whole number: `int(float(s))` drops the fraction, `round(float(s))` rounds it"));
        both_say("q1644-float", "int(\"1e3\")", &err_of("`int`: \"1e3\" is written as a float: `int(float(s))` reads it"));
        both_say("q1644-word", "int(\"abc\")", &err_of("`int`: \"abc\" is not an int"));
        both_say("q1644-empty", "int(\"\")", &err_of("`int`: \"\" is not an int"));
    }

    #[test]
    fn the_text_is_cut_at_40_characters() {
        let forty = "x".repeat(40);
        both_say("q1644-40", &format!("int({:?})", forty), &err_of(&format!("`int`: \"{}\" is not an int", forty)));
        both_say("q1644-41", &format!("int({:?})", "x".repeat(41)), &err_of(&format!("`int`: \"{}…\" (41 characters) is not an int", forty)));
        both_say("q1644-300", "int(repeat(\"x\", 300))", &err_of(&format!("`int`: \"{}…\" (300 characters) is not an int", forty)));
        let e = "é".repeat(40);
        both_say("q1644-uni", &format!("int({:?})", "é".repeat(41)), &err_of(&format!("`int`: \"{}…\" (41 characters) is not an int", e)));
    }

    #[test]
    fn float_and_dec_cut_it_too() {
        let forty = "y".repeat(40);
        both_say("q1644-fl", "float(repeat(\"y\", 50))", &err_of(&format!("`float`: \"{}…\" (50 characters) is not a number", forty)));
        both_say("q1644-dec", "dec(\"abc\")", &err_of("`dec`: \"abc\" is not a decimal"));
    }

    #[test]
    fn what_works_stays() {
        both_say("q1644-ok", "[int(\" 42 \"), int(\"-7\"), int(\"9223372036854775807\"), float(\"2.5\"), dec(\"1.50\")]", "[42, -7, 9223372036854775807, 2.5, 1.50m]");
    }
}

mod q1645_a_file_where_a_folder_goes {
    use super::*;

    #[test]
    fn image_convert_and_write_file_name_the_file() {
        let (out, _) = run_in(
            "q1645",
            "print(image.convert(\"red.png\", \"red.png/x.png\"))\nprint(write_file(\"red.png/x.txt\", \"a\"))\nprint(write_file(\"red.png/deep/x.txt\", \"a\"))\n",
            &[("red.png", &png())],
        );
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            [
                err_of("image.convert: cannot write red.png/x.png: red.png is a file, not a folder").as_str(),
                err_of("write_file: red.png/x.txt: red.png is a file, not a folder").as_str(),
                err_of("write_file: red.png/deep/x.txt: red.png is a file, not a folder").as_str(),
            ]
        );
    }

    #[test]
    fn http_save_names_it_too() {
        let (port, _) = http_server("body");
        let src = format!("print(http.get(\"http://127.0.0.1:{}/\", null, {{ save: \"red.png/x.bin\", timeout: 10 }}))\nprint(http.get(\"http://127.0.0.1:{}/\", null, {{ save: \"out/x.bin\", timeout: 10 }}).bytes)\n", port, port);
        let (out, err) = run_in("q1645-http", &src, &[("red.png", &png())]);
        assert_eq!(out.lines().collect::<Vec<_>>(), [err_of("http: save: cannot write red.png/x.bin: red.png is a file, not a folder").as_str(), "4"], "{}", err);
    }
}

mod q1646_image_errors_name_the_file {
    use super::*;

    #[test]
    fn each_kind_in_words() {
        let mut cut = png();
        cut.truncate(40);
        let (out, err) = run_in(
            "q1646",
            "print(image.info(\"nope.png\"))\nprint(image.info(\"fake.png\"))\nprint(image.info(\"short.gif\"))\nprint(image.info(\"cut.png\"))\nprint(image.info(\".\"))\nprint(image.info(\"notes.txt\"))\nprint(image.convert(\"nope.jpg\", \"o6.png\"))\nprint(image.convert(\"fake.png\", \"o7.png\"))\nprint(image.info(\"red.png\"))\n",
            &[("fake.png", b"hello, this is text"), ("short.gif", b"GIF89a\x04\x00\x04\x00\x80\x00"), ("cut.png", &cut), ("notes.txt", b"plain"), ("red.png", &png())],
        );
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            [
                err_of("image.info: nope.png: no such file").as_str(),
                err_of("image.info: fake.png is not a PNG image (its first bytes are not a PNG's), though its name ends in .png").as_str(),
                err_of("image.info: short.gif: the GIF ends early (cut off or damaged)").as_str(),
                err_of("image.info: cut.png: the PNG ends early (cut off or damaged)").as_str(),
                err_of("image.info: . is a folder, not a file").as_str(),
                err_of("image.info: notes.txt is not a JPEG, PNG, WebP or GIF image").as_str(),
                err_of("image.convert: the source, nope.jpg: no such file").as_str(),
                err_of("image.convert: the source, fake.png is not a PNG image (its first bytes are not a PNG's), though its name ends in .png").as_str(),
                "{ width: 4, height: 4, format: \"png\", alpha: false }",
            ],
            "{}",
            err
        );
    }

    #[test]
    fn save_upload_names_its_target() {
        let d = Dir::new(
            "q1646-upload",
            &[
                ("main.qwe", b"route POST /up = {\n  let r = save_upload(request.files.f, \"red.png/a.png\")\n  print(r)\n  return \"done\"\n}\n"),
                ("red.png", &png()),
            ],
        );
        let mut s = Served::new(&d.0, &[]);
        let body = "--XyZ\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n--XyZ--\r\n";
        let a = support::send(s.port, "POST", "/up", &[("content-type", "multipart/form-data; boundary=XyZ")], body);
        assert_eq!(a.body, "done");
        let want = err_of("save_upload: cannot write red.png/a.png: red.png is a file, not a folder");
        assert_eq!(s.until(|l| l.starts_with("err(")), Some(want), "{}", s.said);
    }
}

mod q1647_network_errors_in_words {
    use super::*;

    #[test]
    fn nothing_listening_and_no_password_shown() {
        let p = closed_port();
        let lines = printed("q1647", &format!("print(http.get(\"http://u:secret@127.0.0.1:{}/x\"))\nprint(http.post(\"http://127.0.0.1:{}/\", \"b\"))\n", p, p));
        assert_eq!(
            lines,
            [
                err_of(&format!("http: http://127.0.0.1:{}/x: connection refused: nothing listens at 127.0.0.1:{}", p, p)),
                err_of(&format!("http: http://127.0.0.1:{}/: connection refused: nothing listens at 127.0.0.1:{}", p, p)),
            ]
        );
    }

    /// Every message of a call keeps the URL's password out: here, too many redirects (found in
    /// review of slice H).
    #[test]
    fn too_many_redirects_show_no_password() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { return };
                let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    line.clear();
                }
                let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: http://u:secret@127.0.0.1:{}/next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", port);
            }
        });
        let lines = printed("q1647-redirects", &format!("print(http.get(\"http://u:secret@127.0.0.1:{}/\", null, {{ redirects: 1, timeout: 10 }}))\n", port));
        assert_eq!(lines, [err_of(&format!("http: http://127.0.0.1:{}/next: more than 1 redirects", port))]);
    }

    /// A server whose certificate an unknown authority signed, or one that expired.
    fn tls_server(expired: bool) -> u16 {
        use rustls::pki_types::PrivateKeyDer;
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name.push(rcgen::DnType::CommonName, "f108h ca");
        let issuer = rcgen::Issuer::new(ca, ca_key);
        let key = rcgen::KeyPair::generate().unwrap();
        let mut sp = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        if expired {
            sp.not_before = rcgen::date_time_ymd(2014, 1, 1);
            sp.not_after = rcgen::date_time_ymd(2015, 4, 12);
        }
        let cert = sp.signed_by(&key, &issuer).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::Pkcs8(key.serialize_der().into()))
            .unwrap();
        let cfg = Arc::new(cfg);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(s) = s else { return };
                let cfg = cfg.clone();
                std::thread::spawn(move || {
                    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
                    let Ok(conn) = rustls::ServerConnection::new(cfg) else { return };
                    let mut tls = rustls::StreamOwned::new(conn, s);
                    let mut b = [0u8; 1024];
                    let _ = tls.read(&mut b);
                });
            }
        });
        port
    }

    #[test]
    fn an_unknown_authority_and_an_expired_certificate() {
        let (unknown, expired) = (tls_server(false), tls_server(true));
        let lines = printed(
            "q1647-tls",
            &format!("print(http.get(\"https://127.0.0.1:{}/\", null, {{ timeout: 10, http: \"1\" }}))\nprint(http.get(\"https://127.0.0.1:{}/\", null, {{ timeout: 10, http: \"1\" }}))\n", unknown, expired),
        );
        assert_eq!(
            lines,
            [
                err_of(&format!("http: https://127.0.0.1:{}/: its certificate is not signed by an authority this machine trusts: give the issuer's PEM as `ca:`", unknown)),
                err_of(&format!("http: https://127.0.0.1:{}/: its certificate expired on 2015-04-12 00:00:00 UTC", expired)),
            ]
        );
    }

    #[test]
    fn a_service_not_there_says_the_address_once() {
        let p = closed_port();
        let d = Dir::new("q1647-svc", &[("main.qwe", b"service risk = \"risk.qwe\"\nroute GET / = str(risk.score(1))\n")]);
        let url = format!("risk=http://127.0.0.1:{}", p);
        let (ok, out, err) = d.quillo_env(&["run", "main.qwe", "--port", "0", "--no-check", "--service-url", &url], &[("QUILLO_SERVICE_SECRET", "a service secret for the tests, long enough")]);
        assert!(!ok);
        assert!(
            err.contains(&format!("main.qwe:1: service risk: risk.qwe is not here, and nothing answers at http://127.0.0.1:{} (connection refused) to give its functions", p)),
            "{}{}",
            out,
            err
        );
    }

    #[test]
    fn registering_with_limer_says_why_once() {
        let p = closed_port();
        let d = Dir::new("q1647-reg", &[("main.qwe", b"route GET / = \"hi\"\n")]);
        let mut s = Served::new(&d.0, &["--register", &format!("http://127.0.0.1:{}", p)]);
        let found = s.until(|l| l.contains("cannot register"));
        assert_eq!(found, Some(format!("quillo: cannot register with limer at http://127.0.0.1:{}: connection refused (trying again)", p)), "{}", s.said);
    }
}

mod q1648_options_misspelled {
    use super::*;

    const CASES: &[(&str, &str)] = &[
        ("print(markdown(\"# x\", {inlin: true}))", "`markdown` has no option `inlin`: it takes `html` and `inline`"),
        ("print(image.convert(\"red.png\", \"o1.png\", {widht: 10}))", "`image.convert` has no option `widht`: it takes `width`, `crop`, `format` and `quality`"),
        ("print(image.convert(\"red.png\", \"o2.png\", {width: \"10\"}))", "`image.convert`: `width` is a whole number of pixels, got \"10\""),
        ("print(image.convert(\"red.png\", \"o3.jpg\", {quality: 500}))", "`image.convert`: `quality` is from 1 to 100, got 500"),
        ("print(image.convert(\"red.png\", \"o3.jpg\", {quality: 0}))", "`image.convert`: `quality` is from 1 to 100, got 0"),
        ("fn f() { print(1) }\nschedule(\"1h\", f, {nme: \"x\"})", "`schedule` has no option `nme`: it takes `name`"),
        ("fn f() { print(1) }\nevery(1000, f, {nam: \"x\"})", "`every` has no option `nam`: it takes `name`"),
        ("print(http.stream(\"http://127.0.0.1:9/\", (c) => print(c), {headers: \"x-a: 1\"}))", "`http.stream`: `headers` is a map of header names to text, got str"),
        ("print(http.stream(\"http://127.0.0.1:9/\", (c) => print(c), {method: 5}))", "`http.stream`: `method` is text, as \"POST\", got int 5"),
    ];

    #[test]
    fn each_is_refused_as_it_runs_and_in_check() {
        for (i, (src, want)) in CASES.iter().enumerate() {
            let d = Dir::new(&format!("q1648-{}", i), &[("main.qwe", src.as_bytes()), ("red.png", &png())]);
            let (_, _, err) = d.quillo(&["run", "--no-check", "main.qwe"]);
            assert!(err.contains(&format!(": {}\n", want)), "run {}\n{}", src, err);
            let (_, out, err) = d.quillo(&["check", "main.qwe"]);
            assert!(format!("{}{}", out, err).contains(&format!("error: {}\n", want)), "check {}\n{}{}", src, out, err);
        }
    }

    #[test]
    fn right_options_stay() {
        let (out, err) = run_in(
            "q1648-ok",
            "print(markdown(\"*x*\", {inline: true, html: false}))\nprint(image.convert(\"red.png\", \"o.jpg\", {width: 2, quality: 100}))\nprint(image.convert(\"red.png\", \"p.jpg\", {quality: 1}))\n",
            &[("red.png", &png())],
        );
        assert_eq!(out.lines().collect::<Vec<_>>(), ["<em>x</em>", "{ width: 2, height: 2 }", "{ width: 4, height: 4 }"], "{}", err);
        let said = check("q1648-ok-check", "fn f() { print(1) }\nschedule(\"1h\", f, {name: \"x\"})\nevery(1000, f, {name: \"y\"})\n");
        assert!(!said.contains("error"), "{}", said);
    }
}

mod q1649_options_where_the_headers_go {
    use super::*;

    #[test]
    fn check_warns_and_the_run_warns_once_a_place() {
        let (port, seen) = http_server("ok");
        let src = format!(
            "for i in [1, 2, 3] {{\n  print(http.get(\"http://127.0.0.1:{}/\", {{timeout: 5, redirects: 0}}).body)\n}}\nprint(http.post(\"http://127.0.0.1:{}/\", \"b\", {{timeout: 5}}).body)\n",
            port, port
        );
        let said = check("q1649-check", &src);
        assert!(said.contains("main.qwe:2: warning: `http.get`'s second argument is the headers, and `timeout` and `redirects` are options: http.get(url, null, { timeout: 5, redirects: 0 })\n"), "{}", said);
        assert!(said.contains("main.qwe:4: warning: `http.post`'s third argument is the headers, and `timeout` is an option: http.post(url, body, null, { timeout: 5 })\n"), "{}", said);
        let (out, err) = run_in("q1649-run", &src, &[]);
        assert_eq!(out.lines().collect::<Vec<_>>(), ["ok", "ok", "ok", "ok"]);
        // Values as `…` as it runs: a header's value may be a key (found in review).
        let get = "quillo: warning: main.qwe:2: `http.get`'s second argument is the headers, and `timeout` and `redirects` are options: http.get(url, null, { timeout: …, redirects: … })\n";
        assert_eq!(err.matches(get).count(), 1, "{}", err);
        assert_eq!(err.matches("warning:").count(), 2, "{}", err);
        // Still sent as headers, as written: the warning changes nothing of the call.
        assert!(seen.lock().unwrap()[0].contains("timeout: 5\r\n"));
    }

    /// A value given in the headers' place is never printed: `key` is an option, and its value a
    /// secret (found in review of slice H).
    #[test]
    fn the_run_shows_no_value() {
        let (port, _) = http_server("ok");
        let src = format!("let k = env(\"F108H_KEY\")\nprint(http.get(\"http://127.0.0.1:{}/\", {{ key: k }}).body)\n", port);
        let d = Dir::new("q1649-secret", &[("main.qwe", src.as_bytes())]);
        let mut c = Command::new(bin());
        c.args(["run", "--no-check", "main.qwe"]).current_dir(&d.0).env("F108H_KEY", "sk-SECRET-123");
        let (_, out, err) = waited(c, "quillo run");
        assert_eq!(out, "ok\n");
        assert!(err.contains("quillo: warning: main.qwe:2: `http.get`'s second argument is the headers, and `key` is an option: http.get(url, null, { key: … })\n"), "{}", err);
        assert!(!err.contains("sk-SECRET"), "{}", err);
    }

    /// Where `quillo check` told of the place before the run, the run says nothing more of it
    /// (found in review of slice H).
    #[test]
    fn a_place_check_told_of_is_told_once() {
        let (port, _) = http_server("ok");
        let src = format!("for i in [1, 2] {{\n  print(http.get(\"http://127.0.0.1:{}/\", {{timeout: 5}}).body)\n}}\n", port);
        let d = Dir::new("q1649-once", &[("main.qwe", src.as_bytes())]);
        let (_, out, err) = d.quillo(&["run", "main.qwe"]);
        assert_eq!(out, "ok\nok\n");
        assert_eq!(err.matches("warning:").count(), 1, "{}", err);
        assert!(err.contains("main.qwe:2: warning: `http.get`'s second argument is the headers, and `timeout` is an option: http.get(url, null, { timeout: 5 })\n"), "{}", err);
    }

    #[test]
    fn real_headers_and_a_header_named_like_no_option_stay_quiet() {
        let said = check("q1649-quiet", "print(http.get(\"http://127.0.0.1:9/\", {authorization: \"x\", timeout: \"5\"}))\nprint(http.get(\"http://127.0.0.1:9/\", {}))\nprint(http.get(\"http://127.0.0.1:9/\", null, {timeout: 5}))\n");
        assert!(!said.contains("warning"), "{}", said);
    }
}

mod q1650_js_on_the_server {
    use super::*;

    const PROGRAM: &str = "fn helper() {\n  return js(\"Date.now\")\n}\nserver fn stamp() {\n  return js_new(\"Date\")\n}\nroute GET / = {\n  let n = js(\"Date.now\")\n  return `n=${n}`\n}\n";

    #[test]
    fn check_says_it_in_a_route_a_server_fn_and_the_top_level() {
        let said = check("q1650-check", PROGRAM);
        assert!(said.contains("main.qwe:5: error: `js_new` calls the browser's JavaScript, and a `server fn` runs on the server: call it in a component's event handler or @mount\n"), "{}", said);
        assert!(said.contains("main.qwe:8: error: `js` calls the browser's JavaScript, and a route runs on the server: call it in a component's event handler or @mount\n"), "{}", said);
        assert_eq!(said.matches("error:").count(), 2, "{}", said);
        let top = check("q1650-top", "print(js(\"Math.max\", 1, 2))\n");
        assert!(top.contains("main.qwe:1: error: `js` calls the browser's JavaScript, and the top level runs on the server: call it in a component's event handler or @mount\n"), "{}", top);
    }

    #[test]
    fn nothing_where_it_runs_in_the_browser() {
        let said = check(
            "q1650-browser",
            "fn helper() {\n  return js(\"Math.random\")\n}\ncomponent Clock() {\n  state t = js(\"Date.now\")\n  let u = helper()\n  <button onclick={() => js(\"alert\", 1)} @mount={() => js(\"console.log\", t)}>{t} {u}</button>\n}\nroute GET / = <Clock/>\n",
        );
        assert!(!said.contains("calls the browser's JavaScript"), "{}", said);
    }

    #[test]
    fn the_run_says_it_where_check_cannot_see() {
        let (_, err) = run_in("q1650-run", "print(js(\"Math.max\", 1, 2))\n", &[]);
        assert!(err.contains("quillo: main.qwe:1: `js` calls the browser's JavaScript, and the top level runs on the server: call it in a component's event handler or @mount\n"), "{}", err);
        let d = Dir::new(
            "q1650-serve",
            &[("main.qwe", b"fn helper() {\n  return js(\"Date.now\")\n}\nserver fn stamp() {\n  return helper()\n}\ncomponent Clock() {\n  state t = helper()\n  <p>{t ?? \"none\"}</p>\n}\nroute GET / = `n=${helper()}`\nroute GET /c = <Clock/>\n")],
        );
        let mut s = Served::new(&d.0, &["--no-check"]);
        assert_eq!(support::send(s.port, "GET", "/", &[], "").status, 500);
        let page = support::send(s.port, "GET", "/c", &[], "");
        assert_eq!(page.status, 200);
        assert!(page.body.contains("<p>none</p>"), "{}", page.body);
        let rpc = support::send(s.port, "POST", "/_quillo/rpc/stamp", &[("content-type", "application/json"), ("sec-fetch-site", "same-origin")], "[]");
        assert_eq!(rpc.status, 500, "{}", rpc.body);
        assert!(!rpc.body.contains("JavaScript"), "production keeps its internals: {}", rpc.body);
        let route = "main.qwe:2: `js` calls the browser's JavaScript, and a route runs on the server: call it in a component's event handler or @mount";
        let rpc_said = "main.qwe:2: `js` calls the browser's JavaScript, and a `server fn` runs on the server: call it in a component's event handler or @mount";
        s.until(|l| l.contains(rpc_said));
        assert!(s.said.contains(route) && s.said.contains(rpc_said), "{}", s.said);
    }
}

mod q1651_a_pattern_from_data {
    use super::*;

    #[track_caller]
    fn says(name: &str, pattern: &str, want: &str) {
        let src = format!("let p = json.parse({:?})\nprint(re.find(\"x\", p))\n", format!("{:?}", pattern));
        stops(name, &src, &format!("main.qwe:2: `re.find`: {}", want));
        if let Some(b) = browser(&format!("    let p = json.parse({:?})\n    return re.find(\"x\", p)", format!("{:?}", pattern))) {
            assert!(b.contains(&format!("`re.find`: {}", want)), "browser\n{}", b);
        }
    }

    #[test]
    fn it_shows_the_pattern_and_the_place() {
        says("q1651-paren", "^[a-z]+@[a-z]+\\.(com|org", "the pattern \"^[a-z]+@[a-z]+\\.(com|org\" has a `(` at character 17 without its `)`");
        says("q1651-close", "ab)", "the pattern \"ab)\" has a `)` at character 3 without its `(`");
        says("q1651-class", "x[abc", "the pattern \"x[abc\" has a `[` at character 2 without its `]`");
        says("q1651-range", "[z-a]", "the pattern \"[z-a]\", at character 1: a range in [...] goes from the lower character to the higher");
        says("q1651-rep", "a{3,1}", "the pattern \"a{3,1}\", at character 2: in {n,m}, n is more than m");
        says("q1651-uni", "é(é", "the pattern \"é(é\" has a `(` at character 2 without its `)`");
        let long = format!("{}(", "a".repeat(45));
        says("q1651-long", &long, &format!("the pattern \"{}…\" (46 characters) has a `(` at character 46 without its `)`", "a".repeat(40)));
    }

    #[test]
    fn a_pattern_that_compiles_stays() {
        assert_eq!(printed("q1651-ok", "let p = json.parse(\"\\\"(com|org)$\\\"\")\nprint(re.find(\"x.org\", p).text)\n"), ["org"]);
    }
}

mod q1652_schedule_and_every_say_what_they_take {
    use super::*;

    #[test]
    fn words_are_no_cron_line() {
        let said = check("q1652", "fn step() { print(1) }\nschedule(\"5 minutes\", step)\nschedule(\"2 hours\", step, {name: \"b\"})\nschedule(\"5 parsecs\", step, {name: \"c\"})\nevery(\"5s\", step)\nevery(\"soon\", step, {name: \"d\"})\n");
        assert!(said.contains("main.qwe:2: error: `schedule`: \"5 minutes\" is neither a duration nor a cron line: write \"5m\" (s, m, h, d, w, y), or 5 fields, \"*/5 * * * *\"\n"), "{}", said);
        assert!(said.contains("main.qwe:3: error: `schedule`: \"2 hours\" is neither a duration nor a cron line: write \"2h\" (s, m, h, d, w, y), or 5 fields, \"*/5 * * * *\"\n"), "{}", said);
        assert!(said.contains("main.qwe:4: error: `schedule`: \"5 parsecs\" is neither a duration nor a cron line: write \"5m\" (s, m, h, d, w, y), or 5 fields, \"*/5 * * * *\"\n"), "{}", said);
        assert!(said.contains("main.qwe:5: error: `every` takes milliseconds as a number, got \"5s\": every(5000, step), or schedule(\"5s\", f)\n"), "{}", said);
        assert!(said.contains("main.qwe:6: error: `every` takes milliseconds as a number, got \"soon\": every(50, step)\n"), "{}", said);
        // One error a call: not the argument's kind besides.
        assert_eq!(said.lines().filter(|l| l.starts_with("main.qwe:5:")).count(), 1, "{}", said);
    }

    #[test]
    fn the_run_says_the_same() {
        stops("q1652-run", "fn step() { print(1) }\nlet s = \"5 minutes\"\nschedule(s, step)\n", "main.qwe:3: `schedule`: \"5 minutes\" is neither a duration nor a cron line: write \"5m\" (s, m, h, d, w, y), or 5 fields, \"*/5 * * * *\"");
    }

    /// A component's `every` is the browser's: text there is one error too, with no `schedule`
    /// (found in review of slice H: the argument's kind was not said there either).
    #[test]
    fn a_components_every_given_text() {
        let said = check("q1652-comp", "component Tick() {\n    state n = 0\n    if true {\n        every(\"5s\", () => { n = n + 1 })\n    }\n    <p>{n}</p>\n}\nroute GET / = <Tick/>\n");
        assert!(said.contains("main.qwe:4: error: `every` takes milliseconds as a number, got \"5s\": every(5000, step)\n"), "{}", said);
        assert_eq!(said.matches("error:").count(), 1, "{}", said);
        let fine = check("q1652-comp-ok", "component Tick() {\n    state n = 0\n    every(5000, () => { n = n + 1 })\n    <p>{n}</p>\n}\nroute GET / = <Tick/>\n");
        assert!(!fine.contains("error"), "{}", fine);
    }

    #[test]
    fn durations_and_cron_lines_stay() {
        let said = check("q1652-ok", "fn step() { print(1) }\nschedule(\"5m\", step)\nschedule(\"*/5 * * * *\", step, {name: \"b\"})\nschedule(\"@daily\", step, {name: \"c\"})\nevery(5000, step, {name: \"d\"})\n");
        assert!(!said.contains("error"), "{}", said);
    }
}

mod q1653_builtin_arguments_name_the_value {
    use super::*;

    #[test]
    fn in_checks_words_with_the_value() {
        stops("q1653-join", "let m = json.parse(\"{\\\"a\\\": 5}\")\nprint(join(m, \",\"))\n", "main.qwe:2: `join`'s `xs` must be list, got map { a: 5 }");
        stops("q1653-upper", "let v = json.parse(\"[5]\")\nprint(upper(v[0]))\n", "main.qwe:2: `upper`'s `s` must be str, got int 5");
        stops("q1653-null", "let v = json.parse(\"[null]\")\nprint(upper(v[0]))\n", "main.qwe:2: `upper`'s `s` must be str, got null");
        stops("q1653-crypto", "let v = json.parse(\"[5]\")\nprint(crypto.sha256(v[0]))\n", "main.qwe:2: `crypto.sha256`'s `text` must be str, got int 5");
        stops("q1653-re", "let v = json.parse(\"[5]\")\nprint(re.find(\"a\", v[0]))\n", "main.qwe:2: `re.find`'s `pattern` must be str, got int 5");
        let long = format!("{{\\\"k\\\": \\\"{}\\\"}}", "z".repeat(60));
        stops("q1653-cut", &format!("let m = json.parse(\"{}\")\nprint(join(m, \",\"))\n", long), &format!("main.qwe:2: `join`'s `xs` must be list, got map {{ k: \"{}…", "z".repeat(34)));
    }

    /// Keeps working: check's own words, which the run's now match (on HEAD too).
    #[test]
    fn check_keeps_its_words() {
        let said = check("q1653-check", "print(upper(5))\n");
        assert!(said.contains("main.qwe:1: error: `upper`'s `s` must be str, got int\n"), "{}", said);
    }

    #[test]
    fn the_browser_names_the_value_too() {
        if let Some(b) = browser("    let m = json.parse(\"{\\\"a\\\": 5}\")\n    return join(m, \",\")") {
            assert!(b.contains("`join`'s `xs` must be list, got map { a: 5 }"), "{}", b);
        }
    }
}

mod q1654_the_os_in_words {
    use super::*;

    #[test]
    fn file_builtins() {
        let (out, err) = run_in(
            "q1654",
            "print(read_file(\".\"))\nprint(read_file(\"nope.txt\"))\nprint(read_file(\"red.png/x.txt\"))\nprint(write_file(\"red.png/x.txt\", \"a\"))\nprint(read_file(\"ok.txt\"))\n",
            &[("red.png", &png()), ("ok.txt", b"fine")],
        );
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            [
                err_of("read_file: . is a folder, not a file").as_str(),
                err_of("read_file: nope.txt: no such file").as_str(),
                err_of("read_file: red.png/x.txt: red.png is a file, not a folder").as_str(),
                err_of("write_file: red.png/x.txt: red.png is a file, not a folder").as_str(),
                "fine",
            ],
            "{}",
            err
        );
        stops("q1654-tr", "translations(\"nolocales\")\n", "main.qwe:1: `translations`: cannot read ./nolocales: no such folder");
    }

    /// A source that is there and cannot be read: the import's line, the program itself and a
    /// `use`, by `check`, `run` and `fix`, with no "(os error 13)" (branch feedback108-rest).
    #[cfg(unix)]
    #[test]
    fn a_source_that_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt;
        // Root reads whatever its mode says.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("this test needs a user that is not root");
            return;
        }
        let d = Dir::new("q1654-locked", &[("imp.qwe", b"import lib/x.qwe use f\nprint(f())\n"), ("use.qwe", b"use \"lib/x.qwe\"\nprint(f())\n"), ("lib/x.qwe", b"fn f() = 1\n"), ("m.qwe", b"print(1)\n"), ("ok.qwe", b"print(2)\n")]);
        for f in ["lib/x.qwe", "m.qwe"] {
            std::fs::set_permissions(d.0.join(f), std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        for (cmd, want) in [
            (["check", "imp.qwe"], "imp.qwe:1: error: cannot read lib/x.qwe: permission denied\n"),
            (["run", "imp.qwe"], "imp.qwe:1: error: cannot read lib/x.qwe: permission denied\n"),
            (["check", "use.qwe"], "use.qwe:1: error: cannot read lib/x.qwe: permission denied\n"),
            (["run", "use.qwe"], "use.qwe:1: error: cannot read lib/x.qwe: permission denied\n"),
            (["fix", "imp.qwe"], "imp.qwe:1: cannot read lib/x.qwe: permission denied\n"),
            (["check", "m.qwe"], "m.qwe: error: cannot read file: permission denied\n"),
            (["run", "m.qwe"], "m.qwe: error: cannot read file: permission denied\n"),
        ] {
            let (ok, out, err) = d.quillo(&cmd);
            let said = format!("{}{}", out, err);
            assert!(!ok && said.contains(want) && !said.contains("os error"), "{:?}: {}", cmd, said);
        }
        // Readable again, it runs.
        std::fs::set_permissions(d.0.join("lib/x.qwe"), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(d.quillo(&["run", "imp.qwe"]).1, "1\n");
        assert_eq!(d.quillo(&["run", "ok.qwe"]).1, "2\n");
    }

    /// A migration's folder or file that cannot be read, in words.
    #[cfg(unix)]
    #[test]
    fn a_migration_that_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("this test needs a user that is not root");
            return;
        }
        let d = Dir::new("q1654-mig", &[("main.qwe", b"db.open(\":memory:\")\nprint(db.migrate(\"m\"))\n"), ("m/001_a.sql", b"create table a (id int);\n"), ("file.qwe", b"db.open(\":memory:\")\nprint(db.migrate(\"file.qwe\"))\n")]);
        let said = |main: &str| {
            let (_, out, err) = d.quillo(&["run", "--no-check", main]);
            format!("{}{}", out, err)
        };
        let mode = |f: &str, m: u32| std::fs::set_permissions(d.0.join(f), std::fs::Permissions::from_mode(m)).unwrap();
        mode("m/001_a.sql", 0o000);
        let one = said("main.qwe");
        assert!(one.contains("001_a.sql: permission denied") && !one.contains("os error"), "{}", one);
        mode("m/001_a.sql", 0o644);
        mode("m", 0o000);
        let folder = said("main.qwe");
        mode("m", 0o755);
        assert!(folder.contains("cannot read") && folder.contains("permission denied") && !folder.contains("os error"), "{}", folder);
        let file = said("file.qwe");
        assert!(file.contains("file.qwe: it is a file, not a folder") && !file.contains("os error"), "{}", file);
        assert!(said("main.qwe").contains("001_a.sql"));
    }

    #[test]
    fn a_missing_program_is_said_one_way() {
        let d = Dir::new("q1654-cmd", &[("other.qwe", b"print(1)\n")]);
        let here = d.0.canonicalize().unwrap();
        for cmd in [&["run", "nope.qwe"][..], &["check", "nope.qwe"], &["mcp", "nope.qwe"], &["docs", "nope.qwe"], &["confirm", "nope.qwe"], &["test", "nope.qwe"], &["build", "nope.qwe"], &["nope.qwe"], &["run", "--port", "0", "nope.qwe"]] {
            let (ok, out, err) = d.quillo(cmd);
            assert!(!ok);
            let said = format!("{}{}", out, err);
            let want = [format!("quillo: there is no nope.qwe here (in {})\n", here.display()), format!("quillo: there is no nope.qwe here (in {})\n", d.0.display())];
            assert!(want.iter().any(|w| said == *w), "{:?}: {}", cmd, said);
        }
        // A program that is there runs.
        assert_eq!(d.quillo(&["run", "other.qwe"]).1, "1\n");
    }

    #[test]
    fn listening_says_what_to_do() {
        let d = Dir::new("q1654-listen", &[("main.qwe", b"route GET / = \"hi\"\n")]);
        let held = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = held.local_addr().unwrap().port().to_string();
        let (_, _, err) = d.quillo(&["run", "main.qwe", "--port", &p]);
        assert!(err.contains(&format!("quillo: cannot listen on 127.0.0.1:{}: another program has that port: give another with --port, or --port 0 for any free one\n", p)), "{}", err);
        let (_, _, err) = d.quillo(&["run", "main.qwe", "--host", "999.1.1.1", "--port", "47124"]);
        assert!(err.contains("quillo: --host 999.1.1.1 is not an address or a host name this machine knows\n"), "{}", err);
        drop(held);
    }
}

mod q1655_a_cron_line_that_never_runs {
    use super::*;

    #[test]
    fn days_no_month_has() {
        let said = check(
            "q1655",
            "fn f() { print(1) }\nschedule(\"* * 31 2 *\", f, {name: \"a\"})\nschedule(\"0 0 31 4,6,9,11 *\", f, {name: \"b\"})\nschedule(\"0 0 30,31 2 *\", f, {name: \"c\"})\n",
        );
        assert!(said.contains("main.qwe:2: error: `schedule`: \"* * 31 2 *\" never runs: February has no day 31\n"), "{}", said);
        assert!(said.contains("main.qwe:3: error: `schedule`: \"0 0 31 4,6,9,11 *\" never runs: April, June, September and November have no day 31\n"), "{}", said);
        assert!(said.contains("main.qwe:4: error: `schedule`: \"0 0 30,31 2 *\" never runs: February has no day 30\n"), "{}", said);
        stops("q1655-run", "fn f() { print(1) }\nlet c = \"* * 31 2 *\"\nschedule(c, f)\n", "main.qwe:3: `schedule`: \"* * 31 2 *\" never runs: February has no day 31");
    }

    #[test]
    fn those_that_run_stay() {
        // February 29th in a leap year, a month with the day, and a weekday that may match.
        let said = check("q1655-ok", "fn f() { print(1) }\nschedule(\"0 0 29 2 *\", f, {name: \"a\"})\nschedule(\"0 0 31 2,3 *\", f, {name: \"b\"})\nschedule(\"0 0 31 2 1\", f, {name: \"c\"})\nschedule(\"0 0 * 2 *\", f, {name: \"d\"})\n");
        assert!(!said.contains("error"), "{}", said);
    }
}

mod q1656_a_translation_missing_its_value {
    use super::*;

    const SRC: &str = "translations({en: {hi: \"Hi {name}\", bye: \"Bye {name} {x}\", plain: \"Plain\"}})\nprint(t(\"hi\", {nam: \"x\"}))\nprint(t(\"hi\", {nam: \"x\"}))\nprint(t(\"bye\", {name: \"y\"}))\nprint(t(\"hi\", {name: \"ok\"}))\nprint(t(\"plain\", {a: 1}))\n";

    #[test]
    fn check_warns_where_both_are_written() {
        let said = check("q1656-check", SRC);
        assert!(said.contains("main.qwe:2: warning: translation `hi` (en) uses {name}, and `t(\"hi\", …)` gives no `name` (it gives `nam`)\n"), "{}", said);
        assert!(said.contains("main.qwe:4: warning: translation `bye` (en) uses {x}, and `t(\"bye\", …)` gives no `x` (it gives `name`)\n"), "{}", said);
        assert_eq!(said.matches("warning: translation").count(), 3, "{}", said);
    }

    /// A key written out with no values at all, whose text has a placeholder: `t("hi")` showed
    /// "Hi {name}" and neither check nor the run said so (branch feedback108-rest). Said once a
    /// call, by check alone; nothing where the text has none, the values are not written out, or the
    /// key is not the table's.
    #[test]
    fn check_warns_where_no_values_are_given() {
        let src = "translations({en: {hi: \"Hi {name}\", plain: \"Plain\", odd: \"{} { a } {\", é: \"é {n}\"}, fr: {hi: \"Salut\"}})\nlet vals = {name: \"a\"}\nprint(t(\"hi\"))\nprint(t(\"plain\"))\nprint(t(\"odd\"))\nprint(t(\"nope\"))\nprint(t(\"hi\", vals))\nprint(t(\"hi\", {}))\nprint(t(\"é\"))\nlet k = \"hi\"\nprint(t(k))\n";
        let said = check("q1656-none", src);
        for line in [3, 8] {
            assert!(said.contains(&format!("main.qwe:{}: warning: translation `hi` (en) uses {{name}}, and `t(\"hi\", …)` gives no `name` (it gives none)\n", line)), "{}", said);
        }
        assert!(said.contains("main.qwe:9: warning: translation `é` (en) uses {n}, and"), "{}", said);
        assert_eq!(said.matches("warning: translation").count(), 3, "{}", said);
        let (out, err) = run_in("q1656-none-run", src, &[]);
        assert_eq!(out.lines().collect::<Vec<_>>(), ["Hi {name}", "Plain", "{} { a } {", "nope", "Hi a", "Hi {name}", "é {n}", "Hi {name}"]);
        assert!(!err.contains("gives no `n`"), "{}", err);
    }

    /// Where check told of the key, the run says nothing more (found in review of slice H).
    #[test]
    fn a_key_check_told_of_is_told_once() {
        let d = Dir::new("q1656-once", &[("main.qwe", SRC.as_bytes())]);
        let (_, _, err) = d.quillo(&["run", "main.qwe"]);
        assert_eq!(err.matches("warning:").count(), 3, "{}", err);
        assert!(!err.contains("quillo: warning: translation"), "{}", err);
    }

    #[test]
    fn the_run_logs_once_a_key() {
        let (out, err) = run_in("q1656-run", SRC, &[]);
        assert_eq!(out.lines().collect::<Vec<_>>(), ["Hi {name}", "Hi {name}", "Bye y {x}", "Hi ok", "Plain"]);
        let hi = "quillo: warning: translation `hi` (en) uses {name}, and `t(\"hi\", …)` gives no `name` (it gives `nam`)\n";
        assert_eq!(err.matches(hi).count(), 1, "{}", err);
        assert_eq!(err.matches("warning:").count(), 2, "{}", err);
    }

    #[test]
    fn the_browser_says_it_in_its_console() {
        if !support::node_check() {
            eprintln!("this test needs Node 22+");
            return;
        }
        // The table as a page gives it to the browser.
        let it = loaded("translations({en: {hi: \"Hi {name}\"}})\nfn __t() {\n    return [t(\"hi\", {nam: \"x\"}), t(\"hi\", {nam: \"x\"})]\n}\n");
        let words = it.site.i18n.as_ref().unwrap().browser_json("en", None);
        let js = format!("globalThis.window = {{ [Symbol.for(\"quillo\")]: {{ i18n: {} }} }};\n{}", words, quillo::client::test_script(&it, "__t").unwrap());
        let file = support::temp_dir("f108h-node-t").join("t.cjs");
        std::fs::write(&file, js).unwrap();
        let mut c = Command::new("node");
        c.arg(&file);
        let (_, out, err) = waited(c, "node");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
        let b = format!("{}{}", out, err);
        {
            assert!(b.contains("[\"Hi {name}\", \"Hi {name}\"]"), "{}", b);
            assert!(b.contains("translation `hi` (en) uses {name}, and `t(\"hi\", …)` gives no `name` (it gives `nam`)"), "{}", b);
            assert_eq!(b.matches("uses {name}").count(), 1, "{}", b);
        }
    }
}

mod q1657_json_parse_in_words {
    use super::*;

    #[test]
    fn each_mistake_and_where() {
        for (text, want) in [
            ("", "invalid JSON: the text is empty"),
            ("   ", "invalid JSON: the text is empty"),
            ("[1,2", "invalid JSON: the text ends inside a list, at line 1, column 4"),
            ("{bad", "invalid JSON: a key is written in double quotes, at line 1, column 2: {\"bad\": …}"),
            ("{\"a\": 1,}", "invalid JSON: a comma before `}` is not JSON, at line 1, column 9"),
            ("[1,]", "invalid JSON: a comma before `]` is not JSON, at line 1, column 4"),
            ("{'a': 1}", "invalid JSON: a key is written in double quotes, at line 1, column 2: {\"a\": …}"),
            ("[1] x", "invalid JSON: more text after the value, at line 1, column 5"),
            ("\"abc", "invalid JSON: the text ends inside a string, at line 1, column 4"),
            ("01", "invalid JSON: `01` is not a number as JSON writes one, at line 1, column 1"),
            ("{\"a\" 1}", "invalid JSON: a `:` goes between a key and its value, at line 1, column 6"),
            ("[\"é\",\n  {\"x\": tru}]", "invalid JSON: `tru` is not a value: text is written in double quotes, at line 2, column 9"),
            ("{\"a\": [1, 2}", "invalid JSON: a `,` or `]` goes after an item of a list, at line 1, column 12"),
            // What is there, not a comma (found in review of slice H).
            ("{\"a\":}", "invalid JSON: a value is missing after `:`, at line 1, column 6"),
            ("]", "invalid JSON: `]` with no list open, at line 1, column 1"),
            ("[}", "invalid JSON: `}` with no map open, at line 1, column 2"),
            ("[1,}", "invalid JSON: `}` with no map open, at line 1, column 4"),
        ] {
            both_say("q1657", &format!("json.parse({:?})", text), &err_of(want));
        }
    }

    #[test]
    fn what_parses_stays() {
        both_say("q1657-ok", "json.parse(\"{\\\"a\\\": [1, 2.5, \\\"é\\\", true, null]}\")", "{ a: [1, 2.5, \"é\", true, null] }");
    }
}
