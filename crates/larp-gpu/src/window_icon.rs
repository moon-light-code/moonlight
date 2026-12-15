//! The game window's icon (title bar, taskbar button, Alt+Tab).
//!
//! The program ships without one. A player can name their own `.ico` file in
//! `LARP_WINDOW_ICON`; the launcher does that for a picture picked in its
//! settings. The icon is put on the window, never into the executable: the
//! pipeline warm manifest is keyed by the executable's bytes
//! (`pipeline::manifest`), so writing a resource into it would throw the
//! manifest away, and an update would replace the file anyway.

use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_LOADFROMFILE, LoadImageW, SM_CXICON,
    SM_CXSMICON, SYSTEM_METRICS_INDEX, WM_SETICON,
};
use windows::core::{HSTRING, PCWSTR};

const VARIABLE: &str = "LARP_WINDOW_ICON";

/// The icons of one file, large and small, as handles. Never freed: the
/// windows show them until the process ends.
type Icons = [isize; 2];

/// Gives `hwnd`, a top-level window the calling thread just created, the
/// player's icon. Without one, or if it cannot be read, the window keeps the
/// system's.
pub fn apply(hwnd: *mut c_void) {
    static ICONS: OnceLock<Option<Icons>> = OnceLock::new();
    let icons = ICONS.get_or_init(|| {
        let path = std::env::var_os(VARIABLE).filter(|path| !path.is_empty())?;
        let path = Path::new(&path);
        load(path)
            .inspect_err(|e| tracing::warn!(path = %path.display(), error = %e, "window icon: not used"))
            .ok()
    });
    if let Some(icons) = icons {
        set(hwnd, icons);
    }
}

fn load(path: &Path) -> windows::core::Result<Icons> {
    let name = HSTRING::from(path);
    let icon = |metric: SYSTEM_METRICS_INDEX| {
        // SAFETY: a terminated path; the call picks the file's nearest size.
        unsafe {
            let size = GetSystemMetrics(metric);
            LoadImageW(None, PCWSTR(name.as_ptr()), IMAGE_ICON, size, size, LR_LOADFROMFILE)
        }
        .map(|icon| icon.0 as isize)
    };
    Ok([icon(SM_CXICON)?, icon(SM_CXSMICON)?])
}

fn set(hwnd: *mut c_void, icons: &Icons) {
    for (kind, icon) in [ICON_BIG, ICON_SMALL].into_iter().zip(icons) {
        // Straight to the default handling, which keeps the icon: a title's
        // own procedure expects no such message on a console.
        // SAFETY: the calling thread's window and icons that are never freed.
        unsafe { DefWindowProcW(HWND(hwnd), WM_SETICON, WPARAM(kind as usize), LPARAM(*icon)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WM_GETICON, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    /// A 16x16 icon file of one opaque 32-bit picture.
    fn fixture() -> Vec<u8> {
        const PICTURE: u32 = 40 + 16 * 16 * 4 + 16 * 4;
        let mut file = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0];
        for field in [PICTURE, 22, 40, 16, 32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
            file.extend(field.to_le_bytes());
        }
        file.resize(22 + 40 + 16 * 16 * 4, 0xff);
        file.resize(22 + PICTURE as usize, 0);
        file
    }

    #[test]
    fn a_file_becomes_both_icons_of_a_window_and_a_bad_one_is_refused() {
        let path = std::env::temp_dir().join(format!("larp window icon é {}.ico", std::process::id()));
        std::fs::write(&path, fixture()).unwrap();
        let icons = load(&path);
        std::fs::write(&path, b"not an icon").unwrap();
        let bad = load(&path);
        std::fs::remove_file(&path).unwrap();
        assert!(bad.is_err());
        assert!(load(&path).is_err());

        // SAFETY: a hidden window of a system class, this thread's.
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WS_OVERLAPPEDWINDOW, 0, 0, 64, 64, None, None, None, None,
            )
            .unwrap();
            let shown = || {
                [ICON_BIG, ICON_SMALL].map(|kind| SendMessageW(hwnd, WM_GETICON, Some(WPARAM(kind as usize)), None).0)
            };
            assert_eq!(shown(), [0, 0]);
            let icons = icons.unwrap();
            set(hwnd.0, &icons);
            assert_eq!(shown(), icons);
            DestroyWindow(hwnd).unwrap();
        }
    }
}
