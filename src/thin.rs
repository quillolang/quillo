//! A shared text behind one pointer: `ThinStr`, what a `Value::Str`, `Html` and `Css` hold.
//!
//! `Arc<str>` is two words, its address and its length, which made the text the widest of a value's
//! kinds after a builtin (FEEDBACK109.md, Q-1703, step 3 of 3; branch feedback107-109). Here the
//! length is kept with the count, in front of the bytes, in the one allocation, as `Arc<str>` keeps
//! its two counts: the same 16 bytes of head and the same size of allocation, one word in the
//! value. A value is then 16 bytes, its tag beside a pointer. Reading the length is one load
//! more, through the pointer, which the bytes need anyway.

use std::alloc::Layout;
use std::borrow::Borrow;
use std::ptr::NonNull;
use std::sync::atomic::{fence, AtomicUsize, Ordering};

/// What comes before the bytes: how many hold the text, and its length in bytes.
#[repr(C)]
struct Head {
    count: AtomicUsize,
    len: usize,
}

/// Bytes before the text's own: as many as `Arc<str>`'s two counts (`value::TEXT_HEAD`).
pub const HEAD: usize = std::mem::size_of::<Head>();

// `made_layout` and `append_unique` round a block to 8 bytes, as `layout` does only while the head
// is 16 bytes aligned to 8 (64-bit targets); a target where it is not stops the build here, not
// with a dealloc of another size (FEEDBACK109.md, Q-1703, found in review; branch feedback107-109).
const _: () = assert!(HEAD == 16 && std::mem::align_of::<Head>() == 8);

/// A shared, unchangeable text, one word: derefs to `str`, compares, orders and hashes as it.
pub struct ThinStr(NonNull<Head>);

// SAFETY: the bytes are never changed once made, and the count is atomic, as `Arc<str>`'s.
unsafe impl Send for ThinStr {}
// SAFETY: as above.
unsafe impl Sync for ThinStr {}

/// The allocation for `len` bytes: the head and the bytes, rounded up to the head's alignment, as
/// `Arc<str>` lays out its own.
#[inline]
fn layout(len: usize) -> Layout {
    match Layout::new::<Head>().extend(Layout::array::<u8>(len).unwrap_or_else(|_| too_long())) {
        Ok((l, _)) => l.pad_to_align(),
        Err(_) => too_long(),
    }
}

/// The layout a block of `len` bytes was made with (`layout`), without its checks, which it passed.
///
/// # Safety
/// A block of `len` bytes must have been made, so that `layout(len)` was a `Layout`.
#[inline(always)]
unsafe fn made_layout(len: usize) -> Layout {
    // SAFETY: as said, a `Layout` of this size and alignment was made before.
    unsafe { Layout::from_size_align_unchecked((HEAD + len + 7) & !7, std::mem::align_of::<Head>()) }
}

#[cold]
#[inline(never)]
fn too_long() -> ! {
    panic!("capacity overflow")
}

impl ThinStr {
    /// `s`, copied into a new allocation.
    #[inline]
    pub fn new(s: &str) -> ThinStr {
        let l = layout(s.len());
        // SAFETY: `l` is not zero-sized (it holds the head); the head is written before anything
        // reads it, and the bytes after it are `s.len()` long, as `l` says.
        unsafe {
            let p = std::alloc::alloc(l) as *mut Head;
            let Some(p) = NonNull::new(p) else { std::alloc::handle_alloc_error(l) };
            p.as_ptr().write(Head { count: AtomicUsize::new(1), len: s.len() });
            std::ptr::copy_nonoverlapping(s.as_ptr(), (p.as_ptr() as *mut u8).add(HEAD), s.len());
            ThinStr(p)
        }
    }

    /// Whether `a` and `b` are the same allocation, as `Arc::ptr_eq`.
    #[inline]
    pub fn ptr_eq(a: &ThinStr, b: &ThinStr) -> bool {
        a.0 == b.0
    }

