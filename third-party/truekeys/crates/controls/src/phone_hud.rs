//! Visibility of the game's cellphone HUD on the supported build.
//! This is the component's visibility flag, independent of which app has focus.

use crate::peek::{ptr, r16, r32, r64, r8};

const HUD_MANAGER: usize = 0x0999_ABD8;
const CELLPHONE: u32 = 0xC44A_10D7;
const STANDARD_STATE: usize = 0x04DF_8430;

pub fn visible(base: usize) -> bool {
    let manager = r64(base + HUD_MANAGER);
    if !ptr(manager) {
        return false;
    }
    let entries = r64(manager + 0x20);
    let count = usize::from(r16(manager + 0x28));
    if !ptr(entries) || !(1..=4096).contains(&count) {
        return false;
    }

    // The manager sorts its 16-byte entries by component hash.
    let mut range = 0..count;
    while !range.is_empty() {
        let middle = range.start + (range.end - range.start) / 2;
        let entry = entries + middle * 16;
        let hash = r32(entry);
        if hash < CELLPHONE {
            range.start = middle + 1;
        } else if hash > CELLPHONE {
            range.end = middle;
        } else {
            let component = r64(entry + 8);
            if !ptr(component) {
                return false;
            }
            let vtable = r64(component);
            if !ptr(vtable) || r64(vtable + 0x28) != base + STANDARD_STATE {
                return false;
            }
            let flags = r32(component + 0x34);
            return r8(component + 0x3A) == 2 && r16(component + 0x38) == 0 && flags & 3 != 1;
        }
    }
    false
}
