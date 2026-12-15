//! The system swap chain's presents, seen under Streamline's proxy.
//!
//! With DLSS frame generation the swap chain the layer presents to is
//! Streamline's proxy ([`crate::streamline`]): one `Present` of the layer's
//! becomes the title's frame and the generated ones, which Streamline
//! presents itself to the system's swap chain under the proxy. Whatever is
//! to be done to every picture the screen gets, generated ones included
//! (Frame Warp for each of them, `crate::framewarp`), has to be done there:
//! at `IDXGISwapChain::Present` and `IDXGISwapChain1::Present1` of the
//! system's object, which `slGetNativeInterface` gives.
//!
//! Those two entries of the system object's method table are replaced by
//! functions of ours that do their work and then call what was there. The
//! table is `dxgi.dll`'s and shared by every swap chain of the process (the
//! layer makes one). The replacement is made once, only when something asks
//! for it ([`wanted`]), only on a table inside a loaded module, and stays
//! for the run: the functions are the program's own and are never unloaded,
//! and Streamline may present from a thread of its own at any time, so
//! there is no moment at which taking them out again is known to be safe.
//!
//! `LARP_FRAME_WARP_PRESENTS=<lines>` logs what goes through: a summary
//! every five seconds (pictures to each present of the layer's, threads,
//! gaps) and `lines` presents in a row, one line each, every half minute.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT_PARAMETERS, IDXGIFactory_Vtbl, IDXGIFactory2, IDXGIFactory2_Vtbl,
    IDXGISwapChain_Vtbl, IDXGISwapChain1_Vtbl, IDXGISwapChain3,
};
use windows::core::{HRESULT, IUnknown, Interface};

/// The entries replaced, by their place in the system object's table.
const PRESENT: usize = std::mem::offset_of!(IDXGISwapChain_Vtbl, Present) / size_of::<usize>();
const PRESENT1: usize = std::mem::offset_of!(IDXGISwapChain1_Vtbl, Present1) / size_of::<usize>();
// dxgi.h: IUnknown 0..=2, IDXGIObject 3..=6, IDXGIDeviceSubObject 7,
// IDXGISwapChain 8..=17, IDXGISwapChain1 18..=28.
const _: () = assert!(PRESENT == 8 && PRESENT1 == 22);

/// The factory's entries that make a swap chain for a window, by their
/// place in the system object's table.
const CREATE: usize = std::mem::offset_of!(IDXGIFactory_Vtbl, CreateSwapChain) / size_of::<usize>();
const CREATE_FOR_HWND: usize =
    std::mem::offset_of!(IDXGIFactory2_Vtbl, CreateSwapChainForHwnd) / size_of::<usize>();
// dxgi.h: IDXGIFactory 7..=11, IDXGIFactory1 12..=13, IDXGIFactory2 14...
const _: () = assert!(CREATE == 10 && CREATE_FOR_HWND == 15);

/// `DXGI_PRESENT_TEST`: a present that shows nothing.
const TEST: u32 = 0x1;

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
type Present1Fn =
    unsafe extern "system" fn(*mut c_void, u32, u32, *const DXGI_PRESENT_PARAMETERS) -> HRESULT;
/// `IDXGIFactory::CreateSwapChain`: the factory, the device (a D3D12
/// queue), the description, the swap chain made.
type CreateFn =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
/// `IDXGIFactory2::CreateSwapChainForHwnd`: the factory, the device, the
/// window, the description, the full-screen description, the output, the
/// swap chain made.
type CreateForHwndFn = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const c_void,
    *const c_void,
    *mut c_void,
    *mut *mut c_void,
) -> HRESULT;

/// What was in the table's entries; 0 until the replacement is made.
static WAS_PRESENT: AtomicUsize = AtomicUsize::new(0);
static WAS_PRESENT1: AtomicUsize = AtomicUsize::new(0);
/// The table whose entries are replaced; 0 while none is.
static TABLE: AtomicUsize = AtomicUsize::new(0);

