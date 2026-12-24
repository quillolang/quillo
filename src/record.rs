//! Records: types with a name and fields.
//!
//! ```text
//! type Address = { city: str, zip: str? }
//! type User = {
//!     name: str,
//!     email: str,
//!     role: "admin" | "member" = "member",   // one of these; a default
//!     address: Address?,
//!     tags: list<str> = [],
//! }
//! type Id = int | str                        // another name for a type
//!
//! User({ name: "Ada", email: "ada@example.com" })   // a User, or an error value
//! fn greet(u: User) = `Hi ${u.name}`                // checked when called
//! route POST /users { json: User } = save(json)     // the body, as a User
//! match v { User as u => ..., _ => ... }
//! ```
//!
//! A record is a map: JSON, the browser and every map function see it as
//! one. What its name adds is checking. `User(v)` makes one from a map: each
//! field is checked (records in it are made the same way), missing ones get
//! their defaults, and fields the record does not have are left out, so
//! what a client sends cannot add any. It gives an error value saying what
//! is wrong, as `int("x")` does. A record in an annotation or a pattern is
//! checked field by field (in a pattern, made as `User(v)` makes it), and
//! `quillo check` holds code to the fields before it runs.

use crate::ast::{is_type_name, Ty, TypeDef};
use crate::interp::{type_name_matches, Ctrl, Interp};
use crate::value::*;
use std::collections::HashMap;
use std::sync::Arc;

pub type Types = HashMap<String, Arc<TypeDef>>;

/// Where in a value it goes wrong, and how; `what` empty when it is just
/// not the type (said where that is known).
#[derive(Debug, Default, Clone)]
pub struct Why {
    path: String,
    what: String,
    /// It stopped at a field whose type is a set of texts (`phase: "idle"`): in a union, this is
    /// not the member the value says it is (FEEDBACK74.md, Q-1045; branch open-checks).
    tag: bool,
}

impl Why {
    fn inside(mut self, seg: &str) -> Why {
        self.tag = false;
        // A path past this long says its innermost end: a value nested 500 deep was told its
        // whole way in, a few KB each time it was refused (FEEDBACK75.md, Q-1080's review; branch
        // feedback75).
        if self.path.starts_with('…') {
            return self;
        }
        if self.path.len() > 200 {
            self.path.insert(0, '…');
            return self;
        }
        self.path = if self.path.is_empty() {
            seg.to_string()
        } else if self.path.starts_with('[') {
            format!("{}{}", seg, self.path)
        } else {
            format!("{}.{}", seg, self.path)
        };
        self
    }

    /// Says what was wanted here, if nothing deeper did.
    fn here(mut self, ty: &Ty, v: &Value) -> Why {
        if self.what.is_empty() {
            // null once, not "null null" (FEEDBACK108.md, Q-1605, found in review; branch
            // feedback107-109).
            self.what = match v {
                Value::Nil => format!("must be {}, got null", ty.text()),
                _ => format!("must be {}, got {} {}", ty.text(), v.type_name(), short(v)),
            };
        }
        self
    }

    /// Marks whether it was the field's own set of texts that refused the value.
    fn tagged(mut self, ty: &Ty) -> Why {
        self.tag = !ty.names.is_empty() && ty.names.iter().all(|n| n.starts_with('"'));
        self
    }

    /// Whether `w`, of a member tried after, says more than this: the first that says anything,
    /// but for one that stopped at its tag, which gives way to one whose tag the value has: a
    /// `{ phase: "done" }` was told "`phase` must be \"idle\"", not that its `rows` is missing
    /// (FEEDBACK74.md, Q-1045; branch open-checks).
    #[inline(always)]
    fn gives_way(&self, w: &Why) -> bool {
        !w.what.is_empty() && (self.what.is_empty() || (self.tag && !w.tag))
    }

    fn missing(field: &str) -> Why {
        Why { path: field.to_string(), what: "is missing".into(), tag: false }
    }

    /// What a `list<T>` or map shape holds that is wrong, as a function's argument (`name`) or its
    /// result says it: "`x[1].n` is str \"x\", not int" ("`[0]` is str \"1\"" for a result,
    /// whose type is said just before). Checked so only under `--watch` and `quillo test`
    /// (FEEDBACK108.md, Q-1605, the user's decision; branch feedback107-109).
    #[cold]
    #[inline(never)]
    pub fn shape_text(&self, name: Option<&str>) -> String {
        let path = match name {
            Some(n) if !self.path.starts_with('…') => {
                if self.path.starts_with('[') || self.path.is_empty() {
                    format!("{}{}", n, self.path)
                } else {
                    format!("{}.{}", n, self.path)
                }
            }
            _ if self.path.is_empty() => "this".to_string(),
            _ => self.path.clone(),
        };
        match (shape_parts(&self.what), name.is_some()) {
            (Some((want, got)), true) => format!("`{}` is {}, not {}", path, got, want),
            (Some((_, got)), false) => format!("`{}` is {}", path, got),
            (None, _) => format!("`{}` {}", path, self.what),
        }
    }

    /// Where a request's value is not of the type `t` and what it is there, under `name`, for a
    /// 400: "`json.items[1].qty` is text, not int". Nothing sent is said, nor a text the type
    /// holds (its `"a" | "b"`): "not what `Item` takes" then (FEEDBACK108.md, Q-1677; branch
    /// feedback107-109).
    #[cold]
    #[inline(never)]
    pub fn place_said(&self, name: &str, t: &str) -> String {
        let path = if self.path.starts_with('…') {
            self.path.clone()
        } else if self.path.starts_with('[') || self.path.is_empty() {
            format!("{}{}", name, self.path)
        } else {
            format!("{}.{}", name, self.path)
        };
        if self.what == "is missing" {
            return format!("`{}` is missing", path);
        }
        let Some((want, got)) = shape_parts(&self.what) else { return format!("`{}` is not what `{}` takes", path, t) };
        let kind = match got.split(' ').next().unwrap_or(got) {
            "null" => "null".to_string(),
            "str" | "css" => "text".to_string(),
            k if k.starts_with(['a', 'e', 'i', 'o', 'u']) => format!("an {}", k),
            k => format!("a {}", k),
        };
        if want.contains('"') {
            return format!("`{}` is {}, not what `{}` takes", path, kind, t);
        }
        // A type's one name with its article, "not an int", as a route's pattern says it; a type
        // of more words as written (Q-1677's review).
        if want.chars().all(|c| c.is_alphanumeric() || c == '_') {
            let article = if want.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O']) { "an" } else { "a" };
            return format!("`{}` is {}, not {} {}", path, kind, article, want);
        }
        format!("`{}` is {}, not {}", path, kind, want)
    }

    /// "`address.city` must be str, got int 5"; None for a plain mismatch.
    pub fn text(&self) -> Option<String> {
        match (self.path.is_empty(), self.what.is_empty()) {
            (_, true) => None,
            (true, false) => Some(self.what.clone()),
            (false, false) => Some(format!("`{}` {}", self.path, self.what)),
        }
    }
}

/// `here`'s "must be T, got G" as (T, G): the first ", got " outside T's quoted texts, which a
/// type's text has nowhere else (`"a, got b" | int`). Taken apart where it is said, not kept apart
/// in `Why`: a field more made a typed call's check of a record slower (FEEDBACK108.md, Q-1605;
/// branch feedback107-109).
fn shape_parts(what: &str) -> Option<(&str, &str)> {
    let rest = what.strip_prefix("must be ")?;
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in rest.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted && rest[i..].starts_with(", got ") => return Some((&rest[..i], &rest[i + 6..])),
            _ => {}
        }
    }
    None
}

fn short(v: &Value) -> String {
    crate::interp::short(v)
}

