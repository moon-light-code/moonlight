//! Windows functions, found at run time (the runtime has no import table of its own):
//! - the game's own imports, read from its import table (bound by the loader before the entry
//!   runs). Under a host these may be the host's versions: `GetModuleFileNameW` there names
//!   the game, not the host's exe.
//! - functions the game doesn't import (`VirtualProtect`, ...), from the loaded system modules,
//!   found through the PEB's module list and their export tables;
//! - on a native host (PengVIn: no module list), through the game's imported `GetProcAddress`
//!   instead ([`crate::native`]).
//!
//! Layouts from Microsoft's PE format and PEB / LDR documentation.

use core::sync::atomic::{AtomicUsize, Ordering};

/// One function: its name and the address found for it (0 = not found).
pub struct Func {
    pub name: &'static str,
    addr: AtomicUsize,
}

impl Func {
    const fn new(name: &'static str) -> Self {
        Func { name, addr: AtomicUsize::new(0) }
    }
    pub fn get(&self) -> usize {
        self.addr.load(Ordering::Relaxed)
    }
}

// Files: the system's own (kernel32 / kernelbase), else the game's imports. A host's versions may
// answer with console paths or not write at all (community larp 1.2.1: no log, settings unread).
pub static CREATE_FILE_W: Func = Func::new("CreateFileW");
pub static WRITE_FILE: Func = Func::new("WriteFile");
pub static READ_FILE: Func = Func::new("ReadFile");
pub static CLOSE_HANDLE: Func = Func::new("CloseHandle");
pub static GET_FILE_SIZE_EX: Func = Func::new("GetFileSizeEx");
pub static GET_FILE_ATTRIBUTES_EX_W: Func = Func::new("GetFileAttributesExW");
// From the game's imports.
pub static GET_MODULE_FILE_NAME_W: Func = Func::new("GetModuleFileNameW");
pub static GET_TICK_COUNT64: Func = Func::new("GetTickCount64");
pub static QUERY_PERFORMANCE_COUNTER: Func = Func::new("QueryPerformanceCounter");
pub static QUERY_PERFORMANCE_FREQUENCY: Func = Func::new("QueryPerformanceFrequency");
pub static GET_CURRENT_THREAD_ID: Func = Func::new("GetCurrentThreadId");
pub static GET_CURRENT_PROCESS: Func = Func::new("GetCurrentProcess");
pub static VIRTUAL_ALLOC: Func = Func::new("VirtualAlloc");
pub static OUTPUT_DEBUG_STRING_A: Func = Func::new("OutputDebugStringA");
// From the system modules.
pub static VIRTUAL_PROTECT: Func = Func::new("VirtualProtect");
pub static VIRTUAL_QUERY: Func = Func::new("VirtualQuery");
pub static FLUSH_INSTRUCTION_CACHE: Func = Func::new("FlushInstructionCache");
pub static GET_PROCESS_HEAP: Func = Func::new("GetProcessHeap");
pub static HEAP_ALLOC: Func = Func::new("HeapAlloc");
pub static HEAP_FREE: Func = Func::new("HeapFree");
pub static HEAP_REALLOC: Func = Func::new("HeapReAlloc");

static FILES: [&Func; 6] = [&CREATE_FILE_W, &WRITE_FILE, &READ_FILE, &CLOSE_HANDLE, &GET_FILE_SIZE_EX, &GET_FILE_ATTRIBUTES_EX_W];
/// The game's imported versions of [`FILES`] (for [`use_game_files`]).
static GAME_FILES: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
static FROM_GAME: [&Func; 8] = [
    &GET_MODULE_FILE_NAME_W,
    &GET_TICK_COUNT64,
    &QUERY_PERFORMANCE_COUNTER,
    &QUERY_PERFORMANCE_FREQUENCY,
    &GET_CURRENT_THREAD_ID,
    &GET_CURRENT_PROCESS,
    &VIRTUAL_ALLOC,
    &OUTPUT_DEBUG_STRING_A,
];
static FROM_SYSTEM: [&Func; 7] = [&VIRTUAL_PROTECT, &VIRTUAL_QUERY, &FLUSH_INSTRUCTION_CACHE, &GET_PROCESS_HEAP, &HEAP_ALLOC, &HEAP_FREE, &HEAP_REALLOC];
/// System modules searched, in order (kernelbase holds the real code; kernel32 may forward).
const SYSTEM_MODULES: [&str; 3] = ["kernelbase.dll", "kernel32.dll", "ntdll.dll"];

