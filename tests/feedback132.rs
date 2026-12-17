//! FEEDBACK132.md's fixes (branch feedback132), each by its issue.

use quillo::check::{check_source, Diagnostic, Severity};
use std::path::Path;

fn shown(d: &Diagnostic) -> String {
    let sev = match d.severity {
        Severity::Error => "",
        Severity::Warning => " warning:",
        Severity::Hint => " hint:",
    };
    format!("{}{} {}", d.line, sev, d.message)
}

fn diags(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new(".")).diagnostics.iter().map(shown).collect()
}

fn says(src: &str, want: &[&str]) {
    assert_eq!(diags(src), want, "\n--- source ---\n{}", src);
}

fn clean(src: &str) {
    says(src, &[]);
}

/// What the check says where a block's own lines, or a lambda written there, use a `fn` written
/// below them (FEEDBACK132.md, Q-2172, decided 2026-12-17: only another `fn` may).
fn below(name: &str, line: u32) -> String {
    format!("`{0}` is defined below (line {1}): only another `fn` may use a `fn` written below it, so write `{0}` above this line", name, line)
}

/// What it says where a function that uses one written below, itself or through another, is
/// used before that one is made.
fn reaches(name: &str, other: &str, line: u32) -> String {
    format!(
        "`{0}` uses `{1}`, itself or through a function it calls, and `{1}` is defined below (line {2}): write `{1}` above this line, or this line below it",
        name, other, line
    )
}

/// A component whose body is `body`, shown by a route.
fn component(body: &str) -> String {
    format!("component A() {{\n    state n = 0\n{}    <button onclick={{first}}>{{n}}</button>\n}}\nroute GET / {{\n    <A/>\n}}\n", body)
}

// Q-2172: in a component a function called one written below it, and the check said "unknown
// name" for a name that was there, six lines down. Decided 2026-12-17: a block's `fn`s may use
// each other whatever their order, as the top level's do.
#[test]
fn q2172_a_component_fn_may_call_one_written_below_it() {
    clean(&component("    fn first() {\n        second()\n    }\n    fn second() {\n        n += 1\n    }\n"));
    // In a function too.
    clean("fn outer() {\n    fn first() {\n        return second() + 1\n    }\n    fn second() {\n        return 1\n    }\n    return first()\n}\nprint(outer())\n");
}

// A call made in a function's own lines, or by a lambda written there, runs before the `fn`
// below is made, on the server and in the browser: still said, in words that say what may.
#[test]
fn q2172_a_local_fn_below_its_call_in_a_function_is_named_too() {
    says("fn outer() {\n    helper()\n    fn helper() {\n        return 1\n    }\n}\nouter()\n", &[&format!("2 {}", below("helper", 3))]);
    says(
        "fn outer() {\n    let f = () => helper()\n    fn helper() {\n        return 1\n    }\n    return f()\n}\nprint(outer())\n",
        &[&format!("2 {}", below("helper", 3))],
    );
    // In a component's own lines.
    let c = "component A() {\n    let shown = label()\n    fn label() {\n        return \"a\"\n    }\n    <p>{shown}</p>\n}\nroute GET / {\n    <A/>\n}\n";
    says(c, &[&format!("2 {}", below("label", 3))]);
}

// Functions above and below, and one written after, all call the one in the middle: nothing.
#[test]
fn q2172_calls_from_functions_above_and_below_say_nothing() {
    let src = component(
        "    fn first() {\n        second()\n        second()\n    }\n    fn other() {\n        second()\n    }\n    fn second() {\n        n += 1\n    }\n    fn last() {\n        second()\n        other()\n    }\n",
    );
    clean(&src);
}

// Two functions that call each other, in either order.
#[test]
fn q2172_two_fns_that_call_each_other_pass() {
    clean(&component("    fn first() {\n        second()\n    }\n    fn second() {\n        first()\n    }\n"));
    clean("fn outer(n) {\n    fn even(k) {\n        return k == 0 ? true : odd(k - 1)\n    }\n    fn odd(k) {\n        return k == 0 ? false : even(k - 1)\n    }\n    return even(n)\n}\nprint(outer(4))\n");
}

// The forms that must keep working, with nothing said: the order that was asked for, a function
// that calls itself, and the top level, where the order of functions has never mattered.
#[test]
fn q2172_valid_orders_say_nothing() {
    clean(&component("    fn second() {\n        n += 1\n    }\n    fn first() {\n        second()\n    }\n"));
    clean(&component("    fn first() {\n        if n < 3 {\n            n += 1\n            first()\n        }\n    }\n"));
    clean("fn one() {\n    return two()\n}\nfn two() {\n    return 1\n}\nprint(one())\n");
}

// A name that nothing defines is still an unknown name, and so is one a `fn` of another
// component, or of a block that has not begun, defines: neither is "below".
#[test]
fn q2172_a_name_not_there_is_still_unknown() {
    let d = diags(&component("    fn first() {\n        secnod()\n    }\n    fn second() {\n        n += 1\n    }\n"));
    assert_eq!(d.len(), 1, "{:?}", d);
    assert!(d[0].starts_with("4 unknown name `secnod`"), "{:?}", d);
    let two = "component A() {\n    fn first() {\n        second()\n    }\n    <button onclick={first}>a</button>\n}\ncomponent B() {\n    fn second() {\n        return 1\n    }\n    <p>{second()}</p>\n}\nroute GET / {\n    <div><A/><B/></div>\n}\n";
    let d = diags(two);
    assert_eq!(d.len(), 1, "{:?}", d);
    assert!(d[0].starts_with("3 unknown name `second`"), "{:?}", d);
    let block = "fn outer() {\n    helper()\n    if true {\n        fn helper() {\n            return 1\n        }\n        helper()\n    }\n}\nouter()\n";
    let d = diags(block);
    assert_eq!(d.len(), 1, "{:?}", d);
    assert!(d[0].starts_with("2 unknown name `helper`"), "{:?}", d);
    // From inside a function of the block, a `fn` of a block inside another function is not
    // there either.
    let other = "fn outer() {\n    fn first() {\n        return inmost()\n    }\n    fn second() {\n        fn inmost() {\n            return 1\n        }\n        return inmost()\n    }\n    return first() + second()\n}\nprint(outer())\n";
    let d = diags(other);
    assert_eq!(d.len(), 1, "{:?}", d);
    assert!(d[0].starts_with("3 unknown name `inmost`"), "{:?}", d);
}

