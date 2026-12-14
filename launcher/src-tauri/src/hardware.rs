use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub gpu: Option<String>,
    pub vendor_id: Option<u32>,
    pub device_id: Option<u32>,
    vram_bytes: Option<usize>,
    logical_cores: usize,
    os: String,
}

#[cfg(windows)]
pub fn detect() -> Hardware {
    use windows::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::{
            Graphics::Dxgi::{
                CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory1, IDXGIFactory6,
            },
            System::SystemInformation::OSVERSIONINFOW,
        },
        core::Interface,
    };

    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // DXGI fills the adapter descriptor and ntdll fills the sized version structure.
    let adapter = unsafe {
        CreateDXGIFactory1::<IDXGIFactory1>()
            .ok()
            .and_then(|factory| {
                let preferred = factory.cast::<IDXGIFactory6>().ok();
                (0..)
                    .map_while(|index| {
                        preferred
                            .as_ref()
                            .map_or_else(
                                || factory.EnumAdapters1(index),
                                |factory| {
                                    factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                                        index,
                                        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                                    )
                                },
                            )
                            .ok()
                    })
                    .filter_map(|adapter| adapter.GetDesc1().ok())
                    .find(|desc| desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0
                        && (desc.DedicatedVideoMemory > 0 || matches!(desc.VendorId, 0x10de | 0x1002 | 0x8086)))
            })
    };
    let os = if unsafe { RtlGetVersion(&mut version) }.is_ok() {
        let name = if version.dwBuildNumber >= 22000 {
            "Windows 11"
        } else {
            "Windows"
        };
        format!(
            "{name} · {}.{}.{}",
            version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
        )
    } else {
        "Windows".into()
    };
    Hardware {
        gpu: adapter.as_ref().map(|desc| {
            String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_owned()
        }),
        vendor_id: adapter.as_ref().map(|desc| desc.VendorId),
        device_id: adapter.as_ref().map(|desc| desc.DeviceId),
        vram_bytes: adapter.map(|desc| desc.DedicatedVideoMemory),
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os,
    }
}

#[cfg(not(windows))]
pub fn detect() -> Hardware {
    Hardware {
        gpu: None,
        vendor_id: None,
        device_id: None,
        vram_bytes: None,
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os: std::env::consts::OS.to_owned(),
    }
}

/// NVIDIA Blackwell (GeForce RTX 50 series / RTX PRO Blackwell, PCI device IDs
/// from 0x2B00) supports DLSS Multi Frame Generation natively via Streamline
/// and does not need the legacy RTX 20/30/40 MFG-Unlocker DLL.
pub fn adapter_has_native_dlss_mfg(
    vendor_id: Option<u32>,
    device_id: Option<u32>,
    gpu: Option<&str>,
) -> bool {
    let is_nvidia = match vendor_id {
        Some(0x10de) => true,
        Some(0x1002 | 0x8086) => false,
        _ => gpu.is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.contains("nvidia")
                || lower.contains("geforce")
                || lower.contains("rtx")
                || lower.contains("gtx")
        }),
    };
    if !is_nvidia {
        return false;
    }
    if let Some(id) = device_id
        && id > 0
    {
        return id >= 0x2b00;
    }
    gpu.is_some_and(name_has_native_dlss_mfg)
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn contains_word(haystack: &[u8], needle: &[u8]) -> bool {
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        let before_ok = i == 0 || !is_word_byte(haystack[i - 1]);
        let after_ok = i + needle.len() == haystack.len() || !is_word_byte(haystack[i + needle.len()]);
        if before_ok && after_ok && &haystack[i..i + needle.len()] == needle {
            return true;
        }
        i += 1;
    }
    false
}

fn name_has_native_dlss_mfg(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if contains_word(bytes, b"blackwell") {
        return true;
    }
    let mut i = 0;
    while i + 3 <= bytes.len() {
        let before_ok = i == 0 || !is_word_byte(bytes[i - 1]);
        if before_ok && &bytes[i..i + 3] == b"rtx" {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j + 4 <= bytes.len()
                && bytes[j] == b'5'
                && bytes[j + 1] == b'0'
                && matches!(bytes[j + 2], b'5'..=b'9')
                && bytes[j + 3].is_ascii_digit()
                && (j + 4 == bytes.len() || !is_word_byte(bytes[j + 4]))
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

impl Hardware {
    pub fn has_native_dlss_mfg(&self) -> bool {
        adapter_has_native_dlss_mfg(self.vendor_id, self.device_id, self.gpu.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rtx50_and_blackwell_without_matching_older_or_non_nvidia_gpus() {
        assert!(adapter_has_native_dlss_mfg(
            Some(0x10de),
            Some(0x2b00),
            Some("NVIDIA GeForce RTX 5050")
        ));
        assert!(adapter_has_native_dlss_mfg(
            Some(0x10de),
            Some(0x2c05),
            Some("NVIDIA GeForce RTX 5070 Ti")
        ));
        assert!(adapter_has_native_dlss_mfg(
            Some(0x10de),
            Some(0x2b85),
            Some("NVIDIA GeForce RTX 5090")
        ));
        assert!(adapter_has_native_dlss_mfg(
            Some(0x10de),
            Some(0),
            Some("NVIDIA GeForce RTX 5060 Ti")
        ));
        assert!(adapter_has_native_dlss_mfg(
            Some(0x10de),
            None,
            Some("NVIDIA GeForce RTX 5070 Ti")
        ));
        assert!(adapter_has_native_dlss_mfg(
            Some(0x10de),
            None,
            Some("NVIDIA RTX PRO 6000 Blackwell")
        ));
        assert!(!adapter_has_native_dlss_mfg(
            Some(0x10de),
            Some(0x2aff),
            Some("NVIDIA GeForce RTX 4090")
        ));
        assert!(!adapter_has_native_dlss_mfg(
            Some(0x10de),
            Some(0x2684),
            Some("NVIDIA GeForce RTX 4090")
        ));
        assert!(!adapter_has_native_dlss_mfg(
            Some(0x10de),
            None,
            Some("NVIDIA RTX 5000 Ada Generation")
        ));
        assert!(!adapter_has_native_dlss_mfg(
            Some(0x10de),
            None,
            Some("NVIDIA Quadro RTX 5000")
        ));
        assert!(!adapter_has_native_dlss_mfg(
            Some(0x10de),
            None,
            Some("NVIDIA_Blackwell")
        ));
        assert!(!adapter_has_native_dlss_mfg(
            Some(0x1002),
            Some(0x744c),
            Some("AMD Radeon RX 7900 XTX")
        ));
        assert!(!adapter_has_native_dlss_mfg(
            Some(0x8086),
            Some(0x56a0),
            Some("Intel Arc A770")
        ));
        assert!(!adapter_has_native_dlss_mfg(None, None, None));
    }
}
