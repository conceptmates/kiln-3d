//! The memory of the program on macOS. The system's `malloc` keeps blocks of up to 128 MB that were given back, 2 GB of them,
//! and they count as in use: a furred scene drew its picture with 1.4 GB of nothing. Large blocks come straight from the
//! system here and go straight back.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};

/// `#[global_allocator] static A: kiln_io::alloc::Direct = kiln_io::alloc::Direct;`
pub struct Direct;

/// Blocks from this size on, in bytes.
const LARGE: usize = 4 << 20;

extern "C" {
    fn mmap(at: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn munmap(at: *mut u8, len: usize) -> i32;
}

/// A page is at least this large, and blocks begin where one does.
const PAGE: usize = 4096;

fn large(l: &Layout) -> bool {
    l.size() >= LARGE && l.align() <= PAGE
}

/// Zeroed pages.
fn pages(len: usize) -> *mut u8 {
    // PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON
    // SAFETY: a new mapping of `len` bytes, at a place the system picks.
    let p = unsafe { mmap(std::ptr::null_mut(), len, 3, 0x1002, -1, 0) };
    if p as isize == -1 { std::ptr::null_mut() } else { p }
}

// SAFETY: a block is made and given back the same way, by its layout; both ways return memory that is aligned and large enough.
unsafe impl GlobalAlloc for Direct {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if large(&l) { pages(l.size()) } else { System.alloc(l) }
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if large(&l) { pages(l.size()) } else { System.alloc_zeroed(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if large(&l) {
            munmap(p, l.size());
        } else {
            System.dealloc(p, l);
        }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        let new = Layout::from_size_align_unchecked(size, l.align());
        if !large(&l) && !large(&new) {
            return System.realloc(p, l, size);
        }
        let to = self.alloc(new);
        if !to.is_null() {
            std::ptr::copy_nonoverlapping(p, to, l.size().min(size));
            self.dealloc(p, l);
        }
        to
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_keep_what_is_in_them_as_they_grow_and_shrink() {
        let of = |n: usize| Layout::from_size_align(n, 8).unwrap();
        // SAFETY: every block is used within its size and given back with its layout.
        unsafe {
            let mut p = Direct.alloc_zeroed(of(1000));
            (0..1000).for_each(|i| *p.add(i) = i as u8);
            let mut n = 1000;
            for m in [LARGE - 1, LARGE, 3 * LARGE + 5, LARGE + 1, 2000] {
                p = Direct.realloc(p, of(n), m);
                n = m;
                assert!((p as usize).is_multiple_of(8) && (0..1000).all(|i| *p.add(i) == i as u8), "{m}");
                *p.add(n - 1) = 7;
            }
            Direct.dealloc(p, of(n));
            let z = Direct.alloc_zeroed(of(2 * LARGE));
            assert!((0..2 * LARGE).step_by(1000).all(|i| *z.add(i) == 0));
            Direct.dealloc(z, of(2 * LARGE));
        }
    }
}
