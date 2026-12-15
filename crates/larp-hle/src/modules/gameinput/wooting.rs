//! Automatic Wooting Analog SDK input when installed. Only the four HID movement usages
//! are sampled. SDK calls stay off the game and input polling threads.
use std::ffi::c_char;
use std::os::windows::ffi::OsStringExt;
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

const USAGES: [u16; 4] = [0x1a, 0x04, 0x16, 0x07]; // USB HID: W, A, S, D.
const KEYS: [u8; 4] = *b"WASD";
const DEAD: f32 = 0.05;
const FULL: f32 = 0.95;
const FRESH: Duration = Duration::from_millis(40);

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Travel(pub(super) [Option<f32>; 4]);

impl Travel {
    pub(super) fn key(self, vk: u8) -> Option<f32> {
        KEYS.iter().position(|&k| k == vk).and_then(|i| self.0[i])
    }

    pub(super) fn from_sdk(raw: [f32; 4]) -> Option<Self> {
        // The SDK reports missing devices and errors as negative numbers.
        if !raw.iter().all(|x| (0.0..=1.0).contains(x)) {
            return None;
        }
        // An idle analog key does not own the corresponding digital key.
        // Preserve positive travel inside the dead zone as an explicit zero:
        // a sensitive digital actuation must not turn a light press into 100%.
        Some(Self(raw.map(|v| {
            (v > 0.0).then(|| ((v - DEAD) / (FULL - DEAD)).clamp(0.0, 1.0))
        })))
    }
}

// Common prefix of WootingAnalog_DeviceInfo_FFI. The SDK owns these entries
// until the next enumeration. Copy the ID, never retain a pointer.
#[repr(C)]
struct DeviceInfo {
    vendor: u16,
    product: u16,
    manufacturer: *const c_char,
    name: *const c_char,
    id: u64,
    kind: i32,
}

fn supported(vendor: u16, product: u16, kind: i32) -> bool {
    kind == 1 && (vendor == 0x31e3 || (vendor == 0x03eb && matches!(product, 0xff01 | 0xff02)))
}

type Read = unsafe extern "C" fn(u16, u64) -> f32;
type Init = unsafe extern "C" fn() -> i32;
type Enumerate = unsafe extern "C" fn(*mut *const DeviceInfo, u32) -> i32;
struct Sdk {
    read: Read,
    enumerate: Enumerate,
    keyboard: Option<u64>,
}

impl Sdk {
    fn path() -> Option<Vec<u16>> {
        // Resolve the system installation, never search the game or working directory.
        // SAFETY: SHGetKnownFolderPath allocates a NUL-terminated wide string with
        // the COM allocator. Copy its contents before releasing it.
        let mut path = unsafe {
            let dir = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
            let copy = dir.as_wide().to_vec();
            CoTaskMemFree(Some(dir.0.cast()));
            copy
        };
        path.extend(
            r"\wooting-analog-sdk\wooting_analog_sdk.dll"
                .encode_utf16()
                .chain([0]),
        );
        let file = std::ffi::OsString::from_wide(&path[..path.len() - 1]);
        std::path::Path::new(&file).is_file().then_some(path)
    }

    fn open(path: &[u16]) -> Option<Self> {
        // SAFETY: load the installed SDK by absolute path, limiting dependency lookup.
        // Use the SDK's C ABI and retain the module for the lifetime of the polling thread.
        // https://github.com/WootingKb/wooting-analog-sdk/blob/develop/includes/wooting-analog-sdk.h
        unsafe {
            let module = LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if module.is_null() {
                return None;
            }
            // A new SDK defaults to HID codes.
            let init: Init = std::mem::transmute(GetProcAddress(
                module,
                c"wooting_analog_initialise".as_ptr().cast(),
            )?);
            let read: Read = std::mem::transmute(GetProcAddress(
                module,
                c"wooting_analog_read_analog_device".as_ptr().cast(),
            )?);
            let enumerate: Enumerate = std::mem::transmute(GetProcAddress(
                module,
                c"wooting_analog_get_connected_devices_info".as_ptr().cast(),
            )?);
            let count = init();
            tracing::info!(devices = count, "Wooting Analog SDK initialized");
            if count < 0 {
                return None;
            }
            Some(Self {
                read,
                enumerate,
                keyboard: None,
            })
        }
    }

