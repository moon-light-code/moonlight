//! Linux underneath: system calls, the C library already in the process, and the Windows functions
//! the host lacks, built on them. Written from the Linux system call, ELF and glibc documentation.

use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};

const SYS_READ: usize = 0;
const SYS_WRITE: usize = 1;
const SYS_OPEN: usize = 2;
const SYS_CLOSE: usize = 3;
const SYS_MPROTECT: usize = 10;
const SYS_GETPID: usize = 39;
const SYS_READLINK: usize = 89;
const SYS_PIPE2: usize = 293;
const SYS_PROCESS_VM_READV: usize = 310;

unsafe fn syscall(n: usize, a: [usize; 6]) -> isize {
    let r: isize;
    core::arch::asm!(
        "syscall",
        inlateout("rax") n as isize => r,
        in("rdi") a[0], in("rsi") a[1], in("rdx") a[2], in("r10") a[3], in("r8") a[4], in("r9") a[5],
        lateout("rcx") _, lateout("r11") _,
        options(nostack)
    );
    r
}

pub(super) fn close(fd: i32) {
    // SAFETY: closes a descriptor we were given.
    unsafe { syscall(SYS_CLOSE, [fd as usize, 0, 0, 0, 0, 0]) };
}

pub(super) fn getpid() -> u32 {
    // SAFETY: no arguments, never fails.
    unsafe { syscall(SYS_GETPID, [0; 6]) as u32 }
}

// --- Memory map ----------------------------------------------------------------------------

pub(super) const READ: u32 = 4;
pub(super) const WRITE: u32 = 2;
pub(super) const EXEC: u32 = 1;

/// One line of `/proc/self/maps`.
pub(super) struct Map<'a> {
    pub start: usize,
    pub end: usize,
    /// READ | WRITE | EXEC.
    pub access: u32,
    pub offset: usize,
    pub path: &'a [u8],
}

fn hex(s: &[u8]) -> Option<usize> {
    if s.is_empty() {
        return None;
    }
    s.iter().try_fold(0usize, |v, &c| Some(v << 4 | (c as char).to_digit(16)? as usize))
}

/// `start-end rwxp offset dev inode   path`.
pub(super) fn parse_map(line: &[u8]) -> Option<Map<'_>> {
    let mut f = line.splitn(6, |&c| c == b' ');
    let range = f.next()?;
    let dash = range.iter().position(|&c| c == b'-')?;
    let perms = f.next()?;
    let offset = hex(f.next()?)?;
    let (_dev, _inode) = (f.next()?, f.next()?);
    let rest = f.next().unwrap_or_default();
    let path = &rest[rest.iter().position(|&c| c != b' ').unwrap_or(rest.len())..];
    let bit = |i: usize, c: u8, v: u32| if perms.get(i) == Some(&c) { v } else { 0 };
    Some(Map {
        start: hex(&range[..dash])?,
        end: hex(&range[dash + 1..])?,
        access: bit(0, b'r', READ) | bit(1, b'w', WRITE) | bit(2, b'x', EXEC),
        offset,
        path,
    })
}

/// Calls `f` with every mapping, in address order, until it returns false. No allocation.
pub(super) fn each_map(mut f: impl FnMut(&Map<'_>) -> bool) {
    let mut buf = [0u8; 8192];
    // SAFETY: a null-terminated path; reads go into our own buffer.
    unsafe {
        let fd = syscall(SYS_OPEN, [c"/proc/self/maps".as_ptr() as usize, 0x80000, 0, 0, 0, 0]);
        if fd < 0 {
            return;
        }
        let mut n = 0usize;
        'all: loop {
            let got = syscall(SYS_READ, [fd as usize, buf.as_mut_ptr().add(n) as usize, buf.len() - n, 0, 0, 0]);
            if got <= 0 {
                break;
            }
            n += got as usize;
            let mut at = 0;
            while let Some(len) = buf[at..n].iter().position(|&c| c == b'\n') {
                if parse_map(&buf[at..at + len]).is_some_and(|m| !f(&m)) {
                    break 'all;
                }
                at += len + 1;
            }
            // A line longer than the buffer (a path can't be): dropped.
            if at == 0 && n == buf.len() {
                n = 0;
                continue;
            }
            buf.copy_within(at..n, 0);
            n -= at;
        }
        close(fd as i32);
    }
}

