//! Windows functions the controls use directly: modules and exports, the window (focus, the
//! window procedure for the wheel and raw mouse input) and the async key state for mouse buttons.

use core::ffi::c_void;

use crate::win::{self, Lazy};

pub type Hwnd = *mut c_void;
pub const GWLP_WNDPROC: i32 = -4;
pub const WM_ACTIVATE: u32 = 0x0006;
pub const WM_SETFOCUS: u32 = 0x0007;
pub const WM_KILLFOCUS: u32 = 0x0008;
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_APP: u32 = 0x8000;
pub const HWND_MESSAGE: Hwnd = (-3isize) as Hwnd;
pub const RIDEV_INPUTSINK: u32 = 0x0000_0100;
pub const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
pub const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;

#[repr(C)]
pub struct WndClassExW {
    pub cb_size: u32,
    pub style: u32,
    pub lpfn_wnd_proc: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
    pub cb_cls_extra: i32,
    pub cb_wnd_extra: i32,
    pub h_instance: usize,
    pub h_icon: usize,
    pub h_cursor: usize,
    pub hbr_background: usize,
    pub lpsz_menu_name: *const u16,
    pub lpsz_class_name: *const u16,
    pub h_icon_sm: usize,
}

#[repr(C)]
pub struct RawInputDevice {
    pub us_usage_page: u16,
    pub us_usage: u16,
    pub dw_flags: u32,
    pub hwnd_target: Hwnd,
}

#[repr(C)]
pub struct Msg {
    pub hwnd: Hwnd,
    pub message: u32,
    pub wparam: usize,
    pub lparam: isize,
    pub time: u32,
    pub pt_x: i32,
    pub pt_y: i32,
}

const _: () = assert!(core::mem::size_of::<WndClassExW>() == 80);
const _: () = assert!(core::mem::size_of::<RawInputDevice>() == 16);
const _: () = assert!(core::mem::size_of::<Msg>() == 48);

static GET_ASYNC_KEY_STATE: Lazy = Lazy::new("user32.dll", "GetAsyncKeyState");
static GET_FOREGROUND_WINDOW: Lazy = Lazy::new("user32.dll", "GetForegroundWindow");
static GET_WINDOW_THREAD_PROCESS_ID: Lazy = Lazy::new("user32.dll", "GetWindowThreadProcessId");
static GET_WINDOW_LONG_PTR_W: Lazy = Lazy::new("user32.dll", "GetWindowLongPtrW");
static SET_WINDOW_LONG_PTR_W: Lazy = Lazy::new("user32.dll", "SetWindowLongPtrW");
static CALL_WINDOW_PROC_W: Lazy = Lazy::new("user32.dll", "CallWindowProcW");
static DEF_WINDOW_PROC_W: Lazy = Lazy::new("user32.dll", "DefWindowProcW");
static REGISTER_CLASS_EX_W: Lazy = Lazy::new("user32.dll", "RegisterClassExW");
static CREATE_WINDOW_EX_W: Lazy = Lazy::new("user32.dll", "CreateWindowExW");
static REGISTER_RAW_INPUT_DEVICES: Lazy = Lazy::new("user32.dll", "RegisterRawInputDevices");
static GET_MESSAGE_W: Lazy = Lazy::new("user32.dll", "GetMessageW");
static DISPATCH_MESSAGE_W: Lazy = Lazy::new("user32.dll", "DispatchMessageW");
static POST_MESSAGE_W: Lazy = Lazy::new("user32.dll", "PostMessageW");
static GET_CURRENT_PROCESS_ID: Lazy = Lazy::new("kernel32.dll", "GetCurrentProcessId");
static CREATE_THREAD: Lazy = Lazy::new("kernel32.dll", "CreateThread");
static GET_CURRENT_THREAD: Lazy = Lazy::new("kernel32.dll", "GetCurrentThread");
static SET_THREAD_PRIORITY: Lazy = Lazy::new("kernel32.dll", "SetThreadPriority");
static GET_MODULE_HANDLE_W: Lazy = Lazy::new("kernel32.dll", "GetModuleHandleW");
static GET_LAST_ERROR: Lazy = Lazy::new("kernel32.dll", "GetLastError");
static GET_CURSOR_POS: Lazy = Lazy::new("user32.dll", "GetCursorPos");
static GET_CURSOR_INFO: Lazy = Lazy::new("user32.dll", "GetCursorInfo");
static GET_CLIENT_RECT: Lazy = Lazy::new("user32.dll", "GetClientRect");
static SHOW_CURSOR: Lazy = Lazy::new("user32.dll", "ShowCursor");
static SET_CURSOR: Lazy = Lazy::new("user32.dll", "SetCursor");
static LOAD_CURSOR_W: Lazy = Lazy::new("user32.dll", "LoadCursorW");
static CLIP_CURSOR: Lazy = Lazy::new("user32.dll", "ClipCursor");
static GET_CLIP_CURSOR: Lazy = Lazy::new("user32.dll", "GetClipCursor");
static SET_CURSOR_POS: Lazy = Lazy::new("user32.dll", "SetCursorPos");
static CLIENT_TO_SCREEN: Lazy = Lazy::new("user32.dll", "ClientToScreen");
static IS_ICONIC: Lazy = Lazy::new("user32.dll", "IsIconic");
static SET_THREAD_DPI_AWARENESS_CONTEXT: Lazy = Lazy::new("user32.dll", "SetThreadDpiAwarenessContext");
static READ_PROCESS_MEMORY: Lazy = Lazy::new("kernel32.dll", "ReadProcessMemory");
static GET_CURRENT_PROCESS: Lazy = Lazy::new("kernel32.dll", "GetCurrentProcess");

