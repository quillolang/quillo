//! FEEDBACK116.md: `--secure`. Q-1853 first, as no security warning can become an error while
//! one of them is said of code that is right: the open-redirect warning follows the program's
//! own function, and is quiet where each value it can answer is a path of this site. Branch
//! feedback116.

mod support;

const REDIRECT: &str = "(open redirect)";

/// A program of several files in a folder of its own; the first is `main.qwe`.
fn folder(name: &str, files: &[(&str, String)]) -> std::path::PathBuf {
    let d = support::temp_dir(&format!("f116-{}", name));
    for (path, text) in files {
        std::fs::write(d.join(path), text).unwrap();
    }
    d
}

/// What `quillo check` says of it, each with its file's name and line.
fn said_of(d: &std::path::Path) -> Vec<String> {
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), quillo::check::Options::default());
    a.diagnostics.iter().map(|x| format!("{}:{}: {}", std::path::Path::new(&x.file).file_name().unwrap().to_string_lossy(), x.line, x.message)).collect()
}

fn said(name: &str, src: &str) -> Vec<String> {
    said_of(&folder(name, &[("main.qwe", src.to_string())]))
}

/// The open-redirect warnings of a program whose helper is `helper` and whose route answers
/// `redirect({call})`; the route is on the line after the helper's last.
fn redirects(name: &str, helper: &str, call: &str) -> Vec<String> {
    let src = format!("{helper}\nroute POST /go {{ form: {{ next: str }} }} = redirect({call})\n");
    said(name, &src).into_iter().filter(|m| m.contains(REDIRECT)).collect()
}

#[test]
fn q1853_a_helper_that_answers_local_path_is_not_warned_of() {
    // The bank's, the report's example: the warning's own advice, in a function.
    for (name, helper) in [
        ("coalesce", "fn safe_next(next) -> str = local_path(next) ?? \"/\""),
        ("block", "fn safe_next(next) -> str {\n    local_path(next) ?? \"/desk\"\n}"),
        ("return", "fn safe_next(next) -> str {\n    return local_path(next) ?? \"/\"\n}"),
        ("private", "private fn safe_next(n) -> str = local_path(n) ?? \"/book\""),
        ("early", "fn safe_next(next) -> str {\n    if next == null { return \"/\" }\n    local_path(next) ?? \"/\"\n}"),
        ("if", "fn safe_next(next) -> str = if next == \"\" { \"/\" } else { local_path(next) ?? \"/\" }"),
        ("template", "fn safe_next(next) -> str = `/back/${next}`"),
        ("add", "fn safe_next(next) -> str = \"/back/\" + next"),
    ] {
        assert_eq!(redirects(&format!("lp-{name}"), helper, "safe_next(next)"), Vec::<String>::new(), "{}", helper);
    }
}

#[test]
fn q1853_a_helper_that_answers_written_paths_is_not_warned_of() {
    // The coop's and the shifts' `home_of`.
    let helper = "fn home_of(role: str) -> str = match role { \"manager\" => \"/manpower\", \"supervisor\" => \"/team\", _ => \"/me\" }";
    assert_eq!(redirects("match", helper, "home_of(next)"), Vec::<String>::new());
    // One helper through another, and either of two in the route (the coop's sign-in).
    let two = format!("{helper}\nfn safe_next(next) -> str = local_path(next) ?? \"/\"\nfn after(next) -> str = if next == \"\" {{ home_of(next) }} else {{ safe_next(next) }}");
    assert_eq!(redirects("through", &two, "after(next)"), Vec::<String>::new());
    assert_eq!(redirects("either", &two, "next != \"/\" ? safe_next(next) : home_of(next)"), Vec::<String>::new());
}

