//! The game image and checked branch redirects: a `call rel32` / `jmp rel32` in the game's code
//! pointed at our function. Our code is inside the same image (truekeys-patch adds it as a section), so
//! the 32-bit displacement reaches it directly. Every site is checked against its stock branch
//! before anything is written; if one differs, nothing is.

use alloc::format;
use alloc::string::String;
use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::win;

static BASE: AtomicUsize = AtomicUsize::new(0);

/// Set once by the runtime's start.
pub fn set_game_base(base: usize) -> bool {
    BASE.compare_exchange(0, base, Ordering::AcqRel, Ordering::Acquire).is_ok()
}

/// Where the game image is mapped (0 before start).
pub fn game_base() -> usize {
    BASE.load(Ordering::Relaxed)
}

/// The mapped image's size (its header's SizeOfImage).
pub fn game_size() -> usize {
    let base = game_base();
    if base == 0 {
        return 0;
    }
    // SAFETY: the mapped image's PE header.
    unsafe {
        let nt = base + ((base + 0x3C) as *const u32).read_unaligned() as usize;
        ((nt + 0x18 + 56) as *const u32).read_unaligned() as usize
    }
}

/// A `call rel32` at `call_rva` that calls `original_rva`, to call `replacement` instead.
#[derive(Clone, Copy)]
pub struct CallSite {
    pub call_rva: u32,
    pub original_rva: u32,
    pub replacement: *const c_void,
}

/// A tail `jmp rel32` at `jump_rva` to `original_rva`, to jump to `replacement` instead.
#[derive(Clone, Copy)]
pub struct TailJumpSite {
    pub jump_rva: u32,
    pub original_rva: u32,
    pub replacement: *const c_void,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookStatus {
    Installed,
    /// Every site already branches to its replacement (nothing written).
    AlreadyPatched,
}

/// Where a jump stub of [`crate::hook::reach`] at `at` goes (`jmp [rip+0]; dq to`), if it is one.
unsafe fn stub_to(at: usize) -> Option<usize> {
    let p = at as *const u8;
    (p.read() == 0xFF && p.add(1).read() == 0x25 && ((at + 2) as *const u32).read_unaligned() == 0)
        .then(|| ((at + 6) as *const u64).read_unaligned() as usize)
}

/// The target of the `opcode rel32` at `at`, if the opcode matches.
unsafe fn branch_target(at: usize, opcode: u8) -> Option<usize> {
    if (at as *const u8).read() != opcode {
        return None;
    }
    let rel = ((at + 1) as *const i32).read_unaligned();
    Some((at as i64 + 5 + i64::from(rel)) as usize)
}

/// Writes `opcode rel32` at `at` branching to `to`.
pub unsafe fn write_branch(at: usize, to: usize, opcode: u8) -> bool {
    let Ok(rel) = i32::try_from(to as i64 - (at as i64 + 5)) else { return false };
    let vp = win::VIRTUAL_PROTECT.get();
    if vp == 0 {
        return false;
    }
    let protect: extern "system" fn(usize, usize, u32, *mut u32) -> i32 = core::mem::transmute(vp);
    let mut old = 0u32;
    if protect(at, 5, 0x40, &mut old) == 0 {
        return false;
    }
    (at as *mut u8).write_volatile(opcode);
    ((at + 1) as *mut i32).write_unaligned(rel);
    let mut unused = 0u32;
    protect(at, 5, old, &mut unused);
    let (fic, gcp) = (win::FLUSH_INSTRUCTION_CACHE.get(), win::GET_CURRENT_PROCESS.get());
    if fic != 0 && gcp != 0 {
        let process: extern "system" fn() -> usize = core::mem::transmute(gcp);
        let flush: extern "system" fn(usize, usize, usize) -> i32 = core::mem::transmute(fic);
        flush(process(), at, 5);
    }
    true
}

/// As [`redirect_with_tail_jumps`] for calls, but a site whose call another mod already turned to
/// its own code is taken over too (our replacement calls the game's function itself, so the other
/// mod's work at that call stops). Only `call rel32` sites. Returns how many were taken over.
///
/// # Safety
/// As [`redirect_with_tail_jumps`]; only for calls whose work the plug-in does instead.
pub unsafe fn redirect_or_take(base: usize, size: usize, calls: &[CallSite]) -> Result<usize, String> {
    let mut todo = alloc::vec::Vec::new();
    let mut taken = 0;
    for c in calls {
        if c.call_rva as usize + 5 > size {
            return Err(format!("site {:#x} outside the image", 0x1_4000_0000u64 + u64::from(c.call_rva)));
        }
        let at = base + c.call_rva as usize;
        let to = c.replacement as usize;
        match branch_target(at, 0xE8) {
            Some(t) if t == to || stub_to(t) == Some(to) => {}
            Some(t) => {
                if t != base + c.original_rva as usize {
                    taken += 1;
                }
                todo.push((at, to));
            }
            None => return Err(format!("site {:#x} is no call", 0x1_4000_0000u64 + u64::from(c.call_rva))),
        }
    }
    let mut reached = alloc::vec::Vec::with_capacity(todo.len());
    for &(at, to) in &todo {
        match crate::hook::reach(base, at, to) {
            Some(r) => reached.push((at, r)),
            None => return Err(format!("replacement {to:#x} out of reach of {at:#x}, and no jump stub could be placed")),
        }
    }
    for (at, to) in reached {
        if !write_branch(at, to, 0xE8) {
            return Err(format!("could not write the branch at {at:#x}"));
        }
    }
    Ok(taken)
}

/// Redirects every call and jump site, or none: each is checked first.
///
/// # Safety
/// `base..base + size` is the mapped supported image; the replacements have the signatures of
/// the functions they stand in for.
pub unsafe fn redirect_with_tail_jumps(base: usize, size: usize, calls: &[CallSite], jumps: &[TailJumpSite]) -> Result<HookStatus, String> {
    let sites = calls
        .iter()
        .map(|c| (c.call_rva, c.original_rva, c.replacement as usize, 0xE8u8))
        .chain(jumps.iter().map(|j| (j.jump_rva, j.original_rva, j.replacement as usize, 0xE9u8)));
    let mut todo = alloc::vec::Vec::new();
    let mut already = 0;
    for (site, original, to, op) in sites {
        if site as usize + 5 > size {
            return Err(format!("site {:#x} outside the image", 0x1_4000_0000u64 + u64::from(site)));
        }
        let at = base + site as usize;
        match branch_target(at, op) {
            Some(t) if t == base + original as usize => todo.push((at, to, op)),
            Some(t) if t == to || stub_to(t) == Some(to) => already += 1,
            _ => {
                return Err(format!(
                    "site {:#x} is not the stock {} to {:#x}",
                    0x1_4000_0000u64 + u64::from(site),
                    if op == 0xE8 { "call" } else { "jmp" },
                    0x1_4000_0000u64 + u64::from(original)
                ))
            }
        }
    }
    if todo.is_empty() && already > 0 {
        return Ok(HookStatus::AlreadyPatched);
    }
    // Out of a branch's reach (our DLL far from the game): through a jump stub in the game image.
    let mut reached = alloc::vec::Vec::with_capacity(todo.len());
    for &(at, to, op) in &todo {
        match crate::hook::reach(base, at, to) {
            Some(r) => reached.push((at, r, op)),
            None => return Err(format!("replacement {to:#x} out of reach of {at:#x}, and no jump stub could be placed")),
        }
    }
    for (at, to, op) in reached {
        if !write_branch(at, to, op) {
            return Err(format!("could not write the branch at {at:#x}"));
        }
    }
    Ok(HookStatus::Installed)
}
