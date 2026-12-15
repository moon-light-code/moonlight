//! Clock, files and memory regions, in the shapes the controls use.

use alloc::vec::Vec;

use crate::win::{self, Lazy};

static MOVE_FILE_EX_W: Lazy = Lazy::new("kernel32.dll", "MoveFileExW");
static DELETE_FILE_W: Lazy = Lazy::new("kernel32.dll", "DeleteFileW");
static FLUSH_FILE_BUFFERS: Lazy = Lazy::new("kernel32.dll", "FlushFileBuffers");
static GET_ENVIRONMENT_VARIABLE_W: Lazy = Lazy::new("kernel32.dll", "GetEnvironmentVariableW");

const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const CREATE_ALWAYS: u32 = 2;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const INVALID: usize = usize::MAX;

/// Microseconds on the performance counter.
pub fn now_us() -> u64 {
    let (qpc, qpf) = (win::QUERY_PERFORMANCE_COUNTER.get(), win::QUERY_PERFORMANCE_FREQUENCY.get());
    if qpc == 0 || qpf == 0 {
        return win::now_ms() * 1000;
    }
    let (mut c, mut f) = (0i64, 0i64);
    // SAFETY: the documented signatures.
    unsafe {
        core::mem::transmute::<usize, extern "system" fn(*mut i64) -> i32>(qpc)(&mut c);
        core::mem::transmute::<usize, extern "system" fn(*mut i64) -> i32>(qpf)(&mut f);
    }
    if f <= 0 {
        return win::now_ms() * 1000;
    }
    ((c as u128 * 1_000_000) / f as u128) as u64
}

/// Milliseconds on the same clock as [`now_us`].
pub fn now_ms() -> u64 {
    now_us() / 1000
}

/// A null-terminated UTF-16 path.
#[derive(Clone)]
pub struct WidePath(Vec<u16>);

impl WidePath {
    /// UTF-16 parts and a UTF-8 tail, joined.
    pub fn join(parts: &[&[u16]], tail: &str) -> Self {
        let mut v: Vec<u16> = parts.iter().flat_map(|p| p.iter().copied()).collect();
        v.extend(tail.encode_utf16());
        v.push(0);
        WidePath(v)
    }
    /// The path plus `suffix`.
    pub fn with_suffix(&self, suffix: &str) -> Self {
        let mut v = self.0.clone();
        v.pop();
        v.extend(suffix.encode_utf16());
        v.push(0);
        WidePath(v)
    }
    /// A path from UTF-16 units (no terminating null).
    pub fn from_units(units: &[u16]) -> Self {
        let mut v = units.to_vec();
        v.push(0);
        WidePath(v)
    }
    /// The path without its terminating null.
    pub fn units(&self) -> &[u16] {
        &self.0[..self.0.len() - 1]
    }
    pub fn as_ptr(&self) -> *const u16 {
        self.0.as_ptr()
    }
}

/// The game's folder, with its trailing separator. Hosts answer "where is the game" differently
/// (the title image's path, the host's own exe, a console drive such as `G:\`), so every answer
/// is a candidate, and the first folder that holds one of truekeys' own files wins:
/// - `GetModuleFileNameW` of the game image and of the process, as the game imports it (a host's),
///   then the system's own;
/// - the folder of this module (the stand-in DLL; a host may load a copy from its cache);
/// - every `.exe` named on the command line, the current directory, and the folder of every
///   loaded module but Windows' own.
///
/// With none of them holding the files, the first candidate (the old answer). Found once, kept.
pub fn exe_dir() -> Vec<u16> {
    let mut cached = EXE_DIR.lock();
    if let Some(d) = cached.as_ref() {
        return d.clone();
    }
    let d = find_game_dir();
    *cached = Some(d.clone());
    d
}