// A name in letters that are not ASCII, and a long one, are said whole.
#[test]
fn q2172_names_of_any_letters_and_length_are_said_whole() {
    says("fn outer() {\n    let x = última()\n    fn última() {\n        return 1\n    }\n    return x\n}\nprint(outer())\n", &[&format!("2 {}", below("última", 3))]);
    let long = "z".repeat(300);
    let src = format!("fn outer() {{\n    let x = {long}()\n    fn {long}() {{\n        return 1\n    }}\n    return x\n}}\nprint(outer())\n");
    says(&src, &[&format!("2 {}", below(&long, 3))]);
    // And called from another `fn`: nothing.
    clean(&component("    fn first() {\n        última()\n    }\n    fn última() {\n        n += 1\n    }\n"));
    clean(&component(&format!("    fn first() {{\n        {long}()\n    }}\n    fn {long}() {{\n        n += 1\n    }}\n")));
}

// A `let` read before it is written in a function is said as it was (Q-524): the `fn` case took
// nothing from it.
#[test]
fn q2172_a_let_read_before_it_is_written_is_said_as_before() {
    says("fn f() {\n    print(tmp)\n    let tmp = 1\n}\nf()\n", &["2 `tmp` is used before it is defined (line 3)"]);
}

// A call two lambdas deep in the function's own lines is said too, at its own line.
#[test]
fn q2172_a_call_two_closures_deep_is_said() {
    let src = "fn outer() {\n    let f = () => {\n        let g = () => helper()\n        return g()\n    }\n    fn helper() {\n        return 1\n    }\n    return f()\n}\nprint(outer())\n";
    says(src, &[&format!("3 {}", below("helper", 6))]);
}

// One function's unknown name is said and forgotten, and the next function's call above its
// `fn` is still found: the names waiting are emptied with the list, not before.
#[test]
fn q2172_an_unknown_name_in_one_function_does_not_hide_the_next_ones() {
    let src = "fn a() {\n    nope_at_all()\n}\nfn b() {\n    helper()\n    fn helper() {\n        return 1\n    }\n}\na()\nb()\n";
    let d = diags(src);
    assert_eq!(d.len(), 2, "{:?}", d);
    assert!(d[0].starts_with("2 unknown name `nope_at_all`"), "{:?}", d);
    assert_eq!(d[1], format!("5 {}", below("helper", 6)));
    // The same name unknown in one function and written below in the next: each as it is.
    let src = "fn a() {\n    helper()\n}\nfn b() {\n    helper()\n    fn helper() {\n        return 1\n    }\n}\na()\nb()\n";
    let d = diags(src);
    assert_eq!(d.len(), 2, "{:?}", d);
    assert!(d[0].starts_with("2 unknown name `helper`"), "{:?}", d);
    assert_eq!(d[1], format!("5 {}", below("helper", 6)));
}

// 3,000 names nothing defines above 3,000 local functions of other names: each is an unknown
// name, once, in order, and none is "below". (Each local `fn` asks whether a call waits for it;
// the names waiting are a set, so it asks nothing of the list. Measured in the commit.)
#[test]
fn q2172_many_unknown_names_above_many_local_fns_are_each_said_once() {
    let n = 3000;
    let mut src = String::from("fn outer() {\n");
    for i in 0..n {
        src.push_str(&format!("    unknown_name_number_{i}()\n"));
    }
    for i in 0..n {
        src.push_str(&format!("    fn local_{i}() {{\n        return {i}\n    }}\n"));
    }
    src.push_str("}\nouter()\n");
    let d = diags(&src);
    assert_eq!(d.len(), n, "{} said", d.len());
    for (i, m) in d.iter().enumerate() {
        assert!(m.starts_with(&format!("{} unknown name `unknown_name_number_{}`", i + 2, i)), "{}: {}", i, m);
    }
}

// And 3,000 calls, each above its own function: each said at its line, with its function's.
#[test]
fn q2172_many_calls_each_above_their_fn_are_each_said_with_their_line() {
    let n = 3000;
    let mut src = String::from("fn outer() {\n");
    for i in 0..n {
        src.push_str(&format!("    local_{i}()\n"));
    }
    for i in 0..n {
        src.push_str(&format!("    fn local_{i}() {{\n        return {i}\n    }}\n"));
    }
    src.push_str("}\nouter()\n");
    let d = diags(&src);
    assert_eq!(d.len(), n, "{} said", d.len());
    for (i, m) in d.iter().enumerate() {
        assert_eq!(*m, format!("{} {}", i + 2, below(&format!("local_{i}"), (2 + n + 3 * i) as u32)));
    }
}

// The edges of the count: no call above (nothing said), one, and a body that is only the
// function.
#[test]
fn q2172_none_and_one() {
    clean("fn outer() {\n    fn helper() {\n        return 1\n    }\n    return helper()\n}\nprint(outer())\n");
    clean("fn outer() {\n    fn helper() {\n        return 1\n    }\n}\nouter()\n");
    says("fn outer() {\n    helper()\n    fn helper() {\n        return 1\n    }\n    return helper()\n}\nprint(outer())\n", &[&format!("2 {}", below("helper", 3))]);
}

