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

// ---- Q-1850: a door that takes money and writes, with no `idempotent` --------------------------

const TABLE: &str = "db.exec(\"create table if not exists payments (id integer primary key, who text, amount text)\")\n";

/// The money-door warnings of `TABLE` and `src`, each with its line.
fn money_doors(name: &str, src: &str) -> Vec<String> {
    said(name, &format!("{TABLE}{src}")).into_iter().filter(|m| m.contains("takes money")).collect()
}

/// The warnings of a form with no key that posts to a route answering through `idempotent`.
fn keyless_forms(name: &str, src: &str) -> Vec<String> {
    said(name, &format!("{TABLE}{src}")).into_iter().filter(|m| m.contains("this form posts to")).collect()
}

const INSERT: &str = "db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(amount))";

#[test]
fn q1850_a_route_and_a_server_fn_that_take_money_and_write_are_named() {
    // The report's program: the route by its `dec` field, the server fn by its `money` parameter.
    let src = format!("route POST /pay {{ form: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    redirect(\"/\")\n}}\nserver fn charge(to: str, price: money) = {{\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(price.amount))\n    \"paid\"\n}}\n");
    let m = money_doors("report", &src);
    assert_eq!(m.len(), 2, "{:?}", m);
    assert!(m[0].starts_with("main.qwe:2: `POST /pay` takes money (its `amount` is `dec`) and writes (") && m[0].contains("with no `idempotent`") && m[0].contains("`quillo confirm --not-money \"POST /pay\"` keeps that answer"), "{}", m[0]);
    assert!(m[1].starts_with("main.qwe:6: `charge` (a `server fn`) takes money (its parameter `price` is `money`) and writes ("), "{}", m[1]);
    // It is a security warning: an error under `--secure`, with the same words.
    let f = found("report-secure", &format!("{TABLE}{src}"), Options { secure: true, ..Options::default() });
    let f: Vec<_> = f.iter().filter(|x| x.3.contains("takes money")).collect();
    assert_eq!(f.len(), 2, "{:?}", f);
    assert!(f.iter().all(|x| x.1 == Severity::Error && x.2 == Concern::Security && x.3.ends_with(SECURE_MARK)), "{:?}", f);
}

#[test]
fn q1850_each_way_a_door_is_given_money_is_read() {
    for (name, door, why) in [
        // Typed: JSON, the query, an optional field, a `money` field, the address's own.
        ("json", format!("route POST /pay {{ json: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    \"ok\"\n}}"), "its `amount` is `dec`"),
        ("money", format!("route POST /pay {{ form: {{ to: str, amount: money }} }} = {{\n    {INSERT}\n    \"ok\"\n}}"), "its `amount` is `money`"),
        ("path", format!("route POST /pay/:to/:amount(dec) = {{\n    {INSERT}\n    \"ok\"\n}}"), "its `amount` is `dec`"),
        ("put", format!("route PUT /pay {{ json: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    \"ok\"\n}}"), "its `amount` is `dec`"),
        ("delete", format!("route DELETE /pay {{ json: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    \"ok\"\n}}"), "its `amount` is `dec`"),
        // A record type that holds money, itself or one type in.
        ("record", format!("type Pay = {{ to: str, amount: dec }}\nroute POST /pay {{ json: {{ p: Pay }} }} = {{\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", p.to, str(p.amount))\n    \"ok\"\n}}"), "its `p` is a `Pay`, which holds money"),
        // Text that the door makes money of: called, piped, through a let, through a helper.
        ("made", "route POST /pay { form: { to: str, amount: str } } = {\n    let d = dec(amount)\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(d))\n    \"ok\"\n}".to_string(), "its `amount` reaches `dec(...)`"),
        ("piped", "route POST /pay { form: { to: str, amount: str } } = {\n    let d = amount | trim() | dec()\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(d))\n    \"ok\"\n}".to_string(), "its `amount` reaches `dec(...)`"),
        ("let", "route POST /pay { form: { to: str, amount: str } } = {\n    let a = amount.trim()\n    let d = money.parse(a, \"USD\")\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(d))\n    \"ok\"\n}".to_string(), "its `amount` reaches `money.parse`"),
        ("helper", "fn cents(t) = money.from_minor(int(t), \"USD\")\nroute POST /pay { form: { to: str, amount: str } } = {\n    let d = cents(amount)\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(d))\n    \"ok\"\n}".to_string(), "its `amount` reaches `money.from_minor`, in `cents`"),
        ("request", "route POST /pay = {\n    let d = dec(request.form.amount)\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", \"x\", str(d))\n    \"ok\"\n}".to_string(), "its `request` reaches `dec(...)`"),
        ("server-fn", "server fn charge(to: str, price: str) = {\n    let d = dec(price)\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(d))\n    \"paid\"\n}".to_string(), "its `price` reaches `dec(...)`"),
    ] {
        let m = money_doors(&format!("given-{name}"), &door);
        assert_eq!(m.len(), 1, "{}: {:?}", name, m);
        assert!(m[0].contains(why), "{}: {}", name, m[0]);
    }
}

#[test]
fn q1850_a_write_in_a_function_the_door_calls_is_the_doors() {
    let src = "fn keep(to, d) {\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(d))\n}\nfn through(to, d) {\n    keep(to, d)\n}\nroute POST /pay { form: { to: str, amount: dec } } = {\n    through(to, amount)\n    redirect(\"/\")\n}\n";
    let m = money_doors("far-write", src);
    assert_eq!(m.len(), 1, "{:?}", m);
    assert!(m[0].starts_with("main.qwe:8: `POST /pay` takes money"), "{}", m[0]);
}

#[test]
fn q1850_a_table_whose_record_holds_money_makes_its_writer_a_money_door() {
    let src = "type Payment = { id: int, who: str, amount: dec }\ntable payments2: Payment\nroute POST /pay { form: { to: str, n: int } } = {\n    payments2.insert({ who: to, amount: 1.5m })\n    redirect(\"/\")\n}\n";
    let m = money_doors("table", src);
    assert_eq!(m.len(), 1, "{:?}", m);
    assert!(m[0].contains("whose record `Payment` has `amount: dec`"), "{}", m[0]);
    // A table of no money is not one.
    let src = "type Note = { id: int, who: str }\ntable notes2: Note\nroute POST /note { form: { to: str } } = {\n    notes2.insert({ who: to })\n    redirect(\"/\")\n}\n";
    assert_eq!(money_doors("table-plain", src), Vec::<String>::new());
}

#[test]
fn q1850_a_door_that_answers_through_idempotent_is_not_named() {
    for (name, src) in [
        ("route", format!("route POST /pay {{ form: {{ to: str, amount: dec }} }} = idempotent(() => {{\n    {INSERT}\n    redirect(\"/\")\n}})\n")),
        ("server-fn", "server fn charge(to: str, price: money) = idempotent(() => {\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(price.amount))\n    \"paid\"\n})\n".to_string()),
        ("options", format!("route POST /pay {{ form: {{ to: str, amount: dec }} }} = idempotent({{ required: true }}, () => {{\n    {INSERT}\n    redirect(\"/\")\n}})\n")),
        // In a helper the door calls, one function in or two.
        ("helper", format!("fn once(to, amount) = idempotent(() => {{\n    {INSERT}\n    redirect(\"/\")\n}})\nfn via(to, amount) = once(to, amount)\nroute POST /pay {{ form: {{ to: str, amount: dec }} }} = via(to, amount)\n")),
    ] {
        assert_eq!(money_doors(&format!("keyed-{name}"), &src), Vec::<String>::new(), "{}", name);
    }
}

#[test]
fn q1850_a_door_that_takes_no_money_or_writes_nothing_is_not_named() {
    for (name, src) in [
        // No money: text and whole numbers.
        ("plain", "route POST /note { form: { to: str, n: int } } = {\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(n))\n    redirect(\"/\")\n}\n".to_string()),
        // Money, and no write.
        ("no-write", "route POST /quote { form: { amount: dec } } = str(amount * 2)\n".to_string()),
        ("read", "route POST /find { form: { amount: dec } } = str(db.query(\"select who from payments where amount = ?\", str(amount)))\n".to_string()),
        // A GET is another warning's (Q-965).
        ("get", format!("route GET /pay ? {{ to: str, amount: dec }} = {{\n    {INSERT}\n    \"ok\"\n}}\n")),
        // Money shown from what the database holds, not made of what the request gave: the id
        // goes to the database, and what comes back is not the visitor's.
        ("shown", "route POST /mark/:id(int) = {\n    let row = db.one(\"select amount from payments where id = ?\", id)\n    db.exec(\"update payments set who = 'seen' where id = ?\", id)\n    str(money.from_minor(int(row.amount), \"USD\"))\n}\n".to_string()),
        // Money made of a constant.
        ("constant", "route POST /fee { form: { to: str } } = {\n    let fee = dec(\"1.50\")\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(fee))\n    \"ok\"\n}\n".to_string()),
        // A function that is not a door.
        ("fn", "fn charge(to: str, price: money) {\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(price.amount))\n}\n".to_string()),
    ] {
        assert_eq!(money_doors(&format!("quiet-{name}"), &src), Vec::<String>::new(), "{}", name);
    }
}