static EXE_DIR: crate::lock::Lock<Option<Vec<u16>>> = crate::lock::Lock::new(None);
static SYS_GET_MODULE_FILE_NAME_W: Lazy = Lazy::new("kernel32.dll", "GetModuleFileNameW");
static GET_COMMAND_LINE_W: Lazy = Lazy::new("kernel32.dll", "GetCommandLineW");
static GET_CURRENT_DIRECTORY_W: Lazy = Lazy::new("kernel32.dll", "GetCurrentDirectoryW");

/// Files only truekeys puts in the game's folder.
const MARKERS: [&str; 3] = ["truekeys.ini", "input_icons_truekeys.gfx", "amd_fidelityfx_loader_xbox_original.dll"];

fn find_game_dir() -> Vec<u16> {
    let mut cands: Vec<Vec<u16>> = Vec::new();
    let mut add = |d: Vec<u16>| {
        if !d.is_empty() && !cands.iter().any(|c| c.eq_ignore_ascii_case_w(&d)) {
            cands.push(d);
        }
    };
    // VODKA keeps TrueKeys' files in its own folder, set before start-up.
    // Candidates are folders with their separator: fs joins names directly.
    if let Some(mut dir) = env_var("LARP_TRUEKEYS_DIR") {
        if !dir.is_empty() && dir.last() != Some(&(b'\\' as u16)) && dir.last() != Some(&(b'/' as u16)) {
            dir.push(b'\\' as u16);
        }
        add(dir);
    }
    let own = own_base();
    for f in [win::GET_MODULE_FILE_NAME_W.get(), SYS_GET_MODULE_FILE_NAME_W.get()] {
        for m in [crate::hooks::game_base(), 0, own] {
            add(module_dir(f, m));
        }
    }
    for d in cmdline_dirs() {
        add(d);
    }
    add(current_dir());
    // Every loaded module's folder, Windows' own left out.
    let mut mods: Vec<Vec<u16>> = Vec::new();
    // SAFETY: walks the loader's module list.
    unsafe { win::each_module_path(|p| mods.push(dir_of(p))) };
    for d in mods {
        let sysdir = d.len() > 3 && {
            let low: Vec<u8> = d.iter().map(|&c| if c < 0x80 { (c as u8).to_ascii_lowercase() } else { 0 }).collect();
            low.windows(9).any(|w| w == b"\\windows\\")
        };
        if !sysdir {
            add(d);
        }
    }
    // The system's file functions first (they're in use); else the game's imported ones.
    let sys_attr = win::GET_FILE_ATTRIBUTES_EX_W.get();
    for (i, c) in cands.iter().enumerate() {
        if let Some(m) = MARKERS.iter().find(|m| exists(sys_attr, c, m)) {
            crate::log::line(format_args!("game folder: candidate {i} has {m}"));
            return c.clone();
        }
    }
    let game_attr = win::game_file_attributes();
    if game_attr != 0 && game_attr != sys_attr {
        for (i, c) in cands.iter().enumerate() {
            if let Some(m) = MARKERS.iter().find(|m| exists(game_attr, c, m)) {
                if win::use_game_files() {
                    crate::log::line(format_args!("game folder: candidate {i} has {m} (through the game's file functions)"));
                    return c.clone();
                }
            }
        }
    }
    crate::log::line(format_args!("game folder: none of {} candidates holds truekeys.ini or its icons", cands.len()));
    cands.into_iter().next().unwrap_or_default()
}

trait WideEq {
    fn eq_ignore_ascii_case_w(&self, o: &[u16]) -> bool;
}
impl WideEq for Vec<u16> {
    fn eq_ignore_ascii_case_w(&self, o: &[u16]) -> bool {
        let low = |c: u16| if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else if c == b'/' as u16 { b'\\' as u16 } else { c };
        self.len() == o.len() && self.iter().zip(o).all(|(&a, &b)| low(a) == low(b))
    }
}

/// The folder part (with its separator) of a path; empty for none.
fn dir_of(p: &[u16]) -> Vec<u16> {
    match p.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16) {
        Some(i) => p[..=i].to_vec(),
        None => Vec::new(),
    }
}