/// A loaded module's base, by file name (case-insensitive).
///
/// # Safety
/// Walks the loader's module list.
pub unsafe fn find_module(name: &str) -> Option<*const u8> {
    let b = win::module(name);
    (b != 0).then_some(b as *const u8)
}

/// An export of the module at `module_base` (forwarders followed).
///
/// # Safety
/// `module_base` is a loaded module.
pub unsafe fn find_export(module_base: *const u8, name: &str) -> Option<*const c_void> {
    let a = win::exported(module_base as usize, name);
    (a != 0).then_some(a as *const c_void)
}

/// Mouse buttons pressed since the controls' step last looked (bit = Windows key code: 1 left,
/// 2 right, 4 middle, 5 back, 6 forward). The step samples the buttons once per game frame; a
/// click that goes down and up between two samples would be missed without this.
static PRESSES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// A mouse button went down (raw input, or the native host's pointer events).
pub fn note_press(vk: u16) {
    if vk < 32 {
        PRESSES.fetch_or(1 << vk, core::sync::atomic::Ordering::Relaxed);
    }
}

/// The presses since the last call ([`note_press`] bits), cleared.
pub fn take_presses() -> u32 {
    PRESSES.swap(0, core::sync::atomic::Ordering::Relaxed)
}

/// `GetAsyncKeyState(vk) < 0`.
pub fn async_key_down(vk: i32) -> bool {
    if crate::native::on() {
        return crate::native::pointer::button_down(vk).unwrap_or_else(|| crate::keys::down(vk as u8));
    }
    let f = GET_ASYNC_KEY_STATE.get();
    if f == 0 {
        return false;
    }
    // SAFETY: GetAsyncKeyState's documented signature.
    unsafe { core::mem::transmute::<usize, extern "system" fn(i32) -> i16>(f)(vk) < 0 }
}

/// The foreground window, if it belongs to this process.
pub fn focused_window() -> Option<Hwnd> {
    if crate::native::on() {
        // No window handle to give: nothing that takes one works here, and each says so.
        return crate::native::pointer::focused().then_some(core::ptr::dangling_mut());
    }
    let (fg, tpid, pid) = (GET_FOREGROUND_WINDOW.get(), GET_WINDOW_THREAD_PROCESS_ID.get(), GET_CURRENT_PROCESS_ID.get());
    if fg == 0 || tpid == 0 || pid == 0 {
        return None;
    }
    // SAFETY: the documented signatures.
    unsafe {
        let hwnd = core::mem::transmute::<usize, extern "system" fn() -> Hwnd>(fg)();
        if hwnd.is_null() {
            return None;
        }
        let mut owner = 0u32;
        core::mem::transmute::<usize, extern "system" fn(Hwnd, *mut u32) -> u32>(tpid)(hwnd, &mut owner);
        (owner == core::mem::transmute::<usize, extern "system" fn() -> u32>(pid)()).then_some(hwnd)
    }
}

