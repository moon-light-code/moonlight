//! One opt-in diagnostic at a time. Input and output are scoped to a single
//! physical USB device, independently of the active game's input preferences.
use super::{
    PadAudio, State, container, controller, devices, output_container, read_output, with_com,
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*},
        Foundation::{CloseHandle, ERROR_IO_PENDING, HANDLE},
        Media::Audio::*,
        Storage::FileSystem::{FILE_FLAG_OVERLAPPED, ReadFile, WriteFile},
        System::{
            Com::*,
            Diagnostics::ToolHelp::*,
            IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
            Threading::{CreateEventW, ResetEvent},
        },
    },
    core::{GUID, HSTRING, w},
};

pub(crate) mod buttons;
mod signals;
use signals::{Drive, Trigger, illuminated, report, sample};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    L2,
    R2,
    Left,
    Right,
    Speaker,
}

use crate::config::PadLevel as Level;

#[derive(Clone, Copy, Debug, Serialize)]
pub(crate) struct Progress {
    phase: &'static str,
    travel: u8,
}

#[derive(Default)]
struct Gate {
    owner: Option<GUID>,
    session: u32,
    active: Option<u32>,
    stopped: Option<u32>,
    closing: bool,
    watch: Option<u32>,
    scan: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct Control {
    gate: Mutex<Gate>,
    done: Condvar,
}

struct Test {
    control: Arc<Control>,
    owner: GUID,
    request: u32,
}

impl Control {
    // A different controller (even the same model), loss of USB, or a
    // second wired pad invalidates all confirmations for the previous unit.
    pub(super) fn identify(&self, pads: &mut [(Option<GUID>, PadAudio)]) {
        let mut usb = pads.iter_mut().filter(|(_, p)| p.state != State::Bluetooth);
        let one = usb.next().filter(|_| usb.next().is_none());
        let owner = one.as_ref().and_then(|(id, _)| *id);
        let mut g = self.gate.lock().unwrap();
        g.scan = Some(Instant::now());
        if g.owner != owner {
            g.watch = None;
            g.owner = owner;
            g.session = g.session.wrapping_add(1).max(1);
            g.stopped = g.active;
        }
        if let Some((Some(_), pad)) = one {
            pad.session = Some(g.session);
        }
    }

    fn reserve(self: &Arc<Self>, request: u32, session: u32) -> Result<Test> {
        let mut g = self.gate.lock().unwrap();
        ensure!(g.active.is_none() && !g.closing, "busy");
        ensure!(g.stopped != Some(request), "stopped");
        ensure!(g.session == session, "usb");
        let owner = g.owner.ok_or_else(|| anyhow::anyhow!("usb"))?;
        g.active = Some(request);
        Ok(Test {
            control: self.clone(),
            owner,
            request,
        })
    }

    pub(crate) fn stop(&self, request: Option<u32>) {
        let mut g = self.gate.lock().unwrap();
        if request.is_none() {
            g.watch = None;
        }
        // Stop can arrive before the async worker reserves, or after the
        // next test has started. It may only cancel its own request.
        if request.is_none() || g.active.is_none() || g.active == request {
            g.stopped = request.or(g.active);
        }
    }

