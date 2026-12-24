use crate::ast::FnDef;
use crate::interp::{Ctrl, Interp};
use crate::sym::{Name, Sym};
use indexmap::IndexMap;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
pub use crate::thin::ThinStr;


/// A map key, kept in place when short (as nearly all are), so a map such as
/// a database row needs no allocation for its keys. It hashes, compares and
/// reads as the `str` it holds.
#[derive(Clone)]
pub struct Key(KeyText);

#[derive(Clone)]
enum KeyText {
    Short(u8, [u8; 22]),
    Long(Arc<str>),
}

impl Key {
    pub fn new(s: &str) -> Key {
        if s.len() <= 22 {
            let mut b = [0u8; 22];
            b[..s.len()].copy_from_slice(s.as_bytes());
            Key(KeyText::Short(s.len() as u8, b))
        } else {
            Key(KeyText::Long(s.into()))
        }
    }

    // Written into its callers in any unit, as the look-ups in a map that call it through `borrow`
    // are (`#[inline]`): where other files' code grew, rustc placed this file apart from jitloop.rs,
    // and a histogram's count, an int key's, took 14 instructions more for the calls
    // (FEEDBACK108.md, slice G's speed review; branch feedback107-109).
    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            // SAFETY: the bytes were copied from a `str`, whole.
            KeyText::Short(n, b) => unsafe { std::str::from_utf8_unchecked(&b[..*n as usize]) },
            KeyText::Long(s) => s,
        }
    }

    /// Whether this is the key `name`: as `as_str() == name`, but for a short key without a call
    /// to the C library's `memcmp`, which a field read paid for each lookup in a record's few
    /// fields (branch speed-fortunes: 1.7% of the Fortunes page's time).
    #[inline]
    pub fn is(&self, name: &str) -> bool {
        match &self.0 {
            KeyText::Short(n, b) => *n as usize == name.len() && same_short(&b[..name.len()], name.as_bytes()),
            KeyText::Long(s) => &**s == name,
        }
    }
}

/// Whether two byte strings of the same length, 22 at most, are equal: by two or three
/// overlapping words, which cover every byte.
#[inline(always)]
fn same_short(a: &[u8], b: &[u8]) -> bool {
    let n = a.len();
    debug_assert!(n == b.len() && n <= 22);
    let w8 = |x: &[u8], i: usize| u64::from_ne_bytes(x[i..i + 8].try_into().unwrap());
    let w4 = |x: &[u8], i: usize| u32::from_ne_bytes(x[i..i + 4].try_into().unwrap());
    if n >= 8 {
        w8(a, 0) == w8(b, 0) && w8(a, n - 8) == w8(b, n - 8) && (n <= 16 || w8(a, 8) == w8(b, 8))
    } else if n >= 4 {
        w4(a, 0) == w4(b, 0) && w4(a, n - 4) == w4(b, n - 4)
    } else {
        (0..n).all(|i| a[i] == b[i])
    }
}

impl std::ops::Deref for Key {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for Key {
    #[inline]
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Key {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::hash::Hash for Key {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.as_str().hash(h)
    }
}

impl PartialEq for Key {
    #[inline]
    fn eq(&self, other: &Key) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Key {}

impl PartialEq<str> for Key {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Key {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Key) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Key {
    fn cmp(&self, other: &Key) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl From<&str> for Key {
    fn from(s: &str) -> Key {
        Key::new(s)
    }
}

impl From<String> for Key {
    fn from(s: String) -> Key {
        Key::new(&s)
    }
}

impl From<&String> for Key {
    fn from(s: &String) -> Key {
        Key::new(s)
    }
}

impl From<Key> for String {
    fn from(k: Key) -> String {
        k.as_str().to_string()
    }
}
pub type BuiltinFn = fn(&mut Interp, Vec<Value>, u32) -> Result<Value, Ctrl>;

/// A builtin: its name and its function, made once, where it is defined (a `static` table, a
/// constant, or for a Rust plugin's and a file's stand-in made once and kept), which a
/// `Value::Builtin` points to: one word where the two were three, so that the `Builtin` variant is
/// no longer the widest, and a `Value` takes 16 bytes where it took 32 (FEEDBACK109.md, Q-1703;
/// branch feedback107-109).
pub type BuiltinDef = (&'static str, BuiltinFn);

pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// An exact decimal: `12.50m` (src/decimal.rs).
    Dec(crate::decimal::Dec),
    Str(ThinStr),
    List(Arc<Items>),
    Map(Arc<Map>),
    Func(Arc<Closure>),
    Builtin(&'static BuiltinDef),
    /// Already-rendered, safe HTML.
    Html(ThinStr),
    Response(Arc<Response>),
    /// An error value: `err(x)`, a failed `int("x")`, ... The flag says the program wrote it,
    /// to be read: what a builtin makes can say what no visitor should see, so it has to be
    /// marked, as the text cannot tell them apart (FEEDBACK21.md, Q-171; branch
    /// feedback20-fixes). The place is where it was made (FEEDBACK21.md, Q-174).
    Err(Arc<Inner>, bool, Place),
    /// Trusted CSS: what a css`...` written in the program makes, whose values the parser gave
    /// to `__css_value` (or a literal's text). A style's `__css_value` writes it as it is, through
    /// names, props, lists, maps, a fn's answer and an island's props; anywhere else it is a
    /// `str`, its text, and what anything makes of it (`+`, a builtin, a template) is a plain
    /// `str`. Nothing read from outside is one: a request's, a page's, a store's or a script's
    /// values are plain text (FEEDBACK79.md, Q-1250, the user's decision; branch feedback72-81).
    /// Last, beside `Err`: every other value's tag is as it was, and one test finds either
    /// (`Interp::call`).
    Css(ThinStr),
}

/// A copy: what holds nothing (a number, a decimal, a builtin) by its two words, in line where
/// it is copied; what is shared by one more holder, apart. The derived copy, a table of every
/// kind, grew with the text's own count and was no longer written in line, a call where a
/// number was read (+95 instructions in a decimal loop's round; FEEDBACK109.md, Q-1703; branch
/// feedback107-109).
impl Clone for Value {
    #[inline(always)]
    fn clone(&self) -> Value {
        if matches!(self, Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Builtin(_)) {
            // SAFETY: these kinds hold only `Copy` data (a decimal is `Copy`, a builtin a
            // `&'static`), so their bits are a copy, with nothing to count or to free twice.
            return unsafe { std::ptr::read(self) };
        }
        // A text, in line too: one more on its count.
        match self {
            Value::Str(s) => Value::Str(s.clone()),
            Value::Html(s) => Value::Html(s.clone()),
            Value::Css(s) => Value::Css(s.clone()),
            _ => self.clone_shared(),
        }
    }
}

impl Value {
    /// `clone` of a kind that is shared and not a text: one more holder.
    #[inline(always)]
    fn clone_shared(&self) -> Value {
        match self {
            Value::Str(s) => Value::Str(s.clone()),
            Value::List(l) => Value::List(l.clone()),
            Value::Map(m) => Value::Map(m.clone()),
            Value::Func(f) => Value::Func(f.clone()),
            Value::Html(s) => Value::Html(s.clone()),
            Value::Response(r) => Value::Response(r.clone()),
            Value::Err(e, mine, at) => Value::Err(e.clone(), *mine, *at),
            Value::Css(s) => Value::Css(s.clone()),
            Value::Nil => Value::Nil,
            Value::Bool(b) => Value::Bool(*b),
            Value::Int(n) => Value::Int(*n),
            Value::Float(f) => Value::Float(*f),
            Value::Dec(d) => Value::Dec(*d),
            Value::Builtin(d) => Value::Builtin(d),
        }
    }
}

/// Two words: a tag beside one word of each kind, a text a pointer (`ThinStr`), a builtin a
/// pointer (`BuiltinDef`), a decimal its 14 bytes. Every list item, map value, scope slot and
/// argument takes this, half the 32 bytes a value took (FEEDBACK109.md, Q-1703; branch
/// feedback107-109).
const _: () = assert!(std::mem::size_of::<Value>() == 16);

// ---- lists' and maps' insides: freed without recursion ----------------------------------------
//
// A value nested a million deep (`x = [x]` in a loop, a reply chain, a tree built from data) was
// freed by Rust's drop glue one level inside the other, a few frames a level, and the stack ran out:
// the server stopped with no log line, every other request with it (FEEDBACK49.md, Q-592;
// FEEDBACK51.md, Q-661; coverage of 0.8.7, Q-1114; branch feedback86-89). A list's items and a map's
// fields are kept in these two, whose `Drop` lets the glue free what goes no further than one
// level, and takes a list or map it was the last to hold whose own items go on down apart in a loop
// (`drop_value_at`, `free_owned`): down to `FREE_DEEP` levels by plain calls, deeper from a list of
// what is still to free, so a shallow value is freed as it was and a deep one in constant stack. A
// function's scope and an error value's are taken apart the same way (`free_items`).

/// A list's items: a `Vec` (which it reads and changes as, through `Deref`), freed without recursion
/// however deep (see above).
#[derive(Clone, Default)]
#[repr(transparent)]
pub struct Items(Vec<Value>);

/// A map: its keys and values in order, read and changed through its own methods, which are
/// `IndexMap`'s, freed without recursion however deep (see above); and the record type that made
/// it, if one did and nothing has changed it since: a record's constructor and a typed check take
/// such a map as that type without walking it again (`Map::made_as`; FEEDBACK75.md, Q-1122, the
/// user's decision; branch feedback86-89). Eight bytes a map, which also say whether it may hold a
/// list or map (`NESTS`): one that cannot is freed as before, with no look at its values.
///
/// Of up to `SMALL_MAP` entries, its keys and values are a plain list, searched in order: a row's
/// few fields are found as fast by their keys as through a hash, and the map needs no table and no
/// hasher, 208 bytes for a row of 4 fields where it took 368. At the entry past them it becomes an
/// `IndexMap` as before, once, and stays one (taking entries out does not make it a list again,
/// so that a map at the edge does not go back and forth): a visitor's JSON object of 10,000 keys
/// is hashed with random keys, as before (FEEDBACK109.md, Q-1705; branch feedback107-109).
///
/// A row of many made alike (a literal, a large result of a database, a list read from JSON, a
/// record) holds its values alone and a pointer to its keys, which all of them share: 112 bytes
/// for a row of 4 fields where 208 were. A value given to a key it has leaves it so; a key put in
/// or taken out makes it a map with keys of its own, and nothing else tells the two apart
/// (FEEDBACK140.md, Q-1706; branch shared-keys).
#[derive(Clone, Default)]
pub struct Map {
    form: Form,
    /// `TypeDef::id` of the record type that made it, or 0: cleared by any change (`changed`,
    /// `insert`); and `NESTS`.
    mark: u64,
}

/// The most entries a map keeps as a plain list (`Map`; FEEDBACK109.md, Q-1705; branch
/// feedback107-109).
pub const SMALL_MAP: usize = 8;

/// The room an `IndexMap` is made with when a list of `SMALL_MAP` entries takes one more: what one
/// grown entry by entry had then, its table's room for them, so that a larger map grows, and is
/// counted under `--max-memory`, as before (`grows_to`; FEEDBACK109.md, Q-1705; branch
/// feedback107-109).
const BIG_FIRST: usize = 14;

/// A map's forms (`Map`): its own few entries, or one of the two larger ones. In two steps, not as
/// three kinds side by side, so that whether a map is a small one, the commonest, is the one
/// compare it was before rows shared their keys: told from three, each of a page's maps took a few
/// instructions more at every step (FEEDBACK140.md, Q-1706; branch shared-keys).
#[derive(Clone)]
enum Form {
    Small(Vec<(Key, Value)>),
    Large(Large),
}

/// The forms of a map that is not a small one of its own keys (`Form`).
#[derive(Clone)]
enum Large {
    Big(Box<IndexMap<Key, Value>>),
    Row(Row),
}

/// The keys of rows made alike, held once for all of them (`Map`; FEEDBACK140.md, Q-1706; branch
/// shared-keys).
pub struct RowKeys {
    keys: Box<[Key]>,
    /// Past `SCANNED` keys, where each is, in the order of `by_length`: searched by halves. Not a
    /// hash table: with a second kind of table of keys in the program, the compiler made a call of
    /// the hashing that is written into each page's own maps, and a page with a cookie took 2.2%
    /// more instructions on Linux.
    order: Option<Box<[u8]>>,
    /// Kept for as long as the program runs (`RowKeys::kept`): its holders are not counted.
    kept: bool,
}

/// The most keys rows share: a row of so many, or the map it is made into when a key is put in it,
/// takes less than what `--max-memory` asks about one value at a time (`httpd::LARGE`), so
/// neither needs a question.
pub const ROW_MOST: usize = 256;
const _: () = assert!(2 * ROW_MOST * ENTRY_BYTES < crate::httpd::LARGE);

/// How many keys of a row are looked at one after another: past them, `RowKeys::order`. More than a
/// map's own (`SMALL_MAP`), as nothing is moved to add one: at 10 keys the search by halves took 5%
/// more cycles a read than a map's table, and this none.
const SCANNED: usize = 16;

/// How many rows of a result, or maps of a JSON list, are made with keys of their own before the
/// rest share theirs: on a page's few rows sharing saves little and is work to begin (from the
/// first row, a page of 12 rows from SQLite was 3.3% slower; FEEDBACK140.md, Q-1706; branch
/// shared-keys).
pub const ROWS_APART: usize = 16;

/// The fewest fields a literal or a record has to share its keys: with one or two, a copy of them
/// is as cheap.
const KEPT_LEAST: usize = 3;

/// The most lists of keys kept (`RowKeys::kept`): far more than a program has literals.
const KEPT_MOST: usize = 1 << 14;

/// Every list of keys kept (`RowKeys::kept`).
static ROW_KEYS: std::sync::Mutex<BTreeMap<Vec<Key>, &'static RowKeys>> = std::sync::Mutex::new(BTreeMap::new());

/// The order `RowKeys::order` is in: most keys of a row differ in their length already.
#[inline(always)]
fn by_length(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.as_bytes().cmp(b.as_bytes()))
}

impl RowKeys {
    /// None where a key is given twice, there are none, or there are more than `ROW_MOST`.
    fn made(keys: Vec<Key>, kept: bool) -> Option<Arc<RowKeys>> {
        if keys.is_empty() || keys.len() > ROW_MOST {
            return None;
        }
        let order = if keys.len() > SCANNED {
            const _: () = assert!(ROW_MOST <= 1 + u8::MAX as usize);
            let mut o: Vec<u8> = (0..keys.len()).map(|i| i as u8).collect();
            o.sort_unstable_by(|a, b| by_length(&keys[*a as usize], &keys[*b as usize]));
            if o.windows(2).any(|w| keys[w[0] as usize] == keys[w[1] as usize]) {
                return None;
            }
            Some(o.into_boxed_slice())
        } else {
            if (1..keys.len()).any(|i| keys[..i].contains(&keys[i])) {
                return None;
            }
            None
        };
        Some(Arc::new(RowKeys { keys: keys.into_boxed_slice(), order, kept }))
    }

    /// The keys of the rows of one result or one JSON list, freed with the last of them.
    pub fn of(keys: Vec<Key>) -> Option<KeysRef> {
        RowKeys::made(keys, false).map(|k| KeysRef(std::mem::ManuallyDrop::new(k)))
    }

    /// The keys of a literal or a record in the program, kept once for all that have the same
    /// ones and never freed: every request makes such rows, and a count of their holders would be
    /// one place in memory that all the threads write to. A program has as many as it has
    /// literals, and nothing a visitor sends adds one (`ast::Fields::from`); past `KEPT_MOST`, or
    /// where `RowKeys::of` gives none, None.
    #[cold]
    #[inline(never)]
    fn kept(keys: Vec<Key>) -> Option<&'static RowKeys> {
        RowKeys::kept_in(&mut ROW_KEYS.lock().unwrap_or_else(std::sync::PoisonError::into_inner), keys, KEPT_MOST)
    }

    /// `kept`, in `all`, which holds `most` of them.
    fn kept_in(all: &mut BTreeMap<Vec<Key>, &'static RowKeys>, keys: Vec<Key>, most: usize) -> Option<&'static RowKeys> {
        if let Some(k) = all.get(&keys) {
            return Some(k);
        }
        if all.len() >= most {
            return None;
        }
        // SAFETY: the count `into_raw` leaves is never given back, so this one is never freed.
        let k: &'static RowKeys = unsafe { &*Arc::into_raw(RowKeys::made(keys.clone(), true)?) };
        all.insert(keys, k);
        Some(k)
    }

    #[inline(always)]
    fn len(&self) -> usize {
        self.keys.len()
    }

    /// Where `k` is: of a few keys, by each in order, written into its caller as a small map's
    /// search is (`small_at`); past `SCANNED`, a call.
    #[inline(always)]
    fn at(&self, k: &str) -> Option<usize> {
        if self.order.is_some() {
            return self.order_at(k);
        }
        let mut i = 0;
        while i < self.keys.len() {
            if self.keys[i].is(k) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    #[inline(never)]
    fn order_at(&self, k: &str) -> Option<usize> {
        let o = self.order.as_ref()?;
        o.binary_search_by(|i| by_length(&self.keys[*i as usize], k)).ok().map(|n| o[n] as usize)
    }

    /// The bytes the keys take, as a visitor's JSON is counted under `--max-memory`.
    fn room(&self) -> usize {
        let each = std::mem::size_of::<Key>() + usize::from(self.order.is_some());
        std::mem::size_of::<RowKeys>() + 16 + self.keys.len() * each
    }
}

/// A hold on a list of keys: counted, but for one that is kept (`RowKeys::kept`).
pub struct KeysRef(std::mem::ManuallyDrop<Arc<RowKeys>>);

impl KeysRef {
    #[inline(always)]
    fn of_kept(k: &'static RowKeys) -> KeysRef {
        debug_assert!(k.kept);
        // SAFETY: made by `Arc::into_raw` (`RowKeys::kept`), whose count is never given back; this
        // hold takes none and gives none back (`Drop`).
        KeysRef(std::mem::ManuallyDrop::new(unsafe { Arc::from_raw(k) }))
    }
}

impl std::ops::Deref for KeysRef {
    type Target = RowKeys;
    #[inline(always)]
    fn deref(&self) -> &RowKeys {
        &self.0
    }
}

impl Clone for KeysRef {
    #[inline(always)]
    fn clone(&self) -> KeysRef {
        if self.0.kept {
            // SAFETY: as `of_kept`: one that is kept is never freed, and its holds not counted.
            KeysRef(unsafe { std::ptr::read(&self.0) })
        } else {
            KeysRef(self.0.clone())
        }
    }
}

impl Drop for KeysRef {
    #[inline(always)]
    fn drop(&mut self) {
        if !self.0.kept {
            // SAFETY: dropped once, here.
            unsafe { std::mem::ManuallyDrop::drop(&mut self.0) }
        }
    }
}

/// Where a literal or a record in the program's tree keeps its rows' keys (`RowKeys::kept`), worked
/// out as the first one is made: one word, read once for each row.
pub struct KeysCell(std::sync::atomic::AtomicPtr<RowKeys>);

/// `KeysCell` of one whose rows have keys of their own: an address no `RowKeys` is at.
const NOT_SHARED: *mut RowKeys = std::ptr::dangling_mut();

impl KeysCell {
    /// For `n` fields.
    pub const fn new(n: usize) -> KeysCell {
        KeysCell(std::sync::atomic::AtomicPtr::new(if n < KEPT_LEAST { NOT_SHARED } else { std::ptr::null_mut() }))
    }

    /// The keys, `names` giving them the first time.
    #[inline(always)]
    pub fn get<'a, I: Iterator<Item = &'a String>>(&self, names: impl FnOnce() -> I) -> Option<KeysRef> {
        let mut p = self.0.load(std::sync::atomic::Ordering::Acquire);
        if p == NOT_SHARED {
            return None;
        }
        if p.is_null() {
            p = RowKeys::kept(names().map(|k| k.into()).collect()).map_or(NOT_SHARED, |k| std::ptr::from_ref(k).cast_mut());
            self.0.store(p, std::sync::atomic::Ordering::Release);
            if p == NOT_SHARED {
                return None;
            }
        }
        // SAFETY: from `RowKeys::kept`, which gives what is never freed nor changed.
        Some(KeysRef::of_kept(unsafe { &*p }))
    }
}

impl Clone for KeysCell {
    fn clone(&self) -> KeysCell {
        KeysCell(std::sync::atomic::AtomicPtr::new(self.0.load(std::sync::atomic::Ordering::Acquire)))
    }
}

impl std::fmt::Debug for KeysCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeysCell")
    }
}

/// A row: the keys it shares, and its values, one for each, in an allocation of their own whose
/// length is the keys': two words, so that a map takes no more for it (`Map`; FEEDBACK140.md,
/// Q-1706; branch shared-keys).
struct Row {
    keys: KeysRef,
    vals: std::ptr::NonNull<Value>,
}

// SAFETY: it owns its values as a `Box<[Value]>` does, which is both.
unsafe impl Send for Row {}
unsafe impl Sync for Row {}
const _: () = {
    const fn both<T: Send + Sync>() {}
    both::<Box<[Value]>>();
    both::<RowKeys>();
};

impl Row {
    #[inline(always)]
    fn new(keys: KeysRef, vals: Vec<Value>) -> Row {
        assert!(keys.len() == vals.len());
        Row { keys, vals: std::ptr::NonNull::from(Box::leak(vals.into_boxed_slice())).cast() }
    }

    #[inline(always)]
    fn vals(&self) -> &[Value] {
        // SAFETY: a box of as many values as there are keys (`new`), which is this row's alone.
        unsafe { std::slice::from_raw_parts(self.vals.as_ptr(), self.keys.len()) }
    }

    #[inline(always)]
    fn vals_mut(&mut self) -> &mut [Value] {
        // SAFETY: as `vals`.
        unsafe { std::slice::from_raw_parts_mut(self.vals.as_ptr(), self.keys.len()) }
    }

    /// Its keys and values, taken out.
    fn into_parts(self) -> (KeysRef, Vec<Value>) {
        let me = std::mem::ManuallyDrop::new(self);
        // SAFETY: `me` is never dropped: its keys are moved out once, and its box made again once.
        unsafe { (std::ptr::read(&me.keys), Box::from_raw(std::ptr::slice_from_raw_parts_mut(me.vals.as_ptr(), me.keys.len())).into_vec()) }
    }

    #[inline(always)]
    fn iter(&self) -> RowIter<'_> {
        RowIter { key: self.keys.keys.as_ptr(), val: self.vals.as_ptr(), left: self.keys.len() as u32, _one: One::Row, of: std::marker::PhantomData }
    }
}

/// A row's keys and values in order, by where the next ones are: three words, `One` leaving room
/// in the last for `Iter` to say which walk it is, so that `Iter` is no larger than it was: every
/// walk of a map moves one, and `repr_at` holds one at each level of a nested value (a debug build
/// ran out of stack at 256 of them; tests/security.rs; FEEDBACK140.md, Q-1706; branch
/// shared-keys).
#[derive(Clone)]
pub struct RowIter<'a> {
    key: *const Key,
    val: *const Value,
    left: u32,
    _one: One,
    of: std::marker::PhantomData<&'a Row>,
}

/// A byte with one value, the others an enum's to use (`RowIter`).
#[derive(Clone, Copy)]
#[repr(u8)]
enum One {
    Row,
}

const _: () = assert!(std::mem::size_of::<Iter<'static>>() == 24);

// SAFETY: as the `&'a Row` it stands for, which is both (`Row`).
unsafe impl Send for RowIter<'_> {}
unsafe impl Sync for RowIter<'_> {}

impl<'a> Iterator for RowIter<'a> {
    type Item = (&'a Key, &'a Value);
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        // SAFETY: `left` more keys and as many values follow, held by the row for `'a`; past the
        // last of them the two point at their ends.
        unsafe {
            let e = (&*self.key, &*self.val);
            self.key = self.key.add(1);
            self.val = self.val.add(1);
            Some(e)
        }
    }
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left as usize, Some(self.left as usize))
    }
    #[inline]
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        let n = n.min(self.left as usize);
        self.left -= n as u32;
        // SAFETY: as `next`: at most to the end.
        unsafe {
            self.key = self.key.add(n);
            self.val = self.val.add(n);
        }
        self.next()
    }
    #[inline]
    fn count(self) -> usize {
        self.left as usize
    }
}

impl DoubleEndedIterator for RowIter<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        // SAFETY: as `next`: the last of those left.
        unsafe { Some((&*self.key.add(self.left as usize), &*self.val.add(self.left as usize))) }
    }
}

impl Clone for Row {
    #[inline(never)]
    fn clone(&self) -> Row {
        Row::new(self.keys.clone(), self.vals().to_vec())
    }
}

impl Drop for Row {
    #[inline(never)]
    fn drop(&mut self) {
        // SAFETY: the box `new` took apart, made again once; its length read before the keys go.
        unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(self.vals.as_ptr(), self.keys.len()))) }
    }
}

/// A row being made, field by field in its keys' order, by what does not know whether every field
/// comes: a record's constructor, whose optional ones may be left out. One that is left out makes
/// it an ordinary map, as one with no keys to share is from the start (FEEDBACK140.md, Q-1706;
/// branch shared-keys).
pub struct RowMaker {
    keys: Option<KeysRef>,
    vals: Vec<Value>,
    map: Map,
}

impl RowMaker {
    /// Of `keys`, if they are shared; else an ordinary map made for `n`.
    #[inline(always)]
    pub fn new(keys: Option<KeysRef>, n: usize) -> RowMaker {
        match keys {
            Some(k) => RowMaker { vals: Vec::with_capacity(k.len()), keys: Some(k), map: Map::new() },
            None => RowMaker { vals: Vec::new(), keys: None, map: Map::with_capacity(n) },
        }
    }

    /// The next field.
    #[inline(always)]
    pub fn put(&mut self, k: &str, v: Value) {
        match &self.keys {
            Some(keys) => {
                debug_assert!(keys.keys[self.vals.len()].is(k));
                self.vals.push(v);
            }
            None => {
                self.map.insert(k.into(), v);
            }
        }
    }

    /// The next field is left out.
    #[inline(always)]
    pub fn skip(&mut self) {
        if self.keys.is_some() {
            self.apart();
        }
    }

    #[cold]
    #[inline(never)]
    fn apart(&mut self) {
        if let Some(keys) = self.keys.take() {
            self.map = Map::with_capacity(keys.len() - 1);
            for (k, v) in keys.keys.iter().zip(self.vals.drain(..)) {
                self.map.insert(k.clone(), v);
            }
        }
    }

    #[inline(always)]
    pub fn done(self) -> Map {
        match self.keys {
            Some(keys) => Map::row(keys, self.vals),
            None => self.map,
        }
    }
}

impl Default for Form {
    #[inline(always)]
    fn default() -> Form {
        Form::Small(Vec::new())
    }
}

/// Two words and the mark: a map's `Arc` takes 48 bytes, where it took 96 (FEEDBACK109.md,
/// Q-1705; branch feedback107-109).
const _: () = assert!(std::mem::size_of::<Map>() == 32);

/// What a map is looked up by: a key's text, as `IndexMap` took `str` and `Key` (FEEDBACK109.md,
/// Q-1705; branch feedback107-109).
pub trait KeyArg {
    fn key_str(&self) -> &str;
}

impl KeyArg for str {
    #[inline(always)]
    fn key_str(&self) -> &str {
        self
    }
}

impl KeyArg for Key {
    #[inline(always)]
    fn key_str(&self) -> &str {
        self.as_str()
    }
}

impl<T: KeyArg + ?Sized> KeyArg for &T {
    #[inline(always)]
    fn key_str(&self) -> &str {
        (**self).key_str()
    }
}

/// What walks a map that is not a small one of its own keys (`two_form_iter`): asked about after
/// it, so that a small map's walk is what it was before rows shared their keys (FEEDBACK140.md,
/// Q-1706; branch shared-keys).
#[derive(Clone)]
pub enum Wide<B, R> {
    Big(B),
    Row(R),
}

impl<B: Iterator, R: Iterator<Item = B::Item>> Iterator for Wide<B, R> {
    type Item = B::Item;
    #[inline]
    fn next(&mut self) -> Option<B::Item> {
        match self {
            Wide::Big(i) => i.next(),
            Wide::Row(i) => i.next(),
        }
    }
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Wide::Big(i) => i.size_hint(),
            Wide::Row(i) => i.size_hint(),
        }
    }
    #[inline]
    fn nth(&mut self, n: usize) -> Option<B::Item> {
        match self {
            Wide::Big(i) => i.nth(n),
            Wide::Row(i) => i.nth(n),
        }
    }
    #[inline]
    fn count(self) -> usize {
        match self {
            Wide::Big(i) => i.count(),
            Wide::Row(i) => i.count(),
        }
    }
    #[inline]
    fn fold<A, G: FnMut(A, B::Item) -> A>(self, init: A, g: G) -> A {
        match self {
            Wide::Big(i) => i.fold(init, g),
            Wide::Row(i) => i.fold(init, g),
        }
    }
}

impl<B: DoubleEndedIterator, R: DoubleEndedIterator<Item = B::Item>> DoubleEndedIterator for Wide<B, R> {
    #[inline]
    fn next_back(&mut self) -> Option<B::Item> {
        match self {
            Wide::Big(i) => i.next_back(),
            Wide::Row(i) => i.next_back(),
        }
    }
}

