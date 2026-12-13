//! FEEDBACK120.md, Q-1938 (branch feedback120): `a and b` and `a or b` are told `&&` and `||`
//! wherever the expression is, not only at the end of a statement. Inside a call's arguments, a
//! list, a map, brackets, an index, a lambda, markup, and the condition of an `if`, a `while`, a
//! `for` or a match arm the message named the bracket or the `{` that was expected. A line that
//! begins with the word, and `or` between a pattern's alternatives, say what to write too. The
//! words stay words in text, in names that hold them, and as a map's keys.

use std::path::Path;

use quillo::check::{check_source, Severity};

/// The errors only, `line: message`.
fn errors(src: &str) -> Vec<String> {
    check_source(src, "t.qwe", Path::new("."))
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{}: {}", d.line, d.message))
        .collect()
}

/// Exactly these errors, in this order.
fn exactly(src: &str, want: &[&str]) {
    assert_eq!(errors(src), want, "\n--- source ---\n{}", src);
}

/// No error and no warning.
fn clean(src: &str) {
    let r = check_source(src, "t.qwe", Path::new("."));
    let d: Vec<String> = r.diagnostics.iter().map(|d| format!("{}: {}", d.line, d.message)).collect();
    assert!(d.is_empty(), "expected no diagnostics, got {:#?}\n--- source ---\n{}", d, src);
}

const AND: &str = "use `&&` instead of `and`";
const OR: &str = "use `||` instead of `or`";

/// Three lines every case stands on: two booleans and a list.
const SET: &str = "let a = true\nlet b = false\nlet xs = [1, 2]\n";

/// `code` after the three lines, with `and` as written and then with `or` in its place: the
/// one error is the word's hint, on line `line`.
fn both_words(code: &str, line: u32) {
    assert!(code.contains(" and "), "{}", code);
    exactly(&format!("{}{}\n", SET, code), &[&format!("{}: {}", line, AND)]);
    exactly(&format!("{}{}\n", SET, code.replace(" and ", " or ")), &[&format!("{}: {}", line, OR)]);
}

/// The report's table: the five places that named a bracket or a `{`.
#[test]
fn q1938_the_five_places_of_the_report_get_the_hint() {
    both_words("print(a and b)", 4);
    both_words("let c = [a and b]", 4);
    both_words("let c = { k: a and b }", 4);
    both_words("let c = (a and b)", 4);
    both_words("if a and b { print(1) }", 4);
}

/// Every other place an expression is written: the same hint, at the word's line.
#[test]
fn q1938_every_place_an_expression_is_written_gets_the_hint() {
    // A later argument, a call inside a call, a method's argument, a lambda's body.
    both_words("print(1, a and b)", 4);
    both_words("print(str(a and b))", 4);
    both_words("let c = xs.filter(x => x > 1 and x < 5)", 4);
    both_words("let c = xs | filter(x => x > 1 and x < 5)", 4);
    // A list's later item, a list in a list, a map's first and later values, an index.
    both_words("let c = [1, a and b]", 4);
    both_words("let c = [[a and b]]", 4);
    both_words("let c = { k: a and b, j: 1 }", 4);
    both_words("let c = { j: 1, k: a and b }", 4);
    both_words("let c = xs[a and b]", 4);
    // Brackets in brackets.
    both_words("let c = ((((a and b))))", 4);
    // Conditions: `else if`, `while`, a ternary's, a match arm's guard, and a `for`'s list.
    both_words("if a { print(1) } else if a and b { print(2) }", 4);
    both_words("while a and b { print(1) }", 4);
    both_words("let c = (a and b) ? 1 : 2", 4);
    both_words("let c = a ? b and a : 2", 4);
    both_words("let c = match 1 { n if a and b => n, _ => 2 }", 4);
    both_words("for x in xs and xs { print(x) }", 4);
    // After `??`, and after a text with letters outside ASCII.
    both_words("let c = (a ?? b and a)", 4);
    both_words("let c = [\"é ü 日本\" and a]", 4);
    // A function's body and a route's answer, in brackets.
    both_words("fn f(x) {\n    return (x and a)\n}", 5);
    both_words("route GET /x = str(a and b)", 4);
    // Markup: a child, an attribute's value, and a condition inside it.
    both_words("view V() = <p>{a and b}</p>", 4);
    both_words("view V() = <p hidden={a and b}>x</p>", 4);
    both_words("view V() = <ul>{for x in xs => <li>{x > 1 and a}</li>}</ul>", 4);
}

/// Where a statement ends the hint was given before this, and still is: the same words.
#[test]
fn q1938_the_end_of_a_statement_says_what_it_said() {
    both_words("let c = a and b", 4);
    both_words("let c = [a, b] and xs", 4);
    both_words("fn f(x) = x and a", 4);
    both_words("fn f(x) {\n    return x and a\n}", 5);
    both_words("route GET /x = a and b", 4);
    both_words("let c = a\nc = a and b", 5);
}

/// The line is the word's, in a call written over several lines: this said that the `(` of
/// the line before was never closed.
#[test]
fn q1938_the_line_is_the_words() {
    exactly(&format!("{}print(a\n    and b)\n", SET), &[&format!("5: {}", AND)]);
    exactly(&format!("{}let c = [\n    a,\n    b or a,\n]\n", SET), &[&format!("6: {}", OR)]);
    exactly(&format!("{}let c = {{\n    k: a,\n    j: a\n       and b,\n}}\n", SET), &[&format!("7: {}", AND)]);
}

