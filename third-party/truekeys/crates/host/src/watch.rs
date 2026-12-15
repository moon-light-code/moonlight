//! Debugging aids for finding where the game writes something: a background thread, and hardware
//! write watchpoints (the CPU's debug registers, on every thread of the process) with a vectored
//! exception handler that notes the code address of each write. Off unless asked for.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use crate::win::Lazy;

static CREATE_THREAD: Lazy = Lazy::new("kernel32.dll", "CreateThread");
static ADD_VEH: Lazy = Lazy::new("kernel32.dll", "AddVectoredExceptionHandler");
static SNAPSHOT: Lazy = Lazy::new("kernel32.dll", "CreateToolhelp32Snapshot");
static THREAD_FIRST: Lazy = Lazy::new("kernel32.dll", "Thread32First");
static THREAD_NEXT: Lazy = Lazy::new("kernel32.dll", "Thread32Next");
static OPEN_THREAD: Lazy = Lazy::new("kernel32.dll", "OpenThread");
static SUSPEND: Lazy = Lazy::new("kernel32.dll", "SuspendThread");
static RESUME: Lazy = Lazy::new("kernel32.dll", "ResumeThread");
static GET_CONTEXT: Lazy = Lazy::new("kernel32.dll", "GetThreadContext");
static SET_CONTEXT: Lazy = Lazy::new("kernel32.dll", "SetThreadContext");
static CLOSE: Lazy = Lazy::new("kernel32.dll", "CloseHandle");
static PROCESS_ID: Lazy = Lazy::new("kernel32.dll", "GetCurrentProcessId");
static THREAD_ID: Lazy = Lazy::new("kernel32.dll", "GetCurrentThreadId");

/// Runs `f(arg)` on a new thread. False if it couldn't be started.
pub fn spawn(f: unsafe extern "system" fn(usize) -> u32, arg: usize) -> bool {
    let ct = CREATE_THREAD.get();
    if ct == 0 {
        return false;
    }
    // SAFETY: CreateThread's documented signature.
    let h = unsafe { core::mem::transmute::<usize, extern "system" fn(usize, usize, usize, usize, u32, *mut u32) -> usize>(ct)(0, 0, f as usize, arg, 0, core::ptr::null_mut()) };
    if h != 0 {
        close(h);
    }
    h != 0
}

fn close(h: usize) {
    let c = CLOSE.get();
    if c != 0 && h != 0 {
        // SAFETY: CloseHandle on a handle we opened.
        unsafe { core::mem::transmute::<usize, extern "system" fn(usize) -> i32>(c)(h) };
    }
}

/// The watched addresses (0: slot unused) and the hits: (code address, watched slot) ring.
pub static TARGETS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
pub static HITS: AtomicU32 = AtomicU32::new(0);
pub static RING: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];
static HANDLER: AtomicBool = AtomicBool::new(false);

#[repr(C, align(16))]
struct Context([u8; 0x4D0]);
const CONTEXT_DEBUG_REGISTERS: u32 = 0x0010_0010;
const DR0: usize = 0x48;
const DR6: usize = 0x68;
const DR7: usize = 0x70;
const RIP: usize = 0xF8;

unsafe extern "system" fn on_exception(info: *const usize) -> i32 {
    // EXCEPTION_POINTERS: record, context. STATUS_SINGLE_STEP from a debug register: Dr6 bits 0-3.
    let record = *info as *const u32;
    let ctx = *info.add(1) as *mut u8;
    if record.is_null() || ctx.is_null() || record.read() != 0x8000_0004 {
        return 0;
    }
    let dr6 = ctx.add(DR6).cast::<u64>().read_unaligned();
    if dr6 & 0x3 == 0 {
        return 0;
    }
    let rip = ctx.add(RIP).cast::<u64>().read_unaligned() as usize;
    let n = HITS.fetch_add(1, Ordering::Relaxed) as usize;
    RING[n % RING.len()].store(rip & !1 | usize::from(dr6 & 2 != 0), Ordering::Relaxed);
    ctx.add(DR6).cast::<u64>().write_unaligned(0);
    -1
}