#[test]
fn q1853_a_helper_that_may_answer_what_it_was_given_is_still_warned_of() {
    for (name, helper) in [
        // The parameter, whole.
        ("same", "fn safe_next(next) -> str = next"),
        // On one path of two.
        ("one-path", "fn safe_next(next) -> str = if next == \"\" { \"/\" } else { next }"),
        ("one-arm", "fn safe_next(next) -> str = match next { \"a\" => \"/a\", other => other }"),
        ("fallback", "fn safe_next(next) -> str = local_path(next) ?? next"),
        // At a `return` before a safe end, and at one in a loop, which is not followed.
        ("early", "fn safe_next(next) -> str {\n    if next != \"\" { return next }\n    \"/\"\n}"),
        ("loop", "fn safe_next(next) -> str {\n    for x in [next] { return x }\n    \"/\"\n}"),
        // A bare `return` and an `if` with no `else` answer null.
        ("bare", "fn safe_next(next) {\n    if next == \"\" { return }\n    \"/\"\n}"),
        // Through a local, a text that does not start at this site, a value's method.
        ("local", "fn safe_next(next) -> str {\n    let n = local_path(next) ?? \"/\"\n    n\n}"),
        ("template", "fn safe_next(next) -> str = `${next}/back`"),
        ("add", "fn safe_next(next) -> str = next + \"/back\""),
        ("two-slashes", "fn safe_next(next) -> str = `//${next}`"),
        ("method", "fn safe_next(next) -> str = next.trim()"),
        // Another helper that is not safe.
        ("through", "fn raw(n) -> str = n\nfn safe_next(next) -> str = raw(next)"),
    ] {
        let w = redirects(&format!("bad-{name}"), helper, "safe_next(next)");
        assert_eq!(w.len(), 1, "{}: {:?}", helper, w);
        assert!(w[0].contains("`redirect` target comes from a value"), "{}", w[0]);
    }
}

#[test]
fn q1853_a_name_the_helper_binds_is_not_the_builtin_or_the_programs_function() {
    for (name, helper) in [
        // `local_path` here is the parameter, a function the caller chose.
        ("param", "fn safe_next(next, local_path) -> str = local_path(next)"),
        ("let", "fn safe_next(next) -> str {\n    let local_path = (x) => x\n    local_path(next)\n}"),
        ("arm", "fn safe_next(next) -> str = match [(x) => x] { [local_path] => local_path(next), _ => \"/\" }"),
        // `home` is the program's safe function, and inside `safe_next` a local of that name.
        ("own", "fn home(n) -> str = \"/\"\nfn safe_next(next) -> str {\n    let home = (x) => x\n    home(next)\n}"),
    ] {
        let w = redirects(&format!("bound-{name}"), helper, "safe_next(next)");
        assert_eq!(w.len(), 1, "{}: {:?}", helper, w);
    }
    // A name bound in one arm or block is the builtin again after it.
    let after = "fn safe_next(next) -> str = match next { \"a\" => \"/a\", local_path => \"/b\" } ?? local_path(next) ?? \"/\"";
    assert_eq!(redirects("after-arm", after, "safe_next(next)"), Vec::<String>::new());
}

#[test]
fn q1853_a_helper_that_calls_itself_ends_and_is_warned_of() {
    // Each answer of it is itself: nothing is known, and the check ends.
    let w = redirects("self", "fn safe_next(next) -> str = safe_next(next)", "safe_next(next)");
    assert_eq!(w.len(), 1, "{:?}", w);
    let w = redirects("pair", "fn a(n) -> str = b(n)\nfn b(n) -> str = a(n)", "a(next)");
    assert_eq!(w.len(), 1, "{:?}", w);
    // One that ends at a written path on one arm and at itself on the other is not followed to
    // its end either.
    let w = redirects("half", "fn up(n) -> str = if n == \"\" { \"/\" } else { up(n) }", "up(next)");
    assert_eq!(w.len(), 1, "{:?}", w);
}

#[test]
fn q1853_the_callers_own_local_of_the_helpers_name_is_still_warned_of() {
    // In the route `safe_next` is a local: the program's function of that name is not what is called.
    let src = "fn safe_next(next) -> str = local_path(next) ?? \"/\"\nroute POST /go { form: { next: str } } {\n    let safe_next = (x) => x\n    redirect(safe_next(next))\n}\n";
    let w: Vec<String> = said("caller-local", src).into_iter().filter(|m| m.contains(REDIRECT)).collect();
    assert_eq!(w.len(), 1, "{:?}", w);
    assert!(w[0].starts_with("main.qwe:4: "), "{}", w[0]);
}

