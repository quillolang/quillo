//! Where a thread's machine code goes on x86_64: one range of addresses, so that each function is
//! near the others. A call between two is made with a distance of 32 bits, the shortest there is;
//! with a mapping of its own for each piece, as Cranelift does it, two could be over 2 GB apart,
//! and making the second panicked. A whole address in each call is right anywhere, but two small
//! functions calling each other took 7% longer (measured on x86_64 Linux), so it is for where there
//! is no range: Windows, where a range counts as memory in use, and a system that gives none. On
//! ARM the code is where it was: a call too far goes by a veneer there (FEEDBACK133.md, Q-2180;
//! branch fuzz-far-call).
//!
//! A range is addresses, not memory: only the pages written to take any. A page is writable or it
//! is executable, never both.

use cranelift_jit::{BranchProtection, JITMemoryKind, JITMemoryProvider};
use cranelift_module::{ModuleError, ModuleResult};
use std::cell::Cell;
use std::io;

/// A range's size: thousands of functions.
const RANGE: usize = 16 << 20;

thread_local! {
    /// How much of this thread's range is left; `None` with no range.
    static LEFT: Cell<Option<usize>> = const { Cell::new(None) };
    /// The size of a range made next (`range_for_tests`).
    static SIZE: Cell<usize> = const { Cell::new(RANGE) };
}

/// Whether this thread's functions are near each other.
pub(crate) fn near() -> bool {
    LEFT.get().is_some()
}

/// Whether this thread's range is nearly used up, or a piece did not fit: no more code is made in
/// it. A quarter is left then, so that all the functions of one compile fit.
pub(crate) fn full() -> bool {
    LEFT.get().is_some_and(|left| left < SIZE.get() / 4)
}

/// For tests: the size of the ranges this thread makes from now on, 0 for none.
pub fn range_for_tests(size: usize) {
    SIZE.set(size);
}

/// The memory of this thread's next module: a range, or `None` for Cranelift's own.
pub(crate) fn provider() -> Option<Box<dyn JITMemoryProvider + Send>> {
    LEFT.set(None);
    let size = SIZE.get();
    if size == 0 {
        return None;
    }
    let size = ceil(size);
    // SAFETY: a new private mapping where the system chooses, which nothing can read or write yet.
    let at = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE, -1, 0) };
    if at == libc::MAP_FAILED {
        return None;
    }
    LEFT.set(Some(size));
    Some(Box::new(Range { at: at as usize, size, used: 0, done: 0, open: 0 }))
}

fn page() -> usize {
    // SAFETY: asks for a number.
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
}

fn ceil(n: usize) -> usize {
    n.next_multiple_of(page())
}

/// Offsets from `at`: `done` (executable before it) and `open` (writable from `done` to it) are
/// whole pages, `used` the end of the last piece.
struct Range {
    at: usize,
    size: usize,
    used: usize,
    done: usize,
    open: usize,
}

impl Range {
    fn protect(&self, from: usize, to: usize, how: libc::c_int) -> io::Result<()> {
        // SAFETY: whole pages of this range, which no code runs in or points to yet: they are
        // either new, or were written since the last `finalize`.
        match unsafe { libc::mprotect((self.at + from) as *mut libc::c_void, to - from, how) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl JITMemoryProvider for Range {
    fn allocate(&mut self, size: usize, align: u64, kind: JITMemoryKind) -> io::Result<*mut u8> {
        if !matches!(kind, JITMemoryKind::Executable) {
            return Err(io::Error::other("Quillo's machine code has no data of its own"));
        }
        let from = self.used.next_multiple_of(align as usize);
        let to = from.checked_add(size).filter(|to| *to <= self.size);
        let Some(to) = to else {
            // Full from here on, so that nothing else is made with what is missing of this compile.
            LEFT.set(Some(0));
            return Err(io::Error::other("the range of this thread's machine code is used up"));
        };
        let open = ceil(to);
        if open > self.open {
            self.protect(self.open, open, libc::PROT_READ | libc::PROT_WRITE).inspect_err(|_| LEFT.set(Some(0)))?;
            self.open = open;
        }
        self.used = to;
        LEFT.set(Some(self.size - open));
        Ok((self.at + from) as *mut u8)
    }

    /// Gives back the whole range, its code with it: only for the fuzz targets, between programs.
    unsafe fn free_memory(&mut self) {
        // SAFETY: this range's own mapping, less a tail given back; the caller runs none of it.
        unsafe { libc::munmap(self.at as *mut libc::c_void, self.size) };
        self.size = 0;
        self.open = 0;
        LEFT.set(None);
    }

    fn finalize(&mut self, _: BranchProtection) -> ModuleResult<()> {
        if self.open > self.done {
            self.protect(self.done, self.open, libc::PROT_READ | libc::PROT_EXEC).map_err(|err| ModuleError::Allocation { err })?;
            self.done = self.open;
            // The next piece begins a page: this one's is not writable again.
            self.used = self.open;
        }
        Ok(())
    }
}

/// The code stays, as it may still be called; the addresses never used go back, so that a thread
/// that ends leaves what its code took and no more.
impl Drop for Range {
    fn drop(&mut self) {
        if self.size > self.open {
            // SAFETY: whole pages of this range that hold nothing.
            unsafe { libc::munmap((self.at + self.open) as *mut libc::c_void, self.size - self.open) };
        }
    }
}