/// A line that begins with the word, as one that begins with `&&` goes on from the line before:
/// it said `unexpected keyword`. And the word with nothing before it, or nothing after it.
#[test]
fn q1938_a_line_that_begins_with_the_word_and_the_word_alone() {
    exactly(&format!("{}let c = a\nand b\n", SET), &[&format!("5: {}", AND)]);
    exactly(&format!("{}let c = a\n    or b\n", SET), &[&format!("5: {}", OR)]);
    // What it is told to write is read: a line that begins with the operator goes on.
    clean(&format!("{}let c = a\n    && b\nlet d = a\n    || b\nprint(c, d)\n", SET));
    // Nothing before the word, nothing after it, the word twice, and the word as an argument.
    exactly(&format!("{}let c = and b\n", SET), &[&format!("4: {}", AND)]);
    exactly(&format!("{}let c = a and\n", SET), &[&format!("4: {}", AND)]);
    exactly(&format!("{}let c = (a and)\n", SET), &[&format!("4: {}", AND)]);
    exactly(&format!("{}let c = [a or or b]\n", SET), &[&format!("4: {}", OR)]);
    exactly(&format!("{}print(or)\n", SET), &[&format!("4: {}", OR)]);
    // A map's entry that is the word alone: no variable has that name.
    exactly(&format!("{}let c = {{ k: 1, or }}\n", SET), &[&format!("4: {}", OR)]);
    exactly(&format!("{}let c = {{ k: 1, and, j: 2 }}\n", SET), &[&format!("4: {}", AND)]);
    // The last thing in the file, with no line end after it.
    exactly(&format!("{}print(a and b", SET), &[&format!("4: {}", AND)]);
    exactly("1 and", &[&format!("1: {}", AND)]);
}

/// Between a pattern's alternatives the word is `|`, not the `||` of an expression; in a
/// guard, which is an expression, it is `||`.
#[test]
fn q1938_or_in_a_pattern_names_the_bar() {
    let bar = "a pattern's alternatives are joined by `|`: `1 | 2 => ...`";
    exactly(&format!("{}let c = match 1 {{ 1 or 2 => 1, _ => 2 }}\n", SET), &[&format!("4: {}", bar)]);
    exactly(&format!("{}let c = match \"x\" {{ \"a\" or \"b\" => 1, _ => 2 }}\n", SET), &[&format!("4: {}", bar)]);
    exactly(&format!("{}let c = match 1 {{\n    0 => 0,\n    1 or 2 => 1,\n    _ => 2,\n}}\n", SET), &[&format!("6: {}", bar)]);
    exactly(&format!("{}let c = match 1 {{ n if n > 0 or a => 1, _ => 2 }}\n", SET), &[&format!("4: {}", OR)]);
    // What it is told to write is read.
    clean(&format!("{}let c = match 1 {{ 1 | 2 => \"low\", _ => \"other\" }}\nprint(c, a, b, xs)\n", SET));
}

/// The other words of the same kind say what they said: `not`, and `then` after an `if`.
#[test]
fn q1938_not_and_then_say_what_they_said() {
    for code in ["print(not a)", "if not a { print(1) }", "let c = not a", "let c = [not a]"] {
        exactly(&format!("{}{}\n", SET, code), &["4: use `!x` instead of `not x`"]);
    }
    for code in ["let c = if a then 1 else 2", "print(if a then 1 else 2)", "let c = a then b"] {
        exactly(&format!("{}{}\n", SET, code), &["4: `if c then a else b` is now written `c ? a : b`"]);
    }
}

/// The words are words in text, in markup, in comments, in the names that hold them and as a
/// map's keys: a program full of them is read with no error and no warning.
#[test]
fn q1938_the_words_in_text_names_and_keys_are_read_as_before() {
    clean(
        r#"let a = true
let b = false
let xs = [1, 2]
let android = 1
let order = { or_else: 2, andy: 3, and: 4, or: 5 }
let orbit = android + order.or_else + order.andy + order.and + order.or
fn either(x, y) = x || y
fn both(x, y) = x
    && y
fn word(x) = x ? "and" : "or"
view Words() =
    <div>
        <p>{a} and {b}</p>
        <p><b>bold</b> and plain or not</p>
        <p>this or that, and then some</p>
        <p>{a ? <b>yes</b> : ""} and more</p>
        <ul>{for x in xs => <li>{x} or {x + 1}</li>} or none</ul>
        <p title="salt and pepper">and</p>
        <p>or</p>
        <p>{match 1 { 1 | 2 => "one or two", _ => "other" }}</p>
    </div>
// and this comment, or that one
/* or this one,
   and its second line */
route GET / = <Words/>
route GET /t = `${either(a, b)} ${both(a, b)} ${orbit} rock and roll, now or never ${word(a)} ${word(b)}`
"#,
    );
}

/// The same program run: the keys named `and` and `or` hold their values, and the operators
/// give what they gave.
#[test]
fn q1938_keys_named_by_the_words_hold_their_values() {
    let d = std::env::temp_dir().join(format!("quillo-f120-words-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("main.qwe"),
        "let order = { and: 4, or: 5, \"and or\": 6 }\nlet a = true\nlet b = false\nprint(order.and + order.or + order[\"and or\"], a && b, a || b, a\n    && !b)\n",
    )
    .unwrap();
    let bin = std::env::var_os("QUILLO_TEST_BIN").map(std::path::PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into());
    let out = std::process::Command::new(bin).args(["run", "main.qwe"]).current_dir(&d).env_remove("QUILLO_POLICY").env_remove("PORT").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "15 false true true\n", "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success());
    let _ = std::fs::remove_dir_all(&d);
}
