//! Files in the game's folder: the folder ([`crate::sys::exe_dir`]: the game image's path, which a
//! host answers with the game's), reading a whole file, and a file's last-write time (to reload
//! settings when they change).

use alloc::vec::Vec;

use crate::lock::Lock;
use crate::win;

static DIR: Lock<Vec<u16>> = Lock::new(Vec::new());

const GENERIC_READ: u32 = 0x8000_0000;
const FILE_SHARE_RW: u32 = 3;
const OPEN_EXISTING: u32 = 3;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const INVALID: usize = usize::MAX;

/// Finds the game's folder (call once, after win::init).
pub fn init() {
    let dir = crate::sys::exe_dir();
    crate::log::settle(&dir);
    if !dir.is_empty() {
        *DIR.lock() = dir;
    }
}

/// `name` in the game's folder, as a null-terminated wide path.
pub fn path(name: &str) -> Vec<u16> {
    let mut p = DIR.lock().clone();
    p.extend(name.encode_utf16());
    p.push(0);
    p
}

/// The whole file `name` (in the game's folder), up to `max` bytes.
pub fn read(name: &str, max: usize) -> Option<Vec<u8>> {
    let p = path(name);
    read_path(p.as_ptr(), max)
}

/// The whole file at the null-terminated wide path `p`, up to `max` bytes.
pub fn read_path(p: *const u16, max: usize) -> Option<Vec<u8>> {
    let (create, read, size, close) = (win::CREATE_FILE_W.get(), win::READ_FILE.get(), win::GET_FILE_SIZE_EX.get(), win::CLOSE_HANDLE.get());
    if create == 0 || read == 0 || size == 0 || close == 0 {
        return None;
    }
    // SAFETY: the documented signatures of CreateFileW / GetFileSizeEx / ReadFile / CloseHandle;
    // the buffer is sized to what is read.
    unsafe {
        let h = core::mem::transmute::<usize, extern "system" fn(*const u16, u32, u32, usize, u32, u32, usize) -> usize>(create)(
            p,
            GENERIC_READ,
            FILE_SHARE_RW,
            0,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            0,
        );
        if h == INVALID || h == 0 {
            return None;
        }
        let close = core::mem::transmute::<usize, extern "system" fn(usize) -> i32>(close);
        let mut len: i64 = 0;
        if core::mem::transmute::<usize, extern "system" fn(usize, *mut i64) -> i32>(size)(h, &mut len) == 0 || len < 0 || len as usize > max {
            close(h);
            return None;
        }
        let mut out = alloc::vec![0u8; len as usize];
        let mut got = 0usize;
        let read = core::mem::transmute::<usize, extern "system" fn(usize, *mut u8, u32, *mut u32, usize) -> i32>(read);
        while got < out.len() {
            let mut n = 0u32;
            let want = (out.len() - got).min(1 << 24) as u32;
            if read(h, out.as_mut_ptr().add(got), want, &mut n, 0) == 0 || n == 0 {
                break;
            }
            got += n as usize;
        }
        close(h);
        out.truncate(got);
        Some(out)
    }
}

/// The last-write time of `name` (0 when it doesn't exist).
pub fn stamp(name: &str) -> u64 {
    let f = win::GET_FILE_ATTRIBUTES_EX_W.get();
    if f == 0 {
        return 0;
    }
    let p = path(name);
    // WIN32_FILE_ATTRIBUTE_DATA: attributes, creation, last access, last write, size (36 bytes).
    let mut data = [0u8; 36];
    // SAFETY: GetFileAttributesExW(path, GetFileExInfoStandard = 0, &data).
    let ok = unsafe { core::mem::transmute::<usize, extern "system" fn(*const u16, u32, *mut u8) -> i32>(f)(p.as_ptr(), 0, data.as_mut_ptr()) };
    if ok == 0 {
        return 0;
    }
    u64::from_le_bytes([data[20], data[21], data[22], data[23], data[24], data[25], data[26], data[27]])
}