/// A system function looked up on first use and kept (user32 may load after start-up, so a miss
/// is retried on later calls; a native host's answer is kept either way).
pub struct Lazy {
    module: &'static str,
    name: &'static str,
    addr: AtomicUsize,
}

impl Lazy {
    pub const fn new(module: &'static str, name: &'static str) -> Self {
        Lazy { module, name, addr: AtomicUsize::new(0) }
    }
    pub fn get(&self) -> usize {
        const NONE: usize = usize::MAX;
        let a = self.addr.load(Ordering::Relaxed);
        if a != 0 {
            return if a == NONE { 0 } else { a };
        }
        if crate::native::on() {
            let a = crate::native::function(self.module, self.name);
            self.addr.store(if a == 0 { NONE } else { a }, Ordering::Relaxed);
            return a;
        }
        // SAFETY: walks the loader's module list and a loaded module's export table.
        let a = unsafe {
            let b = module(self.module);
            if b == 0 { 0 } else { exported(b, self.name) }
        };
        let a = if a == 0 && self.module == "kernel32.dll" {
            // SAFETY: as above.
            unsafe {
                let b = module("kernelbase.dll");
                if b == 0 { 0 } else { exported(b, self.name) }
            }
        } else {
            a
        };
        self.addr.store(a, Ordering::Relaxed);
        a
    }
}

unsafe fn rd<T: Copy>(at: usize) -> T {
    (at as *const T).read_unaligned()
}

unsafe fn cstr_eq(at: usize, name: &str) -> bool {
    let b = name.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if rd::<u8>(at + i) != c {
            return false;
        }
    }
    rd::<u8>(at + b.len()) == 0
}

/// The optional header's data directory `index`: (rva, size).
unsafe fn data_dir(base: usize, index: usize) -> (usize, usize) {
    let nt = base + rd::<u32>(base + 0x3C) as usize;
    let dir = nt + 0x18 + 0x70 + 8 * index;
    (rd::<u32>(dir) as usize, rd::<u32>(dir + 4) as usize)
}

/// The game's import directory (rva, size) as the original exe had it (truekeys-patch records it in
/// the runtime): a host may point the mapped image's header at an empty table and bind the imports
/// itself, and the descriptors are still where the original header said.
static IMPORT_DIR: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// The bound address of `name` in the import address table of the image at `base`.
unsafe fn imported(base: usize, name: &str) -> usize {
    let saved = (IMPORT_DIR[0].load(Ordering::Relaxed), IMPORT_DIR[1].load(Ordering::Relaxed));
    let (rva, size) = if saved.0 != 0 { saved } else { data_dir(base, 1) };
    if rva == 0 || size == 0 {
        return 0;
    }
    let mut desc = base + rva;
    loop {
        let (lookup, dll_name, iat) = (rd::<u32>(desc), rd::<u32>(desc + 12), rd::<u32>(desc + 16));
        if dll_name == 0 {
            return 0;
        }
        let names = if lookup != 0 { lookup } else { iat } as usize;
        let mut i = 0;
        loop {
            let entry = rd::<u64>(base + names + 8 * i);
            if entry == 0 {
                break;
            }
            // By name (not by ordinal): a hint word, then the name.
            if entry >> 63 == 0 && cstr_eq(base + (entry as usize & 0x7FFF_FFFF) + 2, name) {
                return rd::<usize>(base + iat as usize + 8 * i);
            }
            i += 1;
        }
        desc += 20;
    }
}

