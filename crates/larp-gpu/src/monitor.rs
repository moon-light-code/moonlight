//! The screen the game goes to: `LARP_MONITOR` holds a Windows display name
//! (`\\.\DISPLAY3`). Unset, or naming a screen that is not there, the window
//! stays where Windows and the title put it.

use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SetWindowPos,
};
use windows::core::BOOL;

/// The display name asked for, if one is.
pub(crate) fn chosen() -> Option<&'static str> {
    static CHOSEN: OnceLock<Option<String>> = OnceLock::new();
    CHOSEN
        .get_or_init(|| {
            std::env::var("LARP_MONITOR")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        })
        .as_deref()
}

/// Whether `device`, a NUL-ended UTF-16 display name, is `name`.
pub(crate) fn named(device: &[u16], name: &str) -> bool {
    let end = device.iter().position(|&c| c == 0).unwrap_or(device.len());
    String::from_utf16_lossy(&device[..end]).eq_ignore_ascii_case(name)
}

/// Where a window of `size` goes on a screen covering `screen`, as
/// `(x, y, width, height)`: centred, and no larger than the screen, so that
/// no other screen holds more of it.
fn placed((width, height): (i32, i32), screen: RECT) -> (i32, i32, i32, i32) {
    let (sw, sh) = (screen.right - screen.left, screen.bottom - screen.top);
    let (w, h) = (width.clamp(1, sw.max(1)), height.clamp(1, sh.max(1)));
    (screen.left + (sw - w) / 2, screen.top + (sh - h) / 2, w, h)
}

/// The screen named `name`, in the calling thread's DPI units.
fn screen(name: &str) -> Option<RECT> {
    struct Wanted<'a> {
        name: &'a str,
        found: Option<RECT>,
    }
    unsafe extern "system" fn visit(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        state: LPARAM,
    ) -> BOOL {
        // SAFETY: the address of the `Wanted` below, alive for the enumeration.
        let wanted = unsafe { &mut *(state.0 as *mut Wanted<'_>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the size says it is the extended form, which starts with the plain one.
        let asked = unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) };
        if asked.as_bool() && named(&info.szDevice, wanted.name) {
            wanted.found = Some(info.monitorInfo.rcMonitor);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut wanted = Wanted { name, found: None };
    // SAFETY: `visit` only uses the state for as long as this call runs. A
    // stopped enumeration answers false, which is not a failure here.
    let _ =
        unsafe { EnumDisplayMonitors(None, None, Some(visit), LPARAM((&raw mut wanted) as isize)) };
    wanted.found
}

/// Moves `hwnd` to the screen asked for. On the window's thread, with that
/// thread per-monitor DPI aware.
pub(crate) fn move_to_chosen(hwnd: HWND) {
    let Some(name) = chosen() else { return };
    let Some(screen) = screen(name) else {
        tracing::warn!(
            name,
            "window: LARP_MONITOR names no screen that is there; left where it is"
        );
        return;
    };
    let mut now = RECT::default();
    // SAFETY: our caller's window, on its own thread.
    let moved = unsafe {
        GetWindowRect(hwnd, &mut now).and_then(|()| {
            let (x, y, w, h) = placed((now.right - now.left, now.bottom - now.top), screen);
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
        })
    };
    match moved {
        Ok(()) => tracing::info!(name, "window: moved to the screen asked for"),
        Err(e) => tracing::warn!(name, error = %e, "window: not moved to the screen asked for"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, width: i32, height: i32) -> RECT {
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn a_window_larger_than_the_screen_covers_just_that_screen() {
        assert_eq!(
            placed((3856, 2199), rect(3840, 12, 1920, 1080)),
            (3840, 12, 1920, 1080)
        );
    }

    #[test]
    fn a_smaller_window_is_centred_on_the_screen() {
        assert_eq!(
            placed((1280, 720), rect(-1920, 0, 1920, 1080)),
            (-1600, 180, 1280, 720)
        );
    }

    #[test]
    fn display_names_match_up_to_the_nul_in_any_case() {
        let device: Vec<u16> = r"\\.\DISPLAY3"
            .encode_utf16()
            .chain([0, 0, u16::from(b'x')])
            .collect();
        assert!(named(&device, r"\\.\display3"));
        assert!(!named(&device, r"\\.\DISPLAY30"));
        assert!(!named(&device, r"\\.\DISPLAY"));
    }
}