// Each way a `fn` may reach one written below it: through another, two deep, from a lambda in
// it, from a `fn` inside it, as `x.f()`, and three written in the reverse of their calls.
#[test]
fn q2172_functions_reach_each_other_whatever_their_order() {
    clean("fn outer() {\n    fn a() {\n        return b() + 1\n    }\n    fn b() {\n        return c() + 1\n    }\n    fn c() {\n        return 1\n    }\n    return a()\n}\nprint(outer())\n");
    clean("fn outer() {\n    fn a() {\n        let g = () => b()\n        return g()\n    }\n    fn b() {\n        return 1\n    }\n    return a()\n}\nprint(outer())\n");
    clean("fn outer() {\n    fn a() {\n        fn inner() {\n            return b()\n        }\n        return inner()\n    }\n    fn b() {\n        return 1\n    }\n    return a()\n}\nprint(outer())\n");
    clean("fn outer(x: int) {\n    fn a() {\n        return x.double()\n    }\n    fn double(v: int) {\n        return v * 2\n    }\n    return a()\n}\nprint(outer(3))\n");
    // A `fn` of the program's of the same name: the block's own is the one meant from its other
    // functions, on both sides, and nothing is said.
    clean("fn helper() {\n    return 1\n}\nfn outer() {\n    fn a() {\n        return helper()\n    }\n    fn helper() {\n        return 2\n    }\n    return a()\n}\nprint(outer(), helper())\n");
    // One that calls itself too, and one called on a value once both are made, from a `fn` and
    // from the body.
    clean("fn outer() {\n    fn a(n) {\n        return b() + (n > 0 ? a(n - 1) : 0)\n    }\n    fn b() {\n        return 1\n    }\n    return a(2)\n}\nprint(outer())\n");
    clean("fn outer() {\n    fn a(n) {\n        return b(n)\n    }\n    fn c() {\n        return 3.a()\n    }\n    fn b(n) {\n        return n\n    }\n    return 4.a() + c()\n}\nprint(outer())\n");
    // In a block inside the function, as in its body.
    clean("fn outer(c: bool) {\n    if c {\n        fn a() {\n            return b()\n        }\n        fn b() {\n            return 1\n        }\n        return a()\n    }\n    return 0\n}\nprint(outer(true))\n");
}

// A `fn` that reaches one written below, itself or through others, is not used before that one
// is made: in the block's own lines, or in a lambda written there.
#[test]
fn q2172_a_fn_that_reaches_one_below_is_used_once_that_one_is_made() {
    says(
        "fn outer() {\n    fn first() {\n        return second()\n    }\n    let x = first()\n    fn second() {\n        return 1\n    }\n    return x\n}\nprint(outer())\n",
        &[&format!("5 {}", reaches("first", "second", 6))],
    );
    // Two deep.
    says(
        "fn outer() {\n    fn first() {\n        return mid()\n    }\n    fn mid() {\n        return second()\n    }\n    let x = first()\n    fn second() {\n        return 1\n    }\n    return x\n}\nprint(outer())\n",
        &[&format!("8 {}", reaches("first", "second", 9))],
    );
    // From a lambda written in the block's lines.
    says(
        "fn outer() {\n    fn first() {\n        return second()\n    }\n    let g = () => first()\n    fn second() {\n        return 1\n    }\n    return g()\n}\nprint(outer())\n",
        &[&format!("5 {}", reaches("first", "second", 6))],
    );
    // Called on a value.
    says(
        "fn outer() {\n    fn first(n) {\n        return second(n)\n    }\n    let x = 3.first()\n    fn second(n) {\n        return n\n    }\n    return x\n}\nprint(outer())\n",
        &[&format!("5 {}", reaches("first", "second", 6))],
    );
    // Used after both are made: nothing.
    clean("fn outer() {\n    fn first() {\n        return mid()\n    }\n    fn mid() {\n        return second()\n    }\n    fn second() {\n        return 1\n    }\n    return first()\n}\nprint(outer())\n");
}

// An inner block's `fn` not made yet, called in that block's own lines inside a `fn` of the
// outer block: the outer block's `fn` of that name, written below, is the one both sides call.
#[test]
fn q2172_an_inner_blocks_fn_not_made_yet_leaves_the_outer_ones() {
    let c = "component E() {\n    state out = \"-\"\n    fn f() {\n        let r = if true {\n            let got = helper()\n            fn helper() {\n                return \"inner\"\n            }\n            got + \"/\" + helper()\n        } else { \"\" }\n        out = r\n    }\n    fn helper() {\n        return \"outer\"\n    }\n    <button onclick={f}>{out}</button>\n}\nroute GET / {\n    <E/>\n}\n";
    clean(c);
}

// With Q-2173: a closure names the outer `fn` written below, and a `let` or a `fn` of that name
// follows in the closure's own function. The server's closure finds the inner one, the browser's
// the outer one (measured: "inner" and "outer"), as where the outer `fn` is above. Found by
// writing neighbouring functions of the programs here in the reverse order.
#[test]
fn q2172_a_let_below_a_closure_that_names_an_outer_fn_below() {
    let src = |inner: &str| format!("fn outer() {{\n    fn inner() {{\n{}    }}\n    fn helper() {{\n        return 1\n    }}\n    return inner()\n}}\nprint(outer())\n", inner);
    says(&src("        let g = () => helper()\n        let helper = () => 2\n        return g()\n"), &[&format!("4 {}", under("helper", 3, "the one from line 7"))]);
    says(&src("        let g = () => helper()\n        fn helper() {\n            return 2\n        }\n        return g()\n"), &[&format!("4 {}", under("helper", 3, "the one from line 9"))]);
    // Called on a value, and kept by the `let`'s own value.
    says(&src("        let v = 3\n        let g = () => v.helper()\n        let helper = 5\n        return str(g()) + str(helper)\n").replace("fn helper()", "fn helper(x)").replace("return 1", "return x"), &[&format!("5 {}", under("helper", 4, "the one from line 8"))]);
    says(&src("        let helper = { get: () => helper() }\n        return helper.get()\n"), &[&format!("3 {}", held("helper", 3, "the one from line 6"))]);
    // Read in the function's own lines, then the `let`: in order, the same on both sides. And a
    // function `map` runs there and then has the outer one on both.
    clean(&src("        let was = helper()\n        let helper = 2\n        return was + helper\n"));
    clean(&src("        let helper = map([1], (x) => x + helper())\n        return helper[0]\n"));
}