/// Runs `f` with this thread seeing every monitor in its real pixels. A host that declares no DPI
/// awareness gets scaled coordinates, and with monitors of different scaling those don't line up
/// between the cursor, the clip and the window. (Not on Windows before 10: `f` runs as is.)
fn in_pixels<R>(f: impl FnOnce() -> R) -> R {
    const PER_MONITOR_AWARE_V2: isize = -4;
    let set = SET_THREAD_DPI_AWARENESS_CONTEXT.get();
    if set == 0 {
        return f();
    }
    // SAFETY: SetThreadDpiAwarenessContext's documented signature; the thread's own is put back.
    let set = unsafe { core::mem::transmute::<usize, extern "system" fn(isize) -> isize>(set) };
    let was = set(PER_MONITOR_AWARE_V2);
    let r = f();
    if was != 0 {
        set(was);
    }
    r
}

/// The mouse cursor's place on the screen.
pub fn cursor_pos() -> Option<[i32; 2]> {
    let f = GET_CURSOR_POS.get();
    if f == 0 {
        return None;
    }
    let mut p = [0i32; 2];
    // SAFETY: GetCursorPos's documented signature, into our own structure.
    let ok = in_pixels(|| unsafe { core::mem::transmute::<usize, extern "system" fn(*mut i32) -> i32>(f)(p.as_mut_ptr()) });
    (ok != 0).then_some(p)
}

/// `hwnd`'s client area on the screen: left, top, right, bottom. None when it has none (minimised).
pub fn client_on_screen(hwnd: Hwnd) -> Option<[i32; 4]> {
    let (rect, c2s) = (GET_CLIENT_RECT.get(), CLIENT_TO_SCREEN.get());
    if rect == 0 || c2s == 0 || hwnd.is_null() {
        return None;
    }
    let (mut r, mut p) = ([0i32; 4], [0i32; 2]);
    // SAFETY: the documented signatures, into our own structures.
    let ok = in_pixels(|| unsafe {
        core::mem::transmute::<usize, extern "system" fn(Hwnd, *mut i32) -> i32>(rect)(hwnd, r.as_mut_ptr()) != 0
            && core::mem::transmute::<usize, extern "system" fn(Hwnd, *mut i32) -> i32>(c2s)(hwnd, p.as_mut_ptr()) != 0
    });
    (ok && r[2] > 0 && r[3] > 0).then_some([p[0], p[1], p[0] + r[2], p[1] + r[3]])
}

/// Whether `hwnd` is the foreground window, and not minimised.
pub fn in_front(hwnd: Hwnd) -> bool {
    let (fg, iconic) = (GET_FOREGROUND_WINDOW.get(), IS_ICONIC.get());
    if fg == 0 || hwnd.is_null() {
        return false;
    }
    // SAFETY: the documented signatures.
    unsafe {
        core::mem::transmute::<usize, extern "system" fn() -> Hwnd>(fg)() == hwnd
            && (iconic == 0 || core::mem::transmute::<usize, extern "system" fn(Hwnd) -> i32>(iconic)(hwnd) == 0)
    }
}

/// The mouse cursor in `hwnd`'s client area as a share of its size (0..1 each way, clamped), and
/// whether the cursor is showing; None when user32 can't tell.
pub fn cursor_in_client(hwnd: Hwnd) -> Option<(f32, f32, bool)> {
    let (p, r) = (cursor_pos()?, client_on_screen(hwnd)?);
    let info = GET_CURSOR_INFO.get();
    // CURSORINFO: cbSize, flags (1 = showing), hCursor, ptScreenPos.
    let mut ci = [0u32; 6];
    ci[0] = 24;
    // SAFETY: GetCursorInfo's documented signature, into our own structure.
    let showing = info != 0 && unsafe { core::mem::transmute::<usize, extern "system" fn(*mut u32) -> i32>(info)(ci.as_mut_ptr()) } != 0 && ci[1] & 1 != 0;
    let share = |i: usize| ((p[i] - r[i]) as f32 / (r[i + 2] - r[i]) as f32).clamp(0.0, 1.0);
    Some((share(0), share(1), showing))
}

pub const WM_SETCURSOR: u32 = 0x0020;

/// How many `ShowCursor(TRUE)` it took to show the cursor for a menu (hosts hide it).
static CURSOR_SHOWS: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(0);

/// The rectangle the cursor can move in (the whole desktop when nothing clips it).
pub fn clip_now() -> Option<[i32; 4]> {
    let f = GET_CLIP_CURSOR.get();
    if f == 0 {
        return None;
    }
    let mut r = [0i32; 4];
    // SAFETY: GetClipCursor's documented signature.
    let ok = in_pixels(|| unsafe { core::mem::transmute::<usize, extern "system" fn(*mut i32) -> i32>(f)(r.as_mut_ptr()) });
    (ok != 0).then_some(r)
}

