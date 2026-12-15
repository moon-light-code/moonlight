//! The memory functions the compiler expects (no C runtime is linked). The loops use volatile
//! accesses so LLVM can't turn them back into calls to themselves. Signatures are the C runtime's.

use core::ffi::c_void;

#[no_mangle]
pub unsafe extern "C" fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    let (d, s) = (dst.cast::<u8>(), src.cast::<u8>());
    let mut i = 0;
    while i < n {
        d.add(i).write_volatile(s.add(i).read_volatile());
        i += 1;
    }
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memmove(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    let (d, s) = (dst.cast::<u8>(), src.cast::<u8>());
    if (d as usize) < (s as usize) {
        let mut i = 0;
        while i < n {
            d.add(i).write_volatile(s.add(i).read_volatile());
            i += 1;
        }
    } else {
        let mut i = n;
        while i > 0 {
            i -= 1;
            d.add(i).write_volatile(s.add(i).read_volatile());
        }
    }
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memset(dst: *mut c_void, c: i32, n: usize) -> *mut c_void {
    let d = dst.cast::<u8>();
    let mut i = 0;
    while i < n {
        d.add(i).write_volatile(c as u8);
        i += 1;
    }
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> i32 {
    let (a, b) = (a.cast::<u8>(), b.cast::<u8>());
    let mut i = 0;
    while i < n {
        let (x, y) = (a.add(i).read_volatile(), b.add(i).read_volatile());
        if x != y {
            return i32::from(x) - i32::from(y);
        }
        i += 1;
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn bcmp(a: *const c_void, b: *const c_void, n: usize) -> i32 {
    memcmp(a, b, n)
}

/// The MSVC target's stack probe for frames over a page.
#[no_mangle]
#[unsafe(naked)]
pub unsafe extern "C" fn __chkstk() {
    // rax = frame size. Touch each page below rsp, then return (rsp unchanged).
    core::arch::naked_asm!(
        "push rcx",
        "push rax",
        "lea rcx, [rsp + 24]",
        "2:",
        "cmp rax, 0x1000",
        "jb 3f",
        "sub rcx, 0x1000",
        "test [rcx], rcx",
        "sub rax, 0x1000",
        "jmp 2b",
        "3:",
        "sub rcx, rax",
        "test [rcx], rcx",
        "pop rax",
        "pop rcx",
        "ret",
    );
}

#[no_mangle]
pub static _fltused: i32 = 0;

/// The MSVC exception personality routine some library code refers to. Nothing here unwinds
/// (panics abort), so it never handles anything: 1 = ExceptionContinueSearch.
#[no_mangle]
pub unsafe extern "C" fn __CxxFrameHandler3(_record: *mut u8, _frame: *mut u8, _context: *mut u8, _dispatcher: *mut u8) -> i32 {
    1
}