/// The folder of module `m` (0 = the process) through the `GetModuleFileNameW` at `f`.
fn module_dir(f: usize, m: usize) -> Vec<u16> {
    if f == 0 {
        return Vec::new();
    }
    let mut buf = [0u16; 520];
    // SAFETY: GetModuleFileNameW(module, buf, len).
    let n = unsafe { core::mem::transmute::<usize, extern "system" fn(usize, *mut u16, u32) -> u32>(f)(m, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Vec::new();
    }
    dir_of(&buf[..n])
}

/// The base of the image holding this code (the stand-in DLL, or the game for a patched exe).
fn own_base() -> usize {
    let f = win::VIRTUAL_QUERY.get();
    if f == 0 {
        return 0;
    }
    // MEMORY_BASIC_INFORMATION: BaseAddress, AllocationBase, ... (48 bytes).
    let mut mbi = [0usize; 6];
    let here = own_base as fn() -> usize as usize;
    // SAFETY: VirtualQuery(address, &mbi, size).
    let n = unsafe { core::mem::transmute::<usize, extern "system" fn(usize, *mut usize, usize) -> usize>(f)(here, mbi.as_mut_ptr(), 48) };
    if n == 0 { 0 } else { mbi[1] }
}

/// The folders of the `.exe` paths named on the command line (quoted or not).
fn cmdline_dirs() -> Vec<Vec<u16>> {
    let f = GET_COMMAND_LINE_W.get();
    let mut out = Vec::new();
    if f == 0 {
        return out;
    }
    // SAFETY: GetCommandLineW returns the process's null-terminated command line.
    let p = unsafe { core::mem::transmute::<usize, extern "system" fn() -> *const u16>(f)() };
    if p.is_null() {
        return out;
    }
    let mut line = Vec::new();
    // SAFETY: read up to the terminating null (bounded).
    unsafe {
        while line.len() < 32768 {
            let c = *p.add(line.len());
            if c == 0 {
                break;
            }
            line.push(c);
        }
    }
    // Split on quotes and spaces; a token ending ".exe" (case-insensitive) names a program.
    let mut tokens: Vec<&[u16]> = Vec::new();
    for (i, part) in line.split(|&c| c == b'"' as u16).enumerate() {
        if i % 2 == 1 {
            tokens.push(part);
        } else {
            tokens.extend(part.split(|&c| c == b' ' as u16 || c == b'\t' as u16).filter(|t| !t.is_empty()));
        }
    }
    for t in tokens {
        // "--game=C:\x\game.exe": the path after the last '='.
        let t = match t.iter().rposition(|&c| c == b'=' as u16) {
            Some(i) => &t[i + 1..],
            None => t,
        };
        if t.len() > 4 && t[t.len() - 4..].iter().map(|&c| if c < 0x80 { (c as u8).to_ascii_lowercase() } else { 0 }).eq(b".exe".iter().copied()) {
            out.push(dir_of(t));
        }
    }
    out
}

fn current_dir() -> Vec<u16> {
    let f = GET_CURRENT_DIRECTORY_W.get();
    if f == 0 {
        return Vec::new();
    }
    let mut buf = [0u16; 520];
    // SAFETY: GetCurrentDirectoryW(len, buf).
    let n = unsafe { core::mem::transmute::<usize, extern "system" fn(u32, *mut u16) -> u32>(f)(buf.len() as u32, buf.as_mut_ptr()) } as usize;
    if n == 0 || n >= buf.len() {
        return Vec::new();
    }
    let mut d = buf[..n].to_vec();
    if d.last() != Some(&(b'\\' as u16)) && d.last() != Some(&(b'/' as u16)) {
        d.push(b'\\' as u16);
    }
    d
}

/// Whether `dir` + `name` exists, through the `GetFileAttributesExW` at `f`.
fn exists(f: usize, dir: &[u16], name: &str) -> bool {
    if f == 0 {
        return false;
    }
    let p = WidePath::join(&[dir], name);
    let mut data = [0u8; 36];
    // SAFETY: GetFileAttributesExW(path, GetFileExInfoStandard = 0, &data).
    unsafe { core::mem::transmute::<usize, extern "system" fn(*const u16, u32, *mut u8) -> i32>(f)(p.as_ptr(), 0, data.as_mut_ptr()) != 0 }
}

/// A file open for writing.
pub struct File(usize);

impl File {
    /// Creates (or truncates) the file.
    pub fn create(path: &WidePath) -> Option<File> {
        let f = win::CREATE_FILE_W.get();
        if f == 0 {
            return None;
        }
        // SAFETY: CreateFileW's documented signature; a null-terminated path.
        let h = unsafe {
            core::mem::transmute::<usize, extern "system" fn(*const u16, u32, u32, usize, u32, u32, usize) -> usize>(f)(
                path.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ,
                0,
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                0,
            )
        };
        (h != INVALID && h != 0).then_some(File(h))
    }

    /// Writes all of `data`.
    pub fn write(&mut self, mut data: &[u8]) -> bool {
        let f = win::WRITE_FILE.get();
        if f == 0 {
            return false;
        }
        while !data.is_empty() {
            let mut done = 0u32;
            let n = data.len().min(1 << 24) as u32;
            // SAFETY: WriteFile's documented signature.
            let ok = unsafe {
                core::mem::transmute::<usize, extern "system" fn(usize, *const u8, u32, *mut u32, usize) -> i32>(f)(self.0, data.as_ptr(), n, &mut done, 0)
            };
            if ok == 0 || done == 0 {
                return false;
            }
            data = &data[done as usize..];
        }
        true
    }

    pub fn flush(&mut self) {
        let f = FLUSH_FILE_BUFFERS.get();
        if f != 0 {
            // SAFETY: FlushFileBuffers(handle).
            unsafe { core::mem::transmute::<usize, extern "system" fn(usize) -> i32>(f)(self.0) };
        }
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let f = win::CLOSE_HANDLE.get();
        if f != 0 {
            // SAFETY: our handle.
            unsafe { core::mem::transmute::<usize, extern "system" fn(usize) -> i32>(f)(self.0) };
        }
    }
}

/// The process's environment variable `name` (UTF-16, no terminating null); `None` when unset or
/// empty.
pub fn env_var(name: &str) -> Option<Vec<u16>> {
    let f = GET_ENVIRONMENT_VARIABLE_W.get();
    if f == 0 {
        return None;
    }
    let name: Vec<u16> = name.encode_utf16().chain(core::iter::once(0)).collect();
    // SAFETY: GetEnvironmentVariableW(name, buffer, size): with a buffer too small it returns the
    // size needed (with the null), else the length written (without it).
    let get = unsafe { core::mem::transmute::<usize, extern "system" fn(*const u16, *mut u16, u32) -> u32>(f) };
    let mut buf: Vec<u16> = alloc::vec![0; 512];
    loop {
        let n = get(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            buf.truncate(n);
            return Some(buf);
        }
        if n > 32_768 {
            return None;
        }
        buf.resize(n, 0);
    }
}

/// The whole file, up to `max` bytes.
pub fn read_file(path: &WidePath, max: usize) -> Option<Vec<u8>> {
    crate::fs::read_path(path.as_ptr(), max)
}

/// Writes `data` to a temporary file and moves it over `path` (else writes `path` directly).
pub fn write_file_atomic(path: &WidePath, data: &[u8]) -> bool {
    let tmp = path.with_suffix(".tmp");
    let written = File::create(&tmp).is_some_and(|mut f| {
        let ok = f.write(data);
        f.flush();
        ok
    });
    let mv = MOVE_FILE_EX_W.get();
    // MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
    // SAFETY: MoveFileExW's documented signature.
    if written && mv != 0 && unsafe { core::mem::transmute::<usize, extern "system" fn(*const u16, *const u16, u32) -> i32>(mv)(tmp.as_ptr(), path.as_ptr(), 1 | 8) } != 0 {
        return true;
    }
    let del = DELETE_FILE_W.get();
    if del != 0 {
        // SAFETY: DeleteFileW(path).
        unsafe { core::mem::transmute::<usize, extern "system" fn(*const u16) -> i32>(del)(tmp.as_ptr()) };
    }
    File::create(path).is_some_and(|mut f| {
        let ok = f.write(data);
        f.flush();
        ok
    })
}

/// GetFileAttributesExW's data: attributes, creation, access, write time, size (36 bytes).
fn attributes_ex(path: &WidePath) -> Option<[u8; 36]> {
    let f = win::GET_FILE_ATTRIBUTES_EX_W.get();
    if f == 0 {
        return None;
    }
    let mut data = [0u8; 36];
    // SAFETY: GetFileAttributesExW(path, GetFileExInfoStandard, &data).
    let ok = unsafe { core::mem::transmute::<usize, extern "system" fn(*const u16, u32, *mut u8) -> i32>(f)(path.as_ptr(), 0, data.as_mut_ptr()) };
    (ok != 0).then_some(data)
}

/// The file's attributes (`None` when it doesn't exist).
pub fn file_attributes(path: &WidePath) -> Option<u32> {
    attributes_ex(path).map(|d| u32::from_le_bytes([d[0], d[1], d[2], d[3]]))
}

/// (last-write time, size): changes when the file is saved.
pub fn file_stamp(path: &WidePath) -> Option<(u64, u64)> {
    let d = attributes_ex(path)?;
    let rd = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) as u64;
    Some((rd(20) | rd(24) << 32, rd(28) << 32 | rd(32)))
}