#[test]
fn q1853_a_location_header_through_a_helper_and_a_helper_from_another_file() {
    let helper = "fn safe_next(next) -> str = local_path(next) ?? \"/\"";
    let src = format!("{helper}\nroute POST /go {{ form: {{ next: str }} }} = respond(303, \"\", {{ headers: {{ location: safe_next(next) }} }})\n");
    assert_eq!(said("location", &src).into_iter().filter(|m| m.contains(REDIRECT)).collect::<Vec<_>>(), Vec::<String>::new());
    let raw = "fn raw(next) -> str = next";
    let src = format!("{raw}\nroute POST /go {{ form: {{ next: str }} }} = respond(303, \"\", {{ headers: {{ location: raw(next) }} }})\n");
    let w: Vec<String> = said("location-raw", &src).into_iter().filter(|m| m.contains(REDIRECT)).collect();
    assert_eq!(w.len(), 1, "{:?}", w);
    assert!(w[0].contains("`respond` `location` header comes from a value"), "{}", w[0]);
    // The apps keep it in lib/auth.qwe.
    for (name, lib, n) in [("file-safe", helper, 0), ("file-raw", "fn safe_next(next) -> str = next", 1)] {
        let d = folder(name, &[
            ("main.qwe", "import auth.qwe use safe_next\nroute POST /go { form: { next: str } } = redirect(safe_next(next))\n".to_string()),
            ("auth.qwe", format!("{lib}\n")),
        ]);
        let w: Vec<String> = said_of(&d).into_iter().filter(|m| m.contains(REDIRECT)).collect();
        assert_eq!(w.len(), n, "{}: {:?}", lib, w);
    }
}

#[test]
fn q1853_a_helper_nested_as_deep_as_the_parser_takes_is_read() {
    // 200 `if`s deep, safe at every end: read without the stack ending (a debug build's too).
    let mut body = String::from("local_path(next) ?? \"/\"");
    for _ in 0..200 {
        body = format!("if next == \"\" {{ \"/\" }} else {{ {body} }}");
    }
    let helper = format!("fn safe_next(next) -> str = {body}");
    assert_eq!(redirects("deep", &helper, "safe_next(next)"), Vec::<String>::new());
    // And unsafe at the innermost end: found there.
    let mut body = String::from("next");
    for _ in 0..200 {
        body = format!("if next == \"\" {{ \"/\" }} else {{ {body} }}");
    }
    let helper = format!("fn safe_next(next) -> str = {body}");
    assert_eq!(redirects("deep-raw", &helper, "safe_next(next)").len(), 1);
}

// ---- Q-1852: each warning of a security risk is marked, and an error under `--secure` ----------

use quillo::check::{Concern, Options, Severity, SECURE_MARK};

/// What a check with `opts` finds in `src`: each finding's line, severity, mark and words.
fn found(name: &str, src: &str, opts: Options) -> Vec<(u32, Severity, Concern, String)> {
    let d = folder(name, &[("main.qwe", src.to_string())]);
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), opts);
    a.diagnostics.iter().map(|x| (x.line, x.severity, x.kind, x.message.clone())).collect()
}