/// An iterator over either form of a map, as `IndexMap`'s own (FEEDBACK109.md, Q-1705; branch
/// feedback107-109).
macro_rules! two_form_iter {
    ($(#[$m:meta])* $name:ident<$($lt:lifetime)?>, $small:ty, $wide:ty, $item:ty, $f:expr) => {
        $(#[$m])*
        pub enum $name<$($lt)?> {
            Small($small),
            Wide($wide),
        }

        impl<$($lt)?> Iterator for $name<$($lt)?> {
            type Item = $item;
            #[inline(always)]
            fn next(&mut self) -> Option<$item> {
                match self {
                    $name::Small(i) => i.next().map($f),
                    $name::Wide(i) => i.next(),
                }
            }
            #[inline]
            fn size_hint(&self) -> (usize, Option<usize>) {
                match self {
                    $name::Small(i) => i.size_hint(),
                    $name::Wide(i) => i.size_hint(),
                }
            }
            #[inline]
            fn nth(&mut self, n: usize) -> Option<$item> {
                match self {
                    $name::Small(i) => i.nth(n).map($f),
                    $name::Wide(i) => i.nth(n),
                }
            }
            #[inline]
            fn count(self) -> usize {
                match self {
                    $name::Small(i) => i.count(),
                    $name::Wide(i) => i.count(),
                }
            }
            #[inline]
            fn fold<B, G: FnMut(B, $item) -> B>(self, init: B, g: G) -> B {
                match self {
                    $name::Small(i) => i.map($f).fold(init, g),
                    $name::Wide(i) => i.fold(init, g),
                }
            }
        }

        impl<$($lt)?> DoubleEndedIterator for $name<$($lt)?> {
            #[inline]
            fn next_back(&mut self) -> Option<$item> {
                match self {
                    $name::Small(i) => i.next_back().map($f),
                    $name::Wide(i) => i.next_back(),
                }
            }
        }

        impl<$($lt)?> ExactSizeIterator for $name<$($lt)?> {}

        impl<$($lt)?> std::iter::FusedIterator for $name<$($lt)?> {}
    };
}

two_form_iter!(
    #[derive(Clone)]
    Iter<'a>, std::slice::Iter<'a, (Key, Value)>, Wide<indexmap::map::Iter<'a, Key, Value>, RowIter<'a>>, (&'a Key, &'a Value),
    |e: &'a (Key, Value)| (&e.0, &e.1)
);
two_form_iter!(
    #[derive(Clone)]
    Keys<'a>, std::slice::Iter<'a, (Key, Value)>, Wide<indexmap::map::Keys<'a, Key, Value>, std::slice::Iter<'a, Key>>, &'a Key,
    |e: &'a (Key, Value)| &e.0
);
two_form_iter!(
    #[derive(Clone)]
    Values<'a>, std::slice::Iter<'a, (Key, Value)>, Wide<indexmap::map::Values<'a, Key, Value>, std::slice::Iter<'a, Value>>, &'a Value,
    |e: &'a (Key, Value)| &e.1
);
two_form_iter!(
    IterMut<'a>, std::slice::IterMut<'a, (Key, Value)>, Wide<indexmap::map::IterMut<'a, Key, Value>, std::iter::Zip<std::slice::Iter<'a, Key>, std::slice::IterMut<'a, Value>>>, (&'a Key, &'a mut Value),
    |e: &'a mut (Key, Value)| (&e.0, &mut e.1)
);
two_form_iter!(
    ValuesMut<'a>, std::slice::IterMut<'a, (Key, Value)>, Wide<indexmap::map::ValuesMut<'a, Key, Value>, std::slice::IterMut<'a, Value>>, &'a mut Value,
    |e: &'a mut (Key, Value)| &mut e.1
);
two_form_iter!(
    IntoIter<>, std::vec::IntoIter<(Key, Value)>, indexmap::map::IntoIter<Key, Value>, (Key, Value),
    |e: (Key, Value)| e
);

/// The bit of `Map::mark` saying that the map may hold a list or a map, set by `insert` given one
/// and by any other change (`changed`): without it, nothing in the map can go on down, and its
/// `Drop` passes its values by. Freeing a map of two numbers had cost 20 to 30 instructions more
/// for the look (a page's rows; FEEDBACK49.md, Q-592; branch feedback86-89).
const NESTS: u64 = 1 << 63;

/// Whether `v` is a list or a map, for `NESTS`.
#[inline(always)]
fn list_or_map(v: &Value) -> bool {
    matches!(v, Value::List(_) | Value::Map(_))
}

/// What an error value holds (`err(x)`'s `x`): the value, which it reads as (`Deref`), freed
/// without recursion however many error values nest one in another (`x = err(x)` in a loop; see
/// above).
#[derive(Clone)]
#[repr(transparent)]
pub struct Inner(Value);

impl Inner {
    #[inline(always)]
    pub fn new(v: Value) -> Inner {
        Inner(v)
    }

    /// The value it holds.
    #[inline(always)]
    pub fn value(&self) -> &Value {
        &self.0
    }

    /// The value, taken out.
    #[inline(always)]
    pub fn into_value(mut self) -> Value {
        std::mem::replace(&mut self.0, Value::Nil)
    }
}

impl std::ops::Deref for Inner {
    type Target = Value;
    #[inline(always)]
    fn deref(&self) -> &Value {
        &self.0
    }
}

impl From<Value> for Inner {
    #[inline(always)]
    fn from(v: Value) -> Inner {
        Inner(v)
    }
}

impl Drop for Inner {
    #[inline]
    fn drop(&mut self) {
        if boxes(&self.0) {
            free_items(std::iter::once(std::mem::replace(&mut self.0, Value::Nil)));
        }
    }
}

impl Items {
    #[inline(always)]
    pub fn new(items: Vec<Value>) -> Items {
        Items(items)
    }

    /// The items, taken out.
    #[inline(always)]
    pub fn into_vec(mut self) -> Vec<Value> {
        std::mem::take(&mut self.0)
    }
}

impl Map {
    #[inline(always)]
    pub fn new() -> Map {
        Map { form: Form::Small(Vec::new()), mark: 0 }
    }

    /// Room for `n` entries: a list for up to `SMALL_MAP`, else an `IndexMap` (FEEDBACK109.md,
    /// Q-1705; branch feedback107-109).
    #[inline(always)]
    pub fn with_capacity(n: usize) -> Map {
        if n <= SMALL_MAP {
            Map { form: Form::Small(Vec::with_capacity(n)), mark: 0 }
        } else {
            Map { form: Form::Large(Large::Big(Box::new(IndexMap::with_capacity(n)))), mark: 0 }
        }
    }

    /// `IndexMap::with_capacity_and_hasher`, as a row is made (src/db.rs): the hasher kept for a
    /// map past `SMALL_MAP`, which alone has a table.
    #[inline(always)]
    pub fn with_capacity_and_hasher(n: usize, h: std::collections::hash_map::RandomState) -> Map {
        if n <= SMALL_MAP {
            Map { form: Form::Small(Vec::with_capacity(n)), mark: 0 }
        } else {
            Map { form: Form::Large(Large::Big(Box::new(IndexMap::with_capacity_and_hasher(n, h)))), mark: 0 }
        }
    }

    /// Its form, to change: no longer what its record type made, and may hold a list or map now,
    /// as far as anything knows (what `DerefMut` did while a map read as its `IndexMap`).
    #[inline(always)]
    fn changed(&mut self) -> &mut Form {
        self.mark = NESTS;
        &mut self.form
    }

    /// `changed`, where its keys are to change: a row's made its own first.
    #[inline(always)]
    fn own_keys(&mut self) -> &mut Form {
        if matches!(self.form, Form::Large(Large::Row(_))) {
            self.unshare(0);
        }
        self.changed()
    }

    /// A row made a map with keys of its own, with room for `more`.
    #[cold]
    #[inline(never)]
    fn unshare(&mut self, more: usize) {
        if let Form::Large(Large::Row(r)) = std::mem::take(&mut self.form) {
            let (keys, vals) = r.into_parts();
            let n = vals.len() + more;
            let entries = keys.keys.iter().cloned().zip(vals);
            self.form = if n <= SMALL_MAP {
                let mut e = Vec::with_capacity(n);
                e.extend(entries);
                Form::Small(e)
            } else {
                let mut m = IndexMap::with_capacity(BIG_FIRST.max(n));
                m.extend(entries);
                Form::Large(Large::Big(Box::new(m)))
            };
        }
    }

    /// A row of `keys` with these values, one for each in their order.
    #[inline(always)]
    pub fn row(keys: KeysRef, vals: Vec<Value>) -> Map {
        let mark = if vals.iter().any(list_or_map) { NESTS } else { 0 };
        Map { form: Form::Large(Large::Row(Row::new(keys, vals))), mark }
    }

    /// A copy of a row, sharing its keys too; None for another map.
    #[inline(always)]
    pub fn row_copied(&self) -> Option<Map> {
        match &self.form {
            Form::Large(Large::Row(r)) => Some(Map { form: Form::Large(Large::Row(r.clone())), mark: self.mark & NESTS }),
            _ => None,
        }
    }

    /// Whether it shares its keys with other rows.
    #[cfg(test)]
    pub fn is_row(&self) -> bool {
        matches!(self.form, Form::Large(Large::Row(_)))
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        match &self.form {
            Form::Small(e) => e.len(),
            Form::Large(Large::Big(m)) => m.len(),
            Form::Large(Large::Row(r)) => r.keys.len(),
        }
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether one more key would grow it: `len() == capacity()`, its form looked at once, as
    /// `set` asks of each new key (FEEDBACK109.md, Q-1705; branch feedback107-109): what
    /// `--max-memory` is asked about first.
    #[inline(always)]
    pub fn is_full(&self) -> bool {
        match &self.form {
            Form::Small(e) => e.len() == e.capacity(),
            Form::Large(Large::Big(m)) => m.len() == m.capacity(),
            // Of `ROW_MOST` keys at the most, it grows to less than the limit asks about.
            Form::Large(Large::Row(_)) => false,
        }
    }

    /// The entries it has room for without growing (`IndexMap::capacity` past `SMALL_MAP`).
    #[inline(always)]
    pub fn capacity(&self) -> usize {
        match &self.form {
            Form::Small(e) => e.capacity(),
            Form::Large(Large::Big(m)) => m.capacity(),
            Form::Large(Large::Row(r)) => r.keys.len(),
        }
    }

    /// Where `k` is: in a list, by its keys in order, with no hash (`Key::is`); in a table, one
    /// call away (`big_index_of`), so that a caller of either keeps no frame of its own for it.
    #[inline(always)]
    pub fn get_index_of<Q: KeyArg + ?Sized>(&self, k: &Q) -> Option<usize> {
        let k = k.key_str();
        match &self.form {
            Form::Small(e) => small_at(e, k),
            Form::Large(Large::Big(m)) => big_index_of(m, k),
            Form::Large(Large::Row(r)) => row_index_of(r, k),
        }
    }

    /// `get_index_of`, each form's search a call of its own, so that the caller saves nothing
    /// before it knows which: `map_count`'s (src/jitloop.rs), where a table's search behind the
    /// list's in line cost 20 instructions a count (FEEDBACK109.md, Q-1705; branch
    /// feedback107-109).
    #[inline(always)]
    pub fn index_of_apart(&self, k: &str) -> Option<usize> {
        match &self.form {
            Form::Small(e) => small_index_of(e, k),
            Form::Large(Large::Big(m)) => big_index_of(m, k),
            Form::Large(Large::Row(r)) => row_index_of(r, k),
        }
    }

    /// The place of `k`'s value, to read and write there, its form looked at once and each form's
    /// search a call of its own (as `index_of_apart`): a count's (`map_count` in src/jitloop.rs,
    /// `in_place_counted` in src/interp.rs) where the map is no one else's. Through its index, its
    /// form was looked at three times and a 1,000-key histogram took 5 instructions a count more
    /// (FEEDBACK109.md, Q-1705's review; branch feedback107-109). A change, as `get_mut`.
    #[inline(always)]
    pub fn slot_apart(&mut self, k: &str) -> Option<&mut Value> {
        match self.changed() {
            Form::Small(e) => small_slot(e, k),
            Form::Large(Large::Big(m)) => big_slot(m, k),
            Form::Large(Large::Row(r)) => row_slot(r, k),
        }
    }

    #[inline(always)]
    pub fn get<Q: KeyArg + ?Sized>(&self, k: &Q) -> Option<&Value> {
        let k = k.key_str();
        match &self.form {
            Form::Small(e) => small_at(e, k).map(|i| &e[i].1),
            Form::Large(Large::Big(m)) => big_get(m, k),
            // In line too: a field read of a row by a call took 13 instructions more.
            Form::Large(Large::Row(r)) => r.keys.at(k).map(|i| &r.vals()[i]),
        }
    }

    #[inline(always)]
    pub fn contains_key<Q: KeyArg + ?Sized>(&self, k: &Q) -> bool {
        self.get_index_of(k).is_some()
    }

    #[inline]
    pub fn get_mut<Q: KeyArg + ?Sized>(&mut self, k: &Q) -> Option<&mut Value> {
        let k = k.key_str();
        match self.changed() {
            Form::Small(e) => small_at(e, k).map(|i| &mut e[i].1),
            Form::Large(Large::Big(m)) => m.get_mut(k),
            Form::Large(Large::Row(r)) => row_slot(r, k),
        }
    }

    #[inline(always)]
    pub fn get_index(&self, i: usize) -> Option<(&Key, &Value)> {
        match &self.form {
            Form::Small(e) => e.get(i).map(|(k, v)| (k, v)),
            Form::Large(Large::Big(m)) => m.get_index(i),
            Form::Large(Large::Row(r)) => r.keys.keys.get(i).map(|k| (k, &r.vals()[i])),
        }
    }

    #[inline]
    pub fn get_index_mut(&mut self, i: usize) -> Option<(&Key, &mut Value)> {
        match self.changed() {
            Form::Small(e) => e.get_mut(i).map(|(k, v)| (&*k, v)),
            Form::Large(Large::Big(m)) => m.get_index_mut(i),
            Form::Large(Large::Row(r)) => {
                // SAFETY: as `Row::vals_mut`; its keys, which are not written, borrowed beside.
                let vals = unsafe { std::slice::from_raw_parts_mut(r.vals.as_ptr(), r.keys.len()) };
                r.keys.keys.get(i).zip(vals.get_mut(i))
            }
        }
    }

    /// The value at `i`, which is there (`Entry`).
    #[inline]
    fn value_at_mut(&mut self, i: usize) -> &mut Value {
        match self.changed() {
            Form::Small(e) => &mut e[i].1,
            Form::Large(Large::Big(m)) => &mut m[i],
            Form::Large(Large::Row(r)) => &mut r.vals_mut()[i],
        }
    }

    /// Takes `k` out, those after it moved up one: the order kept.
    #[inline]
    pub fn shift_remove<Q: KeyArg + ?Sized>(&mut self, k: &Q) -> Option<Value> {
        self.shift_remove_entry(k).map(|(_, v)| v)
    }

    #[inline]
    pub fn shift_remove_entry<Q: KeyArg + ?Sized>(&mut self, k: &Q) -> Option<(Key, Value)> {
        let k = k.key_str();
        match self.own_keys() {
            Form::Small(e) => small_at(e, k).map(|i| e.remove(i)),
            Form::Large(Large::Big(m)) => m.shift_remove_entry(k),
            Form::Large(Large::Row(_)) => None,
        }
    }

    /// Takes `k` out, the last entry put in its place.
    #[inline]
    pub fn swap_remove<Q: KeyArg + ?Sized>(&mut self, k: &Q) -> Option<Value> {
        self.swap_remove_entry(k).map(|(_, v)| v)
    }

    #[inline]
    pub fn swap_remove_entry<Q: KeyArg + ?Sized>(&mut self, k: &Q) -> Option<(Key, Value)> {
        let k = k.key_str();
        match self.own_keys() {
            Form::Small(e) => small_at(e, k).map(|i| e.swap_remove(i)),
            Form::Large(Large::Big(m)) => m.swap_remove_entry(k),
            Form::Large(Large::Row(_)) => None,
        }
    }

    #[inline]
    pub fn first(&self) -> Option<(&Key, &Value)> {
        self.get_index(0)
    }

    #[inline]
    pub fn iter_mut(&mut self) -> IterMut<'_> {
        match self.changed() {
            Form::Small(e) => IterMut::Small(e.iter_mut()),
            Form::Large(Large::Big(m)) => IterMut::Wide(Wide::Big(m.iter_mut())),
            Form::Large(Large::Row(r)) => {
                // SAFETY: as `Row::vals_mut`; its keys, which are not written, borrowed beside.
                let vals = unsafe { std::slice::from_raw_parts_mut(r.vals.as_ptr(), r.keys.len()) };
                IterMut::Wide(Wide::Row(r.keys.keys.iter().zip(vals)))
            }
        }
    }

    /// The last entry, taken out.
    #[inline]
    pub fn pop(&mut self) -> Option<(Key, Value)> {
        match self.own_keys() {
            Form::Small(e) => e.pop(),
            Form::Large(Large::Big(m)) => m.pop(),
            Form::Large(Large::Row(_)) => None,
        }
    }

    /// `insert`, and where the key is.
    #[inline]
    pub fn insert_full(&mut self, k: Key, v: Value) -> (usize, Option<Value>) {
        if let Some(i) = self.get_index_of(&k) {
            return (i, self.insert(k, v));
        }
        let i = self.len();
        self.insert(k, v);
        (i, None)
    }

    #[inline(always)]
    pub fn iter(&self) -> Iter<'_> {
        match &self.form {
            Form::Small(e) => Iter::Small(e.iter()),
            Form::Large(Large::Big(m)) => Iter::Wide(Wide::Big(m.iter())),
            Form::Large(Large::Row(r)) => Iter::Wide(Wide::Row(r.iter())),
        }
    }

    #[inline(always)]
    pub fn keys(&self) -> Keys<'_> {
        match &self.form {
            Form::Small(e) => Keys::Small(e.iter()),
            Form::Large(Large::Big(m)) => Keys::Wide(Wide::Big(m.keys())),
            Form::Large(Large::Row(r)) => Keys::Wide(Wide::Row(r.keys.keys.iter())),
        }
    }

    #[inline(always)]
    pub fn values(&self) -> Values<'_> {
        match &self.form {
            Form::Small(e) => Values::Small(e.iter()),
            Form::Large(Large::Big(m)) => Values::Wide(Wide::Big(m.values())),
            Form::Large(Large::Row(r)) => Values::Wide(Wide::Row(r.vals().iter())),
        }
    }

    #[inline]
    pub fn values_mut(&mut self) -> ValuesMut<'_> {
        self.changed().values_mut()
    }

    /// The `IndexMap` a list of `SMALL_MAP` entries becomes at one more, with the room one grown
    /// entry by entry had (`BIG_FIRST`).
    #[cold]
    #[inline(never)]
    fn grow_big(&mut self) {
        if let Form::Small(e) = &mut self.form {
            let mut m = IndexMap::with_capacity(BIG_FIRST.max(e.len() + 1));
            m.extend(e.drain(..));
            self.form = Form::Large(Large::Big(Box::new(m)));
        }
    }

    /// `k` and `v` put in a list that is full: grown to twice its room (at least 4, at most
    /// `SMALL_MAP`), or made an `IndexMap` past `SMALL_MAP`. `k` is not in it.
    #[cold]
    #[inline(never)]
    fn insert_growing(&mut self, k: Key, v: Value) {
        if let Form::Small(e) = &mut self.form {
            if e.len() < SMALL_MAP {
                let to = e.capacity().saturating_mul(2).clamp(4, SMALL_MAP);
                e.reserve_exact(to - e.len());
                e.push((k, v));
                return;
            }
        }
        self.grow_big();
        if let Form::Large(Large::Big(m)) = &mut self.form {
            m.insert(k, v);
        }
    }

    /// The same keys and values, marked as made by the record type `mark` (`made_as`).
    #[inline(always)]
    pub fn made(mut self, mark: u64) -> Map {
        self.mark = (self.mark & NESTS) | mark;
        self
    }

    /// `made`, where the map is (FEEDBACK114.md, the `table` layer: a row the database gave is
    /// marked as its record without a new map; branch feedback114-table).
    #[inline(always)]
    pub fn mark_made(&mut self, mark: u64) {
        self.mark = (self.mark & NESTS) | mark;
    }

    /// `IndexMap::insert`, which clears the record mark (a change) and notes a list or map put in
    /// (`NESTS`). In place of the `DerefMut` one, which would take any value for one.
    #[inline(always)]
    pub fn insert(&mut self, k: Key, v: Value) -> Option<Value> {
        // The commonest, a plain value into a map no type made: nothing to note.
        if self.mark != 0 || list_or_map(&v) {
            self.mark = (self.mark & NESTS) | if list_or_map(&v) { NESTS } else { 0 };
        }
        match &mut self.form {
            Form::Small(e) => {
                if let Some(i) = small_at(e, k.as_str()) {
                    return Some(std::mem::replace(&mut e[i].1, v));
                }
                if e.len() == e.capacity() {
                    self.insert_growing(k, v);
                    return None;
                }
                e.push((k, v));
                None
            }
            Form::Large(Large::Big(m)) => m.insert(k, v),
            Form::Large(Large::Row(_)) => self.insert_row(k, v),
        }
    }

    /// `insert` into a row: in its place, or with keys of its own from then on. A call, as
    /// `insert` is written into each of its callers (FEEDBACK140.md, Q-1706; branch shared-keys).
    #[inline(never)]
    fn insert_row(&mut self, k: Key, v: Value) -> Option<Value> {
        if let Form::Large(Large::Row(r)) = &mut self.form {
            if let Some(i) = r.keys.at(k.as_str()) {
                return Some(std::mem::replace(&mut r.vals_mut()[i], v));
            }
        }
        self.unshare(1);
        match &mut self.form {
            Form::Small(e) => e.push((k, v)),
            Form::Large(Large::Big(m)) => {
                m.insert(k, v);
            }
            Form::Large(Large::Row(_)) => {}
        }
        None
    }

    /// The record type that made it (its `TypeDef::id`), if one did and it is as that made it;
    /// else 0.
    #[inline(always)]
    pub fn made_as(&self) -> u64 {
        self.mark & !NESTS
    }

    /// Its keys and values, taken out, its own `Drop` left with nothing to do.
    #[inline(always)]
    fn into_form(mut self) -> Form {
        std::mem::take(&mut self.form)
    }

}

/// Where `k` is in a map's list of entries: a plain loop, written into its caller (through
/// `Iterator::find` the search was a call, 15 instructions a field read more; FEEDBACK109.md,
/// Q-1705; branch feedback107-109).
#[inline(always)]
fn small_at(e: &[(Key, Value)], k: &str) -> Option<usize> {
    let mut i = 0;
    while i < e.len() {
        if e[i].0.is(k) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// `small_at`, out of line (`Map::index_of_apart`): given the `Vec` where the map is, and the key
/// where its caller had it, so that neither form's call moves them.
#[inline(never)]
#[allow(clippy::ptr_arg)]
fn small_index_of(e: &Vec<(Key, Value)>, k: &str) -> Option<usize> {
    small_at(e, k)
}

/// `small_at`'s value, to change, out of line (`Map::slot_apart`).
#[inline(never)]
#[allow(clippy::ptr_arg)]
fn small_slot<'a>(e: &'a mut Vec<(Key, Value)>, k: &str) -> Option<&'a mut Value> {
    small_at(e, k).map(|i| &mut e[i].1)
}

/// `IndexMap::get_mut`, out of line (`Map::slot_apart`).
#[inline(never)]
fn big_slot<'a>(m: &'a mut IndexMap<Key, Value>, k: &str) -> Option<&'a mut Value> {
    m.get_mut(k)
}

/// `IndexMap::get_index_of`, out of line (`Map::get_index_of`).
#[inline(never)]
fn big_index_of(m: &IndexMap<Key, Value>, k: &str) -> Option<usize> {
    m.get_index_of(k)
}

/// Where a row has `k`, out of line, as a table's (`Map::get_index_of`; FEEDBACK140.md, Q-1706;
/// branch shared-keys).
#[inline(never)]
fn row_index_of(r: &Row, k: &str) -> Option<usize> {
    r.keys.at(k)
}

/// What a row has at `k`, to change, out of line (`Map::slot_apart`).
#[inline(never)]
fn row_slot<'a>(r: &'a mut Row, k: &str) -> Option<&'a mut Value> {
    r.keys.at(k).map(|i| &mut r.vals_mut()[i])
}

/// `IndexMap::get`, out of line (`Map::get`).
#[inline(never)]
fn big_get<'a>(m: &'a IndexMap<Key, Value>, k: &str) -> Option<&'a Value> {
    m.get(k)
}

impl Form {
    /// Its values, to change or take out (`Map::values_mut`, and as a map is freed).
    #[inline(always)]
    fn values_mut(&mut self) -> ValuesMut<'_> {
        match self {
            Form::Small(e) => ValuesMut::Small(e.iter_mut()),
            Form::Large(Large::Big(m)) => ValuesMut::Wide(Wide::Big(m.values_mut())),
            Form::Large(Large::Row(r)) => ValuesMut::Wide(Wide::Row(r.vals_mut().iter_mut())),
        }
    }
}

impl std::ops::Index<usize> for Map {
    type Output = Value;
    /// The value at `i`, as `IndexMap`'s `m[i]`.
    #[inline(always)]
    fn index(&self, i: usize) -> &Value {
        match &self.form {
            Form::Small(e) => &e[i].1,
            Form::Large(Large::Big(m)) => &m[i],
            Form::Large(Large::Row(r)) => &r.vals()[i],
        }
    }
}

impl std::ops::IndexMut<usize> for Map {
    #[inline(always)]
    fn index_mut(&mut self, i: usize) -> &mut Value {
        self.value_at_mut(i)
    }
}

impl std::ops::Deref for Items {
    type Target = Vec<Value>;
    #[inline(always)]
    fn deref(&self) -> &Vec<Value> {
        &self.0
    }
}

impl std::ops::DerefMut for Items {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        &mut self.0
    }
}

impl From<Vec<Value>> for Items {
    #[inline(always)]
    fn from(v: Vec<Value>) -> Items {
        Items(v)
    }
}

impl From<IndexMap<Key, Value>> for Map {
    /// One of up to `SMALL_MAP` entries made a list (FEEDBACK109.md, Q-1705; branch
    /// feedback107-109).
    #[inline]
    fn from(map: IndexMap<Key, Value>) -> Map {
        if map.len() <= SMALL_MAP {
            return Map { form: Form::Small(map.into_iter().collect()), mark: NESTS };
        }
        Map { form: Form::Large(Large::Big(Box::new(map))), mark: NESTS }
    }
}

impl<const N: usize> From<[(Key, Value); N]> for Map {
    fn from(a: [(Key, Value); N]) -> Map {
        let mark = if a.iter().any(|(_, v)| list_or_map(v)) { NESTS } else { 0 };
        let mut m = Map::with_capacity(N);
        for (k, v) in a {
            m.insert(k, v);
        }
        m.mark = mark;
        m
    }
}

impl FromIterator<(Key, Value)> for Map {
    /// As `IndexMap::from_iter`: a key given twice where it came first, with its last value; one
    /// that says it has more than `SMALL_MAP` made as `IndexMap` makes one, the room it says.
    #[inline]
    fn from_iter<I: IntoIterator<Item = (Key, Value)>>(it: I) -> Map {
        let it = it.into_iter();
        let mut nests = false;
        if it.size_hint().0 > SMALL_MAP {
            let map = IndexMap::from_iter(it.inspect(|(_, v)| nests |= list_or_map(v)));
            return Map { form: Form::Large(Large::Big(Box::new(map))), mark: if nests { NESTS } else { 0 } };
        }
        let mut m = Map::with_capacity(it.size_hint().0);
        for (k, v) in it {
            nests |= list_or_map(&v);
            m.insert(k, v);
        }
        m.mark = if nests { NESTS } else { 0 };
        m
    }
}

impl Extend<(Key, Value)> for Map {
    #[inline]
    fn extend<I: IntoIterator<Item = (Key, Value)>>(&mut self, it: I) {
        self.mark = NESTS;
        match &mut self.form {
            Form::Large(Large::Big(m)) => m.extend(it),
            Form::Small(_) | Form::Large(Large::Row(_)) => {
                // One by one, a list until the entry past `SMALL_MAP` keys arrives (a key given
                // many times is one), and what is left then given to the table, which takes room
                // for it as its own `extend` does (FEEDBACK109.md, Q-1705's review; branch
                // feedback107-109).
                let mut it = it.into_iter();
                while let Some((k, v)) = it.next() {
                    self.insert(k, v);
                    if let Form::Large(Large::Big(m)) = &mut self.form {
                        m.extend(it);
                        break;
                    }
                }
                self.mark = NESTS;
            }
        }
    }
}

impl IntoIterator for Map {
    type Item = (Key, Value);
    type IntoIter = IntoIter;
    #[inline]
    fn into_iter(self) -> IntoIter {
        match self.into_form() {
            Form::Small(e) => IntoIter::Small(e.into_iter()),
            Form::Large(Large::Big(m)) => IntoIter::Wide(m.into_iter()),
            Form::Large(Large::Row(r)) => {
                let (keys, vals) = r.into_parts();
                IntoIter::Small(keys.keys.iter().cloned().zip(vals).collect::<Vec<_>>().into_iter())
            }
        }
    }
}

impl<'a> IntoIterator for &'a mut Map {
    type Item = (&'a Key, &'a mut Value);
    type IntoIter = IterMut<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl<'a> IntoIterator for &'a Items {
    type Item = &'a Value;
    type IntoIter = std::slice::Iter<'a, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a Map {
    type Item = (&'a Key, &'a Value);
    type IntoIter = Iter<'a>;
    #[inline(always)]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Drop for Items {
    /// Each item dropped where it is, in the drop glue's loop: numbers and the like pass; text and
    /// maps go by the glue's own step (a map's `Drop` looks after what it holds, `NESTS`); a list,
    /// function, error value or answer by `drop_value_at`, apart, which takes one that goes on down
    /// apart in a loop. Empty when `free_owned` took it apart. With the whole look in line every
    /// list paid ~20 instructions more; with a look at the count before the glue's step, ~5 an
    /// item (FEEDBACK49.md, Q-592; branch feedback86-89).
    #[inline(always)]
    fn drop(&mut self) {
        let n = self.0.len();
        // SAFETY: the length is set to 0 first, so each item is dropped exactly once, here, and
        // none after (`Vec`'s own drop frees the room alone). Dropping a value does not panic.
        unsafe {
            self.0.set_len(0);
            let at = self.0.as_mut_ptr();
            for i in 0..n {
                let x = at.add(i);
                match &*x {
                    Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Builtin(..) => {}
                    Value::Str(_) | Value::Html(_) | Value::Css(_) | Value::Map(_) => std::ptr::drop_in_place(x),
                    _ => drop_value_out(x),
                }
            }
        }
    }
}

/// `drop_value_at`, apart: what may go on down (`Items::drop`).
///
/// # Safety
/// As `drop_value_at`.
#[inline(never)]
unsafe fn drop_value_out(x: *mut Value) {
    drop_value_at(x)
}


/// Whether `v` is a list, map, error value, function or answer it alone holds: freeing it could
/// go on down, so it is taken apart in a loop (`free_owned`).
#[inline(always)]
fn owns(v: &Value) -> bool {
    match v {
        Value::List(a) => Arc::strong_count(a) == 1,
        Value::Map(a) => Arc::strong_count(a) == 1,
        Value::Func(a) => Arc::strong_count(a) == 1,
        Value::Err(a, ..) => Arc::strong_count(a) == 1,
        Value::Response(a) => Arc::strong_count(a) == 1,
        _ => false,
    }
}

/// Empties `items`, the insides of a list `free_owned` took apart, each dropped in place where it
/// holds nothing to take apart or something others hold too; one it alone holds freed `depth`
/// levels down onto `later` (`free_owned`).
#[inline(always)]
fn free_in_place(items: &mut Vec<Value>, depth: u32, later: &mut Vec<Value>) {
    let n = items.len();
    // SAFETY: the length is set to 0 first, so each item is read or dropped exactly once, here,
    // and none after (`Vec`'s own drop frees the room alone). Dropping a value does not panic.
    unsafe {
        items.set_len(0);
        let at = items.as_mut_ptr();
        for i in 0..n {
            let x = at.add(i);
            match &*x {
                Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Builtin(..) => {}
                v if owns(v) => free_owned(std::ptr::read(x), depth, later),
                _ => std::ptr::drop_in_place(x),
            }
        }
    }
}

/// Whether `v` may hold other values for `free_value` to take apart.
#[inline(always)]
fn boxes(v: &Value) -> bool {
    matches!(v, Value::List(_) | Value::Map(_) | Value::Err(..) | Value::Func(_) | Value::Response(_))
}

impl Drop for Map {
    /// As a list's (`Items::drop`): only one that may hold a list or map (`NESTS`) looks at its
    /// values (`free_map_deep`); the rest left to the map's own drop.
    #[inline(always)]
    fn drop(&mut self) {
        // One that holds no list or map, the commonest (a page's rows), as before (`NESTS`).
        if self.mark & NESTS != 0 {
            free_map_deep(&mut self.form);
        }
    }
}

/// `Map::drop` of one that may hold a list or map: each value dropped as a list's items are
/// (`drop_value_at`), the rest left to the map's own drop.
#[inline(never)]
fn free_map_deep(m: &mut Form) {
    // A loop for each form, so that none asks at each value which it is (FEEDBACK140.md, Q-1706;
    // branch shared-keys).
    match m {
        Form::Small(e) => free_deep(e.iter_mut().map(|(_, v)| v)),
        Form::Large(Large::Big(m)) => free_deep(m.values_mut()),
        Form::Large(Large::Row(r)) => free_deep(r.vals_mut().iter_mut()),
    }
}

#[inline(always)]
fn free_deep<'a>(values: impl Iterator<Item = &'a mut Value>) {
    for x in values {
        if list_or_map(x) {
            // SAFETY: the value is read out once and `Nil` put in its place.
            unsafe {
                let v = std::ptr::replace(x, Value::Nil);
                let mut v = std::mem::ManuallyDrop::new(v);
                drop_value_at(&mut *v);
            }
        }
    }
}

/// Drops the value at `x`, which no one reads again, as the drop glue does: numbers and the like
/// hold nothing; a list or map is let go of with the glue's one atomic step (`Arc::into_inner`),
/// and when that was the last hold, freed by its own `Drop` if what it holds goes no further than
/// one level (`deep_inner`), else taken apart in a loop (`free_list_owned`, `free_map_owned`); the
/// rest by the glue. With a look at the count first and the glue's step after, each list's item
/// paid ~5 instructions more, and a page's lists of shared rows +1.3% (FEEDBACK49.md, Q-592;
/// branch feedback86-89).
///
/// # Safety
/// `x` points to a value no one reads or drops again.
#[inline(always)]
unsafe fn drop_value_at(x: *mut Value) {
    match &*x {
        Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Builtin(..) => {}
        // Let go of with the glue's one atomic step; when that was the last hold, freed by its own
        // `Drop` unless its items go on down.
        Value::List(_) => {
            let Value::List(a) = std::ptr::read(x) else { std::hint::unreachable_unchecked() };
            if let Some(items) = Arc::into_inner(a) {
                if items.iter().any(nests) {
                    free_list_owned(items);
                }
            }
        }
        // A map that holds no list or map (`NESTS`, which no one changes while it is shared) goes
        // no further than its own `Drop`: the glue's step alone, in place.
        Value::Map(a) if a.mark & NESTS == 0 => {
            let Value::Map(a) = std::ptr::read(x) else { std::hint::unreachable_unchecked() };
            drop(a);
        }
        Value::Map(_) => {
            let Value::Map(a) = std::ptr::read(x) else { std::hint::unreachable_unchecked() };
            if let Some(m) = Arc::into_inner(a) {
                if m.values().any(nests) {
                    free_map_owned(m);
                }
            }
        }
        _ => std::ptr::drop_in_place(x),
    }
}

/// Whether `x` is a list or a map only its holder holds: what could go on down.
#[inline(always)]
fn nests(x: &Value) -> bool {
    match x {
        Value::List(a) => Arc::strong_count(a) == 1,
        Value::Map(a) => Arc::strong_count(a) == 1,
        _ => false,
    }
}

/// A list nothing else holds, whose items go on down, taken apart in a loop (`free_owned`).
#[cold]
#[inline(never)]
fn free_list_owned(items: Items) {
    let items = std::mem::ManuallyDrop::new(items);
    // SAFETY: `items` is never dropped, so its `Vec` is moved out once.
    let mut inner: Vec<Value> = unsafe { std::ptr::read(&items.0) };
    let mut later: Vec<Value> = Vec::new();
    free_in_place(&mut inner, 1, &mut later);
    drop(inner);
    while let Some(v) = later.pop() {
        free_value(v, 0, &mut later);
    }
}

/// A map nothing else holds, whose values go on down, taken apart in a loop (`free_owned`).
#[cold]
#[inline(never)]
fn free_map_owned(m: Map) {
    let m = std::mem::ManuallyDrop::new(m);
    // SAFETY: `m` is never dropped, so its map is moved out once.
    let mut inner: Form = unsafe { std::ptr::read(&m.form) };
    let mut later: Vec<Value> = Vec::new();
    free_map_at(&mut inner, 1, &mut later);
    drop(inner);
    while let Some(v) = later.pop() {
        free_value(v, 0, &mut later);
    }
}

/// Each value of `m` that this map alone holds and could go on down taken out and freed `depth`
/// levels down (`free_owned`).
#[inline(always)]
fn free_map_at(m: &mut Form, depth: u32, later: &mut Vec<Value>) {
    for x in m.values_mut() {
        if owns(x) {
            free_owned(std::mem::replace(x, Value::Nil), depth, later);
        }
    }
}

/// How many levels `free_value` goes down by plain calls; deeper, what is left goes on a list.
/// A level takes a frame of under 200 bytes in a release build (a few KB in a debug one): little
/// enough for a `parallel` call's 512 KB stack, wherever on it a value is let go of.
const FREE_DEEP: u32 = 32;

/// Frees `items`, the insides of a list, map or scope that was let go of, and each container in
/// them that this was the last hold on, without recursion past `FREE_DEEP`.
#[inline(never)]
fn free_items(items: impl Iterator<Item = Value>) {
    let mut later: Vec<Value> = Vec::new();
    for v in items {
        free_at(v, 0, &mut later);
    }
    while let Some(v) = later.pop() {
        free_value(v, 0, &mut later);
    }
}

/// `free_value` of what may hold others, the rest dropped in place: a list of 100 numbers paid a
/// call for each, +40% on a function keeping one (Q-955's cases).
#[inline(always)]
fn free_at(v: Value, depth: u32, later: &mut Vec<Value>) {
    if boxes(&v) {
        free_value(v, depth, later);
    } else {
        drop(v);
    }
}

/// Lets go of `v`, `depth` levels into what is being freed: a list, map, error value, function or
/// answer it was the last hold on taken apart here (each emptied before it is dropped, so its own
/// `Drop` has nothing to do), its insides freed one level down, or put on `later` past `FREE_DEEP`.
/// Holds the same three atomic steps as the drop glue (`Arc::into_inner`). One something else
/// holds too (a page's rows shared with a global list) let go of in line, as the glue does, with no
/// call: Fortunes' 13 shared rows paid one each.
#[inline(always)]
fn free_value(v: Value, depth: u32, later: &mut Vec<Value>) {
    let shared = match &v {
        Value::List(a) => Arc::strong_count(a) != 1,
        Value::Map(a) => Arc::strong_count(a) != 1,
        Value::Func(a) => Arc::strong_count(a) != 1,
        Value::Err(a, ..) => Arc::strong_count(a) != 1,
        _ => false,
    };
    if shared {
        // Another may let go of its hold meanwhile: this one is then the last, and its `Drop`
        // frees it, one level down, as above.
        drop(v);
    } else {
        free_owned(v, depth, later);
    }
}

/// `free_value` of one it may be the last hold on.
#[inline(never)]
fn free_owned(v: Value, depth: u32, later: &mut Vec<Value>) {
    match v {
        Value::List(a) => {
            if let Some(items) = Arc::into_inner(a) {
                // Its items taken out whole, so that its own `Drop` does not look at them again.
                let items = std::mem::ManuallyDrop::new(items);
                // SAFETY: `items` is never dropped, so its `Vec` is moved out once.
                let mut inner: Vec<Value> = unsafe { std::ptr::read(&items.0) };
                if depth >= FREE_DEEP {
                    later.append(&mut inner);
                } else {
                    free_in_place(&mut inner, depth + 1, later);
                }
            }
        }
        Value::Map(a) => {
            if let Some(fields) = Arc::into_inner(a) {
                // As a list's: its own `Drop` passed by.
                let fields = std::mem::ManuallyDrop::new(fields);
                // SAFETY: `fields` is never dropped, so its map is moved out once.
                let mut inner: Form = unsafe { std::ptr::read(&fields.form) };
                if depth >= FREE_DEEP {
                    later.extend(inner.values_mut().filter(|x| owns(x)).map(|x| std::mem::replace(x, Value::Nil)));
                } else {
                    free_map_at(&mut inner, depth + 1, later);
                }
            }
        }
        Value::Err(x, ..) => {
            if let Some(x) = Arc::into_inner(x) {
                free_deeper(x.into_value(), depth, later);
            }
        }
        Value::Func(c) => {
            if let Some(c) = Arc::into_inner(c) {
                if let Some(s) = Arc::into_inner(c.env) {
                    s.free_into(depth, later);
                }
            }
        }
        Value::Response(r) => {
            if let Some(mut r) = Arc::into_inner(r) {
                match &mut r.body {
                    Body::Value(x) | Body::Stream { f: x, .. } => free_deeper(std::mem::replace(x, Value::Nil), depth, later),
                    Body::Bytes(_) => {}
                }
            }
        }
        _ => {}
    }
}

/// `free_value` of one value one level down, or on `later` past `FREE_DEEP`.
#[inline(always)]
fn free_deeper(x: Value, depth: u32, later: &mut Vec<Value>) {
    if depth >= FREE_DEEP {
        later.push(x);
    } else {
        free_at(x, depth + 1, later);
    }
}

/// Where an error value was made, for the log: a file and a line in four bytes, which fit
/// beside its flag, so that no other value grows for it. Files go by a number, from the table
/// below; a program of more than `FILE_BITS` worth loses the file, and past `LINE_BITS` the
/// line (FEEDBACK21.md, Q-174; branch feedback20-fixes).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Place(u32);

const LINE_BITS: u32 = 20;
const FILE_BITS: u32 = 32 - LINE_BITS;
static PLACE_FILES: std::sync::Mutex<Vec<Arc<str>>> = std::sync::Mutex::new(Vec::new());

impl Place {
    pub const NONE: Place = Place(0);

    pub fn new(file: Option<&Arc<str>>, line: u32) -> Place {
        let line = if line < 1 << LINE_BITS { line } else { 0 };
        let file = file.map_or(0, |f| {
            let mut all = PLACE_FILES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let at = all.iter().position(|x| x == f).unwrap_or_else(|| {
                all.push(f.clone());
                all.len() - 1
            });
            if at + 1 < 1 << FILE_BITS { at as u32 + 1 } else { 0 }
        });
        Place(file << LINE_BITS | line)
    }

    /// Its file, as the program gave it, and its line (0 for none): for a message that names the
    /// file relative to the program's folder (interp.rs `place_said`; FEEDBACK108.md, slice G's
    /// review; branch feedback107-109).
    pub fn file_line(self) -> (Option<Arc<str>>, u32) {
        let (file, line) = ((self.0 >> LINE_BITS) as usize, self.0 & ((1 << LINE_BITS) - 1));
        let name = file.checked_sub(1).and_then(|i| PLACE_FILES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(i).cloned());
        (name, line)
    }

    /// `text`, after where it was made.
    pub fn before(self, text: &str) -> String {
        match self.to_string().as_str() {
            "" => text.to_string(),
            at => format!("{}: {}", at, text),
        }
    }
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (file, line) = ((self.0 >> LINE_BITS) as usize, self.0 & ((1 << LINE_BITS) - 1));
        let name = file.checked_sub(1).and_then(|i| PLACE_FILES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(i).cloned());
        match (name, line) {
            (Some(n), 0) => write!(f, "{}", crate::error::shown_path(&n)),
            (Some(n), l) => write!(f, "{}:{}", crate::error::shown_path(&n), l),
            (None, 0) => Ok(()),
            (None, l) => write!(f, "line {}", l),
        }
    }
}

pub struct Closure {
    pub def: Arc<FnDef>,
    pub env: Env,
}

#[derive(Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

#[derive(Clone)]
pub enum Body {
    Value(Value),
    Bytes(Vec<u8>),
    /// Sent as the function makes it (`stream`, `events`: src/stream.rs).
    Stream { f: Value, events: bool },
}

impl Drop for Body {
    /// What it holds freed as an error value's is (`Inner`), without recursion however many
    /// answers nest one in another (`r = respond(200, r)` in a loop; found in review of
    /// FEEDBACK49.md's Q-592; branch feedback86-89).
    #[inline]
    fn drop(&mut self) {
        if let Body::Value(v) | Body::Stream { f: v, .. } = self {
            if boxes(v) {
                free_body(v);
            }
        }
    }
}

/// `Body::drop` of a value that may hold others, apart from every answer's drop.
#[cold]
#[inline(never)]
fn free_body(v: &mut Value) {
    free_items(std::iter::once(std::mem::replace(v, Value::Nil)));
}

impl Value {
    pub fn str(s: impl AsRef<str>) -> Value {
        Value::Str(ThinStr::new(s.as_ref()))
    }

    pub fn list(items: Vec<Value>) -> Value {
        Value::List(Arc::new(Items(items)))
    }

    pub fn map(m: Map) -> Value {
        Value::Map(Arc::new(m))
    }

    pub fn html(s: impl AsRef<str>) -> Value {
        Value::Html(ThinStr::new(s.as_ref()))
    }

    /// Trusted CSS as plain text, its text shared; any other value as it is (FEEDBACK79.md,
    /// Q-1250; branch feedback72-81).
    #[inline]
    pub fn plain(self) -> Value {
        match self {
            Value::Css(s) => Value::Str(s),
            v => v,
        }
    }

