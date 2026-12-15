//! DLSS 5 (neural rendering) through a DLSS 5 Swapper install beside vodka.exe.
//!
//! The launcher ships none of it. DLSS 5 Swapper installs ReShade as `dxgi.dll`,
//! the RenoDX DLSS 5 add-on and `nvngx_dlssnr.dll` next to the executable that
//! renders, which for VODKA is vodka.exe (the title runs inside it). This only
//! reports that install and turns it on or off by renaming the add-on, so
//! ReShade and the swapper's own Restore keep working either way.
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

const ADDON: &str = "renodx-dlss5.addon64";
const ADDON_OFF: &str = "renodx-dlss5.addon64.off";
const RUNTIME: &str = "nvngx_dlssnr.dll";
const RESHADE: &str = "dxgi.dll";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    /// ReShade, the neural runtime and the add-on (on or off) are all there.
    pub installed: bool,
    /// The add-on is in place for ReShade to load.
    pub enabled: bool,
}

pub(crate) fn status(dir: &Path) -> Status {
    let on = dir.join(ADDON).is_file();
    let off = dir.join(ADDON_OFF).is_file();
    let installed = dir.join(RESHADE).is_file() && dir.join(RUNTIME).is_file() && (on || off);
    Status { installed, enabled: installed && on }
}

pub(crate) fn set(dir: &Path, enabled: bool) -> Result<Status> {
    let current = status(dir);
    ensure!(
        current.installed,
        "DLSS 5 is not installed beside vodka.exe. Install it with DLSS 5 Swapper first."
    );
    if current.enabled != enabled {
        let (from, to) = if enabled { (ADDON_OFF, ADDON) } else { (ADDON, ADDON_OFF) };
        ensure!(!dir.join(to).exists(), "Both {ADDON} and {ADDON_OFF} exist. Remove one of them.");
        fs::rename(dir.join(from), dir.join(to)).with_context(|| format!("Renaming {from}"))?;
    }
    Ok(status(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_and_toggles_a_swapper_install() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert_eq!(status(dir), Status::default());
        assert!(set(dir, true).is_err(), "nothing to turn on");

        for name in [RESHADE, RUNTIME, ADDON] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        assert_eq!(status(dir), Status { installed: true, enabled: true });

        assert_eq!(set(dir, false).unwrap(), Status { installed: true, enabled: false });
        assert!(dir.join(ADDON_OFF).is_file() && !dir.join(ADDON).exists());
        assert_eq!(set(dir, false).unwrap(), Status { installed: true, enabled: false });

        assert_eq!(set(dir, true).unwrap(), Status { installed: true, enabled: true });
        assert!(dir.join(ADDON).is_file() && !dir.join(ADDON_OFF).exists());

        fs::remove_file(dir.join(RUNTIME)).unwrap();
        assert_eq!(status(dir), Status::default(), "no neural runtime, not installed");
    }
}
