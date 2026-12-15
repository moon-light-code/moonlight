//! The runtime's log: `truekeys.log` in the game's folder (opened at a first guess, then moved by
//! [`settle`] once [`crate::sys::exe_dir`] has found the folder), each line stamped with milliseconds since start-up. Lines are formatted into a
//! fixed buffer (no allocator) and written with one `WriteFile` each.

use core::fmt::Write;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::win;

static HANDLE: AtomicUsize = AtomicUsize::new(usize::MAX);
static T0: AtomicU64 = AtomicU64::new(0);

const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const CREATE_ALWAYS: u32 = 2;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const INVALID: usize = usize::MAX;

/// Lines written before the game folder is known (replayed into the log there): 8 KiB.
static EARLY: crate::lock::Lock<Early> = crate::lock::Lock::new(Early { b: [0; 8192], n: 0, on: true });

struct Early {
    b: [u8; 8192],
    n: usize,
    on: bool,
}

fn create(path: *const u16) -> usize {
    let create = win::CREATE_FILE_W.get();
    if create == 0 {
        return INVALID;
    }
    // SAFETY: CreateFileW's documented signature; a null-terminated path.
    let h = unsafe {
        core::mem::transmute::<usize, extern "system" fn(*const u16, u32, u32, usize, u32, u32, usize) -> usize>(create)(
            path,
            GENERIC_WRITE,
            FILE_SHARE_READ,
            0,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            0,
        )
    };
    if h == 0 { INVALID } else { h }
}

fn write(h: usize, b: &[u8]) {
    let wf = win::WRITE_FILE.get();
    if h == INVALID || wf == 0 || b.is_empty() {
        return;
    }
    let mut done = 0u32;
    // SAFETY: WriteFile's documented signature; the buffer lives for the call.
    unsafe {
        core::mem::transmute::<usize, extern "system" fn(usize, *const u8, u32, *mut u32, usize) -> i32>(wf)(h, b.as_ptr(), b.len() as u32, &mut done, 0);
    }
}

/// Moves the log into the game's folder `dir` (with its separator), once that is known: the
/// early guess may be a folder the host can't write, or not the game's. Lines so far are kept.
pub fn settle(dir: &[u16]) {
    let mut path = [0u16; 600];
    let name = "truekeys.log";
    if dir.len() + name.len() + 1 > path.len() {
        EARLY.lock().on = false;
        return;
    }
    path[..dir.len()].copy_from_slice(dir);
    for (i, c) in name.encode_utf16().enumerate() {
        path[dir.len() + i] = c;
    }
    path[dir.len() + name.len()] = 0;
    let same = {
        let o = OPENED.lock();
        o.0[..o.1] == path[..dir.len() + name.len()]
    };
    let mut early = EARLY.lock();
    if !same || HANDLE.load(Ordering::Acquire) == INVALID {
        let h = create(path.as_ptr());
        if h != INVALID {
            write(h, &early.b[..early.n]);
            let old = HANDLE.swap(h, Ordering::AcqRel);
            let close = win::CLOSE_HANDLE.get();
            if old != INVALID && close != 0 {
                // SAFETY: CloseHandle on the handle this module opened.
                unsafe { core::mem::transmute::<usize, extern "system" fn(usize) -> i32>(close)(old) };
            }
        }
    }
    early.on = false;
}

/// The path the log was opened at (units, length), to skip reopening it.
static OPENED: crate::lock::Lock<([u16; 600], usize)> = crate::lock::Lock::new(([0; 600], 0));

/// Opens (replaces) the log at a first guess of the game's folder ([`settle`] moves it).
pub fn open() {
    T0.store(win::now_ms(), Ordering::Relaxed);
    let gmfn = win::GET_MODULE_FILE_NAME_W.get();
    if gmfn == 0 || win::CREATE_FILE_W.get() == 0 {
        return;
    }
    let mut path = [0u16; 600];
    // VODKA: the log goes beside truekeys.ini in TrueKeys' own folder, not the game's.
    let mut n = 0usize;
    if let Some(dir) = crate::sys::env_var("LARP_TRUEKEYS_DIR") {
        n = dir.len().min(520);
        path[..n].copy_from_slice(&dir[..n]);
        if n > 0 && path[n - 1] != b'\\' as u16 {
            path[n] = b'\\' as u16;
            n += 1;
        }
    }
    // The game image's path, else the process's (as sys::exe_dir; no allocator here yet).
    let get = unsafe { core::mem::transmute::<usize, extern "system" fn(usize, *mut u16, u32) -> u32>(gmfn) };
    if n == 0 {
        for module in [crate::hooks::game_base(), 0] {
            // SAFETY: GetModuleFileNameW(module, buf, len); a null module is the process's.
            n = get(module, path.as_mut_ptr(), 520) as usize;
            if n != 0 && n < 520 {
                break;
            }
        }
    }
    if n == 0 || n >= 520 {
        return;
    }
    let cut = path[..n].iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16).map_or(0, |i| i + 1);
    let name = "truekeys.log";
    for (i, c) in name.encode_utf16().enumerate() {
        path[cut + i] = c;
    }
    path[cut + name.len()] = 0;
    let h = create(path.as_ptr());
    if h != INVALID {
        let mut o = OPENED.lock();
        let len = cut + name.len();
        o.0[..len].copy_from_slice(&path[..len]);
        o.1 = len;
        HANDLE.store(h, Ordering::Release);
    }
}

struct Buf {
    b: [u8; 512],
    n: usize,
}

impl Write for Buf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &c in s.as_bytes() {
            if self.n < self.b.len() - 1 {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
        Ok(())
    }
}

/// Writes one line (also to the debugger output, which some hosts show in their log).
pub fn line(args: core::fmt::Arguments<'_>) {
    let mut buf = Buf { b: [0; 512], n: 0 };
    let t = win::now_ms().saturating_sub(T0.load(Ordering::Relaxed));
    let _ = write!(buf, "{:>6}.{:03} ", t / 1000, t % 1000);
    let _ = buf.write_fmt(args);
    let _ = buf.write_str("\n");
    {
        let mut early = EARLY.lock();
        if early.on {
            let n = early.n;
            let take = buf.n.min(early.b.len() - n);
            early.b[n..n + take].copy_from_slice(&buf.b[..take]);
            early.n += take;
        }
    }
    write(HANDLE.load(Ordering::Acquire), &buf.b[..buf.n]);
    let ods = win::OUTPUT_DEBUG_STRING_A.get();
    if ods != 0 {
        let mut z = buf;
        if z.n < z.b.len() {
            z.b[z.n] = 0;
        }
        // SAFETY: OutputDebugStringA takes a null-terminated string.
        unsafe { core::mem::transmute::<usize, extern "system" fn(*const u8)>(ods)(z.b.as_ptr()) };
    }
}