/// The same for the factory's two entries ([`watch_factory`]).
static WAS_CREATE: AtomicUsize = AtomicUsize::new(0);
static WAS_CREATE_FOR_HWND: AtomicUsize = AtomicUsize::new(0);
static FACTORY_TABLE: AtomicUsize = AtomicUsize::new(0);

/// A swap chain made by the system's factory since [`watch_factory`]: the
/// object (as its `IUnknown`) and the queue it was made on.
struct MadeOn(usize, ID3D12CommandQueue);

// SAFETY: a D3D12 queue is free-threaded; the other part is a number.
unsafe impl Send for MadeOn {}

static MADE_ON: Mutex<Vec<MadeOn>> = Mutex::new(Vec::new());

/// The layer's own presents to the proxy: how many were begun, whether one
/// is being made, the thread that makes it, the title's frame it shows and
/// when it began.
static PROXY_COUNT: AtomicU64 = AtomicU64::new(0);
static PROXY_NS: AtomicU64 = AtomicU64::new(0);
static PROXY_INSIDE: AtomicBool = AtomicBool::new(false);
static PROXY_THREAD: AtomicU32 = AtomicU32::new(0);
static PROXY_FRAME: AtomicU64 = AtomicU64::new(0);

fn now_ns() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

fn thread_id() -> u32 {
    // SAFETY: no arguments, no failure.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// `LARP_FRAME_WARP_PRESENTS`: how many presents in a row are logged one
/// line each (0: nothing is logged).
fn probe_lines() -> usize {
    static LINES: OnceLock<usize> = OnceLock::new();
    *LINES.get_or_init(|| {
        std::env::var("LARP_FRAME_WARP_PRESENTS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .map_or(0, |n| n.min(4096))
    })
}

/// Whether anything needs the system's presents: the log of them, or Frame
/// Warp of every picture shown.
pub(crate) fn wanted() -> bool {
    probe_lines() != 0 || crate::framewarp::each_picture_asked()
}

/// Whether the system's presents come through here.
pub(crate) fn installed() -> bool {
    TABLE.load(Ordering::Acquire) != 0
}

/// The module `address` is in, by its file's name; `None` if it is in none.
fn module_of(address: usize) -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    // SAFETY: an address is looked up, not read; the handle's count is left as it is.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 || module.is_null() {
        return None;
    }
    let mut path = [0u16; 1024];
    // SAFETY: a module's handle and a buffer of the length given.
    let length =
        unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
    let path = String::from_utf16_lossy(path.get(..length)?);
    Some(
        path.rsplit(['\\', '/'])
            .next()
            .unwrap_or(&path)
            .to_ascii_lowercase(),
    )
}