/// The path of the host's own program, into `buf`.
pub(super) fn exe_path(buf: &mut [u8]) -> &[u8] {
    // SAFETY: a null-terminated path; the result goes into `buf`.
    let n = unsafe { syscall(SYS_READLINK, [c"/proc/self/exe".as_ptr() as usize, buf.as_mut_ptr() as usize, buf.len(), 0, 0, 0]) };
    &buf[..n.clamp(0, buf.len() as isize) as usize]
}

/// Copies memory of this process; false (not a fault) where nothing is mapped.
pub(super) fn read_memory(at: usize, out: &mut [u8]) -> bool {
    read_process(at, out) || read_through_pipe(at, out)
}

fn read_process(at: usize, out: &mut [u8]) -> bool {
    let local = [out.as_mut_ptr() as usize, out.len()];
    let remote = [at, out.len()];
    // SAFETY: process_vm_readv of this process into our own buffer.
    let n = unsafe { syscall(SYS_PROCESS_VM_READV, [getpid() as usize, local.as_ptr() as usize, 1, remote.as_ptr() as usize, 1, 0]) };
    n == out.len() as isize
}

/// The pipe of [`read_through_pipe`]: its two ends, (-1, -1) before the first use.
static PIPE: crate::lock::Lock<[i32; 2]> = crate::lock::Lock::new([-1, -1]);

/// The same for memory a driver mapped, which process_vm_readv refuses: PengVIn has game memory in
/// the graphics driver's mappings. The kernel copies it into a pipe as any program's data, and
/// says so instead of faulting when it isn't there.
fn read_through_pipe(at: usize, out: &mut [u8]) -> bool {
    const O_NONBLOCK_CLOEXEC: usize = 0x80800;
    // What always fits an empty pipe, and goes in whole.
    const CHUNK: usize = 4096;
    let mut pipe = PIPE.lock();
    // SAFETY: system calls on our own pipe and buffers.
    unsafe {
        if pipe[0] < 0 && syscall(SYS_PIPE2, [pipe.as_mut_ptr() as usize, O_NONBLOCK_CLOEXEC, 0, 0, 0, 0]) != 0 {
            return false;
        }
        let mut ok = true;
        for (i, part) in out.chunks_mut(CHUNK).enumerate() {
            let put = syscall(SYS_WRITE, [pipe[1] as usize, at + i * CHUNK, part.len(), 0, 0, 0]);
            // A part before a hole may have gone in: taken out again, so the pipe stays empty.
            if put > 0 {
                ok &= syscall(SYS_READ, [pipe[0] as usize, part.as_mut_ptr() as usize, put as usize, 0, 0, 0]) == put;
            }
            if !ok || put != part.len() as isize {
                return false;
            }
        }
    }
    true
}

// --- The C library ---------------------------------------------------------------------------

static MALLOC: AtomicUsize = AtomicUsize::new(0);
static REALLOC: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);
static DLOPEN: AtomicUsize = AtomicUsize::new(0);
static DLSYM: AtomicUsize = AtomicUsize::new(0);

/// Finds the C library in the process and the functions used from it.
pub(super) fn init() -> bool {
    let mut base = 0;
    each_map(|m| {
        if m.offset == 0 && m.path.ends_with(b"/libc.so.6") {
            base = m.start;
        }
        base == 0
    });
    if base == 0 {
        return false;
    }
    let all = [("malloc", &MALLOC), ("realloc", &REALLOC), ("free", &FREE), ("dlopen", &DLOPEN), ("dlsym", &DLSYM)];
    for (name, at) in all {
        // SAFETY: the C library's image, mapped and relocated.
        at.store(unsafe { elf_symbol(base, name.as_bytes()) }, Ordering::Relaxed);
    }
    all.iter().all(|(_, a)| a.load(Ordering::Relaxed) != 0)
}