    /// The text's own bytes' address, as `Arc::as_ptr` of an `Arc<str>` gives (the bytes, not
    /// the head).
    #[inline]
    pub fn as_ptr(this: &ThinStr) -> *const u8 {
        // SAFETY: the bytes start `HEAD` past the head, inside the allocation.
        unsafe { (this.0.as_ptr() as *const u8).add(HEAD) }
    }

    /// How many hold it, as `Arc::strong_count`.
    #[inline]
    pub fn strong_count(this: &ThinStr) -> usize {
        // SAFETY: the head lives as long as one holds it, as `this` does.
        unsafe { this.0.as_ref().count.load(Ordering::Acquire) }
    }

    /// Whether nothing else holds it, so that it may be added to where it is (`append_unique`).
    #[inline(always)]
    pub fn is_unique(&self) -> bool {
        // SAFETY: the head lives as long as `self` holds it. Acquire, as `Arc::get_mut`: the other
        // holders' reads are over once they are gone.
        unsafe { self.0.as_ref().count.load(Ordering::Acquire) == 1 }
    }

    /// `t` added to the end where it is: the block made larger by the allocator, which nearly
    /// always can, or moved, in steps that grow with it, so that a loop's `+=` is not quadratic, as
    /// CPython's `s += t` (FEEDBACK29.md, Q-354). False, and as it was, when something else holds
    /// it, when the length would not fit a block, or when the allocator gives none.
    #[inline(always)]
    pub fn append_unique(&mut self, t: &str) -> bool {
        if !self.is_unique() {
            return false;
        }
        let old = self.len_of();
        let Some(new) = old.checked_add(t.len()).filter(|n| *n <= isize::MAX as usize - HEAD - 8) else { return false };
        // SAFETY: nothing else holds the block (asked above), which was made with `layout(old)`;
        // `realloc` gives one of `layout(new)`'s size (a size `Layout` takes, checked above, with
        // the same alignment), with the head and the old bytes as they were; the new bytes are a
        // `str`'s, added after a `str`'s, and the length is written after them. If it fails, the
        // old block is still there and still this text.
        unsafe {
            let grown = std::alloc::realloc(self.0.as_ptr() as *mut u8, made_layout(old), (HEAD + new + 7) & !7);
            let Some(p) = NonNull::new(grown as *mut Head) else { return false };
            std::ptr::copy_nonoverlapping(t.as_ptr(), grown.add(HEAD + old), t.len());
            (*p.as_ptr()).len = new;
            self.0 = p;
        }
        true
    }

    #[inline(always)]
    fn len_of(&self) -> usize {
        // SAFETY: as above.
        unsafe { (*self.0.as_ptr()).len }
    }
}

impl std::ops::Deref for ThinStr {
    type Target = str;

    #[inline(always)]
    fn deref(&self) -> &str {
        // SAFETY: the bytes were copied from a `str`, whole, and are never changed; they live as
        // long as `self` holds the allocation.
        unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(ThinStr::as_ptr(self), self.len_of())) }
    }
}

impl Clone for ThinStr {
    #[inline(always)]
    fn clone(&self) -> ThinStr {
        // SAFETY: the head lives as long as `self` holds it. Relaxed as `Arc::clone`: a new holder
        // is made from one that holds it already.
        let old = unsafe { self.0.as_ref().count.fetch_add(1, Ordering::Relaxed) };
        if old > isize::MAX as usize {
            too_many();
        }
        ThinStr(self.0)
    }
}

/// More holders than a count can say, as `Arc` stops.
#[cold]
#[inline(never)]
fn too_many() -> ! {
    std::process::abort()
}

impl Drop for ThinStr {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: as `Arc`'s drop: the last holder, after the others' writes are seen (Acquire),
        // frees the allocation, laid out as it was made.
        unsafe {
            if self.0.as_ref().count.fetch_sub(1, Ordering::Release) != 1 {
                return;
            }
            fence(Ordering::Acquire);
            std::alloc::dealloc(self.0.as_ptr() as *mut u8, made_layout(self.len_of()));
        }
    }
}

impl Default for ThinStr {
    fn default() -> ThinStr {
        ThinStr::new("")
    }
}