    /// `v` with every trusted CSS in it, however deep, plain text: what enters or leaves a
    /// script's world (`run_script`). None where it holds none: shared, not copied (FEEDBACK79.md,
    /// Q-1250; branch feedback72-81). Deep values on a new piece of stack (`deeper`), as
    /// `marks_in` reads them.
    #[inline(always)]
    pub fn plain_deep(v: &Value) -> Option<Value> {
        if matches!(v, Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_) | Value::Str(_) | Value::Html(_)) {
            return None;
        }
        plain_at(v, 0)
    }

    pub fn err(v: Value) -> Value {
        Value::Err(Arc::new(Inner(v)), false, Place::NONE)
    }

    /// An error the program means a visitor to read.
    pub fn own_err(v: Value) -> Value {
        Value::Err(Arc::new(Inner(v)), true, Place::NONE)
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "null",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Dec(_) => "dec",
            // A `str` to the program (FEEDBACK79.md, Q-1250; branch feedback72-81).
            Value::Str(_) | Value::Css(_) => "str",
            Value::List(_) => "list",
            Value::Map(_) => "map",
            Value::Func(_) | Value::Builtin(..) => "fn",
            Value::Html(_) => "html",
            Value::Response(_) => "response",
            Value::Err(..) => "error",
        }
    }

    pub fn truthy(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false) | Value::Err(..))
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(n) => Some(*n as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// Text form used by string interpolation and `str()`. An error the program
    /// did not write stays hidden in it, on a server (see `hiding`).
    pub fn display(&self) -> String {
        match self {
            Value::Str(s) | Value::Css(s) => s.to_string(),
            Value::Html(h) => h.to_string(),
            Value::Dec(d) => d.to_string(),
            _ => self.repr(),
        }
    }

    /// `display`, written through a `Held` text: a list's or a map's (or an error's) text, which
    /// can be far longer than what it holds, stops at `--max-memory` as it is written, and is not
    /// made past it (FEEDBACK71.md, Q-977, the review's bounded writer: counted before it was
    /// written, a list of 1.4 million zeros was taken for 16.7 times its text and refused under
    /// 64 MB, and floats such as 1e308, 309 bytes each, for 48; branch security). Anything else's
    /// text is no longer than itself.
    pub fn display_held(&self) -> Result<String, crate::httpd::OverMemory> {
        match self {
            Value::List(_) | Value::Map(_) | Value::Err(..) => {
                let mut out = Held::new();
                self.repr_at(&mut out, 0);
                out.into_text()
            }
            _ => Ok(self.display()),
        }
    }

    /// `display`, appended to `out`, with no text of its own made first: a template's part, a
    /// `join`'s item.
    pub fn display_into<O: Text>(&self, out: &mut O) {
        match self {
            Value::Str(s) | Value::Html(s) | Value::Css(s) => out.push_str(s),
            Value::Dec(d) => out.push_str(&d.to_string()),
            _ => self.repr_at(out, 0),
        }
    }

    /// `key_text`, held as `display_held` is: a list as a map's key is its text.
    pub fn key_text_held(&self) -> Result<String, crate::httpd::OverMemory> {
        match self {
            Value::Dec(d) => Ok(d.normalized().to_string()),
            _ => self.display_held(),
        }
    }

    /// The text of a map key made from this value (`set`, `get`,
    /// `group_by`): its display, with a decimal's zeros at the end left
    /// out, so 12.5 and 12.50 are one key.
    pub fn key_text(&self) -> String {
        match self {
            Value::Dec(d) => d.normalized().to_string(),
            _ => self.display(),
        }
    }

    /// Source-like form used by the REPL and error messages.
    pub fn repr(&self) -> String {
        let mut out = String::new();
        self.repr_into(&mut out);
        out
    }

    /// The start of `repr`: its first `most` bytes or a few more, and no more written, for a
    /// message that shows where a value begins. `repr` itself wrote the whole value first, 183
    /// MB for a list of 3,000,000 texts of which 40 characters were shown (FEEDBACK114.md,
    /// Q-1819; branch feedback114-q1818).
    pub fn repr_start(&self, most: usize) -> String {
        let mut out = Brief { s: String::new(), most };
        self.repr_at(&mut out, 0);
        out.s
    }

    /// `repr`, written into `out`. A value nests as deeply as code may
    /// (`parser::MAX_NESTING`), and `str` of it runs on the caller's stack,
    /// so each level takes little: lists, maps and errors here, the rest
    /// (and their formatting's locals) in `scalar_repr`.
    fn repr_into(&self, out: &mut String) {
        self.repr_at(out, 0)
    }

    /// `repr_into`, `depth` levels down: past `DEEPEST`, `…` (FEEDBACK51.md, Q-661). Into a
    /// `Held` text too, which stops at `--max-memory`: a list stops being written once it has
    /// (FEEDBACK71.md, Q-977; branch security).
    ///
    /// From `DEEP_FROM` levels down the stack is looked at too (`repr_deep`): each level took some
    /// more of the request's 16 MB, or of the 512 KB a function of `parallel` has, where a value
    /// some 4,000 deep stopped the server, a release build's too (FEEDBACK141.md, Q-2300; branch
    /// deep-text). A shallower value pays the one compare it always did.
    #[inline]
    fn repr_at<O: Text>(&self, out: &mut O, depth: usize) {
        if depth >= DEEP_FROM && matches!(self, Value::List(_) | Value::Map(_) | Value::Err(..)) {
            return self.repr_deep(out, depth);
        }
        self.repr_level(out, depth)
    }

    /// `repr_at` of a list, a map or an error `DEEP_FROM` levels down or more.
    #[inline(never)]
    fn repr_deep<O: Text>(&self, out: &mut O, depth: usize) {
        if depth > DEEPEST {
            return out.push('…');
        }
        deeper(depth, || self.repr_level(out, depth))
    }

    /// One level of `repr_at`.
    fn repr_level<O: Text>(&self, out: &mut O, depth: usize) {
        match self {
            Value::List(l) => {
                out.push('[');
                for (i, v) in l.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    v.repr_at(out, depth + 1);
                    if out.is_over() {
                        return;
                    }
                }
                out.push(']');
            }
            Value::Map(m) if m.is_empty() => out.push_str("{}"),
            Value::Map(m) => {
                out.push_str("{ ");
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    key_into(k, out);
                    v.repr_at(out, depth + 1);
                    if out.is_over() {
                        return;
                    }
                }
                out.push_str(" }");
            }
            Value::Err(e, own, at) => {
                out.push_str("err(");
                if !own && hiding() {
                    crate::server::log_hidden(e, at);
                    out.push_str("\"internal error\"");
                } else {
                    e.repr_at(out, depth + 1);
                }
                out.push(')');
            }
            other => other.scalar_repr(out),
        }
    }

    #[inline(never)]
    fn scalar_repr<O: Text>(&self, out: &mut O) {
        match self {
            Value::Nil => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Int(n) => int_into(*n, out),
            Value::Float(f) => out.push_str(&fmt_float(*f)),
            Value::Dec(d) => {
                out.push_str(&d.to_string());
                out.push('m');
            }
            // Quoted as JSON quotes it, written where it goes: a long text was copied first.
            // Trusted CSS as the `str` it is (FEEDBACK79.md, Q-1250; branch feedback72-81).
            Value::Str(s) | Value::Css(s) => quoted_into(s, out),
            Value::Func(c) => {
                out.push_str("<fn ");
                out.push_str(&c.def.name);
                out.push('>');
            }
            Value::Builtin(&(n, _)) if n.starts_with("native:") => {
                out.push_str("<rust fn ");
                out.push_str(&crate::native::display_name(n));
                out.push('>');
            }
            Value::Builtin(&(n, _)) => {
                out.push_str("<builtin ");
                out.push_str(n);
                out.push('>');
            }
            Value::Html(h) => out.push_str(h),
            Value::Response(r) => {
                out.push_str("<response ");
                int_into(r.status as i64, out);
                out.push('>');
            }
            Value::List(_) | Value::Map(_) | Value::Err(..) => self.repr_at(out, 0),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        self.to_json_at(0)
    }

    /// `to_json`, `depth` levels down: past `DEEPEST`, null (FEEDBACK51.md, Q-661).
    fn to_json_at(&self, depth: usize) -> serde_json::Value {
        use serde_json::Value as J;
        if depth > DEEPEST && matches!(self, Value::List(_) | Value::Map(_) | Value::Err(..)) {
            return J::Null;
        }
        // Each level down through `deeper` (FEEDBACK141.md, Q-2300; branch deep-text).
        let next = |x: &Value| match x {
            Value::List(_) | Value::Map(_) | Value::Err(..) => deeper(depth + 1, || x.to_json_at(depth + 1)),
            _ => x.to_json_at(depth + 1),
        };
        match self {
            Value::Nil => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Int(n) => J::from(*n),
            Value::Float(f) => serde_json::Number::from_f64(*f).map(J::Number).unwrap_or(J::Null),
            // As text, so nothing that reads it rounds it to a float.
            Value::Dec(d) => J::String(d.to_string()),
            Value::Str(s) | Value::Css(s) => J::String(s.to_string()),
            Value::Html(h) => J::String(h.to_string()),
            Value::List(l) => J::Array(l.iter().map(next).collect()),
            Value::Map(m) => J::Object(m.iter().map(|(k, v)| (k.to_string(), next(v))).collect()),
            Value::Err(e, _, _) => serde_json::json!({ "error": next(e) }),
            Value::Response(r) => serde_json::json!({ "status": r.status }),
            Value::Func(_) | Value::Builtin(..) => J::String(self.repr()),
        }
    }

    /// `json_into`, held to `max` bytes and `depth` levels as it writes: `[xs, xs]` twenty-four
    /// times over made a 100 MB text from 3.5 GB of memory, and a list nested 100,000 deep
    /// overflowed the stack and stopped the server (FEEDBACK49.md, Q-606 and Q-592; branch
    /// main). Checked while written, the text itself counted, escapes and all, and no tree
    /// made first: a walk before it cost every JSON answer a third more (found in review).
    pub fn json_into_within(&self, out: &mut Vec<u8>, max: usize, depth: usize) -> Result<(), String> {
        self.json_into_as::<false>(out, max, depth, &mut false)
    }

    /// `json_into_within`, held to `--max-memory` too as it is written: each growth of the text
    /// is compared with the limit before it is made, and a text that would pass it is not made
    /// (`bytes_room`). `json.stringify`, and the answer of a route (FEEDBACK71.md, Q-977; branch
    /// security: an answer of 200 long texts made 180 MB of JSON under a 1 MB limit, found in
    /// review). Err(None): refused at the limit, told so by the kind and not by any text.
    pub fn json_into_held(&self, out: &mut Vec<u8>, max: usize, depth: usize) -> Result<(), Option<String>> {
        let mut over = false;
        self.json_into_as::<true>(out, max, depth, &mut over).map_err(|e| (!over).then_some(e))
    }

    fn json_into_as<const ASK: bool>(&self, out: &mut Vec<u8>, max: usize, depth: usize, over: &mut bool) -> Result<(), String> {
        // Room for `n` more bytes, where the text is held: refused, the mark of the stop.
        #[inline(always)]
        fn room<const ASK: bool>(out: &mut Vec<u8>, n: usize) -> Result<(), String> {
            if ASK && !bytes_room(out, n) {
                return Err(OVER_IN_JSON.into());
            }
            Ok(())
        }
        // A scalar, held: room made for all it writes first, so its write grows nothing.
        fn scalar_held(v: &Value, out: &mut Vec<u8>) -> Result<(), String> {
            match v {
                Value::Str(s) | Value::Html(s) | Value::Css(s) => {
                    if !json_str_held(s, out) {
                        return Err(OVER_IN_JSON.into());
                    }
                }
                Value::Dec(d) => {
                    let t = d.to_string();
                    if !json_str_held(&t, out) {
                        return Err(OVER_IN_JSON.into());
                    }
                }
                // A number, a bool, null or an answer's status: never longer than this.
                other => {
                    room::<true>(out, 64)?;
                    other.json_into(out);
                }
            }
            Ok(())
        }
        // Scalars are written where they stand, and the size is looked at once a container
        // ends: what makes JSON grow past its limit is containers, shared or nested.
        fn go<const ASK: bool>(v: &Value, out: &mut Vec<u8>, max: usize, left: usize, depth: usize, budget: &mut crate::httpd::ComputeBudget) -> Result<(), String> {
            if !budget.tick() {
                return Err(crate::httpd::over_compute());
            }
            let mut inner = |x: &Value, out: &mut Vec<u8>| -> Result<(), String> {
                match x {
                    // Past 256 levels on a new piece of stack when this one runs low (`deeper`).
                    Value::List(_) | Value::Map(_) | Value::Err(..) => deeper(depth + 1 - left, || go::<ASK>(x, out, max, left - 1, depth, budget)),
                    Value::Func(_) | Value::Builtin(..) => Err(FUNCTION_IN_JSON.into()),
                    scalar if ASK => {
                        scalar_held(scalar, out)?;
                        // Each item of a held list or map too: one list of long texts is one
                        // container, and was written whole before it was looked at (found in
                        // review).
                        if out.len() > max {
                            return Err(format!("its JSON would be more than {} MiB", max >> 20));
                        }
                        Ok(())
                    }
                    scalar => {
                        scalar.json_into(out);
                        Ok(())
                    }
                }
            };
            // Where in the value a function was met, from the outside in: `items[2].f`.
            let at = |e: String, step: &dyn Fn() -> String| -> String {
                match e.strip_prefix(FUNCTION_IN_JSON) {
                    Some(rest) => format!("{}{}{}", FUNCTION_IN_JSON, step(), rest),
                    None => e,
                }
            };
            match v {
                Value::List(_) | Value::Map(_) | Value::Err(..) if left == 0 => return Err(format!("it is nested more than {} deep", depth)),
                Value::List(l) => {
                    room::<ASK>(out, 2)?;
                    out.push(b'[');
                    for (i, x) in l.iter().enumerate() {
                        if i > 0 {
                            room::<ASK>(out, 1)?;
                            out.push(b',');
                        }
                        inner(x, out).map_err(|e| at(e, &|| format!("[{}]", i)))?;
                    }
                    room::<ASK>(out, 1)?;
                    out.push(b']');
                }
                Value::Map(m) => {
                    room::<ASK>(out, 2)?;
                    out.push(b'{');
                    // Written into a loop for each form, so that no step of one asks which form it
                    // walks, nor is a call: a closure for the three was one, and a list of small
                    // maps took 6% more instructions (FEEDBACK140.md, Q-1706; branch shared-keys).
                    macro_rules! entries {
                        ($walk:expr) => {
                            for (i, (k, x)) in $walk.enumerate() {
                                if i > 0 {
                                    room::<ASK>(out, 1)?;
                                    out.push(b',');
                                }
                                if ASK {
                                    if !json_str_held(k, out) || !bytes_room(out, 1) {
                                        return Err(OVER_IN_JSON.into());
                                    }
                                } else {
                                    json_str_into(k, out);
                                }
                                out.push(b':');
                                inner(x, out).map_err(|e| at(e, &|| if fmt_key(k).starts_with('"') { format!("[{}]", fmt_key(k)) } else { format!(".{}", k) }))?;
                            }
                        };
                    }
                    match &m.form {
                        Form::Small(e) => entries!(e.iter().map(|(k, x)| (k, x))),
                        Form::Large(Large::Row(r)) => entries!(r.keys.keys.iter().zip(r.vals())),
                        Form::Large(Large::Big(m)) => entries!(m.iter()),
                    }
                    room::<ASK>(out, 1)?;
                    out.push(b'}');
                }
                Value::Err(e, _, _) => {
                    room::<ASK>(out, 10)?;
                    out.extend_from_slice(b"{\"error\":");
                    inner(e, out).map_err(|e| at(e, &|| ".error".into()))?;
                    room::<ASK>(out, 1)?;
                    out.push(b'}');
                }
                Value::Func(_) | Value::Builtin(..) => return Err(FUNCTION_IN_JSON.into()),
                scalar if ASK => scalar_held(scalar, out)?,
                scalar => scalar.json_into(out),
            }
            if out.len() > max {
                return Err(format!("its JSON would be more than {} MiB", max >> 20));
            }
            Ok(())
        }
        // A function has no JSON: it was written as its text, `"<fn f>"`, where JavaScript leaves
        // it out and Python refuses it; said, and where it is (FEEDBACK55.md, Q-792; branch
        // feedback55).
        let mut budget = crate::httpd::ComputeBudget::start();
        let r = go::<ASK>(self, out, max, depth + 1, depth, &mut budget);
        *over = ASK && matches!(&r, Err(e) if e == OVER_IN_JSON);
        r.map_err(|e| match e.strip_prefix(FUNCTION_IN_JSON) {
            Some("") => "a function cannot be written as JSON".into(),
            Some(path) => format!("`{}` is a function, which cannot be written as JSON", path.trim_start_matches('.')),
            None => e,
        })
    }

    /// `island_json(v).to_string()`, written straight into `out` with no tree made first: an
    /// island's props and state, a server fn's answer (FEEDBACK71.md, Q-977, found in review: the
    /// tree of a list of 200 long texts took 228 MB before its text was held; branch security).
    pub fn island_text(&self) -> String {
        let mut out = Vec::new();
        self.tree_json_into::<false, false>(&mut out, true, 0);
        // SAFETY: only JSON text, which is UTF-8, was written.
        unsafe { String::from_utf8_unchecked(out) }
    }

    /// Whether lists, maps and errors nest more than `limit` levels in it: told at the first
    /// place that does, so the walk goes `limit` levels down at most, whatever the value's depth
    /// (FEEDBACK114.md, Q-1818; branch feedback114-q1818).
    pub fn nests_past(&self, limit: usize) -> bool {
        self.nests_past_at(limit, 0)
    }

    fn nests_past_at(&self, limit: usize, depth: usize) -> bool {
        let below = |x: &Value| matches!(x, Value::List(_) | Value::Map(_) | Value::Err(..)) && deeper(depth + 1, || x.nests_past_at(limit, depth + 1));
        match self {
            _ if depth >= limit => matches!(self, Value::List(_) | Value::Map(_) | Value::Err(..)),
            Value::List(l) => l.iter().any(below),
            Value::Map(m) => m.values().any(below),
            Value::Err(e, _, _) => below(e),
            _ => false,
        }
    }

    /// `island_text`, written onto the end of `out` (FEEDBACK114.md, Q-1818; branch
    /// feedback114-q1818).
    pub fn island_into(&self, out: &mut Vec<u8>) {
        self.tree_json_into::<false, false>(out, true, 0);
    }

    /// `island_text`, held to `--max-memory` as it is written: `None` past it.
    pub fn island_text_held(&self) -> Option<String> {
        let mut out = Vec::new();
        if !self.island_into_held(&mut out) {
            return None;
        }
        // SAFETY: as above.
        Some(unsafe { String::from_utf8_unchecked(out) })
    }

    /// `island_text_held`, written onto the end of `out`: false past the limit.
    pub fn island_into_held(&self, out: &mut Vec<u8>) -> bool {
        self.tree_json_into::<true, false>(out, true, 0)
    }

    /// `script_json(&v.to_json())`, the JSON a `<script>` carries, written onto the end of `out`
    /// held to `--max-memory`: false, and the text left as far as it got, past it (FEEDBACK71.md,
    /// Q-977, found in review: a list of 200 long texts made 1.2 GB first; branch security).
    pub fn script_json_into(&self, out: &mut Vec<u8>) -> bool {
        self.tree_json_into::<true, true>(out, false, 0)
    }

    /// The text serde_json writes of `to_json` (`island`: of `interp::island_json`), written
    /// straight into `out`; where `HELD`, room made for each piece first (`bytes_room`), false
    /// where it was refused. `SCRIPT`: with `<`, `&`, U+2028 and U+2029 in its texts escaped, as
    /// `interp::script_json` has them. A float as serde writes it (not as `json_into` does), a
    /// decimal as text, and past `DEEPEST` null, as `to_json`; an island's own marks
    /// (`$quillo_err`, `$dec`, `$int`, `$`) and no depth limit, as `island_json`.
    fn tree_json_into<const HELD: bool, const SCRIPT: bool>(&self, out: &mut Vec<u8>, island: bool, depth: usize) -> bool {
        macro_rules! room {
            ($n:expr) => {
                if HELD && !bytes_room(out, $n) {
                    return false;
                }
            };
        }
        macro_rules! lit {
            ($b:expr) => {{
                let b: &[u8] = $b;
                room!(b.len());
                out.extend_from_slice(b);
            }};
        }
        let text = |s: &str, out: &mut Vec<u8>| json_str_as::<HELD, SCRIPT>(s, out);
        if !island && depth > DEEPEST && matches!(self, Value::List(_) | Value::Map(_) | Value::Err(..)) {
            lit!(b"null");
            return true;
        }
        match self {
            Value::Err(e, _, _) => {
                lit!(if island { b"{\"$quillo_err\":" } else { b"{\"error\":" });
                if !tree_next::<HELD, SCRIPT>(e, out, island, depth + 1) {
                    return false;
                }
                lit!(b"}");
            }
            Value::Dec(d) if island => {
                lit!(b"{\"$dec\":");
                if !text(&d.to_string(), out) {
                    return false;
                }
                lit!(b"}");
            }
            Value::Int(n) if island && n.unsigned_abs() > crate::interp::JS_SAFE => {
                lit!(b"{\"$int\":\"");
                let mut b = [0u8; 24];
                let t = {
                    use std::io::Write;
                    let mut c = std::io::Cursor::new(&mut b[..]);
                    let _ = write!(c, "{}", n);
                    c.position() as usize
                };
                lit!(&b[..t]);
                lit!(b"\"}");
            }
            Value::List(l) => {
                lit!(b"[");
                for (i, x) in l.iter().enumerate() {
                    if i > 0 {
                        lit!(b",");
                    }
                    if !tree_next::<HELD, SCRIPT>(x, out, island, depth + 1) {
                        return false;
                    }
                }
                lit!(b"]");
            }
            Value::Map(m) => match m.iter().next() {
                Some((k, x)) if island && m.len() == 1 && k.starts_with('$') => {
                    lit!(b"{\"$\":[");
                    if !text(k, out) {
                        return false;
                    }
                    lit!(b",");
                    if !tree_next::<HELD, SCRIPT>(x, out, island, depth + 1) {
                        return false;
                    }
                    lit!(b"]}");
                }
                _ => {
                    lit!(b"{");
                    for (i, (k, x)) in m.iter().enumerate() {
                        if i > 0 {
                            lit!(b",");
                        }
                        if !text(k, out) {
                            return false;
                        }
                        lit!(b":");
                        if !tree_next::<HELD, SCRIPT>(x, out, island, depth + 1) {
                            return false;
                        }
                    }
                    lit!(b"}");
                }
            },
            Value::Nil => lit!(b"null"),
            Value::Bool(b) => lit!(if *b { b"true" } else { b"false" }),
            Value::Int(n) => {
                room!(24);
                let _ = serde_json::to_writer(&mut *out, n);
            }
            Value::Float(f) => {
                room!(32);
                let _ = serde_json::to_writer(&mut *out, f);
            }
            Value::Dec(d) => return text(&d.to_string(), out),
            // Trusted CSS on an island's wire (props, state, a server fn's or a `live` answer):
            // `{"$css": text}`, which the browser makes its trusted CSS again (`untag`); the same
            // mark from a page, a store or another site is read back as plain text (`marks_in`,
            // `from_island_json`). Elsewhere its text (FEEDBACK79.md, Q-1250; branch
            // feedback72-81).
            Value::Css(s) if island => {
                lit!(b"{\"$css\":");
                if !text(s, out) {
                    return false;
                }
                lit!(b"}");
            }
            Value::Str(s) | Value::Html(s) | Value::Css(s) => return text(s, out),
            Value::Response(r) => {
                room!(24);
                out.extend_from_slice(format!("{{\"status\":{}}}", r.status).as_bytes());
            }
            Value::Func(_) | Value::Builtin(..) => return text(&self.repr(), out),
        }
        true
    }

    /// The JSON text of `to_json`, written straight into `out`.
    pub fn json_into(&self, out: &mut Vec<u8>) {
        self.json_into_at::<false>(out, 0);
    }

    /// `json_into`, held to `--max-memory` as it is written, as `json_into_held` is: false, and
    /// the text left as far as it got, where a growth would pass it (a stream's piece, an
    /// attribute's JSON; FEEDBACK71.md, Q-977; branch security).
    pub fn json_into_bounded(&self, out: &mut Vec<u8>) -> bool {
        self.json_into_at::<true>(out, 0)
    }

    /// `json_into`, and where `HELD`, room made for each piece first (`bytes_room`): false where
    /// it was refused, and nothing more written.
    #[inline]
    fn json_next<const HELD: bool>(&self, out: &mut Vec<u8>, depth: usize) -> bool {
        // Each level down through `deeper` (FEEDBACK141.md, Q-2300; branch deep-text).
        match self {
            Value::List(_) | Value::Map(_) | Value::Err(..) => deeper(depth, || self.json_into_at::<HELD>(out, depth)),
            _ => self.json_into_at::<HELD>(out, depth),
        }
    }

    /// `json_next`'s one level.
    fn json_into_at<const HELD: bool>(&self, out: &mut Vec<u8>, depth: usize) -> bool {
        macro_rules! room {
            ($n:expr) => {
                if HELD && !bytes_room(out, $n) {
                    return false;
                }
            };
        }
        if depth > DEEPEST && matches!(self, Value::List(_) | Value::Map(_) | Value::Err(..)) {
            room!(4);
            out.extend_from_slice(b"null");
            return true;
        }
        match self {
            Value::Nil => {
                room!(4);
                out.extend_from_slice(b"null")
            }
            Value::Bool(b) => {
                room!(5);
                out.extend_from_slice(if *b { b"true" } else { b"false" })
            }
            Value::Int(n) => {
                room!(24);
                let _ = serde_json::to_writer(&mut *out, n);
            }
            // As JavaScript writes it (FEEDBACK55.md, Q-781; branch feedback55).
            Value::Float(f) => {
                room!(64);
                json_float_into(*f, out)
            }
            Value::Dec(d) => {
                let t = d.to_string();
                if HELD {
                    return json_str_held(&t, out);
                }
                json_str_into(&t, out)
            }
            Value::Str(s) | Value::Html(s) | Value::Css(s) => {
                if HELD {
                    return json_str_held(s, out);
                }
                json_str_into(s, out)
            }
            Value::List(l) => {
                room!(2);
                out.push(b'[');
                for (i, v) in l.iter().enumerate() {
                    if i > 0 {
                        room!(1);
                        out.push(b',');
                    }
                    if !v.json_next::<HELD>(out, depth + 1) {
                        return false;
                    }
                }
                room!(1);
                out.push(b']');
            }
            Value::Map(m) => {
                room!(2);
                out.push(b'{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        room!(1);
                        out.push(b',');
                    }
                    if HELD {
                        if !json_str_held(k, out) {
                            return false;
                        }
                        room!(1);
                    } else {
                        json_str_into(k, out);
                    }
                    out.push(b':');
                    if !v.json_next::<HELD>(out, depth + 1) {
                        return false;
                    }
                }
                room!(1);
                out.push(b'}');
            }
            Value::Err(e, _, _) => {
                room!(10);
                out.extend_from_slice(b"{\"error\":");
                if !e.json_next::<HELD>(out, depth + 1) {
                    return false;
                }
                room!(1);
                out.push(b'}');
            }
            Value::Response(r) => {
                room!(24);
                out.extend_from_slice(format!("{{\"status\":{}}}", r.status).as_bytes())
            }
            Value::Func(_) | Value::Builtin(..) => {
                let t = self.repr();
                if HELD {
                    return json_str_held(&t, out);
                }
                json_str_into(&t, out)
            }
        }
        true
    }

    /// `json_into`, as a string.
    pub fn json_text(&self) -> String {
        let mut out = Vec::new();
        self.json_into(&mut out);
        // SAFETY: only JSON text, which is UTF-8, was written.
        unsafe { String::from_utf8_unchecked(out) }
    }

    pub fn from_json(j: &serde_json::Value) -> Value {
        use serde_json::Value as J;
        match j {
            J::Null => Value::Nil,
            J::Bool(b) => Value::Bool(*b),
            J::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Float(n.as_f64().unwrap_or(0.0)),
            },
            J::String(s) => Value::str(s),
            J::Array(a) => Value::list(a.iter().map(Value::from_json).collect()),
            J::Object(o) => Value::map(o.iter().map(|(k, v)| (k.into(), Value::from_json(v))).collect()),
        }
    }

    /// JSON text as a value, read as `from_json` reads it, with no tree of serde_json's
    /// made and thrown away between: half of the time it took (FEEDBACK29.md; branch
    /// feedback29-fixes).
    ///
    /// At most `max(1,000,000, text.len() / 8)` values: a body of tiny ones, `[0,0,...]`,
    /// took 100 times its size, 1 GB for a visitor's 10 MB (FEEDBACK51.md, Q-660; branch
    /// feedback51-fixes). Past it, an error that says so.
    ///
    /// At most `JSON_NESTING` levels deep, as every reader of JSON takes (`json_value`), the
    /// database's and the browser's too (FEEDBACK55.md, Q-875's reviews; branch feedback55).
    pub fn parse_json(text: &str) -> serde_json::Result<Value> {
        Value::parse_json_as(text, None, false).0
    }

    /// `parse_json`, where a value it would make past `--max-memory` is the request's stop: each
    /// list and map is compared with the limit as it grows, and each text before it is made, so
    /// none is made past it (FEEDBACK71.md, Q-977, the review's bounded readers: a body's JSON was
    /// counted at 48 bytes a value, where a map's entry takes about 74; branch security).
    pub fn parse_json_held(text: &str) -> Result<serde_json::Result<Value>, crate::httpd::OverMemory> {
        match Value::parse_json_as(text, None, true) {
            (_, true, _) => Err(crate::httpd::OverMemory),
            (r, false, _) => Ok(r),
        }
    }

    /// `parse_json` for what a visitor sends (a request's body, a server fn's arguments, the
    /// markdown door's). With no `--max-memory`, as `parse_json` reads it: its budget of values is
    /// a guard against amplification only, and what 0.8.8 read is read. Under the limit, each
    /// text, list and map is counted at what it takes (its place, its allocation and the room a
    /// list or a map grows to), and past the limit in all it stops: 3 MB of `{},` (3 KB of gzip)
    /// made 136 MB under 64 MB, and 7.4 MB of `{"a":0}` 116 MB under 8 MB, as each list was
    /// compared alone (FEEDBACK75.md, Q-1070 and its review; branch feedback75). Gives the value
    /// and the bytes it made as the limit counts them (0 with none), for what is made from it
    /// after (`island_marks_held`). `held`: a stop at `--max-memory` is the request's, as
    /// `parse_json_held`'s; else an error, as `parse_json`'s.
    pub fn parse_json_body(text: &str, held: bool) -> Result<serde_json::Result<(Value, usize)>, crate::httpd::OverMemory> {
        match Value::parse_json_as(text, room_of_limit(), held) {
            (_, true, _) if held => Err(crate::httpd::OverMemory),
            (r, _, made) => Ok(r.map(|v| (v, made))),
        }
    }

    pub const JSON_BUDGET_ERR: &str = "more values than JSON of its length may have";

    pub fn is_json_budget_err(e: &serde_json::Error) -> bool {
        e.to_string().contains(Self::JSON_BUDGET_ERR)
    }

    /// `parse_json`, counted against `room` bytes where given (`parse_json_body`): whether
    /// `--max-memory` stopped it, and the bytes it made.
    fn parse_json_as(text: &str, room: Option<usize>, held: bool) -> (serde_json::Result<Value>, bool, usize) {
        use serde::Deserialize;
        let budget = (text.len() / 8).max(JSON_VALUES);
        if room.is_none() {
            let most = if held { crate::httpd::most_bytes() } else { usize::MAX };
            let mem_cap = most / std::mem::size_of::<Value>();
            if let Some(items) = exceeds_json_budget(text, budget.min(mem_cap)) {
                if held && most != usize::MAX && items > mem_cap {
                    return (Err(over_in_json()), true, 0);
                }
                let msg = format!("{} ({} items or more; limit is {})", Self::JSON_BUDGET_ERR, items, budget);
                return (Err(<serde_json::Error as serde::de::Error>::custom(msg)), false, 0);
            }
        }
        let outer = JSON.with(|j| j.enter(budget));
        let mut de = serde_json::Deserializer::from_str(text);
        de.disable_recursion_limit();
        // Under the limit a reader of its own, which counts what each value takes: with none, the
        // reader is a program's, and pays nothing for it (FEEDBACK75.md, Q-1070; branch feedback75).
        let (r, made) = match room {
            None => (Parsed::<false>::deserialize(&mut de).and_then(|p| de.end().map(|_| p.0)), 0),
            Some(room) => {
                let outer_room = JSON.with(|j| j.room.replace(room));
                let r = Parsed::<true>::deserialize(&mut de).and_then(|p| de.end().map(|_| p.0));
                (r, room - JSON.with(|j| j.room.replace(outer_room)))
            }
        };
        let (deep, over) = JSON.with(|j| j.leave(outer));
        let deep = deep > JSON_NESTING;
        (r.map_err(|e| if deep { <serde_json::Error as serde::de::Error>::custom(json_too_deep()) } else { e }), over, made)
    }
}

/// The bytes a visitor's JSON may make: `--max-memory`, where it is set (see
/// `Value::parse_json_body`).
fn room_of_limit() -> Option<usize> {
    if !crate::httpd::MEMORY_LIMITED.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    Some(usize::try_from(crate::httpd::memory_limit()).unwrap_or(usize::MAX))
}

/// What a list's allocation takes besides its items (its `Arc` and `Vec`), a map's (its `Arc` and
/// table), and a text's besides its bytes (its `Arc`), as a visitor's JSON is counted under
/// `--max-memory` (FEEDBACK75.md, Q-1070's review; branch feedback75).
const LIST_HEAD: usize = std::mem::size_of::<Vec<Value>>() + 16;
const MAP_HEAD: usize = std::mem::size_of::<Map>() + 16;
const TEXT_HEAD: usize = 16;

/// The room a map of one to three entries takes: its table's least.
const MAP_LEAST: usize = 3;

/// The room a map kept as a list (`SMALL_MAP`) takes given its first entry: a `Vec`'s least
/// (FEEDBACK109.md, Q-1705; branch feedback107-109).
const SMALL_LEAST: usize = 4;

/// What an `IndexMap` takes besides its entries' room, apart from the map that holds it: one past
/// `SMALL_MAP` entries (FEEDBACK109.md, Q-1705; branch feedback107-109).
const BIG_HEAD: usize = std::mem::size_of::<IndexMap<Key, Value>>();

/// The room a map made for `n` entries takes besides its head (`Map::with_capacity`): a list of
/// them, or past `SMALL_MAP` an `IndexMap` (FEEDBACK109.md, Q-1705; branch feedback107-109).
fn map_room(n: usize) -> usize {
    if n <= SMALL_MAP {
        n * SMALL_ENTRY_BYTES
    } else {
        BIG_HEAD.saturating_add(n.saturating_mul(ENTRY_BYTES))
    }
}

/// `v` with the marks of a value sent from a page made into what they stand for, as
/// `interp::from_island_json` reads them from serde's tree, read straight into values first
/// (`Value::parse_json_body`): `{"$dec": t}` a decimal, `{"$int": t}` an int, `{"$quillo_err": x}`
/// an error value, `{"$": [k, x]}` the map of that one key, and, given `files`,
/// `{"$quillo_file": i}` the upload in part `file<i>` (a server fn's call with files; not inside
/// the value of a `$dec`, `$int` or `$quillo_err` mark, as 0.8.8 read them). A server fn's
/// arguments were read as serde's values, with no budget, then copied: 10 KB of gzip made 1 GB
/// (FEEDBACK75.md, Q-1052; branch feedback75). What has no mark is the value given, shared, not
/// copied. src/sites.rs `island_marks` reads a site's answer the same way, with no files.
pub fn island_marks(v: &Value, files: Option<&Map>) -> Value {
    island_marks_held(v, files, usize::MAX).unwrap_or(Value::Nil)
}

/// `island_marks`, what it makes (the lists and maps it copies, the maps and errors it makes)
/// counted against `room` bytes: past them, `OverMemory` (the room left of `--max-memory` after
/// the JSON it was read from: FEEDBACK75.md, Q-1052's review; branch feedback75).
pub fn island_marks_held(v: &Value, files: Option<&Map>, room: usize) -> Result<Value, crate::httpd::OverMemory> {
    let mut left = room;
    Ok(marks_in(v, files, 0, &mut left)?.unwrap_or_else(|| v.clone()))
}

/// `n` bytes more of `left`, or `OverMemory`.
fn take_room(left: &mut usize, n: usize) -> Result<(), crate::httpd::OverMemory> {
    *left = left.checked_sub(n).ok_or(crate::httpd::OverMemory)?;
    Ok(())
}

/// `island_marks_held`, or none where `v` has no mark.
/// `Value::plain_deep`, `depth` levels down (FEEDBACK79.md, Q-1250; branch feedback72-81).
fn plain_at(v: &Value, depth: usize) -> Option<Value> {
    let next = |x: &Value| deeper(depth, || plain_at(x, depth + 1));
    match v {
        Value::Css(s) => Some(Value::Str(s.clone())),
        Value::List(l) => {
            let mut out: Option<Vec<Value>> = None;
            for (i, x) in l.iter().enumerate() {
                match (next(x), &mut out) {
                    (Some(y), Some(o)) => o.push(y),
                    (Some(y), None) => {
                        let mut o = Vec::with_capacity(l.len());
                        o.extend_from_slice(&l[..i]);
                        o.push(y);
                        out = Some(o);
                    }
                    (None, Some(o)) => o.push(x.clone()),
                    (None, None) => {}
                }
            }
            out.map(Value::list)
        }
        Value::Map(m) => {
            let changed: Vec<(usize, Value)> = m.values().enumerate().filter_map(|(i, x)| next(x).map(|y| (i, y))).collect();
            if changed.is_empty() {
                return None;
            }
            let mut o = (**m).clone();
            for (i, y) in changed {
                if let Some((_, slot)) = o.get_index_mut(i) {
                    *slot = y;
                }
            }
            Some(Value::map(o))
        }
        Value::Err(e, own, at) => next(e).map(|y| Value::Err(Arc::new(Inner(y)), *own, *at)),
        _ => None,
    }
}