/// The program's own values (`fits`: its functions' arguments and answers; a record's
/// constructor) are checked this deep and taken as they are below, by 0.8.8's walk unchanged,
/// which costs what it did: held to `DEPTH`, a chain the program built 513 long was refused, and
/// a function over one, checked at each call, took time in its square (FEEDBACK75.md, Q-1080's
/// review; branch feedback75). A type that names itself (`type Ab = Ab | int`) is found when the
/// program is checked (`self_naming`), not by this walk.
/// That walk, for a record's constructor and a pattern, goes on to the end (`FULL`): the records it
/// makes are marked (`Map::made_as`), and a map marked as the type asked for is taken as it is, at
/// once, so that a chain built record by record is checked one level at a time; deeper than
/// `value::DEEPEST` of unmarked levels, the value is refused (FEEDBACK75.md, Q-1122, the user's
/// decision; branch feedback86-89). A function's argument and answer keep the 64 levels: a value
/// read as JSON is not marked, and a function over one would check it whole at each call.
const PROGRAM_DEPTH: usize = 64;

/// What a constructor says of a value nested deeper than `value::DEEPEST` (`FULL`).
fn too_deep_made() -> Why {
    Why { path: String::new(), what: format!("is nested more than {} deep", crate::value::DEEPEST), tag: false }
}

/// Deeper than this, a value from a request (`make`: a server fn's arguments, a route's patterns)
/// is refused as nested too deep. Past 64 levels it was taken as it came, unchecked: the 33rd
/// node of a recursive record (a field, then a list item, each a level) could have any type, a
/// value outside a set and fields such as `is_admin`. JSON from a request nests 128 levels at
/// most (`value::JSON_NESTING`), so every value read from one is checked to its end, with a type
/// named on the way at each level (FEEDBACK75.md, Q-1080; branch feedback75).
const DEPTH: usize = 4 * crate::value::JSON_NESTING;

/// Up to this deep a request's walk is `Shallow`: a record, a list, a map shape or a type naming
/// another tests `depth` once. Deeper, it goes on as `Deep`, which holds every value to `DEPTH`
/// and grows the stack where it runs low.
const SHALLOW: usize = 32;

/// From this level down, a request's walk keeps a union's answers for a list or a map (`KEPT`):
/// the levels above, a few unions at most, are tried every way.
const MEMO_FROM: usize = 8;

/// The types that name themselves: one whose way, through types naming types and nothing that
/// reads deeper into the value (no record, list or map shape between), comes back to it
/// (`type Ab = Ab | int`, `type Aa = Bb | int` with `type Bb = Aa | str`). Found over the
/// definitions alone, once, for `quillo check` to refuse: the program's walk carries no chain to
/// find one as it runs, and took any value as one; a request's walk refuses what such a type adds
/// nothing to (FEEDBACK75.md, Q-1080's review; branch feedback75).
pub fn self_naming(types: &Types) -> Vec<String> {
    let mut found: Vec<String> = types.keys().filter(|n| names_reach(types, n, n)).cloned().collect();
    found.sort();
    found
}

/// Whether a type that names itself does so through an optional one (`type Opt = Opt?`, or a
/// `?` on another type of its loop): only a record or a list in the way makes sense of that,
/// which `quillo check` says (FEEDBACK75.md, Q-1080, found in review; branch feedback75).
pub fn self_naming_optional(types: &Types, name: &str) -> bool {
    types.iter().any(|(n, t)| t.ty.optional && (n == name || names_reach(types, name, n)) && names_reach(types, n, name))
}

/// Whether `to` is reached from the type `from` through types naming types alone: no record, list
/// or map shape between.
fn names_reach(types: &Types, from: &str, to: &str) -> bool {
    let Some(td) = types.get(from).filter(|t| !t.is_record()) else { return false };
    let mut seen: Vec<&str> = Vec::new();
    let mut todo: Vec<&str> = td.ty.names.iter().map(|n| n.as_str()).collect();
    while let Some(n) = todo.pop() {
        if n == to {
            return true;
        }
        if seen.contains(&n) {
            continue;
        }
        seen.push(n);
        if let Some(t) = types.get(n).filter(|t| !t.is_record()) {
            todo.extend(t.ty.names.iter().map(|m| m.as_str()));
        }
    }
    false
}

/// `self_naming` of a loaded program's types.
pub fn self_naming_in(it: &Interp) -> Vec<String> {
    self_naming(&it.types)
}

/// What a request's walk is: up to `SHALLOW` (`Shallow`) or past it (`Deep`).
trait Mode: Copy {
    const DEEP: bool;
}

#[derive(Clone, Copy)]
struct Shallow;

#[derive(Clone, Copy)]
struct Deep;

impl Mode for Shallow {
    const DEEP: bool = false;
}

impl Mode for Deep {
    const DEEP: bool = true;
}

/// Whether a request's walk goes on as `Deep` here (see `SHALLOW`).
#[inline(always)]
fn deepens<M: Mode>(depth: usize) -> bool {
    !M::DEEP && depth >= SHALLOW
}

thread_local! {
    /// In a request's walk (`make`), what each union of types (`Num | Add | Mul`) gave for a list
    /// or a map from `MEMO_FROM` down: by the union's and the value's addresses (the value kept,
    /// so that its address is no other's), its level and the walk's kind (`fits`, `make`, `make`
    /// lenient). Each pair is tried once. A union of records that hold the union was tried every
    /// way at every level, 2^k for a value k deep: 7-9 s for a 2 KB body that fails at k=24, past
    /// `--max-compute`, and as long for one that fits, each way that failed at a level having
    /// walked all below it (FEEDBACK75.md, Q-1080's review; branch feedback75). Only the
    /// program's types are keys: they live for the walk, where a type made for a step and dropped
    /// gave its address to the next, which took the first one's answer. Emptied as the walk ends.
    static KEPT: std::cell::RefCell<HashMap<(usize, usize, usize, u8), (Value, Result<Value, Why>)>> = std::cell::RefCell::new(HashMap::new());
    /// Whether `KEPT` holds anything: the walks that keep nothing, most of them, look at this
    /// alone as they end.
    static ANY_KEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The address a list's or a map's items are at; none for another value.
fn held_at(v: &Value) -> Option<usize> {
    match v {
        Value::List(l) => Some(Arc::as_ptr(l) as *const u8 as usize),
        Value::Map(m) => Some(Arc::as_ptr(m) as *const u8 as usize),
        _ => None,
    }
}

/// What union `ty` gave for the value at `at` in this walk, if it was tried.
fn kept(ty: &Ty, at: usize, depth: usize, kind: u8) -> Option<Result<Value, Why>> {
    KEPT.with(|k| k.borrow().get(&(ty as *const Ty as usize, at, depth, kind)).map(|(_, r)| r.clone()))
}

fn keep(ty: &Ty, v: &Value, at: usize, depth: usize, kind: u8, r: &Result<Value, Why>) {
    KEPT.with(|k| k.borrow_mut().insert((ty as *const Ty as usize, at, depth, kind), (v.clone(), r.clone())));
    ANY_KEPT.with(|a| a.set(true));
}

/// Empties `KEPT` as a request's walk ends, however it ends: a panic in it (a bug of Quillo's,
/// which the server answers 500 and lives on) left it for the thread's next request.
struct Forget;

impl Drop for Forget {
    #[inline(always)]
    fn drop(&mut self) {
        if ANY_KEPT.with(|a| a.get()) {
            forget_all();
        }
    }
}

#[cold]
#[inline(never)]
fn forget_all() {
    KEPT.with(|k| {
        if let Ok(mut k) = k.try_borrow_mut() {
            *k = HashMap::new();
            ANY_KEPT.with(|a| a.set(false));
        }
    });
}

/// What a value nested past `DEPTH` is told.
#[cold]
fn too_deep() -> Why {
    Why { path: String::new(), what: format!("is nested more than {} deep", DEPTH), tag: false }
}

/// Whether a deep walk's stack runs low here: it goes on on a new piece.
#[inline(always)]
fn low() -> bool {
    crate::stack::remaining().is_some_and(|r| r < 256 << 10)
}

/// The types named in a row to reach a type (`type Id = int | str`), since the value was last
/// read a level deeper: such a step reads nothing of the value, and a type named again on the way
/// is one that names itself (`type Ab = Ab | int`), which that step refuses: held to `DEPTH`
/// alone, past which it is refused, `type Ab = Ab | Ab | int` would try 2^DEPTH ways
/// (FEEDBACK75.md, Q-1080; branch feedback75). The chain is a type of its own at each length, so
/// that a field or an item, where it starts again (`Unnamed`), carries nothing: a chain passed
/// with every value cost a call with a record argument 2% more (the in-process bench). Each such
/// step is still a level of `DEPTH`: a chain of the program's types, all different, is held to it
/// as the value's levels are, and so is the walk's stack.
trait Chain: Copy {
    /// The chain one longer.
    type Next<'b>: Chain
    where
        Self: 'b;
    /// `t` named after these, kept in `slot` where it must be, unless it is among them already
    /// (a type is its definition: one pointer, compared as one).
    fn then<'b>(self, t: &'b TypeDef, slot: &'b mut Option<Named<'b>>) -> Option<Self::Next<'b>>
    where
        Self: 'b;
}

