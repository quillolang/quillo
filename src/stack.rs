//! Room on the stack for deep recursion, on ordinary threads and in the
//! server's coroutines.
//!
//! A Quillo call checks that enough stack is left before it goes deeper; if
//! not, it continues on a new piece of stack (`maybe_grow`). How much is
//! left depends on where the current stack ends, which this module tracks
//! per thread: an ordinary thread's own stack, or the stack of the coroutine
//! it is running, which the server sets when it switches (`switch`).

use corosensei::stack::{DefaultStack, Stack};
use std::cell::Cell;

thread_local! {
    /// The lowest address the current stack may use; 0 until first needed.
    static LIMIT: Cell<usize> = const { Cell::new(0) };
}

/// Stack one level of nesting in a function's body may take while it is
/// evaluated (see `parser::MAX_NESTING`): far more in a debug build.
pub const PER_LEVEL: usize = if cfg!(debug_assertions) { 24 << 10 } else { 8 << 10 };

/// Runs `f` with room for code nested `levels` deep: on a new piece of
/// stack if this one has too little left.
///
/// Always written into its caller, and `maybe_grow`'s test of the room left written out in it:
/// every Quillo call goes through it (`Interp::enter_call`, itself written into its callers so
/// that a Quillo call takes one native frame, FEEDBACK109.md, Q-1701). Left to the compiler, a
/// build whose units had moved (new code elsewhere in the crate, none of it on this path) made
/// it a call of its own in a component's render: a second frame for each component, and 82
/// instructions more (FEEDBACK124.md, step 3, found by a processor trace of the request bench;
/// branch feedback123-130).
#[inline(always)]
pub fn for_nesting<R>(levels: u32, f: impl FnOnce() -> R) -> R {
    let need = (128 << 10).max(levels as usize * PER_LEVEL);
    let sp = psm::stack_pointer() as usize;
    let end = limit();
    if end != 0 && sp >= end + need {
        return f();
    }
    grow((4 << 20).max(need + (256 << 10)), f)
}

/// Kept free above a stack's end: its guard page, and room for code that
/// does not check (builtins, serialization).
pub const MARGIN: usize = 64 << 10;

fn limit() -> usize {
    LIMIT.with(|l| {
        if l.get() == 0 {
            let sp = psm::stack_pointer() as usize;
            if let Some(left) = stacker::remaining_stack() {
                l.set(sp.saturating_sub(left));
            }
        }
        l.get()
    })
}

/// Bytes left on the current stack, before its end (and `MARGIN`), when
/// known.
pub fn remaining() -> Option<usize> {
    let end = limit();
    (end != 0).then(|| (psm::stack_pointer() as usize).saturating_sub(end))
}

/// Makes `limit` the current stack's end (when switching to or from a
/// coroutine); returns the previous one.
pub fn switch(limit: usize) -> usize {
    LIMIT.with(|l| l.replace(limit))
}

/// The end a coroutine's stack starts with.
pub fn limit_of(stack: &DefaultStack) -> usize {
    stack.limit().get() + MARGIN
}

/// What `mincore` says of a page in use: in memory, and on macOS compressed or paged out too
/// (MINCORE_PAGED_OUT, 0x20, which libc does not name), which the process's footprint still
/// counts: in memory alone missed most of a burst's stacks, compressed as it ended. Not any bit:
/// macOS marks every anonymous page (MINCORE_ANONYMOUS, 0x80), touched or not, and every spare
/// stack was taken as deep, shallow ones too (FEEDBACK109.md, Q-1700, found in review; branch
/// feedback107-109).
#[cfg(any(target_os = "macos", target_os = "ios"))]
const USED: u8 = libc::MINCORE_INCORE as u8 | 0x20;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
const USED: u8 = 1;