fn marks_in(v: &Value, files: Option<&Map>, depth: usize, left: &mut usize) -> Result<Option<Value>, crate::httpd::OverMemory> {
    let next = |x: &Value, files: Option<&Map>, left: &mut usize| deeper(depth, || marks_in(x, files, depth + 1, left));
    match v {
        Value::List(l) => {
            let mut out: Option<Vec<Value>> = None;
            for (i, x) in l.iter().enumerate() {
                match next(x, files, left)? {
                    Some(y) => {
                        let o = match &mut out {
                            Some(o) => o,
                            None => {
                                take_room(left, LIST_HEAD + l.len().saturating_mul(ITEM_BYTES))?;
                                let mut o = Vec::with_capacity(l.len());
                                o.extend_from_slice(&l[..i]);
                                out.insert(o)
                            }
                        };
                        o.push(y);
                    }
                    None => {
                        if let Some(o) = &mut out {
                            o.push(x.clone());
                        }
                    }
                }
            }
            Ok(out.map(Value::list))
        }
        Value::Map(m) => {
            if let (1, Some((k, x))) = (m.len(), m.get_index(0)) {
                match (&**k, x, files) {
                    ("$quillo_file", x, Some(files)) => {
                        return Ok(Some(match x {
                            Value::Int(i) if *i >= 0 => files.get(format!("file{}", i).as_str()).cloned().unwrap_or(Value::Nil),
                            _ => Value::Nil,
                        }))
                    }
                    ("$dec", Value::Str(t), _) => return Ok(Some(crate::decimal::Dec::parse(t).map_or_else(|| Value::Str(t.clone()), Value::Dec))),
                    ("$int", Value::Str(t), _) => return Ok(Some(t.parse::<i64>().map_or_else(|_| Value::Str(t.clone()), Value::Int))),
                    // Trusted CSS's mark, from a page: its text, plain, so that no visitor can
                    // make one (FEEDBACK79.md, Q-1250; branch feedback72-81).
                    ("$css", Value::Str(t), _) => return Ok(Some(Value::Str(t.clone()))),
                    ("$quillo_err", x, _) => {
                        take_room(left, TEXT_HEAD + ITEM_BYTES)?;
                        return Ok(Some(Value::err(next(x, None, left)?.unwrap_or_else(|| x.clone()))));
                    }
                    ("$", Value::List(a), _) if a.len() == 2 && matches!(a[0], Value::Str(_)) => {
                        take_room(left, MAP_HEAD + SMALL_LEAST * SMALL_ENTRY_BYTES)?;
                        let mut one = Map::new();
                        let x = next(&a[1], files, left)?.unwrap_or_else(|| a[1].clone());
                        one.insert(a[0].display().into(), x);
                        return Ok(Some(Value::map(one)));
                    }
                    // What else such a map holds is read as from_island_json reads it, with no
                    // files, as in 0.8.8.
                    ("$dec" | "$int", x, Some(_)) => {
                        return match next(x, None, left)? {
                            Some(y) => {
                                take_room(left, MAP_HEAD + SMALL_LEAST * SMALL_ENTRY_BYTES)?;
                                let mut one = Map::new();
                                one.insert(k.clone(), y);
                                Ok(Some(Value::map(one)))
                            }
                            None => Ok(None),
                        }
                    }
                    _ => {}
                }
            }
            let mut out: Option<Map> = None;
            for (i, (k, x)) in m.iter().enumerate() {
                match next(x, files, left)? {
                    Some(y) => {
                        let o = match &mut out {
                            Some(o) => o,
                            None => {
                                take_room(left, MAP_HEAD.saturating_add(map_room(m.len())))?;
                                let mut o = Map::with_capacity(m.len());
                                o.extend(m.iter().take(i).map(|(k, x)| (k.clone(), x.clone())));
                                out.insert(o)
                            }
                        };
                        o.insert(k.clone(), y);
                    }
                    None => {
                        if let Some(o) = &mut out {
                            o.insert(k.clone(), x.clone());
                        }
                    }
                }
            }
            Ok(out.map(Value::map))
        }
        _ => Ok(None),
    }
}

/// How deep JSON may nest, for every reader: a program's (`Value::parse_json`), the database's,
/// sessions', channels', server fns' arguments, services' and idempotent answers (`json_value`),
/// and the browser's. 1,000 let a visitor's body nest past what the server's recursion
/// (`json_into`, `repr`, `equal`, Drop) takes on a parallel function's stack, and the process
/// stopped; serde's own limit took 127 (FEEDBACK55.md, Q-875's second review; branch feedback55).
pub const JSON_NESTING: usize = 128;

/// What reading JSON nested deeper than `JSON_NESTING` says, on both sides.
pub fn json_too_deep() -> String {
    format!("it nests more than {} deep", JSON_NESTING)
}

/// How many levels JSON text `b` nests (its lists and maps, not what is in its strings), counted
/// up to one past `JSON_NESTING`.
pub fn json_depth(b: &[u8]) -> usize {
    let (mut d, mut most, mut i) = (0usize, 0usize, 0);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'[' | b'{' => {
                d += 1;
                most = most.max(d);
                if most > JSON_NESTING {
                    return most;
                }
            }
            b']' | b'}' => d = d.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    most
}

/// How many levels a JSON value nests (its lists and maps).
pub fn json_value_depth(j: &serde_json::Value) -> usize {
    match j {
        serde_json::Value::Array(a) => 1 + a.iter().map(json_value_depth).max().unwrap_or(0),
        serde_json::Value::Object(o) => 1 + o.values().map(json_value_depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// JSON text read as serde's values, at most `JSON_NESTING` deep, as `Value::parse_json` reads a
/// program's: serde's own limit took 127. For JSON Quillo trusts (a split service's answers and
/// calls, an idempotent answer kept, an MCP tool's answer read back, a channel's kept values):
/// what a visitor sends is read by `json_from_page` (FEEDBACK75.md, Q-1052's review; branch
/// feedback75).
pub fn json_value(b: &[u8]) -> Result<serde_json::Value, String> {
    use serde::Deserialize;
    if json_depth(b) > JSON_NESTING {
        return Err(json_too_deep());
    }
    let mut de = serde_json::Deserializer::from_slice(b);
    de.disable_recursion_limit();
    let j = serde_json::Value::deserialize(&mut de).map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(j)
}

/// `json_value` for what a visitor sends as serde's values (a page's channel message, a service's
/// join before its signature is checked): with the budget of values `Value::parse_json` has, and
/// under `--max-memory` each list, map and text counted at what serde's take (80 bytes a value),
/// past the limit in all an error that says it. It had neither: one channel message of 1 MiB made
/// 75 MB, and a join with no valid signature 100 MB (FEEDBACK75.md, Q-1052; branch feedback75).
pub fn json_from_page(b: &[u8]) -> Result<serde_json::Value, String> {
    json_from_page_why(b).map_err(|e| e.why)
}

/// Why `json_from_page_why` read no value.
pub struct NotRead {
    /// What was wrong, as `json_from_page` says it.
    pub why: String,
    /// `--max-memory` stopped it: JSON a page may send, past what the server lets one value make,
    /// which a channel drops and counts where it ignores bad JSON. Both were ignored alike, and a
    /// page's message refused so was lost uncounted (FEEDBACK75.md follow-up found by 0.8.9's
    /// coverage, Q-1172; branch feedback75).
    pub memory: bool,
}

/// `json_from_page`, saying whether `--max-memory` stopped it (see `NotRead`).
pub fn json_from_page_why(b: &[u8]) -> Result<serde_json::Value, NotRead> {
    use serde::Deserialize;
    if json_depth(b) > JSON_NESTING {
        return Err(NotRead { why: json_too_deep(), memory: false });
    }
    let outer = JSON.with(|j| j.enter((b.len() / 8).max(JSON_VALUES)));
    let mut de = serde_json::Deserializer::from_slice(b);
    de.disable_recursion_limit();
    let r = match room_of_limit() {
        None => Tree::<false>::deserialize(&mut de).and_then(|t| de.end().map(|_| t.0)),
        Some(room) => {
            let outer_room = JSON.with(|j| j.room.replace(room));
            let r = Tree::<true>::deserialize(&mut de).and_then(|t| de.end().map(|_| t.0));
            JSON.with(|j| j.room.set(outer_room));
            r
        }
    };
    let (_, over) = JSON.with(|j| j.leave(outer));
    r.map_err(|e| NotRead { why: e.to_string(), memory: over })
}

/// Bytes a serde list's place for each value takes, and a serde map's for each entry (its key and
/// value, the hash kept beside them and its place in the table), as `ITEM_BYTES` and
/// `ENTRY_BYTES` are a value's.
const TREE_ITEM: usize = std::mem::size_of::<serde_json::Value>();
const TREE_ENTRY: usize = std::mem::size_of::<(String, serde_json::Value)>() + 24;

/// A value read as serde's (`json_from_page`), as `serde_json::Value` reads one, with its budget;
/// `ROOM`, counted against `--max-memory`.
struct Tree<const ROOM: bool>(serde_json::Value);

struct TreeKey(String);

impl<'de, const ROOM: bool> serde::Deserialize<'de> for Tree<ROOM> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Tree<ROOM>, D::Error> {
        d.deserialize_any(TreeVisitor::<ROOM>)
    }
}

impl<'de> serde::Deserialize<'de> for TreeKey {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<TreeKey, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = TreeKey;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a key")
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<TreeKey, E> {
                Ok(TreeKey(s.to_owned()))
            }
        }
        d.deserialize_str(V)
    }
}

struct TreeVisitor<const ROOM: bool>;

impl<'de, const ROOM: bool> serde::de::Visitor<'de> for TreeVisitor<ROOM> {
    type Value = Tree<ROOM>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON")
    }

    fn visit_unit<E>(self) -> Result<Tree<ROOM>, E> {
        Ok(Tree(serde_json::Value::Null))
    }

    fn visit_bool<E>(self, b: bool) -> Result<Tree<ROOM>, E> {
        Ok(Tree(serde_json::Value::Bool(b)))
    }

    fn visit_i64<E>(self, n: i64) -> Result<Tree<ROOM>, E> {
        Ok(Tree(serde_json::Value::Number(n.into())))
    }

    fn visit_u64<E>(self, n: u64) -> Result<Tree<ROOM>, E> {
        Ok(Tree(serde_json::Value::Number(n.into())))
    }

    fn visit_f64<E>(self, n: f64) -> Result<Tree<ROOM>, E> {
        Ok(Tree(serde_json::Number::from_f64(n).map_or(serde_json::Value::Null, serde_json::Value::Number)))
    }

    fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Tree<ROOM>, E> {
        if ROOM {
            room::<E>(s.len())?;
        }
        Ok(Tree(serde_json::Value::String(s.to_owned())))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Tree<ROOM>, A::Error> {
        nested(|| {
            let mut out: Vec<serde_json::Value> = Vec::new();
            while let Some(Tree::<ROOM>(v)) = seq.next_element()? {
                one_more()?;
                let charged = if ROOM { grown::<A::Error>(out.len(), out.capacity(), 4, TREE_ITEM)? } else { 0 };
                out.push(v);
                if ROOM {
                    settle::<A::Error>(charged, out.capacity(), TREE_ITEM)?;
                }
            }
            Ok(Tree(serde_json::Value::Array(out)))
        })
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Tree<ROOM>, A::Error> {
        nested(|| {
            let mut out = serde_json::Map::new();
            while let Some(TreeKey(k)) = map.next_key()? {
                let Tree::<ROOM>(v) = map.next_value()?;
                one_more()?;
                if ROOM {
                    // A small map's table takes room for three entries.
                    let entries = match out.len() {
                        0 => MAP_LEAST,
                        n if n < MAP_LEAST => 0,
                        _ => 1,
                    };
                    room((entries * TREE_ENTRY).saturating_add(k.len()))?;
                }
                out.insert(k, v);
            }
            Ok(Tree(serde_json::Value::Object(out)))
        })
    }
}

/// A value read from JSON (`Value::parse_json`); `ROOM`, a visitor's under `--max-memory`, each
/// value counted at what it takes (`Value::parse_json_body`).
struct Parsed<const ROOM: bool>(Value);

struct ParsedKey(Key);

impl<'de, const ROOM: bool> serde::Deserialize<'de> for Parsed<ROOM> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Parsed<ROOM>, D::Error> {
        d.deserialize_any(ParsedVisitor::<ROOM>)
    }
}

impl<'de> serde::Deserialize<'de> for ParsedKey {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<ParsedKey, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = ParsedKey;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a key")
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<ParsedKey, E> {
                crate::httpd::making(s.len()).map_err(|_| over_in_json())?;
                Ok(ParsedKey(Key::new(s)))
            }
        }
        d.deserialize_str(V)
    }
}

struct ParsedVisitor<const ROOM: bool>;

/// The fewest values `Value::parse_json` takes from any text.
pub const JSON_VALUES: usize = 1_000_000;

/// What the JSON being read on this thread has left, in one place, so a read sets it up and puts
/// it back with one look each (FEEDBACK75.md, Q-1052's second review: four of them, looked at
/// three times each, cost a server fn's call of one argument 1%; branch feedback75).
struct JsonState {
    /// How many more values the JSON being read may have (see `Value::parse_json`).
    left: std::cell::Cell<usize>,
    /// How deep the JSON being read is now; past `JSON_NESTING` once it was too deep.
    depth: std::cell::Cell<usize>,
    /// Whether `--max-memory` stopped the JSON being read (see `Value::parse_json_held`).
    over: std::cell::Cell<bool>,
    /// The bytes a visitor's JSON being read may still make (see `Value::parse_json_body`).
    room: std::cell::Cell<usize>,
}

impl JsonState {
    /// A read begins with `budget` values: what was there, to put back (`leave`).
    #[inline(always)]
    fn enter(&self, budget: usize) -> (usize, usize, bool) {
        (self.left.replace(budget), self.depth.replace(0), self.over.replace(false))
    }

    /// A read ends: how deep it went and whether `--max-memory` stopped it, `outer` put back.
    #[inline(always)]
    fn leave(&self, outer: (usize, usize, bool)) -> (usize, bool) {
        self.left.set(outer.0);
        (self.depth.replace(outer.1), self.over.replace(outer.2))
    }
}

thread_local! {
    static JSON: JsonState = const {
        JsonState {
            left: std::cell::Cell::new(usize::MAX),
            depth: std::cell::Cell::new(0),
            over: std::cell::Cell::new(false),
            room: std::cell::Cell::new(usize::MAX),
        }
    };
}

/// The room a list or a map of `len` items with room for `cap` is charged for before one more is
/// put in it: where it is full, the room it grows to (twice, at least `least`), counted before it
/// is made, so that it is not made past the limit (FEEDBACK75.md, Q-1070's second review; branch
/// feedback75). Gives the room charged for.
#[inline(always)]
fn grown<E: serde::de::Error>(len: usize, cap: usize, least: usize, each: usize) -> Result<usize, E> {
    if len < cap {
        return Ok(cap);
    }
    let to = cap.saturating_mul(2).max(least);
    room((to - cap).saturating_mul(each))?;
    Ok(to)
}

/// After `grown`: the room it grew to, where it is not what was charged for, charged or given back.
#[inline(always)]
fn settle<E: serde::de::Error>(charged: usize, cap: usize, each: usize) -> Result<(), E> {
    if cap > charged {
        room((cap - charged).saturating_mul(each))
    } else {
        if cap < charged {
            JSON.with(|j| j.room.set(j.room.get().saturating_add((charged - cap).saturating_mul(each))));
        }
        Ok(())
    }
}

/// `n` bytes more of what a visitor's JSON may make under `--max-memory` (`JsonState::room`), or
/// the stop (FEEDBACK75.md, Q-1070's review; branch feedback75).
#[inline(always)]
fn room<E: serde::de::Error>(n: usize) -> Result<(), E> {
    JSON.with(|j| match j.room.get().checked_sub(n) {
        Some(left) => {
            j.room.set(left);
            Ok(())
        }
        None => Err(over_in_json()),
    })
}

/// The error that stops JSON being read at `--max-memory`, and the mark that it did.
#[cold]
#[inline(never)]
fn over_in_json<E: serde::de::Error>() -> E {
    JSON.with(|j| j.over.set(true));
    E::custom(crate::httpd::over_memory())
}

/// A list or a map read from JSON, inside what is being read: an error past `JSON_NESTING`, and
/// `f` run with room on the stack for it.
fn nested<R, E: serde::de::Error>(f: impl FnOnce() -> Result<R, E>) -> Result<R, E> {
    let depth = JSON.with(|j| {
        let n = j.depth.get() + 1;
        j.depth.set(n);
        n
    });
    if depth > JSON_NESTING {
        return Err(E::custom(json_too_deep()));
    }
    let r = crate::stack::maybe_grow(64 << 10, 1 << 20, f);
    if r.is_ok() {
        JSON.with(|j| j.depth.set(depth - 1));
    }
    r
}

/// Zero-allocation pre-scan for large JSON payloads (`F97-2`): aborts before deserializing
/// if the number of container items exceeds `budget`.
fn exceeds_json_budget(text: &str, budget: usize) -> Option<usize> {
    if text.len() < JSON_VALUES {
        return None;
    }
    let trimmed = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\u{FEFF}');
    if !matches!(trimmed.as_bytes().first(), Some(b'[' | b'{')) {
        return None;
    }
    let mut items = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    let mut last_open = false;
    for &b in trimmed.as_bytes() {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        if last_open {
            last_open = false;
            if !matches!(b, b']' | b'}') {
                items += 1;
                if items > budget {
                    return Some(items);
                }
            }
        }
        match b {
            b'"' => in_str = true,
            b'[' | b'{' => last_open = true,
            b',' => {
                items += 1;
                if items > budget {
                    return Some(items);
                }
            }
            _ => {}
        }
    }
    None
}

/// One more value read from JSON, or an error past the budget.
fn one_more<E: serde::de::Error>() -> Result<(), E> {
    JSON.with(|j| match j.left.get() {
        0 => Err(E::custom(Value::JSON_BUDGET_ERR)),
        n => {
            j.left.set(n - 1);
            Ok(())
        }
    })
}

impl<'de, const ROOM: bool> serde::de::Visitor<'de> for ParsedVisitor<ROOM> {
    type Value = Parsed<ROOM>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON")
    }

    fn visit_unit<E>(self) -> Result<Parsed<ROOM>, E> {
        Ok(Parsed::<ROOM>(Value::Nil))
    }

    fn visit_bool<E>(self, b: bool) -> Result<Parsed<ROOM>, E> {
        Ok(Parsed::<ROOM>(Value::Bool(b)))
    }

    fn visit_i64<E>(self, n: i64) -> Result<Parsed<ROOM>, E> {
        Ok(Parsed::<ROOM>(Value::Int(n)))
    }

    fn visit_u64<E>(self, n: u64) -> Result<Parsed<ROOM>, E> {
        Ok(Parsed::<ROOM>(i64::try_from(n).map_or(Value::Float(n as f64), Value::Int)))
    }

    fn visit_f64<E>(self, n: f64) -> Result<Parsed<ROOM>, E> {
        Ok(Parsed::<ROOM>(Value::Float(n)))
    }

    // Each text, list and map held to `--max-memory` as it is made (see `parse_json_held`): a
    // compare where a list or a map grows, which a `push` makes anyway.
    fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Parsed<ROOM>, E> {
        crate::httpd::making(s.len()).map_err(|_| over_in_json())?;
        if ROOM {
            room::<E>(TEXT_HEAD + s.len())?;
        }
        Ok(Parsed::<ROOM>(Value::str(s)))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Parsed<ROOM>, A::Error> {
        if ROOM {
            room(LIST_HEAD)?;
        }
        nested(|| {
            let mut out = Vec::new();
            while let Some(Parsed::<ROOM>(v)) = seq.next_element()? {
                one_more()?;
                // The rest of a long list of maps share the keys of this one, where they have the
                // same (FEEDBACK140.md, Q-1706; branch shared-keys).
                if out.len() == ROWS_APART {
                    if let Value::Map(m) = &v {
                        if let Some(keys) = RowKeys::of(m.keys().cloned().collect()) {
                            if ROOM {
                                room(keys.room())?;
                            }
                            push_json::<ROOM, A::Error>(&mut out, v)?;
                            rows_in::<ROOM, A>(&mut seq, &mut out, &keys)?;
                            break;
                        }
                    }
                }
                push_json::<ROOM, A::Error>(&mut out, v)?;
            }
            Ok(Parsed::<ROOM>(Value::list(out)))
        })
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Parsed<ROOM>, A::Error> {
        if ROOM {
            room(MAP_HEAD)?;
        }
        nested(|| {
            // Its first eight entries first, in place, and a map of no more made once they are all
            // read, at its size: grown as they came, a row of 4 fields kept room for 7, 192 bytes
            // more. A larger map is grown as it was, as its entries come, counted as before
            // (FEEDBACK109.md, Q-1704 and its review; branch feedback107-109).
            let mut pairs = Pairs::new();
            while let Some((ParsedKey(k), Parsed::<ROOM>(v))) = map.next_entry()? {
                one_more()?;
                if ROOM && k.len() > 22 {
                    room(TEXT_HEAD + k.len())?;
                }
                if pairs.len() == PAIRS_IN_PLACE {
                    let mut out = grown_from::<ROOM, A::Error>(&mut pairs)?;
                    insert_grown::<ROOM, A::Error>(&mut out, k, v)?;
                    while let Some((ParsedKey(k), Parsed::<ROOM>(v))) = map.next_entry()? {
                        one_more()?;
                        if ROOM && k.len() > 22 {
                            room(TEXT_HEAD + k.len())?;
                        }
                        insert_grown::<ROOM, A::Error>(&mut out, k, v)?;
                    }
                    return Ok(Parsed::<ROOM>(Value::map(out)));
                }
                pairs.push((k, v));
            }
            Ok(Parsed::<ROOM>(Value::map(sized_map::<ROOM, A::Error>(&mut pairs)?)))
        })
    }
}

/// `v` put in a JSON list, its room asked about, and counted with the rest of a visitor's JSON.
#[inline(always)]
fn push_json<const ROOM: bool, E: serde::de::Error>(out: &mut Vec<Value>, v: Value) -> Result<(), E> {
    let charged = if ROOM { grown::<E>(out.len(), out.capacity(), 4, ITEM_BYTES)? } else { 0 };
    push_held(out, v).map_err(|_| over_in_json())?;
    if ROOM {
        settle::<E>(charged, out.capacity(), ITEM_BYTES)?;
    }
    Ok(())
}

/// The rest of a JSON list whose maps, as far as they have just those keys in that order, are rows
/// of `keys`; anything else in it is read as ever (FEEDBACK140.md, Q-1706; branch shared-keys).
#[inline(never)]
fn rows_in<'de, const ROOM: bool, A: serde::de::SeqAccess<'de>>(seq: &mut A, out: &mut Vec<Value>, keys: &KeysRef) -> Result<(), A::Error> {
    while let Some(Parsed::<ROOM>(v)) = seq.next_element_seed(RowOf::<ROOM>(keys))? {
        one_more()?;
        push_json::<ROOM, A::Error>(out, v)?;
    }
    Ok(())
}

/// A value of a JSON list whose maps share `keys` (`rows_in`).
struct RowOf<'k, const ROOM: bool>(&'k KeysRef);

impl<'de, const ROOM: bool> serde::de::DeserializeSeed<'de> for RowOf<'_, ROOM> {
    type Value = Parsed<ROOM>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Parsed<ROOM>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de, const ROOM: bool> serde::de::Visitor<'de> for RowOf<'_, ROOM> {
    type Value = Parsed<ROOM>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        ParsedVisitor::<ROOM>.expecting(f)
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Parsed<ROOM>, E> {
        ParsedVisitor::<ROOM>.visit_unit()
    }

    fn visit_bool<E: serde::de::Error>(self, b: bool) -> Result<Parsed<ROOM>, E> {
        ParsedVisitor::<ROOM>.visit_bool(b)
    }

    fn visit_i64<E: serde::de::Error>(self, n: i64) -> Result<Parsed<ROOM>, E> {
        ParsedVisitor::<ROOM>.visit_i64(n)
    }

    fn visit_u64<E: serde::de::Error>(self, n: u64) -> Result<Parsed<ROOM>, E> {
        ParsedVisitor::<ROOM>.visit_u64(n)
    }

    fn visit_f64<E: serde::de::Error>(self, n: f64) -> Result<Parsed<ROOM>, E> {
        ParsedVisitor::<ROOM>.visit_f64(n)
    }

    fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Parsed<ROOM>, E> {
        ParsedVisitor::<ROOM>.visit_str(s)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> Result<Parsed<ROOM>, A::Error> {
        ParsedVisitor::<ROOM>.visit_seq(seq)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Parsed<ROOM>, A::Error> {
        let n = self.0.len();
        if ROOM {
            // Its values' room, counted before it is made as every map's is.
            room(MAP_HEAD + n * ITEM_BYTES)?;
        }
        nested(|| {
            let mut vals: Vec<Value> = Vec::with_capacity(n);
            loop {
                let k = match map.next_key_seed(KeyLike(self.0.keys.get(vals.len())))? {
                    // As many as there are keys: the row.
                    None if vals.len() == n => return Ok(Parsed::<ROOM>(Value::map(Map::row(self.0.clone(), vals)))),
                    None => None,
                    Some(None) => {
                        let Parsed::<ROOM>(v) = map.next_value()?;
                        one_more()?;
                        vals.push(v);
                        continue;
                    }
                    Some(Some(k)) => Some(k),
                };
                // Fewer keys, another, or one more: an ordinary map, those read first put in it.
                if ROOM {
                    JSON.with(|j| j.room.set(j.room.get().saturating_add(n * ITEM_BYTES)));
                }
                return self.apart(vals, k, map);
            }
        })
    }
}

impl<const ROOM: bool> RowOf<'_, ROOM> {
    /// The map that turned out to be no row of these keys: `vals` those of the first of them, then
    /// `k`, whose value is still to be read, and the rest of `map`; made, and counted under
    /// `--max-memory`, as `ParsedVisitor` makes one.
    #[cold]
    #[inline(never)]
    fn apart<'de, A: serde::de::MapAccess<'de>>(self, vals: Vec<Value>, k: Option<Key>, mut map: A) -> Result<Parsed<ROOM>, A::Error> {
        let more = k.is_some();
        let mut read = self.0.keys.iter().cloned().zip(vals).map(Ok::<_, A::Error>).collect::<Vec<_>>();
        if let Some(k) = k {
            let Parsed::<ROOM>(v) = map.next_value()?;
            one_more()?;
            read.push(Ok((k, v)));
        }
        let mut read = read.into_iter();
        let mut next = || -> Result<Option<(Key, Value)>, A::Error> {
            let e = match read.next() {
                Some(e) => e?,
                None if more => match map.next_entry()? {
                    Some((ParsedKey(k), Parsed::<ROOM>(v))) => {
                        one_more()?;
                        (k, v)
                    }
                    None => return Ok(None),
                },
                None => return Ok(None),
            };
            if ROOM && e.0.len() > 22 {
                room(TEXT_HEAD + e.0.len())?;
            }
            Ok(Some(e))
        };
        let mut pairs = Pairs::new();
        while let Some((k, v)) = next()? {
            if pairs.len() == PAIRS_IN_PLACE {
                let mut out = grown_from::<ROOM, A::Error>(&mut pairs)?;
                insert_grown::<ROOM, A::Error>(&mut out, k, v)?;
                while let Some((k, v)) = next()? {
                    insert_grown::<ROOM, A::Error>(&mut out, k, v)?;
                }
                return Ok(Parsed::<ROOM>(Value::map(out)));
            }
            pairs.push((k, v));
        }
        Ok(Parsed::<ROOM>(Value::map(sized_map::<ROOM, A::Error>(&mut pairs)?)))
    }
}

/// A JSON map's key, where the key `.0` is expected: None if it is that one, of which no copy is
/// made; else the key it is.
struct KeyLike<'k>(Option<&'k Key>);

impl<'de> serde::de::DeserializeSeed<'de> for KeyLike<'_> {
    type Value = Option<Key>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Option<Key>, D::Error> {
        d.deserialize_str(self)
    }
}

impl serde::de::Visitor<'_> for KeyLike<'_> {
    type Value = Option<Key>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Option<Key>, E> {
        if self.0.is_some_and(|k| k.is(s)) {
            return Ok(None);
        }
        crate::httpd::making(s.len()).map_err(|_| over_in_json())?;
        Ok(Some(Key::new(s)))
    }
}

/// The most entries a JSON map is made at its size from, read first in place (on the stack): a
/// row's (FEEDBACK109.md, Q-1704; branch feedback107-109).
const PAIRS_IN_PLACE: usize = 8;

/// A JSON map's first entries as they are read, in place (FEEDBACK109.md, Q-1704; branch
/// feedback107-109).
type Pairs = smallvec::SmallVec<[(Key, Value); PAIRS_IN_PLACE]>;

/// A JSON map of more than `PAIRS_IN_PLACE` entries: a map grown from none, as the entries come,
/// those read first put in it, each growth counted as it was before maps of a row were made at
/// their size (FEEDBACK109.md, Q-1704's review: made from the entries kept, the two were held at
/// once, a visitor's map of 13,106 entries took 1.9 MB counted as 1 MB, and keys given many times
/// took a place each; branch feedback107-109).
#[cold]
#[inline(never)]
fn grown_from<const ROOM: bool, E: serde::de::Error>(pairs: &mut Pairs) -> Result<Map, E> {
    // An `IndexMap` once its entries are past `SMALL_MAP`, which this one's will be
    // (FEEDBACK109.md, Q-1705; branch feedback107-109).
    if ROOM {
        room(BIG_HEAD)?;
    }
    let mut out = Map::new();
    for (k, v) in pairs.drain(..) {
        insert_grown::<ROOM, E>(&mut out, k, v)?;
    }
    Ok(out)
}

/// `k` and `v` put in `out`, where `--max-memory` lets it grow to take them: the room it grows to
/// asked about first, as one value and, for a visitor's JSON, counted with the rest.
#[inline(always)]
fn insert_grown<const ROOM: bool, E: serde::de::Error>(out: &mut Map, k: Key, v: Value) -> Result<(), E> {
    let charged = if ROOM { grown::<E>(out.len(), out.capacity(), MAP_LEAST, ENTRY_BYTES)? } else { 0 };
    insert_held(out, k, v).map_err(|_| over_in_json())?;
    if ROOM {
        settle::<E>(charged, out.capacity(), ENTRY_BYTES)?;
    }
    Ok(())
}

/// The map of `pairs` (eight at most), in their order, a key given twice where it came first with
/// the value it came with last, made at its size: as one value, its room asked about under
/// `--max-memory` before it is made, and for a visitor's JSON counted with the rest
/// (FEEDBACK109.md, Q-1704; branch feedback107-109).
#[inline(always)]
fn sized_map<const ROOM: bool, E: serde::de::Error>(pairs: &mut Pairs) -> Result<Map, E> {
    let n = pairs.len();
    // A list of its entries, with no table (FEEDBACK109.md, Q-1705; branch feedback107-109).
    if ROOM {
        room(n.saturating_mul(SMALL_ENTRY_BYTES))?;
    }
    map_of(n).map_err(|_| over_in_json())?;
    let mut out = Map::with_capacity(n);
    for (k, v) in pairs.drain(..) {
        out.insert(k, v);
    }
    if out.len() < n {
        return Ok(without_room_for_twice::<ROOM>(out, n));
    }
    Ok(out)
}

/// A map read with a key given twice, made again at the size of the keys it has: its room for
/// each key given twice given back, as a map grown from none had none for it (FEEDBACK109.md,
/// Q-1704; branch feedback107-109).
#[cold]
#[inline(never)]
fn without_room_for_twice<const ROOM: bool>(out: Map, n: usize) -> Map {
    let mut exact = Map::with_capacity(out.len());
    for (k, v) in out {
        exact.insert(k, v);
    }
    if ROOM {
        JSON.with(|j| j.room.set(j.room.get().saturating_add(n.saturating_sub(exact.capacity()) * SMALL_ENTRY_BYTES)));
    }
    exact
}

fn fmt_float(f: f64) -> String {
    if JS_NUMBERS.with(|j| j.get()) {
        return js_number(f);
    }
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e16 {
        format!("{:.1}", f)
    } else {
        // Rust's `{}`, with the digit JavaScript takes on a tie (FEEDBACK55.md, Q-777; branch
        // feedback55): the same text, no exponent, `NaN`, `inf` and `-inf` as before.
        js_number(f)
    }
}

/// Up to 17 digits, with no zero at either end, and where the point goes: x = 0.digits × 10^n.
struct Digits {
    d: [u8; 32],
    k: usize,
    n: i32,
}

/// The shortest digits that give `f` (finite, not zero) back. Of two as short and as near, the
/// even one, as JavaScript's Number::toString takes it; Rust's `{}` takes the other, so
/// `1916218016406818.25` was `...818.3` here and `...818.2` in the browser (FEEDBACK55.md, Q-777;
/// branch feedback55). Read from serde_json's text (`1.5e-6`, `1e+16`, `0.001`, `2.0`), five
/// times as fast as Rust's `{:e}`, and the tie made sure of here.
fn shortest(f: f64) -> Digits {
    let mut text = [0u8; 40];
    let len = {
        let mut w = &mut text[..];
        let _ = serde_json::to_writer(&mut w, &f.abs());
        40 - w.len()
    };
    let t = &text[..len];
    let (mant, exp) = match t.iter().position(|&c| c == b'e') {
        Some(i) => (&t[..i], std::str::from_utf8(&t[i + 1..]).ok().and_then(|e| e.trim_start_matches('+').parse::<i32>().ok()).unwrap_or(0)),
        None => (t, 0),
    };
    let mut out = Digits { d: [0; 32], k: 0, n: 0 };
    let (mut point, mut lead, mut whole, mut zeros) = (false, true, 0i32, 0i32);
    for &c in mant {
        if c == b'.' {
            point = true;
        } else if lead && c == b'0' {
            zeros += point as i32;
        } else if out.k < out.d.len() {
            lead = false;
            whole += !point as i32;
            out.d[out.k] = c;
            out.k += 1;
        }
    }
    while out.k > 1 && out.d[out.k - 1] == b'0' {
        out.k -= 1;
    }
    out.n = if whole > 0 { whole } else { -zeros } + exp;
    if let Some((q, lower)) = tie_at(f) {
        let mut d = 0u128;
        for &c in &out.d[..out.k] {
            d = d * 10 + (c - b'0') as u128;
        }
        // Digits that end where the tie is are one of the two: the even one.
        if out.n - out.k as i32 == q && (d == lower || d == lower + 1) {
            let even = if lower % 2 == 0 { lower } else { lower + 1 };
            let text = even.to_string();
            out.n = text.len() as i32 + q;
            let text = text.trim_end_matches('0');
            out.d[..text.len()].copy_from_slice(text.as_bytes());
            out.k = text.len();
        }
    }
    out
}

/// Where `f` lies exactly halfway between two decimals of its shortest length that both give
/// it back: their last place, 10^q, and the lower as digits. That needs few binary digits after
/// the point, so a float almost never gets past the first test: x = m × 2^v (m odd) is halfway
/// between multiples of 10^q (q < 0) when v = q - 1, and both are near enough when 10^q is the
/// largest power of ten not above the spacing of floats there (2^e).
#[inline(always)]
fn tie_at(f: f64) -> Option<(i32, u128)> {
    let bits = f.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = (bits & ((1 << 52) - 1)) | (1 << 52);
    let e = biased - 1075;
    // floor(e × log10 2), for e < 0: e × log10 2 is never whole there.
    let q = -(((-e) * 78913) >> 18) - 1;
    // Below the normal floats the spacing is too fine for a short tie; inf and NaN have none.
    if e + mantissa.trailing_zeros() as i32 != q - 1 || biased == 0 || biased == 0x7ff || e >= 0 {
        return None;
    }
    tie_found(f, mantissa, q)
}

#[inline(never)]
fn tie_found(f: f64, mantissa: u64, q: i32) -> Option<(i32, u128)> {
    let tz = mantissa.trailing_zeros();
    let half = ((mantissa >> tz) as u128).checked_mul(5u128.checked_pow((-q) as u32)?)?;
    let lower = (half - 1) / 2;
    // At a power of two the floats below are closer together: both must give it back.
    let back = |d: u128| format!("{}e{}", d, q).parse::<f64>().ok() == Some(f.abs());
    (back(lower) && back(lower + 1)).then_some((q, lower))
}

