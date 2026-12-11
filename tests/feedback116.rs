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
    let src = format!("{helper}\nroute POST /go {{ form: {{ next: str }} }} = respond(\"\", 303, {{ headers: {{ location: safe_next(next) }} }})\n");
    assert_eq!(said("location", &src).into_iter().filter(|m| m.contains(REDIRECT)).collect::<Vec<_>>(), Vec::<String>::new());
    let raw = "fn raw(next) -> str = next";
    let src = format!("{raw}\nroute POST /go {{ form: {{ next: str }} }} = respond(\"\", 303, {{ headers: {{ location: raw(next) }} }})\n");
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
