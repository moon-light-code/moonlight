//! Values read from the game's own state.
//!
//! The gameplay camera's field of view: GET_GAMEPLAY_CAM_FOV (0x143CD1EA0) takes the command
//! lock, asks 0x145073C10 for the camera frame (a plain load of the global 0x1499FECE8) and reads
//! the float at +0x1D0 (0x143CE2089), with no null check: before a world camera exists the frame
//! is null and the command crashes. So the global is read here directly, null-checked, after
//! checking both pieces of code still say that.

use crate::hooks::game_base;

const FRAME_GETTER: usize = 0x0507_3C10;
/// `mov rax, [rip+0x498B0D1]` (= 0x1499FECE8); `ret`.
const FRAME_GETTER_CODE: [u8; 8] = [0x48, 0x8B, 0x05, 0xD1, 0xB0, 0x98, 0x04, 0xC3];
const FRAME_GLOBAL: usize = 0x099F_ECE8;
const FOV_LOAD: usize = 0x03CE_2089;
/// `vmovss xmm0, [rax+0x1D0]`.
const FOV_LOAD_CODE: [u8; 8] = [0xC5, 0xFA, 0x10, 0x80, 0xD0, 0x01, 0x00, 0x00];
const FOV_OFFSET: usize = 0x1D0;

/// The gameplay camera's field of view in degrees; 0 when there is no camera (boot, loading) or
/// the code differs.
pub fn gameplay_fov() -> f32 {
    let base = game_base();
    if base == 0 {
        return 0.0;
    }
    // SAFETY: code bytes of the mapped image are compared first; the global is static data; the
    // frame is the game's live camera frame object when non-null.
    unsafe {
        let code = |at: usize, want: &[u8]| core::slice::from_raw_parts((base + at) as *const u8, want.len()) == want;
        if !code(FRAME_GETTER, &FRAME_GETTER_CODE) || !code(FOV_LOAD, &FOV_LOAD_CODE) {
            return 0.0;
        }
        let frame = core::ptr::read_volatile((base + FRAME_GLOBAL) as *const usize);
        if frame < 0x10000 {
            return 0.0;
        }
        let fov = core::ptr::read_volatile((frame + FOV_OFFSET) as *const f32);
        if fov.is_finite() && (1.0..=170.0).contains(&fov) { fov } else { 0.0 }
    }
}