/// The base of the loaded module `name` (case-insensitive), from the PEB's load-order list.
pub unsafe fn module(name: &str) -> usize {
    let peb: usize;
    core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags));
    if peb == 0 {
        return 0;
    }
    let ldr = rd::<usize>(peb + 0x18);
    if ldr == 0 {
        return 0;
    }
    let head = ldr + 0x10;
    let mut link = rd::<usize>(head);
    let mut guard = 0;
    while link != head && link != 0 && guard < 512 {
        // LDR_DATA_TABLE_ENTRY: InLoadOrderLinks at 0, DllBase at 0x30, BaseDllName at 0x58.
        let dll_base = rd::<usize>(link + 0x30);
        let len = rd::<u16>(link + 0x58) as usize / 2;
        let buf = rd::<usize>(link + 0x60);
        if buf != 0 && len == name.len() {
            let same = name.bytes().enumerate().all(|(i, c)| {
                let w = rd::<u16>(buf + 2 * i);
                w < 0x80 && (w as u8).eq_ignore_ascii_case(&c)
            });
            if same {
                return dll_base;
            }
        }
        link = rd::<usize>(link);
        guard += 1;
    }
    0
}

/// Calls `f` with the full path of every loaded module (load order), up to 512.
pub unsafe fn each_module_path(mut f: impl FnMut(&[u16])) {
    let peb: usize;
    core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags));
    if peb == 0 {
        return;
    }
    let ldr = rd::<usize>(peb + 0x18);
    if ldr == 0 {
        return;
    }
    let head = ldr + 0x10;
    let mut link = rd::<usize>(head);
    let mut guard = 0;
    while link != head && link != 0 && guard < 512 {
        // FullDllName (UNICODE_STRING) at 0x48: length in bytes, then the buffer at 0x50.
        let len = rd::<u16>(link + 0x48) as usize / 2;
        let buf = rd::<usize>(link + 0x50);
        if buf != 0 && len != 0 {
            f(core::slice::from_raw_parts(buf as *const u16, len));
        }
        link = rd::<usize>(link);
        guard += 1;
    }
}

/// The address of export `name` of the module at `base`, following forwarders ("ntdll.RtlX":
/// Wine's kernel32 / kernelbase forward the heap functions to ntdll); 0 for none.
pub unsafe fn exported(base: usize, name: &str) -> usize {
    exported_depth(base, name.as_bytes(), 0)
}

unsafe fn exported_depth(base: usize, name: &[u8], depth: u32) -> usize {
    let (rva, size) = data_dir(base, 0);
    if rva == 0 {
        return 0;
    }
    let dir = base + rva;
    let (n, funcs, names, ords) = (
        rd::<u32>(dir + 0x18) as usize,
        rd::<u32>(dir + 0x1C) as usize,
        rd::<u32>(dir + 0x20) as usize,
        rd::<u32>(dir + 0x24) as usize,
    );
    for i in 0..n {
        if cstr_bytes_eq(base + rd::<u32>(base + names + 4 * i) as usize, name) {
            let ord = rd::<u16>(base + ords + 2 * i) as usize;
            let f = rd::<u32>(base + funcs + 4 * ord) as usize;
            // An address inside the export directory is a forwarder string ("dll.function").
            if f >= rva && f < rva + size {
                return if depth < 4 { forwarded(base + f, depth) } else { 0 };
            }
            return base + f;
        }
    }
    0
}