/// One region from `VirtualQuery`.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub base: usize,
    pub size: usize,
    pub committed: bool,
    pub protect: u32,
    /// MEM_PRIVATE 0x20000, MEM_MAPPED 0x40000, MEM_IMAGE 0x1000000.
    pub kind: u32,
}

impl Region {
    pub fn readable(&self) -> bool {
        self.committed && self.protect & 0x100 == 0 && self.protect & 0xEE != 0
    }
    pub fn writable(&self) -> bool {
        self.committed && self.protect & 0x100 == 0 && self.protect & 0xCC != 0
    }
}

/// The region holding `addr`.
pub fn query(addr: usize) -> Option<Region> {
    let f = win::VIRTUAL_QUERY.get();
    if f == 0 {
        return None;
    }
    // MEMORY_BASIC_INFORMATION (x64): BaseAddress, AllocationBase, AllocationProtect(+pad),
    // RegionSize, State, Protect, Type.
    let mut m = [0u8; 48];
    // SAFETY: VirtualQuery's documented signature.
    let n = unsafe { core::mem::transmute::<usize, extern "system" fn(usize, *mut u8, usize) -> usize>(f)(addr, m.as_mut_ptr(), m.len()) };
    if n == 0 {
        return None;
    }
    let u64_at = |o: usize| u64::from_le_bytes(m[o..o + 8].try_into().unwrap()) as usize;
    let u32_at = |o: usize| u32::from_le_bytes(m[o..o + 4].try_into().unwrap());
    Some(Region { base: u64_at(0), size: u64_at(24), committed: u32_at(32) == 0x1000, protect: u32_at(36), kind: u32_at(40) })
}

/// Whether the memory at `addr` can be read.
pub fn readable(addr: usize) -> bool {
    if crate::native::on() {
        // There a query goes through the process's whole memory map.
        return crate::os::read_memory(addr, &mut [0]);
    }
    query(addr).is_some_and(|q| q.readable())
}

/// Commits a read-write block exactly at `addr`.
pub fn alloc_at(addr: usize, size: usize) -> bool {
    let f = win::VIRTUAL_ALLOC.get();
    if f == 0 {
        return false;
    }
    // SAFETY: VirtualAlloc(addr, size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE).
    let p = unsafe { core::mem::transmute::<usize, extern "system" fn(usize, usize, u32, u32) -> usize>(f)(addr, size, 0x3000, 0x04) };
    p == addr
}
