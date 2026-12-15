//! Optional in-game layout synchronization. Reuse complete, game-written
//! settings only. Never patch a checksum, import a story slot or prune versions.
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    bindings::Scheme,
    save_import::{TITLE, data_file, plain_dir},
    settings,
};

const CONTAINER: &str = "SettingsProfileSettings~0b4e25fca06268d0";
const MANIFEST: &[u8] = b"\x17\0\0\0SettingsProfileSettings\x17\0\0\0SettingsProfileSettings\x0e\0\0\0Save Game Data\x10\0\0\0Save Game Header";
const FIELD: &str = "/$0x8c1c3948/$0x23683a0d/$0xfb387d8b/$0xa28adf98";
const PAYLOAD: usize = 0x170;
const HEADER: usize = 296;

struct Snapshot {
    data: Vec<u8>,
    header: Vec<u8>,
    scheme: Scheme,
    other_settings: Value,
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        data_file(path) && fs::metadata(path)?.len() <= 1024 * 1024,
        "Unexpected profile file"
    );
    Ok(fs::read(path)?)
}

impl Snapshot {
    fn parse(data: Vec<u8>, header: Vec<u8>) -> Result<Self> {
        ensure!(
            data.len() > PAYLOAD
                && data.starts_with(b"ASAV\x02\0\0\0")
                && data[20..24] == (PAYLOAD as u32).to_le_bytes()
                && data[28..32] == (data.len() as u32).to_le_bytes()
                && header.len() == HEADER
                && header[..4] == 6u32.to_le_bytes()
                && header[4..8] == data[28..32]
                && header[16..24] == data[32..40],
            "Unsupported settings version"
        );
        let mut other_settings: Value = serde_json::from_slice(&data[PAYLOAD..])?;
        let value = other_settings
            .pointer_mut(FIELD)
            .context("No controller layout")?;
        let scheme = match value.take().as_u64() {
            Some(0) => Scheme::Standard,
            Some(1) => Scheme::Classic,
            _ => anyhow::bail!("Unknown controller layout"),
        };
        Ok(Self {
            data,
            header,
            scheme,
            other_settings,
        })
    }

    fn matches(&self, other: &Self) -> bool {
        // Only the layout, timestamps and checksums may differ.
        self.other_settings == other.other_settings
            && self.data[..32] == other.data[..32]
            && self.data[40..352] == other.data[40..352]
            && self.data[356..PAYLOAD] == other.data[356..PAYLOAD]
            && self.header[..8] == other.header[..8]
            && self.header[24..] == other.header[24..]
    }

    fn cache(&self, path: &Path) -> Result<()> {
        let mut bytes = [&self.header[..], &self.data[..]].concat();
        bytes.extend_from_slice(&Sha256::digest(&bytes));
        settings::atomic_write(path, &bytes)
    }

    fn cached(path: &Path) -> Result<Self> {
        let bytes = read_file(path)?;
        ensure!(
            bytes.len() > HEADER + PAYLOAD + 32,
            "Short controller profile"
        );
        let (body, digest) = bytes.split_at(bytes.len() - 32);
        ensure!(
            &Sha256::digest(body)[..] == digest,
            "Invalid controller profile"
        );
        Self::parse(body[HEADER..].to_vec(), body[..HEADER].to_vec())
    }
}

struct Profile {
    container: PathBuf,
    cache: PathBuf,
    version: u64,
    current: Snapshot,
}

fn latest(container: &Path) -> Result<u64> {
    let mut latest = 0;
    for entry in fs::read_dir(container)? {
        let name = entry?.file_name();
        let name = name.to_string_lossy();
        ensure!(!name.ends_with(".new"), "Settings are being saved");
        if let Some(n) = name.strip_prefix('v').and_then(|n| n.parse::<u64>().ok()) {
            latest = latest.max(n);
        }
    }
    ensure!(latest > 0, "No controller profile");
    Ok(latest)
}

impl Profile {
    fn open(data_dir: &Path) -> Result<Self> {
        let title = data_dir.join(TITLE);
        let saves = title.join("saves");
        ensure!(
            data_dir.is_absolute() && plain_dir(&title) && plain_dir(&saves),
            "No save directory"
        );
        let mut found = None;
        for user in fs::read_dir(&saves)? {
            let user = user?;
            if !plain_dir(&user.path()) {
                continue;
            }
            for id in fs::read_dir(user.path())? {
                let id = id?;
                let container = id.path().join(CONTAINER);
                if plain_dir(&id.path()) && plain_dir(&container) {
                    ensure!(found.is_none(), "Multiple controller profiles");
                    let cache = title
                        .join("controller-layouts")
                        .join(user.file_name())
                        .join(id.file_name());
                    found = Some((container, cache));
                }
            }
        }
        let (container, cache) = found.context("No settings container")?;
        let version = latest(&container)?;
        let path = container.join(format!("v{version}"));
        ensure!(
            plain_dir(&path)
                && read_file(&path.join("manifest"))? == MANIFEST
                && fs::read_dir(&path)?.count() == 3,
            "Unsupported settings container"
        );
        let current = Snapshot::parse(read_file(&path.join("0"))?, read_file(&path.join("1"))?)?;
        Ok(Self {
            container,
            cache,
            version,
            current,
        })
    }

