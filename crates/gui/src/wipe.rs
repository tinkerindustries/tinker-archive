//! Wipes memory as it is given back, from the first time a password is asked for (docs/design/gui.md, section 15).
//!
//! Slint keeps a typed password in strings of its own: the field's text, its undo history, the keys pressed. None can
//! be reached to be wiped, but all of them end here.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, Ordering};

use zeroize::Zeroize;

/// Larger blocks hold pictures and the engine's buffers. No text of a password field comes near this.
const LARGEST: usize = 64 * 1024;

#[global_allocator]
static MEMORY: Wiping<System> = Wiping::new(System);

/// From now on, and until the program ends.
pub(crate) fn start() {
    MEMORY.start();
}

struct Wiping<A> {
    inner: A,
    on: AtomicBool,
}

impl<A> Wiping<A> {
    const fn new(inner: A) -> Self {
        Self {
            inner,
            on: AtomicBool::new(false),
        }
    }

    fn start(&self) {
        self.on.store(true, Ordering::Relaxed);
    }

    fn wipes(&self, size: usize) -> bool {
        size <= LARGEST && self.on.load(Ordering::Relaxed)
    }
}

// SAFETY: every block comes from `inner` and goes back to it with the layout it was asked for with. It is worth having
// because nothing else sees the memory that Slint frees.
unsafe impl<A: GlobalAlloc> GlobalAlloc for Wiping<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller keeps the same promises that `inner` asks for.
        unsafe { self.inner.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        unsafe { self.inner.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if self.wipes(layout.size()) {
            // SAFETY: the caller gives up `layout.size()` bytes at `block`, which nobody else uses any more. They may
            // never have been written, which `MaybeUninit` allows.
            let bytes = unsafe {
                std::slice::from_raw_parts_mut(block.cast::<MaybeUninit<u8>>(), layout.size())
            };
            // SAFETY: any bytes, or none, are a `MaybeUninit<u64>`.
            let (head, words, tail) = unsafe { bytes.align_to_mut::<MaybeUninit<u64>>() };
            // Writes that the compiler may not leave out, though the block is about to go.
            head.zeroize();
            words.zeroize();
            tail.zeroize();
        }
        // SAFETY: the caller got `block` from `inner`, through this, with `layout`.
        unsafe { self.inner.dealloc(block, layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if !self.wipes(layout.size()) {
            // SAFETY: as for `dealloc`, and the caller vouches for `size`.
            return unsafe { self.inner.realloc(block, layout, size) };
        }
        // SAFETY: the caller vouches that `size`, rounded up to this alignment, does not overflow.
        let new = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        // SAFETY: `size` is not zero, which the caller vouches for.
        let moved = unsafe { self.alloc(new) };
        if !moved.is_null() {
            // SAFETY: both blocks are at least this long, and a new block does not overlap one still in use.
            unsafe { std::ptr::copy_nonoverlapping(block, moved, layout.size().min(size)) };
            // SAFETY: the caller gives `block` up when this succeeds.
            unsafe { self.dealloc(block, layout) };
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Looks at each block that comes back, while it may still be read.
    struct Watched(Mutex<Vec<Vec<u8>>>);

    // SAFETY: `System` does the work.
    unsafe impl GlobalAlloc for Watched {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller's promises are those of `System`.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
            // SAFETY: the tests write all of every block, and it has not been freed yet.
            let bytes = unsafe { std::slice::from_raw_parts(block, layout.size()) };
            self.0.lock().expect("one thread").push(bytes.to_vec());
            // SAFETY: it came from `System` with `layout`.
            unsafe { System.dealloc(block, layout) }
        }
    }

    fn block(memory: &Wiping<Watched>, size: usize) -> (*mut u8, Layout) {
        let layout = Layout::from_size_align(size, 1).expect("a layout");
        // SAFETY: `size` is not zero, and all of the block is written.
        let block = unsafe { memory.alloc(layout) };
        assert!(!block.is_null());
        // SAFETY: as above.
        unsafe { block.write_bytes(b'x', size) };
        (block, layout)
    }

    fn freed(memory: &Wiping<Watched>) -> Vec<Vec<u8>> {
        std::mem::take(&mut *memory.inner.0.lock().expect("one thread"))
    }

    fn memory() -> Wiping<Watched> {
        Wiping::new(Watched(Mutex::default()))
    }

    #[test]
    fn a_block_is_wiped_before_it_goes_once_started() {
        let memory = memory();
        let (first, layout) = block(&memory, 21);
        // SAFETY: from `block`, with its layout, and not used again.
        unsafe { memory.dealloc(first, layout) };
        assert_eq!(freed(&memory), [vec![b'x'; 21]]);

        memory.start();
        for size in [1, 7, 8, 21, LARGEST] {
            let (next, layout) = block(&memory, size);
            // SAFETY: as above.
            unsafe { memory.dealloc(next, layout) };
            assert_eq!(freed(&memory), [vec![0; size]]);
        }
        let (large, layout) = block(&memory, LARGEST + 1);
        // SAFETY: as above.
        unsafe { memory.dealloc(large, layout) };
        assert_eq!(freed(&memory), [vec![b'x'; LARGEST + 1]]);
    }

    #[test]
    fn a_block_that_grows_or_shrinks_leaves_nothing_behind() {
        let memory = memory();
        memory.start();
        for size in [40, 5] {
            let (old, layout) = block(&memory, 21);
            // SAFETY: from `block`, with its layout, and `size` is not zero.
            let new = unsafe { memory.realloc(old, layout, size) };
            assert_eq!(freed(&memory), [vec![0; 21]]);
            let kept = size.min(21);
            // SAFETY: this many bytes were copied from the old block.
            let bytes = unsafe { std::slice::from_raw_parts(new, kept) };
            assert_eq!(bytes, vec![b'x'; kept]);
            let layout = Layout::from_size_align(size, 1).expect("a layout");
            // SAFETY: the rest is written before it is read, and the block is not used again.
            unsafe {
                new.write_bytes(b'x', size);
                memory.dealloc(new, layout);
            }
            freed(&memory);
        }
    }
}