/// Replaces the two entries of the table of the system swap chain under
/// `chain`, Streamline's proxy, once for the run. Nothing is replaced, and
/// the log says why, if nothing asks for it, if `chain` is no proxy, or if
/// the table is not where a system object's is.
pub(crate) fn install(chain: &IDXGISwapChain3) {
    if !wanted() {
        return;
    }
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(native) = crate::streamline::native_swap_chain(chain) else {
        tracing::warn!(
            "native presents: the swap chain is not Streamline's proxy (or the interposer has no slGetNativeInterface); \
             the presents under it are not seen, so Frame Warp of generated pictures is off"
        );
        return;
    };
    // SAFETY: a live COM object begins with the pointer to its table.
    let table = unsafe { *native.as_raw().cast::<*mut usize>() };
    if table as usize == TABLE.load(Ordering::Acquire) {
        return;
    }
    if TABLE.load(Ordering::Acquire) != 0 {
        tracing::warn!(
            "native presents: a swap chain of another table than the one replaced; its presents are not seen"
        );
        return;
    }
    let Some(owner) = module_of(table as usize) else {
        tracing::warn!(
            table = format_args!("{table:p}"),
            "native presents: the swap chain's table is in no loaded module; not replaced"
        );
        return;
    };
    // SAFETY: entries 8 and 22 of a table of at least IDXGISwapChain1's length
    // (the object answered for that interface).
    let (was, was1) = unsafe { (*table.add(PRESENT), *table.add(PRESENT1)) };
    let (ours, ours1) = (
        present as *const () as usize,
        present1 as *const () as usize,
    );
    if was == ours || was1 == ours1 || was == 0 || was1 == 0 {
        tracing::warn!(
            owner,
            "native presents: the table's entries are not what a system swap chain's are; not replaced"
        );
        return;
    }
    let (in_present, in_present1) = (module_of(was), module_of(was1));
    // Before the entries: a present can come through the moment one is written.
    WAS_PRESENT.store(was, Ordering::Release);
    WAS_PRESENT1.store(was1, Ordering::Release);
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let first = table.wrapping_add(PRESENT);
    let bytes = (PRESENT1 - PRESENT + 1) * size_of::<usize>();
    let mut before = 0u32;
    // SAFETY: the entries' own pages, made writable for the two writes and
    // put back; each write is one pointer, whole to any thread that reads it.
    let replaced = unsafe {
        if VirtualProtect(first.cast(), bytes, PAGE_READWRITE, &mut before) == 0 {
            false
        } else {
            std::ptr::write_volatile(table.add(PRESENT), ours);
            std::ptr::write_volatile(table.add(PRESENT1), ours1);
            let mut ignored = 0u32;
            VirtualProtect(first.cast(), bytes, before, &mut ignored);
            true
        }
    };
    if !replaced {
        WAS_PRESENT.store(0, Ordering::Release);
        WAS_PRESENT1.store(0, Ordering::Release);
        tracing::warn!(
            owner,
            "native presents: the table's pages would not be made writable; not replaced"
        );
        return;
    }
    TABLE.store(table as usize, Ordering::Release);
    tracing::info!(
        table = format_args!("{table:p}"),
        owner,
        present_in = in_present.as_deref().unwrap_or("no module"),
        present1_in = in_present1.as_deref().unwrap_or("no module"),
        probe_lines = probe_lines(),
        "native presents: Present and Present1 of the system swap chain under Streamline's proxy come through the layer, for the run"
    );
    // The queue it presents on: with DLSS-G not the layer's.
    let own = crate::host::host().map(|host| host.graphics_queue().as_raw() as usize);
    let native3 = native.cast::<IDXGISwapChain3>().ok();
    let seen = native3
        .as_ref()
        .and_then(made_on)
        .map(|queue| queue.as_raw() as usize);
    // SAFETY: a live swap chain; a plain query.
    let said = native3
        .as_ref()
        .and_then(|chain| unsafe { chain.GetDevice::<ID3D12CommandQueue>() }.ok())
        .map(|queue| queue.as_raw() as usize);
    // SAFETY: a live swap chain; a plain query.
    let buffers = native3
        .as_ref()
        .and_then(|chain| unsafe { chain.GetDesc1() }.ok())
        .map(|desc| (desc.BufferCount, desc.Format.0, desc.Width, desc.Height));
    tracing::info!(
        the_layers_queue = format_args!("{:#x}", own.unwrap_or(0)),
        seen_when_made = format_args!("{:#x}", seen.unwrap_or(0)),
        from_get_device = format_args!("{:#x}", said.unwrap_or(0)),
        another_than_the_layers = seen.or(said).is_some_and(|queue| Some(queue) != own),
        buffers_format_size = ?buffers,
        "native presents: the queue the system swap chain presents on (0: not known that way)"
    );
}

/// The queue `chain`, a system swap chain, was made on, if its making was
/// seen ([`watch_factory`]).
fn made_on(chain: &IDXGISwapChain3) -> Option<ID3D12CommandQueue> {
    let identity = chain.cast::<IUnknown>().ok()?.as_raw() as usize;
    let made = MADE_ON.lock().unwrap_or_else(|e| e.into_inner());
    made.iter()
        .rev()
        .find(|m| m.0 == identity)
        .map(|m| m.1.clone())
}

