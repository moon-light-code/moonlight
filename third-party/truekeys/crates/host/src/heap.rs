//! The allocator: the process heap (`HeapAlloc` / `HeapFree` / `HeapReAlloc`, found by win.rs).
//! The heap gives 16-byte alignment; larger alignments over-allocate and keep the heap pointer
//! just before the aligned block.

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::win;

pub struct Heap;

static HEAP: AtomicUsize = AtomicUsize::new(0);
const HEAP_ALIGN: usize = 16;

fn heap() -> usize {
    let h = HEAP.load(Ordering::Relaxed);
    if h != 0 {
        return h;
    }
    let f = win::GET_PROCESS_HEAP.get();
    if f == 0 {
        return 0;
    }
    // SAFETY: GetProcessHeap's documented signature.
    let h = unsafe { core::mem::transmute::<usize, extern "system" fn() -> usize>(f)() };
    HEAP.store(h, Ordering::Relaxed);
    h
}

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let (h, f) = (heap(), win::HEAP_ALLOC.get());
        if h == 0 || f == 0 {
            return core::ptr::null_mut();
        }
        let alloc: extern "system" fn(usize, u32, usize) -> *mut u8 = core::mem::transmute(f);
        if l.align() <= HEAP_ALIGN {
            return alloc(h, 0, l.size().max(1));
        }
        let raw = alloc(h, 0, l.size() + l.align() + 8);
        if raw.is_null() {
            return raw;
        }
        let aligned = ((raw as usize + 8 + l.align() - 1) & !(l.align() - 1)) as *mut u8;
        (aligned as *mut usize).sub(1).write(raw as usize);
        aligned
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        let (h, f) = (heap(), win::HEAP_FREE.get());
        if h == 0 || f == 0 || p.is_null() {
            return;
        }
        let free: extern "system" fn(usize, u32, *mut u8) -> i32 = core::mem::transmute(f);
        let raw = if l.align() <= HEAP_ALIGN { p } else { (p as *mut usize).sub(1).read() as *mut u8 };
        free(h, 0, raw);
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let (h, f) = (heap(), win::HEAP_REALLOC.get());
        if l.align() <= HEAP_ALIGN && h != 0 && f != 0 {
            let re: extern "system" fn(usize, u32, *mut u8, usize) -> *mut u8 = core::mem::transmute(f);
            return re(h, 0, p, new.max(1));
        }
        let n = self.alloc(Layout::from_size_align_unchecked(new, l.align()));
        if !n.is_null() {
            core::ptr::copy_nonoverlapping(p, n, l.size().min(new));
            self.dealloc(p, l);
        }
        n
    }
}