    pub(crate) fn shutdown(&self) {
        let mut g = self.gate.lock().unwrap();
        g.closing = true;
        let _wait = self
            .done
            .wait_timeout_while(g, Duration::from_secs(1), |g| g.active.is_some());
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.control.gate.lock().unwrap().active = None;
        self.control.done.notify_all();
    }
}

#[tauri::command]
pub(crate) async fn test_pad_feedback(
    state: tauri::State<'_, crate::Launcher>,
    request: u32,
    session: u32,
    kind: Kind,
    level: Level,
    progress: tauri::ipc::Channel<Progress>,
) -> crate::Reply<bool> {
    let state = state.inner().clone();
    let test = crate::reply(state.feedback.reserve(request, session))?;
    tauri::async_runtime::spawn_blocking(move || {
        let (_operation, settings) = crate::begin_operation(&state, "busy")?;
        drop(settings);
        if state.runner.busy() {
            return Err("busy".into());
        }
        crate::reply(test.run(kind, level, |reading| {
            if progress.send(reading).is_err() {
                state.feedback.stop(Some(request));
            }
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) fn stop_pad_feedback(state: tauri::State<'_, crate::Launcher>, request: u32) {
    state.feedback.stop(Some(request));
}

// The runner lock covers our own launches. Also avoid taking over feedback
// from a game started directly or by a different launcher.
fn game_running() -> Result<bool> {
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot owns one handle. No process is opened or modified.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut next = Process32FirstW(snapshot, &mut entry);
        let mut running = false;
        while next.is_ok() {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if ["vodka.exe", "larp.exe", "larp-znver5.exe", "larp-bench.exe"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n))
            {
                running = true;
                break;
            }
            next = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot)?;
        Ok(running)
    }
}

fn wired_edge(owner: GUID) -> Result<bool> {
    let usb = devices(w!("USB"))?;
    let mut pads = usb.iter().filter_map(|id| {
        let (edge, bt) = controller(id)?;
        (!bt).then_some((edge, id))
    });
    let Some((edge, id)) = pads.next() else {
        bail!("usb")
    };
    ensure!(pads.next().is_none() && container(id) == Some(owner), "usb");
    Ok(edge)
}

impl Test {
    fn cancelled(&self) -> bool {
        let g = self.control.gate.lock().unwrap();
        g.closing || g.stopped == Some(self.request)
    }

    fn run(&self, kind: Kind, level: Level, notify: impl Fn(Progress)) -> Result<bool> {
        if self.cancelled() {
            return Ok(false);
        }
        ensure!(!game_running()?, "busy");
        if matches!(kind, Kind::Left | Kind::Right) {
            // Give a mouse user time to get both hands onto the controller.
            // Do not open any device while the countdown is running.
            for phase in ["two", "one"] {
                notify(Progress { phase, travel: 0 });
                let until = Instant::now() + Duration::from_secs(1);
                while Instant::now() < until {
                    if self.cancelled() {
                        return Ok(false);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            ensure!(!game_running()?, "busy");
            notify(Progress {
                phase: "idle",
                travel: 0,
            });
        }
        // Re-enumerate here. Do not trust a cached UI result on hotplug.
        let edge = wired_edge(self.owner)?;
        let mut hid = Hid::open(self.owner, edge, kind)?;
        if self.cancelled() {
            return Ok(false);
        }
        if matches!(kind, Kind::L2 | Kind::R2) {
            self.trigger(&mut hid, notify)?;
        } else {
            with_com(|| self.play(&mut hid, level, notify))?;
        }
        hid.reset()?;
        Ok(!self.cancelled())
    }

    fn trigger(&self, hid: &mut Hid, notify: impl Fn(Progress)) -> Result<()> {
        let start = Instant::now();
        let mut driver = Trigger::default();
        let mut sent = None;
        let mut tick = start;
        while !self.cancelled() {
            let travel = hid.travel()?;
            let now = Instant::now();
            let action = driver.advance(now.duration_since(start), travel)?;
            if let Some(drive) = action.drive {
                hid.set(drive)?;
            }
            // Consume reports at device speed. Send only the selected trigger
            // to the UI, rate limited except on phase changes.
            let changed = sent.is_none_or(|(phase, _)| action.phase != phase);
            if changed || (tick <= now && sent != Some((action.phase, travel))) {
                notify(Progress {
                    phase: action.phase,
                    travel,
                });
                sent = Some((action.phase, travel));
                tick = now + Duration::from_millis(33);
            }
            if action.complete {
                return Ok(());
            }
        }
        Ok(())
    }

    fn play(&self, hid: &mut Hid, level: Level, notify: impl Fn(Progress)) -> Result<()> {
        let peaks = signals::Peaks::new(level);
        // SAFETY: COM initialized by with_com. All interfaces stay on this worker.
        unsafe {
            let audio: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let outputs = audio.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let mut target = None;
            for i in 0..outputs.GetCount()? {
                let dev = outputs.Item(i)?;
                if output_container(&dev) == Some(self.owner) {
                    ensure!(target.is_none(), "audio");
                    target = Some(dev);
                }
            }
            let dev = target.ok_or_else(|| anyhow::anyhow!("audio"))?;
            let mut status = PadAudio::new(false, State::Active);
            read_output(&dev, &mut status);
            ensure!(
                status.muted == Some(false) && status.volume.is_some_and(|v| v > 0),
                "audio"
            );
            if hid.kind == Kind::Speaker {
                // Do not route system or game audio through the pad's speaker.
                for role in [eConsole, eMultimedia] {
                    let main = audio.GetDefaultAudioEndpoint(eRender, role)?;
                    ensure!(output_container(&main) != Some(self.owner), "routing");
                }
            }
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            ensure!(!format.is_null(), "audio");
            let f = *format;
            let float = f.wFormatTag == 3
                || (f.wFormatTag == 0xfffe && f.cbSize >= 22 && {
                    let subtype = format
                        .cast::<WAVEFORMATEXTENSIBLE>()
                        .read_unaligned()
                        .SubFormat;
                    subtype == GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71)
                });
            let valid = float
                && f.wBitsPerSample == 32
                && f.nBlockAlign == 16
                && f.nChannels == 4
                && f.nSamplesPerSec == 48000;
            let init = valid.then(|| {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_NOPERSIST,
                    400_000,
                    0,
                    format,
                    None,
                )
            });
            CoTaskMemFree(Some(format.cast()));
            init.ok_or_else(|| anyhow::anyhow!("audio"))??;
            let frames = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            if self.cancelled() {
                return Ok(());
            }
            hid.set(Drive::Active)?;
            ensure!(frames > 0, "audio");
            client.Start()?;
            let start = Instant::now();
            let mut cursor = 0u32;
            let mut playing = false;
            // Include silence before and after the signal for device wake-up and drain.
            let total = 38_400u32;
            while !self.cancelled() {
                ensure!(start.elapsed() < Duration::from_secs(3), "audio");
                let used = client.GetCurrentPadding()?;
                // Subtract queued samples. UI updates follow playback, not the
                // button click, and only cross IPC when the active zone changes.
                let played = cursor.saturating_sub(used);
                let active = illuminated(hid.kind, played);
                if active != playing {
                    notify(Progress {
                        phase: if active { "signal" } else { "idle" },
                        travel: 0,
                    });
                    playing = active;
                }
                if cursor == total && used == 0 {
                    break;
                }
                let n = frames.saturating_sub(used).min(total - cursor);
                if n > 0 {
                    // The validated quad float format uses 16 bytes per frame. Do
                    // not keep references into WASAPI storage across ReleaseBuffer.
                    let out = render.GetBuffer(n)?.cast::<[f32; 4]>();
                    for i in 0..n {
                        out.add(i as usize)
                            .write_unaligned(sample(hid.kind, peaks, cursor + i));
                    }
                    render.ReleaseBuffer(n, 0)?;
                    cursor += n;
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            client.Stop()?;
        }
        Ok(())
    }
}

struct PadFile {
    file: File,
    len: usize,
    event: OwnedHandle,
    input_len: usize,
}

impl PadFile {
    fn open(owner: GUID, edge: bool, write: bool) -> Result<Self> {
        let prefix = if edge {
            r"HID\VID_054C&PID_0DF2&"
        } else {
            r"HID\VID_054C&PID_0CE6&"
        };
        for id in devices(w!("HID"))? {
            if !id.to_ascii_uppercase().starts_with(prefix) || container(&id) != Some(owner) {
                continue;
            }
            let instance = HSTRING::from(id);
            let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
            // SAFETY: use the interface list for this exact present PnP device only.
            let paths = unsafe {
                let guid = HidD_GetHidGuid();
                let mut size = 0;
                if CM_Get_Device_Interface_List_SizeW(&mut size, &guid, &instance, flags)
                    != CR_SUCCESS
                {
                    continue;
                }
                let mut paths = vec![0; size as usize];
                if CM_Get_Device_Interface_ListW(&guid, &instance, &mut paths, flags) != CR_SUCCESS
                {
                    continue;
                }
                paths
            };
            for raw in paths.split(|c| *c == 0).take_while(|s| !s.is_empty()) {
                let path = String::from_utf16_lossy(raw);
                let Ok(file) = OpenOptions::new()
                    .read(true)
                    .write(write)
                    .custom_flags(FILE_FLAG_OVERLAPPED.0)
                    .open(path)
                else {
                    continue;
                };
                let handle = HANDLE(file.as_raw_handle());
                let mut caps = HIDP_CAPS::default();
                // SAFETY: the file outlives the handle and the descriptor is freed once.
                unsafe {
                    let mut data = PHIDP_PREPARSED_DATA::default();
                    if !HidD_GetPreparsedData(handle, &mut data) {
                        continue;
                    }
                    let status = HidP_GetCaps(data, &mut caps);
                    HidD_FreePreparsedData(data);
                    if status != HIDP_STATUS_SUCCESS
                        || caps.UsagePage != 1
                        || caps.Usage != 5
                        || !(48..=78).contains(&caps.OutputReportByteLength)
                        || !(64..=78).contains(&caps.InputReportByteLength)
                    {
                        continue;
                    }
                }
                // SAFETY: one freshly allocated event owned by this handle.
                // A fresh file has its own input queue. Discard old samples.
                let event = unsafe {
                    let _ = HidD_FlushQueue(handle);
                    OwnedHandle::from_raw_handle(CreateEventW(None, true, false, None)?.0)
                };
                return Ok(Self {
                    event,
                    input_len: caps.InputReportByteLength.into(),
                    file,
                    len: caps.OutputReportByteLength.into(),
                });
            }
        }
        bail!("hid")
    }

    fn transfer(&mut self, bytes: &mut [u8], write: bool) -> Result<()> {
        let handle = HANDLE(self.file.as_raw_handle());
        let mut overlapped = OVERLAPPED {
            hEvent: HANDLE(self.event.as_raw_handle()),
            ..Default::default()
        };
        // SAFETY: the event, operation and buffer are private to this call.
        // Every pending operation is completed or cancelled and drained before
        // returning, including a controller being disconnected during a read.
        unsafe {
            ResetEvent(overlapped.hEvent)?;
            let op = if write {
                WriteFile(handle, Some(bytes), None, Some(&mut overlapped))
            } else {
                ReadFile(handle, Some(bytes), None, Some(&mut overlapped))
            };
            if let Err(e) = op
                && e.code() != ERROR_IO_PENDING.to_hresult()
            {
                bail!("hid");
            }
            let mut n = 0;
            if GetOverlappedResultEx(handle, &overlapped, &mut n, 180, false).is_err() {
                let _ = CancelIoEx(handle, Some(&overlapped));
                let _ = GetOverlappedResult(handle, &overlapped, &mut n, true);
                bail!("hid");
            }
            ensure!(n as usize == bytes.len(), "hid");
        }
        Ok(())
    }

    fn read(&mut self) -> Result<[u8; 78]> {
        let mut data = [0u8; 78];
        self.transfer(&mut data[..self.input_len], false)?;
        Ok(data)
    }
}

struct Hid {
    file: PadFile,
    kind: Kind,
    armed: bool,
}

impl Hid {
    fn open(owner: GUID, edge: bool, kind: Kind) -> Result<Self> {
        Ok(Self {
            file: PadFile::open(owner, edge, true)?,
            kind,
            armed: false,
        })
    }

    fn travel(&mut self) -> Result<u8> {
        signals::travel(self.kind, &self.file.read()?)
    }

    fn set(&mut self, drive: Drive) -> Result<()> {
        let mut buf = [0u8; 78];
        buf[..48].copy_from_slice(&report(self.kind, drive));
        self.armed = true;
        self.file.transfer(&mut buf[..self.file.len], true)?;
        self.armed = drive != Drive::Off;
        Ok(())
    }

    fn reset(&mut self) -> Result<()> {
        if self.armed {
            self.set(Drive::Off)?;
        }
        Ok(())
    }
}

impl Drop for Hid {
    fn drop(&mut self) {
        let _ = self.reset();
    }
}

#[cfg(test)]
mod tests;
