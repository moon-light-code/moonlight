//! Read-only fallback for native Linux. List every DRM card because its index
//! cannot tell us which one Wine selected, and choose the primary discrete
//! adapter for vendor/VRAM capability checks (matching DXGI high-performance
//! preference on hybrid desktop/laptop systems with an iGPU + dGPU). Kernel
//! versions are not Mesa versions.
use crate::hardware::Hardware;
use std::{fs, path::Path};

const NVIDIA_VENDOR_ID: u32 = 0x10de;
const AMD_VENDOR_ID: u32 = 0x1002;
const INTEL_VENDOR_ID: u32 = 0x8086;

struct Card {
    label: String,
    driver: String,
    vendor_id: Option<u32>,
    vram_bytes: Option<usize>,
    boot_vga: bool,
}

fn read_pci_vendor_device(device: &Path, info: &str) -> Option<(String, String)> {
    if let Some(pci) = info.lines().find_map(|line| line.strip_prefix("PCI_ID="))
        && let Some((vendor, id)) = pci.split_once(':')
        && [vendor, id]
            .iter()
            .all(|v| v.len() == 4 && v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Some((vendor.to_ascii_uppercase(), id.to_ascii_uppercase()));
    }
    let hex4 = |file: &str| {
        let raw = fs::read_to_string(device.join(file)).ok()?;
        let hex = raw.trim().strip_prefix("0x").or_else(|| raw.trim().strip_prefix("0X"))?;
        if hex.len() == 4 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            Some(hex.to_ascii_uppercase())
        } else {
            None
        }
    };
    Some((hex4("vendor")?, hex4("device")?))
}

fn pick_primary(cards: &[Card]) -> Option<&Card> {
    if cards.len() <= 1 {
        return cards.first();
    }
    // Prefer an NVIDIA adapter when present (NVIDIA DRM cards on hybrid
    // systems are discrete GPUs), then highest reported VRAM, then boot_vga,
    // then known GPU vendors.
    cards.iter().max_by_key(|card| {
        let nvidia = card.vendor_id == Some(NVIDIA_VENDOR_ID);
        let known_vendor = matches!(
            card.vendor_id,
            Some(NVIDIA_VENDOR_ID | AMD_VENDOR_ID | INTEL_VENDOR_ID)
        );
        (
            nvidia,
            card.vram_bytes.unwrap_or(0),
            card.boot_vga,
            known_vendor,
        )
    })
}

fn describe(hardware: &mut Hardware, root: &Path, nvidia: &str) -> (usize, bool) {
    if let Ok(os) = fs::read_to_string(root.join("etc/os-release"))
        && let Some(name) = os
            .lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
    {
        hardware.os = name.trim_matches('"').to_owned();
    }
    let Ok(entries) = fs::read_dir(root.join("sys/class/drm")) else {
        return (0, false);
    };
    let mut cards = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name
            .strip_prefix("card")
            .is_some_and(|s| s.parse::<u32>().is_ok())
        {
            continue;
        }
        let device = entry.path().join("device");
        let Ok(info) = fs::read_to_string(device.join("uevent")) else {
            continue;
        };
        let field = |key: &str| info.lines().find_map(|line| line.strip_prefix(key));
        let Some((vendor, id)) = read_pci_vendor_device(&device, &info) else {
            continue;
        };
        let vendor_id = u32::from_str_radix(&vendor, 16).ok();
        let driver = field("DRIVER=").unwrap_or("unknown");
        let version = fs::read_to_string(device.join("driver/module/version")).unwrap_or_default();
        let slot = field("PCI_SLOT_NAME=").unwrap_or_default();
        let gpu = nvidia.lines().find_map(|line| {
            let mut fields = line.split(',').map(str::trim);
            let address = fields.next()?;
            if vendor_id != Some(NVIDIA_VENDOR_ID)
                || slot.is_empty()
                || !address
                    .trim_start_matches('0')
                    .eq_ignore_ascii_case(slot.trim_start_matches('0'))
            {
                return None;
            }
            Some((
                fields.next()?,
                fields
                    .next()?
                    .parse::<usize>()
                    .ok()?
                    .checked_mul(1024 * 1024)?,
            ))
        });
        let vram = gpu
            .map(|(_, v)| v)
            .or_else(|| {
                fs::read_to_string(device.join("mem_info_vram_total"))
                    .ok()?
                    .trim()
                    .parse()
                    .ok()
            })
            .filter(|v| *v > 0);
        let label = gpu.map_or_else(
            || format!("{name} PCI {vendor}:{id}"),
            |(label, _)| format!("{name} {label}"),
        );
        let boot_vga = fs::read_to_string(device.join("boot_vga"))
            .ok()
            .is_some_and(|v| v.trim() == "1");
        cards.push(Card {
            label,
            driver: format!("{name} kernel {driver} {}", version.trim())
                .trim_end()
                .to_owned(),
            vendor_id,
            vram_bytes: vram,
            boot_vga,
        });
    }
    let count = cards.len();
    let has_nvidia = cards.iter().any(|c| c.vendor_id == Some(NVIDIA_VENDOR_ID));
    cards.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.driver.cmp(&b.driver)));
    if let Some(primary) = pick_primary(&cards) {
        hardware.vendor_id = primary.vendor_id;
        hardware.vram_bytes = primary.vram_bytes;
    }
    if !cards.is_empty() {
        let (gpus, drivers): (Vec<_>, Vec<_>) =
            cards.into_iter().map(|c| (c.label, c.driver)).unzip();
        hardware.gpu = Some(gpus.join(", "));
        hardware.driver = Some(drivers.join(", "));
    }
    (count, has_nvidia)
}