/// The queue the system swap chain `chain` presents on, and how it is
/// known: as seen when the swap chain was made, or else as the swap chain
/// says. Work for a picture on its way to the screen goes on this queue,
/// behind what wrote the picture and before the present.
pub(crate) fn swap_queue(chain: &IDXGISwapChain3) -> Option<(ID3D12CommandQueue, &'static str)> {
    if let Some(queue) = made_on(chain) {
        return Some((queue, "seen when the swap chain was made"));
    }
    // SAFETY: a live swap chain; a plain query.
    unsafe { chain.GetDevice::<ID3D12CommandQueue>() }
        .ok()
        .map(|queue| (queue, "the swap chain's own word (GetDevice)"))
}

/// Replaces, once for the run, the two entries of the table of `factory`,
/// the system's own (not Streamline's proxy of it), that make a swap chain
/// for a window: whoever makes one from here on (the layer, or Streamline's
/// frame generation in its place, on a queue of its own), the queue it is
/// made on is noted ([`swap_queue`]). Only when something asks for the
/// system's presents ([`wanted`]); the table is `dxgi.dll`'s, shared by
/// every factory of the process, and the entries stay for the run as the
/// swap chain's do.
pub(crate) fn watch_factory(factory: &IDXGIFactory2) {
    if !wanted() {
        return;
    }
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if FACTORY_TABLE.load(Ordering::Acquire) != 0 {
        return;
    }
    // SAFETY: a live COM object begins with the pointer to its table.
    let table = unsafe { *factory.as_raw().cast::<*mut usize>() };
    let Some(owner) = module_of(table as usize) else {
        tracing::warn!(
            "native presents: the factory's table is in no loaded module; the swap chain's queue is asked of the swap chain"
        );
        return;
    };
    // SAFETY: entries 10 and 15 of a table of at least IDXGIFactory2's length.
    let (was, was_for_hwnd) = unsafe { (*table.add(CREATE), *table.add(CREATE_FOR_HWND)) };
    let (ours, ours_for_hwnd) = (
        create as *const () as usize,
        create_for_hwnd as *const () as usize,
    );
    if was == ours
        || was_for_hwnd == ours_for_hwnd
        || was == 0
        || was_for_hwnd == 0
        || module_of(was).is_none()
        || module_of(was_for_hwnd).is_none()
    {
        tracing::warn!(
            owner,
            "native presents: the factory's entries are not what a system factory's are; not replaced"
        );
        return;
    }
    WAS_CREATE.store(was, Ordering::Release);
    WAS_CREATE_FOR_HWND.store(was_for_hwnd, Ordering::Release);
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let first = table.wrapping_add(CREATE);
    let bytes = (CREATE_FOR_HWND - CREATE + 1) * size_of::<usize>();
    let mut before = 0u32;
    // SAFETY: the entries' own pages, made writable for the two writes and
    // put back; each write is one pointer, whole to any thread that reads it.
    let replaced = unsafe {
        if VirtualProtect(first.cast(), bytes, PAGE_READWRITE, &mut before) == 0 {
            false
        } else {
            std::ptr::write_volatile(table.add(CREATE), ours);
            std::ptr::write_volatile(table.add(CREATE_FOR_HWND), ours_for_hwnd);
            let mut ignored = 0u32;
            VirtualProtect(first.cast(), bytes, before, &mut ignored);
            true
        }
    };
    if !replaced {
        WAS_CREATE.store(0, Ordering::Release);
        WAS_CREATE_FOR_HWND.store(0, Ordering::Release);
        tracing::warn!(
            owner,
            "native presents: the factory's table would not be made writable; the swap chain's queue is asked of the swap chain"
        );
        return;
    }
    FACTORY_TABLE.store(table as usize, Ordering::Release);
    tracing::info!(
        table = format_args!("{table:p}"),
        owner,
        "native presents: the system factory's making of swap chains comes through the layer, for the run"
    );
}

