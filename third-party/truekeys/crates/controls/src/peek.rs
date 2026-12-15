//! Reads of game memory that can't fault: each is a copy through `ReadProcessMemory`
//! ([`host::os::read_memory`]), so a pointer into a page that isn't there gives 0 / None instead of
//! a crash. For walking structures the game may be building or tearing down while we look (the
//! menus' focus trees, the inventory).

#![cfg_attr(test, allow(dead_code))]

use alloc::vec::Vec;

#[cfg(not(test))]
fn raw(at: usize, out: &mut [u8]) -> bool {
    host::os::read_memory(at, out)
}
/// Tests have no game to read.
#[cfg(test)]
fn raw(_at: usize, _out: &mut [u8]) -> bool {
    false
}

pub fn copy(at: usize, len: usize) -> Option<Vec<u8>> {
    if len == 0 || len > (64 << 20) {
        return None;
    }
    let mut b = alloc::vec![0u8; len];
    raw(at, &mut b).then_some(b)
}

fn read<const N: usize>(at: usize) -> [u8; N] {
    let mut b = [0u8; N];
    if !raw(at, &mut b) {
        b = [0; N];
    }
    b
}

pub fn r64(at: usize) -> usize {
    u64::from_le_bytes(read::<8>(at)) as usize
}
pub fn r32(at: usize) -> u32 {
    u32::from_le_bytes(read::<4>(at))
}
pub fn r16(at: usize) -> u16 {
    u16::from_le_bytes(read::<2>(at))
}
pub fn r8(at: usize) -> u8 {
    read::<1>(at)[0]
}
pub fn rf32(at: usize) -> f32 {
    f32::from_bits(r32(at))
}

/// A plausible user-space pointer (4-byte aligned).
pub fn ptr(at: usize) -> bool {
    at >= 0x1_0000 && (at as u64 >> 47) == 0 && at % 4 == 0
}

/// An object the game's own functions may be called on: readable, its vtable inside the game image.
pub fn obj(base: usize, at: usize) -> bool {
    ptr(at) && {
        let vt = r64(at);
        vt >= base && vt < base + 0x0C00_0000
    }
}

/// `v` as `game+0x...` when it points into the image, else plain hex.
pub fn rel(base: usize, v: usize) -> alloc::string::String {
    if v >= base && v < base + 0x0C00_0000 { alloc::format!("game+{:#x}", v - base) } else { alloc::format!("{v:#x}") }
}

/// Hex rows of `len` bytes at `at`, 16 a row, with the four f32 each row holds (dumps).
pub fn rows(out: &mut Vec<alloc::string::String>, at: usize, len: usize, pad: &str) {
    use core::fmt::Write as _;
    let Some(b) = copy(at, len) else {
        out.push(alloc::format!("{pad}(not readable)"));
        return;
    };
    for (row, c) in b.chunks(16).enumerate() {
        let mut l = alloc::format!("{pad}+{:03x}:", row * 16);
        for x in c {
            let _ = write!(l, " {x:02x}");
        }
        l.push_str("  ");
        for f in c.chunks(4).filter(|f| f.len() == 4) {
            let v = f32::from_le_bytes([f[0], f[1], f[2], f[3]]);
            if v.is_finite() && (v == 0.0 || (v.abs() > 1e-6 && v.abs() < 1e7)) {
                let _ = write!(l, " {v:>11.4}");
            } else {
                l.push_str("           -");
            }
        }
        out.push(l);
    }
}