#[test]
fn linux_facts_skip_connectors_and_exclude_unrelated_device_fields() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut hw = Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: 4,
        os: "linux".into(),
        driver: None,
    };
    describe(&mut hw, root, "");
    assert!(hw.gpu.is_none());
    fs::create_dir(root.join("etc")).unwrap();
    fs::write(root.join("etc/os-release"), "PRETTY_NAME=\"Test Linux\"\n").unwrap();
    for name in ["card0", "card1", "card0-HDMI-A-1"] {
        let device = root.join("sys/class/drm").join(name).join("device");
        fs::create_dir_all(device.join("driver/module")).unwrap();
        fs::write(
            device.join("uevent"),
            "DRIVER=test\nPCI_ID=1002:1234\nSERIAL=private\n",
        )
        .unwrap();
        fs::write(device.join("driver/module/version"), "1.2.3\n").unwrap();
    }
    describe(&mut hw, root, "");
    assert_eq!(hw.os, "Test Linux");
    assert_eq!(hw.gpu.unwrap(), "card0 PCI 1002:1234, card1 PCI 1002:1234");
    assert_eq!(
        hw.driver.unwrap(),
        "card0 kernel test 1.2.3, card1 kernel test 1.2.3"
    );
}

#[cfg(target_os = "linux")]
fn query_nvidia_smi() -> Option<String> {
    let args = [
        "--query-gpu=pci.bus_id,name,memory.total",
        "--format=csv,noheader,nounits",
    ];
    let mut child = std::process::Command::new("/usr/bin/nvidia-smi")
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .or_else(|_| {
            std::process::Command::new("nvidia-smi")
                .args(args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
        })
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(750);
    while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
    }
    let out = child.wait_with_output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "linux")]
fn probe() -> (Hardware, usize) {
    let mut hardware = Hardware {
        driver: None,
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os: std::env::consts::OS.to_owned(),
    };
    let root = Path::new("/");
    let (mut count, has_nvidia) = describe(&mut hardware, root, "");
    if has_nvidia && let Some(nvidia) = query_nvidia_smi() {
        (count, _) = describe(&mut hardware, root, &nvidia);
    }
    if let Ok(kernel) = fs::read_to_string("/proc/sys/kernel/osrelease") {
        hardware
            .os
            .push_str(&format!(" (kernel {})", kernel.trim()));
    }
    (hardware, count)
}

#[cfg(target_os = "linux")]
pub(super) fn cached() -> &'static (Hardware, usize) {
    static CACHE: std::sync::OnceLock<(Hardware, usize)> = std::sync::OnceLock::new();
    CACHE.get_or_init(probe)
}
#[cfg(target_os = "linux")]
pub fn detect() -> Hardware {
    cached().0.clone()
}

#[test]
fn vram_is_correlated_by_pci_address() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("sys/class/drm/card1/device");
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("uevent"),
        "PCI_ID=10DE:1234\nPCI_SLOT_NAME=0000:04:00.0\n",
    )
    .unwrap();
    let mut h = Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: 1,
        os: String::new(),
        driver: None,
    };
    assert_eq!(
        describe(
            &mut h,
            t.path(),
            "00000000:01:00.0, Other, 1024\n00000000:04:00.0, Card, 4096"
        ),
        (1, true)
    );
    assert_eq!(h.vendor_id, Some(0x10de));
    assert_eq!(h.vram_bytes, Some(4096 * 1024 * 1024));
    assert!(h.gpu.unwrap().contains("Card"));
}