/// Each security warning: a name, a program that has it once, the line it is on and words of it.
const SECURITY: &[(&str, &str, u32, &str)] = &[
    ("sql", "route GET /find ? { q: str } = db.query(\"select body from notes where body like '%\" + q + \"%'\")\n", 1, "with SQL built from values"),
    ("host", "route GET /get ? { u: str } = http.get(u)\n", 1, "the host `http.get` goes to comes from a value"),
    ("redirect", "route POST /go { form: { next: str } } = redirect(next)\n", 1, "`redirect` target comes from a value"),
    ("location", "route POST /go { form: { next: str } } = respond(303, \"\", { headers: { location: next } })\n", 1, "`respond` `location` header comes from a value"),
    ("style", "route GET /s ? { c: str } = <p style={\"color: \" + c}>x</p>\n", 1, "`style` built from values with `+`"),
    ("style-tag", "route GET /s ? { c: str } = <style>{\".a { color: \" + c + \" }\"}</style>\n", 1, "`<style>` with CSS built from values"),
    ("tenant", "tenant_from(\"example.com\")\nlet last_seen = \"nobody\"\nroute GET /peek {\n    last_seen = str(tenant())\n    \"x\"\n}\n", 4, "is one copy for every tenant"),
    ("key", "let k = \"ql_live_0123456789abcdef\"\nroute GET / = \"x\"\n", 1, "this looks like a license key written in source code"),
    ("file", "route GET /static/*path = file(\"public/\" + path)\n", 1, "`file` serves the one file it is given, whatever its name"),
    ("upload", "route POST /a { let f = request.files.doc\n  save_upload(f, f.filename) }\n", 2, "the file is saved under the name the visitor gave"),
    ("cache", "route GET /me = respond(200, str(session().user), { \"cache-control\": \"public, max-age=60\" })\n", 1, "its `cache-control` lets a shared cache keep the answer"),
    ("secret", "service billing = \"https://billing.example\" { auth: { oauth: { client_secret: \"abc\" } } }\n", 1, "its `client_secret` is written in the source"),
    ("idempotent", "let u = \"https://example.com/x\"\nroute POST /post = idempotent(() => str(http.post(u, { a: 1 })))\n", 2, "`idempotent` reaches `http.post`"),
    ("media", "route GET /login ? { user: str } = set_session({ user: user })\nmedia.on(\"call:*\", { publish: (peer) => session().user != null, watch: (peer, name) => name != \"\" })\n", 2, "never reads which stream is asked for"),
    ("table", "server fn f(t: str) with db {\n    return db.query(`select * from ${sql_name(t)}`)\n}\n", 2, "the caller chooses the table `f` reads or writes"),
    ("state", "fn key() {\n    return env(\"API_KEY\") ?? \"none\"\n}\nstate k = key()\ncomponent Badge() {\n    <p>{k}</p>\n}\nroute GET / = <html><body><Badge/></body></html>\n", 4, "`k` is a page state that <Badge> reads"),
    ("get", "route GET /del/:id(int) {\n    if session().user == null { return \"no\" }\n    db.exec(\"delete from notes where id = ?\", id)\n    \"ok\"\n}\n", 1, "writes (`db.exec(\"delete from notes where id = ?\")`) and reads who the visitor is"),
    // Three with the same write are said once, at the write.
    (
        "get-three",
        "fn gone(id) with db {\n    db.exec(\"delete from notes where id = ?\", id)\n    \"ok\"\n}\nroute GET /a/:id(int) = session().user == null ? \"no\" : gone(id)\nroute GET /b/:id(int) = session().user == null ? \"no\" : gone(id)\nroute GET /c/:id(int) = session().user == null ? \"no\" : gone(id)\n",
        2,
        "is done by 3 GET routes that read who the visitor is",
    ),
    (
        "guard",
        "fn admins(r) = r.headers[\"x-role\"] == \"admin\" ? r : reply 403 \"admins only\"\nserver fn ban(name: str) = `banned ${name}`\ncomponent Users() {\n    <button @click={() => ban(\"a\")}>ban</button>\n}\nroutes /admin | admins {\n    route GET /users = <html><body><Users/></body></html>\n}\n",
        2,
        "but a group guards its routes, not the server fns their pages call",
    ),
];

#[test]
fn q1852_each_security_warning_is_marked_and_keeps_its_words_and_its_line() {
    for (name, src, line, words) in SECURITY {
        let all = found(&format!("mark-{name}"), src, Options::default());
        let of: Vec<_> = all.iter().filter(|d| d.3.contains(words)).collect();
        assert_eq!(of.len(), 1, "{}: {:?}", name, all);
        let (at, severity, kind, said) = of[0];
        // A warning as before, on its line, with nothing added to its words; and marked.
        assert_eq!((*at, *severity, *kind), (*line, Severity::Warning, Concern::Security), "{}: {}", name, said);
        assert!(!said.contains("--secure"), "{}", said);
        // Nothing else in these programs is marked.
        let others: Vec<_> = all.iter().filter(|d| d.2 == Concern::Security && !d.3.contains(words)).collect();
        assert!(others.is_empty(), "{}: {:?}", name, others);
    }
}

