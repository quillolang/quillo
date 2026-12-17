//! Whether a value surely has no method of its own, read off the code: what `x.f()` waits for in
//! the browser turns on it, and the compiler (src/client.rs) and `quillo check` ask the one
//! question here, so that the check says each call the page's code will not wait for, and no other
//! (FEEDBACK132.md, Q-2174, decided 2026-12-18; branch feedback132).

use crate::ast::{AssignOp, BinOp, Expr, FnDef, Pattern, Stmt, Ty, UnOp};
use crate::client::each_expr;

/// Builtins whose answer is a number, text, a bool or a list, or an error, whatever they are given.
const GIVES_PLAIN: &[&str] = &[
    "str", "int", "float", "len", "round", "floor", "ceil", "abs", "trim", "upper", "lower", "split", "join", "range", "map", "filter", "sort_by", "keys", "values",
];

/// Whether `e`, written in `root` (a component, or a function of the program's), is surely a
/// number, text, a bool, null or a list: never a map or an object of the page's, which may have a
/// method of the name. Not known is no. `builtin`: whether the name is the language's own here.
pub(crate) fn plain(e: &Expr, root: &FnDef, builtin: &dyn Fn(&str) -> bool) -> bool {
    // Each name is looked for in the whole function, so a chain of names is followed so far.
    of(e, root, builtin, &mut 24)
}

fn of(e: &Expr, root: &FnDef, builtin: &dyn Fn(&str) -> bool, left: &mut u32) -> bool {
    match e {
        Expr::Lit(_) | Expr::Template(_) | Expr::List(_) | Expr::Unary(UnOp::Neg | UnOp::Not, ..) => true,
        Expr::Binary(BinOp::Add, a, b, _) => of(a, root, builtin, left) || of(b, root, builtin, left),
        Expr::Binary(op, ..) => !matches!(op, BinOp::And | BinOp::Or),
        Expr::Call(c, ..) => matches!(&**c, Expr::Ident(n, _) if GIVES_PLAIN.contains(&n.as_str()) && builtin(n) && !given(root, n, &mut |_| false).0),
        Expr::Ident(n, _) => {
            if *left == 0 {
                return false;
            }
            *left -= 1;
            let (any, all) = given(root, n, &mut |g| match g {
                Given::Value(v) => of(v, root, builtin, left),
                Given::Typed(t) => t.names.iter().all(|n| matches!(n.as_str(), "int" | "float" | "dec" | "num" | "str" | "bool" | "list" | "null")) && !t.names.is_empty(),
                Given::Unknown => false,
            });
            any && all
        }
        _ => false,
    }
}

enum Given<'a> {
    Value(&'a Expr),
    Typed(&'a Ty),
    Unknown,
}

/// Every place in `d` that gives `name` a value, in whichever of its blocks and functions: whether
/// there is one, and whether `ok` holds of all.
fn given(d: &FnDef, name: &str, ok: &mut dyn FnMut(Given) -> bool) -> (bool, bool) {
    let (mut any, mut all) = (false, true);
    let mut met = |g: Given| {
        any = true;
        all = all && ok(g);
    };
    let params = |d: &FnDef, met: &mut dyn FnMut(Given)| {
        for p in d.params.iter().filter(|p| p.name == name) {
            met(p.ty.as_ref().map_or(Given::Unknown, Given::Typed));
        }
    };
    let pattern = |p: &Pattern, met: &mut dyn FnMut(Given)| {
        let mut names = Vec::new();
        crate::check::pattern_names(p, &mut names);
        if names.iter().any(|n| n == name) {
            met(Given::Unknown);
        }
    };
    params(d, &mut met);
    each_expr(&d.body, &mut |e| match e {
        Expr::Block(stmts) => {
            for s in stmts {
                match s {
                    Stmt::Let(Pattern::Bind(n), v, _) if *n == name => met(Given::Value(v)),
                    Stmt::Let(p, ..) => pattern(p, &mut met),
                    Stmt::State(n, v, _) if n == name => met(Given::Value(v)),
                    Stmt::Assign(n, AssignOp::Set, v, _) if *n == name => met(Given::Value(v)),
                    // `n += x`, `n -= x`: a number, text or a list as it was.
                    Stmt::Fn(f) => {
                        if f.name == name {
                            met(Given::Unknown);
                        }
                        params(f, &mut met);
                    }
                    _ => {}
                }
            }
        }
        Expr::Lambda(f) => params(f, &mut met),
        Expr::For(p, ..) => pattern(p, &mut met),
        Expr::Match(_, arms, _) => arms.iter().for_each(|a| pattern(&a.pat, &mut met)),
        _ => {}
    });
    (any, all)
}