// A `fn` called before its line is held to what it takes, as one above is.
#[test]
fn q2172_a_call_to_a_fn_below_is_checked_against_what_it_takes() {
    let d = diags("fn outer() {\n    fn a() {\n        return b(1, 2, 3)\n    }\n    fn b(x: int) {\n        return x\n    }\n    return a()\n}\nprint(outer())\n");
    assert_eq!(d.len(), 1, "{:?}", d);
    assert!(d[0].starts_with("3 `b` takes 1 argument, got 3"), "{:?}", d);
}

// 3,000 local functions, each calling the next, written in that order: nothing, and quickly.
#[test]
fn q2172_three_thousand_fns_each_calling_the_next() {
    let n = 3000;
    let mut src = String::from("fn outer() {\n");
    for i in 0..n - 1 {
        src.push_str(&format!("    fn f{}() {{\n        return f{}() + 1\n    }}\n", i, i + 1));
    }
    src.push_str(&format!("    fn f{}() {{\n        return 1\n    }}\n    return f0()\n}}\nprint(outer())\n", n - 1));
    clean(&src);
}

// The check keeps which variables hold an address written in the program, for the warning that a
// visitor may choose where a request goes: a name is kept only once one does (it is not copied
// before that, to win back what knowing the `fn`s below costs). One given such an address later
// on, one that hides it, one that loses it and one set by a lambda are told apart as before.
#[test]
fn q2172_an_address_given_to_a_variable_later_is_known_and_hidden_as_before() {
    let http = |body: &str| {
        let src = format!("fn f(q) {{\n{}}}\nprint(f(env(\"X\")))\n", body);
        let d = diags(&src);
        assert!(d.iter().all(|m| m.contains("the host `http.get` goes to comes from a value")), "{:?}", d);
        d.iter().map(|m| m.split(' ').next().unwrap().parse().unwrap()).collect::<Vec<u32>>()
    };
    let at = "\"https://api.example.com/x\"";
    assert_eq!(http("    return http.get(q)\n"), [2]);
    assert_eq!(http(&format!("    let u = q\n    u = {at}\n    return http.get(u)\n")), [0u32; 0]);
    assert_eq!(http(&format!("    let u = {at}\n    if q != \"\" {{\n        let u = q\n        return http.get(u)\n    }}\n    return http.get(u)\n")), [5]);
    assert_eq!(http(&format!("    let u = {at}\n    u = q\n    return http.get(u)\n")), [4]);
    assert_eq!(http(&format!("    let u = q\n    let g = () => {{\n        u = {at}\n        return http.get(u)\n    }}\n    return g()\n")), [0u32; 0]);
    // Given in an inner block, hidden there, and read after it.
    assert_eq!(http(&format!("    let u = q\n    if q != \"\" {{\n        let w = q\n        u = {at}\n        let u = w\n        return http.get(u)\n    }}\n    return http.get(u)\n")), [7]);
}

// ---- Q-2173 ----

/// What the check says of a name used above its `let` or its `state`.
fn before(name: &str, line: u32) -> String {
    format!("`{}` is used before it is defined (line {})", name, line)
}

/// What it says of a `let` written below a function (the one of line `by`) that uses the name
/// from outside the block.
fn under(name: &str, by: u32, other: &str) -> String {
    format!(
        "`{0}` is defined here, below a function that uses `{0}` (line {1}): that function would find this one on the server and {2} in the browser, so rename one, or write this line above the function",
        name, by, other
    )
}

fn diags_in(src: &str, dir: &Path) -> Vec<String> {
    check_source(src, "t.qwe", dir).diagnostics.iter().map(shown).collect()
}

// Q-2173, the first form: a closure read a `let` written below it. The server read it when the
// closure ran (11), the browser's code did not start ("unknown name"), and the check passed both
// (decided 2026-12-17: one rule, a name exists from its line down).
#[test]
fn q2173_a_closure_that_reads_a_let_written_below_it_is_said() {
    says("fn f() {\n    let g = () => soon + 1\n    let soon = 10\n    return g()\n}\nprint(f())\n", &[&format!("2 {}", before("soon", 3))]);
    says("fn f() {\n    fn g() {\n        return soon + 1\n    }\n    let soon = 10\n    return g()\n}\nprint(f())\n", &[&format!("3 {}", before("soon", 5))]);
    // In a component's body, as a lambda and as a `fn`.
    let c = "component B() {\n    let total = () => base + 1\n    let base = 10\n    <p>{total()}</p>\n}\nroute GET / {\n    <B/>\n}\n";
    says(c, &[&format!("2 {}", before("base", 3))]);
    let c = "component B() {\n    fn total() {\n        return base + 1\n    }\n    let base = 10\n    <p>{total()}</p>\n}\nroute GET / {\n    <B/>\n}\n";
    says(c, &[&format!("3 {}", before("base", 5))]);
    // Two closures deep, and from a block of the function: each read at its own line.
    says(
        "fn f() {\n    let g = () => {\n        let h = () => deep\n        return h()\n    }\n    let deep = 1\n    return g()\n}\nprint(f())\n",
        &[&format!("3 {}", before("deep", 6))],
    );
    says(
        "fn f(c) {\n    let g = () => 0\n    if c {\n        g = () => after_it\n    }\n    let after_it = 1\n    return g() + after_it\n}\nprint(f(true))\n",
        &[&format!("4 {}", before("after_it", 6))],
    );
    // The `let` below holds a function: the same.
    says("fn f() {\n    let g = () => soon()\n    let soon = () => 1\n    return g()\n}\nprint(f())\n", &[&format!("2 {}", before("soon", 3))]);
    // Several reads, and the `let` is not called unused.
    says(
        "fn f() {\n    let a = () => x\n    let b = () => x + 1\n    let x = 1\n    return a() + b()\n}\nprint(f())\n",
        &[&format!("2 {}", before("x", 4)), &format!("3 {}", before("x", 4))],
    );
}