/// Whether `stack` was used more than `depth` bytes deep: whether a page of the `depth` bytes
/// below that is in memory (one `mincore`, which a stack that went deeper cannot have skipped, as
/// frames lie end to end). For a stack kept for reuse, whose pages stay in memory, and the
/// process's, once touched: a server kept every page a deep request dirtied in each of its spare
/// stacks, 2,883 MB after a burst of 256 requests 3,000 calls deep that wait (FEEDBACK109.md,
/// Q-1700; branch feedback107-109). Not known (Windows): false.
pub fn used_deeper(stack: &DefaultStack, depth: usize) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: sysconf reads a constant.
        let page = (unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize).max(1);
        let top = stack.base().get();
        let (low, high) = (top.saturating_sub(2 * depth) & !(page - 1), top.saturating_sub(depth) & !(page - 1));
        if high <= low || low <= stack.limit().get() {
            return false;
        }
        let mut seen = [0u8; 256];
        let pages = ((high - low) / page).min(seen.len());
        // SAFETY: `low..low + pages * page` is in the stack's mapping, and `seen` holds a byte
        // for each of its pages.
        let r = unsafe { libc::mincore(low as *mut libc::c_void, pages * page, seen.as_mut_ptr() as *mut _) };
        r == 0 && seen[..pages].iter().any(|&b| b & USED != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = (stack, depth);
        false
    }
}

/// Runs `f`, on a new piece of stack of `size` bytes if fewer than
/// `red_zone` are left on this one.
pub fn maybe_grow<R>(red_zone: usize, size: usize, f: impl FnOnce() -> R) -> R {
    let sp = psm::stack_pointer() as usize;
    let end = limit();
    if end != 0 && sp >= end + red_zone {
        return f();
    }
    grow(size, f)
}

/// `maybe_grow` for what is rare and large: `f` with `need` bytes, on a new piece of stack if this
/// one has fewer left. One function for all its callers, not one made for each: with `maybe_grow`
/// made once more, for the JIT's compiles, the compiler changed what it writes into every Quillo
/// call, 10 instructions each, 0.4% of a deep recursion (FEEDBACK43.md, Q-2211; branch
/// feedback43-drivers).
#[cold]
#[inline(never)]
pub fn with_room(need: usize, f: &mut dyn FnMut()) {
    if remaining().is_some_and(|left| left >= need) {
        return f();
    }
    grow(need + (256 << 10), f)
}

/// Out of `maybe_grow`, which every Quillo call goes through: written into it, its locals made
/// the frame of each call larger, though few calls grow the stack (FEEDBACK109.md, Q-1701; branch
/// feedback107-109).
#[cfg(not(windows))]
#[cold]
#[inline(never)]
fn grow<R>(size: usize, f: impl FnOnce() -> R) -> R {
    let stack = DefaultStack::new(size + MARGIN).expect("cannot allocate a stack");
    let low = limit_of(&stack);
    let high = stack.base().get();
    let outer = switch(low);
    let mut f = Some(f);
    let mut out = None;
    // SAFETY: `low..high` is memory of `stack`, which outlives the call.
    unsafe {
        psm::on_stack(low as *mut u8, high - low, || {
            let f = f.take().expect("called once");
            out = Some(std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)));
        });
    }
    switch(outer);
    drop(stack);
    match out.expect("ran") {
        Ok(v) => v,
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// On Windows, where stacks are switched with fibers, `stacker` does the
/// growing; meanwhile the end of the stack is whatever it says.
#[cfg(windows)]
fn grow<R>(size: usize, f: impl FnOnce() -> R) -> R {
    let outer = switch(0);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stacker::grow(size, || {
            switch(0);
            f()
        })
    }));
    switch(outer);
    match r {
        Ok(v) => v,
        Err(p) => std::panic::resume_unwind(p),
    }
}

#[cfg(test)]
mod tests {
    fn depth(n: u64) -> u64 {
        super::maybe_grow(64 << 10, 1 << 20, || if n == 0 { 0 } else { 1 + depth(n - 1) })
    }

