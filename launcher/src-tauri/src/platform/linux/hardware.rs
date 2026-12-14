//! Read-only fallback for native Linux. List every DRM card because its index
//! cannot tell us which one Wine selected. Kernel versions are not Mesa versions.
use crate::hardware::Hardware;
use std::{fs, path::Path};

fn describe(hardware: &mut Hardware, root: &Path, nvidia: &str) -> usize {
    if let Ok(os) = fs::read_to_string(root.join("etc/os-release"))
        && let Some(name) = os
            .lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
    {
        hardware.os = name.trim_matches('"').to_owned();
    }
    let Ok(entries) = fs::read_dir(root.join("sys/class/drm")) else {
        return 0;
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
        let Some(pci) = field("PCI_ID=") else {
            continue;
        };
        let Some((vendor, id)) = pci.split_once(':') else {
            continue;
        };
        if ![vendor, id]
            .iter()
            .all(|v| v.len() == 4 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            continue;
        }
        let driver = field("DRIVER=").unwrap_or("unknown");
        let version = fs::read_to_string(device.join("driver/module/version")).unwrap_or_default();
        let slot = field("PCI_SLOT_NAME=").unwrap_or_default();
        let gpu = nvidia.lines().find_map(|line| {
            let mut fields = line.split(',').map(str::trim);
            let address = fields.next()?;
            if vendor != "10DE"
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
            || format!("{name} PCI {pci}"),
            |(label, _)| format!("{name} {label}"),
        );
        cards.push((
            label,
            format!("{name} kernel {driver} {}", version.trim())
                .trim_end()
                .to_owned(),
            u32::from_str_radix(vendor, 16).ok(),
            vram,
        ));
    }
    let count = cards.len();
    if let Some((vendor, vram)) = primary(cards.iter().map(|(_, _, vendor, vram)| (*vendor, *vram)))
    {
        hardware.vendor_id = Some(vendor);
        hardware.vram_bytes = vram;
    }
    if !cards.is_empty() {
        cards.sort();
        let (gpus, drivers): (Vec<_>, Vec<_>) =
            cards.into_iter().map(|(g, d, _, _)| (g, d)).unzip();
        hardware.gpu = Some(gpus.join(", "));
        hardware.driver = Some(drivers.join(", "));
    }
    count
}

const NVIDIA: u32 = 0x10de;

/// The vendor and VRAM the launcher's options follow. One card is used as is.
/// With several cards (an active integrated GPU beside a discrete one, #2317),
/// an NVIDIA card decides, as the game selects it for DLSS and Reflex; cards of
/// a single vendor report the largest VRAM. Mixed non-NVIDIA vendors stay unknown.
fn primary(
    cards: impl Iterator<Item = (Option<u32>, Option<usize>)>,
) -> Option<(u32, Option<usize>)> {
    let cards: Vec<_> = cards.collect();
    if let [(vendor, vram)] = cards.as_slice() {
        return vendor.map(|v| (v, *vram));
    }
    let largest = |vendor: u32| {
        cards
            .iter()
            .filter(|(v, _)| *v == Some(vendor))
            .filter_map(|(_, vram)| *vram)
            .max()
    };
    if cards.iter().any(|(v, _)| *v == Some(NVIDIA)) {
        return Some((NVIDIA, largest(NVIDIA)));
    }
    let (first, _) = *cards.first()?;
    let vendor = first?;
    cards
        .iter()
        .all(|(v, _)| *v == Some(vendor))
        .then(|| (vendor, largest(vendor)))
}

#[test]
fn hybrid_systems_follow_the_nvidia_card() {
    const AMD: u32 = 0x1002;
    const INTEL: u32 = 0x8086;
    let gib = |n: usize| Some(n << 30);
    assert_eq!(primary([].into_iter()), None);
    assert_eq!(
        primary([(Some(AMD), gib(2))].into_iter()),
        Some((AMD, gib(2)))
    );
    // #2317: Radeon 610M iGPU beside an RTX 5080 (before nvidia-smi, no VRAM).
    assert_eq!(
        primary([(Some(AMD), gib(2)), (Some(NVIDIA), None)].into_iter()),
        Some((NVIDIA, None))
    );
    assert_eq!(
        primary([(Some(INTEL), None), (Some(NVIDIA), gib(16))].into_iter()),
        Some((NVIDIA, gib(16)))
    );
    // AMD iGPU and AMD dGPU: the larger VRAM pool is the discrete card.
    assert_eq!(
        primary([(Some(AMD), gib(24)), (Some(AMD), gib(2))].into_iter()),
        Some((AMD, gib(24)))
    );
    // Different non-NVIDIA vendors: the guest's choice is unknown.
    assert_eq!(
        primary([(Some(INTEL), None), (Some(AMD), gib(16))].into_iter()),
        None
    );
}

#[test]
fn nvidia_card_beside_an_integrated_gpu_sets_the_vendor() {
    let t = tempfile::tempdir().unwrap();
    for (name, uevent, vram) in [
        (
            "card1",
            "DRIVER=amdgpu\nPCI_ID=1002:164E\nPCI_SLOT_NAME=0000:7a:00.0\n",
            Some("536870912\n"),
        ),
        (
            "card2",
            "DRIVER=nvidia\nPCI_ID=10DE:2C02\nPCI_SLOT_NAME=0000:01:00.0\n",
            None,
        ),
    ] {
        let d = t.path().join("sys/class/drm").join(name).join("device");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("uevent"), uevent).unwrap();
        if let Some(vram) = vram {
            fs::write(d.join("mem_info_vram_total"), vram).unwrap();
        }
    }
    let mut h = Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: 1,
        os: String::new(),
        driver: None,
    };
    assert_eq!(describe(&mut h, t.path(), ""), 2);
    assert_eq!((h.vendor_id, h.vram_bytes), (Some(NVIDIA), None));
    describe(
        &mut h,
        t.path(),
        "00000000:01:00.0, NVIDIA GeForce RTX 5080, 16303",
    );
    assert_eq!(
        (h.vendor_id, h.vram_bytes),
        (Some(NVIDIA), Some(16303 << 20))
    );
    assert!(h.gpu.unwrap().contains("card2 NVIDIA GeForce RTX 5080"));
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
    let mut count = describe(&mut hardware, root, "");
    // Also with an active integrated GPU beside the NVIDIA card (#2317).
    if hardware.vendor_id == Some(NVIDIA) {
        let mut cmd = std::process::Command::new("/usr/bin/nvidia-smi");
        cmd.args([
            "--query-gpu=pci.bus_id,name,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
        if let Ok(mut child) = cmd.spawn() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(750);
            while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
            }
            if let Ok(out) = child.wait_with_output()
                && out.status.success()
            {
                count = describe(&mut hardware, root, &String::from_utf8_lossy(&out.stdout));
            }
        }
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
        1
    );
    assert_eq!(h.vram_bytes, Some(4096 * 1024 * 1024));
    assert!(h.gpu.unwrap().contains("Card"));
}