/// `ClipCursor`: to a rectangle of the screen, or nothing.
pub fn set_clip(rect: Option<[i32; 4]>) {
    let f = CLIP_CURSOR.get();
    if f != 0 {
        let p = rect.as_ref().map_or(core::ptr::null(), |r| r.as_ptr());
        // SAFETY: ClipCursor's documented signature; `rect` outlives the call.
        in_pixels(|| unsafe { core::mem::transmute::<usize, extern "system" fn(*const i32) -> i32>(f)(p) });
    }
}

/// Whether the cursor is pinned (a clip a few pixels wide, as hosts set for the mouse look).
pub fn cursor_pinned() -> bool {
    clip_now().is_some_and(|r| r[2] - r[0] <= 4 || r[3] - r[1] <= 4)
}

/// Shows the cursor (a menu). Call on the window's thread (the show count is the thread's).
pub fn cursor_show() {
    let show = SHOW_CURSOR.get();
    if show == 0 {
        return;
    }
    // SAFETY: ShowCursor's documented signature.
    let show = unsafe { core::mem::transmute::<usize, extern "system" fn(i32) -> i32>(show) };
    let mut n = 1;
    while show(1) < 0 && n < 64 {
        n += 1;
    }
    CURSOR_SHOWS.fetch_add(n, core::sync::atomic::Ordering::Relaxed);
}

/// Moves the cursor to screen coordinates in physical pixels.
pub fn set_cursor_pos(x: i32, y: i32) {
    let pos = SET_CURSOR_POS.get();
    if pos != 0 {
        // SAFETY: SetCursorPos's documented signature.
        in_pixels(|| unsafe { core::mem::transmute::<usize, extern "system" fn(i32, i32) -> i32>(pos)(x, y) });
    }
}

/// Puts the cursor back as the host had it: hidden again, at the window's centre, and with `pin`
/// held there.
pub fn cursor_back(hwnd: Hwnd, pin: bool) {
    let (show, pos) = (SHOW_CURSOR.get(), SET_CURSOR_POS.get());
    if let (Some(r), true) = (client_on_screen(hwnd), pos != 0) {
        let (x, y) = ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2);
        set_cursor_pos(x, y);
        if pin {
            set_clip(Some([x, y, x + 1, y + 1]));
        }
    }
    let shows = CURSOR_SHOWS.swap(0, core::sync::atomic::Ordering::Relaxed);
    if show != 0 {
        for _ in 0..shows {
            // SAFETY: ShowCursor's documented signature.
            unsafe { core::mem::transmute::<usize, extern "system" fn(i32) -> i32>(show)(0) };
        }
    }
}

/// The arrow cursor (for `WM_SETCURSOR` while the cursor is out).
pub fn cursor_arrow() {
    let (set, load) = (SET_CURSOR.get(), LOAD_CURSOR_W.get());
    if set == 0 || load == 0 {
        return;
    }
    // SAFETY: LoadCursorW(NULL, IDC_ARROW = 32512) and SetCursor.
    unsafe {
        let arrow = core::mem::transmute::<usize, extern "system" fn(usize, usize) -> usize>(load)(0, 32512);
        core::mem::transmute::<usize, extern "system" fn(usize) -> usize>(set)(arrow);
    }
}

/// No cursor over the window (for `WM_SETCURSOR` in play, where a host didn't hide it).
pub fn cursor_none() {
    let set = SET_CURSOR.get();
    if set != 0 {
        // SAFETY: SetCursor(NULL).
        unsafe { core::mem::transmute::<usize, extern "system" fn(usize) -> usize>(set)(0) };
    }
}

/// Copies `out.len()` bytes at `at` of this process through `ReadProcessMemory`: a page that isn't
/// there makes it return false instead of faulting.
pub fn read_memory(at: usize, out: &mut [u8]) -> bool {
    let (rpm, gcp) = (READ_PROCESS_MEMORY.get(), GET_CURRENT_PROCESS.get());
    if rpm == 0 || gcp == 0 || at < 0x1_0000 || (at as u64 >> 47) != 0 || out.is_empty() {
        return false;
    }
    let mut done = 0usize;
    // SAFETY: the documented signatures; the copy goes into our own buffer.
    unsafe {
        let process = core::mem::transmute::<usize, extern "system" fn() -> isize>(gcp)();
        core::mem::transmute::<usize, extern "system" fn(isize, usize, *mut u8, usize, *mut usize) -> i32>(rpm)(process, at, out.as_mut_ptr(), out.len(), &mut done) != 0
            && done == out.len()
    }
}