impl PartialEq for ThinStr {
    #[inline]
    fn eq(&self, other: &ThinStr) -> bool {
        **self == **other
    }
}

impl Eq for ThinStr {}

impl PartialEq<str> for ThinStr {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        &**self == other
    }
}

impl PartialEq<&str> for ThinStr {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        &**self == *other
    }
}

impl PartialOrd for ThinStr {
    #[inline]
    fn partial_cmp(&self, other: &ThinStr) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ThinStr {
    #[inline]
    fn cmp(&self, other: &ThinStr) -> std::cmp::Ordering {
        (**self).cmp(&**other)
    }
}

impl std::hash::Hash for ThinStr {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        (**self).hash(h)
    }
}

impl std::fmt::Display for ThinStr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&**self, f)
    }
}

impl std::fmt::Debug for ThinStr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&**self, f)
    }
}

impl Borrow<str> for ThinStr {
    #[inline]
    fn borrow(&self) -> &str {
        self
    }
}

impl AsRef<str> for ThinStr {
    #[inline]
    fn as_ref(&self) -> &str {
        self
    }
}

impl From<&str> for ThinStr {
    #[inline]
    fn from(s: &str) -> ThinStr {
        ThinStr::new(s)
    }
}

impl From<&mut str> for ThinStr {
    #[inline]
    fn from(s: &mut str) -> ThinStr {
        ThinStr::new(s)
    }
}

impl From<String> for ThinStr {
    #[inline]
    fn from(s: String) -> ThinStr {
        ThinStr::new(&s)
    }
}

impl From<&String> for ThinStr {
    #[inline]
    fn from(s: &String) -> ThinStr {
        ThinStr::new(s)
    }
}

impl From<Box<str>> for ThinStr {
    #[inline]
    fn from(s: Box<str>) -> ThinStr {
        ThinStr::new(&s)
    }
}

impl From<std::borrow::Cow<'_, str>> for ThinStr {
    #[inline]
    fn from(s: std::borrow::Cow<'_, str>) -> ThinStr {
        ThinStr::new(&s)
    }
}

impl From<char> for ThinStr {
    #[inline]
    fn from(c: char) -> ThinStr {
        ThinStr::new(c.encode_utf8(&mut [0u8; 4]))
    }
}

impl From<&ThinStr> for String {
    #[inline]
    fn from(s: &ThinStr) -> String {
        s.to_string()
    }
}

impl From<ThinStr> for String {
    #[inline]
    fn from(s: ThinStr) -> String {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_reads_as_it_was_made_and_is_freed_once() {
        for s in ["", "a", "héllo 😀", &"x".repeat(100_000)] {
            let t = ThinStr::new(s);
            let u = t.clone();
            assert_eq!(&*t, s);
            assert_eq!(ThinStr::strong_count(&t), 2);
            assert!(ThinStr::ptr_eq(&t, &u));
            drop(t);
            assert_eq!(&*u, s);
            assert_eq!(ThinStr::strong_count(&u), 1);
        }
        assert_eq!(std::mem::size_of::<ThinStr>(), std::mem::size_of::<usize>());
        assert_eq!(std::mem::size_of::<Option<ThinStr>>(), std::mem::size_of::<usize>());
        let mut t = ThinStr::new("ab");
        assert!(t.append_unique("cdé"));
        assert_eq!(&*t, "abcdé");
        let u = t.clone();
        assert!(!t.append_unique("x"));
        drop(u);
        assert!(t.append_unique(""));
        assert!(t.append_unique(&"z".repeat(10_000)));
        assert_eq!(t.len(), 10_006);
        // The allocation `Arc<str>` makes: 16 bytes of counts and the bytes, to a multiple of 8.
        assert_eq!((layout(0).size(), layout(5).size(), layout(8).size(), layout(9).size()), (16, 24, 24, 32));
        for n in [0usize, 1, 7, 8, 9, 15, 16, 17, 100, 70_000] {
            assert_eq!(unsafe { made_layout(n) }, layout(n), "{}", n);
        }
    }
}
