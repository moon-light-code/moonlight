//! The trigger pressure note: a message in the game's own help text box (its UI feed), shown once
//! each time the player gets into the game world. (The feed's progress toasts, channel 12, take a
//! plain text too, but nothing was drawn for it in game.)

use alloc::string::String;
use alloc::vec::Vec;

/// The UI feed manager (a pointer; set while the game's UI is up).
const FEED: usize = 0x078A_EF28;
/// The feed's table of conditions (`uiFeedConditions`), which FEED_ALLOWED reads.
const FEED_CONDITIONS: usize = 0x1448;
/// `(feed, channel, kind) -> bool`: may this be shown now? The same check every post goes through
/// (one that fails it is dropped).
const FEED_ALLOWED: usize = 0x0225_C3B0;
/// `(feed, seconds, text)`: shows the text in the help text box for that long. Copies the text.
const POST_HELP: usize = 0x0225_CAA0;
/// What POST_HELP posts to / as.
const HELP_CHANNEL: u32 = 4;
const HELP_KIND: u32 = 0xEDE1_1BCF;
/// How long the note stays.
const SHOW_SECONDS: f32 = 7.0;
/// The same in ms: a second note waits this long so it doesn't replace the first.
pub const SHOW_MS: u64 = 7_000;

/// The functions' first bytes in the supported build: nothing is called unless both match.
const PROLOGUES: [(usize, [u8; 10]); 2] = [
    (FEED_ALLOWED, [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC]),
    (POST_HELP, [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xA8, 0x00]),
];

/// How long the player must have had control before the note (the load's fade-in is over).
const SETTLE_MS: u64 = 3000;
/// How often to ask again while the game doesn't take toasts.
const RETRY_MS: u64 = 500;

/// When the note is due: once per load into the world.
pub struct Notice {
    /// Not shown yet since the world was last gone.
    owed: bool,
    playing_since: Option<u64>,
    next_try: u64,
}

impl Default for Notice {
    fn default() -> Self {
        Notice { owed: true, playing_since: None, next_try: 0 }
    }
}

impl Notice {
    /// One tick: `world`: there is a player character (none while the game loads); `playing`: the
    /// player has control (no menu, no cutscene). Returns whether to try to show the note now.
    pub fn due(&mut self, world: bool, playing: bool, now: u64) -> bool {
        if !world {
            *self = Notice::default();
            return false;
        }
        if !playing {
            self.playing_since = None;
            return false;
        }
        let since = *self.playing_since.get_or_insert(now);
        if !self.owed || now.saturating_sub(since) < SETTLE_MS || now < self.next_try {
            return false;
        }
        self.next_try = now + RETRY_MS;
        true
    }

    /// The note was shown (or can't be): nothing more until the next load.
    pub fn done(&mut self) {
        self.owed = false;
    }
}

/// The note's text, for the pressure key `key` (as the bindings file names it).
pub fn text(key: &str) -> String {
    let key = crate::meter::key_label(key);
    alloc::format!("Trigger pressure: tap {key}, then move the mouse up or down to set it.")
}

/// Shows `text` in the help text box. Ok(false): the game doesn't take messages right now.
///
/// # Safety
/// `base`: the supported image, mapped; call from the per-frame step.
pub unsafe fn post(base: usize, text: &str) -> Result<bool, String> {
    for (rva, bytes) in &PROLOGUES {
        if core::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) != bytes {
            return Err(alloc::format!("game function {:#x} is not as expected", rva + 0x1_4000_0000));
        }
    }
    let feed = ((base + FEED) as *const usize).read();
    if feed < 0x10000 || ((feed + FEED_CONDITIONS) as *const usize).read() < 0x10000 {
        return Ok(false);
    }
    let allowed: unsafe extern "system" fn(usize, u32, u32) -> u8 = core::mem::transmute(base + FEED_ALLOWED);
    if allowed(feed, HELP_CHANNEL, HELP_KIND) == 0 {
        return Ok(false);
    }
    let mut c: Vec<u8> = text.bytes().filter(|&b| b != 0).collect();
    c.push(0);
    let show: unsafe extern "system" fn(usize, f32, *const u8) = core::mem::transmute(base + POST_HELP);
    show(feed, SHOW_SECONDS, c.as_ptr());
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_per_load() {
        let mut n = Notice::default();
        // Loading, then in the world but without control (a cutscene), then playing.
        assert!(!n.due(false, false, 0));
        assert!(!n.due(true, false, 10_000));
        assert!(!n.due(true, true, 11_000));
        assert!(!n.due(true, true, 13_900));
        assert!(n.due(true, true, 14_000));
        // The game refused it: asked again a little later, not every frame.
        assert!(!n.due(true, true, 14_016));
        assert!(n.due(true, true, 14_500));
        n.done();
        // Shown: not again, also not after a pause menu.
        assert!(!n.due(true, true, 20_000));
        assert!(!n.due(true, false, 21_000));
        assert!(!n.due(true, true, 22_000));
        assert!(!n.due(true, true, 60_000));
        // Another load: once more.
        assert!(!n.due(false, false, 70_000));
        assert!(!n.due(true, true, 80_000));
        assert!(n.due(true, true, 83_000));
    }

    #[test]
    fn a_menu_restarts_the_wait() {
        let mut n = Notice::default();
        assert!(!n.due(true, true, 0));
        assert!(!n.due(true, false, 2_000));
        assert!(!n.due(true, true, 3_500));
        assert!(n.due(true, true, 6_500));
    }

    #[test]
    fn the_text_names_the_key() {
        assert_eq!(text("LAlt"), "Trigger pressure: tap ALT, then move the mouse up or down to set it.");
        assert!(text("Mouse4").contains("tap MOUSE4,"));
    }
}
