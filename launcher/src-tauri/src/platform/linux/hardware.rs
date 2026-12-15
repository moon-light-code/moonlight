//! Read-only fallback for native Linux. List every DRM card because its index
//! cannot tell us which one Wine selected. Kernel versions are not Mesa versions.
use crate::hardware::Hardware;
use std::{fs, path::Path};

/// Discrete GPUs report >2 GiB of dedicated VRAM, while integrated GPUs report
/// none or a small UMA carve-out (typically 512 MiB–2 GiB).
const DISCRETE_VRAM_THRESHOLD: usize = 2 * 1024 * 1024 * 1024;

fn describe_cards(hardware: &mut Hardware, root: &Path, nvidia: &str) -> (usize, bool) {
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
    let has_nvidia = cards
        .iter()
        .any(|(_, _, vendor, _)| *vendor == Some(0x10de));
    hardware.vendor_id = None;
    hardware.vram_bytes = None;
    if let [(_, _, vendor, vram)] = cards.as_slice() {
        hardware.vendor_id = *vendor;
        hardware.vram_bytes = *vram;
    } else {
        // On hybrid iGPU + discrete GPU systems, only pick a vendor when a
        // single card clearly has discrete VRAM and no NVIDIA card is still
        // missing VRAM data. Dual discrete setups (e.g. AMD dGPU + NVIDIA dGPU)
        // stay ambiguous so neither vendor's options are stripped.
        let unknown_nvidia_vram = cards
            .iter()
            .any(|(_, _, vendor, vram)| *vendor == Some(0x10de) && vram.is_none());
        let discrete: Vec<_> = cards
            .iter()
            .filter(|(_, _, _, vram)| vram.is_some_and(|bytes| bytes > DISCRETE_VRAM_THRESHOLD))
            .collect();
        if !unknown_nvidia_vram
            && let [(_, _, vendor, vram)] = discrete.as_slice()
        {
            hardware.vendor_id = *vendor;
            hardware.vram_bytes = *vram;
        }
    }
    if !cards.is_empty() {
        cards.sort();
        let (gpus, drivers): (Vec<_>, Vec<_>) =
            cards.into_iter().map(|(g, d, _, _)| (g, d)).unzip();
        hardware.gpu = Some(gpus.join(", "));
        hardware.driver = Some(drivers.join(", "));
    }
    (count, has_nvidia)
}

#[cfg(test)]
fn describe(hardware: &mut Hardware, root: &Path, nvidia: &str) -> usize {
    describe_cards(hardware, root, nvidia).0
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
    let (mut count, has_nvidia) = describe_cards(&mut hardware, root, "");
    if has_nvidia {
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
                (count, _) =
                    describe_cards(&mut hardware, root, &String::from_utf8_lossy(&out.stdout));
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

#[test]
fn hybrid_igpu_and_nvidia_sets_nvidia_vendor_and_vram() {
    let t = tempfile::tempdir().unwrap();
    let igpu = t.path().join("sys/class/drm/card0/device");
    let dgpu = t.path().join("sys/class/drm/card1/device");
    fs::create_dir_all(&igpu).unwrap();
    fs::create_dir_all(&dgpu).unwrap();
    fs::write(igpu.join("uevent"), "PCI_ID=1002:164E\nPCI_SLOT_NAME=0000:0c:00.0\n").unwrap();
    fs::write(dgpu.join("uevent"), "PCI_ID=10DE:2504\nPCI_SLOT_NAME=0000:01:00.0\n").unwrap();

    let mut h = Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: 1,
        os: String::new(),
        driver: None,
    };
    assert_eq!(
        describe(&mut h, t.path(), "00000000:01:00.0, GeForce RTX 3060, 12288"),
        2
    );
    assert_eq!(h.vendor_id, Some(0x10de));
    assert_eq!(h.vram_bytes, Some(12288 * 1024 * 1024));
    assert!(h.gpu.unwrap().contains("GeForce RTX 3060"));
}

#[test]
fn dual_discrete_amd_and_nvidia_keeps_vendor_ambiguous() {
    let t = tempfile::tempdir().unwrap();
    let amd = t.path().join("sys/class/drm/card0/device");
    let nv = t.path().join("sys/class/drm/card1/device");
    fs::create_dir_all(&amd).unwrap();
    fs::create_dir_all(&nv).unwrap();
    fs::write(amd.join("uevent"), "PCI_ID=1002:744C\nPCI_SLOT_NAME=0000:03:00.0\n").unwrap();
    fs::write(
        amd.join("mem_info_vram_total"),
        format!("{}\n", 16usize * 1024 * 1024 * 1024),
    )
    .unwrap();
    fs::write(nv.join("uevent"), "PCI_ID=10DE:2504\nPCI_SLOT_NAME=0000:01:00.0\n").unwrap();

    let mut h = Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: 1,
        os: String::new(),
        driver: None,
    };
    let (count, has_nvidia) = describe_cards(&mut h, t.path(), "");
    assert_eq!(count, 2);
    assert!(has_nvidia);
    assert_eq!(h.vendor_id, None);
    assert_eq!(h.vram_bytes, None);

    let (count, has_nvidia) =
        describe_cards(&mut h, t.path(), "00000000:01:00.0, GeForce RTX 3060, 12288");
    assert_eq!(count, 2);
    assert!(has_nvidia);
    assert_eq!(h.vendor_id, None);
    assert_eq!(h.vram_bytes, None);
}