// A `state` written below the functions that read it or set it: said in the same words, where
// the read was "unknown name" and the set "it was never declared (use `let n = …`)".
#[test]
fn q2173_a_state_or_a_let_below_a_function_that_reads_or_sets_it() {
    let c = "component A() {\n    fn show() {\n        return n\n    }\n    fn bump() {\n        n += 1\n    }\n    state n = 0\n    <button onclick={bump}>{show()}</button>\n}\nroute GET / {\n    <A/>\n}\n";
    says(c, &[&format!("3 {}", before("n", 8)), &format!("6 {}", before("n", 8))]);
    says("fn f() {\n    let put = () => {\n        b = 5\n    }\n    let b = 2\n    put()\n    return b\n}\nprint(f())\n", &[&format!("3 {}", before("b", 5))]);
    // Read in the body itself, above its `state`.
    let c = "component A() {\n    let twice = n * 2\n    state n = 0\n    <p>{twice}</p>\n}\nroute GET / {\n    <A/>\n}\n";
    says(c, &[&format!("2 {}", before("n", 3))]);
    // A name nothing defines is said as it was, in a function and at the top level.
    says("fn f() {\n    zz = 5\n}\nf()\n", &["2 cannot assign to `zz`: it was never declared (use `let zz = …`)"]);
    says("fn f() {\n    let put = () => {\n        zz = 5\n    }\n    put()\n}\nf()\n", &["3 cannot assign to `zz`: it was never declared (use `let zz = …`)"]);
    says("zz = 5\n", &["1 cannot assign to `zz`: it was never declared (use `let zz = …`)"]);
}

// The second form, the silent one: the name exists outside, and a `let` below the closure
// defines it again. Measured in one page: the server gave 2 and the browser 1.
#[test]
fn q2173_a_let_below_a_function_that_uses_the_name_from_outside() {
    // The repro: the outer name is the function's around.
    let repro = "fn outer() {\n    let base = 1\n    fn pick() {\n        let f = () => base\n        let base = 2\n        return f()\n    }\n    return pick()\n}\nprint(outer())\n";
    says(repro, &[&format!("5 {}", under("base", 4, "the one from line 2"))]);
    // The program's own name.
    says("let rate = 1\nfn f() {\n    let g = () => rate\n    let rate = 2\n    return g()\n}\nprint(f())\n", &[&format!("4 {}", under("rate", 3, "the one from line 1"))]);
    // A parameter.
    says(
        "fn outer(b) {\n    fn inner() {\n        let f = () => b\n        let b = 2\n        return f()\n    }\n    return inner()\n}\nprint(outer(1))\n",
        &[&format!("4 {}", under("b", 3, "the one from line 1"))],
    );
    // A block inside the function holds the closure and the `let`.
    says(
        "fn f() {\n    let b = 1\n    let r = 0\n    if true {\n        let g = () => b\n        let b = 2\n        r = g()\n    }\n    return r + b\n}\nprint(f())\n",
        &[&format!("6 {}", under("b", 5, "the one from line 2"))],
    );
    // A local `fn` reads it, and it is called before and after.
    says(
        "fn outer() {\n    let b = 1\n    fn inner() {\n        fn g() {\n            return b\n        }\n        let first = g()\n        let b = 2\n        return first + g()\n    }\n    return inner()\n}\nprint(outer())\n",
        &[&format!("8 {}", under("b", 4, "the one from line 2"))],
    );
    // The closure sets the name (measured: 5/1 on the server, 2/5 in the browser).
    says(
        "fn outer() {\n    let b = 1\n    fn inner() {\n        let put = () => {\n            b = 5\n        }\n        let b = 2\n        put()\n        return b\n    }\n    return inner() + b\n}\nprint(outer())\n",
        &[&format!("7 {}", under("b", 4, "the one from line 2"))],
    );
    // A builtin's name.
    says("fn f(xs) {\n    let g = () => len(xs)\n    let len = 3\n    return g() + len\n}\nprint(f([1]))\n", &[&format!("3 {}", under("len", 2, "the builtin"))]);
    // A component's `state` of the page state's name, below a function that reads it.
    let c = "state cart = 1\ncomponent A() {\n    fn show() {\n        return cart\n    }\n    state cart = 0\n    <p>{show()}{cart}</p>\n}\nroute GET / {\n    <A/>\n}\n";
    says(c, &[&format!("6 {}", under("cart", 3, "the one from line 1"))]);
}

// One error for a `let`, whatever the number of functions above it that read the name: it names
// the last of them. A read in the function's own lines, after its closure's, does not hide the
// closure's.
#[test]
fn q2173_one_error_a_let_naming_the_last_reader() {
    says(
        "fn outer() {\n    let b = 1\n    fn inner() {\n        let f = () => b\n        let g = () => b + 1\n        let b = 2\n        return f() + g()\n    }\n    return inner()\n}\nprint(outer())\n",
        &[&format!("6 {}", under("b", 5, "the one from line 2"))],
    );
    // `mid` reads `b` itself after its closure `f` did: the `let` in `mid` is below `f`.
    says(
        "fn outer() {\n    let b = 1\n    fn mid() {\n        let f = () => b\n        let seen = b\n        let b = 2\n        return f() + seen\n    }\n    return mid()\n}\nprint(outer())\n",
        &[&format!("6 {}", under("b", 4, "the one from line 2"))],
    );
    // The `let` is in the outer function, below a function whose own closure reads the name.
    says(
        "let b = 1\nfn outer() {\n    fn mid() {\n        let f = () => b\n        return f()\n    }\n    let b = 2\n    return mid() + b\n}\nprint(outer())\n",
        &[&format!("7 {}", under("b", 4, "the one from line 1"))],
    );
}

