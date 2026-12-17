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

/// What the check says of a `fn` written below its call.
fn below(name: &str, line: u32) -> String {
    format!("`{}` is defined below (line {}): a `fn` inside a component or a function is written above what calls it", name, line)
}

/// A component whose body is `body`, shown by a route.
fn component(body: &str) -> String {
    format!("component A() {{\n    state n = 0\n{}    <button onclick={{first}}>{{n}}</button>\n}}\nroute GET / {{\n    <A/>\n}}\n", body)
}

// Q-2172: in a component a function called one written below it, and the check said "unknown
// name" for a name that was there, six lines down.
#[test]
fn q2172_a_component_fn_written_below_its_call_is_named_with_its_line() {
    let src = component("    fn first() {\n        second()\n    }\n    fn second() {\n        n += 1\n    }\n");
    says(&src, &[&format!("4 {}", below("second", 6))]);
}

// The same inside a function: a call made in the body itself, and one a closure makes. A closure
// reading a later `let` is fine (Q-524) because it runs after it; a local `fn` is not there for
// the browser's code or the server's until its line, so both are said.
#[test]
fn q2172_a_local_fn_below_its_call_in_a_function_is_named_too() {
    says("fn outer() {\n    helper()\n    fn helper() {\n        return 1\n    }\n}\nouter()\n", &[&format!("2 {}", below("helper", 3))]);
    says(
        "fn outer() {\n    let f = () => helper()\n    fn helper() {\n        return 1\n    }\n    return f()\n}\nprint(outer())\n",
        &[&format!("2 {}", below("helper", 3))],
    );
}

// Every call above it is said, each at its own line, and a call below it is not.
#[test]
fn q2172_each_call_above_is_said_and_none_below() {
    let src = component(
        "    fn first() {\n        second()\n        second()\n    }\n    fn other() {\n        second()\n    }\n    fn second() {\n        n += 1\n    }\n    fn last() {\n        second()\n        other()\n    }\n",
    );
    says(&src, &[&format!("4 {}", below("second", 10)), &format!("5 {}", below("second", 10)), &format!("8 {}", below("second", 10))]);
}

// Two functions that call each other: the one written first cannot reach the other, and that
// call alone is said.
#[test]
fn q2172_two_fns_that_call_each_other_say_the_first_ones_call() {
    let src = component("    fn first() {\n        second()\n    }\n    fn second() {\n        first()\n    }\n");
    says(&src, &[&format!("4 {}", below("second", 6))]);
}

// The forms that must keep working, with nothing said: the order that is asked for, a function
// that calls itself, a closure that reads a later `let` (Q-524), a later `let` that holds a
// function, and the top level, where the order of functions has never mattered.
#[test]
fn q2172_valid_orders_say_nothing() {
    clean(&component("    fn second() {\n        n += 1\n    }\n    fn first() {\n        second()\n    }\n"));
    clean(&component("    fn first() {\n        if n < 3 {\n            n += 1\n            first()\n        }\n    }\n"));
    clean("fn f() {\n    let g = () => soon\n    let soon = 1\n    print(g())\n}\nf()\n");
    clean("fn f() {\n    let g = () => soon()\n    let soon = () => 1\n    print(g())\n}\nf()\n");
    clean("fn one() {\n    return two()\n}\nfn two() {\n    return 1\n}\nprint(one())\n");
}

// A name that nothing defines is still an unknown name, and so is one a `fn` of another
// component, or of a block that has ended, defines: neither is "below".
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
}

// A name in letters that are not ASCII, and a long one, are said whole.
#[test]
fn q2172_names_of_any_letters_and_length_are_said_whole() {
    let src = component("    fn first() {\n        última()\n    }\n    fn última() {\n        n += 1\n    }\n");
    says(&src, &[&format!("4 {}", below("última", 6))]);
    let long = "z".repeat(300);
    let src = component(&format!("    fn first() {{\n        {long}()\n    }}\n    fn {long}() {{\n        n += 1\n    }}\n"));
    says(&src, &[&format!("4 {}", below(&long, 6))]);
}

// A `let` read before it is written in a function is said as it was (Q-524): the `fn` case took
// nothing from it.
#[test]
fn q2172_a_let_read_before_it_is_written_is_said_as_before() {
    says("fn f() {\n    print(tmp)\n    let tmp = 1\n}\nf()\n", &["2 `tmp` is used before it is defined (line 3)"]);
}

// A call two closures deep is said too, at its own line.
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