/// A float in JSON as JavaScript writes it (`String(x)`): its shortest digits, with an exponent
/// from 1e21 up and below 1e-6, where serde_json's went to one from 1e16 and below 1e-5, so
/// `json.stringify` gave other text on each side; a whole one ends in `.0`, as before, so it
/// reads back as a float (FEEDBACK55.md, Q-781; branch feedback55). -0.0 stays `-0.0`, which
/// reads back as itself on both sides; inf and NaN are null, as JSON has neither.
fn json_float_into(f: f64, out: &mut Vec<u8>) {
    if !f.is_finite() {
        return out.extend_from_slice(b"null");
    }
    if f == 0.0 {
        return out.extend_from_slice(if f.is_sign_negative() { b"-0.0" } else { b"0.0" });
    }
    // serde_json's text is JavaScript's where there is no tie, but for the exponent it writes from
    // 1e16 and below 1e-5: kept as it is unless it has one of those (the usual case, three times
    // as fast as writing the digits again).
    if tie_at(f).is_none() {
        let start = out.len();
        let _ = serde_json::to_writer(&mut *out, &f);
        if (1e-4..1e15).contains(&f.abs()) {
            return;
        }
        let Some(at) = out[start..].iter().position(|&c| c == b'e') else { return };
        let e = std::str::from_utf8(&out[start + at + 1..]).ok().and_then(|e| e.trim_start_matches('+').parse::<i32>().ok());
        if e.is_some_and(|e| !(-7 < e && e < 21)) {
            return;
        }
        out.truncate(start);
    }
    let s = shortest(f);
    let (d, k, n) = (&s.d[..s.k], s.k as i32, s.n);
    if f < 0.0 {
        out.push(b'-');
    }
    if k <= n && n <= 21 {
        out.extend_from_slice(d);
        out.extend(std::iter::repeat_n(b'0', (n - k) as usize));
        out.extend_from_slice(b".0");
    } else if 0 < n && n <= 21 {
        out.extend_from_slice(&d[..n as usize]);
        out.push(b'.');
        out.extend_from_slice(&d[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.extend_from_slice(b"0.");
        out.extend(std::iter::repeat_n(b'0', (-n) as usize));
        out.extend_from_slice(d);
    } else {
        out.push(d[0]);
        if k > 1 {
            out.push(b'.');
            out.extend_from_slice(&d[1..]);
        }
        let _ = std::io::Write::write_fmt(out, format_args!("e{}{}", if n > 1 { "+" } else { "-" }, (n - 1).abs()));
    }
}

thread_local! {
    /// While the server renders a component, whose code also runs in the
    /// browser: floats are written as JavaScript writes them, so the page
    /// the server sends is the one the browser would make (see
    /// `js_numbers`).
    static JS_NUMBERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A server hides errors the program did not write: their text may hold an address
/// with its password, or a path. Turned into text they would lose the mark that says
/// so, and go out in a template string or `str()` with a 200, so here they are hidden
/// as they are turned into text, and said in the log (FEEDBACK26.md, Q-197; branch
/// feedback26-fixes). Not under `--watch`, where errors are shown to their author, and
/// not in a script, which has no visitors.
pub static HIDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// For `told`: text that goes to the log, not to a visitor.
    static TOLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Set once a server starts: what is for a script alone (`stdin`, `exit`) is refused then.
pub static SERVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn serving() -> bool {
    SERVING.load(std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    /// While a program's top level runs, as it loads: nothing follows a global yet (no live
    /// page, no cached view, no other request), so one may be changed where it is, as a
    /// local is. That is where a script does all it does (FEEDBACK29.md, Q-353; branch
    /// feedback29-fixes).
    static LOADING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn loading() -> bool {
    LOADING.with(|l| l.get())
}

/// Sets whether a program is loading on this thread; what it was.
pub fn set_loading(on: bool) -> bool {
    LOADING.with(|l| l.replace(on))
}

pub fn hiding() -> bool {
    HIDING_HERE.with(|h| h.get()).unwrap_or_else(|| HIDING.load(std::sync::atomic::Ordering::Relaxed)) && !TOLD.with(|t| t.get())
}

thread_local! {
    /// Whether errors are hidden on this thread alone, whatever `HIDING` says (`hiding_here`).
    static HIDING_HERE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `f`, run with errors hidden (or shown) on this thread alone, as a server in production (or
/// under `--watch`) hides them: for a test, which set `HIDING` for every test of its process and
/// hid what the others' errors said (found in review of FEEDBACK55.md; branch feedback55).
pub fn hiding_here<R>(on: bool, f: impl FnOnce() -> R) -> R {
    let was = HIDING_HERE.with(|h| h.replace(Some(on)));
    let r = f();
    HIDING_HERE.with(|h| h.set(was));
    r
}

/// `f`, which makes text that stays on this machine, with errors as they are. It
/// does not wait: another request on this thread must not run inside it.
pub fn told<R>(f: impl FnOnce() -> R) -> R {
    let was = TOLD.with(|t| t.replace(true));
    let r = f();
    TOLD.with(|t| t.set(was));
    r
}

/// Runs `f` writing floats as JavaScript does (or not), as it was after.
pub fn js_numbers<R>(on: bool, f: impl FnOnce() -> R) -> R {
    let was = JS_NUMBERS.with(|j| j.replace(on));
    let r = f();
    JS_NUMBERS.with(|j| j.set(was));
    r
}

/// `f` (finite) in exponent form from its shortest digits, the even one on a tie (`shortest`), as
/// `{:e}` writes it: a decimal made from a float is the browser's, where `{:e}` took the other
/// digit (`dec(1e15 + 0.3)` was ...0.3m here and ...0.2m there; FEEDBACK55.md, Q-777; found in
/// review). Zero is `0e0`.
pub fn shortest_e(f: f64) -> String {
    if f == 0.0 {
        return if f.is_sign_negative() { "-0e0" } else { "0e0" }.into();
    }
    let s = shortest(f);
    // SAFETY: digits only.
    let digits = unsafe { std::str::from_utf8_unchecked(&s.d[..s.k]) };
    let mut text = String::with_capacity(s.k + 8);
    if f < 0.0 {
        text.push('-');
    }
    text.push_str(&digits[..1]);
    if s.k > 1 {
        text.push('.');
        text.push_str(&digits[1..]);
    }
    text.push('e');
    text.push_str(&(s.n - 1).to_string());
    text
}

/// A number as the page writes it: `8` for 8.0, with no exponent. An infinity
/// is `inf`, as everywhere else on both sides (FEEDBACK16.md, Q-120; branch
/// feedback20-fixes).
pub fn js_number(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.into();
    }
    if f == 0.0 {
        return "0".into();
    }
    // The shortest digits that give f back, and where the point goes: f = 0.digits × 10^n,
    // the even one on a tie, as the browser writes it (FEEDBACK55.md, Q-777; branch feedback55).
    let s = shortest(f);
    // SAFETY: digits only.
    let (digits, k, n) = (unsafe { std::str::from_utf8_unchecked(&s.d[..s.k]) }, s.k as i32, s.n);
    let mut text = String::with_capacity(k.max(n).max(1 - n) as usize + 3);
    if f < 0.0 {
        text.push('-');
    }
    // Never in exponent form, on either side (FEEDBACK25.md, Q-309; branch
    // feedback26-fixes).
    if k <= n {
        text.push_str(digits);
        text.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n {
        text.push_str(&digits[..n as usize]);
        text.push('.');
        text.push_str(&digits[n as usize..]);
    } else {
        text.push_str("0.");
        text.extend(std::iter::repeat_n('0', (-n) as usize));
        text.push_str(digits);
    }
    text
}

/// A map's key and its colon, as `repr` writes them.
#[inline(never)]
fn key_into<O: Text>(k: &str, out: &mut O) {
    out.push_str(&fmt_key(k));
    out.push_str(": ");
}

/// An integer's digits, appended to `out`, with no `fmt` machinery.
#[inline]
pub fn int_into<O: Text>(n: i64, out: &mut O) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let mut m = n.unsigned_abs();
    loop {
        i -= 1;
        buf[i] = b'0' + (m % 10) as u8;
        m /= 10;
        if m == 0 {
            break;
        }
    }
    if n < 0 {
        out.push('-');
    }
    // SAFETY: ASCII digits.
    out.push_str(unsafe { std::str::from_utf8_unchecked(&buf[i..]) });
}

/// A text quoted as `serde_json::to_string` quotes it, `"a\"b\n"`, written into `out` (see
/// `scalar_repr`).
fn quoted_into<O: Text>(s: &str, out: &mut O) {
    let b = s.as_bytes();
    out.push('"');
    let mut done = 0;
    for (i, &c) in b.iter().enumerate() {
        let e: &str = match c {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0x08 => "\\b",
            0x0c => "\\f",
            0..=0x1f => "",
            _ => continue,
        };
        out.push_str(&s[done..i]);
        if e.is_empty() {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let u = [b'\\', b'u', b'0', b'0', HEX[(c >> 4) as usize], HEX[(c & 15) as usize]];
            // SAFETY: ASCII.
            out.push_str(unsafe { std::str::from_utf8_unchecked(&u) });
        } else {
            out.push_str(e);
        }
        done = i + 1;
    }
    out.push_str(&s[done..]);
    out.push('"');
}

fn fmt_key(k: &str) -> String {
    let mut chars = k.chars();
    let ident = chars.next().map_or(false, |c| c.is_alphabetic() || c == '_')
        && k.chars().all(|c| c.is_alphanumeric() || c == '_');
    if ident {
        k.to_string()
    } else {
        serde_json::to_string(k).unwrap_or_default()
    }
}

/// A JSON string of `s`, as serde_json writes it; `SCRIPT`: with `<`, `&`, U+2028 and U+2029
/// escaped too, as `interp::script_json` has it; where `HELD`, room made for all of it first,
/// false, and nothing written, where `--max-memory` refuses it (see `tree_json_into`).
fn json_str_as<const HELD: bool, const SCRIPT: bool>(s: &str, out: &mut Vec<u8>) -> bool {
    if !SCRIPT {
        if HELD {
            return json_str_held(s, out);
        }
        json_str_into(s, out);
        return true;
    }
    let special = |c: char| matches!(c, '"' | '\\' | '<' | '&' | '\u{2028}' | '\u{2029}') || (c as u32) < 0x20;
    if HELD {
        let n = 2 + s.chars().map(|c| match c {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            '<' | '&' | '\u{2028}' | '\u{2029}' => 6,
            c if (c as u32) < 0x20 => 6,
            c => c.len_utf8(),
        }).sum::<usize>();
        if !bytes_room(out, n) {
            return false;
        }
    }
    out.push(b'"');
    let mut done = 0;
    for (i, c) in s.char_indices() {
        if !special(c) {
            continue;
        }
        out.extend_from_slice(&s.as_bytes()[done..i]);
        let e: &[u8] = match c {
            '"' => b"\\\"",
            '\\' => b"\\\\",
            '\n' => b"\\n",
            '\r' => b"\\r",
            '\t' => b"\\t",
            '\u{8}' => b"\\b",
            '\u{c}' => b"\\f",
            '<' => b"\\u003c",
            '&' => b"\\u0026",
            '\u{2028}' => b"\\u2028",
            '\u{2029}' => b"\\u2029",
            _ => b"",
        };
        if e.is_empty() {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let b = c as u8;
            out.extend_from_slice(&[b'\\', b'u', b'0', b'0', HEX[(b >> 4) as usize], HEX[(b & 15) as usize]]);
        } else {
            out.extend_from_slice(e);
        }
        done = i + c.len_utf8();
    }
    out.extend_from_slice(&s.as_bytes()[done..]);
    out.push(b'"');
    true
}

/// The mark `json_into_within` puts before where it met a function.
const FUNCTION_IN_JSON: &str = "\u{1}fn";

/// What a held JSON text says where `--max-memory` stopped it (`json_into_held`).
const OVER_IN_JSON: &str = "\u{1}over";

/// How deep a value is shown, written as JSON or compared, at most: past it, `…`, null, or not
/// ordered. A list nested 50,000 deep, as code that nests from data makes it, overflowed the
/// stack of the request and stopped the server (FEEDBACK51.md, Q-661; branch feedback51-fixes).
pub const DEEPEST: usize = 10_000;

/// How far down a value the stack is looked at (`deeper`). A debug build's level takes about 3 KB of
/// stack: on a `parallel` call's child stack of 512 KB, a list 150 deep ran it out before the first
/// look at 256, and the server stopped; there the stack is looked at from 32 levels down. A release
/// build's is the constant 256, as before (coverage of 0.8.7, Q-1106; branch coverage-087).
const DEEP_FROM: usize = if cfg!(debug_assertions) { 32 } else { 256 };

/// Whether two values are the same, as `==` says: item by item, from a list of pairs still to
/// compare rather than by recursion, however deep they nest (Q-661).
pub fn equal(a: &Value, b: &Value) -> bool {
    use Value::*;
    // Two that hold no others, as `s[i] == "a"` and `n == 0` are, with no list of what is
    // left to compare: making one each time was a fifth of such a loop (FEEDBACK55.md, string
    // speed; branch feedback55).
    if !matches!((a, b), (List(_), List(_)) | (Map(_), Map(_)) | (Err(..), Err(..))) {
        return scalar_equal(a, b);
    }
    let mut todo = vec![(a, b)];
    while let Some((a, b)) = todo.pop() {
        let same = match (a, b) {
            (List(x), List(y)) => x.len() == y.len() && {
                todo.extend(x.iter().zip(y.iter()));
                true
            },
            (Map(x), Map(y)) => {
                x.len() == y.len()
                    && x.iter().all(|(k, v)| match y.get(k) {
                        Some(w) => {
                            todo.push((v, w));
                            true
                        }
                        None => false,
                    })
            }
            (Err(x, ..), Err(y, ..)) => {
                todo.push((x, y));
                true
            }
            _ => scalar_equal(a, b),
        };
        if !same {
            return false;
        }
    }
    true
}

#[inline]
fn scalar_equal(a: &Value, b: &Value) -> bool {
    use Value::*;
    match (a, b) {
        (Nil, Nil) => true,
        (Bool(x), Bool(y)) => x == y,
        (Int(x), Int(y)) => x == y,
        (Float(x), Float(y)) => x == y,
        // Exactly, as Python has it: through a float, 9007199254740993 == 9007199254740992.0
        // (FEEDBACK55.md, Q-787; branch feedback55).
        (Int(i), Float(f)) | (Float(f), Int(i)) => int_float_cmp(*i, *f) == Some(Ordering::Equal),
        (Dec(_), Int(_) | Float(_) | Dec(_)) | (Int(_) | Float(_), Dec(_)) => {
            dec_pair(a, b).map_or(false, |(x, y)| x == y)
        }
        (Str(x), Str(y)) => x == y,
        // Trusted CSS is the `str` it is, to `==` (FEEDBACK79.md, Q-1250; branch feedback72-81).
        (Css(x), Str(y) | Css(y)) | (Str(x), Css(y)) => x == y,
        (Html(x), Html(y)) => x == y,
        (Func(x), Func(y)) => Arc::ptr_eq(x, y),
        (Builtin(&(x, _)), Builtin(&(y, _))) => x == y,
        _ => false,
    }
}

/// Ordered values; None for those that are not (a decimal and a float
/// are not: one is exact, the other not).
pub fn compare(a: &Value, b: &Value) -> Option<Ordering> {
    compare_at(a, b, 0)
}

fn compare_at(a: &Value, b: &Value, depth: usize) -> Option<Ordering> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some(x.cmp(y)),
        (Value::Str(x), Value::Str(y)) => Some(x.cmp(y)),
        // Trusted CSS as the `str` it is (FEEDBACK79.md, Q-1250; branch feedback72-81).
        (Value::Css(x), Value::Str(y) | Value::Css(y)) | (Value::Str(x), Value::Css(y)) => Some(x.cmp(y)),
        (Value::Dec(x), Value::Dec(y)) => Some(x.cmp(*y)),
        (Value::Dec(x), Value::Int(y)) => Some(x.cmp(crate::decimal::Dec::from_i64(*y))),
        (Value::Int(x), Value::Dec(y)) => Some(crate::decimal::Dec::from_i64(*x).cmp(*y)),
        // Item by item, which is how to sort by several keys: `sort_by(rows, (r) =>
        // [r.a, r.b])` (FEEDBACK25.md, Q-320; branch feedback26-fixes).
        (Value::List(x), Value::List(y)) => compare_lists(x, y, depth),
        (Value::Float(x), Value::Float(y)) => x.partial_cmp(y),
        // An int and a float exactly, not the int made a float: `sort` put 9007199254740993
        // before 9007199254740992.0 (FEEDBACK55.md, Q-787; branch feedback55).
        (Value::Int(i), Value::Float(f)) => int_float_cmp(*i, *f),
        (Value::Float(f), Value::Int(i)) => int_float_cmp(*i, *f).map(Ordering::reverse),
        _ => None,
    }
}

/// `compare_at` of two lists, item by item, apart: in line, its growing of the stack kept
/// `compare_at` from being in line where `sort_by` compares text, +300 instructions on Fortunes.
/// On a new piece of stack where this one runs low: `parallel`'s 512 KB, in a debug build, did not
/// hold 10,000 levels (FEEDBACK51.md, Q-661; branch feedback86-89).
#[inline(never)]
fn compare_lists(x: &[Value], y: &[Value], depth: usize) -> Option<Ordering> {
    if depth > DEEPEST {
        return None;
    }
    for (p, q) in x.iter().zip(y.iter()) {
        match deeper(depth, || compare_at(p, q, depth + 1))? {
            Ordering::Equal => {}
            other => return Some(other),
        }
    }
    Some(x.len().cmp(&y.len()))
}

/// An int against a float, exactly (None for NaN), as Python compares them: the int as a float
/// decides it unless the two are the same float, and then the float is whole and within an
/// int's reach, or 2^63, above every int. Rounding keeps order, so `i as f64 < f` means `i < f`
/// (FEEDBACK55.md, Q-787; branch feedback55). The JIT compiles the same steps (src/jit.rs,
/// `int_float_cmp_ir`).
#[inline]
pub fn int_float_cmp(i: i64, f: f64) -> Option<Ordering> {
    let fi = i as f64;
    if fi < f {
        Some(Ordering::Less)
    } else if fi > f {
        Some(Ordering::Greater)
    } else if fi == f {
        Some(if f >= 9223372036854775808.0 { Ordering::Less } else { i.cmp(&(f as i64)) })
    } else {
        None
    }
}

/// `items` without those `==` calls equal to one kept before them, in order: `unique`
/// (FEEDBACK55.md, Q-791; branch feedback55). Each was compared with every one kept, and 20,000
/// took 1.4 s; here an item is looked for only among those kept under its key, which `==` gives
/// equal values alike and values that are not equal share only rarely, whatever a visitor sends.
/// Keys are made all the way down, from a stack, not by recursion (found in review: below 32
/// levels all lists had one key).
///
/// - Without a decimal in the list: a float by its bits (-0.0 as 0.0), an int by the float that
///   is exactly it (an int and a float are equal only exactly) or else by itself, text by itself,
///   lists item by item, maps pair by pair in any order.
/// - `==` is exact everywhere but between a float and a decimal: the float is its shortest text
///   as a decimal, rounded to 28 places, so `1e-30 == 0m` and `2^60 == 1152921504606847000m`,
///   though `1e-30 != 0`, `1e-30 != 2e-30` and `2^60 != 1152921504606847000`. With a decimal in
///   the list each number is keyed by the decimal it is equal to (past 2^53, by its nearest float,
///   which the ints, floats and decimals equal to it share). A float whose decimal does not give
///   it back (one below 1e-10 with too many digits for 28 places) is keyed by its bits instead,
///   or many unequal floats would share one key (found in review: `[k * 1e-40, 1m]` was
///   quadratic again); where it meets a small decimal it may be equal to, the item is also kept
///   under its key with each such float made its decimal, and the kinds there (float or decimal):
///   an item is looked for there among those whose kinds there differ from its own.
///
/// What holds NaN (or an answer) is equal to nothing: kept without a look. Keyed for the process,
/// text by SipHash, so a visitor's values cannot be made to share keys.
pub fn unique_of(items: &[Value]) -> Vec<Value> {
    use std::collections::HashMap;
    use std::hash::BuildHasher;
    type Fast<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<Hashed>>;
    static KEY: std::sync::OnceLock<(std::collections::hash_map::RandomState, u64)> = std::sync::OnceLock::new();
    let (key, seed) = KEY.get_or_init(|| {
        let k = std::collections::hash_map::RandomState::new();
        let seed = k.hash_one(0u8);
        (k, seed)
    });
    const END: u32 = u32::MAX;
    const TWO53: f64 = 9007199254740992.0;
    fn mix(h: u64, x: u64) -> u64 {
        // MurmurHash3's finish, after the two are put together.
        let mut x = (h.rotate_left(23) ^ x).wrapping_add(0x9e37_79b9_7f4a_7c15);
        x = (x ^ (x >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
        x = (x ^ (x >> 33)).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        x ^ (x >> 33)
    }
    // A float's bits, -0.0 as 0.0.
    fn bits(f: f64) -> u64 {
        (f + 0.0).to_bits()
    }
    enum Step<'a> {
        Val(&'a Value),
        Tok(u64),
    }
    // An item's keys: its own (`main`), the one with each float made its decimal (`canon`), and
    // the kinds of its small numbers that may meet (`pattern`, `small` of them).
    #[derive(Default)]
    struct Keys {
        main: u64,
        canon: u64,
        pattern: u64,
        small: u32,
        dec: bool,
        never: bool,
    }
    struct Walk<'a, 'v> {
        key: &'a std::collections::hash_map::RandomState,
        seed: u64,
        decs: bool,
        // The stack the walk goes by, kept from item to item.
        todo: Vec<Step<'v>>,
    }
    impl<'v> Walk<'_, 'v> {
        // A decimal's token: by its value, or past 2^53 by its nearest float.
        fn dec_tok(d: crate::decimal::Dec, key: &std::collections::hash_map::RandomState) -> u64 {
            let n = d.normalized();
            let (m, sc) = (n.mantissa(), n.scale());
            let big = 10i128.checked_pow(sc).and_then(|p| p.checked_mul(1 << 53)).is_some_and(|edge| m.unsigned_abs() >= edge as u128);
            if big {
                mix(31, bits(d.to_f64()))
            } else {
                mix(37, key.hash_one((m, sc)))
            }
        }
        // `|d| < 1e-10`: a decimal a float its text does not give back may be equal to.
        fn small_dec(d: crate::decimal::Dec) -> bool {
            let n = d.normalized();
            let sc = n.scale();
            n.mantissa() == 0 || (sc > 10 && n.mantissa().unsigned_abs() < 10u128.pow(sc - 10))
        }
        fn keys(&mut self, v: &'v Value) -> Keys {
            let mut k = Keys { main: self.seed, canon: self.seed, pattern: self.seed, ..Keys::default() };
            let mut todo = std::mem::take(&mut self.todo);
            todo.push(Step::Val(v));
            while let Some(step) = todo.pop() {
                let x = match step {
                    Step::Tok(t) => {
                        k.main = mix(k.main, t);
                        k.canon = mix(k.canon, t);
                        continue;
                    }
                    Step::Val(x) => x,
                };
                let (m, c) = match x {
                    Value::Nil => (1, 1),
                    Value::Bool(b) => (2 + *b as u64, 2 + *b as u64),
                    Value::Float(f) if f.is_nan() => {
                        k.never = true;
                        (0, 0)
                    }
                    Value::Float(f) if !self.decs => (mix(3, bits(*f)), mix(3, bits(*f))),
                    Value::Float(f) if f.abs() >= TWO53 || !f.is_finite() => (mix(31, bits(*f)), mix(31, bits(*f))),
                    Value::Float(f) => match crate::decimal::Dec::from_f64(*f) {
                        Some(d) if f.abs() >= 1e-10 || d.to_f64() == *f => {
                            let t = Self::dec_tok(d, self.key);
                            (t, t)
                        }
                        Some(d) => {
                            k.small += 1;
                            k.pattern = mix(k.pattern, 41);
                            (mix(43, bits(*f)), Self::dec_tok(d, self.key))
                        }
                        None => (mix(3, bits(*f)), mix(3, bits(*f))),
                    },
                    Value::Int(n) if !self.decs => {
                        let t = if (*n as f64) as i128 == *n as i128 { mix(3, bits(*n as f64)) } else { mix(7, *n as u64) };
                        (t, t)
                    }
                    Value::Int(n) => {
                        let t = if (*n as f64).abs() >= TWO53 { mix(31, bits(*n as f64)) } else { Self::dec_tok(crate::decimal::Dec::from_i64(*n), self.key) };
                        (t, t)
                    }
                    Value::Dec(d) => {
                        k.dec = true;
                        if Self::small_dec(*d) {
                            k.small += 1;
                            k.pattern = mix(k.pattern, 47);
                        }
                        let t = Self::dec_tok(*d, self.key);
                        (t, t)
                    }
                    Value::Str(s) | Value::Html(s) | Value::Css(s) => {
                        let t = self.key.hash_one(&**s);
                        (t, t)
                    }
                    Value::List(l) => {
                        todo.push(Step::Tok(53));
                        for item in l.iter().rev() {
                            todo.push(Step::Val(item));
                        }
                        (mix(11, l.len() as u64), mix(11, l.len() as u64))
                    }
                    Value::Map(m) => {
                        // In the order of the keys' hashes, so that any order of the pairs is one.
                        let mut pairs: Vec<(u64, &str, &Value)> = m.iter().map(|(name, x)| (self.key.hash_one(&**name), &**name, x)).collect();
                        pairs.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)));
                        todo.push(Step::Tok(59));
                        for (kh, _, x) in pairs.into_iter().rev() {
                            todo.push(Step::Val(x));
                            todo.push(Step::Tok(kh));
                        }
                        (mix(13, m.len() as u64), mix(13, m.len() as u64))
                    }
                    Value::Err(e, ..) => {
                        todo.push(Step::Tok(61));
                        todo.push(Step::Val(e));
                        (17, 17)
                    }
                    Value::Builtin(&(n, _)) => {
                        let t = self.key.hash_one(n);
                        (t, t)
                    }
                    Value::Func(f) => (Arc::as_ptr(f) as u64, Arc::as_ptr(f) as u64),
                    Value::Response(_) => {
                        k.never = true;
                        (19, 19)
                    }
                };
                k.main = mix(k.main, m);
                k.canon = mix(k.canon, c);
            }
            self.todo = todo;
            k
        }
    }
    let decs = items.iter().any(holds_dec);
    let mut walk = Walk { key, seed: *seed, decs, todo: Vec::new() };
    let mut out: Vec<Value> = Vec::new();
    // What is kept, by its own key: where each key's chain starts, and the next.
    let mut first: Fast<u64, u32> = Default::default();
    let mut next: Vec<u32> = Vec::new();
    // What is kept with small numbers that may meet, by its key with them made decimals: for
    // each kind of them, those kept.
    let mut groups: Fast<u64, Vec<(u64, Vec<u32>)>> = Default::default();
    for x in items {
        let k = walk.keys(x);
        if k.never {
            out.push(x.clone());
            next.push(END);
            continue;
        }
        let mut seen = false;
        let mut i = first.get(&k.main).copied().unwrap_or(END);
        while i != END && !seen {
            seen = equal(x, &out[i as usize]);
            i = next[i as usize];
        }
        if !seen && k.small > 0 {
            if let Some(kinds) = groups.get(&k.canon) {
                seen = kinds.iter().filter(|(p, _)| *p != k.pattern).any(|(_, kept)| kept.iter().any(|&i| equal(x, &out[i as usize])));
            }
        }
        if seen {
            continue;
        }
        let at = out.len() as u32;
        out.push(x.clone());
        next.push(END);
        // At the chain's start: the newest first, as good as any.
        if let Some(head) = first.insert(k.main, at) {
            next[at as usize] = head;
        }
        if k.small > 0 {
            let kinds = groups.entry(k.canon).or_default();
            match kinds.iter_mut().find(|(p, _)| *p == k.pattern) {
                Some((_, kept)) => kept.push(at),
                None => kinds.push((k.pattern, vec![at])),
            }
        }
    }
    out
}

/// Whether `v` holds a decimal anywhere, looked at from a stack.
fn holds_dec(v: &Value) -> bool {
    let mut todo = vec![v];
    while let Some(x) = todo.pop() {
        match x {
            Value::Dec(_) => return true,
            Value::List(l) => todo.extend(l.iter()),
            Value::Map(m) => todo.extend(m.values()),
            Value::Err(e, ..) => todo.push(e),
            _ => {}
        }
    }
    false
}

/// A hasher for keys made mixed already (`unique_of`).
#[derive(Default)]
pub struct Hashed(u64);

impl std::hash::Hasher for Hashed {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, b: &[u8]) {
        for x in b {
            self.0 = (self.0 << 8) | *x as u64;
        }
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = x;
    }
}

/// Two numbers as decimals, one at least a decimal: a float through its
/// shortest text, so `0.1m == 0.1` (as `dec(0.1) == 0.1m`).
fn dec_pair(a: &Value, b: &Value) -> Option<(crate::decimal::Dec, crate::decimal::Dec)> {
    let one = |v: &Value| match v {
        Value::Dec(d) => Some(*d),
        Value::Int(n) => Some(crate::decimal::Dec::from_i64(*n)),
        Value::Float(f) => crate::decimal::Dec::from_f64(*f),
        _ => None,
    };
    Some((one(a)?, one(b)?))
}

/// `json_str_into`, with room made for all of it first where `--max-memory` lets it be: false,
/// and nothing written, where it does not. A text with nothing to escape is looked at once, as
/// `json_str_into` looks at it; one with escapes is counted to its length first.
/// `f` one level further down a value: past 256 levels, on a new piece of stack when this one
/// has less than 256 KB left. A held level's frame is larger, and in a debug build a list 10,000
/// deep overflowed the stack in `json.stringify` before its depth was said (CI run 44128157640;
/// FEEDBACK71.md, Q-977; branch security). A shallow value pays one compare; a stack whose end is
/// not known is left as it was.
/// The hidden errors' walks use it too (`server::holds_hidden_at`; coverage of 0.8.7, Q-1110;
/// branch coverage-087).
#[inline(always)]
pub(crate) fn deeper<R>(level: usize, f: impl FnOnce() -> R) -> R {
    if level >= DEEP_FROM && crate::stack::remaining().is_some_and(|r| r < 256 << 10) {
        crate::stack::maybe_grow(256 << 10, 4 << 20, f)
    } else {
        f()
    }
}

/// `tree_json_into` one level down, through `deeper`: an island's props have no depth limit.
#[inline(always)]
fn tree_next<const HELD: bool, const SCRIPT: bool>(x: &Value, out: &mut Vec<u8>, island: bool, depth: usize) -> bool {
    deeper(depth, || x.tree_json_into::<HELD, SCRIPT>(out, island, depth))
}

fn json_str_held(s: &str, out: &mut Vec<u8>) -> bool {
    if s.bytes().all(|b| b >= 0x20 && b != b'"' && b != b'\\') {
        if !bytes_room(out, s.len() + 2) {
            return false;
        }
        out.push(b'"');
        out.extend_from_slice(s.as_bytes());
        out.push(b'"');
        return true;
    }
    let n = 2 + s.bytes().map(|b| match b {
        b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 2,
        0..=0x1f => 6,
        _ => 1,
    }).sum::<usize>();
    if !bytes_room(out, n) {
        return false;
    }
    let _ = serde_json::to_writer(&mut *out, s);
    true
}

/// A JSON string, escaped as `serde_json` escapes it.
fn json_str_into(s: &str, out: &mut Vec<u8>) {
    if s.bytes().all(|b| b >= 0x20 && b != b'"' && b != b'\\') {
        out.reserve(s.len() + 2);
        out.push(b'"');
        out.extend_from_slice(s.as_bytes());
        out.push(b'"');
    } else {
        let _ = serde_json::to_writer(&mut *out, s);
    }
}

// ---- environments ------------------------------------------------------

pub type Env = Arc<Scope>;

thread_local! {
    /// Ended scopes, for reuse (see `Scope::done`).
    static SPARE: std::cell::RefCell<Vec<Env>> = const { std::cell::RefCell::new(Vec::new()) };
}

const SPARE_SCOPES: usize = 64;

thread_local! {
    /// Large values whose scope ended, for the event loop to have freed on
    /// another thread (`defer_drops`); `None` where they are freed at once.
    static LATER: std::cell::RefCell<Option<Vec<Value>>> = const { std::cell::RefCell::new(None) };
}

/// From now on, large lists and maps that go out of scope on this thread are
/// kept for `deferred_drops` rather than freed: an event loop has them freed
/// by a thread with time to spare. (Rows read from the database were made on
/// such a thread, which also frees them fastest.)
pub fn defer_drops() {
    LATER.with(|l| *l.borrow_mut() = Some(Vec::new()));
}

/// How many items make a list or a map large enough to be freed on another thread (`drop_value`).
const DEFER_AT: usize = 256;

/// How many items `items` hold, theirs and their items' to `depth` 2, counted no further than
/// `DEFER_AT` (`drop_value`).
fn weight<'a>(items: impl Iterator<Item = &'a Value>, depth: u8) -> usize {
    let mut n = 0;
    for v in items {
        n += 1;
        if depth < 2 {
            n += match v {
                Value::List(l) => weight(l.iter(), depth + 1),
                Value::Map(m) => weight(m.values(), depth + 1),
                _ => 0,
            };
        }
        if n >= DEFER_AT {
            return n;
        }
    }
    n
}

/// The values kept since the last call, to be dropped elsewhere.
pub fn deferred_drops() -> Vec<Value> {
    LATER.with(|l| l.borrow_mut().as_mut().map(std::mem::take).unwrap_or_default())
}

/// A variable's value as its scope is used again (`Vars::clear`): one that holds nothing to free
/// (the first five kinds, so one comparison) let go as it is, inline, the rest by `drop_held`, one
/// call. 0.8.9's build had stopped inlining this, and each `let` in an interpreted loop paid a call
/// and Value's drop glue for an `int`, +17 instructions a time, `int histogram` +2.9%; telling
/// lists and maps apart here too cost a lambda's call +10 (FEEDBACK75.md, the 0.8.9 release
/// benchmark against 0.8.8; branch feedback75).
#[inline(always)]
fn drop_value(v: Value) {
    const _: () = assert!(!std::mem::needs_drop::<crate::decimal::Dec>());
    if matches!(v, Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Dec(_)) {
        std::mem::forget(v);
    } else {
        drop_held(v);
    }
}

/// `Arc::make_mut` for a list or a map changed where it is: its usual case, one owner, inline
/// wherever it is called, and the copy for a shared one apart. The generic `make_mut` was a call or
/// not as the build's code units fell, and 0.8.9's made it one in a compiled loop's
/// `m = set(m, k, get(m, k, 0) + 1)`, +18 instructions a time, `int histogram` +2.9%
/// (FEEDBACK75.md, the 0.8.9 release benchmark against 0.8.8; branch feedback75).
#[inline(always)]
pub(crate) fn sole<T: Clone>(a: &mut Arc<T>) -> &mut T {
    let p: *mut Arc<T> = a;
    // SAFETY: `p` is `a`, borrowed for the whole call. `get_mut`'s borrow of it ends where it gives
    // `None`, which the borrow checker does not yet see of a borrow returned on one path only.
    if let Some(v) = Arc::get_mut(unsafe { &mut *p }) {
        return v;
    }
    unshare(unsafe { &mut *p })
}

/// `sole` of a shared one: copied (`Arc::make_mut`).
#[cold]
#[inline(never)]
fn unshare<T: Clone>(a: &mut Arc<T>) -> &mut T {
    Arc::make_mut(a)
}

/// A value that may hold something to free let go (`drop_value`).
#[inline(never)]
fn drop_held(v: Value) {
    // Large: freed elsewhere it takes the loop no time. A small one is freed here: sent to another
    // thread, its blocks were freed there as another thread's, mimalloc's slow way, and a page
    // of 13 rows from SQLite (made on this thread) paid that each request (2026-11-09, the server
    // benchmark; it had been 8 items for a list and 16 for a map). Counted with what its items
    // hold, two levels down, so that a map of 30 days of 1,000 rows each is large still (found
    // in review).
    let large = match &v {
        Value::List(l) => Arc::strong_count(l) == 1 && weight(l.iter(), 0) >= DEFER_AT,
        Value::Map(m) => Arc::strong_count(m) == 1 && weight(m.values(), 0) >= DEFER_AT,
        _ => false,
    };
    if large {
        LATER.with(|l| match l.borrow_mut().as_mut() {
            Some(later) => later.push(v),
            None => drop(v),
        });
    }
}

/// Variables, and the scope around them. The parent link is fixed when the
/// scope is made, so looking a name up walks the chain without locking it.
pub struct Scope {
    vars: VarsCell,
    parent: Option<Env>,
}

impl Drop for Scope {
    /// Its variables freed as a list's items are, without recursion however deep what they hold
    /// nests: a chain of lambdas, each kept in the scope of the next, is as deep as a list
    /// (FEEDBACK49.md, Q-592; FEEDBACK51.md, Q-661; branch feedback86-89). A scope `done` keeps for
    /// reuse has none; the parent, as deep as the program's text nests, is let go of as before.
    fn drop(&mut self) {
        let vars = self.vars.vars.get_mut();
        if matches!(vars, Vars::Few([None, ..], more, _) if more.is_empty()) {
            return;
        }
        let vars = std::mem::replace(vars, Vars::few());
        let mut later: Vec<Value> = Vec::new();
        vars.free_into(0, &mut later);
        while let Some(v) = later.pop() {
            free_value(v, 0, &mut later);
        }
    }
}

impl Scope {
    /// `free_value` of a function's scope that was its last hold (`depth` as there): its variables
    /// one level down, emptied before it is dropped.
    fn free_into(mut self, depth: u32, later: &mut Vec<Value>) {
        let vars = std::mem::replace(self.vars.vars.get_mut(), Vars::few());
        drop(self);
        vars.free_into(depth, later);
    }
}

/// The lock on the globals' variables. Quillo code runs under the interpreter
/// lock, so this is never contended; unlike `std::sync::Mutex` (which on
/// some systems allocates an OS lock), it is one flag in place. A scope inside
/// them is reached only from Quillo code, which that lock has one thread at a
/// time running, and a name looked up from deep in a program would pay for this
/// at each scope on the way (see `Scope::vars`; FEEDBACK29.md; branch
/// feedback29-fixes).
struct VarsCell {
    locked: std::sync::atomic::AtomicBool,
    /// On a thread's list of scopes to look at again (`watch`), which holds it once more
    /// (FEEDBACK65.md, Q-941; branch feedback65). In the room `locked` leaves, so no larger.
    watched: std::sync::atomic::AtomicBool,
    vars: std::cell::UnsafeCell<Vars>,
}

// SAFETY: access goes through `lock`, which hands out one guard at a time, or through
// `inner`, under the interpreter lock.
unsafe impl Sync for VarsCell {}