unsafe fn rd<T: Copy>(at: usize) -> T {
    (at as *const T).read_unaligned()
}

/// The address of the exported symbol `name` of the ELF image at `base`, through its GNU hash
/// table; 0 for none.
unsafe fn elf_symbol(base: usize, name: &[u8]) -> usize {
    const PT_DYNAMIC: u32 = 2;
    const DT_STRTAB: i64 = 5;
    const DT_SYMTAB: i64 = 6;
    const DT_GNU_HASH: i64 = 0x6FFF_FEF5;
    if rd::<u32>(base) != 0x464C_457F {
        return 0;
    }
    let (phoff, phentsize, phnum) = (rd::<u64>(base + 0x20) as usize, rd::<u16>(base + 0x36) as usize, rd::<u16>(base + 0x38) as usize);
    let Some(dynamic) = (0..phnum).map(|i| base + phoff + i * phentsize).find(|&p| rd::<u32>(p) == PT_DYNAMIC).map(|p| base + rd::<u64>(p + 0x10) as usize) else {
        return 0;
    };
    let (mut strtab, mut symtab, mut hash) = (0usize, 0usize, 0usize);
    let mut d = dynamic;
    loop {
        let (tag, val) = (rd::<i64>(d), rd::<u64>(d + 8) as usize);
        // The loader writes addresses over the offsets in place (on x86-64).
        let val = if val < base { base + val } else { val };
        match tag {
            0 => break,
            DT_STRTAB => strtab = val,
            DT_SYMTAB => symtab = val,
            DT_GNU_HASH => hash = val,
            _ => {}
        }
        d += 16;
    }
    if strtab == 0 || symtab == 0 || hash == 0 {
        return 0;
    }
    let h = gnu_hash(name);
    let (buckets, first, bloom) = (rd::<u32>(hash), rd::<u32>(hash + 4), rd::<u32>(hash + 8));
    if buckets == 0 {
        return 0;
    }
    let bucket = hash + 16 + 8 * bloom as usize;
    let chain = bucket + 4 * buckets as usize;
    let mut i = rd::<u32>(bucket + 4 * (h % buckets) as usize);
    if i < first {
        return 0;
    }
    loop {
        let c = rd::<u32>(chain + 4 * (i - first) as usize);
        let sym = symtab + 24 * i as usize;
        // st_shndx 0: undefined here.
        if c | 1 == h | 1 && rd::<u16>(sym + 6) != 0 {
            let s = strtab + rd::<u32>(sym) as usize;
            if name.iter().enumerate().all(|(k, &b)| rd::<u8>(s + k) == b) && rd::<u8>(s + name.len()) == 0 {
                return base + rd::<u64>(sym + 8) as usize;
            }
        }
        if c & 1 != 0 {
            return 0;
        }
        i += 1;
    }
}

fn gnu_hash(name: &[u8]) -> u32 {
    name.iter().fold(5381, |h: u32, &b| h.wrapping_mul(33).wrapping_add(u32::from(b)))
}

/// A shared library and its functions.
#[derive(Clone, Copy)]
pub(super) struct Library(usize);

impl Library {
    /// `dlopen(name, RTLD_NOW)`; with `loaded_only`, only a library that is in the process already.
    pub fn open(name: &core::ffi::CStr, loaded_only: bool) -> Option<Library> {
        const RTLD_NOW: i32 = 2;
        const RTLD_NOLOAD: i32 = 4;
        let f = DLOPEN.load(Ordering::Relaxed);
        if f == 0 {
            return None;
        }
        // SAFETY: dlopen's documented signature.
        let h = unsafe { core::mem::transmute::<usize, unsafe extern "sysv64" fn(*const i8, i32) -> usize>(f)(name.as_ptr().cast(), RTLD_NOW | if loaded_only { RTLD_NOLOAD } else { 0 }) };
        (h != 0).then_some(Library(h))
    }