#[test]
fn q1850_the_programs_own_dec_or_idempotent_is_not_the_builtin() {
    // Its own `idempotent` keeps no answer: the door is named.
    let src = format!("fn idempotent(f) = f()\nroute POST /pay {{ form: {{ to: str, amount: dec }} }} = idempotent(() => {{\n    {INSERT}\n    redirect(\"/\")\n}})\n");
    assert_eq!(money_doors("own-idempotent", &src).len(), 1);
    // Its own `dec` makes no money: text through it is text.
    let src = "fn dec(t) = t\nroute POST /pay { form: { to: str, amount: str } } = {\n    let d = dec(amount)\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(d))\n    \"ok\"\n}\n";
    assert_eq!(money_doors("own-dec", src), Vec::<String>::new());
}

#[test]
fn q1850_helpers_that_call_each_other_and_many_inputs_end() {
    // Two helpers in a ring, neither making money.
    let src = "fn a(x) = b(x)\nfn b(x) = a(x)\nroute POST /pay { form: { to: str, amount: str } } = {\n    let d = a(amount)\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(d))\n    \"ok\"\n}\n";
    assert_eq!(money_doors("ring", src), Vec::<String>::new());
    // More inputs than a mask's bits: the 70th still names the door.
    let fields: Vec<String> = (0..70).map(|i| format!("f{i}: str")).collect();
    let src = format!("route POST /pay {{ form: {{ {} }} }} = {{\n    let d = dec(f69)\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", f0, str(d))\n    \"ok\"\n}}\n", fields.join(", "));
    let m = money_doors("many", &src);
    assert_eq!(m.len(), 1, "{:?}", m);
    // A record type that holds itself ends too.
    let src = "type Node = { next: Node?, n: int }\nroute POST /n { json: { p: Node } } = {\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", \"x\", str(p.n))\n    \"ok\"\n}\n";
    assert_eq!(money_doors("self-type", src), Vec::<String>::new());
}

#[test]
fn q1850_a_pattern_nested_deep_is_read_to_its_end() {
    // The money field 150 records in: found, without the stack ending (a debug build's too).
    let mut pat = String::from("{ amount: dec }");
    for i in 0..150 {
        pat = format!("{{ n{i}: {pat} }}");
    }
    let src = format!("route POST /pay {{ json: {pat} }} = {{\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", \"x\", str(amount))\n    \"ok\"\n}}\n");
    let m = money_doors("deep-pattern", &src);
    assert_eq!(m.len(), 1, "{:?}", m);
    assert!(m[0].contains("its `amount` is `dec`"), "{}", m[0]);
}

// ---- Q-1851: a form with no key that posts to a route answering through `idempotent` -----------

fn pay_page(form: &str) -> String {
    format!("route GET / = <html><body>\n    {form}\n        <input name=\"to\"/> <input name=\"amount\"/>\n        <button>Pay</button>\n    </form>\n</body></html>\nroute POST /pay {{ form: {{ to: str, amount: dec }} }} = idempotent(() => {{\n    {INSERT}\n    redirect(\"/\")\n}})\n")
}

#[test]
fn q1851_a_form_with_no_key_that_posts_to_an_idempotent_route_is_named() {
    let m = keyless_forms("keyless", &pay_page("<form method=\"post\" action=\"/pay\">"));
    assert_eq!(m.len(), 1, "{:?}", m);
    assert!(m[0].starts_with("main.qwe:3: this form posts to `POST /pay`, which answers through `idempotent`, and has no `idempotent` attribute"), "{}", m[0]);
    // The method in capitals, and a button's own address.
    assert_eq!(keyless_forms("keyless-caps", &pay_page("<form method=\"POST\" action=\"/pay\">")).len(), 1);
    // Under `--secure` it is an error.
    let f = found("keyless-secure", &format!("{TABLE}{}", pay_page("<form method=\"post\" action=\"/pay\">")), Options { secure: true, ..Options::default() });
    assert!(f.iter().any(|x| x.3.contains("this form posts to") && x.1 == Severity::Error && x.2 == Concern::Security), "{:?}", f);
}

#[test]
fn q1851_a_form_with_the_attribute_or_to_another_route_is_not_named() {
    for (name, form) in [
        ("keyed", "<form method=\"post\" action=\"/pay\" idempotent>"),
        ("keyed-first", "<form idempotent method=\"post\" action=\"/pay\">"),
        // A GET form goes to no POST route.
        ("get", "<form action=\"/pay\">"),
        // Another site's.
        ("outside", "<form method=\"post\" action=\"https://example.com/pay\">"),
    ] {
        assert_eq!(keyless_forms(&format!("form-{name}"), &pay_page(form)), Vec::<String>::new(), "{}", name);
    }
    // A keyless form to a route that does not answer through `idempotent` is Q-1850's, said of
    // the route and not of the form.
    let src = format!("route GET / = <html><body>\n    <form method=\"post\" action=\"/pay\">\n        <button>Pay</button>\n    </form>\n</body></html>\nroute POST /pay {{ form: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    redirect(\"/\")\n}}\n");
    assert_eq!(keyless_forms("form-plain-route", &src), Vec::<String>::new());
    assert_eq!(money_doors("form-plain-route-2", &src).len(), 1);
}

#[test]
fn q1851_each_form_is_named_and_one_in_a_component() {
    let src = format!("component PayForm() {{\n    <form method=\"post\" action=\"/pay\"><button>Pay</button></form>\n}}\nroute GET / = <html><body>\n    <PayForm/>\n    <form method=\"post\" action=\"/pay\"><button>Again</button></form>\n    <form method=\"post\" action=\"/pay\" idempotent><button>Once</button></form>\n</body></html>\nroute POST /pay {{ form: {{ to: str, amount: dec }} }} = idempotent(() => {{\n    {INSERT}\n    redirect(\"/\")\n}})\n");
    let m = keyless_forms("forms", &src);
    assert_eq!(m.len(), 2, "{:?}", m);
    assert!(m.iter().any(|x| x.starts_with("main.qwe:3: ")) && m.iter().any(|x| x.starts_with("main.qwe:7: ")), "{:?}", m);
}

// ---- Q-1852, slice 4: `[run] secure = true` in a policy, and `--secure` on each command --------

/// `quillo <args>` in a folder of `files`, with no host policy read: its status and what it wrote.
fn cli(name: &str, files: &[(&str, &str)], args: &[&str]) -> (Option<i32>, String) {
    let files: Vec<(&str, String)> = files.iter().map(|(p, t)| (*p, t.to_string())).collect();
    let d = folder(name, &files);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).args(args).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").stdin(std::process::Stdio::null()).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const SQL_ERROR: &str = "main.qwe:1: error: `db.query` with SQL built from values";
const SQL_WARNING: &str = "main.qwe:1: warning: `db.query` with SQL built from values";