struct VarsGuard<'a>(&'a VarsCell, bool);

impl VarsCell {
    fn new(vars: Vars) -> Self {
        VarsCell { locked: std::sync::atomic::AtomicBool::new(false), watched: std::sync::atomic::AtomicBool::new(false), vars: std::cell::UnsafeCell::new(vars) }
    }

    fn lock(&self) -> VarsGuard<'_> {
        use std::sync::atomic::Ordering::{Acquire, Relaxed};
        while self.locked.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
            std::hint::spin_loop();
        }
        VarsGuard(self, true)
    }

    #[inline(always)]
    fn inner(&self) -> VarsGuard<'_> {
        VarsGuard(self, false)
    }
}

impl std::ops::Deref for VarsGuard<'_> {
    type Target = Vars;
    fn deref(&self) -> &Vars {
        // SAFETY: the guard holds the flag, so no other reference exists.
        unsafe { &*self.0.vars.get() }
    }
}

impl std::ops::DerefMut for VarsGuard<'_> {
    fn deref_mut(&mut self) -> &mut Vars {
        // SAFETY: as above.
        unsafe { &mut *self.0.vars.get() }
    }
}

impl Drop for VarsGuard<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        if self.1 {
            self.0.locked.store(false, std::sync::atomic::Ordering::Release);
        }
    }
}

/// A function's or block's few variables are found fastest by comparing
/// names in order; the globals (every builtin and definition) by hashing.
enum Vars {
    /// The first few in place (no allocation besides the scope's own),
    /// then a vector.
    /// Last, a bit for each name it holds (`Sym::bit`): most scopes a name is looked for
    /// in do not have it, and this says so in one read.
    Few([Option<(Sym, Value)>; INLINE], Vec<(Sym, Value)>, u64),
    Many(HashMap<Sym, Value, BuildFx>),
}

const INLINE: usize = 4;

/// Past this many, a scope's variables move to a hash table.
const FEW: usize = 16;

impl Vars {
    fn few() -> Vars {
        Vars::Few([None, None, None, None], Vec::new(), 0)
    }

    #[inline]
    fn get(&self, name: Sym) -> Option<&Value> {
        match self {
            Vars::Few(_, _, bits) if *bits & name.bit() == 0 => None,
            Vars::Few(slots, more, _) => {
                for (n, v) in slots.iter().flatten() {
                    if *n == name {
                        return Some(v);
                    }
                }
                more.iter().find(|(n, _)| *n == name).map(|(_, x)| x)
            }
            Vars::Many(m) => m.get(&name),
        }
    }

    #[inline]
    fn get_mut(&mut self, name: Sym) -> Option<&mut Value> {
        match self {
            Vars::Few(_, _, bits) if *bits & name.bit() == 0 => None,
            Vars::Few(slots, more, _) => {
                for (n, v) in slots.iter_mut().flatten() {
                    if *n == name {
                        return Some(v);
                    }
                }
                more.iter_mut().find(|(n, _)| *n == name).map(|(_, x)| x)
            }
            Vars::Many(m) => m.get_mut(&name),
        }
    }

    #[inline]
    fn insert(&mut self, name: Sym, value: Value) {
        if let Some(slot) = self.get_mut(name) {
            *slot = value;
            return;
        }
        match self {
            Vars::Few(slots, more, bits) => {
                *bits |= name.bit();
                if let Some(free) = slots.iter_mut().find(|s| s.is_none()) {
                    *free = Some((name, value));
                } else if more.len() + INLINE < FEW {
                    more.push((name, value));
                } else {
                    let mut m: HashMap<Sym, Value, BuildFx> = slots.iter_mut().filter_map(|s| s.take()).chain(more.drain(..)).collect();
                    m.insert(name, value);
                    *self = Vars::Many(m);
                }
            }
            Vars::Many(m) => {
                m.insert(name, value);
            }
        }
    }

    /// Empties it, keeping its room, for a scope used again.
    #[inline]
    fn clear(&mut self) {
        match self {
            Vars::Few(slots, more, bits) => {
                *bits = 0;
                for s in slots.iter_mut() {
                    if let Some((_, v)) = s.take() {
                        drop_value(v);
                    }
                }
                if !more.is_empty() {
                    for (_, v) in more.drain(..) {
                        drop_value(v);
                    }
                }
            }
            Vars::Many(_) => *self = Vars::few(),
        }
    }

    /// Calls `f` with each value while it says go on; whether it always did. Plain loops: as
    /// `slots.iter().flatten().chain(more.iter()).all(...)`, whether `f` was inlined into it or
    /// called through `Chain::try_fold` for each value changed with code elsewhere, and with Q-1274's
    /// change a loop keeping a lambda in a `let` (`Scope::reuse_held`, `own`) took 5% more
    /// instructions (Q-1274, found reviewing the trusted CSS of FEEDBACK79.md's Q-1250, speed check;
    /// branch feedback72-81).
    fn each_value(&self, mut f: impl FnMut(&Value) -> bool) -> bool {
        match self {
            Vars::Few(slots, more, _) => {
                for (_, v) in slots.iter().flatten() {
                    if !f(v) {
                        return false;
                    }
                }
                for (_, v) in more.iter() {
                    if !f(v) {
                        return false;
                    }
                }
                true
            }
            Vars::Many(m) => m.values().all(f),
        }
    }

    /// Each value freed one level below `depth` (`free_value`).
    fn free_into(self, depth: u32, later: &mut Vec<Value>) {
        match self {
            Vars::Few(slots, more, _) => {
                for (_, v) in slots.into_iter().flatten() {
                    free_deeper(v, depth, later);
                }
                for (_, v) in more {
                    free_deeper(v, depth, later);
                }
            }
            Vars::Many(m) => {
                for (_, v) in m {
                    free_deeper(v, depth, later);
                }
            }
        }
    }

    fn entries(&self) -> Vec<(String, Value)> {
        match self {
            Vars::Few(slots, more, _) => slots.iter().flatten().chain(more.iter()).map(|(k, x)| (k.to_string(), x.clone())).collect(),
            Vars::Many(m) => m.iter().map(|(k, x)| (k.to_string(), x.clone())).collect(),
        }
    }
}

/// FxHash (as in rustc): much faster than the default SipHash for short
/// names. Only for names from the program's source, never for data from
/// requests, so it needs no protection against crafted collisions.
#[derive(Default, Clone, Copy)]
pub struct Fx(u64);

impl std::hash::Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            let w = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
            self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(K);
        }
        for &b in chunks.remainder() {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(K);
        }
    }

    fn write_u8(&mut self, b: u8) {
        self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline(always)]
    fn write_usize(&mut self, n: usize) {
        self.0 = (self.0.rotate_left(5) ^ n as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

pub type BuildFx = std::hash::BuildHasherDefault<Fx>;

impl Scope {
    pub fn root() -> Env {
        Arc::new(Scope { vars: VarsCell::new(Vars::Many(HashMap::default())), parent: None })
    }

    /// A root holding a copy of `of`'s variables: a world made once and started from many times,
    /// each run free to change its own (`run_script`'s; FEEDBACK72.md, Q-1013; branch
    /// feedback72-81). One table copied, where defining each name again hashed it again.
    pub fn root_copy(of: &Env) -> Env {
        let vars = match &*of.vars() {
            Vars::Many(m) => Vars::Many(m.clone()),
            Vars::Few(first, rest, bits) => Vars::Few(first.clone(), rest.clone(), *bits),
        };
        Arc::new(Scope { vars: VarsCell::new(vars), parent: None })
    }

    /// Its variables let go of, though others hold it: a world copied for one run (`root_copy`),
    /// to which that run may have given a function, whose scope holds the world back in turn.
    /// `upper = (x) => x` in a script kept its world, 9 KB, for good (FEEDBACK72.md, Q-1013,
    /// found in review; branch feedback72-81). Taken out under the lock, let go of after it: what
    /// they hold may hold this scope.
    pub fn forget(e: &Env) {
        let vars = std::mem::replace(&mut *e.vars(), Vars::Many(HashMap::default()));
        drop(vars);
    }

    pub fn child(parent: &Env) -> Env {
        if let Some(mut e) = SPARE.with(|s| s.borrow_mut().pop()) {
            if let Some(s) = Arc::get_mut(&mut e) {
                s.parent = Some(parent.clone());
                return e;
            }
        }
        Arc::new(Scope { vars: VarsCell::new(Vars::few()), parent: Some(parent.clone()) })
    }

    /// Ends a scope made with `child`. If nothing else holds it (no
    /// function made in it is still around), it is emptied and kept for the
    /// next `child`, saving an allocation per call, block and loop step.
    /// Held only by functions kept in its own variables (`let f = (x) => ...`), which
    /// nothing else holds, it is too: they held each other for ever (FEEDBACK65.md, Q-941;
    /// branch feedback65).
    pub fn done(mut e: Env) {
        let Some(s) = Arc::get_mut(&mut e) else {
            match quick(&e, true) {
                Quick::Plain => {}
                Quick::Outside => watch(e),
                Quick::Look => Scope::done_held(e),
            }
            return;
        };
        s.parent = None;
        s.vars.vars.get_mut().clear();
        SPARE.with(|sp| {
            let mut sp = sp.borrow_mut();
            if sp.len() < SPARE_SCOPES {
                sp.push(e);
            }
        });
    }

    /// A loop step's scope given its variable's next value, if nothing else holds it and it
    /// holds that variable alone: the value back if not, for `reuse` and `define`.
    #[inline]
    pub fn rebind(e: &mut Env, name: Sym, v: Value) -> Result<(), Value> {
        if Arc::strong_count(e) != 1 {
            return Err(v);
        }
        let mut vars = e.vars();
        match &mut *vars {
            Vars::Few([Some((n, slot)), None, None, None], more, _) if *n == name && more.is_empty() => {
                *slot = v;
                Ok(())
            }
            _ => Err(v),
        }
    }

    /// Empties a scope for another loop step, if nothing else holds it (a
    /// function made in the last step would): then it can be used again.
    pub fn reuse(e: &mut Env) -> bool {
        Scope::reuse_step(e, &mut false)
    }

    /// `reuse` for a loop that remembers, in `outside`, a step whose lambda something outside
    /// held (each kept in a list, say): its later steps are not looked at, at no cost, and are
    /// left as they were (FEEDBACK65.md, Q-941 review 2; branch feedback65).
    #[inline(always)]
    pub fn reuse_step(e: &mut Env, outside: &mut bool) -> bool {
        // Nothing takes a weak hold of a scope, so one owner is enough to know it.
        if Arc::strong_count(e) != 1 {
            if *outside {
                return false;
            }
            return match quick(e, false) {
                Quick::Plain => false,
                Quick::Outside => {
                    *outside = true;
                    false
                }
                Quick::Look => Scope::reuse_held(e, outside),
            };
        }
        e.vars().clear();
        true
    }

    /// `done` of a scope something else holds: if that is only functions kept in it, which
    /// nothing else holds, they are let go of and it is kept as `done` keeps one; if something
    /// outside holds them too (`return f`), it is looked at again later (FEEDBACK65.md, Q-941;
    /// branch feedback65).
    #[cold]
    #[inline(never)]
    fn done_held(mut e: Env) {
        // A record or list of its own holding a lambda made in it that is held besides (`return
        // acts.go`): listed at once, as `quick` lists `return f`, and the next look tells
        // (FEEDBACK65.md, Q-941 review of S2c, 1; branch feedback65).
        if boxed_outside(&e) {
            return watch(e);
        }
        match own(&e, 1) {
            Own::None => {}
            Own::Closed => {
                empty_own(&e);
                Scope::done(e);
            }
            Own::Outside(w) => watch_as(e, w),
            Own::Look => match ring(&e, 1) {
                Ring::Broken if Arc::get_mut(&mut e).is_some() => Scope::done(e),
                Ring::Held(w) => watch_as(e, w),
                _ => {}
            },
        }
    }

    /// `reuse` of a scope something else holds: as `done_held`, and then empty, it is used
    /// again. One held from outside is left as it was, at no cost and never listed: a loop that
    /// keeps each step's lambda in a list keeps them all (FEEDBACK65.md, Q-941 review 2; branch
    /// feedback65).
    #[cold]
    #[inline(never)]
    fn reuse_held(e: &mut Env, outside: &mut bool) -> bool {
        // Held from outside, whatever told it: the loop's later steps are not looked at either
        // (FEEDBACK65.md, Q-941 review of S2c, 2; branch feedback65).
        match own(e, 1) {
            Own::Closed => {
                empty_own(e);
                Arc::strong_count(e) == 1
            }
            Own::None => false,
            Own::Outside(_) => {
                *outside = true;
                false
            }
            Own::Look => match ring(e, 1) {
                Ring::Broken => Arc::strong_count(e) == 1,
                Ring::Held(_) => {
                    *outside = true;
                    false
                }
                Ring::None => false,
            },
        }
    }

    #[inline(always)]
    fn vars(&self) -> VarsGuard<'_> {
        if self.parent.is_some() {
            self.vars.inner()
        } else {
            self.vars.lock()
        }
    }
}

// ---- rings: a scope and the functions kept in it -------------------------------------------
//
// `let f = (x) => ...` keeps a function in a scope's variables, and the function holds the scope
// (its `env`): each held the other, so neither was freed when the scope ended, and what the scope
// held leaked on every call, a page's rows or an upload's bytes (FEEDBACK65.md, Q-941; branch
// feedback65). A function shares the variables it reads (it may assign them), so they stay where
// they are. When a scope ends still held, the holds are counted instead: if every hold on it, and
// on the functions and scopes between, comes from one of them, nothing else can reach any of them,
// and their variables are emptied, which no program can see.

/// The most scopes, the most functions, and the most lists and maps a ring is looked for among:
/// past them it is left as it was.
const RING: usize = 8;
/// The deepest inside a scope a function's own may be for it to be one of the scope's ring.
const RING_DEEP: usize = 16;
/// The most items of lists and maps looked through for a ring, all of them together; a list or
/// map longer than what is left is passed over whole, so a scope's 20,000 rows cost a look at
/// their length (FEEDBACK65.md, Q-941; branch feedback65). Under `DEFER_AT`, so that none of the
/// ring's lists is given to another thread to free.
const RING_ITEMS: usize = 128;

enum Ring {
    /// No function in its variables holds it.
    None,
    /// Some do, but something besides them holds it or one of them: what, to tell later.
    Held(Witness),
    /// Nothing besides them did: their variables are emptied.
    Broken,
}

/// Whether function `c` holds scope `s`: it was made in `s` or in a scope inside it.
#[inline]
fn holds(c: &Closure, s: *const Scope) -> bool {
    let mut y: &Scope = &c.env;
    for _ in 0..RING_DEEP {
        if std::ptr::eq(y, s) {
            return true;
        }
        match y.parent.as_deref() {
            Some(p) => y = p,
            None => return false,
        }
    }
    false
}

/// What a first glance at a scope still held at its end tells, at the cost of a few instructions
/// (FEEDBACK65.md, Q-941 review 2 and 3; branch feedback65).
#[derive(PartialEq)]
enum Quick {
    /// No function, and no list or map only its variable holds: no ring can go through them,
    /// the commonest (a call's that gives back a lambda).
    Plain,
    /// A function made in it, held besides: something outside holds its ring (`return f`, a
    /// list outside), or the function is kept twice, which the later looks tell.
    Outside,
    /// Something to look at (`Scope::done_held`).
    Look,
}

/// A glance at `e`'s variables, a few of them, which fill their places in order. Where a scope
/// `ending` holds a list or map besides such a lambda, the lambda's other hold may be the list's:
/// the scope is listed all the same, and the next look tells (FEEDBACK65.md, Q-941 review of S2c,
/// 1; branch feedback65).
#[inline(always)]
fn quick(e: &Env, ending: bool) -> Quick {
    // A scope `done` ends has a parent: no lock to take (`Scope::vars`).
    if e.parent.is_none() {
        return Quick::Look;
    }
    // A function made in it held besides; anything else to look at.
    let (mut out, mut look) = (false, false);
    match &*e.vars.inner() {
        Vars::Few(slots, more, _) => {
            for x in slots {
                match x {
                    None => break,
                    // Held besides, and by no other of these variables (`let g = f`).
                    Some((_, Value::Func(c)))
                        if std::ptr::eq(Arc::as_ptr(&c.env), Arc::as_ptr(e))
                            && Arc::strong_count(c) > 1
                            && slots.iter().flatten().filter(|(_, v)| matches!(v, Value::Func(d) if Arc::ptr_eq(c, d))).nth(1).is_none() =>
                    {
                        out = true
                    }
                    Some((_, Value::Func(_))) => look = true,
                    Some((_, v @ (Value::List(_) | Value::Map(_)))) => look |= !shared(v),
                    _ => {}
                }
            }
            if !more.is_empty() {
                return Quick::Look;
            }
        }
        Vars::Many(_) => return Quick::Look,
    }
    // Nothing else there could hold it: something outside does.
    match (out, look) {
        (true, false) => Quick::Outside,
        (true, true) if ending => Quick::Outside,
        (false, false) => Quick::Plain,
        _ => Quick::Look,
    }
}

/// Whether a list or map only one of `e`'s variables holds has, among its own items, a function
/// made in `e` that something else holds too. A few variables and items are looked at.
fn boxed_outside(e: &Env) -> bool {
    let s = Arc::as_ptr(e);
    let made = |x: &Value| matches!(x, Value::Func(c) if std::ptr::eq(Arc::as_ptr(&c.env), s) && Arc::strong_count(c) > 1);
    !e.vars().each_value(|v| match v {
        Value::Map(m) if Arc::strong_count(m) == 1 && m.len() <= RING => !m.values().any(made),
        Value::List(l) if Arc::strong_count(l) == 1 && l.len() <= RING => !l.iter().any(made),
        _ => true,
    })
}

/// Whether `v` is a list or map something else holds too.
#[inline]
fn shared(v: &Value) -> bool {
    match v {
        Value::List(l) => Arc::strong_count(l) != 1,
        Value::Map(m) => Arc::strong_count(m) != 1,
        _ => false,
    }
}

/// Whether a function in `e`'s own variables holds it, or one in a list or map only they hold
/// (`let acts = { save: () => ... }`), within `RING_ITEMS`: most scopes still held at their end
/// keep none. Apart, for that to cost little.
#[inline(never)]
fn keeps_own(e: &Env) -> bool {
    let s = Arc::as_ptr(e);
    let own = |v: &Value| matches!(v, Value::Func(c) if holds(c, s));
    let direct = match &*e.vars() {
        Vars::Few(slots, more, _) => slots.iter().flatten().any(|(_, v)| own(v)) || more.iter().any(|(_, v)| own(v)),
        Vars::Many(m) => m.values().any(own),
    };
    let mut left = RING_ITEMS;
    direct || !e.vars().each_value(|v| !boxes_own(v, s, &mut left))
}

/// What a first look at a scope still held at its end finds, in its own variables alone (`own`).
enum Own {
    /// No function in them holds it.
    None,
    /// Functions made in it, kept in them, and nothing else there that could hold one (no list
    /// or map, no function made inside it): every hold on them and on it is theirs and the
    /// caller's. Nothing outside can reach them.
    Closed,
    /// The same, but something besides holds it or one of them: a ring held from outside, and
    /// what was seen held, for the next look to tell nothing changed at a glance (FEEDBACK65.md,
    /// Q-955; branch feedback86-89).
    Outside(Witness),
    /// More than that, for `ring` to count.
    Look,
}

/// The commonest rings told at once, without `ring`'s walk: `let f = (x) => ...` in a body,
/// returned or not (FEEDBACK65.md, Q-941 review 3; branch feedback65). Exactly what `ring`
/// would find of such a scope, which holds no function made inside it, and no list or map but
/// those only it holds whose items, two levels down and `RING_ITEMS` of them in all, are plain
/// values, its functions or such lists and maps: a lambda kept beside a list of numbers, or in a
/// record with one (`{ go: (x) => ..., pad: range(120) }`), was walked by `ring` twice at its
/// first look, its lists and maps read each time (FEEDBACK65.md, Q-955; branch feedback86-89).
fn own(e: &Env, handles: usize) -> Own {
    let s = Arc::as_ptr(e);
    let mut fs: [(*const Arc<Closure>, usize); RING] = [(std::ptr::null(), 0); RING];
    let (mut n, mut deep, mut boxes) = (0, false, false);
    e.vars().each_value(|v| {
        match v {
            Value::Func(c) if std::ptr::eq(Arc::as_ptr(&c.env), s) => deep |= !own_held(&mut fs, &mut n, c),
            Value::Func(c) => deep |= holds(c, s),
            // Looked into below, shared or not (`shared_plain`).
            Value::List(_) | Value::Map(_) => boxes = true,
            _ => {}
        }
        // On to the end, to know whether one made in it is there (no `keeps_own` then).
        n < RING
    });
    if deep {
        return if n > 0 || keeps_own(e) { Own::Look } else { Own::None };
    }
    // Every hold counted from its variables alone: no list or map of it can hold more, as
    // `ring`'s first walk finds (FEEDBACK65.md, Q-955; branch feedback86-89).
    if n > 0 && own_closed(e, &fs[..n], handles) {
        return Own::Closed;
    }
    if boxes {
        // Held besides, or its functions only in its lists and maps (a record's): their holds
        // counted too, where they are plain enough; `ring` walks the rest.
        // The lists and maps inside them first passed over, as `ring` passes them: closed
        // without them, they hold nothing more (a record's long list beside its lambda unread).
        let (vars_fs, vars_n) = (fs, n);
        for nested in [false, true] {
            let (mut left, mut passed) = (RING_ITEMS, false);
            let counted = e.vars().each_value(|v| match v {
                Value::List(_) | Value::Map(_) if shared(v) => shared_plain(v, s, &mut left),
                Value::List(_) | Value::Map(_) => own_boxed(v, s, &mut fs, &mut n, &mut left, nested, &mut passed),
                _ => true,
            });
            if !counted {
                return if n > 0 || keeps_own(e) { Own::Look } else { Own::None };
            }
            if n > 0 && own_closed(e, &fs[..n], handles) {
                return Own::Closed;
            }
            if !passed {
                break;
            }
            (fs, n) = (vars_fs, vars_n);
        }
    }
    if n == 0 {
        return Own::None;
    }
    // The first held besides, as `Walk::closed` names it: while its count stays, so does the
    // verdict (FEEDBACK65.md, Q-955; branch feedback86-89).
    // SAFETY: the pointers are to handles in `e`'s variables, which nothing changes meanwhile.
    let held = fs[..n].iter().find(|&&(c, k)| {
        let c = unsafe { &*c };
        Arc::strong_count(c) != k || Arc::weak_count(c) != 0
    });
    Own::Outside(match held {
        Some(&(c, _)) => Witness::held(Value::Func(unsafe { &*c }.clone())),
        None if Arc::weak_count(e) == 0 => Witness::Scope(Arc::strong_count(e)),
        None => Witness::None,
    })
}

/// Whether the holds `fs` counts on its functions, and theirs on `e` besides `handles` of the
/// caller's and the watch list's, are every hold there is: nothing outside can reach them.
#[inline]
fn own_closed(e: &Env, fs: &[(*const Arc<Closure>, usize)], handles: usize) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    // SAFETY: the pointers are to handles in `e`'s variables, or in its lists and maps, which
    // nothing changes meanwhile.
    let theirs = fs.iter().all(|&(c, k)| {
        let c = unsafe { &*c };
        Arc::strong_count(c) == k && Arc::weak_count(c) == 0
    });
    let more = usize::from(e.vars.watched.load(Relaxed)) + handles;
    theirs && Arc::strong_count(e) == fs.len() + more && Arc::weak_count(e) == 0
}

/// `c`, a function made in the scope `own` looks at, counted once more; false past `RING` of them.
#[inline]
fn own_held(fs: &mut [(*const Arc<Closure>, usize); RING], n: &mut usize, c: &Arc<Closure>) -> bool {
    match fs[..*n].iter_mut().find(|f| Arc::ptr_eq(unsafe { &*f.0 }, c)) {
        Some(f) => f.1 += 1,
        None if *n == RING => return false,
        None => {
            fs[*n] = (c as *const Arc<Closure>, 1);
            *n += 1;
        }
    }
    true
}