#[test]
fn q1852_under_secure_each_is_an_error_with_the_same_words_and_the_mark_after_them() {
    for (name, src, line, words) in SECURITY {
        let plain = found(&format!("plain-{name}"), src, Options::default());
        let before = plain.iter().find(|d| d.3.contains(words)).unwrap_or_else(|| panic!("{}: {:?}", name, plain));
        let all = found(&format!("secure-{name}"), src, Options { secure: true, ..Options::default() });
        let of: Vec<_> = all.iter().filter(|d| d.3.contains(words)).collect();
        assert_eq!(of.len(), 1, "{}: {:?}", name, all);
        let (at, severity, kind, said) = of[0];
        assert_eq!((*at, *severity, *kind), (*line, Severity::Error, Concern::Security), "{}: {}", name, said);
        assert_eq!(*said, format!("{}{}", before.3, SECURE_MARK), "{}", name);
        assert_eq!(SECURE_MARK, " (--secure)");
        // What is not a security risk is as it was: the same findings, as grave as before.
        let rest = |v: &[(u32, Severity, Concern, String)]| v.iter().filter(|d| d.2 == Concern::Plain).cloned().collect::<Vec<_>>();
        assert_eq!(rest(&all), rest(&plain), "{}", name);
    }
}

#[test]
fn q1852_a_warning_that_is_not_of_security_stays_a_warning_under_secure() {
    // An unused variable, a link no route answers, an image with no `alt`, an error dropped,
    // a GET that writes and reads no one (a prefetch's matter), a transaction that oversells.
    let src = "fn f() {\n    let unused = 1\n    2\n}\nroute GET / = <html><body><a href=\"/nowhere\">x</a><img src=\"/a.png\"></body></html>\nroute GET /count {\n    db.exec(\"update hits set n = n + 1\")\n    \"ok\"\n}\nroute POST /buy {\n    let r = db.transaction(() => {\n        let e = db.one(\"select sold, total from events where id = 1\")\n        if e.sold >= e.total { return err(\"sold out\") }\n        db.exec(\"update events set sold = sold + 1 where id = 1\")\n        \"ok\"\n    })\n    str(r)\n}\n";
    let plain = found("not-security", src, Options::default());
    let secure = found("not-security-secure", src, Options { secure: true, ..Options::default() });
    assert_eq!(plain, secure);
    assert!(plain.len() >= 5, "{:?}", plain);
    for (_, severity, kind, said) in &plain {
        assert_eq!((*severity, *kind), (Severity::Warning, Concern::Plain), "{}", said);
    }
    for words in ["unused variable `unused`", "no route answers", "has no `alt`", "is not declared `route writes`", "with no lock and no `isolation`"] {
        assert!(plain.iter().any(|d| d.3.contains(words)), "{}: {:?}", words, plain);
    }
}

#[test]
fn q1852_a_get_that_writes_and_reads_no_one_is_a_prefetchs_matter_and_stays_a_warning() {
    // One route, three with the same write (said once), and an offline page that writes.
    let src = "fn bump() with db {\n    db.exec(\"update hits set n = n + 1\")\n    \"ok\"\n}\nroute GET /a = bump()\nroute GET /b = bump()\nroute GET /c = bump()\nroute GET /one {\n    db.exec(\"update seen set n = n + 1\")\n    \"ok\"\n}\nroute offline writes GET /kept = bump()\n";
    let plain = found("prefetch", src, Options::default());
    let secure = found("prefetch-secure", src, Options { secure: true, ..Options::default() });
    assert_eq!(plain, secure);
    for words in ["is done by 3 GET routes not declared `route writes`", "`GET /one` writes", "`route offline writes GET /kept`"] {
        let of: Vec<_> = plain.iter().filter(|d| d.3.contains(words)).collect();
        assert_eq!(of.len(), 1, "{}: {:?}", words, plain);
        assert_eq!((of[0].1, of[0].2), (Severity::Warning, Concern::Plain), "{}", of[0].3);
    }
}

