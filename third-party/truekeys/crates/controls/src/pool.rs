//! The pool table's modes, told by what the game reads.
//!
//! - Moving the cue ball (Space) and the point the cue hits it at (E held, "adjust cue") are the
//!   same two unnamed actions. A pad's stick does nothing else there, but the actions a key sends
//!   reach every reader: WASD would walk the player away from the table, and turn the shot while
//!   the cue is adjusted. So the `[pool_ball]` section goes in front of the others for the first
//!   (its keys send the ball's actions alone) and `[pool_cue]` for the second, where the mouse
//!   moves the point and WASD do nothing.
//! - In the shot's view the mouse doesn't turn the camera.

/// Moving the ball, or the point the cue hits: up / down, left / right (no names known).
const MOVE_UD: usize = 0x2FE;
const MOVE_LR: usize = 0x2FF;
/// MINIGAME_POOL_ADJUST_AIM_LR: read in all of these modes, so a read of it starts the look at the
/// others.
pub const AIM_LR: usize = 0x302;
/// MINIGAME_POOL_RESET_SPIN: the shot's view, "adjust cue" included.
const RESET_SPIN: usize = 0x303;
/// MINIGAME_POOL_SET_POWER: the shot's view, but not in "adjust cue".
const SET_POWER: usize = 0x304;
/// MOVE_LR and SPRINT: the first isn't read in the shot's view, the second not while the ball is
/// placed. (As a mode starts or ends, the game reads nearly everything for a moment.)
const WALK_LR: usize = 0x41;
const SPRINT: usize = 0x30;

pub fn watches_action(id: usize) -> bool {
    matches!(id, MOVE_UD | MOVE_LR | AIM_LR | RESET_SPIN | SET_POWER | WALK_LR | SPRINT)
}

/// How many frames back a read counts: one that should be there, and one that should not (shorter,
/// so a mode is told soon after the one before it ends).
const THERE: u32 = 20;
const GONE: u32 = 6;

/// The shot's view: aiming, pulling the cue back, "adjust cue". (`read`: the game read this action
/// within so many frames.)
pub fn shot(read: impl Fn(usize, u32) -> bool) -> bool {
    read(AIM_LR, THERE) && read(RESET_SPIN, THERE) && !read(WALK_LR, GONE)
}

/// "Adjust cue" in the shot's view: the point the cue hits.
pub fn adjusting(read: impl Fn(usize, u32) -> bool) -> bool {
    shot(&read) && read(MOVE_UD, GONE) && read(MOVE_LR, GONE) && !read(SET_POWER, GONE)
}

/// The cue ball is being placed.
pub fn placing(read: impl Fn(usize, u32) -> bool) -> bool {
    read(AIM_LR, THERE) && read(MOVE_UD, THERE) && read(MOVE_LR, THERE) && ![SET_POWER, RESET_SPIN, SPRINT].iter().any(|&id| read(id, GONE))
}

/// The mouse as the stick that moves the point the cue hits (cable.rs's, one for each way).
#[derive(Clone, Copy, Default)]
pub struct Cue {
    x: crate::cable::Stick,
    y: crate::cable::Stick,
}

impl Cue {
    /// One frame: the mouse's counts (right +, down +), the sensitivity, the frame's length. The
    /// values of (MOVE_LR, MOVE_UD): both 0, or neither (the game moves the ball only then).
    pub fn step(&mut self, (dx, dy): (i32, i32), sensitivity: f32, dt_ms: u64) -> (f32, f32) {
        let (x, y) = (self.x.step(dx, sensitivity, dt_ms), self.y.step(dy, sensitivity, dt_ms));
        match (x != 0.0, y != 0.0) {
            (true, false) => (x, NUDGE),
            (false, true) => (NUDGE, y),
            _ => (x, y),
        }
    }
}

/// As `[pool_ball]`'s keys nudge the other axis.
const NUDGE: f32 = 0.01;

/// The actions Cue's values are for.
pub const CUE: (usize, usize) = (MOVE_LR, MOVE_UD);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_modes_are_told_by_the_reads() {
        #[derive(Debug, PartialEq)]
        struct Mode { placing: bool, shot: bool, adjusting: bool }
        let mode = |ids: &'static [usize]| {
            let read = |id: usize, _: u32| ids.contains(&id);
            Mode { placing: placing(read), shot: shot(read), adjusting: adjusting(read) }
        };
        const NONE: Mode = Mode { placing: false, shot: false, adjusting: false };
        // As logged.
        assert_eq!(mode(&[MOVE_UD, MOVE_LR, 0x301, AIM_LR, WALK_LR, 0x42]), Mode { placing: true, ..NONE });
        assert_eq!(mode(&[SPRINT, 0x300, AIM_LR, RESET_SPIN, SET_POWER]), Mode { shot: true, ..NONE });
        assert_eq!(mode(&[SPRINT, MOVE_UD, MOVE_LR, AIM_LR, RESET_SPIN]), Mode { shot: true, adjusting: true, ..NONE });
        assert_eq!(mode(&[MOVE_UD, MOVE_LR, 0x301, WALK_LR, 0x42]), NONE, "walking round the table");
        assert_eq!(mode(&[SPRINT, WALK_LR, 0x42]), NONE, "on foot");
        assert_eq!(mode(&[]), NONE);
        let all = |_: usize, _: u32| true;
        assert!(!placing(all) && !shot(all) && !adjusting(all), "nearly everything at once");
    }

    #[test]
    fn the_mouse_moves_the_cue_both_ways() {
        let step = |d| Cue::default().step(d, 1.0, 16);
        assert_eq!(step((0, 0)), (0.0, 0.0));
        // Right and down are +, as the stick's; a straight move still moves the other axis a hair.
        assert_eq!(step((200, 0)), (1.0, NUDGE));
        assert_eq!(step((0, -200)), (NUDGE, -1.0));
        assert_eq!(step((-200, 200)), (-1.0, 1.0));
    }
}