    fn path(&self, scheme: Scheme) -> PathBuf {
        self.cache.join(match scheme {
            Scheme::Classic => "classic.bin",
            Scheme::Standard => "standard.bin",
        })
    }

    fn activate(&self, target: Scheme) -> Result<()> {
        for dir in self.cache.ancestors().take(3) {
            ensure!(
                !dir.try_exists()? || plain_dir(dir),
                "Unexpected profile directory"
            );
        }
        self.current.cache(&self.path(self.current.scheme))?;
        if self.current.scheme == target {
            return Ok(());
        }
        let other = Snapshot::cached(&self.path(target))?;
        ensure!(
            other.scheme == target && self.current.matches(&other),
            "In-game settings differ"
        );
        let stage = tempfile::tempdir_in(&self.container)?;
        fs::write(stage.path().join("0"), other.data)?;
        fs::write(stage.path().join("1"), other.header)?;
        fs::write(stage.path().join("manifest"), MANIFEST)?;
        let next = self
            .version
            .checked_add(1)
            .context("Profile version overflow")?;
        ensure!(latest(&self.container)? == self.version, "Settings changed");
        fs::rename(stage.path(), self.container.join(format!("v{next}")))?;
        Ok(())
    }
}

pub fn current(data_dir: &Path) -> Option<Scheme> {
    Some(Profile::open(data_dir).ok()?.current.scheme)
}

// Missing, ambiguous or incompatible snapshots leave the in-game setting
// alone. The launcher shows the manual step whenever the layouts differ.
pub fn activate(data_dir: &Path, target: Scheme) -> Option<Scheme> {
    let profile = Profile::open(data_dir).ok()?;
    if profile.activate(target).is_ok() {
        Some(target)
    } else {
        current(data_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path, version: u64, layout: u8, volume: u8) -> PathBuf {
        let dir = root
            .join(TITLE)
            .join("saves/user/id")
            .join(CONTAINER)
            .join(format!("v{version}"));
        fs::create_dir_all(&dir).unwrap();
        let mut data = vec![0; PAYLOAD];
        data[..8].copy_from_slice(b"ASAV\x02\0\0\0");
        data[20..24].copy_from_slice(&(PAYLOAD as u32).to_le_bytes());
        let payload = serde_json::json!({
            "$0x8c1c3948": {"$0x23683a0d": {"$0xfb387d8b": {"$0xa28adf98": layout}}},
            "volume": volume
        });
        data.extend_from_slice(payload.to_string().as_bytes());
        let len = (data.len() as u32).to_le_bytes();
        data[28..32].copy_from_slice(&len);
        let mut header = vec![0; HEADER];
        header[0] = 6;
        header[4..8].copy_from_slice(&len);
        fs::write(dir.join("manifest"), MANIFEST).unwrap();
        fs::write(dir.join("0"), data).unwrap();
        fs::write(dir.join("1"), header).unwrap();
        dir
    }

    #[test]
    fn reuses_exact_settings_without_touching_other_containers() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let old = fixture(root, 1, 0, 5);
        let story = old.parent().unwrap().parent().unwrap().join("SARC");
        fs::write(&story, "story").unwrap();
        assert_eq!(activate(root, Scheme::Classic), Some(Scheme::Standard));
        let classic = fixture(root, 2, 1, 5);
        assert_eq!(activate(root, Scheme::Standard), Some(Scheme::Standard));
        let container = classic.parent().unwrap();
        assert_eq!(
            fs::read(old.join("0")).unwrap(),
            fs::read(container.join("v3/0")).unwrap()
        );
        assert_eq!(activate(root, Scheme::Classic), Some(Scheme::Classic));
        assert_eq!(current(root), Some(Scheme::Classic));
        assert_eq!(
            fs::read(classic.join("0")).unwrap(),
            fs::read(container.join("v4/0")).unwrap()
        );
        assert_eq!(fs::read_to_string(story).unwrap(), "story");
    }

    #[test]
    fn cannot_replace_other_preferences_or_ambiguous_or_damaged_settings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fixture(root, 1, 0, 5);
        activate(root, Scheme::Standard);
        let dir = fixture(root, 2, 1, 9);
        assert_eq!(activate(root, Scheme::Standard), Some(Scheme::Classic));
        assert!(!dir.parent().unwrap().join("v3").exists());
        let cache = Profile::open(root).unwrap().path(Scheme::Standard);
        fs::write(cache, b"broken").unwrap();
        assert_eq!(activate(root, Scheme::Standard), Some(Scheme::Classic));
        let extra = root.join(TITLE).join("saves/user/other").join(CONTAINER);
        fs::create_dir_all(extra).unwrap();
        assert_eq!(activate(root, Scheme::Standard), None);
        assert!(!dir.parent().unwrap().join("v3").exists());
    }
}