// What both sides read alike is passed as before.
#[test]
fn q2173_what_both_sides_read_alike_is_passed() {
    // A second `let` in the same scope is one variable (measured: 2 and 2).
    clean("fn f() {\n    let b = 1\n    let g = () => b\n    let b = 2\n    return g()\n}\nprint(f())\n");
    // A later block's `let` is not around the closure (measured: 21 and 21).
    clean("fn f() {\n    let b = 1\n    let g = () => b\n    if true {\n        let b = 2\n        return g() + b * 10\n    }\n    return g()\n}\nprint(f())\n");
    // The closure is written below the `let`.
    clean("let rate = 1\nfn f() {\n    let rate = 2\n    let g = () => rate\n    return g()\n}\nprint(f() + rate)\n");
    // A read in the function's own lines, in order, then the `let`.
    clean("let rate = 1\nfn f() {\n    let was = rate\n    let rate = 2\n    return was + rate\n}\nprint(f())\n");
    // A loop's variable, a lambda's parameter and a pattern's name are new scopes.
    clean("fn f() {\n    let b = 1\n    let g = () => b\n    let t = 0\n    for b in [1, 2] {\n        t += b\n    }\n    let h = (b) => b + 1\n    return g() + t + h(1)\n}\nprint(f())\n");
    // Two functions, each with its own.
    clean("let n = 1\nfn a() {\n    let g = () => n\n    return g()\n}\nfn b() {\n    let n = 2\n    return n\n}\nprint(a() + b())\n");
    // The closure was made outside the block that holds the `let`.
    clean("fn f() {\n    let b = 1\n    let g = () => b\n    fn inner() {\n        let b = 2\n        return g() + b\n    }\n    return inner()\n}\nprint(f())\n");
    // At the top level a function reads a `let` written below it, as before (Q-514 holds the call).
    clean("fn total() {\n    return base + 1\n}\nlet base = 10\nprint(total())\n");
    // A record's field of a function's name is no use of that function.
    clean("fn total(xs) {\n    return len(xs)\n}\nfn f(rows) {\n    let g = () => rows[0].total\n    let total = 3\n    return str(g()) + str(total)\n}\nprint(f([{ total: 1 }]), total([]))\n");
}

// A function called on a value (`v.double()`, and `v.double` with no brackets) is a use of that
// function, where the value is surely no record; one of the closure's own is not marked, and at
// the top level a block's lines are the server's alone.
#[test]
fn q2173_a_function_called_on_a_value_is_a_use_of_it() {
    let called = "fn outer() {\n    fn double(x) {\n        return x * 2\n    }\n    fn inner() {\n        let v = 3\n        let g = () => v.double()\n        let double = 5\n        return g() + double\n    }\n    return inner()\n}\nprint(outer())\n";
    says(called, &[&format!("8 {}", under("double", 7, "the one from line 2"))]);
    let read = "fn double(x) {\n    return x * 2\n}\nfn f() {\n    let v = 3\n    let g = () => v.double\n    let double = 5\n    return g() + double\n}\nprint(f(), double(1))\n";
    says(read, &[&format!("7 {}", under("double", 6, "the one from line 1"))]);
    says("fn f(xs: list) {\n    let g = () => xs.len()\n    let len = 3\n    return g() + len\n}\nprint(f([1]))\n", &[&format!("3 {}", under("len", 2, "the builtin"))]);
    // The function is the closure's own: nothing outside is used.
    clean("fn twice(x) {\n    return x * 2\n}\nfn f() {\n    let g = () => {\n        let twice = (x) => x * 3\n        let v = 3\n        return v.twice()\n    }\n    let w = g()\n    return w + twice(1)\n}\nprint(f())\n");
    // A block of the top level, where no browser reads the lines.
    clean("let base = 1\nif base == 1 {\n    let f = () => base\n    let base = 2\n    print(f(), base)\n}\n");
}

// A function the closure calls reads names of the program's as its own: they are not the
// closure's reads.
#[test]
fn q2173_what_a_called_function_reads_is_not_the_closures() {
    clean("let rate = 1\nfn helper() {\n    return rate\n}\nfn f() {\n    let g = () => helper()\n    let rate = 2\n    return g() + rate\n}\nprint(f())\n");
    let c = "let title = \"t\"\nfn save() {\n    print(title)\n}\ncomponent A() {\n    let rows = [1, 2] | map((r) => <button onclick={save}>{r}</button>)\n    let title = \"x\"\n    <div>{rows}{title}</div>\n}\nroute GET / {\n    <A/>\n}\n";
    clean(c);
}