    #[test]
    fn deep_recursion_grows_the_stack() {
        // Far deeper than a thread's own stack would allow.
        assert_eq!(depth(200_000), 200_000);
    }

    // `for_nesting` holds the test of the room left itself now (FEEDBACK124.md, step 3; branch
    // feedback123-130): it runs its code where it is while there is room, and on a new piece of
    // stack when there is not, as `maybe_grow` does.

    /// A thread's stack for these tests: small enough that code nested deep does not fit.
    const THREAD: usize = 2 << 20;
    /// More room than such a thread has (the system rounds a stack up, by 11 KB on macOS), and
    /// less than a new piece of stack, which is 4 MB at least.
    const MORE: usize = 3 << 20;

    /// `f` on a thread of its own with `THREAD` bytes of stack.
    fn on_thread<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> std::thread::Result<R> {
        std::thread::Builder::new().stack_size(THREAD).spawn(f).unwrap().join()
    }

    /// The room left inside `for_nesting(levels, ..)`.
    fn room_inside(levels: u32) -> usize {
        super::for_nesting(levels, || super::remaining().expect("a known stack"))
    }

    #[test]
    fn code_nested_little_runs_where_it_is() {
        let (before, flat, one, after) = on_thread(|| (super::remaining().unwrap(), room_inside(0), room_inside(1), super::remaining().unwrap())).unwrap();
        // On the thread's own stack: no more room than it has, and what it had is still there.
        assert!(before < MORE && flat <= before && one <= before, "{} {} {}", before, flat, one);
        assert!(before - flat < 64 << 10 && before - one < 64 << 10, "{} {} {}", before, flat, one);
        assert_eq!(before, after);
        // Its value comes back.
        assert_eq!(on_thread(|| super::for_nesting(0, || "kept".to_string())).unwrap(), "kept");
    }

    #[test]
    fn code_nested_deeper_than_the_room_left_gets_a_new_piece_of_stack() {
        let levels = (THREAD / super::PER_LEVEL) as u32 * 8;
        let need = levels as usize * super::PER_LEVEL;
        let (before, deep, within, after) = on_thread(move || {
            let before = super::remaining().unwrap();
            // Inside, a second one that asks for less runs where the first is.
            let (deep, within) = super::for_nesting(levels, || (super::remaining().unwrap(), room_inside(0)));
            (before, deep, within, super::remaining().unwrap())
        })
        .unwrap();
        assert!(before < MORE, "{}", before);
        assert!(deep >= need, "{} of {}", deep, need);
        assert!(within <= deep && deep - within < 64 << 10, "{} {}", deep, within);
        // Back on the thread's own stack, with its end where it was.
        assert_eq!(before, after);
    }

    #[test]
    fn the_room_left_decides_at_its_limit() {
        let (room, fits, short) = on_thread(|| {
            let room = super::remaining().unwrap();
            // A little less than is left, and a little more.
            let fits = ((room - (64 << 10)) / super::PER_LEVEL) as u32;
            let short = ((room + (64 << 10)) / super::PER_LEVEL) as u32 + 1;
            (room, room_inside(fits), room_inside(short))
        })
        .unwrap();
        assert!(room < MORE && fits <= room, "in place: {} of {}", fits, room);
        assert!(short > MORE, "a new piece: {} of {}", short, room);
    }

    #[test]
    fn a_panic_on_a_new_piece_of_stack_comes_out_and_the_stack_is_the_threads_again() {
        let levels = (THREAD / super::PER_LEVEL) as u32 * 8;
        let (before, said, after) = on_thread(move || {
            let before = super::remaining().unwrap();
            let r = std::panic::catch_unwind(|| super::for_nesting(levels, || -> u8 { panic!("from the new piece") }));
            let said = r.unwrap_err().downcast_ref::<&str>().map(|s| s.to_string());
            (before, said, super::remaining().unwrap())
        })
        .unwrap();
        assert_eq!(said.as_deref(), Some("from the new piece"));
        assert_eq!(before, after);
    }
}
