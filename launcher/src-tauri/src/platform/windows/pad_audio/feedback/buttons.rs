//! Foreground-only shortcut input. Open a separate read-only HID handle.
//! Never forward raw reports, device identifiers, sticks or unrelated buttons.
use super::{Control, PadFile, game_running, wired_edge};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::time::{Duration, Instant};
use windows::core::GUID;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Button {
    Ready,
    Cross,
    Square,
    Triangle,
    Circle,
    Left,
    Right,
    Up,
    Down,
}

#[derive(Default)]
struct Edges {
    released: bool,
}

impl Edges {
    fn read(&mut self, report: &[u8]) -> Option<Button> {
        if report.len() < 64 || report[0] != 1 {
            self.released = false;
            return None;
        }
        // DualSense USB report 1, same face-button byte as gameinput::playstation.
        // Require one neutral sample first and between presses, including when
        // a user holds Cross through the transition from Start to confirmation.
        let value = report[8];
        let armed = self.released;
        self.released = value == 0x08;
        if !armed {
            return None;
        }
        match value {
            0x28 => Some(Button::Cross),
            0x48 => Some(Button::Circle),
            0x18 => Some(Button::Square),
            0x88 => Some(Button::Triangle),
            6 => Some(Button::Left),
            2 => Some(Button::Right),
            0 => Some(Button::Up),
            4 => Some(Button::Down),
            _ => None,
        }
    }
}

impl Control {
    fn start_watch(&self, watch: u32, session: u32) -> Result<GUID> {
        let mut gate = self.gate.lock().unwrap();
        ensure!(!gate.closing && gate.session == session, "usb");
        let id = gate.owner.ok_or_else(|| anyhow::anyhow!("usb"))?;
        gate.watch = Some(watch);
        Ok(id)
    }

    fn stop_watch(&self, watch: u32) {
        let mut gate = self.gate.lock().unwrap();
        if gate.watch == Some(watch) {
            gate.watch = None;
        }
    }

    fn watching(&self, watch: u32) -> bool {
        let gate = self.gate.lock().unwrap();
        // The foreground panel renews the lease every five seconds. Bound
        // the reader lifetime even if the WebView is reloaded mid-command.
        !gate.closing
            && gate.watch == Some(watch)
            && gate
                .scan
                .is_some_and(|scan| scan.elapsed() < Duration::from_secs(12))
    }

    fn watch_buttons(
        &self,
        watch: u32,
        owner: GUID,
        mut emit: impl FnMut(Button) -> bool,
    ) -> Result<()> {
        if !self.watching(watch) {
            return Ok(());
        }
        let mut file = PadFile::open(owner, wired_edge(owner)?, false)?;
        let mut edges = Edges::default();
        let mut ready = false;
        let mut check = Instant::now();
        while self.watching(watch) {
            let now = Instant::now();
            if now >= check {
                ensure!(!game_running()?, "busy");
                check = now + Duration::from_secs(2);
            }
            let report = file.read()?;
            if !self.watching(watch) {
                break;
            }
            ensure!(report[0] == 1, "hid");
            let button = edges.read(&report);
            if !ready {
                if !emit(Button::Ready) {
                    break;
                }
                ready = true;
            }
            if let Some(button) = button
                && !emit(button)
            {
                break;
            }
        }
        Ok(())
    }
}

#[tauri::command]
pub(crate) async fn watch_pad_buttons(
    state: tauri::State<'_, crate::Launcher>,
    watch: u32,
    session: u32,
    events: tauri::ipc::Channel<Button>,
) -> crate::Reply<()> {
    let control = state.feedback.clone();
    if state.runner.busy() {
        return Err("busy".into());
    }
    let owner = crate::reply(control.start_watch(watch, session))?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = control.watch_buttons(watch, owner, |button| events.send(button).is_ok());
        control.stop_watch(watch);
        crate::reply(result)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) fn stop_pad_buttons(state: tauri::State<'_, crate::Launcher>, watch: u32) {
    state.feedback.stop_watch(watch);
}

#[cfg(test)]
mod tests {
    use super::super::{PadAudio, State};
    use super::*;
    use std::sync::Arc;

    #[test]
    fn held_or_ambiguous_presses_never_click_two_steps() {
        let mut edges = Edges::default();
        let mut read = |byte| {
            let mut report = [0; 64];
            report[0] = 1;
            report[8] = byte;
            edges.read(&report)
        };
        assert_eq!(read(0x28), None);
        for (byte, button) in [
            (0x28, Button::Cross),
            (0x48, Button::Circle),
            (0x18, Button::Square),
            (0x88, Button::Triangle),
            (2, Button::Right),
            (6, Button::Left),
            (0, Button::Up),
            (4, Button::Down),
        ] {
            assert_eq!(read(8), None);
            assert_eq!(read(byte), Some(button));
            for _ in 0..64 {
                assert_eq!(read(byte), None)
            }
        }
        for byte in [0x68, 0x20, 0x38, 1, 3, 5, 7] {
            assert_eq!(read(8), None);
            assert_eq!(read(byte), None);
            assert_eq!(read(0x28), None);
        }
        assert_eq!(edges.read(&[1; 12]), None);
        assert_eq!(edges.read(&[0x31; 78]), None);
    }

    #[test]
    fn input_stops_on_focus_loss_hot_swap_or_missing_heartbeat() {
        let c = Arc::new(Control::default());
        let mut pads = [(
            Some(GUID::from_u128(60)),
            PadAudio::new(false, State::Active),
        )];
        c.identify(&mut pads);
        let session = pads[0].1.session.unwrap();
        c.start_watch(1, session).unwrap();
        c.start_watch(2, session).unwrap();
        c.stop_watch(1);
        assert!(c.watching(2));
        c.stop(None);
        assert!(!c.watching(2));
        c.start_watch(3, session).unwrap();
        c.gate.lock().unwrap().scan = Some(Instant::now() - Duration::from_secs(13));
        assert!(!c.watching(3));
        c.identify(&mut []);
        assert!(c.start_watch(4, session).is_err());
    }

    #[test]
    #[ignore = "read one attached USB DualSense without sending output"]
    fn live_read_only() {
        let c = Arc::new(Control::default());
        let pads = super::super::super::inspect(&c).unwrap();
        let session = pads.iter().find_map(|p| p.session).unwrap();
        let owner = c.start_watch(6, session).unwrap();
        let mut ready = false;
        c.watch_buttons(6, owner, |button| {
            ready = button == Button::Ready;
            false
        })
        .unwrap();
        c.stop_watch(6);
        assert!(ready);
    }
}