// Another file's name is said with its file.
#[test]
fn q2173_another_files_name_is_said_with_its_file() {
    let dir = std::env::temp_dir().join(format!("quillo-f132-files-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::write(dir.join("lib/m.qwe"), "fn price(x) {\n    return x * 2\n}\n").unwrap();
    let got = diags_in("import lib/m.qwe use price\nfn f() {\n    let g = () => price(1)\n    let price = 3\n    return g() + price\n}\nprint(f())\n", &dir);
    assert_eq!(got, [format!("4 {}", under("price", 3, "the one from lib/m.qwe:1"))]);
    let _ = std::fs::remove_dir_all(&dir);
}

// Names in other letters, one letter long and 300 long; none, one and many.
#[test]
fn q2173_names_and_numbers() {
    for name in ["x", "größe", "名前", &"n".repeat(300)] {
        let src = format!("fn f() {{\n    let g = () => {0}\n    let {0} = 1\n    return g()\n}}\nprint(f())\n", name);
        says(&src, &[&format!("2 {}", before(name, 3))]);
        let src = format!("let {0} = 1\nfn f() {{\n    let g = () => {0}\n    let {0} = 2\n    return g()\n}}\nprint(f())\n", name);
        says(&src, &[&format!("4 {}", under(name, 3, "the one from line 1"))]);
    }
    // 300 functions, each with a closure and a `let` below it: 300 errors, each at its line.
    let mut src = String::from("let v = 1\n");
    let mut want = Vec::new();
    for i in 0..300 {
        src.push_str(&format!("fn f{}() {{\n    let g = () => v\n    let v = 2\n    return g()\n}}\n", i));
        want.push(format!("{} {}", 4 + 5 * i, under("v", 3 + 5 * i as u32, "the one from line 1")));
    }
    assert_eq!(diags(&src), want);
    // 2,000 closures that read names from outside, above 2,000 `let`s of other names: nothing.
    let mut src = String::from("fn f() {\n    let a = 1\n");
    for i in 0..2000 {
        src.push_str(&format!("    let g{0} = () => a + {0}\n    let w{0} = g{0}()\n", i));
    }
    src.push_str("    return len([a");
    for i in 0..2000 {
        src.push_str(&format!(", w{}", i));
    }
    src.push_str("])\n}\nprint(f())\n");
    clean(&src);
}

/// What it says of a `let` whose own value holds a function that uses the name from before it.
fn held(name: &str, by: u32, other: &str) -> String {
    format!(
        "`{0}` is defined here, and its value holds a function that uses `{0}` (line {1}): run after this line, that function finds this `{0}` on the server and {2} in the browser, so rename one",
        name, by, other
    )
}

// Found by CI on Q-2173's first commit: a function in a `let`'s own value is not a function
// written above the `let`, and two of FEEDBACK66's programs (Q-950) no longer passed. With no
// such name before the `let`, a function the value keeps has the `let`'s own on both sides; with
// one, a function `map` and the like run there and then has the one before on both.
#[test]
fn q2173_a_function_in_a_lets_own_value_is_not_above_it() {
    // The `let`'s own name, kept by its value: in a function, two functions deep, in a
    // component's body and in its handler.
    clean("fn f() {\n    let me = { name: \"me\", self: () => me.name }\n    return me.self()\n}\nprint(f())\n");
    clean("fn f() {\n    let me = { self: () => () => me.name, name: \"me\" }\n    return me.self()()\n}\nprint(f())\n");
    let c = "component A() {\n    state n = 0\n    let me = { name: \"me\", self: () => me.name }\n    <button onclick={() => {\n        let it = { name: \"it\", self: () => it.name }\n        n = len(it.self())\n    }}>{me.self()}{n}</button>\n}\nroute GET / {\n    <A/>\n}\n";
    clean(c);
    // A name from before, read by a function each builtin calls there and then: an outer local,
    // a parameter, the program's, in each form of the call.
    clean("fn f(p) {\n    let k = 3\n    if true {\n        let k = map([1], (x) => x + k)\n        let p = map([1], (x) => x + p)\n        return k[0] + p[0]\n    }\n    return 0\n}\nprint(f(5))\n");
    clean("let g = 10\nfn f() {\n    let g = map([1], (x) => x + g)\n    return g[0]\n}\nprint(f())\n");
    for call in [
        "[1, 2].map((x) => x * n)",
        "[1, 2] | filter((x) => x > n)",
        "find([1, 2], (x) => x == n)",
        "any([1, 2], (x) => x == n)",
        "all([1, 2], (x) => x == n)",
        "sort_by([2, 1], (x) => x + n)",
        "count([1, 2], (x) => x == n)",
        "group_by([1, 2], (x) => x + n)",
        "reduce([1, 2], 0, (t, x) => t + x + n)",
        "map([[1]], (r) => map(r, (x) => x + n))",
    ] {
        clean(&format!("fn f() {{\n    let n = 2\n    if true {{\n        let n = {}\n        return n\n    }}\n    return n\n}}\nprint(f())\n", call));
    }
}

// What still differs, or fails on both sides, is still said.
#[test]
fn q2173_a_function_in_a_lets_own_value_that_differs_is_said() {
    // Kept by the value, with a name from before: the server's finds the `let`'s, the
    // browser's the one before (measured: "the new one" and "the one before").
    let kept = "fn f() {\n    let k = 1\n    if true {\n        let k = { v: 2, get: () => k }\n        return k.get()\n    }\n    return k\n}\nprint(f())\n";
    says(kept, &[&format!("4 {}", held("k", 4, "the one from line 2"))]);
    // The value is the function, the program's name, a callback run later, a function `map`
    // gives back, a function given to a function of the program's.
    says("let n = 1\nfn f() {\n    let n = () => n\n    return n()\n}\nprint(f())\n", &[&format!("3 {}", held("n", 3, "the one from line 1"))]);
    says(
        "fn f() {\n    let t = 1\n    if true {\n        let t = run_after(10, () => print(t))\n    }\n    return t\n}\nprint(f())\n",
        &[&format!("4 {}", held("t", 4, "the one from line 2"))],
    );
    says(
        "fn f() {\n    let k = 1\n    if true {\n        let k = map([1], (x) => () => x + k)\n        return k[0]()\n    }\n    return k\n}\nprint(f())\n",
        &[&format!("4 {}", held("k", 4, "the one from line 2"))],
    );
    says(
        "fn apply(g) {\n    return g()\n}\nfn f() {\n    let k = 1\n    if true {\n        let k = apply(() => k + 1)\n        return k\n    }\n    return k\n}\nprint(f())\n",
        &[&format!("7 {}", held("k", 7, "the one from line 5"))],
    );
    // One kept and others run at once, in each order.
    for value in [
        "{ a: map([1], (x) => x + k), b: () => k }",
        "{ b: () => k, a: map([1], (x) => x + k) }",
        "{ a: map([1], (x) => x + k), b: () => k, c: map([2], (x) => x + k) }",
    ] {
        let src = format!("fn f() {{\n    let k = 1\n    if true {{\n        let k = {}\n        return k.b()\n    }}\n    return k\n}}\nprint(f())\n", value);
        says(&src, &[&format!("4 {}", held("k", 4, "the one from line 2"))]);
    }
    // A function written above the `let` reads the name too: said of it, as before.
    says(
        "fn f() {\n    let k = 1\n    if true {\n        let g = () => k\n        let k = map([1], (x) => x + k)\n        return g()\n    }\n    return 0\n}\nprint(f())\n",
        &[&format!("5 {}", under("k", 4, "the one from line 2"))],
    );
    // A function run at once in one `let`'s value still reads its names above another `let`.
    says(
        "fn f() {\n    let b = 1\n    if true {\n        let k = map([1], (x) => x + b)\n        let b = 2\n        return k[0] + b\n    }\n    return 0\n}\nprint(f())\n",
        &[&format!("5 {}", under("b", 4, "the one from line 2"))],
    );
    // No such name before, and `map` runs the function at once: there is none yet on either side.
    says("fn f() {\n    let k = map([1], (x) => x + k)\n    return k\n}\nprint(f())\n", &[&format!("2 {}", before("k", 2))]);
    // The value reads the name itself, outside its functions.
    says("fn f() {\n    let k = k + 1\n    return k\n}\nprint(f())\n", &[&format!("2 {}", before("k", 2))]);
    // A `state`, and a pattern's names: not the browser's to give first.
    let c = "component A() {\n    state s = { name: \"s\", self: () => s.name }\n    <p>{s.self()}</p>\n}\nroute GET / {\n    <A/>\n}\n";
    says(c, &[&format!("2 {}", before("s", 2))]);
    says("fn f() {\n    let [a, b] = [{ self: () => a }, 2]\n    return b\n}\nprint(f())\n", &["2 unknown name `a`"]);
}

// ---- Q-2174 ----

/// A component whose `fn go` has `body`, beside `save`, which waits on the server, and `plain`,
/// which does not.
fn goes(body: &str) -> Vec<String> {
    let src = format!("server fn store(x) {{\n    return x\n}}\ncomponent A(rows: list, name: str, row) {{\n    state n = 0\n    state doc = null\n    fn save(x) {{\n        return store(x)\n    }}\n    fn twice(x) {{\n        return save(x)\n    }}\n    fn plain(x) {{\n        return x\n    }}\n    fn via(x) {{\n        let f = [plain][0](x)\n        return 1.save()\n    }}\n    fn news(x) {{\n        return http.get(\"https://example.com/\")\n    }}\n    fn go(k: int) {{\n{}    }}\n    <button onclick={{() => {{ go(1) }}}}>{{n}}{{rows}}{{name}}{{row}}{{doc}}{{plain(1)}}{{twice}}{{via}}{{news}}</button>\n}}\nroute GET / = <html><body><A rows={{[1]}} name=\"a\" row={{{{ id: 1 }}}}/></body></html>\n", body);
    diags(&src).into_iter().filter(|m| m.contains("does not wait")).collect()
}

fn unwaited(line: u32, f: &str, of: &str, arg: &str) -> String {
    format!("{0} warning: this does not wait for `{1}`, which waits on the server, as {2} may have a `{1}` of its own: if you mean yours, write `{1}({3})`, which waits", line, f, of, arg)
}

// `x.save()` in a component's function is `save(x)`, but was not waited for: the state it set
// never came, and the check said ok. It is waited for now where the value surely has no method of
// its own (tests/feedback132_page.rs), and said where it may have one.
#[test]
fn q2174_a_call_on_a_value_that_is_not_waited_for_is_said() {
    assert_eq!(goes("        n = row.save()\n"), [unwaited(24, "save", "`row`", "row")]);
    assert_eq!(goes("        n = rows[0].save()\n"), [unwaited(24, "save", "the value", "…")]);
    // What a pattern binds, a function itself, and a chain of names past what is followed.
    assert_eq!(goes("        match row {\n            v => { n = v.save() }\n        }\n"), [unwaited(25, "save", "`v`", "v")]);
    assert_eq!(goes("        n = plain.save()\n"), [unwaited(24, "save", "`plain`", "plain")]);
    let chain: String = (1..40).map(|i| format!("        let v{} = v{}\n", i, i - 1)).collect();
    assert_eq!(goes(&format!("        let v0 = k\n{}        n = v39.save()\n", chain)), [unwaited(64, "save", "`v39`", "v39")]);
    assert_eq!(goes(&format!("        let v0 = k\n{}        n = v9.save()\n", chain)).len(), 0);
    // Through one that calls it on a value, and one that waits on `http`.
    assert_eq!(goes("        n = row.via()\n"), [unwaited(24, "via", "`row`", "row")]);
    assert_eq!(goes("        n = row.news()\n"), [unwaited(24, "news", "`row`", "row")]);
    // Through a function that calls it, in a block, and for a variable given such a value once.
    assert_eq!(goes("        if k > 1 {\n            n = row.twice()\n        }\n"), [unwaited(25, "twice", "`row`", "row")]);
    assert_eq!(goes("        let v = 1\n        v = row\n        n = v.save()\n"), [unwaited(26, "save", "`v`", "v")]);
    assert_eq!(goes("        for v in rows {\n            n = v.save()\n        }\n"), [unwaited(25, "save", "`v`", "v")]);
}

// Nothing where it is waited for, nor where nothing waits, nor where the value's own is the one
// called.
#[test]
fn q2174_calls_that_wait_or_need_not_say_nothing() {
    let none: [String; 0] = [];
    for body in [
        "n = 5.save()", "n = \"a\".save()", "n = `a${k}`.save()", "n = [1].save()", "n = (k + 1).save()", "n = k.save()", "n = name.save()", "n = rows.save()",
        "n = str(row).save()", "n = (-k).save()", "n = (k > 1).save()", "n = save(row)", "n = row.plain()", "n = { save: (x) => x }.save(1)",
    ] {
        assert_eq!(goes(&format!("        {}\n", body)), none, "{}", body);
    }
    assert_eq!(goes("        let a = k * 2\n        let b = a\n        b += 1\n        n = b.save()\n"), none);
    // In an event handler's own code it is waited for, whatever the value.
    let c = "server fn store(x) {\n    return x\n}\ncomponent A(row) {\n    state n = 0\n    fn save(x) {\n        return store(x)\n    }\n    <button onclick={() => { n = row.save() }}>{n}</button>\n}\nroute GET / = <html><body><A row={{ id: 1 }}/></body></html>\n";
    assert!(diags(c).iter().all(|m| !m.contains("does not wait")), "{:?}", diags(c));
}