/// Whether `v`, a list or map only its holder holds, holds nothing `own` cannot count: plain
/// values, functions made in `s` (counted in `fs`), and lists and maps of the same one level
/// further in (`nested`; else passed over and `passed` said), among the `left` items still to look
/// through (FEEDBACK65.md, Q-955; branch feedback86-89). A list or map something else holds too is passed over, as `own` passes one
/// over in the scope's own variables. Plain values at a glance, a list of 100 numbers costing
/// little more than its length.
fn own_boxed(v: &Value, s: *const Scope, fs: &mut [(*const Arc<Closure>, usize); RING], n: &mut usize, left: &mut usize, nested: bool, passed: &mut bool) -> bool {
    let mut each = |x: &Value, fs: &mut [(*const Arc<Closure>, usize); RING], n: &mut usize, left: &mut usize| match x {
        Value::Func(c) if std::ptr::eq(Arc::as_ptr(&c.env), s) => own_held(fs, n, c),
        Value::Func(c) => !holds(c, s),
        Value::List(_) | Value::Map(_) if shared(x) => shared_plain(x, s, left),
        Value::List(_) | Value::Map(_) if nested => own_boxed_in(x, s, fs, n, left),
        Value::List(_) | Value::Map(_) => {
            *passed = true;
            true
        }
        _ => false,
    };
    match v {
        Value::List(l) if l.len() <= *left => {
            *left -= l.len();
            for x in l.iter() {
                if boxes(x) && !each(x, fs, n, left) {
                    return false;
                }
            }
            true
        }
        Value::Map(m) if m.len() <= *left => {
            *left -= m.len();
            for x in m.values() {
                if boxes(x) && !each(x, fs, n, left) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

/// Empties a scope `own` found `Closed`.
fn empty_own(e: &Env) {
    // What other threads did before letting go of their holds, seen before anything is dropped.
    std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
    e.vars().clear();
}

/// Whether `v`, a list or map held by its holder alone, holds a function that holds `s`, itself
/// or in such a list or map inside it, among the `left` items still to look through.
fn boxes_own(v: &Value, s: *const Scope, left: &mut usize) -> bool {
    // Plain values passed over at a glance (FEEDBACK65.md, Q-941 review of S2c, 1; branch
    // feedback65).
    let look = |x: &Value, left: &mut usize| match x {
        Value::Func(c) => holds(c, s),
        Value::List(_) | Value::Map(_) => boxes_own(x, s, left),
        _ => false,
    };
    match v {
        Value::List(l) if Arc::strong_count(l) == 1 && l.len() <= *left => {
            *left -= l.len();
            l.iter().any(|x| look(x, left))
        }
        Value::Map(m) if Arc::strong_count(m) == 1 && m.len() <= *left => {
            *left -= m.len();
            m.values().any(|x| look(x, left))
        }
        _ => false,
    }
}

/// `own_boxed` of a list or map inside one: its items plain values or functions made in `s`.
fn own_boxed_in(v: &Value, s: *const Scope, fs: &mut [(*const Arc<Closure>, usize); RING], n: &mut usize, left: &mut usize) -> bool {
    let mut fine = |x: &Value, left: &mut usize| match x {
        Value::Func(c) if std::ptr::eq(Arc::as_ptr(&c.env), s) => own_held(fs, n, c),
        Value::Func(c) => !holds(c, s),
        Value::List(_) | Value::Map(_) => shared(x) && shared_plain(x, s, left),
        Value::Err(..) | Value::Response(_) => false,
        _ => true,
    };
    match v {
        Value::List(l) if l.len() <= *left => {
            *left -= l.len();
            l.iter().all(|x| fine(x, left))
        }
        Value::Map(m) if m.len() <= *left => {
            *left -= m.len();
            m.values().all(|x| fine(x, left))
        }
        _ => false,
    }
}

/// Whether `v`, a list or map something else holds too, cannot hold the scope `s` or its
/// functions: its items plain values or functions made elsewhere, among the `left` items still to
/// look through; one longer than that passed over, as `ring` passes it. A list or map another of
/// the scope's own lists or variables holds as well (`let m2 = m`) was passed over unlooked at, and
/// the lambda in it kept its scope for ever (found in review of FEEDBACK65.md's Q-955; branch
/// feedback86-89): one that may hold them goes to `ring`, which counts its holds.
fn shared_plain(v: &Value, s: *const Scope, left: &mut usize) -> bool {
    let plain = |x: &Value| match x {
        Value::Func(c) => !holds(c, s),
        Value::List(_) | Value::Map(_) | Value::Err(..) | Value::Response(_) => false,
        _ => true,
    };
    match v {
        Value::List(l) if l.len() <= *left => {
            *left -= l.len();
            l.iter().all(plain)
        }
        Value::Map(m) if m.len() <= *left => {
            *left -= m.len();
            m.values().all(plain)
        }
        _ => true,
    }
}

/// The address and the strong count of list or map `v`.
fn boxed(v: &Value) -> (*const u8, usize) {
    match v {
        Value::List(l) => (Arc::as_ptr(l) as *const u8, Arc::strong_count(l)),
        Value::Map(m) => (Arc::as_ptr(m) as *const u8, Arc::strong_count(m)),
        _ => (std::ptr::null(), 0),
    }
}

/// A look for a ring through scope `s`: its scopes (`s` first), each with the holds on it from
/// inside; its functions, each with the holds on it; and, when the look goes into them, the lists
/// and maps that hold some of the functions, each with the holds on it. Pointers to the handles
/// and values the ring's own scopes, functions and lists keep, which nothing changes while it
/// looks (the interpreter lock).
struct Walk {
    s: *const Scope,
    scopes: [(*const Env, usize); RING],
    ns: usize,
    funcs: [(*const Arc<Closure>, usize); RING],
    nf: usize,
    boxes: [(*const Value, usize); RING],
    nb: usize,
    /// Items of lists and maps still to look through.
    left: usize,
    /// False once the ring is larger than the arrays.
    room: bool,
    /// Into the lists and maps in lists and maps too (`ring`'s third walk), and whether one was
    /// passed over for want of it.
    nested: bool,
    passed: bool,
}

impl Walk {
    fn new(e: &Env) -> Walk {
        let mut w = Walk {
            s: Arc::as_ptr(e),
            scopes: [(std::ptr::null(), 0); RING],
            ns: 1,
            funcs: [(std::ptr::null(), 0); RING],
            nf: 0,
            boxes: [(std::ptr::null(), 0); RING],
            nb: 0,
            left: RING_ITEMS,
            room: true,
            nested: false,
            passed: false,
        };
        w.scopes[0].0 = e as *const Env;
        w
    }

    /// The variables of each of the ring's scopes, those found on the way too; into lists and
    /// maps if `deep`.
    fn scan(&mut self, deep: bool) {
        let mut i = 0;
        while i < self.ns && self.room {
            // SAFETY: as above, for this and each pointer read below.
            let x: &Env = unsafe { &*self.scopes[i].0 };
            x.vars().each_value(|v| {
                self.visit(v, deep);
                self.room
            });
            i += 1;
        }
    }

    /// Whether `v` is or holds one of the ring's functions; each hold found counted.
    fn visit(&mut self, v: &Value, deep: bool) -> bool {
        match v {
            Value::Func(c) => self.func(c),
            Value::List(_) | Value::Map(_) if deep => self.boxing(v),
            _ => false,
        }
    }

    fn func(&mut self, c: &Arc<Closure>) -> bool {
        if let Some(f) = self.funcs[..self.nf].iter_mut().find(|f| Arc::ptr_eq(unsafe { &*f.0 }, c)) {
            f.1 += 1;
            return true;
        }
        if !holds(c, self.s) {
            return false;
        }
        if self.nf == RING {
            self.room = false;
            return false;
        }
        self.funcs[self.nf] = (c as *const Arc<Closure>, 1);
        self.nf += 1;
        // The scopes from the function's own out to `s`, those not in the ring yet.
        let mut y: &Env = &c.env;
        while !std::ptr::eq(Arc::as_ptr(y), self.s) && !self.scopes[..self.ns].iter().any(|z| Arc::ptr_eq(unsafe { &*z.0 }, y)) {
            if self.ns == RING {
                self.room = false;
                return false;
            }
            self.scopes[self.ns] = (y as *const Env, 0);
            self.ns += 1;
            y = y.parent.as_ref().expect("a scope inside `s`");
        }
        true
    }

    /// List or map `v`: one of the ring's if it holds one of its functions, itself or in a list
    /// or map inside it (FEEDBACK65.md, Q-941; branch feedback65).
    fn boxing(&mut self, v: &Value) -> bool {
        let (at, _) = boxed(v);
        if let Some(b) = self.boxes[..self.nb].iter_mut().find(|b| boxed(unsafe { &*b.0 }).0 == at) {
            b.1 += 1;
            return true;
        }
        let len = match v {
            Value::List(l) => l.len(),
            Value::Map(m) => m.len(),
            _ => return false,
        };
        if len > self.left {
            return false;
        }
        if self.nb == RING {
            self.room = false;
            return false;
        }
        self.left -= len;
        let k = self.nb;
        self.boxes[k] = (v as *const Value, 1);
        self.nb += 1;
        let mut any = false;
        // Plain values passed over at a glance (FEEDBACK65.md, Q-941 review of S2c, 1; branch
        // feedback65).
        let nested = self.nested;
        let mut passed = false;
        let mut each = |x: &Value| match x {
            Value::Func(_) => any |= self.visit(x, true),
            Value::List(_) | Value::Map(_) if nested => any |= self.visit(x, true),
            Value::List(_) | Value::Map(_) => passed = true,
            _ => {}
        };
        match v {
            Value::List(l) => l.iter().for_each(&mut each),
            Value::Map(m) => m.values().for_each(&mut each),
            _ => {}
        }
        self.passed |= passed;
        // None of the ring's in it: not one of it (nor any inside it, each let go of the same way).
        if !any {
            self.nb = k;
        }
        any && self.room
    }

    /// Whether every hold on the ring's functions, lists and scopes is from inside it, besides
    /// `handles` of the caller's on `s` and the watch list's on each marked scope.
    fn closed(&mut self, handles: usize) -> Result<(), Witness> {
        use std::sync::atomic::Ordering::Relaxed;
        fn held(scopes: &mut [(*const Env, usize)], y: &Env) {
            if let Some(z) = scopes.iter_mut().find(|z| Arc::ptr_eq(unsafe { &*z.0 }, y)) {
                z.1 += 1;
            }
        }
        let ns = self.ns;
        // Each function's on its scope, each scope's but `s`'s on the one around it.
        for k in 0..self.nf {
            let c: &Arc<Closure> = unsafe { &*self.funcs[k].0 };
            held(&mut self.scopes[..ns], &c.env);
        }
        for k in 1..ns {
            let y: &Env = unsafe { &*self.scopes[k].0 };
            held(&mut self.scopes[..ns], y.parent.as_ref().expect("a scope inside `s`"));
        }
        // The first held besides is the witness: while its count stays, so does the verdict.
        for &(c, n) in &self.funcs[..self.nf] {
            let c = unsafe { &*c };
            if Arc::strong_count(c) != n || Arc::weak_count(c) != 0 {
                return Err(Witness::held(Value::Func(c.clone())));
            }
        }
        for &(v, n) in &self.boxes[..self.nb] {
            let v = unsafe { &*v };
            let weak = match v {
                Value::List(l) => Arc::weak_count(l),
                Value::Map(m) => Arc::weak_count(m),
                _ => 1,
            };
            if boxed(v).1 != n || weak != 0 {
                return Err(Witness::held(v.clone()));
            }
        }
        for (k, &(y, n)) in self.scopes[..ns].iter().enumerate() {
            let y = unsafe { &*y };
            let more = usize::from(y.vars.watched.load(Relaxed)) + if k == 0 { handles } else { 0 };
            if Arc::strong_count(y) != n + more || Arc::weak_count(y) != 0 {
                // The caller's hold on `s` goes to the list with it, so the count stays.
                return Err(if k == 0 {
                    Witness::Scope(Arc::strong_count(y))
                } else {
                    let y = y.clone();
                    let n = Arc::strong_count(&y);
                    Witness::Inner(y, n)
                });
            }
        }
        Ok(())
    }

    /// Empties the ring's scopes, each where it is, those inside `e` held meanwhile: emptying one
    /// drops functions and lists, and with them their holds on the others. (`e` the caller holds.)
    fn empty(&self, e: &Env) {
        // What other threads did before letting go of their holds, seen before anything is dropped.
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        if self.ns == 1 {
            e.vars().clear();
            return;
        }
        let mut inside: [Option<Env>; RING] = [const { None }; RING];
        for k in 1..self.ns {
            inside[k] = Some(unsafe { &*self.scopes[k].0 }.clone());
        }
        e.vars().clear();
        for y in inside.iter().flatten() {
            y.vars().clear();
        }
    }
}

/// A ring through `e`, which `handles` of the caller's hold besides (the watch list's hold is
/// counted by the mark), broken if nothing else holds any of it. Run under the interpreter lock,
/// as all that runs Quillo code: off it values are only dropped, so a count seen equal to the
/// holds from inside stays so. Lists and maps are looked into only when the plain count fails.
#[cold]
#[inline(never)]
fn ring(e: &Env, handles: usize) -> Ring {
    RING_WALKS.with(|n| n.set(n.get() + 1));
    let mut w = Walk::new(e);
    w.scan(false);
    if w.room && w.nf > 0 && w.closed(handles).is_ok() {
        w.empty(e);
        return Ring::Broken;
    }
    // A list or map of the ring's may hold the holds not found (FEEDBACK65.md, Q-941; branch
    // feedback65): the scope's own first, then those inside them, so that a record's long list of
    // plain values beside its lambda is not read (review of S2c, 1).
    for nested in [false, true] {
        let mut w = Walk::new(e);
        w.nested = nested;
        w.scan(true);
        if !w.room || w.nf == 0 {
            if nested {
                return Ring::None;
            }
            continue;
        }
        match w.closed(handles) {
            Ok(()) => {
                w.empty(e);
                return Ring::Broken;
            }
            // Nothing passed over: the walk into them would see the same. Otherwise its witness
            // goes before the next walk, which counts holds.
            Err(found) if !w.passed || nested => return Ring::Held(found),
            Err(_) => {}
        }
    }
    Ring::None
}

thread_local! {
    /// `ring`'s walks on this thread, for the tests that count them (`ring_walks`).
    static RING_WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times `ring` walked a scope on this thread: what the tests of FEEDBACK65.md's Q-955
/// count (branch feedback86-89).
#[doc(hidden)]
pub fn ring_walks() -> u64 {
    RING_WALKS.with(|n| n.get())
}

/// What made a listed scope's last look find its ring held from outside, so that the next look
/// can tell nothing changed without walking it again, lists and all: one of its functions, lists
/// or inner scopes held, with its count (the witness's own hold in it), or the scope's own count
/// (FEEDBACK65.md, Q-941 review of S2c, 1; branch feedback65).
enum Witness {
    None,
    Scope(usize),
    Value(Value, usize),
    Inner(Env, usize),
}

impl Witness {
    fn held(v: Value) -> Witness {
        let n = Witness::count(&v);
        Witness::Value(v, n)
    }

    fn count(v: &Value) -> usize {
        match v {
            Value::Func(c) => Arc::strong_count(c),
            _ => boxed(v).1,
        }
    }

    /// Whether what it saw is as it was: then so is the verdict.
    fn same(&self, e: &Env) -> bool {
        match self {
            Witness::None => false,
            Witness::Scope(n) => Arc::strong_count(e) == *n,
            Witness::Value(v, n) => Witness::count(v) == *n,
            Witness::Inner(y, n) => Arc::strong_count(y) == *n,
        }
    }
}

/// Scopes in a ring that something outside still held when they ended (`return f`, a stream's
/// function), with a hold each, looked at again a few at a time, from where the last look
/// stopped: `LOOK_EACH` each time one is listed, and `LOOK_TICK` a second from a server's event
/// loop (`look_again`), so that a server gone quiet frees them too, and no call waits on a look
/// over all of them (FEEDBACK65.md, Q-941 review 1 and 5; branch feedback65). Each is freed
/// once nothing outside holds its ring.
struct Watched {
    /// Each with what its last look saw held, if it saw one (boxed: most have none, and the
    /// list moves its items).
    list: Vec<(Env, Option<Box<Witness>>)>,
    /// Where the next look starts.
    at: usize,
}

/// Scopes looked at again each time one is listed: more than come, so the list never holds more
/// than those held from outside and a few.
const LOOK_EACH: usize = 2;
/// Scopes looked at again each second by an event loop, at most, and for at most `LOOK_TIME`:
/// the rest wait for the next second (FEEDBACK65.md, Q-941 review of S2c, 3; branch feedback65).
const LOOK_TICK: usize = 1024;
const LOOK_TIME: std::time::Duration = std::time::Duration::from_micros(300);

impl Drop for Watched {
    /// At the thread's end its list is left, not dropped: there, off the interpreter lock, a hold
    /// would go without its mark, and a ring looked at elsewhere would count it. Those rings stay,
    /// as all did before.
    fn drop(&mut self) {
        for e in self.list.drain(..) {
            std::mem::forget(e);
        }
    }
}

thread_local! {
    static WATCHED: std::cell::RefCell<Watched> = const { std::cell::RefCell::new(Watched { list: Vec::new(), at: 0 }) };
}

/// Puts `e`, in a ring something outside holds, on this thread's list with its hold, unless on
/// one, and looks again at a few.
fn watch(e: Env) {
    // Told by its first look, when it is still held then: most are not.
    watch_as(e, Witness::None)
}

/// `watch`, with what its last look saw held.
fn watch_as(e: Env, seen: Witness) {
    use std::sync::atomic::Ordering::Relaxed;
    if e.vars.watched.load(Relaxed) {
        return;
    }
    // The look first, so that it is not spent on this one, which something outside holds now.
    look(LOOK_EACH, None);
    e.vars.watched.store(true, Relaxed);
    let seen = (!matches!(seen, Witness::None)).then(|| Box::new(seen));
    WATCHED.with(|w| w.borrow_mut().list.push((e, seen)));
}

/// A second's look at this thread's listed scopes, from an event loop holding the interpreter
/// lock between requests (FEEDBACK65.md, Q-941 review 1; branch feedback65).
pub fn look_again() {
    look(LOOK_TICK, Some(std::time::Instant::now() + LOOK_TIME));
}

/// Looks again at up to `n` listed scopes, from where the last look stopped: one still held
/// from outside stays; one held by the list alone, no ring any more, or whose ring is now closed
/// (emptied) is let go of, its mark first.
fn look(n: usize, until: Option<std::time::Instant>) {
    use std::sync::atomic::Ordering::Relaxed;
    for k in 0..n {
        if k % 16 == 15 && until.is_some_and(|t| std::time::Instant::now() >= t) {
            return;
        }
        // Taken out while it is looked at, with the list's hold.
        let taken = WATCHED.with(|w| {
            let mut w = w.borrow_mut();
            if w.list.is_empty() {
                return None;
            }
            if w.at >= w.list.len() {
                w.at = 0;
            }
            let at = w.at;
            Some(w.list.swap_remove(at))
        });
        let Some((e, seen)) = taken else { return };
        // Kept (with what it saw held, if anything), or let go of.
        let keep: Option<Option<Box<Witness>>> = if Arc::strong_count(&e) == 1 {
            None
        } else if seen.as_ref().is_some_and(|w| w.same(&e)) {
            Some(seen)
        } else {
            // Let go of before the look, which counts holds.
            drop(seen);
            match own(&e, 0) {
                Own::Outside(Witness::None) => Some(None),
                Own::Outside(w) => Some(Some(Box::new(w))),
                Own::Closed => {
                    empty_own(&e);
                    None
                }
                Own::None => None,
                Own::Look => match ring(&e, 0) {
                    Ring::Held(w) => Some(Some(Box::new(w))),
                    _ => None,
                },
            }
        };
        if let Some(seen) = keep {
            // Back where it was, and the look goes on after it.
            WATCHED.with(|w| {
                let mut w = w.borrow_mut();
                w.list.push((e, seen));
                let last = w.list.len() - 1;
                let at = w.at.min(last);
                w.list.swap(at, last);
                w.at = at + 1;
            });
        } else {
            e.vars.watched.store(false, Relaxed);
            done_out(e);
        }
    }
}

/// A listed scope let go of: kept for the next scope as `done` keeps one, and the scope around it
/// too when nothing else holds that now (the call's whose body it was), so that a function giving
/// back its kept lambda costs the next call no allocation.
fn done_out(mut e: Env) {
    let Some(s) = Arc::get_mut(&mut e) else { return Scope::done(e) };
    let around = s.parent.take();
    Scope::done(e);
    if let Some(p) = around.filter(|p| Arc::strong_count(p) == 1 && p.parent.is_some()) {
        Scope::done(p);
    }
}

/// The scope around `env`, if any.
pub fn scope_parent(env: &Env) -> Option<&Env> {
    env.parent.as_ref()
}

/// The variables defined directly in a scope (not its parents).
pub fn scope_vars(env: &Env) -> Vec<(String, Value)> {
    env.vars().entries()
}

#[inline]
pub fn lookup(env: &Env, name: impl Name) -> Option<Value> {
    let name = name.known()?;
    let mut cur: &Scope = env;
    loop {
        if let Some(v) = cur.vars().get(name) {
            if is_page_state(v) {
                return Some(page_value(cur, name, v));
            }
            return Some(v.clone());
        }
        cur = cur.parent.as_deref()?;
    }
}

// ---- page states (FEEDBACK68.md; branch global-state) ----------------------------------------
//
// `state cart = []` at the top is the page's: one value for each request, never the globals'.
// Its slot in the globals holds this builtin, and a read or a write of it goes to the request's
// own values, kept by the thread that runs the request, by the globals they are of (a mounted
// program's are its own) and the name.

/// The builtin a page state's slot holds.
pub const PAGE_STATE: &str = "__page_state";

fn page_marker(_: &mut Interp, _: Vec<Value>, line: u32) -> Result<Value, Ctrl> {
    Err(Ctrl::Error(Box::new(crate::error::QuilloError::new("a page's state is not a function", line))))
}

/// What a page state's slot in the globals holds.
pub fn page_state_marker() -> Value {
    Value::Builtin(&(PAGE_STATE, page_marker))
}

/// Whether `name` in `env` is a page state, asked of its slot (a read gives the request's value).
pub fn page_state_named(env: &Env, name: impl Name) -> bool {
    let Some(name) = name.known() else { return false };
    let mut cur: &Scope = env;
    loop {
        if let Some(v) = cur.vars().get(name) {
            return is_page_state(v);
        }
        match cur.parent.as_deref() {
            Some(p) => cur = p,
            None => return false,
        }
    }
}

#[inline]
pub fn is_page_state(v: &Value) -> bool {
    matches!(v, Value::Builtin(&(n, _)) if n == PAGE_STATE)
}

/// A request's page states (none: a request for no page), and how many reads of one it has made:
/// a view whose render read one is not cached, and a component whose render read one starts with
/// the page.
#[derive(Default)]
struct PageRequest {
    values: Option<HashMap<(usize, Sym), Value>>,
    reads: u64,
}

thread_local! {
    /// By request (`httpd::request_number`): requests are tasks that share a thread, one running
    /// while another waits (`sleep`, a password's hash, a fetch), and a value kept for the thread
    /// went to the request that ran next (found in review: four visitors got one's name, and a
    /// server fn's call made a waiting page's read fail). A `parallel` call's tasks are the
    /// request's. Taken away when the request ends (`page_end`).
    static PAGE: std::cell::RefCell<HashMap<usize, PageRequest>> = std::cell::RefCell::new(HashMap::new());
}

fn page_here<R>(f: impl FnOnce(&mut PageRequest) -> R) -> R {
    let n = crate::httpd::request_number();
    PAGE.with(|p| f(p.borrow_mut().entry(n).or_default()))
}

/// The request's value of a page state; outside a request for a page, the slot as it is (which
/// `Interp::eval` says runs for no page).
#[cold]
fn page_value(root: &Scope, name: Sym, slot: &Value) -> Value {
    page_here(|r| {
        r.reads += 1;
        r.values.as_ref().and_then(|m| m.get(&(root as *const Scope as usize, name)).cloned())
    })
    .unwrap_or_else(|| slot.clone())
}

/// Starts the running request's page states afresh (`Some`), or says it is for no page (`None`).
pub fn page_begin(values: Option<Vec<(Env, Sym, Value)>>) {
    let values = values.map(|vs| vs.into_iter().map(|(g, n, v)| ((&*g as *const Scope as usize, n), v)).collect());
    page_here(|r| *r = PageRequest { values, reads: 0 });
}

/// The running request's page states, taken out (none left), to be put back by `page_restore`:
/// what runs in between (the version a save replaced, rendering for a print) has its own.
pub struct PageSaved(Option<PageRequest>);

pub fn page_take() -> PageSaved {
    let n = crate::httpd::request_number();
    PageSaved(PAGE.with(|p| p.borrow_mut().remove(&n)))
}

pub fn page_restore(saved: PageSaved) {
    let n = crate::httpd::request_number();
    PAGE.with(|p| match saved.0 {
        Some(r) => {
            p.borrow_mut().insert(n, r);
        }
        None => {
            p.borrow_mut().remove(&n);
        }
    });
}

/// The request numbered `n` has ended: its page states go.
pub fn page_end(n: usize) {
    PAGE.with(|p| {
        if let Ok(mut m) = p.try_borrow_mut() {
            m.remove(&n);
        }
    });
}

/// The running request's reads of page states so far.
pub fn page_reads() -> u64 {
    let n = crate::httpd::request_number();
    PAGE.with(|p| p.borrow().get(&n).map_or(0, |r| r.reads))
}

/// The running request's page states of `globals`, by name, for the page to carry.
pub fn page_values(globals: &Env) -> Vec<(Sym, Value)> {
    let root = &**globals as *const Scope as usize;
    let n = crate::httpd::request_number();
    PAGE.with(|p| {
        p.borrow().get(&n).and_then(|r| r.values.as_ref()).map(|m| m.iter().filter(|((r, _), _)| *r == root).map(|((_, n), v)| (*n, v.clone())).collect()).unwrap_or_default()
    })
}

/// Sets the page state `name` of `globals` for this request, as its initializer gives it.
pub fn page_put(globals: &Env, name: Sym, v: Value) {
    page_set(globals, name, v);
}

/// Sets a page state's value for this request: false outside a request for a page.
fn page_set(root: &Scope, name: Sym, v: Value) -> bool {
    page_here(|r| {
        r.reads += 1;
        match r.values.as_mut() {
            Some(m) => {
                m.insert((root as *const Scope as usize, name), v);
                true
            }
            None => false,
        }
    })
}

/// Whether `env` is `root` or a scope inside it.
pub fn within(env: &Env, root: &Env) -> bool {
    let mut cur: &Scope = env;
    loop {
        if std::ptr::eq(cur, &**root) {
            return true;
        }
        cur = match cur.parent.as_deref() {
            Some(p) => p,
            None => return false,
        };
    }
}

/// The nearest function named `name` in scope, passing over other values
/// of that name: `xs.keys` still calls `keys` where a local `keys` is a list.
pub fn lookup_fn(env: &Env, name: impl Name) -> Option<Value> {
    let name = name.known()?;
    let mut cur: &Scope = env;
    loop {
        if let Some(v @ (Value::Func(_) | Value::Builtin(..))) = cur.vars().get(name) {
            return Some(v.clone());
        }
        cur = cur.parent.as_deref()?;
    }
}

/// Calls `f` with the nearest variable `name` where it is, a global too, without copying it.
#[inline]
pub fn with_var<R>(env: &Env, name: Sym, f: impl FnOnce(&Value) -> R) -> Option<R> {
    let mut cur: &Scope = env;
    loop {
        if let Some(v) = cur.vars().get(name) {
            if is_page_state(v) {
                return Some(f(&page_value(cur, name, v)));
            }
            return Some(f(v));
        }
        cur = cur.parent.as_deref()?;
    }
}

/// The builtin the nearest variable `name` holds, if it holds one: its name and function.
#[inline]
pub fn builtin_named(env: &Env, name: Sym) -> Option<&'static BuiltinDef> {
    with_var(env, name, |v| match v {
        Value::Builtin(d) => Some(*d),
        _ => None,
    })?
}

/// Calls `f` with local variable `name` where it is, without copying it;
/// None if it is not a local (globals are read through `lookup`, which the
/// view cache follows).
#[inline]
pub fn with_local<R>(env: &Env, name: impl Name, f: impl FnOnce(&Value) -> R) -> Option<R> {
    let name = name.known()?;
    let mut cur: &Scope = env;
    loop {
        let parent = cur.parent.as_deref()?;
        if let Some(v) = cur.vars().get(name) {
            return Some(f(v));
        }
        cur = parent;
    }
}

#[inline]
pub fn define(env: &Env, name: impl Name, v: Value) {
    env.vars().insert(name.make(), v);
}

/// Like `lookup`, and whether the variable is a global.
pub fn lookup_global(env: &Env, name: impl Name) -> Option<(Value, bool)> {
    let name = name.known()?;
    let mut cur: &Scope = env;
    loop {
        if let Some(v) = cur.vars().get(name) {
            // A page state is no global: one request's (FEEDBACK68.md).
            if is_page_state(v) {
                return Some((page_value(cur, name, v), false));
            }
            return Some((v.clone(), cur.parent.is_none()));
        }
        cur = cur.parent.as_deref()?;
    }
}

/// Like `assign`; `Some(true)` when the variable was a global.
pub fn assign_global(env: &Env, name: impl Name, v: Value) -> Option<bool> {
    let name = name.known()?;
    let mut cur: &Scope = env;
    loop {
        if let Some(slot) = cur.vars().get_mut(name) {
            // A page state's value is the request's, and no global's: no topic, no reader told.
            // Outside a request for a page, nothing is set (FEEDBACK68.md).
            if is_page_state(slot) {
                return page_set(cur, name, v).then_some(false);
            }
            *slot = v;
            return Some(cur.parent.is_none());
        }
        cur = cur.parent.as_deref()?;
    }
}

/// Takes a variable's value out of the nearest scope that has it, leaving
/// null there, unless that is the globals (but while the program loads): so
/// that in `m = set(m, k, v)` the map has one owner, and is changed rather
/// than copied.
pub fn take_local(env: &Env, name: impl Name) -> Option<Value> {
    let name = name.known()?;
    let mut cur: &Scope = env;
    loop {
        let global = cur.parent.is_none();
        if let Some(slot) = cur.vars().get_mut(name) {
            return (!global || loading()).then(|| std::mem::replace(slot, Value::Nil));
        }
        cur = cur.parent.as_deref()?;
    }
}

/// Updates an existing variable in the nearest scope that has it.
pub fn assign(env: &Env, name: impl Name, v: Value) -> bool {
    assign_global(env, name, v).is_some()
}

/// Whether the nearest variable of this name may be taken out to be changed: a local, or
/// a global while the program loads.
#[inline]
pub fn takable(env: &Env, name: Sym) -> bool {
    let mut cur: &Scope = env;
    loop {
        if cur.vars().get(name).is_some() {
            return cur.parent.is_some() || loading();
        }
        match cur.parent.as_deref() {
            Some(p) => cur = p,
            None => return false,
        }
    }
}

/// Whether the nearest variable of this name holds a list or a text that may be grown
/// where it is: a local, or a global while the program loads.
pub fn growable(env: &Env, name: Sym) -> bool {
    let mut cur: &Scope = env;
    loop {
        if let Some(v) = cur.vars().get(name) {
            return matches!(v, Value::List(_) | Value::Str(_)) && (cur.parent.is_some() || loading());
        }
        match cur.parent.as_deref() {
            Some(p) => cur = p,
            None => return false,
        }
    }
}

/// `f` on the place of the nearest variable of this name, if there is one.
pub fn with_slot<R>(env: &Env, name: Sym, f: impl FnOnce(&mut Value) -> R) -> Option<R> {
    let mut cur: &Scope = env;
    loop {
        if let Some(slot) = cur.vars().get_mut(name) {
            return Some(f(slot));
        }
        cur = cur.parent.as_deref()?;
    }
}

/// Adds `t` to the end of `s` where it is, if nothing else holds `s`: false if something
/// does. This is what CPython does for `s += t`, which is to ask the allocator for the block to
/// be larger: it nearly always can, or it moves it, in steps that grow with the block, so that a
/// loop's appends are not quadratic (FEEDBACK29.md, Q-354; branch feedback29-fixes). The block is
/// the text's own, `ThinStr::append_unique` (FEEDBACK109.md, Q-1703).
pub fn append_text(s: &mut ThinStr, t: &str) -> bool {
    append_text_as(s, t, true)
}

/// `append_text`, `--max-memory` asked or not: a compiled loop's code is made knowing whether the
/// limit is set, and its texts ask only then (FEEDBACK71.md, Q-977; branch security).
#[inline(always)]
pub fn append_text_as(s: &mut ThinStr, t: &str, ask: bool) -> bool {
    if !s.is_unique() {
        return false;
    }
    if t.is_empty() {
        return true;
    }
    // One compare, which a text under 64 KB passes. A longer one's length is compared with
    // `--max-memory` first: refused, it is not added to, and the caller's `+` makes the text, and
    // is refused, saying so. The limit is looked at only then: asked of every append, the flag or
    // the size cost one 5 to 10 instructions, 0.4% to 1.6% of a loop of them (FEEDBACK71.md,
    // Q-977; branch security).
    let new = s.len().saturating_add(t.len());
    if new >= crate::httpd::LARGE && ask && crate::httpd::making(new).is_err() {
        return false;
    }
    s.append_unique(t)
}

/// `push` (a value to add) or `set` (a place and a value) of `vals`, the first left free for
/// what is changed, on a list or map where it is: false, with nothing changed, for what the
/// builtin is to refuse or that is otherwise.
pub fn update(slot: &mut Value, vals: &mut [Value]) -> bool {
    match (slot, &mut *vals) {
        (Value::List(l), [_, x]) => {
            let l = sole(l);
            // A list with no room left grows out of the way (`pushed_growing`), so the push here
            // is the one `push` makes, its own check of the room known by then (FEEDBACK71.md,
            // Q-977, found in review: asked here, a push cost one instruction more).
            if l.len() == l.capacity() {
                return pushed_growing(l, x);
            }
            l.push(std::mem::replace(x, Value::Nil))
        }
        (Value::List(l), [_, Value::Int(i), x]) => {
            let n = l.len() as i64;
            let i = if *i < 0 { n + *i } else { *i };
            if i < 0 || i >= n {
                return false;
            }
            sole(l)[i as usize] = std::mem::replace(x, Value::Nil);
        }
        (Value::Map(m), [_, Value::Str(k), x]) => {
            if !map_may_grow(m, k) {
                return false;
            }
            sole(m).insert(Key::new(k), std::mem::replace(x, Value::Nil));
        }
        // Any other key as `set` reads it, its text, but an error, which is no key and `set`
        // gives back (found in review of FEEDBACK55.md, string speed; branch feedback55).
        (Value::Map(m), [_, k, x]) if !matches!(k, Value::Err(..)) => return set_by_text(m, k, x),
        _ => return false,
    }
    true
}

/// `update`'s `set` of a map at a key that is no text: its text, held as `set` holds it (a list as
/// a key; refused, the long way says so), out of the way of a list's `push` (FEEDBACK71.md, Q-977;
/// branch security).
#[inline(never)]
fn set_by_text(m: &mut Arc<Map>, k: &Value, x: &mut Value) -> bool {
    let Ok(k) = k.key_text_held() else { return false };
    if !map_may_grow(m, &k) {
        return false;
    }
    sole(m).insert(Key::from(k), std::mem::replace(x, Value::Nil));
    true
}

/// Bytes a list's place for each item takes, and a map's for each entry (its key and value, the
/// hash kept beside them and its place in the table).
pub const ITEM_BYTES: usize = std::mem::size_of::<Value>();
pub const ENTRY_BYTES: usize = std::mem::size_of::<(Key, Value)>() + 24;

/// Bytes an entry takes in a map of up to `SMALL_MAP`, a plain list: its key and value, with no
/// hash and no table (FEEDBACK109.md, Q-1705; branch feedback107-109).
pub const SMALL_ENTRY_BYTES: usize = std::mem::size_of::<(Key, Value)>();

/// Whether a list with no room left, `cap` items, may grow: the room it grows to, twice it,
/// compared with `--max-memory` once that is large; one it refuses goes the long way, to `push`,
/// which says so (FEEDBACK71.md, Q-977; branch security).
#[cold]
#[inline(never)]
pub fn list_grows(cap: usize) -> bool {
    crate::httpd::making(cap.max(2).saturating_mul(2 * ITEM_BYTES)).is_ok()
}

/// `x` pushed onto `l` (taken from where it is), which has no room left, where `--max-memory`
/// lets it grow: false, `l` and `x` as they were, where it does not.
#[cold]
#[inline(never)]
pub fn pushed_growing(l: &mut Vec<Value>, x: &mut Value) -> bool {
    if !list_grows(l.capacity()) {
        return false;
    }
    l.push(std::mem::replace(x, Value::Nil));
    true
}

/// Whether a map with no room left may take `k`: it has it, or the room it grows to is under
/// `--max-memory` (see `map_may_grow`).
#[cold]
#[inline(never)]
pub fn map_may_grow_to(m: &Map, k: &str) -> bool {
    map_grows(m, k)
}

/// The same for a map given a key it may not have.
#[inline(always)]
pub fn map_may_grow(m: &Arc<Map>, k: &str) -> bool {
    !m.is_full() || m.capacity() < crate::httpd::LARGE / (2 * ENTRY_BYTES) || map_grows(m, k)
}

#[cold]
#[inline(never)]
fn map_grows(m: &Map, k: &str) -> bool {
    m.contains_key(k) || crate::httpd::making(grows_to(m.capacity()).saturating_mul(ENTRY_BYTES)).is_ok()
}

/// The room a full map with room for `cap` grows to: twice it, where its table is full too (a map
/// grown entry by entry); else, a map made at its size (a row, JSON, a literal), its entries' room
/// grows to its table's, which has room left: 7,167 entries read from JSON have a table for 7,168,
/// and one more was refused as if it took 14,334 (FEEDBACK109.md, Q-1704; branch feedback107-109).
fn grows_to(cap: usize) -> usize {
    // A table's room for `cap` entries, as hashbrown makes it: 4 or 8 places below 8, else the
    // power of two past 8/7 of them, of which 7/8 are used.
    let table = match cap {
        0..=3 => 3,
        4..=7 => 7,
        _ => (cap.saturating_mul(8) / 7).next_power_of_two() / 8 * 7,
    };
    if table > cap { table } else { cap.saturating_mul(2) }
}

/// Whether a list may hold `n` items, as `--max-memory` lets one value be: what a builtin that
/// makes a list of a length it knows asks before it is made (FEEDBACK71.md, Q-977; branch
/// security).
#[inline(always)]
pub fn list_of(n: usize) -> Result<(), crate::httpd::OverMemory> {
    crate::httpd::making(n.saturating_mul(ITEM_BYTES))
}

/// Whether a map may hold `n` entries (see `list_of`).
#[inline(always)]
pub fn map_of(n: usize) -> Result<(), crate::httpd::OverMemory> {
    crate::httpd::making(n.saturating_mul(ENTRY_BYTES))
}

/// `l.push(x)`, where `--max-memory` lets `l` grow to take it: what a builtin that makes a list
/// item by item does, the limit asked only as it grows (`pushed_growing`).
#[inline(always)]
pub fn push_held(l: &mut Vec<Value>, x: Value) -> Result<(), crate::httpd::OverMemory> {
    if l.len() == l.capacity() {
        let mut x = x;
        return if pushed_growing(l, &mut x) { Ok(()) } else { Err(crate::httpd::OverMemory) };
    }
    l.push(x);
    Ok(())
}

/// `m.insert(k, x)`, where `--max-memory` lets `m` grow to take `k` (see `push_held`).
#[inline(always)]
pub fn insert_held(m: &mut Map, k: Key, x: Value) -> Result<(), crate::httpd::OverMemory> {
    if m.is_full() && m.capacity() >= crate::httpd::LARGE / (2 * ENTRY_BYTES) && !map_grows(m, &k) {
        return Err(crate::httpd::OverMemory);
    }
    m.insert(k, x);
    Ok(())
}

/// A text being made that `--max-memory` holds as it grows: each growth of its room is compared
/// with the limit before it is made, and the last one is made no larger than the limit, so the
/// text never takes more. A text that would pass it is not made: it stops (`is_over`), nothing
/// more is written, and what made it gives the request's stop (`into_text`). Not set, a growth is
/// a `String`'s and nothing else is asked; the limit is read only where the text grows
/// (FEEDBACK71.md, Q-977, the third decision's review: every text a builtin or an answer makes is
/// written through one, where its size was worked out before, too high for a list of zeros and
/// too low for floats; branch security).
pub struct Held {
    s: String,
    over: bool,
}

impl Default for Held {
    fn default() -> Held {
        Held::new()
    }
}

impl Held {
    #[inline]
    pub const fn new() -> Held {
        Held { s: String::new(), over: false }
    }

    /// With room for `n` to start with, no more than the limit lets it have.
    pub fn with_capacity(n: usize) -> Held {
        let n = if n >= crate::httpd::LARGE { n.min(crate::httpd::most_bytes()) } else { n };
        Held { s: String::with_capacity(n), over: false }
    }

    /// Room for `n` more bytes, where the limit lets the text have it: false, and nothing more
    /// made, where it does not.
    #[inline(always)]
    pub fn room(&mut self, n: usize) -> bool {
        self.s.capacity() - self.s.len() >= n || self.grow(n)
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, n: usize) -> bool {
        if self.over {
            return false;
        }
        let most = crate::httpd::most_bytes();
        match self.s.len().checked_add(n) {
            Some(need) if need <= most => {
                // As a `String` grows, twice its room, but never past the limit.
                let want = need.max(self.s.capacity().saturating_mul(2)).max(8).min(most);
                self.s.reserve_exact(want - self.s.len());
                true
            }
            _ => {
                self.over = true;
                false
            }
        }
    }

    #[inline(always)]
    pub fn push_str(&mut self, t: &str) {
        if self.room(t.len()) {
            self.s.push_str(t);
        }
    }

    #[inline(always)]
    pub fn push(&mut self, c: char) {
        if self.room(c.len_utf8()) {
            self.s.push(c);
        }
    }

    pub fn insert_str(&mut self, at: usize, t: &str) {
        if self.room(t.len()) {
            self.s.insert_str(at, t);
        }
    }

    pub fn insert(&mut self, at: usize, c: char) {
        if self.room(c.len_utf8()) {
            self.s.insert(at, c);
        }
    }

    #[inline]
    pub fn truncate(&mut self, n: usize) {
        self.s.truncate(n);
    }

    /// Empty, with its room kept, and to be written again.
    #[inline]
    pub fn clear(&mut self) {
        self.s.clear();
        self.over = false;
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.s.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.s.is_empty()
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        &self.s
    }

    /// Whether the text stopped at the limit.
    #[inline]
    pub fn is_over(&self) -> bool {
        self.over
    }

    /// Stopped: a part of it was refused where it was made (a list's text in a page).
    pub fn stop(&mut self) {
        self.over = true;
    }

    /// The text made, or `OverMemory` where it stopped.
    #[inline]
    pub fn into_text(self) -> Result<String, crate::httpd::OverMemory> {
        if self.over {
            Err(crate::httpd::OverMemory)
        } else {
            Ok(self.s)
        }
    }
}

impl std::ops::Deref for Held {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        &self.s
    }
}

impl std::fmt::Write for Held {
    #[inline]
    fn write_str(&mut self, t: &str) -> std::fmt::Result {
        self.push_str(t);
        if self.over {
            Err(std::fmt::Error)
        } else {
            Ok(())
        }
    }
}

/// What a text is written into: a `String`, or a `Held` text that `--max-memory` stops. The
/// writers shared by both (escaping, a number's digits, a value's text) are written once, for
/// either (FEEDBACK71.md, Q-977; branch security).
pub trait Text {
    /// Room for `n` more bytes: false where the text may not have it, and nothing is then written.
    fn room(&mut self, n: usize) -> bool;
    /// The text, to write what `room` made room for into.
    fn text(&mut self) -> &mut String;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Whether the text stopped at the limit: never, for a `String`.
    #[inline(always)]
    fn is_over(&self) -> bool {
        false
    }
    #[inline(always)]
    fn push_str(&mut self, t: &str) {
        if self.room(t.len()) {
            self.text().push_str(t);
        }
    }
    #[inline(always)]
    fn push(&mut self, c: char) {
        if self.room(c.len_utf8()) {
            self.text().push(c);
        }
    }
}

impl Text for String {
    #[inline(always)]
    fn room(&mut self, n: usize) -> bool {
        self.reserve(n);
        true
    }
    #[inline(always)]
    fn text(&mut self) -> &mut String {
        self
    }
    #[inline(always)]
    fn len(&self) -> usize {
        String::len(self)
    }
    #[inline(always)]
    fn push_str(&mut self, t: &str) {
        String::push_str(self, t);
    }
    #[inline(always)]
    fn push(&mut self, c: char) {
        String::push(self, c);
    }
}

/// A text that takes what it is given until it holds `most` bytes, then nothing: a text given
/// across that point is cut there, at a character's end (`Value::repr_start`).
struct Brief {
    s: String,
    most: usize,
}

impl Text for Brief {
    #[inline(always)]
    fn room(&mut self, _: usize) -> bool {
        self.s.len() < self.most
    }
    #[inline(always)]
    fn is_over(&self) -> bool {
        self.len() >= self.most
    }
    #[inline(always)]
    fn text(&mut self) -> &mut String {
        &mut self.s
    }
    #[inline(always)]
    fn len(&self) -> usize {
        self.s.len()
    }
    fn push_str(&mut self, t: &str) {
        if self.len() < self.most {
            let mut end = t.len().min(self.most - self.s.len());
            while !t.is_char_boundary(end) {
                end += 1;
            }
            self.s.push_str(&t[..end]);
        }
    }
}

impl Text for Held {
    #[inline(always)]
    fn room(&mut self, n: usize) -> bool {
        Held::room(self, n)
    }
    #[inline(always)]
    fn is_over(&self) -> bool {
        self.over
    }
    #[inline(always)]
    fn text(&mut self) -> &mut String {
        &mut self.s
    }
    #[inline(always)]
    fn len(&self) -> usize {
        self.s.len()
    }
    #[inline(always)]
    fn push_str(&mut self, t: &str) {
        Held::push_str(self, t);
    }
    #[inline(always)]
    fn push(&mut self, c: char) {
        Held::push(self, c);
    }
}

/// Room in JSON text being written for `n` more bytes, held as `Held` holds a text: false where
/// `--max-memory` refuses it, and nothing more is then made.
#[inline(always)]
pub fn bytes_room(out: &mut Vec<u8>, n: usize) -> bool {
    out.capacity() - out.len() >= n || bytes_grow(out, n)
}

#[cold]
#[inline(never)]
fn bytes_grow(out: &mut Vec<u8>, n: usize) -> bool {
    let most = crate::httpd::most_bytes();
    match out.len().checked_add(n) {
        Some(need) if need <= most => {
            let want = need.max(out.capacity().saturating_mul(2)).max(8).min(most);
            out.reserve_exact(want - out.len());
            true
        }
        _ => false,
    }
}

/// The JSON text of a serde value, written held to `--max-memory` as it grows: `None` past it (an
/// island's props and state, a server fn's answer; FEEDBACK71.md, Q-977; branch security). The
/// value itself is made first, as `island_json` makes it.
pub fn serde_json_held(j: &serde_json::Value) -> Option<String> {
    struct W<'a>(&'a mut Vec<u8>);
    impl std::io::Write for W<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if !bytes_room(self.0, b.len()) {
                return Err(std::io::Error::other("over"));
            }
            self.0.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut out = Vec::new();
    serde_json::to_writer(W(&mut out), j).ok()?;
    // SAFETY: serde_json writes UTF-8.
    Some(unsafe { String::from_utf8_unchecked(out) })
}

/// Bytes, as text, with what is not UTF-8 written U+FFFD as `String::from_utf8_lossy` writes it,
/// into a `Held` text: each bad byte takes three, so 30 MB of 0xFF made a 90 MB text past a 64 MB
/// limit (FEEDBACK71.md, Q-977, found in review; branch security). The usual text, all of it
/// UTF-8, is taken as it is, with nothing copied.
pub fn lossy_held(b: Vec<u8>) -> Result<String, crate::httpd::OverMemory> {
    match String::from_utf8(b) {
        Ok(s) => Ok(s),
        Err(e) => lossy_into_held(e.as_bytes()),
    }
}

/// `lossy_held` of bytes held elsewhere (a request's body), copied as they are made text: one
/// of them all UTF-8 compared with the limit first.
pub fn lossy_held_of(b: &[u8]) -> Result<String, crate::httpd::OverMemory> {
    match std::str::from_utf8(b) {
        Ok(s) => {
            crate::httpd::making(s.len())?;
            Ok(s.to_owned())
        }
        Err(_) => lossy_into_held(b),
    }
}

fn lossy_into_held(b: &[u8]) -> Result<String, crate::httpd::OverMemory> {
    let mut out = Held::with_capacity(b.len());
    for chunk in b.utf8_chunks() {
        out.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            out.push_str("\u{FFFD}");
        }
        if out.is_over() {
            break;
        }
    }
    out.into_text()
}

/// `whole[key]` given `item` (a `push`) or changed at one place (`set`), where it is:
/// false, with nothing changed, if that is not how it goes. A map without the key takes
/// `start` for it. See `Interp::in_place_nested`.
pub fn update_inside(whole: &mut Value, key: &Value, start: Option<Value>, mut vals: Vec<Value>) -> bool {
    let mut one = start;
    update_inside_lazy(whole, key, || one.take(), &mut vals)
}

/// Same as `update_inside`, taking a slice on the stack and computing `start` lazily only on map-key miss.
pub(crate) fn update_inside_lazy(whole: &mut Value, key: &Value, start: impl FnOnce() -> Option<Value>, vals: &mut [Value]) -> bool {
    fn at(l: &[Value], i: i64) -> Option<usize> {
        let n = l.len() as i64;
        let i = if i < 0 { n + i } else { i };
        (i >= 0 && i < n).then_some(i as usize)
    }
    let Some((last_slot, rest)) = vals.split_last_mut() else { return false };
    let last = std::mem::replace(last_slot, Value::Nil);
    let change = |x: &mut Value, last: Value, inner: Option<&Value>| -> bool {
        match (x, inner) {
            (Value::List(l), None) => {
                let l = sole(l);
                if l.len() == l.capacity() {
                    let mut last = last;
                    return pushed_growing(l, &mut last);
                }
                l.push(last)
            }
            (Value::List(l), Some(Value::Int(i))) => {
                let Some(i) = at(l, *i) else { return false };
                sole(l)[i] = last;
            }
            // An error is no key: the long way gives it back (FEEDBACK55.md, Q-784; found in
            // review).
            (Value::Map(_), Some(Value::Err(..))) => return false,
            // Held as `set` holds it: a new key where the map has no room left is compared with
            // `--max-memory` first, and refused, the long way says so (FEEDBACK71.md, Q-977, found
            // in review; branch security).
            (Value::Map(m), Some(k)) => {
                let Ok(k) = k.key_text_held() else { return false };
                if !map_may_grow(m, &k) {
                    return false;
                }
                sole(m).insert(k.into(), last);
            }
            _ => return false,
        }
        true
    };
    let inner = rest.first();
    match (whole, key) {
        (Value::List(l), Value::Int(i)) => {
            let Some(i) = at(l, *i) else { return false };
            change(&mut sole(l)[i], last, inner)
        }
        (Value::Map(_), Value::Err(..)) => false,
        (Value::Map(m), k) => {
            let text;
            let k: &str = match k {
                Value::Str(s) => s,
                k => {
                    let Ok(t) = k.key_text_held() else { return false };
                    text = t;
                    &text
                }
            };
            let m = sole(m);
            if let Some(x) = m.get_mut(k) {
                return change(x, last, inner);
            }
            if m.is_full() && !map_may_grow_to(m, k) {
                return false;
            }
            let Some(mut x) = start() else { return false };
            let done = change(&mut x, last, inner);
            if done {
                m.insert(k.into(), x);
            }
            done
        }
        _ => false,
    }
}

/// `x += n` where `x` is a local number and it fits: false for anything else, which
/// `binop` then works out, or refuses.
#[inline]
pub fn bump_local(env: &Env, name: Sym, n: &Value, sub: bool) -> bool {
    let mut cur: &Scope = env;
    while let Some(parent) = cur.parent.as_deref() {
        if let Some(slot) = cur.vars().get_mut(name) {
            match (&mut *slot, n) {
                (Value::Int(a), Value::Int(b)) => {
                    let Some(x) = (if sub { a.checked_sub(*b) } else { a.checked_add(*b) }) else { return false };
                    *a = x;
                }
                (Value::Float(a), Value::Float(b)) => *a = if sub { *a - b } else { *a + b },
                _ => return false,
            }
            return true;
        }
        cur = parent;
    }
    false
}

/// Sets a variable that is not a global, which nothing outside follows; the value back
/// if there is none. An assignment's usual case, and it is one walk up the scopes.
#[inline]
pub fn assign_local(env: &Env, name: Sym, v: Value) -> Result<(), Value> {
    let mut cur: &Scope = env;
    loop {
        let Some(parent) = cur.parent.as_deref() else { return Err(v) };
        if let Some(slot) = cur.vars().get_mut(name) {
            *slot = v;
            return Ok(());
        }
        cur = parent;
    }
}

#[cfg(test)]
mod tests {

    /// What is large enough to be freed on another thread: its items and theirs, two levels down
    /// (2026-11-09; found in review): a page of rows is not, a few days of many rows are.
    #[test]
    fn a_key_is_its_name_and_no_other() {
        // Every length a short key has (to 22) and past it, with a byte changed at each place,
        // a byte added or taken away, and multibyte text (branch speed-fortunes).
        for n in 0..=30 {
            let name: String = "abcdefghijklmnopqrstuvwxyz0123456789".chars().cycle().take(n).collect();
            let k = Key::new(&name);
            assert!(k.is(&name), "{}", name);
            for i in 0..n {
                let mut other = name.clone().into_bytes();
                other[i] = b'_';
                let other = String::from_utf8(other).unwrap();
                assert!(!k.is(&other), "{} {}", name, other);
            }
            assert!(!k.is(&format!("{}x", name)));
            if n > 0 {
                assert!(!k.is(&name[..n - 1]));
            }
        }
        for s in ["é", "message", "フレーム", "id", "a\0b", "\0", ""] {
            assert!(Key::new(s).is(s));
            assert!(!Key::new(s).is(&format!("{}\0", s)), "a padding byte is no part of it");
        }
        assert!(!Key::new("ab").is("ba"));
        assert!(!Key::new("abcdefghij").is("abcdefghiJ"));
    }

    #[test]
    fn weight_counts_what_items_hold() {
        let row = || Value::map([("id".into(), Value::Int(1)), ("message".into(), Value::str("m"))].into_iter().collect());
        let rows = |n: usize| (0..n).map(|_| row()).collect::<Vec<_>>();
        assert!(weight(rows(13).iter(), 0) < DEFER_AT);
        assert!(weight([].iter(), 0) == 0);
        assert!(weight(rows(90).iter(), 0) >= DEFER_AT);
        let days: Vec<Value> = (0..30).map(|_| Value::list(rows(1000))).collect();
        assert!(weight(days.iter(), 0) >= DEFER_AT);
        assert!(weight((0..300).map(|i| Value::Int(i)).collect::<Vec<_>>().iter(), 0) >= DEFER_AT);
        assert!(weight((0..255).map(|i| Value::Int(i)).collect::<Vec<_>>().iter(), 0) == 255);
        // Counted no further than it needs.
        let huge: Vec<Value> = vec![Value::list((0..1_000_000).map(Value::Int).collect())];
        let w = weight(huge.iter(), 0);
        assert!((DEFER_AT..=DEFER_AT + 1).contains(&w), "{}", w);
    }

    /// A scope used again lets go of each kind of value as before `drop_value` let go of those
    /// that hold nothing to free inline: a text's, a function's, a small list's and a small map's
    /// last holders freed then, in the slots and past them, a large list kept for another thread
    /// where one frees them, freed at once where none does, and a scope of more names than few
    /// let go of whole (FEEDBACK75.md, the 0.8.9 release benchmark; branch feedback75).
    #[test]
    fn a_scope_used_again_lets_go_of_each_kind_of_value() {
        fn none(_: &mut Interp, _: Vec<Value>, _: u32) -> Result<Value, Ctrl> {
            Ok(Value::Nil)
        }
        // The builtin a scope holds below gives nothing when called (coverage of 0.8.9; branch
        // feedback75).
        assert!(matches!(none(&mut Interp::new(std::env::temp_dir()), Vec::new(), 0), Ok(Value::Nil)));
        let text = ThinStr::from("held");
        let small = Arc::new(Items::new(vec![Value::Int(1)]));
        let small_map = Arc::new(Map::default());
        let html = ThinStr::from("<b>held</b>");
        // Each time a large list the scope alone holds, followed by a weak holder.
        let fill = |vars: &mut Vars| {
            let big = Arc::new(Items::new((0..300).map(Value::Int).collect::<Vec<_>>()));
            let weak = Arc::downgrade(&big);
            let all = [
                Value::Nil,
                Value::Bool(true),
                Value::Int(-1),
                Value::Float(0.5),
                // Past the four slots: in `more`.
                Value::Dec(crate::decimal::Dec::from_i64(7)),
                Value::Builtin(&("none", none)),
                Value::Str(text.clone()),
                Value::List(small.clone()),
                Value::Map(small_map.clone()),
                Value::Html(html.clone()),
                Value::List(big),
            ];
            for (i, v) in all.into_iter().enumerate() {
                vars.insert(Sym::new(&format!("v{}", i)), v);
            }
            weak
        };
        let held = || (ThinStr::strong_count(&text), Arc::strong_count(&small), Arc::strong_count(&small_map), ThinStr::strong_count(&html));
        // Freed at once where no thread frees them.
        let mut vars = Vars::few();
        let big = fill(&mut vars);
        assert_eq!(held(), (2, 2, 2, 2));
        assert!(big.upgrade().is_some());
        vars.clear();
        assert_eq!(held(), (1, 1, 1, 1));
        assert!(big.upgrade().is_none(), "freed at once");
        assert!(vars.get(Sym::new("v0")).is_none() && vars.get(Sym::new("v10")).is_none());
        // Used again, with the large list kept for another thread.
        defer_drops();
        let big = fill(&mut vars);
        vars.clear();
        assert_eq!(held(), (1, 1, 1, 1));
        let later = deferred_drops();
        assert!(matches!(&later[..], [Value::List(l)] if l.len() == 300), "only the large list is kept");
        assert!(big.upgrade().is_some());
        drop(later);
        assert!(big.upgrade().is_none());
        // One another variable holds too is not the scope's to free: let go of, not kept.
        let mut other = Vars::few();
        let shared = Arc::new(Items::new((0..300).map(Value::Int).collect::<Vec<_>>()));
        other.insert(Sym::new("s"), Value::List(shared.clone()));
        other.clear();
        assert!(deferred_drops().is_empty());
        assert_eq!(Arc::strong_count(&shared), 1);
        LATER.with(|l| *l.borrow_mut() = None);
        // More names than few: a map, let go of whole.
        let big = fill(&mut vars);
        for i in 0..FEW {
            vars.insert(Sym::new(&format!("w{}", i)), Value::Str(text.clone()));
        }
        assert!(matches!(vars, Vars::Many(_)));
        vars.clear();
        assert_eq!(held(), (1, 1, 1, 1));
        assert!(big.upgrade().is_none());
        assert!(matches!(vars, Vars::Few(..)));
    }

    /// `sole` changes a list or a map where it is when one holds it, copies it first when it is
    /// shared, leaving the other holder's as it was, and parts it from a weak holder as
    /// `Arc::make_mut` does (FEEDBACK75.md, the 0.8.9 release benchmark; branch feedback75).
    #[test]
    fn sole_changes_in_place_only_what_one_holds() {
        let mut one = Arc::new(vec![Value::Int(1)]);
        let at = Arc::as_ptr(&one);
        sole(&mut one).push(Value::Int(2));
        assert_eq!(Arc::as_ptr(&one), at, "changed where it is");
        assert_eq!(one.len(), 2);
        let other = one.clone();
        sole(&mut one).push(Value::Int(3));
        assert_ne!(Arc::as_ptr(&one), Arc::as_ptr(&other), "copied");
        assert_eq!((one.len(), other.len(), Arc::strong_count(&other)), (3, 2, 1));
        let mut m: Arc<Map> = Arc::new(Map::default());
        let weak = Arc::downgrade(&m);
        sole(&mut m).insert(Key::from("k"), Value::Int(1));
        assert!(weak.upgrade().is_none(), "parted from the weak holder");
        assert_eq!(m.len(), 1);
    }

    use super::*;

    /// `append_text` adds where the text is when nothing else holds it, of any length and in
    /// any script, and leaves a held one as it was, with no empty one put in its place
    /// meanwhile (FEEDBACK55.md, string speed; branch feedback55).
    #[test]
    fn a_text_is_added_to_where_it_is_when_nothing_else_holds_it() {
        let mut s = ThinStr::from("ab");
        assert!(append_text(&mut s, "cé"));
        assert_eq!(&*s, "abcé");
        assert!(append_text(&mut s, ""));
        assert_eq!(&*s, "abcé");
        let held = s.clone();
        assert!(!append_text(&mut s, "x"));
        assert_eq!((&*s, &*held), ("abcé", "abcé"));
        drop(held);
        assert!(append_text(&mut s, "x"));
        assert_eq!(&*s, "abcéx");
        let mut e = ThinStr::from("");
        assert!(append_text(&mut e, "😀"));
        for _ in 0..1000 {
            assert!(append_text(&mut e, "y"));
        }
        assert_eq!((e.len(), e.chars().count(), e.chars().next()), (1004, 1001, Some('😀')));
        assert_eq!(ThinStr::strong_count(&e), 1);
    }

    /// A text's block: its count and length, then the text, as `--max-memory` counts it.
    #[test]
    fn the_text_block_is_laid_out_as_assumed() {
        // A text's block is laid out as `Arc<str>`'s, which `--max-memory` counts (`TEXT_HEAD`).
        assert_eq!(crate::thin::HEAD, TEXT_HEAD);
        for n in [0usize, 1, 7, 8, 9, 15, 16, 17, 100] {
            let s = ThinStr::from("x".repeat(n));
            let t = s.clone();
            assert_eq!((ThinStr::strong_count(&s), s.len()), (2, n), "{}", n);
            drop(t);
        }
    }

    #[test]
    fn text_is_added_where_it_is_only_if_nothing_else_holds_it() {
        let mut s = ThinStr::from("ab");
        assert!(append_text(&mut s, "c"));
        assert_eq!(&*s, "abc");
        let t = s.clone();
        assert!(!append_text(&mut s, "d"));
        assert_eq!((&*s, &*t), ("abc", "abc"));
        drop(t);
        assert!(append_text(&mut s, ""));
        assert_eq!(&*s, "abc");
        // Across every size of block, the way a loop goes, with letters of all lengths.
        let mut s = ThinStr::from("");
        let mut want = String::new();
        for i in 0..200_000 {
            let piece = ["a", "é", "語", "😀"][i % 4];
            assert!(append_text(&mut s, piece));
            want.push_str(piece);
        }
        assert_eq!(&*s, want.as_str());
        assert_eq!(ThinStr::strong_count(&s), 1);
    }

    #[test]
    fn keys_short_and_long_read_as_their_text() {
        let long = "a key longer than twenty-two bytes";
        let mut m = Map::new();
        m.insert("id".into(), Value::Int(1));
        m.insert(long.into(), Value::Int(2));
        m.insert(String::from("ünï").into(), Value::Int(3));
        assert!(matches!(m.get("id"), Some(Value::Int(1))));
        assert!(matches!(m.get(long), Some(Value::Int(2))));
        assert!(matches!(m.get("ünï"), Some(Value::Int(3))));
        assert!(m.get("i").is_none());
        let keys: Vec<&str> = m.keys().map(|k| k.as_str()).collect();
        assert_eq!(keys, ["id", long, "ünï"]);
        assert!(Key::from("a") < Key::from(long) && Key::from(long) == Key::new(long));
    }

    #[test]
    fn json_text_is_what_serde_json_writes() {
        let mut m = Map::new();
        m.insert("id".into(), Value::Int(-42));
        m.insert("quote \" and \\".into(), Value::str("tab\t, newline\n, \u{1} and フレームワーク <b>"));
        m.insert("f".into(), Value::Float(2.5));
        m.insert("whole".into(), Value::Float(3.0));
        m.insert("big".into(), Value::Float(1e300));
        m.insert("nan".into(), Value::Float(f64::NAN));
        m.insert("none".into(), Value::Nil);
        m.insert("yes".into(), Value::Bool(true));
        m.insert("html".into(), Value::html("<p>\"x\"</p>"));
        m.insert("err".into(), Value::err(Value::str("bad")));
        m.insert("empty".into(), Value::map(Map::new()));
        let v = Value::list(vec![Value::map(m), Value::list(vec![]), Value::Int(i64::MIN), Value::str("")]);
        assert_eq!(v.json_text(), v.to_json().to_string());
    }

    /// The readers of a visitor's JSON as serde's tree (`json_from_page`) say what they expect when
    /// given what JSON never gives them, a key that is no text and bytes: serde_json gives a key as
    /// text and every value as one of the kinds they read, so only another reader reaches these
    /// (coverage of 0.8.9; branch feedback75).
    #[test]
    fn a_trees_readers_say_what_they_expect() {
        use serde::Deserialize;
        let e = TreeKey::deserialize(serde_json::Value::Bool(true)).err().expect("a bool is no key");
        assert_eq!(e.to_string(), "invalid type: boolean `true`, expected a key");
        let e = Tree::<false>::deserialize(serde::de::value::BytesDeserializer::<serde_json::Error>::new(b"x")).err().expect("bytes are no JSON value");
        assert_eq!(e.to_string(), "invalid type: byte array, expected JSON");
        let e = Tree::<true>::deserialize(serde::de::value::BytesDeserializer::<serde_json::Error>::new(b"")).err().expect("bytes are no JSON value");
        assert!(e.to_string().ends_with("expected JSON"), "{}", e);
        // What they read, they read.
        assert_eq!(TreeKey::deserialize(serde_json::Value::String("ключ".into())).ok().map(|k| k.0).as_deref(), Some("ключ"));
        assert_eq!(Tree::<false>::deserialize(serde_json::json!([1, "a", null])).ok().map(|t| t.0), Some(serde_json::json!([1, "a", null])));
    }
}

#[cfg(test)]
mod js_number_tests {
    /// What Node's `String(x)` gives for each, with no exponent.
    #[test]
    fn numbers_are_written_as_javascript_writes_them() {
        let xs = [8.0, 2.5, 0.1 + 0.2, 1e21, 1.5e-7, 1e-6, 123456789012345680000.0, -0.000001234, 1e300, 5e-324, -42.0, 100.0, 0.5, 1.0 / 3.0, 9007199254740992.0, 1e16, 12345.6789];
        let js = format!(
            "8 2.5 0.30000000000000004 1{} 0.00000015 0.000001 123456789012345680000 -0.000001234 1{} 0.{}5 -42 100 0.5 0.3333333333333333 9007199254740992 10000000000000000 12345.6789",
            "0".repeat(21),
            "0".repeat(300),
            "0".repeat(323)
        );
        assert_eq!(xs.iter().map(|x| super::js_number(*x)).collect::<Vec<_>>().join(" "), js);
    }
}

#[cfg(test)]
mod held_json_tests {
    use super::*;

    /// Values of every kind, nested, with every text a JSON string escapes and those a `<script>`
    /// escapes too.
    fn samples() -> Vec<Value> {
        let text = Value::str("a\"b\\c\nd\re\tf\u{8}\u{c}\u{1}\u{1f}\u{7f}<&>é🎉\u{2028}\u{2029}</script><!--");
        let mut m = Map::new();
        m.insert("k".into(), text.clone());
        m.insert("b c".into(), Value::list(vec![Value::Int(1), Value::Float(2.5)]));
        m.insert("é<".into(), Value::Nil);
        let mut one = Map::new();
        one.insert("$x".into(), Value::Int(1));
        let mut deep = Value::list(vec![]);
        for _ in 0..(DEEPEST + 3) {
            deep = Value::list(vec![deep]);
        }
        vec![
            Value::Nil,
            Value::Bool(true),
            Value::Bool(false),
            Value::Int(-7),
            Value::Int(i64::MAX),
            Value::Int(i64::MIN),
            Value::Int(1 << 53),
            Value::Float(1.0),
            Value::Float(-0.0),
            Value::Float(1e308),
            Value::Float(1e21),
            Value::Float(0.1 + 0.2),
            Value::Float(f64::NAN),
            Value::Float(f64::INFINITY),
            Value::Dec(crate::decimal::Dec::parse("12.50").unwrap()),
            text.clone(),
            Value::html("<b>x</b>".to_string()),
            Value::map(m.clone()),
            Value::map(one),
            Value::map(Map::new()),
            Value::list(vec![]),
            Value::err(Value::str("bad")),
            Value::own_err(Value::list(vec![Value::map(m), text])),
            deep,
        ]
    }

    #[test]
    fn island_and_script_json_are_written_as_serde_writes_their_trees() {
        // The writers that write them straight into a held text (FEEDBACK71.md, Q-977; branch
        // security) give byte for byte what the trees gave; on a stack of 256 MB, as a value
        // nested past `DEEPEST` takes one.
        std::thread::Builder::new().stack_size(256 << 20).spawn(written_as_trees).unwrap().join().unwrap();
    }

    fn written_as_trees() {
        for v in samples() {
            assert_eq!(v.island_text(), crate::interp::island_json(&v).to_string(), "{}", v.repr());
            assert_eq!(v.island_text_held().as_deref(), Some(crate::interp::island_json(&v).to_string().as_str()));
            let mut out = b"x".to_vec();
            assert!(v.script_json_into(&mut out));
            assert_eq!(String::from_utf8(out).unwrap(), format!("x{}", crate::interp::script_json(&v.to_json())), "{}", v.repr());
        }
        let all = Value::list(samples());
        assert_eq!(all.island_text(), crate::interp::island_json(&all).to_string());
        // Dropped here, on this stack.
        drop(all);
    }
}

/// Rows that share their keys, held against maps with keys of their own (FEEDBACK140.md, Q-1706;
/// branch shared-keys).
#[cfg(test)]
mod shared_keys {
    use super::*;

    fn names(n: usize) -> Vec<Key> {
        // Short, unicode and long keys (past the 22 bytes a key keeps in place).
        (0..n).map(|i| Key::new(&match i % 3 { 0 => format!("k{}", i), 1 => format!("é{}😀", i), _ => format!("a key of more than 22 bytes {}", i) })).collect()
    }

    fn vals(n: usize) -> Vec<Value> {
        (0..n).map(|i| match i % 4 { 0 => Value::Int(i as i64), 1 => Value::str(format!("v{}", i)), 2 => Value::list(vec![Value::Int(i as i64)]), _ => Value::Nil }).collect()
    }

    fn own(keys: &[Key], vals: &[Value]) -> Map {
        let mut m = Map::with_capacity(keys.len());
        for (k, v) in keys.iter().zip(vals) {
            m.insert(k.clone(), v.clone());
        }
        m
    }

    /// Everything that can be asked of a map gives the same of both.
    fn alike(a: &Map, b: &Map) {
        assert_eq!(a.len(), b.len());
        assert_eq!(a.is_empty(), b.is_empty());
        let all = |m: &Map| m.iter().map(|(k, v)| (k.as_str().to_string(), v.repr())).collect::<Vec<_>>();
        let want = all(b);
        assert_eq!(all(a), want);
        assert_eq!(a.iter().rev().map(|(k, v)| (k.as_str().to_string(), v.repr())).collect::<Vec<_>>(), want.iter().rev().cloned().collect::<Vec<_>>());
        assert_eq!(a.iter().fold(String::new(), |t, (k, v)| t + k + &v.repr()), b.iter().fold(String::new(), |t, (k, v)| t + k + &v.repr()));
        assert_eq!(a.keys().map(|k| k.as_str()).collect::<Vec<_>>(), b.keys().map(|k| k.as_str()).collect::<Vec<_>>());
        assert_eq!(a.keys().next_back().map(|k| k.as_str()), b.keys().next_back().map(|k| k.as_str()));
        assert_eq!(a.values().map(|v| v.repr()).collect::<Vec<_>>(), b.values().map(|v| v.repr()).collect::<Vec<_>>());
        assert_eq!((a.iter().size_hint(), a.iter().count(), a.iter().len()), (b.iter().size_hint(), b.iter().count(), b.iter().len()));
        for i in 0..want.len() + 2 {
            assert_eq!(a.iter().nth(i).map(|(k, v)| (k.as_str().to_string(), v.repr())), want.get(i).cloned());
            assert_eq!(a.get_index(i).map(|(k, v)| (k.as_str().to_string(), v.repr())), want.get(i).cloned());
        }
        for (i, (k, v)) in want.iter().enumerate() {
            assert_eq!(a.get(k.as_str()).map(|x| x.repr()).as_ref(), Some(v));
            assert_eq!((a.get_index_of(k.as_str()), a.index_of_apart(k)), (Some(i), Some(i)));
            assert!(a.contains_key(k.as_str()));
            assert_eq!(&a[i].repr(), v);
        }
        assert!(a.get("nope").is_none() && a.get("").is_none() && a.index_of_apart("nope").is_none());
        assert_eq!(a.clone().into_iter().map(|(k, v)| (k.as_str().to_string(), v.repr())).collect::<Vec<_>>(), want);
    }

    const SIZES: [usize; 9] = [1, 2, 3, 7, 8, 9, 10, 100, ROW_MOST];

    #[test]
    fn a_row_reads_as_a_map_of_its_own_keys() {
        for n in SIZES {
            let keys = RowKeys::of(names(n)).unwrap();
            let row = Map::row(keys.clone(), vals(n));
            assert!(row.is_row() && row.clone().is_row() && row.row_copied().unwrap().is_row());
            let map = own(&names(n), &vals(n));
            alike(&row, &map);
            alike(&row.clone(), &map);
            assert_eq!(Value::map(row.clone()).to_json().to_string(), Value::map(map.clone()).to_json().to_string());
            assert!(map.row_copied().is_none());
            assert!(!row.is_full() && row.capacity() == n);
        }
    }

    #[test]
    fn only_so_many_lists_of_keys_are_kept() {
        let mut all = BTreeMap::new();
        let three = |a: &str| vec![Key::new(a), Key::new("b"), Key::new("c")];
        let first = RowKeys::kept_in(&mut all, three("a"), 2).unwrap();
        assert!(RowKeys::kept_in(&mut all, three("é"), 2).is_some());
        // Past the most: none for a new list, the same one still for a list that is kept.
        assert!(RowKeys::kept_in(&mut all, three("z"), 2).is_none());
        assert!(std::ptr::eq(RowKeys::kept_in(&mut all, three("a"), 2).unwrap(), first));
        // One that cannot be shared takes no place.
        assert!(RowKeys::kept_in(&mut all, three("b"), 3).is_none() && all.len() == 2);
        assert_eq!(format!("{:?}", KeysCell::new(3)), "KeysCell");
    }

    #[test]
    fn a_wide_rows_keys_are_each_found_and_no_other() {
        // Past `SCANNED` keys they are searched by halves, in the order of `by_length`: keys of
        // one length, of many, unicode, and the empty one; and those just beside them.
        let same: Vec<Key> = (0..ROW_MOST).map(|i| Key::new(&format!("{:03}", (i * 7) % ROW_MOST))).collect();
        let many: Vec<Key> = (0..40).map(|i| Key::new(&"é".repeat(i % 20)[..]).as_str().to_string() + if i < 20 { "" } else { "z" }).map(|k| Key::new(&k)).collect();
        for keys in [same.clone(), same[..SCANNED].to_vec(), same[..SCANNED + 1].to_vec(), many] {
            let r = RowKeys::of(keys.clone()).unwrap();
            for (i, k) in keys.iter().enumerate() {
                assert_eq!(r.at(k), Some(i), "{:?}", k);
                for near in [format!("{}0", k), format!("0{}", k), k.as_str().to_uppercase() + "É"] {
                    assert_eq!(r.at(&near), keys.iter().position(|x| x.is(&near)), "{:?}", near);
                }
            }
            assert_eq!(r.at("no such key"), None);
        }
        // Twice the same key, first and last of as many as may be.
        let mut twice = same;
        twice[ROW_MOST - 1] = twice[0].clone();
        assert!(RowKeys::of(twice).is_none());
    }

    #[test]
    fn a_row_changes_as_a_map_of_its_own_keys() {
        // Every sort of change, one after another in an order that a fixed generator gives, to a
        // row and to a map; the copy taken before each stays as it was.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut roll = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for n in SIZES {
            for _ in 0..40 {
                let mut a = Map::row(RowKeys::of(names(n)).unwrap(), vals(n));
                let mut b = own(&names(n), &vals(n));
                for step in 0..12 {
                    let (before, was) = (a.clone(), b.clone());
                    let i = roll(n + 2);
                    let k = if i < n { names(n)[i].clone() } else { Key::new(&format!("new{}", i)) };
                    let v = if roll(3) == 0 { Value::list(vec![Value::str("deep")]) } else { Value::Int(step) };
                    let text = |x: Option<Value>| x.map(|x| x.repr());
                    match roll(12) {
                        0 | 1 => assert_eq!(text(a.insert(k.clone(), v.clone())), text(b.insert(k, v))),
                        2 => assert_eq!(text(a.shift_remove(&k)), text(b.shift_remove(&k))),
                        3 => assert_eq!(text(a.swap_remove(&k)), text(b.swap_remove(&k))),
                        4 => assert_eq!(a.pop().map(|(k, v)| (k, v.repr())), b.pop().map(|(k, v)| (k, v.repr()))),
                        5 => {
                            for m in [&mut a, &mut b] {
                                if let Some(x) = m.get_mut(&k) {
                                    *x = v.clone();
                                }
                            }
                        }
                        6 => {
                            for m in [&mut a, &mut b] {
                                if let Some(x) = m.slot_apart(&k) {
                                    *x = v.clone();
                                }
                            }
                        }
                        7 => {
                            for m in [&mut a, &mut b] {
                                for (at, (_, x)) in m.iter_mut().enumerate() {
                                    if at % 2 == 0 {
                                        *x = v.clone();
                                    }
                                }
                                if let Some(x) = m.values_mut().next_back() {
                                    *x = Value::Bool(true);
                                }
                            }
                        }
                        8 => {
                            for m in [&mut a, &mut b] {
                                if let Some((_, x)) = m.get_index_mut(i) {
                                    *x = v.clone();
                                }
                                if !m.is_empty() {
                                    m[0] = Value::Int(-1);
                                }
                            }
                        }
                        9 => assert_eq!(a.insert_full(k.clone(), v.clone()).0, b.insert_full(k, v).0),
                        10 => {
                            let more = [(k.clone(), v.clone()), (Key::new("more"), Value::Nil), (k, Value::Int(9))];
                            a.extend(more.clone());
                            b.extend(more);
                        }
                        _ => {
                            a = a.made(7);
                            b = b.made(7);
                            assert_eq!((a.made_as(), b.made_as()), (7, 7));
                            a.insert(k.clone(), v.clone());
                            b.insert(k, v);
                            assert_eq!((a.made_as(), b.made_as()), (0, 0));
                        }
                    }
                    alike(&a, &b);
                    alike(&before, &was);
                }
            }
        }
    }

    #[test]
    fn only_a_key_put_in_or_taken_out_ends_the_sharing() {
        let row = || Map::row(RowKeys::of(names(4)).unwrap(), vals(4));
        let mut m = row();
        m.insert(names(4)[1].clone(), Value::Int(1));
        *m.get_mut("k0").unwrap() = Value::Int(2);
        m[2] = Value::Nil;
        m.values_mut().for_each(|v| *v = Value::Nil);
        assert!(m.is_row());
        m.insert(Key::new("new"), Value::Nil);
        assert!(!m.is_row() && m.len() == 5 && m.capacity() == 5);
        let mut m = row();
        m.shift_remove("k0");
        assert!(!m.is_row());
        // From 8 keys to 9: a table, as a map of its own keys has.
        let mut m = Map::row(RowKeys::of(names(8)).unwrap(), vals(8));
        m.insert(Key::new("ninth"), Value::Nil);
        assert!(matches!(m.form, Form::Large(Large::Big(_))) && m.capacity() >= BIG_FIRST);
    }

    #[test]
    fn what_a_row_holds_is_freed_once_and_its_keys_with_the_last_of_them() {
        for n in SIZES {
            let held = Arc::new(Items::new(vec![Value::Int(1)]));
            let keys = RowKeys::of(names(n)).unwrap();
            let count = |k: &KeysRef| Arc::strong_count(&k.0);
            let rows: Vec<Map> = (0..5).map(|_| Map::row(keys.clone(), vec![Value::List(held.clone()); n])).collect();
            assert_eq!((Arc::strong_count(&held), count(&keys)), (1 + 5 * n, 6));
            let copy = rows[0].clone();
            assert_eq!((Arc::strong_count(&held), count(&keys)), (1 + 6 * n, 7));
            let mut other = copy;
            other.insert(Key::new("new"), Value::Nil);
            assert_eq!((Arc::strong_count(&held), count(&keys)), (1 + 6 * n, 6));
            assert_eq!(other.into_iter().count(), n + 1);
            assert_eq!((Arc::strong_count(&held), count(&keys)), (1 + 5 * n, 6));
            let mut left = rows.into_iter();
            // Half read out, the rest dropped with what reads it.
            let mut taken = left.next().unwrap().into_iter();
            drop(taken.next());
            drop(taken);
            drop(left);
            assert_eq!((Arc::strong_count(&held), count(&keys)), (1, 1));
        }
        // A row nested a million deep is freed without recursion, as a map is.
        let keys = RowKeys::of(names(3)).unwrap();
        let mut v = Value::Nil;
        for _ in 0..1_000_000 {
            v = Value::map(Map::row(keys.clone(), vec![Value::Nil, v, Value::Int(1)]));
        }
        drop(v);
        assert_eq!(Arc::strong_count(&keys.0), 1);
    }

    #[test]
    fn keys_given_twice_none_or_too_many_are_not_shared() {
        assert!(RowKeys::of(vec![]).is_none());
        assert!(RowKeys::of(vec![Key::new("a"), Key::new("a")]).is_none());
        let mut nine = names(9);
        nine[8] = nine[0].clone();
        assert!(RowKeys::of(nine).is_none());
        assert!(RowKeys::of(names(ROW_MOST)).is_some());
        assert!(RowKeys::of(names(ROW_MOST + 1)).is_none());
    }

    #[test]
    fn a_literals_keys_are_kept_once() {
        let named = |n: usize| (0..n).map(|i| format!("kept{}", i)).collect::<Vec<String>>();
        let get = |c: &KeysCell, k: &Vec<String>| c.get(|| k.iter());
        for n in 0..3 {
            assert!(get(&KeysCell::new(n), &named(n)).is_none(), "{} fields", n);
        }
        for n in [3, 8, 9, ROW_MOST] {
            let (a, b) = (KeysCell::new(n), KeysCell::new(n));
            let (x, y) = (get(&a, &named(n)).unwrap(), get(&b, &named(n)).unwrap());
            assert!(std::ptr::eq(&*x, &*y) && std::ptr::eq(&*x, &*get(&a.clone(), &named(n)).unwrap()));
            // Never counted, never freed.
            assert_eq!(Arc::strong_count(&x.0), 1);
            let row = Map::row(x.clone(), vals(n));
            drop((x, y, row.clone(), row));
            assert_eq!(get(&a, &named(n)).unwrap().len(), n);
        }
        let mut twice = named(4);
        twice[3] = twice[0].clone();
        let c = KeysCell::new(4);
        assert!(get(&c, &twice).is_none() && get(&c, &twice).is_none());
        assert!(get(&KeysCell::new(ROW_MOST + 1), &named(ROW_MOST + 1)).is_none());
    }

    #[test]
    fn a_script_a_visitor_may_send_keeps_no_keys() {
        // `run_script`'s source may be a visitor's: its literals' keys, were they kept for good,
        // would grow the server's memory with every script sent.
        let kept = |a: &str| ROW_KEYS.lock().unwrap().keys().any(|k| k[0].is(a));
        let made = |src: &str| crate::eval_str(src).unwrap().repr();
        assert_eq!(made(r#"run_script("[{ sk_a: 1, b: 2, c: 3 }, set({ sk_b: 1, b: 2, c: 3 }, \"c\", 4)]", {})"#), "[{ sk_a: 1, b: 2, c: 3 }, { sk_b: 1, b: 2, c: 4 }]");
        assert!(!kept("sk_a") && !kept("sk_b"));
        // The program's own are, one parsed after a script too.
        assert_eq!(made("{ sk_c: 1, b: 2, c: 3 }"), "{ sk_c: 1, b: 2, c: 3 }");
        assert!(kept("sk_c"));
    }

    #[test]
    fn a_long_json_list_shares_the_keys_of_its_17th_map() {
        let row = |i: usize| format!(r#"{{"id":{},"é":"x","n":[{}]}}"#, i, i);
        let read = |rows: Vec<String>| match Value::parse_json(&format!("[{}]", rows.join(","))).unwrap() {
            Value::List(l) => l,
            _ => unreachable!(),
        };
        let shared = |l: &Items| l.iter().map(|v| matches!(v, Value::Map(m) if m.is_row())).collect::<Vec<_>>();
        assert!(shared(&read((0..17).map(row).collect())).iter().all(|x| !x));
        let l = read((0..40).map(row).collect());
        assert_eq!(shared(&l), (0..40).map(|i| i > 16).collect::<Vec<_>>());
        for (i, v) in l.iter().enumerate() {
            assert_eq!(v.repr(), format!("{{ id: {}, é: \"x\", n: [{}] }}", i, i));
        }
        // What is not of those keys, in that order, is as it was: fewer, more, others, another
        // order, a key given twice, no map; and lists inside have rows of their own.
        let odd = [
            (r#"{}"#, "{}"),
            (r#"{"id":1}"#, "{ id: 1 }"),
            (r#"{"id":1,"é":2}"#, "{ id: 1, é: 2 }"),
            (r#"{"id":1,"é":2,"n":3,"m":4}"#, "{ id: 1, é: 2, n: 3, m: 4 }"),
            (r#"{"é":1,"id":2,"n":3}"#, "{ é: 1, id: 2, n: 3 }"),
            (r#"{"id":1,"é":2,"id":3}"#, "{ id: 3, é: 2 }"),
            (r#"{"id":1,"é":2,"n":3,"n":4}"#, "{ id: 1, é: 2, n: 4 }"),
            (r#"{"a":1,"b":2,"c":3,"d":4,"e":5,"f":6,"g":7,"h":8,"i":9,"a":0}"#, "{ a: 0, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9 }"),
            (r#"{"a key that is longer than 22 bytes":1}"#, "{ \"a key that is longer than 22 bytes\": 1 }"),
            ("null", "null"), ("true", "true"), ("-3", "-3"), ("18446744073709551615", "18446744073709552000"), ("1.5", "1.5"), ("\"t\"", "\"t\""), ("[1,{\"id\":2}]", "[1, { id: 2 }]"),
        ];
        let mut rows: Vec<String> = (0..17).map(row).collect();
        for (text, _) in odd {
            rows.push(text.to_string());
            rows.push(row(7));
        }
        let l = read(rows);
        for (i, (_, shown)) in odd.iter().enumerate() {
            assert_eq!(&l[17 + 2 * i].repr(), shown);
            assert!(!matches!(&l[17 + 2 * i], Value::Map(m) if m.is_row()));
            assert!(shared(&l)[18 + 2 * i]);
        }
        // Wide ones, past what is read in place, and a list of rows in each row.
        let wide = |i: usize| format!("{{{}}}", (0..12).map(|k| format!(r#""k{}":{}"#, k, i * k)).collect::<Vec<_>>().join(","));
        let l = read((0..20).map(|_| format!(r#"{{"in":[{}]}}"#, (0..20).map(wide).collect::<Vec<_>>().join(","))).collect());
        for v in l.iter() {
            let Value::Map(m) = v else { unreachable!() };
            let Value::List(inner) = &m[0] else { unreachable!() };
            assert_eq!(shared(inner), (0..20).map(|i| i > 16).collect::<Vec<_>>());
            assert_eq!(inner[19].repr(), Value::parse_json(&wide(19)).unwrap().repr());
        }
        // Text that is no JSON is refused inside a row as elsewhere.
        for bad in [r#"{"id":1,"#, r#"{"id" 1}"#, r#"{"id":1,"é":}"#, r#"{"id":1 "é":2}"#, r#"{1:2}"#] {
            let text = format!("[{},{}]", (0..17).map(row).collect::<Vec<_>>().join(","), bad);
            assert!(Value::parse_json(&text).is_err(), "{}", bad);
        }
    }
}