/// No type named yet.
#[derive(Clone, Copy)]
struct Unnamed;

/// One type named.
#[derive(Clone, Copy)]
struct First<'a>(&'a TypeDef);

/// Two or more.
#[derive(Clone, Copy)]
struct Named<'a> {
    t: &'a TypeDef,
    up: Up<'a>,
}

#[derive(Clone, Copy)]
enum Up<'a> {
    First(&'a TypeDef),
    More(&'a Named<'a>),
}

impl Chain for Unnamed {
    type Next<'b>
        = First<'b>
    where
        Self: 'b;
    #[inline(always)]
    fn then<'b>(self, t: &'b TypeDef, _: &'b mut Option<Named<'b>>) -> Option<First<'b>>
    where
        Self: 'b,
    {
        Some(First(t))
    }
}

impl<'a> Chain for First<'a> {
    type Next<'b>
        = &'b Named<'b>
    where
        Self: 'b;
    fn then<'b>(self, t: &'b TypeDef, slot: &'b mut Option<Named<'b>>) -> Option<&'b Named<'b>>
    where
        Self: 'b,
    {
        (!std::ptr::eq(t, self.0)).then(|| &*slot.insert(Named { t, up: Up::First(self.0) }))
    }
}

impl<'a> Chain for &'a Named<'a> {
    type Next<'b>
        = &'b Named<'b>
    where
        Self: 'b;
    fn then<'b>(self, t: &'b TypeDef, slot: &'b mut Option<Named<'b>>) -> Option<&'b Named<'b>>
    where
        Self: 'b,
    {
        let mut x: &Named = self;
        loop {
            if std::ptr::eq(x.t, t) {
                return None;
            }
            match x.up {
                Up::First(f) if std::ptr::eq(f, t) => return None,
                Up::First(_) => break,
                Up::More(up) => x = up,
            }
        }
        Some(&*slot.insert(Named { t, up: Up::More(self) }))
    }
}


/// Whether `v` is of type `ty`. At the top of an annotation (`deep` false),
/// lists and map shapes are checked as before (`list<int>` is any list);
/// records are checked field by field, and everything inside them too.
pub fn fits(types: &Types, ty: &Ty, v: &Value, deep: bool) -> Result<(), Why> {
    fits_at::<false>(types, ty, v, deep, 0)
}

/// `FULL`: to the end, as a constructor checks (see `PROGRAM_DEPTH`).
fn fits_at<const FULL: bool>(types: &Types, ty: &Ty, v: &Value, deep: bool, depth: usize) -> Result<(), Why> {
    if (ty.optional && matches!(v, Value::Nil)) || (!FULL && depth > PROGRAM_DEPTH) {
        return Ok(());
    }
    if FULL && depth >= PROGRAM_DEPTH {
        return fits_full(types, ty, v, deep, depth);
    }
    let mut best: Option<Why> = None;
    for n in &ty.names {
        match fits_name::<FULL>(types, n, ty, v, deep, depth) {
            Ok(()) => return Ok(()),
            Err(w) if best.as_ref().is_none_or(|b| b.gives_way(&w)) => best = Some(w),
            Err(_) => {}
        }
    }
    Err(best.unwrap_or_default())
}