    /// The address of `name`; 0 for none.
    pub fn get(&self, name: &core::ffi::CStr) -> usize {
        let f = DLSYM.load(Ordering::Relaxed);
        // SAFETY: dlsym's documented signature; a live handle.
        unsafe { core::mem::transmute::<usize, unsafe extern "sysv64" fn(usize, *const i8) -> usize>(f)(self.0, name.as_ptr().cast()) }
    }
}

// --- The Windows functions the host lacks -------------------------------------------------------

/// Our version of the Windows function `name`; 0 for none.
pub(super) fn function(name: &str) -> usize {
    match name {
        "VirtualProtect" => virtual_protect as *const () as usize,
        "VirtualQuery" => virtual_query as *const () as usize,
        "FlushInstructionCache" => flush_instruction_cache as *const () as usize,
        "GetProcessHeap" => get_process_heap as *const () as usize,
        "HeapAlloc" => heap_alloc as *const () as usize,
        "HeapFree" => heap_free as *const () as usize,
        "HeapReAlloc" => heap_realloc as *const () as usize,
        "ReadProcessMemory" => read_process_memory as *const () as usize,
        _ => 0,
    }
}

const PAGE: usize = 4096;

/// PAGE_* for READ | WRITE | EXEC.
fn page_protection(access: u32) -> u32 {
    match (access & EXEC != 0, access & WRITE != 0, access & READ != 0) {
        (false, false, false) => 0x01,
        (false, false, true) => 0x02,
        (false, true, _) => 0x04,
        (true, false, false) => 0x10,
        (true, false, true) => 0x20,
        (true, true, _) => 0x40,
    }
}

/// `mprotect`'s PROT_* for PAGE_*.
fn prot(page: u32) -> Option<usize> {
    Some(match page & 0xFF {
        0x01 => 0,
        0x02 => 1,
        0x04 | 0x08 => 3,
        0x10 => 4,
        0x20 => 5,
        0x40 | 0x80 => 7,
        _ => return None,
    })
}

/// What the game image's section holding `at` asks for (its header; None outside the image). The
/// map has the answer too, but takes milliseconds to read in a running game, and the hooks go in
/// one by one.
fn section_access(at: usize) -> Option<u32> {
    let base = crate::hooks::game_base();
    if base == 0 || at < base || at >= base + crate::hooks::game_size() {
        return None;
    }
    let rva = (at - base) as u32;
    // SAFETY: the mapped image's PE header and section table.
    unsafe {
        let nt = base + rd::<u32>(base + 0x3C) as usize;
        let count = rd::<u16>(nt + 6) as usize;
        let first = nt + 0x18 + rd::<u16>(nt + 0x14) as usize;
        (0..count.min(96)).map(|i| first + 40 * i).find(|&s| (rd::<u32>(s + 12)..rd::<u32>(s + 12).saturating_add(rd::<u32>(s + 8))).contains(&rva)).map(|s| {
            let c = rd::<u32>(s + 36);
            ((c >> 29 & 1) * EXEC) | ((c >> 30 & 1) * READ) | ((c >> 31 & 1) * WRITE)
        })
    }
}

fn map_at(at: usize) -> Option<(usize, usize, u32)> {
    let mut found = None;
    each_map(|m| {
        if at < m.end {
            found = Some((m.start, m.end, m.access));
        }
        at >= m.end
    });
    found
}