/// `GetWindowLongPtrW` (0 when user32 isn't there).
///
/// # Safety
/// `hwnd` is a window.
pub unsafe fn get_window_long_ptr(hwnd: Hwnd, index: i32) -> isize {
    let f = GET_WINDOW_LONG_PTR_W.get();
    if f == 0 {
        return 0;
    }
    core::mem::transmute::<usize, extern "system" fn(Hwnd, i32) -> isize>(f)(hwnd, index)
}

/// `SetWindowLongPtrW` (0 when user32 isn't there).
///
/// # Safety
/// `hwnd` is a window; `value` fits `index`.
pub unsafe fn set_window_long_ptr(hwnd: Hwnd, index: i32, value: isize) -> isize {
    let f = SET_WINDOW_LONG_PTR_W.get();
    if f == 0 {
        return 0;
    }
    core::mem::transmute::<usize, extern "system" fn(Hwnd, i32, isize) -> isize>(f)(hwnd, index, value)
}

/// `CallWindowProcW`.
///
/// # Safety
/// `proc_` is the window's previous procedure.
pub unsafe fn call_window_proc(proc_: isize, hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    let f = CALL_WINDOW_PROC_W.get();
    if f == 0 {
        return 0;
    }
    core::mem::transmute::<usize, extern "system" fn(isize, Hwnd, u32, usize, isize) -> isize>(f)(proc_, hwnd, msg, wparam, lparam)
}

/// Spawns a Win32 thread running `entry(param)` and closes its handle on success.
pub fn spawn_thread(entry: unsafe extern "system" fn(usize) -> u32, param: usize) -> bool {
    let ct = CREATE_THREAD.get();
    if ct == 0 {
        return false;
    }
    // SAFETY: CreateThread's documented signature.
    let h = unsafe {
        core::mem::transmute::<usize, extern "system" fn(usize, usize, unsafe extern "system" fn(usize) -> u32, usize, u32, *mut u32) -> usize>(ct)(
            0,
            0,
            entry,
            param,
            0,
            core::ptr::null_mut(),
        )
    };
    if h == 0 {
        return false;
    }
    let close = win::CLOSE_HANDLE.get();
    if close != 0 {
        // SAFETY: closing the handle we just created.
        unsafe { core::mem::transmute::<usize, extern "system" fn(usize) -> i32>(close)(h) };
    }
    true
}

/// Sets the calling thread's scheduling priority.
pub fn set_current_thread_priority(priority: i32) -> bool {
    let (gct, stp) = (GET_CURRENT_THREAD.get(), SET_THREAD_PRIORITY.get());
    if gct == 0 || stp == 0 {
        return false;
    }
    // SAFETY: GetCurrentThread / SetThreadPriority documented signatures.
    unsafe {
        let t = core::mem::transmute::<usize, extern "system" fn() -> usize>(gct)();
        core::mem::transmute::<usize, extern "system" fn(usize, i32) -> i32>(stp)(t, priority) != 0
    }
}

/// `GetModuleHandleW(NULL)` for registering a window class in this process.
pub fn current_module_handle() -> usize {
    let f = GET_MODULE_HANDLE_W.get();
    if f == 0 {
        return 0;
    }
    // SAFETY: GetModuleHandleW's documented signature.
    unsafe { core::mem::transmute::<usize, extern "system" fn(*const u16) -> usize>(f)(core::ptr::null()) }
}

/// `GetLastError()`.
pub fn last_error() -> u32 {
    let f = GET_LAST_ERROR.get();
    if f == 0 {
        return 0;
    }
    // SAFETY: GetLastError's documented signature.
    unsafe { core::mem::transmute::<usize, extern "system" fn() -> u32>(f)() }
}

/// `RegisterClassExW`.
///
/// # Safety
/// `wc` points to a valid `WndClassExW` with a NUL-terminated UTF-16 class name.
pub unsafe fn register_class_ex_w(wc: *const WndClassExW) -> u16 {
    let f = REGISTER_CLASS_EX_W.get();
    if f == 0 {
        return 0;
    }
    core::mem::transmute::<usize, extern "system" fn(*const WndClassExW) -> u16>(f)(wc)
}

