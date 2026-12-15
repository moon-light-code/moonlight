//! The title's `memcpy`, `memmove` and `memset`, in place of the host C runtime's.
//!
//! Under Wine these imports land in Wine's `ucrtbase`: an SSE2 loop of 16-byte
//! stores for copies, and 32 bytes per iteration for fills. A `perf` profile of
//! gameplay showed the title's job threads spending 2 to 9% of their time there.
//! The AVX2 versions in [`ops`] copy 1.4 to 2.5 times as fast for blocks up to
//! 16 KiB, measured on a Ryzen 5 7600X. Opt-in with `LARP_CRT_MEM=1`. A 12-minute gameplay run with it
//! on showed no fps change beyond run-to-run noise (about +-2 fps), so the host's stays the default.
//!
//! `memcpy` is `memmove` here, as on the console and with MSVC's CRT: a title
//! can depend on overlapping copies coming out right.

use std::ffi::c_void;

use crate::{HleExport, HleModule};

#[path = "crtmem/ops.rs"]
mod ops;

extern "C" fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    // SAFETY: the C contract: `src` readable and `dst` writable for `n` bytes.
    unsafe { ops::move_bytes(dst.cast(), src.cast(), n) };
    dst
}

extern "C" fn memmove(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    // SAFETY: as for `memcpy`.
    unsafe { ops::move_bytes(dst.cast(), src.cast(), n) };
    dst
}

extern "C" fn memset(dst: *mut c_void, c: i32, n: usize) -> *mut c_void {
    // SAFETY: the C contract: `dst` writable for `n` bytes.
    unsafe { ops::set_bytes(dst.cast(), c as u8, n) };
    dst
}

fn enabled() -> bool {
    std::env::var("LARP_CRT_MEM")
        .is_ok_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("on")
        })
        && std::arch::is_x86_feature_detected!("avx2")
}

pub(crate) fn module() -> HleModule {
    let exports = if enabled() {
        vec![
            HleExport { name: "memcpy", address: memcpy as *const () as usize },
            HleExport { name: "memmove", address: memmove as *const () as usize },
            HleExport { name: "memset", address: memset as *const () as usize },
        ]
    } else {
        Vec::new()
    };
    HleModule {
        name: "crtmem",
        // Where a title's CRT imports them from; other names in these DLLs
        // still go to the host (the lookup is by name).
        dlls: &["vcruntime140*", "ucrtbase.dll", "api-ms-win-crt-string-*", "msvcrt.dll"],
        exports,
    }
}