extern "system" fn virtual_protect(at: usize, size: usize, page: u32, old: *mut u32) -> i32 {
    let Some(prot) = prot(page) else { return 0 };
    if size == 0 || old.is_null() {
        return 0;
    }
    let was = match section_access(at).or_else(|| map_at(at).filter(|m| m.0 <= at).map(|m| m.2)) {
        Some(a) => page_protection(a),
        None => return 0,
    };
    let from = at & !(PAGE - 1);
    let to = (at + size + PAGE - 1) & !(PAGE - 1);
    // SAFETY: mapped pages, as the caller asks; `old` is the caller's.
    unsafe {
        if syscall(SYS_MPROTECT, [from, to - from, prot, 0, 0, 0]) != 0 {
            return 0;
        }
        old.write(was);
    }
    1
}

/// MEMORY_BASIC_INFORMATION of the mapping at `at`, or of the gap there.
extern "system" fn virtual_query(at: usize, out: *mut [u8; 48], len: usize) -> usize {
    if out.is_null() || len < 48 || at >> 47 != 0 {
        return 0;
    }
    let at = at & !(PAGE - 1);
    let (mut m, put) = ([0u8; 48], |m: &mut [u8; 48], o: usize, b: &[u8]| m[o..o + b.len()].copy_from_slice(b));
    put(&mut m, 0, &at.to_le_bytes());
    let end = match map_at(at) {
        Some((start, end, access)) if start <= at => {
            put(&mut m, 8, &start.to_le_bytes());
            put(&mut m, 32, &0x1000u32.to_le_bytes()); // MEM_COMMIT
            put(&mut m, 36, &page_protection(access).to_le_bytes());
            put(&mut m, 40, &0x2_0000u32.to_le_bytes()); // MEM_PRIVATE
            end
        }
        next => {
            put(&mut m, 32, &0x1_0000u32.to_le_bytes()); // MEM_FREE
            put(&mut m, 36, &1u32.to_le_bytes());
            next.map_or(1 << 47, |n| n.0)
        }
    };
    put(&mut m, 24, &(end - at).to_le_bytes());
    // SAFETY: room for 48 bytes (checked).
    unsafe { out.write_unaligned(m) };
    48
}

/// x86 keeps code and data caches coherent.
extern "system" fn flush_instruction_cache(_process: usize, _at: usize, _size: usize) -> i32 {
    1
}

extern "system" fn get_process_heap() -> usize {
    1
}

extern "system" fn heap_alloc(_heap: usize, _flags: u32, size: usize) -> *mut c_void {
    // SAFETY: malloc, found in init (win::report refuses to start without it).
    unsafe { core::mem::transmute::<usize, unsafe extern "sysv64" fn(usize) -> *mut c_void>(MALLOC.load(Ordering::Relaxed))(size) }
}

extern "system" fn heap_free(_heap: usize, _flags: u32, at: *mut c_void) -> i32 {
    // SAFETY: as above; a block of heap_alloc's.
    unsafe { core::mem::transmute::<usize, unsafe extern "sysv64" fn(*mut c_void)>(FREE.load(Ordering::Relaxed))(at) };
    1
}

extern "system" fn heap_realloc(_heap: usize, _flags: u32, at: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: as above.
    unsafe { core::mem::transmute::<usize, unsafe extern "sysv64" fn(*mut c_void, usize) -> *mut c_void>(REALLOC.load(Ordering::Relaxed))(at, size) }
}