#[test]
fn q1852_a_policy_that_says_secure_holds_quillo_check_to_it() {
    let src = SECURITY[0].1;
    // In the program's own quillo.policy: an error, with no option given.
    let (code, said) = cli("pol-own", &[("main.qwe", src), ("quillo.policy", "[run]\nsecure = true\n")], &["check", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains(SQL_ERROR) && said.contains("(--secure)\n"), "{}", said);
    // `false` is what no policy says: a warning.
    let (code, said) = cli("pol-false", &[("main.qwe", src), ("quillo.policy", "[run]\nsecure = false\n")], &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains(SQL_WARNING), "{}", said);
    // Forced: a layer before the program's says it, and the program's `false` takes nothing
    // back; nor does the order of the two.
    for (name, own, layer) in [("pol-layer", "[run]\nsecure = false\n", "[run]\nsecure = true\n"), ("pol-layer-2", "[run]\nsecure = true\n", "[run]\nsecure = false\n")] {
        let (code, said) = cli(name, &[("main.qwe", src), ("quillo.policy", own), ("host.toml", layer)], &["check", "--policy", "host.toml", "main.qwe"]);
        assert_eq!(code, Some(1), "{}: {}", name, said);
        assert!(said.contains(SQL_ERROR), "{}: {}", name, said);
    }
    // What is not true or false is refused, with its line.
    for wrong in ["\"yes\"", "1", "[\"true\"]"] {
        let (code, said) = cli("pol-wrong", &[("main.qwe", src), ("quillo.policy", &format!("[run]\nsecure = {wrong}\n"))], &["check", "main.qwe"]);
        assert_eq!(code, Some(2), "{}: {}", wrong, said);
        assert!(said.contains("quillo.policy:2: `run.secure` is true or false, not"), "{}: {}", wrong, said);
    }
    // A program with no security warning passes under it.
    let (code, said) = cli("pol-clean", &[("main.qwe", "route GET / = \"hello\"\n"), ("quillo.policy", "[run]\nsecure = true\n")], &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
}

#[test]
fn q1852_quillo_policy_says_secure_and_the_file_that_said_it() {
    let (code, said) = cli("pol-said", &[("main.qwe", "route GET / = \"hello\"\n"), ("quillo.policy", "[run]\nsecure = true\n")], &["policy", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("  run.secure = true (--secure) (quillo.policy)"), "{}", said);
    // The first layer that said it is named, not the program's after it.
    let (_, said) = cli("pol-said-2", &[("main.qwe", "route GET / = \"hello\"\n"), ("quillo.policy", "[run]\nsecure = true\n"), ("host.toml", "[run]\nsecure = true\n")], &["policy", "--policy", "host.toml", "main.qwe"]);
    assert!(said.contains("  run.secure = true (--secure) (host.toml)"), "{}", said);
    // Not said: not shown.
    let (_, said) = cli("pol-said-3", &[("main.qwe", "route GET / = \"hello\"\n"), ("quillo.policy", "[run]\nsecure = false\ncheck = true\n")], &["policy", "main.qwe"]);
    assert!(said.contains("run.check = true") && !said.contains("run.secure"), "{}", said);
}

#[test]
fn q1852_run_fcgi_mcp_and_a_binary_build_stop_on_a_security_warning_under_secure() {
    let src = SECURITY[0].1;
    for (name, args) in [
        ("cmd-run", &["run", "main.qwe", "--secure", "--port", "18746"][..]),
        ("cmd-run-first", &["run", "--secure", "main.qwe", "--port", "18746"]),
        ("cmd-fcgi", &["fcgi", "main.qwe", "--secure"]),
        ("cmd-mcp", &["mcp", "main.qwe", "--secure"]),
        ("cmd-build", &["build", "main.qwe", "--binary", "--secure", "-o", "out"]),
    ] {
        // FastCGI is a start others reach: with what such a start needs (a complete
        // quillo.confirmed), it gets as far as its check.
        let d = folder(name, &[("main.qwe", src.to_string())]);
        assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
        let (code, said) = start_in(&d, Some(KEY), args);
        assert_eq!(code, Some(1), "{:?}: {}", args, said);
        assert!(said.contains(SQL_ERROR) && said.contains("(--secure)"), "{:?}: {}", args, said);
    }
    // And by the policy alone, with no option.
    for (name, args) in [("pol-run", &["run", "main.qwe", "--port", "18746"][..]), ("pol-fcgi", &["fcgi", "main.qwe"]), ("pol-mcp", &["mcp", "main.qwe"]), ("pol-build", &["build", "main.qwe", "--binary", "-o", "out"])] {
        let d = folder(name, &[("main.qwe", src.to_string()), ("quillo.policy", "[run]\nsecure = true\n".to_string())]);
        assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
        let (code, said) = start_in(&d, Some(KEY), args);
        assert_eq!(code, Some(1), "{:?}: {}", args, said);
        assert!(said.contains(SQL_ERROR), "{:?}: {}", args, said);
    }
    // A program that serves nothing and has no such warning runs to its end under it.
    let (code, said) = cli("cmd-run-clean", &[("main.qwe", "print(\"done\")\n")], &["run", "main.qwe", "--secure"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("done"), "{}", said);
    // A plain build checks nothing and starts nothing: the option is refused there, with why.
    let (code, said) = cli("cmd-build-plain", &[("main.qwe", src)], &["build", "main.qwe", "--secure"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("`--secure` goes with `--binary`") && said.contains("quillo check main.qwe --secure"), "{}", said);
}

// ---- Part 2 and Q-1854, slice 5: the starts `--secure` refuses, and what every start says ------

// 43 characters, the least a signing secret is (FEEDBACK117.md, Q-1877: it was 32 here).
const KEY: &str = "0123456789abcdef0123456789abcdef0123456789a";
/// A program that uses sessions and serves nothing: a start that is not refused runs to its end.
const SESSIONS: &str = "fn who() = session().user\nprint(\"done\")\n";

/// `quillo <args>` in the folder `d`, with `QUILLO_SECRET` as given and no host policy.
fn start_in(d: &std::path::Path, secret: Option<&str>, args: &[&str]) -> (Option<i32>, String) {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_quillo"));
    c.args(args).current_dir(d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("QUILLO_SECRET").env_remove("PORT").stdin(std::process::Stdio::null());
    if let Some(s) = secret {
        c.env("QUILLO_SECRET", s);
    }
    let out = c.output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// `quillo run main.qwe <args>` of `src`, in a folder of its own; `confirmed`: with a complete
/// `quillo.confirmed`.
fn start(name: &str, src: &str, confirmed: bool, secret: Option<&str>, args: &[&str]) -> (Option<i32>, String) {
    let d = folder(name, &[("main.qwe", src.to_string())]);
    if confirmed {
        let (code, said) = start_in(&d, None, &["confirm", "--yes"]);
        assert_eq!(code, Some(0), "{}", said);
    }
    let all: Vec<&str> = ["run", "main.qwe"].into_iter().chain(args.iter().copied()).collect();
    start_in(&d, secret, &all)
}

#[test]
fn q1854_under_secure_weak_options_are_refused_on_any_listener() {
    for (name, args, what) in [
        ("no-check", &["--secure", "--no-check"][..], "quillo: --no-check is refused under --secure: "),
        ("plain-http", &["--secure", "--plain-http"], "quillo: --plain-http is refused under --secure: "),
        ("allow-root", &["--secure", "--allow-path", "/"], "quillo: --allow-path / is refused under --secure: "),
        ("allow-root-2", &["--allow-path", "/usr/..", "--secure"], "quillo: --allow-path / is refused under --secure: "),
    ] {
        let (code, said) = start(&format!("weak-{name}"), SESSIONS, true, Some(KEY), args);
        assert_eq!(code, Some(2), "{}: {}", name, said);
        assert!(said.contains(what) && !said.contains("done"), "{}: {}", name, said);
    }
    // A folder that is not the root is the policy's and the option's own matter.
    let (code, said) = start("weak-allow-here", SESSIONS, true, Some(KEY), &["--secure", "--allow-path", "."]);
    assert_eq!(code, Some(0), "{}", said);
    // Without `--secure` each is taken as before.
    let (code, said) = start("weak-plain", SESSIONS, false, Some(KEY), &["--no-check", "--plain-http"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("done"), "{}", said);
}

#[test]
fn q1854_under_secure_a_short_secret_is_refused_at_42_characters_and_taken_at_43() {
    // (The limit moved from 32 to 43 with FEEDBACK117.md, Q-1877: 32 hex characters are 16
    // bytes; `&KEY[..32]` is that secret.)
    for short in ["x", &KEY[..31], &KEY[..32], &KEY[..42]] {
        let (code, said) = start("short", SESSIONS, false, Some(short), &["--secure"]);
        assert_eq!(code, Some(2), "{}", said);
        assert!(said.contains("quillo: this start is refused under --secure: QUILLO_SECRET is ") && said.contains("at least 32 random bytes") && !said.contains("done"), "{}", said);
    }
    let (code, said) = start("short-43", SESSIONS, false, Some(KEY), &["--secure"]);
    assert_eq!(code, Some(0), "{}", said);
    // In the program's `.env`, read before it is judged.
    let d = folder("short-env", &[("main.qwe", SESSIONS.to_string()), (".env", "QUILLO_SECRET=abc\n".to_string())]);
    let (code, said) = start_in(&d, None, &["run", "main.qwe", "--secure"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("QUILLO_SECRET is 3 characters"), "{}", said);
    // Without `--secure` it is the warning it was.
    let (code, said) = start("short-plain", SESSIONS, false, Some("x"), &[]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("QUILLO_SECRET is 1 character;") && said.contains("done"), "{}", said);
}

#[test]
fn q1854_under_secure_a_start_others_reach_is_refused_when_weak() {
    for (name, args, what) in [
        // Plain HTTP beyond this machine: no `--https`, no proxy trusted.
        ("host", &["--secure", "--host", "0.0.0.0"][..], "quillo: --host 0.0.0.0 is refused under --secure: it would serve plain HTTP beyond this machine"),
        ("host-6", &["--secure", "--host", "::"], "quillo: --host :: is refused under --secure: "),
        ("host-lan", &["--secure", "--host", "192.168.1.20"], "quillo: --host 192.168.1.20 is refused under --secure: "),
        // `--watch`, wherever others reach it.
        ("watch-host", &["--secure", "--watch", "--host", "0.0.0.0"], "quillo: --watch is refused under --secure: "),
        ("watch-proxy", &["--secure", "--watch", "--trust-proxy", "127.0.0.1"], "quillo: --watch is refused under --secure: "),
        ("watch-reload", &["--secure", "--watch=reload", "--trust-proxy", "127.0.0.1"], "quillo: --watch is refused under --secure: "),
        ("watch-socket", &["--secure", "--watch", "--listen", "unix:q.sock"], "quillo: --watch is refused under --secure: "),
        // What the program tells of itself, to anyone who reaches it.
        ("describe", &["--secure", "--host", "0.0.0.0", "--trust-proxy", "10.0.0.1", "--describe"], "quillo: --describe is refused under --secure: anyone who reaches --host 0.0.0.0 would read it"),
        ("metrics", &["--secure", "--host", "0.0.0.0", "--trust-proxy", "10.0.0.1", "--metrics"], "quillo: --metrics is refused under --secure: "),
    ] {
        let (code, said) = start(&format!("open-{name}"), SESSIONS, true, Some(KEY), args);
        assert_eq!(code, Some(2), "{}: {}", name, said);
        assert!(said.contains(what) && !said.contains("done"), "{}: {}", name, said);
        // Nothing was made for a run that did not start.
        assert!(!said.contains(".quillo-secret"), "{}: {}", name, said);
    }
}

#[test]
fn q1854_under_secure_a_proxy_trusted_is_enough_and_loopback_is_the_developers() {
    // Decision 3 (2026-12-11): `--trust-proxy` alone, judged at the start.
    for (name, args) in [
        ("proxy", &["--secure", "--trust-proxy", "127.0.0.1"][..]),
        ("proxy-host", &["--secure", "--host", "0.0.0.0", "--trust-proxy", "10.0.0.1"]),
        ("proxy-reload", &["--secure", "--reload", "--trust-proxy", "127.0.0.1"]),
        ("proxy-describe", &["--secure", "--trust-proxy", "127.0.0.1", "--describe"]),
        ("local", &["--secure"]),
        ("local-name", &["--secure", "--host", "localhost"]),
        ("local-6", &["--secure", "--host", "::1"]),
        ("local-127", &["--secure", "--host", "127.0.0.2", "--metrics"]),
    ] {
        let (code, said) = start(&format!("ok-{name}"), SESSIONS, true, Some(KEY), args);
        assert_eq!(code, Some(0), "{}: {}", name, said);
        assert!(said.contains("done"), "{}: {}", name, said);
    }
    // On loopback with no proxy: no secret and no quillo.confirmed are the developer's own.
    let (code, said) = start("ok-dev", SESSIONS, false, None, &["--secure"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("done"), "{}", said);
}

#[test]
fn q1854_under_secure_a_start_others_reach_needs_a_secret_where_the_program_uses_one() {
    for (name, src, why) in [
        ("session", SESSIONS, "it uses sessions (`session`)"),
        ("set", "fn enter() = set_session({ user: 1 })\nprint(\"done\")\n", "it uses sessions (`session`)"),
        ("end", "route POST /out = { end_session()\n \"bye\" }\nprint(\"done\")\n", "it uses sessions (`session`)"),
        ("deep", "component Who() {\n    <p>{if true { str(session().user) } else { \"\" }}</p>\n}\nprint(\"done\")\n", "it uses sessions (`session`)"),
    ] {
        let (code, said) = start(&format!("secret-{name}"), src, true, None, &["--secure", "--trust-proxy", "127.0.0.1"]);
        assert_eq!(code, Some(2), "{}: {}", name, said);
        assert!(said.contains(&format!("quillo: a start with no QUILLO_SECRET is refused under --secure: {why}")) && !said.contains("done"), "{}: {}", name, said);
        // An empty one is none.
        let (code, _) = start(&format!("secret-empty-{name}"), src, true, Some(""), &["--secure", "--trust-proxy", "127.0.0.1"]);
        assert_eq!(code, Some(2), "{}", name);
    }
    // In another file of the program.
    let d = folder("secret-lib", &[("main.qwe", "use \"lib.qwe\"\nprint(\"done\")\n".to_string()), ("lib.qwe", "fn who() = session().user\n".to_string())]);
    assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
    let (code, said) = start_in(&d, None, &["run", "main.qwe", "--secure", "--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("a start with no QUILLO_SECRET is refused"), "{}", said);
    // The same program with the secret in its `.env` starts.
    std::fs::write(d.join(".env"), format!("QUILLO_SECRET={KEY}\n")).unwrap();
    // Its owner's alone: under `--secure` an env file other users can read is refused where
    // others reach the server (FEEDBACK125.md, Q-2035; branch feedback123-130).
    #[cfg(unix)]
    std::fs::set_permissions(d.join(".env"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let (code, said) = start_in(&d, None, &["run", "main.qwe", "--secure", "--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(0), "{}", said);
    // A program that signs nothing needs none.
    let (code, said) = start("secret-none", "print(\"done\")\n", true, None, &["--secure", "--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("done"), "{}", said);
}

#[test]
fn q1854_under_secure_a_start_others_reach_needs_a_complete_confirmed_file() {
    // None.
    let (code, said) = start("conf-none", SESSIONS, false, Some(KEY), &["--secure", "--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("quillo: --secure asks for a complete quillo.confirmed, and ") && said.contains("has none: so it does not start (`quillo confirm` writes it)") && !said.contains("done"), "{}", said);
    // One that leaves out what the program now reaches.
    let d = folder("conf-part", &[("main.qwe", SESSIONS.to_string())]);
    assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
    std::fs::write(d.join("main.qwe"), format!("{SESSIONS}fn far() = http.get(\"https://example.com/x\")\n")).unwrap();
    let (code, said) = start_in(&d, Some(KEY), &["run", "main.qwe", "--secure", "--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("--secure asks for a complete quillo.confirmed, and quillo.confirmed leaves 1 thing out"), "{}", said);
    // Confirmed again, it starts; and without `--secure` the same file only says what is left.
    assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
    let (code, said) = start_in(&d, Some(KEY), &["run", "main.qwe", "--secure", "--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(0), "{}", said);
    let (code, said) = start("conf-plain", SESSIONS, false, Some(KEY), &["--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(0), "{}", said);
}

#[test]
fn q1854_a_policy_that_says_secure_refuses_the_same_starts_and_names_its_file() {
    let d = folder("pol-start", &[("main.qwe", SESSIONS.to_string()), ("quillo.policy", "[run]\nsecure = true\n".to_string())]);
    assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
    let (code, said) = start_in(&d, Some(KEY), &["run", "main.qwe", "--host", "0.0.0.0"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("quillo: --host 0.0.0.0 is refused under the policy quillo.policy (run.secure = true): "), "{}", said);
    let (code, said) = start_in(&d, None, &["run", "main.qwe", "--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("a start with no QUILLO_SECRET is refused under the policy quillo.policy (run.secure = true): "), "{}", said);
    // FastCGI is reached through a web server: held as a start behind a proxy is.
    let (code, said) = start_in(&d, None, &["fcgi", "main.qwe"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("a start with no QUILLO_SECRET is refused"), "{}", said);
    // And on loopback it starts.
    let (code, said) = start_in(&d, None, &["run", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
}

#[test]
fn q1854_without_secure_an_open_start_says_what_is_weak_once_and_starts() {
    let plain = "serves plain HTTP beyond this machine";
    let unset = "quillo: QUILLO_SECRET is not set, and it uses sessions (`session`): the key is made at this start";
    // The report's start: both, and it starts.
    let (code, said) = start("warn-both", SESSIONS, false, None, &["--host", "0.0.0.0"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains(&format!("quillo: --host 0.0.0.0 {plain}")) && said.contains(unset) && said.contains("done"), "{}", said);
    assert_eq!(said.matches(plain).count(), 1, "{}", said);
    assert_eq!(said.matches("QUILLO_SECRET is not set").count(), 1, "{}", said);
    // With a secret: the first alone. With `--plain-http`, said on purpose: the second alone.
    let (_, said) = start("warn-plain", SESSIONS, false, Some(KEY), &["--host", "0.0.0.0"]);
    assert!(said.contains(plain) && !said.contains("QUILLO_SECRET is not set"), "{}", said);
    let (_, said) = start("warn-asked", SESSIONS, false, None, &["--host", "0.0.0.0", "--plain-http"]);
    assert!(!said.contains(plain) && said.contains(unset), "{}", said);
    // A proxy trusted: neither the first, nor, on loopback, the second.
    let (_, said) = start("warn-proxy", SESSIONS, false, None, &["--trust-proxy", "127.0.0.1"]);
    assert!(!said.contains(plain) && !said.contains("QUILLO_SECRET is not set"), "{}", said);
    // On loopback, and in a program that signs nothing: not a word more than before.
    let (_, said) = start("warn-local", SESSIONS, false, None, &[]);
    assert_eq!(said, "done\n");
    let (_, said) = start("warn-none", "print(\"done\")\n", false, None, &["--host", "0.0.0.0", "--plain-http"]);
    assert_eq!(said, "done\n");
}

// ---- Part 3, slice 6: under `--secure` a request with no key does not run `idempotent` ---------

const DOORS: &str = "db.exec(\"create table if not exists payments (id integer primary key, who text)\")
fn keep(to) {
    db.exec(\"insert into payments (who) values (?)\", to)
}
route POST /pay { form: { to: str } } = idempotent(() => {
    keep(to)
    \"paid\"
})
route POST /free { form: { to: str } } = idempotent({ required: false }, () => {
    keep(to)
    \"free\"
})
route POST /must { form: { to: str } } = idempotent({ required: true }, () => {
    keep(to)
    \"must\"
})
route POST /aged { form: { to: str } } = idempotent({ max_age: \"1h\" }, () => {
    keep(to)
    \"aged\"
})
server fn charge() = idempotent(() => {
    keep(\"rpc\")
    \"charged\"
})
route GET /count = str(db.query(\"select count(*) as n from payments\")[0].n)
";

const FORM: (&str, &str) = ("content-type", "application/x-www-form-urlencoded");

/// `quillo run main.qwe <opts>` in `d` with a secret long enough for `--secure` (the shared
/// helper's is 25 bytes, which such a start refuses): the server, stopped when dropped, and
/// its port.
fn serve_long(d: &std::path::Path, opts: &[&str]) -> (support::Guard, u16) {
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_quillo"))
        .args(["run", "main.qwe", "--port", "0", "--workers", "4"])
        .args(opts)
        .current_dir(d)
        .env_remove("QUILLO_POLICY")
        .env_remove("QUILLO_POLICY_PATH")
        .env("QUILLO_SECRET", KEY)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    support::stop_with_tests(&child);
    let mut g = support::Guard::new(child);
    let port = support::port_in_stderr(&mut g.0, "main.qwe", std::time::Instant::now() + std::time::Duration::from_secs(20));
    (g, port)
}

#[test]
fn part3_under_secure_a_request_with_no_key_is_refused_and_nothing_is_written() {
    use support::send;
    let d = folder("part3-secure", &[("main.qwe", DOORS.to_string())]);
    let (_s, port) = serve_long(&d, &["--secure"]);
    let count = || send(port, "GET", "/count", &[], "").body;
    // No key: a 400 that names the header, and no row.
    for _ in 0..2 {
        let a = send(port, "POST", "/pay", &[FORM], "to=bob");
        assert_eq!(a.status, 400, "{}", a.body);
        assert!(a.body.contains("this request needs an Idempotency-Key header") && a.body.contains("--secure"), "{}", a.body);
    }
    assert_eq!(count(), "0");
    // A server fn called with none, the same.
    let a = send(port, "POST", "/_quillo/rpc/charge", &[("x-quillo-live", "1"), ("sec-fetch-site", "same-origin"), ("content-type", "application/json")], "[]");
    assert_eq!(a.status, 400, "{}", a.body);
    assert_eq!(count(), "0");
    // With a key, in the header or in the form's field: it runs, once for the key.
    for _ in 0..2 {
        let a = send(port, "POST", "/pay", &[FORM, ("idempotency-key", "k-1")], "to=bob");
        assert_eq!((a.status, a.body.as_str()), (200, "paid"));
    }
    assert_eq!(count(), "1");
    for _ in 0..2 {
        let a = send(port, "POST", "/pay", &[FORM], "to=ann&_idempotency_key=k-2");
        assert_eq!((a.status, a.body.as_str()), (200, "paid"));
    }
    assert_eq!(count(), "2");
    let a = send(port, "POST", "/_quillo/rpc/charge", &[("x-quillo-live", "1"), ("sec-fetch-site", "same-origin"), ("content-type", "application/json"), ("idempotency-key", "k-3")], "[]");
    assert_eq!(a.status, 200, "{}", a.body);
    assert_eq!(count(), "3");
    // A key that is empty is no key the server takes, as before.
    let a = send(port, "POST", "/pay", &[FORM, ("idempotency-key", "")], "to=bob");
    assert_eq!(a.status, 400, "{}", a.body);
    // `{ required: false }`, said by the program: it runs each time, as without `--secure`.
    for _ in 0..2 {
        let a = send(port, "POST", "/free", &[FORM], "to=cy");
        assert_eq!((a.status, a.body.as_str()), (200, "free"));
    }
    assert_eq!(count(), "5");
    // `{ required: true }` keeps its own words.
    let a = send(port, "POST", "/must", &[FORM], "to=di");
    assert_eq!(a.status, 400);
    assert!(a.body.contains("this request needs an Idempotency-Key header") && !a.body.contains("--secure"), "{}", a.body);
    assert_eq!(count(), "5");
    // Options that say nothing of `required` leave it to `--secure`: refused with no key, run with one.
    let a = send(port, "POST", "/aged", &[FORM], "to=ed");
    assert_eq!(a.status, 400, "{}", a.body);
    assert!(a.body.contains("this request needs an Idempotency-Key header") && a.body.contains("--secure"), "{}", a.body);
    assert_eq!(count(), "5");
    let a = send(port, "POST", "/aged", &[FORM, ("idempotency-key", "k-aged")], "to=ed");
    assert_eq!((a.status, a.body.as_str()), (200, "aged"));
    assert_eq!(count(), "6");
}

#[test]
fn part3_without_secure_a_request_with_no_key_runs_as_before_and_a_policy_says_it_too() {
    use support::send;
    let d = folder("part3-plain", &[("main.qwe", DOORS.to_string())]);
    let s = support::serve(&d.join("main.qwe"), &[]);
    for _ in 0..2 {
        let a = send(s.port, "POST", "/pay", &[FORM], "to=bob");
        assert_eq!((a.status, a.body.as_str()), (200, "paid"));
    }
    assert_eq!(send(s.port, "GET", "/count", &[], "").body, "2");
    assert_eq!(send(s.port, "POST", "/must", &[FORM], "to=di").status, 400);
    drop(s);
    // By the policy alone.
    let d = folder("part3-policy", &[("main.qwe", DOORS.to_string()), ("quillo.policy", "[run]\nsecure = true\n".to_string())]);
    let (_s, port) = serve_long(&d, &[]);
    let a = send(port, "POST", "/pay", &[FORM], "to=bob");
    assert_eq!(a.status, 400, "{}", a.body);
    assert_eq!(send(port, "GET", "/count", &[], "").body, "0");
}

// ---- Slice 7: `quillo confirm --not-money`, and what `quillo new` writes ------------------------

#[test]
fn q1850_a_door_said_to_move_no_money_is_kept_in_quillo_confirmed_and_not_named_again() {
    let src = format!("{TABLE}route POST /pay {{ form: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    redirect(\"/\")\n}}\nserver fn charge(to: str, price: money) = {{\n    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, str(price.amount))\n    \"paid\"\n}}\n");
    let d = folder("not-money", &[("main.qwe", src.clone())]);
    let named = |d: &std::path::Path| said_of(d).into_iter().filter(|m| m.contains("takes money")).count();
    assert_eq!(named(&d), 2);
    // A name that is no such door: refused, with the doors there are, and nothing written.
    for wrong in ["POST /pya", "post /pay", "GET /pay", "pay"] {
        let (code, said) = start_in(&d, None, &["confirm", "--not-money", wrong]);
        assert_eq!(code, Some(2), "{}: {}", wrong, said);
        assert!(said.contains(&format!("`{wrong}` is not a door `quillo check` finds to take money")) && said.contains("(it names `POST /pay`, `charge`): nothing written"), "{}: {}", wrong, said);
        assert!(!d.join("quillo.confirmed").exists());
    }
    // The option with nothing after it.
    let (code, said) = start_in(&d, None, &["confirm", "--not-money"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("`--not-money` needs a door"), "{}", said);
    // One door: written, and `quillo check` names the other alone.
    let (code, said) = start_in(&d, None, &["confirm", "--not-money", "POST /pay"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(said.contains("1 door said to move no money: `POST /pay`"), "{}", said);
    let file = std::fs::read_to_string(d.join("quillo.confirmed")).unwrap();
    assert!(file.contains("[\"main.qwe\"]\nnot_money = [\"POST /pay\"]\n"), "{}", file);
    let left: Vec<String> = said_of(&d).into_iter().filter(|m| m.contains("takes money")).collect();
    assert_eq!(left.len(), 1, "{:?}", left);
    assert!(left[0].contains("`charge` (a `server fn`)") && left[0].contains("`quillo confirm --not-money \"charge\"` keeps that answer"), "{}", left[0]);
    // A later `quillo confirm` keeps the answer; and the second door joins it.
    assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
    assert_eq!(named(&d), 1);
    let (code, said) = start_in(&d, None, &["confirm", "--not-money", "charge", "--not-money", "POST /pay"]);
    assert_eq!(code, Some(0), "{}", said);
    assert!(std::fs::read_to_string(d.join("quillo.confirmed")).unwrap().contains("not_money = [\"POST /pay\", \"charge\"]"));
    assert_eq!(named(&d), 0);
    // Under `--secure` the program then passes, and the answer is for those doors alone.
    let (code, said) = start_in(&d, None, &["check", "main.qwe", "--secure"]);
    assert_eq!(code, Some(0), "{}", said);
    std::fs::write(d.join("main.qwe"), format!("{src}route POST /pay2 {{ form: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    redirect(\"/\")\n}}\n")).unwrap();
    let (code, said) = start_in(&d, None, &["check", "main.qwe", "--secure"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("error: `POST /pay2` takes money") && said.matches("takes money").count() == 1, "{}", said);
}

#[test]
fn q1850_not_money_is_a_list_and_a_door_given_idempotent_is_no_longer_one_to_answer_for() {
    let keyed = format!("{TABLE}route POST /pay {{ form: {{ to: str, amount: dec }} }} = idempotent(() => {{\n    {INSERT}\n    redirect(\"/\")\n}})\n");
    let d = folder("not-money-keyed", &[("main.qwe", keyed)]);
    let (code, said) = start_in(&d, None, &["confirm", "--not-money", "POST /pay"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("(it names none): nothing written"), "{}", said);
    // What is not a list of texts does not read, and `quillo check` says where.
    let d = folder("not-money-wrong", &[("main.qwe", "route GET / = \"x\"\n".to_string()), ("quillo.confirmed", "[\"main.qwe\"]\nnot_money = \"POST /pay\"\n".to_string())]);
    let (code, said) = start_in(&d, None, &["check", "main.qwe"]);
    assert_eq!(code, Some(1), "{}", said);
    assert!(said.contains("quillo.confirmed:2: error: `not_money` is a list"), "{}", said);
    // A key close to it is told so.
    std::fs::write(d.join("quillo.confirmed"), "[\"main.qwe\"]\nnot_mony = [\"POST /pay\"]\n").unwrap();
    let (_, said) = start_in(&d, None, &["check", "main.qwe"]);
    assert!(said.contains("did you mean `not_money`?"), "{}", said);
    // An answer for a door that is not there is read and changes nothing.
    std::fs::write(d.join("quillo.confirmed"), "[\"main.qwe\"]\nnot_money = [\"POST /gone\"]\n").unwrap();
    let (code, said) = start_in(&d, None, &["check", "main.qwe"]);
    assert_eq!(code, Some(0), "{}", said);
}

#[test]
fn q1852_quillo_new_writes_a_policy_that_says_secure_and_its_programs_pass_under_it() {
    for (name, args) in [("todo", &["new", "app"][..]), ("minimal", &["new", "app", "--minimal"])] {
        let d = folder(&format!("new-{name}"), &[]);
        let (code, said) = start_in(&d, None, args);
        assert_eq!(code, Some(0), "{}", said);
        let app = d.join("app");
        let policy = std::fs::read_to_string(app.join("quillo.policy")).unwrap();
        assert!(policy.ends_with("[run]\nsecure = true\n"), "{}", policy);
        // In force, by the program's own file; and the program passes its check under it.
        let (code, said) = start_in(&app, None, &["policy"]);
        assert_eq!(code, Some(0), "{}", said);
        assert!(said.contains("run.secure = true (--secure)"), "{}", said);
        let (code, said) = start_in(&app, None, &["check"]);
        assert_eq!(code, Some(0), "{}", said);
        assert!(!said.contains("warning") && !said.contains("error"), "{}", said);
        // A start others reach, as it stands, is refused by that file.
        let (code, said) = start_in(&app, None, &["run", "--host", "0.0.0.0", "--port", "18747"]);
        assert_eq!(code, Some(2), "{}", said);
        assert!(said.contains("--host 0.0.0.0 is refused under the policy") && said.contains("quillo.policy (run.secure = true)"), "{}", said);
    }
}

#[test]
fn q1854_a_socket_in_port_and_as_service_by_hand_are_judged_as_any_start() {
    // Found in this branch's review. A process manager's socket path in `$PORT` is a start
    // others reach: with no secret, refused.
    let d = folder("review-port", &[("main.qwe", SESSIONS.to_string())]);
    assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
    for port in ["unix:q.sock", "/tmp/quillo-f116-q.sock"] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe", "--secure"]).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("QUILLO_SECRET").env("PORT", port).stdin(std::process::Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(2), "{}: {}", port, said);
        assert!(said.contains("a start with no QUILLO_SECRET is refused under --secure"), "{}: {}", port, said);
    }
    // A port's number there is a port on loopback, as before: it starts.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe", "--secure"]).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("QUILLO_SECRET").env("PORT", "18748").stdin(std::process::Stdio::null()).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    // `--as-service` written by hand is not a service its app started: no way around.
    let (code, said) = start_in(&d, Some(KEY), &["run", "main.qwe", "--secure", "--as-service", "--host", "0.0.0.0"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("--host 0.0.0.0 is refused under --secure"), "{}", said);
    let (code, said) = start_in(&d, Some(KEY), &["run", "main.qwe", "--secure", "--as-service", "--no-check"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("--no-check is refused under --secure"), "{}", said);
}

// ---- Forms the coverage run found no test for (each line changed runs) -------------------------

#[test]
fn q1853_a_helpers_template_of_one_value_and_its_own_inner_names_are_read() {
    // A template that is one value alone is that value.
    assert_eq!(redirects("cov-one", "fn safe_next(next) -> str = `${local_path(next) ?? \"/\"}`", "safe_next(next)"), Vec::<String>::new());
    assert_eq!(redirects("cov-one-raw", "fn safe_next(next) -> str = `${next}`", "safe_next(next)").len(), 1);
    // A function written inside the helper hides the builtin of its name from there on.
    let inner = "fn safe_next(next) -> str {\n    fn local_path(x) = x\n    local_path(next) ?? \"/\"\n}";
    assert_eq!(redirects("cov-inner-fn", inner, "safe_next(next)").len(), 1);
    // A statement that is neither a `let` nor a return does not end the reading.
    let stmt = "fn safe_next(next) -> str {\n    print(next)\n    if next == \"\" { print(\"empty\") }\n    local_path(next) ?? \"/\"\n}";
    assert_eq!(redirects("cov-stmt", stmt, "safe_next(next)"), Vec::<String>::new());
}

#[test]
fn q1850_money_reached_through_an_assignment_a_loop_a_match_and_helpers_called_twice() {
    let door = |body: &str| format!("route POST /pay {{ form: {{ to: str, amount: str }} }} = {{\n{body}\n    \"ok\"\n}}\n");
    let write = "    db.exec(\"insert into payments (who, amount) values (?, ?)\", to, \"x\")";
    for (name, src) in [
        ("assign", door(&format!("    let a = \"\"\n    a = amount\n    let d = dec(a)\n{write}"))),
        ("for", door(&format!("    for a in [amount] {{\n        print(str(dec(a)))\n    }}\n{write}"))),
        ("match", door(&format!("    let d = match amount {{ a => dec(a) }}\n{write}"))),
        // A helper of two parameters whose second alone is made money.
        ("second", format!("fn pair(label, t) = dec(t)\n{}", door(&format!("    let d = pair(\"x\", amount)\n{write}")))),
    ] {
        let m = money_doors(&format!("cov-flow-{name}"), &src);
        assert_eq!(m.len(), 1, "{}: {:?}", name, m);
        assert!(m[0].contains("its `amount` reaches `dec(...)`"), "{}: {}", name, m[0]);
    }
    for (name, src) in [
        // The first parameter is given the amount, and only the second is made money.
        ("first", format!("fn pair(label, t) = dec(t)\n{}", door(&format!("    let d = pair(amount, \"1\")\n{write}")))),
        // A helper that makes none of its parameter, beside money made of a constant.
        ("plain-helper", format!("fn same(t) = t\n{}", door(&format!("    let d = dec(\"1\")\n    let e = same(amount)\n{write}")))),
        // Helpers in a ring with a maker in it end, and are read as making none.
        ("ring-maker", format!("fn a(x) = b(x)\nfn b(x) = dec(a(x))\n{}", door(&format!("    let d = a(\"1\")\n{write}")))),
        // An input named as the builtin hides it.
        ("hidden", format!("route POST /pay {{ form: {{ to: str, dec: str }} }} = {{\n    let d = dec(to)\n{write}\n    \"ok\"\n}}\n")),
        // A write through a field of a value is no table's.
        ("field-delete", format!("type Pm = {{ id: int, amount: dec }}\ntable pays: Pm\nroute POST /pay {{ form: {{ to: str }} }} = {{\n    let box = {{ pays: {{ a: 1 }} }}\n    box.pays.delete(\"a\")\n{write}\n    \"ok\"\n}}\n")),
        // A map's own `delete`, of a name that is no table.
        ("map-delete", format!("type Pm = {{ id: int, amount: dec }}\ntable pays: Pm\nroute POST /pay {{ form: {{ to: str }} }} = {{\n    let m = {{ a: 1 }}\n    m.delete(\"a\")\n{write}\n    \"ok\"\n}}\n")),
    ] {
        assert_eq!(money_doors(&format!("cov-quiet-{name}"), &src), Vec::<String>::new(), "{}", name);
    }
    // One helper, two doors: read once, and both are named.
    let two = format!("fn cents(t) = money.from_minor(int(t), \"USD\")\nroute POST /a {{ form: {{ to: str, amount: str }} }} = {{\n    let d = cents(amount)\n{write}\n    \"ok\"\n}}\nroute POST /b {{ form: {{ to: str, amount: str }} }} = {{\n    let d = cents(amount)\n{write}\n    \"ok\"\n}}\n");
    assert_eq!(money_doors("cov-twice", &two).len(), 2);
}

#[test]
fn q1850_not_money_is_not_written_into_a_file_that_does_not_read_or_through_a_link() {
    let src = format!("{TABLE}route POST /pay {{ form: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    redirect(\"/\")\n}}\n");
    // A quillo.confirmed that does not read: said, and left as it is.
    let d = folder("cov-nm-bad", &[("main.qwe", src.clone()), ("quillo.confirmed", "[\"main.qwe\"\n".to_string())]);
    let (code, said) = start_in(&d, None, &["confirm", "--not-money", "POST /pay"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.starts_with("quillo confirm: "), "{}", said);
    assert_eq!(std::fs::read_to_string(d.join("quillo.confirmed")).unwrap(), "[\"main.qwe\"\n");
    // One that is a link is not written through.
    #[cfg(unix)]
    {
        let d = folder("cov-nm-link", &[("main.qwe", src), ("real.confirmed", String::new())]);
        std::os::unix::fs::symlink(d.join("real.confirmed"), d.join("quillo.confirmed")).unwrap();
        let (code, said) = start_in(&d, None, &["confirm", "--not-money", "POST /pay"]);
        assert_eq!(code, Some(1), "{}", said);
        assert!(said.contains("is a symbolic link: nothing written"), "{}", said);
        assert_eq!(std::fs::read_to_string(d.join("real.confirmed")).unwrap(), "");
    }
}

#[test]
fn q1850_money_piped_to_by_name_alone_and_in_a_pattern_of_several_or_a_named_one() {
    let write = "    db.exec(\"insert into payments (who, amount) values (?, ?)\", \"x\", \"y\")";
    // Found covering this branch's lines: `amount | dec`, with no brackets, made no money.
    for (name, made, why) in [
        ("dec", "amount | dec", "its `amount` reaches `dec(...)`"),
        ("trim-dec", "amount | trim | dec", "its `amount` reaches `dec(...)`"),
        ("parse", "amount | money.parse", "its `amount` reaches `money.parse"),
    ] {
        let src = format!("route POST /pay {{ form: {{ to: str, amount: str }} }} = {{\n    let d = {made}\n    print(str(d))\n{write}\n    \"ok\"\n}}\n");
        let all = said(&format!("cov-bare-{name}"), &format!("{TABLE}{src}"));
        assert!(!all.iter().any(|m| m.contains("error")), "{}: {:?}", name, all);
        let m: Vec<_> = all.iter().filter(|m| m.contains("takes money")).collect();
        assert_eq!(m.len(), 1, "{}: {:?}", name, all);
        assert!(m[0].contains(why), "{}: {}", name, m[0]);
    }
    // Piped by name to what makes none, and to the program's own `dec`: not named.
    for (name, src) in [
        ("trim", format!("route POST /pay {{ form: {{ to: str, amount: str }} }} = {{\n    let d = amount | trim\n    print(d)\n{write}\n    \"ok\"\n}}\n")),
        ("own-dec", format!("fn dec(t) = t\nroute POST /pay {{ form: {{ to: str, amount: str }} }} = {{\n    let d = amount | dec\n    print(d)\n{write}\n    \"ok\"\n}}\n")),
    ] {
        let all = said(&format!("cov-bare-quiet-{name}"), &format!("{TABLE}{src}"));
        assert!(!all.iter().any(|m| m.contains("error") || m.contains("takes money")), "{}: {:?}", name, all);
    }
    // The input's pattern named whole (`as`), and one of several.
    for (name, pat) in [("as", "{ to: str, amount: dec } as f"), ("alt", "{ to: str, amount: dec } | { to: str, amount: int }"), ("alt-second", "{ to: str, amount: int } | { to: str, amount: dec }")] {
        let src = format!("route POST /pay {{ form: {pat} }} = {{\n{write}\n    \"ok\"\n}}\n");
        let all = said(&format!("cov-pat-{name}"), &format!("{TABLE}{src}"));
        assert!(!all.iter().any(|m| m.contains("error")), "{}: {:?}", name, all);
        assert_eq!(all.iter().filter(|m| m.contains("takes money (its `amount` is `dec`)")).count(), 1, "{}: {:?}", name, all);
    }
    // Several, none of them money.
    let src = format!("route POST /pay {{ form: {{ to: str, amount: int }} | {{ to: str, amount: str }} }} = {{\n{write}\n    \"ok\"\n}}\n");
    assert_eq!(money_doors("cov-pat-none", &src), Vec::<String>::new());
}

#[test]
fn q1851_a_keyed_form_to_a_route_that_takes_no_post_or_to_none_keeps_its_own_warning() {
    let src = "route POST /pay { form: { to: str } } = idempotent(() => { \"ok\" })\nroute GET /see = \"x\"\ncomponent A() { <form method=\"post\" action=\"/see\" idempotent><input name=\"to\"/></form> }\ncomponent B() { <form method=\"post\" action=\"/nowhere\" idempotent><input name=\"to\"/></form> }\nroute GET / = <div><A/><B/></div>\n";
    let all = said("cov-keyed-miss", src);
    assert!(all.iter().any(|m| m.contains("only `GET /see` answers `/see`, and this form sends POST, so it gets a 405")), "{:?}", all);
    assert!(all.iter().any(|m| m.contains("no route answers `/nowhere`, so this form ends at a 404")), "{:?}", all);
    assert!(!all.iter().any(|m| m.contains("this form posts to")), "{:?}", all);
}

#[test]
fn q1850_a_later_confirm_of_new_reaches_keeps_not_money() {
    let src = format!("{TABLE}route POST /pay {{ form: {{ to: str, amount: dec }} }} = {{\n    {INSERT}\n    redirect(\"/\")\n}}\n");
    let d = folder("cov-nm-kept", &[("main.qwe", src.clone())]);
    assert_eq!(start_in(&d, None, &["confirm", "--not-money", "POST /pay"]).0, Some(0));
    // The program then asks another site: one more thing to confirm.
    std::fs::write(d.join("main.qwe"), format!("{src}route GET /far = http.get(\"https://example.com/a\").body\n")).unwrap();
    let (code, said) = start_in(&d, None, &["confirm", "--yes"]);
    assert_eq!(code, Some(0), "{}", said);
    let file = std::fs::read_to_string(d.join("quillo.confirmed")).unwrap();
    assert!(file.contains("not_money = [\"POST /pay\"]") && file.contains("http = [\"example.com\"]"), "{}", file);
    assert_eq!(said_of(&d).into_iter().filter(|m| m.contains("takes money")).count(), 0);
}

#[test]
fn q1854_a_service_needs_a_secret_and_one_its_app_started_is_not_judged_again() {
    // A program with a `service`: its calls are signed, so an open start with no secret is refused.
    let d = folder("cov-service", &[("main.qwe", "service billing = \"billing.qwe\"\nprint(\"done\")\n".to_string()), ("billing.qwe", "fn total() = 1\n".to_string())]);
    assert_eq!(start_in(&d, None, &["confirm", "--yes"]).0, Some(0));
    let (code, said) = start_in(&d, None, &["run", "main.qwe", "--secure", "--trust-proxy", "127.0.0.1"]);
    assert_eq!(code, Some(2), "{}", said);
    assert!(said.contains("a start with no QUILLO_SECRET is refused under --secure: it has a `service`, whose calls are signed") && !said.contains("done"), "{}", said);
    // A service its app started (the app holds its input, and was itself held): not refused for
    // what the app chose. By hand, the same line is refused (the review's test above).
    let d = folder("cov-with-app", &[("main.qwe", "print(\"done\")\n".to_string())]);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_quillo")).args(["run", "main.qwe", "--secure", "--as-service", "--no-check"]).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("QUILLO_POLICY_PATH").env_remove("QUILLO_SECRET").env_remove("PORT").env("QUILLO_STOP_WITH_APP", "1").stdin(std::process::Stdio::null()).output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!said.contains("refused"), "{}", said);
    assert_ne!(out.status.code(), Some(2), "{}", said);
}

#[test]
fn q1850_a_money_door_that_calls_a_service_is_named_by_what_the_service_does() {
    // Found measuring this branch: the rule had each service a money door calls checked a second
    // time, whole. What its server fns do is now asked of the check the service gets anyway, where
    // a door of the program may take money; the answers are the same.
    let svc = "db.exec(\"create table if not exists ledger (id integer primary key, who text, cents integer)\")\nserver fn deposit(who: str, cents: int) {\n    db.exec(\"insert into ledger (who, cents) values (?, ?)\", who, cents)\n    return true\n}\nserver fn balance(who: str) {\n    return len(db.query(\"select cents from ledger where who = ?\", who))\n}\n";
    let head = "service accounts = \"svc.qwe\"\n";
    let doors = |d: &std::path::Path| -> Vec<String> { said_of(d).into_iter().filter(|m| m.contains("takes money")).collect() };
    for (name, main, named) in [
        // Each way the program is seen to maybe take money: a route's field, a `server fn`'s
        // parameter, a record type, the address's own, and `dec` or `money` named in its code.
        ("route", "route POST /pay { form: { to: str, amount: dec } } = {\n    accounts.deposit(to, 1)\n    \"ok\"\n}\n".to_string(), vec!["`POST /pay` takes money (its `amount` is `dec`) and writes (`accounts.deposit`, a call of the service `accounts`)"]),
        ("param", "server fn charge(to: str, price: money) {\n    accounts.deposit(to, 1)\n    return \"ok\"\n}\n".to_string(), vec!["`charge` (a `server fn`) takes money (its parameter `price` is `money`) and writes (`accounts.deposit`, a call of the service `accounts`)"]),
        ("type", "type Pay = { to: str, amount: dec }\nroute POST /pay { json: { p: Pay } } = {\n    accounts.deposit(p.to, 1)\n    \"ok\"\n}\n".to_string(), vec!["`POST /pay` takes money (its `p` is a `Pay`, which holds money)"]),
        ("path", "route POST /pay/:to/:amount(dec) = {\n    accounts.deposit(to, 1)\n    \"ok\"\n}\n".to_string(), vec!["`POST /pay/:to/:amount(dec)` takes money (its `amount` is `dec`)"]),
        ("named", "route POST /pay { form: { to: str, amount: str } } = {\n    let d = dec(amount)\n    accounts.deposit(to, int(d))\n    \"ok\"\n}\n".to_string(), vec!["`POST /pay` takes money (its `amount` reaches `dec(...)`)"]),
        ("module", "route POST /pay { form: { to: str, amount: str } } = {\n    let d = money.parse(amount, \"USD\")\n    accounts.deposit(to, d.minor)\n    \"ok\"\n}\n".to_string(), vec!["`POST /pay` takes money (its `amount` reaches `money.parse"]),
        // A service function that surely writes nothing: the door is not named.
        ("reads", "route POST /see { form: { to: str, amount: dec } } = {\n    str(accounts.balance(to))\n}\n".to_string(), vec![]),
        // Both, in one program: the writer alone.
        ("both", "route POST /see { form: { to: str, amount: dec } } = {\n    str(accounts.balance(to))\n}\nroute POST /pay { form: { to: str, amount: dec } } = {\n    accounts.deposit(to, 1)\n    \"ok\"\n}\n".to_string(), vec!["`POST /pay` takes money"]),
        // No money anywhere, and money with no door but a GET: nothing is named.
        ("plain", "route POST /pay { form: { to: str } } = {\n    accounts.deposit(to, 1)\n    \"ok\"\n}\n".to_string(), vec![]),
        ("get-only", "route GET /show = str(dec(\"1.5\")) + str(accounts.balance(\"x\"))\n".to_string(), vec![]),
    ] {
        let d = folder(&format!("svc-{name}"), &[("main.qwe", format!("{head}{main}")), ("svc.qwe", svc.to_string())]);
        let all = said_of(&d);
        assert!(!all.iter().any(|m| m.contains(": error")), "{}: {:?}", name, all);
        let m = doors(&d);
        assert_eq!(m.len(), named.len(), "{}: {:?}", name, all);
        for (got, want) in m.iter().zip(&named) {
            assert!(got.contains(want), "{}: {}", name, got);
        }
    }
    // A service file that does not read: its own error is said, and the call counts as a write.
    let d = folder("svc-broken", &[("main.qwe", format!("{head}route POST /pay {{ form: {{ to: str, amount: dec }} }} = {{\n    accounts.deposit(to, 1)\n    \"ok\"\n}}\n")), ("svc.qwe", "server fn deposit(who: str, cents: int) {\n    return (\n".to_string())]);
    let all = said_of(&d);
    assert!(all.iter().any(|m| m.starts_with("svc.qwe:")), "{:?}", all);
    assert_eq!(doors(&d).len(), 1, "{:?}", all);
    // Two services, one of which the money door calls: each answers for its own function.
    let d = folder("svc-two", &[
        ("main.qwe", "service accounts = \"svc.qwe\"\nservice notes = \"notes.qwe\"\nroute POST /note { form: { to: str, amount: dec } } = {\n    str(notes.count(to))\n}\nroute POST /pay { form: { to: str, amount: dec } } = {\n    accounts.deposit(to, 1)\n    \"ok\"\n}\n".to_string()),
        ("svc.qwe", svc.to_string()),
        ("notes.qwe", "server fn count(who: str) {\n    return len(who)\n}\n".to_string()),
    ]);
    let m = doors(&d);
    assert_eq!(m.len(), 1, "{:?}", said_of(&d));
    assert!(m[0].contains("`POST /pay` takes money"), "{}", m[0]);
}

#[test]
fn q1850_idempotent_found_in_one_helper_ends_the_walk_and_a_record_is_read_three_types_deep() {
    let write = "    db.exec(\"insert into payments (who, amount) values (?, ?)\", \"x\", \"y\")";
    // Two helpers, the one read first answering through `idempotent`: the door is not named, in
    // either order of the calls.
    for (name, body) in [("last", "    note(to)\n    settle(to)"), ("first", "    settle(to)\n    note(to)")] {
        let src = format!("fn note(t) {{\n    print(t)\n}}\nfn settle(t) {{\n    return idempotent(() => {{\n{write}\n        \"ok\"\n    }})\n}}\nroute POST /pay {{ form: {{ to: str, amount: dec }} }} = {{\n{body}\n}}\n");
        let all = said(&format!("cov-idem-{name}"), &format!("{TABLE}{src}"));
        assert!(!all.iter().any(|m| m.contains(": error") || m.contains("takes money")), "{}: {:?}", name, all);
    }
    // A record that holds money in a record of its own, and one type further, is read; types
    // that name each other end, and hold none.
    let door = format!("route POST /pay {{ json: {{ p: Outer }} }} = {{\n{write}\n    \"ok\"\n}}\n");
    let one = format!("type Inner = {{ amount: dec }}\ntype Outer = {{ inner: Inner }}\n{door}");
    assert_eq!(money_doors("cov-deep-one", &one).len(), 1);
    let near = format!("type Inner = {{ amount: dec }}\ntype Mid = {{ inner: Inner }}\ntype Outer = {{ mid: Mid }}\n{door}");
    let m = money_doors("cov-deep-near", &near);
    assert_eq!(m.len(), 1, "{:?}", m);
    assert!(m[0].contains("its `p` is a `Outer`, which holds money"), "{}", m[0]);
    let ring = format!("type Inner = {{ outer: Outer? }}\ntype Outer = {{ inner: Inner? }}\n{door}");
    let all = said("cov-deep-ring", &format!("{TABLE}{ring}"));
    assert!(!all.iter().any(|m| m.contains("takes money")), "{:?}", all);
}