#[test]
fn q1852_a_program_with_no_security_warning_is_the_same_under_secure() {
    for src in ["", "route GET / = \"hello\"\n", "route POST /go { form: { next: str } } = redirect(local_path(next) ?? \"/\")\n", "route GET /find ? { q: str } = db.query(\"select body from notes where body like ?\", q)\n"] {
        let plain = found("clean", src, Options::default());
        let secure = found("clean-secure", src, Options { secure: true, ..Options::default() });
        assert_eq!(plain, secure, "{}", src);
        assert!(plain.iter().all(|d| d.2 == Concern::Plain), "{:?}", plain);
    }
}

#[test]
fn q1852_several_at_once_and_one_through_another_file_are_each_an_error() {
    // Two on one line, one in a file the program takes: each is said once, as an error.
    let d = folder("several", &[
        ("main.qwe", "import lib.qwe use find\nroute POST /go { form: { next: str, u: str } } = redirect(str(http.get(u)) + next)\nroute GET /f ? { q: str } = find(q)\n".to_string()),
        ("lib.qwe", "fn find(q: str) with db = db.query(\"select 1 where a = '\" + q + \"'\")\n".to_string()),
    ]);
    let a = quillo::check::check_file_opts(&d.join("main.qwe"), std::collections::HashMap::new(), Options { secure: true, ..Options::default() });
    let errors: Vec<String> = a.diagnostics.iter().filter(|x| x.kind == Concern::Security).map(|x| format!("{}:{}: {:?}: {}", std::path::Path::new(&x.file).file_name().unwrap().to_string_lossy(), x.line, x.severity, x.message)).collect();
    assert_eq!(errors.len(), 3, "{:?}", errors);
    assert!(errors.iter().all(|e| e.contains(": Error: ") && e.ends_with(SECURE_MARK)), "{:?}", errors);
    assert!(errors.iter().any(|e| e.starts_with("lib.qwe:1: ") && e.contains("SQL injection")), "{:?}", errors);
    assert!(errors.iter().any(|e| e.starts_with("main.qwe:2: ") && e.contains("open redirect")), "{:?}", errors);
    assert!(errors.iter().any(|e| e.starts_with("main.qwe:2: ") && e.contains("the host `http.get` goes to")), "{:?}", errors);
}

/// `quillo check` with `args` on a program: whether it passed, and what it wrote.
fn check_cli(name: &str, src: &str, args: &[&str]) -> (Option<i32>, String) {
    let d = folder(name, &[("main.qwe", src.to_string())]);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).arg("check").args(args).current_dir(&d).env_remove("QUILLO_POLICY").output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn q1852_quillo_check_secure_fails_where_quillo_check_passes() {
    let src = SECURITY[0].1;
    // Without it: a warning, and the check passes.
    let (code, said) = check_cli("cli-plain", src, &["main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("main.qwe:1: warning: `db.query` with SQL built from values") && said.contains("ok (1 route") && !said.contains("--secure"), "{}", said);
    // With it, before or after the file, and with `--strict-null`: an error, and it fails.
    for args in [&["--secure", "main.qwe"][..], &["main.qwe", "--secure"], &["main.qwe", "--strict-null", "--secure"]] {
        let (code, said) = check_cli("cli-secure", src, args);
        assert_eq!(code, Some(1), "{:?}: {}", args, said);
        assert!(said.contains("main.qwe:1: error: `db.query` with SQL built from values") && said.contains("pass the values after it (--secure)\n") && said.contains("quillo: 1 error"), "{}", said);
    }
    // A program with none passes either way, and a misspelling is not taken for it.
    let (code, said) = check_cli("cli-clean", "route GET / = \"hello\"\n", &["main.qwe", "--secure"]);
    assert_eq!(code, Some(0), "{}", said);
    let (code, said) = check_cli("cli-misspelt", src, &["main.qwe", "--secur"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("--secure"), "{}", said);
}
