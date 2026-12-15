//! The runtime as a stand-in for the game's FidelityFX loader DLL (`--features standin`).
//!
//! Hosts map the DLLs a game ships beside its exe themselves, bind their imports and call their
//! DllMain before the game's entry point. As `amd_fidelityfx_loader_xbox.dll` the runtime is one
//! of them: the game exe stays as it was (hosts that know builds by the exe's hash keep knowing
//! it), and nothing has to be patched. The original DLL, renamed
//! `amd_fidelityfx_loader_xbox_original.dll`, is imported here, so the host maps and binds it too;
//! each of its exports is a jump to the original's.
//!
//! PengVIn (a native Linux host) serves the FidelityFX loader itself when its FSR 4 is on and then
//! never maps the file. It always maps `vcruntime140_1.dll`, so a second build (`--features
//! pengvin`) stands in for that one the same way. That one starts truekeys on PengVIn only, and
//! where it is mapped there the FidelityFX stand-in leaves the start to it.

use core::ffi::c_void;

use crate::{truekeys_start, TRUEKEYS_IMPORT_DIR};

/// The supported build, checked in the mapped header before anything is touched: its link time
/// stamp and image size, and its import directory (hosts clear the header's copy).
const BUILD_TIME_STAMP: u32 = 0x6AF7_83D4;
const BUILD_IMAGE_SIZE: u32 = 0x0B06_D000;
const BUILD_IMPORT_DIR: [u32; 2] = [0x0679_1AB4, 0x564];

#[cfg(feature = "standin")]
#[link(name = "amd_fidelityfx_loader_xbox_original", kind = "raw-dylib")]
extern "C" {
    #[link_name = "ffxConfigure"]
    fn original_configure();
    #[link_name = "ffxCreateContext"]
    fn original_create_context();
    #[link_name = "ffxDestroyContext"]
    fn original_destroy_context();
    #[link_name = "ffxDispatch"]
    fn original_dispatch();
    #[link_name = "ffxQuery"]
    fn original_query();
}

#[cfg(feature = "pengvin")]
#[link(name = "vcruntime140_1_original", kind = "raw-dylib")]
extern "C" {
    #[link_name = "__CxxFrameHandler4"]
    fn original_frame_handler4();
    #[link_name = "__NLG_Dispatch2"]
    fn original_nlg_dispatch2();
    #[link_name = "__NLG_Return2"]
    fn original_nlg_return2();
}

#[link(name = "api-ms-win-core-libraryloader-l1-2-0", kind = "raw-dylib")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

// The exports: build.rs exports each under the original's name (`/EXPORT:ffxQuery=truekeys_ffx_query`),
// since the import thunks already carry those names. Arguments and results pass through untouched.
macro_rules! forward {
    ($export:ident, $original:ident) => {
        #[no_mangle]
        #[unsafe(naked)]
        pub unsafe extern "C" fn $export() {
            core::arch::naked_asm!("jmp {}", sym $original);
        }
    };
}
#[cfg(feature = "standin")]
mod exports {
    use super::*;
    forward!(truekeys_ffx_configure, original_configure);
    forward!(truekeys_ffx_create_context, original_create_context);
    forward!(truekeys_ffx_destroy_context, original_destroy_context);
    forward!(truekeys_ffx_dispatch, original_dispatch);
    forward!(truekeys_ffx_query, original_query);
}
#[cfg(feature = "pengvin")]
mod exports {
    use super::*;
    forward!(truekeys_frame_handler4, original_frame_handler4);
    forward!(truekeys_nlg_dispatch2, original_nlg_dispatch2);
    forward!(truekeys_nlg_return2, original_nlg_return2);
}

/// Whether this copy is the one to start truekeys: the PengVIn build on PengVIn, the other one
/// elsewhere (and on PengVIn when it is the only one there).
unsafe fn ours_to_start() -> bool {
    let native = truekeys_host::native::detect();
    if cfg!(feature = "pengvin") {
        return native;
    }
    !native || !is_truekeys(GetModuleHandleW(PENGVIN_SLOT.as_ptr()) as usize)
}

const PENGVIN_SLOT: [u16; 19] = {
    let name = b"vcruntime140_1.dll\0";
    let mut wide = [0u16; 19];
    let mut i = 0;
    while i < name.len() {
        wide[i] = name[i] as u16;
        i += 1;
    }
    wide
};

/// Whether the mapped DLL at `base` is truekeys' (its entry point's export).
unsafe fn is_truekeys(base: usize) -> bool {
    base != 0 && truekeys_host::win::exported(base, "truekeys_dll_main") != 0
}

/// Whether the image at `base` is the supported build (its mapped PE header).
unsafe fn supported(base: usize) -> bool {
    if (base as *const u16).read_unaligned() != 0x5A4D {
        return false;
    }
    let nt = base + ((base + 0x3C) as *const u32).read_unaligned() as usize;
    let stamp = ((nt + 8) as *const u32).read_unaligned();
    let size = ((nt + 0x18 + 56) as *const u32).read_unaligned();
    stamp == BUILD_TIME_STAMP && size == BUILD_IMAGE_SIZE
}

/// Whether the image already carries truekeys (an exe the old patcher wrote: a `.tkeys` section).
/// Then that copy runs and this one only forwards; two would hook the same code.
unsafe fn patched(base: usize) -> bool {
    let nt = base + ((base + 0x3C) as *const u32).read_unaligned() as usize;
    let count = ((nt + 6) as *const u16).read_unaligned() as usize;
    let optional = ((nt + 0x14) as *const u16).read_unaligned() as usize;
    let first = nt + 0x18 + optional;
    (0..count.min(96)).any(|i| core::slice::from_raw_parts((first + 40 * i) as *const u8, 8).starts_with(b".tkeys"))
}

/// The DLL's entry point (build.rs: `/ENTRY`). On process attach: the game's image is mapped and
/// its imports bound, its entry point not run yet; start truekeys on it, as the patched exe's
/// entry stub does. Another build: only the forwarding.
#[no_mangle]
pub extern "system" fn truekeys_dll_main(_module: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: the host's GetModuleHandleW(NULL) gives the game's image; its header is mapped.
        let base = unsafe { GetModuleHandleW(core::ptr::null()) } as usize;
        if base != 0 && unsafe { ours_to_start() && supported(base) && !patched(base) } {
            // SAFETY: written once, before truekeys_start reads it, on the loading thread.
            unsafe { core::ptr::write_volatile(&raw mut TRUEKEYS_IMPORT_DIR, BUILD_IMPORT_DIR) };
            truekeys_start(base);
        }
    }
    1
}