#[test]
fn hybrid_nvidia_and_igpu_selects_nvidia_vendor_and_vram() {
    let t = tempfile::tempdir().unwrap();
    let nv = t.path().join("sys/class/drm/card1/device");
    let igpu = t.path().join("sys/class/drm/card2/device");
    fs::create_dir_all(&nv).unwrap();
    fs::create_dir_all(&igpu).unwrap();
    fs::write(
        nv.join("uevent"),
        "DRIVER=nvidia\nPCI_ID=10de:2c02\nPCI_SLOT_NAME=0000:01:00.0\n",
    )
    .unwrap();
    fs::write(nv.join("boot_vga"), "1\n").unwrap();
    fs::write(
        igpu.join("uevent"),
        "DRIVER=amdgpu\nPCI_ID=1002:13C0\nPCI_SLOT_NAME=0000:0d:00.0\n",
    )
    .unwrap();
    fs::write(igpu.join("boot_vga"), "0\n").unwrap();
    fs::write(igpu.join("mem_info_vram_total"), "536870912\n").unwrap();

    let mut h = Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: 1,
        os: String::new(),
        driver: None,
    };
    // Initial pass without nvidia-smi still detects NVIDIA and flags has_nvidia.
    assert_eq!(describe(&mut h, t.path(), ""), (2, true));
    assert_eq!(h.vendor_id, Some(0x10de));
    assert_eq!(h.vram_bytes, None);

    // Second pass with nvidia-smi fills in RTX name and VRAM while listing both adapters.
    assert_eq!(
        describe(
            &mut h,
            t.path(),
            "00000000:01:00.0, NVIDIA GeForce RTX 5080, 16303\n"
        ),
        (2, true)
    );
    assert_eq!(h.vendor_id, Some(0x10de));
    assert_eq!(h.vram_bytes, Some(16303 * 1024 * 1024));
    assert_eq!(
        h.gpu.as_deref(),
        Some("card1 NVIDIA GeForce RTX 5080, card2 PCI 1002:13C0")
    );
}

#[test]
fn hybrid_amd_dgpu_and_igpu_prefers_higher_vram_adapter() {
    let t = tempfile::tempdir().unwrap();
    let igpu = t.path().join("sys/class/drm/card0/device");
    let dgpu = t.path().join("sys/class/drm/card1/device");
    fs::create_dir_all(&igpu).unwrap();
    fs::create_dir_all(&dgpu).unwrap();
    fs::write(igpu.join("uevent"), "DRIVER=i915\nPCI_ID=8086:4680\n").unwrap();
    fs::write(dgpu.join("uevent"), "DRIVER=amdgpu\nPCI_ID=1002:744C\n").unwrap();
    fs::write(dgpu.join("mem_info_vram_total"), "25753026560\n").unwrap();

    let mut h = Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: 1,
        os: String::new(),
        driver: None,
    };
    assert_eq!(describe(&mut h, t.path(), ""), (2, false));
    assert_eq!(h.vendor_id, Some(0x1002));
    assert_eq!(h.vram_bytes, Some(25_753_026_560));
}

#[test]
fn vendor_and_device_sysfs_fallback_works_when_pci_id_missing() {
    let t = tempfile::tempdir().unwrap();
    let nv = t.path().join("sys/class/drm/card0/device");
    fs::create_dir_all(&nv).unwrap();
    fs::write(nv.join("uevent"), "DRIVER=nvidia\nPCI_SLOT_NAME=0000:01:00.0\n").unwrap();
    fs::write(nv.join("vendor"), "0x10de\n").unwrap();
    fs::write(nv.join("device"), "0x2c02\n").unwrap();

    let mut h = Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: 1,
        os: String::new(),
        driver: None,
    };
    assert_eq!(
        describe(
            &mut h,
            t.path(),
            "00000000:01:00.0, NVIDIA GeForce RTX 5080, 16303\n"
        ),
        (1, true)
    );
    assert_eq!(h.vendor_id, Some(0x10de));
    assert_eq!(h.vram_bytes, Some(16303 * 1024 * 1024));
    assert_eq!(h.gpu.as_deref(), Some("card0 NVIDIA GeForce RTX 5080"));
}