// In line in `fits_at`, as 0.8.8's was: `make_name` calls it too, and left out of line it cost a
// typed argument's check 5% more (the in-process bench; FEEDBACK75.md, Q-1080's review; branch
// feedback75).
#[inline(always)]
fn fits_name<const FULL: bool>(types: &Types, n: &str, ty: &Ty, v: &Value, deep: bool, depth: usize) -> Result<(), Why> {
    if n.starts_with('"') {
        return match v {
            Value::Str(s) | Value::Css(s) if is_choice(n, s) => Ok(()),
            _ => Err(Why::default()),
        };
    }
    if let Some(td) = types.get(n) {
        if !td.is_record() {
            return fits_at::<FULL>(types, &td.ty, v, deep, depth + 1);
        }
        let Value::Map(m) = v else { return Err(Why::default()) };
        // Made as this record, and unchanged since: it is one (FEEDBACK75.md, Q-1122; branch
        // feedback86-89).
        if m.made_as() == td.id {
            return Ok(());
        }
        for (k, fty) in td.ty.fields.as_deref().unwrap_or_default() {
            match field(m, k).filter(|x| !matches!(x, Value::Nil)) {
                None if fty.optional => {}
                None => return Err(Why::missing(k)),
                Some(x) => fits_at::<FULL>(types, fty, x, true, depth + 1).map_err(|w| w.here(fty, x).inside(k).tagged(fty))?,
            }
        }
        return Ok(());
    }
    if is_type_name(n) || !type_name_matches(n, v) {
        return Err(Why::default());
    }
    if deep {
        match (n, v) {
            ("list", Value::List(items)) => {
                if let Some(e) = &ty.elem {
                    for (i, x) in items.iter().enumerate() {
                        fits_at::<FULL>(types, e, x, true, depth + 1).map_err(|w| w.here(e, x).inside(&format!("[{}]", i)))?;
                    }
                }
            }
            ("map", Value::Map(m)) => {
                for (k, fty) in ty.fields.as_deref().unwrap_or_default() {
                    match field(m, k).filter(|x| !matches!(x, Value::Nil)) {
                        None if fty.optional => {}
                        None => return Err(Why::missing(k)),
                        Some(x) => fits_at::<FULL>(types, fty, x, true, depth + 1).map_err(|w| w.here(fty, x).inside(k).tagged(fty))?,
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `fits_at::<true>` past `PROGRAM_DEPTH`, out of the way of the shallow values: held to
/// `value::DEEPEST`, on a new piece of stack where it runs low.
#[cold]
#[inline(never)]
fn fits_full(types: &Types, ty: &Ty, v: &Value, deep: bool, depth: usize) -> Result<(), Why> {
    if depth > crate::value::DEEPEST {
        return Err(too_deep_made());
    }
    let mut best = Why::default();
    for n in &ty.names {
        match crate::value::deeper(depth, || fits_name::<true>(types, n, ty, v, deep, depth)) {
            Ok(()) => return Ok(()),
            Err(w) if best.gives_way(&w) => best = w,
            Err(_) => {}
        }
    }
    Err(best)
}

/// Whether a text is the one a set's choice names (`"idle"`, as JSON writes it: `n`). Read in
/// place, as each check of a set made a copy of every choice before it; a choice with a `\`, an
/// escape, is read as JSON (FEEDBACK74.md, Q-1045; branch open-checks).
#[inline]
pub fn is_choice(n: &str, s: &str) -> bool {
    match n.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(bare) if !bare.as_bytes().contains(&b'\\') => bare == s,
        _ => escaped_choice(n, s),
    }
}

#[cold]
fn escaped_choice(n: &str, s: &str) -> bool {
    serde_json::from_str::<String>(n).unwrap_or_default() == s
}

/// A record's or a map shape's field, looked up as 0.8.8's walk had `IndexMap::get` in line: with
/// the request's walk beside it, the compiler left `get` a call, 10 instructions a field more;
/// `get_index`, not `m[i]`, which brings a formatted panic in (FEEDBACK75.md, Q-1080's review;
/// branch feedback75).
#[inline(always)]
fn field<'a>(m: &'a Map, k: &str) -> Option<&'a Value> {
    m.get_index_of(k).and_then(|i| m.get_index(i)).map(|(_, x)| x)
}

/// Whether a type has a record in it (then a pattern makes the value).
fn has_record(types: &Types, ty: &Ty, depth: usize) -> bool {
    depth < 8
        && (ty.names.iter().any(|n| types.get(n).map_or(false, |td| td.is_record() || has_record(types, &td.ty, depth + 1)))
            || ty.elem.as_deref().map_or(false, |e| has_record(types, e, depth + 1)))
}

/// Whether a type has a `float` in it, which a whole number is made into.
fn has_float(types: &Types, ty: &Ty, depth: usize) -> bool {
    depth < 8
        && (ty.names.iter().any(|n| n == "float" || types.get(n).map_or(false, |td| !td.is_record() && has_float(types, &td.ty, depth + 1)))
            || ty.elem.as_deref().map_or(false, |e| has_float(types, e, depth + 1)))
}

/// A whole number given where `ty` asks for a `float` and takes no int: the float it is, as
/// the program wrote `float(n)` (FEEDBACK128.md, Q-2091; branch feedback123-130; the user's
/// decision of 2026-12-15: an int is widened where a float is asked for, on both sides). An
/// argument, a prop, a parameter's default and a function's result are read by this once
/// `fits` has refused them, so a value that fits costs nothing more. `float?`, `float | str`
/// and a name for one (`type Ratio = float`) ask for a float; a list's or a map's own values
/// are not gone through, as `fits` does not go through them at a call. Before, only data made
/// into a type was widened (`make_name`; FEEDBACK18.md, Q-103), and a call within the program
/// refused the int: `fn half(x: float)` took `js("devicePixelRatio")` on a phone that says
/// 2.625 and stopped on one that says 3. A number past 2^53 is rounded to the nearest float,
/// as `float(n)` rounds it.
#[cold]
#[inline(never)]
pub fn widened(types: &Types, ty: &Ty, v: &Value) -> Option<Value> {
    let Value::Int(i) = v else { return None };
    asks_float(types, ty, 0).then(|| Value::Float(*i as f64))
}

/// Whether one of a type's names is `float`, itself or by a name of the program's for it.
fn asks_float(types: &Types, ty: &Ty, depth: usize) -> bool {
    depth < 8 && ty.names.iter().any(|n| n == "float" || types.get(n).is_some_and(|td| !td.is_record() && asks_float(types, &td.ty, depth + 1)))
}

/// `v` made into a value of type `ty`: records made from maps (defaults
/// put in, other fields left out), lists of them item by item, the rest
/// checked as it is. `lenient`: text converts to the scalar asked for, as
/// form fields and query values do in patterns.
pub fn make(it: &mut Interp, ty: &Ty, v: &Value, lenient: bool) -> Result<Result<Value, Why>, Ctrl> {
    let _forget = Forget;
    req_make_at::<_, Shallow>(it, ty, v, lenient, 0, Unnamed)
}

/// `make` for a value of the program's own (a record's constructor, a pattern): 0.8.8's walk, to
/// the end, marked records taken at once (see `PROGRAM_DEPTH`; FEEDBACK75.md, Q-1122; branch
/// feedback86-89).
pub(crate) fn make_program(it: &mut Interp, ty: &Ty, v: &Value, lenient: bool) -> Result<Result<Value, Why>, Ctrl> {
    make_at(it, ty, v, lenient, 0)
}

fn make_at(it: &mut Interp, ty: &Ty, v: &Value, lenient: bool, depth: usize) -> Result<Result<Value, Why>, Ctrl> {
    if ty.optional && matches!(v, Value::Nil) {
        return Ok(Ok(v.clone()));
    }
    // To the end, held to `value::DEEPEST` and on a new piece of stack where it runs low (see
    // `PROGRAM_DEPTH`; FEEDBACK75.md, Q-1122; branch feedback86-89).
    if depth >= PROGRAM_DEPTH {
        return make_deep(it, ty, v, lenient, depth);
    }
    make_names(it, ty, v, lenient, depth)
}

/// `make_at` past `PROGRAM_DEPTH`, out of the way of the shallow values.
#[cold]
#[inline(never)]
fn make_deep(it: &mut Interp, ty: &Ty, v: &Value, lenient: bool, depth: usize) -> Result<Result<Value, Why>, Ctrl> {
    if depth > crate::value::DEEPEST {
        return Ok(Err(too_deep_made()));
    }
    crate::value::deeper(depth, || make_names(it, ty, v, lenient, depth))
}

#[inline(always)]
fn make_names(it: &mut Interp, ty: &Ty, v: &Value, lenient: bool, depth: usize) -> Result<Result<Value, Why>, Ctrl> {
    let mut best = Why::default();
    for n in &ty.names {
        let r = make_name(it, n, ty, v, lenient, depth)?;
        match r {
            Ok(x) => return Ok(Ok(x)),
            Err(w) if best.gives_way(&w) => best = w,
            Err(_) => {}
        }
    }
    Ok(Err(best))
}

fn make_name(it: &mut Interp, n: &str, ty: &Ty, v: &Value, lenient: bool, depth: usize) -> Result<Result<Value, Why>, Ctrl> {
    if let Some(td) = it.types.get(n).cloned() {
        if !td.is_record() {
            return make_at(it, &td.ty, v, lenient, depth + 1);
        }
        let Value::Map(m) = v else { return Ok(Err(Why::default())) };
        // Made as this record, and unchanged since: taken as it is (FEEDBACK75.md, Q-1122; branch
        // feedback86-89).
        if m.made_as() == td.id {
            return Ok(Ok(v.clone()));
        }
        return make_record(it, &td, m, lenient, depth);
    }
    match (n, v) {
        ("list", Value::List(items)) if ty.elem.as_deref().map_or(false, |e| has_record(&it.types, e, 0) || has_float(&it.types, e, 0)) => {
            let e = ty.elem.as_deref().unwrap();
            let mut out = Vec::with_capacity(items.len());
            for (i, x) in items.iter().enumerate() {
                match make_at(it, e, x, lenient, depth + 1)? {
                    Ok(y) => out.push(y),
                    Err(w) => return Ok(Err(w.here(e, x).inside(&format!("[{}]", i)))),
                }
            }
            Ok(Ok(Value::list(out)))
        }
        // A float takes a whole number: JSON, and a browser's JavaScript, have
        // one kind of number, so 5.0 arrives as 5. Only data made into a type
        // is widened; a call within the program still wants a float
        // (FEEDBACK18.md, Q-103; branch feedback18-fixes).
        ("float", Value::Int(i)) if !ty.names.iter().any(|n| n == "int") => Ok(Ok(Value::Float(*i as f64))),
        // A decimal field takes an int, numeric text or a JSON number.
        ("dec", _) => Ok(crate::interp::as_dec(v).map(Value::Dec).ok_or_else(Why::default)),
        // Money, held to `money.of`'s rules, with what is wrong (FEEDBACK50.md, Q-621; branch
        // feedback50-fixes).
        ("money", _) => Ok(crate::money::from_data(v).map_err(|what| Why { path: String::new(), what, tag: false })),
        // Text converts to a scalar, not to one of a set of strings (`"oil_change" | "tire_rotation"`):
        // that is text the form or the query gives as it is, which `fits` reads below. The set
        // refused every value from a form or a query, and took it from JSON (FEEDBACK58.md,
        // Q-874; branch cache-and-migrate).
        (t, Value::Str(s) | Value::Css(s)) if lenient && !type_name_matches(t, v) && !t.starts_with('"') => match crate::interp::coerce(t, s) {
            Some(x) => Ok(Ok(x)),
            None => Ok(Err(Why::default())),
        },
        // The type's other names checked as they are, from the top as 0.8.8 checked them, by the
        // type itself: no copy of its list's or map shape's parts made for the step and dropped
        // (FEEDBACK75.md, Q-1080's review; branch feedback75), which also halves a record's making.
        // To the end (`FULL`), from where the walk is (FEEDBACK75.md, Q-1122; branch feedback86-89).
        _ => Ok(fits_name::<true>(&it.types, n, ty, v, true, depth).map(|_| v.clone())),
    }
}

fn make_record(it: &mut Interp, td: &TypeDef, m: &Map, lenient: bool, depth: usize) -> Result<Result<Value, Why>, Ctrl> {
    // Its records share their keys, where no field is left out (FEEDBACK140.md, Q-1706; branch
    // shared-keys).
    let mut out = RowMaker::new(td.row_keys(), m.len());
    for (k, fty) in td.ty.fields.as_deref().unwrap_or_default() {
        let given = m.get(k.as_str()).filter(|x| !matches!(x, Value::Nil)).cloned();
        let x = match given {
            Some(x) => x,
            None => match td.defaults.iter().find(|(d, _)| d == k) {
                // Made again for each record: a default list is each one's own.
                Some((_, e)) => {
                    let globals = it.globals.clone();
                    it.eval(e, &globals)?
                }
                None if fty.optional => {
                    out.skip();
                    continue;
                }
                None => return Ok(Err(Why::missing(k))),
            },
        };
        match make_at(it, fty, &x, lenient, depth + 1)? {
            Ok(y) => out.put(k, y),
            Err(w) => return Ok(Err(w.here(fty, &x).inside(k).tagged(fty))),
        }
    }
    // Marked as made by this record (FEEDBACK75.md, Q-1122; branch feedback86-89).
    Ok(Ok(Value::map(out.done().made(td.id))))
}

// ---- A request's walk: `make` (FEEDBACK75.md, Q-1080 and its reviews; branch feedback75) ----
//
// Values from a request, held to `DEPTH`, the chain of types naming types carried to refuse a
// type that names itself as it runs, unions' answers kept (`KEPT`). The program's own walk above
// is 0.8.8's, unchanged.

/// `depth`: the value's levels above `v`, and the types named on the way; `chain`: the types
/// named in a row to reach `ty`.
fn req_fits_at<C: Chain, M: Mode>(types: &Types, ty: &Ty, v: &Value, deep: bool, depth: usize, chain: C) -> Result<(), Why> {
    if ty.optional && matches!(v, Value::Nil) {
        return Ok(());
    }
    if M::DEEP {
        if depth > DEPTH {
            return Err(too_deep());
        }
        if low() {
            return crate::stack::maybe_grow(256 << 10, 4 << 20, || req_fits_at::<C, Deep>(types, ty, v, deep, depth, chain));
        }
    }
    if depth >= MEMO_FROM && ty.names.len() > 1 {
        if let Some(at) = held_at(v) {
            return req_fits_union::<C, M>(types, ty, v, deep, depth, chain, at);
        }
    }
    req_fits_names::<C, M>(types, ty, v, deep, depth, chain)
}

/// `req_fits_at` for a union and a list or a map, in a request's walk: each pair tried once (see
/// `KEPT`).
#[inline(never)]
fn req_fits_union<C: Chain, M: Mode>(types: &Types, ty: &Ty, v: &Value, deep: bool, depth: usize, chain: C, at: usize) -> Result<(), Why> {
    if let Some(r) = kept(ty, at, depth, 0) {
        return r.map(|_| ());
    }
    let r = req_fits_names::<C, M>(types, ty, v, deep, depth, chain);
    keep(ty, v, at, depth, 0, &r.as_ref().map(|_| Value::Nil).map_err(Why::clone));
    r
}

#[inline(always)]
fn req_fits_names<C: Chain, M: Mode>(types: &Types, ty: &Ty, v: &Value, deep: bool, depth: usize, chain: C) -> Result<(), Why> {
    let mut best = Why::default();
    for n in &ty.names {
        match req_fits_name::<C, M>(types, n, ty, v, deep, depth, chain) {
            Ok(()) => return Ok(()),
            Err(w) if best.gives_way(&w) => best = w,
            Err(_) => {}
        }
    }
    Err(best)
}

// In line where it is used, as when `req_fits_names` alone called it: `req_make_name` calls it too, and a
// call left out of line cost a typed argument's check 5-7% more (the in-process bench).
#[inline(always)]
fn req_fits_name<C: Chain, M: Mode>(types: &Types, n: &str, ty: &Ty, v: &Value, deep: bool, depth: usize, chain: C) -> Result<(), Why> {
    if n.starts_with('"') {
        return match v {
            Value::Str(s) | Value::Css(s) if is_choice(n, s) => Ok(()),
            _ => Err(Why::default()),
        };
    }
    if let Some(td) = types.get(n) {
        if deepens::<M>(depth) {
            return req_fits_deep(types, n, ty, v, deep, depth, chain);
        }
        if !td.is_record() {
            let mut slot = None;
            let Some(next) = chain.then(td, &mut slot) else { return Err(Why::default()) };
            return req_fits_at::<_, M>(types, &td.ty, v, deep, depth + 1, next);
        }
        let Value::Map(m) = v else { return Err(Why::default()) };
        for (k, fty) in td.ty.fields.as_deref().unwrap_or_default() {
            match m.get(k.as_str()).filter(|x| !matches!(x, Value::Nil)) {
                None if fty.optional => {}
                None => return Err(Why::missing(k)),
                Some(x) => req_fits_at::<_, M>(types, fty, x, true, depth + 1, Unnamed).map_err(|w| w.here(fty, x).inside(k).tagged(fty))?,
            }
        }
        return Ok(());
    }
    if is_type_name(n) || !type_name_matches(n, v) {
        return Err(Why::default());
    }
    if deep {
        match (n, v) {
            ("list", Value::List(items)) => {
                if deepens::<M>(depth) {
                    return req_fits_deep(types, n, ty, v, deep, depth, chain);
                }
                if let Some(e) = &ty.elem {
                    for (i, x) in items.iter().enumerate() {
                        req_fits_at::<_, M>(types, e, x, true, depth + 1, Unnamed).map_err(|w| w.here(e, x).inside(&format!("[{}]", i)))?;
                    }
                }
            }
            ("map", Value::Map(m)) => {
                if deepens::<M>(depth) {
                    return req_fits_deep(types, n, ty, v, deep, depth, chain);
                }
                for (k, fty) in ty.fields.as_deref().unwrap_or_default() {
                    match m.get(k.as_str()).filter(|x| !matches!(x, Value::Nil)) {
                        None if fty.optional => {}
                        None => return Err(Why::missing(k)),
                        Some(x) => req_fits_at::<_, M>(types, fty, x, true, depth + 1, Unnamed).map_err(|w| w.here(fty, x).inside(k).tagged(fty))?,
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `req_fits_name` past `SHALLOW`, out of the way of the shallow values.
#[cold]
#[inline(never)]
fn req_fits_deep<C: Chain>(types: &Types, n: &str, ty: &Ty, v: &Value, deep: bool, depth: usize, chain: C) -> Result<(), Why> {
    req_fits_name::<C, Deep>(types, n, ty, v, deep, depth, chain)
}

/// `depth` and `chain` as `req_fits_at` has them.
fn req_make_at<C: Chain, M: Mode>(it: &mut Interp, ty: &Ty, v: &Value, lenient: bool, depth: usize, chain: C) -> Result<Result<Value, Why>, Ctrl> {
    if ty.optional && matches!(v, Value::Nil) {
        return Ok(Ok(v.clone()));
    }
    if M::DEEP {
        if depth > DEPTH {
            return Ok(Err(too_deep()));
        }
        if low() {
            return crate::stack::maybe_grow(256 << 10, 4 << 20, || req_make_at::<C, Deep>(it, ty, v, lenient, depth, chain));
        }
    }
    if depth >= MEMO_FROM && ty.names.len() > 1 {
        if let Some(at) = held_at(v) {
            return req_make_union::<C, M>(it, ty, v, lenient, depth, chain, at);
        }
    }
    req_make_names::<C, M>(it, ty, v, lenient, depth, chain)
}

/// `req_make_at` for a union, as `req_fits_union`.
#[inline(never)]
fn req_make_union<C: Chain, M: Mode>(it: &mut Interp, ty: &Ty, v: &Value, lenient: bool, depth: usize, chain: C, at: usize) -> Result<Result<Value, Why>, Ctrl> {
    let kind = 1 + lenient as u8;
    if let Some(r) = kept(ty, at, depth, kind) {
        return Ok(r);
    }
    let r = req_make_names::<C, M>(it, ty, v, lenient, depth, chain)?;
    keep(ty, v, at, depth, kind, &r);
    Ok(r)
}

#[inline(always)]
fn req_make_names<C: Chain, M: Mode>(it: &mut Interp, ty: &Ty, v: &Value, lenient: bool, depth: usize, chain: C) -> Result<Result<Value, Why>, Ctrl> {
    // An int stays an int where the union names `int`, itself or through types naming types
    // (`type Cnt = int`), whichever name comes first: through `Num | int` (`type Num = float`) or
    // `float | Cnt` the float took it first and widened it, in a parameter, a list and a map
    // shape's field (FEEDBACK75.md follow-up found by 0.8.9's coverage, Q-1180's reviews; branch
    // feedback75).
    if matches!(v, Value::Int(_)) && names_int(&it.types, ty) {
        return Ok(Ok(v.clone()));
    }
    let mut best = Why::default();
    for n in &ty.names {
        let r = req_make_name::<C, M>(it, n, ty, v, lenient, depth, chain)?;
        match r {
            Ok(x) => return Ok(Ok(x)),
            Err(w) if best.gives_way(&w) => best = w,
            Err(_) => {}
        }
    }
    Ok(Err(best))
}

fn req_make_name<C: Chain, M: Mode>(it: &mut Interp, n: &str, ty: &Ty, v: &Value, lenient: bool, depth: usize, chain: C) -> Result<Result<Value, Why>, Ctrl> {
    if let Some(td) = it.types.get(n).cloned() {
        if deepens::<M>(depth) {
            return req_make_deep(it, n, ty, v, lenient, depth, chain);
        }
        if !td.is_record() {
            let mut slot = None;
            let Some(next) = chain.then(&td, &mut slot) else { return Ok(Err(Why::default())) };
            return req_make_at::<_, M>(it, &td.ty, v, lenient, depth + 1, next);
        }
        let Value::Map(m) = v else { return Ok(Err(Why::default())) };
        return req_make_record::<M>(it, &td, m, lenient, depth);
    }
    match (n, v) {
        // A record, a float, a decimal or money behind any number of types naming types, or in a
        // map shape, is made too (`req_to_make`; FEEDBACK75.md follow-ups found by 0.8.9's
        // coverage, Q-1171 and Q-1180; branch feedback75).
        ("list", Value::List(items)) if ty.elem.as_deref().map_or(false, |e| req_to_make(&it.types, e) != 0) => {
            if deepens::<M>(depth) {
                return req_make_deep(it, n, ty, v, lenient, depth, chain);
            }
            let e = ty.elem.as_deref().unwrap();
            let mut out = Vec::with_capacity(items.len());
            for (i, x) in items.iter().enumerate() {
                match req_make_at::<_, M>(it, e, x, lenient, depth + 1, Unnamed)? {
                    Ok(y) => out.push(y),
                    Err(w) => return Ok(Err(w.here(e, x).inside(&format!("[{}]", i)))),
                }
            }
            Ok(Ok(Value::list(out)))
        }
        // Every map shape, each field looked at once (`req_make_shape`).
        ("map", Value::Map(m)) if ty.fields.is_some() => {
            if deepens::<M>(depth) {
                return req_make_deep(it, n, ty, v, lenient, depth, chain);
            }
            req_make_shape::<M>(it, ty, v, m, lenient, depth)
        }
        // A float takes a whole number: JSON, and a browser's JavaScript, have
        // one kind of number, so 5.0 arrives as 5. Only data made into a type
        // is widened; a call within the program still wants a float
        // (FEEDBACK18.md, Q-103; branch feedback18-fixes).
        ("float", Value::Int(i)) if !ty.names.iter().any(|n| n == "int") => Ok(Ok(Value::Float(*i as f64))),
        // A decimal field takes an int, numeric text or a JSON number.
        ("dec", _) => Ok(crate::interp::as_dec(v).map(Value::Dec).ok_or_else(Why::default)),
        // Money, held to `money.of`'s rules, with what is wrong (FEEDBACK50.md, Q-621; branch
        // feedback50-fixes).
        ("money", _) => Ok(crate::money::from_data(v).map_err(|what| Why { path: String::new(), what, tag: false })),
        // Text converts to a scalar, not to one of a set of strings (`"oil_change" | "tire_rotation"`):
        // that is text the form or the query gives as it is, which `fits` reads below. The set
        // refused every value from a form or a query, and took it from JSON (FEEDBACK58.md,
        // Q-874; branch cache-and-migrate).
        (t, Value::Str(s) | Value::Css(s)) if lenient && !type_name_matches(t, v) && !t.starts_with('"') => match crate::interp::coerce(t, s) {
            Some(x) => Ok(Ok(x)),
            None => Ok(Err(Why::default())),
        },
        // The type's other names checked as they are, by the type itself: a copy of its list's or
        // map shape's parts, made for the step and dropped, gave its address to the next step's,
        // which took the answer kept for the first (`KEPT`; FEEDBACK75.md, Q-1080's review; branch
        // feedback75). The program's own values from the top, as 0.8.8 checked them.
        _ => Ok(req_fits_name::<C, M>(&it.types, n, ty, v, true, depth, chain).map(|_| v.clone())),
    }
}

/// Whether a request's value of type `ty` is made, not only checked, and why: `MADE_FLOAT` where
/// it may hold a float, `MADE_OTHER` a record, a decimal or money (what a parameter of the type
/// makes), through types naming types however many in a row, list items and map shapes' fields,
/// each type followed once; 0 for neither. `has_record` and `has_float`, the program's walk's,
/// stop at 8 types in a row and pass over map shapes: a record behind them was only checked, so
/// what was sent kept fields the record does not have (`is_admin`) and a field left out was
/// refused where its default goes in (FEEDBACK75.md follow-up found by 0.8.9's coverage, Q-1171;
/// branch feedback75); and a whole number was refused where a float goes, and `"1.50"` where a
/// decimal goes, and money was left a map, where `x: float`, `x: dec` and `x: money` make them
/// (Q-1180 and its review, the same).
fn req_to_make(types: &Types, ty: &Ty) -> u8 {
    // A scalar's field, most of them, is told at once.
    if ty.elem.is_none() && ty.fields.is_none() && !ty.names.iter().any(|n| capital(n) || made_scalar(n) != 0) {
        return 0;
    }
    let mut seen = Seen { few: [std::ptr::null(); 8], n: 0, more: Vec::new() };
    reaches_made(types, ty, &mut seen)
}

/// Whether a union names `int`, itself or through types naming types however many (`type Cnt =
/// int`, `type Id = int | str`), each followed once; a list or a map shape of ints is no int.
fn names_int(types: &Types, ty: &Ty) -> bool {
    if ty.names.iter().any(|n| n == "int") {
        return true;
    }
    if !ty.names.iter().any(|n| capital(n)) {
        return false;
    }
    let mut seen = Seen { few: [std::ptr::null(); 8], n: 0, more: Vec::new() };
    alias_int(types, ty, &mut seen)
}

fn alias_int(types: &Types, ty: &Ty, seen: &mut Seen) -> bool {
    ty.names.iter().any(|n| {
        n == "int" || (capital(n) && types.get(n).is_some_and(|td| !td.is_record() && seen.first(td) && alias_int(types, &td.ty, seen)))
    })
}

/// Whether a type may have a record in it, told by its names alone with no type looked up: a
/// capital letter, or a map shape. Asked of every door's answer, where `int`, `str` and
/// `list<int>` say no in a few steps (FEEDBACK114.md, Q-1810; branch feedback114-q1810).
#[inline]
pub(crate) fn may_narrow(ty: &Ty) -> bool {
    let mut t = ty;
    loop {
        if t.fields.is_some() || t.names.iter().any(|n| capital(n)) {
            return true;
        }
        match t.elem.as_deref() {
            Some(e) => t = e,
            None => return false,
        }
    }
}

/// `v` as a door sends it where its type is `ty`: every map that is a record by its type keeps
/// the fields the record names and loses the others, in a list, a map shape's field, a record's
/// field, behind types naming types and in a union alike. Nothing else of the value changes: no
/// default goes in, no number is made another kind, a null stays, and what `fits` took is taken.
/// `None` where nothing is dropped, most answers, with nothing built. A map made by the record's
/// constructor is as it is. In a union, the name the value fits says which record; where none
/// does (a list's item is not checked to its end), the first record named, so that no map goes
/// out whole because it is wrong. Past `value::DEEPEST` levels it is refused (FEEDBACK114.md,
/// Q-1810, the user's decision 5; branch feedback114-q1810).
pub(crate) fn narrowed(types: &Types, ty: &Ty, v: &Value) -> Result<Option<Value>, Why> {
    narrow_at(types, ty, v, 0)
}

fn narrow_at(types: &Types, ty: &Ty, v: &Value, depth: usize) -> Result<Option<Value>, Why> {
    if !matches!(v, Value::Map(_) | Value::List(_)) {
        return Ok(None);
    }
    if depth > crate::value::DEEPEST {
        return Err(too_deep_made());
    }
    let sure = ty.names.len() == 1;
    // The first of the program's types the value did not fit.
    let mut other: Option<&TypeDef> = None;
    for n in &ty.names {
        let Some(td) = types.get(n).filter(|_| capital(n)).map(|td| &**td) else {
            // `list`, `map` and `any` by the kind of value alone: a list whose items do not fit
            // is narrowed as the list it is.
            if !crate::interp::type_name_matches(n, v) {
                continue;
            }
            return match v {
                Value::List(items) if n == "list" => match ty.elem.as_deref().filter(|e| may_narrow(e)) {
                    Some(e) => crate::value::deeper(depth, || narrow_items(types, e, items, depth)),
                    None => Ok(None),
                },
                Value::Map(m) if n == "map" && ty.fields.is_some() => crate::value::deeper(depth, || narrow_shape(types, ty, m, depth)),
                _ => Ok(None),
            };
        };
        if !sure && fits_name::<false>(types, n, ty, v, true, depth).is_err() {
            if other.is_none() {
                other = Some(td).filter(|td| !td.is_record() || matches!(v, Value::Map(_)));
            }
            continue;
        }
        return crate::value::deeper(depth, || narrow_named(types, td, v, depth));
    }
    match other {
        Some(td) => crate::value::deeper(depth, || narrow_named(types, td, v, depth)),
        None => Ok(None),
    }
}

/// By one of the program's types: a record's fields, or the type it names.
fn narrow_named(types: &Types, td: &TypeDef, v: &Value, depth: usize) -> Result<Option<Value>, Why> {
    match v {
        _ if !td.is_record() => narrow_at(types, &td.ty, v, depth + 1),
        Value::Map(m) => narrow_record(types, td, m, depth),
        _ => Ok(None),
    }
}

fn narrow_record(types: &Types, td: &TypeDef, m: &Map, depth: usize) -> Result<Option<Value>, Why> {
    // Made by this record's constructor, and unchanged since.
    if m.made_as() == td.id {
        return Ok(None);
    }
    let fields = td.ty.fields.as_deref().unwrap_or_default();
    // How many of the map's keys the record names, each counted once by its place.
    let (mut named, mut seen) = (0, 0u64);
    for (k, _) in fields {
        if let Some(i) = m.get_index_of(k.as_str()) {
            if i >= 64 || seen & (1 << i) == 0 {
                named += 1;
            }
            seen |= 1 << (i & 63);
        }
    }
    if named == m.len() && m.len() <= 64 {
        // No key to drop: the map itself, or a copy with what was narrowed inside it.
        let mut out: Option<Map> = None;
        for (k, fty) in fields {
            if let Some(y) = field(m, k).map(|x| narrow_at(types, fty, x, depth + 1)).transpose()?.flatten() {
                out.get_or_insert_with(|| m.clone()).insert(k.as_str().into(), y);
            }
        }
        return Ok(out.map(Value::map));
    }
    let mut out = Map::with_capacity(named);
    for (k, fty) in fields {
        if let Some(x) = field(m, k) {
            let y = narrow_at(types, fty, x, depth + 1)?.unwrap_or_else(|| x.clone());
            out.insert(k.as_str().into(), y);
        }
    }
    Ok(Some(Value::map(out)))
}

fn narrow_items(types: &Types, e: &Ty, items: &[Value], depth: usize) -> Result<Option<Value>, Why> {
    let mut out: Option<Vec<Value>> = None;
    for (i, x) in items.iter().enumerate() {
        match (narrow_at(types, e, x, depth + 1)?, &mut out) {
            (Some(y), Some(out)) => out.push(y),
            (None, Some(out)) => out.push(x.clone()),
            (Some(y), None) => {
                let mut l = Vec::with_capacity(items.len());
                l.extend_from_slice(&items[..i]);
                l.push(y);
                out = Some(l);
            }
            (None, None) => {}
        }
    }
    Ok(out.map(Value::list))
}

/// A map shape keeps every key: what its fields' types narrow is narrowed.
fn narrow_shape(types: &Types, ty: &Ty, m: &Map, depth: usize) -> Result<Option<Value>, Why> {
    let mut out: Option<Map> = None;
    for (k, fty) in ty.fields.as_deref().unwrap_or_default() {
        if let Some(y) = field(m, k).map(|x| narrow_at(types, fty, x, depth + 1)).transpose()?.flatten() {
            out.get_or_insert_with(|| m.clone()).insert(k.as_str().into(), y);
        }
    }
    Ok(out.map(Value::map))
}

/// What `req_to_make` says: a float may be in it; a record, a decimal or money may be.
const MADE_FLOAT: u8 = 1;
const MADE_OTHER: u8 = 2;

/// What a scalar's name makes of a value from a request (`req_make_name`).
#[inline(always)]
fn made_scalar(n: &str) -> u8 {
    match n {
        "float" => MADE_FLOAT,
        "dec" | "money" => MADE_OTHER,
        _ => 0,
    }
}

/// Whether a type's name may be the program's: those are named with a capital (`User`, as the
/// parser holds them); `str`, `list` and a set's strings are not, and cost no lookup.
#[inline(always)]
fn capital(n: &str) -> bool {
    n.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
}

/// The types `reaches_made` has followed: the first few in place, the rest in a list.
struct Seen {
    few: [*const TypeDef; 8],
    n: usize,
    more: Vec<*const TypeDef>,
}

impl Seen {
    /// Whether `t` is followed for the first time (and is now seen).
    fn first(&mut self, t: &TypeDef) -> bool {
        let t = t as *const TypeDef;
        if self.few[..self.n.min(8)].contains(&t) || self.more.contains(&t) {
            return false;
        }
        if self.n < 8 {
            self.few[self.n] = t;
        } else {
            self.more.push(t);
        }
        self.n += 1;
        true
    }
}

fn reaches_made(types: &Types, ty: &Ty, seen: &mut Seen) -> u8 {
    const ALL: u8 = MADE_FLOAT | MADE_OTHER;
    let mut made = 0;
    for n in &ty.names {
        made |= made_scalar(n);
        if !capital(n) {
            continue;
        }
        if let Some(td) = types.get(n) {
            if td.is_record() {
                made |= MADE_OTHER;
            } else if seen.first(td) {
                made |= reaches_made(types, &td.ty, seen);
            }
        }
        if made == ALL {
            return made;
        }
    }
    if let Some(e) = ty.elem.as_deref() {
        made |= reaches_made(types, e, seen);
    }
    for (_, f) in ty.fields.as_deref().unwrap_or_default() {
        if made == ALL {
            break;
        }
        made |= reaches_made(types, f, seen);
    }
    made
}

/// A map shape (`{ owner: Account }`, `{ p: float, a: dec }`): a copy of the map with each field
/// that may hold what a parameter makes (`req_to_make`) made as `req_make_at` makes it, the
/// shape's other fields checked as they are, and what else the map holds kept, as a shape keeps
/// it; `v` itself where nothing made is new (all checked, or floats sent as floats), as the check
/// shared it (FEEDBACK75.md follow-ups found by 0.8.9's coverage, Q-1171 and Q-1180; branch
/// feedback75).
fn req_make_shape<M: Mode>(it: &mut Interp, ty: &Ty, v: &Value, m: &Map, lenient: bool, depth: usize) -> Result<Result<Value, Why>, Ctrl> {
    let mut out: Option<Map> = None;
    for (k, fty) in ty.fields.as_deref().unwrap_or_default() {
        let Some(x) = m.get(k.as_str()).filter(|x| !matches!(x, Value::Nil)) else {
            if fty.optional {
                continue;
            }
            return Ok(Err(Why::missing(k)));
        };
        // A float sent where only a float is made, most of them, is checked as it is: making would
        // give it back.
        let made = req_to_make(&it.types, fty);
        if made != 0 && !(made == MADE_FLOAT && matches!(x, Value::Float(_))) {
            match req_make_at::<_, M>(it, fty, x, lenient, depth + 1, Unnamed)? {
                Ok(y) if !same(x, &y) => {
                    out.get_or_insert_with(|| m.clone()).insert(k.as_str().into(), y);
                }
                Ok(_) => {}
                Err(w) => return Ok(Err(w.here(fty, x).inside(k).tagged(fty))),
            }
        } else if let Err(w) = req_fits_at::<_, M>(&it.types, fty, x, true, depth + 1, Unnamed) {
            return Ok(Err(w.here(fty, x).inside(k).tagged(fty)));
        }
    }
    Ok(Ok(out.map_or_else(|| v.clone(), Value::map)))
}

/// Whether making `x` gave it back as it was: the same float, int, decimal (its digits after the
/// point too) or text, list or map.
fn same(x: &Value, y: &Value) -> bool {
    match (x, y) {
        (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
        (Value::Dec(a), Value::Dec(b)) => a == b && a.scale() == b.scale(),
        (Value::Int(a), Value::Int(b)) => a == b,
        (Value::Str(a) | Value::Css(a), Value::Str(b) | Value::Css(b)) => crate::thin::ThinStr::ptr_eq(a, b),
        (Value::List(a), Value::List(b)) => Arc::ptr_eq(a, b),
        (Value::Map(a), Value::Map(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

/// `req_make_name` past `SHALLOW`, as `req_fits_deep`.
#[cold]
#[inline(never)]
fn req_make_deep<C: Chain>(it: &mut Interp, n: &str, ty: &Ty, v: &Value, lenient: bool, depth: usize, chain: C) -> Result<Result<Value, Why>, Ctrl> {
    req_make_name::<C, Deep>(it, n, ty, v, lenient, depth, chain)
}

fn req_make_record<M: Mode>(it: &mut Interp, td: &TypeDef, m: &Map, lenient: bool, depth: usize) -> Result<Result<Value, Why>, Ctrl> {
    // Its records share their keys, where no field is left out (FEEDBACK140.md, Q-1706; branch
    // shared-keys).
    let mut out = RowMaker::new(td.row_keys(), m.len());
    for (k, fty) in td.ty.fields.as_deref().unwrap_or_default() {
        let given = m.get(k.as_str()).filter(|x| !matches!(x, Value::Nil)).cloned();
        let x = match given {
            Some(x) => x,
            None => match td.defaults.iter().find(|(d, _)| d == k) {
                // Made again for each record: a default list is each one's own.
                Some((_, e)) => {
                    let globals = it.globals.clone();
                    it.eval(e, &globals)?
                }
                None if fty.optional => {
                    out.skip();
                    continue;
                }
                None => return Ok(Err(Why::missing(k))),
            },
        };
        match req_make_at::<_, M>(it, fty, &x, lenient, depth + 1, Unnamed)? {
            Ok(y) => out.put(k, y),
            Err(w) => return Ok(Err(w.here(fty, &x).inside(k).tagged(fty))),
        }
    }
    // Marked as made by this record (FEEDBACK75.md, Q-1122; branch feedback86-89).
    Ok(Ok(Value::map(out.done().made(td.id))))
}

/// `__record(name, fields)`: what `User(fields)` calls.
pub fn construct(it: &mut Interp, args: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
    let name = match args.first() {
        Some(Value::Str(s) | Value::Css(s)) => s.to_string(),
        _ => return crate::interp::fail(line, "`__record` is called by a record's name, as in User({ ... })"),
    };
    let Some(td) = it.types.get(&name).cloned() else {
        return crate::interp::fail(line, format!("there is no type `{}`", name));
    };
    let v = match args.get(1) {
        None | Some(Value::Nil) if td.is_record() => Value::map(Map::new()),
        Some(v) => v.clone(),
        None => Value::Nil,
    };
    if td.is_record() && !matches!(v, Value::Map(_)) {
        return Ok(Value::own_err(Value::str(format!("{}: expects a map of its fields, got {} {}", name, v.type_name(), short(&v)))));
    }
    let ty = Ty { names: vec![name.clone()], optional: false, elem: None, fields: None };
    Ok(match make_program(it, &ty, &v, false)? {
        Ok(x) => x,
        Err(w) => Value::own_err(Value::str(match w.here(&td.ty, &v).text() {
            Some(t) => format!("{}: {}", name, t),
            None => format!("{}: must be {}, got {} {}", name, td.ty.text(), v.type_name(), short(&v)),
        })),
    })
}