/// Sets (or with `on` false clears) write watches of 8 bytes on [`TARGETS`] in every other thread
/// of the process. Returns how many threads took them.
pub fn arm(on: bool) -> u32 {
    let f = [SNAPSHOT.get(), THREAD_FIRST.get(), THREAD_NEXT.get(), OPEN_THREAD.get(), SUSPEND.get(), RESUME.get(), GET_CONTEXT.get(), SET_CONTEXT.get(), PROCESS_ID.get(), THREAD_ID.get()];
    if f.contains(&0) {
        return 0;
    }
    if on && !HANDLER.swap(true, Ordering::AcqRel) {
        let add = ADD_VEH.get();
        if add == 0 {
            return 0;
        }
        // SAFETY: AddVectoredExceptionHandler(first, handler).
        unsafe { core::mem::transmute::<usize, extern "system" fn(u32, usize) -> usize>(add)(1, on_exception as *const () as usize) };
    }
    let targets = [TARGETS[0].load(Ordering::Relaxed), TARGETS[1].load(Ordering::Relaxed)];
    let mut done = 0;
    // SAFETY: the documented signatures; each thread is suspended while its context is changed.
    unsafe {
        let pid = core::mem::transmute::<usize, extern "system" fn() -> u32>(f[8])();
        let me = core::mem::transmute::<usize, extern "system" fn() -> u32>(f[9])();
        let snap = core::mem::transmute::<usize, extern "system" fn(u32, u32) -> usize>(f[0])(4, 0);
        if snap == usize::MAX || snap == 0 {
            return 0;
        }
        // THREADENTRY32: size, usage, thread id, owner process id, base priority, delta, flags.
        let mut te = [0u32; 7];
        te[0] = 28;
        let mut more = core::mem::transmute::<usize, extern "system" fn(usize, *mut u32) -> i32>(f[1])(snap, te.as_mut_ptr()) != 0;
        while more {
            if te[3] == pid && te[2] != me {
                let h = core::mem::transmute::<usize, extern "system" fn(u32, i32, u32) -> usize>(f[3])(0x1A, 0, te[2]);
                if h != 0 {
                    if core::mem::transmute::<usize, extern "system" fn(usize) -> u32>(f[4])(h) != u32::MAX {
                        let mut c = Context([0; 0x4D0]);
                        c.0[0x30..0x34].copy_from_slice(&CONTEXT_DEBUG_REGISTERS.to_le_bytes());
                        if core::mem::transmute::<usize, extern "system" fn(usize, *mut Context) -> i32>(f[6])(h, &mut c) != 0 {
                            let mut dr7 = u64::from_le_bytes(c.0[DR7..DR7 + 8].try_into().unwrap_or([0; 8]));
                            for (i, &t) in targets.iter().enumerate() {
                                let enable = 1u64 << (2 * i);
                                let bits = 0xDu64 << (16 + 4 * i); // write, 8 bytes
                                dr7 &= !(enable | (0xF << (16 + 4 * i)));
                                let addr = if on && t != 0 { t as u64 & !7 } else { 0 };
                                c.0[DR0 + 8 * i..DR0 + 8 * i + 8].copy_from_slice(&addr.to_le_bytes());
                                if addr != 0 {
                                    dr7 |= enable | bits;
                                }
                            }
                            c.0[DR7..DR7 + 8].copy_from_slice(&dr7.to_le_bytes());
                            if core::mem::transmute::<usize, extern "system" fn(usize, *const Context) -> i32>(f[7])(h, &c) != 0 {
                                done += 1;
                            }
                        }
                        core::mem::transmute::<usize, extern "system" fn(usize) -> u32>(f[5])(h);
                    }
                    close(h);
                }
            }
            more = core::mem::transmute::<usize, extern "system" fn(usize, *mut u32) -> i32>(f[2])(snap, te.as_mut_ptr()) != 0;
        }
        close(snap);
    }
    done
}