    fn detect(&self) -> Option<u64> {
        let mut devices = [std::ptr::null(); 16];
        // SAFETY: storage for at most 16 pointers, read on the sole SDK worker.
        let n = unsafe { (self.enumerate)(devices.as_mut_ptr(), devices.len() as u32) };
        for &ptr in devices.get(..usize::try_from(n).ok()?)? {
            // SAFETY: the SDK keeps this array valid until the next call on this thread.
            if let Some(dev) = unsafe { ptr.as_ref() }
                && dev.id != 0
                && supported(dev.vendor, dev.product, dev.kind)
            {
                return Some(dev.id);
            }
        }
        None
    }

    fn sample(&mut self) -> Option<Travel> {
        let id = self.keyboard.or_else(|| self.detect())?;
        // SAFETY: the SDK accepts a copied device ID and returns an error on unplug.
        let sample = Travel::from_sdk(USAGES.map(|code| unsafe { (self.read)(code, id) }));
        self.keyboard = sample.map(|_| id);
        sample
    }
}

// One pending request at most. No background sampling while the game is
// unfocused, in a menu or outside the driving path. Stale data never latches.
static LAST: Mutex<Option<(Instant, Travel)>> = Mutex::new(None);

fn worker(path: Vec<u16>, requests: mpsc::Receiver<Instant>) {
    let Some(mut sdk) = Sdk::open(&path) else {
        tracing::warn!("Wooting SDK unavailable, using digital movement");
        return;
    };
    let mut connected = None;
    for requested in requests {
        if requested.elapsed() > FRESH || !super::host::focused() {
            continue;
        }
        let next = sdk.sample();
        if connected != Some(next.is_some()) {
            connected = Some(next.is_some());
            tracing::info!(available = next.is_some(), "Wooting analog driving");
        }
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = next.map(|v| (requested, v));
        if next.is_none() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn current(frame: Option<(Instant, Travel)>, now: Instant) -> Option<Travel> {
    frame
        .filter(|(stamp, _)| now.saturating_duration_since(*stamp) <= FRESH)
        .map(|(_, v)| v)
}

/// Only driving polls request samples. Without an installed SDK there is no worker.
pub(super) fn driving() -> Option<Travel> {
    static TX: OnceLock<Option<mpsc::SyncSender<Instant>>> = OnceLock::new();
    let tx = TX
        .get_or_init(|| {
            if std::env::var("VODKA_WOOTING_DRIVING").is_ok_and(|s| {
                matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "0" | "off" | "false" | "no"
                )
            }) {
                return None;
            }
            let path = Sdk::path()?;
            let (tx, rx) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("vodka-wooting".into())
                .spawn(move || worker(path, rx))
                .ok()?;
            Some(tx)
        })
        .as_ref()?;
    let now = Instant::now();
    if let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send(now) {
        return None;
    }
    current(*LAST.lock().unwrap_or_else(|e| e.into_inner()), now)
        .filter(|t| t.0.iter().any(Option::is_some))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_wooting_keyboards_are_selected() {
        assert!(supported(0x31e3, 0x1342, 1));
        assert!(supported(0x03eb, 0xff01, 1));
        assert!(!supported(0x31e3, 0x1342, 2));
        assert!(!supported(0x03eb, 0x0001, 1));
        assert!(!supported(0x1234, 0x1342, 1));
    }

    #[test]
    fn zero_midpoint_and_full_travel() {
        let travel = Travel::from_sdk([0.03, 0.5, 0.95, 1.0]).unwrap();
        assert_eq!(travel.key(b'W'), Some(0.0));
        assert!((travel.key(b'A').unwrap() - 0.5).abs() < 1e-5);
        assert_eq!(travel.key(b'S'), Some(1.0));
        assert_eq!(travel.key(b'D'), Some(1.0));
        assert_eq!(travel.key(b'Q'), None);
    }

    #[test]
    fn disconnect_bad_and_stale_samples_fall_back() {
        for err in [-1.0, 1.1, f32::NAN, f32::INFINITY] {
            assert!(Travel::from_sdk([0.0, err, 0.0, 0.0]).is_none());
        }
        let now = Instant::now();
        let data = Some((now, Travel([Some(1.0); 4])));
        assert!(current(data, now + FRESH).is_some());
        assert!(current(data, now + FRESH + Duration::from_micros(1)).is_none());
        assert!(current(None, now).is_none());
    }

    #[test]
    #[ignore = "Run alone with a Wooting keyboard connected"]
    fn installed_sdk_reports_four_valid_axes() {
        let mut sdk = Sdk::open(&Sdk::path().expect("installed SDK")).expect("Wooting SDK");
        let mut samples = 0;
        for _ in 0..40 {
            samples += usize::from(sdk.sample().is_some());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(samples > 0, "No valid analog samples");
        println!("{samples}/40 valid Wooting WASD snapshots");
    }
}
