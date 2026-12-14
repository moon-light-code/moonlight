//! Open a leaf directly under the trusted pack root or in takes/ or indices/.
//! Keep the directory open until the leaf is pinned. Check the actual handle
//! before reading any bytes or appending to an existing journal.
use super::{check, plain};
use std::{fs::File, io, path::Path};

#[derive(Clone, Copy)]
pub(super) enum Access {
    Read,
    // Voice Studio deduplicates immutable WAVs across packages with hard
    // links. Only take() may use this, and checks the full BLAKE3 digest.
    Take,
    Append,
}

pub(super) fn open(path: &Path, access: Access) -> io::Result<File> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing voice directory"))?;
    let dir = directory(parent)?;
    let meta = dir.metadata()?;
    check(meta.is_dir() && plain(&meta), "invalid voice directory")?;
    let file = leaf(&dir, path, access)?;
    let meta = file.metadata()?;
    check(meta.is_file() && plain(&meta), "invalid voice file")?;
    #[cfg(windows)]
    let links = winapi_util::file::information(&file)?.number_of_links();
    #[cfg(unix)]
    let links = std::os::unix::fs::MetadataExt::nlink(&meta);
    check(
        links == 1 || (links > 1 && matches!(access, Access::Take)),
        "unexpected voice file link count",
    )?;
    Ok(file)
}

#[cfg(windows)]
fn directory(parent: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    };
    // Deny deletion/rename and writes to the directory itself during open.
    File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(parent)
}

#[cfg(windows)]
fn leaf(_dir: &File, path: &Path, access: Access) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let mut opts = File::options();
    opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    match access {
        Access::Read | Access::Take => opts.read(true),
        Access::Append => opts.append(true).create(true),
    };
    opts.open(path)
}

#[cfg(unix)]
fn directory(parent: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(open(parent, flags, Mode::empty())?.into())
}

#[cfg(unix)]
fn leaf(dir: &File, path: &Path, access: Access) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, openat};
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("missing voice file"))?;
    let flags = OFlags::NOFOLLOW
        | OFlags::CLOEXEC
        | OFlags::NONBLOCK
        | match access {
            Access::Read | Access::Take => OFlags::RDONLY,
            Access::Append => OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE,
        };
    Ok(openat(dir, name, flags, Mode::RUSR | Mode::WUSR)?.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parent_swap_cannot_redirect_an_open_leaf() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("takes");
        let moved = tmp.path().join("old");
        let path = parent.join("audio");
        fs::create_dir(&parent).unwrap();
        fs::write(&path, b"expected").unwrap();
        let guard = directory(&parent).unwrap();
        #[cfg(windows)]
        assert!(fs::rename(&parent, &moved).is_err());
        #[cfg(unix)]
        {
            fs::rename(&parent, &moved).unwrap();
            fs::create_dir(&parent).unwrap();
            fs::write(&path, b"other").unwrap();
        }
        let file = leaf(&guard, &path, Access::Read).unwrap();
        assert_eq!(std::io::read_to_string(file).unwrap(), "expected");
        drop(guard);
        #[cfg(windows)]
        fs::rename(&parent, &moved).unwrap();
    }
}