/// Resolves the forwarder string at `at` ("module.function"; by-ordinal forwarders unsupported).
unsafe fn forwarded(at: usize, depth: u32) -> usize {
    let mut s = [0u8; 128];
    let mut len = 0;
    while len < s.len() {
        let c = rd::<u8>(at + len);
        if c == 0 {
            break;
        }
        s[len] = c;
        len += 1;
    }
    let s = &s[..len];
    let Some(dot) = s.iter().rposition(|&c| c == b'.') else { return 0 };
    let (dll, func) = (&s[..dot], &s[dot + 1..]);
    if func.first() == Some(&b'#') {
        return 0;
    }
    let mut m = [0u8; 132];
    m[..dll.len()].copy_from_slice(dll);
    m[dll.len()..dll.len() + 4].copy_from_slice(b".dll");
    let Ok(mname) = core::str::from_utf8(&m[..dll.len() + 4]) else { return 0 };
    let b = module(mname);
    if b == 0 {
        return 0;
    }
    exported_depth(b, func, depth + 1)
}

unsafe fn cstr_bytes_eq(at: usize, b: &[u8]) -> bool {
    for (i, &c) in b.iter().enumerate() {
        if rd::<u8>(at + i) != c {
            return false;
        }
    }
    rd::<u8>(at + b.len()) == 0
}

/// Finds every function. Safety: `image_base` is the mapped game image with its imports bound;
/// `import_dir` is the original header's import directory (0, 0 = read the mapped header).
pub unsafe fn init(image_base: usize, import_dir: (u32, u32)) {
    IMPORT_DIR[0].store(import_dir.0 as usize, Ordering::Relaxed);
    IMPORT_DIR[1].store(import_dir.1 as usize, Ordering::Relaxed);
    if crate::native::detect() {
        crate::native::init(imported(image_base, "GetModuleHandleW"), imported(image_base, "GetProcAddress"));
    }
    for f in FROM_GAME {
        f.addr.store(imported(image_base, f.name), Ordering::Relaxed);
    }
    for f in FROM_SYSTEM {
        f.addr.store(system(f.name), Ordering::Relaxed);
    }
    for (f, g) in FILES.iter().zip(GAME_FILES.iter()) {
        let game = imported(image_base, f.name);
        g.store(game, Ordering::Relaxed);
        let sys = system(f.name);
        f.addr.store(if sys != 0 { sys } else { game }, Ordering::Relaxed);
    }
}

unsafe fn system(name: &str) -> usize {
    if crate::native::on() {
        return crate::native::function("kernel32.dll", name);
    }
    SYSTEM_MODULES.iter().map(|m| module(m)).filter(|&b| b != 0).map(|b| exported(b, name)).find(|&a| a != 0).unwrap_or(0)
}

/// The game's imported file functions instead of the system's (for a host whose game folder only
/// its own versions reach). False when the game imports none of them.
pub fn use_game_files() -> bool {
    if GAME_FILES.iter().any(|g| g.load(Ordering::Relaxed) == 0) {
        return false;
    }
    for (f, g) in FILES.iter().zip(GAME_FILES.iter()) {
        f.addr.store(g.load(Ordering::Relaxed), Ordering::Relaxed);
    }
    true
}

/// The game's imported `GetFileAttributesExW` (0 = not imported).
pub fn game_file_attributes() -> usize {
    GAME_FILES[5].load(Ordering::Relaxed)
}

/// Logs which functions were not found; true when all were.
pub fn report() -> bool {
    let all = || FROM_GAME.iter().chain(FROM_SYSTEM.iter()).chain(FILES.iter());
    let missing: usize = all().filter(|f| f.get() == 0).count();
    if missing == 0 {
        crate::log::line(format_args!("windows: all {} functions found", FROM_GAME.len() + FROM_SYSTEM.len() + FILES.len()));
    } else {
        for f in all().filter(|f| f.get() == 0) {
            crate::log::line(format_args!("windows: {} not found", f.name));
        }
    }
    missing == 0
}

/// Milliseconds since boot (0 if the clock wasn't found).
pub fn now_ms() -> u64 {
    let f = GET_TICK_COUNT64.get();
    if f == 0 {
        return 0;
    }
    // SAFETY: GetTickCount64's documented signature.
    unsafe { core::mem::transmute::<usize, extern "system" fn() -> u64>(f)() }
}
