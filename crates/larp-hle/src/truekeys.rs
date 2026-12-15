//! TrueKeys built into VODKA's runtime (third-party/truekeys, GPL-3.0).
//!
//! TrueKeys brings its own keyboard & mouse controls, keycap prompts and
//! bindings. VODKA starts it on the mapped title image before the title runs
//! and tells it which device is in use, so the pad keeps its own controls and
//! prompts while the keyboard is TrueKeys'.

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use larp_game::truekeys::Offsets;

/// TrueKeys' default bindings, as it ships them.
const DEFAULT_INI: &str = include_str!("../../../third-party/truekeys/config/truekeys.ini");
/// TrueKeys' keycap icon library, built from its assets
/// (`third-party/truekeys/tools/build_icon_library.py`).
const ICON_LIBRARY: &[u8] =
    include_bytes!("../../../third-party/truekeys/assets/built/input_icons_truekeys.gfx");

/// Writes the files TrueKeys needs when they are missing, keeping the user's.
fn provision(dir: &Path) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let ini = dir.join("truekeys.ini");
    if !ini.is_file() {
        let _ = std::fs::write(ini, DEFAULT_INI);
    }
    let icons = dir.join("input_icons_truekeys.gfx");
    if !icons.is_file() {
        let _ = std::fs::write(icons, ICON_LIBRARY);
    }
}

static OFFSETS: OnceLock<Option<Offsets>> = OnceLock::new();

/// Sets this build's TrueKeys addresses, before the title starts.
pub fn configure(offsets: Option<Offsets>) {
    let _ = OFFSETS.set(offsets);
}

/// The launcher asked for TrueKeys and this build and folder can run it.
/// Without its offsets (another build) or with an external TrueKeys installed,
/// VODKA's own keyboard & mouse must stay on.
pub fn active() -> bool {
    static REQUESTED: OnceLock<bool> = OnceLock::new();
    let requested = *REQUESTED.get_or_init(|| {
        std::env::var("LARP_TRUEKEYS").is_ok_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "on" | "true" | "yes"
            )
        })
    });
    requested && AVAILABLE.load(Ordering::Relaxed) && OFFSETS.get().is_some_and(|offsets| offsets.is_some())
}

/// Cleared when TrueKeys cannot run here (an external copy is installed).
static AVAILABLE: AtomicBool = AtomicBool::new(true);

/// TrueKeys installed beside the game exe by its own installer: its runtime
/// shadows the FidelityFX loader and would hook the same code a second time.
fn external_install(game_dir: &Path) -> bool {
    game_dir.join("truekeys.ini").is_file()
        && game_dir
            .join("amd_fidelityfx_loader_xbox_original.dll")
            .is_file()
}

/// Starts TrueKeys on the mapped title image, before the title runs.
pub fn start(image_base: usize) {
    if !active() {
        return;
    }
    if let Some(game_dir) = crate::runtime::image_path(image_base).and_then(|exe| exe.parent().map(Path::to_owned))
        && external_install(&game_dir)
    {
        tracing::warn!(
            folder = %game_dir.display(),
            "TrueKeys is installed in the game folder: remove it (its installer's Uninstall) to use the built-in one"
        );
        AVAILABLE.store(false, Ordering::Relaxed);
        return;
    }
    let Some(offsets) = OFFSETS.get().and_then(|offsets| *offsets) else {
        return;
    };
    // TrueKeys keeps its ini, icon library and logs in `truekeys\` beside
    // vodka.exe; it finds that folder through this variable. The files are
    // written from this build when missing, so no installer is needed.
    let configured = std::env::var_os("LARP_TRUEKEYS_DIR").map(std::path::PathBuf::from);
    let dir = configured.or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("truekeys")))
    });
    if let Some(dir) = dir {
        provision(&dir);
        if std::env::var_os("LARP_TRUEKEYS_DIR").is_none() {
            // SAFETY: called on the title's main thread before the title starts.
            unsafe { std::env::set_var("LARP_TRUEKEYS_DIR", dir) };
        }
    }
    truekeys_runtime::set_import_dir(offsets.import_dir);
    truekeys_runtime::truekeys_start(image_base);
}

/// How long the pad keeps the prompts after its last input. TrueKeys' own
/// keyboard device reports keys while it runs, so a single key event must not
/// take the prompts back the instant the pad is pressed.
const PAD_HOLD_MS: u64 = 5_000;

/// When the pad last sent input, as [`now_ms`] + 1 (0: never).
static PAD_SEEN_MS: AtomicU64 = AtomicU64::new(0);
static PAD_PROMPTS: AtomicBool = AtomicBool::new(false);

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Follows the device used last: a pad keeps the game's own controls and
/// prompts for a moment, the keyboard goes to TrueKeys.
pub fn note_device(pad: bool) {
    let now = now_ms();
    if pad {
        PAD_SEEN_MS.store(now + 1, Ordering::Relaxed);
    }
    let seen = PAD_SEEN_MS.load(Ordering::Relaxed);
    let in_use = pad || (seen != 0 && now < seen.saturating_add(PAD_HOLD_MS));
    if PAD_PROMPTS.swap(in_use, Ordering::Relaxed) != in_use {
        tracing::info!(
            pad = in_use,
            "truekeys: {}",
            if in_use { "pad prompts" } else { "keyboard prompts" }
        );
    }
    truekeys_runtime::set_pad_in_use(in_use);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provisions_missing_files_and_keeps_the_users() {
        let dir = std::env::temp_dir().join(format!("vodka-truekeys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        provision(&dir);
        let ini = std::fs::read_to_string(dir.join("truekeys.ini")).unwrap();
        assert!(ini.contains("[options]"));
        assert!(dir.join("input_icons_truekeys.gfx").is_file());

        std::fs::write(dir.join("truekeys.ini"), "mine").unwrap();
        std::fs::write(dir.join("input_icons_truekeys.gfx"), b"mine").unwrap();
        provision(&dir);
        assert_eq!(std::fs::read_to_string(dir.join("truekeys.ini")).unwrap(), "mine");
        assert_eq!(std::fs::read(dir.join("input_icons_truekeys.gfx")).unwrap(), b"mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