/// A swap chain was made on `device`: noted if that is a D3D12 queue.
fn made(device: *mut c_void, out: *mut *mut c_void) {
    if device.is_null() || out.is_null() {
        return;
    }
    // SAFETY: the call succeeded, so `out` holds the object made.
    let chain = unsafe { *out };
    if chain.is_null() {
        return;
    }
    // SAFETY: the caller's live objects, borrowed for these two queries.
    let (queue, identity) = unsafe {
        (
            IUnknown::from_raw_borrowed(&device).and_then(|d| d.cast::<ID3D12CommandQueue>().ok()),
            IUnknown::from_raw_borrowed(&chain)
                .and_then(|c| c.cast::<IUnknown>().ok())
                .map(|u| u.as_raw() as usize),
        )
    };
    let (Some(queue), Some(identity)) = (queue, identity) else {
        return;
    };
    tracing::info!(
        queue = format_args!("{:p}", queue.as_raw()),
        swap_chain = format_args!("{identity:#x}"),
        thread = thread_id(),
        "native presents: a swap chain was made on this queue"
    );
    let mut made = MADE_ON.lock().unwrap_or_else(|e| e.into_inner());
    if made.len() >= 8 {
        made.remove(0);
    }
    made.push(MadeOn(identity, queue));
}

unsafe extern "system" fn create(
    this: *mut c_void,
    device: *mut c_void,
    desc: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: what the table held, stored before the entry was replaced.
    let was = unsafe { std::mem::transmute::<usize, CreateFn>(WAS_CREATE.load(Ordering::Acquire)) };
    // SAFETY: the call as it came.
    let result = unsafe { was(this, device, desc, out) };
    if result.is_ok() {
        made(device, out);
    }
    result
}

unsafe extern "system" fn create_for_hwnd(
    this: *mut c_void,
    device: *mut c_void,
    window: *mut c_void,
    desc: *const c_void,
    full_screen: *const c_void,
    output: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: what the table held, stored before the entry was replaced.
    let was = unsafe {
        std::mem::transmute::<usize, CreateForHwndFn>(WAS_CREATE_FOR_HWND.load(Ordering::Acquire))
    };
    // SAFETY: the call as it came.
    let result = unsafe { was(this, device, window, desc, full_screen, output, out) };
    if result.is_ok() {
        made(device, out);
    }
    result
}

