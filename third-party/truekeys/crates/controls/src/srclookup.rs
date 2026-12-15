//! The weapon wheel's LB-only mappings. The wheel stays open while a press mapping of
//! its own input context holds; that mapping (binding 0x202B5, source LB 0x3008) is not in the
//! player's action table, so the native bindings never reach it. The input mapper keeps per-source
//! state in hash tables looked up with `0x145091FF0(table, out, &key)` (key = source id); its walk
//! over a context's mappings (0x1401D6800) looks up each mapping's sources with the mapping slot in
//! r12. The 12 call sites are passed straight through; a lookup of LB from that walk records the
//! mapping, which the mod then rebinds to the wheel's native key (WHEELMAP lines).
//!
//! The vehicle / radio menu works the same way: it opens and stays open while a hidden mapping on
//! the D-pad's left (0x3003) holds. Those are rebound to a spare key, F15 (RADIOMAP), which
//! the default file toggles with Q in vehicles and holds with the left arrow. Hidden mappings on
//! only the D-pad's up, down or right (the menu's rail, door and safe keypads) go to the up / down /
//! right arrows (DPADMAP).

use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};

use host::hooks::CallSite;

const LOOKUP: u32 = 0x0509_1FF0;
const CALLS: [u32; 12] = [
    0x001D_688A, 0x001D_694B, 0x00EE_B022, 0x00EE_B14C, 0x00EE_B209, 0x010E_6C5A, 0x01B7_ED1F, 0x041C_BBFA,
    0x041C_BD28, 0x041C_C9D5, 0x041C_CA84, 0x054C_F830,
];

static BASE: AtomicUsize = AtomicUsize::new(0);
/// The sources whose mappings are caught: LB (the wheel), L3 and R3 (focus mode's combo), the
/// D-pad's left (the vehicle / radio menu), up, down and right (that menu's rail, the keypads'
/// buttons).
const WATCH: [u32; 7] = [0x3008, 0x300A, 0x300D, 0x3003, 0x3000, 0x3002, 0x3001];

type Lookup = unsafe extern "system" fn(*mut u8, *mut u8, *const u32) -> u64;

/// Entered from the game's `call 0x145091FF0`: the return address goes to `lookup` as a 4th
/// argument.
#[unsafe(naked)]
unsafe extern "system" fn stub(_: *mut u8, _: *mut u8, _: *const u32) -> u64 {
    // The caller's r12 too: at 0x1401D688A it points at the current mapping's slot.
    core::arch::naked_asm!("mov [rip + {r12}], r12", "mov r9, [rsp]", "jmp {}", sym lookup, r12 = sym CALLER_R12);
}

/// The caller's r12 at the last lookup.
static CALLER_R12: AtomicUsize = AtomicUsize::new(0);
/// Mappings seen holding a watched source at site 0x1401D688A (the mapping pointers, distinct).
/// One walk passes well over 32 of them once the D-pad's left is watched: a smaller list dropped the
/// later ones (the radio menu's among them).
const MAPS_MAX: usize = 256;
#[allow(clippy::declare_interior_mutable_const)]
const ZU: AtomicUsize = AtomicUsize::new(0);
static LB_MAPPINGS: [AtomicUsize; MAPS_MAX] = [ZU; MAPS_MAX];


unsafe extern "system" fn lookup(table: *mut u8, out: *mut u8, key: *const u32, ret: usize) -> u64 {
    if !key.is_null() && WATCH.contains(&key.read_unaligned()) {
        let base = BASE.load(Ordering::Relaxed);
        // The call site: the return address minus the 5-byte call.
        let site = ret.wrapping_sub(base).wrapping_sub(5) as u32;
        if site == 0x001D_688A || site == 0x001D_694B {
            let slot = CALLER_R12.load(Ordering::Relaxed);
            if slot > 0x10000 && slot & 7 == 0 {
                let mapping = (slot as *const usize).read_unaligned();
                if mapping > 0x10000 && mapping & 7 == 0 {
                    for m in &LB_MAPPINGS {
                        match m.compare_exchange(0, mapping, Ordering::AcqRel, Ordering::Relaxed) {
                            Ok(_) => break,
                            Err(cur) if cur == mapping => break,
                            Err(_) => {}
                        }
                    }
                }
            }
        }
    }
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the stock function these sites called, with its own arguments.
    let original: Lookup = core::mem::transmute(base + LOOKUP as usize);
    original(table, out, key)
}

pub fn sites() -> Vec<CallSite> {
    CALLS.iter().map(|&call_rva| CallSite { call_rva, original_rva: LOOKUP, replacement: stub as *const c_void }).collect()
}

pub fn set_base(base: usize) {
    BASE.store(base, Ordering::Release);
}

/// The captured mappings, cleared (so a mapping the game puts LB back on is caught again).
pub fn take_lb_mappings() -> Vec<usize> {
    let mut out = Vec::new();
    for m in &LB_MAPPINGS {
        let v = m.swap(0, Ordering::AcqRel);
        if v != 0 {
            out.push(v);
        }
    }
    out
}