extern "system" fn read_process_memory(_process: isize, at: usize, out: *mut u8, len: usize, done: *mut usize) -> i32 {
    // SAFETY: the caller's buffer of `len` bytes.
    let ok = !out.is_null() && read_memory(at, unsafe { core::slice::from_raw_parts_mut(out, len) });
    if !done.is_null() {
        // SAFETY: the caller's.
        unsafe { done.write(if ok { len } else { 0 }) };
    }
    i32::from(ok)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn map_lines() {
        let m = parse_map(b"7f12a000-7f12b000 r-xp 00001000 fd:01 1234                       /usr/lib/a b.so").unwrap();
        assert_eq!((m.start, m.end, m.access, m.offset, m.path), (0x7f12a000, 0x7f12b000, READ | EXEC, 0x1000, &b"/usr/lib/a b.so"[..]));
        assert_eq!(parse_map(b"00400000-00401000 rw-p 00000000 00:00 0 ").unwrap().path, b"");
        assert!(parse_map(b"nonsense").is_none());
    }

    #[test]
    fn finds_the_c_library_and_its_functions() {
        assert!(init());
        let p = heap_alloc(1, 0, 100) as *mut u8;
        assert!(!p.is_null() && p as usize % 16 == 0);
        // SAFETY: our own block.
        unsafe { p.write(7) };
        let p = heap_realloc(1, 0, p.cast(), 100_000) as *mut u8;
        // SAFETY: as above.
        assert_eq!(unsafe { p.read() }, 7);
        heap_free(1, 0, p.cast());
        let libc = Library::open(c"libc.so.6", true).unwrap();
        // SAFETY: getpid takes nothing.
        let pid = unsafe { core::mem::transmute::<usize, unsafe extern "sysv64" fn() -> i32>(libc.get(c"getpid"))() };
        assert_eq!(pid as u32, std::process::id());
        assert_eq!(libc.get(c"no_such_function_here"), 0);
        assert!(Library::open(c"libno-such-library.so.9", false).is_none());
    }

    #[test]
    fn protection_changes_and_reads_back() {
        assert!(init());
        let layout = std::alloc::Layout::from_size_align(PAGE, PAGE).unwrap();
        // SAFETY: a page of our own, put back to read-write before it is freed.
        unsafe {
            let p = std::alloc::alloc_zeroed(layout) as usize;
            let mut old = 0;
            assert_eq!(virtual_protect(p + 8, 8, 0x02, &mut old), 1);
            assert_eq!(old, 0x04);
            let mut m = [0u8; 48];
            assert_eq!(virtual_query(p + 100, &mut m, 48), 48);
            assert_eq!(usize::from_le_bytes(m[..8].try_into().unwrap()), p);
            assert_eq!((m[32..36].as_ref(), m[36]), (0x1000u32.to_le_bytes().as_ref(), 0x02));
            assert_eq!(virtual_protect(p, 1, old, &mut old), 1);
            assert_eq!(old, 0x02);
            assert_eq!(virtual_protect(p, 1, 0x1234, &mut old), 0);
            std::alloc::dealloc(p as *mut u8, layout);
        }
    }

    #[test]
    fn unmapped_memory_reads_as_an_error() {
        let there = [1u8, 2, 3, 4];
        let mut out = [0u8; 4];
        assert!(read_memory(there.as_ptr() as usize, &mut out));
        assert_eq!(out, there);
        assert!(!read_memory(0x10, &mut out));
        let mut m = [0u8; 48];
        assert_eq!(virtual_query(0x1000, &mut m, 48), 48);
        assert_eq!(m[32..36], 0x1_0000u32.to_le_bytes());
    }

    #[test]
    fn pipe_reads_stop_at_a_hole() {
        let data: std::vec::Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
        let mut out = std::vec![0u8; data.len()];
        assert!(read_through_pipe(data.as_ptr() as usize, &mut out));
        assert_eq!(out, data);
        // The last bytes of a mapping with nothing behind it.
        let (mut last, mut edge) = (0, 0);
        each_map(|m| {
            if last != 0 && m.start > last {
                edge = last;
            }
            last = if m.access & READ != 0 && !m.path.starts_with(b"[v") { m.end } else { 0 };
            edge == 0
        });
        assert!(edge != 0);
        assert!(!read_through_pipe(edge - 8, &mut out[..64]));
        // Nothing of it is left for the next read.
        assert!(read_through_pipe(data.as_ptr() as usize, &mut out[..16]));
        assert_eq!(out[..16], data[..16]);
    }
}