thread_local! {
    /// How deep this thread is in the replaced entries: one may be made of the other.
    static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

struct Entered(bool);

impl Entered {
    fn new() -> Self {
        Self(DEPTH.with(|d| {
            d.set(d.get() + 1);
            d.get() == 1
        }))
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

unsafe extern "system" fn present(this: *mut c_void, sync: u32, flags: u32) -> HRESULT {
    let entered = Entered::new();
    if entered.0 && flags & TEST == 0 {
        picture(this, sync, flags, false);
    }
    // SAFETY: what the table held, stored before the entry was replaced.
    let was =
        unsafe { std::mem::transmute::<usize, PresentFn>(WAS_PRESENT.load(Ordering::Acquire)) };
    // SAFETY: the call as it came.
    unsafe { was(this, sync, flags) }
}

unsafe extern "system" fn present1(
    this: *mut c_void,
    sync: u32,
    flags: u32,
    parameters: *const DXGI_PRESENT_PARAMETERS,
) -> HRESULT {
    let entered = Entered::new();
    if entered.0 && flags & TEST == 0 {
        picture(this, sync, flags, true);
    }
    // SAFETY: what the table held, stored before the entry was replaced.
    let was =
        unsafe { std::mem::transmute::<usize, Present1Fn>(WAS_PRESENT1.load(Ordering::Acquire)) };
    // SAFETY: the call as it came.
    unsafe { was(this, sync, flags, parameters) }
}

/// The layer is about to present the title's frame `frame` to the proxy.
pub(crate) fn proxy_begins(frame: u64) {
    if !installed() {
        return;
    }
    PROXY_FRAME.store(frame, Ordering::Release);
    PROXY_THREAD.store(thread_id(), Ordering::Release);
    PROXY_NS.store(now_ns(), Ordering::Release);
    // What goes with this present is there before a picture of it can come.
    crate::framewarp::each::layer_presents(PROXY_COUNT.load(Ordering::Acquire) + 1);
    PROXY_COUNT.fetch_add(1, Ordering::AcqRel);
    PROXY_INSIDE.store(true, Ordering::Release);
}

/// The present [`proxy_begins`] announced has returned.
pub(crate) fn proxy_ended() {
    PROXY_INSIDE.store(false, Ordering::Release);
}

/// One picture on its way to the screen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Picture {
    /// When it came through, in nanoseconds of this module's clock.
    pub(crate) ns: u64,
    pub(crate) thread: u32,
    /// The layer's presents to the proxy begun so far, and when the last began.
    pub(crate) proxy: u64,
    pub(crate) proxy_ns: u64,
    /// Whether the layer's present to the proxy was still being made.
    pub(crate) inside: bool,
    /// Whether on the thread that makes the layer's presents.
    pub(crate) own_thread: bool,
    /// The title's frame of the layer's latest present.
    pub(crate) frame: u64,
    /// The swap chain's buffer presented.
    pub(crate) buffer: u32,
    pub(crate) sync: u32,
    pub(crate) flags: u32,
    pub(crate) present1: bool,
}

fn picture(this: *mut c_void, sync: u32, flags: u32, present1: bool) {
    let thread = thread_id();
    // SAFETY: the system swap chain the call is made on, alive through it.
    let chain = unsafe { IDXGISwapChain3::from_raw_borrowed(&this) };
    let chain = chain.and_then(|c| c.cast::<IDXGISwapChain3>().ok());
    let picture = Picture {
        ns: now_ns(),
        thread,
        proxy: PROXY_COUNT.load(Ordering::Acquire),
        proxy_ns: PROXY_NS.load(Ordering::Acquire),
        inside: PROXY_INSIDE.load(Ordering::Acquire),
        own_thread: thread == PROXY_THREAD.load(Ordering::Acquire),
        frame: PROXY_FRAME.load(Ordering::Acquire),
        // SAFETY: a live swap chain.
        buffer: chain
            .as_ref()
            .map_or(u32::MAX, |c| unsafe { c.GetCurrentBackBufferIndex() }),
        sync,
        flags,
        present1,
    };
    if probe_lines() != 0 {
        probe(&picture);
    }
    if crate::framewarp::each_picture_asked()
        && let Some(chain) = &chain
    {
        crate::framewarp::each::presenting(chain, &picture);
    }
}

/// What `LARP_FRAME_WARP_PRESENTS` logs.
#[derive(Default)]
struct Probe {
    /// Since the last summary.
    pictures: u64,
    inside: u64,
    own_thread: u64,
    present1: u64,
    threads: Vec<(u32, u64)>,
    /// Pictures to each of the layer's presents: how many presents had 0, 1, 2... (the last: more).
    to_each: [u64; 8],
    /// Gaps between pictures of one present of the layer's, and from the
    /// last picture of one to the first of the next, in microseconds.
    within: Vec<u32>,
    between: Vec<u32>,
    first_proxy: u64,
    last_summary: u64,
    /// The present of the layer's being counted, its pictures so far and the last picture's time.
    proxy: u64,
    count: usize,
    last_ns: u64,
    /// Lines still to log, and when the next run of them begins.
    lines_left: usize,
    next_lines: u64,
}

fn spread(values: &mut [u32]) -> (u32, u32, u32) {
    if values.is_empty() {
        return (0, 0, 0);
    }
    values.sort_unstable();
    (
        values[0],
        values[values.len() / 2],
        values[values.len() - 1],
    )
}

fn probe(p: &Picture) {
    static PROBE: Mutex<Option<Probe>> = Mutex::new(None);
    let mut guard = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    let probe = guard.get_or_insert_with(|| Probe {
        first_proxy: p.proxy,
        last_summary: p.ns,
        next_lines: p.ns,
        ..Default::default()
    });
    if p.proxy != probe.proxy {
        // Presents of the layer's that had no picture of their own between them.
        let skipped = (p.proxy - probe.proxy).saturating_sub(1);
        if probe.proxy != 0 {
            probe.to_each[probe.count.min(7)] += 1;
            probe.to_each[0] += skipped;
            if probe.last_ns != 0 && probe.between.len() < 4096 {
                probe
                    .between
                    .push(((p.ns - probe.last_ns) / 1000).min(u64::from(u32::MAX)) as u32);
            }
        }
        probe.proxy = p.proxy;
        probe.count = 0;
    } else if probe.last_ns != 0 && probe.within.len() < 4096 {
        probe
            .within
            .push(((p.ns - probe.last_ns) / 1000).min(u64::from(u32::MAX)) as u32);
    }
    probe.count += 1;
    probe.pictures += 1;
    probe.inside += u64::from(p.inside);
    probe.own_thread += u64::from(p.own_thread);
    probe.present1 += u64::from(p.present1);
    match probe.threads.iter_mut().find(|t| t.0 == p.thread) {
        Some(t) => t.1 += 1,
        None => probe.threads.push((p.thread, 1)),
    }
    if p.ns >= probe.next_lines && probe.lines_left == 0 {
        probe.lines_left = probe_lines();
        probe.next_lines = p.ns + 30_000_000_000;
    }
    if probe.lines_left != 0 {
        probe.lines_left -= 1;
        tracing::info!(
            us = p.ns / 1000,
            since_last_us = if probe.last_ns == 0 {
                0
            } else {
                (p.ns - probe.last_ns) / 1000
            },
            since_the_layers_present_us = p.ns.saturating_sub(p.proxy_ns) / 1000,
            thread = p.thread,
            own_thread = p.own_thread,
            proxy_present = p.proxy,
            place = probe.count - 1,
            inside = p.inside,
            title_frame = p.frame,
            buffer = p.buffer,
            sync = p.sync,
            flags = format_args!("{:#x}", p.flags),
            present1 = p.present1,
            "native presents: one"
        );
    }
    probe.last_ns = p.ns;
    if p.ns - probe.last_summary >= 5_000_000_000 {
        let seconds = (p.ns - probe.last_summary) as f64 * 1e-9;
        let proxies = p.proxy - probe.first_proxy;
        let (w0, w1, w2) = spread(&mut probe.within);
        let (b0, b1, b2) = spread(&mut probe.between);
        tracing::info!(
            pictures_per_s = format_args!("{:.1}", probe.pictures as f64 / seconds),
            layer_presents_per_s = format_args!("{:.1}", proxies as f64 / seconds),
            pictures = probe.pictures,
            layer_presents = proxies,
            while_the_layer_presents = probe.inside,
            on_the_layers_thread = probe.own_thread,
            through_present1 = probe.present1,
            threads = ?probe.threads,
            pictures_to_a_present = ?probe.to_each,
            gap_within_us = format_args!("{w0}/{w1}/{w2}"),
            gap_between_us = format_args!("{b0}/{b1}/{b2}"),
            "native presents: the last seconds (gaps: least/median/most)"
        );
        probe.pictures = 0;
        probe.inside = 0;
        probe.own_thread = 0;
        probe.present1 = 0;
        probe.threads.clear();
        probe.to_each = [0; 8];
        probe.within.clear();
        probe.between.clear();
        probe.first_proxy = p.proxy;
        probe.last_summary = p.ns;
    }
}
