//! Hosts that are no Windows at all: PengVIn, a native Linux program that maps the game and answers
//! its Windows calls itself. Nothing here is used on Windows or Wine: [`detect`] goes by the
//! process's module list, which those always have and PengVIn doesn't.
//!
//! What such a host doesn't give a plug-in, and where it comes from instead:
//! - functions: the game's own imported `GetModuleHandleW` / `GetProcAddress` (win.rs walks the
//!   module list otherwise);
//! - `VirtualProtect`, `VirtualQuery`, the process heap, `ReadProcessMemory`,
//!   `FlushInstructionCache`: our own, on the C library already in the process ([`os`]);
//! - window messages (focus, buttons, wheel, raw mouse movement): read from the display server
//!   ([`pointer`]). Keys need nothing: the host fills the game's keyboard table.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub mod os;
pub mod pointer;

static ON: AtomicBool = AtomicBool::new(false);
static GET_MODULE_HANDLE_W: AtomicUsize = AtomicUsize::new(0);
static GET_PROC_ADDRESS: AtomicUsize = AtomicUsize::new(0);

/// Whether the game runs on a native host (after [`detect`]).
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Whether the process has no Windows module list: no Windows, no Wine.
///
/// # Safety
/// A thread of the game: GS points at its thread block.
pub unsafe fn detect() -> bool {
    let peb: usize;
    core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags));
    peb != 0 && ((peb + 0x18) as *const usize).read_unaligned() == 0
}

/// Sets the native host up: the game's two imported look-up functions, and the C library. False
/// when something it needs isn't there (win::report then names the functions missing).
///
/// # Safety
/// [`detect`] said yes; the addresses are the game's bound imports.
pub unsafe fn init(get_module_handle_w: usize, get_proc_address: usize) -> bool {
    GET_MODULE_HANDLE_W.store(get_module_handle_w, Ordering::Relaxed);
    GET_PROC_ADDRESS.store(get_proc_address, Ordering::Relaxed);
    let libc = os::init();
    ON.store(true, Ordering::Relaxed);
    libc && get_module_handle_w != 0 && get_proc_address != 0
}

/// The function `name` of `module`: ours where the host has none, else the host's. 0 for none.
pub fn function(module: &str, name: &str) -> usize {
    let own = os::function(name);
    // The host has no mouse, cursor or focus functions in user32; asking each time only fills its log.
    if own != 0 || module.eq_ignore_ascii_case("user32.dll") {
        return own;
    }
    let (gmh, gpa) = (GET_MODULE_HANDLE_W.load(Ordering::Relaxed), GET_PROC_ADDRESS.load(Ordering::Relaxed));
    if gmh == 0 || gpa == 0 || module.len() >= 64 || name.len() >= 64 {
        return 0;
    }
    let mut wide = [0u16; 64];
    for (w, b) in wide.iter_mut().zip(module.bytes()) {
        *w = u16::from(b);
    }
    let mut narrow = [0u8; 64];
    narrow[..name.len()].copy_from_slice(name.as_bytes());
    // SAFETY: the documented signatures; both names end in a null.
    unsafe {
        let m = core::mem::transmute::<usize, extern "system" fn(*const u16) -> usize>(gmh)(wide.as_ptr());
        if m == 0 {
            return 0;
        }
        core::mem::transmute::<usize, extern "system" fn(usize, *const u8) -> usize>(gpa)(m, narrow.as_ptr())
    }
}