/// Creates a hidden message-only window (`HWND_MESSAGE`) of `class_name`.
///
/// # Safety
/// `class_name` is a NUL-terminated UTF-16 string registered in this process.
pub unsafe fn create_message_window(class_name: *const u16, h_instance: usize) -> Hwnd {
    let f = CREATE_WINDOW_EX_W.get();
    if f == 0 {
        return core::ptr::null_mut();
    }
    core::mem::transmute::<
        usize,
        extern "system" fn(u32, *const u16, *const u16, u32, i32, i32, i32, i32, Hwnd, usize, usize, usize) -> Hwnd,
    >(f)(0, class_name, core::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, 0, h_instance, 0)
}

/// Registers mouse Raw Input (`usUsagePage = 0x01`, `usUsage = 0x02`) for `hwnd`.
pub fn register_raw_mouse_input(hwnd: Hwnd, flags: u32) -> bool {
    let f = REGISTER_RAW_INPUT_DEVICES.get();
    if f == 0 || hwnd.is_null() {
        return false;
    }
    let rid = RawInputDevice { us_usage_page: 0x01, us_usage: 0x02, dw_flags: flags, hwnd_target: hwnd };
    // SAFETY: RegisterRawInputDevices's documented signature; `rid` lives for the call.
    unsafe {
        core::mem::transmute::<usize, extern "system" fn(*const RawInputDevice, u32, u32) -> i32>(f)(
            &rid,
            1,
            core::mem::size_of::<RawInputDevice>() as u32,
        ) != 0
    }
}

/// `GetMessageW(msg, hwnd, 0, 0)`.
///
/// # Safety
/// `msg` points to a valid `Msg` buffer; `hwnd` is owned by the calling thread.
pub unsafe fn get_message_w(msg: *mut Msg, hwnd: Hwnd) -> i32 {
    let f = GET_MESSAGE_W.get();
    if f == 0 {
        return -1;
    }
    core::mem::transmute::<usize, extern "system" fn(*mut Msg, Hwnd, u32, u32) -> i32>(f)(msg, hwnd, 0, 0)
}

/// `DispatchMessageW`.
///
/// # Safety
/// `msg` was filled by `get_message_w`.
pub unsafe fn dispatch_message_w(msg: *const Msg) -> isize {
    let f = DISPATCH_MESSAGE_W.get();
    if f == 0 {
        return 0;
    }
    core::mem::transmute::<usize, extern "system" fn(*const Msg) -> isize>(f)(msg)
}

/// `DefWindowProcW`.
///
/// # Safety
/// Called from a window procedure owned by this process.
pub unsafe fn def_window_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    let f = DEF_WINDOW_PROC_W.get();
    if f == 0 {
        return 0;
    }
    core::mem::transmute::<usize, extern "system" fn(Hwnd, u32, usize, isize) -> isize>(f)(hwnd, msg, wparam, lparam)
}

/// `PostMessageW`.
pub fn post_message_w(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> bool {
    let f = POST_MESSAGE_W.get();
    if f == 0 || hwnd.is_null() {
        return false;
    }
    // SAFETY: PostMessageW's documented signature.
    unsafe { core::mem::transmute::<usize, extern "system" fn(Hwnd, u32, usize, isize) -> i32>(f)(hwnd, msg, wparam, lparam) != 0 }
}

/// Memory-protection and instruction-cache functions, for code patches.
pub struct Api {
    pub virtual_protect: unsafe extern "system" fn(*const c_void, usize, u32, *mut u32) -> i32,
    pub flush_instruction_cache: unsafe extern "system" fn(*mut c_void, *const c_void, usize) -> i32,
    pub get_current_process: unsafe extern "system" fn() -> *mut c_void,
}

static API: crate::lock::Lock<Option<&'static Api>> = crate::lock::Lock::new(None);

pub fn api() -> Option<&'static Api> {
    let mut g = API.lock();
    if g.is_none() {
        let (vp, fic, gcp) = (win::VIRTUAL_PROTECT.get(), win::FLUSH_INSTRUCTION_CACHE.get(), win::GET_CURRENT_PROCESS.get());
        if vp == 0 || fic == 0 || gcp == 0 {
            return None;
        }
        // SAFETY: the documented signatures of the three functions.
        let api = unsafe {
            Api {
                virtual_protect: core::mem::transmute::<usize, _>(vp),
                flush_instruction_cache: core::mem::transmute::<usize, _>(fic),
                get_current_process: core::mem::transmute::<usize, _>(gcp),
            }
        };
        *g = Some(alloc::boxed::Box::leak(alloc::boxed::Box::new(api)));
    }
    *g
}
