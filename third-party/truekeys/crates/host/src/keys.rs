//! The game's keyboard table: two 256-byte buffers indexed by virtual-key code (0x80 = down) and
//! the index of the current one, static data of the supported image (read by the game's keyboard
//! input source at 0x1452399C1).

const KEYBOARD_STATE: usize = 0x09AB_17E8;
const KEYBOARD_CURRENT: usize = 0x09AB_1AE8;

/// One copy of the current buffer.
#[derive(Clone)]
pub struct KeyTable(pub [u8; 256]);

impl KeyTable {
    pub fn down(&self, vk: u8) -> bool {
        self.0[vk as usize] & 0x80 != 0
    }
}

/// Whether key `vk` is down in the current buffer.
pub fn down(vk: u8) -> bool {
    let base = crate::hooks::game_base();
    // SAFETY: static data of the mapped image (plain bytes).
    base != 0
        && unsafe {
            let cur = core::ptr::read_volatile((base + KEYBOARD_CURRENT) as *const u32) as usize & 1;
            core::ptr::read_volatile((base + KEYBOARD_STATE + 256 * cur + usize::from(vk)) as *const u8) & 0x80 != 0
        }
}

/// Copies the current buffer, again if the game flipped buffers during the copy.
pub fn read_game_keyboard() -> KeyTable {
    let base = crate::hooks::game_base();
    let mut t = KeyTable([0; 256]);
    if base == 0 {
        return t;
    }
    // SAFETY: static data of the mapped image (plain bytes).
    unsafe {
        let index = || core::ptr::read_volatile((base + KEYBOARD_CURRENT) as *const u32) & 1;
        let mut cur = index();
        for _ in 0..4 {
            let from = (base + KEYBOARD_STATE + 256 * cur as usize) as *const u8;
            for i in 0..256 {
                t.0[i] = core::ptr::read_volatile(from.add(i));
            }
            let after = index();
            if after == cur {
                break;
            }
            cur = after;
        }
    }
    t
}
